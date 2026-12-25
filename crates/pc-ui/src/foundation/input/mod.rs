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
//! - **选择与文本剪贴板**：拖选 / Shift+方向 / `Ctrl+A`；`Ctrl+C` / `Ctrl+X` / `Ctrl+V`
//!   读写**操作系统剪贴板**（`pc_platform::clipboard`，`CF_UNICODETEXT`），处理完
//!   掐断冒泡——焦点在框里时页面收不到这三个键（文件夹页的"粘贴条目"只在焦点不在
//!   文本控件时生效，两条剪贴板靠这条焦点分派隔开）；单行框粘贴会把换行折成一个空格；
//! - **多行纵向滚动条**：自绘、可拖、`max_offset` 变化补一帧（`bar_max_off`）；
//! - **撤销（`Ctrl+Z`）**：每次改动前记快照（文本 + 光标 + 选区），连续组字只记一次；
//!   外部 `set_text` 清空历史，程序填值不会被撤回去。
//!
//! ## 现在不支持（写清楚，别让人以为是坏的）
//!
//! - 重做（`Ctrl+Y`）；
//! - 组字串下划线用主题色画一条线，不做行内富文本。

use std::ops::Range;

use gpui::*;

use pc_core::{DumpState, Role};

use crate::{Metrics, Theme};

mod render;

/// 一次文字编辑前的现场快照（撤销用）。字符下标口径与输入框一致。
#[derive(Clone, Debug, PartialEq, Eq)]
struct TextSnapshot {
    text: String,
    caret: usize,
    anchor: Option<usize>,
}

/// 输入框的撤销历史（后进先出；最多保留 64 步，防止长文本/大段粘贴吃掉内存）。
#[derive(Default)]
struct UndoHistory {
    items: Vec<TextSnapshot>,
}

impl UndoHistory {
    const MAX_STEPS: usize = 64;

    fn clear(&mut self) {
        self.items.clear();
    }

    fn can_undo(&self) -> bool {
        !self.items.is_empty()
    }

    /// 记一步：与栈顶文本相同则视为无变化（不记重复快照）。
    fn push(&mut self, snap: TextSnapshot) {
        if self.items.last().is_some_and(|last| last.text == snap.text) {
            return;
        }
        if self.items.len() >= Self::MAX_STEPS {
            self.items.remove(0);
        }
        self.items.push(snap);
    }

    fn pop(&mut self) -> Option<TextSnapshot> {
        self.items.pop()
    }
}

/// 单行输入框。
///
/// 值由它自己持有；外面要的是"提交时读一次"（`text()`），
/// 不做双向绑定——那需要订阅，而这一版的所有调用点都是"确定时才取值"。
pub struct TextField {
    text: String,
    /// 光标：**字符下标**（不是字节、不是 UTF-16）。
    caret: usize,
    /// 选区的**另一端**（字符下标）：`Some` 且与 `caret` 不同 = 有选区。
    ///
    /// 为什么记另一端而不是 `(start, end)`：光标会动，另一端要钉住不动——
    /// 拖拽与 Shift+方向都是"锚点不变、光标走"，存成区间就得每次重算谁在前。
    anchor: Option<usize>,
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
    /// `Ctrl+A` 全选的终点（字符下标）。`None` = 选中整段文本；
    /// 文件名行内编辑传"扩展名之前的主名终点"，与 F2 初始选区同口径。
    select_all_end: Option<fn(&str) -> usize>,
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
    /// **行内差异区间**（字符列，左闭右开）：这些字铺一层淡黄底。
    ///
    /// 为什么加在输入框里、而不是在框外面再画一层：文本框只能有一个渲染者。
    /// 外面画一层再套输入框，两套字距各有各的排版，光标与字会越差越多
    /// （B 2026-11-14 的定案；单行对比区也因此走同一条路，不再"只读着色 / 聚焦换框"）。
    highlights: Vec<(usize, usize)>,
    /// **外部指定的横向滚动量**（像素）与"设它时的光标位置"。
    ///
    /// 单行对比区那根横滚条要能滚**没聚焦**的框（框自己只在聚焦时跟着光标滚），
    /// 所以留一个外部入口。光标一变（打字 / 点击 / 方向键）就作废——那时该由
    /// "跟着光标"接管，否则用户打字时光标会跑到看不见的地方。
    /// 值是"首可见列占**整行**的比例"（与竖条的"首可见行占全文"同口径），
    /// 不是像素——像素要按"这行有多长"算，而那个数只有排过版才知道。
    h_pin: std::cell::Cell<Option<(f32, usize)>>,
    /// 上一帧算出来的**最多能横向滚多少**（判据与横滚条的比例都用它）。
    h_max: std::cell::Cell<f32>,
    /// 上一帧**实际**滚动到的像素（横滚条的滑块位置按它算）。
    h_off: std::cell::Cell<f32>,
    /// 撤销历史（`Ctrl+Z`）。外部 `set_text` 时清空。
    undo: UndoHistory,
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
            anchor: None,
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
            select_all_end: None,
            rows: 1,
            scroll: ScrollHandle::new(),
            bar_drag: crate::scroll::DragState::shared(),
            // -1 而不是 0：第一帧 `max_offset` 就是 0，用 0 起头会"看起来没变"。
            bar_max_off: std::cell::Cell::new(-1.0),
            text_left: std::rc::Rc::new(std::cell::Cell::new(0.0)),
            avail_w: std::rc::Rc::new(std::cell::Cell::new(0.0)),
            scroll_x: std::cell::Cell::new(0.0),
            highlights: Vec::new(),
            h_pin: std::cell::Cell::new(None),
            h_max: std::cell::Cell::new(0.0),
            h_off: std::cell::Cell::new(0.0),
            undo: UndoHistory::default(),
        }
    }

    /// 无壳（原位编辑用）。见 `bare` 字段的注记。
    /// 换主题 / 度量 / 字体族与字号（配置变更后由持有方转交）。
    ///
    /// 输入框是独立实体，渲染每帧读的是自己字段里的那份拷贝，不回头问 `Shell`；
    /// 主题/密度/字体一改必须显式推过来，否则会停在旧配色（切主题后地址栏不变色实测）。
    pub fn set_style(
        &mut self,
        theme: Theme,
        metrics: Metrics,
        family: SharedString,
        size: f32,
    ) {
        self.theme = theme;
        self.metrics = metrics;
        self.family = family;
        self.size = size;
    }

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

    /// 指定 `Ctrl+A` 全选的终点规则（字符下标）；不设 = 选到整段文本末尾。
    ///
    /// 文件名行内编辑用它在按 Ctrl+A 时选中整个名字文本（不含扩展名），
    /// 与 F2 初始选区保持同一口径（2026-12-23 搭档定）。
    pub fn select_all_end(mut self, end: Option<fn(&str) -> usize>) -> Self {
        self.select_all_end = end;
        self
    }

    pub fn text(&self) -> String {
        self.text.clone()
    }

    /// 设置**行内差异区间**（字符列）。变了才重绘——单行框每帧都会喂一次。
    pub fn set_highlights(&mut self, ranges: Vec<(usize, usize)>, cx: &mut Context<Self>) {
        if self.highlights == ranges {
            return;
        }
        self.highlights = ranges;
        cx.notify();
    }

    /// 外部指定横向滚动：`frac` 是"首可见列占**整行**的比例"（0..1）。
    ///
    /// 记下**设它时的光标**：光标一变就自动作废（见 `h_pin` 的注记）。
    pub fn set_h_scroll(&mut self, frac: f32, cx: &mut Context<Self>) {
        let want = frac.clamp(0.0, 1.0);
        let cur = self.h_pin.get();
        if cur.is_some_and(|(v, c)| (v - want).abs() < 1e-4 && c == self.caret) {
            return;
        }
        self.h_pin.set(Some((want, self.caret)));
        cx.notify();
    }

    /// 此刻最多能横向滚多少（像素）。还没排过版时是 0。
    pub fn h_max(&self) -> f32 {
        self.h_max.get()
    }

    /// 文字区此刻有多宽（像素）：横滚条算"一屏占几分之几"要用。
    pub fn h_avail(&self) -> f32 {
        self.avail_w.get()
    }

    /// 上一帧实际滚动到的**像素**（横滚条滑块按它摆）。
    pub fn h_scroll(&self) -> f32 {
        self.h_off.get()
    }

    /// 外部指定的那个比例（还没渲染时也有值；判据据此断言"横滚条真的接到了框上"）。
    pub fn h_pin_frac(&self) -> Option<f32> {
        self.h_pin.get().map(|(v, _)| v)
    }

    /// 上一个"首可见列占整行的比例"（横滚条的 `start`）。
    ///
    /// 分母是"整行宽"（一屏 + 能滚的），与竖条的分母"全文行数"是同一类口径。
    pub fn h_frac(&self) -> f32 {
        let total = self.h_max.get() + self.h_avail();
        if total > 0.0 {
            (self.h_off.get() / total).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// 此刻喂进来的差异区间（判据要断言"框真的拿到了区间"，而不是只看外部算得对）。
    pub fn highlight_ranges(&self) -> &[(usize, usize)] {
        &self.highlights
    }

    /// 构造时给一组差异区间（与 `set_highlights` 同一份语义）。
    pub fn highlights(mut self, ranges: Vec<(usize, usize)>) -> Self {
        self.highlights = ranges;
        self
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
        self.undo.clear();
        let n = self.text.chars().count();
        self.caret = caret.unwrap_or(n).min(n);
        self.marked = None;
        // **换文本就必须清选区**：单行框的文本是页面每帧同步过来的，选区若留着，
        // 下一帧的 `[sa, sb)` 会落到一段完全不同的字上（看着像"自己乱亮一段"）。
        self.anchor = None;
        // **外部设的横滚量跟着重新锚定**：换文本会顺带把光标挪到末尾（这一行是
        // 程序填的，不是用户移的），锚点不跟就会被当成"光标动过"而作废
        // （症状：单行框每帧被填一次文本，横滚条刚拖就弹回最左）。
        if let Some((v, _)) = self.h_pin.get() {
            self.h_pin.set(Some((v, self.caret)));
        }
        cx.notify();
    }

    /// 设一段选区（字符下标；顺序任意，`start == end` = 取消选区并把光标落到 `end`）。
    pub fn select_range(&mut self, start: usize, end: usize, cx: &mut Context<Self>) {
        let n = self.text.chars().count();
        let (a, b) = (start.min(n), end.min(n));
        if a == b {
            self.anchor = None;
            self.caret = b;
        } else {
            self.anchor = Some(a);
            self.caret = b;
        }
        self.reveal_caret();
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
    /// 选区（字符区间，已排序）。`None` = 没有选区（或两端重合）。
    fn sel_range(&self) -> Option<(usize, usize)> {
        let a = self.anchor?;
        let c = self.caret.min(self.text.chars().count());
        if a == c {
            return None;
        }
        Some(if a < c { (a, c) } else { (c, a) })
    }

    /// 选中区文本（字符下标切）；无选区、或选区为空 → `None`。
    fn selection_text(&self) -> Option<String> {
        selection_text_of(&self.text, self.sel_range())
    }

    /// `Ctrl+C`：有选区才写系统剪贴板（没选区不动作，整行复制归页面/菜单）。
    fn copy_selection(&mut self) -> bool {
        let Some(t) = self.selection_text() else {
            return false;
        };
        if t.is_empty() {
            return false;
        }
        pc_platform::clipboard::write_text(&t)
    }

    /// `Ctrl+X`：写剪贴板成功才删选区（写不进不删）；没选区不动作。
    fn cut_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(t) = self.selection_text() else {
            return false;
        };
        if t.is_empty() || !pc_platform::clipboard::write_text(&t) {
            return false;
        }
        let before = self.snapshot();
        self.delete_selection();
        self.history_push(before);
        self.marked = None;
        cx.notify();
        true
    }

    /// `Ctrl+V`：读系统剪贴板文本，有选区先替换选区，否则插在光标处。
    fn paste_clipboard(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(raw) = pc_platform::clipboard::read_text() else {
            return false;
        };
        let Some(text) = paste_text_for(&raw, self.multiline) else {
            return false;
        };
        let range = self.sel_range();
        let changed = self.apply_edit(range, &text);
        self.anchor = None;
        self.marked = None;
        if changed {
            cx.notify();
        }
        changed
    }

    /// 当前现场快照（撤销用）。
    fn snapshot(&self) -> TextSnapshot {
        TextSnapshot {
            text: self.text.clone(),
            caret: self.caret,
            anchor: self.anchor,
        }
    }

    /// 把编辑前快照入撤销栈：只有文字确实变了才记。
    fn history_push(&mut self, before: TextSnapshot) {
        if before.text != self.text {
            self.undo.push(before);
        }
    }

    /// 用户编辑的唯一入口：先记快照再替换/插入，返回文字是否变化。
    fn apply_edit(&mut self, range: Option<(usize, usize)>, text: &str) -> bool {
        let before = self.snapshot();
        self.splice(range, text);
        let changed = before.text != self.text;
        if changed {
            self.undo.push(before);
        }
        changed
    }

    /// 有没有可撤销的步骤（改名文本菜单据此决定「撤销」可用性）。
    pub(crate) fn can_undo(&self) -> bool {
        self.undo.can_undo()
    }

    /// 撤销一步：恢复文本、光标与选区；栈空时无动作。
    fn undo(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(snap) = self.undo.pop() else {
            return false;
        };
        self.text = snap.text;
        self.caret = snap.caret.min(self.text.chars().count());
        self.anchor = snap.anchor;
        self.marked = None;
        self.reveal_caret();
        cx.notify();
        true
    }

    /// `Ctrl+Z` / 文本菜单「撤销」共用入口。
    pub(crate) fn menu_undo(&mut self, cx: &mut Context<Self>) {
        let _ = self.undo(cx);
    }

    /// 删掉选区（若为空则返回 `false`，调用方继续走"删一个字符"）。
    fn delete_selection(&mut self) -> bool {
        let Some((a, b)) = self.sel_range() else {
            self.anchor = None;
            return false;
        };
        self.splice(Some((a, b)), "");
        self.anchor = None;
        true
    }

    // ---- 文本右键菜单入口：与按键走同一套现成动作，不另写剪贴板/选区 ----

    pub(crate) fn menu_copy(&mut self) {
        let _ = self.copy_selection();
    }

    /// 当前有没有非空文本选区（右键文本菜单据此显隐复制/剪切/删除）。
    pub(crate) fn has_selection(&self) -> bool {
        self.sel_range().is_some()
    }

    pub(crate) fn menu_cut(&mut self, cx: &mut Context<Self>) {
        let _ = self.cut_selection(cx);
    }

    pub(crate) fn menu_paste(&mut self, cx: &mut Context<Self>) {
        let _ = self.paste_clipboard(cx);
    }

    /// 与 `Delete` 键同口径：有选区删选区，否则删光标后一个字符。
    pub(crate) fn menu_delete(&mut self, cx: &mut Context<Self>) {
        let before = self.snapshot();
        if self.delete_selection() {
            self.history_push(before);
            self.marked = None;
            cx.notify();
            return;
        }
        let n = self.text.chars().count();
        if self.caret < n {
            let at = self.caret;
            let changed = self.apply_edit(Some((at, at + 1)), "");
            self.marked = None;
            if changed {
                cx.notify();
            }
        }
    }

    /// 全选（`with_ext = false`：按 `select_all_end`，文件名只选主名；`true`：含扩展名整段）。
    pub(crate) fn menu_select_all(&mut self, with_ext: bool, cx: &mut Context<Self>) {
        let n = self.text.chars().count();
        let end = if with_ext {
            n
        } else {
            self.select_all_end.map_or(n, |f| f(&self.text)).min(n)
        };
        self.anchor = Some(0);
        self.caret = end;
        self.reveal_caret();
        cx.notify();
    }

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
        // 平台没给区间（普通字符输入）= 插在光标处；**但如果有选区，就替换选区**
        // ——"选中一段再打字"是所有人的默认期待，不处理的话新字会插在选区中间。
        let range = range_utf16
            .map(|r| (self.u16_to_char(r.start), self.u16_to_char(r.end)))
            .or_else(|| self.sel_range());
        if self.marked.is_some() {
            // 组字收尾/更新：整段组字只算一步，起点快照已在组字开始时记过。
            self.splice(range, text);
        } else {
            let _ = self.apply_edit(range, text);
        }
        self.marked = None;
        self.anchor = None;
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
        if self.marked.is_some() {
            // 组字过程中：不逐步记撤销，保留组字开始前的快照。
            self.splice(range, new_text);
        } else {
            let _ = self.apply_edit(range, new_text);
        }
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

impl Focusable for TextField {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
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
/// - `ctrl+a`：不在本函数列，但由 `on_key_down` 自己处理并掐断冒泡（见 render.rs），
///   根捕获阶段经 `field_claims_key` 让给输入框。
pub(crate) fn field_owns_key(key: &str) -> bool {
    matches!(
        key,
        "left" | "right" | "up" | "down" | "home" | "end" | "backspace" | "delete"
    )
}

/// 页面级快捷键在**捕获阶段**先问这一句：焦点在文本框里时，框自己会处理的按键
/// （光标/删除、`Ctrl+C/X/V`、`Ctrl+A`、`Ctrl+Z`）必须让给框，不能被页面快捷键抢走。
///
/// 尤其 `Ctrl+C / Ctrl+V`：文件夹页的页面快捷键是复制/粘贴**条目**（内部剪贴板），
/// 而行内改名框里同一对键是复制/粘贴**名称文本**（系统剪贴板）。
/// `Ctrl+A` 在改名框里是"选中整个名字文本"（不含扩展名），同样没有歧义。
/// 二者同时有效时以**名称文本优先**（搭档 2026-12-23 定：先选中条目才能编辑名称）。
pub(crate) fn field_claims_key(key: &str, control: bool) -> bool {
    field_owns_key(key)
        || clip_op(key, control).is_some()
        || (control && (key.eq_ignore_ascii_case("a") || key.eq_ignore_ascii_case("z")))
}

/// 文本剪贴板的三个动作（`Ctrl+C` / `Ctrl+X` / `Ctrl+V`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClipOp {
    Copy,
    Cut,
    Paste,
}

/// 把按键归到剪贴板动作：只在按住 Ctrl 时成立（没按 Ctrl 的 c/x/v 是普通字符输入）。
fn clip_op(key: &str, control: bool) -> Option<ClipOp> {
    if !control {
        return None;
    }
    if key.eq_ignore_ascii_case("c") {
        Some(ClipOp::Copy)
    } else if key.eq_ignore_ascii_case("x") {
        Some(ClipOp::Cut)
    } else if key.eq_ignore_ascii_case("v") {
        Some(ClipOp::Paste)
    } else {
        None
    }
}

/// 系统剪贴板里有没有**可粘贴进单行输入框**的文本（右键菜单"粘贴"可用性用）。
pub(crate) fn clipboard_has_text() -> bool {
    pc_platform::clipboard::read_text()
        .and_then(|raw| paste_text_for(&raw, false))
        .is_some()
}

/// 按字符下标切出选区文本（中文/emoji 按字符，不按字节或 UTF-16 码元）。
fn selection_text_of(text: &str, range: Option<(usize, usize)>) -> Option<String> {
    let (a, b) = range?;
    let chars: Vec<char> = text.chars().collect();
    let a = a.min(chars.len());
    let b = b.min(chars.len());
    if a >= b {
        return None;
    }
    Some(chars[a..b].iter().collect())
}

/// 粘贴内容按控件形态适配：多行原样；单行把换行折成一个空格（开头/结尾的换行丢弃，
/// 连续换行只留一个空格）。空串或只有换行 → `None`（等于没粘）。
fn paste_text_for(raw: &str, multiline: bool) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    if multiline {
        return Some(raw.to_string());
    }
    let mut out = String::with_capacity(raw.len());
    let mut pending_break = false;
    for ch in raw.chars() {
        if ch == '\r' || ch == '\n' {
            pending_break = true;
            continue;
        }
        if pending_break {
            if !out.is_empty() && !out.ends_with(' ') && ch != ' ' {
                out.push(' ');
            }
            pending_break = false;
        }
        out.push(ch);
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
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
    use super::{
        clip_op, field_claims_key, field_owns_key, paste_text_for, selection_text_of, ClipOp,
        TextSnapshot, UndoHistory,
    };

    /// Ctrl+C / Ctrl+X / Ctrl+V 归文本控件；没按 Ctrl 的 c/x/v 是普通字符，Ctrl+A 仍归全选。
    #[test]
    fn clip_ops_follow_ctrl_modifier() {
        assert_eq!(clip_op("c", true), Some(ClipOp::Copy));
        assert_eq!(clip_op("x", true), Some(ClipOp::Cut));
        assert_eq!(clip_op("v", true), Some(ClipOp::Paste));
        assert_eq!(clip_op("C", true), Some(ClipOp::Copy));
        assert_eq!(clip_op("c", false), None, "没按 Ctrl 的 c 是打字");
        assert_eq!(clip_op("v", false), None);
        assert_eq!(clip_op("a", true), None, "Ctrl+A 走全选分支");
        assert_eq!(clip_op("f5", true), None);
    }

    /// 选区按字符下标切（中文、emoji 都是单字符），越界/空选区给 None。
    #[test]
    fn selection_text_uses_char_indices() {
        assert_eq!(selection_text_of("甲乙abc", Some((2, 5))), Some("abc".to_string()));
        assert_eq!(selection_text_of("a😀b", Some((1, 2))), Some("😀".to_string()));
        assert_eq!(selection_text_of("abc", None), None);
        assert_eq!(selection_text_of("abc", Some((2, 2))), None);
        assert_eq!(selection_text_of("abc", Some((5, 9))), None);
    }

    /// 单行框把换行折成一个空格；多行框原样；空串/纯换行当没粘。
    #[test]
    fn paste_text_flattens_newlines_in_single_line_only() {
        assert_eq!(
            paste_text_for("line1\nline2", false),
            Some("line1 line2".to_string())
        );
        assert_eq!(paste_text_for("a\r\nb\rc", false), Some("a b c".to_string()));
        assert_eq!(paste_text_for("\n\na", false), Some("a".to_string()));
        assert_eq!(paste_text_for("a\n\nb", false), Some("a b".to_string()));
        assert_eq!(paste_text_for("a\n b", false), Some("a b".to_string()));
        assert_eq!(paste_text_for("\n\n", false), None);
        assert_eq!(paste_text_for("", false), None);
        assert_eq!(
            paste_text_for("line1\nline2", true),
            Some("line1\nline2".to_string())
        );
    }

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

    /// 焦点在改名/地址栏/查找框时，页面捕获阶段必须让给输入框的键集合：
    /// 文本剪贴板三键、全选、光标/删除键。
    #[test]
    fn field_claims_clipboard_select_all_and_editing_keys() {
        for k in ["c", "C", "x", "v"] {
            assert!(field_claims_key(k, true), "Ctrl+{k} 归输入框");
            assert!(!field_claims_key(k, false), "不带 Ctrl 的 {k} 是打字");
        }
        assert!(field_claims_key("a", true), "Ctrl+A 在编辑名称时选中名称文本，归输入框");
        assert!(!field_claims_key("a", false));
        assert!(field_claims_key("z", true), "Ctrl+Z 撤销归输入框");
        assert!(field_claims_key("Z", true));
        assert!(!field_claims_key("z", false));
        assert!(field_claims_key("delete", false));
        assert!(field_claims_key("left", false));
        assert!(!field_claims_key("f5", false));
        assert!(!field_claims_key("d", true), "Ctrl+D 仍归页面（无歧义文件操作）");
    }

    fn snap(text: &str, caret: usize) -> TextSnapshot {
        TextSnapshot {
            text: text.to_string(),
            caret,
            anchor: None,
        }
    }

    /// 撤销栈：后进先出、相同文本不重复记、超过上限丢最旧。
    #[test]
    fn undo_history_pops_last_state_and_caps_steps() {
        let mut h = UndoHistory::default();
        assert!(!h.can_undo());
        h.push(snap("a", 1));
        h.push(snap("ab", 2));
        assert!(h.can_undo());
        assert_eq!(h.pop(), Some(snap("ab", 2)));
        assert_eq!(h.pop(), Some(snap("a", 1)));
        assert_eq!(h.pop(), None);
        // 同文本不重复记（避免无效果的撤销步）
        h.push(snap("x", 1));
        h.push(snap("x", 2));
        assert_eq!(h.pop(), Some(snap("x", 1)));
        // 上限 64：丢最旧
        let mut h = UndoHistory::default();
        for i in 0..(UndoHistory::MAX_STEPS + 5) {
            h.push(snap(&format!("t{i}"), 0));
        }
        assert_eq!(h.pop().unwrap().text, format!("t{}", UndoHistory::MAX_STEPS + 4));
        let mut left = 0;
        while h.pop().is_some() {
            left += 1;
        }
        assert_eq!(left, UndoHistory::MAX_STEPS - 1);
    }
}

/// "首可见列占整行的比例" → 像素偏移。
///
/// 两个分母的换算：`len` 是一屏占整行（`avail/(avail+max)`），比例要除以
/// `1-len` 才落在可走范围里；最后夹一次（比例 1.0 与"滚到底"是同一处）。
fn h_off_for(frac: f32, max: f32, avail: f32) -> f32 {
    if max <= 0.0 {
        return 0.0;
    }
    let len = if avail + max > 0.0 {
        avail / (avail + max)
    } else {
        1.0
    };
    let t = (frac / (1.0 - len).max(1e-6)).clamp(0.0, 1.0);
    (t * max).clamp(0.0, max)
}

#[cfg(test)]
mod h_scroll_tests {
    use super::h_off_for;

    /// 横滚的比例换算：0 在左端、1 在右端、中间按可走范围线性。
    #[test]
    fn strip_h_fraction_maps_onto_the_travel() {
        // 一行宽 1000（一屏 200 + 能滚 800）
        assert_eq!(h_off_for(0.0, 800.0, 200.0), 0.0);
        assert!((h_off_for(1.0, 800.0, 200.0) - 800.0).abs() < 0.01);
        // 0.5 落在可走范围的正中：t = 0.5/0.8 = 0.625 → 500px
        assert!((h_off_for(0.5, 800.0, 200.0) - 500.0).abs() < 0.01);
        // 没有可滚的：一律 0
        assert_eq!(h_off_for(0.7, 0.0, 200.0), 0.0);
    }
}
