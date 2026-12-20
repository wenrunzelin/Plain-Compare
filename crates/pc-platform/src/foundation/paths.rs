//! 路径与落盘原语。
//!
//! 平台层只提供能力：「写到哪、什么时候写」由上层决定。

use std::ffi::OsStr;
use std::io::{self, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// exe 所在目录。便携定位的一切都从这里推出来
/// （旧栈的教训：配置里存绝对路径，换机器即失效）。
pub fn exe_dir() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    Ok(exe
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from(".")))
}

/// 原子写：先写 `<name>.tmp` 并落盘，再一次性替换目标。
///
/// 为什么不能"截断原文件再写"：写到一半断电或崩溃会留下半个文件，
/// 而 `state.json` 半截就等于把历史丢了（见 `docs/CONVENTIONS.md` · 启动时序）。
pub fn atomic_write(path: &Path, contents: &str) -> io::Result<()> {
    atomic_write_bytes(path, contents.as_bytes())
}

/// 原子写**字节**（写回按原编码编好的字节；`atomic_write` 是它的 UTF-8 特例）。
pub fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = tmp_path(path);
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        // 先落盘再替换：否则替换成功后断电，看到的仍是旧内容加一个空 tmp。
        f.sync_all()?;
    }
    match replace_file(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            // 替换失败就把 tmp 清掉，不留垃圾（`*.tmp` 已在 .gitignore 里，但目录是用户的）。
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    path.with_file_name(name)
}

/// `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`。
///
/// 不用 `std::fs::rename`：它在 Windows 上**目标存在时直接失败**，
/// 而配置与状态文件几乎总是已存在的。
fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x0000_0001;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x0000_0008;

    // Rust 2024 起 extern 块本身要标 unsafe。
    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, new_name: *const u16, flags: u32) -> i32;
    }

    let from_w = wide(from);
    let to_w = wide(to);

    // SAFETY: 两个指针都指向本函数内、以 NUL 结尾的 UTF-16 缓冲，
    // 生命周期覆盖整个调用；Win32 只读它们，不保留引用。
    let ok = unsafe {
        MoveFileExW(
            from_w.as_ptr(),
            to_w.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };

    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// 转成以 NUL 结尾的 UTF-16，供 Win32 宽字符 API 使用。
fn wide(p: &Path) -> Vec<u16> {
    OsStr::new(p.as_os_str())
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}
