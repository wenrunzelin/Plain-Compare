//! 相对路径 ↔ 系统路径，以及"父子包含"判据。
//!
//! Rel 一律用 `/` 分隔（与树的 `rel_path` 同形）；系统路径由两侧根 + Rel 拼出来。
//! Windows 的 `\\` 不在这里出现——`std::fs` 两条斜线都吃，而 core 里写死反斜线
//! 就等于把平台写进了判定层（02-§8.8 的可移植性约定）。
//!
//! **拼接规则只此一份**：驱动、判据、界面都用它。各拼各的，迟早出现
//! "判据觉得在子目录里、实际拼出来的路径不在"。

/// 根 + Rel → 系统路径。`rel` 为空时就是根本身。
///
/// **分隔符沿用根的写法**：根是 `D:\L` 就拼出 `D:\L\a\b`，根是 `/L` 就拼出 `/L/a/b`。
/// 不写死某一种，是因为 core 不该知道平台（02-§8.8）；但输出必须是**单一形态**——
/// 一半反斜线一半斜线的路径，判据比对字符串时立刻出假差异。
pub fn join_rel(root: &str, rel: &str) -> String {
    if rel.is_empty() {
        return root.to_string();
    }
    let sep = if root.contains('\\') { '\\' } else { '/' };
    let mut s = root.trim_end_matches(['\\', '/']).to_string();
    // 根是卷根（`D:\` / `D:/`）时上面会削成 `D:`，补回来。
    if s.len() == 2 && s.as_bytes()[1] == b':' {
        s.push(sep);
    }
    let mut out = s;
    for seg in rel.split('/').filter(|s| !s.is_empty()) {
        // 卷根补完已经带了一个分隔符，这里不能再加一个（否则 `D:\\a`）。
        if !out.ends_with(sep) {
            out.push(sep);
        }
        out.push_str(seg);
    }
    out
}

/// 上一级 Rel（`a/b/c` → `a/b`，`a` → `''`）。
pub fn parent_rel(rel: &str) -> &str {
    match rel.rfind('/') {
        Some(i) => &rel[..i],
        None => "",
    }
}

/// Rel 的最后一段（`a/b/c` → `c`）。
pub fn name_of(rel: &str) -> &str {
    match rel.rfind('/') {
        Some(i) => &rel[i + 1..],
        None => rel,
    }
}

/// `dir` 是不是 `item` 的**严格祖先**（不含相等）。
///
/// 用途：父子同时被选中时，子项是冗余的——父目录整棵已包含它。
/// 直接 `starts_with` 会踩"`sub` 是 `subway.txt` 前缀"的坑，所以要求分隔符。
pub fn dir_prefix_of(dir: &str, item: &str) -> bool {
    if dir.is_empty() || dir == item {
        return false;
    }
    item.len() > dir.len()
        && item.as_bytes()[dir.len()] == b'/'
        && item.starts_with(dir)
}

/// 比较用的规范形式：分隔符统一、去尾分隔符、**折成小写**。
///
/// Windows 上 `D:\A` 与 `d:/a` 是同一个位置，不折就会把"同一个目录"判成两个，
/// 于是"删除集里含比较根"这条守卫失效——那正是让会话失去一侧的错。
/// 盘根 `D:\` 规整成 `D:`：两边都这么办，相等关系不受影响。
fn normalize_os_path(path: &str) -> String {
    let mut s = path.trim().replace('/', "\\");
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    if s.len() == 3 && s.as_bytes()[2] == b'\\' {
        s.pop();
    }
    s.to_ascii_lowercase()
}

/// `path` 是否**等于** `other`，或是 `other` 的**祖先目录**。
///
/// 用途只有一处但很要命：删除的根守卫（03-§5.3 第四点）。删除集里任何条目，
/// 只要它的盘上路径等于任一侧的比较根、或是根的祖先，一律不许删——删掉它
/// 这个比较会话就只剩一侧。左右根**嵌套**时（比较 `D:\A` 与 `D:\A\sub`）在 rel
/// 层完全看不出来，只有落到盘上绝对路径再比才判得出来。
///
/// 边界：前缀之后必须紧跟分隔符才算"祖先"（`D:\A` 不包含 `D:\AB`）。
/// 任一侧为空一律 `false`（那一侧还没设置目录，谈不上覆盖）。
pub fn path_covers(path: &str, other: &str) -> bool {
    if path.trim().is_empty() || other.trim().is_empty() {
        return false;
    }
    let a = normalize_os_path(path);
    let b = normalize_os_path(other);
    if a == b {
        return true;
    }
    b.len() > a.len() && b.starts_with(&a) && b.as_bytes()[a.len()] == b'\\'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_rel_follows_the_root_style() {
        // Windows 根 → 全反斜线（原生形态，用户看得懂）
        assert_eq!(join_rel(r"D:\L", "a/b.txt"), r"D:\L\a\b.txt");
        // 根本身写成斜线（老配置里可能出现）→ 沿用斜线，不擅自改写用户给的形态
        assert_eq!(join_rel("D:/L/", "a"), "D:/L/a");
        assert_eq!(join_rel(r"D:\L", ""), r"D:\L");
        // 卷根不能被削成 `D:`
        assert_eq!(join_rel(r"D:\", "a"), r"D:\a");
        // 斜线根 → 全斜线
        assert_eq!(join_rel("/L", "a/b.txt"), "/L/a/b.txt");
    }

    #[test]
    fn parent_and_name_split_on_slash_only() {
        assert_eq!(parent_rel("a/b/c"), "a/b");
        assert_eq!(parent_rel("a"), "");
        assert_eq!(name_of("a/b/c"), "c");
        assert_eq!(name_of("a"), "a");
    }

    #[test]
    fn dir_prefix_needs_a_separator() {
        assert!(dir_prefix_of("sub", "sub/deep.txt"));
        assert!(dir_prefix_of("a/b", "a/b/c/d"));
        // 名字前缀但不是一个目录：不能判成父子
        assert!(!dir_prefix_of("sub", "subway.txt"));
        // 相等不是"严格祖先"
        assert!(!dir_prefix_of("sub", "sub"));
        assert!(!dir_prefix_of("", "a"));
    }
}
