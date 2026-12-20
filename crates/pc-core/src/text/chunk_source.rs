//! **块行取数口**：对齐模块要"第 y 块（1 起）的行"时，只找这里。
//!
//! 2026-12-01 定：**文本行表归文件载入模块管**，它不是孤立实体。对齐模块不再直接摸行表，
//! 而是调这个口；口后面是"驻留行表"——有就返回，没有就读那一块、分行、去毛刺、**替换**驻留表。
//!
//! ## 为什么是 trait 而不是具体类型
//!
//! 真实现要拿 `std::fs`（在 `pc-platform`），而这一层要能单测。trait 让单测给
//! [`MemChunks`]（内存假块），界面给真读者。
//!
//! ## 毛刺
//!
//! 块边界会劈开一行（`head` = 上一块的尾半句，`tail` = 本块的尾半句）。
//! **拼好的行才交出去**；没拼完的尾巴留在实现里，等下一块。

use crate::eol::Eol;
use crate::gap::Side;
use crate::window::Overlap;

/// 一块的行。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChunkRows {
    /// 块号，**1 起**。
    pub block: u32,
    /// 这一块的**行（共享持有）**：`Rc` 指向窗口里那一条，**文本不复制**。
    ///
    /// 2026-12-08（阶段 3-A）：原来是 `Vec<String>`，每次 `block_rows()` 都把整块
    /// 26 万行的文本 clone 一遍（81 MB/侧/次）——对齐一次就多一份，峰值全靠它。
    /// 改成共享所有权之后，`ChunkRows` 的 clone 只是 `Rc` 加一，块被窗口驱逐也不会
    /// 悬垂（引用计数顶着）。
    pub rows: std::rc::Rc<Vec<crate::window::Row>>,
    /// 每行**行首在文件里的字节偏移**（与 `lines` 等长，升序）。
    ///
    /// `addr::row_at` / `addr::to_percent` 直接用这个坐标系。
    pub starts: Vec<u64>,
    /// 这一块是不是文件的最后一块。
    pub last: bool,
    /// 这一块是**巨行的一段**（一行比块还大，被切成多段）。
    ///
    /// 段不是完整行：对齐时**别把它当行去配**，否则会把一段当一整行。
    pub is_segment: bool,
    /// 块前那 512 行（**只给对齐用**，不进正文、不算行数）。
    ///
    /// 块边界处两侧的"上下文"不同，对齐靠它把边界附近的配对拉回来。
    pub overlap: Overlap,
    /// 每行的行尾（与 `lines` 等长）。保存要按它原样还原。
    pub eols: Vec<Eol>,
    /// 每行的巨行段标记 `(head_cut, tail_cut)`（与 `lines` 等长）。
    ///
    /// **编辑要用它**：段的信息丢了，在段中间按回车就不知道"这一行是不是从
    /// 半句截出来的"，保存时会把半句当整行写回文件。
    pub segs: Vec<(bool, bool)>,
    /// 这个文件带 BOM 吗（保存要按原样写回去）。
    pub had_bom: bool,
}

impl ChunkRows {
    /// 行数。
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// 第 `i` 行的文本（借，不复制）。
    pub fn text(&self, i: usize) -> &str {
        match self.rows.get(i) {
            Some(r) => &r.text,
            None => "",
        }
    }

    /// 第 `i` 行的完整行（要 `origin` / 段标记时用）。
    pub fn row(&self, i: usize) -> Option<&crate::window::Row> {
        self.rows.get(i)
    }

    /// 从纯文本造一块（单测/诊断用：没有 `origin`、行尾一律 LF）。
    pub fn from_texts(block: u32, texts: Vec<String>, last: bool) -> Self {
        let n = texts.len();
        let rows: Vec<crate::window::Row> = texts
            .into_iter()
            .map(crate::window::Row::normal)
            .collect();
        let mut at = 0u64;
        let mut starts = Vec::with_capacity(n);
        for r in &rows {
            starts.push(at);
            at += r.text.len() as u64 + 1;
        }
        Self {
            block,
            rows: std::rc::Rc::new(rows),
            starts,
            last,
            is_segment: false,
            overlap: Overlap::default(),
            eols: vec![Eol::Lf; n],
            segs: vec![(false, false); n],
            had_bom: false,
        }
    }
}

/// 块行取数口。
pub trait ChunkSource {
    fn total_bytes(&self, side: Side) -> u64;

    /// 一共有几块（`chunk` 是块大小；`ceil(total / chunk)`）。
    fn total_blocks(&self, side: Side, chunk: u64) -> u32;

    /// 最后一块的块号（1 起）。**内部用自己的块大小算**，调用方不用传——
    /// 传错一次就是"按字节数当块数"（几百万块）。
    fn last_block(&self, side: Side) -> u32;

    /// 取第 `y` 块（1 起）的行。
    ///
    /// 已驻留 → 直接给；否则读那一块 → 分行 → 拼毛刺 → **替换**驻留表 → 给。
    fn block_rows(&mut self, side: Side, y: u32) -> Result<ChunkRows, String>;

    /// 这一侧**最近一次给出去的块号**（不是"驻留在内存里"——驻留由窗口管）。
    fn last_served(&self, side: Side) -> Option<u32>;

    /// 第 y 块**加载过没有**（在内存里，不必读盘就能给）。
    ///
    /// 用途：判断"对齐表还差哪一块"时只看这个，**不要为了问一句去读一块**。
    /// 驻留状态只有一份（窗口），这里只是把那个问题转过去。
    fn has_block(&self, side: Side, y: u32) -> bool;

    /// 第 y 块的**原始字节**（不解码、不切行）——保存按块原样搬字节用。
    ///
    /// 与 `block_rows` 分开：那条要"行"，这条要"字节"，混在一起迟早
    /// 有人拿解码后的文本去写盘（UTF-16 文件会写坏）。
    fn raw_bytes(&mut self, side: Side, y: u32) -> Result<Vec<u8>, String>;

    /// 编码的稳定键名（`"utf-8"` / `"utf-16le"` / `"gbk"` ...）。
    ///
    /// 返回字符串而不是类型：`Detected` 在 `pc-platform`，往 core 引会成环。
    fn encoding_key(&self, side: Side) -> &'static str;

    /// 这一侧**累计读进内存多少行**（判据 `s90`/`s157` 验"累计 ≫ 驻留"）。
    fn read_rows(&self, side: Side) -> usize;
}

/// 内存假块：把两侧的行按"每块 N 行"切开，模拟单块替换。
///
/// 只给单测用——真实现是 `pc-platform` 的 `BlockReader`。
#[derive(Debug, Clone, Default)]
pub struct MemChunks {

    /// 两侧的行文本（不含行尾）。
    left: Vec<String>,
    right: Vec<String>,
    /// 每块多少行（模拟"块大小"，与真实现的字节切法不同，但对接口足够）。
    per_block: usize,
    /// 两侧各自最近给出的块号。
    last_served: (Option<u32>, Option<u32>),
}

impl MemChunks {
    pub fn new(left: Vec<String>, right: Vec<String>, per_block: usize) -> Self {
        Self {
            left,
            right,
            per_block: per_block.max(1),
            last_served: (None, None),
        }
    }

    fn rows_of(&self, side: Side) -> &[String] {
        match side {
            Side::Left => &self.left,
            Side::Right => &self.right,
        }
    }

    fn build(&self, side: Side, y: u32) -> ChunkRows {
        let rows = self.rows_of(side);
        let per = self.per_block;
        let start_i = (y.max(1) as usize - 1) * per;
        let end_i = (start_i + per).min(rows.len());
        let lines: Vec<String> = if start_i < rows.len() {
            rows[start_i..end_i].to_vec()
        } else {
            Vec::new()
        };
        // 行首字节 = 之前所有行（含换行）的长度累加——**文件偏移**，不是块内偏移。
        let mut at: u64 = rows
            .iter()
            .take(start_i)
            .map(|l| l.len() as u64 + 1)
            .sum();
        let mut starts = Vec::with_capacity(lines.len());
        for l in &lines {
            starts.push(at);
            at += l.len() as u64 + 1;
        }
        // 与 `rows` **等长**（调用方按同一套下标取）：
        let n = lines.len();
        ChunkRows {
            block: y.max(1),
            last: end_i >= rows.len(),
            rows: std::rc::Rc::new(
                lines
                    .into_iter()
                    .map(crate::window::Row::normal)
                    .collect::<Vec<_>>(),
            ),
            starts,
            is_segment: false,
            overlap: Overlap::default(),
            eols: vec![Eol::Lf; n],
            segs: vec![(false, false); n],
            had_bom: false,
        }
    }
}

/// 判据/单测用的**脏行表**（模拟视图层那一份）。
///
/// 与 `MemChunks` 分开：文件层给原文，视图层给编辑——两者在真实系统里是两处，
/// 这里也分成两个对象，免得判据"顺手"拿到错的那个。
pub struct MemDirty {
    /// 这一份**是哪一栏**的脏行表（真实系统里一栏一份；两份各问各的）。
    side: Side,
    edited: std::collections::HashMap<crate::text::align::RowAddr, String>,
    inserts: Vec<(Side, u32, u32, Vec<String>)>,
}

impl MemDirty {
    pub fn new(side: Side) -> Self {
        Self { side, edited: Default::default(), inserts: Vec::new() }
    }

    /// 这一行**改成了** `text`。
    pub fn set_dirty(&mut self, addr: crate::text::align::RowAddr, text: &str) {
        self.edited.insert(addr, text.to_string());
    }

    /// 在某行之后**插入**若干行。
    pub fn set_inserts(&mut self, side: Side, block: u32, anchor_row: u32, texts: &[&str]) {
        let texts: Vec<String> = texts.iter().map(|s| s.to_string()).collect();
        for (i, t) in texts.iter().enumerate() {
            self.edited.insert(
                crate::text::align::RowAddr::Insert {
                    anchor: crate::text::align::Anchor::Blocked {
                        block,
                        row: anchor_row,
                    },
                    k: i as u32 + 1,
                },
                t.clone(),
            );
        }
        self.inserts.push((side, block, anchor_row, texts));
    }
}

impl crate::text::align::DirtySource for MemDirty {
    fn text_at(
        &self,
        addr: crate::text::align::RowAddr,
    ) -> Option<Option<String>> {
        self.edited.get(&addr).cloned().map(Some)
    }

    fn inserts_of(&self, block: u32) -> Vec<(u32, Vec<String>)> {
        self.inserts
            .iter()
            .filter(|(s, b, _, _)| *s == self.side && *b == block)
            .map(|(_, _, a, t)| (*a, t.clone()))
            .collect()
    }

    fn insert_at(&self, anchor: (u32, u32), idx: usize) -> Option<String> {
        self.inserts
            .iter()
            .find(|(s, b, a, _)| *s == self.side && *b == anchor.0 && *a == anchor.1)
            .and_then(|(_, _, _, texts)| texts.get(idx).cloned())
    }
}

impl ChunkSource for MemChunks {
    fn total_bytes(&self, side: Side) -> u64 {
        self.rows_of(side)
            .iter()
            .map(|l| l.len() as u64 + 1)
            .sum()
    }

    fn total_blocks(&self, side: Side, _chunk: u64) -> u32 {
        let n = self.rows_of(side).len();
        (n.div_ceil(self.per_block)) as u32
    }

    fn last_block(&self, side: Side) -> u32 {
        let n = self.rows_of(side).len();
        (n.div_ceil(self.per_block)) as u32
    }

    fn block_rows(&mut self, side: Side, y: u32) -> Result<ChunkRows, String> {
        let y = y.max(1);
        match side {
            Side::Left => self.last_served.0 = Some(y),
            Side::Right => self.last_served.1 = Some(y),
        }
        Ok(self.build(side, y))
    }

    fn last_served(&self, side: Side) -> Option<u32> {
        match side {
            Side::Left => self.last_served.0,
            Side::Right => self.last_served.1,
        }
    }

    fn has_block(&self, side: Side, y: u32) -> bool {
        // 假块没有缓存：只认"最近给出的那一块"。
        self.last_served(side) == Some(y)
    }

    fn raw_bytes(&mut self, side: Side, y: u32) -> Result<Vec<u8>, String> {
        let c = self.block_rows(side, y)?;
        Ok(c.rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>().join("\n").into_bytes())
    }

    fn encoding_key(&self, _side: Side) -> &'static str {
        "utf-8"
    }

    fn read_rows(&self, side: Side) -> usize {
        self.rows_of(side).len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem(n: usize, per: usize) -> MemChunks {
        let left: Vec<String> = (0..n).map(|i| format!("L{i}")).collect();
        let right: Vec<String> = (0..n).map(|i| format!("R{i}")).collect();
        MemChunks::new(left, right, per)
    }

    #[test]
    fn blocks_are_cut_every_n_rows() {
        let mut m = mem(10, 4);
        assert_eq!(m.total_blocks(Side::Left, 0), 3, "10 行 / 每块 4 = 3 块");
        let b1 = m.block_rows(Side::Left, 1).unwrap();
        assert_eq!(b1.rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), vec!["L0", "L1", "L2", "L3"]);
        let b3 = m.block_rows(Side::Left, 3).unwrap();
        assert_eq!(b3.rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), vec!["L8", "L9"]);
        assert!(b3.last);
    }

    /// 单块替换：取第二块之后，驻留只剩第二块。
    #[test]
    fn only_one_block_stays_resident() {
        let mut m = mem(10, 4);
        let _ = m.block_rows(Side::Left, 1);
        assert_eq!(m.last_served(Side::Left), Some(1));
        let _ = m.block_rows(Side::Left, 2);
        assert_eq!(m.last_served(Side::Left), Some(2), "单块替换，不是多块驻留");
    }

    /// 两侧各自驻留，互不覆盖。
    #[test]
    fn two_sides_have_separate_residency() {
        let mut m = mem(10, 4);
        let _ = m.block_rows(Side::Left, 1);
        let _ = m.block_rows(Side::Right, 3);
        assert_eq!(m.last_served(Side::Left), Some(1));
        assert_eq!(m.last_served(Side::Right), Some(3));
    }

    /// 越界的块给空行、标最后一块，不 panic。
    #[test]
    fn beyond_the_end_is_empty_and_last() {
        let mut m = mem(3, 4);
        let b = m.block_rows(Side::Left, 9).unwrap();
        assert!(b.is_empty());
        assert!(b.last);
    }

    /// 行首字节升序，且与行文本对应（`row_at` 要用）。
    #[test]
    fn line_starts_ascend_and_match_rows() {
        let mut m = mem(6, 3);
        let b = m.block_rows(Side::Left, 1).unwrap();
        assert_eq!(b.starts.len(), b.len());
        for w in b.starts.windows(2) {
            assert!(w[0] < w[1], "行首必须严格升序：{:?}", b.starts);
        }
    }
}
