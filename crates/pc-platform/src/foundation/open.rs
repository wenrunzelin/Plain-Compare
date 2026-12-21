//! 用系统默认程序打开本地文件或 http/https 链接（关于页的 PDF 与网页入口）。
//!
//! 只调 `ShellExecuteW`：不联网、不下载、不做版本比较。链接只接受 http / https，
//! 其它 scheme（file:/javascript: 等）一律拒绝，避免被当成命令入口。

use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn shell_open(target: &str) -> Result<(), String> {
    let op = wide("open");
    let t = wide(target);
    // SAFETY: 两个串都是以 NUL 结尾的 UTF-16 缓冲，调用期间有效；不传目录与参数。
    let h = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(t.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if (h.0 as isize) > 32 {
        Ok(())
    } else {
        Err(format!("ShellExecuteW failed: {}", h.0 as isize))
    }
}

/// 用系统默认程序打开本地文件（PDF 等）；文件不存在时不调 Shell。
pub fn open_path(path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Err(format!("file not found: {}", path.display()));
    }
    shell_open(&path.display().to_string())
}

/// 用系统默认浏览器打开 http/https 链接；其它 scheme 拒绝。
pub fn open_url(url: &str) -> Result<(), String> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(format!("only http/https url is allowed: {url}"));
    }
    shell_open(url)
}
