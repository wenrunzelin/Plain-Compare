//! **会话管理域**（四域迁移，2026-12-16；FND-02 校正）：
//! 这里只剩会话管理自己的落盘——删除会话的操作日志归档（`session_log`）。
//!
//! 文本比较页的页内运行时 `PageSession` 不是会话管理（2026-12-20 移出）：
//! 归 `pc_platform::text::page_session`（公共路径 `pc_platform::page_session`）。

pub mod session_log;
