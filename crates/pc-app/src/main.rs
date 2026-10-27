//! pc-app · 装配层
//!
//! 读配置 → 建主题 → 注入视图 → 跑事件循环。**只有装配与生命周期，不含任何判定。**
//!
//! ⚠ 本 crate 不许 `use gpui`（护栏 G-4）：不靠自觉，靠依赖表里没有 gpui。
//! 开窗点唯一在 `pc_ui::run()`。一旦这里能碰 gpui，绘制逻辑就会顺着「反正也能用」
//! 渗进装配层——而 G-4 是全工程唯一由编译器强制的红线，开口子等于放弃它。

mod cli;
mod mcp;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use pc_core::command::CommandId;
use pc_core::config::default_template;
use pc_core::state::StateDoc;
use pc_core::{
    ConfigService, DiagEvent, ErrCode, LangPack, Level, LogPort, LogRegistry, Settings,
};
use pc_platform::LogSink;
use pc_platform::config_io;
use pc_platform::AppLog;

const APP_NAME: &str = "Plain Compare";

/// 用法说明。
///
/// ⚠ 这里是欠账：最终要走 `t(Key)`（S6 建文案层）。护栏 G-3 现在是提示级，
/// 会把这几行中文数进去——那是如实计数，不是漏报。
const HELP: &str = "\
用法: plaincompare [选项]

无界面模式（不开窗口，给脚本与 AI 工具用）:
  --cli <能力> [--参数 值] 执行一次能力并把结果打成 JSON，成功退出码 0、失败 2
                        能力: get_config / set_config / reset_config /
                              export_config / import_config / list_commands / get_state
  --mcp                 在 stdio 上说 MCP（JSON-RPC 2.0），供 AI 工具调用；
                        tools 列表由同一张能力表生成，与 --cli 一一对应

界面模式（默认）:
  --dump-state <文件>   把当前视图状态写成 JSON 后退出（可测性钩子）
  --diag-dispatch <命令> 启动后程序化分发一次该命令（验证 keymap -> action 通路）
  --diag-task <次数>     启动后自动跑一次压力任务（验证进度、取消、界面不卡）
  --diag-cancel-after <毫秒> 配合 --diag-task，跑这么多毫秒后自动取消
  --diag-panic          故意触发一次 panic，用于验证崩溃记录（仅调试版）
  --version, -V         打印版本
  --help, -h            打印本帮助";

fn main() -> ExitCode {
    // ⚠ 崩溃记录必须早于任何可能 panic 的代码——包括参数解析。
    // 装晚了就会出现"启动就崩、什么都没留下"的最坏情况。
    let exe_dir = pc_platform::exe_dir().unwrap_or_else(|_| PathBuf::from("."));
    pc_platform::crash::install(exe_dir.join("Logs"));

    match run(exe_dir) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("{}: {}", APP_NAME, msg);
            ExitCode::from(2)
        }
    }
}

fn run(exe_dir: PathBuf) -> Result<(), String> {
    let mut dump_state_to: Option<PathBuf> = None;
    let mut diag_dispatch: Option<CommandId> = None;
    let mut diag_task: Option<u64> = None;
    let mut diag_cancel_after_ms: Option<u64> = None;
    let mut diag_log_flood: Option<u64> = None;

    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--dump-state" => {
                // ⚠ 必须给输出文件。旧栈的实测后果：不给的话下一个参数会被当成文件名，
                // 于是生成一个名叫 `--no-lang-dialog` 的垃圾文件。
                let p = it.next().ok_or("--dump-state 需要一个输出文件路径")?;
                dump_state_to = Some(PathBuf::from(p));
            }
            // 命令行模式：不开窗口，把能力跑完就退出。
            // 剩下的参数全部交给 cli 模块（它自己解析 `--key value`）。
            "--cli" => {
                let rest: Vec<String> = it.by_ref().collect();
                return cli::run(&exe_dir, &rest);
            }
            // MCP：stdio 上的 JSON-RPC，长驻到 stdin 关闭。
            "--mcp" => {
                return mcp::serve(&exe_dir);
            }
            "--version" | "-V" => {
                println!("{} {}", APP_NAME, env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            // 程序化分发一次命令。用途：验证「keymap 匹配出来的 action 能被执行到」
            // 这一段——键盘输入层在自动化环境里无法合成（见 S8 记录），
            // 但 action 之后的所有环节都能被它覆盖。
            "--diag-dispatch" => {
                let v = it.next().ok_or("--diag-dispatch 需要一个命令名")?;
                diag_dispatch = CommandId::from_key(&v);
                if diag_dispatch.is_none() {
                    return Err(format!("未知命令名：{}", v));
                }
            }
            // 诊断：跑一次压力任务。验证三条判据（能报进度 / 能取消 / 界面不卡）。
            "--diag-task" => {
                let v = it.next().ok_or("--diag-task 需要一个次数")?;
                diag_task = Some(v.parse::<u64>().map_err(|e| format!("次数不是数字：{e}"))?);
            }
            "--diag-cancel-after" => {
                let v = it.next().ok_or("--diag-cancel-after 需要毫秒数")?;
                diag_cancel_after_ms =
                    Some(v.parse::<u64>().map_err(|e| format!("毫秒不是数字：{e}"))?);
            }
            // 诊断：灌一批未登记的高频事件，验证白名单真的拦得住。
            "--diag-log-flood" => {
                let v = it.next().ok_or("--diag-log-flood 需要一个次数")?;
                diag_log_flood = Some(v.parse::<u64>().map_err(|e| format!("次数不是数字：{e}"))?);
            }
            // 仅供诊断：验证崩溃记录能生成。release 版不编译这个分支，
            // 所以用户拿到的包里不存在"一条命令就能让它崩"的入口。
            #[cfg(debug_assertions)]
            "--diag-panic" => {
                panic!("diagnostic panic triggered by --diag-panic");
            }
            "--help" | "-h" => {
                println!("{}", HELP);
                return Ok(());
            }
            other => return Err(format!("未知参数：{}（--help 看用法）", other)),
        }
    }

    // 便携定位：配置、状态、日志全在 exe 旁边。不写注册表、不写用户目录，
    // 这样"复制整个目录"就是迁移。
    let log = AppLog::new(exe_dir.join("Logs"));

    let mode = if dump_state_to.is_some() { "dump" } else { "gui" };
    let started = DiagEvent::new(
        Level::Info,
        format!("start version={} mode={}", env!("CARGO_PKG_VERSION"), mode),
    );
    // 日志是诊断手段，不该成为新的失败点：写不进去就退到 stderr，继续启动。
    match log.append(&started) {
        // 把日志的**绝对路径**写进去：不然用户报"日志里没看到"时，
        // 第一件事永远是互相确认"你看的是哪个文件"（实测就是这么绕了一圈）。
        Ok(path) => {
            let _ = log.append(&DiagEvent::new(
                Level::Info,
                format!("log file {}", path.display()),
            ));
        }
        Err(e) => eprintln!("{}: 日志写入失败（继续运行）：{}", APP_NAME, e),
    }

    // ⚠ 必须在建主窗口之前读完：主题决定窗口首帧的颜色，
    // 读晚了会先闪一帧默认色（见 `docs/CONVENTIONS.md` · 启动时序）。
    let config_path = exe_dir.join("config.toml");
    let config = load_config(&config_path, &log);
    // 之后所有取配置都经 `config.effective()`，写经 `config.set()`。
    let settings = config.effective().clone();

    // 老版本生成的 config.toml 里没有新加的段（比如 `[log.sources]`），
    // 缺少的项会**静默用默认值**——用户打开文件看不见这一项，也就无从改起。
    // 这里如实说一声，而不是替他改文件（改用户的配置比不提示更糟）。
    if let Ok(text) = std::fs::read_to_string(&config_path) {
        if !text.contains("[log.sources]") {
            let _ = log.append(&DiagEvent::new(
                Level::Info,
                "config.toml has no [log.sources]; using built-in defaults (delete the file to regenerate)"
                    .to_string(),
            ));
        }
    }
    let lang = load_lang(&exe_dir, &settings.ui.language, &log);

    // 现场也在开窗之前读：窗口位置只能在建窗时给，事后挪窗口会闪一下。
    let state_path = exe_dir.join("state.json");
    let mut state = load_state(&state_path, &log);

    // 屏幕外校正（见 `docs/CONVENTIONS.md` · 屏幕外校正）：拔掉副屏之后，
    // 上次记的位置可能完全落在不存在的区域里——窗口"打开了"但用户永远看不到。
    let monitors = pc_platform::monitors::logical_monitors();
    let (window, fixes) = state.window.corrected(&monitors);
    state.window = window;
    for f in &fixes {
        let _ = log.append(
            &DiagEvent::new(
                Level::Warn,
                format!("state fixed {}: {} -> {}", f.key, f.from, f.to),
            )
            .with_code(ErrCode::StateOutOfRange {
                key: f.key.clone(),
            }),
        );
    }

    // dump 是**只读探针**：不能落 state。
    // 否则每跑一次 `--dump-state`，用户真实的窗口现场就被探针开的那一份覆盖了。
    let persist = dump_state_to.is_none();

    // 日志出口：登记表 + 落盘。
    //
    // 三条边界，各管一段：
    // - **模块**（ui）只描述发生了什么，发 `LogEvent`，不判断值不值得记；
    // - **登记表**决定记不记——它是"哪些来源写日志"的唯一出处；
    // - **装配层**（这里）把用户配置翻成登记表。这是产品决策，一眼能看全。
    //
    // 为什么配置能管这件事：日志多还是少是**用户的主意**（他要不要留鼠标轨迹），
    // 按 `docs/CONVENTIONS.md` 归 `config.toml`。程序记性（窗口位置等）才归 `state.json`。
    let mut registry = LogRegistry::new();
    for (key, level_key) in &settings.log.sources {
        // `off` 由 `level_from_key` 返回 None = 不登记 = 不记。
        // 显式写 off 比删掉那一行好：下次打开配置还看得见这条曾经存在。
        if let Some(level) = pc_core::log_reg::level_from_key(level_key) {
            registry.register_key(key.clone(), level);
        }
    }
    let sink = std::rc::Rc::new(LogSink::new(AppLog::new(exe_dir.join("Logs")), registry));
    let log_port: std::rc::Rc<dyn LogPort> = sink.clone();

    // 写回配置：ui 不碰磁盘（见 `docs/CONVENTIONS.md` · 谁碰磁盘），落盘只在这里发生。
    //
    // 模板取**当前文件**而不是内置模板：用户手加的注释和自定义项都保住。
    // 文件读不了才退回内置模板——那种情况下能写出一个正确的配置比保注释重要。
    let save_path = config_path.clone();
    let save_config: std::rc::Rc<dyn Fn(&Settings) -> Result<(), String>> =
        std::rc::Rc::new(move |s: &Settings| {
            let template = std::fs::read_to_string(&save_path)
                .unwrap_or_else(|_| pc_core::config::default_template());
            let text = pc_core::option_spec::to_toml(s, &template);
            pc_platform::atomic_write(&save_path, &text).map_err(|e| e.to_string())
        });

    // 重载语言包：改语言必须整包换掉，只改 tag 会留一半旧文案。
    // 与启动时同一个加载函数，外部 `lang/<tag>.lang` 也照样生效。
    let reload_dir = exe_dir.clone();
    let reload_lang: std::rc::Rc<dyn Fn(&str) -> LangPack> = std::rc::Rc::new(move |tag: &str| {
        let l = AppLog::new(reload_dir.join("Logs"));
        load_lang(&reload_dir, tag, &l)
    });

    let outcome = pc_ui::run(pc_ui::StartupOptions {
        title: APP_NAME,
        config: config.clone(),
        lang,
        dump_state_to,
        diag_dispatch,
        diag_task,
        diag_cancel_after_ms,
        diag_log_flood,
        state,
        persist,
        log: Some(log_port),
        save_config: Some(save_config),
        load_lang: Some(reload_lang),
    });

    // ⚠ 不再在这里补写 `outcome.events`：事件在发生的那一刻已由 sink 写过一遍，
    // 这里再写就是**同一件事两行日志**。`events` 保留只为 dump 里的轨迹。

    if let Some(doc) = outcome.state {
        save_state(&state_path, &doc, &log);
    }
    Ok(())
}

/// 读状态。**四种结局都不许让程序打不开。**
///
/// | 情况 | 处理 |
/// |---|---|
/// | 文件不存在 | 用默认现场（首次运行），等退出时才写 |
/// | 读不了（权限/占用） | 用默认现场，日志记 Error |
/// | 解析失败 / 版本过高 | 原文件改名 `*.corrupt-<时间戳>` 留档，重建默认，日志记 Error |
/// | 值越界 | 夹回并留痕（`PC-E005`），不静默 |
///
/// 与 config 的同一条规矩：**损坏不静默、也不销毁**。状态丢了历史就没了，
/// 所以留档之后立刻重建——否则用户下次打开目录发现文件消失，会以为程序把现场吞了。
fn load_state(path: &Path, log: &AppLog) -> StateDoc {
    let path_str = path.display().to_string();

    match config_io::read(path) {
        Err(e) => {
            let _ = log.append(
                &DiagEvent::new(Level::Error, format!("state read failed: {e}"))
                    .with_code(ErrCode::PathUnreadable {
                        path: path_str.clone(),
                    }),
            );
            StateDoc::default()
        }

        Ok(None) => {
            // 首次运行。这里不写文件：写入统一发生在退出时，
            // 免得"启动就写一次、退出又写一次"，白白多一次磁盘操作。
            let _ = log.append(&DiagEvent::new(Level::Info, "state absent, first run"));
            StateDoc::default()
        }

        Ok(Some(text)) => match pc_core::state::parse(&text) {
            Ok((doc, repairs)) => {
                for r in &repairs {
                    let _ = log.append(
                        &DiagEvent::new(
                            Level::Warn,
                            format!("state repaired {}: {} -> {}", r.key, r.from, r.to),
                        )
                        .with_code(ErrCode::StateOutOfRange { key: r.key.clone() }),
                    );
                }
                doc
            }
            Err(e) => {
                let parked = config_io::park_corrupt(path);
                let detail = match &parked {
                    Ok(p) => format!("state corrupt ({e}), parked as {}", p.display()),
                    Err(pe) => format!("state corrupt ({e}), park failed: {pe}"),
                };
                let _ = log.append(
                    &DiagEvent::new(Level::Error, detail).with_code(e.err_code(&path_str)),
                );

                if parked.is_ok() {
                    let fresh = StateDoc::default();
                    if let Ok(text) = pc_core::state::to_json(&fresh) {
                        let _ = pc_platform::atomic_write(path, &text);
                    }
                }
                StateDoc::default()
            }
        },
    }
}

/// 退出时落盘。失败只记日志：现场存不下来是遗憾，不该变成"关不掉"。
fn save_state(path: &Path, doc: &StateDoc, log: &AppLog) {
    let path_str = path.display().to_string();
    let text = match pc_core::state::to_json(doc) {
        Ok(t) => t,
        Err(e) => {
            let _ = log.append(&DiagEvent::new(
                Level::Warn,
                format!("state serialize failed: {e}"),
            ));
            return;
        }
    };

    match pc_platform::atomic_write(path, &text) {
        Ok(()) => {
            let _ = log.append(&DiagEvent::new(
                Level::Info,
                format!(
                    "state saved window={}x{}@{},{} maximized={} sessions={} bytes={}",
                    doc.window.width,
                    doc.window.height,
                    doc.window.x,
                    doc.window.y,
                    doc.window.maximized,
                    doc.sessions.len(),
                    text.len()
                ),
            ));
        }
        Err(e) => {
            let _ = log.append(
                &DiagEvent::new(Level::Warn, format!("state write failed: {e}"))
                    .with_code(ErrCode::StateWrite {
                        path: path_str.clone(),
                    }),
            );
        }
    }
}

/// 加载语言包：内置打底，exe 旁 `lang/<tag>.lang` 覆盖。
///
/// 三条都不许让程序打不开：读不了用内置、语言代码不认识退回 zh-CN、
/// 某一行写坏就跳过那一行。语言是显示问题，不是启动问题。
fn load_lang(exe_dir: &Path, requested: &str, log: &AppLog) -> LangPack {
    let path = exe_dir.join("lang").join(format!("{requested}.lang"));

    let external = match config_io::read(&path) {
        Ok(v) => v,
        Err(e) => {
            // 读不了（权限/占用）不是"没有"——记一条，但继续用内置。
            let _ = log.append(&DiagEvent::new(
                Level::Warn,
                format!("lang read failed: {e} path={}", path.display()),
            ));
            None
        }
    };

    let (pack, report) = pc_core::lang::load(requested, external.as_deref());

    if report.fell_back {
        let _ = log.append(
            &DiagEvent::new(
                Level::Warn,
                format!(
                    "lang {} not builtin, fell back to {}",
                    report.requested, report.resolved
                ),
            )
            .with_code(ErrCode::LangMissing {
                tag: report.requested.clone(),
            }),
        );
    }

    for issue in &report.issues {
        let _ = log.append(&DiagEvent::new(
            Level::Warn,
            format!("lang {:?} at line {}", issue.kind, issue.line),
        ));
    }

    let _ = log.append(&DiagEvent::new(
        Level::Info,
        format!(
            "lang tag={} entries={} external={}",
            report.resolved, report.entries, report.external_used
        ),
    ));

    pack
}

/// 读配置。**三种结局都不许让程序打不开。**
///
/// | 情况 | 处理 |
/// |---|---|
/// | 文件不存在 | 写默认模板，用默认值（首次运行） |
/// | 读不了（权限/占用） | 用默认值，日志记 Error |
/// | 解析失败 | 原文件改名 `*.corrupt-<时间戳>` 留档，用默认值继续 |
/// | 值超范围 | 夹回合法值，日志记 Warn 与 `PC-E004` |
///
/// 为什么损坏不重建：损坏的文件是排障线索，删掉就永远不知道原来写了什么。
fn load_config(path: &Path, log: &AppLog) -> ConfigService {
    let path_str = path.display().to_string();

    // 读文件这一步只有装配层能做（core 不碰磁盘）。
    // 拿到内容之后，"读得懂吗、缺项怎么办、越界夹不夹"全交给配置模块判定——
    // 这样"配置坏了"只有一套说法，不会 app 一套、界面一套。
    let text = match config_io::read(path) {
        Err(e) => {
            let mut cfg = ConfigService::boot(None);
            cfg.mark("read-failed", e.to_string());
            let _ = log.append(
                &DiagEvent::new(Level::Error, format!("config read failed: {e}")).with_code(
                    ErrCode::ConfigParse {
                        path: path_str.clone(),
                    },
                ),
            );
            cfg.register(pc_core::option_spec::OWNER_SHELL, pc_core::option_spec::SPECS);
            return cfg;
        }
        Ok(None) => {
            // 首次运行：写一份带注释的模板，用户打开就能看见有哪些项、怎么改。
            match pc_platform::atomic_write(path, &default_template()) {
                Ok(()) => {
                    let _ = log.append(&DiagEvent::new(Level::Info, "config created from template"));
                }
                Err(e) => {
                    // 写不了也要能启动：只读目录里跑程序是合法场景。
                    let _ = log.append(
                        &DiagEvent::new(Level::Warn, format!("config write failed: {e}"))
                            .with_code(ErrCode::ConfigWrite {
                                path: path_str.clone(),
                            }),
                    );
                }
            }
            let mut cfg = ConfigService::boot(None);
            cfg.register(pc_core::option_spec::OWNER_SHELL, pc_core::option_spec::SPECS);
            return cfg;
        }
        Ok(Some(t)) => t,
    };

    let mut cfg = ConfigService::boot(Some(&text));

    if let Some(err) = cfg.parse_error().map(|s| s.to_string()) {
        let parked = config_io::park_corrupt(path);
        let detail = match &parked {
            Ok(p) => format!("config corrupt, parked as {}", p.display()),
            // 连改名都失败：文件留在原地，下次启动会再报一次。
            // 这比静默覆盖安全——至少用户的原始内容还在。
            Err(pe) => format!("config corrupt, park failed: {pe}"),
        };
        cfg.mark("parked", detail.clone());
        let _ = log.append(
            &DiagEvent::new(Level::Error, format!("{detail} ({err})"))
                .with_code(ErrCode::ConfigParse {
                    path: path_str.clone(),
                }),
        );

        // 留档之后立刻重建一份默认配置。
        // 不重建的话，用户下次打开目录会发现 config.toml 消失了，
        // 以为程序把配置吞了——留档是给排障用的，不该制造新的困惑。
        if parked.is_ok() {
            if let Err(we) = pc_platform::atomic_write(path, &default_template()) {
                let _ = log.append(
                    &DiagEvent::new(Level::Warn, format!("config rebuild failed: {we}")).with_code(
                        ErrCode::ConfigWrite {
                            path: path_str.clone(),
                        },
                    ),
                );
            }
        }
    }

    // 启动记事统一从配置模块取：夹取、缺项、解析失败都在这儿，
    // 别再让 app 自己判断一遍"哪些算异常"。
    for n in cfg.notes() {
        let level = if n.kind == "clamped" { Level::Warn } else { Level::Info };
        let _ = log.append(&DiagEvent::new(level, format!("config {}: {}", n.kind, n.detail)));
    }

    cfg.register(pc_core::option_spec::OWNER_SHELL, pc_core::option_spec::SPECS);
    cfg
}
