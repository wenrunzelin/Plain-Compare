//! **文本页工具栏**（自 `compare/text_page.rs` 提为 `text/toolbar.rs`，E7）：
//! 16 颗视图按钮 + 右端行号地址框（回车跳行/百分比），以及 `--dump-state` 的工具栏段。
//! 按钮点击走 `dispatch_in`（与菜单同一条命令路）；亮灭只读 `doc.text.filter` 与
//! `doc.rules().text.ignore_whitespace`。

use crate::Shell;
use crate::Theme;
use gpui::*;
use pc_core::lang::keys;
use pc_core::FontRole;
use pc_core::theme::Role;

impl Shell {
    // ------------------------------------------------------------ 新文本页工具栏（E6b）

    /// **文本页工具栏**（新视图 `TextView` 版）：16 颗按钮 + 右端行号地址框。
    ///
    /// 数据全部来自 `TextView/TextPage/ViewManager` 快照与 `doc.rules.text`（忽略空白）；
    /// 按钮点击仍走 `dispatch_in`（与菜单同一条命令路），不另开分支。旧 `text_toolbar`
    /// 保留给未退场的旧 `TextShell` 路径。
    pub(crate) fn text_view_toolbar(
        &self,
        view: &gpui::Entity<crate::view::TextView>,
        theme: Theme,
        metrics: crate::Metrics,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (ws_ignored, filter) = self
            .active_doc()
            .map(|d| (d.rules().text.ignore_whitespace, d.text_filter()))
            .unwrap_or((false, crate::view::TextFilter::All));
        let left_word = self.i18n.t(keys::HOME_LEFT).to_string();
        let right_word = self.i18n.t(keys::HOME_RIGHT).to_string();
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();
        let (addr_field, pending, addr_text, side_label) = {
            let tv = view.read(cx);
            let pg = tv.page();
            let vm = pg.view();
            let side = tv.addr_side();
            let row = vm.focus().map(|f| f.row).unwrap_or(0);
            let addr_text = tv.page().addr_text(row, side);
            let is_left = side == vm.shown()[0];
            (
                tv.addr_box(),
                tv.take_addr_focus(),
                addr_text,
                if is_left { left_word } else { right_word },
            )
        };
        // 焦点请求（`Ctrl+G`）：送进地址框并清空，接着敲数字就是新行号。
        if pending {
            let fh = addr_field.read(cx).focus_handle();
            window.focus(&fh);
            addr_field.update(cx, |f, cx| {
                f.set_text_with_caret(String::new(), Some(0), cx);
            });
        }
        // 没焦点时才回写当前地址，避免冲掉用户正在打的字。
        if !addr_field.read(cx).focus_handle().is_focused(window) {
            if let Some(a) = Some(addr_text.as_str()) {
                if addr_field.read(cx).text() != a {
                    addr_field.update(cx, |f, cx| f.set_text(a.to_string(), cx));
                }
            }
        }

        // 各按钮能不能点：与 dump 共用 `text_view_toolbar_enabled`（同一口径）。
        let enabled_flags = self.text_view_toolbar_enabled(cx);
        let mut tools: Vec<AnyElement> = Vec::with_capacity(VIEW_BAR.len());
        for (i, item) in VIEW_BAR.iter().enumerate() {
            let label = self.i18n.t(item.label).to_string();
            let active = view_bar_active(item.cmd, filter, ws_ignored);
            let enabled = enabled_flags.get(i).map(|(_, on)| *on).unwrap_or(true);
            tools.push(view_bar_button(label, *item, active, enabled, theme, cx));
        }

        // 「左 / 右」：地址框只看一行，两侧行号常不同，所以明示看哪一侧（点一下切换）。
        let side_view = view.clone();
        let side_btn = div()
            .flex_none()
            .h(px(small * 2.0))
            .px_1()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(gap * 0.25))
            .rounded(px(3.0))
            .border_1()
            .border_color(rgb(theme.color(Role::Border)))
            .bg(rgb(theme.color(Role::SurfaceAlt)))
            .text_size(px(small))
            .text_color(rgb(theme.color(Role::TextPrimary)))
            .cursor_pointer()
            .child(side_label)
            .child(
                div()
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child("\u{25be}"),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_this: &mut Shell, _ev, _w, cx| {
                    side_view.update(cx, |tv, cx| {
                        tv.flip_addr_side();
                        cx.notify();
                    });
                    cx.notify();
                }),
            );

        let enter_view = view.clone();
        let fk = addr_field.clone();
        let addr_widget = div()
            .flex_none()
            .w(px(small * 13.0))
            .h(px(small * 2.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(gap))
            .on_key_down(
                cx.listener(move |_this: &mut Shell, ev: &gpui::KeyDownEvent, _w, cx| {
                    if ev.keystroke.key.as_str() != "enter" {
                        return;
                    }
                    let raw = fk.read(cx).text();
                    enter_view.update(cx, |tv, cx| {
                        let side = tv.addr_side();
                        tv.page_mut().jump_addr(&raw, side);
                        cx.notify();
                    });
                    cx.notify();
                }),
            )
            .child(side_btn)
            .child(div().flex_1().min_w(px(0.0)).child(AnyView::from(addr_field)));

        div()
            .flex_none()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme.font_size(FontRole::Mono) * 0.2))
            .px(px(theme.font_size(FontRole::Mono) * 0.8))
            .py(px(theme.font_size(FontRole::Mono) * 0.35))
            .border_b_1()
            .border_color(rgb(theme.color(Role::Divider)))
            .children(tools)
            .child(div().flex_1())
            .child(addr_widget)
            .into_any_element()
    }

    /// 工具栏每颗按钮此刻可不可点（UI 灰态与 dump 共用这一份口径）：
    /// - 复制到右/左：**按鼠标落点所在栏**（点击后光标行/栏，不看鼠标掠过的临时行），
    ///   且该行两栏确实不同——两个方向互斥，同一时刻只会亮一颗；
    /// - 上/下一个差异：确实存在差异段；
    /// - 剪切/复制：有选区才谈得上；其余按钮恒可用。
    pub(crate) fn text_view_toolbar_enabled(
        &self,
        cx: &gpui::App,
    ) -> Vec<(&'static str, bool)> {
        let (copy_left_on, copy_right_on, nav_on, sel_on) =
            match self.active_doc().and_then(|d| d.text_view_ref()) {
                Some(v) => v.read(cx).page().toolbar_flags(),
                None => (false, false, false, false),
            };
        let flags = (copy_left_on, copy_right_on, nav_on, sel_on);
        VIEW_BAR
            .iter()
            .map(|item| {
                let on = crate::text::event::toolbar_cmd_enabled(item.cmd, flags);
                (item.cmd.key(), on)
            })
            .collect()
    }

    /// `dump_text_toolbar` 的新视图版：同一份 `VIEW_BAR` / `view_bar_active`。
    pub(crate) fn dump_text_view_toolbar(&self) -> serde_json::Value {
        let Some(doc) = self.active_doc() else {
            return serde_json::Value::Null;
        };
        if doc.text_view().is_none() {
            return serde_json::Value::Null;
        }
        let filter = doc.text_filter();
        let ws = doc.rules().text.ignore_whitespace;
        let items: Vec<serde_json::Value> = VIEW_BAR
            .iter()
            .map(|it| {
                serde_json::json!({
                    "cmd": it.cmd.key(),
                    "label": self.i18n.t(it.label),
                    "icon": it.icon.map(|i| i.key()),
                    "icon_tail": it.icon_tail,
                    "secondary": it.secondary,
                    "active": view_bar_active(it.cmd, filter, ws),
                })
            })
            .collect();
        serde_json::json!({
            "count": VIEW_BAR.len(),
            "items": items,
            "addr_owner": "toolbar",
        })
    }
}

/// 新文本页工具栏按钮（与旧 `text/page.rs::BAR` 同序，供新视图与 dump 共用）。
#[derive(Clone, Copy)]
struct ViewBarItem {
    cmd: pc_core::command::CommandId,
    label: &'static str,
    icon: Option<crate::paint::ToolIcon>,
    icon_tail: bool,
    secondary: bool,
}

const VIEW_BAR: &[ViewBarItem] = &[
    ViewBarItem { cmd: pc_core::command::CommandId::BackHome, label: keys::TOOL_HOME, icon: None, icon_tail: false, secondary: false },
    ViewBarItem { cmd: pc_core::command::CommandId::TextReload, label: keys::CMD_TEXT_RELOAD, icon: None, icon_tail: false, secondary: false },
    ViewBarItem { cmd: pc_core::command::CommandId::ToggleWsDiff, label: keys::CMD_TOGGLE_WS_DIFF, icon: None, icon_tail: false, secondary: true },
    ViewBarItem { cmd: pc_core::command::CommandId::FilterAll, label: keys::CMD_FILTER_ALL, icon: None, icon_tail: false, secondary: false },
    ViewBarItem { cmd: pc_core::command::CommandId::FilterDifferences, label: keys::CMD_FILTER_DIFF, icon: None, icon_tail: false, secondary: false },
    ViewBarItem { cmd: pc_core::command::CommandId::FilterSame, label: keys::CMD_FILTER_SAME, icon: None, icon_tail: false, secondary: false },
    ViewBarItem { cmd: pc_core::command::CommandId::FilterContext, label: keys::CMD_FILTER_CONTEXT, icon: None, icon_tail: false, secondary: false },
    ViewBarItem { cmd: pc_core::command::CommandId::PrevDifference, label: keys::CMD_PREV_DIFFERENCE, icon: None, icon_tail: false, secondary: false },
    ViewBarItem { cmd: pc_core::command::CommandId::NextDifference, label: keys::CMD_NEXT_DIFFERENCE, icon: None, icon_tail: false, secondary: false },
    ViewBarItem { cmd: pc_core::command::CommandId::TextCopyToRight, label: keys::CMD_COPY_ITEMS, icon: Some(crate::paint::ToolIcon::ArrowRight), icon_tail: true, secondary: false },
    ViewBarItem { cmd: pc_core::command::CommandId::TextCopyToLeft, label: keys::CMD_COPY_ITEMS, icon: Some(crate::paint::ToolIcon::ArrowLeft), icon_tail: false, secondary: false },
    ViewBarItem { cmd: pc_core::command::CommandId::FindText, label: keys::TOOL_FIND, icon: None, icon_tail: false, secondary: false },
    ViewBarItem { cmd: pc_core::command::CommandId::TextCut, label: keys::CMD_CUT_ITEMS, icon: None, icon_tail: false, secondary: false },
    ViewBarItem { cmd: pc_core::command::CommandId::TextCopy, label: keys::CMD_COPY_ITEMS, icon: None, icon_tail: false, secondary: false },
    ViewBarItem { cmd: pc_core::command::CommandId::TextPaste, label: keys::CMD_PASTE_ITEMS, icon: None, icon_tail: false, secondary: false },
    ViewBarItem { cmd: pc_core::command::CommandId::EditSession, label: keys::TOOL_EDIT_SESSION, icon: None, icon_tail: false, secondary: false },
];

fn view_bar_active(cmd: pc_core::command::CommandId, filter: crate::view::TextFilter, ws_ignored: bool) -> bool {
    use crate::view::TextFilter as F;
    match cmd {
        pc_core::command::CommandId::FilterAll => filter == F::All,
        pc_core::command::CommandId::FilterDifferences => filter == F::Diff,
        pc_core::command::CommandId::FilterSame => filter == F::Same,
        pc_core::command::CommandId::FilterContext => filter == F::Context,
        pc_core::command::CommandId::ToggleWsDiff => ws_ignored,
        _ => false,
    }
}

fn view_bar_button(
    label: String,
    item: ViewBarItem,
    active: bool,
    enabled: bool,
    theme: Theme,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let fg = if !enabled {
        theme.color(Role::TextDisabled)
    } else if active {
        theme.color(Role::Accent)
    } else if item.secondary {
        theme.color(Role::TextSecondary)
    } else {
        theme.color(Role::TextPrimary)
    };
    let font = theme.font_size(FontRole::Mono) * 0.92;
    let bg = if active {
        theme.color(Role::Hover)
    } else {
        theme.color(Role::Surface)
    };
    let icon = |_tail: bool| {
        item.icon.map(|k| {
            div()
                .flex_none()
                .child(crate::paint::tool_icon(k, fg, font * 0.9))
                .into_any_element()
        })
    };
    let mut body = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(font * 0.25))
        .px(px(font * 0.36))
        .py(px(font * 0.22))
        .rounded_sm()
        .bg(rgb(bg))
        .text_size(px(font))
        .text_color(rgb(fg));
    if item.icon_tail {
        body = body.child(label).children(icon(true));
    } else {
        body = body.children(icon(false)).child(label);
    }
    let cmd = item.cmd;
    if !enabled {
        return body.into_any_element();
    }
    body.cursor_pointer()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this: &mut Shell, _ev, w, cx| {
                this.dispatch_in(cmd, w, cx);
                cx.notify();
            }),
        )
        .into_any_element()
}
