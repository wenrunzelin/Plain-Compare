//! 覆盖前备份 / 还原（**两条线路共用的唯一一份**，03-§4.5）。
//!
//! 为什么必须共用：旧栈两份 `TryRestoreBackup` 逐字相同，改一处（比如备份名加进程号）
//! 另一侧就漏（TD-028 的来历）。备份名怎么取、怎么改名成备份、怎么改回去，
//! 这里没有"业务怎么判"的成分，所以只准一份。
//!
//! 备份名形状（03-§4.2，**保留原扩展名**）：
//!
//! ```text
//! report.docx  →  report.docx.pcbak_20261108_081500
//! ```
//!
//! 保留扩展名的好处：光看备份文件的名字就知道它备份的是谁，也不会和同目录下的
//! `report.pcbak_…` 撞名。

use crate::fileops::types::OpFs;

/// 备份名里的标记。判据与清理都靠它认人。
pub const BACKUP_MARK: &str = ".pcbak_";

/// 目标路径 + 时间串 → 备份路径。
///
/// `stamp` 由调用方给（`YYYYMMDD_HHNNSS`）：core 不做时区换算，
/// 时间只有 `pc-platform::clock` 那一份实现。
pub fn backup_path_for(dst: &str, stamp: &str) -> String {
    format!("{dst}{BACKUP_MARK}{stamp}")
}

/// 把目标改名成备份。**没有目标时返回 `None`（不需要备份，不是失败）**。
///
/// 返回 `Some(实际用过的备份路径)`——同一秒内对同一目标备份两次会撞名，
/// 这里加 `_2` 序号；调用方必须用返回值，不要自己按 `backup_path_for` 再算一遍。
///
/// 只读目标先清属性（FR-C-14）：不清就改不了名，整条覆盖会以"备份失败"中止。
pub fn make_backup(fs: &dyn OpFs, dst: &str, stamp: &str) -> Option<String> {
    let a = fs.attr(dst);
    if !a.exists {
        return None;
    }
    if a.read_only {
        // 设不上也照样试着改名：有的卷上只读不影响改名。设不上还改不了，
        // 下面 rename 会失败并如实报 None。
        let _ = fs.set_writable(dst, true);
    }

    let base = backup_path_for(dst, stamp);
    let mut candidate = base.clone();
    let mut n = 2;
    while fs.attr(&candidate).exists {
        candidate = format!("{base}_{n}");
        n += 1;
        if n > 99 {
            // 同一秒备份同一目标一百次 —— 不正常，宁可失败也不无限试。
            return None;
        }
    }
    if fs.rename(dst, &candidate) {
        Some(candidate)
    } else {
        None
    }
}

/// 还原：把备份改名回原位。
///
/// **备份不在就绝不碰目标位置**（03-§4.5 的护栏）——那时目标位置上可能是
/// 一份好的新文件，删了它等于把两边都毁掉。
///
/// 目标位置有残留（失败留下的半成品）先删掉——不假设平台层的"失败时删半成品"
/// 一定成功。
pub fn try_restore_backup(fs: &dyn OpFs, dst: &str, backup: &str) -> bool {
    if backup.is_empty() || !fs.attr(backup).exists {
        return false;
    }
    if fs.attr(dst).exists && !fs.remove_file(dst) {
        // 残留删不掉就别改名：rename 到已存在的目标会失败，白折腾一趟。
        return false;
    }
    fs.rename(backup, dst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_name_keeps_the_original_extension() {
        let p = backup_path_for(r"D:\t\report.docx", "20261108_081500");
        assert_eq!(p, r"D:\t\report.docx.pcbak_20261108_081500");
        // 不带扩展名也一样（只是在末尾追加）
        assert_eq!(
            backup_path_for("D:/t/README", "20261108_081500"),
            "D:/t/README.pcbak_20261108_081500"
        );
    }
}
