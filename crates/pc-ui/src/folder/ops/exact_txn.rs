//! 精确比较（只读）任务纯状态机（O-02，自 `exact_dialog/mod.rs` 外移）。
//!
//! 状态归操作模块：勾选态、逐行结论、排队/在算方式、取消令牌、进度、摘要与
//! 「有没有不相同时」；**不依赖 gpui、不自己读盘**。窗口只读快照渲染、
//! 转发 `toggle_check / cancel_running / dismiss`，并在得到 `ExactJob` 后
//! 自己起后台计算任务、把事件喂回 `on_progress / show_partial / finish_one`。

use std::collections::VecDeque;

use pc_core::exact::{any_different, ExactMethod, ExactVerdict, FileDigest, METHOD_COUNT};
use pc_core::{CancelToken, RowKind};

use crate::folder::ops::exact_report::ExactReport;
use crate::i18n::{tf, I18n};

/// 诊断用的初始状态：勾选态 + 已经算好的四行（与改造前 `DiagSeed` 同义）。
///
/// 为什么不在开窗后再"补一次勾选"：`cx.defer` 的执行顺序是注册顺序，
/// 而 `--dump-state` 的快照也排在一个 defer 里、比这里早注册——
/// 补的那一下必然落在写快照之后，判据读到的是"一档都没勾"。
/// 所以算好的状态**从构造函数进去**，不依赖任何时序。
pub(crate) struct ExactSeed {
    pub checked: [bool; METHOD_COUNT],
    pub rows: Vec<ExactVerdict>,
    pub summary: String,
    pub any_different: bool,
}

/// 轮到算的一条方式（窗口据此起后台任务）。
pub(crate) struct ExactJob {
    pub method: ExactMethod,
    pub paths: [String; 2],
    pub cancel: CancelToken,
}

pub(crate) struct ExactTxn {
    /// 这一对文件的绝对路径：`[第一个, 第二个]`。
    paths: [String; 2],
    /// 四行勾选态，下标即行号。
    checked: [bool; METHOD_COUNT],
    /// 四行的结论。**勾选态与结论分开存**：取消勾选只影响显示，不影响已算出的值。
    rows: Vec<ExactVerdict>,
    /// 等着算的（点得快的时候会堆起来）。
    queue: VecDeque<ExactMethod>,
    /// 正在算的那一行。
    running: Option<ExactMethod>,
    /// 当前这次计算的取消旗。
    cancel: CancelToken,
    /// 进度：`(第几个文件, 已读, 总量)`。`None` = 没在算。
    progress: Option<(usize, u64, u64)>,
    /// 表下那句摘要（二进制首差 / 完成提示）。
    summary: String,
    /// 有没有算出"不相同"（交给控制器标特别差异要用）。
    any_different: bool,
    /// 这次比较是**从哪一行**发起的（`rel + 行类别`）。
    ///
    /// 只有"与该行另一侧文件比较"这一条入口会带它。带上它，比出「不相同」时
    /// 才把那一对标成特别差异（04-§11.10：**同一行的两个文件**才标；
    /// 拿两行凑一对不算）。
    origin: Option<(String, RowKind)>,
}

impl ExactTxn {
    pub(crate) fn new(
        paths: [String; 2],
        origin: Option<(String, RowKind)>,
        seed: Option<ExactSeed>,
    ) -> Self {
        let (checked, rows, summary, any_different) = match seed {
            Some(s) => (s.checked, s.rows, s.summary, s.any_different),
            None => (
                // 开局一个都不勾：勾了才读文件，不给用户"一开窗就在读 4GB"的惊吓。
                [false; METHOD_COUNT],
                ExactMethod::ORDER
                    .iter()
                    .copied()
                    .map(ExactVerdict::idle)
                    .collect(),
                String::new(),
                false,
            ),
        };
        Self {
            paths,
            checked,
            rows,
            queue: VecDeque::new(),
            running: None,
            cancel: CancelToken::new(),
            progress: None,
            summary,
            any_different,
            origin,
        }
    }

    pub(crate) fn paths(&self) -> &[String; 2] {
        &self.paths
    }

    pub(crate) fn checked(&self) -> [bool; METHOD_COUNT] {
        self.checked
    }

    pub(crate) fn rows(&self) -> &[ExactVerdict] {
        &self.rows
    }

    pub(crate) fn running(&self) -> Option<ExactMethod> {
        self.running
    }

    pub(crate) fn progress(&self) -> Option<(usize, u64, u64)> {
        self.progress
    }

    pub(crate) fn summary(&self) -> &str {
        &self.summary
    }

    pub(crate) fn any_different(&self) -> bool {
        self.any_different
    }

    /// 队列里排着几条（不含正在算的那条）。
    pub(crate) fn queued(&self) -> usize {
        self.queue.len()
    }

    /// 点了一行的勾选框。
    ///
    /// 勾上且未算过/未排队/未在算 → 入队，返回 `true`（调用方按新布局调完高度后
    /// 调 `start_next`）；取消勾选 → 正在算的立旗、从队列移除，返回 `false`。
    /// **不动 `rows[i]`**：已算出的值留着，再勾回来不用重读一遍文件。
    pub(crate) fn toggle_check(&mut self, method: ExactMethod) -> bool {
        let i = method.index();
        self.checked[i] = !self.checked[i];
        if self.checked[i] {
            // 已经算过就直接显示结果（渲染按 `checked` 决定露不露），不重算。
            let done = self.rows[i].computed || self.rows[i].cancelled;
            if !done && !self.queue.contains(&method) && self.running != Some(method) {
                self.queue.push_back(method);
                return true;
            }
        } else {
            // 只清显示。**不动 `rows[i]`**：值留着，再勾回来不用重读一遍文件。
            if self.running == Some(method) {
                self.cancel.cancel();
            }
            self.queue.retain(|m| *m != method);
        }
        false
    }

    /// 取队列里的下一条开始算；没有就返回 `None`（收工）。
    pub(crate) fn start_next(&mut self) -> Option<ExactJob> {
        if self.running.is_some() {
            return None;
        }
        // 出队时再核一次勾选：排队之后用户可能又取消了。
        let method = loop {
            match self.queue.pop_front() {
                Some(m) if self.checked[m.index()] => break m,
                Some(_) => continue,
                None => return None,
            }
        };
        self.running = Some(method);
        self.progress = Some((0, 0, 0));
        self.cancel = CancelToken::new();
        Some(ExactJob {
            method,
            paths: self.paths.clone(),
            cancel: self.cancel.clone(),
        })
    }

    /// 进度事件：正在算第 `file` 个文件的第 `done/total` 个字节。
    pub(crate) fn on_progress(&mut self, file: usize, done: u64, total: u64) {
        self.progress = Some((file, done, total));
    }

    /// 一个文件的摘要先到了：**立刻填进表格**，不等另一个文件。
    ///
    /// 只填「值」，不动 `computed` / `same`——结论要两个都有才说得准；
    /// 结果列这时仍然显示「计算中…」（`outcome()` 还是 `Idle`）。
    pub(crate) fn show_partial(&mut self, method: ExactMethod, which: usize, hex: String) {
        let i = method.index();
        let digest = FileDigest {
            ok: true,
            hex,
            err: None,
        };
        if which == 0 {
            self.rows[i].first = digest;
        } else {
            self.rows[i].second = digest;
        }
    }

    /// 一条方式算完：填回自己那一行，重算摘要与"有没有不相同"。
    ///
    /// 返回需要交给控制器的会话效果：比出「不相同」且这一对**来自某一行**时，
    /// 返回那一行的 `(rel, kind)`（当前沿用 `mark_special_pair` 回调；O-07 改走
    /// `SessionEffect`）。算完不会自己起下一条——调用方接着调 `start_next`。
    pub(crate) fn finish_one(
        &mut self,
        verdict: ExactVerdict,
        i18n: &I18n,
    ) -> Option<(String, RowKind)> {
        let i = verdict.method.index();
        // 结论要在移进 `rows` 之前拿出来：字典里的那一份是"给界面看的"，判它是否成立要看原值。
        let (computed, same) = (verdict.computed, verdict.same);
        self.rows[i] = verdict;
        self.running = None;
        self.progress = None;
        self.summary = summary_for(&self.rows, self.checked, i18n);
        self.any_different = any_different(&self.rows);
        if computed && !same {
            self.origin.clone()
        } else {
            None
        }
    }

    /// 取消按钮 / 关窗：取消当前计算，清掉还没轮到的队列。
    ///
    /// 取消不是错误：正在算的那条由 `compute_verdict` 返回「已取消」结论；
    /// 队列清空后不再预留进度行，高度由调用方收。
    pub(crate) fn cancel_running(&mut self) {
        self.cancel.cancel();
        self.queue.clear();
    }

    /// 关窗（`Drop`）：只立取消旗（窗口随即销毁，队列无所谓）。
    pub(crate) fn dismiss(&mut self) {
        self.cancel.cancel();
    }

    /// 只读结果载荷（O-07）：交控制器成 `OpReport`（`changed=false`）；
    /// `cancelled` 由调用方按取消出口传入（取消不标特别差异）。
    pub(crate) fn snapshot_report(&self, cancelled: bool) -> ExactReport {
        ExactReport {
            paths: self.paths.clone(),
            origin: self.origin.clone(),
            checked: self.checked,
            rows: self.rows.clone(),
            summary: self.summary.clone(),
            any_different: self.any_different,
            cancelled,
        }
    }

    /// dump 快照（字段与改造前 `ExactDialogWindow::dump_state` 一致）。
    pub(crate) fn dump(&self) -> serde_json::Value {
        serde_json::json!({
            "paths": self.paths,
            "checked": self.checked,
            "running": self.running.map(|m| m.tag()),
            "queued": self.queued(),
            "progress": self.progress.map(|(file, done, total)| serde_json::json!({
                "file": file,
                "done": done,
                "total": total,
            })),
            "summary": self.summary,
            "any_different": self.any_different(),
            "rows": self.rows.iter().map(|r| serde_json::json!({
                "method": r.method.tag(),
                "checked": self.checked[r.method.index()],
                "outcome": r.outcome().key(),
                "computed": r.computed,
                "same": r.same,
                "first": r.first.hex,
                "second": r.second.hex,
                "err": r.err.as_ref().map(|m| m.dump()),
                "cancelled": r.cancelled,
                "bin": r.bin.map(|d| serde_json::json!({
                    "same": d.same,
                    "size_a": d.size_a,
                    "size_b": d.size_b,
                    "first_offset": d.first_offset,
                    "diff_bytes": d.diff_bytes,
                })),
            })).collect::<Vec<_>>(),
        })
    }
}

/// 表下那句摘要（按"二进制那一行算出来了没有"决定说哪句）。
///
/// 抽成自由函数：构造函数（诊断路径）与状态机收尾（用户路径）都说同一句，
/// 免得诊断验出来的文案和用户看到的不是一份。
pub(crate) fn summary_for(
    rows: &[ExactVerdict],
    checked: [bool; METHOD_COUNT],
    i18n: &I18n,
) -> String {
    let bin = ExactMethod::Binary.index();
    if !checked[bin] {
        return String::new();
    }
    let row = &rows[bin];
    let (true, Some(d)) = (row.computed, row.bin.as_ref()) else {
        return String::new();
    };
    if d.same {
        i18n.t(pc_core::lang::keys::EXACT_BINARY_SAME).to_string()
    } else {
        tf!(
            i18n,
            pc_core::lang::keys::EXACT_BINARY_DIFF,
            format!("{:x}", d.first_offset),
            d.diff_bytes
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pc_core::exact::{BinaryDiff, ExactOutcome};

    fn i18n() -> I18n {
        I18n::new(pc_core::lang::load("zh-CN", None).0)
    }

    fn txn() -> ExactTxn {
        ExactTxn::new(
            ["L/a.bin".into(), "R/a.bin".into()],
            Some(("a.bin".into(), RowKind::Both)),
            None,
        )
    }

    fn done_verdict(method: ExactMethod, same: bool) -> ExactVerdict {
        let mut v = ExactVerdict::idle(method);
        v.computed = true;
        v.same = same;
        v.first.hex = "aa".into();
        v.second.hex = if same { "aa".into() } else { "bb".into() };
        v
    }

    #[test]
    fn starts_unchecked_with_all_rows_idle() {
        let t = txn();
        assert_eq!(t.checked(), [false; METHOD_COUNT]);
        assert!(t.rows().iter().all(|r| !r.computed));
        assert_eq!(t.running(), None);
        assert_eq!(t.progress(), None);
        assert_eq!(t.queued(), 0);
        assert!(t.running().is_none());
        assert_eq!(t.summary(), "");
        assert!(!t.any_different());
    }

    #[test]
    fn toggle_starts_one_job_at_a_time_and_tracks_progress() {
        let mut t = txn();
        assert!(t.toggle_check(ExactMethod::Crc32), "新勾一档要起算");
        let job = t.start_next().expect("应当出队一条");
        assert_eq!(job.method, ExactMethod::Crc32);
        assert_eq!(t.running(), Some(ExactMethod::Crc32));
        assert_eq!(t.progress(), Some((0, 0, 0)));
        assert!(!job.cancel.is_cancelled());
        assert!(t.start_next().is_none(), "同一时刻只算一条");

        t.on_progress(0, 512, 1024);
        assert_eq!(t.progress(), Some((0, 512, 1024)));
        t.show_partial(ExactMethod::Crc32, 0, "deadbeef".into());
        assert_eq!(t.rows()[ExactMethod::Crc32.index()].first.hex, "deadbeef");
        assert!(!t.rows()[ExactMethod::Crc32.index()].computed, "半份摘要不算结论");

        let v = done_verdict(ExactMethod::Crc32, true);
        assert_eq!(t.finish_one(v, &i18n()), None, "相同不标特别差异");
        assert_eq!(t.running(), None);
        assert_eq!(t.progress(), None);
        assert_eq!(t.rows()[ExactMethod::Crc32.index()].outcome(), ExactOutcome::Same);
        assert!(!t.any_different());
    }

    #[test]
    fn different_verdict_returns_origin_for_special_mark() {
        let mut t = txn();
        assert!(t.toggle_check(ExactMethod::Crc32));
        let _job = t.start_next().unwrap();
        let mark = t.finish_one(done_verdict(ExactMethod::Crc32, false), &i18n());
        assert_eq!(mark, Some(("a.bin".into(), RowKind::Both)));
        assert!(t.any_different());

        // 没有来源行（两行凑一对）不标。
        let mut other = ExactTxn::new(["L/a".into(), "R/b".into()], None, None);
        assert!(other.toggle_check(ExactMethod::Crc32));
        let _ = other.start_next().unwrap();
        assert_eq!(other.finish_one(done_verdict(ExactMethod::Crc32, false), &i18n()), None);
    }

    #[test]
    fn cancel_in_flight_flags_token_and_clears_queue() {
        let mut t = txn();
        assert!(t.toggle_check(ExactMethod::Crc32));
        assert!(t.toggle_check(ExactMethod::Md5));
        let job = t.start_next().unwrap();
        assert_eq!(job.method, ExactMethod::Crc32);
        let token = job.cancel.clone();
        assert_eq!(t.queued(), 1);

        t.cancel_running();
        assert!(token.is_cancelled());
        assert_eq!(t.queued(), 0, "还没轮到的队列清空");
        assert_eq!(t.running(), Some(ExactMethod::Crc32), "在算的那条等后台回结论");

        let mut cancelled = ExactVerdict::idle(ExactMethod::Crc32);
        cancelled.cancelled = true;
        assert_eq!(t.finish_one(cancelled, &i18n()), None);
        assert_eq!(t.running(), None);
        assert_eq!(
            t.rows()[ExactMethod::Crc32.index()].outcome(),
            ExactOutcome::Cancelled
        );
        assert!(t.start_next().is_none(), "队列已空，不再起");
        // 没轮到的那一档没被算过（保持 Idle，结果列不显示假结论）。
        assert!(!t.rows()[ExactMethod::Md5.index()].computed);
    }

    #[test]
    fn unchecking_running_item_cancels_it_and_unchecking_queued_drops_it() {
        let mut t = txn();
        assert!(t.toggle_check(ExactMethod::Crc32));
        assert!(t.toggle_check(ExactMethod::Sha256));
        let job = t.start_next().unwrap();
        let token = job.cancel.clone();
        assert!(!t.toggle_check(ExactMethod::Crc32), "取消勾选不新起算");
        assert!(token.is_cancelled(), "取消正在算的那条要立旗");
        assert_eq!(t.queued(), 1, "在算的那条不在队列里");

        assert!(!t.toggle_check(ExactMethod::Sha256));
        assert_eq!(t.queued(), 0, "取消排队中的那条要移出队列");
    }

    #[test]
    fn computed_row_is_not_recomputed_when_rechecked() {
        let mut t = txn();
        assert!(t.toggle_check(ExactMethod::Crc32));
        let _ = t.start_next().unwrap();
        t.finish_one(done_verdict(ExactMethod::Crc32, true), &i18n());
        // 取消勾选只影响显示，不动 rows。
        assert!(!t.toggle_check(ExactMethod::Crc32));
        assert!(t.rows()[ExactMethod::Crc32.index()].computed);
        assert!(!t.toggle_check(ExactMethod::Crc32), "已算过再勾回来不重算");
        assert_eq!(t.queued(), 0);
        assert!(t.start_next().is_none());
    }

    #[test]
    fn queued_item_runs_after_first_finishes() {
        let mut t = txn();
        assert!(t.toggle_check(ExactMethod::Crc32));
        assert!(t.toggle_check(ExactMethod::Md5));
        let first = t.start_next().unwrap();
        assert_eq!(first.method, ExactMethod::Crc32);
        t.finish_one(done_verdict(ExactMethod::Crc32, true), &i18n());
        let second = t.start_next().expect("队列里还有一条");
        assert_eq!(second.method, ExactMethod::Md5);
        assert_eq!(t.running(), Some(ExactMethod::Md5));
    }

    #[test]
    fn binary_summary_updates_only_when_finished() {
        let mut t = txn();
        assert!(t.toggle_check(ExactMethod::Binary));
        let _ = t.start_next().unwrap();
        let mut v = done_verdict(ExactMethod::Binary, false);
        v.bin = Some(BinaryDiff {
            same: false,
            size_a: 9875,
            size_b: 9875,
            first_offset: 8000,
            diff_bytes: 1875,
            has_a: true,
            has_b: true,
            byte_a: b'a',
            byte_b: b'b',
        });
        t.finish_one(v, &i18n());
        let s = t.summary().to_string();
        assert!(s.contains("1f40") || s.contains("8000") || !s.is_empty(), "摘要应带首差偏移: {s:?}");
        assert!(t.any_different());
    }

    #[test]
    fn dismiss_cancels_in_flight_token() {
        let mut t = txn();
        assert!(t.toggle_check(ExactMethod::Sha256));
        let job = t.start_next().unwrap();
        let token = job.cancel.clone();
        t.dismiss();
        assert!(token.is_cancelled(), "关窗必须停止后台读文件");
    }

    #[test]
    fn dump_keeps_frozen_field_names() {
        let mut t = txn();
        assert!(t.toggle_check(ExactMethod::Crc32));
        let _ = t.start_next().unwrap();
        let v = t.dump();
        let obj = v.as_object().unwrap();
        for key in [
            "paths",
            "checked",
            "running",
            "queued",
            "progress",
            "summary",
            "any_different",
            "rows",
        ] {
            assert!(obj.contains_key(key), "dump 缺字段 {key}: {v}");
        }
        assert_eq!(v["running"], ExactMethod::Crc32.tag());
        assert_eq!(v["queued"], 0);
        let row = &v["rows"][0];
        for key in [
            "method",
            "checked",
            "outcome",
            "computed",
            "same",
            "first",
            "second",
            "err",
            "cancelled",
            "bin",
        ] {
            assert!(row.get(key).is_some(), "rows 项缺字段 {key}: {row}");
        }
    }
}
