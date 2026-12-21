//! DLL 导出：一个类工厂入口按 CLSID 分派到两套 COM 实现。
//!
//! `DllGetClassObject` 是整个 shell 扩展唯一的激活入口；两套实现共用
//! [`crate::common::SERVER_REFS`] 计数，`DllCanUnloadNow` 据此回答。

use std::ffi::c_void;

use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, E_POINTER, HMODULE, S_FALSE, S_OK, TRUE,
};
use windows::Win32::System::Com::IClassFactory;
use windows::Win32::System::LibraryLoader::DisableThreadLibraryCalls;
use windows_core::{BOOL, GUID, HRESULT, Interface};

use crate::com::MenuFactory;
use crate::common::{
    CLSID_COMPARE, CLSID_CONTEXT_MENU, CLSID_SET_LEFT, CLSID_WITH_LEFT, SERVER_REFS,
};
use crate::explorer_command::CommandFactory;
use crate::model::CommandKind;

const DLL_PROCESS_ATTACH: u32 = 1;

#[no_mangle]
pub unsafe extern "system" fn DllMain(
    module: HMODULE,
    reason: u32,
    _reserved: *mut c_void,
) -> BOOL {
    if reason == DLL_PROCESS_ATTACH {
        let _ = unsafe { DisableThreadLibraryCalls(module) };
    }
    TRUE
}

#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() || rclsid.is_null() || riid.is_null() {
        return E_POINTER;
    }
    unsafe { *ppv = std::ptr::null_mut() };
    let clsid = unsafe { *rclsid };
    let factory: IClassFactory = if clsid == CLSID_CONTEXT_MENU {
        MenuFactory::new().into()
    } else if clsid == CLSID_COMPARE {
        CommandFactory::new(CommandKind::Compare).into()
    } else if clsid == CLSID_SET_LEFT {
        CommandFactory::new(CommandKind::SetLeft).into()
    } else if clsid == CLSID_WITH_LEFT {
        CommandFactory::new(CommandKind::WithLeft).into()
    } else {
        return CLASS_E_CLASSNOTAVAILABLE;
    };
    unsafe { factory.query(riid, ppv) }
}

#[no_mangle]
pub unsafe extern "system" fn DllCanUnloadNow() -> HRESULT {
    use std::sync::atomic::Ordering;
    if SERVER_REFS.load(Ordering::SeqCst) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}
