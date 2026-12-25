//! 回收站（S4.8 的机制层）。
//!
//! core 定三档策略（`align_ops::DeleteMode`），这里只回答两件事：
//!
//! 1. **这个位置有没有回收站**（`GetDriveTypeW`，按卷判）；
//! 2. **把这一项交给系统**（`SHFileOperationW` + `FOF_ALLOWUNDO`）。
//!
//! 三条硬规矩（都是旧栈实测出来的）：
//!
//! - `FOF_ALLOWUNDO` 缺了这一位就是**永久删除**——它就是「默认进回收站」的
//!   全部技术含义，写错一个标志，用户的文件就没了；
//! - 成功与否看**路径是否真的消失**，不看返回码：`SHFileOperationW` 成功时
//!   也常返回 2（`ERROR_FILE_NOT_FOUND`），只看返回值会把成功当失败；
//! - **绝不静默降级成永久删除**：这个位置没有回收站就如实回
//!   `Unavailable(原因码)`，由界面去问用户（01-§3 / 02-§5.2）。
//!
//! ⚠ `SHFileOperationW` 不认 `\\?\` 前缀：超过 `MAX_PATH` 的路径会失败。
//! 那种情况返回 `Failed`，走"移不成"那条路——同样要问用户，不是我们替他去删。

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use pc_core::fileops::{RecycleOutcome, RecycleReason, RecycleReceipt};

/// `SHFILEOPSTRUCTW`。字段顺序与 Windows SDK 一致，`#[repr(C)]` 负责补位。
#[repr(C)]
struct ShFileOpStructW {
    hwnd: isize,
    w_func: u32,
    p_from: *const u16,
    p_to: *const u16,
    f_flags: u16,
    f_any_operations_aborted: i32,
    h_name_mappings: *mut core::ffi::c_void,
    lpsz_progress_title: *const u16,
}

const FO_DELETE: u32 = 3;
/// 「进回收站」。**没有它 = 永久删除。**
const FOF_ALLOWUNDO: u16 = 0x0040;
const FOF_NOCONFIRMATION: u16 = 0x0010;
const FOF_SILENT: u16 = 0x0004;
const FOF_NOERRORUI: u16 = 0x0400;

const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const DRIVE_REMOTE: u32 = 4;
const DRIVE_CDROM: u32 = 5;
const DRIVE_RAMDISK: u32 = 6;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetDriveTypeW(root: *const u16) -> u32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHFileOperationW(op: *mut ShFileOpStructW) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// 路径所在卷的根（`D:\a\b` → `D:\`）。UNC 原样返回（它本身就是根）。
fn volume_root_of(path: &str) -> Option<String> {
    let p = path.trim();
    if p.is_empty() {
        return None;
    }
    // UNC：`\\server\share\...` → 取到 share 那一级
    if p.starts_with("\\\\") {
        let mut parts = p[2..].split('\\').filter(|s| !s.is_empty());
        let server = parts.next()?;
        let share = parts.next()?;
        return Some(format!("\\\\{server}\\{share}\\"));
    }
    let bytes = p.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Some(format!("{}:\\", (bytes[0] as char).to_ascii_uppercase()));
    }
    None
}

/// 这个位置有没有回收站。`None` = 有。
pub fn unavailable_reason(path: &str) -> Option<RecycleReason> {
    let Some(root) = volume_root_of(path) else {
        return Some(RecycleReason::UnknownVolume);
    };
    // UNC 单独判：`GetDriveTypeW` 只认盘符，对 `\\server\share` 会返回
    // `DRIVE_UNKNOWN`，那样给用户的原因就不对了（旧栈踩过）。
    if root.starts_with("\\\\") {
        return Some(RecycleReason::NetworkDrive);
    }
    let w = wide(&root);
    // SAFETY: 入参是 NUL 结尾的宽字符串，出参是 u32 枚举值。
    match unsafe { GetDriveTypeW(w.as_ptr()) } {
        DRIVE_FIXED | DRIVE_RAMDISK => None,
        DRIVE_REMOTE => Some(RecycleReason::NetworkDrive),
        DRIVE_REMOVABLE => Some(RecycleReason::Removable),
        DRIVE_CDROM => Some(RecycleReason::Cdrom),
        _ => Some(RecycleReason::UnknownVolume),
    }
}

/// 把一个路径交给回收站（文件或整棵目录都行，系统自己递归）。
pub fn move_to_recycle_bin(path: &str) -> RecycleOutcome {
    if let Some(reason) = unavailable_reason(path) {
        return RecycleOutcome::Unavailable(reason);
    }
    // 本来就不在：删除的目的已经达成，不必惊动系统。
    if !crate::fs_write::exists(path) {
        return RecycleOutcome::Recycled;
    }

    // `pFrom` 要的是「一个或多个以 NUL 结尾的路径，整体再以 NUL 收尾」。
    // 单个路径就是 `path\0` 再补一个结尾 \0。
    let mut from: Vec<u16> = wide(path);
    from.push(0);

    let mut op = ShFileOpStructW {
        hwnd: 0,
        w_func: FO_DELETE,
        p_from: from.as_ptr(),
        p_to: std::ptr::null(),
        f_flags: FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI,
        f_any_operations_aborted: 0,
        h_name_mappings: std::ptr::null_mut(),
        lpsz_progress_title: std::ptr::null(),
    };

    // 返回值**故意丢掉**：见模块注释第 2 条。
    // SAFETY: `op` 指向本函数栈上的有效结构，`p_from` 指向 `from` 的堆缓冲，
    // 两者都活到调用结束；`p_to` / 映射表 / 标题都是空指针，SDK 允许。
    unsafe {
        SHFileOperationW(&mut op);
    }

    // 判据只有一条：**路径真的消失了吗**。
    // `fAnyOperationsAborted` 只用来解释"为什么还在"，不参与判定——
    // 它在"中止时已经删掉一部分"的情况下也会置位，拿它当判据会把成功说成失败。
    if crate::fs_write::exists(path) {
        RecycleOutcome::Failed
    } else {
        RecycleOutcome::Recycled
    }
}

// ---------------------------------------------------------------- 可还原凭据（撤销删除）

/// 某个卷的回收站里现存的所有 `$I` 信息文件。
///
/// Windows 的每卷回收站是 `<卷根>\$Recycle.Bin\<SID>\`；每个被删项有一对
/// `$I<id>[.ext]`（原始路径 + 删除时间）与 `$R<id>[.ext]`（数据本体）。
/// 这里不解析 SID，只按名字前缀扫——当前用户删的条目一定会落在其中一个 SID 目录里。
fn info_set(volume_root: &str) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    let base = format!(
        "{}\\$Recycle.Bin",
        volume_root.trim_end_matches(['\\', '/'])
    );
    let Ok(rd) = std::fs::read_dir(&base) else {
        return out;
    };
    for entry in rd.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Ok(inner) = std::fs::read_dir(&dir) else {
            continue;
        };
        for it in inner.flatten() {
            if it.file_name().to_string_lossy().starts_with("$I") {
                out.insert(it.path());
            }
        }
    }
    out
}

/// 解析 `$I` 条目：`(原始绝对路径, 删除时间 FILETIME)`。
///
/// 格式（Vista 起，version == 2）：8 字节版本、8 字节大小、8 字节 FILETIME、
/// 4 字节路径字符数、随后 UTF-16LE 路径（可能带结尾 NUL）。
fn parse_info(path: &Path) -> Option<(String, u64)> {
    let b = std::fs::read(path).ok()?;
    if b.len() < 28 {
        return None;
    }
    let ver = u64::from_le_bytes(b[0..8].try_into().ok()?);
    if ver != 2 {
        return None;
    }
    let ft = u64::from_le_bytes(b[16..24].try_into().ok()?);
    let n = u32::from_le_bytes(b[24..28].try_into().ok()?) as usize;
    let end = 28usize.checked_add(n.checked_mul(2)?)?;
    if b.len() < end {
        return None;
    }
    let units: Vec<u16> = (0..n)
        .map(|i| u16::from_le_bytes([b[28 + i * 2], b[28 + i * 2 + 1]]))
        .collect();
    let s = String::from_utf16_lossy(&units);
    Some((s.trim_end_matches('\0').to_string(), ft))
}

fn same_original(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        s.trim()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

/// 移入回收站并带回凭据：删除前后各扫一次 `$I`，取「新增且原始路径吻合」的那一条。
///
/// 找不到凭据时照常返回 `Recycled` + `None`——删除本身成功，只是不可撤销
/// （按「没凭据就不给撤销」处理，绝不为了凑凭据把删除说成失败）。
pub fn move_to_recycle_bin_with_receipt(path: &str) -> (RecycleOutcome, Option<RecycleReceipt>) {
    if let Some(reason) = unavailable_reason(path) {
        return (RecycleOutcome::Unavailable(reason), None);
    }
    if !crate::fs_write::exists(path) {
        return (RecycleOutcome::Recycled, None);
    }
    let Some(root) = volume_root_of(path) else {
        return (move_to_recycle_bin(path), None);
    };
    let before = info_set(&root);
    let outcome = move_to_recycle_bin(path);
    if outcome != RecycleOutcome::Recycled {
        return (outcome, None);
    }
    let after = info_set(&root);
    let mut best: Option<(u64, PathBuf)> = None;
    for info in after.difference(&before) {
        let Some((orig, ft)) = parse_info(info) else {
            continue;
        };
        if same_original(&orig, path) && best.as_ref().map_or(true, |(f, _)| ft >= *f) {
            best = Some((ft, info.clone()));
        }
    }
    let receipt = best.and_then(|(_, info)| {
        let name = info.file_name()?.to_string_lossy().to_string();
        let rest = name.strip_prefix("$I")?;
        let data = info.with_file_name(format!("$R{rest}"));
        if !data.exists() {
            return None;
        }
        Some(RecycleReceipt {
            rel: String::new(),
            original: path.to_string(),
            info: info.to_string_lossy().to_string(),
            data: data.to_string_lossy().to_string(),
        })
    });
    (outcome, receipt)
}

/// 凭据对应的条目是否还原得回来：原位置空着、`$R` 数据还在。
pub fn recycled_ok(receipt: &RecycleReceipt) -> bool {
    !receipt.original.trim().is_empty()
        && !receipt.data.trim().is_empty()
        && !crate::fs_write::exists(&receipt.original)
        && Path::new(&receipt.data).exists()
}

/// 把 `$R` 数据改名回原位，再删掉 `$I` 信息条目。
///
/// 原位置的父目录可能被后续清理空文件夹删掉了——先把它建回去（原本就该有它）。
/// 成功判据是**原位真的出现了**，不把 `$I` 是否删掉算进成败（那只影响回收站列表的残影）。
pub fn restore_recycled(receipt: &RecycleReceipt) -> bool {
    if receipt.original.trim().is_empty() || receipt.data.trim().is_empty() {
        return false;
    }
    if crate::fs_write::exists(&receipt.original) {
        return false;
    }
    if !Path::new(&receipt.data).exists() {
        return false;
    }
    if let Some(parent) = Path::new(&receipt.original).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if crate::fs_write::rename(&receipt.data, &receipt.original).is_err() {
        return false;
    }
    let _ = std::fs::remove_file(&receipt.info);
    crate::fs_write::exists(&receipt.original)
}

/// 两个路径是不是同一个卷（同卷的剪切 = 改名，一个字节都不用写）。
///
/// 按**卷根**比，不看路径在不在盘上：目标通常还不存在。
pub fn same_volume(a: &str, b: &str) -> bool {
    match (volume_root_of(a), volume_root_of(b)) {
        (Some(x), Some(y)) => x.eq_ignore_ascii_case(&y),
        // 取不到卷根（相对路径 / 怪路径）：保守地当"不同卷"，
        // 走复制 + 删源那条慢但正确的路。
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_root_takes_the_drive_or_the_share() {
        assert_eq!(volume_root_of(r"D:\a\b").as_deref(), Some(r"D:\"));
        assert_eq!(volume_root_of("d:/a").as_deref(), Some(r"D:\"));
        assert_eq!(
            volume_root_of(r"\\srv\share\a\b").as_deref(),
            Some(r"\\srv\share\")
        );
        assert_eq!(volume_root_of("relative.txt"), None);
    }

    #[test]
    fn unc_is_network_and_has_no_recycle_bin() {
        assert_eq!(
            unavailable_reason(r"\\srv\share\a.txt"),
            Some(RecycleReason::NetworkDrive)
        );
    }

    #[test]
    fn same_volume_follows_the_volume_root() {
        assert!(same_volume(r"D:\a\x.txt", r"D:\b\y.txt"));
        assert!(!same_volume(r"D:\a\x.txt", r"E:\b\y.txt"));
        assert!(!same_volume("rel.txt", r"D:\a"));
    }
}
