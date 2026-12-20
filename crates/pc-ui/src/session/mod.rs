//! **会话管理域**（四域迁移，2026-12-16）：会话入口/主页、标签栏、会话树、会话编辑窗、
//! 会话打开/激活/保存收尾的壳层流程。

pub(crate) mod catalog;
pub(crate) mod chrome;
pub(crate) mod controller;
pub(crate) mod ops;
pub(crate) mod host;
pub(crate) mod home;
pub(crate) mod session_shell;
pub(crate) mod session_tree;
pub(crate) mod tabs;

use pc_core::SessionRecord;

/// 一条记录在会话库里的引用（哪份列表、下标）；不复制记录（域共享纯数据）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RecordRef {
    pub saved: bool,
    pub index: usize,
}

/// 会话库的不可变快照（视图/操作/控制器只读它，不拿库本体）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CatalogSnapshot {
    pub saved: Vec<SessionRecord>,
    pub auto: Vec<SessionRecord>,
    pub rev: u64,
}

impl CatalogSnapshot {
    pub(crate) fn saved_count(&self) -> usize {
        self.saved.len()
    }
    pub(crate) fn auto_count(&self) -> usize {
        self.auto.len()
    }
    pub(crate) fn record_at(&self, r: RecordRef) -> Option<&SessionRecord> {
        if r.saved {
            self.saved.get(r.index)
        } else {
            self.auto.get(r.index)
        }
    }
}
