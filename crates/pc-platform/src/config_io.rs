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
    Ok(dest)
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
