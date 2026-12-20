//! 通用表单控件（从会话编辑窗抽出，2026-12-20）。
//!
//! 不认会话/文档模型：只吃文本、选中态、主题与点击回调。会话编辑窗与其它
//! 通用表单可复用同一套外观（像素与回调口径与抽出前逐字一致）。

use gpui::*;
use pc_core::Role;

use crate::Theme;

pub(crate) fn field_label(text: String, theme: Theme, small: f32, w: f32) -> AnyElement {
    div()
        .w(px(w))
        .flex_none()
        .text_size(px(small))
        .text_color(rgb(theme.color(Role::TextSecondary)))
        .child(text)
        .into_any()
}

/// 可点的文本格：`editing` 时显示草稿 + 光标。
///
/// `width = None` 表示"占满剩余宽度"（名称、路径这类长文本），
/// `Some(w)` 用于数字格（短、要固定宽，否则 +/− 按钮被推得老远）。
pub(crate) fn text_cell(
    value: String,
    editing: bool,
    buf: &str,
    theme: Theme,
    small: f32,
    width: Option<f32>,
    on_start: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let base = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(small * 0.15))
        .overflow_hidden()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .text_size(px(small));
    let sized = match width {
        Some(w) => base.w(px(w)).flex_none(),
        None => base.flex_1(),
    };
    if editing {
        sized
            .bg(rgb(theme.color(Role::Surface)))
            .border_color(rgb(theme.color(Role::Accent)))
            .text_color(rgb(theme.color(Role::TextPrimary)))
            .child(buf.to_string())
            .child(div().text_color(rgb(theme.color(Role::Accent))).child("|"))
            .into_any()
    } else {
        sized
            .bg(rgb(theme.color(Role::SurfaceAlt)))
            .border_color(rgb(theme.color(Role::Border)))
            .text_color(rgb(theme.color(Role::TextPrimary)))
            .child(if value.is_empty() {
                "—".to_string()
            } else {
                value
            })
            .on_mouse_down(MouseButton::Left, on_start)
            .into_any()
    }
}

/// 单选项：`( ) 文本`。选中时圆心填实；`enabled=false` 变淡且不可点。
pub(crate) fn radio_item(
    selected: bool,
    text: String,
    enabled: bool,
    theme: Theme,
    small: f32,
    on: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let fg = if !enabled {
        Role::TextDisabled
    } else if selected {
        Role::TextPrimary
    } else {
        Role::TextSecondary
    };
    let dot = if selected {
        div()
            .w(px(small * 0.5))
            .h(px(small * 0.5))
            .rounded_full()
            .bg(rgb(theme.color(if enabled {
                Role::Accent
            } else {
                Role::TextDisabled
            })))
            .into_any()
    } else {
        div().into_any()
    };
    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(small * 0.4))
        .child(
            div()
                .w(px(small))
                .h(px(small))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(rgb(theme.color(if selected {
                    Role::Accent
                } else {
                    Role::Border
                })))
                .child(dot),
        )
        .child(
            div()
                .text_size(px(small))
                .text_color(rgb(theme.color(fg)))
                .child(text),
        );
    if enabled {
        row = row.on_mouse_down(MouseButton::Left, on);
    }
    row.into_any()
}

/// 复选框。`enabled=false` 变淡且不可点。
pub(crate) fn check_item(
    checked: bool,
    text: String,
    theme: Theme,
    small: f32,
    on: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(small * 0.4))
        .child(
            div()
                .w(px(small))
                .h(px(small))
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .bg(rgb(theme.color(if checked {
                    Role::Accent
                } else {
                    Role::Surface
                })))
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::Surface)))
                .child(if checked { "✓" } else { "" }),
        )
        .child(
            div()
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextPrimary)))
                .child(text),
        )
        .on_mouse_down(MouseButton::Left, on)
        .into_any()
}

/// 数字格的加减按钮（与选项窗同一套外观）。
pub(crate) fn step_button(
    text: &'static str,
    theme: Theme,
    small: f32,
    on: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(small * 1.6))
        .h(px(small * 1.6))
        .rounded_md()
        .bg(rgb(theme.color(Role::SurfaceAlt)))
        .border_1()
        .border_color(rgb(theme.color(Role::Border)))
        .text_size(px(small))
        .text_color(rgb(theme.color(Role::Accent)))
        .child(text)
        .on_mouse_down(MouseButton::Left, on)
        .into_any()
}

/// 过滤页底部那一排小按钮（浏览… / 添加文件名 / 添加路径）。
///
/// 抽出来只为了一件事：**这三个按钮必须长得一样**。
/// 三处各写一遍样式，改一处忘两处，界面上就会出现"两个高一个矮"。
pub(crate) fn chip_button(
    label: String,
    theme: Theme,
    small: f32,
    on: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .flex_none()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme.color(Role::Border)))
        .text_size(px(small))
        .text_color(rgb(theme.color(Role::Accent)))
        .child(label)
        .on_mouse_down(MouseButton::Left, on)
        .into_any_element()
}
