//! 主菜单栏：**由命令表生成**，一行菜单项都不是手写的。
//!
//! 加一条命令、给它一个 `CommandId::menu()` 归属，再确认 `MENU_ORDER` 里有那个组，
//! 菜单里就自动多一项——渲染代码一行不改（见 `docs/CONVENTIONS.md` · 界面由表长出来）。
//!
//! 为什么不去建"真菜单栏控件"（带系统下拉、键盘导航）：gpui 0.2.2 没有现成的
//! 菜单控件，自己写一套等于把地基做成成品。现在这个版本足够证明
//! **「菜单 = 命令表的视图」**这件事成立，外观与交互留到 M6 装修。

use gpui::*;
use pc_core::Role;

use crate::{Metrics, Shell, Theme};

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
        // 消费返回值而不是借用：`group` 是 `&'static str`，可以直接进闭包；
        // 借用版拿到的是 `&&'static str`，move 进 listener 会报"借用逃逸"。
        let groups = self.commands.menu_groups();

        let mut bar = div()
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(gap / 2.0))
            .pb(px(gap / 2.0));

        let mut dropdown_items: Vec<AnyElement> = Vec::new();

        for (group, items) in groups {
            let is_open = self.menu_open == Some(group);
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

            // `when` 只对实现了 `ElementExt` 的类型可用，`Div` 链上不保证有；
            // 用条件构造最稳，也少一个 trait 依赖。
            let mut tab = div()
                .px_2()
                .py_1()
                .rounded_md()
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextPrimary)))
                .child(title)
                .on_mouse_down(MouseButton::Left, listener);
            if is_open {
                tab = tab.bg(rgb(theme.color(Role::Hover)));
            }
            bar = bar.child(tab.into_any());

            if is_open {
                for row in &items {
                    let label = self.i18n.t(row.id.name_key()).to_string();
                    let hint = row.binding.clone();
                    // 闭包按值捕获命令 id：`row` 是借用，先取出 Copy 的 id。
                    let row_id = row.id;
                    let listener = cx.listener(
                        move |this: &mut Shell,
                              _ev: &MouseDownEvent,
                              _w: &mut Window,
                              cx: &mut Context<Shell>| {
                            this.close_menu();
                            this.run_command(row_id, cx);
                            cx.notify();
                        },
                    );
                    dropdown_items.push(
                        div()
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
                                    .text_size(px(theme.font_size(pc_core::FontRole::Mono)))
                                    .text_color(rgb(theme.color(Role::TextSecondary)))
                                    .child(hint),
                            )
                            .on_mouse_down(MouseButton::Left, listener)
                            .into_any(),
                    );
                }
            }
        }

        if self.menu_open.is_some() && !dropdown_items.is_empty() {
            // 下拉固定贴在菜单栏左侧下方：M1 不做"跟着按钮走"的定位，
            // 那需要知道每个按钮的实测宽度，属于装修（M6）。
            bar = bar.child(
                div()
                    .absolute()
                    .top(px(small * 2.2))
                    .left(px(0.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .p_2()
                    .min_w(px(220.0))
                    .bg(rgb(theme.color(Role::SurfaceRaised)))
                    .border_1()
                    .border_color(rgb(theme.color(Role::Border)))
                    .rounded_md()
                    .children(dropdown_items),
            );
        }

        // 一条细线把菜单栏和内容分开。不用 `Divider` 角色以外的画法，
        // 保持"颜色只从 Role 取"。
        div()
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
            .into_any()
    }

    fn toggle_menu(&mut self, group: &'static str) {
        self.menu_open = if self.menu_open == Some(group) {
            None
        } else {
            Some(group)
        };
    }

    fn close_menu(&mut self) {
        self.menu_open = None;
    }
}
