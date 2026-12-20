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

/// 可用 / 总容量（字节）。查不到返回 `None`。
///
/// 覆盖预检要的是**数字**（"写完还剩多少"），不是标签；标签由
/// [`free_space_label`] 从同一份数换算，两处不各调一次系统接口。
pub fn space(root: &str) -> Option<(u64, u64)> {
    // 诊断口注入：判据验"空间不足 → 拒绝写入"，不能真把盘写满。
    if let Some(free) = crate::diag::get().free_bytes {
        return Some((free, free));
    }
    let wide: Vec<u16> = OsStr::new(root)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let (mut free, mut total, mut total_free) =
        (ULongLong::zero(), ULongLong::zero(), ULongLong::zero());
    // SAFETY: 三个 out 指针都指向本函数栈上的有效对象，入参是 NUL 结尾的宽字符串。
    let ok = unsafe { GetDiskFreeSpaceExW(&wide[0], &mut free, &mut total, &mut total_free) };
    if ok == 0 {
        return None;
    }
    Some((free.value(), total.value()))
}

/// 剩余空间的可读标签（如 `399 GB`）。取不到返回 `None`。
pub fn free_space_label(root: &str) -> Option<String> {
    // 单位规则在 `pc_core::bytes`（这里选"整数"那一档：状态栏是扫一眼的信息）。
    space(root).map(|(free, _)| pc_core::bytes::human_whole(free))
}

#[cfg(test)]
mod tests {
    // 只导入用得到的名字：本文件没有 `use gpui::*`，但保持全项目一致的写法。
    use super::root_of;

    #[test]
    fn root_of_takes_the_drive_letter() {
        assert_eq!(root_of("D:\\a\\b").as_deref(), Some("D:\\"));
        assert_eq!(root_of("c:/x").as_deref(), Some("C:\\"));
        // 相对路径、网络路径没有盘符根——返回 None，调用方就不显示。
        assert_eq!(root_of("\\\\server\\share"), None);
        assert_eq!(root_of("relative\\dir"), None);
    }

}
