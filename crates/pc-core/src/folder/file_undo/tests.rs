//! 一步撤销的判据（用公共假盘 `MemFs` 造真盘造不出的局面）。

use super::*;
use crate::align_ops::{execute_delete, execute_paste, DeleteMode, PasteDest};
use crate::fileops::MemFs;
use crate::sync_ops::{execute_copy_items, ConflictMode};
use crate::RowRef;

fn items(pairs: &[(&str, bool)]) -> Vec<RowRef> {
    pairs
        .iter()
        .map(|(rel, is_dir)| RowRef {
            rel: (*rel).to_string(),
            is_dir: *is_dir,
        })
        .collect()
}

fn mirror() -> PasteDest {
    PasteDest::Mirror
}

// ---------------------------------------------------------------- 改名

#[test]
fn rename_undo_goes_back_and_refuses_when_old_name_is_occupied() {
    let fs = MemFs::with_pair();
    fs.file("/L/old.txt", b"x", 10);
    assert!(fs.rename("/L/old.txt", "/L/new.txt"));
    let rec = UndoRecord::rename("/L", "old.txt", "new.txt");
    assert_eq!(rec.kind(), "rename");
    assert!(plan_undo(&fs, &rec).ok);

    // 原位置又被占了：计划拦下，执行一个字节都不动。
    fs.file("/L/old.txt", b"blocker", 20);
    let blocked = execute_undo(&fs, &rec);
    assert!(!blocked.ok && !blocked.changed);
    assert_eq!(blocked.blocks.len(), 1);
    assert!(fs.has("/L/old.txt") && fs.has("/L/new.txt"));

    // 让开以后能撤回去。
    fs.files.borrow_mut().remove("/L/old.txt");
    let ok = execute_undo(&fs, &rec);
    assert!(ok.ok && ok.changed);
    assert!(fs.has("/L/old.txt") && !fs.has("/L/new.txt"));
}

#[test]
fn rename_undo_blocks_when_new_name_is_gone() {
    let fs = MemFs::with_pair();
    let rec = UndoRecord::rename("/L", "old.txt", "new.txt");
    let rep = execute_undo(&fs, &rec);
    assert!(!rep.ok && !rep.changed && rep.blocks.len() == 1);
    assert_eq!(rep.blocks[0].reason.key, "undo.block.rename_new_missing");
}

// ---------------------------------------------------------------- 复制新增

#[test]
fn copy_new_undo_removes_copy_and_created_container_dirs() {
    let fs = MemFs::with_pair();
    fs.file("/L/deep/nest/x.txt", b"hello", 100);
    let cancel = CancelToken::new();
    let rep = execute_copy_items(
        &fs,
        "/L",
        "/R",
        &items(&[("deep/nest/x.txt", false)]),
        ConflictMode::NewerWins,
        "S",
        &cancel,
        &mut |_| {},
        false,
    );
    assert!(rep.ok);
    assert_eq!(rep.created_files.len(), 1);
    let dirs: Vec<&str> = rep.created_dirs.iter().map(|d| d.dst_rel.as_str()).collect();
    assert!(
        dirs.contains(&"deep") && dirs.contains(&"deep/nest"),
        "缺失祖先目录必须记下来：{dirs:?}"
    );
    let rec = UndoRecord::copy_new("/L", "/R", rep.created_files.clone(), rep.created_dirs.clone(), false);
    assert_eq!(rec.kind(), "copy_new");
    let undone = execute_undo(&fs, &rec);
    assert!(undone.ok && undone.changed, "{undone:?}");
    assert!(!fs.has("/R/deep/nest/x.txt"));
    assert!(!fs.has("/R/deep/nest") && !fs.has("/R/deep"), "空壳目录也要清掉");
    assert!(fs.has("/L/deep/nest/x.txt"), "源文件原样还在");
}

#[test]
fn copy_new_undo_refuses_when_copy_changed_or_source_gone() {
    let fs = MemFs::with_pair();
    fs.file("/L/a.txt", b"hello", 100);
    let cancel = CancelToken::new();
    let rep = execute_copy_items(
        &fs,
        "/L",
        "/R",
        &items(&[("a.txt", false)]),
        ConflictMode::NewerWins,
        "S",
        &cancel,
        &mut |_| {},
        false,
    );
    let rec = UndoRecord::copy_new("/L", "/R", rep.created_files.clone(), rep.created_dirs.clone(), false);

    // 副本被改过：拒绝删（不能把用户改过的副本当垃圾清掉）。
    fs.file("/R/a.txt", b"hello-edited", 101);
    let blocked = execute_undo(&fs, &rec);
    assert!(!blocked.ok && !blocked.changed && !blocked.blocks.is_empty());
    assert!(fs.has("/R/a.txt"));

    // 副本改回去、但原文件没了：拒绝删（副本成了唯一一份）。
    fs.file("/R/a.txt", b"hello", 100);
    fs.files.borrow_mut().remove("/L/a.txt");
    let blocked = execute_undo(&fs, &rec);
    assert!(!blocked.ok && !blocked.changed && !blocked.blocks.is_empty());
    assert!(fs.has("/R/a.txt"));
}

#[test]
fn copy_overwrite_records_overwrote_not_created() {
    let fs = MemFs::with_pair();
    fs.file("/L/a.txt", b"new", 200);
    fs.file("/R/a.txt", b"old", 100);
    let cancel = CancelToken::new();
    let rep = execute_copy_items(
        &fs,
        "/L",
        "/R",
        &items(&[("a.txt", false)]),
        ConflictMode::NewerWins,
        "S",
        &cancel,
        &mut |_| {},
        false,
    );
    assert!(rep.ok);
    assert_eq!(rep.counts.overwritten, 1);
    assert_eq!(rep.overwrote_files, vec!["a.txt".to_string()]);
    assert!(rep.created_files.is_empty(), "覆盖不能当成新增去记撤销凭据");
}

#[test]
fn copy_new_undo_refuses_when_created_dir_gains_extra_content() {
    let fs = MemFs::with_pair();
    fs.file("/L/d/x.txt", b"x", 10);
    let cancel = CancelToken::new();
    let rep = execute_copy_items(
        &fs,
        "/L",
        "/R",
        &items(&[("d", true)]),
        ConflictMode::NewerWins,
        "S",
        &cancel,
        &mut |_| {},
        false,
    );
    assert!(rep.ok);
    let rec = UndoRecord::copy_new("/L", "/R", rep.created_files.clone(), rep.created_dirs.clone(), false);
    fs.file("/R/d/user.txt", b"mine", 20);
    let blocked = execute_undo(&fs, &rec);
    assert!(!blocked.ok && !blocked.changed && !blocked.blocks.is_empty());
    assert!(fs.has("/R/d/x.txt") && fs.has("/R/d/user.txt"));
}

// ---------------------------------------------------------------- 移动（同卷剪切）

#[test]
fn same_volume_move_undo_moves_back_and_blocks_when_original_occupied() {
    let fs = MemFs::with_pair();
    fs.file("/L/a.txt", b"move-me", 50);
    let cancel = CancelToken::new();
    let rep = execute_paste(
        &fs,
        "/L",
        "/R",
        &items(&[("a.txt", false)]),
        &mirror(),
        true,
        "S",
        &cancel,
        &mut |_| {},
    );
    assert!(rep.ok && rep.cut);
    assert_eq!(rep.moved_items.len(), 1, "{rep:?}");
    assert!(!fs.has("/L/a.txt") && fs.has("/R/a.txt"));
    let rec = UndoRecord::move_items("/L", "/R", rep.moved_items.clone());
    assert_eq!(rec.kind(), "move");

    // 原位被新东西占了：拦下。
    fs.file("/L/a.txt", b"new-occupant", 60);
    let blocked = execute_undo(&fs, &rec);
    assert!(!blocked.ok && !blocked.changed && !blocked.blocks.is_empty());
    assert!(fs.has("/R/a.txt"));

    fs.files.borrow_mut().remove("/L/a.txt");
    let undone = execute_undo(&fs, &rec);
    assert!(undone.ok && undone.changed, "{undone:?}");
    assert_eq!(fs.body("/L/a.txt").as_deref(), Some(&b"move-me"[..]));
    assert!(!fs.has("/R/a.txt"));
}

// ---------------------------------------------------------------- 跨卷剪切（复制后删源）

#[test]
fn cross_volume_cut_undo_checks_space_then_moves_back() {
    let fs = MemFs::with_pair();
    fs.volume("/R");
    fs.file("/L/a.txt", b"hello", 100);
    let cancel = CancelToken::new();
    let rep = execute_paste(
        &fs,
        "/L",
        "/R",
        &items(&[("a.txt", false)]),
        &mirror(),
        true,
        "S",
        &cancel,
        &mut |_| {},
    );
    assert!(rep.ok && rep.cut, "{rep:?}");
    assert!(rep.moved_items.is_empty(), "跨卷剪切走复制+删源，不是改名");
    assert_eq!(rep.created_files.len(), 1);
    assert!(!fs.has("/L/a.txt") && fs.has("/R/a.txt"));
    let rec = UndoRecord::copy_new("/L", "/R", rep.created_files.clone(), rep.created_dirs.clone(), true);
    assert_eq!(rec.kind(), "move_back");

    // 移动腾出来的空间被占了（源卷不够装回）：拦下，副本还在。
    fs.space.set(Some((2, 100)));
    let blocked = execute_undo(&fs, &rec);
    assert!(!blocked.ok && !blocked.changed, "{blocked:?}");
    assert_eq!(blocked.blocks[0].reason.key, "undo.block.space");
    assert!(fs.has("/R/a.txt") && !fs.has("/L/a.txt"));

    // 空间够：搬回原处、删掉目标副本。
    fs.space.set(Some((100, 200)));
    let undone = execute_undo(&fs, &rec);
    assert!(undone.ok && undone.changed, "{undone:?}");
    assert_eq!(fs.body("/L/a.txt").as_deref(), Some(&b"hello"[..]));
    assert!(!fs.has("/R/a.txt"));
}

#[test]
fn cross_volume_cut_undo_blocks_when_source_slot_is_reused() {
    let fs = MemFs::with_pair();
    fs.volume("/R");
    fs.file("/L/a.txt", b"hello", 100);
    let cancel = CancelToken::new();
    let rep = execute_paste(
        &fs,
        "/L",
        "/R",
        &items(&[("a.txt", false)]),
        &mirror(),
        true,
        "S",
        &cancel,
        &mut |_| {},
    );
    let rec = UndoRecord::copy_new("/L", "/R", rep.created_files.clone(), rep.created_dirs.clone(), true);
    fs.space.set(Some((100, 200)));
    fs.file("/L/a.txt", b"new-one", 300);
    let blocked = execute_undo(&fs, &rec);
    assert!(!blocked.ok && !blocked.changed);
    assert!(fs.has("/L/a.txt") && fs.has("/R/a.txt"));
}

// ---------------------------------------------------------------- 删除（回收站还原）

#[test]
fn recycled_delete_undo_restores_file_and_blocks_when_slot_occupied() {
    let fs = MemFs::with_pair();
    fs.with_recycle();
    fs.file("/L/a.txt", b"deleted-body", 77);
    let cancel = CancelToken::new();
    let rep = execute_delete(
        &fs,
        ("/L", "/R"),
        "/L",
        &items(&[("a.txt", false)]),
        DeleteMode::Recycle,
        &cancel,
        &mut |_| {},
    );
    assert!(rep.ok && rep.recycled == 1 && rep.receipts.len() == 1, "{rep:?}");
    assert!(!fs.has("/L/a.txt"));
    let rec = UndoRecord::delete("/L", rep.receipts.clone());
    assert_eq!(rec.kind(), "recycle");

    // 原位被占：拦下，回收站里的还在。
    fs.file("/L/a.txt", b"occupant", 88);
    let blocked = execute_undo(&fs, &rec);
    assert!(!blocked.ok && !blocked.changed && !blocked.blocks.is_empty());
    assert_eq!(fs.body("/L/a.txt").as_deref(), Some(&b"occupant"[..]));

    fs.files.borrow_mut().remove("/L/a.txt");
    let undone = execute_undo(&fs, &rec);
    assert!(undone.ok && undone.changed, "{undone:?}");
    assert_eq!(fs.body("/L/a.txt").as_deref(), Some(&b"deleted-body"[..]));
}

#[test]
fn permanent_delete_leaves_no_receipts() {
    let fs = MemFs::with_pair();
    fs.file("/L/a.txt", b"x", 1);
    let cancel = CancelToken::new();
    let rep = execute_delete(
        &fs,
        ("/L", "/R"),
        "/L",
        &items(&[("a.txt", false)]),
        DeleteMode::Permanent,
        &cancel,
        &mut |_| {},
    );
    assert!(rep.purged == 1 && rep.receipts.is_empty());
}

#[test]
fn recycled_delete_without_receipt_cannot_be_undone() {
    // 默认 recycle_with_receipt 只调 recycle()、不给凭据（老实现/假盘）。
    struct NoReceiptFs(MemFs);
    impl OpFs for NoReceiptFs {
        fn attr(&self, p: &str) -> crate::fileops::EntryAttr { self.0.attr(p) }
        fn list(&self, d: &str) -> Vec<(String, bool)> { self.0.list(d) }
        fn copy_file(&self, s: &str, d: &str, c: &CancelToken, cb: &mut dyn FnMut(u64, u64)) -> Result<u64, crate::fileops::CopyError> { self.0.copy_file(s, d, c, cb) }
        fn force_dir(&self, d: &str) -> bool { self.0.force_dir(d) }
        fn rename(&self, s: &str, d: &str) -> bool { self.0.rename(s, d) }
        fn remove_file(&self, p: &str) -> bool { self.0.remove_file(p) }
        fn remove_dir(&self, d: &str) -> bool { self.0.remove_dir(d) }
        fn set_writable(&self, p: &str, w: bool) -> bool { self.0.set_writable(p, w) }
        fn set_mtime(&self, p: &str, t: i64) -> bool { self.0.set_mtime(p, t) }
        fn space(&self, d: &str) -> Option<(u64, u64)> { self.0.space(d) }
        fn same_volume(&self, a: &str, b: &str) -> bool { self.0.same_volume(a, b) }
        fn recycle_available(&self, p: &str) -> Option<crate::fileops::RecycleReason> { self.0.recycle_available(p) }
        fn recycle(&self, p: &str) -> crate::fileops::RecycleOutcome { self.0.recycle(p) }
    }
    let fs = NoReceiptFs(MemFs::with_pair());
    fs.0.with_recycle();
    fs.0.file("/L/a.txt", b"x", 1);
    let cancel = CancelToken::new();
    let rep = execute_delete(
        &fs,
        ("/L", "/R"),
        "/L",
        &items(&[("a.txt", false)]),
        DeleteMode::Recycle,
        &cancel,
        &mut |_| {},
    );
    assert!(rep.ok && rep.recycled == 1);
    assert!(rep.receipts.is_empty(), "没凭据的实现在报告里就是空");
}
