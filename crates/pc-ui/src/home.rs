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
use pc_core::session_store::{time_group, SessionKind};
use pc_core::lang::keys;
use pc_core::{FontRole, Role};

use crate::{session_tree, Metrics, Shell, Theme};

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
        let tree_w = self.tree_width;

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
        let selected = self.tree_cursor.and_then(|i| {
            session_tree::rows(self).get(i).and_then(|r| {
                r.entry.map(|(saved, index)| (saved, index, r.label.clone()))
            })
        });
        let has_session = selected.is_some();
        let target = selected.as_ref().map(|(s, i, _)| (*s, *i));
        let (name, left, right) = match selected {
            Some((saved, index, label)) => {
                let rec = if saved {
                    self.store.saved().get(index)
                } else {
                    self.store.auto().get(index)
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
    /// 两个按钮走 `run_command`：现在这两条命令还是 `Planned`（点了给说明），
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
                    this.run_command(id, cx);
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
        let max_h = cell_h * RECENT_ROWS + gap / 2.0 * (RECENT_ROWS - 1.0);
        crate::scroll::repaint_once(&self.recent_geom_settled, cx);
        // 滚动容器只有一个直接子项（内层网格），所以 `count` 传 1：
        // `measured_content_h` 量的是"末项底 − 首项顶"，一项时就是它自己的高。
        let content_h = crate::scroll::measured_content_h(&self.recent_scroll, 1);
        let bar = crate::scroll::v_scroll_bar(
            &self.recent_scroll,
            content_h,
            theme,
            small,
            &self.recent_bar_drag,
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
            .child(
                div()
                    // `id` 不是装饰：`overflow_y_scroll` / `track_scroll` 都在
                    // `StatefulInteractiveElement` 上，没有 id 就只是个普通 div。
                    .id("home-recent")
                    .w_full()
                    .flex()
                    .flex_row()
                    .max_h(px(max_h))
                    .overflow_y_scroll()
                    .track_scroll(&self.recent_scroll)
                    .child(grid)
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

    /// 「最近会话」的名单：`(是否用户保存, 下标)`。**界面与 dump 共用这一份**。
    ///
    /// 两种取法二选一（选项「常用」页里选），不是两个都限：
    /// - `count`：最多 `RECENT_MAX` 个，不限时间；
    /// - `days`：只看今天和昨天（按本地自然日算，不是"48 小时"——凌晨开应用时，
    ///   用户心里的"昨天"是日历翻页）。**两类会话都按这个窗过滤**：
    ///   这里回答的是"最近用过什么"，不是"我收藏了什么"，收藏那件事由左边的树负责。
    ///
    /// 排序**只有一条**：按 `last_used()`（最后使用时间）倒序，两类一视同仁。
    ///
    /// 这里曾经有过一条"用户保存的排前面"的规则——那是为了绕开"保存时间冒充使用时间"
    /// 的 bug。`last_used_at` 独立出来之后就不需要了：谁最近用过谁在前面，
    /// 常用会话自然会浮上来，不需要额外的身份特权（2026-11-09 搭档要求按方案一重做）。
    fn recent_items(&self) -> Vec<(bool, usize)> {
        let by_days = self.config.effective().ui.recent_mode == "days";
        let now = pc_platform::clock::unix_now();
        let tz = pc_platform::clock::utc_offset_secs();
        let mut items: Vec<(bool, usize)> = (0..self.store.saved().len())
            .map(|i| (true, i))
            .chain((0..self.store.auto().len()).map(|i| (false, i)))
            .filter(|s| {
                if !by_days {
                    return self.rec_at(*s).is_some();
                }
                self.rec_at(*s)
                    .map(|r| time_group(r.last_used(), now, tz) <= RECENT_MAX_DAY_GROUP)
                    .unwrap_or(false)
            })
            .collect();
        items.sort_by(|a, b| {
            let ta = self.rec_at(*a).map(|r| r.last_used()).unwrap_or(0);
            let tb = self.rec_at(*b).map(|r| r.last_used()).unwrap_or(0);
            tb.cmp(&ta)
        });
        if !by_days {
            items.truncate(RECENT_MAX);
        }
        items
    }

    /// 按 `(是否用户保存, 下标)` 取一条历史记录。
    fn rec_at(
        &self,
        (saved, index): (bool, usize),
    ) -> Option<&pc_core::session_store::SessionRecord> {
        if saved {
            self.store.saved().get(index)
        } else {
            self.store.auto().get(index)
        }
    }

    // ---------- 底：状态栏 ----------

    /// 状态栏：左"就绪"、中"会话数"、右版本。
    ///
    /// 规划里还有"选择情况（选了 1 个文件，37 KB）"与"磁盘可用空间"两格，
    /// 它们要选区的量与 `GetDiskFreeSpaceEx` 两个能力，S22 之后再补。
    /// 现在放三格而不是空着：位置定下来，将来只是往里填。
    pub(crate) fn status_bar(
        &self,
        theme: Theme,
        metrics: Metrics,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let small = theme.font_size(FontRole::Small);
        // 「已激活会话数」= 现在开着的会话（标签），不是历史记录条数。
        let open_sessions = self.docs.len();
        let h = metrics.row_height.value();
        let gap = metrics.gap.value();

        // 三段口径（`04-界面与交互设计.md` §1 的示意图）：
        //   左 = 我在哪 ｜ 中 = 计数 ｜ 右 = 磁盘与位置
        //
        // 左格**按页面分两种内容**（搭档 2026-11-04 定）：
        //   主页   = `Plain Compare v0.1.0 - 主页就绪`
        //   会话页 = 会话名称（**不带程序名与版本号**，那两样归主页；这格留给业务）
        // 原来左格写的是"未选择"，而主页根本没有"选择"这回事——那句话是从文件列表
        // 那一档提前搬过来的，放在主页上等于没回答"我在哪"。
        let active = self.active_doc();
        // **看的是"现在画的是哪一页"，不是 `page`**：`page` 只有 Home / SelfTest，
        // 比较页的 `page` 也是 Home（主页与会话页靠 `showing_compare()` 分家）。
        // 写成 `page == Home` 会让会话页也显示"程序名 + 版本 + 主页就绪"。
        let on_home = !self.showing_compare();
        // 右格（只有比较页有）：`左侧磁盘可用空间 D: 399 GB`。
        //
        // 主页不再显示磁盘：主页没有"正在操作哪个盘"这回事，那串容量对用户没有指导意义
        // （搭档 2026-11-08 定）。取不到盘符（相对路径、网络路径）时整段不显示——
        // 显示一个错的容量比不显示更糟。
        let mut right = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(gap / 2.0))
            .text_size(px(small))
            .text_color(rgb(theme.color(Role::TextSecondary)));
        if !on_home {
            // 盘跟着**选择侧**走：选中右侧就是右盘（搭档 2026-11-08 补）。
            // 没选中时退到左侧——与中间那句"未选择"同一时刻出现，不给错位的信息。
            let side_left = self.action_side().map(|s| s.is_left()).unwrap_or(true);
            let root = active.and_then(|d| {
                let path = if side_left { &d.left } else { &d.right };
                pc_platform::disk::root_of(path)
            });
            if let Some(root) = root {
                let free = pc_platform::disk::free_space_label(&root);
                let label = if side_left {
                    keys::STATUS_DISK_LEFT
                } else {
                    keys::STATUS_DISK_RIGHT
                };
                right = right
                    .child(div().child(self.i18n.t(label).to_string()))
                    .child(
                        div()
                            .text_color(rgb(theme.color(Role::TextPrimary)))
                            // `root_of` 给的是 `D://`；状态栏里写 `D:` 就够，
                            // 反斜杠看着像路径，会让人以为后面还要接什么。
                            .child(root.trim_end_matches(['\\', '/']).to_string()),
                    );
                if let Some(free) = free {
                    right = right.child(
                        div()
                            .text_color(rgb(theme.color(Role::TextPrimary)))
                            .child(free),
                    );
                }
            }
        }

        // 中格（只有比较页有）：`已选择左侧文件 2 个，大小 1.5 GB`。
        //
        // 侧别读「本侧」（选中行所在侧），所以选右边时这行自己会变成"右侧"；
        // 字节与件数都是**只算文件、只算选中那一侧**（`CompareDoc::sel_summary`），
        // 且按选中世代缓存——状态栏每帧都读，不能每帧扫十万行。
        let sel_cell = {
            let (files, bytes) = active.map(|d| d.sel_summary()).unwrap_or((0, 0));
            let mut cell = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(gap / 2.0))
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextSecondary)));
            match self.action_side() {
                None => {
                    cell = cell.child(self.i18n.t(keys::STATUS_NO_SELECTION).to_string());
                }
                Some(side) => {
                    let label = if side.is_left() {
                        keys::STATUS_SEL_LEFT
                    } else {
                        keys::STATUS_SEL_RIGHT
                    };
                    cell = cell
                        .child(div().child(self.i18n.t(label).to_string()))
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(files.to_string()),
                        )
                        .child(div().child(self.i18n.t(keys::STATUS_SEL_FILES).to_string()))
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(pc_core::bytes::human(bytes)),
                        );
                }
            }
            cell
        };
        // 版本号从右边搬到左边（搭档定的：`Plain Compare v0.1.0 就绪` 一整句），
        // 右边只留"磁盘与位置"——同一句话里的东西分两头，读起来要来回找。

        // 中段的内容先单独算出来：主页放中间，比较页要它**顶到最左**（计数那格）。
        let page_status = {
                // 中段：有活动会话就报命中计数（04-§13.1），否则报会话数。
                // 计数在 `refresh_rows` 时就算好了，这里只负责画——
                // 每帧遍历十万个节点，滚动会直接卡。
                let counts = active.map(|d| d.counts);
                let mut mid = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(metrics.gap.value() / 2.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)));
                if self.project_busy {
                    // 树建好了，正在灌进视图：**这是"已经在长"的状态**，
                    // 所以报的是"已填充多少行"，而不是"还要多久"。
                    let n = self.active_doc().map(|d| d.rows.len()).unwrap_or(0);
                    mid = mid
                        .child(self.i18n.t(keys::STATUS_FILLING).to_string())
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(n.to_string()),
                        )
                        .child(self.i18n.t(keys::STATUS_ITEMS).to_string());
                } else if self.scan_busy {
                    // 「正在扫描第 94 / 300 个目录 · 544 / 1310 个条目」：
                    // 开跑前预扫过，所以**两个数都有分母**。早先只报"已经处理了多少"，
                    // 数字一直涨、看不到头（2026-11-06 搭档实报）。
                    let cancel = cx.listener(
                        |this: &mut Shell,
                         _ev: &MouseDownEvent,
                         _w: &mut Window,
                         cx: &mut Context<Shell>| {
                            this.cancel_scan(cx);
                        },
                    );
                    // 只报条目（搭档 2026-11-06 定）：目录数是内部细节，
                    // 两行数字并排反而看不清"还剩多少"。
                    let entries = if self.scan_total_files > 0 {
                        format!(
                            "{} / {} {}",
                            self.scan_files,
                            self.scan_total_files,
                            self.i18n.t(keys::SCAN_FILES_UNIT)
                        )
                    } else {
                        format!(
                            "{} {}",
                            self.scan_files,
                            self.i18n.t(keys::SCAN_FILES_UNIT)
                        )
                    };
                    mid = mid
                        .child(self.i18n.t(keys::STATUS_SCANNING).to_string())
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(entries),
                        )
                        .child(
                            div()
                                .flex_none()
                                .px(px(metrics.gap.value() / 2.0))
                                .rounded(px(3.0))
                                .border_1()
                                .border_color(rgb(theme.color(Role::Divider)))
                                .text_color(rgb(theme.color(Role::Accent)))
                                .on_mouse_down(MouseButton::Left, cancel)
                                .child(self.i18n.t(keys::STATUS_CANCEL_SCAN).to_string()),
                        );
                } else if self.verify_busy {
                    // 后台逐行校验：数字走的是"已验 / 要验"，不是扫描。
                    // 有它用户才知道那些画淡的 `=` 什么时候会变成定论。
                    let pct = if self.verify_total > 0 {
                        self.verify_done * 100 / self.verify_total
                    } else {
                        0
                    };
                    mid = mid
                        .child(self.i18n.t(keys::SCAN_VERIFYING).to_string())
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(format!(
                                    "{}%（{} / {} {}）",
                                    pct,
                                    self.verify_done,
                                    self.verify_total,
                                    self.i18n.t(keys::SCAN_FILES_UNIT)
                                )),
                        );
                } else if let Some(c) = counts.filter(|_| self.showing_compare()) {
                    let num = |n: usize| {
                        div()
                            .text_color(rgb(theme.color(Role::TextPrimary)))
                            .child(n.to_string())
                    };
                    let label = |k: &'static str| div().child(self.i18n.t(k).to_string());
                    let sep = || {
                        div()
                            .text_color(rgb(theme.color(Role::TextDisabled)))
                            .child("｜")
                    };
                    mid = mid
                        .child(label(keys::STATUS_TOTAL))
                        .child(num(c.total))
                        .child(label(keys::STATUS_ITEMS))
                        .child(sep())
                        .child(label(keys::STATUS_SAME))
                        .child(num(c.same))
                        .child(sep())
                        .child(label(keys::STATUS_DIFF))
                        .child(num(c.diff))
                        .child(sep())
                        .child(label(keys::STATUS_UNIQUE))
                        .child(num(c.left_only + c.right_only))
                        .child(div().child("("))
                        .child(label(keys::STATUS_LEFT))
                        .child(num(c.left_only))
                        .child(div().child("/"))
                        .child(label(keys::STATUS_RIGHT))
                        .child(num(c.right_only))
                        .child(div().child(")"))
                        .child(sep())
                        .child(label(keys::STATUS_SPECIAL))
                        .child(num(c.special));
                    // 「已排除 N 项」：**只在真的排掉东西时出现**。
                    //
                    // 为什么必须有：用户填了排除规则，界面什么都不说的话，
                    // "规则没命中"（写错模式）和"过滤器没接上"看起来一模一样——
                    // 2026-11-04 就是这么来回折腾了两轮。有一个数在那儿，
                    // 填错的人立刻会想"为什么是 0"。
                    let skipped = self
                        .active_doc()
                        .map(|d| d.skipped_files + d.skipped_dirs)
                        .unwrap_or(0);
                    if skipped > 0 {
                        mid = mid
                            .child(sep())
                            .child(label(keys::STATUS_EXCLUDED))
                            .child(num(skipped))
                            .child(label(keys::STATUS_ITEMS));
                    }
                } else {
                    // 主页：`已激活会话数：3`。冒号跟着标签走（换语序时不散架）。
                    mid = mid
                        .child(self.i18n.t(keys::STATUS_ACTIVE_SESSIONS).to_string())
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(open_sessions.to_string()),
                        );
                }
                mid
            };

        // 左格（只有主页用）：`Plain Compare v0.1.0 - 主页就绪` 一整句。
        let left = 
                // 左格。主页一条读下来是"程序名 版本 - 状态"；
                // 会话页只有会话名（程序名与版本号归主页，比较页那格留给业务信息）。
                if on_home {
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(metrics.gap.value() / 2.0))
                        .text_size(px(small))
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(self.i18n.t(keys::APP_TITLE).to_string()),
                        )
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextDisabled)))
                                .child(format!("v{}", env!("CARGO_PKG_VERSION"))),
                        )
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextDisabled)))
                                .child("-"),
                        )
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextSecondary)))
                                .child(self.i18n.t(keys::STATUS_READY).to_string()),
                        )
                        .into_any_element()
                } else {
                    // 比较页不走这条链（见链尾的分叉）：它的左格是"命中计数"。
                    // 这里返回空，只为让类型对得上——**不参与布局**也做不到，
                    // 所以装配那段比较页根本不把 `left` 加进去。
                    div().into_any_element()
                };

        let bar = div()
            .w_full()
            .h(px(h))
            // 固定高度：别被上面那块 `flex_1` 分走尺寸。
            .flex_shrink_0()
            // 顶上一条分隔线跟着状态栏走：它俩是一个整体，
            // 分成两个绝对定位的元素迟早会错开。
            .border_t_1()
            .border_color(rgb(theme.color(Role::Divider)))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px(px(metrics.gap.value()))
            .bg(rgb(theme.color(Role::SurfaceAlt)))


            ;
        // 两页的格子不一样，所以**链尾分叉**，而不是靠空 div 占位：
        // 空 div 也是一个 flex 项，`justify_between` 照样给它分间距，
        // 结果计数被推到三分之一处（实测）。
        //
        //   主页   = 左：程序名 + 版本 + 就绪 ｜ 中：已激活会话数 ｜（右格不画）
        //   比较页 = 左：命中计数            ｜ 中：选择情况      ｜ 右：磁盘
        let bar = if on_home {
            bar.child(left).child(page_status).child(div())
        } else {
            // 比较页：**计数与选择情况连成一组贴在左边**，中间一根竖线隔开，
            // 磁盘单独贴右。两者之间塞一个 `flex_1` 撑开——不用 `justify_between`
            // 三等分（那样选择情况会飘到中间，与计数之间的对应关系就断了）。
            //
            // 也不再放空占位：空 `div` 一样是 flex 项，照样分到间距（实测把计数推到 1/3）。
            let group = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(gap / 2.0))
                .child(page_status)
                .child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextDisabled)))
                        .child("｜"),
                )
                .child(sel_cell);
            bar.child(group).child(div().flex_1()).child(right)
        };
        bar.into_any_element()
    }

    /// 会话页的结构快照，供 `--dump-state` 断言。
    ///
    /// **结构也要能断言**：G-7 要求每个视图都有 `DumpState`。
    /// 否则"树里到底有几行、哪一行收起着"只能靠截图猜。
    pub(crate) fn dump_home(&self) -> serde_json::Value {
        let rows: Vec<serde_json::Value> = session_tree::rows(self)
            .into_iter()
            .map(|r| {
                serde_json::json!({
                    "id": r.id,
                    "depth": r.depth,
                    "expanded": r.expanded,
                    "command": r.command.map(|c| c.key()),
                    // 条目行没有 id，身份用 (哪份列表, 第几条) 表达——脚本据此断言分组。
                    "entry": r.entry.map(|(saved, i)| serde_json::json!({
                        "list": if saved { "saved" } else { "auto" },
                        "index": i,
                    })),
                    "label": r.label,
                })
            })
            .collect();
        serde_json::json!({
            // 现在没有"树显隐"这个状态了：树视图与会话页是两套视图，
            // 判据读这个就知道此刻在哪一边。
            "tree_view": !self.showing_compare(),
            "tree_width": self.metrics.tree_width.value(),
            "tree": {
                "rows": rows,
                // 光标按**下标**记（条目行没有静态 id），另外把该行的 id 一并给出便于断言。
                "cursor": self.tree_cursor,
                "selected": self
                    .tree_cursor
                    .and_then(|i| session_tree::rows(self).get(i).map(|r| r.id)),
            },
            "tabs": self.sessions.len(),
            "status": { "sessions": self.sessions.len() },
        })
    }
}

impl Shell {
    /// 会话树面板显示与否。**纯界面状态**，所以放在这里而不是 `pc-core`。
    ///
    /// S18 会把它挪进 `state.json`（"上次的样子"归程序记性），
    /// 现在先留在内存：重启回到"显示"是合理的默认。
    /// 这条命令**此刻**能不能用。
    ///
    /// 与 `CommandState` 是两件事：`Planned` 是"功能还没做"，这里是"做了、但当前状态用不上"。
    /// 现在只有一条落在这一层——会话树收起等于"切到最后一个会话"，
    /// 一个会话都没有的时候切不过去，菜单项应当置灰。
    pub(crate) fn command_usable(&self, id: pc_core::command::CommandId) -> bool {
        use pc_core::command::CommandId;
        // 先过"现场"这一层：方向不对 / 没有选中 → 不可用。
        //
        // 与 `CommandState::Planned` **不是一回事**（见 `CommandContext` 的说明）：
        // 没实现的照常可点，点了说清"还没做"；现场不满足的置灰且不响应。
        if !id.available_in(self.command_context()) {
            return false;
        }
        match id {
            // 会话页 → 回树视图总能回；树视图 → 要切到"最后一个会话"，得先有一个。
            CommandId::ToggleSessionTree => {
                self.showing_compare() || !self.sessions.stack().is_empty()
            }
            // 工具栏只存在于比较页：主页时没有可藏的东西，置灰比"点了没反应"好。
            CommandId::ToggleToolbar => self.showing_compare(),
            _ => true,
        }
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
        if let Some(id) = self.sessions.stack().last().map(|e| e.id) {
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
        // 同一个作用域里再借 `self.store` 会冲突。
        let Some((hidden, kind, left, right)) = self.active_doc_mut().map(|doc| {
            doc.toolbar_hidden = !doc.toolbar_hidden;
            (
                doc.toolbar_hidden,
                doc.kind,
                doc.left.clone(),
                doc.right.clone(),
            )
        }) else {
            return;
        };
        let sk = if kind == pc_core::command::ModuleKind::Text {
            pc_core::SessionKind::Text
        } else {
            pc_core::SessionKind::Folder
        };
        self.store.set_toolbar_hidden(sk, &left, &right, hidden);
        cx.notify();
    }
}
