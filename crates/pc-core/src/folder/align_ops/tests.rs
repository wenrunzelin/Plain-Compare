//! 对齐类驱动的判据。
//!
//! 与同步类同一套手法：**内存假盘**（`fileops::testfs`）。这里要证的局面
//! 真磁盘造不出来——"回收站不可用"（找块 U 盘才行）、"跨卷移动"（两个分区）、
//! "剪切时目标里有一个文件被挡住"（要手工摆一个同名文件），而它们恰恰是
//! 会丢数据的那几条。

use super::*;
use crate::fileops::MemFs;

fn pair() -> MemFs {
    MemFs::with_pair()
}

/// 落点：镜像到目标侧同层。
fn mirror() -> PasteDest {
    PasteDest::Mirror
}

/// 落点：全部粘进 `dir`。
fn into(dir: &str) -> PasteDest {
    PasteDest::Into(dir.to_string())
}

fn items(pairs: &[(&str, bool)]) -> Vec<RowRef> {
    pairs
        .iter()
        .map(|(rel, is_dir)| RowRef {
            rel: (*rel).to_string(),
            is_dir: *is_dir,
        })
        .collect()
}

// ------------------------------------------------------------ 落点换算

#[test]
fn paste_rel_follows_the_three_mappings() {
    // 选中 lib 里的 helper.js、粘到 src 下 → src/helper.js
    assert_eq!(paste_rel("src", "lib", "lib/helper.js"), "src/helper.js");
    // 选中 lib **目录**整棵粘到 src 下 → src/lib/deep/a.txt
    assert_eq!(paste_rel("src", "", "lib/deep/a.txt"), "src/lib/deep/a.txt");
    // 目标就是比较根 → 原名不动
    assert_eq!(paste_rel("", "", "a.txt"), "a.txt");
}

/// 落点的两个档位：镜像 = rel 不动；进目录 = 目标目录 + 条目名。
///
/// 这一条钉的是**"落点从哪来"只有一处**：入口按选中行算出 `PasteDest`，
/// 预演与执行都只是问 `dst_rel`，谁也不许自己再拼一遍路径。
#[test]
fn paste_dest_maps_mirror_and_into() {
    assert_eq!(PasteDest::Mirror.dst_rel("a/b.txt"), "a/b.txt");
    assert_eq!(PasteDest::Mirror.dst_rel("b.txt"), "b.txt");
    assert_eq!(
        PasteDest::Into("src".to_string()).dst_rel("lib/helper.js"),
        "src/helper.js"
    );
    // 粘的是**单个深层文件**：剥掉它原来的父目录，直接进目标目录。
    // （"整棵子树连目录名一起过去"是另一件事：那时顶层项是目录本身。）
    assert_eq!(
        PasteDest::Into("src".to_string()).dst_rel("lib/deep/a.txt"),
        "src/a.txt"
    );
    // 顶层是目录：目录名留在路径里，整棵挂过去。
    assert_eq!(
        PasteDest::Into("src".to_string()).dst_rel("lib"),
        "src/lib"
    );
    // 落点是比较根也一样：粘的是那一项本身，所以落到根下、名字不动。
    assert_eq!(
        PasteDest::Into(String::new()).dst_rel("lib/deep/a.txt"),
        "a.txt"
    );
    assert_eq!(
        PasteDest::Into(String::new()).dst_rel("a.txt"),
        "a.txt",
        "落点是比较根时原名不动"
    );
}

/// 重命名时光标停在哪：**扩展名之前**，不是末尾。
///
/// 这是界面侧的一条小习惯（`stem_chars`），放在这里测是因为它只认"名字"，
/// 与路径、与盘都无关。
#[test]
fn rename_caret_stops_before_the_extension() {
    assert_eq!(super::stem_chars("a.txt"), Some(1));
    // 多个点取最后一个：`a.tar.gz` → 光标在 `.gz` 之前。
    assert_eq!(super::stem_chars("a.tar.gz"), Some(5));
    // 没有扩展名 / 点开头 / 点结尾 → 停在末尾。
    assert_eq!(super::stem_chars("README"), None);
    assert_eq!(super::stem_chars(".gitignore"), None);
    assert_eq!(super::stem_chars("trailing."), None);
    // 中文名同样按字符数算（不是字节）。
    assert_eq!(super::stem_chars("报告.txt"), Some(2));
}

/// 粘**整棵目录**到指定落点：树内的子目录与文件必须保持原结构。
///
/// 2026-11-08 的真 bug（搭档实测）：树内子项的落点被 `PasteDest::dst_rel`
/// 重新算了一遍，而那个函数是给**顶层条目**用的（`Into` 会剥掉它原来的父目录）。
/// 再剥一次，整棵树就被拍平到落点根下 —— 于是"文件夹建好了，里面是空的"，
/// 而剪切的完整性校验按树结构逐项比、当然找不到，源不敢删（保护生效）。
#[test]
fn paste_into_keeps_the_subtree_shape() {
    let fs = pair();
    fs.dir("/L/sub");
    fs.dir("/L/sub/deep");
    fs.file("/L/sub/a.txt", b"a", 100)
        .file("/L/sub/deep/b.txt", b"b", 100);

    let plan = plan_paste(
        &fs,
        "/L",
        "/R",
        &items(&[("sub", true)]),
        &into("dest"),
        false,
    );
    let dirs: Vec<&str> = plan
        .entries
        .iter()
        .filter(|e| e.is_dir)
        .map(|e| e.dst_rel.as_str())
        .collect();
    assert_eq!(dirs, vec!["dest/sub", "dest/sub/deep"], "父先子后、层级不丢");

    let files: Vec<&str> = plan
        .entries
        .iter()
        .filter(|e| !e.is_dir)
        .map(|e| e.dst_rel.as_str())
        .collect();
    assert!(files.contains(&"dest/sub/a.txt"), "{files:?}");
    assert!(files.contains(&"dest/sub/deep/b.txt"), "{files:?}");
}

/// 整棵目录**真的落到盘上**，而且剪切校验通过、源被删掉。
///
/// 这一条是上一条的端到端版：光看清单的 dst_rel 还不够，要证明
/// `execute_paste` 按那份清单写出来的东西与 `tree_fully_copied` 的查法一致。
#[test]
fn cut_a_tree_lands_then_deletes_the_source() {
    let fs = pair();
    // **跨卷**：同卷剪切是整棵 rename（原子），走的不是"照清单写"那条路；
    // 而这条 bug 在"照清单写"里。假盘的 rename 只搬单个路径、不搬子树，
    // 正好逼出跨卷分支。
    fs.volume("/R");
    fs.dir("/L/sub");
    fs.file("/L/sub/a.txt", b"aaaa", 100)
        .file("/L/sub/b.txt", b"bb", 100);

    let rep = execute_paste(
        &fs,
        "/L",
        "/R",
        &items(&[("sub", true)]),
        &into(""),
        true,
        "S",
        &CancelToken::new(),
        &mut |_| {},
    );
    assert!(rep.ok, "{:?}", rep.last_error);
    assert_eq!(rep.counts.moved, 0, "跨卷不该走改名");
    assert_eq!(fs.body("/R/sub/a.txt").as_deref(), Some(&b"aaaa"[..]));
    assert_eq!(fs.body("/R/sub/b.txt").as_deref(), Some(&b"bb"[..]));
    // 校验通过才删源 —— 这是剪切唯一会销毁数据的一步。
    assert!(!fs.has("/L/sub"), "整棵搬成功之后源目录应当被删掉");
}

/// 镜像模式下**每项各自归位**：不同父目录的多项不会被塞进同一个目录。
#[test]
fn mirror_keeps_each_item_under_its_own_parent() {
    let fs = pair();
    fs.file("/L/a/x.txt", b"1", 100).file("/L/b/y.txt", b"2", 100);
    let plan = plan_paste(
        &fs,
        "/L",
        "/R",
        &items(&[("a/x.txt", false), ("b/y.txt", false)]),
        &mirror(),
        false,
    );
    assert_eq!(plan.counts.new, 2);
    let dsts: Vec<String> = plan
        .entries
        .iter()
        .filter(|e| !e.is_dir)
        .map(|e| e.dst_rel.clone())
        .collect();
    assert!(dsts.contains(&"a/x.txt".to_string()), "{dsts:?}");
    assert!(dsts.contains(&"b/y.txt".to_string()), "{dsts:?}");
}

#[test]
fn paste_rel_needs_a_separator_not_a_prefix() {
    // `lib` 不能把 `lib2/x` 也吃掉（前缀相同但不是一个目录）
    assert_eq!(paste_rel("src", "lib", "lib2/x.txt"), "src/lib2/x.txt");
    // 粘到同一个目录：名字不变
    assert_eq!(paste_rel("lib", "lib", "lib/a.txt"), "lib/a.txt");
}

// ------------------------------------------------------------ 判据

#[test]
fn alignment_never_overwrites_an_existing_target() {
    let fs = pair();
    fs.file("/L/a.txt", b"new", 900).file("/R/a.txt", b"old", 100);
    // 目标存在 = Blocked（请先删），不是"跳过"。
    assert_eq!(
        decide_paste(&fs, "/L/a.txt", "/R/a.txt").0,
        PasteAction::Blocked
    );
    // 目标不存在 = 写。
    assert_eq!(
        decide_paste(&fs, "/L/a.txt", "/R/b.txt").0,
        PasteAction::Write
    );
    // 目标是目录 = 类型冲突，不猜。
    fs.dir("/R/c.txt");
    assert_eq!(
        decide_paste(&fs, "/L/a.txt", "/R/c.txt").0,
        PasteAction::TypeConflict
    );
    // 源不在 = Missing。
    assert_eq!(
        decide_paste(&fs, "/L/gone.txt", "/R/x.txt").0,
        PasteAction::Missing
    );
}

// ------------------------------------------------------------ 预演

#[test]
fn plan_is_read_only_and_counts_what_happens() {
    let fs = pair();
    fs.file("/L/new.txt", b"12345", 500)
        .file("/L/hit.txt", b"x", 500)
        .file("/R/hit.txt", b"y", 100);
    let before = fs.writes.get();
    let plan = plan_paste(&fs, "/L", "/R", &items(&[("new.txt", false), ("hit.txt", false)]), &mirror(), false);

    assert!(plan.ok);
    assert_eq!(plan.counts.new, 1, "一个要新建");
    assert_eq!(plan.counts.blocked, 1, "一个被同名项挡住");
    assert_eq!(plan.bytes, 5, "字节只算真要写的");
    assert_eq!(plan.planned, vec!["new.txt".to_string()], "清单只列要写的");
    assert_eq!(plan.blocked_list, vec!["hit.txt".to_string()], "被挡的单列一段");
    assert_eq!(fs.writes.get(), before, "预演一个字节都不许写");
    // "全部被挡"这一档界面要换标题，别让它说成"已经是最新的"。
    let all = plan_paste(&fs, "/L", "/R", &items(&[("hit.txt", false)]), &mirror(), false);
    assert!(all.counts.all_blocked());
}

#[test]
fn plan_expands_directories_parent_first() {
    let fs = pair();
    fs.file("/L/sub/a.txt", b"a", 100).file("/L/sub/deep/b.txt", b"bb", 100);
    let plan = plan_paste(&fs, "/L", "/R", &items(&[("sub", true)]), &mirror(), false);
    assert_eq!(plan.counts.new, 2);
    assert_eq!(plan.counts.dirs, 2, "sub 与 sub/deep 都算");
    // 父先子后：空目录也要建出来，顺序反了建不了子目录。
    let dirs: Vec<(usize, String)> = plan
        .entries
        .iter()
        .filter(|e| e.is_dir)
        .enumerate()
        .map(|(i, e)| (i, e.src_rel.clone()))
        .collect();
    let pos_sub = plan.entries.iter().position(|e| e.src_rel == "sub").unwrap();
    let pos_deep = plan
        .entries
        .iter()
        .position(|e| e.src_rel == "sub/deep")
        .unwrap();
    assert!(pos_sub < pos_deep, "父目录必须先于子目录进清单: {dirs:?}");
    // 目标 rel 带上了目录名：粘到根 → sub/...
    assert!(plan.entries.iter().any(|e| e.dst_rel == "sub/deep/b.txt"));
}

#[test]
fn plan_marks_missing_source_inside_a_tree() {
    let fs = pair();
    fs.file("/L/sub/a.txt", b"a", 100);
    // 顶层目录在盘上没了（视图里那一行还在，是扫描之后被别人删掉的）。
    fs.dirs.borrow_mut().remove("/L/sub");
    fs.files.borrow_mut().remove("/L/sub/a.txt");
    let plan = plan_paste(&fs, "/L", "/R", &items(&[("sub", true)]), &mirror(), false);
    assert_eq!(plan.counts.missing, 1);
    assert!(plan.entries.iter().any(|e| e.action == PasteAction::Missing));
    assert!(plan.counts.nothing_to_do(), "没有一样东西可写");
}

// ------------------------------------------------------------ 执行：复制

#[test]
fn paste_copies_and_syncs_the_timestamp() {
    let fs = pair();
    fs.file("/L/a.txt", b"hello", 700);
    let cancel = CancelToken::new();
    let mut seen = Vec::new();
    let mut on = |p: CopyProgress| seen.push(p.files_done);
    let rep = execute_paste(
        &fs,
        "/L",
        "/R",
        &items(&[("a.txt", false)]),
        &mirror(),
        false,
        "S",
        &cancel,
        &mut on,
    );
    assert!(rep.ok);
    assert_eq!(rep.counts.new, 1);
    assert_eq!(fs.body("/R/a.txt").as_deref(), Some(&b"hello"[..]));
    assert_eq!(
        *fs.mtime.borrow().get("/R/a.txt").unwrap(),
        700,
        "时间戳必须跟源一致，否则下一次比较会显示成较新"
    );
    assert_eq!(fs.body("/L/a.txt").as_deref(), Some(&b"hello"[..]), "复制不动源");
}

#[test]
fn paste_into_a_subdirectory_lands_under_that_directory() {
    let fs = pair();
    fs.dir("/R/src").file("/L/lib/helper.js", b"js", 100);
    let cancel = CancelToken::new();
    let rep = execute_paste(
        &fs,
        "/L",
        "/R",
        &items(&[("lib/helper.js", false)]),
        &into("src"),
        false,
        "S",
        &cancel,
        &mut |_| {},
    );
    assert!(rep.ok);
    assert_eq!(fs.body("/R/src/helper.js").as_deref(), Some(&b"js"[..]));
    assert!(!fs.has("/R/src/lib/helper.js"), "不该多套一层目录");
}

// ------------------------------------------------------------ 执行：同卷剪切

#[test]
fn same_volume_cut_is_a_rename_and_writes_nothing() {
    let fs = pair();
    fs.file("/L/a.txt", b"12345", 100).dir("/R/sub");
    let before = fs.writes.get();
    let cancel = CancelToken::new();
    let rep = execute_paste(
        &fs,
        "/L",
        "/R",
        &items(&[("a.txt", false)]),
        &into("sub"),
        true,
        "S",
        &cancel,
        &mut |_| {},
    );
    assert!(rep.ok, "{:?}", rep.last_error);
    assert_eq!(rep.counts.moved, 1);
    assert_eq!(fs.writes.get(), before, "改名不许写数据");
    assert!(!fs.has("/L/a.txt"), "源该消失");
    assert_eq!(fs.body("/R/sub/a.txt").as_deref(), Some(&b"12345"[..]));
}

#[test]
fn same_volume_cut_onto_an_existing_name_changes_nothing() {
    let fs = pair();
    fs.file("/L/a.txt", b"new", 900).file("/R/a.txt", b"old", 100);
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
    assert_eq!(rep.counts.blocked, 1);
    assert_eq!(rep.counts.moved, 0);
    assert_eq!(fs.body("/R/a.txt").as_deref(), Some(&b"old"[..]), "不许覆盖");
    assert_eq!(fs.body("/L/a.txt").as_deref(), Some(&b"new"[..]), "源也不许动");
}

// ------------------------------------------------------------ 执行：跨卷剪切

#[test]
fn cross_volume_cut_copies_then_deletes_the_source() {
    let fs = pair();
    fs.volume("/R"); // /R 是另一个卷 → 剪切不能改名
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
    assert!(rep.ok, "{:?}", rep.failures);
    assert_eq!(rep.counts.new, 1, "跨卷剪切走复制");
    assert_eq!(fs.body("/R/a.txt").as_deref(), Some(&b"hello"[..]));
    assert!(!fs.has("/L/a.txt"), "复制成功且校验通过后才删源");
    assert!(rep.sources_kept.is_empty());
}

/// 旧栈踩过的坑（搭档 2026-10-16 实测）：目标里有一个同名文件被挡住，
/// 复制"没全成功"，但目录建出来了 —— 只看目录在不在就删源，等于把没搬过去的
/// 文件连同源一起丢掉。这一条必须逐文件比。
#[test]
fn cut_keeps_the_source_when_the_tree_did_not_fully_land() {
    let fs = pair();
    fs.volume("/R");
    fs.file("/L/sub/a.txt", b"aaa", 100)
        .file("/L/sub/b.txt", b"bbb", 100);
    // 目标侧已经有一个 sub/b.txt → 它会被 blocked，整棵树不完整。
    fs.file("/R/sub/b.txt", b"old", 50);
    let cancel = CancelToken::new();
    let rep = execute_paste(
        &fs,
        "/L",
        "/R",
        &items(&[("sub", true)]),
        &mirror(),
        true,
        "S",
        &cancel,
        &mut |_| {},
    );
    assert!(!rep.ok, "源没删成，这一批不算成功");
    assert_eq!(rep.counts.blocked, 1);
    assert!(
        fs.has("/L/sub/b.txt"),
        "被挡下的文件必须留在源里，不能跟着目录一起没"
    );
    assert!(
        fs.has("/L/sub/a.txt"),
        "整棵都不删：缺一个文件就不算搬完"
    );
    assert_eq!(rep.sources_kept, vec!["sub".to_string()]);
    // 目标侧老文件一个字都没动。
    assert_eq!(fs.body("/R/sub/b.txt").as_deref(), Some(&b"old"[..]));
}

#[test]
fn cancel_keeps_the_source() {
    let fs = pair();
    fs.volume("/R");
    fs.file("/L/a.txt", b"hello", 100);
    let cancel = CancelToken::new();
    cancel.cancel();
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
    assert!(rep.cancelled);
    assert!(fs.has("/L/a.txt"), "取消后源必须还在");
}

#[test]
fn empty_clipboard_does_nothing() {
    let fs = pair();
    let clip = Clip::default();
    assert!(clip.is_empty());
    let mut c = clip.clone();
    c.assign(Vec::new(), true, "/L", 0);
    assert!(c.is_empty(), "空批按清空处理，不留上一批的残影");
    assert!(!c.is_cut, "清空后连剪切标记一起清");
    let _ = fs;
}

#[test]
fn clip_summary_says_cut_or_copy() {
    let mut c = Clip::default();
    c.assign(items(&[("a", false), ("b", false)]), true, "/L", 0);
    assert_eq!(c.len(), 2, "项数由 core 报，句子由界面拼");
    c.assign(items(&[("a", false)]), false, "/L", 0);
    assert_eq!(c.len(), 1);
}

// ------------------------------------------------------------ 删除

#[test]
fn delete_goes_to_the_recycle_bin_by_default() {
    let fs = pair();
    fs.with_recycle();
    fs.file("/L/a.txt", b"hello", 100);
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
    assert!(rep.ok);
    assert_eq!(rep.recycled, 1);
    assert_eq!(rep.files, 1);
    assert_eq!(rep.bytes, 5);
    assert!(!fs.has("/L/a.txt"), "盘上该没了");
    assert!(fs.recycled.borrow().contains("/L/a.txt"), "是进回收站，不是删掉");
}

/// 01-§3 的硬规矩：回收站不可用时**绝不静默降级成永久删除**。
#[test]
fn unavailable_recycle_bin_never_falls_back_to_permanent() {
    let fs = pair(); // 默认假盘没有回收站
    fs.file("/L/a.txt", b"hello", 100);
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
    assert!(rep.needs_ask(), "必须停下来问用户");
    assert_eq!(rep.reason, Some(RecycleReason::Removable));
    assert!(!rep.ok);
    assert_eq!(rep.files, 0, "没删掉的不许计入统计");
    assert!(fs.has("/L/a.txt"), "盘上必须原样不动");
}

#[test]
fn user_approved_force_delete_works_where_the_bin_does_not() {
    let fs = pair();
    fs.file("/L/a.txt", b"hello", 100).dir("/L/sub").file("/L/sub/b.txt", b"bb", 9);
    let cancel = CancelToken::new();
    // 用户已经拍过板 → 不支持的位置直接强删（含整棵目录）。
    let rep = execute_delete(
        &fs,
        ("/L", "/R"),
        "/L",
        &items(&[("a.txt", false), ("sub", true)]),
        DeleteMode::RecycleElsePermanent,
        &cancel,
        &mut |_| {},
    );
    assert!(rep.ok);
    assert_eq!(rep.forced, 2);
    assert_eq!(rep.files, 2);
    assert_eq!(rep.dirs, 1, "目录自己也占一个");
    assert_eq!(rep.bytes, 7);
    assert!(!fs.has("/L/a.txt"));
    assert!(!fs.has("/L/sub/b.txt"));
    assert!(!fs.has("/L/sub"));
}

#[test]
fn permanent_mode_purges_without_asking() {
    let fs = pair();
    fs.with_recycle();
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
    assert_eq!(rep.purged, 1);
    assert_eq!(rep.recycled, 0, "用户没勾「放回收站」就别多事");
}

/// 03-§5.3 第四点：删除集里任何条目覆盖到任一侧的比较根 → 一律跳过。
/// 左右根**嵌套**时只有落到盘上绝对路径才判得出来。
#[test]
fn delete_never_touches_a_comparison_root() {
    let fs = MemFs::new();
    fs.dir("/L").dir("/L/sub").dir("/R");
    fs.file("/L/sub/x.txt", b"x", 1);
    let cancel = CancelToken::new();
    // 比较 /L 与 /L/sub：右侧比较根正好是左侧的一个子目录。
    let rep = execute_delete(
        &fs,
        ("/L", "/L/sub"),
        "/L",
        &items(&[("sub", true)]),
        DeleteMode::RecycleElsePermanent,
        &cancel,
        &mut |_| {},
    );
    assert_eq!(rep.guarded, 1, "这一条目就是右根，删了会话就只剩一侧");
    assert_eq!(rep.guarded_list, vec!["sub".to_string()]);
    assert!(fs.has("/L/sub/x.txt"), "一个文件都不许没");
    assert!(rep.ok, "按规则不删不算失败");
}

/// 按可见文件删除后的收尾：只清**真正变空**的目录；目录里还有被视图过滤隐藏的
/// 相同文件时，`remove_dir` 自然失败，父目录不会被误删。
#[test]
fn delete_with_prune_cleans_only_truly_empty_folders() {
    let fs = pair();
    fs.file("/L/sub/a.txt", b"a", 100)
        .file("/L/sub/deep/b.txt", b"b", 100)
        .file("/L/sub/hidden_same.txt", b"h", 100);
    let cancel = CancelToken::new();
    let rep = execute_delete_with_prune(
        &fs,
        ("/L", "/R"),
        "/L",
        &items(&[("sub/a.txt", false), ("sub/deep/b.txt", false)]),
        &["sub".to_string(), "sub/deep".to_string()],
        DeleteMode::Permanent,
        &cancel,
        &mut |_| {},
    );
    assert!(rep.ok);
    assert_eq!(rep.files, 2);
    assert_eq!(rep.pruned, 1, "deep 空了被清掉；sub 里还有隐藏文件");
    assert!(!fs.has("/L/sub/deep"));
    assert!(fs.has("/L/sub/hidden_same.txt"), "隐藏的相同文件一个都不能动");
    assert!(fs.has("/L/sub"), "非空父目录不能删");
}

/// 所选文件夹下可见文件全部删掉且目录真的空了 → 所选文件夹自身也清理掉。
#[test]
fn delete_with_prune_removes_selected_folder_when_it_becomes_empty() {
    let fs = pair();
    fs.file("/L/sub/only.txt", b"x", 1);
    let cancel = CancelToken::new();
    let rep = execute_delete_with_prune(
        &fs,
        ("/L", "/R"),
        "/L",
        &items(&[("sub/only.txt", false)]),
        &["sub".to_string()],
        DeleteMode::Permanent,
        &cancel,
        &mut |_| {},
    );
    assert!(rep.ok);
    assert_eq!(rep.pruned, 1);
    assert!(!fs.has("/L/sub/only.txt"));
    assert!(!fs.has("/L/sub"), "空了的所选文件夹自身也清掉");
}

/// 剪切可见文件：目标父目录按需创建，源侧空目录按候选清理，藏在目录里的
/// 相同文件同样保住父目录。
#[test]
fn cut_paste_with_prune_creates_target_parent_and_cleans_empty_source() {
    let fs = pair();
    fs.file("/L/sub/a.txt", b"a", 100);
    let cancel = CancelToken::new();
    let rep = execute_paste_with_prune(
        &fs,
        "/L",
        "/R",
        &items(&[("sub/a.txt", false)]),
        &mirror(),
        true,
        &["sub".to_string()],
        "S",
        &cancel,
        &mut |_| {},
    );
    assert!(rep.ok);
    assert_eq!(rep.counts.moved, 1);
    assert_eq!(rep.pruned, 1);
    assert_eq!(fs.body("/R/sub/a.txt").as_deref(), Some(&b"a"[..]));
    assert!(!fs.has("/L/sub"), "源侧空目录被清理");
}

#[test]
fn cut_paste_with_prune_keeps_source_folder_with_hidden_file() {
    let fs = pair();
    fs.file("/L/sub/a.txt", b"a", 100)
        .file("/L/sub/hidden.txt", b"h", 100);
    let cancel = CancelToken::new();
    let rep = execute_paste_with_prune(
        &fs,
        "/L",
        "/R",
        &items(&[("sub/a.txt", false)]),
        &mirror(),
        true,
        &["sub".to_string()],
        "S",
        &cancel,
        &mut |_| {},
    );
    assert!(rep.ok);
    assert_eq!(rep.pruned, 0);
    assert!(fs.has("/L/sub/hidden.txt"));
    assert!(fs.has("/L/sub"));
    assert!(!fs.has("/L/sub/a.txt"));
}

#[test]
fn delete_plan_lists_each_item_with_its_size() {
    let fs = pair();
    fs.file("/L/a.txt", b"abc", 1).dir("/L/sub").file("/L/sub/b.txt", b"de", 1);
    let plan = plan_delete(&fs, "/L", &items(&[("a.txt", false), ("sub", true)]));
    assert_eq!(plan.files, 2);
    assert_eq!(plan.dirs, 1);
    assert_eq!(plan.bytes, 5);
    assert_eq!(plan.items.len(), 2);
    assert_eq!(plan.items[1].rel, "sub");
    assert!(plan.items[1].is_dir);
    assert_eq!(plan.items[1].files, 1);
}

#[test]
fn delete_plan_marks_items_already_gone() {
    let fs = pair();
    fs.dir("/L");
    let plan = plan_delete(&fs, "/L", &items(&[("gone.txt", false)]));
    assert_eq!(plan.missing, 1);
    assert_eq!(plan.files, 0);
    assert!(plan.items[0].missing);
}

// ------------------------------------------------------------ 重命名

#[test]
fn rename_rejects_the_three_lines() {
    let fs = pair();
    fs.file("/L/a.txt", b"x", 1);

    // ③ 名字不合法
    assert!(name_problem("").is_some());
    assert!(name_problem("   ").is_some());
    assert!(name_problem(".").is_some());
    assert!(name_problem("..").is_some());
    assert!(name_problem("a/b.txt").is_some());
    assert!(name_problem("a:b").is_some());
    assert!(name_problem("a*").is_some());
    assert!(name_problem("trailing.").is_some(), "结尾的点会被 Windows 静默吃掉");
    assert!(name_problem("ok.txt").is_none());

    // ① 换了等于没换
    let p = plan_rename(&fs, "/L", "a.txt", false, " a.txt ");
    assert!(!p.ok);
    assert_eq!(
        p.last_error.as_ref().map(|m| m.key),
        Some(crate::lang::keys::ERR_RENAME_SAME)
    );

    // ② 目标已存在
    fs.file("/L/b.txt", b"y", 1);
    let p = plan_rename(&fs, "/L", "a.txt", false, "b.txt");
    assert!(!p.ok);
    assert_eq!(
        p.last_error.as_ref().map(|m| m.key),
        Some(crate::lang::keys::ERR_RENAME_FILE_EXISTS)
    );
}

#[test]
fn rename_allows_a_case_only_change() {
    let fs = pair();
    fs.file("/L/abc.txt", b"x", 1);
    // Windows 不区分大小写：目标"已存在"其实就是自己，必须放过。
    let mut p = plan_rename(&fs, "/L", "abc.txt", false, "ABC.txt");
    assert!(p.ok, "{:?}", p.last_error);
    let cancel = CancelToken::new();
    let _ = &cancel;
    assert!(execute_rename(&fs, "/L", &mut p));
}

#[test]
fn rename_moves_the_row_and_keeps_the_content() {
    let fs = pair();
    fs.file("/L/sub/a.txt", b"body", 1);
    let mut p = plan_rename(&fs, "/L", "sub/a.txt", false, "b.txt");
    assert!(p.ok, "{:?}", p.last_error);
    assert_eq!(p.new_rel, "sub/b.txt");
    assert!(execute_rename(&fs, "/L", &mut p));
    assert!(!fs.has("/L/sub/a.txt"));
    assert_eq!(fs.body("/L/sub/b.txt").as_deref(), Some(&b"body"[..]));
}

#[test]
fn rename_refuses_the_comparison_root() {
    let fs = pair();
    let p = plan_rename(&fs, "/L", "", true, "x");
    assert!(!p.ok);
    assert_eq!(
        p.last_error.as_ref().map(|m| m.key),
        Some(crate::lang::keys::ERR_RENAME_ROOT)
    );
}

// ------------------------------------------------------------ 冗余子项

#[test]
fn clip_drops_children_of_a_selected_directory() {
    let got = normalize_clip_items(&items(&[
        ("sub", true),
        ("sub/a.txt", false),
        ("other.txt", false),
    ]));
    assert_eq!(got.len(), 2, "父目录已整棵包含的子项不重复搬");
    assert!(got.iter().any(|r| r.rel == "sub"));
    assert!(got.iter().any(|r| r.rel == "other.txt"));
    // 名字前缀但不是子目录：不能当成冗余。
    let got = normalize_clip_items(&items(&[("sub", true), ("subway.txt", false)]));
    assert_eq!(got.len(), 2);
}


// ------------------------------------------------------------ 预演可取消（O-04）

/// 包一层 MemFs：`list` 计数，数到 `left` 次时把取消旗立起来——模拟大子树预演途中取消。
struct CancelAfterLists<'a> {
    fs: &'a MemFs,
    cancel: &'a CancelToken,
    left: std::cell::Cell<usize>,
}

impl OpFs for CancelAfterLists<'_> {
    fn attr(&self, path: &str) -> crate::fileops::EntryAttr {
        self.fs.attr(path)
    }
    fn list(&self, dir: &str) -> Vec<(String, bool)> {
        let left = self.left.get();
        if left == 0 {
            self.cancel.cancel();
        } else {
            self.left.set(left - 1);
        }
        self.fs.list(dir)
    }
    fn copy_file(
        &self,
        src: &str,
        dst: &str,
        cancel: &CancelToken,
        on_progress: &mut dyn FnMut(u64, u64),
    ) -> Result<u64, crate::fileops::CopyError> {
        self.fs.copy_file(src, dst, cancel, on_progress)
    }
    fn force_dir(&self, dir: &str) -> bool {
        self.fs.force_dir(dir)
    }
    fn rename(&self, src: &str, dst: &str) -> bool {
        self.fs.rename(src, dst)
    }
    fn remove_file(&self, path: &str) -> bool {
        self.fs.remove_file(path)
    }
    fn remove_dir(&self, dir: &str) -> bool {
        self.fs.remove_dir(dir)
    }
    fn set_writable(&self, path: &str, writable: bool) -> bool {
        self.fs.set_writable(path, writable)
    }
    fn set_mtime(&self, path: &str, unix_secs: i64) -> bool {
        self.fs.set_mtime(path, unix_secs)
    }
    fn space(&self, dir: &str) -> Option<(u64, u64)> {
        self.fs.space(dir)
    }
    fn same_volume(&self, a: &str, b: &str) -> bool {
        self.fs.same_volume(a, b)
    }
    fn recycle_available(&self, path: &str) -> Option<RecycleReason> {
        self.fs.recycle_available(path)
    }
    fn recycle(&self, path: &str) -> RecycleOutcome {
        self.fs.recycle(path)
    }
    fn fingerprint(&self, path: &str) -> String {
        self.fs.fingerprint(path)
    }
}

fn big_tree(fs: &MemFs, root: &str, dirs: usize, files: usize) {
    for d in 0..dirs {
        fs.dir(&format!("{root}/d{d}"));
        for f in 0..files {
            fs.file(&format!("{root}/d{d}/f{f}.txt"), b"x", 1);
        }
    }
}

#[test]
fn delete_preview_cancellable_is_read_only_and_cancels_midway() {
    let fs = pair();
    big_tree(&fs, "/L/big", 12, 11);
    fs.writes.set(0);
    let before_files = fs.files.borrow().len();
    let before_dirs = fs.dirs.borrow().len();
    let its = items(&[("big", true)]);

    let plan = plan_delete_cancellable(&fs, "/L", &its, None).expect("不取消应出计划");
    assert_eq!(plan.files, 132);
    assert_eq!(plan.dirs, 13);
    assert_eq!(fs.writes.get(), 0, "预演一个字节都没写");
    assert_eq!(fs.files.borrow().len(), before_files);

    // 开跑前已取消 → 直接 None，不盘查。
    let pre = CancelToken::new();
    pre.cancel();
    assert!(plan_delete_cancellable(&fs, "/L", &its, Some(&pre)).is_none());
    assert_eq!(fs.writes.get(), 0);

    // 量到第 3 次 list 时取消 → None、零写入、目录原样。
    let mid = CancelToken::new();
    let spy = CancelAfterLists {
        fs: &fs,
        cancel: &mid,
        left: std::cell::Cell::new(3),
    };
    assert!(plan_delete_cancellable(&spy, "/L", &its, Some(&mid)).is_none());
    assert_eq!(fs.writes.get(), 0, "取消后无任何写盘副作用");
    assert_eq!(fs.files.borrow().len(), before_files);
    assert_eq!(fs.dirs.borrow().len(), before_dirs);
}

#[test]
fn paste_preview_cancellable_is_read_only_and_cancels_midway() {
    let fs = pair();
    big_tree(&fs, "/L/big", 10, 10);
    fs.writes.set(0);
    let before_files = fs.files.borrow().len();
    let its = items(&[("big", true)]);

    let plan = plan_paste_cancellable(&fs, "/L", "/R", &its, &mirror(), false, None)
        .expect("不取消应出计划");
    assert_eq!(plan.counts.new, 100);
    assert_eq!(plan.counts.dirs, 11);
    assert_eq!(fs.writes.get(), 0, "预演一个字节都没写");

    let pre = CancelToken::new();
    pre.cancel();
    assert!(
        plan_paste_cancellable(&fs, "/L", "/R", &its, &mirror(), false, Some(&pre)).is_none()
    );

    let mid = CancelToken::new();
    let spy = CancelAfterLists {
        fs: &fs,
        cancel: &mid,
        left: std::cell::Cell::new(3),
    };
    assert!(
        plan_paste_cancellable(&spy, "/L", "/R", &its, &mirror(), false, Some(&mid)).is_none()
    );
    assert_eq!(fs.writes.get(), 0);
    assert_eq!(fs.files.borrow().len(), before_files);
    assert!(
        fs.dirs.borrow().iter().all(|d| !d.starts_with("/R/big")),
        "预演没在目标侧建目录"
    );
}
