//! **文本比较页域**（四域迁移，2026-12-16）：文件模块门面 `FileManager`、文本解码加载、
//! 文本探测、块读、两侧块行取数、格式插件（纯文本与按行重放）。

pub mod backup_policy;
pub mod file_manager;
pub mod format;
/// 文本比较页的页内运行时（原 `session::session`，FND-02 迁回文本域）。
pub mod page_session;
pub mod text_load;
pub mod text_probe;
pub mod text_read;
pub mod two_side;

/// 写盘字节进度回调（`(已处理, 总字节)`）。
pub type SaveBytesFn = dyn Fn(u64, u64) + Send + Sync + 'static;
/// 跨线程传递的进度回调句柄。
pub type SaveBytesSink = std::sync::Arc<SaveBytesFn>;
