//! 同步类驱动的判据。
//!
//! 用**内存假文件系统**而不是真磁盘：备份失败、回滚失败、取消这三件事在真盘上
//! 造不出来（要造得改权限 / 塞满磁盘），而它们恰恰是最需要证的那几条。

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};

use super::*;
// 生产代码里 `sync_ops` 不必直接认识这两个名字（它只经 `OpFs` 说话），
// 但假文件系统要**实现**那个 trait，所以测试里显式引进来。
use crate::fileops::{CopyError, EntryAttr};

// ------------------------------------------------------------ 假文件系统

// 假盘已**下沉到地基**（`fileops::testfs`）：对齐类要用同一份，
// 各写一套的下场是第二套少实现一个接口，那条路径就悄悄不测了。
use crate::fileops::MemFs;

/// 带一对比较根的假盘（同步类每条用例都从它起手）。
fn fs_with_pair() -> MemFs {
    MemFs::with_pair()
}

// ------------------------------------------------------------ 纯判定

#[test]
fn overwrite_gate_has_four_modes() {
    // 目标不存在：四种模式都补缺。
    for m in [
        ConflictMode::FillMissing,
        ConflictMode::NewerWins,
        ConflictMode::ForceOverwrite,
        ConflictMode::ForceOlderWins,
    ] {
        assert!(should_overwrite_exist(m, false, 1, 9), "{m:?} 该补缺");
    }
    // 目标存在：只有新替旧看时间，强制两档一律覆盖。
    assert!(!should_overwrite_exist(ConflictMode::FillMissing, true, 9, 1));
    assert!(should_overwrite_exist(ConflictMode::NewerWins, true, 9, 1));
    assert!(!should_overwrite_exist(ConflictMode::NewerWins, true, 9, 9), "同时间不算较新");
    assert!(!should_overwrite_exist(ConflictMode::NewerWins, true, 1, 9));
    assert!(should_overwrite_exist(ConflictMode::ForceOverwrite, true, 1, 9));
    assert!(should_overwrite_exist(ConflictMode::ForceOlderWins, true, 1, 9));
}

#[test]
fn mode_keys_round_trip_and_fall_back() {
    for m in [
        ConflictMode::FillMissing,
        ConflictMode::NewerWins,
        ConflictMode::ForceOverwrite,
        ConflictMode::ForceOlderWins,
    ] {
        assert_eq!(ConflictMode::from_key(m.key(), ConflictMode::FillMissing), m);
    }
    // 配置写错一个词不该打不开页面：退回默认。
    assert_eq!(
        ConflictMode::from_key("  NEWER ", ConflictMode::FillMissing),
        ConflictMode::NewerWins
    );
    assert_eq!(
        ConflictMode::from_key("whatever", ConflictMode::NewerWins),
        ConflictMode::NewerWins
    );
}

#[test]
fn decide_entry_separates_type_conflict_from_skip() {
    let fs = fs_with_pair();
    fs.file("/L/a.txt", b"xx", 500).dir("/R/a.txt");
    let (o, size) = decide_entry(&fs, "/L/a.txt", "/R/a.txt", ConflictMode::ForceOverwrite);
    assert_eq!(o, CopyOutcome::TypeConflict, "源文件 vs 目标目录：不猜");
    assert_eq!(size, 2, "大小要带出来，界面要报字节");
    assert_eq!(fs.attr("/R/a.txt").is_dir, true, "类型冲突不能动目标");
}

// ------------------------------------------------------------ 安全复制

#[test]
fn new_file_is_copied_and_stamp_synced() {
    let fs = fs_with_pair();
    fs.file("/L/a.txt", b"hello", 500);
    let cancel = CancelToken::new();
    let (o, backup) = safe_copy_file(&fs, "/L/a.txt", "/R/a.txt", "S", &cancel, &mut |_, _| {});
    assert_eq!(o, CopyOutcome::Ok);
    assert_eq!(backup, None, "没有目标就不该有备份");
    assert_eq!(fs.body("/R/a.txt").as_deref(), Some(&b"hello"[..]));
    assert_eq!(
        *fs.mtime.borrow().get("/R/a.txt").unwrap(),
        500,
        "时间戳必须跟源一致，否则下次比较会显示成较新"
    );
}

#[test]
fn overwrite_makes_then_removes_the_backup() {
    let fs = fs_with_pair();
    fs.file("/L/a.txt", b"new", 900).file("/R/a.txt", b"old", 100);
    let cancel = CancelToken::new();
    let (o, backup) = safe_copy_file(&fs, "/L/a.txt", "/R/a.txt", "S", &cancel, &mut |_, _| {});
    assert_eq!(o, CopyOutcome::Overwritten);
    assert_eq!(backup, None, "成功后备份已删，调用方不该再看到它");
    assert_eq!(fs.body("/R/a.txt").as_deref(), Some(&b"new"[..]));
    assert!(fs.backups().is_empty(), "备份该删干净：{:?}", fs.backups());
}

#[test]
fn backup_before_copy_off_overwrites_without_a_backup() {
    // 配置项 file_ops.backup_before_copy=false 的消费者：覆盖照写，但不再留/删备份。
    let fs = fs_with_pair();
    fs.file("/L/a.txt", b"new", 900).file("/R/a.txt", b"old", 100);
    let cancel = CancelToken::new();
    let items = vec![RowRef::file("a.txt")];
    let report = execute_copy_items_with_backup(
        &fs,
        "/L",
        "/R",
        &items,
        ConflictMode::ForceOverwrite,
        "S",
        &cancel,
        &mut |_| {},
        false,
        false,
    );
    assert!(report.ok);
    assert_eq!(report.backups, 0);
    assert_eq!(report.counts.overwritten, 1);
    assert_eq!(fs.body("/R/a.txt").as_deref(), Some(&b"new"[..]));
    assert!(fs.backups().is_empty());
}

#[test]
fn backup_failure_touches_nothing() {
    let fs = fs_with_pair();
    fs.file("/L/a.txt", b"new", 900).file("/R/a.txt", b"old", 100);
    fs.fail_rename_from.borrow_mut().insert("/R/a.txt".to_string());
    let cancel = CancelToken::new();
    let (o, _) = safe_copy_file(&fs, "/L/a.txt", "/R/a.txt", "S", &cancel, &mut |_, _| {});
    assert_eq!(o, CopyOutcome::BackupFailed, "备份不成功就不许动目标");
    assert_eq!(fs.body("/R/a.txt").as_deref(), Some(&b"old"[..]));
    assert_eq!(fs.body("/L/a.txt").as_deref(), Some(&b"new"[..]));
}

#[test]
fn copy_failure_rolls_back_to_the_original() {
    let fs = fs_with_pair();
    fs.file("/L/a.txt", b"new", 900).file("/R/a.txt", b"old", 100);
    fs.fail_copy.set(true);
    let cancel = CancelToken::new();
    let (o, backup) = safe_copy_file(&fs, "/L/a.txt", "/R/a.txt", "S", &cancel, &mut |_, _| {});
    assert_eq!(o, CopyOutcome::CopyFailed);
    assert_eq!(backup, None, "回滚成功 → 备份路径不再有意义");
    assert_eq!(
        fs.body("/R/a.txt").as_deref(),
        Some(&b"old"[..]),
        "目标必须还原成操作前那一份"
    );
    assert!(fs.backups().is_empty(), "还原后不该留下备份：{:?}", fs.backups());
}

#[test]
fn rollback_failure_reports_where_the_original_went() {
    let fs = fs_with_pair();
    fs.file("/L/a.txt", b"new", 900).file("/R/a.txt", b"old", 100);
    fs.fail_copy.set(true);
    // 备份改名回去这一步也失败 —— 最坏情况。
    fs.fail_rename_from
        .borrow_mut()
        .insert("/R/a.txt.pcbak_S".to_string());
    let cancel = CancelToken::new();
    let (o, backup) = safe_copy_file(&fs, "/L/a.txt", "/R/a.txt", "S", &cancel, &mut |_, _| {});
    assert_eq!(o, CopyOutcome::RollbackFailed);
    assert_eq!(
        backup.as_deref(),
        Some("/R/a.txt.pcbak_S"),
        "必须告诉用户原文件现在叫什么名字"
    );
    assert_eq!(
        fs.body("/R/a.txt.pcbak_S").as_deref(),
        Some(&b"old"[..]),
        "原文件还在盘上，只是改了名"
    );
}

// ------------------------------------------------------------ 预演 / 执行

fn pair_tree() -> MemFs {
    let fs = fs_with_pair();
    fs.file("/L/same.txt", b"same", 100)
        .file("/R/same.txt", b"same", 100)
        .file("/L/only_l.txt", b"only", 100)
        .file("/L/newer.txt", b"new-content", 900)
        .file("/R/newer.txt", b"old", 100)
        .file("/L/older.txt", b"old", 100)
        .file("/R/older.txt", b"newer", 900)
        .file("/L/sub/deep.txt", b"deep", 100)
        .dir("/L/sub");
    fs
}

#[test]
fn newer_wins_plan_matches_execution() {
    let items = vec![
        RowRef::file("same.txt"),
        RowRef::file("only_l.txt"),
        RowRef::file("newer.txt"),
        RowRef::file("older.txt"),
    ];

    let fs = pair_tree();
    let plan = plan_copy_items(&fs, "/L", "/R", &items, ConflictMode::NewerWins);
    assert!(plan.ok, "预演本身成功：{:?}", plan.last_error);
    assert_eq!(plan.counts.new, 1, "only_l 是新建");
    assert_eq!(plan.counts.overwritten, 1, "newer.txt 源更新 → 覆盖");
    assert_eq!(plan.counts.skipped, 2, "same 同时间 + older 源更旧 → 跳过");
    assert_eq!(plan.counts.writes(), 2);
    assert_eq!(plan.bytes, 4 + 11, "只算真要写的那些字节");
    assert_eq!(fs.writes.get(), 0, "**预演一个字节都不写**");

    let cancel = CancelToken::new();
    let exec = execute_copy_items(
        &fs,
        "/L",
        "/R",
        &items,
        ConflictMode::NewerWins,
        "S",
        &cancel,
        &mut |_| {},
        false,
    );
    assert!(exec.ok);
    assert_eq!(
        (exec.counts.new, exec.counts.overwritten, exec.counts.skipped),
        (plan.counts.new, plan.counts.overwritten, plan.counts.skipped),
        "预演的数就是执行后的数"
    );
    assert_eq!(fs.body("/R/only_l.txt").as_deref(), Some(&b"only"[..]));
    assert_eq!(fs.body("/R/newer.txt").as_deref(), Some(&b"new-content"[..]));
    assert_eq!(fs.body("/R/older.txt").as_deref(), Some(&b"newer"[..]), "较旧的不许覆盖");
    assert!(fs.backups().is_empty(), "成功后备份全删干净");
}

#[test]
fn fill_missing_never_overwrites() {
    let items = vec![RowRef::file("newer.txt"), RowRef::file("only_l.txt")];
    let fs = pair_tree();
    let exec = execute_copy_items(
        &fs,
        "/L",
        "/R",
        &items,
        ConflictMode::FillMissing,
        "S",
        &CancelToken::new(),
        &mut |_| {},
        false,
    );
    assert!(exec.ok);
    assert_eq!(exec.counts.overwritten, 0, "补缺档不谈覆盖");
    assert_eq!(exec.counts.skipped, 1);
    assert_eq!(fs.body("/R/newer.txt").as_deref(), Some(&b"old"[..]));
    assert_eq!(fs.body("/R/only_l.txt").as_deref(), Some(&b"only"[..]));
}

#[test]
fn force_overwrite_replaces_even_an_older_source() {
    let fs = pair_tree();
    let exec = execute_copy_items(
        &fs,
        "/L",
        "/R",
        &[RowRef::file("older.txt")],
        ConflictMode::ForceOverwrite,
        "S",
        &CancelToken::new(),
        &mut |_| {},
        false,
    );
    assert!(exec.ok);
    assert_eq!(exec.counts.overwritten, 1);
    assert_eq!(fs.body("/R/older.txt").as_deref(), Some(&b"old"[..]));
}

#[test]
fn a_directory_takes_its_whole_subtree() {
    let fs = pair_tree();
    // 目标侧已有一个更新的同名文件 → 整棵搬的时候它要跳过。
    fs.file("/R/sub/deep.txt", b"target-newer", 900);
    let exec = execute_copy_items(
        &fs,
        "/L",
        "/R",
        &[RowRef::dir("sub")],
        ConflictMode::NewerWins,
        "S",
        &CancelToken::new(),
        &mut |_| {},
        false,
    );
    assert!(exec.ok);
    assert_eq!(exec.counts.dirs, 1, "目录自身算一个");
    assert_eq!(exec.counts.skipped, 1, "目标较新的子文件跳过");
    assert_eq!(
        fs.body("/R/sub/deep.txt").as_deref(),
        Some(&b"target-newer"[..]),
        "跳过的不许动"
    );
}

#[test]
fn a_selected_child_is_redundant_under_a_selected_parent() {
    let items = vec![RowRef::dir("sub"), RowRef::file("sub/deep.txt")];
    let kept = dedupe_items(&items);
    assert_eq!(kept.len(), 1, "父目录整棵已包含子项");
    assert!(kept[0].is_dir);

    let fs = pair_tree();
    let exec = execute_copy_items(
        &fs,
        "/L",
        "/R",
        &items,
        ConflictMode::NewerWins,
        "S",
        &CancelToken::new(),
        &mut |_| {},
        false,
    );
    assert_eq!(exec.counts.dirs, 1, "目录只建一次");
    assert_eq!(exec.counts.new, 1, "文件只写一次，不重复计数");
}

#[test]
fn type_conflict_is_counted_not_written() {
    let fs = pair_tree();
    fs.dir("/R/only_l.txt"); // 目标侧同名的是目录
    let exec = execute_copy_items(
        &fs,
        "/L",
        "/R",
        &[RowRef::file("only_l.txt")],
        ConflictMode::NewerWins,
        "S",
        &CancelToken::new(),
        &mut |_| {},
        false,
    );
    assert!(exec.ok, "类型冲突是跳过，不是失败");
    assert_eq!(exec.counts.conflicts, 1);
    assert_eq!(exec.counts.new, 0);
    assert!(fs.attr("/R/only_l.txt").is_dir, "不许把目录换成文件");
}

#[test]
fn cancel_stops_the_batch_and_leaves_no_half_file() {
    let fs = pair_tree();
    let cancel = CancelToken::new();
    cancel.cancel();
    let exec = execute_copy_items(
        &fs,
        "/L",
        "/R",
        &[RowRef::file("only_l.txt")],
        ConflictMode::NewerWins,
        "S",
        &cancel,
        &mut |_| {},
        false,
    );
    assert!(exec.cancelled, "取消要如实标出来");
    assert!(exec.ok, "取消不算失败");
    assert!(!fs.has("/R/only_l.txt"), "取消后不许留半成品");
}

#[test]
fn rollback_failure_makes_the_whole_batch_fail() {
    let fs = pair_tree();
    fs.fail_copy.set(true);
    fs.fail_rename_from
        .borrow_mut()
        .insert("/R/newer.txt.pcbak_S".to_string());
    let exec = execute_copy_items(
        &fs,
        "/L",
        "/R",
        &[RowRef::file("newer.txt")],
        ConflictMode::NewerWins,
        "S",
        &CancelToken::new(),
        &mut |_| {},
        false,
    );
    assert!(!exec.ok);
    assert_eq!(exec.rollback_failed, 1);
    assert!(exec.has_rollback_failure(), "界面靠这个触发高危窗");
    let worst = exec.worst().expect("要有一条失败");
    assert_eq!(worst.kind, FailureKind::RollbackFailed);
    assert_eq!(worst.backup, "/R/newer.txt.pcbak_S");
    assert!(
        worst.reason.args.iter().any(|a| a.contains("/R/newer.txt.pcbak_S")),
        "{:?}",
        worst.reason
    );
}

#[test]
fn lacking_disk_space_blocks_before_writing() {
    let fs = pair_tree();
    // 可用 100 字节、总量 1 MiB；要写 5 字节，但安全余量下限 512 MiB 兜着 → 拒绝。
    fs.space.set(Some((100, 1024 * 1024)));
    let exec = execute_copy_items(
        &fs,
        "/L",
        "/R",
        &[RowRef::file("only_l.txt")],
        ConflictMode::NewerWins,
        "S",
        &CancelToken::new(),
        &mut |_| {},
        false,
    );
    assert!(!exec.ok);
    assert!(exec.disk.short);
    assert_eq!(
        exec.last_error.as_ref().map(|m| m.key),
        Some(crate::lang::keys::ERR_LOW_SPACE)
    );
    assert_eq!(fs.writes.get(), 0, "预检拦住就一个字节都不写");
}

#[test]
fn prerelease_only_triggers_on_the_flag() {
    // 峰值放不下、净增够：界面必须让用户勾选，默认不放行。
    //
    // 数字是凑出来的：可用 600 MiB、要写 700 MiB、覆盖掉的旧文件也是 700 MiB。
    //   峰值 = 600 − 700 < 0 → 不够；
    //   净增 = 600 − (700 − 700) = 600 MiB ≥ 绝对下限 512 MiB → 先删旧就够。
    // 总量故意报得很小，让安全余量取绝对下限（512 MiB），不依赖百分比。
    const MIB: u64 = 1024 * 1024;
    let fs = pair_tree();
    fs.file("/L/big.txt", b"0123456789", 900).sized("/L/big.txt", 700 * MIB);
    fs.file("/R/big.txt", b"0123456789", 100).sized("/R/big.txt", 700 * MIB);
    fs.space.set(Some((600 * MIB, MIB)));

    let plan = plan_copy_items(&fs, "/L", "/R", &[RowRef::file("big.txt")], ConflictMode::NewerWins);
    assert!(plan.disk.needs_prerelease, "要用户拍板：{:?}", plan.disk);
    assert!(!plan.ok, "默认不放行");
    assert_eq!(fs.writes.get(), 0);

    // 勾了之后能写，并且记账里体现"失去了回滚保护"。
    let exec = execute_copy_items(
        &fs,
        "/L",
        "/R",
        &[RowRef::file("big.txt")],
        ConflictMode::NewerWins,
        "S",
        &CancelToken::new(),
        &mut |_| {},
        true,
    );
    assert!(exec.ok, "用户拍过板就不该再被同一道预检挡住：{:?}", exec.last_error);
    assert_eq!(exec.prereleased, 1);
    assert_eq!(fs.body("/R/big.txt").as_deref(), Some(&b"0123456789"[..]));
    assert!(fs.backups().is_empty(), "先删旧的项没有备份");
}

#[test]
fn read_only_target_is_made_writable_before_the_backup_rename() {
    let fs = pair_tree();
    fs.read_only.borrow_mut().insert("/R/newer.txt".to_string());
    let exec = execute_copy_items(
        &fs,
        "/L",
        "/R",
        &[RowRef::file("newer.txt")],
        ConflictMode::NewerWins,
        "S",
        &CancelToken::new(),
        &mut |_| {},
        false,
    );
    assert!(exec.ok, "{:?}", exec.last_error);
    assert_eq!(exec.counts.overwritten, 1);
    assert!(!fs.read_only.borrow().contains("/R/newer.txt"), "覆盖后不该还是只读");
}

#[test]
fn missing_source_is_counted_as_missing_not_failure() {
    let fs = pair_tree();
    let exec = execute_copy_items(
        &fs,
        "/L",
        "/R",
        &[RowRef::file("gone.txt")],
        ConflictMode::NewerWins,
        "S",
        &CancelToken::new(),
        &mut |_| {},
        false,
    );
    assert_eq!(exec.counts.missing, 1);
    assert!(exec.ok, "树与盘不一致是常事，不该挡住其余搬运");
    assert_eq!(exec.failures[0].kind, FailureKind::SourceMissing);
}

#[test]
fn every_top_item_leaves_a_dirty_pair_for_refresh() {
    let fs = pair_tree();
    let exec = execute_copy_items(
        &fs,
        "/L",
        "/R",
        &[RowRef::file("only_l.txt"), RowRef::file("sub/deep.txt")],
        ConflictMode::NewerWins,
        "S",
        &CancelToken::new(),
        &mut |_| {},
        false,
    );
    assert!(exec.dirty_pairs.contains(&("".to_string(), "".to_string())));
    assert!(exec.dirty_pairs.contains(&("sub".to_string(), "sub".to_string())));
}
