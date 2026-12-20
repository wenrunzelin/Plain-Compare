//! 右键目标解析与双击成对判定（M5）：纯视图判定。
//!
//! 只读「视图上下文行 + 行表」；路径根（两侧根目录、是否单文件会话）由调用方以
//! [`PathRoots`] 传入，不在视图里持有会话路径。

use pc_core::{RowKind, SideDisp};

use super::FolderView;

/// 双击一行的归类（M5）：Shell 据此展开目录、弹提示或尝试开文本页。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DblTarget {
    /// 目录行 → 展开 / 折叠。
    Dir,
    /// 两侧都非空且都是文件 → 可尝试成对开文本页（绝对路径由调用方拼）。
    Pair { rel_path: String },
    /// 缺行 / 单侧占位 / 任一单侧是目录 → 凑不出一对。
    NotPair,
}

/// 两侧根路径（目标解析只读；`abs` 与 `CompareDoc::side_abs` 同一口径）。
#[derive(Clone, Copy)]
pub(crate) struct PathRoots<'a> {
    pub path0: &'a str,
    pub path1: &'a str,
    pub single_file: bool,
}

impl PathRoots<'_> {
    /// 某一侧的绝对路径：单文件会话里根就是文件，其余情况才是「根 + 相对路径」。
    pub(crate) fn abs(&self, right: bool, rel: &str) -> String {
        let root = if right { self.path1 } else { self.path0 };
        if self.single_file {
            root.to_string()
        } else {
            pc_core::join_rel(root, rel)
        }
    }
}

/// 路径的末段名（「与"XX"精确比较」的标题要用）。
fn file_name_of(path: &str) -> String {
    path.trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .to_string()
}

impl FolderView {
    /// 双击一行：目录 → 展开/折叠；两侧都非空且都是文件 → 可成对；否则凑不出一对。
    pub(crate) fn dbl_click_target(&self, index: usize) -> DblTarget {
        let Some(r) = self.rows.get(index) else {
            return DblTarget::NotPair;
        };
        if r.is_dir {
            return DblTarget::Dir;
        }
        // 两侧都得有、都得是文件 —— 判据与右键第一族同一条。
        // 单侧没有这一项时 `SideDisp::None`：那就凑不出一对。
        if matches!(r.left_disp, SideDisp::None)
            || matches!(r.right_disp, SideDisp::None)
            || r.left_is_dir
            || r.right_is_dir
        {
            return DblTarget::NotPair;
        }
        DblTarget::Pair {
            rel_path: r.rel_path.clone(),
        }
    }

    /// 右键点中那一行的身份（`rel_path + 行类别`）。
    ///
    /// 用行类别而不是只看 `rel_path`：类型冲突拆出的两行 rel 相同，
    /// 只按 rel 找会标到另一行上去。空 rel（比较根）不算。
    pub(crate) fn ctx_row_identity(&self) -> Option<(String, RowKind)> {
        let row = self.ctx_row?;
        let r = self.rows.get(row)?;
        if r.rel_path.is_empty() {
            return None;
        }
        Some((r.rel_path.clone(), r.row_kind))
    }

    /// 右键点中的那一行在**指定侧**（0 = 第 0 栏，1 = 第 1 栏）上的真实路径：
    /// `(绝对路径, 是否目录)`。
    ///
    /// 三条判据，都由「这一行在磁盘上到底是什么」决定：
    /// 1. **比较根不是条目**：`rel_path` 为空的是会话根那一行，它不是文件或文件夹；
    /// 2. **点中那一列没有这一项**时退到**唯一存在的另一列**（一行里只有一个文件
    ///    这件事没有歧义）；两列都没有才是 `None`；
    /// 3. 右侧同名冲突行：`rel_path` 用的是左名，右侧那份要用 `right_name` 重建最后一段。
    pub(crate) fn ctx_target(&self, side: usize, roots: PathRoots<'_>) -> Option<(String, bool)> {
        let row = self.ctx_row?;
        let r = self.rows.get(row)?;
        if r.rel_path.is_empty() {
            return None;
        }
        let has = |right: bool| {
            let disp = if right { r.right_disp } else { r.left_disp };
            disp != SideDisp::None
        };
        let right = match side {
            0 if has(false) => false,
            1 if has(true) => true,
            _ => match (has(false), has(true)) {
                (_, true) => true,
                (true, false) => false,
                (false, false) => return None,
            },
        };
        let root = if right { roots.path1 } else { roots.path0 };
        if root.is_empty() {
            return None;
        }
        let rel = if right && !r.right_name.is_empty() {
            match r.rel_path.rsplit_once('/') {
                Some((dir, _)) => format!("{dir}/{}", r.right_name),
                None => r.right_name.clone(),
            }
        } else {
            r.rel_path.clone()
        };
        // 单文件会话里根就是文件，`join_rel` 会拼成 `a.txt\a.txt`——交给 `abs` 判。
        Some((roots.abs(right, &rel), r.is_dir))
    }

    /// 资源管理器两项只要「有路径」。
    pub(crate) fn ctx_path(&self, side: usize, roots: PathRoots<'_>) -> Option<String> {
        self.ctx_target(side, roots).map(|(path, _)| path)
    }

    /// 第三族只认**目录**：文件与空行都算「没有目标」。返回 `(绝对路径, 末段名)`。
    pub(crate) fn ctx_folder_target(
        &self,
        side: usize,
        roots: PathRoots<'_>,
    ) -> Option<(String, String)> {
        let (path, is_dir) = self.ctx_target(side, roots)?;
        if !is_dir {
            return None;
        }
        let name = path
            .trim_end_matches(['\\', '/'])
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or("")
            .to_string();
        Some((path, name))
    }

    /// 第二族只认**文件**：目录与空行都算「没有目标」。返回 `(绝对路径, 末段名)`。
    ///
    /// 与 [`Self::ctx_folder_target`] 正好相反的一对——两族判据故意各写一份
    /// （04-§5.2.1 要求），不要合并成「按类型取目标」的公共函数。
    pub(crate) fn ctx_file_target(
        &self,
        side: usize,
        roots: PathRoots<'_>,
    ) -> Option<(String, String)> {
        let (path, is_dir) = self.ctx_target(side, roots)?;
        if is_dir {
            return None;
        }
        Some((path.clone(), file_name_of(&path)))
    }

    /// 「与该行另一侧文件比较」的目标：**两侧都必须是文件**。
    ///
    /// 与点中哪一栏无关：这一项要的是**一对**，不是一侧。
    pub(crate) fn ctx_file_pair(&self, roots: PathRoots<'_>) -> Option<(String, String)> {
        let row = self.ctx_row?;
        let r = self.rows.get(row)?;
        if r.rel_path.is_empty() || r.is_dir {
            return None;
        }
        if r.left_disp == SideDisp::None || r.right_disp == SideDisp::None {
            return None;
        }
        if roots.path0.is_empty() || roots.path1.is_empty() {
            return None;
        }
        let right_rel = if r.right_name.is_empty() {
            r.rel_path.clone()
        } else {
            match r.rel_path.rsplit_once('/') {
                Some((dir, _)) => format!("{dir}/{}", r.right_name),
                None => r.right_name.clone(),
            }
        };
        Some((
            roots.abs(false, &r.rel_path),
            roots.abs(true, &right_rel),
        ))
    }
}
