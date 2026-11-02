//! 地基自检页 —— M1 的验证现场，现在**默认隐藏**。
//!
//! 它原来就是启动页：一进来满屏是主题、度量、图标占位、命令列表、任务演示。
//! 这些是给 `--dump-state` 与验收脚本看的，不是给用户看的。M2 起主界面留给会话，
//! 这一页挪到「工具 → 地基自检」后面（也可以 `--page selftest` 直接开）。
//!
//! ## ⚠ 没有删除，只是搬家
//!
//! `S9`（任务取消）与 `S11`（提示 / 图标 / 拖放）的验收脚本点的是**这一页上的控件**：
//! 命令列表的中英差异、任务条的开始/取消、图标条、拖放提示。
//! 删掉任何一块，那些脚本就废——而且失效方式很坑：看起来像"功能坏了"。
//!
//! **什么时候可以整体删除**：M6 装修把任务条、提示、图标、日志面板都做出正式落点之后，
//! 到那时这一页没有任何独家信息，才能删。在那之前，删任何一块都要先
//! `grep 验收脚本/s9 验收脚本/s11` 确认没人点它，并同轮改脚本。
//!
//! 这条约定也写在 `docs/CONVENTIONS.md` · 验收 里。

use gpui::*;

use pc_core::command::CommandId;
use pc_core::icon::Icon;
use pc_core::lang::keys;
use pc_core::{FontRole, Role};

use crate::commands::ScopeRegistry;
use crate::{Shell, Theme};

impl Shell {
    /// 自检页正文。
    ///
    /// 取值全部走唯一入口（`theme.color` / `theme.font_size` / `metrics.*` / `i18n.t`），
    /// 所以这一页仍然是"改一个数、界面立刻变"的验证现场。
    pub(crate) fn self_test_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let metrics = self.metrics;
        let small = theme.font_size(FontRole::Small);
        let mono = theme.font_size(FontRole::Mono);
        let content_family = self.content_family.clone();
        let content_size = self.content_size;

        // 会话与模块：Shell 协调的两项事实，摆在最上面。
        let module_key = self
            .sessions
            .active_entry()
            .map(|e| e.module.key().to_string())
            .unwrap_or_else(|| "-".to_string());
        let session_items = self.i18n.labeled(&[
            (keys::LABEL_SESSION, self.sessions.active().to_string()),
            (keys::LABEL_MODULE, module_key),
        ]);

        let cfg_items = self.i18n.labeled(&[
            (keys::LABEL_LANGUAGE, self.settings().ui.language.clone()),
            (keys::LABEL_THEME, self.theme.name.to_string()),
            (keys::LABEL_LEVEL, self.settings().diff.level.to_string()),
            (
                keys::LABEL_FONT_SIZE,
                self.theme.font_size(FontRole::Body).to_string(),
            ),
        ]);

        let metric_items = self.i18n.labeled(&[
            (keys::LABEL_DENSITY, metrics.density.key().to_string()),
            (
                keys::LABEL_ROW_HEIGHT,
                metrics.row_height.value().to_string(),
            ),
            (keys::LABEL_INDENT, metrics.indent.value().to_string()),
            (keys::LABEL_GAP, metrics.gap.value().to_string()),
            (
                keys::LABEL_GUTTER,
                metrics.gutter_width.value().to_string(),
            ),
        ]);

        // 图标占位：十个方块，颜色来自 Role（不是写死色值）。
        // **不是真图标**——`Icon::asset()` 已经留了按缩放档取资源的口，
        // 等有资源文件时把方块换成 `img()` 即可，取色与尺寸逻辑不用改。
        let icon_cells: Vec<_> = Icon::ALL
            .iter()
            .map(|i| {
                div()
                    .w(px(small))
                    .h(px(small))
                    .bg(rgb(theme.color(i.role())))
            })
            .collect();

        // 最近一次拖放：拖完立刻能看见，不用去翻日志（这是被反馈打回来的点）。
        let drop_text = match &self.last_drop {
            Some(r) if r.count > 0 => match &r.sample {
                Some(name) => format!("{} · {}", r.count, name),
                None => r.count.to_string(),
            },
            // 还没拖过 / 收到 0 个：直接把提示语当值显示，等于告诉用户"往这儿拖"。
            _ => self.i18n.t(keys::DROP_HINT).to_string(),
        };
        let drop_items = self
            .i18n
            .labeled(&[(keys::DROP_LABEL, drop_text)]);

        // 命令列表由表生成——**不是手写几个 div**。
        // 加一条命令只需在 core 的 `CommandId` 里加变体，这里一行都不用改。
        //
        // ⚠ `cx.listener(...)` 必须在 `map` 外层能借到 `cx` 的地方调：
        // 一旦写进 `move` 闭包内部，`cx` 会被搬走，后面就没得用了。
        let command_elements: Vec<_> = self
            .commands
            .rows()
            .iter()
            // 只显示当前作用域下可用的命令。将来文件夹页与文本页都有"复制"，
            // 同屏只会出现其中一条——因为同一时刻只有一个页面登记着。
            .filter(|row| ScopeRegistry::allows(cx, self.sessions.active(), row.id))
            .map(|row| {
                let id = row.id;
                let name = self.i18n.t(id.name_key()).to_string();
                let binding = row.binding.clone();
                // 名称列宽来自上次的现场（默认值来自度量）。固定列宽让两列对齐，
                // 也让"改一个数看界面变"这件事有东西可看。
                let name_w = self.column_width(
                    crate::VIEW_COMMAND_LIST,
                    crate::COL_NAME,
                    metrics.cmd_name_width.value(),
                );
                let handler = cx.listener(
                    move |this: &mut Shell,
                          _ev: &MouseDownEvent,
                          _window: &mut Window,
                          cx: &mut Context<Shell>| {
                        this.run_command(id, cx);
                        cx.notify();
                    },
                );
                div()
                    .flex()
                    .flex_row()
                    .gap(px(metrics.gap.value()))
                    .child(
                        div()
                            .w(px(name_w))
                            // 列宽是固定的（对齐用），但字体族可换——宋体/雅黑在同字号下
                            // 比 Segoe UI 宽。不截断的话文字会盖到右边的键位列上。
                            // 旧栈那次"换英文字体后按钮失控、最后靠缩写"就是这个：
                            // **固定宽度 + 可变字体度量**。
                            .text_ellipsis()
                            .text_size(px(content_size))
                            .font_family(content_family.clone())
                            .text_color(rgb(theme.color(Role::Accent)))
                            .child(name),
                    )
                    .child(
                        div()
                            .text_size(px(mono))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(binding),
                    )
                    .on_mouse_down(MouseButton::Left, handler)
            })
            .collect();

        let mut body = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(metrics.gap.value()))
            .child(
                div()
                    .text_size(px(theme.font_size(FontRole::Heading)))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(self.title.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(metrics.gap.value() / 2.0))
                    .children(icon_cells),
            )
            .child(
                div()
                    .text_size(px(small))
                    .child(Self::kv_row(session_items, theme, metrics)),
            )
            .child(
                div()
                    .text_size(px(small))
                    .child(Self::kv_row(cfg_items, theme, metrics)),
            )
            .child(
                div()
                    .text_size(px(small))
                    .child(Self::kv_row(metric_items, theme, metrics)),
            )
            .child(self.task_row(theme, metrics, small, cx))
            .child(
                div()
                    .text_size(px(small))
                    .child(Self::kv_row(drop_items, theme, metrics)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(metrics.gap.value() / 2.0))
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(self.i18n.t(keys::CMD_TITLE).to_string()),
                    )
                    .children(command_elements),
            )
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextDisabled)))
                    .child(self.i18n.t(keys::CMD_HINT).to_string()),
            );

        // 回主界面的出口。放在这一页里而不是只靠菜单：
        // 从菜单进得来、却找不到路出去，是很典型的一类"我进了个不知道哪儿的页"。
        let back = self.back_home_link(theme, small, cx);
        body = body.child(back);

        body.into_any_element()
    }

    /// 自检页底部的「返回主界面」。
    fn back_home_link(&self, theme: Theme, small: f32, cx: &mut Context<Self>) -> AnyElement {
        let handler = cx.listener(
            move |this: &mut Shell,
                  _ev: &MouseDownEvent,
                  _window: &mut Window,
                  cx: &mut Context<Shell>| {
                this.run_command(CommandId::BackHome, cx);
                cx.notify();
            },
        );
        div()
            .text_size(px(small))
            .text_color(rgb(theme.color(Role::Accent)))
            .child(self.i18n.t(keys::BACK_HOME).to_string())
            .on_mouse_down(MouseButton::Left, handler)
            .into_any_element()
    }
}
