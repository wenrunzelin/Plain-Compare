//! MCP 前端：stdio 上的 JSON-RPC 2.0，按 MCP 的 `tools/*` 协议说话。
//!
//! ## 只实现最小可用的一组
//!
//! `initialize` / `tools/list` / `tools/call`。**不做** resources、prompts、sampling、
//! 通知流——那些等 M5 有真实比较任务时再说（里程碑记录 S13 的"范围之外"）。
//!
//! ## 为什么 tools 列表不手写
//!
//! 由 `pc_core::intent::INTENTS` 生成。加一个能力，CLI 与 MCP 同时具备；
//! 手写的话两处会慢慢漂，最后变成"命令行能干、AI 干不了"。
//!
//! ## 协议要点（朴素实现就够）
//!
//! - 一行一条 JSON（不是 Content-Length 分帧）；
//! - 每条请求都要回一条响应，`id` 原样带回；
//! - 通知（没有 `id`）不回响应；
//! - `tools/call` 的结果包成 `content: [{type:"text", text:"<json>"}]`，
//!   工具自己失败时 `isError: true` 而不是 JSON-RPC error——这样客户端能把
//!   "工具说不行"和"协议出错"分开显示。

use std::io::{BufRead, Write};
use std::path::Path;

use pc_core::intent::{self, Args, Handler};

use super::cli;

/// MCP 服务主循环。读到 EOF 就退出。
pub fn serve(exe_dir: &Path) -> Result<(), String> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();

    for line in stdin.lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        let req: serde_json::Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                // 连 JSON 都不是：能回就回，回不了就跳过（不能因为一行坏数据退出）。
                let _ = writeln!(
                    stdout,
                    "{}",
                    serde_json::json!({
                        "jsonrpc": "2.0", "id": serde_json::Value::Null,
                        "error": { "code": -32700, "message": format!("parse error: {e}") }
                    })
                );
                let _ = stdout.flush();
                continue;
            }
        };

        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or(serde_json::json!({}));

        let reply = handle(exe_dir, method, &params);

        // 通知没有 id：不回。
        if id.is_none() {
            continue;
        }
        let body = match reply {
            Ok(result) => serde_json::json!({
                "jsonrpc": "2.0", "id": id, "result": result
            }),
            Err((code, message)) => serde_json::json!({
                "jsonrpc": "2.0", "id": id,
                "error": { "code": code, "message": message }
            }),
        };
        writeln!(stdout, "{body}").map_err(|e| e.to_string())?;
        stdout.flush().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 处理一条请求。错误用 `(JSON-RPC code, message)`。
fn handle(
    exe_dir: &Path,
    method: &str,
    params: &serde_json::Value,
) -> Result<serde_json::Value, (i32, String)> {
    match method {
        "initialize" => Ok(serde_json::json!({
            "protocolVersion": "2024-11-05",
            "capabilities": { "tools": {} },
            "serverInfo": {
                "name": "plain-compare",
                "version": env!("CARGO_PKG_VERSION"),
            },
        })),

        // 客户端确认初始化完成，不需要回内容
        "notifications/initialized" => Ok(serde_json::json!({})),

        // 有些客户端先问 ping
        "ping" => Ok(serde_json::json!({})),

        "tools/list" => Ok(intent::mcp_tools()),

        "tools/call" => {
            let name = params
                .get("name")
                .and_then(|v| v.as_str())
                .ok_or((-32602, "missing tool name".to_string()))?;
            let args = parse_args(params.get("arguments"));

            match dispatch(exe_dir, name, &args) {
                Ok(v) => {
                    let text = serde_json::to_string_pretty(&v).unwrap_or_else(|_| "{}".into());
                    Ok(serde_json::json!({
                        "content": [{ "type": "text", "text": text }],
                        "isError": false,
                    }))
                }
                // 工具自己失败：用 isError 而不是 JSON-RPC error，
                // 客户端才能把"工具说不行"和"协议出错"分开显示。
                Err(e) => Ok(serde_json::json!({
                    "content": [{ "type": "text", "text": e }],
                    "isError": true,
                })),
            }
        }

        other => Err((-32601, format!("method not found: {other}"))),
    }
}

/// MCP 的 `arguments` 是个对象，值可能是字符串/数字/布尔。
fn parse_args(v: Option<&serde_json::Value>) -> Args {
    let mut out = Args::new();
    if let Some(obj) = v.and_then(|v| v.as_object()) {
        for (k, val) in obj {
            let s = match val {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Bool(b) => b.to_string(),
                serde_json::Value::Number(n) => n.to_string(),
                // 复合值原样给（`import_config` 的 json 参数就是整份对象）
                other => other.to_string(),
            };
            out.insert(k.clone(), s);
        }
    }
    out
}

/// **两个前端共用的分发**：核心层算，Host 类由装配层补，最后按需写盘。
pub fn dispatch(exe_dir: &Path, name: &str, args: &Args) -> Result<serde_json::Value, String> {
    let spec = intent::intent(name).ok_or_else(|| {
        format!(
            "unknown intent: {name}（可用: {}）",
            intent::INTENTS
                .iter()
                .map(|i| i.name)
                .collect::<Vec<_>>()
                .join(" / ")
        )
    })?;

    let mut cfg = cli::boot_config(exe_dir);

    let mut out = if spec.handler == Handler::Host {
        host_intent(exe_dir, name, cfg.effective(), args)?
    } else {
        intent::run(name, args, &mut cfg)?
    };

    // 有副作用才写盘。写盘失败要如实报——用户以为改了、其实没落盘最难查。
    if spec.mutates {
        cli::save_config(exe_dir, &cfg)?;
        if let Some(obj) = out.as_object_mut() {
            obj.insert("saved".to_string(), serde_json::json!(true));
        }
    }
    Ok(out)
}

/// 需要碰文件的能力（`get_state`）。
///
/// 放在装配层而不是 core：core 不碰磁盘（见 `docs/CONVENTIONS.md` · 谁碰磁盘）。
fn host_intent(
    exe_dir: &Path,
    name: &str,
    settings: &pc_core::Settings,
    args: &Args,
) -> Result<serde_json::Value, String> {
    match name {
        // 导出一份初始语言文件：内置原文 + 用法头。**不放进 lang/**，
        // 因为放进去就会被程序当成"用户覆盖"，以后内置文案升级全看不见——
        // 什么时候放进 lang/ 是用户自己的决定（导出结果里写清了放哪）。
        "export_lang" => {
            let tag = args
                .get("tag")
                .ok_or_else(|| "missing argument: tag".to_string())?;
            let path = args
                .get("path")
                .ok_or_else(|| "missing argument: path".to_string())?;
            let text = pc_core::lang::export_text(tag)
                .ok_or_else(|| format!("unknown language tag: {tag}"))?;
            pc_platform::atomic_write(Path::new(path), &text).map_err(|e| e.to_string())?;
            let (map, issues) = pc_core::lang::parse(&text);
            Ok(serde_json::json!({
                "tag": tag,
                "path": path,
                "keys": map.len(),
                "bytes": text.len(),
                // 头部注释里带了中文；解析器会跳过注释行，这里报 0 才对。
                "parse_issues": issues.len(),
            }))
        }
        "get_state" => {
            let state_path = exe_dir.join("state.json");
            let summary = match pc_platform::config_io::read(&state_path) {
                Ok(Some(text)) => match serde_json::from_str::<serde_json::Value>(&text) {
                    Ok(v) => serde_json::json!({
                        "window": v.get("window").cloned().unwrap_or(serde_json::Value::Null),
                        "sessions": v
                            .get("sessions")
                            .and_then(|s| s.as_array())
                            .map(|a| a.len())
                            .unwrap_or(0),
                        "views": v.get("views").cloned().unwrap_or(serde_json::Value::Null),
                    }),
                    // 损坏的现场不该让能力调用失败：报告"有文件但读不懂"本身就是有用的信息。
                    Err(e) => serde_json::json!({ "unreadable": e.to_string() }),
                },
                Ok(None) => serde_json::json!({ "absent": true }),
                Err(e) => serde_json::json!({ "read_error": e.to_string() }),
            };
            Ok(serde_json::json!({
                "exe_dir": exe_dir.display().to_string(),
                "config_path": exe_dir.join("config.toml").display().to_string(),
                "state_path": state_path.display().to_string(),
                // 报的是**实际在用**的目录（用户改过就是改过的那个）。
                "log_dir": crate::resolve_log_dir(&settings.log.dir, exe_dir)
                    .0
                    .display()
                    .to_string(),
                "log_keep_days": settings.log.keep_days,
                "state": summary,
            }))
        }
        other => Err(format!("host intent not implemented: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_reports_tools_capability() {
        let r = handle(Path::new("."), "initialize", &serde_json::json!({})).unwrap();
        assert_eq!(r["protocolVersion"], "2024-11-05");
        assert!(r["capabilities"]["tools"].is_object());
        assert_eq!(r["serverInfo"]["name"], "plain-compare");
    }

    #[test]
    fn tools_list_matches_the_intent_table() {
        let r = handle(Path::new("."), "tools/list", &serde_json::json!({})).unwrap();
        assert_eq!(
            r["tools"].as_array().unwrap().len(),
            intent::INTENTS.len(),
            "tools 必须由能力表生成，不多不少"
        );
    }

    #[test]
    fn unknown_method_is_a_protocol_error() {
        let e = handle(Path::new("."), "nope", &serde_json::json!({})).unwrap_err();
        assert_eq!(e.0, -32601);
    }

    #[test]
    fn tool_call_without_name_is_rejected() {
        let e = handle(Path::new("."), "tools/call", &serde_json::json!({})).unwrap_err();
        assert_eq!(e.0, -32602);
    }

    #[test]
    fn arguments_accept_strings_numbers_and_bools() {
        let a = parse_args(Some(&serde_json::json!({
            "key": "ui.theme",
            "n": 3,
            "b": true
        })));
        assert_eq!(a.get("key").map(|s| s.as_str()), Some("ui.theme"));
        assert_eq!(a.get("n").map(|s| s.as_str()), Some("3"));
        assert_eq!(a.get("b").map(|s| s.as_str()), Some("true"));
    }
}
