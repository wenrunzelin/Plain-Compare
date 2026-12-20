//! **应用域 app**（2026-12-20 拆分）：本比较软件的产品规格与主壳——
//! 命令表/选项窗/菜单栏/配置宿主/页面枚举/地址栏/状态栏/心跳槽/自检/异步快照/绘制，
//! 以及 run/shell_* 的装配、路由与生命周期。
//!
//! 纯规格（`option_view`/`commands`/`page`/`config_host`）只依赖 `foundation/`；
//! 主壳装配（`run`/`shell_*`/`menu_bar`/`address` 等）协调业务域。`foundation/` 不反向依赖本域。

pub mod option_view;
pub(crate) mod address;
pub(crate) mod async_dump;
pub(crate) mod async_state;
pub(crate) mod commands;
pub(crate) mod config_host;
pub(crate) mod empty_page;
pub(crate) mod heartbeat;
pub(crate) mod menu_bar;
pub(crate) mod options_window;
pub(crate) mod page;
pub(crate) mod page_view;
pub(crate) mod paint;
pub(crate) mod progress;
pub(crate) mod run;
pub(crate) mod self_test;
pub(crate) mod shell_boot;
pub(crate) mod shell_cmd;
pub(crate) mod shell_dump;
pub(crate) mod shell_glue;
pub(crate) mod shell_ops;
pub(crate) mod shell_prompt;
pub(crate) mod shell_render;
pub(crate) mod shell_shortcuts;
pub(crate) mod status;
pub(crate) mod theme_roles;
