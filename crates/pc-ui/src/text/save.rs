//! **保存入口（新视图）**：单侧 / 带确认单侧 / 全部脏侧。
//!
//! 真正写盘在 `TextView::save → TextPage::save`（`text/shell.rs::save_text_side_live`）。

use crate::Shell;
use gpui::{App, Context};
use pc_core::lang::keys;

/// 保存覆盖前的下一步：由配置开关与诊断代答共同决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SaveConfirmStep {
    /// 直接写盘（配置关闭了覆盖确认，或诊断代答「是」）。
    SaveNow,
    /// 不写（诊断代答「否」）。
    Refuse,
    /// 弹覆盖确认框。
    Ask,
}

fn save_confirm_step(config_confirm: bool, diag: Option<bool>) -> SaveConfirmStep {
    match diag {
        Some(true) => SaveConfirmStep::SaveNow,
        Some(false) => SaveConfirmStep::Refuse,
        None if !config_confirm => SaveConfirmStep::SaveNow,
        None => SaveConfirmStep::Ask,
    }
}

impl Shell {
    /// 鼠标落点所在文本栏（0/1）；没进过正文退回光标焦点栏；都没有 → `None`。
    pub(crate) fn text_focus_side(&self, cx: &App) -> Option<usize> {
        let doc = self.active_doc()?;
        if doc.kind() != pc_core::command::ModuleKind::Text {
            return None;
        }
        let v = doc.text_view_ref()?;
        let tv = v.read(cx);
        tv.hover_row_side()
            .map(|(_, side)| side.min(1))
            .or_else(|| tv.page().focus_side())
    }

    /// `Ctrl+S`（不进菜单）：保存**鼠标落点所在那一栏**；无落点退到光标焦点侧；
    /// 都没有 → 保存两栏所有未保存侧。
    /// 主菜单「文件 → 保存编辑过的文件」走 [`Self::save_dirty_text_sides`]（两栏哪栏脏存哪栏）。
    pub(crate) fn text_save_command(&mut self, cx: &mut Context<Self>) {
        match self.text_focus_side(cx) {
            Some(side) => {
                let _ = self.save_text_side(side, cx);
            }
            None => {
                let _ = self.save_dirty_text_sides(cx);
            }
        }
    }

    /// 保存文本页一侧（直接写，不问）：走 `TextPage::save`（先 flush 行内缓冲）。
    pub(crate) fn save_text_side_now(&mut self, side: usize, cx: &mut Context<Self>) -> bool {
        self.save_text_side_live(side, cx)
    }

    /// 某一侧脏不脏；脏就给出它的路径。
    pub(crate) fn dirty_text_side_path(&self, side: usize, cx: &App) -> Option<String> {
        let doc = self.active_doc()?;
        if doc.kind() != pc_core::command::ModuleKind::Text {
            return None;
        }
        let v = doc.text_view_ref()?;
        if !v.read(cx).page().is_dirty(side) {
            return None;
        }
        Some(if side == 0 {
            doc.path0().clone()
        } else {
            doc.path1().clone()
        })
    }

    /// 第一条脏的侧（两侧都脏取左）。
    pub(crate) fn dirty_text_path(&self, cx: &App) -> Option<String> {
        self.dirty_text_side_path(0, cx)
            .or_else(|| self.dirty_text_side_path(1, cx))
    }

    /// 保存某一侧（带覆盖确认；`--diag-save-confirm` 可代答）。
    pub(crate) fn save_text_side(&mut self, side: usize, cx: &mut Context<Self>) -> bool {
        let Some(path) = self.dirty_text_side_path(side, cx) else {
            return false;
        };
        let step = save_confirm_step(
            self.settings().file_ops.confirm_overwrite,
            self.diag_save_confirm,
        );
        match step {
            SaveConfirmStep::SaveNow => self.save_text_side_now(side, cx),
            SaveConfirmStep::Refuse => false,
            SaveConfirmStep::Ask => {
                let req = pc_core::prompt::PromptRequest::confirm(
                    keys::TXT_SAVE_CONFIRM_TITLE,
                    keys::TXT_SAVE_CONFIRM_BODY,
                )
                .with_note(path);
                self.prompt_action = Some(crate::PromptAction::SaveSide(side));
                self.show_prompt(req, cx);
                false
            }
        }
    }

    /// 保存所有脏的侧（带覆盖确认）。
    pub(crate) fn save_dirty_text_sides(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(path) = self.dirty_text_path(cx) else {
            return false;
        };
        let step = save_confirm_step(
            self.settings().file_ops.confirm_overwrite,
            self.diag_save_confirm,
        );
        match step {
            SaveConfirmStep::SaveNow => self.save_dirty_text_sides_now(cx),
            SaveConfirmStep::Refuse => false,
            SaveConfirmStep::Ask => {
                let req = pc_core::prompt::PromptRequest::confirm(
                    keys::TXT_SAVE_CONFIRM_TITLE,
                    keys::TXT_SAVE_CONFIRM_BODY,
                )
                .with_note(path);
                self.prompt_action = Some(crate::PromptAction::SaveAllDirty);
                self.show_prompt(req, cx);
                false
            }
        }
    }

    /// 保存所有脏的侧（不问）的**同步路径**（dump 模式/同步收尾用；UI 模式走异步调度）。
    pub(crate) fn save_dirty_text_sides_now_sync(&mut self, cx: &mut Context<Self>) -> bool {
        let mut any = false;
        for side in 0..2 {
            any |= self.save_text_side_now(side, cx);
        }
        if any {
            cx.notify();
        }
        any
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirm_overwrite_config_decides_whether_prompt_is_skipped() {
        assert_eq!(save_confirm_step(true, None), SaveConfirmStep::Ask);
        assert_eq!(save_confirm_step(false, None), SaveConfirmStep::SaveNow);
        // 诊断代答优先于配置，便于脚本固定走哪条路。
        assert_eq!(save_confirm_step(true, Some(true)), SaveConfirmStep::SaveNow);
        assert_eq!(save_confirm_step(false, Some(false)), SaveConfirmStep::Refuse);
    }
}
