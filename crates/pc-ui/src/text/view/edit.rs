//! **编辑器**（E3：行内编辑；E4 接行间编排）。
//!
//! 口径（2026-12-15 定）：**编辑器只做文本编辑**——不知道对齐、地址、槽位、版本、撤销、
//! `mark_version`、`rev`。总控在把用户定位到目标后，把"要编辑的那一格文本"交给它；
//! 它返回纯文本结果（[`InlineEdit`]），由总控翻成对对齐侧的 `Prim`。
//!
//! 三条硬规矩：
//! 1. **临时文本不进表**：正在编辑的那一格文本只活在 [`InlineBuffer`] 里，总控 `flush`
//!    取走提交才写对齐表；
//! 2. **单行缓冲永远不含换行**：含换行/多行的输入不塞进缓冲，直接产 [`InlineEdit::Multiline`]
//!    （由总控做劈行/粘贴多行的结构操作）；
//! 3. 状态里**没有整篇副本**：手上只有一格（`row/side/text/orig/col`），不是 `Vec<String>`。
//!
//! 自带的光标只是**显示用**（总控是权威：调用前定位、刷新后恢复都经 [`Editor::set_cursor`]）。
//! 本文件不 import 对齐类型与行表。

use unicode_segmentation::UnicodeSegmentation;

use super::Focus;

/// 一次行内输入的结果（纯文本 / 结构意图；不知道对齐）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InlineEdit {
    /// 还是一行：这一格整格替换成 `text`（**只改缓冲**，还没写表）。
    Replace { text: String },
    /// 输入含换行：这一格要劈成多行（`lines.len() >= 2`：首行接光标前、末行接光标后，
    /// 中间是整行）。`caret_col` 是处理完后光标应落在**末行**的字节列
    /// （粘贴的尾部之后：Enter 的 `"\n"` → 0，粘贴 `"a\nb"` → 1）。
    /// 本格缓冲就此结束；总控做完结构操作后在新行重新 `begin`。
    Multiline { lines: Vec<String>, caret_col: usize },
    /// 行内退格时**光标已在行首**：不是行内能删的（并行属于行间动作，由总控另处理）。
    AtLineStart,
    /// 没有变化（空输入 / 没有缓冲 / 空退格等）。
    Unchanged,
}

/// 正在行内编辑的一格（临时文本只活在编辑器里，**不进表**；永远不含 `\n`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineBuffer {
    pub row: usize,
    pub side: usize,
    /// 缓冲里的当前文本（**不含换行**）。
    pub text: String,
    /// 进缓冲时的原文本（判断有没有真的改）。
    pub orig: String,
    /// 光标（字节列，始终落在字符边界上）。
    pub col: usize,
    /// 输入法组字区（缓冲内字节区间）；没在组字时 `None`。
    pub marked: Option<(usize, usize)>,
}

impl InlineBuffer {
    pub fn dirty(&self) -> bool {
        self.text != self.orig
    }
}

/// 编辑器状态（文本编辑态；只持一格行内缓冲）。
#[derive(Debug, Default)]
pub struct Editor {
    /// 显示用光标（权威在总控；总控 `set_cursor` 同步进来）。
    cursor: Option<Focus>,
    /// 正在行内编辑的那一格（E4 再加行间/选区/组字态）。
    inline: Option<InlineBuffer>,
}

impl Editor {
    pub fn new() -> Self {
        Self::default()
    }

    /// 总控设光标（调用前定位、刷新后恢复都走这里）。
    pub fn set_cursor(&mut self, focus: Option<Focus>) {
        self.cursor = focus;
    }

    pub fn cursor(&self) -> Option<Focus> {
        self.cursor
    }

    // ------------------------------------------------------------ 行内缓冲

    /// 总控开始编辑一格：传入 `(行下标, 栏名, 当前文本, 光标字节列)`。
    ///
    /// - 还没在编辑 / 同一格 → `true`（同一格保留缓冲文本、只同步光标列）；
    /// - 已在**别格**编辑 → `false`（总控应先 `flush` 或 `cancel`，不许悄悄换格丢缓冲）。
    pub fn begin(&mut self, row: usize, side: usize, text: &str, col: usize) -> bool {
        match &mut self.inline {
            Some(b) if b.row == row && b.side == side => {
                b.col = floor_boundary(&b.text, col);
                true
            }
            Some(_) => false,
            None => {
                let col = floor_boundary(text, col);
                self.inline = Some(InlineBuffer {
                    row,
                    side,
                    text: text.to_owned(),
                    orig: text.to_owned(),
                    col,
                    marked: None,
                });
                true
            }
        }
    }

    pub fn inline(&self) -> Option<&InlineBuffer> {
        self.inline.as_ref()
    }

    pub fn is_editing(&self) -> bool {
        self.inline.is_some()
    }

    /// 行内输入：在光标处插入 `s`（单行）。
    ///
    /// - 不含换行 → 进缓冲，光标前移，返回 `Replace{新全文}`；
    /// - 含换行（`\n` / `\r\n` / `\r`）→ **不把换行写进缓冲**：按"光标前 + 输入 + 光标后"
    ///   切开返回 `Multiline`，并结束本格缓冲。
    pub fn input(&mut self, s: &str) -> InlineEdit {
        let Some(b) = self.inline.as_mut() else {
            return InlineEdit::Unchanged;
        };
        if s.is_empty() {
            return InlineEdit::Unchanged;
        }
        let col = floor_boundary(&b.text, b.col);
        b.col = col;
        if !s.contains(['\n', '\r']) {
            b.marked = None;
            b.text.insert_str(col, s);
            b.col = col + s.len();
            return InlineEdit::Replace {
                text: b.text.clone(),
            };
        }
        let norm = normalize_newlines(s);
        let mut joined = String::with_capacity(b.text.len() + norm.len());
        joined.push_str(&b.text[..col]);
        joined.push_str(&norm);
        joined.push_str(&b.text[col..]);
        let lines: Vec<String> = joined.split('\n').map(str::to_owned).collect();
        let caret_col = norm.rsplit('\n').next().map_or(0, str::len);
        // 这一行要劈开了：本格缓冲结束（总控处理完结构后在新行重新 begin）。
        self.inline = None;
        InlineEdit::Multiline { lines, caret_col }
    }

    /// 行内退格：删光标前一个字素簇；光标在行首 → [`InlineEdit::AtLineStart`]。
    pub fn backspace(&mut self) -> InlineEdit {
        let Some(b) = self.inline.as_mut() else {
            return InlineEdit::Unchanged;
        };
        let col = floor_boundary(&b.text, b.col);
        b.col = col;
        if col == 0 {
            return InlineEdit::AtLineStart;
        }
        let start = prev_boundary(&b.text, col);
        b.marked = None;
        b.text.replace_range(start..col, "");
        b.col = start;
        InlineEdit::Replace {
            text: b.text.clone(),
        }
    }

    /// 当前行内组字区（缓冲内字节区间）。
    pub fn marked(&self) -> Option<(usize, usize)> {
        self.inline.as_ref().and_then(|b| b.marked)
    }

    /// 平台说组字结束：只清标记，不动正文。
    pub fn unmark(&mut self) {
        if let Some(b) = self.inline.as_mut() {
            b.marked = None;
        }
    }

    /// 替换缓冲内 `[start, end)`（组字更新 / 上屏 / 替换选区共用）。
    ///
    /// - `mark = true`：把刚写进去的那一段记成新的组字区（空串 → 取消组字）；
    /// - `mark = false`：清掉组字标记（上屏 / 普通替换）；
    /// - 文本含换行 → 仍走 [`InlineEdit::Multiline`]（不把换行写进单行缓冲）。
    pub fn replace_span(
        &mut self,
        start: usize,
        end: usize,
        text: &str,
        mark: bool,
    ) -> InlineEdit {
        let Some(b) = self.inline.as_mut() else {
            return InlineEdit::Unchanged;
        };
        let start = floor_boundary(&b.text, start.min(end));
        let end = floor_boundary(&b.text, end.max(start));
        if text.contains(['\n', '\r']) {
            let norm = normalize_newlines(text);
            let mut joined = String::with_capacity(b.text.len() + norm.len());
            joined.push_str(&b.text[..start]);
            joined.push_str(&norm);
            joined.push_str(&b.text[end..]);
            let lines: Vec<String> = joined.split('\n').map(str::to_owned).collect();
            let caret_col = norm.rsplit('\n').next().map_or(0, str::len);
            self.inline = None;
            return InlineEdit::Multiline { lines, caret_col };
        }
        b.text.replace_range(start..end, text);
        b.col = start + text.len();
        b.marked = if mark && !text.is_empty() {
            Some((start, b.col))
        } else {
            None
        };
        InlineEdit::Replace {
            text: b.text.clone(),
        }
    }

    /// 取走缓冲的**提交**：改过 → `Some((行下标, 栏名, 新文本))`；没改过 → `None`。
    /// 不管哪种，缓冲都结束（清掉）。
    pub fn take_commit(&mut self) -> Option<(usize, usize, String)> {
        let b = self.inline.take()?;
        (b.text != b.orig).then_some((b.row, b.side, b.text))
    }

    /// 丢弃缓冲（取消编辑，不写表）。返回是否丢掉了缓冲。
    pub fn cancel(&mut self) -> bool {
        self.inline.take().is_some()
    }
}

// ------------------------------------------------------------ 文本工具（都按字符边界/字素簇）

/// 把字节列钳到 `text` 的长度以内的**字符边界**（不落在多字节字符中间）。
fn floor_boundary(text: &str, mut col: usize) -> usize {
    col = col.min(text.len());
    while col > 0 && !text.is_char_boundary(col) {
        col -= 1;
    }
    col
}

/// `col` 之前那一个**字素簇**的起点（`col` 必须在字符边界且 > 0）。
fn prev_boundary(text: &str, col: usize) -> usize {
    let mut last = 0;
    for (i, _) in text[..col].grapheme_indices(true) {
        last = i;
    }
    last
}

/// 输入里的换行统一成 `\n`（`\r\n` / `\r` 都算一个换行；单行缓冲永不存换行）。
fn normalize_newlines(s: &str) -> String {
    if !s.contains('\r') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn begin_editor(text: &str, col: usize) -> Editor {
        let mut e = Editor::new();
        e.set_cursor(Some(Focus { row: 2, side: 1, col }));
        assert!(e.begin(2, 1, text, col));
        e
    }

    /// E3：单行输入进缓冲（临时文本不进表由总控侧判），光标跟着走；缓冲永不存换行。
    #[test]
    fn single_line_input_stays_in_buffer() {
        let mut e = begin_editor("abcd", 1);
        let out = e.input("X");
        assert_eq!(out, InlineEdit::Replace { text: "aXbcd".into() });
        let b = e.inline().unwrap();
        assert_eq!((b.text.as_str(), b.col), ("aXbcd", 2));
        assert!(b.dirty());
        assert!(!b.text.contains('\n'));
    }

    /// E3：**含换行不塞进单行缓冲** → 返回 `Multiline`（劈行段），缓冲结束。
    #[test]
    fn newline_input_produces_multiline_and_never_stores_newline() {
        // 在 "abcd" 的第 2 列输入 Enter：["ab", "cd"]，光标落末行行首。
        let mut e = begin_editor("abcd", 2);
        let out = e.input("\n");
        assert_eq!(
            out,
            InlineEdit::Multiline {
                lines: vec!["ab".into(), "cd".into()],
                caret_col: 0
            }
        );
        assert!(e.inline().is_none(), "那一行要劈开：本格缓冲结束");

        // 粘贴多行："aX" / "Y" / "Zbcd"（光标在粘贴内容尾部：末行第 1 列）。
        let mut e = begin_editor("abcd", 1);
        let out = e.input("X\nY\r\nZ");
        assert_eq!(
            out,
            InlineEdit::Multiline {
                lines: vec!["aX".into(), "Y".into(), "Zbcd".into()],
                caret_col: 1
            }
        );
        assert!(!format!("{e:?}").contains("\\n"), "编辑器状态里没有换行文本");
    }

    /// E3：行内退格删光标前一个字素簇（多字节字符也整字删）；行首给 `AtLineStart`。
    #[test]
    fn backspace_deletes_previous_grapheme_and_reports_line_start() {
        let mut e = begin_editor("汉字a", 7); // 末列（'a' 之后）
        assert_eq!(e.backspace(), InlineEdit::Replace { text: "汉字".into() });
        assert_eq!(e.inline().unwrap().col, 6, "按字素簇：'a' 删了，列落到 '字' 之后");
        assert_eq!(e.backspace(), InlineEdit::Replace { text: "汉".into() });
        assert_eq!(e.inline().unwrap().col, 3, "多字节汉字整字删");
        assert_eq!(e.backspace(), InlineEdit::Replace { text: "".into() });
        assert_eq!(e.inline().unwrap().col, 0);
        assert_eq!(e.backspace(), InlineEdit::AtLineStart, "行首退格不是行内动作");
    }

    /// E3：只有真的改过才提交；没改过取提交为空并结束缓冲；`cancel` 丢弃不提交。
    #[test]
    fn take_commit_only_when_dirty() {
        let mut e = begin_editor("abc", 1);
        assert_eq!(e.take_commit(), None, "没改过不产生提交");
        assert!(!e.is_editing());

        let mut e = begin_editor("abc", 1);
        e.input("Z");
        assert_eq!(e.take_commit(), Some((2, 1, "aZbc".to_string())));
        assert!(!e.is_editing());

        let mut e = begin_editor("abc", 1);
        e.input("Z");
        assert!(e.cancel());
        assert!(!e.is_editing());
        assert_eq!(e.take_commit(), None);
    }

    /// E3：同一格 `begin` 只同步光标列（保留缓冲文本）；别格还在编辑时拒绝。
    #[test]
    fn begin_same_cell_syncs_col_other_cell_refuses() {
        let mut e = begin_editor("abc", 1);
        e.input("X");
        assert!(e.begin(2, 1, "abc", 3), "同一格：只同步列，保留缓冲");
        let b = e.inline().unwrap();
        assert_eq!((b.text.as_str(), b.col), ("aXbc", 3));
        assert!(!e.begin(0, 0, "zzz", 0), "别格还在编辑 → 拒绝（总控先 flush/cancel）");
    }
}
