//! **当前视图可见项解析**：对齐类（删除 / 剪切 / 复制 / 同步复制）只对当前视图
//! 过滤规则下可见的文件动手。
//!
//! 口径（2026-12-23 搭档定，按纠正修订）：
//! - **折叠只是展开态，不算过滤**：选中文件夹展开为它下面**符合当前过滤器**的文件，
//!   哪怕子项在界面上折叠着、没有出现在 `doc.rows` 里；视图无过滤（`All`）就是该文件夹内
//!   所有本侧存在的文件。因此用完整树快照 + `ViewFilter` 遍历，不能用展平后的 `rows`。
//! - 直接选中的文件行同样纳入（必须在本侧存在，并被当前过滤放行）。
//! - 选中的文件夹行**不**作为递归目录条目交给执行层；只产出文件条目
//!   （`is_dir = false`）。
//! - 同时收集"可能因此变空"的目录链（文件父目录一路到最近的选中目录，含选中目录自己），
//!   交给执行收尾时用 `remove_dir` 清理（非空自然失败，不会误删含隐藏文件的目录）；
//! - 解析后没有文件就是空对象：调用方提示「没有文件被选中」。

use std::collections::BTreeSet;

use pc_core::{dir_prefix_of, parent_rel, Node, RowRef, ViewFilter};

use crate::folder::selection::{SelSide, Selection};
use crate::folder::table::RowVM;

/// 解析结果：文件条目（全部 `is_dir = false`）+ 可以尝试清理的空目录候选。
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
    let selected_dirs: Vec<&str> = rows
        .iter()
        .filter(|r| r.is_dir && !r.rel_path.is_empty() && sel.side_of(r) == Some(side))
        .map(|r| r.rel_path.as_str())
        .collect();

    let mut items: Vec<RowRef> = Vec::new();
    let mut prune: BTreeSet<String> = BTreeSet::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();

    // 1) 直接选中的文件行（必然在当前可见行里）。
    for r in rows {
        if r.is_dir || !r.present(left) || sel.side_of(r) != Some(side) {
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

    // 2) 选中文件夹：从完整树按当前过滤器展开（折叠子项也要算）。
    if let Some(root) = root {
        if !selected_dirs.is_empty() {
            walk_tree(
                root,
                left,
                filter,
                &selected_dirs,
                &mut seen,
                &mut prune,
                &mut items,
            );
        }
    } else {
        // 无树快照（测试/占位）：只能退回展平行；目录归属与空目录候选照常。
        for r in rows {
            if r.is_dir || !r.present(left) {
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

    VisibleTargets {
        items,
        prune_dirs: prune.into_iter().collect(),
    }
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

/// 该目录子树是否与某个选中文件夹有关（自身是选中目录 / 在选中目录之下 / 是选中目录的祖先）。
fn dir_relevant(rel: &str, selected_dirs: &[&str]) -> bool {
    selected_dirs
        .iter()
        .any(|d| *d == rel || dir_prefix_of(d, rel) || dir_prefix_of(rel, d))
}

/// 先目录后文件遍历完整树；只进入与选中文件夹有关的目录。
///
/// 目录节点按 [`Node::passes_filter`] 判断"这棵子树里是否有符合当前过滤器的项"，
/// 文件节点按自身是否命中过滤器 + 选中侧是否存在收集。
fn walk_tree(
    root: &Node,
    left: bool,
    filter: ViewFilter,
    selected_dirs: &[&str],
    seen: &mut BTreeSet<String>,
    prune: &mut BTreeSet<String>,
    items: &mut Vec<RowRef>,
) {
    // 与 `emit_level` 同序：每个层级先目录后文件。
    for want_dir in [true, false] {
        for child in &root.children {
            if child.is_dir != want_dir {
                continue;
            }
            if !child.passes_filter(filter) {
                continue;
            }
            if child.is_dir {
                if dir_relevant(&child.rel_path, selected_dirs) {
                    walk_tree(child, left, filter, selected_dirs, seen, prune, items);
                }
                continue;
            }
            // 只收选中文件夹之下的文件；直接选中的文件已在前面收过。
            let Some(owner) = owner_of(selected_dirs, &child.rel_path) else {
                continue;
            };
            let present = if left { child.has_left } else { child.has_right };
            if !present {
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

    /// 折叠只是展开态：子项不在 `rows` 里，按完整树 + 当前过滤器仍要算可见文件。
    #[test]
    fn collapsed_folder_still_expands_matching_files_from_tree() {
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
        assert_eq!(
            rels(&got),
            vec!["sub/a.txt", "sub/deep/b.txt"],
            "折叠子文件夹里的文件同样算当前视图可见项"
        );
        assert_eq!(
            got.prune_dirs,
            vec!["sub".to_string(), "sub/deep".to_string()]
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
        assert_eq!(
            rels(&all),
            vec!["sub/deep/hidden_same.txt", "sub/diff.txt", "sub/same.txt"]
        );
        let diff = resolve(
            &rows,
            &sel,
            SelSide::Left,
            Some(&tree),
            ViewFilter::Differences,
        );
        assert_eq!(rels(&diff), vec!["sub/diff.txt"]);
        assert!(
            !diff.items.iter().any(|i| i.rel.contains("same")),
            "相同文件被过滤器隐藏，不能删/搬"
        );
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
    fn folder_with_no_visible_files_is_empty_target() {
        let rows = vec![row("sub", true), row("sub/deep", true)];
        let sel = select(&rows, &["sub"], SelSide::Left);
        let got = resolve(&rows, &sel, SelSide::Left, None, ViewFilter::All);
        assert!(got.items.is_empty());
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
        assert!(got.items.is_empty(), "该侧不存在的占位行不算可操作文件");
    }
}
