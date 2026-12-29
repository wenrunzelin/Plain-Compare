//! **文本页文件 IO 异步编排**（2026-12-19）：打开 / 重载 / 保存 / 外部改动心跳。
//!
//! 口径：
//! - 读盘、解码、切行、对齐、原子写、mtime 探测全在 `background_executor` 上跑；
//!   后台只碰 `Send` 的纯数据（`PreparedOpen` / `ReloadBatchJob` / `SaveJob` / `HeartbeatJob`）；
//! - 主线程只做「开始」与「装回」两段（`begin_*` / `finish_*`）：`begin_*` 取快照/校验/拷贝
//!   `Arc` 行表，`finish_*` 装回行表/对齐/日志/提示并 `cx.notify`；
//! - 在途期间 `TextPage.io_busy` 让位编辑（防写盘/重读撞上编辑）；每次打开/重载带代次
//!   `load_gen`，切会话/换页/新请求即作废旧结果；保存按文档登记在途侧与「写完接着做什么」；
//! - `dump_mode` 保留同步路径（同一份 `TextView` 同步接口），保证 `--dump-state` 判据
//!   一次写快照时状态就是终态（与文件夹扫描 `dump_mode` 同一口径）。

use std::time::Instant;

use gpui::*;
use pc_core::command::SessionId;
use pc_core::AppError;
use pc_core::lang::keys;
use pc_core::text::contract::{ReloadReason, SaveErr};
use pc_platform::page_session::PreparedOpen;

use crate::text::shell_state::{AfterSave, PendingSaves};
use crate::view::{SaveNote, TextView};
use crate::Shell;

impl Shell {
    fn same_text_view(&self, doc: SessionId, view_id: EntityId) -> bool {
        self.session.doc(doc)
            .and_then(|d| d.text_view_ref())
            .is_some_and(|v| v.entity_id() == view_id)
    }

    // ------------------------------------------------------------ 打开（异步）

    /// 打开文本页：UI 模式异步（建占位视图 → 后台读盘/对齐 → 装回）；dump 模式同步。
    pub(crate) fn open_text_live(&mut self, cx: &mut Context<Self>) {
        if self.dump_mode {
            self.open_text_live_sync(cx);
            return;
        }
        self.open_text_live_async(cx);
    }

    fn open_text_live_async(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else {
            return;
        };
        if doc.kind() != pc_core::command::ModuleKind::Text {
            return;
        }
        if doc.problem0().is_some() || doc.problem1().is_some() {
            return;
        }
        let (l, r) = (doc.path0().clone(), doc.path1().clone());
        if doc.has_text_view() {
            return; // 已开：切回已有会话不重建
        }
        let settings = self.config.effective().clone();
        let rules = doc.rules().text.clone();
        let opts = rules.to_align_options();
        let theme = self.theme;
        let metrics = self.metrics;
        let family = self.content_family.clone();
        let size = self.content_size;
        let lang = self.i18n.pack_clone();
        let view = cx.new(|cx| TextView::new(&settings, theme, metrics, family, size, lang, cx));
        let rows = self.commands.rows().to_vec();
        view.update(cx, |v, _| {
            v.page_mut().register_shortcuts(&rows);
        });
        view.update(cx, |v, _| {
            v.page_mut().set_text_rules(&rules);
            v.set_io_busy(true);
        });
        let doc_id = self.session.active();
        if let Some(doc) = self.active_doc_mut() {
            doc.install_text_view(view.clone());
        }
        self.text_shell.text_view_sub = Some(cx.observe(&view, |this, _tv, cx| {
            this.sync_text_edit_log(cx);
        }));
        self.text_shell.load_gen = self.text_shell.load_gen.wrapping_add(1);
        let load_gen = self.text_shell.load_gen;
        self.text_shell.loading = Some(doc_id);
        self.text_shell.hb_seen = None;

        let (l_bg, r_bg) = (l.clone(), r.clone());
        let settings_bg = settings.clone();
        let task = cx.background_executor().spawn(async move {
            let t0 = Instant::now();
            let prepared =
                pc_platform::page_session::PageSession::build_open(&settings_bg, opts, &l_bg, &r_bg);
            (prepared, t0)
        });
        cx.spawn(async move |this, cx| {
            let (prepared, started) = task.await;
            let _ = this.update(cx, |shell, cx| {
                shell.finish_text_open(doc_id, view, load_gen, prepared, started, l, r, cx);
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_text_open(
        &mut self,
        doc_id: SessionId,
        view: Entity<TextView>,
        load_gen: u64,
        prepared: PreparedOpen,
        started: Instant,
        l: String,
        r: String,
        cx: &mut Context<Self>,
    ) {
        if self.text_shell.load_gen != load_gen {
            return; // 已有更新的打开/重载请求
        }
        self.text_shell.loading = None;
        if !self.same_text_view(doc_id, view.entity_id()) {
            return;
        }
        let PreparedOpen { session, sides } = prepared;
        let (lines, bytes) = {
            let mut lines = 0u64;
            let mut bytes = 0u64;
            for i in 0..2usize {
                if let Ok(f) = session.file(i) {
                    let facts = f.facts_snapshot();
                    lines += u64::from(facts.lines);
                    bytes += facts.bytes;
                }
            }
            (lines, bytes)
        };
        view.update(cx, |tv, cx| {
            tv.install_prepared_open(session);
            cx.notify();
        });
        // 文本会话进页：向会话控制器挂号「退出前清 `.pcbak_`」（关页/分离/退出销号）。
        crate::session::controller::register_text_backup_work(self, doc_id, &l, &r);
        if crate::trace::on() {
            crate::trace::took(format!("text:open lines={lines} bytes={bytes}"), started);
        }
        let hms = Self::now_hms();
        let loaded_word = self.i18n.t(keys::TXT_LOADED).to_string();
        let ro_word = self.i18n.t(keys::TXT_READ_ONLY).to_string();
        let mut log_lines: Vec<String> = Vec::new();
        for (i, path) in [(0usize, &l), (1usize, &r)] {
            match &sides[i] {
                Ok(readonly) => {
                    log_lines.push(self.log_entry_text(path, "", &loaded_word));
                    if *readonly {
                        log_lines.push(self.log_entry_text(path, "", &ro_word));
                    }
                }
                Err(e) => {
                    let why = self.i18n.m(&e.msg());
                    let line = self.i18n.f(keys::TXT_LOAD_FAILED_WHY, &[why]);
                    log_lines.push(self.log_entry_text(path, "", &line));
                }
            }
        }
        if let Some(doc) = self.session.doc_mut(doc_id) {
            for line in log_lines {
                doc.log_line(&hms, line);
            }
        }
        self.text_shell.hb_seen = None;
        self.arm_text_heartbeat(cx);
        // 打开完成后执行文本页造现场诊断（原同步打开路径里紧跟 reload_text 的那一段）。
        if self.folder_diag.take_text_open_diag() {
            self.apply_text_open_diag(cx);
        }
        cx.notify();
    }

    /// 文本页打开后的诊断造现场（`text_fill` / `text_dirty_rows` / `text_save` /
    /// `text_save_ask` / `scroll3_rows` / `text_edit2` / `text_save2` / `toggle_ignore_ws`）。
    /// 与同步打开路径（`session_shell.rs::open_or_activate_ruled_sync`）同一套顺序与入口。
    fn apply_text_open_diag(&mut self, cx: &mut Context<Self>) {
        let fills = pc_platform::diag::get().text_fill.clone();
        for (row, bytes) in fills {
            if let Some(v) = self.active_doc().and_then(|d| d.text_view()) {
                let text = "x".repeat(bytes);
                v.update(cx, |tv, _| {
                    tv.page_mut().set_row_text(row, 0, &text);
                });
            }
        }
        if let Some(n) = pc_platform::diag::get().text_dirty_rows {
            if let Some(v) = self.active_doc().and_then(|d| d.text_view()) {
                v.update(cx, |tv, _| {
                    let _ = tv.page_mut().diag_make_dirty_rows(n);
                });
            }
        }
        if let Some(side) = pc_platform::diag::get().text_save {
            let _ = self.save_text_side_now(side, cx);
        }
        if let Some(side) = pc_platform::diag::get().text_save_ask {
            let _ = self.save_text_side(side.min(1), cx);
        }
        if let Some(target) = pc_platform::diag::get().scroll3_rows {
            if let Some(v) = self.active_doc().and_then(|d| d.text_view()) {
                v.update(cx, |tv, _| tv.page_mut().goto_row(target));
            }
        }
        if let Some((row, text)) = pc_platform::diag::get().text_edit2.clone() {
            if let Some(v) = self.active_doc().and_then(|d| d.text_view()) {
                v.update(cx, |tv, _| {
                    tv.page_mut().set_row_text(row, 0, &text);
                });
            }
        }
        if pc_platform::diag::get().text_save2 {
            let side = pc_platform::diag::get().text_save.unwrap_or(0);
            let _ = self.save_text_side_now(side, cx);
        }
        for _ in 0..pc_platform::diag::get().toggle_ignore_ws.unwrap_or(0) {
            self.toggle_ignore_whitespace(cx);
        }
    }

    // ------------------------------------------------------------ 重载（异步）

    /// 重读指定侧：UI 模式异步（后台读盘 + 重建对齐 → 装回）；dump 模式同步。
    pub(crate) fn reload_text_sides(
        &mut self,
        reason: ReloadReason,
        sides: &[usize],
        cx: &mut Context<Self>,
    ) {
        if self.dump_mode {
            self.reload_text_sides_sync(reason, sides, cx);
            return;
        }
        self.reload_text_sides_async(reason, sides, cx);
    }

    fn reload_text_sides_async(
        &mut self,
        reason: ReloadReason,
        sides: &[usize],
        cx: &mut Context<Self>,
    ) {
        if self.text_shell.loading.is_some() {
            return; // 已在打开/重载：新一拍让位
        }
        let doc_id = self.session.active();
        let Some(view) = self.session.doc(doc_id).and_then(|d| d.text_view()) else {
            self.reload_text_now(cx);
            return;
        };
        if self
            .text_shell
            .saves
            .get(&doc_id)
            .is_some_and(|p| p.any())
        {
            return; // 保存写入在途：不并发重读
        }
        let uniq = crate::text::event::unique_sides(sides);
        let job = view.update(cx, |tv, _| {
            let job = tv.begin_reload_batch(&uniq, reason);
            tv.set_io_busy(true);
            job
        });
        let (p0, p1) = self
            .session.doc(doc_id)
            .map(|d| (d.path0().clone(), d.path1().clone()))
            .unwrap_or_default();
        self.text_shell.load_gen = self.text_shell.load_gen.wrapping_add(1);
        let load_gen = self.text_shell.load_gen;
        self.text_shell.loading = Some(doc_id);
        let task = cx.background_executor().spawn(async move { job.run() });
        cx.spawn(async move |this, cx| {
            let done = task.await;
            let _ = this.update(cx, |shell, cx| {
                shell.finish_text_reload(doc_id, view, load_gen, reason, p0, p1, done, cx);
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_text_reload(
        &mut self,
        doc_id: SessionId,
        view: Entity<TextView>,
        load_gen: u64,
        reason: ReloadReason,
        p0: String,
        p1: String,
        done: pc_platform::page_session::ReloadBatchDone,
        cx: &mut Context<Self>,
    ) {
        if self.text_shell.load_gen != load_gen {
            return;
        }
        self.text_shell.loading = None;
        if !self.same_text_view(doc_id, view.entity_id()) {
            return;
        }
        let outcomes = view.update(cx, |tv, cx| {
            let outs = tv.finish_reload_batch(done);
            cx.notify();
            outs
        });
        let hms = Self::now_hms();
        let fail_word = self.i18n.t(keys::TXT_SAVE_FAILED).to_string();
        let mut any = false;
        for (side, res) in outcomes {
            let path = if side == 0 { p0.clone() } else { p1.clone() };
            match res {
                Ok(out) => {
                    any |= out.changed;
                    self.push_text_reload_log_to(doc_id, &path, &out.note, &hms);
                }
                Err(e) => {
                    let why = self.i18n.m(&e.msg());
                    let line = self.log_entry_text(&path, "", &format!("{fail_word}：{why}"));
                    if let Some(doc) = self.session.doc_mut(doc_id) {
                        doc.log_line(&hms, line);
                    }
                }
            }
        }
        if any
            || reason == ReloadReason::UserReload
            || reason == ReloadReason::SaveVerify
        {
            self.text_shell.hb_seen = None;
        }
        cx.notify();
    }

    // ------------------------------------------------------------ 保存（异步）

    /// 保存一侧：UI 模式异步（mtime 探测 → 主线程取块 → 后台写盘+重建对齐 → 装回）；dump 模式同步。
    pub(crate) fn save_text_side_live(&mut self, side: usize, cx: &mut Context<Self>) -> bool {
        if self.dump_mode {
            self.save_text_side_live_sync(side, cx)
        } else {
            self.save_text_side_start(side, None, cx)
        }
    }

    /// 所有脏侧保存（不问）：UI 模式异步发起（不等完成）；dump 模式同步。
    pub(crate) fn save_dirty_text_sides_now(&mut self, cx: &mut Context<Self>) -> bool {
        if self.dump_mode {
            return self.save_dirty_text_sides_now_sync(cx);
        }
        self.save_dirty_text_sides_now_async(None, cx)
    }

    /// 所有脏侧保存后执行 `after`（关脏页 / 保存并重新载入）：全部落盘后由主线程收尾。
    pub(crate) fn save_dirty_text_sides_then(
        &mut self,
        after: AfterSave,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.dump_mode {
            let any = self.save_dirty_text_sides_now_sync(cx);
            self.run_after_save(after, cx);
            return any;
        }
        self.save_dirty_text_sides_now_async(Some(after), cx)
    }

    /// 异步发起「保存所有脏侧」，全部完成后执行可选收尾（无脏侧时收尾立即执行）。
    pub(crate) fn save_dirty_text_sides_now_async(
        &mut self,
        after: Option<AfterSave>,
        cx: &mut Context<Self>,
    ) -> bool {
        let doc_id = self.session.active();
        let dirty: Vec<usize> = self
            .session.doc(doc_id)
            .and_then(|d| d.text_view_ref())
            .map(|v| {
                let pg = v.read(cx).page();
                (0..2usize).filter(|s| pg.is_dirty(*s)).collect()
            })
            .unwrap_or_default();
        if dirty.is_empty() {
            if let Some(a) = after {
                self.run_after_save(a, cx);
            }
            return false;
        }
        let mut started = false;
        for side in dirty {
            started |= self.save_text_side_start(side, None, cx);
        }
        if let Some(a) = after {
            if self.text_shell.saves.contains_key(&doc_id) {
                if let Some(p) = self.text_shell.saves.get_mut(&doc_id) {
                    p.after.push(a);
                }
            } else {
                self.run_after_save(a, cx);
            }
        }
        started
    }

    /// 发起一侧异步保存：登记在途 → 后台只读 mtime 守卫 → 主线程 flush/取块 → 后台写盘+对齐 → 装回。
    fn save_text_side_start(
        &mut self,
        side: usize,
        after: Option<AfterSave>,
        cx: &mut Context<Self>,
    ) -> bool {
        let side = side.min(1);
        let doc_id = self.session.active();
        let Some(view) = self.session.doc(doc_id).and_then(|d| d.text_view()) else {
            return false;
        };
        let (dirty, mtime_ns, path, keep_backup) = {
            let Some(doc) = self.session.doc(doc_id) else {
                return false;
            };
            let pg = view.read(cx).page();
            (
                pg.is_dirty(side),
                pg.file_facts(side).map(|f| f.mtime_ns),
                if side == 0 {
                    doc.path0().clone()
                } else {
                    doc.path1().clone()
                },
                doc.rules().text.keep_backup,
            )
        };
        if !dirty {
            return false;
        }
        if self
            .text_shell
            .saves
            .get(&doc_id)
            .is_some_and(|p| p.sides[side])
        {
            // 同一侧已在写：不重复起作业；把收尾挂在现有在途上
            if let (Some(a), Some(p)) = (after, self.text_shell.saves.get_mut(&doc_id)) {
                p.after.push(a);
            }
            return true;
        }
        let user_said_ok = std::mem::take(&mut self.text_shell.stale_ok_once)
            || matches!(self.diag_save_confirm, Some(true));
        // 进度由登记方（文本页）自己建、自己更新（写盘线程调 sink 写原子）。
        let name = std::path::Path::new(&path)
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| path.clone());
        let total = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let prog = crate::app::work_desk::WorkProgress::new(name, total);
        crate::session::controller::begin_text_save_work(
            self,
            doc_id,
            side,
            std::sync::Arc::clone(&prog),
        );
        let entry = self
            .text_shell
            .saves
            .entry(doc_id)
            .or_insert_with(PendingSaves::default);
        entry.sides[side] = true;
        if let Some(a) = after {
            entry.after.push(a);
        }
        entry.progress[side] = Some(std::sync::Arc::clone(&prog));
        // 冻结前先把未落笔的行内缓冲提交掉（冻结期间 `interact` 的 flush 便是空操作），
        // 再冻结编辑为只读态（该侧编码行居中显示「仅浏览」+ 进度条），写盘结束即恢复读写。
        view.update(cx, |tv, _| tv.flush_inline_for_save());
        view.update(cx, |tv, cx| {
            tv.begin_save_freeze(side, std::sync::Arc::clone(&prog), cx);
        });
        let hms = Self::now_hms();
        let view_id = view.entity_id();
        let path_bg = path.clone();
        let task = cx.background_executor().spawn(async move {
            if mtime_ns.is_none() {
                return false;
            }
            let now_ms = pc_platform::fs_write::mtime_ms(&path_bg);
            crate::text::event::save_stale_blocked(mtime_ns.unwrap_or(0), now_ms, user_said_ok)
        });
        cx.spawn(async move |this, cx| {
            let blocked = task.await;
            let _ = this.update(cx, |shell, cx| {
                shell.after_text_stale_probe(doc_id, view, view_id, side, hms, path, blocked, cx);
            });
        })
        .detach();
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn after_text_stale_probe(
        &mut self,
        doc_id: SessionId,
        view: Entity<TextView>,
        view_id: EntityId,
        side: usize,
        hms: String,
        path: String,
        blocked: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.same_text_view(doc_id, view_id) {
            self.finish_text_save_track(doc_id, side, cx);
            return;
        }
        if blocked {
            let fail_word = self.i18n.t(keys::TXT_SAVE_FAILED).to_string();
            let stale_word = self.i18n.t(keys::TXT_STALE_REASON).to_string();
            let line = self.log_entry_text(&path, "", &format!("{fail_word}：{stale_word}"));
            if let Some(doc) = self.session.doc_mut(doc_id) {
                doc.log_line(&hms, line);
            }
            self.finish_text_save_track(doc_id, side, cx);
            cx.notify();
            return;
        }
        // 主线程：flush 行内缓冲 + 取编辑块/只读校验（无盘 IO）
        let sink = self
            .text_shell
            .saves
            .get(&doc_id)
            .and_then(|p| p.progress[side.min(1)].as_ref())
            .map(|p| p.sink());
        let keep_backup = self
            .session
            .doc(doc_id)
            .map(|d| d.rules().text.keep_backup)
            .unwrap_or(false);
        let begin = view.update(cx, |tv, _| tv.begin_save_with(side, sink, keep_backup));
        match begin {
            Ok(Some(job)) => {
                let started = Instant::now();
                let task = cx.background_executor().spawn(async move { job.run() });
                cx.spawn(async move |this, cx| {
                    let res = task.await;
                    let _ = this.update(cx, |shell, cx| {
                        shell.finish_text_save_write(
                            doc_id, view, view_id, side, hms, path, started, res, cx,
                        );
                    });
                })
                .detach();
            }
            Ok(None) => {
                // 没有可写块（与同步 SaveNote::Nothing 一致：不记日志）
                self.finish_text_save_track(doc_id, side, cx);
                cx.notify();
            }
            Err(e) => {
                let note = match e {
                    SaveErr::ReadOnly => SaveNote::ReadOnly,
                    other => SaveNote::Failed(other.msg()),
                };
                self.apply_text_save_note(doc_id, &path, &hms, &note);
                self.finish_text_save_track(doc_id, side, cx);
                cx.notify();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_text_save_write(
        &mut self,
        doc_id: SessionId,
        view: Entity<TextView>,
        view_id: EntityId,
        side: usize,
        hms: String,
        path: String,
        started: Instant,
        result: Result<pc_platform::page_session::SaveDone, SaveErr>,
        cx: &mut Context<Self>,
    ) {
        if self.same_text_view(doc_id, view_id) {
            let note = view.update(cx, |tv, cx| {
                let n = tv.finish_save(side, result);
                cx.notify();
                n
            });
            if let SaveNote::Saved { bytes } = &note {
                if crate::trace::on() {
                    crate::trace::took(format!("text:save side={side} bytes={bytes}"), started);
                }
            }
            self.apply_text_save_note(doc_id, &path, &hms, &note);
        }
        self.finish_text_save_track(doc_id, side, cx);
        cx.notify();
    }

    /// 一条保存结果写进目标会话日志（与旧 `save_text_side_live` 同文案同口径）。
    fn apply_text_save_note(
        &mut self,
        doc_id: SessionId,
        path: &str,
        hms: &str,
        note: &SaveNote,
    ) -> bool {
        let ok_word = self.i18n.t(keys::TXT_SAVED).to_string();
        let fail_word = self.i18n.t(keys::TXT_SAVE_FAILED).to_string();
        let ro_word = self.i18n.t(keys::TXT_READ_ONLY).to_string();
        let line_and_saved: Option<(String, bool)> =
            match crate::text::event::save_log_of(note) {
                crate::text::event::SaveLog::Saved => {
                    Some((self.log_entry_text(path, "", &ok_word), true))
                }
                crate::text::event::SaveLog::Nothing => None,
                crate::text::event::SaveLog::ReadOnly => Some((
                    self.log_entry_text(path, "", &format!("{fail_word}（{ro_word}）")),
                    false,
                )),
                crate::text::event::SaveLog::Failed(msg) => {
                    let why = self.i18n.m(msg);
                    Some((self.log_entry_text(path, "", &format!("{fail_word}：{why}")), false))
                }
            };
        if let Some((line, saved)) = line_and_saved {
            if let Some(doc) = self.session.doc_mut(doc_id) {
                doc.log_line(hms, line);
            }
            saved
        } else {
            false
        }
    }

    /// 一侧保存结束：清在途标记；该文档没有在途侧了就取走并执行收尾动作。
    fn finish_text_save_track(&mut self, doc_id: SessionId, side: usize, cx: &mut Context<Self>) {
        // 这一侧写盘结束（成功 / 失败 / 被拦 / 无内容）：解除该侧冻结，恢复读写。
        if let Some(v) = self.session.doc(doc_id).and_then(|d| d.text_view()) {
            v.update(cx, |tv, cx| {
                tv.page_mut().end_save_freeze(side);
                cx.notify();
            });
        }
        let mut take = false;
        if let Some(p) = self.text_shell.saves.get_mut(&doc_id) {
            p.sides[side] = false;
            p.progress[side.min(1)] = None;
            if !p.any() {
                take = true;
            }
        }
        // 这一侧收尾（成功/失败/被拦/取消/无内容）：报告会话控制器销号。
        crate::session::controller::finish_text_save_work(self, doc_id, side);
        crate::session::controller::sync_pending_saves(self, cx);
        let mut after = Vec::new();
        if take {
            if let Some(p) = self.text_shell.saves.remove(&doc_id) {
                after = p.after;
            }
        }
        for a in after {
            self.run_after_save(a, cx);
        }
        // 退出闸：退出请求曾被在途写盘暂缓、这里销号后登记处已无阻塞项 → 续退。
        self.try_finish_quit(cx);
    }

    /// 保存完成后的收尾动作（关脏页 / 保存并重新载入核对）。
    fn run_after_save(&mut self, after: AfterSave, cx: &mut Context<Self>) {
        match after {
            AfterSave::CloseSession(id) => {
                if self.session.doc(id).is_none() {
                    return;
                }
                let still = self
                    .session
                    .doc(id)
                    .and_then(|d| d.text_view_ref())
                    .map(|v| {
                        let pg = v.read(cx).page();
                        pg.is_dirty(0) || pg.is_dirty(1)
                    })
                    .unwrap_or(false);
                if still {
                    crate::session::controller::cancel_close_queue(self);
                    let req = pc_core::prompt::PromptRequest::message(
                        keys::TXT_SAVE_FAILED,
                        keys::TXT_CLOSE_SAVE_FAILED,
                    );
                    self.prompt_action = None;
                    self.show_prompt(req, cx);
                } else {
                    self.close_session_now(id, cx);
                    crate::session::controller::continue_close_queue(self, cx);
                }
            }
            AfterSave::QuitAfterSave { doc, flavor } => {
                let still = self
                    .session
                    .doc(doc)
                    .and_then(|d| d.text_view_ref())
                    .map(|v| {
                        let pg = v.read(cx).page();
                        pg.is_dirty(0) || pg.is_dirty(1)
                    })
                    .unwrap_or(false);
                if still {
                    let req = pc_core::prompt::PromptRequest::message(
                        keys::TXT_SAVE_FAILED,
                        keys::TXT_QUIT_SAVE_FAILED,
                    );
                    self.prompt_action = None;
                    self.show_prompt(req, cx);
                    return;
                }
                self.resume_quit(flavor, cx);
            }
            AfterSave::ReloadVerify { doc, sides } => {
                if self.session.active() != doc {
                    return;
                }
                let still = self
                    .session.doc(doc)
                    .and_then(|d| d.text_view_ref())
                    .map(|v| v.read(cx).page().first_dirty_side().is_some())
                    .unwrap_or(false);
                if still {
                    let req = pc_core::prompt::PromptRequest::message(
                        keys::TXT_RELOAD_BLOCKED_TITLE,
                        keys::TXT_RELOAD_SAVE_FAILED,
                    );
                    self.prompt_action = None;
                    self.show_prompt(req, cx);
                } else if !sides.is_empty() {
                    self.reload_text_sides(ReloadReason::SaveVerify, &sides, cx);
                }
            }
        }
    }

    // ------------------------------------------------------------ 心跳（异步）

    /// 外部改动一拍：UI 模式异步只读 mtime/size（后台探测 → 主线程弹确认）；dump 模式同步。
    pub(crate) fn text_heartbeat_tick(&mut self, cx: &mut Context<Self>) {
        if self.dump_mode {
            self.text_heartbeat_tick_sync(cx);
            return;
        }
        if self.picker_busy
            || self.prompt.is_some()
            || self.text_shell.hb_checking
            || self.text_shell.loading.is_some()
        {
            return;
        }
        let doc_id = self.session.active();
        let Some(view) = self.session.doc(doc_id).and_then(|d| d.text_view()) else {
            return;
        };
        if self
            .text_shell
            .saves
            .get(&doc_id)
            .is_some_and(|p| p.any())
        {
            return;
        }
        let job = view.read(cx).heartbeat_job();
        let load_gen = self.text_shell.load_gen;
        let hb_gen = self.text_shell.hb_gen;
        self.text_shell.hb_checking = true;
        let task = cx.background_executor().spawn(async move { job.run() });
        cx.spawn(async move |this, cx| {
            let hits = task.await;
            let _ = this.update(cx, |shell, cx| {
                shell.finish_text_heartbeat(doc_id, view, load_gen, hb_gen, hits, cx);
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_text_heartbeat(
        &mut self,
        doc_id: SessionId,
        view: Entity<TextView>,
        load_gen: u64,
        hb_gen: u64,
        hits: Vec<(usize, u64)>,
        cx: &mut Context<Self>,
    ) {
        self.text_shell.hb_checking = false;
        if self.text_shell.load_gen != load_gen
            || self.text_shell.hb_gen != hb_gen
            || self.session.active() != doc_id
            || !self.same_text_view(doc_id, view.entity_id())
        {
            return;
        }
        match crate::text::event::heartbeat_hits_step(&hits, self.text_shell.hb_seen.as_deref()) {
            crate::text::event::HeartbeatStep::ClearSeen => {
                self.text_shell.hb_seen = None;
                return;
            }
            crate::text::event::HeartbeatStep::Skip => return,
            crate::text::event::HeartbeatStep::Prompt => {}
        }
        self.text_shell.hb_seen = Some(hits.clone());
        let Some(doc) = self.session.doc(doc_id) else {
            return;
        };
        let note = crate::text::event::hit_note(&hits, &doc.path0(), &doc.path1());
        let sides = crate::text::event::hit_sides(&hits);
        self.prompt_action = Some(crate::PromptAction::ExternalChanged(sides));
        let req = pc_core::prompt::PromptRequest::confirm(
            keys::TXT_EXTERNAL_TITLE,
            keys::TXT_EXTERNAL_BODY,
        )
        .with_note(note);
        self.show_prompt(req, cx);
        cx.notify();
    }
}
