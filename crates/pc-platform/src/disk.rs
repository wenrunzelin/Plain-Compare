//! 磁盘剩余空间（状态栏右侧「399 GB 可用，在 D:\ 上」用）。
//!
//! 为什么放平台层：`GetDiskFreeSpaceExW` 是 Win32 的事，core 不认识 Windows。
//! 界面只拿一个已经拼好的短标签，不关心单位换算与除零。
//!
//! **只认盘符根**（`D:\`）：网络路径与挂载点在这条调用里拿不到有意义的值，
//! 返回 `None` 让调用方不显示——显示一个错数字比不显示更坏。

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

#[repr(C)]
struct ULongLong {
    low: u32,
    high: u32,
}

impl ULongLong {
    const fn zero() -> Self {
        Self { low: 0, high: 0 }
    }
    const fn value(&self) -> u64 {
        ((self.high as u64) << 32) | self.low as u64
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetDiskFreeSpaceExW(
        directory: *const u16,
        free_bytes_available: *mut ULongLong,
        total_bytes: *mut ULongLong,
        total_free_bytes: *mut ULongLong,
    ) -> i32;
}

/// 从任意路径取盘符根（`D:\a\b` → `D:\`）。取不到返回 `None`。
pub fn root_of(path: &str) -> Option<String> {
    let bytes = path.trim().as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Some(format!("{}:\\", (bytes[0] as char).to_ascii_uppercase()));
    }
    None
}

/// 剩余空间的可读标签（如 `399 GB`）。取不到返回 `None`。
pub fn free_space_label(root: &str) -> Option<String> {
    let wide: Vec<u16> = OsStr::new(root)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let (mut free, mut total, mut total_free) =
        (ULongLong::zero(), ULongLong::zero(), ULongLong::zero());
    // SAFETY: 三个 out 指针都指向本函数栈上的有效对象，入参是 NUL 结尾的宽字符串。
    let ok = unsafe {
        GetDiskFreeSpaceExW(&wide[0], &mut free, &mut total, &mut total_free)
    };
    if ok == 0 {
        return None;
    }
    Some(human_bytes(free.value()))
}

/// 字节数 → 短标签。**整数**：状态栏是扫一眼的信息，小数位只会让它更长。
fn human_bytes(bytes: u64) -> String {
    const GB: u64 = 1024 * 1024 * 1024;
    const MB: u64 = 1024 * 1024;
    if bytes >= GB {
        format!("{} GB", bytes / GB)
    } else if bytes >= MB {
        format!("{} MB", bytes / MB)
    } else {
        format!("{} KB", bytes / 1024)
    }
}

#[cfg(test)]
mod tests {
    // 只导入用得到的名字：本文件没有 `use gpui::*`，但保持全项目一致的写法。
    use super::{human_bytes, root_of};

    #[test]
    fn root_of_takes_the_drive_letter() {
        assert_eq!(root_of("D:\\a\\b").as_deref(), Some("D:\\"));
        assert_eq!(root_of("c:/x").as_deref(), Some("C:\\"));
        // 相对路径、网络路径没有盘符根——返回 None，调用方就不显示。
        assert_eq!(root_of("\\\\server\\share"), None);
        assert_eq!(root_of("relative\\dir"), None);
    }

    #[test]
    fn human_bytes_picks_a_unit() {
        assert_eq!(human_bytes(5 * 1024 * 1024 * 1024), "5 GB");
        assert_eq!(human_bytes(3 * 1024 * 1024), "3 MB");
        assert_eq!(human_bytes(2048), "2 KB");
    }
}
