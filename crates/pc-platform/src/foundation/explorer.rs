//! 资源管理器两项（TD-031）：打开所在位置 / 请系统自己画右键菜单。
//!
//! # 为什么不自己复刻那份菜单
//!
//! 系统扩展天天装（压缩、杀毒、网盘、版本控制），复刻必然过时且不全。
//! 所以第二项是**把 shell 自己的 `IContextMenu` 请出来**：菜单项、图标、
//! 子菜单（「发送到」这类要 `WM_INITMENUPOPUP` 才填的）全归系统，我们只出一个位置。
//!
//! # 两个动作各自的口径
//!
//! | 项 | 目录 | 文件 |
//! | --- | --- | --- |
//! | 打开系统资源管理器 | 打开**它本身** | 打开**所在文件夹并选中它**（`/select`） |
//! | 资源管理器右键菜单 | 弹在鼠标处 | 弹在鼠标处 |
//!
//! # 为什么菜单要在独立线程里弹
//!
//! `TrackPopupMenuEx` 会**就地跑一个嵌套消息循环**，一直跑到用户点了或按 `Esc`；
//! 菜单里点「属性」还要在**调用线程**上建属性页。这些都不能压在界面线程上——
//! 压在界面线程，菜单开着的时候整个主窗就是死的，而且会重入界面框架的更新
//! （与「在 Shell 的更新里别去 update 另一个窗口」是同一条教训）。
//!
//! 所以：**弹出菜单那条线程自己建一个隐藏窗口**（菜单的归属窗口必须与调用同线程，
//! 这是 Win32 的硬要求），菜单归它所有，消息循环也归它。界面线程一行不沾。
//!
//! 这条路是托盘程序的经典做法（隐藏窗口 + `SetForegroundWindow` + `TrackPopupMenu`），
//! 好处是菜单的点击、`Esc`、点外面收起全是系统的行为，我们不用自己猜。
//!
//! # 三条踩出来的规矩
//!
//! 1. **路径要给原生分隔符**：`SHParseDisplayName` 收到带 `/` 的路径回 `E_INVALIDARG`
//!    （实测 0x80070057），表现是"点了这一项什么都不发生"。见 [`native`]。
//! 2. **弹之前先挂 `IContextMenu3`**：`WM_INITMENUPOPUP` 是弹出过程里发出的，
//!    挂晚了子菜单就是空的（「发送到」有箭头、点开没内容）。
//! 3. **执行命令之后必须把消息泵起来**：shell 的「属性」在本线程建属性页，
//!    没有消息循环时它退化成一个"此项目的属性未知"的错误框（标题还会是「桌面」）——
//!    用户看到的就是"点文件属性、弹出桌面属性"。见 [`pump_until_quiet`]。
//!
//! # 为什么弹出前要"回一句话"
//!
//! 建窗口、解析路径、问 shell 要菜单，这几步都可能失败，而失败之后就没有菜单可点了。
//! 如果整件事都丢进线程、界面不等，用户看到的就是"点了没反应"——正是我们要避免的那种沉默。
//! 所以线程在**菜单真正弹出之前**回一个结果：界面等这一句话（通常几毫秒），
//! 拿到失败就照实体提示，拿到成功就不再等（菜单开多久是用户的事）。

use std::os::windows::process::CommandExt;
use std::path::Path;

/// 打不开的两种情形。**分开**是因为用户要做的事不同：
/// 路径没了要刷新表格；系统接口出错要报给我们。
#[derive(Debug, Clone)]
pub enum OpenError {
    /// 目标在扫描之后被删 / 改名了。
    Gone,
    /// 系统这边没成（起不了 explorer、COM 或菜单查询失败……）。
    Failed(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Gone => f.write_str("gone"),
            Self::Failed(why) => write!(f, "{why}"),
        }
    }
}

/// 把路径写成 **Windows 认的形式**（`/` → `\`）。
///
/// 界面里 rel 用 `/` 拼（日志好看、拼起来不用管分隔符），但对 shell 说话时必须是原生分隔符：
/// `SHParseDisplayName` 收到带 `/` 的路径直接回 `E_INVALIDARG`（实测 0x80070057），
/// 表现是"点了这一项什么都不发生"——最难查的那种。`explorer.exe` 两种都吃，
/// 但走同一条出口省得下次又踩。
fn native(path: &Path) -> std::path::PathBuf {
    std::path::PathBuf::from(path.to_string_lossy().replace('/', "\\"))
}

/// 「打开系统资源管理器」。
///
/// 先 `exists` 再开：路径在扫描之后被删 / 改名时，直接交给 explorer 会弹一个
/// 系统错误框（那句错误还是英文的），不如我们自己说"这个路径用不了"。
pub fn reveal(path: &Path) -> Result<(), OpenError> {
    if !path.exists() {
        return Err(OpenError::Gone);
    }
    let path = native(path);
    let mut cmd = std::process::Command::new("explorer.exe");
    // `raw_arg` 而不是 `arg`：`/select,"C:\a b\c.txt"` 是**一整个**参数，
    // 交给 `arg` 会被再加一层引号，explorer 认不出 `/select`。
    if path.is_dir() {
        cmd.raw_arg(format!("\"{}\"", path.display()));
    } else {
        cmd.raw_arg(format!("/select,\"{}\"", path.display()));
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| OpenError::Failed(format!("spawn explorer: {e}")))
}

/// 「资源管理器右键菜单」：在鼠标处弹出**系统自己那份**菜单。
///
/// `window_top` 是软件主界面的上沿（屏幕坐标）：菜单向上展开时**不许高过它**——
/// 跑到标题栏上面去，读者会以为菜单属于别的程序。取不到主窗就传 `None`，
/// 那时退到显示器工作区的上沿。
///
/// 同步等"建好了没有"这一句（见模块说明），菜单弹出之后就返回：
/// 用户点哪个、开多久，都不占界面线程。
pub fn shell_menu(path: &Path, window_top: Option<i32>) -> Result<(), OpenError> {
    if !path.exists() {
        return Err(OpenError::Gone);
    }
    let owned = native(path);
    let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
    let tell = tx.clone();
    std::thread::Builder::new()
        .name("pc-shell-menu".to_string())
        .spawn(move || match popup(&owned, window_top, tx) {
            Ok(()) => {}
            Err(e) => {
                // 界面可能已经拿到"成功"了（失败发生在菜单收起之后，比如执行命令失败），
                // 那时这一句没人收，只落到 stderr。
                let _ = tell.send(Err(e.clone()));
                eprintln!("[shell-menu] {e}");
            }
        })
        .map_err(|e| OpenError::Failed(format!("spawn thread: {e}")))?;

    // 菜单真弹出来之后线程就不说话了，所以这里必须给个上界，不能无限等。
    // 600ms 是"远远超过正常准备时间、又短到用户察觉不到"的一档：
    // 正常准备是几毫秒（建一个隐藏窗口 + 一次 PIDL 解析）。
    match rx.recv_timeout(std::time::Duration::from_millis(600)) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(OpenError::Failed(e)),
        // 线程没说话就没了：多半是极早期就 panic 了（此时 stderr 有记录）。
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            Err(OpenError::Failed("menu thread ended".to_string()))
        }
        // 还在准备（机器极慢 / shell 扩展拖着）：按"已经弹了"处理，
        // 否则用户会看到一个"失败了"但其实菜单随后就出来的提示。
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(()),
    }
}

// ---------------------------------------------------------------- 弹出

use std::cell::RefCell;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::time::{Duration, Instant};

use windows::core::{w, BOOL, Interface, PCSTR, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    IContextMenu, IContextMenu3, IShellFolder, SHBindToParent, SHParseDisplayName, CMF_NORMAL,
    CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, EnumThreadWindows, GetClassNameW, GetCursorPos, GetWindowRect, KillTimer,
    PeekMessageW, RegisterClassW, SetForegroundWindow, SetTimer, SetWindowPos, TrackPopupMenuEx,
    TranslateMessage, HMENU, MSG, PM_REMOVE, SWP_NOACTIVATE, SWP_NOSIZE,
    SWP_NOZORDER, SW_SHOWNORMAL, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, WINDOW_EX_STYLE,
    WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR, WM_TIMER, WNDCLASSW, WS_POPUP,
};

/// 命令号段。`QueryContextMenu` 的**上界超过 `$7FFF` 会被整份拒掉**
/// （旧栈实测 `E_INVALIDARG`，一个项都不给），所以取 `1..=$7FFF`。
const ID_FIRST: u32 = 1;
const ID_LAST: u32 = 0x7FFF;

/// `CMINVOKECOMMANDINFOEX.fMask` 的 `CMIC_MASK_UNICODE`。
///
/// 绑定的常量表里没有这一条（`CMIC_MASK_PTINVOKE` 有），只能自己写：
/// 少了它 `lpVerbW` 会被忽略，只有愿意读 ANSI `lpVerb` 的扩展才认得出命令。
const CMIC_MASK_UNICODE: u32 = 0x0000_4000;

/// 泵消息的节拍与耐心（毫秒 / 轮）。
///
/// 8ms 一档：比一帧还短，shell 的界面不会卡手；`IDLE_TICKS` × 8ms ≈ 0.5 秒
/// 的"这条线程上只剩我们自己的隐藏窗口"才算收工——比这更急会误判（属性页
/// 刚建出来时中间会有几帧没有窗口）。
const TICK_MS: u64 = 8;
const IDLE_TICKS: u32 = 60;
/// 命令刚返回时先无条件泵这么久：属性页之类的窗口是**过一小会儿才建出来**的，
/// 一上来就判"没有窗口"会把线程提前收掉，用户看到的就是"点了没反应"。
const MIN_PUMP_MS: u128 = 800;
/// 上限 5 分钟：万一某个扩展在我们线程上留了个不走的窗口，不能把线程永远占着。
/// （这个线程只等它自己的窗口，占着也不影响界面，但总得有个头。）
const MAX_TICKS: u32 = 5 * 60 * 1000 / TICK_MS as u32;

/// 弹出后校正位置用的定时器：id 与节拍（毫秒）。
///
/// 10ms 一档：菜单刚出来就量到，用户察觉不到"先弹错位置再跳一下"。
const TIMER_FIXUP: usize = 0x5043_0001;
const TIMER_MS: u32 = 10;

thread_local! {
    /// 当前这份菜单的 `IContextMenu3`：窗口过程要用它填子菜单、处理自绘项与助记键。
    ///
    /// 存**线程局部**而不是全局静态：菜单在哪个线程弹就在哪个线程收消息，
    /// 两份菜单同时开着也不会互相串（全局静态就会串，而且没有任何东西会报错）。
    static ICM3: RefCell<Option<IContextMenu3>> = const { RefCell::new(None) };

    /// 这一份菜单的"位置上限"（见 [`fix_menu_window`]）。同上是线程局部。
    static FIXUP: RefCell<Option<Fixup>> = const { RefCell::new(None) };
}

/// 菜单位置的硬上限：上沿不许高过 `top_limit`，右边不许越过 `right_limit`。
#[derive(Clone, Copy)]
struct Fixup {
    /// 软件主界面的上沿（屏幕坐标，物理像素）。
    top_limit: i32,
    /// 桌面工作区的右边。
    right_limit: i32,
}

/// 弹出菜单的归属窗口过程。
///
/// 四条消息必须转给 shell，否则菜单"看着有、里面是空的"：
///
/// - `WM_INITMENUPOPUP`：子菜单（「发送到」等）在这里才被填内容；
/// - `WM_DRAWITEM` / `WM_MEASUREITEM`：自绘项（图标、勾选）的尺寸与绘制；
/// - `WM_MENUCHAR`：助记键（按 `S` 选中「发送到」那种）。
unsafe extern "system" fn menu_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM => {
            // `try_borrow`：窗口过程可能在 `HandleMenuMsg` 里被重入，
            // 直接 `borrow` 会 panic，而 panic 跨 FFI 边界是 abort。
            let r = ICM3.with(|c| {
                c.try_borrow().ok().and_then(|b| {
                    b.as_ref()
                        // SAFETY: 转发的是本线程刚收到的消息，参数未改动；接口引用有效。
                        .map(|i| unsafe { i.HandleMenuMsg(msg, wp, lp) })
                })
            });
            match r {
                Some(Ok(())) => LRESULT(0),
                // SAFETY: 没有接口 / 接口不认这条消息时交给默认处理，与没接管过一样。
                _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
            }
        }
        WM_MENUCHAR => {
            let mut out = LRESULT(0);
            let r = ICM3.with(|c| {
                c.try_borrow().ok().and_then(|b| {
                    b.as_ref()
                        // SAFETY: 同上；`out` 在本帧内有效，写完立刻被读。
                        .map(|i| unsafe { i.HandleMenuMsg2(msg, wp, lp, Some(&mut out)) })
                })
            });
            match r {
                Some(Ok(())) => out,
                // SAFETY: 同上（交回默认处理）。
                _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
            }
        }
        // 菜单刚弹出来那一帧：量出它的真实尺寸，越界就搬回去（见 `fix_menu_window`）。
        WM_TIMER => {
            // SAFETY: 只操作本线程的窗口，参数未改动。
            unsafe { fix_menu_window(hwnd) };
            LRESULT(0)
        }
        // SAFETY: 其余消息一律默认处理——我们要的是"只接管那五条"。
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// 释放 PIDL（`SHParseDisplayName` 给的是 `CoTaskMemAlloc` 的内存）。
struct PidlGuard(*mut ITEMIDLIST);

impl Drop for PidlGuard {
    fn drop(&mut self) {
        // SAFETY: 指针来自 `SHParseDisplayName`，只在这里释放一次。
        unsafe { CoTaskMemFree(Some(self.0 as *const core::ffi::c_void)) };
    }
}

struct MenuGuard(HMENU);

impl Drop for MenuGuard {
    fn drop(&mut self) {
        // SAFETY: 菜单还没被销毁（只在这一处销毁）。
        unsafe { DestroyMenu(self.0) }.ok();
    }
}

struct WindowGuard(HWND);

impl Drop for WindowGuard {
    fn drop(&mut self) {
        // SAFETY: 窗口是本函数建的，且此时菜单与它派生的界面都已收起。
        unsafe { DestroyWindow(self.0) }.ok();
    }
}

/// COM 在这个线程上初始化过，离开就退。`S_FALSE`（重复初始化）也要配一次反初始化。
struct ComGuard(bool);

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: 与 `CoInitializeEx` 成对；本线程随后就结束。
            unsafe { windows::Win32::System::Com::CoUninitialize() };
        }
    }
}

/// 真的弹一次。**只在 `shell_menu` 起的那个线程里调用。**
///
/// `ready` 在菜单**即将弹出**时收一条"好了"，或在那之前收一条失败原因。
/// 每一步的 `unsafe` 都单独成块并写明理由：这里调的是系统接口，
/// 安全与否取决于"传进去的东西这一刻是不是真的有效"，逐段说清才看得住。
fn popup(
    path: &Path,
    window_top: Option<i32>,
    ready: std::sync::mpsc::Sender<Result<(), String>>,
) -> Result<(), String> {
    // STA：shell 扩展（尤其是「属性」与第三方扩展）默认按单线程套间写。
    // SAFETY: 本线程只做这一件事，初始化 / 反初始化成对（`ComGuard`）。
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let _com = ComGuard(hr.is_ok());
    if hr.is_err() {
        return Err(format!("CoInitializeEx = 0x{:08X}", hr.0));
    }

    // SAFETY: 取本进程的模块句柄，只用来注册窗口类，不转移所有权。
    let hinst = unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
    let hinstance = HINSTANCE(hinst.0);
    let class = w!("PlainCompare.ShellMenu");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(menu_proc),
        hInstance: hinstance,
        lpszClassName: class,
        ..Default::default()
    };
    // SAFETY: `wc` 里的字符串是静态宽字面量，函数返回后不再持有它。
    // 不判返回值：同一个进程第二次弹菜单时注册会"失败"（类已存在），
    // 而类照样可用——判它反而会让第二次点击什么都不发生。
    unsafe { RegisterClassW(&wc) };

    // SAFETY: 类是刚注册（或已存在）的那个；`HWND` 由 `WindowGuard` 在离开作用域时销毁。
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        )
    }
    .map_err(|e| format!("CreateWindowExW: {e}"))?;
    let _win = WindowGuard(hwnd);

    // 路径 → PIDL → (父文件夹, 子 PIDL) → IContextMenu。
    // 走 `SHBindToParent` 而不是 `SHGetDesktopFolder` + `ParseDisplayName`：
    // 后者要多解一次相对 PIDL，路径里带空格 / 中文时更容易出错。
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);
    let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
    // SAFETY: `wide` 以 0 结尾且活到调用结束；返回的 PIDL 归我们所有，交给 `PidlGuard` 释放。
    unsafe { SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None) }
        .map_err(|e| format!("SHParseDisplayName: {e}"))?;
    if pidl.is_null() {
        return Err("SHParseDisplayName: null pidl".to_string());
    }
    let _pidl = PidlGuard(pidl);

    let mut child: *mut ITEMIDLIST = std::ptr::null_mut();
    // SAFETY: `pidl` 有效；`child` 指向**双亲 PIDL 内部**，而双亲（`parent`）活到函数末，
    // 所以它一直有效（不能越过 `parent` 去用它）。
    let parent: IShellFolder = unsafe { SHBindToParent(pidl, Some(&mut child)) }
        .map_err(|e| format!("SHBindToParent: {e}"))?;
    if child.is_null() {
        return Err("SHBindToParent: null child".to_string());
    }
    // SAFETY: 用双亲的 `GetUIObjectOf` 按子项取接口，是 shell 文档给的取法；
    // `hwnd` 只作为"出错时归谁"的父窗口。
    let icm: IContextMenu = unsafe { parent.GetUIObjectOf(hwnd, &[child as *const ITEMIDLIST], None) }
        .map_err(|e| format!("GetUIObjectOf(IContextMenu): {e}"))?;

    // SAFETY: 菜单句柄归我们，`MenuGuard` 负责 `DestroyMenu`。
    let menu = unsafe { CreatePopupMenu() }.map_err(|e| format!("CreatePopupMenu: {e}"))?;
    let _menu = MenuGuard(menu);
    // 菜单项由 shell 填。`QueryContextMenu` 的返回值是 HRESULT（被占用的最大偏移量塞在成功码里），
    // 失败时它同样是错误码，所以判 `is_err`。
    // SAFETY: `menu` 与 `icm` 都有效，号段在 `ID_FIRST..=ID_LAST` 之内。
    let hr = unsafe { icm.QueryContextMenu(menu, 0, ID_FIRST, ID_LAST, CMF_NORMAL) };
    if hr.is_err() {
        return Err(format!("QueryContextMenu = 0x{:08X}", hr.0));
    }

    // 先挂上接口再弹：`WM_INITMENUPOPUP` 是**弹出过程里**发出的，
    // 等 `TrackPopupMenuEx` 返回再挂就晚了（子菜单会是空的）。
    ICM3.with(|c| {
        if let Ok(mut b) = c.try_borrow_mut() {
            *b = icm.cast::<IContextMenu3>().ok();
        }
    });

    // 落点规矩（搭档 2026-11-09 定的两条，都是"紧跟鼠标，又不至于看不见"）：
    //
    // - **垂直**：以鼠标点为菜单的**最下面**，整块往上展开。用户点的正是我们菜单
    //   最底下那一项，鼠标点本来就在屏幕下部，往下铺只能贴住屏幕底边甚至探出去。
    //   这条用 `TPM_BOTTOMALIGN` 表达——系统自己知道菜单多高，不用我们猜。
    // - **水平**：以鼠标点为菜单的**最左边**向右展开；右边不够就往左挪，
    //   让菜单右边与桌面右边对齐（系统默认就会推回来，这里不再算）。
    //
    // 往上展开会把"上沿"暴露出来：菜单可能高过软件主界面的上沿（标题栏之上）。
    // 高度在弹出前**量不出来**（`GetMenuItemRect` 对未显示的菜单给的是 0 矩形，
    // 实测），所以改成**弹出后校正**：开一个 10ms 定时器，菜单一出来就量它的窗口矩形，
    // 越界就搬回去，然后停表。详见 [`fix_menu_window`]。
    let mut pt = POINT::default();
    // SAFETY: 只写我方栈上的 `POINT`。
    unsafe { GetCursorPos(&mut pt) }.ok();
    // 上限取两者中**更靠下**的那个：菜单既不许高过软件主界面，也不许跑出工作区。
    let (limit_top, work_right) = match (window_top, work_area(pt)) {
        (Some(w), Some((_, top, right, _))) => (w.max(top), right),
        (Some(w), None) => (w, i32::MAX),
        (None, Some((left, top, right, _))) => (top, right.max(left)),
        // 两样都取不到：不校正，交给系统（它至少不会把菜单甩出屏幕）。
        (None, None) => (i32::MIN, i32::MAX),
    };
    // 定时器回调里要用：线程局部，因为窗口过程只拿得到窗口句柄。
    FIXUP.with(|c| {
        if let Ok(mut b) = c.try_borrow_mut() {
            *b = Some(Fixup {
                top_limit: limit_top,
                right_limit: work_right,
            });
        }
    });
    // SAFETY: `hwnd` 是本线程创建的窗口，定时器归它所属的线程。
    unsafe { SetTimer(Some(hwnd), TIMER_FIXUP, TIMER_MS, None) };

    // 前台化这个隐藏窗口：不这么做，点菜单外面时菜单不收（它会以为焦点还在自己这边）。
    // SAFETY: `hwnd` 是本线程创建的窗口。失败（别的前台程序不让抢）也不影响菜单本身。
    let _ = unsafe { SetForegroundWindow(hwnd) }.ok();

    // 告诉界面"要弹了"：此后菜单开多久与界面无关。
    let _ = ready.send(Ok(()));

    // SAFETY: `menu` 有效，归属窗口 `hwnd` 与本次调用在**同一线程**（Win32 硬要求）。
    // `TPM_RETURNCMD` 让函数直接返回被点的命令号、不投 `WM_COMMAND`——
    // 命令由下面自己执行，时序才可控（系统菜单的 `WM_COMMAND` 是**菜单关掉之后**才来的）。
    let picked = unsafe {
        TrackPopupMenuEx(
            menu,
            (TPM_RETURNCMD
                | TPM_LEFTALIGN
                | TPM_BOTTOMALIGN
                | TPM_RIGHTBUTTON)
                .0,
            pt.x,
            pt.y,
            hwnd,
            None,
        )
    };
    // SAFETY: 停表（`picked == 0` 时它可能还没触发过）。没这个定时器也不算错。
    let _ = unsafe { KillTimer(Some(hwnd), TIMER_FIXUP) };
    FIXUP.with(|c| {
        if let Ok(mut b) = c.try_borrow_mut() {
            *b = None;
        }
    });
    // 菜单已经收起，接口不用留着了（留着会让下一次弹出时窗口过程拿到旧的那份）。
    ICM3.with(|c| {
        if let Ok(mut b) = c.try_borrow_mut() {
            b.take();
        }
    });

    let picked = picked.0 as u32;
    if picked == 0 {
        // 用户按了 `Esc` / 点了外面：什么也没选。
        return Ok(());
    }

    // 命令号**按偏移**塞回 `lpVerb`（shell 约定：`MAKEINTRESOURCE(id - idCmdFirst)`）。
    // 塞绝对号会被理解成"第 id 个数"，点「属性」可能开成别的东西。
    //
    // `ptInvoke` **留空**：它只在 `fMask` 带 `CMIC_MASK_PTINVOKE` 时有意义，
    // 而"按那个点找项"对我们没有用处（我们要的是菜单上点中的那一项）。
    let offset = picked.saturating_sub(ID_FIRST);
    let info = CMINVOKECOMMANDINFOEX {
        cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        fMask: CMIC_MASK_UNICODE,
        hwnd,
        lpVerb: PCSTR::from_raw(offset as usize as *const u8),
        lpVerbW: PCWSTR::from_raw(offset as usize as *const u16),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: `lpVerb` / `lpVerbW` 是 `MAKEINTRESOURCE` 约定——低地址装的不是指针而是编号，
    // shell 按约定只取低字，不会去解引用它。
    unsafe {
        icm.InvokeCommand(&info as *const CMINVOKECOMMANDINFOEX as *const CMINVOKECOMMANDINFO)
    }
    .map_err(|e| format!("InvokeCommand: {e}"))?;

    // 命令跑完还得**把这条线程的消息泵起来**：shell 会在这条线程上建窗口
    // （属性页、复制进度、确认框），没有消息循环时它们要么不出现、要么退化成错误框。
    pump_until_quiet();
    Ok(())
}

/// 鼠标所在显示器的**工作区**（不含任务栏），`(left, top, right, bottom)`。
fn work_area(pt: POINT) -> Option<(i32, i32, i32, i32)> {
    // SAFETY: 只读接口，`pt` 是值参数。
    let monitor = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    if monitor.is_invalid() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `cbSize` 按文档填好，接口只往这块栈内存写。
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    let r = info.rcWork;
    Some((r.left, r.top, r.right, r.bottom))
}

/// 菜单窗口按上限校正后的**左上角**。
///
/// 只做两件事，都是"让它别跑出去"，不动"紧跟鼠标"这个前提：
///
/// 1. 上沿高过 `top_limit` → 顶边贴住 `top_limit + 缝`（搭档：紧贴软件主界面的最上沿）；
/// 2. 右边越过 `right_limit` → 整块左移，让**右边与桌面右边对齐**（搭档 2026-11-09）。
///
/// `rect` 是 `(left, top, width, height)`，返回新的 `(left, top)`。
fn clamp_menu_rect(rect: (i32, i32, i32, i32), fix: Fixup) -> (i32, i32) {
    const EDGE_GAP: i32 = 8;
    let (left, top, w, _h) = rect;
    let top = top.max(fix.top_limit + EDGE_GAP);
    let left = if fix.right_limit == i32::MAX {
        left
    } else {
        // 右边对齐桌面右边：`left = 桌面右边 - 宽`。
        left.min(fix.right_limit - EDGE_GAP - w)
    };
    (left, top)
}

/// 菜单弹出后量一次它的真实矩形，越界就搬回去，然后停表。
///
/// 为什么不在弹出前算：菜单高度在显示之前**拿不到**（`GetMenuItemRect` 对未显示的菜单
/// 返回 0 矩形，实测）。`TPM_BOTTOMALIGN` 让系统按"底边贴鼠标"摆好，但系统只管屏幕
/// 边界，不管我们的软件主界面，所以"高过主界面上沿"要自己纠一次。
unsafe fn fix_menu_window(owner: HWND) {
    let fix = match FIXUP.with(|c| c.try_borrow().ok().and_then(|b| *b)) {
        Some(f) => f,
        None => return,
    };
    // 菜单是本线程的 `#32768` 窗口；还没建出来就等下一次定时器。
    let menu = match unsafe { thread_menu_window() } {
        Some(m) => m,
        None => return,
    };
    let mut r = RECT::default();
    // SAFETY: `menu` 是本线程刚枚举到的窗口，`RECT` 由栈提供。
    if unsafe { GetWindowRect(menu, &mut r) }.is_err() {
        return;
    }
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    if w <= 0 || h <= 0 {
        // 还没布局完，下一拍再看。
        return;
    }
    let (nx, ny) = clamp_menu_rect((r.left, r.top, w, h), fix);
    if nx != r.left || ny != r.top {
        // SAFETY: 只挪位置，不改大小、不改 z 序、不激活（菜单要一直握着键盘）。
        let _ = unsafe {
            SetWindowPos(
                menu,
                None,
                nx,
                ny,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
    }
    // 校正过一次就够：再挪会和用户的鼠标交互打架。
    // SAFETY: 停的是本线程的定时器；已经停过就当没事。
    let _ = unsafe { KillTimer(Some(owner), TIMER_FIXUP) };
    FIXUP.with(|c| {
        if let Ok(mut b) = c.try_borrow_mut() {
            *b = None;
        }
    });
}

/// 本线程里那个菜单窗口（`#32768`，宽高都已成立的那个）。
unsafe fn thread_menu_window() -> Option<HWND> {
    unsafe extern "system" fn probe(hwnd: HWND, lp: LPARAM) -> BOOL {
        let found = lp.0 as *mut HWND;
        // SAFETY: 枚举回调把结果写到调用方的栈槽里。
        unsafe {
            let mut class = [0u16; 32];
            let n = GetClassNameW(hwnd, &mut class);
            if n > 0 && String::from_utf16_lossy(&class[..n as usize]) == "#32768" {
                let mut r = RECT::default();
                if GetWindowRect(hwnd, &mut r).is_ok() && r.right > r.left && r.bottom > r.top {
                    *found = hwnd;
                    return BOOL(0); // 找到一个就停
                }
            }
        }
        BOOL(1)
    }

    let mut found: HWND = HWND::default();
    let ptr = &mut found as *mut HWND;
    // SAFETY: `ptr` 活到调用返回；回调只写它。
    unsafe {
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(probe), LPARAM(ptr as isize));
    }
    (!found.is_invalid()).then_some(found)
}

/// 泵到这条线程上只剩我们自己那个隐藏窗口为止。
///
/// 为什么不能"泵一小会儿就走"：shell 的对话框是**这条线程**的窗口，
/// 线程一结束它就没消息可分发（表现是界面冻住或干脆不出现）。
/// 为什么要判"只剩一个窗口"：点「打开」这类不会建窗口，泵太久等于白白占着线程。
/// 为什么要先无条件泵 [`MIN_PUMP_MS`]：否则"窗口还没建出来"会被误当成"没有窗口"。
fn pump_until_quiet() {
    let mut msg = MSG::default();
    let start = Instant::now();
    let mut idle = 0u32;
    for _ in 0..MAX_TICKS {
        // SAFETY: 只取本线程的消息队列，取到的消息立刻分发；`msg` 在本帧内有效。
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            // SAFETY: `msg` 来自上面的 `PeekMessageW`，且只分发一次。
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let warmed_up = start.elapsed().as_millis() >= MIN_PUMP_MS;
        if warmed_up && thread_window_count() <= 1 {
            idle += 1;
            if idle >= IDLE_TICKS {
                return;
            }
        } else {
            idle = 0;
        }
        std::thread::sleep(Duration::from_millis(TICK_MS));
    }
}

/// 本线程当前有几个顶层窗口（不含被拥有的子窗）。我们自己的隐藏窗口算一个。
fn thread_window_count() -> u32 {
    let mut n: u32 = 0;
    let ptr = &mut n as *mut u32;
    // SAFETY: 回调只把 `lp` 当 `*mut u32` 加一，`ptr` 活到调用返回。
    unsafe {
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(count_window), LPARAM(ptr as isize));
    }
    n
}

unsafe extern "system" fn count_window(_hwnd: HWND, lp: LPARAM) -> BOOL {
    let p = lp.0 as *mut u32;
    if !p.is_null() {
        // SAFETY: 见 `thread_window_count` 的说明。
        unsafe { *p += 1 };
    }
    BOOL(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_path_is_rejected_before_the_os_sees_it() {
        // 路径不在了要**我们**说，不能交给 explorer 去弹系统错误框。
        let missing = Path::new(r"Q:\definitely\not\here.txt");
        assert!(matches!(reveal(missing), Err(OpenError::Gone)));
        assert!(matches!(shell_menu(missing, None), Err(OpenError::Gone)));
    }

    #[test]
    fn error_text_is_stable_for_logs() {
        // 日志里只出现 "gone" 这种稳定串，句子由界面按语言包说。
        assert_eq!(OpenError::Gone.to_string(), "gone");
        assert_eq!(
            OpenError::Failed("x".to_string()).to_string(),
            "x",
            "失败原因要原样带出去，别在这里改写"
        );
    }

    #[test]
    fn paths_are_handed_to_the_shell_in_native_form() {
        // `SHParseDisplayName` 不认 `/`（实测 E_INVALIDARG），这一条钉住转换本身。
        let p = native(Path::new(r"D:/a/b/c.txt"));
        assert_eq!(p.to_string_lossy(), r"D:\a\b\c.txt");
        // 已经是原生形式的不动。
        assert_eq!(
            native(Path::new(r"D:\a\b")).to_string_lossy(),
            r"D:\a\b"
        );
    }

    #[test]
    fn command_ids_stay_inside_the_legal_window() {
        // `QueryContextMenu` 上界超 `$7FFF` 会被整份拒掉（旧栈实测）。
        assert_eq!(ID_FIRST, 1);
        assert!(ID_LAST <= 0x7FFF);
        // `CMIC_MASK_UNICODE` 是 `CMINVOKECOMMANDINFOEX` 的字段位，不是随手写的数。
        assert_eq!(CMIC_MASK_UNICODE, 0x4000);
    }

    // ---- 落点校正：底边贴鼠标点（BOTTOMALIGN 由系统做），这里只管两条硬上限 ----

    /// 主界面上沿 y = 60、桌面右边 x = 2498 的常见情形。
    fn fix() -> Fixup {
        Fixup {
            top_limit: 60,
            right_limit: 2498,
        }
    }

    #[test]
    fn rect_inside_is_left_alone() {
        // 菜单完全在主界面上沿之下、桌面右边之内：一个像素都不动。
        assert_eq!(
            clamp_menu_rect((900, 855, 345, 555), fix()),
            (900, 855),
            "在界内就别挪，紧跟鼠标是前提"
        );
    }

    #[test]
    fn top_over_the_window_edge_sticks_to_it() {
        // 往上展开后会高过主界面上沿 → 顶边贴住上沿（留 8px 缝）。
        assert_eq!(clamp_menu_rect((900, -40, 345, 555), fix()), (900, 68));
        assert_eq!(clamp_menu_rect((900, 0, 345, 555), fix()), (900, 68));
    }

    #[test]
    fn right_over_the_desktop_edge_aligns_to_it() {
        // 右边越过桌面右边 → 整块左移，**右边与桌面右边对齐**。
        let (x, y) = clamp_menu_rect((2400, 200, 345, 555), fix());
        assert_eq!(x + 345, 2498 - 8, "右边要贴住桌面右边（留 8px 缝）");
        assert_eq!(y, 200, "横向动的时候纵向不许跟着动");
    }

    #[test]
    fn both_edges_can_be_hit_at_once() {
        // 右下角：两条都要管，互不影响。
        assert_eq!(clamp_menu_rect((2400, -100, 345, 555), fix()), (2498 - 8 - 345, 68));
    }

    #[test]
    fn unknown_desktop_edge_does_not_move_the_menu() {
        // 取不到显示器信息时 `right_limit` 是 MAX：横向一律不动（交给系统）。
        let f = Fixup {
            top_limit: 60,
            right_limit: i32::MAX,
        };
        assert_eq!(clamp_menu_rect((5000, 200, 345, 555), f), (5000, 200));
    }
}
