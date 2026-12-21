//! DLL 侧只读注册表：画菜单时现读 `HKCU\Software\PlainCompare\Shell`。
//!
//! 不读磁盘文件、不连应用进程。注册表项由安装器/应用写（同一份规范在
//! `crates/pc-platform/src/app/shell_menu.rs`）。缺项时用英文兜底，保证菜单仍有字。

use crate::model::{Labels, Meta};

const HKEY_CURRENT_USER: usize = 0x8000_0001;
const ERROR_SUCCESS: i32 = 0;
const KEY_READ: u32 = 0x20019;

const ROOT: &str = "Software\\PlainCompare\\Shell";
const LABELS: &str = "Software\\PlainCompare\\Shell\\Labels";

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegOpenKeyExW(
        hkey: usize,
        sub_key: *const u16,
        options: u32,
        sam: u32,
        result: *mut usize,
    ) -> i32;
    fn RegQueryValueExW(
        hkey: usize,
        value_name: *const u16,
        reserved: *mut u32,
        ty: *mut u32,
        data: *mut u8,
        cb: *mut u32,
    ) -> i32;
    fn RegCloseKey(hkey: usize) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn read_value(key_path: &str, name: &str) -> Option<String> {
    let path_w = wide(key_path);
    let mut key: usize = 0;
    let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path_w.as_ptr(), 0, KEY_READ, &mut key) };
    if rc != ERROR_SUCCESS {
        return None;
    }
    let name_w = wide(name);
    let mut ty: u32 = 0;
    let mut buf = vec![0u8; 8192];
    let mut cb = buf.len() as u32;
    let rc = unsafe {
        RegQueryValueExW(
            key,
            name_w.as_ptr(),
            std::ptr::null_mut(),
            &mut ty,
            buf.as_mut_ptr(),
            &mut cb,
        )
    };
    unsafe { RegCloseKey(key) };
    if rc != ERROR_SUCCESS || ty != 1 {
        return None;
    }
    let units: Vec<u16> = buf[..cb as usize]
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|u| *u != 0)
        .collect();
    String::from_utf16(&units).ok()
}

fn label(name: &str) -> Option<String> {
    read_value(LABELS, name).filter(|s| !s.is_empty())
}

fn or_default(got: Option<String>, fallback: &str) -> String {
    got.unwrap_or_else(|| fallback.to_string())
}

/// 读完整元数据。单项读不到用兜底，不因一个缺项把整个菜单弄没。
pub fn load_meta() -> Meta {
    let d = Labels::default();
    let labels = Labels {
        set_left: or_default(label("SetLeft"), &d.set_left),
        with_prefix: or_default(label("WithPrefix"), &d.with_prefix),
        with_file_text_suffix: or_default(label("WithFileText"), &d.with_file_text_suffix),
        with_file_exact_suffix: or_default(label("WithFileExact"), &d.with_file_exact_suffix),
        with_dir_suffix: or_default(label("WithDir"), &d.with_dir_suffix),
        compare_files_text: or_default(label("CompareFilesText"), &d.compare_files_text),
        compare_files_exact: or_default(label("CompareFilesExact"), &d.compare_files_exact),
        compare_folders: or_default(label("CompareFolders"), &d.compare_folders),
    };
    let left_path = read_value(ROOT, "LeftPath").filter(|s| !s.trim().is_empty());
    let left_kind = read_value(ROOT, "LeftKind").filter(|s| !s.is_empty());
    Meta {
        exe_path: or_default(read_value(ROOT, "ExePath"), ""),
        icon_path: or_default(read_value(ROOT, "IconPath"), ""),
        left_path,
        left_kind,
        text_exts: or_default(read_value(ROOT, "TextExts"), ""),
        labels,
    }
}
