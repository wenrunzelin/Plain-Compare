//! **文件夹比较表鼠标拖选**（2026-12-18 搭档定）：
//!
//! 系统文件夹里"按住鼠标拖过几行 / 从空白处拉框"就能选中一批文件或文件夹——
//! 文件夹比较页也要这个手感。两条硬规矩：
//!
//! 1. **同一次操作只在一侧**：起点落在左栏还是右栏，这次拖选就锁在哪一栏；
//!    松手时指针若已经跨到另一栏（或中途跨栏没回来），这次拖选**判无效**，
//!    恢复按下前的选中快照（绝不允许左右混选）。
//! 2. **行拖选与空白框选共用同一套几何**：行高固定、滚动偏移取 `uniform_list`
//!    的 `base_handle`；点在列表外（标题/日志/状态栏）只按"侧"判，不按 y 乱选。
//!
//! 事件挂在根元素（`shell_render` 的 `on_mouse_move / on_mouse_up`）上：鼠标一甩出
//! 表格也收得到，不会断线；按下点在行上或空白处分别由 `table.rs` 的两个入口记起点。

use super::*;

use crate::folder::chrome::{CompareDrag, CompareDragKind};
use crate::selection::SelSide;

/// 表格行区的窗口坐标几何快照（拖选过程中每一帧现取，不缓存）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TableGeom {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
    /// 滚动偏移（负数：往下滚越小）。
    pub offset: f32,
    pub row_h: f32,
    pub rows: usize,
}

impl TableGeom {
    /// 指针 x 落在哪一栏：以表格中线为界（状态列在中间，仍算中线两侧）。
    ///
    /// `None` = 还没布局（宽高为 0），调用方按无效处理。
    pub(crate) fn side_at(&self, x: f32) -> Option<SelSide> {
        if self.right <= self.left {
            return None;
        }
        Some(if x < (self.left + self.right) / 2.0 {
            SelSide::Left
        } else {
            SelSide::Right
        })
    }

    /// 窗口 y 是否落在真实行区内（不是最后一行之下的空白）。
    pub(crate) fn hits_row(&self, y: f32) -> bool {
        if self.rows == 0 || self.bottom <= self.top || self.row_h <= 0.0 {
            return false;
        }
        if y < self.top || y > self.bottom {
            return false;
        }
        let content = y - self.top - self.offset;
        content >= 0.0 && content < self.rows as f32 * self.row_h
    }

    /// 窗口 y → 当前可见行下标（越出上下沿夹到首/末可见行；没有行返回 `None`）。
    pub(crate) fn row_at_clamped(&self, y: f32) -> Option<usize> {
        if self.rows == 0 || self.bottom <= self.top || self.row_h <= 0.0 {
            return None;
        }
        let yc = y.clamp(self.top, self.bottom - 0.001);
        let idx = ((yc - self.top - self.offset) / self.row_h).floor();
        Some((idx.max(0.0) as usize).min(self.rows - 1))
    }

    /// 空白处拉框：窗口 y 区间 `[y0, y1]` 与哪些行相交？返回 `[lo, hi]`。
    ///
    /// 只盖住行区下方的空白（或完全在行区之外）→ `None`（调用方据此清空选中）。
    pub(crate) fn band_range(&self, y0: f32, y1: f32) -> Option<(usize, usize)> {
        if self.rows == 0 || self.bottom <= self.top || self.row_h <= 0.0 {
            return None;
        }
        let (lo_y, hi_y) = (y0.min(y1), y0.max(y1));
        // 只与表内相交；整段都在表外 → 没有行被盖住。
        let top_y = lo_y.max(self.top);
        let bottom_y = hi_y.min(self.bottom);
        if bottom_y <= top_y && !(lo_y <= self.top && hi_y >= self.top) {
            return None;
        }
        let content_top = top_y - self.top - self.offset;
        let content_bottom = bottom_y - self.top - self.offset;
        let total_h = self.rows as f32 * self.row_h;
        if content_bottom <= 0.0 || content_top >= total_h {
            return None;
        }
        let lo = (content_top.max(0.0) / self.row_h).floor().max(0.0) as usize;
        let hi_f = ((content_bottom.min(total_h) - 0.001).max(0.0) / self.row_h).floor();
        let hi = (hi_f.max(0.0) as usize).min(self.rows - 1);
        let lo = lo.min(self.rows - 1);
        (lo <= hi).then_some((lo, hi))
    }
}

impl Shell {
    /// 当前活动文件夹页的表格几何（没有活动文件夹会话 / 文本页 / 尚未布局 → `None`）。
    pub(crate) fn folder_table_geom(&self) -> Option<TableGeom> {
        let doc = self.active_doc()?;
        if doc.kind != ModuleKind::Folder {
            return None;
        }
        let state = doc.chrome.compare_scroll.0.borrow();
        let b = state.base_handle.bounds();
        let left = f32::from(b.origin.x);
        let top = f32::from(b.origin.y);
        let right = left + f32::from(b.size.width);
        let bottom = top + f32::from(b.size.height);
        Some(TableGeom {
            top,
            bottom,
            left,
            right,
            offset: f32::from(state.base_handle.offset().y),
            row_h: self.metrics.row_height.value(),
            rows: doc.rows.len(),
        })
    }

    /// 左键按在**行上**（单击/拖选起点）：先记按下前快照与起点，再走原来的选中。
    ///
    /// 只处理 `click_count == 1`；双击/连击由表格调用点先分派走。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn folder_row_mouse_down(
        &mut self,
        index: usize,
        side: Side,
        ctrl: bool,
        shift: bool,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        let sside = match side {
            Side::Left => SelSide::Left,
            Side::Right => SelSide::Right,
        };
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        let before = doc.view.sel.clone();
        doc.chrome.compare_drag = Some(CompareDrag {
            side: sside,
            kind: CompareDragKind::Row { anchor: index },
            start_x: 0.0,
            start_y: y,
            cur_x: 0.0,
            cur_y: y,
            last_range: None,
            before,
        });
        doc.view_mut().click_at(index, sside, ctrl, shift);
        cx.notify();
    }

    /// 左键按在**列表空白处**：清掉旧选中（普通列表点空白的手感），起一次空白框选。
    pub(crate) fn folder_blank_mouse_down(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let Some(geom) = self.folder_table_geom() else {
            return;
        };
        // 行上按下也会冒到这里：落在真实行区内就不是"点空白"，交给行处理器。
        if geom.hits_row(y) {
            return;
        }
        let Some(side) = geom.side_at(x) else {
            return;
        };
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        let before = doc.view.sel.clone();
        doc.view.sel.clear();
        doc.view.sel.set_target_side(side);
        doc.chrome.compare_drag = Some(CompareDrag {
            side,
            kind: CompareDragKind::Blank,
            start_x: x,
            start_y: y,
            cur_x: x,
            cur_y: y,
            last_range: None,
            before,
        });
        cx.notify();
    }

    /// 鼠标移动：有拖选就走拖选（返回真表示已吃掉，根元素不再当树宽拖动）。
    pub(crate) fn folder_drag_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let active = self
            .active_doc()
            .is_some_and(|d| d.chrome.compare_drag.is_some());
        if !active {
            return false;
        }
        let x = f32::from(ev.position.x);
        let y = f32::from(ev.position.y);
        // 按钮已经松开却没收到 up（焦点跳走 / 拖出窗口）：就地按松手结算。
        if !ev.dragging() {
            self.folder_drag_finish_at(x, cx);
            return true;
        }
        let Some(geom) = self.folder_table_geom() else {
            self.folder_drag_finish_at(x, cx);
            return true;
        };
        let Some(doc) = self.active_doc_mut() else {
            return true;
        };
        let Some(mut drag) = doc.chrome.compare_drag.take() else {
            return true;
        };
        drag.cur_x = x;
        drag.cur_y = y;
        // **跨栏即停**：指针不在起点那一侧时不改选中（松手时会按起点/收点是否同侧判无效）。
        if geom.side_at(x) == Some(drag.side) {
            let rows = doc.rows.clone();
            match drag.kind {
                CompareDragKind::Row { anchor } => {
                    if let Some(cur) = geom.row_at_clamped(y) {
                        let (lo, hi) = (anchor.min(cur), anchor.max(cur));
                        if drag.last_range != Some((lo, hi)) {
                            doc.view.sel.drag_range(
                                &rows,
                                lo,
                                hi,
                                drag.side,
                                Some(anchor),
                                Some(cur),
                            );
                            drag.last_range = Some((lo, hi));
                            cx.notify();
                        }
                    }
                }
                CompareDragKind::Blank => {
                    let range = geom.band_range(drag.start_y, y);
                    let key = range;
                    if drag.last_range != key {
                        doc.view.sel.drag_band(&rows, range, drag.side);
                        drag.last_range = key;
                        cx.notify();
                    }
                }
            }
        }
        doc.chrome.compare_drag = Some(drag);
        true
    }

    /// 鼠标松开：收尾并清掉拖选状态；**起点与收点不在同一侧 → 这次拖选无效，
    /// 恢复按下前的选中快照**。
    pub(crate) fn folder_drag_end(&mut self, ev: &MouseUpEvent, cx: &mut Context<Self>) -> bool {
        self.folder_drag_finish_at(f32::from(ev.position.x), cx)
    }

    fn folder_drag_finish_at(&mut self, end_x: f32, cx: &mut Context<Self>) -> bool {
        let has = self
            .active_doc()
            .is_some_and(|d| d.chrome.compare_drag.is_some());
        if !has {
            return false;
        }
        let geom = self.folder_table_geom();
        let Some(doc) = self.active_doc_mut() else {
            return true;
        };
        let Some(drag) = doc.chrome.compare_drag.take() else {
            return true;
        };
        let same_side = geom
            .and_then(|g| g.side_at(end_x))
            .is_some_and(|s| s == drag.side);
        if !same_side {
            // 跨栏失效：恢复按下前那一份选中（单侧铁律，绝不留下半截选中）。
            doc.view.sel = drag.before;
            cx.notify();
        }
        true
    }

}

#[cfg(test)]
mod tests {
    use super::TableGeom;

    fn geom(rows: usize) -> TableGeom {
        TableGeom {
            top: 100.0,
            bottom: 300.0,
            left: 10.0,
            right: 810.0,
            offset: 0.0,
            row_h: 20.0,
            rows,
        }
    }

    #[test]
    fn side_at_splits_on_table_midline() {
        let g = geom(10);
        assert_eq!(g.side_at(100.0), Some(crate::selection::SelSide::Left));
        assert_eq!(g.side_at(409.9), Some(crate::selection::SelSide::Left));
        assert_eq!(g.side_at(410.0), Some(crate::selection::SelSide::Right));
        assert_eq!(g.side_at(800.0), Some(crate::selection::SelSide::Right));
    }

    #[test]
    fn row_at_clamped_and_scroll_offset() {
        let g = geom(100);
        assert_eq!(g.row_at_clamped(100.0), Some(0));
        assert_eq!(g.row_at_clamped(119.9), Some(0));
        assert_eq!(g.row_at_clamped(120.0), Some(1));
        assert_eq!(g.row_at_clamped(99.0), Some(0), "上沿外夹到首行");
        assert_eq!(g.row_at_clamped(9999.0), Some(9), "下沿外夹到末可见行");
        // 向下滚 60（可见首行 = 3）
        let g2 = TableGeom { offset: -60.0, ..g };
        assert_eq!(g2.row_at_clamped(100.0), Some(3));
        assert_eq!(g2.row_at_clamped(120.0), Some(4));
    }

    #[test]
    fn hits_row_distinguishes_blank_below_last_row() {
        let g = geom(3);
        assert!(g.hits_row(100.0) && g.hits_row(159.9));
        assert!(!g.hits_row(160.0), "最后一行之下是空白");
        assert!(!g.hits_row(250.0));
        let g2 = TableGeom { offset: -20.0, ..g };
        assert!(g2.hits_row(120.0) && g2.hits_row(139.9));
        assert!(!g2.hits_row(140.0));
    }

    #[test]
    fn band_range_intersects_rows_and_blank_gives_none() {
        let g = geom(3);
        // 三行占 100..160；下面 160..300 是空白。
        assert_eq!(g.band_range(100.0, 130.0), Some((0, 1)));
        assert_eq!(g.band_range(130.0, 100.0), Some((0, 1)), "反向拉一样");
        assert_eq!(g.band_range(250.0, 280.0), None, "空白里拉框不选行");
        assert_eq!(g.band_range(280.0, 130.0), Some((1, 2)), "从空白往上拉到第 2 行");
        assert_eq!(g.band_range(100.0, 1000.0), Some((0, 2)));
    }
}
