//! Win10 经典菜单实现：`IShellExtInit` + `IContextMenu`。
//!
//! 一次 `Initialize` 从 `IDataObject` 拿到整份选中项，`QueryContextMenu` 平铺三条
//! 动态命令，`InvokeCommand` 按菜单项 ID 偏移分派。所有 COM 入口都过 `catch_unwind`，
//! panic 不进 Explorer（release 必须 `panic = "unwind"`）。

use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

use windows::core::implement;
use windows::Win32::Foundation::{
    CLASS_E_NOAGGREGATION, E_FAIL, E_NOTIMPL, E_POINTER, HANDLE,
};
use windows::Win32::Graphics::Gdi::HBITMAP;
use windows::Win32::System::Com::{
    IClassFactory, IClassFactory_Impl, IDataObject, DVASPECT_CONTENT, FORMATETC, STGMEDIUM,
    TYMED_HGLOBAL,
};
use windows::Win32::System::Ole::{ReleaseStgMedium, CF_HDROP};
use windows::Win32::System::Registry::HKEY;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    DragQueryFileW, HDROP, IContextMenu, IContextMenu_Impl, IShellExtInit, IShellExtInit_Impl,
    CMINVOKECOMMANDINFO,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetIconInfo, InsertMenuItemW, LoadImageW, HICON, HMENU, ICONINFO, IMAGE_ICON, LR_LOADFROMFILE,
    MENUITEMINFOW, MIIM_BITMAP, MIIM_ID, MIIM_STRING,
};
use windows_core::{BOOL, GUID, HRESULT, IUnknown, Interface, PCWSTR, PWSTR};

use crate::common::{exe_path, guard, item_from_path, launch, lock, wide, ServerRef};
use crate::{model, registry};

/// 命令顺序：与注册顺序、`InvokeCommand` 的菜单项 ID 偏移一一对应。
const COMMANDS: [model::CommandKind; 3] = [
    model::CommandKind::Compare,
    model::CommandKind::SetLeft,
    model::CommandKind::WithLeft,
];

/// `CMF_DEFAULTONLY`：只问默认动词，此时不要往菜单里加东西。
const CMF_DEFAULTONLY: u32 = 0x0000_0001;
/// `CMF_VERBSONLY`（0x2）：这次是「快捷方式目标」那一份（点中快捷方式时 Shell 会先按目标给一次），
/// 真正的 `.lnk` 选择由 `lnkfile` 挂点那次给出；带此标志时不加菜单。
const CMF_VERBSONLY: u32 = 0x0000_0002;

#[derive(Default)]
struct State {
    items: Vec<model::Item>,
    id_first: u32,
}

/// 当前选中项下应该出现的命令（标题由 `model::title` 现算）。
fn visible_commands(items: &[model::Item], meta: &model::Meta) -> Vec<model::CommandKind> {
    COMMANDS
        .iter()
        .copied()
        .filter(|k| model::visible(*k, items, meta))
        .collect()
}

/// 从 `IDataObject` 的 `CF_HDROP` 读整份选中项。
///
/// 虚拟项没有文件系统路径时跳过；`STGMEDIUM` 用完必须 `ReleaseStgMedium`。
/// 最多读 3 项：所有命令都只在 0/1/2 项时可能显示，超过 2 项只需知道「不是 1/2」。
fn read_selection(data: Option<&IDataObject>) -> Vec<model::Item> {
    let Some(data) = data else {
        return Vec::new();
    };
    let fmt = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    let mut medium: STGMEDIUM = match unsafe { data.GetData(&fmt) } {
        Ok(m) => m,
        Err(_) => return Vec::new(),
    };
    let hdrop = HDROP(unsafe { medium.u.hGlobal }.0);
    let total = unsafe { DragQueryFileW(hdrop, 0xFFFF_FFFF, None) };
    let take = total.min(3);
    let mut out = Vec::new();
    for i in 0..take {
        let mut buf = vec![0u16; 32768];
        let n = unsafe { DragQueryFileW(hdrop, i, Some(&mut buf)) } as usize;
        if n == 0 {
            continue;
        }
        let path = String::from_utf16_lossy(&buf[..n.min(buf.len())]);
        if path.is_empty() {
            continue;
        }
        out.push(item_from_path(path));
    }
    // 超过两项时保证长度至少为 3：即使前面的虚拟项被跳过，也不能被误判成「正好两项」。
    if total > 2 && out.len() < 3 {
        while out.len() < 3 {
            out.push(model::Item {
                path: String::new(),
                is_dir: false,
            });
        }
    }
    unsafe { ReleaseStgMedium(&mut medium) };
    out
}

/// 菜单项前导图标的位图，整个 DLL 生命周期只加载一次（菜单不负责释放 `hbmpItem`）。
static MENU_BITMAP: OnceLock<isize> = OnceLock::new();

fn menu_bitmap(meta: &model::Meta) -> HBITMAP {
    let p = *MENU_BITMAP.get_or_init(|| load_menu_bitmap(meta));
    HBITMAP(p as *mut c_void)
}

fn load_menu_bitmap(meta: &model::Meta) -> isize {
    let path = if meta.icon_path.trim().is_empty() {
        exe_path(meta)
    } else {
        meta.icon_path.clone()
    };
    let w = wide(&path);
    let Ok(icon): Result<HANDLE, _> =
        (unsafe { LoadImageW(None, PCWSTR(w.as_ptr()), IMAGE_ICON, 16, 16, LR_LOADFROMFILE) })
    else {
        return 0;
    };
    let mut info: ICONINFO = unsafe { std::mem::zeroed() };
    if unsafe { GetIconInfo(HICON(icon.0), &mut info) }.is_err() {
        return 0;
    }
    info.hbmColor.0 as isize
}

/// 三条动态命令共用一个 COM 类：一次 `Initialize` 拿选中项，一次 `QueryContextMenu`
/// 平铺所有此刻可见的命令。
#[implement(IShellExtInit, IContextMenu)]
pub struct MenuHandler {
    state: Mutex<State>,
    _server: ServerRef,
}

impl MenuHandler {
    fn new() -> Self {
        Self {
            state: Mutex::new(State::default()),
            _server: ServerRef::new(),
        }
    }
}

impl IShellExtInit_Impl for MenuHandler_Impl {
    fn Initialize(
        &self,
        _pidlfolder: *const ITEMIDLIST,
        pdtobj: windows_core::Ref<'_, IDataObject>,
        _hkeyprogid: HKEY,
    ) -> windows_core::Result<()> {
        guard(|| {
            let items = read_selection(pdtobj.as_ref());
            *lock(&self.state) = State { items, id_first: 0 };
            Ok(())
        })
    }
}

impl MenuHandler_Impl {
    /// 返回插入的菜单项数（= 命令 ID 占用的个数）。
    fn insert_commands(
        &self,
        hmenu: HMENU,
        index_menu: u32,
        id_first: u32,
        id_last: u32,
    ) -> Result<u32, HRESULT> {
        let meta = registry::load_meta();
        let (items, commands) = {
            let st = lock(&self.state);
            (st.items.clone(), visible_commands(&st.items, &meta))
        };
        lock(&self.state).id_first = id_first;
        let bitmap = menu_bitmap(&meta);
        let mut offset = 0u32;
        for kind in commands {
            if id_first + offset > id_last {
                break;
            }
            let text = wide(&model::title(kind, &items, &meta));
            let mut mii: MENUITEMINFOW = unsafe { std::mem::zeroed() };
            mii.cbSize = std::mem::size_of::<MENUITEMINFOW>() as u32;
            mii.fMask = MIIM_ID | MIIM_STRING | MIIM_BITMAP;
            mii.wID = id_first + offset;
            mii.dwTypeData = PWSTR(text.as_ptr() as *mut u16);
            mii.hbmpItem = bitmap;
            unsafe { InsertMenuItemW(hmenu, index_menu + offset, true, &mii) }
                .map_err(|_| E_FAIL)?;
            offset += 1;
        }
        Ok(offset)
    }
}

impl IContextMenu_Impl for MenuHandler_Impl {
    fn QueryContextMenu(
        &self,
        hmenu: HMENU,
        indexmenu: u32,
        idcmdfirst: u32,
        idcmdlast: u32,
        uflags: u32,
    ) -> HRESULT {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // 点中快捷方式时 Shell 会先按「目标」调一次（带 CMF_VERBSONLY），
            // 真正的 .lnk 选择由 lnkfile 挂点那次给出；目标那份跳过，避免误显示成单个目标。
            if uflags & (CMF_DEFAULTONLY | CMF_VERBSONLY) != 0 {
                return Ok(0);
            }
            self.insert_commands(hmenu, indexmenu, idcmdfirst, idcmdlast)
        })) {
            Ok(Ok(n)) => HRESULT(n as i32),
            Ok(Err(hr)) => hr,
            Err(_) => E_FAIL,
        }
    }

    fn InvokeCommand(&self, pici: *const CMINVOKECOMMANDINFO) -> windows_core::Result<()> {
        guard(|| {
            if pici.is_null() {
                return Err(E_POINTER.into());
            }
            let verb = unsafe { (*pici).lpVerb };
            // IS_INTRESOURCE：菜单项 ID 直接塞在指针值里，高字为 0。
            let id = verb.0 as usize;
            if id >> 16 != 0 {
                return Err(E_FAIL.into());
            }
            let st = lock(&self.state);
            let meta = registry::load_meta();
            let commands = visible_commands(&st.items, &meta);
            // lpVerb 低位是 IS_INTRESOURCE 的「菜单 ID 相对 idCmdFirst 的偏移」。
            // DefCtxMenu 转发时通常直接给这个偏移（0/1/2）；少数宿主会传
            // QueryContextMenu 里分配的绝对 ID。两种都认，别再减一次 id_first。
            let first = st.id_first as usize;
            let offset = if id < first {
                id
            } else {
                id.wrapping_sub(first)
            };
            let Some(&kind) = commands.get(offset) else {
                return Err(E_FAIL.into());
            };
            let Some(args) = model::args(kind, &st.items) else {
                return Err(E_FAIL.into());
            };
            launch(&exe_path(&meta), &args)
        })
    }

    fn GetCommandString(
        &self,
        _idcmd: usize,
        _utype: u32,
        _preserved: *const u32,
        _pszname: windows_core::PSTR,
        _cchmax: u32,
    ) -> windows_core::Result<()> {
        Err(E_NOTIMPL.into())
    }
}

#[implement(IClassFactory)]
pub struct MenuFactory {
    _server: ServerRef,
}

impl MenuFactory {
    pub(crate) fn new() -> Self {
        Self {
            _server: ServerRef::new(),
        }
    }
}

impl IClassFactory_Impl for MenuFactory_Impl {
    fn CreateInstance(
        &self,
        outer: windows_core::Ref<'_, IUnknown>,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> windows_core::Result<()> {
        guard(|| {
            if ppv.is_null() || riid.is_null() {
                return Err(E_POINTER.into());
            }
            unsafe { *ppv = std::ptr::null_mut() };
            if outer.as_ref().is_some() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            let handler: IUnknown = MenuHandler::new().into();
            unsafe { handler.query(riid, ppv) }.ok()
        })
    }

    fn LockServer(&self, lock: BOOL) -> windows_core::Result<()> {
        use std::sync::atomic::Ordering;
        if lock.as_bool() {
            crate::common::SERVER_REFS.fetch_add(1, Ordering::SeqCst);
        } else {
            crate::common::SERVER_REFS.fetch_sub(1, Ordering::SeqCst);
        }
        Ok(())
    }
}
