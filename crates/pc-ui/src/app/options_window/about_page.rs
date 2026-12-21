//! **关于页**：名称 / 版本 / 构建日期与 commit、一句话简介、帮助 / 技术手册 / 许可 / 第三方 PDF、
//! 项目主页、下载地址（GitHub Releases）、支持项目（微信 / 支付宝收款码）、QQ 群号（复制）。
//!
//! 整页自绘（不挂 `option_view::VIEWS`），只读、没有配置键，也没有「恢复本页默认值」。
//! 资源在 exe 同级的 `resources/about/`（安装后是 `{app}\resources\about\`）；缺文件时
//! 底栏报「文件缺失」，不崩溃。作者邮箱不公开（有事在群里找）。
//!
//! 第一版去掉「官方网站」（暂无官网）；下载地址固定指向 GitHub Releases。
//! 链接只调 `ShellExecuteW`（`pc_platform::open`），程序不联网、不下载、不做版本比较。

use super::*;

const HOMEPAGE_URL: &str = "https://github.com/wenrunzelin/Plain-Compare";
const DOWNLOAD_URL: &str = "https://github.com/wenrunzelin/Plain-Compare/releases";
const HELP_PDF: &str = "PlainCompare-Help-0.1.0-zh-CN.pdf";
const TECH_PDF: &str = "PlainCompare-TechManual-0.1.0-zh-CN.pdf";
const LICENSE_PDF: &str = "PlainCompare-License-0.1.0.pdf";
const THIRD_PARTY_PDF: &str = "PlainCompare-ThirdPartyLicenses-0.1.0.pdf";
const QQ_GROUP: &str = "724835925";

impl OptionsWindow {
    pub(super) fn about_page(
        &self,
        cx: &mut Context<Self>,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let gap = metrics.gap.value();
        let text_primary = rgb(theme.color(Role::TextPrimary));
        let text_secondary = rgb(theme.color(Role::TextSecondary));

        let meta_line = self.i18n.f(
            keys::ABOUT_META,
            &[
                env!("CARGO_PKG_VERSION").to_string(),
                env!("PLAINCOMPARE_BUILD_DATE").to_string(),
                env!("PLAINCOMPARE_COMMIT").to_string(),
            ],
        );

        // ---- 名称 / 版本 / 构建信息（一行）----
        let header = div()
            .flex()
            .flex_col()
            .gap(px(small * 0.2))
            .child(
                div()
                    .text_size(px(theme.font_size(FontRole::Heading)))
                    .text_color(text_primary)
                    .child("Plain Compare"),
            )
            .child(
                div()
                    .text_size(px(small))
                    .text_color(text_secondary)
                    .child(meta_line),
            );

        // ---- 简介 ----
        let tagline = div()
            .text_size(px(small))
            .text_color(text_primary)
            .child(self.i18n.t(keys::ABOUT_TAGLINE).to_string());

        // ---- 六个按钮排成一排：帮助 / 技术手册 / 许可 / 第三方 PDF、项目主页、下载地址 ----
        let mut links = div().flex().flex_row().gap(px(gap)).w_full();
        for (label_key, file) in [
            (keys::ABOUT_HELP, HELP_PDF),
            (keys::ABOUT_TECH, TECH_PDF),
            (keys::ABOUT_LICENSE, LICENSE_PDF),
            (keys::ABOUT_THIRD_PARTY, THIRD_PARTY_PDF),
        ] {
            let click = cx.listener(
                move |this: &mut OptionsWindow,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<OptionsWindow>| {
                    this.about_open_pdf(cx, file);
                },
            );
            links = links.child(about_button(
                theme,
                self.i18n.t(label_key).to_string(),
                click,
            ));
        }
        for (label_key, url) in [
            (keys::ABOUT_HOMEPAGE, HOMEPAGE_URL),
            (keys::ABOUT_DOWNLOAD, DOWNLOAD_URL),
        ] {
            let click = cx.listener(
                move |this: &mut OptionsWindow,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<OptionsWindow>| {
                    this.about_open_url(cx, url);
                },
            );
            links = links.child(about_button(
                theme,
                self.i18n.t(label_key).to_string(),
                click,
            ));
        }

        // ---- 支持项目：说明 + 两张收款码（不放大、白底）----
        let about_dir = pc_platform::paths::about_dir();
        let qr_wechat = about_qr(
            theme,
            small,
            about_dir.join("donate-wechat.png"),
            self.i18n.t(keys::ABOUT_WECHAT).to_string(),
        );
        let qr_alipay = about_qr(
            theme,
            small,
            about_dir.join("donate-alipay.png"),
            self.i18n.t(keys::ABOUT_ALIPAY).to_string(),
        );
        let support = div()
            .flex()
            .flex_col()
            .gap(px(small * 0.3))
            .child(
                div()
                    .text_size(px(small))
                    .text_color(text_primary)
                    .child(self.i18n.t(keys::ABOUT_SUPPORT_TITLE).to_string()),
            )
            .child(
                div()
                    .text_size(px(small))
                    .text_color(text_secondary)
                    .child(self.i18n.t(keys::ABOUT_SUPPORT_NOTE).to_string()),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(gap))
                    .child(qr_wechat)
                    .child(qr_alipay),
            );

        // ---- QQ 群：号 + 复制 ----
        let qq_click = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<OptionsWindow>| {
                this.about_copy_qq(cx);
            },
        );
        let qq_row = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(gap))
            .w_full()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap))
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(text_primary)
                            .child(self.i18n.t(keys::ABOUT_QQ_TITLE).to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(text_secondary)
                            .child(QQ_GROUP),
                    ),
            )
            .child(about_button(
                theme,
                self.i18n.t(keys::ABOUT_QQ_COPY).to_string(),
                qq_click,
            ));

        let license_note = div()
            .text_size(px(small))
            .text_color(text_secondary)
            .child(self.i18n.t(keys::ABOUT_LICENSE_NOTE).to_string());

        div()
            .flex()
            .flex_col()
            .gap(px(gap))
            .w_full()
            .child(header)
            .child(tagline)
            .child(links)
            .child(support)
            .child(qq_row)
            .child(license_note)
            .into_any()
    }

    fn about_open_pdf(&mut self, cx: &mut Context<Self>, name: &'static str) {
        let path = pc_platform::paths::about_dir().join(name);
        if !path.is_file() {
            self.set_notice_with(
                keys::ABOUT_FILE_MISSING,
                vec![path.display().to_string()],
            );
        } else if let Err(e) = pc_platform::open::open_path(&path) {
            self.set_notice_with(keys::ABOUT_OPEN_FAILED, vec![e]);
        }
        cx.notify();
    }

    fn about_open_url(&mut self, cx: &mut Context<Self>, url: &'static str) {
        if let Err(e) = pc_platform::open::open_url(url) {
            self.set_notice_with(keys::ABOUT_OPEN_FAILED, vec![e]);
        }
        cx.notify();
    }

    fn about_copy_qq(&mut self, cx: &mut Context<Self>) {
        if pc_platform::clipboard::write_text(QQ_GROUP) {
            self.set_notice_with(keys::ABOUT_QQ_COPIED, Vec::new());
        } else {
            self.set_notice_with(keys::ABOUT_OPEN_FAILED, vec!["clipboard".to_string()]);
        }
        cx.notify();
    }
}

/// 关于页的按钮（统一底子 + 自己的点击处理）。
fn about_button(
    theme: Theme,
    label: String,
    on: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    crate::foundation::button::button_base(theme, true)
        .child(label)
        .on_mouse_down(MouseButton::Left, on)
        .into_any()
}

/// 一张收款码（140×140，不放大、白底）；文件缺失时画占位块，不崩溃。
fn about_qr(
    theme: Theme,
    small: f32,
    path: std::path::PathBuf,
    caption: String,
) -> AnyElement {
    let image: AnyElement = if path.is_file() {
        gpui::img(path)
            .w(px(120.0))
            .h(px(120.0))
            .into_any()
    } else {
        div()
            .flex()
            .items_center()
            .justify_center()
            .w(px(120.0))
            .h(px(120.0))
            .rounded(px(6.0))
            .bg(rgb(theme.color(Role::Surface)))
            .text_size(px(small))
            .text_color(rgb(theme.color(Role::TextSecondary)))
            .child("?")
            .into_any()
    };
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(small * 0.2))
        .child(image)
        .child(
            div()
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextSecondary)))
                .child(caption),
        )
        .into_any()
}
