//! 写盘原语（机制层）。
//!
//! **本模块只回答"怎么做"，不回答"该不该做"。** 覆盖门槛、备份时机、失败分级
//! 全在 `pc-core::fileops::sync_ops`——那是同步类自己的判据，对齐类要另写一份。
//! 把"目标已存在要不要覆盖"这类判断塞进这里，就是 02-§8.4 说的耦合。
//!
//! 三条边界：
//!
//! 1. **长路径前缀只在这里出现**（`\\?\`）。core 给的是普通路径，不知道 Windows
//!    那个前缀的存在（02-§8.8）；
//! 2. **失败与取消都不留半成品**：`copy_file` 自己清掉写了一半的目标再返回错误。
//!    调用方仍要**再判一次**（复制失败往往正是磁盘/权限有问题，同一环境下清理也
//!    可能失败——旧栈踩过）；
//! 3. **不做 fsync**：与旧栈 `TFileStream` 同口径。十万个小文件逐个 sync 会让复制
//!    慢一个数量级，而"文件已关闭"在用户视角就是写完了。
//!
//! 位置参数一律是**完整系统路径**（已由 core 用两侧根拼好），本模块不做 rel 换算。

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use pc_core::CancelToken;
// 错误的形状定在 core（驱动要按它分流"取消 / 系统错误"），平台只负责产生。
pub use pc_core::fileops::CopyError;

/// 复制分块 1 MiB（旧栈同口径）。取消检查的粒度就是它。
const CHUNK: usize = 1024 * 1024;

/// 把普通路径变成系统能吃的路径。
///
/// Windows 上超长路径（>260）必须加 `\\?\` 前缀；UNC 路径要写成 `\\?\UNC\…`。
/// 已经带前缀的原样返回（core 不该给，但重复加前缀会得到非法路径）。
pub(crate) fn native(path: &str) -> PathBuf {
    #[cfg(windows)]
    {
        let p = path.trim();
        // ⚠ `\\?\` 前缀下 Win32 **不认正斜杠**：`\\?\D:/a/b` 会让
        // `metadata()` 一律返回「不存在」。core 的 `join_rel` 沿用根的写法，
        // 而配置里存下来的根可能是 `D:/L` 这种——所以这里必须先规范化，
        // 再谈前缀。（实测：不规范化时预演报「源缺失」，复制当场变成空操作。）
        let p = if p.contains('/') {
            p.replace('/', r"\")
        } else {
            p.to_string()
        };
        if p.starts_with(r"\\?\") {
            return PathBuf::from(p);
        }
        if let Some(rest) = p.strip_prefix(r"\\") {
            return PathBuf::from(format!(r"\\?\UNC\{rest}"));
        }
        // 只有绝对路径能加前缀；相对路径加了反而更错。
        if p.len() >= 2 && p.as_bytes()[1] == b':' {
            return PathBuf::from(format!(r"\\?\{p}"));
        }
        PathBuf::from(p)
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(path)
    }
}

/// 分块复制，可取消、可报进度。
///
/// 返回写进去的字节数。**失败或取消时目标已被删掉**，调用方不会看到半成品。
/// 进度回调每次都调（含开始那一帧 `(0, total)`），由调用方决定要不要节流——
/// 平台层不做节流判断，它不知道界面一帧有多长。
pub fn copy_file(
    src: &str,
    dst: &str,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<u64, CopyError> {
    let sp = native(src);
    let dp = native(dst);

    let mut input = File::open(&sp).map_err(|e| CopyError::Io(e.to_string()))?;
    let total = input.metadata().map(|m| m.len()).unwrap_or(0);

    let mut output = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&dp)
        .map_err(|e| CopyError::Io(e.to_string()))?;

    let mut buf = vec![0u8; CHUNK];
    let mut done = 0u64;
    on_progress(0, total);

    loop {
        // **每块查一次**，不是只在入口查（旧栈 8 秒才停就是这个错）。
        if cancel.is_cancelled() {
            drop(output);
            let _ = fs::remove_file(&dp);
            return Err(CopyError::Cancelled);
        }
        let n = match input.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                drop(output);
                let _ = fs::remove_file(&dp);
                return Err(CopyError::Io(e.to_string()));
            }
        };
        if let Err(e) = output.write_all(&buf[..n]) {
            drop(output);
            let _ = fs::remove_file(&dp);
            return Err(CopyError::Io(e.to_string()));
        }
        done += n as u64;
        on_progress(done, total);
    }

    if let Err(e) = output.flush() {
        drop(output);
        let _ = fs::remove_file(&dp);
        return Err(CopyError::Io(e.to_string()));
    }
    Ok(done)
}

/// 建目录（含中间层）。已存在不算错——复制前必调，判"在不在"是 core 的事。
pub fn force_dir(path: &str) -> std::io::Result<()> {
    fs::create_dir_all(native(path))
}

/// 改名 / 移动。**同卷**；跨卷由调用方决定怎么做（同步类只拿它做同目录备份）。
pub fn rename(src: &str, dst: &str) -> std::io::Result<()> {
    fs::rename(native(src), native(dst))
}

/// 删一个文件。目录不走这里。
pub fn remove_file(path: &str) -> std::io::Result<()> {
    fs::remove_file(native(path))
}

/// 读一个文件的大小。不存在或读不了返回 `None`。
pub fn file_size(path: &str) -> Option<u64> {
    fs::metadata(native(path)).ok().filter(|m| m.is_file()).map(|m| m.len())
}

/// 在不在（文件或目录都算）。
pub fn exists(path: &str) -> bool {
    Path::new(&native(path)).exists()
}

/// 是不是目录。
pub fn is_dir(path: &str) -> bool {
    fs::metadata(native(path)).map(|m| m.is_dir()).unwrap_or(false)
}

/// 是不是只读。读不了按"不是只读"——读不了的文件后面那句 `set_writable` 会失败并如实上报。
pub fn is_read_only(path: &str) -> bool {
    fs::metadata(native(path))
        .map(|m| m.permissions().readonly())
        .unwrap_or(false)
}

/// 改只读属性（Windows 上就是 FILE_ATTRIBUTE_READONLY）。
///
/// 覆盖只读目标前必须清掉（FR-C-14）：不清就改不了名、也就备份不了，
/// 整条覆盖会以 `coBackupFailed` 中止。
pub fn set_writable(path: &str, writable: bool) -> std::io::Result<()> {
    let p = native(path);
    let mut perms = fs::metadata(&p)?.permissions();
    perms.set_readonly(!writable);
    fs::set_permissions(&p, perms)
}

/// 把目标的修改时间设成给定的 UTC 秒数（同步类的第 4 步）。
///
/// 为什么必须做：不做的话复制完的目标"刚写过"→ 比源新 → 下一次比较显示"较新"，
/// 一条本来已经一致的记录被自己污染。这不只是复制细节，是判定正确性的一部分。
pub fn set_mod_time(path: &str, unix_secs: i64) -> std::io::Result<()> {
    let p = native(path);
    // 打开时不截断、不创建：只改时间，一个字节都不碰内容。
    let f = OpenOptions::new().write(true).open(&p)?;
    let when = if unix_secs >= 0 {
        UNIX_EPOCH + Duration::from_secs(unix_secs as u64)
    } else {
        UNIX_EPOCH - Duration::from_secs(unix_secs.unsigned_abs())
    };
    f.set_times(fs::FileTimes::new().set_modified(when))
}

/// 读修改时间（UTC 秒）。测试与判据用。
pub fn mod_time(path: &str) -> Option<i64> {
    let t = fs::metadata(native(path)).ok()?.modified().ok()?;
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => Some(d.as_secs() as i64),
        Err(e) => Some(-(e.duration().as_secs() as i64)),
    }
}

/// 现在的 UTC 秒数。**只在这一处取时间**（走 `clock`，不另取）。
pub fn now_secs() -> i64 {
    crate::clock::unix_now()
}

/// 把 UTC 秒数格式化成 `YYYYMMDD_HHNNSS`（**本地时间**，备份名用）。
///
/// 备份名是给人看的：用户要在资源管理器里认出"这是哪次操作留下的"，
/// 所以用本地时间。**换算只走 `clock.rs` 那一套**——同一个 crate 里开两份
/// 日历算法，迟早出现"日志时间是 A、备份名是 B"。
pub fn stamp_for_name(unix_secs: i64) -> String {
    let offset = i64::from(crate::clock::utc_offset_secs());
    let secs = unix_secs.saturating_add(offset);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = crate::clock::civil_from_days(days);
    format!(
        "{y:04}{m:02}{d:02}_{:02}{:02}{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_folds_forward_slashes_before_prefixing() {
        // `\\?\` 前缀下只认反斜杠：`\\?\D:/a` 会被当成无效路径。
        // 配置里的根可能写成 `D:/L`，所以这里必须先规范化。
        assert_eq!(native("D:/a/b.txt").to_string_lossy(), "\\\\?\\D:\\a\\b.txt");
    }

    #[test]
    fn native_prefixes_absolute_windows_paths_once() {
        let p = native("D:\\a\\b.txt");
        assert!(p.to_string_lossy().starts_with(r"\\?\D:\a\b.txt"));
        // 已经是前缀的原样返回，不会变成 `\\?\\\?\…`
        let again = native(&p.to_string_lossy());
        assert_eq!(again, p);
        // UNC 走 `\\?\UNC\`
        let u = native(r"\\server\share\x");
        assert_eq!(u.to_string_lossy(), r"\\?\UNC\server\share\x");
        // 相对路径不动：加了前缀反而更错。
        assert_eq!(native("rel\\x"), PathBuf::from("rel\\x"));
    }

    #[test]
    fn stamp_for_name_is_compact_and_fixed_width() {
        // 不断言具体时区偏移（机器在哪都合法），断言格式与"差一小时看得出来"。
        let a = stamp_for_name(1_794_096_000);
        assert_eq!(a.len(), 15, "YYYYMMDD_HHNNSS 是 15 个字符：{a}");
        assert_eq!(&a[8..9], "_");
        assert_eq!(&a[..4], "2026");
        let b = stamp_for_name(1_794_096_000 + 3600);
        assert_ne!(a, b);
    }

    #[test]
    fn copy_file_reports_progress_and_copies_bytes() {
        let dir = std::env::temp_dir().join("pc_fswrite_test_copy");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("a.bin");
        let dst = dir.join("b.bin");
        fs::write(&src, vec![7u8; 2 * CHUNK + 123]).unwrap();

        let cancel = CancelToken::new();
        let mut last = (0u64, 0u64);
        let written = copy_file(
            &src.to_string_lossy(),
            &dst.to_string_lossy(),
            &cancel,
            &mut |d, t| last = (d, t),
        )
        .unwrap();
        assert_eq!(written, (2 * CHUNK + 123) as u64);
        assert_eq!(last.0, last.1, "最后一帧进度必须走满");
        assert_eq!(fs::read(&dst).unwrap().len(), written as usize);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancelled_copy_leaves_no_half_file() {
        let dir = std::env::temp_dir().join("pc_fswrite_test_cancel");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("a.bin");
        let dst = dir.join("b.bin");
        fs::write(&src, vec![1u8; 3 * CHUNK]).unwrap();

        let cancel = CancelToken::new();
        cancel.cancel(); // 一开始就取消：第一块之前就该停
        let err = copy_file(
            &src.to_string_lossy(),
            &dst.to_string_lossy(),
            &cancel,
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(err.is_cancelled(), "取消要如实报 Cancelled");
        assert!(!dst.exists(), "取消后目标不许留半成品");
        let _ = fs::remove_dir_all(&dir);
    }
}
