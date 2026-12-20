//! 运行日志。
//!
//! 落点唯一：`Logs/`（见 `docs/CONVENTIONS.md` · 日志）。按**用途加前缀**，不按子目录分——
//! 子目录会让"按时间翻日志"变成"翻三层"。本文件只管 `app-` 一类，
//! `delete-` 与 `crash-` 在对应功能出现时再加。

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use pc_core::DiagEvent;

use crate::clock;

/// 一次写入的结果。
pub struct LogWrite {
    /// 实际落到的文件。
    pub path: PathBuf,
    /// 主文件写不进去时的原始错误。`None` = 一切顺利。
    ///
    /// 有值时意味着记录写到了备用文件（`app-YYYY-MM-DD.altN.log`）——
    /// 调用方**必须把这事告诉用户**，否则他去主文件里找不到，会认为没写。
    pub degraded: Option<String>,
}

/// 主文件被占用时最多试几个备用文件。
///
/// 三个够用：占用通常来自"用户开着这个文件看"，换个名字就能写。
/// 再多的候选只会让目录变乱，而目录里躺五个 alt 文件时用户更找不到。
const ALT_SLOTS: u8 = 3;

/// 按天分文件的运行日志。
pub struct AppLog {
    dir: PathBuf,
}

impl AppLog {
    /// `dir` 一般是 `<exe 目录>/Logs`，由调用方决定（平台层不猜业务位置）。
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// 文件名 `app-YYYY-MM-DD.log`。
    pub fn file_name(year: u16, month: u16, day: u16) -> String {
        format!("app-{year:04}-{month:02}-{day:02}.log")
    }

    /// 追加一条事件，返回实际写入的文件路径。
    ///
    /// 只用路径、不关心是否降级时用这个。要提示用户就用 [`AppLog::append_report`]。
    pub fn append(&self, ev: &DiagEvent) -> io::Result<PathBuf> {
        self.append_report(ev).map(|w| w.path)
    }

    /// 追加一条事件，并报告是否降级到备用文件。
    ///
    /// **失败不 panic**（目录只读、磁盘满不该让程序崩），也**不静默**：
    /// 返回 `Result`，由调用方决定提示还是记到 stderr。
    ///
    /// ## 为什么要备用文件
    ///
    /// 用户想看日志时，第一件事就是**打开那个文件**。而记事本这类查看器
    /// 以「只共享读」打开，会挡住我们的写入——实测 `os error 32`
    /// （另一个程序正在使用此文件）。日志最需要的时候恰好是它在被盯着看的时候，
    /// 这时候丢记录等于让人以为功能没生效（2026-10-27 真实发生过两次）。
    ///
    /// 所以主文件打不开就换名字写，宁可目录里多一个文件，也不丢一行证据。
    pub fn append_report(&self, ev: &DiagEvent) -> io::Result<LogWrite> {
        let now = clock::now();
        fs::create_dir_all(&self.dir)?;
        let base = Self::file_name(now.year, now.month, now.day);
        // 时间戳与级别在写入前就定下来：换了文件也不该换个时间。
        let line = format!("{} {}\n", now.stamp(), ev.to_line());

        let primary = self.dir.join(&base);
        match Self::write_line(&primary, &line) {
            Ok(()) => Ok(LogWrite {
                path: primary,
                degraded: None,
            }),
            Err(primary_err) => {
                let reason = primary_err.to_string();
                let mut last = reason.clone();
                for i in 1..=ALT_SLOTS {
                    let alt = self.dir.join(Self::alt_name(&base, i));
                    match Self::write_line(&alt, &line) {
                        Ok(()) => {
                            return Ok(LogWrite {
                                path: alt,
                                degraded: Some(reason),
                            })
                        }
                        Err(e) => last = e.to_string(),
                    }
                }
                // 走到这里说明主文件和所有备用都写不进去（磁盘满、目录只读）。
                // 返回主文件的原始原因更适合排障，备用文件那几次失败多半是同一个原因。
                Err(io::Error::other(format!("{reason}; also failed: {last}")))
            }
        }
    }

    /// `app-2026-10-27.log` → `app-2026-10-27.alt1.log`
    pub fn alt_name(base: &str, slot: u8) -> String {
        // 用 rfind 而不是 replace：日期里不会有 ".log"，但换掉第一处就够了，
        // 也避免将来文件名里出现第二个 ".log" 时被一起改掉。
        match base.rfind(".log") {
            Some(i) => format!("{}.alt{}{}", &base[..i], slot, &base[i..]),
            None => format!("{base}.alt{slot}"),
        }
    }

    fn write_line(path: &Path, line: &str) -> io::Result<()> {
        // 追加而不是覆盖：一次运行会写很多行，覆盖只剩最后一条。
        let mut f = OpenOptions::new().create(true).append(true).open(path)?;
        f.write_all(line.as_bytes())?;
        f.flush()
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

// ---------- 留存天数：按文件名里的日期清理 ----------

/// 把 `y-m-d` 换算成"1970-01-01 起第几天"。
///
/// 用 Howard Hinnant 的 `days_from_civil`：十来行、没有查表、不用 `chrono`。
/// 日期比较要比"几个月几个月的进位"，自己写必然出错。
fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = ((m as i64) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// 从文件名里读日期。**只认本程序自己写的两种名字**，别的一律 `None`。
///
/// - `app-2026-10-31.log`、`app-2026-10-31.alt1.log`
/// - `crash-20261031_101530.txt`
///
/// 为什么必须这么保守：日志目录是**用户能改的**（可能指到一个满是文件的目录）。
/// "把三天前的文件都删了"在这里等于删用户的数据——只碰自己写的那两个前缀。
fn date_of_name(name: &str) -> Option<(i32, u32, u32)> {
    if let Some(rest) = name.strip_prefix("app-") {
        // 后缀也要对得上：`app-2026-10-29.bak` 不是我们写的，别删。
        if !name.ends_with(".log") {
            return None;
        }
        let mut it = rest.split('-');
        let y = it.next()?.parse().ok()?;
        let m = it.next()?.parse().ok()?;
        // 第三段是 `31.log` / `31.alt1.log`：只取前两位数字。
        let d = it.next()?.chars().take(2).collect::<String>().parse().ok()?;
        return Some((y, m, d));
    }
    if let Some(rest) = name.strip_prefix("crash-") {
        if !name.ends_with(".txt") {
            return None;
        }
        // `20261031_101530`
        let y = rest.get(0..4)?.parse().ok()?;
        let m = rest.get(4..6)?.parse().ok()?;
        let d = rest.get(6..8)?.parse().ok()?;
        return Some((y, m, d));
    }
    None
}

/// 按留存天数清理旧日志，返回删掉几个文件。
///
/// `keep_days` 是**保留的天数（含今天）**：留 30 天 = 今天往前数 30 天都留下，
/// 第 31 天及更早的删掉。`today` 由调用方给（时钟只在一处读，测试也好写）。
///
/// 三条防守：目录不存在不算错（还没写过日志）；`keep_days == 0` 不清（配置下限
/// 已经是 1，这里再守一道）；**不认识的文件名一个都不碰**。
pub fn purge_old_logs(dir: &Path, keep_days: u32, today: (i32, u32, u32)) -> usize {
    if keep_days == 0 {
        return 0;
    }
    let cutoff = days_from_civil(today.0, today.1, today.2) - (keep_days as i64 - 1);
    let Ok(rd) = fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some((y, m, d)) = date_of_name(&name) else {
            continue;
        };
        if days_from_civil(y, m, d) < cutoff && fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// 建目录并验证**真能写进去**（写一个探针文件再删掉）。
///
/// 只在"用户选了日志目录"时用：不可写的目录如果放过去，表现是"日志一条没有"，
/// 用户根本不会想到是目录选错了。宁可当场拒绝并说清原因。
pub fn ensure_writable_dir(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("create failed: {e}"))?;
    let probe = dir.join(".pc-write-probe");
    fs::write(&probe, b"ok").map_err(|e| format!("write failed: {e}"))?;
    let _ = fs::remove_file(&probe);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pc_core::Level;

    #[test]
    fn file_name_is_zero_padded() {
        assert_eq!(AppLog::file_name(2026, 1, 5), "app-2026-01-05.log");
    }

    #[test]
    fn alt_name_keeps_the_date_part() {
        assert_eq!(
            AppLog::alt_name("app-2026-10-27.log", 1),
            "app-2026-10-27.alt1.log"
        );
    }

    #[test]
    fn appends_lines_without_truncating() {
        let dir = std::env::temp_dir().join("pc-log-append-test");
        let _ = fs::remove_dir_all(&dir);
        let log = AppLog::new(&dir);

        log.append(&DiagEvent::new(Level::Info, "first")).unwrap();
        let path = log.append(&DiagEvent::new(Level::Warn, "second")).unwrap();

        let body = fs::read_to_string(&path).unwrap();
        assert!(body.contains("first"), "首条被覆盖了");
        assert!(body.contains("second"));
        assert_eq!(body.lines().count(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn civil_day_numbers_are_sane() {
        // 1970-01-01 是第 0 天；2026-11-01 比 2026-10-01 正好大 31 天。
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(
            days_from_civil(2026, 11, 1) - days_from_civil(2026, 10, 1),
            31
        );
        // 闰年 2 月 29 日存在，且比 2 月 28 日晚一天。
        assert_eq!(
            days_from_civil(2024, 2, 29) - days_from_civil(2024, 2, 28),
            1
        );
    }

    #[test]
    fn date_comes_from_our_own_file_names_only() {
        assert_eq!(date_of_name("app-2026-10-31.log"), Some((2026, 10, 31)));
        assert_eq!(
            date_of_name("app-2026-10-31.alt1.log"),
            Some((2026, 10, 31))
        );
        assert_eq!(
            date_of_name("crash-20261031_101530.txt"),
            Some((2026, 10, 31))
        );
        // 不是我们写的文件：一个都不认（用户可能把日志目录指到别处）。
        assert_eq!(date_of_name("notes.txt"), None);
        assert_eq!(date_of_name("app-x.txt"), None);
        assert_eq!(date_of_name("2026-10-31.log"), None);
        assert_eq!(date_of_name("crash-.txt"), None);
    }

    #[test]
    fn purge_keeps_the_window_and_never_touches_foreign_files() {
        let dir = std::env::temp_dir().join("pc-log-purge-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // 今天 2026-11-01，留 3 天 → 保留 10-30 / 10-31 / 11-01，删 10-29 及更早。
        for name in [
            "app-2026-11-01.log",
            "app-2026-10-31.log",
            "app-2026-10-30.alt1.log",
            "app-2026-10-29.log",
            "crash-20261015_090000.txt",
            "notes.txt",          // 用户自己的文件
            "app-2026-10-29.bak", // 我们的前缀但不是日志名字
        ] {
            fs::write(dir.join(name), b"x").unwrap();
        }
        let n = purge_old_logs(&dir, 3, (2026, 11, 1));
        assert_eq!(n, 2, "只该删 10-29 那份 app 与 10-15 那份 crash");
        for kept in [
            "app-2026-11-01.log",
            "app-2026-10-31.log",
            "app-2026-10-30.alt1.log",
            "notes.txt",
        ] {
            assert!(dir.join(kept).exists(), "{kept} 不该被删");
        }
        // 0 天 = 不清（配置下限已是 1，这里再守一道）。
        assert_eq!(purge_old_logs(&dir, 0, (2026, 11, 1)), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_writable_dir_creates_and_reports_failure() {
        let dir = std::env::temp_dir().join("pc-log-writable-test/inner");
        let _ = fs::remove_dir_all(std::env::temp_dir().join("pc-log-writable-test"));
        assert!(ensure_writable_dir(&dir).is_ok(), "可写目录该通过");
        assert!(dir.exists());
        // 指向一个**文件**（不是目录）时必然失败。
        let file = std::env::temp_dir().join("pc-log-writable-test-file");
        fs::write(&file, b"x").unwrap();
        assert!(ensure_writable_dir(&file).is_err(), "文件路径该被拒绝");
        let _ = fs::remove_file(&file);
        let _ = fs::remove_dir_all(std::env::temp_dir().join("pc-log-writable-test"));
    }

    #[test]
    fn line_starts_with_a_stamp_and_level_tag() {        let dir = std::env::temp_dir().join("pc-log-stamp-test");
        let _ = fs::remove_dir_all(&dir);
        let log = AppLog::new(&dir);
        let path = log.append(&DiagEvent::new(Level::Info, "x")).unwrap();
        let body = fs::read_to_string(&path).unwrap();
        let line = body.lines().next().unwrap();
        assert!(line.len() > 20, "行首没有时间戳: {line}");
        assert!(line.contains("[INFO ]"), "缺少级别标签: {line}");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 主文件写不进去时必须换名字写，**不能丢这一行**。
    /// 用「把主文件设成只读」模拟"被别的程序占着"：两者在我们的写入视角下
    /// 都是 `open(GENERIC_WRITE)` 失败，是同一段回退逻辑。
    #[test]
    fn falls_back_to_alt_file_when_primary_is_unwritable() {
        let dir = std::env::temp_dir().join("pc-log-fallback-test");
        let _ = fs::remove_dir_all(&dir);
        let log = AppLog::new(&dir);

        let primary = log.append(&DiagEvent::new(Level::Info, "warm-up")).unwrap();
        let mut perm = fs::metadata(&primary).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(&primary, perm).unwrap();

        let w = log
            .append_report(&DiagEvent::new(Level::Info, "must-not-vanish"))
            .expect("备用文件也写不进去");
        assert!(w.degraded.is_some(), "降级了却没报告原因");
        assert!(
            w.path.to_string_lossy().contains(".alt1."),
            "没有落到 alt1: {}",
            w.path.display()
        );
        let body = fs::read_to_string(&w.path).unwrap();
        assert!(body.contains("must-not-vanish"), "记录在降级路径上丢了");

        // 还原权限，否则临时目录删不掉。
        let mut perm = fs::metadata(&primary).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        fs::set_permissions(&primary, perm).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
}
