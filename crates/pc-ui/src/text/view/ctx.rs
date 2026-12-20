//! **文本页右键菜单的视图动作**（2026-12-16 恢复）：菜单状态/渲染在 gpui 适配层，
//! 这里放纯视图逻辑（可单测）。
//!
//! 口径（照旧 `editor.rs`）：
//! - 正文右键：剪切 / 复制 / 粘贴 / 删除 / 清空选中行为空白行；
//!   有选区 → 作用于选区（整行都被选区覆盖的行置缺行，不是留空行）；无选区 →
//!   作用于落点那一整行（剪切/删除 = 清成空行，行还在）；
//! - 行号槽右键：删除这一行（该侧没有这一行 = 设为缺行；双缺则同组删行）；
//!   落点行在选区里 → 作用于整段选区（逐行从下往上做，同一撤销组）。

use super::*;

/// 字符边界向下取整（与 caret.rs 的 floor_byte 同口径）。
fn floor_byte(text: &str, mut col: usize) -> usize {
    col = col.min(text.len());
    while col > 0 && !text.is_char_boundary(col) {
        col -= 1;
    }
    col
}

impl ViewManager {
    /// 右键落点行是否在选区里（同侧 + 行列比较；选区外的右键会清选区再落光标）。
    pub fn selection_has(&self, row: usize, side: usize, col: usize) -> bool {
        let Some(sel) = self.selection else {
            return false;
        };
        if sel.side != side.min(1) {
            return false;
        }
        let (a, b) = if sel.anchor <= sel.head {
            (sel.anchor, sel.head)
        } else {
            (sel.head, sel.anchor)
        };
        let p = (row, col);
        p >= a && p <= b
    }

    /// 右键作用行范围（含两端）：落点行在选区里 → 整段选区；否则只有落点这一行。
    /// 选区终点在"下一行行首"（`col==0`）时收一行回来，避免多算一行。
    pub fn ctx_rows(&self, row: usize, side: usize) -> (usize, usize) {
        let Some(sel) = self.selection else {
            return (row, row);
        };
        if sel.side != side.min(1) {
            return (row, row);
        }
        let ((r0, _), (r1, c1)) = if sel.anchor <= sel.head {
            (sel.anchor, sel.head)
        } else {
            (sel.head, sel.anchor)
        };
        if row < r0 || row > r1 {
            return (row, row);
        }
        let last = if c1 == 0 && r1 > r0 { r1 - 1 } else { r1 };
        (r0, last)
    }

    /// 选区里**整行覆盖**的那一行：该侧置缺行（`NullRow`，不是设为空行）；双侧都缺时
    /// 同组追加 `DeleteRow` 删掉对齐行。该侧本来就没这行（缺行）则不动。
    fn null_side_row_in_tx(&mut self, a: &mut Aligner, row: usize, side: usize) {
        if crate::view::history::cell_at(a, row, side).is_none() {
            return;
        }
        if self.apply_prim(a, Prim::NullRow { row, side }).is_err() {
            return;
        }
        if a.test_null_row(row) {
            let _ = self.apply_prim(a, Prim::DeleteRow { row });
        }
    }

    /// 把当前选区的内容删掉（记进当前组，**不关组**）；返回光标应落的 `(行, 栏, 列)`。
    /// 口径：同一行 → 行内删这一段（选中整行内容 → 置缺行）；跨行 → 首行删段尾、
    /// 尾行删段头，首/中/尾凡**整行内容都在选区里**的行按整行删——该侧置缺行
    /// （双缺同组删对齐行）；只有保留前后缀的行才 `SetRow`（与「设为空行」不同）。
    fn delete_selection_into_tx(&mut self, a: &mut Aligner) -> Option<(usize, usize, usize)> {
        let sel = self.selection?;
        let side = sel.side.min(1);
        let ((r0, c0), (r1, c1)) = if sel.anchor <= sel.head {
            (sel.anchor, sel.head)
        } else {
            (sel.head, sel.anchor)
        };
        let total = a.count_rows();
        if total == 0 {
            return None;
        }
        let r0 = r0.min(total - 1);
        let r1 = r1.min(total - 1);
        if r0 > r1 {
            return None;
        }
        if r0 == r1 {
            let old = crate::view::history::cell_at(a, r0, side)?;
            let s = floor_byte(&old.text, c0);
            let e = floor_byte(&old.text, c1.max(s));
            if e <= s {
                self.selection = None;
                return Some((r0, side, s));
            }
            if s == 0 && e >= old.text.len() {
                // 整行内容都被选中删掉：该侧置缺行（不是留一条空行）。
                self.null_side_row_in_tx(a, r0, side);
                self.selection = None;
                return Some((r0, side, 0));
            }
            let new = format!("{}{}", &old.text[..s], &old.text[e..]);
            if new != old.text {
                let _ = self.apply_prim(
                    a,
                    Prim::SetRow {
                        row: r0,
                        side,
                        text: new,
                    },
                );
            }
            self.selection = None;
            return Some((r0, side, s));
        }

        // 跨行：先做首/尾行保留前后缀的部分删除（不改行数），再把整行覆盖的行
        // **从下往上**置缺（双缺删行），行下标不漂移。
        let mut full_rows: Vec<usize> = Vec::new();
        let mut head_col = 0usize;
        if c0 == 0 {
            full_rows.push(r0);
        } else if let Some(old) = crate::view::history::cell_at(a, r0, side) {
            let s = floor_byte(&old.text, c0);
            if s == 0 {
                full_rows.push(r0);
            } else {
                if s < old.text.len() {
                    let new = old.text[..s].to_string();
                    let _ = self.apply_prim(
                        a,
                        Prim::SetRow {
                            row: r0,
                            side,
                            text: new,
                        },
                    );
                }
                head_col = s;
            }
        }
        for r in (r0 + 1)..r1 {
            full_rows.push(r);
        }
        if c1 > 0 {
            if let Some(old) = crate::view::history::cell_at(a, r1, side) {
                let e = floor_byte(&old.text, c1);
                if e >= old.text.len() {
                    full_rows.push(r1);
                } else if e > 0 {
                    let new = old.text[e..].to_string();
                    let _ = self.apply_prim(
                        a,
                        Prim::SetRow {
                            row: r1,
                            side,
                            text: new,
                        },
                    );
                }
            }
        }
        for r in full_rows.into_iter().rev() {
            self.null_side_row_in_tx(a, r, side);
        }
        self.selection = None;
        Some((r0, side, head_col))
    }

    /// 菜单「剪切 / 删除」共用：有选区删选区；没选区把落点那一行清成空行（行还在、号还在）。
    pub fn ctx_delete_selection_or_row(&mut self, a: &mut Aligner, row: usize, side: usize) -> bool {
        let side = side.min(1);
        let kind = if self.selection.is_some() {
            TextEditKind::DeleteSelection
        } else {
            TextEditKind::ClearRow
        };
        self.ctx_delete_or_clear_as(a, row, side, kind)
    }

    /// 右键/快捷键「剪切」：与删除同一路，只把日志标签换成「剪切」。
    pub fn ctx_cut_selection_or_row(&mut self, a: &mut Aligner, row: usize, side: usize) -> bool {
        self.ctx_delete_or_clear_as(a, row, side.min(1), TextEditKind::Cut)
    }

    fn ctx_delete_or_clear_as(
        &mut self,
        a: &mut Aligner,
        row: usize,
        side: usize,
        kind: TextEditKind,
    ) -> bool {
        let side = side.min(1);
        self.commit_inline_to_tx(a);
        // 操作对象行地址必须在删除前取（整行删掉/并掉后行号就没了）：有选区用选区覆盖的
        // 首尾行地址，无选区用落点行地址。只有真做了删除/清空（下面有实改）时才由
        // `close_group` 记标签；没动表时关组会清掉它（不写日志）。
        let line = if let Some(sel) = self.selection {
            let ((sr0, _), (sr1, sc1)) = if sel.anchor <= sel.head {
                (sel.anchor, sel.head)
            } else {
                (sel.head, sel.anchor)
            };
            let total = a.count_rows();
            if total == 0 {
                String::new()
            } else {
                let r0 = sr0.min(total - 1);
                let r1 = sr1.min(total - 1);
                let last = if sc1 == 0 && r1 > r0 { r1 - 1 } else { r1 };
                self.addr_range(a, r0, last, side)
            }
        } else {
            self.addr_of_row(a, row, side)
        };
        self.note_edit_line(kind, side, line);
        let mut any = false;
        if self.selection.is_some() {
            if let Some((r, s, c)) = self.delete_selection_into_tx(a) {
                self.pending_caret = Some(AfterCaret::Fixed(Focus { row: r, side: s, col: c }));
                any = true;
            }
            self.selection = None;
        } else if let Some(old) = crate::view::history::cell_at(a, row, side) {
            if !old.text.is_empty() {
                if self
                    .apply_prim(
                        a,
                        Prim::SetRow {
                            row,
                            side,
                            text: String::new(),
                        },
                    )
                    .is_ok()
                {
                    self.pending_caret =
                        Some(AfterCaret::Fixed(Focus { row, side, col: 0 }));
                    any = true;
                }
            }
        }
        self.close_group(a);
        any
    }

    /// 菜单「粘贴」：有选区先删选区；再在光标处插入剪贴板文本。
    /// 单行文本直接把「删选区 + 插入」记成同一撤销组（不经过窗口快照，避免旧文本）；
    /// 含换行的多行粘贴仍走 `type_text` 的劈行/粘贴多行结构操作。
    pub fn ctx_paste(&mut self, a: &mut Aligner, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        self.commit_inline_to_tx(a);
        let had_sel = self.selection.is_some();
        let side = self
            .selection
            .map(|s| s.side.min(1))
            .or_else(|| self.focus.map(|f| f.side))
            .unwrap_or(0);
        // 粘贴操作对象行地址：有选区按选区首尾行，无选区按光标行（删选区前取）。
        let line = if let Some(sel) = self.selection {
            let ((sr0, _), (sr1, sc1)) = if sel.anchor <= sel.head {
                (sel.anchor, sel.head)
            } else {
                (sel.head, sel.anchor)
            };
            let total = a.count_rows();
            if total == 0 {
                String::new()
            } else {
                let r0 = sr0.min(total - 1);
                let r1 = sr1.min(total - 1);
                let last = if sc1 == 0 && r1 > r0 { r1 - 1 } else { r1 };
                self.addr_range(a, r0, last, side)
            }
        } else {
            self.focus
                .map(|f| self.addr_of_row(a, f.row, f.side))
                .unwrap_or_default()
        };
        if had_sel {
            // 有选区时先删选区：多行走这里会先关一组（记“删除选区”），再另起一组粘贴。
            self.note_edit_line(TextEditKind::DeleteSelection, side, line.clone());
        }
        let mut target = self.focus;
        if let Some((r, s, c)) = self.delete_selection_into_tx(a) {
            target = Some(Focus { row: r, side: s, col: c });
        }
        self.selection = None;
        self.set_focus(target);
        let Some(f) = target else {
            self.close_group(a);
            return had_sel;
        };
        if !text.contains(['\n', '\r']) {
            let Some(cell) = crate::view::history::cell_at(a, f.row, f.side) else {
                self.close_group(a);
                return had_sel;
            };
            let c = floor_byte(&cell.text, f.col);
            let new = format!("{}{}{}", &cell.text[..c], text, &cell.text[c..]);
            self.note_edit_line(TextEditKind::Paste, f.side, line);
            let ok = self
                .apply_prim(
                    a,
                    Prim::SetRow {
                        row: f.row,
                        side: f.side,
                        text: new,
                    },
                )
                .is_ok();
            if ok {
                self.pending_caret = Some(AfterCaret::Fixed(Focus {
                    row: f.row,
                    side: f.side,
                    col: c + text.len(),
                }));
            }
            self.close_group(a);
            return ok || had_sel;
        }
        // 多行：先把选区删除关组（重取窗口），再走结构化的多行输入。
        self.pending_caret = Some(AfterCaret::Fixed(f));
        self.close_group(a);
        self.note_edit_line(TextEditKind::Paste, side, line);
        let ok = self.type_text(a, text);
        if self.inline().is_some() {
            self.flush(a);
        }
        ok || had_sel
    }

    /// 菜单「清空选中行并设为空白行」（`ClearContent`）：有选区清选区行，否则清落点行。
    pub fn ctx_clear_rows(&mut self, a: &mut Aligner, row: usize, side: usize) -> bool {
        let side = side.min(1);
        let (r0, r1) = self.ctx_rows(row, side);
        self.clear_content(a, r0..(r1 + 1), side)
    }

    /// 菜单「删除这一行（该侧没有这一行）」（`ClearSide` / 设为缺行）：
    /// 有选区作用于整段选区行，否则只作用落点行；**从下往上**逐行置缺（双缺同组删行）。
    pub fn ctx_clear_side_rows(
        &mut self,
        a: &mut Aligner,
        row: usize,
        side: usize,
    ) -> bool {
        let side = side.min(1);
        let (r0, r1) = self.ctx_rows(row, side);
        self.commit_inline_to_tx(a);
        let total = a.count_rows();
        let line = if total == 0 {
            String::new()
        } else {
            self.addr_range(a, r0.min(total - 1), r1.min(total - 1), side)
        };
        self.note_edit_line(TextEditKind::ClearSide, side, line);
        let mut any = false;
        let mut rr = r1;
        loop {
            if rr < a.count_rows() && crate::view::history::cell_at(a, rr, side).is_some() {
                if self
                    .apply_prim(
                        a,
                        Prim::NullRow {
                            row: rr,
                            side,
                        },
                    )
                    .is_ok()
                {
                    any = true;
                    if a.test_null_row(rr) {
                        let _ = self.apply_prim(a, Prim::DeleteRow { row: rr });
                    }
                }
            }
            if rr == r0 {
                break;
            }
            rr -= 1;
        }
        if any {
            self.selection = None;
            self.pending_caret = Some(AfterCaret::Fixed(Focus { row: r0, side, col: 0 }));
        }
        self.close_group(a);
        any
    }
}
