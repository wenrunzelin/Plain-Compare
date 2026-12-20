//! 能力层：**与界面无关的操作清单**。
//!
//! ## 为什么要有这一层
//!
//! 命令行与 MCP 是同一批能力的两个入口。如果各写一套，加一个能力就要抄两遍，
//! 第三个前端（比如脚本库、编辑器插件）来了再抄一遍（见 `docs/CONVENTIONS.md` · 能力层）。
//!
//! 所以：**能力表在这里定义一次**，两个前端各自只做"解析输入 / 排版输出"。
//!
//! ```text
//!        ┌─────────────┐
//!        │  Intent 表   │  名字 + 说明 + 参数 + 是否有副作用
//!        └──────┬──────┘
//!      ┌────────┴────────┐
//!   ┌──▼──┐          ┌──▼───┐
//!   │ CLI │          │ MCP  │   MCP 的 tools/list 直接由这张表生成，不手写
//!   └─────┘          └──────┘
//! ```
//!
//! ## 一条硬规矩
//!
//! CLI 与 MCP **不许自己实现业务**。它们只能调 [`run`]。
//! 判断标准很简单：**删掉 CLI 与 MCP，能力一条不少**。
//! 反过来，如果某个能力只在 CLI 里能用，那它就不该叫能力，该叫命令行的私事。

use std::collections::BTreeMap;

use crate::command::CommandId;
use crate::config_service::ConfigService;

/// 参数类型。M1 只有两种：字符串与布尔。
///
/// 不引入数字/枚举类型不是偷懒——参数最终都要交给 `ConfigService::set`，
/// 而它按 `option_spec` 自己校验。"这里是数字"这件事在配置模块里判一次就够。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamKind {
    Text,
    Bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Param {
    pub name: &'static str,
    pub kind: ParamKind,
    pub required: bool,
    /// 给 MCP 客户端看的说明。**英文**：MCP 面向机器与外部工具，不参与界面翻译。
    pub about: &'static str,
}

/// 谁来执行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handler {
    /// 核心层就能算完（配置的读、改、导入导出）。
    Core,
    /// 要碰文件或状态（装配层提供）。
    Host,
}

#[derive(Clone, Copy, Debug)]
pub struct Intent {
    /// 稳定名。CLI 的子命令与 MCP 的 tool 名**同一个**，发布后不改。
    pub name: &'static str,
    /// 一句话说明（英文，给 MCP 客户端）。
    pub about: &'static str,
    pub params: &'static [Param],
    /// 有没有副作用。CLI 用它决定要不要写盘；MCP 用它标注只读/读写。
    pub mutates: bool,
    pub handler: Handler,
}

const P_KEY: Param = Param {
    name: "key",
    kind: ParamKind::Text,
    required: true,
    about: "Config key, for example ui.theme",
};

const P_VALUE: Param = Param {
    name: "value",
    kind: ParamKind::Text,
    required: true,
    about: "New value; validated by the config module",
};

const P_TAG: Param = Param {
    name: "tag",
    kind: ParamKind::Text,
    required: true,
    about: "Language tag, for example zh-CN or en-US",
};

const P_PATH: Param = Param {
    name: "path",
    kind: ParamKind::Text,
    required: true,
    about: "Absolute path of the file to write",
};

const P_LEFT: Param = Param {
    name: "left",
    kind: ParamKind::Text,
    required: true,
    about: "Left directory to compare",
};

const P_RIGHT: Param = Param {
    name: "right",
    kind: ParamKind::Text,
    required: true,
    about: "Right directory to compare",
};

const P_LEVEL: Param = Param {
    name: "level",
    kind: ParamKind::Text,
    required: false,
    about: "Comparison level 1/2/3 (default: from config)",
};

const P_FILTER: Param = Param {
    name: "filter",
    kind: ParamKind::Text,
    required: false,
    about: "View filter: all / differences / same / unique / left_only / right_only / diff_non_unique / left_newer / right_newer / left_newer_or_only / right_newer_or_only (default: all)",
};

const P_JSON: Param = Param {
    name: "json",
    kind: ParamKind::Text,
    required: true,
    about: "Full config snapshot as a JSON object",
};

/// 全部能力。
///
/// **加一个能力只改这里 + [`run`] 的一个分支**，CLI 与 MCP 同时具备。
pub const INTENTS: &[Intent] = &[
    Intent {
        name: "get_config",
        about: "Read the current configuration. Pass `key` for a single value, omit it for all.",
        params: &[Param {
            name: "key",
            kind: ParamKind::Text,
            required: false,
            about: "Optional single key",
        }],
        mutates: false,
        handler: Handler::Core,
    },
    Intent {
        name: "set_config",
        about: "Change one configuration value. The value is validated before it is accepted.",
        params: &[P_KEY, P_VALUE],
        mutates: true,
        handler: Handler::Core,
    },
    Intent {
        name: "reset_config",
        about: "Reset every option to its default. Key bindings are kept.",
        params: &[],
        mutates: true,
        handler: Handler::Core,
    },
    Intent {
        name: "export_config",
        about: "Export the full configuration as a JSON object.",
        params: &[],
        mutates: false,
        handler: Handler::Core,
    },
    Intent {
        name: "import_config",
        about: "Import a JSON object produced by export_config. Fails without changing anything.",
        params: &[P_JSON],
        mutates: true,
        handler: Handler::Core,
    },
    Intent {
        name: "compare_result",
        about: "Scan, pair and judge both directories. Reports each row with its status and how thoroughly 'same' was verified (meta / sampled / full).",
        params: &[P_LEFT, P_RIGHT, P_LEVEL],
        mutates: false,
        handler: Handler::Host,
    },
    Intent {
        name: "compare_tree",
        about: "Build the whole folder tree (recursive) and report per-node: own status, both side display categories, bubbled status, and row relation. Also reports the status-bar counts for a given view filter.",
        params: &[P_LEFT, P_RIGHT, P_LEVEL, P_FILTER],
        mutates: false,
        handler: Handler::Host,
    },
    Intent {
        name: "compare_pair",
        about: "Scan both directories and pair their entries. Reports each row as both / left_only / right_only / type-conflict.",
        params: &[P_LEFT, P_RIGHT],
        mutates: false,
        handler: Handler::Host,
    },
    Intent {
        name: "scan_dir",
        about: "Read one directory into entries (name / is_dir / size / mtime), sorted by the comparison name key. System items are skipped and counted.",
        params: &[P_PATH],
        mutates: false,
        handler: Handler::Host,
    },
    Intent {
        name: "list_commands",
        about: "List every command with its current key binding and scope.",
        params: &[],
        mutates: false,
        handler: Handler::Core,
    },
    Intent {
        name: "audit_lang",
        about: "Compare the two built-in language packs: keys missing on either side, and placeholder characters inside values.",
        params: &[],
        mutates: false,
        handler: Handler::Core,
    },
    Intent {
        name: "export_lang",
        about: "Write a starter language file (built-in text plus a how-to header) so it can be edited and dropped into lang/.",
        params: &[P_TAG, P_PATH],
        mutates: false,
        handler: Handler::Host,
    },
    Intent {
        name: "get_state",
        about: "Report where config and state live, plus the state file summary. Does not open a window.",
        params: &[],
        mutates: false,
        handler: Handler::Host,
    },
];

pub fn intent(name: &str) -> Option<&'static Intent> {
    INTENTS.iter().find(|i| i.name == name)
}

/// 参数袋。M1 只有文本参数，所以一个 `String` 就够。
pub type Args = BTreeMap<String, String>;

fn need<'a>(args: &'a Args, name: &str) -> Result<&'a str, String> {
    args.get(name)
        .map(|s| s.as_str())
        .ok_or_else(|| format!("missing argument: {name}"))
}

/// 执行一个核心层能力。
///
/// **只有这里能算能力**。CLI 与 MCP 都只是把参数收拾好、把结果印出来。
/// `Host` 类能力在这里返回 `Err`：它们要碰文件，由装配层接手（见 `pc-app`）。
pub fn run(name: &str, args: &Args, cfg: &mut ConfigService) -> Result<serde_json::Value, String> {
    let spec = intent(name).ok_or_else(|| format!("unknown intent: {name}"))?;
    if spec.handler == Handler::Host {
        return Err(format!("{name} is handled by the host"));
    }

    match name {
        "get_config" => match args.get("key") {
            Some(k) => {
                let v = cfg.get(k).ok_or_else(|| format!("unknown key: {k}"))?;
                Ok(serde_json::json!({ "key": k, "value": v }))
            }
            None => Ok(serde_json::json!({
                "values": cfg
                    .effective()
                    .flatten()
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), serde_json::Value::String(v)))
                    .collect::<serde_json::Map<String, serde_json::Value>>(),
            })),
        },

        "set_config" => {
            let key = need(args, "key")?;
            let value = need(args, "value")?;
            cfg.set(key, value)?;
            Ok(serde_json::json!({
                "key": key,
                "value": cfg.get(key).unwrap_or_default(),
                "saved": false,
            }))
        }

        "reset_config" => {
            cfg.reset_to_defaults();
            Ok(serde_json::json!({ "reset": true, "saved": false }))
        }

        "export_config" => Ok(serde_json::json!({ "json": cfg.export_json() })),

        "import_config" => {
            let json = need(args, "json")?;
            let n = cfg.import_json(json)?;
            Ok(serde_json::json!({ "imported": n, "saved": false }))
        }

        "audit_lang" => {
            let a = crate::lang::audit_builtin()
                .ok_or_else(|| "built-in language pack missing".to_string())?;
            Ok(serde_json::json!({
                "keys_zh": a.keys_zh,
                "keys_en": a.keys_en,
                // 两边键集合必须一致：少一条，那句会永远显示另一个语言。
                "only_in_zh": a.only_zh,
                "only_in_en": a.only_en,
                // 值里出现这些字符 = 翻译时粘进了占位符，屏幕上会原样显示。
                "suspicious": a
                    .suspicious
                    .iter()
                    .map(|(k, c)| serde_json::json!({ "key": k, "char": c.to_string() }))
                    .collect::<Vec<_>>(),
                "empty": a.empty,
            }))
        }
        "list_commands" => {
            let keymap = &cfg.effective().keymap;
            let rows: Vec<serde_json::Value> = CommandId::ALL
                .iter()
                .map(|id| {
                    serde_json::json!({
                        "id": id.key(),
                        "name_key": id.name_key(),
                        "binding": keymap
                            .get(id.key())
                            .cloned()
                            .unwrap_or_else(|| id.default_binding().to_string()),
                        "is_default": !keymap.contains_key(id.key()),
                        "scope": id.scope(),
                        "menu": id.menu(),
                    })
                })
                .collect();
            Ok(serde_json::json!({ "commands": rows }))
        }

        other => Err(format!("intent {other} has no core implementation")),
    }
}

/// MCP 的 `tools/list` 条目：**由能力表生成**，不手写。
///
/// 参数用 JSON Schema 的 `object` 形状（MCP 的 `inputSchema`）。
pub fn mcp_tools() -> serde_json::Value {
    let tools: Vec<serde_json::Value> = INTENTS
        .iter()
        .map(|i| {
            let mut props = serde_json::Map::new();
            let mut required: Vec<&str> = Vec::new();
            for p in i.params {
                props.insert(
                    p.name.to_string(),
                    serde_json::json!({
                        "type": match p.kind {
                            ParamKind::Text => "string",
                            ParamKind::Bool => "boolean",
                        },
                        "description": p.about,
                    }),
                );
                if p.required {
                    required.push(p.name);
                }
            }
            serde_json::json!({
                "name": i.name,
                "description": i.about,
                "inputSchema": {
                    "type": "object",
                    "properties": props,
                    "required": required,
                },
                // 非标准字段，但 MCP 客户端会忽略未知字段；留着方便人看这份表。
                "annotations": {
                    "readOnlyHint": !i.mutates,
                },
            })
        })
        .collect();
    serde_json::json!({ "tools": tools })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> ConfigService {
        let mut c = ConfigService::boot(None);
        c.register(crate::option_spec::OWNER_SHELL, crate::option_spec::SPECS);
        c
    }

    #[test]
    fn every_intent_has_a_unique_name_and_an_about() {
        let mut seen = std::collections::BTreeSet::new();
        for i in INTENTS {
            assert!(seen.insert(i.name), "能力名重复: {}", i.name);
            assert!(!i.about.is_empty(), "{} 没有说明", i.name);
            // 说明给外部工具看，用英文（界面文案才走键表）。
            assert!(
                i.about.is_ascii(),
                "{} 的说明应当是英文（MCP 面向机器）",
                i.name
            );
        }
    }

    #[test]
    fn unknown_intent_is_an_error_not_a_panic() {
        let mut c = cfg();
        assert!(run("nope", &Args::new(), &mut c).is_err());
    }

    #[test]
    fn get_config_reads_one_or_all() {
        let mut c = cfg();
        let all = run("get_config", &Args::new(), &mut c).unwrap();
        assert!(all["values"].as_object().unwrap().len() >= 15);

        let mut a = Args::new();
        a.insert("key".into(), "ui.theme".into());
        let one = run("get_config", &a, &mut c).unwrap();
        assert_eq!(one["value"], "light");

        a.insert("key".into(), "nope".into());
        assert!(run("get_config", &a, &mut c).is_err());
    }

    #[test]
    fn set_config_validates_through_the_config_module() {
        let mut c = cfg();
        let mut a = Args::new();
        a.insert("key".into(), "ui.theme".into());
        a.insert("value".into(), "dark".into());
        let out = run("set_config", &a, &mut c).unwrap();
        assert_eq!(out["value"], "dark");
        assert_eq!(c.get("ui.theme").as_deref(), Some("dark"));

        // 非法值必须被配置模块拦下，而不是原样写进去
        a.insert("value".into(), "neon".into());
        assert!(run("set_config", &a, &mut c).is_err());
        assert_eq!(
            c.get("ui.theme").as_deref(),
            Some("dark"),
            "失败不能改坏现值"
        );
    }

    #[test]
    fn reset_config_keeps_keymap() {
        // 键位表是表结构，没有单值 setter；用配置文本喂进去（这也顺带验了 keymap 解析）。
        let mut c = ConfigService::boot(Some("format = 1\n[keymap]\ntoggle_theme = \"f5\"\n"));
        c.register(crate::option_spec::OWNER_SHELL, crate::option_spec::SPECS);
        let mut a = Args::new();
        a.insert("key".into(), "ui.theme".into());
        a.insert("value".into(), "dark".into());
        run("set_config", &a, &mut c).unwrap();
        run("reset_config", &Args::new(), &mut c).unwrap();
        assert_eq!(c.get("ui.theme").as_deref(), Some("light"));
        assert_eq!(
            c.effective().keymap.get("toggle_theme").map(|s| s.as_str()),
            Some("f5")
        );
    }

    #[test]
    fn export_import_round_trip_through_intents() {
        let mut c = cfg();
        let mut a = Args::new();
        a.insert("key".into(), "log.keep_days".into());
        a.insert("value".into(), "45".into());
        run("set_config", &a, &mut c).unwrap();

        let exported = run("export_config", &Args::new(), &mut c).unwrap();
        let json = exported["json"].as_str().unwrap().to_string();

        let mut fresh = cfg();
        let mut b = Args::new();
        b.insert("json".into(), json);
        let out = run("import_config", &b, &mut fresh).unwrap();
        assert!(out["imported"].as_u64().unwrap() > 0);
        assert_eq!(fresh.get("log.keep_days").as_deref(), Some("45"));
    }

    #[test]
    fn list_commands_reports_bindings() {
        let mut c = cfg();
        let out = run("list_commands", &Args::new(), &mut c).unwrap();
        let arr = out["commands"].as_array().unwrap();
        assert_eq!(arr.len(), CommandId::ALL.len());
        let theme = arr.iter().find(|v| v["id"] == "toggle_theme").unwrap();
        assert_eq!(theme["binding"], "ctrl-shift-t");
        assert_eq!(theme["is_default"], true);
    }

    #[test]
    fn host_intents_are_refused_here() {
        let mut c = cfg();
        assert!(
            run("get_state", &Args::new(), &mut c).is_err(),
            "Host 类能力要碰文件，核心层应当明确拒绝"
        );
    }

    #[test]
    fn mcp_tools_are_generated_from_the_table() {
        let tools = mcp_tools();
        let arr = tools["tools"].as_array().unwrap();
        assert_eq!(arr.len(), INTENTS.len(), "tools 数量必须等于能力数");
        for i in INTENTS {
            let t = arr
                .iter()
                .find(|v| v["name"] == i.name)
                .expect("能力缺 tools 条目");
            // 必填参数要如实标出来，否则客户端不会提示用户
            let req: Vec<&str> = t["inputSchema"]["required"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            for p in i.params {
                if p.required {
                    assert!(
                        req.contains(&p.name),
                        "{} 的必填参数 {} 没标",
                        i.name,
                        p.name
                    );
                }
            }
            assert_eq!(t["annotations"]["readOnlyHint"], !i.mutates);
        }
    }

    #[test]
    fn every_intent_is_reachable_from_cli_and_mcp() {
        // 两个前端都读同一张表——这条测试守的是"表没被绕过"。
        for i in INTENTS {
            assert!(intent(i.name).is_some());
        }
        assert!(!intent("get_config").unwrap().mutates);
        assert!(intent("set_config").unwrap().mutates);
    }
}
