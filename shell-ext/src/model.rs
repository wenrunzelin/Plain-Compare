//! 菜单判定与命令行拼装：纯逻辑，不碰注册表、磁盘和 COM。
//!
//! 资源管理器在画右键菜单时会分别问每个动词三件事：
//! 「显不显示」（`GetState`）、「叫什么」（`GetTitle`）、「点了干什么」（`Invoke`）。
//! 三个入口都必须从**同一份事实**（选中项 + 安装时/运行时写入的注册表状态）推出来，
//! 否则会出现「菜单看得到、点了没反应」或者「标题说文本比较、点开却是文件夹」。
//!
//! 判定口径：
//! - `Compare`：恰好选中两个、且同类型（两个文件 / 两个文件夹）才显示；
//!   两个文件里如果都在可文本比较扩展名表里，标题写「文本比较」，否则写「精确比较」。
//!   真正的页面路由仍由主程序按同一份配置决定（DLL 只负责菜单外观）。
//! - `SetLeft`：恰好选中一个（文件或文件夹）才显示。
//! - `WithLeft`：恰好选中一个、且与记住的左侧**同类型**、不是同一个路径才显示。

/// 三个独立动词（各自一个 CLSID，共用同一个 DLL）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    /// 选两个直接比较（两个文本文件 / 两个非文本文件 / 两个文件夹）。
    Compare,
    /// 设为比较左侧。
    SetLeft,
    /// 与记住的左侧比较。
    WithLeft,
}

/// 资源管理器递进来的一个选中项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub path: String,
    pub is_dir: bool,
}

impl Item {
    pub fn file_name(&self) -> String {
        leaf_name(&self.path)
    }
}

/// 注册表 `HKCU\Software\PlainCompare\Shell` 下可供 DLL 只读的元数据。
/// 由应用/安装器写；DLL 画菜单时只读注册表（微秒级），绝不读磁盘上的应用文件。
#[derive(Debug, Clone, Default)]
pub struct Meta {
    pub exe_path: String,
    pub icon_path: String,
    pub left_path: Option<String>,
    /// "dir" = 文件夹，其余（"file" / 缺省）= 文件。
    pub left_kind: Option<String>,
    /// 规范化的可文本比较扩展名表（分号分隔，如 ".txt;.log"）。
    pub text_exts: String,
    pub labels: Labels,
}

/// 菜单文案。全部由应用按当前语言写入注册表；DLL 内置一份英文兜底，
/// 保证「已注册但程序还没启动过」时菜单也有字。
#[derive(Debug, Clone)]
pub struct Labels {
    pub set_left: String,
    pub with_prefix: String,
    pub with_file_text_suffix: String,
    pub with_file_exact_suffix: String,
    pub with_dir_suffix: String,
    pub compare_files_text: String,
    pub compare_files_exact: String,
    pub compare_folders: String,
}

impl Default for Labels {
    fn default() -> Self {
        Self {
            set_left: "Set as left side for Plain Compare".to_string(),
            with_prefix: "Compare with \"".to_string(),
            with_file_text_suffix: "\"".to_string(),
            with_file_exact_suffix: "\" (exact)".to_string(),
            with_dir_suffix: "\"".to_string(),
            compare_files_text: "Compare the two selected text files".to_string(),
            compare_files_exact: "Exact-compare the two selected files".to_string(),
            compare_folders: "Compare the two selected folders".to_string(),
        }
    }
}

/// 最后一个路径段（同时容忍 `\` 与 `/`、末尾分隔符）。
pub fn leaf_name(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    let cut = trimmed.rfind(['\\', '/']).map(|i| i + 1).unwrap_or(0);
    let name = &trimmed[cut..];
    if name.is_empty() {
        trimmed.to_string()
    } else {
        name.to_string()
    }
}

/// 文件名是不是在可文本比较扩展名表里。
///
/// 与主程序 `pc_core::text_rules::is_text_ext_allowed` 同一口径：
/// 取最后一个点后的扩展名（小写），无扩展名 / 点在开头都不算；表是分号分隔的小写 `.ext`。
pub fn is_text_file(file_name: &str, text_exts: &str) -> bool {
    let lower = file_name.to_lowercase();
    let Some(dot) = lower.rfind('.') else {
        return false;
    };
    if dot == 0 || dot + 1 >= lower.len() {
        return false;
    }
    let ext = &lower[dot..];
    text_exts
        .split(';')
        .map(|e| e.trim())
        .any(|e| !e.is_empty() && e.eq_ignore_ascii_case(ext))
}

/// 选中项是否满足对应命令的显示条件。
pub fn visible(kind: CommandKind, items: &[Item], meta: &Meta) -> bool {
    match kind {
        CommandKind::Compare => items.len() == 2 && items[0].is_dir == items[1].is_dir,
        CommandKind::SetLeft => items.len() == 1,
        CommandKind::WithLeft => match items {
            [one] => {
                let Some(left) = meta.left_path.as_deref().filter(|p| !p.trim().is_empty()) else {
                    return false;
                };
                let left_is_dir = meta.left_kind.as_deref() == Some("dir");
                if left_is_dir != one.is_dir {
                    return false;
                }
                !same_path(left, &one.path)
            }
            _ => false,
        },
    }
}

/// 菜单标题（外层按当前选中项现算，因此改左侧/改语言/改扩展名表无需重写动词键）。
pub fn title(kind: CommandKind, items: &[Item], meta: &Meta) -> String {
    let l = &meta.labels;
    match kind {
        CommandKind::Compare => match items {
            [a, b] if !a.is_dir && !b.is_dir => {
                let both_text = is_text_file(&a.file_name(), &meta.text_exts)
                    && is_text_file(&b.file_name(), &meta.text_exts);
                if both_text {
                    l.compare_files_text.clone()
                } else {
                    l.compare_files_exact.clone()
                }
            }
            [a, _] if a.is_dir => l.compare_folders.clone(),
            _ => l.compare_files_exact.clone(),
        },
        CommandKind::SetLeft => l.set_left.clone(),
        CommandKind::WithLeft => {
            let left = meta.left_path.as_deref().unwrap_or("");
            let left_name = leaf_name(left);
            let suffix = match items.first() {
                Some(one) if one.is_dir => l.with_dir_suffix.as_str(),
                Some(one) => {
                    let both_text = is_text_file(&left_name, &meta.text_exts)
                        && is_text_file(&one.file_name(), &meta.text_exts);
                    if both_text {
                        l.with_file_text_suffix.as_str()
                    } else {
                        l.with_file_exact_suffix.as_str()
                    }
                }
                None => l.with_file_exact_suffix.as_str(),
            };
            format!("{}{}{}", l.with_prefix, left_name, suffix)
        }
    }
}

/// 点击命令时传给主程序的参数（不含 exe 本身）。
pub fn args(kind: CommandKind, items: &[Item]) -> Option<Vec<String>> {
    match kind {
        CommandKind::Compare => match items {
            [a, b] if a.is_dir == b.is_dir => Some(vec![
                "--compare-pair".to_string(),
                a.path.clone(),
                b.path.clone(),
            ]),
            _ => None,
        },
        CommandKind::SetLeft => items
            .first()
            .map(|one| vec!["--pair-left".to_string(), one.path.clone()]),
        CommandKind::WithLeft => items
            .first()
            .map(|one| vec!["--pair-with".to_string(), one.path.clone()]),
    }
}

/// 比较两个路径是否相同（大小写不敏感；忽略末尾分隔符）。
pub fn same_path(a: &str, b: &str) -> bool {
    let norm = |p: &str| {
        p.trim_end_matches(['\\', '/'])
            .replace('/', "\\")
            .to_lowercase()
    };
    norm(a) == norm(b)
}

/// 给 `ShellExecuteW` 的参数字符串拼一个词（按 `CommandLineToArgvW` 的规则加引号）。
pub fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|c| c == ' ' || c == '\t' || c == '"') {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

/// 把参数列表拼成一整条参数字符串。
pub fn params_line(args: &[String]) -> String {
    args.iter()
        .map(|a| quote_arg(a))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(p: &str) -> Item {
        Item {
            path: p.to_string(),
            is_dir: false,
        }
    }

    fn dir(p: &str) -> Item {
        Item {
            path: p.to_string(),
            is_dir: true,
        }
    }

    fn meta() -> Meta {
        Meta {
            text_exts: ".txt;.log;.md".to_string(),
            ..Meta::default()
        }
    }

    #[test]
    fn compare_visible_only_for_two_of_the_same_kind() {
        let m = meta();
        assert!(visible(CommandKind::Compare, &[file("a.txt"), file("b.txt")], &m));
        assert!(visible(CommandKind::Compare, &[dir("a"), dir("b")], &m));
        assert!(!visible(CommandKind::Compare, &[file("a.txt"), dir("b")], &m));
        assert!(!visible(CommandKind::Compare, &[file("a.txt")], &m));
        assert!(!visible(
            CommandKind::Compare,
            &[file("a.txt"), file("b.txt"), file("c.txt")],
            &m
        ));
    }

    #[test]
    fn compare_title_picks_text_or_exact_by_extensions() {
        let m = meta();
        assert_eq!(
            title(CommandKind::Compare, &[file("a.txt"), file("b.TXT")], &m),
            m.labels.compare_files_text
        );
        assert_eq!(
            title(CommandKind::Compare, &[file("a.txt"), file("b.bin")], &m),
            m.labels.compare_files_exact
        );
        assert_eq!(
            title(CommandKind::Compare, &[file("a.bin"), file("b.dat")], &m),
            m.labels.compare_files_exact
        );
        assert_eq!(
            title(CommandKind::Compare, &[dir("a"), dir("b")], &m),
            m.labels.compare_folders
        );
    }

    #[test]
    fn set_left_visible_for_one_item_only() {
        let m = meta();
        assert!(visible(CommandKind::SetLeft, &[file("a.txt")], &m));
        assert!(visible(CommandKind::SetLeft, &[dir("a")], &m));
        assert!(!visible(CommandKind::SetLeft, &[], &m));
        assert!(!visible(CommandKind::SetLeft, &[file("a.txt"), file("b.txt")], &m));
    }

    #[test]
    fn with_left_needs_same_kind_and_different_path() {
        let mut m = meta();
        m.left_path = Some("D:\\data\\a.txt".to_string());
        m.left_kind = Some("file".to_string());
        assert!(visible(CommandKind::WithLeft, &[file("D:\\data\\b.txt")], &m));
        assert!(!visible(CommandKind::WithLeft, &[file("d:/data/A.TXT")], &m));
        assert!(!visible(CommandKind::WithLeft, &[dir("D:\\data\\b")], &m));
        assert!(!visible(CommandKind::WithLeft, &[file("a.txt"), file("b.txt")], &m));

        m.left_path = Some("D:\\data\\src".to_string());
        m.left_kind = Some("dir".to_string());
        assert!(visible(CommandKind::WithLeft, &[dir("D:\\data\\dst")], &m));
        assert!(!visible(CommandKind::WithLeft, &[file("D:\\data\\dst.txt")], &m));

        m.left_path = None;
        assert!(!visible(CommandKind::WithLeft, &[file("a.txt")], &m));
    }

    #[test]
    fn with_left_title_contains_left_name_and_right_suffix() {
        let mut m = meta();
        m.left_path = Some("D:\\data\\left.txt".to_string());
        m.left_kind = Some("file".to_string());
        assert_eq!(
            title(CommandKind::WithLeft, &[file("D:\\data\\right.txt")], &m),
            format!(
                "{}{}{}",
                m.labels.with_prefix, "left.txt", m.labels.with_file_text_suffix
            )
        );
        assert_eq!(
            title(CommandKind::WithLeft, &[file("D:\\data\\right.bin")], &m),
            format!(
                "{}{}{}",
                m.labels.with_prefix, "left.txt", m.labels.with_file_exact_suffix
            )
        );
        m.left_path = Some("D:\\data\\leftdir".to_string());
        m.left_kind = Some("dir".to_string());
        assert_eq!(
            title(CommandKind::WithLeft, &[dir("D:\\data\\rightdir")], &m),
            format!(
                "{}{}{}",
                m.labels.with_prefix, "leftdir", m.labels.with_dir_suffix
            )
        );
    }

    #[test]
    fn text_extension_rules_match_core() {
        assert!(is_text_file("a.txt", ".txt;.log"));
        assert!(is_text_file("A.TXT", ".txt;.log"));
        assert!(!is_text_file(".txt", ".txt;.log"));
        assert!(!is_text_file("noext", ".txt;.log"));
        assert!(!is_text_file("a.txt.bak", ".txt;.log"));
        assert!(is_text_file("a.log", "...;.log"));
        assert!(!is_text_file("a.log", ""));
    }

    #[test]
    fn args_use_expected_flags() {
        let two = vec![file("D:\\a b\\x.txt"), file("D:\\c\\y.txt")];
        assert_eq!(
            args(CommandKind::Compare, &two),
            Some(vec![
                "--compare-pair".to_string(),
                "D:\\a b\\x.txt".to_string(),
                "D:\\c\\y.txt".to_string()
            ])
        );
        let one = vec![dir("D:\\a")];
        assert_eq!(
            args(CommandKind::SetLeft, &one),
            Some(vec!["--pair-left".to_string(), "D:\\a".to_string()])
        );
        assert_eq!(
            args(CommandKind::WithLeft, &one),
            Some(vec!["--pair-with".to_string(), "D:\\a".to_string()])
        );
        assert_eq!(args(CommandKind::Compare, &one), None);
        assert_eq!(args(CommandKind::Compare, &[file("a"), dir("b")]), None);
    }

    #[test]
    fn leaf_name_handles_slashes_and_trailing() {
        assert_eq!(leaf_name("D:\\data\\report.txt"), "report.txt");
        assert_eq!(leaf_name("D:\\data\\src\\"), "src");
        assert_eq!(leaf_name("D:/data/a.txt"), "a.txt");
        assert_eq!(leaf_name("a.txt"), "a.txt");
    }

    #[test]
    fn quote_arg_follows_windows_rules() {
        assert_eq!(quote_arg("abc"), "abc");
        assert_eq!(quote_arg("a b"), "\"a b\"");
        assert_eq!(quote_arg(""), "\"\"");
        assert_eq!(quote_arg("D:\\a\\\"q\".txt"), "\"D:\\a\\\\\\\"q\\\".txt\"");
        // 没有空格/引号时原样返回（不需要加引号，也就没有末尾反斜杠转义问题）
        assert_eq!(quote_arg("D:\\dir\\"), "D:\\dir\\");
        // 有空格才包引号，末尾反斜杠要加倍，避免把收尾引号转义掉
        assert_eq!(quote_arg("D:\\my dir\\"), "\"D:\\my dir\\\\\"");
        assert_eq!(
            params_line(&[
                "--compare-pair".to_string(),
                "D:\\a b\\x.txt".to_string(),
                "D:\\c\\y.txt".to_string()
            ]),
            "--compare-pair \"D:\\a b\\x.txt\" D:\\c\\y.txt"
        );
    }

    #[test]
    fn default_labels_are_english_fallback() {
        let l = Labels::default();
        assert_eq!(l.set_left, "Set as left side for Plain Compare");
        assert!(l.compare_files_exact.contains("Exact"));
    }
}
