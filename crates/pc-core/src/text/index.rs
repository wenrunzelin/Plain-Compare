//! 游标：**每行的位置与状态**，不存内容。导航条与视口共用它。
//!
//! ## 它解决什么
//!
//! 视口滚到哪儿、导航条画到哪儿、保存时去哪个字节读——三件事问的是同一个问题：
//! **"第 N 行是什么、它在哪"**。答案必须便宜（1 GB 上千万行）且**不含内容**
//! （内容由源文件与临时区给）。
//!
//! ## 两把坐标：尺子是自然序数，文件行号只是派生
//!
//! | | 自然序数（ruler） | 文件行号（row） |
//! | --- | --- | --- |
//! | 取值 | 打开时按行序发号，**相邻号之间留空隙** | 现在显示在第几行 |
//! | 谁用 | **游标指针**、改动账、保存 | 行号槽、状态栏、用户说的"第 120 行" |
//! | 变不变 | 会增会减，但**已有行的先后次序永不变** | 上面插一行，后面全部 +1 |
//!
//! ⚠ 自然序数**不是"永不增删"**：新增行要发号、删掉的行号作废不回收。它保证的只有
//! 一件事——**次序**：`ord(a) < ord(b)` 恒等于 `a 在 b 前面`。所以：
//!
//! - 打开时按 `行号 × 步长` 发号（步长留出空隙，如 `1<<20`）；
//! - 某行前面插几行，新行就用**两邻居之间的空隙**取号（`起点 × 步长 + 1, +2 …`），
//!   这样老行的号一个都不动，指针稳如老狗；
//! - 删掉的行号留着空位，不再发放（回收会让别的行"换号"，指针又失效）。
//!
//! 只记文件行号不行：用户在指针**上方**插一行，行号整体 +1，指针就指到别人身上了；
//! 删一行同理。指针存**自然序数**，上面插删多少，老行的号都不动。
//! 文件行号要用时**算**出来（[`LineIndex::row_of_ordinal`]）。
//!
//! 写文件要的又是另一件事：**字节位置**。它挂在自然序数上（原文件的行首位置），
//! 行号本身从不写进文件——所以插入删除对"写文件"没有影响，只影响导航与显示。
//!
//! 一般文件上二者恰好相等（没插没删），看着是一回事；改过的文件、超大文件上，
//! **行号槽只是游标的子集**（它只显示视口里那几十行，游标覆盖全文）。
//!
//! ## 导航条因此不是装饰
//!
//! 普通编辑器里滚动条只说明"在文档多深处"，导航条是把同一件事画得花一点的装饰。
//! 有了游标，导航条成了**栋梁**：它手里握着"每一段是什么状态、在原文件哪个位置"：
//!
//! - 点它能跳到那一行的**字节位置**（不用从头数行）；
//! - 它画的色块（未修改/插入/删除/变更）就是保存时"搬字节还是写临时区"的依据——
//!   同一个结构，不是两套各算一遍；
//! - 视口滚到任何地方，先问它"这一屏去哪儿取内容"。
//!
//! **超大文件的导航条一开始是"没有"的**：文件没读完，谁也不知道有多少行、
//! 每段什么状态。所以游标是**逐步补全**的——视口滚到哪一段，那一段才被读进来、
//! 才进游标。用户把文件从头到尾刷一遍，导航条才完整。这不是缺陷，是代价：
//! 1 GB 的文件不可能在打开的一瞬间就有一张完整的行图；能保证的是"已经看过的
//! 部分一定准，没看过的部分标成未知而不是假装知道"。
//!
//! **导航条是游标的界面，游标是导航条的数据。** 缺了游标，导航条只能靠猜位置、
//! 靠重扫全文，那就退化成装饰了。
//!
//! ## 跳转的三层：百分比 → （相对）块 → 行
//!
//! 用户说"跳到 62%"，程序不能直接跳字节——62% 落在哪一行取决于每行多长。
//! 所以跳转分三层，逐层收窄：
//!
//! ```text
//! X%  ──▶  第 Y 块（每块 5 MB，**Y 相对于这个 X%**）  ──▶  块内第 Z 行
//! ```
//!
//! **Y 是相对量，不是全文件的块号**。理由：
//!
//! - 绝对块号会随文件内容变化而失效（插删改之后，第 7 块已经不是原来那段）；
//! - 相对量只描述"在这一段里再往里走几块"，插删只影响**后面**，前面已定位的
//!   段落不受影响——这正是"尺子"要的性质；
//! - 用户拖动滑块时本来就是相对动作（"再往前一点"），相对量对得上手势。
//!
//! 地址也统一成这个形状：**`X%-Y-Z`**（如 `62%-0134-01234`），取代旧栈的
//! `A-0134-01234`。旧格式把文件切成 A / B / C / D 几段字母块，走到哪段换哪套
//! 前缀，同一个"第 134 块"在 A 段和 C 段指的完全不是一回事——定位得先记段再记块。
//! 新格式从头到尾一个形状：**百分比管"大致在哪"，块管"这一段里再走几块"，
//! 行管"块里第几行"**，从文件头到文件尾一致，用户念得出来、程序也解析得出来。
//!
//! 落到代码上就是 [`SeekTarget`]：三个数一起给，谁都不会单独失效。
//! 现阶段（整篇读入）只有"百分比 → 行"这一段真的用得上，块那一层等分块读接上
//! ——**模型先立住，接线时不用改既有代码的形状**。
//!
//! ## 为什么是"段"，不是"每行一张表"
//!
//! 上千万行、每行存一个字节位置（8B）+ 一个状态，就是上百 MB——为了省内存做的
//! 流式读，反手被索引吃回去，荒唐。所以按**段**（[`Run`]）存：段内状态相同、
//! 行在原文件里连续。
//!
//! - 一行没改的文件 = 1 段（哪怕一千万行）；
//! - 改了 3 处 = 至多十来段。
//!
//! 段内的**精确**字节位置由读侧顺序推进（反正要顺序读那段），游标只给段起点；
//! 误差上限是段内行数——导航条与百分比用不着更细。
//!
//! ## 与"改动账"的关系：游标是投影，不是第二份账
//!
//! [`LineIndex::from_map`] 从 [`crate::revise::EditMap`] 算出来：干净区间 = 未修改，
//! 临时区的块 = 变更/插入/删除。**只有一份实账**（`EditMap`），游标是它的只读视图。
//! 两个结构各自维护会立刻打架：账上删了一行、游标还写着未修改，保存时就漏掉一段。

use crate::revise::{CleanRange, EditMap};
use std::ops::Range;

/// 一行的状态。**四个值恰好两 bit**，将来按行压位也放得下。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineState {
    /// 和原文件一样（保存时按字节搬）。
    Unchanged,
    /// 新增的（原文件里没有这一行）。
    Inserted,
    /// 被删掉的（原文件有，现在不显示；导航条/中缝要标出来）。
    Deleted,
    /// 内容变了（原文件有这一行，内容不同）。
    Modified,
}

impl LineState {
    /// 稳定键名（进 dump / 日志）。
    pub const fn key(self) -> &'static str {
        match self {
            Self::Unchanged => "unchanged",
            Self::Inserted => "inserted",
            Self::Deleted => "deleted",
            Self::Modified => "modified",
        }
    }

    /// 这种状态的内容去哪儿取（读侧与写侧共用）。
    pub const fn read_from(self) -> ReadSource {
        match self {
            Self::Unchanged => ReadSource::Source,
            Self::Inserted | Self::Modified => ReadSource::Temp,
            Self::Deleted => ReadSource::Nowhere,
        }
    }
}

/// 内容从哪儿来。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadSource {
    /// 按字节位置去**原文件**读。
    Source,
    /// 去**临时区**（改动后的内容）读。
    Temp,
    /// 没有内容（删除行）。
    Nowhere,
}

/// 游标里的一段：连续若干行、状态相同、在原文件里连续。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    /// **自然序数**的第一个号。
    ///
    /// 只有一条铁律：号随行号**单调递增**，整条游标上都成立——这就是"先后次序不变"。
    /// 号本身会增会减（新行发号、删掉的行号作废不回收）。
    ///
    /// 原文件行按 `行号 × STRIDE` 发号（号之间留空隙，中间插得进新行）；
    /// 新增行用"锚点行 × STRIDE + 1, +2 …"，所以老行一个号都不用动。
    pub ord_first: u64,
    /// 段内相邻两行的号差。原文件行之间是 `STRIDE`（留空隙），新增行之间是 1。
    pub ord_step: u64,
    /// 这段在**尺子**上占几个刻度。
    ///
    /// 一般是行数；**删除段例外**——它没有显示行，但原来的那几行在尺子上还占着刻度
    /// （撤销要能回到原位）。
    pub span: usize,
    /// 它覆盖的**原文件行**区间（新增的行不在原文件里，用 `None`）。
    pub origin_rows: Option<Range<usize>>,
    /// 它在**当前文件行号**里的区间（行号槽/视口按这个找）。**派生量**。
    pub rows: Range<usize>,
    pub state: LineState,
    /// 这段第一个字节在原文件里的位置。
    ///
    /// - 未修改 / 删除：有值（删除的行在原文件里还在，只是不显示）；
    /// - 新增：`None`（原文件里没有它）；
    /// - 变更：有值（它取代的那段原文的起点）。
    pub origin_byte: Option<u64>,
}

impl Run {
    /// 这段在**行号**里占几行。
    pub fn len(&self) -> usize {
        self.rows.end - self.rows.start
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 这段在**尺子**上占几个刻度（号是稀疏的，不能拿号相减，所以单独记）。
    pub fn ordinals_len(&self) -> usize {
        self.span
    }

    /// 段内第 `i` 行的自然序数。
    pub fn ord_at(&self, i: usize) -> u64 {
        self.ord_first + i as u64 * self.ord_step
    }

    /// 这个序数落在段内第几行（不在段内 / 不是这一格 → `None`）。
    pub fn offset_of(&self, ord: u64) -> Option<usize> {
        if ord < self.ord_first {
            return None;
        }
        let d = ord - self.ord_first;
        if self.ord_step == 0 || d % self.ord_step != 0 {
            return None;
        }
        let i = (d / self.ord_step) as usize;
        (i < self.span).then_some(i)
    }

    /// 这个序数是否落在本段。
    pub fn holds_ordinal(&self, ord: u64) -> bool {
        self.offset_of(ord).is_some()
    }
}

/// 一次跳转的目标：**百分比 → （相对）块 → 行**。三层一起给，谁都不会单独失效。
///
/// 只描述"跳到哪"，不做 IO（IO 在文件模块）。分三层是因为：
/// 百分比是人给的（滑块/输入），块是 IO 的单位（5 MB 一读），行是视口能用的单位。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeekTarget {
    /// 用户给的位置，`0.0..=100.0`。
    pub percent: f32,
    /// 在**这一段**里的第几块（相对，0 起）。5 MB 一块。
    pub block: usize,
    /// 块内第几行（0 起）。
    pub row_in_block: usize,
}

impl SeekTarget {
    /// 每块多大（字节）。**全仓唯一出处**：扫描（`scan`）、跳转地址、分块读都用它。
    ///
    /// 一般文件与超大文件**同一套读法**：一次永远读一块 5 MB，不按行读。
    /// 小文件就是"一块就够"，所以它不需要第二条路径——这是"退化情形"最省的落法。
    pub const BLOCK_BYTES: u64 = 5 * 1024 * 1024;

    /// **地址要不要带 `X%-Y`** 的门槛：小于它只显示行号。
    ///
    /// 理由是"不打扰"：5 MB 以下的文件，用户根本不会用"百分比 + 块"来定位
    /// （一屏就能看到几十行，行号足够），让他看 `62%-0134-01234` 等于逼他学一套
    /// 用不着的知识。5 MB 以上才谈得上"块"这个粒度。
    pub const ADDRESS_PERCENT_MIN_BYTES: u64 = Self::BLOCK_BYTES;

    /// 这个大小的文件，地址带不带 `X%-Y`。
    ///
    /// | 文件大小 | 地址 | 为什么 |
    /// | --- | --- | --- |
    /// | `< 5 MB` | `01234`（只有行号） | `Y` 没有意义；别打扰 |
    /// | `5 MB .. 20 MB` | `62%-0134-01234` | 与超大文件**同一套**（用户不必学两套） |
    /// | `> 20 MB` | `62%-0134-01234` | 超大文件，本来就该这么定位 |
    ///
    /// 20 MB 以上是"超大文件"那条路（分块读），阈值只有一个出处
    /// （`pc_platform::text_load::MAX_BYTES`）；这里只管**地址怎么显示**。
    pub const fn address_uses_percent(total_bytes: u64) -> bool {
        total_bytes >= Self::ADDRESS_PERCENT_MIN_BYTES
    }

    /// 按文件大小给出该显示的那一段地址。
    ///
    /// - 小文件 → 行号（`01234`），**不**带 `X%-Y-`；
    /// - 5 MB 及以上 → `X%-Y-Z`，与超大文件同一套形状。
    pub fn address_label(total_bytes: u64, row: usize, percent: f32, block: usize, row_in_block: usize) -> String {
        if Self::address_uses_percent(total_bytes) {
            Self::new(percent, block, row_in_block).label()
        } else {
            format!("{row:05}")
        }
    }

    pub fn new(percent: f32, block: usize, row_in_block: usize) -> Self {
        Self {
            percent: percent.clamp(0.0, 100.0),
            block,
            row_in_block,
        }
    }

    /// 这段的起始字节（按百分比折）。
    pub fn anchor_byte(&self, total_bytes: u64) -> u64 {
        ((total_bytes as f64) * (self.percent as f64) / 100.0) as u64
    }

    /// 地址的字符串形式：`62%-0134-01234`。
    ///
    /// 位数固定（块 4 位、行 5 位）：这样同一列的地址等宽，粘到别处、写进日志、
    /// 用户念出来都不会歧义（旧格式 `A-0134-01234` 的段名把"块"的位置挪来挪去）。
    pub fn label(&self) -> String {
        format!(
            "{:.0}%-{:04}-{:05}",
            self.percent, self.block, self.row_in_block
        )
    }

    /// 解析地址：`62%-0134-01234`，后两段不补零也认（`62%-134-1234`）。
    ///
    /// `%` 是**必须**的：地址的形状就是 `X%-Y-Z`，少了它 `62-134-1234` 与
    /// 一个文件名没有区别，猜错就悄悄跳到别处。
    ///
    /// 解析失败返回 `None`——地址是**给人念的**，念错时不能悄悄跳到别处。
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim();
        let (pct, rest) = t.split_once('%')?;
        let percent: f32 = pct.trim().parse().ok()?;
        let rest = rest.trim_start_matches('-');
        let (block, row) = rest.split_once('-')?;
        Some(Self::new(
            percent,
            block.trim().parse().ok()?,
            row.trim().parse().ok()?,
        ))
    }
}

/// 四种状态各多少行（导航条与状态栏要显示"改了多少"）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub unchanged: usize,
    pub inserted: usize,
    pub deleted: usize,
    pub modified: usize,
}

impl Counts {
    pub fn dirty(self) -> usize {
        self.inserted + self.deleted + self.modified
    }
}

/// 游标：一段一段的位置与状态。**不含任何文件内容**。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LineIndex {
    runs: Vec<Run>,
    /// 当前文件行数（= 原文件行数 − 删除 + 插入）。
    display_rows: usize,
    /// 原文件行数（打开那一刻），也是"新增行序数"的起点。
    origin_rows: usize,
    /// 原文件总字节。
    total_bytes: u64,
    /// 下一个可发出去的自然序数（用户新增的行用）。
    next_ordinal: usize,
}

/// 原文件行的号间距。留出空隙，中间才插得进新行（每个缝能插 `STRIDE-1` 行）。
const STRIDE: u64 = 1 << 20;

/// 原文件行号 → 自然序数。
fn ord_of_row(row: usize) -> u64 {
    row as u64 * STRIDE
}

impl LineIndex {
    /// 从改动账算出游标。
    ///
    /// 按原文件顺序走一遍：干净区间 → 一整段未修改；临时区的块 → 按它的行数出
    /// 变更/插入/删除段；块覆盖的原文件行要跳过（已被取代）。
    ///
    /// **序数怎么发**：
    /// - 原文件行用原行号当序数（这就是尺子的刻度，`EditMap` 里的行号本来就是它）；
    /// - 块里"多出来的行"（1 行改成 3 行）从 `origin_rows` 往后发新号；
    /// - 块里"少掉的行"（3 行改 1 行）剩下的序数标成**删除**——刻度还在，只是没有内容。
    pub fn from_map(map: &EditMap, origin_rows: usize, total_bytes: u64) -> Self {
        let mut runs: Vec<Run> = Vec::new();
        let mut ord = 0usize; // 原文件行 = 自然序数
        let mut disp = 0usize; // 当前文件行号

        let mut pieces: Vec<Piece<'_>> = Vec::new();
        for c in map.clean() {
            pieces.push(Piece::Clean(c));
        }
        for (_, b) in map.dirty() {
            pieces.push(Piece::Dirty(b));
        }
        // 同一行上既有脏块又有干净段时，**脏块在前**：插入是"插在这一行之前"，
        // 干净段的起点正是那一行的头。排反了插入就跑到下一行后面。
        pieces.sort_by_key(|p| match p {
            Piece::Clean(c) => (c.rows.start, 1u8),
            Piece::Dirty(b) => (b.rows.start, 0u8),
        });

        for p in pieces {
            match p {
                Piece::Clean(c) => {
                    // 中间若有没被覆盖的原文件行（正常不该有），按未修改补上。
                    if c.rows.start > ord {
                        let n = c.rows.start - ord;
                        runs.push(Run {
                            ord_first: ord_of_row(ord),
                            ord_step: STRIDE,
                            span: n,
                            origin_rows: Some(ord..c.rows.start),
                            rows: disp..disp + n,
                            state: LineState::Unchanged,
                            origin_byte: Some(c.bytes.start),
                        });
                        disp += n;
                        ord = ord.max(c.rows.start);
                    }
                    let n = c.rows.end - c.rows.start;
                    if n > 0 {
                        runs.push(Run {
                            ord_first: ord_of_row(c.rows.start),
                            ord_step: STRIDE,
                            span: n,
                            origin_rows: Some(c.rows.clone()),
                            rows: disp..disp + n,
                            state: LineState::Unchanged,
                            origin_byte: Some(c.bytes.start),
                        });
                        disp += n;
                    }
                    ord = ord.max(c.rows.end);
                }
                Piece::Dirty(b) => {
                    if b.rows.start > ord {
                        let n = b.rows.start - ord;
                        runs.push(Run {
                            ord_first: ord_of_row(ord),
                            ord_step: STRIDE,
                            span: n,
                            origin_rows: Some(ord..b.rows.start),
                            rows: disp..disp + n,
                            state: LineState::Unchanged,
                            origin_byte: None,
                        });
                        disp += n;
                        ord = ord.max(b.rows.start);
                    }
                    let n_origin = b.rows.end - b.rows.start;
                    let n_lines = b.lines.len();
                    // 新增行的号锚在"它插在哪一行之前"，取那一行号与下一行号之间的空隙。
                    let anchor_ord = ord_of_row(b.rows.start);
                    if n_origin == 0 {
                        // 纯插入：序数从后段发，**不动**已有刻度。
                        if n_lines > 0 {
                            // 号的取值：`ord_of_row(r) - k`（k = 1..n）。
                            // 插在 r 行之前，所以必须**小于** r 的号；占 1..n 那种
                            // "往后加"的写法会与下一行撞号（实测撞过）。
                            let first = if b.rows.start == 0 {
                                1
                            } else {
                                anchor_ord - n_lines as u64
                            };
                            runs.push(Run {
                                ord_first: first,
                                ord_step: 1,
                                span: n_lines,
                                origin_rows: None,
                                rows: disp..disp + n_lines,
                                state: LineState::Inserted,
                                origin_byte: None,
                            });
                            disp += n_lines;
                        }
                    } else {
                        let common = n_origin.min(n_lines);
                        if common > 0 {
                            runs.push(Run {
                                ord_first: ord_of_row(b.rows.start),
                                ord_step: STRIDE,
                                span: common,
                                origin_rows: Some(b.rows.start..b.rows.start + common),
                                rows: disp..disp + common,
                                state: LineState::Modified,
                                origin_byte: Some(b.bytes.start),
                            });
                            disp += common;
                        }
                        if n_lines > common {
                            // 一行改多行：多出来的算新增（新序数）。
                            let extra = n_lines - common;
                            runs.push(Run {
                                ord_first: anchor_ord + 1,
                                ord_step: 1,
                                span: extra,
                                origin_rows: None,
                                rows: disp..disp + extra,
                                state: LineState::Inserted,
                                origin_byte: None,
                            });
                            disp += extra;
                        }
                        if n_origin > common {
                            // 多行改一行：剩下的刻度还在，只是没有内容（删除）。
                            runs.push(Run {
                                ord_first: ord_of_row(b.rows.start + common),
                                ord_step: STRIDE,
                                span: n_origin - common,
                                origin_rows: Some(b.rows.start + common..b.rows.end),
                                rows: disp..disp,
                                state: LineState::Deleted,
                                origin_byte: Some(b.bytes.end),
                            });
                        }
                    }
                    ord = ord.max(b.rows.end);
                }
            }
        }
        // 尾巴：干净区间没铺到末尾时，剩下的按未修改（位置未知）。
        if ord < origin_rows {
            runs.push(Run {
                ord_first: ord_of_row(ord),
                ord_step: STRIDE,
                span: origin_rows - ord,
                origin_rows: Some(ord..origin_rows),
                rows: disp..disp + (origin_rows - ord),
                state: LineState::Unchanged,
                origin_byte: None,
            });
            disp += origin_rows - ord;
        }

        Self {
            runs,
            display_rows: disp,
            origin_rows,
            total_bytes,
            next_ordinal: origin_rows,
        }
    }

    pub fn runs(&self) -> &[Run] {
        &self.runs
    }

    /// 当前文件行数（视口能滚多少行的依据）。
    pub fn display_rows(&self) -> usize {
        self.display_rows
    }

    pub fn origin_rows(&self) -> usize {
        self.origin_rows
    }

    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    /// 已经发到哪个自然序数（新增行的号从这里往后）。
    pub fn next_ordinal(&self) -> usize {
        self.next_ordinal
    }

    /// 这个序数在整条游标上是否单调（自检用）。
    pub fn ordinals_are_monotonic(&self) -> bool {
        let mut prev: Option<u64> = None;
        for r in &self.runs {
            for i in 0..r.len().max(r.ordinals_len()) {
                let o = r.ord_at(i);
                if let Some(p) = prev {
                    if o <= p {
                        return false;
                    }
                }
                prev = Some(o);
            }
        }
        true
    }

    /// 第 `row` 个**文件行**落在哪一段。
    pub fn run_at_row(&self, row: usize) -> Option<&Run> {
        self.runs
            .iter()
            .find(|r| !r.rows.is_empty() && r.rows.contains(&row))
    }

    /// 第 `ord` 个**自然序数**落在哪一段。
    pub fn run_at_ordinal(&self, ord: u64) -> Option<&Run> {
        self.runs.iter().find(|r| r.holds_ordinal(ord))
    }

    /// 这一行的状态（按**文件行号**问）。
    pub fn state(&self, row: usize) -> LineState {
        self.run_at_row(row)
            .map(|r| r.state)
            .unwrap_or(LineState::Unchanged)
    }

    /// 这一行该去哪儿取内容（按**文件行号**问）。
    pub fn source(&self, row: usize) -> ReadSource {
        self.state(row).read_from()
    }

    /// 这一行所在段的**原文件字节起点**（段内精确位置由读侧顺序推进）。
    ///
    /// `None` = 原文件里没有位置（新增行）。
    pub fn origin_byte(&self, row: usize) -> Option<u64> {
        self.run_at_row(row).and_then(|r| r.origin_byte)
    }

    /// **尺子 → 行号**：这个自然序数现在显示在第几行。
    ///
    /// `None` = 这个序数对应的行被删掉了（没有显示位置）。
    pub fn row_of_ordinal(&self, ord: u64) -> Option<usize> {
        let r = self.run_at_ordinal(ord)?;
        if r.rows.is_empty() {
            return None;
        }
        // 段内偏移由`offset_of`算：号是稀疏的，不能直接拿号相减。
        r.offset_of(ord).map(|i| r.rows.start + i)
    }

    /// **行号 → 尺子**：这一行的自然序数是多少（游标指针要存的就是它）。
    pub fn ordinal_of_row(&self, row: usize) -> Option<u64> {
        let r = self.run_at_row(row)?;
        Some(r.ord_at(row - r.rows.start))
    }

    /// 导航条上给用户看的位置：**百分比**（0..100）。
    ///
    /// 用行号算而不是字节算：滑块是给人看的，行密度比字节密度更接近
    /// "我看到哪儿了"（一大段长行不会把滑块压在下半屏）。
    pub fn percent(&self, row: usize) -> f32 {
        if self.display_rows == 0 {
            return 0.0;
        }
        (row.min(self.display_rows) as f32) * 100.0 / self.display_rows as f32
    }

    /// 按**自然序数**算百分比（指针不受插删影响，百分比也就不跳）。
    pub fn percent_of_ordinal(&self, ord: u64) -> f32 {
        match self.row_of_ordinal(ord) {
            Some(r) => self.percent(r),
            None => 0.0,
        }
    }

    /// 四种状态各多少行（行号口径；删除行没有行号，用序数算）。
    pub fn counts(&self) -> Counts {
        let mut c = Counts::default();
        for r in &self.runs {
            match r.state {
                LineState::Unchanged => c.unchanged += r.len(),
                LineState::Inserted => c.inserted += r.len(),
                LineState::Modified => c.modified += r.len(),
                LineState::Deleted => c.deleted += r.ordinals_len(),
            }
        }
        c
    }

    /// 段数（自检/判据用：改 3 处应当只有个位数段，不该是"每行一段"）。
    pub fn run_count(&self) -> usize {
        self.runs.len()
    }
}

enum Piece<'a> {
    Clean(&'a CleanRange),
    Dirty(&'a crate::revise::DirtyBlock),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一行占几个字节（测试里统一 LF 结尾）。
    fn w(s: &str) -> u64 {
        s.len() as u64 + 1
    }

    /// 一行都没改：**一条** Unchanged 段，哪怕一千万行。
    #[test]
    fn untouched_file_is_one_run() {
        let map = EditMap::new(1000, 500);
        let ix = LineIndex::from_map(&map, 500, 1000);
        assert_eq!(ix.run_count(), 1, "没改过就该只有一段");
        assert_eq!(ix.display_rows(), 500);
        assert_eq!(ix.state(0), LineState::Unchanged);
        assert_eq!(ix.source(0), ReadSource::Source);
        assert_eq!(ix.counts().unchanged, 500);
        assert_eq!(ix.ordinal_of_row(7), Some(7 * STRIDE));
        assert_eq!(ix.row_of_ordinal(7 * STRIDE), Some(7));
        assert!(ix.ordinals_are_monotonic());
        assert!((ix.percent(250) - 50.0).abs() < 0.01);
    }

    /// 改一行：未修改 / 变更 / 未修改 三段，**序数不变**。
    #[test]
    fn one_modified_row_keeps_its_ordinal() {
        let mut map = EditMap::new(20, 4);
        map.mark_dirty(1..2, w("aa")..w("aa") + w("bb"), vec!["BB".into()]);
        let ix = LineIndex::from_map(&map, 4, 20);
        assert_eq!(ix.run_count(), 3);
        assert_eq!(ix.state(1), LineState::Modified);
        assert_eq!(ix.source(1), ReadSource::Temp);
        assert_eq!(ix.counts().modified, 1);
        assert_eq!(ix.ordinal_of_row(1), Some(STRIDE), "序数按行号×步长发，留空隙");
        assert_eq!(ix.row_of_ordinal(STRIDE), Some(1));
        assert!(ix.ordinals_are_monotonic());
        assert_eq!(ix.display_rows(), 4);
    }

    /// **尺子稳住**：在上面插两行，老行的行号 +2，但序数不动、指针不失效。
    #[test]
    fn inserting_above_shifts_rows_but_not_ordinals() {
        let mut map = EditMap::new(20, 4);
        map.mark_dirty(1..1, w("aa")..w("aa"), vec!["x".into(), "y".into()]);
        let ix = LineIndex::from_map(&map, 4, 20);
        assert_eq!(ix.display_rows(), 6, "4 + 2");
        assert_eq!(ix.row_of_ordinal(2 * STRIDE), Some(4), "插了两行，后面整体下移");
        assert_eq!(ix.ordinal_of_row(4), Some(2 * STRIDE), "反查回同一个序数");
        assert_eq!(ix.state(4), LineState::Unchanged);
        // **关键**：新行的号落在"上一行与这一行之间的空隙"里，老行的号一个都不动。
        assert_eq!(
            ix.ordinal_of_row(1),
            Some(STRIDE - 2),
            "插在第 1 行之前 → 取上一行与这一行之间的空隙（尾部两格）"
        );
        assert_eq!(ix.ordinal_of_row(2), Some(STRIDE - 1));
        assert!(
            ix.ordinal_of_row(1).unwrap() > ix.ordinal_of_row(0).unwrap(),
            "新行必须排在上一行之后"
        );
        assert!(
            ix.ordinal_of_row(2).unwrap() < ix.ordinal_of_row(3).unwrap(),
            "也必须排在下一行之前——这就是'次序不变'"
        );
        assert!(ix.ordinals_are_monotonic());
        assert_eq!(ix.origin_byte(1), None, "新增行在原文件里没有位置");
        assert_eq!(ix.source(1), ReadSource::Temp);
    }

    /// 删两行：行号变少，但**序数还在**（只是没有显示位置）——撤销才有地方回去。
    #[test]
    fn deleted_rows_keep_their_ordinals() {
        let mut map = EditMap::new(20, 4);
        map.mark_dirty(1..3, w("aa")..w("aa") + w("bb") + w("cc"), Vec::new());
        let ix = LineIndex::from_map(&map, 4, 20);
        assert_eq!(ix.display_rows(), 2);
        assert_eq!(ix.counts().deleted, 2);
        assert_eq!(ix.row_of_ordinal(STRIDE), None, "删掉的行没有显示位置");
        assert_eq!(ix.row_of_ordinal(0), Some(0));
        assert_eq!(ix.row_of_ordinal(3 * STRIDE), Some(1), "原第 4 行现在是第 2 行");
        assert!(ix.ordinals_are_monotonic());
    }

    /// 一行改成三行：原行保持序数（内容变了），多出来的两行发新序数。
    #[test]
    fn one_line_to_three_splits_ordinals() {
        let mut map = EditMap::new(20, 4);
        map.mark_dirty(
            1..2,
            w("aa")..w("bb"),
            vec!["p".into(), "q".into(), "r".into()],
        );
        let ix = LineIndex::from_map(&map, 4, 20);
        assert_eq!(ix.display_rows(), 6, "4 - 1 + 3");
        assert_eq!(ix.state(1), LineState::Modified, "第一行是改的那一行");
        assert_eq!(ix.ordinal_of_row(1), Some(STRIDE), "它保留原序数");
        assert_eq!(ix.state(2), LineState::Inserted);
        assert_eq!(ix.state(3), LineState::Inserted);
        let o2 = ix.ordinal_of_row(2).unwrap();
        let o3 = ix.ordinal_of_row(3).unwrap();
        assert!(o2 > STRIDE && o2 < 2 * STRIDE, "多出来的行取空隙里的号：{o2}");
        assert!(o3 > o2 && o3 < 2 * STRIDE, "且彼此有序：{o3}");
        assert!(ix.ordinals_are_monotonic());
    }

    /// 三行改成一行：保留一个序数，另外两个标删除。
    #[test]
    fn three_lines_to_one_keeps_two_deleted_ordinals() {
        let mut map = EditMap::new(20, 4);
        map.mark_dirty(
            1..4,
            w("aa")..w("aa") + w("bb") + w("cc"),
            vec!["z".into()],
        );
        let ix = LineIndex::from_map(&map, 4, 20);
        assert_eq!(ix.display_rows(), 2, "4 - 3 + 1");
        assert_eq!(ix.state(1), LineState::Modified);
        assert_eq!(ix.counts().deleted, 2);
    }

    /// 三处改动：段数是个位数（内存口径的自检），不是"每行一段"。
    #[test]
    fn three_edits_make_a_handful_of_runs() {
        let mut map = EditMap::new(6000, 500);
        let line = w("0123456789");
        map.mark_dirty(10..11, line * 10..line * 11, vec!["X".into()]);
        map.mark_dirty(200..201, line * 200..line * 201, vec!["Y".into()]);
        map.mark_dirty(400..401, line * 400..line * 401, vec!["Z".into()]);
        let ix = LineIndex::from_map(&map, 500, 6000);
        assert!(
            ix.run_count() <= 10,
            "段数应当是个位数，实得 {}",
            ix.run_count()
        );
        assert_eq!(ix.counts().modified, 3);
        assert_eq!(ix.display_rows(), 500);
    }

    /// 地址是 `X%-Y-Z`，能写能读，**从文件头到文件尾同一个形状**。
    #[test]
    fn address_round_trips() {
        let t = SeekTarget::new(62.4, 134, 1234);
        assert_eq!(t.label(), "62%-0134-01234");
        let back = SeekTarget::parse("62%-0134-01234").expect("该解析得出来");
        assert_eq!(back.block, 134);
        assert_eq!(back.row_in_block, 1234);
        assert!((back.percent - 62.4).abs() < 0.6);
        // 后两段不补零也认
        assert_eq!(SeekTarget::parse("62%-134-1234").unwrap().block, 134);
        // 少了 % 就不是地址（可能是个文件名），不猜
        assert!(SeekTarget::parse("62-134-1234").is_none());
        // 念错了就返回 None，不许悄悄跳到别处
        assert!(SeekTarget::parse("六成-134-1234").is_none());
        assert!(SeekTarget::parse("62%").is_none());
    }

    /// 地址形状随文件大小变：**小于 5 MB 只给行号，5 MB 以上给 `X%-Y-Z`**。
    ///
    /// 判据是"不打扰"：小文件上让用户看 `62%-0134-01234` 是逼他学用不着的知识；
    /// 而 5 MB 以上（含 20 MB 以上的超大文件）必须是同一套形状，否则用户一旦
    /// 跨过门槛就要重新学一遍。
    #[test]
    fn address_shape_depends_on_file_size() {
        const MB: u64 = 1024 * 1024;
        // 4 MB：只有行号
        assert!(!SeekTarget::address_uses_percent(4 * MB));
        assert_eq!(SeekTarget::address_label(4 * MB, 1234, 62.0, 134, 1234), "01234");
        // 正好 5 MB：进入百分比形态
        assert!(SeekTarget::address_uses_percent(5 * MB));
        assert_eq!(
            SeekTarget::address_label(5 * MB, 1234, 62.0, 134, 1234),
            "62%-0134-01234"
        );
        // 19 MB（一般文件的上沿）：仍是百分比形态，与超大文件同一套
        assert_eq!(
            SeekTarget::address_label(19 * MB, 1234, 62.0, 134, 1234),
            "62%-0134-01234"
        );
        // 200 MB（超大文件）：一模一样
        assert_eq!(
            SeekTarget::address_label(200 * MB, 1234, 62.0, 134, 1234),
            "62%-0134-01234"
        );
    }

    /// 百分比随行号单调，末行 100%。
    #[test]
    fn percent_is_monotonic_and_ends_at_100() {
        let map = EditMap::new(100, 10);
        let ix = LineIndex::from_map(&map, 10, 100);
        let mut prev = -1.0;
        for r in 0..=10 {
            let p = ix.percent(r);
            assert!(p >= prev);
            prev = p;
        }
        assert!((ix.percent(10) - 100.0).abs() < 0.01);
    }
}
