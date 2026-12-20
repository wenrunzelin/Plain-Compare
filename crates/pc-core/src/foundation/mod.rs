//! **基座域 foundation**（2026-12-20 正名；原 `common`）：任何软件都可能需要的通用纯类型与能力——
//! 无障碍、字节、取消、键位字符串机制、拖放、dump、错误、图标、文件系统接口、语言包、
//! 日志登记、消息、提示、主题、单位等。产品规格（命令表/配置模型/选项规格/现场模型）在 `app/`。

pub mod a11y;
pub mod bytes;
pub mod cancel;
pub mod dragdrop;
pub mod dump;
pub mod error;
pub mod icon;
pub mod integration;
pub mod keybinding;
pub mod lang;
pub mod log_reg;
pub mod msg;
pub mod prompt;
pub mod theme;
pub mod units;
