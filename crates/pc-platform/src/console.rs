//! 控制台窗口：GUI 模式下把它藏起来。
//!
//! ## 为什么会有这个模块
//!
//! 这个 exe 是**控制台子系统**（没有 `#![windows_subsystem = "windows"]`）。
//! 从资源管理器双击启动时，Windows 会先给它分配一个控制台窗口——用户看到的是
//! "一个黑窗口 + 一个界面"。自动化截图时它还会盖在界面上（踩过）。
//!
//! 为什么不一刀切改成窗口子系统：`--cli` 要往 stdout 打 JSON、`--mcp` 要读写 stdio，
//! 改成窗口子系统后这两条路的 stdout/stderr 得自己 `AttachConsole` 再接回来，
//! 弄坏的是脚本和 AI 工具正在吃的接口。**藏窗口**只动看得见的那一半。
//!
//! ## 判据：这个控制台是不是"我们自己的"
//!
//! `GetConsoleProcessList` 返回挂在同一个控制台上的进程数：
//!
//! - 返回 **1** = 这个控制台是为了我们新建的（双击、资源管理器、任务计划）→ 可以藏；
//! - 返回 **> 1** = 我们挂在用户已经开着的终端上（`cmd` / PowerShell 里启动）→
//!   **不能藏**，藏了等于把用户自己的终端窗口藏了；
//! - `GetConsoleWindow` 为空 = 根本没有控制台（父进程用 `CREATE_NO_WINDOW` 起的）→ 什么都不做。

use std::ffi::c_void;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetConsoleWindow() -> *mut c_void;
    fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
}

/// `ShowWindow` 的 `SW_HIDE`。
const SW_HIDE: i32 = 0;

/// 如果控制台是**本进程独占**的，就把它藏起来；返回是否真的藏了。
///
/// 只在 GUI / dump 模式启动时调一次。CLI 与 MCP 模式不要调——那是要输出到终端的。
pub fn hide_own_console() -> bool {
    unsafe {
        let hwnd = GetConsoleWindow();
        if hwnd.is_null() {
            return false;
        }
        // 4 个槽只是"够读"，真正的进程数看返回值；返回大于槽数时也是"不止我们一个"。
        let mut buf = [0u32; 4];
        let n = GetConsoleProcessList(buf.as_mut_ptr(), buf.len() as u32);
        if n != 1 {
            return false;
        }
        ShowWindow(hwnd, SW_HIDE);
        true
    }
}
