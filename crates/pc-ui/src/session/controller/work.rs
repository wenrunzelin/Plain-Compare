//! **会话控制器 · 挂号/销号调度**（照 V2 成熟实现移植，PlainCompare 版只保留保存/备份/待保存事务）。
//!
//! 顶层 `app::quit` 持有登记管理处 `WorkDesk`；控制器是唯一业务挂号/销号主体：
//! - 保存写盘在途（阻塞退出、带进度）；
//! - 待保存脏栏 = 待执行事务（关页/退出前由控制器逐会话提示三选一：保存/放弃/取消）；
//! - 文本会话 `.pcbak_` 清理（退出前收尾项，关页时自己清并销号）。
//!
//! 事务动作本身在会话页/控制器里做，登记处只记账；凭证带会话特征（`WorkOwner`）。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{App, Context};
use pc_core::command::{ModuleKind, SessionId};
use pc_core::lang::keys;
use pc_core::prompt::PromptRequest;

use crate::app::quit::QuitFlavor;
use crate::app::work_desk::{QuitPhase, WorkDesk, WorkOwner, WorkProgress, WorkTicket};
use crate::text::shell_state::AfterSave;
use crate::Shell;

use super::SessionController;

fn text_owner(doc: SessionId) -> WorkOwner {
    WorkOwner::new(doc, ModuleKind::Text)
}

/// 控制器代各会话/页面在登记管理处挂的号（按工作种类 + 会话/侧 定位）。
#[derive(Default)]
pub(super) struct WorkLedger {
    /// 文本某文档某侧在途写盘（阻塞退出，完成后销号）。
    saves: HashMap<(SessionId, usize), WorkTicket>,
    /// 文本某会话的「退出前清 `.pcbak_`」挂号（关页/分离/退出销号）。
    backups: HashMap<SessionId, WorkTicket>,
    /// 待保存事务（按文档+栏）：脏栏在登记管理处挂号；保存成功 / 明确放弃 / 恢复干净后销号。
    pending_saves: HashMap<(SessionId, usize), WorkTicket>,
    /// 已经由用户明确放弃保存的栏（退出时不再重复提示）。
    ignored_dirty: HashSet<(SessionId, usize)>,
    /// 批量关会话时尚未处理的后续列表（一次只对一个脏会话弹框）。
    close_queue: Vec<SessionId>,
}

fn put<K: std::hash::Hash + Eq>(
    map: &mut HashMap<K, WorkTicket>,
    desk: &mut WorkDesk,
    key: K,
    ticket: WorkTicket,
) {
    if let Some(old) = map.insert(key, ticket) {
        desk.unregister(old);
    }
}

fn take<K: std::hash::Hash + Eq>(
    map: &mut HashMap<K, WorkTicket>,
    desk: &mut WorkDesk,
    key: &K,
) {
    if let Some(ticket) = map.remove(key) {
        desk.unregister(ticket);
    }
}

impl SessionController {
    /// 文本写盘开始：控制器到登记管理处挂阻塞号（取消/失败同样走 `finish_text_save` 销号）。
    pub(crate) fn begin_text_save(
        &mut self,
        desk: &mut WorkDesk,
        doc: SessionId,
        side: usize,
        progress: Arc<WorkProgress>,
    ) {
        let ticket = desk.register_inflight(text_owner(doc), Some(progress));
        put(&mut self.work.saves, desk, (doc, side.min(1)), ticket);
    }

    /// 文本写盘收尾（成功、失败、被拦、无内容可写、会话已关）：销号。
    pub(crate) fn finish_text_save(&mut self, desk: &mut WorkDesk, doc: SessionId, side: usize) {
        take(&mut self.work.saves, desk, &(doc, side.min(1)));
    }

    /// 文本会话挂「退出前清 `.pcbak_`」号（`finish` 由文本域清理代码给出）。
    pub(crate) fn register_text_backup(
        &mut self,
        desk: &mut WorkDesk,
        doc: SessionId,
        finish: impl FnOnce() + 'static,
    ) {
        let ticket = desk.register_quit_task(text_owner(doc), QuitPhase::BeforeExit, finish);
        put(&mut self.work.backups, desk, doc, ticket);
    }

    /// 文本会话销备份挂号（关页清完 / 分离交接 / 会话已不在）：销号。
    pub(crate) fn release_text_backup(&mut self, desk: &mut WorkDesk, doc: SessionId) {
        take(&mut self.work.backups, desk, &doc);
    }

    /// 同步待保存事务挂号：脏栏 → `register_pending`；变净/放弃/恢复/关闭 → 销号。
    pub(crate) fn sync_pending_saves(
        &mut self,
        desk: &mut WorkDesk,
        states: &[(SessionId, [bool; 2])],
    ) {
        let mut desired: HashSet<(SessionId, usize)> = HashSet::new();
        let mut open: HashSet<SessionId> = HashSet::new();
        for (id, dirty) in states {
            open.insert(*id);
            for side in 0..2usize {
                if dirty[side] && !self.work.ignored_dirty.contains(&(*id, side)) {
                    desired.insert((*id, side));
                }
            }
        }
        let stale: Vec<(SessionId, usize)> = self
            .work
            .pending_saves
            .keys()
            .filter(|k| !desired.contains(*k))
            .copied()
            .collect();
        for k in stale {
            take(&mut self.work.pending_saves, desk, &k);
        }
        for k in desired {
            if !self.work.pending_saves.contains_key(&k) {
                let ticket = desk.register_pending(text_owner(k.0));
                self.work.pending_saves.insert(k, ticket);
            }
        }
        self.work.ignored_dirty.retain(|(d, _)| open.contains(d));
    }

    /// 某会话关闭：把它的待保存挂号销掉。
    pub(crate) fn release_pending_saves(&mut self, desk: &mut WorkDesk, doc: SessionId) {
        let keys: Vec<(SessionId, usize)> = self
            .work
            .pending_saves
            .keys()
            .filter(|(d, _)| *d == doc)
            .copied()
            .collect();
        for k in keys {
            take(&mut self.work.pending_saves, desk, &k);
        }
    }

    /// 用户明确放弃某会话的未保存编辑（选「否」）：记下别再提示，并销掉该会话挂号。
    pub(crate) fn abandon_pending_saves(&mut self, desk: &mut WorkDesk, doc: SessionId) {
        for side in 0..2usize {
            self.work.ignored_dirty.insert((doc, side));
        }
        self.release_pending_saves(desk, doc);
    }

    /// 批量关会话的后续队列存取（控制器自己排顺序）。
    pub(crate) fn take_close_queue(&mut self) -> Vec<SessionId> {
        std::mem::take(&mut self.work.close_queue)
    }

    pub(crate) fn set_close_queue(&mut self, ids: Vec<SessionId>) {
        self.work.close_queue = ids;
    }

    pub(crate) fn clear_close_queue(&mut self) {
        self.work.close_queue.clear();
    }

    /// 当前还有待保存事务的会话（直接从登记处按会话特征查；优先活动会话，其次会话号小到大）。
    pub(crate) fn pending_save_doc(&self, desk: &WorkDesk) -> Option<SessionId> {
        let owners = desk.pending_owners();
        let docs: Vec<SessionId> = owners
            .into_iter()
            .filter(|o| o.module == ModuleKind::Text)
            .map(|o| o.session)
            .collect();
        if docs.is_empty() {
            return None;
        }
        let active = self.host.active();
        if docs.contains(&active) {
            return Some(active);
        }
        docs.into_iter().min_by_key(|d| d.raw())
    }
}

// ---------------------------------------------------------------- 控制器调度口（自由函数）

/// 文本写盘开始：由控制器到登记管理处挂阻塞号。
pub(crate) fn begin_text_save_work(
    shell: &mut Shell,
    doc: SessionId,
    side: usize,
    progress: Arc<WorkProgress>,
) {
    shell
        .session
        .begin_text_save(&mut shell.quit.desk, doc, side, progress);
}

/// 文本写盘收尾（成功/失败/被拦/无内容/取消）：控制器销号。
pub(crate) fn finish_text_save_work(shell: &mut Shell, doc: SessionId, side: usize) {
    shell
        .session
        .finish_text_save(&mut shell.quit.desk, doc, side);
}

/// 文本会话备份收尾挂号（清理动作仍是文本域/平台自己的代码给出的 `remove_backups_for`）。
pub(crate) fn register_text_backup_work(
    shell: &mut Shell,
    doc: SessionId,
    left: &str,
    right: &str,
) {
    let (l, r) = (left.to_string(), right.to_string());
    shell
        .session
        .register_text_backup(&mut shell.quit.desk, doc, move || {
            let _ = pc_platform::backup_policy::remove_backups_for(&l);
            let _ = pc_platform::backup_policy::remove_backups_for(&r);
        });
}

/// 文本会话关闭成功：先清两侧 `.pcbak_`，再由控制器销号。
pub(crate) fn finish_text_backup_work(
    shell: &mut Shell,
    doc: SessionId,
    left: &str,
    right: &str,
) {
    let _ = pc_platform::backup_policy::remove_backups_for(left);
    let _ = pc_platform::backup_policy::remove_backups_for(right);
    shell
        .session
        .release_text_backup(&mut shell.quit.desk, doc);
}

/// 分离 / 取消：不删备份，只销号（接手窗口重新挂号）。
pub(crate) fn release_text_backup_work(shell: &mut Shell, doc: SessionId) {
    shell
        .session
        .release_text_backup(&mut shell.quit.desk, doc);
}

fn dirty_states(shell: &Shell, cx: &App) -> Vec<(SessionId, [bool; 2])> {
    shell
        .session
        .docs()
        .iter()
        .filter_map(|(id, doc)| {
            if doc.kind() != ModuleKind::Text {
                return None;
            }
            let dirty = doc
                .text_view_ref()
                .map(|v| {
                    let pg = v.read(cx).page();
                    [pg.is_dirty(0), pg.is_dirty(1)]
                })
                .unwrap_or([false, false]);
            Some((*id, dirty))
        })
        .collect()
}

fn dirty_sides_of(shell: &Shell, id: SessionId, cx: &App) -> [bool; 2] {
    shell
        .session
        .doc(id)
        .filter(|d| d.kind() == ModuleKind::Text)
        .and_then(|d| d.text_view_ref())
        .map(|v| {
            let pg = v.read(cx).page();
            [pg.is_dirty(0), pg.is_dirty(1)]
        })
        .unwrap_or([false, false])
}

/// 页面编辑 / 保存 / 关页后同步「待保存事务」挂号（只在会话控制器这层调登记处）。
pub(crate) fn sync_pending_saves(shell: &mut Shell, cx: &App) {
    let states = dirty_states(shell, cx);
    shell
        .session
        .sync_pending_saves(&mut shell.quit.desk, &states);
}

/// 启动恢复会话文档：文档入宿主前先替文本会话挂「退出前清备份」号（此后由控制器调度）。
pub(crate) fn restore_docs(
    shell: &mut Shell,
    docs: Vec<(SessionId, crate::compare::CompareDoc)>,
) {
    for (id, doc) in &docs {
        if doc.kind() == ModuleKind::Text {
            register_text_backup_work(shell, *id, doc.path0(), doc.path1());
        }
    }
    shell.session.replace_docs(docs);
}

/// 退出前有脏栏待保存事务：弹「有未保存的修改」三选一（是保存后退出 / 否放弃并退出 / 取消）。
/// 返回 `true` 表示已弹框或诊断代答后按下暂停，等用户回答/保存完成再续退。
pub(crate) fn prompt_pending_save_for_quit(
    shell: &mut Shell,
    flavor: QuitFlavor,
    cx: &mut Context<Shell>,
) -> bool {
    sync_pending_saves(shell, cx);
    // 诊断代答（`--diag-save-confirm allow|deny`）：allow 保存后退出，deny 放弃并退出。
    if let Some(answer) = shell.diag_save_confirm {
        if !answer {
            loop {
                sync_pending_saves(shell, cx);
                let Some(doc) = shell.session.pending_save_doc(&shell.quit.desk) else {
                    break;
                };
                abandon_pending_saves_for_doc(shell, doc);
            }
            return false;
        }
        let Some(doc) = shell.session.pending_save_doc(&shell.quit.desk) else {
            return false;
        };
        if shell.session.active() != doc {
            super::activate_session(shell, doc, cx);
        }
        let _ = shell.save_dirty_text_sides_then(AfterSave::QuitAfterSave { doc, flavor }, cx);
        return true;
    }
    let Some(doc) = shell.session.pending_save_doc(&shell.quit.desk) else {
        return false;
    };
    let note = shell
        .session
        .doc(doc)
        .map(|d| format!("{}  ↔  {}", d.path0(), d.path1()))
        .unwrap_or_default();
    let req = PromptRequest::confirm_discard(keys::TXT_QUIT_DIRTY_TITLE, keys::TXT_QUIT_DIRTY_BODY)
        .with_note(note);
    shell.prompt_action = Some(crate::PromptAction::QuitDirty { doc, flavor });
    shell.show_prompt(req, cx);
    true
}

/// 关闭指定会话前的脏页闸门（标签 × / 关闭命令共用）：有未保存编辑 → 三选一提示。
pub(crate) fn request_close_session(shell: &mut Shell, id: SessionId, cx: &mut Context<Shell>) {
    shell.session.clear_close_queue();
    close_ids_step(shell, vec![id], cx);
}

/// 批量关会话（关闭其他/全部）：逐个过脏页闸门（一次只弹一个确认框）。
pub(crate) fn request_close_ids(shell: &mut Shell, ids: Vec<SessionId>, cx: &mut Context<Shell>) {
    shell.session.clear_close_queue();
    close_ids_step(shell, ids, cx);
}

/// 继续处理批量关会话剩下的队列（保存并关 / 明确放弃并关之后由收尾调）。
pub(crate) fn continue_close_queue(shell: &mut Shell, cx: &mut Context<Shell>) {
    let rest = shell.session.take_close_queue();
    if !rest.is_empty() {
        close_ids_step(shell, rest, cx);
    }
}

fn close_ids_step(shell: &mut Shell, mut ids: Vec<SessionId>, cx: &mut Context<Shell>) {
    loop {
        sync_pending_saves(shell, cx);
        let mut dirty_pos: Option<usize> = None;
        let mut i = 0usize;
        while i < ids.len() {
            let id = ids[i];
            if shell.session.doc(id).is_none() {
                ids.remove(i);
                continue;
            }
            let dirty = dirty_sides_of(shell, id, cx);
            if dirty[0] || dirty[1] {
                dirty_pos = Some(i);
                break;
            }
            shell.close_session_now(id, cx);
            ids.remove(i);
        }
        let Some(pos) = dirty_pos else {
            shell.session.clear_close_queue();
            return;
        };
        let id = ids[pos];
        let rest: Vec<SessionId> = ids[pos + 1..].to_vec();
        shell.session.set_close_queue(rest);
        let dirty = dirty_sides_of(shell, id, cx);
        let note = shell
            .session
            .doc(id)
            .map(|d| {
                if dirty[0] && dirty[1] {
                    format!("{}  ↔  {}", d.path0(), d.path1())
                } else if dirty[1] {
                    d.path1().to_string()
                } else {
                    d.path0().to_string()
                }
            })
            .unwrap_or_default();
        match shell.diag_save_confirm {
            Some(true) => {
                if shell.session.active() != id {
                    super::activate_session(shell, id, cx);
                }
                let _ = shell.save_dirty_text_sides_then(AfterSave::CloseSession(id), cx);
                return;
            }
            Some(false) => {
                shell.close_session_now(id, cx);
                let rest = shell.session.take_close_queue();
                if rest.is_empty() {
                    return;
                }
                ids = rest;
                continue;
            }
            None => {
                let req = PromptRequest::confirm_discard(
                    keys::TXT_DIRTY_CLOSE_TITLE,
                    keys::TXT_DIRTY_CLOSE_BODY,
                )
                .with_note(note);
                shell.prompt_action = Some(crate::PromptAction::CloseDirty(id));
                shell.show_prompt(req, cx);
                return;
            }
        }
    }
}

pub(crate) fn cancel_close_queue(shell: &mut Shell) {
    shell.session.clear_close_queue();
}

/// 退出确认里选「否（放弃）」：把该会话的待保存事务终止并销号。
pub(crate) fn abandon_pending_saves_for_doc(shell: &mut Shell, doc: SessionId) {
    shell
        .session
        .abandon_pending_saves(&mut shell.quit.desk, doc);
}

/// 关会话时把它的待保存事务销号（控制器流程 close_session / close_ids 调）。
pub(crate) fn release_pending_saves_for_doc(shell: &mut Shell, doc: SessionId) {
    shell
        .session
        .release_pending_saves(&mut shell.quit.desk, doc);
}
