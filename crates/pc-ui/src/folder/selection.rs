//! 选中模型：按行记，每行带一个侧别（`M3` P0）。
//!
//! **对标旧栈 `FolderPage.pas` 落实**（2026-11-05），四条都要一致：
//!
//! 1. **一行只有一个选中态**，外加一个侧别（旧栈 `FSelected` + `FSelIsLeft`）。
//!    不是"(行, 侧) 的集合"——同一行不能左右都选。
//! 2. **单侧铁律**：选一侧之前先清掉另一侧的选中（旧栈 `DropSideSelection`）。
//!    旧栈注释原话："两侧永远不该同时处于选中态"（搭档 2026-10-06）。
//!    ⚠ 这与 04-§5.2.1 正文的"Ctrl 允许左右混选"冲突，以旧栈实际行为为准；
//!    冲突已记录在案，等裁定后统一改文档或改实现。
//! 3. **三种点击**（旧栈 `SelectRowAt`）：普通 = 清空后单选；`Ctrl` = 切换这一行；
//!    `Shift` = 从锚点连选（**先清空**，不支持 `Ctrl+Shift` 叠加）。
//! 4. **键盘移动光标不改选中**（旧栈 `DoGridKeyDown` 只切 `CursorOwner`，
//!    选中集合一个字都不动）。光标与选中是两件事：光标是"我在哪一行"，
//!    选中是"我要对哪些动手"。
//!
//! 行集一重排（展开折叠 / 换过滤器 / 重新加载）→ 整体作废，不按 rel_path 猜映射。

use std::collections::BTreeMap;
use std::rc::Rc;

use crate::table::RowVM;

/// 侧别。与 `compare::Side` 分开：这里只关心"选中记在哪一侧"。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum SelSide {
    #[default]
    Left,
    Right,
}

impl SelSide {
    pub(crate) fn key(self) -> &'static str {
        match self {
            SelSide::Left => "left",
            SelSide::Right => "right",
        }
    }

    pub(crate) fn other(self) -> Self {
        match self {
            SelSide::Left => SelSide::Right,
            SelSide::Right => SelSide::Left,
        }
    }

    /// **名字**：`0` = 第一侧，`1` = 第二侧。文本页一律用它。
    pub(crate) fn name(self) -> usize {
        match self {
            SelSide::Left => 0,
            SelSide::Right => 1,
        }
    }

    /// 过渡：**文件夹比较**那套（`row.present(left: bool)`）还收 bool，
    /// 这里按名字派生一下；等那套也换成名字就删掉它。
    pub(crate) fn is_left(self) -> bool {
        self.name() == 0
    }
}

/// 行身份：`rel_path` + 行种类。
///
/// 不能只用 `rel_path`：类型冲突会把同一路径拆成两行（左文件 / 右目录），
/// 两行 rel 一样，靠 `kind` 才分得开（04 §8.5）。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Key {
    rel: String,
    kind: &'static str,
}

impl Key {
    pub(crate) fn rel(&self) -> &str {
        &self.rel
    }

    pub(crate) fn kind(&self) -> &'static str {
        self.kind
    }

    pub(crate) fn of(row: &RowVM) -> Self {
        Self {
            rel: row.rel_path.clone(),
            kind: row.row_kind.key(),
        }
    }
}

/// 选中集合（行 → 侧别）+ 光标行 + Shift 锚点 + 目标侧。
///
/// `items` 用 `Rc`：表格构建闭包要求 `'static`，只能把选中集快照进去；
/// `Rc` 让快照变成引用计数 +1，改动时 `make_mut` 才真正复制（写时复制）。
#[derive(Clone, Debug, Default)]
pub(crate) struct Selection {
    items: Rc<BTreeMap<Key, SelSide>>,
    /// 光标行。**不带侧别**：光标是"我在哪一行"。侧别由 `target_side` 决定。
    cursor: Option<Key>,
    /// Shift 连选的锚点：上一次"非 Shift"落点。
    anchor: Option<Key>,
    /// 目标侧（旧栈 `FTargetSide`）：最近一次点中的那一侧。
    /// 键盘移动、`Ctrl+A` 全选、右键菜单判"本侧"都读它。
    target_side: SelSide,
    /// 选中集**变了多少次**。状态栏要报"选了几个、多大"，那是 O(行数) 的活；
    /// 每帧重算会把滚动拖垮（十万行）。有了这个号，上层缓存一份、
    /// 只有号变了才重算——不用在每个调用点记得"这里要刷新统计"。
    version: u64,
}

impl Selection {
    /// 行集重排前把选中与光标**按行身份**取出来，重排后交回 [`Self::restore`]。
    ///
    /// 为什么不是"重排 = 作废"：展开 / 折叠只改"哪些行可见"，条目一个没变
    /// （M3 的 P2 判据："选择认回原来那一行"）。真正的重新扫描 / 换过滤器走
    /// `start_projection`，那条路是整体作废——两者不是一回事。
    pub(crate) fn snapshot(&self) -> (Vec<(Key, SelSide)>, Option<Key>) {
        (
            self.items.iter().map(|(k, v)| (k.clone(), *v)).collect(),
            self.cursor.clone(),
        )
    }

    /// 把 [`Self::snapshot`] 的结果贴回去。
    ///
    /// `alive` 是**树上还在的行身份**（不是"当前可见的行"）——这是关键：
    /// 折叠只是把这些行藏起来，条目并没消失，所以选中必须留着；再展开时
    /// 它们原样回来。早先按可见行判存活，折叠一次就等于把选中扔了
    /// （搭档 2026-11-05 实测：折起父目录再展开，之前选的行全丢）。
    pub(crate) fn restore(
        &mut self,
        items: Vec<(Key, SelSide)>,
        cursor: Option<Key>,
        alive: &std::collections::HashSet<(String, &'static str)>,
    ) {
        self.touch();
        let has = |k: &Key| alive.contains(&(k.rel.clone(), k.kind));
        let mut map = BTreeMap::new();
        for (k, side) in items {
            if has(&k) {
                map.insert(k, side);
            }
        }
        *Rc::make_mut(&mut self.items) = map;
        self.cursor = cursor.filter(has);
        if self.anchor.as_ref().is_some_and(|k| !has(k)) {
            self.anchor = None;
        }
    }

    /// 算法选择落选中：**整体替换**成这一批（旧栈 `ApplySideSelection` 先 `ClearSelection`）。
    ///
    /// 口径三条，与旧栈一致：
    /// - 侧别整批一样（算法选择只针对**一个**侧）；
    /// - **光标清空**：旧栈算法选择只铺选中色，不动光标；光标由用户随后点/按键决定；
    /// - 锚点一并清掉，避免下一次 `Shift` 从旧锚点连选出意想不到的一片。
    pub(crate) fn select_keys<I>(&mut self, keys: I, side: SelSide)
    where
        I: IntoIterator<Item = (String, &'static str)>,
    {
        self.touch();
        let mut map = BTreeMap::new();
        for (rel, kind) in keys {
            map.insert(Key { rel, kind }, side);
        }
        *Rc::make_mut(&mut self.items) = map;
        self.cursor = None;
        self.anchor = None;
        self.target_side = side;
    }

    /// **鼠标拖选（行内起拖）**：把选中整体替换为 `[lo..=hi]` 里目标侧有项的连续行。
    ///
    /// 单侧铁律照旧：只铺 `side` 这一侧（另一侧清掉）。`anchor` 是起点行（拖选期间
    /// 不变，松手后按 Shift 仍从它连选），`cursor` 是当前指针所在行（可空）。
    pub(crate) fn drag_range(
        &mut self,
        rows: &[RowVM],
        lo: usize,
        hi: usize,
        side: SelSide,
        anchor: Option<usize>,
        cursor: Option<usize>,
    ) {
        self.touch();
        self.target_side = side;
        let items = Rc::make_mut(&mut self.items);
        items.clear();
        if lo <= hi && lo < rows.len() {
            let end = hi.min(rows.len() - 1);
            for r in &rows[lo..=end] {
                // 占位侧没有条目：不选（后续操作还要再判存在性）。
                if r.present(side.is_left()) {
                    items.insert(Key::of(r), side);
                }
            }
        }
        self.cursor = cursor.and_then(|i| rows.get(i)).map(Key::of);
        self.anchor = anchor.and_then(|i| rows.get(i)).map(Key::of);
    }

    /// **空白处拉框**：选中与矩形行区间 `[lo..=hi]` 相交的、目标侧有项的行。
    ///
    /// `range=None` = 矩形只盖住空白（或完全在行区之外）→ 清空选中；
    /// 不清光标/锚点之外的东西，保持单侧铁律（`target_side = side`）。
    pub(crate) fn drag_band(
        &mut self,
        rows: &[RowVM],
        range: Option<(usize, usize)>,
        side: SelSide,
    ) {
        self.touch();
        self.target_side = side;
        let items = Rc::make_mut(&mut self.items);
        items.clear();
        if let Some((lo, hi)) = range {
            if lo <= hi && lo < rows.len() {
                let end = hi.min(rows.len() - 1);
                for r in &rows[lo..=end] {
                    if r.present(side.is_left()) {
                        items.insert(Key::of(r), side);
                    }
                }
            }
        }
        self.cursor = None;
        self.anchor = None;
    }

    pub(crate) fn clear(&mut self) {
        self.touch();
        Rc::make_mut(&mut self.items).clear();
        self.cursor = None;
        self.anchor = None;
        // `target_side` 保留：它是"用户习惯看哪一侧"，不是选中态。
    }

    pub(crate) fn target_side(&self) -> SelSide {
        self.target_side
    }

    /// 「本侧」到底指哪一侧：**选中行所在的那一侧**，没有选中行时才退到光标侧。
    ///
    /// 为什么不直接用 `target_side`（最近点中 / 光标所在侧）：这两件事不是一回事。
    /// 用户完全可以先在一侧选好一批，再用方向键把光标移到另一侧比较着看
    /// （搭档 2026-11-08 指出的场景）——此时"我要对谁动手"仍是**那一批选中行**，
    /// 光标只是"我正在看哪"。
    ///
    /// 空选中时退到 `target_side`：这时没有"选中行"可依，光标侧就是唯一的线索
    /// （`Ctrl+A`、右键"本侧…"都是这个口径）。
    ///
    /// 多侧混选在模型上不存在（单侧铁律：选另一侧前先把这侧清空），
    /// 所以取任意一项的侧别即可；真出现混选，以第一项为准（不影响正确性，
    /// 因为算法选择本来只认一个侧）。
    pub(crate) fn action_side(&self) -> SelSide {
        self.items
            .values()
            .next()
            .copied()
            .unwrap_or(self.target_side)
    }

    /// 换目标侧（`←` / `→`）：**只换光标行亮在哪一侧，一个字都不动选中集**。
    ///
    /// 搭档 2026-11-05 澄清：`←`/`→` 只是"把光标行挪到另一侧"，选中行不动；
    /// 要让选中行也落到那一侧，得按**回车确认**（`Shell::confirm_cursor_row`）。
    /// 这与"方向键只移光标、选中不动"是同一条口径 —— 上下移行、左右移侧，
    /// 变选中一律靠回车。
    pub(crate) fn set_target_side(&mut self, side: SelSide) {
        self.target_side = side;
    }

    /// 改动计数。用处见 `version` 字段：让"选中变了没变"变成一次比较。
    pub(crate) fn version(&self) -> u64 {
        self.version
    }

    /// 每次改动选中集都调一次（`click` / `spot` / 批量选择 / 清空 / 还原）。
    fn touch(&mut self) {
        self.version = self.version.wrapping_add(1);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 选中条数（打点与判据用）。
    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    /// 选中的行身份清单（打点用：出问题时要知道"恢复成了哪几行"，不只知道几条）。
    pub(crate) fn rels(&self) -> Vec<String> {
        self.items.keys().map(|k| k.rel.clone()).collect()
    }

    /// 这一行的选中侧别（没选中 = `None`）。只有视口里那几十行会调。
    pub(crate) fn side_of(&self, row: &RowVM) -> Option<SelSide> {
        self.items.get(&Key::of(row)).copied()
    }

    pub(crate) fn is_cursor(&self, row: &RowVM) -> bool {
        matches!(&self.cursor, Some(k) if *k == Key::of(row))
    }

    /// 鼠标点一行（旧栈 `SelectRowAt`）。
    ///
    /// `side` 是点中的那一侧：它先成为**目标侧**，再据此做单侧护栏。
    pub(crate) fn click(
        &mut self,
        rows: &[RowVM],
        index: usize,
        side: SelSide,
        ctrl: bool,
        shift: bool,
    ) {
        self.touch();
        let Some(row) = rows.get(index) else {
            return;
        };
        self.target_side = side;
        let key = Key::of(row);

        // 单侧护栏：先把另一侧清掉（旧栈 `DropSideSelection`）。
        {
            let items = Rc::make_mut(&mut self.items);
            let other = side.other();
            items.retain(|_, s| *s != other);
        }

        if shift {
            // 连选：**先清空**（旧栈 `SetSelectedRange` 内部 `ClearSelection`），
            // 所以不支持 `Ctrl+Shift` 叠加——旧栈也没有。
            let from = self
                .anchor
                .as_ref()
                .and_then(|a| rows.iter().position(|r| Key::of(r) == *a))
                .unwrap_or(index);
            let (lo, hi) = (from.min(index), from.max(index));
            let items = Rc::make_mut(&mut self.items);
            items.clear();
            for r in &rows[lo..=hi] {
                // 占位侧没有条目：选它没有意义（后续操作都要再判一次存在性）。
                if r.present(side.is_left()) {
                    items.insert(Key::of(r), side);
                }
            }
            self.cursor = Some(key);
            // 锚点不动：连按 Shift 以原锚点为准（旧栈 `FAnchorRow` 同理）。
            return;
        }

        if ctrl {
            let items = Rc::make_mut(&mut self.items);
            if items.remove(&key).is_some() {
                // 取消选中
            } else if row.present(side.is_left()) {
                items.insert(key.clone(), side);
            }
            self.cursor = Some(key.clone());
            self.anchor = Some(key);
            return;
        }

        // 普通点击：清空后只选这一行。
        let items = Rc::make_mut(&mut self.items);
        items.clear();
        if row.present(side.is_left()) {
            items.insert(key.clone(), side);
        }
        self.cursor = Some(key.clone());
        self.anchor = Some(key);
    }

    /// 导航落点（F7 / F3）：**只替换上一个命中项**，用户手选的同行保留。
    ///
    /// 与 `click` 的区别：`click` 是"用户点的"，清空其他选中；
    /// 这里是"程序找到的"，只撤自己的上一个落点（旧栈 `JumpToNode` 的释放语义）。
    /// 侧别仍守单侧铁律：落到另一侧之前，先把另一侧的选中清掉。
    pub(crate) fn spot(&mut self, rows: &[RowVM], index: usize, prev: Option<&Key>) {
        self.touch();
        let Some(row) = rows.get(index) else {
            return;
        };
        let key = Key::of(row);
        let side = self.target_side;
        let items = Rc::make_mut(&mut self.items);
        items.retain(|_, s| *s == side);
        if let Some(p) = prev {
            items.remove(p);
        }
        if row.present(side.is_left()) {
            items.insert(key.clone(), side);
        }
        self.cursor = Some(key);
    }

    /// 光标在第几行（行集里找不到 = `None`）。
    ///
    /// 回车确认要用它：光标是"我在哪一行"，而确认动作必须按**行号**落到选中集。
    pub(crate) fn cursor_index(&self, rows: &[RowVM]) -> Option<usize> {
        self.cursor
            .as_ref()
            .and_then(|k| rows.iter().position(|r| Key::of(r) == *k))
    }

    /// 键盘上下移动**光标**（旧栈：只切光标持有者，不动选中）。
    ///
    /// 返回新的行号，调用方据此滚动。
    pub(crate) fn move_cursor(&mut self, rows: &[RowVM], delta: i32) -> Option<usize> {
        if rows.is_empty() {
            return None;
        }
        let cur = self.cursor_index(rows);
        let next = match cur {
            Some(i) => (i as i32 + delta).clamp(0, rows.len() as i32 - 1) as usize,
            None => {
                if delta >= 0 {
                    0
                } else {
                    rows.len() - 1
                }
            }
        };
        // **选中一个字都不动**（旧栈口径）。光标只换位置。
        self.cursor = Some(Key::of(&rows[next]));
        Some(next)
    }

    /// `Ctrl+A`：全选**目标侧**的可见行。**行级地基，不是算法选择**。
    ///
    /// 与 `pc_core::select_algorithmic(SelectMode::All)` 是两件事，**不许合并**
    /// （搭档 2026-11-08 划的界）。三条差别，每条都能单独坑一次：
    ///
    /// | | `Ctrl+A`（这里） | 算法选择 All |
    /// | --- | --- | --- |
    /// | 候选 | **当前可见行**（折叠在目录里的不选） | **整棵树** ∩ 视图过滤器 |
    /// | 目录行 | **选**——地基只认"这行有没有条目" | **不选**——软件针对文件 |
    /// | 展开集 | 一个字不动 | 补严格祖先，把命中项摊给用户看 |
    ///
    /// 为什么地基不排除目录：对齐类（剪切 / 复制 / 粘贴 / 删除 / 重命名）是把**文件
    /// 管理器**的活儿搬进软件，而文件管理器里目录本来就能整个剪切、复制、删除、改名。
    /// 目录行在这里是**合法操作对象**，不是顺手带上的杂质。对齐类不许再筛一遍
    /// "只留文件"——筛了就变成"能整目录复制、不能剪切一个文件夹"。
    ///
    /// 「软件针对文件、文件夹只起对齐作用」是**同步类**才有的口径，归业务层
    /// （`select_algorithmic`）；地基只管"哪些行被选中了"。
    ///
    /// 单侧铁律同样生效：先清空，再只铺这一侧。
    pub(crate) fn select_all_side(&mut self, rows: &[RowVM]) {
        self.touch();
        let side = self.target_side;
        let items = Rc::make_mut(&mut self.items);
        items.clear();
        for r in rows {
            if r.present(side.is_left()) {
                items.insert(Key::of(r), side);
            }
        }
        // 锚点留在第一行，便于接着 Shift 缩小范围。
        if let Some(first) = rows.first() {
            self.anchor = Some(Key::of(first));
        }
    }

    /// 判据要读的：`selected: [{rel, kind, side}]` + `cursor`。
    pub(crate) fn dump(&self) -> serde_json::Value {
        let selected: Vec<serde_json::Value> = self
            .items
            .iter()
            .map(|(k, s)| serde_json::json!({ "rel": k.rel, "kind": k.kind, "side": s.key() }))
            .collect();
        let cursor = self.cursor.as_ref().map(|k| {
            serde_json::json!({ "rel": k.rel, "kind": k.kind, "side": self.target_side.key() })
        });
        serde_json::json!({ "selected": selected, "cursor": cursor })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 「本侧」= 选中行所在侧；没有选中行才退光标侧（搭档 2026-11-08 的场子）。
    #[test]
    fn action_side_follows_the_selection_not_the_cursor() {
        let rows = vec![row("a.txt", true, false), row("b.txt", true, false)];
        let mut sel = Selection::default();
        // 无选中：光标侧说了算。
        sel.set_target_side(SelSide::Right);
        assert_eq!(sel.action_side(), SelSide::Right, "空选中时退到光标侧");

        // 在左侧选中一行，再把光标移到右侧 —— 「本侧」仍应是左。
        sel.click(&rows, 0, SelSide::Left, false, false);
        sel.set_target_side(SelSide::Right);
        assert_eq!(
            sel.action_side(),
            SelSide::Left,
            "选中在左、光标在右 → 本侧仍是左（选中行才是意图）"
        );

        // 清空选中后，又回到光标侧。
        sel.clear();
        assert_eq!(sel.action_side(), SelSide::Right, "清掉选中后回退到光标侧");
    }

    fn row(rel: &str, left: bool, right: bool) -> RowVM {
        let mut r = RowVM::dummy(0);
        r.rel_path = rel.to_string();
        r.name = rel.to_string();
        if !left || !right {
            r.left_shape.present = left;
            r.right_shape.present = right;
        }
        r
    }

    fn rows(n: usize) -> Vec<RowVM> {
        (0..n).map(|i| row(&format!("r{i}"), true, true)).collect()
    }

    #[test]
    fn plain_click_replaces_selection() {
        let rs = rows(2);
        let mut s = Selection::default();
        s.click(&rs, 0, SelSide::Left, false, false);
        s.click(&rs, 1, SelSide::Right, false, false);
        assert_eq!(s.items.len(), 1, "普通点击要替换，不是累加");
        assert_eq!(s.side_of(&rs[1]), Some(SelSide::Right));
    }

    #[test]
    fn one_side_only_drops_the_other() {
        // 旧栈单侧铁律：点另一侧时，之前那一侧的选中要清掉。
        let rs = rows(3);
        let mut s = Selection::default();
        s.click(&rs, 0, SelSide::Left, false, false);
        s.click(&rs, 1, SelSide::Left, true, false);
        assert_eq!(s.items.len(), 2, "同侧 Ctrl 可以多选");
        s.click(&rs, 2, SelSide::Right, true, false);
        assert_eq!(s.items.len(), 1, "换到右侧时左侧要清空");
        assert_eq!(s.side_of(&rs[2]), Some(SelSide::Right));
    }

    #[test]
    fn ctrl_toggles_the_row() {
        let rs = rows(1);
        let mut s = Selection::default();
        s.click(&rs, 0, SelSide::Left, false, false);
        s.click(&rs, 0, SelSide::Left, true, false);
        assert!(s.is_empty(), "Ctrl 点同一行 = 取消");
    }

    #[test]
    fn shift_extends_from_anchor_and_clears_first() {
        let rs = rows(4);
        let mut s = Selection::default();
        s.click(&rs, 0, SelSide::Left, false, false);
        s.click(&rs, 3, SelSide::Left, false, false); // 普通点击把锚点移到 3
        s.click(&rs, 3, SelSide::Left, false, true);
        assert_eq!(s.items.len(), 1, "锚点就在目标行时连选只有一行");
        s.click(&rs, 1, SelSide::Left, false, true);
        assert_eq!(s.items.len(), 3, "从 3 连选到 1 要含首尾（1,2,3）");
    }

    #[test]
    fn keyboard_moves_cursor_only() {
        // 旧栈：方向键只移光标，选中不动。
        let rs = rows(3);
        let mut s = Selection::default();
        s.click(&rs, 0, SelSide::Left, false, false);
        let at = s.move_cursor(&rs, 1);
        assert_eq!(at, Some(1));
        assert!(s.is_cursor(&rs[1]), "光标要过去");
        assert_eq!(s.items.len(), 1, "选中不能跟着键盘变");
        assert_eq!(s.side_of(&rs[0]), Some(SelSide::Left), "选中的还是原来那行");
    }

    #[test]
    fn placeholder_side_is_not_selected() {
        let rs = vec![row("only-left", true, false)];
        let mut s = Selection::default();
        s.click(&rs, 0, SelSide::Right, false, false);
        assert!(s.is_empty(), "占位侧不该被选中");
        assert!(s.is_cursor(&rs[0]), "但光标要落过去");
    }

    #[test]
    fn select_all_covers_target_side_only() {
        let rs = vec![
            row("a", true, true),
            row("b", true, false), // 只有左侧
            row("c", true, true),
        ];
        let mut s = Selection::default();
        s.click(&rs, 0, SelSide::Right, false, false);
        s.select_all_side(&rs);
        assert_eq!(s.items.len(), 2, "右侧只有两行有条目");
        assert!(s.items.values().all(|v| *v == SelSide::Right));
    }

    /// `Ctrl+A` 是**行级地基**：目录行照样进选中集。
    ///
    /// 「软件针对文件、文件夹只起对齐作用」是**算法选择**的业务口径，不属于地基。
    /// 把它俩合并过一次就会再合并第二次，所以钉一条测试（搭档 2026-11-08）。
    #[test]
    fn select_all_takes_directory_rows_too() {
        let mut dir = row("sub", true, true);
        dir.is_dir = true;
        dir.has_children = true;
        let rs = vec![dir, row("sub/a.txt", true, true)];
        let mut s = Selection::default();
        s.select_all_side(&rs);
        assert_eq!(s.items.len(), 2, "全选不筛目录：两行都算");
        assert_eq!(s.side_of(&rs[0]), Some(SelSide::Left), "目录行确实进选中集");
    }

    #[test]
    fn clear_drops_everything() {
        let rs = rows(1);
        let mut s = Selection::default();
        s.click(&rs, 0, SelSide::Left, false, false);
        s.clear();
        assert!(s.is_empty());
        assert!(!s.is_cursor(&rs[0]));
    }

    /// 鼠标拖选：从锚点到当前行连续选中；单侧；占位行跳过；锚点留在起点。
    #[test]
    fn drag_range_selects_contiguous_side_rows_and_skips_placeholders() {
        // 0=Both、1=LeftOnly、2=RightOnly、3=Both(右独有视角？这里 7/8 是独有)
        let rs = vec![
            RowVM::dummy(1),  // Both
            RowVM::dummy(7),  // LeftOnly
            RowVM::dummy(8),  // RightOnly
            RowVM::dummy(2),  // Both
        ];
        let mut s = Selection::default();
        s.click(&rs, 0, SelSide::Left, false, false);
        s.drag_range(&rs, 0, 3, SelSide::Left, Some(0), Some(3));
        assert_eq!(s.len(), 3, "第 2 行是右独有，左侧是占位 → 不选");
        assert!(s.items.values().all(|v| *v == SelSide::Left));
        assert_eq!(s.side_of(&rs[1]), Some(SelSide::Left));
        assert_eq!(s.side_of(&rs[2]), None);
        assert_eq!(s.side_of(&rs[3]), Some(SelSide::Left));
        assert_eq!(s.cursor_index(&rs), Some(3), "光标跟手到当前行");
        assert_eq!(s.anchor.as_ref(), Some(&Key::of(&rs[0])), "锚点留在起点");

        // 反向拖：区间照样 lo..=hi；且清掉上一侧。
        s.drag_range(&rs, 1, 3, SelSide::Right, Some(3), Some(1));
        assert!(s.items.values().all(|v| *v == SelSide::Right));
        assert_eq!(s.side_of(&rs[1]), None, "右独有：第 1 行左侧独有不选");
        assert_eq!(s.side_of(&rs[2]), Some(SelSide::Right));
        assert_eq!(s.side_of(&rs[3]), Some(SelSide::Right));
    }

    /// 空白处拉框：按区间选；空白（None）清空选中，绝不跨侧混选。
    #[test]
    fn drag_band_selects_range_and_clears_on_blank() {
        let rs = vec![RowVM::dummy(1), RowVM::dummy(2), RowVM::dummy(3)];
        let mut s = Selection::default();
        s.drag_band(&rs, Some((0, 1)), SelSide::Right);
        assert_eq!(s.len(), 2);
        assert!(s.items.values().all(|v| *v == SelSide::Right));
        assert_eq!(s.cursor, None);
        s.drag_band(&rs, None, SelSide::Right);
        assert!(s.is_empty(), "只盖住空白 → 清空");
        assert_eq!(s.target_side(), SelSide::Right);
    }
}
