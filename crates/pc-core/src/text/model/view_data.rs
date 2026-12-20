//! **视图层主表**：`ViewData` / `ViewRow`。
//!
//! 2026-12-09 搭档定的三层里，这是视图层**唯一那张表**：
//!
//! ```text
//! TextRow（文件载入，同侧 3 个 + 过渡 1 个）
//!     ↓ 对齐模块组装（TextRow + 脏行表）
//! ViewData { base, rows: Vec<ViewRow> }   ← 本文件
//!     ↓ 按栏摊开
//! 编辑器（0 栏 / 1 栏，与 ViewRow 一一映射）
//! ```
//!
//! 为什么要这张表：在这之前"视图层"里没有任何行数据，编辑器只能向别处要——
//! 结果同时长了三条取数路径（整窗 `window_rows`、整篇 `reset_align_rows`、
//! 对齐切片 `rows_from_index`），谁后调谁覆盖，编辑器被喂到 26.6 万行。
//! 主表立起来之后，取数路径才有地方收成一条。
//!
//! **归属**：`ViewRow` 一律由对齐模块组装（它读 TextRow + 脏行表），视图层只消费；
//! 视图层不许自己去问文件模块要行。

use crate::text::align::{RowAddr, RowKind};

/// 视图主表：**一段**视图（不是整篇，也不是整块）。
///
/// `base` 是这一段起点在**对齐表**里的下标——视图的滚动只认它
/// （`对齐表下标 = base + 段内行号`）。
#[derive(Debug, Clone, Default)]
pub struct ViewData {
    pub base: usize,
    pub rows: Vec<ViewRow>,
}

impl ViewData {
    pub fn new(base: usize, rows: Vec<ViewRow>) -> Self {
        Self { base, rows }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// 段内第 `i` 行。
    pub fn row(&self, i: usize) -> Option<&ViewRow> {
        self.rows.get(i)
    }

    /// 某一栏的行（编辑器按栏建表，一一映射）。
    ///
    /// **缺行那一侧是 `None`**：两栏行数不可能总相等，缺的一格是占位（画斜纹），
    /// 不是"空行"——两者在保存时行为完全不同。
    pub fn cells(&self, side: usize) -> Vec<Option<&ViewCell>> {
        self.rows
            .iter()
            .map(|r| if side == 0 { r.left.as_ref() } else { r.right.as_ref() })
            .collect()
    }
}

/// 一条视图行 = 左格 + 右格（任一格可为 `None` = 该侧缺这一行）。
#[derive(Debug, Clone)]
pub struct ViewRow {
    pub left: Option<ViewCell>,
    pub right: Option<ViewCell>,
    /// 行级结论（相同 / 改动 / 例外），滚动条与差异底色用。
    pub kind: RowKind,
}

impl Default for ViewRow {
    fn default() -> Self {
        Self {
            left: None,
            right: None,
            kind: RowKind::Same,
        }
    }
}

/// 一格：文本 + 身份 + 段信息。
///
/// `addr` 是**保存与脏行上报的唯一依据**（`RowAddr::Blocked{block,row}`，块 1 起）；
/// `seg` 两位是巨行分段：`(head_cut, tail_cut)`，回车怎么落盘靠它们。
#[derive(Debug, Clone, Default)]
pub struct ViewCell {
    /// 文件行号（插入行为 `None`）。
    pub no: Option<u32>,
    pub text: String,
    pub addr: Option<RowAddr>,
    pub seg: (bool, bool),
    /// **行内差异区间**（本侧文字的字节区间）。渲染底线与单行框都靠它，
    /// 少了就是"两行内容不同、界面却不标"。
    pub spans: Vec<crate::text::Span>,
    /// 不重要差异（忽略空白后一样）。
    pub minor: bool,
}


/// **一格从哪来**：`SideRow` 是标签模块给的行（这里不碰文件，也不碰视图）。
///
/// 放在这里是为了让"整篇"与"分块"两条来源**用同一个转换**——各写一份的话，
/// `addr`/`seg`/`spans` 迟早有一边漏。
pub fn cell_of(sr: &crate::text::align::SideRow) -> ViewCell {
    ViewCell {
        no: sr.no,
        text: sr.text.clone(),
        addr: sr.addr,
        seg: sr.seg,
        spans: sr.spans.clone(),
        minor: sr.minor,
    }
}

/// 一条视图行：左右各一格（缺行为 `None`）+ 这一行的结论。
pub fn row_of(
    left: Option<&crate::text::align::SideRow>,
    right: Option<&crate::text::align::SideRow>,
    kind: crate::text::align::RowKind,
) -> ViewRow {
    ViewRow {
        left: left.map(cell_of),
        right: right.map(cell_of),
        kind,
    }
}
