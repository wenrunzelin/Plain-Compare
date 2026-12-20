//! **脏行表**：存"编辑**后**"的行——它是撤销栈的镜像。
//!
//! **未接入**：接入时替换 `Store::Dirty` 那套临时区。
//!
//! 为什么必须单独成表：**视图在超大文件时只保留窗口，必须丢**。
//! 编辑结果若只活在视图里，滚走就没了；这张表与视图无关，不随窗口丢弃。
//! 它与撤销栈同键同形：撤销时弹一条 `UndoRow`，同组销毁一条 `DirtyRow`，
//! 两表同增同减（否则脏行只涨不落，保存会写出已撤掉的内容）。

use super::UndoOp;

/// 这一侧编辑后的内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CellAfter {
    /// 这一侧没变：不存内容，只标记。
    Unchanged,
    /// 这一侧变了：存编辑后的内容。
    After(String),
}

/// 一条：哪一次操作（`group`）、改的是哪一条对齐行（`align`）、怎么改的（`op`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirtyRow {
    pub group: u32,
    pub align: usize,
    pub op: UndoOp,
    pub left: CellAfter,
    pub right: CellAfter,
}

impl DirtyRow {
    pub fn new(group: u32, align: usize, op: UndoOp) -> Self {
        Self {
            group,
            align,
            op,
            left: CellAfter::Unchanged,
            right: CellAfter::Unchanged,
        }
    }

    /// 键：撤销时按它找同组记录。
    pub fn key(&self) -> (u32, usize, UndoOp) {
        (self.group, self.align, self.op)
    }
}

/// 脏行表。**每会话一张**（左右由行内 `left`/`right` 分，不是两张）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DirtyTable {
    pub rows: Vec<DirtyRow>,
}

impl DirtyTable {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// 某一组的所有记录（撤销时按它一起销毁）。
    pub fn of_group(&self, group: u32) -> impl Iterator<Item = &DirtyRow> {
        self.rows.iter().filter(move |r| r.group == group)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_side_carries_no_content() {
        let r = DirtyRow {
            group: 1,
            align: 7,
            op: UndoOp::Modify,
            left: CellAfter::After("新".into()),
            right: CellAfter::Unchanged,
        };
        assert_eq!(r.left, CellAfter::After("新".to_string()));
        assert_eq!(r.right, CellAfter::Unchanged, "没变的那侧不存内容");
    }

    #[test]
    fn group_lookup_finds_only_its_own_rows() {
        let mut t = DirtyTable::default();
        t.rows.push(DirtyRow::new(3, 1, UndoOp::Insert));
        t.rows.push(DirtyRow::new(3, 2, UndoOp::Insert));
        t.rows.push(DirtyRow::new(4, 9, UndoOp::Modify));
        assert_eq!(t.of_group(3).count(), 2);
        assert_eq!(t.of_group(4).count(), 1);
        assert_eq!(t.of_group(5).count(), 0);
    }
}
