//! 会话日志归档的**落盘那一半**（规则在 `pc_core::log_archive`）。
//!
//! ## 为什么它能写盘，而 `FileSystem` trait 不给写
//!
//! M1 定的规矩是"比较引擎不许写用户文件"——`pc_core::integration::FileSystem`
//! 只有 `exists` / `size` / `list_names`，写盘归 M5 的闸门。
//!
//! 这里写的是**程序自己的数据**（同 `config.toml`、`state.json`、`Logs/` 一样），
//! 不是用户文件。所以走 `paths::atomic_write`，不经过 `FileSystem`——两件事别混。
//!
//! ## 三条口径
//!
//! 1. **一会话一文件**：`<yyyymmdd-hhmmss>_<会话名>.log`，同秒重名加 `-2`/`-3`；
//! 2. 内容 UTF-8 逐行，一次写完（先写 `.tmp` 再替换，掉电不会留半份）；
//! 3. 目录 `LogsOfDeletedSession/`（exe 旁，与 `config` / `lang` 平级）。
//!    旧栈曾经把它藏在 `config/logs` 里，搭档说"对用户不直观"，挪出来了。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use pc_core::log_archive::{self, ArchivedFile, DIR_NAME};

use crate::paths::atomic_write;

/// 归档目录：`<exe 旁>/LogsOfDeletedSession`。
///
/// 不读配置里的 `log.dir`：那个是**程序诊断日志**的目录，两者不是一回事
/// （见模块头那句"程序自己的数据"——诊断日志可以搬，会话归档跟着 exe 走）。
pub fn dir(exe_dir: &Path) -> PathBuf {
    exe_dir.join(DIR_NAME)
}

/// 写一份归档，返回实际落盘路径。
///
/// `lines` 是界面层**已经拼好**的整行（第一行是归档头）。空行集不写——
/// 生成一个空文件只会让"删除过一个会话"看起来像出了错。
pub fn write(
    dir: &Path,
    session_name: &str,
    stamp: &str,
    lines: &[String],
) -> Result<PathBuf, String> {
    if lines.is_empty() {
        return Err("empty log".to_string());
    }
    fs::create_dir_all(dir).map_err(|e| format!("create dir failed: {e}"))?;

    let base = log_archive::archive_file_name(stamp, session_name);
    let mut path = dir.join(&base);
    let mut n = 1u32;
    while path.exists() {
        n += 1;
        if n > 999 {
            return Err("too many archives with the same name".to_string());
        }
        path = dir.join(log_archive::dedup_file_name(&base, n));
    }

    // 末尾补一个换行：文本文件以换行结尾，`cat` 与编辑器的显示才不乱。
    let mut body = lines.join("\n");
    body.push('\n');
    atomic_write(&path, &body).map_err(|e| format!("write failed: {e}"))?;
    Ok(path)
}

/// 列出现有归档（只要 `*.log`）。目录不存在 = 空表，不是错。
pub fn list(dir: &Path) -> Vec<ArchivedFile> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.to_lowercase().ends_with(".log") {
            continue;
        }
        let modified = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            // 取不到修改时间就当 0（最旧）：宁可多留一份，也不误删一份刚写的。
            .unwrap_or(0);
        out.push(ArchivedFile { name, modified });
    }
    out
}

/// 按留存口径清理一次，返回删掉的数量。
///
/// 每次启动跑一次就够（不复刻旧栈的 `last-purge.txt` 每日标记）：
/// 读一遍目录 + 删几个文件是毫秒级，而那个标记文件多一条"标记丢了怎么办"的分支。
pub fn purge(dir: &Path, keep_days: u32, keep_count: u32, now: i64, tz_offset_secs: i32) -> usize {
    let files = list(dir);
    if files.is_empty() {
        return 0;
    }
    let victims = log_archive::pick_purge(&files, keep_days, keep_count, now, tz_offset_secs);
    let mut removed = 0usize;
    for name in victims {
        if fs::remove_file(dir.join(&name)).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pc-session-log-{tag}"));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn writes_one_file_per_session() {
        let d = tmp_dir("write");
        let lines = vec!["head".to_string(), "line".to_string()];
        let p = write(&d, "报告 对比", "20261102-124530", &lines).unwrap();
        assert!(p.exists());
        assert_eq!(
            p.file_name().unwrap().to_string_lossy(),
            "20261102-124530_报告 对比.log"
        );
        let body = fs::read_to_string(&p).unwrap();
        assert_eq!(body, "head\nline\n");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn same_second_gets_a_suffix_not_an_overwrite() {
        let d = tmp_dir("dedup");
        let lines = vec!["x".to_string()];
        let a = write(&d, "s", "20261102-124530", &lines).unwrap();
        let b = write(&d, "s", "20261102-124530", &lines).unwrap();
        assert_ne!(a, b);
        assert!(b.file_name().unwrap().to_string_lossy().ends_with("-2.log"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn empty_lines_are_refused() {
        let d = tmp_dir("empty");
        assert!(write(&d, "s", "20261102-124530", &[]).is_err());
    }

    #[test]
    fn list_is_empty_for_a_missing_dir() {
        assert!(list(&std::env::temp_dir().join("pc-session-log-missing")).is_empty());
    }

    #[test]
    fn purge_respects_the_count_limit() {
        let d = tmp_dir("purge");
        for i in 0..3 {
            write(&d, "s", &format!("20261102-12453{i}"), &["x".to_string()]).unwrap();
        }
        // 上限 2 份 → 删 1 份最旧的。
        let removed = purge(&d, 0, 2, 100 * 86_400, 0);
        assert_eq!(removed, 1);
        assert_eq!(list(&d).len(), 2);
        let _ = fs::remove_dir_all(&d);
    }
}
