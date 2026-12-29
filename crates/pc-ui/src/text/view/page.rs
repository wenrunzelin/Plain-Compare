//! **D1b 接线（E6a）**：一页文本比较的装配——`PageSession`（控制器）+ `ViewManager`（视图）。
//!
//! 无 gpui 依赖，可单测；壳 / gpui 页面只经它做一页的生命周期与命令：
//!
//! - **控制器**（`PageSession`）只管装配 / 转交 / 生命周期 / 配色角色；
//!   **视图**（`ViewManager`）管一窗、导航、编辑、撤销、查找；本层只把它们组合起来。
//! - `open(side, path)` → `PageSession::open`（换侧先 `invalidate`：清旧历史/缓冲/查找、作废视图）
//!   → 两侧齐 → `refresh` 出新一窗；**只读只在"打开"时经 [`OpenNote::readonly`] 提醒**。
//! - `save(side)` = **`ViewManager::flush`**（提交未落笔的行内文本 → 落盘的是新字）→
//!   **`PageSession::save`**（`getEditedDoc` → `write_blocks`）→ 视图按新事实刷新；
//!   遇 `ReadOnly` → [`SaveNote::ReadOnly`]（壳层提示**只读栏的编辑结果可另存为**）。
//! - **外部修改**：`heartbeat()`（空 = 没改 / 1 个 / 2 个 + 修改时间 ns）——壳层在
//!   低频定时（3–5 s）+ 窗口激活/恢复 + 保存前 + 重载前 调；有改 → 提示 → 用户确认后
//!   `reload(side)`（重建 `Aligner` + 视图换表）。
//! - `detach(side)` / `close()`（换页 / 关页）：卸侧 + 清视图历史/缓冲/查找 + 换表。
//! - 要编辑 / 要同时借对齐门面的查询，走 `edit(...)` / `view_with(...)`（不越过本层自取）。

use pc_core::config::Settings;
use pc_core::text::align::Aligner;
use pc_core::text::contract::{Changed, ReloadNote, ReloadReason, SaveErr};
use pc_platform::file_manager::ReloadOutcome;
use pc_core::{AppError, Msg};
use pc_platform::page_session::{
    AttachErr, HeartbeatJob, PageSession, ReloadBatchDone, ReloadBatchJob, SaveDone, SaveJob,
};
use std::rc::Rc;
use std::sync::Arc;

use crate::app::work_desk::WorkProgress;
use pc_platform::SaveBytesSink;

use super::shortcuts::TextShortcuts;
use super::{Focus, ViewManager};

/// 打开一侧的回执。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenNote {
    /// 这一侧打开时是只读的——壳层在**打开时**提示一句。
    pub readonly: bool,
    /// 两侧都就绪、已有对齐门面（能画比较页了）。
    pub ready: bool,
}

/// 保存一侧的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveNote {
    /// 写盘了（新字节数）。
    Saved { bytes: u64 },
    /// 没有可写的（没编辑过）。
    Nothing,
    /// 这一栏只读：壳层提示用户"只读栏的编辑结果可以**另存为**"。
    ReadOnly,
    /// 其它失败（磁盘 / IO / 越界等）：键 + 参数，壳层用 `i18n.m` 成句（F2-8）。
    Failed(Msg),
}

/// 一页文本比较（一个实例 = 一页）。
/// 状态栏所需的结构化文本页现场（TS-07）：标签翻译与"侧+行号，列"文案留壳层。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextStatusParts {
    pub total: usize,
    pub same: usize,
    pub groups: usize,
    pub diff: usize,
    /// 按显示左/右换算后的仅一侧独有数（与 `counts()` 同口径）。
    pub left_only: usize,
    pub right_only: usize,
    pub minor: usize,
    /// 光标位置：显示在左/右、行号（无行号则 `None`）、列。
    pub position: Option<TextPosInfo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextPosInfo {
    /// 光标所在栏显示在屏幕右侧？
    pub shown_right: bool,
    pub line_no: u32,
    pub col: usize,
}

/// 菜单用的文本页现场（纯值）：复制方向可用性 + 撤销/重做可用性。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextMenuFlags {
    pub copy_left: bool,
    pub copy_right: bool,
    pub undo: bool,
    pub redo: bool,
}

pub struct TextPage {
    session: PageSession,
    view: ViewManager,
    /// 页级后台 IO 在途（打开/重载）：为真时编辑门面让位（防重读撞上编辑）。
    io_busy: bool,
    /// 按侧记的保存写盘在途：两栏可以同时各存各的（菜单「保存编辑过的文件」一次存两侧），
    /// 互不挤占；对外 `is_io_busy` 与编辑让位把任一侧在途都算进去。
    save_busy: [bool; 2],
    /// 保存冻结（按侧）：`Some(进度句柄)` = 该侧正在写盘——编辑冻结为只读态，
    /// 该侧编码行居中显示「仅浏览」+ 进度条；写盘结束即清掉（恢复读写）。
    /// 冻结期间只禁「改内容」；滚动/选择/定位走 `interact`，照常可用。
    save_freeze: [Option<Arc<WorkProgress>>; 2],
    /// 文本比较页的页级快捷键管理器（第二站；视图页级控制器持有）。
    pub(super) shortcuts: Rc<TextShortcuts>,
    /// 重载留痕计数（按侧）：本页 `reload_as` 每侧重载次数；`reload_missing` 专计
    /// `SnapshotMissing`（F2-7b；dump 的 `view.text.reloads` / `reload_missing` 读这里）。
    reloads: [u32; 2],
    reload_missing: [u32; 2],
}

impl Default for TextPage {
    fn default() -> Self {
        Self::new()
    }
}

impl TextPage {
    /// 页级初始化（配色角色用内置默认）。
    pub fn new() -> Self {
        let session = PageSession::new();
        let mut view = ViewManager::new();
        view.set_nav_roles(session.nav_roles());
        Self {
            session,
            view,
            io_busy: false,
            save_busy: [false, false],
            save_freeze: [None, None],
            shortcuts: Rc::new(TextShortcuts::default()),
            reloads: [0; 2],
            reload_missing: [0; 2],
        }
    }

    /// 页级初始化（带软件配置：控制器从配置取配色角色交给视图）。
    pub fn with_settings(s: &Settings) -> Self {
        let session = PageSession::with_settings(s);
        let mut view = ViewManager::new();
        view.set_nav_roles(session.nav_roles());
        // 显示层默认值先取全局「文本比较默认设置」；打开会话时 `set_text_rules` 再按会话覆盖。
        let defaults = pc_core::TextRules::from_settings(s);
        view.set_display_rules(defaults.tab_width, defaults.diff_gap);
        Self {
            session,
            view,
            io_busy: false,
            save_busy: [false, false],
            save_freeze: [None, None],
            shortcuts: Rc::new(TextShortcuts::default()),
            reloads: [0; 2],
            reload_missing: [0; 2],
        }
    }

    /// 配置变更（换主题 / 皮肤）后重取配色角色。
    pub fn apply_settings(&mut self, s: &Settings) {
        self.session.apply_settings(s);
        self.view.set_nav_roles(self.session.nav_roles());
    }

    /// **套用文本会话规则**（忽略空白/大小写/行尾、对齐与行内粒度、配对门槛）：
    /// 变了就按当前两侧快照重建对齐表并作废/刷新视图（对齐行下标全换）。
    ///
    /// 显示层两项（TAB 宽度 / 差异段间距）无论对齐是否重建都同步给视图：
    /// 它们不改对齐表，只影响渲染（且可能因换规则要重画，调用方负责 notify）。
    pub fn set_text_rules(&mut self, rules: &pc_core::TextRules) -> bool {
        self.view.set_display_rules(rules.tab_width, rules.diff_gap);
        let changed = self.session.set_align_options(rules.to_align_options());
        if changed {
            self.view.invalidate();
            self.sync_view();
        }
        changed
    }

    // ------------------------------------------------------------ 查询口

    /// 视图门面（只读查询：`rows / status / nav / find_state / inspect ...`）。
    pub fn view(&self) -> &ViewManager {
        &self.view
    }

    /// 对齐门面（只读；渲染 / 诊断）。
    pub fn aligner(&self) -> Option<&Aligner> {
        self.session.aligner().ok()
    }

    /// 视图 + 只读对齐门面一起借（`find / f7 / click_nav / inspect / goto_row` 这类要两边都借的查询）。
    pub fn view_with<R>(&mut self, f: impl FnOnce(&mut ViewManager, &Aligner) -> R) -> Option<R> {
        let a = self.session.aligner().ok()?;
        Some(f(&mut self.view, a))
    }

    /// 视图 + 可变对齐门面一起借（**编辑动作**：`begin_edit / input_text / flush / undo ...`）。
    /// 后台文件 IO 在途时让位（编辑不落笔，避免与写盘/重读竞争）。
    pub fn edit<R>(&mut self, f: impl FnOnce(&mut ViewManager, &mut Aligner) -> R) -> Option<R> {
        if self.io_busy || self.save_busy[0] || self.save_busy[1] || self.has_save_freeze() {
            return None;
        }
        let a = self.session.aligner_mut().ok()?;
        Some(f(&mut self.view, a))
    }

    /// 视图 + 可变对齐门面（**非改内容动作**：滚动 / 走光标 / 选区 / 定位 / 导航点选）。
    /// 保存冻结期间读写被禁，但这些「只是看和选」的动作必须照常可用；打开/重载页级 IO
    /// 在途时仍让位。进入冻结前行内缓冲已被 flush，所以这些路径里的 `flush` 是空操作。
    pub fn interact<R>(&mut self, f: impl FnOnce(&mut ViewManager, &mut Aligner) -> R) -> Option<R> {
        if self.io_busy {
            return None;
        }
        let a = self.session.aligner_mut().ok()?;
        Some(f(&mut self.view, a))
    }

    /// 保存开始前把未落笔的行内缓冲提交掉（之后冻结期间才允许非改内容的 `interact`）。
    pub fn flush_inline_for_save(&mut self) {
        if let Ok(a) = self.session.aligner_mut() {
            self.view.flush(a);
        }
    }

    /// 后台 IO 在途标记（打开/重载）。为真时 `edit` / `interact` 让位。
    pub fn set_io_busy(&mut self, on: bool) {
        self.io_busy = on;
    }

    pub fn is_io_busy(&self) -> bool {
        self.io_busy || self.save_busy[0] || self.save_busy[1]
    }

    /// 保存开始登记该侧冻结（编辑只读 + 编码行显示「仅浏览」与进度条）。
    pub fn begin_save_freeze(&mut self, side: usize, progress: Arc<WorkProgress>) {
        self.save_freeze[side.min(1)] = Some(progress);
    }

    /// 一侧保存收尾：解除该侧冻结（恢复读写）。
    pub fn end_save_freeze(&mut self, side: usize) {
        self.save_freeze[side.min(1)] = None;
    }

    /// 清掉全部保存冻结（换表重装 / 取消）。
    pub fn clear_save_freeze(&mut self) {
        self.save_freeze = [None, None];
    }

    /// 任一侧冻结中（视图泵据此重绘）。
    pub fn has_save_freeze(&self) -> bool {
        self.save_freeze[0].is_some() || self.save_freeze[1].is_some()
    }

    /// 该侧冻结进度 `0..=1`：只反映写盘（按已处理字节 / 总字节）。该侧没冻结 → `None`。
    pub fn freeze_fraction(&self, side: usize) -> Option<f32> {
        let p = self.save_freeze.get(side.min(1))?.as_ref()?;
        let (done, total) = p.snapshot();
        if total > 0 {
            let f = (done.min(total) as f64 / total as f64) as f32;
            Some(f.clamp(0.0, 1.0))
        } else {
            Some(0.0)
        }
    }

    /// 后台打开完成：整份装回准备好的 `PageSession`（换表 → 清历史/缓冲/查找 → 刷新视图）。
    pub fn install_prepared_open(&mut self, session: PageSession) {
        self.session = session;
        self.io_busy = false;
        self.save_busy = [false, false];
        self.clear_save_freeze();
        self.view.invalidate();
        self.sync_view();
    }

    /// 重读准备（后台作业，不改本对象）：校验与快照在这里取，读盘+对齐交后台。
    pub fn begin_reload_batch(
        &self,
        sides: &[usize],
        reason: ReloadReason,
    ) -> ReloadBatchJob {
        self.session.begin_reload_batch(sides, reason)
    }

    /// 后台重读完成：装回结果、按原口径累计重载计数、变了就换表刷新，返回每侧结果。
    pub fn finish_reload_batch(
        &mut self,
        done: ReloadBatchDone,
    ) -> Vec<(usize, Result<ReloadOutcome, SaveErr>)> {
        let outcomes = self.session.finish_reload_batch(done);
        self.io_busy = false;
        self.save_busy = [false, false];
        self.clear_save_freeze();
        let mut need_invalidate = false;
        for (side, res) in &outcomes {
            if let Ok(out) = res {
                let side = *side;
                self.reloads[side] = self.reloads[side].saturating_add(1);
                if out.note.reason == ReloadReason::SnapshotMissing {
                    self.reload_missing[side] = self.reload_missing[side].saturating_add(1);
                }
                if out.changed || out.note.reason == ReloadReason::UserReload {
                    need_invalidate = true;
                }
            }
        }
        if need_invalidate {
            self.view.invalidate();
            self.sync_view();
        }
        outcomes
    }

    /// 保存准备（主线程）：flush 行内缓冲 → 取编辑块/校验只读；写盘与重建对齐交后台。
    pub fn begin_save(&mut self, side: usize) -> Result<Option<SaveJob>, SaveErr> {
        self.begin_save_with(side, None, false)
    }

    /// 同 [`Self::begin_save`]，并带写盘字节进度回调与「编辑过程中是否保留备份」。
    pub fn begin_save_with(
        &mut self,
        side: usize,
        on_bytes: Option<SaveBytesSink>,
        keep_backup: bool,
    ) -> Result<Option<SaveJob>, SaveErr> {
        if self.io_busy {
            return Err(SaveErr::Io(pc_core::IoCause::invalid("text page io busy")));
        }
        let s = side.min(1);
        if self.save_busy[s] {
            return Err(SaveErr::Io(pc_core::IoCause::invalid(
                "text side already saving",
            )));
        }
        if let Ok(a) = self.session.aligner_mut() {
            self.view.flush(a);
        }
        match self.session.begin_save_with(side, on_bytes, keep_backup) {
            Ok(Some(job)) => {
                self.save_busy[s] = true;
                Ok(Some(job))
            }
            other => other,
        }
    }

    /// 保存完成（主线程）：装回结果；成功换表刷新，失败按原口径给 `SaveNote`。
    pub fn finish_save(&mut self, side: usize, result: Result<SaveDone, SaveErr>) -> SaveNote {
        let s = side.min(1);
        self.save_busy[s] = false;
        self.save_freeze[s] = None;
        match result {
            Ok(done) => {
                let written = self.session.finish_save(done);
                self.view.invalidate();
                self.sync_view();
                match written {
                    Some(w) => SaveNote::Saved { bytes: w.bytes },
                    None => SaveNote::Nothing,
                }
            }
            Err(SaveErr::ReadOnly) => {
                self.sync_view();
                SaveNote::ReadOnly
            }
            Err(e) => {
                self.sync_view();
                SaveNote::Failed(e.msg())
            }
        }
    }

    /// 外部改动探测作业（只读 mtime/size，后台跑）。
    pub fn heartbeat_job(&self) -> HeartbeatJob {
        self.session.heartbeat_job()
    }

    /// 取走视图已提交编辑组的日志事实（壳层写成会话日志；取走即清）。
    pub fn take_edit_notes(&mut self) -> Vec<super::TextEditNote> {
        self.view.take_edit_notes()
    }

    /// **设选区/光标**（诊断与拖选共用）：`side` 栏 `anchor..=head`（行、字节列 0 起）。
    pub fn select_range(
        &mut self,
        side: usize,
        anchor: (usize, usize),
        head: (usize, usize),
    ) -> bool {
        if let Ok(a) = self.session.aligner_mut() {
            self.view.set_selection_range(a, side, anchor, head)
        } else {
            false
        }
    }

    // ------------------------------------------------------------ 壳层命令（转交视图 + 对齐门面）

    /// 交换左右显示（只换 `shown`；数据/对齐/一窗不动）。
    pub fn swap_sides(&mut self) {
        if let Ok(a) = self.session.aligner() {
            self.view.swap_sides(a);
        }
    }

    /// 导航条点击：落点比例 → **对齐表行下标**（`row_at_fraction(total, frac)`）→ 定位。
    pub fn click_nav(&mut self, frac: f32) -> Option<usize> {
        let a = self.session.aligner().ok()?;
        self.view.click_nav(a, frac)
    }

    /// `F7` / `Shift+F7`：跳到下一 / 上一差异段段首（到头绕回）。
    pub fn f7(&mut self, forward: bool) -> Option<(usize, bool)> {
        let a = self.session.aligner().ok()?;
        self.view.f7(a, forward)
    }

    /// 定位到对齐行 `row`（窗内只滚镜头，窗外换窗；光标落该行行首）。
    pub fn goto_row(&mut self, row: usize) {
        if let Ok(a) = self.session.aligner() {
            self.view.goto_row(a, row);
        }
    }

    /// 提交查找（命中表全留；定位按窗口/镜头规则，见 `ViewManager::find`）。
    pub fn find(&mut self, side: usize, pat: &str) -> bool {
        if let Ok(a) = self.session.aligner() {
            self.view.find(a, side, pat)
        } else {
            false
        }
    }

    pub fn find_next(&mut self) -> bool {
        if let Ok(a) = self.session.aligner() {
            self.view.find_next(a)
        } else {
            false
        }
    }

    pub fn find_prev(&mut self) -> bool {
        if let Ok(a) = self.session.aligner() {
            self.view.find_prev(a)
        } else {
            false
        }
    }

    pub fn find_close(&mut self) {
        self.view.find_close();
    }

    /// 查找命令分派（Shell 只调这一条，分支判定归这里）：
    /// - `from_first`（回车提交新词）：从当前栏第一处起按 `needle` 重找；
    /// - 否则接着上一次落点走一步（`backward` = 上一处 / 下一处）；
    /// - 走不动且当前没有查找状态（还没搜过 / 已关闭）：回退成按 `needle` 首找。
    pub fn find_command(&mut self, side: usize, needle: &str, backward: bool, from_first: bool) {
        if from_first {
            self.find(side, needle);
            return;
        }
        let ok = if backward {
            self.find_prev()
        } else {
            self.find_next()
        };
        if !ok && self.view().find_state().is_none() {
            self.find(side, needle);
        }
    }

    pub fn undo(&mut self) -> bool {
        if let Ok(a) = self.session.aligner_mut() {
            self.view.undo(a)
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if let Ok(a) = self.session.aligner_mut() {
            self.view.redo(a)
        } else {
            false
        }
    }

    pub fn can_undo(&self) -> bool {
        self.view.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.view.can_redo()
    }

    /// **把焦点行复制到目标栏同一对齐行**（旧「复制到对侧」命令）：目标格缺行也可直接写；
    /// 文本已相同 → 不动表返回 `false`。
    pub fn copy_focus_line_to(&mut self, dst_side: usize) -> bool {
        let Some(f) = self.view.focus() else {
            return false;
        };
        if dst_side > 1 || dst_side == f.side {
            return false;
        }
        let Some(text) = self.view.cell(f.row, f.side).map(|c| c.text.clone()) else {
            return false;
        };
        if self
            .view
            .cell(f.row, dst_side)
            .map(|c| c.text.as_str())
            == Some(text.as_str())
        {
            return false;
        }
        if let Ok(a) = self.session.aligner_mut() {
            self.view.set_row_text(a, f.row, dst_side, &text)
        } else {
            false
        }
    }

    /// **跨栏复制（方向版，指定行）**：把 `row` 行的 `src` 栏抄到对侧同一对齐行；
    /// 对侧缺行也可直接写（A6：先转成非缺行再写入）；源缺行或已相同不动表返回 `false`。
    pub fn copy_row_to(&mut self, row: usize, to_right: bool) -> bool {
        let (src, dst) = if to_right { (0, 1) } else { (1, 0) };
        let Some(text) = self.view.cell(row, src).map(|c| c.text.clone()) else {
            return false;
        };
        if self
            .view
            .cell(row, dst)
            .map(|c| c.text.as_str())
            == Some(text.as_str())
        {
            return false;
        }
        if let Ok(a) = self.session.aligner_mut() {
            let kind = if to_right {
                crate::view::TextEditKind::CopyToRight
            } else {
                crate::view::TextEditKind::CopyToLeft
            };
            self.view.note_edit(a, kind, dst, row);
            self.view.set_row_text(a, row, dst, &text)
        } else {
            false
        }
    }

    /// **跨栏复制（方向版）**：把焦点行（无焦点取第 0 行）抄到对侧同一对齐行。
    pub fn copy_line_to(&mut self, to_right: bool) -> bool {
        let row = self.view.focus().map(|f| f.row).unwrap_or(0);
        self.copy_row_to(row, to_right)
    }

    /// 设为缺行（菜单「设为缺行」：只置缺；两栏都缺时同组追加删行——见 `ViewManager::clear_side`）。
    pub fn clear_side_at(&mut self, row: usize, side: usize) -> bool {
        if let Ok(a) = self.session.aligner_mut() {
            self.view.clear_side(a, row, side)
        } else {
            false
        }
    }

    /// 设为空行（菜单「设为空行」：`SetRow ""`，行还在、地址还在）。
    pub fn clear_content_rows(
        &mut self,
        rows: std::ops::Range<usize>,
        side: usize,
    ) -> bool {
        if let Ok(a) = self.session.aligner_mut() {
            self.view.clear_content(a, rows, side)
        } else {
            false
        }
    }

    /// 在 `anchor` 前/后插一行（空占位行）；返回新行下标。
    pub fn insert_row_at(
        &mut self,
        anchor: usize,
        after: bool,
    ) -> Option<usize> {
        let at = if after {
            pc_core::text::contract::InsertWhere::After
        } else {
            pc_core::text::contract::InsertWhere::Before
        };
        if let Ok(a) = self.session.aligner_mut() {
            self.view.insert_row_at(a, anchor, at)
        } else {
            None
        }
    }

    /// 删一行（**仅两栏都缺行**才成功，否则不动表返回 `false`）。
    pub fn delete_row_at(&mut self, row: usize) -> bool {
        if let Ok(a) = self.session.aligner_mut() {
            self.view.delete_row_at(a, row)
        } else {
            false
        }
    }

    /// 置缺一格（只置缺、不删行）。
    pub fn null_row_at(&mut self, row: usize, side: usize) -> bool {
        if let Ok(a) = self.session.aligner_mut() {
            self.view.null_row_at(a, row, side)
        } else {
            false
        }
    }

    /// 整行写文本（同文本不动表）。
    pub fn set_row_text(&mut self, row: usize, side: usize, text: &str) -> bool {
        if let Ok(a) = self.session.aligner_mut() {
            self.view.set_row_text(a, row, side, text)
        } else {
            false
        }
    }

    /// **性能基准造现场（F2-9）**：均匀把 `n` 条对齐行在 0 栏改脏（只走 `Aligner::set_row`
    /// 与一次 `mark_version`，不做逐行撤销组/重画），返回实际改脏的行数。
    /// 改完清视图历史并换表刷新，之后 `save(0)` 面对的就是 N 条脏行。
    pub fn diag_make_dirty_rows(&mut self, n: usize) -> usize {
        let Ok(a) = self.session.aligner_mut() else {
            return 0;
        };
        let total = a.count_rows();
        if total == 0 || n == 0 {
            return 0;
        }
        let step = (total / n).max(1);
        let mut done = 0usize;
        for k in 0..n {
            let r = k.saturating_mul(step);
            if r >= total {
                break;
            }
            let text = format!("dirty row {k} 0123456789");
            if a.set_row(r, 0, &text).is_ok() {
                done += 1;
            }
        }
        a.mark_version();
        self.view.clear_history();
        self.view.invalidate();
        self.sync_view();
        done
    }

    /// 工具栏过滤器选中项。
    pub fn filter(&self) -> crate::view::TextFilter {
        self.view.filter()
    }

    /// 换工具栏过滤器：真的过滤显示行（全部 / 差异 / 相同 / 上下文）。
    /// 两侧还没就绪（无对齐表）时先记档，刷新后生效。
    pub fn set_filter(&mut self, f: crate::view::TextFilter) -> bool {
        match self.session.aligner() {
            Ok(a) => self.view.set_filter(a, f),
            Err(_) => self.view.set_filter_pending(f),
        }
    }

    /// 按**某侧行号**（1 起）跳到对应对齐行；找不到返回 `None`。
    /// 过滤视图下目标行被隐藏时落在最近的可见行，返回值是实际落点。
    pub fn goto_line_no(&mut self, side: usize, no: u32) -> Option<usize> {
        let side = side.min(1);
        let a = self.session.aligner().ok()?;
        let row = self.view.row_of_line_no(a, side, no)?;
        self.view.goto_row(a, row);
        self.view.set_focus(Some(Focus { row, side, col: 0 }));
        Some(self.view.focus().map(|f| f.row).unwrap_or(row))
    }

    /// 地址框当前行的显示文本（选中侧）。
    ///
    /// 形式 `y-x%-z`：y = 块号、x% = 该块内的行进度、z = 块内行号；只有一块（y 恒为 1）
    /// 时隐藏 y，显示 `x%-z`。x% 按**选中侧**的文件/块行数算：首行 0%、末行 100%；
    /// 该侧缺行/插入行（无行号）给空串；拿不到文件行数事实时退化只显示行号（省略 x%）。
    pub fn addr_text(&self, row: usize, side: usize) -> String {
        let side = side.min(1);
        let Some(no) = self.view.cell(row, side).and_then(|c| c.no) else {
            return String::new();
        };
        let Some(lines) = self.file_facts(side).map(|f| f.lines).filter(|n| *n > 0) else {
            return no.to_string();
        };
        let pct = if lines <= 1 {
            0
        } else {
            (((no.saturating_sub(1)) as f64 * 100.0) / (lines - 1) as f64)
                .round()
                .clamp(0.0, 100.0) as u32
        };
        // 目前文本页一次完整载入（<128MB）只有一块；将来分块时把 (block, total_blocks) 换真值。
        format_addr_text(1, 1, pct, u64::from(no))
    }

    /// **地址框跳转**：`"123"` / `"x%-z"`（单块） / `"y-z"` / `"y-x%-z"` 取末段行号；
    /// `"50%"` 按**选中侧**文件行数换算目标行（拿不到事实时退回按对齐行比例落行）。
    pub fn jump_addr(&mut self, raw: &str, side: usize) -> bool {
        let t = raw.trim();
        if let Some(no) = parse_addr_line(t) {
            return self.goto_line_no(side, no).is_some();
        }
        if let Some(pct) = parse_addr_percent(t) {
            let side = side.min(1);
            if let Some(lines) = self.file_facts(side).map(|f| f.lines).filter(|n| *n > 0) {
                let target = if lines <= 1 {
                    1
                } else {
                    ((pct / 100.0) * (lines - 1) as f64)
                        .round()
                        .clamp(0.0, (lines - 1) as f64) as u32
                        + 1
                };
                return self.goto_line_no(side, target).is_some();
            }
            let Ok(a) = self.session.aligner() else {
                return false;
            };
            let total = a.count_rows();
            if total == 0 {
                return false;
            }
            let row = (((pct / 100.0) * total as f64).round() as usize).min(total - 1);
            self.view.goto_row(a, row);
            return true;
        }
        false
    }

    /// 告诉视图镜头一次能显示多少行（渲染层按视口高/行高算）。
    pub fn set_viewport_rows(&mut self, rows: usize) {
        self.view.set_viewport_rows(rows);
    }

    // ------------------------------------------------------------ 保存/壳层要的窄问句

    /// 这一侧现在有没有**未保存的编辑**（对齐侧有例外行 → 脏）。
    /// 壳层保存前/提示前问它；不碰旧编辑器状态。
    pub fn is_dirty(&self, side: usize) -> bool {
        let in_table = self
            .session
            .aligner()
            .map(|a| !a.get_edited_doc(side).is_empty())
            .unwrap_or(false);
        in_table || self.view.inline_dirty_side() == Some(side)
    }

    /// 这一侧是否只读（打开时的文件属性；只读栏保存返回 [`SaveNote::ReadOnly`]）。
    pub fn is_readonly(&self, side: usize) -> bool {
        self.session
            .file(side)
            .map(|f| f.is_readonly())
            .unwrap_or(false)
    }

    /// 这一侧的文件事实快照（编码/行尾/行数/字节/只读/编码插件；壳层状态行与保存提示用）。
    pub fn file_facts(&self, side: usize) -> Option<pc_core::text::contract::FileFacts> {
        self.session.file(side).ok().map(|f| f.facts_snapshot().clone())
    }

    /// 状态栏计数（**按栏名** 0/1 排；交换左右只换显示，数字不互换）。
    pub fn counts(&self) -> Option<pc_core::Counts> {
        let st = self.view.status()?;
        let shown = self.view.shown();
        let (only0, only1) = if shown[0] == 1 {
            (st.right_only, st.left_only)
        } else {
            (st.left_only, st.right_only)
        };
        Some(pc_core::Counts {
            total: st.total,
            same: st.same,
            diff: st.diff,
            only0,
            only1,
            special: 0,
            containers: 0,
        })
    }

    /// 左右显示顺序（`shown[0]` = 屏幕左半显示的栏名 0/1）。
    pub fn shown(&self) -> [usize; 2] {
        self.view.shown()
    }

    /// 当前光标落点 `(行, 栏)`（纯查询；工具栏/菜单/保存用）。
    pub fn focus_point(&self) -> Option<(usize, usize)> {
        self.view.focus().map(|f| (f.row, f.side))
    }

    /// 当前光标落在哪一栏（0/1）；无焦点 → `None`。
    pub fn focus_side(&self) -> Option<usize> {
        self.view.focus().map(|f| f.side.min(1))
    }

    /// 跨侧复制两方向可用性 `(left_ok, right_ok)`（见 `ViewManager::copy_flags`）。
    pub fn copy_flags(&self) -> (bool, bool) {
        self.view.copy_flags()
    }

    /// 工具栏 4 个动态可用位（见 `ViewManager::toolbar_flags`）。
    pub fn toolbar_flags(&self) -> (bool, bool, bool, bool) {
        self.view.toolbar_flags()
    }

    /// 菜单用的文本现场：复制方向 + 撤销（含行内未落笔缓冲）+ 重做。
    pub fn menu_flags(&self) -> TextMenuFlags {
        TextMenuFlags {
            copy_left: self.copy_flags().0,
            copy_right: self.copy_flags().1,
            undo: self.can_undo() || self.view.inline_dirty_side().is_some(),
            redo: self.can_redo(),
        }
    }

    /// 第一条脏侧（0 先于 1）；没有脏侧 → `None`。
    pub fn first_dirty_side(&self) -> Option<usize> {
        (0..2usize).find(|s| self.is_dirty(*s))
    }

    /// 各侧脏不脏 `[side0, side1]`。
    pub fn dirty_sides(&self) -> [bool; 2] {
        [self.is_dirty(0), self.is_dirty(1)]
    }

    /// 状态栏结构化现场（总行数/相同/段数/差异/独有/次要/光标位置）；无计数 → `None`。
    pub fn status_parts(&self) -> Option<TextStatusParts> {
        let c = self.counts()?;
        let groups = self.view.status().map(|s| s.groups).unwrap_or(0);
        let minor = self.view.status().map(|s| s.minor).unwrap_or(0);
        let position = self.view.focus().and_then(|f| {
            let no = self.view.cell(f.row, f.side).and_then(|c| c.no)?;
            Some(TextPosInfo {
                shown_right: self.view.shown()[1] == f.side,
                line_no: no,
                col: f.col,
            })
        });
        Some(TextStatusParts {
            total: c.total,
            same: c.same,
            groups,
            diff: c.diff,
            left_only: c.only0,
            right_only: c.only1,
            minor,
            position,
        })
    }

    // ------------------------------------------------------------ 生命周期 / 命令

    /// **打开一侧**：`PageSession::open`（`FileManager::open → Arc<Lines>`）。
    ///
    /// 换侧 = 换表：先作废视图（清旧历史/缓冲/查找）；两侧齐 → 自动建 `Aligner` → `refresh`
    /// 出新一窗。`readonly` 在**打开时**交给壳层提示；`ready` 说两侧齐了没有。
    /// 重新打开同一侧请先 `detach(side)` / `close()`。
    pub fn open(&mut self, side: usize, path: &str) -> Result<OpenNote, AttachErr> {
        self.session.open(side, path)?;
        let readonly = self.session.file(side).map(|f| f.is_readonly()).unwrap_or(false);
        // 换侧 = 换表：旧历史/缓冲/查找作废（新 Aligner 的 rev 可能从 1 重起）。
        self.view.invalidate();
        let ready = self.sync_view();
        Ok(OpenNote { readonly, ready })
    }

    /// 视图按当前会话同步：有对齐门面就 `refresh`（带两侧文件门面的窄问句/事实）；没齐 → `false`。
    fn sync_view(&mut self) -> bool {
        let Ok(a) = self.session.aligner() else {
            return false;
        };
        let files = [self.session.file(0).ok(), self.session.file(1).ok()];
        self.view.refresh(a, files);
        true
    }

    /// **保存一侧**（唯一写入口）：
    /// `ViewManager::flush`（提交未落笔的行内文本；无编辑不动）→ `PageSession::save`
    /// （`getEditedDoc` → `write_blocks`）→ 视图按新事实刷新。
    pub fn save(&mut self, side: usize) -> SaveNote {
        self.save_with_policy(side, false)
    }

    /// 同步保存（dump 模式 / 旧调用）：带 `TextRules.keep_backup` 备份策略。
    pub fn save_with_policy(&mut self, side: usize, keep_backup: bool) -> SaveNote {
        if let Ok(a) = self.session.aligner_mut() {
            self.view.flush(a);
        }
        let res = self.session.save_with_policy(side, keep_backup);
        match res {
            Ok(Some(w)) => {
                // 写成功 = 基线前移：对齐门面已按新快照重建 → 视图换表（历史/查找清空）再刷新。
                self.view.invalidate();
                self.sync_view();
                SaveNote::Saved { bytes: w.bytes }
            }
            Ok(None) => {
                self.sync_view();
                SaveNote::Nothing
            }
            Err(SaveErr::ReadOnly) => {
                self.sync_view();
                SaveNote::ReadOnly
            }
            Err(e) => {
                self.sync_view();
                SaveNote::Failed(e.msg())
            }
        }
    }

    /// **心跳**：问两侧文件被外部改了吗（空 = 没改；1 个 / 2 个 = 改了的栏名 + 修改时间 ns）。
    /// 触发时机由壳层定：低频定时（3–5 s）+ 窗口激活/恢复 + 保存前 + 重载前。
    pub fn heartbeat(&self) -> Vec<(usize, u64)> {
        self.session.heartbeat()
    }

    /// **重读一侧**（旧口径/单测）：按外部改动原因；返回是否真的变了。
    pub fn reload(&mut self, side: usize) -> Result<bool, SaveErr> {
        self.reload_as(side, ReloadReason::ExternalChange)
            .map(|(changed, _)| changed)
    }

    /// **重读一侧并留痕（F2-7b）**：`PageSession::reload_as(side, reason)`；变了就按新快照
    /// 重建 `Aligner` → 视图换表（`invalidate` + `refresh`）。`UserReload` 即使文件没变也
    /// 换表（放弃页内未保存编辑）。返回 `(changed, note)`；`note` 已计入本页按侧累计：
    /// `reloads[side]` 每次 +1，`reload_missing[side]` 只在 `reason == SnapshotMissing` 时 +1。
    pub fn reload_as(
        &mut self,
        side: usize,
        reason: ReloadReason,
    ) -> Result<(bool, ReloadNote), SaveErr> {
        let side = side.min(1);
        let out = self.session.reload_as(side, reason)?;
        let note = out.note;
        self.reloads[side] = self.reloads[side].saturating_add(1);
        if note.reason == ReloadReason::SnapshotMissing {
            self.reload_missing[side] = self.reload_missing[side].saturating_add(1);
        }
        if out.changed || reason == ReloadReason::UserReload {
            self.view.invalidate();
            self.sync_view();
        }
        Ok((out.changed, note))
    }

    /// 重载留痕累计：`(reloads[2], reload_missing[2])`（dump 用）。
    pub fn reload_counts(&self) -> ([u32; 2], [u32; 2]) {
        (self.reloads, self.reload_missing)
    }

    /// **卸下一侧**（`PageSession::detach`）：旧表失效 → 视图历史/缓冲/查找清空并作废。
    pub fn detach(&mut self, side: usize) {
        let _ = self.session.detach(side);
        self.view.clear_history();
        self.view.invalidate();
    }

    /// **关页 / 换页**：两侧都卸下，视图清场。
    pub fn close(&mut self) {
        let _ = self.session.detach(0);
        let _ = self.session.detach(1);
        self.view.clear_history();
        self.view.invalidate();
    }

    /// 取走事件（`pump`：保存/重载产生；取走即清）。
    pub fn pump(&mut self) -> Vec<(usize, Changed)> {
        self.session.pump()
    }
}

/// 行地址显示：`y-x%-z`；只有一块（`total_blocks <= 1`，y 恒为 1）时隐藏 y → `x%-z`。
pub(crate) fn format_addr_text(block: u64, total_blocks: u64, pct: u32, z: u64) -> String {
    if total_blocks <= 1 {
        format!("{}%-{}", pct.min(100), z)
    } else {
        format!("{}-{}%-{}", block, pct.min(100), z)
    }
}

/// 从 `x%-z` / `y-z` / `y-x%-z` / `z` 取末段行号（当前只有块 1；其它块号暂不认）。
fn parse_addr_line(t: &str) -> Option<u32> {
    let segs: Vec<&str> = t.split('-').map(str::trim).collect();
    let last_no = |x: &str| x.parse::<u32>().ok().filter(|n| *n > 0);
    match segs.as_slice() {
        [a] if !a.ends_with('%') => last_no(a),
        [a, b] if a.ends_with('%') => {
            a[..a.len() - 1].trim().parse::<f64>().ok()?;
            last_no(b)
        }
        [a, b] => {
            let block = a.parse::<u64>().ok()?;
            if block != 1 {
                return None;
            }
            last_no(b)
        }
        [a, b, c] => {
            let block = a.parse::<u64>().ok()?;
            if block != 1 || !b.ends_with('%') {
                return None;
            }
            b[..b.len() - 1].trim().parse::<f64>().ok()?;
            last_no(c)
        }
        _ => None,
    }
}

/// `50%` / `50.5%` → 百分比数值。
fn parse_addr_percent(t: &str) -> Option<f64> {
    t.strip_suffix('%')?.trim().parse::<f64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::Focus;
    use std::path::PathBuf;

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pc_e6a_{}_{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write(dir: &PathBuf, name: &str, text: &str) -> String {
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        p.to_str().unwrap().to_string()
    }

    /// E6a：打开两侧 → 自动建表、refresh 出第一窗；只读提醒在打开时给；`ready` 说两侧齐没齐。
    #[test]
    fn open_both_sides_refreshes_view_and_reports_notes() {
        let d = tmp_dir("open");
        let a = write(&d, "a.txt", "a\nb");
        let b = write(&d, "b.txt", "a\nc");
        let mut page = TextPage::new();
        let n0 = page.open(0, &a).unwrap();
        assert_eq!(n0, OpenNote { readonly: false, ready: false }, "只开一侧：还没有对齐页");
        assert!(page.aligner().is_none());
        let n1 = page.open(1, &b).unwrap();
        assert_eq!(n1, OpenNote { readonly: false, ready: true });
        assert!(page.aligner().is_some());
        assert_eq!(page.view().rows().len(), 2);
        assert_eq!(page.view().total_rows(), 2);
        assert_eq!(page.view().kind(0), Some(pc_core::text::contract::Kind::Same));
        assert_eq!(page.view().kind(1), Some(pc_core::text::contract::Kind::Changed));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// E6a：**编辑中按保存** = `save` 先 `flush`（提交缓冲）再写盘 → 盘上是新字；
    /// 再保存一次 → `Nothing`。
    #[test]
    fn save_flushes_inline_buffer_then_writes_new_text() {
        let d = tmp_dir("save");
        let a = write(&d, "a.txt", "a\nb");
        let b = write(&d, "b.txt", "a\nb");
        let mut page = TextPage::new();
        page.open(0, &a).unwrap();
        page.open(1, &b).unwrap();

        // 打字（只进缓冲，盘/表都没变）
        page.edit(|vm, al| {
            vm.set_focus(Some(Focus { row: 0, side: 0, col: 0 }));
            assert!(vm.begin_edit(al));
            assert!(vm.input_text(al, "X"));
        });
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "a\nb", "没保存：盘上还是旧字");
        assert_eq!(page.view().cell(0, 0).unwrap().text, "a", "临时文本还没进表");

        // 保存：先 flush 再写盘
        let note = page.save(0);
        assert_eq!(note, SaveNote::Saved { bytes: 4 }, "Xa\\nb = 4 字节");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "Xa\nb", "落盘的是新字");
        assert_eq!(page.view().cell(0, 0).unwrap().text, "Xa", "视图已刷新");
        assert_eq!(page.save(0), SaveNote::Nothing, "没编辑了 → 不写盘");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "a\nb", "另一栏没动");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// E6a：只读栏 —— 打开时 `readonly` 提醒；保存返回 `ReadOnly`（壳层提示另存为）；盘不变。
    #[test]
    fn readonly_open_note_and_save_returns_readonly() {
        let d = tmp_dir("ro");
        let a = write(&d, "a.txt", "a\nb");
        let b = write(&d, "b.txt", "a\nb");
        // 置只读
        let mut perms = std::fs::metadata(&a).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&a, perms).unwrap();

        let mut page = TextPage::new();
        let n0 = page.open(0, &a).unwrap();
        assert!(n0.readonly, "打开时提醒只读");
        let n1 = page.open(1, &b).unwrap();
        assert!(!n1.readonly && n1.ready);

        // 只读栏也能编辑（保存才拦）
        page.edit(|vm, al| {
            vm.set_focus(Some(Focus { row: 0, side: 0, col: 1 }));
            assert!(vm.begin_edit(al));
            assert!(vm.input_text(al, "Z"));
        });
        assert_eq!(page.save(0), SaveNote::ReadOnly, "只读 → 提示另存为");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "a\nb", "盘上一个字节都没动");

        // 清理：清只读再删
        let mut perms = std::fs::metadata(&a).unwrap().permissions();
        perms.set_readonly(false);
        std::fs::set_permissions(&a, perms).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    /// E6a：心跳察觉外部改动 → `reload` 重建对齐表、视图看到新行、心跳回空；事件可取。
    #[test]
    fn heartbeat_and_reload_refresh_view() {
        let d = tmp_dir("beat");
        let a = write(&d, "a.txt", "a\nb");
        let b = write(&d, "b.txt", "a\nb");
        let mut page = TextPage::new();
        page.open(0, &a).unwrap();
        page.open(1, &b).unwrap();
        assert!(page.heartbeat().is_empty());

        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&b, "a\nb\nc").unwrap();
        let hb = page.heartbeat();
        assert_eq!(hb.len(), 1, "只改了第 1 栏");
        assert_eq!(hb[0].0, 1);

        assert!(page.reload(1).unwrap(), "重读：变了");
        assert_eq!(page.view().total_rows(), 3, "视图换表后看到新的一行");
        assert!(page.heartbeat().is_empty(), "重读后基线更新");
        assert!(page.pump().iter().any(|(s, _)| *s == 1), "重载产生事件");
        assert!(!page.reload(1).unwrap(), "没再变");
        let (reloads, missing) = page.reload_counts();
        assert_eq!(reloads, [0, 2], "第 1 栏重载两次（第二次虽然没变也算一次留痕）");
        assert_eq!(missing, [0, 0], "外部改动不算快照丢失");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// F2-7b 重载留痕：`reload_as` 带原因与 `ReloadNote`（侧/新旧 rev/行数字节/耗时）；
    /// `UserReload` 即使磁盘没变也换表（丢弃未保存编辑）；按侧累计进 dump 计数。
    #[test]
    fn reload_as_records_note_and_counts() {
        use pc_core::text::contract::ReloadReason;
        let d = tmp_dir("reload_note");
        let a = write(&d, "a.txt", "a\nb");
        let b = write(&d, "b.txt", "a\nb");
        let mut page = TextPage::new();
        page.open(0, &a).unwrap();
        page.open(1, &b).unwrap();

        // 左栏打一个字（只进缓冲）再 flush 进表 → 脏；磁盘没变。
        page.edit(|vm, al| {
            vm.set_focus(Some(Focus { row: 0, side: 0, col: 0 }));
            assert!(vm.begin_edit(al));
            assert!(vm.input_text(al, "X"));
            assert!(vm.flush(al));
        });
        assert!(page.is_dirty(0), "左栏有未保存编辑");
        let (changed, note) = page.reload_as(0, ReloadReason::UserReload).unwrap();
        assert!(!changed, "磁盘没变");
        assert_eq!(note.side, 0);
        assert_eq!(note.reason, ReloadReason::UserReload);
        assert_eq!((note.rev_before, note.rev_after), (1, 2));
        assert_eq!((note.lines, note.bytes), (2, 3));
        assert_eq!(note.reason.label_key(), pc_core::lang::keys::RELOAD_REASON_USER_RELOAD);
        assert!(!page.is_dirty(0), "UserReload 换表：未保存编辑被丢弃");
        assert_eq!(page.view().cell(0, 0).unwrap().text, "a", "回到磁盘版");

        // SnapshotMissing：计入 reload_missing（专盯销毁时机）。
        let (_, snap) = page.reload_as(1, ReloadReason::SnapshotMissing).unwrap();
        assert_eq!(snap.reason, ReloadReason::SnapshotMissing);
        assert_eq!(snap.side, 1);
        let (reloads, missing) = page.reload_counts();
        assert_eq!(reloads, [1, 1]);
        assert_eq!(missing, [0, 1]);

        // 外部改动：changed=true，reason 透传。
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&b, "a\nb\nc").unwrap();
        let (changed, note) = page.reload_as(1, ReloadReason::ExternalChange).unwrap();
        assert!(changed, "外部改过");
        assert_eq!(note.reason, ReloadReason::ExternalChange);
        assert_eq!(note.lines, 3);
        assert_eq!(note.rev_before, 2);
        assert_eq!(note.rev_after, 3);
        assert_eq!(page.reload_counts().0, [1, 2]);
        assert_eq!(page.reload_counts().1, [0, 1]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// E6a：`detach` / `close`（换页）：卸侧后对齐门面没了、视图历史/查找清空；
    /// 重新打开该侧又能建表刷新。
    #[test]
    fn detach_and_close_clear_page() {
        let d = tmp_dir("detach");
        let a = write(&d, "a.txt", "a\nb");
        let b = write(&d, "b.txt", "a\nb");
        let mut page = TextPage::new();
        page.open(0, &a).unwrap();
        page.open(1, &b).unwrap();

        page.edit(|vm, al| {
            vm.set_focus(Some(Focus { row: 0, side: 0, col: 0 }));
            assert!(vm.begin_edit(al));
            assert!(vm.input_text(al, "Q"));
            assert!(vm.flush(al));
        });
        assert!(page.view().can_undo());
        page.view_with(|vm, al| {
            assert!(vm.find(al, 0, "a"));
        });
        assert!(page.view().find_state().is_some());

        page.detach(0);
        assert!(page.aligner().is_none(), "缺一侧 → 对齐门面一起丢");
        assert!(!page.view().can_undo(), "历史清空");
        assert!(page.view().find_state().is_none(), "查找清空");
        assert!(!page.view().is_fetched(), "视图作废");

        // 重新打开这一侧 → 又建表
        let again = page.open(0, &a).unwrap();
        assert!(again.ready);
        assert_eq!(page.view().rows().len(), 2);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "a\nb", "未保存的编辑没落盘");

        page.close();
        assert!(page.aligner().is_none());
        assert!(!page.view().is_fetched());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// E6a：页级初始化从配置取配色角色给视图（`with_settings` / `apply_settings`）。
    #[test]
    fn settings_roles_flow_to_view() {
        let s = Settings::default();
        let mut page = TextPage::with_settings(&s);
        assert_eq!(page.view().nav_roles(), pc_core::theme::NavRoles::builtin());
        page.apply_settings(&s);
        assert_eq!(page.view().nav_roles(), pc_core::theme::NavRoles::builtin());
    }

    /// 纯置缺（没改过任何字）也报脏，并能保存把那一行删掉：
    /// 防止「无例外槽 → 不脏 → 保存跳过 → 漏删」。
    #[test]
    fn pure_null_row_is_dirty_and_saves_deletion() {
        let d = tmp_dir("nullsave");
        let a = write(&d, "a.txt", "a\nb\nc");
        let b = write(&d, "b.txt", "a\nb\nc");
        let mut page = TextPage::new();
        page.open(0, &a).unwrap();
        page.open(1, &b).unwrap();
        assert!(!page.is_dirty(0) && !page.is_dirty(1));

        page.edit(|vm, al| {
            assert!(vm.null_row_at(al, 1, 0), "第 1 行第 0 栏置缺");
        });
        assert!(page.is_dirty(0), "纯置缺也必须报脏");
        assert!(!page.is_dirty(1), "另一栏没动");

        assert_eq!(page.save(0), SaveNote::Saved { bytes: 3 }, "a\\nc = 3 字节");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "a\nc", "落盘删掉了缺行");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "a\nb\nc", "另一栏盘上不变");
        assert!(!page.is_dirty(0), "保存后回净");
        assert_eq!(page.save(0), SaveNote::Nothing, "再保存不写盘");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 壳层窄问句：脏判定跟对齐侧例外行走（编辑后真脏、保存后回净）；只读/事实/显示顺序可读。
    #[test]
    fn page_reports_dirty_readonly_facts_and_shown() {
        let d = tmp_dir("窄问句");
        let a = write(&d, "a.txt", "a\nb");
        let b = write(&d, "b.txt", "a\nb");
        let mut page = TextPage::new();
        page.open(0, &a).unwrap();
        page.open(1, &b).unwrap();
        assert!(!page.is_dirty(0) && !page.is_dirty(1));
        assert!(!page.is_readonly(0));
        let f = page.file_facts(0).expect("打开后有事实");
        assert_eq!(f.lines, 2);
        assert_eq!(f.bytes, 3);
        assert_eq!(page.shown(), [0, 1]);

        page.edit(|vm, al| {
            vm.set_focus(Some(Focus { row: 0, side: 0, col: 0 }));
            assert!(vm.type_text(al, "X"));
        });
        assert!(page.is_dirty(0), "未落笔也算脏（缓冲未提交？——对齐侧要看例外行）");
        assert_eq!(page.save(0), SaveNote::Saved { bytes: 4 });
        assert!(!page.is_dirty(0), "保存后基线前移 → 回净");
        assert!(!page.is_dirty(1), "另一侧没动");
        // 显示交换只动 shown
        page.edit(|vm, al| vm.swap_sides(al));
        assert_eq!(page.shown(), [1, 0]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 壳层命令转交口：查找/导航/交换/撤销重做都经 `TextPage` 单口走通（不碰 view 内部）。
    #[test]
    fn page_command_delegates_find_nav_swap_undo() {
        let d = tmp_dir("命令");
        let a = write(&d, "a.txt", "needle\na\nb\nc");
        let b = write(&d, "b.txt", "needle\nA\nb\nc");
        let mut page = TextPage::new();
        page.open(0, &a).unwrap();
        page.open(1, &b).unwrap();
        assert_eq!(page.view().shown(), [0, 1]);
        page.swap_sides();
        assert_eq!(page.shown(), [1, 0]);
        page.swap_sides();
        assert_eq!(page.shown(), [0, 1]);

        assert!(page.find(0, "needle"));
        assert_eq!(page.view().find_state().unwrap().count(), 1);
        assert!(page.find_next());
        page.find_close();
        assert!(page.view().find_state().is_none());

        assert!(page.f7(true).is_some(), "有差异段可跳");
        assert!(page.click_nav(0.5).is_some(), "导航点击按对齐行下标定位");

        // 编辑后撤销/重做经 page 单口
        page.edit(|vm, al| {
            vm.set_focus(Some(Focus { row: 0, side: 0, col: 0 }));
            assert!(vm.type_text(al, "X"));
            assert!(vm.flush(al));
        });
        assert!(page.is_dirty(0));
        assert!(page.can_undo());
        assert!(page.undo());
        assert_eq!(page.view().cell(0, 0).unwrap().text, "needle");
        assert!(page.can_redo());
        assert!(page.redo());
        assert_eq!(page.view().cell(0, 0).unwrap().text, "Xneedle");
        page.set_viewport_rows(10);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 行间/复制命令的单口：复制焦点行到对侧、设为空行、插行（缺行删）、置缺。
    #[test]
    fn page_row_commands_copy_clear_insert_null() {
        let d = tmp_dir("行命令");
        let a = write(&d, "a.txt", "one\ntwo\nthree");
        let b = write(&d, "b.txt", "one\nTWO\nthree");
        let mut page = TextPage::new();
        page.open(0, &a).unwrap();
        page.open(1, &b).unwrap();
        // 焦点行 1（第 0 栏 "two"）复制到第 1 栏 → 两边都 "two"，不再有差异
        page.edit(|vm, _al| vm.set_focus(Some(Focus { row: 1, side: 0, col: 0 })));
        assert!(page.copy_focus_line_to(1));
        assert_eq!(page.view().cell(1, 1).unwrap().text, "two");
        assert!(!page.copy_focus_line_to(1), "已相同 → 不动");
        // 设为空行：行还在、有地址、文本 ""
        assert!(page.clear_content_rows(1..2, 0));
        assert_eq!(page.view().cell(1, 0).unwrap().text, "");
        assert_eq!(page.view().total_rows(), 3, "空行不删行");
        assert!(page.view().cell(1, 0).unwrap().addr.is_some());
        // 置缺 → 两栏都缺 → 可删行
        assert!(page.null_row_at(1, 0));
        assert!(page.view().cell(1, 0).is_none());
        assert!(page.null_row_at(1, 1));
        assert!(page.view().cell(1, 1).is_none());
        assert!(page.delete_row_at(1));
        assert_eq!(page.view().total_rows(), 2);
        // 插行（空占位行）
        let nr = page.insert_row_at(0, true).expect("插一行");
        assert_eq!(nr, 1);
        assert_eq!(page.view().total_rows(), 3);
        assert!(page.view().cell(1, 0).is_none() && page.view().cell(1, 1).is_none());
        // 整行写
        assert!(page.set_row_text(1, 0, "new"));
        assert_eq!(page.view().cell(1, 0).unwrap().text, "new");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 状态栏计数按栏名出（交换左右数字不互换；diff=有差异行数）。
    #[test]
    fn counts_are_by_name_not_by_shown() {
        let d = tmp_dir("计数");
        let a = write(&d, "a.txt", "a\nb\nc\nd");
        let b = write(&d, "b.txt", "a\nb\nc");
        let mut page = TextPage::new();
        page.open(0, &a).unwrap();
        page.open(1, &b).unwrap();
        let c = page.counts().expect("打开后有状态");
        assert_eq!(c.total, 4);
        assert_eq!((c.only0, c.only1), (1, 0));
        assert_eq!(c.diff, c.only0 + c.only1 + (c.total - c.same - c.only0 - c.only1));
        page.swap_sides();
        let c2 = page.counts().unwrap();
        assert_eq!(c2, c, "按栏名：交换显示只换 shown，计数原样");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 跨栏复制（方向版）与设选区：复制后对侧同文本、再复制不动表；设选区给诊断/拖选用。
    #[test]
    fn copy_line_direction_and_select_range() {
        let d = tmp_dir("方向复制");
        let a = write(&d, "a.txt", "one\ntwo\nthree");
        let b = write(&d, "b.txt", "one\nTWO\nthree");
        let mut page = TextPage::new();
        page.open(0, &a).unwrap();
        page.open(1, &b).unwrap();
        page.edit(|vm, _al| vm.set_focus(Some(Focus { row: 1, side: 1, col: 0 })));
        assert!(page.copy_line_to(true), "左栏 two → 右栏");
        assert_eq!(page.view().cell(1, 1).unwrap().text, "two");
        assert!(!page.copy_line_to(true), "已相同 → 不动");
        assert!(!page.copy_line_to(false), "反向也已相同 → 不动");
        // 把右栏改成 Xtwo 再反向复制回左栏
        page.edit(|vm, al| {
            vm.set_focus(Some(Focus { row: 1, side: 1, col: 0 }));
            vm.type_text(al, "X");
            vm.flush(al);
        });
        assert_eq!(page.view().cell(1, 1).unwrap().text, "Xtwo");
        assert!(page.copy_line_to(false), "右栏 Xtwo → 左栏");
        assert_eq!(page.view().cell(1, 0).unwrap().text, "Xtwo");

        // 设选区：按栏/行/字节列钳位，光标落 head
        assert!(page.select_range(0, (0, 1), (1, 2)));
        let sel = page.view().selection().unwrap();
        assert_eq!((sel.side, sel.anchor, sel.head), (0, (0, 1), (1, 2)));
        assert_eq!(page.view().selected_or_line_text(), "ne\nXt");
        assert_eq!(page.view().focus().unwrap(), Focus { row: 1, side: 0, col: 2 });
        // 钳位：越界行列收进有效范围
        assert!(page.select_range(1, (99, 99), (99, 99)));
        let sel = page.view().selection().unwrap();
        assert_eq!(sel.anchor, (2, 5));
        assert_eq!(sel.head, (2, 5));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 2026-12-16：指定行跨栏复制——目标侧原来缺行时先转正再粘贴；源缺行不动表。
    #[test]
    fn copy_row_to_turns_missing_destination_present() {
        let d = tmp_dir("复制缺行");
        let a = write(&d, "a.txt", "one\ntwo\nthree");
        let b = write(&d, "b.txt", "one\nthree");
        let mut page = TextPage::new();
        page.open(0, &a).unwrap();
        page.open(1, &b).unwrap();
        let total = page.view().total_rows();
        let row = (0..total)
            .find(|&r| page.view().cell(r, 0).is_some() && page.view().cell(r, 1).is_none())
            .expect("三行 vs 两行应当有一行右栏缺行");
        assert_eq!(page.view().cell(row, 0).unwrap().text, "two");
        assert!(page.copy_row_to(row, true), "左 → 右：目标缺行也照写");
        let dst = page.view().cell(row, 1).expect("缺行应转为非缺行");
        assert_eq!(dst.text, "two");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 新页接入会话规则：忽略空白打开后同一句只算次要差异（`minor=1`、不成导航段）；
    /// 关掉恢复普通差异；保存/规则重建后规则仍保留（不退默认）。
    #[test]
    fn text_rules_ignore_whitespace_rebuilds_aligner() {
        let d = tmp_dir("规则");
        let a = write(&d, "a.txt", "a\nb  b");
        let b = write(&d, "b.txt", "a\nb b");
        let mut page = TextPage::new();
        page.open(0, &a).unwrap();
        page.open(1, &b).unwrap();
        assert_eq!(page.view().status().unwrap().minor, 0);
        assert_eq!(page.view().status().unwrap().changed, 1, "默认：普通差异");
        assert_eq!(page.view().nav().unwrap().bands.len(), 1);

        let rules = pc_core::TextRules {
            ignore_whitespace: true,
            ..Default::default()
        };
        assert!(page.set_text_rules(&rules));
        assert_eq!(page.view().status().unwrap().minor, 1, "忽略空白 → 次要差异");
        assert_eq!(page.view().nav().unwrap().bands.len(), 0, "次要差异不成段");
        assert!(!page.set_text_rules(&rules), "规则没变不重建");

        // 保存后规则仍保留（页面保存后清理/重建对齐时不能退回默认）
        page.edit(|vm, al| {
            vm.set_focus(Some(Focus { row: 0, side: 0, col: 0 }));
            assert!(vm.type_text(al, "X"));
            assert!(vm.flush(al));
        });
        assert!(matches!(page.save(0), SaveNote::Saved { .. }));
        assert_eq!(page.view().status().unwrap().minor, 1, "保存重建后规则仍在");
        assert_eq!(page.view().status().unwrap().changed, 2, "改第 0 行 + 次要差异行");
        // 关掉恢复
        let off = pc_core::TextRules::default();
        assert!(page.set_text_rules(&off));
        assert_eq!(page.view().status().unwrap().minor, 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 显示层两项（TAB 宽度随会话规则 / 差异段间距固定 0）写入视图，且不改对齐（返回 false）。
    #[test]
    fn display_rules_follow_session_text_rules() {
        let mut page = TextPage::new();
        assert_eq!(page.view().tab_width(), 4);
        assert_eq!(page.view().diff_gap(), 0, "差异段间距本版固定 0");
        let rules = pc_core::TextRules {
            tab_width: 8,
            diff_gap: 0,
            ..Default::default()
        };
        // 首开套规则本身会落一次对齐选项；对齐没再变时重复套用返回 false。
        let _ = page.set_text_rules(&rules);
        assert_eq!(page.view().tab_width(), 8);
        assert_eq!(page.view().diff_gap(), 0);
        assert!(!page.set_text_rules(&rules), "规则没变不重建对齐");
        // 越界值经 clamp 落进视图：TAB 夹到上限；diff_gap 不管传什么都回 0
        let dirty = pc_core::TextRules {
            tab_width: 99,
            diff_gap: 99,
            ..Default::default()
        };
        let _ = page.set_text_rules(&dirty);
        assert_eq!(page.view().tab_width(), 16);
        assert_eq!(page.view().diff_gap(), 0);
    }

    /// 工具栏过滤器状态与地址框跳转：过滤器真的过滤显示行（差异档只剩改过行）；行号按那一侧的显示行号反查对齐行。
    #[test]
    fn filter_state_and_addr_jump() {
        let d = tmp_dir("地址");
        let a = write(&d, "a.txt", "one\ntwo\nthree");
        let b = write(&d, "b.txt", "one\nTWO\nthree");
        let mut page = TextPage::new();
        page.open(0, &a).unwrap();
        page.open(1, &b).unwrap();
        assert_eq!(page.filter(), crate::view::TextFilter::All);
        assert!(page.set_filter(crate::view::TextFilter::Diff));
        assert_eq!(page.filter(), crate::view::TextFilter::Diff);
        assert!(!page.set_filter(crate::view::TextFilter::Diff), "没变不动");
        // 差异档只留改过的第 2 行（对齐行 1）；下面验地址跳转，先切回全部。
        assert_eq!(page.view().display_total(), 1, "差异档只剩 1 行");
        assert!(page.set_filter(crate::view::TextFilter::All));

        let r = page.goto_line_no(0, 2).expect("第 2 行存在");
        assert_eq!(r, 1, "行号 2 → 对齐行 1");
        assert_eq!(page.view().focus().unwrap().row, 1);
        assert!(!page.jump_addr("999", 0), "不存在的行号不猜");
        assert!(page.jump_addr("3", 0));
        assert_eq!(page.view().focus().unwrap().row, 2);
        assert!(page.jump_addr("0%-1", 0), "带回写百分比的地址取最后一段行号");
        assert_eq!(page.view().focus().unwrap().row, 0);
        let r0 = page.goto_line_no(0, 1).unwrap();
        assert_eq!(page.addr_text(r0, 0), "0%-1", "首行 0%");
        let r2 = page.goto_line_no(0, 3).unwrap();
        assert_eq!(page.addr_text(r2, 0), "100%-3", "末行 100%");
        assert!(page.jump_addr("30%", 0), "百分比按比例落行");
        assert_eq!(page.view().focus().unwrap().row, 1, "30% → 行 2 → 对齐行 1");
        assert!(page.jump_addr("1-50%-2", 0), "y-x%-z 取末段行号");
        assert_eq!(page.view().focus().unwrap().row, 1);
        assert!(page.jump_addr("1-2", 0), "y-z 无百分比也唯一");
        assert_eq!(page.view().focus().unwrap().row, 1);
        assert!(!page.jump_addr("2-0%-1", 0), "当前只有块 1，别的块号不认");
        assert!(!page.jump_addr("abc", 0));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 地址 x% 按**选中侧**的行数算；同一对齐行换一侧，百分比跟着该侧文件走。
    #[test]
    fn addr_text_percent_follows_selected_side() {
        let d = tmp_dir("地址侧");
        let a = write(&d, "a.txt", "one\ntwo\nthree");
        let b = write(&d, "b.txt", "one\ntwo\nthree\nfour\nfive");
        let mut page = TextPage::new();
        page.open(0, &a).unwrap();
        page.open(1, &b).unwrap();
        let r = page.goto_line_no(0, 2).unwrap();
        assert_eq!(r, 1);
        assert_eq!(page.addr_text(r, 0), "50%-2", "左：3 行文件第 2 行");
        assert_eq!(page.addr_text(r, 1), "25%-2", "右：5 行文件第 2 行");

        assert!(page.jump_addr("50%", 1));
        let f = page.view().focus().unwrap();
        assert_eq!(f.side, 1);
        assert_eq!(page.view().cell(f.row, 1).and_then(|c| c.no), Some(3), "右 50% → 第 3 行");
        assert_eq!(page.addr_text(f.row, 1), "50%-3");
        assert_eq!(page.addr_text(f.row, 0), "100%-3", "同一对齐行、左文件到末行");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 异步两段式（文件操作全异步化）：保存作业写盘+重建对齐、IO 在途编辑让位、
    /// 重读批次与心跳作业和同步接口同口径。
    #[test]
    fn async_save_reload_jobs_match_sync_semantics() {
        let d = tmp_dir("async_jobs");
        let a = write(&d, "a.txt", "a\nb");
        let b = write(&d, "b.txt", "a\nb");
        let mut page = TextPage::new();
        page.open(0, &a).unwrap();
        page.open(1, &b).unwrap();

        // 没编辑：begin_save 返回 Ok(None)（不写盘，与同步 SaveNote::Nothing 同口径）
        assert!(matches!(page.begin_save(0), Ok(None)));

        // 打字后走异步：begin_save → 后台 job.run() → finish_save
        page.edit(|vm, al| {
            vm.set_focus(Some(Focus { row: 0, side: 0, col: 0 }));
            assert!(vm.begin_edit(al));
            assert!(vm.input_text(al, "X"));
        });
        let job = page.begin_save(0).unwrap().expect("有编辑 → 有保存作业");
        assert!(page.is_io_busy());
        assert!(page.edit(|vm, al| vm.begin_edit(al)).is_none(), "IO 在途编辑让位");
        let done = job.run().expect("后台写盘成功");
        let note = page.finish_save(0, Ok(done));
        assert_eq!(note, SaveNote::Saved { bytes: 4 });
        assert!(!page.is_io_busy(), "完成後解锁编辑");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "Xa\nb");
        assert_eq!(page.view().cell(0, 0).unwrap().text, "Xa");

        // 重读批次：后台 reload_as（内存行表与盘一致 → changed=false，UserReload 仍换表）
        let job = page.begin_reload_batch(&[0, 1], ReloadReason::UserReload);
        page.set_io_busy(true);
        let outs = page.finish_reload_batch(job.run());
        assert_eq!(outs.len(), 2);
        assert!(outs.iter().all(|(_, r)| r.is_ok()), "两侧重读都成功");
        assert_eq!(page.reload_counts().0, [1, 1]);

        // 心跳作业：刚保存完事实同步，不应报外部改动
        assert!(page.heartbeat_job().run().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }


    /// 保存冻结：冻结期间编辑被挡、滚动/选区可用；进度从 0 到 1；解冻恢复读写。
    #[test]
    fn save_freeze_blocks_edit_and_reports_progress() {
        let d = tmp_dir("freeze");
        let a = write(&d, "a.txt", "a\nb\nc");
        let b = write(&d, "b.txt", "a\nb\nc");
        let mut page = TextPage::new();
        page.open(0, &a).unwrap();
        page.open(1, &b).unwrap();
        let prog = WorkProgress::new("a.txt", 200);
        page.begin_save_freeze(0, prog.clone());
        assert!(page.has_save_freeze());
        assert_eq!(page.freeze_fraction(0), Some(0.0));
        assert_eq!(page.freeze_fraction(1), None, "未保存侧不冻结");
        // 冻结期间编辑被挡（edit 拿不到后端）
        assert!(page.edit(|vm, al| vm.set_row_text(al, 1, 0, "y")).is_none());
        // 冻结期间只禁「改内容」；滚动/选区这类非改内容动作走 interact 照常可用。
        assert!(page.interact(|vm, a| vm.scroll_by(a, 1)).is_some());
        assert!(page.interact(|vm, _a| vm.set_selection(None)).is_some());
        let sink = prog.sink();
        sink(100, 200);
        let f = page.freeze_fraction(0).unwrap();
        assert!((f - 0.5).abs() < 1e-6, "写盘一半 → 50%，实际 {f}");
        sink(200, 200);
        let f = page.freeze_fraction(0).unwrap();
        assert!((f - 1.0).abs() < 1e-6, "写完 → 100%，实际 {f}");
        page.end_save_freeze(0);
        assert!(!page.has_save_freeze());
        assert!(page.freeze_fraction(0).is_none());
        assert!(page.edit(|vm, al| vm.set_row_text(al, 1, 0, "y")).is_some());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 菜单「保存编辑过的文件」两栏都脏 → 同一拍里两侧各起一份保存作业：
    /// 按侧记保存忙碌（不再一个页面级 io_busy 把第二侧挡成 Err），两份都落盘。
    #[test]
    fn both_sides_can_save_in_the_same_round() {
        let d = tmp_dir("both_save");
        let a = write(&d, "a.txt", "a\nb\nc\n");
        let b = write(&d, "b.txt", "a\nb\nc\n");
        let mut page = TextPage::new();
        page.open(0, &a).unwrap();
        page.open(1, &b).unwrap();
        assert!(page
            .edit(|vm, al| vm.set_row_text(al, 0, 0, "A"))
            .is_some());
        assert!(page
            .edit(|vm, al| vm.set_row_text(al, 1, 1, "B"))
            .is_some());
        assert!(page.is_dirty(0) && page.is_dirty(1));
        let j0 = page.begin_save(0).unwrap().expect("侧 0 有保存作业");
        let j1 = page.begin_save(1).unwrap().expect("侧 1 有保存作业");
        assert!(page.is_io_busy(), "任一侧在途都算 IO 忙");
        assert!(page.begin_save(0).is_err(), "同侧已在写不得重复起");
        let done0 = j0.run().expect("侧 0 写盘成功");
        let done1 = j1.run().expect("侧 1 写盘成功");
        assert!(matches!(page.finish_save(0, Ok(done0)), SaveNote::Saved { .. }));
        assert!(matches!(page.finish_save(1, Ok(done1)), SaveNote::Saved { .. }));
        assert!(!page.is_io_busy());
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "A\nb\nc\n");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "a\nB\nc\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 保存成功后的备份两档策略（默认不留；保留档只留会话打开时最早一份）。
    #[test]
    fn save_backup_policy_discard_and_keep() {
        for keep in [false, true] {
            let d = tmp_dir(if keep { "bak_keep" } else { "bak_discard" });
            let a = write(&d, "a.txt", "v0\n");
            let b = write(&d, "b.txt", "v0\n");
            let mut page = TextPage::new();
            page.open(0, &a).unwrap();
            page.open(1, &b).unwrap();
            page.edit(|vm, al| vm.set_row_text(al, 0, 0, "v1"))
                .unwrap();
            let job = page
                .begin_save_with(0, None, keep)
                .unwrap()
                .expect("有作业");
            let done = job.run().unwrap();
            assert!(matches!(page.finish_save(0, Ok(done)), SaveNote::Saved { .. }));
            let baks: Vec<_> = std::fs::read_dir(&d)
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("a.txt.pcbak_"))
                .collect();
            if keep {
                assert_eq!(baks.len(), 1, "保留档只留一份：{baks:?}");
                assert_eq!(std::fs::read_to_string(baks[0].path()).unwrap(), "v0\n");
            } else {
                assert!(baks.is_empty(), "默认档保存成功后不留备份：{baks:?}");
            }
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}
