//! **主页视图纯模型**（SM-02）：主页显示现场 + 纯查询。
//!
//! 这里不碰 gpui/磁盘/Shell/配置：树折叠/光标/右键行、`viewing_home` 现场都在
//! [`HomeView`]；树行、最近名单、选中条目都按传入快照（saved/auto）派生。
//! 渲染、窗口与滚动句柄留在页级（`session_tree::panel` / `home::recent_panel`）。

use std::collections::HashSet;

use pc_core::command::CommandId;
use pc_core::session_store::{time_group, SessionRecord};

/// 树里的一行：渲染用的扁平可见行（展开态决定哪些行在列表里）。
///
/// 条目行只带 `(saved, index)` 引用，不复制记录。
pub(crate) struct TreeRow {
    /// 稳定 id。展开态按它记——按行号记会在重建树时错位。
    pub id: &'static str,
    pub label: String,
    pub depth: u16,
    pub has_children: bool,
    pub expanded: bool,
    /// `None` = 纯分组行（点了只选中）。
    pub command: Option<CommandId>,
    /// `(true, i)` = 用户保存第 i 条，`(false, i)` = 自动保存第 i 条。
    pub entry: Option<(bool, usize)>,
}

pub(crate) const NODE_NEW: &str = "new";
pub(crate) const NODE_SAVED: &str = "saved";
pub(crate) const NODE_AUTO: &str = "auto";
pub(crate) const NODE_NEW_FOLDER: &str = "new.folder";
pub(crate) const NODE_NEW_TEXT: &str = "new.text";

/// 时间分组的行 id（同时是展开态的键）。**静态**而不是拼出来的：
/// 展开集合是 `HashSet<&'static str>`，拼出来的 String 存不进去。
const GROUP_IDS: [&str; 8] = [
    "auto.g0", "auto.g1", "auto.g2", "auto.g3", "auto.g4", "auto.g5", "auto.g6", "auto.g7",
];

/// 最近会话最多放几个（选项「常用」页的 `count` 档；`days` 档只限时间窗）。
pub(crate) const RECENT_MAX: usize = 5;
/// 「最近」的时间窗：只列今天和昨天（`time_group` ≤ 1），按本地自然日。
pub(crate) const RECENT_MAX_DAY_GROUP: u8 = 1;

/// 主页显示现场（每窗口一份，纯模型）。
pub(crate) struct HomeView {
    /// 会话树里**被收起来**的分组 id。空集合 = 全展开。
    tree_collapsed: HashSet<&'static str>,
    /// 树上的光标：可见行列表下标（条目行没有静态 id，按下标记）。
    tree_cursor: Option<usize>,
    /// 树的右键菜单开在哪一行（可见行下标）。
    tree_menu: Option<usize>,
    /// 人在主页、会话仍在栈里（与宿主 `at_home()` 是两件事）。
    viewing_home: bool,
}

impl HomeView {
    pub(crate) fn new(viewing_home: bool) -> Self {
        Self {
            tree_collapsed: HashSet::new(),
            tree_cursor: None,
            tree_menu: None,
            viewing_home,
        }
    }

    pub(crate) fn tree_cursor(&self) -> Option<usize> {
        self.tree_cursor
    }

    pub(crate) fn tree_menu(&self) -> Option<usize> {
        self.tree_menu
    }

    pub(crate) fn viewing_home(&self) -> bool {
        self.viewing_home
    }

    pub(crate) fn is_collapsed(&self, id: &str) -> bool {
        self.tree_collapsed.contains(id)
    }

    /// 会话树当前可见行（按顺序）。
    ///
    /// `t` 是语言键取词，`group` 是时间分组显示名；`saved`/`auto` 是历史快照，
    /// `now`/`tz` 由调用方给（本模块不读时钟/平台）。
    pub(crate) fn tree_rows(
        &self,
        t: &dyn Fn(&'static str) -> String,
        group: &dyn Fn(u8) -> String,
        saved: &[SessionRecord],
        auto: &[SessionRecord],
        now: i64,
        tz: i32,
    ) -> Vec<TreeRow> {
        let collapsed = &self.tree_collapsed;
        let mut out = Vec::new();
        // 默认全展开：`tree_collapsed` 记的是"被收起来的"，空集合 = 都开着。
        let open = |id: &str| !collapsed.contains(id);

        // 根一：新建——固定两个入口，非会话节点。
        out.push(TreeRow {
            id: NODE_NEW,
            label: t(pc_core::lang::keys::TREE_NEW),
            depth: 0,
            has_children: true,
            expanded: open(NODE_NEW),
            command: None,
            entry: None,
        });
        if open(NODE_NEW) {
            out.push(TreeRow {
                id: NODE_NEW_FOLDER,
                label: t(pc_core::lang::keys::CMD_NEW_FOLDER_COMPARE),
                depth: 1,
                has_children: false,
                expanded: false,
                command: Some(CommandId::NewFolderCompare),
                entry: None,
            });
            out.push(TreeRow {
                id: NODE_NEW_TEXT,
                label: t(pc_core::lang::keys::CMD_NEW_TEXT_COMPARE),
                depth: 1,
                has_children: false,
                expanded: false,
                command: Some(CommandId::NewTextCompare),
                entry: None,
            });
        }

        // 根二：用户保存——旧栈空的时候也留着这个根（一个光杆分组）。
        out.push(TreeRow {
            id: NODE_SAVED,
            label: t(pc_core::lang::keys::TREE_SAVED),
            depth: 0,
            has_children: !saved.is_empty(),
            expanded: open(NODE_SAVED),
            command: None,
            entry: None,
        });
        if open(NODE_SAVED) {
            for (i, rec) in saved.iter().enumerate() {
                out.push(entry_row(rec, true, i, 1));
            }
        }

        // 根三：自动保存——按时间分组，空组不显示；一条都没有时连根都不加。
        if !auto.is_empty() {
            out.push(TreeRow {
                id: NODE_AUTO,
                label: t(pc_core::lang::keys::TREE_AUTO),
                depth: 0,
                has_children: true,
                expanded: open(NODE_AUTO),
                command: None,
                entry: None,
            });
            if open(NODE_AUTO) {
                // 分组顺序固定 0..=7，组内保持 store 里的顺序（它是"最近使用"的次序）。
                for g in 0u8..=7 {
                    let members: Vec<(usize, &SessionRecord)> = auto
                        .iter()
                        .enumerate()
                        .filter(|(_, r)| time_group(r.last_used(), now, tz) == g)
                        .collect();
                    if members.is_empty() {
                        continue;
                    }
                    let gid = GROUP_IDS[g as usize];
                    out.push(TreeRow {
                        id: gid,
                        label: group(g),
                        depth: 1,
                        has_children: true,
                        expanded: open(gid),
                        command: None,
                        entry: None,
                    });
                    if open(gid) {
                        for (i, rec) in members {
                            out.push(entry_row(rec, false, i, 2));
                        }
                    }
                }
            }
        }
        out
    }

    /// 当前选中的历史条目：`(是否用户保存, 下标, 显示名)`。
    /// 需要当前可见行表（折叠会隐藏行，光标是可见行下标）。
    pub(crate) fn selected_entry(&self, rows: &[TreeRow]) -> Option<(bool, usize, String)> {
        let i = self.tree_cursor?;
        let r = rows.get(i)?;
        r.entry.map(|(saved, index)| (saved, index, r.label.clone()))
    }

    /// 「最近会话」的名单：`(是否用户保存, 下标)`，界面与 dump 共用。
    ///
    /// - `by_days=true`：只看今天和昨天（本地自然日），两类都按窗过滤；
    /// - 否则：最多 `RECENT_MAX` 个；
    /// - 排序只有一条：按 `last_used()` 倒序，两类一视同仁。
    pub(crate) fn recent_items(
        &self,
        saved: &[SessionRecord],
        auto: &[SessionRecord],
        by_days: bool,
        now: i64,
        tz: i32,
    ) -> Vec<(bool, usize)> {
        let mut items: Vec<(bool, usize)> = (0..saved.len())
            .map(|i| (true, i))
            .chain((0..auto.len()).map(|i| (false, i)))
            .filter(|s| {
                let rec = record_at(saved, auto, *s);
                if !by_days {
                    return rec.is_some();
                }
                rec.map(|r| time_group(r.last_used(), now, tz) <= RECENT_MAX_DAY_GROUP)
                    .unwrap_or(false)
            })
            .collect();
        items.sort_by(|a, b| {
            let ta = record_at(saved, auto, *a).map(|r| r.last_used()).unwrap_or(0);
            let tb = record_at(saved, auto, *b).map(|r| r.last_used()).unwrap_or(0);
            tb.cmp(&ta)
        });
        if !by_days {
            items.truncate(RECENT_MAX);
        }
        items
    }

    /// 最近会话显示名（与 `recent_items` 同一份排序）。
    pub(crate) fn recent_names(
        &self,
        saved: &[SessionRecord],
        auto: &[SessionRecord],
        by_days: bool,
        now: i64,
        tz: i32,
    ) -> Vec<String> {
        self.recent_items(saved, auto, by_days, now, tz)
            .into_iter()
            .filter_map(|s| record_at(saved, auto, s).map(|r| r.name.clone()))
            .collect()
    }

    /// 删除/折叠导致行集变化后，光标按当前可见行数夹取（不悬空）。
    pub(crate) fn clamp_cursor(&mut self, rows_len: usize) {
        match self.tree_cursor {
            Some(_) if rows_len == 0 => self.tree_cursor = None,
            Some(i) if i >= rows_len => self.tree_cursor = Some(rows_len - 1),
            _ => {}
        }
        if let Some(i) = self.tree_menu {
            if rows_len == 0 || i >= rows_len {
                self.tree_menu = None;
            }
        }
    }

    pub(crate) fn toggle_node(&mut self, id: &'static str) {
        if !self.tree_collapsed.remove(id) {
            self.tree_collapsed.insert(id);
        }
    }

    pub(crate) fn set_collapsed(&mut self, id: &'static str, collapsed: bool) {
        if collapsed {
            self.tree_collapsed.insert(id);
        } else {
            self.tree_collapsed.remove(id);
        }
    }

    pub(crate) fn set_cursor(&mut self, index: Option<usize>) {
        self.tree_cursor = index;
    }

    pub(crate) fn set_menu(&mut self, index: Option<usize>) {
        self.tree_menu = index;
    }

    pub(crate) fn take_menu(&mut self) -> Option<usize> {
        self.tree_menu.take()
    }

    pub(crate) fn set_viewing_home(&mut self, on: bool) {
        self.viewing_home = on;
    }
}

/// 按 `(是否用户保存, 下标)` 取一条历史记录（纯函数；越界返回 None）。
pub(crate) fn record_at<'a>(
    saved: &'a [SessionRecord],
    auto: &'a [SessionRecord],
    (is_saved, index): (bool, usize),
) -> Option<&'a SessionRecord> {
    if is_saved {
        saved.get(index)
    } else {
        auto.get(index)
    }
}

/// 一条会话记录 → 一行。
fn entry_row(rec: &SessionRecord, saved: bool, index: usize, depth: u16) -> TreeRow {
    TreeRow {
        // 条目的 id 是空的：它不参与展开/选中，身份用 `entry` 表达。
        id: "",
        label: rec.name.clone(),
        depth,
        has_children: false,
        expanded: false,
        command: None,
        entry: Some((saved, index)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(key: &'static str) -> String {
        key.to_string()
    }

    fn rows_of(
        saved: &[SessionRecord],
        auto: &[SessionRecord],
        collapsed: &[&'static str],
    ) -> Vec<TreeRow> {
        let mut v = HomeView::new(true);
        for id in collapsed {
            v.tree_collapsed.insert(id);
        }
        v.tree_rows(&labels, &|n| format!("g{n}"), saved, auto, 0, 0)
    }

    fn rows_with(collapsed: &[&'static str]) -> Vec<TreeRow> {
        rows_of(&[], &[], collapsed)
    }

    fn rec(name: &str, last_used: i64) -> SessionRecord {
        SessionRecord {
            rules: pc_core::SessionRules::default(),
            kind: pc_core::SessionKind::Folder,
            name: name.to_string(),
            left: "d:/l".to_string(),
            right: "d:/r".to_string(),
            description: String::new(),
            created_at: 0,
            last_used_at: last_used,
            toolbar_hidden: false,
        }
    }

    #[test]
    fn saved_and_auto_entries_show_up_under_their_roots() {
        let rows = rows_of(&[rec("存起来的", 0)], &[rec("刚才比过的", 0)], &[]);
        let ids: Vec<&str> = rows.iter().map(|r| r.id).collect();
        assert!(ids.contains(&NODE_AUTO) && ids.contains(&"auto.g0"));
        let saved_row = rows.iter().find(|r| r.entry == Some((true, 0))).unwrap();
        assert_eq!(saved_row.depth, 1);
        let auto_row = rows.iter().find(|r| r.entry == Some((false, 0))).unwrap();
        assert_eq!(auto_row.depth, 2);
    }

    #[test]
    fn empty_store_is_new_root_plus_bare_saved_root() {
        let rows = rows_with(&[]);
        let ids: Vec<&str> = rows.iter().map(|r| r.id).collect();
        assert_eq!(ids, vec![NODE_NEW, NODE_NEW_FOLDER, NODE_NEW_TEXT, NODE_SAVED]);
        let depths: Vec<u16> = rows.iter().map(|r| r.depth).collect();
        assert_eq!(depths, vec![0, 1, 1, 0]);
    }

    #[test]
    fn empty_auto_save_root_is_absent() {
        assert!(rows_with(&[]).iter().all(|r| r.id != NODE_AUTO));
    }

    #[test]
    fn collapsing_new_hides_its_entries() {
        let rows = rows_with(&[NODE_NEW]);
        let ids: Vec<&str> = rows.iter().map(|r| r.id).collect();
        assert_eq!(ids, vec![NODE_NEW, NODE_SAVED]);
        assert!(!rows[0].expanded);
    }

    #[test]
    fn row_ids_are_unique() {
        let rows = rows_with(&[]);
        let mut ids: Vec<&str> = rows.iter().map(|r| r.id).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(before, ids.len());
    }

    #[test]
    fn only_action_rows_carry_commands() {
        for row in rows_with(&[]) {
            assert_eq!(row.command.is_some(), row.depth == 1);
        }
    }

    #[test]
    fn recent_sorted_and_windowed() {
        let now = 10 * 86400;
        let day = 86400;
        let saved = vec![rec("s_old", now - 5 * day), rec("s_new", now)];
        let auto = vec![
            rec("a_yday", now - day),
            rec("a_today", now - 10),
            rec("a_old", now - 2 * day),
        ];
        let v = HomeView::new(true);
        let by_count = v.recent_items(&saved, &auto, false, now, 0);
        let names: Vec<String> = v.recent_names(&saved, &auto, false, now, 0);
        assert_eq!(by_count.len(), 5);
        assert_eq!(
            names,
            vec!["s_new", "a_today", "a_yday", "a_old", "s_old"]
        );
        let by_days = v.recent_items(&saved, &auto, true, now, 0);
        let day_names: Vec<String> = v.recent_names(&saved, &auto, true, now, 0);
        assert_eq!(by_days.len(), 3);
        assert_eq!(day_names, vec!["s_new", "a_today", "a_yday"]);
    }

    #[test]
    fn cursor_clamps_after_rows_shrink() {
        let mut v = HomeView::new(true);
        v.tree_cursor = Some(5);
        v.tree_menu = Some(5);
        v.clamp_cursor(3);
        assert_eq!(v.tree_cursor, Some(2));
        assert_eq!(v.tree_menu, None);
        v.clamp_cursor(0);
        assert_eq!(v.tree_cursor, None);
    }

    #[test]
    fn tree_uses_collapsed_by_stable_id() {
        let mut v = HomeView::new(true);
        v.toggle_node(NODE_SAVED);
        assert!(v.tree_collapsed.contains(NODE_SAVED));
        v.set_collapsed(NODE_SAVED, false);
        assert!(!v.tree_collapsed.contains(NODE_SAVED));
    }
}
