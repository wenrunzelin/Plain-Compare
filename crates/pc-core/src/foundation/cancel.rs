//! 任务与取消。
//!
//! 判据（见 `docs/CONVENTIONS.md` · 横切能力）：**长任务必须能中途取消，且取消后不留半成品。**
//! 旧栈的实测后果：复制十万个文件时点"取消"要等 8 秒才停——因为取消检查只写在
//! 整个循环外面，里面一次都没看。
//!
//! 三件事分开，各管一件事：
//!
//! - `CancelToken`：只回答"该不该停"。不含任务逻辑，可以被任意多的人共享。
//! - `TaskStatus`：只描述"做到哪了"。**不拼用户句子**——那走键表（§9.7）。
//! - `TaskOutcome`：只描述"怎么结束的"。取消时带回已完成的数量，
//!   这样界面能说"已取消，完成了 3/10"，而不是一句干巴巴的"已取消"。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// 取消信号。
///
/// `clone()` 得到的是**同一面旗**：子任务共享父任务的取消，
/// 所以取消一次就能让整棵任务树停下。
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// 置位。多次调用无副作用。
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }

    /// 该不该停。
    ///
    /// **每个批次都要查一次**，不是只在入口查——只在入口查就是旧栈那 8 秒的来源。
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

/// 任务当前处于什么状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Idle,
    Running {
        done: u64,
        total: u64,
    },
    /// 用户取消。带回已完成的数量——界面要说"完成了多少"，不是只说"取消了"。
    Cancelled {
        done: u64,
        total: u64,
    },
    Finished {
        done: u64,
        total: u64,
    },
}

impl TaskStatus {
    pub fn is_running(self) -> bool {
        matches!(self, Self::Running { .. })
    }

    pub fn is_done(self) -> bool {
        matches!(self, Self::Cancelled { .. } | Self::Finished { .. })
    }

    pub fn done(self) -> u64 {
        match self {
            Self::Idle => 0,
            Self::Running { done, .. }
            | Self::Cancelled { done, .. }
            | Self::Finished { done, .. } => done,
        }
    }

    pub fn total(self) -> u64 {
        match self {
            Self::Idle => 0,
            Self::Running { total, .. }
            | Self::Cancelled { total, .. }
            | Self::Finished { total, .. } => total,
        }
    }

    /// 百分比。总量为 0 时返回 `None` 而不是 0——
    /// "没法算"和"进度是 0"是两回事，混在一起进度条会显示 0% 卡住不动。
    pub fn percent(self) -> Option<u32> {
        let total = self.total();
        if total == 0 {
            return None;
        }
        Some(((self.done().saturating_mul(100)) / total).min(100) as u32)
    }

    /// 文案键。界面显示"进行中 / 已取消"走它，**不在这里拼句子**（§9.7）。
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Idle => crate::lang::keys::TASK_STATE_IDLE,
            Self::Running { .. } => crate::lang::keys::TASK_STATE_RUNNING,
            Self::Cancelled { .. } => crate::lang::keys::TASK_STATE_CANCELLED,
            Self::Finished { .. } => crate::lang::keys::TASK_STATE_FINISHED,
        }
    }

    /// 稳定键名，进 dump 与日志。
    pub fn key(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running { .. } => "running",
            Self::Cancelled { .. } => "cancelled",
            Self::Finished { .. } => "finished",
        }
    }
}

/// 任务怎么结束的。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskOutcome<T> {
    Finished(T),
    /// 取消时带回已完成数，供界面如实汇报。
    Cancelled {
        done: u64,
        total: u64,
    },
}

impl<T> TaskOutcome<T> {
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled { .. })
    }
}

/// 分批推进时，每批之间要让出控制权。
///
/// 批太大 → 取消要等一批跑完（旧栈 8 秒的成因）；批太小 → 调度开销盖过计算。
/// 这个数量是"一次计算可能花几十微秒"的量级，够细也够快。
pub const DEFAULT_BATCH: u64 = 2048;

/// 把一个总数切成批次，每批结束后调用方应检查取消并让出。
///
/// 这里只提供切分规则，不提供执行——执行要用哪个线程由上层决定
/// （本项目一律走 gpui 的执行器，**不许裸 `std::thread::spawn`**）。
pub fn batches(total: u64, batch: u64) -> impl Iterator<Item = (u64, u64)> {
    let batch = batch.max(1);
    let mut start = 0u64;
    std::iter::from_fn(move || {
        if start >= total {
            return None;
        }
        let end = (start + batch).min(total);
        let range = (start, end);
        start = end;
        Some(range)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_is_shared_between_clones() {
        let a = CancelToken::new();
        let b = a.clone();
        assert!(!b.is_cancelled());
        a.cancel();
        assert!(b.is_cancelled(), "clone 必须是同一面旗");
    }

    #[test]
    fn cancel_is_idempotent() {
        let t = CancelToken::new();
        t.cancel();
        t.cancel();
        assert!(t.is_cancelled());
    }

    #[test]
    fn separate_tokens_do_not_interfere() {
        let a = CancelToken::new();
        let b = CancelToken::new();
        a.cancel();
        assert!(!b.is_cancelled(), "两个独立任务不该互相取消");
    }

    #[test]
    fn percent_handles_zero_total() {
        // 总量 0 是"没法算"，不是"0%"。混在一起进度条会卡在 0%。
        assert_eq!(TaskStatus::Idle.percent(), None);
        assert_eq!(TaskStatus::Running { done: 0, total: 0 }.percent(), None);
    }

    #[test]
    fn percent_is_clamped_and_exact() {
        assert_eq!(
            TaskStatus::Running {
                done: 50,
                total: 200
            }
            .percent(),
            Some(25)
        );
        assert_eq!(
            TaskStatus::Finished {
                done: 100,
                total: 100
            }
            .percent(),
            Some(100)
        );
        // 异常数据也不该超过 100
        assert_eq!(
            TaskStatus::Running {
                done: 999,
                total: 100
            }
            .percent(),
            Some(100)
        );
    }

    #[test]
    fn cancelled_keeps_how_much_was_done() {
        let s = TaskStatus::Cancelled {
            done: 300,
            total: 1000,
        };
        assert!(s.is_done());
        assert!(!s.is_running());
        assert_eq!(s.done(), 300);
        assert_eq!(s.percent(), Some(30));
    }

    #[test]
    fn status_keys_are_stable() {
        assert_eq!(TaskStatus::Idle.key(), "idle");
        assert_eq!(TaskStatus::Running { done: 1, total: 2 }.key(), "running");
        assert_eq!(
            TaskStatus::Cancelled { done: 1, total: 2 }.key(),
            "cancelled"
        );
        assert_eq!(TaskStatus::Finished { done: 2, total: 2 }.key(), "finished");
    }

    #[test]
    fn batches_cover_the_whole_range_exactly_once() {
        let ranges: Vec<_> = batches(10_000, 2048).collect();
        assert_eq!(ranges.first().unwrap(), &(0, 2048));
        assert_eq!(ranges.last().unwrap().1, 10_000);
        // 首尾相接、不重不漏
        let mut cursor = 0;
        for (s, e) in &ranges {
            assert_eq!(*s, cursor, "批次之间有空洞或重叠");
            cursor = *e;
        }
        assert_eq!(cursor, 10_000);
    }

    #[test]
    fn batches_handle_edge_cases() {
        assert_eq!(batches(0, 100).count(), 0);
        assert_eq!(batches(5, 0).count(), 5, "batch=0 至少按 1 走，不能死循环");
        assert_eq!(batches(5, 100).collect::<Vec<_>>(), vec![(0, 5)]);
    }

    #[test]
    fn outcome_distinguishes_cancel() {
        let ok: TaskOutcome<u32> = TaskOutcome::Finished(7);
        assert!(!ok.is_cancelled());
        let stop: TaskOutcome<u32> = TaskOutcome::Cancelled { done: 3, total: 10 };
        assert!(stop.is_cancelled());
    }
}
