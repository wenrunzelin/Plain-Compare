//! 行窗口：**只驻留视口附近那几块**，但对外仍是一条连续的行序列。
//!
//! ## 它管什么
//!
//! - 块到了就放进来，按**全局行号**取行（跨块取也一行一行给）；
//! - **驻留封顶**（默认 3~4 块），超了按 LRU 丢最久没碰的那块；
//! - 毛刺由 [`crate::fringe::FringePool`] 结算，拼好的行落到**它结束的那一块**的首行；
//! - 三个数给滚动条与判据：`read_rows`（累计读过多少行）、`resident_rows`
//!   （现在驻留多少行）、`resident_blocks`（驻留几块）。
//!
//! ## 行号不归窗口，归游标
//!
//! 窗口只回答"**这一块现在是什么行**"，不回答"第 1000 行是什么"。理由很硬：
//! 毛刺一拼，行数就变了（两块各一条半句 → 合成一行），只有**游标**
//! （[`crate::index::LineIndex`]）能给出稳定的行号→块映射。
//!
//! 让窗口自己按"块号 × 行数"推算行号，乱序读时必错：块 1 先到，谁也不知道
//! 块 0 有几行。所以窗口对外只有 [`RowWindow::lines_of`]，行号由游标问。
//!
//! ## 为什么"累计读"与"驻留"要分开
//!
//! 滚动条要知道"整个文件有多长"，那是**累计读过**的行数（块被丢掉它也不减少）；
//! 内存要知道"现在占多少"，那是**驻留**的行数（丢掉就少）。
//! 把两个数混成一个，要么滚动条在滚动时缩短，要么内存随滚动无限涨。
//!
//! ## 迟到的毛刺修正
//!
//! 块可能乱序到达：先读块 1 再读块 0。这时块 1 的首行先按"半句"存着，
//! 等块 0 到了才拼出完整行。所以 `accept` 返回一组 [`Fix`]：
//!
//! - 落在**驻留块**上的修正 → 当场改；
//! - 落在**已被驱逐的块**上的修正 → 记进 `pending`，那块再读进来时立刻应用
//!   （否则用户回头看那一段，会看到一个半句——那是数据错误，不是显示问题）。

use std::collections::BTreeMap;

use crate::fringe::{BlockEdges, Edge, FringePool, Fix};

/// 一行的种类：**普通行**，还是巨行（比一块还长）被切出来的片段。
///
/// 巨行按"块即行"处理（搭档 2026-11-19 定）：一行比一块还长时，每个块算一行。
/// 代价是**显示行号 ≠ 文件真实行号**——所以片段必须带组标，让编辑/保存/撤销
/// 知道"这几段其实是同一行"。不带组标，用户会以为自己看到的是 30 行，其实是一行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Normal,
    /// **巨行的一段**：这一行不是完整的一行，是一条长行的一块。
    ///
    /// 规则（2026-11-20 搭档定）：**不允许"跨块的巨行"存在**——一行比一块长时，
    /// 每块各成一段、各自成行，用两个 bit 说清"头/尾被截在哪"。
    /// 拼成一行要物化整行（100 MB 的行 = 100 MB 内存），与"不驻留全文"冲突。
    ///
    /// - `head_cut`：开头不是行首（**前面还有段**）；
    /// - `tail_cut`：结尾不是行尾（**后面还有段**）。
    ///
    /// 两个都真 = 中间段；都不真 = 不该用它（那就是普通行）。
    LongLine { head_cut: bool, tail_cut: bool },
}

/// 一行：文本 + 种类。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub text: String,
    pub kind: RowKind,
    /// 这一行**行首在文件里的字节偏移**。
    ///
    /// `0` = 未知（内存里造的行、或编码不是 UTF-8 时按块内比例估的值）。
    /// 它只服务两件事：`addr::row_at`（块内偏移 → 行号）与状态栏的"文件多深处"。
    ///
    /// **精度**：UTF-8 精确（解码不改变字节数）；UTF-16/GBK 解码后长度变了，
    /// 只能按块内比例估——导航条够用，别拿它做精确切分。
    pub origin: u64,
    /// 这一行的行尾（保存要原样还原）。
    ///
    /// 内存里造的行给 `Eol::None`——它不代表"文件里没有行尾"，只代表"这里不知道"。
    pub eol: crate::eol::Eol,
}

impl Row {
    pub fn normal(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            kind: RowKind::Normal,
            origin: 0,
            eol: crate::eol::Eol::None,
        }
    }

    /// 带行首字节与行尾的行（读文件时用）。
    pub fn at(text: impl Into<String>, origin: u64, eol: crate::eol::Eol) -> Self {
        Self {
            text: text.into(),
            kind: RowKind::Normal,
            origin,
            eol,
        }
    }

    /// 巨行的一段（不是完整的一行）。
    pub fn long_line(text: impl Into<String>, head_cut: bool, tail_cut: bool) -> Self {
        Self {
            text: text.into(),
            kind: RowKind::LongLine {
                head_cut,
                tail_cut,
            },
            origin: 0,
            eol: crate::eol::Eol::None,
        }
    }

    pub fn is_long_segment(&self) -> bool {
        matches!(self.kind, RowKind::LongLine { .. })
    }
}

/// 块前那段**对齐上下文**（`OVERLAP_ROWS` 行）读到了什么、为什么停。
///
/// 它**不是正文**：不进窗口的行数账、不显示、不参与地址；只给比较层当"上一行是
/// 什么"用。少了它，每跨一个块边界，段内的 Myers 就被切断一次，边界处那段宽度
/// 等于 Δ（两侧累计行数差）的内容会被两侧各判"独有"——界面上是一片看着像真的
/// **假缺行**，还会被算进差异统计（见施工计划「对齐上下文：边界重叠 512 行」）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OverlapStop {
    /// 没读（诊断关掉了，或块 0 没有"前面"）。
    #[default]
    Off,
    /// 凑够了要的行数。
    Rows,
    /// 到文件头了（不够要的行数，但前面就只有这么多）。
    Start,
    /// 撞上一条比窗口还长的行（巨行）：它当不了"上一行"，就地停。
    LongLine,
    /// 字节上限到了（行很宽，凑不满要的行数）。按已拿到的给，不硬读。
    ByteCap,
}

impl OverlapStop {
    /// 稳定键名（进 dump / 日志）。
    pub const fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Rows => "rows",
            Self::Start => "start",
            Self::LongLine => "long_line",
            Self::ByteCap => "byte_cap",
        }
    }
}

/// 块前那 512 行：由旧到新，**最后一条紧挨块首**（`rows.last()` 是块首的上一行）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Overlap {
    pub rows: Vec<Row>,
    pub stop: OverlapStop,
}

impl Overlap {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }
}

/// 一块的内容（行文本，已解码）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub index: usize,
    /// 块行：**共享持有**（`Rc`）。对齐模块的 `ChunkRows` 也拿这一份，
    /// 于是"同一块的文本"永远只有一份（2026-12-08 阶段 3-A）。
    pub rows: std::rc::Rc<Vec<Row>>,
    /// 块前那 512 行，**只给对齐用**（不进正文，见 [`Overlap`]）。
    pub overlap: Overlap,
}

/// 驻留中的一块：行 + 最近使用序号。
///
/// 块号**只做键**（见 `RowWindow.blocks`），所以这里不再存 `block` 字段——
/// 那会和键重复描述同一件事。
#[derive(Debug, Clone)]
struct ResidentBlock {
    rows: std::rc::Rc<Vec<Row>>,
    /// 越大越新（`RowWindow.seq` 发的号）。
    last_used: u64,
}

/// 行窗口（= 块驻留表）。
///
/// 驻留集合就是 `blocks` 的**键集**：不再另存 LRU 队列——那是同一事实两份，
/// 驱逐时两份都要维护，任何一次漏改就是"块还在、LRU 里没有"或反过来。
#[derive(Debug, Clone)]
pub struct RowWindow {
    /// 驻留的块：块号 → 这一块（行 + 最近使用序号）。
    blocks: BTreeMap<usize, ResidentBlock>,
    /// 最近使用的发号器（`seq` 越大越新）。
    seq: u64,
    /// 最多驻留几块。
    capacity: usize,
    /// **块表**：块号 → 这块有几行。包含所有读过的块，**驱逐不删**。
    ///
    /// 为什么单记一份：`read_rows` 要的是"文件多长"（滚动条口径），
    /// 而驻留行数随驱逐变小。用驻留去累加，读过的行会随滚动"蒸发"——
    /// 实测就少了 168 行（每块边界一条 `Fix` 落在已驱逐的块上，只进了 `pending`，
    /// 没进任何行数）。
    census: BTreeMap<usize, usize>,
    /// 行数据从哪来（判据要看："stream" = 逐块，"full" = 整篇）。
    source: &'static str,
    /// 毛刺池（每文件一个）。
    fringe: FringePool,
    /// 迁移留痕→阶段1-3：`pending` 是"脏行表"缺席时的补丁；阶段 4 接上脏行表后删。
    /// 落在已被驱逐的块上的修正，等那块重新读进来。
    /// 等块回来的修正：值 = (文本, 行首偏移)。
    pending: BTreeMap<(usize, Edge), (String, u64)>,
    /// 每块的**对齐上下文**（块前那 512 行）。**跟着块一起驱逐**：
    /// 留着已驱逐块的上下文等于把内存又按"读过的块数"涨回去。
    overlap: BTreeMap<usize, Overlap>,
}

impl RowWindow {
    /// **清空，重新开始一个"纪元"**（跳转到别处时用）。
    ///
    /// 跳转后窗口里的块与目标位置毫无关系，留着会让行数账、毛刺池全部指向错误的位置。
    /// 清理要彻底：块、块表、驱逐队列、毛刺池、待补修正——少一样，跳转后的第一屏
    /// 就会混进上一处的内容（症状是"跳过去看到的是旧文本"）。
    pub fn reset(&mut self) {
        self.blocks.clear();
        self.census.clear();
        self.seq = 0;
        self.fringe = FringePool::new();
        self.pending.clear();
        self.overlap.clear();
    }


    /// `capacity` = 最多驻留几块。B 仓的账是峰值 4 块（预取 90% / 释放 20%）。
    pub fn new(capacity: usize) -> Self {
        Self {
            blocks: BTreeMap::new(),
            seq: 0,
            capacity: capacity.max(1),
            census: BTreeMap::new(),
            source: "stream",
            fringe: FringePool::new(),
            pending: BTreeMap::new(),
            overlap: BTreeMap::new(),
        }
    }

    /// 整篇模式（不逐块）：判据要区分这两条路（`text_source`）。
    pub fn full(rows: usize) -> Self {
        let mut w = Self::new(usize::MAX);
        w.census.insert(0, rows);
        w.source = "full";
        w
    }

    pub fn source(&self) -> &'static str {
        self.source
    }

    /// 接手一块：结算毛刺 → 放进窗口 → 必要时驱逐。
    ///
    /// 返回的 `Fix` 已经**应用到驻留块上**，返回值只是"改了什么"的记录
    /// （给视口做局部重绘用；判据也拿它验"迟到修正发生了"）。
    pub fn accept(&mut self, block: Block, edges: BlockEdges) -> Vec<Fix> {
        // **合同**：`block.rows` 里**只有完整的行**，毛刺在 `edges` 里单独给。
        //
        // 这里千万**不要**再按 `edges` 去裁首/尾：读取器已经把半句剥出去了，
        // 再裁一次就是把一条真行白扔掉——实测每块少一行（62 块少 61 行），
        // 而且症状是"行数比 `wc -l` 少"，极难往这里想。
        let rows = block.rows;
        // **行数在插入时一次算定**：这一块贡献的行 = 完整行数 + 有首毛刺（那条
        // 跨块行归本块）。**不能**靠 `Fix::Head` 加减——修正的到达顺序不定，
        // 且落在已驱逐块上的修正只进 `pending`，计数就漏了（实测每块漏约 2 行）。
        let owned = rows.len() + usize::from(edges.head.is_some());
        self.insert_block(block.index, rows);
        self.census.insert(block.index, owned);
        // 对齐上下文与这一块同生共死：**不进 `census`**（它不是正文，
        // 算进去滚动条会变长、行号会整体偏）。
        self.overlap.insert(block.index, block.overlap);

        // 2) 结算毛刺
        let fixes = self.fringe.resolve(edges);
        for fix in &fixes {
            self.apply(fix);
        }

        // 3) 驱逐到容量以内（别把刚放进来那块赶走）
        self.evict_keeping(block.index);
        fixes
    }

    /// 一条修正落地。
    ///
    /// `Drop` **不处理**：窗口从来只存"完整的行"（半句在 `accept` 就裁掉了），
    /// 所以没有"先前那条半句行"可撤。池子仍然会发 `Drop`（它不知道窗口的存法），
    /// 这里明确忽略，免得把一条真行撤掉（第一版就是这么错的）。
    fn apply(&mut self, fix: &Fix) {
        match fix {
            Fix::Head(n, line, origin, eol) => {
                self.insert_head(*n, line.clone(), *origin, *eol)
            }
            Fix::Tail(n, line) => self.append_tail(*n, line.clone()),
            Fix::Drop(_, _) => {}
            // `Pending` = 这一侧还没定；不显示，等邻居到了会来一条 `Head/Tail`。
            Fix::Pending(_, _) => {}
            // 巨行的一段：自己成行，**不拼**。
            //
            // `HeadSegment`：这一块的首行是续段 → 插到首行位置（`head_cut`）。
            // 行数账不用动——它本来就按"本块有首毛刺"记过一行。
            Fix::HeadSegment(n, line) => {
                self.insert_row(*n, 0, Row::long_line(line.clone(), true, false));
            }
            // `TailSegment`：这一块的尾行是前一块那半截 → **归前一块**（`tail_cut`）。
            //
            // 行数账要 +1：那一截原先按"会被下一块拼走"记在下一块头上，
            // 现在它自成一行的、住在前一块——账要不跟着挪，`read_rows` 就少一行。
            Fix::TailSegment(n, line) => {
                let rows = self.blocks.get_mut(n).map(|d| d.rows.len()).unwrap_or(0);
                self.insert_row(*n, rows, Row::long_line(line.clone(), false, true));
                self.census.entry(*n).and_modify(|c| *c += 1);
            }
        }
    }

    /// 在第 `block` 块的第 `at` 行位置插一行（越界就补到末尾）。
    ///
    /// 巨行段用它：`at = 0` 是首段，`at = len` 是尾段。**不改行数账**
    /// （账由调用处按"这一行原先记在谁头上"决定加还是不动）。
    fn insert_row(&mut self, block: usize, at: usize, row: Row) {
        match self.blocks.get_mut(&block) {
            Some(d) => {
                let at = at.min(d.rows.len());
                // 共享中（对齐正拿着这一块）就先复制一份再改：`Rc::make_mut`
                // 只在引用计数 >1 时复制，平时零成本。
                std::rc::Rc::make_mut(&mut d.rows).insert(at, row);
            }
            // 块已驱逐：记进待补，那块回来时补上
            None => {
                let edge = if at == 0 { Edge::Head } else { Edge::Tail };
                let origin = row.origin;
                self.pending.insert((block, edge), (row.text, origin));
            }
        }
    }

    /// 块首插一行（拼好的跨块行归这里）。
    /// 插一行文本。**不改行数账**：账在 `accept` 插入那一刻就算定了（见那里）。
    fn insert_head(
        &mut self,
        block: usize,
        text: String,
        origin: u64,
        eol: crate::eol::Eol,
    ) {
        // **带 `origin`**：拼接行的行首在**上一块**里，这个偏移只能由毛刺池带过来；
        // 不给就会落到 `0`（"未知"），地址/百分比对块首行会指向文件头（2026-12-07）。
        match self.blocks.get_mut(&block) {
            Some(d) => {
                let mut r = Row::normal(text);
                r.origin = origin;
                // **行尾也要带上**：拼接行的行尾在**本块**（头毛刺那一行的行尾），
                // 不给就落到 `None`，判定"算不算同一行"时与整篇不一致（每块首行被误判成改过）。
                r.eol = eol;
                std::rc::Rc::make_mut(&mut d.rows).insert(0, r);
            }
            None => {
                self.pending.insert((block, Edge::Head), (text, origin));
            }
        }
    }

    /// 块尾补一行（本块尾毛刺 + 下一块首毛刺拼好的情形）。
    fn append_tail(&mut self, block: usize, text: String) {
        match self.blocks.get_mut(&block) {
            Some(d) => std::rc::Rc::make_mut(&mut d.rows).push(Row::normal(text)),
            None => {
                self.pending.insert((block, Edge::Tail), (text, 0));
            }
        }
    }

    fn insert_block(&mut self, index: usize, lines: std::rc::Rc<Vec<Row>>) {
        self.seq += 1;
        self.blocks.insert(
            index,
            ResidentBlock {
                rows: lines,
                last_used: self.seq,
            },
        );

        // 这块回来时，把等它的修正补上
        if let Some((v, o)) = self.pending.remove(&(index, Edge::Head)) {
            self.insert_head(index, v, o, crate::eol::Eol::None);
        }
        if let Some((v, _o)) = self.pending.remove(&(index, Edge::Tail)) {
            self.append_tail(index, v);
        }
    }

    /// 驱逐到 `capacity` 以内，但**保住 `keep` 这一块**。
    fn evict_keeping(&mut self, keep: usize) {
        while self.blocks.len() > self.capacity {
            // 最久没用的那块（保住 `keep`）。
            let Some(victim) = self
                .blocks
                .iter()
                .filter(|(b, _)| **b != keep)
                .min_by_key(|(_, d)| d.last_used)
                .map(|(b, _)| *b)
            else {
                break;
            };
            self.blocks.remove(&victim);
            // 上下文跟着块走：不删的话，滚动越久"重叠行"越多（每块 512 行），
            // 内存会按**读过的块数**涨，与"驻留有界"直接矛盾。
            self.overlap.remove(&victim);
        }
    }

    /// 这一块现在有哪些行（`None` = 这块没驻留，调用方该去读盘）。
    ///
    /// **行号不从这里出**：毛刺一拼行数就变，行号→块的映射归游标。
    pub fn lines_of(&self, block: usize) -> Option<&[Row]> {
        self.blocks.get(&block).map(|d| d.rows.as_slice())
    }

    /// 这一块的行（**共享句柄**）：对齐模块拿它建 `ChunkRows`，不复制文本。
    pub fn rows_rc(&self, block: usize) -> Option<std::rc::Rc<Vec<Row>>> {
        self.blocks.get(&block).map(|d| d.rows.clone())
    }

    /// 这一块的**对齐上下文**（块前那 512 行）。`None` = 这块没驻留。
    ///
    /// 比较层要的是"块首那一行前面是什么"，所以它跟着块取——块被驱逐了，
    /// 上下文也没了（那一块的比较得等它重读回来）。
    pub fn overlap_of(&self, block: usize) -> Option<&Overlap> {
        self.overlap.get(&block)
    }

    /// 驻留块里**最厚的那一份**上下文：`(实际拿了几行, 停在哪)`。
    ///
    /// 判据与 dump 用：`rows` 说明"重叠真的够 512"，`start`/`long_line` 说明
    /// "不是没读、而是前面就到头了 / 撞上巨行了"——两者形状一样（行数不足），
    /// 分不清就会把"文件开头"当成"重叠坏了"。
    pub fn overlap_stats(&self) -> (usize, &'static str) {
        let mut best = (0usize, OverlapStop::Off.key());
        for o in self.overlap.values() {
            if o.rows.len() >= best.0 && o.stop != OverlapStop::Off {
                best = (o.rows.len(), o.stop.key());
            }
        }
        best
    }

    /// 现在驻留的**巨行段**：`(块号, 头被截, 尾被截)`。
    ///
    /// 判据与自检用它证明"长行真的被拆成了多段、而且没被拼回一行"。
    /// 一段都没有 = 这个文件没有超块长行（最常见）。
    pub fn long_segments(&self) -> Vec<(usize, bool, bool)> {
        let mut out = Vec::new();
        for (block, d) in &self.blocks {
            for r in d.rows.iter() {
                if let RowKind::LongLine {
                    head_cut,
                    tail_cut,
                } = r.kind
                {
                    out.push((*block, head_cut, tail_cut));
                }
            }
        }
        out
    }

    /// 驻留的块号（升序）。视口按它决定"要读哪些块"。
    pub fn resident_block_ids(&self) -> Vec<usize> {
        self.blocks.keys().copied().collect()
    }

    /// 驻留了几块。
    pub fn resident_blocks(&self) -> usize {
        self.blocks.len()
    }

    /// 驻留了多少行。
    pub fn resident_rows(&self) -> usize {
        self.blocks.values().map(|d| d.rows.len()).sum()
    }

    /// 这一块的**首行是文件的第几行**（1 起；`None` = 前面有块还没读过，算不出来）。
    ///
    /// 为什么要它：给编辑器的行表要带**文件行号**（行号槽显示的就是它）。
    /// 以前按"块内第 i 行 + 1"给，于是滚到文件中间，行号槽从 1 重新开始——
    /// 同一栏里行号不单调，用户没法判断自己在哪（2026-12-04 实报）。
    ///
    /// 为什么可能 `None`：块表只记**读过**的块。10 GB 文件滚到中间时，前面还有
    /// 这一行的**行号 = 块内序号**（0 起；显示时 +1）。
    ///
    /// **行号就是 (y, z)**（搭档 2026-12-05）：≤8 MB 整篇 y≡1，也就是 (1,z)；
    /// >8 MB 时 y = 块号、z = 块内自然数。**全局与分块没有两套编号**，
    /// 所以这里**不给**"前面各块加起来"的绝对行号（那是我一度自己加的，已撤）。
    /// 块在全文的位置由地址框的 `y`（全文块号）表达，不靠行号。
    pub fn line_of(&self, _block: usize, row: usize) -> u32 {
        row as u32 + 1
    }

    /// 这一行的**地址坐标** `(y, z)`：全文第几块、块内第几行（**都 1 起**，显示口径）。
    ///
    /// 载入模块把这两个数**连同行一起交出去**：上层只管拼 `x%-y-z`，不做 ±1。
    /// `(y, z)` 是驻留行表的属性——每读一块它就换一次，只有这一层同时知道两样。
    pub fn yz_of(&self, block: usize, row: usize) -> (u64, u64) {
        (block as u64 + 1, row as u64 + 1)
    }

    /// 某块在块表里记了几行（诊断用：对账"驻留行数"与"记账行数"）。
    pub fn census_of(&self, block: usize) -> Option<usize> {
        self.census.get(&block).copied()
    }

    /// 累计读了多少行（滚动条用）：按**块表**算，驱逐不影响它。
    /// **驻留账**：`(块数, 行数, 文本占用字节, 行结构占用字节)`。
    ///
    /// 内存点位要能逐项对账，不能只有"工作集"一个总数——工作集里还混着
    /// 读缓冲、对齐表、编辑器行表、进程底噪。
    pub fn footprint(&self) -> (usize, usize, usize, usize) {
        let mut rows = 0usize;
        let mut text = 0usize;
        for b in self.blocks.values() {
            rows += b.rows.len();
            for r in b.rows.iter() {
                text += r.text.capacity();
            }
        }
        for (_, (t, _)) in self.pending.iter() {
            text += t.capacity();
        }
        let hdr = rows * std::mem::size_of::<Row>();
        (self.blocks.len(), rows, text, hdr)
    }

    pub fn read_rows(&self) -> usize {
        self.census.values().sum()
    }

    /// 窗口第一行的全局行号（= 累计读 − 驻留；s90 的 A8 就是这条）。
    pub fn first_row(&self) -> usize {
        self.read_rows().saturating_sub(self.resident_rows())
    }

    /// 驻留行文本总量（字符数）——判据用它证明"驻留文字有界"。
    pub fn resident_chars(&self) -> usize {
        self.blocks
            .values()
            .flat_map(|d| d.rows.iter())
            .map(|r| r.text.chars().count())
            .sum()
    }

    /// 还有等修正的块吗（自检用）。
    pub fn pending_fixes(&self) -> usize {
        self.pending.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blk(i: usize, v: &[&str]) -> Block {
        Block {
            index: i,
            rows: std::rc::Rc::new(v.iter().map(|s| Row::normal(*s)).collect()),
            overlap: Overlap::default(),
        }
    }

    /// 巨行的一段（整块都是同一行）。
    fn seg(i: usize, head_cut: bool, tail_cut: bool, text: &str) -> Block {
        Block {
            index: i,
            rows: std::rc::Rc::new(vec![Row::long_line(text, head_cut, tail_cut)]),
            overlap: Overlap::default(),
        }
    }

    /// 取某块的行文本（测试里比文本，不比 kind）。
    fn texts(w: &RowWindow, b: usize) -> Vec<String> {
        w.lines_of(b)
            .unwrap()
            .iter()
            .map(|r| r.text.clone())
            .collect()
    }

    /// 块进来就按块号取得到行；累计读与驻留两个数都照记。
    #[test]
    fn blocks_are_addressable_and_counted() {
        let mut w = RowWindow::new(4);
        w.accept(blk(0, &["a", "b"]), BlockEdges::new(0, None, None));
        w.accept(blk(1, &["c", "d"]), BlockEdges::new(1, None, None));
        assert_eq!(w.read_rows(), 4);
        assert_eq!(w.resident_rows(), 4);
        assert_eq!(w.resident_blocks(), 2);
        assert_eq!(w.resident_block_ids(), vec![0, 1]);
        assert_eq!(texts(&w, 0), ["a", "b"]);
        assert_eq!(texts(&w, 1), ["c", "d"]);
        assert_eq!(w.lines_of(2), None, "没读过的块取不到");
    }

    /// 跨块半行：块 0 尾 "hel" + 块 1 首 "lo" → 块 1 首行变 "hello"，块 0 那条半句被撤。
    ///
    /// **总行数不变**（两条半句合成一行）——这就是为什么行号必须归游标：
    /// 窗口自己算的话，这一拼就会把后面所有行的编号弄错。
    #[test]
    fn burrs_join_into_one_line() {
        let mut w = RowWindow::new(4);
        // 合同：`rows` 只放**完整行**，半句（"hel"/"lo"）只在 edges 里
        w.accept(
            blk(0, &["first"]),
            BlockEdges::new(0, None, Some("hel".to_string())),
        );
        let fixes = w.accept(
            blk(1, &["second"]),
            BlockEdges::new(1, Some("lo".to_string()), None),
        );
        assert!(fixes.iter().any(|f| matches!(f, Fix::Head(1, _, _, _))), "{fixes:?}");
        assert!(
            fixes.iter().any(|f| matches!(f, Fix::Drop(0, Edge::Tail))),
            "{fixes:?}"
        );
        assert_eq!(texts(&w, 0), ["first"], "块 0 的半句被撤掉了");
        assert_eq!(texts(&w, 1), ["hello", "second"], "拼好的行在块 1 首");
        assert_eq!(w.resident_rows(), 3, "不能多出一行");
    }

    /// 驻留封顶：读 5 块只留 3 块，但"累计读"照记（滚动条不缩）。
    #[test]
    fn residency_is_capped_but_read_count_keeps_growing() {
        let mut w = RowWindow::new(3);
        for i in 0..5 {
            w.accept(blk(i, &["x", "y"]), BlockEdges::new(i, None, None));
        }
        assert_eq!(w.resident_blocks(), 3);
        assert_eq!(w.resident_rows(), 6);
        assert_eq!(w.read_rows(), 10, "累计读要照记（5 块 × 2 行）");
        assert_eq!(w.resident_block_ids(), vec![2, 3, 4], "留下的是最近三块");
        assert_eq!(w.lines_of(0), None, "被驱逐的块取不到 —— 调用方该去读盘");
    }

    /// **迟到修正**：先读块 1（首行是半句），后读块 0，块 1 的首行要被换成完整行。
    #[test]
    fn late_correction_patches_the_earlier_block() {
        let mut w = RowWindow::new(4);
        w.accept(
            blk(1, &["second"]),
            BlockEdges::new(1, Some("lo".to_string()), None),
        );
        assert_eq!(texts(&w, 1), ["second"], "块 1 只有真行");
        let fixes = w.accept(
            blk(0, &["first"]),
            BlockEdges::new(0, None, Some("hel".to_string())),
        );
        assert!(fixes.iter().any(|f| matches!(f, Fix::Head(1, _, _, _))), "{fixes:?}");
        assert_eq!(texts(&w, 1)[0], "hello", "块 1 的首行被迟到修正了");
        assert_eq!(texts(&w, 0), ["first"]);
    }

    /// 修正落在**已被驱逐**的块上：记着，等那块回来再补。
    #[test]
    fn fixes_for_evicted_blocks_wait_for_them() {
        let mut w = RowWindow::new(1);
        w.accept(blk(1, &[]), BlockEdges::new(1, Some("lo".to_string()), None));
        // 只驻留 1 块；块 2 进来会把块 1 赶走
        w.accept(blk(2, &["third"]), BlockEdges::new(2, None, None));
        assert_eq!(w.pending_fixes(), 0, "块 1 的毛刺还在池里，没发修正");

        // 块 0 到了：拼出 hello，但块 1 已被驱逐 → 进 pending
        w.accept(blk(0, &[]), BlockEdges::new(0, None, Some("hel".to_string())));
        assert!(w.pending_fixes() > 0, "给已驱逐块的修正要先记着");

        // 块 1 再读回来 → 立刻补上
        w.accept(blk(1, &[]), BlockEdges::new(1, None, None));
        assert_eq!(w.pending_fixes(), 0, "回来就该消化掉");
        assert_eq!(texts(&w, 1)[0], "hello");
    }

    /// 驻留文字有界：5 块只在内存里留 2 块的字数。
    #[test]
    fn resident_chars_are_bounded() {
        let mut w = RowWindow::new(2);
        for i in 0..5 {
            w.accept(blk(i, &["0123456789"]), BlockEdges::new(i, None, None));
        }
        assert_eq!(w.resident_chars(), 20, "2 块 × 10 字");
        assert_eq!(w.read_rows(), 5);
    }

    /// **巨行 = 每块一段、各自成行**（2026-11-20 规则：不允许跨块巨行存在）。
    ///
    /// 一条比一块长的行，显示成 N 行，每行带"头/尾被截"两个 bit；
    /// 绝不拼回一行（拼就要物化整行，100 MB 的行 = 100 MB 内存）。
    #[test]
    fn long_line_blocks_stay_separate_rows() {
        let mut w = RowWindow::new(4);
        w.accept(seg(0, false, true, "aaaa"), BlockEdges::segment(0));
        w.accept(seg(1, true, false, "bbbb"), BlockEdges::segment(1));
        assert_eq!(w.resident_rows(), 2, "两段就是两行，不许拼");
        assert_eq!(texts(&w, 0), ["aaaa"]);
        assert_eq!(texts(&w, 1), ["bbbb"]);
        assert_eq!(
            w.long_segments(),
            vec![(0, false, true), (1, true, false)],
            "尾被截 / 头被截 各就各位"
        );
        assert!(w.lines_of(0).unwrap()[0].is_long_segment());
    }

    /// **上一块那半截，在下一块是巨行段时自成一行的段**（归上一块）。
    ///
    /// 这是"不允许跨块巨行"唯一需要改动毛刺池的地方：原本要拼的两半，
    /// 现在各成一行；行数账也要跟着挪（那一截不再记在下一块头上）。
    #[test]
    fn a_tail_piece_becomes_its_own_row_when_the_next_block_is_a_segment() {
        let mut w = RowWindow::new(4);
        // 块 0：有一个完整行 + 尾部半截（普通毛刺，等着配对）
        w.accept(blk(0, &["first"]), BlockEdges::new(0, None, Some("hel".to_string())));
        assert_eq!(w.read_rows(), 1, "半截还没成行");
        // 块 1：整块是同一行 → 那块半截不拼了，自成一行的段
        let fixes = w.accept(
            seg(1, true, false, "lo more"),
            BlockEdges::segment(1),
        );
        assert!(
            fixes.iter().any(|f| matches!(f, Fix::TailSegment(0, _))),
            "{fixes:?}"
        );
        assert_eq!(texts(&w, 0), ["first", "hel"], "半截自成一行的、住在块 0");
        assert_eq!(texts(&w, 1), ["lo more"]);
        assert_eq!(w.read_rows(), 3, "两个完整行 + 一段");
        assert_eq!(
            w.long_segments(),
            vec![(0, false, true), (1, true, false)]
        );
    }

    /// 整篇模式：`source` 是 `full`，不驻留块（判据靠这个区分两条路）。
    #[test]
    fn full_mode_reports_full() {
        let w = RowWindow::full(6000);
        assert_eq!(w.source(), "full");
        assert_eq!(w.resident_blocks(), 0);
        assert_eq!(w.read_rows(), 6000);
    }

    /// **对齐上下文跟着块走**：进窗口时不进行数账，块被驱逐时一起走。
    ///
    /// 两件事各有一个错法：算进行数账 → 滚动条变长、地址整体偏；
    /// 驱逐时不删 → 每块留 512 行，滚动越久内存越大（与"驻留有界"直接矛盾）。
    #[test]
    fn overlap_rides_with_its_block_and_never_counts_as_rows() {
        let mut w = RowWindow::new(2);
        let mut b = blk(0, &["a", "b"]);
        b.overlap = Overlap {
            rows: vec![Row::normal("x"), Row::normal("y")],
            stop: OverlapStop::Start,
        };
        w.accept(b, BlockEdges::new(0, None, None));
        assert_eq!(w.read_rows(), 2, "重叠行不许进行数账");
        assert_eq!(w.resident_rows(), 2, "重叠行也不许算驻留行");
        assert_eq!(w.overlap_of(0).map(|o| o.len()), Some(2));
        assert_eq!(w.overlap_stats(), (2, "start"));

        // 再读两块（容量 2）→ 块 0 被驱逐，上下文也跟着不见
        w.accept(blk(1, &["c"]), BlockEdges::new(1, None, None));
        w.accept(blk(2, &["d"]), BlockEdges::new(2, None, None));
        assert_eq!(w.overlap_of(0), None, "驱逐了块却留着上下文 = 内存按读过块数涨");
    }
}
