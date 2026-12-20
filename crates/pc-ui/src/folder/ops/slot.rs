//! 唯一写事务槽（O-03，文件操作模块纯状态，无 gpui）。
//!
//! 每个文件夹会话一份：[`WriteSlot`] 是句柄（`Rc` 共享同一槽），
//! 入口 `try_enter()` 占槽拿到 [`WriteTicket`]；**槽被占时直接回执 `Busy`**
//! （不预演、不开窗、不碰盘、不排队）。
//!
//! 票据随事务窗口一起活：窗口销毁（`Drop`）票据自动落下、槽复位，
//! 不需要调用方在每条收尾路径记得释放。只读精确比较不进本槽。

use std::cell::RefCell;
use std::rc::Rc;

/// 忙拒回执：槽被别的写事务占着。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Busy;

#[derive(Default)]
struct SlotInner {
    next: u64,
    holder: Option<u64>,
}

/// 每会话一个的唯一写事务槽句柄。
#[derive(Clone, Default)]
pub(crate) struct WriteSlot {
    inner: Rc<RefCell<SlotInner>>,
}

impl WriteSlot {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.inner.borrow().holder.is_some()
    }

    /// 尝试进槽。已占时返回 [`Busy`] 且不做任何事；成功返回票据，落下即归还。
    pub(crate) fn try_enter(&self) -> Result<WriteTicket, Busy> {
        if self.is_busy() {
            return Err(Busy);
        }
        let mut inner = self.inner.borrow_mut();
        debug_assert!(inner.holder.is_none());
        inner.next = inner.next.wrapping_add(1);
        let id = inner.next;
        inner.holder = Some(id);
        Ok(WriteTicket {
            id,
            slot: self.clone(),
        })
    }
}

/// 占槽回执：Drop 时只释放**自己这一张**票（旧票不会误放新持有者）。
pub(crate) struct WriteTicket {
    id: u64,
    slot: WriteSlot,
}

impl Drop for WriteTicket {
    fn drop(&mut self) {
        let mut inner = self.slot.inner.borrow_mut();
        if inner.holder == Some(self.id) {
            inner.holder = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::ops::exact_txn::ExactTxn;
    use pc_core::exact::ExactMethod;

    #[test]
    fn busy_slot_rejects_second_intent_with_no_side_effects() {
        let slot = WriteSlot::new();
        assert!(!slot.is_busy());
        let first = slot.try_enter().expect("空槽应当可进");
        assert!(slot.is_busy());

        // 第二个写意图：直接 Busy，不占槽、不改任何状态（不预演/不开窗/不碰盘）。
        let mut touched = 0u32;
        let second = slot.try_enter();
        if second.is_ok() {
            touched += 1;
        }
        assert_eq!(second.err(), Some(Busy));
        assert_eq!(touched, 0, "忙拒不产生副作用");
        assert!(slot.is_busy(), "原持有者仍占槽");

        // 票据落下（关窗/Drop）→ 槽复位，可再次进入。
        drop(first);
        assert!(!slot.is_busy());
        let again = slot.try_enter().expect("槽复位后可再进入");
        assert!(slot.is_busy());
        drop(again);
        assert!(!slot.is_busy());
    }

    #[test]
    fn stale_ticket_drop_never_releases_a_new_holder() {
        let slot = WriteSlot::new();
        let old = slot.try_enter().unwrap();
        let old_id = old.id;
        // 模拟旧票还没落地时新票已进槽（同一槽上的代号必须不同）。
        // 正常生命周期由 RAII 保证不会并发两张票；这里直接验 Drop 的代号守卫。
        drop(old);
        let current = slot.try_enter().unwrap();
        assert_ne!(current.id, old_id, "每次进槽代号递增");
        // 伪造一张旧票去 Drop：不得放掉当前持有者。
        let stale = WriteTicket {
            id: old_id,
            slot: slot.clone(),
        };
        drop(stale);
        assert!(slot.is_busy(), "旧票 Drop 不能误放新持有者");
        drop(current);
        assert!(!slot.is_busy());
    }

    #[test]
    fn read_only_exact_does_not_need_or_take_the_write_slot() {
        let slot = WriteSlot::new();
        let held = slot.try_enter().expect("写事务占槽");

        // 写槽被占期间，只读精确比较状态机照常建立/勾选/起算（不查写槽、不占槽）。
        let mut txn = ExactTxn::new(["L/a".into(), "R/a".into()], None, None);
        assert!(txn.toggle_check(ExactMethod::Crc32));
        let _job = txn.start_next().expect("精确比较独立只读任务槽");
        assert!(txn.running().is_some());
        assert!(slot.is_busy(), "原写持有者不受影响，精确比较也不占写槽");

        // 关掉只读任务后写槽仍由原持有者占着，直到它自己释放。
        txn.dismiss();
        assert!(slot.is_busy());
        drop(held);
        assert!(!slot.is_busy());
    }

    #[test]
    fn exact_running_leaves_write_slot_empty() {
        let slot = WriteSlot::new();
        let mut txn = ExactTxn::new(["L/a".into(), "R/a".into()], None, None);
        assert!(txn.toggle_check(ExactMethod::Md5));
        let _job = txn.start_next().expect("精确比较起算");
        assert!(!slot.is_busy(), "精确比较在跑期间写槽仍空");
        let t = slot.try_enter().expect("写事务可以照常占槽");
        assert!(slot.is_busy());
        drop(t);
        txn.dismiss();
        assert!(!slot.is_busy(), "关掉只读任务后写槽空闲");
    }
}
