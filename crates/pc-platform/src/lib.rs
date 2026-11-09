//! pc-platform · IO 层
//!
//! 文件系统、路径、日志、回收站、持久化落盘。两条纪律：
//!
//! 1. **只给字节与布尔**：判据留在 `pc-core` 的纯函数里。这样"枚举失败""复制中途取消"
//!    "同卷还是异卷"这类场景能用假实现构造，不必碰真磁盘。
//! 2. **策略不从这里泄漏**：平台层提供能力，不决定删谁、不判能不能覆盖。
//!    `CopyFile` 取消时删掉半成品，但"原目标会不会丢"由 core 的备份策略保证。
//!
//! 本 crate 会包 Win32 调用，是全工程唯一允许 `unsafe` 的层；
//! `unsafe` 必须就近写明"为什么这里安全"，不接受整块 `unsafe fn` 包一片逻辑。

pub mod clipboard;
pub mod session_log;
pub mod shell_menu;
pub mod exact;
pub mod explorer;
pub mod console;
pub mod disk;
pub mod file_hash;
pub mod fs_write;
pub mod clock;
pub mod config_io;
pub mod crash;
pub mod dpi;
pub mod log;
pub mod log_sink;
pub mod modal;
pub mod monitors;
pub mod op_fs;
pub mod paths;
pub mod repaint;
pub mod window_rect;
pub mod picker;
pub mod recycle;
pub mod spawn;
pub mod text_probe;
pub mod std_fs;

pub use clock::LocalTime;
pub use log::{AppLog, LogWrite};
pub use log_sink::LogSink;
pub use paths::{atomic_write, data_dir, exe_dir, migrate_legacy_files};
pub use std_fs::StdFileSystem;
pub use op_fs::StandardOpFs;
