//! 主题与产品配置的接线（从 `foundation/theme.rs` 拆出，2026-12-20）。
//!
//! 基座 `foundation/theme.rs` 只留颜色/字号角色与内置主题包；这里吃 `Settings`，
//! 避免 foundation 反向依赖应用域的配置模型。

use pc_core::Settings;

use crate::foundation::theme::Theme;

impl Theme {
    /// 由配置建主题。
    ///
    /// 优先级：用户覆盖（`config.toml` 的字号）> 主题包 > 内置默认。
    /// 用户那一项是**界面基准字号**，其余界面角色按 `SMALL_RATIO` 等比例跟上
    /// ——见 [`Theme::set_ui_size`]。
    pub fn from_settings(s: &Settings) -> Self {
        let mut t = Self::by_name(&s.ui.theme);
        t.set_ui_size(s.ui.font_ui_size as f32);
        t
    }
}

#[cfg(test)]
mod tests {
    use crate::foundation::theme::Theme;
    use pc_core::{FontRole, Settings};

    #[test]
    fn settings_move_every_ui_role_together() {
        // 「界面字号」是**界面基准字号**：小字 / 标题 / 等宽都要跟着走。
        let mut s = Settings::default();
        s.ui.font_ui_size = 26.0;
        let t = Theme::from_settings(&s);
        assert_eq!(t.font_size(FontRole::Body), 26.0);
        assert_eq!(t.font_size(FontRole::Small), 19.0, "13/18 × 26 = 18.8 → 19");
        assert_eq!(t.font_size(FontRole::Heading), 35.0, "24/18 × 26 = 34.7 → 35");
        assert_eq!(t.font_size(FontRole::Mono), 20.0, "14/18 × 26 = 20.2 → 20");
    }

    #[test]
    fn default_ui_size_reproduces_the_builtin_table() {
        // 默认 18 必须原样还原内置那套，否则一启动就跟设计稿对不上。
        let t = Theme::from_settings(&Settings::default());
        assert_eq!(t.font_size(FontRole::Body), 18.0);
        assert_eq!(t.font_size(FontRole::Small), 13.0);
        assert_eq!(t.font_size(FontRole::Heading), 24.0);
        assert_eq!(t.font_size(FontRole::Mono), 14.0);
    }
}
