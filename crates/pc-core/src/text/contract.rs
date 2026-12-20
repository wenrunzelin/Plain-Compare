//! **层间数据契约**（2026-12-13 草案，未接线）。
//!
//! ## 为什么要有这个文件
//!
//! 层与层之间**只交流数据**：不接管对方对象，也不做"trait 注入"式的假解耦
//! （把"知道 `Line` 类型"换成"知道文件模块的取数协议"，依赖还在）。
//! 所以两侧都不 import 对方，只 import 这里。
//!
//! ```text
//!  文件模块 ──实现 RowText / Facts / Persist──┐
//!                                            ├── 只依赖 contract ── 控制器（只登记）
//!  对齐模块 ──实现 Aligner───────────────────┘
//! ```
//!
//! ## 里面放三类东西
//!
//! 1. **数据**（值对象，可自由拷贝）：[`Addr`] / [`Kind`] / [`Span`] / [`RowIn`] /
//!    [`Pair`] / [`AlignResult`] / [`FileFacts`] / [`EditPlan`]；
//! 2. **服务签名**（能力）：[`RowText`] / [`Facts`] / [`Persist`] / [`Aligner`]；
//! 3. **规则的文字**：谁能调谁、什么条件下给、什么永远不给（见各 trait 的文档）。
//!
//! ## 三条硬规矩
//!
//! - **内部结构不出门**：`AlignGrid` / `RowScript` / `Lines` / `Vec<Line>` 一律不在
//!   任何签名里出现；对外只有投影（[`RowIn`] / [`ViewSlice`] / [`AlignResult`]）。
//! - **状态只能经命令改变**：[`Persist::persist`] / [`Aligner`] 的编辑类方法都带
//!   `base_rev`，不匹配就 `Err(Stale)`，一个字节不动。
//! - **失败也是契约**：`None`（没有这一行）、`Err`（拒绝）、`Stale`（陈旧）语义分开，
//!   不许拿空串/空表代替。
//!
//! ## 栏名字：内部只有 0 / 1，左右只属于显示（2026-12-13 定）
//!
//! - **内部一律用名字**：数据身份是 `0` / `1`（或 `a` / `b`、"第一栏/第二栏"），
//!   `Pair{a,b}`、`CellOut`、事件里的 `side`、命令里的 `side` 全是名字；
//! - **只有显示层才翻译成"左/右"**：`shown` / `side_shown` 这类字段**只属于视图**，
//!   别的层不许出现 `is_left: bool` 这种参数——那是"名字"与"位置"混成一个变量；
//! - **左右交换不改名字**：`flip`/swap 只改 `shown`，`rev`、`facts`、`counts`、
//!   地址、配对、锚点**一样都不动**；交换后同一行的地址仍然是原来的 `(y,z)`；
//! - **谁被操作，由栏自己报名字**：命令与事件带 `side: usize`（0/1），
//!   不许写"操作了左边"；消费方按名字处理，翻译发生在视图那一次；
//! - 例外一：`pc_core::gap::Side::{Left,Right}` 是**IO 物理侧**（读者/块），
//!   允许存在；但进入契约前必须换成 `0/1`，不许把 `Side` 泄进 `Pair`/`Stream`/`RowIn`；
//! - 例外二：**文件夹比较页的 `has_left/has_right` 暂不动**（2026-12-13）——
//!   那边的左右是真的屏幕两半，交换目前不影响正确性；出安装包前统一校验一次，
//!   真到"不改就不对"再改。文本比较页不享受这条例外。
//!
//! 判据：本文件（非注释）里 `left`/`right` 计数 = 0；
//! 交换判据见 `--diag-dispatch swap_sides` 六条对照（shown 翻，其余不动）。
//!
//! **历史教训**（"左右糊在一起"时按下的葫芦）：`side == 1` 时行内区间按"本侧/对侧"
//! 取，配成反的；`left_text/right_text` 按位置传，调用方传反了也编得过；
//! 交换左右后统计/地址跟着变。三次都是同一个病：**名字与位置混在一个变量里**。
//! 所以这条不是风格，是判据。
//!
//! ## 线程模型（2026-12-13 定，改它要动所有实现）
//!
//! - `Arc<Lines>` 与 `AlignTable` 是**只读共享**：`Send + Sync`，可跨线程读；
//! - `Doc`、`PageSession`、视图：**只在 UI ��程**（内部有 `Rc`/`RefCell` 一类非 `Sync` 状态）；
//! - 后台线程只允许做"解码 + 切行"这类**不碰编辑覆盖**的活；
//! - `rev` 单调 +1，**不重用、不回退**：消费方靠"变了"判断，不靠具体数值。
//!
//! ## 演进规则
//!
//! - 加字段：`#[non_exhaustive]` 的结构 + 默认值，旧代码不改也能编；
//! - 删字段：先标 `deprecated` 放两版，再删；
//! - 不改既有字段的语义；改语义 = 换新字段名。

/// 行尾是**中立词表**的一部分：契约用它，文件模块也用它（`Lines` 原样 re-export）。
///
/// 之所以在契约里 re-export 而不是 `use`：`RowIn.eol`、`FileFacts.eol_summary`、
/// `Stream` 的调用方都要写这个类型；契约若不给出口，别人就得回头 import 文件模块的路径。
pub use crate::eol::Eol;

/// 行地址：**`(y, z)`**。
///
/// - `y` = 块号，**从 1 起**；整篇时恒为 1，**不显示给用户**；
/// - `z` = 块内行号，**从 1 起**（与用户看到的行号一致）。
///
/// ⚠ 不变量：`y >= 1`。`Loc`（编辑坐标）是 0 起，两者只在
/// 地址转换处换算，别处不许再各算一遍。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Addr {
    pub y: u32,
    pub z: u32,
}

impl Addr {
    /// 整篇的第 `z` 行（`z` 1 起）。
    pub const fn line(z: u32) -> Self {
        Self { y: 1, z }
    }

    /// 给用户看的行号（`y` 不显示）。
    pub const fn file_no(self) -> u32 {
        self.z
    }

    /// 是不是整篇（第 1 块）。
    pub const fn is_whole(self) -> bool {
        self.y == 1
    }
}

/// 一条对齐行的结论。
///
/// 只有五个值，**没有"左/右"**：`0` / `1` 是数据身份，屏幕左右由显示层决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// 两侧同文（按当前开关算）。
    Same,
    /// 两侧都有、内容不同，且相似度够（见 `pair_min`）。
    Changed,
    /// 只有 0 那一侧有。
    Only0,
    /// 只有 1 那一侧有。
    Only1,
    /// 两侧都没有：行间编辑的过渡行，只允许活在一次事务内部。
    Blank,
}

impl Kind {
    pub const fn is_diff(self) -> bool {
        !matches!(self, Self::Same | Self::Blank)
    }
}

/// 一段字节区间 `[start, end)`（坐标系：**该行文本**，不是全文件）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
    pub const fn len(self) -> usize {
        self.end.saturating_sub(self.start)
    }
    pub const fn is_empty(self) -> bool {
        self.end <= self.start
    }
}

/// **一件文件的某一行**（投影，只读、借用）。
///
/// 这是文件模块对外的唯一"正文形状"：`text` 与 `eol` 分开，
/// 因为行尾是**文件格式**、不是内容（忽略行尾的开关靠它）。
#[derive(Debug, Clone, Copy)]
pub struct RowIn<'a> {
    /// 这一行在**文件里的地址**。带着它，调用方给一串值就能对上号，
    /// 不需要再传"这些值从第几行开始"或者把提供者本身交出去。
    pub addr: Addr,
    pub text: &'a str,
    pub eol: Eol,
}

/// **一条对齐行**（投影，不含文本）。
///
/// 文本不在这里：对齐层只说"哪一行的地址配哪一行的地址"，正文由消费方按地址去取。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pair {
    pub a: Option<Addr>,
    pub b: Option<Addr>,
    pub kind: Kind,
    /// 不重要差异（开了忽略空白后，去掉空白其实一样）。
    pub minor: bool,
    /// 两侧都只出现一次、且配在一起（分块拼接/增量重比当锚点用）。
    pub anchor: bool,
}

/// 对齐统计。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Stats {
    pub rows: usize,
    pub same: usize,
    pub changed: usize,
    pub only0: usize,
    pub only1: usize,
    pub minor: usize,
    pub groups: usize,
    /// 这一版是不是"粗粒度降级"出来的（超预算时整段按缺行处理）。
    pub coarse: bool,
}

/// **对齐结果**（投影，值语义）。
///
/// `rev` 是这一份结果的版本：每次重算/重判 +1。消费方缓存它时要连 `rev` 一起记。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlignResult {
    pub pairs: Vec<Pair>,
    pub stats: Stats,
    /// 差异段：**对齐行下标**的极大连续串，闭开区间 `[start, end)`。
    pub groups: Vec<(usize, usize)>,
    pub rev: u64,
}

/// 文件事实（页级"小本子"的条目；**不是正文**）。
///
/// 这些是"文件是什么样"的事实，与"内容是什么"分开：编码、字节数、行尾汇总、
/// 只读、mtime 都在这儿；正文一律按地址向 [`RowText`] 要。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct FileFacts {
    /// 打开时的路径（两侧各一份；同一对文件的身份）。
    pub path: String,
    /// 产出它的插件 id（写回要找回同一个实现）。
    pub plugin: String,
    pub bytes: u64,
    pub lines: u32,
    pub encoding: Encoding,
    pub has_bom: bool,
    /// ANSI 的代码页（写回原样交回；`None` = 非 ANSI 或解不出来）。
    pub codepage: Option<u32>,
    /// **行尾汇总**（不是逐行）：`[(Eol, 条数)]`。
    ///
    /// 逐行的行尾权威在**行值**（`RowIn::eol`）——小本子不装逐行细节
    /// （2026-12-11 定的口径）。这里只回答"这份文件混没混行尾"。
    pub eol_summary: Vec<(Eol, u32)>,
    pub readonly: bool,
    pub mtime_ns: i128,
}

/// 编码（**打开时判定一次，写回按它**，不重新猜）。
///
/// 为什么单开 `Utf16*NoBom` 两档：写盘要按原样还原——打开→不改→保存，
/// 字节必须不变；复用带 BOM 的档会给文件凭空补两个字节。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Utf16LeNoBom,
    Utf16BeNoBom,
    /// 无 BOM、非 UTF-8：按系统 ANSI 处理（代码页见 `FileFacts::codepage`）。
    Ansi,
}

impl Encoding {
    /// 稳定键名（进 dump；显示文案在语言表 `enc.*`）。
    pub const fn key(self) -> &'static str {
        match self {
            Self::Utf8 => "utf8",
            Self::Utf8Bom => "utf8_bom",
            Self::Utf16Le => "utf16le",
            Self::Utf16Be => "utf16be",
            Self::Utf16LeNoBom => "utf16le_nobom",
            Self::Utf16BeNoBom => "utf16be_nobom",
            Self::Ansi => "ansi",
        }
    }
}

impl FileFacts {
    /// 由 IO 元信息造一份（行数与行尾汇总随后由文件模块按行表补）。
    ///
    /// 为什么要有这个而不是让外面写字面量：`FileFacts` 带 `#[non_exhaustive]`，
    /// **跨 crate 不许用字面量构造**（加字段时会把别人的构造点全打破）。
    pub fn from_meta(meta: FileMeta) -> Self {
        Self {
            path: meta.path,
            plugin: meta.plugin,
            bytes: meta.bytes,
            lines: 0,
            encoding: meta.encoding,
            has_bom: meta.has_bom,
            codepage: meta.codepage,
            eol_summary: Vec::new(),
            readonly: meta.readonly,
            mtime_ns: meta.mtime_ns,
        }
    }

    /// 换 mtime（保存成功后重报用；不改其它事实）。
    pub fn with_mtime_ns(mut self, ns: i128) -> Self {
        self.mtime_ns = ns;
        self
    }

    /// 换字节数（保存/重读后文件大小变了）。
    pub fn with_bytes(mut self, bytes: u64) -> Self {
        self.bytes = bytes;
        self
    }

    /// 换原始行数（打开时的行数；编辑后的"现在几行"不写这里）。
    pub fn with_lines(mut self, lines: u32) -> Self {
        self.lines = lines;
        self
    }

    /// 换行尾汇总（`[(行尾, 条数)]`，只放出现过的）。
    pub fn with_eol_summary(mut self, summary: Vec<(Eol, u32)>) -> Self {
        self.eol_summary = summary;
        self
    }

    /// 主导行尾（新增的行用它）；全空时给 `None`。
    pub fn dominant(&self) -> Eol {
        let mut best: Option<(Eol, u32)> = None;
        for (e, n) in &self.eol_summary {
            if *n == 0 || *e == Eol::None {
                continue;
            }
            if best.map(|(_, b)| *n > b).unwrap_or(true) {
                best = Some((*e, *n));
            }
        }
        best.map(|(e, _)| e).unwrap_or(Eol::None)
    }

    /// 行尾是不是混着的（状态栏要说"混合"，不能只报主导那种）。
    ///
    /// `Eol::None` 只在最后一行出现，不参与判断——否则"以 LF 结尾且末尾无换行"
    /// 的普通文件会被判成混合。
    pub fn is_mixed(&self) -> bool {
        self.eol_summary
            .iter()
            .filter(|(e, n)| *e != Eol::None && *n > 0)
            .count()
            > 1
    }
}

/// 打开那一刻的元信息（IO 侧给，纯函数用它造 [`FileFacts`]）。
#[derive(Debug, Clone, Default)]
pub struct FileMeta {
    pub path: String,
    pub plugin: String,
    pub bytes: u64,
    pub encoding: Encoding,
    pub has_bom: bool,
    pub codepage: Option<u32>,
    pub readonly: bool,
    pub mtime_ns: i128,
}

/// 一次编辑操作的**最小单位**（文件行地址，不是对齐行下标）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineOp {
    /// 把原行改成新文本（行尾沿用原行）。
    Replace { at: Addr, text: String },
    /// 删掉原行。
    Delete { at: Addr },
    /// 在某条原行之后插入若干行；`None` = 文件开头。
    ///
    /// `eol` 由调用方**明确给出**（反映用户那一笔的原始面貌），
    /// 不许文件模块按"主导行尾"猜——混排文件里猜错就是把只读的地方改坏了。
    InsertAfter {
        at: Option<Addr>,
        texts: Vec<String>,
        eol: Eol,
    },
}

/// **写回计划**：对齐模块组装，控制器转交，文件模块执行。
///
/// `base_rev` 是组装时看到的文件内容版本；执行时对不上就 `Err(Stale)`，
/// 一个字节都不写（防"边改边被外部改"）。
///
/// ## 三条语义（缺一条就不是流式）
///
/// 1. **稀疏**：只列**改动**。没列到的原行 = 原样保留——文件模块按自己的
///    `origin`（行首字节）**按字节搬**，不解码、不重编码、不复制到内存里再写。
///    所以计划里永远不携带"未改的正文"，大文件也不会多占一份。
/// 2. **最终值**：同一地址**最多一条** op，且是**最终**文本。
///    用户反复改同一行、撤销栈/日志里有多条时，**对齐模块负责挑最终那条**
///    （它知道编辑器此刻的脏行是哪一行，也知道哪条是最后的）——
///    这就是"脏行数据必须由对齐模块挑选"的原因。
/// 3. **有序**：`ops` 按原文件行地址升序；同一锚后的多次插入按出现顺序。
///    文件模块因此可以**顺序流**一遍写完，不需要倒查、不需要随机访问。
///
/// ## 执行形态（流式）
///
/// ```text
/// for 原文件每一行（按 origin 递增）:
///     该行被 Delete  → 跳过
///     该行被 Replace → 写新文本（行尾沿用原行）
///     该行之后有 InsertAfter → 逐个写插入行（行尾由 op 指定）
///     否则          → 按 [origin, 下一行 origin) 原样搬字节
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditPlan {
    pub base_rev: u64,
    pub ops: Vec<LineOp>,
    /// **分段由对齐模块给**（2026-12-13 搭档定）。
    ///
    /// 只有对齐模块知道"比较时是怎么分段的"：锚点在哪、哪些段全是 `Same`、
    /// 哪些段编辑集中。按它的分段组装，才不会出现"全篇不碎、某一段碎得没法高效组装"。
    ///
    /// 文件模块**不做启发式**，只按这张表执行；空表由 [`EditPlan::save_shape`]
    /// 回退到默认启发式（没有更准信息时的兜底）。
    pub regions: Vec<RegionShape>,
}

/// **真空段阈值**（按行数）：连续未改 ≥ 这数行就是一段"真空"。
///
/// 真空段**根本不组装**：只给一段 `Kept` 地址范围，落盘时按字节搬。
pub const QUIET_ROWS: u32 = 100;

/// **段内密度阈值**（按行数）：编辑区里脏行占比 ≥ 1/3 就整段重写。
///
/// 按行：IO 成本是"每行一次定位/写"；脏行长度差异极大（一行 CSS 几千字节、
/// 一行 `}` 一字节），按字节比会误判。
/// 不按全篇占比：全篇可能只有 2% 脏，但脏行挤在 200 行里——那 200 行会碎成
/// 上百个小段，稀疏反而最慢。**判定按段做**。
pub const REGION_PCT: u32 = 33;

/// 一个编辑区的行数上限：超过就退回稀疏（缓冲整段会占内存）。
pub const REGION_MAX_ROWS: u32 = 4000;

/// 值得"整段重写"的**最少脏行数**：少于它一律稀疏。
///
/// 道理：3 行以下的编辑，稀疏撑死十几次小写；缓冲要先读一遍再拼，
/// 反而更贵。"密集"只对**成片**的编辑有意义。
pub const REGION_MIN_DIRTY: usize = 4;

/// 闭区间 `[from, to]`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowRange {
    pub from: Addr,
    pub to: Addr,
}

impl RowRange {
    pub fn rows(self) -> u32 {
        self.to.z.saturating_sub(self.from.z) + 1
    }
}

/// 一段怎么处理。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionMode {
    /// 真空：一个 `Kept` 搬过去，不组装、不进内存。
    Copy,
    /// 稀疏：段内逐行替换/跳过。
    Sparse,
    /// 整段重写：段内太碎，读进来拼一遍再一次性写出。
    Buffered,
}

/// 一段的判定结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegionShape {
    pub range: RowRange,
    pub dirty: usize,
    pub mode: RegionMode,
}

/// 一次保存的**分段账**（纯数据）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SaveShape {
    pub dirty: usize,
    pub total: u32,
    pub regions: Vec<RegionShape>,
}

impl SaveShape {
    pub fn quiet_regions(&self) -> usize {
        self.regions.iter().filter(|r| r.mode == RegionMode::Copy).count()
    }
    pub fn buffered_regions(&self) -> usize {
        self.regions.iter().filter(|r| r.mode == RegionMode::Buffered).count()
    }
    pub fn is_quiet(&self) -> bool {
        self.dirty == 0
    }
}

/// 写回流块的落盘形态（由 Doc 按分段账给，文件模块照做）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteMode {
    /// 稀疏：按序"搬一段 / 写一段"，原地写。
    Sparse,
    /// 整篇重写：写临时文件再原子替换（脏行太密时）。
    WholeRewrite,
}

/// **写回流块**：Doc 算好，文件模块只按序执行。
///
/// 为什么不再用"行级计划"（`EditPlan`）：文件模块不该理解行号、行尾、对齐下标，
/// 它只需要"从源文件的哪几个字节搬过来"和"这几段字节写下去"。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stream {
    pub base_rev: u64,
    /// 按源文件字节顺序排列；`Copy` 与 `Text` 交替。
    pub ops: Vec<StreamOp>,
    pub mode: WriteMode,
}

/// 一个流块。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamOp {
    /// 从源文件原样搬一段（未改的行，含行尾）。
    Copy { from: u64, len: u64 },
    /// 写一段新字节（改过的行 / 插入的行，含行尾）。
    Text { bytes: Vec<u8> },
}

/// 流块不自洽（Doc 算错了，不是文件的问题）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamErr {
    /// `Copy` 越出源文件范围。
    OutOfRange { from: u64, len: u64 },
    /// `Copy` 没有按源偏移递增（会写出乱序文件）。
    NotOrdered { prev_end: u64, from: u64 },
    /// 流为空，且源文件非空（什么都没写 = 会截断文件）。
    Empty,
}

impl Stream {
    /// **整篇原样搬**（未编辑时的保存）：一个 `Copy` 覆盖全文件。
    pub fn whole_copy(bytes: u64, base_rev: u64) -> Self {
        Self {
            base_rev,
            ops: vec![StreamOp::Copy { from: 0, len: bytes }],
            mode: WriteMode::WholeRewrite,
        }
    }

    /// 自洽检查：`Copy` 有序、不重叠、不越界；空流只允许源文件为空。
    pub fn validate(&self, source_len: u64) -> Result<(), StreamErr> {
        if self.ops.is_empty() {
            return if source_len == 0 { Ok(()) } else { Err(StreamErr::Empty) };
        }
        let mut prev_end: Option<u64> = None;
        for op in &self.ops {
            if let StreamOp::Copy { from, len } = op {
                if from.saturating_add(*len) > source_len {
                    return Err(StreamErr::OutOfRange { from: *from, len: *len });
                }
                if let Some(pe) = prev_end {
                    if *from < pe {
                        return Err(StreamErr::NotOrdered { prev_end: pe, from: *from });
                    }
                }
                prev_end = Some(from.saturating_add(*len));
            }
        }
        Ok(())
    }

    /// 这份流大概会写出多少字节（判据/日志用）。
    pub fn out_len(&self) -> u64 {
        self.ops
            .iter()
            .map(|op| match op {
                StreamOp::Copy { len, .. } => *len,
                StreamOp::Text { bytes } => bytes.len() as u64,
            })
            .sum()
    }
}

/// 计划本身不自洽（对齐模块组装错了，不是文件的问题）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanErr {
    /// 同一地址出现多次：说明没挑"最终值"。
    DuplicateAddr(Addr),
    /// 没按地址升序：文件模块没法一遍流式写完。
    Unsorted { prev: Addr, at: Addr },
    /// 锚不合法（`at` 比前一条还小之类）。
    BadAnchor { at: Addr },
}

impl EditPlan {
    /// 带**默认启发式**分段构造（没有更准的分段时用；对齐模块应当给"按锚点切"的）。
    pub fn new(base_rev: u64, ops: Vec<LineOp>, total: u32) -> Self {
        let mut p = Self {
            base_rev,
            ops,
            regions: Vec::new(),
        };
        p.regions = p.regions_from_ops(total);
        p
    }

    /// 这份计划**动了多少行**（`Replace` / `Delete` 的不同地址数；插入不算）。
    pub fn dirty_rows(&self) -> usize {
        let mut v: Vec<Addr> = Vec::new();
        for op in &self.ops {
            if let LineOp::Replace { at, .. } | LineOp::Delete { at } = op {
                if !v.contains(at) {
                    v.push(*at);
                }
            }
        }
        v.len()
    }

    /// **按锚点分段**（对齐模块应当用这一条）。
    ///
    /// `marks` 是这一侧**唯一匹配行**的行号（`z` 升序，来自 `AlignRow.anchor`）。
    /// 两个锚点之间自然成段，不用另存"段的起止"——这正是 2026-12-13 定下的口径。
    ///
    /// 处理规则：
    /// - 段内没有脏行 → **真空**（相邻的真空段会合并成一段，避免切成碎片）；
    /// - 段内有脏行 → 按密度判 `Sparse` / `Buffered`（常量同 [`REGION_PCT`] 那一套）。
    ///
    /// 锚点只在"两侧都唯一且配在一起"的行上出现，所以段内可能很长——
    /// 长段里零散几处编辑走稀疏，成片编辑走整段重写；判定天然按**内容**走，
    /// 不靠"隔多少行算真空"这种猜法。
    pub fn regions_from_marks(&self, marks: &[u32], total: u32) -> Vec<RegionShape> {
        let mut dirty: Vec<u32> = Vec::new();
        for op in &self.ops {
            if let LineOp::Replace { at, .. } | LineOp::Delete { at } = op {
                if !dirty.contains(&at.z) {
                    dirty.push(at.z);
                }
            }
        }
        dirty.sort_unstable();
        let mut regions: Vec<RegionShape> = Vec::new();
        if total == 0 {
            return regions;
        }

        // 段边界：1 起，锚点行收尾，最后一段到 total。
        let mut bounds: Vec<u32> = Vec::new();
        for z in marks {
            if *z >= 1 && *z <= total && bounds.last() != Some(z) {
                bounds.push(*z);
            }
        }
        bounds.push(total);

        let mut cursor = 1u32;
        for end in bounds {
            if end < cursor {
                continue;
            }
            let rows = end - cursor + 1;
            let n = dirty.iter().filter(|z| **z >= cursor && **z <= end).count();
            let mode = if n == 0 {
                RegionMode::Copy
            } else {
                let dense = n >= REGION_MIN_DIRTY && (n as u32) * 100 >= rows * REGION_PCT;
                if dense && rows <= REGION_MAX_ROWS {
                    RegionMode::Buffered
                } else {
                    RegionMode::Sparse
                }
            };
            // 相邻的真空段合并：两块都没编辑，就是一块真空。
            if let Some(last) = regions.last_mut() {
                if last.mode == RegionMode::Copy && mode == RegionMode::Copy {
                    last.range.to = Addr::line(end);
                    cursor = end + 1;
                    continue;
                }
            }
            regions.push(RegionShape {
                range: RowRange {
                    from: Addr::line(cursor),
                    to: Addr::line(end),
                },
                dirty: n,
                mode,
            });
            cursor = end + 1;
        }
        regions
    }

    /// 默认启发式分段（**只在计划没带分段、又没有锚点时用**）。
    pub fn regions_from_ops(&self, total: u32) -> Vec<RegionShape> {
        let mut dirty: Vec<u32> = Vec::new();
        for op in &self.ops {
            if let LineOp::Replace { at, .. } | LineOp::Delete { at } = op {
                if !dirty.contains(&at.z) {
                    dirty.push(at.z);
                }
            }
        }
        dirty.sort_unstable();
        let mut regions: Vec<RegionShape> = Vec::new();
        if total == 0 {
            return regions;
        }
        if dirty.is_empty() {
            regions.push(RegionShape {
                range: RowRange { from: Addr::line(1), to: Addr::line(total) },
                dirty: 0,
                mode: RegionMode::Copy,
            });
            return regions;
        }
        let mut groups: Vec<(u32, u32)> = Vec::new();
        let mut cur = (dirty[0], dirty[0]);
        for &z in &dirty[1..] {
            if z.saturating_sub(cur.1) > QUIET_ROWS {
                groups.push(cur);
                cur = (z, z);
            } else {
                cur.1 = z;
            }
        }
        groups.push(cur);

        let mut cursor = 1u32;
        for (first, last) in groups {
            if first > cursor {
                regions.push(RegionShape {
                    range: RowRange { from: Addr::line(cursor), to: Addr::line(first - 1) },
                    dirty: 0,
                    mode: RegionMode::Copy,
                });
            }
            let rows = last - first + 1;
            let n = dirty.iter().filter(|z| **z >= first && **z <= last).count();
            let dense = n >= REGION_MIN_DIRTY && (n as u32) * 100 >= rows * REGION_PCT;
            regions.push(RegionShape {
                range: RowRange { from: Addr::line(first), to: Addr::line(last) },
                dirty: n,
                mode: if dense && rows <= REGION_MAX_ROWS {
                    RegionMode::Buffered
                } else {
                    RegionMode::Sparse
                },
            });
            cursor = last + 1;
        }
        if cursor <= total {
            regions.push(RegionShape {
                range: RowRange { from: Addr::line(cursor), to: Addr::line(total) },
                dirty: 0,
                mode: RegionMode::Copy,
            });
        }
        regions
    }

    /// 分段账（判据/性能账看）：**优先用计划自带的分段**，没有才回退默认启发式。
    pub fn save_shape(&self, total: u32) -> SaveShape {
        SaveShape {
            dirty: self.dirty_rows(),
            total,
            regions: if self.regions.is_empty() {
                self.regions_from_ops(total)
            } else {
                self.regions.clone()
            },
        }
    }

    /// **组装后、转交前**的校验（控制器会先调一次）。
    ///
    /// 它守的正是"稀疏 + 最终值 + 有序"三条：任何一条破了，
    /// 文件模块只能退化成"整篇重写"或写出坏文件，两种都不该发生。
    pub fn validate(&self) -> Result<(), PlanErr> {
        let mut prev: Option<Addr> = None;
        let mut seen: Vec<Addr> = Vec::new();
        for op in &self.ops {
            let at = match op {
                LineOp::Replace { at, .. } | LineOp::Delete { at } => Some(*at),
                LineOp::InsertAfter { at, .. } => *at,
            };
            let Some(at) = at else { continue };
            if seen.contains(&at) && matches!(op, LineOp::Replace { .. } | LineOp::Delete { .. }) {
                return Err(PlanErr::DuplicateAddr(at));
            }
            if let Some(p) = prev {
                if at < p {
                    return Err(PlanErr::Unsorted { prev: p, at });
                }
            }
            seen.push(at);
            prev = Some(at);
        }
        // 分段表（若给了）必须从 1 起、首尾相接。
        let mut expect = 1u32;
        for r in &self.regions {
            if r.range.from.z != expect {
                return Err(PlanErr::BadAnchor { at: r.range.from });
            }
            if r.range.to.z < r.range.from.z {
                return Err(PlanErr::BadAnchor { at: r.range.to });
            }
            expect = r.range.to.z.saturating_add(1);
        }
        Ok(())
    }
}

/// **变了什么**（协调用的事件）。只描述范围，不带业务含义。
///
/// 由**做事的一方**报告：写回由文件模块报（它知道自己改了哪几行），
/// 重读由文件模块报；控制器只转发，不自己推断。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Changed {
    /// 内容变了：`[from, to]` 这些地址可能受影响（行数没变）。
    Rows { from: Addr, to: Addr },
    /// 行数变了（插入 / 删除 / 外部重读）：所有以行号为键的缓存作废。
    Structure,
    /// 只有事实变了（只读、mtime、编码）：内容缓存不用丢。
    Facts,
}

/// 写回成功后的回报。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Persisted {
    pub rev: u64,
    /// 写完后的事实（等价 reload 一次：不重报，"外部改过"检测每次保存后误报）。
    pub facts: FileFacts,
    /// 这次写回改了哪一类——由实现方判断并报告，控制器只转发。
    pub changed: Changed,
    /// 这次保存的**分段账**（真空几段、稀疏几段、缓冲几段）。
    pub shape: SaveShape,
}

/// 重判结果（增量）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reconciled {
    pub start: usize,
    pub end: usize,
    /// 结论真的变了的行数（界面据此决定要不要重画）。
    pub changed: usize,
}

/// 视图里的一格（**成品**：文本 + 结论 + 行内区间都已算好）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CellOut {
    pub addr: Option<Addr>,
    /// 给用户看的行号；缺行 / 插入行是 `None`。
    pub no: Option<u32>,
    pub text: String,
    /// 行内差异区间（字节，落在 `text` 上）。
    pub spans: Vec<Span>,
    pub minor: bool,
}

/// **状态栏要的对齐结果**（2026-12-14 搭档要求：状态栏经门面取数，不许去摸表）。
///
/// 数字都来自同一张表、同一版本；`diff` 是"有差异的行数"（= changed + only0 + only1）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Status {
    /// 对齐表总行数（= `countRows()`）。
    pub total: usize,
    pub same: usize,
    pub changed: usize,
    /// 有差异的总行数：改变 + 仅第 0 栏 + 仅第 1 栏。
    pub diff: usize,
    pub only0: usize,
    pub only1: usize,
    /// 次要差异行数（只差空白；不进导航条，但状态栏要报）。
    pub minor: usize,
    /// 差异段数（= `bands().len()`）。
    pub groups: usize,
    /// 这一版是不是粗粒度降级出来的。
    pub coarse: bool,
}

impl From<Stats> for Status {
    fn from(s: Stats) -> Self {
        Self {
            total: s.rows,
            same: s.same,
            changed: s.changed,
            diff: s.changed + s.only0 + s.only1,
            only0: s.only0,
            only1: s.only1,
            minor: s.minor,
            groups: s.groups,
            coarse: s.coarse,
        }
    }
}

/// 覆盖审计：每侧**每个文件行号恰好出现一次**才算精确。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Audit {
    /// 没在表里出现的行号（1 起），按侧：`[第0栏, 第1栏]`。
    pub missing: [Vec<u32>; 2],
    /// 出现不止一次的行号（同一行被配了两次）。
    pub dup: [Vec<u32>; 2],
}

impl Audit {
    pub fn is_exact(&self) -> bool {
        self.missing.iter().chain(self.dup.iter()).all(|v| v.is_empty())
    }
}

/// 诊断转储的一行：`i / kind / a / b / anchor`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowDump {
    pub row: usize,
    pub kind: Kind,
    pub a: Option<Addr>,
    pub b: Option<Addr>,
    pub anchor: bool,
}

/// 插行位置：锚点行之前 / 之后（锚点是**对齐行下标**，视图手里的坐标）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertWhere {
    Before,
    After,
}

/// 删行失败：只有两栏都缺行时才能从表里去掉（不然会丢内容）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteErr {
    LeftPresent,
    RightPresent,
    BothPresent,
}

/// 编辑口失败。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowErr {
    /// 这一格不存在（缺行）而命令需要"有地址"——不许凭空造一个地址。
    NoAddress { row: usize, side: usize },
    /// 行下标越界。
    OutOfRange { row: usize },
}

/// **差异段**：导航条色块、`F7` 跳段的单位（`from..to` 半开区间，按对齐行下标）。
///
/// `class`：`0` = 有改动、`1` = 仅第 0 栏、`2` = 仅第 1 栏。`bands()` 里是逻辑段摘要
/// （混合段有改过归 0）；`band_parts()` 里是着色块的实际类型。不是左右；左右交换不改变它。
///
/// **不单独成段**：只差空白等"不重要差异"（`minor`）不出段——导航条不表示，
/// 但主窗口行内标记与单行框必须显示。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Band {
    pub from: usize,
    pub to: usize,
    pub class: u8,
}

/// 视图的一窗（`base` 起、若干行）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ViewSlice {
    pub base: usize,
    pub rows: Vec<ViewPair>,
}

/// 视图里的一行：两格 + 结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewPair {
    pub a: Option<CellOut>,
    pub b: Option<CellOut>,
    pub kind: Kind,
}

impl Default for ViewPair {
    fn default() -> Self {
        Self {
            a: None,
            b: None,
            kind: Kind::Blank,
        }
    }
}

/// 拒绝的原因（必须分开，不能都变成"没有数据"）。
///
/// F2-8：`Io` 不再扛裸字符串，改扛结构化 [`crate::IoCause`]；
/// 每个变体有稳定编号与文案键（见 [`crate::AppError`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveErr {
    /// 只读（文件系统属性 / 会话强制只读）。
    ReadOnly,
    /// 超过上限（PlainCompare：128 MB），只有事实、没有正文。
    TooLarge,
    /// 依据的版本不是当前版本（文件被别处改过 / 上一笔还没完）。
    Stale,
    /// 磁盘错误等。
    Io(crate::IoCause),
}

impl std::fmt::Display for SaveErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = crate::AppError::code(self);
        match self {
            Self::Io(c) => write!(f, "{code} {}", c.technical()),
            _ => write!(f, "{code}"),
        }
    }
}

impl std::error::Error for SaveErr {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(c) => Some(c),
            _ => None,
        }
    }
}

impl crate::AppError for SaveErr {
    fn code(&self) -> &'static str {
        match self {
            Self::ReadOnly => "PC-E241",
            Self::TooLarge => "PC-E242",
            Self::Stale => "PC-E243",
            Self::Io(_) => "PC-E244",
        }
    }

    fn message_key(&self) -> &'static str {
        match self {
            Self::ReadOnly => crate::lang::keys::ERR_SAVE_READONLY,
            Self::TooLarge => crate::lang::keys::ERR_TOO_LARGE,
            Self::Stale => crate::lang::keys::ERR_SAVE_STALE,
            Self::Io(_) => crate::lang::keys::ERR_IO,
        }
    }

    fn args(&self) -> Vec<String> {
        match self {
            Self::Io(c) => vec![c.detail.clone()],
            _ => Vec::new(),
        }
    }
}

/// 重读失败。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadErr {
    Io(crate::IoCause),
    TooLarge,
}

impl std::fmt::Display for ReadErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = crate::AppError::code(self);
        match self {
            Self::Io(c) => write!(f, "{code} {}", c.technical()),
            Self::TooLarge => write!(f, "{code}"),
        }
    }
}

impl std::error::Error for ReadErr {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(c) => Some(c),
            Self::TooLarge => None,
        }
    }
}

impl crate::AppError for ReadErr {
    fn code(&self) -> &'static str {
        match self {
            Self::Io(_) => "PC-E231",
            Self::TooLarge => "PC-E232",
        }
    }

    fn message_key(&self) -> &'static str {
        match self {
            Self::Io(_) => crate::lang::keys::ERR_IO,
            Self::TooLarge => crate::lang::keys::ERR_TOO_LARGE,
        }
    }

    fn args(&self) -> Vec<String> {
        match self {
            Self::Io(c) => vec![c.detail.clone()],
            Self::TooLarge => Vec::new(),
        }
    }
}

/// **为什么重载行表**（2026-12-14 搭档要求：重载必须留痕，将来才好调销毁时机）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReloadReason {
    /// 快照不见了（提前回收 / 销毁时机不当）——这是要盯的那一类。
    SnapshotMissing,
    /// 文件被外部改过（mtime/大小变了）。
    ExternalChange,
    /// 用户主动重载。
    UserReload,
    /// 内存紧张，主动放掉再按需读回。
    MemoryPressure,
    /// 保存后核对（写进去的那一版就是现在的基准）。
    SaveVerify,
}

impl ReloadReason {
    /// 结构化键名（`PC_TRACE` / dump 用，不随语言变）。
    pub const fn key(self) -> &'static str {
        match self {
            Self::SnapshotMissing => "snapshot_missing",
            Self::ExternalChange => "external_change",
            Self::UserReload => "user_reload",
            Self::MemoryPressure => "memory_pressure",
            Self::SaveVerify => "save_verify",
        }
    }

    /// 给人看的短标签的**文案键**（会话日志那句由界面渲染：core 不出句子，G-6）。
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::SnapshotMissing => crate::lang::keys::RELOAD_REASON_SNAPSHOT_MISSING,
            Self::ExternalChange => crate::lang::keys::RELOAD_REASON_EXTERNAL_CHANGE,
            Self::UserReload => crate::lang::keys::RELOAD_REASON_USER_RELOAD,
            Self::MemoryPressure => crate::lang::keys::RELOAD_REASON_MEMORY_PRESSURE,
            Self::SaveVerify => crate::lang::keys::RELOAD_REASON_SAVE_VERIFY,
        }
    }
}

/// 一次重载的**留痕**：进会话日志一句、`PC_TRACE` 一行、dump 累计计数。
///
/// 字段为什么是这些：`reason` 回答"为什么重载"，`rev_before/after` 回答"是不是真换了"，
/// `lines/bytes` 回答"换了多大一份"，`took_ms` 回答"这次代价多少"——
/// 调销毁时机时看的就是「`SnapshotMissing` 的次数 × `took_ms`」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReloadNote {
    /// 哪一栏（名字 0 / 1）。
    pub side: usize,
    pub reason: ReloadReason,
    pub rev_before: u64,
    pub rev_after: u64,
    pub lines: u32,
    pub bytes: u64,
    pub took_ms: u32,
}


/// 取一个还没登记的服务时的错误（协调层用它报"还没装配好"，不静默兜底）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotReady {
    /// 哪一侧没就绪；`usize::MAX` 表示"对齐器"。
    pub side: usize,
}

/// 重读后的结果：`changed = None` 表示文件没变（白读一次）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FactsChanged(pub Option<Changed>);

// ---------------------------------------------------------------- 服务签名

/// **正文投影**（文件模块实现；**调用方只有控制器**）。
///
/// ⚠ **每个实现只管一侧**：控制器持有两个句柄（名字 0 / 1），
/// 不拿 `side` 参数在方法里分叉——那会让"哪一侧"这件事漏进契约，
/// 也让单侧的行表（`Lines`）没法自然实现。
///
/// 三条"不"：
/// - 视图不调（它要的行是 [`Aligner::view`] 的成品）；
/// - 对齐模块不调（它只吃控制器递进来的 `&[RowIn]` 值，不持有提供者）；
/// - 不交出所有权（返回借用值，`cap` 限制一次要多少）。
pub trait RowText {
    /// 按地址取一行。**越界返回 `None`**——缺行不是空行，不许拿 `""` 顶替。
    ///
    /// 借出的 `&str` 只在这一份数据当前的 `rev` 内有效：
    /// 任何 [`Persist`] 命令之后都作废。
    fn row(&self, at: Addr) -> Option<RowIn<'_>>;

    /// 取一窗给对齐器当输入。
    ///
    /// `cap` 是**硬上限**（行数）：超过就截断，绝不一次要全表——
    /// "一次要全表"等于让人接管行表，契约就白定了。
    /// 返回的行数可能少于 `want`（到文件尾），由调用方按 `len` 判断。
    fn rows(&self, start: Addr, want: usize, cap: usize) -> Vec<RowIn<'_>>;

    /// 这一侧一共有多少行（不供给视图做布局，只给对齐器算范围）。
    fn len(&self) -> u32;
}

/// **文件事实**（文件模块实现；消费者：控制器 / 小本子 / 保存前置判断）。
pub trait Facts {
    /// 这一侧的文件事实。**小本子归实现方私有**：这里只给窄问句，
    /// 不交出事实册本身，也不允许调用方改它。
    fn facts(&self) -> &FileFacts;
    /// 内容版本：改一个字就 +1（编辑、外部重读都算）。
    fn rev(&self) -> u64;
    /// 事实版本：编码/只读/mtime 这类变了才 +1。**与 `rev` 分开**：
    /// 混成一个，缓存会多失效或少失效。
    fn facts_rev(&self) -> u64;
}

/// **持久层**（文件模块实现；**只由控制器调用**，输入来自对齐模块组装）。
pub trait Persist {
    /// 按计划写回。原子：要么整份生效，要么一个字节不动。
    ///
    /// **每个句柄只管一侧**：`EditPlan` 里因此没有 `side`，
    /// "写哪边"由拿到哪个句柄决定，不靠参数。
    fn persist(&mut self, plan: &EditPlan) -> Result<Persisted, SaveErr>;

    /// 外部改动后重读（只重读"事实 + 行表"，不改对齐结论——结论由对齐模块重算）。
    ///
    /// 返回"变了什么"；没变就是 `FactsChanged(None)`。
    fn reload(&mut self) -> Result<FactsChanged, ReadErr>;
}

/// **对齐能力**（对齐模块实现；消费者：控制器 / 视图）。
///

/// **比较规则**（值对象；来自会话规则，与界面无关）。
///
/// 谁读它：对齐模块（算 keys、判同文、配对的相似度门槛）。
/// 谁不读：**文件模块完全不认识它**——文件模块不做比较，
/// 所以"忽略大小写/空白/行尾"这些选项不该出现在文件模块的任何签名里
/// （2026-12-13 搭档定）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompareRules {
    /// **怎么配对**（不涉及"比什么"：keys、相似度、行内都不受它影响）。
    pub pairing: Pairing,
    pub ignore_case: bool,
    pub ignore_whitespace: bool,
    pub ignore_eol: bool,
    /// 两行能不能配成"改过"的相似度门槛（0..=1000，0 = 关）。
    pub pair_min: u32,
}

/// **配对策略**。
///
/// 为什么不是 `bool strict`（2026-12-13 定）：
/// - 配置层 `text.align` 是字符串、规则层是枚举，契约里压成 bool 就是**有损投影**——
///   将来多一个模式，配置存得下、契约表达不了；
/// - bool 也分不清"没设置"与"就是 Diff"；
/// - 模式将来可能带参数（按列→列号、按结构→路径、按容差→阈值），bool 装不下。
///
/// ⚠ 这是**配对**这一条轴，不是"比较什么"。按结构 / 按列 / 按字段这类差异
/// 属于另一条轴（比较的**域**），将来单独加字段，别往这里塞。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Pairing {
    /// 最小编辑脚本派生：容忍中间插入/删除造成的整体位移（默认）。
    EditScript,
    /// 位置对齐：第 N 行对第 N 行（日志、CSV、定长记录那种"行号必须对上"的场合）。
    Positional,
}

impl Default for Pairing {
    fn default() -> Self {
        Self::EditScript
    }
}

impl Default for CompareRules {
    fn default() -> Self {
        Self {
            pairing: Pairing::EditScript,
            ignore_case: false,
            ignore_whitespace: false,
            ignore_eol: true,
            pair_min: 300,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 地址的不变量：整篇 `y ≡ 1`，`z` 1 起；`file_no` 只给 `z`。
    #[test]
    fn addr_stays_whole_and_one_based() {
        let a = Addr::line(7);
        assert_eq!((a.y, a.z), (1, 7));
        assert!(a.is_whole());
        assert_eq!(a.file_no(), 7, "y 不显示");
    }

    /// 结论只有五种，且 `Blank` / `Same` 不算差异。
    #[test]
    fn kind_diff_flags() {
        assert!(!Kind::Same.is_diff());
        assert!(!Kind::Blank.is_diff());
        for k in [Kind::Changed, Kind::Only0, Kind::Only1] {
            assert!(k.is_diff());
        }
    }

    /// **锚点即分段**：两个锚点之间成段；相邻的"没编辑"段合并成一段真空。
    ///
    /// 锚点来自对齐表里那个字段（`AlignRow.anchor`），不用另存段的起止。
    #[test]
    fn regions_come_from_anchor_bounds() {
        // 3 行文件，锚点在第 1、3 行，只改第 2 行。
        let p = EditPlan {
            base_rev: 1,
            regions: Vec::new(),
            ops: vec![LineOp::Replace {
                at: Addr::line(2),
                text: "x".into(),
            }],
        };
        let rs = p.regions_from_marks(&[1, 3], 3);
        assert_eq!(rs.len(), 2);
        assert_eq!((rs[0].range.from.z, rs[0].range.to.z), (1, 1));
        assert_eq!(rs[0].mode, RegionMode::Copy);
        assert_eq!((rs[1].range.from.z, rs[1].range.to.z), (2, 3));
        assert_eq!(rs[1].mode, RegionMode::Sparse);

        // 全都没编辑：所有段合并成一段真空，不切成碎片。
        let quiet = EditPlan::default();
        let rs = quiet.regions_from_marks(&[5, 10], 20);
        assert_eq!(rs.len(), 1);
        assert_eq!((rs[0].range.from.z, rs[0].range.to.z), (1, 20));
        assert_eq!(rs[0].mode, RegionMode::Copy);
    }

    /// 成片编辑的段整段重写；两侧的真空段各自合并。
    #[test]
    fn dense_anchor_segment_is_buffered() {
        let ops: Vec<LineOp> = (11..=18)
            .map(|z| LineOp::Replace {
                at: Addr::line(z),
                text: "x".into(),
            })
            .collect();
        let p = EditPlan {
            base_rev: 1,
            regions: Vec::new(),
            ops,
        };
        let rs = p.regions_from_marks(&[10, 20, 30, 40], 40);
        assert_eq!(rs.len(), 3, "前真空 / 密集段 / 后真空（两段合并）");
        assert_eq!(rs[0].mode, RegionMode::Copy);
        assert_eq!((rs[1].range.from.z, rs[1].range.to.z), (11, 20));
        assert_eq!(rs[1].mode, RegionMode::Buffered);
        assert_eq!((rs[2].range.from.z, rs[2].range.to.z), (21, 40));
        assert_eq!(rs[2].mode, RegionMode::Copy);
    }

    /// **写回计划的三条语义**：重复地址（没挑最终值）要拒、乱序要拒、正常计划要过。
    #[test]
    fn edit_plan_rejects_duplicates_and_disorder() {
        use PlanErr::*;
        let dup = EditPlan {
            base_rev: 1,
            regions: Vec::new(),
            ops: vec![
                LineOp::Replace { at: Addr::line(2), text: "a".into() },
                LineOp::Replace { at: Addr::line(2), text: "b".into() },
            ],
        };
        assert_eq!(dup.validate(), Err(DuplicateAddr(Addr::line(2))));

        let unsorted = EditPlan {
            base_rev: 1,
            regions: Vec::new(),
            ops: vec![
                LineOp::Delete { at: Addr::line(5) },
                LineOp::Delete { at: Addr::line(3) },
            ],
        };
        assert!(matches!(unsorted.validate(), Err(Unsorted { .. })));

        let ok = EditPlan {
            base_rev: 1,
            regions: Vec::new(),
            ops: vec![
                LineOp::Replace { at: Addr::line(1), text: "a".into() },
                LineOp::Delete { at: Addr::line(3) },
                LineOp::InsertAfter {
                    at: Some(Addr::line(3)),
                    texts: vec!["x".into(), "y".into()],
                    eol: Eol::Lf,
                },
            ],
        };
        assert_eq!(ok.validate(), Ok(()));
    }

    /// 配对策略：默认是编辑脚本；位置对齐是另一个值，**不是 bool 的另一个极性**。
    #[test]
    fn pairing_defaults_to_edit_script() {
        assert_eq!(CompareRules::default().pairing, Pairing::EditScript);
        assert_ne!(Pairing::Positional, Pairing::EditScript);
    }

    /// 契约里的默认门槛与配置的出厂值一致（300），别各写一个数。
    #[test]
    fn default_pair_min_matches_rule_default() {
        assert_eq!(
            CompareRules::default().pair_min,
            crate::text::align::PAIR_MIN,
            "契约默认值必须与 PAIR_MIN 同源"
        );
    }

    /// F2-8：`SaveErr` / `ReadErr` 每个变体有稳定编号与文案键；IO 原因挂在 `source` 上，
    /// 界面只认 key（`msg()` → `i18n.m`），不认 Debug/Display 串。
    #[test]
    fn save_and_read_err_have_stable_code_key_and_source() {
        use crate::foundation::error::AppError;
        use crate::{IoCause, IoKind};

        for (e, code, key) in [
            (SaveErr::ReadOnly, "PC-E241", "err.save.readonly"),
            (SaveErr::TooLarge, "PC-E242", "err.too_large"),
            (SaveErr::Stale, "PC-E243", "err.save.stale"),
        ] {
            assert_eq!(e.code(), code);
            assert_eq!(e.message_key(), key);
            assert_eq!(e.msg().key, key);
            assert!(e.msg().args.is_empty());
            assert!(std::error::Error::source(&e).is_none());
            assert!(e.to_string().starts_with(code), "Display 只给编号与参数：{e}");
        }
        let io = SaveErr::Io(IoCause::with_kind(IoKind::PermissionDenied, "access denied"));
        assert_eq!(io.code(), "PC-E244");
        assert_eq!(io.message_key(), "err.io");
        assert_eq!(io.args(), vec!["access denied".to_string()]);
        assert!(io.to_string().contains("permission_denied"));
        assert!(std::error::Error::source(&io).is_some(), "IO 原因挂在 source 上");

        assert_eq!(ReadErr::Io(IoCause::other("x")).code(), "PC-E231");
        assert_eq!(ReadErr::TooLarge.code(), "PC-E232");
        assert_eq!(ReadErr::TooLarge.message_key(), "err.too_large");
        // 编号不重复（判据与日志按编号 grep）。
        let mut codes = vec![
            SaveErr::ReadOnly.code(),
            SaveErr::TooLarge.code(),
            SaveErr::Stale.code(),
            io.code(),
            ReadErr::Io(IoCause::other("x")).code(),
            ReadErr::TooLarge.code(),
        ];
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), 6);
    }
}
