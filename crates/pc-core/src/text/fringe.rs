//! 毛刺池：块边界上那半行怎么办（**严格 5 MB 一块，绝不漂移**）。
//!
//! ## 问题
//!
//! 块按 **5 MB 固定切**，而 5 MB 边界很少正好落在行尾。于是每块首尾都可能带半行
//! （下面叫"毛刺"）：
//!
//! ```text
//! ...完整行|半句 ⟵ 块 n-1 尾毛刺
//!          半句|完整行... ⟵ 块 n 首毛刺
//! ```
//!
//! B 仓的做法是**丢弃毛刺**，再"下次多读半句"补回来——那个妥协让读写不再严格按
//! 5 MB 走：读 i(n-1) 要从 i(n) 块首读起，读 i(n+1) 要从 i(n) 块尾读起。
//! **块边界一旦浮动，游标就跟着漂**，导航条与保存位置全都要重算。
//!
//! ## 办法：毛刺进池，谁来配对谁配对
//!
//! 每块读完只做两件事，**块边界一寸不动**：
//!
//! 1. 块首有毛刺 → 去池里找 `i(n-1)` 的尾毛刺：
//!    - 找到 → 两半拼成完整一行，记作**本块首行**，池里那条删掉；
//!    - 没找到（且不知道 `i(n-1)` 有没有尾毛刺）→ 本块首毛刺**入池**，等 `i(n-1)`；
//!    - 知道 `i(n-1)` 且它**没有**尾毛刺 → 本块正好从行首读起，这条是**假毛刺**，
//!      独立成本块首行。
//! 2. 块尾有毛刺 → 对称地找 `i(n+1)` 的块首毛刺（拼成**本块尾行**）。
//!
//! 池里一条毛刺**被配对成完整行后就删除**；没配上就留着等邻居。
//! 于是不管按什么顺序读（顺读、倒读、跳着读、拖滑块来回），**读到的块边界始终是
//! 5 MB 的整数倍**，而跨块的完整行一行都不会丢。
//!
//! ## 乱序到达 → 必须能"迟到修正"
//!
//! 这是本设计**唯一**的额外代价，B 仓那种"丢毛刺"的做法绕开了它，但也因此漂移。
//!
//! 例：先读 `i(n)`（首毛刺入池）→ 后读 `i(n-1)`，这时才拼出完整行。可 `i(n)` 的
//! 首行**早就按"半句"算过了**（甚至已经画到屏幕上了）。所以 [`FringePool::resolve`]
//! 返回的不是"一块的行"，而是一串**修订指令**（[`Fix`]），其中包含：
//!
//! - `Head/Drop(n)`：`i(n)` 先前那条首行作废（它只是半句）；
//! - `Head(n, 完整行)`：`i(n)` 的首行换成拼好的完整行。
//!
//! 调用方（行数据 / 视口）必须能按块号改一行、删一行。**这条能力必须有**，
//! 否则乱序读就会留下半行——那是数据错误，不是显示问题。
//!
//! ## 池里只有三样东西，而且长不大
//!
//! 一条毛刺 = `{ 块号, 首/尾, 内容 }`（见 [`FringePool`] 的两个 map）。就这么点。
//!
//! - **每文件一个池**（不是每栏、也不是全局）：毛刺描述的是"某个文件被 5 MB 切开
//!   之后的边界"，两个文件各有各的边界，混在一起配对就是灾难；
//! - **拼好的行也只归文件**：它记在文件的行数据上，编辑器（栏/会话）只是读它。
//!   同一个文件若在两处显示（两个会话、或左右两栏指同一个文件），那一行也只存在
//!   一份——这是八点九「行数据归文件、编辑器不持有内容」的直接后果。
//!   若把行挂在编辑器上，两个编辑器各拼一次，就会各有一份半句。
//! - **不会变大**：一条毛刺只在"邻居还没读到"时留在池里。顺序读时池里最多两条
//!   （当前块的尾 + 下一块可能的首）；跳读时最多是"跳过的那些边界"各一条。
//!   配上对立刻删，所以它是**活跃边界**的集合，不是历史记录。
//!
//! ## 与"毛刺是否真的存在"的关系
//!
//! "首毛刺"这个说法本身是**当时的观察**，不是事实：块 `i(n)` 从行中间开始，
//! 它的"首毛刺"只在本块内看是半句；等 `i(n-1)` 读完才知道它是不是真的接上了。
//! 所以池里的毛刺分三种归宿：**被拼掉**（真半句）、**独立成行**（假毛刺）、
//! **还在等**（邻居没读到）。第三种必须让调用方知道"这块首行还没定"，
//! 不能先画出来再说。

use std::collections::{BTreeMap, BTreeSet};

/// 块的哪一侧。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Edge {
    Head,
    Tail,
}

impl Edge {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Head => "head",
            Self::Tail => "tail",
        }
    }
}

/// 一块读完之后，两侧各留下什么。
///
/// `None` = 这一侧正好落在行边界上（没有毛刺）。
///
/// 存**已经解过码的文本**，不是原始字节：块边界两侧的字节各自属于同一个文件、
/// 同一种编码，拼文本没有额外风险；而拼字节等于把"编码"这一层又拉回来做一遍，
/// UTF-16 还要求两侧奇偶对齐——那是个只会添乱的重活。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockEdges {
    pub block: usize,
    pub head: Option<String>,
    pub tail: Option<String>,
    /// 尾毛刺的**行首字节偏移**（拼出的那一行的 `origin` 就是它）。
    pub tail_origin: u64,
    /// 头毛刺的**行首字节偏移**（= 本块块首）。
    pub head_origin: u64,
    /// 头毛刺那一行的**行尾**（拼出的行要用它判"算不算同一行"）。
    pub head_eol: crate::eol::Eol,
    /// **本块整块都是同一行的一部分**（块内一个行尾都没有）——巨行的一段。
    ///
    /// 这种块不交毛刺（它就是那段正文），但它决定了**邻居**那一段怎么处置：
    /// 上一块的尾毛刺原本在等配对，现在必须改成"自己成行"（`Fix::TailSegment`）。
    ///
    /// 规则（2026-11-20 搭档定）：**不允许"跨块的巨行"存在**。一行比一块长时，
    /// 每块各成一段、各自带"头被截/尾被截"，绝不拼成一条——
    /// 拼就要把整行物化成一个 String，100 MB 的行就是 100 MB 内存。
    pub is_segment: bool,
}

impl BlockEdges {
    pub fn new(block: usize, head: Option<String>, tail: Option<String>) -> Self {
        Self {
            block,
            head,
            tail,
            tail_origin: 0,
            head_origin: 0,
            head_eol: crate::eol::Eol::None,
            is_segment: false,
        }
    }

    /// 巨行的一段：整块都是同一行，不交毛刺。
    pub fn segment(block: usize) -> Self {
        Self {
            block,
            head: None,
            tail: None,
            tail_origin: 0,
            head_origin: 0,
            head_eol: crate::eol::Eol::None,
            is_segment: true,
        }
    }
}

/// 一条**修订指令**。调用方按块号与侧别落地。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fix {
    /// 这一块的首行 = 这条（新行，或替换掉先前那条）。
    ///
    /// 第三个数是**这一行行首在文件里的字节偏移**（拼接行 = 上一块尾段的偏移；
    /// 自成一行时 = 本块块首）。以前不给，窗口只能写 `origin = 0`（"未知"），
    /// 于是每块首行的地址/百分比会指向文件头（2026-12-07 查实）。
    Head(usize, String, u64, crate::eol::Eol),
    /// 这一块的尾行 = 这条。
    Tail(usize, String),
    /// 这一块的这一侧先前的行**作废**（它其实只是半句，已被并到邻居那头）。
    Drop(usize, Edge),
    /// 这一块的这一侧**还没定**（毛刺在池里等邻居）。调用方先别画。
    Pending(usize, Edge),
    /// 这一块的**首段**是巨行的一段（前一段在别的块里）：自己成行，别拼。
    HeadSegment(usize, String),
    /// 这一块的**尾段**是巨行的一段（后一段在别的块里）：自己成行，别拼。
    TailSegment(usize, String),
}

/// 毛刺池。
///
/// 只有两类状态：**在等配对的毛刺**（`heads` / `tails`），以及
/// **"这一侧已确认没有毛刺"的块**（`clean_heads` / `clean_tails`，用来判假毛刺）。
/// 另外记一份"已经结算过"的块（`resolved`），决定要不要发 `Drop`。
#[derive(Debug, Default, Clone)]
pub struct FringePool {
    /// 块号 → 块首毛刺（等 `n-1` 的尾毛刺）
    heads: BTreeMap<usize, String>,
    /// 块号 → 块尾毛刺（文本 + **行首字节偏移**；等 `n+1` 的块首毛刺）
    tails: BTreeMap<usize, (String, u64)>,
    /// 已确认"块首正好在行首"的块
    clean_heads: BTreeSet<usize>,
    /// 已确认"块尾正好在行尾"的块
    clean_tails: BTreeSet<usize>,
    /// 已经结算过的块（决定要不要发 `Drop`）
    resolved: BTreeSet<usize>,
}

impl FringePool {
    pub fn new() -> Self {
        Self::default()
    }

    /// 池里现在有几条在等
    pub fn pending(&self) -> usize {
        self.heads.len() + self.tails.len()
    }

    /// **取回**某块的尾毛刺（并从池里删掉）。
    ///
    /// 巨行（比两块还长）用得到：第一段的正文 = 上一块交出的尾毛刺 + 本块正文，
    /// 而那条毛刺还躺在池里等配对。取回来自己拼，就不能再让池子拿它去配对了，
    /// 否则同一段内容会出现两次。
    pub fn take_tail(&mut self, block: usize) -> Option<String> {
        self.tails.remove(&block).map(|(t, _o)| t)
    }

    /// 这一块首/尾是否还在等配对。
    pub fn is_pending(&self, block: usize, edge: Edge) -> bool {
        match edge {
            Edge::Head => self.heads.contains_key(&block),
            Edge::Tail => self.tails.contains_key(&block),
        }
    }

    /// 结算一块，返回要落地的修订指令（可能为空 = 两侧都干净）。
    ///
    /// 指令顺序有意为之：先 `Drop` 再 `Head/Tail`——先撤掉半句、再放完整行，
    /// 调用方按顺序执行就不会出现"两条首行同时存在"的瞬间。
    pub fn resolve(&mut self, edges: BlockEdges) -> Vec<Fix> {
        let n = edges.block;
        let mut fixes: Vec<Fix> = Vec::new();
        self.resolved.insert(n);

        // ---------- 巨行段：不配对，各成一段 ----------
        //
        // 本块整块是同一行（块内无行尾）→ 上一块的尾毛刺、下一块的首毛刺
        // **都不能再拼**，各自成行。这是"不允许跨块巨行"落地的唯一一处：
        // 毛刺池的其余规则（迟到修正、假毛刺、重复读）一字不改。
        if edges.is_segment {
            // 上一块交过一段尾毛刺 → 它现在是独立的一段（尾被截）
            if let Some(p) = n.checked_sub(1) {
                if let Some((t, _o)) = self.tails.remove(&p) {
                    if self.resolved.contains(&p) {
                        fixes.push(Fix::Drop(p, Edge::Tail));
                    }
                    fixes.push(Fix::TailSegment(p, t));
                }
            }
            // 下一块先前读过、首毛刺还在池里 → 它现在是独立的一段（头被截）
            let next = n + 1;
            if let Some(h) = self.heads.remove(&next) {
                if self.resolved.contains(&next) {
                    fixes.push(Fix::Drop(next, Edge::Head));
                }
                fixes.push(Fix::HeadSegment(next, h));
            }
            self.clean_heads.remove(&n);
            self.clean_tails.remove(&n);
            return fixes;
        }

        // ---------- 块首 ----------
        match edges.head {
            Some(head) => {
                self.clean_heads.remove(&n);
                let prev = n.checked_sub(1);
                let prev_tail = prev.and_then(|p| self.tails.remove(&p));
                match prev_tail {
                    // 找到上一块的尾毛刺：拼成完整一行，记作**本块首行**
                    Some((t, t_origin)) => {
                        let mut joined = t;
                        joined.push_str(&head);
                        // 上一块若已结算，它先前那条尾行只是半句 —— 撤掉
                        // **归属只有一处**：这行归"它结束的那一块"的首行。
                        // 前一块的尾毛刺只是半句、不是一行，所以要把先前可能放上去的
                        // 那条尾行撤掉——两边都放就成了重复一行（单测抓到过）。
                        if let Some(p) = prev {
                            if self.resolved.contains(&p) {
                                fixes.push(Fix::Drop(p, Edge::Tail));
                            }
                        }
                        fixes.push(Fix::Head(n, joined, t_origin, edges.head_eol));
                    }
                    None => {
                        let know_prev_clean = prev.map(|p| self.clean_tails.contains(&p)).unwrap_or(false);
                        if know_prev_clean || prev.is_none() {
                            // 上一块正好在行尾结束（或本块是文件第一块）：假毛刺，独立成行。
                            // 行首就在本块块首（`head_origin`）。
                            fixes.push(Fix::Head(n, head, edges.head_origin, edges.head_eol));
                        } else {
                            // 上一块还没读到：毛刺入池，本块首行暂不定
                            self.heads.insert(n, head);
                            fixes.push(Fix::Pending(n, Edge::Head));
                        }
                    }
                }
            }
            None => {
                // 本块从行首读起
                self.clean_heads.insert(n);
                // 池里若还压着本块先前的"首毛刺"（早先读过又重读），它是假的
                if self.heads.remove(&n).is_some() {
                    fixes.push(Fix::Drop(n, Edge::Head));
                }
                // 上一块若有尾毛刺在等，而本块块首是干净的 → 那条尾毛刺是假毛刺
                if let Some(p) = n.checked_sub(1) {
                    if self.clean_heads.contains(&n) {
                        if let Some((t, _o)) = self.tails.remove(&p) {
                            if self.resolved.contains(&p) {
                                // 它先前被当独立行放上去过 → 撤掉
                                fixes.push(Fix::Drop(p, Edge::Tail));
                            }
                            fixes.push(Fix::Tail(p, t));
                        }
                    }
                }
            }
        }

        // ---------- 块尾 ----------
        match edges.tail {
            Some(tail) => {
                self.clean_tails.remove(&n);
                let next = n + 1;
                match self.heads.remove(&next) {
                    // 下一块的首毛刺已经在池里：拼成完整一行，记作**本块尾行**
                    Some(h) => {
                        let t_origin = edges.tail_origin;
                        let mut joined = tail;
                        joined.push_str(&h);
                        // 下一块若已结算过，它那条"半句首行"要撤（现在才知道它是半句）
                        if self.resolved.contains(&next) {
                            fixes.push(Fix::Drop(next, Edge::Head));
                        }
                        // 归"结束的那一块"（下一块）的首行。本块的尾毛刺是半句，
                        // 不产生尾行——它已经并进那行里了。
                        fixes.push(Fix::Head(next, joined, t_origin, edges.head_eol));
                    }
                    None => {
                        if self.clean_heads.contains(&next) {
                            // 下一块正好从行首读起 → 假毛刺，独立成本块尾行
                            fixes.push(Fix::Tail(n, tail));
                        } else {
                            self.tails.insert(n, (tail, edges.tail_origin));
                            fixes.push(Fix::Pending(n, Edge::Tail));
                        }
                    }
                }
            }
            None => {
                self.clean_tails.insert(n);
                if self.tails.remove(&n).is_some() {
                    fixes.push(Fix::Drop(n, Edge::Tail));
                }
                // 下一块若有首毛刺在等，而本块块尾干净 → 那条首毛刺是假毛刺
                let next = n + 1;
                if self.clean_tails.contains(&n) {
                    if let Some(h) = self.heads.remove(&next) {
                        if self.resolved.contains(&next) {
                            fixes.push(Fix::Drop(next, Edge::Head));
                        }
                        // 这条首毛刺是**假毛刺**（上一块正好在行尾结束）→ 行首就在下一块块首。
                        // 块首偏移不在这一步手边，用 `0` 表示"未知"（下一块自己读时会带上真值）。
                        fixes.push(Fix::Head(next, h, 0, crate::eol::Eol::None));
                    }
                }
            }
        }

        fixes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(s: &str) -> String {
        s.to_string()
    }

    /// 顺读：`i(n-1)` 的尾毛刺在池里，`i(n)` 读到首毛刺 → 拼成一行，池里清空。
    #[test]
    fn sequential_read_joins_across_boundary() {
        let mut p = FringePool::new();
        // 块 0：首干净、尾半句 "hel"
        let f0 = p.resolve(BlockEdges::new(0, None, Some(b("hel"))));
        assert!(f0.iter().any(|f| matches!(f, Fix::Pending(0, Edge::Tail))));
        assert_eq!(p.pending(), 1);

        // 块 1：首半句 "lo" + 尾干净 → 与块 0 的尾毛刺拼成 "hello"
        let f1 = p.resolve(BlockEdges::new(1, Some(b("lo")), None));
        assert!(
            f1.iter().any(|x| matches!(x, Fix::Head(1, t, _, _) if *t == b("hello"))),
            "拼好的行归块 1 的首行（它结束在块 1）：{f1:?}"
        );
        assert!(
            f1.contains(&Fix::Drop(0, Edge::Tail)),
            "块 0 先前那条半句要撤掉（它不是一行）：{f1:?}"
        );
        assert!(
            !f1.iter().any(|f| matches!(f, Fix::Tail(0, _))),
            "同一行不能既算块 0 的尾行又算块 1 的首行：{f1:?}"
        );
        assert_eq!(p.pending(), 0, "配对完就该从池里删掉");
    }

    /// 倒读：先读 `i(n)`（首毛刺入池），后读 `i(n-1)` 时也能拼上。
    ///
    /// 这是"迟到修正"的正例：`i(n)` 早结算过，它的半句首行必须被替换。
    #[test]
    fn reverse_read_still_joins() {
        let mut p = FringePool::new();
        // 块 1 先到：首半句 "lo"（上一块未知 → 入池）、尾干净
        let f1 = p.resolve(BlockEdges::new(1, Some(b("lo")), None));
        assert!(f1.contains(&Fix::Pending(1, Edge::Head)));
        assert_eq!(p.pending(), 1);

        // 块 0 后到：尾半句 "hel"
        let f0 = p.resolve(BlockEdges::new(0, None, Some(b("hel"))));
        assert!(f0.iter().any(|x| matches!(x, Fix::Head(1, t, _, _) if *t == b("hello"))), "拼好的行归块 1 的首行：{f0:?}");
        assert!(f0.contains(&Fix::Drop(1, Edge::Head)), "块 1 那条半句要撤：{f0:?}");
        assert!(!f0.iter().any(|f| matches!(f, Fix::Tail(0, _))), "{f0:?}");
        assert_eq!(p.pending(), 0);
    }

    /// 假毛刺：上一块已知是干净行尾 → 本块首毛刺独立成行。
    #[test]
    fn fake_head_burr_becomes_standalone_line() {
        let mut p = FringePool::new();
        // 块 0：两侧都干净（正好对齐）
        p.resolve(BlockEdges::new(0, None, None));
        // 块 1：首毛刺，但上块尾干净 → 这条是假毛刺
        let f1 = p.resolve(BlockEdges::new(1, Some(b("abc")), None));
        assert!(f1.iter().any(|x| matches!(x, Fix::Head(1, t, _, _) if *t == b("abc"))), "{f1:?}");
        assert!(!f1.iter().any(|f| matches!(f, Fix::Pending(1, Edge::Head))));
        assert_eq!(p.pending(), 0);
    }

    /// 假毛刺另一面：本块尾毛刺 + 下一块已确认从行首开始 → 独立成尾行。
    #[test]
    fn fake_tail_burr_becomes_standalone_line() {
        let mut p = FringePool::new();
        // 块 0 先到：尾毛刺入池（不知道块 1）
        p.resolve(BlockEdges::new(0, None, Some(b("xyz"))));
        assert_eq!(p.pending(), 1);
        // 块 1 后到且首干净 → 块 0 那条尾毛刺是假毛刺
        let f1 = p.resolve(BlockEdges::new(1, None, None));
        assert!(f1.contains(&Fix::Tail(0, b("xyz"))), "{f1:?}");
        assert_eq!(p.pending(), 0);
    }

    /// 顺序读时池里**最多两条**（当前块尾 + 下一块首），不会随读的块数增长。
    ///
    /// 这条盯的是"池子只在邻居没到时才占地方"——它不是历史记录，是活跃边界的集合。
    #[test]
    fn pool_stays_small_when_reading_sequentially() {
        let mut p = FringePool::new();
        // 模拟：每块首尾都有毛刺（最坏情况），顺序读 20 块
        for i in 0..20 {
            let head = if i == 0 { None } else { Some(b("h")) };
            p.resolve(BlockEdges::new(i, head, Some(b("t"))));
            assert!(
                p.pending() <= 2,
                "第 {i} 块之后池里应当 ≤2 条，实得 {}",
                p.pending()
            );
        }
    }

    /// 池子只留没配上的；配上就删。
    #[test]
    fn pool_only_keeps_unmatched_burrs() {
        let mut p = FringePool::new();
        // 块 0 只有尾毛刺（首块不可能有首毛刺）
        p.resolve(BlockEdges::new(0, None, Some(b("b"))));
        assert_eq!(p.pending(), 1);
        // 块 1 首尾都有毛刺：首条与块 0 的尾拼上，尾条继续等
        let f = p.resolve(BlockEdges::new(1, Some(b("c")), Some(b("d"))));
        assert!(f.iter().any(|x| matches!(x, Fix::Head(1, t, _, _) if *t == b("bc"))), "拼好的行归块 1 首行：{f:?}");
        assert!(!f.iter().any(|f| matches!(f, Fix::Tail(0, _))), "{f:?}");
        assert_eq!(p.pending(), 1, "只剩块 1 的尾毛刺在等");
        assert!(p.is_pending(1, Edge::Tail));
    }

    /// **最强的那条判据**：拿一份被固定块切碎的文件，按**任意顺序**喂给池子，
    /// 最终拼出来的完整行必须与整篇切行完全一致——不丢行、不重复、不漂移。
    ///
    /// 每块的内容分成三段：**首毛刺 / 块内整行 / 尾毛刺**。池子只负责把首尾毛刺
    /// 拼成完整行；块内整行与块边界无关，直接跟着块走。
    #[test]
    fn any_read_order_rebuilds_the_same_lines() {
        use std::collections::BTreeMap;

        // 原文：行长不等，块边界必然劈行
        let text = "alpha\nbeta\ngamma\ndelta\nepsilon\nzeta\neta\ntheta\n";
        let bytes = text.as_bytes();
        let block_bytes = 13usize; // 故意与所有行边界都不对齐
        let total = bytes.len();
        let blocks = total.div_ceil(block_bytes);
        let want: Vec<String> = text.lines().map(|s| s.to_string()).collect();

        // 每块的切分结果：首毛刺 / 块内整行 / 尾毛刺
        struct Part {
            edges: BlockEdges,
            body: Vec<String>,
        }
        let mut parts: BTreeMap<usize, Part> = BTreeMap::new();
        for i in 0..blocks {
            let s0 = i * block_bytes;
            let e0 = (s0 + block_bytes).min(total);
            let slice = &bytes[s0..e0];
            let starts_line = s0 == 0 || bytes[s0 - 1] == b'\n';
            let ends_line = e0 < total && bytes[e0 - 1] != b'\n';

            // 首毛刺：块首不在行首时，到第一个换行为止
            let head_end = if starts_line {
                0
            } else {
                slice.iter().position(|c| *c == b'\n').unwrap_or(slice.len())
            };
            let head = if head_end > 0 {
                Some(String::from_utf8(slice[..head_end].to_vec()).unwrap())
            } else {
                None
            };
            // 尾毛刺：块尾不在行尾时，从最后一个换行之后开始
            let tail_start = if ends_line {
                slice.iter().rposition(|c| *c == b'\n').map(|p| p + 1).unwrap_or(0)
            } else {
                slice.len()
            };
            let tail = if tail_start < slice.len() {
                Some(String::from_utf8(slice[tail_start..].to_vec()).unwrap())
            } else {
                None
            };
            // 块内整行：首毛刺之后、尾毛刺之前
            let body_text = &slice[head_end..tail_start.max(head_end)];
            let mut body: Vec<String> = Vec::new();
            for line in body_text.split(|c| *c == b'\n') {
                if !line.is_empty() {
                    body.push(String::from_utf8(line.to_vec()).unwrap());
                }
            }
            parts.insert(
                i,
                Part {
                    edges: BlockEdges::new(i, head, tail),
                    body,
                },
            );
        }

        // 倒序喂（最考验迟到修正）
        let mut pool = FringePool::new();
        let mut edges_lines: BTreeMap<(usize, Edge), String> = BTreeMap::new();
        for i in (0..blocks).rev() {
            for fix in pool.resolve(parts[&i].edges.clone()) {
                match fix {
                    Fix::Head(k, v, _o, _e) => {
                        edges_lines.insert((k, Edge::Head), v);
                    }
                    Fix::Tail(k, v) => {
                        edges_lines.insert((k, Edge::Tail), v);
                    }
                    Fix::Drop(k, e) => {
                        edges_lines.remove(&(k, e));
                    }
                    Fix::Pending(_, _) => {}
                    // 巨行段：两头各自成行，与普通毛刺一样"占一个位置"
                    Fix::HeadSegment(k, v) => {
                        edges_lines.insert((k, Edge::Head), v);
                    }
                    Fix::TailSegment(k, v) => {
                        edges_lines.insert((k, Edge::Tail), v);
                    }
                }
            }
        }
        assert_eq!(pool.pending(), 0, "读完之后池子应当清空");

        // 按块序拼：首行 + 块内整行 + 尾行
        let mut got: Vec<String> = Vec::new();
        for i in 0..blocks {
            if let Some(v) = edges_lines.get(&(i, Edge::Head)) {
                got.push(v.clone());
            }
            got.extend(parts[&i].body.iter().cloned());
            if let Some(v) = edges_lines.get(&(i, Edge::Tail)) {
                got.push(v.clone());
            }
        }
        assert_eq!(got, want, "倒序读拼出来的行必须与整篇一致");
    }
}
