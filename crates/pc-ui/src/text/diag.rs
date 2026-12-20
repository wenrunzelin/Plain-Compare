//! **文本页诊断**：把"点哪、选哪、按了什么键"变成可断言的入口（只走新视图 `TextPage`）。

use crate::Shell;
use gpui::*;
use pc_core::command::ModuleKind;

impl Shell {
    /// 诊断：给某一侧设光标/选区，规格 `side:r,c-r,c`（**0 起**）。
    pub(crate) fn diag_text_caret(&mut self, spec: &str, cx: &mut Context<Self>) {
        let Some((side, range)) = spec.split_once(':') else {
            return;
        };
        let idx = if side == "right" { 1 } else { 0 };
        let Some((a, b)) = range.split_once('-') else {
            return;
        };
        let parse = |t: &str| -> Option<(usize, usize)> {
            let (r, c) = t.split_once(',')?;
            Some((r.trim().parse().ok()?, c.trim().parse().ok()?))
        };
        let (Some(pa), Some(pb)) = (parse(a), parse(b)) else {
            return;
        };
        if let Some(v) = self.active_doc().and_then(|d| d.text_view()) {
            v.update(cx, |tv, _| {
                tv.page_mut().select_range(idx, pa, pb);
            });
            self.diag_text_side = Some(idx);
            cx.notify();
        }
    }

    /// 诊断：`r-c`（0 起）把光标落到第 0 侧。
    pub(crate) fn diag_text_sel(&mut self, spec: &str, cx: &mut Context<Self>) {
        let mut it = spec.split('-');
        let r: usize = it.next().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
        let c: usize = it.next().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
        if let Some(v) = self.active_doc().and_then(|d| d.text_view()) {
            v.update(cx, |tv, _| {
                tv.page_mut().select_range(0, (r, c), (r, c));
            });
            self.diag_text_side = Some(0);
            cx.notify();
        }
    }

    /// 诊断：对光标那一侧做一次行操作（`insert` / `delete`）——造"有未保存改动"。
    pub(crate) fn diag_line_op(&mut self, op: &str, cx: &mut Context<Self>) {
        let idx = self.diag_text_side.unwrap_or(0);
        if let Some(v) = self.active_doc().and_then(|d| d.text_view()) {
            v.update(cx, |tv, cx| {
                let pg = tv.page_mut();
                let row = pg.view().focus().map(|f| f.row).unwrap_or(0);
                match op {
                    "insert" => {
                        if let Some(nr) = pg.insert_row_at(row, true) {
                            pg.set_row_text(nr, idx, "");
                        }
                    }
                    "delete" => {
                        pg.null_row_at(row, idx);
                    }
                    _ => {}
                }
                cx.notify();
            });
            cx.notify();
        }
    }

    /// 诊断：把当前选中文字送系统剪贴板（走真代码路径）。
    pub(crate) fn diag_copy_sel(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = self.active_doc().and_then(|d| d.text_view()) {
            let text = v.read(cx).page().view().selected_or_line_text();
            if text.is_empty() {
                return;
            }
            let (path, addr) = {
                let path = self
                    .active_doc()
                    .map(|d| {
                        let side = v
                            .read(cx)
                            .page()
                            .view()
                            .focus()
                            .map(|f| f.side)
                            .unwrap_or(0);
                        if side == 1 { d.path1().clone() } else { d.path0().clone() }
                    })
                    .unwrap_or_default();
                let pg = v.read(cx).page();
                let (row, side) = pg.view().focus().map(|f| (f.row, f.side)).unwrap_or((0, 0));
                (path, pg.addr_text(row, side))
            };
            let ok = pc_platform::clipboard::write_text(&text);
            let hms = Self::now_hms();
            let action = if ok {
                let n = text.chars().count();
                format!("{} {n}", self.i18n.t(pc_core::lang::keys::TXT_COPIED))
            } else {
                self.i18n.t(pc_core::lang::keys::TXT_COPY_FAILED).to_string()
            };
            let line = self.log_entry_text(&path, &addr, &action);
            if let Some(doc) = self.active_doc_mut() {
                doc.log_line(&hms, line);
            }
            cx.notify();
        }
    }

    /// 把**鼠标落点**那一行（点击后光标所在行）复制到对侧同一对齐行
    /// （`text_copy_to_right` / `_left`）。不看鼠标掠过/悬停的临时行；
    /// 没有落点（还没点进正文）就不动作。目标侧缺行也照写（先转正再粘贴）。
    pub(crate) fn copy_line_to(&mut self, to_right: bool, cx: &mut Context<Self>) -> bool {
        let Some(doc) = self.active_doc() else {
            return false;
        };
        if doc.kind() != ModuleKind::Text {
            return false;
        }
        let Some(v) = doc.text_view() else {
            return false;
        };
        // 行取**鼠标落点**（点击后光标所在行），不看鼠标掠过/悬停的临时行；
        // 没有落点（还没点进正文）就没有可复制的对象。
        let Some(row) = v.read(cx).page().view().focus().map(|f| f.row) else {
            return false;
        };
        let ok = v.update(cx, |tv, cx| {
            let r = tv.page_mut().copy_row_to(row, to_right);
            cx.notify();
            r
        });
        cx.notify();
        ok
    }

    /// 诊断入口：与 [`Self::open_text_pair`] 同一条路。
    pub(crate) fn diag_text_shell(&mut self, left: String, right: String, cx: &mut Context<Self>) {
        self.open_text_pair(left, right, cx);
    }
}
