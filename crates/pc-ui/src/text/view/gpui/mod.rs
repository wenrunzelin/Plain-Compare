//! **GPUI 薄渲染适配**（E1b + E6b 渲染半，2026-12-15；E7 拆分）：
//! 把 `ViewManager` 的**一窗 / 导航 / 状态栏 / 单行框 / 查找快照**画到屏幕上，并把鼠标 / 键盘 /
//! 滚轮 / 输入法事件转成 `TextPage` 的门面动作。
//!
//! 子模块分工：
//! - `text`：TAB 展开、字符/字节/显示位换算、折行量宽（纯函数）；
//! - `ime`：焦点、`InputElement`、`EntityInputHandler`（单元格内 UTF-16 坐标）；
//! - `render`：一帧的两栏正文（`SideInfo`/`pane_el`）、状态行、单行框、键盘与 `Render`；
//! - 本文件：`TextView` 显示态、折行缓存、编辑/滚动动作转交、左侧导航条。
//!
//! 它自己**不持状态**：
//! - 不持全文、不持对齐表、不持编辑覆盖（文本来自 `ViewManager::rows()/cell()`）；
//! - 不持撤销栈 / 光标权威 / 窗口起点（都在 `ViewManager`）；
//! - 只持"显示层的本机量"：视口尺寸、折行缓存（按宽度/文本作废）、每个文本段的屏幕起点
//!   （点哪落哪要用）、悬停行。
//!
//! 口径与旧 `EditDemo` 一致处：TAB 展成 `tab_width` 个显示位（默认 4，随会话 `TextRules`）、折行按真排版量（不猜字宽）、
//! 行号槽右对齐、缺行铺 45° 斜纹（空行不铺）、差异字色（仅第 0 栏 / 仅第 1 栏）、
//! 行内差异底色、选区/查找命中底色、当前命中反白、当前行浅蓝（`RowCursor`）、
//! 斑马纹按对齐行奇偶。折行后的行高 = 两侧视觉段数取大，整个逻辑行对齐行等高。
//!
//! 口径与旧层不同处（**薄**的地方）：
//! - 一窗最多 300 行（`ViewManager` 给的），本适配层只画视口内那几十行；
//! - 滚动按逻辑行整行走（`ViewManager::scroll_by`），不做像素动画；
//! - 查找条/工具栏/导航列由壳层装配（本模块只画内容：状态行 + 两栏正文 + 单行框）。
//!
//! 仅此目录允许 `use gpui::*`（渲染适配层；纯逻辑在 `view/` 其余模块，零 gpui）。

#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use ::gpui::*;
use pc_core::config::Settings;
use pc_core::theme::NavRoles;
use pc_core::{DumpState, FontRole};

use crate::view::{band_role, TextPage};
use crate::view::{Focus, OpenNote, SaveNote};
use crate::{Metrics, Theme};

mod ime;
mod render;
mod text;

use render::{CachedFold, FoldCache, SegX};
use text::wrap_text;

// ---------------------------------------------------------------- GPUI 适配组件

/// 滚动条拖动状态（竖条 / 横条共用一份；显示层局部量）。
#[derive(Clone, Copy)]
pub(super) struct BarDrag {
    pub vertical: bool,
    /// 按下点距滑块上沿的像素距离（拖动时保持按住点跟手）。
    pub grab: f32,
}

/// 文本页右键菜单状态（窗口坐标 + 落点行/栏 + 是否行号槽）。
#[derive(Clone, Copy, Debug)]
pub(super) struct TextCtxMenu {
    pub x: f32,
    pub y: f32,
    pub row: usize,
    /// 栏名（0/1）。
    pub side: usize,
    /// `true` = 行号槽右键（只有「删除这一行（该侧没有这一行）」）。
    pub gutter: bool,
}

/// 文本页右键菜单的动作（旧 `editor.rs` 的 `CtxAct` 里保留的那几项）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TextCtxAct {
    Cut,
    Copy,
    Paste,
    Delete,
    ClearRows,
    DeleteMissing,
}

/// 一页文本比较的 GPUI 渲染适配（一页一个实例；内部持 `TextPage`）。
pub struct TextView {
    page: TextPage,
    theme: Theme,
    metrics: Metrics,
    family: SharedString,
    size: f32,
    line_h: f32,
    focus: FocusHandle,
    viewport: Rc<Cell<(f32, f32)>>,
    folds: RefCell<FoldCache>,
    seg_x: SegX,
    hover_row: Rc<Cell<Option<usize>>>,
    /// 鼠标最近落在哪一栏的正文行（0/1）；与 `hover_row` 一起决定主菜单
    /// 「复制到右侧 / 左侧」按需显示哪一项以及复制哪一行。
    hover_side: Rc<Cell<Option<usize>>>,
    /// 建页时的键位覆盖表（右键菜单显示快捷键提示；与命令表同一口径）。
    keymap: std::collections::BTreeMap<String, String>,
    nav_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// 工具栏右端的行号地址框（回车跳行/按百分比）；焦点请求与看哪一侧也在这份显示态里。
    addr_box: Entity<crate::input::TextField>,
    addr_focus_pending: Rc<Cell<bool>>,
    addr_side: Rc<Cell<usize>>,
    /// 左键按下后正在拖选（鼠标移动时按 anchor 扩选区；松开由 `pressed_button` 判）。
    dragging: Rc<Cell<bool>>,
    /// 焦点侧上次同步到地址栏的值（焦点侧变化时地址栏跟随；按钮手动翻转不被覆盖）。
    focus_side_seen: Rc<Cell<Option<usize>>>,
    /// 单行框横向滚动比例（0..1；两行共用）。
    inspect_h: Rc<Cell<f32>>,
    /// 滚动条拖动状态（竖条/横条同一份）。
    bar_drag: Rc<Cell<Option<BarDrag>>>,
    /// 语言包（右键菜单文案；建页时由壳给一份）。
    lang: pc_core::LangPack,
    /// 文本页右键菜单（`None` = 没开）。
    ctx_menu: Option<TextCtxMenu>,
    /// 本视图内容区在窗口里的原点（右键菜单从窗口坐标换到本地坐标）。
    ctx_origin: Rc<Cell<(f32, f32)>>,
    /// 保存冻结重绘泵是否在跑（80 ms 一拍读进度重画冻结条）。
    freeze_pump: bool,
}

impl DumpState for TextView {
    /// 视图自身的显示态快照：行数、光标格、两侧脏标志、重载计数、悬停格、右键菜单开关。
    ///
    /// 与壳层 `Shell::dump_state` 的区别：那一份是控制器看到的页表，这一份是
    /// **真正 `Render` 出来的视图实例**持有的状态——判据要证"界面此刻是什么样"时读它。
    fn dump_state(&self) -> serde_json::Value {
        let page = &self.page;
        let (reloads, missing) = page.reload_counts();
        let facts = |side: usize| {
            page.file_facts(side).map(|f| {
                serde_json::json!({
                    "lines": f.lines,
                    "bytes": f.bytes,
                    "readonly": f.readonly,
                })
            })
        };
        serde_json::json!({
            "kind": "text_view",
            "rows": page.view().rows().len(),
            "focus": page
                .focus_point()
                .map(|(row, col)| serde_json::json!({ "row": row, "col": col })),
            "focus_side": page.focus_side(),
            "dirty": [page.is_dirty(0), page.is_dirty(1)],
            "reloads": reloads,
            "reload_missing": missing,
            "hover": self
                .hover_row_side()
                .map(|(row, side)| serde_json::json!({ "row": row, "side": side })),
            "ctx_menu_open": self.ctx_menu.is_some(),
            "files": [facts(0), facts(1)],
        })
    }
}

impl TextView {
    /// 建一页适配（配置经 `TextPage::with_settings` 取配色角色）。
    pub fn new(
        settings: &Settings,
        theme: Theme,
        metrics: Metrics,
        family: SharedString,
        content_size: f32,
        lang: pc_core::LangPack,
        cx: &mut Context<Self>,
    ) -> Self {
        let size = if content_size.is_finite() && content_size >= 6.0 {
            content_size
        } else {
            theme.font_size(FontRole::Mono)
        };
        let addr_box = cx.new(|cx| {
            crate::input::TextField::new(theme, metrics, family.clone(), size, None, cx)
        });
        Self {
            page: TextPage::with_settings(settings),
            theme,
            metrics,
            family,
            size,
            line_h: size * 1.6,
            focus: cx.focus_handle(),
            viewport: Rc::new(Cell::new((0.0, 0.0))),
            folds: RefCell::new(FoldCache::default()),
            seg_x: Rc::new(RefCell::new(HashMap::new())),
            hover_row: Rc::new(Cell::new(None)),
            hover_side: Rc::new(Cell::new(None)),
            keymap: settings.keymap.clone(),
            nav_bounds: Rc::new(Cell::new(None)),
            addr_box,
            addr_focus_pending: Rc::new(Cell::new(false)),
            addr_side: Rc::new(Cell::new(0)),
            dragging: Rc::new(Cell::new(false)),
            focus_side_seen: Rc::new(Cell::new(None)),
            inspect_h: Rc::new(Cell::new(0.0)),
            bar_drag: Rc::new(Cell::new(None)),
            lang,
            ctx_menu: None,
            ctx_origin: Rc::new(Cell::new((0.0, 0.0))),
            freeze_pump: false,
        }
    }

    pub fn page(&self) -> &TextPage {
        &self.page
    }

    pub fn page_mut(&mut self) -> &mut TextPage {
        &mut self.page
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// 鼠标最近落在正文哪一格 `(行, 栏)`；鼠标还没进入过正文时回退到光标所在格。
    pub fn hover_row_side(&self) -> Option<(usize, usize)> {
        if let (Some(r), Some(s)) = (self.hover_row.get(), self.hover_side.get()) {
            return Some((r, s));
        }
        self.page.view().focus().map(|f| (f.row, f.side))
    }

    /// 某条命令当前的快捷键显示串（键位覆盖优先，否则内置默认；空串 = 没有快捷键）。
    pub(crate) fn key_hint(&self, id: pc_core::command::CommandId) -> String {
        self.keymap
            .get(id.key())
            .cloned()
            .unwrap_or_else(|| id.default_binding().to_string())
    }

    /// 文本页左侧导航条元素（壳层页面装配用）：放在工具栏正下方、地址栏左边，
    /// 纵向贯穿地址栏与正文（导航条紧贴工具栏、地址栏紧贴导航条右侧）。
    pub(crate) fn nav_strip_el(&self, cx: &mut Context<Self>) -> AnyElement {
        let vm = self.page.view();
        let nav_data = vm.nav().cloned();
        let total_rows = vm.display_total();
        let current_band = vm.current_band();
        let view_top = vm.view_top();
        let vp_rows = vm.viewport_rows();
        // 滑块框位置（对齐行坐标）：全部/相同过滤按显示比例（旧公式）；
        // 差异/上下文过滤按**当前差异段**定位（`ViewManager::filtered_nav_slider`）。
        let (slider_center, slider_span) = vm
            .filtered_nav_slider(vp_rows)
            .unwrap_or((view_top as f32 + vp_rows as f32 / 2.0, vp_rows as f32));
        let nav_roles = vm.nav_roles();
        let shown = vm.shown();
        self.nav_col(
            nav_data.as_ref(),
            total_rows,
            current_band,
            slider_center,
            slider_span,
            nav_roles,
            shown,
            self.theme,
            self.size,
            cx,
        )
    }

    /// 工具栏右端的行号地址框实体（壳层装配工具栏用）。
    pub fn addr_box(&self) -> Entity<crate::input::TextField> {
        self.addr_box.clone()
    }

    /// 请求下一帧把焦点送进地址框（`Ctrl+G`）。
    pub fn mark_addr_focus(&self) {
        self.addr_focus_pending.set(true);
    }

    /// 取走"这一帧要把焦点送进地址框"的旗。
    pub fn take_addr_focus(&self) -> bool {
        self.addr_focus_pending.replace(false)
    }

    /// 地址框现在看哪一侧（名字 0/1）。
    ///
    /// 焦点侧变化（鼠标点另一侧行/光标跨侧）时跟随到焦点侧；手动点「左/右」翻转后
    /// 只要焦点侧没变，翻转保留。
    pub fn addr_side(&self) -> usize {
        if let Some(f) = self.page.view().focus() {
            if self.focus_side_seen.get() != Some(f.side) {
                self.focus_side_seen.set(Some(f.side));
                self.addr_side.set(f.side);
            }
        }
        self.addr_side.get() & 1
    }

    /// 鼠标点到某一侧行：地址框立刻跟到这一侧（即使焦点侧之前已经是这一侧）。
    pub(super) fn note_addr_side(&self, side: usize) {
        let side = side & 1;
        self.focus_side_seen.set(Some(side));
        self.addr_side.set(side);
    }

    /// 地址框看另一侧。
    pub fn flip_addr_side(&mut self) {
        self.addr_side.set(1 - self.addr_side());
    }

    // ------------------------------------------------------------ 一页生命周期（转交 TextPage）

    /// 打开一侧（`TextPage::open`：建对齐门面 / 换表清场；`readonly` 回执给壳提示）。
    pub fn open(&mut self, side: usize, path: &str) -> Result<OpenNote, pc_platform::page_session::AttachErr> {
        self.page.open(side, path)
    }

    /// 保存一侧（先 flush 行内缓冲再写盘；`ReadOnly` 由壳提示另存为）。
    pub fn save(&mut self, side: usize) -> SaveNote {
        self.page.save(side)
    }

    /// 同步保存（带 `TextRules.keep_backup` 备份策略；dump 模式 / 旧调用）。
    pub fn save_with_policy(&mut self, side: usize, keep_backup: bool) -> SaveNote {
        self.page.save_with_policy(side, keep_backup)
    }

    /// 重读一侧（旧口径：外部改动原因；变了重建对齐门面并换表）。
    pub fn reload(&mut self, side: usize) -> Result<bool, pc_core::text::contract::SaveErr> {
        self.page.reload(side)
    }

    /// 重读一侧并留痕（`ReloadNote`）：返回 `(changed, note)`，理由由壳层给。
    pub fn reload_as(
        &mut self,
        side: usize,
        reason: pc_core::text::contract::ReloadReason,
    ) -> Result<(bool, pc_core::text::contract::ReloadNote), pc_core::text::contract::SaveErr> {
        self.page.reload_as(side, reason)
    }

    /// 卸下一侧（换页 / 换文件）。
    pub fn detach(&mut self, side: usize) {
        self.page.detach(side);
    }

    /// 关页（两侧都卸下）。
    pub fn close(&mut self) {
        self.page.close();
    }

    /// 心跳：问两侧文件被外部改了吗（空 = 没改；`[(栏名, mtime ns)]`）。
    pub fn heartbeat(&self) -> Vec<(usize, u64)> {
        self.page.heartbeat()
    }

    // ---- 异步文件 IO（打开/重载/保存/心跳）：后台准备 + 主线程装回 ----

    pub fn install_prepared_open(&mut self, session: pc_platform::page_session::PageSession) {
        self.page.install_prepared_open(session);
    }

    pub fn set_io_busy(&mut self, on: bool) {
        self.page.set_io_busy(on);
    }

    pub fn begin_reload_batch(
        &self,
        sides: &[usize],
        reason: pc_core::text::contract::ReloadReason,
    ) -> pc_platform::page_session::ReloadBatchJob {
        self.page.begin_reload_batch(sides, reason)
    }

    pub fn finish_reload_batch(
        &mut self,
        done: pc_platform::page_session::ReloadBatchDone,
    ) -> Vec<(usize, Result<pc_platform::file_manager::ReloadOutcome, pc_core::text::contract::SaveErr>)> {
        self.page.finish_reload_batch(done)
    }

    pub fn flush_inline_for_save(&mut self) {
        self.page.flush_inline_for_save();
    }

    /// 保存开始：登记该侧冻结（编辑冻结为只读态），并起 80 ms 重绘泵把写盘进度画出来。
    pub fn begin_save_freeze(
        &mut self,
        side: usize,
        progress: std::sync::Arc<crate::app::work_desk::WorkProgress>,
        cx: &mut Context<Self>,
    ) {
        self.page.begin_save_freeze(side, progress);
        if self.freeze_pump {
            return;
        }
        self.freeze_pump = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(80))
                .await;
            let keep = this
                .update(cx, |tv, cx| {
                    if tv.page.has_save_freeze() {
                        cx.notify();
                        true
                    } else {
                        tv.freeze_pump = false;
                        false
                    }
                })
                .unwrap_or(false);
            if !keep {
                break;
            }
        })
        .detach();
    }

    pub fn begin_save(
        &mut self,
        side: usize,
    ) -> Result<Option<pc_platform::page_session::SaveJob>, pc_core::text::contract::SaveErr> {
        self.page.begin_save(side)
    }

    /// 同 [`Self::begin_save`]，并带写盘字节进度回调与「编辑过程中是否保留备份」。
    pub fn begin_save_with(
        &mut self,
        side: usize,
        on_bytes: Option<pc_platform::SaveBytesSink>,
        keep_backup: bool,
    ) -> Result<Option<pc_platform::page_session::SaveJob>, pc_core::text::contract::SaveErr> {
        self.page.begin_save_with(side, on_bytes, keep_backup)
    }

    pub fn finish_save(
        &mut self,
        side: usize,
        result: Result<pc_platform::page_session::SaveDone, pc_core::text::contract::SaveErr>,
    ) -> SaveNote {
        self.page.finish_save(side, result)
    }

    pub fn heartbeat_job(&self) -> pc_platform::page_session::HeartbeatJob {
        self.page.heartbeat_job()
    }

    /// 取走事件（保存 / 重载产生；取走即清）。
    pub fn pump(&mut self) -> Vec<(usize, pc_core::text::contract::Changed)> {
        self.page.pump()
    }

    /// 换主题 / 度量 / 字体与字号（配置变更后由所属控制器/门面经 `ViewStyle` 转交）。
    ///
    /// 自己的字段换了还不够：行号地址框（`addr_box`）是独立 `TextField` 实体，
    /// 它也拿着建页时那份样式拷贝，必须一并转交并重绘。
    pub fn set_style(&mut self, style: &crate::ViewStyle, cx: &mut Context<Self>) {
        self.theme = style.theme;
        self.metrics = style.metrics;
        self.family = style.content_family.clone();
        self.size = style.content_size;
        self.line_h = style.content_size * 1.6;
        self.folds.borrow_mut().map.clear();
        let theme = style.theme;
        let metrics = style.metrics;
        let family = style.content_family.clone();
        let size = style.content_size;
        self.addr_box.update(cx, |f, cx| {
            f.set_style(theme, metrics, family, size);
            cx.notify();
        });
    }

    // ------------------------------------------------------------ 折行缓存

    fn segs_for(
        &self,
        row: usize,
        side: usize,
        text: &str,
        width: f32,
        window: &Window,
    ) -> Vec<(usize, usize)> {
        let key = (row, side);
        let tab = self.page.view().tab_width();
        if let Some(f) = self.folds.borrow().map.get(&key) {
            if f.text == text && f.tab == tab && (f.w - width).abs() <= 0.5 {
                return f.segs.clone();
            }
        }
        let segs = wrap_text(text, width, self.size, &self.family, window, tab);
        {
            let mut c = self.folds.borrow_mut();
            if c.map.len() > 2048 {
                c.map.clear();
            }
            c.map.insert(
                key,
                CachedFold {
                    w: width,
                    text: text.to_string(),
                    tab,
                    segs: segs.clone(),
                },
            );
        }
        segs
    }

    // ------------------------------------------------------------ 编辑动作（转交 TextPage）

    fn flush(&mut self) {
        let _ = self.page.edit(|vm, a| vm.flush(a));
    }

    fn type_text(&mut self, text: &str) {
        self.page.edit(|vm, a| {
            vm.type_text(a, text);
        });
    }

    fn backspace(&mut self) {
        self.page.edit(|vm, a| {
            vm.backspace_key(a);
        });
    }

    pub(crate) fn delete_forward(&mut self) {
        self.page.edit(|vm, a| {
            vm.delete_forward(a);
        });
    }

    fn move_h(&mut self, dir: i32, by_word: bool, extend: bool) {
        self.page.interact(|vm, a| {
            if by_word {
                vm.move_h_word(a, dir, extend);
            } else {
                vm.move_h(a, dir, extend);
            }
        });
    }

    fn move_v(&mut self, dr: isize, extend: bool) {
        self.page.interact(|vm, a| {
            vm.move_v(a, dr, extend);
        });
    }

    fn move_line_edge(&mut self, to_end: bool, ctrl: bool, extend: bool) {
        self.page.interact(|vm, a| {
            if ctrl {
                vm.move_doc_edge(a, to_end, extend);
            } else {
                vm.move_line_edge(a, to_end, extend);
            }
        });
    }

    fn insert_line_below(&mut self) {
        self.page.edit(|vm, a| {
            vm.insert_line_below(a);
        });
    }

    fn outdent(&mut self) {
        self.page.edit(|vm, a| {
            let tab = vm.tab_width();
            vm.outdent(a, tab);
        });
    }

    /// `Ctrl+C`：只复制**选区**（旧编辑器口径：没选区不动作，整行复制走右键菜单）。
    pub(crate) fn key_copy(&mut self) {
        if self.page.view().selection().is_none() {
            return;
        }
        let text = self.selected_or_line_text();
        if !text.is_empty() {
            let _ = pc_platform::clipboard::write_text(&text);
        }
    }

    /// `Ctrl+X`：复制选区到剪贴板后删选区（写不进剪贴板就不删；没选区不动作）。
    pub(crate) fn key_cut(&mut self) {
        let Some(sel) = self.page.view().selection() else {
            return;
        };
        let text = self.selected_or_line_text();
        if text.is_empty() || !pc_platform::clipboard::write_text(&text) {
            return;
        }
        let f = self
            .page
            .view()
            .focus()
            .unwrap_or(Focus {
                row: sel.head.0,
                side: sel.side,
                col: sel.head.1,
            });
        self.page.edit(|vm, a| {
            vm.ctx_cut_selection_or_row(a, f.row, f.side);
        });
    }

    /// `Ctrl+V`：粘贴剪贴板文本（有选区先替换选区；含换行走劈行/多行粘贴，与右键菜单同一条路）。
    pub(crate) fn key_paste(&mut self) {
        if let Some(text) = pc_platform::clipboard::read_text() {
            if !text.is_empty() {
                self.page.edit(|vm, a| {
                    vm.ctx_paste(a, &text);
                });
            }
        }
    }

    fn move_page(&mut self, dir: isize, extend: bool, _window: &Window) {
        let rows = (self.viewport.get().1 / self.line_h.max(1.0)).floor() as isize;
        let delta = rows.max(1) * dir;
        self.page.interact(|vm, a| {
            vm.move_v(a, delta, extend);
        });
    }

    fn undo(&mut self, redo: bool) {
        self.page.edit(|vm, a| {
            if redo {
                vm.redo(a);
            } else {
                vm.undo(a);
            }
        });
    }

    fn cancel(&mut self) {
        let _ = self.page.interact(|vm, _a| {
            vm.cancel_edit();
            vm.set_selection(None);
        });
    }

    fn scroll_rows(&mut self, delta: isize) {
        self.page.interact(|vm, a| {
            vm.scroll_by(a, delta);
        });
    }

    /// 打开文本页右键菜单（`gutter=true` 行号槽，否则正文行内）。
    pub(super) fn open_text_ctx(
        &mut self,
        x: f32,
        y: f32,
        row: usize,
        side: usize,
        gutter: bool,
        cx: &mut Context<Self>,
    ) {
        self.ctx_menu = Some(TextCtxMenu {
            x,
            y,
            row,
            side: side.min(1),
            gutter,
        });
        cx.notify();
    }

    /// 跑一项右键菜单动作（菜单先收起；动作全走 `TextPage` 门面）。
    pub(super) fn run_text_ctx(&mut self, act: TextCtxAct, cx: &mut Context<Self>) {
        let Some(m) = self.ctx_menu.take() else {
            return;
        };
        match act {
            TextCtxAct::Copy => {
                let text = self.page.view().selected_or_line_text();
                if !text.is_empty() {
                    let _ = pc_platform::clipboard::write_text(&text);
                }
            }
            TextCtxAct::Cut => {
                let text = self.page.view().selected_or_line_text();
                // 写不进剪贴板就不删（与旧口径一致）。
                if !text.is_empty() && pc_platform::clipboard::write_text(&text) {
                    self.page.edit(|vm, a| {
                        vm.ctx_cut_selection_or_row(a, m.row, m.side);
                    });
                }
            }
            TextCtxAct::Paste => {
                if let Some(text) = pc_platform::clipboard::read_text() {
                    if !text.is_empty() {
                        self.page.edit(|vm, a| {
                            vm.ctx_paste(a, &text);
                        });
                    }
                }
            }
            TextCtxAct::Delete => {
                self.page.edit(|vm, a| {
                    vm.ctx_delete_selection_or_row(a, m.row, m.side);
                });
            }
            TextCtxAct::ClearRows => {
                self.page.edit(|vm, a| {
                    vm.ctx_clear_rows(a, m.row, m.side);
                });
            }
            TextCtxAct::DeleteMissing => {
                self.page.edit(|vm, a| {
                    vm.ctx_clear_side_rows(a, m.row, m.side);
                });
            }
        }
        cx.notify();
    }

    fn selected_or_line_text(&self) -> String {
        self.page.view().selected_or_line_text()
    }

    /// 竖滚条拖动/翻页：比例 0..1 → 对齐行下标 → `ViewManager::scroll_to`（只走门面）。
    pub(super) fn scroll_to_frac_v(&mut self, frac: f32, cx: &mut Context<Self>) {
        let total = self.page.view().display_total();
        let vp = self.page.view().viewport_rows().max(1);
        let max_top = total.saturating_sub(vp);
        let top = (frac.clamp(0.0, 1.0) * max_top as f32).round() as usize;
        self.page.interact(|vm, a| vm.scroll_to(a, top));
        cx.notify();
    }

    /// 单行框横滚条：比例 0..1（显示层局部量，不改文档/对齐）。
    pub(super) fn scroll_to_frac_h(&mut self, frac: f32, cx: &mut Context<Self>) {
        self.inspect_h.set(frac.clamp(0.0, 1.0));
        cx.notify();
    }
}

/// 导航条配色（解析成 RGB 后进 canvas；视图只做角色选择）。
#[derive(Clone, Copy)]
struct NavPalette {
    bg: u32,
    lane: u32,
    /// 按 class：0 改动 / 1 仅第 0 栏 / 2 仅第 1 栏。
    class: [u32; 3],
    frame: u32,
    cur: u32,
}

impl TextView {
    /// 左侧导航条：**按对齐表行下标定位**（`row / total`），不按文件 x% / 块号。
    ///
    /// - 色块 = `ViewManager::nav()` 的差异段（`bands`，行下标区间）；两列随 `shown` 排；
    /// - 滑块框 = 镜头（`view_top..view_top+viewport_rows`）在整表的比例；
    /// - 点击按落点占整条比例换算成**对齐行下标** → `ViewManager::click_nav`（内部等价
    ///   `row_at_fraction(total, frac)` → `goto_row`，不碰文件字节百分比）；
    /// - 滚轮一格 = 一屏（按镜头行数滚）。
    #[allow(clippy::too_many_arguments)]
    fn nav_col(
        &self,
        nav: Option<&crate::view::NavData>,
        total_rows: usize,
        current_band: Option<usize>,
        slider_center: f32,
        slider_span: f32,
        roles: NavRoles,
        shown: [usize; 2],
        theme: Theme,
        size: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let w = size * crate::view::NAV_COL_FACTOR;
        let palette = NavPalette {
            bg: theme.color(roles.bg),
            lane: theme.color(roles.lane),
            class: [
                theme.color(band_role(0, &roles)),
                theme.color(band_role(1, &roles)),
                theme.color(band_role(2, &roles)),
            ],
            frame: theme.color(roles.thumb_frame),
            cur: theme.color(roles.current_frame),
        };
        let parts: Vec<(usize, usize, u8)> = nav
            .map(|d| d.parts.iter().map(|b| (b.from, b.to, b.class)).collect())
            .unwrap_or_default();
        let cur_range: Option<(usize, usize)> = current_band
            .and_then(|i| nav.and_then(|d| d.bands.get(i)))
            .map(|b| (b.from, b.to));
        let total = nav.map(|d| d.total).unwrap_or(total_rows).max(total_rows);
        let bounds_cell = self.nav_bounds.clone();
        let set_bounds = bounds_cell.clone();
        let draw = canvas(
            |_b, _w, _cx| (),
            move |b, _s, window, _cx| {
                set_bounds.set(Some(b));
                let (bw, bh) = (f32::from(b.size.width), f32::from(b.size.height));
                if bw <= 0.0 || bh <= 0.0 {
                    return;
                }
                let (ox, oy) = (f32::from(b.origin.x), f32::from(b.origin.y));
                let mut quad = |x: f32, y: f32, qw: f32, qh: f32, c: u32| {
                    window.paint_quad(PaintQuad {
                        bounds: Bounds {
                            origin: point(px(ox + x), px(oy + y)),
                            size: ::gpui::size(px(qw), px(qh)),
                        },
                        corner_radii: Corners::default(),
                        background: rgb(c).into(),
                        border_widths: Edges::default(),
                        border_color: transparent_black(),
                        border_style: BorderStyle::default(),
                    });
                };
                quad(0.0, 0.0, bw, bh, palette.bg);
                let pad = 1.0_f32;
                let gap = 2.0_f32;
                let lane_w = ((bw - pad * 2.0 - gap) / 2.0).max(1.0);
                quad(pad, 0.0, lane_w, bh, palette.lane);
                quad(bw - pad - lane_w, 0.0, lane_w, bh, palette.lane);
                // 密度：从字母后缀相同的旧常量取，保持与旧层一致。
                let denom = total.max(1) as f32;
                let col_of = |name: usize| -> f32 {
                    if shown[0] == name {
                        pad
                    } else {
                        bw - pad - lane_w
                    }
                };
                // 着色：按实际差异类型的小块（`parts`），不再被逻辑段混成一种颜色。
                for (a, b, cls) in parts.iter() {
                    if *b <= *a {
                        continue;
                    }
                    let y = (bh * (*a).min(total) as f32 / denom).min(bh);
                    let raw = bh * (*b).min(total).saturating_sub(*a) as f32 / denom;
                    let hh = raw.max(2.0).min((bh - y).max(2.0));
                    match *cls {
                        1 => quad(col_of(0), y, lane_w, hh, palette.class[1]),
                        2 => quad(col_of(1), y, lane_w, hh, palette.class[2]),
                        _ => quad(pad, y, bw - pad * 2.0, hh, palette.class[0]),
                    }
                }
                // 当前逻辑段（`F7` 停的那一段）整段加框，与着色块无关。
                if let Some((a, b)) = cur_range {
                    if b > a {
                        let y = (bh * a.min(total) as f32 / denom).min(bh);
                        let raw = bh * b.min(total).saturating_sub(a) as f32 / denom;
                        let hh = raw.max(4.0).min((bh - y).max(4.0));
                        quad(0.0, y, bw, 1.0, palette.cur);
                        quad(0.0, y + hh - 1.0, bw, 1.0, palette.cur);
                        quad(0.0, y, 1.0, hh, palette.cur);
                        quad(bw - 1.0, y, 1.0, hh, palette.cur);
                    }
                }
                // 滑块框：对齐行坐标里的中心/跨度在整表里的比例（口径见 `filtered_nav_slider`）。
                if total > 0 {
                    let rows = slider_span.max(1.0).min(total as f32);
                    let f = rows / total as f32;
                    let center = slider_center / total as f32;
                    let th = (f * bh).max(40.0).min(bh);
                    let ty = (center * bh - th / 2.0).clamp(0.0, (bh - th).max(0.0));
                    quad(0.0, ty, bw, 1.0, palette.frame);
                    quad(0.0, ty + th - 1.0, bw, 1.0, palette.frame);
                    quad(0.0, ty, 1.0, th, palette.frame);
                    quad(bw - 1.0, ty, 1.0, th, palette.frame);
                }
            },
        )
        .absolute()
        .inset_0();
        let click_bounds = bounds_cell;
        let on_click = cx.listener(
            move |this: &mut Self, ev: &MouseDownEvent, _w, cx: &mut Context<Self>| {
                let Some(b) = click_bounds.get() else {
                    return;
                };
                let h = f32::from(b.size.height);
                if h <= 0.0 {
                    return;
                }
                let rel = ((f32::from(ev.position.y) - f32::from(b.origin.y)) / h).clamp(0.0, 1.0);
                this.page.interact(|vm, a| {
                    vm.click_nav(a, rel);
                });
                cx.notify();
            },
        );
        let wheel = cx.listener(
            move |this: &mut Self, ev: &ScrollWheelEvent, _w, cx: &mut Context<Self>| {
                let dy = f32::from(ev.delta.pixel_delta(px(1.0)).y);
                if dy == 0.0 {
                    return;
                }
                let page = ((this.viewport.get().1 / this.line_h.max(1.0)).floor() as isize).max(1);
                this.scroll_rows(if dy > 0.0 { -page } else { page });
                cx.notify();
            },
        );
        div()
            .relative()
            .flex_none()
            .w(px(w))
            .h_full()
            .bg(rgb(palette.bg))
            .on_mouse_down(MouseButton::Left, on_click)
            .on_scroll_wheel(wheel)
            .child(draw)
            .into_any_element()
    }
}

