//! 文件操作地基（02-§8.2）。
//!
//! **这里只放"不含业务判据"的东西**：路径换算、条目属性、覆盖前备份与还原、
//! 单文件安全复制的六步流程。四条铁律里与本模块有关的两条：
//!
//! - 地基**不认识**任何具体操作——本目录里不出现"该不该覆盖""要不要跳过"；
//! - 驱动单向依赖地基，驱动之间零引用（同步类与对齐类各留一份判据）。
//!
//! 谁在用：`sync_ops`（同步类）与 `align_ops`（对齐类）**各自**依赖本目录，
//! 彼此一个字都不引用。`copy::safe_copy_file` 是两边共用的**机制**（它只管
//! "决定了要写之后怎么保证原目标不丢"），判据仍各在各的驱动里。

mod backup;
mod copy;
mod paths;
mod report;
mod types;

#[cfg(test)]
mod testfs;

pub use backup::{backup_path_for, make_backup, try_restore_backup, BACKUP_MARK};
pub use copy::{parent_dir_of, safe_copy_file, safe_copy_file_with_backup, CopyOutcome};
pub use paths::{dir_prefix_of, join_rel, name_of, parent_rel, path_covers};
pub use report::{
    note_missing_ancestors, CopyProgress, CreatedDir, CreatedFile, Failure, FailureKind, MovedItem,
    RowRef,
};
pub use types::{
    CopyError, EntryAttr, OpFs, RecycleOutcome, RecycleReason, RecycleReceipt,
};
#[cfg(test)]
pub(crate) use testfs::*;
