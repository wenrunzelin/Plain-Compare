//! 屏幕枚举（Win32）。
//!
//! 只有一个用途：**判断上次记下的窗口位置还在不在**（见 `docs/CONVENTIONS.md` · 屏幕外校正）。
//! 拔掉副屏之后，上次记的位置可能完全落在不存在的区域里——窗口"打开了"但用户
//! 永远看不到它，表现和启动失败一模一样。
//!
//! 输出**逻辑像素**，且**主屏在第一个**：`pc_core::state::WindowState::corrected`
//! 依赖"第一个是主屏"这条约定来放居中。
//!
//! ⚠ 每屏 DPI 不同的情况这里没处理：统一按系统 DPI 换算。理由是与开窗/读窗口
//! 尺寸用的是同一个换算系数，所以**来回一致**——而"一致性"才是本功能要的。
//! 逐屏 DPI 等 R2 双栏定型后连同窗口吸附一起做。

use std::ffi::c_void;
use std::ptr;

use pc_core::Rect;

use crate::dpi;

#[repr(C)]
#[derive(Clone, Copy)]
struct WinRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct MonitorInfo {
    cb_size: u32,
    rc_monitor: WinRect,
    rc_work: WinRect,
    flags: u32,
}

const MONITORINFOF_PRIMARY: u32 = 1;

// SM_* 索引：虚拟屏幕的包围盒。
const SM_XVIRTUALSCREEN: i32 = 76;
const SM_YVIRTUALSCREEN: i32 = 77;
const SM_CXVIRTUALSCREEN: i32 = 78;
const SM_CYVIRTUALSCREEN: i32 = 79;

type MonitorEnumProc =
    unsafe extern "system" fn(*mut c_void, *mut c_void, *mut WinRect, isize) -> i32;

// EnumDisplayMonitors / GetMonitorInfoW 在 user32。
// ⚠ 必须显式 #[link]：`cargo test` 的 lib test 二进制不经过 gpui，
// 不会顺手带 user32 进来（S5 已踩过一次 LNK2019）。
#[link(name = "user32")]
unsafe extern "system" {
    fn EnumDisplayMonitors(
        hdc: *mut c_void,
        clip: *const WinRect,
        proc: Option<MonitorEnumProc>,
        data: isize,
    ) -> i32;
    fn GetMonitorInfoW(monitor: *mut c_void, info: *mut MonitorInfo) -> i32;
    fn GetSystemMetrics(index: i32) -> i32;
}

unsafe extern "system" fn collect(
    monitor: *mut c_void,
    _hdc: *mut c_void,
    _clip: *mut WinRect,
    data: isize,
) -> i32 {
    if monitor.is_null() || data == 0 {
        return 0;
    }
    let out = unsafe { &mut *(data as *mut Vec<(WinRect, bool)>) };

    let mut info = MonitorInfo {
        cb_size: std::mem::size_of::<MonitorInfo>() as u32,
        rc_monitor: WinRect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
        rc_work: WinRect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
        flags: 0,
    };

    // 取不到信息的屏直接跳过（返回 1 = 继续枚举，不要中断整轮）。
    if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
        return 1;
    }
    let primary = info.flags & MONITORINFOF_PRIMARY != 0;
    out.push((info.rc_monitor, primary));
    1
}

/// 所有屏幕的矩形，**逻辑像素，主屏在第一个**。
///
/// 拿不到时退回"虚拟屏幕包围盒"（所有屏的外接矩形）——它比"返回空"好：
/// 外接矩形能挡住"窗口跑到所有屏外面"这个主要场景，只是识别不了 L 形摆放的空洞。
/// 连虚拟屏幕都拿不到（返回全 0）时给空数组，让调用方**不猜**。
pub fn logical_monitors() -> Vec<Rect> {
    let mut raw: Vec<(WinRect, bool)> = Vec::new();
    let enumerated = unsafe {
        EnumDisplayMonitors(
            ptr::null_mut(),
            ptr::null(),
            Some(collect),
            &mut raw as *mut _ as isize,
        )
    };

    if enumerated == 0 || raw.is_empty() {
        raw.clear();
        let (x, y, w, h) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        if w > 0 && h > 0 {
            raw.push((
                WinRect {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                },
                true,
            ));
        }
    }

    // 主屏在前。稳定排序：非主屏之间保持系统给的顺序。
    raw.sort_by_key(|(_, primary)| !*primary);

    let scale = dpi::system_scale() as f64;
    // 缩放系数为 0 或异常值时按 1:1 算，否则所有坐标都会变成 inf。
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };

    raw.into_iter()
        .map(|(r, _)| {
            Rect::new(
                f64::from(r.left) / scale,
                f64::from(r.top) / scale,
                f64::from(r.right - r.left) / scale,
                f64::from(r.bottom - r.top) / scale,
            )
        })
        .filter(|r| r.w > 0.0 && r.h > 0.0)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitors_are_positive_sized_or_absent() {
        // 这条不假设机器有几块屏（没有图形会话时可能是空数组），
        // 只保证"给出来的东西形状合法"——负宽高会让校正逻辑判成"永远不可见"。
        let ms = logical_monitors();
        assert!(ms.len() <= 16, "屏幕数异常：{}", ms.len());
        for m in &ms {
            assert!(m.w > 0.0 && m.h > 0.0, "屏幕尺寸非法：{m:?}");
            assert!(m.w.is_finite() && m.h.is_finite());
        }
    }
}
