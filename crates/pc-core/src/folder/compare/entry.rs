//! 条目的身份：名字怎么比、哪些名字根本不该进比较。
//!
//! 名字比较是整条链的地基——**排序与配对共用同一把尺子**（03-§1.3 / §1.4）。
//! 两处各写一份，就会出现"界面上看着对齐、点开才发现配错了"。

use std::cmp::Ordering;

/// 自然序比较（`file2` < `file10`）。
///
/// 规则照 03-§1.2：逐字符走，碰到两侧都是数字就把整段数字取出来按**数值**比
/// （去前导零，先比位数再逐位比）；否则按字符比，默认不区分大小写。
///
/// ⚠ 这个函数**只比名字**。别把"是不是目录"塞进来——那是"文件夹在前"的显示分组，
/// 必须在配对之后做（见本模块文档第 1 条铁律）。
pub fn natural_cmp(a: &str, b: &str, case_sensitive: bool) -> Ordering {
    let mut ac = a.chars().peekable();
    let mut bc = b.chars().peekable();

    loop {
        let (ca, cb) = match (ac.peek().copied(), bc.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => (x, y),
        };

        if ca.is_ascii_digit() && cb.is_ascii_digit() {
            let da = take_digits(&mut ac);
            let db = take_digits(&mut bc);
            // 去前导零后比数值：位数多的更大，位数相同逐位比（都是 ASCII，字节序即数值序）。
            let ta = da.trim_start_matches('0');
            let tb = db.trim_start_matches('0');
            let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
            if ord != Ordering::Equal {
                return ord;
            }
            // 数值相同（`01` 与 `1`）：继续比后面的字符，谁先走完谁小。
        } else {
            let fa = fold(ca, case_sensitive);
            let fb = fold(cb, case_sensitive);
            if fa != fb {
                return fa.cmp(&fb);
            }
            ac.next();
            bc.next();
        }
    }
}

/// 排序键 / 配对键。**全序**——不同名字一定分得出大小。
///
/// 为什么要在自然序之后再加一级原始字节比较：`Alpha` 与 `alpha` 在不区分大小写时
/// 自然序判平。判平的两个名字在两侧的先后就可能不一样（取决于输入顺序），
/// 双指针一错位就把同名项判成独有。加一级 tie-break 让顺序**只由名字决定**。
pub fn name_key_cmp(a: &str, b: &str, case_sensitive: bool) -> Ordering {
    natural_cmp(a, b, case_sensitive).then_with(|| a.as_bytes().cmp(b.as_bytes()))
}

fn take_digits(it: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut out = String::new();
    while let Some(c) = it.peek().copied() {
        if c.is_ascii_digit() {
            out.push(c);
            it.next();
        } else {
            break;
        }
    }
    out
}

fn fold(c: char, case_sensitive: bool) -> char {
    if case_sensitive {
        c
    } else {
        // 只折 ASCII：中文没有大小写，`to_ascii_lowercase` 对非 ASCII 原样返回，
        // 正好是我们要的（不用 `to_lowercase`，那会把某些字符展开成多个）。
        c.to_ascii_lowercase()
    }
}

/// 内置的系统文件表（03-§6.1）。**小写**，比较时把名字折成小写再查。
pub const SYSTEM_FILES: &[&str] = &["desktop.ini", "thumbs.db", ".ds_store"];

/// 内置的系统文件夹表。`.git` 在列——它下面动辄几万个小文件，
/// 不排除的话一次比较就卡在它身上，而用户根本不关心版本库内部。
pub const SYSTEM_DIRS: &[&str] = &[
    "$recycle.bin",
    "system volume information",
    ".git",
];

/// 这个名字是不是内置系统项。
///
/// 只看名字、不看路径：系统项的标志就是名字本身（`desktop.ini` 在哪一层都算）。
/// 匹配是**大小写不敏感**——Windows 上 `THUMBS.DB` 和 `Thumbs.db` 是同一个文件。
pub fn is_system_name(name: &str, is_dir: bool) -> bool {
    let lower = name.to_ascii_lowercase();
    let table = if is_dir { SYSTEM_DIRS } else { SYSTEM_FILES };
    table.iter().any(|p| *p == lower)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    fn natural(a: &str, b: &str) -> Ordering {
        natural_cmp(a, b, false)
    }

    #[test]
    fn digits_compare_by_value_not_by_text() {
        // 这条是整个自然序存在的理由：按文本比，"file10" 会排在 "file2" 前面。
        assert_eq!(natural("file2.txt", "file10.txt"), Ordering::Less);
        assert_eq!(natural("file10.txt", "file2.txt"), Ordering::Greater);
        assert_eq!(natural("a2b10", "a2b9"), Ordering::Greater);
    }

    #[test]
    fn leading_zeros_do_not_change_the_value() {
        // "01" 与 "1" 数值相同 → 自然序判平，由 tie-break 决定先后（见下一条）。
        assert_eq!(natural("file01", "file1"), Ordering::Equal);
        assert_eq!(natural("file001", "file1"), Ordering::Equal);
    }

    #[test]
    fn equal_names_get_a_stable_tie_break() {
        // 判平必须再分出大小，否则两侧顺序可能不一致 → 配对错位。
        assert_eq!(name_key_cmp("file01", "file1", false), Ordering::Less);
        assert_eq!(name_key_cmp("file1", "file01", false), Ordering::Greater);
        // 大小写：不区分时判平，tie-break 让大写在前（'A' < 'a'）。
        assert_eq!(name_key_cmp("Alpha", "alpha", false), Ordering::Less);
        // 区分大小写时直接按字符比，结果一致但不是"因为 tie-break"。
        assert_eq!(name_key_cmp("Alpha", "alpha", true), Ordering::Less);
    }

    #[test]
    fn name_key_is_a_total_order() {
        // 任意两个不同的名字都要分出大小——这是双指针配对的前提。
        let names = ["a", "A", "a1", "a01", "a2", "a10", "b", "文件", "文件2"];
        for x in names {
            for y in names {
                let o = name_key_cmp(x, y, false);
                let r = name_key_cmp(y, x, false);
                assert_eq!(o, r.reverse(), "{x} 与 {y} 的比较不反对称");
                if x != y {
                    assert_ne!(o, Ordering::Equal, "{x} 与 {y} 判平了，顺序会不稳");
                }
            }
        }
    }

    #[test]
    fn case_sensitive_changes_the_letter_order_only() {
        // 区分大小写时 "Z" < "a"（'Z'=90 < 'a'=97）；不区分时 "z" > "a"。
        assert_eq!(natural_cmp("Z", "a", true), Ordering::Less);
        assert_eq!(natural_cmp("Z", "a", false), Ordering::Greater);
    }

    #[test]
    fn system_items_are_matched_case_insensitively() {
        assert!(is_system_name("Thumbs.db", false));
        assert!(is_system_name("THUMBS.DB", false));
        assert!(is_system_name(".DS_Store", false));
        assert!(is_system_name("desktop.ini", false));
        assert!(is_system_name("$RECYCLE.BIN", true));
        assert!(is_system_name(".git", true));
        // 同名但类型不同不算：`Thumbs.db` 是文件名，不是目录名。
        assert!(!is_system_name("Thumbs.db", true));
        assert!(!is_system_name("my.git", true));
        assert!(!is_system_name("notes.txt", false));
    }
}
