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

/// 用户数据目录：**配置、现场、历史都放这里**，不放 exe 旁边。
///
/// 为什么必须搬出来（2026-11-04，搭档实报）：
/// 这些文件原来写在 `exe` 同级目录——开发期就是 `target/debug/`。
/// 于是 **`cargo clean`、换 debug/release、以及"收工时清场"都会把它们一起删掉**，
/// 用户保存的会话与自动保存历史全没了，每轮测试都要重新选目录。
/// 旧栈不会丢，就是因为它把数据写在用户目录。
///
/// 顺序：
/// 1. `PC_DATA_DIR`（判据与"便携模式"用：一个环境变量就把现场隔开）；
/// 2. `%APPDATA%\PlainCompare`（漫游：换机器也带着配置与会话走）；
/// 3. 兜底 exe 目录（连 APPDATA 都取不到的极端环境，总比不能启动强）。
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("PC_DATA_DIR") {
        let dir = PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&dir);
        return dir;
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let dir = PathBuf::from(appdata).join("PlainCompare");
        let _ = std::fs::create_dir_all(&dir);
        return dir;
    }
    exe_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// 把旧位置（exe 同级）的用户数据搬到新位置。**只搬不删**。
///
/// 只搬 `config.toml` 与 `state.json`：前者是设置，后者就是会话栈与历史——
/// 这两样才是"丢了要重做一遍"的东西。日志与归档不搬（它们是只增的，用户不会丢工作）。
///
/// 目标已存在就不动：以用户目录里的为准，避免每次启动都用旧的把新的盖回去。
pub fn migrate_legacy_files(exe_dir: &Path, data_dir: &Path) {
    if exe_dir == data_dir {
        return;
    }
    for name in ["config.toml", "state.json"] {
        let from = exe_dir.join(name);
        let to = data_dir.join(name);
        if from.is_file() && !to.exists() {
            let _ = std::fs::copy(&from, &to);
        }
    }
}

/// 原子写：先写 `<name>.tmp` 并落盘，再一次性替换目标。
///
/// 为什么不能"截断原文件再写"：写到一半断电或崩溃会留下半个文件，
/// 而 `state.json` 半截就等于把历史丢了（见 `docs/CONVENTIONS.md` · 启动时序）。
pub fn atomic_write(path: &Path, contents: &str) -> io::Result<()> {
    let tmp = tmp_path(path);
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(contents.as_bytes())?;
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
