//! **统一按钮外观**（2026-12-18 搭档定：全软件按钮统一成「白底 + 边框 + 强调色字」）。
//!
//! 只有底色/边框/圆角/内边距/字号/字色这一份；点击监听由调用方按自己的上下文补，
//! 避免每个窗口各写一遍样式，改一处忘两处，界面上有的像按钮有的像链接。

use gpui::*;
use pc_core::{FontRole, Role};

use crate::Theme;

/// 按钮底子：Surface 底、1px Border 边框、`rounded_md`、`px_3` / `py_1`、Small 字号、
/// Accent 字色，可用时悬停变 `Hover` 底；禁用时字色 `TextDisabled` 且不挂悬停。
pub(crate) fn button_base(theme: Theme, enabled: bool) -> Div {
    let hover_bg = theme.color(Role::Hover);
    let base = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(theme.color(Role::Surface)))
        .border_1()
        .border_color(rgb(theme.color(Role::Border)))
        .text_size(px(theme.font_size(FontRole::Small)))
        .text_color(rgb(theme.color(if enabled {
            Role::Accent
        } else {
            Role::TextDisabled
        })));
    if enabled {
        base.hover(move |d| d.bg(rgb(hover_bg)))
    } else {
        base
    }
}
