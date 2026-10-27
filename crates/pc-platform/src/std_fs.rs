//! `FileSystem` 的磁盘实现。
//!
//! 只做三件"问事实"的事：在不在、多大、子项叫什么。**不读内容、不写**——
//! `pc-core::integration::FileSystem` 的注释里写了理由（M1 不搬文件，
//! 写盘能力等 M5 的闸门建好再开）。
//!
//! 三个刻意的选择：
//!
//! 1. **`exists` 不返回 `Result`**：不存在与读不了在比较逻辑里是同一件事（都算差异），
//!    返回 Result 只会让每个调用点都写一遍 `unwrap_or(false)`。
//! 2. **`size` 对目录返回 `None`**：目录大小没有跨文件系统的可比含义，
//!    返回一个数字会诱导调用方拿它做比较。
//! 3. **`list_names` 在实现里排序**：不同文件系统的枚举顺序不同，
//!    让调用方各自排就会出现"两边规则不一致"的假差异。

use std::fs;
use std::path::Path;

use pc_core::FileSystem;

/// 真磁盘。
#[derive(Debug, Default, Clone, Copy)]
pub struct StdFileSystem;

impl StdFileSystem {
    pub const fn new() -> Self {
        Self
    }
}

impl FileSystem for StdFileSystem {
    fn impl_name(&self) -> &'static str {
        "std"
    }

    fn exists(&self, path: &str) -> bool {
        Path::new(path).exists()
    }

    fn size(&self, path: &str) -> Option<u64> {
        let md = fs::metadata(path).ok()?;
        if md.is_dir() {
            return None;
        }
        Some(md.len())
    }

    fn list_names(&self, path: &str) -> Vec<String> {
        let Ok(rd) = fs::read_dir(path) else {
            // 读不了目录（权限、已删除）返回空表而不是错误：
            // 比较逻辑会把"一侧空"当成全部独有，那是正确结果。
            return Vec::new();
        };
        let mut names: Vec<String> = rd
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        // 排序用 Rust 的字符串序而不是自然排序：自然排序（1,2,10）属于**比较逻辑**，
        // 在 pc-core 里做（要对两侧用同一规则），这里只保证顺序稳定。
        names.sort();
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("pc-stdfs-{tag}"));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn reports_files_and_dirs() {
        let d = tmp("basic");
        let f = d.join("a.txt");
        fs::write(&f, "hello").unwrap();

        let sys = StdFileSystem::new();
        assert_eq!(sys.impl_name(), "std");
        assert!(sys.exists(f.to_str().unwrap()));
        assert_eq!(sys.size(f.to_str().unwrap()), Some(5));
        // 目录没有可比的大小。
        assert_eq!(sys.size(d.to_str().unwrap()), None);
        assert_eq!(sys.list_names(d.to_str().unwrap()), vec!["a.txt"]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn missing_paths_are_none_or_empty() {
        let sys = StdFileSystem::new();
        let gone = "Z:/definitely/not/here/pc-test";
        assert!(!sys.exists(gone));
        assert_eq!(sys.size(gone), None);
        assert!(sys.list_names(gone).is_empty());
    }

    #[test]
    fn list_is_sorted() {
        let d = tmp("sorted");
        for n in ["c.txt", "a.txt", "b.txt"] {
            fs::write(d.join(n), "x").unwrap();
        }
        assert_eq!(
            StdFileSystem::new().list_names(d.to_str().unwrap()),
            vec!["a.txt", "b.txt", "c.txt"]
        );
        let _ = fs::remove_dir_all(&d);
    }
}
