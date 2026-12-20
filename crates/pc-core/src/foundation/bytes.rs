//! 字节数的显示：**全工程唯一一份单位规则**。
//!
//! 早先这条规则被抄了四份（复制确认框、进度窗、扫描进度、状态栏磁盘），
//! 单位表、1024 进制、小数位各写各的——于是"改一处、漏三处"。
//! 现在阈值与单位只在这里，`pc-ui` 与 `pc-platform` 都从这里取。
//!
//! **单位是 1024 进制**（B / KB / MB / GB / TB），与旧栈 `ByteFmt.pas` 同口径，
//! 也与 Windows 资源管理器一致——用户在两个窗口之间对数字时不该差 7%。
//!
//! 三种精度，不是三套规则：
//! - [`human`]：三位数以上不要小数，两位以下给一位。对话框与进度用它
//!   （`1.2 GB` 有信息，`938.7 MB` 没有）。
//! - [`human_whole`]：一律整数。状态栏是扫一眼的信息，小数只会让它更长。
//! - [`human_pair`]：两边**同一档单位**。`900.0 KB / 1.2 MB` 这种写法，
//!   百分比得让用户自己心算，正是旧栈专门修过的毛病。

/// 单位表。加一档只改这里（上限也跟着走）。
const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];

/// 小数策略。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Round {
    /// 一律整数。
    Whole,
    /// 三位数以上取整，两位以下保留一位。
    Short,
}

/// 该用哪一档单位（0 = B … 4 = TB）。
fn unit_of(bytes: u64) -> usize {
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    u
}

fn scaled(bytes: u64, unit: usize) -> f64 {
    bytes as f64 / 1024f64.powi(unit as i32)
}

fn fmt(v: f64, unit: usize, round: Round, space: bool) -> String {
    let gap = if space { " " } else { "" };
    if unit == 0 {
        // 不到 1 KB 就报整字节：`1.0 B` 是纯噪音。
        return format!("{}{}{}", v as u64, gap, UNITS[0]);
    }
    match round {
        Round::Whole => format!("{v:.0}{gap}{}", UNITS[unit]),
        Round::Short if v >= 100.0 => format!("{v:.0}{gap}{}", UNITS[unit]),
        Round::Short => format!("{v:.1}{gap}{}", UNITS[unit]),
    }
}

/// 字节 → `1.2 GB` / `938 MB` / `512 B`。对话框、进度窗用它。
pub fn human(bytes: u64) -> String {
    let u = unit_of(bytes);
    fmt(scaled(bytes, u), u, Round::Short, true)
}

/// 字节 → 整数标签（`399 GB` / `5 GB`）。状态栏用它。
pub fn human_whole(bytes: u64) -> String {
    let u = unit_of(bytes);
    fmt(scaled(bytes, u), u, Round::Whole, true)
}

/// 一对字节数，按**同一档单位**报。`(已复制, 总量)`。
///
/// 单位由两者中较大的那个决定：`0 / 5 MB` 报 `0.0 MB / 5.0 MB`，
/// 不报 `0 B / 5.0 MB`。
pub fn human_pair(done: u64, total: u64) -> (String, String) {
    let u = unit_of(total.max(done));
    (
        fmt(scaled(done, u), u, Round::Short, true),
        fmt(scaled(total, u), u, Round::Short, true),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_unit_by_magnitude() {
        assert_eq!(human(0), "0 B");
        assert_eq!(human(1), "1 B");
        assert_eq!(human(1023), "1023 B");
        assert_eq!(human(1024), "1.0 KB");
        assert_eq!(human(1536), "1.5 KB");
        assert_eq!(human(1024 * 1024), "1.0 MB");
        assert_eq!(human(1024 * 1024 * 1024), "1.0 GB");
        // TB 档要接得上（旧栈表里就有，只是当年文件没这么大）。
        assert_eq!(human(1024u64 * 1024 * 1024 * 1024), "1.0 TB");
    }

    #[test]
    fn three_digits_drop_the_decimal() {
        // 938722696 B = 895.3 MB。三位数以上小数没信息量。
        assert_eq!(human(938_722_696), "895 MB");
        assert_eq!(human(100 * 1024 * 1024), "100 MB");
        assert_eq!(human(99 * 1024 * 1024), "99.0 MB");
    }

    #[test]
    fn whole_is_for_the_status_bar() {
        assert_eq!(human_whole(5 * 1024 * 1024 * 1024), "5 GB");
        assert_eq!(human_whole(399 * 1024 * 1024 * 1024), "399 GB");
        assert_eq!(human_whole(2048), "2 KB");
        // 不到 1 KB 仍然报整字节，不写 `2.0 KB` 之外的怪值。
        assert_eq!(human_whole(999), "999 B");
    }

    #[test]
    fn pair_reports_both_sides_in_one_unit() {
        // 跨档那一侧**跟着大的走**：900 KB 与 1.2 MB 一起报成 MB，
        // 即 `0.9 MB / 1.1 MB`——而不是 `900 KB / 1.2 MB`（后者要用户心算）。
        let (a, b) = human_pair(900 * 1024, 1_200_000);
        assert_eq!((a.as_str(), b.as_str()), ("0.9 MB", "1.1 MB"));
        // 同档时两边一致。
        let (a, b) = human_pair(300 * 1024, 900 * 1024);
        assert_eq!((a.as_str(), b.as_str()), ("300 KB", "900 KB"));
        // 起点是 0 也不能跳档。
        let (a, b) = human_pair(0, 5 * 1024 * 1024);
        assert_eq!((a.as_str(), b.as_str()), ("0.0 MB", "5.0 MB"));
        // 末尾：走完时两边相等。
        let (a, b) = human_pair(1024 * 1024, 1024 * 1024);
        assert_eq!(a, b);
    }
}
