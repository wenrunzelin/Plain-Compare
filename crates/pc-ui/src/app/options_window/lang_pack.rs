//! 常用页 · 语言包：与「界面语言」下拉放同一组。
//!
//! 两件事：
//! - **导出语言模板**：把当前正在用的整份文案（内置 + 外部覆盖合并后的结果）用系统
//!   「另存为」写成 `.lang`；文件头带 `language-tag` / `language-name`，改完可再导回。
//! - **导入语言文件**：选一个 `.lang`，校验后写进程序目录 `lang/<tag>.lang`，
//!   刷新语言下拉并选中它（点「应用」切换；若是当前正在用的语言则提示重启生效）。
//!
//! 文件对话框都走后台线程（同步弹会重入 gpui 借用），与配置管理/日志目录同一套。

use super::*;

impl OptionsWindow {
    /// 重新扫描程序目录 `lang/*.lang`（打开选项窗、切到常用页、导入之后各一次）。
    pub(super) fn refresh_external_langs(&mut self) {
        self.external_langs = pc_platform::lang_files::list_external();
    }

    /// 语言下拉的全部可选值：内置在前，外部语言按 tag 排在后面。
    /// 当前工作副本里的语言即使文件暂时不在列表里也保留（免得下拉显示成别的）。
    pub(super) fn language_choices(&self) -> Vec<String> {
        let mut out: Vec<String> = pc_core::lang::BUILTIN_TAGS
            .iter()
            .map(|s| s.to_string())
            .collect();
        for l in &self.external_langs {
            if !out.iter().any(|x| x == &l.tag) {
                out.push(l.tag.clone());
            }
        }
        let cur = self.config.effective().ui.language.clone();
        if pc_core::lang::valid_tag(&cur) && !out.iter().any(|x| x == &cur) {
            out.push(cur);
        }
        out
    }

    /// 语言在下拉/当前值里的显示名：内置用母语自称，外部用文件头 `language-name`。
    pub(super) fn language_label(&self, tag: &str) -> String {
        if let Some(n) = pc_core::lang::native_name(tag) {
            return n.to_string();
        }
        if let Some(l) = self.external_langs.iter().find(|l| l.tag == tag) {
            return l.name.clone();
        }
        tag.to_string()
    }

    /// 「语言包」那一行：左边标题，右边两个按钮，下面一句说明；底部细分隔线。
    pub(super) fn language_pack_block(
        &self,
        cx: &mut Context<Self>,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let gap = metrics.gap.value();
        let export_click = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             window: &mut Window,
             cx: &mut Context<OptionsWindow>| {
                this.start_export_lang(window, cx);
            },
        );
        let import_click = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             window: &mut Window,
             cx: &mut Context<OptionsWindow>| {
                this.start_import_lang(window, cx);
            },
        );
        let export_btn = crate::foundation::button::button_base(theme, true)
            .child(self.i18n.t(keys::OPT_LANG_PACK_EXPORT_BTN).to_string())
            .on_mouse_down(MouseButton::Left, export_click);
        let import_btn = crate::foundation::button::button_base(theme, true)
            .child(self.i18n.t(keys::OPT_LANG_PACK_IMPORT_BTN).to_string())
            .on_mouse_down(MouseButton::Left, import_click);

        div()
            .flex()
            .flex_col()
            .gap(px(small * 0.2))
            .w_full()
            .pb(px(small * 0.45))
            .border_b_1()
            .border_color(rgb(theme.color(Role::Divider)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(gap))
                    .w_full()
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextPrimary)))
                            .child(self.i18n.t(keys::OPT_LANG_PACK_LABEL).to_string()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(small * 0.5))
                            .flex_none()
                            .child(export_btn)
                            .child(import_btn),
                    ),
            )
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(self.i18n.t(keys::OPT_LANG_PACK_NOTE).to_string()),
            )
            .into_any()
    }

    /// 弹「另存为」把当前生效语言包写成 `.lang`。
    fn start_export_lang(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker_busy {
            return;
        }
        self.picker_busy = true;
        let owner = crate::hwnd_of(window);
        let pack = self.i18n.pack_clone();
        let tag = pack.tag().to_string();
        let text = pc_core::lang::export_pack_text(&pack);
        let default_name = format!("{tag}.lang");
        cx.spawn(async move |this, cx| {
            let saved: Option<Result<String, String>> = cx
                .background_executor()
                .spawn(async move {
                    let path = pc_platform::picker::pick_save_file(owner, &default_name, "lang")?;
                    let res = pc_platform::atomic_write(std::path::Path::new(&path), &text)
                        .map(|()| path)
                        .map_err(|e| e.to_string());
                    Some(res)
                })
                .await;
            let _ = this.update(cx, |win, cx| {
                win.picker_busy = false;
                match saved {
                    Some(Ok(path)) => {
                        win.set_notice_with(keys::OPT_LANG_PACK_EXPORT_OK, vec![path])
                    }
                    Some(Err(e)) => {
                        win.set_notice_with(keys::OPT_LANG_PACK_EXPORT_FAILED, vec![e])
                    }
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 弹「打开」选 `.lang`，读回后安装并选中。
    fn start_import_lang(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker_busy {
            return;
        }
        self.picker_busy = true;
        let owner = crate::hwnd_of(window);
        cx.spawn(async move |this, cx| {
            let picked: Option<Result<(String, String), String>> = cx
                .background_executor()
                .spawn(async move {
                    let path = pc_platform::picker::pick_file(owner)?;
                    Some(
                        std::fs::read_to_string(&path)
                            .map(|text| (path, text))
                            .map_err(|e| e.to_string()),
                    )
                })
                .await;
            let _ = this.update(cx, |win, cx| {
                win.picker_busy = false;
                match picked {
                    Some(Ok((path, text))) => win.import_lang_text(&path, &text),
                    Some(Err(e)) => win.set_notice_with(
                        keys::OPT_LANG_PACK_IMPORT_FAILED,
                        vec![e],
                    ),
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 把一份语言文件装进 `lang/<tag>.lang` 并在工作副本里选中它。
    fn import_lang_text(&mut self, source_path: &str, text: &str) {
        // 目标语言代码：优先文件头 `# language-tag:`，其次文件名（`fr-FR.lang` → `fr-FR`）。
        let meta = pc_core::lang::parse_meta(text);
        let stem = std::path::Path::new(source_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let tag = meta
            .tag
            .filter(|t| pc_core::lang::valid_tag(t))
            .or_else(|| pc_core::lang::valid_tag(stem).then(|| stem.to_string()));
        let Some(tag) = tag else {
            self.notice = Some(keys::OPT_LANG_PACK_MISSING_TAG);
            self.notice_args.clear();
            return;
        };
        let (map, _issues) = pc_core::lang::parse(text);
        if map.is_empty() {
            self.set_notice_with(
                keys::OPT_LANG_PACK_IMPORT_FAILED,
                vec!["no entries in file".to_string()],
            );
            return;
        }
        if let Err(e) = pc_platform::lang_files::install(&tag, text) {
            self.set_notice_with(keys::OPT_LANG_PACK_IMPORT_FAILED, vec![e]);
            return;
        }
        self.refresh_external_langs();
        let name = meta
            .name
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| self.language_label(&tag));
        let already_active = self.seen_effective.ui.language == tag;
        let _ = self.config.set("ui.language", &tag);
        self.open_select = None;
        if already_active {
            // 当前界面正在用这门语言：设置里的语言名没变，点「应用」不会触发重载。
            self.set_notice_with(
                keys::OPT_LANG_PACK_IMPORT_OK_CURRENT,
                vec![map.len().to_string()],
            );
        } else {
            self.set_notice_with(
                keys::OPT_LANG_PACK_IMPORT_OK,
                vec![name, map.len().to_string()],
            );
        }
    }
}
