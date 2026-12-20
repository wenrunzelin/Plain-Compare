//! 图标集：**语义名 + DPI 变体 + 颜色走 Role**。
//!
//! M1 只留位，不接真图标资源（`docs/CONVENTIONS.md` §2.1 第 12 条）。三条留位规则：
//!
//! 1. **只按用途命名**（`Same` / `NewerLeft` / `Refresh`），不按形状命名
//!    （`GreenArrow`）。名字绑死颜色或形状，换皮肤时就要改代码。
//! 2. **颜色不在这里**：`role()` 只给语义角色，具体色值由 `pc-ui` 的取值表解析。
//!    与 `Role` 的分工完全一致——core 说「用在哪」，ui 决定「长什么样」。
//! 3. **DPI 变体留一层**：`asset(scale)` 按缩放档返回资源 id。现在画的是矢量几何占位，
//!    这个函数返回的 id 暂时没人取——但「按档取资源」这个口必须在，
//!    否则将来换成位图时，所有调用点都要改一遍签名。
//!
//! 为什么数量控制在 10 个：旧栈 54 个令牌使用率 7%。图标同理，先覆盖
//! 「六种差异状态 + 三个操作」，真实用到的再加。

use crate::theme::Role;
use crate::units::ScaleFactor;

/// 语义图标。
///
/// 前五个对应六种差异状态（`Same` 也在内），后五个是操作类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Icon {
    /// 两边相同
    Same = 0,
    /// 左侧较新
    NewerLeft,
    /// 右侧较新
    NewerRight,
    /// 仅左侧存在
    UniqueLeft,
    /// 仅右侧存在
    UniqueRight,
    /// 特别差异（时间相同但内容不同）
    Special,
    /// 刷新
    Refresh,
    /// 交换左右
    Swap,
    /// 取消任务
    Cancel,
    /// 拖放提示
    DropHint,
}

/// 图标总数。dump 与测试都用它。
pub const ICON_COUNT: usize = 10;

impl Icon {
    /// 全部图标，按声明顺序。取值表与 dump 都遍历它。
    pub const ALL: [Icon; ICON_COUNT] = [
        Icon::Same,
        Icon::NewerLeft,
        Icon::NewerRight,
        Icon::UniqueLeft,
        Icon::UniqueRight,
        Icon::Special,
        Icon::Refresh,
        Icon::Swap,
        Icon::Cancel,
        Icon::DropHint,
    ];

    /// 稳定键名（snake_case）。进 dump 与将来的图标资源索引。
    ///
    /// **改名按破坏性变更处理**：断言脚本与资源文件都靠它定位。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Same => "same",
            Self::NewerLeft => "newer_left",
            Self::NewerRight => "newer_right",
            Self::UniqueLeft => "unique_left",
            Self::UniqueRight => "unique_right",
            Self::Special => "special",
            Self::Refresh => "refresh",
            Self::Swap => "swap",
            Self::Cancel => "cancel",
            Self::DropHint => "drop_hint",
        }
    }

    /// 这个图标该用哪个颜色角色。**只给角色，不给色值。**
    ///
    /// 差异类图标复用差异着色角色，这样「图标颜色」与「行背景色」永远一致——
    /// 两处各写一份色值的话，改皮肤时必然漏一处。
    pub const fn role(self) -> Role {
        match self {
            Self::Same => Role::DiffSame,
            Self::NewerLeft | Self::NewerRight => Role::DiffNewer,
            Self::UniqueLeft | Self::UniqueRight => Role::DiffUnique,
            Self::Special => Role::DiffSpecial,
            Self::Refresh | Self::DropHint => Role::Accent,
            Self::Swap => Role::TextSecondary,
            Self::Cancel => Role::Danger,
        }
    }

    /// 按缩放档取资源 id。**同名的不同档必须不同 id**，否则缓存会串。
    ///
    /// 现在没有任何真实资源文件，这个 id 只是「将来放位图时的挂点」。
    /// 用 String 而不是 `&'static str`：真实实现要拼路径或查表。
    pub fn asset(self, scale: IconScale) -> String {
        format!("{}{}", self.name(), scale.suffix())
    }
}

/// 图标缩放档。
///
/// 不用裸 `f32`：调用方传 1.4999 还是 1.5 会导致取到不同档的图，
/// 而这类偏差在界面上表现为「图标边缘偶尔发虚」，极难查。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconScale {
    /// 100%
    S1 = 0,
    /// 125% / 150%
    S15,
    /// 175% 及以上
    S2,
}

impl IconScale {
    pub const ALL: [IconScale; 3] = [IconScale::S1, IconScale::S15, IconScale::S2];

    /// 缩放系数 → 档位。
    ///
    /// 阈值取 1.25 / 1.75 而不是 1.5：Windows 的常见缩放是 100/125/150/175/200，
    /// 150% 归到 1.5x 档（宁可取大一点的图，缩小比放大好看）。
    pub fn from_scale(scale: ScaleFactor) -> Self {
        let v = scale.value();
        if v >= 1.75 {
            Self::S2
        } else if v >= 1.25 {
            Self::S15
        } else {
            Self::S1
        }
    }

    /// 资源 id 后缀。
    pub const fn suffix(self) -> &'static str {
        match self {
            Self::S1 => "@1x",
            Self::S15 => "@1.5x",
            Self::S2 => "@2x",
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::S1 => "1x",
            Self::S15 => "1.5x",
            Self::S2 => "2x",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_matches_count() {
        assert_eq!(Icon::ALL.len(), ICON_COUNT);
        assert_eq!(IconScale::ALL.len(), 3);
    }

    #[test]
    fn names_are_unique_and_ascii() {
        let mut seen = std::collections::BTreeSet::new();
        for i in Icon::ALL {
            let n = i.name();
            assert!(seen.insert(n), "图标名重复：{n}");
            // core 不许有非 ASCII 字面量（G-6），图标名将来要进资源文件名。
            assert!(n.is_ascii(), "图标名必须纯 ASCII：{n}");
            assert!(
                n.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "图标名只允许小写与下划线：{n}"
            );
        }
    }

    #[test]
    fn asset_ids_differ_per_scale() {
        // 同名的不同档如果 id 相同，缓存会拿 1x 的图去画 2x，边缘糊。
        for i in Icon::ALL {
            let ids: Vec<String> = IconScale::ALL.iter().map(|s| i.asset(*s)).collect();
            let uniq: std::collections::BTreeSet<&String> = ids.iter().collect();
            assert_eq!(uniq.len(), 3, "{} 的三个缩放档 id 撞了：{ids:?}", i.name());
        }
    }

    #[test]
    fn scale_thresholds() {
        assert_eq!(IconScale::from_scale(ScaleFactor::new(1.0)), IconScale::S1);
        assert_eq!(
            IconScale::from_scale(ScaleFactor::new(1.25)),
            IconScale::S15
        );
        assert_eq!(IconScale::from_scale(ScaleFactor::new(1.5)), IconScale::S15);
        assert_eq!(IconScale::from_scale(ScaleFactor::new(1.75)), IconScale::S2);
        assert_eq!(IconScale::from_scale(ScaleFactor::new(2.0)), IconScale::S2);
    }

    #[test]
    fn diff_icons_share_diff_roles() {
        // 图标颜色与行背景色必须同源，否则改皮肤只改一处。
        assert_eq!(Icon::NewerLeft.role(), Icon::NewerRight.role());
        assert_eq!(Icon::UniqueLeft.role(), Icon::UniqueRight.role());
        assert_eq!(Icon::Same.role(), Role::DiffSame);
        assert_eq!(Icon::Special.role(), Role::DiffSpecial);
    }
}
