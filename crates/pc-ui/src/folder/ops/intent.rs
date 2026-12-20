//! 操作意图与提交（O-06）：重命名提交统一走 `OpsIntent::Rename` → 预演 → 执行 → `OpReport`。
//!
//! 编辑中的行身份/原名/草稿不归这里（视图/页级持有）；本模块只管提交之后的
//! 预演、执行与结构化报告（复用 O-01 报告壳，控制器按 `changed` 回填）。

use pc_core::align_ops::{execute_rename, plan_rename, RenamePlan};
use pc_core::{CancelToken, OpFs};

use crate::folder::ops::preview::{run_preview, Preview};
use crate::folder::ops::OpReport;

/// 一次改名的目标（已由入口按选中行/行内现场算好）。
#[derive(Clone)]
pub(crate) struct RenameTarget {
    pub root: String,
    pub rel: String,
    pub is_dir: bool,
}

/// 结构化操作意图（O-06 起重命名走这里；后续写操作统一收编）。
pub(crate) enum OpsIntent {
    Rename {
        target: RenameTarget,
        new_name: String,
    },
}

/// 重命名提交的结果：成功/失败都带 `OpReport`；取消不写盘、不出报告。
pub(crate) enum RenameSubmit {
    Done {
        plan: RenamePlan,
        report: OpReport,
    },
    Failed {
        plan: RenamePlan,
        report: OpReport,
    },
    Cancelled,
}

/// 提交改名（操作模块入口）：
/// - 预演经统一可取消入口；取消 → `Cancelled`（零副作用）；
/// - 预演失败 → 不执行，报告 `changed=false, outcome=Failed`；
/// - 预演通过 → 执行 `execute_rename`，成功/失败各出一份 `OpReport`
///   （成功 `changed=true` + 受影响 `[old, new]`；失败 `changed=false`）。
pub(crate) fn submit_rename(
    fs: &dyn OpFs,
    intent: &OpsIntent,
    cancel: &CancelToken,
) -> RenameSubmit {
    let OpsIntent::Rename { target, new_name } = intent;
    let Preview::Ready(mut plan) = run_preview(cancel, |_| {
        Some(plan_rename(
            fs,
            &target.root,
            &target.rel,
            target.is_dir,
            new_name,
        ))
    }) else {
        return RenameSubmit::Cancelled;
    };
    if !plan.ok {
        let report = OpReport::from_rename(&plan, false);
        return RenameSubmit::Failed { plan, report };
    }
    let ok = execute_rename(fs, &target.root, &mut plan);
    let report = OpReport::from_rename(&plan, ok);
    if ok {
        RenameSubmit::Done { plan, report }
    } else {
        RenameSubmit::Failed { plan, report }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::ops::OpOutcome;
    use pc_core::fileops::{CopyError, EntryAttr, OpFs, RecycleOutcome, RecycleReason};
    use std::cell::Cell;
    use std::collections::HashSet;

    /// 最小假盘：只认 attr / rename；记 rename 调用次数证明失败/取消不写盘。
    struct RenameFs {
        files: HashSet<String>,
        rename_ok: bool,
        renames: Cell<usize>,
    }

    impl RenameFs {
        fn new(files: &[&str], rename_ok: bool) -> Self {
            Self {
                files: files.iter().map(|s| s.to_string()).collect(),
                rename_ok,
                renames: Cell::new(0),
            }
        }
    }

    impl OpFs for RenameFs {
        fn attr(&self, path: &str) -> EntryAttr {
            let exists = self.files.contains(path);
            EntryAttr {
                exists,
                is_dir: false,
                size: if exists { 1 } else { 0 },
                mtime: 0,
                read_only: false,
            }
        }
        fn list(&self, _dir: &str) -> Vec<(String, bool)> {
            Vec::new()
        }
        fn copy_file(
            &self,
            _src: &str,
            _dst: &str,
            _cancel: &CancelToken,
            _on_progress: &mut dyn FnMut(u64, u64),
        ) -> Result<u64, CopyError> {
            Err(CopyError::Cancelled)
        }
        fn force_dir(&self, _dir: &str) -> bool {
            false
        }
        fn rename(&self, _src: &str, _dst: &str) -> bool {
            self.renames.set(self.renames.get() + 1);
            self.rename_ok
        }
        fn remove_file(&self, _path: &str) -> bool {
            false
        }
        fn remove_dir(&self, _dir: &str) -> bool {
            false
        }
        fn set_writable(&self, _path: &str, _writable: bool) -> bool {
            false
        }
        fn set_mtime(&self, _path: &str, _unix_secs: i64) -> bool {
            false
        }
        fn space(&self, _dir: &str) -> Option<(u64, u64)> {
            None
        }
        fn same_volume(&self, _a: &str, _b: &str) -> bool {
            true
        }
        fn recycle_available(&self, _path: &str) -> Option<RecycleReason> {
            None
        }
        fn recycle(&self, _path: &str) -> RecycleOutcome {
            RecycleOutcome::Unavailable(RecycleReason::UnknownVolume)
        }
    }

    fn rename_intent(new_name: &str) -> OpsIntent {
        OpsIntent::Rename {
            target: RenameTarget {
                root: "/L".into(),
                rel: "a.txt".into(),
                is_dir: false,
            },
            new_name: new_name.into(),
        }
    }

    #[test]
    fn rename_success_goes_through_op_report_with_affected_paths() {
        let fs = RenameFs::new(&["/L/a.txt"], true);
        let cancel = CancelToken::new();
        let RenameSubmit::Done { plan, report } = submit_rename(&fs, &rename_intent("b.txt"), &cancel)
        else {
            panic!("应当成功");
        };
        assert_eq!(plan.new_rel, "b.txt");
        assert_eq!(fs.renames.get(), 1);
        assert!(report.changed);
        assert_eq!(report.outcome, OpOutcome::Done);
        assert_eq!(report.affected, vec!["a.txt".to_string(), "b.txt".to_string()]);
    }

    #[test]
    fn rename_plan_failure_and_execute_failure_both_return_reports_without_changed() {
        // 预演失败：新名非法/同名 → 不执行。
        let fs = RenameFs::new(&["/L/a.txt"], true);
        let cancel = CancelToken::new();
        let RenameSubmit::Failed { report, .. } =
            submit_rename(&fs, &rename_intent("a.txt"), &cancel)
        else {
            panic!("同名应失败");
        };
        assert!(!report.changed);
        assert_eq!(report.outcome, OpOutcome::Failed);
        assert_eq!(report.failures.len(), 1);
        assert_eq!(fs.renames.get(), 0, "预演失败不调 rename");

        // 执行失败：预演通过但盘上 rename 失败 → 报告 changed=false、失败明细带原 rel。
        let bad = RenameFs::new(&["/L/a.txt"], false);
        let RenameSubmit::Failed { report, .. } =
            submit_rename(&bad, &rename_intent("b.txt"), &cancel)
        else {
            panic!("rename 失败应回 Failed");
        };
        assert_eq!(bad.renames.get(), 1);
        assert!(!report.changed);
        assert_eq!(report.outcome, OpOutcome::Failed);
        assert_eq!(report.failures.len(), 1);
        assert_eq!(report.failures[0].rel, "a.txt");
    }

    #[test]
    fn rename_cancel_before_preview_does_not_touch_disk() {
        let fs = RenameFs::new(&["/L/a.txt"], true);
        let cancel = CancelToken::new();
        cancel.cancel();
        assert!(matches!(
            submit_rename(&fs, &rename_intent("b.txt"), &cancel),
            RenameSubmit::Cancelled
        ));
        assert_eq!(fs.renames.get(), 0, "取消不写盘");
    }
}
