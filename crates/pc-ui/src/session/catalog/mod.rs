//! **会话库**（SM-03）：会话定义与历史的唯一内存数据源与写策略。
//!
//! 纯逻辑：不碰 gpui/磁盘/Shell/配置；记录规则复用 `pc-core::session_store`，
//! 写后换新快照（`rev+1`），旧快照不变。落盘由控制器（本轮过渡期由 Shell 装配）
//! 在读快照后交给状态存储服务，不在本模块。

use pc_core::session_store::{same_session, SessionStore};
use pc_core::{SessionKind, SessionRecord};

use super::{CatalogSnapshot, RecordRef};

/// 会话库门面（每窗口一份；过渡期挂 Shell，SM-06 归会话控制器）。
pub(crate) struct SessionCatalog {
    inner: SessionStore,
    rev: u64,
}

impl SessionCatalog {
    pub(crate) fn new() -> Self {
        Self {
            inner: SessionStore::new(),
            rev: 0,
        }
    }

    pub(crate) fn from_parts(saved: Vec<SessionRecord>, auto: Vec<SessionRecord>) -> Self {
        Self {
            inner: SessionStore::from_parts(saved, auto),
            rev: 0,
        }
    }

    pub(crate) fn snapshot(&self) -> CatalogSnapshot {
        CatalogSnapshot {
            saved: self.inner.saved().to_vec(),
            auto: self.inner.auto().to_vec(),
            rev: self.rev,
        }
    }

    pub(crate) fn saved_count(&self) -> usize {
        self.inner.saved_count()
    }

    pub(crate) fn auto_count(&self) -> usize {
        self.inner.auto_count()
    }

    /// 只读切片（界面只读查询便利口；对外传值/跨模块仍用 `snapshot()`）。
    pub(crate) fn saved(&self) -> &[SessionRecord] {
        self.inner.saved()
    }

    pub(crate) fn auto(&self) -> &[SessionRecord] {
        self.inner.auto()
    }

    pub(crate) fn saved_at(&self, index: usize) -> Option<&SessionRecord> {
        self.inner.saved_at(index)
    }

    pub(crate) fn auto_at(&self, index: usize) -> Option<&SessionRecord> {
        self.inner.auto_at(index)
    }

    /// 按身份查找：先用户保存、再自动保存。
    pub(crate) fn find(
        &self,
        kind: SessionKind,
        left: &str,
        right: &str,
    ) -> Option<RecordRef> {
        if let Some(i) = self.inner.find_saved(kind, left, right) {
            return Some(RecordRef {
                saved: true,
                index: i,
            });
        }
        self.inner.find_auto(kind, left, right).map(|i| RecordRef {
            saved: false,
            index: i,
        })
    }

    pub(crate) fn find_saved(&self, kind: SessionKind, left: &str, right: &str) -> Option<usize> {
        self.inner.find_saved(kind, left, right)
    }

    pub(crate) fn find_auto(&self, kind: SessionKind, left: &str, right: &str) -> Option<usize> {
        self.inner.find_auto(kind, left, right)
    }

    /// 只读取记录（临时借用；跨帧/跨模块传值请用 `snapshot().record_at`）。
    pub(crate) fn record_at(&self, r: RecordRef) -> Option<&SessionRecord> {
        if r.saved {
            self.inner.saved().get(r.index)
        } else {
            self.inner.auto().get(r.index)
        }
    }

    pub(crate) fn toolbar_hidden_of(
        &self,
        kind: SessionKind,
        left: &str,
        right: &str,
    ) -> Option<bool> {
        self.inner.toolbar_hidden_of(kind, left, right)
    }

    pub(crate) fn set_toolbar_hidden(
        &mut self,
        kind: SessionKind,
        left: &str,
        right: &str,
        hidden: bool,
    ) -> bool {
        let changed = self.inner.set_toolbar_hidden(kind, left, right, hidden);
        if changed {
            self.rev += 1;
        }
        changed
    }

    /// 追加用户保存；自动保存中同身份记录被摘掉（保存后历史不重复）。
    pub(crate) fn add_saved(&mut self, rec: SessionRecord) -> RecordRef {
        let kind = rec.kind;
        let (left, right) = (rec.left.clone(), rec.right.clone());
        let index = self.inner.add_saved(rec);
        self.drop_auto_of(kind, &left, &right);
        self.rev += 1;
        RecordRef {
            saved: true,
            index,
        }
    }

    /// 普通保存：用户保存里同身份原位更新；否则新增并摘掉自动保存同身份。
    pub(crate) fn save_or_update_saved(&mut self, rec: SessionRecord) -> RecordRef {
        let kind = rec.kind;
        let (left, right) = (rec.left.clone(), rec.right.clone());
        if let Some(i) = self.inner.find_saved(kind, &left, &right) {
            let _ = self.inner.update_saved(i, rec);
            self.rev += 1;
            return RecordRef {
                saved: true,
                index: i,
            };
        }
        let index = self.inner.add_saved(rec);
        self.drop_auto_of(kind, &left, &right);
        self.rev += 1;
        RecordRef {
            saved: true,
            index,
        }
    }

    /// 另存为：永远新增用户保存条目，不动原记录与自动保存。
    pub(crate) fn add_copy(&mut self, rec: SessionRecord) -> RecordRef {
        let index = self.inner.add_saved(rec);
        self.rev += 1;
        RecordRef {
            saved: true,
            index,
        }
    }

    /// 自动保存：同身份就地刷新使用时间并保留首次 created_at（规则在 core）。
    pub(crate) fn add_auto(&mut self, rec: SessionRecord) -> RecordRef {
        let index = self.inner.add_auto(rec);
        self.rev += 1;
        RecordRef {
            saved: false,
            index,
        }
    }

    pub(crate) fn update_saved(&mut self, index: usize, rec: SessionRecord) -> bool {
        let ok = self.inner.update_saved(index, rec);
        if ok {
            self.rev += 1;
        }
        ok
    }

    pub(crate) fn remove_saved(&mut self, index: usize) -> Option<SessionRecord> {
        let gone = self.inner.remove_saved(index);
        if gone.is_some() {
            self.rev += 1;
        }
        gone
    }

    pub(crate) fn remove_auto(&mut self, index: usize) -> Option<SessionRecord> {
        let gone = self.inner.remove_auto(index);
        if gone.is_some() {
            self.rev += 1;
        }
        gone
    }

    /// 摘掉自动保存里同身份条目（用户保存成功后清理）。
    pub(crate) fn drop_auto_of(
        &mut self,
        kind: SessionKind,
        left: &str,
        right: &str,
    ) -> Option<SessionRecord> {
        let i = self.inner.find_auto(kind, left, right)?;
        let gone = self.inner.remove_auto(i);
        if gone.is_some() {
            self.rev += 1;
        }
        gone
    }

    /// 自动保存条目转用户保存（沿用或覆盖名字）；成功后自动侧移除该条。
    pub(crate) fn move_auto_to_saved(
        &mut self,
        index: usize,
        name: String,
    ) -> Option<RecordRef> {
        let idx = self.inner.move_auto_to_saved(index, name)?;
        self.rev += 1;
        Some(RecordRef {
            saved: true,
            index: idx,
        })
    }

    /// 标记用过：两类列表命中都刷新 `last_used_at`；不改 created_at。
    pub(crate) fn touch_used(
        &mut self,
        kind: SessionKind,
        left: &str,
        right: &str,
        now: i64,
    ) -> bool {
        let hit = self.inner.touch_used(kind, left, right, now);
        if hit {
            self.rev += 1;
        }
        hit
    }

    /// 启动修复：老记录 last_used_at=0 的按 created_at 补上。
    pub(crate) fn fill_missing_last_used(&mut self) -> usize {
        let n = self.inner.fill_missing_last_used();
        if n > 0 {
            self.rev += 1;
        }
        n
    }
}

/// 纯函数：按快照取一条记录（视图/页级用，不持库本体）。
pub(crate) fn snapshot_record_at(
    snap: &CatalogSnapshot,
    r: RecordRef,
) -> Option<&SessionRecord> {
    snap.record_at(r)
}

/// 纯函数：判断记录与 `(kind,left,right)` 是否同一会话（用 core 规则）。
pub(crate) fn same_identity(
    rec: &SessionRecord,
    kind: SessionKind,
    left: &str,
    right: &str,
) -> bool {
    same_session(rec, kind, left, right)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pc_core::SessionRules;

    fn rec(kind: SessionKind, name: &str, left: &str, right: &str, at: i64) -> SessionRecord {
        SessionRecord {
            kind,
            name: name.to_string(),
            left: left.to_string(),
            right: right.to_string(),
            description: String::new(),
            created_at: at,
            last_used_at: at,
            rules: SessionRules::default(),
            toolbar_hidden: false,
        }
    }

    #[test]
    fn snapshot_is_immutable_after_writes() {
        let mut c = SessionCatalog::new();
        let before = c.snapshot();
        let _ = c.add_saved(rec(SessionKind::Folder, "a", "D:/A", "D:/B", 1));
        assert_eq!(before.saved.len(), 0);
        assert_eq!(before.rev, 0);
        let after = c.snapshot();
        assert_eq!(after.saved.len(), 1);
        assert_eq!(after.rev, 1);
    }

    #[test]
    fn find_prefers_saved_and_identity_ignores_case_and_slashes() {
        let mut c = SessionCatalog::new();
        let _ = c.add_auto(rec(SessionKind::Folder, "auto", "D:/A", "D:/B", 1));
        let _ = c.add_saved(rec(SessionKind::Folder, "saved", "d:/a", "d:/b", 2));
        let r = c
            .find(SessionKind::Folder, "D:/a", "D:/b")
            .expect("identity hit");
        assert!(r.saved);
        assert!(same_identity(
            c.record_at(r).unwrap(),
            SessionKind::Folder,
            "d:/A/",
            "d:/b"
        ));
        // 不同 kind 不算同一条。
        assert!(c.find(SessionKind::Text, "D:/A", "D:/B").is_none());
    }

    #[test]
    fn save_or_update_merges_and_drops_auto() {
        let mut c = SessionCatalog::new();
        let _ = c.add_auto(rec(SessionKind::Folder, "auto", "d:/l", "d:/r", 10));
        let r1 = c.save_or_update_saved(rec(SessionKind::Folder, "v1", "d:/l", "d:/r", 11));
        assert_eq!(c.snapshot().saved.len(), 1);
        assert_eq!(c.snapshot().auto.len(), 0, "保存后自动保存同身份被摘");
        let r2 = c.save_or_update_saved(rec(SessionKind::Folder, "v2", "d:/l", "d:/r", 12));
        assert_eq!(r1, r2);
        let snap = c.snapshot();
        assert_eq!(snap.saved.len(), 1);
        assert_eq!(snap.saved[0].name, "v2");
    }

    #[test]
    fn add_saved_drops_auto_and_add_copy_does_not() {
        let mut c = SessionCatalog::new();
        let _ = c.add_auto(rec(SessionKind::Folder, "auto", "d:/l", "d:/r", 10));
        let _ = c.add_copy(rec(SessionKind::Folder, "copy", "d:/l", "d:/r", 11));
        assert_eq!(c.snapshot().auto.len(), 1, "另存为不动自动保存原条目");
        assert_eq!(c.snapshot().saved.len(), 1);
        let r = c.add_copy(rec(SessionKind::Folder, "copy2", "d:/l", "d:/r", 12));
        assert_eq!(r.index, 1);
        assert_eq!(c.snapshot().saved.len(), 2);
        let _ = c.add_saved(rec(SessionKind::Folder, "saved", "d:/l", "d:/r", 13));
        assert_eq!(c.snapshot().auto.len(), 0, "add_saved 摘掉自动保存同身份");
    }

    #[test]
    fn add_auto_dedups_and_keeps_created_at() {
        let mut c = SessionCatalog::new();
        let r1 = c.add_auto(rec(SessionKind::Folder, "a", "d:/l", "d:/r", 10));
        let mut again = rec(SessionKind::Folder, "a2", "d:/L", "d:/R", 20);
        again.created_at = 30;
        let r2 = c.add_auto(again);
        assert_eq!(r1, r2);
        let snap = c.snapshot();
        assert_eq!(snap.auto.len(), 1);
        assert_eq!(snap.auto[0].name, "a2");
        assert_eq!(snap.auto[0].created_at, 10, "保留第一次进来的时间");
        assert_eq!(snap.auto[0].last_used_at, 20);
    }

    #[test]
    fn move_auto_to_saved_moves_and_removes_auto() {
        let mut c = SessionCatalog::new();
        let _ = c.add_auto(rec(SessionKind::Folder, "auto", "d:/l", "d:/r", 10));
        let r = c.move_auto_to_saved(0, "renamed".to_string()).unwrap();
        assert!(r.saved);
        let snap = c.snapshot();
        assert_eq!(snap.auto.len(), 0);
        assert_eq!(snap.saved.len(), 1);
        assert_eq!(snap.saved[0].name, "renamed");
        assert!(c.move_auto_to_saved(0, "x".to_string()).is_none());
    }

    #[test]
    fn remove_out_of_range_is_none_and_touch_updates_last_used() {
        let mut c = SessionCatalog::new();
        let _ = c.add_saved(rec(SessionKind::Text, "t", "a.txt", "b.txt", 10));
        assert!(c.remove_saved(99).is_none());
        assert!(c.remove_auto(99).is_none());
        assert!(c.touch_used(SessionKind::Text, "A.TXT", "b.txt", 99));
        let snap = c.snapshot();
        assert_eq!(snap.saved[0].last_used_at, 99);
        assert_eq!(snap.saved[0].created_at, 10);
        assert!(!c.touch_used(SessionKind::Text, "x", "y", 100));
    }

    #[test]
    fn toolbar_hidden_and_fill_missing_last_used() {
        let mut c = SessionCatalog::from_parts(
            vec![rec(SessionKind::Folder, "s", "d:/l", "d:/r", 0)],
            vec![],
        );
        assert_eq!(c.toolbar_hidden_of(SessionKind::Folder, "d:/l", "d:/r"), Some(false));
        assert!(c.set_toolbar_hidden(SessionKind::Folder, "d:/l", "d:/r", true));
        assert_eq!(c.toolbar_hidden_of(SessionKind::Folder, "d:/l", "d:/r"), Some(true));
        c.fill_missing_last_used();
        assert_eq!(c.snapshot().saved[0].last_used_at, 0);
        // created_at=0 也补 0（老记录回退口径）；改成非零时补上。
        let mut c2 = SessionCatalog::from_parts(
            vec![rec(SessionKind::Folder, "s", "d:/l", "d:/r", 0)],
            vec![],
        );
        let _ = c2;
        let mut c3 = SessionCatalog::new();
        let mut r = rec(SessionKind::Folder, "s", "d:/l", "d:/r", 7);
        r.last_used_at = 0;
        let _ = c3.add_auto(r);
        let fixed = c3.fill_missing_last_used();
        assert_eq!(fixed, 1);
        assert_eq!(c3.snapshot().auto[0].last_used_at, 7);
    }
}
