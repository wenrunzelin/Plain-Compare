//! 单行文本输入（接 IME 的那一层）。
//!
//! ## 为什么自己写
//!
//! gpui 0.2.2 **没有输入控件**，只有"输入通路"：平台层把 `WM_IME_*` 接好了
//! （组字、候选窗坐标都取我们实现的 `bounds_for_range`），我们只欠一个
//! [`EntityInputHandler`] 的实现。选型阶段的 IME 探针把这条路走通过：
//! P1–P12 全过、三种输入法各一轮。这里把那次成果收成**地基件**，
//! 页面里只当输入框用，不再各写一套按键拼接。
//!
//! ## 两条容易搞错的约定
//!
//! 1. **区间一律 UTF-16**（平台与 gpui 都按 UTF-16 报位置）。所以内部存"字符下标"，
//!    进出各转一次，转换只写在 [`Self::u16_to_char`] / [`Self::char_to_u16`] 两处。
//!    中文、emoji 都是多码元，混着字节下标就会"上屏串位"（探针 P9/P10 就是这个）。
//! 2. **光标矩形必须按当前滚动/偏移算**。单行控件没有滚动，直接用元素 bounds + 前缀宽度；
//!    将来文本比较页那种带滚动的，要在 `bounds_for_range` 里减掉滚动偏移，
//!    否则候选窗会贴在窗口左上角（探针 P3/P5）。
//!
//! ## 现在不支持（写清楚，别让人以为是坏的）
//!
//! - 选择区（点击只定位光标，不拖选）、剪贴板、撤销；
//! - 组字串下划线用主题色画一条线，不做行内富文本；
//! - 横向滚动：文字超宽时按左对齐裁剪（单行输入框够用）。

use std::ops::Range;

use gpui::*;

use pc_core::{DumpState, Role};

use crate::{Metrics, Theme};

/// 单行输入框。
///
/// 值由它自己持有；外面要的是"提交时读一次"（`text()`），
/// 不做双向绑定——那需要订阅，而这一版的所有调用点都是"确定时才取值"。
pub struct TextField {
    text: String,
    /// 光标：**字符下标**（不是字节、不是 UTF-16）。
    caret: usize,
    /// 组字区（字符下标区间）。`Some` 时画下划线，并且这些字还没上屏。
    marked: Option<(usize, usize)>,
    focus: FocusHandle,
    theme: Theme,
    metrics: Metrics,
    family: SharedString,
    size: f32,
    /// 占满剩余宽度（名称、路径用），还是固定宽（数字用）。
    width: Option<f32>,
    placeholder: String,
    /// 多行：回车换行、按行渲染。描述与过滤条目用它。
    multiline: bool,
    /// 最少显示几行（高度 = 行高 × 行数，内容再多也不撑高）。
    rows: usize,
    /// 多行时的滚动位置。
    ///
    /// 为什么必须有：可比较的文本类型默认就有 33 行，而框只显示 6 行——
    /// 没有滚动就没法编辑末尾那几条（用户加一行 `.rs` 得能看见它）。
    scroll: ScrollHandle,
    /// 多行时右侧那条滚动条的拖动状态（**这一格自己的**，不能与别人共用）。
    bar_drag: std::rc::Rc<crate::scroll::DragState>,
    /// 上一帧看到的"还能滚多少"。变了就补一帧——
    /// 行数刚超过框高的那一帧 `max_offset` 还是 0，滚动条会被判成"没有溢出"，
    /// 不补的话它要等到下一次按键才出现。
    bar_max_off: std::cell::Cell<f32>,
}

impl TextField {
    pub fn new(
        theme: Theme,
        metrics: Metrics,
        family: SharedString,
        size: f32,
        width: Option<f32>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            text: String::new(),
            caret: 0,
            marked: None,
            focus: cx.focus_handle(),
            theme,
            metrics,
            family,
            size,
            width,
            placeholder: String::new(),
            multiline: false,
            rows: 1,
            scroll: ScrollHandle::new(),
            bar_drag: crate::scroll::DragState::shared(),
            // -1 而不是 0：第一帧 `max_offset` 就是 0，用 0 起头会"看起来没变"。
            bar_max_off: std::cell::Cell::new(-1.0),
        }
    }

    /// 多行输入框（描述、过滤条目）。
    pub fn multiline(mut self, rows: usize) -> Self {
        self.multiline = true;
        self.rows = rows.max(1);
        self
    }

    /// 就地改成多行（构造完再改，省得每个调用点都带一堆参数）。
    pub fn multiline_flag(&mut self, rows: usize) {
        self.multiline = true;
        self.rows = rows.max(1);
    }

    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = text.into();
        self
    }

    pub fn text(&self) -> String {
        self.text.clone()
    }

    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.text = text.into();
        self.caret = self.text.chars().count();
        self.marked = None;
        cx.notify();
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    // ---- 下标换算（唯一两处） ----

    fn char_to_u16(&self, char_idx: usize) -> usize {
        self.text
            .chars()
            .take(char_idx)
            .map(|c| c.len_utf16())
            .sum()
    }

    fn u16_to_char(&self, u16_idx: usize) -> usize {
        let mut acc = 0usize;
        for (i, c) in self.text.chars().enumerate() {
            if acc >= u16_idx {
                return i;
            }
            acc += c.len_utf16();
        }
        self.text.chars().count()
    }

    fn clamp_caret(&mut self) {
        let n = self.text.chars().count();
        if self.caret > n {
            self.caret = n;
        }
    }

    /// 按字符下标插入/替换一段文字。`range` 是字符下标。
    fn splice(&mut self, range: Option<(usize, usize)>, text: &str) {
        let n = self.text.chars().count();
        let (start, end) = match range {
            Some((s, e)) => (s.min(n), e.min(n)),
            // 没有显式区间 = 替换"组字区"（正在拼的那一段），没有组字区就插在光标处。
            None => match self.marked {
                Some((s, e)) => (s.min(n), e.min(n)),
                None => (self.caret, self.caret),
            },
        };
        let (start, end) = if start <= end { (start, end) } else { (end, start) };
        let chars: Vec<char> = self.text.chars().collect();
        let head: String = chars[..start].iter().collect();
        let tail: String = chars[end..].iter().collect();
        self.text = format!("{head}{text}{tail}");
        self.caret = start + text.chars().count();
        self.clamp_caret();
        self.reveal_caret();
    }

    /// 把光标所在那一行滚进视野（多行才有意义）。
    fn reveal_caret(&self) {
        if !self.multiline {
            return;
        }
        let line = self.text.chars().take(self.caret).filter(|c| *c == '\n').count();
        self.scroll.scroll_to_item(line);
    }

    fn padded(&self) -> f32 {
        self.metrics.cell_padding_x.value()
    }
}

impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let start = self.u16_to_char(range_utf16.start);
        let end = self.u16_to_char(range_utf16.end);
        *adjusted_range = Some(self.char_to_u16(start)..self.char_to_u16(end));
        Some(self.text.chars().skip(start).take(end.saturating_sub(start)).collect())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        // 没有选择区：光标处一个空区间。`reversed` 让候选窗知道光标在哪一头。
        let caret = self.char_to_u16(self.caret);
        Some(UTF16Selection {
            range: caret..caret,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked
            .map(|(s, e)| self.char_to_u16(s)..self.char_to_u16(e))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16.map(|r| (self.u16_to_char(r.start), self.u16_to_char(r.end)));
        self.splice(range, text);
        self.marked = None;
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16.map(|r| (self.u16_to_char(r.start), self.u16_to_char(r.end)));
        let start = match range {
            Some((s, _)) => s,
            None => self.marked.map(|(s, _)| s).unwrap_or(self.caret),
        };
        self.splice(range, new_text);
        let len = new_text.chars().count();
        // 空组字串 = 拼音被打完了（或取消了），此时不该留标记。
        self.marked = if len == 0 { None } else { Some((start, start + len)) };
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // 候选窗贴这个矩形。单行没有滚动，x = 元素左边 + 内边距 + 前缀宽。
        let at = self.u16_to_char(range_utf16.start);
        let prefix: String = self.text.chars().take(at).collect();
        let x = f32::from(element_bounds.origin.x)
            + self.padded()
            + crate::estimate_width(&prefix, self.size);
        let top = element_bounds.origin.y;
        let h = element_bounds.size.height;
        Some(Bounds::new(
            point(px(x), top),
            size(px(self.size * 0.5), h),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        // 点击定位：从元素左边量到点击处，找最近的字符边界。
        let _ = window;
        let x = f32::from(point.x);
        let mut best = 0usize;
        let mut best_d = f32::MAX;
        let mut acc: String = String::new();
        for (i, c) in self.text.chars().enumerate() {
            let w = crate::estimate_width(&acc, self.size);
            let d = (w - x).abs();
            if d < best_d {
                best_d = d;
                best = i;
            }
            acc.push(c);
        }
        Some(self.char_to_u16(best))
    }
}

impl Render for TextField {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let size = self.size;
        let focused = self.focus.is_focused(_window);
        let caret = if self.caret >= self.text.chars().count() {
            ""
        } else {
            ""
        };
        let _ = caret;

        let mut base = div()
            .flex()
            .flex_row()
            .items_center()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .text_size(px(size))
            .font_family(self.family.clone())
            .bg(rgb(theme.color(if focused {
                Role::Surface
            } else {
                Role::SurfaceAlt
            })))
            .border_color(rgb(theme.color(if focused {
                Role::Accent
            } else {
                Role::Border
            })))
            .text_color(rgb(theme.color(Role::TextPrimary)));
        base = match self.width {
            Some(w) => base.w(px(w)).flex_none(),
            None => base.flex_1(),
        };
        // 高度：多行按行数给，单行一行。
        let line_h = (self.size * 1.6).max(self.metrics.row_height.value() * 0.7);
        let rows = if self.multiline { self.rows } else { 1 };
        base = base.h(px(line_h * rows as f32 + self.metrics.cell_padding_x.value()));
        if self.multiline {
            // 多行：内容顶对齐，并给下面的滚动容器一个**有界高度**。
            // 原来这里写的是 `items_center`——内容一超过框高就会被上下各挤出半截，
            // 看起来像"文字跑到别的行上去了"（实测：33 行扩展名糊满整页）。
            base = base.flex_col().items_start();
        }

        if self.text.is_empty() && !focused {
            base = base.child(
                div()
                    .text_color(rgb(theme.color(Role::TextDisabled)))
                    .child(self.placeholder.clone()),
            );
        } else {
            // 逐行渲染：光标与组字区都在**它们真正所在的那一行**上。
            // 单行就是"只有一行"的特例，不用两套代码。
            let chars: Vec<char> = self.text.chars().collect();
            let n = chars.len();
            let caret = self.caret.min(n);
            let (ms, me) = self.marked.unwrap_or((0, 0));
            let mut bounds: Vec<(usize, usize)> = Vec::new();
            let mut start = 0usize;
            for (i, c) in chars.iter().enumerate() {
                if self.multiline && *c == '\n' {
                    bounds.push((start, i));
                    start = i + 1;
                }
            }
            bounds.push((start, n));

            let mut rows_el: Vec<AnyElement> = Vec::new();
            for (ls, le) in bounds {
                let mut cuts = vec![ls, le];
                if caret >= ls && caret <= le {
                    cuts.push(caret);
                }
                if ms < me {
                    cuts.push(ms.clamp(ls, le));
                    cuts.push(me.clamp(ls, le));
                }
                cuts.sort_unstable();
                cuts.dedup();

                let mut row = div().flex().flex_row().items_center();
                let mut prev = ls;
                for (idx, cut) in cuts.iter().enumerate() {
                    let cut = *cut;
                    if cut > prev {
                        let seg: String = chars[prev..cut].iter().collect();
                        let mut seg_el = div().child(seg);
                        if ms < me && prev >= ms && cut <= me {
                            seg_el =
                                seg_el.border_b_1().border_color(rgb(theme.color(Role::Accent)));
                        }
                        row = row.child(seg_el);
                        prev = cut;
                    }
                    // 光标只画在它所在那一行（`cuts` 去重后自然只有一处命中）。
                    if cut == caret && focused && (idx == 0 || cuts[idx - 1] != cut) {
                        row = row.child(
                            div()
                                .flex_none()
                                .w(px(self.size * 0.08))
                                .h(px(self.size * 1.2))
                                .bg(rgb(theme.color(Role::Accent))),
                        );
                    }
                }
                if caret == le && caret == n && focused && !self.multiline {
                    row = row.child(
                        div()
                            .flex_none()
                            .w(px(self.size * 0.08))
                            .h(px(self.size * 1.2))
                            .bg(rgb(theme.color(Role::Accent))),
                    );
                }
                rows_el.push(row.h(px(line_h)).into_any_element());
            }

            if self.multiline {
                // 行是滚动容器的**直接子元素**：`scroll_to_item(第几行)` 才认得出是谁。
                // 多包一层"行列表"的话，容器只有一个子元素，滚到哪都是同一处。
                //
                // 内容高 = 行数 × 行高（每行都是定高，不用去量）；有滚动条才画，
                // 没溢出时 `v_scroll_bar` 返回 `None`，不占位。
                let content_h = rows_el.len() as f32 * line_h;
                let max_off_now: f32 = self.scroll.max_offset().height.into();
                if (self.bar_max_off.get() - max_off_now).abs() > 0.5 {
                    self.bar_max_off.set(max_off_now);
                    let id = cx.entity().entity_id();
                    cx.defer(move |app| app.notify(id));
                }
                let bar = crate::scroll::v_scroll_bar(
                    &self.scroll,
                    content_h,
                    theme,
                    size,
                    &self.bar_drag,
                    cx.entity().entity_id(),
                );
                let lines = div()
                    .id(ElementId::NamedInteger(
                        SharedString::from("text-field-lines"),
                        cx.entity().entity_id().as_u64(),
                    ))
                    .w_full()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(rows_el);
                base = base.child(
                    div()
                        .w_full()
                        .flex_1()
                        .min_h(px(0.0))
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(lines)
                        .children(bar),
                );
            } else {
                base = base.child(div().w_full().flex().flex_col().children(rows_el));
            }
        }

        let focus = self.focus.clone();
        // 点一下 = 拿焦点（不拿焦点，输入通路永远不生效：`handle_input` 只看 focus）。
        // 光标先落到末尾：精确落点要元素的绝对坐标，这一版不值得为它多绕一层。
        let on_down = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>| {
                window.focus(&this.focus);
                this.caret = this.text.chars().count();
                this.reveal_caret();
                cx.notify();
            },
        );
        let on_key = cx.listener(
            |this: &mut Self, ev: &KeyDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                // 字符输入走 IME/平台通路（`replace_text_in_range`），这里只管光标与删除。
                match ev.keystroke.key.as_str() {
                    "enter" if this.multiline => {
                        this.splice(Some((this.caret, this.caret)), "\n");
                        cx.notify();
                    }
                    "backspace" => {
                        if this.marked.is_some() {
                            // 组字中：交给输入法处理，别直接删正文。
                            return;
                        }
                        if this.caret > 0 {
                            let at = this.caret - 1;
                            this.splice(Some((at, at + 1)), "");
                            cx.notify();
                        }
                    }
                    "delete" => {
                        let n = this.text.chars().count();
                        if this.caret < n {
                            let at = this.caret;
                            this.splice(Some((at, at + 1)), "");
                            cx.notify();
                        }
                    }
                    "left" => {
                        this.caret = this.caret.saturating_sub(1);
                        cx.notify();
                    }
                    "right" => {
                        let n = this.text.chars().count();
                        this.caret = (this.caret + 1).min(n);
                        cx.notify();
                    }
                    "home" => {
                        this.caret = 0;
                        cx.notify();
                    }
                    "end" => {
                        this.caret = this.text.chars().count();
                        cx.notify();
                    }
                    _ => {}
                }
            },
        );
        let base = base
            .track_focus(&focus)
            .on_mouse_down(MouseButton::Left, on_down)
            .on_key_down(on_key);

        // `handle_input` 只能在 **paint 阶段**调，所以套一层 Element（见下）。
        FieldElement {
            view: cx.entity(),
            inner: Some(base.into_any()),
        }
    }
}

impl Focusable for TextField {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// 把「画自己」与「注册输入通路」缝在一起的那一层。
///
/// `Window::handle_input` 的文档写明只能调在 paint 里（内部会 `debug_assert_paint`），
/// 而 `Render::render` 只是构造元素。所以真正的挂点在 `Element::paint`。
struct FieldElement {
    view: Entity<TextField>,
    /// 内层就是普通的 div。`Option` 是为了在 `request_layout` 里交出去
    /// ——`AnyElement` 不实现 `Clone`，而 trait 要求状态跨三个阶段传。
    inner: Option<AnyElement>,
}

impl IntoElement for FieldElement {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for FieldElement {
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
        let mut inner = self.inner.take().expect("FieldElement 只能画一次");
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
    ) -> Self::PrepaintState {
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
        // 焦点不在这一格时 `handle_input` 自己会忽略（它只看 focus_handle），
        // 但仍然要在 paint 里调——这是"输入通路"登记的时机。
        let focus = self.view.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );
    }
}

/// 建一个输入框实体。调用点不用自己写 `cx.new(|cx| TextField::new(...))`。
pub fn text_field(
    theme: Theme,
    metrics: Metrics,
    family: SharedString,
    size: f32,
    width: Option<f32>,
    cx: &mut App,
) -> Entity<TextField> {
    cx.new(|cx| TextField::new(theme, metrics, family, size, width, cx))
}

impl DumpState for TextField {
    fn dump_state(&self) -> serde_json::Value {
        // 只报输入状态，不报主题/字体那些渲染参数：
        // 排查输入问题的线索就是"框里是什么、光标在哪、正在组什么字"。
        //
        // `scroll` 那两项是给"滚动条能不能拖"用的：拖动是靠窗口级监听改
        // `ScrollHandle` 偏移，脚本没法从画面像素上判定"拖到了"，只能看这个数。
        serde_json::json!({
            "text": self.text,
            "caret": self.caret,
            "marked": self.marked,
            "multiline": self.multiline,
            "scroll": {
                "y": f32::from(self.scroll.offset().y),
                "max": f32::from(self.scroll.max_offset().height),
                "dragging": self.bar_drag.active(),
            },
        })
    }
}
