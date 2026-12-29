//! **比较对齐模块**：对齐表、逐块对齐、补全循环、地址索引、增量重判、行内差异。
//!
//! 2026-12-01 组装：原先散在 `text/` 下的六个文件收进来，对外只走这一个模块。
//! 视图/编辑（铺行、着色、插行）**不在这里**——它们是对齐结论的消费者，不是对齐本身。
//!
//! 门面（外部只用这些）：
//! - 数据：[`AlignGrid`] / [`AlignRow`] / [`AlignStats`] / [`RowKind`] / [`SideRef`]
//! - 整篇：[`align_slice_with`]
//! - 逐块：**已移出工程**（2026-12-12，归档在 `docs/文本比较页/废弃代码/2026-12-12-分块对齐/`）
//! - 补全：[`fill`] / [`FillState`] / [`FillOutcome`]
//! - 增量：[`recompare`]
//! - 行内：[`inline`]

// **分块对齐已移出工程**（2026-12-12）：`chunk` / `chunked` / `index` / `fill`
// 整份归档在 `docs/文本比较页/废弃代码/2026-12-12-分块对齐/`（含恢复办法）。
// 理由：PlainCompare 只有整篇一条路（`page_ops::chunked_page` 恒 false），这四个模块
// 不再被走到；地址已统一成 `(y, z)`（整篇 y≡1），将来分块回来也不必改坐标形态。
/// **对齐模块门面**（B 组逐个补 A/B/D 能力；唯一对外名字）。
mod aligner;

pub use aligner::{Aligner, AlignerSnapshot, SideEditCarry};

mod inline;
/// 整篇对齐状态（PlainCompare：行表 + 对齐表，只对外给 `ViewData`）。
mod recompare;
mod script;
mod split_plan;

pub use script::RowScript;
pub use inline::{InlineOpts, Span};
pub use recompare::{
    judge_pair, recompare, recompare_slice, recompute_stats, Reconciled, RowView, DEFAULT_WINDOW,
};

// 行对齐：Myers 最小编辑脚本 + 改动块内按词 Dice 配对 + 行内差异。
//
// 来源：B @ 75031d6 `crates/pc-core/src/text/align.rs` / 因为那一份已经按
// ndd / RealCompare 两家参考产品的做法打磨过（三层分工、Dice 门槛、粗粒度降级、
// 行尾进指纹都是踩出来的）。本仓按自己的形状改了四处：
//
// 1. **入口收成一个**：[`align_slice`]（`&[Line]` + 上下文行数），批量与增量同一条路；
// 2. **去掉块坐标**（B 的 `Coord` / `left_coord` / `right_coord`）：本仓整篇模式的行号
//    就是文件行号，跨块时坐标在游标那边，对齐结果不该再背一份；
// 3. **行内差异只在"改过"的行上算**（B 同），但区间是**字节**区间，渲染按它切片上色；
// 4. 上下文（`lead`）只影响配对、不进结果——[`align_slice`] 交出来的就是"要提交的那段"。
//
// ## 三层分工（`03-§3.3`）
//
// 1. **Myers** 决定"哪些位置是改、哪些是删/增"——它只看"行是否完全相同"；
// 2. **改动块内**再按相似度配对：左边 3 行、右边 6 行时，纯按顺序配会把数据行
//    配到散文行上（旧栈叫"张冠李戴"）；纯按相似度配又会把"整行重写"拆成
//    删一行 + 加一行（差异段数虚高）。所以**两步都要**：够格的（Dice ≥ 450）
//    先配对（保序最高分），剩下的按顺序兜底；
// 3. 配对结果里"改过"的行再去做**行内**差异（`inline` 模块）。
//
// ⚠ **超预算时绝不"降级成 Strict"**：那会把"允许位移"悄悄换成"位置对齐"，
// 结论的性质变了，等于替用户改判据。粗粒度只是降精度，语义仍是 diff。

use crate::text::lines::{Eol, Line};

/// 一行的差异种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    /// 两侧完全相同（按当前忽略项算）。
    Same,
    /// 两侧都有、但内容不同。
    Changed,
    /// **只有名字 0 那一栏有**（另一侧缺这一行）。
    Only0,
    /// **只有名字 1 那一栏有**。
    Only1,
    /// **两侧都没有**——行间编辑的**过渡行**（插入空白行的那一瞬间）。
    ///
    /// 它只允许活在一次事务内部：插入之后**必须**紧接着往某一侧填内容，
    /// 事务结束时它就不再是 `Blank`。所以界面上永远看不见它（"0.999…9" 里那个 9）。
    Blank,
}

impl RowKind {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Same => "same",
            Self::Changed => "changed",
            Self::Only0 => "only0",
            Self::Only1 => "only1",
            Self::Blank => "blank",
        }
    }

    pub const fn is_diff(self) -> bool {
        // 过渡行不算差异：它马上就会被填上，计入差异会让统计在事务中间闪一下。
        !matches!(self, Self::Same | Self::Blank)
    }
}

/// **唯一匹配行**的标记：`true` = 这一行两侧都只出现一次、且配在一起。
///
/// 为什么只留一个 bool（搭档 2026-12-12 纠正）：唯一行**有很多**，未必落在表的头尾。
/// 分块拼接时是"从第一行逐行往后扫，扫到第一个 `anchor` 为止"——那段就是块前半段；
/// 从最后一行逆序扫同理得到块后半段。所以只需要"是不是锚点"，不需要预先挑头尾。
///
/// 另一个用途：用户编辑了某几行之后，只把"包住这些行的最小锚点段"拿去重比即可，
/// 不必整表重算——锚点越密，重比的范围越小。
impl Default for AlignRow {
    fn default() -> Self {
        Self {
            a: None,
            b: None,
            kind: RowKind::Blank,
            minor: false,
            anchor: false,
        }
    }
}

/// 对齐方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignMode {
    /// 最小编辑脚本派生（默认）。
    Diff,
    /// 位置对齐：第 N 行对第 N 行。
    Strict,
}

impl Default for AlignMode {
    fn default() -> Self {
        Self::Diff
    }
}

/// 行内粒度。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineMode {
    Token,
    Char,
    Off,
}

impl Default for InlineMode {
    fn default() -> Self {
        Self::Token
    }
}

/// 对齐的算法开关（来自会话规则，与界面无关）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlignOptions {
    pub mode: AlignMode,
    pub inline: InlineMode,
    pub ignore_case: bool,
    pub ignore_whitespace: bool,
    pub ignore_eol: bool,
    /// 两行能不能配成"改过"的相似度门槛（0..1000 Dice 分）。
    ///
    /// 默认 [`PAIR_MIN`]。**只有分块流式那条老路会把它设成 0**（它靠"每块都配出对"
    /// 来推进，配不出就截断到零行）；整篇这条路一律按默认值走。
    pub pair_min: u32,
}

impl Default for AlignOptions {
    fn default() -> Self {
        Self {
            mode: AlignMode::default(),
            inline: InlineMode::default(),
            ignore_case: false,
            ignore_whitespace: false,
            ignore_eol: false,
            pair_min: PAIR_MIN,
        }
    }
}

impl AlignOptions {
    /// 行内差异的开关（增量重判那边也调这一份，两处必须同口径）。
    pub fn inline_opts(self) -> InlineOpts {
        InlineOpts {
            ignore_case: self.ignore_case,
            ignore_whitespace: self.ignore_whitespace,
            per_char: matches!(self.inline, InlineMode::Char),
        }
    }
}

/// 一行的内容**从哪儿读**。
///
/// 地址说"是第几行"，来源说"这一行的当前字在文件里，还是在脏行区"：行内改过、
/// 标了删除的行，内容都在脏行区，但**地址不变**（还是 `f12`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Store {
    /// 原文件（干净行，连片读那一段）
    File,
    /// 脏行临时区（行内改过 / 标了删除 / 插入的行）
    Dirty,
}

/// 一行的**地址**：唯一，且不随撤销、重排、保存变化。
/// 插入行的锚：一条**原行**的地址（或"文件最开头"）。
///
/// 与 `RowAddr` 分开是因为语义不同：锚只能是原行（文件里真有的那一行），
/// 而 `RowAddr` 还可以是插入行自己。分开之后没有递归，`Copy` 也保得住。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Anchor {
    /// 锚在文件最开头（前面一条原行都没有）。
    Start,
    /// 块号 + 块内行号（0 起）。**整篇就是 `block = 1`**（2026-12-12 统一：
    /// 以前另有一个 `Whole(n)`，整篇与分块两套坐标，换起来到处双分支）。
    Blocked { block: u32, row: u32 },
}

impl Anchor {
    /// dump / 日志用：`f0` / `f12` / `b3:r7`。
    pub fn label(self) -> String {
        match self {
            Self::Start => "f0".to_string(),
            // 整篇（y = 1）仍打 `f{n}`：dump 与日志的版式不变，判据不用改。
            Self::Blocked { block: 1, row } => format!("f{}", row + 1),
            Self::Blocked { block, row } => format!("b{block}:r{row}"),
        }
    }

    /// 平移一个基数（逐块比较时把块内坐标换成全局坐标）。
    pub fn shift(self, base: u32) -> Self {
        match self {
            Self::Start => Self::Start,
            Self::Blocked { block, row } => Self::Blocked {
                block,
                row: row + base,
            },
        }
    }
}

/// **脏行来源**：对齐模块组装"编辑后的数据"时，编辑要问**视图层**要。
///
/// 三层里脏行表归视图+编辑器（用户能感知的那一层）；文件载入模块只有源文件原文，
/// **永远不含编辑**。所以这个接口不能挂在 `ChunkSource` 上——那等于问文件层要编辑，
/// 拿到的永远是空（2026-12-05 接错过一次）。
pub trait DirtySource {
    /// 按地址取"编辑后的内容"：`Some(Some(t))` 改成 `t`、`Some(None)` 删了、
    /// `None` 没动过（还取文件原文）。
    fn text_at(&self, addr: RowAddr) -> Option<Option<String>>;
    /// 这一块的插入行：`(锚 = 块内行号 0 起, 依次插入的文本)`。
    fn inserts_of(&self, block: u32) -> Vec<(u32, Vec<String>)>;

    /// 取**某个锚之后第 `idx` 条插入行**的文本（`idx` 0 起，就是 `insert_after` 的下标）。
    ///
    /// 对齐表里插入行只记 `SideRef::Dirty(idx)`——**锚和序数不在表里**，
    /// 锚由"这一格前面最近一条文件行"给出，序数就是这个 `idx`。
    fn insert_at(&self, anchor: (u32, u32), idx: usize) -> Option<String> {
        let _ = (anchor, idx);
        None
    }
}

/// 没有脏行（只读页 / 单测）：一律"没动过"。
pub struct NoDirty;

impl DirtySource for NoDirty {
    fn text_at(&self, _addr: RowAddr) -> Option<Option<String>> {
        None
    }
    fn inserts_of(&self, _block: u32) -> Vec<(u32, Vec<String>)> {
        Vec::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RowAddr {
    // 注意：**没有 `File(u32)`**（2026-12-01 合并）。整篇 = 一块，
    // 第 n 行就是 `Blocked { block: 1, row: n - 1 }`，用 `RowAddr::line(n)` 构造。
    // 两套坐标系（整篇 / 分块）曾经各占一个变体，导致 `shift`/`file_no` 到处双分支——
    // 8 MB 唯一指标之后，整篇就是"第一块"，没有第二种。
    /// **块号 + 块内行号（0 起）**——`x%-y-z`。**整篇就是 `block = 1`**。
    ///
    /// ⚠ 不变量（2026-12-12）：`block >= 1`。整篇页没有块表，但**坐标形态不换**
    /// ——整篇与分块用同一个变体、同一套换算，只是整篇的 `y` 恒为 1 且不显示。
    Blocked { block: u32, row: u32 },
    /// 插入行：锚在 `anchor` 那一行之后，同一锚点下的第 k 个（1 起）。
    ///
    /// `anchor = None` = 插在文件开头。
    /// **k 不重排**：撤销删掉 `f4_k1`，`f4_k2` 仍是 `f4_k2`——地址发出去就不变，
    /// 否则脏行区的键会跟着漂（那就退回"第 m 条"那种会乱的做法了）。
    Insert {
        /// 锚在**哪一条原行**之后。锚一定是一条原行（不会锚在另一条插入行上），
        /// 所以这里用 `Anchor` 而不是 `RowAddr`——不需要递归，也就还保得住 `Copy`。
        anchor: Anchor,
        k: u32,
    },
}

impl RowAddr {
    /// 整篇（= 第一块）的第 `n` 行，`n` **1 起**（与用户看的行号一致）。
    ///
    /// **块号从 1 起**（2026-12-12 统一）：整篇时 `block` 恒为 1，`y` 不显示。
    /// 以前这里是 0、分块路径是 1，同一个字段两套起算，`shift`/`file_no`/`loc`
    /// 到处要记得减一——这才是"结构上老要多调整"的根源。
    pub const fn line(n: u32) -> Self {
        Self::Blocked {
            block: 1,
            row: n.saturating_sub(1),
        }
    }

    /// 给用户看的行号：只有原文件行有号，插入行显示空。
    pub fn file_no(self) -> Option<u32> {
        match self {
            // 块内行号是 0 起，给用户看的号是 +1（与 `Row.file_no` 同源）。
            // 整篇 = 第一块，所以"整篇第 n 行"在这里同样得到 n。
            Self::Blocked { row, .. } => Some(row + 1),
            Self::Insert { .. } => None,
        }
    }

    /// dump / 日志用：`f12` / `f4_k1` / `f0_k2`。
    pub fn label(self) -> String {
        match self {
            // 整篇（block 0）仍打 `f{n}`：诊断日志和判据都在按这个格式读。
            // 整篇 = 第 1 块：给用户看的仍是 `f{n}`（y 不显示）。
            Self::Blocked { block: 1, row } => format!("f{}", row + 1),
            Self::Blocked { block, row } => format!("b{block}:r{row}"),
            Self::Insert { anchor, k } => format!("{}_k{k}", anchor.label()),
        }
    }
}

/// 对齐表一格里**一侧**的内容：从哪读、读哪一条。
///
/// `addr = None` = 这一侧没有这一行（缺行）。**两侧都空的那种格不存在**——
/// 两侧都没有内容，这一格本身就不该存在（2026-11-25 搭档定："不是删除这行的说法"）。
/// 空白行不算空：它内容为空但有地址，是真实的一行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellSide {
    pub from: Store,
    pub addr: Option<RowAddr>,
}

impl CellSide {
    /// 这一侧没有这一行。
    pub const NONE: Self = Self {
        from: Store::File,
        addr: None,
    };

    /// 干净行：文件第 `no` 行。
    pub const fn file(no: u32) -> Self {
        Self {
            from: Store::File,
            addr: Some(RowAddr::line(no)),
        }
    }

    /// 脏行区的某一条（行内改过 / 标删 / 插入）。
    pub const fn dirty(addr: RowAddr) -> Self {
        Self {
            from: Store::Dirty,
            addr: Some(addr),
        }
    }

    pub fn is_present(self) -> bool {
        self.addr.is_some()
    }

    pub fn file_no(self) -> Option<u32> {
        self.addr.and_then(RowAddr::file_no)
    }

    /// dump 用：`file#f12` / `dirty#f4_k1` / `-`。
    pub fn label(self) -> String {
        match self.addr {
            None => "-".to_string(),
            Some(a) => {
                let s = match self.from {
                    Store::File => "file",
                    Store::Dirty => "dirty",
                };
                format!("{s}#{}", a.label())
            }
        }
    }

    /// 平移一个基数（逐块比较时把块内地址换成全局地址）。
    pub fn shift(self, base: u32) -> Self {
        match self.addr {
            Some(RowAddr::Blocked { block, row }) => Self {
                from: self.from,
                addr: Some(RowAddr::Blocked {
                    block,
                    row: row + base,
                }),
            },
            Some(RowAddr::Insert { anchor, k }) => Self {
                from: self.from,
                addr: Some(RowAddr::Insert {
                    anchor: anchor.shift(base),
                    k,
                }),
            },
            None => self,
        }
    }
}

/// 对齐后的一行（视图模型）。
///
/// 只存**数值**（行号、行下标、区间），不存格式化好的字符串——
/// 十万行里每行拼一份 `String` 就是几十兆，而渲染时只需要可见的那几十行。
/// 这一侧的内容从哪取（2026-11-30 定：**来源与地址是一个值**）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideRef {
    /// 文本行表：`x%-y-z` 形式的行地址。
    Text(RowAddr),
    /// 脏行表：固定下标（只读阶段不会出现）。
    Dirty(u32),
}

impl SideRef {
    /// 从编辑器的 `CellSide` 过渡转换。
    ///
    /// 迁移留痕→阶段4：`from == Dirty` 现在也映射成 `Text(addr)`——编辑器行表按行号
    /// 仍取得到编辑后的内容；等脏行表建好，这里改成 `SideRef::Dirty(idx)`。
    pub fn from_cell(cell: CellSide) -> Option<Self> {
        cell.addr.map(Self::Text)
    }

    /// 诊断用的短标签。
    pub fn label(self) -> &'static str {
        match self {
            Self::Text(_) => "File",
            Self::Dirty(_) => "Dirty",
        }
    }

    /// 给用户看的行号（脏行没有）。
    pub fn file_no(self) -> Option<u32> {
        match self {
            Self::Text(addr) => addr.file_no(),
            Self::Dirty(_) => None,
        }
    }

    /// 平移块内编号（只对文本行地址有效）。
    pub fn shift(self, base: u32) -> Self {
        match self {
            Self::Text(RowAddr::Blocked { block, row }) => Self::Text(RowAddr::Blocked {
                block,
                row: row + base,
            }),
            other => other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlignRow {
    /// **0 栏**的内容从哪取（`None` = 这一栏没有这一行）。
    ///
    /// 叫 `a`/`b` 而**不叫 first/second**：视图/编辑器那边的 `first/second`
    /// 指的是"先传入的参数 / 后传入的参数"（按调用顺序），与"是哪一栏"是两件事，
    /// 同名会串。`a`/`b` 固定对应 **0 栏 / 1 栏**，与屏幕左右无关——用户交换
    /// 左右栏（`TextPanes::flip`）**不动这里**，改的只是显示顺序。
    pub a: Option<SideRef>,
    /// **1 栏**的内容从哪取。
    pub b: Option<SideRef>,
    pub kind: RowKind,
    // 注意：**没有**行内差异区间。它在**铺行时**算（`side_rows` 里对 `Changed` 行
    // 调一次 `inline::diff`）——用户改某行本来就要重算，没必要在对齐时再存一份。
    /// "不重要差异"：打开忽略空白后，去掉空白其实一样（只影响统计）。
    pub minor: bool,
    /// **是不是唯一匹配行**（两侧都只出现一次且配在一起；见上）。
    pub anchor: bool,
    // 注意：**没有**逐行 `coarse`。降级是**页级**的（重载后整表重算，逐行记必是同值），
    // 只留在 `AlignStats.coarse`。构建期的 `coarse` 参数仍控制"算不算行内差异"。
}

/// 计数快照（状态栏用）。
impl AlignGrid {
    /// 这张表在内存里占多少字节（**估算**：按结构体大小 × 条数 + 段表 + 计数）。
    ///
    /// 为什么要这个数：它是 10 GB 场景的真正大头（36 B/行 × 1.7 亿行 ≈ 6 GB），
    /// 而"块多大"、"视口要几行"对它没有影响。判据靠它守上限。
    pub fn bytes(&self) -> usize {
        self.rows.bytes()
            + self.groups.len() * std::mem::size_of::<(usize, usize)>()
            + std::mem::size_of::<AlignStats>()
            + std::mem::size_of::<Self>()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AlignStats {
    pub rows: usize,
    pub same: usize,
    pub changed: usize,
    /// 只有名字 0 那一栏有的行数。
    pub only0: usize,
    /// 只有名字 1 那一栏有的行数。
    pub only1: usize,
    /// 不重要差异行数（`minor`）。
    pub minor: usize,
    /// 差异段数。
    pub groups: usize,
    /// 是否发生了粗粒度降级。
    pub coarse: bool,
}

/// 对齐表在**某一侧**的样子——编辑器照它铺行。
///
/// 为什么不直接把 `AlignRow` 交给编辑器：`AlignRow` 存的是**两侧的下标**
/// （`Option<usize>`），编辑器要的是"我这一格该显示什么字、行号是几、哪几个字标红"。
/// 摊平在这一侧之后，缺行就是"没有行号、没有字"，编辑器不用再判断"对面有没有"。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideRow {
    /// 这一侧的文件行号（1 起）。`None` = 这一侧没有这一行（要画占位）。
    pub no: Option<u32>,
    /// 这一侧的文字（缺行时是空串）。
    pub text: String,
    pub kind: RowKind,
    /// 行内差异：**本侧文字上的字节区间**（`Span::slice` 直接可用）。
    pub spans: Vec<Span>,
    /// 不重要差异（忽略空白后其实一样）。
    pub minor: bool,
    /// 巨行段标记 `(head_cut, tail_cut)`。
    ///
    /// 只有分块页会有（一行比块还大，被切成多段）。**编辑靠它**：段中间按回车时，
    /// 不知道"这是半句"就会把半句当整行写回文件。
    pub seg: (bool, bool),
    /// 这一行的**显式坐标**（`None` = 这一侧没有这一行 / 来自脏行区）。
    ///
    /// 为什么不靠"行号 + 当前块"隐式推：对齐会产生缺行占位，行号不再连续；
    /// 一次又可能跨多块。隐式推在"一次只有一块、行号连续"时成立，对齐一来就埋雷。
    pub addr: Option<RowAddr>,
}

/// 对齐结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlignGrid {
    /// 对齐行的**紧凑编码**（2026-12-08 阶段 2.3）：1 B/行 + 每 256 行 checkpoint
    /// + 例外稀疏表。36 B/行 → ~1 B/行，10 GB 的表从 6.1 GB 落到 ~175 MB。
    ///
    /// 内部形状**只有 [`RowScript`] 知道**：读的人走 `row(i)` / `iter()` / `kind_at(i)`，
    /// 写的人走 `set_kind` / `set_side` / `set_sides`。
    rows: script::RowScript,
    pub stats: AlignStats,
    /// 每个差异段的 `[起, 止)` 行区间（导航"上一处 / 下一处"按它走）。
    pub groups: Vec<(usize, usize)>,
}

impl AlignGrid {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// 第 `i` 条对齐行（物化，O(256)）。`Copy`，传值不心疼。
    pub fn row(&self, i: usize) -> Option<AlignRow> {
        self.rows.get(i)
    }

    /// **某一栏的第 `z` 行（1 起）在对齐表里的下标**。
    ///
    /// 整篇地址是 `(1, z)`：地址栏输入 `z` 回车、"跳到第 N 行"都走这里。
    /// 表里每侧的行号**单调不减**（缺行不占号），所以线性扫到第一条 ≥ z 的有号行就是它；
    /// 1.7 亿行那种规模也不会天天跳，不做二分是对的（缺行会破坏二分的单调前提）。
    pub fn row_of_line(&self, side: usize, z: u32) -> Option<usize> {
        self.iter()
            .position(|r| {
                let cell = if side == 0 { r.a } else { r.b };
                cell.and_then(|s| s.file_no()).is_some_and(|n| n >= z)
            })
    }

    /// **这一侧有几个锚点、各在第几行**（升序，`z` 1 起）。
    ///
    /// 锚点字段就是对齐表里加的那个 `anchor`（两侧都只出现一次且配在一起的行）。
    /// 两个锚点之间自然成段——Myers 按它切段，**保存分段也从这里取**，
    /// 不再另存"段的起止"（2026-12-13 搭档口径）。
    pub fn anchor_zs(&self, side: usize) -> Vec<u32> {
        self.iter()
            .filter(|r| r.anchor)
            .filter_map(|r| {
                let cell = if side == 0 { r.a } else { r.b };
                cell.and_then(|s| s.file_no())
            })
            .collect()
    }

    /// 第 `i` 条的类型（**不解整行**，导航/对账的热点用它）。
    pub fn kind_at(&self, i: usize) -> Option<RowKind> {
        self.rows.kind_at(i)
    }

    /// 对齐行数。
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// 逐行迭代（物化）。
    pub fn iter(&self) -> impl Iterator<Item = AlignRow> + '_ {
        self.rows.iter()
    }

    /// 前 `end` 行的区间迭代（`pos` 找锚行那种"在范围内找第几个"用它）。
    pub fn iter_upto(&self, end: usize) -> impl Iterator<Item = AlignRow> + '_ {
        self.iter().take(end)
    }

    /// `[start, end)` 区间的迭代。**从 start 处起步**（不是从 0 跳过 start——
    /// 那样每调一次都要白走 start 行，铺行是热点，`skip` 会把 O(1) 变 O(start)）。
    pub fn iter_range(&self, start: usize, end: usize) -> impl Iterator<Item = AlignRow> + '_ {
        self.rows.iter_range(start, end)
    }

    /// 从 `end-1` 往回迭代（`nav_addr` 那种"往回找最近一条有行的"用它）。
    pub fn iter_rev(&self, end: usize) -> impl Iterator<Item = AlignRow> + '_ {
        let n = end.min(self.len());
        (0..n).rev().filter_map(move |i| self.rows.get(i))
    }

    /// 改第 `i` 条的**结论**（类型 + minor）。
    ///
    /// 这是"就地改一行"的**唯一入口**（2026-12-08 阶段 2.2）：换编码之后
    /// "第 i 行"不再是一个 36 B 的结构体，而是 1 B 操作码 + 稀疏例外；
    /// 只有这个函数需要知道怎么改一格，调用方继续按"改第 i 行"来想。
    pub fn set_kind(&mut self, i: usize, kind: RowKind, minor: bool) -> bool {
        self.rows.set_kind(i, kind, minor)
    }

    /// 重算统计与差异段（`set_kind`/`set_side` 只动行、不动账——改完由调用方收口）。
    ///
    /// 代价是扫全表（117 万行约 1~2 ms）。一次编辑用一次，不要每帧调。
    pub fn refresh_stats(&mut self) {
        crate::text::recompute_stats(self);
    }

    /// 改第 `i` 条**某一侧**的地址。`side` 是**名字**：`0` = 对齐表的第一侧。
    ///
    /// 只给"某一侧原来有行、现在变成缺行（或反过来）"这种就地修正用。
    pub fn set_side(&mut self, i: usize, side: usize, v: Option<SideRef>) -> bool {
        self.rows.set_side(i, side, v)
    }

    /// 同时改两侧地址（两栏重新取格子之后的一次性对齐）。
    pub fn set_sides(&mut self, i: usize, l: Option<SideRef>, r: Option<SideRef>) -> bool {
        self.rows.set_sides(i, l, r)
    }

    /// 从一堆行建表（统计与差异段先留空，建完再 `recompute_stats`）。
    pub fn from_rows(rows: Vec<AlignRow>) -> Self {
        Self {
            rows: script::RowScript::from_rows(&rows),
            stats: AlignStats::default(),
            groups: Vec::new(),
        }
    }

    /// 追加一批行（逐块补表用）。
    pub fn extend_rows(&mut self, rows: Vec<AlignRow>) {
        self.rows.extend(&rows);
    }

    /// 在第 `at` 条之前插入一批行。
    pub fn insert_rows(&mut self, at: usize, rows: Vec<AlignRow>) {
        self.rows.insert(at, rows);
    }

    /// 截断到前 `n` 行（"尾部还没读完"时把这一批退回去用）。
    pub fn truncate(&mut self, n: usize) {
        self.rows.truncate(n);
    }

    /// 消费掉这张表，把行全部物化出来（调用方要逐行改写后拼到别的表里）。
    pub fn into_rows(self) -> Vec<AlignRow> {
        self.iter().collect()
    }

    /// 整表替换（换场/重建时用）。
    pub fn set_rows(&mut self, rows: Vec<AlignRow>) {
        self.rows = script::RowScript::from_rows(&rows);
    }

    // ---------------------------------------------------------------- 行间编辑
    //
    // 行间编辑（插 / 删 / 拆）**只在这三个方法里改 `rows`**。
    //
    // 以前这三件事散在 `inline.rs` 里，各自 `rows.insert` / `rows.remove` 完就走，
    // 忘了重算 `stats` / `groups` 也看不出来——症状是状态栏计数不动、
    // F7 跳不到刚改出来的差异段。收进来的另一个好处：**不变量只有一处校验**。

    /// 在 `at` 位置插入若干格（`at == 0` 就是文件开头；越界夹到表尾）。
    ///
    /// 返回插入的第一格下标。
    pub fn insert_at(&mut self, at: usize, cells: Vec<AlignRow>) -> usize {
        let pos = at.min(self.len());
        self.rows.insert(pos, cells);
        super::recompute_stats(self);
        // **线上校验**（搭档 2026-12-06）：以前 `check_invariants` 只在单测里跑，
        // 线上不查——"两侧都空却不标 Blank"那种最危险的形状，得跑判据才看得见。
        // 三个插入动作都汇到这里，一处即可。
        debug_assert!(
            self.check_invariants().is_ok(),
            "insert_at 之后不变量不成立：{:?}",
            self.check_invariants()
        );
        pos
    }

    /// 在 `at` 之后插入若干格（只一侧有内容，另一侧补缺行由调用方给好）。
    ///
    /// 返回插入的第一格下标（`at` 落在末尾时就是表尾）。
    pub fn insert_after(&mut self, at: usize, cells: Vec<AlignRow>) -> usize {
        self.insert_at(at.saturating_add(1), cells)
    }

    /// **把某一侧那一格设成"没有这一行"**（段落被删/让位）。
    ///
    /// 只改表，不动行表：两栏的行是由页面铺的。**统计与差异段跟着重算**——
    /// 所以调用方不必再自己改 `stats`/`groups`（这正是"改表只走 `AlignGrid`"的理由）。
    pub fn clear_side(&mut self, at: usize, side: usize) {
        // `side` 是**栏自己报的名字**（0 / 1），不是屏幕左右：`left`/`right` 只是
        // `AlignRow` 里两个字段的名字（数据侧 0 就写在 `left` 里）。
        let left = side == 0;
        if let Some(mut r) = self.rows.get(at) {
            if left {
                r.a = None;
            } else {
                r.b = None;
            }
            r.kind = match (r.a.is_some(), r.b.is_some()) {
                (true, true) => r.kind,
                (true, false) => RowKind::Only0,
                (false, true) => RowKind::Only1,
                (false, false) => RowKind::Blank,
            };
            self.rows.set_kind(at, r.kind, r.minor);
            self.rows.set_side(at, side, None);
        }
        super::recompute_stats(self);
    }

    /// **插一个过渡行**（两侧都缺、`kind = Blank`，行间编辑事务内部用）。
    ///
    /// 它**不持久**：只活在一次事务里。分块页的对齐表将来若被 `invalidate_from`
    /// 重建，这一格会消失——这正是要的（那时过渡早已结束）。
    /// 事务结束前调用方必须把它填上或整行删掉（见 `inline::insert_blank_row_txn`）。
    pub fn insert_blank(&mut self, at: usize) -> usize {
        self.insert_at(
            at,
            vec![AlignRow { anchor: Default::default(),
                a: None,
                b: None,
                kind: RowKind::Blank,
                minor: false,
            }],
        )
    }

    /// 这一格是不是**过渡行**（两侧都缺、`Blank`）。
    pub fn is_blank(&self, at: usize) -> bool {
        self.rows
            .get(at)
            .map(|r| r.kind == RowKind::Blank)
            .unwrap_or(false)
    }

    /// **整段重铺**（局部重对齐的输出）。不是行间动作——它换的是"这一段的结论"，
    /// 行数与格子来源由调用方算好。
    ///
    /// 放在这里是为了同一个理由：**改 `rows` 只许走 `AlignGrid`**，
    /// 否则"重铺忘了重算 stats"这类错还会再长出来。
    pub fn replace_range(&mut self, range: std::ops::Range<usize>, cells: Vec<AlignRow>) {
        let s = range.start.min(self.len());
        let e = range.end.min(self.len()).max(s);
        self.rows.replace_range(s, e, cells);
        super::recompute_stats(self);
    }

    /// 删掉 `at` 这一格（整格移除；两侧都空的那种格子也走它）。
    pub fn delete(&mut self, at: usize) -> Option<AlignRow> {
        if at >= self.len() {
            return None;
        }
        let gone = self.rows.remove(at);
        super::recompute_stats(self);
        debug_assert!(
            self.check_invariants().is_ok(),
            "delete 之后不变量不成立：{:?}",
            self.check_invariants()
        );
        gone
    }

    /// 把 `at` 这一格拆成两格：原格留在原位（`head` 那半已由调用方写好），
    /// `tail` 紧跟其后。
    pub fn split(&mut self, at: usize, tail: AlignRow) -> bool {
        if at >= self.len() {
            return false;
        }
        self.rows.insert(at + 1, vec![tail]);
        super::recompute_stats(self);
        // 线上校验（与 `insert_at` / `delete` 同一条）：拆分最容易造出
        // "同一侧行号回头"——后半行的号必须比前半行大。
        debug_assert!(
            self.check_invariants().is_ok(),
            "split 之后不变量不成立：{:?}",
            self.check_invariants()
        );
        true
    }

    /// 三条不变量（行间编辑之后必须仍成立）。
    ///
    /// 1. **没有"两侧都空"的格子**：那种格子不占高度、界面上不存在，留着会让
    ///    统计报"差异 1 处"而屏幕上什么都没有（2026-11-25 搭档定）；
    /// 2. **同一侧的行号严格递增**：对齐表是"按文件顺序"的一张表，同一侧出现
    ///    回头的号，就说明有一格插错位置了——往下全错；
    /// 3. **每格至少一侧有内容**（与 1 同义，但分开报，便于定位是哪条被破坏）。
    ///
    /// 插入行（`RowAddr::Insert`）没有文件行号，跳过单调性检查。
    pub fn check_invariants(&self) -> Result<(), String> {
        // **按"文件顺序"比，不是按行号比**：分块页每块的第一行行号又从 1 起
        // （`file_no()` 就是 `row + 1`，与块无关），拿它比必然"回头"。
        // 所以键取 `(块, 行)`，整篇就是块 0。2026-12-07 线上校验第一次跑到分块页时发现。
        let mut last: [Option<(u32, u32)>; 2] = [None, None];
        for (i, r) in self.iter().enumerate() {
            if r.a.is_none() && r.b.is_none() && r.kind != RowKind::Blank {
                // **`Blank` 是唯一允许"两侧都空"的种类**：行间编辑的过渡行，
                // 只在事务内部存在；事务结束时它必须已被填上或整行删掉。
                return Err(format!("cell {i}: both sides empty without Blank kind"));
            }
            for (k, cell) in [r.a, r.b].into_iter().enumerate() {
                let Some(SideRef::Text(addr)) = cell else {
                    continue;
                };
                // 插入行没有文件位置，不参与单调性。
                let RowAddr::Blocked { block, row } = addr else {
                    continue;
                };
                let key = (block, row);
                if let Some(prev) = last[k] {
                    if key <= prev {
                        return Err(format!(
                            "cell {i} side {}: position goes backwards b{block}:r{row} <= b{}:r{}",
                            if k == 0 { "left" } else { "right" },
                            prev.0,
                            prev.1
                        ));
                    }
                }
                last[k] = Some(key);
            }
        }
        Ok(())
    }

    /// **覆盖审计**：每侧每个行号在表里出现了几次（P0 判据的底座）。
    ///
    /// 期望行数由调用方给（`n_left` / `n_right`）：对齐表只存地址，不知道原文有几行，
    /// 让它自己猜总数就等于把判据建立在实现上。只数**整篇（块 0）**的地址：
    /// 分块页每块行号又从 1 起，跨块"恰好一次"不是同一个问题。
    pub fn coverage(&self, n_left: usize, n_right: usize) -> Coverage {
        let rows: Vec<AlignRow> = self.iter().collect();
        coverage_in(&rows, 0, n_left, 0, n_right)
    }

    /// 把**块内编号**换成全局编号。逐块比较之后必须做，否则第二块的行号又从 1 开始。
    ///
    /// 三个 `base` 不是一回事，混用就会错位：
    ///
    /// - `left_base` / `right_base`：这一块之前，两侧各有多少行（换 `left` / `right` 与行号）；
    /// - `row_base`：这一块之前，**对齐后**有多少行（换 `groups` 的行下标）。
    ///
    /// 前两个通常不相等（两侧行数不同），第三个又和它们都不同——所以不能只传一个数。
    pub fn rebase(&mut self, left_base: usize, right_base: usize, row_base: usize) {
        for i in 0..self.len() {
            let Some(r) = self.rows.get(i) else { continue };
            self.rows.set_sides(
                i,
                r.a.map(|s| s.shift(left_base as u32)),
                r.b.map(|s| s.shift(right_base as u32)),
            );
        }
        for g in &mut self.groups {
            g.0 += row_base;
            g.1 += row_base;
        }
    }

    /// 连续"两侧都来自文本行表"的行区间——保存时可整块照抄原文件。
    ///
    /// 这就是"整块拷贝"的推导方式：不需要额外的块账，连续 `Text` 段就是可拷贝的区间。
    pub fn text_runs(&self) -> Vec<std::ops::Range<usize>> {
        let mut out = Vec::new();
        let mut start: Option<usize> = None;
        for (i, r) in self.iter().enumerate() {
            let pure_text = matches!(r.a, Some(SideRef::Text(_)))
                && matches!(r.b, Some(SideRef::Text(_)));
            match (pure_text, start) {
                (true, None) => start = Some(i),
                (false, Some(s)) => {
                    out.push(s..i);
                    start = None;
                }
                _ => {}
            }
        }
        if let Some(s) = start {
            out.push(s..self.len());
        }
        out
    }

    /// 摊成**某一侧**的行表（编辑器照它一行一行铺）。
    ///
    /// `lines` 必须是这一侧**原始**的行表（`AlignRow` 里的下标就指向它）。
    /// 缺行那一侧给 `no = None`、`text` 空串——**不给空行**（空行会被当成"文件里
    /// 有一行空的"，保存时就多写一行）。
    pub fn side_rows(
        &self,
        side: usize,
        lines: &[Line],
        other: &[Line],
        opt: &AlignOptions,
    ) -> Vec<SideRow> {
        self.side_rows_range(side, 0..self.len(), lines, other, opt)
    }

    /// **只摊区间 `range` 内的行**——视图只看得见一屏，没必要把整张表复制成 `String`。
    ///
    /// 17 万行的对齐表整表摊一次，就是 17 万份 `String`；而屏幕通常只容得下几十到几千行。
    /// 分块页尤其不能整表摊：内存、分配次数都会失控。
    pub fn side_rows_range(
        &self,
        side: usize,
        range: std::ops::Range<usize>,
        lines: &[Line],
        other: &[Line],
        opt: &AlignOptions,
    ) -> Vec<SideRow> {
        // 整篇模式：行号 − 1 就是行表下标。
        let by_index = |r: Option<SideRef>, src: &[Line]| -> String {
            r.and_then(|s| s.file_no())
                .and_then(|n| src.get((n as usize).saturating_sub(1)))
                .map(|l| l.text.clone())
                .unwrap_or_default()
        };
        // `lines` 是**本栏**、`other` 是另一栏；两个闭包要的是"0 栏 / 1 栏"。
        // `side == 1` 时本栏是 1 栏，所以 0 栏的文本要从 `other` 取。
        let is0 = side == 0;
        let (src0, src1) = if is0 { (lines, other) } else { (other, lines) };
        self.side_rows_range_with(
            side,
            range,
            |_i, r| by_index(r, src0),
            |_i, r| by_index(r, src1),
            opt,
        )
    }

    /// 摊平，**文本由调用方按地址取**。
    ///
    /// 分块页必须走这条：行号是**块内**行号，"行号 − 1 当下标"在分块下不成立
    /// （第 2 块的 0 号行在行表里是第 17 万条）。调用方按 `SideRef` 里的
    /// `(块号, 行号)` 去载入模块取文本。
    /// `text0` / `text1` 现在收 **`(第几条对齐行, 这一栏的引用)`**：
    /// 插入行（`Dirty(idx)`）要靠"第几条"去认锚（前一条文件行），
    /// 光给引用认不出来——锚和序数都只在脏行表里。
    ///
    /// ⚠ 两个闭包是**按名字**（0 栏 / 1 栏）给的，不是"本侧 / 对侧"：
    /// 谁左谁右是显示层的事，这里不掺和。
    pub fn side_rows_range_with<L, R>(
        &self,
        side: usize,
        range: std::ops::Range<usize>,
        text0: L,
        text1: R,
        opt: &AlignOptions,
    ) -> Vec<SideRow>
    where
        L: Fn(usize, Option<SideRef>) -> String,
        R: Fn(usize, Option<SideRef>) -> String,
    {
        // `side` 是**名字**（0 = 对齐表的第一侧）；下面几句只关心"是不是第一侧"。
        let left = side == 0;
        let inline_on = !matches!(opt.inline, InlineMode::Off);
        let iopt = opt.inline_opts();
        let lo = range.start.min(self.len());
        let hi = range.end.min(self.len());
        self.rows
            .iter_upto(hi)
            .skip(lo)
            .enumerate()
            .map(|(k, r)| {
                let i = lo + k;
                let (sr, _) = if left { (r.a, ()) } else { (r.b, ()) };
                // 行内差异在这里现算：`Changed` 行才需要，别的行给空。
                let spans = if r.kind == RowKind::Changed && inline_on {
                    // 行内差异要按**名字**取文本：先固定成 `(0 栏, 1 栏)` 再交给
                    // 中立的 `inline::diff`，它不知道谁是左谁是右；安回去时按同一顺序取。
                    // （早期按"本侧/对侧"取，`side == 1` 时两组区间会配反——踩过。）
                    let t0 = text0(i, r.a);
                    let t1 = text1(i, r.b);
                    let (sp0, sp1) = inline::diff(&t0, &t1, &iopt);
                    if left { sp0 } else { sp1 }
                } else {
                    Vec::new()
                };
                let (no, text) = match sr {
                    None => (None, String::new()),
                    // 文本由调用方按地址取（整篇查行表 / 分块查载入模块）。
                    Some(SideRef::Text(addr)) => {
                        let no = addr.file_no();
                        let text = if left { text0(i, sr) } else { text1(i, sr) };
                        (no, text)
                    }
                    // 插入行：没有文件行号，文本按"锚 + 序号"问脏行表——
                    // 锚和序号都由调用方（`visible_rows`）从上下文解出来。
                    Some(SideRef::Dirty(_)) => {
                        let text = if left { text0(i, sr) } else { text1(i, sr) };
                        (None, text)
                    }
                };
                SideRow {
                    no,
                    text,
                    kind: r.kind,
                    spans: spans.clone(),
                    minor: r.minor,
                    // 段信息不在对齐表里（`AlignRow` 只有地址与结论）；
                    // 分块页由 `visible_rows` 事后按地址填。
                    seg: (false, false),
                    // **显式坐标**：直接从对齐行上取，不靠"行号 + 当前块"推。
                    addr: sr.and_then(|s| match s {
                        SideRef::Text(a) => Some(a),
                        SideRef::Dirty(_) => None,
                    }),
                }
            })
            .collect()
    }

    /// 导航条要的东西：每个差异段的 `(起行, 止行, 类别)`。
    ///
    /// 类别照 B 仓缩略图的口径：
    /// - `0` = 段里有**改过**的行（两列都画：它两侧都动了）；
    /// - `1` = 段里只有**左侧有**的行（只画左列）；
    /// - `2` = 段里只有**右侧有**的行（只画右列）。
    ///
    /// 为什么按段汇总而不是逐行给：一条 100 MB 的文件上百万个差异行，
    /// 逐行画导航条等于每帧画上百万个矩形。段是"改动的块"，通常只有几十个。
    /// **一段该画哪一类**：0 = 有改动（按"两侧都动"画，比"仅一侧"更醒目）、
    /// 1 = 仅左、2 = 仅右。整篇与分块共用这一处判定。
    pub fn band_cls<'a>(kinds: impl Iterator<Item = RowKind>) -> u8 {
        let (mut c, mut l, mut r) = (false, false, false);
        for k in kinds {
            match k {
                RowKind::Changed => c = true,
                RowKind::Only0 => l = true,
                RowKind::Only1 => r = true,
                RowKind::Blank | RowKind::Same => {}
            }
        }
        if c {
            0
        } else if l {
            1
        } else if r {
            2
        } else {
            0
        }
    }

    pub fn band_kinds(&self) -> Vec<(usize, usize, u8)> {
        // 段内分类走 `band_cls` 一处实现（分块页也调它）。
        self.groups
            .iter()
            .map(|(start, end)| {
                let mut has_changed = false;
                let mut has_left = false;
                let mut has_right = false;
                for r in self.rows.iter_upto(*end).skip(*start) {
                    match r.kind {
                        RowKind::Changed => has_changed = true,
                        RowKind::Only0 => has_left = true,
                        RowKind::Only1 => has_right = true,
                        RowKind::Blank | RowKind::Same => {}
                    }
                }
                // 有改动就按"两侧都动"画——它比"仅一侧"更能提醒用户"这里是替换"。
                let cls = if has_changed {
                    0
                } else if has_left {
                    1
                } else if has_right {
                    2
                } else {
                    0
                };
                (*start, *end, cls)
            })
            .collect()
    }

    /// 第 n 个差异段的首行（0 起）。`n` 从 0 开始，越界返回 `None`。
    pub fn group_start(&self, n: usize) -> Option<usize> {
        self.groups.get(n).map(|(s, _)| *s)
    }

    /// 从某一行往后找下一个差异段的首行（不含当前行）。
    pub fn next_group_from(&self, row: usize) -> Option<usize> {
        self.groups
            .iter()
            .map(|(s, _)| *s)
            .find(|s| *s > row)
            .or_else(|| self.groups.first().map(|(s, _)| *s))
    }

    /// 从某一行往前找上一个差异段的首行。
    pub fn prev_group_from(&self, row: usize) -> Option<usize> {
        self.groups
            .iter()
            .map(|(s, _)| *s)
            .filter(|s| *s < row)
            .next_back()
            .or_else(|| self.groups.last().map(|(s, _)| *s))
    }

    /// 从某一行往**前 / 后**走一段，返 `(段序号, 段首行, 是否绕回)`；没有段时 `None`。
    ///
    /// 与 `next_group_from` / `prev_group_from` 的区别：那两个只给行号，而界面还要
    /// **段序号**（导航条要把"当前这一段"标出来）；绕回也单列一位（到末尾再按要说明一句，
    /// 不然用户以为跳错了）。
    ///
    /// 口径与那两个一致：**不含当前行**。所以"停在段首再按一次"会走到下一段，
    /// 而不是原地不动——那正是 F7 该有的样子。
    pub fn step_group_from(&self, row: usize, forward: bool) -> Option<(usize, usize, bool)> {
        let n = self.groups.len();
        if n == 0 {
            return None;
        }
        if forward {
            match self.groups.iter().position(|(s, _)| *s > row) {
                Some(i) => Some((i, self.groups[i].0, false)),
                None => Some((0, self.groups[0].0, true)),
            }
        } else {
            match self.groups.iter().rposition(|(s, _)| *s < row) {
                Some(i) => Some((i, self.groups[i].0, false)),
                // 已经到（或过了）第一段：绕到末尾那一段。
                None => Some((n - 1, self.groups[n - 1].0, true)),
            }
        }
    }
}

/// 覆盖审计的结果：**每侧每个行号恰好出现一次**才算 `is_exact()`。
///
/// 这是 P0 的证据形式："左少 6 行、右少 6 行"就是 `missing` 各 6 条。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Coverage {
    /// 没在表里出现的行号（1 起）。
    pub missing: [Vec<u32>; 2],
    /// 出现不止一次的行号（同一行被配了两次，行号就靠不住了）。
    pub dup: [Vec<u32>; 2],
}

impl Coverage {
    /// 两侧都恰好一次。
    pub fn is_exact(&self) -> bool {
        self.missing.iter().chain(self.dup.iter()).all(|v| v.is_empty())
    }

    /// dump / 测试输出用的一行摘要。
    pub fn summary(&self) -> String {
        format!(
            "left missing {:?} dup {:?}; right missing {:?} dup {:?}",
            self.missing[0], self.dup[0], self.missing[1], self.dup[1]
        )
    }
}

/// 数一段对齐行覆盖了 `[l0,l1)` / `[r0,r1)` 里的哪些行号，每行出现了几次。
fn coverage_in(rows: &[AlignRow], l0: usize, l1: usize, r0: usize, r1: usize) -> Coverage {
    let mut seen = [vec![0u32; l1 - l0], vec![0u32; r1 - r0]];
    let mut cov = Coverage::default();
    for r in rows {
        for (k, cell) in [r.a, r.b].into_iter().enumerate() {
            let Some(SideRef::Text(RowAddr::Blocked { block: 1, row })) = cell else {
                continue;
            };
            let i = row as usize;
            let (base, end, seen) = if k == 0 {
                (l0, l1, &mut seen[0])
            } else {
                (r0, r1, &mut seen[1])
            };
            if i < base || i >= end {
                // 落在区间外：那本身就是错（配到别段去了），按"重复"记一次能看见。
                cov.dup[k].push(i as u32 + 1);
                continue;
            }
            seen[i - base] += 1;
        }
    }
    for k in 0..2 {
        let (base, seen) = if k == 0 { (l0, &seen[0]) } else { (r0, &seen[1]) };
        for (i, c) in seen.iter().enumerate() {
            match c {
                0 => cov.missing[k].push((base + i) as u32 + 1),
                1 => {}
                _ => cov.dup[k].push((base + i) as u32 + 1),
            }
        }
    }
    cov
}

/// 对齐审计的开关（`PC_ALIGN_AUDIT=1`）。**探针**：跑一次环境变量，之后不再问。
fn audit_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("PC_ALIGN_AUDIT").is_some())
}

/// 追踪表的内存上限（`isize` 个数）。8M × 8B = 64MB。
///
/// 超过就不做 Myers，直接粗粒度。**这是"不炸"的唯一保证**：
/// 全不同的两个一万行文件，D = 20000，光是每一步存一份 `v` 就要几个 G。
const MAX_TRACE_CELLS: usize = 8_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Eq,
    Del,
    Ins,
}

/// 对齐两侧，**不留上下文**（整篇模式用；增量/跨块请用 [`align_slice`]）。
pub fn align(left: &[Line], right: &[Line], opt: &AlignOptions) -> AlignGrid {
    let lk = keys(left, opt);
    let rk = keys(right, opt);

    if matches!(opt.mode, AlignMode::Strict) {
        let mut grid = strict_rows(left, right, opt, &lk, &rk);
        let mut rows: Vec<AlignRow> = grid.iter().collect();
        mark_unique_anchors(&mut rows, &lk, &rk);
        grid = finish(rows, false);
        return grid;
    }

    // **量口径用**：`PC_PAIR_MIN=200|300|450` 临时压一档门槛（不设就用规则的默认）。
    // 它只影响"配对判断"，不改产品默认；用来量"拆得更狠要付多少行"。
    let opt = &match std::env::var("PC_PAIR_MIN").ok().and_then(|v| v.parse::<u32>().ok()) {
        Some(v) => AlignOptions { pair_min: v, ..*opt },
        None => *opt,
    };
    let mut rows = Vec::with_capacity(left.len().max(right.len()));
    let mut coarse_any = false;

    // 公共前后缀先掐掉：这是最省的一步，真实文件九成的行都在这里。
    let mut p = 0usize;
    while p < lk.len() && p < rk.len() && lk[p] == rk[p] {
        rows.push(same_row(left, right, p, p));
        p += 1;
    }
    let mut ls = left.len();
    let mut rs = right.len();
    while ls > p && rs > p && lk[ls - 1] == rk[rs - 1] {
        ls -= 1;
        rs -= 1;
    }

    // 中段：**先按锚点切段，段内再走 Myers**；没锚点就退回"整段 Myers"。
    //
    // 为什么必须切（2026-12-08 实测）：Myers 的预算按 `MAX_TRACE_CELLS/(2n+1)` 算，
    // 30 万行时只够约 13 处编辑——第 20 处就退粗粒度，整段变成"左独有 + 右独有"，
    // `changed` 直接归零。切段后每段只剩几行，编辑数不再受全局规模限制。
    let mut mid = MidCtx {
        left,
        right,
        lk: &lk,
        rk: &rk,
        opt,
        coarse: &mut coarse_any,
    };
    mid.region(&mut rows, p, ls, p, rs);

    // 尾部的公共部分。
    let mut i = ls;
    let mut j = rs;
    while i < left.len() && j < right.len() {
        rows.push(same_row(left, right, i, j));
        i += 1;
        j += 1;
    }
    // 探针：整表覆盖。红了就往上翻 `ALIGN_AUDIT 段` 那几行，最内层那个区间就是出事的一层。
    if audit_on() {
        let cov = coverage_in(&rows, 0, left.len(), 0, right.len());
        if !cov.is_exact() {
            eprintln!("ALIGN_AUDIT table: {}", cov.summary());
        }
    }
    mark_unique_anchors(&mut rows, &lk, &rk);
    return finish(rows, coarse_any);
}

/// 标出本表**第一个 / 最后一个唯一匹配行**（两侧都只出现一次、且配在一起）。
///
/// 用途（搭档 2026-12-12）：分块比较时，每块拼接处要"把前一块的尾、后一块的头
/// 叠一段再比"，叠的落点不能猜——拿这块的第一个 / 最后一个唯一匹配行当锚。
/// 整篇比较时标着也有用：那是这一对文件最可靠的骨架。
///
/// 只认 `Same` 行：唯一性说的是"这一行的内容在两侧各只出现一次"，
/// 而那两行还必须真的配在一起，否则它不是锚点、只是一行独有。
fn mark_unique_anchors(rows: &mut [AlignRow], lk: &[u64], rk: &[u64]) {
    use std::collections::HashMap;
    let mut cl: HashMap<u64, u32> = HashMap::with_capacity(lk.len());
    for k in lk {
        *cl.entry(*k).or_insert(0) += 1;
    }
    let mut cr: HashMap<u64, u32> = HashMap::with_capacity(rk.len());
    for k in rk {
        *cr.entry(*k).or_insert(0) += 1;
    }
    for r in rows.iter_mut() {
        r.anchor = false;
        if r.kind != RowKind::Same {
            continue;
        }
        let (Some(ia), Some(ib)) = (
            r.a.and_then(|x| x.file_no()),
            r.b.and_then(|x| x.file_no()),
        ) else {
            continue;
        };
        let (ka, kb) = (lk.get(ia as usize - 1), rk.get(ib as usize - 1));
        r.anchor = ka
            .zip(kb)
            .is_some_and(|(x, y)| x == y && cl[x] == 1 && cr[y] == 1);
    }
}

/// 中段对齐的上下文（把"整段 Myers"与"锚点切段"放在同一份借用里）。
struct MidCtx<'a> {
    left: &'a [Line],
    right: &'a [Line],
    lk: &'a [u64],
    rk: &'a [u64],
    opt: &'a AlignOptions,
    coarse: &'a mut bool,
}

impl MidCtx<'_> {
    /// 对齐 `[l0,l1) × [r0,r1)` 这一段，并在 `PC_ALIGN_AUDIT` 打开时审计
    /// "这一段产出的行是不是把两侧每行恰好用了一次"。
    ///
    /// 为什么审计放在**每一次递归**上：丢行只发生在其中一层（配对 / 收尾 / 合并），
    /// 外层只能看出"总数少了"，看不出少在哪一层；内层能报出**刚好丢行的那对小区间**。
    fn region(&mut self, rows: &mut Vec<AlignRow>, l0: usize, l1: usize, r0: usize, r1: usize) {
        let mark = rows.len();
        self.region_inner(rows, l0, l1, r0, r1);
        if audit_on() {
            let cov = coverage_in(&rows[mark..], l0, l1, r0, r1);
            if !cov.is_exact() {
                eprintln!(
                    "ALIGN_AUDIT region l[{l0},{l1}) r[{r0},{r1}) rows={}: {}",
                    rows.len() - mark,
                    cov.summary()
                );
            }
        }
    }

    fn region_inner(
        &mut self,
        rows: &mut Vec<AlignRow>,
        l0: usize,
        l1: usize,
        r0: usize,
        r1: usize,
    ) {
        if l1 <= l0 && r1 <= r0 {
            return;
        }
        if l1 <= l0 || r1 <= r0 {
            // 一侧空：整段成"删"或"增"（走 emit_block 的配对规则）
            let dels: Vec<usize> = (l0..l1).collect();
            let inss: Vec<usize> = (r0..r1).collect();
            emit_block(rows, self.left, self.right, &dels, &inss, self.opt, false, self.opt.pair_min);
            return;
        }
        // 段内先掐公共前后缀（切段之后这一步很值：段首段尾常常还是同文）
        let mut a = l0;
        let mut b = r0;
        while a < l1 && b < r1 && self.lk[a] == self.rk[b] {
            rows.push(same_row(self.left, self.right, a, b));
            a += 1;
            b += 1;
        }
        let mut la = l1;
        let mut rb = r1;
        while la > a && rb > b && self.lk[la - 1] == self.rk[rb - 1] {
            la -= 1;
            rb -= 1;
        }
        // ---- 中段 ----
        //
        // 两侧都还有剩余才谈"配对"；只剩一侧的全是独有行（`emit_block` 里没有另一侧，
        // 自然一条条落成 `LeftOnly` / `RightOnly`）。
        if a < la && b < rb {
            // 锚点：两侧都只出现一次的行（按左侧顺序，右侧递增过滤）
            let anchors = find_anchors(self.lk, a, la, self.rk, b, rb);
            if anchors.is_empty() {
                self.segment(rows, a, la, b, rb);
            } else {
                let (mut il, mut ir) = (a, b);
                for (al, ar) in anchors {
                    self.region(rows, il, al, ir, ar);
                    rows.push(same_row(self.left, self.right, al, ar));
                    il = al + 1;
                    ir = ar + 1;
                }
                self.region(rows, il, la, ir, rb);
            }
        } else {
            let dels: Vec<usize> = (a..la).collect();
            let inss: Vec<usize> = (b..rb).collect();
            if !dels.is_empty() || !inss.is_empty() {
                emit_block(rows, self.left, self.right, &dels, &inss, self.opt, false, self.opt.pair_min);
            }
        }
        // ---- 收尾：掐掉的公共后缀**必须补回表** ----
        //
        // 2026-12-11 修（P0）：这三行原来只写在"掐完没了"那条分支里，于是走锚点切段
        // 或 Myers 的路**整段后缀没人写**——两侧同文、又当不了锚点（`</div>`、`<DL>`
        // 这种重复行）、正好压在区间尾部的行就静默蒸发了（405/1029 那对各少 6 行）。
        // 后缀两侧同文，长度必然相等（上面那个 while 是同步递减的），`.min` 只是防御。
        debug_assert_eq!(l1 - la, r1 - rb, "公共后缀两侧必须一样长");
        for k in 0..(l1 - la).min(r1 - rb) {
            rows.push(same_row(self.left, self.right, la + k, rb + k));
        }
    }

    /// 段内对齐：走 Myers；超预算就整段退粗粒度（与原来一致）。
    fn segment(&mut self, rows: &mut Vec<AlignRow>, l0: usize, l1: usize, r0: usize, r1: usize) {
        let mid_l = &self.lk[l0..l1];
        let mid_r = &self.rk[r0..r1];
        match myers(mid_l, mid_r) {
            Some(script) => {
                let mut i = 0usize;
                let mut j = 0usize;
                let mut k = 0usize;
                while k < script.len() {
                    match script[k].0 {
                        Op::Eq => {
                            rows.push(same_row(self.left, self.right, l0 + i, r0 + j));
                            i += 1;
                            j += 1;
                            k += 1;
                        }
                        _ => {
                            // 收集一个改动块：连续的 Del / Ins。
                            let mut dels = Vec::new();
                            let mut inss = Vec::new();
                            while k < script.len() && script[k].0 != Op::Eq {
                                match script[k].0 {
                                    Op::Del => {
                                        dels.push(l0 + i);
                                        i += 1;
                                    }
                                    Op::Ins => {
                                        inss.push(r0 + j);
                                        j += 1;
                                    }
                                    Op::Eq => unreachable!(),
                                }
                                k += 1;
                            }
                            emit_block(rows, self.left, self.right, &dels, &inss, self.opt, false, self.opt.pair_min);
                        }
                    }
                }
            }
            None => {
                *self.coarse = true;
                let dels: Vec<usize> = (l0..l1).collect();
                let inss: Vec<usize> = (r0..r1).collect();
                emit_block(rows, self.left, self.right, &dels, &inss, self.opt, true, self.opt.pair_min);
            }
        }
    }
}

/// **锚点**：两侧都只出现一次的行（patience diff 的核心），按左侧顺序、右侧递增。
///
/// 为什么只认"只出现一次"：出现多次的行（空行、`</div>`）配哪一处都说得通，
/// 拿它当锚点会把交叉的段落硬掰成同一段。唯一行没有这个歧义。
fn find_anchors(
    lk: &[u64],
    l0: usize,
    l1: usize,
    rk: &[u64],
    r0: usize,
    r1: usize,
) -> Vec<(usize, usize)> {
    use std::collections::HashMap;
    if l1 <= l0 || r1 <= r0 {
        return Vec::new();
    }
    // 两侧各建一张频次表（区间内）。
    let mut cl: HashMap<u64, u32> = HashMap::new();
    let mut posl: HashMap<u64, Vec<usize>> = HashMap::new();
    for i in l0..l1 {
        *cl.entry(lk[i]).or_insert(0) += 1;
        posl.entry(lk[i]).or_default().push(i);
    }
    let mut cr: HashMap<u64, u32> = HashMap::new();
    let mut posr: HashMap<u64, Vec<usize>> = HashMap::new();
    for j in r0..r1 {
        *cr.entry(rk[j]).or_insert(0) += 1;
        posr.entry(rk[j]).or_default().push(j);
    }

    // **histogram 的做法**（git 2012 年起的默认，Bram Cohen / JGit）：
    // 不只认"两侧各出现一次"的行——那在没有唯一行的文件（满屏 `<div>`、日志）里
    // 会退化成整段 Myers。这里取**本区间里出现频次最低的那一档**当锚点：
    //
    // 1. 只看两侧都有的键，按左侧频次排序，最低频次记作 `t0`；
    // 2. `t0` 这一档全拿进来，同名行两侧按顺序一一对上；
    // 3. 让最长递增子序列挑出不交叉的一串（crossing 的一律丢）；
    // 4. 一个都没挑出来（说明全在交叉）→ 频次放宽 `t0*2`、`t0*4`……到 8 倍为止。
    //
    // 还有一条护栏：某个键占了这个区间一半以上的行时不当锚（`count*2 > len`）——
    // 那种"满段都是同一行"的区间配哪一处都说得通，硬配出来只会把段切碎。
    let len_l = (l1 - l0) as u32;
    let len_r = (r1 - r0) as u32;
    let mut shared: Vec<(u32, u32)> = cl
        .iter()
        .filter_map(|(k, n)| cr.get(k).map(|m| (*n, *m)))
        .filter(|(n, m)| *n * 2 <= len_l && *m * 2 <= len_r)
        .collect();
    shared.sort_unstable();
    let Some(&(t0, _)) = shared.first() else {
        return Vec::new();
    };
    let mut t = t0;
    for _ in 0..4 {
        let mut cand: Vec<(usize, usize)> = Vec::new();
        for (k, n) in &cl {
            if *n > t {
                continue;
            }
            let (Some(m), Some(rs)) = (cr.get(k), posr.get(k)) else {
                continue;
            };
            if *m > t {
                continue;
            }
            for (x, y) in posl[k].iter().zip(rs.iter()) {
                cand.push((*x, *y));
            }
        }
        if !cand.is_empty() {
            if let Some(out) = lis_by_right(&cand) {
                if !out.is_empty() {
                    return out;
                }
            }
        }
        t = t.saturating_mul(2).max(t + 1);
    }
    Vec::new()
}

/// 按右侧下标取**最长递增子序列**（不交叉的那一串），返回配对本身。
///
/// 输入不必有序：排序后计算，结果按左侧顺序返回。
fn lis_by_right(cand: &[(usize, usize)]) -> Option<Vec<(usize, usize)>> {
    let mut v: Vec<(usize, usize)> = cand.to_vec();
    v.sort_unstable();
    v.dedup();
    let mut tails: Vec<usize> = Vec::new();
    let mut prev: Vec<Option<usize>> = vec![None; v.len()];
    for idx in 0..v.len() {
        let r = v[idx].1;
        let pos = tails.partition_point(|&t| v[t].1 < r);
        if pos > 0 {
            prev[idx] = Some(tails[pos - 1]);
        }
        if pos == tails.len() {
            tails.push(idx);
        } else {
            tails[pos] = idx;
        }
    }
    let mut out = Vec::with_capacity(tails.len());
    let mut cur = tails.last().copied();
    while let Some(i) = cur {
        out.push(v[i]);
        cur = prev[i];
    }
    out.reverse();
    Some(out)
}

/// **唯一的对齐入口**：批量（整篇/换块）与增量（编辑后窗口重算）都走它。
///
/// `lead` = 上下文行数（两侧各留这么多行当"前文"，只影响配对、**不进结果**）。
/// 整篇传 `0`；跨块/增量传 `OVERLAP_ROWS`（512，见施工计划「对齐上下文」）。
///
/// 为什么要有上下文：对齐是**在序列上做的最优化**，窗口左边界上那一行单看没有
/// 最优解（硬把它配成"改了"是最常见的错）。给它一段前文，边界处的配对才有依据；
/// 提交时再把前文丢掉——它是别人的正文，重复提交会让行表里出现两份。
pub fn align_slice(left: &[Line], right: &[Line], lead: usize) -> AlignGrid {
    align_slice_with(left, right, lead, &AlignOptions::default())
}

/// 同 [`align_slice`]，但带上算法开关（忽略大小写 / 空白 / 行尾、严格模式）。
///
/// 开关来自**会话规则**，与界面无关；`lead` 与开关正交，所以两个参数都留着。
pub fn align_slice_with(
    left: &[Line],
    right: &[Line],
    lead: usize,
    opt: &AlignOptions,
) -> AlignGrid {
    let rows = align(left, right, opt);
    if lead == 0 {
        return rows;
    }
    trim_lead(rows, lead)
}

/// 丢掉"还没跨过上下文"的对齐行，剩下的下标与行号整体减 `lead`。
///
/// 切点 = 第一个**两侧都已越过** `lead` 的对齐行。缺行那一侧没有下标，不能当切点：
/// 拿它切的话，会把"左侧第 600 行、右侧还停在第 3 行"那种累积错位切开，
/// 后半段的行号全都偏。
///
/// 一段都找不出来（全部落在上下文里）→ 空结果：调用方拿到空表就当"这一段没得比"，
/// 不该把上下文当正文提交。
fn trim_lead(rows: AlignGrid, lead: usize) -> AlignGrid {
    let cut = rows
        .rows
        .iter()
        .position(|r| matches!((r.a, r.b), (Some(a), Some(b))
            if a.file_no().unwrap_or(0) as usize > lead
                && b.file_no().unwrap_or(0) as usize > lead));
    let Some(cut) = cut else {
        return AlignGrid::default();
    };
    let coarse = rows.stats.coarse;
    let mut kept = rows.into_rows();
    kept.drain(..cut);
    for _r in &mut kept {
        // 地址是**文件位置**，裁掉上下文不改变它——不用减任何东西。
    }
    // 统计与差异段要**按裁完的行重算**：`groups` 是行下标，照着旧值减会指向别处。
    finish(kept, coarse)
}

fn same_row(left: &[Line], right: &[Line], i: usize, j: usize) -> AlignRow {
    let _ = (left, right);
    AlignRow { anchor: Default::default(),
        a: Some(SideRef::Text(RowAddr::line(i as u32 + 1))),
        b: Some(SideRef::Text(RowAddr::line(j as u32 + 1))),
        kind: RowKind::Same,
        minor: false,
    }
}

/// 只有一侧有这一行。`side` 是**名字**：`0` = 第一侧。
fn only_row(side: usize, idx: usize, kind: RowKind) -> AlignRow {
    AlignRow { anchor: Default::default(),
        a: if side == 0 {
            Some(SideRef::Text(RowAddr::line(idx as u32 + 1)))
        } else {
            None
        },
        b: if side == 0 {
            None
        } else {
            Some(SideRef::Text(RowAddr::line(idx as u32 + 1)))
        },
        kind,
        minor: false,
    }
}

/// 位置对齐：第 N 行对第 N 行。
fn strict_rows(
    left: &[Line],
    right: &[Line],
    opt: &AlignOptions,
    lk: &[u64],
    rk: &[u64],
) -> AlignGrid {
    let mut rows = Vec::with_capacity(left.len().max(right.len()));
    let n = left.len().max(right.len());
    for i in 0..n {
        match (i < left.len(), i < right.len()) {
            (true, true) => {
                if lk[i] == rk[i] {
                    rows.push(same_row(left, right, i, i));
                } else {
                    rows.push(changed_row(left, right, i, i, opt, false));
                }
            }
            (true, false) => rows.push(only_row(0, i, RowKind::Only0)),
            (false, true) => rows.push(only_row(1, i, RowKind::Only1)),
            (false, false) => unreachable!(),
        }
    }
    finish(rows, false)
}

fn changed_row(
    left: &[Line],
    right: &[Line],
    i: usize,
    j: usize,
    opt: &AlignOptions,
    coarse: bool,
) -> AlignRow {
    let _ = coarse; // 行内差异挪到铺行时算，构建期不再需要这个开关
    // 不重要差异：只在开了忽略空白时才有意义（去掉空白其实一样）。
    let minor = opt.ignore_whitespace && strip_ws(&left[i].text) == strip_ws(&right[j].text);
    AlignRow { anchor: Default::default(),
        a: Some(SideRef::Text(RowAddr::line(i as u32 + 1))),
        b: Some(SideRef::Text(RowAddr::line(j as u32 + 1))),
        kind: RowKind::Changed,
        minor,
    }
}

/// 去掉所有空白（判"不重要差异"用）。
///
/// `pub(super)`：增量重判（`text::recompare`）要拿同一个函数判，两处各写一遍
/// 就会出"载入时说'改过'、敲一下键说'不重要'"这种自相矛盾的结论。
pub(super) fn strip_ws(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// **统计口径只有这一份**（2026-12-10 搭档定）：块数在调用方给（固定值），
/// 这里数 `累计行数 / 累计相同 / 累计差异 / 累计段数`。
///
/// 为什么不能各写一份：整篇与分块两条路各算一次，数字迟早不一致——
/// 状态栏是用户判断"这两份文件差多少"的唯一依据，两个来源就是两个答案。
/// **两行算不算一样**（按会话规则）——只有这一处判定。
///
/// 用途：编辑之后的**就地重判**（分块页没有整篇表，不能让用户看到"改完还是 ≠"）。
/// 规则与对齐阶段同源：`ignore_whitespace` 先剥空白，再按 `ignore_case` 比。
pub fn text_pair_kind(a: &str, b: &str, opt: &AlignOptions) -> (RowKind, bool) {
    let norm = |s: &str| -> String {
        if opt.ignore_whitespace {
            strip_ws(s)
        } else {
            s.to_string()
        }
    };
    let (x, y) = (norm(a), norm(b));
    let same = if opt.ignore_case {
        x.eq_ignore_ascii_case(&y)
    } else {
        x == y
    };
    if same {
        (RowKind::Same, false)
    } else {
        (RowKind::Changed, false)
    }
}

pub fn stats_of(
    rows: impl Iterator<Item = (RowKind, bool)>,
) -> (AlignStats, Vec<(usize, usize)>) {
    let mut stats = AlignStats::default();
    let mut groups: Vec<(usize, usize)> = Vec::new();
    let mut open: Option<usize> = None;
    for (i, (kind, minor)) in rows.enumerate() {
        stats.rows += 1;
        match kind {
            RowKind::Blank => {}
            RowKind::Same => {
                stats.same += 1;
                if let Some(s) = open.take() {
                    groups.push((s, i));
                }
            }
            RowKind::Changed => {
                stats.changed += 1;
                if minor {
                    stats.minor += 1;
                } else if open.is_none() {
                    open = Some(i);
                }
            }
            RowKind::Only0 => {
                stats.only0 += 1;
                if open.is_none() {
                    open = Some(i);
                }
            }
            RowKind::Only1 => {
                stats.only1 += 1;
                if open.is_none() {
                    open = Some(i);
                }
            }
        }
    }
    if let Some(s) = open {
        groups.push((s, stats.rows));
    }
    stats.groups = groups.len();
    (stats, groups)
}

/// 只要数字（分块页用）：段区间不要。
pub fn stats_only(rows: impl Iterator<Item = (RowKind, bool)>) -> AlignStats {
    stats_of(rows).0
}

/// 把统计与差异段算出来。
fn finish(rows: Vec<AlignRow>, coarse: bool) -> AlignGrid {
    // **统计只有一份实现**：`stats_of`。这里不再自己数一遍（数两遍会双计，
    // 实测把 12 条单测打红）。
    let (mut stats, groups) = stats_of(rows.iter().map(|r| (r.kind, r.minor)));
    stats.coarse = coarse;
    AlignGrid {
        rows: script::RowScript::from_rows(&rows),
        stats,
        groups,
    }
}

/// 一行在"当前忽略项"下的指纹。
///
/// 行尾**参与**指纹（除非开了忽略行尾）——这正是"逐行能判 CRLF/LF 差异"
/// 的落点：行尾不混进内容，但也不被丢掉。
///
/// ⚠ **忽略空白不参与指纹**。`D2` 口径卡与 `03-§3.3` 都写死了：
/// 打开忽略空白时"行照原样显示，去掉空格/TAB 后相同的行只算不重要差异
/// （只影响统计，**不改配对、不藏行**）"。所以它只在 [`changed_row`] 里
/// 决定 `minor`，不能用来判"这两行是不是同一行"。
/// 忽略大小写则相反——它**改变"有没有差异"的结论**，所以进指纹。
fn keys(lines: &[Line], opt: &AlignOptions) -> Vec<u64> {
    lines
        .iter()
        .map(|l| line_key(&l.text, l.eol, opt))
        .collect()
}

/// **两行算不算"同一行"**（单行版；行间编辑用）。
///
/// 与对齐模块同一个判据（[`line_key`]），差别只有一点：对齐模块是**多行同时**匹配
/// （交给 Myers），这里**一次只比一对**——"这一行能不能配对面那一行"。
///
/// 行尾按 `Eol::None` 处理：缓冲区里两行的行尾还没定（保存时才统一），
/// 拿行尾参与比较会让"同一行"在回车前后得出两个答案。
pub fn same_text(a: &str, b: &str, opt: &AlignOptions) -> bool {
    line_key(a, crate::text::Eol::None, opt) == line_key(b, crate::text::Eol::None, opt)
}

/// 一行的指纹（**唯一的"这两行算不算同一行"判据**）。
///
/// `pub(super)` 的理由同 [`strip_ws`]：增量重判必须问同一个问题、得同一个答案。
pub(super) fn line_key(text: &str, eol: Eol, opt: &AlignOptions) -> u64 {
    // FNV-1a：够散、够快、跨平台确定（不引依赖）。
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut push = |b: u8| {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    };
    let mut buf = [0u8; 4];
    for ch in text.chars() {
        if opt.ignore_case {
            for lc in ch.to_lowercase() {
                for b in lc.encode_utf8(&mut buf).bytes() {
                    push(b);
                }
            }
        } else {
            for b in ch.encode_utf8(&mut buf).bytes() {
                push(b);
            }
        }
    }
    if !opt.ignore_eol {
        // 用一个不会出现在内容里的分隔符把行尾接上。
        push(0xff);
        for b in eol.as_str().bytes() {
            push(b);
        }
    }
    h
}

/// Myers O(ND)。返回按顺序的 `(op, 左下标, 右下标)`；**超预算返回 `None`**。
///
/// `None` 不是错误，是"这段太不像了，别硬算"——调用方退粗粒度。
fn myers(a: &[u64], b: &[u64]) -> Option<Vec<(Op, usize, usize)>> {
    let n = a.len();
    let m = b.len();
    if n == 0 {
        return Some((0..m).map(|j| (Op::Ins, 0, j)).collect());
    }
    if m == 0 {
        return Some((0..n).map(|i| (Op::Del, i, 0)).collect());
    }

    let max = n + m;
    // 每一步要存一份 2*max+1 的 v；先算能撑到几步，撑不住就别开始。
    let span = 2 * max + 1;
    let d_limit = (MAX_TRACE_CELLS / span).max(1).min(max);

    let off = max as isize;
    let mut v = vec![0isize; span];
    let mut trace: Vec<Vec<isize>> = Vec::with_capacity(d_limit + 1);

    let mut found: Option<usize> = None;
    for d in 0..=d_limit as isize {
        trace.push(v.clone());
        let mut k = -d;
        while k <= d {
            let idx = (k + off) as usize;
            let mut x = if k == -d
                || (k != d && v[idx - 1] < v[idx + 1])
            {
                v[idx + 1]
            } else {
                v[idx - 1] + 1
            };
            let mut y = x - k;
            while x < n as isize && y < m as isize && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[idx] = x;
            if x >= n as isize && y >= m as isize {
                found = Some(d as usize);
                break;
            }
            k += 2;
        }
        if found.is_some() {
            break;
        }
    }

    let d_final = found?;

    // 回溯。
    let mut out: Vec<(Op, usize, usize)> = Vec::new();
    let (mut x, mut y) = (n as isize, m as isize);
    for d in (0..=d_final as isize).rev() {
        let vd = &trace[d as usize];
        let k = x - y;
        let prev_k = if k == -d
            || (k != d && vd[(k - 1 + off) as usize] < vd[(k + 1 + off) as usize])
        {
            k + 1
        } else {
            k - 1
        };
        let prev_x = if d == 0 { 0 } else { vd[(prev_k + off) as usize] };
        let prev_y = if d == 0 { 0 } else { prev_x - prev_k };
        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
            out.push((Op::Eq, x as usize, y as usize));
        }
        if d > 0 {
            if x == prev_x {
                y -= 1;
                out.push((Op::Ins, x as usize, y as usize));
            } else {
                x -= 1;
                out.push((Op::Del, x as usize, y as usize));
            }
        }
    }
    out.reverse();
    Some(out)
}

/// 词 Dice（0..1000）：≥450 才算"这两行其实是同一行改的"。
fn dice(a: &str, b: &str) -> u32 {
    // **字符级 LCS 相似度**（difflib 那一套）：`2·LCS / (|a|+|b|)`。
    //
    // 为什么不是"按词"（2026-12-12 界面实测）：按词算时 `<html xmlns=…>` 对
    // `<html lang=…>` 只有 `html` 一个共同词 → 250 分，被当成"不像"拆开；
    // 而标记语言、CJK、数字串的相似度恰恰在**字符**上。
    //
    // 为什么不是"字符二元组"：重复字符的行（`aaaa…` 改成 `BBBB…`）会被多重集
    // 放大，实测那种 42 字符只差 4 个字符的行只得 292 分，跌破门槛。
    // LCS 对"少数字符变了"给 900+，与人的判断一致。
    //
    // 长行兜底：字符数乘积超过 [`SIM_CELLS`] 时用二元组 Dice（O(n²) 会卡死）。
    let ca: Vec<char> = a.chars().collect();
    let cb: Vec<char> = b.chars().collect();
    if ca.is_empty() && cb.is_empty() {
        return 1000;
    }
    if ca.is_empty() || cb.is_empty() {
        return 0;
    }
    if ca.len().saturating_mul(cb.len()) > SIM_CELLS {
        return bigram_dice(&ca, &cb);
    }
    let (n, m) = (ca.len(), cb.len());
    let mut prev = vec![0u32; m + 1];
    let mut cur = vec![0u32; m + 1];
    for i in 1..=n {
        for j in 1..=m {
            cur[j] = if ca[i - 1] == cb[j - 1] {
                prev[j - 1] + 1
            } else {
                prev[j].max(cur[j - 1])
            };
        }
        std::mem::swap(&mut prev, &mut cur);
        cur.iter_mut().for_each(|x| *x = 0);
    }
    let lcs = prev[m] as usize;
    (2 * lcs * 1000 / (n + m)) as u32
}

/// 行内相似度表的预算（字符数乘积）。超过就退到二元组，避免 O(n²) 卡住长行。
const SIM_CELLS: usize = 4_000_000;

/// 二元组 Dice（长行兜底用，见 [`dice`]）。
fn bigram_dice(ca: &[char], cb: &[char]) -> u32 {
    let bg = |cs: &[char]| -> Vec<u64> {
        cs.windows(2)
            .map(|w| ((w[0] as u64) << 32) | (w[1] as u64))
            .collect()
    };
    if ca.len() < 2 || cb.len() < 2 {
        let mut used = vec![false; cb.len()];
        let mut common = 0usize;
        for x in ca {
            for (k, y) in cb.iter().enumerate() {
                if !used[k] && x == y {
                    used[k] = true;
                    common += 1;
                    break;
                }
            }
        }
        return (2 * common * 1000 / (ca.len() + cb.len())) as u32;
    }
    let (ga, gb) = (bg(ca), bg(cb));
    let mut used = vec![false; gb.len()];
    let mut common = 0usize;
    for x in &ga {
        for (k, y) in gb.iter().enumerate() {
            if !used[k] && x == y {
                used[k] = true;
                common += 1;
                break;
            }
        }
    }
    (2 * common * 1000 / (ga.len() + gb.len())) as u32
}




/// 两行**能不能配成"改过"**的相似度门槛（0..1000 的 Dice 分）。
///
/// **唯一一处默认值**：`AlignOptions::default()` 与配置文件 `text.pair_min` 都从这里取，
/// 不许各写一个数（写两个迟早出现"这里配上了、那里没配上"的半截结果）。
/// 单位是 0..=1000 的字符二元组相似度，见 [`dice`]。
pub const PAIR_MIN: u32 = 300;

/// 一个改动块怎么装配。
///
/// `coarse = true` 时不做相似度配对（整块按顺序配），用于规模超预算的降级。
fn emit_block(
    rows: &mut Vec<AlignRow>,
    left: &[Line],
    right: &[Line],
    dels: &[usize],
    inss: &[usize],
    opt: &AlignOptions,
    coarse: bool,
    pair_min: u32,
) {
    let (n, m) = (dels.len(), inss.len());
    if n == 0 {
        for j in inss {
            rows.push(only_row(1, *j, RowKind::Only1));
        }
        return;
    }
    if m == 0 {
        for i in dels {
            rows.push(only_row(0, *i, RowKind::Only0));
        }
        return;
    }

    // 粗粒度（T3）：整块先删后加，不做相似度配对、不算行内。
    // 顺序是"删在前、加在后"（`03` 的 I6），保证配对唯一、也让"这段整体换掉了"
    // 读起来是"左边不见了、右边多了"，而不是一堆假的"改过"。
    if coarse {
        for i in dels {
            rows.push(only_row(0, *i, RowKind::Only0));
        }
        for j in inss {
            rows.push(only_row(1, *j, RowKind::Only1));
        }
        return;
    }

    // 保序最高分配对：`score[i][j] = max(跳过 i, 跳过 j, 配对 i+j)`。
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    {
        let mut score = vec![vec![0u32; m + 1]; n + 1];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                let skip = score[i + 1][j].max(score[i][j + 1]);
                let d = dice(&left[dels[i]].text, &right[inss[j]].text);
                let pair = if d >= pair_min { score[i + 1][j + 1] + d } else { 0 };
                score[i][j] = skip.max(pair);
            }
        }
        let (mut i, mut j) = (0usize, 0usize);
        while i < n && j < m {
            let d = dice(&left[dels[i]].text, &right[inss[j]].text);
            if d >= pair_min && score[i][j] == score[i + 1][j + 1] + d {
                pairs.push((i, j));
                i += 1;
                j += 1;
            } else if score[i + 1][j] >= score[i][j + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }

    // 按配对切开：**只有同一把尺子（`PAIR_MIN`）配上的才出 `Changed`**，
    // 夹在中间的按顺序继续比，比不过就落成独有。
    //
    // 2026-12-12 改：原来这一段是"按顺序硬配"——一对锚点之间的行不管像不像
    // 一一配成"改过"。实测真夹具上出现 `\t\t}` 配一个空行、`}` 配一整行 CSS
    // 这种（Dice = 0），界面上读成"这行改了改"，其实是"这行没了、那边多了一行"。
    let (mut pi, mut pj) = (0usize, 0usize);
    for (ai, bj) in pairs.into_iter().chain(std::iter::once((n, m))) {
        let take_dels = ai.saturating_sub(pi);
        let take_inss = bj.saturating_sub(pj);
        // **1:1 的那一段一律配**：左右各一行、又没有别的候选，那就是"这一行换成了
        // 那一行"——按位置配是唯一说得通的读法（`<html>` 对 `<html lang=…>` 这种
        // 字符比只有 279 分，光看相似度会拆错）。
        //
        // **N:M 才交给相似度裁决**：左右行数不等时按位置配必然错位
        // （界面实测：左 `body{/margin:0;/padding:0;/font-family…` 对右
        // `body(/font-family…`，按位置配会让 `margin:0;` 配到 `font-family`）。
        if take_dels == take_inss && take_dels > 0 {
            for t in 0..take_dels {
                rows.push(changed_row(
                    left,
                    right,
                    dels[pi + t],
                    inss[pj + t],
                    opt,
                    coarse,
                ));
            }
            pi = ai;
            pj = bj;
            if ai < n && bj < m {
                rows.push(changed_row(left, right, dels[ai], inss[bj], opt, coarse));
                pi += 1;
                pj += 1;
            }
            continue;
        }
        // **行数不等**：只保留配对表选中的（它已按相似度 + 保序求过），其余落成独有。
        //
        // 2026-12-12 改（搭档拿界面截图指出）：锚点之间按顺序配，遇到 1:N 就整段错位。
        // 实测 `body{ / margin:0; / padding:0; / font-family… }` 对
        // `body( / font-family… }`：左多两行，于是 `margin:0;` 配上了 `font-family`、
        // 后面全串；还有 `<style type="text/css">` 配 `--link-hover: #00405b;`（Dice=0）。
        // 配对表本身是**保序 + 按相似度**的最优解，它没选中的对就是不该配。
        //
        // 代价（真夹具）：行数 1173 → 1195（threshold=300），**段数不变（65）**。
        for k in 0..take_dels {
            rows.push(only_row(0, dels[pi + k], RowKind::Only0));
        }
        for k in 0..take_inss {
            rows.push(only_row(1, inss[pj + k], RowKind::Only1));
        }
        pi = ai;
        pj = bj;
        // 哨兵那一轮 `(n, m)` 不对应任何新行。
        if ai < n && bj < m {
            rows.push(changed_row(left, right, dels[ai], inss[bj], opt, coarse));
            pi += 1;
            pj += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一份行表（对齐只吃 `&[Line]`：`Lines` 是文件的容器，对齐不关心它）。
    fn lines(items: &[&str]) -> Vec<Line> {
        crate::text::lines::Lines::split(&items.join("\n")).lines
    }

    fn kinds(r: &AlignGrid) -> Vec<RowKind> {
        r.iter().map(|x| x.kind).collect()
    }

    /// **过渡行**（`Blank`）：允许"两侧都空"，但只有它允许。
    #[test]
    fn blank_row_is_the_only_both_empty_cell() {
        let a = lines(&["a", "b"]);
        let mut r = align(&a, &a, &AlignOptions::default());
        let at = r.insert_blank(1);
        assert_eq!(at, 1, "插在第 1 条之前");
        assert!(r.is_blank(1));
        assert_eq!(r.len(), 3);
        // 过渡行不参与差异统计、也不算 `is_diff`
        assert!(!RowKind::Blank.is_diff());
        assert_eq!(r.stats.same, 2, "Blank 不计入 same");
        assert_eq!(r.stats.changed + r.stats.only0 + r.stats.only1, 0);
        // 唯一允许的两侧都空
        assert!(r.check_invariants().is_ok(), "Blank 允许两侧都空");

        // 同样两栏都空、但**没标 Blank** 的格子仍要被拒
        r.set_kind(1, RowKind::Same, false);
        assert!(r.check_invariants().is_err(), "没标 Blank 的两侧都空要报错");
    }

    /// 删掉过渡行之后，表回到原样（行数、不变量）。
    #[test]
    fn deleting_the_blank_row_restores_the_grid() {
        let a = lines(&["a", "b", "c"]);
        let mut r = align(&a, &a, &AlignOptions::default());
        r.insert_blank(2);
        assert_eq!(r.len(), 4);
        assert!(r.delete(2).is_some());
        assert_eq!(r.len(), 3);
        assert_eq!(kinds(&r), vec![RowKind::Same; 3]);
        assert!(r.check_invariants().is_ok());
    }

    #[test]
    fn identical_is_all_same() {
        let a = lines(&["a", "b", "c"]);
        let r = align(&a, &a, &AlignOptions::default());
        assert_eq!(kinds(&r), vec![RowKind::Same; 3]);
        assert_eq!(r.stats.groups, 0);
    }

    #[test]
    fn insertion_mid_file_does_not_shift_the_rest() {
        let a = lines(&["a", "b", "c"]);
        let b = lines(&["a", "x", "b", "c"]);
        let r = align(&a, &b, &AlignOptions::default());
        assert_eq!(
            kinds(&r),
            vec![
                RowKind::Same,
                RowKind::Only1,
                RowKind::Same,
                RowKind::Same
            ]
        );
        // 关键：后面的行号没有整体错位。
        assert_eq!(r.row(2).unwrap().a.and_then(|s| s.file_no()), Some(2));
        assert_eq!(r.row(2).unwrap().b.and_then(|s| s.file_no()), Some(3));
    }

    #[test]
    fn deletion_mid_file_keeps_alignment() {
        let a = lines(&["a", "x", "b"]);
        let b = lines(&["a", "b"]);
        let r = align(&a, &b, &AlignOptions::default());
        assert_eq!(
            kinds(&r),
            vec![RowKind::Same, RowKind::Only0, RowKind::Same]
        );
    }

    /// `side_rows_range` 只摊指定区间——分块页靠它避免整表复制。
    #[test]
    fn side_rows_range_only_materialises_the_given_range() {
        let lines: Vec<Line> = ["a", "b", "c"]
            .iter()
            .map(|t| Line {
                text: (*t).to_string(),
                eol: crate::eol::Eol::Lf,
                origin: 0,
                dirty: false,
            })
            .collect();
        let r = align(&lines, &lines, &AlignOptions::default());
        let opt = AlignOptions::default();
        // 全摊 = 3 条
        assert_eq!(r.side_rows(0, &lines, &lines, &opt).len(), 3);
        // 只摊 [1,3) = 2 条，且是第 2、3 行
        let part = r.side_rows_range(0, 1..3, &lines, &lines, &opt);
        assert_eq!(part.len(), 2);
        assert_eq!(part[0].text, "b");
        assert_eq!(part[1].text, "c");
        // 越界不 panic
        assert_eq!(r.side_rows_range(0, 10..20, &lines, &lines, &opt).len(), 0);
    }

    #[test]
    fn similar_lines_pair_as_changed_with_inline_spans() {
        let a = lines(&["let x = parse(cfg, 1);"]);
        let b = lines(&["let x = parse(cfg, 1, true);"]);
        let opt = AlignOptions::default();
        let r = align(&a, &b, &opt);
        assert_eq!(kinds(&r), vec![RowKind::Changed]);
        // 行内区间不在对齐表里了，铺行时才现算——这里就按铺行的方式取。
        let rows = r.side_rows(1, &b, &a, &opt);
        assert!(!rows[0].spans.is_empty(), "右侧该有行内差异");
        let hot: String = rows[0].spans.iter().map(|s| s.slice(&b[0].text)).collect();
        assert!(hot.contains("true"), "应标出 true，实际 {:?}", hot);
    }

    /// **回归（界面实测）**：锚点之间 1:N 时不许"按顺序硬配"。
    ///
    /// 快照里出现过两例：`<style type="text/css">` 配 `--link-hover: #00405b;`（Dice=0）、
    /// `body{ / margin:0; / padding:0; / font-family… }` 对 `body( / font-family… }`
    /// 时左多两行 → `margin:0;` 配上了 `font-family`，后面全串。
    #[test]
    fn one_to_many_gap_does_not_pair_by_position() {
        let a = lines(&["head", "body{", "margin:0;", "padding:0;", "font-family:X;", "}"]);
        let b = lines(&["head", "body(", "font-family:X;", "}"]);
        let r = align(&a, &b, &AlignOptions::default());
        // body{ ↔ body(、font-family ↔ font-family、} ↔ } 要配上；
        // margin / padding 只能落成左独有，不许去配 font-family。
        // head、font-family、末尾的右花括号三行两侧同文 → Same；
        // 只有 `body{` ↔ `body(` 配成改过；margin / padding 落成左独有。
        assert_eq!(r.stats.same, 3);
        assert_eq!(r.stats.changed, 1, "只有 body 开括号那一对");
        assert_eq!(r.stats.only0, 2, "margin / padding 是左独有");
        assert_eq!(r.stats.only1, 0);
        assert!(
            !r.iter().any(|x| x.kind == RowKind::Changed
                && x.a.and_then(|s| s.file_no()) == Some(3)),
            "第 3 行（margin:0;）不许被配成改过"
        );
    }

    /// **没有唯一行时也要有锚点**（histogram 的作用；patience 在这里会返回空）。
    #[test]
    fn histogram_finds_anchors_without_unique_lines() {
        let a = lines(&["<div>", "<span>", "<div>", "<span>", "<div>", "<span>"]);
        let b = lines(&["<div>", "<span>", "<div>", "<span>", "<div>", "x"]);
        let opt = AlignOptions::default();
        let (lk, rk) = (keys(&a, &opt), keys(&b, &opt));
        let anchors = find_anchors(&lk, 0, a.len(), &rk, 0, b.len());
        assert!(!anchors.is_empty(), "满屏重复行也该找得到锚点");
        // 锚点必须真同文，且右侧递增。
        let mut prev = 0usize;
        for (i, j) in &anchors {
            assert_eq!(a[*i].text, b[*j].text);
            assert!(*j >= prev, "右侧必须递增");
            prev = *j + 1;
        }
    }

    /// **配对口径**（2026-12-12 界面截图推动）：
    /// - 左右各一行（1:1）→ 一律配成"改过"：那是"这一行换成了那一行"，按位置配是唯一读法；
    /// - 行数不等（N:M）→ 只留相似度够的，其余落成独有。
    ///
    /// 为什么不再"按顺序硬配"：界面实测 `body{/margin:0;/padding:0;/font-family…`
    /// 对 `body(/font-family…` 时左多两行，按位置配会让 `margin:0;` 配到 `font-family`，
    /// 后面整段串位；还有 `<style type="text/css">` 配 `--link-hover: #00405b;`。
    #[test]
    fn one_to_one_pairs_but_unequal_gaps_use_similarity() {
        // 1:1：字符比很低也配（`<html>` 对 `<html lang=…>` 就是这种）。
        let a = lines(&["完全不同的第一行"]);
        let b = lines(&["totally different second line"]);
        assert_eq!(kinds(&align(&a, &b, &AlignOptions::default())), vec![RowKind::Changed]);

        // 2:1：两行都不像右边那一行 → 全落成独有，不许硬配。
        let a2 = lines(&["head", "}", "--link-hover", "tail"]);
        let b2 = lines(&["head", "a{b:c;}", "tail"]);
        let r = align(&a2, &b2, &AlignOptions::default());
        assert_eq!(
            kinds(&r),
            vec![RowKind::Same, RowKind::Only0, RowKind::Only0, RowKind::Only1, RowKind::Same],
            "行数不等时只留相似度够的"
        );
    }

    #[test]
    fn extra_lines_on_one_side_become_side_only() {
        // `aaa` 与 `aaa!` 词相同（标点不算词）→ 配成"改过"；`bbb` 没有对面 → 左独有。
        let a = lines(&["aaa", "bbb"]);
        let b = lines(&["aaa!"]);
        let r = align(&a, &b, &AlignOptions::default());
        assert_eq!(kinds(&r), vec![RowKind::Changed, RowKind::Only0]);
    }

    #[test]
    fn strict_mode_pairs_by_position() {
        let a = lines(&["a", "b"]);
        let b = lines(&["x", "b"]);
        let opt = AlignOptions {
            mode: AlignMode::Strict,
            ..AlignOptions::default()
        };
        let r = align(&a, &b, &opt);
        assert_eq!(kinds(&r), vec![RowKind::Changed, RowKind::Same]);
    }

    #[test]
    fn eol_difference_is_a_difference_by_default() {
        // 内容一字不差，只有行尾不同 —— 不忽略行尾时它就是差异。
        let a = crate::text::lines::Lines::split("a\nb\n").lines;
        let b = crate::text::lines::Lines::split("a\r\nb\r\n").lines;
        let r = align(&a, &b, &AlignOptions::default());
        assert_eq!(r.stats.changed, 2);
        assert_eq!(r.stats.same, 0);
    }

    #[test]
    fn ignore_eol_makes_them_equal() {
        let a = crate::text::lines::Lines::split("a\nb\n").lines;
        let b = crate::text::lines::Lines::split("a\r\nb\r\n").lines;
        let opt = AlignOptions {
            ignore_eol: true,
            ..AlignOptions::default()
        };
        let r = align(&a, &b, &opt);
        assert_eq!(r.stats.same, 2);
        assert_eq!(r.stats.changed, 0);
    }

    #[test]
    fn mixed_eol_inside_one_file_is_detected() {
        // 一万行 CRLF 里混一行 LF —— 文件级归一的做法永远判不出来。
        let a = crate::text::lines::Lines::split("a\r\nb\r\nc\r\n").lines;
        let b = crate::text::lines::Lines::split("a\r\nb\nc\r\n").lines;
        let r = align(&a, &b, &AlignOptions::default());
        assert_eq!(r.stats.changed, 1, "只有 b 那一行的行尾变了");
        assert_eq!(r.row(1).unwrap().kind, RowKind::Changed);
    }

    #[test]
    fn ignore_whitespace_marks_minor_but_keeps_the_row() {
        let a = lines(&["a  b"]);
        let b = lines(&["a b"]);
        let opt = AlignOptions {
            ignore_whitespace: true,
            ..AlignOptions::default()
        };
        let r = align(&a, &b, &opt);
        // 不藏行、**不改配对**：仍然是一行改过，只是标成"不重要差异"。
        assert_eq!(r.len(), 1);
        assert_eq!(r.row(0).unwrap().kind, RowKind::Changed);
        assert!(r.row(0).unwrap().minor);
        assert_eq!(r.stats.minor, 1);
    }

    #[test]
    fn ignore_whitespace_does_not_change_pairing() {
        // 关掉忽略空白时它们也是"改过的一行"——配对结论必须一致，
        // 否则开了忽略空白就"少报一段"，用户会以为少了一处差异。
        let a = lines(&["a  b"]);
        let b = lines(&["a b"]);
        let on = align(
            &a,
            &b,
            &AlignOptions {
                ignore_whitespace: true,
                ..AlignOptions::default()
            },
        );
        let off = align(&a, &b, &AlignOptions::default());
        assert_eq!(on.len(), off.len());
        assert_eq!(on.row(0).unwrap().kind, off.row(0).unwrap().kind);
        assert!(off.row(0).unwrap().kind == RowKind::Changed);
    }

    #[test]
    fn empty_sides() {
        let empty = crate::text::lines::Lines::split("").lines;
        let a = lines(&["a"]);
        assert!(align(&empty, &empty, &AlignOptions::default()).is_empty());
        let r = align(&empty, &a, &AlignOptions::default());
        assert_eq!(kinds(&r), vec![RowKind::Only1]);
        let r = align(&a, &empty, &AlignOptions::default());
        assert_eq!(kinds(&r), vec![RowKind::Only0]);
    }

    #[test]
    fn groups_are_consecutive_diff_runs() {
        // `b`→`b!`、`d`→`d!`：词相同（标点不算词）→ 配成"改过"，正好两段。
        let a = lines(&["a", "b", "c", "d"]);
        let b = lines(&["a", "b!", "c", "d!"]);
        let r = align(&a, &b, &AlignOptions::default());
        assert_eq!(r.stats.groups, 2);
        assert_eq!(r.groups, vec![(1, 2), (3, 4)]);
    }

    /// `F7` 一站一站走段：**不含当前行**、到头绕回、段序号一起给。
    ///
    /// 三个数各有各的用处：段序号给导航条标"当前段"，段首行给滚动，绕回要说明一句
    /// （不说的话用户看到"往回跳了"会以为按错了）。
    #[test]
    fn step_group_walks_all_segments_and_wraps() {
        // `b`→`b!`、`d`→`d!`：词相同（标点不算词）→ 配成"改过"，正好两段。
        let a = lines(&["a", "b", "c", "d"]);
        let b = lines(&["a", "b!", "c", "d!"]);
        let r = align(&a, &b, &AlignOptions::default());
        assert_eq!(r.groups, vec![(1, 2), (3, 4)]);

        // 从头往后：第一段、第二段，再按就绕回第一段
        assert_eq!(r.step_group_from(0, true), Some((0, 1, false)));
        assert_eq!(r.step_group_from(1, true), Some((1, 3, false)));
        assert_eq!(r.step_group_from(3, true), Some((0, 1, true)));
        // 往后走时"当前行"本身不算：停在段首再按，走的是下一段
        assert_eq!(r.step_group_from(2, true), Some((1, 3, false)));

        // 往前：从末尾倒回去，到头绕到最后一段
        assert_eq!(r.step_group_from(4, false), Some((1, 3, false)));
        assert_eq!(r.step_group_from(3, false), Some((0, 1, false)));
        assert_eq!(r.step_group_from(0, false), Some((1, 3, true)));

        // 没有段：什么都不给（界面据此说一句"没有差异"，而不是原地打转）。
        let same = align(&lines(&["a", "b"]), &lines(&["a", "b"]), &AlignOptions::default());
        assert_eq!(same.groups.len(), 0);
        assert_eq!(same.step_group_from(0, true), None);
        assert_eq!(same.step_group_from(9, false), None);
    }

    #[test]
    fn huge_dissimilar_input_falls_back_to_coarse_instead_of_exploding() {
        // 2000 行 vs 2000 行、行行不同：不做规模控制的话这里会吃掉几个 G。
        let a: Vec<String> = (0..2000).map(|i| format!("left-{i}")).collect();
        let b: Vec<String> = (0..2000).map(|i| format!("right-{i}")).collect();
        let la: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
        let lb: Vec<&str> = b.iter().map(|s| s.as_str()).collect();
        let r = align(&lines(&la), &lines(&lb), &AlignOptions::default());
        assert!(r.stats.coarse, "应当退成粗粒度");
        // 粗粒度是"整块先删后加"：不许丢行，也不许假装成配上了。
        assert_eq!(r.stats.only0, 2000);
        assert_eq!(r.stats.only1, 2000);
        assert_eq!(r.stats.changed, 0);
        assert_eq!(r.len(), 4000);
    }

    /// 摊成两侧行表：**两侧行数必然相同**（编辑器照表铺行，靠这个对齐滚动），
    /// 缺行那一侧没有行号也没有字，行内区间落在**本侧**的文字上。
    #[test]
    fn both_sides_lay_out_the_same_rows() {
        let a = lines(&["a", "b", "c"]);
        let b = lines(&["a", "b!", "c", "d"]);
        let r = align_slice(&a, &b, 0);
        let opt = AlignOptions::default();
        let ls = r.side_rows(0, &a, &b, &opt);
        let rs = r.side_rows(1, &b, &a, &opt);
        assert_eq!(ls.len(), rs.len(), "两侧行数不同，滚动就对不上");
        assert_eq!(ls.len(), r.len());

        // 第一行两侧都有
        assert_eq!((ls[0].no, ls[0].text.as_str()), (Some(1), "a"));
        assert_eq!((rs[0].no, rs[0].text.as_str()), (Some(1), "a"));
        // 第二行改过：右侧的行内区间必须**落在右侧文字**上
        assert_eq!(ls[1].kind, RowKind::Changed);
        assert_eq!(rs[1].text, "b!");
        let hot: String = rs[1].spans.iter().map(|sp| sp.slice(&rs[1].text)).collect();
        assert!(!hot.is_empty(), "右侧该有行内差异区间");
        // 第四行只有右侧有
        assert_eq!(ls[3].no, None, "左侧没有这一行");
        assert!(ls[3].text.is_empty(), "缺行不给空行文本");
        assert_eq!(rs[3].no, Some(4));
    }

    // ---------------------------------------------------------------- align_slice

    /// **形状一：左 3 行对右 1 行**（一段被折成了三行）。
    ///
    /// 逐行喂只能得到"第 1 行改了、第 2/3 行右侧缺"；整段对齐能认出右边那一行
    /// 是左边三行拼起来的（Dice ≥ 450）——这是"必须成段对齐"的第一条理由。
    #[test]
    fn shape_three_lines_against_one() {
        let a = lines(&["alpha", "beta", "gamma"]);
        let b = lines(&["alpha beta gamma"]);
        let r = align_slice(&a, &b, 0);
        assert_eq!(r.len(), 3, "三行里有一行配上了，另两行独有");
        assert!(
            r.stats.changed >= 1,
            "右边那一行应当配成'改过'，而不是独有：{:?}",
            kinds(&r)
        );
        assert_eq!(r.stats.only1, 0, "别把拼起来的那一行判成对面独有");
        assert_eq!(r.stats.only0, 2, "剩下两行才是这一侧独有");
    }

    /// **形状二：一段被挪走了**（第 2 行挪到第 9 行之后）。
    ///
    /// 逐行喂会判成"删 8 行 + 加 8 行"；整段对齐只报"删一行 / 加一行"两处，
    /// 其余 9 行仍然判"相同"——行号也没有整体错位。
    #[test]
    fn shape_moved_block_stays_aligned() {
        let left_txt = ["r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9"];
        let right_txt = ["r0", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r1", "r9"];
        let a = lines(&left_txt);
        let b = lines(&right_txt);
        let r = align_slice(&a, &b, 0);
        assert_eq!(r.stats.same, 9, "挪走一行不该把整段判成改过：{:?}", kinds(&r));
        assert_eq!(r.stats.only0, 1, "只丢了一行（r1）");
        assert_eq!(r.stats.only1, 1, "只多了一行（r1）");
        assert_eq!(r.stats.groups, 2, "两处差异，不是一整段");
        // 末尾那一行没被错位
        let last = r.row(r.len() - 1).unwrap();
        assert_eq!((last.a.and_then(|s| s.file_no()), last.b.and_then(|s| s.file_no())), (Some(10), Some(10)));
    }

    /// **形状三：中间多一个空行**（段落前插空行）。
    ///
    /// 逐行喂会让后面全部判"改"；整段对齐里空行自己算插入，后面照旧对齐。
    #[test]
    fn shape_inserted_blank_line_keeps_the_rest() {
        let a = lines(&["a", "b", "c"]);
        let b = lines(&["a", "", "b", "c"]);
        let r = align_slice(&a, &b, 0);
        assert_eq!(r.stats.same, 3, "{:?}", kinds(&r));
        assert_eq!(r.stats.only1, 1, "空行是插入");
        assert_eq!(r.stats.changed, 0, "不许把后面几行判成改过");
        assert_eq!(r.row(1).unwrap().kind, RowKind::Only1);
        assert_eq!(r.row(1).unwrap().b.and_then(|s| s.file_no()), Some(2));
        assert_eq!(r.row(2).unwrap().a.and_then(|s| s.file_no()), Some(2));
        assert_eq!(r.row(2).unwrap().b.and_then(|s| s.file_no()), Some(3), "插了一行，后面整体下移一行");
    }

    /// `lead = 0` 与直接对齐等价（整篇模式走的就是这条）。
    #[test]
    fn lead_zero_is_plain_align() {
        let a = lines(&["a", "b", "c"]);
        let b = lines(&["a", "X", "c"]);
        let opt = AlignOptions::default();
        assert_eq!(align_slice(&a, &b, 0), align(&a, &b, &opt));
    }

    /// **上下文只影响配对，不进结果**：裁掉前 `lead` 行，行号与下标整体减 `lead`。
    #[test]
    fn context_rows_are_trimmed_out_of_the_result() {
        let a: Vec<String> = (0..40).map(|i| format!("line {i}")).collect();
        let mut b = a.clone();
        b[30] = "line 30 CHANGED".into();
        let la: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
        let lb: Vec<&str> = b.iter().map(|s| s.as_str()).collect();
        let r = align_slice(&lines(&la), &lines(&lb), 10);
        assert_eq!(r.len(), 30, "40 行减掉 10 行上下文");
        assert_eq!(r.row(0).unwrap().a.and_then(|s| s.file_no()), Some(11), "第一行是原来的第 11 行");
        // 改的那一行在结果里是第 20 行（原第 31 行，减 10）
        assert_eq!(r.stats.changed, 1);
        assert_eq!(r.groups, vec![(20, 21)], "差异段的行下标也要跟着挪");
    }

    /// 上下文吃掉了整段 → 空结果（不能把上下文当正文交出去）。
    #[test]
    fn lead_longer_than_the_input_yields_nothing() {
        let a = lines(&["a", "b", "c"]);
        let r = align_slice(&a, &a, 10);
        assert!(r.is_empty());
        assert_eq!(r.stats.groups, 0);
    }

    /// **缺行不能当切点**：一侧比另一侧少很多时，要等两侧都越过上下文才开切，
    /// 否则后半段的行号全是错的。
    #[test]
    fn a_one_sided_row_is_not_a_valid_cut_point() {
        // 左侧比右侧**多出前 6 行**（这不是"改过"，是"这一侧有、那一侧没有"）：
        // 那 6 行的右侧下标是 `None`，所以它们不能被当成切点。
        let mut a: Vec<String> = (0..6).map(|_| "甲".to_string()).collect();
        a.extend((6..12).map(|i| format!("same {i}")));
        let b: Vec<String> = (6..12).map(|i| format!("same {i}")).collect();
        let la: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
        let lb: Vec<&str> = b.iter().map(|s| s.as_str()).collect();
        let r = align_slice(&lines(&la), &lines(&lb), 4);
        // 前 6 行只有左侧有（`LeftOnly`，右侧下标是 `None`），它们**不能当切点**；
        // 切点必须落在"两侧都有且都越过 4 行"的第一行上——那是右侧的第 5 行
        // （它对应左侧第 11 行）。
        assert_eq!(r.row(0).unwrap().a.and_then(|s| s.file_no()), Some(11), "切点选错的话这里会是 5 或 7");
        assert_eq!(r.row(0).unwrap().b.and_then(|s| s.file_no()), Some(5));
        assert_eq!(r.stats.same, 2, "只剩右侧第 5、6 行那两行对齐");
        assert!(r.iter().all(|x| x.kind == RowKind::Same));
    }

    #[test]
    fn performance_is_reasonable_on_a_big_similar_file() {
        let a: Vec<String> = (0..5000).map(|i| format!("line {i} value {}", i % 7)).collect();
        let mut b = a.clone();
        b[2500] = "line 2500 value CHANGED".into();
        let la: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
        let lb: Vec<&str> = b.iter().map(|s| s.as_str()).collect();
        let t = std::time::Instant::now();
        let r = align(&lines(&la), &lines(&lb), &AlignOptions::default());
        assert_eq!(r.len(), 5000);
        assert!(
            t.elapsed().as_millis() < 3000,
            "用时 {:?}",
            t.elapsed()
        );
    }
    // ---- 行间编辑的三个动作（4-3b） ----

    fn row_at(n: u32) -> AlignRow {
        AlignRow { anchor: Default::default(),
            a: Some(SideRef::Text(RowAddr::line(n))),
            b: Some(SideRef::Text(RowAddr::line(n))),
            kind: RowKind::Same,
            minor: false,
        }
    }

    fn grid_of(n: u32) -> AlignGrid {
        let mut g = AlignGrid::from_rows((1..=n).map(row_at).collect());
        crate::text::recompute_stats(&mut g);
        g
    }

    #[test]
    fn insert_after_puts_the_cell_right_behind() {
        // 夹具注意：**行号必须单调**（`check_invariants` 在线上也查这一条）。
        // 插在 3 后面用 4，插在中间用 99 会造出"3 <= 99"的回头号——那是夹具的错。
        let mut g = grid_of(3);
        let pos = g.insert_after(2, vec![AlignRow { anchor: Default::default(),
            a: Some(SideRef::Text(RowAddr::line(4))),
            b: None,
            kind: RowKind::Only0,
            minor: false,
        }]);
        assert_eq!(pos, 3, "插在第 2 格之后（末尾）");
        assert_eq!(g.len(), 4);
        assert_eq!(g.row(3).unwrap().kind, RowKind::Only0);
        assert_eq!(g.stats.rows, 4, "stats 跟着重算");
        assert_eq!(g.stats.only0, 1);
        assert_eq!(g.groups.len(), 1, "groups 也重算（新格子进了差异段）");
    }

    #[test]
    fn delete_removes_one_cell_and_recounts() {
        let mut g = grid_of(3);
        assert!(g.delete(1).is_some());
        assert_eq!(g.len(), 2);
        assert_eq!(g.stats.rows, 2);
        assert!(g.delete(99).is_none(), "越界返回 None，不 panic");
    }

    #[test]
    fn split_keeps_head_and_inserts_tail_next() {
        // 夹具注意：**拆出来的后半是插入行**（回车新造的行，文件里没有号），
        // 用 `line(50)` 会造出"2 <= 50 行号回头"——那是夹具的错，不是 split 的。
        let mut g = grid_of(2);
        assert!(g.split(0, AlignRow { anchor: Default::default(),
            a: Some(SideRef::Text(RowAddr::Insert {
                anchor: Anchor::Blocked { block: 1, row: 0 },
                k: 1,
            })),
            b: None,
            kind: RowKind::Only0,
            minor: false,
        }));
        assert_eq!(g.len(), 3);
        assert_eq!(g.row(0).unwrap().kind, RowKind::Same, "前半留在原位");
        assert_eq!(g.row(1).unwrap().kind, RowKind::Only0, "后半紧跟其后");
    }

    #[test]
    fn invariants_catch_both_empty_cell_and_backward_row() {
        let g = grid_of(3);
        assert_eq!(g.check_invariants(), Ok(()), "正常表应通过");

        let mut bad = grid_of(3);
        bad.set_sides(1, None, None);
        assert!(bad.check_invariants().is_err(), "两侧都空的格子必须报错");

        let mut back = grid_of(3);
        back.set_side(2, 0, Some(SideRef::Text(RowAddr::line(1))));
        let e = back.check_invariants().unwrap_err();
        assert!(e.contains("goes backwards"), "行号回头要报出来：{e}");
    }

    #[test]
    fn invariants_skip_insert_rows() {
        // 插入行没有文件号，不该被判成"回头"。
        let mut g = grid_of(2);
        g.insert_rows(
            1,
            vec![AlignRow { anchor: Default::default(),
                a: None,
                b: Some(SideRef::Text(RowAddr::Insert {
                    anchor: Anchor::Blocked { block: 1, row: 0 },
                    k: 1,
                })),
                kind: RowKind::Only1,
                minor: false,
            }],
        );
        assert_eq!(g.check_invariants(), Ok(()));
    }

}

#[cfg(test)]
mod anchor_tests {
    use super::*;

    /// 只有**两侧都唯一**的行才是锚点；重复行（空行、`</div>`）一律不当锚点。
    #[test]
    fn anchors_are_unique_on_both_sides() {
        // 左侧：A B B C D E；右侧：A X B C D E（B 左侧重复 → 不是锚点）
        let lk = vec![1u64, 2, 2, 3, 4, 5];
        let rk = vec![1u64, 9, 2, 3, 4, 5];
        let a = find_anchors(&lk, 0, 6, &rk, 0, 6);
        let picked: Vec<(usize, usize)> = a.clone();
        // A(0,0)、C(3,3)、D(4,4)、E(5,5) 都在；B 不在（左 2 次）、X 不在（只右侧有）
        assert_eq!(picked, vec![(0, 0), (3, 3), (4, 4), (5, 5)]);
    }

    /// 右侧顺序反了：保序（LIS）必须把交叉的锚点丢掉，否则切段会错位。
    #[test]
    fn anchors_keep_increasing_order() {
        let lk = vec![10u64, 11, 12];
        let rk = vec![12u64, 11, 10];
        let a = find_anchors(&lk, 0, 3, &rk, 0, 3);
        // 任何一个都可以，但必须**严格递增**且只选一个（三个两两交叉）
        assert_eq!(a.len(), 1, "交叉的锚点只留一个：{a:?}");
    }

    /// 全是重复行 → 没有锚点（调用方退回整段 Myers）。
    #[test]
    fn anchors_empty_when_all_duplicated() {
        let lk = vec![7u64, 7, 7, 7];
        let rk = vec![7u64, 7, 7, 7];
        assert!(find_anchors(&lk, 0, 4, &rk, 0, 4).is_empty());
    }

    /// **回归：散落的改动不能把整段拖进"粗粒度"**（2026-12-08 实测 20 处就崩）。
    #[test]
    fn scattered_edits_stay_separate() {
        let n = 20_000usize;
        let edits = 20usize;
        let mut l: Vec<Line> = Vec::with_capacity(n);
        for i in 0..n {
            l.push(Line {
                text: format!("line {i:06} aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
                eol: Eol::Lf,
                origin: 0,
                dirty: false,
            });
        }
        let mut r = l.clone();
        let step = n / edits;
        for k in 0..edits {
            let i = k * step + step / 2;
            r[i].text = r[i].text.replace("aaaa", "BBBB");
        }
        let g = align(&l, &r, &AlignOptions::default());
        assert_eq!(g.groups.len(), edits, "散落 {edits} 处应成 {edits} 段");
        assert_eq!(g.stats.changed, edits, "`changed` 必须等于改动数");
        assert!(!g.stats.coarse, "不该退粗粒度");
        assert_eq!(g.len(), n);
    }
}

/// **P0-1 夹具**：对齐表必须"每侧每个行号恰好出现一次"。
///
/// 为什么单独一块：对齐丢行是**静默**的——表照样有数、界面照样能画，
/// 只是少了几行，于是"整块错位"和"少一行"看起来是两个毛病。
/// 这一块物化"恰好一次"这个判据，红了就是漏行的证据，不用靠肉眼看界面。
#[cfg(test)]
mod p0_tests {
    use super::*;

    /// 夹具的行表（对齐只吃 `&[Line]`）。
    fn lines(items: &[&str]) -> Vec<Line> {
        crate::text::lines::Lines::split(&items.join("\n")).lines
    }

    /// **会话规则 → 对齐开关**只走这一条（与 `page_ops` 打开文件时同一份映射）：
    /// 行尾出厂忽略，所以 LF 与 CRLF 不会把每一行都判成"改过"。
    fn session_opts() -> AlignOptions {
        crate::text_rules::TextRules::default().to_align_options()
    }

    /// 最小夹具：两侧相同的**重复行**压在"一个锚点区间的收尾"上。
    ///
    /// 形状（6 行对 6 行）：
    ///
    /// ```text
    /// 左: A  x  </div>  </div>  <footer>  E
    /// 右: A  y  </div>  </div>  <footer>  E2
    /// ```
    ///
    /// `A` 是公共前缀；`<footer>` 唯一、是锚点，把区间切成"前半"和"后半"；
    /// 两个 `</div>` 重复出现，当不了锚点，正好落在**前半区间的尾部**——被当公共后缀
    /// 裁掉之后没人写回表里。真实那对文件丢的 6 行全是这种形状
    /// （`</DL>` / `\t</div>` / `\t\t}`，两侧同名、在文件里反复出现）。
    /// **唯一匹配行**：所有"两侧各只出现一次且配在一起"的 `Same` 行都要标上。
    #[test]
    fn every_unique_match_is_marked() {
        use crate::text::lines::Line;
        let mk = |v: &[&str]| -> Vec<Line> {
            v.iter().map(|x| Line::new(*x, crate::text::Eol::Lf)).collect()
        };
        // `dup` 出现两次 → 不是唯一行；`u1`、`u2` 各一次 → 都是锚。
        let l = mk(&["u1", "dup", "u2", "dup", "x"]);
        let r = mk(&["u1", "dup", "u2", "dup", "y"]);
        let g = align(&l, &r, &AlignOptions::default());
        let marked: Vec<u32> = g
            .iter()
            .filter(|r| r.anchor)
            .filter_map(|r| r.a.and_then(|s| s.file_no()))
            .collect();
        assert_eq!(marked, vec![1, 3], "只该标 u1、u2 两行");

        // 重复行即使配在一起也不标。
        let g2 = align(&mk(&["d", "d"]), &mk(&["d", "d"]), &AlignOptions::default());
        assert_eq!(g2.iter().filter(|r| r.anchor).count(), 0);
    }

    /// 真实夹具：标出来的行必须**真的**两侧各只出现一次；统计不许因标记而变。
    #[test]
    fn real_pair_marks_only_truly_unique_rows() {
        use std::collections::HashMap;
        let lp = std::env::var("PC_P0_L")
            .unwrap_or_else(|_| r"D://Tools//16其它//1 网址收藏//Hy网址大全（备份）.html".into());
        let rp = std::env::var("PC_P0_R")
            .unwrap_or_else(|_| r"D://Tools//16其它//1 网址收藏//Hy网址大全.html".into());
        let (Ok(lb), Ok(rb)) = (std::fs::read(&lp), std::fs::read(&rp)) else {
            eprintln!("跳过：夹具不在");
            return;
        };
        let l = crate::text::Lines::split(&String::from_utf8_lossy(&lb));
        let r = crate::text::Lines::split(&String::from_utf8_lossy(&rb));
        // 与会话默认同口径：`TextRules` 把 pair_min 带成 300（写死 AlignOptions::default()
        // 拿到的是 450，量出来的行数会多 18 行）。
        let opt = crate::TextRules::default().to_align_options();
        let g = align_slice_with(&l.lines, &r.lines, 0, &opt);
        let mut cl: HashMap<&str, u32> = HashMap::new();
        for x in &l.lines {
            *cl.entry(x.text.as_str()).or_insert(0) += 1;
        }
        let mut cr: HashMap<&str, u32> = HashMap::new();
        for x in &r.lines {
            *cr.entry(x.text.as_str()).or_insert(0) += 1;
        }
        let marked: Vec<(u32, u32)> = g
            .iter()
            .filter(|row| row.anchor)
            .filter_map(|row| Some((row.a?.file_no()?, row.b?.file_no()?)))
            .collect();
        assert!(!marked.is_empty(), "真夹具上不可能一个唯一行都没有");
        for (a, b) in &marked {
            let lt = &l.lines[*a as usize - 1].text;
            let rt = &r.lines[*b as usize - 1].text;
            assert_eq!(lt, rt, "锚点两侧必须同文");
            assert_eq!(cl[lt.as_str()], 1, "左侧这一行必须只出现一次");
            assert_eq!(cr[rt.as_str()], 1, "右侧这一行必须只出现一次");
        }
        // 新基准（2026-12-12 配对窄收之后）：3 对"结构上根本不搭"的从 `Changed`
        // 拆成"左独 + 右独"，所以行数 1170 → 1173、changed 88 → 85。
        // 段数仍是 65（拆的都在原段内），`same` 也不动。
        // 新基准（2026-12-12，pair_min=300 + 锚点之间不再按顺序硬配）：
        // 1195 = 176 相同 + 63 差异 + 166 左独 + 790 右独，段仍 65。
        // 新基准（2026-12-12：字符 LCS 相似度 + 1:1 一律配 + N:M 按相似度）：
        // 1173 = 176 相同 + 85 差异 + 144 左独 + 768 右独，段仍 65。
        assert_eq!(g.stats.rows, 1173);
        assert_eq!(
            (g.stats.same, g.stats.changed, g.stats.only0, g.stats.only1),
            (176, 85, 144, 768),
            "标记不许改统计"
        );
        eprintln!("真夹具唯一匹配行数 = {}", marked.len());
    }

    /// **地址不变量**（2026-12-12 统一）：块号一律**从 1 起**——整篇就是第 1 块。
    ///
    /// 以前整篇造 `block: 0`、分块造 `block: 1`，同一个字段两套起算，
    /// `shift`/`file_no`/`loc` 到处要记得减一。这条守着"不再出现 0"。
    /// `(1, z)` → 对齐表下标：地址栏输入行号跳转靠它。
    #[test]
    fn row_of_line_finds_the_row_for_z() {
        let l = lines(&["a", "b", "c"]);
        let r = lines(&["a", "x", "c"]);
        let g = align(&l, &r, &AlignOptions::default());
        assert_eq!(g.row_of_line(0, 1), Some(0));
        assert_eq!(g.row_of_line(0, 3), Some(2));
        assert_eq!(g.row_of_line(0, 9), None, "越界给 None");
        // 第二栏行号也能查（两侧行号不同时各查各的）。
        assert_eq!(g.row_of_line(1, 2), Some(1));
    }

    /// 锚点行号取出来就能当保存分段用（不用另存段的起止）。
    #[test]
    fn anchor_zs_are_the_segment_bounds() {
        let l = lines(&["a", "b", "c"]);
        let r = lines(&["a", "x", "c"]);
        let g = align(&l, &r, &AlignOptions::default());
        // `a` 与 `c` 两侧都唯一且配在一起 → 两个锚点；`b`/`x` 不相似 → 拆成独有。
        assert_eq!(g.anchor_zs(0), vec![1, 3]);
        assert_eq!(g.anchor_zs(1), vec![1, 3]);
    }

    #[test]
    fn every_address_block_starts_at_one() {
        let l = lines(&["a", "b", "c", "d"]);
        let r = lines(&["a", "b!", "c", "e"]);
        let g = align(&l, &r, &AlignOptions::default());
        let mut checked = 0usize;
        for row in g.iter() {
            for cell in [row.a, row.b].into_iter().flatten() {
                if let SideRef::Text(RowAddr::Blocked { block, .. }) = cell {
                    assert!(block >= 1, "地址块号必须 ≥ 1，实际 {block}");
                    checked += 1;
                }
            }
        }
        assert!(checked > 0, "至少有一条地址");
    }

    #[test]
    fn align_keeps_every_line_exactly_once() {
        // `x`→`x!`、`E`→`E!`：词相同（标点不算词），仍是"改过"，表 6 行。
        let l = lines(&["A", "x", "</div>", "</div>", "<footer>", "E"]);
        let r = lines(&["A", "x!", "</div>", "</div>", "<footer>", "E!"]);
        let g = align_slice_with(&l, &r, 0, &session_opts());
        let cov = g.coverage(l.len(), r.len());
        assert!(
            cov.is_exact(),
            "对齐表丢了行：{}（表共 {} 行，示范：{} / {}）",
            cov.summary(),
            g.len(),
            l.len(),
            r.len()
        );
        assert_eq!(g.len(), 6, "两侧各 6 行，配完还是 6 行");
    }

    /// 真夹具：`Hy网址大全（备份）.html`（405 行 LF）对 `Hy网址大全.html`（1029 行 CRLF）。
    ///
    /// 真实大文件夹具（405 行对 1029 行）：路径只从 `PC_P0_L` / `PC_P0_R` 取，
    /// 没设或文件不在就跳过——**源码里不写任何本机路径**（公开仓不能带个人目录）。
    #[test]
    fn real_pair_loses_no_line() {
        let (Ok(lp), Ok(rp)) = (std::env::var("PC_P0_L"), std::env::var("PC_P0_R")) else {
            eprintln!("skip real_pair_loses_no_line: set PC_P0_L / PC_P0_R to the fixture pair");
            return;
        };
        let (Ok(lb), Ok(rb)) = (std::fs::read(&lp), std::fs::read(&rp)) else {
            eprintln!("skip real_pair_loses_no_line: fixture missing ({lp} / {rp})");
            return;
        };
        let l = crate::text::lines::Lines::split(&String::from_utf8_lossy(&lb)).lines;
        let r = crate::text::lines::Lines::split(&String::from_utf8_lossy(&rb)).lines;
        assert_eq!((l.len(), r.len()), (405, 1029), "夹具本身变了？");

        let g = align_slice_with(&l, &r, 0, &session_opts());
        let cov = g.coverage(l.len(), r.len());
        assert!(
            cov.is_exact(),
            "对齐表丢了行：{}（表 {} 行 / 相同 {} 差异 {} 左独 {} 右独 {} 段 {}）",
            cov.summary(),
            g.len(),
            g.stats.same,
            g.stats.changed,
            g.stats.only0,
            g.stats.only1,
            g.stats.groups
        );
        // 统计与行表必须自洽：**每一侧的行数都要跟自己的文件对上**。
        //
        // 这里不钉具体的 1164/170 —— 那张表是**丢过行**的数，把缺的行补回来它必然变
        // （补回来的 6 对两侧同文，所以是 +6 行 same）。钉住"自洽"才不会把错的数当基准。
        let st = g.stats;
        assert_eq!(
            st.same + st.changed + st.only0,
            l.len(),
            "左侧行数对不上：{}",
            cov.summary()
        );
        assert_eq!(
            st.same + st.changed + st.only1,
            r.len(),
            "右侧行数对不上：{}",
            cov.summary()
        );
        eprintln!(
            "基准：{} 行 / 相同 {} 差异 {} 左独 {} 右独 {} 段 {}",
            g.len(),
            st.same,
            st.changed,
            st.only0,
            st.only1,
            st.groups
        );
    }
}
