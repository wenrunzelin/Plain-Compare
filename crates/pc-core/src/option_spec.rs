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
/// 界面语言的可选值。
pub const LANG_VALUES: &[&str] = &["zh-CN", "en-US"];
/// 界面疏密的可选值。
pub const DENSITY_VALUES: &[&str] = &["compact", "normal", "comfortable"];
/// 比较级别的可选值（存的是数字，但语义上是三档）。
pub const DIFF_LEVEL_VALUES: &[&str] = &["1", "2", "3"];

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
                "log.keep_days" => settings.log.keep_days = n as u32,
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
                "diff.level" => {
                    settings.diff.level = hit.parse::<u8>().map_err(|e| e.to_string())?
                }
                _ => return Err(format!("no setter: {key}")),
            }
        }
        ValueKind::Hidden => unreachable!("已在上面拦掉"),
    }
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
    out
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
            assert!(keys.contains(&s.key), "规格里的 {} 在 flatten 里不存在", s.key);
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
        assert!(missing.is_empty(), "这些项在 config.toml 里找不到行: {missing:?}");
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
