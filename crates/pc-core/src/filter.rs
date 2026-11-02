//! 比较过滤规则：把"哪些条目参与配对"这条判定收在一处。
//!
//! 照旧栈 `core/FilterRules.pas` 摘，三条口径原样保留：
//!
//! 1. **过滤发生在枚举之后、配对之前**。被排除的条目根本不进配对，
//!    所以不会造出伪「独有项」——这条位置比规则本身还重要。
//! 2. **判定顺序：系统名 → 包含 → 排除**。包含串非空且不命中即排除；
//!    包含串为空 = 不启用这一层（不是"全排除"）。
//! 3. **匹配一律不区分大小写**（与 Windows 文件系统语义一致）。
//!
//! 新栈比旧栈多一条（旧栈只有名字匹配，四行输入框里填路径等于白填）：
//! **带路径分隔符的条目按路径匹配**，不带分隔符的仍按名字匹配。
//! 边界这样划：
//!
//! - `*.txt`、`readme.md` → 比名字（任意层级都算命中，和旧栈一致）
//! - `sub\*.log` → 比**相对路径**（相对本次比较那一侧的根）
//! - `D:\Tools\a.txt` → 比**绝对路径**（浏览… 选来的就是这种）
//!
//! 两种路径都归一化成正斜杠、忽略大小写后比较；`*` 可以跨分隔符
//! （`D:\Tools\*` 连子目录一起命中），这是用户对通配符的直觉。

use crate::session_rules::SessionRules;

/// 「排除系统文件」默认集合（旧栈 `cSystemFiles`）。
pub const SYSTEM_FILES: &[&str] = &["desktop.ini", "thumbs.db", "ehthumbs.db", ".ds_store"];

/// 「排除系统文件夹」默认集合（旧栈 `cSystemFolders`）。
pub const SYSTEM_FOLDERS: &[&str] = &[
    "$recycle.bin",
    "system volume information",
    ".git",
    ".svn",
    ".hg",
];

/// 通配符匹配：`*` 任意长度、`?` 单字符，**不区分大小写**。空模式恒为 false。
///
/// 迭代 + 回溯实现（不用递归）：模式里连写几个 `*` 时递归会指数回溯，
/// 而这里的输入来自用户输入框，不能假设它短。
pub fn matches_pattern(name: &str, pattern: &str) -> bool {
    if pattern.is_empty() {
        return false;
    }
    let n: Vec<char> = name.chars().map(lower).collect();
    let p: Vec<char> = pattern.chars().map(lower).collect();

    let (mut ni, mut pi) = (0usize, 0usize);
    // 最近一个 `*` 的位置，以及它当时对上的名字位置（回溯点）。
    let (mut star_p, mut star_n) = (usize::MAX, 0usize);

    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            ni += 1;
            pi += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = pi;
            star_n = ni;
            pi += 1;
        } else if star_p != usize::MAX {
            // 让上一个 `*` 多吞一个字符，从那里重来。
            pi = star_p + 1;
            star_n += 1;
            ni = star_n;
        } else {
            return false;
        }
    }
    // 名字走完了，模式剩下的必须全是 `*`。
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// 分号分隔的多模式：任一命中即 true。空串 = 未设置 = false。
pub fn matches_any(name: &str, patterns: &str) -> bool {
    patterns
        .split(';')
        .map(str::trim)
        .filter(|one| !one.is_empty())
        .any(|one| matches_pattern(name, one))
}

pub fn is_system_file_name(name: &str) -> bool {
    SYSTEM_FILES
        .iter()
        .any(|sys| name.eq_ignore_ascii_case(sys))
}

pub fn is_system_folder_name(name: &str) -> bool {
    SYSTEM_FOLDERS
        .iter()
        .any(|sys| name.eq_ignore_ascii_case(sys))
}

/// 一条待判定的条目。三个字段都是**引用**：枚举几万个条目时不该为每条都拷字符串。
#[derive(Debug, Clone, Copy)]
pub struct EntryFacts<'a> {
    pub is_dir: bool,
    /// 条目自己的名字（含扩展名），不含任何路径。
    pub name: &'a str,
    /// 相对本次比较**那一侧根**的路径，例如 `sub\a.txt`。
    pub rel_path: &'a str,
    /// 绝对路径，例如 `D:\Tools\sub\a.txt`。
    pub abs_path: &'a str,
}

/// 一条判定：true = 保留。
pub fn should_include(entry: &EntryFacts, rules: &SessionRules) -> bool {
    if entry.is_dir {
        if rules.exclude_system_folders && is_system_folder_name(entry.name) {
            return false;
        }
        let inc = rules.include_folders.trim();
        if !inc.is_empty() && !matches_entry(entry, inc) {
            return false;
        }
        !matches_entry(entry, &rules.exclude_folders)
    } else {
        if rules.exclude_system_files && is_system_file_name(entry.name) {
            return false;
        }
        let inc = rules.include_files.trim();
        if !inc.is_empty() && !matches_entry(entry, inc) {
            return false;
        }
        !matches_entry(entry, &rules.exclude_files)
    }
}

/// 一串模式对一条条目的判定：带分隔符的比路径，不带的比名字。
fn matches_entry(entry: &EntryFacts, patterns: &str) -> bool {
    for one in patterns.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        if one.contains(['/', '\\']) {
            let pat = normalize_seps(one);
            let mut rel = entry.rel_path;
            let mut abs = entry.abs_path;
            // 归一化只在**真的带分隔符**时才需要，省掉绝大多数条目的分配。
            let (rel_n, abs_n);
            if pat.contains('/') {
                rel_n = normalize_seps(rel);
                abs_n = normalize_seps(abs);
                rel = &rel_n;
                abs = &abs_n;
            }
            if matches_pattern(rel, &pat) || matches_pattern(abs, &pat) {
                return true;
            }
        } else if matches_pattern(entry.name, one) {
            return true;
        }
    }
    false
}

/// 反斜杠一律换成正斜杠：路径模式与路径两边都换，比较才有意义。
fn normalize_seps(s: &str) -> String {
    s.replace('\\', "/")
}

/// 单个字符的小写化。取映射的第一个字符，**长度不变**——
/// 逐字符下标比较（`*` 回溯）依赖这一点，`to_lowercase()` 整体转换会改长度。
fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file<'a>(name: &'a str, rel: &'a str, abs: &'a str) -> EntryFacts<'a> {
        EntryFacts {
            is_dir: false,
            name,
            rel_path: rel,
            abs_path: abs,
        }
    }

    fn dir<'a>(name: &'a str, rel: &'a str, abs: &'a str) -> EntryFacts<'a> {
        EntryFacts {
            is_dir: true,
            name,
            rel_path: rel,
            abs_path: abs,
        }
    }

    #[test]
    fn star_and_question_mark() {
        assert!(matches_pattern("a.txt", "*.txt"));
        assert!(matches_pattern("a.txt", "a.*"));
        assert!(matches_pattern("a.txt", "a?txt"));
        assert!(matches_pattern("a.txt", "*"));
        assert!(matches_pattern("readme", "read*"));
        // 空模式不是"全命中"：旧栈这里返回 False，照抄（不然空项会静默吃掉一切）。
        assert!(!matches_pattern("a.txt", ""));
        assert!(!matches_pattern("a.txt", "*.md"));
        assert!(!matches_pattern("a.txt", "a?md"));
    }

    #[test]
    fn star_backtracking_does_not_lose_matches() {
        // 连写 `*` 与"先贪婪后回退"是这类算法的经典死角。
        assert!(matches_pattern("abcabcabd", "*abc*abd"));
        assert!(matches_pattern("aaaaaaaaab", "*a*b"));
        assert!(matches_pattern("aaa", "**a**"));
        assert!(!matches_pattern("aaa", "*b"));
    }

    #[test]
    fn matching_ignores_case() {
        assert!(matches_pattern("README.MD", "*.md"));
        assert!(matches_pattern("desktop.ini", "DESKTOP.INI"));
    }

    #[test]
    fn name_patterns_match_any_depth_but_path_patterns_do_not() {
        let e = file("a.txt", "sub/deep/a.txt", "D:/Tools/sub/deep/a.txt");
        let mut r = SessionRules::default();
        // 名字模式：任意层级都算命中（旧栈行为）。
        r.include_files = "*.txt".into();
        assert!(should_include(&e, &r));
        // 相对路径模式：只对得上这条路径。
        r.include_files = "sub/deep/a.txt".into();
        assert!(should_include(&e, &r));
        r.include_files = "other/a.txt".into();
        assert!(!should_include(&e, &r));
        // 绝对路径模式：`浏览…` 选出来的就是这种。
        r.include_files = "D:\\Tools\\sub\\deep\\a.txt".into();
        assert!(should_include(&e, &r));
        // 分隔符与大小写都归一化。
        r.include_files = "d:/tools/SUB/deep/a.txt".into();
        assert!(should_include(&e, &r));
    }

    #[test]
    fn include_is_inclusive_whitelist_and_empty_means_no_filter() {
        let e = file("a.txt", "a.txt", "D:/Tools/a.txt");
        let mut r = SessionRules::default();
        // 空 = 不过滤（不是"全排除"）。
        r.include_files = String::new();
        assert!(should_include(&e, &r));
        r.include_files = "*.md;*.rst".into();
        assert!(!should_include(&e, &r));
        r.include_files = "*.md; *.txt".into();
        assert!(should_include(&e, &r), "分号分隔，两端空白要吃掉");
    }

    #[test]
    fn exclude_wins_over_include() {
        let e = file("debug.log", "debug.log", "D:/Tools/debug.log");
        let mut r = SessionRules::default();
        r.include_files = "*.log".into();
        r.exclude_files = "debug.*".into();
        assert!(!should_include(&e, &r));
    }

    #[test]
    fn system_names_respect_their_switches() {
        let ini = file("desktop.ini", "desktop.ini", "D:/Tools/desktop.ini");
        let git = dir(".git", ".git", "D:/Tools/.git");
        let mut r = SessionRules::default();
        assert!(!should_include(&ini, &r));
        assert!(!should_include(&git, &r));
        r.exclude_system_files = false;
        r.exclude_system_folders = false;
        assert!(should_include(&ini, &r));
        assert!(should_include(&git, &r));
    }

    #[test]
    fn folder_rules_are_separate_from_file_rules() {
        let d = dir("node_modules", "node_modules", "D:/Tools/node_modules");
        let mut r = SessionRules::default();
        // 只设文件规则，不该影响文件夹。
        r.exclude_files = "node_modules".into();
        assert!(should_include(&d, &r));
        r.exclude_folders = "node_*".into();
        assert!(!should_include(&d, &r));
    }

    #[test]
    fn matches_any_skips_empty_segments() {
        assert!(!matches_any("a.txt", ""));
        assert!(!matches_any("a.txt", " ; ; "));
        assert!(matches_any("a.txt", " ;*.txt; "));
    }
}
