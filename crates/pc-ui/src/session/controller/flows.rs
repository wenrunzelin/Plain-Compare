//! **会话控制器流程**（SM-07 后半）：一次会话任务的固定顺序。
//!
//! 会话切换 / 关闭 / 分离 / 标签保存与另存 / 历史打开 / 树选中条目取数：
//! 业务顺序只在本文件；门面调用走 `shell.session`（库/宿主/视图/操作），
//! 跨页薄端口走 `Shell`（心跳槽/自动刷新/页 teardown/状态落盘）。
//! 页级（`tabs.rs` / `session_tree.rs` / `home/`）只渲染、读快照、发意图。
//!
//! 这里用 `&mut Shell` 句柄而不是 `SessionController::&mut self`：Rust 里
//! 控制器是 Shell 的字段，跨页端口方法需要 `&mut Shell` 才能调用（不能同时借
//! `self.session` 与 `self`）。任务顺序仍只写在这一处。

use gpui::*;

use pc_core::command::{ModuleKind, SessionId};
use pc_core::lang::keys;

use crate::compare::kind2module;
use crate::session::ops::{SaveMeta, SessionIntent, SessionOps};
use crate::session::RecordRef;
use crate::Shell;

impl super::SessionController {
    /// 配置生效后的样式分发（会话控制器）：协调会话内各页视图刷新。
    ///
    /// 放在 `flows` 而不是控制器装配层 `mod.rs`（`sm_session_verify` C 条：
    /// 控制器装配层不引用 gpui）；控制器只做协调，不碰视图内部字段：
    /// 文件夹文档交给 `CompareDoc::apply_style`（地址栏/查找框/文件夹对话框），
    /// 文本视图交给 `TextView::set_style`（文本域门面能力）。
    pub(crate) fn apply_style(&mut self, style: &crate::ViewStyle, cx: &mut gpui::App) {
        for (_, doc) in self.host.docs() {
            doc.apply_style(style, cx);
            let Some(view) = doc.text_view() else {
                continue;
            };
            view.update(cx, |tv, cx| tv.set_style(style, cx));
        }
    }
}

/// 主页/树显示名里的时间分组文案（与页级 `group_label` 同口径）。
fn group_label(t: &dyn Fn(&'static str) -> String, group: u8) -> String {
    match group {
        0 => t(keys::TREE_TODAY),
        1 => t(keys::TREE_YESTERDAY),
        7 => t(keys::TREE_OLDER),
        n => format!("{} {}", n, t(keys::TREE_DAYS_AGO)),
    }
}

/// 树上当前选中的历史条目：`(用户保存?, 下标)`。
pub(crate) fn selected_history_entry(shell: &Shell) -> Option<(bool, usize)> {
    let now = pc_platform::clock::unix_now();
    let tz = pc_platform::clock::utc_offset_secs();
    let i18n = &shell.i18n;
    let rows = shell.session.tree_rows(
        &|k| i18n.t(k).to_string(),
        &|n| group_label(&|k| i18n.t(k).to_string(), n),
        now,
        tz,
    );
    shell.session.selected_ref(&rows).map(|r| (r.saved, r.index))
}

/// 激活一条会话（移到栈顶），并回到它的页面。
pub(crate) fn activate_session(shell: &mut Shell, id: SessionId, cx: &mut Context<Shell>) {
    // 切走时取消旧活动会话的在途树作业（保留旧树；回调双键认领后不会再写它）。
    let prev = shell.session.host.active();
    if prev != id {
        // 滚动位置按会话记（V-04）：离开前把当前像素偏移存进旧会话视图。
        let old_offset = shell
            .active_doc()
            .map(|d| d.table_scroll_y())
            .unwrap_or(0.0);
        if let Some(doc) = shell.doc_mut_by_id(prev) {
            doc.set_scroll_offset(old_offset);
            doc.cancel_work();
        }
    }
    if !shell.session.host.activate(id) {
        return;
    }
    // 切回：按该会话自己记的偏移恢复滚动（行高不变口径）。
    let new_offset = shell.active_doc().map(|d| d.scroll_offset()).unwrap_or(0.0);
    if let Some(doc) = shell.active_doc() {
        doc.set_table_scroll_y(new_offset);
    }
    // 激活会话 = 离开主页。不清这个标志的话，点标签后还停在主页上。
    shell.session.set_viewing_home(false);
    // 后台时被改了规则/路径的会话：切过来才按新规则重算它自己（不碰别的会话）。
    let pending = if let Some(doc) = shell.active_doc_mut() {
        let ctrl_pending = doc.take_pending_rescan();
        std::mem::take(&mut doc.pending_rebuild()) || ctrl_pending
    } else {
        false
    };
    if pending {
        shell.refresh_after_paths_changed(cx);
    }
    // 切过来就是"现在看这一页"：定时刷新（若开着）从这里重新算起，
    // 否则刚点开的会话可能下一秒就被刷一遍。
    shell.arm_auto_refresh(cx);
}

/// 关掉**指定**会话（不一定是栈顶）。
pub(crate) fn close_session(shell: &mut Shell, id: SessionId, cx: &mut Context<Shell>) {
    let Some((doc_opt, change)) = shell.session.host.take(id) else {
        return;
    };
    crate::apply_session_change(cx, &change);
    // 归档：趁 doc 还在，把它的操作历史写成一份文件，再丢。
    // 最后补一行「关闭会话」——让归档文件读起来是一段完整的过程，不是半截。
    if let Some(mut doc) = doc_opt {
        let is_text = doc.kind() == ModuleKind::Text;
        let (p0, p1) = (doc.path0().clone(), doc.path1().clone());
        // 文档页门面一次完成页内清理（含归还剪贴板引用/取消作业/改名/操作窗/页控制器）。
        doc.session_teardown(shell, cx);
        let hms = pc_platform::clock::now().hms();
        let action = shell.i18n.t(keys::LOG_OP_CLOSED).to_string();
        let line = if doc.kind() == ModuleKind::Folder {
            let obj = shell.folder_roots_label(&doc.path0(), &doc.path1());
            shell.log_folder_entry(&obj, &action)
        } else {
            shell.log_entry_text("", "", &action)
        };
        doc.log_line(&hms, line);
        archive_session_log(shell, &doc, cx);
        // 会话页关闭成功：清掉该文本会话的 `.pcbak_` 并销「退出前清备份」号。
        if is_text {
            super::finish_text_backup_work(shell, id, &p0, &p1);
        }
    }
    super::release_pending_saves_for_doc(shell, id);
    if shell.session.host.at_home() {
        shell.session.set_viewing_home(true);
    }
    // 关掉活动会话 / 回主页：心跳单槽立即注销或换到新活动会话。
    shell.heartbeat_sync(cx);
}

/// 批量关掉一批会话。**一次通知一次**：逐条 notify 会让界面连闪。
pub(crate) fn close_ids(shell: &mut Shell, ids: Vec<SessionId>, cx: &mut Context<Shell>) {
    for id in ids {
        if let Some((doc_opt, change)) = shell.session.host.take(id) {
            crate::apply_session_change(cx, &change);
            if let Some(mut doc) = doc_opt {
                let is_text = doc.kind() == ModuleKind::Text;
                let (p0, p1) = (doc.path0().clone(), doc.path1().clone());
                // 文档页门面一次完成页内清理（含归还剪贴板引用）。
                doc.session_teardown(shell, cx);
                if is_text {
                    super::finish_text_backup_work(shell, id, &p0, &p1);
                }
            }
            super::release_pending_saves_for_doc(shell, id);
        }
    }
    if shell.session.host.at_home() {
        shell.session.set_viewing_home(true);
    }
    // 多会话批量关闭后对齐心跳：活动页变了就换任务，没了就停。
    shell.heartbeat_sync(cx);
}

/// 新实例接手分离会话用的命令行开关（交接单文件路径紧跟在它后面）。
/// 属会话分离流程的私有协议（不是基座能力）。
const HANDOFF_FLAG: &str = "--open-session";

/// 写一份临时交接载荷（原子写）并按 `HANDOFF_FLAG <路径>` 拉起本程序新实例。
///
/// 成功返回 `true`（临时文件留给新实例读）；写盘或拉起失败清掉临时文件并返回 `false`。
fn handoff_launch(stem: &str, payload: &str) -> bool {
    let path = std::env::temp_dir().join(format!("plaincompare-{stem}.json"));
    if pc_platform::atomic_write(&path, payload).is_err() {
        return false;
    }
    let args = vec![HANDOFF_FLAG.to_string(), path.display().to_string()];
    if pc_platform::spawn::spawn_self(&args).is_err() {
        let _ = pc_platform::fs_write::remove_file(&path.to_string_lossy());
        return false;
    }
    true
}

/// 关闭所有会话（菜单「关闭所有会话」）。逐个关，关完回主页。
pub(crate) fn close_all_sessions(shell: &mut Shell, cx: &mut Context<Shell>) {
    let ids: Vec<SessionId> = shell.session.host.stack().iter().map(|e| e.id).collect();
    if ids.is_empty() {
        return;
    }
    super::request_close_ids(shell, ids, cx);
}

/// 把一条会话分离到新窗口。
///
/// 三步，顺序不能换：**先写交接单 → 再拉起新实例 → 最后本窗口放手**。
/// 反过来的话，中间失败就是"会话两边都没了"。
pub(crate) fn detach_session(shell: &mut Shell, id: SessionId, cx: &mut Context<Shell>) {
    let Some(doc) = shell.session.host.doc(id) else {
        return;
    };
    let handoff = pc_core::Handoff {
        kind: if doc.kind() == ModuleKind::Text {
            pc_core::SessionKind::Text
        } else {
            pc_core::SessionKind::Folder
        },
        name: crate::compare::auto_name(&doc.path0(), &doc.path1()),
        left: doc.path0().clone(),
        right: doc.path1().clone(),
    };
    let Ok(text) = handoff.to_json() else { return };
    let stem = format!("handoff-{}", id.raw());
    if shell.dump_mode {
        // 诊断同步路径：写交接单 + 拉起新实例 + 本窗放手（同一份 `finish_detach`）。
        if !handoff_launch(&stem, &text) {
            return;
        }
        finish_detach(shell, id, cx);
        return;
    }
    // UI 模式：交接单写盘 + 拉起新实例都在后台线程（流程私有 `handoff_launch`）；
    // 成功回主线程放手，失败不放走会话（临时文件由本函数清理）。
    shell.pending_async_enter();
    let task = cx.background_executor().spawn(async move {
        handoff_launch(&stem, &text)
    });
    cx.spawn(async move |this, cx| {
        let ok = task.await;
        if !ok {
            let _ = this.update(cx, |shell: &mut Shell, _cx| {
                shell.pending_async_leave();
            });
            return;
        }
        let _ = this.update(cx, |shell: &mut Shell, cx| {
            finish_detach(shell, id, cx);
        });
    })
    .detach();
}

/// 分离后半步（主线程）：从宿主取出、剪贴板计数 -1、回主页/心跳对齐。
fn finish_detach(shell: &mut Shell, id: SessionId, cx: &mut Context<Shell>) {
    shell.pending_async_leave();
    let Some((_entry, change, doc_opt)) = shell.session.host.detach(id) else {
        return;
    };
    crate::apply_session_change(cx, &change);
    if let Some(doc) = doc_opt {
        // 分离走的文件夹比较页同样要还剪贴板引用（只还引用，页内清理归新窗口）。
        doc.release_clip_ref(shell);
        if doc.kind() == ModuleKind::Text {
            super::release_text_backup_work(shell, id);
        }
        super::release_pending_saves_for_doc(shell, id);
    }
    if shell.session.host.at_home() {
        shell.session.set_viewing_home(true);
    }
    // 会话被分离后活动页可能变了：心跳单槽对齐；重绘走 Shell 全局刷新（控制器不直接 notify）。
    shell.heartbeat_sync(cx);
    cx.refresh_windows();
}

/// 没有作用对象时的提示。**不静默**：点了没反应会被当成功能坏了。
pub(crate) fn prompt_no_target(shell: &mut Shell, cx: &mut Context<Shell>) {
    shell.show_prompt(
        crate::PromptRequest::message(keys::PROMPT_NO_TARGET_TITLE, keys::PROMPT_NO_TARGET_BODY),
        cx,
    );
}

/// 从树上打开一条历史会话（已开只激活不重扫；打开即使用）。
pub(crate) fn open_history_entry(
    shell: &mut Shell,
    saved: bool,
    index: usize,
    cx: &mut Context<Shell>,
) {
    let rec = shell.session.catalog.record_at(RecordRef { saved, index }).cloned();
    let Some(rec) = rec else {
        return;
    };
    let kind = kind2module(rec.kind);
    // **已经开着就只切过去，不重扫**（搭档 2026-11-04 定，抄旧栈的口径）。
    if let Some(id) = shell.session.host.find_open(kind, &rec.left, &rec.right) {
        activate_session(shell, id, cx);
        // 「最近用过」的时间两类都要刷：用户保存的那类以前从不刷新，
        // 于是它在主页「最近会话」里按保存时间排队，名额一满就被挤掉。
        shell.session.catalog.touch_used(
            rec.kind,
            &rec.left,
            &rec.right,
            pc_platform::clock::unix_now(),
        );
        return;
    }
    shell.open_or_activate_ruled(
        kind,
        rec.left.clone(),
        rec.right.clone(),
        Some(rec.rules.clone()),
        cx,
    );
    shell.session.catalog.touch_used(
        rec.kind,
        &rec.left,
        &rec.right,
        pc_platform::clock::unix_now(),
    );
}

/// 保存当前会话进「用户保存」。`as_copy` = 另存为（名字加序号、算新的一条）。
pub(crate) fn save_active_session(shell: &mut Shell, as_copy: bool, cx: &mut Context<Shell>) {
    let Some(meta) = shell.active_doc().map(|d| d.session_meta()) else {
        prompt_no_target(shell, cx);
        return;
    };
    if !meta.loaded {
        // 两侧没就绪就别存：存进去的是一条打不开的会话，比没存更糟。
        prompt_no_target(shell, cx);
        return;
    }
    let kind = meta.kind;
    let (left, right) = (meta.left.clone(), meta.right.clone());
    let save_meta = SaveMeta {
        kind,
        left: left.clone(),
        right: right.clone(),
        rules: meta.rules.clone(),
        toolbar_hidden: meta.toolbar_hidden,
    };
    let now = pc_platform::clock::unix_now();
    // 普通保存：用户保存里已有同一条就更新它（**别堆重复**），并摘掉自动保存同身份；
    // 另存为：永远新增，那是"复制一份"的语义（不动原会话与自动保存）。
    let existed_saved = shell
        .session
        .catalog
        .find_saved(crate::compare::kind2kind(kind), &left, &right)
        .is_some();
    let snap = shell.session.catalog.snapshot();
    let write = SessionOps::build_save_active(&save_meta, as_copy, &snap, now);
    let changed = shell.session.apply_writes(&write);
    if changed && (as_copy || !existed_saved) {
        let _ = shell.remember_active(now);
    }
}

/// 另存为：**开会话编辑窗**（按目标会话的类型），确认后新增一条副本。
pub(crate) fn save_as_target_session(shell: &mut Shell, cx: &mut Context<Shell>) {
    // 预填"整份会话"：名字、描述、规则都要带上——副本 = 这一条再来一份。
    let from_tab = if shell.showing_compare() {
        let Some(doc) = shell.active_doc() else {
            prompt_no_target(shell, cx);
            return;
        };
        Some((
            doc.kind(),
            crate::compare::auto_name(&doc.path0(), &doc.path1()),
            doc.path0().clone(),
            doc.path1().clone(),
            doc.rules().clone(),
        ))
    } else {
        None
    };
    let target = from_tab.or_else(|| {
        let (saved, index) = selected_history_entry(shell)?;
        let rec = shell
            .session
            .catalog
            .record_at(RecordRef { saved, index })?;
        Some((
            kind2module(rec.kind),
            rec.name.clone(),
            rec.left.clone(),
            rec.right.clone(),
            rec.rules.clone(),
        ))
    });
    let Some((kind, name, left, right, rules)) = target else {
        prompt_no_target(shell, cx);
        return;
    };
    shell.open_session_editor_with(
        kind,
        Some(crate::session::ops::Prefill {
            name,
            left,
            right,
            // 另存为：描述从记录里带不了（这里只有路径与规则），留空让用户填。
            description: String::new(),
            rules,
            target: crate::session::ops::EditTarget::SaveAs,
        }),
        cx,
    );
}

/// 编辑当前目标会话（比较页 → 当前标签；主页 → 树上选中项）。
pub(crate) fn edit_target_session(shell: &mut Shell, cx: &mut Context<Shell>) {
    if shell.showing_compare() {
        let target = shell
            .active_doc()
            .map(|d| (d.kind(), d.path0().clone(), d.path1().clone()));
        let Some((kind, left, right)) = target else {
            prompt_no_target(shell, cx);
            return;
        };
        match shell
            .session
            .catalog
            .find(crate::compare::kind2kind(kind), &left, &right)
        {
            Some(r) => shell.open_session_editor_for(r.saved, r.index, cx),
            // 还没进过历史（例如刚从命令行/拖放拉起的临时比较）：按"新建"处理，两侧预填。
            None => {
                let rules = shell
                    .active_doc()
                    .map(|d| d.rules().clone())
                    .unwrap_or_default();
                shell.open_session_editor_with(
                    kind,
                    Some(crate::session::ops::Prefill {
                        name: crate::compare::auto_name(&left, &right),
                        left,
                        right,
                        description: String::new(),
                        rules,
                        target: crate::session::ops::EditTarget::New,
                    }),
                    cx,
                )
            }
        }
        return;
    }
    match selected_history_entry(shell) {
        Some((saved, index)) => shell.open_session_editor_for(saved, index, cx),
        None => prompt_no_target(shell, cx),
    }
}

/// 把一条会话的操作历史归档到 `LogsOfDeletedSession/`。
///
/// **失败不打扰用户**：归档是留档，不是关闭的前提。
fn archive_session_log(shell: &mut Shell, doc: &crate::compare::CompareDoc, cx: &mut Context<Shell>) {
    if doc.log().is_empty() {
        return;
    }
    let Ok(exe_dir) = pc_platform::exe_dir() else {
        return;
    };
    let t = pc_platform::clock::now();
    // 归档文件名里的时刻戳属会话归档格式（`YYYYMMDD-HHMMSS`，不含冒号）。
    let stamp = format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        t.year, t.month, t.day, t.hour, t.minute, t.second
    );
    let name = crate::compare::doc_display_name(doc);
    let kind = shell.i18n.t(if doc.kind() == ModuleKind::Text {
        keys::LOG_ARCH_KIND_TEXT
    } else {
        keys::LOG_ARCH_KIND_FOLDER
    });
    let header = vec![
        format!("{}: {}", shell.i18n.t(keys::LOG_ARCH_SESSION), name),
        format!("{}: {kind}", shell.i18n.t(keys::LOG_ARCH_KIND)),
        format!("{}: {}", shell.i18n.t(keys::LOG_ARCH_LEFT), doc.path0()),
        format!("{}: {}", shell.i18n.t(keys::LOG_ARCH_RIGHT), doc.path1()),
        format!("{}: {}", shell.i18n.t(keys::LOG_ARCH_CLOSED), t.stamp()),
    ];
    let lines = doc.log().to_archive_lines(&header);
    let dir = pc_platform::session_log::dir(&exe_dir);
    if shell.dump_mode {
        // 诊断同步路径：快照落盘前归档必须已写出。
        let _ = pc_platform::session_log::write(&dir, &name, &stamp, &lines);
        return;
    }
    // UI 模式：归档写盘交后台（失败不打扰用户；归档不是关闭前提）。
    cx.background_executor()
        .spawn(async move {
            let _ = pc_platform::session_log::write(&dir, &name, &stamp, &lines);
        })
        .detach();
}

/// 页级快捷入口（主页「打开 / 编辑」按钮、最近卡片等）的统一调用口：
/// 只把意图交给控制器流程，页级不持有业务顺序。
pub(crate) fn dispatch_ui_flow(shell: &mut Shell, intent: SessionIntent) -> bool {
    match intent {
        SessionIntent::DeleteEntry(r) => {
            let changed = shell
                .session
                .dispatch(SessionIntent::DeleteEntry(r), false, 0)
                .map(|o| o.changed)
                .unwrap_or(false);
            if changed {
                let now = pc_platform::clock::unix_now();
                let tz = pc_platform::clock::utc_offset_secs();
                let i18n = &shell.i18n;
                let len = shell
                    .session
                    .tree_rows(
                        &|k| i18n.t(k).to_string(),
                        &|n| group_label(&|k| i18n.t(k).to_string(), n),
                        now,
                        tz,
                    )
                    .len();
                shell.session.clamp_tree_cursor(len);
            }
            changed
        }
        SessionIntent::MoveAutoToSaved { index, name } => shell
            .session
            .dispatch(SessionIntent::MoveAutoToSaved { index, name }, false, 0)
            .map(|o| o.changed)
            .unwrap_or(false),
        _ => false,
    }
}
