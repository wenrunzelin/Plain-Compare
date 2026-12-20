//! 行数账：**显示行 / 原始行** 两本。
//!
//! ## 为什么必须两本
//!
//! 巨行（一条比一块长的行）按"每块一段"存（见 `pc_platform::text_read`），所以
//! **一个文件行可能对应好几个显示行**。只留一本账的话：
//!
//! - 统计会说错："改了这一行"被数成"改了 4 行"；
//! - "已比较 N 行"的分母会偏——一条 20 MB 的单行文件，分母成了 4 而不是 1；
//! - 反过来，滚动条与视口要的恰恰是**显示行**（一屏能画几行），拿文件行当分母会
//!   让滑块在小半屏处就到底。
//!
//! 所以：`display` 数"编辑器里铺出来的行"，`origin` 数"文件里真实的行"。
//! 两个数在普通文件上恰好相等——那是**退化情形**，不是另一条路径。
//!
//! ## 谁算哪一本
//!
//! 一个显示行进两本账时带一个 `file_rows`：它在文件里算几行。
//!
//! | 显示行 | `file_rows` | 为什么 |
//! | --- | --- | --- |
//! | 普通行 / 段尾 | 1 | 它就是原文件的一行（段的最后一段等于那一行的结尾） |
//! | 巨行的**非末段** | 0 | 它和后面的段是**同一行**，已经由段尾算过一次 |
//! | 插入行 | 0 | **原文件里没有它**；"第 N 行"是文件的行号，编辑不该让它漂 |
//! | 缺行占位 | 0 | 对侧有、这一侧没有，原文件里本来就没这一行 |
//! | 删除行 | 1 | 它**原来是**文件的一行（删了它，是"这一行有差异"，不是"文件短了一行"） |
//!
//! 于是 `origin_total()` 是**原文件的行数**（打开那一刻，编辑不动它），
//! `display_total()` 是行表的格数——两个数在普通文件上恰好相等，那是退化情形。
//!
//! 这个表只有一处出处（[`file_rows_of`]），别的模块别自己再判一遍——两处判法迟早
//! 会分叉，症状是"导航条说 3 行、状态栏说 4 行"，两边各自自洽。

use crate::index::LineState;

/// 一本账：四种状态各多少行。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowCounts {
    pub unchanged: usize,
    pub inserted: usize,
    pub deleted: usize,
    pub modified: usize,
}

impl RowCounts {
    pub fn total(&self) -> usize {
        self.unchanged + self.inserted + self.deleted + self.modified
    }

    /// 有差异的行数（插入 + 删除 + 变更）。
    pub fn dirty(&self) -> usize {
        self.inserted + self.deleted + self.modified
    }

    pub fn get(&self, state: LineState) -> usize {
        match state {
            LineState::Unchanged => self.unchanged,
            LineState::Inserted => self.inserted,
            LineState::Deleted => self.deleted,
            LineState::Modified => self.modified,
        }
    }

    fn add(&mut self, state: LineState) {
        match state {
            LineState::Unchanged => self.unchanged += 1,
            LineState::Inserted => self.inserted += 1,
            LineState::Deleted => self.deleted += 1,
            LineState::Modified => self.modified += 1,
        }
    }
}

/// 两本账。字段名就是口径：`display` 给人看（导航/统计/滚动条），`origin` 说文件。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub display: RowCounts,
    pub origin: RowCounts,
}

impl Counts {
    /// 记一个**显示行**。
    ///
    /// `file_rows` = 它在原文件里算几行（见 [`file_rows_of`]）。巨行的中间段传 0，
    /// 于是 `origin` 那边不会跟着涨——这就是"一行 20 MB 的文件不会说自己有 4 行"。
    ///
    /// 缺行占位也传 0（它不属于任何一本"文件行"账），所以 `state` 给它 `Unchanged`、
    /// `file_rows` 给 0 —— 缺行是"对面多了"，差异由比较层按对齐表算。
    pub fn add(&mut self, state: LineState, file_rows: usize) {
        self.display.add(state);
        for _ in 0..file_rows {
            self.origin.add(state);
        }
    }

    /// 显示行总数（编辑器里铺出来多少行）。
    pub fn display_total(&self) -> usize {
        self.display.total()
    }

    /// 原始行总数（文件里真实多少行）。
    pub fn origin_total(&self) -> usize {
        self.origin.total()
    }

    /// 有差异的**显示行**数。
    pub fn dirty_display(&self) -> usize {
        self.display.dirty()
    }

    /// 有差异的**文件行**数（统计要给用户的那个数）。
    pub fn dirty_origin(&self) -> usize {
        self.origin.dirty()
    }

    /// 显示行比文件行多出来的那些（= 巨行被切成了几段）。
    ///
    /// 正常情况下是 0；非 0 就说明这份文件里真有巨行，界面该标"续"、
    /// 统计该按 `origin` 报，两个数都别丢。
    pub fn split_rows(&self) -> usize {
        self.display_total().saturating_sub(self.origin_total())
    }
}

/// 一个**显示行**在原文件里算几行——**这条规则只有这一处出处**。
///
/// - `Inserted`：0。原文件里没有它；要是算进去，"第 N 行"会随着打字一路漂。
/// - `Deleted`：1。它原来是文件的一行——删掉是"这一行有差异"，不是"文件短一行"。
/// - 其余看段：`segment && seg_tail`（巨行、后面还有段）算 0，段尾算 1。
///
/// 判据：一条 20 MB 的单行被切成 4 段 → 4 个显示行、1 个原始行。
pub const fn file_rows_of(state: LineState, segment: bool, seg_tail: bool) -> usize {
    match state {
        LineState::Inserted => 0,
        LineState::Deleted => 1,
        _ => {
            if segment && seg_tail {
                0
            } else {
                1
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **一条 20 MB 的单行 = 4 个显示行、1 个原始行**。
    ///
    /// 这就是两本账存在的理由：只数显示行会说"这个文件有 4 行"。
    #[test]
    fn one_long_line_counts_once_for_the_file() {
        let mut c = Counts::default();
        // 4 段：前 3 段"后面还有"，最后一段收口
        for tail in [true, true, true, false] {
            c.add(LineState::Unchanged, file_rows_of(LineState::Unchanged, true, tail));
        }
        assert_eq!(c.display_total(), 4, "编辑器里铺出来的是 4 行");
        assert_eq!(c.origin_total(), 1, "文件里只有 1 行");
        assert_eq!(c.split_rows(), 3, "多出来的 3 个是巨行段");
    }

    /// 普通文件两本账相等（退化情形，不是另一条路径）。
    #[test]
    fn plain_file_books_are_equal() {
        let mut c = Counts::default();
        for _ in 0..100 {
            c.add(LineState::Unchanged, file_rows_of(LineState::Unchanged, false, false));
        }
        assert_eq!(c.display_total(), 100);
        assert_eq!(c.origin_total(), 100);
        assert_eq!(c.split_rows(), 0);
    }

    /// 插入行与缺行占位**不算**原始行；删除行**算**（它原来是文件的一行）。
    ///
    /// 这条定义了 `origin_total` 是"原文件的行数"：编辑它不该动
    /// （"第 N 行"是文件的行号，打字不该让它漂）。
    #[test]
    fn inserted_and_placeholder_are_not_original_rows_but_deleted_is() {
        let mut c = Counts::default();
        c.add(LineState::Unchanged, 1); // 原有一行
        c.add(LineState::Inserted, 0); // 用户敲出来的一行
        c.add(LineState::Unchanged, 0); // 缺行占位（对侧有、这一侧没有）
        c.add(LineState::Deleted, 1); // 删掉的一行（原来是文件的一行）
        assert_eq!(c.display_total(), 4, "四种都是显示行（占位与删除也占统计）");
        assert_eq!(c.origin_total(), 2, "原文件两行：留下的 1 + 删掉的 1");
        // 占位行按 `Unchanged` 记（它没有"改过"这回事）：有差异的是插入与删除。
        // 它是"这一侧少了这一行"——那是**对面**的差异，由比较层按对齐表算。
        assert_eq!(c.dirty_display(), 2);
        assert_eq!(c.dirty_origin(), 1, "原文件里有差异的是删掉的那一行");
    }

    /// 统计按**文件行**报：一段巨行改了三段，仍然只说"这一行有差异"。
    #[test]
    fn dirty_counts_follow_the_file_not_the_segments() {
        let mut c = Counts::default();
        for tail in [true, true, false] {
            c.add(LineState::Modified, file_rows_of(LineState::Modified, true, tail));
        }
        assert_eq!(c.dirty_display(), 3, "三段都改了");
        assert_eq!(c.dirty_origin(), 1, "但文件里只改了 1 行");
    }
}
