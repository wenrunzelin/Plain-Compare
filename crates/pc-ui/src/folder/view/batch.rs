//! 后台批次合入视图（M7）：实时行归并、恢复快照落地、过滤切换与行集重置。
//!
//! 只管视图模型自己的状态（`rows`/`expanded`/`filter`/`sel`/`counts`）；
//! 起线程、通道、进度节流、滚动句柄、日志与 `cx.notify()` 留在 Shell。

use std::collections::HashSet;
use std::sync::Arc;

use pc_core::ViewFilter;

use super::rows::row_from_live;
use super::{FolderView, PendingRestore};

impl FolderView {
    /// 收一批「边扫边吐」的实时行，按展开态过滤可见性、按上限截断后追到行集里（M7）。
    ///
    /// 三条口径：
    /// - **前序**：建树吐的就是最终顺序（父在子前），这里只追加、不排序；
    /// - **折叠的目录不显示子项**：用一个"祖先是否展开"的栈配合 depth 判断；
    /// - 上限 `cap` 行：再多就是给主线程添堵，进度条已经能说明问题了。
    ///
    /// `live_started` / `live_stack` 是树门面的扫描作业现场（调用方借入）。
    /// 返回 `(before_len, appended)`；`appended == 0` = 这批没有可显示的新行。
    pub(crate) fn append_live_batch(
        &mut self,
        rows: Vec<pc_core::LiveRow>,
        live_started: &mut bool,
        live_stack: &mut Vec<bool>,
        cap: usize,
    ) -> (usize, usize) {
        if !*live_started {
            *live_started = true;
            self.rows = Arc::new(Vec::new());
        }
        let mut room = cap.saturating_sub(self.rows.len());
        let mut fresh: Vec<crate::table::RowVM> = Vec::new();
        for lr in rows {
            let d = lr.depth as usize;
            if live_stack.len() > d {
                live_stack.truncate(d);
            }
            let open = self.expanded.contains(&lr.node);
            let visible = live_stack.iter().all(|v| *v);
            if visible && room > 0 {
                fresh.push(row_from_live(&lr, open));
                room -= 1;
            }
            if lr.node.is_dir {
                live_stack.push(open);
            }
        }
        let before = self.rows.len();
        if fresh.is_empty() {
            return (before, 0);
        }
        Arc::make_mut(&mut self.rows).extend(fresh);
        (before, self.rows.len() - before)
    }

    /// 刷新现场落地：按存活行身份恢复选中与光标（M7）。
    ///
    /// 滚动位置、日志与通知留在 Shell（那块现场在宿主/日志里，不在视图模型）。
    pub(crate) fn restore_from(
        &mut self,
        r: PendingRestore,
        alive: &HashSet<(String, &'static str)>,
    ) {
        self.sel.restore(r.items, r.cursor, alive);
    }

    /// 换视图过滤器：同值不动；真换了就清空旧行，由调用方重投影（M7）。
    ///
    /// 这里**只清行、不动树**：过滤是纯内存操作，不用重扫磁盘。
    pub(crate) fn apply_filter(&mut self, filter: ViewFilter) -> bool {
        if self.filter == filter {
            return false;
        }
        self.filter = filter;
        self.rows = Arc::new(Vec::new());
        true
    }

    /// 新投影开始：行集整体作废（不按 `rel_path` 猜映射——重排后同一路径可能已是另一个条目）。
    pub(crate) fn begin_projection(&mut self) {
        self.sel.clear();
    }

    /// 清空行集与计数（首次载入取消 / 重置用；M7）。
    pub(crate) fn reset_rows(&mut self) {
        self.rows = Arc::new(Vec::new());
        self.counts = pc_core::Counts::default();
    }
}
