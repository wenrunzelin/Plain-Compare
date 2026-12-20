//! 输入：焦点、`InputElement`（paint 阶段挂输入处理器）、单元格内 UTF-16 坐标的 `EntityInputHandler`。

#![allow(dead_code)]

use ::gpui::*;

use super::text::{byte_to_disp, byte_to_u16, display_row, mid_width, shape, u16_to_byte};
use super::TextView;

impl Focusable for TextView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// `window.handle_input` 只能在 paint 阶段调（与旧层 `DemoElement` 同法）。
pub(super) struct InputElement {
    pub(super) view: Entity<TextView>,
    pub(super) inner: Option<AnyElement>,
}

impl IntoElement for InputElement {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for InputElement {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut inner = self.inner.take().expect("InputElement 只能画一次");
        let layout_id = inner.request_layout(window, cx);
        (layout_id, inner)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        inner: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        inner.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        inner: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        inner.paint(window, cx);
        let focus = self.view.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.view.clone()), cx);
    }
}

// ---------------------------------------------------------------- 输入法（薄：上屏/键入走同一条路）

impl TextView {
    /// 输入法回调用：当前编辑单元格的文本（在行内缓冲就取缓冲，否则焦点格）。
    fn input_cell_text(&self) -> String {
        let vm = self.page.view();
        if let Some(b) = vm.inline_view() {
            return b.text;
        }
        if let Some(f) = vm.focus() {
            if let Some(c) = vm.cell(f.row, f.side) {
                return c.text.clone();
            }
        }
        String::new()
    }
}

impl EntityInputHandler for TextView {
    fn text_for_range(
        &mut self,
        range_utf16: std::ops::Range<usize>,
        adjusted_range: &mut Option<std::ops::Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let snap = self.input_cell_text();
        let start = u16_to_byte(&snap, range_utf16.start);
        let end = u16_to_byte(&snap, range_utf16.end).max(start);
        let adj_s = byte_to_u16(&snap, start);
        let adj_e = byte_to_u16(&snap, end);
        *adjusted_range = Some(adj_s..adj_e);
        Some(snap.get(start..end).unwrap_or("").to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let snap = self.input_cell_text();
        let vm = self.page.view();
        if let (Some(sel), Some(f)) = (vm.selection(), vm.focus()) {
            if sel.side == f.side && sel.anchor.0 == f.row && sel.head.0 == f.row {
                let a = byte_to_u16(&snap, sel.anchor.1.min(snap.len()));
                let b = byte_to_u16(&snap, sel.head.1.min(snap.len()));
                return Some(if a <= b {
                    UTF16Selection {
                        range: a..b,
                        reversed: false,
                    }
                } else {
                    UTF16Selection {
                        range: b..a,
                        reversed: true,
                    }
                });
            }
        }
        let at = vm
            .focus()
            .map(|f| byte_to_u16(&snap, f.col.min(snap.len())))
            .unwrap_or(0);
        Some(UTF16Selection {
            range: at..at,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<std::ops::Range<usize>> {
        let vm = self.page.view();
        let b = vm.inline_view()?;
        let (s, e) = b.marked?;
        Some(byte_to_u16(&b.text, s)..byte_to_u16(&b.text, e))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.page.edit(|vm, _a| vm.ime_unmark());
        cx.notify();
    }

    /// 上屏 / 键入：按平台给的（单元格内 UTF-16）区间或自记组字区替换。
    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<std::ops::Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let snap = self.input_cell_text();
        let bytes = range_utf16.map(|r| {
            (
                u16_to_byte(&snap, r.start),
                u16_to_byte(&snap, r.end),
            )
        });
        self.page.edit(|vm, a| {
            vm.ime_replace_range(a, bytes, text, false);
        });
        cx.notify();
    }

    /// 组字更新：替换旧组字区（或选区/光标处）并把新写入段记成组字区。
    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<std::ops::Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<std::ops::Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let snap = self.input_cell_text();
        let bytes = range_utf16.map(|r| {
            (
                u16_to_byte(&snap, r.start),
                u16_to_byte(&snap, r.end),
            )
        });
        self.page.edit(|vm, a| {
            vm.ime_replace_range(a, bytes, new_text, true);
        });
        cx.notify();
    }

    /// 候选窗贴组字区起点：用当前渲染几何（段起点 `seg_x` + 真排版宽）算。
    fn bounds_for_range(
        &mut self,
        range_utf16: std::ops::Range<usize>,
        _element_bounds: Bounds<Pixels>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let vm = self.page.view();
        let f = vm.focus()?;
        let (row, side, snap) = match vm.inline_view() {
            Some(b) if b.row == f.row && b.side == f.side => (b.row, b.side, b.text),
            _ => (f.row, f.side, vm.cell(f.row, f.side)?.text.clone()),
        };
        let byte = u16_to_byte(&snap, range_utf16.start);
        let tab_width = vm.tab_width();
        let (disp, src_of) = display_row(&snap, tab_width);
        let at = byte_to_disp(&snap, &src_of, byte);
        let vp = self.viewport.get();
        let vp_w = if vp.0 > 0.0 { vp.0 } else { 900.0 };
        let gutter_w = self.gutter_width(window);
        let pad_w = self.size * 0.4;
        let text_w = ((vp_w - mid_width(self.size)) / 2.0 - gutter_w - pad_w).max(self.size * 4.0);
        let segs = self.segs_for(row, side, &snap, text_w, window);
        let mut si = 0usize;
        for (i, &(a, b)) in segs.iter().enumerate() {
            if at >= a && at <= b {
                si = i;
                break;
            }
        }
        let (a, b) = segs.get(si).copied().unwrap_or((0, 0));
        let (left, top) = self
            .seg_x
            .borrow()
            .get(&(row, side, si))
            .copied()?;
        let prefix: String = disp[a..at.clamp(a, b)].iter().collect();
        let w = f32::from(shape(&prefix, self.size, &self.family, window).width);
        Some(Bounds::new(
            point(px(left + w), px(top)),
            ::gpui::size(px(self.size * 0.5), px(self.line_h)),
        ))
    }

    /// 平台只在鼠标点进组字区时问：回当前光标（单元格内 UTF-16 偏移）。
    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let vm = self.page.view();
        let snap = self.input_cell_text();
        let col = vm
            .inline_view()
            .map(|b| b.col)
            .or_else(|| vm.focus().map(|f| f.col))
            .unwrap_or(0);
        Some(byte_to_u16(&snap, col))
    }
}

