//! **配置管理页**：导入 JSON / 导出 JSON / 恢复全部默认。
//!
//! 三件事都是动作、不是配置项（没有键），所以不挂 `option_view::VIEWS`，
//! 由本页整块自绘；结果走选项窗底栏的 `notice`（与其它页同一条通道）。
//!
//! 约定：
//! - 导入导出都只动**当前工作副本**（与其它选项页一致），点「应用」才生效、写盘；
//! - 文件对话框必须走后台（同步弹会重入 gpui 借用），与「日志目录」的「浏览…」同一套；
//! - 导出的是**当前工作副本**（含未应用的改动），导入失败时一项都不改。

use super::*;

impl OptionsWindow {
    pub(super) fn manage_page(
        &self,
        cx: &mut Context<Self>,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let gap = metrics.gap.value();

        let import_click = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             window: &mut Window,
             cx: &mut Context<OptionsWindow>| {
                this.start_import_config(window, cx);
            },
        );
        let export_click = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             window: &mut Window,
             cx: &mut Context<OptionsWindow>| {
                this.start_export_config(window, cx);
            },
        );
        let reset_click = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<OptionsWindow>| {
                this.reset_all(cx);
            },
        );

        let import_row = manage_row(
            theme,
            small,
            gap,
            self.i18n.t(keys::OPT_MANAGE_IMPORT).to_string(),
            self.i18n.t(keys::OPT_NOTE_MANAGE_IMPORT).to_string(),
            manage_button(
                theme,
                self.i18n.t(keys::OPT_MANAGE_IMPORT_BTN).to_string(),
                import_click,
            ),
        );
        let export_row = manage_row(
            theme,
            small,
            gap,
            self.i18n.t(keys::OPT_MANAGE_EXPORT).to_string(),
            self.i18n.t(keys::OPT_NOTE_MANAGE_EXPORT).to_string(),
            manage_button(
                theme,
                self.i18n.t(keys::OPT_MANAGE_EXPORT_BTN).to_string(),
                export_click,
            ),
        );
        let reset_row = manage_row(
            theme,
            small,
            gap,
            self.i18n.t(keys::OPT_MANAGE_RESET_ALL).to_string(),
            self.i18n.t(keys::OPT_NOTE_MANAGE_RESET_ALL).to_string(),
            manage_button(
                theme,
                self.i18n.t(keys::OPT_MANAGE_RESET_BTN).to_string(),
                reset_click,
            ),
        );

        div()
            .flex()
            .flex_col()
            .gap(px(gap / 2.0))
            .w_full()
            .child(import_row)
            .child(export_row)
            .child(reset_row)
            .into_any()
    }

    /// 弹系统「打开」对话框，读回 JSON 文本后套进工作副本。
    fn start_import_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker_busy {
            return;
        }
        self.picker_busy = true;
        let owner = crate::hwnd_of(window);
        cx.spawn(async move |this, cx| {
            let picked: Option<Result<String, String>> = cx
                .background_executor()
                .spawn(async move {
                    let path = pc_platform::picker::pick_file(owner)?;
                    Some(std::fs::read_to_string(&path).map_err(|e| e.to_string()))
                })
                .await;
            let _ = this.update(cx, |win, cx| {
                win.picker_busy = false;
                match picked {
                    Some(Ok(text)) => win.import_config_text(&text),
                    Some(Err(e)) => win.set_notice_with(
                        keys::OPT_MANAGE_IMPORT_FAILED,
                        vec![e],
                    ),
                    None => {} // 用户取消：什么都不说
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 把一份 JSON 文本导入工作副本；成功/失败都写底栏结果。
    fn import_config_text(&mut self, text: &str) {
        match self.config.import_json(text) {
            Ok(n) => {
                // 导入可能改了多行框（可比较的文本类型）与主题草稿：按新值重灌，
                // 旧草稿留着会在「应用」时盖回导入的内容。
                self.editing = None;
                self.edit_buf.clear();
                self.ext_synced.clear();
                self.open_select = None;
                self.theme_drafts.clear();
                self.clear_theme_transient();
                self.set_notice_with(keys::OPT_MANAGE_IMPORT_OK, vec![n.to_string()]);
            }
            Err(e) => self.set_notice_with(keys::OPT_MANAGE_IMPORT_FAILED, vec![e]),
        }
    }

    /// 弹系统「另存为」对话框，把当前工作副本写成 JSON。
    fn start_export_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker_busy {
            return;
        }
        self.picker_busy = true;
        // 多行框（可比较的文本类型）平时只在点「应用」时才写回工作副本；
        // 导出前先收进来，否则"当前界面里的值"会缺这一项。
        let exts = self.ext_field.read(cx).text();
        let _ = self.config.set("text.exts", &exts);
        let owner = crate::hwnd_of(window);
        let json = self.config.export_json();
        cx.spawn(async move |this, cx| {
            let saved: Option<Result<String, String>> = cx
                .background_executor()
                .spawn(async move {
                    let path = pc_platform::picker::pick_save_file(
                        owner,
                        "plaincompare-config.json",
                        "json",
                    )?;
                    let res = pc_platform::atomic_write(std::path::Path::new(&path), &json)
                        .map(|()| path)
                        .map_err(|e| e.to_string());
                    Some(res)
                })
                .await;
            let _ = this.update(cx, |win, cx| {
                win.picker_busy = false;
                match saved {
                    Some(Ok(path)) => {
                        win.set_notice_with(keys::OPT_MANAGE_EXPORT_OK, vec![path])
                    }
                    Some(Err(e)) => {
                        win.set_notice_with(keys::OPT_MANAGE_EXPORT_FAILED, vec![e])
                    }
                    None => {} // 用户取消
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// 配置管理页的按钮（统一底子 + 自己的点击处理）。
fn manage_button(
    theme: Theme,
    label: String,
    on: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    crate::foundation::button::button_base(theme, true)
        .child(label)
        .on_mouse_down(MouseButton::Left, on)
        .into_any()
}

/// 配置管理页的一行：左边「标题 + 说明」，右边按钮，底部细分隔线。
fn manage_row(
    theme: Theme,
    small: f32,
    gap: f32,
    label: String,
    note: String,
    button: AnyElement,
) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(gap))
        .w_full()
        .pb(px(small * 0.45))
        .border_b_1()
        .border_color(rgb(theme.color(Role::Divider)))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(small * 0.2))
                .flex_1()
                .min_w(px(0.0))
                .child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(label),
                )
                .child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextSecondary)))
                        .child(note),
                ),
        )
        .child(div().flex_none().child(button))
        .into_any()
}
