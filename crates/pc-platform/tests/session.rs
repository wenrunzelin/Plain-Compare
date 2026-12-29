use std::path::PathBuf;
use std::sync::Arc;

use pc_platform::file_manager::FileManager;
use pc_platform::page_session::{AttachErr, PageSession};

fn tmp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pcl_sess_{}_{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_file(dir: &PathBuf, name: &str, text: &str) -> String {
    let p = dir.join(name);
    std::fs::write(&p, text).unwrap();
    p.to_str().unwrap().to_string()
}

/// 打开两侧 → 自动建 Aligner；版本记上。
#[test]
fn open_both_sides_builds_aligner() {
    let dir = tmp_dir("open");
    let a = write_file(&dir, "a.txt", "a\nb");
    let b = write_file(&dir, "b.txt", "a\nB");
    let mut s = PageSession::new();
    s.open(0, &a).unwrap();
    assert!(s.aligner().is_err(), "只开一侧不能建表");
    s.open(1, &b).unwrap();
    assert!(s.aligner().is_ok());
    assert_eq!(s.rev(0), 1);
    assert_eq!(s.file(0).unwrap().line_count(), 2);
    let v = s.aligner().unwrap().get_view(0, 10);
    assert_eq!(v.rows.len(), 2);
}

/// 保存：`getEditedDoc → write_blocks`，磁盘真的变了、版本跟上。
#[test]
fn save_writes_edited_block_to_disk() {
    let dir = tmp_dir("save");
    let a = write_file(&dir, "a.txt", "a\nb");
    let b = write_file(&dir, "b.txt", "a\nB");
    let mut s = PageSession::new();
    s.open(0, &a).unwrap();
    s.open(1, &b).unwrap();
    s.aligner_mut().unwrap().set_row(1, 0, "B").unwrap();
    let w = s.save(0).unwrap().expect("有编辑要写");
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "a\nB");
    assert_eq!(w.bytes, 3);
    assert_eq!(s.rev(0), 2, "保存后文件版本 +1");
    let ev = s.pump();
    assert!(ev.iter().any(|(side, _)| *side == 0));
    assert!(s.pump().is_empty(), "取走即清");

    // 第 1 栏没编辑：保存是空操作。
    assert!(s.save(1).unwrap().is_none());
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "a\nB");
}

/// D2：`detach` 放掉门面（含 Aligner 里的 `Arc<Lines>`），版本归零；可重新打开。
#[test]
fn detach_releases_lines_and_resets_rev() {
    let dir = tmp_dir("detach");
    let a = write_file(&dir, "a.txt", "a\nb");
    let b = write_file(&dir, "b.txt", "a\nb");
    let mut s = PageSession::new();
    s.open(0, &a).unwrap();
    let weak = Arc::downgrade(s.file(0).unwrap().lines());
    s.open(1, &b).unwrap();

    let gone = s.detach(0);
    assert!(gone.is_some());
    assert!(s.aligner().is_err(), "缺一侧 → 对齐门面一起丢");
    assert_eq!(s.rev(0), 0);
    drop(gone); // 调用方放掉最后那个 FileManager 句柄
    assert!(weak.upgrade().is_none(), "旧快照没人持有了（Aligner 也放了）");

    s.open(0, &a).unwrap();
    assert!(s.aligner().is_ok(), "重开能再建表");
    assert_eq!(s.rev(0), 1);
}

/// 装配错误：重复登记 / 坏侧号。
#[test]
fn attach_errors() {
    let dir = tmp_dir("errs");
    let a = write_file(&dir, "a.txt", "x");
    let mut s = PageSession::new();
    s.attach_file(0, FileManager::open(&a).unwrap()).unwrap();
    assert_eq!(
        s.attach_file(0, FileManager::open(&a).unwrap()),
        Err(AttachErr::AlreadyAttached(0))
    );
    assert_eq!(
        s.attach_file(2, FileManager::open(&a).unwrap()),
        Err(AttachErr::BadSide(2))
    );
}

/// 外部改动 → reload 察觉，并且对齐门面按新快照重建。
#[test]
fn reload_rebuilds_on_external_change() {
    let dir = tmp_dir("reload");
    let a = write_file(&dir, "a.txt", "a\nb");
    let b = write_file(&dir, "b.txt", "a\nb");
    let mut s = PageSession::new();
    s.open(0, &a).unwrap();
    s.open(1, &b).unwrap();
    assert_eq!(s.aligner().unwrap().count_rows(), 2);

    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&a, "a\nb\nc").unwrap();
    let out = s.reload(0).unwrap();
    assert!(out.changed, "外部改过");
    assert_eq!(s.aligner().unwrap().count_rows(), 3, "新快照重建了表");
    assert_eq!(s.rev(0), 2);
}

/// 心跳：没改 → 空；改一栏 → 1 个；两栏 → 2 个；重读后回到空。
#[test]
fn heartbeat_reports_externally_modified_sides() {
    let dir = tmp_dir("beat");
    let a = write_file(&dir, "a.txt", "a\nb");
    let b = write_file(&dir, "b.txt", "a\nb");
    let mut s = PageSession::new();
    s.open(0, &a).unwrap();
    s.open(1, &b).unwrap();
    assert!(s.heartbeat().is_empty(), "没改");

    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&a, "a\nb\nc").unwrap();
    let h = s.heartbeat();
    assert_eq!(h.len(), 1, "只改了第 0 栏");
    assert_eq!(h[0].0, 0);
    assert!(h[0].1 > 0, "带修改时间");
    assert!(s.aligner().unwrap().count_rows() == 2, "心跳不自动重读");

    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&b, "a\nB").unwrap();
    let h2 = s.heartbeat();
    assert_eq!(h2.len(), 2, "两栏都改了");
    assert_eq!((h2[0].0, h2[1].0), (0, 1));

    s.reload(0).unwrap();
    s.reload(1).unwrap();
    assert!(s.heartbeat().is_empty(), "重读之后基线更新，回到空");
}

/// 配色角色经**控制器门面**给视图：默认内置；按软件配置取出；换主题后可重取。
#[test]
fn nav_roles_are_provided_by_controller_from_settings() {
    use pc_core::config::Settings;
    use pc_core::theme::{NavRoles, Role};

    let s = Settings::default();
    let mut sess = PageSession::with_settings(&s);
    let roles = sess.nav_roles();
    assert_eq!(roles, NavRoles::builtin(), "默认取内置角色表");
    assert_eq!(roles.changed, Role::NavChanged);
    assert_eq!(roles.left_only, Role::NavLeftOnly);
    assert_eq!(roles.right_only, Role::NavRightOnly);
    assert_eq!(roles.current_frame, Role::FocusRing);

    // 换主题（配置变更）后重取：角色 token 不随深浅主题变（变的是色值）。
    let mut s2 = s.clone();
    s2.ui.theme = "dark".to_string();
    sess.apply_settings(&s2);
    assert_eq!(sess.nav_roles(), NavRoles::from_settings(&s2));

    // 纯控制器（不带配置）也有内置默认，不会让视图拿到空配色。
    let plain = PageSession::new();
    assert_eq!(plain.nav_roles(), NavRoles::builtin());
}

/// F2-8：`AttachErr` 有稳定编号与文案键（界面只认 key）；IO 原因挂在 `source` 上。
#[test]
fn attach_err_has_stable_code_key_and_source() {
    use pc_core::{AppError, IoCause};

    let e = AttachErr::AlreadyAttached(1);
    assert_eq!(e.code(), "PC-E251");
    assert_eq!(e.message_key(), "err.attach.already_attached");
    assert_eq!(e.msg().args, vec!["1".to_string()]);

    let e = AttachErr::BadSide(2);
    assert_eq!(e.code(), "PC-E252");
    assert_eq!(e.message_key(), "err.attach.bad_side");
    assert_eq!(e.msg().args, vec!["2".to_string()]);

    let e = AttachErr::Io(IoCause::other("open failed: x"));
    assert_eq!(e.code(), "PC-E253");
    assert_eq!(e.message_key(), "err.io");
    assert!(std::error::Error::source(&e).is_some());

    // 真路径：打开不存在的文件归 `OpenError::Io`（PC-E262，细节进参数，不进编号）。
    let mut s = PageSession::new();
    let err = s.open(0, "Z:/__pcl_no_such_file__.txt").unwrap_err();
    assert_eq!(err.code(), "PC-E262");
    assert_eq!(err.msg().key, "err.io");
    assert_eq!(err.msg().args.len(), 1);
    assert!(std::error::Error::source(&err).is_some());
}

/// 文本打开错误的结构化契约：每个变体有稳定编号、文案键与参数（界面只认 key）。
#[test]
fn open_err_has_stable_code_key_and_args() {
    use pc_core::{AppError, IoCause};
    use pc_platform::format::OpenError;

    let cases: Vec<(OpenError, &str, &str, usize)> = vec![
        (OpenError::NotThisFormat, "PC-E261", "err.open.not_text", 0),
        (
            OpenError::Io(IoCause::other("disk says no")),
            "PC-E262",
            "err.io",
            1,
        ),
        (
            OpenError::TooLarge {
                bytes: 200,
                limit: 128,
            },
            "PC-E263",
            "err.load.too_big",
            2,
        ),
        (
            OpenError::Decode {
                encoding: "ansi",
            },
            "PC-E264",
            "err.open.decode",
            0,
        ),
        (
            OpenError::SaveUnsupported("code page".into()),
            "PC-E265",
            "err.save.unsupported",
            0,
        ),
        (
            OpenError::BackupFailed(IoCause::other("denied")),
            "PC-E266",
            "err.save.backup",
            1,
        ),
        (
            OpenError::WriteFailed(IoCause::other("full")),
            "PC-E267",
            "err.save.write",
            1,
        ),
        (OpenError::Internal("bad".into()), "PC-E268", "err.internal", 1),
    ];
    for (e, code, key, nargs) in cases {
        assert_eq!(e.code(), code, "code of {e:?}");
        assert_eq!(e.message_key(), key, "key of {e:?}");
        assert_eq!(e.msg().args.len(), nargs, "args of {e:?}");
    }
    assert!(std::error::Error::source(&OpenError::WriteFailed(IoCause::other("x"))).is_some());
    assert!(std::error::Error::source(&OpenError::NotThisFormat).is_none());
}

/// 保存一侧后重建新对齐表：另一侧未保存编辑与脏标记必须保留（V2 修法移植：
/// `Aligner::{export_side_edits, adopt_side_edits}`），随后保存另一侧内容正确。
#[test]
fn save_one_side_keeps_other_side_edits_and_dirty() {
    let dir = tmp_dir("one_side_keeps");
    let a = write_file(&dir, "a.txt", "k0\nk1\nk2\nk3\n");
    let b = write_file(&dir, "b.txt", "k0\nk1\nk2\nk3\n");
    let mut s = PageSession::new();
    s.open(0, &a).unwrap();
    s.open(1, &b).unwrap();
    {
        let al = s.aligner_mut().unwrap();
        al.set_row(1, 0, "A1-edited").unwrap();
        al.set_row(2, 1, "B2-edited").unwrap();
        al.null_row(3, 1).unwrap();
        al.mark_version();
    }
    assert!(!s.aligner().unwrap().get_edited_doc(0).is_empty() && !s.aligner().unwrap().get_edited_doc(1).is_empty());
    let w = s.save(0).unwrap().expect("侧 0 有编辑要写");
    assert!(w.bytes > 0);
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "k0\nA1-edited\nk2\nk3\n");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "k0\nk1\nk2\nk3\n", "侧1未保存不动盘");
    assert!(s.aligner().unwrap().get_edited_doc(0).is_empty(), "保存侧报净");
    assert!(!s.aligner().unwrap().get_edited_doc(1).is_empty(), "另一侧未保存仍脏");
    let v = s.aligner().unwrap().get_view(0, 10);
    let bt: Vec<String> = v.rows.iter().filter_map(|r| r.b.as_ref().map(|c| c.text.clone())).collect();
    assert!(bt.contains(&"B2-edited".to_string()), "另一侧编辑保留：{bt:?}");
    assert!(!bt.contains(&"k3".to_string()), "另一侧置缺保留：{bt:?}");

    let w2 = s.save(1).unwrap().expect("侧 1 仍有编辑要写");
    assert!(w2.bytes > 0);
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "k0\nk1\nB2-edited\n");
    assert!(s.aligner().unwrap().get_edited_doc(1).is_empty(), "侧 1 保存后报净");
    let _ = std::fs::remove_dir_all(&dir);
}
/// **PlainCompare 文本比较页上限（128 MB）**：单侧文件超过会话载入上限直接 `TooLarge`，
/// 不装文件、不建对齐；`with_settings` 按 `text.chunk_mb` 换算（这里调到 1 MB，免造 128 MB 夹具）。
#[test]
fn open_over_load_cap_is_too_large() {
    use pc_core::AppError;
    let dir = tmp_dir("over_cap");
    let small = write_file(&dir, "small.txt", "a\nb\n");
    let big = dir.join("big.txt");
    std::fs::write(&big, "x".repeat(1024 * 1024 + 1)).unwrap();
    let big = big.to_str().unwrap().to_string();
    let edge = dir.join("edge.txt");
    std::fs::write(&edge, "x".repeat(1024 * 1024)).unwrap();
    let edge = edge.to_str().unwrap().to_string();

    let mut settings = pc_core::config::Settings::default();
    settings.text.chunk_mb = 1; // 载入上限 = 1 MB（正常本版固定 128 MB）
    let mut s = PageSession::with_settings(&settings);
    let e = s.open(0, &big).unwrap_err();
    assert_eq!(e.code(), "PC-E263");
    assert_eq!(e.msg().key, "err.load.too_big");
    assert_eq!(
        e.msg().args,
        vec![(1024 * 1024 + 1).to_string(), (1024 * 1024).to_string()]
    );
    assert!(s.file(0).is_err(), "超限不装文件");
    s.open(1, &small).unwrap();
    assert!(s.aligner().is_err(), "只有一侧就绪不建对齐表");

    // 正好等于上限：放行（边界只拒严格大于）。
    let mut s2 = PageSession::with_settings(&settings);
    s2.open(0, &edge).unwrap();
    assert!(s2.file(0).is_ok());

    let _ = std::fs::remove_dir_all(&dir);
}
