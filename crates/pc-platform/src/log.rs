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
    fn line_starts_with_a_stamp_and_level_tag() {
        let dir = std::env::temp_dir().join("pc-log-stamp-test");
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
    ///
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
