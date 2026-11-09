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

/// 界面角色之间的**内置比例**（都以正文字号为 1）。
///
/// 取值就是内置那套 18 / 13 / 24 / 14。用户改「界面字号」时，其余角色按这个比例
/// 一起缩放——不缩放的话，界面上绝大多数文字（几乎全是 `Small`）纹丝不动，
/// 用户看到的就是"有的字变大了、有的字不变"。
const SMALL_RATIO: f32 = 13.0 / 18.0;
const HEADING_RATIO: f32 = 24.0 / 18.0;
const MONO_RATIO: f32 = 14.0 / 18.0;

/// WCAG 2.1 的**相对亮度**。输入 `0xrrggbb`。
#[allow(dead_code)] // 暂时只被测试与 contrast_ratio 用；M6 的配色校验会接进来
fn relative_luminance(c: u32) -> f32 {
    let chan = |shift: u32| {
        let v = ((c >> shift) & 0xff) as f32 / 255.0;
        if v <= 0.039_28 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * chan(16) + 0.7152 * chan(8) + 0.0722 * chan(0)
}

/// 前景对背景的对比度（1.0–21.0）。正文与差异色按 **≥ 4.5:1** 要求（WCAG AA）。
///
/// 这是唯一一处算对比度的地方。**加差异色、改暗色值时先跑一遍它的测试**——
/// 「浅色下好看」不等于「暗色下能读」，而这类问题从代码里看不出来，只能算。
#[allow(dead_code)] // 同上：现在只有测试在调用，界面一侧还不需要算对比度
pub fn contrast_ratio(fg: u32, bg: u32) -> f32 {
    let (a, b) = (relative_luminance(fg), relative_luminance(bg));
    let (hi, lo) = if a >= b { (a, b) } else { (b, a) };
    (hi + 0.05) / (lo + 0.05)
}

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
                0xc8102e, // DiffNewer      5.88:1 对白底
                0x57606a, // DiffOlder      6.39:1
                0x0550ae, // DiffUnique     7.59:1
                0x1f2328, // DiffSpecial    深字压在橙黄底上（10.6:1）
                0x1f2328, // DiffSame       = TextPrimary，同项不用彩色
                0xffcc66, // RowSpecial     橙黄整行底（普通态）
                0xfff278, // RowSpecialSelected 选中态更亮一档
                0xfcfcfd, // RowPlaceholder 无消费者（04-§4.1 起占位格同普通格），键留给 dump 与判据
                0xe7f0f8, // RowCursor      04-§4.1 定稿值 RGB(231,240,248)，整行浅蓝
                0xf8f8f8, // ZebraBand
                0xd8dee4, // GridLine
                0xb0b8c0, // Seam           左右两半中缝
                0x999999, // GuideLine      树的前导虚线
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
                0xff7b72, // DiffNewer      6.6:1 对 #1e1e1e
                0x8b949e, // DiffOlder      5.4:1（对齐定稿 #8B949E）
                0x79c0ff, // DiffUnique     8.6:1
                0xfff3c4, // DiffSpecial    浅字压在暗橙底上（7.2:1）
                0xd4d4d4, // DiffSame       = TextPrimary
                0x664d03, // RowSpecial     暗底上不能照抄浅色的橙黄
                0x8a6604, // RowSpecialSelected 选中态更亮一档（4.7:1 仍在 AA 上）
                0x1a1a1a, // RowPlaceholder 无消费者（同 light：占位格走斑马/白底）
                0x26343e, // RowCursor      暗色等效：比斑马带明显、比选中色弱
                0x232323, // ZebraBand
                0x34343a, // GridLine
                0x4a4a50, // Seam
                0x484f58, // GuideLine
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
    /// 用户那一项是**界面基准字号**，其余界面角色按 `SMALL_RATIO` 等比例跟上
    /// ——见 [`Self::set_ui_size`]。
    pub fn from_settings(s: &Settings) -> Self {
        let mut t = Self::by_name(&s.ui.theme);
        t.set_ui_size(s.ui.font_ui_size as f32);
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

    /// 把「界面字号」落到**所有界面角色**上（按内置比例）。
    ///
    /// 为什么不是"只改正文"：界面上绝大多数文字用的是 `Small`
    /// （选项窗每一行标签、状态栏、树行、按钮、工具栏），
    /// 只改 `Body` 的结果是"有的字变大了、有的字纹丝不动"——
    /// 用户看到的不是"比例不同"，而是**这个设置没生效**。
    ///
    /// 取整到整数：字号档位本身是整数，半像素字号在 125% 缩放下会发虚。
    /// 非法值（NaN / 0 / 负数）直接忽略，保留主题包原值——配置写坏不该让界面排崩。
    pub fn set_ui_size(&mut self, body: f32) {
        if !body.is_finite() || body < 1.0 {
            return;
        }
        self.fonts[FontRole::Body as usize] = body;
        self.fonts[FontRole::Small as usize] = (body * SMALL_RATIO).round();
        self.fonts[FontRole::Heading as usize] = (body * HEADING_RATIO).round();
        self.fonts[FontRole::Mono as usize] = (body * MONO_RATIO).round();
    }

    /// 同上，链式版本。
    pub fn with_ui_size(mut self, body: f32) -> Self {
        self.set_ui_size(body);
        self
    }

    /// 覆盖任意**单个**角色的字号。
    ///
    /// 只给测试与特例用（比如量"行号槽跟 Mono 走"）。真要让界面整体变大变小，
    /// 用 [`Self::with_ui_size`]——单角色覆盖会让界面出现两种字号比例。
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
        assert_eq!(t.color(Role::DiffSpecial), 0x1f2328, "特别差异字色是深字");
        assert_eq!(t.color(Role::RowSpecialSelected), 0xfff278, "橙黄底在 Row* 上");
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
    fn settings_move_every_ui_role_together() {
        // 「界面字号」是**界面基准字号**：小字 / 标题 / 等宽都要跟着走。
        // 只改正文的话，界面上占绝大多数的 Small 文字纹丝不动——那就是用户报的
        // "有的字变大了、有的字一直没变"。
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

    #[test]
    fn ui_size_keeps_the_order_and_the_ratios() {
        // 任何档位下都得保持 Heading > Body > Mono ≈ Small，且全是整数。
        for body in [9.0f32, 12.0, 18.0, 24.0, 32.0] {
            let t = Theme::light().with_ui_size(body);
            let (b, s_, h, m) = (
                t.font_size(FontRole::Body),
                t.font_size(FontRole::Small),
                t.font_size(FontRole::Heading),
                t.font_size(FontRole::Mono),
            );
            assert!(h > b, "标题必须大于正文：{body} → {h} vs {b}");
            assert!(b > s_, "正文必须大于小字：{body} → {b} vs {s_}");
            assert!(b > m, "正文必须大于等宽：{body} → {b} vs {m}");
            for v in [b, s_, h, m] {
                assert_eq!(v.fract(), 0.0, "字号必须是整数，实际 {v}（body={body}）");
                assert!(v >= 6.0, "字号小到看不清了：{v}（body={body}）");
            }
        }
    }

    #[test]
    fn ui_size_ignores_garbage() {
        // 坏值不许把界面排崩：保留主题包原值。
        let t = Theme::light().with_ui_size(f32::NAN);
        assert_eq!(t.font_size(FontRole::Body), 18.0);
        let t = Theme::light().with_ui_size(0.0);
        assert_eq!(t.font_size(FontRole::Small), 13.0);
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
    fn diff_text_meets_aa_on_every_row_background() {
        // 差异色是**信息编码**，按正文标准要求。而且要压在三种底上都成立：
        // 白底、斑马带、独有侧的占位行——只测白底会放过斑马行上的那几行。
        for t in [Theme::light(), Theme::dark()] {
            for text in [
                Role::DiffNewer,
                Role::DiffOlder,
                Role::DiffUnique,
                Role::DiffSame,
                Role::TextPrimary,
                Role::TextSecondary,
            ] {
                for bg in [Role::Surface, Role::ZebraBand, Role::RowPlaceholder] {
                    let c = contrast_ratio(t.color(text), t.color(bg));
                    assert!(
                        c >= 4.5,
                        "{} 压在 {} 上只有 {c:.2}:1（主题 {}）",
                        text.key(),
                        bg.key(),
                        t.name
                    );
                }
            }
        }
    }

    #[test]
    fn special_diff_text_is_readable_on_its_own_row() {
        // 特别差异是"深字 + 橙黄底"的一对。底换了、字不换（或反之）就会读不出来，
        // 而这两件事在两个数组的同一位置，光看代码发现不了。
        for t in [Theme::light(), Theme::dark()] {
            for bg in [Role::RowSpecial, Role::RowSpecialSelected] {
                let c = contrast_ratio(t.color(Role::DiffSpecial), t.color(bg));
                assert!(
                    c >= 4.5,
                    "特别差异字压在 {} 上只有 {c:.2}:1（主题 {}）",
                    bg.key(),
                    t.name
                );
            }
        }
    }

    #[test]
    fn special_row_stands_out_from_zebra_and_gets_brighter_when_selected() {
        // 两件事一起测：
        // 1. 特别差异底必须能从斑马带上"跳出来"（定稿：整行橙黄，盖住斑马纹）；
        // 2. 选中态要比普通态**更亮**——填反了就成了"选中反而暗下去"。
        for t in [Theme::light(), Theme::dark()] {
            let jump = contrast_ratio(t.color(Role::RowSpecial), t.color(Role::ZebraBand));
            assert!(
                jump >= 1.3,
                "特别差异底与斑马带只差 {jump:.2}:1，看不出来（主题 {}）",
                t.name
            );
            let plain = relative_luminance(t.color(Role::RowSpecial));
            let picked = relative_luminance(t.color(Role::RowSpecialSelected));
            assert!(
                picked > plain,
                "选中态的特别差异底必须更亮（主题 {}）：{picked:.3} vs {plain:.3}",
                t.name
            );
        }
    }

    #[test]
    fn dump_covers_every_role() {
        let t = Theme::light();
        assert_eq!(t.dump_roles().len(), Role::COUNT);
        assert_eq!(t.dump_fonts().len(), FontRole::COUNT);
        assert!(t.dump_roles().iter().all(|(_, v)| v.starts_with('#')));
    }
}
