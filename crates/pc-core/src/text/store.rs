//! `Lines`：**行数据的唯一入口**（`get` / `apply` / `dirty`）。
//!
//! ## 为什么要有这一层
//!
//! 行数据现在有两份形态：整篇在编辑器里（全量数组），超大文件在平台层（内存几块 +
//! 盘上其余）。上层（视图 / 比较 / 保存）不该知道是哪一种——它只问"第 a..b 行是
//! 什么"、"把这几处改掉"、"哪一段脏了"。
//!
//! 设计口径见 `A-文本比较-设计.md`「`Lines`：行数据是接口，不是类」。
//!
//! ## 范围（第一步）
//!
//! 这里先落**内核**：两种实现 + 用同一组操作用例对拍。
//! **接线还没做**（编辑器的行数组同时是它的渲染缓冲，换掉它牵动 20+ 用例，
//! 随阶段 5-2 拆页面时一起换）。所以：内核 [x]，接线 [ ]。

use crate::text::lines::Line;

/// 行下标区间（**半开** `[start, end)`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub start: usize,
    pub end: usize,
}

impl Default for Range {
    fn default() -> Self {
        Range::empty(0)
    }
}

impl Range {
    pub fn new(start: usize, end: usize) -> Self {
        Self {
            start,
            end: end.max(start),
        }
    }

    pub fn empty(at: usize) -> Self {
        Self { start: at, end: at }
    }

    pub fn len(&self) -> usize {
        self.end - self.start
    }

    pub fn is_empty(&self) -> bool {
        self.end == self.start
    }

    /// 并集（用于"脏区间"累积）。
    pub fn cover(self, other: Range) -> Range {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        Range::new(self.start.min(other.start), self.end.max(other.end))
    }
}

/// 一次修改。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// 把第 `at` 行换成 `line`（行数不变）。
    Replace { at: usize, line: Line },
    /// 在第 `at` 行**之前**插入若干行。
    Insert { at: usize, lines: Vec<Line> },
    /// 删掉 `[start, end)`。
    Remove { start: usize, end: usize },
}

/// 一次修改的结果：脏区间 + 行数增减。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Done {
    pub dirty: Range,
    pub inserted: usize,
    pub removed: usize,
}

impl Done {
    fn none() -> Self {
        Self {
            dirty: Range::empty(0),
            inserted: 0,
            removed: 0,
        }
    }
}

/// 行数据接口。**上层只认这三个方法**。
pub trait Lines {
    /// 取 `[start, end)` 的行（越界按实际长度截断，不 panic）。
    fn get(&self, range: Range) -> Vec<Line>;
    /// 应用一批修改，返回脏区间与行数增减。
    fn apply(&mut self, ops: Vec<Op>) -> Done;
    /// 自上次取走之后脏的区间（取走即清）。
    fn take_dirty(&mut self) -> Range;
    /// 行数。
    fn len(&self) -> usize;
}

/// 整篇：全量行数组。
#[derive(Debug, Default, Clone)]
pub struct MemLines {
    rows: Vec<Line>,
    dirty: Range,
}

impl MemLines {
    pub fn new(rows: Vec<Line>) -> Self {
        Self {
            rows,
            dirty: Range::empty(0),
        }
    }

    pub fn rows(&self) -> &[Line] {
        &self.rows
    }

    fn mark(&mut self, r: Range) {
        self.dirty = self.dirty.cover(r);
    }
}

impl Lines for MemLines {
    fn get(&self, range: Range) -> Vec<Line> {
        let end = range.end.min(self.rows.len());
        if range.start >= end {
            return Vec::new();
        }
        self.rows[range.start..end].to_vec()
    }

    fn apply(&mut self, ops: Vec<Op>) -> Done {
        let mut done = Done::none();
        let mut dirty = Range::empty(0);
        for op in ops {
            match op {
                Op::Replace { at, line } => {
                    if at < self.rows.len() {
                        self.rows[at] = line;
                        dirty = dirty.cover(Range::new(at, at + 1));
                    }
                }
                Op::Insert { at, lines } => {
                    let at = at.min(self.rows.len());
                    let n = lines.len();
                    self.rows.splice(at..at, lines);
                    dirty = dirty.cover(Range::new(at, at + n));
                    done.inserted += n;
                }
                Op::Remove { start, end } => {
                    let start = start.min(self.rows.len());
                    let end = end.min(self.rows.len()).max(start);
                    let n = end - start;
                    self.rows.drain(start..end);
                    dirty = dirty.cover(Range::new(start, start + 1));
                    done.removed += n;
                }
            }
        }
        self.mark(dirty);
        done.dirty = dirty;
        done
    }

    fn take_dirty(&mut self) -> Range {
        let d = self.dirty;
        self.dirty = Range::empty(0);
        d
    }

    fn len(&self) -> usize {
        self.rows.len()
    }
}

/// 超大文件：**内存里的行块**（每块 `per` 行）。
///
/// 第一步只做"行块"（不接盘）；盘上块由平台层用同一个 trait 接进来，
/// 上层代码一行不改——这正是这条接口存在的理由。
#[derive(Debug, Clone)]
pub struct BlockLines {
    blocks: Vec<Vec<Line>>,
    per: usize,
    dirty: Range,
}

impl BlockLines {
    pub fn new(rows: Vec<Line>, per: usize) -> Self {
        let per = per.max(1);
        let mut blocks = Vec::new();
        let mut it = rows.into_iter().peekable();
        while it.peek().is_some() {
            blocks.push(it.by_ref().take(per).collect());
        }
        Self {
            blocks,
            per,
            dirty: Range::empty(0),
        }
    }

    fn flat_len(&self) -> usize {
        self.blocks.iter().map(|b| b.len()).sum()
    }

    /// 行下标 → (块, 块内行)。行块定长，所以直接算。
    fn locate(&self, idx: usize) -> (usize, usize) {
        (idx / self.per, idx % self.per)
    }

    fn rebuild(&mut self, rows: Vec<Line>) {
        let per = self.per;
        let mut blocks = Vec::new();
        let mut it = rows.into_iter().peekable();
        while it.peek().is_some() {
            blocks.push(it.by_ref().take(per).collect());
        }
        self.blocks = blocks;
    }

    fn flatten(&self) -> Vec<Line> {
        let mut out = Vec::with_capacity(self.flat_len());
        for b in &self.blocks {
            out.extend(b.iter().cloned());
        }
        out
    }
}

impl Lines for BlockLines {
    fn get(&self, range: Range) -> Vec<Line> {
        let total = self.flat_len();
        let end = range.end.min(total);
        if range.start >= end {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(end - range.start);
        for idx in range.start..end {
            let (b, z) = self.locate(idx);
            out.push(self.blocks[b][z].clone());
        }
        out
    }

    fn apply(&mut self, ops: Vec<Op>) -> Done {
        // 第一步：改完重铺行块（块大小不变）。**语义与 MemLines 逐字一致**，
        // 这是"两种实现上层一行不改"的前提，用单测对拍。
        let mut rows = self.flatten();
        let mut done = MemLines::new(std::mem::take(&mut rows));
        let d = done.apply(ops);
        self.rebuild(done.rows().to_vec());
        self.dirty = self.dirty.cover(d.dirty);
        d
    }

    fn take_dirty(&mut self) -> Range {
        let d = self.dirty;
        self.dirty = Range::empty(0);
        d
    }

    fn len(&self) -> usize {
        self.flat_len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eol::Eol;

    fn line(t: &str) -> Line {
        Line::new(t, Eol::Lf)
    }

    fn sample(n: usize) -> Vec<Line> {
        (0..n).map(|i| line(&format!("L{i}"))).collect()
    }

    fn ops() -> Vec<Op> {
        vec![
            Op::Replace { at: 2, line: line("R2") },
            Op::Insert { at: 5, lines: vec![line("I5a"), line("I5b")] },
            Op::Remove { start: 8, end: 10 },
        ]
    }

    /// **两种实现必须逐行一致**——这是"上层一行不改"的前提。
    #[test]
    fn mem_and_block_agree_on_the_same_ops() {
        let mut mem = MemLines::new(sample(12));
        let mut blk = BlockLines::new(sample(12), 4); // 故意让改点跨块（4 行一块）
        let a = mem.apply(ops());
        let b = blk.apply(ops());
        assert_eq!(a, b, "脏区间与增删数要一致");
        assert_eq!(mem.len(), blk.len(), "行数要一致");
        assert_eq!(
            mem.get(Range::new(0, mem.len())),
            blk.get(Range::new(0, blk.len())),
            "逐行文本要一致"
        );
    }

    /// 跨块的 `get` 要拼得对（块边界是行下标 4/8/12）。
    #[test]
    fn block_get_crosses_boundaries() {
        let blk = BlockLines::new(sample(10), 4);
        let r = blk.get(Range::new(3, 6));
        assert_eq!(r.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["L3", "L4", "L5"]);
    }

    /// `get` 越界按实际长度截断，不 panic。
    #[test]
    fn get_clamps_instead_of_panicking() {
        let mem = MemLines::new(sample(3));
        assert_eq!(mem.get(Range::new(2, 99)).len(), 1);
        assert!(mem.get(Range::new(9, 99)).is_empty());
    }

    /// `dirty` 覆盖改过的行；取走即清。
    #[test]
    fn dirty_covers_edits_and_resets() {
        let mut mem = MemLines::new(sample(10));
        mem.apply(vec![Op::Replace { at: 3, line: line("X") }]);
        assert_eq!(mem.take_dirty(), Range::new(3, 4));
        assert!(mem.take_dirty().is_empty(), "取走之后要清");
    }

    /// 插入/删除之后，`dirty` 要指向**新坐标**（不是旧坐标）。
    #[test]
    fn dirty_points_at_new_coordinates() {
        let mut mem = MemLines::new(sample(10));
        mem.apply(vec![Op::Insert { at: 9, lines: vec![line("A"), line("B")] }]);
        assert_eq!(mem.take_dirty(), Range::new(9, 11));
        assert_eq!(mem.len(), 12);
    }
}
