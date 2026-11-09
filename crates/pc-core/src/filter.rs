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

/// 引擎侧的过滤参数：**只有过滤这一层要用的六个字段**。
///
/// 为什么不直接把 `SessionRules` 交给扫描器：那会把文本编码、时间容差、自动刷新
/// 这些与"这一条目留不留"无关的东西也塞进枚举热路径的入参里，
/// 于是"引擎需要哪些规则"这件事再也说不清。翻译在
/// `CompareDoc::tree_options()` 一处做（会话规则 → 引擎选项的唯一翻译处）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilterRules {
    pub include_files: String,
    pub exclude_files: String,
    pub include_folders: String,
    pub exclude_folders: String,
    pub exclude_system_files: bool,
    pub exclude_system_dirs: bool,
}

impl FilterRules {
    /// 从会话规则摘出过滤这一层。
    ///
    /// 除了逐字段搬，只做**一件事**：把"光写扩展名"补成通配符（`.ttf` → `*.ttf`）。
    /// 这是唯一一处归一化，理由见 [`expand_bare_extensions`]。
    pub fn from_session(r: &SessionRules) -> Self {
        Self {
            include_files: expand_bare_extensions(&r.include_files),
            exclude_files: expand_bare_extensions(&r.exclude_files),
            include_folders: r.include_folders.clone(),
            exclude_folders: r.exclude_folders.clone(),
            exclude_system_files: r.exclude_system_files,
            exclude_system_dirs: r.exclude_system_folders,
        }
    }

    /// 规则里有没有**带分隔符**的模式（`sub\*.log`、`D:/x/*` 这种）。
    ///
    /// 只有这种模式才需要"相对路径 / 绝对路径"，其余只比名字（见 [`matches_entry`]）。
    /// 预扫用它决定**要不要为每个条目拼两条路径**——几十万项时那是几十万次分配，
    /// 而绝大多数会话的四个框都是空的（2026-11-07 实测：预扫占了首载的一半）。
    pub fn has_path_patterns(&self) -> bool {
        [&self.include_files, &self.exclude_files, &self.include_folders, &self.exclude_folders]
            .iter()
            .any(|s| s.contains(['/', '\\']))
    }

    /// 一条判定：true = 保留。判定顺序：系统名 → 包含 → 排除（照旧栈）。
    pub fn should_include(&self, entry: &EntryFacts) -> bool {
        if entry.is_dir {
            if self.exclude_system_dirs && is_system_folder_name(entry.name) {
                return false;
            }
            let inc = self.include_folders.trim();
            if !inc.is_empty() && !matches_entry(entry, inc) {
                return false;
            }
            !matches_entry(entry, &self.exclude_folders)
        } else {
            if self.exclude_system_files && is_system_file_name(entry.name) {
                return false;
            }
            let inc = self.include_files.trim();
            if !inc.is_empty() && !matches_entry(entry, inc) {
                return false;
            }
            !matches_entry(entry, &self.exclude_files)
        }
    }
}

/// 把"光写扩展名"的条目补成通配符：`.ttf` → `*.ttf`，`.tar.gz` → `*.tar.gz`。
///
/// **为什么要有这一步**：用户填过滤条件时，写 `.ttf` 是最自然的写法之一
/// （搭档 2026-11-04 就是这么填的），而按通配符语义它只能匹配"名字恰好是 .ttf 的文件"——
/// 于是一个 `.ttf` 都不排、看起来"过滤器没生效"。填法本身没错，错在我们只认一种写法。
///
/// 三条边界：
/// - **只作用于文件那两个框**。文件夹框里 `.git` 的意思是"就叫 .git 的目录"，
///   补成 `*.git` 会连 `my.git` 一起排掉——那是另一种语义，不能替用户决定。
/// - 只在"整段就是一个扩展名"时补：带 `*` / `?` / 路径分隔符的一律原样。
/// - 段内的空白原样保留（`"*.md; .ttf"` 里第二段照旧能被 `matches_entry` 吃掉空白）。
fn expand_bare_extensions(raw: &str) -> String {
    if raw.trim().is_empty() {
        return raw.to_string();
    }
    raw.split(';')
        .map(|seg| {
            let t = seg.trim();
            let is_bare_ext = t.len() >= 2
                && t.starts_with('.')
                && !t.contains(['*', '?', '/', '\\'])
                && t[1..].chars().all(|c| c.is_alphanumeric() || c == '.');
            if is_bare_ext {
                format!("*{t}")
            } else {
                seg.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// 一条判定（会话层入口）：真 = 保留。
///
/// 只是把 `SessionRules` 转成 [`FilterRules`] 再判一次，方便单测与调用方按
/// "手上有什么就给什么"。**引擎热路径不要走这里**（每条都克隆四个串）。
pub fn should_include(entry: &EntryFacts, rules: &SessionRules) -> bool {
    FilterRules::from_session(rules).should_include(entry)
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
    fn bare_extension_counts_as_a_wildcard() {
        // 搭档实报的填法：排除文件里直接写 `.TTF`。按通配符语义它什么都不匹配，
        // 于是"填了等于没填"。用户写扩展名不该承受这个语义。
        let ttf = file(
            "Times New Roman Bold.ttf",
            "Times New Roman Bold.ttf",
            "D:/Tools/Times New Roman Bold.ttf",
        );
        let mut r = SessionRules::default();
        r.exclude_files = ".TTF".into();
        assert!(!should_include(&ttf, &r), "裸扩展名要按 `*.TTF` 处理");

        // 复合扩展名同样补全。
        let tgz = file("a.tar.gz", "a.tar.gz", "D:/Tools/a.tar.gz");
        let mut r = SessionRules::default();
        r.exclude_files = ".tar.gz".into();
        assert!(!should_include(&tgz, &r), "`.tar.gz` 要补成 `*.tar.gz`");

        // 带通配符的、带路径的原样，不被二次加工。
        let mut r = SessionRules::default();
        r.exclude_files = r"*.ttf;sub\*.log".into();
        assert!(!should_include(&ttf, &r));
        assert!(should_include(&file("a.txt", "a.txt", "D:/Tools/a.txt"), &r));
    }

    #[test]
    fn bare_dot_name_in_folder_box_stays_exact() {
        // 文件夹框里的 `.git` 是"就叫 .git 的目录"；补成 `*.git` 会连 `my.git` 一起排掉。
        let git = dir(".git", ".git", "D:/Tools/.git");
        let my = dir("my.git", "my.git", "D:/Tools/my.git");
        let mut r = SessionRules::default();
        r.exclude_folders = ".git".into();
        assert!(!should_include(&git, &r), ".git 目录该被排除");
        assert!(should_include(&my, &r), "my.git 不该被一起排掉");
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
