//! 窗口矩形，以及"把对话框摆在主窗正中"。
//!
//! 为什么需要它：对话框原先给的是**屏幕坐标常量**（`point(260, 180)`）。
//! 主窗在屏幕右下角、或者换了显示器时，提示就飘在离主窗很远的地方——
//! 搭档的描述很准：「感觉是在开启另一个软件」（2026-11-08）。
//!
//! 这里只决定**初始位置**：窗口照旧是带系统标题栏的普通窗口，**用户能拖**。
//! 居中只是"第一次出现在视线里该在的地方"，不是把窗口钉死。

#[repr(C)]
#[derive(Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetWindowRect(hwnd: isize, out: *mut Rect) -> i32;
}

/// 窗口矩形（屏幕**物理**像素）：`(left, top, width, height)`。
///
/// 拿不到（句柄为 0 / 窗口已销毁）返回 `None`——调用方退回到默认位置，
/// 不能因为一次取矩形失败就不开对话框。
pub fn window_rect(hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    if hwnd == 0 {
        return None;
    }
    let mut r = Rect::default();
    let ok = unsafe { GetWindowRect(hwnd, &mut r) };
    if ok == 0 {
        return None;
    }
    let w = r.right - r.left;
    let h = r.bottom - r.top;
    if w <= 0 || h <= 0 {
        return None;
    }
    Some((r.left, r.top, w, h))
}

/// 把 `w × h`（**逻辑**像素）的对话框放在 `owner` 的正中，返回左上角（逻辑像素）。
///
/// 物理 → 逻辑走 `dpi::system_scale`：`GetWindowRect` 给的是物理像素，
/// 而 gpui 的 `WindowBounds` 收逻辑像素；不换算的话，150% 缩放下会偏到右下角去。
pub fn center_in_owner(owner: isize, w: f32, h: f32) -> Option<(f32, f32)> {
    let (left, top, ow, oh) = window_rect(owner)?;
    let scale = crate::dpi::system_scale().max(0.1);
    let left = left as f32 / scale;
    let top = top as f32 / scale;
    let ow = ow as f32 / scale;
    let oh = oh as f32 / scale;
    Some((left + (ow - w) / 2.0, top + (oh - h) / 2.0))
}
