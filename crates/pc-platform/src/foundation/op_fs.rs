//! `OpFs` 的真磁盘实现（06-§3「唯一写盘通道」）。
//!
//! 全部动作都是**转发**：真正的分块复制 / 长路径前缀 / 时间戳在 `fs_write`，
//! 磁盘容量在 `disk`。这一层只负责"把 core 要的形状对上"——不在这里加判断，
//! 也不在这里加缓存（写盘之后立刻读，缓存只会读到旧值）。

use std::fs;
use std::io::Read;

use md5::{Digest, Md5};
use pc_core::{CancelToken, CopyError, EntryAttr, OpFs, RecycleOutcome};

use crate::fs_write::{self, native};

/// 真磁盘上的写盘通道。
#[derive(Debug, Default, Clone, Copy)]
pub struct StandardOpFs;

impl StandardOpFs {
    pub const fn new() -> Self {
        Self
    }
}

impl OpFs for StandardOpFs {
    fn attr(&self, path: &str) -> EntryAttr {
        let Ok(md) = fs::metadata(native(path)) else {
            return EntryAttr::default();
        };
        let mtime = md
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        EntryAttr {
            exists: true,
            is_dir: md.is_dir(),
            size: if md.is_dir() { 0 } else { md.len() },
            mtime,
            read_only: md.permissions().readonly(),
        }
    }

    fn list(&self, dir: &str) -> Vec<(String, bool)> {
        let Ok(rd) = fs::read_dir(native(dir)) else {
            return Vec::new();
        };
        let mut out: Vec<(String, bool)> = rd
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                let is_dir = e.file_type().ok()?.is_dir();
                Some((name, is_dir))
            })
            .collect();
        // 枚举顺序随文件系统，**这里排一次**：预演与执行各枚举一次时，
        // 顺序不同会让"逐条对照"变成假差异。
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    fn copy_file(
        &self,
        src: &str,
        dst: &str,
        cancel: &CancelToken,
        on_progress: &mut dyn FnMut(u64, u64),
    ) -> Result<u64, CopyError> {
        fs_write::copy_file(src, dst, cancel, on_progress)
    }

    fn force_dir(&self, dir: &str) -> bool {
        fs_write::force_dir(dir).is_ok()
    }

    fn rename(&self, src: &str, dst: &str) -> bool {
        fs_write::rename(src, dst).is_ok()
    }

    fn remove_file(&self, path: &str) -> bool {
        fs_write::remove_file(path).is_ok()
    }

    fn remove_dir(&self, dir: &str) -> bool {
        // `remove_dir`（不是 `remove_dir_all`）：只删**空**目录。
        // 永久删除一棵树由 core 自底向上逐个删，顺序错了就该失败——
        // 写 `remove_dir_all` 会把"顺序"这条边界悄悄抹掉。
        fs::remove_dir(native(dir)).is_ok()
    }

    fn set_writable(&self, path: &str, writable: bool) -> bool {
        fs_write::set_writable(path, writable).is_ok()
    }

    fn set_mtime(&self, path: &str, unix_secs: i64) -> bool {
        fs_write::set_mod_time(path, unix_secs).is_ok()
    }

    fn space(&self, dir: &str) -> Option<(u64, u64)> {
        // 传进来的可能是目标文件路径（还不存在）——取盘符根再问。
        let root = crate::disk::root_of(dir)?;
        crate::disk::space(&root)
    }

    fn same_volume(&self, a: &str, b: &str) -> bool {
        crate::recycle::same_volume(a, b)
    }

    fn recycle_available(&self, path: &str) -> Option<pc_core::RecycleReason> {
        crate::recycle::unavailable_reason(path)
    }

    fn recycle(&self, path: &str) -> RecycleOutcome {
        crate::recycle::move_to_recycle_bin(path)
    }

    fn recycle_with_receipt(
        &self,
        path: &str,
    ) -> (RecycleOutcome, Option<pc_core::fileops::RecycleReceipt>) {
        crate::recycle::move_to_recycle_bin_with_receipt(path)
    }

    fn recycled_ok(&self, receipt: &pc_core::fileops::RecycleReceipt) -> bool {
        crate::recycle::recycled_ok(receipt)
    }

    fn restore_recycled(&self, receipt: &pc_core::fileops::RecycleReceipt) -> bool {
        crate::recycle::restore_recycled(receipt)
    }

    fn fingerprint(&self, path: &str) -> String {
        let Ok(mut f) = fs::File::open(native(path)) else {
            return String::new();
        };
        let mut h = Md5::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match f.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => h.update(&buf[..n]),
                Err(_) => return String::new(),
            }
        }
        format!("{:x}", h.finalize())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attr_reports_a_real_file() {
        let dir = std::env::temp_dir().join("pc_opfs_attr");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("x.txt");
        fs::write(&p, b"hello").unwrap();
        let fs_ = StandardOpFs::new();
        let a = fs_.attr(&p.to_string_lossy());
        assert!(a.is_file());
        assert_eq!(a.size, 5);
        assert!(!a.read_only);
        assert!(!fs_.attr(&dir.join("nope").to_string_lossy()).exists);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_is_sorted_and_marks_dirs() {
        let dir = std::env::temp_dir().join("pc_opfs_list");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("b.txt"), b"1").unwrap();
        fs::write(dir.join("a.txt"), b"1").unwrap();
        let got = StandardOpFs::new().list(&dir.to_string_lossy());
        assert_eq!(
            got,
            vec![
                ("a.txt".to_string(), false),
                ("b.txt".to_string(), false),
                ("sub".to_string(), true)
            ]
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
