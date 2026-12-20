//! **会话宿主**（SM-04）：被动容器——会话栈 + 文档宿主。
//!
//! 只做结构操作与只读访问：持 `SessionTable` 与 `Vec<(SessionId, CompareDoc)>`；
//! 不初始化页面、不清页面收尾、不碰全局槽、不写库、不发事件。
//! 页面清理（作业取消/弹窗/归档/剪贴板计数）由控制器在任务序列里经文档门面做。

use pc_core::command::{ModuleKind, SessionId};
use pc_core::session::{SessionChange, SessionEntry, SessionTable};

use crate::compare::CompareDoc;

pub(crate) struct SessionHost {
    sessions: SessionTable,
    docs: Vec<(SessionId, CompareDoc)>,
}

impl SessionHost {
    pub(crate) fn new(sessions: SessionTable) -> Self {
        Self {
            sessions,
            docs: Vec::new(),
        }
    }

    // ---------- 只读查询 ----------

    pub(crate) fn stack(&self) -> &[SessionEntry] {
        self.sessions.stack()
    }

    pub(crate) fn active(&self) -> SessionId {
        self.sessions.active()
    }

    pub(crate) fn active_module(&self) -> ModuleKind {
        self.sessions.active_module()
    }

    pub(crate) fn active_entry(&self) -> Option<SessionEntry> {
        self.sessions.active_entry()
    }

    pub(crate) fn at_home(&self) -> bool {
        self.sessions.at_home()
    }

    pub(crate) fn len(&self) -> usize {
        self.sessions.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    /// 文档表只读切片（界面查询/dump 用；不暴露可变访问）。
    pub(crate) fn docs(&self) -> &[(SessionId, CompareDoc)] {
        &self.docs
    }

    pub(crate) fn doc(&self, id: SessionId) -> Option<&CompareDoc> {
        self.docs
            .iter()
            .find(|(sid, _)| *sid == id)
            .map(|(_, d)| d)
    }

    pub(crate) fn doc_mut(&mut self, id: SessionId) -> Option<&mut CompareDoc> {
        self.docs
            .iter_mut()
            .find(|(sid, _)| *sid == id)
            .map(|(_, d)| d)
    }

    pub(crate) fn active_doc(&self) -> Option<&CompareDoc> {
        self.doc(self.active())
    }

    pub(crate) fn active_doc_mut(&mut self) -> Option<&mut CompareDoc> {
        let id = self.active();
        self.doc_mut(id)
    }

    /// 已开会话查重：类型 + 规范化路径（同 `pc-core::session_store::norm_path` 口径）。
    pub(crate) fn find_open(
        &self,
        kind: ModuleKind,
        left: &str,
        right: &str,
    ) -> Option<SessionId> {
        let norm = |p: &str| pc_core::session_store::norm_path(p);
        let (l, r) = (norm(left), norm(right));
        self.docs.iter().find_map(|(id, doc)| {
            (doc.kind() == kind
                && norm(&doc.path0()).eq_ignore_ascii_case(&l)
                && norm(&doc.path1()).eq_ignore_ascii_case(&r))
            .then_some(*id)
        })
    }

    // ---------- 结构变更（控制器调用的原子能力） ----------

    /// 入栈并激活一个新会话（只改栈，不建/不初始化文档）。
    pub(crate) fn push(&mut self, module: ModuleKind) -> (SessionId, Option<SessionChange>) {
        self.sessions.push(module)
    }

    pub(crate) fn insert_doc(&mut self, id: SessionId, doc: CompareDoc) {
        self.docs.push((id, doc));
    }

    /// 启动恢复：整体替换文档表（只由装配阶段调用）。
    pub(crate) fn replace_docs(&mut self, docs: Vec<(SessionId, CompareDoc)>) {
        self.docs = docs;
    }

    pub(crate) fn activate(&mut self, id: SessionId) -> bool {
        self.sessions.activate(id)
    }

    pub(crate) fn reorder(&mut self, from: usize, to: usize) -> bool {
        self.sessions.reorder(from, to)
    }

    fn remove_doc(&mut self, id: SessionId) -> Option<CompareDoc> {
        let pos = self.docs.iter().position(|(sid, _)| *sid == id)?;
        Some(self.docs.remove(pos).1)
    }

    /// 取出指定会话：从栈与文档表一并移除（结构变化），返回被取出的文档与登记变更。
    /// 页面清理不在这里做——控制器拿到文档后调文档门面 `session_teardown`。
    pub(crate) fn take(
        &mut self,
        id: SessionId,
    ) -> Option<(Option<CompareDoc>, SessionChange)> {
        let change = self.sessions.close(id)?;
        let doc = self.remove_doc(id);
        Some((doc, change))
    }

    /// 分离：从栈与文档表一并移出，返回条目/登记变更/文档（清理由控制器先调
    /// `prepare_detach` 再做，或分离前先取文档）。
    pub(crate) fn detach(
        &mut self,
        id: SessionId,
    ) -> Option<(SessionEntry, SessionChange, Option<CompareDoc>)> {
        let (entry, change) = self.sessions.detach(id)?;
        let doc = self.remove_doc(id);
        Some((entry, change, doc))
    }

    /// 全关时的栈内会话号清单（只读目的；结构变更仍逐条 `take`）。
    pub(crate) fn stack_ids(&self) -> Vec<SessionId> {
        self.sessions.stack().iter().map(|e| e.id).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compare::CompareDoc;

    fn doc(kind: ModuleKind) -> CompareDoc {
        CompareDoc::new(kind)
    }

    #[test]
    fn push_and_find_open_use_identity_and_docs() {
        let mut h = SessionHost::new(SessionTable::new());
        let (id, _) = h.push(ModuleKind::Folder);
        let mut d = doc(ModuleKind::Folder);
        d.set_paths_names("d:/A", "d:/B");
        h.insert_doc(id, d);
        assert_eq!(h.len(), 1);
        assert_eq!(h.active(), id);
        assert_eq!(h.find_open(ModuleKind::Folder, "D:/a", "D:/b"), Some(id));
        assert_eq!(h.find_open(ModuleKind::Text, "d:/a", "d:/b"), None);
        assert!(h.doc(id).is_some());
        assert!(h.active_doc().is_some());
    }

    #[test]
    fn activate_and_reorder_do_not_cross_talk() {
        let mut h = SessionHost::new(SessionTable::new());
        let (a, _) = h.push(ModuleKind::Folder);
        h.insert_doc(a, doc(ModuleKind::Folder));
        let (b, _) = h.push(ModuleKind::Folder);
        h.insert_doc(b, doc(ModuleKind::Folder));
        assert_eq!(h.active(), b);
        assert_eq!(h.stack()[0].id, a);
        assert!(h.activate(a));
        assert_eq!(h.active(), a);
        assert_eq!(h.stack()[0].id, a, "激活不改栈顺序");
        assert!(h.reorder(0, 1));
        assert_eq!(h.stack()[0].id, b, "拖排改显示顺序");
        assert_eq!(h.active(), a, "拖排不改 active");
    }

    #[test]
    fn take_removes_doc_and_adjusts_active() {
        let mut h = SessionHost::new(SessionTable::new());
        let (a, _) = h.push(ModuleKind::Folder);
        h.insert_doc(a, doc(ModuleKind::Folder));
        let (b, _) = h.push(ModuleKind::Folder);
        h.insert_doc(b, doc(ModuleKind::Folder));
        let (doc_opt, change) = h.take(b).expect("take active");
        assert!(doc_opt.is_some());
        assert!(matches!(change, SessionChange::Forgotten { id } if id == b));
        assert_eq!(h.len(), 1);
        assert_eq!(h.active(), a);
        assert!(h.doc(b).is_none());
        let (doc_a, _) = h.take(a).expect("take last");
        assert!(doc_a.is_some());
        assert!(h.at_home());
        assert!(h.take(a).is_none(), "重复取安全返回 None");
    }

    #[test]
    fn detach_removes_both_and_returns_doc() {
        let mut h = SessionHost::new(SessionTable::new());
        let (a, _) = h.push(ModuleKind::Text);
        h.insert_doc(a, doc(ModuleKind::Text));
        let (entry, change, doc_opt) = h.detach(a).expect("detach");
        assert_eq!(entry.id, a);
        assert!(matches!(change, SessionChange::Forgotten { id } if id == a));
        assert!(doc_opt.is_some());
        assert!(h.is_empty());
        assert!(h.doc(a).is_none());
    }
}
