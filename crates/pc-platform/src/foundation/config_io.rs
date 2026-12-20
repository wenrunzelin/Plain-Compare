//! 配置文件的读与损坏留档。
//!
//! **只做 IO，不做判定**：「这算不算损坏」由 `pc-core::config` 判断，
//! 这里只负责两件事——读不到就明确说"没有"，坏了就改名留档、不销毁。
//!
//! 为什么留档而不是删除：损坏的配置是排障线索（用户可能想找回自己调过的东西），
//! 而删掉就永远不知道原来写了什么。改名比删除便宜得多。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::clock;

/// 读配置文本。
///
/// - 文件不存在 → `Ok(None)`：首次运行，由调用方写默认文件。
/// - 存在但读不了（权限、被占用）→ `Err`：这是真失败，不能当成"没有"。
pub fn read(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// 把损坏的文件改名留档，返回留档路径。
///
/// `config.toml` → `config.toml.corrupt-20261026_203401`
///
/// 时间戳放**后缀**而不是前缀：文件仍以原文件名开头，用户在一次排序里
/// 能同时看到 `config.toml` 和它的历次损坏版本。
pub fn park_corrupt(path: &Path) -> io::Result<PathBuf> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".corrupt-{}", clock::now().compact()));
    let dest = path.with_file_name(name);
    fs::rename(path, &dest)?;
    // 留档也要有上限：配置反复坏（比如用户误改三次）会在程序目录里堆一串
    // `config.toml.corrupt-*`，而清理日志的规则不认这个名字，永远不会被删。
    // 保留最近几份足够排障，更早的删掉；失败不影响主流程（留档本身已经成功）。
    let _ = prune_parked(path, PARK_KEEP);
    Ok(dest)
}

/// 同一个文件最多留几份损坏档案。
///
/// 3 份：够对比"最近一次坏在哪、是不是同一个原因"，又不至于让程序目录
/// 变成一排同名文件。排障要更早的，用户应当从备份而不是从程序目录找。
pub const PARK_KEEP: usize = 3;

/// 只留最近 `keep` 份 `<原文件名>.corrupt-*`，返回删掉的份数。
///
/// 时间戳是固定宽度的 `YYYYMMDD_HHMMSS`，所以**按文件名排序就是按时间排序**，
/// 不用去读 mtime（复制过目录的文件 mtime 会变）。
pub fn prune_parked(path: &Path, keep: usize) -> io::Result<usize> {
    let Some(base) = path.file_name().map(|n| n.to_string_lossy().to_string()) else {
        return Ok(0);
    };
    let prefix = format!("{base}.corrupt-");
    let Some(dir) = path.parent() else {
        return Ok(0);
    };
    let mut found: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(dir)?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with(&prefix) {
            found.push(entry.path());
        }
    }
    found.sort();
    let mut removed = 0usize;
    if found.len() > keep {
        for old in &found[..found.len() - keep] {
            if fs::remove_file(old).is_ok() {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pc-config-io-{tag}"));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn missing_file_is_none_not_error() {
        let d = tmp_dir("missing");
        let r = read(&d.join("nope.toml")).unwrap();
        assert!(r.is_none(), "文件不存在应当返回 None，而不是报错");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn existing_file_is_returned() {
        let d = tmp_dir("existing");
        let p = d.join("config.toml");
        fs::write(&p, "format = 1\n").unwrap();
        assert_eq!(read(&p).unwrap().as_deref(), Some("format = 1\n"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn park_corrupt_keeps_only_the_latest_three() {
        let d = tmp_dir("park-prune");
        // 造 5 份旧留档（名字是固定宽度时间戳，字典序 = 时间序）。
        for stamp in [
            "20260101_000000",
            "20260102_000000",
            "20260103_000000",
            "20260104_000000",
            "20260105_000000",
        ] {
            fs::write(d.join(format!("config.toml.corrupt-{stamp}")), b"x").unwrap();
        }
        // 再坏一次 → 共 6 份，应当只剩最近 3 份（含刚生成的这份之外的 2 份）。
        let p = d.join("config.toml");
        fs::write(&p, "broken = = 1\n").unwrap();
        park_corrupt(&p).unwrap();

        let mut left: Vec<String> = fs::read_dir(&d)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with("config.toml.corrupt-"))
            .collect();
        left.sort();
        assert_eq!(left.len(), PARK_KEEP, "实际剩下：{left:?}");
        assert!(
            left.iter().all(|n| n.as_str() >= "config.toml.corrupt-20260104_000000"),
            "被留下的应当是最新的几份：{left:?}"
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn park_corrupt_renames_and_keeps_content() {
        let d = tmp_dir("park");
        let p = d.join("config.toml");
        fs::write(&p, "broken = = 1\n").unwrap();

        let dest = park_corrupt(&p).unwrap();
        assert!(!p.exists(), "原文件应当已被改名搬走");
        assert!(dest.exists());
        let name = dest.file_name().unwrap().to_string_lossy().to_string();
        assert!(name.starts_with("config.toml.corrupt-"), "实际：{name}");
        assert_eq!(fs::read_to_string(&dest).unwrap(), "broken = = 1\n");
        let _ = fs::remove_dir_all(&d);
    }
}
