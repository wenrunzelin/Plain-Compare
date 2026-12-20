//! 剪贴板：**探测格式 + 读/写纯文本**（Win32）。
//!
//! `snapshot()` 只问"系统此刻有什么"（不开剪贴板，也就不会卡住别的程序）；
//! `write_text` / `read_text` 是文本页编辑要用的那一对——复制选中的行、
//! 粘贴外部文本都走它们。
//!
//! **读写都要经过一把进程级锁**：Win32 的 `OpenClipboard` 在同一进程内可重入，
//! 挡不住"一个线程在读、另一个线程 `EmptyClipboard`"。详见 [`CLIP`]。
//!
//! 只做 `CF_UNICODETEXT`：`CF_HDROP`（文件列表）与 `HTML Format` 等 M5 再说。
//! 失败一律返回 `false` / `None`，不返回 Result：剪贴板被别的程序占着是常态。
//!
//! ⚠ `IsClipboardFormatAvailable` 在 **user32**，必须显式 `#[link]`：
//! `cargo test` 的 lib test 二进制不经过 gpui，不会顺手带进来（S5 踩过 LNK2019）。

use std::ffi::c_void;

use pc_core::{ClipFormat, ClipboardSnapshot};

const CF_BITMAP: u32 = 2;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;

#[link(name = "user32")]
unsafe extern "system" {
    fn IsClipboardFormatAvailable(format: u32) -> i32;
    fn RegisterClipboardFormatW(name: *const u16) -> u32;
    fn OpenClipboard(owner: *mut c_void) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn GetClipboardData(format: u32) -> *mut c_void;
    fn SetClipboardData(format: u32, mem: *mut c_void) -> *mut c_void;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
    fn GlobalFree(mem: *mut c_void) -> *mut c_void;
    fn GlobalLock(mem: *mut c_void) -> *mut c_void;
    fn GlobalUnlock(mem: *mut c_void) -> i32;
    fn GlobalSize(mem: *mut c_void) -> usize;
}

const GMEM_MOVEABLE: u32 = 0x0002;

/// 进程内**串行化**：系统剪贴板是全局资源，同一进程的两个线程也不能同时进出。
///
/// 为什么要这把锁（2026-11-20 实测）：A 线程 `GetClipboardData` + `GlobalLock` 已经
/// 拿到指针，B 线程 `EmptyClipboard` 会把**本进程**那条 HGLOBAL 释放掉——A 随后读的是
/// 已释放的块。症状不是断言失败，而是进程退出时 `STATUS_HEAP_CORRUPTION`
/// （并发跑 `cargo test -p pc-platform` 约 1/3 概率，单线程 164/164 全绿）。
///
/// 为什么不能靠 Win32 自己互斥：`OpenClipboard` 在**同一进程内可重入**，两个线程都能
/// 开成功，所以它对进程内并发形同虚设。
///
/// 锁的范围只包"一次完整的开→读/写→关"：中间都是本地 API，不会因此死等别的进程
/// （对方占着剪贴板时 `OpenClipboard` 立刻失败，我们照旧返回 false/None）。
static CLIP: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 取锁。**中毒也照用**：这里护的是"别人别同时进"，不是被保护的数据一致性；
/// 一个线程 panic 不该让后面所有复制粘贴永久失效。
fn serialize() -> std::sync::MutexGuard<'static, ()> {
    CLIP.lock().unwrap_or_else(|e| e.into_inner())
}

fn has(id: u32) -> bool {
    if id == 0 {
        return false;
    }
    // 只问"有没有"，不开剪贴板。不开就不需要配对的 CloseClipboard，
    // 也就不可能因为异常路径忘记释放而卡住别的程序。
    unsafe { IsClipboardFormatAvailable(id) != 0 }
}

/// `HTML Format` 是注册格式，id 每次进程启动可能不同，必须现问。
fn html_format_id() -> u32 {
    // UTF-16 + NUL 结尾。失败返回 0，调用方按"没有"处理。
    let name: Vec<u16> = "HTML Format\0".encode_utf16().collect();
    unsafe { RegisterClipboardFormatW(name.as_ptr()) }
}

/// 把一段文本放进剪贴板（`CF_UNICODETEXT`）。
///
/// 来源：B @ 963cc32 / 因为这一段的失败收尾（`GlobalLock` 之后的 `GlobalFree`、
/// `SetClipboardData` 成功后所有权归系统）B 期逐句核过，抄来比自己写安全。
///
/// 失败**不报错、只返回 false**：剪贴板被别的程序占着（`OpenClipboard` 失败）
/// 是常态，不是异常。调用方按"这次没复制成"处理。
pub fn write_text(text: &str) -> bool {
    // 先串行化再碰系统剪贴板（理由见 `CLIP`）：整段开→清→写→关必须在锁内。
    let _one_at_a_time = serialize();
    // Win32 要的是 UTF-16 + 结尾 NUL，长度按**字节**算。
    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = units.len() * std::mem::size_of::<u16>();

    unsafe {
        // owner = 0：剪贴板不与某个窗口绑定（我们没有可传的 HWND，也不需要）。
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return false;
        }
        if EmptyClipboard() == 0 {
            CloseClipboard();
            return false;
        }
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if mem.is_null() {
            CloseClipboard();
            return false;
        }
        let dst = GlobalLock(mem);
        if dst.is_null() {
            GlobalFree(mem);
            CloseClipboard();
            return false;
        }
        // 目的缓冲是新分配的 `bytes` 字节，源是 `units`（同样 `bytes` 字节），
        // 两者不重叠且都已有效。
        std::ptr::copy_nonoverlapping(units.as_ptr() as *const u8, dst as *mut u8, bytes);
        GlobalUnlock(mem);

        // SetClipboardData 成功后**所有权归系统**：此后不许再 GlobalFree。
        let ok = !SetClipboardData(CF_UNICODETEXT, mem).is_null();
        if !ok {
            GlobalFree(mem);
        }
        CloseClipboard();
        ok
    }
}

/// 从剪贴板取纯文本。没有文本、或剪贴板被占着 → `None`。
///
/// 每一步失败都**先 `CloseClipboard` 再返回**：不开成功就不用关，
/// 开成功了无论后面怎么失败都必须关，否则别的程序复制不了。
pub fn read_text() -> Option<String> {
    // 与 `write_text` 同一把锁：读的整个生命周期里，别让本进程的另一线程
    // `EmptyClipboard` 把这条 HGLOBAL 释放掉（那样 `ptr` 就是野指针）。
    let _one_at_a_time = serialize();
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let mem = GetClipboardData(CF_UNICODETEXT);
        if mem.is_null() {
            CloseClipboard();
            return None;
        }
        let ptr = GlobalLock(mem);
        if ptr.is_null() {
            CloseClipboard();
            return None;
        }
        let bytes = GlobalSize(mem);
        // 剪贴板里的文本以 NUL 结尾；`GlobalSize` 含结尾那个 NUL，按 u16 截断。
        let units = std::slice::from_raw_parts(ptr as *const u16, bytes / 2);
        let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        let text = String::from_utf16_lossy(&units[..end]);
        GlobalUnlock(mem);
        CloseClipboard();
        Some(text)
    }
}

/// 查一次系统剪贴板。**失败一律当作"没有"**，不返回 Result：
/// 剪贴板被别的程序占着是常态，这不是错误，调用方也只会走同一条路（菜单置灰）。
pub fn snapshot() -> ClipboardSnapshot {
    let mut available = Vec::new();
    if has(CF_UNICODETEXT) {
        available.push(ClipFormat::Text);
    }
    if has(CF_HDROP) {
        available.push(ClipFormat::FileList);
    }
    if has(html_format_id()) {
        available.push(ClipFormat::Html);
    }
    if has(CF_BITMAP) {
        available.push(ClipFormat::Image);
    }

    ClipboardSnapshot {
        declared: ClipFormat::ALL.to_vec(),
        available,
    }
}

/// 让 `c_void` 的导入不被优化掉（`RegisterClipboardFormatW` 的签名里没有指针参数，
/// 但保留这个 use 是为了将来 `GetClipboardData` 加进来时不用再改 import）。
#[allow(dead_code)]
type Handle = *mut c_void;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trips_through_the_system_clipboard() {
        // 剪贴板是全局资源：别的程序可能正占着它，写失败是正常的。
        // 写不进去就跳过（只证明"不炸"），写进去了就必须读回同一段。
        //
        // **跑完把原来的内容还回去**：测试是替人干活的，不该顺手把用户
        // 刚复制的东西清掉。
        let before = read_text();
        let probe = "plaincompare-clipboard-probe-中文\n第二行";
        if !write_text(probe) {
            return;
        }
        let got = read_text();
        if let Some(old) = before {
            write_text(&old);
        }
        assert_eq!(got.as_deref(), Some(probe));
    }

    #[test]
    fn read_text_never_panics() {
        let _ = read_text();
    }

    #[test]
    fn snapshot_declares_all_formats() {
        // 声明表必须完整：界面据此决定"能复制成哪几种"。
        let s = snapshot();
        assert_eq!(s.declared, ClipFormat::ALL.to_vec());
    }

    #[test]
    fn snapshot_does_not_panic_regardless_of_clipboard_state() {
        // 剪贴板是全局资源，内容随时在变（也可能被别的程序占着）。
        // 这条测试只保证"查一次不会炸"。
        let s = snapshot();
        // available 必须是 declared 的子集——不能出现"检测到但没声明"的格式。
        for f in &s.available {
            assert!(s.declared.contains(f), "检测到未声明的格式：{}", f.key());
        }
    }

    #[test]
    fn html_format_registers() {
        // 注册格式在 Windows 上是幂等的：同一名字多次注册返回同一个 id。
        let a = html_format_id();
        let b = html_format_id();
        assert_eq!(a, b);
        assert_ne!(a, 0, "HTML Format 注册失败，可用性检测会永远为假");
    }

    /// **同进程多线程同时复制/粘贴不许把堆写坏**（2026-11-20 抓到的真 bug）。
    ///
    /// 这条用例不验某个值——它验的是**进程还能不能活着退出**。没有进程级串行化时，
    /// 一个线程 `EmptyClipboard` 会把另一线程正锁着的 HGLOBAL 释放掉，症状是
    /// 测试二进制退出时 `STATUS_HEAP_CORRUPTION`（整份测试挂掉，看不到是哪条红的）。
    ///
    /// 所以它的判据是"跑完不崩 + 每次读到的都是某一次**完整**写入"：
    /// 读到空串或半截就说明拿到的内存已经不属于我们。
    #[test]
    fn concurrent_read_write_does_not_corrupt_the_heap() {
        let before = read_text();
        let barrier = std::sync::Barrier::new(4);
        std::thread::scope(|s| {
            for i in 0..4 {
                let barrier = &barrier;
                s.spawn(move || {
                    barrier.wait();
                    for k in 0..25 {
                        let probe = format!("plaincompare-并发探针-{i}-{k}-尾");
                        if !write_text(&probe) {
                            continue; // 被别的程序占着是常态
                        }
                        if let Some(got) = read_text() {
                            assert!(
                                got.starts_with("plaincompare-并发探针-") && got.ends_with("-尾"),
                                "读到半截或别人的内存：{got:?}"
                            );
                        }
                    }
                });
            }
        });
        // 把用户的剪贴板还回去（这一条会把内容改成一串探针）。
        if let Some(old) = before {
            write_text(&old);
        }
    }
}
