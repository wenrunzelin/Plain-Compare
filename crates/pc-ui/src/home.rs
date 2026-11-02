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
/// 5 个 = 一排就够。这条清单回答的是"我刚才在比哪几个"，不是"我的历史"——
/// 时间一长就不叫最近了，要找更早的去左边的树（那块本来就是干这个的）。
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

        let tree_visible = self.session_tree_visible;
        // 用户拖过的宽度，不是默认值。
        let tree_w = self.tree_width;

        let main_row = div()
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
            .children(tree_visible.then(|| {
                // 树的占位 = 树宽 + 抓手 + 1px 分隔线：那些都是真实占位的兄弟元素，
                // 少算哪一段，正文就会被推到树下面去。
                div().flex_none().w(px(
                    tree_w + session_tree::TREE_SPLITTER_W + 1.0,
                ))
            }))
            // 会话树可折叠：隐藏时整块不渲染（不是画成 0 宽），
            // 这样右边内容区就是"从窗口左边开始"，不会留一条看不见的挡板。
            .children(session_tree::panel(self, theme, metrics, cx))
            .child(self.content_column(theme, metrics, cx));

        div()
            .flex_1()
            .w_full()
            .flex()
            .flex_col()
            .child(main_row)
            .child(self.status_bar(theme, metrics))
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
    /// 与树上"按时间分组"不一样：这里只回答"刚才在比哪几个"，按最后使用时间倒序取前 8。
    /// 自动保存那条的 `created_at` 就是最后使用时间（同路径对就地更新），
    /// 用户保存那条是"存下来的时间"——两种时间混排会让刚存的排到最前面，
    /// 但那是用户自己刚做的动作，排前面没错。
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

        // 两种取法**二选一**（「常用」页里选），不是两个都限：
        // - `count`：最多 5 个，不限时间；
        // - `days`：只看今天和昨天（按本地自然日算，不是"48 小时"——凌晨开应用时，
        //   用户心里的"昨天"是日历翻页）。
        // 两个都限会出"昨天刚比过、名单里却没有"（昨天超过 5 条），用户看不出规律。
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
                    .map(|r| time_group(r.created_at, now, tz) <= RECENT_MAX_DAY_GROUP)
                    .unwrap_or(false)
            })
            .collect();
        items.sort_by(|a, b| {
            let ta = self.rec_at(*a).map(|r| r.created_at).unwrap_or(0);
            let tb = self.rec_at(*b).map(|r| r.created_at).unwrap_or(0);
            tb.cmp(&ta)
        });
        if !by_days {
            items.truncate(RECENT_MAX);
        }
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
        // 与界面用**同一条判据**（`recent_mode`）：两处各写一遍，
        // 判据就会在"界面只显示 3 条、dump 报 5 条"这种地方对不上。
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
                    .map(|r| time_group(r.created_at, now, tz) <= RECENT_MAX_DAY_GROUP)
                    .unwrap_or(false)
            })
            .collect();
        items.sort_by(|a, b| {
            let ta = self.rec_at(*a).map(|r| r.created_at).unwrap_or(0);
            let tb = self.rec_at(*b).map(|r| r.created_at).unwrap_or(0);
            tb.cmp(&ta)
        });
        // 条数上限只在 `count` 模式下生效；`days` 模式按日期过滤，不再另外截断。
        if !by_days {
            items.truncate(RECENT_MAX);
        }
        items
            .into_iter()
            .filter_map(|s| self.rec_at(s).map(|r| r.name.clone()))
            .collect()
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
    pub(crate) fn status_bar(&self, theme: Theme, metrics: Metrics) -> AnyElement {
        let small = theme.font_size(FontRole::Small);
        let sessions = self.sessions.len();
        let h = metrics.row_height.value();
        let gap = metrics.gap.value();

        // 三段口径（`04-界面与交互设计.md` §1 的示意图）：
        //   左 = 选择情况 ｜ 中 = 计数 ｜ 右 = 磁盘与位置
        // 现在还没有文件列表，所以"选择情况"只有一种取值：未选择；主页上就是"就绪"。
        let active = self.active_doc();
        let (left_text, left_color) = match active {
            Some(_) => (
                self.i18n.t(keys::STATUS_NO_SELECTION).to_string(),
                Role::TextSecondary,
            ),
            None => (
                self.i18n.t(keys::STATUS_READY).to_string(),
                Role::TextSecondary,
            ),
        };
        // 磁盘与位置：活动会话左侧路径所在的盘。取不到（相对路径、网络路径）就不显示，
        // 显示一个错的容量比不显示更糟。
        let disk = active
            .and_then(|d| pc_platform::disk::root_of(&d.left))
            .map(|root| {
                let free = pc_platform::disk::free_space_label(&root);
                (root, free)
            });

        let mut right = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(gap / 2.0))
            .text_size(px(small))
            .text_color(rgb(theme.color(Role::TextSecondary)));
        if let Some((root, free)) = disk {
            right = right.child(
                div()
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(root),
            );
            if let Some(free) = free {
                // 数字与单位是数据，后面的"可用"才是文案——分开渲染（文案里不放变量）。
                right = right
                    .child(div().child(free))
                    .child(div().child(self.i18n.t(keys::STATUS_AVAILABLE).to_string()));
            }
        }
        // 版本号从右边搬到左边（搭档定的：`Plain Compare v0.1.0 就绪` 一整句），
        // 右边只留"磁盘与位置"——同一句话里的东西分两头，读起来要来回找。

        div()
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
            .child(
                // 左格 = `Plain Compare` + 版本 + 状态，一条读下来。
                // 程序名走语言键（`app.title`），版本是数据不是文案，状态才是那一格要答的事。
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
                    .child(div().text_color(rgb(theme.color(left_color))).child(left_text)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(metrics.gap.value()))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    // 数字与标签分开渲染：句子里不放变量（`docs/CONVENTIONS.md` · 文案）。
                    .child(self.i18n.t(keys::STATUS_SESSIONS).to_string())
                    .child(
                        div()
                            .text_color(rgb(theme.color(Role::TextPrimary)))
                            .child(sessions.to_string()),
                    ),
            )
            .child(right)
            .into_any_element()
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
            "tree_visible": self.session_tree_visible,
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
    pub(crate) fn toggle_session_tree(&mut self) {
        self.session_tree_visible = !self.session_tree_visible;
    }
}
