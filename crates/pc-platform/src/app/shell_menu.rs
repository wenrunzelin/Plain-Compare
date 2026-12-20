//! 系统右键菜单：注册 / 注销 / 查状态 / 记住"比较左侧"。
//!
//! ## 注册成什么样（照旧栈 `WinShellMenuReg.pas` 的定稿做法）
//!
//! 在 `HKCU\Software\Classes` 下写三处位置（只动当前用户，免管理员）：
//!
//! ```text
//! *\shell\…                       任意**文件**
//! Directory\shell\…               **文件夹**
//! Directory\Background\shell\…    文件夹空白处（参数是 "%V"）
//!
//! …\PlainCompare.10Left            第一项：三处都写
//!   (默认)/MUIVerb = 设为 Plain Compare 比较左侧
//!   command        = "<exe>" --pair-left "%1"
//!
//! …\PlainCompare.20With            第二项：**按左侧类型只写其中一部分**
//!   左侧是文件   → 只写 `*`                标题 = 与"report.txt"精确比较
//!   左侧是文件夹 → 只写 Directory + 空白处  标题 = 与"src"比较
//!   command        = "<exe>" --pair-with "%1"
//! ```
//!
//! **类型对不上就不该出现**，而静态菜单项没法在右键那一刻判断类型——
//! 但注册表挂点本身是按类型分的（`*` 只匹配文件，`Directory` 只匹配文件夹），
//! 所以"只挂该挂的那几处"正好等价于"右键类型不对时不出现"。见 [`with_slots`]。
//!
//! 文案也跟着类型分：文件比的是内容（「精确比较」），文件夹没有"精确"一说（「比较」）。
//!
//! ## 为什么是两项、不是三项
//!
//! "选中两个 → 使用 Plain Compare 比较"这一项，**静态注册表项做不到**
//! （`MultiSelectModel` 只决定多选时怎么调用，不影响"列出哪几项"；
//! 旧栈实测单选/双选/多选时几项全都显示）。要做到"按选中个数显隐"只能上
//! shell 扩展 DLL（`IContextMenu`），而旧栈实测那条路会崩资源管理器（TD-035），已废弃。
//! 所以这里沿用旧栈定稿：**两段式**（设为左侧 → 与左侧比较）。
//!
//! ## 三条踩过的坑
//!
//! 1. `RegCreateKeyExW` 的 `sam` 给 `KEY_READ`（`0x20019`）**建不了子键**，
//!    整条注册必然失败、界面只说"操作失败"。要 `KEY_ALL_ACCESS`。
//! 2. 注销不能"把值写成空串"，那会把键留着。整棵删（`RegDeleteTreeW`）。
//! 3. 菜单文字里带文件名的那一项，**注册表里存的是那一刻算好的字符串**——
//!    所以每次改左侧都要重写一次（[`set_left`] 里做），否则标题永远停在上一个名字。

use std::ffi::c_void;
use std::path::Path;

/// 两个菜单项的键名。带 `10` / `20` 前缀：资源管理器按名字排，两项自然挨在一起。
const KEY_LEFT: &str = "PlainCompare.10Left";
const KEY_WITH: &str = "PlainCompare.20With";

/// 状态存放位置（不是菜单项）：指到哪个 exe、左侧是哪个路径。
const REG_ROOT: &str = "Software\\PlainCompare";
const V_EXE: &str = "ExePath";
const V_LEFT: &str = "LeftPath";

/// `HKEY_CURRENT_USER` 的句柄值（Win32 里是固定常量，不是取来的）。
const HKEY_CURRENT_USER: usize = 0x8000_0001;

const ERROR_SUCCESS: i32 = 0;
/// `ERROR_FILE_NOT_FOUND`：本来就没有这个键，注销时不算失败。
const ERROR_FILE_NOT_FOUND: i32 = 2;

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
    fn RegDeleteTreeW(hkey: usize, sub_key: *const u16) -> i32;
    fn RegCloseKey(hkey: usize) -> i32;
}

/// 三处注册位置：`(shell 父键, 该位置递进来的路径参数)`。
///
/// 空白处（`Directory\Background`）传的是 `%V`（当前文件夹），
/// 前两处传 `%1`（被右键的那个对象）。参数写错的表现是"菜单项在、点了没反应"。
fn slots() -> [(&'static str, &'static str); 3] {
    [
        ("Software\\Classes\\*\\shell", "%1"),
        ("Software\\Classes\\Directory\\shell", "%1"),
        ("Software\\Classes\\Directory\\Background\\shell", "%V"),
    ]
}

/// 「与左侧比较」该挂在哪几处 —— **由左侧的类型决定**。
///
/// 这是"类型对不上就不该出现"的实现方式：静态菜单项没法在右键那一刻判断类型，
/// 但**注册表挂点本身是按类型分的**（`*` = 文件，`Directory` = 文件夹），
/// 于是"左侧是文件就只挂文件那一处"正好等价于"右键文件夹时不出现"。
///
/// 三处里第 0 处是文件，第 1、2 处是文件夹（`Directory` 与文件夹空白处）。
fn with_slots(is_dir: bool) -> &'static [(&'static str, &'static str)] {
    const ALL: [(&str, &str); 3] = [
        ("Software\\Classes\\*\\shell", "%1"),
        ("Software\\Classes\\Directory\\shell", "%1"),
        ("Software\\Classes\\Directory\\Background\\shell", "%V"),
    ];
    if is_dir {
        &ALL[1..]
    } else {
        &ALL[..1]
    }
}

/// 四项菜单文案（由界面按当前语言取好传进来）。
///
/// 收成一个结构体而不是四个 `&str`：四处文案必须成套（少传一个就写错一项），
/// 参数表越长越容易在调用处对错位置。
pub struct ShellMenuText {
    /// 「设为 Plain Compare 比较左侧」
    pub left: String,
    /// 第二项的前半段（`与"`）
    pub with_prefix: String,
    /// 左侧是文件时的后半段（`"精确比较`）
    pub with_file_suffix: String,
    /// 左侧是文件夹时的后半段（`"比较`）
    pub with_dir_suffix: String,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 写一个 `REG_SZ` 值（`name` 为空串 = 写默认值）。
fn set_sz(root: usize, name: &str, value: &str) -> Result<(), String> {
    let name_w = wide(name);
    let value_w = wide(value);
    let rc = unsafe {
        RegSetValueExW(
            root,
            name_w.as_ptr(),
            0,
            1, // REG_SZ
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

/// 打开（必要时创建）一个子键，返回句柄。
fn create_key(path: &str) -> Result<usize, String> {
    let path_w = wide(path);
    let mut key: usize = 0;
    let mut disp: u32 = 0;
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            path_w.as_ptr(),
            0,
            std::ptr::null(),
            0,
            // KEY_ALL_ACCESS。给 `0x20019`（只有 KEY_READ）时创建**子键**
            // （`...\command`）会被拒，整条注册直接失败——表现是界面说"操作失败"，
            // 注册表里什么都没有（实测）。
            0x000F003F,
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

/// 读一个子键里的默认值（`REG_SZ`）。不存在/读不了返回 `None`。
fn read_value(key_path: &str, name: &str) -> Option<String> {
    let path_w = wide(key_path);
    let mut key: usize = 0;
    // 只读打开：用 `RegCreateKeyExW` 会**顺手把键建出来**，查状态不该改注册表。
    let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path_w.as_ptr(), 0, 0x20019, &mut key) };
    if rc != ERROR_SUCCESS {
        return None;
    }
    let name_w = wide(name);
    let mut ty: u32 = 0;
    let mut buf = vec![0u8; 4096];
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
    if rc != ERROR_SUCCESS {
        return None;
    }
    let units: Vec<u16> = buf[..cb as usize]
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|u| *u != 0)
        .collect();
    String::from_utf16(&units).ok()
}

/// 读一个键的**默认值**（菜单标题都写在那里）。
fn read_sz(key_path: &str) -> Option<String> {
    read_value(key_path, "")
}

/// 整棵删一个键（连同子键与值）。本来就没有也算成功。
fn delete_tree(path: &str) -> Result<(), String> {
    let w = wide(path);
    let rc = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, w.as_ptr()) };
    if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("RegDeleteTreeW({path}) = {rc}"))
    }
}

/// 写一个菜单项：默认值/MUIVerb + Icon + command。
///
/// `caption` 放进默认值**和** `MUIVerb` 两处：只写默认值时 Win11 的紧凑菜单不显示中文，
/// 只写 `MUIVerb` 时老系统（以及部分第三方文件管理器）退回显示键名。
fn write_verb(shell_base: &str, key: &str, caption: &str, exe: &Path, args: &str) -> Result<(), String> {
    let base = format!("{shell_base}\\{key}");
    let handle = create_key(&base)?;
    let r1 = set_sz(handle, "", caption);
    let r2 = set_sz(handle, "MUIVerb", caption);
    let r3 = set_sz(handle, "Icon", &exe.display().to_string());
    unsafe { RegCloseKey(handle) };
    r1?;
    r2?;
    r3?;

    let command = format!("{base}\\command");
    let ck = create_key(&command)?;
    let line = format!("\"{}\" {args}", exe.display());
    let r4 = set_sz(ck, "", &line);
    unsafe { RegCloseKey(ck) };
    r4
}

/// 取路径的最后一段（名字），取不到就整条路径。
fn leaf_name(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    Path::new(trimmed)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| trimmed.to_string())
}

/// 把模板里的 [`NAME_SLOT`] 换成左侧名字。
fn with_caption(prefix: &str, suffix: &str, left: &str) -> String {
    format!("{prefix}{}{suffix}", leaf_name(left))
}

/// 注册：写"设为左侧"三处 + 记下 exe 路径，并按当前左侧刷新「与 X 比较」。
///
/// 文案四项成套传进来（[`ShellMenuText`]）：菜单文字由界面按语言取，
/// 这一层只负责拼标题（`pc-platform` 不许出现中文字面量，护栏 G-6）。
pub fn register(exe: &Path, text: &ShellMenuText) -> Result<(), String> {
    // 先清干净再写：换目录注册（debug → release）、早期版本的键名残留，
    // 不清都会和新的叠成两份菜单。
    for (shell_base, _) in slots() {
        delete_tree(&format!("{shell_base}\\{KEY_LEFT}"))?;
        delete_tree(&format!("{shell_base}\\{KEY_WITH}"))?;
    }

    for (shell_base, arg) in slots() {
        write_verb(shell_base, KEY_LEFT, &text.left, exe, &format!("--pair-left \"{arg}\""))?;
    }

    let root = create_key(REG_ROOT)?;
    let r1 = set_sz(root, V_EXE, &exe.display().to_string());
    unsafe { RegCloseKey(root) };
    r1?;

    // 注册时按**当前记住的左侧**决定要不要那一项：不写这一步，
    // 用户先设过左侧再重新注册，第二项会消失。
    refresh_with(exe, text)
}

/// 记住"比较左侧"，并立刻重写「与 X 比较」那一项（标题里带新名字）。
///
/// 点这一项时主程序**不开窗口**（`--pair-left` 静默处理）：右键菜单只是"选边"，
/// 弹一个窗口出来等于打断用户。
pub fn set_left(exe: &Path, path: &str, text: &ShellMenuText) -> Result<(), String> {
    let root = create_key(REG_ROOT)?;
    let r = set_sz(root, V_LEFT, path);
    unsafe { RegCloseKey(root) };
    r?;
    refresh_with(exe, text)
}

/// 清掉记住的左侧，并删掉「与 X 比较」那一项（不留点了必然失败的死项）。
pub fn clear_left() -> Result<(), String> {
    let root = create_key(REG_ROOT)?;
    let r = set_sz(root, V_LEFT, "");
    unsafe { RegCloseKey(root) };
    r?;
    for (shell_base, _) in slots() {
        delete_tree(&format!("{shell_base}\\{KEY_WITH}"))?;
    }
    Ok(())
}

/// 现在记住的左侧路径（空串/没有都返回 `None`）。
pub fn left_path() -> Option<String> {
    read_value(REG_ROOT, V_LEFT).filter(|s| !s.is_empty())
}

/// 按"记住的左侧"重写「与 X 比较」：**类型决定挂在哪几处，也决定用哪个后缀**。
///
/// - 左侧是文件 → 只挂 `*` 那一处（右键文件夹时不会出现），后缀「精确比较」；
/// - 左侧是文件夹 → 只挂 `Directory` 与文件夹空白处（右键文件时不会出现），后缀「比较」。
///
/// 左侧不存在就顺手清掉记录（不留点了必然失败的死项）。
fn refresh_with(exe: &Path, text: &ShellMenuText) -> Result<(), String> {
    // **没注册就什么都不写**：`set_left` 会调到这里，用户只是选了左侧，
    // 不该因此凭空长出一项"与 X 比较"（那会是一条两头都不完整的菜单：
    // 有"与它比"，却没有"设为左侧"，点错了还没处改）。
    if read_value(REG_ROOT, V_EXE).is_none() {
        return Ok(());
    }
    for (shell_base, _) in slots() {
        delete_tree(&format!("{shell_base}\\{KEY_WITH}"))?;
    }

    let Some(left) = left_path() else {
        return Ok(());
    };
    let left_obj = Path::new(&left);
    if !left_obj.exists() {
        // 左侧被删/改名了：记录留着只会让菜单项点了没结果。
        let root = create_key(REG_ROOT)?;
        let r = set_sz(root, V_LEFT, "");
        unsafe { RegCloseKey(root) };
        return r;
    }

    let is_dir = left_obj.is_dir();
    let suffix = if is_dir {
        &text.with_dir_suffix
    } else {
        &text.with_file_suffix
    };
    let caption = with_caption(&text.with_prefix, suffix, &left);
    for &(shell_base, arg) in with_slots(is_dir) {
        write_verb(shell_base, KEY_WITH, &caption, exe, &format!("--pair-with \"{arg}\""))?;
    }
    Ok(())
}

/// 注销：三处两个键 + 状态整棵删。
///
/// 状态那棵（`Software\PlainCompare`）也要删：它记着"上次的左侧"，
/// 留着会让用户重装后突然冒出一个指向旧路径的「与 X 比较」。
pub fn unregister() -> Result<(), String> {
    for (shell_base, _) in slots() {
        delete_tree(&format!("{shell_base}\\{KEY_LEFT}"))?;
        delete_tree(&format!("{shell_base}\\{KEY_WITH}"))?;
    }
    delete_tree(REG_ROOT)
}

/// 现在注册的是不是**这个** exe。
///
/// 只查"有没有这个键"不够：用户把程序从 D 盘挪到 E 盘之后，键还在、指向的却是旧路径——
/// 界面必须说"没注册"，否则用户勾了菜单点了没反应。
pub fn is_registered(exe: &Path) -> bool {
    let want = exe.display().to_string();
    match read_value(REG_ROOT, V_EXE) {
        Some(got) if got.eq_ignore_ascii_case(&want) => {
            // 状态记着我，但菜单项被人手工删了：仍算"没注册"。
            read_sz(&format!(
                "Software\\Classes\\*\\shell\\{KEY_LEFT}\\command"
            ))
            .map(|cmd| cmd.to_lowercase().contains(&want.to_lowercase()))
            .unwrap_or(false)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_keys_sort_adjacent() {
        // 资源管理器按键名排序：两个键必须以同一前缀开头，中间只差序号，
        // 否则「设为左侧」和「与 X 比较」会被别的软件插到中间。
        assert!(KEY_LEFT.starts_with("PlainCompare."));
        assert!(KEY_WITH.starts_with("PlainCompare."));
        assert!(KEY_LEFT < KEY_WITH);
    }

    #[test]
    fn three_slots_use_the_right_argument() {
        let s = slots();
        assert_eq!(s.len(), 3);
        // 空白处的参数是当前文件夹 `%V`，前两处是被右键的对象 `%1`。
        assert_eq!(s[2].1, "%V");
        assert_eq!(s[0].1, "%1");
        assert_eq!(s[1].1, "%1");
    }

    #[test]
    fn with_slots_follow_the_type() {
        // 左侧是**文件** → 只挂 `*` 那一处，右键文件夹时就不会出现这一项。
        let file = with_slots(false);
        assert_eq!(file.len(), 1, "文件只该挂一处");
        assert!(file[0].0.contains('*'), "实际：{}", file[0].0);

        // 左侧是**文件夹** → 只挂两个文件夹位置，右键文件时就不会出现。
        let dir = with_slots(true);
        assert_eq!(dir.len(), 2, "文件夹该挂两处（本目录 + 空白处）");
        assert!(
            dir.iter().all(|s| s.0.contains("Directory")),
            "实际：{dir:?}"
        );
    }

    #[test]
    fn caption_takes_the_leaf_name() {
        assert_eq!(
            with_caption("With \"", "\"", "D:\\data\\report.txt"),
            "With \"report.txt\""
        );
        // 末尾带反斜杠的目录也要取到目录名，而不是空串。
        assert_eq!(
            with_caption("With \"", "\"", "D:\\data\\src\\"),
            "With \"src\""
        );
    }

    #[test]
    fn caption_is_prefix_plus_name_plus_suffix() {
        // 前后缀都空时标题就是名字本身：英文那种只有前缀的语言也只要传空后缀。
        assert_eq!(with_caption("", "", "D:\\a"), "a");
    }
}
