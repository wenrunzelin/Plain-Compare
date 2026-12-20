//! 系统 DPI。
//!
//! 平台层提供系统侧事实，「拿它做什么」由上层决定。
//!
//! 用 `GetDeviceCaps(LOGPIXELSX)` 而不是 `GetDpiForSystem`：前者从 Windows 2000
//! 就在，不会因为目标系统版本把导入表打缺；后者 Win10 1607 才有。
//! 对我们只需要"系统缩放大概多少"这个用途，前者足够。

use std::ffi::c_void;

// GetDC / ReleaseDC 在 user32.lib，GetDeviceCaps 在 gdi32.lib。
// ⚠ 必须显式 `#[link]`：`cargo build` 时 gpui 顺手把这些库带进来了，
// 但 `cargo test` 的 lib test 二进制不经过 gpui，会直接 LNK2019 找不到符号。
#[link(name = "user32")]
unsafe extern "system" {
    fn GetDC(hwnd: *mut c_void) -> *mut c_void;
    fn ReleaseDC(hwnd: *mut c_void, hdc: *mut c_void) -> i32;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn GetDeviceCaps(hdc: *mut c_void, index: i32) -> i32;
}

/// `LOGPIXELSX`：每英寸水平像素数。96 = 100%。
const LOGPIXELSX: i32 = 88;
const BASE_DPI: u32 = 96;

/// 系统 DPI（96 / 120 / 144 …）。
///
/// 取不到时返回 96 而不是 0：宁可画小，不要让上层算出 NaN。
pub fn system_dpi() -> u32 {
    // SAFETY: GetDC(null) 取整个屏幕的 DC，是文档允许的用法；
    // GetDeviceCaps 只读该 DC 的属性；ReleaseDC 成对释放，不跨线程共享句柄。
    unsafe {
        let hdc = GetDC(std::ptr::null_mut());
        if hdc.is_null() {
            return BASE_DPI;
        }
        let dpi = GetDeviceCaps(hdc, LOGPIXELSX);
        ReleaseDC(std::ptr::null_mut(), hdc);
        if dpi <= 0 {
            BASE_DPI
        } else {
            dpi as u32
        }
    }
}

/// 系统缩放倍数（1.0 / 1.25 / 1.5 …）。
pub fn system_scale() -> f32 {
    system_dpi() as f32 / BASE_DPI as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpi_is_plausible() {
        let dpi = system_dpi();
        // 现实中不存在低于 96 的桌面缩放，也不该出现离谱值。
        assert!((96..=480).contains(&dpi), "系统 DPI 不合理：{dpi}");
    }

    #[test]
    fn scale_matches_dpi() {
        let dpi = system_dpi();
        let scale = system_scale();
        assert!((scale * BASE_DPI as f32 - dpi as f32).abs() < 0.01);
        assert!(scale >= 1.0);
    }
}
