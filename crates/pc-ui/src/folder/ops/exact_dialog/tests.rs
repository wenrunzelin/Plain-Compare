//! 精确比较窗单测（自 `exact_dialog.rs` 外移，E7）：摘要折行、路径折行、判定逻辑。

// 文件头有 `use gpui::*`：glob 会把 gpui 的同名 `#[test]` 带进来（递归展开）。
use super::{
    compute_verdict, file_name, planned_value_lines, same_bytes, wrap_hex, wrap_path, HEX_WRAP,
};
use pc_core::CancelToken;
use pc_core::exact::ExactMethod;

#[test]
fn long_hex_is_wrapped_not_cut() {
    let sha = "b".repeat(64);
    let lines = wrap_hex(&sha);
    assert_eq!(lines.len(), 2, "64 位要折成两行");
    assert_eq!(lines[0].len(), HEX_WRAP);
    // 折行不能丢字符：拼回去必须与原文一模一样（"看不到后半截"等于没给）。
    assert_eq!(lines.concat(), sha);
}

#[test]
fn short_hex_stays_on_one_line() {
    assert_eq!(wrap_hex("352441C2"), vec!["352441C2".to_string()]);
    assert!(wrap_hex("").is_empty() || wrap_hex("") == vec![String::new()]);
}

// ---- 算完一个文件就先报一个（搭档 2026-11-09：大文件上表格一片空白） ----

#[test]
fn left_digest_is_reported_before_the_right_file_is_read() {
    // 右文件**故意不存在**：如果实现是"两个都算完才一次性交给界面"，
    // 左边那份就永远报不出来——而左侧几 GB 的摘要正是用户最想先看到的那个。
    let dir = std::env::temp_dir().join(format!("pc-exact-partial-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let left = dir.join("left.bin");
    std::fs::write(&left, b"hello world").unwrap();
    let right = dir.join("definitely-missing.bin");

    let cancel = CancelToken::new();
    let mut seen: Vec<(usize, String)> = Vec::new();
    let v = compute_verdict(
        ExactMethod::Crc32,
        &left.to_string_lossy(),
        &right.to_string_lossy(),
        &cancel,
        &mut |_, _, _| {},
        &mut |which, hex| seen.push((which, hex.to_string())),
    );

    assert_eq!(seen.len(), 1, "左摘要必须**先**报出来：{seen:?}");
    assert_eq!(seen[0].0, 0, "报的是左侧（下标 0）");
    assert_eq!(seen[0].1.len(), 8, "CRC32 八位十六进制");
    assert!(v.err.is_some(), "右文件读不了，整行要如实报错");
    assert!(!v.computed, "没算完就不许说\"算完了\"");

    let _ = std::fs::remove_dir_all(&dir);
}

// ---- 勾选时预留的行数：算错一个，勾上那一刻窗口就差一行（按钮被挤出去） ----

#[test]
fn reserved_lines_match_the_finished_digest_length() {
    // 各档摘要的字符数是固定的：CRC32 8 位、MD5 32 位、SHA-256 64 位。
    // 折行宽度见 `HEX_WRAP`——64 位正好折两行，另两个一行放得下。
    assert_eq!(planned_value_lines(ExactMethod::Crc32), 1, "CRC32 八位一行");
    assert_eq!(planned_value_lines(ExactMethod::Md5), 1, "MD5 三十二位一行");
    assert_eq!(planned_value_lines(ExactMethod::Sha256), 2, "SHA-256 六十四位两行");
    // 二进制那一行值是 `8000 / 9875`，永远一行。
    assert_eq!(planned_value_lines(ExactMethod::Binary), 1);
}

// ---- 二进制那一行显示的「相同字节数/总字节数」 ----

#[test]
fn same_prefix_is_the_offset_of_the_first_difference() {
    // 9875 字节、第 8000 个字节开始不同（0 基偏移 8000）→ 前 8000 个相同。
    let d = pc_core::exact::BinaryDiff {
        same: false,
        size_a: 9875,
        size_b: 9875,
        first_offset: 8000,
        diff_bytes: 1875,
        has_a: true,
        has_b: true,
        byte_a: b'a',
        byte_b: b'b',
    };
    assert_eq!(same_bytes(&d, 9875), 8000);
}

#[test]
fn identical_files_report_the_whole_size_as_same() {
    let d = pc_core::exact::BinaryDiff {
        same: true,
        size_a: 9875,
        size_b: 9875,
        first_offset: -1,
        diff_bytes: 0,
        ..Default::default()
    };
    assert_eq!(same_bytes(&d, 9875), 9875, "完全相同 = 全部字节都相同");
}

#[test]
fn differing_at_the_very_first_byte_is_zero() {
    // 一个字节都不相同 → 0（不能因为 `-1` 表示"没有首差"就报成别的数）。
    let d = pc_core::exact::BinaryDiff {
        same: false,
        size_a: 10,
        size_b: 10,
        first_offset: 0,
        diff_bytes: 10,
        ..Default::default()
    };
    assert_eq!(same_bytes(&d, 10), 0);
}

#[test]
fn shorter_side_never_reports_more_same_bytes_than_its_own_size() {
    // 一侧是另一侧的前缀：短的那边"相同字节数"等于它自己的长度，不能超过分母。
    let d = pc_core::exact::BinaryDiff {
        same: false,
        size_a: 3,
        size_b: 6,
        first_offset: 3,
        diff_bytes: 3,
        ..Default::default()
    };
    assert_eq!(same_bytes(&d, 3), 3);
    assert_eq!(same_bytes(&d, 6), 3);
}

// ---- 路径折行：完整显示，一个字符都不能丢 ----

const W: f32 = 220.0;
const SZ: f32 = 13.0;

#[test]
fn short_path_stays_on_one_line() {
    let p = r"D://a//b.txt";
    assert_eq!(wrap_path(p, W, SZ), vec![p.to_string()]);
}

#[test]
fn long_path_breaks_after_separators_and_keeps_every_char() {
    let p = r"D://Tools//1系统工具//6 输入法//WindInput-Setup-0.129.0.exe";
    let lines = wrap_path(p, W, SZ);
    assert!(lines.len() > 1, "这条路径在 220px 里一行放不下：{lines:?}");
    // 折行不能丢字符：拼回去必须与原文一模一样（"看不到后半截"等于没给）。
    assert_eq!(lines.concat(), p);
    // 每行都得在宽度内，否则还是会溢出格子。
    for l in &lines {
        let w: f32 = l
            .chars()
            .map(|c| if c.is_ascii() { SZ * 0.55 } else { SZ })
            .sum();
        assert!(w <= W + 0.5, "这一行超宽了：{l:?} = {w}");
    }
    // 断点落在分隔符后：除了最后一行，每行都该以分隔符收尾。
    for l in &lines[..lines.len() - 1] {
        assert!(
            l.ends_with('\\') || l.ends_with('/'),
            "断点没落在分隔符后：{l:?}"
        );
    }
}

#[test]
fn one_overlong_segment_is_hard_chopped() {
    // 文件名本身比格子还宽（没有分隔符可断）：只能硬切，但不能丢字符。
    let name = "a".repeat(200);
    let p = format!("D:////{name}");
    let lines = wrap_path(&p, W, SZ);
    assert!(lines.len() > 1);
    assert_eq!(lines.concat(), p);
}

#[test]
fn empty_path_yields_one_empty_line() {
    // 不返回空 vec：调用方按行建 div，空 vec 会让那一格彻底没高度。
    assert_eq!(wrap_path("", W, SZ), vec![String::new()]);
}

#[test]
fn progress_line_shows_only_the_file_name() {
    assert_eq!(file_name(r"D:\a\b\c.txt"), "c.txt");
    assert_eq!(file_name("/mnt/a/b.txt"), "b.txt");
    assert_eq!(file_name("bare.txt"), "bare.txt");
}
