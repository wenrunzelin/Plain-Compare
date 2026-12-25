//! 对齐类（粘贴 / 删除）写事务纯状态机（O-02，自 `align_dialog.rs` 外移）。
//!
//! 状态归操作模块：阶段、参数（粘贴/删除二选一）、预演、进度与取消令牌、结果报告；
//! **不依赖 gpui、不碰盘、不写日志**。窗口只读快照渲染、转发 `confirm / cancel / dismiss`。

use pc_core::align_ops::{DeleteMode, DeleteReport, PasteDest, PasteReport};
use pc_core::{CancelToken, Msg, RowRef};

use crate::folder::ops::progress::OpProgress;
use crate::folder::ops::TxnPhase;

/// 粘贴这一次的参数。窗口自己拿着它，执行时不回头问 Shell
/// （Shell 那边的选中集随时会变，回头读就是"确认的和我执行的不是同一批"）。
#[derive(Clone)]
pub(crate) struct PasteArgs {
    pub src_root: String,
    pub dst_root: String,
    pub items: Vec<RowRef>,
    /// 落点。**由入口按选中行算好**，窗口不参与推导（更不许读光标）。
    pub dest: PasteDest,
    /// 目标侧**名字**（0/1）。
    pub dst: usize,
    pub is_cut: bool,
    /// 剪切成功后要尝试清理的空文件夹候选（相对源根；只删真正变空的目录）。
    pub prune_dirs: Vec<String>,
}

/// 删除这一次的参数。
#[derive(Clone)]
pub(crate) struct DeleteArgs {
    /// 两侧比较根（根守卫要它）。
    pub roots: (String, String),
    pub root: String,
    pub items: Vec<RowRef>,
    /// 删除成功后要尝试清理的空文件夹候选（相对 `root`）。
    pub prune_dirs: Vec<String>,
    /// 用户配置的删除方式（`file_ops.delete_mode`）；`Recycle` 时还要看预演是否
    /// 遇到不支持回收站的位置，那才需要用户拍板。
    pub mode: DeleteMode,
    /// 预判：有条目的位置不支持回收站 → 确认段就要说"会永久删除"，
    /// 并把按钮换成「永久删除」。**先问，后动手**：删了一半再问等于没有退路。
    pub asks_permanent: bool,
    /// 选中项里有没有**任何一项**所在位置不支持回收站（不管当前档位是否要问）。
    /// 界面据此判断「这批判删得掉」：有不支持的项 → 整批不提供撤销。
    pub has_unavailable: bool,
}

pub(crate) enum Kind {
    Paste(PasteArgs),
    Delete(DeleteArgs),
}

/// `confirm` 成功后的执行作业。
pub(crate) enum AlignJob {
    Paste {
        src_root: String,
        dst_root: String,
        items: Vec<RowRef>,
        dest: PasteDest,
        is_cut: bool,
        prune_dirs: Vec<String>,
    },
    Delete {
        roots: (String, String),
        root: String,
        items: Vec<RowRef>,
        prune_dirs: Vec<String>,
        mode: DeleteMode,
    },
}

/// 确认后交给窗口的启动包（作业参数 + 取消令牌）。
pub(crate) struct AlignStart {
    pub job: AlignJob,
    pub cancel: CancelToken,
}

pub(crate) enum AlignConfirm {
    Start(AlignStart),
    /// 预演拦下 / 无需粘贴 / 已不在确认段。
    Ignored,
}

/// 执行结束回来的结果（窗口据此写报告/收尾）。
pub(crate) enum AlignResult {
    Paste(PasteReport),
    Delete(DeleteReport),
}

pub(crate) struct AlignTxn {
    kind: Kind,
    phase: TxnPhase,
    /// 打开的这一次预演（确认段的内容全部来自它）。
    paste_plan: Option<PasteReport>,
    delete_plan: Option<DeleteReport>,
    /// 结果（执行完才有）。
    paste_done: Option<PasteReport>,
    delete_done: Option<DeleteReport>,
    job: Option<OpProgress>,
    /// 预演就拦下了（磁盘不够）：只有「关闭」。
    blocked: Option<Msg>,
    /// 一个字节都不用写（全被挡住 / 全是缺失）。
    nothing: bool,
}

impl AlignTxn {
    pub(crate) fn new(
        kind: Kind,
        paste_plan: Option<PasteReport>,
        delete_plan: Option<DeleteReport>,
    ) -> Self {
        // 三种开局：没东西可做 / 预演拦下 / 正常要确认。
        let (nothing, blocked) = match &kind {
            Kind::Paste(_) => match &paste_plan {
                Some(p) if p.counts.nothing_to_do() => (true, None),
                Some(p) if !p.ok => (false, p.last_error.clone()),
                _ => (false, None),
            },
            // 删除没有"无需删除"这一档：选了东西就是要删，清单为空的情况在入口就拦住了。
            Kind::Delete(_) => (false, None),
        };
        let phase = if nothing {
            TxnPhase::Done
        } else {
            TxnPhase::Confirm
        };
        Self {
            kind,
            phase,
            paste_plan,
            delete_plan,
            paste_done: None,
            delete_done: None,
            job: None,
            blocked,
            nothing,
        }
    }

    pub(crate) fn phase(&self) -> TxnPhase {
        self.phase
    }

    pub(crate) fn kind(&self) -> &Kind {
        &self.kind
    }

    pub(crate) fn is_paste(&self) -> bool {
        matches!(self.kind, Kind::Paste(_))
    }

    pub(crate) fn paste_plan(&self) -> Option<&PasteReport> {
        self.paste_plan.as_ref()
    }

    pub(crate) fn delete_plan(&self) -> Option<&DeleteReport> {
        self.delete_plan.as_ref()
    }

    pub(crate) fn paste_done(&self) -> Option<&PasteReport> {
        self.paste_done.as_ref()
    }

    pub(crate) fn delete_done(&self) -> Option<&DeleteReport> {
        self.delete_done.as_ref()
    }

    pub(crate) fn job(&self) -> Option<&OpProgress> {
        self.job.as_ref()
    }

    pub(crate) fn blocked(&self) -> Option<&Msg> {
        self.blocked.as_ref()
    }

    pub(crate) fn nothing(&self) -> bool {
        self.nothing
    }

    pub(crate) fn asks_permanent(&self) -> bool {
        matches!(&self.kind, Kind::Delete(a) if a.asks_permanent)
    }

    /// 删除确认框要按哪种方式渲染正文/按钮（粘贴事务返回 `None`）。
    pub(crate) fn delete_mode(&self) -> Option<DeleteMode> {
        match &self.kind {
            Kind::Delete(a) => Some(a.mode),
            _ => None,
        }
    }

    /// 选中项里有没有位置不支持回收站（有 → 执行时会被永久删，整批不可撤销）。
    pub(crate) fn has_unavailable(&self) -> bool {
        matches!(&self.kind, Kind::Delete(a) if a.has_unavailable)
    }

    /// 清单/失败行要用的根：粘贴取源根、删除取被删侧根。
    pub(crate) fn list_root(&self) -> &str {
        match &self.kind {
            Kind::Paste(a) => &a.src_root,
            Kind::Delete(a) => &a.root,
        }
    }

    /// 受影响文件落点根：粘贴 = 目标根，删除 = 被删一侧根（没有单独目标时就同 `list_root`）。
    pub(crate) fn dst_root(&self) -> &str {
        match &self.kind {
            Kind::Paste(a) => &a.dst_root,
            Kind::Delete(a) => &a.root,
        }
    }

    /// 预演计划里要处理的相对路径清单（日志批量明细；执行报告不含计划清单，得从这里取）。
    pub(crate) fn planned_paths(&self) -> Vec<String> {
        match &self.kind {
            Kind::Paste(_) => self
                .paste_plan
                .as_ref()
                .map(|p| p.planned.clone())
                .unwrap_or_default(),
            Kind::Delete(_) => self
                .delete_plan
                .as_ref()
                .map(|d| {
                    d.items
                        .iter()
                        .filter(|it| !it.missing)
                        .map(|it| it.rel.clone())
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// 点了「是 / 确定删除」：进入执行段并给出作业参数。
    pub(crate) fn confirm(&mut self) -> AlignConfirm {
        if self.phase != TxnPhase::Confirm || self.blocked.is_some() || self.nothing {
            return AlignConfirm::Ignored;
        }
        self.phase = TxnPhase::Running;
        let (bytes_total, files_total) = match &self.kind {
            Kind::Paste(_) => self
                .paste_plan
                .as_ref()
                .map(|p| (p.bytes, p.counts.writes()))
                .unwrap_or((0, 0)),
            Kind::Delete(a) => {
                let n = self
                    .delete_plan
                    .as_ref()
                    .map(|p| p.files + p.dirs)
                    .unwrap_or(a.items.len());
                (0, n)
            }
        };
        let cancel = CancelToken::new();
        self.job = Some(OpProgress::new(cancel.clone(), bytes_total, files_total));

        let job = match &self.kind {
            Kind::Paste(a) => AlignJob::Paste {
                src_root: a.src_root.clone(),
                dst_root: a.dst_root.clone(),
                items: a.items.clone(),
                dest: a.dest.clone(),
                is_cut: a.is_cut,
                prune_dirs: a.prune_dirs.clone(),
            },
            Kind::Delete(a) => {
                // 用户配置的方式直接生效；只有「回收站优先」档遇到不支持的位置、
                // 用户在「回收站不可用」里拍过板时才改走第三档（强删）。
                let mode = match (a.mode, a.asks_permanent) {
                    (DeleteMode::Recycle, true) => DeleteMode::RecycleElsePermanent,
                    (mode, _) => mode,
                };
                AlignJob::Delete {
                    roots: a.roots.clone(),
                    root: a.root.clone(),
                    items: a.items.clone(),
                    prune_dirs: a.prune_dirs.clone(),
                    mode,
                }
            }
        };
        AlignConfirm::Start(AlignStart { job, cancel })
    }

    /// 喂一帧进度。返回当前是否仍在执行段。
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

    /// 取消正在跑的事务：立取消旗（后台分块查旗清理/回滚并如实报告）。
    pub(crate) fn cancel(&mut self) {
        if let Some(job) = self.job.as_ref() {
            job.cancel();
        }
    }

    /// 关窗（`Drop`）：立取消旗并释放进度。
    pub(crate) fn dismiss(&mut self) {
        self.cancel();
        self.job = None;
    }

    /// 执行报告回来 → 结果段；把同一份结果交回调用方去写日志/回填。
    pub(crate) fn finish(&mut self, result: AlignResult) -> AlignResult {
        self.job = None;
        self.phase = TxnPhase::Done;
        match &result {
            AlignResult::Paste(r) => self.paste_done = Some(r.clone()),
            AlignResult::Delete(r) => self.delete_done = Some(r.clone()),
        }
        result
    }

    /// 这次粘贴/删除的结果干净吗 —— 只有干净的才允许被"不再提示"吞掉。
    pub(crate) fn done_is_clean(&self) -> bool {
        if let Some(p) = &self.paste_done {
            return paste_result_is_clean(p);
        }
        if let Some(d) = &self.delete_done {
            return delete_result_is_clean(d);
        }
        false
    }

    /// dump 快照（字段与改造前 `AlignDialogWindow::dump_state` 一致）。
    pub(crate) fn dump(&self) -> serde_json::Value {
        let kind = match &self.kind {
            Kind::Paste(_) => "paste",
            Kind::Delete(_) => "delete",
        };
        serde_json::json!({
            "kind": kind,
            "phase": self.phase.key(),
            "planned": self.paste_plan.as_ref().map(|p| p.planned.len()).unwrap_or(0),
            "blocked_rows": self
                .paste_plan
                .as_ref()
                .map(|p| p.blocked_list.len())
                .unwrap_or(0),
            "delete_items": self.delete_plan.as_ref().map(|d| d.items.len()).unwrap_or(0),
            "bytes": self
                .paste_plan
                .as_ref()
                .map(|p| p.bytes)
                .or_else(|| self.delete_plan.as_ref().map(|d| d.bytes))
                .unwrap_or(0),
            // 开局三态：没有要做的 / 预演就拦下（附一句键）/ 正常确认。
            "nothing": self.nothing,
            "blocked": self.blocked.as_ref().map(|m| m.dump()),
            "asks_permanent": self.asks_permanent(),
            "progress": self.job.as_ref().map(|p| p.snapshot()),
            "paste_done": self.paste_done.as_ref().map(|r| serde_json::json!({
                "ok": r.ok,
                "cancelled": r.cancelled,
                "failed": r.counts.failed,
                "moved": r.counts.moved,
                "sources_kept": r.sources_kept.len(),
                "pruned": r.pruned,
            })),
            "delete_done": self.delete_done.as_ref().map(|r| serde_json::json!({
                "ok": r.ok,
                "cancelled": r.cancelled,
                "failed": r.failed,
                "recycled": r.recycled,
                "purged": r.purged,
                "forced": r.forced,
                "guarded": r.guarded,
                "pruned": r.pruned,
            })),
        })
    }
}

/// 这次粘贴的结果"干净"吗 —— 只有干净的才允许被「不再提示」吞掉。
///
/// 干净 = 成功、没取消、没有失败明细、剪切源全删干净（`sources_kept` 非空说明
/// 源没删掉，用户得自己收尾，那必须提示）。
pub(crate) fn paste_result_is_clean(r: &PasteReport) -> bool {
    r.ok && !r.cancelled && r.failures.is_empty() && r.sources_kept.is_empty()
}

/// 这次删除的结果"干净"吗。
///
/// 干净 = 成功、没取消、没有失败明细。`guarded`（根守卫主动跳过）与 `missing`
/// （本来就不在了）都算正常，不拦静默。
pub(crate) fn delete_result_is_clean(r: &DeleteReport) -> bool {
    r.ok && !r.cancelled && r.failed == 0 && r.failures.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::ops::{OpOutcome, OpReport};
    use pc_core::{Failure, FailureKind};

    fn item(rel: &str, is_dir: bool) -> RowRef {
        RowRef {
            rel: rel.into(),
            is_dir,
        }
    }

    fn paste_kind() -> Kind {
        Kind::Paste(PasteArgs {
            src_root: "L".into(),
            dst_root: "R".into(),
            items: vec![item("a.txt", false)],
            dest: PasteDest::Mirror,
            dst: 1,
            is_cut: false,
            prune_dirs: Vec::new(),
        })
    }

    fn delete_kind(asks_permanent: bool) -> Kind {
        delete_kind_with(DeleteMode::Recycle, asks_permanent)
    }

    fn delete_kind_with(mode: DeleteMode, asks_permanent: bool) -> Kind {
        Kind::Delete(DeleteArgs {
            roots: ("L".into(), "R".into()),
            root: "L".into(),
            items: vec![item("sub", true)],
            prune_dirs: Vec::new(),
            mode,
            asks_permanent,
            has_unavailable: false,
        })
    }

    fn paste_plan_ok() -> PasteReport {
        let mut p = PasteReport::default();
        p.ok = true;
        p.bytes = 20;
        p.counts.new = 1;
        p.planned = vec!["a.txt".into()];
        p
    }

    fn delete_plan_ok() -> DeleteReport {
        let mut d = DeleteReport::default();
        d.ok = true;
        d.files = 2;
        d.dirs = 1;
        d.bytes = 30;
        d.items = vec![pc_core::align_ops::DeleteItem {
            rel: "sub".into(),
            is_dir: true,
            files: 2,
            dirs: 1,
            bytes: 30,
            missing: false,
        }];
        d
    }

    #[test]
    fn paste_nothing_to_do_starts_done() {
        let plan = PasteReport::default(); // counts 全 0 → nothing_to_do
        let mut txn = AlignTxn::new(paste_kind(), Some(plan), None);
        assert_eq!(txn.phase(), TxnPhase::Done);
        assert!(txn.nothing());
        assert!(matches!(txn.confirm(), AlignConfirm::Ignored));
        assert!(txn.job().is_none());
    }

    #[test]
    fn paste_blocked_plan_never_starts() {
        let mut plan = PasteReport::default();
        plan.ok = false;
        plan.counts.new = 1;
        plan.last_error = Some(Msg::new("err.disk.low"));
        let mut txn = AlignTxn::new(paste_kind(), Some(plan), None);
        assert_eq!(txn.phase(), TxnPhase::Confirm);
        assert!(txn.blocked().is_some());
        assert!(!txn.nothing());
        assert!(matches!(txn.confirm(), AlignConfirm::Ignored));
        assert!(txn.job().is_none());
    }

    #[test]
    fn paste_confirm_starts_job_with_plan_counters() {
        let mut txn = AlignTxn::new(paste_kind(), Some(paste_plan_ok()), None);
        let AlignConfirm::Start(start) = txn.confirm() else {
            panic!("应当开始");
        };
        assert_eq!(txn.phase(), TxnPhase::Running);
        assert_eq!(txn.job().unwrap().total(), 20);
        assert_eq!(txn.job().unwrap().files_total(), 1);
        match start.job {
            AlignJob::Paste {
                src_root,
                dst_root,
                items,
                is_cut,
                ..
            } => {
                assert_eq!((src_root.as_str(), dst_root.as_str()), ("L", "R"));
                assert_eq!(items.len(), 1);
                assert!(!is_cut);
            }
            _ => panic!("应是粘贴作业"),
        }
        assert!(!start.cancel.is_cancelled());
    }

    #[test]
    fn delete_confirm_mode_follows_asks_permanent() {
        let mut plain = AlignTxn::new(delete_kind(false), None, Some(delete_plan_ok()));
        assert!(!plain.asks_permanent());
        let AlignConfirm::Start(start) = plain.confirm() else {
            panic!("应当开始");
        };
        match start.job {
            AlignJob::Delete { mode, items, .. } => {
                assert_eq!(mode, DeleteMode::Recycle);
                assert_eq!(items.len(), 1);
            }
            _ => panic!("应是删除作业"),
        }
        assert_eq!(plain.job().unwrap().files_total(), 3, "files+dirs");

        let mut forced = AlignTxn::new(delete_kind(true), None, Some(delete_plan_ok()));
        assert!(forced.asks_permanent());
        let AlignConfirm::Start(start) = forced.confirm() else {
            panic!("应当开始");
        };
        match start.job {
            AlignJob::Delete { mode, .. } => {
                assert_eq!(mode, DeleteMode::RecycleElsePermanent);
            }
            _ => panic!("应是删除作业"),
        }
    }

    #[test]
    fn delete_mode_config_drives_execution_job() {
        for mode in [DeleteMode::Permanent, DeleteMode::RecycleElsePermanent] {
            let mut txn = AlignTxn::new(delete_kind_with(mode, false), None, Some(delete_plan_ok()));
            assert!(!txn.asks_permanent(), "配置档不弹「回收站不可用」");
            assert_eq!(txn.delete_mode(), Some(mode));
            let AlignConfirm::Start(start) = txn.confirm() else {
                panic!("应当开始");
            };
            match start.job {
                AlignJob::Delete { mode: got, .. } => assert_eq!(got, mode),
                _ => panic!("应是删除作业"),
            }
        }
    }

    #[test]
    fn cancel_in_flight_and_partial_delete_report() {
        let mut txn = AlignTxn::new(delete_kind(false), None, Some(delete_plan_ok()));
        let AlignConfirm::Start(start) = txn.confirm() else {
            panic!("应当开始");
        };
        let token = start.cancel.clone();
        txn.cancel();
        assert!(token.is_cancelled());
        assert_eq!(txn.phase(), TxnPhase::Running, "阶段要等 core 报告回来才收");

        // 取消但已删掉一部分：changed=true，控制器要回填。
        let mut report = DeleteReport::default();
        report.cancelled = true;
        report.recycled = 1;
        report.failures.push(Failure::new(
            String::from("sub/b.txt"),
            FailureKind::DeleteFailed,
            Msg::new("err.io"),
        ));
        let op = OpReport::from_delete(&report);
        assert!(op.changed);
        assert_eq!(op.outcome, OpOutcome::Cancelled);

        let returned = txn.finish(AlignResult::Delete(report));
        assert!(matches!(returned, AlignResult::Delete(r) if r.cancelled));
        assert_eq!(txn.phase(), TxnPhase::Done);
        assert!(txn.job().is_none());
        assert_eq!(txn.delete_done().unwrap().recycled, 1);
        assert!(!txn.done_is_clean(), "取消的结果不能被静默吞掉");

        let mut partial = DeleteReport::default();
        partial.ok = false;
        partial.recycled = 1;
        partial.failed = 1;
        partial.failures.push(Failure::new(
            String::from("sub/b.txt"),
            FailureKind::DeleteFailed,
            Msg::new("err.io"),
        ));
        let op = OpReport::from_delete(&partial);
        assert!(op.changed);
        assert_eq!(op.outcome, OpOutcome::Partial);
    }

    #[test]
    fn paste_finish_partial_failure_keeps_sources_and_is_not_clean() {
        let mut txn = AlignTxn::new(paste_kind(), Some(paste_plan_ok()), None);
        let _ = txn.confirm();
        let mut p = PasteReport::default();
        p.ok = false;
        p.counts.new = 1;
        p.counts.failed = 1;
        p.failures.push(Failure::new(
            String::from("a.txt"),
            FailureKind::CopyFailed,
            Msg::new("err.io"),
        ));
        p.sources_kept = vec!["a.txt".into()];
        let op = OpReport::from_paste(&p);
        assert!(op.changed);
        assert_eq!(op.outcome, OpOutcome::Partial);
        txn.finish(AlignResult::Paste(p));
        assert_eq!(txn.phase(), TxnPhase::Done);
        assert!(!txn.done_is_clean());
        assert_eq!(txn.paste_done().unwrap().sources_kept.len(), 1);
    }

    #[test]
    fn dismiss_cancels_in_flight_on_window_close() {
        let mut txn = AlignTxn::new(paste_kind(), Some(paste_plan_ok()), None);
        let AlignConfirm::Start(start) = txn.confirm() else {
            panic!("应当开始");
        };
        let token = start.cancel.clone();
        txn.dismiss();
        assert!(token.is_cancelled());
        assert!(txn.job().is_none());
    }

    #[test]
    fn dump_keeps_frozen_field_names() {
        let txn = AlignTxn::new(paste_kind(), Some(paste_plan_ok()), None);
        let v = txn.dump();
        let obj = v.as_object().unwrap();
        for key in [
            "kind",
            "phase",
            "planned",
            "blocked_rows",
            "delete_items",
            "bytes",
            "nothing",
            "blocked",
            "asks_permanent",
            "progress",
            "paste_done",
            "delete_done",
        ] {
            assert!(obj.contains_key(key), "dump 缺字段 {key}: {v}");
        }
        assert_eq!(v["kind"], "paste");
        assert_eq!(v["phase"], "confirm");
        assert_eq!(v["planned"], 1);
        assert_eq!(v["delete_items"], 0);
        assert_eq!(v["paste_done"], serde_json::Value::Null);
    }
}
