//! 复制（同步类）写事务纯状态机（O-02，自 `copy_dialog.rs` 外移）。
//!
//! 状态归操作模块：阶段（确认 / 执行 / 结果）、参数、预演、进度与取消令牌、报告；
//! **不依赖 gpui、不碰盘、不写日志**。窗口只读快照渲染、转发
//! `confirm / cancel / toggle / dismiss`，并按 `confirm` 返回的作业启动后台执行。

use pc_core::{CancelToken, ConflictMode, CopyReport, Msg, RowRef};

use crate::folder::ops::progress::OpProgress;
use crate::folder::ops::TxnPhase;

/// 复制一次的参数（入口按选中行算好；状态机不读选中/光标/配置）。
pub(crate) struct CopyArgs {
    /// 来源侧**名字**（0/1）。
    pub src: usize,
    pub mode: ConflictMode,
    pub src_root: String,
    pub dst_root: String,
    pub items: Vec<RowRef>,
    /// 复制前是否先备份目标文件（配置项 `file_ops.backup_before_copy`）。
    pub backup_before_copy: bool,
}

/// `confirm` 成功后的执行作业（窗口据此起后台任务）。
pub(crate) struct CopyJob {
    pub src_root: String,
    pub dst_root: String,
    pub items: Vec<RowRef>,
    pub mode: ConflictMode,
    pub prerelease: bool,
    pub backup_before_copy: bool,
    pub cancel: CancelToken,
}

/// 点了「是」的结果。
pub(crate) enum CopyConfirm {
    /// 进入执行段：调用方启动后台任务。
    Start(CopyJob),
    /// 磁盘预检要拍板但没勾「先删旧」：只亮提示，不执行。
    Warn,
    /// 当前阶段不可确认（预演拦下 / 已执行 / 已结束）。
    Ignored,
}

pub(crate) struct CopyTxn {
    phase: TxnPhase,
    args: CopyArgs,
    plan: CopyReport,
    /// 「先删除目标侧旧文件」的勾选态。只有预检说要拍板时才有意义。
    prerelease: bool,
    /// 没勾就点了「是」——框内提示，不静默不执行。
    warn: bool,
    /// 预演就拦下了：只有「关闭」。
    blocked: Option<Msg>,
    /// 没有需要写入的文件。
    nothing: bool,
    job: Option<OpProgress>,
    report: Option<CopyReport>,
}

impl CopyTxn {
    pub(crate) fn new(args: CopyArgs, plan: CopyReport) -> Self {
        // 三种开局：没东西可写 / 预演拦下 / 正常要确认。
        let (phase, nothing, blocked, report) = if plan.counts.nothing_to_do() {
            (TxnPhase::Done, true, None, Some(plan.clone()))
        } else if !plan.ok && !plan.disk.needs_prerelease {
            (
                TxnPhase::Confirm,
                false,
                plan.last_error.clone(),
                None,
            )
        } else {
            (TxnPhase::Confirm, false, None, None)
        };
        Self {
            phase,
            args,
            plan,
            prerelease: false,
            warn: false,
            blocked,
            nothing,
            job: None,
            report,
        }
    }

    pub(crate) fn phase(&self) -> TxnPhase {
        self.phase
    }

    pub(crate) fn src(&self) -> usize {
        self.args.src
    }

    pub(crate) fn mode(&self) -> ConflictMode {
        self.args.mode
    }

    pub(crate) fn src_root(&self) -> &str {
        &self.args.src_root
    }

    pub(crate) fn dst_root(&self) -> &str {
        &self.args.dst_root
    }

    pub(crate) fn plan(&self) -> &CopyReport {
        &self.plan
    }

    /// 预演计划里真要写的相对路径清单（日志批量明细）。
    pub(crate) fn planned_paths(&self) -> Vec<String> {
        self.plan.planned.clone()
    }

    pub(crate) fn prerelease(&self) -> bool {
        self.prerelease
    }

    pub(crate) fn warn(&self) -> bool {
        self.warn
    }

    pub(crate) fn blocked(&self) -> Option<&Msg> {
        self.blocked.as_ref()
    }

    pub(crate) fn nothing(&self) -> bool {
        self.nothing
    }

    pub(crate) fn job(&self) -> Option<&OpProgress> {
        self.job.as_ref()
    }

    pub(crate) fn report(&self) -> Option<&CopyReport> {
        self.report.as_ref()
    }

    /// 要不要画「先删旧」复选框：只有预检说要用户拍板时才画。
    pub(crate) fn backup_before_copy(&self) -> bool {
        self.args.backup_before_copy
    }

    pub(crate) fn shows_prerelease(&self) -> bool {
        self.phase == TxnPhase::Confirm && self.blocked.is_none() && self.plan.disk.needs_prerelease
    }

    /// 勾选框点击：翻勾选态；勾上时清掉「没勾就点是」的提示。
    pub(crate) fn toggle_prerelease(&mut self) {
        self.prerelease = !self.prerelease;
        if self.prerelease {
            self.warn = false;
        }
    }

    /// 点了「是」：没勾「先删旧」就只提示，不执行；勾了才进执行段。
    pub(crate) fn confirm(&mut self) -> CopyConfirm {
        if self.phase != TxnPhase::Confirm || self.blocked.is_some() {
            return CopyConfirm::Ignored;
        }
        // 旧栈口径：不勾点确定也是**不执行**，而不是"按默认值执行"。
        if self.plan.disk.needs_prerelease && !self.prerelease {
            self.warn = true;
            return CopyConfirm::Warn;
        }

        self.phase = TxnPhase::Running;
        self.warn = false;
        let cancel = CancelToken::new();
        self.job = Some(OpProgress::new(
            cancel.clone(),
            self.plan.bytes,
            self.plan.counts.writes(),
        ));
        CopyConfirm::Start(CopyJob {
            src_root: self.args.src_root.clone(),
            dst_root: self.args.dst_root.clone(),
            items: self.args.items.clone(),
            mode: self.args.mode,
            prerelease: self.prerelease,
            backup_before_copy: self.args.backup_before_copy,
            cancel,
        })
    }

    /// 喂一帧进度。返回当前是否仍在执行段（作业还在）。
    pub(crate) fn on_progress(&mut self, p: &pc_core::CopyProgress, paint: bool) -> bool {
        let Some(job) = self.job.as_mut() else {
            return false;
        };
        job.update(
            p.bytes_done,
            p.bytes_total,
            p.files_done,
            p.files_total,
            &p.current,
            paint,
        );
        true
    }

    /// 取消正在跑的事务：立取消旗（不是立刻停，分块循环会查旗并回滚）。
    pub(crate) fn cancel(&mut self) {
        if let Some(job) = self.job.as_ref() {
            job.cancel();
        }
    }

    /// 关窗（`Drop`）：立取消旗并释放进度。已完成的结果保留到窗口销毁。
    pub(crate) fn dismiss(&mut self) {
        self.cancel();
        self.job = None;
    }

    /// 收尾：执行报告回来 → 结果段。调用方随后把报告交控制器写日志/回填。
    pub(crate) fn finish(&mut self, report: CopyReport) {
        self.job = None;
        self.phase = TxnPhase::Done;
        self.report = Some(report);
    }

    /// dump 快照（字段与改造前 `CopyDialogWindow::dump_state` 一致）。
    pub(crate) fn dump(&self) -> serde_json::Value {
        serde_json::json!({
            "phase": self.phase.key(),
            "src": self.args.src,
            "mode": self.args.mode.key(),
            "planned": self.plan.planned.len(),
            "bytes": self.plan.bytes,
            "counts": serde_json::json!({
                "new": self.plan.counts.new,
                "overwritten": self.plan.counts.overwritten,
                "skipped": self.plan.counts.skipped,
                "dirs": self.plan.counts.dirs,
                "conflicts": self.plan.counts.conflicts,
                "missing": self.plan.counts.missing,
            }),
            // 三档开局：没有要写的 / 预演就拦下 / 正常确认。
            "nothing": self.nothing,
            "blocked": self.blocked.as_ref().map(|m| m.dump()),
            "prerelease": self.prerelease,
            "warn": self.warn,
            "progress": self.job.as_ref().map(|p| p.snapshot()),
            "report": self.report.as_ref().map(|r| serde_json::json!({
                "ok": r.ok,
                "cancelled": r.cancelled,
                "failed": r.counts.failed,
                "rollback_failed": r.rollback_failed,
                "prereleased": r.prereleased,
                "bytes": r.bytes,
                "failure_keys": r.failures.iter().map(|f| f.reason.dump()).collect::<Vec<_>>(),
            })),
        })
    }
}

/// 这次复制的结果"干净"吗 —— 只有干净的结果才允许被"不再提示"吞掉。
///
/// 干净 = 成功、没取消、没有回滚失败、没有失败明细。
/// 任何一条不满足，结果窗照弹：静默是为了少打扰，不是把"出事了"藏起来。
/// （「全部跳过」也算干净 —— 什么都没写，但确实按规则完成了。）
pub(crate) fn copy_result_is_clean(r: &CopyReport) -> bool {
    r.ok && !r.cancelled && r.rollback_failed == 0 && r.failures.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::ops::{OpOutcome, OpReport};
    use pc_core::{Failure, FailureKind};

    fn args() -> CopyArgs {
        CopyArgs {
            src: 0,
            mode: ConflictMode::NewerWins,
            src_root: "L".into(),
            dst_root: "R".into(),
            items: vec![RowRef {
                rel: "a.txt".into(),
                is_dir: false,
            }],
            backup_before_copy: true,
        }
    }

    fn normal_plan() -> CopyReport {
        let mut plan = CopyReport::default();
        plan.ok = true;
        plan.bytes = 10;
        plan.counts.new = 1;
        plan.planned = vec!["a.txt".into()];
        plan
    }

    #[test]
    fn confirm_requires_prerelease_when_disk_needs_it() {
        let mut plan = normal_plan();
        plan.ok = false;
        plan.disk.needs_prerelease = true;
        let mut txn = CopyTxn::new(args(), plan);
        assert_eq!(txn.phase(), TxnPhase::Confirm);
        assert!(txn.blocked().is_none(), "需要拍板不是拦下");
        assert!(txn.shows_prerelease());
        assert!(!txn.nothing());

        // 没勾点「是」：只提示，不进执行段。
        assert!(matches!(txn.confirm(), CopyConfirm::Warn));
        assert!(txn.warn());
        assert_eq!(txn.phase(), TxnPhase::Confirm);
        assert!(txn.job().is_none());

        // 勾上 → 提示消掉；再点「是」才进执行段。
        txn.toggle_prerelease();
        assert!(txn.prerelease());
        assert!(!txn.warn());
        let CopyConfirm::Start(job) = txn.confirm() else {
            panic!("勾了先删旧后应当开始执行");
        };
        assert!(job.prerelease);
        assert_eq!(txn.phase(), TxnPhase::Running);
        assert!(txn.job().is_some());
        assert!(!job.cancel.is_cancelled());
        // 执行段再点「是」无效。
        assert!(matches!(txn.confirm(), CopyConfirm::Ignored));
    }

    #[test]
    fn nothing_to_do_starts_in_done_and_cannot_confirm() {
        let mut plan = CopyReport::default();
        plan.ok = true;
        let mut txn = CopyTxn::new(args(), plan);
        assert_eq!(txn.phase(), TxnPhase::Done);
        assert!(txn.nothing());
        assert!(txn.report().is_some(), "开局即带结果报告（日志要说无需复制）");
        assert!(matches!(txn.confirm(), CopyConfirm::Ignored));
        assert!(txn.job().is_none());
    }

    #[test]
    fn blocked_plan_never_starts() {
        let mut plan = CopyReport::default();
        plan.ok = false;
        plan.counts.new = 1;
        plan.last_error = Some(Msg::new("err.disk.low"));
        let mut txn = CopyTxn::new(args(), plan);
        assert_eq!(txn.phase(), TxnPhase::Confirm);
        assert!(txn.blocked().is_some());
        assert!(!txn.shows_prerelease());
        txn.toggle_prerelease();
        assert!(matches!(txn.confirm(), CopyConfirm::Ignored));
        assert_eq!(txn.phase(), TxnPhase::Confirm);
        assert!(txn.job().is_none());
    }

    #[test]
    fn cancel_in_flight_flags_token_until_finish_report_arrives() {
        let mut txn = CopyTxn::new(args(), normal_plan());
        let CopyConfirm::Start(job) = txn.confirm() else {
            panic!("应当开始");
        };
        let token = job.cancel.clone();
        txn.cancel();
        assert!(token.is_cancelled(), "取消按钮必须立旗");
        assert_eq!(txn.phase(), TxnPhase::Running, "阶段要等 core 报告回来才收");
        assert_eq!(
            txn.job().unwrap().snapshot()["cancelled"],
            serde_json::json!(true)
        );

        let mut report = CopyReport::default();
        report.cancelled = true;
        txn.finish(report);
        assert_eq!(txn.phase(), TxnPhase::Done);
        assert!(txn.report().unwrap().cancelled);
        assert!(txn.job().is_none());
    }

    #[test]
    fn partial_failure_marks_changed_and_refresh_will_rerun() {
        let mut txn = CopyTxn::new(args(), normal_plan());
        let _ = txn.confirm();
        let mut report = CopyReport::default();
        report.ok = false;
        report.bytes = 5;
        report.counts.new = 1;
        report.counts.failed = 1;
        report.failures.push(Failure::new(
            String::from("b.txt"),
            FailureKind::CopyFailed,
            Msg::new("err.io"),
        ));
        let op = OpReport::from_copy(&report);
        assert!(op.changed, "部分失败但已写盘：控制器必须回填刷新");
        assert_eq!(op.outcome, OpOutcome::Partial);
        txn.finish(report);
        let stored = txn.report().unwrap();
        assert_eq!(stored.counts.failed, 1);
        assert!(!copy_result_is_clean(stored), "异常结果必须停在结果段");
    }

    #[test]
    fn dismiss_cancels_in_flight_on_window_close() {
        let mut txn = CopyTxn::new(args(), normal_plan());
        let CopyConfirm::Start(job) = txn.confirm() else {
            panic!("应当开始");
        };
        let token = job.cancel.clone();
        txn.dismiss();
        assert!(token.is_cancelled(), "关窗等于取消");
        assert!(txn.job().is_none());
    }

    #[test]
    fn dump_keeps_frozen_field_names() {
        let txn = CopyTxn::new(args(), normal_plan());
        let v = txn.dump();
        let obj = v.as_object().unwrap();
        for key in [
            "phase",
            "src",
            "mode",
            "planned",
            "bytes",
            "counts",
            "nothing",
            "blocked",
            "prerelease",
            "warn",
            "progress",
            "report",
        ] {
            assert!(obj.contains_key(key), "dump 缺字段 {key}: {v}");
        }
        assert_eq!(v["phase"], "confirm");
        assert_eq!(v["mode"], "newer");
        assert_eq!(v["planned"], 1);
        assert_eq!(v["progress"], serde_json::Value::Null);
        assert_eq!(v["report"], serde_json::Value::Null);
    }
}
