//! 选项窗口文本编辑的逐键逻辑。
//!
//! **为什么在集成测试里**：`pc-ui` 的 `div()` 长链已经把单个 crate 的宏展开预算
//! 用到临界，再加 `#[test]` 就报 `recursion limit reached while expanding #[test]`
//! ——那个报错看起来像代码有环，其实只是预算。
//!
//! 这类逻辑尤其需要能跑：键盘事件在自动化环境里合成不出来，
//! 所以只能把"按了这些键之后草稿该是什么"钉在单测里。

use pc_ui::{edit_key, EditAction};

fn typed(keys: &[&str]) -> String {
    let mut buf = String::new();
    for k in keys {
        edit_key(&mut buf, k, Some(k));
    }
    buf
}

#[test]
fn typing_appends_characters() {
    assert_eq!(typed(&["S", "i", "m", "S", "u", "n"]), "SimSun");
}

#[test]
fn shift_uses_key_char_so_case_is_kept() {
    // 真事件里 key 是 "s"、key_char 是 "S"——取 key_char 才不会全变小写。
    let mut buf = String::new();
    edit_key(&mut buf, "s", Some("S"));
    assert_eq!(buf, "S");
}

#[test]
fn backspace_removes_one_char() {
    let mut buf = "Segoe".to_string();
    assert_eq!(edit_key(&mut buf, "backspace", None), EditAction::Changed);
    assert_eq!(buf, "Sego");
}

#[test]
fn enter_and_escape_leave_the_buffer_alone() {
    // 提交与放弃由调用方决定，纯函数不该改草稿——否则重试时草稿已经脏了。
    let mut buf = "Consolas".to_string();
    assert_eq!(edit_key(&mut buf, "enter", None), EditAction::Commit);
    assert_eq!(buf, "Consolas");
    assert_eq!(edit_key(&mut buf, "escape", None), EditAction::Cancel);
    assert_eq!(buf, "Consolas");
}

#[test]
fn control_keys_are_ignored() {
    let mut buf = String::new();
    assert_eq!(edit_key(&mut buf, "f1", None), EditAction::Ignored);
    assert_eq!(edit_key(&mut buf, "tab", Some("\t")), EditAction::Ignored);
    assert_eq!(buf, "");
}

#[test]
fn spaces_and_punctuation_are_accepted() {
    // "Segoe UI" 里有空格；路径里有点与斜杠——这两种输入都要能进来。
    assert_eq!(typed(&["S", "e", "g", "o", "e", " ", "U", "I"]), "Segoe UI");
    assert_eq!(typed(&["d", ":", "/", "x"]), "d:/x");
}
