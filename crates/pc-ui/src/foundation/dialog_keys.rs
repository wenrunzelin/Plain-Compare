//! 模态对话框按钮的**字母快捷键**：文字前缀、Alt 模式下的下划线显示、按键匹配。
//!
//! 口径（2026-12-23 搭档定）：
//! - 无输入框的窗口直接按字母（按钮显示 `C取消`、`Y是`）；
//! - 有输入框的窗口必须 `Alt+字母`（避免和输入框打字串），按钮文字加**下划线**区别；
//! - `Enter` = 主按钮、`Esc` = 取消/关闭由各窗口自己的键分发接上，这里只提供字母部分。

use gpui::*;

pub(crate) const K_CANCEL: char = 'C';
pub(crate) const K_YES: char = 'Y';
pub(crate) const K_NO: char = 'N';
pub(crate) const K_DELETE: char = 'D';
pub(crate) const K_CLOSE: char = 'X';

/// 按钮文字的纯文本形式：中文紧排（`C取消`），英文标签加一个空格（`C Cancel`）。
pub(crate) fn label_text(key: char, label: &str) -> String {
    let ascii = label
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric());
    if ascii {
        format!("{key} {label}")
    } else {
        format!("{key}{label}")
    }
}

/// 给按钮用的标签元素：无 Alt 直接显示文字；有 Alt 在**文字下方加下划线**以便区分。
pub(crate) fn label_element(key: char, label: &str, needs_alt: bool) -> AnyElement {
    let text = label_text(key, label);
    if needs_alt {
        div().underline().child(text).into_any_element()
    } else {
        div().child(text).into_any_element()
    }
}

/// 纯判定：这个按键是不是触发了指定字母快捷键。
///
/// - `needs_alt = false`：不按 Ctrl / Alt 的该字母（Shift 不影响，大小写同一键）；
/// - `needs_alt = true`：必须按住 Alt，且不按 Ctrl；只按字母不触发。
pub(crate) fn matches_parts(
    key: &str,
    control: bool,
    alt: bool,
    accel: char,
    needs_alt: bool,
) -> bool {
    let mut chars = key.chars();
    let Some(c) = chars.next() else {
        return false;
    };
    if chars.next().is_some() || !c.eq_ignore_ascii_case(&accel) {
        return false;
    }
    if needs_alt {
        alt && !control
    } else {
        !alt && !control
    }
}

/// 从 gpui 按键事件判字母快捷键。
pub(crate) fn matches(ev: &KeyDownEvent, accel: char, needs_alt: bool) -> bool {
    matches_parts(
        ev.keystroke.key.as_str(),
        ev.keystroke.modifiers.control,
        ev.keystroke.modifiers.alt,
        accel,
        needs_alt,
    )
}

#[cfg(test)]
mod tests {
    // 显式导入：`use super::*` 会把 `gpui::*` 里的 `test` 属性宏带进来，遮蔽标准 `#[test]`。
    use super::{label_text, matches_parts, K_CANCEL, K_CLOSE, K_YES};

    #[test]
    fn label_text_attaches_key_to_chinese_and_spaces_ascii() {
        assert_eq!(label_text(K_CANCEL, "取消"), "C取消");
        assert_eq!(label_text(K_YES, "是"), "Y是");
        assert_eq!(label_text(K_CLOSE, "关闭"), "X关闭");
        assert_eq!(label_text(K_CANCEL, "Cancel"), "C Cancel");
    }

    #[test]
    fn plain_letter_does_not_fire_when_ctrl_or_alt_is_down() {
        assert!(matches_parts("c", false, false, K_CANCEL, false));
        assert!(matches_parts("C", false, false, K_CANCEL, false), "大写/Shift 同一键");
        assert!(!matches_parts("c", true, false, K_CANCEL, false));
        assert!(!matches_parts("c", false, true, K_CANCEL, false));
        assert!(!matches_parts("x", false, false, K_CANCEL, false));
        assert!(!matches_parts("cc", false, false, K_CANCEL, false));
    }

    #[test]
    fn alt_letter_requires_alt_and_no_ctrl() {
        assert!(matches_parts("c", false, true, K_CANCEL, true));
        assert!(!matches_parts("c", false, false, K_CANCEL, true));
        assert!(!matches_parts("c", true, true, K_CANCEL, true));
        assert!(!matches_parts("v", false, true, K_CANCEL, true));
    }

    /// 对话框只认裸字母（`C/Y/N/D/X`）与 `Enter/Esc`；`Ctrl+Z` 落到结果窗时不被任何按钮吃掉
    /// （撤销归主窗口三站分派，结果窗本身不接收）。
    #[test]
    fn ctrl_z_never_matches_any_dialog_button_key() {
        use super::{K_DELETE, K_NO};
        for accel in [K_CANCEL, K_YES, K_NO, K_DELETE, K_CLOSE] {
            assert!(!matches_parts("z", true, false, accel, false), "{accel} 不该接 Ctrl+Z");
            assert!(!matches_parts("z", true, false, accel, true), "{accel} 不该接 Ctrl+Z");
        }
    }
}
