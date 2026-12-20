//! **主页结构与状态快照**（自 `session/home/status.rs` 拆出，2026-12-16 分类校正）：
//! `--dump-state` 的主页树/标签/状态断言。

use crate::*;

impl Shell {
    /// 会话页的结构快照，供 `--dump-state` 断言。
    ///
    /// **结构也要能断言**：G-7 要求每个视图都有 `DumpState`。
    /// 否则"树里到底有几行、哪一行收起着"只能靠截图猜。
    pub(crate) fn dump_home(&self) -> serde_json::Value {
        let rows: Vec<serde_json::Value> = session_tree::rows(self)
            .into_iter()
            .map(|r| {
                serde_json::json!({
                    "id": r.id,
                    "depth": r.depth,
                    "expanded": r.expanded,
                    "command": r.command.map(|c| c.key()),
                    // 条目行没有 id，身份用 (哪份列表, 第几条) 表达——脚本据此断言分组。
                    "entry": r.entry.map(|(saved, i)| serde_json::json!({
                        "list": if saved { "saved" } else { "auto" },
                        "index": i,
                    })),
                    "label": r.label,
                })
            })
            .collect();
        serde_json::json!({
            // 现在没有"树显隐"这个状态了：树视图与会话页是两套视图，
            // 判据读这个就知道此刻在哪一边。
            "tree_view": !self.showing_compare(),
            "tree_width": self.metrics.tree_width.value(),
            "tree": {
                "rows": rows,
                // 光标按**下标**记（条目行没有静态 id），另外把该行的 id 一并给出便于断言。
                "cursor": self.session.view().tree_cursor(),
                "selected": self
                    .session.view().tree_cursor()
                    .and_then(|i| session_tree::rows(self).get(i).map(|r| r.id)),
            },
            "tabs": self.session.len(),
            "status": { "sessions": self.session.len() },
        })
    }
}
