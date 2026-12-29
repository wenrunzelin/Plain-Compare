//! **新文本页的壳层接线**（E6b；E7 自 `compare/text_page.rs` 收进 `text/` 域）：
//! 打开装配 / 外部改动心跳 / 重载 / 保存 / 撤销重做 / 查找分派 / 差异键 / 忽略空白切换。
//! 工具栏已拆到 `text/toolbar.rs`，dump 在 `text/dump.rs`。
//!
//! 旧 `TextShell/TextPanes/WholeAlign` 页面确实已随 E6b 退役；这里只保留
//! `TextView`（TextPage + PageSession + ViewManager）这一条路。

use crate::Shell;
use gpui::*;
use pc_core::command::ModuleKind;
use pc_core::AppError;
use pc_core::lang::keys;
use pc_core::text::contract::{ReloadNote, ReloadReason};

impl Shell {
    /// 文本比较页自己的水槽：取**当前活动会话**的 `TextPage` 持有的那一个
    /// （每条文本会话一份，切会话要跟着换水槽实例；没有活动文本视图时返回 `None`）。
    /// 挂在本壳层（有 gpui），`text/view/shortcuts.rs` 保持零 gpui。
    pub(crate) fn text_shortcut_channel(
        &self,
        cx: &App,
    ) -> Option<std::rc::Rc<crate::commands::PageReceiver>> {
        let view = self.active_doc()?.text_view_ref()?;
        Some(view.read(cx).page().shortcut_receiver())
    }

    /// 文本页当前指向的 `(行, 栏)`：**鼠标落点**——点击后光标所在的行与栏
    /// （不是鼠标掠过/悬停的临时行；鼠标移向工具栏或菜单时经过的行不算）。
    pub(crate) fn text_target(&self, cx: &App) -> Option<(usize, usize)> {
        let view = self.active_doc()?.text_view_ref()?;
        view.read(cx).page().focus_point()
    }

    /// 文本页跨侧复制两方向的可用性 `(left_ok, right_ok)`（`right_ok` = 复制到右侧）：
    /// **按鼠标落点所在栏**——光标在左栏且该行与右栏不同 → 只亮「复制到右侧」；
    /// 光标在右栏且与左栏不同 → 只亮「复制到左侧」；两个方向互斥。
    pub(crate) fn text_copy_flags(&self, cx: &App) -> (bool, bool) {
        let Some(view) = self.active_doc().and_then(|d| d.text_view_ref()) else {
            return (false, false);
        };
        view.read(cx).page().copy_flags()
    }

    /// 主菜单用的命令现场：在通用现场（文件夹选中等）上补文本页的
    /// 复制方向可用性 / 撤销 / 重做状态（菜单渲染拿得到 `cx`，从这里读视图）。
    pub(crate) fn menu_command_context(&self, cx: &App) -> pc_core::command::CommandContext {
        let base = self.command_context();
        let Some(view) = self.active_doc().and_then(|d| d.text_view_ref()) else {
            return base;
        };
        let flags = view.read(cx).page().menu_flags();
        base.with_text_copy(flags.copy_left, flags.copy_right)
            .with_text_undo(flags.undo)
            .with_text_redo(flags.redo)
    }

    /// 主菜单编辑里的「复制到右侧 / 左侧」**按需显示**：鼠标落点在左栏 → 只显示复制到右侧；
    /// 鼠标落点在右栏 → 只显示复制到左侧；其它命令恒显示。
    pub(crate) fn menu_item_visible(&self, id: pc_core::command::CommandId, cx: &App) -> bool {
        use pc_core::command::CommandId;
        let side = self.text_target(cx).map(|(_, s)| s);
        match id {
            CommandId::TextCopyToRight => side == Some(0),
            CommandId::TextCopyToLeft => side == Some(1),
            _ => true,
        }
    }

    /// 文本页剪辑类命令落点（主菜单 / 快捷键到二站后走这里，动作与三站同一套实现）。
    pub(crate) fn dispatch_text_edit(&mut self, id: pc_core::command::CommandId, cx: &mut Context<Self>) {
        use pc_core::command::CommandId;
        let Some(v) = self.active_doc().and_then(|d| d.text_view()) else {
            return;
        };
        v.update(cx, |tv, _| match id {
            CommandId::TextCut => tv.key_cut(),
            CommandId::TextCopy => tv.key_copy(),
            CommandId::TextPaste => tv.key_paste(),
            CommandId::TextDelete => {
                tv.delete_forward();
            }
            _ => {}
        });
        cx.notify();
    }

    /// dump 用的菜单可用性（有 `cx` 才能读文本视图的撤销/重做/复制方向现场）。
    pub(crate) fn dump_menu_usable_ctx(&self, cx: &App) -> serde_json::Value {
        let ctx = self.menu_command_context(cx);
        let mut m = serde_json::Map::new();
        for (_, items) in self.commands.menu_groups(self.menu_page()) {
            for row in items {
                m.insert(
                    row.id.key().to_string(),
                    serde_json::json!(self.command_usable_ctx(row.id, ctx)),
                );
            }
        }
        serde_json::Value::Object(m)
    }

    /// 统一的会话日志正文：`操作对象 | 行地址 | 操作方式`（时间戳仍由 `OpLog` 单独一列）。
    /// 对象/行地址为空时用占位符（`log.entry.none`），三列顺序固定。
    pub(crate) fn log_entry_text(&self, target: &str, addr: &str, action: &str) -> String {
        let none = self.i18n.t(keys::LOG_ENTRY_NONE).to_string();
        let t = if target.is_empty() { none.clone() } else { target.to_string() };
        let a = if addr.is_empty() { none } else { addr.to_string() };
        crate::i18n::tf!(self.i18n, keys::LOG_ENTRY_FORMAT, t, a, action)
    }

    /// 把文本视图已提交的编辑组事实（`TextEditNote`）写成会话日志行。
    /// 视图层只报类别+栏名+行地址，句子在这里按语言包拼；`render` 每帧开头与 `--dump-state` 前调用。
    pub(crate) fn sync_text_edit_log(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.active_doc().and_then(|d| d.text_view()) else {
            return;
        };
        let notes = v.update(cx, |tv, _| tv.page_mut().take_edit_notes());
        if notes.is_empty() {
            return;
        }
        for note in notes {
            // 类别 → 文案键 / 是否带侧后缀 / 侧名键：纯映射在 `text/event.rs`。
            let key = crate::text::event::edit_log_key(note.kind);
            let label = self.i18n.t(key).to_string();
            let action = if crate::text::event::edit_log_plain(note.kind) {
                label
            } else {
                let side_key = crate::text::event::edit_log_side_key(note.side);
                let side = self.i18n.t(side_key).to_string();
                crate::i18n::tf!(self.i18n, keys::LOG_TEXT_AT_SIDE, label, side)
            };
            // 操作对象 = 该动作作用的那一侧文件（完整路径含文件名）；行地址随笔记带。
            let path = self
                .active_doc()
                .map(|d| if note.side == 1 { d.path1().clone() } else { d.path0().clone() })
                .unwrap_or_default();
            let line = self.log_entry_text(&path, &note.line, &action);
            self.log_op(line);
        }
        cx.notify();
    }

    /// 文本页撤销/重做（`TextUndo/TextRedo` 命令与菜单）：走 `TextPage::undo/redo`。
    pub(crate) fn text_history(&mut self, back: bool, cx: &mut Context<Self>) {
        if let Some(v) = self.active_doc().and_then(|d| d.text_view()) {
            v.update(cx, |tv, _| {
                let pg = tv.page_mut();
                if back {
                    pg.undo();
                } else {
                    pg.redo();
                }
            });
            cx.notify();
        }
    }

    /// 文本页查找分派（`run_find` 的文本页分支）：命中表全留、定位按窗口/镜头规则；
    /// 返回 `true` 表示当前会话是文本页（已处理），由 `compare.rs::run_find` 调用。
    pub(crate) fn run_find_text(
        &mut self,
        needle: &str,
        backward: bool,
        from_first: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(v) = self.active_doc().and_then(|d| d.text_view()) else {
            return false;
        };
        let side = self
            .active_doc()
            .and_then(|d| d.text_view_ref())
            .and_then(|v| v.read(cx).page().focus_side())
            .unwrap_or(0);
        let _ = v.update(cx, |tv, cx| {
            // 分支判定（from_first / prev-next / 无状态回退首找）归 `TextPage::find_command`。
            tv.page_mut().find_command(side, needle, backward, from_first);
            cx.notify();
        });
        cx.notify();
        true
    }

    /// 现在几点（日志时间戳）。`reload_if_stale` 是静态函数，拿不到 `self`，
    /// 所以单独一个（同样的格式在 `reload_text` 与保存那几处各写了一遍）。
    pub(crate) fn now_hms() -> String {
        pc_platform::clock::now().hms()
    }


    /// **打开文本页（新视图 E6b）**：建 `TextView`（含 `TextPage` = `PageSession + ViewManager`）
    /// → 两侧 `open`（建对齐门面）→ 存进 `doc.text.view`。旧 `text/text_panes` 保持空。
    ///
    /// 后续心跳/重载/保存都走 `text_view` 的 `TextPage` 门面；本函数只做装配。
    pub(crate) fn open_text_live_sync(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else {
            return;
        };
        if doc.kind() != ModuleKind::Text {
            return;
        }
        if doc.problem0().is_some() || doc.problem1().is_some() {
            return;
        }
        let (l, r, rules) = (
            doc.path0().clone(),
            doc.path1().clone(),
            doc.rules().text.clone(),
        );
        if doc.has_text_view() {
            return; // 已开：切回已有会话不重建
        }
        let doc_id = self.session.active();
        // 文本会话进页：向会话控制器挂号「退出前清 `.pcbak_`」（关页/分离/退出销号）。
        crate::session::controller::register_text_backup_work(self, doc_id, &l, &r);
        let settings = self.config.effective().clone();
        let theme = self.theme;
        let metrics = self.metrics;
        let family = self.content_family.clone();
        let size = self.content_size;
        let lang = self.i18n.pack_clone();
        let view = cx.new(|cx| {
            crate::view::TextView::new(&settings, theme, metrics, family, size, lang, cx)
        });
        // 文本比较页的页级快捷键管理器（第二站）随视图建立：视图自己的 `TextPage`
        // 持有本页登记表；**水道登记不在这里预挂**——页成为活动页时由
        // `Shell::sync_shortcut_page` 按活动页取本页水槽（第一站同一时刻只登记一页）。
        let rows = self.commands.rows().to_vec();
        view.update(cx, |v, _| {
            v.page_mut().register_shortcuts(&rows);
        });
        // 会话自己的文本规则（忽略空白/大小写/行尾等）：先套到页上再打开两侧，
        // 这样建出来的 Aligner 就是按这份规则对齐的（不是全局默认）。
        view.update(cx, |v, _| {
            v.page_mut().set_text_rules(&rules);
        });
        let t_open = crate::trace::on().then(std::time::Instant::now);
        let res = view.update(cx, |v, cx| {
            let n0 = v.open(0, &l);
            let n1 = v.open(1, &r);
            cx.notify();
            (n0, n1)
        });
        if let Some(t) = t_open {
            let (lines, bytes) = {
                let pg = view.read(cx).page();
                let f0 = pg.file_facts(0);
                let f1 = pg.file_facts(1);
                (
                    f0.as_ref().map(|f| f.lines).unwrap_or(0)
                        + f1.as_ref().map(|f| f.lines).unwrap_or(0),
                    f0.as_ref().map(|f| f.bytes).unwrap_or(0)
                        + f1.as_ref().map(|f| f.bytes).unwrap_or(0),
                )
            };
            crate::trace::took(format!("text:open lines={lines} bytes={bytes}"), t);
        }
        let hms = Self::now_hms();
        let loaded_word = self.i18n.t(keys::TXT_LOADED).to_string();
        let mut log_lines: Vec<String> = Vec::new();
        for res_path in [(&res.0, &l), (&res.1, &r)] {
            let (res, path) = res_path;
            match crate::text::event::open_log_of(res) {
                crate::text::event::OpenLog::Loaded { readonly } => {
                    log_lines.push(self.log_entry_text(path, "", &loaded_word));
                    if readonly {
                        let ro = self.i18n.t(keys::TXT_READ_ONLY).to_string();
                        log_lines.push(self.log_entry_text(path, "", &ro));
                    }
                }
                crate::text::event::OpenLog::Failed(e) => {
                    let why = self.i18n.m(&e.msg());
                    let line = self.i18n.f(keys::TXT_LOAD_FAILED_WHY, &[why]);
                    log_lines.push(self.log_entry_text(path, "", &line));
                }
            }
        }
        if let Some(doc) = self.active_doc_mut() {
            doc.install_text_view(view.clone());
            for line in log_lines {
                doc.log_line(&hms, line);
            }
        }
        // 文本视图自己处理按键/输入法后只通知它自己；观察它在编辑后立刻把日志事实落进会话。
        self.text_shell.text_view_sub = Some(cx.observe(&view, |this, _tv, cx| {
            this.sync_text_edit_log(cx);
        }));
        self.text_shell.hb_seen = None;
        self.arm_text_heartbeat(cx);
    }

    /// **外部改动心跳的定时器**：每 4 秒问一次当前文本页两侧文件有没有被外部改过
    /// （`TextView::heartbeat → PageSession::heartbeat → FileManager::check_modified`）。
    /// 代次作废（重开文本页/换页时重新装，老循环自己退）。
    pub(crate) fn arm_text_heartbeat(&mut self, cx: &mut Context<Self>) {
        if self.dump_mode {
            return;
        }
        self.text_shell.hb_gen = self.text_shell.hb_gen.wrapping_add(1);
        let my_gen = self.text_shell.hb_gen;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(4))
                .await;
            let alive = this
                .update(cx, |shell, cx| {
                    if shell.text_shell.hb_gen != my_gen {
                        return false;
                    }
                    shell.text_heartbeat_tick(cx);
                    true
                })
                .unwrap_or(false);
            if !alive {
                break;
            }
        })
        .detach();
    }

    /// **心跳一拍**：文件被外部改过 → 弹确认框（同一份改动不重复弹）；没改就清忽略标记。
    /// 窗口激活 / 定时器 / 前台操作都走这一条。
    pub(crate) fn text_heartbeat_tick_sync(&mut self, cx: &mut Context<Self>) {
        // 文件对话框开着时不抢在它上面弹外部改动确认。
        if self.picker_busy || self.prompt.is_some() {
            return;
        }
        let Some(v) = self.active_doc().and_then(|d| d.text_view()) else {
            return;
        };
        let hits = v.read(cx).heartbeat();
        match crate::text::event::heartbeat_hits_step(&hits, self.text_shell.hb_seen.as_deref()) {
            crate::text::event::HeartbeatStep::ClearSeen => {
                self.text_shell.hb_seen = None;
                return;
            }
            crate::text::event::HeartbeatStep::Skip => return,
            crate::text::event::HeartbeatStep::Prompt => {}
        }
        self.text_shell.hb_seen = Some(hits.clone());
        let Some(doc) = self.active_doc() else {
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

    /// 一条重载留痕写进三处（F2-7b）：会话日志一句（`ReloadNote::summary`）、
    /// `PC_TRACE` 一行（结构化键名）、计数已在 `TextPage::reload_as` 按侧累计进 dump。
    pub(crate) fn push_text_reload_log(&mut self, path: &str, note: &ReloadNote, hms: &str) {
        let id = self.session.active();
        self.push_text_reload_log_to(id, path, note, hms);
    }

    /// 往**指定文档**写一条重载留痕（后台重读完成时按目标文档落，不串当前活动页）。
    pub(crate) fn push_text_reload_log_to(
        &mut self,
        doc_id: pc_core::command::SessionId,
        path: &str,
        note: &ReloadNote,
        hms: &str,
    ) {
        let line = self.log_entry_text(path, "", &crate::text::event::reload_log_line(&self.i18n, note));
        if let Some(doc) = self.session.doc_mut(doc_id) {
            doc.log_line(hms, line);
        }
        crate::trace::mark(format!(
            "reload side={} reason={} rev {}->{} lines={} bytes={} took={}ms",
            note.side,
            note.reason.key(),
            note.rev_before,
            note.rev_after,
            note.lines,
            note.bytes,
            note.took_ms
        ));
    }

    /// 外部改动确认后：重读被改过的那几侧（与手动重载同一入口；异步/同步由调度器分）。
    pub(crate) fn reload_external_sides(&mut self, sides: &[usize], cx: &mut Context<Self>) {
        self.reload_text_sides(ReloadReason::ExternalChange, sides, cx);
    }

    /// **重新载入 / 保存并重新载入 / 放弃并重新载入**：只重读 `sides` 指定的栏
    /// （变化了/脏的那一栏；手动「重新载入」传 `[0, 1]` 两栏都重读）。
    /// 有文本视图就在原视图上 `reload_as`（保留视图、按 `ReloadNote` 写日志/trace/dump 计数）；
    /// 没有视图（路径刚换过等）才退回 `reload_text_now` 重开。
    pub(crate) fn reload_text_sides_sync(
        &mut self,
        reason: ReloadReason,
        sides: &[usize],
        cx: &mut Context<Self>,
    ) {
        let Some(v) = self.active_doc().and_then(|d| d.text_view()) else {
            self.reload_text_now(cx);
            return;
        };
        let (p0, p1) = self
            .active_doc()
            .map(|d| (d.path0().clone(), d.path1().clone()))
            .unwrap_or_default();
        let hms = Self::now_hms();
        let fail_word = self.i18n.t(keys::TXT_SAVE_FAILED).to_string();
        let mut any = false;
        for side in crate::text::event::unique_sides(sides) {
            let path = if side == 0 { p0.clone() } else { p1.clone() };
            let res = v.update(cx, |tv, cx| {
                let r = tv.reload_as(side, reason);
                cx.notify();
                r
            });
            match res {
                Ok((changed, note)) => {
                    any |= changed;
                    self.push_text_reload_log(&path, &note, &hms);
                }
                Err(e) => {
                    let why = self.i18n.m(&e.msg());
                    let line = self.log_entry_text(&path, "", &format!("{fail_word}：{why}"));
                    if let Some(doc) = self.active_doc_mut() {
                        doc.log_line(&hms, line);
                    }
                }
            }
        }
        if any || reason == ReloadReason::UserReload || reason == ReloadReason::SaveVerify {
            self.text_shell.hb_seen = None;
        }
        cx.notify();
    }

    /// **保存一侧（新文本页 E6b）**：走 `TextView::save`（先 `flush` 行内缓冲 → `PageSession::save`）。
    /// 外部改动/只读/失败都记日志并返回 `false`；写成功记 `TXT_SAVED` 日志返回 `true`。
    pub(crate) fn save_text_side_live_sync(&mut self, side: usize, cx: &mut Context<Self>) -> bool {
        let Some(v) = self.active_doc().and_then(|d| d.text_view()) else {
            return false;
        };
        let side = side.min(1);
        let (dirty, facts, path) = {
            let Some(doc) = self.active_doc() else {
                return false;
            };
            let pg = v.read(cx).page();
            (
                pg.is_dirty(side),
                pg.file_facts(side),
                if side == 0 { doc.path0().clone() } else { doc.path1().clone() },
            )
        };
        if !dirty {
            return false;
        }
        let hms = Self::now_hms();
        let ok_word = self.i18n.t(keys::TXT_SAVED).to_string();
        let fail_word = self.i18n.t(keys::TXT_SAVE_FAILED).to_string();
        let ro_word = self.i18n.t(keys::TXT_READ_ONLY).to_string();
        let stale_word = self.i18n.t(keys::TXT_STALE_REASON).to_string();
        let user_said_ok =
            std::mem::take(&mut self.text_shell.stale_ok_once) || matches!(self.diag_save_confirm, Some(true));
        if let Some(f) = &facts {
            let now_ms = pc_platform::fs_write::mtime_ms(&path);
            // 外部改动守卫（打开时的 mtime vs 盘上现值）：判定在 `text/event.rs`。
            if crate::text::event::save_stale_blocked(f.mtime_ns, now_ms, user_said_ok) {
                let line = self.log_entry_text(&path, "", &format!("{fail_word}：{stale_word}"));
                if let Some(doc) = self.active_doc_mut() {
                    doc.log_line(&hms, line);
                }
                return false;
            }
            // 只读仍允许走 save 拿到 SaveNote::ReadOnly（提示另存为）——这里只记日志不拦。
        }
        let t_save = crate::trace::on().then(std::time::Instant::now);
        let keep_backup = self
            .active_doc()
            .map(|d| d.rules().text.keep_backup)
            .unwrap_or(false);
        let note = v.update(cx, |tv, cx| {
            let n = tv.save_with_policy(side, keep_backup);
            cx.notify();
            n
        });
        if let Some(t) = t_save {
            let bytes = match &note {
                crate::view::SaveNote::Saved { bytes } => *bytes,
                _ => 0,
            };
            crate::trace::took(format!("text:save side={side} bytes={bytes}"), t);
        }
        match crate::text::event::save_log_of(&note) {
            crate::text::event::SaveLog::Saved => {
                let line = self.log_entry_text(&path, "", &ok_word);
                if let Some(doc) = self.active_doc_mut() {
                    doc.log_line(&hms, line);
                }
                true
            }
            crate::text::event::SaveLog::Nothing => false,
            crate::text::event::SaveLog::ReadOnly => {
                let line = self.log_entry_text(&path, "", &format!("{fail_word}（{ro_word}）"));
                if let Some(doc) = self.active_doc_mut() {
                    doc.log_line(&hms, line);
                }
                false
            }
            crate::text::event::SaveLog::Failed(msg) => {
                let why = self.i18n.m(msg);
                let line = self.log_entry_text(&path, "", &format!("{fail_word}：{why}"));
                if let Some(doc) = self.active_doc_mut() {
                    doc.log_line(&hms, line);
                }
                false
            }
        }
    }

    /// `F7` / `Shift+F7`：文本页的上/下一处差异。
    ///
    /// **排在 `text_input_focused` 让位之前**（与 F3 同一条理由）：焦点在正文编辑器里
    /// 是常态（得先点一下才能改字），而 F7 不是"在框里打字的键"，是导航动作——
    /// 让它跟着输入焦点一起失效，等于"能改字的时候 F7 就按不动了"。
    ///
    /// 只管文本页：表页的 F7 是"差异行全集"（`navigate_difference`），仍走
    /// `compare_key` 那条路，这里不抢。键位仍**从命令表查**（与 `compare_key`
    /// 同一套对表方式）：用户把 F7 改成别的键，这里跟着改，不用改两处。
    pub(crate) fn text_diff_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        // 提示框是模态，压在最上面（与 `find_box_key` 同一条理由）。
        if self.prompt.is_some() {
            return false;
        }
        if !self.active_doc().is_some_and(|d| d.has_text_view()) {
            return false;
        }
        let binding = ev.keystroke.unparse();
        let hit = self.commands.hit_for(&binding, self.menu_page());
        let backward = match hit {
            Some(pc_core::command::CommandId::NextDifference) => false,
            Some(pc_core::command::CommandId::PrevDifference) => true,
            _ => return false,
        };
        self.navigate_difference(backward, cx);
        cx.stop_propagation();
        true
    }

    /// 「忽略空白」**唯一的落地处**。
    ///
    /// 三个入口指的是同一件事——工具栏那颗、视图菜单那一条、会话编辑窗「比较」页
    /// 里那一格，读写的都是 `doc.rules.text.ignore_whitespace` 这一份值：
    /// **不把空白字符当作差异字符**（左空格、右 TAB 算相同）。
    ///
    /// ⚠ 它与「显示空白字符」是两件事，而且不矛盾：
    /// - 忽略空白 → 改**判定**（算不算不同）；
    /// - 显示空白字符 → 只改**显示**（把空格画成 `·`、TAB 画成 `→`）。
    /// 两个都开是对的：看得见那是空白，但不算差异，着色按"相同"走。
    /// 所以这里只动规则，不碰 `show_ws`。
    pub(crate) fn toggle_ignore_whitespace(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        if doc.kind() != ModuleKind::Text {
            return;
        }
        let now = doc.flip_ignore_whitespace();
        let rules = doc.rules().text.clone();
        let line = if now {
            keys::LOG_IGNORE_WS_ON
        } else {
            keys::LOG_IGNORE_WS_OFF
        };
        let action = self.i18n.t(line).to_string();
        if let Some(v) = self.active_doc().and_then(|d| d.text_view()) {
            v.update(cx, |tv, _| {
                tv.page_mut().set_text_rules(&rules);
            });
        }
        let line = self.log_entry_text("", "", &action);
        self.log_op(line);
        cx.notify();
    }

}
