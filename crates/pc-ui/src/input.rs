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
//! ## 已经调教好的行为（要输入框就直接用这个，不要另写一套）
//!
//! 这一条是**复用纪律**：GPUI 不提供控件，所有行为都得自己调；调好之后它必须
//! 沉淀在这里，页面只当"带这些能力的框"用。下面是已经沉淀的部分：
//!
//! - **IME 全链路**：组字、候选窗定位、上屏（区间一律 UTF-16，见下）；
//! - **点哪落哪**：点击坐标按同一套排版换算成字符下标（`caret_for_click`）；
//! - **单行横向滚动**：初始/失焦左对齐、点击不改对齐、一次挪一个字、
//!   可滚范围含光标那一格（`compute_scroll`，细则见 04-§7.1）；
//! - **按键归属**：自己处理的键 `stop_propagation`（`field_owns_key`）——
//!   光标键不再漏到容器里带动表格光标行；
//! - **多行纵向滚动条**：自绘、可拖、`max_offset` 变化补一帧（`bar_max_off`）。
//!
//! ## 现在不支持（写清楚，别让人以为是坏的）
//!
//! - 选择区（点击只定位光标，不拖选）、剪贴板、撤销；
//! - 组字串下划线用主题色画一条线，不做行内富文本；
//! - `Ctrl+A` 不抢：选区没做，抢了等于把页面的"全选本侧"吃掉（容器那一层用
//!   `Shell::text_input_focused` 兜）。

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
    /// **无壳模式**：不画边框 / 圆角 / 内边距 / 背景，只留文字与光标。
    ///
    /// 给"原位编辑"用（表格里改文件名）。带壳的话，那一格的文字会整体右移
    /// （`px_2` + `border_1`），看着就不像"原来那行字在改"，而像"上面贴了一个框"。
    bare: bool,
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
    /// 文字起点在**窗口坐标**里的 x（每帧由 `on_children_prepainted` 量；0 = 还没量到）。
    ///
    /// 只为"点哪落哪"服务：`MouseDownEvent` 给的是窗口坐标，而判"点在哪个字之间"
    /// 要把这个坐标换成文字内的偏移，缺一个基准就只能一律落到末尾。
    text_left: std::rc::Rc<std::cell::Cell<f32>>,
    /// 单行时给文字用的**可见宽度**（窗口坐标下裁切框的宽）。
    avail_w: std::rc::Rc<std::cell::Cell<f32>>,
    /// 单行文本当前向左滚了多少像素（路径超出框宽时用）。
    ///
    /// 每帧由 `caret_metrics` 重算：光标在视野内就滚回 0，跑到右边就把左边藏起来
    /// ——"改的正好是看不见的那一段"是最难受的一种编辑（2026-11-07 搭档实报）。
    scroll_x: std::cell::Cell<f32>,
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
            bare: false,
            multiline: false,
            rows: 1,
            scroll: ScrollHandle::new(),
            bar_drag: crate::scroll::DragState::shared(),
            // -1 而不是 0：第一帧 `max_offset` 就是 0，用 0 起头会"看起来没变"。
            bar_max_off: std::cell::Cell::new(-1.0),
            text_left: std::rc::Rc::new(std::cell::Cell::new(0.0)),
            avail_w: std::rc::Rc::new(std::cell::Cell::new(0.0)),
            scroll_x: std::cell::Cell::new(0.0),
        }
    }

    /// 无壳（原位编辑用）。见 `bare` 字段的注记。
    pub fn bare(mut self, on: bool) -> Self {
        self.bare = on;
        self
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
        self.set_text_with_caret(text, None, cx);
    }

    /// 设一次文本，并把光标停在**指定字符下标**（`None` = 末尾）。
    ///
    /// 重命名要的是"光标停在扩展名之前"（资源管理器的习惯）：用户按 F2 十有八九
    /// 是改主名、扩展名不动，光标落在末尾等于每次都得先按几个左键。
    pub fn set_text_with_caret(
        &mut self,
        text: impl Into<String>,
        caret: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        self.text = text.into();
        let n = self.text.chars().count();
        self.caret = caret.unwrap_or(n).min(n);
        self.marked = None;
        cx.notify();
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// 一行占多高。渲染与外部布局共用这一份算式。
    fn line_height(size: f32, metrics: Metrics) -> f32 {
        (size * 1.6).max(metrics.row_height.value() * 0.7)
    }

    /// **单行**框排出来的总高（含内边距）。
    ///
    /// 外部要摆一个固定高度、又不想跟输入框差一两像素时用它（查找条就是这么干的）：
    /// 自己再写一遍 `size * 1.6 + pad`，两边迟早对不上。
    pub fn single_line_height(size: f32, metrics: Metrics) -> f32 {
        Self::line_height(size, metrics) + metrics.cell_padding_x.value()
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
    /// 单行文本的排版结果：`(光标左边界, 整段宽度)`，单位像素。
    ///
    /// 与真正画字用的是**同一条**排版通路（`TextSystem::shape_line` + 同一字体字号），
    /// 所以"算出来的光标位置"和"屏幕上看到的光标位置"是同一处。
    fn caret_metrics(&self, window: &Window) -> Option<(f32, f32)> {
        if self.multiline || self.text.is_empty() {
            return None;
        }
        let run = TextRun {
            len: self.text.len(),
            font: font(self.family.clone()),
            color: Hsla::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = window.text_system().shape_line(
            self.text.clone().into(),
            px(self.size),
            &[run],
            None,
        );
        let caret_byte: usize = self.text.chars().take(self.caret).map(char::len_utf8).sum();
        Some((
            f32::from(shaped.x_for_index(caret_byte)),
            f32::from(shaped.width),
        ))
    }

    /// 这一帧单行文字该往左滚多少像素（**粘性**：不动光标就不改对齐）。
    ///
    /// 三条口径（2026-11-07 搭档定，两轮改定）：
    /// 1. **初始 / 失焦一律左对齐**（偏移 0）：一进页面先看到开头，符合读路径的习惯
    ///    ——早先"没聚焦显示尾巴"是反的；
    /// 2. **点一下不改变对齐**：这次滚动量是**沿用上一帧**的，只有光标被挤出可视区
    ///    才挪，而且只挪到"刚好露出来"（右侧留 0.6 字宽余量）；
    /// 3. 光标回到左半段、缩进视野内时**不会**被强行拉回 0（粘性），
    ///    只有失焦才回到左对齐——否则刚滚到尾巴、点一下中间，视图会跳回去。
    fn compute_scroll(&self, window: &Window) -> f32 {
        let avail = self.avail_w.get();
        if self.multiline || avail <= 0.0 || !self.focus.is_focused(window) {
            // 没聚焦 = 初始状态：左对齐。多行有自己的纵向滚动，不参与。
            return 0.0;
        }
        let Some((caret_x, total)) = self.caret_metrics(window) else {
            return 0.0;
        };
        // ⚠ 滚到最右时**要连光标那一格一起算**：光标是画在文字后面的一个独立元素，
        // 只按"文字右缘贴框缘"收尾（`total - avail`）时，末尾那一格光标就整根在框外
        // ——长路径把光标放到最右边会看不见自己，短路径因为压根不滚所以看不出问题
        // （2026-11-07 搭档实报）。
        let caret_w = (self.size * 0.1).max(1.0);
        let max = (total + caret_w - avail).max(0.0);
        if max <= 0.0 {
            return 0.0;
        }
        // 滚动量只按**一个光标宽**留余量，不多留：光标每右移一个字，
        // 视图就跟着走一个字。留 0.6 个字宽的余量会在第一次越界时一次跳两个字符，
        // 而且越长越容易把左边正在看的那截顶出去（2026-11-07 搭档补充要求）。
        let mut off = self.scroll_x.get().clamp(0.0, max);
        if caret_x < off {
            // 光标被左边界挡住：把它推到左边界上。
            off = caret_x.max(0.0);
        } else if caret_x + caret_w > off + avail {
            // 光标被右边界挡住：挪到**刚好露出来**（多一个像素都不挪）。
            off = (caret_x + caret_w - avail).min(max);
        }
        off
    }

    /// 把"窗口坐标里的 x"换算成**字符下标**（点哪落哪）。
    ///
    /// 做法：用**同一套字体/字号**把这段文字排一遍（`TextSystem::shape_line`），
    /// 再问它"这个横坐标最近的字缝在哪"。不自己按字宽估：路径里 `i` 和 `W` 差三倍，
    /// 估出来的落点会偏一两个字，用户第一下就点不准（那正是这次要修的事）。
    ///
    /// 两个兜底：还没量到文字起点（首帧）或文字为空 → 落到末尾（老行为）。
    fn caret_for_click(&self, x: f32, window: &Window) -> usize {
        let n = self.text.chars().count();
        let left = self.text_left.get();
        if left <= 0.0 || n == 0 {
            return n;
        }
        // 颜色不影响度量，拿主题的主字色即可（`run` 只用来定字体）。
        let run = TextRun {
            len: self.text.len(),
            font: font(self.family.clone()),
            color: Hsla::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = window.text_system().shape_line(
            self.text.clone().into(),
            px(self.size),
            &[run],
            None,
        );
        // 文字被左移了 `scroll_x`：点在屏幕上的 x，对应文字内的 `x - (left - off)`。
        let rel = x - left + self.scroll_x.get();
        let mut byte = shaped.closest_index_for_x(px(rel)).min(self.text.len());
        // 字形边界理论上就是字符边界，仍然夹一道：切在半路上会 panic。
        while byte > 0 && !self.text.is_char_boundary(byte) {
            byte -= 1;
        }
        self.text[..byte].chars().count().min(n)
    }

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
            + crate::estimate_width(&prefix, self.size)
            - self.scroll_x.get();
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let size = self.size;
        let focused = self.focus.is_focused(window);
        // 每帧重算横向滚动量：光标一动、字一改，可视范围就得跟着走。
        self.scroll_x.set(self.compute_scroll(window));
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
                // 单行：文字放进一个**裁切框**，超出时整体左移 `scroll_x`
                // （光标跑到右边 / 路径比框长时，尾巴必须看得见）。
                let off = self.scroll_x.get();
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
                this.reveal_caret();
                cx.notify();
            },
        );
        let on_key = cx.listener(
            |this: &mut Self, ev: &KeyDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                // 字符输入走 IME/平台通路（`replace_text_in_range`），这里只管光标与删除。
                //
                // **自己管的那一类键按完就掐断冒泡**（判定见 `field_owns_key`）：
                // 这是控件的行为，不该由每个用到输入框的页面各列一张白名单。
                if field_owns_key(ev.keystroke.key.as_str()) {
                    cx.stop_propagation();
                }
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

/// 这个键是不是**归输入框负责**（按下去就该由框吃掉，不再往容器冒）。
///
/// 为什么要有这条：`on_key_down` 不掐冒泡的话，事件会一路走到根节点，于是
/// "在框里按左右键，表格的光标行跟着动"——页面只能在自己那层列一张白名单
/// 写着"这些键别管"。地址栏列过、查找框也列过，每加一个输入框就重列一遍，
/// 漏一个就多一个 bug（2026-11-07 连着报了两处）。
///
/// **只认框确实会处理的键**：
/// - 光标与删除：`left` / `right` / `home` / `end` / `backspace` / `delete`；
/// - `up` / `down`：单行没有上下，但**必须吃掉**——不然容器的"上/下一行"会跟着动。
///
/// 三样**故意不吃**：
/// - `enter` / `escape`：输入框的契约是"交给持有者提交 / 取消"（地址栏回车换路径、
///   查找框 `Esc` 收起）；吃掉等于把契约废掉；
/// - `ctrl+a`：选区还没做（见模块头），吃掉就等于把页面的"全选本侧"抢走。
pub(crate) fn field_owns_key(key: &str) -> bool {
    matches!(
        key,
        "left" | "right" | "up" | "down" | "home" | "end" | "backspace" | "delete"
    )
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
                // 单行的**横向**滚动量（像素）：0 = 左对齐。判"点一下有没有改变对齐"、
                // "右移一个字是不是只滚一个字"都看它，比截图稳。
                "x": self.scroll_x.get(),
                "avail": self.avail_w.get(),
                "text_left": self.text_left.get(),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::field_owns_key;

    /// 光标键与删除键必须由框吃掉：漏一个，容器那边的"上/下一行""换侧"就会被带动。
    #[test]
    fn caret_and_delete_keys_belong_to_the_field() {
        for k in ["left", "right", "up", "down", "home", "end", "backspace", "delete"] {
            assert!(field_owns_key(k), "{k} 应该归输入框");
        }
    }

    /// 回车 / `Esc` 是控件与持有者的**契约**：框不吃，冒上去由页面提交或取消。
    /// 吃掉它们，地址栏回车就不换路径、查找框 `Esc` 就收不起来。
    #[test]
    fn enter_and_escape_still_bubble_up() {
        assert!(!field_owns_key("enter"));
        assert!(!field_owns_key("escape"));
    }

    /// 普通字符键不在这里判（它们走 IME 通路，本来就不会进 `on_key_down`）。
    #[test]
    fn plain_characters_are_not_claimed_here() {
        assert!(!field_owns_key("a"));
        assert!(!field_owns_key("f5"));
    }
}
