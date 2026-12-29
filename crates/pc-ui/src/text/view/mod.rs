//! **视图门面 `ViewManager`**（E0 骨架 + E1 数据层 + E2 导航/状态栏/单行框，2026-12-15）。
//!
//! 七个私有模块的分工（见 `视图模块.md` §九）：
//! - `mod.rs`（本文件）：**总控**——对外三口 `visible / focus / flush`；光标权威与恢复定位器；
//!   左右显示顺序 `shown`；**组 / 撤销重做栈 / `Prim` 执行 / `mark_version`**（E4 在此）；
//! - `window.rs`：主窗口（一窗成品 ≤300 行 + 显示判定 + 左右翻译）；
//! - `edit.rs`：编辑器（只做文本编辑 + 显示用光标；**不知道对齐**）；
//! - `refresh.rs`：刷新操作序列（重取一窗 → 光标恢复 → 同步导航 → 告诉编辑器）+ **状态栏拼装**；
//! - `nav.rs`：导航数据（`bands` 每 rev 至多取一次）+ 点击定位 + F7 跳段；
//! - `inspect.rs`：单行框（焦点行两栏的文本/行内区间/次要标记）；
//! - `find.rs`：查找（当前块命中表；整块视角定位）。
//! - `page.rs`：**D1b 接线**（E6a）——`PageSession + ViewManager` 装配成 `TextPage`
//!   （打开/保存/flush/心跳/重载/卸下/关页；无 gpui）。
//!
//! **内部货币是对齐行下标**；文件地址只在与对齐侧沟通时由总控按行下标从 `ViewSlice` 换出。
//! 不 import `WholeAlign` / `Lines` / `AlignGrid`，不持全文。

/// 文本页左侧导航条宽度占字号的比例（`size * 6.4 * 0.6`）：
/// 正文中缝因此比整窗中心右移半条导航条；地址栏的 ⇄ 槽按同一系数对齐中缝。
pub const NAV_COL_FACTOR: f32 = 6.4 * 0.6;

mod edit;
mod find;
mod inspect;
mod nav;
mod page;
mod refresh;
mod shortcuts;
mod window;
/// E1b + E6b：GPUI 薄渲染适配（读 `ViewManager` 快照画；事件转交 `TextPage`）。
mod gpui;
mod history;
mod caret;
mod ctx;
use history::cell_at;

// 这些类型给渲染适配层（E1b/E6）与判据用；当前同一 crate 内还没有别的消费者，先放行。
#[allow(unused_imports)]
pub use edit::{InlineBuffer, InlineEdit};
#[allow(unused_imports)]
pub use find::{FindState, Hit};
#[allow(unused_imports)]
pub use page::{OpenNote, SaveNote, TextMenuFlags, TextPage, TextPosInfo, TextStatusParts};
#[allow(unused_imports)]
pub use gpui::TextView;
#[allow(unused_imports)]
pub use inspect::{InspectRow, InspectSide};
#[allow(unused_imports)]
pub use nav::{band_role, step_band, NavData};
#[allow(unused_imports)]
pub use refresh::{FileStatus, StatusBar};
#[allow(unused_imports)]
pub use window::{cell_state, gap_before_row, has_inline_spans, row_at_fraction, row_is_minor, screen_slot, shown_left, CellState};

use pc_core::text::align::Aligner;
use pc_core::text::contract::{Addr, CellOut, InsertWhere, Kind, ViewPair};
use pc_core::theme::NavRoles;
use pc_platform::file_manager::FileManager;

use edit::Editor;
use find::Find;
use nav::Nav;
use window::ViewWindow;

/// 渲染层要的行内缓冲快照（显示不 import 编辑器内部类型，经 `ViewManager::inline_view` 取）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineView {
    pub row: usize,
    pub side: usize,
    pub text: String,
    pub col: usize,
    /// 输入法组字区（缓冲内字节区间）。
    pub marked: Option<(usize, usize)>,
}

/// 光标 / 焦点：对齐行下标 + 栏名 + 行内字节列。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Focus {
    pub row: usize,
    pub side: usize,
    pub col: usize,
}

/// 单栏选区：锚点与头都在 `(行下标, 行内字节列)` 上。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub side: usize,
    pub anchor: (usize, usize),
    pub head: (usize, usize),
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

/// 光标身份锚（总控在刷新前记下；用来在重配/刷新后找回光标所在行）。
#[derive(Debug, Clone)]
pub(super) struct CaretAnchor {
    pub focus: Focus,
    /// 这一格原文件地址（有文件行的格才有；插入/补字行为 `None`）。
    pub addr: Option<Addr>,
    /// 这一格编辑后的文本（无地址格拿它做匹配；也是列钳位的依据）。
    pub text: Option<String>,
    /// 目标是一行"两栏都缺"的**空占位行**（插行之后）：刷新后按"就近的空行"找回，不比文本。
    pub blank: bool,
}

/// **对齐侧写原子**（总控执行 / 撤销回放都只经它；A4–A9 的薄记录）。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Prim {
    SetRow { row: usize, side: usize, text: String },
    NullRow { row: usize, side: usize },
    InsertRow { anchor: usize, at: InsertWhere },
    DeleteRow { row: usize },
    RestoreRow { row: usize, side: usize, addr: Option<Addr>, text: Option<String> },
}

/// 一个**撤销格**（一组不可分割操作）：组前/组后各拍一份对齐表快照。
///
/// 为什么存快照而不是逐条 `Prim`：`mark_version` 的 C2b 段重配会改行序/行数，
/// 旧行下标在重配后失效；恢复快照才精确（见 `AlignerSnapshot` 注释）。
#[derive(Debug, Clone, Default)]
struct Tx {
    before: Option<pc_core::text::align::AlignerSnapshot>,
    after: Option<pc_core::text::align::AlignerSnapshot>,
    /// 本组是否真的改过表（没改过不压栈）。
    touched: bool,
    /// 本组的编辑日志事实（撤销/重做时沿用同一个操作对象，只换动作词）。
    note: Option<TextEditNote>,
}

/// 关组之后光标怎么落（动作里记下，关组统一用）。
#[derive(Debug, Clone)]
enum AfterCaret {
    /// 按身份锚在新窗里找回那一格。
    Anchor(CaretAnchor),
    /// 按锚找回那一行，但焦点栏改成 `side`、列 0（设缺行后留在原行）。
    RowOf { anchor: CaretAnchor, side: usize },
    /// 固定落点（删行后：同下标行首 / 末行尾）。
    Fixed(Focus),
}

/// 文本页工具栏的视图过滤器（四个单选；真的过滤显示行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextFilter {
    #[default]
    All,
    Diff,
    Same,
    /// 差异行 + 上下各 5 个对齐行（`FILTER_CONTEXT`；邻域重叠合并）。
    Context,
}

impl TextFilter {
    pub const fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Diff => "diff",
            Self::Same => "same",
            Self::Context => "context",
        }
    }
}

/// 文本页一次已提交编辑组（一个撤销步）的动作类别：视图只产事实，句子由壳层按语言包拼。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextEditKind {
    /// 行内文本编辑：输入/删字/缩进/反缩进等。
    Text,
    /// 回车换行（拆成两行）。
    SplitRow,
    /// 插入行（`Ctrl+Enter` 的空占位行）。
    InsertRow,
    /// 删除这一行（双缺对齐行被删掉）。
    DeleteRow,
    /// 删除选中内容（文本段或整行覆盖的选区）。
    DeleteSelection,
    /// 无选区清空当前行（行留成空行）。
    ClearRow,
    /// 选中行设为空行（`ClearContent`）。
    ClearRows,
    /// 设为缺行（`ClearSide` / 整行覆盖选区删除）。
    ClearSide,
    /// 粘贴（单行替换或含换行多行粘贴）。
    Paste,
    /// 剪切。
    Cut,
    /// 跨侧复制到右侧。
    CopyToRight,
    /// 跨侧复制到左侧。
    CopyToLeft,
    /// 撤销上一步。
    Undo,
    /// 重做上一步。
    Redo,
}

/// 一条待写进会话日志的编辑事实：类别 + 主要作用栏名（0/1）+ 操作对象行地址。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEditNote {
    pub kind: TextEditKind,
    pub side: usize,
    /// 操作对象的行地址文字（与地址框同格式 `x%-z`；多行 `x%-a~x%-b`；无行号空串）。
    pub line: String,
}

/// 视图门面（一页一个实例）。
#[derive(Debug, Default)]
pub struct ViewManager {
    window: ViewWindow,
    edit: Editor,
    nav: Nav,
    /// 光标**权威**在总控；编辑器里那份只是显示用（经 `edit.set_cursor` 同步）。
    focus: Option<Focus>,
    selection: Option<Selection>,
    /// 左右显示顺序：`shown[0]` 是屏幕左半显示的**栏名**（默认 `[0, 1]`）。
    /// 交换左右只动这里，数据/对齐/一窗都不动；状态栏与单行框按它换算。
    shown: [usize; 2],
    /// 窗口/导航条尺寸（只定"何时重取导航"：尺寸变过一次算一个取用时机）。
    size: usize,
    /// 状态栏上一版（刷新时现算；`None` = 还没刷新过）。
    status: Option<StatusBar>,
    /// 配色角色：**控制器门面给的**（页级初始化时从软件配置取出）。
    /// 视图只存这一份、只做"类别→角色"的选择，不读配置/主题表、不发明颜色。
    roles: NavRoles,
    /// 两侧文件事实（按**栏名** 0/1；最近一次 `refresh` 读到的）。
    /// 存下来是为了自己触发版本刷新（`reflow`，编辑提交后）时状态栏仍有一致的文件事实。
    file_status: [FileStatus; 2],
    /// 查找态（命中表 / 当前第几个 / 对应 rev）。
    find: Find,
    /// 当前差异段（`F7` 停在/导航点中的那一段，导航条给它加框）；与 `nav.data().bands` 同版。
    current_band: Option<usize>,
    /// 工具栏视图过滤器选中项（真的投影显示行；也影响按钮亮/灭与 dump）。
    filter: TextFilter,
    /// TAB 显示宽度（1..=16）：显示层口径，随会话 `TextRules` 由 `TextPage::set_text_rules` 写入。
    tab_width: u32,
    /// 差异段之间的间距行数（0..=10）：段首上方留白，显示层口径（不占行号）。
    diff_gap: u32,
    /// 当前**未关的组**（一组 = 一格撤销 = 一次 `mark_version`）。
    tx: Tx,
    /// 撤销栈 / 重做栈（每格一个 [`Tx`]）。
    undo_stack: Vec<Tx>,
    redo_stack: Vec<Tx>,
    /// 这一组关组后光标怎么落。
    pending_caret: Option<AfterCaret>,
    /// 本组动作的日志标签（动作入口记；`close_group` 有实改时取走）。
    pending_edit: Option<TextEditNote>,
    /// 已关组、待壳层取走写进会话日志的编辑记录。
    edit_notes: Vec<TextEditNote>,
}

impl ViewManager {
    pub fn new() -> Self {
        Self {
            window: ViewWindow::new(),
            edit: Editor::new(),
            nav: Nav::new(),
            focus: None,
            selection: None,
            shown: [0, 1],
            size: 0,
            status: None,
            roles: NavRoles::builtin(),
            file_status: [FileStatus::default(), FileStatus::default()],
            find: Find::new(),
            current_band: None,
            filter: TextFilter::All,
            tab_width: pc_core::text_rules::DEFAULT_TAB_WIDTH,
            diff_gap: pc_core::text_rules::DEFAULT_DIFF_GAP,
            tx: Tx::default(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            pending_caret: None,
            pending_edit: None,
            edit_notes: Vec::new(),
        }
    }

    // ------------------------------------------------------------ 编辑日志事实（壳层取走）

    /// 某一格在文件里的行地址文字（与地址框同格式 `x%-z`；缺行/插入行/无行号 → 空串）。
    pub(super) fn addr_of_row(&self, a: &Aligner, row: usize, side: usize) -> String {
        let side = side.min(1);
        let Some(no) = cell_at(a, row, side).and_then(|c| c.no) else {
            return String::new();
        };
        let lines = self.file_status[side].lines;
        let pct = if lines <= 1 {
            0
        } else {
            (((no.saturating_sub(1)) as f64 * 100.0) / (lines - 1) as f64)
                .round()
                .clamp(0.0, 100.0) as u32
        };
        page::format_addr_text(1, 1, pct, u64::from(no))
    }

    /// 一段行（含两端）的行地址：单行 `x%-z`，多行 `x%-a~x%-b`（取该侧实际有行号的首/末行）。
    pub(super) fn addr_range(&self, a: &Aligner, r0: usize, r1: usize, side: usize) -> String {
        let (lo, hi) = if r0 <= r1 { (r0, r1) } else { (r1, r0) };
        let mut first: Option<String> = None;
        let mut last: Option<String> = None;
        for r in lo..=hi {
            let s = self.addr_of_row(a, r, side);
            if s.is_empty() {
                continue;
            }
            if first.is_none() {
                first = Some(s.clone());
            }
            last = Some(s);
        }
        match (first, last) {
            (Some(f), Some(l)) if f == l => f,
            (Some(f), Some(l)) => format!("{f}~{l}"),
            _ => String::new(),
        }
    }

    /// 标下本组动作的日志类别与行地址（`close_group` 有实改时取走并记入 `edit_notes`）。
    pub(crate) fn note_edit_line(&mut self, kind: TextEditKind, side: usize, line: String) {
        self.pending_edit = Some(TextEditNote {
            kind,
            side: side.min(1),
            line,
        });
    }

    /// 按 `row` 当前行地址记标签。
    pub(crate) fn note_edit(&mut self, a: &Aligner, kind: TextEditKind, side: usize, row: usize) {
        let line = self.addr_of_row(a, row, side);
        self.note_edit_line(kind, side, line);
    }

    /// 同一组里已有更明确标签时不覆盖（如粘贴内含劈行、剪切走删除逻辑）。
    pub(super) fn note_edit_if_unset_line(&mut self, kind: TextEditKind, side: usize, line: String) {
        if self.pending_edit.is_none() {
            self.note_edit_line(kind, side, line);
        }
    }

    pub(super) fn note_edit_if_unset(
        &mut self,
        a: &Aligner,
        kind: TextEditKind,
        side: usize,
        row: usize,
    ) {
        if self.pending_edit.is_none() {
            self.note_edit(a, kind, side, row);
        }
    }

    /// 取走自上次取走以来已提交组的编辑记录（壳层写进会话日志）。
    pub fn take_edit_notes(&mut self) -> Vec<TextEditNote> {
        std::mem::take(&mut self.edit_notes)
    }

    // ------------------------------------------------------------ 对外三个口

    /// 口 1：这一窗从哪起、要多少行（`want` 由视图给，≤ 300）。
    pub fn visible(&self) -> (usize, usize) {
        self.window.visible()
    }

    /// 口 2：焦点在哪（对齐行下标 + 栏名 + 字节列）。
    pub fn focus(&self) -> Option<Focus> {
        self.focus
    }

    /// 跨侧复制两方向可用性 `(left_ok, right_ok)`（`right_ok` = 复制到右侧）：
    /// 按鼠标落点所在栏——光标在左栏且该行与右栏不同 → 只亮「复制到右侧」；
    /// 光标在右栏且与左栏不同 → 只亮「复制到左侧」；两个方向互斥。
    pub fn copy_flags(&self) -> (bool, bool) {
        let Some(f) = self.focus() else {
            return (false, false);
        };
        let differs = |src: usize, dst: usize| match (self.cell(f.row, src), self.cell(f.row, dst)) {
            (Some(a), Some(b)) => a.text != b.text,
            (Some(_), None) => true,
            _ => false,
        };
        match f.side {
            0 => (false, differs(0, 1)),
            1 => (differs(1, 0), false),
            _ => (false, false),
        }
    }

    /// 工具栏 4 个动态可用位：`(copy_left, copy_right, nav, sel)`。
    /// 上一/下一差异看有没有差异段；剪切/复制看有没有选区。
    pub fn toolbar_flags(&self) -> (bool, bool, bool, bool) {
        let (copy_left, copy_right) = self.copy_flags();
        let nav = self.nav().is_some_and(|d| !d.bands.is_empty());
        let sel = self.selection().is_some_and(|s| !s.is_empty());
        (copy_left, copy_right, nav, sel)
    }

    /// **口 3：提交未落笔的行内缓冲**（并关掉当前组：一组 = 一次版本）。
    ///
    /// - 缓冲没改过 → 只结束编辑、返回 `false`（不写表、不抬版本）；
    /// - 改过 → 记一条 `SetRow` Prim 进当前组 → 关组（压撤销格、`mark_version` 一次、
    ///   `reflow`）→ 光标按身份锚回到那一格（列钳到新文本长）。
    pub fn flush(&mut self, a: &mut Aligner) -> bool {
        let wrote = self.commit_inline_to_tx(a);
        self.close_group(a);
        wrote
    }

    /// 把编辑器的行内缓冲提交成一条 `SetRow` Prim 记进**当前组**（不关组、不抬版本）。
    /// 改回原样（dirty=false）→ 只结束编辑、返回 `false`。总控自己的动作（行间编辑）也先调它。
    fn commit_inline_to_tx(&mut self, a: &mut Aligner) -> bool {
        let Some(b_col) = self.edit.inline().map(|b| b.col) else {
            return false;
        };
        let Some((row, side, text)) = self.edit.take_commit() else {
            return false; // dirty=false：结束编辑、不提交
        };
        // 记"编辑后"的光标锚：有地址按地址、无地址按**新文本**找回；列钳到新文本长。
        let old_addr = cell_at(a, row, side).and_then(|c| c.addr);
        let col = b_col.min(text.len());
        if self
            .apply_prim(
                a,
                Prim::SetRow {
                    row,
                    side,
                    text: text.clone(),
                },
            )
            .is_err()
        {
            return false;
        }
        self.pending_caret = Some(AfterCaret::Anchor(CaretAnchor {
            focus: Focus { row, side, col },
            addr: old_addr,
            text: Some(text),
            blank: false,
        }));
        true
    }

    // ------------------------------------------------------------ 行内编辑（E3）

    /// **开始行内编辑**：以当前焦点那一格为准，把「行下标 / 栏名 / 当前文本 / 光标列」
    /// 交给编辑器（总控定位 → 取目标数据 → 调编辑器）。
    /// 已在**别的格**编辑 → `false`（总控应先 `flush` 或 `cancel_edit`）。
    pub fn begin_edit(&mut self, a: &Aligner) -> bool {
        let Some(f) = self.focus else {
            return false;
        };
        self.start_inline_at(a, f.row, f.side, f.col)
    }

    /// 编辑器正在编辑的那一格（渲染层据此把缓冲文本盖在格子上画；**临时文本不进表**）。
    pub fn inline(&self) -> Option<&InlineBuffer> {
        self.edit.inline()
    }

    /// 渲染层看行内缓冲的快照（不暴露 `InlineBuffer` 类型，显示/编辑器互不 import）。
    pub fn inline_view(&self) -> Option<InlineView> {
        self.edit.inline().map(|b| InlineView {
            row: b.row,
            side: b.side,
            text: b.text.clone(),
            col: b.col,
            marked: b.marked,
        })
    }

    /// 某行某栏的查找命中区间（字节区间 + 是否当前命中）；渲染层只经这个口取高亮。
    pub fn hit_marks(&self, side: usize, row: usize) -> Vec<(usize, usize, bool)> {
        let Some(f) = self.find.state() else {
            return Vec::new();
        };
        if f.side != side {
            return Vec::new();
        }
        let Some(cols) = f.hit_cols(row) else {
            return Vec::new();
        };
        let cur = f.current();
        cols.iter()
            .map(|&(s, e)| {
                let is_cur = cur
                    .map(|c| c.row == row && c.cols.contains(&(s, e)))
                    .unwrap_or(false);
                (s, e, is_cur)
            })
            .collect()
    }

    /// 哪一栏的行内缓冲**改过但还没落表**（保存前的脏判定要把它算上）。
    pub fn inline_dirty_side(&self) -> Option<usize> {
        self.edit
            .inline()
            .filter(|b| b.dirty())
            .map(|b| b.side)
    }

    /// 取消行内编辑（丢弃缓冲，不写表）。返回是否丢掉了缓冲。
    pub fn cancel_edit(&mut self) -> bool {
        // 只丢弃未落表缓冲：还没提交的编辑标签也一并清掉，免得挂到下一个动作上。
        if !self.tx.touched {
            self.pending_edit = None;
        }
        self.edit.cancel()
    }

    /// **行内输入**（打字 / 粘贴）：
    /// - 单行 → 进缓冲（**不写表**），只同步焦点列；
    /// - 含换行 / 多行 → 结构化操作（劈行 / 粘贴多行），见 [`Self::apply_multiline`]。
    pub fn input_text(&mut self, a: &mut Aligner, s: &str) -> bool {
        let Some((row, side)) = self.edit.inline().map(|b| (b.row, b.side)) else {
            return false;
        };
        match self.edit.input(s) {
            InlineEdit::Unchanged | InlineEdit::AtLineStart => false,
            InlineEdit::Replace { .. } => {
                // 只动缓冲：临时文本不进表；同步焦点列（编辑器与总控光标一致）。
                self.sync_col_from_buffer();
                // 行内缓冲提交成组时（`flush`/换格）按行内文本编辑记一条日志事实。
                self.note_edit_if_unset(a, TextEditKind::Text, side, row);
                true
            }
            InlineEdit::Multiline { lines, caret_col } => {
                // 单独一个换行是回车拆行；其它多行输入（输入法/诊断）按文本编辑记。
                let kind = if s == "\n" {
                    TextEditKind::SplitRow
                } else {
                    TextEditKind::Text
                };
                // 先贴标签再劈行：`apply_multiline` 里 `close_group` 会取走它。
                self.note_edit_if_unset(a, kind, side, row);
                self.apply_multiline(a, row, side, lines, caret_col);
                true
            }
        }
    }

    /// **行内退格**：删光标前一个字素簇（只改缓冲）；光标在行首 → `false`
    /// （行首退格的并行属于行间动作，E4 接）。
    pub fn backspace(&mut self) -> bool {
        match self.edit.backspace() {
            InlineEdit::Replace { .. } => {
                self.sync_col_from_buffer();
                true
            }
            InlineEdit::AtLineStart | InlineEdit::Unchanged | InlineEdit::Multiline { .. } => false,
        }
    }

    pub(super) fn sync_col_from_buffer(&mut self) {
        if let (Some(col), Some(f)) = (self.edit.inline().map(|b| b.col), self.focus.as_mut()) {
            f.col = col;
        }
        self.edit.set_cursor(self.focus);
    }

    /// 开始编辑某格（总控内部）：取目标文本（窗外就先滚进来）→ 交给编辑器 → 焦点落到它。
    fn start_inline_at(&mut self, a: &Aligner, row: usize, side: usize, col: usize) -> bool {
        let side = side.min(1);
        if self.window.row(row).is_none() {
            self.window.reveal(a, row);
            if self.window.row(row).is_none() {
                return false;
            }
        }
        // 缺行格按空文本进缓冲（A6：栏缺行可直接写）。
        let text = self
            .window
            .cell(row, side)
            .map(|c| c.text.clone())
            .unwrap_or_default();
        if self.edit.begin(row, side, &text, col) {
            let col = col.min(text.len());
            self.set_focus(Some(Focus { row, side, col }));
            true
        } else {
            false
        }
    }

    /// **劈行 / 粘贴多行的总控动作**（一组，和别的一样记入撤销格）：
    /// 原行留首段 → 其余每段 `InsertRow(前一行, After)` + `SetRow(新行, 本栏, 文本)`
    /// （新行另一栏缺行、原行另一栏不动）→ 关组（`mark_version` 一次）→
    /// 光标/缓冲落到**末行** `caret_col` 继续编辑。
    pub(super) fn apply_multiline(
        &mut self,
        a: &mut Aligner,
        row: usize,
        side: usize,
        lines: Vec<String>,
        caret_col: usize,
    ) {
        if lines.len() < 2 {
            return;
        }
        if self
            .apply_prim(
                a,
                Prim::SetRow {
                    row,
                    side,
                    text: lines[0].clone(),
                },
            )
            .is_err()
        {
            return;
        }
        let mut prev = row;
        let mut last = row;
        for piece in &lines[1..] {
            let Ok(nr) = self.apply_prim(
                a,
                Prim::InsertRow {
                    anchor: prev,
                    at: InsertWhere::After,
                },
            ) else {
                break;
            };
            let _ = self.apply_prim(
                a,
                Prim::SetRow {
                    row: nr,
                    side,
                    text: piece.clone(),
                },
            );
            prev = nr;
            last = nr;
        }
        let last_text = lines.last().cloned().unwrap_or_default();
        self.pending_caret = Some(AfterCaret::Anchor(CaretAnchor {
            focus: Focus {
                row: last,
                side,
                col: caret_col,
            },
            addr: None,
            text: Some(last_text),
            blank: false,
        }));
        self.close_group(a);
        // 劈完继续在末行编辑（落点由关组后的焦点决定；末行是插入行，按新文本找回）。
        if let Some(f) = self.focus {
            self.start_inline_at(a, f.row, f.side, f.col);
        }
    }

    // ------------------------------------------------------------ 查找（E5a：文本页）

    /// 查找态（命中表 / 当前第几个 / 对应 `rev`）；没在查找 → `None`。
    pub fn find_state(&self) -> Option<&FindState> {
        self.find.state()
    }

    /// 关掉查找（清命中/高亮）。
    pub fn find_close(&mut self) {
        self.find.close();
    }

    /// **提交查找**：在**当前块**（整篇 `block = 1`）这一栏找 `pat`。
    ///
    /// - 整块命中表**全留**（不只留窗里的）；`cur = 0` 并**定位到第一个命中**；
    /// - **定位**（2026-12-15 下午搭档纠正）：
    ///   - 命中**在已取的窗口里** → **不换窗**；不在镜头里才把镜头滚到它（前留 3 行、不越窗首），
    ///     已在镜头里就连镜头也不动；
    ///   - 命中**在窗口外** → `reveal` 换一窗（窗起点 = 命中前 3 行，到顶 0；`want` 不变），
    ///     镜头对齐到新窗首行。
    /// - `pat` 空 → 关掉查找、返回 `false`；没命中 → 记 0 条、返回 `false`。
    pub fn find(&mut self, a: &Aligner, side: usize, pat: &str) -> bool {
        let side = side.min(1);
        if pat.is_empty() {
            self.find.close();
            return false;
        }
        let hits: Vec<Hit> = a
            .find(side, 1, pat)
            .into_iter()
            .map(|(row, cols)| Hit {
                row,
                cols: cols
                    .into_iter()
                    .map(|c| (c, c.saturating_add(pat.len())))
                    .collect(),
            })
            .collect();
        let n = hits.len();
        self.find.set_state(FindState {
            side,
            block: 1,
            pat: pat.to_string(),
            hits,
            cur: 0,
            rev: a.rev(),
        });
        if n == 0 {
            return false;
        }
        // 首个命中：在窗内只滚镜头；在窗外才换窗。
        self.jump_to_hit(a, 0);
        true
    }

    /// **下一个命中**（绕回）。命中表因 `rev` 变作废 / 没命中过 → 用存的查询重跑 `Find`。
    pub fn find_next(&mut self, a: &Aligner) -> bool {
        self.step_find(a, true)
    }

    /// **上一个命中**（绕回）。口径同 [`Self::find_next`]。
    pub fn find_prev(&mut self, a: &Aligner) -> bool {
        self.step_find(a, false)
    }

    fn step_find(&mut self, a: &Aligner, forward: bool) -> bool {
        let Some(st) = self.find.state() else {
            return false;
        };
        let (side, pat) = (st.side, st.pat.clone());
        if st.rev != a.rev() || st.hits.is_empty() {
            // 旧表作废或上次没命中：用存的查询重跑一次（回到第一个命中）。
            return self.find(a, side, &pat);
        }
        let n = st.hits.len();
        let cur = if forward {
            (st.cur + 1) % n
        } else {
            (st.cur + n - 1) % n
        };
        self.jump_to_hit(a, cur);
        true
    }

    /// 定位到第 `idx` 个命中（选区覆盖命中区间：同一栏 `(row, start)..(row, end)`）。
    ///
    /// 统一口径（提交查找与上/下一个相同）：
    /// - 命中**在窗口内** → 不换窗；不在镜头里才 `reveal_in_window`（滚镜头），在镜头里不动；
    /// - 命中**在窗口外** → `reveal` 换一窗（窗起点 = 命中前 3 行，到顶 0；`want` 不变）。
    fn jump_to_hit(&mut self, a: &Aligner, idx: usize) {
        let Some(st) = self.find.state() else {
            return;
        };
        let Some(hit) = st.hits.get(idx) else {
            return;
        };
        let (side, row, cols) = (st.side, hit.row, hit.cols.clone());
        if self.window.in_window(row) {
            self.window.reveal_in_window(row);
        } else {
            self.window.reveal(a, row);
        }
        if let Some(st) = self.find.state_mut() {
            st.cur = idx;
        }
        let (c0, c1) = cols.first().copied().unwrap_or((0, 0));
        self.set_focus(Some(Focus { row, side, col: c0 }));
        self.set_selection(Some(Selection {
            side,
            anchor: (row, c0),
            head: (row, c1),
        }));
    }

    // ------------------------------------------------------------ 刷新与滚动

    /// 刷新（走 `refresh.rs` 的序列）：`rev` 变了才重取一窗；重取后恢复光标、同步导航
    /// （rev/尺寸变才取一次 `bands`）、把光标告诉编辑器；**状态栏也在这一条序列里现算**。
    ///
    /// `files` 是两侧的文件门面（要哪侧的窄问句/事实就给哪侧；不给就空着）。
    pub fn refresh(&mut self, a: &Aligner, files: [Option<&FileManager>; 2]) -> bool {
        self.file_status = [
            refresh::file_status(files.first().copied().flatten()),
            refresh::file_status(files.get(1).copied().flatten()),
        ];
        let (changed, status) = refresh::refresh_all(
            a,
            &mut self.window,
            &mut self.focus,
            &mut self.edit,
            &mut self.nav,
            self.size,
            self.shown,
            &self.file_status,
        );
        self.status = Some(status);
        self.find.invalidate_if_rev(a.rev());
        self.settle_filter_focus(a);
        changed
    }

    /// **自己的刷新**（编辑提交 / `mark_version` 之后走这条）：重取一窗、同步导航、
    /// 状态栏按**已存的文件事实**重算（不重新读文件；文件事实只在外部 `refresh` 时更新）。
    fn reflow(&mut self, a: &Aligner) {
        let (_, status) = refresh::refresh_all(
            a,
            &mut self.window,
            &mut self.focus,
            &mut self.edit,
            &mut self.nav,
            self.size,
            self.shown,
            &self.file_status,
        );
        self.status = Some(status);
        self.find.invalidate_if_rev(a.rev());
        self.settle_filter_focus(a);
    }

    /// 过滤视图下：编辑/重配把光标那一行改成相同行（或删掉）后，光标不能停在
    /// 已经看不见的行上——落到最近的可见行并清掉旧选区。
    pub(super) fn settle_filter_focus(&mut self, a: &Aligner) {
        if self.filter == TextFilter::All {
            return;
        }
        if self.window.display_total() == 0 {
            return;
        }
        let Some(f) = self.focus else {
            return;
        };
        if self.window.is_visible_row(f.row) {
            return;
        }
        let near = self.window.nearest_visible_row(f.row);
        if near == f.row {
            return;
        }
        self.focus = Some(Focus {
            row: near,
            side: f.side,
            col: 0,
        });
        self.selection = None;
        self.edit.set_cursor(self.focus);
        self.window.reveal(a, near);
    }

    /// 作废本次取数（换表 / 外部重载后调）：新 `Aligner` 的 `rev` 可能从 1 重起，
    /// 光比 `rev` 认不出"换了一份表"——调这个再 `refresh` 一定重取一窗与导航。
    pub fn invalidate(&mut self) {
        self.window.invalidate();
        self.nav.invalidate();
        self.status = None;
        // 换表 / 重载：旧表的行下标、未提交缓冲、撤销历史一起失效（不写表）。
        self.clear_history();
    }

    /// 窗口尺寸变了：导航按口径重取一次（尺寸变化是允许取 `bands` 的三个时机之一）。
    pub fn resize(&mut self, a: &Aligner, size: usize) {
        if size != self.size {
            self.size = size;
            self.nav.sync(a, size);
        }
    }

    pub fn scroll_to(&mut self, a: &Aligner, start: usize) {
        self.window.scroll_to(a, start);
    }

    pub fn scroll_by(&mut self, a: &Aligner, delta: isize) {
        self.window.scroll_by(a, delta);
    }

    pub fn set_want(&mut self, a: &Aligner, want: usize) {
        self.window.set_want(a, want);
    }

    /// 把某行带进窗（上下留 3 行；顶/底就停）。导航点击/查找定位共用。
    pub fn reveal_row(&mut self, a: &Aligner, row: usize) {
        self.window.reveal(a, row);
    }

    /// 渲染层告知**镜头一次能显示多少行**（视口高 / 行高）：只钳镜头位置，不重取一窗。
    pub fn set_viewport_rows(&mut self, rows: usize) {
        self.window.set_viewport_rows(rows);
    }

    // ------------------------------------------------------------ 一窗 / 镜头查询

    /// 已取这一窗的起点（显示行下标；`All` 时与对齐行下标相同）。
    pub fn base(&self) -> usize {
        self.window.base()
    }

    /// 镜头首行（显示行下标，当前可见的第一行；落在已取这一窗内）。
    pub fn view_top(&self) -> usize {
        self.window.view_top()
    }

    /// 镜头一次能显示多少行。
    pub fn viewport_rows(&self) -> usize {
        self.window.viewport_rows()
    }

    /// 行是否在镜头里（可见）。
    pub fn in_camera(&self, row: usize) -> bool {
        self.window.in_camera(row)
    }

    /// 对齐表总行数（不受过滤器影响；状态栏/对齐统计用）。
    pub fn total_rows(&self) -> usize {
        self.window.total()
    }

    /// 当前过滤器下的**显示行总数**（滚动条、镜头比例用；`All` 时等于对齐表总行数）。
    pub fn display_total(&self) -> usize {
        self.window.display_total()
    }

    /// 写入显示层规则（TAB 宽度 / 差异段间距）；随会话 `TextRules` 走。
    ///
    /// 不改对齐、不重取窗口：只影响渲染时 TAB 展开列数与段首留白。
    pub fn set_display_rules(&mut self, tab_width: u32, diff_gap: u32) {
        self.tab_width = pc_core::TextRules::clamp_tab_width(tab_width);
        self.diff_gap = pc_core::TextRules::clamp_diff_gap(diff_gap);
    }

    /// TAB 显示宽度（至少 1）。
    pub fn tab_width(&self) -> usize {
        self.tab_width.max(1) as usize
    }

    /// 差异段之间的间距行数。
    pub fn diff_gap(&self) -> usize {
        self.diff_gap as usize
    }

    /// 本窗第 `i` 行对应的对齐行下标（过滤后窗口行不再连续，渲染/鼠标按它定身份）。
    pub fn row_id_at(&self, i: usize) -> Option<usize> {
        self.window.row_id(i)
    }

    /// 本窗各行的对齐行下标（升序；判据与诊断用）。
    pub fn row_ids(&self) -> &[usize] {
        self.window.row_ids()
    }

    pub fn rows(&self) -> &[ViewPair] {
        self.window.rows()
    }

    pub fn row(&self, row: usize) -> Option<&ViewPair> {
        self.window.row(row)
    }

    pub fn cell(&self, row: usize, side: usize) -> Option<&CellOut> {
        self.window.cell(row, side)
    }

    pub fn kind(&self, row: usize) -> Option<Kind> {
        self.window.kind(row)
    }

    pub fn rev_seen(&self) -> u64 {
        self.window.rev_seen()
    }

    pub fn is_fetched(&self) -> bool {
        self.window.is_fetched()
    }

    // ------------------------------------------------------------ 导航 / F7 / 状态栏 / 单行框

    /// 导航数据：当前这一版的差异段（`class_at(row)` 给着色分类）。
    /// 与一窗同寿命（`rev`/尺寸变即换）；`Aligner` 没有缓存。
    pub fn nav(&self) -> Option<&NavData> {
        self.nav.data()
    }

    /// 诊断：`Aligner::bands()` 被调了几次（判据"每 rev ≤ 1 次"靠它验）。
    pub fn nav_fetches(&self) -> u64 {
        self.nav.fetches()
    }

    /// 导航条点击：`frac` ∈ [0, 1]（点击处占整条比例）→ 对齐行下标 → 定位
    /// （上留 3 行、顶/底就停；光标落该行行首）。空表 → `None`。
    pub fn click_nav(&mut self, a: &Aligner, frac: f32) -> Option<usize> {
        let total = a.count_rows();
        if total == 0 {
            return None;
        }
        let row = nav::click_row(total, frac);
        self.current_band = self
            .nav
            .data()
            .and_then(|d| d.bands.iter().position(|b| row >= b.from && row < b.to));
        self.goto_row(a, row);
        Some(row)
    }

    /// 当前差异段下标（`F7`/导航点击停的那一段；画导航条时给它加框）。
    pub fn current_band(&self) -> Option<usize> {
        self.current_band
    }

    /// **差异/上下文过滤下导航条滑块框的定位**（V2 成熟实现原样移植）：
    /// 返回 `(中心对齐行, 跨度行)`（对齐行坐标，不是显示行）。
    ///
    /// 判断目标位置两种方法：
    /// 1. 用户鼠标/点击选中的段（`current_band`）仍在镜头内 → 它；
    /// 2. 否则镜头最上方第 6 行（镜头不足 7 行退回顶行）所在对齐行 → 最近差异段。
    /// 全部/相同过滤仍按显示比例旧公式（返回 `None`）。
    pub fn filtered_nav_slider(&self, vp_rows: usize) -> Option<(f32, f32)> {
        if !matches!(self.filter, TextFilter::Diff | TextFilter::Context) {
            return None;
        }
        let bands = &self.nav()?.bands;
        if bands.is_empty() {
            return None;
        }
        let view_top = self.window.view_top();
        let base = self.window.base();
        let nrows = self.window.rows().len();
        let start = view_top.saturating_sub(base).min(nrows);
        let end = start.saturating_add(vp_rows.max(1)).min(nrows);
        let mut visible: Vec<usize> = Vec::new();
        for i in start..end {
            if let Some(r) = self.window.row_id(i) {
                visible.push(r);
            }
        }
        if visible.is_empty() {
            return None;
        }
        let first = *visible.first()?;
        let last = *visible.last()?;
        let span = (last.saturating_sub(first) + 1).max(1) as f32;
        let band_visible = |b: &pc_core::text::contract::Band| {
            visible.iter().any(|r| *r >= b.from && *r < b.to)
        };
        let chosen = if let Some(b) = self
            .current_band
            .and_then(|i| bands.get(i))
            .filter(|b| band_visible(b))
        {
            b
        } else {
            // 镜头最上方往下第 6 行（0 基偏移 6；镜头不足 7 行时退回顶行）所在对齐行 → 最近差异段
            let lead = if visible.len() > 6 { 6 } else { 0 };
            let ref_row = *visible.get(lead)?;
            bands.iter().min_by_key(|b| {
                let d = if ref_row < b.from {
                    b.from - ref_row
                } else if ref_row >= b.to {
                    ref_row + 1 - b.to
                } else {
                    0
                };
                // 同距优先取后面的段（往下读的直觉）
                (d, usize::from(b.from <= ref_row))
            })?
        };
        let center = (chosen.from + chosen.to) as f32 / 2.0;
        Some((center, span))
    }

    /// 工具栏过滤器选中项。
    pub fn filter(&self) -> TextFilter {
        self.filter
    }

    /// 换过滤器：**真正过滤显示行**（全部 / 差异 / 相同 / 上下文）。
    ///
    /// 换档会重算整表投影并重取一窗；光标那一行若被过滤掉，落到最近的可见行
    /// （见 `settle_filter_focus`）。
    pub fn set_filter(&mut self, a: &Aligner, f: TextFilter) -> bool {
        if self.filter == f {
            return false;
        }
        self.filter = f;
        self.window.apply_filter(a, f);
        self.settle_filter_focus(a);
        if let Some(foc) = self.focus {
            if self.window.display_total() > 0 {
                self.window.reveal(a, foc.row);
            }
        }
        true
    }

    /// 过滤器在无对齐表时（还没打开两侧）只记档；等 `refresh` 再落到窗口。
    pub fn set_filter_pending(&mut self, f: TextFilter) -> bool {
        if self.filter == f {
            return false;
        }
        self.filter = f;
        self.window.set_filter_only(f);
        true
    }

    /// 按**某侧显示行号**反查对齐行下标（地址框跳转用）：分块扫 `get_view`，不拷整表。
    pub fn row_of_line_no(&self, a: &Aligner, side: usize, no: u32) -> Option<usize> {
        let total = a.count_rows();
        let side = side.min(1);
        let mut start = 0usize;
        while start < total {
            let vs = a.get_view(start, 300);
            if vs.rows.is_empty() {
                break;
            }
            for (i, p) in vs.rows.iter().enumerate() {
                let c = if side == 0 { p.a.as_ref() } else { p.b.as_ref() };
                if c.and_then(|c| c.no) == Some(no) {
                    return Some(start + i);
                }
            }
            start += vs.rows.len();
        }
        None
    }

    /// `F7`（`forward=true`）/ `Shift+F7`（`false`）：从当前行跳到下一段 / 上一段的段首，
    /// 到头绕回（语义同旧 `step_group_from`）。返回 `(目标行, 是否绕回)`；没有差异段 → `None`。
    pub fn f7(&mut self, a: &Aligner, forward: bool) -> Option<(usize, bool)> {
        self.nav.sync(a, self.size);
        let cur = self.focus.map(|f| f.row).unwrap_or(0);
        let (idx, target, wrapped) = {
            let d = self.nav.data()?;
            let (i, t, w) = nav::step_band(&d.bands, cur, forward)?;
            (i, t, w)
        };
        self.current_band = Some(idx);
        self.goto_row(a, target);
        Some((target, wrapped))
    }

    /// 状态栏上一版（刷新时现算；数字与一窗同版本，独有数按**显示左/右**）。
    pub fn status(&self) -> Option<&StatusBar> {
        self.status.as_ref()
    }

    /// 单行框：焦点行的两栏（按 `shown` 排左右）；没有焦点 / 空表 → `None`。
    pub fn inspect(&self, a: &Aligner) -> Option<InspectRow> {
        let inline = self.inline_view();
        inspect::inspect_row(&self.window, a, self.focus, self.shown, inline.as_ref(), self.selection)
    }

    /// **控制器门面**：收下控制器给的配色角色（页级初始化 / 换主题后由壳转交
    /// `PageSession::nav_roles()` 的结果）。视图不自己读配置或主题取值表。
    pub fn set_nav_roles(&mut self, roles: NavRoles) {
        self.roles = roles;
    }

    /// 当前在用的配色角色（画导航条时 `band_role(class, &vm.nav_roles())`）。
    pub fn nav_roles(&self) -> NavRoles {
        self.roles
    }

    /// 左右显示顺序：`shown[0]` = 屏幕左半显示的栏名。
    pub fn shown(&self) -> [usize; 2] {
        self.shown
    }

    /// 交换左右显示：只换 `shown`（数据 / 对齐 / 一窗都不动）；状态栏按显示重算。
    pub fn swap_sides(&mut self, a: &Aligner) {
        self.shown = [self.shown[1], self.shown[0]];
        self.status = Some(refresh::status_bar(a, self.shown, &self.file_status));
    }

    /// 指定左右显示顺序（只接受两种排列）；状态栏按显示重算。
    pub fn set_shown(&mut self, a: &Aligner, shown: [usize; 2]) {
        if shown == [0, 1] || shown == [1, 0] {
            self.shown = shown;
            self.status = Some(refresh::status_bar(a, self.shown, &self.file_status));
        }
    }

    // ------------------------------------------------------------ 光标 / 选区

    /// 总控设光标：权威记这里，并同步给编辑器（调用前定位、刷新后恢复都走这条）。
    pub fn set_focus(&mut self, focus: Option<Focus>) {
        self.focus = focus;
        self.edit.set_cursor(focus);
    }

    /// 编辑器里那份显示用光标（测试与单行框用）。
    pub fn editor_cursor(&self) -> Option<Focus> {
        self.edit.cursor()
    }

    pub fn selection(&self) -> Option<Selection> {
        self.selection
    }

    pub fn set_selection(&mut self, sel: Option<Selection>) {
        self.selection = sel;
    }
}

// ------------------------------------------------------------ 总控的光标定位器

/// 刷新前记下旧光标身份（必须在 `window.refresh` 之前调）。
pub(super) fn capture_anchor(w: &ViewWindow, f: Focus) -> CaretAnchor {
    let c = w.cell(f.row, f.side.min(1));
    let blank = w
        .row(f.row)
        .is_some_and(|p| p.a.is_none() && p.b.is_none());
    CaretAnchor {
        focus: f,
        addr: c.and_then(|c| c.addr),
        text: c.map(|c| c.text.clone()),
        blank,
    }
}

/// **光标恢复（总控算法）**：重配/刷新后按身份锚找回新的 `(行下标, 栏名, 列)`。
///
/// 1. 先在旧行下标处核对：有 `addr` 比 `addr`，无 `addr` 比文本；
/// 2. 不行就在 ±16 行找，再整窗找（同栏 + 同 addr / 同文本）；
/// 3. 命中就把列钳到该格新文本字节长；仍找不到 → 同下标行行首；无该行 → 末行行尾。
pub(super) fn relocate_focus(w: &ViewWindow, anchor: &CaretAnchor) -> Option<Focus> {
    let n = w.total();
    if n == 0 {
        return None;
    }
    let side = anchor.focus.side.min(1);
    if anchor.blank {
        // 空占位行（两栏都缺）：按"就近的空行"找回（重配可能让它的下标挪动）。
        let old = anchor.focus.row;
        let mut best: Option<(usize, usize)> = None;
        for &r in w.row_ids() {
            if w.cell(r, 0).is_none() && w.cell(r, 1).is_none() {
                let d = r.abs_diff(old);
                if best.map_or(true, |(bd, _)| d < bd) {
                    best = Some((d, r));
                }
            }
        }
        let row = best.map_or(old.min(n - 1), |(_, r)| r);
        return Some(Focus { row, side, col: 0 });
    }
    let matches = |c: &CellOut| -> bool {
        match (anchor.addr, anchor.text.as_deref()) {
            (Some(a), _) => c.addr == Some(a),
            (None, Some(t)) => c.text == t,
            (None, None) => true,
        }
    };
    let mk = |row: usize, text_len: usize| Focus {
        row,
        side,
        col: anchor.focus.col.min(text_len),
    };
    let old = anchor.focus.row;
    if let Some(c) = w.cell(old, side) {
        if matches(c) {
            return Some(mk(old, c.text.len()));
        }
    }
    for d in 1..=16usize {
        for cand in [old.saturating_sub(d), old.saturating_add(d)] {
            if cand == old {
                continue;
            }
            if let Some(c) = w.cell(cand, side) {
                if matches(c) {
                    return Some(mk(cand, c.text.len()));
                }
            }
        }
    }
    for &cand in w.row_ids() {
        if cand == old {
            continue;
        }
        if let Some(c) = w.cell(cand, side) {
            if matches(c) {
                return Some(mk(cand, c.text.len()));
            }
        }
    }
    // 兜底：同下标行行首；没有下一行（或越界）→ 末行行尾
    if old < n {
        Some(Focus { row: old, side, col: 0 })
    } else {
        let last = n - 1;
        let len = w.cell(last, side).map(|c| c.text.len()).unwrap_or(0);
        Some(Focus { row: last, side, col: len })
    }
}

#[cfg(test)]
mod tests;
