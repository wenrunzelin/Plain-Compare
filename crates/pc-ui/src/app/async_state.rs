//! **异步作业在途计数与"静止"判据**（2026-12-19 异步验收；2026-12-20 归 `app/`）：
//! `--dump-state` 走真实 UI 异步路径时，主线程按"阶段 + 静止屏障"等后台做完再写快照。
//!
//! 这里只提供两件壳层查询：
//! - `pending_async_enter / leave`：预演 / 改名 / 分段刷新 / 操作执行 / 配置落盘等
//!   "壳层里不能从文档状态直接看出来"的后台任务计数；
//! - `async_busy`：把计数、文档在途状态（校验/扫描/升级/投影/文本 IO）、文本壳层
//!   在途队列与三个操作窗执行段合起来判"还有没有事没做完"。

use gpui::*;

use crate::Shell;

impl Shell {
    /// 记一笔在途异步作业（与 `pending_async_leave` 成对）。
    pub(crate) fn pending_async_enter(&mut self) {
        self.folder_diag.enter_async();
    }

    /// 一笔在途异步作业结束。
    pub(crate) fn pending_async_leave(&mut self) {
        self.folder_diag.leave_async();
    }

    /// 是否还有在途异步作业（真 = 继续等；假 = 已静止）。
    pub(crate) fn async_busy(&mut self, cx: &mut Context<Self>) -> bool {
        if self.folder_diag.pending_async_count() > 0 {
            return true;
        }
        // 文本页壳层在途：打开/重载、保存、外部改动探测。
        if self.text_shell.has_inflight() {
            return true;
        }
        // 任意文档：路径校验、扫描、升级验证、投影、文本视图 IO 在途。
        for (_, d) in self.session.docs() {
            if d.probing() || d.tree_jobs_busy() {
                return true;
            }
            if let Some(v) = d.text_view_ref() {
                if v.read(cx).page().is_io_busy() {
                    return true;
                }
            }
        }
        // 三个操作窗：执行段在跑（读窗口实体，不另存一份忙标志）。
        let (copy, align, exact) = match self.active_doc() {
            Some(d) => (
                d.op_handle_copy(),
                d.op_handle_align(),
                d.op_handle_exact(),
            ),
            None => (None, None, None),
        };
        if let Some(h) = copy {
            if h.update(cx, |v, _w, _cx| v.is_running()).unwrap_or(false) {
                return true;
            }
        }
        if let Some(h) = align {
            if h.update(cx, |v, _w, _cx| v.is_running()).unwrap_or(false) {
                return true;
            }
        }
        if let Some(h) = exact {
            if h.update(cx, |v, _w, _cx| v.is_running()).unwrap_or(false) {
                return true;
            }
        }
        false
    }
}
