//! 撤销上一步文件操作（文件夹比较页，`Ctrl+Z` / 「操作」菜单首项「撤销上一步」）。
//!
//! 记录只存一条，归会话控制器（`FolderController::last_undo`）；本模块只做：
//! 取记录 → 后台执行 `pc_core::file_undo::execute_undo` → 把结果当普通 `OpReport`
//! 交回同一条回填链（日志 / 刷新 / 控制器替换撤销槽）。
//!
//! **撤销本身不可再撤销**：交回的报告 `undo = None`，成功（`changed`）后控制器
//! 自然把这条记录清掉；被计划拦下（一个字节没动）时报告 `changed = false`，
//! 记录保留——用户处理好占用/改动后可以再按一次。

use gpui::*;
use pc_core::command::SessionId;
use pc_core::file_undo::{execute_undo, UndoRecord, UndoReport};
use pc_core::lang::keys;
use pc_core::prompt::PromptRequest;
use pc_platform::StandardOpFs;

use crate::folder::ops::slot::WriteTicket;
use crate::folder::ops::OpReport;
use crate::Shell;

impl Shell {
    /// 命令入口：撤销上一步文件操作。
    pub(crate) fn undo_last_file_op(&mut self, cx: &mut Context<Self>) {
        let owner = self.session.active();
        let Some(record) = self
            .active_doc()
            .and_then(|d| d.folder_controller())
            .and_then(|c| c.undo_record())
            .cloned()
        else {
            return;
        };
        // 与复制/粘贴同一条写槽闸：别的写事务在跑 → 直接拒绝，不排队。
        let ticket: Option<WriteTicket> = match self.active_write_slot() {
            Some(slot) => match slot.try_enter() {
                Ok(t) => Some(t),
                Err(_) => {
                    let roots = self.active_folder_roots_label();
                    let msg = self.i18n.t(keys::LOG_ALIGN_BUSY).to_string();
                    self.log_folder_entry_at(&roots, msg);
                    return;
                }
            },
            None => None,
        };
        let roots = self.active_folder_roots_label();
        if self.dump_mode {
            let fs = StandardOpFs::new();
            let report = execute_undo(&fs, &record);
            drop(ticket);
            self.finish_undo(owner, roots, record, report, cx);
            return;
        }
        self.pending_async_enter();
        let rec_bg = record.clone();
        let task = cx.background_executor().spawn(async move {
            let fs = StandardOpFs::new();
            execute_undo(&fs, &rec_bg)
        });
        cx.spawn(async move |this, cx| {
            let report = task.await;
            let _ = this.update(cx, |shell, cx| {
                shell.pending_async_leave();
                drop(ticket);
                shell.finish_undo(owner, roots, record, report, cx);
            });
        })
        .detach();
    }

    /// 撤销任务回到主线程：写日志、弹拦截/失败原因、按普通操作报告交回控制器。
    fn finish_undo(
        &mut self,
        owner: SessionId,
        roots: String,
        record: UndoRecord,
        report: UndoReport,
        cx: &mut Context<Self>,
    ) {
        let text = if !report.blocks.is_empty() {
            self.i18n.t(keys::LOG_UNDO_BLOCKED).to_string()
        } else if report.ok {
            self.i18n.t(keys::LOG_UNDO_DONE).to_string()
        } else {
            self.i18n.t(keys::LOG_UNDO_FAILED).to_string()
        };
        let lines = vec![self.log_folder_entry(&roots, &text)];
        if !report.blocks.is_empty() {
            let notes: Vec<String> = report
                .blocks
                .iter()
                .take(5)
                .map(|b| self.i18n.m(&b.reason))
                .collect();
            self.show_prompt(
                PromptRequest::title_only(keys::PROMPT_UNDO_BLOCKED_TITLE)
                    .with_note(notes.join("\n")),
                cx,
            );
        } else if !report.failures.is_empty() {
            let notes: Vec<String> = report
                .failures
                .iter()
                .take(5)
                .map(|f| self.i18n.m(&f.reason))
                .collect();
            self.show_prompt(
                PromptRequest::title_only(keys::PROMPT_UNDO_FAILED_TITLE)
                    .with_note(notes.join("\n")),
                cx,
            );
        }
        self.deliver_op_report(owner, OpReport::from_undo(&record, &report), lines, cx);
        cx.notify();
    }

    /// 状态转储：`folder_undo`（判据断言「有没有 / 是哪一种 / 刷新哪些 rel」）。
    pub(crate) fn dump_folder_undo(&self) -> serde_json::Value {
        match self
            .active_doc()
            .and_then(|d| d.folder_controller())
            .and_then(|c| c.undo_record())
        {
            Some(rec) => serde_json::json!({
                "available": true,
                "kind": rec.kind(),
                "affected": rec.affected,
            }),
            None => serde_json::json!({ "available": false, "kind": null, "affected": [] }),
        }
    }
}
