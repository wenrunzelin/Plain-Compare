use std::path::PathBuf;
use std::sync::Arc;
use pc_core::text::contract::Encoding;
use pc_core::text::lines::Lines;
use pc_platform::file_manager::FileManager;


    

    fn temp_file(name: &str, text: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("pcl_fm_{}_{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("f.txt");
        std::fs::write(&p, text).unwrap();
        p
    }

    #[test]
    fn open_reads_lines_and_facts() {
        let p = temp_file("open", "a\nb\nc");
        let m = FileManager::open(p.to_str().unwrap()).unwrap();
        assert_eq!(m.line_count(), 3);
        assert_eq!(m.encoding(), Encoding::Utf8);
        assert_eq!(m.lines().lines.len(), 3);
        assert_eq!(m.bytes(), 5);
        assert_eq!(m.rev(), 1);
    }

    #[test]
    fn write_blocks_rewrites_whole_file_and_updates_facts() {
        let p = temp_file("write", "a\nb\nc");
        let mut m = FileManager::open(p.to_str().unwrap()).unwrap();
        assert!(m.write_blocks(&[]).unwrap().is_none(), "空表不写盘");
        let w = m.write_blocks(&[(1, "a\nB\nc".to_string())]).unwrap().unwrap();
        assert_eq!(w.bytes, 5);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "a\nB\nc");
        assert_eq!(m.line_count(), 3);
        assert_eq!(m.rev(), 2, "写后版本 +1");
        assert_eq!(m.lines().lines[1].text, "B");
    }

    #[test]
    fn write_blocks_rejects_unknown_block() {
        let mut m = FileManager::from_parts("x", "a\nb");
        assert!(m.write_blocks(&[(2, "x".to_string())]).is_err());
        assert!(m
            .write_blocks(&[(1, "a".to_string()), (2, "b".to_string())])
            .is_err());
    }

    #[test]
    fn reload_detects_external_change() {
        let p = temp_file("reload", "a\nb");
        let mut m = FileManager::open(p.to_str().unwrap()).unwrap();
        let r = m.reload().unwrap();
        assert!(!r.changed, "没变");
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&p, "a\nb\nc\nd").unwrap();
        let before = m.rev();
        let r2 = m.reload().unwrap();
        assert!(r2.changed, "外部改了");
        assert_eq!(m.line_count(), 4);
        assert_eq!(r2.note.rev_before, before);
        assert_eq!(r2.note.rev_after, before + 1);
        assert_eq!(r2.note.side, 0);
        assert_eq!(r2.note.reason, pc_core::text::contract::ReloadReason::UserReload);
        assert_eq!((r2.note.lines, r2.note.bytes), (4, 7));
        // 调用方可指定侧与原因（同样内容走 reload_as 透传）。
        let r3 = m.reload_as(1, pc_core::text::contract::ReloadReason::ExternalChange).unwrap();
        assert_eq!((r3.note.side, r3.note.reason), (1, pc_core::text::contract::ReloadReason::ExternalChange));
    }
    /// 超限的文件在门面上直接 TooLarge（不读盘）：`open_with_cap` 单调验字节数/上限；
    /// 重载也守同一条上限（外部把文件换大后同样拒读、旧快照还在）。
    #[test]
    fn open_and_reload_over_cap_are_too_large() {
        let p = temp_file("overcap", "a\nbcd");
        let path = p.to_str().unwrap();
        // 5 字节文件：上限 4 → TooLarge；上限 5（正好）→ 放行。
        match FileManager::open_with_cap(path, 4) {
            Err(pc_platform::format::OpenError::TooLarge { bytes, limit }) => {
                assert_eq!((bytes, limit), (5, 4));
            }
            other => panic!("expected TooLarge, got {:?}", other.err()),
        }
        assert!(FileManager::open_with_cap(path, 5).is_ok());

        // 重载守打开时的上限：5 字节放行打开，写成 6 字节后重载 → TooLarge，旧快照不动。
        let mut m = FileManager::open_with_cap(path, 5).unwrap();
        std::fs::write(&p, "abcdef").unwrap();
        let e = m.reload().unwrap_err();
        assert!(matches!(
            e,
            pc_platform::format::OpenError::TooLarge { bytes: 6, limit: 5 }
        ));
        assert_eq!(m.lines().lines[0].text, "a", "拒读后旧快照还在");
    }

    /// 默认入口的上限就是 128 MB（文本比较页口径），不是 u64::MAX。
    #[test]
    fn default_open_cap_is_128mb() {
        assert_eq!(pc_core::text_rules::TEXT_LOAD_MAX_BYTES, 128 * 1024 * 1024);
        // 小文件照常走默认入口（不被误伤）。
        let p = temp_file("defaultcap", "ok");
        assert!(FileManager::open(p.to_str().unwrap()).is_ok());
    }
