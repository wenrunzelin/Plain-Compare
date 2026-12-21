//! 系统文件对话框。
//!
//! 为什么要它：拖放只照顾"手边正好有窗口"的场景。用户从"我的电脑"一层层点进去找
//! 一对目录时，拖放反而更麻烦——**浏览按钮是给这条路的**，两者不冲突。
//!
//! 为什么不自己画一个目录树选择器：系统对话框自带收藏夹、网络位置、最近访问、
//! 新建文件夹、键盘导航、输入法。重造一遍等于把这些再实现一次，而且永远差一点。
//!
//! 一处刻意的省略：**不传标题、不传文件过滤器**。少传两串用户可见文字，
//! 就少两处"要翻译却翻译不了"的地方——对话框由系统绘制，字体与语言跟系统走，
//! 我们塞中文进去，在英文系统上就是一行突兀的中文。
//!
//! 两个选择：
//! - 目录用 `SHBrowseForFolderW` 的**经典样式**：不吃 COM 初始化。新版
//!   `IFileOpenDialog` 要先 `CoInitialize` 并跑 STA，多一层与 gpui 主线程的耦合，
//!   为一个"选目录"不值。
//! - 文件用 `GetOpenFileNameW`：同理，不碰 COM。

use std::ffi::c_void;
use std::ptr;

#[repr(C)]
struct BrowseInfoW {
    hwnd_owner: isize,
    pidl_root: *mut c_void,
    psz_display_name: *mut u16,
    lpsz_title: *const u16,
    ul_flags: u32,
    lpfn: *const c_void,
    l_param: isize,
    i_image: i32,
}

/// `OPENFILENAMEW` 的布局。
///
/// ⚠ **字段顺序不能凭印象排**：这是系统按 `lStructSize` 认版本的结构，
/// 顺序错一位，对话框要么不弹、要么把 `Flags` 当成指针读。写成文档里的顺序，
/// 并由 `open_file_name_struct_layout_matches_win32` 这条测试钉住**总大小与关键偏移**。
///
/// ⚠ `n_max_file_title` 是**不能省**的：它自己没人用（传 0），但它占了 4 字节，
/// 少了它后面所有字段整体前移 8 字节、`l_struct_size` 少报 8
/// ——系统按这个数字判版本，认不得就直接返回失败，**对话框根本不出现**。
/// 这个坑真的踩过：界面上表现为"浏览按钮没反应"。
#[repr(C)]
struct OpenFileNameW {
    l_struct_size: u32,
    hwnd_owner: isize,
    h_instance: isize,
    lpstr_filter: *const u16,
    lpstr_custom_filter: *mut u16,
    n_max_cust_filter: u32,
    n_filter_index: u32,
    lpstr_file: *mut u16,
    n_max_file: u32,
    lpstr_file_title: *mut u16,
    /// `lpstrFileTitle` 缓冲的容量。我们不要标题（传 0），但字段必须在。
    n_max_file_title: u32,
    lpstr_initial_dir: *const u16,
    lpstr_title: *const u16,
    flags: u32,
    n_file_offset: u16,
    n_file_extension: u16,
    lpstr_def_ext: *const u16,
    l_cust_data: isize,
    lpfn_hook: *const c_void,
    lp_template_name: *const u16,
    pv_reserved: *mut c_void,
    dw_reserved: u32,
    flags_ex: u32,
}

const OFN_PATH_MUST_EXIST: u32 = 0x0000_0800;
const OFN_FILE_MUST_EXIST: u32 = 0x0000_1000;
const OFN_NO_CHANGE_DIR: u32 = 0x0000_0008;
const OFN_EXPLORER: u32 = 0x0008_0000;
const OFN_OVERWRITEPROMPT: u32 = 0x0000_0002;
const OFN_HIDEREADONLY: u32 = 0x0000_0004;

// 路径缓冲给到 1024：MAX_PATH 是 260，但长路径用户确实有，
// 缓冲小了会被**截断成另一条合法路径**——那种错最难看出来。
const PATH_BUF: usize = 1024;

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHBrowseForFolderW(info: *const BrowseInfoW) -> *mut c_void;
    fn SHGetPathFromIDListW(pidl: *const c_void, path: *mut u16) -> i32;
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoTaskMemFree(p: *mut c_void);
    fn CoInitializeEx(reserved: *mut c_void, coinit: u32) -> i32;
    fn CoUninitialize();
}

const COINIT_APARTMENTTHREADED: u32 = 0x2;
const S_OK: i32 = 0;

/// 对话框改由**后台线程**弹出后，该线程需要自己把 COM 起成 STA
/// （shell 对话框内部走 shell 扩展/COM；没起过时部分机器上会退化成残缺界面或直接失败）。
///
/// 已经在 STA 的线程上会返回 `S_FALSE`，此时不配对 `CoUninitialize`；
/// 该线程上已被别人用别的模式起过（`RPC_E_CHANGED_MODE`）也照样不动它。
struct StaGuard {
    owned: bool,
}

impl StaGuard {
    fn enter() -> Self {
        // SAFETY: 传空保留参数是文档允许的；返回值只用来决定是否配对反初始化。
        let hr = unsafe { CoInitializeEx(ptr::null_mut(), COINIT_APARTMENTTHREADED) };
        Self { owned: hr == S_OK }
    }
}

impl Drop for StaGuard {
    fn drop(&mut self) {
        if self.owned {
            // SAFETY: 与上面的 CoInitializeEx 成对。
            unsafe { CoUninitialize() };
        }
    }
}

#[link(name = "comdlg32")]
unsafe extern "system" {
    fn GetOpenFileNameW(ofn: *mut OpenFileNameW) -> i32;
    fn GetSaveFileNameW(ofn: *mut OpenFileNameW) -> i32;
}

/// 把一个以 0 结尾的宽字符串读成 `String`。
fn wide_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// 选一个文件夹。取消返回 `None`。
///
/// `owner` 是主窗原生句柄：传 0 也能弹，但对话框会失去"跟主窗居中、随主窗最小化"的行为。
pub fn pick_folder(owner: isize) -> Option<String> {
    let _sta = StaGuard::enter();
    let info = BrowseInfoW {
        hwnd_owner: owner,
        pidl_root: ptr::null_mut(),
        psz_display_name: ptr::null_mut(),
        lpsz_title: ptr::null(),
        ul_flags: 0,
        lpfn: ptr::null(),
        l_param: 0,
        i_image: 0,
    };
    // SAFETY: `info` 是按 SYSTEMTIME 之外的 Win32 布局手写的 POD 结构，
    // 字段类型与 `BROWSEINFOW` 一一对应，且所有指针要么是空、要么指向我们自己
    // 活过这次调用的缓冲；不把局部变量的地址存进任何地方。
    let pidl = unsafe { SHBrowseForFolderW(&info) };
    if pidl.is_null() {
        return None; // 用户取消
    }
    let mut buf = [0u16; PATH_BUF];
    // SAFETY: pidl 来自上面那次调用、尚未释放；buf 是我们的可写缓冲。
    let ok = unsafe { SHGetPathFromIDListW(pidl, buf.as_mut_ptr()) };
    // SAFETY: pidl 由 shell 分配，必须用同一个分配器释放；且只释放这一次。
    unsafe { CoTaskMemFree(pidl) };
    if ok == 0 {
        return None;
    }
    let path = wide_to_string(&buf);
    (!path.is_empty()).then_some(path)
}

/// 选一个文件。取消返回 `None`。
pub fn pick_file(owner: isize) -> Option<String> {
    let _sta = StaGuard::enter();
    let mut buf = [0u16; PATH_BUF];
    let mut ofn = OpenFileNameW {
        l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
        hwnd_owner: owner,
        h_instance: 0,
        lpstr_filter: ptr::null(),
        lpstr_custom_filter: ptr::null_mut(),
        n_max_cust_filter: 0,
        n_filter_index: 0,
        lpstr_file: buf.as_mut_ptr(),
        n_max_file: buf.len() as u32,
        lpstr_file_title: ptr::null_mut(),
        n_max_file_title: 0,
        lpstr_initial_dir: ptr::null(),
        lpstr_title: ptr::null(),
        // 必须存在、不许改当前目录：选完就改工作目录会让日志/配置的相对路径漂掉。
        flags: OFN_FILE_MUST_EXIST | OFN_PATH_MUST_EXIST | OFN_NO_CHANGE_DIR | OFN_EXPLORER,
        n_file_offset: 0,
        n_file_extension: 0,
        lpstr_def_ext: ptr::null(),
        l_cust_data: 0,
        lpfn_hook: ptr::null(),
        lp_template_name: ptr::null(),
        pv_reserved: ptr::null_mut(),
        dw_reserved: 0,
        flags_ex: 0,
    };
    // SAFETY: ofn 的字段布局与 `OPENFILENAMEW` 一致，l_struct_size 由 size_of 给出；
    // lpstr_file 指向本次调用期间一直有效的缓冲，n_max_file 是它的容量。
    let ok = unsafe { GetOpenFileNameW(&mut ofn) };
    if ok == 0 {
        return None; // 取消，或对话框出错（两者对调用方一样：什么都没选）
    }
    let path = wide_to_string(&buf);
    (!path.is_empty()).then_some(path)
}

/// 选一个保存位置（可以是尚不存在的文件）。取消返回 `None`。
///
/// `default_name` 是预填的文件名；没写扩展名时由系统补 `default_ext`。覆盖已有文件前
/// 系统会自己弹确认框（`OFN_OVERWRITEPROMPT`），这里不再做第二套判断。
pub fn pick_save_file(owner: isize, default_name: &str, default_ext: &str) -> Option<String> {
    let _sta = StaGuard::enter();
    let mut buf = [0u16; PATH_BUF];
    let name: Vec<u16> = default_name
        .encode_utf16()
        .take(PATH_BUF - 1)
        .collect();
    buf[..name.len()].copy_from_slice(&name);
    // `lpstr_def_ext` 在本次调用期间必须有效（系统只读它，不保留指针）。
    let ext: Vec<u16> = default_ext
        .trim_start_matches('.')
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut ofn = OpenFileNameW {
        l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
        hwnd_owner: owner,
        h_instance: 0,
        lpstr_filter: ptr::null(),
        lpstr_custom_filter: ptr::null_mut(),
        n_max_cust_filter: 0,
        n_filter_index: 0,
        lpstr_file: buf.as_mut_ptr(),
        n_max_file: buf.len() as u32,
        lpstr_file_title: ptr::null_mut(),
        n_max_file_title: 0,
        lpstr_initial_dir: ptr::null(),
        lpstr_title: ptr::null(),
        flags: OFN_OVERWRITEPROMPT
            | OFN_PATH_MUST_EXIST
            | OFN_NO_CHANGE_DIR
            | OFN_EXPLORER
            | OFN_HIDEREADONLY,
        n_file_offset: 0,
        n_file_extension: 0,
        lpstr_def_ext: ext.as_ptr(),
        l_cust_data: 0,
        lpfn_hook: ptr::null(),
        lp_template_name: ptr::null(),
        pv_reserved: ptr::null_mut(),
        dw_reserved: 0,
        flags_ex: 0,
    };
    // SAFETY: 与 `pick_file` 同一结构布局；lpstr_file 指向本次调用期间有效的可写缓冲，
    // lpstr_def_ext 指向本次调用期间有效的 NUL 结尾宽字符串。
    let ok = unsafe { GetSaveFileNameW(&mut ofn) };
    if ok == 0 {
        return None; // 取消，或对话框出错（两者对调用方一样：什么都没选）
    }
    let path = wide_to_string(&buf);
    (!path.is_empty()).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_to_string_stops_at_nul() {
        let buf: Vec<u16> = "C:\\temp".encode_utf16().chain([0]).chain("junk".encode_utf16()).collect();
        assert_eq!(wide_to_string(&buf), "C:\\temp");
    }

    #[test]
    fn wide_to_string_handles_no_nul() {
        let buf: Vec<u16> = "abc".encode_utf16().collect();
        assert_eq!(wide_to_string(&buf), "abc");
    }

    #[test]
    fn open_file_name_struct_layout_matches_win32() {
        // 只钉总大小是不够的：少一个 4 字节字段、总大小只差 8，
        // 而"差 8"正是最容易被当成"对齐补位"糊过去的数字。
        // 所以把**关键字段的偏移**也钉住——偏移错了，系统读到的是别人的字节。
        //
        // 推法（x64，`#[repr(C)]` 与 Win32 的默认对齐都是 8）：
        //   lStructSize 0（DWORD + 4 补位）→ hwndOwner 8 → hInstance 16 →
        //   lpstrFilter 24 → lpstrCustomFilter 32 → nMaxCustFilter 40 →
        //   nFilterIndex 44 → lpstrFile 48 → nMaxFile 56（+4 补位）→
        //   lpstrFileTitle 64 → **nMaxFileTitle 72**（+4 补位）→
        //   lpstrInitialDir 80 → lpstrTitle 88 → Flags 96 →
        //   nFileOffset 100 → nFileExtension 102 → lpstrDefExt 104 →
        //   lCustData 112 → lpfnHook 120 → lpTemplateName 128 → pvReserved 136 →
        //   dwReserved 144 → FlagsEx 148 → 合计 **152**。
        use std::mem::{offset_of, size_of};
        assert_eq!(size_of::<OpenFileNameW>(), 152);
        assert_eq!(offset_of!(OpenFileNameW, lpstr_file), 48);
        assert_eq!(offset_of!(OpenFileNameW, lpstr_file_title), 64);
        assert_eq!(offset_of!(OpenFileNameW, n_max_file_title), 72);
        assert_eq!(offset_of!(OpenFileNameW, lpstr_initial_dir), 80);
        assert_eq!(offset_of!(OpenFileNameW, flags), 96);
        assert_eq!(offset_of!(OpenFileNameW, pv_reserved), 136);
        assert_eq!(offset_of!(OpenFileNameW, flags_ex), 148);
    }
}
