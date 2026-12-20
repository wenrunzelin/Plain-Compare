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

use pc_core::{EntryMeta, FileSystem, RawEntry};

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

    /// 列子项**连同属性**。这是比较引擎真正用的入口。
    ///
    /// `read_dir` 拿到的 `DirEntry` 在 Windows 上本来就带着属性；一次
    /// `metadata()` 就能拿到类型、大小、时间，不必对每一项再 `stat` 两次。
    fn list_entries(&self, dir: &str) -> Vec<RawEntry> {
        let Ok(rd) = fs::read_dir(dir) else {
            // 读不了按空表返回：调用方会把"这一侧什么都没有"理解成全部独有，
            // 那是合理结果（权限问题在这里不能变成"整个比较失败"）。
            return Vec::new();
        };
        rd.filter_map(|e| e.ok())
            .filter_map(|e| {
                let md = e.metadata().ok()?;
                Some(RawEntry {
                    name: e.file_name().to_string_lossy().to_string(),
                    meta: meta_of(&md),
                })
            })
            .collect()
    }

    fn meta(&self, path: &str) -> Option<EntryMeta> {
        fs::metadata(path).ok().map(|md| meta_of(&md))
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

/// `std::fs::Metadata` → 本工程要的那三个事实。
///
/// 时间取 `modified()`：取不到（某些文件系统不提供）给 0，而不是让整个条目丢掉——
/// 丢条目会变成"凭空少一个文件"，比时间未知严重得多。
fn meta_of(md: &fs::Metadata) -> EntryMeta {
    EntryMeta {
        is_dir: md.is_dir(),
        size: if md.is_dir() { 0 } else { md.len() },
        // 纳秒而不是秒：定稿要求时间戳用系统最高精度（Windows 是 100ns 的 FILETIME）。
        // 秒级误差在 2 秒容差下看不出，但用户把容差调成 0 时，"同一秒内改过"的两个文件
        // 就会被判成相同。`as_nanos` 是 u128，超过 i64 的极端值（>292 年）夹到上限。
        mtime_ns: md
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
            .unwrap_or(0),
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
    fn list_entries_carries_type_size_and_time() {
        // 这条是"扫目录顺手带属性"的判据：属性漏一个，一档判定就会错，
        // 而错法是"所有文件都相同"——不报错，只让整张表看着对。
        let d = tmp("entries");
        fs::write(d.join("a.txt"), "hello").unwrap();
        fs::create_dir(d.join("sub")).unwrap();

        let sys = StdFileSystem::new();
        let mut got = sys.list_entries(d.to_str().unwrap());
        got.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(got.len(), 2, "子项数要对");

        let a = &got[0];
        assert_eq!(a.name, "a.txt");
        assert!(!a.meta.is_dir, "文件不能标成目录");
        assert_eq!(a.meta.size, 5);
        // 时间必须真的读到（不是 0）。0 会让"时间相同"恒成立，一档判定全过。
        // 门槛是纳秒量级：1.6e18 ns ≈ 2020 年。写成 1.6e9 只等于 1.6 秒，那条断言恒真。
        assert!(
            a.meta.mtime_ns > 1_600_000_000_000_000_000,
            "修改时间没读到：{}",
            a.meta.mtime_ns
        );

        let s = &got[1];
        assert!(s.meta.is_dir, "目录要标成目录");
        assert_eq!(s.meta.size, 0, "目录大小约定为 0");

        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn meta_answers_for_one_path() {
        let d = tmp("meta");
        let f = d.join("a.txt");
        fs::write(&f, "hello").unwrap();
        let sys = StdFileSystem::new();
        let m = sys.meta(f.to_str().unwrap()).expect("文件要有属性");
        assert!(!m.is_dir);
        assert_eq!(m.size, 5);
        assert!(m.mtime_ns > 1_600_000_000_000_000_000);
        assert_eq!(sys.meta("Z:/definitely/not/here"), None);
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
