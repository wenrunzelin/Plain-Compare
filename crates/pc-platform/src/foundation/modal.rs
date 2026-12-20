//! 系统级模态：让一个窗口成为另一个窗口的**模态子窗**（Win32）。
//!
//! ## 模态在 Windows 上是两件事
//!
//! 1. 子窗归主窗**所有**（`GWLP_HWNDPARENT`）——z 序恒在主窗之上，主窗最小化时它跟着走，
//!    任务栏里不单独占一格；
//! 2. 主窗被 `EnableWindow(FALSE)` **禁用**——系统不再给它派发鼠标、键盘、焦点。
//!
//! 第二件才是"模态"的实质。做了它，应用层就**不需要**自己盖遮挡层、
//! 也不需要拦快捷键：输入根本到不了主窗。反过来，只盖遮罩不禁用窗口，
//! 就是"看起来不能点、其实什么都能做"——那是最难查的一类假象。
//!
//! ## 解除必须可靠
//!
//! 主窗一旦被禁用而忘了恢复，整个程序看起来"死掉"：不响应点击、不响应键盘，
//! 而进程还活着、日志还在写。所以调用方要在**所有**关闭路径上收口到一处
//! （这里选的是 `on_window_closed`，它是进程级回调，任何窗口关闭都会走到）。
//! [`release`] 做成幂等的，重复调用无害——比"精确配平"可靠。

#[link(name = "user32")]
unsafe extern "system" {
    fn SetWindowLongPtrW(hwnd: isize, index: i32, value: isize) -> isize;
    fn EnableWindow(hwnd: isize, enable: i32) -> i32;
}

/// `GWLP_HWNDPARENT`（WinUser.h）。设它 = 建立 owner 关系。
const GWLP_HWNDPARENT: i32 = -8;

/// 把 `child` 变成 `owner` 的模态子窗。
///
/// 两个句柄任意一个为 0（拿不到）就什么都不做——宁可不模态，
/// 也不能因为一次失败把主窗永久禁用。
pub fn attach(owner: isize, child: isize) {
    if owner == 0 || child == 0 {
        return;
    }
    unsafe {
        SetWindowLongPtrW(child, GWLP_HWNDPARENT, owner);
        EnableWindow(owner, 0);
    }
}

/// 解除模态：重新启用 owner。**幂等**。
pub fn release(owner: isize) {
    if owner == 0 {
        return;
    }
    unsafe {
        EnableWindow(owner, 1);
    }
}

/// 一个系统消息框（没有主窗时用）。
///
/// 为什么需要它：从资源管理器右键拉起的实例**没有控制台**——
/// `eprintln!` 写了也没人看见，用户看到的只有"点了没反应"。
/// 而失败原因（左侧失效、注册表写不进去）恰恰必须当面说。
///
/// 用系统自己那个框而不是开一个 gpui 窗：这时候还没建主窗，
/// 为一句"左侧没了"先把整个应用拉起来，比问题本身更打扰。
pub fn message_box(title: &str, body: &str) {
    use windows::core::PCWSTR;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING, MB_OK};

    let w = |s: &str| -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    };
    let (t, b) = (w(title), w(body));
    // SAFETY: 两个字符串都以 NUL 结尾且活到调用返回；`None` = 不指定属主窗口。
    unsafe {
        MessageBoxW(None, PCWSTR(b.as_ptr()), PCWSTR(t.as_ptr()), MB_OK | MB_ICONWARNING);
    }
}
