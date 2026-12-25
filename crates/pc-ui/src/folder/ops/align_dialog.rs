//! 对齐类对话框（**粘贴 / 删除共用一个三段壳**，P7b-2 / P7b-3）。
//!
//! 为什么与同步类的 `copy_dialog` 是两个窗口类型、而不是一个带开关的通用窗口：
//!
//! - **判据不一样**（这是根本原因）。复制有三档磁盘、覆盖方式、先删旧复选框；
//!   粘贴是"只补缺 + 需要先删的重名项单列一段"；删除是"回收站不可用要改问一句"。
//!   塞进一个类型，每个 `if` 都是一次"两个业务互相认识"。
//! - 共用的是**壳**，不是逻辑：面板 [`crate::progress::dialog_panel`]、进度块
//!   [`crate::progress::progress_block`]、可滚清单 [`crate::progress::scroll_list`]、
//!   进度数据 [`crate::progress::OpProgress`] 全部来自公共件。
//!
//! 于是"改一处、两个窗口一起改"只发生在**样式与进度**上；业务文案与流程各在各的。
//!
//! 三段：确认 → 执行（进度/取消）→ 结果。窗口关掉即取消（`Drop` 立旗）。

use gpui::*;
use pc_core::align_ops::{DeleteMode, DeleteReport, PasteDest, PasteReport};
use pc_core::bytes::human;
use pc_core::command::SessionId;
use pc_core::lang::{keys, LangPack};
use pc_core::{DumpState, FontRole, Role};

use crate::folder::ops::align_txn::{
    AlignConfirm, AlignResult, AlignStart, Kind,
};
use crate::folder::ops::slot::WriteTicket;
use crate::folder::ops::{AlignTxn, TxnPhase};
use crate::foundation::dialog_keys::{self, K_CANCEL, K_CLOSE, K_DELETE, K_YES};
use crate::i18n::{tf, I18n};
use crate::{Metrics, Shell, Theme};

pub(crate) struct AlignDialogWindow {
    i18n: I18n,
    theme: Theme,
    metrics: Metrics,
    ui_family: SharedString,
    focus_handle: FocusHandle,
    shell: WeakEntity<Shell>,
    /// 打开它的会话（P-01：回调只回该会话控制器）。
    owner: SessionId,

    /// 写事务纯状态机（O-02）：阶段/参数/预演/进度与取消令牌/结果都在这里。
    txn: AlignTxn,
    /// 结果段那个「以后顺利完成时不再提示」当前的勾选态（初值来自配置）。
    hide_results: bool,
    list_scroll: ScrollHandle,
    /// 唯一写事务槽的票据：窗口销毁（`Drop`）即归还，忙拒从头到尾只认这一个槽。
    _write_ticket: Option<WriteTicket>,
}

impl AlignDialogWindow {
    /// 配置变更（主题 / 密度 / 字体）后由所属域控制器/门面转交新样式。
    pub(crate) fn set_style(&mut self, style: &crate::ViewStyle) {
        self.theme = style.theme;
        self.metrics = style.metrics;
        self.ui_family = style.ui_family.clone();
    }

    /// 执行段是否在跑（异步验收静止判据用）。
    pub(crate) fn is_running(&self) -> bool {
        self.txn.phase() == TxnPhase::Running
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        kind: Kind,
        paste_plan: Option<PasteReport>,
        delete_plan: Option<DeleteReport>,
        hide_results: bool,
        pack: LangPack,
        theme: Theme,
        metrics: Metrics,
        ui_family: SharedString,
        focus_handle: FocusHandle,
        shell: WeakEntity<Shell>,
        owner: SessionId,
        ticket: Option<WriteTicket>,
        cx: &mut Context<Self>,
    ) -> Self {
        let txn = AlignTxn::new(kind, paste_plan, delete_plan);
        Self {
            i18n: I18n::new(pack),
            theme,
            metrics,
            ui_family,
            focus_handle,
            shell,
            owner,
            txn,
            hide_results,
            list_scroll: ScrollHandle::new(),
            _write_ticket: ticket,
        }
        .tap_notify(cx)
    }

    /// 开局补一帧重绘：首帧布局是零尺寸，滚动条量不出来（与复制窗口同款）。
    fn tap_notify(self, cx: &mut Context<Self>) -> Self {
        let id = cx.entity().entity_id();
        cx.defer(move |app| app.notify(id));
        self
    }

    fn is_paste(&self) -> bool {
        self.txn.is_paste()
    }

    fn title_key(&self) -> &'static str {
        match self.txn.phase() {
            TxnPhase::Confirm => {
                if self.is_paste() {
                    if self.txn.blocked().is_some() || self.txn.nothing() {
                        keys::DLG_PASTE_TITLE_BLOCKED
                    } else {
                        keys::DLG_PASTE_TITLE_CONFIRM
                    }
                } else if self.asks_permanent() {
                    keys::DLG_DELETE_TITLE_ASK
                } else if self.txn.delete_mode() == Some(DeleteMode::Permanent) {
                    keys::DLG_DELETE_TITLE_PERMANENT
                } else {
                    keys::DLG_DELETE_TITLE_CONFIRM
                }
            }
            TxnPhase::Running => {
                if self.is_paste() {
                    keys::DLG_PASTE_TITLE_RUNNING
                } else {
                    keys::DLG_DELETE_TITLE_RUNNING
                }
            }
            TxnPhase::Done => {
                let cancelled = self
                    .txn
                    .paste_done()
                    .map(|r| r.cancelled)
                    .or_else(|| self.txn.delete_done().map(|r| r.cancelled))
                    .unwrap_or(false);
                let ok = self
                    .txn
                    .paste_done()
                    .map(|r| r.ok)
                    .or_else(|| self.txn.delete_done().map(|r| r.ok))
                    .unwrap_or(false);
                match (self.is_paste(), cancelled, ok) {
                    (true, true, _) => keys::DLG_PASTE_TITLE_CANCELLED,
                    (true, false, true) => keys::DLG_PASTE_TITLE_DONE,
                    (true, false, false) => keys::DLG_PASTE_TITLE_FAILED,
                    (false, true, _) => keys::DLG_DELETE_TITLE_CANCELLED,
                    (false, false, true) => keys::DLG_DELETE_TITLE_DONE,
                    (false, false, false) => keys::DLG_DELETE_TITLE_FAILED,
                }
            }
        }
    }

    fn asks_permanent(&self) -> bool {
        self.txn.asks_permanent()
    }

    /// 点了「是 / 确定删除」。
    pub(crate) fn confirm(&mut self, cx: &mut Context<Self>, window: &mut Window) {
        let AlignStart { job, cancel } = match self.txn.confirm() {
            AlignConfirm::Start(start) => start,
            AlignConfirm::Ignored => return,
        };
        // 结果段只有几行，留着确认段的高度会是一大片空窗。
        // **必须在阶段切换这一刻缩**（在 `render` 里调 `resize` 实测无效）。
        // 高度按 Running 段的内容估，不再写死 320。
        // `fit()` 给的是客户区高度，`resize` 收的也是客户区高度，直接给。
        window.resize(size(px(crate::progress::DLG_W), px(self.fit())));

        crate::folder::ops::dialog_run::spawn_align_job(
            cx,
            AlignStart { job, cancel },
            |view: &mut AlignDialogWindow, p, paint| view.txn.on_progress(p, paint),
            |view, result, cx| view.finish(result, cx),
        );

        cx.notify();
    }

    /// 诊断（dump 模式）用：同步跑完执行与收尾，快照不等后台线程。
    /// 与 `confirm` 共用状态机、core 函数与 `finish`，只省掉线程与进度事件。
    pub(crate) fn confirm_sync(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(AlignResult, String, String, Vec<String>)> {
        let AlignStart { job, cancel } = match self.txn.confirm() {
            AlignConfirm::Start(start) => start,
            AlignConfirm::Ignored => return None,
        };
        let mut on = |_p: pc_core::CopyProgress| {};
        let result = crate::folder::ops::dialog_run::run_align_job_sync(
            AlignStart { job, cancel },
            &mut on,
        );
        let root = self.txn.list_root().to_string();
        let dst_root = self.txn.dst_root().to_string();
        let planned = self.txn.planned_paths();
        let result = self.txn.finish(result);
        cx.notify();
        // 同复制窗：调用方正在 Shell 更新里，结果交回去由调用方落盘（避免 double lease）。
        Some((result, root, dst_root, planned))
    }

    fn cancel_running(&mut self, cx: &mut Context<Self>) {
        self.txn.cancel();
        cx.notify();
    }

    fn finish(&mut self, result: AlignResult, cx: &mut Context<Self>) {
        let shell = self.shell.clone();
        let owner = self.owner;
        // 日志里要绝对路径：失败明细写的是"盘上哪一个文件"，不是树内位置。
        let root = self.txn.list_root().to_string();
        let dst_root = self.txn.dst_root().to_string();
        let planned = self.txn.planned_paths();
        match self.txn.finish(result) {
            AlignResult::Paste(r) => {
                let _ = shell.update(cx, |shell, cx| {
                    shell.finish_paste(owner, r, &root, &dst_root, &planned, cx)
                });
            }
            AlignResult::Delete(r) => {
                let _ = shell.update(cx, |shell, cx| {
                    shell.finish_delete(owner, r, &root, &planned, cx)
                });
            }
        }
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, _cx: &mut Context<Self>) {
        if self.txn.phase() == TxnPhase::Running {
            return;
        }
        window.remove_window();
    }
}

impl DumpState for AlignDialogWindow {
    /// 粘贴 / 删除窗口的状态快照。口径同复制窗口：只报运行时字段。
    fn dump_state(&self) -> serde_json::Value {
        self.txn.dump()
    }
}

impl Drop for AlignDialogWindow {
    /// 关窗 = 取消这次操作（后台按块查旗、回滚，不留半成品）。
    fn drop(&mut self) {
        self.txn.dismiss();
    }
}

impl Focusable for AlignDialogWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for AlignDialogWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let small = theme.font_size(FontRole::Small);
        let body = theme.font_size(FontRole::Body);
        let gap = px(self.metrics.gap.value());
        let title = self.i18n.t(self.title_key()).to_string();
        // 标题栏跟着阶段走：任务栏与 Alt+Tab 里看到的也是"正在粘贴 / 粘贴完成"。
        window.set_window_title(&title);

        let headline = self.headline();
        let facts = self.facts();
        let danger = self.danger();
        let (list_title, list_rows) = self.list();
        let running = if self.txn.phase() == TxnPhase::Running {
            Some(match self.txn.job().as_ref() {
                Some(j) => crate::progress::progress_block(&theme, &self.metrics, &self.i18n, 700.0, j),
                None => div().into_any_element(),
            })
        } else {
            None
        };
        let result = self.result_block(cx);
        let buttons = self.buttons(cx);

        let content = div()
            .flex()
            .flex_col()
            .gap(gap)
            .children(headline.map(|h| {
                div()
                    .text_size(px(body))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(h)
            }))
            .children(danger.map(|d| {
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::Danger)))
                    .child(d)
            }))
            .children(facts.map(|f| {
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(f)
            }))
            .children(list_title.map(|t| {
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(t)
            }))
            .children(list_rows)
            .children(running)
            .children(result)
            .into_any_element();

        let panel = crate::progress::dialog_panel(
            &theme,
            &self.metrics,
            &self.ui_family,
            title,
            content,
            buttons,
            Some(self.focus_handle.clone()),
        );
        div()
            .size_full()
            .on_key_down(cx.listener(
                |this: &mut Self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>| {
                    this.handle_key(ev, window, cx);
                },
            ))
            .child(panel)
    }
}

impl AlignDialogWindow {
    fn headline(&self) -> Option<String> {
        match self.txn.phase() {
            TxnPhase::Confirm if self.txn.nothing() => Some(self.i18n.t(keys::DLG_PASTE_NOTHING).to_string()),
            TxnPhase::Confirm if self.is_paste() => {
                Some(self.i18n.t(keys::DLG_PASTE_BODY_CONFIRM).to_string())
            }
            TxnPhase::Confirm if self.asks_permanent() => {
                // 回收站不可用：**这一句必须先在文件还在的时候说**。
                Some(self.i18n.t(keys::DLG_DELETE_BODY_ASK).to_string())
            }
            TxnPhase::Confirm if self.txn.delete_mode() == Some(DeleteMode::Permanent) => {
                Some(self.i18n.t(keys::DLG_DELETE_BODY_PERMANENT).to_string())
            }
            TxnPhase::Confirm
                if self.txn.delete_mode() == Some(DeleteMode::RecycleElsePermanent) =>
            {
                Some(self.i18n.t(keys::DLG_DELETE_BODY_FALLBACK).to_string())
            }
            TxnPhase::Confirm => Some(self.i18n.t(keys::DLG_DELETE_BODY_CONFIRM).to_string()),
            TxnPhase::Running => Some(
                self.i18n
                    .t(if self.is_paste() {
                        keys::DLG_PASTE_BODY_RUNNING
                    } else {
                        keys::DLG_DELETE_TITLE_RUNNING
                    })
                    .to_string(),
            ),
            TxnPhase::Done => None,
        }
    }

    /// 事实块：统计 + 磁盘（粘贴）/ 体量（删除）。
    fn facts(&self) -> Option<String> {
        if self.txn.phase() != TxnPhase::Confirm {
            return None;
        }
        let mut lines: Vec<String> = Vec::new();
        if let Some(p) = &self.txn.paste_plan() {
            let c = p.counts;
            lines.push(tf!(self.i18n, keys::FACTS_NEW_FILES, c.new));
            lines.push(tf!(self.i18n, keys::FACTS_DIRS, c.dirs));
            if c.moved > 0 {
                lines.push(tf!(self.i18n, keys::DLG_PASTE_MOVED, c.moved));
            }
            if c.blocked > 0 {
                lines.push(tf!(self.i18n, keys::DLG_PASTE_BLOCKED_ROW, c.blocked));
            }
            if c.conflicts > 0 {
                lines.push(tf!(self.i18n, keys::FACTS_CONFLICTS, c.conflicts));
            }
            if c.missing > 0 {
                lines.push(tf!(self.i18n, keys::FACTS_MISSING, c.missing));
            }
            lines.push(tf!(self.i18n, keys::FACTS_BYTES, human(p.bytes)));
            if p.disk.total > 0 {
                lines.push(tf!(
                    self.i18n,
                    keys::FACTS_DISK,
                    human(p.disk.free),
                    human(p.disk.after),
                    human(p.disk.total)
                ));
                if p.disk.low {
                    lines.push(self.i18n.t(keys::FACTS_DISK_LOW).to_string());
                }
            }
            // **落点必须写在确认框上**（2026-11-08）：用户在这一屏要确认的
            // 第一件事就是"粘到哪儿"，而不是"粘几个"。
            lines.push(self.target_line());
            // 处理方式那两句是**对齐类的招牌**（与同步类的"覆盖方式"完全不同）：
            // 不覆盖、不备份，需要替换请先删。
            lines.push(self.i18n.t(keys::DLG_PASTE_MODE).to_string());
            lines.push(self.i18n.t(keys::DLG_PASTE_NO_BACKUP).to_string());
            // 对齐类粘贴不覆盖：完成后可撤销（只撤一步）。
            lines.push(self.i18n.t(keys::DLG_PASTE_UNDO_NOTE).to_string());
        } else if let Some(d) = &self.txn.delete_plan() {
            lines.push(tf!(
                self.i18n,
                keys::DLG_DELETE_TOTALS,
                d.files,
                d.dirs,
                human(d.bytes)
            ));
            if d.missing > 0 {
                lines.push(tf!(self.i18n, keys::DLG_DELETE_PLAN_MISSING, d.missing));
            }
            // 位置都支持回收站、且当前档位不会走永久删除：删除后可从回收站还原（只撤一步）。
            if !self.txn.has_unavailable()
                && matches!(
                    self.txn.delete_mode(),
                    Some(DeleteMode::Recycle) | Some(DeleteMode::RecycleElsePermanent)
                )
            {
                lines.push(self.i18n.t(keys::DLG_DELETE_UNDO_NOTE).to_string());
            }
        }
        Some(lines.join("\n"))
    }

    /// 「粘贴到：左侧 / sub」这一行。落点由入口定好，这里只负责说出来。
    fn target_line(&self) -> String {
        let Kind::Paste(a) = &self.txn.kind() else {
            return String::new();
        };
        let side = self.i18n.t(if a.dst == 0 {
            keys::SIDE_WORD_LEFT
        } else {
            keys::SIDE_WORD_RIGHT
        });
        let what = match &a.dest {
            PasteDest::Mirror => self.i18n.t(keys::DLG_PASTE_TARGET_MIRROR).to_string(),
            PasteDest::Into(dir) if dir.is_empty() => {
                self.i18n.t(keys::DLG_PASTE_TARGET_ROOT).to_string()
            }
            PasteDest::Into(dir) => dir.clone(),
        };
        // **整句带参数**，不在代码里拼冒号与空格：中文是「粘贴到：右侧 / …」，
        // 英文是「Paste to right side / …」——冒号后要不要空格是语言的事。
        // （早先写成 `t(key) + side`，英文就拼出了「Paste toright side」。）
        tf!(self.i18n, keys::DLG_PASTE_TARGET, side, what)
    }

    /// 危险提示（磁盘不够 / 回收站不可用）。
    fn danger(&self) -> Option<String> {
        if let Some(b) = &self.txn.blocked() {
            return Some(self.i18n.m(b));
        }
        if self.txn.phase() == TxnPhase::Confirm {
            // 含永久删除项：整批都不提供撤销（操作前说清；想保留可撤销的项请分批）。
            if self.asks_permanent() {
                let ask = self.i18n.t(keys::DLG_DELETE_TITLE_ASK).to_string();
                let no_undo = self.i18n.t(keys::DLG_DELETE_UNDO_MIXED).to_string();
                return Some(format!("{ask}\n{no_undo}"));
            }
            match self.txn.delete_mode() {
                Some(DeleteMode::Permanent) => {
                    return Some(self.i18n.t(keys::DLG_DELETE_UNDO_PERMANENT_MODE).to_string());
                }
                Some(DeleteMode::RecycleElsePermanent) if self.txn.has_unavailable() => {
                    return Some(self.i18n.t(keys::DLG_DELETE_UNDO_MIXED).to_string());
                }
                _ => {}
            }
        }
        None
    }

    /// 清单/失败行要用的根：**清单里写的是源侧那个真实文件在哪**。
    ///
    /// 粘贴的清单是源 rel（要搬到目标去），删除的清单就是那一侧。两种都取
    /// "用户此刻在表格里看到的那棵树"的根——他核对的是盘上那个文件。
    fn list_root(&self) -> &str {
        match &self.txn.kind() {
            Kind::Paste(a) => &a.src_root,
            Kind::Delete(a) => &a.root,
        }
    }

    /// 清单里的**每一行文字**（绝对路径）。
    ///
    /// 单独抽出来是因为**窗口高度按它的行数估**（`fit`）：清单行数与实际渲染
    /// 必须是同一个数，否则窗口会比内容高一截或矮一行（矮了就裁字）。
    fn list_lines(&self) -> Vec<String> {
        if self.txn.phase() != TxnPhase::Confirm {
            return Vec::new();
        }
        let mut rows: Vec<String> = Vec::new();
        if let (Some(p), Kind::Paste(a)) = (&self.txn.paste_plan(), &self.txn.kind()) {
            rows.extend(
                p.planned
                    .iter()
                    .map(|rel| crate::progress::abs_line(&a.src_root, rel)),
            );
            // 被同名项挡住的**单列一段**：给用户的指令是"去删文件"，
            // 与"程序按门槛跳过"是两件事（04-§11.6.1）。
            if !p.blocked_list.is_empty() {
                rows.push(String::new());
                rows.push(self.i18n.t(keys::DLG_PASTE_BLOCKED_HINT).to_string());
                // 这一段的语义与上面相反：要删的是**目标侧**那个同名项，
                // 所以这里用目标根（`dst_root`）。
                rows.extend(
                    p.blocked_list
                        .iter()
                        .map(|rel| crate::progress::abs_line(&a.dst_root, rel)),
                );
            }
        } else if let Some(d) = &self.txn.delete_plan() {
            let root = self.list_root().to_string();
            for it in &d.items {
                let path = crate::progress::abs_line(&root, &it.rel);
                if it.is_dir {
                    rows.push(tf!(
                        self.i18n,
                        keys::DLG_LIST_DIR_ROW,
                        path,
                        it.files,
                        human(it.bytes)
                    ));
                } else if it.missing {
                    rows.push(tf!(self.i18n, keys::DLG_LIST_GONE_ROW, path));
                } else {
                    rows.push(tf!(self.i18n, keys::DLG_LIST_FILE_ROW, path, human(it.bytes)));
                }
            }
        }
        // 对齐类的清单可能很长（整棵目录），最多渲染 200 行：
        // 完整清单已经在日志里，窗口不为了"看一眼"卡死。
        const MAX_ROWS: usize = 200;
        if rows.len() > MAX_ROWS {
            let total = rows.len();
            rows.truncate(MAX_ROWS);
            rows.push(tf!(self.i18n, keys::DLG_LIST_TRUNCATED, total));
        }
        rows
    }

    /// 主清单（真正会被粘贴 / 删除的那些）是不是空的。
    ///
    /// 只有「被同名项挡住」那一段时**不画标题**：那些项目根本不会被动，
    /// 顶着「将粘贴：」的标题会让人以为它们也要粘过去。
    fn list_has_main(&self) -> bool {
        if self.txn.phase() != TxnPhase::Confirm {
            return false;
        }
        match self.txn.kind() {
            Kind::Paste(_) => self
                .txn
                .paste_plan()
                .is_some_and(|p| !p.planned.is_empty()),
            Kind::Delete(_) => self
                .txn
                .delete_plan()
                .is_some_and(|d| !d.items.is_empty()),
        }
    }

    /// 清单区：`(标题, 可滚清单)`。
    fn list(&self) -> (Option<String>, Option<AnyElement>) {
        let title = if self.list_has_main() {
            Some(match &self.txn.kind() {
                Kind::Paste(_) => self.i18n.t(keys::DLG_PASTE_LIST_TITLE).to_string(),
                Kind::Delete(_) => self.i18n.t(keys::DLG_DELETE_LIST_TITLE).to_string(),
            })
        } else {
            None
        };
        let rows = self.list_lines();
        if rows.is_empty() {
            return (title, None);
        }
        (
            title,
            Some(crate::progress::scroll_list(
                &self.theme,
                "align-dialog-items",
                rows,
                &self.list_scroll,
            )),
        )
    }

    /// 这个窗口**此刻**应有的高度（按内容估）。
    ///
    /// 与复制窗口同一套口径（`progress::fit_height`），内容源也取自本窗口
    /// 真正会画的那几个函数（headline / danger / facts / list_lines / 结果段），
    /// 所以"算多高"不会与"画什么"对不上。
    pub(crate) fn fit(&self) -> f32 {
        let theme = self.theme;
        let small = FontRole::Small;
        let gap = self.metrics.gap.value();
        let mut blocks: Vec<(FontRole, usize)> = Vec::new();
        let mut list_rows: Option<usize> = None;
        let mut extra = 0.0_f32;
        let rows_of = |text: &str| crate::progress::text_rows(&theme, small, text);

        // 正文那一行：确认 / 执行中都有；结果段由摘要担任（`headline` 返回 None）。
        if self.headline().is_some() {
            blocks.push((FontRole::Body, 1));
        }
        match self.txn.phase() {
            TxnPhase::Confirm => {
                if let Some(d) = self.danger() {
                    blocks.push((small, rows_of(&d)));
                }
                if let Some(f) = self.facts() {
                    blocks.push((small, rows_of(&f)));
                }
                if self.list_has_main() {
                    blocks.push((small, 1)); // 清单标题
                }
                let rows = self.list_lines().len();
                if rows > 0 {
                    list_rows = Some(rows);
                }
            }
            TxnPhase::Running => {
                // 进度块 = 8px 的条 + 三行小字。
                blocks.push((small, 3));
                extra += 8.0 + gap * 2.0;
            }
            TxnPhase::Done => {
                // 摘要 + 最多 6 条失败（与 `result_block` 的上限一致）。
                let lines = if let Some(p) = &self.txn.paste_done() {
                    1 + p.failures.len().min(6)
                } else if let Some(d) = &self.txn.delete_done() {
                    1 + usize::from(!d.guarded_list.is_empty()) + d.failures.len().min(6)
                } else {
                    0
                };
                if lines > 0 {
                    blocks.push((small, lines));
                }
            }
        }

        crate::progress::fit_height(&theme, &self.metrics, &blocks, list_rows, extra)
    }

    /// 结果段：摘要 + 逐条失败。
    fn result_block(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.txn.phase() != TxnPhase::Done {
            return None;
        }
        let small = self.theme.font_size(FontRole::Small);
        let theme = self.theme;
        let mut block = div().flex().flex_col().gap(px(self.metrics.gap.value()));
        if let Some(p) = &self.txn.paste_done() {
            block = block.child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(paste_summary(p, &self.i18n)),
            );
            for f in p.failures.iter().take(6) {
                block = block.child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::Danger)))
                        .child(tf!(
                            self.i18n,
                            keys::ERR_WITH_REL,
                            crate::progress::abs_line(self.list_root(), &f.rel),
                            self.i18n.m(&f.reason)
                        )),
                );
            }
        } else if let Some(d) = &self.txn.delete_done() {
            block = block.child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(delete_summary(d, &self.i18n)),
            );
            if !d.guarded_list.is_empty() {
                block = block.child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::Warn)))
                        .child(tf!(
                            self.i18n,
                            keys::DLG_DELETE_GUARDED_HINT,
                            d.guarded_list.join(self.i18n.t(keys::LIST_SEP_WIDE))
                        )),
                );
            }
            for f in d.failures.iter().take(6) {
                block = block.child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::Danger)))
                        .child(tf!(
                            self.i18n,
                            keys::ERR_WITH_REL,
                            crate::progress::abs_line(self.list_root(), &f.rel),
                            self.i18n.m(&f.reason)
                        )),
                );
            }
        }
        // 「以后顺利完成时不再提示」：只在这个结果干净时给（异常结果勾了也不会静默）。
        if self.done_is_clean() {
            block = block.child(self.hide_results_row(cx));
        }
        Some(block.into_any_element())
    }

    /// 这次粘贴/删除的结果干净吗 —— 只有干净的才允许被"不再提示"吞掉。
    fn done_is_clean(&self) -> bool {
        self.txn.done_is_clean()
    }

    /// 「以后顺利完成时不再提示」那一行。勾上立刻写配置，下次起生效。
    fn hide_results_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let small = theme.font_size(FontRole::Small);
        let checked = self.hide_results;
        let on_click = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                this.hide_results = !this.hide_results;
                let on = this.hide_results;
                let shell = this.shell.clone();
                let _ = shell.update(cx, |shell, cx| {
                    shell.set_ui_flag("ui.hide_result_dialogs", on, cx)
                });
                cx.notify();
            },
        );
        let box_role = if checked { Role::Accent } else { Role::Border };
        let fill = if checked { Role::Accent } else { Role::Surface };
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(self.metrics.gap.value()))
            .on_mouse_down(MouseButton::Left, on_click)
            .child(
                div()
                    .w(px(14.0))  // g8-ok: 勾选框方块 14px：符号尺寸，不随字号变
                    .h(px(14.0))  // g8-ok: 勾选框方块 14px
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(theme.color(box_role)))
                    .bg(rgb(theme.color(fill))),
            )
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(self.i18n.t(keys::DLG_HIDE_RESULTS).to_string()),
            )
            .into_any_element()
    }

    fn buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        match self.txn.phase() {
            TxnPhase::Confirm if self.txn.blocked().is_some() || self.txn.nothing() => {
                out.push(self.button(
                    K_CLOSE,
                    self.i18n.t(keys::DLG_COPY_CLOSE).to_string(),
                    cx,
                    |this, cx, window| this.close(window, cx),
                ));
            }
            TxnPhase::Confirm => {
                out.push(self.button(
                    K_CANCEL,
                    self.i18n.t(keys::PROMPT_CANCEL).to_string(),
                    cx,
                    |this, cx, window| this.close(window, cx),
                ));
                let (key, label) = if self.is_paste() {
                    (K_YES, self.i18n.t(keys::PROMPT_YES).to_string())
                } else if self.asks_permanent()
                    || self.txn.delete_mode() == Some(DeleteMode::Permanent)
                {
                    (
                        K_DELETE,
                        self.i18n.t(keys::DLG_DELETE_FORCE).to_string(),
                    )
                } else {
                    (K_DELETE, self.i18n.t(keys::DLG_DELETE_OK).to_string())
                };
                out.push(self.button(key, label, cx, |this, cx, window| {
                    this.confirm(cx, window)
                }));
            }
            TxnPhase::Running => {
                out.push(self.button(
                    K_CANCEL,
                    self.i18n.t(keys::PROMPT_CANCEL).to_string(),
                    cx,
                    |this, cx, _window| this.cancel_running(cx),
                ));
            }
            TxnPhase::Done => {
                out.push(self.button(
                    K_CLOSE,
                    self.i18n.t(keys::DLG_COPY_CLOSE).to_string(),
                    cx,
                    |this, cx, window| this.close(window, cx),
                ));
            }
        }
        out
    }

    /// 按钮字母快捷键 / 回车 / Esc 的统一入口（与鼠标按钮走同一条动作）。
    fn handle_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let phase = self.txn.phase();
        let key = ev.keystroke.key.as_str();
        let close_only = phase == TxnPhase::Done
            || (phase == TxnPhase::Confirm
                && (self.txn.blocked().is_some() || self.txn.nothing()));
        if key == "escape" {
            if phase == TxnPhase::Running {
                self.cancel_running(cx);
            } else {
                self.close(window, cx);
            }
            cx.stop_propagation();
            return;
        }
        if key == "enter" {
            match phase {
                TxnPhase::Confirm if !close_only => self.confirm(cx, window),
                TxnPhase::Confirm | TxnPhase::Done => self.close(window, cx),
                TxnPhase::Running => {}
            }
            cx.stop_propagation();
            return;
        }
        if phase == TxnPhase::Running {
            if dialog_keys::matches(ev, K_CANCEL, false) {
                self.cancel_running(cx);
                cx.stop_propagation();
            }
            return;
        }
        if close_only {
            if dialog_keys::matches(ev, K_CLOSE, false) {
                self.close(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        // Confirm 正常段：取消 + 主操作（粘贴是 Y，删除是 D）。
        if dialog_keys::matches(ev, K_CANCEL, false) {
            self.close(window, cx);
            cx.stop_propagation();
        } else if self.is_paste() && dialog_keys::matches(ev, K_YES, false) {
            self.confirm(cx, window);
            cx.stop_propagation();
        } else if !self.is_paste() && dialog_keys::matches(ev, K_DELETE, false) {
            self.confirm(cx, window);
            cx.stop_propagation();
        }
    }

    /// 一个按钮（统一按钮外观见 `common::button::button_base`）。
    fn button(
        &self,
        key: char,
        label: String,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Context<Self>, &mut Window) + 'static,
    ) -> AnyElement {
        let theme = self.theme;
        let handler = cx.listener(
            move |this: &mut Self,
                _ev: &MouseDownEvent,
                window: &mut Window,
                cx: &mut Context<Self>| {
                action(this, cx, window);
                cx.notify();
            },
        );
        crate::foundation::button::button_base(theme, true)
            .child(dialog_keys::label_element(key, &label, false))
            .on_mouse_down(MouseButton::Left, handler)
            .into_any_element()
    }
}
/// 粘贴摘要（日志与结果段共用）。**可以带数字**——它是给人看的记录，不是提示句。
pub(crate) fn paste_summary(r: &PasteReport, i18n: &I18n) -> String {
    let c = r.counts;
    let mut parts = vec![tf!(i18n, keys::STAT_NEW, c.new)];
    if c.moved > 0 {
        parts.push(tf!(i18n, keys::DLG_PASTE_MOVED_SHORT, c.moved));
    }
    if c.dirs > 0 {
        parts.push(tf!(i18n, keys::STAT_DIRS, c.dirs));
    }
    if c.blocked > 0 {
        parts.push(tf!(i18n, keys::DLG_PASTE_BLOCKED_SHORT, c.blocked));
    }
    if c.conflicts > 0 {
        parts.push(tf!(i18n, keys::STAT_CONFLICTS, c.conflicts));
    }
    if c.missing > 0 {
        parts.push(tf!(i18n, keys::STAT_MISSING, c.missing));
    }
    parts.push(tf!(i18n, keys::STAT_BYTES, human(r.bytes)));
    if r.pruned > 0 {
        parts.push(tf!(i18n, keys::DLG_ALIGN_PRUNED, r.pruned));
    }
    if !r.sources_kept.is_empty() {
        parts.push(tf!(i18n, keys::DLG_PASTE_SOURCES_KEPT, r.sources_kept.len()));
    }
    parts.join(i18n.t(keys::LIST_SEP))
}

/// 删除摘要。
pub(crate) fn delete_summary(r: &DeleteReport, i18n: &I18n) -> String {
    let mut parts = Vec::new();
    if r.recycled > 0 {
        parts.push(tf!(i18n, keys::DLG_DELETE_RECYCLED, r.recycled));
    }
    if r.purged > 0 {
        parts.push(tf!(i18n, keys::DLG_DELETE_PURGED, r.purged));
    }
    if r.forced > 0 {
        parts.push(tf!(i18n, keys::DLG_DELETE_FORCED, r.forced));
    }
    if r.missing > 0 {
        parts.push(tf!(i18n, keys::DLG_DELETE_MISSING, r.missing));
    }
    if r.guarded > 0 {
        parts.push(tf!(i18n, keys::DLG_DELETE_GUARDED, r.guarded));
    }
    if r.failed > 0 {
        parts.push(tf!(i18n, keys::DLG_DELETE_FAILED, r.failed));
    }
    if r.pruned > 0 {
        parts.push(tf!(i18n, keys::DLG_ALIGN_PRUNED, r.pruned));
    }
    parts.push(tf!(
        i18n,
        keys::DLG_DELETE_TOTALS,
        r.files,
        r.dirs,
        human(r.bytes)
    ));
    parts.join(i18n.t(keys::LIST_SEP))
}
