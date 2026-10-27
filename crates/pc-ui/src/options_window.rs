//! 选项窗口：**独立窗口**，不是盖在主界面上的遮罩。
//!
//! ## 为什么独立
//!
//! 遮罩版只能挤在主窗口里（实测 620 宽），字小、页多、眼睛累。选项界面是
//! "一次性配置、长时间停留"的场景，值得一个自己的窗口：可以拉大、可以挪到副屏、
//! 关掉不影响主界面。
//!
//! ## 它是什么、不是什么
//!
//! 它是**入口**：显示当前值、把用户的选择传回去。合法性由配置模块判
//! （`ConfigService::set`），它自己不做第二套校验。
//!
//! ## 控件形态由呈现表决定
//!
//! 每行用什么控件，看 `option_view::Widget`——下拉 / 步进 / 复选框 / 只读 / 表格。
//! gpui 0.2.2 没有现成的输入框，所以文本类标"暂不可改"（要 IME，M6 做）。
//! 这不是偷懒：给一个点不动的假输入框，比明说"暂时不行"更让人恼火。

use gpui::*;
use pc_core::lang::{keys, LangPack};
use pc_core::option_spec::{self, ValueKind};
use pc_core::{ConfigService, DumpState, FontRole, Role, Settings};

use crate::i18n::I18n;
use crate::option_view::{self, Widget, PAGES};
use crate::{Metrics, Shell, Theme};

/// 编辑一格文本时，一个按键该干什么。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditAction {
    /// 回车：提交这一格。
    Commit,
    /// Esc：放弃这一格。
    Cancel,
    /// 草稿变了（打字 / 退格）。
    Changed,
    /// 不关心（修饰键、功能键）。
    Ignored,
}

/// 处理编辑态下的一个按键。
///
/// **抽成纯函数是为了能测**：键盘事件在自动化环境里合成不出来，
/// 但"按了这些键之后草稿该是什么"完全可以用单测钉死。
/// "事件到不到得了"由 gpui 负责——它与 Esc/Enter 走同一条路径，那两条已经验过。
pub fn edit_key(buf: &mut String, key: &str, key_char: Option<&str>) -> EditAction {
    match key {
        "enter" => EditAction::Commit,
        "escape" => EditAction::Cancel,
        "backspace" => {
            buf.pop();
            EditAction::Changed
        }
        _ => match key_char {
            // `key_char` 是"真能打出来的字符"（考虑 Shift 与键盘布局），
            // `key` 只是键帽上印的字。取前者才不会把 Shift+S 记成 "shift-s"。
            Some(c) if !c.is_empty() && !c.chars().any(|ch| ch.is_control()) => {
                buf.push_str(c);
                EditAction::Changed
            }
            _ => EditAction::Ignored,
        },
    }
}

/// 选项窗口的视图。
pub struct OptionsWindow {
    /// 工作副本：改动先落这里，点「应用」才回到主窗口。
    config: ConfigService,
    /// 撤销点：打开窗口或上次应用时的样子。
    baseline: Settings,
    /// 当前页下标。
    page: usize,
    /// 底部一行结果（语言键）。
    notice: Option<&'static str>,
    /// 哪个下拉展开着。
    open_select: Option<&'static str>,
    /// 正在编辑哪个文本项（`None` = 没在编辑）。
    editing: Option<&'static str>,
    /// 编辑中的草稿。**不直接改配置**：回车才提交，Esc 丢弃。
    edit_buf: String,
    /// 字体列表的滚动位置。
    ///
    /// 必须自己持一个：不给 `track_scroll` 时 gpui 内部自己管滚动状态，
    /// 实测展开时列表不从顶部开始（第一项莫名是 Corbel）——
    /// A/B 开头的字体被滚出视野，用户会以为列表里根本没有 Arial。
    font_scroll: ScrollHandle,
    /// 系统已安装的字体族（首次渲染时枚举一次）。
    ///
    /// 字体这项**必须给列表让人选**：用户不知道机器上装了什么，
    /// 手打拼错一个字，系统会静默回退到默认字体——界面上"看起来没变"，
    /// 他会以为是程序的问题。
    font_list: Option<Vec<String>>,
    i18n: I18n,
    /// 主窗口：点「应用」把新配置交回去。
    ///
    /// 用 weak：主窗口先关掉时这里不该把它撑住。
    shell: WeakEntity<Shell>,
    focus_handle: FocusHandle,
}

impl OptionsWindow {
    pub fn new(
        config: ConfigService,
        shell: WeakEntity<Shell>,
        lang: LangPack,
        focus_handle: FocusHandle,
    ) -> Self {
        let baseline = config.effective().clone();
        Self {
            config,
            baseline,
            page: 0,
            notice: None,
            open_select: None,
            editing: None,
            edit_buf: String::new(),
            font_list: None,
            font_scroll: ScrollHandle::new(),
            i18n: I18n::new(lang),
            shell,
            focus_handle,
        }
    }

    fn theme(&self) -> Theme {
        Theme::from_settings(self.config.effective())
    }

    /// 当前工作副本里的界面字体族。
    ///
    /// **读工作副本而不是主窗口的**：将来字体项能改时，改一下这里就跟着变，
    /// 不用等点「应用」。现在字体项是只读的，等于显示配置值。
    fn ui_family(&self) -> SharedString {
        self.config.effective().ui.font_ui_family.clone().into()
    }

    fn metrics(&self) -> Metrics {
        Metrics::new(&self.theme(), crate::Density::from_name(&self.config.effective().ui.density))
    }

    fn value(&self, key: &str) -> String {
        self.config.get(key).unwrap_or_default()
    }

    /// 改一个值：走配置模块的 `set`（它会校验），失败就提示并保持原值。
    fn set_value(&mut self, key: &str, value: &str) {
        match self.config.set(key, value) {
            Ok(()) => self.notice = None,
            Err(_) => self.notice = Some(keys::OPT_ILLEGAL),
        }
    }

    /// 步进：选择类循环、数字类加减、开关取反。
    fn step(&mut self, key: &str, delta: i32) {
        let Some(spec) = option_spec::spec(key) else {
            return;
        };
        let cur = self.value(key);
        let next = match spec.kind {
            ValueKind::Choice(values) => {
                let n = values.len() as i32;
                let idx = values
                    .iter()
                    .position(|v| v.eq_ignore_ascii_case(&cur))
                    .unwrap_or(0) as i32;
                values[((idx + delta).rem_euclid(n)) as usize].to_string()
            }
            ValueKind::Int { min, max } => {
                let v: i64 = cur.parse().unwrap_or(min);
                (v + delta as i64).clamp(min, max).to_string()
            }
            ValueKind::Number { min, max, step } => {
                let v: f64 = cur.parse().unwrap_or(min as f64);
                let nv = v + (delta as f64) * step as f64;
                format!("{:.1}", nv.clamp(min as f64, max as f64))
            }
            ValueKind::Bool => (cur != "true").to_string(),
            ValueKind::Text { .. } | ValueKind::Hidden => return,
        };
        self.set_value(key, &next);
    }

    /// 点「应用」：先把改动写盘（回调由主窗口提供），再回传主窗口。
    fn apply(&mut self, cx: &mut Context<Self>) {
        if !option_spec::differs(&self.baseline, self.config.effective()) {
            self.notice = Some(keys::OPT_UNCHANGED);
            cx.notify();
            return;
        }
        self.baseline = self.config.effective().clone();
        self.notice = Some(keys::OPT_CHANGED);

        // 把新配置交给主窗口：它会重建主题、度量、语言，并写盘。
        if let Some(shell) = self.shell.upgrade() {
            let cfg = self.config.clone();
            shell.update(cx, |shell, cx| {
                shell.adopt_config(cfg);
                cx.notify();
            });
        }
        cx.notify();
    }

    fn revert(&mut self, cx: &mut Context<Self>) {
        // 撤销 = 用基线重建一份配置服务（`boot(None)` 拿到默认，再逐项设回去）。
        let mut fresh = ConfigService::boot(None);
        let mut failed = 0;
        for (k, v) in self.baseline.flatten() {
            if option_spec::spec(k).map(|s| s.kind != ValueKind::Hidden).unwrap_or(false)
                && fresh.set(k, &v).is_err()
            {
                failed += 1;
            }
        }
        // 键位表是表结构，单值接口设不进去，单独带过来
        let mut settings = fresh.effective().clone();
        settings.keymap = self.baseline.keymap.clone();
        // 用一份"已就位"的服务替换：boot 之后再逐项 set，等价于把基线搬回来
        self.config = fresh;
        for (k, v) in settings.flatten() {
            if k == "log.sources" || k == "format" {
                continue;
            }
            let _ = self.config.set(k, &v);
        }
        self.notice = Some(keys::OPT_UNCHANGED);
        if failed > 0 {
            self.notice = Some(keys::OPT_ILLEGAL);
        }
        cx.notify();
    }

    // ---------- 控件 ----------

    fn select_row(
        &self,
        cx: &mut Context<Self>,
        key: &'static str,
        label: String,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let value = self.value(key);
        let shown = option_view::choice_label(key, &value)
            .map(|k| self.i18n.t(k).to_string())
            .unwrap_or(value.clone());
        let is_open = self.open_select == Some(key);

        let toggle = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                this.open_select = if this.open_select == Some(key) {
                    None
                } else {
                    Some(key)
                };
                cx.notify();
            },
        );

        let mut col = div().flex().flex_col().gap(px(2.0)).w_full();
        col = col.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(metrics.gap.value()))
                .child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(label),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(rgb(theme.color(Role::SurfaceAlt)))
                        .border_1()
                        .border_color(rgb(theme.color(Role::Border)))
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(shown)
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextSecondary)))
                                .child(if is_open { "▴" } else { "▾" }),
                        )
                        .on_mouse_down(MouseButton::Left, toggle),
                ),
        );

        if is_open {
            // 就地展开一列：比浮层简单，也不会盖住别的行（M1 够用）。
            let mut list = div().flex().flex_col().gap(px(2.0)).pl(px(small * 1.5));
            for v in option_view::choices_of(key) {
                let label = option_view::choice_label(key, v)
                    .map(|k| self.i18n.t(k).to_string())
                    .unwrap_or_else(|| v.to_string());
                let selected = value.eq_ignore_ascii_case(v);
                let pick = cx.listener(
                    move |this: &mut OptionsWindow,
                          _ev: &MouseDownEvent,
                          _w: &mut Window,
                          cx: &mut Context<OptionsWindow>| {
                        this.set_value(key, v);
                        this.open_select = None;
                        cx.notify();
                    },
                );
                let mut item = div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(if selected {
                        Role::Accent
                    } else {
                        Role::TextPrimary
                    })))
                    .child(label)
                    .on_mouse_down(MouseButton::Left, pick);
                if selected {
                    item = item.bg(rgb(theme.color(Role::Selection)));
                }
                list = list.child(item);
            }
            col = col.child(list);
        }

        col.into_any()
    }

    fn stepper_row(
        &self,
        cx: &mut Context<Self>,
        key: &'static str,
        label: String,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let value = self.value(key);
        let dec = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                this.step(key, -1);
                cx.notify();
            },
        );
        let inc = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                this.step(key, 1);
                cx.notify();
            },
        );
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(metrics.gap.value()))
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .px_2()
                            .rounded_md()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child("−")
                            .on_mouse_down(MouseButton::Left, dec),
                    )
                    .child(
                        div()
                            .min_w(px(56.0))
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextPrimary)))
                            .child(value),
                    )
                    .child(
                        div()
                            .px_2()
                            .rounded_md()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child("+")
                            .on_mouse_down(MouseButton::Left, inc),
                    ),
            )
            .into_any()
    }

    fn checkbox_row(
        &self,
        cx: &mut Context<Self>,
        key: &'static str,
        label: String,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let on = self.value(key) == "true";
        // 两个元素都要接点击，而 `listener` 返回闭包（不 Copy）——
        // 同一个闭包用两次会被编译器拦下。各建一个，逻辑相同。
        let mark_listener = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                let next = if this.value(key) == "true" { "false" } else { "true" };
                this.set_value(key, next);
                cx.notify();
            },
        );
        let text_listener = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                let next = if this.value(key) == "true" { "false" } else { "true" };
                this.set_value(key, next);
                cx.notify();
            },
        );
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(metrics.gap.value()))
            .child(
                div()
                    .w(px(small * 1.1))
                    .h(px(small * 1.1))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(theme.color(Role::Border)))
                    .bg(rgb(theme.color(if on { Role::Accent } else { Role::Surface })))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::Surface)))
                    .child(if on { "✓" } else { "" })
                    .on_mouse_down(MouseButton::Left, mark_listener),
            )
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(label)
                    .on_mouse_down(MouseButton::Left, text_listener),
            )
            .into_any()
    }

    /// 字体下拉：选项来自系统已安装字体。
    fn font_select_row(
        &self,
        cx: &mut Context<Self>,
        key: &'static str,
        label: String,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let value = self.value(key);
        let is_open = self.open_select == Some(key);

        let toggle = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                if this.open_select == Some(key) {
                    this.open_select = None;
                } else {
                    this.open_select = Some(key);
                    // 展开时滚到当前值：字体列表几百项，当前值按字母序可能排在最后，
                    // 不滚过去用户得自己翻——他会以为当前值不在列表里。
                    let cur = this.value(key);
                    if let Some(idx) = this
                        .font_list
                        .as_ref()
                        .and_then(|v| v.iter().position(|f| f.eq_ignore_ascii_case(&cur)))
                    {
                        // 立刻滚没用：这时列表还没布局，`scroll_to_item` 拿不到项的位置。
                        // 推到下一帧——那一帧列表已经画出来，滚才有目标。
                        // `defer` 的闭包只拿得到 `App`，所以要带上自己的 entity 句柄。
                        let me = cx.entity();
                        cx.defer(move |cx| {
                            me.update(cx, |this, cx| {
                                this.font_scroll.scroll_to_item(idx);
                                cx.notify();
                            });
                        });
                    }
                }
                cx.notify();
            },
        );

        let mut col = div().flex().flex_col().gap(px(2.0)).w_full();
        col = col.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(metrics.gap.value()))
                .child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(label),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px_2()
                        .py_1()
                        .min_w(px(180.0))
                        .rounded_md()
                        .bg(rgb(theme.color(Role::SurfaceAlt)))
                        .border_1()
                        .border_color(rgb(theme.color(Role::Border)))
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(if value.is_empty() {
                            "(default)".to_string()
                        } else {
                            value.clone()
                        })
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextSecondary)))
                                .child(if is_open { "▴" } else { "▾" }),
                        )
                        .on_mouse_down(MouseButton::Left, toggle),
                ),
        );

        if is_open {
            // 限高 + 真滚动：几百个字体必须能翻到底，不能靠"只显示前 24 个"糊弄。
            //
            // 滚动位置自己管（`font_scroll`）：不给 `track_scroll` 时 gpui 内部自己记，
            // 实测展开时第一项莫名是 Corbel —— A/B 开头的字体被滚出视野。
            let fonts = self.font_list.as_deref().unwrap_or(&[]);
            let viewport_h = (small * 14.0).max(160.0);
            let row_h = small * 1.9;
            let content_h = (fonts.len().max(1) as f32) * row_h;
            // thumb 高度按"可视/内容"比例，夹在 24 到整个视口之间。
            let thumb_h = (viewport_h * viewport_h / content_h).clamp(24.0, viewport_h);
            // `Pixels / Pixels` 直接得 f32（gpui 就这么实现的），不用取内部字段。
            // `Size` 的纵向叫 height 而不是 y。
            let max_off = self.font_scroll.max_offset().height;
            let ratio = if max_off > px(0.0) {
                (-(self.font_scroll.offset().y / max_off)).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let thumb_top = (viewport_h - thumb_h) * ratio;

            let mut list = div()
                .id("font-list")
                .flex()
                .flex_col()
                .gap(px(1.0))
                .pr(px(6.0))
                .max_h(px(viewport_h))
                .overflow_y_scroll()
                .track_scroll(&self.font_scroll);

            if fonts.is_empty() {
                list = list.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextDisabled)))
                        // 枚举不到系统字体时说清楚，而不是给个空列表。
                        .child("(no fonts found)"),
                );
            }

            for fam in fonts {
                let selected = value.eq_ignore_ascii_case(fam);
                let pick_name = fam.clone();
                let pick = cx.listener(
                    move |this: &mut OptionsWindow,
                          _ev: &MouseDownEvent,
                          _w: &mut Window,
                          cx: &mut Context<OptionsWindow>| {
                        this.set_value(key, &pick_name);
                        this.open_select = None;
                        cx.notify();
                    },
                );
                let mut item = div()
                    .px_2()
                    // 列表项用它**自己的字体**渲染：选之前就能看见长什么样。
                    .font_family(fam.clone())
                    .py_1()
                    .rounded_md()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(if selected {
                        Role::Accent
                    } else {
                        Role::TextPrimary
                    })))
                    .child(fam.clone())
                    .on_mouse_down(MouseButton::Left, pick);
                if selected {
                    item = item.bg(rgb(theme.color(Role::Selection)));
                }
                list = list.child(item);
            }

            // 滚动条：gpui 没有公开的滚动条元素，自己画一条轨 + 一个 thumb。
            // M1 只做"看得到、看得出位置"，拖动留到 M6（滚轮已经能翻到底）。
            let bar = div()
                .relative()
                .w(px(4.0))
                .h(px(viewport_h))
                .rounded_full()
                .bg(rgb(theme.color(Role::Divider)))
                .child(
                    div()
                        .absolute()
                        .top(px(thumb_top))
                        .w_full()
                        .h(px(thumb_h))
                        .rounded_full()
                        .bg(rgb(theme.color(Role::TextSecondary))),
                );

            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(4.0))
                    .pl(px(small * 1.5))
                    .child(div().flex_1().child(list))
                    .child(bar),
            );
        }

        col.into_any()
    }

    /// 文本项：平时是一行值（可点），点了变成输入框。
    ///
    /// 只用键盘的 ASCII 输入：字体名与路径都是英文。中文要等 IME 组字（M6），
    /// 那时把这里换成真正的输入控件即可，呈现表不用动。
    fn text_row(
        &self,
        cx: &mut Context<Self>,
        key: &'static str,
        label: String,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let value = self.value(key);
        let editing = self.editing == Some(key);

        let start = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                // 切换到这一项：把当前值灌进草稿，别让上一次的半截字串留着。
                this.editing = Some(key);
                this.edit_buf = this.value(key);
                this.open_select = None;
                cx.notify();
            },
        );

        let right = if editing {
            // 编辑态：框 + 草稿 + 光标。光标用一个竖线字符，M1 不做闪烁。
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .px_2()
                .py_1()
                .min_w(px(180.0))
                .rounded_md()
                .bg(rgb(theme.color(Role::Surface)))
                .border_1()
                .border_color(rgb(theme.color(Role::Accent)))
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextPrimary)))
                .child(self.edit_buf.clone())
                .child(
                    div()
                        .text_color(rgb(theme.color(Role::Accent)))
                        .child("|"),
                )
        } else {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .px_2()
                .py_1()
                .rounded_md()
                .bg(rgb(theme.color(Role::SurfaceAlt)))
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .text_size(px(small))
                .child(
                    div()
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(if value.is_empty() {
                            "—".to_string()
                        } else {
                            value
                        }),
                )
                .on_mouse_down(MouseButton::Left, start)
        };

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(metrics.gap.value()))
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(label),
            )
            .child(right)
            .into_any()
    }

    fn readonly_row(
        &self,
        key: &'static str,
        label: String,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(metrics.gap.value()))
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextDisabled)))
                    // 空值显示成「—」：留白会让人以为控件没渲染出来。
                    .child({
                        let v = self.value(key);
                        if v.is_empty() { "—".to_string() } else { v }
                    })
                    .child(
                        div()
                            .child(format!("· {}", self.i18n.t(keys::OPT_M6_ONLY))),
                    ),
            )
            .into_any()
    }

    /// 键位表：一行一个命令。M1 只读显示，改键要输入框（M6）。
    fn key_table(&self, theme: Theme, metrics: Metrics, small: f32) -> AnyElement {
        let keymap = &self.config.effective().keymap;
        let mut rows = div().flex().flex_col().gap(px(metrics.gap.value() / 2.0));
        for id in pc_core::CommandId::ALL {
            let binding = keymap
                .get(id.key())
                .cloned()
                .unwrap_or_else(|| id.default_binding().to_string());
            rows = rows.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(metrics.gap.value()))
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextPrimary)))
                            .child(self.i18n.t(id.name_key()).to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(theme.font_size(FontRole::Mono)))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(binding),
                    ),
            );
        }
        rows.into_any()
    }

    /// 空壳页的"缺什么"。
    fn pending_block(&self, page: &str, theme: Theme, metrics: Metrics, small: f32) -> AnyElement {
        let mut col = div().flex().flex_col().gap(px(metrics.gap.value() / 2.0));
        for (what, when) in option_view::pending_of(page) {
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(metrics.gap.value()))
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(self.i18n.t(what).to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextDisabled)))
                            .child(self.i18n.t(when).to_string()),
                    ),
            );
        }
        col.into_any()
    }
}

impl Render for OptionsWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 字体列表只在首次渲染时枚举一次：枚举系统字体不算便宜，
        // 而它在一进程里不会变（装字体要重启程序才看得见，这点与其它软件一致）。
        if self.font_list.is_none() {
            let mut names = cx.text_system().all_font_names();
            // 以 `.` 开头的是 gpui / 系统的内部标识（`.SystemUIFont`、`.ZedMono`），
            // 不是用户能理解的字体名——列出来只会让人困惑，选了也没有意义。
            names.retain(|n| !n.starts_with('.'));
            names.sort_by_key(|n| n.to_lowercase());
            names.dedup();
            self.font_list = Some(names);
        }

        let theme = self.theme();
        let metrics = self.metrics();
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();
        let page_key = PAGES[self.page.min(PAGES.len() - 1)].key;

        // 左栏：八页
        let mut tabs = div().flex().flex_col().gap(px(2.0)).w(px(140.0));
        for (i, p) in PAGES.iter().enumerate() {
            let selected = i == self.page;
            let label = self.i18n.t(p.label_key).to_string();
            let pick = cx.listener(
                move |this: &mut OptionsWindow,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<OptionsWindow>| {
                    this.page = i;
                    this.open_select = None;
                    this.notice = None;
                    cx.notify();
                },
            );
            let mut tab = div()
                .px_2()
                .py_1()
                .rounded_md()
                .text_size(px(small))
                .text_color(rgb(theme.color(if selected {
                    Role::TextPrimary
                } else {
                    Role::TextSecondary
                })))
                .child(label)
                .on_mouse_down(MouseButton::Left, pick);
            if selected {
                tab = tab.bg(rgb(theme.color(Role::Selection)));
            }
            tabs = tabs.child(tab);
        }

        // 右栏：当前页的项，按呈现表逐行渲染
        let mut body = div().flex().flex_col().gap(px(gap)).flex_1();
        for v in option_view::views_of(page_key) {
            let label = self.i18n.t(v.label_key).to_string();
            body = body.child(match v.widget {
                Widget::Select => self.select_row(cx, v.key, label, theme, metrics, small),
                Widget::Stepper => self.stepper_row(cx, v.key, label, theme, metrics, small),
                Widget::Checkbox => self.checkbox_row(cx, v.key, label, theme, metrics, small),
                Widget::FontSelect => {
                    self.font_select_row(cx, v.key, label, theme, metrics, small)
                }
                Widget::Text => self.text_row(cx, v.key, label, theme, metrics, small),
                Widget::ReadOnly => self.readonly_row(v.key, label, theme, metrics, small),
                Widget::KeyTable => self.key_table(theme, metrics, small),
                // 按钮组 M6 才接（导入导出要文件对话框），先按待实现显示。
                Widget::Buttons => self.pending_block(page_key, theme, metrics, small),
            });
        }
        // 这一页还缺什么：**不管有没有字段都要显示**。
        // 只在空壳页显示的话，快捷键页（有表格）就漏了"改键还没做"这条——
        // 用户会以为改键本来就不支持，而不是"还没做"。
        let pending = option_view::pending_of(page_key);
        if !pending.is_empty() {
            body = body
                .child(
                    div()
                        .w_full()
                        .h(px(1.0))
                        .bg(rgb(theme.color(Role::Divider))),
                )
                .child(self.pending_block(page_key, theme, metrics, small));
        }

        let notice = self
            .notice
            .map(|k| self.i18n.t(k).to_string())
            .unwrap_or_else(|| self.i18n.t(keys::OPT_HINT).to_string());

        let apply = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<OptionsWindow>| {
                this.apply(cx);
            },
        );
        let revert = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<OptionsWindow>| {
                this.revert(cx);
            },
        );
        let close = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             w: &mut Window,
             _cx: &mut Context<OptionsWindow>| {
                let _ = this;
                w.remove_window();
            },
        );

        let btn = |label: String, theme: Theme| {
            div()
                .px_3()
                .py_1()
                .rounded_md()
                .bg(rgb(theme.color(Role::Surface)))
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::Accent)))
                .child(label)
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            // 选项窗口是**独立渲染树**：主窗口把字体族挂在根元素上，
            // 这里不挂就还是 gpui 的默认字体——改了界面字体，选项窗口不会跟着变。
            .font_family(self.ui_family())
            .gap(px(gap))
            .p_4()
            .bg(rgb(theme.color(Role::Surface)))
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(
                |this: &mut OptionsWindow,
                 ev: &KeyDownEvent,
                 w: &mut Window,
                 cx: &mut Context<OptionsWindow>| {
                    // 编辑态优先：这时 Enter 是「提交这一格」，不是「应用全部」，
                    // Esc 是「放弃这一格」，不是「关窗」——不分开处理会很难用。
                    if let Some(key) = this.editing {
                        // 逐键逻辑抽在 `edit_key` 里：纯函数，能单测。
                        // 键盘事件在自动化环境里合成不出来，所以那部分必须能脱离界面验证。
                        let action = edit_key(
                            &mut this.edit_buf,
                            &ev.keystroke.key,
                            ev.keystroke.key_char.as_deref(),
                        );
                        match action {
                            EditAction::Commit => {
                                let draft = this.edit_buf.clone();
                                this.set_value(key, &draft);
                                this.editing = None;
                            }
                            EditAction::Cancel => this.editing = None,
                            EditAction::Changed | EditAction::Ignored => {}
                        }
                        cx.notify();
                        return;
                    }

                    if ev.keystroke.key == "escape" {
                        let _ = this;
                        w.remove_window();
                    } else if ev.keystroke.key == "enter" {
                        this.apply(cx);
                    }
                },
            ))
            .child(
                div()
                    .text_size(px(theme.font_size(FontRole::Heading)))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(self.i18n.t(keys::OPT_TITLE).to_string()),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(gap * 2.0))
                    .flex_1()
                    .items_start()
                    .child(tabs)
                    .child(body),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(gap))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(notice),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(gap))
                            .child(
                                btn(self.i18n.t(keys::OPT_REVERT).to_string(), theme)
                                    .on_mouse_down(MouseButton::Left, revert),
                            )
                            .child(
                                btn(self.i18n.t(keys::OPT_APPLY).to_string(), theme)
                                    .on_mouse_down(MouseButton::Left, apply),
                            )
                            .child(
                                btn(self.i18n.t(keys::OPT_CLOSE).to_string(), theme)
                                    .on_mouse_down(MouseButton::Left, close),
                            ),
                    ),
            )
    }
}

impl Focusable for OptionsWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl DumpState for OptionsWindow {
    fn dump_state(&self) -> serde_json::Value {
        let page = &PAGES[self.page.min(PAGES.len() - 1)];
        serde_json::json!({
            "page": page.key,
            "page_label": page.label_key,
            "pages": PAGES.iter().map(|p| p.key).collect::<Vec<_>>(),
            "rows": option_view::views_of(page.key)
                .iter()
                .map(|v| serde_json::json!({
                    "key": v.key,
                    "label": v.label_key,
                    "widget": match v.widget {
                        Widget::Select => "select",
                        Widget::Stepper => "stepper",
                        Widget::Checkbox => "checkbox",
                        Widget::FontSelect => "fontselect",
                        Widget::Text => "text",
                        Widget::ReadOnly => "readonly",
                        Widget::KeyTable => "keytable",
                        Widget::Buttons => "buttons",
                    },
                    "value": self.config.get(v.key).unwrap_or_default(),
                }))
                .collect::<Vec<_>>(),
            "dirty": option_spec::differs(&self.baseline, self.config.effective()),
            "notice": self.notice,
        })
    }
}
