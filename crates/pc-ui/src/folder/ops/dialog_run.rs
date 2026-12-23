//! **操作对话框的后台执行编排**（P-03 自窗口外移）：窗口只渲染状态机快照、转发按钮；
//! 后台执行、进度通道回推、节流与终态回调集中在 `dialog_run`（页级，可用 gpui 执行器）。
//!
//! 状态机仍归 `folder/ops`（`CopyTxn` / `AlignTxn`，无 gpui）；这里只按它给出的作业
//! 调 `pc_core` 执行函数，**不改状态机**。同步入口供 dump 模式走同一份执行代码。

use std::time::{Duration, Instant};

use gpui::*;
use pc_core::{CancelToken, CopyProgress, CopyReport};
use pc_platform::StandardOpFs;

use crate::folder::ops::align_txn::{AlignJob, AlignResult, AlignStart};
use crate::folder::ops::copy_txn::CopyJob;

/// 进度节流间隔：十万个小文件时每字节 notify 会把界面压死。
const PAINT_INTERVAL: Duration = Duration::from_millis(100);

/// 一个后台作业带进度通道的统一编排：窗口只需给"工作闭包 / 进度回调 / 终态回调"。
fn spawn_throttled<V, R>(
    cx: &mut Context<V>,
    work: impl FnOnce(&mut dyn FnMut(CopyProgress)) -> R + Send + 'static,
    mut on_progress: impl FnMut(&mut V, &CopyProgress, bool) -> bool + 'static,
    on_done: impl FnOnce(&mut V, R, &mut Context<V>) + 'static,
) where
    V: 'static,
    R: Send + 'static,
{
    let (tx, rx) = smol::channel::unbounded::<CopyProgress>();
    let task = cx.background_executor().spawn(async move {
        let mut on = |p: CopyProgress| {
            // 满了就丢：进度是"可以丢"的信息，不许因为界面看不过来堵住执行。
            let _ = tx.try_send(p);
        };
        work(&mut on)
    });

    // 进度：事件驱动 + 节流（只有到了要画的那一帧才 notify）。
    let progress = cx.spawn(async move |this, cx| {
        let mut last_paint = Instant::now();
        while let Ok(p) = rx.recv().await {
            let paint = last_paint.elapsed() >= PAINT_INTERVAL;
            let alive = this
                .update(cx, |view, cx| {
                    let alive = on_progress(view, &p, paint);
                    if alive && paint {
                        cx.notify();
                    }
                    alive
                })
                .unwrap_or(false);
            if !alive {
                break;
            }
            if paint {
                last_paint = Instant::now();
            }
        }
    });

    cx.spawn(async move |this, cx| {
        let result = task.await;
        progress.detach();
        let _ = this.update(cx, |view, cx| on_done(view, result, cx));
    })
    .detach();
}

/// 同步跑一次复制作业（dump 模式用；与后台路径共用同一执行函数）。
pub(crate) fn run_copy_job_sync(
    job: CopyJob,
    on: &mut dyn FnMut(CopyProgress),
) -> CopyReport {
    let stamp = pc_platform::fs_write::stamp_for_name(pc_platform::fs_write::now_secs());
    let fs = StandardOpFs::new();
    pc_core::execute_copy_items_with_backup(
        &fs,
        &job.src_root,
        &job.dst_root,
        &job.items,
        job.mode,
        &stamp,
        &job.cancel,
        on,
        job.prerelease,
        job.backup_before_copy,
    )
}

/// 启动复制后台作业：进度回 `on_progress`，终态回 `on_done`（窗口只负责转发进状态机）。
pub(crate) fn spawn_copy_job<V: 'static>(
    cx: &mut Context<V>,
    job: CopyJob,
    on_progress: impl FnMut(&mut V, &CopyProgress, bool) -> bool + 'static,
    on_done: impl FnOnce(&mut V, CopyReport, &mut Context<V>) + 'static,
) {
    let stamp = pc_platform::fs_write::stamp_for_name(pc_platform::fs_write::now_secs());
    spawn_throttled(
        cx,
        move |on| {
            let fs = StandardOpFs::new();
            pc_core::execute_copy_items_with_backup(
                &fs,
                &job.src_root,
                &job.dst_root,
                &job.items,
                job.mode,
                &stamp,
                &job.cancel,
                on,
                job.prerelease,
                job.backup_before_copy,
            )
        },
        on_progress,
        on_done,
    );
}

/// 执行对齐类作业（粘贴 / 删除）的共用体：后台与同步两条路都调它。
fn run_align_job(
    job: &AlignJob,
    cancel: &CancelToken,
    stamp: &str,
    on: &mut dyn FnMut(CopyProgress),
) -> AlignResult {
    let fs = StandardOpFs::new();
    match job {
        AlignJob::Paste {
            src_root,
            dst_root,
            items,
            dest,
            is_cut,
            prune_dirs,
        } => AlignResult::Paste(pc_core::align_ops::execute_paste_with_prune(
            &fs,
            src_root,
            dst_root,
            items,
            dest,
            *is_cut,
            prune_dirs,
            stamp,
            cancel,
            on,
        )),
        AlignJob::Delete {
            roots,
            root,
            items,
            prune_dirs,
            mode,
        } => AlignResult::Delete(pc_core::align_ops::execute_delete_with_prune(
            &fs,
            (&roots.0, &roots.1),
            root,
            items,
            prune_dirs,
            *mode,
            cancel,
            on,
        )),
    }
}

/// 同步跑一次对齐作业（dump 模式用）。
pub(crate) fn run_align_job_sync(
    start: AlignStart,
    on: &mut dyn FnMut(CopyProgress),
) -> AlignResult {
    let stamp = pc_platform::fs_write::stamp_for_name(pc_platform::fs_write::now_secs());
    run_align_job(&start.job, &start.cancel, &stamp, on)
}

/// 启动对齐后台作业（粘贴 / 删除）。
pub(crate) fn spawn_align_job<V: 'static>(
    cx: &mut Context<V>,
    start: AlignStart,
    on_progress: impl FnMut(&mut V, &CopyProgress, bool) -> bool + 'static,
    on_done: impl FnOnce(&mut V, AlignResult, &mut Context<V>) + 'static,
) {
    let stamp = pc_platform::fs_write::stamp_for_name(pc_platform::fs_write::now_secs());
    spawn_throttled(
        cx,
        move |on| run_align_job(&start.job, &start.cancel, &stamp, on),
        on_progress,
        on_done,
    );
}

// ---------------------------------------------------------------- 精确比较

/// 精确比较后台线程推回界面的两类事件。
pub(crate) enum ExactEv {
    /// 正在算第 `file` 个文件的第 `done/total` 个字节。
    Progress { file: usize, done: u64, total: u64 },
    /// 一个文件算完了，摘要先出来（`which` = 0 左 / 1 右）。
    Partial { which: usize, hex: String },
}

/// 启动一条精确比较作业：进度节流 80ms，摘要到达不节流；终态回 `on_done`。
pub(crate) fn spawn_exact_job<V: 'static>(
    cx: &mut Context<V>,
    job: crate::folder::ops::exact_txn::ExactJob,
    mut on_event: impl FnMut(&mut V, ExactEv) + 'static,
    on_done: impl FnOnce(&mut V, pc_core::exact::ExactVerdict, &mut Context<V>) + 'static,
) {
    let crate::folder::ops::exact_txn::ExactJob {
        method,
        paths,
        cancel,
    } = job;
    let [a, b] = paths;
    let (tx, rx) = smol::channel::unbounded::<ExactEv>();
    let task = cx.background_executor().spawn(async move {
        crate::folder::ops::exact_dialog::compute_verdict(
            method,
            &a,
            &b,
            &cancel,
            &mut |file, done, total| {
                let _ = tx.try_send(ExactEv::Progress { file, done, total });
            },
            &mut |which, hex| {
                let _ = tx.try_send(ExactEv::Partial {
                    which,
                    hex: hex.to_string(),
                });
            },
        )
    });

    let progress = cx.spawn(async move |this, cx| {
        let mut last_paint = Instant::now();
        while let Ok(ev) = rx.recv().await {
            let is_progress = matches!(ev, ExactEv::Progress { .. });
            // 进度事件很密（每 64KiB 一条），节流到 80ms 一帧；
            // 摘要只来两次，不节流（晚一帧都显得没反应）。
            let paint = !is_progress || last_paint.elapsed() >= Duration::from_millis(80);
            let alive = this
                .update(cx, |view, cx| {
                    on_event(view, ev);
                    if paint {
                        cx.notify();
                    }
                })
                .is_ok();
            if !alive {
                break;
            }
            if is_progress && paint {
                last_paint = Instant::now();
            }
        }
    });

    cx.spawn(async move |this, cx| {
        let verdict = task.await;
        progress.detach();
        let _ = this.update(cx, |view, cx| on_done(view, verdict, cx));
    })
    .detach();
}
