//! 度量表：行高、缩进、间距、槽宽。
//!
//! 为什么必须集中：这些数字散落在各视图里，改一次密度档就要去十处改，
//! 而且必然改漏。旧栈「高 DPI 下量偏窄、英文标题被裁」踩过两次，
//! 原因就是某处用了另一套间距。
//!
//! 全部是**逻辑像素**（`LogicalPx`）。这里不做任何 `scale_factor` 乘法——
//! 那是 gpui 与平台层交界处的事，见 `pc_core::units` 的说明。

use pc_core::{FontRole, LogicalPx};

use crate::theme::Theme;

/// 密度档。同样的字号，东西排多松。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Density {
    Compact,
    Normal,
    Comfortable,
}

impl Density {
    /// 从不认识的名字退回 `Normal`——配置写错了不该让界面排崩。
    pub fn from_name(s: &str) -> Self {
        match s {
            "compact" => Self::Compact,
            "comfortable" => Self::Comfortable,
            _ => Self::Normal,
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Normal => "normal",
            Self::Comfortable => "comfortable",
        }
    }

    /// 行高系数：行高 = 正文字号 × 系数。
    ///
    /// 1.5 倍行高是正文可读性的常用值；紧凑档压到 1.3 仍不挤，
    /// 舒适档 1.7 已经接近"行距松"的观感上限，再大就浪费屏幕。
    const fn row_factor(self) -> f32 {
        match self {
            Self::Compact => 1.3,
            Self::Normal => 1.5,
            Self::Comfortable => 1.7,
        }
    }

    /// 间距系数。与行高分开：间距想压得更狠，行高不能压到字贴字。
    const fn spacing_factor(self) -> f32 {
        match self {
            Self::Compact => 0.75,
            Self::Normal => 1.0,
            Self::Comfortable => 1.35,
        }
    }
}

/// 一套度量，全部逻辑像素。
#[derive(Debug, Clone, Copy)]
pub struct Metrics {
    pub density: Density,
    /// 表格行高
    pub row_height: LogicalPx,
    /// 树形每层缩进
    pub indent: LogicalPx,
    /// 单元格左右内边距
    pub cell_padding_x: LogicalPx,
    /// 单元格上下内边距
    pub cell_padding_y: LogicalPx,
    /// 控件之间与内容块之间的间距
    pub gap: LogicalPx,
    /// 文本页行号槽的**最小**宽度（按 5 位数估）
    ///
    /// 实际槽宽在渲染时按两侧最长行号的位数实测取大（`TextView::gutter_width`），
    /// 长文件（6 位及以上行号）不会被裁；这里只是短文件时的视觉下限。
    pub gutter_width: LogicalPx,
    /// 文件夹页状态列宽度（放 `><` 这类标记）
    pub status_width: LogicalPx,
    /// 命令列表名称列宽度。
    ///
    /// 固定列宽而不是让文字自然排开：两列要能对齐，且宽度得能被用户改
    /// （存在 `state.json` 的 `views.command_list.columns.name` 里）。
    pub cmd_name_width: LogicalPx,
    /// 会话树面板宽度。
    ///
    /// 它是**用户可改的现场**（以后能拖），所以默认值来自度量、实际值归 `state.json`。
    /// 放这里而不是页面里写个 px 字面量：字号一放大，这个宽度也得跟着够放。
    pub tree_width: LogicalPx,
}

impl Metrics {
    /// 由主题与密度档算出一套度量。
    ///
    /// 字号来自主题（因此用户改 `font_ui_size` 会连带把行高、槽宽一起推上去），
    /// 密度档只调节松紧系数。
    pub fn new(theme: &Theme, density: Density) -> Self {
        let body = theme.font_size(FontRole::Body);
        // 行号槽与状态列放的都是数字/符号，**要跟等宽字号走**，不是界面 Small 字号。
        // 用 Small 的话，用户把内容字号调大、行号却不变，5 位数就会被截掉。
        let mono = theme.font_size(FontRole::Mono);
        let sp = density.spacing_factor();

        Self {
            density,
            // 行高取整：半像素行高在 125% 缩放下会累积成一条发虚的缝。
            row_height: LogicalPx::new((body * density.row_factor()).round()),
            indent: LogicalPx::new((16.0 * sp).round()),
            cell_padding_x: LogicalPx::new((8.0 * sp).round()),
            // 上下内边距不跟密度档走：行高已经承担了松紧，两边一起变会翻倍。
            cell_padding_y: LogicalPx::new(2.0),
            gap: LogicalPx::new((8.0 * sp).round()),
            // 行号槽按"放得下 5 位数"估：Mono 字号 × 2.4 是经验值，
            // 真实值等 S6 接文本测量后校准（本文件是唯一的改点）。
            gutter_width: LogicalPx::new((mono * 2.4).round()),
            status_width: LogicalPx::new((mono * 1.8).round()),
            // 跟 Small 走：这一列放的是命令名，用 Small 字号渲染。
            // 12 倍 Small 装得下"切换主题"和 "Toggle language"，
            // 又不至于把键位列推得太远。接文本测量后校准（本文件是唯一改点）。
            cmd_name_width: LogicalPx::new((theme.font_size(FontRole::Small) * 12.0).round()),
            // 12 倍 Small：装得下"新建文件夹比较"这种 7 字标签，
            // 又不超过主窗默认宽（1000）的四分之一——再宽就把内容区压得没法看。
            tree_width: LogicalPx::new((theme.font_size(FontRole::Small) * 12.0 * sp).round()),
        }
    }

    /// 供 `--dump-state` 断言。
    pub fn dump(&self) -> Vec<(&'static str, f32)> {
        vec![
            ("row_height", self.row_height.value()),
            ("indent", self.indent.value()),
            ("cell_padding_x", self.cell_padding_x.value()),
            ("cell_padding_y", self.cell_padding_y.value()),
            ("gap", self.gap.value()),
            ("gutter_width", self.gutter_width.value()),
            ("status_width", self.status_width.value()),
            ("cmd_name_width", self.cmd_name_width.value()),
            ("tree_width", self.tree_width.value()),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme_with_body(size: f32) -> Theme {
        // 只改正文：这一组测的是"度量跟哪个角色走"，不是"界面字号怎么缩放"。
        Theme::light().with_font_size(FontRole::Body, size)
    }

    #[test]
    fn normal_row_height_is_one_and_a_half_lines() {
        let m = Metrics::new(&theme_with_body(20.0), Density::Normal);
        assert_eq!(m.row_height.value(), 30.0);
    }

    #[test]
    fn density_orders_row_height() {
        let t = theme_with_body(18.0);
        let c = Metrics::new(&t, Density::Compact).row_height.value();
        let n = Metrics::new(&t, Density::Normal).row_height.value();
        let f = Metrics::new(&t, Density::Comfortable).row_height.value();
        assert!(c < n && n < f, "密度档没有形成单调：{c} {n} {f}");
    }

    #[test]
    fn bigger_font_pushes_row_height() {
        let small = Metrics::new(&theme_with_body(12.0), Density::Normal);
        let big = Metrics::new(&theme_with_body(24.0), Density::Normal);
        assert!(big.row_height.value() > small.row_height.value());
    }

    #[test]
    fn gutter_follows_mono_size_not_body() {
        // 行号槽里是数字，跟等宽字号走。用 Small/Body 的话，
        // 用户把内容字号调大、行号却不变，5 位数会被截掉。
        let small = Metrics::new(
            &Theme::light().with_font_size(FontRole::Mono, 10.0),
            Density::Normal,
        );
        let big = Metrics::new(
            &Theme::light().with_font_size(FontRole::Mono, 20.0),
            Density::Normal,
        );
        assert!(big.gutter_width.value() > small.gutter_width.value());

        // 反过来：只改 Body 不该动行号槽。
        let body_big = Metrics::new(&theme_with_body(40.0), Density::Normal);
        let body_small = Metrics::new(&theme_with_body(10.0), Density::Normal);
        assert_eq!(
            body_big.gutter_width.value(),
            body_small.gutter_width.value(),
            "行号槽不该跟着正文字号走"
        );
    }

    #[test]
    fn cell_padding_y_does_not_follow_density() {
        // 上下内边距恒定：行高已经在管松紧了，两边一起变等于翻倍。
        let t = theme_with_body(18.0);
        assert_eq!(
            Metrics::new(&t, Density::Compact).cell_padding_y.value(),
            Metrics::new(&t, Density::Comfortable)
                .cell_padding_y
                .value()
        );
    }

    #[test]
    fn density_names_roundtrip() {
        for d in [Density::Compact, Density::Normal, Density::Comfortable] {
            assert_eq!(Density::from_name(d.key()), d);
        }
        assert_eq!(Density::from_name("nonsense"), Density::Normal);
    }

    #[test]
    fn metrics_are_all_positive() {
        let m = Metrics::new(&Theme::light(), Density::Compact);
        for (k, v) in m.dump() {
            assert!(v > 0.0, "{k} 不是正数：{v}");
        }
    }
}
