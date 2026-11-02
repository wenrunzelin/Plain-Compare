//! 本地时间。
//!
//! 为什么不引日期库：`std` 拿不到时区，硬用 UTC 算会在大陆差 8 小时，
//! 日志时间与事件对不上、日志按天归档也会在半夜切错。
//! 平台层的本职就是把系统信息取回来，而 `GetLocalTime` 一行就够。

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct SystemTimeRaw {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

// Rust 2024 起 extern 块本身要标 unsafe：声明"这些外部函数可能不安全"。
unsafe extern "system" {
    fn GetLocalTime(out: *mut SystemTimeRaw);
}

/// 本地时间的一次取样。
///
/// 三个字段一起取，避免跨午夜时"日期"和"时分秒"来自两个不同的时刻。
pub struct LocalTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

impl LocalTime {
    /// `YYYY-MM-DD HH:MM:SS`。定宽，便于按列切与 grep。
    pub fn stamp(&self) -> String {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }

    /// `YYYYMMDD_HHMMSS`。用于文件名——不含空格与冒号，任何文件系统都安全。
    pub fn compact(&self) -> String {
        format!(
            "{:04}{:02}{:02}_{:02}{:02}{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

/// 当前 UTC 秒（Unix 纪元）。
///
/// 时钟回拨到 1970 前不会发生，真发生了取 0——返回负数会让"分组差值"变成天文数字。
pub fn unix_now() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 本地时区相对 UTC 的偏移（秒）。东八区 = 28800。
///
/// 算法：把本地墙钟时间**当成 UTC** 换算成秒，与真正的 UTC 秒相减。
/// 不用 `GetTimeZoneInformation`：那套要处理标准时/夏令时两种状态和偏差字段，
/// 而这里只关心"此刻差多少"，相减一步到位。
/// 取整到分钟：两次取时间之间有亚秒偏差，不取整会抖出 ±1 秒。
pub fn utc_offset_secs() -> i32 {
    let t = now();
    let local_as_utc = days_from_civil(t.year as i32, t.month as u32, t.day as u32) * 86_400
        + (t.hour as i64) * 3600
        + (t.minute as i64) * 60
        + t.second as i64;
    let raw = local_as_utc - unix_now();
    ((raw as f64 / 60.0).round() as i32) * 60
}

/// 公历日期 → 距 1970-01-01 的天数（Howard Hinnant 的 `days_from_civil`）。
///
/// 自己算而不是引日期库：整个工程只用得到"相差几天"，
/// 而一天的边界必须按**本地**自然日算（见 `pc_core::session_store::time_group`）。
fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400; // [0, 399]
    let mp = (m as i64 + 9) % 12; // 3 月为 0
    let doy = (153 * mp + 2) / 5 + d as i64 - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    era * 146_097 + doe - 719_468
}

/// 取当前本地时间。
pub fn now() -> LocalTime {
    let mut raw = SystemTimeRaw::default();
    // SAFETY: GetLocalTime 只写这一块我们自己拥有、布局与 SYSTEMTIME 一致的
    // 8 个 u16；不读入参、不保留指针、无别名。
    unsafe { GetLocalTime(&mut raw) };
    LocalTime {
        year: raw.year,
        month: raw.month,
        day: raw.day,
        hour: raw.hour,
        minute: raw.minute,
        second: raw.second,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamp_is_fixed_width() {
        let t = LocalTime {
            year: 2026,
            month: 1,
            day: 5,
            hour: 3,
            minute: 7,
            second: 9,
        };
        assert_eq!(t.stamp(), "2026-01-05 03:07:09");
        assert_eq!(t.compact(), "20260105_030709");
    }

    #[test]
    fn now_is_plausible() {
        let t = now();
        assert!(t.year >= 2024, "年份不合理：{}", t.year);
        assert!((1..=12).contains(&t.month));
        assert!((1..=31).contains(&t.day));
    }

    #[test]
    fn civil_days_match_known_anchors() {
        // 纪元原点与两个手算得出、可以查证的日期。
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 1, 1), 10_957);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        // 闰日：2024-02-29 存在，且比 03-01 早一天。
        assert_eq!(
            days_from_civil(2024, 3, 1) - days_from_civil(2024, 2, 29),
            1
        );
    }

    #[test]
    fn utc_offset_is_a_whole_minute_within_a_plausible_range() {
        let off = utc_offset_secs();
        assert_eq!(off % 60, 0, "偏移应当取整到分钟：{off}");
        assert!(
            (-12 * 3600..=14 * 3600).contains(&off),
            "偏移超出地球范围：{off}"
        );
    }
}
