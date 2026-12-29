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

// ---- 四域目录（2026-12-16 迁移）----
mod app;
mod foundation;
mod folder;
pub mod session;
mod text;

// 旧根路径重导出（保持 `pc_platform::模块` 公开路径不变；`foundation` 为基座域）。
pub use app::lang_files;
pub use app::shell_menu;
pub use foundation::{
    clipboard, clock, config_io, console, crash, diag, disk, dpi, explorer, fs_write, log,
    log_sink, mem, modal, monitors, open, op_fs, picker, recycle, repaint, spawn, std_fs,
    window_rect,
};
/// 路径模块（通用原语 + 本产品目录策略合并导出，保持 `pc_platform::paths::*` 路径不变）。
pub mod paths {
    pub use crate::app::paths::*;
    pub use crate::foundation::paths::*;
}
pub use folder::{exact, file_hash};
pub use session::session_log;
pub use text::{
    backup_policy, file_manager, format, text_load, text_probe, text_read, two_side, SaveBytesFn,
    SaveBytesSink,
};
// 文本比较页页内运行时（原 `session::session`；FND-02 迁回文本域）。
pub use text::page_session;

pub use clock::LocalTime;
pub use log::{AppLog, LogWrite};
pub use log_sink::LogSink;
pub use paths::{atomic_write, data_dir, exe_dir, migrate_legacy_files};
pub use std_fs::StdFileSystem;
pub use op_fs::StandardOpFs;
