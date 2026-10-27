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
}
