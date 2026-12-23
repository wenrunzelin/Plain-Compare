//! **基座域 foundation**（2026-12-20 正名；原 `common`）：任何软件都可能需要的表现/组件/服务接线——
//! 通用控件（按钮/输入框/表单基础件/对话框面板/滚动与面板几何）、主题与度量、i18n、提示基座、
//! 第一站快捷键泛型机制、诊断输出。产品规格、主壳与异步快照编排在 `app/`。

pub(crate) mod button;
pub(crate) mod dialog_keys;
pub(crate) mod form;
pub(crate) mod i18n;
pub(crate) mod input;
pub(crate) mod metrics;
pub(crate) mod pane;
pub(crate) mod progress;
pub(crate) mod prompt_dialog;
pub(crate) mod scroll;
pub(crate) mod shortcuts;
pub(crate) mod theme;
pub(crate) mod trace;
