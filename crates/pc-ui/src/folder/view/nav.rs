//! 差异导航与跳转落点（M3）：纯视图判定，不碰 gpui / 盘 / 操作模块。
//!
//! 命中集（哪些行算命中）仍由 `pc-core` 的 `collect_differences` / `collect_by_name`
//! 给出；这里只管「当前落点在哪、下一步去哪、跳转后落在哪一行哪一侧」。

use pc_core::{RowKind, ViewFilter};

use crate::selection::Key;

use super::FolderView;

/// 环绕步进的结果：这一步落在命中集里哪一项、是否越界回绕。
pub(crate) struct NavStep {
    /// `None` = 命中集为空（调用方写"没有差异项 / 没有匹配项"日志）。
    pub hit: Option<(String, RowKind)>,
    /// 从端点再走一步回了另一端（调用方写环绕日志）。
    pub wrapped: bool,
}

/// 跳转落点（视图侧判定，Shell 执行重投影后的滚动与通知）。
pub(crate) struct JumpPlace {
    /// 目标行在展开并重投影后的行集里的下标。
    pub index: usize,
    /// 新落点的行身份（调用方记进 `diff_nav` / `find_nav`）。
    pub key: Key,
}

/// 在长度 `n` 的命中集里从 `cur` 走一步；`wrapped` 只在真的跨过端点时为真。
fn step_in_ring(cur: Option<usize>, n: usize, backward: bool) -> (usize, bool) {
    if backward {
        match cur {
            Some(0) | None => (n - 1, cur.is_some()),
            Some(i) => (i - 1, false),
        }
    } else {
        match cur {
            Some(i) if i + 1 < n => (i + 1, false),
            Some(_) => (0, true),
            None => (0, false),
        }
    }
}

/// 按行身份（`rel` + `kind`）在命中集里认出当前落点下标。
fn hit_index(hits: &[(String, RowKind)], cur: Option<&Key>) -> Option<usize> {
    cur.and_then(|k| {
        hits.iter()
            .position(|(rel, kind)| rel == k.rel() && kind.key() == k.kind())
    })
}

impl FolderView {
    /// 在命中集里走下一步（差异导航与查找共用同一套环绕口径）。
    /// `cur` 是上一次落点的行身份（找不到 = 当没有落点，从端点起步）。
    pub(crate) fn step_hits(
        &self,
        hits: &[(String, RowKind)],
        cur: Option<&Key>,
        backward: bool,
    ) -> NavStep {
        if hits.is_empty() {
            return NavStep {
                hit: None,
                wrapped: false,
            };
        }
        let cur_i = hit_index(hits, cur);
        let (next, wrapped) = step_in_ring(cur_i, hits.len(), backward);
        NavStep {
            hit: Some(hits[next].clone()),
            wrapped,
        }
    }

    /// 差异导航一步：在**整棵树的差异行全集**里前进 / 后退（不受折叠影响）。
    pub(crate) fn diff_step(
        &self,
        root: &pc_core::Node,
        filter: ViewFilter,
        backward: bool,
    ) -> NavStep {
        let hits: Vec<(String, RowKind)> = pc_core::collect_differences(root, filter)
            .into_iter()
            .map(|n| (n.rel_path.clone(), n.kind))
            .collect();
        self.step_hits(&hits, self.diff_nav.as_ref(), backward)
    }

    /// 查找一步：整棵树按名字命中（受过滤器约束 / **不受折叠影响**）→ 起点 → 环绕。
    /// `from_first` = 回车提交（从第一项起）；否则接着 `find_nav` 上一次落点走一步。
    pub(crate) fn find_step(
        &self,
        root: &pc_core::Node,
        filter: ViewFilter,
        needle: &str,
        backward: bool,
        from_first: bool,
    ) -> NavStep {
        let hits: Vec<(String, RowKind)> = pc_core::collect_by_name(root, filter, needle)
            .into_iter()
            .map(|n| (n.rel_path.clone(), n.kind))
            .collect();
        let cur = if from_first { None } else { self.find_nav.as_ref() };
        self.step_hits(&hits, cur, backward)
    }

    /// 当前查找词：框里有字（trim 后非空）用框，否则用上次提交的 `find_query`。
    /// 读输入框实体在 Shell；这里只做"用哪一份"的判定。
    pub(crate) fn find_text_from(&self, box_text: Option<&str>) -> String {
        if let Some(t) = box_text {
            let t = t.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
        self.find_query.trim().to_string()
    }

    /// 展开祖先：折叠着的命中项也要能跳到，跳之前只摊开通往它的目录。
    pub(crate) fn reveal_path(&mut self, root: &pc_core::Node, rel: &str) {
        self.expanded.reveal(root, rel);
    }

    /// 跳转落点：在（展开并重投影后的）行集里找到目标行 → 必要时把目标侧切到
    /// **这一行有内容的那一侧** → `spot` 落进选中集（只替换上一个落点）。
    ///
    /// 两侧都有项时保持用户原来的目标侧，不擅自改；找不到目标行返回 `None`（不动光标）。
    pub(crate) fn place_jump(
        &mut self,
        rel: &str,
        kind: RowKind,
        prev: Option<&Key>,
    ) -> Option<JumpPlace> {
        let rows = self.rows.clone();
        let index = rows
            .iter()
            .position(|r| r.rel_path == rel && r.row_kind == kind)?;
        // **落点侧别跟着内容走**（2026-11-05 实报两个问题，同一个根）：
        // 1. 光标行只亮目标侧，跳到"这一侧是占位"的行（左独有 / 右独有 /
        //    类型冲突拆行）时，屏幕上一格都不亮 —— 看着像没找到差异；
        // 2. `spot` 只在"这一侧真有项"时写选中，于是光标飘到那里、选中却没落下
        //    （判据读 dump 有选中，用户界面看不到，因为落的是空侧）。
        // 所以跳转时把目标侧切到这一行有内容的一侧；两侧都有项时保持原侧。
        let cur = self.sel.target_side();
        let row = &rows[index];
        let side = if row.present(cur.is_left()) {
            cur
        } else if row.present(!cur.is_left()) {
            cur.other()
        } else {
            cur
        };
        self.sel.set_target_side(side);
        self.sel.spot(rows.as_slice(), index, prev);
        Some(JumpPlace {
            index,
            key: Key::of(row),
        })
    }
}
