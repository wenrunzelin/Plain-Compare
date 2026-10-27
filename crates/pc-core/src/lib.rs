//! pc-core · 判定层
//!
//! 比较、排序、会话、配置模型、错误码。三条红线：
//!
//! 1. **不碰框架**：依赖表里没有 gpui，也永远不会有（G-4 由依赖表强制，越界即编译失败）。
//! 2. **不碰 Win32**：系统能力由 `pc-platform` 提供，这里只吃抽象。
//! 3. **不拼用户句子**：错误一律返回 `ErrCode` + 参数，句子由 `pc-ui` 渲染。
//!    理由不是"为了好看"——错误码是文案层与诊断层的共同基础，定一次两处受益。
//!
//! 判定逻辑关进这里，是为了能用纯数据单测覆盖，不必启窗口。

#![forbid(unsafe_code)]

pub mod a11y;
pub mod cancel;
pub mod command;
pub mod config;
pub mod config_service;
pub mod dragdrop;
pub mod dump;
pub mod error;
pub mod icon;
pub mod integration;
pub mod intent;
pub mod lang;
pub mod log_reg;
pub mod prompt;
pub mod session;
pub mod option_spec;
pub mod state;
pub mod theme;
pub mod units;

pub use a11y::{AccessNode, AccessRole, AccessState, AccessTree};
pub use cancel::{CancelToken, TaskOutcome, TaskStatus, DEFAULT_BATCH};
pub use command::{BindingError, CommandId, ModuleKind, SessionId};
pub use config::{ConfigError, ParsedConfig, Settings};
pub use config_service::{ConfigNote, ConfigService};
pub use dragdrop::{DropRecord, DropTargetSpec, DropTargets, PayloadKind};
pub use dump::DumpState;
pub use error::{DiagEvent, ErrCode, Level};
pub use icon::{Icon, IconScale};
pub use integration::{ClipFormat, ClipboardSnapshot, FileSystem};
pub use intent::{Args, Intent, INTENTS};
pub use lang::{LangPack, LoadReport};
pub use log_reg::{
    Actor, EmitOutcome, LogCounters, LogEvent, LogPort, LogRegistry, LogSource,
    RegistrationView,
};
pub use prompt::{PromptButton, PromptKind, PromptRequest, PromptResult};
pub use session::{SessionChange, SessionTable};
pub use option_spec::{OptionSpec, ValueKind};
pub use state::{Rect, StateDoc, StateRepair, ViewState, WindowState};
pub use theme::{FontRole, Role};
pub use units::{LogicalPx, PhysicalPx, ScaleFactor};
