//! **提示/对话框壳**（自 `lib.rs` 外移，E7）：提示框显示与关闭、确认结果分派（`PromptAction`）、
//! 对话框句柄与窗口存活判断、拒绝后回焦。

use crate::*;

/// 三个操作框（P-04：同一时刻只允许一个系统模态框，读/写都算）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpDialog {
    Copy,
    Align,
    Exact,
}

impl Shell {
    /// 配置生效后的样式分发（应用域侧）：刷新提示窗（若开着）。
    pub(crate) fn restyle_prompt_window(
        &mut self,
        style: &crate::ViewStyle,
        cx: &mut Context<Self>,
    ) {
        if let Some(handle) = self.prompt_window.clone() {
            let s = style.clone();
            let _ = handle.update(cx, move |view, _w, cx| {
                view.set_style(&s);
                cx.notify();
            });
        }
    }

    /// 某个操作框窗口此刻是否还活着（按 App 窗口表判活，不去 update 窗口）。
    pub(crate) fn op_dialog_alive<W: 'static>(&self, cx: &App, h: &Option<WindowHandle<W>>) -> bool {
        h.as_ref().is_some_and(|w| {
            let id = w.window_id();
            cx.windows().iter().any(|wind| wind.window_id() == id)
        })
    }

    /// 除 `except` 之外的另外两个操作框有任意一个开着（P-04 模态互斥闸）。
    pub(crate) fn other_op_dialog_alive(&self, cx: &App, except: OpDialog) -> bool {
        // 句柄随会话持有：模态互斥要查**所有会话**（后台会话开着的框同样占着模态）。
        let copy = self.session.docs().iter().any(|(_, d)| {
            self.op_dialog_alive(cx, &d.op_handle_copy())
        });
        let align = self.session.docs().iter().any(|(_, d)| {
            self.op_dialog_alive(cx, &d.op_handle_align())
        });
        let exact = self.session.docs().iter().any(|(_, d)| {
            self.op_dialog_alive(cx, &d.op_handle_exact())
        });
        match except {
            OpDialog::Copy => align || exact,
            OpDialog::Align => copy || exact,
            OpDialog::Exact => copy || align,
        }
    }

    pub(crate) fn dialog_handles(&self) -> DialogHandles {
        let ch = self.active_doc();
        DialogHandles {
            copy: ch.and_then(|d| d.op_handle_copy()),
            align: ch.and_then(|d| d.op_handle_align()),
            prompt: self.prompt_window.clone(),
            exact: ch.and_then(|d| d.op_handle_exact()),
        }
    }

    /// 任意会话是否还握着操作框句柄（文本页自动刷新前的模态让路判据）。
    pub(crate) fn any_op_dialog_handle_open(&self) -> bool {
        self.session
            .docs()
            .iter()
            .any(|(_, d)| d.any_op_window_open())
    }

    pub(crate) fn show_prompt(&mut self, req: PromptRequest, cx: &mut Context<Self>) {
        self.close_prompt_window(cx);

        let tag = self.i18n.tag().to_string();
        let theme = self.theme;
        let metrics = self.metrics;
        let ui_family = self.ui_family.clone();
        let focus = cx.focus_handle();
        let shell = cx.entity().downgrade();
        let owner = self.main_hwnd;
        let title = self.i18n.t(req.title_key).to_string();
        // 尺寸按**解出来的句子与按钮文字**算：正文长度、按钮排宽度都在语言包里，
        // 键名看不出长短（2026-12-18：三按钮的「文件已修改」窗曾因漏算按钮排被裁）。
        let body_text = if req.body_key.is_empty() {
            String::new()
        } else {
            self.i18n.t(req.body_key).to_string()
        };
        let button_texts: Vec<String> = req
            .buttons()
            .iter()
            .map(|b| self.i18n.t(b.label_key()).to_string())
            .collect();
        let font = self.theme.font_size(pc_core::FontRole::Small);
        let gap = self.metrics.gap.value();
        let (w, h) = crate::prompt_dialog::window_size(
            &body_text,
            req.note.as_deref(),
            &button_texts,
            font,
            gap,
        );
        // 位置：**主窗正中**（提示最容易"像另一个软件"，它离主窗最远）。
        // 窗口仍是普通带标题栏的窗口，用户可以拖走。
        // `window_size` 给的是**客户区**高度：开窗 bounds 按含标题栏的外框先垫高
        // 32，拿到句柄后再 `resize` 成客户区（与复制/对齐/精确三个窗同一套做法——
        // 直接把客户区高度塞进 bounds，标题栏会吃掉它，按钮就被窗底裁半截）。
        const TITLEBAR_H: f32 = 32.0;
        let outer_h = h + TITLEBAR_H;
        let owner_hwnd = self.main_hwnd;
        let (x, y) = pc_platform::window_rect::center_in_owner(owner_hwnd, w, outer_h)
            .unwrap_or((320.0, 220.0));
        // 闭包要 `'static` 地拿走一份；`req` 本体留给 `self.prompt`（dump 与"只允许一个"读它）。
        let req_for_window = req.clone();

        let opened = cx.open_window(
            WindowOptions {
                // 贴在主窗中间偏上：提示是"问你一句"，视线不必游到屏幕正中。
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(x), px(y)),
                    size(px(w), px(outer_h)),
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some(title.into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                window.focus(&focus);
                // **系统级模态**：那是"主窗真的不能用"，不是"看起来灰了"。
                pc_platform::modal::attach(owner, crate::hwnd_of(window));
                let (pack, _) = pc_core::lang::load(&tag, None);
                let req_for_view = req_for_window.clone();
                let shell = shell.clone();
                let focus_in = focus.clone();
                cx.new(|cx| {
                    prompt_dialog::PromptWindow::new(
                        req_for_view, pack, theme, metrics, ui_family, focus_in, shell, cx,
                    )
                })
            },
        );
        match opened {
            Ok(handle) => {
                // 按算好的客户区尺寸再收一次（推到帧末：此时窗口已建好、还没画）。
                let h_handle = handle.clone();
                cx.defer(move |app| {
                    let _ = h_handle.update(app, |_view, window, _cx| {
                        window.resize(size(px(w), px(h)));
                    });
                });
                self.prompt = Some(req);
                self.prompt_window = Some(handle);
            }
            Err(e) => {
                let action = crate::i18n::tf!(self.i18n, keys::ERR_DIALOG_OPEN, e);
                let folder = self
                    .active_doc()
                    .is_some_and(|d| d.kind() == pc_core::command::ModuleKind::Folder);
                let line = if folder {
                    let roots = self.active_folder_roots_label();
                    self.log_folder_entry(&roots, &action)
                } else {
                    self.log_entry_text("", "", &action)
                };
                self.log_op(line);
            }
        }
    }

    pub(crate) fn close_prompt_window(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = self.prompt_window.take() {
            // 同 `close_copy_window`：在 Shell 的更新里直接 update 另一个窗口，
            // 会通过 `App::update_window` 重入 Shell 的 lease（实测崩在这里）。
            cx.defer(move |app| {
                let _ = h.update(app, |_view, window, _cx| window.remove_window());
            });
        }
        self.prompt = None;
    }

    pub(crate) fn on_prompt_result(
        &mut self,
        req: PromptRequest,
        result: pc_core::prompt::PromptResult,
        cx: &mut Context<Self>,
    ) {
        self.prompt = None;
        self.prompt_window = None;
        // 提示只是个问句；**动作在这里落地**（见 `PromptAction` 的注记）。
        if let Some(action) = self.prompt_action.take() {
            use pc_core::prompt::PromptResult as R;
            match (action, &result) {
                // 用户说了"是"：两种问句（覆盖 / 文件被外部改过）共用这一条回执，
                // 于是这一次保存**允许**覆盖外部改动——`stale_ok_once` 就是那句"是"。
                (PromptAction::SaveSide(side), R::Confirmed) => {
                    self.text_shell.allow_overwrite_once();
                    self.save_text_side_now(side, cx);
                }
                (PromptAction::SaveAllDirty, R::Confirmed) => {
                    self.text_shell.allow_overwrite_once();
                    self.save_dirty_text_sides_now(cx);
                }
                // 「保存并重新载入」：只存脏的那几侧；**仍脏就是没存成**（只读 / 磁盘满），
                // 这时候不重载——否则用户以为存了，其实改动被丢掉。
                (PromptAction::ReloadDirty, R::Confirmed) => {
                    self.reload_after_save(cx);
                }
                // 「放弃保存并重新载入」：不保存，只重读有未保存改动的那几侧
                // （改动丢弃；UserReload 强制换表）。没改过的栏不白读。
                (PromptAction::ReloadDirty, R::Declined) => {
                    let sides: Vec<usize> = self
                        .active_doc()
                        .and_then(|d| d.text_view_ref())
                        .map(|v| {
                            let pg = v.read(cx).page();
                            (0..2usize).filter(|s| pg.is_dirty(*s)).collect()
                        })
                        .unwrap_or_default();
                    if sides.is_empty() {
                        self.reload_text_now(cx);
                    } else {
                        self.reload_text_sides(
                            pc_core::text::contract::ReloadReason::UserReload,
                            &sides,
                            cx,
                        );
                    }
                }
                // 心跳提示：确认 → 重读被外部改过的那几侧；否则保持现状。
                (PromptAction::ExternalChanged(sides), R::Confirmed) => {
                    self.reload_external_sides(&sides, cx);
                }
                (PromptAction::ExternalChanged(_), _) => {}
                // 撞线那一问：是 → 立刻保存；否 → 武装"下次自动保存"
                (PromptAction::BudgetSave(side), R::Confirmed) => {
                    self.save_text_side_now(side, cx);
                }
                (PromptAction::BudgetSave(side), _) => {
                    // 选"继续编辑"：不弹第二个框（这是"知道了"，不是又一件要决定的事），
                    // 只把开关记下——下一次超限直接自动保存。
                    self.text_shell.arm_budget_when_declined(side);
                }
                // "这一段太大"只有一条出路：保存。
                (PromptAction::BudgetTooBig(side), _) => {
                    self.save_text_side_now(side, cx);
                }
                // 超大文件那一问：是 → 记下"这一场问过了"，再走一次保存（这次不再拦）；
                // 否/取消 → 什么都不做，改动留着。
                (PromptAction::HugeSave(side), R::Confirmed) => {
                    self.text_shell.mark_huge_warned(side);
                    self.save_text_side_now(side, cx);
                }
                (PromptAction::HugeSave(_), _) => {}
                // 关闭脏页三选一：是 → 保存该会话脏侧，写完再关；否 → 明确放弃并关；取消 → 不关。
                (PromptAction::CloseDirty(id), R::Confirmed) => {
                    if self.session.active() != id {
                        self.activate_session(id, cx);
                    }
                    let _ = self.save_dirty_text_sides_then(
                        crate::text::shell_state::AfterSave::CloseSession(id),
                        cx,
                    );
                }
                (PromptAction::CloseDirty(id), R::Declined) => {
                    self.close_session_now(id, cx);
                    crate::session::controller::continue_close_queue(self, cx);
                }
                (PromptAction::CloseDirty(_), _) => {
                    crate::session::controller::cancel_close_queue(self);
                }
                // 退出脏页三选一：是 → 保存后退出；否 → 明确放弃并退出；取消 → 取消退出。
                (PromptAction::QuitDirty { doc, flavor }, R::Confirmed) => {
                    if self.session.active() != doc {
                        self.activate_session(doc, cx);
                    }
                    let _ = self.save_dirty_text_sides_then(
                        crate::text::shell_state::AfterSave::QuitAfterSave { doc, flavor },
                        cx,
                    );
                }
                (PromptAction::QuitDirty { doc, flavor }, R::Declined) => {
                    crate::session::controller::abandon_pending_saves_for_doc(self, doc);
                    self.resume_quit(flavor, cx);
                }
                (PromptAction::QuitDirty { .. }, _) => {}
                // 答「否」/ 取消 → 什么都不做（改动留着，可以再存一次）。
                (_, _) => {}
            }
        }
        let tag = match &result {
            pc_core::prompt::PromptResult::Dismissed => "dismissed",
            pc_core::prompt::PromptResult::Declined => "declined",
            pc_core::prompt::PromptResult::Confirmed => "confirmed",
            pc_core::prompt::PromptResult::Input(_) => "input",
        };
        self.emit(
            LogEvent::new(SRC_PROMPT, Actor::User, Level::Info, "prompt-resolved")
                .with_detail(format!("prompt={} result={}", req.kind.key(), tag)),
        );
        // 关掉提示之后把焦点还给刚才被驳回的输入框（推到下一帧：
        // 此刻窗口正在收，当场设焦点会被随后的根元素拿走）。
        cx.notify();
    }

    /// 提示关掉之后，把焦点还给"被驳回的那个输入框"。
    ///
    /// 从提示的按钮点击处搬到这里：提示已经不在主窗里了，那边没有主窗的
    /// `Window` 可以 defer。判据是"提示没了、还欠着一个焦点"。
    pub(crate) fn sync_reject_refocus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.prompt.is_some() || self.reject_refocus.is_none() {
            return;
        }
        cx.defer_in(window, |this, window, cx| {
            this.refocus_after_reject(window, cx);
            cx.notify();
        });
    }
}
