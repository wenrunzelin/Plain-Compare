//! **文本页壳层守卫状态**（Shell 收口）：保存确认、心跳代次、外部改动去重、大文件提示。
//!
//! 原 6 个字段散在 `Shell` 上；它们只服务文本页壳层（保存/静默重载/心跳/提示回执），
//! 定义收回文本域，Shell 只持一份实例（`text_shell`）。

use std::collections::HashMap;

use gpui::Subscription;
use pc_core::command::SessionId;

/// 文件 IO 异步化后，保存完成时要接着做的动作（控制器在全部保存结束后执行）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AfterSave {
    /// 「保存并重新载入」：存完核对；仍脏 → 提示保存失败；否则按 SaveVerify 重读存过的侧。
    ReloadVerify { doc: SessionId, sides: Vec<usize> },
    /// 关脏页：先存再关（与旧同步顺序一致：存完再关目标会话）。
    CloseSession(SessionId),
    /// 退出脏页：先存该会话再退（写盘完成后核对它已干净，再按 flavor 续退）。
    QuitAfterSave {
        doc: SessionId,
        flavor: crate::app::quit::QuitFlavor,
    },
}

/// 一份文档在途的文本保存（按侧记；全部侧结束后取走 `after` 动作）。
#[derive(Default)]
pub(crate) struct PendingSaves {
    pub(in crate::text) sides: [bool; 2],
    pub(in crate::text) after: Vec<AfterSave>,
    /// 该侧写盘进度（冻结条与退出进度页读同一份）。
    pub(in crate::text) progress: [Option<std::sync::Arc<crate::app::work_desk::WorkProgress>>; 2],
}

impl PendingSaves {
    pub(crate) fn any(&self) -> bool {
        self.sides[0] || self.sides[1]
    }
}

pub(crate) struct TextShellState {
    /// 打开/重载/换页代次：后台完成回来时核对，过期结果丢弃（切会话/换页/新请求即作废）。
    pub(in crate::text) load_gen: u64,
    /// 正在后台打开或重载的文档（同一时刻至多一个；页面编辑让位）。
    pub(in crate::text) loading: Option<SessionId>,
    /// 在途文本保存（按文档）；完成后按 `after` 收尾。
    pub(in crate::text) saves: HashMap<SessionId, PendingSaves>,
    /// 外部改动探测在途（避免定时拍叠任务）。
    pub(in crate::text) hb_checking: bool,
    /// 撞线后用户选了"继续编辑"：下一次超限**直接自动保存**，不再问。
    pub(in crate::text) budget_armed: Option<usize>,
    /// 这一次保存**允许覆盖"打开后被外部改过"的文件**（用户刚对那一问说了是）。
    /// 做成一次性开关（用一次就清），不把下一次保存也放过去。
    pub(in crate::text) stale_ok_once: bool,
    /// 文本页外部改动心跳：定时器代次（重开/换页后让老循环退休）。
    pub(in crate::text) hb_gen: u64,
    /// 文本视图实体观察订阅（子实体通知时壳层取走编辑日志事实）。
    pub(in crate::text) text_view_sub: Option<Subscription>,
    /// 上次已经提示过的外部改动签名 `[(侧, mtime ns)]`（同一份改动不重复弹框）。
    pub(in crate::text) hb_seen: Option<Vec<(usize, u64)>>,
    /// 超大文件**本次会话已经问过"要重写整个文件"**（按侧记）。
    pub(in crate::text) huge_warned: [bool; 2],
}

impl TextShellState {
    /// 外部改动 / 覆盖确认答「是」：只放行这一次保存。
    pub(crate) fn allow_overwrite_once(&mut self) {
        self.stale_ok_once = true;
    }

    /// 撞线后用户选「继续编辑」：下一次超限直接自动保存（不再问）。
    pub(crate) fn arm_budget_when_declined(&mut self, side: usize) {
        self.budget_armed = Some(side);
    }

    /// 超大文件已问过「要重写整个文件」：本场不再问（按侧记）。
    pub(crate) fn mark_huge_warned(&mut self, side: usize) {
        self.huge_warned[side.min(1)] = true;
    }

    /// 文本页壳层是否有在途任务（打开/重载、保存、外部改动探测）。
    pub(crate) fn has_inflight(&self) -> bool {
        self.loading.is_some() || !self.saves.is_empty() || self.hb_checking
    }
}

impl Default for TextShellState {
    fn default() -> Self {
        Self {
            load_gen: 0,
            loading: None,
            saves: HashMap::new(),
            hb_checking: false,
            budget_armed: None,
            stale_ok_once: false,
            hb_gen: 0,
            text_view_sub: None,
            hb_seen: None,
            huge_warned: [false; 2],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_inactive() {
        let s = TextShellState::default();
        assert!(s.budget_armed.is_none() && !s.stale_ok_once);
        assert_eq!(s.hb_gen, 0);
        assert!(s.text_view_sub.is_none() && s.hb_seen.is_none());
        assert_eq!(s.huge_warned, [false, false]);
        assert!(s.loading.is_none() && s.saves.is_empty() && !s.hb_checking);
    }
}
