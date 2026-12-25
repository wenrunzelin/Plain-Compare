//! 复制对话框（**独立模态窗口**，P7a-2）。
//!
//! ## 为什么是窗口，不是主窗里的浮层
//!
//! 早先确认是一张主窗内的提示卡、执行是另一块浮层：两次都把整窗压暗，
//! 用户点完「是」界面换一张脸、位置还挪了，观感"太强势"（搭档 2026-11-08）。
//! 旧栈 `CopyProgressForm` 是一个 `TForm`：主界面**不变暗**，窗口能拖，
//! 关闭即取消。新栈照这个形态做。
//!
//! ## 模态怎么来的
//!
//! `pc_platform::modal::attach`：owner + `EnableWindow(FALSE)`。主窗被系统禁用
//! 而不是被遮罩盖住——后者是"看起来不能点、其实什么都能做"，是最难查的假象
//! （见那个模块的注释）。解除走进程级 `on_window_closed`，不需要在这里配平。
//!
//! ## 三段一个窗口
//!
//! | 段 | 内容 | 按钮 |
//! |---|---|---|
//! | 确认 | 统计 / 磁盘 / 覆盖方式 / 将复制清单（+ 磁盘不够时的「先删旧」复选框） | 否 / 是 |
//! | 执行 | 进度条 + 已写/总量 + 用时 | 取消 |
//! | 结果 | 摘要 + 失败明细（回滚失败逐条给备份名） | 关闭 |
//!
//! **复制任务跑在这个窗口里**：窗口被关掉（`Drop`）就把取消旗立起来，
//! 后台按块查旗、回滚，不留半成品。这样才能做到"关闭即取消"，而不是
//! "窗口没了、复制还在偷偷写"。

use gpui::*;
use pc_core::lang::{keys, LangPack};
use pc_core::command::SessionId;
use pc_core::{ConflictMode, CopyReport, DumpState, FontRole, Role, RowRef};

use crate::folder::ops::copy_txn::{copy_result_is_clean, CopyArgs, CopyConfirm};
use crate::folder::ops::slot::WriteTicket;
use crate::folder::ops::{CopyTxn, TxnPhase};
use crate::foundation::dialog_keys::{self, K_CANCEL, K_CLOSE, K_NO, K_YES};
use crate::i18n::I18n;
use crate::{Metrics, Shell, Theme};

pub(crate) struct CopyDialogWindow {
    i18n: I18n,
    theme: Theme,
    metrics: Metrics,
    ui_family: SharedString,
    focus_handle: FocusHandle,
    shell: WeakEntity<Shell>,
    /// 打开它的会话（P-01：回调只回该会话控制器）。
    owner: SessionId,

    /// 写事务纯状态机（O-02）：阶段/参数/预演/进度与取消令牌/报告都在这里。
    txn: CopyTxn,
    /// 结果段那个「以后顺利完成时不再提示」当前的勾选态（初值来自配置）。
    hide_results: bool,
    /// 清单区的滚动句柄。**必须有**：`track_scroll` 靠它记子项布局，
    /// 自绘滚动条也靠它算滑块位置。
    list_scroll: ScrollHandle,
    /// 唯一写事务槽的票据：窗口销毁（`Drop`）即归还，忙拒从头到尾只认这一个槽。
    _write_ticket: Option<WriteTicket>,
}

impl CopyDialogWindow {
    /// 配置变更（主题 / 密度 / 字体）后由所属域控制器/门面转交新样式。
    pub(crate) fn set_style(&mut self, style: &crate::ViewStyle) {
        self.theme = style.theme;
        self.metrics = style.metrics;
        self.ui_family = style.ui_family.clone();
    }

    /// 执行段是否在跑（异步验收静止判据用）。
    pub(crate) fn is_running(&self) -> bool {
        self.txn.phase() == TxnPhase::Running
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        src_root: String,
        dst_root: String,
        items: Vec<RowRef>,
        mode: ConflictMode,
        src: usize,
        plan: CopyReport,
        hide_results: bool,
        backup_before_copy: bool,
        pack: LangPack,
        theme: Theme,
        metrics: Metrics,
        ui_family: SharedString,
        focus_handle: FocusHandle,
        shell: WeakEntity<Shell>,
        owner: SessionId,
        ticket: Option<WriteTicket>,
        cx: &mut Context<Self>,
    ) -> Self {
        let txn = CopyTxn::new(
            CopyArgs {
                src,
                mode,
                src_root,
                dst_root,
                items,
                backup_before_copy,
            },
            plan,
        );
        Self {
            i18n: I18n::new(pack),
            theme,
            metrics,
            ui_family,
            focus_handle,
            shell,
            owner,
            txn,
            hide_results,
            list_scroll: ScrollHandle::new(),
            _write_ticket: ticket,
        }
        .tap_notify(cx)
    }

    /// 开局就把"无需复制"报给 Shell（写日志），省得用户以为点空了。
    ///
    /// 另外排一次**下一帧重绘**：首帧 render 时布局还是零尺寸，
    /// `measured_content_h` 量到 0、滚动条就没画出来；而布局完成后没有任何
    /// 东西会触发第二次 render。`cx.defer` 正好补这一下（与"还焦点推到下一帧"同款）。
    fn tap_notify(self, cx: &mut Context<Self>) -> Self {
        let id = cx.entity().entity_id();
        cx.defer(move |app| app.notify(id));
        if self.txn.nothing() {
            // 日志由 Shell 写；这里只排一次，不阻塞构造。
            let shell = self.shell.clone();
            let owner = self.owner;
            let dst_root = self.txn.dst_root().to_string();
            let text = self.i18n.t(keys::DLG_COPY_NOTHING).to_string();
            cx.defer(move |cx| {
                let _ = shell.update(cx, |shell, cx| {
                    shell.log_copy_note_to(owner, &dst_root, text, cx);
                });
            });
        }
        self
    }

    fn title_key(&self) -> &'static str {
        match self.txn.phase() {
            TxnPhase::Confirm => {
                if self.txn.blocked().is_some() {
                    keys::DLG_COPY_TITLE_BLOCKED
                } else {
                    keys::DLG_COPY_TITLE_CONFIRM
                }
            }
            TxnPhase::Running => keys::DLG_COPY_TITLE_RUNNING,
            TxnPhase::Done => match self.txn.report() {
                Some(r) if r.cancelled => keys::DLG_COPY_TITLE_CANCELLED,
                Some(r) if r.ok => keys::DLG_COPY_TITLE_DONE,
                _ => keys::DLG_COPY_TITLE_FAILED,
            },
        }
    }

    /// 要不要画「先删旧」复选框：只有预检说要用户拍板时才画。
    fn shows_prerelease(&self) -> bool {
        self.txn.shows_prerelease()
    }

    /// 这个窗口**此刻**应有的高度（按内容估）。
    ///
    /// 为什么不做成常量：写死 `560` 时，"只删三项"的确认框下面空一大片，
    /// 窗口和内容不成比例（2026-11-08 搭档："确认框我还是追求协调"）。
    /// gpui 0.2.2 没有"窗口高度自适应内容"，只能在开窗那一刻算一次、
    /// 阶段切换时再算一次（`window.resize` 在 render 里调无效，实测）。
    ///
    /// 内容源与 `render` 是**同一批**（blocked / facts / prerelease / 清单），
    /// 所以"算多高"和"画什么"不会各说一套。估计偏保守（行高按 1.6 倍算），
    /// 宁可多几像素空白，也不能把按钮顶出去。
    pub(crate) fn fit(&self) -> f32 {
        let theme = self.theme;
        let small = FontRole::Small;
        let gap = self.metrics.gap.value();
        let mut blocks: Vec<(FontRole, usize)> = Vec::new();
        let mut list_rows: Option<usize> = None;
        let mut extra = 0.0_f32;
        let text_rows = |text: &str| crate::progress::text_rows(&theme, small, text);

        match self.txn.phase() {
            TxnPhase::Confirm => {
                // 正文：确认复制 / 无需复制。
                blocks.push((FontRole::Body, 1));
                if let Some(r) = self.txn.blocked() {
                    blocks.push((small, text_rows(&self.i18n.m(r))));
                }
                // 事实块在这个阶段恒有一块（统计 + 磁盘 + 覆盖方式 + 备份说明）。
                let facts = crate::folder::ops::copy_ops::plan_facts(self.txn.plan(), self.txn.mode(), self.txn.backup_before_copy(), &self.i18n);
                blocks.push((small, text_rows(&facts)));
                if self.shows_prerelease() {
                    blocks.push((
                        small,
                        text_rows(self.i18n.t(keys::DLG_COPY_PRERELEASE_WARN)),
                    ));
                    // 复选框那一行（方框 14px 比一行字略高，按 1 行算够）。
                    blocks.push((small, 1));
                }
                if !self.txn.plan().planned.is_empty() {
                    blocks.push((small, 1)); // 「将复制：」
                    list_rows = Some(self.txn.plan().planned.len());
                }
            }
            TxnPhase::Running => {
                blocks.push((FontRole::Body, 1));
                // 进度块 = 一根 8px 的条 + 三行小字（见 `progress::progress_block`）。
                blocks.push((small, 3));
                extra += 8.0 + gap * 2.0;
            }
            TxnPhase::Done => {
                if let Some(r) = self.txn.report() {
                    blocks.push((small, 1)); // 一行摘要
                    if copy_result_is_clean(r) {
                        blocks.push((small, 1)); // 「不再提示」复选框那一行
                    }
                    if r.has_rollback_failure() {
                        // 「原文件没能还原」两行：说明 + 逐条名字。
                        blocks.push((small, 2));
                    } else if let Some(worst) = r.worst() {
                        let line = crate::i18n::tf!(
                            self.i18n,
                            keys::ERR_WITH_REL,
                            crate::progress::abs_line(self.txn.src_root(), &worst.rel),
                            self.i18n.m(&worst.reason)
                        );
                        blocks.push((small, text_rows(&line)));
                    }
                }
            }
        }

        crate::progress::fit_height(&theme, &self.metrics, &blocks, list_rows, extra)
    }

    /// 诊断入口：让 Shell 替用户勾上那个复选框（生产路径只由点击触发）。
    pub(crate) fn toggle_prerelease_public(&mut self, cx: &mut Context<Self>) {
        self.toggle_prerelease();
        cx.notify();
    }

    /// 诊断入口：让 Shell 替用户点「取消」（生产路径只由按钮 / Esc 触发）。
    ///
    /// 真盘取消的判据要在**复制跑到一半**掐掉，脚本点不到那个按钮；
    /// 与 `toggle_prerelease_public` 同一个理由：替它点，走的仍是同一条路。
    pub(crate) fn cancel_public(&mut self, cx: &mut Context<Self>) {
        self.cancel_running(cx);
    }

    fn toggle_prerelease(&mut self) {
        self.txn.toggle_prerelease();
    }

    /// 点了「是」：没勾「先删旧」就只提示，不执行；勾了才写。
    pub(crate) fn confirm(&mut self, cx: &mut Context<Self>, window: &mut Window) {
        // 状态机决定能不能开始：没勾「先删旧」→ 只提示；拦下/已在执行 → 无动作。
        let job = match self.txn.confirm() {
            CopyConfirm::Start(job) => job,
            CopyConfirm::Warn => {
                cx.notify();
                return;
            }
            CopyConfirm::Ignored => return,
        };
        // 执行 / 结果两段只有几行内容，留着确认段的高度会是一大片空窗。
        // **必须在阶段切换这一刻缩**：在 `render` 里调 `resize` 实测无效。
        // 高度按 Running 段的内容估（不是写死 320）：内容多少就多高。
        // `fit()` 给的是客户区高度，`resize` 收的也是客户区高度，直接给。
        window.resize(size(px(crate::progress::DLG_W), px(self.fit())));

        crate::folder::ops::dialog_run::spawn_copy_job(
            cx,
            job,
            |view: &mut CopyDialogWindow, p, paint| view.txn.on_progress(p, paint),
            |view, report, cx| view.finish(report, cx),
        );

        cx.notify();
    }

    /// 取消正在跑的复制。**不是立刻停**：分块复制每 1 MiB 查一次旗，
    /// 所以最多再写一块；已经写好的那些会照常回滚。
    /// 诊断（dump 模式）用：同步跑完复制与收尾（与 `confirm` 共用状态机/核心/收尾）。
    pub(crate) fn confirm_sync(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(CopyReport, usize, String, String, Vec<String>)> {
        let CopyConfirm::Start(job) = self.txn.confirm() else {
            return None;
        };
        let mut on = |_p: pc_core::CopyProgress| {};
        let report = crate::folder::ops::dialog_run::run_copy_job_sync(job, &mut on);
        let src = self.txn.src();
        let src_root = self.txn.src_root().to_string();
        let dst_root = self.txn.dst_root().to_string();
        let planned = self.txn.planned_paths();
        self.txn.finish(report.clone());
        cx.notify();
        // 调用方（Shell 的 dump 诊断）正在 Shell 更新里，不能在这里回调 `shell.update`
        //（会 double lease）；把结果交回去由调用方直接落日志/重扫。
        Some((report, src, src_root, dst_root, planned))
    }

    fn cancel_running(&mut self, cx: &mut Context<Self>) {
        self.txn.cancel();
        cx.notify();
    }

    /// 收尾：面板转结果段，并把报账交给 Shell（写日志、重扫表格）。
    fn finish(&mut self, report: CopyReport, cx: &mut Context<Self>) {
        let src = self.txn.src();
        let src_root = self.txn.src_root().to_string();
        let dst_root = self.txn.dst_root().to_string();
        let planned = self.txn.planned_paths();
        self.txn.finish(report.clone());
        let shell = self.shell.clone();
        let owner = self.owner;
        let _ = shell.update(cx, |shell, cx| {
            shell.finish_copy_for(owner, report, src, &src_root, &dst_root, &planned, cx);
        });
        cx.notify();
    }
}

impl DumpState for CopyDialogWindow {
    /// 复制窗口的状态快照。
    ///
    /// 为什么独立窗口也要 dump：判据以前只能断言"盘上结果 + 日志"，断言不了
    /// "窗口此刻在哪一段、进度走到几成、勾选框勾没勾"——而那些恰恰是用户看到的。
    /// 没有它，窗口只能靠截图验；截图是在判自己的绘制结果。
    fn dump_state(&self) -> serde_json::Value {
        self.txn.dump()
    }
}

impl Drop for CopyDialogWindow {
    /// 窗口被关掉 = 取消这次复制。
    ///
    /// 不做这一下，用户点 X 之后复制还在后台写盘，而界面上已经没有任何地方
    /// 能取消它——那正是"关窗口等于没关"的那类假象。
    fn drop(&mut self) {
        self.txn.dismiss();
    }
}

impl Focusable for CopyDialogWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for CopyDialogWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let small = theme.font_size(FontRole::Small);
        let body = theme.font_size(FontRole::Body);
        let gap = px(self.metrics.gap.value());
        let title = self.i18n.t(self.title_key()).to_string();
        // 标题栏跟着阶段走：任务栏与 Alt+Tab 里看到的也是"正在复制 / 复制完成"。
        window.set_window_title(&title);

        // ---- 固定区（不随清单长度变化）----
        let head = self.headline().map(|h| {
            div()
                .text_size(px(body))
                .text_color(rgb(theme.color(Role::TextPrimary)))
                .child(h)
        });
        let blocked = self.txn.blocked().map(|r| {
            div()
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::Danger)))
                .child(self.i18n.m(r))
        });
        let facts = if self.txn.phase() == TxnPhase::Confirm {
            Some(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(crate::folder::ops::copy_ops::plan_facts(self.txn.plan(), self.txn.mode(), self.txn.backup_before_copy(), &self.i18n)),
            )
        } else {
            None
        };
        // 操作前风险提示（混合批次/纯覆盖）：不可撤销必须在点「是」之前说清。
        let undo_warn = if self.txn.phase() == TxnPhase::Confirm {
            let c = self.txn.plan().counts;
            if c.overwritten > 0 {
                let key = if c.new > 0 {
                    keys::DLG_COPY_UNDO_MIXED
                } else {
                    keys::DLG_COPY_UNDO_OVERWRITE_ONLY
                };
                Some(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::Danger)))
                        .child(self.i18n.t(key).to_string()),
                )
            } else {
                None
            }
        } else {
            None
        };
        let prerelease = if self.shows_prerelease() {
            Some(self.prerelease_row(cx))
        } else {
            None
        };
        // 说明**跟着勾选框一起出现**，并且压在它上面。
        //
        // 两处都是照旧栈改的：① 旧栈把那句 ⚠ 写进摘要，勾选框在旁边，
        // 用户先看到"为什么"再看到"怎么办"；② 这条文案本身写着「勾上**下面**那一项」，
        // 排在下面就对不上话。只在点了「是」之后才出现也不对——那是先罚再讲规则。
        // `warn` 只用来加重语气（点过「是」还没勾 → 转成危险色）。
        let prerelease_note = if self.shows_prerelease() {
            let color = if self.txn.warn() {
                Role::Danger
            } else {
                Role::Warn
            };
            Some(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(color)))
                    .child(self.i18n.t(keys::DLG_COPY_PRERELEASE_WARN).to_string()),
            )
        } else {
            None
        };

        // ---- 清单区：**独占剩余高度并可滚** ----
        //
        // 这就是"文件列表一长、按钮被撑出窗口"的修法：按钮在 `flex_col` 的末尾，
        // 中间那块必须能吃下全部剩余高度并且自己滚，否则清单会把后面的东西一起推走。
        // `id` 是必须的——`overflow_y_scroll` 挂在 `StatefulInteractiveElement` 上，
        // 没有 id 就只是个普通 div（见 CONVENTIONS · 滚动要真能滚）。
        // 「将复制：」标题留在固定区：它跟着清单滚走之后，用户滚到中间
        // 就不知道那一列是什么了。
        let list_title = if self.txn.phase() == TxnPhase::Confirm && !self.txn.plan().planned.is_empty() {
            Some(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(self.i18n.t(keys::DLG_COPY_LIST_TITLE).to_string()),
            )
        } else {
            None
        };
        let list = if self.txn.phase() == TxnPhase::Confirm && !self.txn.plan().planned.is_empty() {
            // 清单区 + 自绘滚动条走**公共件**（`progress::scroll_list`）：
            // 粘贴 / 删除对话框用的是同一份，滚动条比例与阈值只在一处。
            Some(crate::progress::scroll_list(
                &theme,
                "copy-dialog-items",
                crate::folder::ops::copy_ops::planned_lines(self.txn.plan(), &self.i18n, self.txn.src_root()),
                &self.list_scroll,
            ))
        } else {
            None
        };

        // ---- 执行段 ----
        //
        // 内容全部来自公共件 `crate::progress::progress_block`：进度条 + 三行
        // （已复制 x/y（z%）· 速度 / 文件 i/n / 正在复制：<文件>）。
        // 早先这里只剩一根进度条，用户看不出"卡住了"还是"在写大文件"。
        let running = if self.txn.phase() == TxnPhase::Running {
            // 宽度 = 窗口宽 - 两倍内边距。
            const BAR_W: f32 = 700.0;
            Some(match self.txn.job() {
                Some(j) => crate::progress::progress_block(
                    &theme,
                    &self.metrics,
                    &self.i18n,
                    BAR_W,
                    j,
                ),
                None => div().into_any_element(),
            })
        } else {
            None
        };

        // ---- 结果段 ----
        let done_block = if self.txn.phase() == TxnPhase::Done {
            let mut block = div().flex().flex_col().gap(gap);
            if let Some(r) = self.txn.report() {
                // 结果摘要是这个窗口的正文信息，与运行段那三行同一个色：
                // 同一个窗口里出现两类字色，读起来像是两种层级，实际不是。
                block = block.child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(crate::folder::ops::copy_ops::summary(r, &self.i18n)),
                );
                // 回滚失败单独一档：原文件**不在原位**，逐条给出名字。
                if r.has_rollback_failure() {
                    let lines = r
                        .failures
                        .iter()
                        .filter(|f| f.kind == pc_core::FailureKind::RollbackFailed)
                        .map(|f| format!("{} → {}", f.rel, f.backup))
                        .collect::<Vec<_>>()
                        .join("\n");
                    block = block
                        .child(
                            div()
                                .text_size(px(small))
                                .text_color(rgb(theme.color(Role::Danger)))
                                .child(self.i18n.t(keys::PROMPT_COPY_ROLLBACK_BODY).to_string()),
                        )
                        .child(
                            div()
                                .text_size(px(small))
                                .text_color(rgb(theme.color(Role::Danger)))
                                .child(lines),
                        );
                } else if let Some(worst) = r.worst() {
                    block = block.child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::Danger)))
                            .child(crate::i18n::tf!(
                                self.i18n,
                                keys::ERR_WITH_REL,
                                crate::progress::abs_line(self.txn.src_root(), &worst.rel),
                                self.i18n.m(&worst.reason)
                            )),
                    );
                }
                // 「以后顺利完成时不再提示」：只在这个结果**干净**时给 ——
                // 失败/取消/回滚失败的结果勾了也不会静默（白勾），不如不给。
                if copy_result_is_clean(r) {
                    block = block.child(self.hide_results_row(cx));
                }
            }
            Some(block)
        } else {
            None
        };

        let buttons = self.buttons(cx);

        // 外壳走公共件：标题 / 内容 / 底部按钮 / 焦点。对齐类的粘贴、删除、
        // 重命名将来用同一个壳，只是内容不同（`crate::progress::dialog_panel`）。
        let content = div()
            .flex()
            .flex_col()
            .gap(gap)
            .children(head)
            .children(blocked)
            .children(undo_warn)
            .children(facts)
            .children(prerelease_note)
            .children(prerelease)
            .children(list_title)
            .children(list)
            .children(running)
            .children(done_block)
            .into_any_element();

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

impl CopyDialogWindow {
    /// 第一行正文：按段说"现在在干什么"。
    ///
    /// 结果段**不给正文**：标题已经说了成功/取消/失败，下面第一行就是摘要，
    /// 再来一句"复制完成"只是把同一件事说两遍。
    fn headline(&self) -> Option<String> {
        match self.txn.phase() {
            TxnPhase::Confirm if self.txn.nothing() => {
                Some(self.i18n.t(keys::DLG_COPY_NOTHING).to_string())
            }
            TxnPhase::Confirm => Some(self.i18n.t(keys::DLG_COPY_BODY_CONFIRM).to_string()),
            TxnPhase::Running => Some(self.i18n.t(keys::DLG_COPY_BODY_RUNNING).to_string()),
            TxnPhase::Done => None,
        }
    }

    /// 「以后顺利完成时不再提示」那一行。勾上**立刻写配置**，下次起生效；
    /// 本次结果照旧显示（用户还要看刚发生了什么）。
    fn hide_results_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let small = theme.font_size(FontRole::Small);
        let checked = self.hide_results;
        let on_click = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                this.hide_results = !this.hide_results;
                let on = this.hide_results;
                let shell = this.shell.clone();
                let _ = shell.update(cx, |shell, cx| {
                    shell.set_ui_flag("ui.hide_result_dialogs", on, cx)
                });
                cx.notify();
            },
        );
        let box_role = if checked { Role::Accent } else { Role::Border };
        let fill = if checked { Role::Accent } else { Role::Surface };
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(self.metrics.gap.value()))
            .on_mouse_down(MouseButton::Left, on_click)
            .child(
                div()
                    .w(px(14.0))  // g8-ok: 勾选框方块 14px：符号尺寸，不随字号变
                    .h(px(14.0))  // g8-ok: 勾选框方块 14px
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(theme.color(box_role)))
                    .bg(rgb(theme.color(fill))),
            )
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(self.i18n.t(keys::DLG_HIDE_RESULTS).to_string()),
            )
            .into_any_element()
    }

    /// 复选框那一行：方框 + 说明。
    fn prerelease_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let small = theme.font_size(FontRole::Small);
        let checked = self.txn.prerelease();
        let on_click = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                this.toggle_prerelease();
                cx.notify();
            },
        );
        let box_role = if checked { Role::Accent } else { Role::Border };
        let fill = if checked {
            Role::Accent
        } else {
            Role::Surface
        };
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(self.metrics.gap.value()))
            .on_mouse_down(MouseButton::Left, on_click)
            .child(
                div()
                    .w(px(14.0))  // g8-ok: 勾选框方块 14px：符号尺寸，不随字号变
                    .h(px(14.0))  // g8-ok: 勾选框方块 14px
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(theme.color(box_role)))
                    .bg(rgb(theme.color(fill))),
            )
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::Warn)))
                    .child(self.i18n.t(keys::DLG_COPY_PRERELEASE).to_string()),
            )
            .into_any_element()
    }

    /// 底部按钮：按段给不同组合。
    fn buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        match self.txn.phase() {
            TxnPhase::Confirm if self.txn.blocked().is_some() => {
                out.push(self.button(
                    K_CLOSE,
                    self.i18n.t(keys::DLG_COPY_CLOSE).to_string(),
                    cx,
                    |this, cx, window| {
                        this.close(window, cx);
                    },
                ));
            }
            TxnPhase::Confirm => {
                // 「否」在左、「是」在右：与系统对话框一致的读法顺序。
                out.push(self.button(
                    K_NO,
                    self.i18n.t(keys::PROMPT_NO).to_string(),
                    cx,
                    |this, cx, window| {
                        this.close(window, cx);
                    },
                ));
                out.push(self.button(
                    K_YES,
                    self.i18n.t(keys::PROMPT_YES).to_string(),
                    cx,
                    |this, cx, window| this.confirm(cx, window),
                ));
            }
            TxnPhase::Running => {
                out.push(self.button(
                    K_CANCEL,
                    self.i18n.t(keys::PROMPT_CANCEL).to_string(),
                    cx,
                    |this, cx, _window| this.cancel_running(cx),
                ));
            }
            TxnPhase::Done => {
                out.push(self.button(
                    K_CLOSE,
                    self.i18n.t(keys::DLG_COPY_CLOSE).to_string(),
                    cx,
                    |this, cx, window| {
                        this.close(window, cx);
                    },
                ));
            }
        }
        out
    }

    /// 按钮字母快捷键 / 回车 / Esc 的统一入口（与鼠标按钮走同一条动作）。
    fn handle_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let phase = self.txn.phase();
        let key = ev.keystroke.key.as_str();
        let blocked = phase == TxnPhase::Confirm && self.txn.blocked().is_some();
        if key == "escape" {
            if phase == TxnPhase::Running {
                self.cancel_running(cx);
            } else {
                self.close(window, cx);
            }
            cx.stop_propagation();
            return;
        }
        if key == "enter" {
            match phase {
                TxnPhase::Confirm if blocked => self.close(window, cx),
                TxnPhase::Confirm => self.confirm(cx, window),
                TxnPhase::Done => self.close(window, cx),
                TxnPhase::Running => {}
            }
            cx.stop_propagation();
            return;
        }
        if phase == TxnPhase::Running {
            if dialog_keys::matches(ev, K_CANCEL, false) {
                self.cancel_running(cx);
                cx.stop_propagation();
            }
            return;
        }
        if blocked || phase == TxnPhase::Done {
            if dialog_keys::matches(ev, K_CLOSE, false) {
                self.close(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        if dialog_keys::matches(ev, K_NO, false) {
            self.close(window, cx);
            cx.stop_propagation();
        } else if dialog_keys::matches(ev, K_YES, false) {
            self.confirm(cx, window);
            cx.stop_propagation();
        }
    }

    /// 关窗。执行中不许关（那时的"取消"是另一颗按钮）——真按 X 也由 `Drop` 兜底取消。
    fn close(&mut self, window: &mut Window, _cx: &mut Context<Self>) {
        if self.txn.phase() == TxnPhase::Running {
            return;
        }
        window.remove_window();
    }

    /// 一个按钮（统一按钮外观见 `common::button::button_base`）。
    fn button(
        &self,
        key: char,
        label: String,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Context<Self>, &mut Window) + 'static,
    ) -> AnyElement {
        let theme = self.theme;
        let handler = cx.listener(
            move |this: &mut Self,
                  _ev: &MouseDownEvent,
                  window: &mut Window,
                  cx: &mut Context<Self>| {
                action(this, cx, window);
                cx.notify();
            },
        );
        crate::foundation::button::button_base(theme, true)
            .child(dialog_keys::label_element(key, &label, false))
            .on_mouse_down(MouseButton::Left, handler)
            .into_any_element()
    }
}
