//! **光标移动 / 选区 / 键入 / IME 状态**（自 view/mod.rs 拆出，E7）：点选、方向键、扩选、全选、
//! 字符边界工具，以及 `type_text` / `ime_replace_range` 等输入落缓冲的口。行为不变。

use super::*;

impl ViewManager {
    // ------------------------------------------------------------ 光标移动 / 点选 / 输入（总控算光标）

    /// 光标按字节列设到某格（点击 / 键盘移动共用；`extend` = 保持选区锚点扩选）。
    ///
    /// 先 `flush` 提交未落笔的行内缓冲（换格是组边界）；行在窗口外 → `reveal` 换窗，
    /// 在窗口内但不在镜头里 → 只滚镜头。缺行格的列钳到 0。
    pub fn set_caret_at(
        &mut self,
        a: &mut Aligner,
        row: usize,
        side: usize,
        col: usize,
        extend: bool,
    ) -> bool {
        let total = a.count_rows();
        if total == 0 {
            return false;
        }
        let _ = self.flush(a);
        let mut row = row.min(total - 1);
        // 过滤视图下目标行可能被隐藏（查找/定位直接给对齐行下标）：落到最近的可见行。
        if !self.window.is_visible_row(row) && self.filter != TextFilter::All {
            row = self.window.nearest_visible_row(row);
        }
        let side = side.min(1);
        if self.window.in_window(row) {
            self.window.reveal_in_window(row);
        } else {
            let _ = self.window.reveal(a, row);
        }
        let max = self
            .window
            .cell(row, side)
            .map(|c| c.text.len())
            .unwrap_or(0);
        let col = col.min(max);
        let old = self.focus;
        if extend {
            let anchor = match self.selection {
                Some(s) if s.side == side => s.anchor,
                _ => old.map(|f| (f.row, f.col)).unwrap_or((row, col)),
            };
            self.selection = Some(Selection {
                side,
                anchor,
                head: (row, col),
            });
        } else {
            self.selection = None;
        }
        self.set_focus(Some(Focus { row, side, col }));
        true
    }

    /// 左/右移一格（字节列按字符边界走；到行首/行尾跨到相邻行的行尾/行首）。
    pub fn move_h(&mut self, a: &mut Aligner, dir: i32, extend: bool) -> bool {
        self.move_h_impl(a, dir, false, extend)
    }

    /// 按**词**左/右移（`Ctrl+←/→`）：跳过同类字符（空白 / 词 / 标点各自一类，
    /// 与旧编辑器 `char_class` 同口径）；行首/行尾跨行规则同 [`Self::move_h`]。
    pub fn move_h_word(&mut self, a: &mut Aligner, dir: i32, extend: bool) -> bool {
        self.move_h_impl(a, dir, true, extend)
    }

    fn move_h_impl(&mut self, a: &mut Aligner, dir: i32, by_word: bool, extend: bool) -> bool {
        let _ = self.flush(a);
        let Some(f) = self.focus else {
            return false;
        };
        let text = self
            .window
            .cell(f.row, f.side)
            .map(|c| c.text.clone())
            .unwrap_or_default();
        let (mut row, mut col) = (f.row, f.col.min(text.len()));
        if dir < 0 {
            if col > 0 {
                col = if by_word {
                    prev_word_col(&text, col)
                } else {
                    prev_char_boundary(&text, col)
                };
            } else if let Some(prev) = self.window.prev_visible_row(row) {
                row = prev;
                if !self.window.in_window(row) {
                    let _ = self.window.reveal(a, row);
                }
                col = self
                    .window
                    .cell(row, f.side)
                    .map(|c| c.text.len())
                    .unwrap_or(0);
            }
        } else if col < text.len() {
            col = if by_word {
                next_word_col(&text, col)
            } else {
                next_char_boundary(&text, col)
            };
        } else if let Some(next) = self.window.next_visible_row(row) {
            row = next;
            if !self.window.in_window(row) {
                let _ = self.window.reveal(a, row);
            }
            col = 0;
        }
        self.set_caret_at(a, row, f.side, col, extend)
    }

    /// 上/下移一行（列钳到目标格文本长；目标行在窗内只滚镜头，窗外换窗）。
    pub fn move_v(&mut self, a: &mut Aligner, dr: isize, extend: bool) -> bool {
        let _ = self.flush(a);
        let Some(f) = self.focus else {
            return false;
        };
        if self.window.total() == 0 || dr == 0 {
            return false;
        }
        let mut row = f.row;
        for _ in 0..dr.unsigned_abs() {
            let next = if dr < 0 {
                self.window.prev_visible_row(row)
            } else {
                self.window.next_visible_row(row)
            };
            match next {
                Some(r) => row = r,
                None => return false,
            }
        }
        self.set_caret_at(a, row, f.side, f.col, extend)
    }

    /// 行首 / 行尾（`to_end = true` 到行尾）。
    pub fn move_line_edge(&mut self, a: &mut Aligner, to_end: bool, extend: bool) -> bool {
        let _ = self.flush(a);
        let Some(f) = self.focus else {
            return false;
        };
        let col = if to_end {
            self.window
                .cell(f.row, f.side)
                .map(|c| c.text.len())
                .unwrap_or(0)
        } else {
            0
        };
        self.set_caret_at(a, f.row, f.side, col, extend)
    }

    /// 文档首 / 尾（`Ctrl+Home/End`，旧编辑器 `home(ctrl)` / `end(ctrl)` 同口径）。
    pub fn move_doc_edge(&mut self, a: &mut Aligner, to_end: bool, extend: bool) -> bool {
        let _ = self.flush(a);
        let Some(f) = self.focus else {
            return false;
        };
        if self.window.total() == 0 {
            return false;
        }
        let (row, col) = if to_end {
            let Some(last) = self.window.last_visible_row() else {
                return false;
            };
            let len = crate::view::history::cell_at(a, last, f.side)
                .map(|c| c.text.len())
                .unwrap_or(0);
            (last, len)
        } else {
            let Some(first) = self.window.first_visible_row() else {
                return false;
            };
            (first, 0)
        };
        self.set_caret_at(a, row, f.side, col, extend)
    }

    /// 在当前行**下方**插一个空占位行（`Ctrl+Enter`）：整行不让位，新行两栏缺行
    /// （主窗口/单行框画 45° 斜纹），光标落新行行首；键入后该栏转正（与旧口径一致）。
    /// 一次插行 = 一个撤销组（由 `insert_row_at` 负责关组）。
    pub fn insert_line_below(&mut self, a: &mut Aligner) -> bool {
        let Some(f) = self.focus else {
            return false;
        };
        self.insert_row_at(a, f.row, InsertWhere::After).is_some()
    }

    /// 反缩进（`Shift+Tab`）：选区覆盖的每一行（无选区只作用当前行）行首删掉一个 TAB
    /// 或最多 `spaces` 个前导空格；整批同一撤销组，选区与光标按删掉的字节数左移。
    /// 返回 `false` 表示没有一行有缩进可退。
    pub fn outdent(&mut self, a: &mut Aligner, spaces: usize) -> bool {
        let _ = self.flush(a);
        let side = self
            .selection
            .map(|s| s.side.min(1))
            .or_else(|| self.focus.map(|f| f.side.min(1)))
            .unwrap_or(0);
        let (r0, r1) = match self.selection {
            Some(sel) => {
                let ((ar, _), (hr, hc)) = if sel.anchor <= sel.head {
                    (sel.anchor, sel.head)
                } else {
                    (sel.head, sel.anchor)
                };
                let last = if hc == 0 && hr > ar { hr - 1 } else { hr };
                (ar, last)
            }
            None => {
                let Some(f) = self.focus else {
                    return false;
                };
                (f.row, f.row)
            }
        };
        let total = self.window.total();
        if total == 0 || r0 >= total {
            return false;
        }
        let r1 = r1.min(total - 1);
        let mut cuts: std::collections::HashMap<usize, (usize, usize)> = std::collections::HashMap::new();
        for r in r0..=r1 {
            let Some(old) = crate::view::history::cell_at(a, r, side) else {
                continue;
            };
            let cut = indent_cut(&old.text, spaces);
            if cut == 0 {
                continue;
            }
            let new_text = old.text[cut..].to_string();
            if self
                .apply_prim(
                    a,
                    Prim::SetRow {
                        row: r,
                        side,
                        text: new_text,
                    },
                )
                .is_ok()
            {
                cuts.insert(r, (cut, 0));
            }
        }
        if cuts.is_empty() {
            self.close_group(a);
            return false;
        }
        let shift = |(r, c): (usize, usize)| -> (usize, usize) {
            match cuts.get(&r) {
                Some((cut, _)) => (r, c.saturating_sub(*cut)),
                None => (r, c),
            }
        };
        let new_focus = if let Some(sel) = self.selection {
            let anchor = shift(sel.anchor);
            let head = shift(sel.head);
            self.selection = Some(Selection {
                side: sel.side,
                anchor,
                head,
            });
            Focus {
                row: head.0,
                side: sel.side,
                col: head.1,
            }
        } else if let Some(f) = self.focus {
            let (_, col) = shift((f.row, f.col));
            Focus {
                row: f.row,
                side,
                col,
            }
        } else {
            return false;
        };
        let line = self.addr_range(a, r0, r1, side);
        self.note_edit_line(TextEditKind::Text, side, line);
        self.pending_caret = Some(AfterCaret::Fixed(new_focus));
        self.close_group(a);
        true
    }

    /// 全选当前栏（锚在首行行首、头在末行行尾；光标落末行行尾）。
    pub fn select_all(&mut self, a: &mut Aligner) -> bool {
        let _ = self.flush(a);
        let total = self.window.total();
        if total == 0 {
            return false;
        }
        let side = self.focus.map(|f| f.side).unwrap_or(0);
        let last = total - 1;
        let end = self
            .window
            .cell(last, side)
            .map(|c| c.text.len())
            .or_else(|| {
                a.get_view(last, 1).rows.into_iter().next().and_then(|p| {
                    if side == 0 {
                        p.a.map(|c| c.text.len())
                    } else {
                        p.b.map(|c| c.text.len())
                    }
                })
            })
            .unwrap_or(0);
        self.selection = Some(Selection {
            side,
            anchor: (0, 0),
            head: (last, end),
        });
        self.set_focus(Some(Focus {
            row: last,
            side,
            col: end,
        }));
        true
    }

    /// 设选区区间（诊断 / 鼠标拖选共用）：先 `flush` 关组，行列钳到有效范围，
    /// 选区按 `side` 记，光标落 `head`。`anchor == head` 表示点选（空选区）。
    pub fn set_selection_range(
        &mut self,
        a: &mut Aligner,
        side: usize,
        anchor: (usize, usize),
        head: (usize, usize),
    ) -> bool {
        let total = a.count_rows();
        if total == 0 {
            return false;
        }
        let _ = self.flush(a);
        let side = side.min(1);
        let clamp = |(r, c): (usize, usize), w: &ViewWindow| -> (usize, usize) {
            let r = r.min(total - 1);
            let t = w.cell(r, side).map(|c| c.text.as_str()).unwrap_or("");
            let mut c = c.min(t.len());
            while c > 0 && !t.is_char_boundary(c) {
                c -= 1;
            }
            (r, c)
        };
        let anchor = clamp(anchor, &self.window);
        let head = clamp(head, &self.window);
        if !self.window.in_window(head.0) {
            self.window.reveal(a, head.0);
        }
        self.selection = Some(Selection { side, anchor, head });
        self.set_focus(Some(Focus {
            row: head.0,
            side,
            col: head.1,
        }));
        true
    }

    /// 当前选区的文本；没有选区（或选区为空）→ 焦点行文本。
    pub fn selected_or_line_text(&self) -> String {
        let Some(sel) = self.selection else {
            let Some(f) = self.focus else {
                return String::new();
            };
            return self
                .window
                .cell(f.row, f.side)
                .map(|c| c.text.clone())
                .unwrap_or_default();
        };
        let ((r0, c0), (r1, c1)) = if sel.anchor <= sel.head {
            (sel.anchor, sel.head)
        } else {
            (sel.head, sel.anchor)
        };
        if r0 == r1 {
            let t = self
                .window
                .cell(r0, sel.side)
                .map(|c| c.text.clone())
                .unwrap_or_default();
            return t
                .get(c0.min(t.len())..c1.min(t.len()))
                .unwrap_or("")
                .to_string();
        }
        let mut parts: Vec<String> = Vec::new();
        for r in r0..=r1 {
            let t = self
                .window
                .cell(r, sel.side)
                .map(|c| c.text.clone())
                .unwrap_or_default();
            let s = if r == r0 { c0.min(t.len()) } else { 0 };
            let e = if r == r1 { c1.min(t.len()) } else { t.len() };
            parts.push(t.get(s..e).unwrap_or("").to_string());
        }
        parts.join("\n")
    }

    /// **键入 / 上屏**（统一入口）：焦点格未在行内编辑先 `begin_edit`；含换行的输入走
    /// `input_text` 的结构操作（劈行 / 粘贴多行）。返回是否接受了输入。
    pub fn type_text(&mut self, a: &mut Aligner, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        let Some(f) = self.focus else {
            return false;
        };
        let other_cell = self
            .inline()
            .map(|b| b.row != f.row || b.side != f.side)
            .unwrap_or(false);
        if other_cell {
            let _ = self.flush(a);
        }
        if self.focus.is_none() {
            return false;
        }
        if self.inline().is_none() && !self.begin_edit(a) {
            return false;
        }
        self.input_text(a, text)
    }

    /// 焦点格未在行内编辑先 `begin_edit`；已在别的格编辑先 `flush`。
    fn ensure_inline_edit(&mut self, a: &mut Aligner) -> bool {
        let Some(f) = self.focus else {
            return false;
        };
        let other_cell = self
            .inline()
            .map(|b| b.row != f.row || b.side != f.side)
            .unwrap_or(false);
        if other_cell {
            let _ = self.flush(a);
        }
        if self.focus.is_none() {
            return false;
        }
        if self.inline().is_none() && !self.begin_edit(a) {
            return false;
        }
        true
    }

    /// 输入法组字区（当前行内缓冲里的字节区间，连带所在行/栏）。
    pub fn ime_marked(&self) -> Option<(usize, usize, usize, usize)> {
        let b = self.inline()?;
        b.marked.map(|(s, e)| (b.row, b.side, s, e))
    }

    /// 平台说组字结束：只清标记、不动正文。
    pub fn ime_unmark(&mut self) {
        self.edit.unmark();
    }

    /// **输入法替换**（组字更新 / 上屏 / 取消）：替换区间优先级
    /// `平台给的单元格内字节区间 > 上次记下的组字区 > 当前选区（同一格）> 光标处`。
    ///
    /// `mark = true` 把新写入段记成组字区（空串 = 取消组字）；`mark = false` 清标记。
    /// 含换行仍走 `apply_multiline` 结构操作（不把换行写进单行缓冲）。
    pub fn ime_replace_range(
        &mut self,
        a: &mut Aligner,
        range: Option<(usize, usize)>,
        text: &str,
        mark: bool,
    ) -> bool {
        if !self.ensure_inline_edit(a) {
            return false;
        }
        let Some(b) = self.inline() else {
            return false;
        };
        let (brow, bside, blen, bcol, marked) = (b.row, b.side, b.text.len(), b.col, b.marked);
        let sel_range = self
            .selection
            .filter(|s| {
                s.side == bside
                    && s.anchor.0 == brow
                    && s.head.0 == brow
                    && s.anchor != s.head
            })
            .map(|s| {
                if s.anchor.1 <= s.head.1 {
                    (s.anchor.1, s.head.1)
                } else {
                    (s.head.1, s.anchor.1)
                }
            });
        let (mut start, mut end) = range.or(marked).or(sel_range).unwrap_or((bcol, bcol));
        start = floor_byte(&b.text, start.min(blen));
        end = floor_byte(&b.text, end.min(blen));
        if start > end {
            std::mem::swap(&mut start, &mut end);
        }
        self.selection = None;
        let line = self.addr_of_row(a, brow, bside);
        match self.edit.replace_span(start, end, text, mark) {
            InlineEdit::Unchanged | InlineEdit::AtLineStart => false,
            InlineEdit::Replace { .. } => {
                self.sync_col_from_buffer();
                self.note_edit_if_unset_line(TextEditKind::Text, bside, line);
                true
            }
            InlineEdit::Multiline { lines, caret_col } => {
                self.note_edit_if_unset_line(TextEditKind::Text, bside, line);
                self.apply_multiline(a, brow, bside, lines, caret_col);
                true
            }
        }
    }

    /// **退格键**：有选区先删选区（与 Delete 键 / 右键「删除」同一条路，删后光标落选区首）；
    /// 无选区时焦点格未在行内编辑先 `begin_edit`，再退一个字素簇；行首 → 并行（并入本侧上一行）。
    pub fn backspace_key(&mut self, a: &mut Aligner) -> bool {
        if self.selection.is_some() {
            let (row, side) = self.focus.map(|f| (f.row, f.side)).unwrap_or((0, 0));
            return self.ctx_delete_selection_or_row(a, row, side);
        }
        if self.inline().is_none() && !self.begin_edit(a) {
            return false;
        }
        // 行首退格 = 并行：把本行（含缓冲里已改的文本）接到本侧上一行行尾。
        if self.inline().is_some_and(|b| b.col == 0) {
            return self.backspace_join_prev(a);
        }
        let ok = self.backspace();
        if ok {
            let (row, side) = self.focus.map(|f| (f.row, f.side)).unwrap_or((0, 0));
            let line = self.addr_of_row(a, row, side);
            self.note_edit_if_unset_line(TextEditKind::Text, side, line);
        }
        ok
    }

    /// **行首退格（并行）**：把当前格（含行内缓冲文本）接到本侧上一行行尾，当前行本侧置缺
    /// （双缺删对齐行）。上一行 = 本侧往前最近一个**有格的**对齐行（跳过缺行格与空占位行）。
    fn backspace_join_prev(&mut self, a: &mut Aligner) -> bool {
        let Some(b) = self.inline() else {
            return false;
        };
        let (row, side, cur_text) = (b.row, b.side, b.text.clone());
        let has_cell = crate::view::history::cell_at(a, row, side).is_some();
        if !has_cell && cur_text.is_empty() {
            self.edit.cancel();
            return false;
        }
        let mut prev: Option<(usize, CellOut)> = None;
        let mut r = row;
        while r > 0 {
            r -= 1;
            if let Some(c) = crate::view::history::cell_at(a, r, side) {
                prev = Some((r, c));
                break;
            }
        }
        let Some((prow, pcell)) = prev else {
            return false; // 本侧第一行：没有上一行可并
        };
        let ptext = pcell.text;
        let paddr = pcell.addr;
        self.edit.cancel();
        let line = self.addr_range(a, prow, row, side);
        self.note_edit_line(TextEditKind::Text, side, line);
        let merged = format!("{ptext}{cur_text}");
        let col = ptext.len();
        if self
            .apply_prim(
                a,
                Prim::SetRow {
                    row: prow,
                    side,
                    text: merged.clone(),
                },
            )
            .is_err()
        {
            self.close_group(a);
            return false;
        }
        self.null_side_row_in_tx(a, row, side);
        let at = Focus {
            row: prow,
            side,
            col,
        };
        // 关组段重配可能把合并后的行挪到别的下标：按原行地址/合并文本锚找回。
        self.pending_caret = Some(AfterCaret::Anchor(CaretAnchor {
            focus: at,
            addr: paddr,
            text: Some(merged),
            blank: false,
        }));
        self.close_group(a);
        true
    }

    /// **Delete 键**：有选区先删选区（与退格 / 右键「删除」同一条路，删后光标落选区首）；
    /// 没选区删光标后一个字（行中）；光标在行尾 → 并行（并入本侧下一行）。
    pub fn delete_forward(&mut self, a: &mut Aligner) -> bool {
        if self.selection.is_some() {
            let (row, side) = self.focus.map(|f| (f.row, f.side)).unwrap_or((0, 0));
            return self.ctx_delete_selection_or_row(a, row, side);
        }
        self.flush(a);
        let Some(f) = self.focus else {
            return false;
        };
        let Some(cur) = crate::view::history::cell_at(a, f.row, f.side) else {
            return false;
        };
        let cur_addr = cur.addr;
        let text = cur.text;
        if f.col >= text.len() {
            // 行尾 Delete = 并行：把本侧下一行接到本行行尾；本侧没有下一行 → 不动。
            return self.delete_join_next(a, f, cur_addr, &text);
        }
        let end = next_char_boundary(&text, f.col);
        let new = format!("{}{}", &text[..f.col], &text[end..]);
        let col = f.col.min(new.len());
        let line = self.addr_of_row(a, f.row, f.side);
        self.note_edit_if_unset_line(TextEditKind::Text, f.side, line);
        if self.set_row_text(a, f.row, f.side, &new) {
            self.set_focus(Some(Focus {
                row: f.row,
                side: f.side,
                col,
            }));
            true
        } else {
            false
        }
    }

    /// **行尾 Delete（并行）**：把本侧下一行（本行之后最近一个**有格的**对齐行；跳过缺行格
    /// 与空占位行）接到本行行尾，那一行本侧置缺（双缺删对齐行）。光标留在原行尾。
    fn delete_join_next(
        &mut self,
        a: &mut Aligner,
        f: Focus,
        cur_addr: Option<Addr>,
        cur: &str,
    ) -> bool {
        let side = f.side.min(1);
        let total = a.count_rows();
        let mut next: Option<(usize, String)> = None;
        let mut r = f.row.saturating_add(1);
        while r < total {
            if let Some(c) = crate::view::history::cell_at(a, r, side) {
                next = Some((r, c.text));
                break;
            }
            r += 1;
        }
        let Some((nrow, ntext)) = next else {
            return false;
        };
        let line = self.addr_range(a, f.row, nrow, side);
        self.note_edit_line(TextEditKind::Text, side, line);
        let merged = format!("{cur}{ntext}");
        let col = cur.len();
        if self
            .apply_prim(
                a,
                Prim::SetRow {
                    row: f.row,
                    side,
                    text: merged.clone(),
                },
            )
            .is_err()
        {
            self.close_group(a);
            return false;
        }
        self.null_side_row_in_tx(a, nrow, side);
        let at = Focus {
            row: f.row,
            side,
            col,
        };
        // 关组段重配可能把合并后的行挪到别的下标：按原行地址/合并文本锚找回。
        self.pending_caret = Some(AfterCaret::Anchor(CaretAnchor {
            focus: at,
            addr: cur_addr,
            text: Some(merged),
            blank: false,
        }));
        self.close_group(a);
        true
    }

    /// 导航条点击/查找定位：把目标行带进窗并把光标放它行首（上下留 3 行）。
    pub fn goto_row(&mut self, a: &Aligner, row: usize) {
        let total = a.count_rows();
        if total == 0 {
            self.set_focus(None);
            return;
        }
        let row = row.min(total - 1);
        // 过滤视图：目标行被隐藏时落在最近的可见行上（`reveal` 返回实际显示的那一行）。
        let shown = self.window.reveal(a, row);
        let side = self.focus.map(|f| f.side).unwrap_or(0);
        self.set_focus(Some(Focus {
            row: shown,
            side,
            col: 0,
        }));
    }
}


/// 字符三分类（与旧编辑器 `char_class` 同口径）：空白 / 词（字母数字下划线 + 汉字）/ 标点。
#[derive(PartialEq, Eq)]
enum WordClass {
    Space,
    Word,
    Punct,
}

fn word_class(c: char) -> WordClass {
    if c.is_whitespace() {
        WordClass::Space
    } else if c.is_alphanumeric() || c == '_' {
        WordClass::Word
    } else {
        WordClass::Punct
    }
}

/// 从 `col` 往左跳一个词（字节列）。
fn prev_word_col(text: &str, col: usize) -> usize {
    let col = floor_byte(text, col);
    if col == 0 {
        return 0;
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let end = chars.partition_point(|(i, _)| *i < col);
    if end == 0 {
        return 0;
    }
    let cls = word_class(chars[end - 1].1);
    let mut i = end;
    while i > 0 && word_class(chars[i - 1].1) == cls {
        i -= 1;
    }
    chars.get(i).map(|(b, _)| *b).unwrap_or(text.len())
}

/// 从 `col` 往右跳一个词（字节列）。
fn next_word_col(text: &str, col: usize) -> usize {
    let col = floor_byte(text, col);
    if col >= text.len() {
        return text.len();
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let start = chars.partition_point(|(i, _)| *i < col);
    if start >= chars.len() {
        return text.len();
    }
    let cls = word_class(chars[start].1);
    let mut i = start;
    while i < chars.len() && word_class(chars[i].1) == cls {
        i += 1;
    }
    chars.get(i).map(|(b, _)| *b).unwrap_or(text.len())
}

/// 反缩进要删掉的**字节数**：行首一个 TAB 删 1；否则最多 `spaces` 个前导空格。
/// （TAB/空格都是 ASCII，删掉的字节数等于显示缩进档。）
fn indent_cut(line: &str, spaces: usize) -> usize {
    if line.starts_with('\t') {
        return 1;
    }
    line.bytes().take_while(|b| *b == b' ').take(spaces).count()
}

fn floor_byte(text: &str, mut col: usize) -> usize {
    col = col.min(text.len());
    while col > 0 && !text.is_char_boundary(col) {
        col -= 1;
    }
    col
}

fn prev_char_boundary(text: &str, col: usize) -> usize {
    let mut c = col.min(text.len());
    if c == 0 {
        return 0;
    }
    c -= 1;
    while c > 0 && !text.is_char_boundary(c) {
        c -= 1;
    }
    c
}

fn next_char_boundary(text: &str, col: usize) -> usize {
    let mut c = col.min(text.len());
    if c >= text.len() {
        return text.len();
    }
    c += 1;
    while c < text.len() && !text.is_char_boundary(c) {
        c += 1;
    }
    c.min(text.len())
}

