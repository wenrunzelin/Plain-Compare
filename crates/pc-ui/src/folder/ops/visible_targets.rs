//! **当前视图可见项解析**：对齐类（删除 / 剪切 / 复制 / 同步复制）的操作对象。
//!
//! 口径（2026-12-30 修正：补上「选中的文件夹本身」是操作对象这一条；12-23 的
//! 「视图过滤器隐藏的文件不动」保持不变）：
//! - 过滤判定按**完整树**（`doc.tree.root()`）+ 当前 `ViewFilter` 来，不拿展平的
//!   `doc.rows` 当候选；折叠只是展开态、不算过滤（折叠子项里命中过滤器的文件照样算）。
//! - **目录按子树递归拆解**（2026-12-31 调整）：从每个选中的目录开始逐层判：
//!   - 该目录之下本侧存在的文件**全部命中当前过滤器**（含空文件夹）→ 产出**目录条目**
//!     `RowRef { rel, is_dir: true }`，整棵目录交给执行层：删除会统计并删掉目录本身与
//!     其中的文件/子目录，同步复制会建出目录并计入「目录数」，剪切/复制进剪贴板也以
//!     目录为单位（空文件夹同样可删、可复制）；
//!   - 该目录里还有被当前过滤器隐藏的文件 → **不能**整棵删/搬（会连隐藏文件一起动），
//!     只产出本层命中过滤器的文件，并**继续递归它的子目录**（子目录全可见同样产出目录
//!     条目，部分可见继续向下）。父目录有隐藏文件，不等于其中完全可见的子目录也被拆成
//!     文件（2026-12-31 实测：选中「5 音乐播放器」漏选「0 音乐播放器」）；
//!   - 逐文件那一层收集目录清理候选链（`prune_dirs`）：执行后按深到浅 `remove_dir`
//!     清理真正变空的目录（里面还有隐藏文件时自然失败，不会误删）。
//! - 隐式子目录只有**本侧存在且当前视图可见**（`passes_filter`）才参与；被过滤器隐藏的
//!   目录不动。
//! - 直接选中的文件行照常纳入（本侧存在且被过滤器放行）；已被目录条目覆盖的子项不重复产出。
//! - 嵌套选中的目录：祖先已是目录条目时子目录不再单列；祖先按子树拆解时，完全可见的
//!   子目录（选中的或未选中的）都只产出一个目录条目（覆盖的文件集合互不重叠）。

use std::collections::BTreeSet;

use pc_core::{dir_prefix_of, parent_rel, Node, RowRef, ViewFilter};

use crate::folder::selection::{SelSide, Selection};
use crate::folder::table::RowVM;

/// 解析结果：操作对象条目（可见文件，以及「全部内容都可见」的选中目录——`is_dir = true`）
/// + 逐文件展开时可能变空的目录清理候选。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct VisibleTargets {
    pub items: Vec<RowRef>,
    pub prune_dirs: Vec<String>,
}

/// 按当前过滤规则的完整树（忽略展开/折叠）、当前可见行中的选中集，算出本次操作的目标。
///
/// `root` 为空时退回只扫 `rows`（诊断假行/无树测试）；有树时必须用树 + `filter` 展开，
/// 这样折叠目录里的可见文件同样算操作对象（折叠 ≠ 被过滤器隐藏）。
pub(crate) fn resolve(
    rows: &[RowVM],
    sel: &Selection,
    side: SelSide,
    root: Option<&Node>,
    filter: ViewFilter,
) -> VisibleTargets {
    let left = side.is_left();
    // 选中的文件夹行（本侧有这一项），浅的在前：祖先先决定「整棵 / 逐文件」。
    let mut selected_dirs: Vec<&str> = rows
        .iter()
        .filter(|r| {
            r.is_dir
                && !r.rel_path.is_empty()
                && r.present(left)
                && sel.side_of(r) == Some(side)
        })
        .map(|r| r.rel_path.as_str())
        .collect();
    selected_dirs.sort_by(|a, b| depth_of(a).cmp(&depth_of(b)).then_with(|| a.cmp(b)));

    let mut items: Vec<RowRef> = Vec::new();
    let mut prune: BTreeSet<String> = BTreeSet::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    // 以目录条目（is_dir=true）整棵操作的选择目录；其子树不再逐文件产出。
    let mut dir_targets: Vec<String> = Vec::new();

    match root {
        Some(root) => {
            // 1) 选中的目录：**按子树递归拆解**（2026-12-31 调整修复思路）。
            //    不再只对“选中的那个目录”判一次全可见，而是对整棵被选中子树逐层判：
            //    - 该层内容全部可见（含空目录）→ 产出目录条目，整棵交给执行层；
            //    - 该层有被过滤器隐藏的文件 → 只产出本层可见文件，并继续递归子目录。
            //    这样父目录有隐藏文件时，里面内容完全可见的子目录仍作为目录条目进目标集
            //    （删除/复制按目录算，目录数统计正确）。
            for d in &selected_dirs {
                if dir_targets.iter().any(|t| is_under_or_eq(d, t)) {
                    continue;
                }
                let Some(node) = find_dir_node(root, d) else {
                    continue;
                };
                collect_dir_subtree(
                    node,
                    left,
                    filter,
                    d,
                    true,
                    &mut dir_targets,
                    &mut seen,
                    &mut prune,
                    &mut items,
                );
            }
            // 2) 直接选中的文件行（在可见行里，且不在目录条目的子树里）。
            for r in rows {
                if r.is_dir || !r.present(left) || sel.side_of(r) != Some(side) {
                    continue;
                }
                if dir_targets.iter().any(|t| is_under_or_eq(&r.rel_path, t)) {
                    continue;
                }
                if !seen.insert(r.rel_path.clone()) {
                    continue;
                }
                if let Some(owner) = owner_of(&selected_dirs, &r.rel_path) {
                    add_prune_chain(&mut prune, &r.rel_path, owner);
                }
                items.push(RowRef {
                    rel: r.rel_path.clone(),
                    is_dir: false,
                });
            }
        }
        None => {
            // 无树快照（测试/占位）：只能看展平行。
            // 选中文件夹下没有任何本侧文件行（空文件夹）→ 以目录条目为操作对象；
            // 有文件行则照旧逐文件展开并附清理链。
            for d in &selected_dirs {
                if dir_targets.iter().any(|t| is_under_or_eq(d, t)) {
                    continue;
                }
                let has_file_row = rows
                    .iter()
                    .any(|r| !r.is_dir && r.present(left) && dir_prefix_of(d, &r.rel_path));
                if !has_file_row {
                    dir_targets.push((*d).to_string());
                    items.push(RowRef {
                        rel: (*d).to_string(),
                        is_dir: true,
                    });
                }
            }
            // 直接选中的文件行。
            for r in rows {
                if r.is_dir || !r.present(left) || sel.side_of(r) != Some(side) {
                    continue;
                }
                if dir_targets.iter().any(|t| is_under_or_eq(&r.rel_path, t)) {
                    continue;
                }
                if !seen.insert(r.rel_path.clone()) {
                    continue;
                }
                if let Some(owner) = owner_of(&selected_dirs, &r.rel_path) {
                    add_prune_chain(&mut prune, &r.rel_path, owner);
                }
                items.push(RowRef {
                    rel: r.rel_path.clone(),
                    is_dir: false,
                });
            }
            // 选中文件夹下的其余本侧文件行（展平行）。
            for r in rows {
                if r.is_dir || !r.present(left) {
                    continue;
                }
                if dir_targets.iter().any(|t| is_under_or_eq(&r.rel_path, t)) {
                    continue;
                }
                let Some(owner) = owner_of(&selected_dirs, &r.rel_path) else {
                    continue;
                };
                if !seen.insert(r.rel_path.clone()) {
                    continue;
                }
                add_prune_chain(&mut prune, &r.rel_path, owner);
                items.push(RowRef {
                    rel: r.rel_path.clone(),
                    is_dir: false,
                });
            }
        }
    }

    VisibleTargets {
        items,
        prune_dirs: prune.into_iter().collect(),
    }
}

/// 某一项与剪贴板里待搬的树是否重叠：等于剪贴板项、在某个剪贴板项之下，
/// 或者**本身是某个剪贴板项的祖先目录**。
///
/// 第三项不能少：部分可见目录进剪贴板时存的是展开后的**可见文件**（全可见层才是目录条目）；
/// 用户复制后保持选中直接粘贴时，选中的正是这些文件的祖先目录；若只判「选中项在剪贴板项
/// 之下」，就会误判成「没指定落点」→ `Into(自己)` → 每个文件都落到原位、全部 `Blocked` →
/// 统计为 0。凡是与待搬树重叠的选中项都不能当落点（交给默认的镜像到对侧）。
pub(crate) fn overlaps_clip(rel: &str, items: &[RowRef]) -> bool {
    !rel.is_empty()
        && items.iter().any(|i| {
            i.rel == rel || dir_prefix_of(&i.rel, rel) || dir_prefix_of(rel, &i.rel)
        })
}

/// 最近的（路径最深的）选中文件夹祖先。
fn owner_of<'a>(dirs: &[&'a str], rel: &str) -> Option<&'a str> {
    dirs.iter()
        .copied()
        .filter(|d| dir_prefix_of(d, rel))
        .max_by_key(|d| d.len())
}

/// 把 `rel` 的父目录一路记到 `owner`（含 `owner` 自己）。
fn add_prune_chain(prune: &mut BTreeSet<String>, rel: &str, owner: &str) {
    let mut cur = parent_rel(rel);
    loop {
        if cur.is_empty() {
            break;
        }
        prune.insert(cur.to_string());
        if cur == owner {
            break;
        }
        cur = parent_rel(cur);
    }
}

/// 递归拆解一个被选中目录的子树（[`resolve`] 的树分支共用这一份）：
///
/// - 目录下本侧存在的文件全部可见（`has_hidden_files == false`，空目录也满足）→
///   产出**目录条目** `is_dir = true`（整棵交给执行层；子树不再展开、不进清理链）；
/// - 有隐藏文件 → 本层只收可见文件（附清理链，清理链止于 `owner`），并继续递归它的
///   子目录；隐式子目录只有本侧存在且 `passes_filter` 为真才参与（隐藏目录不动）。
///
/// `explicit` = 用户直接选中的目录（行本身可见，不再过 `passes_filter`）；
/// `owner` = 触发这次拆解的选中目录（清理链的停靠点）。
#[allow(clippy::too_many_arguments)]
fn collect_dir_subtree(
    node: &Node,
    left: bool,
    filter: ViewFilter,
    owner: &str,
    explicit: bool,
    dir_targets: &mut Vec<String>,
    seen: &mut BTreeSet<String>,
    prune: &mut BTreeSet<String>,
    items: &mut Vec<RowRef>,
) {
    if dir_targets.iter().any(|t| is_under_or_eq(&node.rel_path, t)) {
        return;
    }
    let present = if left { node.has_left } else { node.has_right };
    if !explicit && (!present || !node.passes_filter(filter)) {
        return;
    }
    if !has_hidden_files(node, left, filter) {
        dir_targets.push(node.rel_path.clone());
        items.push(RowRef {
            rel: node.rel_path.clone(),
            is_dir: true,
        });
        return;
    }
    // 先目录后文件：与展平行顺序一致（同一层目录条目排在文件前面）。
    for child in node.children.iter().filter(|c| c.is_dir) {
        collect_dir_subtree(
            child,
            left,
            filter,
            owner,
            false,
            dir_targets,
            seen,
            prune,
            items,
        );
    }
    for child in node.children.iter().filter(|c| !c.is_dir) {
        let present = if left { child.has_left } else { child.has_right };
        if !present || !child.passes_filter(filter) {
            continue;
        }
        if !seen.insert(child.rel_path.clone()) {
            continue;
        }
        add_prune_chain(prune, &child.rel_path, owner);
        items.push(RowRef {
            rel: child.rel_path.clone(),
            is_dir: false,
        });
    }
}

fn depth_of(rel: &str) -> usize {
    rel.matches('/').count()
}

/// `rel` 是否就是 `dir` 或在 `dir` 之下。
fn is_under_or_eq(rel: &str, dir: &str) -> bool {
    rel == dir || dir_prefix_of(dir, rel)
}

/// 按相对路径在完整树里找目录节点（`rel` 形如 `sub` / `sub/deep`）。
fn find_dir_node<'a>(node: &'a Node, rel: &str) -> Option<&'a Node> {
    for c in &node.children {
        if !c.is_dir {
            continue;
        }
        if c.rel_path == rel {
            return Some(c);
        }
        if dir_prefix_of(&c.rel_path, rel) {
            if let Some(n) = find_dir_node(c, rel) {
                return Some(n);
            }
        }
    }
    None
}

/// 该目录之下本侧存在的文件里，有没有被当前 `filter` 隐藏的（不在视图里显示）。
/// 递归不按过滤器剪枝：目录本身被过滤掉不代表里面没有被隐藏的文件。
fn has_hidden_files(node: &Node, left: bool, filter: ViewFilter) -> bool {
    for child in &node.children {
        if child.is_dir {
            if has_hidden_files(child, left, filter) {
                return true;
            }
        } else {
            let present = if left { child.has_left } else { child.has_right };
            if present && !child.passes_filter(filter) {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::selection::Key;
    use crate::folder::table::RowVM;
    use pc_core::{Resolution, RowKind, RowStatus, SideDisp, Verdict};

    fn row(rel: &str, is_dir: bool) -> RowVM {
        let mut r = RowVM::dummy(0);
        r.rel_path = rel.to_string();
        r.is_dir = is_dir;
        r.row_kind = RowKind::Both;
        r.left_shape.present = true;
        r.right_shape.present = true;
        r
    }

    fn select(rows: &[RowVM], names: &[&str], side: SelSide) -> Selection {
        let mut sel = Selection::default();
        let keys: Vec<(String, &'static str)> = rows
            .iter()
            .filter(|r| names.contains(&r.rel_path.as_str()))
            .map(|r| {
                let k = Key::of(r);
                (k.rel().to_string(), k.kind())
            })
            .collect();
        sel.select_keys(keys, side);
        sel.set_target_side(side);
        sel
    }

    fn node(
        rel: &str,
        is_dir: bool,
        status: RowStatus,
        left: bool,
        right: bool,
        children: Vec<Node>,
    ) -> Node {
        Node {
            rel_path: rel.to_string(),
            left: None,
            right: None,
            kind: RowKind::Both,
            verdict: Verdict {
                status,
                level_used: 1,
            },
            is_dir,
            group_is_dir: is_dir,
            has_left: left,
            has_right: right,
            children,
            left_disp: if left {
                SideDisp::Same
            } else {
                SideDisp::None
            },
            right_disp: if right {
                SideDisp::Same
            } else {
                SideDisp::None
            },
            bubbled: status,
        }
    }

    fn root(children: Vec<Node>) -> Node {
        node(
            "",
            true,
            RowStatus::Same(Resolution::Meta),
            true,
            true,
            children,
        )
    }

    fn rels(got: &VisibleTargets) -> Vec<&str> {
        let mut v: Vec<&str> = got.items.iter().map(|i| i.rel.as_str()).collect();
        v.sort_unstable();
        v
    }

    #[test]
    fn selected_folder_expands_to_visible_files_and_prune_chain() {
        let rows = vec![
            row("sub", true),
            row("sub/a.txt", false),
            row("sub/deep", true),
            row("sub/deep/b.txt", false),
            row("other.txt", false),
        ];
        let sel = select(&rows, &["sub"], SelSide::Left);
        let got = resolve(&rows, &sel, SelSide::Left, None, ViewFilter::All);
        let rels: Vec<&str> = got.items.iter().map(|i| i.rel.as_str()).collect();
        assert_eq!(rels, vec!["sub/a.txt", "sub/deep/b.txt"]);
        assert!(got.items.iter().all(|i| !i.is_dir));
        assert_eq!(
            got.prune_dirs,
            vec!["sub".to_string(), "sub/deep".to_string()],
            "候选含子目录与所选文件夹自身"
        );
    }

    /// 折叠只是展开态：子项不在 `rows` 里，但按完整树全部内容都可见 → 选中文件夹
    /// 整棵作为目录条目（不是展开成一串文件）。
    #[test]
    fn collapsed_folder_with_all_content_visible_is_dir_target() {
        // 界面上 sub 处于折叠态：rows 只有这一行。
        let rows = vec![row("sub", true)];
        let sel = select(&rows, &["sub"], SelSide::Left);
        let tree = root(vec![node(
            "sub",
            true,
            RowStatus::LeftOnly,
            true,
            true,
            vec![
                node("sub/a.txt", false, RowStatus::LeftOnly, true, false, vec![]),
                node(
                    "sub/deep",
                    true,
                    RowStatus::LeftOnly,
                    true,
                    true,
                    vec![node(
                        "sub/deep/b.txt",
                        false,
                        RowStatus::LeftOnly,
                        true,
                        false,
                        vec![],
                    )],
                ),
            ],
        )]);
        let got = resolve(&rows, &sel, SelSide::Left, Some(&tree), ViewFilter::All);
        assert_eq!(rels(&got), vec!["sub"], "内容全部可见：整棵目录作为目录条目");
        assert!(got.items[0].is_dir, "目录条目 is_dir=true（交给执行层整棵处理）");
        assert!(
            got.prune_dirs.is_empty(),
            "整棵删/搬不需要再逐条清理目录"
        );
    }

    /// 折叠目录里有被过滤器隐藏的文件时，不整棵交付，只展开可见文件并带清理链。
    #[test]
    fn collapsed_folder_with_hidden_file_expands_only_visible_files() {
        let rows = vec![row("sub", true)];
        let sel = select(&rows, &["sub"], SelSide::Left);
        let tree = root(vec![node(
            "sub",
            true,
            RowStatus::LeftNewer,
            true,
            true,
            vec![
                node(
                    "sub/same.txt",
                    false,
                    RowStatus::Same(Resolution::Meta),
                    true,
                    true,
                    vec![],
                ),
                node(
                    "sub/diff.txt",
                    false,
                    RowStatus::LeftNewer,
                    true,
                    true,
                    vec![],
                ),
            ],
        )]);
        let got = resolve(
            &rows,
            &sel,
            SelSide::Left,
            Some(&tree),
            ViewFilter::Differences,
        );
        assert_eq!(rels(&got), vec!["sub/diff.txt"], "隐藏的相同文件不动");
        assert!(got.items.iter().all(|i| !i.is_dir));
        assert_eq!(got.prune_dirs, vec!["sub".to_string()]);
    }

    /// 空文件夹本身就是操作对象：选中它删除/复制要产出目录条目，而不是「没有文件被选中」。
    #[test]
    fn empty_folder_with_tree_is_dir_target() {
        let rows = vec![row("empty", true)];
        let sel = select(&rows, &["empty"], SelSide::Left);
        let tree = root(vec![node(
            "empty",
            true,
            RowStatus::Same(Resolution::Meta),
            true,
            true,
            vec![],
        )]);
        for filter in [ViewFilter::All, ViewFilter::Differences] {
            let got = resolve(&rows, &sel, SelSide::Left, Some(&tree), filter);
            assert_eq!(
                got.items,
                vec![RowRef {
                    rel: "empty".to_string(),
                    is_dir: true
                }],
                "{filter:?} 下空文件夹都有目录条目"
            );
            assert!(got.prune_dirs.is_empty());
        }
    }

    /// 差异过滤器下选中文件夹，里面每个文件都仍可见（没有文件被过滤掉）→ 目录条目，
    /// 删除统计才有「目录」可报（实测：曾报 0 个目录）。
    #[test]
    fn folder_without_filtered_files_is_dir_target_under_differences_filter() {
        let rows = vec![row("sub", true), row("sub/diff.txt", false)];
        let sel = select(&rows, &["sub"], SelSide::Left);
        let tree = root(vec![node(
            "sub",
            true,
            RowStatus::LeftNewer,
            true,
            true,
            vec![node(
                "sub/diff.txt",
                false,
                RowStatus::LeftNewer,
                true,
                true,
                vec![],
            )],
        )]);
        let got = resolve(
            &rows,
            &sel,
            SelSide::Left,
            Some(&tree),
            ViewFilter::Differences,
        );
        assert_eq!(
            got.items,
            vec![RowRef {
                rel: "sub".to_string(),
                is_dir: true
            }],
            "没有文件被过滤掉 → 选中文件夹整棵作为目录条目"
        );
        assert!(got.prune_dirs.is_empty());
    }

    /// 父目录有隐藏文件（逐文件展开），但被选中的子目录内容全可见 → 子目录仍作为
    /// 目录条目，且父目录展开不重复收它下面的文件。
    #[test]
    fn nested_fully_visible_dir_target_is_not_duplicated_by_parent_expansion() {
        let rows = vec![row("sub", true), row("sub/deep", true)];
        let sel = select(&rows, &["sub", "sub/deep"], SelSide::Left);
        let tree = root(vec![node(
            "sub",
            true,
            RowStatus::LeftNewer,
            true,
            true,
            vec![
                node(
                    "sub/same.txt",
                    false,
                    RowStatus::Same(Resolution::Meta),
                    true,
                    true,
                    vec![],
                ),
                node(
                    "sub/diff.txt",
                    false,
                    RowStatus::LeftNewer,
                    true,
                    true,
                    vec![],
                ),
                node(
                    "sub/deep",
                    true,
                    RowStatus::LeftNewer,
                    true,
                    true,
                    vec![node(
                        "sub/deep/d2.txt",
                        false,
                        RowStatus::LeftNewer,
                        true,
                        true,
                        vec![],
                    )],
                ),
            ],
        )]);
        let got = resolve(
            &rows,
            &sel,
            SelSide::Left,
            Some(&tree),
            ViewFilter::Differences,
        );
        let mut rels: Vec<(&str, bool)> =
            got.items.iter().map(|i| (i.rel.as_str(), i.is_dir)).collect();
        rels.sort_unstable();
        assert_eq!(
            rels,
            vec![("sub/deep", true), ("sub/diff.txt", false)],
            "deep 整棵为目录条目；sub 只补可见文件，不重复 deep 下文件"
        );
        assert_eq!(got.prune_dirs, vec!["sub".to_string()]);
    }

    /// 2026-12-31 实测的缺陷：选中父目录（它里面有被过滤器隐藏的文件）删除时，
    /// 之前只把它拆成可见文件，里面**内容完全可见的子目录**被拆散、漏选目录本身。
    /// 新口径：递归拆解——该子目录仍产出目录条目（删除/复制按目录算、目录数统计对）。
    #[test]
    fn fully_visible_child_dir_under_hidden_parent_is_dir_target() {
        let rows = vec![row("sub", true), row("sub/child", true)];
        let sel = select(&rows, &["sub"], SelSide::Left);
        let tree = root(vec![node(
            "sub",
            true,
            RowStatus::LeftNewer,
            true,
            true,
            vec![
                node(
                    "sub/same.txt",
                    false,
                    RowStatus::Same(Resolution::Meta),
                    true,
                    true,
                    vec![],
                ),
                node(
                    "sub/diff.txt",
                    false,
                    RowStatus::LeftNewer,
                    true,
                    true,
                    vec![],
                ),
                node(
                    "sub/child",
                    true,
                    RowStatus::LeftNewer,
                    true,
                    true,
                    vec![node(
                        "sub/child/inner.txt",
                        false,
                        RowStatus::LeftNewer,
                        true,
                        true,
                        vec![],
                    )],
                ),
            ],
        )]);
        let got = resolve(
            &rows,
            &sel,
            SelSide::Left,
            Some(&tree),
            ViewFilter::Differences,
        );
        let mut items: Vec<(&str, bool)> =
            got.items.iter().map(|i| (i.rel.as_str(), i.is_dir)).collect();
        items.sort_unstable();
        assert_eq!(
            items,
            vec![("sub/child", true), ("sub/diff.txt", false)],
            "父目录有隐藏文件只能逐层：本层可见文件照收，完全可见的子目录仍是目录条目"
        );
        assert_eq!(
            got.prune_dirs,
            vec!["sub".to_string()],
            "已作为目录条目的子目录不再进清理链；清理链止于选中的父目录"
        );
    }

    /// 逐层递归：部分可见的子目录继续向下；完全可见的孙目录仍成为目录条目，
    /// 部分可见子目录里的可见文件照收并带上清理链。
    #[test]
    fn partially_visible_child_dir_descends_and_keeps_visible_grandchild_dir() {
        let rows = vec![row("sub", true), row("sub/mid", true)];
        let sel = select(&rows, &["sub"], SelSide::Left);
        let tree = root(vec![node(
            "sub",
            true,
            RowStatus::LeftNewer,
            true,
            true,
            vec![node(
                "sub/mid",
                true,
                RowStatus::LeftNewer,
                true,
                true,
                vec![
                    node(
                        "sub/mid/hidden_same.txt",
                        false,
                        RowStatus::Same(Resolution::Meta),
                        true,
                        true,
                        vec![],
                    ),
                    node(
                        "sub/mid/vis.txt",
                        false,
                        RowStatus::LeftNewer,
                        true,
                        true,
                        vec![],
                    ),
                    node(
                        "sub/mid/grand",
                        true,
                        RowStatus::LeftNewer,
                        true,
                        true,
                        vec![node(
                            "sub/mid/grand/g.txt",
                            false,
                            RowStatus::LeftNewer,
                            true,
                            true,
                            vec![],
                        )],
                    ),
                ],
            )],
        )]);
        let got = resolve(
            &rows,
            &sel,
            SelSide::Left,
            Some(&tree),
            ViewFilter::Differences,
        );
        let mut items: Vec<(&str, bool)> =
            got.items.iter().map(|i| (i.rel.as_str(), i.is_dir)).collect();
        items.sort_unstable();
        assert_eq!(
            items,
            vec![("sub/mid/grand", true), ("sub/mid/vis.txt", false)],
            "mid 有隐藏文件 → 逐层；grand 全可见 → 目录条目"
        );
        assert_eq!(
            got.prune_dirs,
            vec!["sub".to_string(), "sub/mid".to_string()],
            "可见文件的清理链覆盖 mid（含隐藏文件时 remove_dir 会自然失败）与 sub"
        );
    }

    /// 当前过滤器隐藏的相同文件不参与；文件夹里没有命中过滤器的文件时目标为空。
    #[test]
    fn tree_expansion_respects_current_filter() {
        let rows = vec![row("sub", true)];
        let sel = select(&rows, &["sub"], SelSide::Left);
        let tree = root(vec![node(
            "sub",
            true,
            RowStatus::LeftNewer,
            true,
            true,
            vec![
                node(
                    "sub/same.txt",
                    false,
                    RowStatus::Same(Resolution::Meta),
                    true,
                    true,
                    vec![],
                ),
                node(
                    "sub/diff.txt",
                    false,
                    RowStatus::LeftNewer,
                    true,
                    true,
                    vec![],
                ),
                node(
                    "sub/deep",
                    true,
                    RowStatus::LeftNewer,
                    true,
                    true,
                    vec![node(
                        "sub/deep/hidden_same.txt",
                        false,
                        RowStatus::Same(Resolution::Meta),
                        true,
                        true,
                        vec![],
                    )],
                ),
            ],
        )]);
        let all = resolve(&rows, &sel, SelSide::Left, Some(&tree), ViewFilter::All);
        assert_eq!(rels(&all), vec!["sub"], "全部内容可见 → 目录条目");
        assert!(all.items[0].is_dir);
        let diff = resolve(
            &rows,
            &sel,
            SelSide::Left,
            Some(&tree),
            ViewFilter::Differences,
        );
        assert_eq!(rels(&diff), vec!["sub/diff.txt"]);
        assert!(diff.items.iter().all(|i| !i.is_dir), "有隐藏文件 → 逐文件");
        assert!(
            !diff.items.iter().any(|i| i.rel.contains("same")),
            "相同文件被过滤器隐藏，不能删/搬"
        );
        assert_eq!(diff.prune_dirs, vec!["sub".to_string()]);
        let unique = resolve(
            &rows,
            &sel,
            SelSide::Left,
            Some(&tree),
            ViewFilter::Unique,
        );
        assert!(unique.items.is_empty(), "没有独有文件时操作对象为空");
    }

    #[test]
    fn empty_selected_folder_without_tree_is_dir_target() {
        let rows = vec![row("sub", true), row("sub/deep", true)];
        let sel = select(&rows, &["sub"], SelSide::Left);
        let got = resolve(&rows, &sel, SelSide::Left, None, ViewFilter::All);
        assert_eq!(rels(&got), vec!["sub"], "空文件夹仍是操作对象（目录条目）");
        assert!(got.items[0].is_dir);
        assert!(got.prune_dirs.is_empty());
    }

    #[test]
    fn selected_file_directly_has_no_prune_chain() {
        let rows = vec![
            row("sub", true),
            row("sub/a.txt", false),
            row("sub/b.txt", false),
        ];
        let sel = select(&rows, &["sub/a.txt"], SelSide::Left);
        let got = resolve(&rows, &sel, SelSide::Left, None, ViewFilter::All);
        assert_eq!(got.items.len(), 1);
        assert_eq!(got.items[0].rel, "sub/a.txt");
        assert!(got.prune_dirs.is_empty(), "单独选文件不替用户删父目录");
    }

    #[test]
    fn folder_plus_direct_file_unions_without_duplicates() {
        let rows = vec![
            row("sub", true),
            row("sub/a.txt", false),
            row("sub/b.txt", false),
        ];
        let sel = select(&rows, &["sub", "sub/a.txt"], SelSide::Left);
        let got = resolve(&rows, &sel, SelSide::Left, None, ViewFilter::All);
        let rels: Vec<&str> = got.items.iter().map(|i| i.rel.as_str()).collect();
        assert_eq!(rels, vec!["sub/a.txt", "sub/b.txt"]);
        assert_eq!(got.prune_dirs, vec!["sub".to_string()]);
    }

    #[test]
    fn nested_selected_folders_prune_only_up_to_deepest_owner() {
        let rows = vec![
            row("sub", true),
            row("sub/deep", true),
            row("sub/deep/a.txt", false),
        ];
        let sel = select(&rows, &["sub", "sub/deep"], SelSide::Left);
        let got = resolve(&rows, &sel, SelSide::Left, None, ViewFilter::All);
        assert_eq!(got.items.len(), 1);
        assert_eq!(got.prune_dirs, vec!["sub/deep".to_string()]);
    }

    #[test]
    fn placeholder_side_rows_are_not_targets() {
        let mut absent = row("sub/x.txt", false);
        absent.left_shape.present = false;
        let rows = vec![row("sub", true), absent];
        let sel = select(&rows, &["sub"], SelSide::Left);
        let got = resolve(&rows, &sel, SelSide::Left, None, ViewFilter::All);
        assert!(
            got.items.iter().all(|i| i.rel != "sub/x.txt"),
            "该侧不存在的占位行不算可操作文件"
        );
        assert_eq!(rels(&got), vec!["sub"], "该侧存在的空文件夹作为目录条目");
        assert!(got.items[0].is_dir);
    }

    /// 全独有目录：不论选中是点选、框选还是算法落选，目标集都是同一个目录条目（整棵）。
    ///
    /// 模型只有一套：会话规则在建树时已过滤 → 视图过滤器在展开选中目录时按同一
    /// `ViewFilter` 判定 → 折叠只是展开态。各入口只负责造选中集，不各自判断一次。
    #[test]
    fn selection_from_any_gesture_resolves_to_same_targets() {
        use crate::folder::selection::SelSide;
        let rows = vec![
            row("onlydir", true),
            row("onlydir/a.txt", false),
            row("onlydir/b.txt", false),
            row("other", true),
        ];
        let mut tree = root(vec![
            node(
                "onlydir",
                true,
                RowStatus::LeftOnly,
                true,
                false,
                vec![
                    node("onlydir/a.txt", false, RowStatus::LeftOnly, true, false, vec![]),
                    node("onlydir/b.txt", false, RowStatus::LeftOnly, true, false, vec![]),
                ],
            ),
            node("other", true, RowStatus::Same(Resolution::Meta), true, true, vec![]),
        ]);
        tree.has_right = true;

        let mut by_click = Selection::default();
        by_click.click(&rows, 0, SelSide::Left, false, false);
        let mut by_drag = Selection::default();
        by_drag.drag_band(&rows, Some((0, 1)), SelSide::Left);
        let mut by_algorithm = Selection::default();
        by_algorithm.select_keys([("onlydir".to_string(), "both")], SelSide::Left);

        // 折叠态：rows 只有目录行；展开态再加两行子项，选中仍只在目录行上。
        let collapsed = &rows[..1];
        for (name, sel, rws) in [
            ("click", &by_click, &rows[..]),
            ("drag", &by_drag, &rows[..]),
            ("algorithm", &by_algorithm, &rows[..]),
            ("click-collapsed", &by_click, collapsed),
        ] {
            let got = resolve(rws, sel, SelSide::Left, Some(&tree), ViewFilter::All);
            assert_eq!(
                got.items,
                vec![RowRef {
                    rel: "onlydir".to_string(),
                    is_dir: true
                }],
                "{name} 入口应落到同一个目录条目"
            );
        }
    }

    #[test]
    fn clip_overlap_treats_selected_ancestor_dir_as_part_of_clip_tree() {
        let files = vec![
            RowRef { rel: "onlydir/a.txt".into(), is_dir: false },
            RowRef { rel: "onlydir/b.txt".into(), is_dir: false },
        ];
        // 复制目录后剪贴板里是它下面的文件：选中它本身再粘贴属于「同一棵树」，不能当落点。
        assert!(overlaps_clip("onlydir", &files));
        assert!(overlaps_clip("onlydir/a.txt", &files));
        // 无关目录 / 更深一层的新目录仍可当落点（往里面粘）。
        assert!(!overlaps_clip("other", &files));
        assert!(!overlaps_clip("onlydir/sub", &files));
        assert!(!overlaps_clip("", &files));
        // 剪贴板里带目录项（旧形态）时，它下面的目录同样算重叠。
        let with_dir = vec![RowRef { rel: "onlydir".into(), is_dir: true }];
        assert!(overlaps_clip("onlydir", &with_dir));
        assert!(overlaps_clip("onlydir/sub", &with_dir));
    }
}
