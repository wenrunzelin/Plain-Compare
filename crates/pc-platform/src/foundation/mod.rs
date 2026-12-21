//! **基座域 foundation**（2026-12-20 正名；原 `common`）：任何软件都可能需要的平台适配——剪贴板/时钟/配置 IO/控制台/
//! 崩溃/诊断/磁盘/DPI/资源管理器/写盘/日志/内存/模态窗/显示器/文件操作/路径/选择器/回收站/
//! 重绘/系统菜单/进程/标准文件系统/窗口矩形）。

pub mod clipboard;
pub mod clock;
pub mod config_io;
pub mod console;
pub mod crash;
pub mod diag;
pub mod disk;
pub mod dpi;
pub mod explorer;
pub mod fs_write;
pub mod log;
pub mod log_sink;
pub mod mem;
pub mod modal;
pub mod monitors;
pub mod open;
pub mod op_fs;
pub mod paths;
pub mod picker;
pub mod recycle;
pub mod repaint;
pub mod spawn;
pub mod std_fs;
pub mod window_rect;
