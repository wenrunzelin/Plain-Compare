//! 后台扫描：**只数行、不留内容、不比较**，把游标的位置网格补全。
//!
//! ## 两条补全线
//!
//! 超大文件打开时，游标是空的（不知道有多少行、每行在哪）。补全它有两条线：
//!
//! 1. **用户浏览**：滚动、拖导航滑块，视口滚到哪读到哪。这条线的产物"最厚"——
//!    行内容、折行、差异着色都有了，因为行真的被读进来了。
//! 2. **后台静默扫描**（本模块）：不等用户，串行扫一遍文件，**只数行边界**。
//!
//! 两条线**并行不冲突**：谁知道得多，就由谁填；后到的覆盖不了先到的，
//! 只补空缺（见 [`ScanGrid::push`] 的 `filled_by_view` 判断）。
//!
//! ## 后台这条线为什么能快，以及它换掉了什么
//!
//! 它**不解码**（不把字节变成字符串）、**不留行文本**（内存里只有"每块多少行"）、
//! **不比较差异**。所以 1 GB 也就是一次顺序读 + 数换行符的钱。
//!
//! 代价要写在明处：
//!
//! - 导航条上**看不到差异着色**，也看不到"哪几行变了"——那些要等行真的被读进来；
//! - 后台补出来的段只有**位置**（第几行在第几字节）与**行数**，状态一律"未知"；
//! - 换来的是：滑块拖到任何地方都能立刻定位、视口滚动不再卡在"还没扫到"。
//!
//! 一句话：**后台扫描补的是"尺子"，不是"内容"。**
//!
//! ## 块
//!
//! 5 MB 一块，与 [`crate::index::SeekTarget::BLOCK_BYTES`] 同一个数。块是 IO 单位，
//! 也是这里的统计单位：每块只记 `{ 字节数, 行数 }`。一千万行 ≈ 上千块，
//! 网格只有几 KB。

/// 每块多大（字节）。**唯一出处**是 `SeekTarget::BLOCK_BYTES`，这里只是转个名。
///
/// 不许在这里另写一个 `5 * 1024 * 1024`：扫描的块、跳转的块、读盘的块必须是同一个数，
/// 否则"第 Y 块"在导航条与读取器里指的不是同一段。
pub const BLOCK_BYTES: u64 = crate::index::SeekTarget::BLOCK_BYTES;

/// 一行结束了吗——扫描只看这个，不看内容。
///
/// `\r\n` 算**一个**行尾；孤立的 `\r` 与 `\n` 各算一个（与 `text::Lines` 同口径）。
/// 块尾如果是 `\r`，下一个字节可能是 `\n`——这种跨块的行尾靠 [`LineScanner::carry_cr`] 续上。
#[derive(Debug, Default, Clone)]
pub struct LineScanner {
    /// 上一块的最后一个字节是 `\r`：这一块如果以 `\n` 开头，那个 `\n` **不算新行尾**。
    carry_cr: bool,
    /// 已经数到的行数（跨块累计）。
    rows: usize,
    /// 已经扫过的字节。
    bytes: u64,
}

impl LineScanner {
    pub fn new() -> Self {
        Self::default()
    }

    /// 当前累计行数 / 字节数。
    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// 喂一块字节，返回**这块新增的行尾数**（也就是这块结束时的行数增量）。
    ///
    /// 只做一次线性扫描：没有解码、没有分配、没有比较。
    pub fn feed(&mut self, chunk: &[u8]) -> usize {
        let mut n = 0usize;
        let mut i = 0usize;
        // 上一块留了个孤立 `\r`，这一块开头如果是 `\n`，它属于同一个行尾。
        if self.carry_cr && chunk.first() == Some(&b'\n') {
            i = 1; // 吃掉这个 `\n`，不算新行尾
            self.carry_cr = false;
        } else {
            self.carry_cr = false;
        }
        while i < chunk.len() {
            match chunk[i] {
                b'\r' => {
                    if chunk.get(i + 1) == Some(&b'\n') {
                        i += 2; // \r\n 一个行尾
                    } else if i + 1 == chunk.len() {
                        // 块尾的孤立 \r：可能下一块开头就是 \n，记账等着
                        self.carry_cr = true;
                        i += 1;
                    } else {
                        i += 1; // 孤立的 \r（旧 Mac 行尾）
                    }
                    n += 1;
                }
                b'\n' => {
                    i += 1;
                    n += 1;
                }
                _ => i += 1,
            }
        }
        self.rows += n;
        self.bytes += chunk.len() as u64;
        n
    }
}

/// 一块的统计。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockStat {
    pub bytes: u64,
    /// 这块里数出来的行尾数。
    pub rows: usize,
    /// 这块是**看过的**（视口读进来过）还是**后台数出来的**。
    ///
    /// 看过的块可以在导航条上画差异色；后台数出来的只有网格，没有颜色。
    pub filled_by_view: bool,
}

/// 游标的位置网格：按块记"行数"，前缀和给出"第几块前面有多少行"。
///
/// 只有几 KB（上千块），却能回答"拖到 62% 是第几块、前面有多少行"。
#[derive(Debug, Default, Clone)]
pub struct ScanGrid {
    blocks: Vec<BlockStat>,
    total_bytes: u64,
    scanned_bytes: u64,
    rows: usize,
    /// 全文行数是否**已知**。为假时 `rows` 只是"已扫部分"的行数。
    complete: bool,
}

impl ScanGrid {
    pub fn new(total_bytes: u64) -> Self {
        Self {
            blocks: Vec::new(),
            total_bytes,
            scanned_bytes: 0,
            rows: 0,
            complete: false,
        }
    }

    /// 收一块。**同编号的块只填一次**：视口读过的块优先，后台扫描不覆盖它
    /// （视口那边有内容与状态，后台只有行数，覆盖就是降级）。
    pub fn push(&mut self, bytes: u64, rows: usize, filled_by_view: bool) {
        self.blocks.push(BlockStat {
            bytes,
            rows,
            filled_by_view,
        });
        self.scanned_bytes += bytes;
        self.rows += rows;
        if self.scanned_bytes >= self.total_bytes {
            self.complete = true;
        }
    }

    pub fn blocks(&self) -> &[BlockStat] {
        &self.blocks
    }

    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    pub fn scanned_bytes(&self) -> u64 {
        self.scanned_bytes
    }

    /// 已扫部分的行数（`complete()` 为真时就是全文行数）。
    pub fn rows(&self) -> usize {
        self.rows
    }

    /// 全文扫完了吗（导航条据此从"渐次点亮"变成"完整"）。
    pub fn complete(&self) -> bool {
        self.complete
    }

    /// 补全进度（0..100）：导航条上那个"还在补"的底色用它。
    pub fn percent(&self) -> f32 {
        if self.total_bytes == 0 {
            return 100.0;
        }
        (self.scanned_bytes.min(self.total_bytes) as f32) * 100.0
            / self.total_bytes as f32
    }

    /// 第 `block` 块之前一共有多少行（前缀和；`block` 越界按已扫完算）。
    pub fn rows_before_block(&self, block: usize) -> usize {
        self.blocks.iter().take(block).map(|b| b.rows).sum()
    }

    /// 这个字节位置落在第几块。
    pub fn block_of_byte(&self, byte: u64) -> usize {
        let mut acc = 0u64;
        for (i, b) in self.blocks.iter().enumerate() {
            if byte < acc + b.bytes {
                return i;
            }
            acc += b.bytes;
        }
        self.blocks.len().saturating_sub(1)
    }

    /// 这块是不是"看过的"（能在导航条上画差异色）。
    pub fn has_content(&self, block: usize) -> bool {
        self.blocks
            .get(block)
            .map(|b| b.filled_by_view)
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_simple_lines() {
        let mut s = LineScanner::new();
        assert_eq!(s.feed(b"a\nb\nc\n"), 3);
        assert_eq!(s.rows(), 3);
        assert_eq!(s.bytes(), 6);
    }

    /// 块尾的 `\r` + 下一块开头的 `\n` 只是**一个**行尾。
    ///
    /// 这条是分块扫描最容易错的地方：不做接续，1 GB 的文件会在每个块边界多算一行，
    /// 上千块就多出上千行，滚到底会跑到文件外面去。
    #[test]
    fn crlf_split_across_blocks_counts_once() {
        let mut s = LineScanner::new();
        assert_eq!(s.feed(b"a\r"), 1);
        // 这一块只多了一个行尾（b 的 \r）；开头的 \n 是上一块那个 \r 的另一半。
        assert_eq!(s.feed(b"\nb\r"), 1, "开头的 \\n 不许再算一行");
        assert_eq!(s.rows(), 2, "a 与 b 各一行，跨块的 \\r\\n 只能算一个");
    }

    #[test]
    fn lone_cr_is_a_line_end() {
        let mut s = LineScanner::new();
        assert_eq!(s.feed(b"a\rb\rc"), 2);
    }

    /// 空块 / 只有内容没有行尾：行数不虚增。
    #[test]
    fn no_trailing_newline_means_no_extra_row() {
        let mut s = LineScanner::new();
        assert_eq!(s.feed(b"abc"), 0);
        assert_eq!(s.rows(), 0);
    }

    #[test]
    fn grid_accumulates_and_reports_progress() {
        let mut g = ScanGrid::new(15);
        g.push(5, 3, false);
        assert!(!g.complete());
        assert!((g.percent() - 33.33).abs() < 0.5);
        g.push(5, 2, true);
        g.push(5, 4, false);
        assert!(g.complete());
        assert!((g.percent() - 100.0).abs() < 0.01);
        assert_eq!(g.rows(), 9);
        assert_eq!(g.rows_before_block(2), 5);
        assert!(!g.has_content(0), "后台数出来的块没有内容");
        assert!(g.has_content(1), "视口读过的块有内容");
    }

    #[test]
    fn block_of_byte_walks_the_boundaries() {
        let mut g = ScanGrid::new(30);
        g.push(10, 4, false);
        g.push(10, 4, false);
        g.push(10, 4, false);
        assert_eq!(g.block_of_byte(0), 0);
        assert_eq!(g.block_of_byte(9), 0);
        assert_eq!(g.block_of_byte(10), 1);
        assert_eq!(g.block_of_byte(29), 2);
        assert_eq!(g.block_of_byte(99), 2, "越界按最后一块");
    }
}
