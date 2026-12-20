//! **撤销栈**：行级操作日志，记"编辑**前**"——脏行表的镜像。
//!
//! **未接入**：接入时替换 `pc_core::undo::StepStack<TextStep>` 与
//! `edit_core::snapshot()`（整表 clone、每个写入口一次）。
//!
//! 模型：**一行为一个撤销项，一个撤销只退回一行**。一次用户操作涉及多行时拆成多行记录，
//! `group` 相同；一次撤销 = 回退一个组，组内**按记录逆序**。
//!
//! 只存 `align` 下标就够，因为撤销是严格 LIFO：撤销第 N 条时，第 N+1…条已撤完，
//! 剩下的记录下标都小于它，删/插不会让它们漂。

use super::UndoOp;

/// 这一侧编辑前的内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CellBefore {
    /// 这一侧没变：不存内容，只标记。
    Unchanged,
    /// 这一侧变了：存改前的内容。
    Before(String),
}

/// 撤销栈的一条。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoRow {
    pub group: u32,
    pub align: usize,
    pub op: UndoOp,
    pub left: CellBefore,
    pub right: CellBefore,
}

impl UndoRow {
    pub fn new(group: u32, align: usize, op: UndoOp) -> Self {
        Self {
            group,
            align,
            op,
            left: CellBefore::Unchanged,
            right: CellBefore::Unchanged,
        }
    }

    /// 与 `DirtyRow::key` 同形——两表的镜像关系靠它成立。
    pub fn key(&self) -> (u32, usize, UndoOp) {
        (self.group, self.align, self.op)
    }
}

/// 撤销栈。**每会话一张**。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UndoLog {
    /// 尾 = 最新。
    pub rows: Vec<UndoRow>,
}

impl UndoLog {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// 栈尾那一组（撤销时从它开始）。
    pub fn last_group(&self) -> Option<u32> {
        self.rows.last().map(|r| r.group)
    }

    /// 某一组的所有记录（按记录顺序；撤销时要**逆序**消费）。
    pub fn of_group(&self, group: u32) -> impl Iterator<Item = &UndoRow> {
        self.rows.iter().filter(move |r| r.group == group)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_row_is_one_undo_item() {
        let mut log = UndoLog::default();
        log.rows.push(UndoRow::new(1, 7, UndoOp::Modify));
        assert_eq!(log.rows.len(), 1);

        // 一次用户操作涉及 3 行：拆成 3 条、同组。
        for align in [8, 9] {
            log.rows.push(UndoRow::new(1, align, UndoOp::Modify));
        }
        assert_eq!(log.of_group(1).count(), 3);
        assert_eq!(log.last_group(), Some(1));
    }

    #[test]
    fn unchanged_side_carries_no_content() {
        let r = UndoRow {
            group: 2,
            align: 3,
            op: UndoOp::Modify,
            left: CellBefore::Unchanged,
            right: CellBefore::Before("旧".into()),
        };
        assert_eq!(r.left, CellBefore::Unchanged);
        assert_eq!(r.right, CellBefore::Before("旧".to_string()));
    }

    /// LIFO 保证：撤销一条"在 align=7 插入"后，剩下的记录下标都小于 7，不会漂。
    #[test]
    fn lifo_keeps_remaining_indices_valid() {
        let mut log = UndoLog::default();
        log.rows.push(UndoRow::new(1, 3, UndoOp::Modify)); // 先
        log.rows.push(UndoRow::new(2, 7, UndoOp::Insert)); // 后
        log.rows.push(UndoRow::new(3, 9, UndoOp::Modify)); // 最后

        // 撤销最后一组（3），再撤销 2 的插入（删掉第 7 条）：
        // 此时剩下的记录是 align=3，小于 7，不受"删第 7 条"的影响。
        assert_eq!(log.rows.pop().unwrap().group, 3);
        assert_eq!(log.rows.pop().unwrap().group, 2);
        let remaining: Vec<_> = log.rows.iter().map(|r| r.align).collect();
        assert_eq!(remaining, vec![3]);
        assert!(remaining.iter().all(|&a| a < 7));
    }
}
