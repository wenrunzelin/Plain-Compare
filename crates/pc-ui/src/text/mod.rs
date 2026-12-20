//! **文本比较页域**（四域迁移，2026-12-16）：文本页壳层（打开装配/心跳/重载/保存/查找分派/
//! 工具栏/状态栏/诊断/dump）与 `view/`（视图门面 `ViewManager`、`TextPage`、gpui 薄适配）。

pub(crate) mod async_io;
pub(crate) mod diag;
pub(crate) mod dump;
pub(crate) mod entry;
pub(crate) mod event;
pub(crate) mod page_ops;
pub(crate) mod save;
pub(crate) mod shell;
pub(crate) mod shell_state;
pub(crate) mod state;
pub(crate) mod status;
pub(crate) mod text_wrap;
pub(crate) mod toolbar;
/// 文本视图（显示/编辑器/查找/导航/单行框/刷新/页面装配/gpui 适配）。
pub(crate) mod view;
