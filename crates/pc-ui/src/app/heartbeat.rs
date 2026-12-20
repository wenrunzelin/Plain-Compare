//! **全软件唯一心跳源 + 活动页单槽任务**（控制器契约 §五 #6 / C-05、C-06）。
//!
//! - 整个软件只有一个心跳槽、至多一个运行中的定时任务；
//! - **槽空即停**：没有登记任务时不跑任何定时循环（不空转、不残留睡眠任务）；
//! - 任一活动页（文件夹比较页 / 文本比较页 / 主页）登记自己的周期任务：
//!   登记即启动并**顶掉前一个任务（立即取消其任务句柄）**，只保留最后登记的那一个；
//! - 活动页失活（切会话 / 切页 / 回主页 / 关闭）立即注销；
//! - 回调先核验 `(slot token, owner)`，被顶替或晚到的直接丢弃；
//! - 触发按页类型分流：文件夹 → `refresh(AutoTimer)`；文本 → 文本既有定时刷新路径；主页 → 其登记任务。
//!
//! `HeartbeatSlot` 是纯状态机（无 gpui），可用假时钟/假调度单测；异步定时循环与
//! `Task` 句柄由 `Shell` 持有，注销/顶替时丢弃句柄即取消。

use std::time::Duration;

use gpui::*;
use pc_core::command::{ModuleKind, SessionId};
use pc_core::text::contract::ReloadReason;

use crate::Shell;

/// 当前占着心跳槽的是谁（带会话身份，切会话后旧任务晚到会被丢弃）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeartbeatOwner {
    Folder(SessionId),
    Text(SessionId),
    Home,
}

/// 心跳单槽的纯状态（token / owner / 周期秒数）。空槽 = `owner.is_none()`。
#[derive(Debug, Default)]
pub(crate) struct HeartbeatSlot {
    token: u64,
    owner: Option<HeartbeatOwner>,
    secs: u32,
}

impl HeartbeatSlot {
    pub(crate) fn token(&self) -> u64 {
        self.token
    }

    pub(crate) fn owner(&self) -> Option<HeartbeatOwner> {
        self.owner
    }

    pub(crate) fn secs(&self) -> u32 {
        self.secs
    }

    /// 槽里没有任务（初始 / 注销后 / 失活后）：心跳源必须停止。
    pub(crate) fn is_empty(&self) -> bool {
        self.owner.is_none() || self.secs == 0
    }

    /// 登记任务：token 递增（旧任务立即失效）；`secs == 0` 等价于注销。
    pub(crate) fn register(&mut self, owner: HeartbeatOwner, secs: u32) -> u64 {
        self.token = self.token.wrapping_add(1);
        if secs == 0 {
            self.owner = None;
            self.secs = 0;
            return self.token;
        }
        self.owner = Some(owner);
        self.secs = secs;
        self.token
    }

    /// 注销任务：token 递增，槽清空（心跳停）。
    pub(crate) fn unregister(&mut self) -> u64 {
        self.token = self.token.wrapping_add(1);
        self.owner = None;
        self.secs = 0;
        self.token
    }

    /// 回调核验：token 与 owner 都仍是登记时的那个才允许执行。
    pub(crate) fn accepts(&self, token: u64, owner: HeartbeatOwner) -> bool {
        self.token == token && self.owner == Some(owner) && self.secs > 0
    }
}

/// 按页类型把心跳目标路由到槽（无活动页 / 间隔为 0 / 非比较页 → `None`）。
pub(crate) fn heartbeat_route(
    kind: ModuleKind,
    id: SessionId,
    secs: u32,
) -> Option<(HeartbeatOwner, u32)> {
    if secs == 0 {
        return None;
    }
    match kind {
        ModuleKind::Folder => Some((HeartbeatOwner::Folder(id), secs)),
        ModuleKind::Text => Some((HeartbeatOwner::Text(id), secs)),
        _ => None,
    }
}

impl Shell {
    /// 当前活动页应登记的心跳任务（无活动页 / 间隔为 0 / 非比较页 → `None`）。
    pub(crate) fn heartbeat_target(&self) -> Option<(HeartbeatOwner, u32)> {
        if !self.showing_compare() {
            return None;
        }
        let id = self.session.active();
        let doc = self.active_doc()?;
        heartbeat_route(doc.kind(), id, doc.rules().auto_refresh_sec)
    }

    /// 把心跳槽对齐到当前活动页：换了页面/会话/参数就顶掉旧任务；失活/槽空即停。
    ///
    /// 每帧由 `sync_shortcut_page` 调用（幂等），关键生命周期点（打开/激活/关闭/改规则）
    /// 也会主动调用，保证失活后立即注销，不靠旧任务醒来查代次。
    pub(crate) fn heartbeat_sync(&mut self, cx: &mut Context<Self>) {
        match self.heartbeat_target() {
            Some((owner, secs)) => {
                let same = self.heartbeat.owner() == Some(owner)
                    && self.heartbeat.secs() == secs
                    && self.heartbeat_task.is_some();
                if !same {
                    self.heartbeat_register_page(owner, secs, cx);
                }
            }
            None => {
                if self.heartbeat.owner().is_some() || self.heartbeat_task.is_some() {
                    self.heartbeat_unregister();
                }
            }
        }
    }

    /// 登记任务：**先立即取消旧任务句柄**，再为当前页装唯一的新任务。
    pub(crate) fn heartbeat_register_page(
        &mut self,
        owner: HeartbeatOwner,
        secs: u32,
        cx: &mut Context<Self>,
    ) {
        // 顶出前一个：丢弃旧 Task 句柄即取消它（不靠醒来查代次）。
        self.heartbeat_task = None;
        let token = self.heartbeat.register(owner, secs);
        self.auto_refresh_gen = self.auto_refresh_gen.wrapping_add(1);
        if secs == 0 {
            return;
        }
        let task = cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_secs(u64::from(secs)))
                .await;
            let alive = this
                .update(cx, |shell: &mut Shell, cx| {
                    // 被顶替 / 已注销 / 晚到 → 丢弃这一拍并退出。
                    if !shell.heartbeat.accepts(token, owner) {
                        return false;
                    }
                    match owner {
                        HeartbeatOwner::Folder(id) => shell.auto_refresh_tick(id, cx),
                        HeartbeatOwner::Text(id) => shell.text_auto_refresh_tick(id, cx),
                        HeartbeatOwner::Home => {}
                    }
                    true
                })
                .unwrap_or(false);
            if !alive {
                break;
            }
        });
        self.heartbeat_task = Some(task);
    }

    /// 注销当前活动页任务：槽清空、**心跳停止**（不再残留任何定时循环）。
    pub(crate) fn heartbeat_unregister(&mut self) {
        self.heartbeat_task = None;
        self.heartbeat.unregister();
        self.auto_refresh_gen = self.auto_refresh_gen.wrapping_add(1);
    }

    /// 文件夹页的定时拍：只对登记它的那个文件夹会话生效，按 timer 原因刷新。
    pub(crate) fn auto_refresh_tick(&mut self, owner_id: SessionId, cx: &mut Context<Self>) {
        let same = self.session.active() == owner_id
            && self
                .active_doc()
                .is_some_and(|d| d.kind() == ModuleKind::Folder);
        if !same {
            crate::trace::mark("auto-refresh:skip(stale)");
            return;
        }
        if self.scan_busy() {
            crate::trace::mark("auto-refresh:skip(busy)");
            return;
        }
        crate::trace::mark("auto-refresh:fired");
        self.refresh_with(crate::folder::controller::RefreshCause::AutoTimer, cx);
    }

    /// 文本页的定时拍：走文本既有重载路径，守脏页 / 模态 / 文件对话框并发约束。
    ///
    /// 不留下文件夹恢复快照、不走 `start_scan`；有未保存改动时跳过（不自动覆盖编辑现场）。
    pub(crate) fn text_auto_refresh_tick(&mut self, owner_id: SessionId, cx: &mut Context<Self>) {
        let same = self.session.active() == owner_id
            && self
                .active_doc()
                .is_some_and(|d| d.kind() == ModuleKind::Text && d.has_text_view());
        if !same {
            crate::trace::mark("auto-refresh:skip(stale)");
            return;
        }
        // 模态框 / 对话框 / 编辑窗 / 文件选择对话框在途：这一拍让路，不并发重载。
        if self.picker_busy
            || self.prompt.is_some()
            || self.edit_window.is_some()
            || self.any_op_dialog_handle_open()
        {
            crate::trace::mark("auto-refresh:skip(text-modal)");
            return;
        }
        // 有未保存改动：定时刷新不自动丢编辑，交给用户手动「重新载入」三选一。
        if self.dirty_text_path(cx).is_some() {
            crate::trace::mark("auto-refresh:skip(text-dirty)");
            return;
        }
        crate::trace::mark("auto-refresh:fired(text)");
        self.reload_text_sides(ReloadReason::ExternalChange, &[0, 1], cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{heartbeat_route, HeartbeatOwner, HeartbeatSlot};
    use pc_core::command::{ModuleKind, SessionId};

    /// 假调度器：只记"当前活着的定时任务"，用来验槽与任务数一一对应、顶替即取消。
    struct FakeScheduler {
        slot: HeartbeatSlot,
        timers: Vec<(u64, HeartbeatOwner, bool)>,
        fired: u32,
    }

    impl FakeScheduler {
        fn new() -> Self {
            Self { slot: HeartbeatSlot::default(), timers: Vec::new(), fired: 0 }
        }
        fn register(&mut self, owner: HeartbeatOwner, secs: u32) {
            // 顶替：旧任务句柄丢弃即取消（等价 Shell 上 `heartbeat_task = Some(new)`）。
            for t in self.timers.iter_mut() {
                t.2 = true;
            }
            let token = self.slot.register(owner, secs);
            if !self.slot.is_empty() {
                self.timers.push((token, owner, false));
            }
        }
        fn unregister(&mut self) {
            self.slot.unregister();
            for t in self.timers.iter_mut() {
                t.2 = true;
            }
        }
        fn active(&self) -> usize {
            self.timers.iter().filter(|t| !t.2).count()
        }
        fn fire(&mut self, token: u64, owner: HeartbeatOwner) -> bool {
            if self.slot.accepts(token, owner) {
                self.fired += 1;
                true
            } else {
                false
            }
        }
    }

    fn folder(n: u64) -> HeartbeatOwner {
        HeartbeatOwner::Folder(SessionId(n))
    }

    #[test]
    fn empty_slot_stops_heartbeat_and_rejects_late_callbacks() {
        let mut slot = HeartbeatSlot::default();
        assert!(slot.is_empty());
        assert!(!slot.accepts(0, folder(1)));

        // 登记即启动：槽内恰一个任务，旧 token 立即失效。
        let t1 = slot.register(folder(1), 60);
        assert!(!slot.is_empty());
        assert_eq!(slot.secs(), 60);
        assert!(slot.accepts(t1, folder(1)));
        assert!(!slot.accepts(t1, folder(2)), "owner 不匹配拒绝");
        assert!(!slot.accepts(t1.wrapping_sub(1), folder(1)), "旧 token 拒绝");

        // 进一个顶掉前一个：token 前进，前一个任务晚到被丢弃。
        let t2 = slot.register(folder(2), 30);
        assert!(t2 != t1);
        assert!(!slot.accepts(t1, folder(1)));
        assert!(slot.accepts(t2, folder(2)));
        assert_eq!(slot.secs(), 30);

        // 注销：槽空即停。
        slot.unregister();
        assert!(slot.is_empty());
        assert!(!slot.accepts(t2, folder(2)));
    }

    #[test]
    fn zero_seconds_means_not_registered() {
        let mut slot = HeartbeatSlot::default();
        let t = slot.register(folder(1), 0);
        assert!(slot.is_empty());
        assert_eq!(slot.owner(), None);
        assert!(!slot.accepts(t, folder(1)));
    }

    #[test]
    fn fake_clock_task_count_follows_single_slot() {
        let mut s = FakeScheduler::new();
        assert_eq!(s.active(), 0, "槽空即停：没有任务");

        // A 登记 → 1 个任务；切 B 顶替 → A 立即取消，只剩 B 一个。
        s.register(folder(1), 60);
        let (ta, oa) = (s.timers[0].0, s.timers[0].1);
        assert_eq!(s.active(), 1);
        s.register(folder(2), 30);
        assert_eq!(s.active(), 1, "登记数 ≤1、心跳源 ≤1");
        assert!(s.timers[0].2, "A 任务句柄被丢弃即取消");
        let (tb, ob) = (s.timers[1].0, s.timers[1].1);
        assert!(!s.fire(ta, oa), "A 晚到回调丢弃");
        assert!(s.fire(tb, ob), "B 运行中");
        assert_eq!(s.fired, 1);

        // 切主页 / 关会话：槽空，任务数 0，之后没有任何回调能跑。
        s.unregister();
        assert_eq!(s.active(), 0);
        assert!(!s.fire(tb, ob), "注销后旧任务回调丢弃");
        assert_eq!(s.fired, 1);

        // 主页任务用同一槽；被文件夹页任务顶掉后主页回调被丢弃。
        s.register(HeartbeatOwner::Home, 10);
        let (th, oh) = (s.timers[2].0, s.timers[2].1);
        assert!(s.fire(th, oh));
        s.register(folder(3), 60);
        assert_eq!(s.active(), 1);
        assert!(!s.fire(th, oh), "主页回调不串页");
        assert_eq!(s.fired, 2);
    }

    #[test]
    fn route_by_page_kind() {
        let id = SessionId(5);
        assert_eq!(heartbeat_route(ModuleKind::Folder, id, 60), Some((folder(5), 60)));
        assert_eq!(
            heartbeat_route(ModuleKind::Text, id, 15),
            Some((HeartbeatOwner::Text(id), 15))
        );
        assert_eq!(heartbeat_route(ModuleKind::Folder, id, 0), None, "0 秒 = 不登记");
        assert_eq!(heartbeat_route(ModuleKind::Empty, id, 60), None, "非比较页不登记");
    }

    #[test]
    fn home_owner_uses_same_single_slot() {
        let mut slot = HeartbeatSlot::default();
        let t = slot.register(HeartbeatOwner::Home, 10);
        assert_eq!(slot.owner(), Some(HeartbeatOwner::Home));
        assert!(slot.accepts(t, HeartbeatOwner::Home));
        // 主页任务被文件夹页任务顶掉。
        let f = slot.register(folder(7), 60);
        assert!(!slot.accepts(t, HeartbeatOwner::Home));
        assert!(slot.accepts(f, folder(7)));
    }
}
