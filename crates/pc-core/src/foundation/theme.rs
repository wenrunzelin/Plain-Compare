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
/// **加角色的门槛：它必须现在就有（或本阶段立刻有）消费者。** 旧栈 54 个字段的
/// 使用率是 7%（4/54）——不是因为"令牌没用"，是因为加的时候没人问"谁会用"。
/// 现在 29 个：容器 5 / 文字 4 / 交互 5 / 差异 8 / 表格 4 / 状态 3。
///
/// 差异那 8 个是**按用途**分开的，不是按颜色：字色 5 个（较新 / 较旧 / 独有 /
/// 特别差异 / 相同）+ 整行底 3 个（特别差异 / 选中态特别差异 / 独有侧占位行）。
/// 为什么字色与整行底必须分开：同一处"特别差异"，字压在橙黄底上要深字，
/// 而橙黄底本身要能被一眼看见——这是两个独立决策，合成一个角色必然有一头将就。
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

    // ---- 差异着色：字色（六种状态，见 03-§8）----
    /// **较新的一侧**（不是"左边"或"右边"：哪侧新就用它，另一侧用 DiffOlder）
    DiffNewer,
    /// **较旧的一侧**
    DiffOlder,
    /// 仅存在于一侧（左右独有同色，靠"哪一列有内容"区分，见 03-§8）
    DiffUnique,
    /// 特别差异（时间相同但内容不同）的**字色**；底是 [`Role::RowSpecial`]
    DiffSpecial,
    /// 相同的字色。值等于 `TextPrimary`——相同项不该用彩色抢注意力
    DiffSame,

    // ---- 差异着色：整行底 ----
    /// 特别差异整行底（橙黄）。**盖住斑马纹**，不论奇偶行
    RowSpecial,
    /// 选中态的特别差异整行底。比 [`Role::RowSpecial`] 更亮一档
    RowSpecialSelected,
    /// 独有项那侧的占位空行底。**文件夹表格已不用它**（04-§4.1：占位格与普通格
    /// 同底色，底色与内容解耦），保留是因为 `--dump-state` 与对比度判据仍在读这个键；
    /// 文本比较视图的"缺失行"用什么底另定（§4.2 目前走斑马 + 斜纹）。
    RowPlaceholder,
    /// 光标行整行底（04-§4.1 / §9.4 第 2 层）。**全表唯一一条**，
    /// 优先级在选中与特别差异之下、斑马之上。
    RowCursor,

    // ---- 表格 ----
    /// 斑马带（偶数行底色）
    ZebraBand,
    /// 网格线
    GridLine,
    /// 左右两半的中缝（比普通边框强，否则两半看着是同一片）
    Seam,
    /// 树的前导虚线（缩进引导）
    GuideLine,

    // ---- 状态 ----
    /// 警告
    Warn,
    /// 危险 / 错误
    Danger,
    /// 成功
    Success,

    // ---- 文本比较（M4）----
    //
    // 为什么不复用 `DiffNewer` / `DiffOlder`：那两个的语义是"**较新的一侧**"，
    // 而文本页没有"新"这个概念——只有"只在我这侧有"。语义对不上就一定会画错，
    // 而且换主题时没法分别调（04-§5.3.1 的着色口径：差异用**字色**表达）。
    /// 只在右侧有这一行（新增）的字色。
    TextAdded,
    /// 只在左侧有这一行（删除）的字色。
    TextRemoved,
    /// 行内差异块的**底**色。
    ///
    /// 行内不再换字色：一行里要同时表达"这行改过"和"这几个字变了"，
    /// 用两层底最省事（旧栈与参考产品都是这个做法）。
    InlineHit,

    // ---- 导航条色块（文本比较页）----
    //
    // **单独设角色、默认值与别处相同**（搭档 2026-12-08 定）：导航条现在看着与
    // 文件夹比较页连续（改动=橙、只在一侧=蓝），但用户以后可能只想改导航条这一处。
    // 共用别人的角色就没法单独调——"颜色一致"是**默认值**的事，"能不能分别定制"是
    // **角色划分**的事，两件事不能混。
    /// 导航条：**改动**段（两侧都动）。
    NavChanged,
    /// 导航条：**只在左侧**的段（右侧缺行）。
    NavLeftOnly,
    /// 导航条：**只在右侧**的段（左侧缺行）。
    NavRightOnly,
}

impl Role {
    /// 角色总数。取值表用它定数组长度，编译期就是定长。
    pub const COUNT: usize = 36;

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
        Role::RowSpecial,
        Role::RowSpecialSelected,
        Role::RowPlaceholder,
        Role::RowCursor,
        Role::ZebraBand,
        Role::GridLine,
        Role::Seam,
        Role::GuideLine,
        Role::Warn,
        Role::Danger,
        Role::Success,
        Role::TextAdded,
        Role::TextRemoved,
        Role::InlineHit,
        Role::NavChanged,
        Role::NavLeftOnly,
        Role::NavRightOnly,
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
            Self::RowSpecial => "row_special",
            Self::RowSpecialSelected => "row_special_selected",
            Self::RowPlaceholder => "row_placeholder",
            Self::RowCursor => "row_cursor",
            Self::ZebraBand => "zebra_band",
            Self::GridLine => "grid_line",
            Self::Seam => "seam",
            Self::GuideLine => "guide_line",
            Self::Warn => "warn",
            Self::Danger => "danger",
            Self::Success => "success",
            Self::TextAdded => "text_added",
            Self::TextRemoved => "text_removed",
            Self::InlineHit => "inline_hit",
            Self::NavChanged => "nav_changed",
            Self::NavLeftOnly => "nav_left_only",
            Self::NavRightOnly => "nav_right_only",
        }
    }
}

/// **页面要的配色角色**（只给角色、不给色值）：控制器按软件配置取出，经门面交给视图。
///
/// 口径（2026-12-15 搭档定）：视图**不发明颜色**、也不自己去读配置/主题取值表——
/// 它只认控制器门面给的这些角色；角色 → 具体色值由渲染层按主题取值表解析
/// （色值表在 `pc-ui::theme`；本文件只有角色，没有色值）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NavRoles {
    /// 导航条：改动段（两侧都有的改过行）。
    pub changed: Role,
    /// 导航条：仅第 0 栏（左侧）段。
    pub left_only: Role,
    /// 导航条：仅第 1 栏（右侧）段。
    pub right_only: Role,
    /// 导航条槽底（整条背景）。
    pub bg: Role,
    /// 导航条两列的槽（未着色处）。
    pub lane: Role,
    /// 视口滑块框线。
    pub thumb_frame: Role,
    /// `F7` 当前段那圈框线（只加边界、不换色相）。
    pub current_frame: Role,
}

impl Default for NavRoles {
    fn default() -> Self {
        Self::builtin()
    }
}

impl NavRoles {
    /// 内置默认：文本比较页自己的三个导航条角色（2026-12-08 定：角色独立，可单独改）。
    pub const fn builtin() -> Self {
        Self {
            changed: Role::NavChanged,
            left_only: Role::NavLeftOnly,
            right_only: Role::NavRightOnly,
            bg: Role::SurfaceRaised,
            lane: Role::ZebraBand,
            thumb_frame: Role::TextSecondary,
            current_frame: Role::FocusRing,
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
