//! **应用域 app**（2026-12-20 拆分）：本比较软件的产品规格与模型——
//! 命令表、配置模型/服务、选项规格、CLI/MCP 能力表、程序现场模型。
//!
//! 只依赖 `foundation/` 的通用机制，不含文件夹/会话/文本业务规则。

pub mod command;
pub mod config;
pub mod config_service;
pub mod intent;
pub mod option_spec;
pub mod state;
pub mod theme_roles;
