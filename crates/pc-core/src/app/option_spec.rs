//! 配置项的**值的规格**：类型、范围、合法取值、归谁。
//!
//! ## 这一层只管"值"，不管"看起来什么样"
//!
//! 分工（见 `docs/CONVENTIONS.md` · 配置边界）：
//!
//! | 归这里（配置模块） | 归界面（装修模块） |
//! |---|---|
//! | 键名、值的类型与范围、合法取值 | 标签语言键、放哪一页、用什么控件 |
//! | 默认值（在 `Settings::default`）、归属房间 | 排序、视觉强调 |
//!
//! 所以本文件里**没有** `label_key`、没有"页"、没有控件形态。
//! 想知道某一项显示成什么，看 `pc_ui::option_view`。
//!
//! ## 为什么 `Choice` 存的是裸值
//!
//! `Choice(&["light", "dark"])` 只回答"哪些值是合法的"，不回答"light 显示成什么"。
//! 后者是翻译（语言键）与呈现（下拉框）的事，都在界面层。
//! 这样同一个值换语言、换控件形态都不用动配置模块。

use crate::config::Settings;
use crate::error::Level;

/// 一个配置项的值长什么样。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueKind {
    /// 文本。`max_len` 是字符数上限（防手改出一兆的字体名）。
    Text { max_len: usize },
    /// 整数，带范围。
    Int { min: i64, max: i64 },
    /// 小数，带范围与步长。
    Number { min: i64, max: i64, step: i64 },
    /// 开关。
    Bool,
    /// 枚举：**合法取值**列表（不含显示名）。
    Choice(&'static [&'static str]),
    /// 不参与编辑：结构复杂（表），或由程序维护（版本号）。
    ///
    /// 不是"忘了做"——每一项都要在字段描述里写明理由。
    Hidden,
}

/// 一个配置项的值的规格。
#[derive(Clone, Copy, Debug)]
pub struct OptionSpec {
    /// 与 `Settings::flatten()` 的键一字不差。
    pub key: &'static str,
    pub kind: ValueKind,
    /// 哪个房间登记了它。配置模块靠这个知道"改了该通知谁"。
    pub owner: &'static str,
}

pub const OWNER_SHELL: &str = "shell";
pub const OWNER_FOLDER: &str = "folder";
pub const OWNER_TEXT: &str = "text";
pub const OWNER_SESSION: &str = "session";

/// 主题的可选值。显示名在界面层。
pub const THEME_VALUES: &[&str] = &["light", "dark"];
/// 「最近会话」的取法：按条数 / 按日期（二选一）。
pub const RECENT_MODE_VALUES: &[&str] = &["count", "days"];

/// 界面语言的可选值。
pub const LANG_VALUES: &[&str] = &["zh-CN", "en-US"];
/// 界面疏密的可选值。
pub const DENSITY_VALUES: &[&str] = &["compact", "normal", "comfortable"];
/// 比较级别的可选值（存的是数字，但语义上是三档）。
pub const DIFF_LEVEL_VALUES: &[&str] = &["1", "2", "3"];
/// 文本编码的可选值（会话规则里是枚举，配置里存字符串——手改得动）。
pub const TEXT_ENCODING_VALUES: &[&str] = &["auto", "utf8", "utf16", "ansi"];
/// 对齐方式的可选值。
pub const TEXT_ALIGN_VALUES: &[&str] = &["diff", "strict"];
/// 行内差异粒度的可选值。
pub const TEXT_INLINE_VALUES: &[&str] = &["token", "char", "off"];

/// 定时重新比较的可选间隔（秒）。0 = 关闭。
///
/// 与 `SessionRules::AUTO_REFRESH_CHOICES` 是同一组数：那边是会话里的值域，
/// 这边是配置文件的可选值，两边都改才不会出现"存得进读不出"。
pub const AUTO_REFRESH_VALUES: &[&str] = &["0", "60", "120", "300", "600"];

/// 全部配置项的值规格。
///
/// **加一项只改这里 + `Settings` 结构体 + 界面层的呈现表。**
/// 三处漏任何一处，护栏 G-11 会报出来。
pub const SPECS: &[OptionSpec] = &[
    // ---- 外观 ----
    OptionSpec {
        key: "ui.theme",
        kind: ValueKind::Choice(THEME_VALUES),
        owner: OWNER_SHELL,
    },
    OptionSpec {
        key: "ui.font_ui_family",
        kind: ValueKind::Text { max_len: 120 },
        owner: OWNER_SHELL,
    },
    OptionSpec {
        key: "ui.font_ui_size",
        kind: ValueKind::Number {
            min: 9,
            max: 32,
            step: 1,
        },
        owner: OWNER_SHELL,
    },
    OptionSpec {
        key: "ui.font_content_family",
        kind: ValueKind::Text { max_len: 120 },
        owner: OWNER_SHELL,
    },
    OptionSpec {
        key: "ui.font_content_size",
        kind: ValueKind::Number {
            min: 9,
            max: 32,
            step: 1,
        },
        owner: OWNER_SHELL,
    },
    // 界面与内容共用一套字体：这是用户的主意，不是程序的推断。
    OptionSpec {
        key: "ui.font_unified",
        kind: ValueKind::Bool,
        owner: OWNER_SHELL,
    },
    OptionSpec {
        key: "ui.density",
        kind: ValueKind::Choice(DENSITY_VALUES),
        owner: OWNER_SHELL,
    },
    // 主页「最近会话」按什么选：条数 or 今天和昨天。二选一，不是两个都限。
    OptionSpec {
        key: "ui.recent_mode",
        kind: ValueKind::Choice(RECENT_MODE_VALUES),
        owner: OWNER_SHELL,
    },
    // 任务顺利完成时不弹结果窗（失败/取消等异常照弹）。
    OptionSpec {
        key: "ui.hide_result_dialogs",
        kind: ValueKind::Bool,
        owner: OWNER_SHELL,
    },
    // ---- 语言 ----
    OptionSpec {
        key: "ui.language",
        kind: ValueKind::Choice(LANG_VALUES),
        owner: OWNER_SHELL,
    },
    // ---- 比较 ----
    OptionSpec {
        key: "diff.level",
        kind: ValueKind::Choice(DIFF_LEVEL_VALUES),
        owner: OWNER_FOLDER,
    },
    OptionSpec {
        key: "diff.crc_sample_mb",
        kind: ValueKind::Int { min: 1, max: 2048 },
        owner: OWNER_FOLDER,
    },
    // 以下六项是**新建会话的默认值**：用户不填时按这些走，填过就按自己的。
    // 与"某条会话自己的规则"是两回事——那一条存在 state.json 的会话记录里。
    OptionSpec {
        key: "diff.tolerance_sec",
        kind: ValueKind::Int { min: 0, max: 86400 },
        owner: OWNER_FOLDER,
    },
    OptionSpec {
        key: "diff.case_sensitive_sort",
        kind: ValueKind::Bool,
        owner: OWNER_FOLDER,
    },
    OptionSpec {
        key: "diff.verify_cache",
        kind: ValueKind::Bool,
        owner: OWNER_FOLDER,
    },
    OptionSpec {
        key: "diff.auto_refresh_sec",
        kind: ValueKind::Choice(AUTO_REFRESH_VALUES),
        owner: OWNER_FOLDER,
    },
    OptionSpec {
        key: "diff.exclude_system_files",
        kind: ValueKind::Bool,
        owner: OWNER_FOLDER,
    },
    OptionSpec {
        key: "diff.exclude_system_folders",
        kind: ValueKind::Bool,
        owner: OWNER_FOLDER,
    },
    // ---- 文本比较的默认值（选项窗「文本比较」页）----
    OptionSpec {
        key: "text.encoding",
        kind: ValueKind::Choice(TEXT_ENCODING_VALUES),
        owner: OWNER_TEXT,
    },
    OptionSpec {
        key: "text.huge_file_mb",
        kind: ValueKind::Int {
            min: 1,
            max: crate::text_rules::HUGE_LIMIT_MB as i64,
        },
        owner: OWNER_TEXT,
    },
    // 每块读写的 MB 数：**唯一出处**，默认 5。
    //
    // 界面把它渲染成只读（`Widget::ReadOnly`）：它同时决定地址粒度（`X%-Y-Z` 的 Y）、
    // 扫描网格、驻留预算，改了说不清后果。但**规格上是可写的**——配置文件与命令行
    // 走同一条 `apply`，所以它是"配置里的可调值 + 界面上的只读展示"，
    // 不是写死的常量（写死就会出现"这里 5、那里 5、第三处忘了改"）。
    // 一次性完整载入的上限（MB）：≤ 它一次读进内存（比较一次给全、全文搜索可用）；
    // 比它大就走分块读。与 `huge_file_mb`（默认只读）是两件事。
    // 脏行临时区的上限（MB，两侧池化共享）。
    //
    // 它护的是"编辑过程中改过的行"：这些行必须留在游标里（块被驱逐后靠它把改动
    // 盖回去），于是随改动量涨。撞线时提示用户保存，并允许"继续编辑 → 自动保存"。
    OptionSpec {
        key: "text.dirty_budget_mb",
        kind: ValueKind::Int {
            min: crate::text_rules::DIRTY_BUDGET_MIN_MB as i64,
            max: crate::text_rules::DIRTY_BUDGET_MAX_MB as i64,
        },
        owner: OWNER_TEXT,
    },
    // **已退役**（2026-12-08 合并）：整篇 = 一块，这个量恒等于 `text.chunk_mb`。
    // 规格留着只为守住"每个配置项都得有值的规格"（`every_flatten_key_has_a_spec`），
    // 界面不再显示、写进来也会被 `clamp` 拉回块大小。
    OptionSpec {
        key: "text.whole_load_mb",
        kind: ValueKind::Hidden,
        owner: OWNER_TEXT,
    },
    OptionSpec {
        key: "text.chunk_mb",
        kind: ValueKind::Int {
            min: crate::text_rules::CHUNK_MIN_MB as i64,
            max: crate::text_rules::CHUNK_MAX_MB as i64,
        },
        owner: OWNER_TEXT,
    },
    OptionSpec {
        key: "text.align",
        kind: ValueKind::Choice(TEXT_ALIGN_VALUES),
        owner: OWNER_TEXT,
    },
    OptionSpec {
        key: "text.inline",
        kind: ValueKind::Choice(TEXT_INLINE_VALUES),
        owner: OWNER_TEXT,
    },
    OptionSpec {
        key: "text.ignore_whitespace",
        kind: ValueKind::Bool,
        owner: OWNER_TEXT,
    },
    OptionSpec {
        key: "text.ignore_case",
        kind: ValueKind::Bool,
        owner: OWNER_TEXT,
    },
    OptionSpec {
        key: "text.ignore_eol",
        kind: ValueKind::Bool,
        owner: OWNER_TEXT,
    },
    // 把空白显示出来（空格 `·`、TAB `→`）。默认开：空白差异最难看出来。
    OptionSpec {
        key: "text.show_ws",
        kind: ValueKind::Bool,
        owner: OWNER_TEXT,
    },
    // 软换行每行最多几列。0 = 跟随窗口宽度（默认）。
    //
    // 上限 400：一屏再宽也就两三百列，再往上填没有意义，只会让用户觉得"改了没反应"。
    OptionSpec {
        key: "text.wrap_cols",
        kind: ValueKind::Int { min: 0, max: 400 },
        owner: OWNER_TEXT,
    },
    // 配对相似度门槛（0..=1000 的 Dice 分）。低于它的两行不配成"改过"，
    // 落成"这一侧独有"。0 = 关（一律按顺序配）。
    //
    // **为什么要让人能调**：这是"读起来诚实"与"表格长短"的取舍——
    // 调高 → 更多"删一行 + 加一行"，表更长但不会把不像的两行说成改过；
    // 调低 → 表短但会出现"`}` 配一整行 CSS"那种配对。默认 300。
    OptionSpec {
        key: "text.pair_min",
        kind: ValueKind::Int { min: 0, max: 1000 },
        owner: OWNER_TEXT,
    },
    // 大文件警告的「不再提示」。**与阈值分开**：勾掉它只是不再问，
    // 不是把阈值抬到用户那份文件之上（抬高会让更大的文件也不提示了）。
    OptionSpec {
        key: "text.huge_warn",
        kind: ValueKind::Bool,
        owner: OWNER_TEXT,
    },
    // 扩展名列表：多行编辑框里一行一个，落盘是分号分隔的规范形。
    // 上限 2000 字符够放三百来个扩展名；再长就该考虑"整名匹配"了。
    OptionSpec {
        key: "text.exts",
        kind: ValueKind::Text { max_len: 2000 },
        owner: OWNER_TEXT,
    },
    // ---- 会话 ----
    // 会话日志的保留策略：与 `log.keep_days`（程序诊断日志）同一段、不同字段。
    //
    // 两个维度合成一条规则（界面上的说明文字就是这两句，别只留在这里）：
    //   条数没到上限 → 无论多少天都不清理；
    //   到了上限 → 先裁最旧的，再按天数清。
    // 天数 0 = 不按天数清；条数 0 = 不限条数。
    // 消费点随"会话日志"功能落地时接上（现在还没有写会话日志的地方）。
    OptionSpec {
        key: "log.session_keep_days",
        kind: ValueKind::Int { min: 0, max: 3650 },
        owner: OWNER_SESSION,
    },
    OptionSpec {
        key: "log.session_keep_count",
        kind: ValueKind::Int { min: 0, max: 100000 },
        owner: OWNER_SESSION,
    },
    // ---- 窗口 ----
    // 这三项在 `state.json` 里还有一份（那是"程序记性"，见 `docs/CONVENTIONS.md`）。
    // M1 先把它们标成不可编辑：**两处存同一个事实，改一处不改另一处就是 bug**。
    // 彻底清理由 S14 收口时决定是删字段还是让 config 只作"默认尺寸"。
    OptionSpec {
        key: "window.width",
        kind: ValueKind::Hidden,
        owner: OWNER_SHELL,
    },
    OptionSpec {
        key: "window.height",
        kind: ValueKind::Hidden,
        owner: OWNER_SHELL,
    },
    OptionSpec {
        key: "window.maximized",
        kind: ValueKind::Hidden,
        owner: OWNER_SHELL,
    },
    // ---- 日志 ----
    OptionSpec {
        key: "log.keep_days",
        kind: ValueKind::Int { min: 1, max: 3650 },
        owner: OWNER_SHELL,
    },
    OptionSpec {
        key: "log.dir",
        kind: ValueKind::Text { max_len: 240 },
        owner: OWNER_SHELL,
    },
    // 日志来源是表（每行一个来源），单值控件表达不了，M6 单独做一页。
    OptionSpec {
        key: "log.sources",
        kind: ValueKind::Hidden,
        owner: OWNER_SHELL,
    },
    // 版本号由程序维护，用户改它只会让程序认不出自己的配置。
    OptionSpec {
        key: "format",
        kind: ValueKind::Hidden,
        owner: OWNER_SHELL,
    },
];

pub fn spec(key: &str) -> Option<&'static OptionSpec> {
    SPECS.iter().find(|s| s.key == key)
}

/// 读一个键的当前值（字符串形态，与 `flatten` 一致）。
pub fn value_of(settings: &Settings, key: &str) -> Option<String> {
    settings
        .flatten()
        .into_iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v)
}

/// 改一个键。**界面、CLI、MCP 共用这一个入口**，三条路不可能有不同校验。
pub fn apply(settings: &mut Settings, key: &str, raw: &str) -> Result<(), String> {
    let s = spec(key).ok_or_else(|| format!("unknown key: {key}"))?;
    if s.kind == ValueKind::Hidden {
        return Err(format!("not editable: {key}"));
    }
    let v = raw.trim();

    match s.kind {
        ValueKind::Text { max_len } => {
            if v.chars().count() > max_len {
                return Err(format!("too long (max {max_len})"));
            }
            match key {
                "ui.font_ui_family" => settings.ui.font_ui_family = v.to_string(),
                "ui.font_content_family" => settings.ui.font_content_family = v.to_string(),
                "log.dir" => settings.log.dir = v.to_string(),
                // 扩展名列表**存规范形**：用户在小框里怎么写都行（换行/逗号/分号/空格），
                // 落盘统一成 `.txt;.html`，读回来再按行显示。
                "text.exts" => {
                    settings.text.exts = crate::text_rules::normalize_exts(v);
                }
                _ => return Err(format!("no setter: {key}")),
            }
        }
        ValueKind::Number { min, max, .. } => {
            let n: f64 = v.parse().map_err(|_| "not a number".to_string())?;
            if !(n >= min as f64 && n <= max as f64) {
                return Err(format!("out of range: {min}..={max}"));
            }
            match key {
                "ui.font_ui_size" => settings.ui.font_ui_size = n,
                "ui.font_content_size" => settings.ui.font_content_size = n,
                _ => return Err(format!("no setter: {key}")),
            }
        }
        ValueKind::Int { min, max } => {
            let n: i64 = v.parse().map_err(|_| "not an integer".to_string())?;
            if n < min || n > max {
                return Err(format!("out of range: {min}..={max}"));
            }
            match key {
                "diff.crc_sample_mb" => settings.diff.crc_sample_mb = n as u32,
                "diff.tolerance_sec" => settings.diff.tolerance_sec = n as u32,
                // 阈值再夹一次：规格里已经限了 1..=20，但命令行/导入也走这里，
                // 多一道夹取不会出错，少一道就会出现"存得进、用不着"的值。
                "text.huge_file_mb" => {
                    settings.text.huge_file_mb =
                        crate::text_rules::TextRules::clamp_huge(n as u32)
                }
                // 块大小：规格里 min = max = 5，走到这里只可能是 5（别的值上面已经被
                // 范围校验挡掉）。仍然写一句，免得"能校验却写不进"。
                "text.chunk_mb" => settings.text.chunk_mb = n as u32,
                "text.dirty_budget_mb" => {
                    settings.text.dirty_budget_mb =
                        crate::text_rules::TextRules::clamp_dirty_budget(n as u32)
                }
                // 软换行每行最多几列。0 = 自动（跟随窗口）；正数只是**上限**，
                // 窗口放不下时界面会降到能放下的列数（主视图没有横滚，必须保底）。
                "text.wrap_cols" => settings.text.wrap_cols = n as u32,
                "text.pair_min" => settings.text.pair_min = n as u32,
                "log.keep_days" => settings.log.keep_days = n as u32,
                "log.session_keep_days" => settings.log.session_keep_days = n as u32,
                "log.session_keep_count" => settings.log.session_keep_count = n as u32,
                _ => return Err(format!("no setter: {key}")),
            }
        }
        ValueKind::Bool => {
            let b = match v.to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "on" => true,
                "false" | "0" | "no" | "off" => false,
                _ => return Err("not a boolean".to_string()),
            };
            match key {
                "ui.font_unified" => settings.ui.font_unified = b,
                "ui.hide_result_dialogs" => settings.ui.hide_result_dialogs = b,
                "diff.case_sensitive_sort" => settings.diff.case_sensitive_sort = b,
                "diff.verify_cache" => settings.diff.verify_cache = b,
                "diff.exclude_system_files" => settings.diff.exclude_system_files = b,
                "diff.exclude_system_folders" => settings.diff.exclude_system_folders = b,
                "text.ignore_whitespace" => settings.text.ignore_whitespace = b,
                "text.ignore_case" => settings.text.ignore_case = b,
                "text.ignore_eol" => settings.text.ignore_eol = b,
                "text.huge_warn" => settings.text.huge_warn = b,
                "text.show_ws" => settings.text.show_ws = b,
                _ => return Err(format!("no setter: {key}")),
            }
        }
        ValueKind::Choice(values) => {
            // 大小写不敏感：手打 `Light` 不该被拒；落盘一律用表里的写法。
            let hit = values
                .iter()
                .find(|c| c.eq_ignore_ascii_case(v))
                .ok_or_else(|| format!("not one of: {values:?}"))?;
            match key {
                "ui.theme" => settings.ui.theme = hit.to_string(),
                "ui.language" => settings.ui.language = hit.to_string(),
                "ui.density" => settings.ui.density = hit.to_string(),
                "ui.recent_mode" => settings.ui.recent_mode = hit.to_string(),
                "diff.level" => {
                    settings.diff.level = hit.parse::<u8>().map_err(|e| e.to_string())?
                }
                "diff.auto_refresh_sec" => {
                    settings.diff.auto_refresh_sec = hit.parse::<u32>().map_err(|e| e.to_string())?
                }
                "text.encoding" => settings.text.encoding = hit.to_string(),
                "text.align" => settings.text.align = hit.to_string(),
                "text.inline" => settings.text.inline = hit.to_string(),
                _ => return Err(format!("no setter: {key}")),
            }
        }
        ValueKind::Hidden => unreachable!("已在上面拦掉"),
    }

    // 已经没有"牵连项"要收窄了：定时刷新固定跟随比较级别（2026-11-06 删掉档位选择），
    // 所以改 `diff.level` 不会再把别的项拖着降。这里保留一句说明，免得以后又有人来加。
    Ok(())
}

/// 按值的类型渲染成 TOML 字面量（字符串一律加引号，`docs/CONVENTIONS.md`）。
fn render_value(kind: ValueKind, v: &str) -> String {
    match kind {
        ValueKind::Text { .. } => {
            let escaped = v.replace('\\', "\\\\").replace('"', "\\\"");
            format!("\"{escaped}\"")
        }
        // 枚举里存数字的那几个（`diff.level`）必须写成裸数字，
        // 写成 `"2"` 会让下一轮解析报 `invalid type: string, expected u8`。
        ValueKind::Choice(_) if v.chars().all(|c| c.is_ascii_digit()) => v.to_string(),
        ValueKind::Choice(_) => format!("\"{v}\""),
        // 字号写 `18.0` 而不是 `18`：读的人一眼知道它是小数。
        ValueKind::Number { .. } => format!("{:.1}", v.parse::<f64>().unwrap_or(0.0)),
        ValueKind::Int { .. } | ValueKind::Bool => v.to_string(),
        ValueKind::Hidden => v.to_string(),
    }
}

/// 把当前配置写回 TOML 文本：**以模板为骨架，只替换值**。
///
/// 不直接序列化的理由：`config.toml` 的第一读者是"想手改的用户"，
/// 注释就是它存在的意义。序列化出来的没有注释，
/// 用户点一次「应用」就永远失去那份说明。
///
/// ## 模板里没有的项要补进去
///
/// 只替换已有行有一个致命缺口：**旧版本写出的 `config.toml` 里没有新加的项**，
/// 用户在界面上改了它、提示也写着"已保存"，但文件里根本没这一行——重启就回到默认值。
/// 实测就踩了：会话日志保留天数/条数改了、提示成功、重启又是 30 / 2000。
///
/// 补的位置是**它自己那一段的末尾**：TOML 不允许同一个表头出现两次，
/// 所以不能另起一个 `[log]`，只能插进已有段体里。
pub fn to_toml(settings: &Settings, template: &str) -> String {
    let values = settings.flatten();
    let mut out = String::with_capacity(template.len() + 256);
    let mut section = String::new();

    for line in template.lines() {
        let trimmed = line.trim();

        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed[1..trimmed.len() - 1].to_string();
            out.push_str(line);
            out.push('\n');
            continue;
        }

        let replaced = if !trimmed.starts_with('#') {
            trimmed.find('=').and_then(|eq| {
                let raw_key = trimmed[..eq].trim().trim_matches('"');
                let full = if section.is_empty() {
                    raw_key.to_string()
                } else {
                    format!("{section}.{raw_key}")
                };
                let s = spec(&full)?;
                let (_, v) = values.iter().find(|(k, _)| *k == full)?;
                // 版本号界面不暴露（Hidden），但写回必须带上程序当前版本（F2-12）：
                // 旧文件骨架里的 `format = 1` 不能原样留在盘上，否则每次读都再迁一遍。
                if full == FORMAT_KEY {
                    return Some(format!("{raw_key} = {v}"));
                }
                if s.kind == ValueKind::Hidden {
                    return None;
                }
                Some(format!("{raw_key} = {}", render_value(s.kind, v)))
            })
        } else {
            None
        };

        match replaced {
            Some(new_line) => out.push_str(&new_line),
            None => out.push_str(line),
        }
        out.push('\n');
    }

    append_missing(&mut out, settings, &values);
    ensure_format_line(&mut out, settings.format);
    out
}

/// 配置版本号键名（历史名 `format`，已进旧配置文件与 dump，不改名）。
pub const FORMAT_KEY: &str = "format";

/// 写回的文件里必须有一行顶层 `format = <当前版本>`（F2-12）。
///
/// 旧骨架若本来就带这行，主循环已按当前版本替换；这里只补"整行缺失"的情况
/// （例如用户把 version 行删了，或很老的骨架没有它）。插在开头注释块之后、
/// 第一条非注释行之前，保持文件可读。
fn ensure_format_line(out: &mut String, format: u32) {
    let mut has = false;
    for line in out.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            break;
        }
        if t.split('=').next().map(|k| k.trim()) == Some(FORMAT_KEY) {
            has = true;
            break;
        }
    }
    if has {
        return;
    }
    let mut lines: Vec<String> = out.lines().map(str::to_string).collect();
    let mut at = 0usize;
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            at = i + 1;
        } else {
            break;
        }
    }
    lines.insert(at, format!("{FORMAT_KEY} = {format}"));
    lines.insert(at, String::new());
    let mut joined = lines.join("\n");
    joined.push('\n');
    *out = joined;
}

/// 把模板里缺失的可见项补进各自那一段的末尾。
///
/// 为什么不塞到文件最末尾：`[log]` 段可能不在最后，跟着写在末尾就落进了别的段，
/// 下次读出来是另一个键（或直接读不懂）。所以必须找"这一段的身体在哪结束"。
fn append_missing(out: &mut String, settings: &Settings, values: &[(&'static str, String)]) {
    let missing = missing_in_template(settings, out.as_str());
    if missing.is_empty() {
        return;
    }

    let mut lines: Vec<String> = out.lines().map(|l| l.to_string()).collect();

    // 每段"身体"的最后一行下标（`""` = 顶层）。
    // 段名可能本身带点（`log.sources` 里的键写成 `log.sources.shell.drop`），
    // 所以下面按"最长段名匹配"切键，而不是按第一个点切。
    let mut body_end: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut section = String::new();
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed[1..trimmed.len() - 1].to_string();
            continue;
        }
        // 注释不算身体：插在注释后面会让下一条注释看起来属于我们补的这行。
        if !trimmed.is_empty() && !trimmed.starts_with('#') {
            body_end.insert(section.clone(), i);
        }
    }

    let mut by_section: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for key in missing {
        let sec = body_end
            .keys()
            .filter(|s| !s.is_empty() && key.starts_with(&format!("{s}.")))
            .max_by_key(|s| s.len())
            .cloned()
            .unwrap_or_default();
        let field = if sec.is_empty() {
            key.to_string()
        } else {
            key[sec.len() + 1..].to_string()
        };
        let Some((_, v)) = values.iter().find(|(k, _)| *k == key) else {
            continue;
        };
        let Some(sp) = spec(key) else { continue };
        by_section
            .entry(sec)
            .or_default()
            .push(format!("{field} = {}", render_value(sp.kind, v)));
    }

    // 从后往前插，先处理靠后的段，前面段的下标就不会失效。
    let mut inserts: Vec<(usize, Vec<String>)> = Vec::new();
    for (sec, items) in by_section {
        let Some(at) = body_end.get(&sec).copied() else {
            // 整段都不在文件里（用户把段头删了）：硬插会造出一个重复表头，
            // 那是比"少一行"更坏的结果——留给 `missing_in_template` 去报。
            continue;
        };
        // 不加说明注释：core 层不许写用户可见文案（护栏 G-6），
        // 而这些项的解释本来就在内置模板的那几行注释里、界面上也写着。
        inserts.push((at + 1, items));
    }
    inserts.sort_by_key(|(i, _)| *i);
    for (at, block) in inserts.into_iter().rev() {
        for line in block.into_iter().rev() {
            lines.insert(at, line);
        }
    }

    *out = lines.join("\n");
    out.push('\n');
}

/// 诊断：哪些**可见**项在模板里找不到对应的行。
///
/// 找不到 = 用户在 `config.toml` 里看不见这一项 —— 正是旧栈 23 项隐形选项的成因。
pub fn missing_in_template(settings: &Settings, template: &str) -> Vec<&'static str> {
    let mut section = String::new();
    let mut seen = std::collections::BTreeSet::new();
    for line in template.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed[1..trimmed.len() - 1].to_string();
            continue;
        }
        if trimmed.starts_with('#') {
            continue;
        }
        if let Some(eq) = trimmed.find('=') {
            let raw_key = trimmed[..eq].trim().trim_matches('"');
            seen.insert(if section.is_empty() {
                raw_key.to_string()
            } else {
                format!("{section}.{raw_key}")
            });
        }
    }
    settings
        .flatten()
        .into_iter()
        .map(|(k, _)| k)
        .filter(|k| spec(k).map(|s| s.kind != ValueKind::Hidden).unwrap_or(true))
        .filter(|k| !seen.contains(*k))
        .collect()
}

/// 一条修改记录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingChange {
    pub key: &'static str,
    pub from: String,
    pub to: String,
}

pub fn differs(a: &Settings, b: &Settings) -> bool {
    a.flatten() != b.flatten()
}

pub fn diff(before: &Settings, after: &Settings) -> Vec<SettingChange> {
    let a = before.flatten();
    let b = after.flatten();
    a.iter()
        .filter_map(|(k, from)| {
            let to = b.iter().find(|(k2, _)| k2 == k).map(|(_, v)| v)?;
            if from == to {
                return None;
            }
            Some(SettingChange {
                key: spec(k).map(|s| s.key).unwrap_or(""),
                from: from.clone(),
                to: to.clone(),
            })
        })
        .collect()
}

/// 改配置属于"用户做了什么"，用 Info 记录。
pub const CHANGE_LEVEL: Level = Level::Info;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{default_template, parse};

    #[test]
    fn every_spec_key_exists_in_flatten() {
        let flat = Settings::default().flatten();
        let keys: Vec<&str> = flat.iter().map(|(k, _)| *k).collect();
        for s in SPECS {
            assert!(
                keys.contains(&s.key),
                "规格里的 {} 在 flatten 里不存在",
                s.key
            );
        }
    }

    #[test]
    fn every_flatten_key_has_a_spec() {
        // 反向：配置里有、规格里没有 = 又一个隐形选项。
        for (k, _) in Settings::default().flatten() {
            assert!(spec(k).is_some(), "配置项 {k} 没有值的规格");
        }
    }

    #[test]
    fn apply_rejects_unknown_out_of_range_and_hidden() {
        let mut s = Settings::default();
        assert!(apply(&mut s, "ui.nope", "x").is_err());
        assert!(apply(&mut s, "ui.font_ui_size", "999").is_err());
        assert!(apply(&mut s, "ui.theme", "neon").is_err());
        assert!(apply(&mut s, "ui.font_unified", "maybe").is_err());
        // 隐藏项不许通过通用入口改
        assert!(apply(&mut s, "format", "2").is_err());
        assert!(apply(&mut s, "log.sources", "a=b").is_err());
        assert!(apply(&mut s, "window.width", "800").is_err());
    }

    /// 定时档位那一项已经下线：**还能读进老配置，但不能写回来**。
    ///
    /// 老 `config.toml` 里留着 `auto_refresh_level = 3` 时，读配置不会失败
    /// （未知字段被忽略）；而 `apply` 必须拒绝这个键——否则界面或命令行还能把它
    /// 写回去，等于偷偷留了个后门。
    #[test]
    fn timer_level_key_is_no_longer_settable() {
        let mut s = Settings::default();
        assert!(
            apply(&mut s, "diff.auto_refresh_level", "3").is_err(),
            "已下线的键不该还能写"
        );
        // 间隔本身还在，且改档位不再牵连它。
        apply(&mut s, "diff.level", "3").unwrap();
        apply(&mut s, "diff.auto_refresh_sec", "60").unwrap();
        assert_eq!(s.diff.auto_refresh_sec, 60);
    }

    #[test]
    fn apply_accepts_and_normalizes() {
        let mut s = Settings::default();
        apply(&mut s, "ui.theme", "Dark").unwrap();
        assert_eq!(s.ui.theme, "dark", "大小写应归一化");
        apply(&mut s, "ui.font_ui_size", "24").unwrap();
        assert_eq!(s.ui.font_ui_size, 24.0);
        apply(&mut s, "ui.font_unified", "1").unwrap();
        assert!(s.ui.font_unified);
        apply(&mut s, "diff.level", "3").unwrap();
        assert_eq!(s.diff.level, 3);
    }

    #[test]
    fn toml_round_trip_keeps_comments_and_values() {
        let mut s = Settings::default();
        apply(&mut s, "ui.theme", "dark").unwrap();
        apply(&mut s, "ui.font_ui_size", "24").unwrap();
        apply(&mut s, "log.keep_days", "30").unwrap();

        let text = to_toml(&s, &default_template());
        assert!(text.contains('#'), "注释必须还在");
        assert!(text.contains("theme = \"dark\""));
        assert!(text.contains("font_ui_size = 24.0"));
        assert!(text.contains("keep_days = 30"));
        assert_eq!(parse(&text).unwrap().settings, s);
    }

    #[test]
    fn numeric_choice_is_written_as_a_number() {
        // `diff.level` 存 u8，写成 "2" 会让下次解析报类型错。
        let mut s = Settings::default();
        apply(&mut s, "diff.level", "2").unwrap();
        let text = to_toml(&s, &default_template());
        assert!(text.contains("level = 2\n"), "必须是裸数字: {text}");
        assert!(parse(&text).is_ok());
    }

    #[test]
    fn every_visible_spec_appears_in_the_default_template() {
        let missing = missing_in_template(&Settings::default(), &default_template());
        assert!(
            missing.is_empty(),
            "这些项在 config.toml 里找不到行: {missing:?}"
        );
    }

    #[test]
    fn to_toml_adds_keys_absent_from_an_old_template() {
        // 旧版本写出的 config.toml 里没有会话日志这两项。只替换已有行的写法
        // 会把新值静默丢掉：界面提示"已保存"、重启又回默认值（真实反馈）。
        let mut s = Settings::default();
        apply(&mut s, "log.session_keep_days", "7").unwrap();
        let old = "# 老配置\n[log]\nkeep_days = 45\n\n[window]\nwidth = 900\n";
        let text = to_toml(&s, old);

        assert!(text.contains("session_keep_days = 7"), "缺项要补进文件: {text}");
        // 不能造出第二个 `[log]`：TOML 不允许重复表头，整份文件会读不出来。
        assert_eq!(text.matches("[log]").count(), 1, "{text}");
        // 补的行要落在 `[log]` 段里，不能跑到 `[window]` 下面去。
        let log_at = text.find("[log]").unwrap();
        let win_at = text.find("[window]").unwrap();
        let key_at = text.find("session_keep_days").unwrap();
        assert!(log_at < key_at && key_at < win_at, "{text}");
        // 写出去再读回来，值还在（这才是"重启不回默认值"的判据）。
        assert_eq!(parse(&text).unwrap().settings.log.session_keep_days, 7);
        // 补进去的这两项从此不再算"模板里没有"。这份老配置本来也缺别的段
        // （整个 `[ui]` 都没有），那些不归这条测试管。
        let still = missing_in_template(&s, &text);
        assert!(
            !still.iter().any(|k| k.starts_with("log.session_keep")),
            "{text}\n仍有: {still:?}"
        );
    }

    /// F2-12：旧骨架里的 `format = 1` 写回时要换成当前版本；整行缺失时补一行顶层版本。
    #[test]
    fn to_toml_writes_back_current_format_version() {
        let s = Settings::default();
        // 老文件骨架：版本行是 1，写回后必须是当前版本。
        let old = "# old\nformat = 1\n[ui]\ntheme = \"light\"\n";
        let text = to_toml(&s, old);
        assert!(
            text.contains(&format!("format = {}", crate::config::SUPPORTED_FORMAT)),
            "写回要带当前版本：{text}"
        );
        assert!(!text.lines().any(|l| l.trim() == "format = 1"), "{text}");
        // 读回来不再触发迁移（版本已是当前）。
        let back = crate::config::parse(&text).unwrap();
        assert_eq!(back.settings.format, crate::config::SUPPORTED_FORMAT);

        // 骨架里根本没有版本行：补在开头注释之后，且能解析。
        let bare = "# title\n[ui]\ntheme = \"light\"\n";
        let text = to_toml(&s, bare);
        let at = text.find("format =").expect("缺行要补：{text}");
        let section = text.find("[ui]").unwrap();
        assert!(at < section, "版本行在第一个段头之前：{text}");
        let back = crate::config::parse(&text).unwrap();
        assert_eq!(back.settings.format, crate::config::SUPPORTED_FORMAT);
    }

    #[test]
    fn diff_reports_only_changed_keys() {
        let a = Settings::default();
        let mut b = a.clone();
        apply(&mut b, "ui.theme", "dark").unwrap();
        let d = diff(&a, &b);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].key, "ui.theme");
        assert!(differs(&a, &b));
        assert!(!differs(&a, &a.clone()));
    }

    #[test]
    fn three_font_fields_are_independent() {
        // 字体按控件类型分（规划 20.3）：界面族/界面字号 与 内容族/内容字号 各自独立。
        let mut s = Settings::default();
        apply(&mut s, "ui.font_ui_family", "Segoe UI").unwrap();
        apply(&mut s, "ui.font_content_family", "Consolas").unwrap();
        apply(&mut s, "ui.font_ui_size", "16").unwrap();
        apply(&mut s, "ui.font_content_size", "13").unwrap();
        assert_eq!(s.ui.font_ui_family, "Segoe UI");
        assert_eq!(s.ui.font_content_family, "Consolas");
        assert_eq!(s.ui.font_ui_size, 16.0);
        assert_eq!(s.ui.font_content_size, 13.0);
    }
}
