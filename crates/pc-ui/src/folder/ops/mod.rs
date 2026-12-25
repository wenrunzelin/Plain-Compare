//! **文件操作报告组合层（O-01）**：把 core 的四类既有报告统一成 `OpReport`，
//! 控制器只按 `changed` 事实决定是否回填刷新（不是只看“成功”）。
//!
//! O-01 阶段：先做纯映射 + 控制器 `on_op_report`（仍走全量刷新）；
//! 局部刷新（树 `refresh_scoped`）、精确比较只读分支的 `session_effect` 后续任务接入。

use pc_core::{CopyReport, DeleteReport, Failure, FailureKind, PasteReport, RenamePlan};

// 操作弹窗（渲染 + 状态机快照 + 按钮转发 + 后台编排）按职责归本模块；
// 纯事务状态机（*_txn / progress / slot / clip 等）仍保持无 gpui，可脱离窗口单测。
mod align_dialog;
mod align_ops;
mod align_txn;
mod clip;
mod copy_dialog;
mod copy_ops;
mod dialog_run;
mod exact_dialog;
mod copy_txn;
mod intent;
mod exact_report;
mod exact_txn;
mod preview;
mod progress;
mod slot;
mod undo_ops;
mod visible_targets;
mod windows;

pub(crate) use align_dialog::AlignDialogWindow;
pub(crate) use align_ops::RenameEdit;
pub(crate) use align_txn::AlignTxn;
pub(crate) use clip::FolderClipSlot;
pub(crate) use copy_dialog::CopyDialogWindow;
pub(crate) use copy_txn::CopyTxn;
pub(crate) use exact_dialog::{ExactDialogWindow, ExactReportSink};
pub(crate) use exact_report::{session_effect_qualified, ExactReport};
pub(crate) use progress::OpProgress;
pub(crate) use slot::WriteSlot;
pub(crate) use windows::OpWindows;

/// 写事务所处的阶段（复制 / 粘贴 / 删除三段共用；dump 稳定键 `confirm/running/done`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TxnPhase {
    Confirm,
    Running,
    Done,
}

impl TxnPhase {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Confirm => "confirm",
            Self::Running => "running",
            Self::Done => "done",
        }
    }
}

/// 一次操作的结局类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpOutcome {
    /// 全部完成（无失败项）。
    Done,
    /// 部分完成 / 部分失败（例如已写一部分，但存在失败项或整体 ok=false 且已动盘）。
    Partial,
    /// 用户取消（可能已动过盘，看 `changed`）。
    Cancelled,
    /// 未动盘就失败。
    Failed,
}

/// 磁盘之外、只作用在会话叠层上的效果（精确比较只读分支用，O-07 接入）。
#[derive(Debug, Clone, Default)]
pub(crate) enum SessionEffect {
    #[default]
    None,
    /// 把若干行标成特别差异（精确比较判出不同且仍符合条件）。
    MarkSpecial(Vec<(String, pc_core::RowKind)>),
}

/// 原始报告载荷（保留既有报告类型，供对话框/日志/后续模块使用）。
#[derive(Debug, Clone)]
pub(crate) enum OpPayload {
    Copy(Box<CopyReport>),
    Paste(Box<PasteReport>),
    Delete(Box<DeleteReport>),
    Rename(Box<RenamePlan>),
    /// 精确比较只读结果（O-07）。
    Exact(Box<ExactReport>),
    None,
}

/// 结构化操作报告：控制器回填的唯一依据。
#[derive(Debug, Clone)]
pub(crate) struct OpReport {
    pub outcome: OpOutcome,
    /// 磁盘是否**真的变过**（部分失败/取消也可能为真）。
    pub changed: bool,
    /// 受影响的相对路径集合（局部刷新/日志/诊断用；不全时控制器回退全量）。
    pub affected: Vec<String>,
    /// 失败明细（`FailureKind + Msg`）。
    pub failures: Vec<Failure>,
    /// 只改会话叠层、不改盘的效果（精确比较）。
    pub session_effect: SessionEffect,
    /// 原始报告。
    pub payload: OpPayload,
    /// 成功后留下的「一步撤销」记录（只有干净成功、且按口径可撤销的操作才有）。
    /// 控制器在 `on_op_report` 里按 `changed` 决定：变了就**整条替换**（None 也替换 = 作废上一步）。
    pub undo: Option<pc_core::file_undo::UndoRecord>,
}

impl OpReport {
    fn outcome_of(ok: bool, cancelled: bool, changed: bool, failures: usize) -> OpOutcome {
        if cancelled {
            OpOutcome::Cancelled
        } else if ok && failures == 0 {
            OpOutcome::Done
        } else if ok || changed {
            OpOutcome::Partial
        } else {
            OpOutcome::Failed
        }
    }

    pub(crate) fn from_copy(report: &CopyReport) -> Self {
        let changed = report.counts.writes() > 0 || report.counts.dirs > 0;
        let mut affected: Vec<String> = Vec::new();
        let mut push = |p: &str| {
            if !p.is_empty() && !affected.iter().any(|x| x == p) {
                affected.push(p.to_string());
            }
        };
        // `dirty_pairs` 记的是顶层条目所在的**父目录**；根层条目的父目录是空串，
        // 在这里会被滤掉。只用它，同批里既有根层文件又有子目录文件时，根层那些
        // 文件不会进 affected，局部刷新后仍停在旧结论（2026-12-25 实报）。
        // 所以再把 `planned`（每个真正写过/覆盖过的条目）补进来：子目录条目会被
        // 父目录路径合并，根层条目正好作为"根层要重扫"的落点。
        for (l, r) in &report.dirty_pairs {
            push(l);
            push(r);
        }
        for rel in &report.planned {
            push(rel);
        }
        Self {
            outcome: Self::outcome_of(report.ok, report.cancelled, changed, report.failures.len()),
            changed,
            affected,
            failures: report.failures.clone(),
            session_effect: SessionEffect::None,
            payload: OpPayload::Copy(Box::new(report.clone())),
            undo: None,
        }
    }

    pub(crate) fn from_paste(report: &PasteReport) -> Self {
        let changed =
            report.counts.new > 0 || report.counts.dirs > 0 || report.counts.moved > 0;
        let mut affected = Vec::new();
        for rel in &report.planned {
            if !rel.is_empty() && !affected.iter().any(|x| x == rel) {
                affected.push(rel.clone());
            }
        }
        Self {
            outcome: Self::outcome_of(report.ok, report.cancelled, changed, report.failures.len()),
            changed,
            affected,
            failures: report.failures.clone(),
            session_effect: SessionEffect::None,
            payload: OpPayload::Paste(Box::new(report.clone())),
            undo: None,
        }
    }

    pub(crate) fn from_delete(report: &DeleteReport) -> Self {
        let changed = report.recycled + report.purged + report.forced > 0;
        let mut affected = Vec::new();
        for it in &report.items {
            if !it.rel.is_empty() && !affected.iter().any(|x| x == &it.rel) {
                affected.push(it.rel.clone());
            }
        }
        Self {
            outcome: Self::outcome_of(report.ok, report.cancelled, changed, report.failures.len()),
            changed,
            affected,
            failures: report.failures.clone(),
            session_effect: SessionEffect::None,
            payload: OpPayload::Delete(Box::new(report.clone())),
            undo: None,
        }
    }

    /// 重命名：`success` 是执行结果（预演失败或执行失败都算 false）。
    pub(crate) fn from_rename(plan: &RenamePlan, success: bool) -> Self {
        let changed = success;
        let mut failures = Vec::new();
        if !success {
            if let Some(msg) = &plan.last_error {
                failures.push(Failure::new(plan.rel.clone(), FailureKind::MoveFailed, msg.clone()));
            }
        }
        let affected = if success {
            vec![plan.rel.clone(), plan.new_rel.clone()]
        } else {
            vec![plan.rel.clone()]
        };
        Self {
            outcome: if success {
                OpOutcome::Done
            } else {
                OpOutcome::Failed
            },
            changed,
            affected,
            failures,
            session_effect: SessionEffect::None,
            payload: OpPayload::Rename(Box::new(plan.clone())),
            undo: None,
        }
    }

    /// 精确比较只读分支（O-07）：`changed` 恒 `false`、不触发重扫；
    /// 判出不同且来自某一行时给出 `MarkSpecial` 候选（最终是否生效由控制器按当前树过滤）。
    pub(crate) fn from_exact(report: ExactReport) -> Self {
        let cancelled = report.cancelled;
        let candidates = report.candidates();
        let session_effect = if candidates.is_empty() {
            SessionEffect::None
        } else {
            SessionEffect::MarkSpecial(candidates)
        };
        Self {
            outcome: if cancelled {
                OpOutcome::Cancelled
            } else {
                OpOutcome::Done
            },
            changed: false,
            affected: Vec::new(),
            failures: Vec::new(),
            session_effect,
            payload: OpPayload::Exact(Box::new(report)),
            undo: None,
        }
    }

    /// 挂上「一步撤销」记录（生产者按事实构造；`None` 表示这次成功也不能撤销）。
    pub(crate) fn with_undo(mut self, undo: Option<pc_core::file_undo::UndoRecord>) -> Self {
        self.undo = undo;
        self
    }

    /// 撤销本身的结果报告（撤销不再可撤销：`undo = None`）。
    pub(crate) fn from_undo(
        record: &pc_core::file_undo::UndoRecord,
        report: &pc_core::file_undo::UndoReport,
    ) -> Self {
        let outcome = if report.ok {
            OpOutcome::Done
        } else if report.changed {
            OpOutcome::Partial
        } else {
            OpOutcome::Failed
        };
        let affected = if report.changed {
            report.affected.clone()
        } else {
            Vec::new()
        };
        let _ = record;
        Self {
            outcome,
            changed: report.changed,
            affected,
            failures: report.failures.clone(),
            session_effect: SessionEffect::None,
            payload: OpPayload::None,
            undo: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pc_core::Counts;

    fn copy_with(new: usize, dirs: usize, ok: bool, cancelled: bool, failures: usize) -> CopyReport {
        let mut r = CopyReport::default();
        r.ok = ok;
        r.cancelled = cancelled;
        r.counts.new = new;
        r.counts.dirs = dirs;
        r.dirty_pairs = vec![("".into(), "sub".into())];
        for i in 0..failures {
            r.failures.push(Failure::new(format!("f{i}"), FailureKind::CopyFailed, pc_core::Msg::new("err.io")));
        }
        r
    }

    #[test]
    fn copy_changed_and_outcome_follow_facts_not_only_success() {
        // 部分失败但已写盘：changed=true → outcome=Partial（不是 Done/Failed 一刀切）。
        let r = copy_with(2, 1, false, false, 1);
        let op = OpReport::from_copy(&r);
        assert!(op.changed);
        assert_eq!(op.outcome, OpOutcome::Partial);
        assert_eq!(op.affected, vec!["sub".to_string()]);
        assert_eq!(op.failures.len(), 1);

        // 全部失败且未动盘：changed=false → Failed；控制器不应重扫。
        let r = copy_with(0, 0, false, false, 1);
        let op = OpReport::from_copy(&r);
        assert!(!op.changed);
        assert_eq!(op.outcome, OpOutcome::Failed);

        // 取消但已写部分：changed=true → Cancelled（仍须刷新，因为盘变了）。
        let r = copy_with(1, 0, false, true, 0);
        let op = OpReport::from_copy(&r);
        assert!(op.changed);
        assert_eq!(op.outcome, OpOutcome::Cancelled);
    }

    #[test]
    fn paste_delete_rename_changed_mapping() {
        let mut p = PasteReport::default();
        p.ok = true;
        p.counts.moved = 1;
        p.planned = vec!["a/b".into()];
        let op = OpReport::from_paste(&p);
        assert!(op.changed);
        assert_eq!(op.outcome, OpOutcome::Done);
        assert_eq!(op.affected, vec!["a/b".to_string()]);

        let mut d = DeleteReport::default();
        d.ok = true;
        d.recycled = 1;
        let op = OpReport::from_delete(&d);
        assert!(op.changed);
        assert!(op.affected.is_empty(), "无 items 时 affected 可为空，后续由操作模块补");

        let mut plan = RenamePlan::default();
        plan.ok = true;
        plan.rel = "old".into();
        plan.new_rel = "new".into();
        let op = OpReport::from_rename(&plan, true);
        assert!(op.changed);
        assert_eq!(op.outcome, OpOutcome::Done);
        assert_eq!(op.affected, vec!["old".to_string(), "new".to_string()]);

        let mut bad = plan.clone();
        bad.last_error = Some(pc_core::Msg::new("err.rename.failed"));
        let op = OpReport::from_rename(&bad, false);
        assert!(!op.changed);
        assert_eq!(op.outcome, OpOutcome::Failed);
        assert_eq!(op.failures.len(), 1);
    }

    #[test]
    fn copy_root_level_files_reach_affected_alongside_nested_ones() {
        // 根层文件的 dirty parent 是空串（会被滤掉）：必须靠 planned 补回，
        // 否则同批有子目录条目时根层文件永远不刷新。
        let mut r = CopyReport::default();
        r.ok = true;
        r.counts.new = 2;
        r.dirty_pairs = vec![("".into(), "".into()), ("sub".into(), "sub".into())];
        r.planned = vec!["root.txt".into(), "sub/a.txt".into()];
        let op = OpReport::from_copy(&r);
        assert!(op.affected.contains(&"root.txt".to_string()), "{:?}", op.affected);
        assert!(op.affected.contains(&"sub".to_string()), "{:?}", op.affected);
        assert_eq!(op.affected.iter().filter(|x| x.as_str() == "root.txt").count(), 1);

        let mut only_root = CopyReport::default();
        only_root.ok = true;
        only_root.counts.new = 1;
        only_root.dirty_pairs = vec![("".into(), "".into())];
        only_root.planned = vec!["root.txt".into()];
        let op = OpReport::from_copy(&only_root);
        assert_eq!(op.affected, vec!["root.txt".to_string()]);
    }

    #[test]
    fn counts_type_is_reexported_for_reports() {
        let _ = Counts::default();
    }

    #[test]
    fn j04_all_four_write_reports_carry_complete_facts() {
        // 每类写报告都带齐 outcome/changed/affected/failures/session_effect/payload。
        let mut c = CopyReport::default();
        c.ok = true;
        c.counts.new = 1;
        c.planned = vec!["a.txt".into()];
        let op = OpReport::from_copy(&c);
        assert!(matches!(op.payload, OpPayload::Copy(_)));
        assert!(op.changed && !op.affected.is_empty());
        assert!(matches!(op.session_effect, SessionEffect::None));

        let mut p = PasteReport::default();
        p.ok = true;
        p.counts.new = 1;
        p.planned = vec!["b.txt".into()];
        let op = OpReport::from_paste(&p);
        assert!(matches!(op.payload, OpPayload::Paste(_)));
        assert!(op.changed && op.affected == vec!["b.txt".to_string()]);

        let mut d = DeleteReport::default();
        d.ok = true;
        d.recycled = 1;
        d.items.push(pc_core::align_ops::DeleteItem {
            rel: "sub".into(),
            is_dir: true,
            files: 1,
            dirs: 1,
            bytes: 3,
            missing: false,
        });
        let op = OpReport::from_delete(&d);
        assert!(matches!(op.payload, OpPayload::Delete(_)));
        assert!(op.changed && op.affected == vec!["sub".to_string()]);

        let mut plan = RenamePlan::default();
        plan.ok = true;
        plan.rel = "old".into();
        plan.new_rel = "new".into();
        let op = OpReport::from_rename(&plan, true);
        assert!(matches!(op.payload, OpPayload::Rename(_)));
        assert!(op.changed);
        assert_eq!(op.outcome, OpOutcome::Done);
    }
}
