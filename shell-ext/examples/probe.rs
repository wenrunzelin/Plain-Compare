//! 右键菜单探针：走 Shell 自己的 `GetUIObjectOf(IContextMenu)` + `QueryContextMenu`，
//! 与资源管理器经典菜单同一条加载路径，零坐标、不猜菜单项位置。
//!
//! 用法：`probe.exe [--check] [--invoke <标题子串>] <路径> [路径...]`
//! - `--check`：断言菜单里出现 Plain Compare 的命令且都有前导图标位图，退出码非 0 即失败。
//! - `--invoke`：枚举完菜单后**真调用**标题含该子串的那一项（`IContextMenu::InvokeCommand`），
//!   用来端到端验证「点菜单 → ShellExecuteW → 主程序写注册表」这条链，不需点坐标。
//!   例：`probe.exe --invoke "设为 Plain Compare 比较左侧" D:\a.txt`
//!
//! 路径必须是绝对路径（`SHParseDisplayName` 不认相对路径）。

use windows::core::{PCSTR, HSTRING};
use windows::Win32::System::Com::{
    CoInitializeEx, IDataObject, COINIT_APARTMENTTHREADED, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL,
};
use windows::Win32::System::Ole::{ReleaseStgMedium, CF_HDROP};
use windows::Win32::UI::Shell::{
    CMINVOKECOMMANDINFO, DragQueryFileW, HDROP, IContextMenu, IShellFolder, SHBindToParent,
    SHParseDisplayName,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyMenu, GetMenuItemCount, GetMenuItemInfoW, HMENU, MENUITEMINFOW,
    MIIM_BITMAP, MIIM_ID, MIIM_STRING,
};

/// Git Bash 会把反斜杠参数转成 `/`，SHParseDisplayName 不认正斜杠路径。
fn normalize(s: &str) -> String {
    s.replace('/', "\\")
}

/// 只认我们自己的三条动态命令标题，别把 Beyond Compare 的「选择左边文件进行比较」算进来。
fn is_ours(text: &str) -> bool {
    text.contains("Plain Compare")
        || text.contains("比较选中的两个")
        || text.starts_with("与\"")
}

unsafe fn menu_item(hmenu: HMENU, i: u32) -> (String, u32, usize) {
    let mut mii: MENUITEMINFOW = std::mem::zeroed();
    mii.cbSize = std::mem::size_of::<MENUITEMINFOW>() as u32;
    mii.fMask = MIIM_ID | MIIM_STRING | MIIM_BITMAP;
    let mut buf = vec![0u16; 1024];
    mii.dwTypeData = windows::core::PWSTR(buf.as_mut_ptr());
    mii.cch = buf.len() as u32;
    let ok = GetMenuItemInfoW(hmenu, i, true, &mut mii).is_ok();
    if !ok {
        return (String::new(), 0, 0);
    }
    let n = mii.cch as usize;
    let text = String::from_utf16_lossy(&buf[..n.min(buf.len())]);
    (text, mii.wID, mii.hbmpItem.0 as usize)
}

fn main() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let mut args: Vec<String> = std::env::args().skip(1).collect();
        let mut check = false;
        let mut dump = false;
        let mut invoke: Option<String> = None;
        loop {
            match args.first().map(|s| s.as_str()) {
                Some("--check") => {
                    check = true;
                    args.remove(0);
                }
                Some("--dump") => {
                    dump = true;
                    args.remove(0);
                }
                Some("--invoke") => {
                    args.remove(0);
                    let Some(sub) = args.first().cloned() else {
                        eprintln!("usage: probe.exe [--check] [--dump] [--invoke <标题子串>] <path> [path...]");
                        std::process::exit(2);
                    };
                    args.remove(0);
                    invoke = Some(sub);
                }
                _ => break,
            }
        }
        if args.is_empty() {
            eprintln!("usage: probe.exe [--check] [--dump] [--invoke <标题子串>] <path> [path...]");
            std::process::exit(2);
        }
        let mut pidls = Vec::new();
        for a in &args {
            let mut pidl = std::ptr::null_mut();
            match SHParseDisplayName(&HSTRING::from(normalize(a).as_str()), None, &mut pidl, 0, None)
            {
                Ok(()) => pidls.push(pidl as *const _),
                Err(e) => {
                    eprintln!("SHParseDisplayName failed {a}: {e:?}");
                    std::process::exit(2);
                }
            }
        }
        let mut child = std::ptr::null_mut();
        let psf: windows::core::Result<IShellFolder> =
            SHBindToParent(*pidls.first().unwrap() as *const _, Some(&mut child));
        let Ok(psf) = psf else {
            eprintln!("SHBindToParent failed: {psf:?}");
            std::process::exit(2);
        };
        // 多选时把全部相对 PIDL 一起交给 GetUIObjectOf，DefCtxMenu 才会把整份选择
        // 通过 IDataObject 传给我们的 IShellExtInit::Initialize。
        let children: Vec<*const _> = pidls
            .iter()
            .map(|p| {
                let mut c = std::ptr::null_mut();
                let _: windows::core::Result<IShellFolder> =
                    SHBindToParent(*p as *const _, Some(&mut c));
                c as *const _
            })
            .collect();
        if dump {
            let data: windows::core::Result<IDataObject> =
                psf.GetUIObjectOf(windows::Win32::Foundation::HWND::default(), &children, None);
            match &data {
                Ok(data) => {
                    let fmt = FORMATETC {
                        cfFormat: CF_HDROP.0,
                        ptd: std::ptr::null_mut(),
                        dwAspect: DVASPECT_CONTENT.0,
                        lindex: -1,
                        tymed: TYMED_HGLOBAL.0 as u32,
                    };
                    match data.GetData(&fmt) {
                        Ok(mut medium) => {
                            let hdrop = HDROP(medium.u.hGlobal.0);
                            let total = DragQueryFileW(hdrop, 0xffff_ffff, None);
                            println!("CF_HDROP count={total}");
                            for i in 0..total {
                                let mut buf = vec![0u16; 1024];
                                let n = DragQueryFileW(hdrop, i, Some(&mut buf)) as usize;
                                let p = String::from_utf16_lossy(&buf[..n.min(buf.len())]);
                                println!("  [{i}] {p:?}");
                            }
                            ReleaseStgMedium(&mut medium);
                        }
                        Err(e) => println!("CF_HDROP GetData failed: {e:?}"),
                    }
                }
                Err(e) => println!("IDataObject failed: {e:?}"),
            }
        }
        let cm: windows::core::Result<IContextMenu> = psf.GetUIObjectOf(
            windows::Win32::Foundation::HWND::default(),
            &children,
            None,
        );
        let Ok(cm) = cm else {
            eprintln!("GetUIObjectOf failed: {cm:?}");
            std::process::exit(2);
        };
        let hmenu = CreatePopupMenu().unwrap();
        let hr = cm.QueryContextMenu(hmenu, 0, 1, 0x7fff, 0);
        println!("QueryContextMenu hr={hr:?} count={:?}", GetMenuItemCount(Some(hmenu)));
        let mut found = Vec::new();
        let mut invoke_id: Option<u32> = None;
        let count = GetMenuItemCount(Some(hmenu));
        for i in 0..count {
            let (text, id, bitmap) = menu_item(hmenu, i as u32);
            let marker = if is_ours(&text) { " <==" } else { "" };
            println!("{i:3}: id={id:<6} icon={bitmap:<12} text={text:?}{marker}");
            if !marker.is_empty() {
                found.push((text.clone(), bitmap));
            }
            if invoke.as_deref().is_some_and(|sub| text.contains(sub)) && !marker.is_empty() {
                invoke_id = Some(id);
            }
        }
        if check {
            println!("plain-compare items: {}", found.len());
            for (t, b) in &found {
                println!("  icon={b} text={t:?}");
            }
            if found.is_empty() {
                eprintln!("FAIL: no Plain Compare command in the real context menu");
                std::process::exit(1);
            }
            if found.iter().any(|(_, b)| *b == 0) {
                eprintln!("FAIL: menu item has no leading bitmap");
                std::process::exit(1);
            }
            println!("PASS");
        }
        // 真调用：把菜单项 ID 当 IS_INTRESOURCE 塞进 lpVerb，由 DefCtxMenu 转发给扩展，
        // 与用户点菜单走的是同一个 InvokeCommand 入口。
        if let Some(sub) = &invoke {
            let Some(id) = invoke_id else {
                eprintln!("FAIL: no Plain Compare menu item matching {sub:?}");
                std::process::exit(1);
            };
            let mut ci: CMINVOKECOMMANDINFO = std::mem::zeroed();
            ci.cbSize = std::mem::size_of::<CMINVOKECOMMANDINFO>() as u32;
            // QueryContextMenu 用 idCmdFirst=1，InvokeCommand 的低字是
            // 「菜单项 wID - idCmdFirst」的相对偏移，不是 wID 本身。
            let verb = id - 1;
            ci.lpVerb = PCSTR(verb as usize as *const u8);
            let r = cm.InvokeCommand(&ci);
            println!("InvokeCommand(verb={verb}, wID={id}, {sub:?}) -> {r:?}");
            if r.is_err() {
                eprintln!("FAIL: InvokeCommand returned an error");
                std::process::exit(1);
            }
        }
        let _ = DestroyMenu(hmenu);
    }
}
