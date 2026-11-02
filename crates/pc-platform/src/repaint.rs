//! 强制窗口立刻重绘（`InvalidateRect`）。
//!
//! 为什么需要它：自绘界面的"收起浮层"是改内存状态 + 请求下一帧，而**失活窗口**
//! 在某些情况下会推迟出帧（例如另一个窗口刚盖上来）。浮层是画在客户区里的，
//! 迟一帧就等于"菜单还挂在那儿"。这里直接让系统重画客户区，不依赖框架的帧节奏。
//!
//! 幂等且无副作用：拿不到句柄（0）就什么都不做。

#[link(name = "user32")]
unsafe extern "system" {
    fn InvalidateRect(hwnd: isize, rect: *const core::ffi::c_void, erase: i32) -> i32;
}

/// 让这个窗口的客户区立刻重画。`erase = 1` 表示连背景一起擦掉。
pub fn invalidate(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    // SAFETY: 只传一个窗口句柄与空矩形；系统调用本身不持有我们任何指针。
    unsafe {
        InvalidateRect(hwnd, core::ptr::null(), 1);
    }
}
