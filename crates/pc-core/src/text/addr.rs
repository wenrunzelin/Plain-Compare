//! **行地址接口**：`x%` 与 `(块号, 块内偏移)` 的互相换算。
//!
//! 2026-12-01 定：**存 `(y, z)`，`x%` 是派生显示值**，且 `x%` 按**字节**。
//!
//! ## 为什么按字节
//!
//! 行比例要"总行数"才能算，而总行数得读完整个文件——与"打开即可定位"冲突。
//! 字节比例只要文件大小（`metadata()` 就给），开文件就能算。
//!
//! ## 这一层只做字节，不做行
//!
//! `z`（块内第几行）依赖"块内每行的行首字节"表，那是行表的事。这里只回答
//! "第 x% 个字节落在哪一块、块内偏移多少"，以及反向。行号换算用 [`row_at`]。
//!
//! 只依赖"文件字节 + 块大小"，不依赖内存里有什么 —— 所以**幂等**。

/// `x%` 落在哪一块、块内偏移多少。
///
/// 返回 `(块号, 块内字节偏移)`：块号 **1 起**（与 `y` 一致），偏移 **0 起**。
///
/// `x` 会被夹到 `0..=100`；`total == 0` 时返回第一块、偏移 0。
pub fn locate(x: f64, total: u64, chunk: u64) -> (u32, u64) {
    if total == 0 || chunk == 0 {
        return (1, 0);
    }
    let clamped = if x.is_nan() {
        0.0
    } else {
        x.clamp(0.0, 100.0)
    };
    // 用整数算，避免浮点累积误差：offset = round(x% × total)
    let offset = ((clamped / 100.0) * total as f64).round() as u64;
    let offset = offset.min(total.saturating_sub(1));
    let block = (offset / chunk) as u32 + 1;
    let in_block = offset - (block as u64 - 1) * chunk;
    (block, in_block)
}

/// `(块号, 块内偏移)` → `x%`（0..=100）。
///
/// 与 [`locate`] 互逆：`locate(to_percent(y, off, chunk, total), total, chunk) == (y, off)`。
pub fn to_percent(block: u32, in_block: u64, chunk: u64, total: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    let at = (block.max(1) as u64 - 1) * chunk + in_block;
    (at.min(total) as f64) * 100.0 / total as f64
}

/// 块内偏移落在第几行（`z`，0 起）。
///
/// `row_starts` 是这一块**每行的行首字节**（升序，绝对或在块内的偏移都行，
/// 只要和 `at` 同一坐标系）。空表返回 0。
pub fn row_at(row_starts: &[u64], at: u64) -> usize {
    if row_starts.is_empty() {
        return 0;
    }
    // 找"最后一个 行首 ≤ at"的行；二分，块内行数上万也不慢。
    match row_starts.binary_search(&at) {
        Ok(i) => i,
        Err(0) => 0,
        Err(i) => i - 1,
    }
}

/// 块号 1 起、块大小固定时，第 `block` 块的起始字节。
pub fn block_start(block: u32, chunk: u64) -> u64 {
    (block.max(1) as u64 - 1) * chunk
}

// ---- 导航条刻度（2026-12-01 定：分母是**对齐表行数**，动态）----
//
// 为什么不用文件字节：视图显示的是**对齐行**，两侧同构；而缺行填充会让
// "较小文件"那一侧的对齐行数超过它自己的文件行数——按字节画长度，拖到底会到不了末尾。
// 分母在补齐过程中被修正（动态），初始用已知的估算值。

/// 对齐行号 → 导航条百分比（0..=100）。
pub fn nav_percent(align_row: usize, total_align: usize) -> f64 {
    if total_align == 0 {
        return 0.0;
    }
    (align_row.min(total_align) as f64) * 100.0 / total_align as f64
}

/// 导航条百分比 → 对齐行号（夹到 `0..total_align-1`）。
pub fn nav_row(x: f64, total_align: usize) -> usize {
    if total_align == 0 {
        return 0;
    }
    let clamped = if x.is_nan() { 0.0 } else { x.clamp(0.0, 100.0) };
    let row = ((clamped / 100.0) * total_align as f64).floor() as usize;
    row.min(total_align - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1024 * 1024;
    const CHUNK: u64 = 8 * MB;

    /// 15 MB、8 MB 一块：78% 落在第 2 块（这是搭档给的例子）。
    #[test]
    fn seventy_eight_percent_of_15mb_lands_in_block_2() {
        let total = 15 * MB;
        let (block, off) = locate(78.0, total, CHUNK);
        assert_eq!(block, 2);
        assert_eq!(off, (total as f64 * 0.78) as u64 - CHUNK);
    }

    /// 7.9 MB（不足一块）：任何比例都在第 1 块。
    #[test]
    fn a_small_file_never_leaves_block_1() {
        let total = (7.9 * MB as f64) as u64;
        for x in [0.0, 25.0, 78.0, 100.0] {
            assert_eq!(locate(x, total, CHUNK).0, 1, "x={x}");
        }
    }

    /// 两个方向互逆（抽样验证，不要求浮点逐位相等）。
    #[test]
    fn locate_and_to_percent_are_inverse() {
        let total = 1_000 * MB; // 1 GB → 125 块
        for x in [0.0, 1.0, 12.5, 50.0, 78.0, 99.9, 100.0] {
            let (block, off) = locate(x, total, CHUNK);
            let back = to_percent(block, off, chunk_of(total), total);
            assert!(
                (back - x).abs() < 0.0001,
                "x={x} → ({block},{off}) → {back}"
            );
        }
    }

    fn chunk_of(_total: u64) -> u64 {
        CHUNK
    }

    /// 边界：正好落在块首 / 块尾。
    #[test]
    fn block_boundaries_are_exact() {
        let total = 16 * MB; // 正好两块
        // 50% = 8MB = 第 2 块起点
        let (b, off) = locate(50.0, total, CHUNK);
        assert_eq!((b, off), (2, 0));
        // 0% = 第 1 块起点
        assert_eq!(locate(0.0, total, CHUNK), (1, 0));
        // 100% 夹到最后一个字节（块 2 的末尾）
        let (b2, _) = locate(100.0, total, CHUNK);
        assert_eq!(b2, 2);
    }

    /// 空文件不 panic，返回第一块。
    #[test]
    fn empty_file_is_block_1_offset_0() {
        assert_eq!(locate(50.0, 0, CHUNK), (1, 0));
        assert_eq!(to_percent(1, 0, CHUNK, 0), 0.0);
    }

    /// 行号：偏移落在"最后一个行首 ≤ 它"的那一行。
    #[test]
    fn row_at_picks_the_last_line_starting_at_or_before() {
        // 行首 0、10、20、30
        let starts = [0u64, 10, 20, 30];
        assert_eq!(row_at(&starts, 0), 0);
        assert_eq!(row_at(&starts, 9), 0);
        assert_eq!(row_at(&starts, 10), 1);
        assert_eq!(row_at(&starts, 29), 2);
        assert_eq!(row_at(&starts, 999), 3, "越过最后一行首，仍属最后一行");
        assert_eq!(row_at(&[], 5), 0, "空表给 0，不 panic");
    }

    /// 导航条：0% → 第 0 条，50% → 中间，100% → 最后一条（不是越界）。
    #[test]
    fn nav_percent_and_row_cover_the_whole_table() {
        assert_eq!(nav_row(0.0, 1000), 0);
        assert_eq!(nav_row(50.0, 1000), 500);
        assert_eq!(nav_row(100.0, 1000), 999, "100% 夹到最后一条，不越界");
        assert!((nav_percent(0, 1000) - 0.0).abs() < 1e-9);
        assert!((nav_percent(500, 1000) - 50.0).abs() < 1e-9);
        assert!((nav_percent(1000, 1000) - 100.0).abs() < 1e-9);
    }

    /// 空表不 panic。
    #[test]
    fn nav_on_empty_table_is_zero() {
        assert_eq!(nav_row(50.0, 0), 0);
        assert_eq!(nav_percent(0, 0), 0.0);
    }

    /// 分母动态修正：同一行号，分母变大后百分比变小（回弹方向正确）。
    #[test]
    fn growing_the_denominator_moves_the_percent_back() {
        let before = nav_percent(500, 1000);
        let after = nav_percent(500, 1200);
        assert!(after < before, "{after} 应小于 {before}");
    }
}
