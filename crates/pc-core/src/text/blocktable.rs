//! 块表：**第 N 行在哪一块**。游标的骨架。
//!
//! ## 它解决什么
//!
//! 分块读之后，"第 3000 行"不能靠顺序数——那等于把前面的块全读一遍。块表记
//! "每块有几行"，于是：
//!
//! ```text
//! 行号 → (块号, 块内序号)      // locate
//! 块号 → 首行的全局行号        // first_row_of
//! 全部已知 → 文件总行数        // total_rows（滚动条长度）
//! ```
//!
//! ## 为什么"未知"要显式表示
//!
//! 后台扫描是渐进的。没扫到的块就是**不知道**几行，`None` 必须能表达出来：
//! 若写成 0 或"猜一个平均值"，滚动条会撒谎（长度随扫描跳动，用户以为文件在变）。
//! `locate` 在未知区间返回 `None` —— 调用方据此把"跳转"降级为"顺序推进"。
//!
//! ## 与 `RowWindow` 的账必须同一套
//!
//! 一块贡献的行数 = **块内完整行数 + （有首毛刺 ? 1 : 0）**。
//! 这条公式在 [`crate::window::RowWindow::accept`] 里也写了一遍——两处必须一致。
//! 一旦不一致，症状是"滚动条长度 ≠ 最后一行编号"，而且两边各自都自洽，极难查
//! （2026-11-19 就因为两处各信一套多裁了一行，少算 112 行）。

use std::collections::BTreeMap;

/// 每块几行。`None` = 还没扫到。
#[derive(Debug, Clone, Default)]
pub struct BlockTable {
    rows: BTreeMap<usize, usize>,
    /// 一共多少块（由文件大小与块大小算出来，扫描前就知道）。
    blocks: usize,
}

impl BlockTable {
    pub fn new(blocks: usize) -> Self {
        Self {
            rows: BTreeMap::new(),
            blocks,
        }
    }

    pub fn blocks(&self) -> usize {
        self.blocks
    }

    /// 记下某块的行数（扫描或读块时都可以记）。
    pub fn set(&mut self, block: usize, rows: usize) {
        if block < self.blocks {
            self.rows.insert(block, rows);
        }
    }

    pub fn rows_of(&self, block: usize) -> Option<usize> {
        self.rows.get(&block).copied()
    }

    /// **连续**已知到第几块（0 表示第 0 块都还不知道）。
    ///
    /// 只有连续已知的前缀才能用来 `locate`：中间缺一块，后面的行号就全错。
    pub fn known_prefix(&self) -> usize {
        let mut n = 0;
        while self.rows.contains_key(&n) {
            n += 1;
        }
        n
    }

    /// 全部块都已知时的总行数；还有未知块就是 `None`（**不估算**）。
    pub fn total_rows(&self) -> Option<usize> {
        if self.rows.len() == self.blocks && self.blocks > 0 {
            Some(self.rows.values().sum())
        } else {
            None
        }
    }

    /// 已知部分的行数合计（滚动条"已确定多长"那一段）。
    pub fn known_rows(&self) -> usize {
        self.rows.values().sum()
    }

    /// 第 `block` 块的首行是全局第几行（该块之前全部已知才有答案）。
    pub fn first_row_of(&self, block: usize) -> Option<usize> {
        if block == 0 {
            return Some(0);
        }
        let mut sum = 0usize;
        for b in 0..block {
            sum += self.rows.get(&b)?;
        }
        Some(sum)
    }

    /// 第 `row` 行在哪一块、块内第几行。
    ///
    /// 只在"该行之前的块全部已知"时给答案；否则 `None`（调用方降级为顺序推进）。
    pub fn locate(&self, row: usize) -> Option<(usize, usize)> {
        let mut sum = 0usize;
        for b in 0..self.blocks {
            let n = self.rows.get(&b)?;
            if row < sum + n {
                return Some((b, row - sum));
            }
            sum += n;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(sizes: &[usize]) -> BlockTable {
        let mut t = BlockTable::new(sizes.len());
        for (i, n) in sizes.iter().enumerate() {
            t.set(i, *n);
        }
        t
    }

    /// 行号 → 块号 + 块内序号。
    #[test]
    fn locates_rows_across_blocks() {
        let t = table(&[3, 4, 2]);
        assert_eq!(t.locate(0), Some((0, 0)));
        assert_eq!(t.locate(2), Some((0, 2)));
        assert_eq!(t.locate(3), Some((1, 0)));
        assert_eq!(t.locate(6), Some((1, 3)));
        assert_eq!(t.locate(7), Some((2, 0)));
        assert_eq!(t.locate(9), None, "越界");
        assert_eq!(t.total_rows(), Some(9));
    }

    /// 块首行的全局行号。
    #[test]
    fn first_row_of_each_block() {
        let t = table(&[3, 4, 2]);
        assert_eq!(t.first_row_of(0), Some(0));
        assert_eq!(t.first_row_of(1), Some(3));
        assert_eq!(t.first_row_of(2), Some(7));
    }

    /// **未知要显式**：中间缺一块，后面的行号就全不可信 → `None`，不再猜。
    #[test]
    fn unknown_blocks_make_later_rows_unknown() {
        let mut t = BlockTable::new(3);
        t.set(0, 3);
        t.set(2, 2); // 块 1 还没扫到
        assert_eq!(t.locate(0), Some((0, 0)));
        assert_eq!(t.locate(3), None, "块 1 未知，第 3 行在哪块没人知道");
        assert_eq!(t.first_row_of(2), None);
        assert_eq!(t.total_rows(), None, "不全就不报总数，不估算");
        assert_eq!(t.known_rows(), 5);
        assert_eq!(t.known_prefix(), 1, "连续已知只到块 0");
    }

    /// 扫描是渐进的：补上缺的那块，前面的未知就变成已知。
    #[test]
    fn filling_the_gap_unlocks_the_rest() {
        let mut t = BlockTable::new(3);
        t.set(0, 3);
        t.set(2, 2);
        t.set(1, 4);
        assert_eq!(t.known_prefix(), 3);
        assert_eq!(t.locate(3), Some((1, 0)));
        assert_eq!(t.total_rows(), Some(9));
    }

    /// 空表：一块都没有时不给答案（除第一块首行恒 0）。
    #[test]
    fn empty_table_is_not_zero_rows() {
        let t = BlockTable::new(0);
        assert_eq!(t.total_rows(), None);
        assert_eq!(t.locate(0), None);
        assert_eq!(t.known_rows(), 0);
    }
}
