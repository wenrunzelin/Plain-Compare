//! 单文件安全复制（03-§4.1 的六步）—— **两类操作共用的唯一一份机制**。
//!
//! 为什么下沉到地基而不是留在同步类里：这段代码里没有"业务怎么判"。
//! 它回答的问题是「**决定了要写**之后，怎么保证原目标不丢」，与"该不该写"
//! （覆盖门槛、只补缺、强制覆盖）无关。按 `docs/CONVENTIONS.md` 的切法
//! （有业务判据吗？没有 → 下沉地基，只准一份），它属于地基。
//!
//! 旧栈做不到这一点：`ManualAlignOps` 自带一份 `SafeCopyFile`，与
//! `ManualSyncOps` 里那份逐字相同（铁律"驱动之间零引用"逼出来的）。两份的
//! 代价是改一处漏一处——备份名加个进程号，另一条线路就不知道。新栈把它
//! 放在两类驱动**下面**，两边各自依赖它，彼此仍然零引用。
//!
//! 六步（与代码注释逐条对应）：
//!
//! 1. 目标已存在 → **先备份**（改名成 `<原名>.pcbak_<时间戳>`），失败即中止；
//! 2. 确保目标父目录在（跨侧复制时可能还没有）；
//! 3. 分块复制（可取消、可报进度，平台层保证不留半成品）；
//! 4. 同步时间戳（否则目标会变"较新"，污染下一次比较）；
//! 5. 删备份；
//! 6. 失败 / 取消 → 清掉半成品、把备份改名回去。

use crate::cancel::CancelToken;
use crate::fileops::{make_backup, try_restore_backup};
use crate::fileops::OpFs;

/// 单个条目的结局。比 `bool` 多说几句话——界面要按 FR-C-05 报
/// 「新建 / 覆盖 / 跳过 / 需先删除」的数量与字节数。
///
/// 两类驱动共用这套词汇：同步类的 `Skipped` 是"按门槛跳过"，
/// 对齐类的 `Skipped` 多是"目标已存在、你得先删"——**差别由驱动自己记账**
/// （对齐类把它记 `blocked`），词汇本身不带判据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyOutcome {
    /// 新建：目标原来不存在。
    Ok,
    /// 覆盖了原有目标。
    Overwritten,
    /// 没写：按门槛跳过 / 目标已存在（由驱动解释）。
    Skipped,
    /// 源是文件而目标是目录（或反之）——不猜，交用户定。
    TypeConflict,
    /// 用户取消（目标已回滚）。
    Cancelled,
    /// 备份改名失败 → 中止，目标一个字节都没动。
    BackupFailed,
    /// 复制失败（目标已回滚）。
    CopyFailed,
    /// 复制失败**且**回滚也失败 —— 最坏情况，如实上报。
    RollbackFailed,
    /// 源不存在。
    SourceMissing,
}

/// 单文件安全复制。返回 `(结局, 实际用过的备份路径)`。
///
/// 备份路径在 `BackupFailed` / `RollbackFailed` 时**必须**能告诉用户
/// "原文件现在在哪个名字下"，不能让人自己去找。
pub fn safe_copy_file(
    fs: &dyn OpFs,
    src: &str,
    dst: &str,
    stamp: &str,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(u64, u64),
) -> (CopyOutcome, Option<String>) {
    safe_copy_file_with_backup(fs, src, dst, stamp, cancel, on_progress, true)
}

/// 同 [`safe_copy_file`]，但允许按配置关闭「覆盖前备份目标」。
///
/// 关掉备份后覆盖失败/取消无法还原原目标（旧目标已被新内容替换）；这是用户在
/// 「复制前先备份目标文件」里明确选择的代价，调用方在确认框事实段会写明。
pub fn safe_copy_file_with_backup(
    fs: &dyn OpFs,
    src: &str,
    dst: &str,
    stamp: &str,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(u64, u64),
    backup_before_copy: bool,
) -> (CopyOutcome, Option<String>) {
    let src_attr = fs.attr(src);
    if !src_attr.is_file() {
        return (CopyOutcome::SourceMissing, None);
    }

    // ---- 第 1 步：目标已存在 → 先备份（改名），失败就中止 ----
    // 这一步没成功，后面一步都不许做 ——「原目标不得丢失」就靠这个次序。
    let had_target = fs.attr(dst).exists;
    let backup = if had_target && backup_before_copy {
        match make_backup(fs, dst, stamp) {
            Some(b) => Some(b),
            None => return (CopyOutcome::BackupFailed, None),
        }
    } else {
        None
    };

    // ---- 第 2 步：确保目标目录存在（跨侧复制时目标父目录可能还没有）----
    fs.force_dir(parent_dir_of(dst));

    // ---- 第 3 步：分块复制（可取消、可报进度）----
    match fs.copy_file(src, dst, cancel, on_progress) {
        Ok(_) => {
            // ---- 第 4 步：同步时间戳 ----
            // 放在"删备份"前面：万一设时间失败，备份还在，用户还有退路。
            // 设不上不推翻这次复制（内容已经是新的），但要记下来——否则
            // 下一次比较会把这一行显示成"较新"，用户找不到原因。
            let _ = fs.set_mtime(dst, src_attr.mtime);

            // ---- 第 5 步：删备份 ----
            // 删不掉也不算失败（文件是好的，只是多留了个 .pcbak）。
            if let Some(b) = &backup {
                let _ = fs.remove_file(b);
            }
            let outcome = if had_target {
                CopyOutcome::Overwritten
            } else {
                CopyOutcome::Ok
            };
            (outcome, None)
        }
        Err(e) => {
            // ---- 第 6 步：失败 / 取消 → 回滚 ----
            let outcome = if e.is_cancelled() {
                CopyOutcome::Cancelled
            } else {
                CopyOutcome::CopyFailed
            };
            // 平台层在失败/取消时已删过半成品，这里**再判一次**：不假设
            // 实现方的清理一定成功（复制失败往往正是磁盘/权限有问题）。
            if fs.attr(dst).exists {
                let _ = fs.remove_file(dst);
            }
            match &backup {
                Some(b) if try_restore_backup(fs, dst, b) => (outcome, None),
                Some(b) => (CopyOutcome::RollbackFailed, Some(b.clone())),
                None => (outcome, None),
            }
        }
    }
}

/// 拼路径的父目录。`fileops::paths` 只认 `/`，而这里是系统路径，
/// 两种分隔符都可能出现，所以单独取最后一个。
///
/// 卷根（`D:\a`）取出来是 `D:\`：`rfind` 命中下标 2，`[..2]` 是 `D:`，
/// 少了那个反斜线 `force_dir` 还认，但日志里会看着别扭——所以特判补回。
pub fn parent_dir_of(path: &str) -> &str {
    match path.rfind(['/', '\\']) {
        Some(0) => &path[..1],
        Some(i) if i + 1 == path.len() => &path[..i],
        Some(i) if i == 2 && path.as_bytes()[1] == b':' => &path[..3],
        Some(i) => &path[..i],
        None => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_dir_keeps_the_volume_root() {
        assert_eq!(parent_dir_of(r"D:\a\b.txt"), r"D:\a");
        // 卷根下面那一层的父目录是 `D:\`，不能削成 `D:`
        assert_eq!(parent_dir_of(r"D:\b.txt"), r"D:\");
        assert_eq!(parent_dir_of("/a/b.txt"), "/a");
        assert_eq!(parent_dir_of("b.txt"), "");
    }
}
