//! 行模型构造（M7/M8 前置）：`FlatRow` / `LiveRow` → 一行视图模型 `RowVM`。
//!
//! **格式化不在这里**：只搬数值与关系，显示口径留渲染（core 不认千分位/本地时间）。

pub(crate) fn row_from_live(lr: &pc_core::LiveRow, expanded: bool) -> crate::table::RowVM {
    let n = &lr.node;
    let shape = pc_core::TreeShape {
        through: 0,
        last: false,
        present: true,
    };
    crate::table::RowVM {
        depth: lr.depth,
        rel_path: n.rel_path.clone(),
        row_kind: n.kind,
        name: n.name().to_string(),
        right_name: match (&n.left, &n.right) {
            (Some(l), Some(rt)) if l.name != rt.name => rt.name.clone(),
            _ => String::new(),
        },
        left_size: n.left.as_ref().map(|e| e.meta.size).unwrap_or(0),
        right_size: n.right.as_ref().map(|e| e.meta.size).unwrap_or(0),
        left_mtime: n.left.as_ref().map(|e| e.meta.mtime_ns).unwrap_or(0),
        right_mtime: n.right.as_ref().map(|e| e.meta.mtime_ns).unwrap_or(0),
        left_is_dir: n.left.as_ref().is_some_and(|e| e.meta.is_dir),
        right_is_dir: n.right.as_ref().is_some_and(|e| e.meta.is_dir),
        left_disp: n.left_disp,
        right_disp: n.right_disp,
        rel: n.relation(),
        special: matches!(n.bubbled, pc_core::RowStatus::SpecialDiff),
        has_children: lr.has_children,
        expanded,
        is_dir: n.is_dir,
        unverified: false,
        left_shape: shape,
        right_shape: shape,
    }
}

pub(crate) fn row_from(r: &pc_core::FlatRow<'_>) -> crate::table::RowVM {
    let n = r.node;
    let name = n.name().to_string();
    // 两侧同名（绝大多数）不存第二份：十万行省十兆。
    let right_name = match (&n.left, &n.right) {
        (Some(l), Some(rt)) if l.name != rt.name => rt.name.clone(),
        _ => String::new(),
    };
    // **只搬数值，不格式化**：格式化是每行成本，提前算就是把 O(总行数) 压在主线程上
    // （10 万条目光这一步就 13 秒）。渲染时只对可见的几十行做。
    let size_of = |e: Option<&pc_core::RawEntry>| -> u64 {
        e.map(|e| e.meta.size).unwrap_or(0)
    };
    let time_of = |e: Option<&pc_core::RawEntry>| -> i64 {
        e.map(|e| e.meta.mtime_ns).unwrap_or(0)
    };
    let is_dir_of = |e: Option<&pc_core::RawEntry>| -> bool {
        e.is_some_and(|e| e.meta.is_dir)
    };
    crate::table::RowVM {
        depth: r.depth,
        rel_path: n.rel_path.clone(),
        row_kind: n.kind,
        name,
        right_name,
        left_size: size_of(n.left.as_ref()),
        right_size: size_of(n.right.as_ref()),
        left_mtime: time_of(n.left.as_ref()),
        right_mtime: time_of(n.right.as_ref()),
        left_is_dir: is_dir_of(n.left.as_ref()),
        right_is_dir: is_dir_of(n.right.as_ref()),
        left_disp: n.left_disp,
        right_disp: n.right_disp,
        rel: n.relation(),
        // 整行橙黄底读的是**冒泡**状态，不是关系：含特别差异项的目录也要铺底。
        special: matches!(n.bubbled, pc_core::RowStatus::SpecialDiff),
        has_children: r.has_children,
        expanded: r.expanded,
        is_dir: n.is_dir,
        unverified: false,
        left_shape: r.left,
        right_shape: r.right,
    }
}
