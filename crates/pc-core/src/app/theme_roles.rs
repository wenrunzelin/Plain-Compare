//! 主题角色的产品配置扩展（`NavRoles::from_settings`）。
//!
//! 基座 `foundation/theme.rs` 只留角色定义与内置默认；这里吃 `Settings`，
//! 避免 foundation 反向依赖应用域的配置模型。

use super::config::Settings;
use crate::foundation::theme::NavRoles;

impl NavRoles {
    /// 从软件配置取出配色角色（控制器页级初始化时调）：目前配置只有主题名
    /// （`ui.theme`），角色映射走内置默认；将来配置能按皮肤/主题改角色时在这里换，
    /// 视图侧一行不用动。
    pub fn from_settings(_s: &Settings) -> Self {
        Self::builtin()
    }
}
