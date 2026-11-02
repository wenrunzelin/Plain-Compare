//! 文本比较会话的规则（编码 / 超大文件 / 对齐 / 行内粒度 / 三项忽略）。
//!
//! ## 为什么单独一个模块、却挂在 [`crate::SessionRules`] 里
//!
//! 旧栈是**一条记录、两套字段**（文件夹与文本各用其中子集，`03-§10.2`）。
//! 照这个来的话，会话记录只有一处 `rules`，进程里也只有一条传递路径
//! （草稿、文档、历史记录都用它），不必为文本再造一条。
//! 但两套字段关心的东西完全不同，混在一个 struct 里读代码要来回跳，
//! 所以**数据结构上分一层**：`SessionRules.text` 是这套，文件夹字段仍在外面。
//!
//! ## 默认值全部来自真实使用
//!
//! 每个"为什么是这个默认值"写在字段上方——那是被磨出来的，不是随手填的。

/// 超大文件阈值的**软件硬线**（MB）。超过它一律按超大文件处理，用户不能越过。
pub const HUGE_LIMIT_MB: u32 = 20;
/// 超大文件的出厂阈值（MB）：默认 5，通常只有真正的日志/导出文件才会撞上。
pub const DEFAULT_HUGE_MB: u32 = 5;
/// 超大文件的块大小（MB）。**常量，不进设置**：多一个旋钮就多一个用户猜不出后果的值。
pub const CHUNK_MB: u32 = 5;

/// 内置的「可比较的文本类型」（33 项，照旧栈 `cDefaultTextExts`）。
///
/// 为什么按扩展名而不是内容嗅探：判定要快、要可预期。嗅探只在用户**亲手选中**
/// 某个文件时兜底（文件夹页双击、会话编辑窗校验），不在这里。
/// 不含无扩展名的文件（`.gitignore` 这类）——那要"整名匹配"，等真有人提再说。
pub const DEFAULT_TEXT_EXTS: &str = ".txt;.log;.md;.ini;.cfg;.conf;.json;.xml;.html;.htm;\
.css;.js;.ts;.pas;.c;.h;.cpp;.hpp;.cs;.java;.py;.sh;.bat;.ps1;.sql;.csv;.yaml;.yml;\
.toml;.properties;.reg;.diff;.patch";

/// 把一个扩展名列表规整成**规范形**（分号分隔、小写、带前导点、去重、保序）。
///
/// 分隔符接受换行 / 回车 / 分号 / 逗号 / 空格 / Tab —— 用户从任何地方粘进来都能用
/// （旧栈 `NormalizeTextExts` 同一套）。返回空串 = 列表是空的。
pub fn normalize_exts(raw: &str) -> String {
    let mut seen: Vec<String> = Vec::new();
    let mut out = String::new();
    for piece in raw.split(['\r', '\n', ';', ',', ' ', '\t']) {
        let mut ext = piece.trim().to_lowercase();
        if ext.is_empty() {
            continue;
        }
        if !ext.starts_with('.') {
            ext.insert(0, '.');
        }
        if seen.iter().any(|e| *e == ext) {
            continue;
        }
        if !out.is_empty() {
            out.push(';');
        }
        out.push_str(&ext);
        seen.push(ext);
    }
    out
}

/// 规范形 → 列表。**空 = 用内置默认表**（不是"一个都不算文本"）：
/// 用户把编辑框清空的意思是"我不管了，按你内置的来"，旧栈也是这么解释的。
pub fn parse_exts(raw: &str) -> Vec<String> {
    let norm = normalize_exts(raw);
    let norm = if norm.is_empty() {
        DEFAULT_TEXT_EXTS.to_string()
    } else {
        norm
    };
    norm.split(';').map(|s| s.to_string()).collect()
}

/// 列表 → 规范形（给界面"一行一个"用：先把换行换成规范形再存）。
pub fn join_exts(exts: &[String]) -> String {
    normalize_exts(&exts.join(";"))
}

/// 这个文件名是不是"可比较的文本"。
///
/// **只此一份**：文件夹页双击、会话编辑窗校验、将来的配置窗口都调它——
/// 各写一份的下场是"双击能进、会话不让存"。无扩展名一律不放行。
pub fn is_text_ext_allowed(file_name: &str, raw: &str) -> bool {
    let lower = file_name.to_lowercase();
    let Some(dot) = lower.rfind('.') else {
        return false;
    };
    // `.gitignore` 这种"点在开头、后面没有别的点"的，扩展名是空的：不放行。
    if dot == 0 || dot + 1 >= lower.len() {
        return false;
    }
    let ext = &lower[dot..];
    parse_exts(raw).iter().any(|e| e == ext)
}

/// 文本编码。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Encoding {
    /// 自动检测（BOM → 严格 UTF-8 → ANSI 兜底）。默认。
    Auto,
    /// 强制 UTF-8。
    Utf8,
    /// 强制 UTF-16。
    Utf16,
    /// 强制系统默认 ANSI（简体中文 Windows 上是 GBK）。
    Ansi,
}

impl Default for Encoding {
    fn default() -> Self {
        Self::Auto
    }
}

/// 两侧行的配对方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    /// 最小编辑脚本派生的行配对：容忍中间插入/删除造成的整体位移。默认。
    Diff,
    /// 位置对齐：第 N 行对第 N 行。日志、CSV、定长记录那种"行号必须对上"的场合用。
    Strict,
}

impl Default for TextAlign {
    fn default() -> Self {
        Self::Diff
    }
}

/// 行内差异的粒度。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Inline {
    /// token 级：对中文友好（"总金额"→"金额合计"不会碎成删 3 增 4）。默认。
    Token,
    /// 字符级：更细，但中文行会碎。
    Char,
    /// 不做行内高亮，只标整行。
    Off,
}

impl Default for Inline {
    fn default() -> Self {
        Self::Token
    }
}

/// 文本会话的规则。缺字段（旧记录）一律走默认值——见 struct 上的 `serde(default)`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TextRules {
    /// 编码。默认自动检测。
    pub encoding: Encoding,
    /// 超大文件阈值（MB）：达到即**只读** + 按 [`CHUNK_MB`] 分块载入。1..=[`HUGE_LIMIT_MB`]。
    pub huge_file_mb: u32,
    /// 对齐方式。默认最小编辑脚本（diff）。
    pub align: TextAlign,
    /// 行内差异粒度。默认 token 级。
    pub inline: Inline,
    /// 忽略空白：**关**。打开后行照原样显示，"去掉空格/TAB 后相同"的行只算**不重要差异**
    /// （只影响统计，不改配对、不藏行）。
    pub ignore_whitespace: bool,
    /// 忽略大小写：**关**。它改变"有没有差异"的结论，绝不替用户打开（文本铁律 A）。
    pub ignore_case: bool,
    /// 忽略行尾符（LF / CRLF 差异不算差异）：**关**，理由同上。
    pub ignore_eol: bool,
}

impl Default for TextRules {
    fn default() -> Self {
        Self {
            encoding: Encoding::default(),
            huge_file_mb: DEFAULT_HUGE_MB,
            align: TextAlign::default(),
            inline: Inline::default(),
            // 三项忽略出厂全关。**任何时候都不许自动打开**：
            // 它们改变"有没有差异"的结论，等于替用户改判据。
            ignore_whitespace: false,
            ignore_case: false,
            ignore_eol: false,
        }
    }
}

impl TextRules {
    /// 把阈值夹回 1..=硬线。**读配置、界面收集、导入旧配置都过它**——
    /// 存着一个 100 只会让界面显示一个"看起来生效"的数。
    pub fn clamp_huge(v: u32) -> u32 {
        v.clamp(1, HUGE_LIMIT_MB)
    }

    /// 从**全局默认配置**造一份文本规则（新建文本会话时的起点）。
    ///
    /// `exts` 不在这里：可比较的文本类型是**全局判定**（文件夹页双击也算它），
    /// 不随会话走，所以留在 config 里，不进 `SessionRules`。
    pub fn from_settings(s: &crate::Settings) -> Self {
        let t = &s.text;
        let enc = match t.encoding.as_str() {
            "utf8" => Encoding::Utf8,
            "utf16" => Encoding::Utf16,
            "ansi" => Encoding::Ansi,
            _ => Encoding::Auto,
        };
        let align = match t.align.as_str() {
            "strict" => TextAlign::Strict,
            _ => TextAlign::Diff,
        };
        let inline = match t.inline.as_str() {
            "char" => Inline::Char,
            "off" => Inline::Off,
            _ => Inline::Token,
        };
        Self {
            encoding: enc,
            huge_file_mb: t.huge_file_mb,
            align,
            inline,
            ignore_whitespace: t.ignore_whitespace,
            ignore_case: t.ignore_case,
            ignore_eol: t.ignore_eol,
        }
        // 配置是手改的，什么都可能有：走一遍与记录同一条收窄路径。
        .normalize()
    }

    /// 读回来收窄一遍（陈旧记录里什么都可能有）。
    pub fn normalize(self) -> Self {
        Self {
            huge_file_mb: Self::clamp_huge(self.huge_file_mb),
            ..self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_design_table() {
        // 03-§10.2 那张表：编码自动、阈值 5、对齐 diff、行内 token、三项忽略全关。
        let r = TextRules::default();
        assert_eq!(r.encoding, Encoding::Auto);
        assert_eq!(r.huge_file_mb, DEFAULT_HUGE_MB);
        assert_eq!(r.align, TextAlign::Diff);
        assert_eq!(r.inline, Inline::Token);
        assert!(!r.ignore_whitespace);
        assert!(!r.ignore_case);
        assert!(!r.ignore_eol);
    }

    #[test]
    fn ext_list_normalizes_any_separator() {
        // 用户从任何地方粘：换行、分号、逗号、空格、Tab 都得认；
        // 补前导点、转小写、去重（大小写不同算同一个）、保序。
        let got = normalize_exts("TXT, .Html\nmd;txt\t.log");
        assert_eq!(got, ".txt;.html;.md;.log");
        assert_eq!(normalize_exts("   "), "", "全空白 = 空列表");
    }

    #[test]
    fn empty_ext_list_means_builtin_defaults() {
        // 清空编辑框的意思是"按你内置的来"，不是"一个都不算文本"。
        assert_eq!(parse_exts("").len(), DEFAULT_TEXT_EXTS.split(';').count());
        assert!(is_text_ext_allowed("a.md", ""));
        assert!(!is_text_ext_allowed("a.exe", ""));
    }

    #[test]
    fn ext_match_is_case_insensitive_and_needs_an_extension() {
        let exts = ".txt;.html";
        assert!(is_text_ext_allowed("A.TXT", exts));
        assert!(is_text_ext_allowed("D:////x////Index.HTML", exts));
        assert!(!is_text_ext_allowed("a.md", exts), "不在表里");
        assert!(!is_text_ext_allowed("Makefile", exts), "无扩展名不放行");
        assert!(!is_text_ext_allowed(".gitignore", exts), "点开头也不算扩展名");
        assert!(!is_text_ext_allowed("tail.", exts), "点结尾没有扩展名");
    }

    #[test]
    fn join_round_trips_through_the_ui_form() {
        // 界面里一行一个，存之前转规范形；再解析回来必须同序同值。
        let lines: Vec<String> = vec![".TXT".into(), "html".into(), ".md".into()];
        let joined = join_exts(&lines);
        assert_eq!(joined, ".txt;.html;.md");
        assert_eq!(parse_exts(&joined), vec![".txt", ".html", ".md"]);
    }

    #[test]
    fn from_settings_maps_strings_and_clamps() {
        let mut s = crate::Settings::default();
        s.text.encoding = "ansi".to_string();
        s.text.align = "strict".to_string();
        s.text.inline = "off".to_string();
        s.text.huge_file_mb = 999;
        s.text.ignore_eol = true;
        let r = TextRules::from_settings(&s);
        assert_eq!(r.encoding, Encoding::Ansi);
        assert_eq!(r.align, TextAlign::Strict);
        assert_eq!(r.inline, Inline::Off);
        assert_eq!(r.huge_file_mb, 20, "配置里的越界值也要收窄");
        assert!(r.ignore_eol);

        // 不认识的值一律落默认，不 panic、不保留垃圾
        s.text.encoding = "utf-9".to_string();
        assert_eq!(TextRules::from_settings(&s).encoding, Encoding::Auto);
    }

    #[test]
    fn clamp_keeps_the_threshold_inside_the_hard_line() {
        assert_eq!(TextRules::clamp_huge(0), 1, "0 不是合法阈值");
        assert_eq!(TextRules::clamp_huge(5), 5);
        assert_eq!(TextRules::clamp_huge(20), 20);
        assert_eq!(TextRules::clamp_huge(21), 20, "20 是硬线，不许越过");
        assert_eq!(TextRules::clamp_huge(9_999), 20);
    }

    #[test]
    fn normalize_only_widens_the_threshold() {
        let dirty = TextRules {
            huge_file_mb: 999,
            ..TextRules::default()
        }
        .normalize();
        assert_eq!(dirty.huge_file_mb, 20);
        // 别的字段不能被"顺手改一下"：忽略项是用户的判据，不该由收窄逻辑动。
        assert!(!dirty.ignore_whitespace);
    }

    #[test]
    fn round_trips_through_json() {
        let r = TextRules {
            encoding: Encoding::Ansi,
            huge_file_mb: 12,
            align: TextAlign::Strict,
            inline: Inline::Off,
            ignore_whitespace: true,
            ignore_case: true,
            ignore_eol: false,
        };
        let text = serde_json::to_string(&r).unwrap();
        // 落盘用可读值，不是数字下标：手改 state.json 的人能看懂。
        assert!(text.contains("\"ansi\""));
        assert!(text.contains("\"strict\""));
        assert!(text.contains("\"off\""));
        assert_eq!(serde_json::from_str::<TextRules>(&text).unwrap(), r);
    }

    #[test]
    fn missing_fields_fall_back_to_default() {
        // 旧记录里的 `rules` 没有 `text` 这一层，或者只写了半个对象：
        // 都必须读出默认值，而不是整条记录读失败（那会把用户历史全丢）。
        let r: TextRules = serde_json::from_str("{}").unwrap();
        assert_eq!(r, TextRules::default());
        let r: TextRules = serde_json::from_str("{\"huge_file_mb\": 8}").unwrap();
        assert_eq!(r.huge_file_mb, 8);
        assert_eq!(r.encoding, Encoding::Auto);
    }
}
