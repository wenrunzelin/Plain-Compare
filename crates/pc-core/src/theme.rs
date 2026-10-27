//! 视觉语义角色。
//!
//! 这里只有「有哪些角色」，**没有任何色值**——色值在 `pc-ui` 的取值表里。
//! 分层理由（见 `docs/CONVENTIONS.md` · 分层）：core 定义「用在哪」，ui 决定「长什么样」。
//! 这样加一套皮肤 = 加一份取值表，业务代码改 0 处。
//!
//! 旧栈的反面证据：令牌做了 54 个字段，渲染层消费者 **0 个**。
//! 不是令牌没用，是「用在哪」和「长什么样」混在一起，结果两边都没落地。

/// 颜色角色。按**用途**命名，不按颜色命名。
///
/// ⚠ 名字里不许出现具体颜色（`LightGray` / `Blue`）。一旦名字绑死颜色，
/// 暗色与高对比度就做不成——同一个用途在深色下可能是浅灰、在高对比度下可能是纯白。
///
/// 数量控制在 24 个：旧栈 54 个字段的使用率是 7%（4/54），过细等于没人用。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Role {
    // ---- 容器 ----
    /// 窗口主背景
    Surface = 0,
    /// 次级背景（面板、工具条）
    SurfaceAlt,
    /// 浮起层（对话框、菜单、提示）
    SurfaceRaised,
    /// 控件边框
    Border,
    /// 分隔线（比边框浅，用于列表内部）
    Divider,

    // ---- 文字 ----
    /// 主文字
    TextPrimary,
    /// 次要文字（说明、状态行、单位）
    TextSecondary,
    /// 禁用态文字
    TextDisabled,
    /// 强调色底上的文字
    TextOnAccent,

    // ---- 交互 ----
    /// 强调色（主按钮、链接、当前项）
    Accent,
    /// 强调色的悬停态
    AccentHover,
    /// 选中背景
    Selection,
    /// 悬停背景
    Hover,
    /// 焦点框
    FocusRing,

    // ---- 差异着色（项目的核心语义，六种状态）----
    /// 左侧较新
    DiffNewer,
    /// 右侧较新
    DiffOlder,
    /// 仅存在于一侧
    DiffUnique,
    /// 特别差异：时间相同但内容不同（整行橙黄底）
    DiffSpecial,
    /// 相同
    DiffSame,

    // ---- 表格 ----
    /// 斑马带（偶数行底色）
    ZebraBand,
    /// 网格线
    GridLine,

    // ---- 状态 ----
    /// 警告
    Warn,
    /// 危险 / 错误
    Danger,
    /// 成功
    Success,
}

impl Role {
    /// 角色总数。取值表用它定数组长度，编译期就是定长。
    pub const COUNT: usize = 24;

    /// 全部角色，按声明顺序。
    ///
    /// 存在的意义：取值表与 dump 都要遍历。手写这份数组而不是靠宏，
    /// 是为了让「加一个角色要改哪几处」一眼可见——下面有一条测试盯着数量。
    pub const ALL: [Role; Self::COUNT] = [
        Role::Surface,
        Role::SurfaceAlt,
        Role::SurfaceRaised,
        Role::Border,
        Role::Divider,
        Role::TextPrimary,
        Role::TextSecondary,
        Role::TextDisabled,
        Role::TextOnAccent,
        Role::Accent,
        Role::AccentHover,
        Role::Selection,
        Role::Hover,
        Role::FocusRing,
        Role::DiffNewer,
        Role::DiffOlder,
        Role::DiffUnique,
        Role::DiffSpecial,
        Role::DiffSame,
        Role::ZebraBand,
        Role::GridLine,
        Role::Warn,
        Role::Danger,
        Role::Success,
    ];

    /// 稳定的键名（snake_case）。写进 `--dump-state` 与将来的皮肤包文件。
    ///
    /// **改名按破坏性变更处理**：断言脚本、皮肤包都靠它定位。
    pub const fn key(self) -> &'static str {
        match self {
            Self::Surface => "surface",
            Self::SurfaceAlt => "surface_alt",
            Self::SurfaceRaised => "surface_raised",
            Self::Border => "border",
            Self::Divider => "divider",
            Self::TextPrimary => "text_primary",
            Self::TextSecondary => "text_secondary",
            Self::TextDisabled => "text_disabled",
            Self::TextOnAccent => "text_on_accent",
            Self::Accent => "accent",
            Self::AccentHover => "accent_hover",
            Self::Selection => "selection",
            Self::Hover => "hover",
            Self::FocusRing => "focus_ring",
            Self::DiffNewer => "diff_newer",
            Self::DiffOlder => "diff_older",
            Self::DiffUnique => "diff_unique",
            Self::DiffSpecial => "diff_special",
            Self::DiffSame => "diff_same",
            Self::ZebraBand => "zebra_band",
            Self::GridLine => "grid_line",
            Self::Warn => "warn",
            Self::Danger => "danger",
            Self::Success => "success",
        }
    }
}

/// 字号角色。同样按用途分，不按大小分。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum FontRole {
    /// 正文 / 界面主字号
    Body = 0,
    /// 辅助信息
    Small,
    /// 标题
    Heading,
    /// 等宽（文本比较区、路径显示）
    Mono,
}

impl FontRole {
    pub const COUNT: usize = 4;

    pub const ALL: [FontRole; Self::COUNT] = [
        FontRole::Body,
        FontRole::Small,
        FontRole::Heading,
        FontRole::Mono,
    ];

    /// 稳定键名。
    pub const fn key(self) -> &'static str {
        match self {
            Self::Body => "body",
            Self::Small => "small",
            Self::Heading => "heading",
            Self::Mono => "mono",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn role_all_matches_count() {
        assert_eq!(Role::ALL.len(), Role::COUNT);
        assert_eq!(FontRole::ALL.len(), FontRole::COUNT);
    }

    #[test]
    fn role_discriminants_are_dense_and_unique() {
        // 取值表按 `role as usize` 索引，discriminant 必须落在 0..COUNT 且不重复，
        // 否则会静默串色——那是最难查的一类 bug。
        let seen: HashSet<usize> = Role::ALL.iter().map(|r| *r as usize).collect();
        assert_eq!(seen.len(), Role::COUNT, "Role 的 discriminant 有重复");
        assert_eq!(seen.iter().max().copied().unwrap(), Role::COUNT - 1);

        let seen: HashSet<usize> = FontRole::ALL.iter().map(|r| *r as usize).collect();
        assert_eq!(seen.len(), FontRole::COUNT);
        assert_eq!(seen.iter().max().copied().unwrap(), FontRole::COUNT - 1);
    }

    #[test]
    fn role_keys_are_unique_snake_case() {
        let keys: HashSet<&str> = Role::ALL.iter().map(|r| r.key()).collect();
        assert_eq!(keys.len(), Role::COUNT, "角色键名有重复");
        for k in keys {
            assert!(
                k.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "键名必须是 snake_case：{k}"
            );
        }
    }
}
