//! F2-11 字节级黄金夹具：混排 EOL / BOM / GBK / UTF-16 / 无尾换行。
//!
//! 两条判据：
//! 1. **未编辑保存**：`write_blocks(&[])` / `PageSession::save` 不写盘，磁盘逐字节不变（cmp）。
//! 2. **改一行再保存**：没改的行、行尾、BOM、无尾换行、GBK 代码页全部逐字节保留；
//!    只有被改的那一行按原编码与原行尾重写，且 BOM 只出现一次。
//!
//! 这是保存链路的"没重编码/没改行尾"最小证据：整篇 `encode` 看似等价，
//! 但混排 EOL、BOM、无尾换行、代码页任何一处被统一都会在这里红。

use pc_platform::file_manager::FileManager;
use pc_platform::page_session::PageSession;

fn hex(s: &str) -> Vec<u8> {
    s.split_whitespace()
        .map(|x| u8::from_str_radix(x, 16).expect("十六进制字节"))
        .collect()
}

fn tmp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("pcl_golden_{}_{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Fixture {
    name: &'static str,
    /// 原始字节（十六进制）。
    orig: &'static str,
    /// 第 1 行（下标 1）改成 `new_line` 后，整份文件的期望字节。
    edited: &'static str,
    new_line: &'static str,
}

const FIXTURES: &[Fixture] = &[
    Fixture {
        name: "mixed_eol_trailing_ws_no_tail",
        // alpha␠␠CRLF · beta␉LF · ␠␠gamma CR · ␠␠delta 无尾换行
        orig: "61 6c 70 68 61 20 20 0d 0a 62 65 74 61 09 0a 20 20 67 61 6d 6d 61 0d 20 20 64 65 6c 74 61",
        edited: "61 6c 70 68 61 20 20 0d 0a 42 45 54 41 0a 20 20 67 61 6d 6d 61 0d 20 20 64 65 6c 74 61",
        new_line: "BETA",
    },
    Fixture {
        name: "utf8_bom_crlf_no_tail",
        // UTF-8 BOM + one CRLF two CRLF three（末行无换行）
        orig: "ef bb bf 6f 6e 65 0d 0a 74 77 6f 0d 0a 74 68 72 65 65",
        edited: "ef bb bf 6f 6e 65 0d 0a 54 57 4f 0d 0a 74 68 72 65 65",
        new_line: "TWO",
    },
    Fixture {
        name: "gbk_mixed_eol_no_tail",
        // GBK: 中文 abc CRLF · 第二行␠␠ LF · 第三行 无尾换行
        orig: "d6 d0 ce c4 20 61 62 63 0d 0a b5 da b6 fe d0 d0 20 20 0a b5 da c8 fd d0 d0",
        // 改第 1 行为「改过的一行」（GBK b8 c4 b9 fd b5 c4 d2 bb d0 d0），行尾沿用 LF
        edited: "d6 d0 ce c4 20 61 62 63 0d 0a b8 c4 b9 fd b5 c4 d2 bb d0 d0 0a b5 da c8 fd d0 d0",
        new_line: "改过的一行",
    },
    Fixture {
        name: "utf8_bom_mixed_eol_no_tail",
        // UTF-8 BOM + one␠␠CRLF · two␉LF · three CR · ␠four 无尾换行
        orig: "ef bb bf 6f 6e 65 20 20 0d 0a 74 77 6f 09 0a 74 68 72 65 65 0d 20 66 6f 75 72",
        edited: "ef bb bf 6f 6e 65 20 20 0d 0a 54 57 4f 0a 74 68 72 65 65 0d 20 66 6f 75 72",
        new_line: "TWO",
    },
    Fixture {
        name: "utf16le_bom_mixed_crlf_no_tail",
        // UTF-16LE BOM: one CRLF two CRLF three（末行无换行）
        orig: "ff fe 6f 00 6e 00 65 00 0d 00 0a 00 74 00 77 00 6f 00 0d 00 0a 00 74 00 68 00 72 00 65 00 65 00",
        // 改第 1 行为「改过」（U+6539 U+8FC7）
        edited: "ff fe 6f 00 6e 00 65 00 0d 00 0a 00 39 65 c7 8f 0d 00 0a 00 74 00 68 00 72 00 65 00 65 00",
        new_line: "改过",
    },
];

#[test]
fn unedited_save_is_byte_identical() {
    for f in FIXTURES {
        let orig = hex(f.orig);
        let d = tmp_dir(&format!("unedited_{}", f.name));
        let lp = d.join("a.txt");
        let rp = d.join("b.txt");
        std::fs::write(&lp, &orig).unwrap();
        std::fs::write(&rp, &orig).unwrap();

        // FileManager 直口：空块表 = 不写盘。
        let mut m = FileManager::open(lp.to_str().unwrap()).unwrap();
        assert!(m.write_blocks(&[]).unwrap().is_none(), "{}: 空块表不写盘", f.name);
        assert_eq!(std::fs::read(&lp).unwrap(), orig, "{}: 未编辑保存前后逐字节相同", f.name);

        // 页级口：两侧打开、没有编辑 → save(0) 不写盘，cmp 相同。
        let mut s = PageSession::new();
        s.open(0, lp.to_str().unwrap()).unwrap();
        s.open(1, rp.to_str().unwrap()).unwrap();
        assert!(s.save(0).unwrap().is_none(), "{}: 没编辑不写盘", f.name);
        assert_eq!(std::fs::read(&lp).unwrap(), orig, "{}: 未编辑 cmp 相同", f.name);
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[test]
fn edit_one_line_preserves_all_other_bytes() {
    for f in FIXTURES {
        let orig = hex(f.orig);
        let edited = hex(f.edited);
        let d = tmp_dir(&format!("edited_{}", f.name));
        let lp = d.join("a.txt");
        let rp = d.join("b.txt");
        std::fs::write(&lp, &orig).unwrap();
        std::fs::write(&rp, &orig).unwrap();

        let mut s = PageSession::new();
        s.open(0, lp.to_str().unwrap()).unwrap();
        s.open(1, rp.to_str().unwrap()).unwrap();
        {
            let a = s.aligner_mut().unwrap();
            a.set_row(1, 0, f.new_line).unwrap();
            a.mark_version();
        }
        let written = s
            .save(0)
            .unwrap()
            .unwrap_or_else(|| panic!("{}: 有编辑就该写盘", f.name));
        let got = std::fs::read(&lp).unwrap();
        assert_eq!(
            got,
            edited,
            "{}: 改一行后只有该行内容按原编码/原行尾重写，其余字节/行尾/BOM/无尾换行逐字节不变（len {} vs {}）",
            f.name,
            got.len(),
            edited.len()
        );
        assert_eq!(written.bytes as usize, edited.len(), "{}: 写回字节数实报", f.name);
        // 右侧没动：cmp 相同。
        assert_eq!(std::fs::read(&rp).unwrap(), orig, "{}: 未保存的一侧一个字节不动", f.name);
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// J-14 文件夹复制保真夹具：混排 EOL / BOM / GBK / UTF-16 / 无尾换行 / 纯二进制
/// 整份复制后逐字节一致（不重编码、不改行尾、不丢 BOM、不截 NUL）。
///
/// 「仅被改的那一行按原编码与原行尾重写」由本文件上面的 `edited_save` 系列锁定
/// （保存链路逐字节对照），这里锁的是文件夹复制链路：**一个字节都不动**。
#[test]
fn folder_copy_preserves_bytes_exactly() {
    use pc_core::{execute_copy_items, CancelToken, ConflictMode, RowRef};

    let root = tmp_dir("folder_copy_fidelity");
    let src = root.join("src");
    let dst = root.join("dst");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir_all(&dst).unwrap();

    let mut names = Vec::new();
    for f in FIXTURES {
        let name = format!("{}.bin", f.name);
        std::fs::write(src.join(&name), hex(f.orig)).unwrap();
        names.push(name);
    }
    // 纯二进制：0x00..=0xFF 全字节，任何编码假设都会在这里现形。
    let raw: Vec<u8> = (0u8..=255).collect();
    std::fs::write(src.join("raw_all_bytes.bin"), &raw).unwrap();
    names.push("raw_all_bytes.bin".into());

    let items: Vec<RowRef> = names.iter().map(|n| RowRef::file(n.clone())).collect();
    let fs = pc_platform::StandardOpFs::new();
    let cancel = CancelToken::new();
    let exec = execute_copy_items(
        &fs,
        src.to_str().unwrap(),
        dst.to_str().unwrap(),
        &items,
        ConflictMode::FillMissing,
        "FIDELITY",
        &cancel,
        &mut |_| {},
        false,
    );
    assert!(exec.ok, "复制应成功：{:?}", exec.last_error);
    for n in &names {
        let a = std::fs::read(src.join(n)).unwrap();
        let b = std::fs::read(dst.join(n)).unwrap();
        assert_eq!(a, b, "复制后逐字节一致: {n}");
    }
    let _ = std::fs::remove_dir_all(&root);
}
