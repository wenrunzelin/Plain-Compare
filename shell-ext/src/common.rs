//! 两套 COM 实现共用的地基：CLSID、COM 计数、panic 护栏、路径与启动。
//!
//! 一个 DLL 里同时装 Win10 的 `IContextMenu`（`com.rs`）与 Win11 的
//! `IExplorerCommand` ×3（`explorer_command.rs`），由 `DllGetClassObject`
//! 按 CLSID 分派。注册层按当前系统只挂其中一套，所以菜单不会重复。

use std::sync::atomic::{AtomicUsize, Ordering};

use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, INVALID_FILE_ATTRIBUTES, WIN32_FIND_DATAW,
};
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::UI::Shell::{IShellLinkW, ShellExecuteW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows_core::{Interface, GUID, PCWSTR};

use crate::model;

/// Win10 经典菜单用：`IShellExtInit` + `IContextMenu`，一个 CLSID 出三条命令。
pub const CLSID_CONTEXT_MENU: GUID = GUID::from_u128(0x4F0C7A10_3B6E_4C1A_9D2E_8A7B6C5D4E01);
/// Win11 经典菜单用：`IExplorerCommand`，三个动词各自一个 CLSID。
pub const CLSID_COMPARE: GUID = GUID::from_u128(0x4F0C7A10_3B6E_4C1A_9D2E_8A7B6C5D4E11);
pub const CLSID_SET_LEFT: GUID = GUID::from_u128(0x4F0C7A10_3B6E_4C1A_9D2E_8A7B6C5D4E12);
pub const CLSID_WITH_LEFT: GUID = GUID::from_u128(0x4F0C7A10_3B6E_4C1A_9D2E_8A7B6C5D4E13);

pub static SERVER_REFS: AtomicUsize = AtomicUsize::new(0);

pub struct ServerRef;

impl ServerRef {
    pub fn new() -> Self {
        SERVER_REFS.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for ServerRef {
    fn drop(&mut self) {
        SERVER_REFS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 任何 panic 在 COM 边界被拦住，返回 `E_FAIL` 而不是拖垮资源管理器。
pub fn guard<T>(f: impl FnOnce() -> windows_core::Result<T>) -> windows_core::Result<T> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(_) => Err(E_FAIL.into()),
    }
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// `Mutex` 中毒时照样取里面的状态：Explorer 不能因为一次 panic 就再也不出菜单。
pub fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn module_dir() -> String {
    let mut buf = vec![0u16; 32768];
    let n = unsafe { GetModuleFileNameW(None, &mut buf) } as usize;
    if n == 0 || n >= buf.len() {
        return String::new();
    }
    let s = String::from_utf16_lossy(&buf[..n]);
    let cut = s.rfind(['\\', '/']).map(|i| i + 1).unwrap_or(0);
    s[..cut].trim_end_matches(['\\', '/']).to_string()
}

pub fn exe_path(meta: &model::Meta) -> String {
    if !meta.exe_path.trim().is_empty() {
        return meta.exe_path.clone();
    }
    let dir = module_dir();
    if dir.is_empty() {
        "plaincompare.exe".to_string()
    } else {
        format!("{dir}\\plaincompare.exe")
    }
}

pub fn icon_spec(meta: &model::Meta) -> String {
    if !meta.icon_path.trim().is_empty() {
        return meta.icon_path.clone();
    }
    format!("{},0", exe_path(meta))
}

/// 把 `.lnk` 解析成目标路径；不是快捷方式、目标解析失败或为空时返回 `None`。
pub fn resolve_shortcut(path: &str) -> Option<String> {
    if !path.to_ascii_lowercase().ends_with(".lnk") {
        return None;
    }
    unsafe {
        let link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        let w = wide(path);
        file.Load(PCWSTR(w.as_ptr()), STGM(0)).ok()?;
        let mut buf = vec![0u16; 32768];
        link.GetPath(&mut buf, std::ptr::null_mut::<WIN32_FIND_DATAW>(), 0)
            .ok()?;
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        if n == 0 {
            return None;
        }
        let target = String::from_utf16_lossy(&buf[..n]);
        if target.trim().is_empty() {
            None
        } else {
            Some(target)
        }
    }
}

/// 把一个选中项路径变成 `model::Item`：
/// `.lnk` 解析成目标（目标存在时按目标判文件夹），其余按路径本身判文件夹。
pub fn item_from_path(path: String) -> model::Item {
    let attrs_of = |p: &str| -> Option<u32> {
        let w = wide(p);
        let a = unsafe { GetFileAttributesW(PCWSTR(w.as_ptr())) };
        if a == INVALID_FILE_ATTRIBUTES {
            None
        } else {
            Some(a)
        }
    };
    if path.to_ascii_lowercase().ends_with(".lnk") {
        if let Some(target) = resolve_shortcut(&path) {
            if let Some(attrs) = attrs_of(&target) {
                let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                return model::Item { path: target, is_dir };
            }
        }
    }
    let is_dir = attrs_of(&path)
        .map(|a| (a & FILE_ATTRIBUTE_DIRECTORY.0) != 0)
        .unwrap_or(false);
    model::Item { path, is_dir }
}

pub fn launch(exe: &str, args: &[String]) -> windows_core::Result<()> {
    let op = wide("open");
    let exe_w = wide(exe);
    let params = model::params_line(args);
    let params_w = wide(&params);
    let h = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(exe_w.as_ptr()),
            PCWSTR(params_w.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if (h.0 as isize) > 32 {
        Ok(())
    } else {
        Err(E_FAIL.into())
    }
}

