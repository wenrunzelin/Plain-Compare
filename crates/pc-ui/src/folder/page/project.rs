//! **比较页投影批次**（自 compare/scan.rs 拆出，E7）：重投影（作废/认回）与批次落地、
//! 扫描完成后的重投影衔接。行为不变。

use super::*;

impl Shell {
    /// 重投影但**认回选中与光标**（展开 / 折叠：只改可见性，条目没变）。
    ///
    /// `start_projection` 的默认语义是"作废"（换过滤器、重新扫描）；
    /// 树操作必须走这条，否则点一下「展开」选中就没了——而 P2 的验收
    /// （`s51a` D2）要的正是"认回原来那一行"。
    pub(crate) fn start_projection_keep(&mut self, cx: &mut Context<Self>) {
        if !self.has_pending_restore() {
            let session = self.session.active();
            let scroll = self
                .chrome()
                .map(|c| f32::from(c.compare_scroll.0.borrow().base_handle.offset().y))
                .unwrap_or(0.0);
            if let Some(doc) = self.active_doc_mut() {
                let (items, cursor) = doc.sel.snapshot();
                crate::trace::mark(format!(
                    "keep:snapshot items={} rels={:?}",
                    items.len(),
                    items.iter().map(|(k, _)| k.rel()).collect::<Vec<_>>()
                ));
                doc.view.pending_restore = Some(PendingRestore {
                    session,
                    cause: RestoreCause::Keep,
                    items,
                    cursor,
                    scroll,
                });
            }
        }
        self.start_projection(cx);
    }

    pub(crate) fn start_projection(&mut self, cx: &mut Context<Self>) {
        // 每次重投影都意味着行集变了（展开/折叠、换过滤器、重新扫描）。
        // **整体作废**，不按 rel_path 猜映射：重排之后同一路径可能已是另一个条目。
        if let Some(doc) = self.active_doc_mut() {
            // 行集要换了：在途拖选的下标不再作数（不让旧下标落到新行上）。
            doc.chrome.compare_drag = None;
            // M7：行集整体作废（清选中）归视图模型。
            doc.view_mut().begin_projection();
        }
        let Some(doc) = self.active_doc() else {
            return;
        };
        let Some(tree) = doc.tree.snapshot_cloned() else {
            return;
        };
        let expanded = doc.expanded.clone();
        let filter = doc.filter;
        let verifying = doc.tree.verifying;
        let session = self.session.active();

        // 投影序号：新投影作废旧任务的结果。后台旧任务会白算完（不中断遍历），
        // 这一档接受——它是纯 CPU，没有副作用；结果按序号丢弃。
        crate::trace::mark("project:start");
        let seq = {
            let Some(tree) = self.active_tree_mut() else {
                return;
            };
            tree.project.seq = tree.project.seq.wrapping_add(1);
            tree.project.busy = true;
            tree.project.seq
        };

        // 批次走**通道**，不走"std mpsc + 16ms 定时器轮询"。
        //
        // 轮询在这里的代价是实打实的：每一批都要等一个 16ms 的拍子才被取走，
        // 而且拍子是**按批叠加**的——百万行 100 批就是 1.6 秒的纯等待，
        // 比不分批还慢。通道则是"推过来就醒"，一批都不用等。
        let (tx, rx) = smol::channel::unbounded::<ProjectBatch>();
        cx.background_executor()
            .spawn(async move {
                let mut batch: Vec<crate::table::RowVM> = Vec::with_capacity(PROJECT_BATCH);
                // "发过没有"：决定下一批要不要标成 `first`（第一批替旧表）。
                let mut sent = false;
                pc_core::flatten_into(&tree.root, &expanded, filter, |row| {
                    batch.push(row_from(row));
                    if batch.len() >= PROJECT_BATCH {
                        let full = std::mem::replace(&mut batch, Vec::with_capacity(PROJECT_BATCH));
                        let _ = tx.try_send(ProjectBatch {
                            rows: full,
                            counts: None,
                            first: !sent,
                            verifying,
                        });
                        sent = true;
                    }
                });
                // 计数放在最后：它是第二遍 O(n) 遍历，压在第一批前面会拖慢"先看到"。
                let counts = pc_core::count_tree(&tree.root, filter);
                let _ = tx.try_send(ProjectBatch {
                    rows: batch,
                    counts: Some(counts),
                    // 只有一批时（十万行以下都是），这一批**就是**第一批。
                    first: !sent,
                    verifying,
                });
            })
            .detach();

        cx.spawn(async move |this, cx| {
            // 收到一批落一批。后台把 sender 丢掉的瞬间 `recv` 返回 `Err`——
            // 那就是"全部批都到了"，不必另设一个"最后一批"的标志。
            while let Ok(batch) = rx.recv().await {
                this.update(cx, |shell: &mut Shell, cx| {
                    shell.apply_projection(seq, session, batch, cx)
                })
                .ok();
            }
            this.update(cx, |shell: &mut Shell, cx| {
                if let Some(doc) = shell.doc_mut_by_id(session) {
                    if doc.tree.project.seq == seq {
                        doc.tree.project.busy = false;
                        if shell.session.active() == session {
                            cx.notify();
                        }
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// 一批投影结果落地。**只有第一批替换**，之后追加。
    ///
    /// 第一批替换而不是清空等：清空会让表格闪一下空白，
    /// 而"旧内容多留 50ms"比"闪一下"好得多。
    fn apply_projection(
        &mut self,
        seq: u64,
        session: pc_core::SessionId,
        batch: ProjectBatch,
        cx: &mut Context<Self>,
    ) {
        let cur_seq = self
            .active_doc()
            .map_or(u64::MAX, |d| d.tree.project.seq);
        if seq != cur_seq || self.session.active() != session {
            // 旧投影的批：整批丢掉。**这条打点就是"连点两次不重复接"的证据** ——
            // 没有它，判据只能看到"总行数没变多"，分不清是丢弃了还是压根没算。
            crate::trace::mark(format!("project:dropped seq={seq} cur={cur_seq}"));
            return;
        }
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        doc.tree.project.batches += 1;
        // **主线程上的那一段**：`push_rows` 的 `Arc` 交换（追加时还要拷已有行）。
        // 这一段直接决定"卡不卡"——它跑在 UI 线程上，长 20ms 就是一帧掉。
        let t = std::time::Instant::now();
        let n = batch.rows.len();
        let last = batch.counts.is_some();
        // V-03：行批落地归视图 `apply_rows`（Full 默认；verifying 批标 unverified，末批带 Counts）。
        let ProjectBatch { rows, counts, first, verifying } = batch;
        doc.view.apply_rows(rows, counts, first, verifying);
        crate::trace::took(format!("project:land rows={n} total={}", doc.rows.len()), t);
        if last {
            // "行齐了"的唯一信号。判据靠它划断一次手势，不必去猜"还要不要再等一批"。
            crate::trace::mark(format!("project:done total={}", doc.rows.len()));
        }
        if doc.view.drop_rename_if_gone() {
            self.cancel_rename(cx);
        }
        cx.notify();
        // 最后一批到了：先贴刷新现场（这也是"行齐了"的唯一信号），再跑诊断选中。
        if last {
            if let Some(r) = self.take_pending_restore() {
                self.restore_after_refresh(r, cx);
            } else {
                self.select_first_row_once(cx);
            }
        }
        if last && !self.folder_diag.pending_diag_select.is_empty() {
            let specs = std::mem::take(&mut self.folder_diag.pending_diag_select);
            for s in specs {
                self.diag_select(&s, cx);
            }
        }
        // 行集齐了才跳：先按顺序走 F7，再查找（与启动时那段的先后一致）。
        if last
            && (!self.folder_diag.pending_diag_nav.is_empty()
                || self.folder_diag.pending_diag_find.is_some()
                || self.folder_diag.pending_diag_find_step.is_some())
        {
            let ops = std::mem::take(&mut self.folder_diag.pending_diag_nav);
            for op in ops {
                self.navigate_difference(op == "prev", cx);
            }
            if let Some(needle) = self.folder_diag.pending_diag_find.take() {
                self.diag_find(&needle, cx);
            }
            // F3 / Shift+F3 必须排在"填词并查一次"**之后**：它测的正是"接着上一处往下"。
            if let Some(backward) = self.folder_diag.pending_diag_find_step.take() {
                self.find_step_key_for_diag(backward, cx);
            }
        }
        // 复制诊断：**行集齐了才有得选**。先铺一批选中，再走真实入口开窗。
        // 对齐类诊断：同样等最后一批行落地。
        if last {
            if let Some(spec) = self.folder_diag.pending_diag_align.take() {
                self.run_diag_align(&spec, cx);
            }
            if let Some(spec) = self.folder_diag.pending_diag_ctx.take() {
                self.run_diag_ctx(&spec, cx);
            }
            // 「双击第 n 行」：走**真实入口**（`dbl_click_row`）。
            // 与右键那条同一个理由——手势合成不了，只能让程序替用户点。
            if let Some(row) = self.folder_diag.pending_diag_dbl.take() {
                self.dbl_click_row(row, cx);
            }
        }
        if last && self.folder_diag.pending_diag_copy.is_some() {
            let (src, mode) = self
                .folder_diag.pending_diag_copy
                .take()
                .unwrap_or((0, pc_core::ConflictMode::NewerWins));
            self.run_select(pc_core::SelectMode::All, cx);
            self.copy_to_other(src, mode, cx);
        }
    }

    /// 扫描结束（完成或被取消）后的收尾。
    ///
    /// T-03：先按 `(session, round)` 认领并复位目标会话的作业现场，再决定是否落地；
    /// 后台会话的结果只写它自己（不动当前活动页）。
    pub(crate) fn finish_scan(
        &mut self,
        session: pc_core::SessionId,
        round: u64,
        out: pc_core::TreeOutcome,
        cx: &mut Context<Self>,
    ) {
        crate::trace::mark(format!(
            "scan:finish cancelled={} dirs={}",
            out.cancelled,
            out.stats.dirs_scanned
        ));
        let active = self.session.active() == session;
        // 先把这一轮作业现场复位（只动发出它的会话；先于会话是否活动的判断）。
        let claimed = {
            let Some(doc) = self.doc_mut_by_id(session) else {
                return;
            };
            if doc.tree.scan.round != round {
                false
            } else {
                doc.tree.scan.busy = false;
                doc.tree.scan.token = None;
                true
            }
        };
        if !claimed {
            return;
        }
        let cancelled = out.cancelled;
        if !active {
            // 后台会话收尾：结果写进它自己的树；切回时按 pending_rebuild 重建投影。
            if !cancelled {
                if let Some(doc) = self.doc_mut_by_id(session) {
                    doc.adopt_outcome(out);
                }
            }
            if let Some(doc) = self.doc_mut_by_id(session) {
                doc.pending_rebuild = true;
            }
            return;
        }
        // 这次是刷新还是首次载入？先读出来（下面要可变借用 self）。
        let was_refresh = self.has_pending_restore();
        let mut will_verify = false;
        let mut note_cancel_refresh = false;
        {
            let Some(doc) = self.doc_mut_by_id(session) else {
                return;
            };
            if cancelled {
                // 取消分两种（04-§5.2.2）：首次载入取消不留半成品；刷新取消保留旧表。
                if !was_refresh {
                    doc.tree.clear();
                    // M7：清行/清计数归视图模型。
                    doc.view.reset_rows();
                    doc.tree.skipped_files = 0;
                    doc.tree.skipped_dirs = 0;
                } else {
                    note_cancel_refresh = true;
                }
            } else {
                doc.adopt_outcome(out);
            }
            will_verify = !cancelled && doc.tree.scan.target_level > 1;
            doc.tree.verifying = will_verify;
        }
        if note_cancel_refresh {
            let roots = self.active_folder_roots_label();
            let line = self.i18n.t(keys::LOG_OP_REFRESH_CANCELLED).to_string();
            self.log_folder_entry_at(&roots, line);
        }
        // 取消的刷新不会再走投影批次，现场快照要在这里丢掉。
        if cancelled {
            if let Some(doc) = self.doc_mut_by_id(session) {
                doc.view.pending_restore = None;
            }
        }
        // 投影（展平 + 每行转视图模型）也是 O(总行数)，必须在后台做。
        self.start_projection(cx);
        if will_verify {
            self.start_verify(cx);
        }
        // 刷新回执：只有"刷新"才写（首次载入由别处记「已打开」）。
        if was_refresh && !cancelled {
            self.log_refresh();
        }
        cx.notify();
    }

    /// 刷新的那几行日志（主句 + 数字段 + 有新检出时的提醒）。
    ///
    /// **两条路共用**：界面刷新在 `finish_scan` 里调，dump 模式的诊断刷新在
    /// `diag_refresh` 里调。分开写的后果是判据看不到日志（只能靠人眼在界面上确认），
    /// 而"日志对不对"恰恰是这类后台动作唯一能复查的痕迹。
    ///
    /// 文案形状（04-§5.2.2 的三态）：主句走键表，数字由界面拼在标签后面 ——
    /// `已刷新` / `与已载入一致 12 · 与已载入不同 3 · 修改时间可疑 1`。
    /// 第三段只在真有关键项时出现，免得每次刷新都挂一串 0。
    pub(crate) fn log_refresh(&mut self) {
        let roots = self.active_folder_roots_label();
        let main = self.i18n.t(keys::LOG_OP_REFRESH).to_string();
        let Some((same, diff, suspects, newly)) = self.active_doc().map(|d| {
            let c = d.counts;
            (
                c.same,
                c.total.saturating_sub(c.same),
                d.tree.marks.len(),
                d.tree.marks_newly,
            )
        }) else {
            self.log_folder_entry_at(&roots, main);
            return;
        };
        let same_l = self.i18n.t(keys::LOG_REFRESH_SAME).to_string();
        let diff_l = self.i18n.t(keys::LOG_REFRESH_DIFF).to_string();
        let susp_l = self.i18n.t(keys::LOG_REFRESH_SUSPECT).to_string();
        let mut parts = vec![format!("{same_l} {same}")];
        if diff > 0 {
            parts.push(format!("{diff_l} {diff}"));
        }
        if suspects > 0 {
            parts.push(format!("{susp_l} {suspects}"));
        }
        // 「已刷新（与已载入一致 12 · 与已载入不同 3）」：汇总与统计一行说清，
        // 对象列是本次刷新的左右根；不再拆成三条重复根路径的行。
        let text = tf!(self.i18n, keys::LOG_WITH_PAREN, main, parts.join(" · "));
        self.log_folder_entry_at(&roots, text);
        if newly > 0 {
            let note = self.i18n.t(keys::LOG_SUSPECT_NEW).to_string();
            self.log_folder_entry_at(&roots, note);
        }
    }

    /// 用户点「取消」。
    pub(crate) fn cancel_scan(&mut self, cx: &mut Context<Self>) {
        // 取消扫描也要掐掉后台校验：它读的是同一批文件，留着只会白读。
        // 同时复位目标会话的作业现场（只动活动会话自己的树门面）。
        if let Some(doc) = self.active_doc_mut() {
            doc.tree.verify.cancel();
            doc.tree.verify.buf.clear();
            doc.tree.scan.cancel();
            // 标记也要落下来：否则那些画淡的 `=` 会一直淡着，像是还在校验。
            doc.tree.verifying = false;
            doc.refresh_rows();
        }
        cx.notify();
    }

}
