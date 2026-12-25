//! 主菜单栏：**由命令表生成**，一行菜单项都不是手写的。
//!
//! 加一条命令、给它一个 `CommandId::menu()` 归属，再确认 `MENU_ORDER` 里有那个组，
//! 菜单里就自动多一项——渲染代码一行不改（见 `docs/CONVENTIONS.md` · 界面由表长出来）。
//!
//! 为什么不去建"真菜单栏控件"（带系统下拉、键盘导航）：gpui 0.2.2 没有现成的
//! 菜单控件，自己写一套等于把地基做成成品。现在这个版本足够证明
//! **「菜单 = 命令表的视图」**这件事成立，外观与交互留到 M6 装修。

use gpui::*;
use pc_core::lang::keys;
use pc_core::Role;

use pc_core::command::CommandId;

use crate::{Metrics, Shell, Theme};

/// 二级菜单的浮层面板。
///
/// 贴在被悬停那一行的**右边缘**：`relative(1.0)` = 该行宽度的 100% 处，
/// 因此不用知道菜单实际多宽（菜单宽度由内容与 `min_w` 决定，写死一定会对不上）。
/// 下拉菜单的宽度（`min_w`）。二级面板要靠它算横向位置，所以抽成常量：
/// 一处改动，两边跟着走；写两次迟早对不上。
///
/// 是 `min_w` 不是 `w`：内容更宽时（长菜单项、大字号）面板自己会长，
/// 所以这个值只需要覆盖"常见项的宽度"，不必跟着字号缩放。
const MENU_W: f32 = 220.0;

fn flyout(theme: Theme, small: f32, items: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .p_2()
        // 最小宽度跟着字号走：写死 200 在 13px 下刚好，23px 下菜单项就被裁。
        .min_w(px(small * 15.0))
        .bg(rgb(theme.color(Role::SurfaceRaised)))
        .border_1()
        .border_color(rgb(theme.color(Role::Border)))
        .rounded_md()
        .text_size(px(small))
        .text_color(rgb(theme.color(Role::TextPrimary)))
        .children(items)
        .into_any_element()
}

/// 带二级菜单的那一行：悬停即展开右侧面板，右侧给一个 `›` 提示还有下一层。
#[allow(clippy::too_many_arguments)]
fn flyout_host(
    cx: &mut Context<Shell>,
    theme: Theme,
    small: f32,
    gap: f32,
    id: CommandId,
    label: String,
    open: bool,
    content: Vec<AnyElement>,
) -> AnyElement {
    // **点击才展开**（不是移上去就展开）。
    // 移上去就展开会让"扫一眼菜单"变成"面板一路跟着闪"，而且想点下面那行时
    // 面板总是先弹出来挡视线；Windows/常见菜单也是点击展开。
    let click = cx.listener(
        move |this: &mut Shell,
              ev: &MouseDownEvent,
              _w: &mut Window,
              cx: &mut Context<Shell>| {
            // 打开菜单时先把工具栏的下拉收掉：两层浮层叠在一起，
            // 点哪一层都别扭（下拉本身也是这么对菜单做的）。
            this.close_filter_flyout();
            if this.submenu == Some(id) {
                // 点同一行＝收起（再点一下能关，符合"点开的还能点回去"）。
                this.submenu = None;
            } else {
                this.submenu = Some(id);
                this.submenu_y = f32::from(ev.position.y);
            }
            // **必须掐断冒泡**：这一行是挡板（overlay）的子元素，事件冒到挡板
            // 就触发"点别处 → 关整个菜单"，刚点开的二级面板立刻又被关掉。
            // （以前是"移上去就展开"，所以这条从没暴露过。）
            cx.stop_propagation();
            cx.notify();
        },
    );
    let mut row = div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(gap * 2.0))
        .px_2()
        .py_1()
        .rounded_md()
        .text_size(px(small))
        .text_color(rgb(theme.color(Role::TextPrimary)))
        .child(label)
        .child(
            div()
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextSecondary)))
                .child("\u{203a}"),
        )
        .on_mouse_down(MouseButton::Left, click);
    let _ = content;
    if open {
        row = row.bg(rgb(theme.color(Role::Hover)));
    }
    row.into_any_element()
}

/// 「打开会话」那份列表的一行（菜单二级 / 工具栏「会话树▾」/ dump 共用）。
#[derive(Clone, Debug)]
pub(crate) enum SessionRow {
    /// 组标题（「已保存」/「自动保存」）。空组不产出标题。
    Title { key: &'static str },
    /// 一条会话。`index` 是它在对应表里的下标（点击时按它取记录）。
    Item {
        label: String,
        saved: bool,
        index: usize,
    },
}

impl Shell {
    /// 顶部菜单栏。展开状态存在 `Shell.menu_open` 里。
    pub(crate) fn menu_bar(
        &self,
        cx: &mut Context<Self>,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let gap = metrics.gap.value();
        // 挡板（以及二级面板坐标系）的顶端 = **一级按钮的下沿**（上一帧量到的）。
        // 以前写死 `small * 2.2`：字小的时候刚好，字号一大就离按钮越来越远（实测 24 档差 10px）。
        // 量不到（首帧）才退回那个常量。
        let overlay_top = self
            .menu_tab_bounds
            .first()
            .map(|(_, _, _, bottom)| *bottom)
            .unwrap_or(small * 2.2);
        // 消费返回值而不是借用：`group` 是 `&'static str`，可以直接进闭包；
        // 借用版拿到的是 `&&'static str`，move 进 listener 会报"借用逃逸"。
        let page = self.menu_page();
        let groups = self.commands.menu_groups(page);
        // 文本页的「复制到右侧 / 左侧」按鼠标所在侧按需显示、按视图状态判可用性；
        // 现场只在这里算一次（读活动会话的 TextView）。
        let menu_ctx = self.menu_command_context(cx);
        let open_group = self
            .menu_open
            .filter(|g| groups.iter().any(|(k, _)| k == g));
        // 展开那一组在菜单栏里排第几个：下拉面板要贴到它那个按钮的左下角。
        // 在循环前算——`groups` 进循环就被消费了。
        let open_index = open_group.and_then(|g| groups.iter().position(|(k, _)| *k == g));

        let mut bar = div()
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(gap / 2.0))
            .pb(px(gap / 2.0));

        let mut dropdown_items: Vec<AnyElement> = Vec::new();
        // 挡板挂在**整行**（下面那个 `w_full` 的列）上，不挂在菜单条上：
        // 菜单条只有菜单项那么宽，挡板跟着它就只有两三百像素（见下面的注释）。
        let mut overlay_el: Option<AnyElement> = None;
        // 二级面板（悬停展开的那块浮层），循环后统一挂到菜单栏上。
        let mut flyout_panel: Option<AnyElement> = None;

        for (group, items) in groups {
            // 换页后 `menu_open` 可能指着一个这一页没有的组（在主页点开「视图」，
            // 进比较页后那一组还在，但"操作"之类是新出现的）——按**这一页的组**判，
            // 指不上的就当没开，否则会出现"菜单栏没有任何一组高亮、却有一块浮层挂着"。
            let is_open = open_group == Some(group);
            let title = self.i18n.t(group).to_string();

            let listener = cx.listener(
                move |this: &mut Shell,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    this.toggle_menu(group);
                    cx.notify();
                },
            );
            // 已经展开时，鼠标扫到另一个一级菜单就**直接切过去**：
            // 系统菜单就是这个手感，得再点一次才换组会让人觉得"卡住了"。
            let hover_switch = cx.listener(
                move |this: &mut Shell,
                      _ev: &MouseMoveEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    let Some(open) = this.menu_open else {
                        return;
                    };
                    if open == group {
                        return;
                    }
                    this.menu_open = Some(group);
                    this.submenu = None;
                    cx.notify();
                },
            );

            // `when` 只对实现了 `ElementExt` 的类型可用，`Div` 链上不保证有；
            // 用条件构造最稳，也少一个 trait 依赖。
            let mut tab = div()
                .px_2()
                .py_1()
                .rounded_md()
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextPrimary)))
                .child(title)
                .on_mouse_down(MouseButton::Left, listener)
                .on_mouse_move(hover_switch);
            if is_open {
                tab = tab.bg(rgb(theme.color(Role::Hover)));
            }
            bar = bar.child(tab.into_any());

            if is_open {
                // 空组：骨架立着但一条命令都没接上（比较页的「操作 / 编辑 / 搜索」）。
                // 画一句说明，**不删组**——删了用户会以为菜单就这么多。
                if items.is_empty() {
                    dropdown_items.push(
                        div()
                            .px_2()
                            .py_1()
                            .text_color(rgb(theme.color(Role::TextDisabled)))
                            .child(self.i18n.t(keys::MENU_NOT_WIRED).to_string())
                            .into_any(),
                    );
                }
                // 分隔线：`04-界面与交互设计.md` §5.1 把会话菜单分成四段
                // （新建 / 打开·编辑·保存 / 关闭 / 退出）。分组靠这几条线表达，
                // 不写死在"第几项之后"——按命令判断，加命令时自然跟着走。
                let sep = || {
                    div()
                        .my_1()
                        .h(px(1.0))
                        .w_full()
                        .bg(rgb(theme.color(Role::Border)))
                        .into_any()
                };
                for row in &items {
                    // 按需显示：文本页的复制到右/左只显示当前鼠标所在那一侧对应的方向。
                    if !self.menu_item_visible(row.id, cx) {
                        continue;
                    }
                    if matches!(
                        row.id,
                        CommandId::OpenSession
                            | CommandId::SaveSession
                            | CommandId::CloseSession
                            | CommandId::QuitApp
                            // 操作：撤销 | 复制族 | 强制覆盖 | 同侧对齐四件（04-§5.2）
                            | CommandId::CopyToRight
                            | CommandId::OverwriteToRight
                            | CommandId::CutItems
                            // 编辑：展开/折叠 | 刷新
                            | CommandId::RefreshTree
                            // 搜索：上/下差异 | 查找三项
                            | CommandId::FindFile
                    ) {
                        dropdown_items.push(sep());
                    }
                    // 带二级菜单的两项：**右侧浮出面板**（这才是旧栈的二级菜单）。
                    // 语言这一项文字固定写 `Language`：界面停在用户看不懂的语言上时，
                    // 只有这个词还认得出来。
                    if matches!(row.id, CommandId::OpenSession | CommandId::ToggleLanguage) {
                        let id = row.id;
                        let label = if id == CommandId::ToggleLanguage {
                            self.i18n.t(keys::MENU_LANGUAGE).to_string()
                        } else {
                            self.i18n.t(id.name_key()).to_string()
                        };
                        let open = self.submenu == Some(id);
                        if open {
                            // 面板**不挂在行里**：行是下拉的中间子元素，挂在行里的绝对定位
                            // 面板会被后面几行压住文字（实测 `ctrl-s` 印在面板上）。
                            // 攒到循环之后作为菜单栏的独立子元素画，绘制顺序自然在最后。
                            let content = match id {
                                CommandId::OpenSession => self.open_session_flyout(cx, theme, small),
                                _ => self.language_flyout(cx, theme, small),
                            };
                            // 鼠标**离开面板**就收（用户要求：离开即关）。
                            //
                            // 用 mouse_move + 掐断冒泡来做，不用 `on_hover`：
                            // 面板挂在 `deferred` 里，实测 `on_hover` 的离开事件收不到
                            // （面板一直挂着）。这里换成"挡板收到移动就收、面板把移动掐断"，
                            // 语义一样但链路确定。
                            // 面板**排在卡片右边**（不是绝对定位浮出去）：
                            // 这样"指针在面板上"就是"指针还在卡片里"，收起判据只剩
                            // "离开卡片"，不用再赌面板自己的 hitbox / 事件顺序。
                            let indent = (self.submenu_y - overlay_top - (small + 8.0) * 0.5).max(0.0);
                            flyout_panel = Some(
                                div()
                                    .flex_none()
                                    .pt(px(indent))
                                    .child(flyout(theme, small, content))
                                    .into_any_element(),
                            );
                        }
                        dropdown_items.push(flyout_host(
                            cx,
                            theme,
                            small,
                            gap,
                            id,
                            label,
                            open,
                            Vec::new(),
                        ));
                        continue;
                    }

                    // 「会话树」那一项只出现在主页（比较页不画树，见 `shown_on`），
                    // 文案写**去哪儿**——「会话页」而不是「会话树」：它点了就是回会话页，
                    // 按钮上写目的地永远不会有歧义。
                    let label = if row.id == CommandId::ToggleSessionTree {
                        self.i18n.t(keys::CMD_GOTO_SESSION).to_string()
                    } else {
                        // **按页取文案**：同一条 `FindFile` 在文件夹页查文件名、
                        // 在文本页查文本内容。这里原来取 `name_key()`（与页面无关那份），
                        // 于是文本页的「搜索」里一直写着「查找文件名…」（2026-11-15 实报）。
                        self.i18n.t(row.id.name_key_on(page)).to_string()
                    };
                    // 菜单里的提示按人读的形式显示（`Ctrl+Z` 而不是内部键名 `ctrl-z`）。
                    let hint = pc_core::command::pretty_binding(&row.binding);
                    // 这条命令**此刻**能不能用（与"功能做没做"是两件事，见 `command_usable`）。
                    // 不可用的项照样画出来、但置灰且不挂监听：直接隐藏的话，
                    // 用户会以为菜单坏了或者功能丢了。
                    let usable = self.command_usable_ctx(row.id, menu_ctx);
                    // 闭包按值捕获命令 id：`row` 是借用，先取出 Copy 的 id。
                    let row_id = row.id;
                    let listener = cx.listener(
                        move |this: &mut Shell,
                              _ev: &MouseDownEvent,
                              w: &mut Window,
                              cx: &mut Context<Shell>| {
                            this.close_menu();
                            // 「查找文件名…」的落点**不跟着鼠标走**：
                            // 它固定停在菜单栏右侧那片空白里，与 `Ctrl+F` 同一个位置
                            // （2026-11-05 搭档定：两条入口弹出来的位置必须一致）。
                            this.dispatch_in(row_id, w, cx);
                            cx.notify();
                        },
                    );
                    let mut item = div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(gap * 2.0))
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(if usable {
                            Role::TextPrimary
                        } else {
                            Role::TextDisabled
                        })))
                        .child(label)
                        .child(
                            div()
                                .text_size(px(theme.font_size(pc_core::FontRole::Mono)))
                                .text_color(rgb(theme.color(if usable {
                                    Role::TextSecondary
                                } else {
                                    Role::TextDisabled
                                })))
                                .child(hint),
                        );
                    // 不可用就**不挂监听**：点了不能有任何反应（含不关菜单）。
                    if usable {
                        item = item.on_mouse_down(MouseButton::Left, listener);
                    }
                    dropdown_items.push(
                        item
                            // ⚠ 普通行**不再"移上去就收起二级面板"**。
                            // 面板在卡片右侧（x ≈ 216 起），鼠标从「打开会话」斜着往右上方走时
                            // 会先扫过下面几行——按行收起的话，面板还没碰到就没了。
                            // 现在只在这三种时机收：悬停另一个带子菜单的行、换一级菜单、关菜单。
                            .into_any(),
                    );
                }
            }
        }

        if self.menu_open.is_some() && !dropdown_items.is_empty() {
            // 下拉 + 二级面板 + **一层挡板**合成一棵树，挡板当父：
            // 这是本项目里已经跑通的写法（会话树右键菜单就是这么干的）——
            // 挡板负责"点别处 / 鼠标移开就收起"，卡片是它的子元素，
            // 所以鼠标停在卡片上时事件归卡片，不会被挡板抢走
            // （上一版把挡板做成了**兄弟**，结果鼠标进不去菜单项，用户当场看见）。

            // 挡板从下拉顶端开始，**不盖住一级菜单**：还能直接点/扫别的组。
            let dismiss = cx.listener(
                |this: &mut Shell,
                 _ev: &MouseDownEvent,
                 _w: &mut Window,
                 cx: &mut Context<Shell>| {
                    this.close_menu();
                    cx.notify();
                },
            );
            // ⚠ **不做"移动即收"**。试过三种写法都不成立：
            //   1) 挡板当兄弟 → 挡板抢命中，菜单项根本点不到；
            //   2) 挡板当父 → 移动事件从卡片冒泡到挡板，判不出"在卡片上"，一进菜单就收；
            //   3) 按实测矩形判 → 二级面板弹出来要下一帧才量到，鼠标从那一行移过去时
            //      用的还是旧矩形，**面板还没到就被判成"出去了"**。
            // 结论：gpui 是整窗自绘、没有子窗口，"离开即收"没有可靠的钩子。
            // 收起改为三种确定会发生的时机：点别处 / 窗口失活 / Esc。


            let col = div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .p_2()
                .min_w(px(MENU_W))
                .bg(rgb(theme.color(Role::SurfaceRaised)))
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .rounded_md()
                .children(dropdown_items);

            // 指针离开这一整块（下拉 + 二级面板）才收二级面板。
            let leave = cx.listener(
                |this: &mut Shell,
                 hovered: &bool,
                 _w: &mut Window,
                 cx: &mut Context<Shell>| {
                    if *hovered || this.submenu.is_none() {
                        return;
                    }
                    this.submenu = None;
                    cx.notify();
                },
            );
            // 下拉面板**紧贴这一级按钮的左下角**（搭档指出的：之前全贴在窗口左边缘）。
            // 左边界取上一帧量到的按钮左边界；量不到（第一帧）才退回 0。
            // 再夹一道右边界：最右那组（帮助）在窄窗口下别把面板顶出窗口。
            let tab_left = open_index
                .and_then(|i| self.menu_tab_bounds.get(i))
                .map(|(left, _, _, _)| *left)
                .unwrap_or(0.0);
            let max_left = (self.state.window.width as f32 - MENU_W - gap).max(0.0);
            let card_left = tab_left.min(max_left);
            let card = div()
                // `on_hover` 要 id 才登记 hitbox；`occlude` 让它挡住下面的挡板。
                .id("menu-card")
                .absolute()
                .top(px(0.0))
                .left(px(card_left))
                .flex()
                .flex_row()
                .items_start()
                .occlude()
                .on_hover(leave)
                .child(col)
                .children(flyout_panel);

            let overlay = div()
                .absolute()
                .top(px(overlay_top))
                .left(px(0.0))
                // 父元素 `bar` 只有一行菜单高，`bottom(0)` 会得到零高度——给窗口高度。
                .w_full()
                .h(px((self.state.window.height as f32).max(480.0)))
                // 透明元素默认不参与命中：`occlude` 让它当挡板但不画东西。
                .occlude()
                .on_mouse_down(MouseButton::Left, dismiss)
                .child(card);

            // ⚠ 必须 `deferred`：整窗自绘没有原生弹出层，绘制顺序就是层级，
            // 不延后会被页面内容（会话树）盖住。
            //
            // ⚠ **挂在外面那层 `w_full` 的列上**（见函数末尾 `children(overlay_el)`），
            // 不能挂 `bar`：`bar` 是 flex row，宽度 = 几个菜单项之和（约 300px），
            // 它里面的 `w_full` 挡板也只有 300px 宽——点右边的内容区根本命中不到，
            // 菜单就一直挂着（搭档报的"失去焦点后仍显示"）。
            overlay_el = Some(deferred(overlay).with_priority(10).into_any_element());
        }


        // 每帧采一次**一级按钮的边界**：下拉面板要靠它对齐到按钮左下角。
        // ⚠ 这个回调是普通闭包（拿 `&mut App`），所以只能降级实体再 update。
        let me = cx.entity().downgrade();
        bar = bar.on_children_prepainted(move |bounds: Vec<Bounds<Pixels>>, _w, cx: &mut App| {
            // (左, 宽, 顶, 底)。左→面板左对齐；底→面板顶边贴着按钮下沿。
            let boxes: Vec<(f32, f32, f32, f32)> = bounds
                .iter()
                .map(|b| {
                    (
                        f32::from(b.origin.x),
                        f32::from(b.size.width),
                        f32::from(b.origin.y),
                        f32::from(b.origin.y + b.size.height),
                    )
                })
                .collect();
            me.update(cx, |this, _cx| this.menu_tab_bounds = boxes).ok();
        });

        // 一条细线把菜单栏和内容分开。不用 `Divider` 角色以外的画法，
        // 保持"颜色只从 Role 取"。
        div()
            .relative()
            .flex()
            .flex_col()
            // `w_full` + `items_start`：根容器是居中的（`items_center`），
            // 菜单栏不自己撑满就会飘到窗口中间——实测第一版就是这样，
            // "查看 工具" 跑到了标题正上方居中位置。
            .w_full()
            .items_start()
            .child(bar)
            .child(
                div()
                    .w_full()
                    .h(px(1.0))
                    .bg(rgb(theme.color(Role::Divider))),
            )
            // 挡板放最后：它是绝对定位，绘制顺序在菜单栏与分割线之后，
            // 宽度取这一列的 100%（= 窗口宽），点窗口里任何地方都能命中。
            .children(overlay_el)
            .into_any()
    }

    fn toggle_menu(&mut self, group: &'static str) {
        self.menu_open = if self.menu_open == Some(group) {
            None
        } else {
            Some(group)
        };
        // 换组 / 收起都要把二级菜单一起收掉：它是上一组某一行弹出来的。
        self.submenu = None;
    }

    pub(crate) fn close_menu(&mut self) {
        self.menu_open = None;
        self.submenu = None;
    }

    /// 「打开会话…」的二级菜单内容：两份列表按文档顺序列出来，点条目直接打开。
    ///
    /// **与"这条是否已经在标签里开着"无关**——已开着就激活（`open_history_entry` 负责）。
    fn open_session_flyout(
        &self,
        cx: &mut Context<Self>,
        theme: Theme,
        small: f32,
    ) -> Vec<AnyElement> {
        self.render_session_rows(&self.session_rows(), cx, theme, small)
    }

    /// 「打开会话」那份内容的**行数据**。
    ///
    /// 菜单二级面板与 dump 都从这一份来 —— 抽出来的理由不是少写一遍：
    /// 判据要断言"这张菜单里列的就是历史里那几条"，两边必须是同一次调用产生的。
    pub(crate) fn session_rows(&self) -> Vec<SessionRow> {
        let mut out: Vec<SessionRow> = Vec::new();
        for (title_key, saved) in [(keys::TREE_SAVED, true), (keys::TREE_AUTO, false)] {
            let list = if saved {
                self.session.catalog().saved()
            } else {
                self.session.catalog().auto()
            };
            if list.is_empty() {
                continue;
            }
            out.push(SessionRow::Title { key: title_key });
            // 用户保存按写入顺序；自动保存**新的在前**（文档要求）。
            let mut rows: Vec<(usize, &pc_core::SessionRecord)> = list.iter().enumerate().collect();
            if !saved {
                rows.sort_by(|a, b| b.1.last_used().cmp(&a.1.last_used()));
            }
            for (index, rec) in rows {
                let label = if rec.name.trim().is_empty() {
                    self.i18n
                        .t(if rec.kind == pc_core::SessionKind::Text {
                            keys::CMP_TITLE_TEXT
                        } else {
                            keys::CMP_TITLE_FOLDER
                        })
                        .to_string()
                } else {
                    rec.name.clone()
                };
                out.push(SessionRow::Item {
                    label,
                    saved,
                    index,
                });
            }
        }
        out
    }

    /// 行数据的 JSON 形态（dump 用；判据拿它比对两处是否同源）。
    pub(crate) fn session_rows_json(&self) -> serde_json::Value {
        let items: Vec<serde_json::Value> = self
            .session_rows()
            .iter()
            .map(|r| match r {
                SessionRow::Title { key } => serde_json::json!({ "title": key }),
                SessionRow::Item {
                    label,
                    saved,
                    index,
                } => serde_json::json!({
                    "label": label,
                    "saved": saved,
                    "index": index,
                }),
            })
            .collect();
        serde_json::Value::Array(items)
    }

    /// 把行数据画成元素。菜单「打开会话…」的二级面板用它。
    pub(crate) fn render_session_rows(
        &self,
        rows: &[SessionRow],
        cx: &mut Context<Self>,
        theme: Theme,
        small: f32,
    ) -> Vec<AnyElement> {
        let mut out: Vec<AnyElement> = Vec::new();
        for row in rows {
            match row {
                SessionRow::Title { key } => out.push(
                    div()
                        .px_2()
                        .py_1()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextSecondary)))
                        .child(self.i18n.t(*key).to_string())
                        .into_any(),
                ),
                SessionRow::Item {
                    label,
                    saved,
                    index,
                } => {
                    // 闭包要 `'static`：值先拷一份。
                    let (saved, index) = (*saved, *index);
                    let pick = cx.listener(
                        move |this: &mut Shell,
                              _ev: &MouseDownEvent,
                              _w: &mut Window,
                              cx: &mut Context<Shell>| {
                            this.close_menu();
                            this.open_history_entry(saved, index, cx);
                            cx.notify();
                        },
                    );
                    out.push(
                        div()
                            .pl(px(small))
                            .pr(px(2.0))
                            .py_1()
                            .rounded_md()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextPrimary)))
                            .child(label.clone())
                            .on_mouse_down(MouseButton::Left, pick)
                            .into_any(),
                    );
                }
            }
        }
        if out.is_empty() {
            out.push(
                div()
                    .px_2()
                    .py_1()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextDisabled)))
                    .child(self.i18n.t(keys::MENU_NO_SESSIONS).to_string())
                    .into_any(),
            );
        }
        out
    }

    /// 「Language」的二级菜单：每个内置语言一行、用**母语**写，当前项高亮。
    fn language_flyout(
        &self,
        cx: &mut Context<Self>,
        theme: Theme,
        small: f32,
    ) -> Vec<AnyElement> {
        let mut out: Vec<AnyElement> = Vec::new();
        for tag in pc_core::lang::BUILTIN_TAGS {
            let name = pc_core::lang::native_name(tag).unwrap_or(tag);
            let current = self.i18n.tag() == *tag;
            let want = (*tag).to_string();
            let pick = cx.listener(
                move |this: &mut Shell,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    this.close_menu();
                    this.set_language(&want);
                    cx.notify();
                },
            );
            out.push(
                div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(if current {
                        Role::Accent
                    } else {
                        Role::TextPrimary
                    })))
                    .child(name.to_string())
                    .on_mouse_down(MouseButton::Left, pick)
                    .into_any(),
            );
        }
        out
    }
}
