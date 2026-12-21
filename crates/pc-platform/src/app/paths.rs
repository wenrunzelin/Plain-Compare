//! 本产品的路径目录策略（从 `foundation/paths.rs` 拆出，2026-12-20）。
//!
//! 原子写/`exe_dir` 等通用原语仍在 `foundation/paths.rs`；这里只放
//! 「数据放哪（`%APPDATA%\PlainCompare` / `PC_DATA_DIR`）」与旧位置迁移。

use std::path::{Path, PathBuf};

use crate::foundation::paths::exe_dir;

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

/// 安装目录 exe 旁的 `resources\about`（关于页材料：帮助/许可/第三方 PDF 与两张收款码）。
///
/// 开发运行时靠把 `resources/about` 复制到 exe 同级来命中；找不到时由界面报「文件缺失」。
pub fn about_dir() -> PathBuf {
    exe_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("resources")
        .join("about")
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
