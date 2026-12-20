//! **文本比较页域**（四域迁移，2026-12-16）：文本纯逻辑——切行/行表、对齐与差异、
//! 块读接续与毛刺、行窗口/块表/游标/索引、地址/行尾/预算、改动登记/撤销/扫描、
//! 呈现接缝与文本规则（`text_rules`、`align` 等保持旧子模块路径）。

pub mod addr;
pub mod align;
pub mod chunk_source;
/// **层间数据契约**（草案，未接线）：两侧只 import 这里，不 import 对方。
pub mod contract;
/// **页级控制器**（草稿，未接线）：登记服务、协调写命令、广播版本与事件。
// 旧 `controller`（trait 三件套）已退役：控制器搬到 `pc-platform::session`（2026-12-15，D1）。
/// **保存的执行形状**（文件模块内部功能块，纯逻辑）：计划 → 按顺序的流块。
pub mod saver;
/// **写回流块的纯执行**（文件模块内部功能块）：`Stream` → 目标字节。
pub mod stream;
/// **文件事实的构造**（文件模块内部功能块）：行表 + 元信息 → `FileFacts`。
pub mod file;
pub mod chunk;
/// 文本比较页的六张表（只建表，未接入；见 2026-11-29 的设计文档）。
pub mod model;
pub mod counts;
pub mod lines;
pub mod store;

pub use align::{
    align, align_slice, align_slice_with, AlignMode, AlignOptions, AlignStats, Anchor, CellSide,
    InlineMode, RowAddr, RowKind, SideRef, Store, AlignRow, AlignGrid, InlineOpts, Span,
    judge_pair, recompare, recompare_slice, recompute_stats, Reconciled, RowView, DEFAULT_WINDOW,
};
pub use chunk::{carry_len, TailKind};
pub use counts::{file_rows_of, Counts, RowCounts};

pub use lines::{Eol, Line, Lines};

// ---- 四域迁移（2026-12-16）：文本编辑/分块扫描/呈现接缝与规则 ----
pub mod blocktable;
pub mod cursor;
pub mod index;
pub mod present;
pub mod revise;
pub mod scan;
pub mod text_rules;
pub mod undo;
pub mod address;
pub mod budget;
pub mod eol;
pub mod fringe;
pub mod gap;
pub mod window;
