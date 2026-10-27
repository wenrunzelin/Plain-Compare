//! pc-ui · 像素与控件层
//!
//! **唯一允许 `use gpui` 的 crate。** 这条不是约定，是依赖表决定的。
//!
//! 全工程的「唯一入口」都在这一层：
//!
//! - 唯一取色点：`theme.color(Role::X)`
//! - 唯一取字号点：`theme.font_size(FontRole::X)`
//! - 唯一取尺寸点：`metrics.*`
//! - 唯一文案渲染点：`i18n.t(keys::X)`
//! - 唯一开窗点：`run()`
//! - 唯一命令表：`commands::CommandTable`（菜单与快捷键都读它）
//! - 视图状态快照：`DumpState`

// 宏展开深度：`div()` 的长链 + `#[test]` 累积到默认上限（128）会报
// `recursion limit reached while expanding #[test]`，与代码本身无关。
#![recursion_limit = "512"]

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
mod empty_page;
mod menu_bar;
// 呈现表：八页、每页有哪些项、每项用什么控件（装修模块的事，见 §9.12）。
pub mod option_view;
// 选项窗口：独立窗口，不是遮罩。
mod options_window;

use gpui::*;
use pc_core::cancel::{CancelToken, TaskStatus};
use pc_core::command::{CommandId, ModuleKind, SCOPE_ROOT};
use pc_core::session::{SessionChange, SessionTable};
use pc_core::lang::{keys, LangPack};
use pc_core::a11y::{AccessNode, AccessRole, AccessState, AccessTree};
use pc_core::dragdrop::{DropRecord, DropTargetSpec, DropTargets, PayloadKind};
use pc_core::icon::Icon;
use pc_core::prompt::{PromptButton, PromptRequest};
use pc_core::state::{SavedSession, StateDoc, WindowState};
use pc_core::log_reg::level_key;
use pc_core::{ConfigService, DumpState, FontRole, Level, LogEvent, LogPort, LogSource, Role, ScaleFactor, Settings};
use pc_core::{Actor, EmitOutcome};

/// 视图 id 与列名。**按名字不按序号**——序号会随列增删漂移。
const VIEW_COMMAND_LIST: &str = "command_list";
const COL_NAME: &str = "name";

/// 整个窗口是一个投放目标。M2 之后文件夹页、文本页各登记自己的。
const WINDOW_DROP_TARGET: &str = "window";

/// 本模块的日志来源：**控件名**而不是事件名。
///
/// 筛选是按控件做的（拖放要记、鼠标移动不记），同一控件的不同事件
/// 用 `LogEvent::kind` 再分一层。两级都不够的话说明事件粒度已经失控了。
const SRC_DROP: LogSource = LogSource::new("shell", "drop");
const SRC_PROMPT: LogSource = LogSource::new("shell", "prompt");
/// 选项界面：改了哪些配置项。**默认登记**（见 `config.toml [log.sources]`），
/// 因为"用户改了什么"和"他拖了什么"同属要能复述的事实。
const SRC_OPTIONS: LogSource = LogSource::new("shell", "options");
/// 噪音来源：只在 `--diag-log-flood` 里用到，**默认不登记**，永远不进日志。
#[allow(dead_code)]
const SRC_MOUSE: LogSource = LogSource::new("shell", "mouse");

mod commands;
mod i18n;
mod metrics;
mod theme;

use commands::{OpenOptions, ScopeRegistry, ShowPrompt, ToggleLanguage, ToggleTheme};
pub use commands::CommandTable;
pub use option_view::Widget;
// 导出给集成测试：键盘事件在自动化环境里合成不出来，逐键逻辑必须能脱离界面验证。
pub use options_window::{edit_key, EditAction};
pub use i18n::I18n;
pub use metrics::{Density, Metrics};
pub use theme::Theme;

/// 一次运行的产出。
///
/// 两样东西分开：`state` 是现场（要落盘），`events` 是**要写进日志的事实**
/// （拖进来几个文件、提示框点了哪个按钮）。
///
/// 为什么事件不在这里直接写日志：`docs/CONVENTIONS.md` 规定 ui 不碰文件。
/// ui 只负责"发生了什么"，落盘由装配层做——这样"写失败怎么办"只有一个地方要想。
#[derive(Default)]
pub struct RunOutcome {
    pub state: Option<StateDoc>,
    pub events: Vec<String>,
}

/// 启动参数。**不含任何框架类型**——这是装配层能拿到的全部入口信息。
pub struct StartupOptions {
    pub title: &'static str,
    /// 配置模块（唯一入口）。
    ///
    /// 界面只拿它读值与请求写，不自己解析 config.toml，也不自己判断合法性。
    pub config: ConfigService,
    pub lang: LangPack,
    pub dump_state_to: Option<PathBuf>,
    /// 诊断：启动后先程序化分发一次该命令，用来验证
    /// 「keymap -> action -> 命令执行」这一段通路（跳过键盘输入层）。
    pub diag_dispatch: Option<CommandId>,
    /// 诊断：启动后自动跑一次压力任务（次数）。验证"能报进度、能取消、界面不卡"。
    pub diag_task: Option<u64>,
    /// 诊断：跑任务后多少毫秒自动取消。验证取消时延。
    pub diag_cancel_after_ms: Option<u64>,
    /// 诊断：发多少条**未登记**的高频事件（模拟鼠标移动）。
    ///
    /// 用来证明"白名单真的拦得住"：这些事件一条都不该进日志，
    /// 但 `filtered` 计数必须等于这个数——否则"没记"可能只是"没发"。
    pub diag_log_flood: Option<u64>,
    /// 上次的程序现场（窗口位置、会话栈、视图现场）。
    pub state: StateDoc,
    /// 退出时是否回传现场。
    ///
    /// **dump 模式必须为 false**：探针不能改变被测对象。否则每跑一次
    /// `--dump-state`，用户真实的窗口现场就被探针开的那一份覆盖掉了。
    pub persist: bool,
    /// 写回配置。ui 不碰磁盘，落盘由装配层做（见 `docs/CONVENTIONS.md` · 谁碰磁盘）。
    pub save_config: Option<Rc<dyn Fn(&Settings) -> Result<(), String>>>,
    /// 重新加载语言包。改语言必须**整包换掉**，不能只改一个 tag。
    pub load_lang: Option<Rc<dyn Fn(&str) -> LangPack>>,
    /// 日志出口。
    ///
    /// ui 只做一件事：把"发生了什么"描述成 [`LogEvent`] 送出去。
    /// **记不记由出口决定**——它持有登记表，也由装配层按用户配置装好。
    /// 界面里不许出现 `if 值得记 { ... }`：那个判断一旦散落在这里，
    /// 改策略要动十处，而且每处都得先知道"日志量会不会爆"。
    pub log: Option<Rc<dyn LogPort>>,
}

/// 日志写入的异常。正常运行时是 `None`。
///
/// 两种都要显示在界面上：日志是排障依据，用户打不开主文件却没人告诉他，
/// 唯一的结论就是"程序没记"。
///
/// 注意 `EmitOutcome::Filtered` **不在**这里——"这条不该记"是策略生效，
/// 不是异常。把筛选结果当错误显示，等于把正常变噪音。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LogProblem {
    /// 主文件被占用，记录改写到备用文件（含备用文件路径）。
    AltPath(String),
    /// 连备用文件都写不进去（含技术详情）。
    Failed(String),
}

/// 启动应用，开主窗口。
///
/// 返回**退出时的程序现场**（`persist` 为 false 时返回 `None`）。
/// 落盘由装配层负责：ui 只产出数据，"写失败怎么办"只有一个地方要想
/// （见 `docs/CONVENTIONS.md` · 谁碰磁盘）。
pub fn run(opts: StartupOptions) -> RunOutcome {
    let StartupOptions {
        title,
        config,
        lang,
        dump_state_to,
        diag_dispatch,
        diag_task,
        diag_cancel_after_ms,
        diag_log_flood,
        state,
        persist,
        log,
        save_config,
        load_lang,
    } = opts;

    // 关窗那一刻把现场与事件放进这个槽，事件循环结束后交回装配层。
    let outcome: Rc<RefCell<Option<RunOutcome>>> = Rc::new(RefCell::new(None));
    let outcome_in = outcome.clone();

    Application::new().run(move |cx: &mut App| {
        // 作用域登记表必须先装：任何 global 查询都依赖它，漏了会 panic。
        ScopeRegistry::install(cx);

        let theme = Theme::from_settings(config.effective());
        let metrics = Metrics::new(
            &theme,
            Density::from_name(&config.effective().ui.density),
        );
        let table = CommandTable::build(&config.effective().keymap);

        // 键位在这里一次性绑好。改动 `[keymap]` 后重启即生效；
        // 真正的"改完立刻生效"要等命令系统接上配置监听（S10 之后）。
        cx.bind_keys(table.key_bindings());

        let state_for_view = state.clone();
        let view = cx.new(|cx| {
            // Shell 作为协调者，在这里**恢复会话栈**并把结果转告命令模块。
            // 会话本身不知道命令模块存在——这条边界是两级协调的第一级。
            let mut sessions = SessionTable::new();
            // 按上次的顺序重新进栈（由底到顶）。不认识的模块名在 core 的
            // clamp 里已经被丢掉，这里拿到的都是认识的。
            for saved in &state_for_view.sessions {
                if let Some(module) = ModuleKind::from_key(&saved.module) {
                    let (_id, change) = sessions.push(module);
                    if let Some(change) = change.as_ref() {
                        apply_session_change(cx, change);
                    }
                }
            }
            // 上次是空栈（停在主页）就保持空：不凭空造一个会话出来，
            // 否则"把会话全关了"这件事下次启动就不算数了。
            Shell::new(
                sessions,
                state_for_view.clone(),
                log.clone(),
                save_config.clone(),
                load_lang.clone(),
                cx.focus_handle(),
                title,
                theme,
                metrics,
                config.clone(),
                lang,
                table,
            )
        });

        // 动作处理器：**App 级**，这是本项目当前唯一走通的路径。
        //
        // 两条试过但不行的路：
        // - `div().on_action(...)`（元素级）：只在「焦点元素的 dispatch 路径」上触发，
        //   而焦点在 entity、没绑到那个 div 上，action 落进空处。
        // - `Context::on_action(...)`（窗口级）：写在 render 里会 panic，
        //   因为它在首帧 render 中途去取 dispatch_tree 的活动节点，那时还没建立。
        //
        // ⚠ 已知限制：App 级是全进程共享的。**多开会话时**每个窗口各注册一份，
        // 一次按键会让所有窗口的处理器都跑。届时需要在 handler 里判断
        // "这个 action 属于哪个会话"——登记表已按 (会话, 类别) 存好了，
        // 缺的是"哪个会话此刻是活动窗口"这一条信息（gpui 侧拿）。
        // 单窗口阶段无歧义，先以可用为先。
        let view_for_theme = view.clone();
        cx.on_action(move |_: &ToggleTheme, cx: &mut App| {
            view_for_theme.update(cx, |this, cx| {
                if ScopeRegistry::allows(cx, this.sessions.active(), CommandId::ToggleTheme) {
                    this.run_command(CommandId::ToggleTheme, cx);
                    cx.notify();
                }
            });
        });
        let view_for_lang = view.clone();
        cx.on_action(move |_: &ToggleLanguage, cx: &mut App| {
            view_for_lang.update(cx, |this, cx| {
                if ScopeRegistry::allows(cx, this.sessions.active(), CommandId::ToggleLanguage) {
                    this.run_command(CommandId::ToggleLanguage, cx);
                    cx.notify();
                }
            });
        });

        // 上次的现场（逻辑像素）→ 物理像素：gpui 的 `px()` 是物理像素。
        // 存逻辑像素是因为 DPI 一变物理像素就变，而用户眼里的"这个窗口多大"不变。
        let scale = ScaleFactor::new(pc_platform::dpi::system_scale());
        let sc = scale.value();
        let restore = Bounds {
            origin: point(px((state.window.x as f32) * sc), px((state.window.y as f32) * sc)),
            size: size(
                px((state.window.width as f32) * sc),
                px((state.window.height as f32) * sc),
            ),
        };
        let open_bounds = if state.window.maximized {
            // Maximized 变体里的矩形是**恢复尺寸**，不是最大化尺寸——
            // 所以这里仍要传上次的普通尺寸，否则取消最大化后会变成满屏。
            WindowBounds::Maximized(restore)
        } else {
            WindowBounds::Windowed(restore)
        };

        // 提示基座的最小通路：菜单/快捷键 → action → 打开一个确认框。
        let view_for_prompt = view.clone();
        cx.on_action(move |_: &ShowPrompt, cx: &mut App| {
            view_for_prompt.update(cx, |this, cx| {
                if ScopeRegistry::allows(cx, this.sessions.active(), CommandId::ShowPrompt) {
                    this.run_command(CommandId::ShowPrompt, cx);
                    cx.notify();
                }
            });
        });

        let options = WindowOptions {
            window_bounds: Some(open_bounds),
            titlebar: Some(TitlebarOptions {
                title: Some("Plain Compare".into()),
                ..Default::default()
            }),
            ..Default::default()
        };

        let window_view = view.clone();
        let focus = view.read(cx).focus_handle.clone();
        cx.open_window(options, move |window, cx| {
            // 焦点必须显式给根视图：gpui 不会自动聚焦，
            // 拿不到焦点时按键事件根本不会分发到这里（表现是"快捷键没反应"）。
            window.focus(&focus);
            // 开窗这一刻就挂上尺寸观察：关窗回调拿不到 Window，
            // 所以要一路记下来，不能等关窗再取。
            window_view.update(cx, |shell, cx| shell.attach_window(window, cx));
            window_view
        })
        .expect("打开主窗口失败");

        // 诊断噪音：先灌一批**未登记**的高频事件，再看 dump 里 filtered 的计数。
        // 放在 dump 之前，这样同一次运行里就能同时验"拦住了"和"计数对得上"。
        if let Some(n) = diag_log_flood {
            let v = view.clone();
            cx.defer(move |cx| {
                v.update(cx, |shell, _| {
                    for _ in 0..n {
                        shell.emit(LogEvent::new(
                            SRC_MOUSE,
                            Actor::System,
                            Level::Debug,
                            "moved",
                        ));
                    }
                });
            });
        }

        // dump 与诊断分发都要等窗口渲染过一帧再执行：
        // dispatch_tree 是首次 render 时建立的，提前 dispatch 会 unwrap None 而 panic。
        if let Some(path) = dump_state_to.clone() {
            let view_for_dump = view.clone();
            // 等首帧渲染完再 dump：窗口一建就 dump 会读到还没登记完的状态。
            cx.defer(move |cx| {
                write_dump(&view_for_dump, cx, path.as_path());
                cx.quit();
            });
            return;
        }

        cx.activate(true);

        // 诊断分发：激活**之后**、下一帧执行。
        // gpui 只在活动窗口的分发树上找节点，而激活是异步的——
        // 同一帧内 dispatch 会静默落空（实测 dump 模式下永远不生效，就是这么来的）。
        if let Some(total) = diag_task {
            let v = view.clone();
            cx.defer(move |cx| {
                v.update(cx, |shell, cx| {
                    shell.start_stress_task(cx, total, diag_cancel_after_ms);
                });
            });
        }

        if let Some(id) = diag_dispatch {
            cx.defer(move |cx| match id {
                CommandId::ToggleTheme => cx.dispatch_action(&ToggleTheme),
                CommandId::ToggleLanguage => cx.dispatch_action(&ToggleLanguage),
                CommandId::ShowPrompt => cx.dispatch_action(&ShowPrompt),
                CommandId::OpenOptions => cx.dispatch_action(&OpenOptions),
            });
        }

        // 关窗时收现场。注册点必须在这里（一次性），不能放 render：
        // render 每次重绘都跑一遍，会把同一个回调注册成一堆。
        //
        // 用强引用而不是 weak：关窗时根视图可能已被丢弃，weak 升不上来就什么都存不下，
        // 而这个回调是记录窗口尺寸的最后一次机会。
        {
            let shell = view.clone();
            let slot = outcome_in;
            cx.on_window_closed(move |cx: &mut App| {
                let (state, events) = {
                    let s = shell.read(cx);
                    // 事件无论如何都要带回去（要写日志）；现场只在 GUI 模式下落盘。
                    (persist.then(|| s.build_state_doc()), s.events.clone())
                };
                *slot.borrow_mut() = Some(RunOutcome { state, events });
            })
            // ⚠ 必须 detach：Subscription 一被丢弃就自动注销，
            // 直接丢掉返回值等于"注册了一个立刻被取消的回调"，
            // 表现是关窗时什么都没存下（编译器用 must_use 提示了这一点）。
            .detach();
        }
    });

    outcome.borrow_mut().take().unwrap_or_default()
}

/// 把会话变更转告命令模块。
///
/// **只有 Shell 调它**——会话本身不认识 `ScopeRegistry`。
/// 这条边界让命令模块与会话彻底解耦：将来换命令实现、或把会话挪到别的 crate，
/// 会话那边一行都不用改。
fn apply_session_change(cx: &mut App, change: &SessionChange) {
    match change {
        SessionChange::Registered { id, scope } => {
            ScopeRegistry::claim(cx, *id, scope);
        }
        SessionChange::Moved { id, from, to } => {
            // 先撤旧的再登新的：反了会有一瞬间两个模块都活着，
            // 那一瞬间里两组命令都能响应。
            if *from != SCOPE_ROOT {
                ScopeRegistry::release(cx, *id, from);
            }
            if *to != SCOPE_ROOT {
                ScopeRegistry::claim(cx, *id, to);
            }
        }
        SessionChange::Forgotten { id } => {
            // 会话整个关掉：命令模块那边一并清干净，免得菜单里留一条点不动的项。
            ScopeRegistry::forget_session(cx, *id);
        }
    }
}

/// 把 app 元信息、视图快照、配置、DPI 合成一份 JSON 写出去。
fn write_dump(view: &Entity<Shell>, cx: &mut App, path: &Path) {
    let mut doc = serde_json::Map::new();

    doc.insert(
        "app".to_string(),
        serde_json::json!({
            "name": "Plain Compare",
            "version": env!("CARGO_PKG_VERSION"),
        }),
    );

    let dpi = pc_platform::dpi::system_dpi();
    let scale = ScaleFactor::new(pc_platform::dpi::system_scale());
    doc.insert(
        "dpi".to_string(),
        serde_json::json!({
            "system_dpi": dpi,
            "scale": scale.value(),
            "percent": scale.percent(),
        }),
    );

    // 当前活动页：页面主动登记的结果，按会话分开。
    // 菜单过滤与快捷键判定都用它；多开时每个会话各有一份。
    let session = view.read(cx).sessions.active();
    doc.insert(
        "scope".to_string(),
        serde_json::json!({
            "session": session.raw(),
            "sessions_registered": ScopeRegistry::session_count(cx),
            "active": ScopeRegistry::current(cx, session),
            "available": CommandId::ALL
                .iter()
                .map(|id| {
                    (
                        id.key().to_string(),
                        serde_json::Value::Bool(ScopeRegistry::allows(cx, session, *id)),
                    )
                })
                .collect::<serde_json::Map<String, serde_json::Value>>(),
        }),
    );

    doc.insert("window".to_string(), view.read(cx).dump_window());
    doc.insert("views".to_string(), view.read(cx).dump_views());

    // 键位探针：直接问 gpui 自己的 keymap「这个按键能匹配到几条绑定」。
    //
    // 这是 S8 想验却验不了的那一段——合成按键进不到 gpui，只能靠人手按。
    // `all_bindings_for_input` 不看上下文、只看按键序列，正好用来回答
    // 「按键到底有没有进 keymap」这个二分问题：0 命中 = 没注册进去，
    // 有命中 = 注册了，问题在后面的分发或焦点。
    let probes: Vec<serde_json::Value> = {
        let s = view.read(cx);
        let mut v: Vec<serde_json::Value> = s
            .commands
            .rows()
            .iter()
            .map(|row| {
                let keys: Vec<Keystroke> = Keystroke::parse(&row.binding).ok().into_iter().collect();
                serde_json::json!({
                    "command": row.id.key(),
                    "binding": row.binding,
                    "parsed": !keys.is_empty(),
                    "hits": cx.all_bindings_for_input(&keys).len(),
                })
            })
            .collect();
        // 负向对照：一个肯定没人绑过的键。它必须 0 命中——
        // 否则说明探针本身在乱报，那"有命中"也就证明不了任何事。
        let bogus: Vec<Keystroke> = Keystroke::parse("ctrl-shift-f12")
            .ok()
            .into_iter()
            .collect();
        v.push(serde_json::json!({
            "command": "(control)",
            "binding": "ctrl-shift-f12",
            "parsed": true,
            "hits": cx.all_bindings_for_input(&bogus).len(),
        }));
        v
    };
    doc.insert("keymap".to_string(), serde_json::Value::Array(probes));

    // 运行时键盘上下文栈。
    //
    // ⚠ 只能在**首帧之后**取：`context_stack()` 要读 `rendered_frame.dispatch_tree`，
    // 在 render 中途调用会撞 `assertion failed: !self.nodes.is_empty()`
    // （实测崩过一次）。dump 是在 `cx.defer` 里跑的，那时首帧已完成。
    //
    // 这回答的是"快捷键为什么不生效"的二分问题：
    // 栈里有 `root` → 上下文没问题，断点在别处；栈为空 → 焦点没落到带 key_context 的元素上。
    let stack: Vec<String> = cx
        .windows()
        .into_iter()
        .next()
        .and_then(|h| {
            h.update(cx, |_view, window, _cx| {
                window
                    .context_stack()
                    .iter()
                    .filter_map(|c| c.primary().map(|e| e.key.to_string()))
                    .collect::<Vec<String>>()
            })
            .ok()
        })
        .unwrap_or_default();
    doc.insert("key_context".to_string(), serde_json::json!(stack));

    doc.insert("view".to_string(), view.read(cx).dump_state());

    let mut cfg = serde_json::Map::new();
    for (k, v) in view.read(cx).settings().flatten() {
        cfg.insert(k.to_string(), serde_json::Value::String(v));
    }
    doc.insert("config".to_string(), serde_json::Value::Object(cfg));

    let text = serde_json::to_string_pretty(&serde_json::Value::Object(doc))
        .unwrap_or_else(|e| format!("{{\"error\":\"serialize failed: {e}}}"));

    if let Err(e) = pc_platform::atomic_write(path, &text) {
        eprintln!("dump 写入失败：{e}");
    }
}

/// 估算文字宽度（逻辑像素）。用途只有一个：证明"切换语言后宽度重算了"。
///
/// 真实测量要字体引擎，而 `&mut Window` 只在 render 里拿得到；
/// 表格控件接 `window.text_system()` 时会替换掉这个函数。
fn estimate_width(text: &str, size: f32) -> f32 {
    text.chars()
        .map(|c| if is_wide(c) { size } else { size * 0.55 })
        .sum()
}

fn is_wide(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115F
        | 0x2E80..=0x303E
        | 0x3041..=0x33FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
    )
}

/// 根视图。七次演进都服务于「地基验证」：
/// S1 开窗 → S2 可断言 → S3 配置 → S4 Role → S5 Metrics → S6 键表
/// → S8 命令表驱动菜单与快捷键。
///
/// # 职责边界（防臃肿的判据）
///
/// 它是**协调者**，不是"什么都管"。允许做的只有四件：
///
/// 1. **持有会话栈**，并把它同步给命令作用域（`apply_session_change` 是唯一写入口）；
/// 2. **按登记表转发消息**：命令登记、日志事件、拖放投放——转达，不筛选；
/// 3. **渲染当前页面**（M1 只有空态页，M2 之后页面自己渲染、这里只放容器）；
/// 4. **把用户动作翻译成命令**（点击/快捷键 → `CommandId` → 执行）。
///
/// 明确**不许**做的事，每一条都对应一种膨胀：
///
/// - 判断"这条日志该不该记"——那是日志模块的事（`LogPort` 持有登记表）；
/// - 判断"这个按键该给哪个页面"——那是页面自己登记的（`ScopeRegistry`）；
/// - 拼用户可见的句子——那是键表的事（§9.7）；
/// - 直接读盘/写盘——那是平台层的事（§九）；
/// - 页面内部的具体逻辑（同步滚动、日志联动）——那是模块自己的第二级协调。
///
/// 加需求时先问一句："这件事属于上面四条里的哪一条？"答不上来，
/// 就说明它该落在别处——写进 `Shell` 只会让它变成下一个庞然大物。
pub struct Shell {
    theme: Theme,
    metrics: Metrics,
    title: SharedString,
    /// 配置模块。写只走 `self.config.set()`，读走 `self.settings()` 快照。
    config: ConfigService,
    i18n: I18n,
    commands: CommandTable,
    /// 长任务状态。进度与取消按钮都读它。
    task: TaskStatus,
    /// 正在跑的任务的取消信号；没有任务时为 `None`。
    ///
    /// 存它是因为取消按钮要拿到"当前这一份"的旗，而任务自己也要在
    /// 每批之后检查**同一面**旗——两边拿到的必须是同一个 `Arc`。
    task_token: Option<CancelToken>,
    /// 本窗口的会话表。
    ///
    /// **Shell 负责会话生死**，会话自己不认识命令模块。
    /// 见 `pc_core::session` 的两级协调说明。
    sessions: SessionTable,
    /// 上次的程序现场。
    ///
    /// 视图现场（列宽）从这里读；窗口尺寸在运行时一路更新回去。
    /// 退出时整份重算交回装配层落盘——ui 自己不写文件。
    state: StateDoc,
    /// 当前打开的提示。`None` = 没有提示。
    ///
    /// 只存**一个**：同时弹两个对话框在交互上是错的（用户不知道该回答哪个）。
    /// 后来的请求覆盖前面的，这是刻意的——覆盖比排队更符合"用户又点了一次"的直觉。
    prompt: Option<PromptRequest>,
    /// 投放目标登记表。M1 只登记窗口一个。
    targets: DropTargets,
    /// 最近一次投放。界面据此显示，dump 据此断言。
    last_drop: Option<DropRecord>,
    /// 发生过的事件（拖放、提示结果）。
    events: Vec<String>,
    /// 日志出口。有它时每条事件**立刻**送出去，由它决定写不写。
    sink: Option<Rc<dyn LogPort>>,
    /// 最近一次写日志遇到的问题。`None` = 一切正常。
    ///
    /// 存在的理由：用户打开主日志看不见新记录时，第一反应是"功能没生效"。
    /// 把"被占用、写到别处了"或"写不进去"直接摆到界面上，他就不用猜。
    log_problem: Option<LogProblem>,
    /// 无障碍树。在 render 里重建（依赖当前可见命令）。
    access: Option<AccessTree>,
    /// 键盘焦点句柄。
    ///
    /// ⚠ 没有它，快捷键事件到不了这个视图——表现是"绑定明明配了，按下去没反应"。
    /// gpui 不会自动聚焦根视图，必须在开窗时显式 `window.focus()`。
    focus_handle: FocusHandle,
    /// 展开中的菜单组。`None` = 菜单栏收起。
    menu_open: Option<&'static str>,
    /// 界面字体族。`config.toml` 的 `ui.font_ui_family`，默认跟随系统 UI 字体。
    ///
    /// 为什么不放进 `Theme`：字体族是**用户配置**，不是主题令牌——切浅色/深色不该改字体。
    /// 放 Theme 还会让它失去 `Copy`，牵连十几处传参。
    ui_family: SharedString,
    /// 内容字体族（表格、树、多行编辑框）。规划里"内容字体按控件类型分"就是这一项。
    content_family: SharedString,
    /// 内容字号。与界面字号分开：看数据的人常把内容调大、界面不动。
    content_size: f32,
    /// 写回配置的通道（装配层给）。
    save_config: Option<Rc<dyn Fn(&Settings) -> Result<(), String>>>,
    /// 重载语言包的通道（装配层给）。
    load_lang: Option<Rc<dyn Fn(&str) -> LangPack>>,
}

/// 从配置算出的字体三件套。
///
/// `font_unified` 勾上时，内容字体族与内容字号都跟界面走——这是**用户的偷懒开关**，
/// 不是程序的推断：他要一套字体就一套。
struct Fonts {
    ui_family: SharedString,
    content_family: SharedString,
    content_size: f32,
}

impl Fonts {
    fn from_settings(s: &Settings) -> Self {
        let ui_family: SharedString = s.ui.font_ui_family.clone().into();
        let unified = s.ui.font_unified;
        Self {
            content_family: if unified {
                ui_family.clone()
            } else {
                s.ui.font_content_family.clone().into()
            },
            content_size: if unified {
                s.ui.font_ui_size as f32
            } else {
                s.ui.font_content_size as f32
            },
            ui_family,
        }
    }
}

impl Shell {
    // ===== 分区索引（判断"某个方法该不该在这儿"用这张表）=====
    //
    // Shell 的身份是**三合一**，不是纯路由器。纯路由器只转发，
    // 而它还要"开窗、记现场、管会话生死"——那是宿主才做的事。
    //
    // A. 宿主（必须做，谁也不能替）
    //    new / attach_window / capture_bounds / build_state_doc / focus_handle
    //    render（渲染**当前页的容器**，M2 之后页面自己渲染）
    //
    // B. 仲裁（决定"谁在前台""谁登记了什么"，但不替谁干活）
    //    run_command（把用户意图翻成命令）· 作用域判定走 ScopeRegistry
    //    日志登记表在 LogPort 里，这里只转发
    //
    // C. 传令（转达，不筛选、不改写语义）
    //    emit（日志事件）· on_files_dropped（拖放）· resolve_prompt（提示结果）
    //
    // D. 借住（M1 的空态验证页内容）
    //    **已搬到 `empty_page.rs`**（2026-10-27）：任务演示、提示演示、图标条、
    //    dump 素材、列宽，14 个方法整块移出。本 impl 块里不再有 D。
    //    剩下的三处调用（run_command → open_prompt_demo、render → task_row /
    //    column_width）就是 M2 全部要改的地方。
    //
    // 判据：新东西属于 A/B/C 之外的，先问"它是不是某个页面的内容"——
    // 是的话就别加在这里，加进去以后只能靠时候到才搬得动。
    fn new(
        sessions: SessionTable,
        mut state: StateDoc,
        sink: Option<Rc<dyn LogPort>>,
        save_config: Option<Rc<dyn Fn(&Settings) -> Result<(), String>>>,
        load_lang: Option<Rc<dyn Fn(&str) -> LangPack>>,
        focus_handle: FocusHandle,
        title: impl Into<SharedString>,
        theme: Theme,
        metrics: Metrics,
        config: ConfigService,
        lang: LangPack,
        commands: CommandTable,
    ) -> Self {
        // 种一条默认列宽：让 `state.json` 从第一次运行就**自己说明自己**——
        // 用户打开文件能看到这个视图有哪几列可调，而不是要靠猜"能写什么"。
        // 也顺带保证 `--dump-state` 里恒有 `views.command_list.columns.name` 可断言。
        state
            .views
            .entry(VIEW_COMMAND_LIST.to_string())
            .or_default()
            .columns
            .entry(COL_NAME.to_string())
            .or_insert(f64::from(metrics.cmd_name_width.value()));

        let mut targets = DropTargets::new();
        // 只收路径：M1 还没有可以拖的行（列表要等 M2）。声明"收行"而收不到，
        // 等于给自己留一条永远不会成立的承诺。
        targets.register(DropTargetSpec {
            id: WINDOW_DROP_TARGET,
            accepts: &[PayloadKind::Paths],
            label_key: keys::DROP_HINT,
        });

        // 字体族与内容字号：一次算好，改配置时重算（见 `refresh_fonts`）。
        let fonts = Fonts::from_settings(config.effective());

        Self {
            theme,
            metrics,
            title: title.into(),
            config,
            i18n: I18n::new(lang),
            commands,
            sessions,
            task: TaskStatus::Idle,
            task_token: None,
            state,
            prompt: None,
            targets,
            last_drop: None,
            events: Vec::new(),
            sink,
            log_problem: None,
            access: None,
            focus_handle,
            menu_open: None,
            ui_family: fonts.ui_family,
            content_family: fonts.content_family,
            content_size: fonts.content_size,
            save_config,
            load_lang,
        }
    }

    /// 记住窗口现场。**用 `window_bounds()`，不用 `bounds()`。**
    ///
    /// 两者的区别正好是这里需要的那一点：
    /// - `bounds()` 是**当前可绘制区**——最大化时它就是满屏尺寸，
    ///   拿它当"下次恢复的尺寸"，用户取消最大化后会得到一个和屏幕一样大的窗口。
    /// - `window_bounds()` 是 gpui 明确为「关窗后按什么尺寸重开」提供的：
    ///   内部取 `GetWindowPlacement().rcNormalPosition`（最大化时给的是恢复尺寸），
    ///   且边框换算与开窗路径**互为逆运算**。
    ///
    /// 实测后果：先前用 `bounds()` 存、开窗时当原点用，每次重启窗口往下飘 12 像素
    /// （边框高度的一半，来自两条路径对 `border_offset` 的取值不一致）。
    /// 一次看不出，重启十次就飘出屏幕了。
    /// 当前生效值（只读快照）。渲染与判定都用它。
    ///
    /// **写不许走这里**——`self.settings_mut` 故意不存在：
    /// 一处直接改字段，就会出现"界面改了、配置模块不知道"的分叉。
    fn settings(&self) -> &Settings {
        self.config.effective()
    }

    fn capture_bounds(&mut self, window: &mut Window) {
        let (bounds, maximized) = match window.window_bounds() {
            WindowBounds::Windowed(b) => (b, false),
            WindowBounds::Maximized(b) => (b, true),
            // 全屏也按最大化存：恢复尺寸仍是这个矩形。
            WindowBounds::Fullscreen(b) => (b, true),
        };

        let sc = ScaleFactor::new(pc_platform::dpi::system_scale()).value();
        let to_logical = |p: Pixels| -> f64 {
            let s = if sc > 0.0 && sc.is_finite() { sc } else { 1.0 };
            f64::from(f32::from(p)) / f64::from(s)
        };
        self.state.window = WindowState {
            x: to_logical(bounds.origin.x),
            y: to_logical(bounds.origin.y),
            width: to_logical(bounds.size.width),
            height: to_logical(bounds.size.height),
            maximized,
        };
    }

    /// 挂上尺寸观察。开窗时调一次。
    fn attach_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.capture_bounds(window);
        cx.observe_window_bounds(window, |this, window, _cx| {
            this.capture_bounds(window);
        })
        .detach();
    }

    /// 退出时整份重算现场。
    ///
    /// 会话栈每次现算而不是增量维护：栈是此刻的真相，增量维护迟早和它对不上。
    fn build_state_doc(&self) -> StateDoc {
        let mut doc = self.state.clone();
        doc.format = pc_core::state::SUPPORTED_FORMAT;
        doc.sessions = self
            .sessions
            .stack()
            .iter()
            .map(|e| SavedSession {
                module: e.module.key().to_string(),
            })
            .collect();
        doc
    }

    /// 窗口现场的快照，供 `--dump-state` 断言。    /// 执行一条命令。**唯一的执行入口**——菜单、快捷键、将来的工具栏都走这里。
    /// 处理一次文件拖放。
    ///
    /// ⚠ gpui 0.2.2 的机制是**把系统拖放翻译成内部拖放**（`window.rs` 里
    /// `PlatformInput::FileDrop` 的处理）：`Entered{paths}` 变成
    /// `cx.active_drag = AnyDrag { value: Arc::new(paths) }`，`Submit` 变成一次合成的
    /// `MouseUp`。而 `div().on_drop::<T>()` 是拿 `T` 的 `TypeId` 和 `active_drag` 的
    /// 值类型比对——**`T` 必须是 `ExternalPaths`**，写 `FileDropEvent` 永远对不上，
    /// 监听器一次都不会触发（实测：界面毫无反应，日志也没有）。
    fn on_files_dropped(&mut self, paths: &[std::path::PathBuf]) {
        let rec = DropRecord::from_paths(WINDOW_DROP_TARGET, paths);
        // 带上文件名叫"拖的是不是我要的那个"当场可判——只报个数还得再猜。
        // 只记文件名不记路径：日志经常被贴进对话，全路径会带出用户目录结构。
        self.emit(
            LogEvent::new(SRC_DROP, Actor::User, Level::Info, "files-dropped").with_detail(format!(
                "target={} payload={} count={} sample={}",
                rec.target,
                rec.kind.key(),
                rec.count,
                rec.sample.as_deref().unwrap_or("-")
            )),
        );
        self.last_drop = Some(rec);
    }

    /// 记一条事件：**先外送（立刻落盘），再留一份**。
    ///
    /// 顺序不能反：外送是为了用户当下就能在日志里看到；留一份是为了退出时的
    /// `RunOutcome` 还能带上完整轨迹。
    /// 送出一条事件。
    ///
    /// **这里不做取舍**：只描述"哪来的、谁干的、多严重、什么事、附注什么"，
    /// 记不记由出口按登记表决定（那才是日志模块该操心的事）。
    /// 本函数只负责把出口的异常结果显示出来——写不进去时用户必须知道，
    /// 否则他去主日志看不见新记录，只会得出"程序没记"。
    fn emit(&mut self, ev: LogEvent) {
        // 先克隆 Rc：下面要改 self 的其它字段，不能同时持着 self.sink 的借用。
        let sink = self.sink.clone();
        if let Some(sink) = sink {
            match sink.emit(&ev) {
                // 筛掉与写成功都不是异常。筛掉时把上一次的提示清掉：
                // 用户可能刚关掉了占用日志的那个编辑器。
                EmitOutcome::Filtered | EmitOutcome::Recorded => self.log_problem = None,
                EmitOutcome::Degraded(path) => {
                    self.log_problem = Some(LogProblem::AltPath(path))
                }
                EmitOutcome::Failed(detail) => self.log_problem = Some(LogProblem::Failed(detail)),
            }
        }
        self.events.push(ev.to_line());
        // 轨迹只留最近一段：长时间运行（或被灌噪音）时它会无限增长，
        // 而它只服务 dump 里的"最近发生了什么"。撑爆 dump 比丢失陈年轨迹更糟。
        const MAX_EVENTS: usize = 64;
        if self.events.len() > MAX_EVENTS {
            let drop = self.events.len() - MAX_EVENTS;
            self.events.drain(0..drop);
        }
    }

    /// 把"点了哪个按钮"翻译成结果并关掉提示。
    ///
    /// 翻译只走 `PromptRequest::resolve` 一处——三种提示的返回值语义在 core 定死，
    /// 界面不各自判断（旧栈 `ShowMessage`/`Confirm`/`InputQuery` 三套返回值就是这么乱的）。
    fn resolve_prompt(&mut self, button: PromptButton) {
        let Some(req) = self.prompt.take() else {
            return;
        };
        let result = req.resolve(button);
        let tag = match &result {
            pc_core::prompt::PromptResult::Dismissed => "dismissed",
            pc_core::prompt::PromptResult::Confirmed => "confirmed",
            pc_core::prompt::PromptResult::Input(_) => "input",
        };
        self.emit(
            LogEvent::new(SRC_PROMPT, Actor::User, Level::Info, "prompt-resolved")
                .with_detail(format!("prompt={} result={}", req.kind.key(), tag)),
        );
    }

    /// 搭一棵无障碍树。
    ///
    /// ⚠ gpui 0.2.2 **没有** accesskit 接口（全仓 grep 命中 0），所以这棵树现在
    /// 只服务 dump 与单测，没有平台背板。真正接 UIA 要等框架支持或自己写 COM。
    /// M1 只保证形状对、id 稳定、焦点顺序唯一。
    fn build_access_tree(&self, cx: &App) -> AccessTree {
        let mut list = AccessNode::new("shell.commands", AccessRole::List).with_name(keys::CMD_TITLE);
        for row in self.commands.rows() {
            // 树必须与屏幕上**实际可见**的命令一致：作用域过滤掉的命令不该出现在
            // 读屏顺序里，否则 Tab 会走到一个看不见的按钮上。
            if !ScopeRegistry::allows(cx, self.sessions.active(), row.id) {
                continue;
            }
            list = list.child(
                AccessNode::new(row.id.key(), AccessRole::Button)
                    .with_name(row.id.name_key())
                    .with_state(AccessState::focusable()),
            );
        }

        AccessTree::new(
            AccessNode::new("shell", AccessRole::Window)
                .with_name(keys::APP_TITLE)
                .child(AccessNode::new("shell.title", AccessRole::Text).with_name(keys::APP_TITLE))
                .child(
                    AccessNode::new("shell.tasks", AccessRole::Group).with_name(keys::TASK_LABEL),
                )
                .child(list)
                .child(
                    AccessNode::new("shell.icons", AccessRole::Group).with_name(keys::ICONS_TITLE),
                ),
        )
    }

    /// 图标表（含三个缩放档的资源 id）。
    /// 执行一条命令。`cx` 是必需的：打开选项窗口要用它。
    fn run_command(&mut self, id: CommandId, cx: &mut Context<Self>) {
        match id {
            CommandId::ToggleTheme => self.toggle_theme(),
            CommandId::ToggleLanguage => self.toggle_language(),
            CommandId::ShowPrompt => self.open_prompt_demo(),
            CommandId::OpenOptions => self.open_options_window(cx),
        }
    }

    fn toggle_theme(&mut self) {
        let body = self.settings().ui.font_ui_size as f32;
        self.theme = self.theme.toggled().with_body_size(body);
        self.metrics = Metrics::new(&self.theme, self.metrics.density);
    }

    /// 只用内置包互切：外部 `.lang` 在启动时加载，运行中不重读文件
    /// （界面层不做文件 IO）。重载外部包要等命令系统接上平台层。
    fn toggle_language(&mut self) {
        let next = if self.i18n.tag() == "zh-CN" {
            "en-US"
        } else {
            "zh-CN"
        };
        let (pack, _) = pc_core::lang::load(next, None);
        self.i18n = I18n::new(pack);
    }

    /// 打开选项窗口。
    ///
    /// **独立窗口**，不是盖在主界面上的遮罩：选项是"一次配置、长时间停留"的场景，
    /// 遮罩版只能挤在主窗口里（实测 620 宽），页多字小。独立窗口可以拉大、能挪到副屏。
    fn open_options_window(&mut self, cx: &mut Context<Self>) {
        let shell = cx.entity().downgrade();
        let cfg = self.config.clone();
        let tag = self.i18n.tag().to_string();
        let title = self.i18n.t(keys::OPT_TITLE).to_string();
        let focus = cx.focus_handle();

        let bounds = WindowBounds::Windowed(Bounds::new(
            point(px(180.0), px(140.0)),
            size(px(780.0), px(620.0)),
        ));

        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(bounds),
                titlebar: Some(TitlebarOptions {
                    title: Some(title.into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                // 焦点必须显式给：窗口拿不到焦点时 Esc/Enter 都不响应。
                window.focus(&focus);
                // 语言包用内置的当前语言；外部 `lang/<tag>.lang` 的覆盖在 M1 不重读，
                // 因为窗口不碰文件（见 `docs/CONVENTIONS.md` · 谁碰磁盘）。M6 接配置加载器后统一。
                let (pack, _) = pc_core::lang::load(&tag, None);
                cx.new(|_| options_window::OptionsWindow::new(cfg, shell, pack, focus))
            },
        );
        if opened.is_err() {
            self.emit(
                LogEvent::new(SRC_OPTIONS, Actor::Program, Level::Warn, "options-window-failed")
                    .with_detail("open_window returned err"),
            );
        }
    }

    /// 接管选项窗口交回来的新配置：**先写盘，再让改动生效**。
    ///
    /// 顺序是刻意的：写盘失败时界面保持能看到的状态，用户不会以为"改了但下次启动又变回去"
    /// 却不知道原因——失败会记一条日志，改动仍然生效（他刚点的）。
    pub(crate) fn adopt_config(&mut self, cfg: ConfigService) {
        let before = self.settings().clone();
        let changed = pc_core::option_spec::diff(&before, cfg.effective());
        let lang_changed = cfg.effective().ui.language != before.ui.language;

        self.config = cfg;

        let mut failed = None;
        if let Some(save) = self.save_config.clone() {
            if let Err(e) = save(self.settings()) {
                failed = Some(e);
            }
        }

        // 语言整包换：只改 tag 不改包，界面会留着一半旧文案。
        if lang_changed {
            if let Some(load) = self.load_lang.clone() {
                let tag = self.settings().ui.language.clone();
                self.i18n = I18n::new(load(&tag));
            }
        }

        // 字体族要先重算：它不在 `Theme` 里，换主题不会带上它。
        let fonts = Fonts::from_settings(self.settings());
        self.ui_family = fonts.ui_family;
        self.content_family = fonts.content_family;
        self.content_size = fonts.content_size;

        // 主题与度量按新设置重建：与启动路径同一个入口，免得"启动一套、改完另一套"。
        self.theme = Theme::from_settings(self.settings());
        self.metrics = Metrics::new(
            &self.theme,
            Density::from_name(&self.settings().ui.density),
        );

        let detail = changed
            .iter()
            .map(|c| format!("{}={}", c.key, c.to))
            .collect::<Vec<_>>()
            .join(" ");
        self.emit(
            LogEvent::new(SRC_OPTIONS, Actor::User, Level::Info, "config-applied")
                .with_detail(format!("changed={} {detail}", changed.len())),
        );
        if let Some(e) = failed {
            self.emit(
                LogEvent::new(SRC_OPTIONS, Actor::User, Level::Warn, "config-write-failed")
                    .with_detail(e),
            );
        }
    }


}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 每次绘制顺手记一次尺寸。比只靠 bounds 观察者更稳：
        // 尺寸变化几乎必然会带来一次重绘。
        self.capture_bounds(window);

        // 无障碍树跟着这一帧的可见内容重建：它是"屏幕上有哪些控件"的镜像，
        // 不重建就会和界面脱节（命令增删、作用域切换都会变）。
        let tree = self.build_access_tree(cx);
        self.access = Some(tree);


        let theme = self.theme;
        let metrics = self.metrics;
        let small = theme.font_size(FontRole::Small);
        let mono = theme.font_size(FontRole::Mono);
        // 字体族与内容字号：界面族挂在根元素（子元素继承），内容族给表格类控件。
        // 定义在 render 开头——命令列表在 1270 行附近就用到了，放到后面看不见。
        let ui_family = self.ui_family.clone();
        let content_family = self.content_family.clone();
        let content_size = self.content_size;

        // 会话与模块：Shell 协调的两项事实，摆在最上面。
        let module_key = self
            .sessions
            .active_entry()
            .map(|e| e.module.key().to_string())
            .unwrap_or_else(|| "-".to_string());
        let session_items = self.i18n.labeled(&[
            (keys::LABEL_SESSION, self.sessions.active().to_string()),
            (keys::LABEL_MODULE, module_key),
        ]);

        let cfg_items = self.i18n.labeled(&[
            (keys::LABEL_LANGUAGE, self.settings().ui.language.clone()),
            (keys::LABEL_THEME, self.theme.name.to_string()),
            (keys::LABEL_LEVEL, self.settings().diff.level.to_string()),
            (
                keys::LABEL_FONT_SIZE,
                self.theme.font_size(FontRole::Body).to_string(),
            ),
        ]);

        let metric_items = self.i18n.labeled(&[
            (keys::LABEL_DENSITY, metrics.density.key().to_string()),
            (
                keys::LABEL_ROW_HEIGHT,
                metrics.row_height.value().to_string(),
            ),
            (keys::LABEL_INDENT, metrics.indent.value().to_string()),
            (keys::LABEL_GAP, metrics.gap.value().to_string()),
            (
                keys::LABEL_GUTTER,
                metrics.gutter_width.value().to_string(),
            ),
        ]);

        // 图标占位：十个方块，颜色来自 Role（不是写死色值）。
        let icon_cells: Vec<_> = Icon::ALL
            .iter()
            .map(|i| {
                div()
                    .w(px(small))
                    .h(px(small))
                    .bg(rgb(theme.color(i.role())))
            })
            .collect();

        // 提示浮层。先把文案与按钮标签取出来，闭包里就只捕获局部量，
        // 不再借 `self`（否则与 `cx.listener` 的可变借用打架）。
        let prompt_labels: Vec<(PromptButton, String, bool)> = match &self.prompt {
            Some(r) => r
                .buttons()
                .iter()
                .map(|b| (*b, self.i18n.t(b.label_key()).to_string(), b.is_primary()))
                .collect(),
            None => Vec::new(),
        };
        let prompt_text = self.prompt.as_ref().map(|r| {
            (
                self.i18n.t(r.title_key).to_string(),
                self.i18n.t(r.body_key).to_string(),
                r.note.clone(),
            )
        });
        // 菜单栏由命令表生成；选项面板由字段元数据生成。两者都只是"表的视图"。
        let menu_bar = self.menu_bar(cx, theme, metrics, small);

        let prompt_card = prompt_text.map(|(title, body, note)| {
            let buttons: Vec<_> = prompt_labels
                .iter()
                .map(|(btn, label, primary)| {
                    let btn = *btn;
                    let color = if *primary {
                        Role::Accent
                    } else {
                        Role::TextSecondary
                    };
                    let handler = cx.listener(
                        move |this: &mut Shell,
                              _ev: &MouseDownEvent,
                              _window: &mut Window,
                              cx: &mut Context<Shell>| {
                            this.resolve_prompt(btn);
                            cx.notify();
                        },
                    );
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(color)))
                        .child(label.clone())
                        .on_mouse_down(MouseButton::Left, handler)
                })
                .collect();

            let mut card = div()
                .flex()
                .flex_col()
                .gap(px(metrics.gap.value()))
                // 卡片必须自己有底色 + 边框：浅色主题下 Surface 与 SurfaceRaised 都是纯白，
                // 不划边界的话浮层弹出来等于没弹（实测截图前后像素差异为 0）。
                .bg(rgb(theme.color(Role::SurfaceRaised)))
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                // 内边距用 gpui 的 rem 刻度（p_3 = 12px），不写 px 字面量。
                .p_3()
                .child(
                    div()
                        .text_size(px(theme.font_size(FontRole::Body)))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextSecondary)))
                        .child(body),
                );
            if let Some(note) = note {
                // 附注单独一栏：不拼进句子（见 `docs/CONVENTIONS.md` · 文案）。
                card = card.child(
                    div()
                        .text_size(px(mono))
                        .text_color(rgb(theme.color(Role::TextDisabled)))
                        .child(note),
                );
            }
            card.child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(metrics.gap.value()))
                    .children(buttons),
            )
        });
        let prompt_card = prompt_card.map(|card| {
            div()
                .absolute()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(theme.color(Role::SurfaceAlt)))
                .child(card)
        });

        // 焦点句柄克隆一份：下面要在元素链上 `track_focus`，同时链上还借 `self` 别的字段。
        let focus_handle = self.focus_handle.clone();
        // 最近一次拖放：拖完立刻能看见，不用去翻日志（这是被反馈打回来的点）。
        let drop_text = match &self.last_drop {
            Some(r) if r.count > 0 => match &r.sample {
                Some(name) => format!("{} · {}", r.count, name),
                None => r.count.to_string(),
            },
            // 还没拖过 / 收到 0 个：直接把提示语当值显示，等于告诉用户"往这儿拖"。
            _ => self.i18n.t(keys::DROP_HINT).to_string(),
        };
        let drop_items = self.i18n.labeled(&[(keys::DROP_LABEL, drop_text)]);

        let drop_weak = cx.entity().downgrade();

        // 命令列表由表生成——**不是手写几个 div**。
        // 加一条命令只需在 core 的 CommandId 里加变体，这里一行都不用改。
        //
        // ⚠ `cx.listener(...)` 必须在这一层调、不能在 map 的 `move` 闭包里调：
        // 闭包一旦 move，cx 就被搬走，后面 on_action 就没得用了。
        // listener 内部已经 downgrade 了 entity，不持有 cx，所以这里借用是安全的。
        let command_elements: Vec<_> = self
            .commands
            .rows()
            .iter()
            // 只显示当前作用域下可用的命令。将来文件夹页与文本页都有"复制"，
            // 同屏只会出现其中一条——因为同一时刻只有一个页面登记着。
            .filter(|row| ScopeRegistry::allows(cx, self.sessions.active(), row.id))
            .map(|row| {
                let id = row.id;
                let name = self.i18n.t(id.name_key()).to_string();
                let binding = row.binding.clone();
                // 名称列宽来自上次的现场（默认值来自度量）。固定列宽让两列对齐，
                // 也让"改一个数看界面变"这件事有东西可看。
                let name_w = self.column_width(
                    VIEW_COMMAND_LIST,
                    COL_NAME,
                    metrics.cmd_name_width.value(),
                );
                let handler = cx.listener(
                    move |this: &mut Shell,
                          _ev: &MouseDownEvent,
                          _window: &mut Window,
                          cx: &mut Context<Shell>| {
                        this.run_command(id, cx);
                        cx.notify();
                    },
                );
                div()
                    .flex()
                    .flex_row()
                    .gap(px(metrics.gap.value()))
                    .child(
                        div()
                            .w(px(name_w))
                            // 列宽是固定的（对齐用），但字体族可换——宋体/雅黑在同字号下
                            // 比 Segoe UI 宽。不截断的话文字会盖到右边的键位列上。
                            // 旧栈那次"换英文字体后按钮失控、最后靠缩写"就是这个：
                            // **固定宽度 + 可变字体度量**。
                            .text_ellipsis()
                            .text_size(px(content_size))
                            .font_family(content_family.clone())
                            .text_color(rgb(theme.color(Role::Accent)))
                            .child(name),
                    )
                    .child(
                        div()
                            .text_size(px(mono))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(binding),
                    )
                    .on_mouse_down(MouseButton::Left, handler)
            })
            .collect();

        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(ui_family)
            .items_center()
            // 纵向从顶部开始：菜单栏必须贴顶。用 `justify_center` 的话
            // 整个内容块（含菜单栏）会被压到窗口中间——实测菜单栏飘到标题正上方居中位置。
            // M1 的取舍是"整块内容顶对齐"；M2 由页面自己排版。
            //
            // ⚠ 别在别处改 `.size_full().flex().items_center().justify_center()` 这个组合：
            // 提示浮层的遮罩也是这套写法，第一次就改错了地方（浮层跑到顶上去了）。
            .justify_start()
            .gap(px(metrics.gap.value()))
            .bg(rgb(theme.color(Role::Surface)))
            // 声明本页的 keymap 上下文：与 KeyBinding 的作用域配合，
            // 让"同一个键在不同页面指向不同命令"成为可能。
            //
            // ⚠ `track_focus` 不能省。只调 `key_context` 是不够的：
            // gpui 的 `context_stack()` 是**沿焦点元素往上**收集上下文的，
            // 而 `window.focus(&handle)` 只是把焦点给了一个句柄；
            // 没有元素认领这个句柄时，`focusable_node_id` 查不到，回退到 dispatch tree
            // 的根节点——而那个根节点上没有我们的 `key_context`，于是**栈是空的**，
            // 所有带上下文条件的绑定全部匹配不上。
            // 实测后果：keymap 里三条绑定都在（各 1 条命中），按下去却什么都不发生。
            // Esc 关掉最上面的浮层。先关选项面板，再关提示框——
            // 顺序不能反：面板是模态里更"深"的那一层。
            .on_key_down(cx.listener(
                |this: &mut Shell, ev: &KeyDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                    if ev.keystroke.key != "escape" {
                        return;
                    }
                    // 选项是独立窗口，Esc 由它自己处理；这里只剩提示框。
                    if this.prompt.is_some() {
                        this.prompt = None;
                        cx.notify();
                    }
                },
            ))
            .key_context(SCOPE_ROOT)
            .track_focus(&focus_handle)
            .child(menu_bar)
            .child(
                div()
                    .text_size(px(theme.font_size(FontRole::Heading)))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(self.title.clone()),
            )
            // 图标占位：十个纯色方块，颜色各自来自 `Role`。
            // **不是真图标**——`Icon::asset()` 已经留了按缩放档取资源的口，
            // 等有资源文件时把方块换成 `img()` 即可，取色与尺寸逻辑不用改。
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(metrics.gap.value() / 2.0))
                    .children(icon_cells),
            )
            .child(
                div()
                    .text_size(px(small))
                    .child(Self::kv_row(session_items, theme, metrics)),
            )
            .child(
                div()
                    .text_size(px(small))
                    .child(Self::kv_row(cfg_items, theme, metrics)),
            )
            .child(
                div()
                    .text_size(px(small))
                    .child(Self::kv_row(metric_items, theme, metrics)),
            )
            .child(self.task_row(theme, metrics, small, cx))
            .child(
                div()
                    .text_size(px(small))
                    .child(Self::kv_row(drop_items, theme, metrics)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(metrics.gap.value() / 2.0))
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(self.i18n.t(keys::CMD_TITLE).to_string()),
                    )
                    .children(command_elements),
            )
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextDisabled)))
                    .child(self.i18n.t(keys::CMD_HINT).to_string()),
            )
            // 日志出问题时**必须说出来**：用户打开主日志看不见新记录，
            // 若没人告诉他"写到备用文件了"，结论只能是"程序没记"。
            // 主句走键表、路径/错误作附注（§9.7：句子里不放变量）。
            .children(self.log_problem.as_ref().map(|p| {
                let (key, detail) = match p {
                    LogProblem::AltPath(d) => (keys::LOG_ALT, d.as_str()),
                    LogProblem::Failed(d) => (keys::LOG_FAILED, d.as_str()),
                };
                div()
                    .flex()
                    .flex_row()
                    .gap(px(metrics.gap.value()))
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::Danger)))
                            .child(self.i18n.t(key).to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(detail.to_string()),
                    )
            }))
            // 提示浮层。`absolute` + `size_full` 盖住整窗，内层 flex 居中。
            .children(prompt_card)
            // 系统文件拖放。**类型参数必须是 `ExternalPaths`**（见 `on_files_dropped`
            // 的注释：gpui 把系统拖放翻译成内部拖放，载荷类型就是它）。
            // 元素级 `on_drop` 只给 `&T` 拿不到实体，所以降级成 weak 再 update。
            .on_drop(move |paths: &ExternalPaths, _window, cx: &mut App| {
                let files: Vec<std::path::PathBuf> = paths.paths().to_vec();
                drop_weak
                    .update(cx, |this, cx| {
                        this.on_files_dropped(&files);
                        cx.notify();
                    })
                    .ok();
            })
    }
}

impl Focusable for Shell {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl DumpState for Shell {
    fn dump_state(&self) -> serde_json::Value {
        let roles: serde_json::Map<String, serde_json::Value> = self
            .theme
            .dump_roles()
            .into_iter()
            .map(|(k, v)| (k.to_string(), serde_json::Value::String(v)))
            .collect();
        let fonts: serde_json::Map<String, serde_json::Value> = self
            .theme
            .dump_fonts()
            .into_iter()
            .map(|(k, v)| (k.to_string(), serde_json::json!(v)))
            .collect();
        let metrics: serde_json::Map<String, serde_json::Value> = self
            .metrics
            .dump()
            .into_iter()
            .map(|(k, v)| (k.to_string(), serde_json::json!(v)))
            .collect();

        let small = self.theme.font_size(FontRole::Small);
        let sample_keys = [
            keys::APP_TITLE,
            keys::ROOT_EMPTY,
            keys::CMD_TOGGLE_THEME,
            keys::CMD_HINT,
        ];
        let mut strings = serde_json::Map::new();
        let mut widths = serde_json::Map::new();
        for k in sample_keys {
            let text = self.i18n.t(k);
            strings.insert(k.to_string(), serde_json::Value::String(text.to_string()));
            widths.insert(
                k.to_string(),
                serde_json::json!(estimate_width(text, small).round()),
            );
        }

        let mut compare = serde_json::Map::new();
        for tag in pc_core::lang::builtin_tags() {
            let (pack, _) = pc_core::lang::load(tag, None);
            let mut per_key = serde_json::Map::new();
            for k in sample_keys {
                let text = pack.t(k);
                per_key.insert(
                    k.to_string(),
                    serde_json::json!(estimate_width(text, small).round()),
                );
            }
            compare.insert(tag.to_string(), serde_json::Value::Object(per_key));
        }

        // 命令表：id / 显示名 / 生效键位。断言脚本靠它验"键位来自配置"。
        let cmds: Vec<serde_json::Value> = self
            .commands
            .rows()
            .iter()
            .map(|row| {
                serde_json::json!({
                    "id": row.id.key(),
                    "name": self.i18n.t(row.id.name_key()),
                    "name_key": row.id.name_key(),
                    "binding": row.binding,
                    "scope": row.id.scope(),
                    "is_default_binding": row.binding == row.id.default_binding(),
                })
            })
            .collect();

        serde_json::json!({
            "kind": "root",
            "title": self.title.as_ref(),
            "theme": {
                "name": self.theme.name,
                "colors": roles,
                "fonts": fonts,
            },
            "metrics": {
                "density": self.metrics.density.key(),
                "values": metrics,
            },
            "lang": {
                "tag": self.i18n.tag(),
                "entries": self.i18n.entries().len(),
                "strings": strings,
                "widths": widths,
                "compare": compare,
            },
            "task": {
                "status": self.task.key(),
                "done": self.task.done(),
                "total": self.task.total(),
                "percent": self.task.percent(),
            },
            // 会话栈：Shell 是唯一持有者，命令模块只看到登记结果。
            // `at_home` 为真时 active 是 0（主页），主页不参与进出栈。
            "sessions": {
                "at_home": self.sessions.at_home(),
                "active": self.sessions.active().raw(),
                "active_module": self.sessions.active_module().key(),
                "depth": self.sessions.len(),
                "stack": self
                    .sessions
                    .stack()
                    .iter()
                    .map(|e| serde_json::json!({ "id": e.id.raw(), "module": e.module.key() }))
                    .collect::<Vec<_>>(),
            },
            "commands": cmds,
            // ---- S11 五条留位：dump 证明它们存在 ----
            "icons": {
                "count": pc_core::icon::ICON_COUNT,
                "table": self.icon_table(),
            },
            "drop": self.dump_drop(),
            "a11y": self.dump_a11y(),
            "clipboard": self.dump_clipboard(),
            "fs": self.dump_fs(),
            "prompt": self.dump_prompt(),
            // 日志写入状态：正常为 null。异常时界面会同步显示一行提示，
            // 这里让它可断言——"界面说有"和"dump 说有"必须是同一件事。
            // 日志：写入异常 + **登记表** + 收发计数。
            //
            // 登记表进 dump 是为了回答"这条为什么没记"——没有它，
            // 用户只能说"我明明打开了日志却没内容"，我们只能猜。
            "menu": {
                "open": self.menu_open,
                "groups": self
                    .commands
                    .menu_groups()
                    .iter()
                    .map(|(g, items)| {
                        serde_json::json!({
                            "group": g,
                            "items": items.iter().map(|r| r.id.key()).collect::<Vec<_>>(),
                        })
                    })
                    .collect::<Vec<_>>(),
            },
            // 选项窗口是独立视图，它的状态由它自己的 dump 负责；
            // 主视图这里只报"配置模块"的视图，供断言。
            "config": self.config.dump(),
            "log": {
                "problem": match &self.log_problem {
                    None => serde_json::Value::Null,
                    Some(LogProblem::AltPath(_)) => serde_json::json!("alt_path"),
                    Some(LogProblem::Failed(_)) => serde_json::json!("failed"),
                },
                "detail": match &self.log_problem {
                    Some(LogProblem::AltPath(d)) | Some(LogProblem::Failed(d)) => {
                        serde_json::json!(d)
                    }
                    None => serde_json::Value::Null,
                },
                "sources": match &self.sink {
                    Some(s) => s
                        .registrations()
                        .into_iter()
                        .map(|r| {
                            serde_json::json!({
                                "source": r.key,
                                "min_level": level_key(r.min_level),
                            })
                        })
                        .collect::<Vec<_>>(),
                    None => Vec::new(),
                },
                "recorded": self.sink.as_ref().map(|s| s.counters().recorded).unwrap_or(0),
                "filtered": self.sink.as_ref().map(|s| s.counters().filtered).unwrap_or(0),
            },
        })
    }
}
