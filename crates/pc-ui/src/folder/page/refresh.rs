//! **比较页刷新与自动刷新**（自 compare/scan.rs 拆出，E7）：过滤器切换、F5 刷新、
//! 自动刷新定时器、恢复现场与"已恢复"日志。行为不变。

use super::*;

impl Shell {
    /// 操作报告送进**所属会话控制器**（中枢闭环）：控制器写日志、应用 `session_effect`、
    /// 决定刷新计划；Shell 只负责翻译（调用方给已拼好的三列日志行）与执行副作用。
    pub(crate) fn deliver_op_report(
        &mut self,
        owner: pc_core::command::SessionId,
        report: crate::folder::ops::OpReport,
        lines: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let stamp = now_hms();
        let follow = self.controller_on_report(owner, report, &stamp, lines, false);
        self.apply_op_followup(owner, follow, cx);
    }

    /// 精确比较报告入口（只读）：交所属会话控制器过滤候选/应用标记并写日志，
    /// Shell 只按回执重绘。
    pub(crate) fn deliver_exact_report(
        &mut self,
        owner: pc_core::command::SessionId,
        report: crate::folder::ops::OpReport,
        cx: &mut Context<Self>,
    ) {
        let stamp = now_hms();
        let follow = self.controller_on_report(owner, report, &stamp, Vec::new(), true);
        self.apply_op_followup(owner, follow, cx);
    }

    /// 取所属会话的控制器并把报告交进去（日志/效果/刷新计划都在控制器里形成）。
    fn controller_on_report(
        &mut self,
        owner: pc_core::command::SessionId,
        report: crate::folder::ops::OpReport,
        stamp: &str,
        lines: Vec<String>,
        exact: bool,
    ) -> crate::folder::controller::OpFollowUp {
        let is_active = self.session.active() == owner && self.showing_compare();
        let scroll = if is_active {
            self.chrome()
                .map(|c| f32::from(c.compare_scroll.0.borrow().base_handle.offset().y))
                .unwrap_or(0.0)
        } else {
            0.0
        };
        let Shell { session, i18n, .. } = self;
        let Some(doc) = session.doc_mut(owner) else {
            return crate::folder::controller::OpFollowUp::default();
        };
        // 特别差异路径按该会话左根拼绝对路径（文件夹日志的对象列要可对账的路径）。
        let root0 = doc.path0.clone();
        let Some((ctrl, mut d)) = doc.drive_split() else {
            return crate::folder::controller::OpFollowUp::default();
        };
        let i18n: &crate::I18n = i18n;
        let fmt_special = |path: &str| -> String {
            let obj = crate::progress::abs_line(&root0, &path.replace('\\', "/"));
            let action = i18n.t(keys::LOG_EXACT_MARKED_SPECIAL).to_string();
            crate::i18n::tf!(i18n, keys::LOG_FOLDER_ENTRY_FORMAT, obj, action)
        };
        if exact {
            ctrl.on_exact_report(report, stamp, is_active, owner, scroll, &mut d, &fmt_special)
        } else {
            ctrl.on_op_report(
                report, stamp, lines, is_active, owner, scroll, &mut d, &fmt_special,
            )
        }
    }

    /// 执行控制器回执（Shell 只做机械执行：重绘 / 树分段回填 / 全量扫描）。
    fn apply_op_followup(
        &mut self,
        owner: pc_core::command::SessionId,
        follow: crate::folder::controller::OpFollowUp,
        cx: &mut Context<Self>,
    ) {
        let active = self.session.active() == owner && self.showing_compare();
        if !follow.applied_special.is_empty() && active {
            cx.notify();
        }
        if active {
            if let Some(plan) = follow.refresh {
                match plan {
                    crate::folder::controller::RefreshPlan::Scoped { affected } => {
                        if self.dump_mode {
                            if self.try_refresh_scoped_sync(&affected, cx) {
                                cx.notify();
                            } else {
                                self.refresh_now(cx);
                            }
                        } else if !self.start_scoped_refresh(&affected, cx) {
                            self.refresh_now(cx);
                        }
                    }
                    crate::folder::controller::RefreshPlan::Full => {
                        // 控制器 `refresh(AfterOp)` 已取消旧作业并写好恢复快照；这里只起扫描。
                        self.start_scan(cx);
                        self.arm_auto_refresh(cx);
                        cx.notify();
                    }
                }
            }
        }
    }

    /// 分段增量刷新（T-06）：**UI 模式后台线程**（重扫重判是文件 IO）；主线程只做资格检查与装回。
    /// 返回 `false` = 立即回退全量（无树、在途作业互斥、非目录树等）。
    fn start_scoped_refresh(&mut self, affected: &[String], cx: &mut Context<Self>) -> bool {
        let fs = self.fs.clone();
        let owner = self.session.active();
        let Some(doc) = self.active_doc_mut() else {
            return false;
        };
        if doc.kind == pc_core::command::ModuleKind::Text || !doc.loaded() {
            return false;
        }
        if doc.tree.scan.busy || doc.tree.verify.busy {
            return false;
        }
        let Some(snapshot) = doc.tree.snapshot() else {
            return false;
        };
        let left = doc.path0.clone();
        let right = doc.path1.clone();
        let opts = doc.tree.options(doc.rules());
        let root = snapshot.root.clone();
        let affected_bg = affected.to_vec();
        self.pending_async_enter();
        let task = cx.background_executor().spawn(async move {
            // 只有目录树会话可分段；两文件会话（单行）走全量。目录判定在后台做。
            if fs.is_dir(&left) != Some(true) || fs.is_dir(&right) != Some(true) {
                return None;
            }
            let hasher = pc_platform::file_hash::FileHasher::new();
            let mut root = root;
            let out = pc_core::refresh_scoped(
                &mut root,
                fs.as_ref(),
                &left,
                &right,
                &opts,
                &hasher,
                &affected_bg,
                None,
            );
            Some((root, out))
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |shell, cx| {
                shell.finish_scoped_refresh(owner, res, cx);
            });
        })
        .detach();
        true
    }

    /// 后台分段刷新完成：按原口径应用（失败/回退 → 全量扫描）。
    fn finish_scoped_refresh(
        &mut self,
        owner: pc_core::command::SessionId,
        res: Option<(pc_core::Node, pc_core::ScopedOutcome)>,
        cx: &mut Context<Self>,
    ) {
        self.pending_async_leave();
        let active = self.session.active() == owner;
        let Some((root, out)) = res else {
            if active {
                self.refresh_now(cx);
            }
            return;
        };
        if !out.changed {
            // 没给出变化时不能当成“不用刷”：只有明确取消才静默收尾；
            // 其余（含 affected 归一化后为空导致的无变化）一律全量兜底，宁可多扫一遍也不留旧树。
            if active && !out.cancelled {
                self.refresh_now(cx);
            } else if active {
                cx.notify();
            }
            return;
        }
        let applied = if let Some(doc) = self.session.doc_mut(owner) {
            let CompareDoc { tree, view, .. } = doc;
            tree.apply_scoped(root, out.marks, &mut view.expanded)
        } else {
            false
        };
        let ok = applied && {
            if let Some(doc) = self.session.doc_mut(owner) {
                doc.refresh_rows();
                true
            } else {
                false
            }
        };
        if !ok {
            if active {
                self.refresh_now(cx);
            }
            return;
        }
        if active {
            self.log_refresh();
            self.arm_auto_refresh(cx);
            cx.notify();
        }
    }

    /// 分段增量刷新同步路径（dump 模式/诊断同步路径）。
    /// 返回 `false` = 应回退全量（无树、在途作业互斥、`affected` 未知父目录等）。
    fn try_refresh_scoped_sync(&mut self, affected: &[String], _cx: &mut Context<Self>) -> bool {
        let fs = self.fs.clone();
        let session = self.session.active();
        let Some(doc) = self.active_doc_mut() else {
            return false;
        };
        if doc.kind == pc_core::command::ModuleKind::Text || !doc.loaded() {
            return false;
        }
        // 与在途全量扫描/升级互斥：忙时回退全量（refresh_now 会先取消旧作业）。
        if doc.tree.scan.busy || doc.tree.verify.busy {
            return false;
        }
        let Some(snapshot) = doc.tree.snapshot() else {
            return false;
        };
        let left = doc.path0.clone();
        let right = doc.path1.clone();
        let opts = doc.tree.options(doc.rules());
        // 只有目录树会话可分段；两文件会话（单行）走全量。
        if fs.is_dir(&left) != Some(true) || fs.is_dir(&right) != Some(true) {
            return false;
        }
        let hasher = pc_platform::file_hash::FileHasher::new();
        let mut root = snapshot.root.clone();
        let out = pc_core::refresh_scoped(
            &mut root,
            fs.as_ref(),
            &left,
            &right,
            &opts,
            &hasher,
            affected,
            None,
        );
        if !out.changed {
            return !out.fallback && !out.cancelled;
        }
        let applied = {
            let doc = &mut *doc;
            let doc_any: &mut CompareDoc = doc;
            let CompareDoc { tree, view, .. } = doc_any;
            tree.apply_scoped(root, out.marks, &mut view.expanded)
        };
        if !applied {
            return false;
        }
        doc.refresh_rows();
        let _ = session;
        self.log_refresh();
        self.arm_auto_refresh(_cx);
        true
    }

    /// 换视图过滤器：**不重扫磁盘，只重投影**。
    ///
    /// 大目录里用户真正关心的往往只是那几个差异项。过滤在内存的树上做，
    /// 行集从"一百万个"变成"几十个"——内存、投影、滚动全都跟着降下来。
    pub(crate) fn set_filter(&mut self, filter: pc_core::ViewFilter, cx: &mut Context<Self>) {
        // 文本页：过滤器真的重排显示行；文本分支收在 `text/entry.rs`（跨页入口）。
        if self.text_try_set_filter(filter, cx) {
            return;
        }
        let changed = self
            .active_doc_mut()
            .is_some_and(|doc| doc.set_filter(filter));
        if !changed {
            return;
        }
        self.start_projection(cx);
        cx.notify();
    }

    /// F5 / 工具栏「刷新」：重扫磁盘，扫完**按行身份把现场贴回去**（P4）。
    ///
    /// 展开态由 `Expanded` 自己活着（重建后 prune 一次），这里只存会被清掉的三样：
    /// 选中、光标、滚动位置。恢复在投影**最后一批**落地之后做——
    /// 早一步行还没齐，贴上去会被下一批的 `push_rows` 冲掉。
    pub(crate) fn refresh_now(&mut self, cx: &mut Context<Self>) {
        self.refresh_with(crate::folder::controller::RefreshCause::Manual, cx);
    }

    /// 按原因刷新（C-09 驱动门面）：控制器 `refresh(cause)` 决定刷新计划并保留现场，
    /// Shell 只执行后台扫描 / 分段回填与心跳重置。
    pub(crate) fn refresh_with(
        &mut self,
        cause: crate::folder::controller::RefreshCause,
        cx: &mut Context<Self>,
    ) {
        // 行集要重建，正在改的那个名字没有落脚点了：先收掉（不提交）。
        self.cancel_rename(cx);
        let session = self.session.active();
        let scroll = self
            .chrome()
            .map(|c| f32::from(c.compare_scroll.0.borrow().base_handle.offset().y))
            .unwrap_or(0.0);
        let plan = if let Some(doc) = self.active_doc_mut() {
            let CompareDoc { folder, tree, view, .. } = doc;
            folder
                .as_mut()
                .map(|ctrl| ctrl.refresh(cause, tree, view, session, scroll))
        } else {
            None
        };
        match plan {
            Some(crate::folder::controller::RefreshPlan::Scoped { affected }) => {
                let ok = if self.dump_mode {
                    self.try_refresh_scoped_sync(&affected, cx)
                } else {
                    self.start_scoped_refresh(&affected, cx)
                };
                if !ok {
                    // 分段不可行：回退全量（带恢复快照）。
                    self.refresh_now(cx);
                }
            }
            _ => {
                self.start_scan(cx);
                // 倒计时重来：手动刷完不该 5 秒后再被定时器刷一遍。
                //（定时器自己那一拍也走这里——重新装一次，等于"上一拍结束、下一拍重算"。）
                self.arm_auto_refresh(cx);
                cx.notify();
            }
        }
    }

    /// 重新装当前活动页的心跳任务（重算倒计时 / 按新规则换节拍）。
    ///
    /// 由入口在**需要重置倒计时**时调用（手动刷新、切会话、改规则、启动）：
    /// 实际登记/顶替/注销走全软件唯一心跳单槽（`common/heartbeat.rs`）；
    /// 间隔取**当前会话规则快照** `rules.auto_refresh_sec`（`0` = 不登记，
    /// 槽空即停、不空转）；全局选项只影响新会话默认。
    pub(crate) fn arm_auto_refresh(&mut self, cx: &mut Context<Self>) {
        match self.heartbeat_target() {
            Some((owner, secs)) if secs > 0 => {
                self.heartbeat_register_page(owner, secs, cx);
            }
            _ => {
                if self.heartbeat.owner().is_some() || self.heartbeat_task.is_some() {
                    self.heartbeat_unregister();
                }
            }
        }
    }

    /// 首次载入后把**光标放到左边第一行**（04-§9.4 的补注，搭档 2026-11-05 定）。
    ///
    /// 不这么做的话，刚进页面时"没有光标"，光标行该亮哪一侧说不清 ——
    /// 两侧都亮过（实报），用户第一下按方向键也不知道会作用在哪边。
    ///
    /// **只放光标、不写选中集**：选中意味着"后续操作的对象"（复制 / 删除都看它），
    /// 程序替用户选中第一行，一按 Ctrl+X 就动了它。视觉上光标行已经是左侧浅蓝，
    /// 与"选中第一行"看起来一样，而键盘立刻跟手。
    /// 只在**第一次**给：换过滤器把选中作废之后不该又自动选回去。
    pub(crate) fn select_first_row_once(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        // M1：“只给一次、不写选中集”的判定归视图模型。
        if doc.view_mut().first_cursor_once() {
            cx.notify();
        }
    }

    /// 刷新收尾：把现场贴回去。次序固定 **展开 → 选择 → 光标 → 滚动**
    /// （展开由 `finish_scan` 的 prune 保证，选择必须在光标之前，滚动最后）。
    pub(crate) fn restore_after_refresh(&mut self, r: PendingRestore, cx: &mut Context<Self>) {
        let from_refresh = r.cause == RestoreCause::Refresh;
        let scroll = r.scroll;
        let want = r.items.len();
        {
            let Some(doc) = self.active_doc_mut() else {
                return;
            };
            let alive = doc.tree.root().map(alive_of).unwrap_or_default();
            // M7：选中/光标按存活行身份恢复归视图模型；trace/滚动/日志/通知留 Shell。
            doc.view.restore_from(r, &alive);
            crate::trace::mark(format!(
                "keep:restore want={want} got={} rows={} sel={:?}",
                doc.sel.len(),
                doc.rows.len(),
                doc.sel.rels()
            ));
        }
        // 行高没变，所以像素位置在刷新前后是同一个刻度。
        if let Some(ch) = self.chrome() {
            ch.compare_scroll
                .0
                .borrow()
                .base_handle
                .set_offset(point(px(0.0), px(scroll)));
        }
        // 「已恢复 X 个展开目录、Y 项选中」——**只有刷新才写**：
        // 这条快照也给展开 / 折叠用（`start_projection_keep`），那些动作不该每点一下
        // 就往日志里塞一行。数字照旧由界面拼在标签后面（文案里不放占位符）。
        if from_refresh {
            self.log_restored();
        }
        cx.notify();
    }

    /// 刷新报告的最后一段：「已恢复 X 个展开目录、Y 项选中」。
    ///
    /// 数字由界面拼在标签后面（文案里不放占位符）。界面路径在 `restore_after_refresh`
    /// 里调，dump 的诊断刷新在 `diag_refresh` 里调 —— 后者走 `rebuild`，
    /// 不经过投影批次的收尾，**不补这一句判据就永远看不到它**。
    pub(crate) fn log_restored(&mut self) {
        let Some((got, dirs)) = self.active_doc().map(|d| (d.sel.len(), d.expanded.len())) else {
            return;
        };
        // 0 个目录、0 项选中：没有现场可贴，别往日志里塞一行"已恢复 0 个…"。
        if got == 0 && dirs == 0 {
            return;
        }
        let head = self.i18n.t(keys::LOG_REFRESH_RESTORED).to_string();
        let dirs_unit = self.i18n.t(keys::LOG_REFRESH_DIRS).to_string();
        let sel_unit = self.i18n.t(keys::LOG_REFRESH_SELECTED).to_string();
        let line = format!("{head} {dirs} {dirs_unit}、{got} {sel_unit}");
        let roots = self.active_folder_roots_label();
        self.log_folder_entry_at(&roots, line);
    }


}

/// 日志行时间戳（`HH:MM:SS`）：壳层取一次时钟，控制器只管写行。
fn now_hms() -> String {
    pc_platform::clock::now().hms()
}
