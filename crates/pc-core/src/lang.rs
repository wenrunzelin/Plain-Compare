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

/// 语言的**自称**（母语写法）。
///
/// 语言列表里的每一项都用自己的语言写：中文写「简体中文」，英文写 `English`。
/// 理由很实际——界面正停留在用户看不懂的那种语言上时，译名帮不上忙，
/// 只有母语写法能让人认出"这就是我的语言"。
///
/// 所以这几个名字**不进 `.lang`**：进了就会被翻译，一翻译就失去意义
/// （英文包里把中文写成 Chinese，恰恰是这次要修的那个问题）。
/// 这份表是数据不是文案，落在键表文件里是为了让 G-6 的"下层不许有中文"放行。
pub fn native_name(tag: &str) -> Option<&'static str> {
    match tag {
        "zh-CN" => Some("简体中文"),
        "en-US" => Some("English"),
        _ => None,
    }
}

/// 内置包的全部语言代码，顺序即选项里的展示顺序。
pub const BUILTIN_TAGS: &[&str] = &["zh-CN", "en-US"];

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

/// 内置语言包的原文。**导出去给用户翻译用**（`export_lang` 能力）。
pub fn builtin_source(tag: &str) -> Option<&'static str> {
    builtin_text(tag)
}

/// 导出成一份**初始语言文件**（头部带用法说明，正文就是内置原文）。
///
/// 为什么导出要加头：用户拿到一份 300 行的 `键 = 值`，第一反应是"哪些能改"。
/// 头里写清三件事——改完放哪、等号左边别动、值里别带占位符。
pub fn export_text(tag: &str) -> Option<String> {
    let body = builtin_text(tag)?;
    let header = format!(
        "# Plain Compare 语言文件（初始版：{tag}）\n\
# \n\
# 用法：改完保存为 <程序目录>/lang/{tag}.lang，重启程序生效。\n\
# 规则：\n\
#   - 一行一条 `键 = 值`；**等号左边不要改**，程序按它取文案；\n\
#   - 值里不要写 {{花括号}}、%s、\\n 这类占位符——本项目文案不带占位符，\n\
#     它们不会被替换，会原样显示给用户；\n\
#   - 只写你要改的那几条也行：没写的键自动用内置值补；\n\
#   - 程序升级后，这份文件会盖住新的内置文案——升级后请重新导出一份比对。\n\
# \n\
# ---- 以下是当前内置文案 ----\n"
    );
    Some(format!("{header}{body}"))
}

/// 不该出现在文案值里的字符。
///
/// 本项目文案**不带占位符**（见 `docs/CONVENTIONS.md` · 文案）：需要变量的句子
/// 拆成两句，不拼字符串。所以这些字符出现在值里，八成是翻译时从别处粘进来的
/// 通配符——它们不会被替换，会原样显示给用户。
// 不收 `$`：系统文件夹名里就有（`$RECYCLE.BIN`），那不是占位符。
pub const SUSPICIOUS_CHARS: &[char] = &['{', '}', '%', '\\'];

/// 一份语言包的自查结果。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LangAudit {
    pub keys_zh: usize,
    pub keys_en: usize,
    /// 中文有、英文没有的键。
    pub only_zh: Vec<String>,
    /// 英文有、中文没有的键。
    pub only_en: Vec<String>,
    /// 值里出现了不该有的字符：`(键, 字符)`。
    pub suspicious: Vec<(String, char)>,
    /// 值为空。
    pub empty: Vec<String>,
}

/// 两份语言包对照自查。
///
/// 为什么要它：翻译是"复制一份改值"干的活，最容易出三种错——**漏一条键**
/// （那一句永远显示原文）、**多一条键**（拼错了，永远不生效）、
/// **值里粘进占位符**（屏幕上直接显示 `%s`）。三种都从界面上看不出来，
/// 只能靠对账。
pub fn audit(zh: &str, en: &str) -> LangAudit {
    let (mz, _) = parse(zh);
    let (me, _) = parse(en);
    let mut out = LangAudit {
        keys_zh: mz.len(),
        keys_en: me.len(),
        ..Default::default()
    };
    for k in mz.keys() {
        if !me.contains_key(k) {
            out.only_zh.push(k.clone());
        }
    }
    for k in me.keys() {
        if !mz.contains_key(k) {
            out.only_en.push(k.clone());
        }
    }
    out.only_zh.sort();
    out.only_en.sort();
    for (tag_map, _) in [(&mz, "zh"), (&me, "en")] {
        for (k, v) in tag_map.iter() {
            if v.trim().is_empty() {
                out.empty.push(k.clone());
                continue;
            }
            if let Some(ch) = v.chars().find(|c| SUSPICIOUS_CHARS.contains(c)) {
                out.suspicious.push((k.clone(), ch));
            }
        }
    }
    out.suspicious.sort();
    out.empty.sort();
    out
}

/// 用内置的两份对账（程序里没有"外部语言包对账"的入口，那是翻译者自己的事）。
pub fn audit_builtin() -> Option<LangAudit> {
    Some(audit(builtin_text("zh-CN")?, builtin_text("en-US")?))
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
    pub const CMD_OPEN_SELF_TEST: &str = "cmd.open_self_test";
    pub const CMD_BACK_HOME: &str = "cmd.back_home";

    // 主界面（M2）。右栏照旧栈：上面是当前会话详情，下面是快速入口。
    //
    // 详情那三行（当前会话 / 左 / 右）的值不在这里：路径与数字不翻译，
    // 由界面单独渲染（`docs/CONVENTIONS.md` · 文案 第 1 条）。
    /// 详情区没选中会话时的占位。
    pub const HOME_NONE: &str = "home.none";
    pub const HOME_CURRENT: &str = "home.current";
    pub const HOME_LEFT: &str = "home.left";
    pub const HOME_RIGHT: &str = "home.right";
    pub const HOME_OPEN: &str = "home.open";
    pub const HOME_EDIT: &str = "home.edit";
    /// 拖放提示是**两条**键，不是一条里塞换行：键值不承担排版。
    pub const HOME_DRAG_HINT: &str = "home.drag_hint";
    pub const HOME_DRAG_HINT2: &str = "home.drag_hint2";
    pub const HOME_FOLDER_COMPARE: &str = "home.folder_compare";
    pub const HOME_TEXT_COMPARE: &str = "home.text_compare";
    pub const BACK_HOME: &str = "home.back";

    // 主菜单的组名。菜单项本身复用 `cmd.*`，只有组标题需要新键。
    //
    // 三页三套（`04-界面与交互设计.md` §5.4）：主页 会话/视图/工具/帮助；
    // 文件夹页多「操作」，文本页多「文件」；两个比较页都有「编辑 / 搜索」。
    pub const MENU_SESSION: &str = "menu.session";
    pub const MENU_VIEW: &str = "menu.view";
    pub const MENU_TOOL: &str = "menu.tool";
    pub const MENU_HELP: &str = "menu.help";
    pub const MENU_OPERATE: &str = "menu.operate";
    pub const MENU_FILE: &str = "menu.file";
    pub const MENU_EDIT: &str = "menu.edit";
    pub const MENU_SEARCH: &str = "menu.search";
    pub const MENU_OPTIONS: &str = "menu.options";
    /// 组里一条命令都还没接上时的占位说明（骨架先立住，命令接上来自动填满）。
    pub const MENU_NOT_WIRED: &str = "menu.not_wired";

    // 选项界面
    pub const OPT_TITLE: &str = "opt.title";
    pub const OPT_HINT: &str = "opt.hint";
    /// 日志目录：还没选过时显示的默认落点（exe 旁的 `Logs`）。
    pub const OPT_LOG_DIR_DEFAULT: &str = "opt.log.dir_default";
    /// 选的目录写不进去。
    pub const OPT_LOG_DIR_BAD: &str = "opt.log.dir_bad";
    /// 留存天数的清理口径（只删自己写的那两个前缀）。
    pub const OPT_NOTE_LOG_KEEP: &str = "opt.note.log_keep";
    /// 恢复本页默认值 / 恢复所有选项默认值。
    pub const OPT_RESET_PAGE: &str = "opt.reset_page";
    pub const OPT_RESET_ALL: &str = "opt.reset_all";
    pub const OPT_RESET_DONE: &str = "opt.reset_done";
    // 快捷键页
    pub const OPT_KEYS_CLICK: &str = "opt.keys.click";
    pub const OPT_KEYS_PRESS: &str = "opt.keys.press";
    pub const OPT_KEYS_CONFLICT: &str = "opt.keys.conflict";
    pub const OPT_KEYS_CONFLICT_NOTE: &str = "opt.keys.conflict_note";
    pub const OPT_KEYS_TAKEN: &str = "opt.keys.taken";
    pub const OPT_KEYS_BAD: &str = "opt.keys.bad";
    pub const OPT_KEYS_CUSTOM: &str = "opt.keys.custom";
    pub const OPT_KEYS_BUILTIN: &str = "opt.keys.builtin";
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

    // 会话页：会话日志保留策略（选项窗「会话」页）。
    pub const OPT_SESSION_KEEP_DAYS: &str = "opt.log.session_keep_days";
    pub const OPT_SESSION_KEEP_COUNT: &str = "opt.log.session_keep_count";
    pub const PAGE_FOLDER: &str = "page.folder";
    pub const PAGE_TEXT: &str = "page.text";
    pub const PAGE_KEYS: &str = "page.keys";
    /// 右键菜单（资源管理器集成）页。
    pub const PAGE_SHELL: &str = "page.shell";
    pub const PAGE_SHELL_TITLE: &str = "page.shell.title";
    pub const PAGE_SHELL_NOTE: &str = "page.shell.note";
    pub const OPT_SHELL_STATE_ON: &str = "opt.shell.state_on";
    pub const OPT_SHELL_STATE_OFF: &str = "opt.shell.state_off";
    /// 第一项菜单文字（写进注册表的，会跟着界面语言变）。
    pub const OPT_SHELL_LEFT_TEXT: &str = "opt.shell.left_text";
    /// 第二项菜单文字的前半段（`与"`）——中间夹左侧名字，后半段见下面两条。
    ///
    /// 为什么拆成前后两段而不是一条带 `{name}` 的模板：文案里**不许出现大括号**
    /// （护栏 `no_placeholder_braces_in_any_value`，防的是把 `{0}` 这类占位符当文案写进界面）。
    /// 拆两段既能保住这条护栏，又能让中英文各自的语序都对。
    pub const OPT_SHELL_WITH_PREFIX: &str = "opt.shell.with_prefix";
    /// 左侧是**文件**时的后半段（`"精确比较`）——文件比的是内容，是精确比较。
    pub const OPT_SHELL_WITH_SUFFIX_FILE: &str = "opt.shell.with_suffix_file";
    /// 左侧是**文件夹**时的后半段（`"比较`）——文件夹比较没有"精确"一说。
    pub const OPT_SHELL_WITH_SUFFIX_DIR: &str = "opt.shell.with_suffix_dir";
    /// 当前记住的左侧是哪条路径（空 = 还没设过）。
    pub const OPT_SHELL_LEFT_STATE: &str = "opt.shell.left_state";
    pub const OPT_SHELL_REGISTER: &str = "opt.shell.register";
    pub const OPT_SHELL_UNREGISTER: &str = "opt.shell.unregister";
    pub const OPT_SHELL_DONE_ON: &str = "opt.shell.done_on";
    pub const OPT_SHELL_DONE_OFF: &str = "opt.shell.done_off";
    pub const OPT_SHELL_FAILED: &str = "opt.shell.failed";
    /// 比较页底部「日志」面板的标题。
    pub const LOG_PANEL_TITLE: &str = "log.panel.title";
    pub const LOG_PANEL_EMPTY: &str = "log.panel.empty";
    /// 诊断灌行用的固定文案（判据只关心行数）。
    pub const LOG_DIAG_LINE: &str = "log.diag.line";
    /// 归档文件头部的字段名（`LogsOfDeletedSession/` 里每份文件的前几行）。
    pub const LOG_ARCH_SESSION: &str = "log.arch.session";
    pub const LOG_ARCH_KIND: &str = "log.arch.kind";
    pub const LOG_ARCH_KIND_FOLDER: &str = "log.arch.kind.folder";
    pub const LOG_ARCH_KIND_TEXT: &str = "log.arch.kind.text";
    pub const LOG_ARCH_LEFT: &str = "log.arch.left";
    pub const LOG_ARCH_RIGHT: &str = "log.arch.right";
    pub const LOG_ARCH_CLOSED: &str = "log.arch.closed";
    /// 操作历史里的动作名（后面跟会话名，标签与值分开拼）。
    pub const LOG_OP_CREATED: &str = "log.op.created";
    pub const LOG_OP_OPENED: &str = "log.op.opened";
    pub const LOG_OP_SAVED: &str = "log.op.saved";
    pub const LOG_OP_CLOSED: &str = "log.op.closed";
    pub const PAGE_MANAGE: &str = "page.manage";
    pub const PAGE_ABOUT: &str = "page.about";

    pub const OPT_KEYS_TABLE: &str = "opt.keys.table";

    pub const PROMPT_OK: &str = "prompt.ok";
    pub const PROMPT_CANCEL: &str = "prompt.cancel";
    pub const PROMPT_YES: &str = "prompt.yes";
    pub const PROMPT_NO: &str = "prompt.no";
    pub const PROMPT_DEMO_TITLE: &str = "prompt.demo.title";
    pub const PROMPT_DEMO_BODY: &str = "prompt.demo.body";
    /// 点了还没实现的菜单项。
    pub const PROMPT_PLANNED_TITLE: &str = "prompt.planned.title";
    pub const PROMPT_PLANNED_BODY: &str = "prompt.planned.body";
    /// 改配置失败（切换主题等）。
    /// 会话相关命令没有作用对象时（主页没选、比较页没标签）。
    pub const PROMPT_NO_TARGET_TITLE: &str = "prompt.no_target.title";
    pub const PROMPT_NO_TARGET_BODY: &str = "prompt.no_target.body";
    pub const PROMPT_CONFIG_FAILED_TITLE: &str = "prompt.config_failed.title";
    pub const PROMPT_CONFIG_FAILED_BODY: &str = "prompt.config_failed.body";
    // 会话树（M2）。结构照旧栈 `MainForm.RebuildSessionTree`：
    // 新建 / 用户保存 / 自动保存（按时间分组）。
    pub const TREE_TITLE: &str = "tree.title";
    pub const TREE_NEW: &str = "tree.new";
    pub const TREE_SAVED: &str = "tree.saved";
    pub const TREE_AUTO: &str = "tree.auto";
    pub const TREE_TODAY: &str = "tree.today";
    pub const TREE_YESTERDAY: &str = "tree.yesterday";
    /// "N 天前"的单位部分。数字由界面单独渲染（键值里不放变量）。
    pub const TREE_DAYS_AGO: &str = "tree.days_ago";
    /// 树右键菜单里的「删除」（只删历史记录，不删磁盘上的文件）。
    pub const TREE_DELETE: &str = "tree.delete";
    /// 右键菜单：把自动保存的条目转进「用户保存」。
    pub const TREE_TO_SAVED: &str = "tree.to_saved";
    /// 主页右下那一块：最近用过的会话（图标网格）。
    pub const HOME_RECENT: &str = "home.recent";
    /// 工具菜单里的语言入口。**中英两包都写英文**：
    /// 界面正停在用户看不懂的那种语言上时，这一项只有写成 Language 才认得出来。
    pub const MENU_LANGUAGE: &str = "menu.language";
    /// 「打开会话…」里两份列表都空时的说明。
    pub const MENU_NO_SESSIONS: &str = "menu.no_sessions";
    pub const TREE_OLDER: &str = "tree.older";

    // 比较页（S17：只做到"进来"）。地址栏两条路径 + 三条校验的文案。
    pub const CMP_TITLE_FOLDER: &str = "cmp.title.folder";
    pub const CMP_TITLE_TEXT: &str = "cmp.title.text";
    pub const CMP_NO_PATH: &str = "cmp.no_path";
    pub const CMP_HINT_FOLDER: &str = "cmp.hint.folder";
    pub const CMP_HINT_TEXT: &str = "cmp.hint.text";
    pub const CMP_PROBLEM_MISSING: &str = "cmp.problem.missing";
    pub const CMP_PROBLEM_WANT_DIR: &str = "cmp.problem.want_dir";
    /// 文本比较选了一个不像文本的文件（只提示，不拦）。
    pub const CMP_PROBLEM_NOT_TEXT: &str = "cmp.problem.not_text";
    pub const CMP_PROBLEM_WANT_FILE: &str = "cmp.problem.want_file";
    pub const CMP_READY: &str = "cmp.ready";
    /// 地址栏每行的「浏览…」按钮。
    pub const CMP_BROWSE: &str = "cmp.browse";
    /// 会话编辑窗：说明"先选两侧，再打开"。
    pub const CMP_EDIT_HINT: &str = "cmp.edit.hint";
    pub const CMP_CANCEL: &str = "cmp.cancel";
    pub const CMP_SAVE: &str = "cmp.save";
    pub const CMP_SAVE_OPEN: &str = "cmp.save_open";
    pub const CMP_SWAP: &str = "cmp.swap";
    pub const CMP_PAGE_SPEC: &str = "cmp.page.spec";
    pub const CMP_PAGE_COMPARE: &str = "cmp.page.compare";
    pub const CMP_PAGE_FILTER: &str = "cmp.page.filter";
    /// 比较 / 过滤两页的规则还没接：如实写出来，不摆假控件。

    // 标签右键菜单（S19）。关闭左/右只在真有时出现——禁用项会让人以为功能坏了。
    pub const TAB_CLOSE: &str = "tab.close";
    pub const TAB_CLOSE_OTHERS: &str = "tab.close_others";
    pub const TAB_CLOSE_LEFT: &str = "tab.close_left";
    pub const TAB_CLOSE_RIGHT: &str = "tab.close_right";
    pub const TAB_CLOSE_ALL: &str = "tab.close_all";
    /// 拖进来一个目录 + 一个文件：说不清要哪种比较，先问清楚再动。
    pub const DROP_MISMATCH_TITLE: &str = "drop.mismatch.title";
    pub const DROP_MISMATCH_BODY: &str = "drop.mismatch.body";
    pub const STATUS_READY: &str = "status.ready";
    pub const STATUS_SESSIONS: &str = "status.sessions";
    /// 状态栏左格：还没有选中任何条目（M2 还没有文件列表）。
    pub const STATUS_NO_SELECTION: &str = "status.no_selection";
    /// 状态栏右格：剩余空间后面那个"可用"。
    pub const STATUS_AVAILABLE: &str = "status.available";
    /// 会话页里那两条新建入口用的是命令名，复用 `cmd.*`，不另起一份。
    pub const CMD_NEW_FOLDER_COMPARE: &str = "cmd.new_folder_compare";
    pub const CMD_NEW_TEXT_COMPARE: &str = "cmd.new_text_compare";
    /// 关于。
    pub const ABOUT_TITLE: &str = "about.title";
    pub const ABOUT_BODY: &str = "about.body";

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
    fn audit_reports_missing_extra_and_placeholder_chars() {
        // 三种典型的翻译事故：漏一条、多一条（拼错键）、值里粘进占位符。
        let zh = "a = 甲\nb = 乙\nc = 丙\n";
        let en = "a = A\nc = 100%\nd = D\n";
        let r = audit(zh, en);
        assert_eq!(r.only_zh, vec!["b".to_string()], "英文漏了 b");
        assert_eq!(r.only_en, vec!["d".to_string()], "英文多了 d（多半是拼错）");
        assert_eq!(r.suspicious, vec![("c".to_string(), '%')], "值里混进了 %");
        assert_eq!(r.empty, Vec::<String>::new());
    }

    #[test]
    fn audit_of_builtin_packs_is_clean() {
        // 内置两份必须完全对得上——这一条红了就说明加文案时漏了一边。
        let a = audit_builtin().expect("内置语言包要存在");
        assert_eq!(a.only_zh, Vec::<String>::new(), "英文缺这些键");
        assert_eq!(a.only_en, Vec::<String>::new(), "中文缺这些键");
        assert_eq!(a.suspicious, Vec::<(String, char)>::new(), "值里混进了占位符");
        assert_eq!(a.empty, Vec::<String>::new(), "有空值");
        assert_eq!(a.keys_zh, a.keys_en);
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

    #[test]
    fn every_builtin_tag_has_a_native_name() {
        // 下拉里要列的语言，必须都能用母语写出来；漏一个就会掉回 `zh-CN` 这种代码。
        for tag in BUILTIN_TAGS {
            let name = native_name(tag).unwrap_or_else(|| panic!("{tag} 没有母语名"));
            assert!(!name.is_empty(), "{tag} 母语名是空的");
            assert_ne!(name, *tag, "{tag} 的母语名不该等于语言代码");
        }
        assert_eq!(
            native_name("xx-YY"),
            None,
            "未知语言应当返回 None，由调用方兜底"
        );
    }

    #[test]
    fn native_names_are_not_translated() {
        // 母语名**不进语言包**：两个包里都不该出现 opt.lang.* 这类键。
        // 进了就会被翻译，而"英文界面里把中文写成 Chinese"正是要修的问题。
        for tag in BUILTIN_TAGS {
            let (pack, _) = load(tag, None);
            if let Some(name) = native_name(tag) {
                assert!(
                    !pack.entries_sorted().iter().any(|(_, v)| *v == name),
                    "{tag} 的包把自己语言的母语名当文案写进去了，那会被翻译"
                );
            }
        }
    }
}
