//! 快捷键键位字符串的通用机制（从 `command.rs` 拆出，2026-12-20）。
//!
//! 命令标识、默认键位、菜单分组等产品规格都在 `app/command.rs`；这里只留
//! 「键位串的归一化 / 校验 / 给人看的图例」这类任何软件都可能用到的纯函数。

/// 把内部键名翻译成给人看的写法：`ctrl-alt-o` → `Ctrl+Alt+O`。
///
/// 为什么必须翻译：内部名是**存储格式**（gpui 的键名），直接上屏就成了
/// "ctrl-comma" 这种东西（2026-11-17 搭档在菜单里看到的）。
/// 另外**单字母按键名不合适给用户看**——`O` 与 `0` 在字体里本就难分。
///
/// 只做"分隔符与大小写"这一层，不做本地化文案（那是语言资源的事）。
pub fn pretty_binding(raw: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    for token in raw.split(['-', '+']) {
        let t = token.trim();
        if t.is_empty() {
            continue;
        }
        parts.push(match t {
            "ctrl" => "Ctrl".to_string(),
            "alt" => "Alt".to_string(),
            "shift" => "Shift".to_string(),
            "cmd" | "win" | "super" => "Win".to_string(),
            "comma" => ",".to_string(),
            "period" | "dot" => ".".to_string(),
            "slash" => "/".to_string(),
            "backslash" => "\\".to_string(),
            "semicolon" => ";".to_string(),
            "quote" => "'".to_string(),
            "minus" => "-".to_string(),
            "equal" => "=".to_string(),
            "space" => "Space".to_string(),
            "enter" | "return" => "Enter".to_string(),
            "escape" | "esc" => "Esc".to_string(),
            "tab" => "Tab".to_string(),
            "delete" | "del" => "Del".to_string(),
            "backspace" => "Backspace".to_string(),
            "up" => "↑".to_string(),
            "down" => "↓".to_string(),
            "left" => "←".to_string(),
            "right" => "→".to_string(),
            "home" => "Home".to_string(),
            "end" => "End".to_string(),
            "pageup" => "PgUp".to_string(),
            "pagedown" => "PgDn".to_string(),
            other => {
                // 功能键 f1..f12、单字母、数字：统一大写；其余原样。
                if other.chars().all(|c| c.is_ascii_alphanumeric()) {
                    other.to_uppercase()
                } else {
                    other.to_string()
                }
            }
        });
    }
    parts.join("+")
}

/// 键位字符串的问题。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingError {
    Empty,
    /// 出现了不认识的字符（只允许小写字母、数字、短横线）
    IllegalChar {
        ch: char,
    },
    /// 段数太多（修饰键 + 主键，最多 4 段）
    TooManyParts {
        parts: usize,
    },
    /// 有空段（连续两个短横线，或首尾有短横线）
    EmptyPart,
    /// 最后一段是修饰键，没有主键
    ModifierOnly,
    /// 修饰键后面又出现了主键（`a-b` 这种）
    NonModifierBeforeLast {
        segment: String,
    },
}

impl BindingError {
    /// 机器可读的原因文本（进日志，不进界面）。
    pub fn detail(&self) -> String {
        match self {
            Self::Empty => "empty".to_string(),
            Self::IllegalChar { ch } => format!("illegal char {ch:?}"),
            Self::TooManyParts { parts } => format!("too many parts ({parts})"),
            Self::EmptyPart => "empty segment".to_string(),
            Self::ModifierOnly => "modifier without a key".to_string(),
            Self::NonModifierBeforeLast { segment } => {
                format!("non-modifier before last segment ({segment})")
            }
        }
    }
}

const MODIFIERS: [&str; 8] = [
    "ctrl", "control", "alt", "shift", "cmd", "win", "super", "meta",
];

/// 归一化：加号 → 短横线，转小写，去首尾空白。
///
/// 用户在配置里写 `Ctrl+Shift+T` 是最自然的写法，没有理由强迫他记 gpui 的格式。
pub fn normalize_binding(s: &str) -> String {
    s.trim().to_ascii_lowercase().replace('+', "-")
}

/// 校验键位。**这一步不能省**：gpui 的 `KeyBinding::new` 解析失败会 panic，
/// 而键位来自用户可编辑的配置文件——一行写错就变成"程序打不开"。
///
/// 校验规则比 gpui 略严（只允许小写字母 / 数字 / 短横线），换来的是
/// "凡是过得去的，gpui 一定解得开"。
pub fn validate_binding(raw: &str) -> Result<String, BindingError> {
    let s = normalize_binding(raw);
    if s.is_empty() {
        return Err(BindingError::Empty);
    }
    if let Some(ch) = s
        .chars()
        .find(|c| !(c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-'))
    {
        return Err(BindingError::IllegalChar { ch });
    }

    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() > 4 {
        return Err(BindingError::TooManyParts { parts: parts.len() });
    }
    if parts.iter().any(|p| p.is_empty()) {
        return Err(BindingError::EmptyPart);
    }

    let (last, rest) = parts.split_last().expect("parts 非空");
    if MODIFIERS.contains(last) {
        return Err(BindingError::ModifierOnly);
    }
    for seg in rest {
        if !MODIFIERS.contains(seg) {
            return Err(BindingError::NonModifierBeforeLast {
                segment: (*seg).to_string(),
            });
        }
    }

    Ok(s)
}

#[cfg(test)]
mod pretty_tests {
    use super::pretty_binding;

    #[test]
    fn translates_modifiers_and_symbols() {
        assert_eq!(pretty_binding("ctrl-alt-o"), "Ctrl+Alt+O");
        assert_eq!(pretty_binding("ctrl-comma"), "Ctrl+,");
        assert_eq!(pretty_binding("shift-f3"), "Shift+F3");
        assert_eq!(pretty_binding("f5"), "F5");
        assert_eq!(pretty_binding("alt-enter"), "Alt+Enter");
        assert_eq!(pretty_binding("ctrl-shift-x"), "Ctrl+Shift+X");
        // 键帽名与 Enter/Tab/Del 同属键盘图例，不随界面语言变（G-6：core 不出中文）。
        assert_eq!(pretty_binding("ctrl-space"), "Ctrl+Space");
        assert_eq!(pretty_binding("backspace"), "Backspace");
    }

    #[test]
    fn empty_and_odd_input_do_not_panic() {
        assert_eq!(pretty_binding(""), "");
        assert_eq!(pretty_binding("ctrl--o"), "Ctrl+O");
    }
}
