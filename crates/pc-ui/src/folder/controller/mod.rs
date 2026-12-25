//! **文件夹比较页控制器（每会话一份）**：装配、配置快照、会话元数据、日志、快捷键第二站。
//!
//! 纯 Rust（无 `use gpui`、不碰 `std::fs`）：本骨架先把页级快捷键表 `FolderShortcuts`、
//! 规则快照、`OpLog` 与会话元数据导出收进来；后续任务把只读查询/驱动/回填调度迁入。
//! 文本会话不建控制器（`CompareDoc.folder` 为 `None`）。

use std::rc::Rc;

use pc_core::command::{CommandContext, ModuleKind};
use pc_core::lang::keys;
use pc_core::integration::FileSystem;
use pc_core::file_undo::UndoRecord;
use pc_core::oplog::OpLog;
use pc_core::SessionRules;

use crate::commands::{CommandRow, PageReceiver};
use crate::compare::{CompareDoc, PathProblem, Side};
use crate::folder::ops::WriteSlot;
use crate::folder::tree::FolderTree;
use crate::folder::view::{PendingRestore, RestoreCause};
use pc_core::command::SessionId;
use crate::selection::{SelSide, Selection};
use crate::shortcuts::PageShortcutReceiver;
use crate::folder::shortcuts::FolderShortcuts;

/// 导出给会话存储/自动保存的元数据（`session_meta`）。
///
/// 这些字段来自控制器（规则）+ 页面数据（路径/工具栏显隐/是否就绪），
/// 会话存储本身仍归 Shell/`SessionStore`。
#[derive(Debug, Clone)]
pub(crate) struct SessionMeta {
    pub kind: ModuleKind,
    pub name: String,
    pub left: String,
    pub right: String,
    pub rules: SessionRules,
    pub toolbar_hidden: bool,
    pub loaded: bool,
}

/// 一条文件夹比较会话的控制器（每会话 1 个）。
pub(in crate::folder) struct FolderController {
    /// 规则快照：新建会话从 `SessionRules::from_settings` 起步，编辑窗提交时整份替换。
    rules: SessionRules,
    /// 会话操作日志（内存；关会话时归档）。
    log: OpLog,
    /// 第二站快捷键管理器（惰性创建、每会话一份）。
    shortcuts: Option<Rc<FolderShortcuts>>,
    /// 后台会话的规则/路径变更后，待激活时重算（不动当前活动会话）。
    pending_rescan: bool,
    /// 本会话的唯一写事务槽（文件操作模块定义；每文件夹会话一份，忙时直接拒绝）。
    write_slot: WriteSlot,
    /// 「上一步」撤销记录：**只保留最近一次成功操作**；任何一次后续成功操作
    /// （`changed=true` 的报告）都会整条替换它（不可撤销的操作替换成 `None`）。
    last_undo: Option<UndoRecord>,
}

impl FolderController {
    pub(crate) fn new(rules: SessionRules) -> Self {
        Self {
            rules,
            log: OpLog::default(),
            shortcuts: None,
            pending_rescan: false,
            write_slot: WriteSlot::new(),
            last_undo: None,
        }
    }

    /// 新建会话的规则起点：全局默认配置 → `SessionRules` 的唯一出处。
    pub(crate) fn default_rules(settings: &pc_core::config::Settings) -> SessionRules {
        SessionRules::from_settings(settings)
    }

    pub(crate) fn rules(&self) -> &SessionRules {
        &self.rules
    }

    pub(in crate::folder) fn rules_mut(&mut self) -> &mut SessionRules {
        &mut self.rules
    }

    pub(crate) fn set_rules(&mut self, rules: SessionRules) {
        self.rules = rules;
    }

    pub(crate) fn log(&self) -> &OpLog {
        &self.log
    }

    pub(in crate::folder) fn log_mut(&mut self) -> &mut OpLog {
        &mut self.log
    }

    /// 本会话的唯一写事务槽句柄（文件操作模块的 `busy` 闸；克隆指向同一槽）。
    pub(crate) fn write_slot(&self) -> WriteSlot {
        self.write_slot.clone()
    }

    /// 本会话的第二站管理器（惰性建立）；同一会话多次取同一 `Rc`。
    pub(crate) fn shortcuts(&mut self) -> Rc<FolderShortcuts> {
        self.shortcuts
            .get_or_insert_with(|| Rc::new(FolderShortcuts::default()))
            .clone()
    }

    /// 给第一站登记的句柄（同一会话指针稳定）。
    pub(crate) fn shortcut_receiver(&mut self) -> Rc<PageReceiver> {
        self.shortcuts().receiver()
    }

    /// 配置改键位/命令表重装时重载本会话管理器（未建则不动）。
    pub(crate) fn reload_shortcuts(&self, rows: &[CommandRow]) {
        if let Some(s) = &self.shortcuts {
            s.reload(rows);
        }
    }

    /// 「本侧」只读查询：有选中 → 选中行所在侧；无选中 → `None`。
    pub(crate) fn action_side(&self, sel: &Selection) -> Option<SelSide> {
        if sel.is_empty() {
            None
        } else {
            Some(sel.action_side())
        }
    }

    /// 命令可用性现场：是否有选中、恰好一项、选中数、本侧、剪贴板有无。
    pub(crate) fn command_context(&self, sel: &Selection, clip_has_items: bool) -> CommandContext {
        let n = sel.len();
        let ctx = match self.action_side(sel) {
            Some(side) => CommandContext::selection_of(side.name(), n),
            None => CommandContext::none(),
        };
        ctx.with_clip(clip_has_items)
            .with_file_undo(self.last_undo.is_some())
    }

    /// 上一步可撤销记录（只读；执行方克隆一份带走）。
    pub(crate) fn undo_record(&self) -> Option<&UndoRecord> {
        self.last_undo.as_ref()
    }

    /// 取消/作废上一步撤销机会（当前没有别的入口会单独调它；留着给判据与将来清空会话）。
    #[allow(dead_code)]
    pub(crate) fn clear_undo(&mut self) {
        self.last_undo = None;
    }

    /// 状态栏计数（文件夹页以树计数字段为准；文本页走文本视图计数）。
    pub(crate) fn status_summary(&self, doc: &CompareDoc) -> pc_core::Counts {
        doc.counts
    }

    /// 地址栏提交前试算：把一侧换成 `path` 后该侧的问题（只读）。
    pub(crate) fn problem_if_side_were(
        &self,
        doc: &CompareDoc,
        fs: &dyn FileSystem,
        side: Side,
        path: &str,
    ) -> Option<PathProblem> {
        doc.problem_if_side_were(fs, side, path)
    }

    /// 导出会话存储要写的元数据（路径/工具栏显隐/是否就绪由页面数据给出）。
    pub(crate) fn session_meta(
        &self,
        kind: ModuleKind,
        left: &str,
        right: &str,
        toolbar_hidden: bool,
        loaded: bool,
    ) -> SessionMeta {
        SessionMeta {
            kind,
            name: crate::compare::auto_name(left, right),
            left: left.to_string(),
            right: right.to_string(),
            rules: self.rules.clone(),
            toolbar_hidden,
            loaded,
        }
    }

    /// 后台会话被改了规则/路径：标记待重算，等它被激活时只重算它自己。
    pub(crate) fn request_rescan(&mut self) {
        self.pending_rescan = true;
    }

    /// 取走（并清掉）待重算标记。
    pub(crate) fn take_pending_rescan(&mut self) -> bool {
        std::mem::take(&mut self.pending_rescan)
    }

    /// 关闭会话：释放第二站管理器（日志由调用方先归档）。
    /// 幂等；取消树作业与在途操作由调用方经 [`Self::cancel_work`] 调。
    pub(crate) fn close(&mut self) {
        self.shortcuts = None;
        self.pending_rescan = false;
    }

    // ------------------------------------------------------------ 驱动门面（C-09）
    //
    // 一条文件夹会话的驱动/取消/进度/刷新决策归控制器；树/视图的现场通过
    // `DriveState` 拆借传入（不接管 doc 本体），Shell 只做 gpui 侧的执行与调度。

    /// 两侧校验 + 单文件会话判定（原 `CompareDoc::refresh` 的文件夹分支）。
    pub(crate) fn refresh_problems(&mut self, fs: &dyn FileSystem, d: &mut DriveState<'_>) {
        let (l, r) = CompareDoc::problems_of(fs, d.kind, d.path0, d.path1, d.text_probe);
        *d.problem0 = l;
        *d.problem1 = r;
        *d.single_file = d.kind == ModuleKind::Folder
            && fs.is_dir(d.path0) == Some(false)
            && fs.is_dir(d.path1) == Some(false);
    }

    /// 填一侧路径：校验两侧、作废旧树与现场（不建树，由 Shell 启动扫描）。
    pub(crate) fn set_side(
        &mut self,
        fs: &dyn FileSystem,
        d: &mut DriveState<'_>,
        side: Side,
        path: &str,
    ) {
        match side {
            Side::Left => *d.path0 = path.trim().to_string(),
            Side::Right => *d.path1 = path.trim().to_string(),
        }
        self.refresh_problems(fs, d);
        d.tree.clear();
        d.view.counts = pc_core::Counts::default();
        d.view.rows = std::sync::Arc::new(Vec::new());
        d.tree.reset_history();
        d.view.first_sel_done = false;
    }

    /// 一次设两侧并作废旧树（分两次设会白扫一遍）。
    pub(crate) fn set_sides(
        &mut self,
        fs: &dyn FileSystem,
        d: &mut DriveState<'_>,
        left: &str,
        right: &str,
    ) {
        *d.path0 = left.trim().to_string();
        *d.path1 = right.trim().to_string();
        self.refresh_problems(fs, d);
        d.tree.clear();
        d.view.counts = pc_core::Counts::default();
        d.view.rows = std::sync::Arc::new(Vec::new());
    }

    /// 交换两侧：路径与两侧问题一起换，旧树/计数/skipped/历史全部作废。
    pub(crate) fn swap_sides(&mut self, fs: &dyn FileSystem, d: &mut DriveState<'_>) {
        std::mem::swap(d.path0, d.path1);
        std::mem::swap(d.problem0, d.problem1);
        self.refresh_problems(fs, d);
        d.tree.clear();
        d.view.counts = pc_core::Counts::default();
        d.tree.skipped_files = 0;
        d.tree.skipped_dirs = 0;
        d.view.rows = std::sync::Arc::new(Vec::new());
        d.tree.reset_history();
        d.view.first_sel_done = false;
    }

    /// 取消本会话在途树作业（扫描 + 升级）；**不触碰写事务**（取消归操作模块）。
    /// 投影/自动刷新由 Shell 侧的代次/心跳槽负责。
    pub(crate) fn cancel_work(&mut self, tree: &mut FolderTree) {
        tree.cancel_jobs();
    }

    /// 扫描/验证/投影的只读进度快照（状态栏、浮层与 dump 只读这一份）。
    pub(crate) fn progress(&self, tree: &FolderTree) -> ProgressSnapshot {
        ProgressSnapshot {
            rev: tree.rev(),
            scanning: tree.scan.busy,
            scan_round: tree.scan.round,
            dirs: tree.scan.dirs,
            entries: tree.scan.entries,
            files: tree.scan.files,
            bytes: tree.scan.bytes,
            total_files: tree.scan.total_files,
            total_bytes: tree.scan.total_bytes,
            total_dirs: tree.scan.total_dirs,
            total_entries: tree.scan.total_entries,
            current: tree.scan.current.clone(),
            verifying: tree.verify.busy,
            verify_done: tree.verify.done,
            verify_total: tree.verify.total,
            project_busy: tree.project.busy,
            project_batches: tree.project.batches,
        }
    }

    /// 刷新门面：把原因翻译成刷新计划，并完成"刷新前保留现场 + 取消旧作业"。
    ///
    /// - `Manual` / `AutoTimer` / `AfterOp`（需全量时）：取消旧树作业，把选中/光标/滚动
    ///   存进视图恢复快照（`cause = Refresh`），返回 `Full`；
    /// - `AfterOp { affected, full:false }` 且 `affected` 非空：返回 `Scoped{affected}`，
    ///   由 Shell 交树 `refresh_scoped` 执行（不可行时回退全量）；
    /// - `Initial` / `RulesChanged`：取消旧作业，返回 `Full`（首次载入/换规则不保留旧现场）。
    pub(crate) fn refresh(
        &mut self,
        cause: RefreshCause,
        tree: &mut FolderTree,
        view: &mut crate::folder::view::FolderView,
        session: SessionId,
        scroll: f32,
    ) -> RefreshPlan {
        match cause {
            RefreshCause::AfterOp { affected, full } if !full && !affected.is_empty() => {
                RefreshPlan::Scoped { affected }
            }
            RefreshCause::Manual
            | RefreshCause::AutoTimer
            | RefreshCause::AfterOp { .. } => {
                self.cancel_work(tree);
                let (items, cursor) = view.sel.snapshot();
                view.pending_restore = Some(PendingRestore {
                    session,
                    cause: RestoreCause::Refresh,
                    items,
                    cursor,
                    scroll,
                });
                RefreshPlan::Full
            }
            RefreshCause::Initial | RefreshCause::RulesChanged => {
                self.cancel_work(tree);
                RefreshPlan::Full
            }
        }
    }

    // ------------------------------------------------------------ 操作报告回填（中枢闭环）

    /// 往本会话日志记一行（时间戳由外壳取好；文本由页级翻译成三列）。
    pub(crate) fn push_log(&mut self, stamp: &str, line: impl Into<String>) {
        self.log.push(stamp, line);
    }

    /// 应用一组特别差异标记（只在树/视图状态上做，不读盘、不重扫）。
    ///
    /// 只改叠层、计数与行显示：按当前树过滤掉不合资格的键（两侧存在、当前仍判相同、
    /// 非目录），交 core `apply_special_marks` 一次冒泡落树，登记 `special_pairs`
    /// （下次建树叠层输入），再重铺行集。返回实际标上的键。
    pub(crate) fn apply_special_marks(
        &mut self,
        keys: Vec<(String, pc_core::RowKind)>,
        tree: &mut FolderTree,
        view: &mut crate::folder::view::FolderView,
    ) -> Vec<(String, pc_core::RowKind)> {
        let Some(snapshot) = tree.snapshot_cloned() else {
            return Vec::new();
        };
        let mut candidates: Vec<((String, pc_core::RowKind), (i64, i64))> = Vec::new();
        for (rel, kind) in keys {
            let Some(fp) = pc_core::pair_mtimes(&snapshot.root, &rel, kind) else {
                continue;
            };
            let ok = pc_core::find_row(&snapshot.root, &rel, kind).is_some_and(|n| {
                !n.is_dir
                    && n.left.is_some()
                    && n.right.is_some()
                    && n.verdict.status.is_same()
            });
            if ok {
                candidates.push(((rel, kind), fp));
            }
        }
        if candidates.is_empty() {
            return Vec::new();
        }
        let wanted: Vec<(String, pc_core::RowKind)> =
            candidates.iter().map(|(k, _)| k.clone()).collect();
        let mut applied: Vec<(String, pc_core::RowKind)> = Vec::new();
        if let Some(tree_arc) = tree.snapshot_cloned() {
            let mut next = std::sync::Arc::try_unwrap(tree_arc).unwrap_or_else(|a| (*a).clone());
            applied = pc_core::apply_special_marks(&mut next.root, &wanted);
            if !applied.is_empty() {
                view.counts = pc_core::count_tree(&next.root, view.filter);
                pc_core::audit_tree_strict(&next.root, "apply_special_marks");
                tree.replace_snapshot(next);
            }
        }
        if applied.is_empty() {
            return Vec::new();
        }
        let applied_set: std::collections::HashSet<(String, pc_core::RowKind)> =
            applied.iter().cloned().collect();
        for (key, fp) in &candidates {
            if applied_set.contains(key) {
                tree.special_pairs.insert(key.clone(), *fp);
            }
        }
        crate::folder::page::project_rows(tree, view);
        applied
    }

    /// **操作报告唯一回填入口（中枢闭环）**：
    /// 控制器写日志、应用 `session_effect`、按 `changed/affected` 决定刷新计划。
    ///
    /// - `lines`：页级已翻译成三列文本的日志行（翻译留壳层，时序与写入归控制器）；
    /// - `fmt_special`：标上特别差异后那几行的格式化回调（同样是翻译外置）；
    /// - 非活动会话：只写日志/应用叠层并 `request_rescan()`（切回时重建自己），
    ///   不返回刷新计划、不动活动页；
    /// - 活动会话且 `changed=true`：经 `refresh(AfterOp{affected, full:false})` 出
    ///   `Scoped`（交树分段）或 `Full`（已作废旧作业并写好恢复快照，Shell 执行扫描）。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn on_op_report(
        &mut self,
        report: crate::folder::ops::OpReport,
        stamp: &str,
        lines: Vec<String>,
        active: bool,
        session: SessionId,
        scroll: f32,
        d: &mut DriveState<'_>,
        fmt_special: &dyn Fn(&str) -> String,
    ) -> OpFollowUp {
        // 只保留最近一次成功操作：盘真的变了（`changed`）就整条替换——
        // 报告没带记录（覆盖/永久删除/部分失败）就把上一步作废，绝不留着旧记录。
        if report.changed {
            self.last_undo = report.undo;
        }
        for line in lines {
            self.log.push(stamp, line);
        }
        let mut applied_special = Vec::new();
        if let crate::folder::ops::SessionEffect::MarkSpecial(keys) = report.session_effect {
            applied_special = self.apply_special_marks(keys, d.tree, d.view);
            for (rel, _) in &applied_special {
                let path = rel.replace('/', "\\");
                let line = fmt_special(&path);
                self.log.push(stamp, line);
            }
        }
        let refresh = if report.changed {
            if active {
                Some(self.refresh(
                    RefreshCause::AfterOp {
                        affected: report.affected,
                        full: false,
                    },
                    d.tree,
                    d.view,
                    session,
                    scroll,
                ))
            } else {
                // 后台会话：只记待重算，等激活时按自己的规则重建自己（不动活动页）。
                self.request_rescan();
                None
            }
        } else {
            None
        };
        OpFollowUp {
            applied_special,
            refresh,
        }
    }

    /// 精确比较报告入口（只读分支）：控制器按当前树筛出应标特别差异的键，
    /// 套 `session_effect = MarkSpecial{keys}` 后走统一回填（`changed` 恒为 false）。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn on_exact_report(
        &mut self,
        mut report: crate::folder::ops::OpReport,
        stamp: &str,
        active: bool,
        session: SessionId,
        scroll: f32,
        d: &mut DriveState<'_>,
        fmt_special: &dyn Fn(&str) -> String,
    ) -> OpFollowUp {
        use crate::folder::ops::session_effect_qualified;
        use crate::folder::ops::{OpPayload, SessionEffect};
        let effect = match &report.payload {
            OpPayload::Exact(exact) => session_effect_qualified(exact, |rel, kind| {
                let Some(tree) = d.tree.snapshot() else {
                    return false;
                };
                pc_core::pair_mtimes(&tree.root, rel, kind).is_some()
                    && pc_core::find_row(&tree.root, rel, kind)
                        .is_some_and(|n| !n.is_dir && n.verdict.status.is_same())
            }),
            _ => SessionEffect::None,
        };
        report.session_effect = effect;
        self.on_op_report(report, stamp, Vec::new(), active, session, scroll, d, fmt_special)
    }
}

/// 刷新原因（控制器门面入参；不依赖 gpui）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RefreshCause {
    Initial,
    Manual,
    AutoTimer,
    RulesChanged,
    AfterOp { affected: Vec<String>, full: bool },
}

/// 刷新计划（控制器决策，Shell 执行）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RefreshPlan {
    Full,
    Scoped { affected: Vec<String> },
}

/// 一次操作报告经控制器处理后的后续动作（Shell 只机械执行）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct OpFollowUp {
    /// 实际标上特别差异的键（调用方据此决定重绘）。
    pub applied_special: Vec<(String, pc_core::RowKind)>,
    /// 控制器给出的刷新计划（`None` = 不刷新，如只读精确比较/后台会话已记待重算）。
    pub refresh: Option<RefreshPlan>,
}

/// 扫描 / 验证 / 投影的只读进度快照。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProgressSnapshot {
    pub rev: u64,
    pub scanning: bool,
    pub scan_round: u64,
    pub dirs: u64,
    pub entries: u64,
    pub files: u64,
    pub bytes: u64,
    pub total_files: u64,
    pub total_bytes: u64,
    pub total_dirs: u64,
    pub total_entries: u64,
    pub current: Option<String>,
    pub verifying: bool,
    pub verify_done: u64,
    pub verify_total: u64,
    pub project_busy: bool,
    pub project_batches: usize,
}

/// 驱动门面用的字段拆借：控制器住在 `CompareDoc.folder` 里，不能同时借整份 doc。
pub(in crate::folder) struct DriveState<'a> {
    pub(in crate::folder) kind: ModuleKind,
    pub(in crate::folder) path0: &'a mut String,
    pub(in crate::folder) path1: &'a mut String,
    pub(in crate::folder) problem0: &'a mut Option<PathProblem>,
    pub(in crate::folder) problem1: &'a mut Option<PathProblem>,
    pub(in crate::folder) single_file: &'a mut bool,
    pub(in crate::folder) text_probe: fn(&str) -> bool,
    pub(in crate::folder) tree: &'a mut FolderTree,
    pub(in crate::folder) view: &'a mut crate::folder::view::FolderView,
}

impl CompareDoc {
    /// 拆借控制器 + 驱动字段（供驱动门面调用；文本会话为 `None`）。
    pub(in crate::folder) fn drive_split(
        &mut self,
    ) -> Option<(&mut FolderController, DriveState<'_>)> {
        let Self {
            folder,
            kind,
            path0,
            path1,
            problem0,
            problem1,
            single_file,
            text_probe,
            tree,
            view,
            ..
        } = self;
        let ctrl = folder.as_mut()?;
        Some((
            ctrl,
            DriveState {
                kind: *kind,
                path0,
                path1,
                problem0,
                problem1,
                single_file,
                text_probe: *text_probe,
                tree,
                view,
            },
        ))
    }

    /// 取消本会话在途树作业（文件夹经控制器 `cancel_work`；文本没有文件夹作业）。
    pub(crate) fn cancel_work(&mut self) {
        let Self { folder, tree, .. } = self;
        if let Some(ctrl) = folder.as_mut() {
            ctrl.cancel_work(tree);
        } else {
            tree.cancel_jobs();
        }
    }

    /// 文件夹会话自己的控制器（文本会话为 `None`）。
    pub(in crate::folder) fn folder_controller(&self) -> Option<&FolderController> {
        self.folder.as_ref()
    }

    pub(in crate::folder) fn folder_controller_mut(&mut self) -> Option<&mut FolderController> {
        self.folder.as_mut()
    }

    /// 当前规则快照（文件夹读控制器；文本暂读本会话规则字段）。
    pub(crate) fn rules(&self) -> &SessionRules {
        match &self.folder {
            Some(c) => c.rules(),
            None => self.text.rules(),
        }
    }

    pub(in crate::folder) fn rules_mut(&mut self) -> &mut SessionRules {
        match &mut self.folder {
            Some(c) => c.rules_mut(),
            None => self.text.rules_mut(),
        }
    }

    /// 跨域窄命令：往会话操作日志追一行（文件夹归控制器、文本归 `TextState`）。
    pub(crate) fn log_line(&mut self, stamp: &str, line: impl Into<String>) {
        self.log_mut().push(stamp, line);
    }

    /// 跨域窄命令：恢复会话时设自动刷新间隔（写进本会话规则）。
    pub(crate) fn set_auto_refresh_sec(&mut self, sec: u32) {
        self.rules_mut().auto_refresh_sec = sec;
    }

    /// 整份替换规则快照（文件夹写进控制器，文本写本会话字段）。
    pub(crate) fn set_rules(&mut self, rules: SessionRules) {
        match &mut self.folder {
            Some(c) => c.set_rules(rules),
            None => self.text.set_rules(rules),
        }
    }

    /// 会话操作日志（文件夹归控制器，文本暂留 `text_log`）。
    pub(crate) fn log(&self) -> &OpLog {
        match &self.folder {
            Some(c) => c.log(),
            None => self.text.log(),
        }
    }

    pub(in crate::folder) fn log_mut(&mut self) -> &mut OpLog {
        match &mut self.folder {
            Some(c) => c.log_mut(),
            None => self.text.log_mut(),
        }
    }

    /// 导出会话元数据（文件夹经控制器 `session_meta` 导出；文本用本会话规则字段）。
    pub(crate) fn session_meta(&self) -> SessionMeta {
        match &self.folder {
            Some(c) => c.session_meta(
                self.kind,
                &self.path0,
                &self.path1,
                self.toolbar_hidden,
                self.loaded(),
            ),
            None => SessionMeta {
                kind: self.kind,
                name: crate::compare::auto_name(&self.path0, &self.path1),
                left: self.path0.clone(),
                right: self.path1.clone(),
                rules: self.text.rules().clone(),
                toolbar_hidden: self.toolbar_hidden,
                loaded: self.loaded(),
            },
        }
    }
}

impl crate::Shell {
    /// 当前活动文件夹会话的唯一写事务槽（文本/主页/无会话时为 `None`）。
    pub(crate) fn active_write_slot(&self) -> Option<WriteSlot> {
        self.active_doc()?.folder_controller().map(|c| c.write_slot())
    }

    /// **文件夹比较页日志正文**：`对象路径 | 操作方式` 两列。
    ///
    /// 与文本页的三列（文件 | 行地址 | 方式）分开：文件夹页本身就是对文件/文件夹
    /// 操作的，对象只需要路径，不需要行地址（2026-12-18 搭档定）。
    /// 对象为空时用占位符（`log.entry.none`），但绝不拼「— | —」两列空占位。
    pub(crate) fn log_folder_entry(&self, object: &str, action: &str) -> String {
        let none = self.i18n.t(keys::LOG_ENTRY_NONE).to_string();
        let obj = if object.is_empty() { none } else { object.to_string() };
        crate::i18n::tf!(self.i18n, keys::LOG_FOLDER_ENTRY_FORMAT, obj, action)
    }

    /// 会话级日志的「对象」：左右根路径对 `左 ↔ 右`。
    pub(crate) fn folder_roots_label(&self, left: &str, right: &str) -> String {
        crate::i18n::tf!(self.i18n, keys::LOG_FOLDER_ROOTS, left.to_string(), right.to_string())
    }

    /// 活动会话的左右根路径对（没有活动会话时回空串）。
    pub(crate) fn active_folder_roots_label(&self) -> String {
        self.active_doc()
            .map(|d| self.folder_roots_label(&d.path0, &d.path1))
            .unwrap_or_default()
    }

    /// 往当前文件夹会话记一条带对象的日志。
    pub(crate) fn log_folder_entry_at(&mut self, object: &str, action: impl Into<String>) {
        let action = action.into();
        let line = self.log_folder_entry(object, &action);
        self.log_op(line);
    }

    /// 往指定文件夹会话记一条带对象的日志（对话框回调按所属会话写）。
    pub(crate) fn log_folder_entry_to(
        &mut self,
        session: pc_core::command::SessionId,
        object: &str,
        action: impl Into<String>,
    ) {
        let action = action.into();
        let line = self.log_folder_entry(object, &action);
        self.log_op_to(session, line);
    }

    /// 往当前文件夹会话一次记多行（同一时间戳）：批量操作的汇总 + 受影响清单。
    pub(crate) fn log_folder_lines(&mut self, lines: Vec<String>) {
        if self.session.at_home() {
            return;
        }
        let id = self.session.active();
        self.log_op_lines_to(id, lines);
    }

    /// 批量操作的汇总行 + 受影响文件清单：`(汇总对象, 汇总操作, [(路径, 操作)])`。
    pub(crate) fn log_folder_batch(
        &mut self,
        object: &str,
        action: &str,
        items: &[(String, String)],
    ) {
        let mut lines = Vec::with_capacity(items.len() + 1);
        lines.push(self.log_folder_entry(object, action));
        for (obj, act) in items {
            lines.push(self.log_folder_entry(obj, act));
        }
        self.log_folder_lines(lines);
    }

    /// 没有对象可指的文件夹页日志（只用于兜底/错误；对象列写占位符）。
    pub(crate) fn log_folder_action(&mut self, action: impl Into<String>) {
        let action = action.into();
        let line = self.log_folder_entry("", &action);
        self.log_op(line);
    }

    /// 往**指定会话**的文件夹页日志记一行（对话框回调只写所属会话，P-01）。
    pub(crate) fn log_folder_action_to(
        &mut self,
        session: pc_core::command::SessionId,
        action: impl Into<String>,
    ) {
        let action = action.into();
        let line = self.log_folder_entry("", &action);
        self.log_op_to(session, line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compare::CompareDoc;
    use pc_core::command::ModuleKind;

    #[test]
    fn controller_owns_rules_log_and_shortcuts_per_session() {
        let mut a = CompareDoc::new(ModuleKind::Folder);
        let mut b = CompareDoc::new(ModuleKind::Folder);
        let ca = a.folder_controller_mut().expect("folder session has controller");
        let cb = b.folder_controller_mut().expect("folder session has controller");
        assert!(!std::ptr::eq(ca as *const _, cb as *const _));
        let ra = ca.shortcut_receiver();
        let rb = cb.shortcut_receiver();
        assert!(!Rc::ptr_eq(&ra, &rb), "each folder session owns its shortcut manager");
        // 文本会话不建文件夹控制器。
        let t = CompareDoc::new(ModuleKind::Text);
        assert!(t.folder_controller().is_none());

        // 规则快照：控制器是文件夹会话的唯一来源。
        let mut rules = SessionRules::default();
        rules.auto_refresh_sec = 60;
        rules.tolerance_sec = 7;
        a.set_rules(rules.clone());
        assert_eq!(a.rules().auto_refresh_sec, 60);
        assert_eq!(a.folder_controller().unwrap().rules().tolerance_sec, 7);
        let meta = a.session_meta();
        assert_eq!(meta.rules.auto_refresh_sec, 60);
        assert_eq!(meta.rules.tolerance_sec, 7);
        assert_eq!(meta.kind, ModuleKind::Folder);
        assert!(!meta.loaded);
        // 日志归控制器：写入后经控制器可读。
        a.log_mut().push("00:00:01", "line");
        assert_eq!(a.folder_controller().unwrap().log().len(), 1);
        // 关闭释放管理器（幂等）。
        a.folder_controller_mut().unwrap().close();
        assert!(a.folder_controller().unwrap().shortcuts.is_none());
    }

    #[test]
    fn session_meta_exports_current_fields() {
        let mut doc = CompareDoc::new(ModuleKind::Folder);
        doc.path0 = "D:/Work/tools".into();
        doc.path1 = "E:/backup/tools".into();
        doc.toolbar_hidden = true;
        {
            let controller = doc.folder_controller_mut().unwrap();
            controller.set_rules(SessionRules::default());
        }
        let meta = doc.folder_controller().unwrap().session_meta(
            ModuleKind::Folder,
            &doc.path0,
            &doc.path1,
            true,
            false,
        );
        assert_eq!(meta.name, "tools");
        assert_eq!(meta.left, "D:/Work/tools");
        assert_eq!(meta.right, "E:/backup/tools");
        assert!(meta.toolbar_hidden);
        assert!(!meta.loaded);
        assert_eq!(meta.rules.compare_level, SessionRules::default().compare_level);
    }

    #[test]
    fn default_rules_come_from_settings_snapshot() {
        let mut settings = pc_core::config::Settings::default();
        settings.diff.auto_refresh_sec = 300;
        let rules = FolderController::default_rules(&settings);
        assert_eq!(rules.auto_refresh_sec, 300);
        // 每条会话的规则独立：改一条不影响另一条。
        let mut a = CompareDoc::new(ModuleKind::Folder);
        let b = CompareDoc::new(ModuleKind::Folder);
        a.set_rules(rules);
        a.rules_mut().auto_refresh_sec = 60;
        assert_eq!(a.rules().auto_refresh_sec, 60);
        assert_eq!(b.rules().auto_refresh_sec, 0);
    }

    #[test]
    fn write_slot_is_per_folder_session_and_releases_on_ticket_drop() {
        let a = CompareDoc::new(ModuleKind::Folder);
        let b = CompareDoc::new(ModuleKind::Folder);
        let sa = a.folder_controller().unwrap().write_slot();
        let sb = b.folder_controller().unwrap().write_slot();
        let ticket = sa.try_enter().expect("A 空槽可进");
        assert!(sa.is_busy());
        assert!(!sb.is_busy(), "两条会话各有一个写槽");
        assert!(sb.try_enter().is_ok(), "A 忙不挡 B");
        assert!(sa.try_enter().is_err(), "同一时刻第二次进入写槽要被拒（忙时直接拒绝）");
        drop(ticket);
        assert!(!sa.is_busy(), "票据落下槽复位");
    }

    #[test]
    fn pending_rescan_is_taken_once() {
        let mut doc = CompareDoc::new(ModuleKind::Folder);
        let ctrl = doc.folder_controller_mut().unwrap();
        assert!(!ctrl.take_pending_rescan());
        ctrl.request_rescan();
        assert!(ctrl.take_pending_rescan());
        assert!(!ctrl.take_pending_rescan(), "取走即清");
    }

    // ---- C-09 驱动门面单测 ----

    struct FakeFs;
    impl FileSystem for FakeFs {
        fn impl_name(&self) -> &'static str {
            "fake"
        }
        fn exists(&self, path: &str) -> bool {
            path.starts_with("d:") || path.starts_with("f:")
        }
        fn size(&self, path: &str) -> Option<u64> {
            path.starts_with("f:").then_some(10)
        }
        fn list_names(&self, _path: &str) -> Vec<String> {
            Vec::new()
        }
        fn list_entries(&self, _dir: &str) -> Vec<pc_core::RawEntry> {
            Vec::new()
        }
    }

    #[test]
    fn drive_facade_set_sides_swap_and_set_side() {
        let fs = FakeFs;
        let mut doc = CompareDoc::new(ModuleKind::Folder);
        // set_sides：两侧一起设、问题一起算。
        assert!(doc.drive_split().is_some(), "文件夹会话必须有控制器");
        {
            let (ctrl, mut d) = doc.drive_split().unwrap();
            ctrl.set_sides(&fs, &mut d, "d:L", "d:R");
        }
        assert_eq!((doc.path0.as_str(), doc.path1.as_str()), ("d:L", "d:R"));
        assert!(doc.problem0.is_none() && doc.problem1.is_none());
        assert!(doc.loaded());

        // set_side：单侧换成一文件（对侧仍目录）→ 两侧都判类型不对。
        {
            let (ctrl, mut d) = doc.drive_split().unwrap();
            ctrl.set_side(&fs, &mut d, Side::Left, "f:one");
        }
        assert_eq!(doc.path0, "f:one");
        assert_eq!(doc.problem0, Some(PathProblem::WrongKind));
        assert_eq!(doc.problem1, Some(PathProblem::WrongKind));

        // swap_sides：路径与问题一起换。
        {
            let (ctrl, mut d) = doc.drive_split().unwrap();
            ctrl.swap_sides(&fs, &mut d);
        }
        assert_eq!((doc.path0.as_str(), doc.path1.as_str()), ("d:R", "f:one"));

        // 两侧都是文件 → 单文件会话；再 swap 仍成立。
        {
            let (ctrl, mut d) = doc.drive_split().unwrap();
            ctrl.set_sides(&fs, &mut d, "f:a.bin", "f:b.bin");
        }
        assert!(doc.single_file);
        assert!(doc.loaded());
    }

    #[test]
    fn drive_facade_refresh_plan_and_scene() {
        use crate::folder::view::{PendingRestore, RestoreCause};
        let mut doc = CompareDoc::new(ModuleKind::Folder);
        {
            let (ctrl, mut d) = doc.drive_split().unwrap();
            ctrl.set_sides(&FakeFs, &mut d, "d:L", "d:R");
        }
        // AfterOp 且 affected 非空 → 交树分段（不预先动现场/不取消作业）。
        let session = SessionId(7);
        let plan = {
            let (ctrl, mut d) = doc.drive_split().unwrap();
            ctrl.refresh(
                RefreshCause::AfterOp { affected: vec!["a.txt".into()], full: false },
                d.tree,
                d.view,
                session,
                0.0,
            )
        };
        assert_eq!(plan, RefreshPlan::Scoped { affected: vec!["a.txt".into()] });
        assert!(doc.view.pending_restore.is_none());

        // Manual → Full + 恢复快照（cause=Refresh、scroll 按会话传入）+ 取消旧作业。
        let (r, tok) = doc.tree.begin_scan(3);
        assert!(doc.tree.claim_scan(r));
        let plan = {
            let (ctrl, mut d) = doc.drive_split().unwrap();
            ctrl.refresh(RefreshCause::Manual, d.tree, d.view, session, 42.0)
        };
        assert_eq!(plan, RefreshPlan::Full);
        assert!(tok.is_cancelled(), "刷新前取消旧树作业");
        assert!(!doc.tree.scan.busy);
        let pr = doc.view.pending_restore.as_ref().expect("刷新要留恢复快照");
        assert_eq!(pr.session, session);
        assert_eq!(pr.cause, RestoreCause::Refresh);
        assert_eq!(pr.scroll, 42.0);

        // Initial → Full，不留刷新快照。
        let mut fresh = CompareDoc::new(ModuleKind::Folder);
        let plan = {
            let (ctrl, mut d) = fresh.drive_split().unwrap();
            ctrl.refresh(RefreshCause::Initial, d.tree, d.view, session, 9.0)
        };
        assert_eq!(plan, RefreshPlan::Full);
        assert!(fresh.view.pending_restore.is_none());
        // 投影/视图恢复快照类型仍可构造（字段冻结）。
        let _ = PendingRestore {
            session,
            cause: RestoreCause::FirstLoad,
            items: Vec::new(),
            cursor: None,
            scroll: 0.0,
        };
    }

    #[test]
    fn drive_facade_progress_snapshot_and_cancel_keeps_write_slot() {
        let mut doc = CompareDoc::new(ModuleKind::Folder);
        {
            let (ctrl, mut d) = doc.drive_split().unwrap();
            ctrl.set_sides(&FakeFs, &mut d, "d:L", "d:R");
        }
        // 进度快照读树作业字段（扫描 + 验证 + 投影 + rev）。
        let p0 = doc.folder_controller().unwrap().progress(&doc.tree);
        assert!(!p0.scanning && p0.scan_round == 0 && p0.dirs == 0);
        // 写槽被写事务占着时，cancel_work 只取消树作业，不碰写槽。
        let slot = doc.folder_controller().unwrap().write_slot();
        let ticket = slot.try_enter().expect("写事务占槽");
        let (r, tok) = {
            let tree = &mut doc.tree;
            tree.begin_scan(3)
        };
        doc.tree.scan.dirs = 12;
        doc.tree.verify.done = 3;
        doc.tree.verify.total = 9;
        doc.tree.project.batches = 2;
        let p1 = doc.folder_controller().unwrap().progress(&doc.tree);
        assert!(p1.scanning && p1.dirs == 12 && p1.scan_round == r);
        assert_eq!((p1.verify_done, p1.verify_total, p1.project_batches), (3, 9, 2));
        doc.cancel_work();
        assert!(tok.is_cancelled() && !doc.tree.scan.busy, "取消扫描并保留树");
        assert!(slot.is_busy(), "cancel_work 不触碰在途写事务");
        drop(ticket);
        assert!(!slot.is_busy());
    }

    /// 操作报告进控制器闭环：日志写入、刷新计划、恢复快照与后台待重算全由控制器产生。
    #[test]
    fn on_op_report_controller_closes_the_loop() {
        use crate::folder::ops::{OpOutcome, OpPayload, OpReport, SessionEffect};
        let mut doc = CompareDoc::new(ModuleKind::Folder);
        {
            let (ctrl, mut d) = doc.drive_split().unwrap();
            ctrl.set_sides(&FakeFs, &mut d, "d:L", "d:R");
        }
        let session = SessionId(9);
        let mk = |changed: bool, affected: Vec<String>| OpReport {
            outcome: OpOutcome::Done,
            changed,
            affected,
            failures: Vec::new(),
            session_effect: SessionEffect::None,
            payload: OpPayload::None,
            undo: None,
        };
        let fmt = |_p: &str| String::new();

        // 1) changed=false：日志进控制器自己的 OpLog，不产生刷新计划。
        let follow = {
            let (ctrl, mut d) = doc.drive_split().unwrap();
            ctrl.on_op_report(
                mk(false, vec![]),
                "12:00:00",
                vec!["— | — | 完成".into()],
                true,
                session,
                0.0,
                &mut d,
                &fmt,
            )
        };
        assert_eq!(doc.folder_controller().unwrap().log().texts(), vec!["— | — | 完成"]);
        assert!(follow.refresh.is_none());

        // 2) changed=true 且 affected 非空（活动）→ 控制器决定分段回填。
        let follow = {
            let (ctrl, mut d) = doc.drive_split().unwrap();
            ctrl.on_op_report(
                mk(true, vec!["a.txt".into()]),
                "12:00:01",
                Vec::new(),
                true,
                session,
                0.0,
                &mut d,
                &fmt,
            )
        };
        assert_eq!(
            follow.refresh,
            Some(RefreshPlan::Scoped { affected: vec!["a.txt".into()] })
        );

        // 3) changed=true 且 affected 为空（活动）→ 全量 + 控制器写好恢复快照。
        let follow = {
            let (ctrl, mut d) = doc.drive_split().unwrap();
            ctrl.on_op_report(
                mk(true, vec![]),
                "12:00:02",
                Vec::new(),
                true,
                session,
                12.0,
                &mut d,
                &fmt,
            )
        };
        assert_eq!(follow.refresh, Some(RefreshPlan::Full));
        assert_eq!(doc.view.pending_restore.as_ref().unwrap().scroll, 12.0);

        // 4) 后台会话：不返回刷新计划，只记待重算（切回时重建自己）。
        let follow = {
            let (ctrl, mut d) = doc.drive_split().unwrap();
            ctrl.on_op_report(
                mk(true, vec!["b.txt".into()]),
                "12:00:03",
                Vec::new(),
                false,
                session,
                0.0,
                &mut d,
                &fmt,
            )
        };
        assert!(follow.refresh.is_none());
        assert!(doc.folder_controller_mut().unwrap().take_pending_rescan());
    }

    #[test]
    fn op_report_keeps_only_one_step_of_undo() {
        use crate::folder::ops::{OpOutcome, OpPayload, OpReport, SessionEffect};
        use pc_core::file_undo::UndoRecord;
        let mut doc = CompareDoc::new(ModuleKind::Folder);
        {
            let (ctrl, mut d) = doc.drive_split().unwrap();
            ctrl.set_sides(&FakeFs, &mut d, "d:L", "d:R");
        }
        let session = SessionId(9);
        let fmt = |_p: &str| String::new();
        let send = |doc: &mut CompareDoc, changed: bool, undo: Option<UndoRecord>| {
            let (ctrl, mut d) = doc.drive_split().unwrap();
            ctrl.on_op_report(
                OpReport {
                    outcome: OpOutcome::Done,
                    changed,
                    affected: vec![],
                    failures: vec![],
                    session_effect: SessionEffect::None,
                    payload: OpPayload::None,
                    undo,
                },
                "t",
                Vec::new(),
                true,
                session,
                0.0,
                &mut d,
                &fmt,
            );
        };
        let sel = Selection::default();
        let rec = |new_rel: &str| UndoRecord::rename("L", "old.txt", new_rel);

        // 成功操作带记录 → 可撤销，且命令可用性现场跟着亮。
        send(&mut doc, true, Some(rec("new.txt")));
        assert_eq!(doc.folder_controller().unwrap().undo_record().unwrap().kind(), "rename");
        assert!(doc.folder_controller().unwrap().command_context(&sel, false).file_undo_ok);

        // 后续一次不可撤销的成功操作（changed=true，undo=None）→ 上一步作废。
        send(&mut doc, true, None);
        assert!(doc.folder_controller().unwrap().undo_record().is_none());
        assert!(!doc.folder_controller().unwrap().command_context(&sel, false).file_undo_ok);

        // 没动盘的失败/拦截（changed=false）不占撤销位，也不清掉上一步。
        send(&mut doc, true, Some(rec("b.txt")));
        send(&mut doc, false, None);
        assert_eq!(doc.folder_controller().unwrap().undo_record().unwrap().kind(), "rename");

        // 撤销本身也是一次 changed=true 的成功操作（undo=None）→ 用掉后清空。
        send(&mut doc, true, None);
        assert!(doc.folder_controller().unwrap().undo_record().is_none());
    }
}
