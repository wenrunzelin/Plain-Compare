//! 文件夹比较表格：**窗口化的树表**。
//!
//! # 为什么第一版就必须窗口化
//!
//! 需求 A-08 要求"10000 个文件的目录比较在 5 秒内完成"，而真实用户的目录动辄十万项。
//! 十万行如果是十万个元素，问题不在绘制（gpui 本来就只画可见部分），而在
//! **元素构造 + 布局**：十万个 `div` 进 `taffy` 做完整布局，那是几百毫秒到几秒的停顿，
//! 每一帧重排一次，滚动直接变成幻灯片。
//!
//! `uniform_list` 解决的正是这一段：它**不把行交给完整布局系统**，只量第一行、
//! 其余按等高线性排布，并且**只构造视口内那几十个元素**。
//!
//! # 树是"展平之后才交给列表"的
//!
//! `uniform_list` 只认"第 i 行"，不认父子。所以树在前一步就被展平成一串前序行
//! （`pc_core::flatten`），**折叠子树的子项根本不在这个 Vec 里**——于是"行数"就是
//! 真实要画的行数，窗口化照常成立。
//!
//! 这是刻意的分工：树结构、展开态、前导线的形状全在 `pc-core`（纯逻辑、可单测），
//! 这里只负责把 `FlatRow` 画成像素。
//!
//! # 七列
//!
//! 左三列（名称 / 大小 / 已修改）+ 中间状态列 + 右三列（04-§9.2）。
//! 状态列的符号是**自绘几何**，不是字符——理由见 `paint` 模块。

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    div, px, rgb, uniform_list, AnyElement, EntityId, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, Styled, UniformListScrollHandle, WeakEntity,
};
use pc_core::{FontRole, Relation, Role, SideDisp, TreeShape};

use pc_core::lang::keys;

use crate::scroll::DragState;
use crate::selection::{SelSide, Selection};
use crate::compare::Side;
use crate::{paint, I18n, Metrics, Theme};

/// 一行要画的东西。**这是视图模型，不是比较结果**：
/// 引擎产出「节点 + 两侧显示类别 + 关系」，这里产出「画成什么样」。
#[derive(Debug, Clone)]
pub(crate) struct RowVM {
    /// 缩进层级（根层为 0）。
    pub depth: u16,
    /// 行身份。展开折叠要点它——不能用 `rel_path`（冲突拆出的两行同名）。
    pub rel_path: String,
    /// 这一行是怎么来的（配对 / 单侧 / 类型冲突拆出的哪一半）。dump 与判据要它。
    pub row_kind: pc_core::RowKind,
    pub name: String,
    /// 右侧的显示名。两侧同名的常见情况留空，渲染时回退到 `name`——
    /// 十万行都存一份重复字符串，白占十兆。
    pub right_name: String,
    /// 大小 / 修改时间：**存数值，不存成品文本**。
    ///
    /// 这是"十万行不卡"的关键一处：格式化是每行成本，提前算好就是把
    /// O(总行数) 的活儿压在主线程上（实测 10 万条目光这一步就 13 秒）。
    /// 存数值之后，只有视口里那几十行才格式化，总成本从 O(n) 降到 O(可见)。
    pub left_size: u64,
    pub right_size: u64,
    /// Unix 纳秒，0 = 取不到（渲染成空串，不显示 1970）。
    pub left_mtime: i64,
    pub right_mtime: i64,
    /// 这一侧是目录（大小列留空——目录的"大小"是子项汇总，段 6 还没算）。
    pub left_is_dir: bool,
    pub right_is_dir: bool,
    /// 两侧各自的分侧显示类别：决定文字色与图标色，**各自独立**。
    pub left_disp: SideDisp,
    pub right_disp: SideDisp,
    /// 这一行两侧的关系：状态列符号。
    pub rel: Relation,
    /// 子树里有特别差异 → 整行橙黄底（读 `bubbled`，不是 `relation`）。
    pub special: bool,
    pub has_children: bool,
    pub expanded: bool,
    /// 这一行是目录（图标与文件不同）。
    pub is_dir: bool,
    /// 「相同」是**只比过元数据**得来的，内容还没验。界面把 `=` 画淡，
    /// 底栏写「校验中 N%」——不能让"未校验的相同"看起来跟"验过的相同"一样。
    pub unverified: bool,
    /// 前导树线的形状，**左右各一份**（两棵不同的树）。
    pub left_shape: TreeShape,
    pub right_shape: TreeShape,
}

impl RowVM {
    /// 诊断/占位用的假行。**不参与真实比较**，只为把窗口化压一遍。
    pub(crate) fn dummy(i: usize) -> Self {
        let (rel, left_disp, right_disp, special) = match i % 12 {
            0 | 1 | 2 | 3 | 4 => (Relation::Same, SideDisp::Same, SideDisp::Same, false),
            5 => (Relation::LeftNewer, SideDisp::Newer, SideDisp::Older, false),
            6 => (Relation::RightNewer, SideDisp::Older, SideDisp::Newer, false),
            7 => (Relation::LeftOnly, SideDisp::Unique, SideDisp::None, false),
            8 => (Relation::RightOnly, SideDisp::None, SideDisp::Unique, false),
            9 => (Relation::Special, SideDisp::Special, SideDisp::Special, true),
            _ => (Relation::Same, SideDisp::Same, SideDisp::Same, false),
        };
        let depth = (i % 4) as u16;
        let left_present = left_disp != SideDisp::None;
        let right_present = right_disp != SideDisp::None;
        Self {
            depth,
            rel_path: format!("file_{i:06}.txt"),
            row_kind: pc_core::RowKind::Both,
            name: format!("file_{i:06}.txt"),
            right_name: String::new(),
            left_size: ((i * 7) % 900 + 1) as u64 * 1024,
            right_size: ((i * 3) % 900 + 1) as u64 * 1024,
            left_mtime: 1_700_000_000 * 1_000_000_000,
            right_mtime: 1_699_000_000 * 1_000_000_000,
            left_is_dir: i % 5 == 0,
            right_is_dir: i % 5 == 0,
            left_disp,
            right_disp,
            rel,
            special,
            has_children: i % 5 == 0,
            expanded: i % 10 == 0,
            is_dir: i % 5 == 0,
            unverified: false,
            left_shape: TreeShape {
                through: u64::from(depth > 0),
                last: i % 3 == 0,
                present: left_present,
            },
            right_shape: TreeShape {
                through: u64::from(depth > 0),
                last: i % 3 == 0,
                present: right_present,
            },
        }
    }

    /// 第 1 层底色（第 2 层的特别差异在这里一并覆盖）。
    ///
    /// **签名里没有「这一侧有没有项」是有意的**：占位格与普通格同底色
    /// （04-§4.1），把 `present` 传进来，就是在重演「占位更浅 + 45° 斜纹」
    /// 那套已废弃的做法——底色一旦跟着内容走，独有项空行就成了唯一的例外。
    pub(crate) fn band(&self, index: usize) -> Role {
        if self.special {
            Role::RowSpecial
        } else if index % 2 == 1 {
            Role::ZebraBand
        } else {
            Role::Surface
        }
    }

    /// 这一侧有没有内容。**只用来决定画不画名字 / 大小的列**，与底色无关。
    pub(crate) fn present(&self, left: bool) -> bool {
        if left {
            self.left_shape.present
        } else {
            self.right_shape.present
        }
    }
}

/// 表格滚动要用到的几件东西。打包是刻意的：单看参数表，"句柄、拖动状态、视图 id"
/// 是一堆不相干的名字；打包之后一眼看出它们服务于同一件事。
pub(crate) struct ScrollWiring<'a> {
    pub handle: &'a UniformListScrollHandle,
    pub drag: &'a Rc<DragState>,
    pub settled: &'a Cell<bool>,
    pub view: EntityId,
    /// 这一帧实际构造了几行（判据用它断言"不随总行数增长"）。
    pub rendered: &'a Rc<Cell<usize>>,
    /// 当前鼠标拖选状态（空白框选时画矩形反馈；没有拖选为 `None`）。
    pub drag_sel: Option<&'a crate::folder::chrome::CompareDrag>,
}

/// 正在**行内编辑**的一格（目前只有重命名用它）。
///
/// 为什么不复用提示框：重命名是在改"这一行这一格"，用户的眼睛钉在那个名字上；
/// 弹一个居中的输入框，等于让他把名字抄到另一个地方去改（旧栈也是行内编辑）。
///
/// 传进表格的是**值**而不是引用：`uniform_list` 的构建闭包要求 `'static`，
/// 引用活不到那时候。`Entity` 本身是句柄，克隆只是引用计数 +1。
#[derive(Clone)]
pub(crate) struct InlineEdit {
    /// 哪一行（`rel_path`）。行身份还有 `kind`，但重命名**只认单行**，
    /// 且两行同 `rel_path` 只可能出现在类型冲突那种一对，改名时也不会歧义。
    pub rel: String,
    /// 编辑的是哪一侧（左半表 / 右半表）。
    pub is_left: bool,
    pub field: gpui::Entity<crate::input::TextField>,
}

/// 表头 + 窗口化的行列表。
/// 「已修改」列的时间文本：按配置的日期格式格式化。
///
/// `system` 保持原有 `YYYY/MM/DD HH:MM:SS`（本地时间，默认，兼容既有判据）；
/// `iso8601` 固定 UTC 带 `Z`；`relative` 用语言包里的相对时间（超过 30 天退回本地绝对时间）。
fn format_time_text(ns: i64, format: &str, now_secs: i64, pack: &pc_core::lang::LangPack) -> String {
    if ns <= 0 {
        return String::new();
    }
    match format {
        "iso8601" => pc_platform::clock::format_unix_ns_iso(ns),
        "relative" => format_relative_time(ns, now_secs, pack),
        _ => pc_platform::clock::format_unix_ns(ns),
    }
}

fn relative_text(pack: &pc_core::lang::LangPack, key: &str, n: Option<i64>) -> String {
    match n {
        Some(n) => pc_core::lang::fill(pack.t(key), &[n.to_string()]),
        None => pack.t(key).to_string(),
    }
}

fn format_relative_time(ns: i64, now_secs: i64, pack: &pc_core::lang::LangPack) -> String {
    let secs = ns / 1_000_000_000;
    let delta = now_secs - secs;
    if delta < 0 {
        return relative_text(pack, keys::TIME_REL_FUTURE, None);
    }
    if delta < 60 {
        return relative_text(pack, keys::TIME_REL_JUST_NOW, None);
    }
    if delta < 3_600 {
        return relative_text(pack, keys::TIME_REL_MINUTES, Some(delta / 60));
    }
    if delta < 86_400 {
        return relative_text(pack, keys::TIME_REL_HOURS, Some(delta / 3_600));
    }
    if delta < 30 * 86_400 {
        return relative_text(pack, keys::TIME_REL_DAYS, Some(delta / 86_400));
    }
    pc_platform::clock::format_unix_ns(ns)
}

/// 「已修改」列渲染时的日期格式上下文（`uniform_list` 闭包要 `'static`，把语言包拷一份搬进去）。
#[derive(Clone)]
struct DateTimeFmt {
    format: String,
    now_secs: i64,
    pack: pc_core::lang::LangPack,
}

impl DateTimeFmt {
    fn text(&self, ns: i64) -> String {
        format_time_text(ns, &self.format, self.now_secs, &self.pack)
    }
}

pub(crate) fn table_panel(
    rows: &Arc<Vec<RowVM>>,
    theme: Theme,
    metrics: Metrics,
    wiring: &ScrollWiring,
    sel: &Selection,
    inline: Option<InlineEdit>,
    i18n: &I18n,
    datetime_format: &str,
    cx: &mut gpui::Context<crate::Shell>,
) -> AnyElement {
    let small = theme.font_size(FontRole::Small);
    let row_h = metrics.row_height.value();
    let pad = metrics.cell_padding_x.value();
    // 状态列宽 6%（04-§9.2）。给下限 56px：再窄符号就贴边了。
    let status_w = 56.0;
    // 大小 / 时间两列定宽：内容长度可预期，给弹性只会让名称列忽宽忽窄。
    let meta_w = 140.0;

    let head_cell = |text: String, w: Option<f32>| {
        let mut d = div()
            .flex_none()
            .text_size(px(small))
            .text_color(rgb(theme.color(Role::TextSecondary)))
            .overflow_hidden()
            .whitespace_nowrap();
        if let Some(w) = w {
            d = d.w(px(w));
        } else {
            d = d.flex_1();
        }
        d.child(text)
    };

    // 表头与数据行**必须同构**：同样的「左右半 + 中缝 + 两半各自 px(pad)」。
    // 少一层内边距，"大小/时间"两列就会整体错开十几像素——列头对不上列。
    let half_header = || {
        div()
            .flex()
            .flex_row()
            .flex_1()
            // `flex_1` + `min_w(0)` 是一对：只写前者，这一半的最小宽度
            // 会等于"最长那行名字的宽度"，窄窗口下两张半表把窗口撑破
            // （实测 900 客户区里右侧「修改时间」整列被推到窗外，04-§3.4）。
            .min_w(px(0.0))
            .gap(px(pad))
            .px(px(pad))
            .child(head_cell(i18n.t(keys::TABLE_COL_NAME).to_string(), None))
            .child(head_cell(i18n.t(keys::TABLE_COL_SIZE).to_string(), Some(meta_w)))
            .child(head_cell(i18n.t(keys::TABLE_COL_TIME).to_string(), Some(meta_w)))
    };

    let header = div()
        .flex()
        .flex_row()
        .w_full()
        .h(px(row_h))
        .items_center()
        .bg(rgb(theme.color(Role::SurfaceAlt)))
        .border_b_1()
        .border_color(rgb(theme.color(Role::Divider)))
        .child(half_header())
        // 状态列表头留空：一个符号列取名反而占地方。
        .child(div().flex_none().w(px(status_w)).h_full())
        .child(half_header());

    let time_fmt = DateTimeFmt {
        format: datetime_format.to_string(),
        now_secs: pc_platform::clock::unix_now(),
        pack: i18n.pack_clone(),
    };
    let count = rows.len();
    let rendered = Rc::clone(wiring.rendered);
    let data = Arc::clone(rows);
    // `cx.listener` 拿不到（`uniform_list` 的构建闭包只给 `&mut App`），
    // 但 `weak_entity` 是公开的，`listener` 内部做的也是这件事。
    let weak = cx.weak_entity();
    // 选中集快照：`uniform_list` 的构建闭包要求 `'static`，只能把值搬进去。
    // `Selection` 内部是 `Rc`，这里等于引用计数 +1（不是逐项克隆）。
    let sel = sel.clone();

    // 行内容：按 `range` 现算，不预先建好。`range` 由 `uniform_list` 按滚动位置给出。
    let builder = move |range: std::ops::Range<usize>,
                        _w: &mut gpui::Window,
                        _cx: &mut gpui::App| {
        rendered.set(range.len());
        range
            .map(|i| {
                row_div(
                    &data[i],
                    i,
                    theme,
                    metrics,
                    &sel,
                    weak.clone(),
                    inline.as_ref(),
                    &time_fmt,
                )
            })
            .collect::<Vec<_>>()
    };

    // `track_scroll` 要一个 owned 句柄；`UniformListScrollHandle` 没有 `Clone`，
    // 但内部就是 `Rc<RefCell<..>>`，手工包一层等价于克隆（共享同一份滚动状态）。
    let owned = UniformListScrollHandle(Rc::clone(&wiring.handle.0));
    let list = uniform_list("compare-rows", count, builder)
        .flex_1()
        // 三个 `min_h(0)` 缺一不可：容器、行区、列表本身。少任何一个，
        // 最小高度都会退回"已构造行数 × 行高"，于是表格比自己的槽高出一截，
        // 底线会画到日志面板与状态栏底下（实测 916×600 时高 7px）。
        .min_h(px(0.0))
        .track_scroll(owned);

    // 滚动条：读 `uniform_list` 内部的 `base_handle`。内容高是确定的
    // （行数 × 定高），直接算——**不去反推 `bounds()`**，那是上一帧 paint 才写的。
    let content_h = count as f32 * row_h;
    let bar = {
        let state = wiring.handle.0.borrow();
        crate::scroll::v_scroll_bar(
            &state.base_handle,
            content_h,
            theme,
            small,
            wiring.drag,
            wiring.view,
        )
    };
    crate::scroll::repaint_once(wiring.settled, cx);

    // 空白处拖选的矩形反馈：窗口坐标 → 列表容器内的局部坐标，夹在列表区内。
    let drag_overlay = wiring.drag_sel.and_then(|drag| {
        if !matches!(drag.kind, crate::folder::chrome::CompareDragKind::Blank) {
            return None;
        }
        let st = wiring.handle.0.borrow();
        let b = st.base_handle.bounds();
        let (left, top) = (f32::from(b.origin.x), f32::from(b.origin.y));
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        if w <= 0.0 || h <= 0.0 {
            return None;
        }
        let x0 = (drag.start_x - left).clamp(0.0, w);
        let x1 = (drag.cur_x - left).clamp(0.0, w);
        let y0 = (drag.start_y - top).clamp(0.0, h);
        let y1 = (drag.cur_y - top).clamp(0.0, h);
        let (rw, rh) = ((x1 - x0).abs(), (y1 - y0).abs());
        // 还没拖出面积就不画一个零宽高的框。
        if rw < 1.0 && rh < 1.0 {
            return None;
        }
        Some((x0.min(x1), y0.min(y1), rw, rh))
    });

    let blank_down = cx.listener(
        |this: &mut crate::Shell,
         ev: &MouseDownEvent,
         _w: &mut gpui::Window,
         cx: &mut gpui::Context<crate::Shell>| {
            if ev.click_count != 1 {
                return;
            }
            let (x, y) = (f32::from(ev.position.x), f32::from(ev.position.y));
            this.folder_blank_mouse_down(x, y, cx);
        },
    );

    div()
        .flex_1()
        // `min_h(0)` 与 `min_w(0)` 是同一个道理的另一半：不给它，这个容器的
        // **最小高度 = 已构造行数 × 行高**（实测 13 行 → 390px），于是
        // 整页比客户区高出几十像素，状态栏被顶出窗口、表格行从日志面板底下透出来。
        .min_h(px(0.0))
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(header)
        // `uniform_list` 自己带 `overflow-y: scroll`，容器只要给高度。
        .child({
            let mut area = div()
                .relative()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .flex()
                .flex_row()
                .overflow_hidden()
                // 右边留 2px：滚动条贴到窗口边上会被当成边框/装饰，看着不像能拖。
                .pr(px(2.0))
                // 列表空白处（最后一行之下）：点一下清选中 / 按住拉框拖选。
                // 行上的按下会冒泡到这里，由 `folder_blank_mouse_down` 按几何
                // （落在真实行区内 = 不是空白）挡掉，所以不用掐断冒泡。
                .on_mouse_down(MouseButton::Left, blank_down)
                .child(list)
                .children(bar);
            if let Some((x, y, w, h)) = drag_overlay {
                let accent = theme.color(Role::Accent);
                let fill = gpui::Hsla::from(rgb(accent)).opacity(0.16);
                area = area.child(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(w))
                        .h(px(h))
                        .bg(fill)
                        .border_1()
                        .border_color(rgb(accent)),
                );
            }
            area
        })
        .into_any_element()
}

/// 画一行：左三列 + 状态列 + 右三列。
#[allow(clippy::too_many_arguments)]
fn row_div(
    row: &RowVM,
    index: usize,
    theme: Theme,
    metrics: Metrics,
    sel: &Selection,
    weak: WeakEntity<crate::Shell>,
    inline: Option<&InlineEdit>,
    time_fmt: &DateTimeFmt,
) -> AnyElement {
    let row_h = metrics.row_height.value();
    let small = theme.font_size(FontRole::Small);
    let pad = metrics.cell_padding_x.value();
    let indent = metrics.indent.value();
    let meta_w = 140.0;
    let status_w = 56.0;

    // 行底：特别差异整行 → 橙黄（**盖住斑马纹**）；否则奇数行斑马。
    // `band` 只看行号与特别差异，**不看哪一侧有没有项**（04-§4.1）。
    let band = row.band(index);

    // 第 2 层的合成（04-§4.1 / §9.4）：**选中 > 特别差异 > 光标行 > 斑马**。
    //
    // 光标行铺**目标侧**那三列（浅蓝 RGB 231,240,248），不是行首的 2px 竖条：
    // 竖条压在选中行旁边根本看不出来，用户按方向键会以为"没反应"（2026-11-05 实报）。
    // 也**不是两侧都亮**（同日修正）：光标属于"我要在哪一侧动手"，
    // 跟选中色同一个归属，两侧一起亮就分不出目标侧了。
    let cursor_here = sel.is_cursor(row);
    let cursor_side = sel.target_side();

    let side = |left: bool| {
        let present = row.present(left);
        let shape = if left { row.left_shape } else { row.right_shape };
        let disp = if left { row.left_disp } else { row.right_disp };
        // 只在**要画这一行**时格式化：视口里几十行，不是全部行。
        let (size, mtime, is_dir) = if left {
            (row.left_size, row.left_mtime, row.left_is_dir)
        } else {
            (row.right_size, row.right_mtime, row.right_is_dir)
        };
        let size_text = if is_dir {
            String::new()
        } else {
            group_digits(size)
        };
        let time_text = time_fmt.text(mtime);
        let name = if left || row.right_name.is_empty() {
            row.name.clone()
        } else {
            row.right_name.clone()
        };

        // 选中只铺**这一侧**：另一侧显式保持自己的底色（含斑马纹与特别差异），
        // 状态列不管——它是"两侧关系"的中立列（04-§5.2.1）。
        // 占位侧不可选，所以这里 `present &&` 不是防御，是定义。
        let want = if left {
            SelSide::Left
        } else {
            SelSide::Right
        };
        let is_sel = present && sel.side_of(row) == Some(want);
        // 光标行只在**目标侧**、且这一侧真有项时铺（占位侧不亮）。
        // 特别差异行的优先级更高，光标不覆盖它。
        let is_cursor = cursor_here && !row.special && present && want == cursor_side;
        // 其余格子一律回斑马 / 特别差异底 —— 占位格也一样（04-§4.1）。
        let bg = if is_sel {
            Role::Selection
        } else if is_cursor {
            Role::RowCursor
        } else {
            band
        };

        let mut cell = div()
            .flex()
            .flex_row()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .items_center()
            .gap(px(pad))
            .px(px(pad))
            .bg(rgb(theme.color(bg)))
            .relative()
            .overflow_hidden();

        // 占位侧**什么都不叠**：既没有更浅的底，也没有斜纹。
        // 04-§4.1 已废弃"占位格更浅 + 45° 斜纹"——那是把底色和内容耦合起来，
        // 独有项的空行上一眼就看得出特判。斜纹只留给文本比较视图的"无行号侧"，
        // 那是另一件事（那边缺的是**行**，不是一格）。

        // 前导树线 + `±` 框 + 图标 + 名字。它们必须在同一个 flex 行里，
        // 否则缩进和名字会各自算一套间距，行与行对不齐。
        let mut lead = div()
            .flex()
            .flex_row()
            .flex_none()
            .items_center()
            .h_full()
            .child(paint::guide_lines(
                shape,
                row.depth,
                indent,
                row_h,
                theme.color(Role::GuideLine),
            ));
        // 有子项才画框；**占位侧不画**（04-§9.2 细则 2：那一侧只竖直穿过）。
        if shape.present && row.has_children {
            let boxed = div()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .w(px(indent))
                .h_full()
                .child(paint::expand_box(
                    row.expanded,
                    theme.color(Role::TextSecondary),
                ));
            // 点击只挂在框上：整格可点会把"点一行"变成"展开"。
            let weak = weak.clone();
            lead = lead.child(boxed.on_mouse_down(
                MouseButton::Left,
                move |ev: &MouseDownEvent, _w: &mut gpui::Window, cx: &mut gpui::App| {
                    // **双击的第二下不再翻**。双击本来就是"点了两下"，两下各翻一次
                    // 等于展开又收起——用户看到的是"双击了没反应"（实报）。
                    // 展开一次是双击想要的语义，第二下丢掉即可。
                    if ev.click_count >= 2 {
                        return;
                    }
                    weak.update(cx, |this: &mut crate::Shell, cx| {
                        this.toggle_tree_row(index, cx);
                    })
                    .ok();
                },
            ));
        } else if row.has_children {
            // 这一侧是占位但另一侧有子项：框的位置要留出来，否则两侧名字错位。
            lead = lead.child(div().flex_none().w(px(indent)).h_full());
        }
        lead = lead.child(paint::shape_icon(row.is_dir, theme.color(Role::TextSecondary)));

        let mut inner = div().flex().flex_row().flex_1().items_center().gap(px(pad));
        inner = inner.child(lead);
        if present {
            // 正在**行内重命名**的这一格：换成真输入框（IME、光标、横向滚动都在
            // `input::TextField` 里调教好了，这里只负责摆位置）。
            let editing = inline.filter(|e| e.is_left == left && e.rel == row.rel_path);
            inner = match editing {
                Some(ed) => {
                    // 正在编辑文件名时，右键开**文本编辑菜单**（复制/剪切/粘贴/删除/全选族），
                    // 不落回单元格的文件夹行右键菜单；掐断冒泡，否则父格还会再开一次。
                    let ctx_weak = weak.clone();
                    inner.child(
                        // 「正在这一格里编辑」的视觉标记：只给一层薄底 + 细框，
                        // **不加内边距**——加了文字就右移，用户会看到"名字突然跳了一下"。
                        // 输入框自己是 `bare` 的（无边框、无内边距），所以这一层就是全部装饰。
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .h_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .rounded(px(2.0))
                            .bg(rgb(theme.color(Role::Surface)))
                            .border_1()
                            .border_color(rgb(theme.color(Role::Accent)))
                            .child(ed.field.clone())
                            .on_mouse_down(
                                MouseButton::Right,
                                move |ev: &MouseDownEvent,
                                      _w: &mut gpui::Window,
                                      cx: &mut gpui::App| {
                                    let (x, y) =
                                        (f32::from(ev.position.x), f32::from(ev.position.y));
                                    cx.stop_propagation();
                                    ctx_weak
                                        .update(cx, |this: &mut crate::Shell, cx| {
                                            this.open_text_ctx_menu(x, y, cx);
                                        })
                                        .ok();
                                },
                            ),
                    )
                }
                None => inner.child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(small))
                        .text_color(rgb(theme.color(paint::text_role(disp))))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(name),
                ),
            };
        }
        cell = cell.child(inner);

        if present {
            cell = cell.child(meta_cell(size_text, meta_w, small, theme));
            cell = cell.child(meta_cell(time_text, meta_w, small, theme));
        } else {
            // 占位侧的两列也要占位：不占的话名称列会吃掉它们的宽度，两侧对不齐。
            cell = cell.child(div().flex_none().w(px(meta_w)));
            cell = cell.child(div().flex_none().w(px(meta_w)));
        }
        // 左键：**单击 = 选中这一格**（P0），双击 = 展开/折叠；按住拖动 = 拖选。
        //
        // 两件事挂**同一个**处理器、按 `click_count` 分派：分开挂两个
        // `on_mouse_down` 的话，双击的第一下会先被"选中"处理掉——gpui 不会替我们
        // 判断"这一下已经被别人消费了"，两个监听都会跑。
        let dbl_weak = weak.clone();
        let hit_side = if left { Side::Left } else { Side::Right };
        cell = cell.on_mouse_down(
            MouseButton::Left,
            move |ev: &MouseDownEvent, _w: &mut gpui::Window, cx: &mut gpui::App| {
                // **一次连击只翻一次**：判 `== 2` 而不是 `>= 2`。
                //
                // `click_count` 是"这一串连击里的第几下"：双击是 1、2，连点四下是 1、2、3、4。
                // 写成 `>= 2` 的话，连点四下会翻**三次**（展开、折叠、展开），连点三下翻两次、
                // 净效果是"什么都没发生"——用户报的现象正是"连点两下没反应"。
                // 手势该按"串"算一次：第二下翻，后面的下都是同一串的尾巴，丢掉。
                // （左边那个小三角按 `>= 2` 挡掉整串，因为它单击就翻。）
                if ev.click_count == 2 {
                    // 双击 = "进这一行"：目录展开/折叠，两侧都是文本文件就进文本比较页。
                    // 分派在 `dbl_click_row` 里（判据与右键第一族同一条）。
                    dbl_weak
                        .update(cx, |this: &mut crate::Shell, cx| {
                            this.dbl_click_row(index, cx);
                        })
                        .ok();
                    return;
                }
                if ev.click_count > 2 {
                    return;
                }
                let (ctrl, shift) = (ev.modifiers.control, ev.modifiers.shift);
                let y = f32::from(ev.position.y);
                dbl_weak
                    .update(cx, |this: &mut crate::Shell, cx| {
                        // 单击 + 拖选起点：先留一份按下前快照，跨栏失效时原样恢复。
                        this.folder_row_mouse_down(index, hit_side, ctrl, shift, y, cx);
                    })
                    .ok();
            },
        );

        // 右键：**按点中的那一侧**开菜单（04-§5.2.1「本侧」的定义）。
        // 挂在单元格上而不是整行上：整行覆盖两侧，就分不出用户指的是哪一边。
        let ctx_weak = weak.clone();
        cell.on_mouse_down(
            MouseButton::Right,
            move |ev: &MouseDownEvent, _w: &mut gpui::Window, cx: &mut gpui::App| {
                let (x, y) = (f32::from(ev.position.x), f32::from(ev.position.y));
                let (ctrl, shift) = (ev.modifiers.control, ev.modifiers.shift);
                ctx_weak
                    .update(cx, |this: &mut crate::Shell, cx| {
                        // **先落选中，再开菜单**（旧栈 `CtxHit`）：菜单的方向词按「本侧」生成，
                        // 而「本侧」读选中侧——顺序反过来就会按"上一次的选中"说话。
                        this.ctx_hit_row(index, hit_side, ctrl, shift, cx);
                        this.open_ctx_menu(hit_side, x, y, index, cx);
                    })
                    .ok();
            },
        )
    };

    div()
        .flex()
        .flex_row()
        .w_full()
        .h(px(row_h))
        // 光标行不再另画标记：它的表达就是 `row_bg`（第 2 层整行底），
        // 与选中色、特别差异同处一层、由优先级决定谁盖谁（04-§4.1）。
        .child(side(true))
        .child({
            let ctx_weak = weak.clone();
            div()
                .flex_none()
                .w(px(status_w))
                .h_full()
                // 状态列不属于任何一侧：选中色与光标色都不铺它（04-§4.1）。
                .bg(rgb(theme.color(band)))
                .flex()
                .items_center()
                .justify_center()
                .child(paint::status_symbol(
                    row.rel,
                    // 未校验的「相同」画淡：它是待定结论，不是已验结论。
                    if row.unverified {
                        theme.color(Role::TextDisabled)
                    } else {
                        theme.color(Role::TextSecondary)
                    },
                ))
                // 状态列**不属于任何一侧**：右键这里时沿用上一次点中的侧别
                // （首次默认左侧），04-§5.2.1 的明文口径。
                .on_mouse_down(
                    MouseButton::Right,
                    move |ev: &MouseDownEvent, _w: &mut gpui::Window, cx: &mut gpui::App| {
                        let (x, y) = (f32::from(ev.position.x), f32::from(ev.position.y));
                        ctx_weak
                            .update(cx, |this: &mut crate::Shell, cx| {
                                let side = this.ctx_side();
                                this.open_ctx_menu(side, x, y, index, cx);
                            })
                            .ok();
                    },
                )
        })
        .child(side(false))
        .into_any_element()
}

/// 字节数 → 千分位数字串（04-§9.2 的大小列就是字节数）。
///
/// 放在渲染这一层：它是**显示格式**，不是数据。core 不认识千分位。
/// 千位分隔（`938,722,696`）。**这不是字节单位格式化**——单位规则只有一份，
/// 在 `pc_core::bytes`；这里刻意保留精确字节：比较器要靠"差一个字节"判断两侧不同，
/// 换算成 MB 就把这个信息抹掉了。名字也照着说明取，免得有人当第二份轮子来改。
pub(crate) fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// 大小 / 时间这类定宽文本格。
fn meta_cell(text: String, w: f32, small: f32, theme: Theme) -> AnyElement {
    div()
        .flex_none()
        .w(px(w))
        .text_size(px(small))
        .text_color(rgb(theme.color(Role::TextSecondary)))
        .overflow_hidden()
        .whitespace_nowrap()
        .child(text)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_rows_have_one_side_missing() {
        let row = RowVM::dummy(7); // LeftOnly
        assert!(row.present(true));
        assert!(!row.present(false));
        let row = RowVM::dummy(8); // RightOnly
        assert!(!row.present(true));
        assert!(row.present(false));
        // 其余状态两侧都在（特别差异是两侧都有、内容不同）。
        for i in [0, 5, 6, 9] {
            let r = RowVM::dummy(i);
            assert!(r.present(true) && r.present(false), "{i} 两侧都该在");
        }
    }

    #[test]
    fn placeholder_cell_uses_the_same_band_as_a_plain_cell() {
        // 04-§4.1：占位格与普通格同底色，底色只跟可视行号走。
        // 左侧独有的行，右侧整格也必须按行号取斑马——不是"更浅的占位色 + 斜纹"。
        let only_left = RowVM::dummy(7);
        assert!(!only_left.present(false), "这一行的右侧该是占位");
        assert_eq!(
            only_left.band(3),
            Role::ZebraBand,
            "占位格在奇数行仍是斑马灰"
        );
        assert_eq!(only_left.band(4), Role::Surface, "占位格在偶数行仍是白底");
        // 特别差异盖住斑马，整行不分奇偶、不分哪一侧。
        let special = RowVM::dummy(9);
        assert!(special.present(true) && special.present(false), "两侧都在");
        for i in 0..4 {
            assert_eq!(
                special.band(i),
                Role::RowSpecial,
                "特别差异整行橙黄，第 {i} 行也不例外"
            );
        }
    }

    #[test]
    fn newer_is_the_side_that_is_newer_not_the_left_column() {
        // 03-§8.1.1 第 1 条：写成"左列固定红"，右侧较新时方向就全反了。
        // 现在由 core 的 SideDisp 决定，UI 只做映射——映射本身也要对。
        assert_eq!(paint::text_role(SideDisp::Newer), Role::DiffNewer);
        assert_eq!(paint::text_role(SideDisp::Older), Role::DiffOlder);
        assert_eq!(paint::text_role(SideDisp::Unique), Role::DiffUnique);
        assert_eq!(paint::text_role(SideDisp::Special), Role::DiffSpecial);
    }

    #[test]
    fn time_column_respects_configured_format() {
        let pack = pc_core::lang::load("zh-CN", None).0;
        let now = 1_700_000_000i64;
        let ns = now * 1_000_000_000;
        assert_eq!(format_time_text(0, "relative", now, &pack), "");
        assert_eq!(format_time_text(ns, "system", now, &pack).len(), 19);
        assert_eq!(
            format_time_text(ns, "iso8601", now, &pack),
            "2023-11-14T22:13:20Z"
        );
        assert_eq!(
            format_time_text((now - 30) * 1_000_000_000, "relative", now, &pack),
            "刚刚"
        );
        assert_eq!(
            format_time_text((now - 120) * 1_000_000_000, "relative", now, &pack),
            "2 分钟前"
        );
        assert_eq!(
            format_time_text((now - 3 * 3_600) * 1_000_000_000, "relative", now, &pack),
            "3 小时前"
        );
        assert_eq!(
            format_time_text((now - 2 * 86_400) * 1_000_000_000, "relative", now, &pack),
            "2 天前"
        );
        let old = (now - 31 * 86_400) * 1_000_000_000;
        assert_eq!(
            format_time_text(old, "relative", now, &pack),
            format_time_text(old, "system", now, &pack),
            "超过 30 天退回绝对时间"
        );
    }

    #[test]
    fn dummy_rows_cover_every_relation() {
        // 假行要能把每一条着色路径都画到——只出"相同"等于只测了斑马纹。
        let rels: std::collections::BTreeSet<&str> =
            (0..24).map(|i| RowVM::dummy(i).rel.key()).collect();
        assert_eq!(rels.len(), 6, "六种关系都要出现");
    }
}
