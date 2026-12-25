//! **文件夹比较页域**（四域迁移，2026-12-16）：文件夹目录比较（entry/judge/pair/scan/tree/
//! verify_cache）、精确比较判定、过滤规则、同步类/对齐类命令、文件操作地基（路径/备份/复制/回收）。

pub mod align_ops;
pub mod compare;
pub mod exact;
pub mod file_undo;
pub mod filter;
pub mod fileops;
pub mod sync_ops;
