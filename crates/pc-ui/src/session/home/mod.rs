//! 主界面 —— 会话页。
//!
//! 布局照旧栈 `MainForm.BuildHomePage`（这一页是新栈里最"照搬"的一页，
//! 旧栈已经跑通的界面操作方式先继承过来，再谈优化）：
//!
//! ```text
//! ┌──────────┬──────────────────────────────────┐
//! │ 会话      │ 当前会话: -                       │
//! │  新建     │   左: -                           │
//! │   ├ 文件夹 │   右: -                           │
//! │   └ 文本   │   [打开] [编辑]                    │
//! │  用户保存  │                                  │
//! │  自动保存  │      拖放提示两行                  │
//! │          │   [文件夹比较] [文本比较]           │
//! ├──────────┴──────────────────────────────────┤
//! │ 状态栏                                       │
//! └─────────────────────────────────────────────┘
//! ```
//!
//! ## 结构先行的理由
//!
//! 会话模型在 S16 才落。**先把结构画出来**：结构决定模型要提供什么，
//! 先画再定模型比先定模型再硬塞界面少返工。
//!
//! 现在的取值全是"空"：树里没有会话条、详情三个值都是 `-`、会话数 0。
//! **没有假数据**——造几条假会话看着热闹，接线时反而要先把假数据摘掉。
//!
//! ## S16 接线点（改这里就够）
//!
//! | 位置 | 现在 | 接什么 |
//! |---|---|---|
//! | [`crate::session_tree::rows`] | 只有「新建」与空的「用户保存」 | 用户保存 / 自动保存两份列表 |
//! | [`Shell::detail_panel`] | 三个 `-` | 选中会话的名字与左右路径 |
//! | [`Shell::tab_strip`] | 不渲染 | 会话栈（≥2 个才出现） |
//! | [`Shell::status_bar`] 计数 | 0 | 会话数、差异计数 |
//!
//! 所有取色走 `Role`、取字号走 `FontRole`、文案走语言键、动作走 `CommandId`。

use gpui::*;

use pc_core::command::CommandId;
use pc_core::session_store::SessionKind;
use pc_core::lang::keys;
use pc_core::{FontRole, Role};

use crate::{session_tree, Metrics, Shell, Theme};

mod dump;
mod shortcuts;
mod view;

pub(crate) use shortcuts::HomeShortcuts;
pub(crate) use view::{HomeView, TreeRow};

/// 详情里没有选中会话时显示的占位。**不是文案**，是"空"的记号。
const NONE_MARK: &str = "-";

/// 最近会话网格最多放几个。
///
/// 5 个 = 一排就够。这条清单回答的是"我刚才在比哪几个"，
/// 不是"我的历史"——时间一长就不叫最近了，要找更早的去左边的树（那块本来就是干这个的）。
const RECENT_MAX: usize = 5;

/// 「最近」的时间窗：只列今天和昨天（`time_group` ≤ 1）。
///
/// 按**本地自然日**算，不是"48 小时"：凌晨一点开的应用，昨天下午的会话
/// 按 48 小时还在窗内，按自然日已经该走了——用户心里的"昨天"是日历翻页。
const RECENT_MAX_DAY_GROUP: u8 = 1;

/// 网格最多显示两行，再多就滚（右侧出滚动条），不往上顶按钮。
const RECENT_ROWS: f32 = 2.0;

/// 带点击处理的按钮。禁用态只改颜色、不挂 handler（挂上去点了会执行）。
fn btn_with(
    label: String,
    enabled: bool,
    theme: Theme,
    metrics: Metrics,
    cx: &mut Context<Shell>,
    action: impl Fn(&mut Shell, &mut Context<Shell>) + 'static,
) -> AnyElement {
    let small = theme.font_size(FontRole::Small);
    let color = if enabled {
        Role::Accent
    } else {
        Role::TextDisabled
    };
    let mut el = div()
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(theme.color(Role::Surface)))
        .border_1()
        .border_color(rgb(theme.color(Role::Border)))
        .text_size(px(small))
        .text_color(rgb(theme.color(color)))
        // ⚠ 这里**不能** `cx.entity().read(cx)`：当前正处在 Shell 自己的 render 里，
        // 读同一实体直接 panic（实测："cannot read Shell while it is already being updated"，
        // 表现是启动一闪就退）。文案由调用方在外面取好传进来。
        .child(label);
    if enabled {
        el = el.on_mouse_down(
            MouseButton::Left,
            cx.listener(
                move |this: &mut Shell,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    action(this, cx);
                    cx.notify();
                },
            ),
        );
    }
    let _ = metrics;
    el.into_any_element()
}

impl Shell {
    /// 会话页。
    pub(crate) fn home_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let metrics = self.metrics;

        let main_row = self.tree_row(self.content_column(theme, metrics, cx), theme, metrics, cx);

        div()
            .flex_1()
            .w_full()
            .flex()
            .flex_col()
            .child(main_row)
            .child(self.status_bar(theme, metrics, cx))
            .into_any_element()
    }

    /// 「左侧会话树 + 右侧内容」这一行。**主页与两种比较页共用**。
    ///
    /// 为什么要抽出来：旧栈的树是常驻左栏，在比较页里也能切会话、也能收起来。
    /// 新栈起初只在主页有树，比较页想切会话只能先回主页；而回去再点会话，
    /// 走的又是"打开"（`open_history_entry`），整张表要重扫一遍。
    /// 树能跟到比较页之后，"切回刚才那个会话"就变成一次点名，不碰磁盘。
    pub(crate) fn tree_row(
        &self,
        content: AnyElement,
        theme: Theme,
        metrics: Metrics,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // 树视图里树**总在**：这半边与右边那半边是同一个面板的两半，
        // 不存在"只留一半"的形态。想看满屏表格是另一套视图（会话页），
        // 由 `toggle_session_tree` 在两者之间切。
        let tree_w = self.session_chrome.tree_width();

        div()
            .flex_1()
            .w_full()
            // ⚠ `overflow_hidden` 不是装饰：flex 子项默认按 min-content 参与分配，
            // 子树（会话树的定高行）会把这一行撑得比分配到的还高，
            // 于是下面的状态栏被挤出窗口（实测只剩 1px）。
            // 裁掉溢出，父级就按分配到的尺寸算。
            .overflow_hidden()
            // 定位上下文：会话树是**绝对定位**的兄弟（上下贴边，见 `session_tree::panel`）。
            // 它需要"父容器的高度"才能算出可视区，flex 的 stretch 给不了
            // （stretch 的行高按内容算，行数一多就把整列撑开）。
            .relative()
            .flex()
            .flex_row()
            // 占位：树是浮出去的，正文要靠这一格留出左边的宽度。
            // 树的占位 = 树宽 + 抓手 + 1px 分隔线：那些都是真实占位的兄弟元素，
            // 少算哪一段，正文就会被推到树下面去。
            .child(div().flex_none().w(px(
                tree_w + session_tree::TREE_SPLITTER_W + 1.0,
            )))
            // 会话树可折叠：隐藏时整块不渲染（不是画成 0 宽），
            // 这样右边内容区就是"从窗口左边开始"，不会留一条看不见的挡板。
            .children(session_tree::panel(self, theme, metrics, cx))
            .child(content)
            .into_any_element()
    }

    // ---------- 右：详情 + 快速入口 ----------

    fn content_column(&self, theme: Theme, metrics: Metrics, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex_1()
            .flex()
            .flex_col()
            // 标签栏在会话栈非空时才出现（`06-界面与交互` §一）。
            .children(crate::Shell::tabs_panel(self, theme, metrics, cx))
            .child(self.detail_panel(theme, metrics, cx))
            // 快速入口与「最近会话」是**一整组**：最近会话在按钮下方半个按钮高处，
            // 跟着按钮一起垂直居中。以前它是这一列的最后一个子项，而 `quick_panel`
            // 又是 `flex_1`——于是被顶到贴着状态栏，看着像另起一块，其实只是被挤下去了。
            .child(self.quick_panel(theme, metrics, cx))
            .into_any_element()
    }

    /// 当前会话详情：名字 + 左右路径 + 打开/编辑。
    ///
    /// 照旧栈：**恒显示**（没有选中会话时三行都是 `-`，按钮不可点），
    /// 不是"没会话就把整块藏起来"。位置固定，用户不用学"什么时候它会出现"。
    fn detail_panel(&self, theme: Theme, metrics: Metrics, cx: &mut Context<Self>) -> AnyElement {
        let body = theme.font_size(FontRole::Body);
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();
        let pad = metrics.cell_padding_x.value();
        // 当前选中的历史条目（`tree_cursor` 指向的那一行）。
        let selected = self.session.view().selected_entry(&session_tree::rows(self));
        let has_session = selected.is_some();
        let target = selected.as_ref().map(|(s, i, _)| (*s, *i));
        let (name, left, right) = match selected {
            Some((saved, index, label)) => {
                let rec = if saved {
                    self.session.catalog().saved().get(index)
                } else {
                    self.session.catalog().auto().get(index)
                };
                match rec {
                    Some(r) => (label, r.left.clone(), r.right.clone()),
                    None => (String::new(), String::new(), String::new()),
                }
            }
            None => (
                self.i18n.t(keys::HOME_NONE).to_string(),
                NONE_MARK.to_string(),
                NONE_MARK.to_string(),
            ),
        };
        let _ = &name;

        let line = |label_key: &'static str, value: &str, size: f32| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(gap / 2.0))
                .text_size(px(size))
                .child(
                    div()
                        .text_color(rgb(theme.color(Role::TextSecondary)))
                        .child(self.i18n.t(label_key).to_string()),
                )
                .child(
                    div()
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(value.to_string()),
                )
        };


        // 两个按钮各自带 handler：`cx.listener` 要 `&mut Context`，
        // 放进 `btn` 闭包里调两次会撞借用，先建后传。
        let open_btn = btn_with(
            self.i18n.t(keys::HOME_OPEN).to_string(),
            has_session,
            theme,
            metrics,
            cx,
            {
            move |this: &mut Shell, cx: &mut Context<Shell>| {
                if let Some((saved, index)) = target {
                    this.open_history_entry(saved, index, cx);
                }
            }
        });
        let edit_btn = btn_with(
            self.i18n.t(keys::HOME_EDIT).to_string(),
            has_session,
            theme,
            metrics,
            cx,
            {
            move |this: &mut Shell, cx: &mut Context<Shell>| {
                if let Some((saved, index)) = target {
                    this.open_session_editor_for(saved, index, cx);
                }
            }
        });

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(gap / 2.0))
            .px(px(pad * 2.5))
            .py(px(gap))
            // 顶上一条分隔线：详情区与标题栏/标签栏分开，和状态栏同一个理由。
            .border_b_1()
            .border_color(rgb(theme.color(Role::Divider)))
            .child(line(keys::HOME_CURRENT, &name, body))
            .child(line(keys::HOME_LEFT, &left, small))
            .child(line(keys::HOME_RIGHT, &right, small))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(gap))
                    .pt(px(gap / 2.0))
                    .child(open_btn)
                    .child(edit_btn),
            )
            .into_any_element()
    }

    /// 快速入口：拖放提示两行 + 两个大按钮。
    ///
    /// 两个按钮走 `dispatch`：现在这两条命令还是 `Planned`（点了给说明），
    /// 接线后同一处代码不用改。页面里不判断"能不能用"——那是命令表的事。
    fn quick_panel(&self, theme: Theme, metrics: Metrics, cx: &mut Context<Self>) -> AnyElement {
        let body = theme.font_size(FontRole::Body);
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();
        // 按钮高 = 3 行：旧栈写死 90（正文 20pt 时 4.5 行），
        // 换成行高倍数才能跟着字号/密度一起长。
        let btn_h = metrics.row_height.value() * 3.0;
        // 最小宽度按字号算，替英文长标签留位置（旧栈 `FitButtonWidth` 的同一诉求）。
        let btn_min_w = small * 8.0;

        let hint = |key: &'static str| {
            div()
                .text_size(px(body))
                .text_color(rgb(theme.color(Role::TextSecondary)))
                .child(self.i18n.t(key).to_string())
        };

        let big_button = |key: &'static str, id: CommandId| {
            let handler = cx.listener(
                move |this: &mut Shell,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    this.dispatch(id, cx);
                    cx.notify();
                },
            );
            div()
                .h(px(btn_h))
                .min_w(px(btn_min_w))
                .px_4()
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .bg(rgb(theme.color(Role::Surface)))
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .text_size(px(body))
                .text_color(rgb(theme.color(Role::Accent)))
                .child(self.i18n.t(key).to_string())
                .on_mouse_down(MouseButton::Left, handler)
        };

        div()
            .flex_1()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            // 整组（提示 + 两个按钮 + 最近会话）**上移 25% 按钮高**：几何正中看着偏下
            // （人眼把下方当"配重"）。做法是底部垫高——弹性居中把剩余空间平分，
            // **垫多少就抬一半**，所以要抬 25% 就得垫 50%。
            // 以前这一块只有按钮，抬 75%；现在最近会话也进来了，整组本来就偏高，
            // 抬多了按钮会顶到详情栏上。不写死像素：字号或密度一变，偏移量跟着变。
            .pb(px(btn_h * 0.5))
            .gap(px(gap / 2.0))
            .child(hint(keys::HOME_DRAG_HINT))
            .child(hint(keys::HOME_DRAG_HINT2))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(gap * 2.0))
                    .pt(px(gap))
                    .child(big_button(
                        keys::HOME_FOLDER_COMPARE,
                        CommandId::NewFolderCompare,
                    ))
                    .child(big_button(keys::HOME_TEXT_COMPARE, CommandId::NewTextCompare)),
            )
            // 最近会话与按钮的垂直间距 = **半个按钮高**（搭档定的）：
            // 再远就成"另起一块"，再近会跟按钮粘成一坨、看不出是两组东西。
            .child(self.recent_panel(theme, metrics, btn_h, cx))
            .into_any_element()
    }

    /// 右下：最近会话（图标网格）。
    ///
    /// 与树上"按时间分组"不一样：这里只回答"我刚才在比哪几个"。
    /// 名单与排序只有一份（[`Self::recent_items`]），别在这里另写一套。
    fn recent_panel(
        &self,
        theme: Theme,
        metrics: Metrics,
        btn_h: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();
        let pad = metrics.cell_padding_x.value();

        // 名单与排序只有一处（`recent_items`）：dump 报的与这里画的必须同一份。
        let items = self.recent_items();
        if items.is_empty() {
            // 一个会话都没有时不留空标题：主页已经有"拖放 / 点图标开始"两行提示，
            // 再来一个空网格只是占地方。
            return div().into_any_element();
        }

        // 单元格宽度按字号算：`small * 10` 让 5 个在默认宽度（1000）里**排成一排**，
        // 再宽（`* 11`）就折成 4+1，最后一行孤零零一个看着像没排完。
        let cell_w = small * 10.0;
        let cell_h = metrics.row_height.value() * 1.8;
        let cells = items.into_iter().filter_map(|(saved, index)| {
            let rec = self.rec_at((saved, index))?;
            let name = rec.name.clone();
            let kind = rec.kind;
            let handler = cx.listener(
                move |this: &mut Shell,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    this.open_history_entry(saved, index, cx);
                    cx.notify();
                },
            );
            Some(
                div()
                    .w(px(cell_w))
                    .h(px(cell_h))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap / 2.0))
                    .px_2()
                    .rounded_md()
                    .bg(rgb(theme.color(Role::Surface)))
                    .border_1()
                    .border_color(rgb(theme.color(Role::Border)))
                    // 类型不靠文字说：一个色块，文件夹是强调色、文本是次一档。
                    .child(
                        div()
                            .flex_none()
                            .w(px(small * 0.7))
                            .h(px(small * 0.7))
                            .rounded_sm()
                            .bg(rgb(theme.color(match kind {
                                SessionKind::Folder => Role::Accent,
                                SessionKind::Text => Role::TextSecondary,
                            }))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextPrimary)))
                            .child(name),
                    )
                    .on_mouse_down(MouseButton::Left, handler)
                    .into_any_element(),
            )
        });

        // 网格最多两行高：再多就在这一块里滚（右侧出滚动条）。
        // 不许把上面两个大按钮顶上去——窗口一矮，被压掉的正好是按钮。
        let grid = div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(gap / 2.0))
            .children(cells);
        // **多留 1px**：卡片自带 1px 边框，而 `cell_h` 是"行高 × 1.8"（小数）。
        // 两行加起来正好等于上限时，亚像素一进位内容就比可视区高那么一丁点，
        // 滚动容器把最后一行**底边框**切掉——表现是"窗口不高时下框线缺一截，
        // 高度涨过某个值才完整"（搭档 2026-11-22 的描述）。
        // 1px 的余量不影响任何排版（还是两行），只是不把边框切在像素缝里。
        let max_h = cell_h * RECENT_ROWS + gap / 2.0 * (RECENT_ROWS - 1.0) + 1.0;
        crate::scroll::repaint_once(&self.session_chrome.recent.geom_settled, cx);
        // 滚动容器只有一个直接子项（内层网格），所以 `count` 传 1：
        // `measured_content_h` 量的是"末项底 − 首项顶"，一项时就是它自己的高。
        let content_h = crate::scroll::measured_content_h(&self.session_chrome.recent.scroll, 1);
        // **可视高度按内容给死**（上限两行）：`max_h` + `overflow` 让高度由 flex 算，
        // 窗口矮一点它就被压、窗口高一丁点又够——"下框线时有时无"就是这么来的。
        // 高度一旦确定，边框就不会被切在像素缝里。
        let view_h = if content_h > 0.0 {
            content_h.min(max_h)
        } else {
            // 首帧还没量到内容：按两行给，下一帧 `repaint_once` 就会量准。
            max_h
        };
        let bar = crate::scroll::v_scroll_bar(
            &self.session_chrome.recent.scroll,
            content_h,
            theme,
            small,
            &self.session_chrome.recent.bar_drag,
            cx.entity().entity_id(),
        );

        div()
            .w_full()
            .flex()
            .flex_col()
            // 与两个大按钮的间距 = **半个按钮高**（搭档定的）：再远就成"另起一块"，
            // 再近会跟按钮粘成一坨、看不出是两组东西。
            // 减掉半个 gap：外层容器还有 `gap/2` 的间距，不减的话实测落成 0.63 个按钮高。
            .mt(px(btn_h * 0.5 - gap / 2.0))
            .gap(px(gap / 2.0))
            .px(px(pad * 2.5))
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(self.i18n.t(keys::HOME_RECENT).to_string()),
            )
            // **外一层是"内容 + 滚动条"的一行**：`flex_1` 给滚动容器，
            // 滚动条是它右边的兄弟。内层也写 `w_full` 的话，滚动条会被顶到容器右缘
            // **之外**（可视区外），表现就是"条不见了 / 卡片溢出到框外"。
            // 表格那边一直用的是这个排法。
            .child(
                div()
                    // **不许被压扁**：窗口一矮，这一块作为 flex 项会被挤压，
                    // 滚动容器的可视高度就小于两行 → 第二行整排被切（"高度涨一点反而
                    // 不够、再涨又够"就是挤压量在变）。它自己已经有 `max_h` 上限，
                    // 再收缩只会把卡片切一刀。
                    .flex_shrink_0()
                    .w_full()
                    .flex()
                    .flex_row()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_row()
                            .h(px(view_h))
                            // `id` 不是装饰：`overflow_y_scroll` / `track_scroll` 都在
                            // `StatefulInteractiveElement` 上，没有 id 就只是个普通 div。
                            .id("home-recent")
                            .overflow_y_scroll()
                            .track_scroll(&self.session_chrome.recent.scroll)
                            .child(grid),
                    )
                    .children(bar),
            )
            .into_any_element()
    }

    /// 最近会话的名字（与右下网格同一个排序：最后使用时间倒序）。
    ///
    /// 给 dump 用：网格是"画出来的"，判据只能靠像素；而"该有哪几条"要能断言，
    /// 所以这里把**同一份计算结果**报出去，两边不会各说各的。
    pub(crate) fn recent_names(&self) -> Vec<String> {
        // 与界面用**同一条判据**（`recent_items`）：两处各写一遍，
        // 判据就会在"界面只显示 3 条、dump 报 5 条"这种地方对不上。
        self.recent_items()
            .into_iter()
            .filter_map(|s| self.rec_at(s).map(|r| r.name.clone()))
            .collect()
    }

    /// 「最近会话」的名单：`(是否用户保存, 下标)`；纯模型口径在 `HomeView::recent_items`。
    fn recent_items(&self) -> Vec<(bool, usize)> {
        let by_days = self.config.effective().ui.recent_mode == "days";
        let now = pc_platform::clock::unix_now();
        let tz = pc_platform::clock::utc_offset_secs();
        self.session.view()
            .recent_items(self.session.catalog().saved(), self.session.catalog().auto(), by_days, now, tz)
    }

    /// 按 `(是否用户保存, 下标)` 取一条历史记录。
    fn rec_at(&self, sel: (bool, usize)) -> Option<&pc_core::session_store::SessionRecord> {
        view::record_at(self.session.catalog().saved(), self.session.catalog().auto(), sel)
    }

}


impl Shell {
    /// 会话树面板显示与否。**纯界面状态**，所以放在这里而不是 `pc-core`。
    ///
    /// S18 会把它挪进 `state.json`（"上次的样子"归程序记性），
    /// 现在先留在内存：重启回到"显示"是合理的默认。
    /// 这条命令**此刻**能不能用（携带外部算好的现场：菜单渲染要有 `cx` 才能读文本视图）。
    ///
    /// 与 `CommandState` 是两件事：`Planned` 是"功能还没做"，这里是"做了、但当前状态用不上"。
    pub(crate) fn command_usable_ctx(
        &self,
        id: pc_core::command::CommandId,
        ctx: pc_core::command::CommandContext,
    ) -> bool {
        use pc_core::command::CommandId;
        // 先过"现场"这一层：方向不对 / 没有选中 → 不可用。
        if !id.available_in(ctx) {
            return false;
        }
        match id {
            // 会话页 → 回树视图总能回；树视图 → 要切到"最后一个会话"，得先有一个。
            CommandId::ToggleSessionTree => {
                self.showing_compare() || !self.session.stack().is_empty()
            }
            // 工具栏只存在于比较页：主页时没有可藏的东西，置灰比"点了没反应"好。
            CommandId::ToggleToolbar => self.showing_compare(),
            _ => true,
        }
    }

    /// 不带 `cx` 的基础口径（文件夹工具栏 / 右键菜单用；它们没有文本页命令）。
    /// 文本页的撤销/重做/复制方向现场请走 `command_usable_ctx` + `menu_command_context(cx)`。
    pub(crate) fn command_usable(&self, id: pc_core::command::CommandId) -> bool {
        self.command_usable_ctx(id, self.command_context())
    }

    /// 主菜单里每条命令"此刻能不能按"。
    ///
    /// 与 `CommandState` 分开：`state` 是"功能写了没有"（静态，随代码变），
    /// 这里是"现在这一步能不能按"（随选中行所在侧变）。两种"不可用"界面表现不同，
    /// 判据也要分开断言。
    pub(crate) fn dump_menu_usable(&self) -> serde_json::Value {
        let mut m = serde_json::Map::new();
        for (_, items) in self.commands.menu_groups(self.menu_page()) {
            for row in items {
                m.insert(
                    row.id.key().to_string(),
                    serde_json::json!(self.command_usable(row.id)),
                );
            }
        }
        serde_json::Value::Object(m)
    }

    /// 「视图 → 会话树」：在**树视图**与**最后一个会话页**之间切换（旧栈口径）。
    ///
    /// 它**不是**"把左边那列收起来"：树视图 = 左树 + 右详情，会话页 = 满屏表格，
    /// 这是两套视图。只收左列会让右侧变成没有导航的孤岛——那正是新栈原来
    /// "收起来也没啥用"的原因（搭档 2026-11-04 定）。
    ///
    /// 两个方向都不重扫：切到会话页走 `activate_session`（只设活动会话）。
    pub(crate) fn toggle_session_tree(&mut self, cx: &mut Context<Self>) {
        if self.showing_compare() {
            // 会话页 → 回树视图。`back_home` 是同一个出口（工具栏「主页」也走它）。
            self.back_home();
            cx.notify();
            return;
        }
        // 树视图 → 最后一个会话。一条会话都没有就切不过去（菜单里已置灰，
        // 快捷键与命令面板也会走到这里，所以在逻辑层再兜一次）。
        if let Some(id) = self.session.stack().last().map(|e| e.id) {
            self.activate_session(id, cx);
        }
        cx.notify();
    }

    /// 「视图 → 工具栏」：按会话记住显隐（P6）。
    ///
    /// 三条边界：
    /// - 只影响**当前这条会话**：别的标签各自记各自的，切过去看到的是它自己的状态；
    /// - 藏起来是整行不画（`render` 里判），地址栏跟着上移，不留空白；
    /// - 写回历史记录：下次从会话树里打开同一条，还是藏着的（`state.json` 退出时落盘）。
    pub(crate) fn toggle_toolbar(&mut self, cx: &mut Context<Self>) {
        // 先把要用的值取出来再动 `store`：`active_doc_mut` 借着 `self`，
        // 同一个作用域里再借 `self.session.catalog()` 会冲突。
        let Some((hidden, kind, left, right)) = self.active_doc_mut().map(|doc| {
            doc.set_toolbar_hidden(!doc.toolbar_hidden());
            (
                doc.toolbar_hidden(),
                doc.kind(),
                doc.path0().clone(),
                doc.path1().clone(),
            )
        }) else {
            return;
        };
        let sk = if kind == pc_core::command::ModuleKind::Text {
            pc_core::SessionKind::Text
        } else {
            pc_core::SessionKind::Folder
        };
        self.session.set_toolbar_hidden(sk, &left, &right, hidden);
        cx.notify();
    }
}
