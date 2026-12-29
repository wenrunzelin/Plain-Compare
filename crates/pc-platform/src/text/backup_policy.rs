//! **文本保存的备份策略**（照 V2 成熟实现移植，适配 PlainCompare 整篇写盘）：
//! - 保存前把原文件移成 `<名>.pcbak_<纯数字>` 备份，再原子换上新文件；失败恢复备份；
//! - 保存成功后按「编辑过程中是否保留备份」（`TextRules.keep_backup`）清理：
//!   - `false`（默认）：删掉该文件全部 `<名>.pcbak_<纯数字>`，不留任何备份；
//!   - `true`：只保留最早一份（会话打开时的原始文件），多于一个时删掉更新的；
//! - 只认**纯数字后缀**的 `<名>.pcbak_<纯数字>`：文件夹比较用 `pcbak_YYYYMMDD_HHMMSS`
//!   （带下划线）不在此列、不动别人。

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use super::SaveBytesSink;

/// 一次保存写盘：`bytes` 编好的完整文件字节；`keep_backup` 决定写成功后备份去留；
/// `on_bytes` 是字节进度（`(已处理, 总字节)`，从 0 开始、写盘结束到 total）。
pub fn write_with_backup_policy(
    path: &Path,
    bytes: &[u8],
    keep_backup: bool,
    on_bytes: Option<&SaveBytesSink>,
) -> io::Result<u64> {
    let total = bytes.len() as u64;
    if let Some(cb) = on_bytes {
        cb(0, total);
    }
    let tmp = sibling_with_suffix(path, ".pctmp");
    if tmp.exists() {
        let _ = fs::remove_file(&tmp);
    }
    {
        let mut f = File::create(&tmp)?;
        const CHUNK: usize = 1 << 20;
        let mut done = 0usize;
        while done < bytes.len() {
            let end = (done + CHUNK).min(bytes.len());
            if let Err(e) = f.write_all(&bytes[done..end]) {
                drop(f);
                let _ = fs::remove_file(&tmp);
                return Err(e);
            }
            done = end;
            if let Some(cb) = on_bytes {
                cb(done as u64, total);
            }
        }
        if let Err(e) = f.flush() {
            drop(f);
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        let _ = f.sync_all();
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let bak = sibling_with_suffix(path, &format!(".pcbak_{stamp}"));
    let had_old = path.exists();
    if had_old {
        if let Err(e) = fs::rename(path, &bak) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    }
    match fs::rename(&tmp, path) {
        Ok(()) => {
            if had_old {
                let _ = apply_backup_policy(path, keep_backup);
            }
            Ok(total)
        }
        Err(e) => {
            if had_old {
                let _ = fs::rename(&bak, path);
            }
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn sibling_with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// 列出某文件保存留下的 `<名>.pcbak_<纯数字>` 备份：`(纳秒时间戳, 路径)`，按时间升序。
fn numeric_backups_for(p: &Path) -> Vec<(u128, PathBuf)> {
    let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    let Some(dir) = p.parent() else {
        return Vec::new();
    };
    let prefix = format!("{name}.pcbak_");
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<(u128, PathBuf)> = Vec::new();
    for e in rd.flatten() {
        let fname = e.file_name();
        let Some(s) = fname.to_str() else {
            continue;
        };
        let Some(suffix) = s.strip_prefix(&prefix) else {
            continue;
        };
        if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(stamp) = suffix.parse::<u128>() else {
            continue;
        };
        out.push((stamp, e.path()));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    out
}

/// 写盘成功后的备份清理策略：`keep_backup=false` 删光（不留任何备份）；`true` 只留最早
/// 一份（会话打开时的原始文件），多于一个时删掉更新的。失败忽略（清理备份不该拦保存）；
/// 返回实际删掉的份数。
pub fn apply_backup_policy(path: impl AsRef<Path>, keep_backup: bool) -> usize {
    let baks = numeric_backups_for(path.as_ref());
    let doomed = if keep_backup {
        baks.into_iter().skip(1).collect::<Vec<_>>()
    } else {
        baks
    };
    doomed
        .into_iter()
        .filter(|(_, p)| fs::remove_file(p).is_ok())
        .count()
}

/// 会话页关闭成功 / 软件退出时的备份清理：删掉该文件保存留下的 `<名>.pcbak_<纯数字>`。
/// 无论会话规则是否「保留备份」，关页后都不再需要；失败忽略、返回实际删掉的份数。
pub fn remove_backups_for(path: impl AsRef<Path>) -> usize {
    apply_backup_policy(path.as_ref(), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pc_bak_{}_{}", std::process::id(), name));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn discard_policy_leaves_no_backup_after_save() {
        let d = tmp("discard");
        let p = d.join("a.txt");
        fs::write(&p, "old").unwrap();
        let last = std::sync::Arc::new(std::sync::Mutex::new((0u64, 0u64)));
        let last2 = Arc::clone(&last);
        let sink: SaveBytesSink = Arc::new(move |a, b| *last2.lock().unwrap() = (a, b));
        write_with_backup_policy(&p, b"new", false, Some(&sink)).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "new");
        assert_eq!(*last.lock().unwrap(), (3, 3), "进度从 0 到总字节");
        assert_eq!(numeric_backups_for(&p).len(), 0, "不保留档保存后不留备份");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn keep_policy_keeps_first_backup_across_saves() {
        let d = tmp("keep");
        let p = d.join("a.txt");
        fs::write(&p, "v0-original").unwrap();
        write_with_backup_policy(&p, b"v1", true, None).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        write_with_backup_policy(&p, b"v2", true, None).unwrap();
        let baks = numeric_backups_for(&p);
        assert_eq!(baks.len(), 1, "只保留一个备份：{baks:?}");
        assert_eq!(fs::read_to_string(&baks[0].1).unwrap(), "v0-original");
        assert_eq!(fs::read_to_string(&p).unwrap(), "v2");
        // 清理：关页清掉残留
        remove_backups_for(&p);
        assert_eq!(numeric_backups_for(&p).len(), 0);
        let _ = fs::remove_dir_all(&d);
    }
}
