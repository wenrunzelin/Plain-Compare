//! **文件夹比较视图纯模型**（T-01 后继 V-01～V-06）：不依赖 gpui、不读盘、不碰会话栈。
//!
//! 每会话一份 `FolderView`（挂在 `CompareDoc` 上）：行表与投影结果、选中/光标、
//! 展开集、视图过滤器、查找/导航/上下文现场、恢复快照（带原因）、按会话滚动偏移、
//! 行内改名纯现场。`CompareDoc` 实现 `Deref<Target=FolderView>`，命令入口照旧转发。

use std::sync::Arc;

use pc_core::{Counts, Expanded, RowKind, ViewFilter};
use pc_core::command::SessionId;

use crate::selection::{Key, SelSide, Selection};

mod batch;
mod nav;
mod rows;
mod target;
pub(crate) use rows::row_from;
pub(crate) use target::{DblTarget, PathRoots};

/// 恢复快照的三种原因（V5 定案）：只有 `Refresh` 才写刷新日志、取消刷新才保留旧表。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RestoreCause {
    Refresh,
    Keep,
    FirstLoad,
}

/// 刷新后要贴回去的现场（按会话一份）。
#[derive(Clone)]
pub(crate) struct PendingRestore {
    pub session: SessionId,
    pub cause: RestoreCause,
    pub items: Vec<(Key, SelSide)>,
    pub cursor: Option<Key>,
    pub scroll: f32,
}

/// 行内改名纯现场（V-1 视图侧）：不含任何 gpui 控件；按行身份判断编辑行是否还在。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InlineRename {
    pub row_key: (String, RowKind),
    /// 目标侧（0 = 名字 0 侧，1 = 名字 1 侧）。
    pub side: usize,
    pub is_dir: bool,
    /// 原名（提交时判断"根本没改"）。
    pub seed: String,
    pub editing: bool,
}

impl InlineRename {
    pub(in crate::folder) fn new(rel: &str, kind: RowKind, side: usize, is_dir: bool, seed: &str) -> Self {
        Self {
            row_key: (rel.to_string(), kind),
            side,
            is_dir,
            seed: seed.to_string(),
            editing: true,
        }
    }

    /// 编辑中的行是否还在当前行表/快照里（按行身份）。
    pub(in crate::folder) fn still_present(&self, rows: &[crate::table::RowVM]) -> bool {
        rows.iter().any(|r| {
            r.rel_path == self.row_key.0 && r.row_kind == self.row_key.1 && !r.rel_path.is_empty()
        })
    }
}

/// 回车确认的意图（M1）：Shell 据此决定是否转展开/折叠，视图不自己调动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConfirmIntent {
    /// 已选中的目录 → 展开/折叠这一行。
    Toggle(usize),
    /// 未选中的行 → 已按目标侧单选（Shell 只需重绘）。
    Select,
    /// 已选中的文件 → 什么也不做。
    None,
}

/// 每会话视图模型。
pub(crate) struct FolderView {
    pub(in crate::folder) rows: Arc<Vec<crate::table::RowVM>>,
    pub(in crate::folder) expanded: Expanded,
    pub(in crate::folder) filter: ViewFilter,
    pub(in crate::folder) counts: Counts,
    pub(in crate::folder) sel: Selection,
    pub(in crate::folder) sel_sum_cache: std::cell::Cell<(u64, usize, u64)>,
    pub(in crate::folder) dummy: bool,
    pub(in crate::folder) first_sel_done: bool,
    pub(in crate::folder) last_select: Option<(&'static str, &'static str, usize, usize)>,
    // V1 现场（每会话）
    pub(in crate::folder) find_query: String,
    pub(in crate::folder) find_nav: Option<Key>,
    pub(in crate::folder) diff_nav: Option<Key>,
    pub(in crate::folder) ctx_row: Option<usize>,
    pub(in crate::folder) find_focus_pending: bool,
    // V5 恢复快照与滚动（每会话）
    pub(in crate::folder) pending_restore: Option<PendingRestore>,
    pub(in crate::folder) scroll_offset: f32,
    // V6 行内改名纯现场
    pub(in crate::folder) inline_rename: Option<InlineRename>,
}

impl Default for FolderView {
    fn default() -> Self {
        Self::new()
    }
}

impl FolderView {
    pub(in crate::folder) fn new() -> Self {
        Self {
            rows: Arc::new(Vec::new()),
            expanded: Expanded::default(),
            filter: ViewFilter::All,
            counts: Counts::default(),
            sel: Selection::default(),
            sel_sum_cache: std::cell::Cell::new((0, 0, 0)),
            dummy: false,
            first_sel_done: false,
            last_select: None,
            find_query: String::new(),
            find_nav: None,
            diff_nav: None,
            ctx_row: None,
            find_focus_pending: false,
            pending_restore: None,
            scroll_offset: 0.0,
            inline_rename: None,
        }
    }

    /// 行批落地的两态（V-03 / 约束 #12）：`Full` 为默认全量替换/追加；
    /// `Delta` 预留给后续性能项（接口存在、启用前须过等价测试，当前与 Full 同路径）。
    pub(in crate::folder) fn apply_rows(&mut self, mut batch: Vec<crate::table::RowVM>, counts: Option<Counts>, replace: bool, verifying: bool) {
        if verifying {
            for r in batch.iter_mut() {
                r.unverified = r.rel.is_same();
            }
        }
        if replace {
            self.rows = Arc::new(batch);
        } else {
            let mut next = Vec::with_capacity(self.rows.len() + batch.len());
            next.extend_from_slice(&self.rows);
            next.append(&mut batch);
            self.rows = Arc::new(next);
        }
        if let Some(c) = counts {
            self.counts = c;
            self.dummy = false;
        }
    }

    // ---- 选择与光标（M1：判定归视图；Shell 只管通知/滚行/分派）----

    /// 鼠标点一行（旧栈 `SelectRowAt`）：行 + 侧 + 连选/切换修饰键。
    pub(in crate::folder) fn click_at(&mut self, index: usize, side: SelSide, ctrl: bool, shift: bool) {
        let rows = self.rows.clone();
        self.sel.click(&rows, index, side, ctrl, shift);
    }

    /// 右键命中一行：**已在选中集且没按修饰键 → 一个字都不动**；否则按 `click_at` 处理。
    /// 返回是否动了选中/光标（`false` = 保持原样）。
    pub(in crate::folder) fn ctx_hit(&mut self, index: usize, side: SelSide, ctrl: bool, shift: bool) -> bool {
        let already = self
            .rows
            .get(index)
            .and_then(|r| self.sel.side_of(r))
            .is_some();
        if already && !ctrl && !shift {
            return false;
        }
        self.click_at(index, side, ctrl, shift);
        true
    }

    /// `←` / `→`：把光标行切到同一行的另一侧（选中集不动）。
    /// 目标侧这一行是占位 → 不切（返回 `false`）；还没有光标 → 先落第一行再定侧。
    pub(in crate::folder) fn switch_target_side(&mut self, side: SelSide) -> bool {
        let rows = self.rows.clone();
        match self.sel.cursor_index(&rows) {
            Some(i) => {
                if !rows[i].present(side.is_left()) {
                    return false;
                }
                self.sel.set_target_side(side);
                true
            }
            None => {
                if rows.is_empty() {
                    return false;
                }
                self.sel.move_cursor(&rows, 0);
                self.sel.set_target_side(side);
                true
            }
        }
    }

    /// 回车确认的三分支：未选中 → 单选；已选中目录 → 展开/折叠意图；已选中文件 → 无动作。
    pub(in crate::folder) fn confirm_intent(&mut self) -> ConfirmIntent {
        let rows = self.rows.clone();
        let Some(i) = self.sel.cursor_index(&rows) else {
            return ConfirmIntent::None;
        };
        let row = &rows[i];
        let already = self.sel.side_of(row) == Some(self.sel.target_side());
        if already {
            return if row.is_dir {
                ConfirmIntent::Toggle(i)
            } else {
                ConfirmIntent::None
            };
        }
        let side = self.sel.target_side();
        self.sel.click(&rows, i, side, false, false);
        ConfirmIntent::Select
    }

    /// 键盘上下移动**光标**（只换光标持有者，选中一个字不动），返回新行号。
    pub(in crate::folder) fn move_cursor(&mut self, delta: i32) -> Option<usize> {
        let rows = self.rows.clone();
        self.sel.move_cursor(&rows, delta)
    }

    /// `Ctrl+A`：全选目标侧的**可见行**（地基，不是算法选择）。
    pub(in crate::folder) fn select_all_visible(&mut self) {
        let rows = self.rows.clone();
        self.sel.select_all_side(&rows);
    }

    /// 首次投影落地后把光标落在第一行（**只给一次**、不写选中集）。
    /// 返回是否真的放了（`false` = 已给过或没有行）。
    pub(in crate::folder) fn first_cursor_once(&mut self) -> bool {
        if self.first_sel_done || self.rows.is_empty() {
            return false;
        }
        self.first_sel_done = true;
        let rows = self.rows.clone();
        self.sel.move_cursor(&rows, 0);
        true
    }

    // ---- 展开与折叠（M2：展开集判定归视图；Shell 只管起投影/滚动/重绘）----

    /// 展开所有**有子项的目录**（工具栏「展开」/ 菜单「展开所有」）。
    pub(in crate::folder) fn expand_all_dirs(&mut self, root: &pc_core::Node) {
        self.expanded.expand_all(root);
    }

    /// 全部收起。
    pub(in crate::folder) fn collapse_all_dirs(&mut self) {
        self.expanded.collapse_all();
    }

    /// 展开 / 折叠右键点中的那一支：目录 = 它自己；文件 = 父目录；顶层文件不做
    /// （父是根，展开根等于全部展开）。返回是否真动了展开集。
    pub(in crate::folder) fn toggle_subtree_at(
        &mut self,
        row: usize,
        root: &pc_core::Node,
        expand: bool,
    ) -> bool {
        let Some(r) = self.rows.get(row) else {
            return false;
        };
        let rel = if r.is_dir {
            r.rel_path.clone()
        } else {
            match r.rel_path.rsplit_once('/') {
                Some((parent, _)) => parent.to_string(),
                None => return false,
            }
        };
        let Some(node) = pc_core::find_node(root, &rel) else {
            return false;
        };
        if expand {
            self.expanded.expand_subtree(node);
        } else {
            self.expanded.collapse_subtree(node);
        }
        true
    }

    /// 翻转展平后第 `index` 行的展开态（只改展开集，**不重算行**——投影由调用方决定
    /// 同步还是后台）。返回翻的是哪一行 `(rel_path, kind)`；点在没有子项的行上返回 `None`。
    pub(in crate::folder) fn toggle_row_at(
        &mut self,
        index: usize,
        root: &pc_core::Node,
    ) -> Option<(String, RowKind)> {
        let target = {
            let flat = pc_core::flatten(root, &self.expanded, self.filter);
            flat.get(index)
                .filter(|r| r.has_children)
                .map(|r| (r.node.rel_path.clone(), r.node.kind))
        };
        let (rel_path, kind) = target?;
        self.expanded.toggle_at(&rel_path, kind);
        Some((rel_path, kind))
    }

    /// 恢复快照因行表变化而失效（行消失）时收掉未提交的行内改名（V6）。
    pub(in crate::folder) fn drop_rename_if_gone(&mut self) -> bool {
        let gone = self
            .inline_rename
            .as_ref()
            .is_some_and(|r| !r.still_present(&self.rows));
        if gone {
            self.inline_rename = None;
        }
        gone
    }
}


// ---------- 域外（session/text/foundation）只经这些方法读/改视图现场 ----------
impl FolderView {
    pub(in crate::folder) fn rows(&self) -> &std::sync::Arc<Vec<crate::table::RowVM>> {
        &self.rows
    }

    pub(in crate::folder) fn rows_mut(&mut self) -> &mut std::sync::Arc<Vec<crate::table::RowVM>> {
        &mut self.rows
    }

    pub(in crate::folder) fn expanded(&self) -> &pc_core::Expanded {
        &self.expanded
    }

    pub(in crate::folder) fn expanded_mut(&mut self) -> &mut pc_core::Expanded {
        &mut self.expanded
    }

    pub(in crate::folder) fn filter(&self) -> pc_core::ViewFilter {
        self.filter
    }

    pub(in crate::folder) fn counts(&self) -> &pc_core::Counts {
        &self.counts
    }

    pub(in crate::folder) fn sel(&self) -> &Selection {
        &self.sel
    }

    pub(in crate::folder) fn sel_mut(&mut self) -> &mut Selection {
        &mut self.sel
    }

    pub(in crate::folder) fn dummy(&self) -> bool {
        self.dummy
    }

    pub(in crate::folder) fn last_select(&self) -> Option<(&'static str, &'static str, usize, usize)> {
        self.last_select
    }

    pub(in crate::folder) fn scroll_offset(&self) -> f32 {
        self.scroll_offset
    }

    pub(in crate::folder) fn set_scroll_offset(&mut self, v: f32) {
        self.scroll_offset = v;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::RowVM;

    #[test]
    fn apply_rows_full_replace_append_counts_and_unverified() {
        let mut v = FolderView::new();
        let c1 = Counts { total: 2, same: 2, ..Default::default() };
        v.apply_rows(vec![RowVM::dummy(0), RowVM::dummy(1)], Some(c1), true, true);
        assert_eq!(v.rows.len(), 2);
        assert_eq!(v.counts.total, 2);
        for r in v.rows.iter() {
            assert_eq!(r.unverified, r.rel.is_same(), "verifying 批把相同行标未校验");
        }
        // 追加批不带 Counts：行数增长，计数保持，不重标 unverified。
        v.apply_rows(vec![RowVM::dummy(5)], None, false, false);
        assert_eq!(v.rows.len(), 3);
        assert_eq!(v.counts.total, 2);
        assert!(!v.rows[2].unverified);
        // 新一批 Full（首标记替换）：整表替换 + 末批计数落地。
        let c2 = Counts { total: 1, diff: 1, ..Default::default() };
        v.apply_rows(vec![RowVM::dummy(7)], Some(c2), true, false);
        assert_eq!(v.rows.len(), 1);
        assert_eq!(v.counts.total, 1);
        assert!(!v.dummy);
    }

    #[test]
    fn inline_rename_is_pure_state_and_drops_when_row_gone() {
        let mut v = FolderView::new();
        v.apply_rows(vec![RowVM::dummy(0), RowVM::dummy(1)], None, true, false);
        v.inline_rename = Some(InlineRename::new("file_000000.txt", RowKind::Both, 1, false, "file_000000.txt"));
        assert!(!v.drop_rename_if_gone(), "编辑行还在行表里 → 保留");
        // 换过滤/折叠后该行不可见（行表里没有它）→ 收掉未提交改名。
        v.apply_rows(vec![RowVM::dummy(2)], None, true, false);
        assert!(v.drop_rename_if_gone(), "行消失即收掉");
        assert!(v.inline_rename.is_none());
    }

    #[test]
    fn inline_rename_matches_row_identity_not_rel_only() {
        let rows = vec![RowVM::dummy(0)];
        // 名字对、行类别不对 → 不是同一行（冲突拆行时同名不同 kind）。
        let wrong_kind = InlineRename::new("file_000000.txt", RowKind::LeftOnly, 0, false, "x");
        assert!(!wrong_kind.still_present(&rows));
        // 空 rel 的占位行不算任何改名目标。
        let empty = InlineRename::new("", RowKind::Both, 0, false, "");
        assert!(!empty.still_present(&rows));
        // 同 rel + 同 kind 才算还在。
        let same = InlineRename::new("file_000000.txt", RowKind::Both, 1, false, "x");
        assert!(same.still_present(&rows));
    }

    #[test]
    fn each_session_view_holds_its_own_scene() {
        let mut a = FolderView::new();
        let mut b = FolderView::new();
        a.find_query = "alpha".into();
        a.diff_nav = Some(crate::selection::Key::of(&RowVM::dummy(0)));
        a.ctx_row = Some(3);
        a.pending_restore = Some(PendingRestore {
            session: SessionId::FIRST,
            cause: RestoreCause::Refresh,
            items: Vec::new(),
            cursor: None,
            scroll: 42.0,
        });
        b.find_query = "beta".into();
        assert_eq!(a.find_query, "alpha");
        assert_eq!(b.find_query, "beta");
        assert!(b.diff_nav.is_none() && b.ctx_row.is_none() && b.pending_restore.is_none());
        assert_eq!(a.pending_restore.as_ref().unwrap().cause, RestoreCause::Refresh);
        assert_eq!(a.pending_restore.as_ref().unwrap().scroll, 42.0);
    }

    // ---- M1：选择与光标（纯视图判定）----

    fn view_with(rows: Vec<RowVM>) -> FolderView {
        let mut v = FolderView::new();
        v.apply_rows(rows, None, true, false);
        v
    }

    #[test]
    fn m1_click_shift_ctrl_and_side_guard() {
        // 行：0=Both 目录、1=Both 文件、2=LeftOnly 文件、3=RightOnly 文件
        let mut v = view_with(vec![RowVM::dummy(0), RowVM::dummy(1), RowVM::dummy(7), RowVM::dummy(8)]);
        v.click_at(1, SelSide::Left, false, false);
        assert_eq!(v.sel.len(), 1);
        assert_eq!(v.sel.side_of(&v.rows[1]), Some(SelSide::Left));
        assert_eq!(v.sel.target_side(), SelSide::Left);

        // 普通点击另一行：清空后只选这一行。
        v.click_at(3, SelSide::Right, false, false);
        assert_eq!(v.sel.side_of(&v.rows[3]), Some(SelSide::Right));
        assert_eq!(v.sel.len(), 1);

        // Shift 连选：0..=2 里目标侧有项的选中（三行左侧都有项）。
        v.click_at(0, SelSide::Left, false, false);
        v.click_at(2, SelSide::Left, false, true);
        assert_eq!(v.sel.len(), 3);

        // Ctrl 再点已选行：取消选中（不动其他选中）。
        v.click_at(2, SelSide::Left, true, false);
        assert_eq!(v.sel.len(), 2);

        // 点占位侧：光标落行、但不选（单侧护栏）。
        v.click_at(3, SelSide::Left, false, false);
        assert_eq!(v.sel.side_of(&v.rows[3]), None);
        assert_eq!(v.sel.len(), 0);
        assert_eq!(v.sel.cursor_index(&v.rows), Some(3));
    }

    #[test]
    fn m1_ctx_hit_three_rules() {
        let mut v = view_with(vec![RowVM::dummy(0), RowVM::dummy(1), RowVM::dummy(7)]);
        v.click_at(1, SelSide::Left, false, false);

        // 规则 1：点中的行已在选中集里且无修饰键 → 一个字都不动。
        assert!(!v.ctx_hit(1, SelSide::Left, false, false));
        assert_eq!(v.sel.len(), 1);
        assert_eq!(v.sel.side_of(&v.rows[1]), Some(SelSide::Left));

        // 规则 2：不在选中集里 → 该行成为选中项，原来那批释放。
        assert!(v.ctx_hit(2, SelSide::Left, false, false));
        assert_eq!(v.sel.len(), 1);
        assert_eq!(v.sel.side_of(&v.rows[2]), Some(SelSide::Left));

        // 规则 3：按住 Ctrl → 走切换（从选中集里去掉）。
        assert!(v.ctx_hit(2, SelSide::Left, true, false));
        assert_eq!(v.sel.len(), 0);
    }

    #[test]
    fn m1_switch_side_placeholder_and_first_cursor() {
        let mut v = view_with(vec![RowVM::dummy(0), RowVM::dummy(1), RowVM::dummy(7)]);
        // LeftOnly 行：目标侧切换去右侧 = 占位 → 不切。
        v.click_at(2, SelSide::Left, false, false);
        assert!(!v.switch_target_side(SelSide::Right));
        assert_eq!(v.sel.target_side(), SelSide::Left);

        // 两侧都有项：可以切，选中集一个字不动。
        v.click_at(0, SelSide::Left, false, false);
        assert!(v.switch_target_side(SelSide::Right));
        assert_eq!(v.sel.target_side(), SelSide::Right);
        assert_eq!(v.sel.side_of(&v.rows[0]), Some(SelSide::Left));

        // 还没有光标：先落第一行再定侧。
        let mut fresh = view_with(vec![RowVM::dummy(0), RowVM::dummy(1)]);
        assert!(fresh.switch_target_side(SelSide::Right));
        assert_eq!(fresh.sel.cursor_index(&fresh.rows), Some(0));
        assert_eq!(fresh.sel.target_side(), SelSide::Right);

        // 空行表：不切也不 panic。
        let mut empty = FolderView::new();
        assert!(!empty.switch_target_side(SelSide::Left));
        assert_eq!(empty.move_cursor(1), None);
    }

    #[test]
    fn m1_confirm_intent_three_branches() {
        let mut v = view_with(vec![RowVM::dummy(0), RowVM::dummy(1)]);
        assert_eq!(v.confirm_intent(), ConfirmIntent::None, "没有光标 → 无动作");

        // 未选中 → 单选。
        v.move_cursor(0);
        assert_eq!(v.confirm_intent(), ConfirmIntent::Select);
        assert_eq!(v.sel.side_of(&v.rows[0]), Some(v.sel.target_side()));
        // 已选中 + 目录 → 展开/折叠意图。
        assert_eq!(v.confirm_intent(), ConfirmIntent::Toggle(0));

        // 文件：未选中 → 单选；已选中 → 无动作（再点一次没有意义）。
        v.move_cursor(1);
        assert_eq!(v.confirm_intent(), ConfirmIntent::Select);
        assert_eq!(v.sel.side_of(&v.rows[1]), Some(v.sel.target_side()));
        assert_eq!(v.confirm_intent(), ConfirmIntent::None);
    }

    #[test]
    fn m1_first_cursor_once_and_select_all() {
        let mut v = FolderView::new();
        assert!(!v.first_cursor_once(), "空行表不落光标");
        v.apply_rows(
            vec![RowVM::dummy(0), RowVM::dummy(1), RowVM::dummy(7)],
            None,
            true,
            false,
        );
        assert!(v.first_cursor_once());
        assert_eq!(v.sel.cursor_index(&v.rows), Some(0));
        assert_eq!(v.sel.len(), 0, "只落光标、不写选中集");
        assert!(!v.first_cursor_once(), "只给一次");

        // Ctrl+A：目标侧可见行全选（含目录行、占位侧不选）。
        v.select_all_visible();
        assert_eq!(v.sel.len(), 3);

        // 目标侧切到右：LeftOnly 行右侧是占位 → 不被选中。
        let mut v2 = view_with(vec![RowVM::dummy(0), RowVM::dummy(7)]);
        v2.sel.set_target_side(SelSide::Right);
        v2.select_all_visible();
        assert_eq!(v2.sel.len(), 1);
        assert_eq!(v2.sel.side_of(&v2.rows[0]), Some(SelSide::Right));
    }

    // ---- M2：展开与折叠（纯视图判定）----

    /// 最小假文件系统：左右各有一个目录 `sub`（含 x.txt / y.txt）和一个文件 `a.txt`。
    struct TreeFs;
    impl pc_core::FileSystem for TreeFs {
        fn impl_name(&self) -> &'static str {
            "test"
        }
        fn exists(&self, path: &str) -> bool {
            path == "L" || path == "R" || path.starts_with("L/") || path.starts_with("R/")
        }
        fn size(&self, _path: &str) -> Option<u64> {
            None
        }
        fn list_names(&self, dir: &str) -> Vec<String> {
            self.list_entries(dir).into_iter().map(|e| e.name).collect()
        }
        fn list_entries(&self, dir: &str) -> Vec<pc_core::RawEntry> {
            let mk = |name: &str, is_dir: bool| pc_core::RawEntry {
                name: name.to_string(),
                meta: pc_core::EntryMeta {
                    is_dir,
                    size: 0,
                    mtime_ns: 1,
                },
            };
            match dir {
                "L" | "R" => vec![mk("sub", true), mk("a.txt", false)],
                "L/sub" | "R/sub" => vec![mk("x.txt", false), mk("y.txt", false)],
                _ => Vec::new(),
            }
        }
    }

    struct NoHash;
    impl pc_core::ContentHash for NoHash {
        fn crc32(&self, _path: &str, _sample_mb: u32) -> pc_core::HashOutcome {
            pc_core::HashOutcome::unreadable()
        }
        fn md5(&self, _path: &str) -> pc_core::HashOutcome {
            pc_core::HashOutcome::unreadable()
        }
    }

    fn sample_tree() -> pc_core::Node {
        let fs = TreeFs;
        pc_core::build_tree(&fs, "L", "R", &pc_core::TreeOptions::default(), &NoHash).root
    }

    fn rows_of(root: &pc_core::Node, v: &FolderView) -> Vec<RowVM> {
        pc_core::flatten(root, &v.expanded, v.filter)
            .iter()
            .map(crate::compare::row_from)
            .collect()
    }

    #[test]
    fn m2_expand_and_collapse_all_updates_expanded_set() {
        let root = sample_tree();
        let mut v = FolderView::new();
        assert_eq!(pc_core::flatten(&root, &v.expanded, v.filter).len(), 2, "初始只有顶层两行");
        v.expand_all_dirs(&root);
        assert_eq!(
            pc_core::flatten(&root, &v.expanded, v.filter).len(),
            4,
            "展开 sub 后多出 x/y"
        );
        v.collapse_all_dirs();
        assert_eq!(pc_core::flatten(&root, &v.expanded, v.filter).len(), 2);
    }

    #[test]
    fn m2_toggle_row_at_flips_only_rows_with_children() {
        let root = sample_tree();
        let mut v = FolderView::new();
        // 第 0 行是目录 sub → 翻转，并报出是哪一行。
        assert_eq!(v.toggle_row_at(0, &root), Some(("sub".to_string(), RowKind::Both)));
        assert_eq!(pc_core::flatten(&root, &v.expanded, v.filter).len(), 4);
        // 再翻一次 → 收回去。
        assert_eq!(v.toggle_row_at(0, &root), Some(("sub".to_string(), RowKind::Both)));
        assert_eq!(pc_core::flatten(&root, &v.expanded, v.filter).len(), 2);
        // 文件行（无子项）不翻；越界不翻。
        assert_eq!(v.toggle_row_at(1, &root), None);
        assert_eq!(v.toggle_row_at(99, &root), None);
        assert_eq!(pc_core::flatten(&root, &v.expanded, v.filter).len(), 2);
    }

    #[test]
    fn m2_toggle_subtree_object_rules() {
        let root = sample_tree();
        let mut v = FolderView::new();
        let rows = rows_of(&root, &v);
        v.apply_rows(rows, None, true, false);
        // 顶层文件 a.txt（第 1 行）→ 父是根，不做。
        assert!(!v.toggle_subtree_at(1, &root, true));
        assert_eq!(pc_core::flatten(&root, &v.expanded, v.filter).len(), 2);
        // 目录 sub（第 0 行）→ 展开它自己那一支。
        assert!(v.toggle_subtree_at(0, &root, true));
        assert_eq!(pc_core::flatten(&root, &v.expanded, v.filter).len(), 4);
        // 重点到子文件 x.txt（展平后第 1 行）→ 对象是父目录 sub → 折叠整支。
        let rows = rows_of(&root, &v);
        v.apply_rows(rows, None, true, false);
        assert!(v.toggle_subtree_at(1, &root, false));
        assert_eq!(pc_core::flatten(&root, &v.expanded, v.filter).len(), 2);
        // 越界 / 无效行 → false。
        assert!(!v.toggle_subtree_at(99, &root, true));
    }

    // ---- M3：差异导航与跳转落点（纯视图判定）----

    /// 带差异的假文件系统：
    /// 顶层 `left.txt`（左独有）、`right.txt`（右独有）、`same.txt`（两侧相同）；
    /// `sub/` 下 `a.txt` 相同、`only_l_nested.txt` 左独有（折叠时被藏住的差异）。
    struct DiffFs;
    impl pc_core::FileSystem for DiffFs {
        fn impl_name(&self) -> &'static str {
            "diff-test"
        }
        fn exists(&self, path: &str) -> bool {
            path == "L" || path == "R" || path.starts_with("L/") || path.starts_with("R/")
        }
        fn size(&self, _path: &str) -> Option<u64> {
            None
        }
        fn list_names(&self, dir: &str) -> Vec<String> {
            self.list_entries(dir).into_iter().map(|e| e.name).collect()
        }
        fn list_entries(&self, dir: &str) -> Vec<pc_core::RawEntry> {
            let mk = |name: &str, is_dir: bool| pc_core::RawEntry {
                name: name.to_string(),
                meta: pc_core::EntryMeta {
                    is_dir,
                    size: if is_dir { 0 } else { 3 },
                    mtime_ns: 1,
                },
            };
            match dir {
                "L" => vec![mk("sub", true), mk("left.txt", false), mk("same.txt", false)],
                "R" => vec![mk("sub", true), mk("right.txt", false), mk("same.txt", false)],
                "L/sub" => vec![mk("a.txt", false), mk("only_l_nested.txt", false)],
                "R/sub" => vec![mk("a.txt", false)],
                _ => Vec::new(),
            }
        }
    }

    fn sample_diff_tree() -> pc_core::Node {
        let fs = DiffFs;
        pc_core::build_tree(&fs, "L", "R", &pc_core::TreeOptions::default(), &NoHash).root
    }

    #[test]
    fn m3_diff_step_wraps_and_handles_empty() {
        let root = sample_diff_tree();
        let mut v = FolderView::new();

        // 空命中集：两侧全相同的树 → hit=None、不环绕。
        let same_root = sample_tree();
        let empty = v.diff_step(&same_root, ViewFilter::All, false);
        assert!(empty.hit.is_none() && !empty.wrapped);

        v.expand_all_dirs(&root);
        let rows = rows_of(&root, &v);
        let hits: Vec<(String, RowKind)> = pc_core::collect_differences(&root, ViewFilter::All)
            .into_iter()
            .map(|n| (n.rel_path.clone(), n.kind))
            .collect();
        assert_eq!(hits.len(), 3, "left.txt / right.txt / sub/only_l_nested.txt");
        let key_of = |rel: &str, kind: RowKind| {
            crate::selection::Key::of(
                rows.iter()
                    .find(|r| r.rel_path == rel && r.row_kind == kind)
                    .expect("命中项应在展开后的行集里"),
            )
        };

        // 没有落点：前进从第一项起，不报环绕；后退从末项起。
        let s = v.diff_step(&root, ViewFilter::All, false);
        assert_eq!(s.hit.as_ref().unwrap().0, hits[0].0);
        assert!(!s.wrapped);
        let s = v.diff_step(&root, ViewFilter::All, true);
        assert_eq!(s.hit.as_ref().unwrap().0, hits[2].0);
        assert!(!s.wrapped);

        // 落在末项再前进：回到第一项并报环绕。
        let (r2, k2) = hits[2].clone();
        v.diff_nav = Some(key_of(&r2, k2));
        let s = v.diff_step(&root, ViewFilter::All, false);
        assert_eq!(s.hit.as_ref().unwrap().0, hits[0].0);
        assert!(s.wrapped);

        // 落在第一项再后退：回到末项并报环绕。
        let (r0, k0) = hits[0].clone();
        v.diff_nav = Some(key_of(&r0, k0));
        let s = v.diff_step(&root, ViewFilter::All, true);
        assert_eq!(s.hit.as_ref().unwrap().0, hits[2].0);
        assert!(s.wrapped);
    }

    #[test]
    fn m3_reveal_path_brings_hidden_hit_into_rows() {
        let root = sample_diff_tree();
        let mut v = FolderView::new();
        // 收起时嵌套差异不在行集里（集合来自整棵树，不受折叠影响）。
        let rows = rows_of(&root, &v);
        assert!(rows.iter().all(|r| r.rel_path != "sub/only_l_nested.txt"));
        // 展开祖先后它进入行集。
        v.reveal_path(&root, "sub/only_l_nested.txt");
        let rows = rows_of(&root, &v);
        assert!(rows.iter().any(|r| r.rel_path == "sub/only_l_nested.txt"));
    }

    #[test]
    fn m3_place_jump_switches_side_for_placeholder_and_spots() {
        let root = sample_diff_tree();
        let mut v = FolderView::new();
        v.expand_all_dirs(&root);
        let rows = rows_of(&root, &v);
        v.apply_rows(rows, None, true, false);

        // 目标侧在右；跳到左独有行（右侧占位）→ 自动切到有内容的左侧并 spot 选中。
        v.sel.set_target_side(SelSide::Right);
        let place = v.place_jump("left.txt", RowKind::LeftOnly, None).expect("找到行");
        assert!(v.sel.target_side().is_left(), "占位侧不落，切到有内容的一侧");
        let row = &v.rows[place.index];
        assert_eq!(row.rel_path, "left.txt");
        assert_eq!(place.key, crate::selection::Key::of(row));
        assert_eq!(v.sel.side_of(row), Some(SelSide::Left));
        assert_eq!(v.sel.cursor_index(&v.rows), Some(place.index));

        // 两侧都有项的行：保持用户原目标侧（右）；spot 只替换上一个落点。
        v.sel.set_target_side(SelSide::Right);
        let place2 = v
            .place_jump("same.txt", RowKind::Both, Some(&place.key))
            .expect("找到行");
        assert_eq!(v.sel.target_side(), SelSide::Right, "两侧都有项不擅自改侧");
        assert_eq!(v.sel.side_of(&v.rows[place2.index]), Some(SelSide::Right));
        assert_eq!(v.sel.side_of(&v.rows[place.index]), None, "上一个落点被替换掉");

        // 找不到目标行 → None 且不动光标。
        let cur_before = v.sel.cursor_index(&v.rows);
        assert!(v.place_jump("nope.txt", RowKind::Both, None).is_none());
        assert_eq!(v.sel.cursor_index(&v.rows), cur_before);
    }

    // ---- M4：查找步进（纯视图判定）----

    #[test]
    fn m4_find_step_from_first_repeat_and_wrap() {
        let root = sample_diff_tree();
        let mut v = FolderView::new();
        v.expand_all_dirs(&root);
        let rows = rows_of(&root, &v);
        // "t.txt" 命中 left.txt 与 right.txt 两项（same.txt / a.txt / nested 不命中）。
        let hits: Vec<(String, RowKind)> =
            pc_core::collect_by_name(&root, ViewFilter::All, "t.txt")
                .into_iter()
                .map(|n| (n.rel_path.clone(), n.kind))
                .collect();
        assert_eq!(hits.len(), 2);
        let key_of = |rel: &str, kind: RowKind| {
            crate::selection::Key::of(
                rows.iter()
                    .find(|r| r.rel_path == rel && r.row_kind == kind)
                    .expect("命中项应在展开后的行集里"),
            )
        };

        // from_first：从第一项起，不报环绕（前进 / 后退皆然，且优先于旧 find_nav）。
        let (r1, k1) = hits[1].clone();
        v.find_nav = Some(key_of(&r1, k1));
        let s = v.find_step(&root, ViewFilter::All, "t.txt", false, true);
        assert_eq!(s.hit.as_ref().unwrap().0, hits[0].0);
        assert!(!s.wrapped);
        let s = v.find_step(&root, ViewFilter::All, "t.txt", true, true);
        assert_eq!(s.hit.as_ref().unwrap().0, hits[1].0);
        assert!(!s.wrapped);

        // 接着上一次落点：末项再前进 → 回第一项并报环绕。
        let s = v.find_step(&root, ViewFilter::All, "t.txt", false, false);
        assert_eq!(s.hit.as_ref().unwrap().0, hits[0].0);
        assert!(s.wrapped);
        // 首项再后退 → 回末项并报环绕。
        let (r0, k0) = hits[0].clone();
        v.find_nav = Some(key_of(&r0, k0));
        let s = v.find_step(&root, ViewFilter::All, "t.txt", true, false);
        assert_eq!(s.hit.as_ref().unwrap().0, hits[1].0);
        assert!(s.wrapped);

        // 失效的 find_nav（不在命中集里）→ 当没有落点，前进从第一项起。
        let same_row = rows.iter().find(|r| r.rel_path == "same.txt").unwrap();
        v.find_nav = Some(crate::selection::Key::of(same_row));
        let s = v.find_step(&root, ViewFilter::All, "t.txt", false, false);
        assert_eq!(s.hit.as_ref().unwrap().0, hits[0].0);
        assert!(!s.wrapped);

        // 无命中 → hit=None。
        let s = v.find_step(&root, ViewFilter::All, "zzz", false, true);
        assert!(s.hit.is_none() && !s.wrapped);

        // 命中集来自整棵树：折叠着的嵌套命中仍能找到（展开由跳转负责）。
        let collapsed = FolderView::new();
        let s = collapsed.find_step(&root, ViewFilter::All, "only_l", false, true);
        assert_eq!(s.hit.as_ref().unwrap().0, "sub/only_l_nested.txt");
    }

    #[test]
    fn m4_find_text_from_prefers_nonempty_box() {
        let mut v = FolderView::new();
        v.find_query = " alpha ".into();
        assert_eq!(v.find_text_from(Some("  beta ")), "beta", "框里有字用框");
        assert_eq!(v.find_text_from(Some("   ")), "alpha", "框全空白 → 用上次提交");
        assert_eq!(v.find_text_from(None), "alpha");
        v.find_query = String::new();
        assert_eq!(v.find_text_from(Some("  ")), "");
        assert_eq!(v.find_text_from(None), "");
    }

    // ---- M5：双击成对判定 / 右键目标解析（纯视图判定）----

    #[test]
    fn m5_dbl_click_target_classifies_dir_pair_and_not_pair() {
        let mut rows = vec![
            RowVM::dummy(0), // 目录行（两侧都有）
            RowVM::dummy(1), // 两侧都是文件
            RowVM::dummy(7), // 左侧独有（右侧占位）
            RowVM::dummy(2), // 改成左侧是目录（冲突拆行）
            RowVM::dummy(3), // 改成右侧占位
        ];
        rows[3].left_is_dir = true;
        rows[4].right_disp = pc_core::SideDisp::None;
        let v = view_with(rows);
        assert_eq!(v.dbl_click_target(0), DblTarget::Dir);
        assert_eq!(
            v.dbl_click_target(1),
            DblTarget::Pair {
                rel_path: "file_000001.txt".to_string()
            }
        );
        assert_eq!(v.dbl_click_target(2), DblTarget::NotPair, "单侧占位");
        assert_eq!(v.dbl_click_target(3), DblTarget::NotPair, "一侧是目录");
        assert_eq!(v.dbl_click_target(4), DblTarget::NotPair, "右侧占位");
        assert_eq!(v.dbl_click_target(99), DblTarget::NotPair, "越界");
    }

    #[test]
    fn m5_ctx_target_resolution_rules() {
        let mut rows = vec![
            RowVM::dummy(0), // 目录，两侧都有
            RowVM::dummy(1), // 普通文件，两侧都有
            RowVM::dummy(7), // 左侧独有
            RowVM::dummy(8), // 右侧独有
            RowVM::dummy(2), // 右侧同名冲突（用 right_name 重建最后一段）
            RowVM::dummy(3), // 两侧都无项
        ];
        rows[4].rel_path = "dir/leftname.txt".into();
        rows[4].right_name = "rightname.txt".into();
        rows[5].left_disp = pc_core::SideDisp::None;
        rows[5].right_disp = pc_core::SideDisp::None;
        let mut v = view_with(rows);
        let roots = PathRoots {
            path0: "L",
            path1: "R",
            single_file: false,
        };
        // 两侧都有项：按栏取路径。
        v.ctx_row = Some(1);
        let rel1 = "file_000001.txt";
        assert_eq!(v.ctx_target(0, roots), Some((roots.abs(false, rel1), false)));
        assert_eq!(v.ctx_target(1, roots), Some((roots.abs(true, rel1), false)));
        // 点中栏没有这一项 → 退到唯一存在的另一栏。
        v.ctx_row = Some(2);
        assert_eq!(
            v.ctx_target(1, roots),
            Some((roots.abs(false, "file_000007.txt"), false))
        );
        v.ctx_row = Some(3);
        assert_eq!(
            v.ctx_target(0, roots),
            Some((roots.abs(true, "file_000008.txt"), false))
        );
        // 右侧同名冲突行：右栏用 right_name 重建最后一段。
        v.ctx_row = Some(4);
        assert_eq!(
            v.ctx_target(0, roots),
            Some((roots.abs(false, "dir/leftname.txt"), false))
        );
        assert_eq!(
            v.ctx_target(1, roots),
            Some((roots.abs(true, "dir/rightname.txt"), false))
        );
        // 两栏都没有 / 空根 / 没有上下文行 → None。
        v.ctx_row = Some(5);
        assert_eq!(v.ctx_target(0, roots), None);
        v.ctx_row = Some(3);
        assert_eq!(
            v.ctx_target(
                1,
                PathRoots {
                    path0: "L",
                    path1: "",
                    single_file: false
                }
            ),
            None
        );
        v.ctx_row = None;
        assert_eq!(v.ctx_target(0, roots), None);
        // 单文件会话：根就是文件，不拼相对路径。
        v.ctx_row = Some(1);
        let sf = PathRoots {
            path0: "L/a.txt",
            path1: "R/a.txt",
            single_file: true,
        };
        assert_eq!(v.ctx_target(0, sf), Some(("L/a.txt".to_string(), false)));
        assert_eq!(v.ctx_target(1, sf), Some(("R/a.txt".to_string(), false)));
    }

    #[test]
    fn m5_ctx_typed_targets_pair_and_identity() {
        let mut rows = vec![
            RowVM::dummy(0), // 目录
            RowVM::dummy(1), // 文件
            RowVM::dummy(7), // 左侧独有（配对不成）
            RowVM::dummy(2),
        ];
        rows[3].rel_path = "dir/a.txt".into();
        rows[3].right_name = "b.txt".into();
        let mut v = view_with(rows);
        let roots = PathRoots {
            path0: "L",
            path1: "R",
            single_file: false,
        };
        // 目录 / 文件两族互斥（各写一份）。
        v.ctx_row = Some(0);
        assert_eq!(
            v.ctx_folder_target(0, roots),
            Some((
                roots.abs(false, "file_000000.txt"),
                "file_000000.txt".to_string()
            ))
        );
        assert_eq!(v.ctx_file_target(0, roots), None);
        v.ctx_row = Some(1);
        assert_eq!(
            v.ctx_file_target(1, roots),
            Some((
                roots.abs(true, "file_000001.txt"),
                "file_000001.txt".to_string()
            ))
        );
        assert_eq!(v.ctx_folder_target(1, roots), None);
        assert_eq!(
            v.ctx_path(0, roots),
            Some(roots.abs(false, "file_000001.txt"))
        );
        // ctx_file_pair：两侧都必须是文件；右名冲突用 right_name。
        assert_eq!(
            v.ctx_file_pair(roots),
            Some((
                roots.abs(false, "file_000001.txt"),
                roots.abs(true, "file_000001.txt")
            ))
        );
        v.ctx_row = Some(3);
        assert_eq!(
            v.ctx_file_pair(roots),
            Some((roots.abs(false, "dir/a.txt"), roots.abs(true, "dir/b.txt")))
        );
        v.ctx_row = Some(0);
        assert_eq!(v.ctx_file_pair(roots), None, "目录不成对");
        v.ctx_row = Some(2);
        assert_eq!(v.ctx_file_pair(roots), None, "单侧占位不成对");
        v.ctx_row = Some(1);
        assert_eq!(
            v.ctx_file_pair(PathRoots {
                path0: "L",
                path1: "",
                single_file: false
            }),
            None,
            "任一根本空不成对"
        );
        // 行身份（rel + kind）；空行 / 越界 / 无上下文行 → None。
        assert_eq!(
            v.ctx_row_identity(),
            Some(("file_000001.txt".to_string(), pc_core::RowKind::Both))
        );
        v.ctx_row = Some(99);
        assert_eq!(v.ctx_row_identity(), None);
        v.ctx_row = None;
        assert_eq!(v.ctx_row_identity(), None);
    }

    // ---- M7：后台批次合入视图（纯视图判定）----

    #[test]
    fn m7_filter_projection_reset_and_restore() {
        let mut v = view_with(vec![RowVM::dummy(0), RowVM::dummy(1)]);
        v.click_at(0, SelSide::Left, false, false);
        assert_eq!(v.sel.len(), 1);

        // 过滤器：同值不动；真换了清旧行但不自己动选中（作废归 begin_projection）。
        assert!(!v.apply_filter(pc_core::ViewFilter::All));
        assert_eq!(v.rows.len(), 2);
        assert!(v.apply_filter(pc_core::ViewFilter::Differences));
        assert_eq!(v.filter, pc_core::ViewFilter::Differences);
        assert!(v.rows.is_empty());
        assert_eq!(v.sel.len(), 1);
        v.begin_projection();
        assert_eq!(v.sel.len(), 0);

        // 清行/清计数。
        v.apply_rows(vec![RowVM::dummy(1)], None, true, false);
        v.reset_rows();
        assert!(v.rows.is_empty());
        assert_eq!(v.counts.total, 0);

        // 恢复快照：按存活行身份认回选中与光标；不在存活集里的被丢弃。
        let mut v = view_with(vec![RowVM::dummy(1)]);
        let key = crate::selection::Key::of(&v.rows[0]);
        assert_eq!(key.rel(), "file_000001.txt");
        let r = PendingRestore {
            session: SessionId::FIRST,
            cause: RestoreCause::Refresh,
            items: vec![(key.clone(), SelSide::Left)],
            cursor: Some(key.clone()),
            scroll: 12.0,
        };
        let mut alive = std::collections::HashSet::new();
        alive.insert(("file_000001.txt".to_string(), RowKind::Both.key()));
        v.restore_from(r, &alive);
        assert_eq!(v.sel.side_of(&v.rows[0]), Some(SelSide::Left));
        assert_eq!(v.sel.cursor_index(&v.rows), Some(0));

        let mut v2 = view_with(vec![RowVM::dummy(1)]);
        let r2 = PendingRestore {
            session: SessionId::FIRST,
            cause: RestoreCause::Refresh,
            items: vec![(key.clone(), SelSide::Left)],
            cursor: Some(key),
            scroll: 0.0,
        };
        let alive_empty = std::collections::HashSet::new();
        v2.restore_from(r2, &alive_empty);
        assert_eq!(v2.sel.len(), 0);
    }

    #[test]
    fn m7_append_live_batch_filters_by_expanded_and_cap() {
        let root = sample_tree(); // [sub(dir), a.txt]；sub 下有 x.txt / y.txt
        let live = |n: &pc_core::Node, depth: u16, has: bool| pc_core::LiveRow {
            node: n.clone(),
            depth,
            has_children: has,
        };
        let sub = pc_core::find_node(&root, "sub").expect("sub 目录");
        let x = pc_core::find_node(&root, "sub/x.txt").expect("sub/x.txt");
        let a = pc_core::find_node(&root, "a.txt").expect("a.txt");

        // 折叠态：sub 本身可见，子项 x 不可见；旧行在首拍被清掉。
        let mut v = FolderView::new();
        v.apply_rows(vec![RowVM::dummy(0)], None, true, false);
        let mut started = false;
        let mut stack = Vec::new();
        let (before, appended) = v.append_live_batch(
            vec![live(sub, 0, true), live(x, 1, false), live(a, 0, false)],
            &mut started,
            &mut stack,
            20_000,
        );
        assert!(started);
        assert_eq!((before, appended), (0, 2), "旧行清掉；折叠子项被过滤");
        assert_eq!(
            v.rows.iter().map(|r| r.rel_path.as_str()).collect::<Vec<_>>(),
            vec!["sub", "a.txt"]
        );

        // 展开 sub：子项进入行集。
        let mut v2 = FolderView::new();
        v2.expand_all_dirs(&root);
        let mut started = false;
        let mut stack = Vec::new();
        let (_b, n) = v2.append_live_batch(
            vec![live(sub, 0, true), live(x, 1, false), live(a, 0, false)],
            &mut started,
            &mut stack,
            20_000,
        );
        assert_eq!(n, 3);
        assert!(v2.rows.iter().any(|r| r.rel_path == "sub/x.txt"));

        // cap 截断：只收前 cap 个可见行。
        let mut v3 = FolderView::new();
        v3.expand_all_dirs(&root);
        let mut started = false;
        let mut stack = Vec::new();
        let (_b, n) = v3.append_live_batch(
            vec![live(sub, 0, true), live(x, 1, false), live(a, 0, false)],
            &mut started,
            &mut stack,
            2,
        );
        assert_eq!(n, 2);
        assert_eq!(v3.rows.len(), 2);

        // 空批：不清已有行、不追加。
        let before_len = v3.rows.len();
        let (b, n) = v3.append_live_batch(Vec::new(), &mut started, &mut stack, 2);
        assert_eq!((b, n), (before_len, 0));
        assert_eq!(v3.rows.len(), before_len);
    }
}
