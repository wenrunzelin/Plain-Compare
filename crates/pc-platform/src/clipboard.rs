//! 剪贴板能力检测（Win32）。**只探测格式有没有数据，不读不写。**
//!
//! 为什么不提供 `read_text()`：写了不调用就是死代码，而"哪些格式还没实现"
//! 已经由 `ClipFormat::implemented()` 表达了（现在是全 `false`）。
//! 真读要 `OpenClipboard` → `GetClipboardData` → `GlobalLock` → 抄到 `String` → 解锁，
//! 四步里任何一步失败都要正确释放——这套东西和"复制文件列表"（`CF_HDROP`）一起做才划算，
//! 那是 M5/M6。M1 只留"能查到系统此刻有什么"。
//!
//! ⚠ `IsClipboardFormatAvailable` 在 **user32**，必须显式 `#[link]`：
//! `cargo test` 的 lib test 二进制不经过 gpui，不会顺手带进来（S5 踩过 LNK2019）。

use std::ffi::c_void;

use pc_core::{ClipFormat, ClipboardSnapshot};

const CF_BITMAP: u32 = 2;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;

#[link(name = "user32")]
unsafe extern "system" {
    fn IsClipboardFormatAvailable(format: u32) -> i32;
    fn RegisterClipboardFormatW(name: *const u16) -> u32;
}

fn has(id: u32) -> bool {
    if id == 0 {
        return false;
    }
    // 只问"有没有"，不开剪贴板。不开就不需要配对的 CloseClipboard，
    // 也就不可能因为异常路径忘记释放而卡住别的程序。
    unsafe { IsClipboardFormatAvailable(id) != 0 }
}

/// `HTML Format` 是注册格式，id 每次进程启动可能不同，必须现问。
fn html_format_id() -> u32 {
    // UTF-16 + NUL 结尾。失败返回 0，调用方按"没有"处理。
    let name: Vec<u16> = "HTML Format\0".encode_utf16().collect();
    unsafe { RegisterClipboardFormatW(name.as_ptr()) }
}

/// 查一次系统剪贴板。**失败一律当作"没有"**，不返回 Result：
/// 剪贴板被别的程序占着是常态，这不是错误，调用方也只会走同一条路（菜单置灰）。
pub fn snapshot() -> ClipboardSnapshot {
    let mut available = Vec::new();
    if has(CF_UNICODETEXT) {
        available.push(ClipFormat::Text);
    }
    if has(CF_HDROP) {
        available.push(ClipFormat::FileList);
    }
    if has(html_format_id()) {
        available.push(ClipFormat::Html);
    }
    if has(CF_BITMAP) {
        available.push(ClipFormat::Image);
    }

    ClipboardSnapshot {
        declared: ClipFormat::ALL.to_vec(),
        available,
    }
}

/// 让 `c_void` 的导入不被优化掉（`RegisterClipboardFormatW` 的签名里没有指针参数，
/// 但保留这个 use 是为了将来 `GetClipboardData` 加进来时不用再改 import）。
#[allow(dead_code)]
type Handle = *mut c_void;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_declares_all_formats() {
        // 声明表必须完整：界面据此决定"能复制成哪几种"。
        let s = snapshot();
        assert_eq!(s.declared, ClipFormat::ALL.to_vec());
    }

    #[test]
    fn snapshot_does_not_panic_regardless_of_clipboard_state() {
        // 剪贴板是全局资源，内容随时在变（也可能被别的程序占着）。
        // 这条测试只保证"查一次不会炸"。
        let s = snapshot();
        // available 必须是 declared 的子集——不能出现"检测到但没声明"的格式。
        for f in &s.available {
            assert!(s.declared.contains(f), "检测到未声明的格式：{}", f.key());
        }
    }

    #[test]
    fn html_format_registers() {
        // 注册格式在 Windows 上是幂等的：同一名字多次注册返回同一个 id。
        let a = html_format_id();
        let b = html_format_id();
        assert_eq!(a, b);
        assert_ne!(a, 0, "HTML Format 注册失败，可用性检测会永远为假");
    }
}
