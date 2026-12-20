//! **会话管理域页级展示宿主**（SM-07）：主页树/最近网格与标签栏的 gpui 实体与几何。
//!
//! 只持窗口/控件句柄与业务绑定：滚动面板/分隔线/标签带几何已抽到 `foundation/pane.rs`
//! （2026-12-20）；本类型只留业务身份——标签拖拽的目标 `SessionId`、标签右键菜单开在哪条会话。
//! 不持业务现场（那些在 `HomeView` / 控制器）、不判可用性、不改库或宿主。

use crate::foundation::pane::{ScrollPaneState, SplitterState, TabDragState, TabStripGeometry};

pub(crate) struct SessionChrome {
    /// 会话树的滚动/几何/滚动条拖动状态。
    pub(in crate::session) tree: ScrollPaneState,
    /// 主页「最近会话」网格的滚动/几何/滚动条拖动状态。
    pub(in crate::session) recent: ScrollPaneState,
    /// 标签拖拽：`(哪条会话, 拖拽过程状态)`。
    pub(in crate::session) tab_drag: Option<(pc_core::command::SessionId, TabDragState)>,
    /// 拖拽中算出来的目标位置（0..标签数-1）。
    pub(in crate::session) tab_hover: Option<usize>,
    /// 标签带实测几何（边界/顶边/下沿）。
    pub(in crate::session) tab_strip: TabStripGeometry,
    /// 标签右键菜单开在哪条会话上（`None` = 没开；只存会话号，不存业务对象）。
    pub(in crate::session) tab_menu: Option<pc_core::command::SessionId>,
    /// 会话树宽度与拖动起手状态（逻辑像素）。
    ///
    /// 不用 `metrics.tree_width` 直接渲染：那个是**默认值**，一旦允许拖动，
    /// 渲染必须读"这条窗口此刻的宽度"，否则拖完一帧又跳回去。
    pub(in crate::session) tree_split: SplitterState,
}

impl SessionChrome {
    pub(crate) fn new(tree_width: f32) -> Self {
        Self {
            tree: ScrollPaneState::new(),
            recent: ScrollPaneState::new(),
            tab_drag: None,
            tab_hover: None,
            tab_strip: TabStripGeometry::new(),
            tab_menu: None,
            tree_split: SplitterState::new(tree_width),
        }
    }
}

// ---------- 跨出 session 域的门面方法（基座/壳层不直读字段） ----------
impl SessionChrome {
    pub(crate) fn tree_width(&self) -> f32 {
        self.tree_split.width()
    }

    pub(crate) fn set_tree_width(&mut self, w: f32) {
        self.tree_split.set_width(w);
    }

    pub(crate) fn tree_drag(&self) -> Option<(f32, f32)> {
        self.tree_split.drag()
    }

    pub(crate) fn set_tree_drag(&mut self, d: Option<(f32, f32)>) {
        self.tree_split.set_drag(d);
    }

    /// 会话树分隔线按下：记下当前鼠标 x 与树宽。
    pub(crate) fn begin_tree_drag(&mut self, mouse_x: f32) {
        self.tree_split.begin_drag(mouse_x);
    }

    pub(crate) fn tab_menu(&self) -> Option<pc_core::command::SessionId> {
        self.tab_menu
    }

    pub(crate) fn set_tab_menu(&mut self, id: Option<pc_core::command::SessionId>) {
        self.tab_menu = id;
    }

    pub(crate) fn take_tab_menu(&mut self) -> Option<pc_core::command::SessionId> {
        self.tab_menu.take()
    }
}

#[cfg(test)]
mod tests {
    use super::SessionChrome;

    #[test]
    fn each_scroll_bar_has_own_drag_state() {
        let c = SessionChrome::new(180.0);
        assert!(!std::rc::Rc::ptr_eq(&c.tree.bar_drag, &c.recent.bar_drag));
        assert!(c.tab_drag.is_none() && c.tab_strip.bounds().is_empty());
    }
}
