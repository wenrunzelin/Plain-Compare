//! **输入框渲染与元素挂载**（自 `input.rs` 拆出，E7）：一帧的边框/文本/选区/组字下划线，
//! 以及 `FieldElement`（paint 阶段挂输入处理器，`Window::handle_input` 只能在那里调）。

use super::*;

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let size = self.size;
        let focused = self.focus.is_focused(window);
        // 每帧重算横向滚动量：光标一动、字一改，可视范围就得跟着走。
        self.scroll_x.set(self.compute_scroll(window));
        let mut base = div()
            .flex()
            .flex_row()
            .items_center()
            .text_size(px(size))
            .font_family(self.family.clone())
            .text_color(rgb(theme.color(Role::TextPrimary)));
        if !self.bare {
            base = base
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .bg(rgb(theme.color(if focused {
                    Role::Surface
                } else {
                    Role::SurfaceAlt
                })))
                .border_color(rgb(theme.color(if focused {
                    Role::Accent
                } else {
                    Role::Border
                })));
        }
        base = match self.width {
            Some(w) => base.w(px(w)).flex_none(),
            None => base.flex_1(),
        };
        // 高度：多行按行数给，单行一行。
        let line_h = Self::line_height(self.size, self.metrics);
        let rows = if self.multiline { self.rows } else { 1 };
        // 无壳模式**不加内边距**：加了就是"框比行高"，那一行会被撑起来。
        let extra = if self.bare {
            0.0
        } else {
            self.metrics.cell_padding_x.value()
        };
        base = base.h(px(line_h * rows as f32 + extra));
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
                // 行内差异区间的两端也进切点：不切的话底色会糊到隔壁字上
                // （与主视图同一口径，那里也是这么切的）。
                for (hs, he) in &self.highlights {
                    if *hs < le && *he > ls {
                        cuts.push((*hs).clamp(ls, le));
                        cuts.push((*he).clamp(ls, le));
                    }
                }
                // 选区两端同理：不切就会把底色铺到选区的半个字上。
                let sel = self.sel_range();
                if let Some((sa, sb)) = sel {
                    cuts.push(sa.clamp(ls, le));
                    cuts.push(sb.clamp(ls, le));
                }
                cuts.sort_unstable();
                cuts.dedup();

                let mut row = div().flex().flex_row().items_center();
                let mut prev = ls;
                // **光标**：这块控件以前**根本没画光标**（`let _ = caret;` 是占位死代码），
                // 用户能输入但看不见落点，只能猜（2026-12-07 实测）。
                // 画法：零宽 + 绝对定位的竖条——挂在切点上，**不挤动文字**；
                // 只在该行包含 caret 时出现，所以折行/多行都落在"它真正在的那一行"。
                for (idx, cut) in cuts.iter().enumerate() {
                    let cut = *cut;
                    if cut > prev {
                        let seg: String = chars[prev..cut].iter().collect();
                        let mut seg_el = div().child(seg);
                        // 行内差异：这一段整段落在某个差异区间里 → 铺淡黄底。
                        // 切点已经对齐，不存在半段着色（与左右栏同一条做法）。
                        if self
                            .highlights
                            .iter()
                            .any(|(hs, he)| prev >= *hs && cut <= *he)
                        {
                            seg_el = seg_el.bg(rgb(theme.color(Role::InlineHit)));
                        }
                        if ms < me && prev >= ms && cut <= me {
                            seg_el =
                                seg_el.border_b_1().border_color(rgb(theme.color(Role::Accent)));
                        }
                        // **选区底色**：整段落在 `[sa, sb)` 里才铺（切点已对齐，
                        // 不存在半段着色）。压在字下面，字色不变。
                        if let Some((sa, sb)) = sel {
                            if prev >= sa && cut <= sb {
                                seg_el = seg_el.bg(rgb(theme.color(Role::Selection)));
                            }
                        }
                        row = row.child(seg_el);
                        prev = cut;
                    }
                    // 光标只画在它所在那一行（`cuts` 去重后自然只有一处命中）。
                    //
                    // **与正文行同一个画法**（2026-12-08）：零宽占位 + 绝对定位的整 2px 竖条。
                    // 以前这里是"流内 1.5px"——小数宽度在不同 x 偏移下被取整成 1 或 2，
                    // 单行框里也会忽粗忽细；流内元素还会把后面的字挤开，行内差异底色跟着错位。
                    if cut == caret && focused && (idx == 0 || cuts[idx - 1] != cut) {
                        row = row.child(
                            div()
                                .relative()
                                .flex_none()
                                .w(px(0.0))
                                .h(px(self.size * 1.2))
                                .child(
                                    div()
                                        .absolute()
                                        .left(px(-1.0))
                                        .top(px(0.0))
                                        .w(px(2.0)) // g8-ok: caret hairline, intentionally fixed 2px
                                        .h(px(self.size * 1.2))
                                        .bg(rgb(theme.color(Role::Accent))),
                                ),
                        );
                    }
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
                // 单行：文字放进一个**裁切框**，超出时整体左移。
                //
                // 两个来源：**外部横滚条**（`h_pin`，单行对比区用）与
                // **跟着光标**（`scroll_x`）。前者只在"设它之后光标没动过"时有效——
                // 光标一动就该回到后者，否则打字时光标会跑到看不见的地方。
                let avail = self.avail_w.get();
                let max = match self.caret_metrics(window) {
                    Some((_, total)) if avail > 0.0 => {
                        (total + (self.size * 0.1).max(1.0) - avail).max(0.0)
                    }
                    _ => 0.0,
                };
                self.h_max.set(max);
                let off = match self.h_pin.get() {
                    // 存的是"占整行的比例"，换算成像素要按"可走范围"这一步。
                    Some((v, c)) if c == self.caret => h_off_for(v, max, avail),
                    _ => {
                        if self.h_pin.get().is_some() {
                            self.h_pin.set(None);
                        }
                        self.scroll_x.get()
                    }
                };
                self.h_off.set(off);
                let row = rows_el
                    .into_iter()
                    .next()
                    .map(|r| div().child(r))
                    .unwrap_or_else(|| div());
                base = base.child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .flex()
                        .flex_row()
                        .items_center()
                        .child(row.ml(px(-off))),
                );
            }
        }

        let focus = self.focus.clone();
        // 点一下 = 拿焦点（不拿焦点，输入通路永远不生效：`handle_input` 只看 focus），
        // 光标落到**点中的那个字之间**。
        //
        // 早先一律落到末尾：改中间某个字符（换盘符、改目录名）得先按一串方向键，
        // 「编辑到一半再点回来」也会被顶到末尾（2026-11-07 搭档实报）。
        let on_down = cx.listener(
            |this: &mut Self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>| {
                window.focus(&this.focus);
                this.caret = this.caret_for_click(f32::from(ev.position.x), window);
                // 按下即"选区锚点"：拖一下就成段选，不拖则锚点与光标重合（等于没选）。
                this.anchor = Some(this.caret);
                this.reveal_caret();
                cx.notify();
            },
        );
        let on_key = cx.listener(
            |this: &mut Self, ev: &KeyDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                // 系统级文本剪贴板（2026-12-19）：焦点在文本控件里时 Ctrl+C / Ctrl+X / Ctrl+V
                // 归本控件，读写操作系统剪贴板并**掐断冒泡**——页面层的 Ctrl+V（文件夹页粘贴条目）
                // 只在焦点不在文本控件时才触发。两条剪贴板靠这条焦点分派隔开。
                // `Ctrl+Z` 撤销（2026-12-23 搭档审核补：改名框之前缺这个键）：
                // 与文本菜单「撤销」共用 `TextField::menu_undo`，处理完掐断冒泡。
                if ev.keystroke.modifiers.control
                    && !ev.keystroke.modifiers.alt
                    && ev.keystroke.key.eq_ignore_ascii_case("z")
                {
                    this.menu_undo(cx);
                    cx.stop_propagation();
                    return;
                }
                if let Some(op) = clip_op(ev.keystroke.key.as_str(), ev.keystroke.modifiers.control) {
                    match op {
                        ClipOp::Copy => {
                            this.copy_selection();
                        }
                        ClipOp::Cut => {
                            this.cut_selection(cx);
                        }
                        ClipOp::Paste => {
                            this.paste_clipboard(cx);
                        }
                    }
                    cx.stop_propagation();
                    return;
                }
                // 字符输入走 IME/平台通路（`replace_text_in_range`），这里只管光标与删除。
                //
                // **自己管的那一类键按完就掐断冒泡**（判定见 `field_owns_key`）：
                // 这是控件的行为，不该由每个用到输入框的页面各列一张白名单。
                if field_owns_key(ev.keystroke.key.as_str()) {
                    cx.stop_propagation();
                }
                match ev.keystroke.key.as_str() {
                    "enter" if this.multiline => {
                        this.apply_edit(Some((this.caret, this.caret)), "\n");
                        cx.notify();
                    }
                    "backspace" => {
                        if this.marked.is_some() {
                            // 组字中：交给输入法处理，别直接删正文。
                            return;
                        }
                        // **有选区先删选区**（"选中一段再按退格"的常规期待）。
                        let before = this.snapshot();
                        if this.delete_selection() {
                            this.history_push(before);
                            cx.notify();
                        } else if this.caret > 0 {
                            let at = this.caret - 1;
                            this.apply_edit(Some((at, at + 1)), "");
                            cx.notify();
                        }
                    }
                    // 同 `edit_demo` 的按键处理：Delete 的 `key` 是 `del`。
                    "delete" | "del" => {
                        let before = this.snapshot();
                        if this.delete_selection() {
                            this.history_push(before);
                            cx.notify();
                        } else {
                            let n = this.text.chars().count();
                            if this.caret < n {
                                let at = this.caret;
                                this.apply_edit(Some((at, at + 1)), "");
                                cx.notify();
                            }
                        }
                    }
                    // 全选（`Ctrl+A`）：单行框也要能"整个路径选中再重打"；
                    // 文件名行内编辑只选到主名终点（扩展名不选），与 F2 初始选区同口径。
                    "a" if ev.keystroke.modifiers.control => {
                        this.menu_select_all(false, cx);
                        cx.stop_propagation();
                    }
                    // 四个移动键：**按住 Shift 就是扩选**（锚点钉在原处，光标走）。
                    // 不按 Shift 的任何移动都清掉选区——这是所有文本框的默认语义。
                    "left" | "right" | "home" | "end" => {
                        let shift = ev.keystroke.modifiers.shift;
                        if shift {
                            this.anchor.get_or_insert(this.caret);
                        }
                        let n = this.text.chars().count();
                        match ev.keystroke.key.as_str() {
                            "left" => this.caret = this.caret.saturating_sub(1),
                            "right" => this.caret = (this.caret + 1).min(n),
                            "home" => this.caret = 0,
                            _ => this.caret = n,
                        }
                        if !shift {
                            this.anchor = None;
                        }
                        this.reveal_caret();
                        cx.notify();
                    }
                    _ => {}
                }
            },
        );
        let mut base = base;
        if !self.multiline {
            // 量**裁切框**（不是文字那一行）：框的左缘就是"文字起点 + 滚动量"的基准，
            // 框的宽才是可见宽。文字行自己会被左移，拿它当基准会把偏移算两遍。
            let slot_left = self.text_left.clone();
            let slot_w = self.avail_w.clone();
            base = base.on_children_prepainted(move |b: Vec<Bounds<Pixels>>, _w, _cx: &mut App| {
                if let Some(first) = b.first() {
                    slot_left.set(f32::from(first.origin.x));
                    slot_w.set(f32::from(first.size.width));
                }
            });
        }
        // 拖拽扩选：按下时锚点已落好，移动时只动光标。
        let on_move = cx.listener(
            |this: &mut Self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>| {
                if ev.pressed_button != Some(MouseButton::Left) || this.anchor.is_none() {
                    return;
                }
                let pos = this.caret_for_click(f32::from(ev.position.x), window);
                if pos != this.caret {
                    this.caret = pos;
                    this.reveal_caret();
                    cx.notify();
                }
            },
        );
        // 抬起：锚点与光标重合 = 只是点了一下，清掉锚点（否则后面输入会误替换）。
        let on_up = cx.listener(
            |this: &mut Self, _ev: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>| {
                if this.sel_range().is_none() {
                    this.anchor = None;
                    cx.notify();
                }
            },
        );
        let base = base
            .track_focus(&focus)
            .on_mouse_down(MouseButton::Left, on_down)
            .on_mouse_move(on_move)
            .on_mouse_up(MouseButton::Left, on_up)
            .on_key_down(on_key);

        // `handle_input` 只能在 **paint 阶段**调，所以套一层 Element（见下）。
        FieldElement {
            view: cx.entity(),
            inner: Some(base.into_any()),
        }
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
