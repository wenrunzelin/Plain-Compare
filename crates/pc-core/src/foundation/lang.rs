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
#[derive(Clone)]
pub struct LangPack {
    tag: String,
    /// 语言的母语自称（下拉列表显示用）：内置取 `native_name`，外部语言取
    /// 文件头 `# language-name:`，都没有就退回 tag 本身。
    name: String,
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

    /// 语言的母语自称（内置「简体中文 / English」，外部取文件头 `language-name`）。
    pub fn name(&self) -> &str {
        &self.name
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
        "zh-CN" => Some(include_str!("../../assets/lang/zh-CN.lang")),
        "en-US" => Some(include_str!("../../assets/lang/en-US.lang")),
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

/// 语言代码是否可用（内置代码与外部 `lang/<tag>.lang` 共用同一把尺）。
///
/// 只收 ASCII 字母数字、`-`、`_`，且必须含字母：它要能直接当文件名，
/// 所以不允许路径分隔符、点号与空白。
pub fn valid_tag(tag: &str) -> bool {
    let n = tag.len();
    n > 0
        && n <= 35
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && tag.chars().any(|c| c.is_ascii_alphabetic())
}

/// 外部 `.lang` 文件头里的元信息。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LangMeta {
    /// `# language-tag: fr-FR`（可省略，省略时用文件名）
    pub tag: Option<String>,
    /// `# language-name: Français`（下拉里显示的自称）
    pub name: Option<String>,
}

/// 读 `.lang` 开头的注释元信息：只看开头连续的注释/空行，遇到第一条 `键 = 值` 就停。
pub fn parse_meta(text: &str) -> LangMeta {
    let mut meta = LangMeta::default();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !trimmed.starts_with('#') {
            break;
        }
        let body = trimmed.trim_start_matches('#').trim();
        if let Some(v) = body.strip_prefix("language-tag:") {
            let v = v.trim();
            if !v.is_empty() {
                meta.tag = Some(v.to_string());
            }
        } else if let Some(v) = body.strip_prefix("language-name:") {
            let v = v.trim();
            if !v.is_empty() {
                meta.name = Some(v.to_string());
            }
        }
    }
    meta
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

/// 内置语言包的原文。**导出去给用户翻译用**（`export_lang` 能力）。
pub fn builtin_source(tag: &str) -> Option<&'static str> {
    builtin_text(tag)
}

/// 导出**内置**语言成一份初始语言文件（`export_lang` 能力用；未知 tag 返回 `None`）。
pub fn export_text(tag: &str) -> Option<String> {
    if builtin_text(tag).is_none() {
        return None;
    }
    let (pack, _) = load(tag, None);
    Some(export_pack_text(&pack))
}

/// 把一份语言包导出成可编辑的 `.lang` 文本（文件头带 `language-tag` / `language-name` 与用法）。
///
/// 导出的是**当前生效的全部文案**（内置 + 外部覆盖合并后的结果），
/// 所以改词句后再导入不会因为缺键退回旧文案；文件头里的 `language-tag`
/// 兼作"导入到哪一门语言"的判据，想新建语言就改这两行。
pub fn export_pack_text(pack: &LangPack) -> String {
    let tag = pack.tag();
    let name = pack.name();
    let mut out = String::new();
    out.push_str(&format!("# Plain Compare language file ({tag})\n"));
    out.push_str(&format!("# language-tag: {tag}\n"));
    out.push_str(&format!("# language-name: {name}\n"));
    out.push_str("#\n");
    out.push_str("# 用法：在 选项 → 常用 → 语言包 导入本文件即可；也可以保存为 <程序目录>/lang/<language-tag>.lang 后重启。\n");
    out.push_str("# 想新建一门语言：把上面 language-tag 改成新代码（例如 fr-FR）、language-name 改成母语自称。\n");
    out.push_str("# 规则：\n");
    out.push_str("#   - 一行一条 `键 = 值`；**等号左边不要改**，程序按它取文案；\n");
    out.push_str("#   - 值里不要写花括号、%s、\\n 这类转义（程序自己的 {0} 数字占位符照原样留）；\n");
    out.push_str("#   - 只写你要改的那几条也行：没写的键自动用内置中文补；\n");
    out.push_str("#   - 程序升级后，这份文件会盖住新的内置文案——升级后请重新导出一份比对。\n");
    out.push_str("#\n# ---- 以下是当前文案 ----\n");
    for (k, v) in pack.entries_sorted() {
        out.push_str(k);
        out.push_str(" = ");
        out.push_str(v);
        out.push('\n');
    }
    out
}

/// 不该出现在文案值里的字符。
///
/// 本项目文案**不带占位符**（见 `docs/CONVENTIONS.md` · 文案）：需要变量的句子
/// 拆成两句，不拼字符串。所以这些字符出现在值里，八成是翻译时从别处粘进来的
/// 通配符——它们不会被替换，会原样显示给用户。
// 不收 `$`：系统文件夹名里就有（`$RECYCLE.BIN`），那不是占位符。
pub const SUSPICIOUS_CHARS: &[char] = &['\\'];

/// 按位置参数填充 `{0}` `{1}` …。
///
/// **唯一实现**：界面层 `I18n::f` 与装配层（命令行入口要拼菜单标题）都走这里。
/// 两处各写一遍的话，`{10}` 这种两位编号迟早在一处被拆错。
pub fn fill(tpl: &str, args: &[String]) -> String {
    if args.is_empty() {
        return tpl.to_string();
    }
    let chars: Vec<char> = tpl.chars().collect();
    let mut out = String::with_capacity(tpl.len() + 8 * args.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '{' {
            let mut j = i + 1;
            let mut digits = String::new();
            while j < chars.len() && chars[j].is_ascii_digit() {
                digits.push(chars[j]);
                j += 1;
            }
            if !digits.is_empty() && j < chars.len() && chars[j] == '}' {
                if let Ok(n) = digits.parse::<usize>() {
                    match args.get(n) {
                        Some(a) => out.push_str(a),
                        // 缺参数：**原样保留占位符**，别让半句话看起来是完整的。
                        None => {
                            out.push('{');
                            out.push_str(&digits);
                            out.push('}');
                        }
                    }
                    i = j + 1;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// 一句模板里的占位符编号（去重、升序）。`{0}` `{1}` 这样用。
///
/// 只认 `{数字}`：`{}` / `{name}` / 落单的 `}` 都算**格式错误**，由
/// [`stray_format_char`] 报出来。
pub fn placeholders(value: &str) -> Vec<usize> {
    let chars: Vec<char> = value.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '{' {
            let mut j = i + 1;
            let mut digits = String::new();
            while j < chars.len() && chars[j].is_ascii_digit() {
                digits.push(chars[j]);
                j += 1;
            }
            if !digits.is_empty() && j < chars.len() && chars[j] == '}' {
                if let Ok(n) = digits.parse::<usize>() {
                    if !out.contains(&n) {
                        out.push(n);
                    }
                }
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    out.sort_unstable();
    out
}

/// 值里第一个"格式错误"的字符（没有就 `None`）。
///
/// 判两类翻译事故：
///
/// - **花括号写坏了**：`{` 后面不是"数字 + `}`"（译者在句子里手打了一个 `{`），
///   或者出现落单的 `}`。合法的 `{0}` 不算——那是**我们的**占位符语法；
/// - **printf 残留**：`%s` / `%d` / `%1$s`（从 C 代码或旧文案抄过来）。
///   孤立的一个 `%` 不算（"余量 5%"是正常文本）。
pub fn stray_format_char(value: &str) -> Option<char> {
    if let Some(ch) = value.chars().find(|c| SUSPICIOUS_CHARS.contains(c)) {
        return Some(ch);
    }
    let chars: Vec<char> = value.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '{' => {
                let mut j = i + 1;
                let mut digits = 0;
                while j < chars.len() && chars[j].is_ascii_digit() {
                    digits += 1;
                    j += 1;
                }
                if digits == 0 || j >= chars.len() || chars[j] != '}' {
                    return Some('{');
                }
                i = j + 1;
            }
            '}' => return Some('}'),
            '%' => {
                if chars
                    .get(i + 1)
                    .is_some_and(|n| n.is_ascii_alphanumeric())
                {
                    return Some('%');
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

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
            if let Some(ch) = stray_format_char(v) {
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
///
/// 三种情况：
/// - 内置语言（zh-CN / en-US）：用对应内置包打底，外部同名文件覆盖词句；
/// - 外部新语言（非内置 tag，但有外部文件）：借内置中文打底（缺键补中文），
///   `tag` 仍是请求的新代码，`name` 取文件头 `language-name`；
/// - 既没内置也没外部文件：退回默认语言并如实报告 `fell_back`。
pub fn load(requested: &str, external: Option<&str>) -> (LangPack, LoadReport) {
    let has_builtin = builtin_text(requested).is_some();
    let has_external = external.is_some();
    let resolved = if has_builtin {
        requested.to_string()
    } else if has_external && valid_tag(requested) {
        requested.to_string()
    } else {
        FALLBACK_TAG.to_string()
    };

    let mut issues = Vec::new();
    let mut entries = HashMap::new();

    let base_tag = if has_builtin { resolved.as_str() } else { FALLBACK_TAG };
    if let Some(base) = builtin_text(base_tag) {
        let (m, mut iss) = parse(base);
        entries.extend(m);
        issues.append(&mut iss);
    }

    let external_used = external.is_some();
    let mut meta = LangMeta::default();
    if let Some(text) = external {
        meta = parse_meta(text);
        let (m, mut iss) = parse(text);
        // extend 覆盖同名键：外部优先。
        entries.extend(m);
        // 外部文件的行号才对我们有用（内置包不会坏），但两类都留着便于排查。
        issues.append(&mut iss);
    }

    let name = if has_builtin {
        native_name(&resolved)
            .unwrap_or(resolved.as_str())
            .to_string()
    } else {
        meta.name
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| resolved.clone())
    };

    let report = LoadReport {
        requested: requested.to_string(),
        resolved: resolved.clone(),
        fell_back: resolved != requested,
        external_used,
        entries: entries.len(),
        issues,
    };

    (
        LangPack {
            tag: resolved,
            name,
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
    /// 文本页的「查找…」：查的是**文本内容**，不是文件名。
    ///
    /// 同一条命令（`FindName`）在两页查的不是一种东西，所以菜单文案要跟着页走
    /// （见 `CommandId::name_key_on`）。文件夹页仍叫「查找文件名…」。
    pub const CMD_FIND: &str = "cmd.find";
    /// 文本页那一条「查找」：**查的是文本内容**，不是文件名。
    ///
    /// 同一条命令（`FindName`）两页查的不是一种东西，文案按页分开——
    /// 文本页写「查找文本…」，文件夹页仍写「查找文件名…」。
    pub const CMD_FIND_TEXT: &str = "cmd.find_text";
    /// 文本页工具栏上那颗：打开**当前会话**的设置（不是全局选项窗）。
    pub const CMD_EDIT_SESSION: &str = "cmd.edit_session";
    pub const CMD_BACK_HOME: &str = "cmd.back_home";
    /// 视图菜单里那个"换一套视图"的项：主页时叫「会话页」，会话页时叫「主页」。
    ///
    /// 为什么不用一个固定名字（原来叫「会话树」）：它是**动作**不是状态。
    /// 叫「会话树」时用户不知道按下去是"显示树"还是"回树视图"；
    /// 而按钮上写的目的地永远没有歧义——这正是工具栏那颗「主页」按钮的做法。
    pub const CMD_GOTO_SESSION: &str = "cmd.goto_session";

    // 文件夹比较页的三组菜单（04-§5.2）：操作 / 编辑 / 搜索。
    // 这一批**全是占位**——文案先立住，接线时不再动语言文件。
    pub const CMD_COPY_TO_RIGHT: &str = "cmd.copy_to_right";
    pub const CMD_COPY_TO_LEFT: &str = "cmd.copy_to_left";
    pub const CMD_OVERWRITE_TO_RIGHT: &str = "cmd.overwrite_to_right";
    pub const CMD_OVERWRITE_TO_LEFT: &str = "cmd.overwrite_to_left";
    pub const CMD_CUT_ITEMS: &str = "cmd.cut_items";
    pub const CMD_COPY_ITEMS: &str = "cmd.copy_items";
    pub const CMD_PASTE_ITEMS: &str = "cmd.paste_items";
    pub const CMD_DELETE_ITEMS: &str = "cmd.delete_items";
    pub const CMD_EXPAND_ALL: &str = "cmd.expand_all";
    pub const CMD_COLLAPSE_ALL: &str = "cmd.collapse_all";
    pub const CMD_REFRESH_TREE: &str = "cmd.refresh_tree";
    pub const CMD_NEXT_DIFFERENCE: &str = "cmd.next_difference";
    pub const CMD_PREV_DIFFERENCE: &str = "cmd.prev_difference";
    pub const CMD_FIND_NAME: &str = "cmd.find_name";
    pub const CMD_FIND_NEXT: &str = "cmd.find_next";
    pub const CMD_FIND_PREV: &str = "cmd.find_prev";
    pub const CMD_TOGGLE_TOOLBAR: &str = "cmd.toggle_toolbar";
    pub const CMD_FILTER_ALL: &str = "cmd.filter_all";
    pub const CMD_FILTER_DIFF: &str = "cmd.filter_diff";
    pub const CMD_FILTER_SAME: &str = "cmd.filter_same";
    /// 「差别▾」下拉第一项。**不复用** `cmd.filter_diff`：那是工具栏按钮的短词
    /// （「差别」），下拉里要说全「显示差异项」（04-§6.2）。
    pub const CMD_FILTER_DIFF_FULL: &str = "cmd.filter_diff_full";
    pub const CMD_FILTER_UNIQUE: &str = "cmd.filter_unique";
    pub const CMD_FILTER_LEFT_ONLY: &str = "cmd.filter_left_only";
    pub const CMD_FILTER_RIGHT_ONLY: &str = "cmd.filter_right_only";
    pub const CMD_FILTER_DIFF_NON_UNIQUE: &str = "cmd.filter_diff_non_unique";
    pub const CMD_FILTER_LEFT_NEWER: &str = "cmd.filter_left_newer";
    pub const CMD_FILTER_RIGHT_NEWER: &str = "cmd.filter_right_newer";
    pub const CMD_FILTER_LEFT_NEWER_OR_ONLY: &str = "cmd.filter_left_newer_or_only";
    pub const CMD_FILTER_RIGHT_NEWER_OR_ONLY: &str = "cmd.filter_right_newer_or_only";
    pub const CMD_SWAP_SIDES: &str = "cmd.swap_sides";
    pub const CMD_REGISTER_SHELL_MENU: &str = "cmd.register_shell_menu";
    pub const CMD_UNREGISTER_SHELL_MENU: &str = "cmd.unregister_shell_menu";
    pub const CMD_OPEN_FOLDER_DEFAULTS: &str = "cmd.open_folder_defaults";
    pub const CMD_OPEN_TEXT_DEFAULTS: &str = "cmd.open_text_defaults";
    pub const CMD_CHECK_UPDATE: &str = "cmd.check_update";
    pub const CMD_RENAME_ITEM: &str = "cmd.rename_item";
    /// 工具栏「会话树▾」的按钮文字。**不复用** `cmd.open_session`：
    /// 菜单里那一项叫「打开会话...」（带省略号，因为它会弹列表），
    /// 工具栏按钮是"回会话树"，两个词说的是两件事。
    /// 工具栏其它四处的短文案。
    ///
    /// **不复用 `cmd.*`**：菜单里那些叫「返回主界面」「展开全部」「选项…」，
    /// 而工具栏一格只有 40 多像素宽（定稿要求 15 个按钮在 1024 屏上排开），
    /// 长名字会被裁字。两个场合说的是同一件事，但排版约束不同——
    /// 共用一条文案就等于让菜单的字数决定工具栏排不排得下。
    pub const TOOL_HOME: &str = "tool.home";
    /// 两页工具栏上的「编辑会话」：**不带省略号**。
    ///
    /// 菜单里那条叫「编辑会话…」（省略号 = 会弹窗，Windows 菜单的惯例），
    /// 但按钮上那颗省略号跟着一个齿轮图标显得像"还有下文"，而且按钮本来就
    /// 短、省略号只会挤掉字。同一条命令、两个场合两个写法
    /// （与 `tool.expand` / `tool.collapse` 同一条理由：按钮另立短词）。
    pub const TOOL_EDIT_SESSION: &str = "tool.edit_session";
    /// 文本页工具栏上的「查找」：**不带省略号**（同 `tool.edit_session` 那条规矩）。
    pub const TOOL_FIND: &str = "tool.find";
    pub const TOOL_EXPAND: &str = "tool.expand";
    pub const TOOL_COLLAPSE: &str = "tool.collapse";

    // 表格右键菜单（04-§5.2.1）：三族比较入口 + 选择族 + 复制族 + 树操作 + 资源管理器。
    // 与 `cmd.*` 分开：这些项**不是命令**（是占位菜单项），接线时才变成命令。
    pub const CTX_TEXT_COMPARE: &str = "ctx.text_compare";
    pub const CTX_EXACT_COMPARE: &str = "ctx.exact_compare";
    pub const CTX_NEW_FOLDER_SESSION: &str = "ctx.new_folder_session";
    pub const CTX_WITH_OTHER: &str = "ctx.with_other";
    pub const CTX_SET_TEXT_LEFT: &str = "ctx.set_text_left";
    pub const CTX_SET_EXACT_FIRST: &str = "ctx.set_exact_first";
    pub const CTX_SET_FOLDER_LEFT: &str = "ctx.set_folder_left";
    pub const CTX_SELECT_NEWER: &str = "ctx.select_newer";
    pub const CTX_SELECT_UNIQUE: &str = "ctx.select_unique";
    pub const CTX_SELECT_ALL: &str = "ctx.select_all";
    /// 文件名行内编辑的文本右键菜单：全选（主名）/ 全选-含扩展名（仅文件出现）。
    pub const CTX_TEXT_SELECT_ALL: &str = "ctx.text.select_all";
    pub const CTX_TEXT_SELECT_ALL_EXT: &str = "ctx.text.select_all_ext";
    pub const CTX_COPY_UNIQUE_RIGHT: &str = "ctx.copy_unique_right";
    pub const CTX_COPY_UNIQUE_LEFT: &str = "ctx.copy_unique_left";
    pub const CTX_COPY_NEWER_RIGHT: &str = "ctx.copy_newer_right";
    pub const CTX_COPY_NEWER_LEFT: &str = "ctx.copy_newer_left";
    pub const CTX_EXPAND_THIS: &str = "ctx.expand_this";
    pub const CTX_COLLAPSE_THIS: &str = "ctx.collapse_this";
    /// 右键「复制名字」：把点中行那一侧的文件/目录名写进系统剪贴板。
    pub const CTX_COPY_NAME: &str = "ctx.copy_name";
    pub const CTX_EXPLORER: &str = "ctx.explorer";
    pub const CTX_EXPLORER_MENU: &str = "ctx.explorer_menu";
    /// 第三族第二项：标题里带左侧目录名，所以是「键 + 参数」。
    pub const CTX_PAIR_WITH_FOLDER: &str = "ctx.pair_with_folder";
    /// 「选为文件夹比较左侧」的回执。
    pub const LOG_CTX_FOLDER_LEFT: &str = "log.ctx.folder_left";
    /// 右键「复制名字」回执（成功/系统剪贴板被占用）。
    pub const LOG_CTX_COPY_NAME: &str = "log.ctx.copy_name";
    pub const LOG_CTX_COPY_NAME_FAILED: &str = "log.ctx.copy_name_failed";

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
    /// 固定附加键位（不可改）的标签：选项窗快捷键表里跟在附加键位框后面。
    pub const OPT_KEYS_FIXED: &str = "opt.keys.fixed";
    /// 快捷键页的分组标题与说明（按站分组：应用级 / 两个比较页）。
    pub const OPT_KEYS_GROUP_APP: &str = "opt.keys.group_app";
    pub const OPT_KEYS_GROUP_FOLDER: &str = "opt.keys.group_folder";
    pub const OPT_KEYS_GROUP_TEXT: &str = "opt.keys.group_text";
    pub const OPT_KEYS_NOTE_FOLDER: &str = "opt.keys.note_folder";
    pub const OPT_KEYS_NOTE_TEXT: &str = "opt.keys.note_text";
    pub const OPT_APPLY: &str = "opt.apply";
    pub const OPT_REVERT: &str = "opt.revert";
    pub const OPT_CLOSE: &str = "opt.close";
    pub const OPT_CHANGED: &str = "opt.changed";
    pub const OPT_UNCHANGED: &str = "opt.unchanged";
    pub const OPT_ILLEGAL: &str = "opt.illegal";
    /// 文本类控件在 M1 不提供编辑（输入框留到 M6），界面要如实说明。
    pub const OPT_M6_ONLY: &str = "opt.m6_only";

    // 选项窗口的页（原「外观」拆成「字体字号」「颜色主题」）。页是呈现，但页名要走键表。
    pub const PAGE_COMMON: &str = "page.common";
    pub const PAGE_FONTS: &str = "page.fonts";
    pub const PAGE_THEME: &str = "page.theme";
    pub const PAGE_SESSION: &str = "page.session";
    /// 颜色主题页角色表下方的开关：点「应用」时未保存的主题自动保存。
    pub const OPT_UI_THEME_AUTOSAVE: &str = "opt.ui.theme_autosave_on_apply";

    // 颜色主题页（选项窗里的主题颜色编辑器）
    pub const THEME_ADD: &str = "theme.add";
    pub const THEME_DELETE: &str = "theme.delete";
    pub const THEME_SAVE_COLORS: &str = "theme.save_colors";
    pub const THEME_CURRENT_LABEL: &str = "theme.current_label";
    pub const THEME_LIST_NOTE: &str = "theme.list_note";
    pub const THEME_ROLES_NOTE: &str = "theme.roles_note";
    pub const THEME_NAME_INVALID: &str = "theme.name_invalid";
    pub const THEME_ONLY_CUSTOM_DELETABLE: &str = "theme.only_custom_deletable";
    pub const THEME_COLORS_SAVED: &str = "theme.colors_saved";
    pub const THEME_UNSAVED: &str = "theme.unsaved";
    pub const THEME_DISCARDED: &str = "theme.discarded";

    // 会话页：会话日志保留策略（选项窗「会话」页）。
    pub const OPT_SESSION_KEEP_DAYS: &str = "opt.log.session_keep_days";
    pub const OPT_SESSION_KEEP_COUNT: &str = "opt.log.session_keep_count";
    pub const PAGE_FOLDER: &str = "page.folder";
    pub const PAGE_TEXT: &str = "page.text";
    pub const PAGE_KEYS: &str = "page.keys";
    /// 右键菜单文案（由应用按当前语言写给 shell 扩展 DLL 读）。
    /// 前缀与后缀拆开：左侧名字夹在中间；文案里不允许大括号占位符（G-11）。
    pub const SHELL_MENU_SET_LEFT: &str = "shell.menu.set_left";
    pub const SHELL_MENU_WITH_PREFIX: &str = "shell.menu.with_prefix";
    pub const SHELL_MENU_WITH_FILE_TEXT: &str = "shell.menu.with_file_text";
    pub const SHELL_MENU_WITH_FILE_EXACT: &str = "shell.menu.with_file_exact";
    pub const SHELL_MENU_WITH_DIR: &str = "shell.menu.with_dir";
    pub const SHELL_MENU_COMPARE_FILES_TEXT: &str = "shell.menu.compare_files_text";
    pub const SHELL_MENU_COMPARE_FILES_EXACT: &str = "shell.menu.compare_files_exact";
    pub const SHELL_MENU_COMPARE_FOLDERS: &str = "shell.menu.compare_folders";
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
    /// 交换左右路径（工具栏 / 地址栏 ⇄ / Ctrl+Shift+X）。
    pub const LOG_OP_SWAP: &str = "log.op.swap";
    /// 「忽略空白」切换后的那一句。
    ///
    /// 为什么要留这一句：这颗开关改的是**判定**（空格与 TAB 算不算不同），
    /// 而引擎接上之前页面看不出任何变化——不给一句话，用户会以为没点上。
    pub const LOG_IGNORE_WS_ON: &str = "log.ignore_ws.on";
    pub const LOG_IGNORE_WS_OFF: &str = "log.ignore_ws.off";
    pub const PAGE_MANAGE: &str = "page.manage";
    // ---- 配置管理页（导入 / 导出 / 恢复全部默认）----
    pub const OPT_MANAGE_IMPORT: &str = "opt.manage.import";
    pub const OPT_NOTE_MANAGE_IMPORT: &str = "opt.note.manage_import";
    pub const OPT_MANAGE_IMPORT_BTN: &str = "opt.manage.import_btn";
    pub const OPT_MANAGE_EXPORT: &str = "opt.manage.export";
    pub const OPT_NOTE_MANAGE_EXPORT: &str = "opt.note.manage_export";
    pub const OPT_MANAGE_EXPORT_BTN: &str = "opt.manage.export_btn";
    pub const OPT_MANAGE_RESET_ALL: &str = "opt.manage.reset_all";
    pub const OPT_NOTE_MANAGE_RESET_ALL: &str = "opt.note.manage_reset_all";
    pub const OPT_MANAGE_RESET_BTN: &str = "opt.manage.reset_btn";
    pub const OPT_MANAGE_IMPORT_OK: &str = "opt.manage.import_ok";
    pub const OPT_MANAGE_IMPORT_FAILED: &str = "opt.manage.import_failed";
    pub const OPT_MANAGE_EXPORT_OK: &str = "opt.manage.export_ok";
    pub const OPT_MANAGE_EXPORT_FAILED: &str = "opt.manage.export_failed";
    // ---- 常用页 · 语言包（与 ui.language 下拉放一起）----
    pub const OPT_LANG_PACK_LABEL: &str = "opt.lang_pack.label";
    pub const OPT_LANG_PACK_NOTE: &str = "opt.lang_pack.note";
    pub const OPT_LANG_PACK_EXPORT_BTN: &str = "opt.lang_pack.export_btn";
    pub const OPT_LANG_PACK_IMPORT_BTN: &str = "opt.lang_pack.import_btn";
    pub const OPT_LANG_PACK_EXPORT_OK: &str = "opt.lang_pack.export_ok";
    pub const OPT_LANG_PACK_EXPORT_FAILED: &str = "opt.lang_pack.export_failed";
    pub const OPT_LANG_PACK_IMPORT_OK: &str = "opt.lang_pack.import_ok";
    pub const OPT_LANG_PACK_IMPORT_OK_CURRENT: &str = "opt.lang_pack.import_ok_current";
    pub const OPT_LANG_PACK_IMPORT_FAILED: &str = "opt.lang_pack.import_failed";
    pub const OPT_LANG_PACK_MISSING_TAG: &str = "opt.lang_pack.missing_tag";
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
    // 同步类（复制到对侧）的提示。**正文是键名，句子在语言包里**；
    // 数量 / 路径 / 覆盖方式一律进 note，不拼进句子。
    pub const PROMPT_COPY_TITLE: &str = "prompt.copy.title";
    pub const PROMPT_COPY_BODY: &str = "prompt.copy.body";
    pub const PROMPT_COPY_NOTHING_TITLE: &str = "prompt.copy.nothing.title";
    pub const PROMPT_COPY_NOTHING_BODY: &str = "prompt.copy.nothing.body";
    pub const PROMPT_COPY_NO_SELECTION_TITLE: &str = "prompt.copy.no_selection.title";
    pub const PROMPT_COPY_NO_SELECTION_BODY: &str = "prompt.copy.no_selection.body";
    /// 对齐类（删除 / 剪切 / 复制）按当前视图解析后没有可操作文件时的提示。
    pub const PROMPT_ALIGN_NO_FILES_TITLE: &str = "prompt.align.no_files.title";
    pub const PROMPT_ALIGN_NO_FILES_BODY: &str = "prompt.align.no_files.body";
    pub const PROMPT_COPY_BLOCKED_TITLE: &str = "prompt.copy.blocked.title";
    pub const PROMPT_COPY_BLOCKED_BODY: &str = "prompt.copy.blocked.body";
    pub const PROMPT_COPY_PRERELEASE_TITLE: &str = "prompt.copy.prerelease.title";
    pub const PROMPT_COPY_PRERELEASE_BODY: &str = "prompt.copy.prerelease.body";
    pub const PROMPT_COPY_ROLLBACK_TITLE: &str = "prompt.copy.rollback.title";
    pub const PROMPT_COPY_ROLLBACK_BODY: &str = "prompt.copy.rollback.body";
    pub const PROMPT_NO_TARGET_TITLE: &str = "prompt.no_target.title";
    pub const PROMPT_NO_TARGET_BODY: &str = "prompt.no_target.body";
    pub const PROMPT_CONFIG_FAILED_TITLE: &str = "prompt.config_failed.title";
    pub const PROMPT_CONFIG_FAILED_BODY: &str = "prompt.config_failed.body";
    /// 地址栏回车时路径用不了（弹窗标题；正文复用 `cmp.problem.*`）。
    pub const PROMPT_BAD_PATH_TITLE: &str = "prompt.bad_path.title";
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
    /// 表格列头。三列左右各一份，文案共用一条。
    pub const TABLE_COL_NAME: &str = "table.col.name";
    pub const TABLE_COL_SIZE: &str = "table.col.size";
    pub const TABLE_COL_TIME: &str = "table.col.time";
    /// 相对时间（日期格式选 relative 时主表「已修改」列用；{0}=数量）。
    pub const TIME_REL_FUTURE: &str = "time.rel.future";
    pub const TIME_REL_JUST_NOW: &str = "time.rel.just_now";
    pub const TIME_REL_MINUTES: &str = "time.rel.minutes";
    pub const TIME_REL_HOURS: &str = "time.rel.hours";
    pub const TIME_REL_DAYS: &str = "time.rel.days";
    pub const CMP_PROBLEM_WANT_DIR: &str = "cmp.problem.want_dir";
    /// 文本比较选了一个不像文本的文件（只提示，不拦）。
    pub const CMP_PROBLEM_NOT_TEXT: &str = "cmp.problem.not_text";
    pub const CMP_PROBLEM_WANT_FILE: &str = "cmp.problem.want_file";
    /// 文本比较一侧文件超过单侧上限（128 MB）：直接拒绝比较（不读盘、不建文本页）。
    pub const CMP_PROBLEM_TOO_LARGE: &str = "cmp.problem.too_large";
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
    /// 主页状态栏中段：`已激活会话数：3`（冒号跟着标签走，换语序不散架）。
    pub const STATUS_ACTIVE_SESSIONS: &str = "status.active_sessions";
    /// 比较页中段：选中情况的三个前缀（侧别由「本侧」决定）。
    pub const STATUS_SEL_LEFT: &str = "status.sel.left";
    pub const STATUS_SEL_RIGHT: &str = "status.sel.right";
    pub const STATUS_SEL_FILES: &str = "status.sel.files";
    pub const STATUS_SEL_SIZE: &str = "status.sel.size";
    /// 比较页右格：`左侧磁盘可用空间`。
    pub const STATUS_DISK_LEFT: &str = "status.disk.left";
    pub const STATUS_DISK_RIGHT: &str = "status.disk.right";
    pub const STATUS_SESSIONS: &str = "status.sessions";
    /// 状态栏左格：还没有选中任何条目（M2 还没有文件列表）。
    pub const STATUS_NO_SELECTION: &str = "status.no_selection";
    /// 状态栏右格：剩余空间后面那个"可用"。
    pub const STATUS_AVAILABLE: &str = "status.available";

    // 状态栏中段：命中计数（04-§13.1）。**标签与数字分开渲染**，
    // 键值里不放变量——放了就没法换语序。
    /// `共`（后面接数字与 `status.items`）。
    pub const STATUS_TOTAL: &str = "status.total";
    /// 计数单位：`项`。
    pub const STATUS_ITEMS: &str = "status.items";
    pub const STATUS_SAME: &str = "status.same";
    pub const STATUS_DIFF: &str = "status.diff";
    pub const STATUS_UNIQUE: &str = "status.unique";
    pub const STATUS_SPECIAL: &str = "status.special";
    /// 被过滤规则挡掉的条目数（状态栏，只在 > 0 时出现）。
    pub const STATUS_EXCLUDED: &str = "status.excluded";
    pub const STATUS_LEFT: &str = "status.left";
    pub const STATUS_RIGHT: &str = "status.right";

    // 扫描进行中（段 6）。**没有总数**：目录边扫边发现，扫完才知道一共多少，
    // 所以只说"已经做了多少"，不做百分比。
    pub const STATUS_SCANNING: &str = "status.scanning";
    pub const STATUS_DIRS_UNIT: &str = "status.dirs_unit";
    pub const STATUS_ENTRIES_UNIT: &str = "status.entries_unit";
    pub const STATUS_CANCEL_SCAN: &str = "status.cancel_scan";
    /// 投影进行中：树已经建好，正在把它灌进视图。
    pub const STATUS_FILLING: &str = "status.filling";

    // 视图过滤器（04-§6.4）。工具栏那三个是**一组单选**，勾选态即视图状态。
    pub const CMP_FILTER_ALL: &str = "cmp.filter.all";
    pub const CMP_FILTER_DIFF: &str = "cmp.filter.diff";
    pub const CMP_FILTER_SAME: &str = "cmp.filter.same";
    /// 会话页里那两条新建入口用的是命令名，复用 `cmd.*`，不另起一份。
    pub const CMD_NEW_FOLDER_COMPARE: &str = "cmd.new_folder_compare";
    pub const CMD_NEW_TEXT_COMPARE: &str = "cmd.new_text_compare";
    /// 关于。
    pub const ABOUT_TITLE: &str = "about.title";
    pub const ABOUT_BODY: &str = "about.body";
    /// 关于页整页自绘（2026-12-21）：定案去掉「官方网站」，下载地址指向 GitHub Releases，
    /// 作者邮箱不公开。
    pub const ABOUT_TAGLINE: &str = "about.tagline";
    pub const ABOUT_VERSION: &str = "about.version";
    pub const ABOUT_BUILD: &str = "about.build";
    pub const ABOUT_META: &str = "about.meta";
    pub const ABOUT_HELP: &str = "about.help";
    pub const ABOUT_TECH: &str = "about.tech";
    pub const ABOUT_LICENSE: &str = "about.license";
    pub const ABOUT_THIRD_PARTY: &str = "about.third_party";
    pub const ABOUT_HOMEPAGE: &str = "about.homepage";
    pub const ABOUT_DOWNLOAD: &str = "about.download";
    pub const ABOUT_SUPPORT_TITLE: &str = "about.support_title";
    pub const ABOUT_SUPPORT_NOTE: &str = "about.support_note";
    pub const ABOUT_WECHAT: &str = "about.wechat";
    pub const ABOUT_ALIPAY: &str = "about.alipay";
    pub const ABOUT_QQ_TITLE: &str = "about.qq_title";
    pub const ABOUT_QQ_COPY: &str = "about.qq_copy";
    pub const ABOUT_QQ_COPIED: &str = "about.qq_copied";
    pub const ABOUT_FILE_MISSING: &str = "about.file_missing";
    pub const ABOUT_OPEN_FAILED: &str = "about.open_failed";
    pub const ABOUT_LICENSE_NOTE: &str = "about.license_note";

    pub const ICONS_TITLE: &str = "icons.title";
    pub const DROP_HINT: &str = "drop.hint";
    pub const DROP_LABEL: &str = "drop.label";
    pub const LOG_ALT: &str = "log.alt";
    pub const LOG_FAILED: &str = "log.failed";
    /// 导航与查找的三种回执。**不带名字**（本项目文案不放占位符）——
    /// 跳到哪一行，表格里已经选中并滚到视野了，日志只需要说"发生了什么"。
    /// 「下一个差异」找不到任何差异行。**以前叫 `LOG_NAV_SPECIAL_NONE`**，
    /// 因为那时只巡特别差异；取数扩到全部差异行后，措辞也要跟着改。
    pub const LOG_NAV_DIFF_NONE: &str = "log.nav.diff_none";
    pub const LOG_NAV_WRAP: &str = "log.nav.wrap";
    pub const LOG_FIND_NONE: &str = "log.find.none";
    /// 查找框里的灰字提示。
    pub const FIND_PLACEHOLDER: &str = "ui.find.placeholder";
    /// 文本页查找框的占位：「查找文本」。
    pub const FIND_PLACEHOLDER_TEXT: &str = "ui.find.placeholder_text";
    /// 查找条上的三颗文字按钮。左边的**叉**不是文案：它是自绘的两条斜线
    /// （`paint::cross`），换语言时不变样，也不会和键盘上的 `Esc` 混成两件事。
    pub const FIND_RUN: &str = "ui.find.run";
    pub const FIND_NEXT: &str = "ui.find.next";
    pub const FIND_PREV: &str = "ui.find.prev";
    /// 查找条最右边那句「找到目标：3 / 12」（`{0}` = 第几个，`{1}` = 共几个）。
    ///
    /// 语序在模板里，调用方只递两个数字：中文是"3 / 12"、英文可以写成
    /// "3 of 12"，两边都不用改代码（i18n 的 `{n}` 机制）。
    pub const FIND_HITS: &str = "ui.find.hits";
    /// 流式页的查找结果：`已找到 N 处（截至第 X 行）`。
    /// 不报"共 M 处"——大文件没有全量 IR，那个数是假的（计划 §15.7 S-2）。
    pub const FIND_SCANNED: &str = "ui.find.scanned";
    /// 扫描进度浮层里的两个计数标签（数字按"标签 + 值"分开摆，不进文案）。
    pub const SCAN_DIRS: &str = "ui.scan.dirs";
    pub const SCAN_ENTRIES: &str = "ui.scan.entries";
    /// 预扫还没出结果时的提示（这本子集里没有"总量"，进度条也就没有分母）。
    pub const SCAN_COUNTING: &str = "ui.scan.counting";
    /// 「已扫描」：后面跟"12.4 GB / 39.0 GB"（数字不翻译，由界面拼）。
    pub const SCAN_DONE: &str = "ui.scan.done";
    /// 「共」：后面跟"5612 个文件"。
    pub const SCAN_TOTAL: &str = "ui.scan.total";
    pub const SCAN_FILES: &str = "ui.scan.files";
    /// 扫描进度里的单位「个文件」（条目里含目录，界面只报文件）。
    pub const SCAN_FILES_UNIT: &str = "ui.scan.files_unit";
    /// 「正在比较」：后面跟当前文件。
    pub const SCAN_CURRENT: &str = "ui.scan.current";
    /// 地址栏 MRU 下拉：一条都没有时的提示。
    pub const ADDR_MRU_EMPTY: &str = "ui.addr.mru_empty";
    /// 「正在扫描第」——**序数词并进主句**，不单列一条键：
    /// 英文里"第"没有对应词，单列就只能写空串，而空文案审计不允许。
    pub const SCAN_SCANNING_ORDINAL: &str = "ui.scan.scanning_ordinal";
    /// 刷新回执。数字在状态栏的计数里，日志只写"发生了什么"。
    pub const LOG_OP_REFRESH: &str = "log.op.refresh";
    /// 刷新报告的三个**标签**（数字由界面拼在后面，不进文案）。
    ///
    /// 为什么不写成一句带占位符的整句：本项目文案里有硬约定"不放 `{n}`"。
    /// 拆成"标签 + 数"以后，数字本身不需要翻译，译者也不必猜句子里数字该插哪。
    pub const LOG_REFRESH_SAME: &str = "log.refresh.same";
    pub const LOG_REFRESH_DIFF: &str = "log.refresh.diff";
    pub const LOG_REFRESH_SUSPECT: &str = "log.refresh.suspect";
    /// 「已恢复 X 个展开目录、Y 项选中」的三段：主句 + 两个量词。
    pub const LOG_REFRESH_RESTORED: &str = "log.refresh.restored";
    pub const LOG_REFRESH_DIRS: &str = "log.refresh.dirs";
    pub const LOG_REFRESH_SELECTED: &str = "log.refresh.selected";
    /// 算法选择回执：六条整句（侧 × 模式）。
    ///
    /// 为什么不做「已选择 + 侧 + 模式」拼接：英文接出来是 `Selectedleftnewer`,
    /// 加空格中文又变成「已选择 左侧 较新项」。整句各一条，两种语言都读得顺。
    pub const LOG_SEL_LEFT_NEWER: &str = "log.sel.left.newer";
    pub const LOG_SEL_LEFT_UNIQUE: &str = "log.sel.left.unique";
    pub const LOG_SEL_LEFT_ALL: &str = "log.sel.left.all";
    pub const LOG_SEL_RIGHT_NEWER: &str = "log.sel.right.newer";
    pub const LOG_SEL_RIGHT_UNIQUE: &str = "log.sel.right.unique";
    pub const LOG_SEL_RIGHT_ALL: &str = "log.sel.right.all";
    /// 回执里的量词（「2 项」的「项」）。
    /// 同步类回执：**整句各一条**（侧 × 结果）。与上面六条同一个理由——
    /// 「复制到」+ 侧 + 「：」在英文里接不顺。
    pub const LOG_COPY_DONE_LEFT: &str = "log.copy.done.left";
    pub const LOG_COPY_DONE_RIGHT: &str = "log.copy.done.right";
    pub const LOG_COPY_CANCELLED_LEFT: &str = "log.copy.cancelled.left";
    pub const LOG_COPY_CANCELLED_RIGHT: &str = "log.copy.cancelled.right";
    pub const LOG_COPY_FAILED_LEFT: &str = "log.copy.failed.left";
    pub const LOG_COPY_FAILED_RIGHT: &str = "log.copy.failed.right";
    pub const LOG_COPY_NOTHING_LEFT: &str = "log.copy.nothing.left";
    pub const LOG_COPY_NOTHING_RIGHT: &str = "log.copy.nothing.right";
    /// 不分侧的那几句。
    pub const LOG_COPY_BUSY: &str = "log.copy.busy";
    pub const LOG_COPY_NO_SELECTION: &str = "log.copy.no_selection";
    pub const LOG_COPY_PLANNING: &str = "log.copy.planning";
    pub const LOG_COPY_PRERELEASE: &str = "log.copy.prerelease";
    pub const LOG_COPY_BLOCKED: &str = "log.copy.blocked";
    /// 复制进度浮层的标题（后面跟百分比）。
    pub const UI_COPY_RUNNING: &str = "ui.copy.running";
    /// 复制对话框：一个面板三种状态（确认 / 执行 / 结果），**不再两个零碎提示**。
    pub const DLG_COPY_TITLE_CONFIRM: &str = "dialog.copy.title.confirm";
    pub const DLG_COPY_TITLE_RUNNING: &str = "dialog.copy.title.running";
    pub const DLG_COPY_TITLE_DONE: &str = "dialog.copy.title.done";
    pub const DLG_COPY_TITLE_CANCELLED: &str = "dialog.copy.title.cancelled";
    pub const DLG_COPY_TITLE_FAILED: &str = "dialog.copy.title.failed";
    pub const DLG_COPY_TITLE_BLOCKED: &str = "dialog.copy.title.blocked";
    /// 结果段那个复选框：以后顺利完成时不再提示。
    pub const DLG_HIDE_RESULTS: &str = "dlg.hide_results";
    pub const DLG_COPY_BODY_CONFIRM: &str = "dialog.copy.body.confirm";
    pub const DLG_COPY_BODY_RUNNING: &str = "dialog.copy.body.running";
    /// 「先删除目标侧旧文件以腾出空间（放弃回滚保护）」——复选框。
    pub const DLG_COPY_PRERELEASE: &str = "dialog.copy.prerelease";
    pub const DLG_COPY_PRERELEASE_WARN: &str = "dialog.copy.prerelease.warn";
    pub const DLG_COPY_CLOSE: &str = "dialog.copy.close";
    /// 进度块的三行文案。**用通用词，不带"复制"**——
    /// 这块是公共件，粘贴 / 删除 / 重命名都要用（旧栈在这里踩过耦合的坑）。
    pub const PROGRESS_BYTES: &str = "progress.bytes";
    pub const PROGRESS_FILES: &str = "progress.files";
    pub const PROGRESS_CURRENT: &str = "progress.current";
    /// 进度窗的取消按钮（与提示框的"取消"同词，但语义是"停这次操作"）。
    pub const PROGRESS_CANCEL: &str = "progress.cancel";
    pub const DLG_COPY_NOTHING: &str = "dialog.copy.nothing";

    // ---------------------------------------------------------------- 精确比较
    // 6×4 的表（表头 + 比较对象 + 四行方式）。表头四列、行标签两处，
    // **算法名不翻译**（CRC32 / MD5 / SHA256 是算法名），只有「二进制比较」是文案。
    pub const EXACT_TITLE: &str = "exact.title";
    pub const EXACT_COL_MODE: &str = "exact.col.mode";
    pub const EXACT_COL_RESULT: &str = "exact.col.result";
    pub const EXACT_COL_FILE1: &str = "exact.col.file1";
    pub const EXACT_COL_FILE2: &str = "exact.col.file2";
    pub const EXACT_ROW_SUBJECT: &str = "exact.row.subject";
    pub const EXACT_ROW_BINARY: &str = "exact.row.binary";
    pub const EXACT_RESULT_SAME: &str = "exact.result.same";
    pub const EXACT_RESULT_DIFF: &str = "exact.result.diff";
    pub const EXACT_RESULT_FAILED: &str = "exact.result.failed";
    pub const EXACT_RESULT_CANCELLED: &str = "exact.result.cancelled";
    /// 「正在计算第 {0} 个文件 {1}   {2}%」——{1} 是文件名（不翻译），{2} 是百分比。
    pub const EXACT_COMPUTING: &str = "exact.computing";
    pub const EXACT_COMPUTING_SHORT: &str = "exact.computing.short";
    pub const EXACT_BINARY_SAME: &str = "exact.binary.same";
    /// 「首差 @0x{0}，共 {1} 字节不同」——结果列太窄放不下，走表下那句摘要。
    pub const EXACT_BINARY_DIFF: &str = "exact.binary.diff";
    pub const EXACT_CLOSE: &str = "exact.close";
    pub const EXACT_EMPTY: &str = "exact.empty";
    /// 与"{0}"精确比较（右键第二族第二项，标题带第一项的文件名）。
    pub const CTX_EXACT_WITH: &str = "ctx.exact_with";
    pub const LOG_CTX_EXACT_FIRST: &str = "log.ctx.exact_first";
    /// 精确比较比出"不相同"之后，把那一对标成特别差异时的回执（04-§11.10）。
    pub const LOG_EXACT_MARKED_SPECIAL: &str = "log.exact.marked_special";
    /// 打不开文件：{0}（{1} 是系统给的原因）。**读不了不判差异，也不当成相同**。
    pub const ERR_EXACT_OPEN: &str = "err.exact.open";
    pub const ERR_EXACT_READ: &str = "err.exact.read";

    // ---------------------------------------------------------------- 对齐类
    // 日志：五条动作各一句（成功 / 取消 / 失败分开说，别让用户从一句里猜结局）。
    pub const LOG_ALIGN_CUT_READY: &str = "log.align.cut_ready";
    pub const LOG_ALIGN_COPY_READY: &str = "log.align.copy_ready";
    pub const LOG_ALIGN_CLIP_EMPTY: &str = "log.align.clip_empty";
    pub const LOG_ALIGN_NO_SELECTION: &str = "log.align.no_selection";
    pub const LOG_ALIGN_BUSY: &str = "log.align.busy";
    pub const LOG_ALIGN_PASTE_DONE: &str = "log.align.paste_done";
    pub const LOG_ALIGN_PASTE_CANCELLED: &str = "log.align.paste_cancelled";
    pub const LOG_ALIGN_PASTE_FAILED: &str = "log.align.paste_failed";
    pub const LOG_ALIGN_DELETE_DONE: &str = "log.align.delete_done";
    pub const LOG_ALIGN_DELETE_CANCELLED: &str = "log.align.delete_cancelled";
    pub const LOG_ALIGN_DELETE_FAILED: &str = "log.align.delete_failed";
    pub const LOG_ALIGN_RENAME_DONE: &str = "log.align.rename_done";
    pub const LOG_ALIGN_RENAME_FAILED: &str = "log.align.rename_failed";
    pub const LOG_ALIGN_RENAME_ONE: &str = "log.align.rename_one";
    /// 粘贴对话框。
    pub const DLG_PASTE_TITLE_CONFIRM: &str = "dialog.paste.title.confirm";
    pub const DLG_PASTE_TITLE_RUNNING: &str = "dialog.paste.title.running";
    pub const DLG_PASTE_TITLE_DONE: &str = "dialog.paste.title.done";
    pub const DLG_PASTE_TITLE_CANCELLED: &str = "dialog.paste.title.cancelled";
    pub const DLG_PASTE_TITLE_FAILED: &str = "dialog.paste.title.failed";
    pub const DLG_PASTE_TITLE_BLOCKED: &str = "dialog.paste.title.blocked";
    pub const DLG_PASTE_BODY_CONFIRM: &str = "dialog.paste.body.confirm";
    pub const DLG_PASTE_BODY_RUNNING: &str = "dialog.paste.body.running";
    pub const DLG_PASTE_MODE: &str = "dialog.paste.mode";
    pub const DLG_PASTE_NO_BACKUP: &str = "dialog.paste.no_backup";
    pub const DLG_PASTE_BLOCKED_HINT: &str = "dialog.paste.blocked_hint";
    pub const DLG_PASTE_LIST_TITLE: &str = "dialog.paste.list_title";
    pub const DLG_PASTE_NOTHING: &str = "dialog.paste.nothing";
    /// 「粘贴到：左侧 / sub」——落点必须写在确认框上（2026-11-08）。
    pub const DLG_PASTE_TARGET: &str = "dialog.paste.target";
    pub const DLG_PASTE_TARGET_MIRROR: &str = "dialog.paste.target.mirror";
    pub const DLG_PASTE_TARGET_ROOT: &str = "dialog.paste.target.root";
    /// 左右侧的**名词**（拼落点句用；整句侧别另有一批 `status.sel.*` / `log.sel.*`）。
    pub const SIDE_WORD_LEFT: &str = "common.side.left";
    pub const SIDE_WORD_RIGHT: &str = "common.side.right";
    /// 删除对话框。
    pub const DLG_DELETE_TITLE_CONFIRM: &str = "dialog.delete.title.confirm";
    pub const DLG_DELETE_TITLE_RUNNING: &str = "dialog.delete.title.running";
    pub const DLG_DELETE_TITLE_DONE: &str = "dialog.delete.title.done";
    pub const DLG_DELETE_TITLE_CANCELLED: &str = "dialog.delete.title.cancelled";
    pub const DLG_DELETE_TITLE_FAILED: &str = "dialog.delete.title.failed";
    pub const DLG_DELETE_TITLE_ASK: &str = "dialog.delete.title.ask";
    pub const DLG_DELETE_TITLE_PERMANENT: &str = "dialog.delete.title.permanent";
    pub const DLG_DELETE_BODY_PERMANENT: &str = "dialog.delete.body.permanent";
    pub const DLG_DELETE_BODY_FALLBACK: &str = "dialog.delete.body.fallback";
    pub const DLG_DELETE_BODY_CONFIRM: &str = "dialog.delete.body.confirm";
    pub const DLG_DELETE_BODY_ASK: &str = "dialog.delete.body.ask";
    pub const DLG_DELETE_LIST_TITLE: &str = "dialog.delete.list_title";
    /// 按钮：删除确认的两颗（与提示框的"是/否"不同，这里动作要写明白）。
    pub const DLG_DELETE_OK: &str = "dialog.delete.ok";
    pub const DLG_DELETE_FORCE: &str = "dialog.delete.force";

    // -------------------------------------------------- 键 + 参数（G-3/G-6）
    // 这一批是**带参数**的句子：core 只报 key + 参数，界面用 `i18n.f` 填。
    // 每个键的模板里 `{0}` `{1}` 按位置替换——改语序只改语言包，不动代码。
    /// 结论句（core 的 `Msg` 用它们）。
    pub const ERR_CANCELLED: &str = "err.cancelled";
    pub const ERR_IO: &str = "err.io";
    /// F2-8 统一错误模型的文案键（`AppError::message_key` 指向这里）。
    pub const ERR_SAVE_READONLY: &str = "err.save.readonly";
    pub const ERR_SAVE_STALE: &str = "err.save.stale";
    pub const ERR_TOO_LARGE: &str = "err.too_large";
    pub const ERR_LOAD_TOO_BIG: &str = "err.load.too_big";
    pub const ERR_LOAD_DECODE_CHUNK: &str = "err.load.decode_chunk";
    pub const ERR_ATTACH_ALREADY: &str = "err.attach.already_attached";
    pub const ERR_ATTACH_BAD_SIDE: &str = "err.attach.bad_side";
    /// 文本文件打开/写回的结构化错误（`OpenError`；见文件模块契约）。
    pub const ERR_OPEN_NOT_TEXT: &str = "err.open.not_text";
    pub const ERR_OPEN_DECODE: &str = "err.open.decode";
    pub const ERR_SAVE_UNSUPPORTED: &str = "err.save.unsupported";
    pub const ERR_SAVE_BACKUP: &str = "err.save.backup";
    pub const ERR_SAVE_WRITE: &str = "err.save.write";
    pub const ERR_INTERNAL: &str = "err.internal";
    pub const ERR_ROOTS_EMPTY: &str = "err.roots_empty";
    pub const ERR_PLAN_FAILED: &str = "err.plan_failed";
    pub const ERR_SRC_MISSING: &str = "err.src_missing";
    pub const ERR_DIR_FAILED: &str = "err.dir_failed";
    pub const ERR_BACKUP_FAILED: &str = "err.backup_failed";
    pub const ERR_COPY_FAILED: &str = "err.copy_failed";
    pub const ERR_ROLLBACK_FAILED: &str = "err.rollback_failed";
    pub const ERR_NO_SPACE: &str = "err.no_space";
    pub const ERR_NO_SPACE_EVEN_AFTER: &str = "err.no_space_even_after";
    pub const ERR_LOW_SPACE: &str = "err.low_space";
    pub const ERR_ROLLBACK_SPACE: &str = "err.rollback_space";
    pub const ERR_PRERELEASE_FAILED: &str = "err.prerelease_failed";
    pub const ERR_MOVE_FAILED: &str = "err.move_failed";
    pub const ERR_CUT_DIR_INCOMPLETE: &str = "err.cut_dir_incomplete";
    pub const ERR_CUT_DIR_KEPT: &str = "err.cut_dir_kept";
    pub const ERR_CUT_MISMATCH: &str = "err.cut_mismatch";
    pub const ERR_CUT_FILE_KEPT: &str = "err.cut_file_kept";
    pub const ERR_NO_DIR: &str = "err.no_dir";
    pub const ERR_DELETE_FAILED: &str = "err.delete_failed";
    pub const ERR_RECYCLE_UNAVAILABLE: &str = "err.recycle_unavailable";
    pub const ERR_RENAME_EMPTY: &str = "err.rename.empty";
    pub const ERR_RENAME_DOTS: &str = "err.rename.dots";
    pub const ERR_RENAME_BAD_CHAR: &str = "err.rename.bad_char";
    pub const ERR_RENAME_TRAILING_DOT: &str = "err.rename.trailing_dot";
    pub const ERR_RENAME_ROOT: &str = "err.rename.root";
    pub const ERR_RENAME_SAME: &str = "err.rename.same";
    pub const ERR_RENAME_GONE: &str = "err.rename.gone";
    pub const ERR_RENAME_DIR_EXISTS: &str = "err.rename.dir_exists";
    pub const ERR_RENAME_FILE_EXISTS: &str = "err.rename.file_exists";
    pub const ERR_RENAME_FAILED: &str = "err.rename.failed";
    /// `rel：原因`——失败清单每一行。两族共用。
    pub const ERR_WITH_REL: &str = "err.with_rel";
    /// 覆盖方式的措辞（同步类四档）。
    pub const MODE_FILL_MISSING: &str = "mode.fill_missing";
    pub const MODE_NEWER_WINS: &str = "mode.newer_wins";
    pub const MODE_FORCE_OVERWRITE: &str = "mode.force_overwrite";
    pub const MODE_FORCE_OLDER_WINS: &str = "mode.force_older_wins";
    /// 确认框事实块（复制与粘贴共用同一批句子）。
    pub const FACTS_NEW_FILES: &str = "facts.new_files";
    pub const FACTS_OVERWRITE_FILES: &str = "facts.overwrite_files";
    pub const FACTS_DIRS: &str = "facts.dirs";
    pub const FACTS_SKIPPED: &str = "facts.skipped";
    pub const FACTS_CONFLICTS: &str = "facts.conflicts";
    pub const FACTS_MISSING: &str = "facts.missing";
    pub const FACTS_BYTES: &str = "facts.bytes";
    pub const FACTS_DISK: &str = "facts.disk";
    pub const FACTS_DISK_LOW: &str = "facts.disk_low";
    pub const FACTS_MODE: &str = "facts.mode";
    pub const FACTS_NO_BACKUP: &str = "facts.no_backup";
    pub const FACTS_BACKUP: &str = "facts.backup";
    pub const FACTS_BACKUP_OFF: &str = "facts.backup_off";
    pub const FACTS_TRUNCATED: &str = "facts.truncated";
    /// 一行摘要的碎片（日志与结果段共用）。
    pub const STAT_NEW: &str = "stat.new";
    pub const STAT_OVERWRITE: &str = "stat.overwrite";
    pub const STAT_SKIP: &str = "stat.skip";
    pub const STAT_BYTES: &str = "stat.bytes";
    pub const STAT_DIRS: &str = "stat.dirs";
    pub const STAT_CONFLICTS: &str = "stat.conflicts";
    pub const STAT_MISSING: &str = "stat.missing";
    /// 列表分隔符：中文「，」、英文「, 」——**属于语言，不属于拼接**。
    pub const LIST_SEP: &str = "common.list_sep";
    /// 顿号那种分隔（中文「、」，英文同样是「, 」）。
    pub const LIST_SEP_WIDE: &str = "common.list_sep_wide";
    /// 对话框没能打开（打不开窗口是排障信息，仍走文案键）。
    pub const ERR_DIALOG_OPEN: &str = "err.dialog_open";
    /// 剪贴板摘要（日志用）。
    pub const LOG_CLIP_EMPTY: &str = "log.clip.empty";
    pub const LOG_CLIP_ITEMS: &str = "log.clip.items";
    pub const CLIP_KIND_CUT: &str = "clip.kind.cut";
    pub const CLIP_KIND_COPY: &str = "clip.kind.copy";
    /// 日志前缀 + 数量：`{0}：{1} 项`。
    pub const LOG_WITH_COUNT: &str = "log.with_count";
    /// `{0}：{1} → {2}`（改名成功那一行）。
    pub const LOG_ALIGN_RENAME_ARROW: &str = "log.align.rename_arrow";
    /// 日志里把"结论"和"数字"接起来的两副括号。
    pub const LOG_WITH_PAREN: &str = "log.with_paren";
    pub const LOG_WITH_DASH: &str = "log.with_dash";
    /// 对齐类对话框里的清单行。
    pub const DLG_COPY_LIST_TITLE: &str = "dialog.copy.list_title";
    pub const DLG_PASTE_MOVED: &str = "dialog.paste.moved";
    pub const DLG_PASTE_BLOCKED_ROW: &str = "dialog.paste.blocked_row";
    pub const DLG_PASTE_SOURCES_KEPT: &str = "dialog.paste.sources_kept";
    /// 删除 / 剪切收尾时清理掉的空文件夹数（确认清单不列它，结果摘要与日志里报）。
    pub const DLG_ALIGN_PRUNED: &str = "dialog.align.pruned";
    /// 摘要里的短写法（不带解释，解释在事实块里）。
    pub const DLG_PASTE_MOVED_SHORT: &str = "dialog.paste.moved_short";
    pub const DLG_PASTE_BLOCKED_SHORT: &str = "dialog.paste.blocked_short";
    pub const DLG_DELETE_RECYCLED: &str = "dialog.delete.recycled";
    pub const DLG_DELETE_PURGED: &str = "dialog.delete.purged";
    pub const DLG_DELETE_FORCED: &str = "dialog.delete.forced";
    pub const DLG_DELETE_MISSING: &str = "dialog.delete.missing";
    pub const DLG_DELETE_GUARDED: &str = "dialog.delete.guarded";
    pub const DLG_DELETE_FAILED: &str = "dialog.delete.failed";
    pub const DLG_DELETE_TOTALS: &str = "dialog.delete.totals";
    pub const DLG_DELETE_GUARDED_HINT: &str = "dialog.delete.guarded_hint";
    pub const DLG_DELETE_GUARDED_LIST: &str = "dialog.delete.guarded_list";
    pub const DLG_LIST_DIR_ROW: &str = "dialog.list.dir_row";
    pub const DLG_LIST_GONE_ROW: &str = "dialog.list.gone_row";
    pub const DLG_LIST_TRUNCATED: &str = "dialog.list.truncated";
    pub const DLG_LIST_FILE_ROW: &str = "dialog.list.file_row";
    pub const DLG_DELETE_PLAN_MISSING: &str = "dialog.delete.plan_missing";
    /// 重命名：行内编辑，这里只剩两条**拦下来**的回执。
    pub const PROMPT_RENAME_ONE_TITLE: &str = "prompt.rename.one.title";
    pub const PROMPT_RENAME_ONE_BODY: &str = "prompt.rename.one.body";
    pub const PROMPT_RENAME_FAILED_TITLE: &str = "prompt.rename.failed.title";
    /// 资源管理器两项：路径没了 / 系统没成。日志与提示各一条，标题即结论。
    pub const LOG_EXPLORER_FAILED: &str = "log.explorer.failed";
    pub const PROMPT_EXPLORER_FAILED_TITLE: &str = "prompt.explorer.failed.title";
    /// 主菜单「帮助 → 帮助手册」：随包 PDF 找不到或系统打不开时提示（路径进附注）。
    pub const PROMPT_HELP_DOCS_FAILED_TITLE: &str = "prompt.help_docs_failed.title";
    pub const PROMPT_HELP_DOCS_FAILED_BODY: &str = "prompt.help_docs_failed.body";
    pub const LOG_SUSPECT_NEW: &str = "log.suspect.new";
    /// 后台校验跑完（"相同"已经逐字节验过）。
    pub const LOG_VERIFY_DONE: &str = "log.verify.done";
    /// 底栏「正在校验」前缀（后面跟百分比与计数）。
    pub const SCAN_VERIFYING: &str = "ui.scan.verifying";
    /// 刷新被取消（旧表原样留着）。
    pub const LOG_OP_REFRESH_CANCELLED: &str = "log.op.refresh_cancelled";

    pub const DETAIL_PATH: &str = "detail.path";
    pub const DETAIL_KEY: &str = "detail.key";

    // ---- 文本比较页（M4）----
    //
    // 命令文案进 `cmd.*`（与菜单、工具栏、右键共用同一条命令同一条文案）；
    // 页面自己的标签进 `txt.*`。数字一律由界面拼，**不进文案**（本项目不放 `{n}`）。
    // 右键「文本比较」那一族三项（04-§5.2.1）。文案与文件夹/精确两族同构。
    pub const CTX_TEXT_WITH_OTHER: &str = "ctx.text.with_other";
    pub const CTX_TEXT_PICK_LEFT: &str = "ctx.text.pick_left";
    pub const CTX_TEXT_WITH: &str = "ctx.text.with";
    pub const LOG_CTX_TEXT_FIRST: &str = "log.ctx.text.first";

    pub const CMD_FILTER_CONTEXT: &str = "cmd.filter_context";
    pub const CMD_TEXT_COPY_TO_RIGHT: &str = "cmd.text_copy_to_right";
    pub const CMD_TEXT_COPY_TO_LEFT: &str = "cmd.text_copy_to_left";
    /// 「忽略空白」开关（空白差异算不算区别；原来这一格是「差异图」）。
    pub const CMD_TOGGLE_WS_DIFF: &str = "cmd.toggle_ws_diff";
    pub const CMD_TEXT_RELOAD: &str = "cmd.text_reload";
    pub const CMD_TEXT_GOTO: &str = "cmd.text_goto";
    /// 保存这一侧的文件（复制改的是内存，落盘要靠它）。
    pub const CMD_TEXT_SAVE: &str = "cmd.text_save";
    /// 保存冻结期间编码行居中显示的提示（与文件只读/读写状态用词区分）。
    pub const TXT_VIEW_ONLY: &str = "txt.view_only";
    /// 主菜单「文件 → 保存编辑过的文件」：两栏哪栏脏存哪栏（不占快捷键）。
    pub const CMD_TEXT_SAVE_EDITED: &str = "cmd.text_save_edited";
    pub const CMD_TEXT_UNDO: &str = "cmd.text_undo";
    pub const CMD_TEXT_CUT: &str = "cmd.text_cut";
    pub const CMD_TEXT_COPY: &str = "cmd.text_copy";
    pub const CMD_TEXT_PASTE: &str = "cmd.text_paste";
    pub const CMD_TEXT_DELETE: &str = "cmd.text_delete";
    pub const CMD_TEXT_REDO: &str = "cmd.text_redo";
    pub const CMD_TEXT_CLEAR_LINE: &str = "cmd.text_clear_line";
    pub const CMD_TEXT_DELETE_MISSING: &str = "cmd.text_delete_missing";
    /// 行内右键：把选中的一行或多行**清成空白行**（行还在、号还在，不是缺行）。
    pub const CMD_TEXT_CLEAR_ROWS: &str = "cmd.text_clear_rows";
    /// 在当前行后面插一个空行（`编辑` 菜单）。
    pub const CMD_TEXT_INSERT_LINE: &str = "cmd.text_insert_line";
    /// 删掉当前行（`编辑` 菜单）。
    pub const CMD_TEXT_DELETE_LINE: &str = "cmd.text_delete_line";

    /// 信息栏的三个标签（值由界面拼在后面）。
    pub const TXT_ENCODING: &str = "txt.encoding";
    pub const TXT_EOL: &str = "txt.eol";
    pub const TXT_LINES: &str = "txt.lines";
    /// 状态栏：对齐表的**总行数**（两侧铺行之后的行数，不是某一侧文件的行数）。
    pub const TXT_TOTAL_LINES: &str = "txt.total_lines";
    /// 状态栏：**差异行**数（改过的行；与"差异段"是两个数：一段可以有多行）。
    pub const TXT_DIFF_LINES: &str = "txt.diff_lines";
    /// 状态栏：左 / 右独有行数。
    pub const TXT_LEFT_ONLY: &str = "txt.left_only";
    pub const TXT_RIGHT_ONLY: &str = "txt.right_only";
    /// 状态栏：鼠标落点那一段的抬头（`当前位置 左侧 12，5`）。
    pub const TXT_POS: &str = "txt.pos";
    /// 状态栏「鼠标落点」那一段：`左侧：行 12，列 5`。
    /// 数字与标点由界面拼，语言表里只有这四个词（本项目不放 `{n}`）。
    pub const TXT_POS_LEFT: &str = "txt.pos.left";
    pub const TXT_POS_RIGHT: &str = "txt.pos.right";
    pub const TXT_ROW: &str = "txt.row";
    pub const TXT_COL: &str = "txt.col";
    pub const TXT_GOTO_PLACEHOLDER: &str = "txt.goto.placeholder";
    pub const TXT_GOTO_RUN: &str = "txt.goto.run";
    pub const TXT_GOTO_BAD: &str = "txt.goto.bad";
    pub const TXT_GOTO_NOT_FOUND: &str = "txt.goto.not_found";
    /// 状态栏两段：差异数 / 相同数。
    pub const TXT_DIFF: &str = "txt.diff";
    /// 「不重要差异」的计数标签（忽略空白后只差空格的那些）。
    pub const TXT_MINOR: &str = "txt.minor";
    /// 状态栏提示：这一段的配对**可能整体偏移了几块**（局部锚点看出来的）。
    pub const TXT_SHIFT_HINT: &str = "txt.shift_hint";
    // 单行对比区（P10-5）：编辑入口与行操作。
    pub const TXT_EDIT_LEFT: &str = "txt.edit_left";
    pub const TXT_EDIT_RIGHT: &str = "txt.edit_right";
    pub const TXT_INSERT_LINE: &str = "txt.insert_line";
    pub const TXT_DELETE_LINE: &str = "txt.delete_line";
    pub const TXT_APPLY: &str = "txt.apply";
    pub const TXT_SAME: &str = "txt.same";
    /// 两侧都还没内容（还没载入）。
    pub const TXT_EMPTY: &str = "txt.empty";
    /// 规模超预算、已降为粗粒度比较（必须说出来，不能让用户以为算得细）。
    pub const TXT_COARSE: &str = "txt.coarse";
    /// 载入失败（读不了 / 解不了码）。
    pub const TXT_LOAD_FAILED: &str = "txt.load_failed";
    /// 带原因的打开失败：`{0}` = 结构化错误的文案句。
    pub const TXT_LOAD_FAILED_WHY: &str = "txt.load_failed_why";
    /// 读取被用户取消（"取消"不是"失败"，别让用户以为文件坏了）。
    pub const TXT_READ_CANCELLED: &str = "txt.read_cancelled";
    /// 这一行已经滚出驻留窗口，文字不在内存里（**不是空行**）。
    pub const TXT_NOT_LOADED: &str = "txt.not_loaded";
    /// 内存总账不够：这一页按只读打开（关掉别的文本会话可改回可写）。
    pub const TXT_BUDGET_READONLY: &str = "txt.budget_readonly";
    /// 这份文件已经载入了多少（进度条与状态栏的说明词，数字由界面拼在后面）。
    ///
    /// 用"已载入"而不是"正在载入"：按需读是**滚到哪读到哪**，停在某处之后
    /// 就没有读盘动作了，而百分比会一直停在那个数上（25MB 实测停在 60%）。
    /// 说"正在载入"等于告诉用户"它卡住了"；说"已载入"才是事实。
    pub const TXT_LOADED: &str = "txt.loaded";
    /// 正在往后找第一个差异（**第一段没差异**时才会出现；这一种允许超时）。
    pub const TXT_SEEKING: &str = "txt.seeking";
    /// 正在往一个**还没读过**的位置跳（首次跳到未读区要先把中间那段对齐过去）。
    pub const TXT_SEEK_WAIT: &str = "txt.seek_wait";
    /// 单行对比框在编辑态的一句引导：↑/↓ 在本框里不换行，加行要用「插入行」。
    ///
    /// 为什么是**静态**一句而不是"按了才弹"：`input::field_owns_key` 把 ↑/↓ 吃掉了
    /// （不冒泡），页面根本收不到那两下。与其去改通用控件加回调（影响所有输入框），
    /// 不如在编辑态一直摆着——反正用户一进编辑就是想改这一行。
    pub const TXT_EDIT_HINT: &str = "txt.edit_hint";
    /// 超大文件只读：标题与说明（**界面不出现"块"字**，见计划 §15.6）。
    pub const TXT_READ_ONLY: &str = "txt.read_only";
    pub const TXT_READ_ONLY_WHY: &str = "txt.read_only_why";
    /// 超大文件：本版只读、未实现分块。
    pub const TXT_HUGE_READONLY: &str = "txt.huge_readonly";

    // ---- 进入文本比较的三态（04-§5.3.0「先算后画」）----
    /// 预检中：一句说明（进度条自己画，数字由界面拼）。
    pub const TXT_PRECHECK: &str = "txt.precheck";
    /// 字节完全相同：一句结论 + 一个关闭按钮。
    pub const TXT_IDENTICAL: &str = "txt.identical";

    // ---- 大文件警告框（04-§10.2）----
    pub const TXT_HUGE_TITLE: &str = "txt.huge.title";
    pub const TXT_HUGE_BODY: &str = "txt.huge.body";
    /// 两侧大小的**标签**（数字与单位由界面拼在后面，不进文案）。
    pub const TXT_HUGE_LEFT: &str = "txt.huge.left";
    pub const TXT_HUGE_RIGHT: &str = "txt.huge.right";
    pub const TXT_HUGE_NO_MORE: &str = "txt.huge.no_more";
    pub const TXT_CONTINUE: &str = "txt.continue";
    /// 复制没选行 / 选的这一侧没内容时的说明（**不是静默失败**）。
    pub const TXT_PICK_ROWS: &str = "txt.pick_rows";
    pub const TXT_GROUPS: &str = "txt.groups";
    /// 内容超宽时状态栏那句"怎么横着看"。
    pub const TXT_HSCROLL: &str = "txt.hscroll";
    /// 有未保存改动时点「重新载入」的说明（重载会丢掉这些改动）。
    pub const TXT_RELOAD_NEEDS_SAVE: &str = "txt.reload_needs_save";
    /// 有未保存改动时按脏的侧给三句之一（左 / 右 / 两侧）。
    pub const TXT_RELOAD_DIRTY_TITLE: &str = "txt.reload_dirty_title";
    pub const TXT_RELOAD_DIRTY_LEFT: &str = "txt.reload_dirty_left";
    pub const TXT_RELOAD_DIRTY_RIGHT: &str = "txt.reload_dirty_right";
    pub const TXT_RELOAD_DIRTY_BOTH: &str = "txt.reload_dirty_both";
    /// 「保存并重新载入」失败时：不重载，改动还在。
    pub const TXT_RELOAD_SAVE_FAILED: &str = "txt.reload_save_failed";
    /// 重新载入被"有未保存改动"挡住时的窗口标题。
    pub const TXT_RELOAD_BLOCKED_TITLE: &str = "txt.reload_blocked_title";
    /// 关掉带未保存改动的文本页时记的一条（日志，不是弹窗）。
    pub const LOG_TEXT_DIRTY_DROPPED: &str = "log.text.dirty_dropped";
    /// 退出软件时把未保存的改动写盘了（日志，不是弹窗）。
    pub const LOG_TEXT_SAVED_ON_EXIT: &str = "log.text.saved_on_exit";
    /// 退出时只存了一侧：用户要能读出"哪边存了、哪边没存"（【169】后半）。
    pub const LOG_TEXT_SAVED_ON_EXIT_LEFT: &str = "log.text.saved_on_exit_left";
    pub const LOG_TEXT_SAVED_ON_EXIT_RIGHT: &str = "log.text.saved_on_exit_right";
    /// 文本页编辑动作的会话日志（用户看得懂的事实，一句一条）。
    pub const LOG_TEXT_EDIT: &str = "log.text.edit";
    /// 文本页重载留痕（会话日志一句；参数：侧、原因、行数、字节、耗时、新旧 rev）。
    pub const LOG_RELOAD_SUMMARY: &str = "log.reload.summary";
    /// 重载原因短标签（`ReloadReason::label_key` 指向这五条）。
    pub const RELOAD_REASON_SNAPSHOT_MISSING: &str = "reload.reason.snapshot_missing";
    pub const RELOAD_REASON_EXTERNAL_CHANGE: &str = "reload.reason.external_change";
    pub const RELOAD_REASON_USER_RELOAD: &str = "reload.reason.user_reload";
    pub const RELOAD_REASON_MEMORY_PRESSURE: &str = "reload.reason.memory_pressure";
    pub const RELOAD_REASON_SAVE_VERIFY: &str = "reload.reason.save_verify";
    pub const LOG_TEXT_SPLIT: &str = "log.text.split";
    pub const LOG_TEXT_INSERT_ROW: &str = "log.text.insert_row";
    pub const LOG_TEXT_DELETE_ROW: &str = "log.text.delete_row";
    pub const LOG_TEXT_DELETE: &str = "log.text.delete";
    pub const LOG_TEXT_CLEAR_ROW: &str = "log.text.clear_row";
    pub const LOG_TEXT_CLEAR_ROWS: &str = "log.text.clear_rows";
    pub const LOG_TEXT_CLEAR_SIDE: &str = "log.text.clear_side";
    pub const LOG_TEXT_PASTE: &str = "log.text.paste";
    pub const LOG_TEXT_CUT: &str = "log.text.cut";
    pub const LOG_TEXT_COPY_RIGHT: &str = "log.text.copy_right";
    pub const LOG_TEXT_COPY_LEFT: &str = "log.text.copy_left";
    pub const LOG_TEXT_UNDO: &str = "log.text.undo";
    pub const LOG_TEXT_REDO: &str = "log.text.redo";
    /// 编辑日志附在句后的作用侧：`{0}` 动作、`{1}` 左/右侧。
    pub const LOG_TEXT_AT_SIDE: &str = "log.text.at_side";
    /// 会话日志统一正文：`{0}` 操作对象（路径）、`{1}` 行地址、`{2}` 操作方式（时间戳在 OpLog 单列）。
    pub const LOG_ENTRY_FORMAT: &str = "log.entry.format";
    /// 没有对象/行地址时的占位符。
    pub const LOG_ENTRY_NONE: &str = "log.entry.none";
    /// 文件夹比较页日志正文：`{0}` 对象路径、`{1}` 操作方式（无行地址列）。
    pub const LOG_FOLDER_ENTRY_FORMAT: &str = "log.folder.entry.format";
    /// 会话级对象的左右根路径对：`{0}` 左、`{1}` 右。
    pub const LOG_FOLDER_ROOTS: &str = "log.folder.roots";
    /// 批量操作明细行常用的操作方式。
    pub const LOG_FOLDER_OP_COPY: &str = "log.folder.op.copy";
    pub const LOG_FOLDER_OP_CUT: &str = "log.folder.op.cut";
    pub const LOG_FOLDER_OP_PASTE: &str = "log.folder.op.paste";
    pub const LOG_FOLDER_OP_DELETE: &str = "log.folder.op.delete";
    pub const LOG_FOLDER_OP_RENAME: &str = "log.folder.op.rename";
    /// 有未保存的改动。
    pub const TXT_DIRTY: &str = "txt.dirty";
    pub const TXT_SAVED: &str = "txt.saved";
    pub const TXT_SAVE_FAILED: &str = "txt.save_failed";
    /// 复制选中的文字：成功 / 剪贴板被占用（日志，不弹框）。
    pub const TXT_COPIED: &str = "txt.copied";
    pub const TXT_COPY_FAILED: &str = "txt.copy_failed";
    /// 保存前的「要覆盖磁盘上的文件」那一问（附注装路径，不拼进句子）。
    pub const TXT_SAVE_CONFIRM_TITLE: &str = "txt.save_confirm.title";
    pub const TXT_HUGE_SAVE_TITLE: &str = "txt.huge_save.title";
    pub const TXT_HUGE_SAVE_BODY: &str = "txt.huge_save.body";
    pub const TXT_SAVE_CONFIRM_BODY: &str = "txt.save_confirm.body";
    /// 打开之后文件被改过（别的程序 / 另一条会话存的）——覆盖前那一问。
    pub const TXT_STALE_TITLE: &str = "txt.stale.title";
    pub const TXT_STALE_BODY: &str = "txt.stale.body";
    /// 心跳检测到磁盘上的文件被外部改过：问用户要不要重新载入。
    pub const TXT_EXTERNAL_TITLE: &str = "txt.external.title";
    pub const TXT_EXTERNAL_BODY: &str = "txt.external.body";
    /// 日志里那句原因（拼在"保存失败 路径："之后）。
    pub const TXT_STALE_REASON: &str = "txt.stale.reason";
    /// 文件在打开之后被改过、于是**重读过**（不是丢弃用户改动，是换了一份新内容）。
    ///
    /// 为什么必须说一句：重读会把视口打回文件头，用户只看到"页面跳了"——
    /// 不说的话那是一次**静默的状态丢失**（他正看到第几行、光标在哪，全没了）。
    pub const TXT_RELOADED: &str = "txt.reloaded";
    /// 脏行临时区撞线时那一问（答"是"= 先保存，答"否"= 继续编辑、下次自动保存）。
    pub const TXT_BUDGET_TITLE: &str = "txt.budget.title";
    pub const TXT_BUDGET_BODY: &str = "txt.budget.body";
    /// 一次操作就超出宽容度（粘贴了一大段）：只能先保存。
    pub const TXT_BUDGET_BIG_TITLE: &str = "txt.budget.big_title";
    pub const TXT_BUDGET_BIG_BODY: &str = "txt.budget.big_body";
    /// 自动保存那一下的日志用词（拼在路径前）。
    pub const TXT_BUDGET_SAVED: &str = "txt.budget.saved";
    /// 状态行里"改动占用"的标签。
    pub const TXT_EDIT_MEM: &str = "txt.edit_mem";
    /// 状态行里那颗把超大文件切成可编辑的按钮。
    pub const TXT_MAKE_EDITABLE: &str = "txt.make_editable";
    /// 切成可编辑之后的一句提示（改动记在内存里）。
    pub const TXT_EDITABLE_ON: &str = "txt.editable_on";
    /// 关掉带未保存改动的文本页前那一问（是=存完再关，否=直接关，取消=不关）。
    /// 退出暂缓时记进日志的一行（正在保存，保存完成后退出）。
    pub const TXT_QUIT_WAIT_SAVES: &str = "txt.quit_wait_saves";
    /// 退出进度页标题：正在保存，保存完成后自动退出。
    pub const TXT_QUIT_SAVE_TITLE: &str = "txt.quit_save.title";
    /// 退出进度页说明。
    pub const TXT_QUIT_SAVE_BODY: &str = "txt.quit_save.body";
    /// 退出进度页：总字节未知时的不定态文字。
    pub const TXT_QUIT_SAVE_UNKNOWN: &str = "txt.quit_save.unknown";
    /// 退出脏页确认框标题。
    pub const TXT_QUIT_DIRTY_TITLE: &str = "txt.quit_dirty.title";
    /// 退出脏页确认框正文。
    pub const TXT_QUIT_DIRTY_BODY: &str = "txt.quit_dirty.body";
    /// 关脏页选了保存、但保存失败：不关会话（改动还在）。
    pub const TXT_CLOSE_SAVE_FAILED: &str = "txt.close_save_failed";
    /// 退出脏页选了保存、但保存失败：不退出软件（改动还在）。
    pub const TXT_QUIT_SAVE_FAILED: &str = "txt.quit_save_failed";
    pub const TXT_DIRTY_CLOSE_TITLE: &str = "txt.dirty_close.title";
    pub const TXT_DIRTY_CLOSE_BODY: &str = "txt.dirty_close.body";
    /// 选项页里那一行（与对话框上的「不再提示」是同一个开关）。
    pub const OPT_TEXT_HUGE_WARN: &str = "opt.text.huge_warn";
    /// 选项页那一行「显示空白字符」。
    pub const OPT_TEXT_SHOW_WS: &str = "opt.text.show_ws";
    /// 软换行每行最多几列（0 = 跟随窗口宽度）。
    pub const OPT_TEXT_WRAP_COLS: &str = "opt.text.wrap_cols";
    /// 配对相似度门槛（0..=1000）。
    pub const OPT_TEXT_PAIR_MIN: &str = "opt.text.pair_min";
    /// 上面那一项的说明（"改高的代价/调低的代价"）。
    pub const OPT_NOTE_TEXT_PAIR_MIN: &str = "opt.note.text_pair_min";

    // ---- 编辑器试用窗（`--diag-edit-demo`）----
    //
    // 这一组只服务那个窗：它是一次**验收台**，不是产品页面。文案一样走键表，
    // 因为护栏 G-3 盯的是"渲染路径里有没有裸中文"，不分页面是正式的还是临时的。
    pub const EDEMO_TITLE: &str = "edemo.title";
    pub const EDEMO_HINT: &str = "edemo.hint";
    /// 光标位置：`光标 {0}:{1}`（行:列，都从 1 数）。
    pub const EDEMO_POS: &str = "edemo.pos";
    pub const EDEMO_SEL: &str = "edemo.sel";
    pub const EDEMO_NO_SEL: &str = "edemo.no_sel";
    pub const EDEMO_TOTAL: &str = "edemo.total";
    /// 状态行前缀：`上一步：{0}`。
    pub const EDEMO_ACT: &str = "edemo.act";
    pub const EDEMO_ACT_COPY: &str = "edemo.act.copy";
    pub const EDEMO_ACT_COPY_FAIL: &str = "edemo.act.copy_fail";
    pub const EDEMO_ACT_CUT: &str = "edemo.act.cut";
    pub const EDEMO_ACT_PASTE: &str = "edemo.act.paste";
    pub const EDEMO_ACT_UNDO: &str = "edemo.act.undo";
    pub const EDEMO_ACT_REDO: &str = "edemo.act.redo";
    pub const EDEMO_ACT_FIND_HIT: &str = "edemo.act.find_hit";
    pub const EDEMO_ACT_FIND_MISS: &str = "edemo.act.find_miss";
    pub const EDEMO_ACT_GOTO: &str = "edemo.act.goto";
    pub const EDEMO_BAR_FIND: &str = "edemo.bar.find";
    pub const EDEMO_BAR_GOTO: &str = "edemo.bar.goto";
    pub const EDEMO_FIND_PH: &str = "edemo.find_ph";

    /// 行尾与编码的**显示标签**（专有名词，但一样走键表，换语言时不漏）。
    pub const EOL_LF: &str = "eol.lf";
    pub const EOL_CRLF: &str = "eol.crlf";
    pub const EOL_CR: &str = "eol.cr";
    pub const EOL_MIXED: &str = "eol.mixed";
    pub const EOL_NONE: &str = "eol.none";
    pub const ENC_UTF8: &str = "enc.utf8";
    pub const ENC_UTF8_BOM: &str = "enc.utf8_bom";
    pub const ENC_UTF16LE: &str = "enc.utf16le";
    pub const ENC_UTF16BE: &str = "enc.utf16be";
    /// 无 BOM 的 UTF-16（写回时不许补 BOM，所以要单独报给用户）。
    pub const ENC_UTF16LE_NOBOM: &str = "enc.utf16le_nobom";
    pub const ENC_UTF16BE_NOBOM: &str = "enc.utf16be_nobom";
    pub const ENC_ANSI: &str = "enc.ansi";
    /// 代码页兜底的两个具体档位（比笼统的「ANSI」有用：用户要判断的是"这是不是 GBK"）。
    pub const ENC_GBK: &str = "enc.gbk";
    pub const ENC_GB18030: &str = "enc.gb18030";

    // ---- 文件夹操作：成功后的一步撤销（2026-12-25） ----
    /// 菜单/快捷键「撤销上一步」。
    pub const CMD_UNDO_FILE_OP: &str = "cmd.undo_file_op";
    pub const LOG_UNDO_DONE: &str = "log.undo.done";
    pub const LOG_UNDO_FAILED: &str = "log.undo.failed";
    pub const LOG_UNDO_BLOCKED: &str = "log.undo.blocked";
    pub const PROMPT_UNDO_BLOCKED_TITLE: &str = "prompt.undo.blocked_title";
    pub const PROMPT_UNDO_FAILED_TITLE: &str = "prompt.undo.failed_title";
    /// 计划阶段拦下的原因（`Msg` 键 + 路径参数）。
    pub const UNDO_BLOCK_RENAME_NEW_MISSING: &str = "undo.block.rename_new_missing";
    pub const UNDO_BLOCK_RENAME_OLD_OCCUPIED: &str = "undo.block.rename_old_occupied";
    pub const UNDO_BLOCK_COPY_CHANGED: &str = "undo.block.copy_changed";
    pub const UNDO_BLOCK_SOURCE_MISSING: &str = "undo.block.source_missing";
    pub const UNDO_BLOCK_DIR_DIRTY: &str = "undo.block.dir_dirty";
    pub const UNDO_BLOCK_MOVE_MISSING: &str = "undo.block.move_missing";
    pub const UNDO_BLOCK_MOVE_OCCUPIED: &str = "undo.block.move_occupied";
    pub const UNDO_BLOCK_SPACE: &str = "undo.block.space";
    pub const UNDO_BLOCK_RECYCLE_GONE: &str = "undo.block.recycle_gone";
    /// 执行阶段失败（`Failure.reason`）。
    pub const ERR_UNDO_RENAME_FAILED: &str = "err.undo.rename_failed";
    pub const ERR_UNDO_DELETE_FAILED: &str = "err.undo.delete_failed";
    pub const ERR_UNDO_DIR_FAILED: &str = "err.undo.dir_failed";
    pub const ERR_UNDO_COPY_FAILED: &str = "err.undo.copy_failed";
    pub const ERR_UNDO_MOVE_FAILED: &str = "err.undo.move_failed";
    pub const ERR_UNDO_RESTORE_FAILED: &str = "err.undo.restore_failed";
    /// 复制确认框：混合批次分组标题与风险提示。
    pub const DLG_COPY_GROUP_NEW: &str = "dialog.copy.group.new";
    pub const DLG_COPY_GROUP_OVERWRITE: &str = "dialog.copy.group.overwrite";
    pub const DLG_COPY_UNDO_MIXED: &str = "dialog.copy.undo.mixed";
    pub const DLG_COPY_UNDO_OVERWRITE_ONLY: &str = "dialog.copy.undo.overwrite_only";
    pub const FACTS_UNDO_NOTE: &str = "facts.undo_note";
    /// 粘贴/删除确认框里的一步撤销提示与不可撤销警示。
    pub const DLG_PASTE_UNDO_NOTE: &str = "dialog.paste.undo_note";
    pub const DLG_DELETE_UNDO_NOTE: &str = "dialog.delete.undo_note";
    pub const DLG_DELETE_UNDO_MIXED: &str = "dialog.delete.undo_mixed";
    pub const DLG_DELETE_UNDO_PERMANENT_MODE: &str = "dialog.delete.undo_permanent_mode";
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
        // 三种典型的翻译事故：漏一条、多一条（拼错键）、值里粘进 printf 占位符。
        let zh = "a = 甲\nb = 乙\nc = 丙\n";
        let en = "a = A\nc = 100%s\nd = D\n";
        let r = audit(zh, en);
        assert_eq!(r.only_zh, vec!["b".to_string()], "英文漏了 b");
        assert_eq!(r.only_en, vec!["d".to_string()], "英文多了 d（多半是拼错）");
        assert_eq!(r.suspicious, vec![("c".to_string(), '%')], "值里混进了 %s");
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
    fn external_language_keeps_its_own_tag_and_name() {
        // 非内置语言 + 外部文件：tag 是请求的新代码，缺的键借内置中文，name 取文件头。
        let text = "# language-tag: fr-FR\n# language-name: Français\nroot.empty = Vide\n";
        let (pack, rep) = load("fr-FR", Some(text));
        assert_eq!(pack.tag(), "fr-FR", "新语言保留自己的代码，不退回 zh-CN");
        assert_eq!(pack.name(), "Français");
        assert_eq!(pack.t(keys::ROOT_EMPTY), "Vide");
        assert_ne!(pack.t(keys::CMD_TOGGLE_THEME), keys::CMD_TOGGLE_THEME, "缺键补内置");
        assert!(rep.external_used && !rep.fell_back);
        // 同样内容但没外部文件 → 仍按未知语言退回默认。
        let (_, rep) = load("fr-FR", None);
        assert!(rep.fell_back);
    }

    #[test]
    fn export_round_trips_tag_name_and_entries() {
        let text = export_text("zh-CN").expect("内置包可导出");
        let meta = parse_meta(&text);
        assert_eq!(meta.tag.as_deref(), Some("zh-CN"));
        assert_eq!(meta.name.as_deref(), Some("简体中文"));
        let (map, issues) = parse(&text);
        assert!(issues.is_empty(), "导出文本必须可解析: {issues:?}");
        let (pack, _) = load("zh-CN", None);
        assert_eq!(map.len(), pack.len(), "导出包含全部当前文案");
        // 外部语言导出保留自己的 tag/name。
        let ext = "# language-tag: fr-FR\n# language-name: Français\nroot.empty = Vide\n";
        let (p, _) = load("fr-FR", Some(ext));
        let out = export_pack_text(&p);
        let m = parse_meta(&out);
        assert_eq!(m.tag.as_deref(), Some("fr-FR"));
        assert_eq!(m.name.as_deref(), Some("Français"));
        assert!(out.contains("root.empty = Vide"));
        // bad tag 不能当文件名用。
        assert!(valid_tag("zh-CN") && valid_tag("fr-FR") && valid_tag("pt_BR"));
        assert!(!valid_tag("") && !valid_tag("../evil") && !valid_tag("a b") && !valid_tag("---"));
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
    fn placeholders_are_dense_and_well_formed() {
        // `{0}` `{1}` 是**我们的**占位符语法（键 + 参数，见 `msg.rs`）。
        // 编号必须从 0 起、连续、不跳号：跳号说明漏传了一个参数，
        // 到时候界面上会原样显示 `{2}`。
        for tag in builtin_tags() {
            let (pack, _) = load(tag, None);
            for (k, v) in pack.entries_sorted() {
                for (n, idx) in placeholders(v).into_iter().enumerate() {
                    assert_eq!(idx, n, "{tag} 的 {k} 占位符跳号：{v}");
                }
            }
        }
    }

    #[test]
    fn placeholders_match_across_languages() {
        // 同一个键，中英必须用**同一组**占位符。译成英文时漏掉一个 {0}，
        // 那句英文就少一个数字——而且只有切到英文才看得见。
        let zh = load("zh-CN", None).0;
        let en = load("en-US", None).0;
        for (k, v) in zh.entries_sorted() {
            let a = placeholders(v);
            let b = placeholders(en.t(k));
            assert_eq!(a, b, "键 {k} 的中英占位符不一致：{v} / {}", en.t(k));
        }
    }

    #[test]
    fn broken_braces_and_printf_leftovers_are_flagged() {
        // 手打的花括号、落单的 `}`、C 风格的 `%s` —— 三种都该被抓出来；
        // 而合法的 `{0}` 与孤立的 `%`（"余量 5%"）不算错。
        assert_eq!(stray_format_char("共 {0} 项"), None);
        assert_eq!(stray_format_char("余量 {1}%"), None);
        assert_eq!(stray_format_char("共 {} 项"), Some('{'));
        assert_eq!(stray_format_char("共 {name} 项"), Some('{'));
        assert_eq!(stray_format_char("共 3 项}"), Some('}'));
        assert_eq!(stray_format_char("共 %s 项"), Some('%'));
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
