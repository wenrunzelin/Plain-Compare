//! **重载与打开（新视图）**：文本会话的唯一打开入口与重载提示流。

use crate::Shell;
use gpui::*;
use pc_core::command::ModuleKind;
use pc_core::lang::keys;
use pc_core::text::contract::ReloadReason;

impl Shell {
    /// 开一对**文本页**：文本比较的唯一正门（右键两族与双击都走这里）。
    pub(crate) fn open_text_pair(&mut self, left: String, right: String, cx: &mut Context<Self>) {
        self.open_or_activate(ModuleKind::Text, left, right, cx);
    }

    /// 工具栏「重新载入」/ 菜单那条：两侧都从磁盘重读。
    /// 有未保存改动时弹三选一（保存并重载 / 放弃并重载 / 取消）。
    pub(crate) fn text_reload(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else {
            return;
        };
        if doc.kind() != ModuleKind::Text || doc.text_view().is_none() {
            return;
        }
        let (dl, dr) = doc
            .text_view_ref()
            .map(|v| {
                let pg = v.read(cx).page();
                (pg.is_dirty(0), pg.is_dirty(1))
            })
            .unwrap_or((false, false));
        if dl || dr {
            let action = self.i18n.t(keys::TXT_RELOAD_NEEDS_SAVE).to_string();
            let line = self.log_entry_text("", "", &action);
            self.log_op(line);
            let body = crate::text::event::reload_dirty_body_key(dl, dr);
            let req =
                pc_core::prompt::PromptRequest::reload_dirty(keys::TXT_RELOAD_DIRTY_TITLE, body);
            self.prompt_action = Some(crate::PromptAction::ReloadDirty);
            self.show_prompt(req, cx);
            cx.notify();
            return;
        }
        // 干净地重新载入：用户主动重读两栏（留痕原因 UserReload → 日志/trace/dump 计数）。
        self.reload_text_sides(ReloadReason::UserReload, &[0, 1], cx);
    }

    /// 真正执行重载：摘掉旧 `TextView`（清视图/对齐态）后按打开时那条路重建。
    pub(crate) fn reload_text_now(&mut self, cx: &mut Context<Self>) {
        let id = self.session.active();
        if let Some(doc) = self.session.doc_mut(id) {
            doc.clear_text_view();
            
        }
        self.text_shell.hb_seen = None;
        self.reload_text(cx);
        cx.notify();
    }

    /// 「保存并重新载入」：只存脏的那几侧；仍脏（只读/磁盘满）就不重载；
    /// 存成后**只重载刚存过的那几侧**（没动过的栏不白读、不记重载留痕）。
    ///
    /// UI 模式：保存异步，全部落完后按 `AfterSave::ReloadVerify` 收尾（与旧同步顺序一致）。
    pub(crate) fn reload_after_save(&mut self, cx: &mut Context<Self>) {
        let saved_sides: Vec<usize> = self
            .active_doc()
            .and_then(|d| d.text_view_ref())
            .map(|v| {
                let pg = v.read(cx).page();
                pg.dirty_sides()
                    .iter()
                    .enumerate()
                    .filter(|(_, dirty)| **dirty)
                    .map(|(s, _)| s)
                    .collect()
            })
            .unwrap_or_default();
        self.text_shell.stale_ok_once = true;
        if self.dump_mode {
            self.save_dirty_text_sides_now_sync(cx);
            let still = self
                .session.doc(self.session.active())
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
            } else if !saved_sides.is_empty() {
                self.reload_text_sides(ReloadReason::SaveVerify, &saved_sides, cx);
            }
            return;
        }
        if saved_sides.is_empty() {
            return;
        }
        let doc = self.session.active();
        let after = crate::text::shell_state::AfterSave::ReloadVerify {
            doc,
            sides: saved_sides,
        };
        let _ = self.save_dirty_text_sides_now_async(Some(after), cx);
    }

    /// 文本会话载入：建新视图 `TextView`（`open_text_live`）。
    pub(crate) fn reload_text(&mut self, cx: &mut Context<Self>) {
        self.open_text_live(cx);
    }
}
