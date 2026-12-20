//! **会话管理域**（四域迁移，2026-12-16）：会话表/规则/存储、操作历史、会话日志归档、
//! 会话交接。`session.rs` 里是 `SessionTable/SessionChange`，从域根重导出保持旧路径。

pub mod handoff;
pub mod log_archive;
pub mod oplog;
pub mod session;
pub mod session_rules;
pub mod session_store;
pub use session::*;
