//! **视图数据表**：管"画在哪"，不管"是什么"。**每会话一张**。
//!
//! **未接入**：接入时替换 `pc-ui/src/text/page.rs` 的 `TextGeom`（它目前只被 dump 读，
//! 渲染/滚动仍走两侧各自的 `scroll_v`），并删掉两侧的 `follow_scroll` 与追滚动。
//!
//! **只装 4 个标量**：人的位置（`scroll`）、窗口的尺度（`viewport_h` / `line_h` / `wrap_w`）、
//! 失效标记（`generation`）。**没有"每行的折行数"**——那是排版缓存，不是视图状态：
//! 一个视图几万行、只看得见几十行，为几十行建几万行的表是本末倒置。
//! 折行数与行高在渲染时对可见行**现算**。

/// 滚动位置：**首对齐行 + 行内偏移**。
///
/// 不存纯像素：改窗宽/字号时折行数会变，同样的像素落到不同的行上，
/// 用户看到的是"位置跳了"。用"哪一行 + 行内多少"就没有这个问题。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollPos {
    /// 顶部那一条对齐行的下标。
    pub row: usize,
    /// 在这一行内部已经滚过多少像素（`0 <= offset < 该行高度`）。
    pub offset: f32,
}

impl Default for ScrollPos {
    fn default() -> Self {
        Self { row: 0, offset: 0.0 }
    }
}

impl ScrollPos {
    pub fn new(row: usize, offset: f32) -> Self {
        Self { row, offset }
    }

    /// 偏移必须落在这一行的高度之内（越界就该进/退一行）。
    /// 行高由调用方现算——只有一行，不查表。
    pub fn is_valid(&self, row_height: f32) -> bool {
        self.offset >= 0.0 && self.offset < row_height.max(1.0)
    }
}

/// 滚动动画：只是"往哪插值"，**不是第二个真值**。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Anim {
    pub target: ScrollPos,
}

/// 一张视图数据表。
#[derive(Debug, Clone, PartialEq)]
pub struct ViewScroll {
    /// 唯一的滚动位置（两侧不可能不同步）。
    pub scroll: ScrollPos,
    pub anim: Option<Anim>,
    pub viewport_h: f32,
    pub line_h: f32,
    /// 左右栏的折行宽度。
    pub wrap_w: (f32, f32),
    /// 对齐表 / 栏宽 / 字号变了就 +1。
    pub generation: u64,
}

impl Default for ViewScroll {
    fn default() -> Self {
        Self {
            scroll: ScrollPos::default(),
            anim: None,
            viewport_h: 0.0,
            line_h: 20.0,
            wrap_w: (0.0, 0.0),
            generation: 0,
        }
    }
}

impl ViewScroll {
    /// 一条对齐行的高度：**两侧折行数取 max**，短的一侧顶部写完就空着（空白留在下方）。
    ///
    /// 纯函数：渲染排版时对**可见的那些行**调用，结果不存。
    pub fn row_height(&self, left_wrap: u16, right_wrap: u16) -> f32 {
        left_wrap.max(right_wrap).max(1) as f32 * self.line_h
    }

    /// 滚动条用的**近似**总高度：逻辑行数 × 行高。
    ///
    /// 不精确，也不需要精确：折行会让实际高度更大，滚动条比例略失真；
    /// "到底"用"最后一行已可见"判断，不靠像素。
    /// 要精确就按块缓存块内高度之和（分块页天然有块）。
    pub fn approx_total_height(&self, logical_rows: usize) -> f32 {
        logical_rows.max(1) as f32 * self.line_h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_height_takes_the_taller_side() {
        let v = ViewScroll {
            line_h: 20.0,
            ..Default::default()
        };
        assert_eq!(v.row_height(3, 5), 100.0, "取两侧折行数的 max：5 条 × 20");
        assert_eq!(v.row_height(0, 1), 20.0, "至少一条的高度");
    }

    #[test]
    fn short_side_leaves_blank_below_not_above() {
        // 长侧 45 字符折 3 条 / 短侧 20 字符折 1 条 → 格高 3 条，短侧只占第 1 条。
        let v = ViewScroll {
            line_h: 20.0,
            ..Default::default()
        };
        assert_eq!(v.row_height(1, 3), 60.0);
    }

    #[test]
    fn scroll_offset_must_stay_inside_its_row() {
        let p = ScrollPos::new(0, 19.9);
        assert!(p.is_valid(20.0));
        assert!(!ScrollPos::new(0, 20.0).is_valid(20.0), "越界就该进一行");
    }

    #[test]
    fn there_is_no_per_row_table_to_maintain() {
        // 视图只装 4 个标量 + 一个滚动位置；没有"每行"的容器。
        let v = ViewScroll::default();
        assert_eq!(v.scroll, ScrollPos { row: 0, offset: 0.0 });
        assert!(v.anim.is_none());
        // 总高度是近似的，不扫全表。
        assert_eq!(v.approx_total_height(1000), 20_000.0);
    }
}
