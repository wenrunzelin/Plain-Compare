//! **异步快照模式**（`--dump-state` 默认；`--dump-state-sync` 是旧同步口径的保留入口）：
//! 判据不再走 `dump_mode` 同步旁路，而是开真窗口、跑真实 UI 异步路径，再按
//! 「阶段 + 静止屏障」等后台做完才写快照退出。
//!
//! 口径：
//! - 启动闭包只负责**开会话**（打开是异步的：路径校验 → 文本读盘 / 目录扫描）；
//! - 其余诊断按依赖分成 5 个动作阶段，阶段之间等 `Shell::async_busy` 连续两拍为假
//!   （`pending_async` 计数 + 文档校验/扫描/升级/投影/文本 IO + 操作窗执行段）；
//! - 等待期间若提示窗开着且给了 `--diag-prompt-button`，按同一条 `resolve → on_prompt_result`
//!   路径作答（不旁路）；`--diag-save-confirm` 由保存入口自己消费；
//! - 静止后 `write_dump` 写完即 `quit`；超时（60s）兜底也写快照并在 stderr 留一行，
//!   避免判据永远挂住。

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::*;
use pc_core::command::CommandId;
use pc_core::prompt::PromptButton;
use pc_core::ConflictMode;

use crate::Shell;

/// 异步快照要排的诊断（只含"打开之后"的项；开会话在启动闭包里已做）。
pub(crate) struct AsyncDumpPlan {
    pub path: PathBuf,
    pub persist: bool,
    pub diag_dispatch: Vec<CommandId>,
    // 阶段 0：展开 / 目标侧 / 过滤器（触发后台投影）
    pub diag_toggle: Vec<String>,
    pub diag_expand: Vec<String>,
    pub diag_side: Option<bool>,
    pub diag_filter: Option<String>,
    // 阶段 1：选中 / 双击 / 选中后再展开 / 造基线
    pub diag_select: Vec<String>,
    pub diag_dbl_row: Option<usize>,
    pub diag_expand_after: Vec<String>,
    pub diag_touch: Vec<String>,
    // 阶段 2：地址栏（后台校验 → 重建）
    pub diag_addr: Vec<String>,
    // 阶段 3：刷新 / 首疑时间 / 选中后换过滤
    pub diag_refresh: Vec<String>,
    pub diag_shift_orig: Vec<String>,
    pub diag_filter_after: Option<String>,
    // 阶段 4：导航/查找/按键/灌行/文本现场/会话操作/操作框/编辑窗
    pub diag_nav: Vec<String>,
    pub diag_find: Option<String>,
    pub diag_key: Vec<String>,
    pub diag_find_step: Option<bool>,
    pub diag_big_rows: Option<usize>,
    pub diag_log_lines: Option<u32>,
    pub diag_detach: Option<usize>,
    pub diag_caret: Option<String>,
    pub diag_text_sel: Option<String>,
    pub diag_line_op: Option<String>,
    pub diag_copy_sel: bool,
    pub diag_activate: Vec<usize>,
    pub diag_tab_menu: Option<usize>,
    pub diag_filter_flyout: bool,
    pub diag_edit: Vec<(bool, usize)>,
    pub diag_copy: Option<usize>,
    pub diag_copy_mode: ConflictMode,
    pub diag_align: Option<String>,
    pub diag_ctx: Option<String>,
}

impl AsyncDumpPlan {
    fn has_any(&self) -> bool {
        !self.diag_dispatch.is_empty()
            || !self.diag_toggle.is_empty()
            || !self.diag_expand.is_empty()
            || self.diag_side.is_some()
            || self.diag_filter.is_some()
            || !self.diag_select.is_empty()
            || self.diag_dbl_row.is_some()
            || !self.diag_expand_after.is_empty()
            || !self.diag_touch.is_empty()
            || !self.diag_addr.is_empty()
            || !self.diag_refresh.is_empty()
            || !self.diag_shift_orig.is_empty()
            || self.diag_filter_after.is_some()
            || !self.diag_nav.is_empty()
            || self.diag_find.is_some()
            || !self.diag_key.is_empty()
            || self.diag_find_step.is_some()
            || self.diag_big_rows.is_some()
            || self.diag_log_lines.is_some()
            || self.diag_detach.is_some()
            || self.diag_caret.is_some()
            || self.diag_text_sel.is_some()
            || self.diag_line_op.is_some()
            || self.diag_copy_sel
            || !self.diag_activate.is_empty()
            || self.diag_tab_menu.is_some()
            || self.diag_filter_flyout
            || !self.diag_edit.is_empty()
            || self.diag_copy.is_some()
            || self.diag_align.is_some()
            || self.diag_ctx.is_some()
    }
}

const STEPS: usize = 5;

struct State {
    plan: AsyncDumpPlan,
    step: usize,
    /// 阶段内的子序号（逐条地址栏提交用：上一条校验/重建落定后再提交下一条）。
    sub: usize,
    idle: u32,
    started: Instant,
    prompted: bool,
}

impl Shell {
    /// 启动异步快照驱动（开真窗口后调用；驱动本身在 gpui 主循环里按 25ms 拍推进）。
    pub(crate) fn begin_async_dump(&mut self, plan: AsyncDumpPlan, cx: &mut Context<Self>) {
        crate::trace::mark("async-dump:start");
        // 只有"开会话"没有后续诊断的快照：打开落定后直接写，省掉 5 个空阶段各两拍的等待。
        let no_steps = !plan.has_any();
        let mut st = State {
            plan,
            step: if no_steps { STEPS } else { 0 },
            sub: 0,
            idle: 0,
            started: Instant::now(),
            prompted: false,
        };
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(25))
                    .await;
                let done = this
                    .update(cx, |shell, cx| shell.async_dump_step(&mut st, cx))
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    /// 一拍：作答提示 → 判静止 → 静止满两拍进下一阶段 → 全部完成写快照退出。
    /// 返回 `true` = 已写完并退出（驱动循环停）。
    fn async_dump_step(&mut self, st: &mut State, cx: &mut Context<Self>) -> bool {
        // 超时兜底：后台作业卡死时也要写快照退出（stderr 留一行便于定位卡在哪一步）。
        if st.started.elapsed() > Duration::from_secs(60) {
            eprintln!(
                "plaincompare: async-dump timeout stage={} sub={} pending_async={}",
                st.step, st.sub, self.folder_diag.pending_async_count()
            );
            return self.finish_async_dump(st, cx);
        }
        // 诊断代答：提示窗开着且指定了按钮，就走与真按钮同一条 `on_prompt_result`。
        if self.prompt.is_some() {
            if let Some(a) = pc_platform::diag::get().prompt_button {
                let req = self.prompt.clone().expect("prompt present");
                let b = match a {
                    0 => PromptButton::SaveReload,
                    1 => PromptButton::DiscardReload,
                    3 => PromptButton::Yes,
                    4 => PromptButton::No,
                    _ => PromptButton::Cancel,
                };
                let r = req.resolve(b);
                self.on_prompt_result(req, r, cx);
                st.prompted = true;
                st.idle = 0;
                return false;
            }
        }

        if self.async_busy(cx) {
            st.idle = 0;
            return false;
        }
        st.idle = st.idle.saturating_add(1);
        if st.idle < 2 {
            return false;
        }
        st.idle = 0;

        if st.step < STEPS {
            if self.run_async_dump_step(st, cx) {
                st.step += 1;
                st.sub = 0;
            }
            return false;
        }

        // 全部阶段结束且静止：写快照、退出。
        self.finish_async_dump(st, cx)
    }

    /// 写快照并退出（正常完成与超时兜底共用）。
    fn finish_async_dump(&mut self, st: &mut State, cx: &mut Context<Self>) -> bool {
        let path = st.plan.path.clone();
        let persist = st.plan.persist;
        let view = cx.entity();
        if crate::trace::on() {
            crate::trace::mark(format!(
                "async-dump:done steps={STEPS} took={}ms prompted={}",
                st.started.elapsed().as_millis(),
                st.prompted
            ));
        }
        cx.defer(move |app| {
            crate::shell_glue::write_dump(&view, app, &path, persist);
            app.quit();
        });
        true
    }

    /// 跑当前阶段的一小步；返回 `true` = 本阶段完成，可进入下一步等待。
    fn run_async_dump_step(&mut self, st: &mut State, cx: &mut Context<Self>) -> bool {
        let step = st.step;
        let plan = &st.plan;
        match step {
            0 => {
                for rel in &plan.diag_toggle {
                    self.diag_toggle_path(rel, cx);
                }
                for op in &plan.diag_expand {
                    self.diag_expand_op(op, cx);
                }
                if let Some(left) = plan.diag_side {
                    if let Some(doc) = self.active_doc_mut() {
                        doc.set_target_side(if left {
                            crate::selection::SelSide::Left
                        } else {
                            crate::selection::SelSide::Right
                        });
                    }
                }
                if let Some(key) = &plan.diag_filter {
                    self.diag_set_filter(key.clone().as_str(), cx);
                }
                true
            }
            1 => {
                for s in &plan.diag_select {
                    self.diag_select(s, cx);
                }
                if let Some(row) = plan.diag_dbl_row {
                    self.dbl_click_row(row, cx);
                }
                for op in &plan.diag_expand_after {
                    self.diag_expand_op(op, cx);
                }
                for spec in &plan.diag_touch {
                    self.diag_touch(spec);
                }
                true
            }
            2 => {
                // 逐条提交：每条地址栏回车都要等后台校验 + 重建落定，再提交下一条
                //（否则第二条会拿旧路径算，两条路径被写成一侧；真实用户也是一条一条来）。
                if st.sub < plan.diag_addr.len() {
                    let spec = plan.diag_addr[st.sub].clone();
                    st.sub += 1;
                    self.diag_addr(&spec, cx);
                    return false;
                }
                return true;
            }
            3 => {
                let mut refresh_plan: Vec<usize> = plan
                    .diag_refresh
                    .iter()
                    .map(|s| s.parse().unwrap_or(1))
                    .collect();
                if let Some(first) = refresh_plan.first_mut() {
                    if *first > 0 {
                        self.diag_refresh(cx);
                        *first -= 1;
                    }
                }
                for spec in &plan.diag_shift_orig {
                    self.diag_shift_orig(spec);
                }
                for n in refresh_plan {
                    for _ in 0..n {
                        self.diag_refresh(cx);
                    }
                }
                if let Some(key) = &plan.diag_filter_after {
                    self.diag_set_filter(key.clone().as_str(), cx);
                }
                true
            }
            _ => {
                // 阶段 4 分子步：同步项一批 → 复制 → 对齐 → 右键/精确 → dispatch。
                // 每个**模态操作**单独占一拍，上一拍的预演/开窗落定后才发出下一个意图
                //（真实用户也是先看到确认框才可能做下一步；这样"谁先开、谁被拒"才确定）。
                if st.sub == 0 {
                    for op in &plan.diag_nav {
                        self.navigate_difference(op == "prev", cx);
                    }
                    if let Some(needle) = &plan.diag_find {
                        self.diag_find(needle, cx);
                    }
                    for spec in &plan.diag_key {
                        self.diag_key(spec, cx);
                    }
                    if let Some(backward) = plan.diag_find_step {
                        self.find_step_key_for_diag(backward, cx);
                    }
                    if let Some(n) = plan.diag_big_rows {
                        self.diag_fill_rows(n);
                    }
                    if let Some(n) = plan.diag_log_lines {
                        self.diag_fill_log(n);
                    }
                    if let Some(index) = plan.diag_detach {
                        self.diag_detach(index, cx);
                    }
                    if let Some(spec) = &plan.diag_caret {
                        self.diag_text_caret(spec, cx);
                    }
                    if let Some(spec) = &plan.diag_text_sel {
                        self.diag_text_sel(spec, cx);
                    }
                    if let Some(op) = &plan.diag_line_op {
                        self.diag_line_op(op, cx);
                    }
                    if plan.diag_copy_sel {
                        self.diag_copy_sel(cx);
                    }
                    for index in &plan.diag_activate {
                        self.diag_activate(*index, cx);
                    }
                    if let Some(index) = plan.diag_tab_menu {
                        self.diag_tab_menu(index, cx);
                    }
                    if plan.diag_filter_flyout {
                        let m = self.metrics;
                        self.open_filter_flyout(m.gap.value() * 12.0, m.row_height.value(), cx);
                    }
                    for (saved, index) in &plan.diag_edit {
                        self.open_session_editor_for(*saved, *index, cx);
                    }
                    st.sub = 1;
                    return false;
                }
                if st.sub == 1 {
                    st.sub = 2;
                    if let Some(src) = plan.diag_copy {
                        self.run_select(pc_core::SelectMode::All, cx);
                        self.copy_to_other(src, plan.diag_copy_mode, cx);
                        return false;
                    }
                }
                if st.sub == 2 {
                    st.sub = 3;
                    if let Some(spec) = &plan.diag_align {
                        let spec = spec.clone();
                        self.run_diag_align(&spec, cx);
                        return false;
                    }
                }
                if st.sub == 3 {
                    st.sub = 4;
                    if let Some(spec) = &plan.diag_ctx {
                        let spec = spec.clone();
                        self.run_diag_ctx(&spec, cx);
                        return false;
                    }
                }
                for id in &plan.diag_dispatch {
                    self.dispatch_diag_in_shell(*id, cx);
                }
                true
            }
        }
    }

    /// `--diag-dispatch` 的 Shell 上下文版本：直接命令走 `Shell::dispatch`（与真入口同一份）；
    /// 纯 gpui action 命令排到下一帧（由静止屏障等它落地）。
    fn dispatch_diag_in_shell(&mut self, id: CommandId, cx: &mut Context<Self>) {
        if matches!(
            id,
            CommandId::FindFile
                | CommandId::FindNext
                | CommandId::FindPrev
                | CommandId::NextDifference
                | CommandId::PrevDifference
                | CommandId::ToggleToolbar
                | CommandId::FilterAll
                | CommandId::FilterDifferences
                | CommandId::FilterSame
                | CommandId::FilterContext
                | CommandId::SelectNewer
                | CommandId::SelectUnique
                | CommandId::SelectAll
                | CommandId::CutItems
                | CommandId::CopyItems
                | CommandId::PasteItems
                | CommandId::DeleteItems
                | CommandId::RenameItem
                | CommandId::UndoFileOp
                | CommandId::ToggleWsDiff
                | CommandId::SwapSides
                | CommandId::FindText
                | CommandId::CloseSession
                | CommandId::TextSave
                | CommandId::TextSaveEdited
                | CommandId::TextCopyToRight
                | CommandId::TextCopyToLeft
                | CommandId::TextCut
                | CommandId::TextCopy
                | CommandId::TextPaste
                | CommandId::TextDelete
                | CommandId::TextUndo
                | CommandId::TextRedo
                | CommandId::TextReload
                | CommandId::SaveSession
                | CommandId::SaveAsSession
                | CommandId::EditSession
                | CommandId::BackHome
                | CommandId::CloseAllSessions
                | CommandId::CopyToRight
                | CommandId::CopyToLeft
                | CommandId::CopyUniqueToOther
                | CommandId::CopyNewerToOther
                | CommandId::OverwriteToRight
                | CommandId::OverwriteToLeft
        ) {
            self.dispatch(id, cx);
            cx.notify();
        }
    }
}
