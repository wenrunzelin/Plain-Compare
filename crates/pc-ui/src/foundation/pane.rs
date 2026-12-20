//! 通用面板几何与交互状态（从 `SessionChrome` 抽出，2026-12-20）。
//!
//! 三组不含业务身份的可复用件：
//! - [`ScrollPaneState`]：一个可滚面板的句柄 + 首帧几何量过标记 + 自绘滚动条拖动状态；
//! - [`SplitterState`]：可拖动分隔线（当前宽度 + 按下时的 `(鼠标 x, 宽度)`）；
//! - [`TabStripGeometry`] / [`TabDragState`]：横向标签带的实测几何与拖拽过程状态。
//!
//! 会话域只保留业务绑定（标签目标 `SessionId`、右键菜单目标等），底层几何都在这里。

use std::cell::Cell;
use std::rc::Rc;

use gpui::ScrollHandle;

use crate::scroll::DragState;

/// 一个可滚面板的全部通用状态（滚动位置 + 首帧几何标记 + 自己的滚动条拖动状态）。
pub(crate) struct ScrollPaneState {
    pub(crate) scroll: ScrollHandle,
    pub(crate) geom_settled: Cell<bool>,
    pub(crate) bar_drag: Rc<DragState>,
}

impl ScrollPaneState {
    pub(crate) fn new() -> Self {
        Self {
            scroll: ScrollHandle::new(),
            geom_settled: Cell::new(false),
            bar_drag: DragState::shared(),
        }
    }
}

/// 可拖动分隔线：当前宽度与拖动起手状态。
pub(crate) struct SplitterState {
    width: f32,
    drag: Option<(f32, f32)>,
}

impl SplitterState {
    pub(crate) fn new(width: f32) -> Self {
        Self { width, drag: None }
    }

    pub(crate) fn width(&self) -> f32 {
        self.width
    }

    pub(crate) fn set_width(&mut self, w: f32) {
        self.width = w;
    }

    /// 拖动起手状态：`(按下时的鼠标窗口 x, 按下时的宽度)`。
    pub(crate) fn drag(&self) -> Option<(f32, f32)> {
        self.drag
    }

    pub(crate) fn set_drag(&mut self, d: Option<(f32, f32)>) {
        self.drag = d;
    }

    pub(crate) fn begin_drag(&mut self, mouse_x: f32) {
        self.drag = Some((mouse_x, self.width));
    }
}

/// 标签拖拽过程状态：按下时的 x、是否已越过起手阈值。
#[derive(Clone, Copy, Debug)]
pub(crate) struct TabDragState {
    pub(crate) start_x: f32,
    pub(crate) moved: bool,
}

impl TabDragState {
    pub(crate) fn new(start_x: f32) -> Self {
        Self {
            start_x,
            moved: false,
        }
    }
}

/// 横向标签带的实测几何（窗口坐标，每帧由 `on_children_prepainted` 刷新）。
#[derive(Default)]
pub(crate) struct TabStripGeometry {
    /// 每个标签的 `(左边界, 宽度)`。
    bounds: Vec<(f32, f32)>,
    /// 标签栏顶边。
    top: f32,
    /// 标签栏下沿。
    bottom: f32,
}

impl TabStripGeometry {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn set_bounds(&mut self, bounds: Vec<(f32, f32)>, top: f32) {
        self.bounds = bounds;
        self.top = top;
    }

    pub(crate) fn set_bottom(&mut self, bottom: f32) {
        self.bottom = bottom;
    }

    pub(crate) fn bounds(&self) -> &[(f32, f32)] {
        &self.bounds
    }

    pub(crate) fn top(&self) -> f32 {
        self.top
    }

    pub(crate) fn bottom(&self) -> f32 {
        self.bottom
    }

    /// 菜单锚点：第 `pos` 个标签的左边界 + 标签条下沿；首帧没量到时退回 0。
    pub(crate) fn anchor(&self, pos: usize) -> (f32, f32) {
        Self::anchor_of(&self.bounds, self.bottom, pos)
    }

    pub(crate) fn anchor_of(bounds: &[(f32, f32)], strip_bottom: f32, pos: usize) -> (f32, f32) {
        (
            bounds.get(pos).map(|(left, _)| *left).unwrap_or(0.0),
            strip_bottom,
        )
    }

    /// 拖动中的目标下标（把被拖标签放到哪儿）。
    pub(crate) fn drop_target(&self, from: usize, start_x: f32, x: f32) -> usize {
        drop_target(&self.bounds, from, start_x, x)
    }
}

/// 拖动中的**目标下标**：把被拖标签放到哪儿（0..标签数-1，已扣除"它自己占的那一格"）。
///
/// 判据：把被拖标签当成真的跟着光标走，用它的左边缘比左邻居的中点、
/// 右边缘比右邻居的中点；越过中点就换位，左右各半格。
/// `start` 是按下时的光标 x（算"按在标签内的哪个偏移"，全程不变）。
pub(crate) fn drop_target(bounds: &[(f32, f32)], from: usize, start: f32, x: f32) -> usize {
    let Some(&(from_left, from_w)) = bounds.get(from) else {
        // 还没采到几何（首帧）：保持原位，别乱跳。
        return from;
    };
    let grab = start - from_left;
    let dragged_left = x - grab;
    let dragged_right = dragged_left + from_w;

    let mut to = 0usize;
    for (i, (left, w)) in bounds.iter().enumerate() {
        if i == from {
            continue;
        }
        let center = left + w / 2.0;
        let counted = if i < from {
            // 左边的：左边缘还在它中点右侧 → 我还没越过去，它仍排在我前面。
            dragged_left >= center
        } else {
            // 右边的：我的右边缘过了它中点 → 我已经越过它了。
            dragged_right > center
        };
        if counted {
            to += 1;
        }
    }
    to
}
