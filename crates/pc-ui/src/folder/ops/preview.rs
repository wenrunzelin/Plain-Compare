//! 预演统一入口（O-04）：只读、可取消、出结构化计划。
//!
//! 小操作（条目少）在 UI 线程同步算完（走同一入口，G1/诊断同步路径不变）；
//! 大操作（超出 [`SYNC_PREVIEW_LIMIT`]）交后台线程，UI 不冻结；两条路径都调
//! 本模块的 `preview_*` 与 [`run_preview`]，取消旗在开跑前、循环中、算完后都核。
//! 预演只读：不写盘、不建目录、不删项；取消后丢弃半成品计划、不留副作用。

use pc_core::align_ops::{
    plan_delete_cancellable, plan_paste_cancellable, plan_rename, DeleteMode, DeleteReport,
    PasteReport, RenamePlan,
};
use pc_core::{CancelToken, OpFs, RowRef};

use crate::folder::ops::align_txn::{DeleteArgs, PasteArgs};

/// 同步预演预算：最多允许同步探查这么多条目；超过就改走后台预演。
pub(crate) const SYNC_PREVIEW_LIMIT: usize = 512;

/// 预演调度路由：小操作同步完成，大操作后台完成（同一个 `preview_*` 入口）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreviewRoute {
    Inline,
    Background,
}

/// 预演结果：`Cancelled` = 取消旗已立（丢弃计划，不弹窗、不写盘）。
pub(crate) enum Preview<T> {
    Ready(T),
    Cancelled,
}

/// 预演统一执行器：同步与后台共用。
///
/// - 开跑前已取消 → 直接 `Cancelled`，不调用 planner；
/// - planner 用闭包返回 `Option<T>`（`None` 表示内部被取消）；
/// - 算完后再核一次取消旗——运行中按下取消，同样丢弃半成品计划。
pub(crate) fn run_preview<T>(
    cancel: &CancelToken,
    plan: impl FnOnce(&CancelToken) -> Option<T>,
) -> Preview<T> {
    if cancel.is_cancelled() {
        return Preview::Cancelled;
    }
    match plan(cancel) {
        Some(value) if !cancel.is_cancelled() => Preview::Ready(value),
        _ => Preview::Cancelled,
    }
}

/// 只读探查这批条目大小（有界：最多数到 `limit` 项即停），给出同步/后台路由。
///
/// 只 `list` 目录、不读文件内容、不写盘；目录树再大也在预算耗尽时立刻停。
pub(crate) fn route_preview(
    fs: &dyn OpFs,
    root: &str,
    items: &[RowRef],
    limit: usize,
) -> PreviewRoute {
    let mut budget = limit;
    if items.len() >= budget {
        return PreviewRoute::Background;
    }
    budget -= items.len();
    for item in items {
        if item.rel.is_empty() || !item.is_dir {
            continue;
        }
        let path = pc_core::join_rel(root, &item.rel);
        if !probe_dir(fs, &path, &mut budget) {
            return PreviewRoute::Background;
        }
    }
    PreviewRoute::Inline
}

fn probe_dir(fs: &dyn OpFs, path: &str, budget: &mut usize) -> bool {
    let children = fs.list(path);
    if children.len() >= *budget {
        return false;
    }
    *budget -= children.len();
    for (name, is_dir) in children {
        if is_dir && !probe_dir(fs, &format!("{path}/{name}"), budget) {
            return false;
        }
    }
    true
}

/// 粘贴预演（只读可取消）：计划作为确认段数据交回。
pub(crate) fn preview_paste(
    fs: &dyn OpFs,
    args: &PasteArgs,
    cancel: &CancelToken,
) -> Preview<PasteReport> {
    run_preview(cancel, |c| {
        plan_paste_cancellable(
            fs,
            &args.src_root,
            &args.dst_root,
            &args.items,
            &args.dest,
            args.is_cut,
            Some(c),
        )
    })
}

/// 删除预演产物：计划 + 「回收站不可用要不要问」预判。
pub(crate) struct DeletePreview {
    pub plan: DeleteReport,
    pub asks_permanent: bool,
    /// 有没有条目的位置不支持回收站（与档位无关；界面据此判断整批可不可撤销）。
    pub has_unavailable: bool,
}

/// 删除预演（只读可取消）：量体量 + 回收站预判都在这里一次算完。
pub(crate) fn preview_delete(
    fs: &dyn OpFs,
    args: &DeleteArgs,
    cancel: &CancelToken,
) -> Preview<DeletePreview> {
    run_preview(cancel, |c| {
        let plan = plan_delete_cancellable(fs, &args.root, &args.items, Some(c))?;
        if c.is_cancelled() {
            return None;
        }
        // 有没有位置不支持回收站（事实，与档位无关）。
        let has_unavailable = args
            .items
            .iter()
            .filter(|i| !i.rel.is_empty())
            .any(|i| {
                fs.recycle_available(&pc_core::join_rel(&args.root, &i.rel))
                    .is_some()
            });
        // 预判：只有「回收站优先」档才需要问；已配置为永久/自动回退的档不再弹问句。
        let asks_permanent = args.mode == DeleteMode::Recycle && has_unavailable;
        if c.is_cancelled() {
            return None;
        }
        Some(DeletePreview {
            plan,
            asks_permanent,
            has_unavailable,
        })
    })
}

/// 重命名预演（只读）：只有几次 `attr` 核对（`O(1)`），永远走同步分支，
/// 但仍经同一入口与取消旗。
pub(crate) fn preview_rename(
    fs: &dyn OpFs,
    root: &str,
    rel: &str,
    is_dir: bool,
    new_name: &str,
    cancel: &CancelToken,
) -> Preview<RenamePlan> {
    run_preview(cancel, |_| Some(plan_rename(fs, root, rel, is_dir, new_name)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pc_core::align_ops::PasteDest;
    use pc_core::fileops::{CopyError, EntryAttr, RecycleOutcome, RecycleReason};
    use std::cell::Cell;
    use std::collections::{HashMap, HashSet};

    /// 最小假盘（只够预演：attr / list；写方法全不实现，碰到即暴露）。
    struct FakeTreeFs {
        dirs: HashMap<String, Vec<(String, bool)>>,
        files: HashSet<String>,
        writes: Cell<usize>,
    }

    impl FakeTreeFs {
        fn new() -> Self {
            Self {
                dirs: HashMap::new(),
                files: HashSet::new(),
                writes: Cell::new(0),
            }
        }
        fn dir(&mut self, path: &str, children: &[(&str, bool)]) {
            self.dirs.insert(
                path.to_string(),
                children.iter().map(|(n, d)| (n.to_string(), *d)).collect(),
            );
        }
        fn file(&mut self, path: &str) {
            self.files.insert(path.to_string());
        }
    }

    impl OpFs for FakeTreeFs {
        fn attr(&self, path: &str) -> EntryAttr {
            let is_dir = self.dirs.contains_key(path);
            let exists = is_dir || self.files.contains(path);
            EntryAttr {
                exists,
                is_dir,
                size: if self.files.contains(path) { 1 } else { 0 },
                mtime: 0,
                read_only: false,
            }
        }
        fn list(&self, dir: &str) -> Vec<(String, bool)> {
            self.dirs.get(dir).cloned().unwrap_or_default()
        }
        fn copy_file(
            &self,
            _src: &str,
            _dst: &str,
            _cancel: &CancelToken,
            _on_progress: &mut dyn FnMut(u64, u64),
        ) -> Result<u64, CopyError> {
            self.writes.set(self.writes.get() + 1);
            Err(CopyError::Cancelled)
        }
        fn force_dir(&self, _dir: &str) -> bool {
            self.writes.set(self.writes.get() + 1);
            false
        }
        fn rename(&self, _src: &str, _dst: &str) -> bool {
            self.writes.set(self.writes.get() + 1);
            false
        }
        fn remove_file(&self, _path: &str) -> bool {
            self.writes.set(self.writes.get() + 1);
            false
        }
        fn remove_dir(&self, _dir: &str) -> bool {
            self.writes.set(self.writes.get() + 1);
            false
        }
        fn set_writable(&self, _path: &str, _writable: bool) -> bool {
            self.writes.set(self.writes.get() + 1);
            false
        }
        fn set_mtime(&self, _path: &str, _unix_secs: i64) -> bool {
            self.writes.set(self.writes.get() + 1);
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

    fn item(rel: &str, is_dir: bool) -> RowRef {
        RowRef {
            rel: rel.into(),
            is_dir,
        }
    }

    #[test]
    fn run_preview_checks_cancel_before_and_after_plan() {
        // 开跑前已取消：planner 一次都不调用。
        let pre = CancelToken::new();
        pre.cancel();
        let called = Cell::new(0);
        let out = run_preview::<u32>(&pre, |_| {
            called.set(called.get() + 1);
            Some(1)
        });
        assert!(matches!(out, Preview::Cancelled));
        assert_eq!(called.get(), 0, "取消提前返回，不白跑预演");

        // 算到一半被取消（planner 自己立旗）：即使算出了结果也丢弃。
        let mid = CancelToken::new();
        let out = run_preview(&mid, |c| {
            c.cancel();
            Some(2)
        });
        assert!(matches!(out, Preview::Cancelled));

        // 全程不取消：交回计划。
        let ok = CancelToken::new();
        let out = run_preview(&ok, |_| Some(3u32));
        assert!(matches!(out, Preview::Ready(3)));
    }

    #[test]
    fn route_sends_small_preview_inline_and_big_subtree_background() {
        let mut fs = FakeTreeFs::new();
        fs.dir("/L", &[("sub", true), ("big", true)]);
        fs.dir("/L/sub", &[("a.txt", false), ("b.txt", false)]);
        fs.dir(
            "/L/big",
            &[("f0", false), ("f1", false), ("f2", false), ("f3", false)],
        );
        // 小目录（预算 16）：同步完成。
        assert_eq!(
            route_preview(&fs, "/L", &[item("sub", true)], 16),
            PreviewRoute::Inline
        );
        // 大目录（预算 3：big 有 4 个子项）：改走后台，不冻 UI。
        assert_eq!(
            route_preview(&fs, "/L", &[item("big", true)], 3),
            PreviewRoute::Background
        );
        // 选中条目本身就超预算：直接后台。
        let many: Vec<RowRef> = (0..8).map(|i| item(&format!("f{i}"), false)).collect();
        assert_eq!(
            route_preview(&fs, "/L", &many, 8),
            PreviewRoute::Background
        );
        // 只读探查一个字节都不写。
        assert_eq!(fs.writes.get(), 0);
    }

    #[test]
    fn preview_rename_goes_through_the_same_entry_and_honours_cancel() {
        let mut fs = FakeTreeFs::new();
        fs.dir("/L", &[("a.txt", false)]);
        fs.file("/L/a.txt");
        let cancel = CancelToken::new();
        let Preview::Ready(plan) =
            preview_rename(&fs, "/L", "a.txt", false, "b.txt", &cancel)
        else {
            panic!("未取消应出计划");
        };
        assert!(plan.ok);
        assert_eq!(plan.new_rel, "b.txt");
        assert_eq!(fs.writes.get(), 0, "重命名预演只读");

        let pre = CancelToken::new();
        pre.cancel();
        assert!(matches!(
            preview_rename(&fs, "/L", "a.txt", false, "b.txt", &pre),
            Preview::Cancelled
        ));
    }

    #[test]
    fn preview_paste_and_delete_are_read_only_and_cancel_before_any_write() {
        let mut fs = FakeTreeFs::new();
        fs.dir("/L", &[("sub", true)]);
        fs.dir("/L/sub", &[("a.txt", false)]);
        fs.file("/L/sub/a.txt");
        fs.dir("/R", &[]);

        let cancel = CancelToken::new();
        let paste_args = PasteArgs {
            src_root: "/L".into(),
            dst_root: "/R".into(),
            items: vec![item("sub", true)],
            dest: PasteDest::Mirror,
            dst: 1,
            is_cut: false,
            prune_dirs: Vec::new(),
        };
        let Preview::Ready(plan) = preview_paste(&fs, &paste_args, &cancel) else {
            panic!("未取消应出粘贴计划");
        };
        assert_eq!(plan.counts.dirs, 1);
        assert_eq!(plan.counts.new, 1);

        let delete_args = DeleteArgs {
            roots: ("/L".into(), "/R".into()),
            root: "/L".into(),
            items: vec![item("sub", true)],
            prune_dirs: Vec::new(),
            mode: DeleteMode::Recycle,
            asks_permanent: false,
            has_unavailable: false,
        };
        let Preview::Ready(DeletePreview {
            plan: dplan,
            asks_permanent,
            has_unavailable,
        }) = preview_delete(&fs, &delete_args, &cancel)
        else {
            panic!("未取消应出删除计划");
        };
        assert_eq!(dplan.files, 1);
        assert_eq!(dplan.dirs, 1);
        assert!(!asks_permanent);
        assert!(!has_unavailable);

        // 两条入口都经同一取消旗：已取消 → Cancelled，且假盘一次写方法都没被碰。
        let pre = CancelToken::new();
        pre.cancel();
        assert!(matches!(
            preview_paste(&fs, &paste_args, &pre),
            Preview::Cancelled
        ));
        assert!(matches!(
            preview_delete(&fs, &delete_args, &pre),
            Preview::Cancelled
        ));
        assert_eq!(fs.writes.get(), 0, "预演不写盘、取消后无副作用");
    }
}
