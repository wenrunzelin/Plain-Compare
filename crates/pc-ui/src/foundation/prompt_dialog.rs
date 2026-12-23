//! 提示（消息 / 确认 / 输入）的**独立模态窗口**。
//!
//! ## 为什么不再是主窗里的浮层
//!
//! 早先是 `absolute().size_full()` + 底色的一层卡片：**整页铺满**，把表格、
//! 工具栏、状态栏全盖住。搭档 2026-11-08 两次提到这类东西"太强势"、
//! 要求"尽量减少全屏式提示，改用模态对话框"。
//!
//! 现在与复制 / 粘贴对话框同一个形态：独立小窗 + `modal::attach`（owner +
//! `EnableWindow(FALSE)`）。主界面**不变暗、不换脸**，用户还能看着自己刚才
//! 选的是哪几行——提示要回答的问题往往正是"你确定是这几行吗"。
//!
//! ## 与对话框的壳共用
//!
//! 面板走 [`crate::foundation::progress::dialog_panel`]（标题 / 内容 / 底部按钮 / 焦点），
//! 与复制、粘贴、删除三个窗口同一套间距与底色。这里只负责"提示长什么样"。
//!
//! ## 按键
//!
//! - `Esc` / 关窗 = 取消（`PromptRequest::resolve` 把它翻成 `Dismissed`）；
//! - 回车 = **主按钮**（`buttons()` 的第一个，`is_primary` 保证唯一）。

use gpui::*;
use pc_core::lang::LangPack;
use pc_core::prompt::{PromptButton, PromptKind, PromptRequest};
use pc_core::{DumpState, FontRole, Role};

use crate::i18n::I18n;
use crate::{Metrics, Shell, Theme};

pub(crate) struct PromptWindow {
    req: PromptRequest,
    i18n: I18n,
    theme: Theme,
    metrics: Metrics,
    ui_family: SharedString,
    focus_handle: FocusHandle,
    shell: WeakEntity<Shell>,
}

impl PromptWindow {
    /// 配置变更（主题 / 密度 / 字体）后由所属域控制器/门面转交新样式。
    pub(crate) fn set_style(&mut self, style: &crate::ViewStyle) {
        self.theme = style.theme;
        self.metrics = style.metrics;
        self.ui_family = style.ui_family.clone();
    }

    pub(crate) fn new(
        req: PromptRequest,
        pack: LangPack,
        theme: Theme,
        metrics: Metrics,
        ui_family: SharedString,
        focus_handle: FocusHandle,
        shell: WeakEntity<Shell>,
        cx: &mut Context<Self>,
    ) -> Self {
        // 首帧补一次重绘：布局完成后没有别的东西会触发第二次 render
        // （与复制窗口同一个理由）。
        let id = cx.entity().entity_id();
        cx.defer(move |app| app.notify(id));
        Self {
            req,
            i18n: I18n::new(pack),
            theme,
            metrics,
            ui_family,
            focus_handle,
            shell,
        }
    }

    /// 点了某个按钮：先翻成结果，再关窗，最后把结果交给 Shell。
    ///
    /// 顺序不能反：`resolve` 只读请求本身，关窗后 `self.req` 已经随视图一起没了。
    fn pick(&mut self, button: PromptButton, window: &mut Window, cx: &mut Context<Self>) {
        let req = self.req.clone();
        let result = req.resolve(button);
        let shell = self.shell.clone();
        window.remove_window();
        let _ = shell.update(cx, |shell, cx| {
            shell.on_prompt_result(req, result, cx);
        });
    }
}

impl DumpState for PromptWindow {
    /// 提示窗的状态快照。
    ///
    /// 与 `Shell::dump_prompt` 的区别：那一份读的是"请求"（`self.prompt`），
    /// 这一份是**真的开着的那个窗口**。判据要证明"窗口确实开出来了、且是这一条"，
    /// 只有请求那份证明不了（请求留在字段里、窗口可以没建起来）。
    fn dump_state(&self) -> serde_json::Value {
        serde_json::json!({
            "kind": self.req.kind.key(),
            "title_key": self.req.title_key,
            "body_key": self.req.body_key,
            "note": self.req.note,
            "buttons": self.req.buttons().iter().map(|b| b.label_key()).collect::<Vec<_>>(),
        })
    }
}

impl Focusable for PromptWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PromptWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let small = theme.font_size(FontRole::Small);
        let gap = px(self.metrics.gap.value());
        let title = self.i18n.t(self.req.title_key).to_string();
        window.set_window_title(&title);

        // 提示窗**与主界面同一档字号**（`Small`，状态栏 / 表格 / 菜单都是它），
        // 而且**不画面板标题**：
        //
        // - 标题栏已经写着这句话了，面板里再写一遍是同一句话紧挨着自己；
        // - 面板标题走 `Heading`（24），而主界面里**没有一处**用到 24 —— 于是提示
        //   成了整个程序里字号最大的一块，比它要提醒的那张表「大声」得多。
        //
        // 对话框（复制 / 粘贴 / 删除）仍然带面板标题：它们内容多、需要一眼分层。
        // 提示只有一两句话，分层交给标题栏。
        let mut content = div().flex().flex_col().gap(gap);
        if !self.req.body_key.is_empty() {
            content = content.child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(self.i18n.t(self.req.body_key).to_string()),
            );
        }
        if let Some(note) = &self.req.note {
            // 附注单独一栏：**不拼进句子**（`docs/CONVENTIONS.md` · 文案）。
            //
            // 字号与颜色都跟正文一样：附注装的是**用户要看的那条信息**
            // （失败原因、那条用不了的路径），不是脚注。早先给它 `Mono` 小字 + 灰色，
            // 结果最该被读到的一行成了全窗最弱的一行（2026-11-08 报）。
            content = content.child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(note.clone()),
            );
        }

        // **按钮要有按钮的样子**（2026-11-24 搭档实报：纯文字、比例不协调、"是/否"
        // 两个字显示不全、点击目标只有文字那么大）。
        //
        // 2026-12-18 统一按钮风格：与选项窗一致，走 `common::button::button_base`
        // （Surface 底 + Border 边框 + Accent 字），主/次不再靠填色分两套外观；
        // 回车仍触发第一颗（`buttons()` 主按钮），行为不在这里。
        // 按钮字母快捷键：有输入框的提示（Input）要 Alt+字母，其余直接按字母。
        let needs_alt = matches!(self.req.kind, PromptKind::Input);
        let buttons: Vec<AnyElement> = self
            .req
            .buttons()
            .iter()
            .map(|b| {
                let btn = *b;
                let label = self.i18n.t(btn.label_key()).to_string();
                crate::foundation::button::button_base(theme, true)
                    .child(crate::foundation::dialog_keys::label_element(
                        btn.accelerator(),
                        &label,
                        needs_alt,
                    ))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(
                            move |this: &mut Self,
                                  _ev: &MouseDownEvent,
                                  window: &mut Window,
                                  cx: &mut Context<Self>| {
                                this.pick(btn, window, cx);
                            },
                        ),
                    )
                    .into_any_element()
            })
            .collect();

        // 键盘挂在**外层**：`dialog_panel` 返回的是 `AnyElement`（已经装箱，
        // 没有再挂监听的口子）。外面包一层，焦点与按键都有地方落。
        // `Esc` = 取消，`回车` = 主按钮（`buttons()` 的第一颗）。
        div()
            .size_full()
            .on_key_down(cx.listener(
            |this: &mut Self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>| {
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        let cancel = this
                            .req
                            .buttons()
                            .iter()
                            .copied()
                            .find(|b| matches!(b, PromptButton::Cancel | PromptButton::No))
                            .unwrap_or(PromptButton::Cancel);
                        this.pick(cancel, window, cx);
                        cx.stop_propagation();
                    }
                    "enter" => {
                        if let Some(primary) = this.req.buttons().first().copied() {
                            this.pick(primary, window, cx);
                        }
                        cx.stop_propagation();
                    }
                    _ => {
                        let needs_alt = matches!(this.req.kind, PromptKind::Input);
                        if let Some(btn) = this
                            .req
                            .buttons()
                            .iter()
                            .copied()
                            .find(|b| {
                                crate::foundation::dialog_keys::matches(
                                    ev,
                                    b.accelerator(),
                                    needs_alt,
                                )
                            })
                        {
                            this.pick(btn, window, cx);
                            cx.stop_propagation();
                        }
                    }
                }
            },
        ))
            .child(crate::foundation::progress::dialog_panel(
                &theme,
                &self.metrics,
                &self.ui_family,
                // 空标题 = 不画面板标题行（`dialog_panel` 按空串跳过）。
                String::new(),
                content.into_any_element(),
                buttons,
                Some(self.focus_handle.clone()),
            ))
    }
}

/// 一条提示按内容算出来的**客户区**尺寸（逻辑像素）。
///
/// 不做自适应测量：提示正文是一句话、附注最多几行、按钮最多三颗，按字数**估**就够。
/// 估宽的规则：中文按一个字宽、ASCII 按 0.55 个字宽——提示里的句子多是中文，
/// 夹着半句英文或一条路径。
///
/// 三件事必须一起算（2026-12-18 搭档截图实报：三颗按钮的提示窗按钮被窗底裁半截）：
/// - **按钮排**也占宽：三颗按钮（如「保存并重新载入 / 放弃保存并重新载入 / 取消」）
///   总宽会超过按正文算出来的宽度，窗口宽度要按两者较大值取；
/// - **纵向**要按 `dialog_panel` 的真实排法算：上下 padding + 正文/附注 + 两处 gap
///   + 按钮实际高度（不是拍一个 30）；
/// - 返回的是**客户区**高度：开窗 bounds 传的是含标题栏的外框，调用方拿到句柄后
///   要按这个客户区高度再 `resize` 一次（`shell_prompt::show_prompt` 已做）。
pub(crate) fn window_size(
    body: &str,
    note: Option<&str>,
    buttons: &[String],
    font: f32,
    gap: f32,
) -> (f32, f32) {
    const PAD_X: f32 = 32.0; // `dialog_panel` 的 `p_4()` 两边
    const PAD_Y: f32 = 32.0; // `dialog_panel` 的 `p_4()` 上下
    const BTN_PAD_X: f32 = 26.0; // 按钮 `px_3`（12×2）+ 1px 边框
    const BTN_EXTRA: f32 = 10.0; // 估字宽的余量：宁宽勿把按钮文字裁掉

    let em = |line: &str| -> f32 {
        line.chars()
            .map(|c| if c.is_ascii() { 0.55 } else { 1.0 })
            .sum()
    };
    let text_w = |s: &str| em(s) * font;

    let mut body_lines: Vec<&str> = Vec::new();
    if !body.is_empty() {
        body_lines.extend(body.lines().filter(|l| !l.is_empty()));
    }
    let mut note_lines: Vec<&str> = Vec::new();
    if let Some(n) = note {
        note_lines.extend(n.lines().filter(|l| !l.is_empty()));
    }

    // 宽度：正文/附注最长行 与 按钮一排总宽 取较大者。
    let widest_text = body_lines
        .iter()
        .chain(note_lines.iter())
        .map(|l| text_w(l))
        .fold(0.0_f32, f32::max);
    let buttons_w: f32 = buttons
        .iter()
        .map(|l| text_w(l) + BTN_PAD_X + BTN_EXTRA)
        .sum::<f32>()
        + gap * buttons.len().saturating_sub(1) as f32;
    let w = (widest_text + PAD_X + 8.0)
        .max(buttons_w + PAD_X + 8.0)
        .clamp(320.0, 760.0);

    // 按**定下来的宽度**折算行数才准：先算宽度、再算折几行。
    let line_h = font * 1.5;
    let per_line = ((w - PAD_X) / font).max(1.0);
    let rows_of = |lines: &[&str]| -> f32 {
        lines
            .iter()
            .map(|l| (em(l) / per_line).ceil().max(1.0))
            .sum()
    };
    let body_rows = rows_of(&body_lines);
    let note_rows = rows_of(&note_lines);
    // `content` 是 flex col + gap：正文与附注各占一块，两块之间也有一个 gap。
    let content_h = (body_rows + note_rows) * line_h
        + if body_rows > 0.0 && note_rows > 0.0 { gap } else { 0.0 };

    // 按钮高：文字行高 + 上下 `py_1`（4×2）+ 上下边框（1×2）。
    let btn_h = line_h + 8.0 + 2.0;
    // `dialog_panel` 三块（content / 弹性空隙 / 按钮）之间有两个 gap。
    let h = PAD_Y + content_h + gap * 2.0 + btn_h + 8.0;
    // 上限 480：再长的附注宁可窗口顶天，也不要把按钮裁掉。
    (w, h.clamp(96.0, 480.0))
}

#[cfg(test)]
mod tests {
    use super::window_size;

    fn btns(labels: &[&str]) -> Vec<String> {
        labels.iter().map(|s| (*s).to_string()).collect()
    }

    /// 三颗长按钮的提示窗：宽度必须放得下按钮排，高度必须放得下正文 + 按钮。
    #[test]
    fn window_size_accounts_for_button_row() {
        let labels = btns(&["保存并重新载入", "放弃保存并重新载入", "取消"]);
        let (w, h) = window_size("当前文件左侧已修改，建议保存后再重新载入", None, &labels, 13.0, 8.0);
        // 三颗按钮本身需要约 360+，不能还停在 320 把按钮挤出窗。
        assert!(w >= 360.0, "宽度没算按钮排：{w}");
        // 单行正文 + 两处 gap + 按钮 + padding：客户区高度应明显大于旧的 96。
        assert!(h >= 100.0, "高度没算两处 gap/按钮：{h}");
    }

    /// 只有一颗短按钮的提示仍按正文定宽，且不超出上限。
    #[test]
    fn window_size_short_prompt_stays_compact() {
        let labels = btns(&["确定"]);
        let (w, h) = window_size("已完成", None, &labels, 13.0, 8.0);
        assert_eq!(w, 320.0);
        assert!(h >= 96.0 && h <= 480.0, "h={h}");
        let long_note = "C:/".to_string() + &"a".repeat(900);
        let (w2, h2) = window_size("标题", Some(&long_note), &labels, 13.0, 8.0);
        assert!(w2 <= 760.0 && h2 <= 480.0);
    }
}
