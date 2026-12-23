//! **精确比较窗渲染**（自 `exact_dialog.rs` 拆出，E7）：`Render for ExactDialogWindow`
//! 与表格/进度行/按钮绘制。

use super::*;
use crate::foundation::dialog_keys::{self, K_CANCEL, K_CLOSE};

impl Render for ExactDialogWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let small = theme.font_size(FontRole::Small);
        let gap = px(self.metrics.gap.value());
        let title = self.i18n.t(keys::EXACT_TITLE).to_string();
        window.set_window_title(&title);

        let table = self.table(small, cx);
        let summary = if self.txn.summary().is_empty() {
            None
        } else {
            Some(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(self.txn.summary().to_string()),
            )
        };
        let running = self.txn.running().is_some();
        let progress = running.then(|| self.progress_row(small, cx));

        let content = div()
            .flex()
            .flex_col()
            .gap(gap)
            .child(table)
            .children(summary)
            .children(progress)
            .into_any_element();

        let buttons = vec![
            self.button(
                K_CANCEL,
                self.i18n.t(keys::PROMPT_CANCEL).to_string(),
                running,
                cx,
                |this, cx, _w| {
                    this.cancel_running(cx);
                },
            ),
            self.button(
                K_CLOSE,
                self.i18n.t(keys::EXACT_CLOSE).to_string(),
                true,
                cx,
                |this, cx, window| {
                    this.close(window, cx);
                },
            ),
        ];

        let panel = crate::progress::dialog_panel(
            &theme,
            &self.metrics,
            &self.ui_family,
            title,
            content,
            buttons,
            Some(self.focus_handle.clone()),
        );
        div()
            .size_full()
            .on_key_down(cx.listener(
                |this: &mut Self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>| {
                    this.handle_key(ev, window, cx);
                },
            ))
            .child(panel)
    }
}

impl ExactDialogWindow {
    /// 那个 6×4 的表。
    fn table(&self, small: f32, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let row_h = small * 1.9;
        let file_w = (EXACT_W - crate::progress::DLG_PAD - COL_MODE - COL_RESULT) / 2.0;
        let widths = [COL_MODE, COL_RESULT, file_w, file_w];

        // 行样式：**只有横线、没有竖线**（搭档 2026-11-09 定）。
        //
        // 表格的竖线在"每格内容长短不一"的场合只会添噪声：这里四列都是文本，
        // 对齐靠列宽就够，竖线反而把视线切碎。横线保留——它是"这是一行"的唯一提示。
        // 底色三档：表头一档（比正文深一点，一眼看出是表头）、数据行隔行浅灰、其余留白。
        let row = |cells: Vec<AnyElement>, head: bool, stripe: bool| {
            let mut r = div()
                .flex()
                .flex_row()
                .items_center()
                // **最小高度，不是固定高度**：SHA-256 的 64 位十六进制折成两行，
                // 写死高度会让第二行压到下一行的字上（实测「11 字节」被压穿）。
                .min_h(px(row_h))
                .w_full()
                .border_b_1()
                .border_color(rgb(theme.color(if head {
                    Role::Border
                } else {
                    Role::GridLine
                })));
            if head {
                // 表头**多一条顶边**：它是整张表的上沿，没有它表头像浮在半空。
                r = r
                    .border_t_1()
                    .bg(rgb(theme.color(Role::SurfaceAlt)));
            } else if stripe {
                r = r.bg(rgb(theme.color(Role::ZebraBand)));
            }
            for (i, c) in cells.into_iter().enumerate() {
                // `items_center` + 单元格自己撑满高度：勾选框与文字在行内垂直居中，
                // 而 SHA-256 折成两行时那一格自己往下长。
                r = r.child(
                    div()
                        .flex()
                        .items_center()
                        .w(px(widths[i]))
                        .min_h(px(row_h))
                        .px_1()
                        .child(c),
                );
            }
            r
        };

        let text = |s: String, role: Role, size: f32| -> AnyElement {
            div()
                .text_size(px(size))
                .text_color(rgb(theme.color(role)))
                .whitespace_nowrap()
                .overflow_hidden()
                .child(s)
                .into_any_element()
        };

        // **不画外框**：外框是四条线，其中左右两条正是用户不要的竖线。
        // 表格的上下边界交给"每行的下边框"——最后一行那条就是表格的下沿。
        let mut body = div().flex().flex_col().w_full();

        // 表头
        body = body.child(row(
            vec![
                text(self.i18n.t(keys::EXACT_COL_MODE).to_string(), Role::TextSecondary, small),
                text(self.i18n.t(keys::EXACT_COL_RESULT).to_string(), Role::TextSecondary, small),
                text(self.i18n.t(keys::EXACT_COL_FILE1).to_string(), Role::TextSecondary, small),
                text(self.i18n.t(keys::EXACT_COL_FILE2).to_string(), Role::TextSecondary, small),
            ],
            true,
            false,
        ));

        // 比较对象那一行：两条绝对路径，**完整显示**（搭档 2026-11-09）。
        //
        // 裁掉尾巴是最糟的选择：用户来这里就是想知道"到底是哪个文件、在哪一层目录"，
        // 而被裁掉的恰恰是文件名——它才是唯一有信息量的部分。
        // 所以按**分隔符**折行：路径本来就一段一段的，在 `\` 后面断开读起来最自然。
        let path_cell = |path: &str| -> AnyElement {
            let mut col = div().flex().flex_col();
            for line in wrap_path(path, file_w - 10.0, small) {
                col = col.child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .whitespace_nowrap()
                        .child(line),
                );
            }
            col.into_any_element()
        };
        body = body.child(row(
            vec![
                text(self.i18n.t(keys::EXACT_ROW_SUBJECT).to_string(), Role::TextSecondary, small),
                div().into_any_element(),
                path_cell(&self.txn.paths()[0]),
                path_cell(&self.txn.paths()[1]),
            ],
            false,
            false,
        ));

        // 四行方式
        for method in ExactMethod::ORDER {
            let i = method.index();
            let checked = self.txn.checked()[i];
            let verdict = &self.txn.rows()[i];

            // ---- 第 1 列：勾选框 + 方式名 ----
            let label = if method.is_binary() {
                self.i18n.t(keys::EXACT_ROW_BINARY).to_string()
            } else {
                method.tag().to_string()
            };
            let box_role = if checked { Role::Accent } else { Role::Border };
            let fill = if checked { Role::Accent } else { Role::Surface };
            let tick = if checked { "✓" } else { "" };
            let on_click = cx.listener(
                move |this: &mut Self, _ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>| {
                    this.toggle_check(method, window, cx);
                },
            );
            let mode_cell = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(self.metrics.gap.value()))
                .on_mouse_down(MouseButton::Left, on_click)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(14.0)) // g8-ok: 勾选框方块 14px：符号尺寸，不随字号变
                        .h(px(14.0)) // g8-ok: 勾选框方块 14px
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(theme.color(box_role)))
                        .bg(rgb(theme.color(fill)))
                        // 勾号比正文小一档：它要落在 14px 的方框里，用正文字号会顶出去。
                        .text_size(px(small * 0.8))
                        .text_color(rgb(theme.color(Role::Surface)))
                        .child(tick),
                )
                .child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(label),
                )
                .into_any_element();

            // ---- 第 2 列：结果 ----
            // **没勾就留空**（只有勾了才有"结果"这件事要说）。
            let result_cell = if !checked {
                div().into_any_element()
            } else {
                let (txt, role) = match verdict.outcome() {
                    ExactOutcome::Idle => (String::new(), Role::TextSecondary),
                    ExactOutcome::Same => (
                        self.i18n.t(keys::EXACT_RESULT_SAME).to_string(),
                        Role::TextPrimary,
                    ),
                    ExactOutcome::Different => (
                        self.i18n.t(keys::EXACT_RESULT_DIFF).to_string(),
                        Role::Danger,
                    ),
                    ExactOutcome::Failed => (
                        self.i18n.t(keys::EXACT_RESULT_FAILED).to_string(),
                        Role::Warn,
                    ),
                    ExactOutcome::Cancelled => (
                        self.i18n.t(keys::EXACT_RESULT_CANCELLED).to_string(),
                        Role::TextSecondary,
                    ),
                };
                let txt = if verdict.outcome() == ExactOutcome::Idle && self.txn.running() == Some(method) {
                    self.i18n.t(keys::EXACT_COMPUTING_SHORT).to_string()
                } else {
                    txt
                };
                text(txt, role, small)
            };

            // ---- 第 3、4 列：值 ----
            // 二进制给文件大小；三档哈希给十六进制（长串折行，别裁掉后半截）。
            let mut value_cells = Vec::new();
            for (which, digest) in [&verdict.first, &verdict.second].into_iter().enumerate() {
                // 二进制那一行：两个值列给「**最后一个相同的字节位置 / 本文件总字节数**」
                // （搭档 2026-11-09 定，形如 `8000/9875`，精确到字节）。
                //
                // 那个"位置"就是**前面有多少个字节完全相同**——`first_offset` 本身就是它
                // （首个不同字节的 0 基偏移）。完全相同则等于总大小；第 0 个字节就不同则为 0。
                // 两侧文件大小不同时各报各的：分母是这一列自己那个文件，不是最大值。
                let value = match verdict.bin {
                    Some(d) if verdict.computed => {
                        let size = if which == 0 { d.size_a } else { d.size_b };
                        format!("{} / {}", same_bytes(&d, size), size)
                    }
                    _ => digest.hex.clone(),
                };
                let cell = if value.is_empty() {
                    div().into_any_element()
                } else if method.is_binary() {
                    text(value, Role::TextPrimary, small)
                } else {
                    // 折成两行：64 位十六进制一行放不下，裁掉后半截等于没给。
                    let mut col = div().flex().flex_col();
                    for line in wrap_hex(&value) {
                        col = col.child(
                            div()
                                .text_size(px(small))
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .whitespace_nowrap()
                                .child(line),
                        );
                    }
                    col.into_any_element()
                };
                value_cells.push(cell);
            }
            let v1 = value_cells.remove(0);
            let v2 = value_cells.remove(0);

            // 隔行浅灰：方法行按行序交替（比较对象那行占掉"第一行"，所以这里从 0 起）。
            let stripe = i % 2 == 0;
            body = body.child(row(vec![mode_cell, result_cell, v1, v2], false, stripe));
        }

        body.into_any_element()
    }

    /// 表下那一块：提示 + 进度条。
    fn progress_row(&self, small: f32, _cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let (file, done, total) = self.txn.progress().unwrap_or((0, 0, 0));
        let percent = if total > 0 {
            (done.saturating_mul(100) / total).min(100) as f32
        } else {
            0.0
        };
        let line = tf!(
            self.i18n,
            keys::EXACT_COMPUTING,
            file + 1,
            file_name(&self.txn.paths()[file.min(1)]),
            percent as u32
        );
        let width = EXACT_W - crate::progress::DLG_PAD;
        let filled = (width * percent / 100.0).max(0.0);

        div()
            .flex()
            .flex_col()
            .gap(px(self.metrics.gap.value() / 2.0))
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(line),
            )
            // 进度条**自己画**、不复用 `progress_block`：那块的三行文案是
            // 「已复制 x/y · 速度」，精确比较要的是「第几个文件 · 百分比」，
            // 硬塞进去会显示成"正在复制 0 字节"。
            .child(
                div()
                    .w(px(width))
                    .h(px(6.0)) // g8-ok: 进度条高 6px：视觉元素，不随字号变
                    .rounded_sm()
                    .bg(rgb(theme.color(Role::Border)))
                    .child(
                        div()
                            .w(px(filled))
                            .h_full()
                            .rounded_sm()
                            .bg(rgb(theme.color(Role::Accent))),
                    ),
            )
            .into_any_element()
    }

    /// 一个按钮（统一按钮外观见 `common::button::button_base`）；
    /// `enabled` 为假只变灰、不吃点击。
    fn button(
        &self,
        key: char,
        label: String,
        enabled: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Context<Self>, &mut Window) + 'static,
    ) -> AnyElement {
        let theme = self.theme;
        let base = crate::foundation::button::button_base(theme, enabled)
            .child(dialog_keys::label_element(key, &label, false));
        if !enabled {
            return base.into_any_element();
        }
        let handler = cx.listener(
            move |this: &mut Self,
                _ev: &MouseDownEvent,
                window: &mut Window,
                cx: &mut Context<Self>| {
                action(this, cx, window);
                cx.notify();
            },
        );
        base.on_mouse_down(MouseButton::Left, handler)
            .into_any_element()
    }
}
