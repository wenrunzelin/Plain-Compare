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

use std::time::{Duration, Instant};

use gpui::*;
use pc_core::align_ops::{DeleteMode, DeleteReport, PasteDest, PasteReport};
use pc_core::bytes::human;
use pc_core::lang::{keys, LangPack};
use pc_core::{CancelToken, DumpState, FontRole, Role, RowRef};
use pc_platform::StandardOpFs;

use crate::align_ops::{delete_result_is_clean, paste_result_is_clean};
use crate::i18n::{tf, I18n};
use crate::{Metrics, Shell, Theme};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Confirm,
    Running,
    Done,
}

/// 粘贴这一次的参数。窗口自己拿着它，执行时不回头问 Shell
/// （Shell 那边的选中集随时会变，回头读就是"确认的和我执行的不是同一批"）。
pub(crate) struct PasteArgs {
    pub src_root: String,
    pub dst_root: String,
    pub items: Vec<RowRef>,
    /// 落点。**由入口按选中行算好**，窗口不参与推导（更不许读光标）。
    pub dest: PasteDest,
    pub dst_is_left: bool,
    pub is_cut: bool,
}

/// 删除这一次的参数。
pub(crate) struct DeleteArgs {
    /// 两侧比较根（根守卫要它）。
    pub roots: (String, String),
    pub root: String,
    pub items: Vec<RowRef>,
    /// 预判：有条目的位置不支持回收站 → 确认段就要说"会永久删除"，
    /// 并把按钮换成「永久删除」。**先问，后动手**：删了一半再问等于没有退路。
    pub asks_permanent: bool,
}

pub(crate) enum Kind {
    Paste(PasteArgs),
    Delete(DeleteArgs),
}

pub(crate) struct AlignDialogWindow {
    i18n: I18n,
    theme: Theme,
    metrics: Metrics,
    ui_family: SharedString,
    focus_handle: FocusHandle,
    shell: WeakEntity<Shell>,

    kind: Kind,
    phase: Phase,
    /// 结果段那个「以后顺利完成时不再提示」当前的勾选态（初值来自配置）。
    hide_results: bool,
    /// 打开的这一次预演（确认段的内容全部来自它）。
    paste_plan: Option<PasteReport>,
    delete_plan: Option<DeleteReport>,
    /// 结果（执行完才有）。
    paste_done: Option<PasteReport>,
    delete_done: Option<DeleteReport>,

    job: Option<crate::progress::OpProgress>,
    /// 预演就拦下了（磁盘不够）：只有「关闭」。
    blocked: Option<pc_core::Msg>,
    /// 一个字节都不用写（全被挡住 / 全是缺失）。
    nothing: bool,
    list_scroll: ScrollHandle,
}

impl AlignDialogWindow {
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
        cx: &mut Context<Self>,
    ) -> Self {
        // 三种开局：没东西可做 / 预演拦下 / 正常要确认。
        let (nothing, blocked) = match &kind {
            Kind::Paste(_) => match &paste_plan {
                Some(p) if p.counts.nothing_to_do() => (true, None),
                Some(p) if !p.ok => (false, p.last_error.clone()),
                _ => (false, None),
            },
            // 删除没有"无需删除"这一档：选了东西就是要删，清单为空的情况在入口就拦住了。
            Kind::Delete(_) => (false, None),
        };
        let phase = if nothing {
            Phase::Done
        } else {
            Phase::Confirm
        };
        Self {
            i18n: I18n::new(pack),
            theme,
            metrics,
            ui_family,
            focus_handle,
            shell,
            kind,
            phase,
            hide_results,
            paste_plan,
            delete_plan,
            paste_done: None,
            delete_done: None,
            job: None,
            blocked,
            nothing,
            list_scroll: ScrollHandle::new(),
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
        matches!(self.kind, Kind::Paste(_))
    }

    fn title_key(&self) -> &'static str {
        match self.phase {
            Phase::Confirm => {
                if self.is_paste() {
                    if self.blocked.is_some() || self.nothing {
                        keys::DLG_PASTE_TITLE_BLOCKED
                    } else {
                        keys::DLG_PASTE_TITLE_CONFIRM
                    }
                } else if self.asks_permanent() {
                    keys::DLG_DELETE_TITLE_ASK
                } else {
                    keys::DLG_DELETE_TITLE_CONFIRM
                }
            }
            Phase::Running => {
                if self.is_paste() {
                    keys::DLG_PASTE_TITLE_RUNNING
                } else {
                    keys::DLG_DELETE_TITLE_RUNNING
                }
            }
            Phase::Done => {
                let cancelled = self
                    .paste_done
                    .as_ref()
                    .map(|r| r.cancelled)
                    .or_else(|| self.delete_done.as_ref().map(|r| r.cancelled))
                    .unwrap_or(false);
                let ok = self
                    .paste_done
                    .as_ref()
                    .map(|r| r.ok)
                    .or_else(|| self.delete_done.as_ref().map(|r| r.ok))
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
        matches!(&self.kind, Kind::Delete(a) if a.asks_permanent)
    }

    /// 点了「是 / 确定删除」。
    pub(crate) fn confirm(&mut self, cx: &mut Context<Self>, window: &mut Window) {
        if self.phase != Phase::Confirm || self.blocked.is_some() || self.nothing {
            return;
        }
        self.phase = Phase::Running;
        // 结果段只有几行，留着确认段的高度会是一大片空窗。
        // **必须在阶段切换这一刻缩**（在 `render` 里调 `resize` 实测无效）。
        // 高度按 Running 段的内容估，不再写死 320。
        // `fit()` 给的是客户区高度，`resize` 收的也是客户区高度，直接给。
        window.resize(size(px(crate::progress::DLG_W), px(self.fit())));

        let cancel = CancelToken::new();
        let (bytes_total, files_total) = match &self.kind {
            Kind::Paste(_) => self
                .paste_plan
                .as_ref()
                .map(|p| (p.bytes, p.counts.writes()))
                .unwrap_or((0, 0)),
            Kind::Delete(a) => {
                let n = self
                    .delete_plan
                    .as_ref()
                    .map(|p| p.files + p.dirs)
                    .unwrap_or(a.items.len());
                (0, n)
            }
        };
        self.job = Some(crate::progress::OpProgress::new(
            cancel.clone(),
            bytes_total,
            files_total,
        ));

        let (tx, rx) = smol::channel::unbounded::<pc_core::CopyProgress>();
        let fs = StandardOpFs::new();
        let stamp = pc_platform::fs_write::stamp_for_name(pc_platform::fs_write::now_secs());
        let token = cancel.clone();

        let task = match &self.kind {
            Kind::Paste(a) => {
                let (src, dst, items, dest, cut) = (
                    a.src_root.clone(),
                    a.dst_root.clone(),
                    a.items.clone(),
                    a.dest.clone(),
                    a.is_cut,
                );
                cx.background_executor().spawn(async move {
                    let mut on = |p: pc_core::CopyProgress| {
                        let _ = tx.try_send(p);
                    };
                    JobResult::Paste(pc_core::align_ops::execute_paste(
                        &fs, &src, &dst, &items, &dest, cut, &stamp, &token, &mut on,
                    ))
                })
            }
            Kind::Delete(a) => {
                let (roots, root, items) = (a.roots.clone(), a.root.clone(), a.items.clone());
                // 用户在「回收站不可用」里拍过板 → 用第三档：支持的照常进回收站，
                // 不支持的就强删。没拍板就用默认档（不支持就停下来报）。
                let mode = if a.asks_permanent {
                    DeleteMode::RecycleElsePermanent
                } else {
                    DeleteMode::Recycle
                };
                cx.background_executor().spawn(async move {
                    let mut on = |p: pc_core::CopyProgress| {
                        let _ = tx.try_send(p);
                    };
                    JobResult::Delete(pc_core::align_ops::execute_delete(
                        &fs,
                        (&roots.0, &roots.1),
                        &root,
                        &items,
                        mode,
                        &token,
                        &mut on,
                    ))
                })
            }
        };

        // 进度：事件驱动 + 100ms 节流（十万个小文件时每字节 notify 等于卡死）。
        let progress = cx.spawn(async move |this, cx| {
            let mut last_paint = Instant::now();
            while let Ok(p) = rx.recv().await {
                let paint = last_paint.elapsed() >= Duration::from_millis(100);
                let alive = this
                    .update(cx, |view, cx| {
                        let Some(job) = view.job.as_mut() else {
                            return false;
                        };
                        job.update(
                            p.bytes_done,
                            p.bytes_total,
                            p.files_done,
                            p.files_total,
                            &p.current,
                            paint,
                        );
                        if paint {
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
                if paint {
                    last_paint = Instant::now();
                }
            }
        });

        cx.spawn(async move |this, cx| {
            let result = task.await;
            progress.detach();
            let _ = this.update(cx, |view, cx| view.finish(result, cx));
        })
        .detach();

        cx.notify();
    }

    fn cancel_running(&mut self, cx: &mut Context<Self>) {
        if let Some(job) = self.job.as_ref() {
            job.cancel.cancel();
        }
        cx.notify();
    }

    fn finish(&mut self, result: JobResult, cx: &mut Context<Self>) {
        self.job = None;
        self.phase = Phase::Done;
        let shell = self.shell.clone();
        // 日志里要绝对路径：失败明细写的是"盘上哪一个文件"，不是树内位置。
        let root = self.list_root().to_string();
        match result {
            JobResult::Paste(r) => {
                self.paste_done = Some(r.clone());
                let _ = shell.update(cx, |shell, cx| shell.finish_paste(r, &root, cx));
            }
            JobResult::Delete(r) => {
                self.delete_done = Some(r.clone());
                let _ = shell.update(cx, |shell, cx| shell.finish_delete(r, &root, cx));
            }
        }
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, _cx: &mut Context<Self>) {
        if self.phase == Phase::Running {
            return;
        }
        window.remove_window();
    }
}

enum JobResult {
    Paste(PasteReport),
    Delete(DeleteReport),
}

impl DumpState for AlignDialogWindow {
    /// 粘贴 / 删除窗口的状态快照。口径同复制窗口：只报运行时字段。
    fn dump_state(&self) -> serde_json::Value {
        let kind = match &self.kind {
            Kind::Paste(_) => "paste",
            Kind::Delete(_) => "delete",
        };
        serde_json::json!({
            "kind": kind,
            "phase": match self.phase {
                Phase::Confirm => "confirm",
                Phase::Running => "running",
                Phase::Done => "done",
            },
            "planned": self.paste_plan.as_ref().map(|p| p.planned.len()).unwrap_or(0),
            "blocked_rows": self
                .paste_plan
                .as_ref()
                .map(|p| p.blocked_list.len())
                .unwrap_or(0),
            "delete_items": self.delete_plan.as_ref().map(|d| d.items.len()).unwrap_or(0),
            "bytes": self
                .paste_plan
                .as_ref()
                .map(|p| p.bytes)
                .or_else(|| self.delete_plan.as_ref().map(|d| d.bytes))
                .unwrap_or(0),
            // 开局三态：没有要做的 / 预演就拦下（附一句键）/ 正常确认。
            "nothing": self.nothing,
            "blocked": self.blocked.as_ref().map(|m| m.dump()),
            "asks_permanent": self.asks_permanent(),
            "progress": self.job.as_ref().map(|p| p.snapshot()),
            "paste_done": self.paste_done.as_ref().map(|r| serde_json::json!({
                "ok": r.ok,
                "cancelled": r.cancelled,
                "failed": r.counts.failed,
                "moved": r.counts.moved,
                "sources_kept": r.sources_kept.len(),
            })),
            "delete_done": self.delete_done.as_ref().map(|r| serde_json::json!({
                "ok": r.ok,
                "cancelled": r.cancelled,
                "failed": r.failed,
                "recycled": r.recycled,
                "purged": r.purged,
                "forced": r.forced,
                "guarded": r.guarded,
            })),
        })
    }
}

impl Drop for AlignDialogWindow {
    /// 关窗 = 取消这次操作（后台按块查旗、回滚，不留半成品）。
    fn drop(&mut self) {
        if let Some(job) = self.job.as_ref() {
            job.cancel.cancel();
        }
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
        let running = if self.phase == Phase::Running {
            Some(match self.job.as_ref() {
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

        crate::progress::dialog_panel(
            &theme,
            &self.metrics,
            &self.ui_family,
            title,
            content,
            buttons,
            Some(self.focus_handle.clone()),
        )
    }
}

impl AlignDialogWindow {
    fn headline(&self) -> Option<String> {
        match self.phase {
            Phase::Confirm if self.nothing => Some(self.i18n.t(keys::DLG_PASTE_NOTHING).to_string()),
            Phase::Confirm if self.is_paste() => {
                Some(self.i18n.t(keys::DLG_PASTE_BODY_CONFIRM).to_string())
            }
            Phase::Confirm if self.asks_permanent() => {
                // 回收站不可用：**这一句必须先在文件还在的时候说**。
                Some(self.i18n.t(keys::DLG_DELETE_BODY_ASK).to_string())
            }
            Phase::Confirm => Some(self.i18n.t(keys::DLG_DELETE_BODY_CONFIRM).to_string()),
            Phase::Running => Some(
                self.i18n
                    .t(if self.is_paste() {
                        keys::DLG_PASTE_BODY_RUNNING
                    } else {
                        keys::DLG_DELETE_TITLE_RUNNING
                    })
                    .to_string(),
            ),
            Phase::Done => None,
        }
    }

    /// 事实块：统计 + 磁盘（粘贴）/ 体量（删除）。
    fn facts(&self) -> Option<String> {
        if self.phase != Phase::Confirm {
            return None;
        }
        let mut lines: Vec<String> = Vec::new();
        if let Some(p) = &self.paste_plan {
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
        } else if let Some(d) = &self.delete_plan {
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
        }
        Some(lines.join("\n"))
    }

    /// 「粘贴到：左侧 / sub」这一行。落点由入口定好，这里只负责说出来。
    fn target_line(&self) -> String {
        let Kind::Paste(a) = &self.kind else {
            return String::new();
        };
        let side = self.i18n.t(if a.dst_is_left {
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
        if let Some(b) = &self.blocked {
            return Some(self.i18n.m(b));
        }
        if self.asks_permanent() && self.phase == Phase::Confirm {
            return Some(self.i18n.t(keys::DLG_DELETE_TITLE_ASK).to_string());
        }
        None
    }

    /// 清单/失败行要用的根：**清单里写的是源侧那个真实文件在哪**。
    ///
    /// 粘贴的清单是源 rel（要搬到目标去），删除的清单就是那一侧。两种都取
    /// "用户此刻在表格里看到的那棵树"的根——他核对的是盘上那个文件。
    fn list_root(&self) -> &str {
        match &self.kind {
            Kind::Paste(a) => &a.src_root,
            Kind::Delete(a) => &a.root,
        }
    }

    /// 清单里的**每一行文字**（绝对路径）。
    ///
    /// 单独抽出来是因为**窗口高度按它的行数估**（`fit`）：清单行数与实际渲染
    /// 必须是同一个数，否则窗口会比内容高一截或矮一行（矮了就裁字）。
    fn list_lines(&self) -> Vec<String> {
        if self.phase != Phase::Confirm {
            return Vec::new();
        }
        let mut rows: Vec<String> = Vec::new();
        if let (Some(p), Kind::Paste(a)) = (&self.paste_plan, &self.kind) {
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
        } else if let Some(d) = &self.delete_plan {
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
        if self.phase != Phase::Confirm {
            return false;
        }
        match &self.kind {
            Kind::Paste(_) => self
                .paste_plan
                .as_ref()
                .is_some_and(|p| !p.planned.is_empty()),
            Kind::Delete(_) => self
                .delete_plan
                .as_ref()
                .is_some_and(|d| !d.items.is_empty()),
        }
    }

    /// 清单区：`(标题, 可滚清单)`。
    fn list(&self) -> (Option<String>, Option<AnyElement>) {
        let title = if self.list_has_main() {
            Some(match &self.kind {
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
        match self.phase {
            Phase::Confirm => {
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
            Phase::Running => {
                // 进度块 = 8px 的条 + 三行小字。
                blocks.push((small, 3));
                extra += 8.0 + gap * 2.0;
            }
            Phase::Done => {
                // 摘要 + 最多 6 条失败（与 `result_block` 的上限一致）。
                let lines = if let Some(p) = &self.paste_done {
                    1 + p.failures.len().min(6)
                } else if let Some(d) = &self.delete_done {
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
        if self.phase != Phase::Done {
            return None;
        }
        let small = self.theme.font_size(FontRole::Small);
        let theme = self.theme;
        let mut block = div().flex().flex_col().gap(px(self.metrics.gap.value()));
        if let Some(p) = &self.paste_done {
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
        } else if let Some(d) = &self.delete_done {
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
        if let Some(p) = &self.paste_done {
            return paste_result_is_clean(p);
        }
        if let Some(d) = &self.delete_done {
            return delete_result_is_clean(d);
        }
        false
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
                let _ = shell.update(cx, |shell, _cx| {
                    shell.set_ui_flag("ui.hide_result_dialogs", on)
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
        let small = self.theme.font_size(FontRole::Small);
        let mut out = Vec::new();
        match self.phase {
            Phase::Confirm if self.blocked.is_some() || self.nothing => {
                out.push(self.button(
                    self.i18n.t(keys::DLG_COPY_CLOSE).to_string(),
                    true,
                    small,
                    cx,
                    |this, cx, window| this.close(window, cx),
                ));
            }
            Phase::Confirm => {
                out.push(self.button(
                    self.i18n.t(keys::PROMPT_CANCEL).to_string(),
                    false,
                    small,
                    cx,
                    |this, cx, window| this.close(window, cx),
                ));
                let (label, key) = if self.is_paste() {
                    (self.i18n.t(keys::PROMPT_YES).to_string(), true)
                } else if self.asks_permanent() {
                    (self.i18n.t(keys::DLG_DELETE_FORCE).to_string(), true)
                } else {
                    (self.i18n.t(keys::DLG_DELETE_OK).to_string(), true)
                };
                out.push(self.button(label, key, small, cx, |this, cx, window| {
                    this.confirm(cx, window)
                }));
            }
            Phase::Running => {
                out.push(self.button(
                    self.i18n.t(keys::PROMPT_CANCEL).to_string(),
                    false,
                    small,
                    cx,
                    |this, cx, _window| this.cancel_running(cx),
                ));
            }
            Phase::Done => {
                out.push(self.button(
                    self.i18n.t(keys::DLG_COPY_CLOSE).to_string(),
                    true,
                    small,
                    cx,
                    |this, cx, window| this.close(window, cx),
                ));
            }
        }
        out
    }

    fn button(
        &self,
        label: String,
        primary: bool,
        size: f32,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Context<Self>, &mut Window) + 'static,
    ) -> AnyElement {
        let theme = self.theme;
        let color = if primary { Role::Accent } else { Role::TextSecondary };
        let handler = cx.listener(
            move |this: &mut Self,
                _ev: &MouseDownEvent,
                window: &mut Window,
                cx: &mut Context<Self>| {
                action(this, cx, window);
                cx.notify();
            },
        );
        div()
            .px_3()
            .py_1()
            .rounded_sm()
            .text_size(px(size))
            .text_color(rgb(theme.color(color)))
            .child(label)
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
    parts.push(tf!(
        i18n,
        keys::DLG_DELETE_TOTALS,
        r.files,
        r.dirs,
        human(r.bytes)
    ));
    parts.join(i18n.t(keys::LIST_SEP))
}
