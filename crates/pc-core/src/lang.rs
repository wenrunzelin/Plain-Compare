//! 语言包。
//!
//! 分层（见 `docs/CONVENTIONS.md` · 分层）：core 提供**键表数据**与解析，ui 负责渲染成句子。
//! 键表本身是数据，不是"core 在拼句子"——所以它住在这里，且内置值放在
//! `assets/lang/*.lang` 资源里（`.rs` 里写中文会破 G-6）。
//!
//! ## 一条硬约定：文案里不放变量
//!
//! 键值一律是**完整句子**或**纯标签**，不用 `{path}` / `{n}` 这类占位符。
//!
//! 需要附带信息时拆成两条：主句走键表，附注单独渲染（路径、数字不翻译）。
//! 理由见 `.lang` 文件头。**只有在语法上确实无法拆开时才允许例外**，
//! 且应在 PR 里写明为什么拆不开——否则这条约定会被"就这一次"蚕食掉。
//!
//! ## 缺键与损坏
//!
//! - 缺键：外部包没写的键**沿用内置包**，界面上不会出现空白或键名。
//! - 损坏行：跳过并记录行号，不因为一行写错让整个语言包失效。
//! - 语言代码不认识：退回 `zh-CN` 并如实报告（不静默）。

use std::collections::HashMap;

/// 内置包不认识请求的语言时退回到这个。
pub const FALLBACK_TAG: &str = "zh-CN";

/// 内置可用的语言代码。
pub fn builtin_tags() -> &'static [&'static str] {
    &["zh-CN", "en-US"]
}

/// 解析语言包时遇到的问题。**不含句子**——由 ui 决定怎么说给用户听。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    /// 源文件行号（从 1 开始）
    pub line: u32,
    pub kind: IssueKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssueKind {
    /// 行里没有 `=`
    MissingEquals,
    /// `=` 左侧是空的
    EmptyKey,
}

/// 一次加载的报告，供日志与 `--dump-state` 使用。
#[derive(Debug, Clone)]
pub struct LoadReport {
    /// 配置里请求的语言代码
    pub requested: String,
    /// 实际生效的语言代码
    pub resolved: String,
    /// 请求的语言没有内置包，退回了 `FALLBACK_TAG`
    pub fell_back: bool,
    /// 是否用上了外部 `.lang` 文件
    pub external_used: bool,
    /// 条目数（合并后）
    pub entries: usize,
    pub issues: Vec<Issue>,
}

/// 一个语言包。
pub struct LangPack {
    tag: String,
    entries: HashMap<String, String>,
}

impl LangPack {
    /// 取一条文案。
    ///
    /// 找不到时**返回键名本身**（如 `root.empty`）：界面上会显示这个字符串，
    /// 一眼就能看出是缺键；返回空串则会变成一片说不清是谁的空白。
    ///
    /// 生命周期绑在 `self` 与 `key` 的公共区间上：返回值可能来自键表，
    /// 也可能是 `key` 本身，两者都得活到调用结束。
    pub fn t<'a>(&'a self, key: &'a str) -> &'a str {
        self.entries.get(key).map(String::as_str).unwrap_or(key)
    }

    pub fn has(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    pub fn tag(&self) -> &str {
        &self.tag
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 按顺序遍历全部键值（dump 用）。排序保证输出稳定，便于 diff 断言。
    pub fn entries_sorted(&self) -> Vec<(&str, &str)> {
        let mut v: Vec<(&str, &str)> = self
            .entries
            .iter()
            .map(|(k, s)| (k.as_str(), s.as_str()))
            .collect();
        v.sort_by(|a, b| a.0.cmp(b.0));
        v
    }
}

/// 内置包文本（编译期内嵌，找不到对应的就 `None`）。
fn builtin_text(tag: &str) -> Option<&'static str> {
    match tag {
        "zh-CN" => Some(include_str!("../assets/lang/zh-CN.lang")),
        "en-US" => Some(include_str!("../assets/lang/en-US.lang")),
        _ => None,
    }
}

/// 解析 `.lang` 文本。纯函数，不碰磁盘。
///
/// 取值规则：`key = value` 里，键两侧的空白丢掉；值**只吃掉等号后的一个空格**，
/// 其余原样保留——这样值里可以有意识地留首尾空白，也可以写 `: ` 这种带空格的标点。
pub fn parse(text: &str) -> (HashMap<String, String>, Vec<Issue>) {
    let mut map = HashMap::new();
    let mut issues = Vec::new();

    for (idx, raw) in text.lines().enumerate() {
        let line_no = idx as u32 + 1;
        let line = raw.trim_end_matches('\r');
        let trimmed = line.trim();

        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        let Some(eq) = line.find('=') else {
            issues.push(Issue {
                line: line_no,
                kind: IssueKind::MissingEquals,
            });
            continue;
        };

        let key = line[..eq].trim();
        if key.is_empty() {
            issues.push(Issue {
                line: line_no,
                kind: IssueKind::EmptyKey,
            });
            continue;
        }

        let rest = &line[eq + 1..];
        // 只吃掉一个前导空格，其余保留。
        let value = rest.strip_prefix(' ').unwrap_or(rest);
        map.insert(key.to_string(), value.to_string());
    }

    (map, issues)
}

/// 加载语言包：内置打底，外部覆盖。
///
/// `external` 是 exe 旁 `lang/<tag>.lang` 的内容（没有就传 `None`）。
///
/// 合并顺序保证"缺键自补"天然成立：外部包只覆盖它写了的键，
/// 没写的继续用内置值——用户自己翻译一个语言时，不必把整张表抄全。
pub fn load(requested: &str, external: Option<&str>) -> (LangPack, LoadReport) {
    let has_builtin = builtin_text(requested).is_some();
    let resolved = if has_builtin {
        requested.to_string()
    } else {
        FALLBACK_TAG.to_string()
    };

    let mut issues = Vec::new();
    let mut entries = HashMap::new();

    if let Some(base) = builtin_text(&resolved) {
        let (m, mut iss) = parse(base);
        entries.extend(m);
        issues.append(&mut iss);
    }

    let external_used = external.is_some();
    if let Some(text) = external {
        let (m, mut iss) = parse(text);
        // extend 覆盖同名键：外部优先。
        entries.extend(m);
        // 外部文件的行号才对我们有用（内置包不会坏），但两类都留着便于排查。
        issues.append(&mut iss);
    }

    let report = LoadReport {
        requested: requested.to_string(),
        resolved: resolved.clone(),
        fell_back: !has_builtin,
        external_used,
        entries: entries.len(),
        issues,
    };

    (
        LangPack {
            tag: resolved,
            entries,
        },
        report,
    )
}

/// 键名常量。
///
/// 用常量而不是裸字符串：拼错常量名编译就报错，拼错字符串只在运行时变成
/// 界面上的一串 `root.emty`。这是零成本的编译期检查。
pub mod keys {
    pub const APP_TITLE: &str = "app.title";

    pub const LABEL_LANGUAGE: &str = "label.language";
    pub const LABEL_THEME: &str = "label.theme";
    pub const LABEL_LEVEL: &str = "label.level";
    pub const LABEL_FONT_SIZE: &str = "label.font_size";
    pub const LABEL_DENSITY: &str = "label.density";
    pub const LABEL_ROW_HEIGHT: &str = "label.row_height";
    pub const LABEL_INDENT: &str = "label.indent";
    pub const LABEL_GAP: &str = "label.gap";
    pub const LABEL_GUTTER: &str = "label.gutter";
    pub const LABEL_SESSION: &str = "label.session";
    pub const LABEL_MODULE: &str = "label.module";

    pub const ROOT_EMPTY: &str = "root.empty";

    pub const TASK_LABEL: &str = "task.label";
    pub const TASK_START: &str = "task.start";
    pub const TASK_STATE_IDLE: &str = "task.state.idle";
    pub const TASK_STATE_RUNNING: &str = "task.state.running";
    pub const TASK_STATE_CANCELLED: &str = "task.state.cancelled";
    pub const TASK_STATE_FINISHED: &str = "task.state.finished";
    pub const TASK_CANCEL: &str = "task.cancel";

    pub const CMD_TITLE: &str = "cmd.title";
    pub const CMD_HINT: &str = "cmd.hint";
    pub const CMD_TOGGLE_THEME: &str = "cmd.toggle_theme";
    pub const CMD_TOGGLE_LANGUAGE: &str = "cmd.toggle_language";
    pub const CMD_SHOW_PROMPT: &str = "cmd.show_prompt";
    pub const CMD_OPEN_OPTIONS: &str = "cmd.open_options";

    // 主菜单的组名。菜单项本身复用 `cmd.*`，只有组标题需要新键。
    pub const MENU_SESSION: &str = "menu.session";
    pub const MENU_VIEW: &str = "menu.view";
    pub const MENU_TOOL: &str = "menu.tool";
    pub const MENU_HELP: &str = "menu.help";
    pub const MENU_OPTIONS: &str = "menu.options";

    // 选项界面
    pub const OPT_TITLE: &str = "opt.title";
    pub const OPT_HINT: &str = "opt.hint";
    pub const OPT_APPLY: &str = "opt.apply";
    pub const OPT_REVERT: &str = "opt.revert";
    pub const OPT_CLOSE: &str = "opt.close";
    pub const OPT_CHANGED: &str = "opt.changed";
    pub const OPT_UNCHANGED: &str = "opt.unchanged";
    pub const OPT_ILLEGAL: &str = "opt.illegal";
    /// 文本类控件在 M1 不提供编辑（输入框留到 M6），界面要如实说明。
    pub const OPT_M6_ONLY: &str = "opt.m6_only";

    // 选项窗口的八页（`选项配置规划.md` §20.1）。页是呈现，但页名要走键表。
    pub const PAGE_COMMON: &str = "page.common";
    pub const PAGE_APPEARANCE: &str = "page.appearance";
    pub const PAGE_SESSION: &str = "page.session";
    pub const PAGE_FOLDER: &str = "page.folder";
    pub const PAGE_TEXT: &str = "page.text";
    pub const PAGE_KEYS: &str = "page.keys";
    pub const PAGE_MANAGE: &str = "page.manage";
    pub const PAGE_ABOUT: &str = "page.about";

    pub const OPT_KEYS_TABLE: &str = "opt.keys.table";

    pub const PROMPT_OK: &str = "prompt.ok";
    pub const PROMPT_CANCEL: &str = "prompt.cancel";
    pub const PROMPT_YES: &str = "prompt.yes";
    pub const PROMPT_NO: &str = "prompt.no";
    pub const PROMPT_DEMO_TITLE: &str = "prompt.demo.title";
    pub const PROMPT_DEMO_BODY: &str = "prompt.demo.body";

    pub const ICONS_TITLE: &str = "icons.title";
    pub const DROP_HINT: &str = "drop.hint";
    pub const DROP_LABEL: &str = "drop.label";
    pub const LOG_ALT: &str = "log.alt";
    pub const LOG_FAILED: &str = "log.failed";

    pub const DETAIL_PATH: &str = "detail.path";
    pub const DETAIL_KEY: &str = "detail.key";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_key_value_and_skips_comments() {
        let text = "# 注释\n\na = 1\nb = two\n";
        let (m, issues) = parse(text);
        assert_eq!(m.get("a").unwrap(), "1");
        assert_eq!(m.get("b").unwrap(), "two");
        assert!(issues.is_empty());
    }

    #[test]
    fn strips_exactly_one_leading_space_from_value() {
        // 只吃一个空格：值里可以有意识地留空白或写带空格的标点。
        let (m, _) = parse("k =   two leading\n");
        assert_eq!(m.get("k").unwrap(), "  two leading");
    }

    #[test]
    fn value_may_contain_equals() {
        let (m, _) = parse("k = a=b=c\n");
        assert_eq!(m.get("k").unwrap(), "a=b=c");
    }

    #[test]
    fn reports_bad_lines_without_failing_whole_file() {
        let (m, issues) = parse("good = yes\nbad line\nevil = x\n");
        assert_eq!(m.len(), 2, "一行坏不该让整包失效");
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].line, 2);
        assert_eq!(issues[0].kind, IssueKind::MissingEquals);
    }

    #[test]
    fn crlf_is_tolerated() {
        let (m, issues) = parse("a = 1\r\nb = 2\r\n");
        assert_eq!(m.get("b").unwrap(), "2");
        assert!(issues.is_empty());
    }

    #[test]
    fn builtin_packs_load_and_are_non_trivial() {
        for tag in builtin_tags() {
            let (pack, rep) = load(tag, None);
            assert_eq!(pack.tag(), *tag);
            assert!(!rep.fell_back);
            assert!(pack.len() > 20, "{tag} 条目太少：{}", pack.len());
            assert!(rep.issues.is_empty(), "{tag} 自带问题：{:?}", rep.issues);
        }
    }

    #[test]
    fn external_overrides_only_what_it_defines() {
        let (pack, rep) = load("zh-CN", Some("root.empty = 自定义空态\n"));
        assert_eq!(pack.t(keys::ROOT_EMPTY), "自定义空态");
        // 没写的键继续用内置值——用户翻译自己的语言不必抄全表。
        assert_ne!(pack.t(keys::CMD_TOGGLE_THEME), keys::CMD_TOGGLE_THEME);
        assert!(rep.external_used);
    }

    #[test]
    fn unknown_tag_falls_back_and_says_so() {
        let (pack, rep) = load("xx-YY", None);
        assert_eq!(pack.tag(), FALLBACK_TAG);
        assert!(rep.fell_back, "退回必须如实报告，不许静默");
    }

    #[test]
    fn missing_key_returns_the_key_itself() {
        // 返回键名而不是空串：界面上显示 root.emty 一眼能看出缺键，
        // 显示空白则说不清是谁的问题。
        let (pack, _) = load("zh-CN", None);
        assert_eq!(pack.t("root.nonexistent"), "root.nonexistent");
    }

    #[test]
    fn both_packs_define_the_same_keys() {
        // 两个内置包必须键集合一致，否则切语言就会出现"某些词没翻译"。
        // 先绑定再借用：`load(..).0.entries_sorted()` 会让临时 LangPack 提前释放。
        let zh = load("zh-CN", None).0;
        let en = load("en-US", None).0;
        let mut a: Vec<&str> = zh.entries_sorted().into_iter().map(|(k, _)| k).collect();
        let mut b: Vec<&str> = en.entries_sorted().into_iter().map(|(k, _)| k).collect();
        a.sort();
        b.sort();
        assert_eq!(a, b, "两个内置语言包的键集合不一致");
    }

    #[test]
    fn no_placeholder_braces_in_any_value() {
        // 硬约定：文案里不放 {占位符}。这条测试是它唯一的机械保障——
        // 没有它，约定会在某次"就这一次"里破掉。
        for tag in builtin_tags() {
            let (pack, _) = load(tag, None);
            for (k, v) in pack.entries_sorted() {
                assert!(
                    !v.contains('{') && !v.contains('}'),
                    "{tag} 的 {k} 含花括号占位符：{v}"
                );
            }
        }
    }

    #[test]
    fn every_error_key_exists() {
        // ErrCode 的 message_key() 必须都能查到。加错误码时如果忘了加文案，
        // 这里会红——比在界面上看到 "err.xxx" 早得多。
        let (pack, _) = load("zh-CN", None);
        for key in [
            "err.config_parse",
            "err.config_write",
            "err.state_corrupt",
            "err.config_out_of_range",
            "err.lang_missing",
            "err.path_unreadable",
        ] {
            assert!(pack.has(key), "键表缺错误文案：{key}");
        }
    }
}
