//! 逻辑像素与物理像素。
//!
//! 为什么要两个类型：这两个数长得一模一样（都是 f32 的像素数），但混用一次
//! 就是「高 DPI 下量偏窄、英文标题被裁」——旧栈注释里记着这个坑踩过两次。
//! newtype 让编译期挡住这类错误，代价只是几行代码。
//!
//! **全项目只有这一处乘除 `scale_factor`**。界面代码一律用 `LogicalPx`；
//! 只有在与系统交互（窗口矩形、截图坐标、限制窗口最小物理尺寸）时才出现 `PhysicalPx`。

/// 逻辑像素。界面代码只用这个。
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default)]
pub struct LogicalPx(pub f32);

/// 物理像素。只有与系统交互时才出现。
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default)]
pub struct PhysicalPx(pub f32);

impl LogicalPx {
    pub const fn new(v: f32) -> Self {
        Self(v)
    }

    pub const fn value(self) -> f32 {
        self.0
    }

    /// 逻辑 → 物理。
    pub fn to_physical(self, scale: ScaleFactor) -> PhysicalPx {
        PhysicalPx(self.0 * scale.value())
    }
}

impl PhysicalPx {
    pub const fn new(v: f32) -> Self {
        Self(v)
    }

    pub const fn value(self) -> f32 {
        self.0
    }

    /// 物理 → 逻辑。
    pub fn to_logical(self, scale: ScaleFactor) -> LogicalPx {
        // 缩放已经由 ScaleFactor 保证 > 0，这里不必再判。
        LogicalPx(self.0 / scale.value())
    }
}

impl std::ops::Add for LogicalPx {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self(self.0 + rhs.0)
    }
}

impl std::ops::Mul<f32> for LogicalPx {
    type Output = Self;
    fn mul(self, rhs: f32) -> Self {
        Self(self.0 * rhs)
    }
}

/// DPI 缩放。1.0 = 96 DPI = 100%。
///
/// 单独成类型是为了堵住 `size * 1.5` 这类把普通系数当缩放用的写法——
/// 那在 125% 缩放的机器上会得到"看起来对、量起来偏"的结果。
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct ScaleFactor(f32);

impl ScaleFactor {
    /// 非法值（0、负数、NaN）一律退回 1.0：
    /// 画得小总比除零得到 NaN 然后满屏空白好。
    pub fn new(v: f32) -> Self {
        if v.is_finite() && v > 0.0 {
            Self(v)
        } else {
            Self(1.0)
        }
    }

    pub const fn one() -> Self {
        Self(1.0)
    }

    pub const fn value(self) -> f32 {
        self.0
    }

    /// 折算成百分比，供 dump 与选项窗口显示（`150`）。
    pub fn percent(self) -> u32 {
        (self.0 * 100.0).round() as u32
    }
}

impl Default for ScaleFactor {
    fn default() -> Self {
        Self::one()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_is_stable_at_both_scales() {
        // 这条就是 S5 的验收判据：同一逻辑宽度在两档缩放下换算正确。
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            let s = ScaleFactor::new(scale);
            let logical = LogicalPx::new(100.0);
            let physical = logical.to_physical(s);
            assert_eq!(physical.value(), 100.0 * scale);
            assert_eq!(physical.to_logical(s), logical, "往返不守恒 scale={scale}");
        }
    }

    #[test]
    fn dpi_150_makes_physical_larger() {
        let s = ScaleFactor::new(1.5);
        assert_eq!(LogicalPx::new(20.0).to_physical(s).value(), 30.0);
        assert_eq!(PhysicalPx::new(30.0).to_logical(s).value(), 20.0);
    }

    #[test]
    fn illegal_scale_falls_back_to_one() {
        for bad in [0.0_f32, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(ScaleFactor::new(bad).value(), 1.0, "bad={bad}");
        }
    }

    #[test]
    fn percent_is_rounded() {
        assert_eq!(ScaleFactor::new(1.5).percent(), 150);
        assert_eq!(ScaleFactor::new(1.0).percent(), 100);
        assert_eq!(ScaleFactor::new(1.25).percent(), 125);
    }

    #[test]
    fn logical_add_and_mul() {
        let a = LogicalPx::new(10.0);
        let b = LogicalPx::new(4.5);
        assert_eq!((a + b).value(), 14.5);
        assert_eq!((a * 3.0).value(), 30.0);
    }
}
