//! **右键菜单浮层绘制**（自 `ctx_menu.rs` 拆出，E7）：一帧的菜单面板、分组分隔、子菜单与
//! 悬停高亮/延后绘制（`deferred`）。

use super::*;

impl Shell {
    /// 画右键菜单的浮层。`None` = 没开。
    pub(crate) fn ctx_menu_overlay(
        &self,
        theme: Theme,
        metrics: Metrics,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.chrome()?.ctx_menu?;
        let col = state.col;
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();
        let row_h = small * 1.55;
        let items = if let Some(flags) = state.text {
            text_entries(flags)
        } else {
            entries(self, state.side)
        };
        // 文本菜单按实际"文字 + 快捷键"宽度定卡片宽（英文/中文长句不裁）。
        let card_w = if state.text.is_some() {
            let widest = items
                .iter()
                .map(|e| {
                    let base = self.label_text(&e.label);
                    let mut w = text_width(&base, small);
                    if let Some(h) = &e.hint {
                        w += small + text_width(h, small);
                    }
                    w
                })
                .fold(0.0f32, f32::max);
            (widest + small * 2.5).max(small * 10.0)
        } else {
            small * 16.0
        };

        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .p_1()
            .w(px(card_w))
            .bg(rgb(theme.color(Role::SurfaceRaised)))
            .border_1()
            .border_color(rgb(theme.color(Role::Border)))
            .rounded_md()
            .text_size(px(small))
            .text_color(rgb(theme.color(Role::TextPrimary)));

        // 每一行的顶端位置**先整表算出来**，绘制与子面板定位共用。
        //
        // 早先这里是边画边累加的 `y_cursor`，而子面板另用 `sub_top` 记位置：
        // 结果是「最后一个带子项的父项」决定了面板位置，而面板内容与高亮却由
        // `ctx_sub` 决定——两者错开整整一行（2026-11-10 搭档截图：
        // 面板挂在「精确比较」那一行，画的却是「文本比较」的三个子项）。
        let tops = row_tops(&items, row_h);
        let mut sub_top = 0.0f32;

        for (index, entry) in items.iter().enumerate() {
            if entry.sep {
                card = card.child(
                    div()
                        .my(px(2.0))
                        .h(px(1.0))
                        .w_full()
                        .bg(rgb(theme.color(Role::Border))),
                );
            }
            let label = {
                let base = self.label_text(&entry.label);
                match &entry.hint {
                    Some(h) => format!("{base}  {h}"),
                    None => base,
                }
            };
            // 可用性在 `entries()` 里就定死了（dump 与画面读同一个值）。
            let usable = entry.usable;
            let label_color = if usable {
                Role::TextPrimary
            } else {
                Role::TextDisabled
            };
            // 行高**定死按字号算**（1.55 倍），不用 `py_1` 撑：
            // 20 行菜单按内边距撑出来会有 500 多像素，600 高的窗口里
            // 最后两项点不到（实测「资源管理器」那两项被窗口底边裁掉）。
            let base = |w: f32| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(gap * 2.0))
                    .px_2()
                    .h(px(row_h))
                    .w(px(w))
                    .rounded(px(3.0))
                    .text_color(rgb(theme.color(label_color)))
                    .child(label.clone())
            };
            let is_parent = !entry.children.is_empty();
            let open = self.chrome().and_then(|c| c.ctx_sub) == Some(index);
            // **只有当前打开的那一项**决定子面板的纵向位置。
            // 写成"任何可用的父项都记一笔"时，后一个父项会把前一个的位置盖掉。
            if is_parent && usable && open {
                sub_top = tops[index];
            }

            // 两条分支各自建行：`cx.listener` 返回的是 `impl Fn`，闭包是**不同类型**，
            // 先算出 listener 再统一挂上去编译不过（E0308）。
            let mut row = if !usable {
                base(card_w)
            } else {
                match entry.act {
                    Act::Cmd(cmd) => base(card_w).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(
                            move |this: &mut Shell,
                                  _ev: &MouseDownEvent,
                                  w: &mut Window,
                                  cx: &mut Context<Shell>| {
                                this.close_ctx_menu();
                                this.dispatch_in(cmd, w, cx);
                                cx.notify();
                            },
                        ),
                    ),
                    Act::Text(t) => base(card_w).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(
                            move |this: &mut Shell,
                                  _ev: &MouseDownEvent,
                                  w: &mut Window,
                                  cx: &mut Context<Shell>| {
                                this.close_ctx_menu();
                                this.text_menu_act(t, w, cx);
                                cx.notify();
                            },
                        ),
                    ),
                    Act::Reveal => base(card_w).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(
                            move |this: &mut Shell,
                                  _ev: &MouseDownEvent,
                                  _w: &mut Window,
                                  cx: &mut Context<Shell>| {
                                this.close_ctx_menu();
                                this.reveal_in_explorer(col, cx);
                                cx.notify();
                            },
                        ),
                    ),
                    Act::ShellMenu => base(card_w).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(
                            move |this: &mut Shell,
                                  _ev: &MouseDownEvent,
                                  _w: &mut Window,
                                  cx: &mut Context<Shell>| {
                                this.close_ctx_menu();
                                this.open_shell_menu(col, cx);
                                cx.notify();
                            },
                        ),
                    ),
                    Act::CopyName => base(card_w).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(
                            move |this: &mut Shell,
                                  _ev: &MouseDownEvent,
                                  _w: &mut Window,
                                  cx: &mut Context<Shell>| {
                                this.close_ctx_menu();
                                this.copy_ctx_name(col, cx);
                                cx.notify();
                            },
                        ),
                    ),
                    // 有子项的父项：**点一下展开 / 再点收起**（与菜单栏同一手感）。
                    // 为什么不"移上去就展开"：扫一眼菜单时面板会一路跟着闪，
                    // 想点下面那行时它总是先弹出来挡视线（菜单栏那边已经踩过）。
                    Act::ExpandOnly => base(card_w).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(
                            move |this: &mut Shell,
                                  _ev: &MouseDownEvent,
                                  _w: &mut Window,
                                  cx: &mut Context<Shell>| {
                                if let Some(ch) = this.chrome_mut() {
                                    ch.ctx_sub = if ch.ctx_sub == Some(index) {
                                        None
                                    } else {
                                        Some(index)
                                    };
                                }
                                // 必须掐断冒泡：这一行是挡板的子元素，冒到挡板就是
                                // "点别处 → 关整个菜单"，刚展开的面板立刻又被关掉。
                                cx.stop_propagation();
                                cx.notify();
                            },
                        ),
                    ),
                    // 这些只会出现在子面板里；主面板分支留着是为了穷尽匹配。
                    Act::PickFolderLeft
                    | Act::PairFolderRight
                    | Act::TextHere
                    | Act::PickTextLeft
                    | Act::PairTextWith
                    | Act::ExactHere
                    | Act::PickExactFirst
                    | Act::PairExact
                    | Act::CopyName => base(card_w),                }
            };
            if entry.arrow || is_parent {
                row = row.child(
                    div()
                        .text_color(rgb(theme.color(Role::TextSecondary)))
                        .child("\u{203a}"),
                );
                if open {
                    row = row.bg(rgb(theme.color(Role::Hover)));
                }
            }
            // 鼠标掠过即可用项要有高亮（禁用项不高亮）：与文本页右键菜单、
            // 菜单栏下拉同一手感；之前只有"已展开的子菜单父项"有静态底色，
            // 普通项悬停毫无反馈（搭档截图实报）。
            if usable {
                row = row.hover(|d| d.bg(rgb(theme.color(Role::Hover))));
            }
            card = card.child(row);
        }

        // ---- 二级面板：**排在卡片右边**，不挂在行里 ----
        //
        // 挂在行里会被后面几行压住（菜单栏那边实测过：`ctrl-s` 印在面板上）。
        // 排在卡片右边还有个好处：指针在面板上 = 指针还在卡片里，收起判据只需要
        // "点别处 / 点别的项"，不用再赌面板自己的 hitbox。
        let sub = self
            .chrome()
            .and_then(|c| c.ctx_sub)
            .and_then(|i| items.get(i))
            .filter(|e| !e.children.is_empty() && e.usable);

        // 面板宽度按**最长的那个子项**算，不写死：写死 13 个字宽时
        // 「与"Beyond Compare"进行比较」这种长句会溢出到面板外面
        // （2026-11-09 搭档截图指出）。总宽也要用它，所以在 `if let` 之前算。
        let panel_w = sub
            .map(|parent| {
                let widest = parent
                    .children
                    .iter()
                    .map(|c| text_width(&self.label_text(&c.label), small))
                    .fold(0.0f32, f32::max);
                // 左右内边距 8×2 + 边框圆角余量 12，再兜一个下限（都很短时别缩成一条）。
                (widest + 28.0).max(small * 15.0)
            })
            .unwrap_or(0.0);

        let mut body = div().flex().flex_row().items_start().child(card);
        if let Some(parent) = sub {
            let mut panel = div()
                // **紧贴一级菜单**：不留缝。留 `gap` 时面板会浮到离卡片 8px 处，
                // 看起来像两块不相干的东西（2026-11-09 搭档指出）。
                .ml(px(0.0))
                // **`mt` 不是 `pt`**：`pt` 是面板自己的内边距——它的背景与边框仍然从
                // 顶端开始，只有里面的字往下挪。第一版写成 `pt`，结果子面板顶上去了
                // 两行，和父项行完全对不上（2026-11-09 搭档截图指出）。
                //
                // 减 5：面板自己的边框 1 + 上内边距 4。不减的话第一个子项比父项
                // 低 5px——"看起来对齐了但没对齐"比明显错位更难发现。
                .mt(px((sub_top - PANEL_INSET).max(0.0)))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .p_1()
                .w(px(panel_w))
                .bg(rgb(theme.color(Role::SurfaceRaised)))
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .rounded_md()
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextPrimary)));
            for child in &parent.children {
                let label = self.label_text(&child.label);
                let usable = child.usable;
                let label_color = if usable {
                    Role::TextPrimary
                } else {
                    Role::TextDisabled
                };
                let mut line = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .px_2()
                    .h(px(row_h))
                    .rounded(px(3.0))
                    .text_color(rgb(theme.color(label_color)))
                    .child(label);
                // 子面板里的动作编码。用 `u8` 而不是把 `Act` 搬进闭包：
                // `Act` 不是 `Copy`（`Msg` 里有 `Vec`），捕获它就得给整个枚举加约束。
                let act = match child.act {
                    Act::ExactHere => 1,
                    Act::PickExactFirst => 2,
                    Act::PairExact => 3,
                    Act::PickFolderLeft => 4,
                    Act::PairFolderRight => 5,
                    Act::TextHere => 6,
                    Act::PickTextLeft => 7,
                    Act::PairTextWith => 8,
                    _ => 0,
                };
                if usable && act != 0 {
                    line = line.hover(|d| d.bg(rgb(theme.color(Role::Hover))));
                }
                panel = panel.child(if !usable || act == 0 {
                    line
                } else {
                    line.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(
                            move |this: &mut Shell,
                                  _ev: &MouseDownEvent,
                                  _w: &mut Window,
                                  cx: &mut Context<Shell>| {
                                this.close_ctx_menu();
                                match act {
                                    1 => this.exact_here(col, cx),
                                    2 => this.pick_exact_first(col, cx),
                                    3 => this.pair_exact(col, cx),
                                    4 => this.pick_folder_left(col, cx),
                                    5 => this.pair_folder_session(col, cx),
                                    6 => this.text_here(col, cx),
                                    7 => this.pick_text_left(col, cx),
                                    _ => this.pair_text_with(col, cx),
                                }
                                cx.stop_propagation();
                                cx.notify();
                            },
                        ),
                    )
                });
            }
            body = body.child(panel);
        }

        // 夹到窗口里：右键点在右边缘时菜单不能有一半出窗（那一半点不到）；
        // 点在下半屏时**向上挪**——贴底弹出会被窗口裁掉最后七八项。
        // 定位不用算像素，交给 flex：整页一层列，先放一个**可收缩的占位**，
        // 再放卡片。占位高度 = 鼠标在页内的纵坐标，卡片紧跟其下。
        let view = window.viewport_size();
        let win_w = f32::from(view.width);
        let page_top = self
            .menu_tab_bounds
            .first()
            .map(|(_, _, _, bottom)| *bottom)
            .unwrap_or(small * 2.4);
        let total_w = if sub.is_some() {
            card_w + panel_w
        } else {
            card_w
        };
        let left = state.x.min((win_w - total_w - gap).max(0.0));
        let down = (state.y - page_top).max(0.0);

        // 挡板：点别处就收。整页大小，压在内容上但不画东西。
        // 左右键各建一个监听器：`cx.listener` 返回的闭包不是 `Copy`，一个挂两处编译不过。
        let dismiss_left = cx.listener(
            |this: &mut Shell,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<Shell>| {
                this.close_ctx_menu();
                cx.notify();
            },
        );
        let dismiss_right = cx.listener(
            |this: &mut Shell,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<Shell>| {
                this.close_ctx_menu();
                cx.notify();
            },
        );
        let overlay = div()
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .occlude()
            .on_mouse_down(MouseButton::Right, dismiss_right)
            .on_mouse_down(MouseButton::Left, dismiss_left)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .items_start()
                    .pl(px(left))
                    // 占位：高度等于鼠标位置；放得下就正好把卡片顶在那儿。
                    .child(div().w(px(1.0)).h(px(down)))
                    .child(body.flex_none()),
            );

        // `deferred` 必须：整窗自绘没有原生弹出层，绘制顺序就是层级，
        // 不延后会被表格的行盖住（主菜单被会话树盖掉过，同一个坑）。
        Some(deferred(overlay).with_priority(20).into_any_element())
    }
}
