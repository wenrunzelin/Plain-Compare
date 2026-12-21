//! Win11 经典菜单实现：`IExplorerCommand` ×3 + `ExplorerCommandHandler` 动词。
//!
//! 三个动词共用这一个 COM 类，按 CLSID 区分 `kind`；资源管理器在画菜单时分别问
//! 「显不显示」`GetState`、「叫什么」`GetTitle`、「点了干什么」`Invoke`。
//! 所有 COM 入口都过 `guard`，panic 不进 Explorer。

use std::ffi::c_void;

use windows::core::implement;
use windows::Win32::Foundation::{
    CLASS_E_NOAGGREGATION, E_FAIL, E_NOTIMPL, E_POINTER,
};
use windows::Win32::System::Com::{
    CoTaskMemFree, IBindCtx, IClassFactory, IClassFactory_Impl,
};
use windows::Win32::UI::Shell::{
    IExplorerCommand, IExplorerCommand_Impl, IShellItemArray, SHStrDupW, ECF_DEFAULT, ECS_ENABLED,
    ECS_HIDDEN, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::Shell::IEnumExplorerCommand;
use windows_core::{BOOL, GUID, IUnknown, Interface, PCWSTR, PWSTR};

use crate::common::{exe_path, guard, icon_spec, item_from_path, launch, wide, ServerRef};
use crate::{model, registry};

/// `CoTaskMemAlloc` 出来的宽字符串（COM 调用方会用 `CoTaskMemFree` 释放）。
fn alloc_pwstr(s: &str) -> windows_core::Result<PWSTR> {
    let w = wide(s);
    unsafe { SHStrDupW(PCWSTR(w.as_ptr())) }
}

unsafe fn pwstr_to_string(p: PWSTR) -> String {
    if p.0.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while unsafe { *p.0.add(len) } != 0 {
        len += 1;
    }
    let slice = unsafe { std::slice::from_raw_parts(p.0, len) };
    String::from_utf16_lossy(slice)
}

unsafe fn take_pwstr(p: PWSTR) -> String {
    let s = unsafe { pwstr_to_string(p) };
    if !p.0.is_null() {
        unsafe { CoTaskMemFree(Some(p.0 as *const c_void)) };
    }
    s
}

/// 从选中项数组读路径与类型。最多读 3 项，虚拟项直接跳过（让命令隐藏）。
fn read_selection(items: Option<&IShellItemArray>) -> Vec<model::Item> {
    let Some(arr) = items else {
        return Vec::new();
    };
    let total = unsafe { arr.GetCount() }.unwrap_or(0);
    let take = total.min(3);
    let mut out = Vec::new();
    for i in 0..take {
        let Ok(item) = (unsafe { arr.GetItemAt(i) }) else {
            continue;
        };
        let Ok(p) = (unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }) else {
            continue;
        };
        let path = unsafe { take_pwstr(p) };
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
    out
}

/// 三个动词共用这一个 COM 类，按 CLSID 区分 `kind`。
#[implement(IExplorerCommand)]
pub struct Command {
    kind: model::CommandKind,
    _server: ServerRef,
}

impl Command {
    fn new(kind: model::CommandKind) -> Self {
        Self {
            kind,
            _server: ServerRef::new(),
        }
    }
}

impl IExplorerCommand_Impl for Command_Impl {
    fn GetTitle(
        &self,
        psiitemarray: windows_core::Ref<'_, IShellItemArray>,
    ) -> windows_core::Result<PWSTR> {
        guard(|| {
            let items = read_selection(psiitemarray.as_ref());
            let meta = registry::load_meta();
            alloc_pwstr(&model::title(self.kind, &items, &meta))
        })
    }

    fn GetIcon(
        &self,
        _psiitemarray: windows_core::Ref<'_, IShellItemArray>,
    ) -> windows_core::Result<PWSTR> {
        guard(|| {
            let meta = registry::load_meta();
            alloc_pwstr(&icon_spec(&meta))
        })
    }

    fn GetToolTip(
        &self,
        _psiitemarray: windows_core::Ref<'_, IShellItemArray>,
    ) -> windows_core::Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetCanonicalName(&self) -> windows_core::Result<GUID> {
        Ok(GUID::from_u128(0))
    }

    fn GetState(
        &self,
        psiitemarray: windows_core::Ref<'_, IShellItemArray>,
        _foktobeslow: BOOL,
    ) -> windows_core::Result<u32> {
        guard(|| {
            let items = read_selection(psiitemarray.as_ref());
            let meta = registry::load_meta();
            let state = if model::visible(self.kind, &items, &meta) {
                ECS_ENABLED
            } else {
                ECS_HIDDEN
            };
            Ok(state.0 as u32)
        })
    }

    fn Invoke(
        &self,
        psiitemarray: windows_core::Ref<'_, IShellItemArray>,
        _pbc: windows_core::Ref<'_, IBindCtx>,
    ) -> windows_core::Result<()> {
        guard(|| {
            let items = read_selection(psiitemarray.as_ref());
            let meta = registry::load_meta();
            if !model::visible(self.kind, &items, &meta) {
                return Err(E_FAIL.into());
            }
            let Some(args) = model::args(self.kind, &items) else {
                return Err(E_FAIL.into());
            };
            launch(&exe_path(&meta), &args)
        })
    }

    fn GetFlags(&self) -> windows_core::Result<u32> {
        Ok(ECF_DEFAULT.0 as u32)
    }

    fn EnumSubCommands(&self) -> windows_core::Result<IEnumExplorerCommand> {
        Err(E_NOTIMPL.into())
    }
}

#[implement(IClassFactory)]
pub struct CommandFactory {
    kind: model::CommandKind,
    _server: ServerRef,
}

impl CommandFactory {
    pub(crate) fn new(kind: model::CommandKind) -> Self {
        Self {
            kind,
            _server: ServerRef::new(),
        }
    }
}

impl IClassFactory_Impl for CommandFactory_Impl {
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
            let cmd: IUnknown = Command::new(self.kind).into();
            unsafe { cmd.query(riid, ppv) }.ok()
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
