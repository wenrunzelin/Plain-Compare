//! 同步类在界面侧的那一段（P7a-2）：收集意图 → 预演 → 开对话框窗口 → 收结果。
//!
//! **界面不做任何业务判定**（02-§8.3 铁律 3）：该不该覆盖、要不要备份、跳过算什么，
//! 全在 `pc_core::sync_ops`。这里只做四件事：
//!
//! 1. 按「本侧」把**选中的行**变成要搬的条目（含目录，父子冗余交给 core）；
//! 2. 预演在后台线程跑（它要枚举整棵子树，十万文件是几秒）；
//! 3. 预演完开一个**独立对话框窗口**（[`CopyDialogWindow`]）——确认、执行、结果
//!    都在那一个窗口里，主界面不压暗也不换脸；
//! 4. 执行完由窗口回传报账，这里只写日志与重扫。
//!
//! 为什么复制任务放在窗口里而不是这里：窗口被关掉要**立刻取消**（`Drop` 立旗），
//! 任务跟着窗口的生命周期走最自然；放在 Shell 里就得再维护一套"窗口没了"的判定。

use gpui::*;
use pc_core::bytes::human;
use pc_core::lang::keys;
use pc_core::prompt::PromptRequest;
use pc_core::{ConflictMode, CopyReport, PlanAction, RowRef};
use pc_platform::StandardOpFs;

use crate::folder::ops::copy_dialog::CopyDialogWindow;
use crate::folder::ops::copy_txn::copy_result_is_clean;
use crate::folder::ops::slot::WriteTicket;
use crate::folder::ops::visible_targets::{self, VisibleTargets};
use crate::i18n::{tf, I18n};
use crate::selection::SelSide;
use crate::Shell;

impl Shell {
    /// 入口：把**本侧**选中的条目复制到对侧。
    ///
    /// `src` 为真是「左 → 右」。注意它与工具栏那颗「复制到右侧」是同一件事：
    /// 那颗按钮的源固定是左（用户按的是方向），右键那两条的源是**选中行所在侧**。
    pub(crate) fn copy_to_other(
        &mut self,
        src: usize,
        mode: ConflictMode,
        cx: &mut Context<Self>,
    ) {
        // P-04：三个操作框同一时刻只允许一个（读/写都算）——别的框开着直接拒绝。
        if self.other_op_dialog_alive(cx, crate::app::shell_prompt::OpDialog::Copy) {
            let roots = self.active_folder_roots_label();
            let msg = self.i18n.t(keys::LOG_COPY_BUSY).to_string();
            self.log_folder_entry_at(&roots, msg);
            return;
        }
        // 唯一写槽（文件操作模块）：被占直接回执 Busy——不预演/不开窗/不碰盘，不排队。
        let ticket = match self.active_write_slot() {
            Some(slot) => match slot.try_enter() {
                Ok(ticket) => Some(ticket),
                Err(_) => {
                    let roots = self.active_folder_roots_label();
                    let msg = self.i18n.t(keys::LOG_COPY_BUSY).to_string();
                    self.log_folder_entry_at(&roots, msg);
                    return;
                }
            },
            None => None,
        };

        let side = if src == 0 { SelSide::Left } else { SelSide::Right };
        let (src_root, dst_root, items) = {
            let Some(doc) = self.active_doc() else {
                self.show_prompt(PromptRequest::message(
                    keys::PROMPT_NO_TARGET_TITLE,
                    keys::PROMPT_NO_TARGET_BODY,
                ), cx);
                return;
            };
            // 与对齐类同一口径：操作对象由 `visible_targets::resolve` 统一给出——
            // 内容全部可见的选中文件夹（含空文件夹）整棵作为目录条目（复制后计入目录数）；
            // 里面有被视图过滤器隐藏的文件时退回逐文件，只搬可见文件、隐藏文件不动。
            let VisibleTargets { items, .. } =
                visible_targets::resolve(
                    &doc.rows,
                    &doc.sel,
                    side,
                    doc.tree.root(),
                    doc.filter,
                );
            let (l, r) = (doc.path0.clone(), doc.path1.clone());
            if src == 0 {
                (l, r, items)
            } else {
                (r, l, items)
            }
        };

        if items.is_empty() {
            let roots = self.active_folder_roots_label();
            let msg = self.i18n.t(keys::LOG_COPY_NO_SELECTION).to_string();
            self.log_folder_entry_at(&roots, msg);
            self.show_prompt(PromptRequest::message(
                keys::PROMPT_ALIGN_NO_FILES_TITLE,
                keys::PROMPT_ALIGN_NO_FILES_BODY,
            ), cx);
            return;
        }

        let planning = tf!(
            self.i18n,
            keys::LOG_WITH_COUNT,
            self.i18n.t(keys::LOG_COPY_PLANNING),
            items.len()
        );
        self.log_folder_entry_at(&dst_root, planning);

        // 预演放后台：它要枚举整棵子树（记一笔在途，异步快照静止判据用）。
        self.pending_async_enter();
        let fs = StandardOpFs::new();
        let (s, d, its, m) = (src_root.clone(), dst_root.clone(), items.clone(), mode);
        let task = cx
            .background_executor()
            .spawn(async move { pc_core::plan_copy_items(&fs, &s, &d, &its, m) });

        cx.spawn(async move |this, cx| {
            let plan = task.await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                shell.on_copy_planned(src_root, dst_root, items, mode, src, plan, ticket, cx);
            });
        })
        .detach();
    }

    /// 「本侧 → 对侧」：源是**选中行所在侧**（不是光标侧，也不是上次点中侧）。
    pub(crate) fn copy_from_action_side(&mut self, mode: ConflictMode, cx: &mut Context<Self>) {
        // 「本侧」只从 `Shell::action_side` 取：与工具栏 / 主菜单的可用性、
        // 右键菜单的方向同源。没有选中项时给哪边都一样——下面会以「没有选中项」收场。
        let src = self.action_side().map(|s| s.name()).unwrap_or(0);
        self.copy_to_other(src, mode, cx);
    }

    /// 预演回来了：开对话框窗口，三段都在里面。
    #[allow(clippy::too_many_arguments)]
    fn on_copy_planned(
        &mut self,
        src_root: String,
        dst_root: String,
        items: Vec<RowRef>,
        mode: ConflictMode,
        src: usize,
        plan: CopyReport,
        ticket: Option<WriteTicket>,
        cx: &mut Context<Self>,
    ) {
        self.pending_async_leave();
        let backup_before_copy = self.settings().file_ops.backup_before_copy;
        // P-04：预演在后台跑，回来时可能另两个框之一已经开了（模态互斥要在**开窗前**再查一次；
        // 入口那次查的是"预演开始时"）。忙则不开窗，ticket 在此返回时释放写槽。
        if self.other_op_dialog_alive(cx, crate::app::shell_prompt::OpDialog::Copy) {
            let roots = self.active_folder_roots_label();
            let msg = self.i18n.t(keys::LOG_COPY_BUSY).to_string();
            self.log_folder_entry_at(&roots, msg);
            return;
        }
        // 诊断：把「峰值不够、先删旧够」那一档摆出来（真实磁盘上凑不出）。
        // 改的是**窗口手里这份预演**：确认框的勾选框与"不勾不执行"的闸门都读它，
        // 所以点「是」时的行为与真实那一档一致。执行侧仍按真实磁盘重新预演。
        let mut plan = plan;
        if self.folder_diag.diag_prerelease {
            plan.disk.needs_prerelease = true;
            plan.ok = false;
        }

        // 预演就失败（磁盘不够 / 清单生成失败）也照样开窗：窗口里说清原因，
        // 用户不用在"日志"和"提示"两头找。
        if !plan.ok && !plan.disk.needs_prerelease {
            let msg = tf!(
                self.i18n,
                keys::LOG_WITH_COUNT,
                self.i18n.t(keys::LOG_COPY_BLOCKED),
                plan.last_error.as_ref().map(|m| self.i18n.m(m)).unwrap_or_default()
            );
            self.log_folder_entry_at(&dst_root, msg);
        }

        let tag = self.i18n.tag().to_string();
        let theme = self.theme;
        let metrics = self.metrics;
        let ui_family = self.ui_family.clone();
        let focus = cx.focus_handle();
        let shell = cx.entity().downgrade();
        let owner = self.main_hwnd;

        let title = self.i18n.t(keys::DLG_COPY_TITLE_CONFIRM).to_string();
        // 结果段那个勾选框的初值：与"要不要静默"读同一个配置，不另存一份。
        let hide_results = self.settings().ui.hide_result_dialogs;
        // 开窗先给一个**中性高度**，拿到句柄后立刻换成"按内容算"的那个
        // （`CopyDialogWindow::fit`）。为什么不在这里直接算：算高要用到
        // "这一屏画哪几块"，那套判断属于窗口；在这里再写一遍就会两处漂移。
        // 这一帧用户看不到——窗口还没画出来就先被 resize 了。
        //
        // 宽度只认 `progress::DLG_W`：估高时按它折算行数，这里写别的数就白估。
        const OPEN_H: f32 = 420.0;
        // 位置：**主窗正中**（不是屏幕常量）。主窗在右下角时，常量坐标会把对话框
        // 甩到很远的地方，看着像"另一个软件"（搭档 2026-11-08）。取不到矩形就退回旧值。
        let (x, y) = pc_platform::window_rect::center_in_owner(
            owner,
            crate::progress::DLG_W,
            OPEN_H,
        )
        .unwrap_or((260.0, 180.0));
        let bounds = WindowBounds::Windowed(Bounds::new(
            point(px(x), px(y)),
            size(px(crate::progress::DLG_W), px(OPEN_H)),
        ));

        let owner_session = self.session.active();
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(bounds),
                titlebar: Some(TitlebarOptions {
                    title: Some(title.into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                window.focus(&focus);
                // **系统级模态**：owner + 禁用主窗。禁用而不是盖遮罩——
                // 后者是"看起来不能点、其实什么都能做"（见 `modal` 模块注释）。
                // 解除走进程级 `on_window_closed`，这里不用配平。
                pc_platform::modal::attach(owner, crate::hwnd_of(window));
                let (pack, _) = pc_core::lang::load(&tag, None);
                cx.new(|cx| {
                    CopyDialogWindow::new(
                        src_root, dst_root, items, mode, src, plan,
                        hide_results, backup_before_copy, pack, theme, metrics, ui_family,
                        focus, shell, owner_session, ticket, cx,
                    )
                })
            },
        );
        match opened {
            Ok(handle) => {
                if let Some(ch) = self.chrome_mut() {
                    ch.windows.copy = Some(handle.clone());
                }
                // 高度换成"按内容算"的那个：三项的复制框不该占 560 那么高。
                // 推到帧末做：在 Shell 的更新里直接 update 另一个窗口会重入 lease。
                let h = handle.clone();
                cx.defer(move |app| {
                    let _ = h.update(app, |view, window, _cx| {
                        window.resize(size(
                            px(crate::progress::DLG_W),
                            px(view.fit()),
                        ));
                    });
                });
                // 诊断：先模拟"勾了先删旧"，再替它点「是」——走完整条真实路径。
                if self.folder_diag.diag_prerelease_tick {
                    if let Some(h) = self.chrome().and_then(|c| c.windows.copy.clone()) {
                        let _ = h.update(cx, |view, _w, cx| view.toggle_prerelease_public(cx));
                    }
                }
                // 诊断：脚本点按钮的窗口期太短，直接替它点「是」。
                if self.folder_diag.diag_copy_run {
                    if let Some(h) = self.chrome().and_then(|c| c.windows.copy.clone()) {
                        if self.dump_mode {
                            // dump 模式：同一帧同步跑完再写快照，判据不必赌后台线程（J-16）。
                            // 结果交回本层落盘：我们正在 Shell 更新里，窗口内不能回调 shell.update。
                            let done = h
                                .update(cx, |view, _w, cx| view.confirm_sync(cx))
                                .ok()
                                .flatten();
                            if let Some((report, src, src_root, dst_root, planned)) = done {
                                self.finish_copy_for(
                                    owner_session, report, src, &src_root, &dst_root, &planned, cx,
                                );
                            }
                        } else {
                            let _ = h.update(cx, |view, w, cx| view.confirm(cx, w));
                        }
                        // 诊断：开始 N 毫秒后替用户点「取消」——真盘取消的判据
                        // 要在复制跑到一半时掐掉，脚本点不到那个按钮。
                        if let Some(ms) = self.folder_diag.diag_copy_cancel_after {
                            let h2 = h.clone();
                            cx.spawn(async move |_this, cx| {
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(ms))
                                    .await;
                                // 窗口可能已经关了（复制太快跑完）：update 失败就算了。
                                let _ = h2.update(cx, |view, _w, cx| view.cancel_public(cx));
                            })
                            .detach();
                        }
                    }
                }
            }
            Err(e) => {
                let roots = self.active_folder_roots_label();
                let msg = tf!(self.i18n, keys::ERR_DIALOG_OPEN, e);
                self.log_folder_entry_at(&roots, msg);
            }
        }
    }

    /// Esc / 关闭：关掉对话框窗口。
    ///
    /// 执行中按 Esc 也走这里——窗口 `Drop` 会把取消旗立起来，后台按块回滚。
    /// 返回真表示这次按键被吃掉了。
    pub(crate) fn close_copy_window(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(handle) = self.chrome_mut().and_then(|c| c.windows.copy.take()) else {
            return false;
        };
        // **不许在这里直接 `handle.update`**：我们正持有 Shell 的 lease，
        // 而 `WindowHandle::update` 走 `App::update_window`，中间任何订阅回调
        // 再碰 Shell 就是 "cannot update Shell while it is already being updated"
        // （2026-11-08 实测崩溃）。`defer` 给的是 `&mut App`，那时 Shell 已不借出。
        cx.defer(move |app| {
            let _ = handle.update(app, |_view, window, _cx| window.remove_window());
        });
        true
    }

    /// 一句注释写进操作日志（窗口开局"无需复制"用它）；对象为空。
    pub(crate) fn log_copy_note(&mut self, text: impl Into<String>, _cx: &mut Context<Self>) {
        self.log_folder_action(text);
    }

    /// 同 [`Self::log_copy_note`]，带对象路径并写进指定会话（P-01：窗口回调按所属会话回写）。
    pub(crate) fn log_copy_note_to(
        &mut self,
        session: pc_core::command::SessionId,
        object: &str,
        text: impl Into<String>,
        _cx: &mut Context<Self>,
    ) {
        self.log_folder_entry_to(session, object, text);
    }

    /// 指定会话的复制窗句柄（不一定活动）。
    pub(crate) fn copy_handle_of(
        &self,
        session: pc_core::command::SessionId,
    ) -> Option<WindowHandle<CopyDialogWindow>> {
        self.session.doc(session).and_then(|d| d.chrome.windows.copy.clone())
    }

    /// 关掉指定会话的复制窗（P-01：回调只动所属会话的句柄）。
    pub(crate) fn close_copy_window_of(
        &mut self,
        session: pc_core::command::SessionId,
        cx: &mut Context<Self>,
    ) -> bool {
        let handle = if self.session.active() == session {
            self.chrome_mut().and_then(|c| c.windows.copy.take())
        } else {
            self.doc_mut_by_id(session)
                .and_then(|d| d.chrome.windows.copy.take())
        };
        let Some(handle) = handle else {
            return false;
        };
        cx.defer(move |app| {
            let _ = handle.update(app, |_view, window, _cx| window.remove_window());
        });
        true
    }

    /// 复制收尾：写日志 + 重扫表格。
    ///
    /// 由对话框窗口在任务结束时回调进来；面板自己显示结果，这里只管
    /// "会话的历史与表格"这两件属于主窗口的事。
    pub(crate) fn finish_copy_for(
        &mut self,
        owner: pc_core::command::SessionId,
        report: CopyReport,
        src: usize,
        src_root: &str,
        dst_root: &str,
        planned: &[String],
        cx: &mut Context<Self>,
    ) {
        let mut lines: Vec<String> = Vec::new();
        // 汇总行：对象 = 写入目标根；操作方式 = 复制结果 + 统计。
        let summary_text = if report.cancelled {
            tf!(
                self.i18n,
                keys::LOG_WITH_PAREN,
                self.i18n.t(cancelled_key(src)),
                summary(&report, &self.i18n)
            )
        } else if report.ok {
            tf!(
                self.i18n,
                keys::LOG_WITH_PAREN,
                self.i18n.t(done_key(src)),
                summary(&report, &self.i18n)
            )
        } else {
            tf!(
                self.i18n,
                keys::LOG_WITH_DASH,
                self.i18n.t(failed_key(src)),
                report.last_error.as_ref().map(|m| self.i18n.m(m)).unwrap_or_default()
            )
        };
        lines.push(self.log_folder_entry(dst_root, &summary_text));
        // 批量操作：汇总之后逐条列受影响的文件（成功完成才列全量清单；
        // 失败/取消的明细在下面逐个失败项列出，不拿计划清单冒充已完成）。
        if report.ok && !report.cancelled {
            let op = self.i18n.t(keys::LOG_FOLDER_OP_COPY).to_string();
            for rel in planned {
                let path = crate::progress::abs_line(dst_root, rel);
                lines.push(self.log_folder_entry(&path, &op));
            }
        }
        // 失败明细逐条进日志：窗口里只放最要紧的一条，全量在日志里查。
        // 路径给**绝对**的——日志是事后拿去对账的，"a.txt 复制失败"对不上盘上任何一个
        // 具体文件（两侧都可能有个 a.txt）。
        // 顺利完成 + 用户勾了「不再提示」→ 关掉结果窗（**异常必须弹**：
        // 失败 / 取消 / 回滚失败都走不到这里，见 `copy_result_is_clean`）。
        if self.settings().ui.hide_result_dialogs && copy_result_is_clean(&report) {
            self.close_copy_window_of(owner, cx);
        }
        let fail_label = self.i18n.t(failed_key(src)).to_string();
        for f in &report.failures {
            let path = crate::progress::abs_line(src_root, &f.rel);
            let action = tf!(
                self.i18n,
                keys::LOG_WITH_DASH,
                fail_label,
                self.i18n.m(&f.reason)
            );
            lines.push(self.log_folder_entry(&path, &action));
        }

        // 真写过盘才重扫：回填交所属会话控制器（日志/效果/刷新计划闭环）。
        let undo = copy_undo_record(&report, src_root, dst_root);
        self.deliver_op_report(
            owner,
            crate::folder::ops::OpReport::from_copy(&report).with_undo(undo),
            lines,
            cx,
        );
        // 结果段只有一两行，把窗口收到内容高度（执行段那三行进度已经没了）。
        //
        // 此时窗口的 `phase` 已经是 Done（窗口先改阶段、再叫这里），所以
        // `fit()` 算的就是结果段的高度。`resize` 要 `&mut Window`，
        // 只有句柄能拿到它——这也是为什么这件事落在这里而不是窗口自己的 `finish`。
        if let Some(h) = self.copy_handle_of(owner) {
            cx.defer(move |app| {
                let _ = h.update(app, |view, window, _cx| {
                    window.resize(size(
                        px(crate::progress::DLG_W),
                        px(view.fit()),
                    ));
                });
            });
        }
        cx.notify();
    }
}

/// 侧别整句的取值：**整句各一条**，不拼「复制到」+ 侧。
///
/// 与 `log.sel.*` 同一口径：英文下拼接会读成 `Copied toright`，
/// 而中文加空格又会变成「复制到 右侧」。两种语言都要读得顺，只能各写一条。
/// 同步复制成功后的「一步撤销」候选：**只新建、没有覆盖任何文件**才给。
///
/// 覆盖（`overwritten` / 执行期 `overwrote_files` / 先删旧腾地方 `prereleased`）
/// 或失败、取消 → `None`（整批不可撤销，并作废上一步）。
fn copy_undo_record(
    report: &pc_core::CopyReport,
    src_root: &str,
    dst_root: &str,
) -> Option<pc_core::file_undo::UndoRecord> {
    let clean = report.ok
        && !report.cancelled
        && report.failures.is_empty()
        && report.counts.overwritten == 0
        && report.prereleased == 0
        && report.overwrote_files.is_empty();
    if !clean || (report.created_files.is_empty() && report.created_dirs.is_empty()) {
        return None;
    }
    Some(pc_core::file_undo::UndoRecord::copy_new(
        src_root,
        dst_root,
        report.created_files.clone(),
        report.created_dirs.clone(),
        false,
    ))
}

fn done_key(src: usize) -> &'static str {
    // `src` 是**来源侧**名字（0 = 左、1 = 右）；`copy_to_other(0)` = 左 → 右。
    // 日志/对话框说的是**复制到哪侧**（目标侧），所以方向正好反过来。
    if src == 0 {
        keys::LOG_COPY_DONE_RIGHT
    } else {
        keys::LOG_COPY_DONE_LEFT
    }
}

fn cancelled_key(src: usize) -> &'static str {
    if src == 0 {
        keys::LOG_COPY_CANCELLED_RIGHT
    } else {
        keys::LOG_COPY_CANCELLED_LEFT
    }
}

fn failed_key(src: usize) -> &'static str {
    if src == 0 {
        keys::LOG_COPY_FAILED_RIGHT
    } else {
        keys::LOG_COPY_FAILED_LEFT
    }
}

/// 一行摘要（日志与对话框结果段共用）。**可以带数字**——它是给人看的记录，
/// 不是提示框的句子。
///
/// 分隔符也走语言包（中文「，」/ 英文「, 」）：拼接用的标点是**语言**的一部分，
/// 写死一个中文逗号，切到英文就是一串病句。
pub(crate) fn summary(report: &CopyReport, i18n: &I18n) -> String {
    let c = report.counts;
    let mut parts = vec![
        tf!(i18n, keys::STAT_NEW, c.new),
        tf!(i18n, keys::STAT_OVERWRITE, c.overwritten),
        tf!(i18n, keys::STAT_SKIP, c.skipped),
        tf!(i18n, keys::STAT_BYTES, human(report.bytes)),
    ];
    if c.dirs > 0 {
        parts.push(tf!(i18n, keys::STAT_DIRS, c.dirs));
    }
    if c.conflicts > 0 {
        parts.push(tf!(i18n, keys::STAT_CONFLICTS, c.conflicts));
    }
    if c.missing > 0 {
        parts.push(tf!(i18n, keys::STAT_MISSING, c.missing));
    }
    parts.join(i18n.t(keys::LIST_SEP))
}

/// 确认段的**事实块**：统计 / 磁盘 / 覆盖方式 / 备份说明。
///
/// 与提示框的标题正文分开放：**正文是键名、句子在语言包里**，数字进附注。
/// 与清单分开是为了布局——事实块固定不动，清单要能滚（见 [`planned_lines`]）。
pub(crate) fn plan_facts(
    report: &CopyReport,
    mode: ConflictMode,
    backup_before_copy: bool,
    i18n: &I18n,
) -> String {
    let c = report.counts;
    let mut lines = vec![
        tf!(i18n, keys::FACTS_NEW_FILES, c.new),
        tf!(i18n, keys::FACTS_OVERWRITE_FILES, c.overwritten),
        tf!(i18n, keys::FACTS_DIRS, c.dirs),
        tf!(i18n, keys::FACTS_SKIPPED, c.skipped),
    ];
    if c.conflicts > 0 {
        lines.push(tf!(i18n, keys::FACTS_CONFLICTS, c.conflicts));
    }
    if c.missing > 0 {
        lines.push(tf!(i18n, keys::FACTS_MISSING, c.missing));
    }
    lines.push(tf!(i18n, keys::FACTS_BYTES, human(report.bytes)));

    if report.disk.total > 0 {
        lines.push(tf!(
            i18n,
            keys::FACTS_DISK,
            human(report.disk.free),
            human(report.disk.after),
            human(report.disk.total)
        ));
        if report.disk.low {
            lines.push(i18n.t(keys::FACTS_DISK_LOW).to_string());
        }
    }

    lines.push(tf!(i18n, keys::FACTS_MODE, i18n.t(mode.word_key())));
    lines.push(
        i18n.t(if mode == ConflictMode::FillMissing {
            keys::FACTS_NO_BACKUP
        } else if !backup_before_copy {
            keys::FACTS_BACKUP_OFF
        } else {
            keys::FACTS_BACKUP
        })
        .to_string(),
    );
    // 纯新增（不含覆盖）完成后可以撤销一步；有覆盖时由对话框顶部另出红色风险提示。
    if c.overwritten == 0 && (c.new > 0 || c.dirs > 0) {
        lines.push(i18n.t(keys::FACTS_UNDO_NOTE).to_string());
    }
    lines.join("\n")
}

/// 清单要渲染的行。**只截渲染条数，不截信息**：超出部分给一行汇总，
/// 完整清单已经写进操作日志。
///
/// 上限 200 是渲染预算：全选一个十万文件的目录时，`planned` 可能是几万条，
/// 逐个 `div` 铺出来会把这个窗口卡住——而用户看的从来只是前几十行。
pub(crate) fn planned_lines(report: &CopyReport, i18n: &I18n, root: &str) -> Vec<String> {
    const MAX_ROWS: usize = 200;
    // 清单给**绝对路径**：相对路径看不出是哪一侧的哪个文件（与删除清单同一条口径）。
    //
    // 混合批次（既有新增又有覆盖）**必须分两栏列清**：
    //   新增文件数（本可撤销）N：…
    //   覆盖文件数（不可撤销）M：…
    // 用户在这一屏就能决定「继续整批（整批不可撤销）」还是「关掉去分批」。
    if report.counts.overwritten > 0 && !report.entries.is_empty() {
        let new_rels: Vec<&String> = report
            .entries
            .iter()
            .filter(|e| {
                !e.is_dir && e.action == PlanAction::Write && !e.overwrites
            })
            .map(|e| &e.dst_rel)
            .collect();
        let ow_rels: Vec<&String> = report
            .entries
            .iter()
            .filter(|e| {
                !e.is_dir && e.action == PlanAction::Write && e.overwrites
            })
            .map(|e| &e.dst_rel)
            .collect();
        let mut out: Vec<String> = Vec::new();
        out.push(tf!(i18n, keys::DLG_COPY_GROUP_NEW, new_rels.len()));
        let mut left = MAX_ROWS;
        for rel in &new_rels {
            if left == 0 {
                break;
            }
            out.push(crate::progress::abs_line(root, rel));
            left -= 1;
        }
        out.push(tf!(i18n, keys::DLG_COPY_GROUP_OVERWRITE, ow_rels.len()));
        for rel in &ow_rels {
            if left == 0 {
                break;
            }
            out.push(crate::progress::abs_line(root, rel));
            left -= 1;
        }
        let total = new_rels.len() + ow_rels.len();
        if total > MAX_ROWS {
            out.push(tf!(i18n, keys::FACTS_TRUNCATED, total));
        }
        return out;
    }
    let mut out: Vec<String> = report
        .planned
        .iter()
        .take(MAX_ROWS)
        .map(|rel| crate::progress::abs_line(root, rel))
        .collect();
    if report.planned.len() > MAX_ROWS {
        out.push(tf!(i18n, keys::FACTS_TRUNCATED, report.planned.len()));
    }
    out
}


#[cfg(test)]
mod tests {
    use super::{copy_undo_record, plan_facts, planned_lines};
    use crate::i18n::I18n;
    use pc_core::fileops::{CreatedDir, CreatedFile};
    use pc_core::{ConflictMode, CopyReport, PlanAction, PlanEntry};

    fn i18n() -> I18n {
        I18n::new(pc_core::lang::load("zh-CN", None).0)
    }

    fn entry(rel: &str, overwrites: bool) -> PlanEntry {
        PlanEntry {
            top: 0,
            src_rel: rel.to_string(),
            dst_rel: rel.to_string(),
            is_dir: false,
            action: PlanAction::Write,
            size: 1,
            overwrites,
        }
    }

    #[test]
    fn mixed_plan_is_split_into_undoable_and_not() {
        let mut r = CopyReport::default();
        r.ok = true;
        r.counts.new = 1;
        r.counts.overwritten = 1;
        r.entries = vec![entry("new.txt", false), entry("old.txt", true)];
        let i = i18n();
        let lines = planned_lines(&r, &i, "R");
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert!(lines[0].contains("新增文件数（本可撤销）1："), "{lines:?}");
        assert!(lines[1].ends_with("new.txt"), "{lines:?}");
        assert!(lines[2].contains("覆盖文件数（不可撤销）1："), "{lines:?}");
        assert!(lines[3].ends_with("old.txt"), "{lines:?}");
        // 混合批次：facts 不再承诺「完成后可撤销」。
        let facts = plan_facts(&r, ConflictMode::NewerWins, true, &i);
        assert!(!facts.contains("完成后可撤销"), "{facts}");

        // 纯新增：仍是单栏清单，facts 带一步撤销提示。
        let mut pure = CopyReport::default();
        pure.ok = true;
        pure.counts.new = 1;
        pure.planned = vec!["new.txt".into()];
        pure.entries = vec![entry("new.txt", false)];
        let lines = planned_lines(&pure, &i, "R");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].ends_with("new.txt"), "{lines:?}");
        assert!(!lines[0].contains("新增文件数"), "{lines:?}");
        let facts = plan_facts(&pure, ConflictMode::NewerWins, true, &i);
        assert!(facts.contains("完成后可撤销"), "{facts}");
    }

    #[test]
    fn undo_record_only_for_clean_all_new_copy() {
        let mut r = CopyReport::default();
        r.ok = true;
        r.created_files = vec![CreatedFile {
            src_rel: "a.txt".into(),
            dst_rel: "a.txt".into(),
            size: 3,
            mtime: 10,
        }];
        r.created_dirs = vec![CreatedDir {
            src_rel: String::new(),
            dst_rel: "sub".into(),
        }];
        let rec = copy_undo_record(&r, "L", "R").expect("纯新增应有撤销记录");
        assert_eq!(rec.kind(), "copy_new");

        // 覆盖：整批不可撤销。
        let mut ow = r.clone();
        ow.counts.overwritten = 1;
        assert!(copy_undo_record(&ow, "L", "R").is_none());
        let mut late = r.clone();
        late.overwrote_files.push("a.txt".into());
        assert!(copy_undo_record(&late, "L", "R").is_none());
        let mut pre = r.clone();
        pre.prereleased = 1;
        assert!(copy_undo_record(&pre, "L", "R").is_none());
        // 失败/取消：不给。
        let mut bad = r.clone();
        bad.ok = false;
        assert!(copy_undo_record(&bad, "L", "R").is_none());
        let mut cancel = r.clone();
        cancel.cancelled = true;
        assert!(copy_undo_record(&cancel, "L", "R").is_none());
        // 什么也没新建：不给。
        let mut none = CopyReport::default();
        none.ok = true;
        assert!(copy_undo_record(&none, "L", "R").is_none());
    }
}
