//! **文本比较页的六张表**——只建表，不含操作逻辑。
//!
//! **状态：未接入。** 现有 `TextShell` / `TextGeom` / `StepStack` 照旧跑；
//! 这里只把 2026-11-29 的设计落成可编译的骨架 + 不变式单测。
//! 接入顺序与"接入时删除哪个旧结构"另见设计说明。
//!
//! 为什么放 `pc-core`：表都是纯数据（无 gpui、无 File），可单测。
//!
//! **这张目录里只有五张**——另外两张已有实现，不再另造：
//! - **规则表** = [`crate::text_rules::TextRules`]；
//! - **块驻留表** = [`crate::window::RowWindow`]（2026-11-29 把它的 `lru` 并进了
//!   `blocks`，驻留集合只由键集表达；曾在这里建过一份 `ResidentTable`，因与
//!   `blocks` 的键重复描述同一件事，已删）。

mod dirty_rows;
mod row_table;
mod staging;
mod undo_log;
mod view_data;
mod view_scroll;

pub use dirty_rows::{CellAfter, DirtyRow, DirtyTable};
pub use row_table::{BlockMeta, Load, Row, RowTable, Seg};
pub use staging::{Staging, StagingRow};
pub use undo_log::{CellBefore, UndoLog, UndoRow};
pub use view_data::{cell_of, row_of, ViewCell, ViewData, ViewRow};
pub use view_scroll::{Anim, ScrollPos, ViewScroll};

/// 对齐表的一行被怎么改的。
///
/// 脏行表（`DirtyRow`）与撤销栈（`UndoRow`）共用它——两张表同键同形，
/// 撤销时按 `(group, align)` 一起销毁，才不会"脏行只涨不落"。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UndoOp {
    /// 这一行的内容变了（只影响本行）。
    Modify,
    /// 多出一条对齐行。
    Insert,
    /// 少了一条对齐行。
    Delete,
}
