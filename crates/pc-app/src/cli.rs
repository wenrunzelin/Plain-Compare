//! 命令行前端：**只是能力层的薄壳**。
//!
//! 它做三件事：把 `--key value` 收成参数袋、调 `pc_core::intent::run`、把结果印成 JSON。
//! 不含任何业务判断——删掉它，能力一条不少（只剩 MCP 一个入口）。
//!
//! 为什么要有 CLI（见 `docs/CONVENTIONS.md` · 能力层）：
//! - 脚本能改配置、能读状态，不必开窗口；
//! - 排障时"一条命令看当前配置"，比翻文件快；
//! - 与 MCP 共用同一张能力表，加能力不用写两遍。

use std::path::Path;

use pc_core::config_service::ConfigService;
use pc_core::intent::{self, Args};
use pc_platform::config_io;
use pc_platform::paths::atomic_write;

use super::mcp;

/// 执行一次 CLI 调用。`argv` 形如 `["get_config", "--key", "ui.theme"]`。
pub fn run(exe_dir: &Path, argv: &[String]) -> Result<(), String> {
    let name = argv
        .first()
        .ok_or_else(|| format!("用法: --cli <能力> [--参数 值]（能力: {}）", names()))?;

    let mut args = Args::new();
    let mut it = argv[1..].iter();
    while let Some(flag) = it.next() {
        let key = flag
            .strip_prefix("--")
            .ok_or_else(|| format!("参数要写成 --名字 值，收到: {flag}"))?;
        let value = it
            .next()
            .ok_or_else(|| format!("--{key} 后面缺值"))?;
        args.insert(key.to_string(), value.clone());
    }

    let out = mcp::dispatch(exe_dir, name, &args)?;
    let text = serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?;
    println!("{text}");
    Ok(())
}

/// 能力名列表，拼在用法提示里。
fn names() -> String {
    intent::INTENTS
        .iter()
        .map(|i| i.name)
        .collect::<Vec<_>>()
        .join(" / ")
}

/// 启动配置模块（与 GUI 同一条 boot 路径）。
///
/// CLI 与 MCP 都要用：**同一套默认、同一套校验**，不会出现"命令行认的值界面不认"。
pub fn boot_config(exe_dir: &Path) -> ConfigService {
    let path = exe_dir.join("config.toml");
    let text = config_io::read(&path).ok().flatten();
    let mut cfg = ConfigService::boot(text.as_deref());
    cfg.register(
        pc_core::option_spec::OWNER_SHELL,
        pc_core::option_spec::SPECS,
    );
    cfg
}

/// 有副作用的调用结束后写盘。
///
/// 模板取**当前文件**，保住用户手写的注释与自定义段；文件读不了才退回内置模板。
pub fn save_config(exe_dir: &Path, cfg: &ConfigService) -> Result<(), String> {
    let path = exe_dir.join("config.toml");
    let template =
        std::fs::read_to_string(&path).unwrap_or_else(|_| pc_core::config::default_template());
    let text = cfg.save_text(&template);
    atomic_write(&path, &text).map_err(|e| e.to_string())
}
