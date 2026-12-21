//! Plain Compare 的 Windows 资源管理器右键菜单扩展。
//!
//! 独立 crate（不并入主 workspace）：释放配置保持 `panic = "unwind"`，
//! 以便所有 COM 入口用 `catch_unwind` 把 panic 拦在 Explorer 之外。
//!
//! 一个 DLL 装两套 COM 实现，由 `DllGetClassObject` 按 CLSID 分派，
//! 注册层按当前系统只挂其中一套：
//! - **Windows 10**（build < 22000）：`IShellExtInit` + `IContextMenu`，
//!   挂 `*` 与 `Directory` 的 `shellex\ContextMenuHandlers`。
//! - **Windows 11**（build >= 22000）：`IExplorerCommand` ×3，挂
//!   `*` 与 `Directory` 的 `shell\<动词>` 下的 `ExplorerCommandHandler`，
//!   出现在「显示更多选项」/`Shift+F10` 的经典菜单里。
//!
//! 两者都按当前用户写在 HKCU，不依赖 MSIX 包身份或签名证书，不进 Win11 一级菜单。

pub mod model;

#[cfg(windows)]
mod common;
#[cfg(windows)]
mod com;
#[cfg(windows)]
mod dll;
#[cfg(windows)]
mod explorer_command;
#[cfg(windows)]
mod registry;

#[cfg(windows)]
pub use common::{CLSID_COMPARE, CLSID_CONTEXT_MENU, CLSID_SET_LEFT, CLSID_WITH_LEFT};
