//! 主题取值表。
//!
//! 这是全工程**唯一允许出现具体色值与字号的地方**（护栏 G-1 / G-2 对本文件豁免）。
//! 其余视图一律 `theme.color(Role::X)` / `theme.font_size(FontRole::X)`，不许内联。
//!
//! 三层取值（见 `docs/CONVENTIONS.md`）：**用户覆盖 > 主题包 > 内置默认**。
//! 代码永远只写 `Role`，三层怎么变都不影响调用方——这就是「加一套皮肤 = 加一份取值表」。
//!
//! ⚠ 数组下标必须与 `pc_core::Role` 的 discriminant 一致。
//! 顺序错了会**静默串色**（斑马带画成边框色），而编译器和类型系统都拦不住，
//! 所以下面有专门的测试盯首尾两个位置。

use pc_core::{FontRole, Role, Settings};

/// 一套主题取值。
#[derive(Clone, Copy)]
pub struct Theme {
    /// 主题名。写进 `config.toml` 的 `[ui] theme`，也是 `--dump-state` 的断言点。
    pub name: &'static str,
    /// 按 `Role as usize` 索引。顺序见 `Role` 的声明顺序。
    colors: [u32; Role::COUNT],
    /// 按 `FontRole as usize` 索引。
    fonts: [f32; FontRole::COUNT],
}

impl Theme {
    /// 浅色主题。数值取设计规范基线色。
    pub const fn light() -> Self {
        Self {
            name: "light",
            colors: [
                0xffffff, // Surface
                0xf6f8fa, // SurfaceAlt
                0xffffff, // SurfaceRaised
                0xd0d7de, // Border
                0xeaeef2, // Divider
                0x1f2328, // TextPrimary
                0x57606a, // TextSecondary
                0x8c959f, // TextDisabled
                0xffffff, // TextOnAccent
                0x0550ae, // Accent
                0x0969da, // AccentHover
                0xd5eaf7, // Selection
                0xf3f4f6, // Hover
                0x0969da, // FocusRing
                0xc8102e, // DiffNewer
                0x57606a, // DiffOlder
                0x0550ae, // DiffUnique
                0xfff278, // DiffSpecial
                0x1f883d, // DiffSame
                0xf8f8f8, // ZebraBand
                0xd8dee4, // GridLine
                0xbf8700, // Warn
                0xcf222e, // Danger
                0x1a7f37, // Success
            ],
            fonts: [18.0, 13.0, 24.0, 14.0],
        }
    }

    /// 深色主题。
    pub const fn dark() -> Self {
        Self {
            name: "dark",
            colors: [
                0x1e1e1e, // Surface
                0x252526, // SurfaceAlt
                0x2d2d30, // SurfaceRaised
                0x3e3e42, // Border
                0x333337, // Divider
                0xd4d4d4, // TextPrimary
                0x9da5b0, // TextSecondary
                0x6e7681, // TextDisabled
                0xffffff, // TextOnAccent
                0x58a6ff, // Accent
                0x79c0ff, // AccentHover
                0x264f78, // Selection
                0x2a2d2e, // Hover
                0x58a6ff, // FocusRing
                0xff7b72, // DiffNewer
                0x9da5b0, // DiffOlder
                0x79c0ff, // DiffUnique
                0x9e6a03, // DiffSpecial
                0x3fb950, // DiffSame
                0x232323, // ZebraBand
                0x34343a, // GridLine
                0xd29922, // Warn
                0xf85149, // Danger
                0x3fb950, // Success
            ],
            fonts: [18.0, 13.0, 24.0, 14.0],
        }
    }

    /// 按名字取主题包。不认识的名字退回浅色——**不报错**：
    /// 配置写错了不该让程序打不开，这与"配置损坏退回默认"是同一套态度。
    pub fn by_name(name: &str) -> Self {
        match name {
            "dark" => Self::dark(),
            _ => Self::light(),
        }
    }

    /// 由配置建主题。
    ///
    /// 优先级：用户覆盖（`config.toml` 的字号）> 主题包 > 内置默认。
    /// 所以先取主题包，再用配置里的字号覆盖 `Body`。
    pub fn from_settings(s: &Settings) -> Self {
        let mut t = Self::by_name(&s.ui.theme);
        t.fonts[FontRole::Body as usize] = s.ui.font_ui_size as f32;
        t
    }

    /// 取色。这是全工程唯一的取色入口。
    pub fn color(&self, role: Role) -> u32 {
        self.colors[role as usize]
    }

    /// 取字号。这是全工程唯一的字号入口。
    pub fn font_size(&self, role: FontRole) -> f32 {
        self.fonts[role as usize]
    }

    /// 覆盖正文字号（配置里的 `font_ui_size`）。
    pub fn with_body_size(self, size: f32) -> Self {
        self.with_font_size(FontRole::Body, size)
    }

    /// 覆盖任意角色的字号。
    pub fn with_font_size(mut self, role: FontRole, size: f32) -> Self {
        self.fonts[role as usize] = size;
        self
    }

    /// 切到另一套主题。字号覆盖由调用方重新贴回去。
    pub fn toggled(&self) -> Self {
        match self.name {
            "light" => Self::dark(),
            _ => Self::light(),
        }
    }

    /// 全部角色的解析值，供 `--dump-state` 断言。
    ///
    /// 出成 `#rrggbb` 而不是内部整数：断言脚本不该关心底层是 u32 还是 RGBA。
    pub fn dump_roles(&self) -> Vec<(&'static str, String)> {
        Role::ALL
            .iter()
            .map(|r| (r.key(), format!("#{:06x}", self.color(*r))))
            .collect()
    }

    /// 全部字号的解析值。
    pub fn dump_fonts(&self) -> Vec<(&'static str, f32)> {
        FontRole::ALL
            .iter()
            .map(|r| (r.key(), self.font_size(*r)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_is_wired_to_the_right_slots() {
        // 首、中、尾三处定位整体错位。中间漏一两个值不致命，整体错位是灾难。
        let t = Theme::light();
        assert_eq!(t.color(Role::Surface), 0xffffff);
        assert_eq!(t.color(Role::TextPrimary), 0x1f2328);
        assert_eq!(t.color(Role::DiffSpecial), 0xfff278);
        assert_eq!(t.color(Role::Success), 0x1a7f37);
    }

    #[test]
    fn dark_is_wired_to_the_right_slots() {
        let t = Theme::dark();
        assert_eq!(t.color(Role::Surface), 0x1e1e1e);
        assert_eq!(t.color(Role::TextPrimary), 0xd4d4d4);
        assert_eq!(t.color(Role::Success), 0x3fb950);
    }

    #[test]
    fn every_role_resolves_and_differs_between_themes() {
        // 除 TextOnAccent（两套都是白字压强调色底）外，深浅两套应当处处不同。
        // 若某个角色在两套里同值，多半是漏改了一行。
        let (l, d) = (Theme::light(), Theme::dark());
        for r in Role::ALL {
            let _ = l.color(r); // 不能 panic
            if r == Role::TextOnAccent {
                continue;
            }
            assert_ne!(
                l.color(r),
                d.color(r),
                "角色 {} 在深浅两套里同值，可能漏改",
                r.key()
            );
        }
    }

    #[test]
    fn font_roles_are_wired() {
        let t = Theme::light();
        assert_eq!(t.font_size(FontRole::Body), 18.0);
        assert_eq!(t.font_size(FontRole::Small), 13.0);
        assert_eq!(t.font_size(FontRole::Heading), 24.0);
        assert_eq!(t.font_size(FontRole::Mono), 14.0);
    }

    #[test]
    fn settings_override_body_size_only() {
        let mut s = Settings::default();
        s.ui.font_ui_size = 26.0;
        let t = Theme::from_settings(&s);
        assert_eq!(t.font_size(FontRole::Body), 26.0);
        assert_eq!(t.font_size(FontRole::Small), 13.0, "不该动别的字号");
    }

    #[test]
    fn unknown_theme_name_falls_back_to_light() {
        assert_eq!(Theme::by_name("nonsense").name, "light");
        assert_eq!(Theme::by_name("dark").name, "dark");
    }

    #[test]
    fn toggled_flips_between_two_themes() {
        assert_eq!(Theme::light().toggled().name, "dark");
        assert_eq!(Theme::dark().toggled().name, "light");
    }

    #[test]
    fn dump_covers_every_role() {
        let t = Theme::light();
        assert_eq!(t.dump_roles().len(), Role::COUNT);
        assert_eq!(t.dump_fonts().len(), FontRole::COUNT);
        assert!(t.dump_roles().iter().all(|(_, v)| v.starts_with('#')));
    }
}
