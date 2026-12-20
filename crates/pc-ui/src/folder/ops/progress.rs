//! 操作进度纯数据（O-02，自 `common/progress.rs` 外移）。
//!
//! `OpProgress` 只认「总量 / 已完成 / 当前项 / 取消旗」——不认识复制，
//! 复制、粘贴、删除共用；状态机持有它，窗口只读快照渲染与喂进度。
//! 本模块不依赖 gpui；绘制（`progress_block`）仍在 `common/progress.rs`。

use std::time::Instant;

use pc_core::CancelToken;

/// 一次操作的进度。**字段全是通用量**，与"复制"没有关系。
pub(crate) struct OpProgress {
    pub(crate) cancel: CancelToken,
    done: u64,
    total: u64,
    files_done: usize,
    files_total: usize,
    /// 正在处理的那一项（相对路径）。空串 = 还没开始。
    current: String,
    /// 实时速度（字节/秒）。
    speed: f64,
    last_at: Instant,
    last_bytes: u64,
}

impl OpProgress {
    pub fn new(cancel: CancelToken, total: u64, files_total: usize) -> Self {
        let now = Instant::now();
        Self {
            cancel,
            done: 0,
            total,
            files_done: 0,
            files_total,
            current: String::new(),
            speed: 0.0,
            last_at: now,
            last_bytes: 0,
        }
    }

    /// 喂一帧进度。`recalc_speed` 由调用方决定——只在**要重绘的那一帧**为真，
    /// 每帧都算会把采样间隔切得太碎，数字抖得没法看。
    pub fn update(
        &mut self,
        done: u64,
        total: u64,
        files_done: usize,
        files_total: usize,
        current: &str,
        recalc_speed: bool,
    ) {
        self.done = done;
        if total > 0 {
            self.total = total;
        }
        self.files_done = files_done;
        if files_total > 0 {
            self.files_total = files_total;
        }
        if !current.is_empty() {
            self.current = current.to_string();
        }
        if recalc_speed {
            let dt = self.last_at.elapsed().as_secs_f64();
            if dt > 0.05 {
                self.speed = self.done.saturating_sub(self.last_bytes) as f64 / dt;
                self.last_at = Instant::now();
                self.last_bytes = self.done;
            }
        }
    }

    /// 判据用的快照。**只报真实字段**，不报 `percent()` 这类推导值
    /// （dump 约定第 1 条）：推导值两边各算一遍就会漂。
    pub fn snapshot(&self) -> serde_json::Value {
        serde_json::json!({
            "bytes_done": self.done,
            "bytes_total": self.total,
            "files_done": self.files_done,
            "files_total": self.files_total,
            "current": self.current,
            "speed": self.speed.round(),
            "cancelled": self.cancel.is_cancelled(),
        })
    }

    pub fn percent(&self) -> u32 {
        if self.total == 0 {
            return 0;
        }
        ((self.done.min(self.total) * 100) / self.total) as u32
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    pub fn done(&self) -> u64 {
        self.done
    }

    pub fn total(&self) -> u64 {
        self.total
    }

    pub fn files_done(&self) -> usize {
        self.files_done
    }

    pub fn files_total(&self) -> usize {
        self.files_total
    }

    pub fn current(&self) -> &str {
        &self.current
    }

    pub fn speed(&self) -> f64 {
        self.speed
    }
}
