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
//! 面板走 [`crate::progress::dialog_panel`]（标题 / 内容 / 底部按钮 / 焦点），
//! 与复制、粘贴、删除三个窗口同一套间距与底色。这里只负责"提示长什么样"。
//!
//! ## 按键
//!
//! - `Esc` / 关窗 = 取消（`PromptRequest::resolve` 把它翻成 `Dismissed`）；
//! - 回车 = **主按钮**（`buttons()` 的第一个，`is_primary` 保证唯一）。

use gpui::*;
use pc_core::lang::LangPack;
use pc_core::prompt::{PromptButton, PromptRequest};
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

        let buttons: Vec<AnyElement> = self
            .req
            .buttons()
            .iter()
            .map(|b| {
                let btn = *b;
                let color = if btn.is_primary() {
                    Role::Accent
                } else {
                    Role::TextSecondary
                };
                let label = self.i18n.t(btn.label_key()).to_string();
                div()
                    .px_3()
                    .py_1()
                    .rounded_sm()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(color)))
                    .child(label)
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
                    _ => {}
                }
            },
        ))
            .child(crate::progress::dialog_panel(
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

/// 一条提示按内容算出来的窗口尺寸（逻辑像素）。
///
/// 不做自适应测量：提示正文是一句话、附注最多几行，按字数**估**就够。
/// 估宽的规则：中文按一个字宽、ASCII 按 0.55 个字宽——提示里的句子多是中文，
/// 夹着半句英文或一条路径。
///
/// 宽度跟着文字走（最短 320，最长 560）：一句话的提示给 520 宽会右半边全空，
/// 看着像"还没画完"；短到 320 又会让路径这类长附注折成好几行。
pub(crate) fn window_size(body: &str, note: Option<&str>) -> (f32, f32) {
    const PAD: f32 = 32.0; // `dialog_panel` 的 `p_4()` 两边
    const FONT: f32 = 13.0; // `Small` 档
    const LINE: f32 = FONT * 1.5;
    let mut lines: Vec<&str> = Vec::new();
    for s in [body, note.unwrap_or("")] {
        lines.extend(s.lines().filter(|l| !l.is_empty()));
    }
    let em = |line: &str| -> f32 {
        line.chars()
            .map(|c| if c.is_ascii() { 0.55 } else { 1.0 })
            .sum()
    };
    let widest = lines.iter().map(|l| em(l)).fold(0.0_f32, f32::max);
    let w = (widest * FONT + PAD + 8.0).clamp(320.0, 560.0);
    // 按**定下来的宽度**折算行数才准：先算宽度、再算折几行。
    let per_line = ((w - PAD) / FONT).max(1.0);
    let rows: f32 = lines.iter().map(|l| (em(l) / per_line).ceil().max(1.0)).sum();
    // 上下内边距 + 正文 + 一排按钮（含它们之间的间距）。
    let h = PAD + rows * LINE + FONT * 2.4;
    // 上限 380 → 480：380 只放得下 16 行，而「路径无法访问」那种提示带上一条
    // 长路径就会顶到上限，按钮被窗底裁掉（2026-11-09 检查同类窗口时抬高）。
    (w, h.clamp(96.0, 480.0))
}
