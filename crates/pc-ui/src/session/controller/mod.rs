//! **会话控制器**（SM-06）：本域唯一协调者。
//!
//! 直接持有会话库 / 会话宿主 / 主页视图 / 主页快捷键第二站，按任务顺序调各门面与
//! Shell 全局；模块之间互不调用。过渡期内 Shell 仍保留部分既有入口薄壳，本文件先接
//! 编辑窗提交闭环与快捷键第二站，后续把剩余会话级流程继续并入。

use std::rc::Rc;

use pc_core::command::{ModuleKind, SessionId};
use pc_core::session::{SessionChange, SessionEntry};
use pc_core::session_store::{SessionKind, SessionRecord};
use pc_core::lang::keys;
use pc_core::SessionRules;
use crate::compare::CompareDoc;

use crate::commands::{CommandRow, PageReceiver};
use crate::session::catalog::SessionCatalog;
use crate::session::home::TreeRow;
use crate::session::home::{HomeShortcuts, HomeView};
use crate::session::host::SessionHost;
use crate::session::ops::{
    CatalogWrite, CommitReject, EditTarget, OpenRequest, SessionIntent, SessionOps, SessionWrite,
};
use crate::session::RecordRef;
use work::WorkLedger;

mod flows;
mod work;

pub(crate) use flows::{
    activate_session, close_all_sessions, close_ids, close_session, detach_session,
    dispatch_ui_flow, edit_target_session, open_history_entry, save_active_session,
    save_as_target_session, selected_history_entry,
};
pub(crate) use work::{
    abandon_pending_saves_for_doc, begin_text_save_work, cancel_close_queue, continue_close_queue,
    finish_text_backup_work, finish_text_save_work, prompt_pending_save_for_quit,
    register_text_backup_work, release_pending_saves_for_doc, release_text_backup_work,
    request_close_ids, request_close_session, restore_docs, sync_pending_saves,
};

/// 一条标签的显示数据（渲染与 dump 同源）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TabView {
    pub id: SessionId,
    pub kind: ModuleKind,
    pub name: String,
    pub active: bool,
}

/// 编辑提交后，若会话正开着需要同步的新旧路径/规则（由 Shell 执行页面级刷新）。
#[derive(Debug, Clone)]
pub(crate) struct OpenDocUpdate {
    pub kind: ModuleKind,
    pub old_left: String,
    pub old_right: String,
    pub left: String,
    pub right: String,
    pub rules: SessionRules,
}

/// 编辑提交的成功结果：要不要打开会话 + 是否需要同步已开文档。
#[derive(Debug, Clone, Default)]
pub(crate) struct CommitOutcome {
    pub open: Option<OpenRequest>,
    pub update_open: Option<OpenDocUpdate>,
    pub changed: bool,
}

/// 会话控制器（每窗口一份）。
pub(crate) struct SessionController {
    catalog: SessionCatalog,
    host: SessionHost,
    view: HomeView,
    /// 主页第二站快捷键管理器（首次成为活动页时建立并交第一站槽）。
    shortcuts: Option<Rc<HomeShortcuts>>,
    /// 控制器在顶层登记管理处替各会话/页面挂的号（保存 / 备份收尾 / 待保存事务）。
    work: WorkLedger,
}

impl SessionController {
    pub(crate) fn new(
        catalog: SessionCatalog,
        host: SessionHost,
        view: HomeView,
    ) -> Self {
        Self {
            catalog,
            host,
            view,
            shortcuts: None,
            work: WorkLedger::default(),
        }
    }

    /// 主页第二站快捷键水道（沿用现有惰性建立口径；由 Shell 第一站取用）。
    pub(crate) fn home_shortcut_channel(&mut self) -> Rc<PageReceiver> {
        let s = self
            .shortcuts
            .get_or_insert_with(|| Rc::new(HomeShortcuts::default()))
            .clone();
        s.receiver()
    }

    /// 执行操作模块返回的写动作序列（控制器是唯一调会话库写能力的地方）。
    pub(crate) fn apply_writes(&mut self, write: &SessionWrite) -> bool {
        for w in &write.writes {
            match w {
                CatalogWrite::UpdateSaved { index, rec } => {
                    let _ = self.catalog.update_saved(*index, rec.clone());
                }
                CatalogWrite::AddSaved(rec) => {
                    let _ = self.catalog.add_saved(rec.clone());
                }
                CatalogWrite::AddCopy(rec) => {
                    let _ = self.catalog.add_copy(rec.clone());
                }
                CatalogWrite::AddAuto(rec) => {
                    let _ = self.catalog.add_auto(rec.clone());
                }
                CatalogWrite::RemoveSaved(index) => {
                    let _ = self.catalog.remove_saved(*index);
                }
                CatalogWrite::RemoveAuto(index) => {
                    let _ = self.catalog.remove_auto(*index);
                }
                CatalogWrite::DropAutoOf { kind, left, right } => {
                    let _ = self.catalog.drop_auto_of(*kind, left, right);
                }
                CatalogWrite::MoveAutoToSaved { index, name } => {
                    let _ = self.catalog.move_auto_to_saved(*index, name.clone());
                }
            }
        }
        !write.writes.is_empty()
    }

    /// 编辑窗一次提交：构建写动作并落库；返回可选打开请求/已开文档同步信息。
    pub(crate) fn commit_editor(
        &mut self,
        target: EditTarget,
        draft: &crate::compare::SessionDraft,
        save_to_user: bool,
        open: bool,
        toolbar_hidden: bool,
        now: i64,
    ) -> Result<CommitOutcome, CommitReject> {
        let snap = self.catalog.snapshot();
        let old = match target {
            EditTarget::Existing(saved, index) => snap
                .record_at(crate::session::RecordRef { saved, index })
                .cloned(),
            _ => None,
        };
        let write = SessionOps::build_commit(
            target,
            draft,
            save_to_user,
            open,
            &snap,
            toolbar_hidden,
            now,
        )?;
        let changed = self.apply_writes(&write);
        let update_open = match target {
            EditTarget::Existing(..) => old.map(|old| OpenDocUpdate {
                kind: match old.kind {
                    pc_core::SessionKind::Text => ModuleKind::Text,
                    pc_core::SessionKind::Folder => ModuleKind::Folder,
                },
                old_left: old.left,
                old_right: old.right,
                left: draft.left.clone(),
                right: draft.right.clone(),
                rules: draft.rules.clone(),
            }),
            _ => None,
        };
        Ok(CommitOutcome {
            open: write.open,
            update_open,
            changed,
        })
    }

    /// 意图入口：编辑提交 + 主页/树的纯现场与记录动作。
    pub(crate) fn dispatch(
        &mut self,
        intent: SessionIntent,
        toolbar_hidden: bool,
        now: i64,
    ) -> Result<CommitOutcome, CommitReject> {
        match intent {
            SessionIntent::CommitEditor {
                target,
                draft,
                save_to_user,
                open,
            } => self.commit_editor(target, &draft, save_to_user, open, toolbar_hidden, now),
            SessionIntent::CancelEditor => Ok(CommitOutcome::default()),
            SessionIntent::SelectTreeRow(index) => {
                let changed = self.view.tree_cursor() != Some(index);
                self.view.set_cursor(Some(index));
                Ok(CommitOutcome { changed, ..Default::default() })
            }
            SessionIntent::MoveTreeCursor { delta, rows_len } => {
                if rows_len == 0 {
                    return Ok(CommitOutcome::default());
                }
                let cur = self.view.tree_cursor().unwrap_or(0).min(rows_len - 1) as i32;
                let next = (cur + delta).clamp(0, rows_len as i32 - 1) as usize;
                let changed = self.view.tree_cursor() != Some(next);
                self.view.set_cursor(Some(next));
                Ok(CommitOutcome { changed, ..Default::default() })
            }
            SessionIntent::ToggleTreeNode(id) => {
                self.view.toggle_node(id);
                Ok(CommitOutcome { changed: true, ..Default::default() })
            }
            SessionIntent::SetTreeCollapsed { id, collapsed } => {
                self.view.set_collapsed(id, collapsed);
                Ok(CommitOutcome { changed: true, ..Default::default() })
            }
            SessionIntent::OpenTreeMenu(index) => {
                self.view.set_cursor(Some(index));
                self.view.set_menu(Some(index));
                Ok(CommitOutcome { changed: true, ..Default::default() })
            }
            SessionIntent::CloseTreeMenu => {
                let changed = self.view.take_menu().is_some();
                Ok(CommitOutcome { changed, ..Default::default() })
            }
            SessionIntent::DeleteEntry(r) => {
                let write = SessionOps::build_delete_record(r);
                let changed = self.apply_writes(&write);
                Ok(CommitOutcome { changed, ..Default::default() })
            }
            SessionIntent::MoveAutoToSaved { index, name } => {
                let write = SessionOps::build_move_auto_to_saved(index, name);
                let changed = self.apply_writes(&write);
                if changed {
                    // 转过去之后这一行会消失（自动保存里没了），光标不要停在原地。
                    self.view.set_cursor(None);
                    self.view.set_menu(None);
                }
                Ok(CommitOutcome { changed, ..Default::default() })
            }
        }
    }

    // ---------- 只读快照（渲染与 dump 同源；不含 gpui） ----------

    /// 会话树当前可见行（吃语言闭包 + 当前时间/时区，纯派生）。
    pub(crate) fn tree_rows(
        &self,
        t: &dyn Fn(&'static str) -> String,
        group: &dyn Fn(u8) -> String,
        now: i64,
        tz: i32,
    ) -> Vec<TreeRow> {
        let snap = self.catalog.snapshot();
        self.view.tree_rows(t, group, &snap.saved, &snap.auto, now, tz)
    }

    /// 当前选中的历史条目引用（光标指向的可见行是条目行时）。
    pub(crate) fn selected_ref(&self, rows: &[TreeRow]) -> Option<RecordRef> {
        let i = self.view.tree_cursor()?;
        let (saved, index) = rows.get(i)?.entry?;
        Some(RecordRef { saved, index })
    }

    /// 标签列表（顺序 = 宿主栈序；名字优先用户保存记录名，否则自动名/兜底标题）。
    pub(crate) fn tabs_snapshot(&self, t: &dyn Fn(&'static str) -> String) -> Vec<TabView> {
        let active = self.host.active();
        self.host
            .stack()
            .iter()
            .map(|e| {
                let doc = self.host.doc(e.id);
                let name = match doc {
                    Some(d) if !d.path0().is_empty() || !d.path1().is_empty() => {
                        let kind = if d.kind() == ModuleKind::Text {
                            pc_core::SessionKind::Text
                        } else {
                            pc_core::SessionKind::Folder
                        };
                        self.catalog
                            .find_saved(kind, &d.path0(), &d.path1())
                            .and_then(|i| self.catalog.saved_at(i))
                            .map(|r| r.name.trim().to_string())
                            .filter(|n| !n.is_empty())
                            .unwrap_or_else(|| crate::compare::auto_name(&d.path0(), &d.path1()))
                    }
                    _ => t(title_key(doc.map(|d| d.kind()).unwrap_or(e.module))),
                };
                TabView {
                    id: e.id,
                    kind: doc.map(|d| d.kind()).unwrap_or(e.module),
                    name,
                    active: e.id == active,
                }
            })
            .collect()
    }

    /// 活动会话的显示名（状态栏与窗口标题同源）。
    pub(crate) fn active_name(&self, t: &dyn Fn(&'static str) -> String) -> Option<String> {
        self.tabs_snapshot(t).into_iter().find(|x| x.active).map(|x| x.name)
    }

    /// 标签右键菜单条目（数据由控制器给，页级只渲染；渲染与 dump 同值）。
    pub(crate) fn tab_menu_items(
        &self,
        t: &dyn Fn(&'static str) -> String,
        target: SessionId,
    ) -> Vec<(String, Vec<SessionId>)> {
        let ids: Vec<SessionId> = self.host.stack().iter().map(|e| e.id).collect();
        let pos = ids.iter().position(|id| *id == target).unwrap_or(0);
        let mut items: Vec<(String, Vec<SessionId>)> = vec![
            (t(keys::TAB_CLOSE), vec![target]),
            (
                t(keys::TAB_CLOSE_OTHERS),
                ids.iter().copied().filter(|id| *id != target).collect(),
            ),
        ];
        if pos > 0 {
            items.push((t(keys::TAB_CLOSE_LEFT), ids[..pos].to_vec()));
        }
        if pos + 1 < ids.len() {
            items.push((t(keys::TAB_CLOSE_RIGHT), ids[pos + 1..].to_vec()));
        }
        items.push((t(keys::TAB_CLOSE_ALL), ids.clone()));
        items
    }

    /// 标签拖拽重排（只改宿主栈序；不改 active）。
    pub(crate) fn reorder_tab(&mut self, id: SessionId, to: usize) -> bool {
        let Some(from) = self.host.stack().iter().position(|e| e.id == id) else {
            return false;
        };
        self.host.reorder(from, to)
    }

    /// 删除/折叠导致行集变化后，光标夹到合法范围（视图命令）。
    pub(crate) fn clamp_tree_cursor(&mut self, rows_len: usize) {
        self.view.clamp_cursor(rows_len);
    }

    /// 主页/树显示现场命令：是否停在主页（字段住视图，控制器只发命令）。
    pub(crate) fn set_viewing_home(&mut self, on: bool) {
        self.view.set_viewing_home(on);
    }

    /// 设置某条会话记录的工具栏显隐（写库门面，供页工具栏命令调用）。
    pub(crate) fn set_toolbar_hidden(
        &mut self,
        kind: pc_core::SessionKind,
        left: &str,
        right: &str,
        hidden: bool,
    ) {
        let _ = self.catalog.set_toolbar_hidden(kind, left, right, hidden);
    }

    pub(crate) fn touch_used(
        &mut self,
        kind: pc_core::SessionKind,
        left: &str,
        right: &str,
        now: i64,
    ) -> bool {
        self.catalog.touch_used(kind, left, right, now)
    }

    pub(crate) fn add_auto_record(&mut self, rec: SessionRecord) {
        let _ = self.catalog.add_auto(rec);
    }

    pub(crate) fn command_shortcuts_reload(&mut self, rows: &[CommandRow]) {
        if let Some(s) = &self.shortcuts {
            s.register(rows);
        }
    }
}

/// 标签在"还没有路径"时的兜底标题（标签与文本页共用同一条键选择）。
fn title_key(kind: ModuleKind) -> &'static str {
    match kind {
        ModuleKind::Text => keys::CMP_TITLE_TEXT,
        _ => keys::CMP_TITLE_FOLDER,
    }
}

// ---------- 门面能力（字段私有；控制器外一律经这些方法/门面子句柄） ----------
impl SessionController {
    // --- 会话库（只读句柄；写只经控制器方法/流程） ---
    pub(crate) fn catalog(&self) -> &SessionCatalog {
        &self.catalog
    }

    // --- 主页视图（纯模型；字段在 HomeView 内封装） ---
    pub(crate) fn view(&self) -> &HomeView {
        &self.view
    }

    pub(crate) fn viewing_home(&self) -> bool {
        self.view.viewing_home()
    }

    /// 跨域窄命令：收掉树右键菜单（有则返回 true）。
    pub(crate) fn take_view_menu(&mut self) -> bool {
        self.view.take_menu().is_some()
    }

    pub(in crate::session) fn view_mut(&mut self) -> &mut HomeView {
        &mut self.view
    }

    // --- 会话宿主：只读查询 ---
    pub(crate) fn active(&self) -> SessionId {
        self.host.active()
    }

    pub(crate) fn active_module(&self) -> ModuleKind {
        self.host.active_module()
    }

    pub(crate) fn active_entry(&self) -> Option<SessionEntry> {
        self.host.active_entry()
    }

    pub(crate) fn at_home(&self) -> bool {
        self.host.at_home()
    }

    pub(crate) fn len(&self) -> usize {
        self.host.len()
    }

    pub(crate) fn stack(&self) -> &[SessionEntry] {
        self.host.stack()
    }

    pub(crate) fn docs(&self) -> &[(SessionId, CompareDoc)] {
        self.host.docs()
    }

    pub(crate) fn doc(&self, id: SessionId) -> Option<&CompareDoc> {
        self.host.doc(id)
    }

    pub(crate) fn doc_mut(&mut self, id: SessionId) -> Option<&mut CompareDoc> {
        self.host.doc_mut(id)
    }

    pub(crate) fn active_doc(&self) -> Option<&CompareDoc> {
        self.host.active_doc()
    }

    pub(crate) fn active_doc_mut(&mut self) -> Option<&mut CompareDoc> {
        self.host.active_doc_mut()
    }

    pub(crate) fn find_open(
        &self,
        kind: ModuleKind,
        left: &str,
        right: &str,
    ) -> Option<SessionId> {
        self.host.find_open(kind, left, right)
    }

    // --- 会话宿主：结构变更（仅控制器流程/页级打开入口） ---
    pub(crate) fn push_session(&mut self, kind: ModuleKind) -> (SessionId, Option<SessionChange>) {
        self.host.push(kind)
    }

    pub(crate) fn insert_doc(&mut self, id: SessionId, doc: CompareDoc) {
        self.host.insert_doc(id, doc);
    }

    pub(crate) fn replace_docs(&mut self, docs: Vec<(SessionId, CompareDoc)>) {
        self.host.replace_docs(docs);
    }

    /// 就绪会话的自动保存记账（文件夹/文本页就绪路径调用；写策略留在控制器）。
    pub(crate) fn remember_session(&mut self, id: SessionId, now: i64) {
        let Some(meta) = self.host.doc(id).map(|doc| doc.session_meta()) else {
            return;
        };
        if !meta.loaded {
            return;
        }
        let kind = meta.kind;
        let (name, left, right) = (meta.name, meta.left, meta.right);
        let sk = kind_to_session_kind(kind);
        if self.catalog.find_saved(sk, &left, &right).is_some() {
            self.catalog.touch_used(sk, &left, &right, now);
            return;
        }
        self.catalog.add_auto(SessionRecord {
            kind: sk,
            name,
            left,
            right,
            description: String::new(),
            created_at: now,
            last_used_at: now,
            rules: meta.rules,
            toolbar_hidden: meta.toolbar_hidden,
        });
    }
}

pub(crate) fn kind_to_session_kind(kind: ModuleKind) -> SessionKind {
    if kind == ModuleKind::Text {
        SessionKind::Text
    } else {
        SessionKind::Folder
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compare::SessionDraft;
    use pc_core::session::SessionTable;
    use pc_core::SessionRules;

    fn ctrl() -> SessionController {
        SessionController::new(
            SessionCatalog::new(),
            SessionHost::new(SessionTable::new()),
            HomeView::new(true),
        )
    }

    fn draft(kind: ModuleKind, name: &str, l: &str, r: &str) -> SessionDraft {
        SessionDraft {
            kind,
            name: name.to_string(),
            left: l.to_string(),
            right: r.to_string(),
            description: String::new(),
            rules: SessionRules::default(),
        }
    }

    #[test]
    fn commit_new_writes_catalog_and_returns_open() {
        let mut c = ctrl();
        let d = draft(ModuleKind::Folder, "Name", "d:/l", "d:/r");
        let out = c
            .commit_editor(EditTarget::New, &d, true, true, true, 10)
            .unwrap();
        assert!(out.changed);
        assert!(out.open.is_some());
        assert!(out.update_open.is_none());
        let snap = c.catalog.snapshot();
        assert_eq!(snap.saved.len(), 1);
        assert_eq!(snap.saved[0].name, "Name");
        assert!(snap.saved[0].toolbar_hidden);
    }

    #[test]
    fn commit_existing_reports_open_doc_update_and_preserves_meta() {
        let mut c = ctrl();
        let d0 = draft(ModuleKind::Text, "Old", "a.txt", "b.txt");
        let _ = c.commit_editor(EditTarget::New, &d0, true, false, false, 10).unwrap();
        let d1 = draft(ModuleKind::Text, "New", "c.txt", "d.txt");
        let out = c
            .commit_editor(EditTarget::Existing(true, 0), &d1, false, true, false, 11)
            .unwrap();
        assert!(out.changed);
        assert!(out.open.is_none());
        let up = out.update_open.expect("opened doc sync info");
        assert_eq!(up.old_left, "a.txt");
        assert_eq!(up.left, "c.txt");
        assert_eq!(up.rules.auto_refresh_sec, d1.rules.auto_refresh_sec);
        let snap = c.catalog.snapshot();
        assert_eq!(snap.saved[0].name, "New");
        assert_eq!(snap.saved[0].created_at, 10, "created_at 保持");
        assert_eq!(snap.saved[0].last_used_at, 10, "last_used 保持");
    }

    #[test]
    fn cancel_and_reject_have_no_side_effects() {
        let mut c = ctrl();
        let out = c.dispatch(SessionIntent::CancelEditor, false, 1).unwrap();
        assert!(!out.changed);
        assert!(c.catalog.snapshot().saved.is_empty());
        let bad = draft(ModuleKind::Folder, "x", "", "d:/r");
        assert!(c
            .commit_editor(EditTarget::New, &bad, true, true, false, 1)
            .is_err());
        assert!(c.catalog.snapshot().saved.is_empty());
    }

    #[test]
    fn home_shortcut_channel_is_owned_by_controller() {
        let mut c = ctrl();
        let a = c.home_shortcut_channel();
        let b = c.home_shortcut_channel();
        assert!(Rc::ptr_eq(&a, &b), "同一控制器同一份第二站管理器");
    }

    fn rec(kind: pc_core::SessionKind, name: &str, left: &str, right: &str) -> SessionRecord {
        SessionRecord {
            kind,
            name: name.to_string(),
            left: left.to_string(),
            right: right.to_string(),
            description: String::new(),
            created_at: 1,
            last_used_at: 1,
            rules: SessionRules::default(),
            toolbar_hidden: false,
        }
    }

    #[test]
    fn tree_intents_drive_view_and_catalog_without_shell() {
        let mut c = SessionController::new(
            SessionCatalog::from_parts(
                vec![rec(pc_core::SessionKind::Folder, "Saved", "d:/l", "d:/r")],
                vec![rec(pc_core::SessionKind::Folder, "Auto", "d:/a", "d:/b")],
            ),
            SessionHost::new(SessionTable::new()),
            HomeView::new(true),
        );
        // 选中/菜单/移动光标
        c.dispatch(SessionIntent::SelectTreeRow(3), false, 0).unwrap();
        assert_eq!(c.view.tree_cursor(), Some(3));
        c.dispatch(SessionIntent::OpenTreeMenu(4), false, 0).unwrap();
        assert_eq!((c.view.tree_cursor(), c.view.tree_menu()), (Some(4), Some(4)));
        c.dispatch(SessionIntent::CloseTreeMenu, false, 0).unwrap();
        assert_eq!(c.view.tree_menu(), None);
        let changed = c
            .dispatch(SessionIntent::MoveTreeCursor { delta: -1, rows_len: 5 }, false, 0)
            .unwrap()
            .changed;
        assert!(changed);
        assert_eq!(c.view.tree_cursor(), Some(3));
        // 折叠按稳定 id
        c.dispatch(SessionIntent::ToggleTreeNode("saved"), false, 0).unwrap();
        assert!(c.view.is_collapsed("saved"));
        c.dispatch(SessionIntent::SetTreeCollapsed { id: "saved", collapsed: false }, false, 0)
            .unwrap();
        assert!(!c.view.is_collapsed("saved"));
        // 自动保存条目转用户保存：库变化 + 光标/菜单清空
        let changed = c
            .dispatch(
                SessionIntent::MoveAutoToSaved { index: 0, name: "Auto".to_string() },
                false,
                0,
            )
            .unwrap()
            .changed;
        assert!(changed);
        let snap = c.catalog.snapshot();
        assert_eq!(snap.auto.len(), 0);
        assert_eq!(snap.saved.len(), 2);
        assert_eq!(c.view.tree_cursor(), None);
        // 删除用户保存条目
        c.dispatch(SessionIntent::SelectTreeRow(1), false, 0).unwrap();
        let changed = c
            .dispatch(SessionIntent::DeleteEntry(RecordRef { saved: true, index: 1 }), false, 0)
            .unwrap()
            .changed;
        assert!(changed);
        assert_eq!(c.catalog.saved().len(), 1);
    }

    #[test]
    fn controller_pipeline_is_shell_free_and_snapshots_consistent() {
        let mut c = ctrl();
        let d = draft(ModuleKind::Folder, "Pipe", "d:/l", "d:/r");
        let out = c
            .commit_editor(EditTarget::New, &d, true, true, false, 5)
            .unwrap();
        let req = out.open.expect("open request");
        let (id, _) = c.host.push(req.kind);
        let mut doc = crate::compare::CompareDoc::new(req.kind);
        doc.set_paths_names(&req.left, &req.right);
        c.host.insert_doc(id, doc);
        assert!(c.host.activate(id));
        let t = |k: &'static str| k.to_string();
        let tabs = c.tabs_snapshot(&t);
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].id, id);
        assert_eq!(tabs[0].name, "Pipe");
        assert!(tabs[0].active);
        assert_eq!(c.active_name(&t).as_deref(), Some("Pipe"));
        // 执行 ops 构建出的删除写动作后，快照立即反映（全程无 Shell/gpui）。
        let w = crate::session::ops::SessionOps::build_delete_record(RecordRef { saved: true, index: 0 });
        assert!(c.apply_writes(&w));
        assert_eq!(c.catalog.saved().len(), 0);
    }

    #[test]
    fn tabs_snapshot_and_menu_items_come_from_controller() {
        let mut c = ctrl();
        let (a, _) = c.host.push(ModuleKind::Folder);
        let (b, _) = c.host.push(ModuleKind::Text);
        let (cc, _) = c.host.push(ModuleKind::Folder);
        let t = |k: &'static str| k.to_string();
        let tabs = c.tabs_snapshot(&t);
        assert_eq!(tabs.len(), 3);
        assert_eq!(tabs.iter().map(|x| x.id).collect::<Vec<_>>(), vec![a, b, cc]);
        assert!(tabs.iter().filter(|x| x.active).count() == 1);
        assert_eq!(c.active_name(&t), tabs.iter().find(|x| x.active).map(|x| x.name.clone()));
        // 菜单条目：中间/RIGHT 端点动态出现（不置灰），左端点没有 CLOSE_LEFT
        let items = c.tab_menu_items(&t, a);
        let labels: Vec<&str> = items.iter().map(|(l, _)| l.as_str()).collect();
        assert!(labels.contains(&keys::TAB_CLOSE) && labels.contains(&keys::TAB_CLOSE_RIGHT));
        assert!(!labels.contains(&keys::TAB_CLOSE_LEFT));
        let last = c.tab_menu_items(&t, cc);
        let labels: Vec<&str> = last.iter().map(|(l, _)| l.as_str()).collect();
        assert!(labels.contains(&keys::TAB_CLOSE_LEFT));
        assert!(!labels.contains(&keys::TAB_CLOSE_RIGHT));
        // 拖排不改 active
        let active = c.host.active();
        assert!(c.reorder_tab(cc, 0));
        assert_eq!(c.host.active(), active);
        assert_eq!(c.host.stack()[0].id, cc);
    }
}
