//! **会话操作**（SM-05）：会话定义写操作的纯校验/构建内核 + 编辑窗适配。
//!
//! 这里只产结果数据（`SessionWrite` / `CommitReject` / `SessionIntent`），不碰库/宿主/Shell。
//! 编辑窗在本目录 `editor/`；窗口提交只发一次 `SessionIntent::CommitEditor` 最终意图。

mod editor;

pub(crate) use editor::{title_for, SessionEditWindow};

use pc_core::session_store::{copy_name, same_session};
use pc_core::{ModuleKind, SessionKind, SessionRecord, SessionRules};

use crate::compare::{kind2kind, sanitize_name, SessionDraft};
use crate::session::{CatalogSnapshot, RecordRef};

/// 这个编辑窗在干什么（新建 / 编辑已有 / 另存为）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditTarget {
    New,
    Existing(bool, usize),
    SaveAs,
}

/// 开窗时带进来的东西：一条会话的完整内容（含它自己的规则）。
#[derive(Debug, Clone)]
pub(crate) struct Prefill {
    pub name: String,
    pub left: String,
    pub right: String,
    pub description: String,
    pub rules: SessionRules,
    pub target: EditTarget,
}

/// 页面动作 → 控制器的意图（唯一异步边界是编辑窗用户提交/取消这一次最终意图）。
#[derive(Debug, Clone)]
pub(crate) enum SessionIntent {
    /// 编辑窗点了「打开 / 保存 / 保存并打开」。
    CommitEditor {
        target: EditTarget,
        draft: SessionDraft,
        save_to_user: bool,
        open: bool,
    },
    /// 编辑窗取消/关窗（无写入）。
    CancelEditor,
    /// 树：点中一行（只改光标）。
    SelectTreeRow(usize),
    /// 树：键盘上下移动光标（`delta` 带方向，越界夹住）。
    MoveTreeCursor { delta: i32, rows_len: usize },
    /// 树：折叠/展开一个节点（按稳定 id）。
    ToggleTreeNode(&'static str),
    /// 树：把节点设为指定展开态（键盘左/右）。
    SetTreeCollapsed { id: &'static str, collapsed: bool },
    /// 树：在某行上开右键菜单（同时选中该行）。
    OpenTreeMenu(usize),
    /// 树：收起右键菜单。
    CloseTreeMenu,
    /// 树菜单：删除一条历史记录。
    DeleteEntry(RecordRef),
    /// 树菜单：自动保存条目转用户保存（沿用名字）。
    MoveAutoToSaved { index: usize, name: String },
}

/// 要打开的会话（只描述事实；打开动作由控制器走运行入口）。
#[derive(Debug, Clone)]
pub(crate) struct OpenRequest {
    pub kind: ModuleKind,
    pub left: String,
    pub right: String,
    pub rules: SessionRules,
}

/// 一条记录级写动作（控制器按序调会话库对应能力）。
#[derive(Debug, Clone)]
pub(crate) enum CatalogWrite {
    UpdateSaved { index: usize, rec: SessionRecord },
    AddSaved(SessionRecord),
    AddCopy(SessionRecord),
    AddAuto(SessionRecord),
    RemoveSaved(usize),
    RemoveAuto(usize),
    DropAutoOf {
        kind: SessionKind,
        left: String,
        right: String,
    },
    MoveAutoToSaved { index: usize, name: String },
}

/// 操作模块一次返回的结果：写动作序列 + 可选打开请求。
#[derive(Debug, Clone, Default)]
pub(crate) struct SessionWrite {
    pub writes: Vec<CatalogWrite>,
    pub open: Option<OpenRequest>,
}

/// 校验拒绝（窗口留原地提示；不产生写入）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CommitReject {
    pub key: &'static str,
}

pub(crate) const ERR_LEFT: &str = "cmp.err.left";
pub(crate) const ERR_RIGHT: &str = "cmp.err.right";
pub(crate) const ERR_PATHS: &str = "cmp.err.paths";
pub(crate) const ERR_NUMBER: &str = "cmp.err.number";
pub(crate) const ERR_NAME: &str = "cmp.err.name";

/// 保存当前会话/另存为一份所需的元数据（控制器从活动文档 `save_meta()` 取）。
#[derive(Debug, Clone)]
pub(crate) struct SaveMeta {
    pub kind: ModuleKind,
    pub left: String,
    pub right: String,
    pub rules: SessionRules,
    pub toolbar_hidden: bool,
}

/// 会话操作模块（纯函数，无 gpui/无库/无 Shell）。
pub(crate) struct SessionOps;

impl SessionOps {
    /// 编辑窗提交：校验草稿并构建记录/写动作（四目标 × 三按钮口径与现状一致）。
    ///
    /// - `New`：「打开」只打开不落库；「保存 / 保存并打开」进用户保存（保存后自动侧同身份由库摘掉）。
    /// - `SaveAs`：只有「保存 / 保存并打开」新增副本（撞名递增）；「打开」只打开不落库。
    /// - `Existing`：更新已有（自动转用户保存 / 重算身份）；打开与否沿用既有行为。
    pub(crate) fn build_commit(
        target: EditTarget,
        draft: &SessionDraft,
        save_to_user: bool,
        open: bool,
        snap: &CatalogSnapshot,
        toolbar_hidden: bool,
        now: i64,
    ) -> Result<SessionWrite, CommitReject> {
        let left = draft.left.trim();
        let right = draft.right.trim();
        if left.is_empty() {
            return Err(CommitReject { key: ERR_LEFT });
        }
        if right.is_empty() {
            return Err(CommitReject { key: ERR_RIGHT });
        }
        let left = draft.left.clone();
        let right = draft.right.clone();
        let open_request = |rules: SessionRules| OpenRequest {
            kind: draft.kind,
            left: left.clone(),
            right: right.clone(),
            rules,
        };
        match target {
            EditTarget::New => {
                if !save_to_user {
                    return Ok(SessionWrite {
                        writes: Vec::new(),
                        open: open.then(|| open_request(draft.rules.clone())),
                    });
                }
                let rec = SessionRecord {
                    kind: kind2kind(draft.kind),
                    name: sanitize_name(&draft.name, &left, &right),
                    left: left.clone(),
                    right: right.clone(),
                    description: draft.description.clone(),
                    created_at: now,
                    last_used_at: now,
                    rules: draft.rules.clone(),
                    toolbar_hidden,
                };
                Ok(SessionWrite {
                    writes: vec![CatalogWrite::AddSaved(rec)],
                    open: open.then(|| open_request(draft.rules.clone())),
                })
            }
            EditTarget::SaveAs => {
                if !save_to_user {
                    return Ok(SessionWrite {
                        writes: Vec::new(),
                        open: open.then(|| open_request(draft.rules.clone())),
                    });
                }
                let base = sanitize_name(&draft.name, &left, &right);
                let mut name = base;
                while snap.saved.iter().any(|r| r.name == name) {
                    name = copy_name(&name);
                }
                let rec = SessionRecord {
                    kind: kind2kind(draft.kind),
                    name,
                    left: left.clone(),
                    right: right.clone(),
                    description: draft.description.clone(),
                    created_at: now,
                    last_used_at: now,
                    rules: draft.rules.clone(),
                    toolbar_hidden,
                };
                Ok(SessionWrite {
                    writes: vec![CatalogWrite::AddCopy(rec)],
                    open: None,
                })
            }
            EditTarget::Existing(saved, index) => {
                let old = snap
                    .record_at(RecordRef { saved, index })
                    .cloned()
                    .ok_or(CommitReject { key: ERR_PATHS })?;
                let same_paths = same_session(&old, old.kind, &left, &right);
                let trimmed = draft.name.trim();
                let name = if trimmed.is_empty() {
                    if same_paths {
                        old.name.clone()
                    } else {
                        sanitize_name("", &left, &right)
                    }
                } else {
                    sanitize_name(trimmed, &left, &right)
                };
                let rec = SessionRecord {
                    kind: old.kind,
                    name,
                    left: left.clone(),
                    right: right.clone(),
                    description: draft.description.clone(),
                    created_at: old.created_at,
                    last_used_at: old.last_used(),
                    rules: draft.rules.clone(),
                    toolbar_hidden: old.toolbar_hidden,
                };
                let mut writes = Vec::new();
                match (saved, save_to_user) {
                    (true, _) => {
                        writes.push(CatalogWrite::UpdateSaved { index, rec });
                    }
                    (false, true) => {
                        writes.push(CatalogWrite::RemoveAuto(index));
                        writes.push(CatalogWrite::DropAutoOf {
                            kind: old.kind,
                            left: left.clone(),
                            right: right.clone(),
                        });
                        match snap.saved.iter().position(|r| {
                            same_session(r, old.kind, &left, &right)
                        }) {
                            Some(i) => writes.push(CatalogWrite::UpdateSaved { index: i, rec }),
                            None => writes.push(CatalogWrite::AddSaved(rec)),
                        }
                    }
                    (false, false) => {
                        writes.push(CatalogWrite::RemoveAuto(index));
                        writes.push(CatalogWrite::AddAuto(rec));
                    }
                }
                Ok(SessionWrite {
                    writes,
                    open: None,
                })
            }
        }
    }

    /// 标签/菜单「保存当前会话 / 另存为一份」：构建写动作（普通保存原位更新，另存为新增）。
    pub(crate) fn build_save_active(
        meta: &SaveMeta,
        as_copy: bool,
        snap: &CatalogSnapshot,
        now: i64,
    ) -> SessionWrite {
        let base = sanitize_name("", &meta.left, &meta.right);
        let name = if as_copy { copy_name(&base) } else { base };
        let rec = SessionRecord {
            kind: kind2kind(meta.kind),
            name,
            left: meta.left.clone(),
            right: meta.right.clone(),
            description: String::new(),
            created_at: now,
            last_used_at: now,
            rules: meta.rules.clone(),
            toolbar_hidden: meta.toolbar_hidden,
        };
        let mut writes = Vec::new();
        if as_copy {
            writes.push(CatalogWrite::AddCopy(rec));
        } else if let Some(index) = snap
            .saved
            .iter()
            .position(|r| same_session(r, rec.kind, &meta.left, &meta.right))
        {
            writes.push(CatalogWrite::UpdateSaved { index, rec });
        } else {
            writes.push(CatalogWrite::AddSaved(rec));
        }
        SessionWrite {
            writes,
            open: None,
        }
    }

    /// 删除一条历史记录。
    pub(crate) fn build_delete_record(r: RecordRef) -> SessionWrite {
        let w = if r.saved {
            CatalogWrite::RemoveSaved(r.index)
        } else {
            CatalogWrite::RemoveAuto(r.index)
        };
        SessionWrite {
            writes: vec![w],
            open: None,
        }
    }

    /// 自动保存条目转用户保存（沿用当前名字）。
    pub(crate) fn build_move_auto_to_saved(index: usize, name: String) -> SessionWrite {
        SessionWrite {
            writes: vec![CatalogWrite::MoveAutoToSaved { index, name }],
            open: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(kind: SessionKind, name: &str, left: &str, right: &str, created: i64, used: i64, hidden: bool) -> SessionRecord {
        SessionRecord {
            kind,
            name: name.to_string(),
            left: left.to_string(),
            right: right.to_string(),
            description: String::new(),
            created_at: created,
            last_used_at: used,
            rules: SessionRules::default(),
            toolbar_hidden: hidden,
        }
    }

    fn snap(saved: Vec<SessionRecord>, auto: Vec<SessionRecord>) -> CatalogSnapshot {
        CatalogSnapshot { saved, auto, rev: 0 }
    }

    fn draft(kind: ModuleKind, name: &str, left: &str, right: &str) -> SessionDraft {
        SessionDraft {
            kind,
            name: name.to_string(),
            left: left.to_string(),
            right: right.to_string(),
            description: "d".to_string(),
            rules: SessionRules::default(),
        }
    }

    fn no_snap() -> CatalogSnapshot {
        snap(Vec::new(), Vec::new())
    }

    #[test]
    fn new_target_three_buttons() {
        let d = draft(ModuleKind::Folder, "MyName", "d:/l", "d:/r");
        // 打开：不落库只打开
        let w = SessionOps::build_commit(EditTarget::New, &d, false, true, &no_snap(), false, 9).unwrap();
        assert!(w.writes.is_empty());
        assert!(w.open.is_some());
        // 保存：落用户保存不打开
        let w = SessionOps::build_commit(EditTarget::New, &d, true, false, &no_snap(), true, 9).unwrap();
        assert!(matches!(&w.writes[0], CatalogWrite::AddSaved(r) if r.name == "MyName" && r.toolbar_hidden && r.kind == SessionKind::Folder));
        assert!(w.open.is_none());
        // 保存并打开：两者都有
        let w = SessionOps::build_commit(EditTarget::New, &d, true, true, &no_snap(), false, 9).unwrap();
        assert_eq!(w.writes.len(), 1);
        assert!(w.open.is_some());
    }

    #[test]
    fn save_as_target_three_buttons_and_collision() {
        let d = draft(ModuleKind::Text, "Dup", "a.txt", "b.txt");
        let s = snap(vec![rec(SessionKind::Text, "Dup", "a.txt", "b.txt", 1, 1, false)], vec![]);
        // 打开：不落库
        let w = SessionOps::build_commit(EditTarget::SaveAs, &d, false, true, &s, false, 9).unwrap();
        assert!(w.writes.is_empty() && w.open.is_some());
        // 保存：新增副本，撞名加序号，不打开
        let w = SessionOps::build_commit(EditTarget::SaveAs, &d, true, true, &s, false, 9).unwrap();
        match &w.writes[0] {
            CatalogWrite::AddCopy(r) => assert_eq!(r.name, copy_name("Dup")),
            _ => panic!("expected AddCopy"),
        }
        assert!(w.open.is_none());
        // 打开 all false? 保存并打开（save_to_user=true, open=true）仍按另存为不打开（既有口径）
        let w = SessionOps::build_commit(EditTarget::SaveAs, &d, true, true, &no_snap(), false, 9).unwrap();
        assert_eq!(w.writes.len(), 1);
        assert!(w.open.is_none());
    }

    #[test]
    fn existing_saved_updates_in_place_and_preserves_meta() {
        let old = rec(SessionKind::Folder, "Old", "d:/l", "d:/r", 100, 110, true);
        let s = snap(vec![old], vec![]);
        let d = draft(ModuleKind::Folder, "", "d:/l", "d:/r");
        let w = SessionOps::build_commit(EditTarget::Existing(true, 0), &d, false, true, &s, false, 9).unwrap();
        match &w.writes[0] {
            CatalogWrite::UpdateSaved { index, rec } => {
                assert_eq!(*index, 0);
                assert_eq!(rec.name, "Old", "空名且路径未改沿用原名");
                assert_eq!(rec.created_at, 100);
                assert_eq!(rec.last_used_at, 110);
                assert!(rec.toolbar_hidden, "编辑不改视图状态");
                assert_eq!(rec.left, "d:/l");
            }
            _ => panic!("expected UpdateSaved"),
        }
        assert!(w.open.is_none());
    }

    #[test]
    fn existing_auto_paths() {
        let old = rec(SessionKind::Folder, "Old", "d:/l", "d:/r", 100, 110, false);
        let s = snap(vec![], vec![old]);
        let d = draft(ModuleKind::Folder, "NewName", "d:/l2", "d:/r2");
        // 自动 + 保存：摘自动、摘同身份自动、进用户保存
        let w = SessionOps::build_commit(EditTarget::Existing(false, 0), &d, true, true, &s, false, 9).unwrap();
        assert!(matches!(w.writes[0], CatalogWrite::RemoveAuto(0)));
        assert!(matches!(w.writes[1], CatalogWrite::DropAutoOf { .. }));
        assert!(matches!(w.writes[2], CatalogWrite::AddSaved(_)));
        // 自动 + 仅打开（save_to_user=false）：重算身份仍留自动
        let w = SessionOps::build_commit(EditTarget::Existing(false, 0), &d, false, false, &s, false, 9).unwrap();
        assert!(matches!(w.writes[0], CatalogWrite::RemoveAuto(0)));
        assert!(matches!(w.writes[1], CatalogWrite::AddAuto(_)));
    }

    #[test]
    fn invalid_draft_is_rejected() {
        let d = draft(ModuleKind::Folder, "x", "", "d:/r");
        assert_eq!(
            SessionOps::build_commit(EditTarget::New, &d, true, true, &no_snap(), false, 1).unwrap_err().key,
            ERR_LEFT
        );
        let d = draft(ModuleKind::Folder, "x", "d:/l", "  ");
        assert_eq!(
            SessionOps::build_commit(EditTarget::New, &d, true, true, &no_snap(), false, 1).unwrap_err().key,
            ERR_RIGHT
        );
        let d = draft(ModuleKind::Folder, "x", "d:/l", "d:/r");
        assert_eq!(
            SessionOps::build_commit(EditTarget::Existing(true, 5), &d, true, true, &no_snap(), false, 1)
                .unwrap_err()
                .key,
            ERR_PATHS
        );
    }

}
