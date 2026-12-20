//! **视图撤销 / Prim 执行 / 行写口**（自 view/mod.rs 拆出，E7）：正向 Prim 记账、关组、撤销重做栈、
//! 行级动作（插/删/置缺/清空/整行写）与三态还原辅助。行为不变。

use super::*;

impl ViewManager {
    // ------------------------------------------------------------ 写口与撤销格（E4）

    /// 正向执行一条 Prim 并**记账**：组内第一条 Prim 执行前拍快照；
    /// `Ok(row)`：`InsertRow` 给新行下标，其余给本行下标；失败表不变、不记账。
    pub(super) fn apply_prim(&mut self, a: &mut Aligner, p: Prim) -> Result<usize, ()> {
        if self.tx.before.is_none() {
            self.tx.before = Some(a.snapshot());
        }
        let row = run_prim(a, &p)?;
        self.tx.touched = true;
        Ok(row)
    }

    /// **关组**：有改动 → `mark_version`（段重配）→ 拍组后快照压撤销栈 → 清重做栈 →
    /// `reflow`（一窗 / 导航 / 状态栏）→ 光标按这一组记下的落法恢复。
    pub(super) fn close_group(&mut self, a: &mut Aligner) {
        if !self.tx.touched {
            self.tx = Tx::default();
            self.pending_caret = None;
            self.pending_edit = None;
            return;
        }
        // 有实改才记一条编辑日志事实：有动作标签用标签，没标的按行内文本编辑记。
        let note = self.pending_edit.take().unwrap_or_else(|| {
            let f = self.focus;
            TextEditNote {
                kind: TextEditKind::Text,
                side: f.map(|x| x.side).unwrap_or(0).min(1),
                line: f
                    .map(|x| self.addr_of_row(a, x.row, x.side))
                    .unwrap_or_default(),
            }
        });
        self.edit_notes.push(note.clone());
        let mut tx = std::mem::take(&mut self.tx);
        let after = self.pending_caret.take();
        a.mark_version();
        tx.after = Some(a.snapshot());
        tx.note = Some(note);
        self.undo_stack.push(tx);
        self.redo_stack.clear();
        self.reflow(a);
        match after {
            Some(AfterCaret::Anchor(ct)) => self.restore_caret(a, ct),
            Some(AfterCaret::RowOf { anchor, side }) => {
                self.restore_caret(a, anchor);
                if let Some(mut f) = self.focus {
                    f.side = side.min(1);
                    f.col = 0;
                    self.set_focus(Some(f));
                }
            }
            Some(AfterCaret::Fixed(f)) => self.place_focus(a, f),
            None => {}
        }
    }

    /// 按身份锚在新窗里找回光标格（不在窗里先把窗滚过去再找回）。
    fn restore_caret(&mut self, a: &Aligner, anchor: CaretAnchor) {
        let mut nf = relocate_focus(&self.window, &anchor);
        if let Some(f) = nf {
            if self.window.in_window(f.row) {
                // 在窗内但不在镜头里：只滚镜头；已在镜头里则不动。
                self.window.reveal_in_window(f.row);
            } else {
                self.window.reveal(a, f.row);
                nf = relocate_focus(&self.window, &anchor).or(Some(f));
                if let Some(n2) = nf {
                    self.window.reveal_in_window(n2.row);
                }
            }
        }
        self.set_focus(nf);
    }

    /// 固定落点：钳到有效行、必要就滚进窗，然后设焦点（空表 → 清焦点）。
    fn place_focus(&mut self, a: &Aligner, f: Focus) {
        let n = a.count_rows();
        if n == 0 {
            self.set_focus(None);
            return;
        }
        let mut f = f;
        f.row = f.row.min(n - 1);
        f.side = f.side.min(1);
        if self.window.in_window(f.row) {
            self.window.reveal_in_window(f.row);
        } else {
            self.window.reveal(a, f.row);
        }
        self.set_focus(Some(f));
    }

    // ------------------------------------------------------------ 行间编辑动作（E4）

    /// **插一行**（行间动作 = 自己一组）：在 `anchor` 前/后插一空占位行（两栏缺行）；
    /// 未落笔的行内缓冲先并进本组。关组（一次版本）后光标落新行行首（保持当前栏名）。
    /// 返回新行下标。
    pub fn insert_row_at(&mut self, a: &mut Aligner, anchor: usize, at: InsertWhere) -> Option<usize> {
        self.commit_inline_to_tx(a);
        let side = self.focus.map(|f| f.side).unwrap_or(0).min(1);
        // 插行没有自己的文件行号：对象行地址取锚点行（插入位置所在行）。
        let mut line = self.addr_of_row(a, anchor, side);
        if line.is_empty() {
            line = self.addr_of_row(a, anchor, 1 - side);
        }
        let nr = self
            .apply_prim(a, Prim::InsertRow { anchor, at })
            .ok()?;
        self.note_edit_line(TextEditKind::InsertRow, side, line);
        self.pending_caret = Some(AfterCaret::Anchor(CaretAnchor {
            focus: Focus { row: nr, side, col: 0 },
            addr: None,
            text: None,
            blank: true,
        }));
        self.close_group(a);
        Some(nr)
    }

    /// **删一行**（行间动作 = 自己一组）：**只有两栏都缺行**（`test_null_row` 为真）才删；
    /// 否则不动表、返回 `false`。关组后光标落同下标行首（末行被删 → 上一行行尾）。
    pub fn delete_row_at(&mut self, a: &mut Aligner, row: usize) -> bool {
        self.commit_inline_to_tx(a);
        let side = self.focus.map(|f| f.side).unwrap_or(0).min(1);
        if !a.test_null_row(row) {
            self.close_group(a);
            return false;
        }
        if self.apply_prim(a, Prim::DeleteRow { row }).is_err() {
            self.close_group(a);
            return false;
        }
        self.note_edit_line(TextEditKind::DeleteRow, side, String::new());
        let f = focus_after_delete(a, row, side);
        self.pending_caret = Some(AfterCaret::Fixed(f));
        self.close_group(a);
        true
    }

    /// **置缺一格**（底层 `null_row`：**只置缺、不删行**），单独一组；
    /// 关组后焦点留在原行这一栏（行还在的话）。双缺后由视图显式再调 [`Self::delete_row_at`]。
    pub fn null_row_at(&mut self, a: &mut Aligner, row: usize, side: usize) -> bool {
        self.commit_inline_to_tx(a);
        let side = side.min(1);
        let line = self.addr_of_row(a, row, side);
        if self.apply_prim(a, Prim::NullRow { row, side }).is_err() {
            self.close_group(a);
            return false;
        }
        self.note_edit_line(TextEditKind::ClearSide, side, line);
        self.pending_caret = Some(AfterCaret::RowOf {
            anchor: CaretAnchor {
                focus: Focus { row, side, col: 0 },
                addr: None,
                text: None,
                blank: false,
            },
            side,
        });
        self.close_group(a);
        true
    }

    /// **菜单「设为缺行」（`ClearSide`）**：`NullRow` → 若 `test_null_row` 为真再**显式**
    /// 追加 `DeleteRow`（**同一组撤销**）。与「设为空行」是两件事。
    pub fn clear_side(&mut self, a: &mut Aligner, row: usize, side: usize) -> bool {
        self.commit_inline_to_tx(a);
        let side = side.min(1);
        let line = self.addr_of_row(a, row, side);
        if self.apply_prim(a, Prim::NullRow { row, side }).is_err() {
            self.close_group(a);
            return false;
        }
        self.note_edit_line(TextEditKind::ClearSide, side, line);
        let mut deleted = false;
        if a.test_null_row(row) && self.apply_prim(a, Prim::DeleteRow { row }).is_ok() {
            deleted = true;
        }
        let after = if deleted {
            AfterCaret::Fixed(focus_after_delete(a, row, side))
        } else {
            // 行还在：尽量锚到"另一栏"那一格（它没动），找回后再把焦点栏改回本栏。
            let other = 1 - side;
            let anchor = match cell_at(a, row, other) {
                Some(c) => CaretAnchor {
                    focus: Focus { row, side: other, col: 0 },
                    addr: c.addr,
                    text: Some(c.text),
                    blank: false,
                },
                None => CaretAnchor {
                    focus: Focus { row, side, col: 0 },
                    addr: None,
                    text: None,
                    blank: true,
                },
            };
            AfterCaret::RowOf { anchor, side }
        };
        self.pending_caret = Some(after);
        self.close_group(a);
        true
    }

    /// **菜单「设为空行」（`ClearContent`）**：`rows` 里每行本栏 `SetRow ""`（同组）；
    /// 空行有地址、仍在表里（**不是缺行**）；缺行/已空的跳过。关组后焦点落首行行首。
    pub fn clear_content(
        &mut self,
        a: &mut Aligner,
        rows: std::ops::Range<usize>,
        side: usize,
    ) -> bool {
        self.commit_inline_to_tx(a);
        let side = side.min(1);
        let total = a.count_rows();
        let mut first: Option<(usize, Option<Addr>)> = None;
        let mut last_row: Option<usize> = None;
        let mut any = false;
        for r in rows {
            if r >= total {
                break;
            }
            let Some(old) = cell_at(a, r, side) else {
                continue; // 这一栏本来没这行：不凭空造
            };
            if old.text.is_empty() {
                continue; // 已经是空行
            }
            let addr = old.addr;
            if self
                .apply_prim(
                    a,
                    Prim::SetRow {
                        row: r,
                        side,
                        text: String::new(),
                    },
                )
                .is_ok()
            {
                any = true;
                last_row = Some(r);
                if first.is_none() {
                    first = Some((r, addr));
                }
            }
        }
        if let Some((r, addr)) = first {
            self.pending_caret = Some(AfterCaret::Anchor(CaretAnchor {
                focus: Focus { row: r, side, col: 0 },
                addr,
                text: Some(String::new()),
                blank: false,
            }));
        }
        if any {
            let line = self.addr_range(a, first.map(|(r, _)| r).unwrap_or(0), last_row.unwrap_or(0), side);
            self.note_edit_line(TextEditKind::ClearRows, side, line);
        }
        self.close_group(a);
        any
    }

    /// **直接改一格字**（一组）：`set_row(row, side, text)`；`""` = 空行（≠ 缺行）。
    /// 与原文本相同 → 不动表、返回 `false`。
    pub fn set_row_text(&mut self, a: &mut Aligner, row: usize, side: usize, text: &str) -> bool {
        self.commit_inline_to_tx(a);
        let side = side.min(1);
        let old = cell_at(a, row, side);
        if old.as_ref().is_some_and(|c| c.text == text) {
            self.close_group(a);
            return false;
        }
        let addr = old.and_then(|c| c.addr);
        // 直接改一格的调用方（诊断/复制等）没贴标签时，按行内文本编辑记并带上该行地址；
        // 已有更明确标签（如跨侧复制）时保留它。
        if self.pending_edit.is_none() {
            let line = self.addr_of_row(a, row, side);
            self.note_edit_line(TextEditKind::Text, side, line);
        }
        if self
            .apply_prim(
                a,
                Prim::SetRow {
                    row,
                    side,
                    text: text.to_string(),
                },
            )
            .is_err()
        {
            self.close_group(a);
            return false;
        }
        self.pending_caret = Some(AfterCaret::Anchor(CaretAnchor {
            focus: Focus { row, side, col: 0 },
            addr,
            text: Some(text.to_string()),
            blank: false,
        }));
        self.close_group(a);
        true
    }

    // ------------------------------------------------------------ 撤销 / 重做（组）

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo_depth(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn redo_depth(&self) -> usize {
        self.redo_stack.len()
    }

    /// **撤销一格**（一组编辑）：先把未落笔缓冲提交并关组（撤销本身是组边界），
    /// 恢复组前快照（版本 +1）→ `reflow` → 光标按身份锚找回。
    ///
    /// 不走旧 `Prim` 逆向重放：组结束时的 C2b 段重配可能已改行序/行数，
    /// 旧行下标作废（插入"对面的行"重配 4→3 后，逆操作按旧下标会改错行）。
    pub fn undo(&mut self, a: &mut Aligner) -> bool {
        self.flush(a);
        let Some(tx) = self.undo_stack.pop() else {
            return false;
        };
        let prev = tx.note.clone();
        let anchor = self.focus.map(|f| capture_anchor(&self.window, f));
        let rev = a.rev().saturating_add(1);
        if let Some(snap) = &tx.before {
            a.restore_snapshot(snap, rev);
        }
        self.redo_stack.push(tx);
        self.reflow(a);
        if let Some(an) = anchor {
            self.restore_caret(a, an);
        }
        // 撤销的对象沿用被撤那一组的文件/行地址，只换动作词。
        self.edit_notes.push(TextEditNote {
            kind: TextEditKind::Undo,
            side: prev
                .as_ref()
                .map(|n| n.side)
                .unwrap_or_else(|| self.focus.map(|f| f.side).unwrap_or(0))
                .min(1),
            line: prev.map(|n| n.line).unwrap_or_default(),
        });
        true
    }

    /// **重做一格**：恢复组后快照（版本 +1）→ `reflow` → 光标按身份锚找回。
    pub fn redo(&mut self, a: &mut Aligner) -> bool {
        self.flush(a);
        let Some(tx) = self.redo_stack.pop() else {
            return false;
        };
        let prev = tx.note.clone();
        let anchor = self.focus.map(|f| capture_anchor(&self.window, f));
        let rev = a.rev().saturating_add(1);
        if let Some(snap) = &tx.after {
            a.restore_snapshot(snap, rev);
        }
        self.undo_stack.push(tx);
        self.reflow(a);
        if let Some(an) = anchor {
            self.restore_caret(a, an);
        }
        self.edit_notes.push(TextEditNote {
            kind: TextEditKind::Redo,
            side: prev
                .as_ref()
                .map(|n| n.side)
                .unwrap_or_else(|| self.focus.map(|f| f.side).unwrap_or(0))
                .min(1),
            line: prev.map(|n| n.line).unwrap_or_default(),
        });
        true
    }

    /// **换页 / detach / 重开**：撤销/重做栈清空、未结组丢弃、未提交缓冲丢弃（不写表）。
    pub fn clear_history(&mut self) {
        self.tx = Tx::default();
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.pending_caret = None;
        self.pending_edit = None;
        self.current_band = None;
        self.edit.cancel();
        self.find.close();
    }
}

// ------------------------------------------------------------ 对齐侧写口 / 逆向工具（总控私有）

/// 对齐侧单行取一格（组内此前改动也看得到）。
pub(super) fn cell_at(a: &Aligner, row: usize, side: usize) -> Option<CellOut> {
    let pair = a.get_view(row, 1).rows.into_iter().next()?;
    if side == 0 {
        pair.a
    } else {
        pair.b
    }
}

/// 执行一条 Prim（调 A4–A9；**唯一写口**）。成功给 `InsertRow` 的新行下标 / 其余本行下标。
fn run_prim(a: &mut Aligner, p: &Prim) -> Result<usize, ()> {
    match p {
        Prim::SetRow { row, side, text } => a.set_row(*row, *side, text).map(|_| *row).map_err(|_| ()),
        Prim::NullRow { row, side } => a.null_row(*row, *side).map(|_| *row).map_err(|_| ()),
        Prim::InsertRow { anchor, at } => Ok(a.insert_row(*anchor, *at)),
        Prim::DeleteRow { row } => {
            if a.test_null_row(*row) && a.delete_row(*row).is_ok() {
                Ok(*row)
            } else {
                Err(())
            }
        }
        Prim::RestoreRow {
            row,
            side,
            addr,
            text,
        } => a
            .restore_row(*row, *side, *addr, text.as_deref())
            .map(|_| *row)
            .map_err(|_| ()),
    }
}

/// 删行之后光标的落点：同下标（下一行）行首；删的是末行 → 上一行行尾。
fn focus_after_delete(a: &Aligner, deleted_row: usize, side: usize) -> Focus {
    let n = a.count_rows();
    let side = side.min(1);
    if n == 0 {
        return Focus { row: 0, side, col: 0 };
    }
    if deleted_row < n {
        Focus {
            row: deleted_row,
            side,
            col: 0,
        }
    } else {
        let last = n - 1;
        let len = cell_at(a, last, side).map(|c| c.text.len()).unwrap_or(0);
        Focus {
            row: last,
            side,
            col: len,
        }
    }
}
