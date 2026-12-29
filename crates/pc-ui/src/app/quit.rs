//! **退出闸（软件全局）**：文本保存都走后台写盘。
//! 退出软件前先问顶层登记管理处「还有没有未销号的阻塞项」——有就**暂缓退出**
//! （挡住这次关窗 / 不走退出），整窗换成一页**保存进度页**（无按钮、无快捷键），
//! 等登记方完成工作回来销号、登记处里再没有阻塞项时自动续退。
//!
//! 口径：
//! - **顶层只管登记管理处**（`app::work_desk::WorkDesk`）：在办工作由各层 / 各会话 /
//!   各模块自己挂号、自己销号；顶层不解包登记方的数据、不调会话页的能力。
//!   退出收尾（取消建表 / 清会话遗留备份）也是登记方把动作交到登记处，到点由
//!   登记处转告执行并销号；
//! - 判据是登记处的 `is_busy`（未销号的阻塞项，跨会话全局），不看「当前页」；
//! - 两个入口共用这一个闸：`CommandId::QuitApp`（菜单/快捷键退出）与主窗 `on_window_should_close`
//!   （X / Alt+F4）；选项窗、编辑窗等子窗不挂闸；
//! - 暂缓期间 `Shell::render` 早退只画进度页：正常界面不铺（没有可点/可聚焦的控件），
//!   `Shell::dispatch` 在 `pending` 时一律不执行（没有任何快捷键/命令可触发），`Esc` 也不取消；
//! - 进度页文案：标题「正在保存，保存完成后自动退出」+ 说明 + 每条在途写盘的「文件名 / 字节与百分比 /
//!   进度条」；总字节未知时走不定态滑条 `TXT_QUIT_SAVE_UNKNOWN`；
//!   进度由登记方写 `WorkProgress` 原子、80 ms 泵 `notify` 重画；
//! - 续退按来源区分：`QuitApp` → `cx.quit()`；`CloseWindow` → 真正把主窗关掉
//!   （走既有 `on_window_closed`：存现场 → `cx.quit()`）。

use gpui::*;
use pc_core::lang::keys;
use pc_core::{FontRole, Role};

use crate::app::work_desk::{QuitPhase, WorkDesk};
use crate::Shell;

/// 退出请求的来源（决定暂缓结束后怎么续退）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuitFlavor {
    /// 菜单/快捷键「退出」。
    QuitApp,
    /// 主窗关闭（X / Alt+F4）。
    CloseWindow,
}

impl QuitFlavor {
    /// dump 里的稳定名字。
    pub(crate) fn key(self) -> &'static str {
        match self {
            QuitFlavor::QuitApp => "quit_app",
            QuitFlavor::CloseWindow => "close_window",
        }
    }
}

/// 一次退出请求过闸的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuitGate {
    /// 放行（没有异步写盘在途）。
    Proceed,
    /// 暂缓（有写盘在途，已记下退出意图）；`fresh` = 第一次记（该写一行日志 / 起进度泵）。
    Deferred { fresh: bool },
}

/// 退出闸状态（纯状态机，不碰窗口/应用；可单测）。
#[derive(Debug, Default)]
pub(crate) struct ExitGuard {
    pending: Option<QuitFlavor>,
    quitting: bool,
    /// 累计暂缓过几次（诊断观测用）。
    deferred_count: u32,
}

impl ExitGuard {
    /// 收到一次退出请求：忙 → 记下意图并挡下（保留最先那次请求的来源）；不忙 → 放行。
    pub(crate) fn request(&mut self, flavor: QuitFlavor, busy: bool) -> QuitGate {
        if !busy {
            self.pending = None;
            self.quitting = true;
            return QuitGate::Proceed;
        }
        let fresh = self.pending.is_none();
        if fresh {
            self.pending = Some(flavor);
        }
        self.deferred_count = self.deferred_count.saturating_add(1);
        QuitGate::Deferred { fresh }
    }

    /// 写盘收尾后取退出意图：没记过 / 还有在途 → `None`；可以走 → `Some(来源)`（并标 `quitting`）。
    pub(crate) fn take_ready(&mut self, busy: bool) -> Option<QuitFlavor> {
        if busy || self.pending.is_none() {
            return None;
        }
        self.quitting = true;
        self.pending.take()
    }

    /// 已放行退出。
    pub(crate) fn is_quitting(&self) -> bool {
        self.quitting
    }

    /// 取走挂着的退出意图但不标退出（暂缓存续退时先清进度页，再交给控制器问脏页）。
    pub(crate) fn take_pending(&mut self) -> Option<QuitFlavor> {
        self.pending.take()
    }

    /// 还挂着未兑现的退出意图（暂缓期间 = 画全窗口保存进度页）。
    pub(crate) fn pending(&self) -> Option<QuitFlavor> {
        self.pending
    }

    /// 暂缓累计次数（诊断观测用）。
    pub(crate) fn deferred_count(&self) -> u32 {
        self.deferred_count
    }
}

/// 退出闸及进度页状态（挂在 `Shell::quit` 一个字段上：Shell 字段数棘轮只许降不许升，
/// 状态收成一个结构，不往 Shell 上散开多个字段）。
#[derive(Debug, Default)]
pub(crate) struct ExitState {
    /// 退出闸状态机。
    pub(crate) guard: ExitGuard,
    /// 顶层登记管理处：各层在办事项挂号 / 销号；退出闸与进度页只读它。
    pub(crate) desk: WorkDesk,
    /// 退出暂缓页的刷新泵是否在跑（80 ms 一拍：读原子进度 → notify → 重画进度页）。
    pump: bool,
    /// 刷新泵帧计数（不定态进度条滑动相位）。
    tick: u32,
}

impl Shell {
    /// 退出请求过闸：`true` = 现在可以走；`false` = 有未销号的阻塞项、已暂缓（首次挡下记一行日志 +
    /// 起进度泵 + 重画成全窗口保存进度页）。
    pub(crate) fn allow_quit_now(&mut self, flavor: QuitFlavor, cx: &mut Context<Self>) -> bool {
        // 「一收到退出请求就收尾」的挂号项（如取消在途建表）：转告登记方收尾并销号
        self.quit.desk.run_quit_phase(QuitPhase::OnQuitRequest);
        let busy = self.quit.desk.is_busy();
        // 写盘在途：直接过闸暂缓（进度页），不要这时弹脏页提示（保存完可能就干净了）；
        // 没有在途写盘但有脏栏待保存事务（已在登记处挂号）：由会话控制器弹确认框处置。
        if !busy
            && self.prompt.is_none()
            && crate::session::controller::prompt_pending_save_for_quit(self, flavor, cx)
        {
            cx.notify();
            return false;
        }
        match self.quit.guard.request(flavor, busy) {
            QuitGate::Proceed => {
                // 放行前收尾：转告登记方做「放行前收尾」的挂号项（如清会话遗留备份）并销号
                self.quit.desk.run_quit_phase(QuitPhase::BeforeExit);
                crate::trace::mark(format!("quit:proceed flavor={}", flavor.key()));
                true
            }
            QuitGate::Deferred { fresh } => {
                if fresh {
                    crate::trace::mark(format!("quit:deferred flavor={}", flavor.key()));
                    let line = self.i18n.t(keys::TXT_QUIT_WAIT_SAVES).to_string();
                    self.log_op(line);
                    self.start_quit_pump(cx);
                }
                cx.notify();
                false
            }
        }
    }

    /// 退出暂缓页的刷新泵：每 80 ms 读一次原子进度并让主窗重画（还没开始写时不定态滑条也在动）。
    fn start_quit_pump(&mut self, cx: &mut Context<Self>) {
        if self.quit.pump {
            return;
        }
        self.quit.pump = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(80))
                .await;
            let keep = this
                .update(cx, |shell, cx| {
                    if shell.quit.guard.pending().is_some() {
                        shell.quit.tick = shell.quit.tick.wrapping_add(1);
                        cx.notify();
                        true
                    } else {
                        shell.quit.pump = false;
                        false
                    }
                })
                .unwrap_or(false);
            if !keep {
                break;
            }
        })
        .detach();
    }

    /// 写盘收尾后（`finish_text_save_track` 末）调用：退出曾被暂缓且此刻已无写盘在途 → 续退。
    pub(crate) fn try_finish_quit(&mut self, cx: &mut Context<Self>) {
        if self.quit.guard.pending().is_none() || self.quit.desk.is_busy() {
            return;
        }
        // 写盘收尾、暂缓解除：先摘掉进度页状态，再走续退（脏页提示由 resume_quit 统一处置；
        // 若保存失败仍有脏栏，会在这里重新弹确认框而不是静默退出）。
        let Some(flavor) = self.quit.guard.take_pending() else {
            return;
        };
        self.resume_quit(flavor, cx);
    }

    /// **按来源续退**：`QuitApp` → `cx.quit()`；`CloseWindow` → 真正把主窗关掉
    /// （走既有 `on_window_closed`：存现场 → `cx.quit()`）。退出闸续退 / 脏页确认后共用。
    ///
    /// 退出前先让会话控制器处置登记处里的「待保存事务」：还有脏栏 → 弹确认框并先不退出；
    /// 全部保存成功 / 明确放弃 / 失败后放弃 → 事务销号，才真正放行。
    pub(crate) fn resume_quit(&mut self, flavor: QuitFlavor, cx: &mut Context<Self>) {
        if self.quit.desk.is_busy() {
            // 又起了新的写盘（例如刚确认保存）：按暂缓处理，等写完再续退。
            let fresh = self.quit.guard.pending().is_none();
            if fresh {
                let _ = self.quit.guard.request(flavor, true);
                crate::trace::mark(format!("quit:deferred flavor={}", flavor.key()));
                let line = self.i18n.t(keys::TXT_QUIT_WAIT_SAVES).to_string();
                self.log_op(line);
                self.start_quit_pump(cx);
            }
            cx.notify();
            return;
        }
        if self.prompt.is_none()
            && crate::session::controller::prompt_pending_save_for_quit(self, flavor, cx)
        {
            cx.notify();
            return;
        }
        self.finish_quit_now(flavor, cx);
    }

    /// 真正放行退出：跑放行前收尾挂号项 → 记 trace → 按来源退/关主窗。
    fn finish_quit_now(&mut self, flavor: QuitFlavor, cx: &mut Context<Self>) {
        // 暂缓解除 / 「放弃并退出」/ 保存后退出：续退前把登记处两类收尾挂号项都转告执行并销号
        // （保存期间可能刚留下备份，放行前收尾此时补上）
        self.quit.desk.settle_on_exit();
        crate::trace::mark(format!("quit:resume flavor={}", flavor.key()));
        match flavor {
            QuitFlavor::QuitApp => cx.quit(),
            QuitFlavor::CloseWindow => {
                // 找到主窗（按原生句柄比对）真正关掉：走既有 `on_window_closed` 存现场 → 退出。
                let main_hwnd = self.main_hwnd;
                let mut hit = false;
                for h in cx.windows() {
                    let _ = h.update(cx, |_view, window, _cx| {
                        if crate::hwnd_of(window) == main_hwnd {
                            window.remove_window();
                            hit = true;
                        }
                    });
                    if hit {
                        break;
                    }
                }
                if !hit {
                    cx.quit();
                }
            }
        }
    }

    /// **退出暂缓的全窗口页**（「霸道」整窗提示回来）：整窗只画这一页——
    /// 标题 + 说明（保存完成后自动退出）+ 每条在途写盘的文件名 / 字节与百分比 / 进度条。
    /// 没有任何按钮、不绑任何按键（不铺正常界面，也没有可聚焦控件；键盘/命令一律被拦住）。
    pub(crate) fn render_quit_saving(&self, _cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let gap = self.metrics.gap.value();
        let size = self.theme.font_size(FontRole::Body);
        let small = self.theme.font_size(FontRole::Small);
        let heading = self.theme.font_size(FontRole::Heading);
        let family = self.ui_family.clone();
        let bar_w = (size * 30.0).max(320.0);
        let bar_h = (size * 0.5).max(6.0);
        let tasks = self.quit.desk.progress_rows();
        let mut col = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(gap * 1.2))
            .child(
                div()
                    .text_size(px(heading))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(self.i18n.t(keys::TXT_QUIT_SAVE_TITLE).to_string()),
            )
            .child(
                div()
                    .text_size(px(size))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(self.i18n.t(keys::TXT_QUIT_SAVE_BODY).to_string()),
            );
        if tasks.is_empty() {
            // 挂在暂缓但进度表为空（瞬间）：只画不定态滑条，不给任何可点的东西
            col = col.child(quit_progress_bar(
                theme,
                bar_w,
                bar_h,
                None,
                self.quit.tick,
            ));
        } else {
            for row in tasks {
                let (name, done, total) = (row.name, row.done, row.total);
                let frac = if total > 0 {
                    let f = (done.min(total) as f64 / total as f64) as f32;
                    Some(f.clamp(0.0, 1.0))
                } else {
                    None
                };
                let status = match frac {
                    Some(f) => format!(
                        "{} / {} · {}%",
                        fmt_mb(done),
                        fmt_mb(total),
                        (f * 100.0).round() as u32
                    ),
                    None => self.i18n.t(keys::TXT_QUIT_SAVE_UNKNOWN).to_string(),
                };
                col = col
                    .child(
                        div()
                            .w(px(bar_w))
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .gap(px(gap))
                            .child(
                                div()
                                    .text_size(px(small))
                                    .text_color(rgb(theme.color(Role::TextSecondary)))
                                    .child(name),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(small))
                                    .text_color(rgb(theme.color(Role::TextSecondary)))
                                    .child(status),
                            ),
                    )
                    .child(quit_progress_bar(
                        theme,
                        bar_w,
                        bar_h,
                        frac,
                        self.quit.tick,
                    ));
            }
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .bg(rgb(theme.color(Role::Surface)))
            .font_family(family)
            .text_size(px(size))
            .text_color(rgb(theme.color(Role::TextPrimary)))
            .child(col)
            .into_any_element()
    }
}

fn fmt_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

/// 进度条：`frac = Some(0..1)` 确定态；`None` 不定态（一段 accent 滑条按 `tick` 往复）。
fn quit_progress_bar(
    theme: &crate::Theme,
    w: f32,
    h: f32,
    frac: Option<f32>,
    tick: u32,
) -> AnyElement {
    let track = div()
        .w(px(w))
        .h(px(h))
        .rounded(px(h / 2.0))
        .bg(rgb(theme.color(Role::Divider)))
        .overflow_hidden();
    let fill: AnyElement = match frac {
        Some(f) => div()
            .w(px((w * f.clamp(0.0, 1.0)).max(0.0)))
            .h(px(h))
            .rounded(px(h / 2.0))
            .bg(rgb(theme.color(Role::Accent)))
            .into_any_element(),
        None => {
            let seg = (w * 0.28).max(h * 2.0).min(w);
            let travel = (w - seg).max(0.0);
            // 一个来回的相位（0→1→0），滑条不至于瞬移
            let p = (tick as f32 * 0.04) % 2.0;
            let phase = if p <= 1.0 { p } else { 2.0 - p };
            div()
                .absolute()
                .top(px(0.0))
                .left(px(travel * phase))
                .w(px(seg))
                .h(px(h))
                .rounded(px(h / 2.0))
                .bg(rgb(theme.color(Role::Accent)))
                .into_any_element()
        }
    };
    track.relative().child(fill).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{ExitGuard, QuitFlavor, QuitGate};

    #[test]
    fn idle_quit_proceeds_immediately() {
        let mut g = ExitGuard::default();
        assert_eq!(g.request(QuitFlavor::QuitApp, false), QuitGate::Proceed);
        assert!(g.is_quitting());
        assert!(g.pending().is_none());
        assert_eq!(g.deferred_count(), 0);
        assert!(g.take_ready(false).is_none(), "没挂着意图 → 不重复退");
    }

    #[test]
    fn busy_quit_is_deferred_once_and_resumes_after_writes_finish() {
        let mut g = ExitGuard::default();
        // 写盘在途：第一次请求挡下并记意图（fresh=true → 记一行日志 + 起进度泵）
        assert_eq!(
            g.request(QuitFlavor::CloseWindow, true),
            QuitGate::Deferred { fresh: true }
        );
        assert_eq!(g.pending(), Some(QuitFlavor::CloseWindow));
        assert!(!g.is_quitting());
        // 用户又点一次（还是忙）：仍挡下，但不再重复记日志；来源保留第一次的
        assert_eq!(
            g.request(QuitFlavor::QuitApp, true),
            QuitGate::Deferred { fresh: false }
        );
        assert_eq!(g.pending(), Some(QuitFlavor::CloseWindow));
        assert_eq!(g.deferred_count(), 2);
        // 还有一条写盘没收尾 → 不放行
        assert!(g.take_ready(true).is_none());
        assert_eq!(g.pending(), Some(QuitFlavor::CloseWindow));
        assert!(!g.is_quitting());
        // 最后一条写盘收尾 → 按原来源续退（只取走一次）
        assert_eq!(g.take_ready(false), Some(QuitFlavor::CloseWindow));
        assert!(g.is_quitting());
        assert!(g.take_ready(false).is_none());
    }

    #[test]
    fn quit_app_flavor_resumes_with_quit_app() {
        let mut g = ExitGuard::default();
        assert_eq!(
            g.request(QuitFlavor::QuitApp, true),
            QuitGate::Deferred { fresh: true }
        );
        assert_eq!(g.take_ready(false), Some(QuitFlavor::QuitApp));
        assert!(g.is_quitting());
        assert_eq!(QuitFlavor::QuitApp.key(), "quit_app");
        assert_eq!(QuitFlavor::CloseWindow.key(), "close_window");
    }
}
