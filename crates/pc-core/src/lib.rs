//! pc-core · 判定层
//!
//! 比较、排序、会话、配置模型、错误码。三条红线：
//!
//! 1. **不碰框架**：依赖表里没有 gpui，也永远不会有（G-4 由依赖表强制，越界即编译失败）。
//! 2. **不碰 Win32**：系统能力由 `pc-platform` 提供，这里只吃抽象。
//! 3. **不拼用户句子**：错误一律返回 `ErrCode` + 参数，句子由 `pc-ui` 渲染。
//!    理由不是"为了好看"——错误码是文案层与诊断层的共同基础，定一次两处受益。
//!
//! 判定逻辑关进这里，是为了能用纯数据单测覆盖，不必启窗口。

#![forbid(unsafe_code)]

// ---- 四域目录（2026-12-16 迁移；2026-12-20 基座域 foundation 正名）----
mod app;
mod foundation;
mod folder;
pub mod session;
pub mod text;

// 旧根路径重导出（保持 `pc_core::模块` 公开路径不变）。
pub use app::{command, config, config_service, intent, option_spec, state};
pub use foundation::{
    a11y, bytes, cancel, dragdrop, dump, error, icon, integration, keybinding, lang, log_reg,
    msg, prompt, theme, units,
};
pub use folder::{align_ops, compare, exact, file_undo, fileops, filter, sync_ops};
pub use session::{handoff, log_archive, oplog, session_rules, session_store};
pub use text::{
    address, blocktable, budget, cursor, eol, fringe, gap, index, present, revise, scan, text_rules,
    undo, window,
};

pub use a11y::{AccessNode, AccessRole, AccessState, AccessTree};
pub use cancel::{CancelToken, DEFAULT_BATCH, TaskOutcome, TaskStatus};
pub use command::{BindingError, CommandId, ModuleKind, SessionId};
pub use exact::{
    any_different, digest_same, mark_unrun_cancelled, queue, BinaryDiff, ExactMethod, ExactOutcome,
    ExactVerdict, FileDigest, HashKind, METHOD_COUNT,
};
pub use compare::name_key_cmp;
pub use compare::{
    judge_rows, level_registry, ContentHash, FileCompare, HashOutcome, JudgeInput, JudgeLevel,
    JudgeOptions, LevelRegistry, LevelSpec, Resolution, RowStatus, SamplingRule, ScanLevel,
    Verdict,
};
pub use compare::{pair_rows, PairRow, PairStats, RowKind};
pub use compare::{
    count_totals, count_totals_cancellable, scan_dir, ScanOptions, ScanOutcome, TreeTotals,
};
pub use compare::{key_of, CacheEntry, VerifyCache};
pub use compare::{
    build_file_pair_tree, build_tree, build_tree_controlled, count_tree, flatten, flatten_into,
    apply_special_marks, apply_verdict, apply_verdicts, find_row, mark_special_pair, pair_mtimes, refresh_tree,
    verify_pass, VerifyControl, VerifyStats,
    Counts, Expanded, FlatRow, LiveRow, Node, Relation, RowId, ScanProgressState, SideDisp, TreeControl,
    TreeOptions, SpecialMarks,
    collect_by_name, collect_differences, find_node, TreeOutcome, TreeProgress, TreeShape, TreeStats, ViewFilter,
    // P7a 算法选择：口径在 core（纯函数、可单测），界面只负责套用与重投影。
    select_algorithmic, SelectItem, SelectMode, SelectOutcome,
    // T-08：纯函数全树审计 + PC_STRICT 开关（仅快照变化点调用）。
    audit_tree, audit_tree_strict, strict_tree_enabled_from, strict_tree_on, AuditIssue,
    refresh_scoped, ScopedOutcome,
};
pub use config::{ConfigError, ParsedConfig, Settings, ThemeEntry};
pub use config_service::{ConfigNote, ConfigService};
pub use dragdrop::{DropRecord, DropTargetSpec, DropTargets, PayloadKind};
pub use dump::DumpState;
pub use error::{AppError, DiagEvent, ErrCode, IoCause, IoKind, Level};
pub use fileops::{backup_path_for, dir_prefix_of, join_rel, make_backup, name_of, parent_rel,
    path_covers, try_restore_backup, CopyError, CopyOutcome, CopyProgress, EntryAttr, Failure,
    FailureKind, OpFs, RecycleOutcome, RecycleReason, RowRef, BACKUP_MARK};
pub use filter::{should_include, EntryFacts};
pub use handoff::Handoff;
pub use icon::{Icon, IconScale};
pub use integration::{ClipFormat, ClipboardSnapshot, EntryMeta, FileSystem, RawEntry};
pub use intent::{Args, INTENTS, Intent};
pub use lang::{LangPack, LoadReport};
pub use log_reg::{
    Actor, EmitOutcome, LogCounters, LogEvent, LogPort, LogRegistry, LogSource, RegistrationView,
};
pub use option_spec::{OptionSpec, ValueKind};
pub use prompt::{PromptButton, PromptKind, PromptRequest, PromptResult};
pub use msg::Msg;
pub use session::{SessionChange, SessionTable};
pub use session_rules::{SessionRules, AUTO_REFRESH_CHOICES};
pub use session_store::{SessionKind, SessionRecord, SessionStore};
pub use text_rules::{Encoding, Inline, TextAlign, TextRules};
pub use state::{Rect, StateDoc, StateRepair, ViewState, WindowState};
pub use file_undo::{
    execute_undo, plan_undo, UndoAction, UndoBlock, UndoPlan, UndoRecord, UndoReport,
};
pub use align_ops::{
    Clip, DeleteMode, DeleteReport, PasteAction, PasteCounts, PasteDisk, PasteEntry, PasteReport,
    RenamePlan,
};
pub use sync_ops::{
    ConflictMode, CopyCounts, CopyReport, DiskFacts, PlanAction, PlanEntry, decide_entry,
    dedupe_items, execute_copy_items, execute_copy_items_with_backup, plan_copy_items,
    should_overwrite_exist,
};
pub use theme::{FontRole, Role};
pub use units::{LogicalPx, PhysicalPx, ScaleFactor};
