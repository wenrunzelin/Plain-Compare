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

use pc_core::{FontRole, Role};

/// 视图样式快照：主题 + 度量 + 界面/内容字体与字号。
///
/// 配置生效后由 `app` 生成一份，交给各域控制器/门面再分发给本域视图；
/// 视图不自己读配置，模块之间也不互相传全局 `Theme`。
/// 只有**自带样式拷贝**的实体需要这份快照（每帧读 `Shell.theme` 的普通页面不需要）。
#[derive(Clone)]
pub(crate) struct ViewStyle {
    pub(crate) theme: Theme,
    pub(crate) metrics: crate::Metrics,
    pub(crate) ui_family: gpui::SharedString,
    pub(crate) content_family: gpui::SharedString,
    pub(crate) content_size: f32,
}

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

/// 新配色的明暗分组：决定差异色/状态色/行内底怎么取。
///
/// `Light` 用色板里的深色变量（不够 4.5:1 时压暗）；`Dark` 深色底保留亮语义色；
/// `Mid` 是中等亮度底（青玉），色板个别变量压暗会丢色相（head-text 近白），
/// 单独选一组可读的派生色。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Light,
    Mid,
    Dark,
}

/// 一套取自样本 HTML 的 CSS 颜色子集。
///
/// 身份 = 在 `PALETTES` 里的下标（+2 = 内置主题索引），**不存名字**：
/// 显示名在语言包 `theme.builtin.<索引>`，配置里也写那个显示名。
#[derive(Clone, Copy)]
struct Palette {
    tone: Tone,
    bg: u32,
    card: u32,
    head_from: u32,
    head_to: u32,
    text: u32,
    h2: u32,
    link: u32,
    link_hover: u32,
    link_hover_bg: u32,
    border: u32,
    border_focus: u32,
    btn_text: u32,
    /// 差异字色/高亮底走主题色板（2026-12-20）：左独有取 h1-text、右独有取 head-text、
    /// 行内差异底取 h1-tint——之前固定红/绿/浅黄在拿铁/樱粉等浅色主题上不协调。
    h1_text: u32,
    head_text: u32,
    h1_tint: u32,
    visited: u32,
    accent: u32,
    footer: u32,
}

/// 16 套取自 `Hy网址大全 - 配色优化6.html` 的配色（顺序与 HTML 圆点一致）。
///
/// 字段只收界面真正会用到的 CSS 变量；`btn-bg/btn-hover` 是网页实心按钮专用，
/// 本软件按钮是「表面底 + 强调字」，强调色取各主题的 `link`（对比更好），
/// `accent` / `visited` / `shadow` 等网页元素专用变量不进入取值表。
const PALETTES: &[Palette] = &[
    Palette { tone: Tone::Light,
        bg: 0xfaf7f2, card: 0xfffefc, head_from: 0xf2e9db, head_to: 0xece0cb,
        text: 0x3a322b, h2: 0x6c5b42, link: 0x5f4400, link_hover: 0x4e3800,
        link_hover_bg: 0xe2ddcf, border: 0x9e9282, border_focus: 0x997539,
        btn_text: 0xffffff, h1_text: 0x80612f, head_text: 0x5256b1,
        h1_tint: 0xf3ebdd, visited: 0x017ca9, accent: 0x9d692f,
        footer: 0x635d58 },
    Palette { tone: Tone::Light,
        bg: 0xffdbaf, card: 0xfff6ec, head_from: 0xf3cc9e, head_to: 0xeac192,
        text: 0x3b3024, h2: 0x674d31, link: 0x673a00, link_hover: 0x542f00,
        link_hover_bg: 0xe4d4c2, border: 0xa18c76, border_focus: 0x9b6d3d,
        btn_text: 0xffffff, h1_text: 0x7c5831, head_text: 0x724097,
        h1_tint: 0xefddc8, visited: 0x0274b8, accent: 0x6b7547,
        footer: 0x5e4f3e },
    Palette { tone: Tone::Light,
        bg: 0xf4f1ed, card: 0xfdfcfb, head_from: 0xe1ded9, head_to: 0xd4d0ca,
        text: 0x3a3735, h2: 0x54504c, link: 0x5c4400, link_hover: 0x4b3800,
        link_hover_bg: 0xe0dbce, border: 0x969290, border_focus: 0x7f7971,
        btn_text: 0xffffff, h1_text: 0x645f59, head_text: 0x9f3226,
        h1_tint: 0xe3e0de, visited: 0x1773cb, accent: 0x946961,
        footer: 0x5d5b59 },
    Palette { tone: Tone::Light,
        bg: 0xffc7d5, card: 0xfff2f6, head_from: 0xf5b5c6, head_to: 0xeda9bc,
        text: 0x3d2b32, h2: 0x6c3e4d, link: 0x890043, link_hover: 0x700037,
        link_hover_bg: 0xeac6d6, border: 0xa78590, border_focus: 0xbc5173,
        btn_text: 0xffffff, h1_text: 0x993b59, head_text: 0x722b7f,
        h1_tint: 0xf2d2dc, visited: 0x435eef, accent: 0x905d96,
        footer: 0x5a444b },
    Palette { tone: Tone::Light,
        bg: 0xeef6f2, card: 0xfdfffe, head_from: 0xe9dfe2, head_to: 0xe5cfd6,
        text: 0x2b3a34, h2: 0x644d55, link: 0x87004a, link_hover: 0x70003d,
        link_hover_bg: 0xead1df, border: 0x9f9196, border_focus: 0xc6547f,
        btn_text: 0xffffff, h1_text: 0xa93863, head_text: 0x006e48,
        h1_tint: 0xf3dfe6, visited: 0x357b42, accent: 0x4d7f66,
        footer: 0x555f5b },
    Palette { tone: Tone::Light,
        bg: 0xedcfff, card: 0xf9f4ff, head_from: 0xdcbef0, head_to: 0xd0b2e5,
        text: 0x322a3f, h2: 0x514063, link: 0x5d17a8, link_hover: 0x4c1389,
        link_hover_bg: 0xddccef, border: 0x968aa3, border_focus: 0x8968a5,
        btn_text: 0xffffff, h1_text: 0x6c5085, head_text: 0x941154,
        h1_tint: 0xe1d6eb, visited: 0xdb014f, accent: 0xab5373,
        footer: 0x54485f },
    Palette { tone: Tone::Light,
        bg: 0xe5ebf6, card: 0xffffff, head_from: 0xc6d3f4, head_to: 0xb0c2f2,
        text: 0x0a1226, h2: 0x172c6a, link: 0x013faf, link_hover: 0x013492,
        link_hover_bg: 0xd1dcf1, border: 0x7f8bad, border_focus: 0x2f5ce8,
        btn_text: 0xffffff, h1_text: 0x194be4, head_text: 0x682f84,
        h1_tint: 0xd1dbfa, visited: 0xdf1177, accent: 0x9c46c8,
        footer: 0x4c5364 },
    Palette { tone: Tone::Light,
        bg: 0xf2f6f9, card: 0xfdfeff, head_from: 0xd8e7f1, head_to: 0xc6dcec,
        text: 0x26333d, h2: 0x38586f, link: 0x004e6f, link_hover: 0x00405b,
        link_hover_bg: 0xcfdee5, border: 0x8297a5, border_focus: 0x3881b2,
        btn_text: 0xffffff, h1_text: 0x2d688f, head_text: 0x5c4fa9,
        h1_tint: 0xd9e9f4, visited: 0xaa42d3, accent: 0x7a6ca4,
        footer: 0x565f65 },
    Palette { tone: Tone::Light,
        bg: 0xb5efd9, card: 0xe9fbf4, head_from: 0x9edfc9, head_to: 0x8ed3be,
        text: 0x233a33, h2: 0x27584d, link: 0x004e42, link_hover: 0x003f36,
        link_hover_bg: 0xbfdcd4, border: 0x71978d, border_focus: 0x2b8473,
        btn_text: 0xffffff, h1_text: 0x22675a, head_text: 0x7a3387,
        h1_tint: 0xc0e3da, visited: 0xa240d1, accent: 0x936735,
        footer: 0x3e5850 },
    Palette { tone: Tone::Light,
        bg: 0xeef5ec, card: 0xfcfefb, head_from: 0xd2e3d0, head_to: 0xbed7bc,
        text: 0x2b3a2b, h2: 0x365734, link: 0x00550e, link_hover: 0x00460c,
        link_hover_bg: 0xcfe0d0, border: 0x859984, border_focus: 0x488844,
        btn_text: 0xffffff, h1_text: 0x386b35, head_text: 0xa32969,
        h1_tint: 0xd5e5d3, visited: 0x1973ce, accent: 0x9a6a3c,
        footer: 0x555f54 },
    Palette { tone: Tone::Mid,
        bg: 0x6bae8e, card: 0xd9efe4, head_from: 0x49836a, head_to: 0x458468,
        text: 0x000101, h2: 0x10311f, link: 0x004725, link_hover: 0x00371d,
        link_hover_bg: 0xb2d1c2, border: 0x6a8678, border_focus: 0x297c4f,
        btn_text: 0xffffff, h1_text: 0x20613e, head_text: 0xe0fee9,
        h1_tint: 0xb3d9c5, visited: 0x205be6, accent: 0x905d23,
        footer: 0x17261f },
    Palette { tone: Tone::Dark,
        bg: 0x055e4d, card: 0x076958, head_from: 0x116d5b, head_to: 0x197765,
        text: 0xffffff, h2: 0xe0f9f4, link: 0xa5eee0, link_hover: 0xffffff,
        link_hover_bg: 0x1c816f, border: 0x7dbbaf, border_focus: 0x6fe3cd,
        btn_text: 0x101010, h1_text: 0xf6fdfc, head_text: 0x29ffe0,
        h1_tint: 0x197e6c, visited: 0xffd89d, accent: 0xffd089,
        footer: 0xd7e6e3 },
    Palette { tone: Tone::Dark,
        bg: 0x014a50, card: 0x07565c, head_from: 0x0b5861, head_to: 0x13626d,
        text: 0xe8f5fd, h2: 0xb8e6f6, link: 0x7ed4ec, link_hover: 0xd9f2f9,
        link_hover_bg: 0x196d78, border: 0x68a5b1, border_focus: 0x5fc9e8,
        btn_text: 0x101010, h1_text: 0xbde9f5, head_text: 0x35d7ff,
        h1_tint: 0x166a74, visited: 0xffc98a, accent: 0xffc98a,
        footer: 0xb3cdd2 },
    Palette { tone: Tone::Dark,
        bg: 0x003652, card: 0x064160, head_from: 0x0e4365, head_to: 0x184c73,
        text: 0xe8efff, h2: 0xc3d6ff, link: 0x8ab0ff, link_hover: 0xbfd4ff,
        link_hover_bg: 0x1e5680, border: 0x6e93b7, border_focus: 0x7fa8ff,
        btn_text: 0x101010, h1_text: 0xacc7ff, head_text: 0x8aaeff,
        h1_tint: 0x1b537b, visited: 0xffb87a, accent: 0xffb87a,
        footer: 0xa2b8cb },
    Palette { tone: Tone::Dark,
        bg: 0x072145, card: 0x0d2a54, head_from: 0x162f59, head_to: 0x213a68,
        text: 0xe6eafb, h2: 0xc8d1fc, link: 0x8fa2ff, link_hover: 0xb5c1ff,
        link_hover_bg: 0x274276, border: 0x7486b0, border_focus: 0x8fa2ff,
        btn_text: 0x101010, h1_text: 0x9aabff, head_text: 0x8299fc,
        h1_tint: 0x233e71, visited: 0x7fe0d0, accent: 0x7fe0d0,
        footer: 0xa3aec4 },
    Palette { tone: Tone::Dark,
        bg: 0x13102a, card: 0x1b1637, head_from: 0x261f41, head_to: 0x342b52,
        text: 0xe9e5f2, h2: 0xdccbf7, link: 0xc39cff, link_hover: 0xd5b9ff,
        link_hover_bg: 0x3d315f, border: 0x857aa1, border_focus: 0xc39cff,
        btn_text: 0x101010, h1_text: 0xc39cff, head_text: 0xac86e6,
        h1_tint: 0x382d59, visited: 0x6ee7d2, accent: 0x6ee7d2,
        footer: 0xa9a5b6 },
];

/// 按整数百分比把 `b` 混进 `a`（`b_pct` = 0–100）。加 50 做四舍五入，
/// 避免连续混合时一路向下取整越混越偏。
fn mix_hex(a: u32, b: u32, b_pct: u32) -> u32 {
    let (wa, wb) = (100 - b_pct, b_pct);
    let ch = |shift: u32| {
        let x = (a >> shift) & 0xff;
        let y = (b >> shift) & 0xff;
        (((x * wa + y * wb + 50) / 100) & 0xff) << shift
    };
    ch(16) | ch(8) | ch(0)
}

/// 把颜色逐步压暗，直到与 `bg` 的对比度达到 `min`（保留色相）。
///
/// 用于主题色板派生的差异色：色板变量是网页排版用色，个别浅色主题上
/// 对比度略低于 4.5（例如樱粉的 h1-text 只有 4.3:1）；按 10% 一档混黑提够，
/// 色相不变，外观仍是该主题的强调色。
fn ensure_contrast(mut c: u32, bg: u32, min: f32) -> u32 {
    for _ in 0..24 {
        if contrast_ratio(c, bg) >= min {
            return c;
        }
        c = mix_hex(c, 0x000000, 10);
    }
    c
}

/// `#rrggbb` / `rrggbb` -> `0xrrggbb`（颜色主题编辑器解析草稿色用）。
pub fn parse_hex_color(hex: &str) -> Option<u32> {
    let t = hex.trim();
    let h = t.strip_prefix('#').unwrap_or(t);
    if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(h, 16).ok()
}

impl Theme {
    /// 由 CSS 色板展开 36 个角色。
    ///
    /// 直接映射 HTML 变量的角色：表面/次级/浮起层、边框、分隔线、主次文字、
    /// 强调色（取 `link`，比网页实心按钮的 `btn-bg` 在各底色上对比更好）、
    /// 悬停强调、选中底、焦点框、强调底上的文字。
    ///
    /// 由底色派生的角色：禁用字、悬停底、光标行、斑马带、网格线、中缝、树前导虚线
    /// ——这些在 HTML 里没有对应变量，按「同色系淡一档」混合出来，随每套主题统一计算。
    ///
    /// 信息编码色按 `Tone` 取：浅/中亮度主题的差异字色与行内差异底直接由色板变量派生
    /// （左独有=head-text、右独有=h1-text、行内底=h1-tint，青玉用 visited 拉开色相）；
    /// 深色主题保留亮语义色与固定状态色，行内底同样取该主题 h1-tint 并按对比压暗。
    fn from_palette(p: Palette, index: usize) -> Self {
        // 浅色/中等亮度主题的文字差异色与行内高亮底**直接从该主题色板派生**：
        // 左独有/删除 = head-text（色板里与正文色相拉开的标题色），
        // 右独有/新增 = h1-text，行内差异底 = h1-tint。
        // 之前三种角色固定写死（#a4161a/#0f5c2a/#fff3c4），换成拿铁/樱粉/青玉等
        // 浅色主题后左侧大片文字仍是同一抹红、浅黄高亮块也不融，配色不协调（实测）。
        // 深色主题保留原来的浅色语义色（暗底上已成体系、对比也够）。
        let zebra = mix_hex(p.bg, p.text, 4);
        let floor = |c: u32| ensure_contrast(c, zebra, 4.6);
        let (
            diff_newer,
            diff_older,
            diff_unique,
            text_added,
            warn,
            danger,
            success,
            inline_hit,
            nav_changed,
        ) = match p.tone {
            Tone::Light => (
                floor(p.head_text),
                p.footer,
                floor(p.link),
                floor(p.h1_text),
                0xbf8700,
                0xcf222e,
                0x1a7f37,
                p.h1_tint,
                floor(p.head_text),
            ),
            // 青玉的 head-text 是近白的薄荷色，压暗后发灰、丢掉色相；
            // 它用色板里的 visited（蓝）做「较新/左独有」，与绿色系拉得开；
            // 状态色「较旧」用 accent（棕）压暗，避免与黑色正文/深绿独有混在一起。
            Tone::Mid => (
                floor(p.visited),
                floor(p.accent),
                floor(p.link),
                floor(p.h1_text),
                0xbf8700,
                0xcf222e,
                0x1a7f37,
                p.h1_tint,
                floor(p.visited),
            ),
            Tone::Dark => {
                // 深色主题的色板正文/h2 都是近白，原来「较旧= h2、独有 = link」
                // 在松石/午夜等主题上三种字色几乎一样亮，差异根本分不出来（实测）。
                // 改成：较新 = visited（暖橙/青绿）、较旧 = footer（压暗一档）、
                // 独有 = head-text（饱和强调色）、相同 = text。
                // 行内差异底同样取该主题的 h1-tint；个别深色主题（松石/靛青）
                // 原 tint 偏亮，浅色差异字压上去不够 4.5:1，往底色方向压一点
                // 保留色相、把对比提够。其余深色主题直接用原值。
                let mut tint = p.h1_tint;
                for _ in 0..12 {
                    if contrast_ratio(0xffcfc9, tint) >= 4.6
                        && contrast_ratio(0x8ff0a4, tint) >= 4.6
                    {
                        break;
                    }
                    tint = mix_hex(tint, p.bg, 20);
                }
                (
                    p.visited,
                    p.footer,
                    p.head_text,
                    0x8ff0a4,
                    0xd29922,
                    0xf85149,
                    0x3fb950,
                    tint,
                    p.visited,
                )
            }
        };
        let cursor_pct = if p.tone == Tone::Dark { 16 } else { 10 };
        Self {
            name: "",
            builtin: Some(index),
            colors: [
                p.bg,                              // Surface
                p.head_from,                       // SurfaceAlt
                p.card,                            // SurfaceRaised
                p.border,                          // Border
                p.head_to,                         // Divider
                p.text,                            // TextPrimary
                p.h2,                              // TextSecondary
                mix_hex(p.bg, p.text, 45),         // TextDisabled
                p.btn_text,                        // TextOnAccent
                p.link,                            // Accent
                p.link_hover,                      // AccentHover
                p.link_hover_bg,                   // Selection
                mix_hex(p.bg, p.text, 6),          // Hover
                p.border_focus,                    // FocusRing
                diff_newer,                        // DiffNewer
                diff_older,                        // DiffOlder
                diff_unique,                       // DiffUnique
                0x1f2328,                          // DiffSpecial（深字压橙黄底）
                p.text,                            // DiffSame
                0xf1a50f,                          // RowSpecial（橙黄整行底）
                0xffd54f,                          // RowSpecialSelected（选中更亮）
                p.bg,                              // RowPlaceholder（无消费者，与表面同值）
                mix_hex(p.bg, p.link, cursor_pct), // RowCursor
                mix_hex(p.bg, p.text, 4),          // ZebraBand
                mix_hex(p.bg, p.border, 30),       // GridLine
                mix_hex(p.border, p.text, 25),     // Seam
                mix_hex(p.bg, p.text, 35),         // GuideLine
                warn,                              // Warn
                danger,                            // Danger
                success,                           // Success
                text_added,                        // TextAdded
                diff_newer,                        // TextRemoved
                inline_hit,                        // InlineHit
                nav_changed,                       // NavChanged
                diff_unique,                       // NavLeftOnly
                diff_unique,                       // NavRightOnly
            ],
            fonts: [18.0, 13.0, 24.0, 14.0],
        }
    }
}

/// 一套主题取值。
#[derive(Clone, Copy)]
pub struct Theme {
    /// 显示名（内置主题 = 当前语言的名字，自定义主题 = 用户起的名字）。
    /// 写进 `--dump-state` 的断言点；配置里的主题名也是它。
    pub name: &'static str,
    /// 内置主题索引（0 = 浅色基线、1 = 深色基线、2..=17 = 样本配色）；自定义主题为 `None`。
    ///
    /// 这是程序内部的身份：不再拿英文代号（light / warm / …）当键。
    builtin: Option<usize>,
    /// 按 `Role as usize` 索引。顺序见 `Role` 的声明顺序。
    colors: [u32; Role::COUNT],
    /// 按 `FontRole as usize` 索引。
    fonts: [f32; FontRole::COUNT],
}

impl Theme {
    /// 浅色主题。数值取设计规范基线色。
    pub const fn light() -> Self {
        Self {
            name: "",
            builtin: Some(0),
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
                0x1a7f37, // TextAdded      新增行字色（与 Success 同值，语义独立）
                0xc8102e, // TextRemoved    删除行字色（与 DiffNewer 同值，5.88:1）
                0xfff3c4, // InlineHit      行内差异块底（极淡黄，压在字下不抢字色）
                // 导航条色块：**默认与别处同色**（改动=Warn 橙、独有=DiffUnique 蓝），
                // 但角色独立——用户想只改导航条时不用连累文件夹页。
                0xbf8700, // NavChanged     = Warn
                0x0550ae, // NavLeftOnly    = DiffUnique
                0x0550ae, // NavRightOnly   = DiffUnique
            ],
            fonts: [18.0, 13.0, 24.0, 14.0],
        }
    }

    /// 深色主题。
    pub const fn dark() -> Self {
        Self {
            name: "",
            builtin: Some(1),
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
                0x3fb950, // TextAdded      新增行（暗底上略亮一档）
                0xff7b72, // TextRemoved    删除行
                0x433709, // InlineHit      行内差异块底（深琥珀，压在字下；暗到让新增绿字也能过 4.5:1）
                // 导航条色块（暗底）：默认同上，角色独立。
                0xd29922, // NavChanged     = Warn
                0x79c0ff, // NavLeftOnly    = DiffUnique
                0x79c0ff, // NavRightOnly   = DiffUnique
            ],
            fonts: [18.0, 13.0, 24.0, 14.0],
        }
    }

    /// 按内置索引取主题包（0 = 浅色基线、1 = 深色基线、2..=17 = 16 套样本配色）。
    ///
    /// 越界索引退回浅色——**不报错**：配置写错了不该让程序打不开，
    /// 这与"配置损坏退回默认"是同一套态度。
    pub fn builtin(index: usize) -> Self {
        match index {
            0 => Self::light(),
            1 => Self::dark(),
            n => match n.checked_sub(2).and_then(|i| PALETTES.get(i)) {
                Some(p) => Self::from_palette(*p, n),
                None => Self::light(),
            },
        }
    }

    /// 内置主题索引；自定义主题返回 `None`。
    pub fn builtin_index(&self) -> Option<usize> {
        self.builtin
    }

    /// 换显示名（保留内置索引）。
    pub fn set_name(mut self, name: &'static str) -> Self {
        self.name = name;
        self
    }

    /// 标成自定义主题：设名字并清掉内置索引（自定义主题按名字识别，索引为空）。
    pub fn as_custom(mut self, name: &'static str) -> Self {
        self.name = name;
        self.builtin = None;
        self
    }

    /// 覆盖单个角色色（用户主题覆盖 / 自定义主题）. 未知角色由调用方先过滤。
    pub fn with_role_color(mut self, role: Role, color: u32) -> Self {
        self.colors[role as usize] = color;
        self
    }

    /// 全部角色的 `#rrggbb` 表（角色键 -> 小写色值）。
    ///
    /// 颜色主题编辑器用它把当前主题存成自定义主题或计算"改了哪些角色"。
    pub fn role_hex_map(&self) -> std::collections::BTreeMap<String, String> {
        Role::ALL
            .iter()
            .map(|r| (r.key().to_string(), format!("#{:06x}", self.color(*r))))
            .collect()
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

    /// 在浅色 / 深色两套基线之间切换。字号覆盖由调用方重新贴回去。
    pub fn toggled(&self) -> Self {
        if self.builtin == Some(1) {
            Self::light()
        } else {
            Self::dark()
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

    /// 全部内置主题（浅/深 + 16 套样本配色），下标即内置索引。
    fn all_builtin_themes() -> Vec<Theme> {
        (0..pc_core::option_spec::BUILTIN_THEME_COUNT)
            .map(Theme::builtin)
            .collect()
    }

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
    fn out_of_range_builtin_index_falls_back_to_light() {
        assert_eq!(Theme::builtin(999).builtin_index(), Some(0));
        assert_eq!(Theme::builtin(0).builtin_index(), Some(0));
        assert_eq!(Theme::builtin(1).builtin_index(), Some(1));
        assert_eq!(Theme::builtin(2).builtin_index(), Some(2));
    }

    #[test]
    fn every_builtin_index_resolves_to_its_own_palette() {
        assert_eq!(PALETTES.len(), 16, "样本配色 16 套");
        assert_eq!(
            pc_core::option_spec::BUILTIN_THEME_COUNT,
            2 + PALETTES.len(),
            "内置主题 = 浅/深基线 + 16 套样本配色"
        );
        for idx in 0..pc_core::option_spec::BUILTIN_THEME_COUNT {
            let t = Theme::builtin(idx);
            assert_eq!(t.builtin_index(), Some(idx), "索引 {idx} 必须解析成同索引主题");
            assert_eq!(t.dump_roles().len(), Role::COUNT, "索引 {idx} 角色没填满");
        }
        // 新主题不能悄悄退化成浅色或彼此串色。
        let mut seen: Vec<u32> = (0..pc_core::option_spec::BUILTIN_THEME_COUNT)
            .map(|i| Theme::builtin(i).color(Role::Surface))
            .collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), pc_core::option_spec::BUILTIN_THEME_COUNT, "主题表面色必须互不相同");
    }

    #[test]
    fn toggled_flips_between_two_themes() {
        assert_eq!(Theme::light().toggled().builtin_index(), Some(1));
        assert_eq!(Theme::dark().toggled().builtin_index(), Some(0));
    }

    #[test]
    fn diff_text_meets_aa_on_every_row_background() {
        // 差异色是**信息编码**，按正文标准要求。而且要压在三种底上都成立：
        // 白底、斑马带、独有侧的占位行——只测白底会放过斑马行上的那几行。
        for t in all_builtin_themes() {
            for text in [
                Role::DiffNewer,
                Role::DiffOlder,
                Role::DiffUnique,
                Role::DiffSame,
                Role::TextAdded,
                Role::TextRemoved,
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
                        t.builtin_index().unwrap_or(999)
                    );
                }
            }
        }
    }

    #[test]
    fn special_diff_text_is_readable_on_its_own_row() {
        // 特别差异是"深字 + 橙黄底"的一对。底换了、字不换（或反之）就会读不出来，
        // 而这两件事在两个数组的同一位置，光看代码发现不了。
        for t in all_builtin_themes() {
            for bg in [Role::RowSpecial, Role::RowSpecialSelected] {
                let c = contrast_ratio(t.color(Role::DiffSpecial), t.color(bg));
                assert!(
                    c >= 4.5,
                    "特别差异字压在 {} 上只有 {c:.2}:1（主题 {}）",
                    bg.key(),
                    t.builtin_index().unwrap_or(999)
                );
            }
        }
    }

    #[test]
    fn special_row_stands_out_from_zebra_and_gets_brighter_when_selected() {
        // 两件事一起测：
        // 1. 特别差异底必须能从斑马带上"跳出来"（定稿：整行橙黄，盖住斑马纹）；
        // 2. 选中态要比普通态**更亮**——填反了就成了"选中反而暗下去"。
        for t in all_builtin_themes() {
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
    fn inline_hit_keeps_its_text_readable_in_every_theme() {
        // 行内差异底换成各主题的 h1-tint 之后，压在上面的字（普通字 / 新增 / 删除）
        // 仍要过 AA——浅色主题 tint 比底更亮、深色主题 tint 比底更暗，方向不同但算法同一份。
        for t in all_builtin_themes() {
            for fg in [Role::TextPrimary, Role::TextAdded, Role::TextRemoved] {
                let c = contrast_ratio(t.color(fg), t.color(Role::InlineHit));
                assert!(
                    c >= 4.5,
                    "{} 压在 InlineHit 上只有 {c:.2}:1（主题 {}）",
                    fg.key(),
                    t.builtin_index().unwrap_or(999)
                );
            }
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
