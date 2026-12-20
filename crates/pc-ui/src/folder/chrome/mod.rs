//! **页级每会话宿主**（P-01 / P-05）：gpui 控件实体、对话框句柄与浮层现场随会话持有，不放 Shell 单槽。
//!
//! 当前收拢：
//! - 行内改名 `TextField` 实体与焦点两帧状态（`rename_edit`）；纯现场 `InlineRename` 归视图；
//! - 比较表滚动句柄与拖动/首帧/渲染计数（`compare_*`）；
//! - 查找框实体（`find_box`）；
//! - 三个操作框窗口句柄（`copy_window` / `align_window` / `exact_window`）；
//! - 浮层现场（右键菜单、工具栏下拉、地址栏 MRU / 左右菜单、工具栏悬停）。

use std::cell::Cell;
use std::rc::Rc;

use crate::compare::Side;
use crate::folder::ctx_menu::CtxState;
use crate::selection::{SelSide, Selection};

/// 文件夹表格正在进行的鼠标拖选（鼠标按下起、松开止；按会话一份，切会话自然隔离）。
///
/// **同一次操作只在一侧**：起点落在哪一侧，`side` 就锁成哪一侧；松手时若指针
/// 已经跨到另一栏（或中途跨栏未回来），这次拖选判无效，恢复按下前的选中快照。
#[derive(Clone)]
pub(crate) struct CompareDrag {
    /// 起点所在侧（也是这次拖选唯一允许的侧）。
    pub side: SelSide,
    /// 起点类型：行内按下（锚点行下标）或列表空白处拉框。
    pub kind: CompareDragKind,
    /// 按下时的窗口坐标（空白框选按 `[start_y, 当前 y]` 求交行区间；矩形反馈用 x/y）。
    pub start_x: f32,
    pub start_y: f32,
    /// 当前窗口坐标（空白框选画矩形反馈用）。
    pub cur_x: f32,
    pub cur_y: f32,
    /// 已经应用的 `(lo, hi)`；相同就不再碰选中集（避免每像素触发一次统计重算）。
    pub last_range: Option<(usize, usize)>,
    /// 按下前的选中快照（跨栏失效时原样恢复）。
    pub before: Selection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CompareDragKind {
    /// 从第 `anchor` 行按下起拖：选 `anchor..=当前行` 的连续区间。
    Row { anchor: usize },
    /// 从列表空白处按下起拖：按矩形覆盖的纵向区间选行。
    Blank,
}

/// 每会话页级宿主。
pub(crate) struct FolderChrome {
    /// 行内改名输入框实体 + 目标参数 + 焦点两帧状态（视图里的 `InlineRename` 是纯现场）。
    pub(in crate::folder) rename_edit: Option<crate::folder::ops::RenameEdit>,
    /// 比较表滚动句柄（`uniform_list` 的偏移状态；不 Clone，按会话各持一份）。
    pub(in crate::folder) compare_scroll: gpui::UniformListScrollHandle,
    /// 比较表滚动条拖动状态。
    pub(in crate::folder) compare_bar_drag: Rc<crate::scroll::DragState>,
    /// 比较表滚动几何首帧补画标记。
    pub(in crate::folder) compare_geom_settled: Cell<bool>,
    /// 本帧表格实际构造的行数（虚拟化指标）。
    pub(in crate::folder) compare_rows_rendered: Rc<Cell<usize>>,
    /// 比较表当前鼠标拖选状态（按下起、松开止）。
    pub(in crate::folder) compare_drag: Option<CompareDrag>,
    /// 查找框实体（懒建）。
    pub(in crate::folder) find_box: Option<gpui::Entity<crate::input::TextField>>,
    /// 三个操作弹窗的句柄宿主（窗口层归 O，页级宿主只持存储）。
    pub(in crate::folder) windows: crate::folder::ops::OpWindows,
    /// 表格右键菜单现场。
    pub(in crate::folder) ctx_menu: Option<CtxState>,
    /// 右键菜单里展开的是第几个父项。
    pub(in crate::folder) ctx_sub: Option<usize>,
    /// 上一次右键点中的侧别。
    pub(in crate::folder) ctx_side: Side,
    /// 「差别▾」下拉开着的位置。
    pub(in crate::folder) filter_flyout: Option<(f32, f32)>,
    /// 地址栏 MRU 下拉开着的位置与归属侧。
    pub(in crate::folder) mru_flyout: Option<(f32, f32, Side)>,
    /// 行号地址旁「左 / 右」下拉开着的位置。
    pub(in crate::folder) addr_menu: Option<(f32, f32)>,
    /// 工具栏悬停按钮下标。
    pub(in crate::folder) tip_hover: Option<usize>,
}

impl FolderChrome {
    pub(crate) fn new() -> Self {
        Self {
            rename_edit: None,
            compare_scroll: gpui::UniformListScrollHandle::new(),
            compare_bar_drag: crate::scroll::DragState::shared(),
            compare_geom_settled: Cell::new(false),
            compare_rows_rendered: Rc::new(Cell::new(0)),
            compare_drag: None,
            find_box: None,
            windows: crate::folder::ops::OpWindows::new(),
            ctx_menu: None,
            ctx_sub: None,
            ctx_side: Side::Left,
            filter_flyout: None,
            mru_flyout: None,
            addr_menu: None,
            tip_hover: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::compare::CompareDoc;
    use pc_core::command::ModuleKind;

    /// P-01：页级宿主随会话持有——两条会话的滚动/渲染/实体槽互不共享。
    #[test]
    fn each_session_owns_its_chrome_slot() {
        let a = CompareDoc::new(ModuleKind::Folder);
        let b = CompareDoc::new(ModuleKind::Folder);
        assert!(!std::rc::Rc::ptr_eq(&a.chrome.compare_scroll.0, &b.chrome.compare_scroll.0));
        assert!(!std::rc::Rc::ptr_eq(
            &a.chrome.compare_rows_rendered,
            &b.chrome.compare_rows_rendered
        ));
        assert!(!std::rc::Rc::ptr_eq(&a.chrome.compare_bar_drag, &b.chrome.compare_bar_drag));
        assert!(a.chrome.find_box.is_none() && a.chrome.ctx_menu.is_none());
        assert!(a.chrome.compare_drag.is_none());
        assert!(a.chrome.windows.copy.is_none() && a.chrome.windows.align.is_none());
        assert!(a.chrome.windows.exact.is_none());
    }
}
