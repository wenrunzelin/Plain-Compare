//! 选项窗口文本编辑的逐键逻辑。
//!
//! **为什么在集成测试里**：`pc-ui` 的 `div()` 长链已经把单个 crate 的宏展开预算
//! 用到临界，再加 `#[test]` 就报 `recursion limit reached while expanding #[test]`
//! ——那个报错看起来像代码有环，其实只是预算。
//!
//! 这类逻辑尤其需要能跑：键盘事件在自动化环境里合成不出来，
//! 所以只能把"按了这些键之后草稿该是什么"钉在单测里。

use pc_ui::{edit_key, number_key, EditAction};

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

// ---------- 数字格：只收数字 ----------

fn typed_num(keys: &[&str], allow_dot: bool) -> String {
    let mut buf = String::new();
    for k in keys {
        number_key(&mut buf, k, Some(k), allow_dot);
    }
    buf
}

#[test]
fn number_cell_takes_digits_only() {
    assert_eq!(typed_num(&["2", "0", "0", "0"], false), "2000");
    // 字母打不进去：整数项里 "3a0" 提交只会得到"值不合法"，不如当场拦住。
    assert_eq!(typed_num(&["3", "a", "0"], false), "30");
    // 负号也不收：范围由配置模块判，负值一律非法，何必让人白打一个减号。
    assert_eq!(typed_num(&["-", "5"], false), "5");
}

#[test]
fn integer_cell_rejects_decimal_point_but_number_cell_keeps_one() {
    // 字号是小数项（12.5）；保留天数是整数项，点上没意义。
    assert_eq!(typed_num(&["1", ".", "5"], true), "1.5");
    assert_eq!(typed_num(&["1", ".", "5"], false), "15");
    // 只留第一个点：`1.2.3` 送进去必然非法，后一个点直接吞掉。
    assert_eq!(typed_num(&["1", ".", "2", ".", "3"], true), "1.23");
}

#[test]
fn number_cell_commit_and_backspace_behave_like_text_cell() {
    let mut buf = "30".to_string();
    assert_eq!(
        number_key(&mut buf, "backspace", None, false),
        EditAction::Changed
    );
    assert_eq!(buf, "3");
    assert_eq!(
        number_key(&mut buf, "enter", None, false),
        EditAction::Commit
    );
    assert_eq!(
        number_key(&mut buf, "escape", None, false),
        EditAction::Cancel
    );
    assert_eq!(buf, "3", "提交与放弃都不该动草稿");
    // 清空到空串是允许的：调用方把它当"放弃这次改动"，不是非法值。
    let mut empty = String::new();
    assert_eq!(
        number_key(&mut empty, "backspace", None, false),
        EditAction::Changed
    );
    assert!(empty.is_empty());
}
