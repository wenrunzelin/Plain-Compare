//! 崩溃记录。
//!
//! 判据（见 `docs/CONVENTIONS.md` · 日志）：`crash-<时间戳>.txt`，**一次崩溃一份**。
//!
//! 为什么一次一份而不是覆盖单文件：旧版用 `last-exception.txt` 覆盖写，
//! 后一次崩溃把前一次的证据抹掉——而连续崩溃往往才是线索。
//!
//! 为什么必须自己装 hook：Rust 默认 panic 只往 stderr 打，而 GUI 子系统没有控制台，
//! 用户什么都看不到，只能报"打不开"。这个 hook 就是为了让"打不开"变成一份可读的文件。

use std::backtrace::Backtrace;
use std::fs;
use std::io::Write;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};

use crate::clock;

/// 单份报告的上限。
///
/// 崩溃时磁盘可能也快满了，写一个几百 MB 的 backtrace 会让情况更糟。
const MAX_REPORT_BYTES: usize = 64 * 1024;

const CRASH_PREFIX: &str = "crash-";

/// 崩溃报告写到哪里。**可改**：启动早期还不知道用户选的日志目录，
/// 先落在 exe 旁边保证"打不开也有记录"，读完配置再 `install` 一次把目录换过去。
static DIR: std::sync::OnceLock<std::sync::Mutex<PathBuf>> = std::sync::OnceLock::new();
static HOOKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 装 panic hook：写崩溃报告，然后照常交给默认 hook。
///
/// 默认 hook 不能省：开发时还想在控制台看到那一屏，而 hook 是唯一的观察点。
///
/// **可以调多次**：hook 只装一次，之后再调只是换目录——否则第二次装会把上一次
/// 的 hook 套在里面，一次崩溃写两份报告。
pub fn install(log_dir: PathBuf) {
    let slot = DIR.get_or_init(|| std::sync::Mutex::new(log_dir.clone()));
    if let Ok(mut d) = slot.lock() {
        *d = log_dir;
    }
    if HOOKED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // ⚠ 在 hook 里 panic 会直接 abort，所以这里绝不能再 unwrap。
        if let Some(dir) = DIR.get().and_then(|m| m.lock().ok().map(|d| d.clone())) {
            let _ = write_report(&dir, info);
        }
        default_hook(info);
    }));
}

/// 写一份崩溃报告，返回文件路径。
fn write_report(dir: &Path, info: &PanicHookInfo<'_>) -> std::io::Result<PathBuf> {
    let now = clock::now();
    let path = dir.join(format!("{CRASH_PREFIX}{}.txt", now.compact()));

    let thread = std::thread::current()
        .name()
        .unwrap_or("<unnamed>")
        .to_string();
    let location = info
        .location()
        .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
        .unwrap_or_else(|| "<unknown>".to_string());
    let message = payload_message(info);

    // 在 hook 里 force_capture：此时栈还没展开，调用链是完整的。
    let backtrace = Backtrace::force_capture().to_string();

    let report = format_report(&now.stamp(), &thread, &location, &message, &backtrace);

    fs::create_dir_all(dir)?;
    let mut f = fs::File::create(&path)?;
    f.write_all(report.as_bytes())?;
    // 尽量落盘：崩溃之后进程可能立刻消失，缓冲里剩下的内容就没了。
    f.sync_all()?;
    Ok(path)
}

/// 从 panic payload 里取消息。
///
/// `panic!("...")` 的 payload 是 `&str`，`panic!("{}", x)` 的是 `String`，
/// 而 `panic_any` 可以是任意类型——取不出来就给一个占位说明，不要在这里二次崩。
fn payload_message(info: &PanicHookInfo<'_>) -> String {
    if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "<non-string panic payload>".to_string()
    }
}

/// 组装报告正文。抽出来是为了可测——`PanicHookInfo` 在测试里构造不出来。
fn format_report(
    stamp: &str,
    thread: &str,
    location: &str,
    message: &str,
    backtrace: &str,
) -> String {
    let mut s = String::new();
    s.push_str("Plain Compare crash report\n");
    s.push_str("==========================\n");
    s.push_str(&format!("time     : {stamp}\n"));
    s.push_str(&format!("version  : {}\n", env!("CARGO_PKG_VERSION")));
    s.push_str(&format!("thread   : {thread}\n"));
    s.push_str(&format!("location : {location}\n"));
    s.push_str(&format!("message  : {message}\n"));
    s.push_str("\nbacktrace:\n");
    s.push_str(backtrace);
    if !s.ends_with('\n') {
        s.push('\n');
    }
    truncate_safe(s, MAX_REPORT_BYTES)
}

/// 按字节上限截断，**但不切在多字节字符中间**。
///
/// `String::truncate` 传一个非字符边界的下标会 panic——而这段代码正在崩溃路径上，
/// 二次 panic 会 abort，用户什么都拿不到。
fn truncate_safe(s: String, limit: usize) -> String {
    if s.len() <= limit {
        return s;
    }
    let mut cut = limit;
    while cut > 0 && !s.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut out = s;
    out.truncate(cut);
    out.push_str("\n... (truncated: report exceeded 64 KB)\n");
    out
}

/// 文件名前缀。清理日志时要靠它认出崩溃记录（那类永不删最后一份）。
pub fn is_crash_file(name: &str) -> bool {
    name.starts_with(CRASH_PREFIX) && name.ends_with(".txt")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_has_all_fields() {
        let r = format_report(
            "2026-10-26 21:10:00",
            "main",
            "src/lib.rs:10:5",
            "boom",
            "  0: a\n  1: b\n",
        );
        assert!(r.contains("time     : 2026-10-26 21:10:00"));
        assert!(r.contains("thread   : main"));
        assert!(r.contains("location : src/lib.rs:10:5"));
        assert!(r.contains("message  : boom"));
        assert!(r.contains("backtrace:"));
        assert!(r.contains("0: a"));
    }

    #[test]
    fn short_report_is_not_truncated() {
        let r = format_report("t", "main", "l", "m", "bt");
        assert!(!r.contains("truncated"));
    }

    #[test]
    fn oversized_report_is_truncated_within_limit() {
        let huge = "x".repeat(MAX_REPORT_BYTES * 2);
        let r = format_report("t", "main", "l", "m", &huge);
        assert!(r.contains("truncated"), "超限没截断");
        // 截断后略超上限是允许的（尾部那句说明），但绝不能翻倍。
        assert!(
            r.len() < MAX_REPORT_BYTES + 200,
            "截断后仍太大：{}",
            r.len()
        );
    }

    #[test]
    fn truncation_respects_char_boundaries() {
        // 用多字节字符制造"上限正好切在字符中间"的情形。
        let huge = "中".repeat(MAX_REPORT_BYTES); // 每字 3 字节
        let r = format_report("t", "main", "l", "m", &huge);
        assert!(r.contains("truncated"));
        // 能走到这里就说明没有在非边界 panic。
        assert!(r.len() < MAX_REPORT_BYTES + 200);
    }

    #[test]
    fn crash_file_detection() {
        assert!(is_crash_file("crash-20261026_211000.txt"));
        assert!(!is_crash_file("app-2026-10-26.log"));
        assert!(!is_crash_file("crash-notxt"));
    }
}
