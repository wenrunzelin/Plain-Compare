//! 系统右键菜单（每用户，HKCU）：注册 / 注销 / 状态 / 左侧记录 / 文案同步。
//!
//! 菜单本体在独立 crate `shell-ext/`（`plaincompare_shellext.dll`），一个 DLL 里装
//! 两套 COM 实现，按当前系统只挂其中一套，所以菜单不会重复：
//! - **Windows 10**（build < 22000）：`IShellExtInit` + `IContextMenu`，一个 CLSID
//!   挂在 `*` 与 `Directory` 的 `shellex\ContextMenuHandlers`，一次 `QueryContextMenu`
//!   平铺三条动态命令。经典菜单只加载静态 verb 与 ContextMenuHandlers，
//!   `ExplorerCommandHandler` 在 Win10 上不会被激活。
//! - **Windows 11**（build >= 22000）：`IExplorerCommand` ×3，三个动词各自一个 CLSID，
//!   挂在 `*` 与 `Directory` 的 `shell\<动词>` 下的 `ExplorerCommandHandler`，
//!   出现在「显示更多选项」/`Shift+F10` 的经典菜单里；不进一级菜单，不需要包身份。
//!
//! 都不挂 `Directory\Background`（文件夹空白处不做菜单）。
//! 提权 Explorer（UAC 关闭 / 以管理员启动）不加载 HKCU 注册的 COM 类：进程已有
//! HKLM 写权限时补一份机器级 CLSID（指向同一 DLL），权限不足静默跳过，绝不请求提权。

use std::ffi::c_void;
use std::path::Path;

/// Win10 经典菜单扩展的 CLSID。
pub const CLSID_CONTEXT_MENU: &str = "{4F0C7A10-3B6E-4C1A-9D2E-8A7B6C5D4E01}";
/// Win11 `IExplorerCommand` 三个动词各自的 CLSID。
pub const CLSID_COMPARE: &str = "{4F0C7A10-3B6E-4C1A-9D2E-8A7B6C5D4E11}";
pub const CLSID_SET_LEFT: &str = "{4F0C7A10-3B6E-4C1A-9D2E-8A7B6C5D4E12}";
pub const CLSID_WITH_LEFT: &str = "{4F0C7A10-3B6E-4C1A-9D2E-8A7B6C5D4E13}";

/// 注册/注销要清干净的 CLSID 全集：当前两套 + 早期版本的 E02/E03。
const ALL_CLSIDS: [&str; 6] = [
    CLSID_CONTEXT_MENU,
    "{4F0C7A10-3B6E-4C1A-9D2E-8A7B6C5D4E02}",
    "{4F0C7A10-3B6E-4C1A-9D2E-8A7B6C5D4E03}",
    CLSID_COMPARE,
    CLSID_SET_LEFT,
    CLSID_WITH_LEFT,
];

const KEY_COMPARE: &str = "PlainCompare.10Compare";
const KEY_LEFT: &str = "PlainCompare.20SetLeft";
const KEY_WITH: &str = "PlainCompare.30WithLeft";

const HANDLER_KEY: &str = "PlainCompare";
/// 旧版静态动词与当前版 `ExplorerCommandHandler` 动词的键名（清理时都要扫）。
const ALL_VERBS: [&str; 5] = [
    "PlainCompare.10Left",
    "PlainCompare.20With",
    KEY_COMPARE,
    KEY_LEFT,
    KEY_WITH,
];

const REG_ROOT: &str = "Software\\PlainCompare";
const SHELL: &str = "Software\\PlainCompare\\Shell";
const LABELS: &str = "Software\\PlainCompare\\Shell\\Labels";

const FILE_HANDLERS: &str = "Software\\Classes\\*\\shellex\\ContextMenuHandlers";
const DIR_HANDLERS: &str = "Software\\Classes\\Directory\\shellex\\ContextMenuHandlers";
/// 右键点在 `.lnk` 上时 Shell 只把「点中那个快捷方式的目标」交给 `*` 挂点（带
/// `CMF_VERBSONLY`）；真实选中项由 `lnkfile` 挂点给出。两处都注册才不会误显示成单目标。
const LNK_HANDLERS: &str = "Software\\Classes\\lnkfile\\shellex\\ContextMenuHandlers";
/// 动词可能挂过的四处：`*`、`Directory`、空白处、`lnkfile`；清理时都扫，Win11 动词只写前两处。
const VERB_BASES: [&str; 4] = [
    "Software\\Classes\\*\\shell",
    "Software\\Classes\\Directory\\shell",
    "Software\\Classes\\Directory\\Background\\shell",
    "Software\\Classes\\lnkfile\\shell",
];

const DLL_FILE: &str = "plaincompare_shellext.dll";
const ICON_FILE: &str = "plaincompare.ico";

const HKEY_CURRENT_USER: usize = 0x8000_0001;
const HKEY_LOCAL_MACHINE: usize = 0x8000_0002;
const ERROR_SUCCESS: i32 = 0;
const ERROR_FILE_NOT_FOUND: i32 = 2;
const SHCNE_ASSOCCHANGED: i32 = 0x0800_0000;

/// Windows 11 起始 build（21H2 第一个正式版）。
const WIN11_FIRST_BUILD: u32 = 22000;

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegCreateKeyExW(
        hkey: usize,
        sub_key: *const u16,
        reserved: u32,
        class: *const u16,
        options: u32,
        sam: u32,
        sa: *const c_void,
        result: *mut usize,
        disposition: *mut u32,
    ) -> i32;
    fn RegOpenKeyExW(
        hkey: usize,
        sub_key: *const u16,
        options: u32,
        sam: u32,
        result: *mut usize,
    ) -> i32;
    fn RegSetValueExW(
        hkey: usize,
        value_name: *const u16,
        reserved: u32,
        ty: u32,
        data: *const u8,
        cb: u32,
    ) -> i32;
    fn RegQueryValueExW(
        hkey: usize,
        value_name: *const u16,
        reserved: *mut u32,
        ty: *mut u32,
        data: *mut u8,
        cb: *mut u32,
    ) -> i32;
    fn RegDeleteValueW(hkey: usize, value_name: *const u16) -> i32;
    fn RegDeleteTreeW(hkey: usize, sub_key: *const u16) -> i32;
    fn RegCloseKey(hkey: usize) -> i32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHChangeNotify(event: i32, flags: u32, item1: *const c_void, item2: *const c_void);
}

/// 不用 `GetVersionExW`：它受 manifest 影响，在未声明 Win10/11 兼容性的程序里会说谎。
/// `RtlGetVersion` 给真实 build。
#[repr(C)]
struct OsVersionInfoW {
    size: u32,
    major: u32,
    minor: u32,
    build: u32,
    platform: u32,
    csd: [u16; 128],
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn RtlGetVersion(info: *mut OsVersionInfoW) -> i32;
}

pub fn windows_build() -> u32 {
    let mut info: OsVersionInfoW = unsafe { std::mem::zeroed() };
    info.size = std::mem::size_of::<OsVersionInfoW>() as u32;
    if unsafe { RtlGetVersion(&mut info) } != 0 {
        return 0;
    }
    info.build
}

/// 原生 CPU 架构（WOW64 下也返回宿主架构，x64 程序跑在 ARM64 上会得到 "arm64"）。
#[repr(C)]
struct SystemInfo {
    arch: u16,
    reserved: u16,
    page_size: u32,
    min_addr: usize,
    max_addr: usize,
    mask: usize,
    processors: u32,
    processor_type: u32,
    granularity: u32,
    level: u16,
    revision: u16,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetNativeSystemInfo(info: *mut SystemInfo);
}

pub fn host_arch() -> &'static str {
    let mut info: SystemInfo = unsafe { std::mem::zeroed() };
    unsafe { GetNativeSystemInfo(&mut info) };
    match info.arch {
        12 => "arm64",
        9 => "x64",
        0 => "x86",
        _ => "other",
    }
}

/// 按系统版本选的注册策略；安装器也能用 `--shell-strategy` 显式指定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuStrategy {
    /// Windows 10：`IContextMenu` + `shellex\ContextMenuHandlers`。
    ClassicContextMenu,
    /// Windows 11：`IExplorerCommand` ×3 + `ExplorerCommandHandler`。
    ExplorerCommandVerb,
}

impl MenuStrategy {
    pub fn name(self) -> &'static str {
        match self {
            Self::ClassicContextMenu => "win10",
            Self::ExplorerCommandVerb => "win11",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "win10" | "classic" => Some(Self::ClassicContextMenu),
            "win11" | "explorer-command" => Some(Self::ExplorerCommandVerb),
            "auto" => Some(detect_strategy()),
            _ => None,
        }
    }

    fn clsids(self) -> &'static [&'static str] {
        match self {
            Self::ClassicContextMenu => &[CLSID_CONTEXT_MENU],
            Self::ExplorerCommandVerb => &[CLSID_COMPARE, CLSID_SET_LEFT, CLSID_WITH_LEFT],
        }
    }
}

/// 纯函数，便于判据覆盖分界：22000 之前是 Win10，之后是 Win11。
pub fn strategy_for_build(build: u32) -> MenuStrategy {
    if build >= WIN11_FIRST_BUILD {
        MenuStrategy::ExplorerCommandVerb
    } else {
        MenuStrategy::ClassicContextMenu
    }
}

pub fn detect_strategy() -> MenuStrategy {
    strategy_for_build(windows_build())
}

/// 菜单文案（应用按当前语言取好传进来；DLL 读注册表里的同一份）。
pub struct ShellMenuText {
    pub set_left: String,
    pub with_prefix: String,
    pub with_file_text_suffix: String,
    pub with_file_exact_suffix: String,
    pub with_dir_suffix: String,
    pub compare_files_text: String,
    pub compare_files_exact: String,
    pub compare_folders: String,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn set_sz(root: usize, name: &str, value: &str) -> Result<(), String> {
    let name_w = wide(name);
    let value_w = wide(value);
    let rc = unsafe {
        RegSetValueExW(
            root,
            name_w.as_ptr(),
            0,
            1,
            value_w.as_ptr() as *const u8,
            (value_w.len() * 2) as u32,
        )
    };
    if rc == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("RegSetValueExW({name}) = {rc}"))
    }
}

fn create_key_at(root: usize, path: &str) -> Result<usize, String> {
    let path_w = wide(path);
    let mut key: usize = 0;
    let mut disp: u32 = 0;
    let rc = unsafe {
        RegCreateKeyExW(
            root,
            path_w.as_ptr(),
            0,
            std::ptr::null(),
            0,
            0x000F_003F,
            std::ptr::null(),
            &mut key,
            &mut disp,
        )
    };
    if rc == ERROR_SUCCESS {
        Ok(key)
    } else {
        Err(format!("RegCreateKeyExW({path}) = {rc}"))
    }
}

fn create_key(path: &str) -> Result<usize, String> {
    create_key_at(HKEY_CURRENT_USER, path)
}

fn write_sz_at(root: usize, path: &str, name: &str, value: &str) -> Result<(), String> {
    let key = create_key_at(root, path)?;
    let r = set_sz(key, name, value);
    unsafe { RegCloseKey(key) };
    r
}

fn write_sz(path: &str, name: &str, value: &str) -> Result<(), String> {
    write_sz_at(HKEY_CURRENT_USER, path, name, value)
}

fn read_value(key_path: &str, name: &str) -> Option<String> {
    let path_w = wide(key_path);
    let mut key: usize = 0;
    let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path_w.as_ptr(), 0, 0x20019, &mut key) };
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

fn read_sz(key_path: &str) -> Option<String> {
    read_value(key_path, "")
}

fn delete_tree_at(root: usize, path: &str) -> Result<(), String> {
    let w = wide(path);
    let rc = unsafe { RegDeleteTreeW(root, w.as_ptr()) };
    if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("RegDeleteTreeW({path}) = {rc}"))
    }
}

fn delete_tree(path: &str) -> Result<(), String> {
    delete_tree_at(HKEY_CURRENT_USER, path)
}

fn delete_value(key_path: &str, name: &str) -> Result<(), String> {
    let path_w = wide(key_path);
    let mut key: usize = 0;
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            path_w.as_ptr(),
            0,
            0x000F_003F,
            &mut key,
        )
    };
    if rc != ERROR_SUCCESS {
        return Ok(());
    }
    let name_w = wide(name);
    let rc = unsafe { RegDeleteValueW(key, name_w.as_ptr()) };
    unsafe { RegCloseKey(key) };
    if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("RegDeleteValueW({key_path}\\{name}) = {rc}"))
    }
}

fn notify_shell() {
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, 0, std::ptr::null(), std::ptr::null());
    }
}

fn verbs() -> [(&'static str, &'static str); 3] {
    [
        (KEY_COMPARE, CLSID_COMPARE),
        (KEY_LEFT, CLSID_SET_LEFT),
        (KEY_WITH, CLSID_WITH_LEFT),
    ]
}

fn handler_bases() -> [&'static str; 3] {
    [FILE_HANDLERS, DIR_HANDLERS, LNK_HANDLERS]
}

fn exe_dir_of(exe: &Path) -> &Path {
    exe.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn eq_ignore(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// 写菜单文案与运行时元数据（DLL 只读这里）。
fn write_metadata(exe: &Path, text: &ShellMenuText, exts: &str) -> Result<(), String> {
    let dir = exe_dir_of(exe);
    let exe_s = exe.display().to_string();
    let icon = dir.join(ICON_FILE).display().to_string();
    write_sz(SHELL, "ExePath", &exe_s)?;
    write_sz(SHELL, "IconPath", &icon)?;
    write_sz(SHELL, "TextExts", exts)?;
    write_sz(LABELS, "SetLeft", &text.set_left)?;
    write_sz(LABELS, "WithPrefix", &text.with_prefix)?;
    write_sz(LABELS, "WithFileText", &text.with_file_text_suffix)?;
    write_sz(LABELS, "WithFileExact", &text.with_file_exact_suffix)?;
    write_sz(LABELS, "WithDir", &text.with_dir_suffix)?;
    write_sz(LABELS, "CompareFilesText", &text.compare_files_text)?;
    write_sz(LABELS, "CompareFilesExact", &text.compare_files_exact)?;
    write_sz(LABELS, "CompareFolders", &text.compare_folders)?;
    Ok(())
}

/// 两套策略的所有挂点都清干净，幂等。
fn remove_verbs() -> Result<(), String> {
    for base in VERB_BASES {
        for key in ALL_VERBS {
            delete_tree(&format!("{base}\\{key}"))?;
        }
    }
    for base in handler_bases() {
        delete_tree(&format!("{base}\\{HANDLER_KEY}"))?;
    }
    Ok(())
}

fn remove_clsids() -> Result<(), String> {
    for clsid in ALL_CLSIDS {
        delete_tree(&format!("Software\\Classes\\CLSID\\{clsid}"))?;
    }
    Ok(())
}

/// 提权 Explorer 忽略 HKCU 注册的 COM 类，于是菜单一项也不出。进程本身已有
/// HKLM 写权限时补一份机器级 CLSID（挂点仍在 HKCU），权限不足静默跳过：
/// 不请求提权、不弹 UAC，普通按用户安装完全不碰 HKLM。
fn write_clsid_at(root: usize, clsid: &str, dll: &str, desc: &str) -> Result<(), String> {
    let base = format!("Software\\Classes\\CLSID\\{clsid}");
    write_sz_at(root, &base, "", desc)?;
    write_sz_at(root, &format!("{base}\\InprocServer32"), "", dll)?;
    write_sz_at(root, &format!("{base}\\InprocServer32"), "ThreadingModel", "Apartment")
}

fn write_machine_clsids(strategy: MenuStrategy, dll: &str) {
    for clsid in strategy.clsids() {
        let _ = write_clsid_at(
            HKEY_LOCAL_MACHINE,
            clsid,
            dll,
            "PlainCompare Context Menu",
        );
    }
}

fn remove_machine_clsids() {
    for clsid in ALL_CLSIDS {
        let _ = delete_tree_at(
            HKEY_LOCAL_MACHINE,
            &format!("Software\\Classes\\CLSID\\{clsid}"),
        );
    }
}

/// 按策略写一套 CLSID + 挂点。
fn write_strategy(strategy: MenuStrategy, dll: &str, icon: &str) -> Result<(), String> {
    match strategy {
        MenuStrategy::ClassicContextMenu => {
            write_clsid_at(
                HKEY_CURRENT_USER,
                CLSID_CONTEXT_MENU,
                dll,
                "PlainCompare Context Menu",
            )?;
            for h in handler_bases() {
                write_sz(&format!("{h}\\{HANDLER_KEY}"), "", CLSID_CONTEXT_MENU)?;
            }
        }
        MenuStrategy::ExplorerCommandVerb => {
            for (key, clsid) in verbs() {
                write_clsid_at(
                    HKEY_CURRENT_USER,
                    clsid,
                    dll,
                    &format!("PlainCompare {key} Command"),
                )?;
            }
            for base in [VERB_BASES[0], VERB_BASES[1]] {
                for (key, clsid) in verbs() {
                    let path = format!("{base}\\{key}");
                    write_sz(&path, "", "Plain Compare")?;
                    write_sz(&path, "ExplorerCommandHandler", clsid)?;
                    write_sz(&path, "MultiSelectModel", "Player")?;
                    write_sz(&path, "Icon", icon)?;
                }
            }
        }
    }
    Ok(())
}

/// 注册：按策略写 CLSID + 挂点 + 文案/扩展名表/左侧状态。
pub fn register(
    exe: &Path,
    text: &ShellMenuText,
    exts: &str,
    strategy: MenuStrategy,
) -> Result<(), String> {
    let left = left_path().map(|p| {
        let kind = left_kind().unwrap_or_else(|| {
            if Path::new(&p).is_dir() {
                "dir".to_string()
            } else {
                "file".to_string()
            }
        });
        (p, kind)
    });

    remove_verbs()?;
    remove_clsids()?;
    remove_machine_clsids();
    // 旧版状态根键里的两个值（Shell 子键随后会被 write_metadata 重建）。
    let _ = delete_value(REG_ROOT, "ExePath");
    let _ = delete_value(REG_ROOT, "LeftPath");

    let dir = exe_dir_of(exe);
    let dll = dir.join(DLL_FILE).display().to_string();
    let icon = dir.join(ICON_FILE).display().to_string();
    write_strategy(strategy, &dll, &icon)?;
    write_machine_clsids(strategy, &dll);

    write_metadata(exe, text, exts)?;
    if let Some((path, kind)) = left {
        write_sz(SHELL, "LeftPath", &path)?;
        write_sz(SHELL, "LeftKind", &kind)?;
    }
    notify_shell();
    Ok(())
}

/// 只同步会变的元数据（换语言、改文本类型表）：不重写动词与 CLSID。
/// 未注册（便携版）什么都不写。
pub fn sync_metadata(exe: &Path, text: &ShellMenuText, exts: &str) -> Result<(), String> {
    if !is_registered(exe) {
        return Ok(());
    }
    write_metadata(exe, text, exts)
}

/// 记住比较左侧（类型按磁盘现状记；菜单标题由 DLL 现读）。
pub fn set_left(path: &str) -> Result<(), String> {
    let kind = if Path::new(path).is_dir() { "dir" } else { "file" };
    write_sz(SHELL, "LeftPath", path)?;
    write_sz(SHELL, "LeftKind", kind)?;
    let _ = delete_value(REG_ROOT, "LeftPath");
    Ok(())
}

/// 清掉左侧记录。
pub fn clear_left() -> Result<(), String> {
    write_sz(SHELL, "LeftPath", "")?;
    write_sz(SHELL, "LeftKind", "")?;
    let _ = delete_value(REG_ROOT, "LeftPath");
    Ok(())
}

/// 当前记住的左侧路径；兼容升级前旧根键里的值。
pub fn left_path() -> Option<String> {
    read_value(SHELL, "LeftPath")
        .filter(|s| !s.trim().is_empty())
        .or_else(|| read_value(REG_ROOT, "LeftPath").filter(|s| !s.trim().is_empty()))
}

/// 左侧类型："dir" / "file"。
pub fn left_kind() -> Option<String> {
    read_value(SHELL, "LeftKind").filter(|s| !s.is_empty())
}

/// 注销：两套动词、CLSID（含机器级补注册）、状态根键全部删掉，并通知 Shell。
pub fn unregister() -> Result<(), String> {
    remove_verbs()?;
    remove_clsids()?;
    remove_machine_clsids();
    delete_tree(REG_ROOT)?;
    notify_shell();
    Ok(())
}

/// 当前安装路径上的 DLL 是否按**当前系统策略**完整注册。
pub fn is_registered(exe: &Path) -> bool {
    is_registered_with(exe, detect_strategy())
}

pub fn is_registered_with(exe: &Path, strategy: MenuStrategy) -> bool {
    let exe_s = exe.display().to_string();
    let Some(got_exe) = read_value(SHELL, "ExePath") else {
        return false;
    };
    if !eq_ignore(&got_exe, &exe_s) {
        return false;
    }
    let dir = exe_dir_of(exe);
    let dll_path = dir.join(DLL_FILE);
    if !dll_path.is_file() {
        return false;
    }
    let dll = dll_path.display().to_string();
    for clsid in strategy.clsids() {
        let got = read_sz(&format!("Software\\Classes\\CLSID\\{clsid}\\InprocServer32"));
        if !got.is_some_and(|p| eq_ignore(&p, &dll)) {
            return false;
        }
    }
    match strategy {
        MenuStrategy::ClassicContextMenu => handler_bases().iter().all(|base| {
            read_sz(&format!("{base}\\{HANDLER_KEY}"))
                .is_some_and(|v| eq_ignore(&v, CLSID_CONTEXT_MENU))
        }),
        MenuStrategy::ExplorerCommandVerb => [VERB_BASES[0], VERB_BASES[1]]
            .iter()
            .all(|base| {
                verbs().iter().all(|(key, clsid)| {
                    read_value(&format!("{base}\\{key}"), "ExplorerCommandHandler")
                        .is_some_and(|v| eq_ignore(&v, clsid))
                })
            }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strategy_boundary_is_win11_first_build() {
        assert_eq!(strategy_for_build(0), MenuStrategy::ClassicContextMenu);
        assert_eq!(strategy_for_build(19044), MenuStrategy::ClassicContextMenu);
        assert_eq!(strategy_for_build(21999), MenuStrategy::ClassicContextMenu);
        assert_eq!(strategy_for_build(22000), MenuStrategy::ExplorerCommandVerb);
        assert_eq!(strategy_for_build(22631), MenuStrategy::ExplorerCommandVerb);
        assert_eq!(strategy_for_build(26100), MenuStrategy::ExplorerCommandVerb);
    }

    #[test]
    fn strategy_parse_and_name() {
        assert_eq!(MenuStrategy::parse("win10"), Some(MenuStrategy::ClassicContextMenu));
        assert_eq!(MenuStrategy::parse("classic"), Some(MenuStrategy::ClassicContextMenu));
        assert_eq!(MenuStrategy::parse("win11"), Some(MenuStrategy::ExplorerCommandVerb));
        assert_eq!(MenuStrategy::ClassicContextMenu.name(), "win10");
        assert_eq!(MenuStrategy::ExplorerCommandVerb.name(), "win11");
        assert_eq!(MenuStrategy::parse("nonsense"), None);
    }

    #[test]
    fn strategies_use_disjoint_clsid_sets() {
        let classic = MenuStrategy::ClassicContextMenu.clsids();
        let explorer = MenuStrategy::ExplorerCommandVerb.clsids();
        assert_eq!(classic.len(), 1);
        assert_eq!(explorer.len(), 3);
        for c in classic {
            assert!(!explorer.contains(c));
            assert!(ALL_CLSIDS.contains(c));
            assert_eq!(c.len(), 38);
            assert!(c.starts_with('{') && c.ends_with('}'));
        }
        for c in explorer {
            assert!(ALL_CLSIDS.contains(c));
        }
        assert_eq!(ALL_CLSIDS.len(), 6);
    }

    #[test]
    fn verbs_cover_three_commands_in_order() {
        let v = verbs();
        assert_eq!(v[0].0, KEY_COMPARE);
        assert_eq!(v[1].0, KEY_LEFT);
        assert_eq!(v[2].0, KEY_WITH);
        assert_eq!(v[0].1, CLSID_COMPARE);
        assert_eq!(v[2].1, CLSID_WITH_LEFT);
    }

    #[test]
    fn handler_bases_cover_files_folders_and_shortcuts() {
        let b = handler_bases();
        assert_eq!(b.len(), 3);
        assert!(b[0].ends_with("*\\shellex\\ContextMenuHandlers"));
        assert!(b[1].ends_with("Directory\\shellex\\ContextMenuHandlers"));
        assert!(b[2].ends_with("lnkfile\\shellex\\ContextMenuHandlers"));
        assert!(!b.iter().any(|p| p.contains("Background")));
        assert_eq!(HANDLER_KEY, "PlainCompare");
    }

    #[test]
    fn verbs_and_bases_cover_every_hook() {
        for k in ALL_VERBS {
            assert!(k.starts_with("PlainCompare."));
        }
        assert_eq!(VERB_BASES.len(), 4);
        assert!(VERB_BASES.iter().any(|p| p.contains("Background\\shell")));
        assert!(VERB_BASES.iter().any(|p| p.contains("lnkfile\\shell")));
        assert_eq!([VERB_BASES[0], VERB_BASES[1]].len(), 2);
    }

    #[test]
    fn exe_dir_falls_back_to_dot() {
        assert_eq!(exe_dir_of(Path::new("plaincompare.exe")), Path::new("."));
        assert_eq!(
            exe_dir_of(Path::new("C:\\Apps\\PlainCompare\\plaincompare.exe")),
            Path::new("C:\\Apps\\PlainCompare")
        );
    }
}
