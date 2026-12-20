//! **文件夹比较树门面**（T-01 / T-02 / T-03）：纯逻辑，不依赖 gpui、`std::fs`、`Settings`。
//!
//! 持有：比较快照（`TreeOutcome` + `rev`）、叠层账目（`marks` / `baseline` /
//! `special_pairs` / `verify_cache`）、扫描 / 升级 / 流式行 / 投影四类作业现场。
//! `CompareDoc` 只持一个 `FolderTree` 句柄；页级/控制器经只读查询与作业入口访问。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use pc_core::{
    CancelToken, Expanded, JudgeLevel, JudgeOptions, RowKind, ScanOptions, TreeOptions, TreeOutcome,
    VerifyCache,
};

/// 扫描作业现场（每会话一份；`round` 是本次作业代号，回调认领用）。
#[derive(Default)]
pub(crate) struct ScanJob {
    pub busy: bool,
    pub round: u64,
    pub token: Option<CancelToken>,
    pub target_level: u8,
    pub dirs: u64,
    pub entries: u64,
    pub files: u64,
    pub bytes: u64,
    pub total_files: u64,
    pub total_bytes: u64,
    pub total_dirs: u64,
    pub total_entries: u64,
    pub current: Option<String>,
}

impl ScanJob {
    pub fn reset_progress(&mut self) {
        self.dirs = 0;
        self.entries = 0;
        self.files = 0;
        self.bytes = 0;
        self.total_files = 0;
        self.total_bytes = 0;
        self.total_dirs = 0;
        self.total_entries = 0;
        self.current = None;
    }

    pub fn cancel(&mut self) {
        if let Some(t) = self.token.take() {
            t.cancel();
        }
        self.busy = false;
    }
}

/// 后台升级（二/三档）作业现场。
#[derive(Default)]
pub(crate) struct VerifyJob {
    pub busy: bool,
    pub round: u64,
    pub done: u64,
    pub total: u64,
    pub token: Option<CancelToken>,
    pub buf: Vec<(String, RowKind, pc_core::Verdict)>,
    pub applied_at: Option<Instant>,
}

impl VerifyJob {
    pub fn cancel(&mut self) {
        if let Some(t) = self.token.take() {
            t.cancel();
        }
        self.busy = false;
    }
}

/// 流式行（边扫边吐）现场。
#[derive(Default)]
pub(crate) struct LiveJob {
    pub started: bool,
    pub stack: Vec<bool>,
    pub painted_at: Option<Instant>,
}

impl LiveJob {
    pub fn reset(&mut self) {
        self.started = false;
        self.stack.clear();
    }
}

/// 投影作业现场。
#[derive(Default)]
pub(crate) struct ProjectJob {
    pub busy: bool,
    pub seq: u64,
    pub batches: usize,
}

/// 树门面：快照 + 叠层 + 作业。
pub(crate) struct FolderTree {
    snapshot: Option<Arc<TreeOutcome>>,
    rev: u64,
    pub(in crate::folder) marks: HashMap<(String, RowKind), i64>,
    pub(in crate::folder) marks_newly: usize,
    pub(in crate::folder) baseline: HashMap<(String, RowKind), (i64, i64)>,
    pub(in crate::folder) special_pairs: HashMap<(String, RowKind), (i64, i64)>,
    pub(in crate::folder) skipped_files: usize,
    /// 后台升级是否在跑（「相同」画淡、底栏写「校验中」）。
    pub(in crate::folder) verifying: bool,
    pub(in crate::folder) skipped_dirs: usize,
    pub(in crate::folder) verify_cache: Arc<VerifyCache>,
    pub(in crate::folder) scan: ScanJob,
    pub(in crate::folder) verify: VerifyJob,
    pub(in crate::folder) live: LiveJob,
    pub(in crate::folder) project: ProjectJob,
}

impl Default for FolderTree {
    fn default() -> Self {
        Self::new()
    }
}

impl FolderTree {
    pub(crate) fn new() -> Self {
        Self {
            snapshot: None,
            rev: 0,
            marks: HashMap::new(),
            marks_newly: 0,
            baseline: HashMap::new(),
            special_pairs: HashMap::new(),
            skipped_files: 0,
            skipped_dirs: 0,
            verifying: false,
            verify_cache: Arc::new(VerifyCache::new()),
            scan: ScanJob::default(),
            verify: VerifyJob::default(),
            live: LiveJob::default(),
            project: ProjectJob::default(),
        }
    }

    pub(crate) fn snapshot(&self) -> Option<&Arc<TreeOutcome>> {
        self.snapshot.as_ref()
    }

    pub(crate) fn snapshot_cloned(&self) -> Option<Arc<TreeOutcome>> {
        self.snapshot.clone()
    }

    pub(crate) fn root(&self) -> Option<&pc_core::Node> {
        self.snapshot.as_ref().map(|t| &t.root)
    }

    pub(crate) fn rev(&self) -> u64 {
        self.rev
    }

    /// 档位清单（选项窗/菜单/状态栏共用，来自编译期注册表）。
    pub(crate) fn levels(&self) -> &'static [pc_core::LevelSpec] {
        pc_core::level_registry().levels()
    }

    /// 扫描作业进度只读快照。
    pub(crate) fn progress(&self) -> &ScanJob {
        &self.scan
    }

    /// 取消本会话在途作业（扫描 + 升级；保留旧树与旧快照）。
    pub(crate) fn cancel_jobs(&mut self) {
        self.scan.cancel();
        self.verify.cancel();
    }

    /// 替换快照：`rev + 1`，收 `marks / special_pairs / baseline / skipped`，
    /// 并 prune 展开态（树换了，旧展开路径可能已不存在）。
    pub(crate) fn adopt(&mut self, outcome: TreeOutcome, expanded: &mut Expanded) {
        pc_core::audit_tree_strict(&outcome.root, "adopt");
        self.marks = outcome.marks.active.clone();
        self.marks_newly = outcome.marks.newly;
        self.special_pairs = outcome.marks.special_pairs.clone();
        self.baseline = baseline_of(&outcome.root);
        expanded.prune(&outcome.root);
        self.skipped_files = outcome.stats.skipped_files;
        self.skipped_dirs = outcome.stats.skipped_dirs;
        self.snapshot = Some(Arc::new(outcome));
        self.rev = self.rev.wrapping_add(1);
    }

    /// 清空快照（换路径 / 取消首次载入等）。
    pub(crate) fn clear(&mut self) {
        self.snapshot = None;
        self.rev = self.rev.wrapping_add(1);
    }

    /// 换路径/交换后清历史账（可疑项与基线；人工标记 `special_pairs` 不在此列）。
    pub(crate) fn reset_history(&mut self) {
        self.marks.clear();
        self.baseline.clear();
        self.marks_newly = 0;
    }

    /// 把改过的快照写回（`apply_special_marks` 等就地修改后用；不重算基线/叠层）。
    pub(crate) fn replace_snapshot(&mut self, outcome: TreeOutcome) {
        self.snapshot = Some(Arc::new(outcome));
        self.rev = self.rev.wrapping_add(1);
    }

    /// 诊断支持（P-06 收口）：把基线时间推 N 纳秒（只供 `--diag-touch`，不直接暴露字段写）。
    pub(crate) fn shift_baseline_by(&mut self, rel: &str, delta_ns: i64) {
        for kind in [RowKind::Both, RowKind::ConflictLeft, RowKind::ConflictRight] {
            if let Some(v) = self.baseline.get_mut(&(rel.to_string(), kind)) {
                v.0 = v.0.saturating_sub(delta_ns);
                v.1 = v.1.saturating_sub(delta_ns);
            }
        }
    }

    /// 诊断支持（P-06 收口）：把已登记首疑时间推偏 N 纳秒（`--diag-shift-orig`）。
    pub(crate) fn shift_marks_by(&mut self, rel: &str, delta_ns: i64) {
        for kind in [RowKind::Both, RowKind::ConflictLeft, RowKind::ConflictRight] {
            if let Some(v) = self.marks.get_mut(&(rel.to_string(), kind)) {
                *v = v.saturating_add(delta_ns);
            }
        }
    }

    /// 规则 → 引擎选项的唯一翻译处（读会话规则快照，不读全局设置）。
    pub(crate) fn options(&self, rules: &pc_core::SessionRules) -> TreeOptions {
        TreeOptions {
            scan: ScanOptions {
                case_sensitive_sort: rules.case_sensitive_sort,
                filters: pc_core::filter::FilterRules::from_session(rules),
            },
            judge: JudgeOptions {
                level: JudgeLevel::from_u8(rules.compare_level),
                tolerance_sec: rules.tolerance_sec,
                crc_sample_mb: rules.crc_sample_mb,
            },
            marks: self.marks.clone(),
            baseline: self.baseline.clone(),
            special_pairs: self.special_pairs.clone(),
            verify_cache: if rules.verify_cache {
                Some(self.verify_cache.clone())
            } else {
                None
            },
        }
    }

    /// 收下一次分段刷新的结果（T-06）：替换根 + 合并叠层 + 展开态 prune + 审计 + `rev+1`。
    pub(crate) fn apply_scoped(
        &mut self,
        root: pc_core::Node,
        marks: pc_core::SpecialMarks,
        expanded: &mut Expanded,
    ) -> bool {
        let Some(tree) = self.snapshot.as_mut() else {
            return false;
        };
        let t = Arc::make_mut(tree);
        t.root = root;
        pc_core::audit_tree_strict(&t.root, "refresh_scoped");
        // 叠层：保留仍存在且未被本次触碰的行，并入本次重算出的账。
        let alive: std::collections::HashSet<(String, RowKind)> = {
            let mut set = std::collections::HashSet::new();
            fn walk(n: &pc_core::Node, set: &mut std::collections::HashSet<(String, RowKind)>) {
                for c in &n.children {
                    set.insert((c.rel_path.clone(), c.kind));
                    walk(c, set);
                }
            }
            walk(&t.root, &mut set);
            set
        };
        self.marks.retain(|k, _| alive.contains(k));
        for (k, v) in &marks.active {
            self.marks.insert(k.clone(), *v);
        }
        self.marks_newly = marks.newly;
        self.special_pairs.retain(|k, _| alive.contains(k));
        for (k, v) in &marks.special_pairs {
            self.special_pairs.insert(k.clone(), *v);
        }
        self.baseline = baseline_of(&t.root);
        expanded.prune(&t.root);
        self.rev = self.rev.wrapping_add(1);
        true
    }

    /// 记录一批回填结论（验证阶段）：改树 + 重算冒泡 + 审计 + `rev+1`。
    pub(crate) fn apply_verdict_batch(
        &mut self,
        batch: Vec<(String, RowKind, pc_core::Verdict)>,
    ) -> usize {
        let Some(tree) = self.snapshot.as_mut() else {
            return 0;
        };
        let t = Arc::make_mut(tree);
        let mut pending: HashMap<(String, RowKind), pc_core::Verdict> = batch
            .into_iter()
            .map(|(r, k, v)| ((r, k), v))
            .collect();
        let hit = pc_core::apply_verdicts(&mut t.root, &mut pending);
        pc_core::refresh_tree(&mut t.root);
        pc_core::audit_tree_strict(&t.root, "verify");
        self.rev = self.rev.wrapping_add(1);
        hit
    }

    /// 仅快照序号（开始新一轮扫描/作业时用）。
    pub(crate) fn begin_scan(&mut self, target_level: u8) -> (u64, CancelToken) {
        self.scan.cancel();
        self.verify.cancel();
        let token = CancelToken::new();
        self.scan.token = Some(token.clone());
        self.scan.busy = true;
        self.scan.round = self.scan.round.wrapping_add(1);
        self.scan.target_level = target_level;
        self.scan.reset_progress();
        self.live.reset();
        (self.scan.round, token)
    }

    pub(crate) fn claim_scan(&self, round: u64) -> bool {
        self.scan.busy && self.scan.round == round
    }
}

/// 把建好的树摊成"下一次刷新要用的基线"：行身份 → 两侧修改时间。
///
/// 只看**文件**：目录不参与可疑判定（批量复制会把整棵树误报）。
pub(crate) fn baseline_of(root: &pc_core::Node) -> HashMap<(String, RowKind), (i64, i64)> {
    fn walk(node: &pc_core::Node, out: &mut HashMap<(String, RowKind), (i64, i64)>) {
        for c in &node.children {
            if !c.is_dir {
                let l = c.left.as_ref().map(|e| e.meta.mtime_ns).unwrap_or(0);
                let r = c.right.as_ref().map(|e| e.meta.mtime_ns).unwrap_or(0);
                out.insert((c.rel_path.clone(), c.kind), (l, r));
            }
            walk(c, out);
        }
    }
    let mut out = HashMap::new();
    walk(root, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn begin_scan_resets_and_exposes_round_and_cancel() {
        let mut t = FolderTree::new();
        let (r1, tok1) = t.begin_scan(3);
        assert_eq!(t.scan.target_level, 3);
        assert!(t.claim_scan(r1));
        assert!(!tok1.is_cancelled());
        let (r2, tok2) = t.begin_scan(1);
        assert_ne!(r1, r2);
        assert!(tok1.is_cancelled(), "新扫描顶替旧扫描，旧令牌被立旗");
        assert!(!tok2.is_cancelled());
        assert!(!t.claim_scan(r1), "旧轮次不得再认领");
        assert!(t.claim_scan(r2));
        t.scan.cancel();
        assert!(!t.scan.busy);
        assert!(tok2.is_cancelled());
    }

    #[test]
    fn options_map_session_rules_and_overlays() {
        let mut t = FolderTree::new();
        let rules = pc_core::SessionRules { compare_level: 2, tolerance_sec: 5, crc_sample_mb: 7, verify_cache: false, ..Default::default() };
        t.marks.insert(("a".into(), RowKind::Both), 9);
        t.special_pairs.insert(("b".into(), RowKind::Both), (1, 2));
        let o = t.options(&rules);
        assert_eq!(o.judge.level, JudgeLevel::Crc32);
        assert_eq!(o.judge.tolerance_sec, 5);
        assert_eq!(o.judge.crc_sample_mb, 7);
        assert!(o.verify_cache.is_none(), "缓存开关关掉时不给缓存");
        assert_eq!(o.marks.get(&("a".into(), RowKind::Both)), Some(&9));
        assert_eq!(o.special_pairs.get(&("b".into(), RowKind::Both)), Some(&(1, 2)));
        // 行身份包含 kind：同路径不同 kind 不串。
        assert_eq!(o.marks.get(&("a".into(), RowKind::LeftOnly)), None);
        t.reset_history();
        assert!(t.marks.is_empty() && t.marks_newly == 0);
        assert_eq!(t.special_pairs.len(), 1, "人工标记不随历史清空");
    }

    /// J-01：两条会话的树作业互不影响——A 取消/顶替不改 B 的轮次与令牌。
    #[test]
    fn two_trees_keep_scan_jobs_independent() {
        let mut a = FolderTree::new();
        let mut b = FolderTree::new();
        let (ra, ta) = a.begin_scan(3);
        let (rb, tb) = b.begin_scan(1);
        assert!(a.claim_scan(ra) && b.claim_scan(rb));
        // A 顶替自己的扫描：只取消 A 的旧令牌，B 还在跑、仍可认领。
        let (_ra2, ta2) = a.begin_scan(1);
        assert!(ta.is_cancelled());
        assert!(!ta2.is_cancelled());
        assert!(a.claim_scan(ra) == false, "A 的旧轮次作废");
        assert!(!tb.is_cancelled(), "B 的令牌不受 A 影响");
        assert!(b.claim_scan(rb), "B 仍按自己的轮次认领");
        assert_eq!(b.scan.target_level, 1, "B 的档位权保持自己的值");
        // 关 A（取消作业）不碰 B。
        a.scan.cancel();
        assert!(ta2.is_cancelled(), "取消 A 的在途令牌");
        assert!(a.scan.token.is_none(), "取消后作业清空");
        assert!(!tb.is_cancelled());
        assert!(b.scan.busy, "B 的扫描仍在运行");
    }
}
