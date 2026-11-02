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
// 借住的辅助方法（dump / 列宽 / 任务行）。页面本体已搬到 `self_test.rs`。
mod empty_page;
// 比较页：文件夹 / 文本共用的骨架（S17 只做到"进来"）。
mod compare;
// 会话编辑窗口：新建会话时先在这里选两侧（模态）。
mod compare_edit;
// 主界面：会话入口与空态。M2 的门面。
mod home;
mod menu_bar;
// 非会话页的枚举。会话页由会话栈决定，不在这里。
mod page;
// 地基自检页：M1 的验证现场，默认隐藏（工具 → 地基自检）。
mod self_test;
mod session_tree;
// 标签栏：一个会话一个标签（S19）。
mod tabs;
// 呈现表：八页、每页有哪些项、每项用什么控件（装修模块的事，见 §9.12）。
pub mod option_view;
// 选项窗口：独立窗口，不是遮罩。
mod options_window;

use gpui::*;
use pc_core::cancel::{CancelToken, TaskStatus};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use pc_core::command::{CommandId, CommandState, ModuleKind, SCOPE_ROOT};
use pc_core::session::{SessionChange, SessionTable};
use pc_core::session_store::SessionStore;
use pc_core::integration::FileSystem;
use pc_core::lang::{keys, LangPack};
use pc_core::a11y::{AccessNode, AccessRole, AccessState, AccessTree};
use pc_core::dragdrop::{DropRecord, DropTargetSpec, DropTargets, PayloadKind};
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
mod input;
mod scroll;
mod metrics;
mod theme;

use commands::{
    About, BackHome, CloseAllSessions, CloseSession, EditSession, NewFolderCompare,
    NewTextCompare, OpenOptions, OpenSelfTest, QuitApp, SaveAsSession, SaveSession,
    ScopeRegistry, ShowPrompt, ToggleLanguage, ToggleLogPanel, ToggleSessionTree, ToggleTheme,
};
pub use commands::CommandTable;
pub use option_view::Widget;
// 导出给集成测试：键盘事件在自动化环境里合成不出来，逐键逻辑必须能脱离界面验证。
pub use options_window::{edit_key, number_key, EditAction};
pub use i18n::I18n;
pub use input::{text_field, TextField};
// 页面枚举要能被装配层用到（`--page` 参数解析在 pc-app）。
pub use page::Page;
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
    /// 启动落在哪一页。`None` = 主页。
    ///
    /// 存在的理由不是"好玩"：自检页默认隐藏后，**验收脚本得有一条不靠点坐标的路**
    /// 进去（`--page selftest`）。坐标会随界面改动失效，参数不会。
    pub start_page: Option<Page>,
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
    /// 这份现场是不是**从磁盘读来的**。
    ///
    /// 决定窗口尺寸听谁的：读到了就听 `state.json`（那是用户实际调成的大小），
    /// 读不到（首次运行 / 文件损坏已留档）才用 config 里的默认尺寸。
    /// 这不违反"一处事实"——config 只是**出厂默认**，不是第二份现状。
    pub state_from_disk: bool,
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
    /// 诊断：启动后直接用这些路径各开一条比较会话（等价于"拖进来两个路径"）。
    ///
    /// 存在的理由：拖放没法在自动化里合成（`WM_DROPFILES` 要跨进程写内存），
    /// 而没有它，"进比较页 + 两侧就绪"这条判据就只剩肉眼。参数比坐标稳。
    ///
    /// **可重复给多次**：标签拖拽要先有几个标签才测得了，而从主页"双击会话开标签"
    /// 一旦开了第一条就跳进比较页、树跟着消失，再点不到了。给两次就能凑出多标签。
    pub diag_open_pair: Vec<(String, String)>,
    /// 诊断：往当前会话的操作历史里灌 N 行。
    ///
    /// 存在的理由和 `diag_open_pair` 一样——**判据要能造出那个场景**：
    /// 「日志多到装不下时滚动条出不出现」这种判据，靠正常操作造不出 20 行。
    pub diag_log_lines: Option<u32>,
    /// 启动就直接比较这两样（系统右键菜单、命令行拖入都走这条）。
    ///
    /// 与 `diag_open_pair` 的区别：这条**由装配层判好类型**再传进来
    /// （目录对 = 文件夹比较，两个可当文本的文件 = 文本比较），
    /// 判断不了就压根不进来 → 落在主页。判类型要读文件内容，那是装配层的事。
    pub start_compare: Option<(ModuleKind, String, String)>,
    /// 诊断：直接把第 n 个标签分离出去（等价于"把它拖到标签栏外松手"）。
    ///
    /// 为什么要这条参数：拖拽手势在自动化里不稳（一次成一次不成），
    /// 而"写交接单 → 拉新实例 → 本窗口放手"这段才是真正会出错的地方。
    /// 把这段从手势里摘出来，判据就不再依赖鼠标时序。
    pub diag_detach: Option<usize>,
    /// 诊断：启动就打开某条历史会话的**编辑窗**（`(true, i)` = 用户保存第 i 条）。
    ///
    /// 为什么需要它：用户提过"点文本会话别弹出文件夹编辑窗"。这条错误只在
    /// **编辑窗单例复用**时出现，靠手点要凑场景；给个参数就能断言 `edit_kind`。
    ///
    /// 是 `Vec` 而不是一个：传两次就能复现"先开文件夹窗、再点文本会话"的复用路径。
    pub diag_edit: Vec<(bool, usize)>,
    /// 启动时要不要按 `state.json` 恢复会话栈。
    ///
    /// 分离出去的新实例要传 `false`：它是**接手一条会话**来的，
    /// 恢复上一份现场等于把原窗口的所有标签又开一遍——"分离"变成"整套复制"。
    /// 窗口尺寸、列宽这些现场仍然照常恢复。
    pub restore_sessions: bool,
    /// 文件系统能力。
    ///
    /// 界面**不自己 `std::fs`**：路径存不存在、是文件还是目录，这些都从这一层问。
    /// 好处不只是"能换成假实现做测试"——同一份校验在真机与验收脚本里走的是同一段代码。
    pub fs: Rc<dyn FileSystem>,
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
        start_page,
        diag_task,
        diag_cancel_after_ms,
        diag_log_flood,
        state,
        state_from_disk,
        persist,
        log,
        save_config,
        load_lang,
        fs,
        diag_open_pair,
        diag_log_lines,
        start_compare,
        diag_detach,
        diag_edit,
        restore_sessions,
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
            // 恢复会话栈：**连两条路径一起还原**，否则恢复出来的会话没有页面
            // （只在状态栏数得出来，界面上一个都看不见——这个坑踩过）。
            let mut restored: Vec<(pc_core::command::SessionId, compare::CompareDoc)> = Vec::new();
            for saved in state_for_view.sessions.iter().filter(|_| restore_sessions) {
                let Some(module) = ModuleKind::from_key(&saved.module) else {
                    continue;
                };
                if module == ModuleKind::Empty {
                    continue; // 主页不是会话
                }
                let (id, change) = sessions.push(module);
                if let Some(change) = change.as_ref() {
                    apply_session_change(cx, change);
                }
                // 类型优先看记录里的 kind；旧文件没有这一项就按 module 推。
                let kind = ModuleKind::from_key(&saved.kind).unwrap_or(module);
                let mut doc = compare::CompareDoc::new(kind);
                // 路径可能已经不在了（U 盘拔了、目录改名）：**照样恢复**，
                // 由校验把问题标在那一侧——用户能看见"这条会话还在，只是左路径没了"，
                // 比默默丢掉这条会话好得多。
                if !saved.left.is_empty() {
                    doc.set_side(fs.as_ref(), compare::Side::Left, &saved.left);
                }
                if !saved.right.is_empty() {
                    doc.set_side(fs.as_ref(), compare::Side::Right, &saved.right);
                }
                restored.push((id, doc));
            }
            // 上次是空栈（停在主页）就保持空：不凭空造一个会话出来，
            // 否则"把会话全关了"这件事下次启动就不算数了。
            let mut shell = Shell::new(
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
                start_page.unwrap_or(Page::DEFAULT),
                fs.clone(),
            );
            // 页面数据按会话号对齐：栈已经在上面的循环里建好，这里只是挂上内容。
            shell.docs = restored;
            // **启动一律落在主页**，除非这次"有人指定了要开什么"：
            // 系统右键菜单/命令行给了两条路径（`start_compare`），或诊断入口指定了一对。
            // 否则恢复出来的会话只回到标签与树上，**不自动跳进比较页**——
            // 双击 exe 是想先看看有哪些会话，不是想接着上次那条继续（用户报过这个）。
            if start_compare.is_none() && diag_open_pair.is_empty() {
                shell.viewing_home = true;
            }
            // 诊断入口要在**视图构造这就做完**，不能丢进 `cx.defer`：
            // dump 模式在一次事件循环之后才快照，延迟到那时就断言不到了
            // （`--diag-dispatch` 在 dump 模式下失效就是这个原因）。
            // 命令行/右键菜单进来的比较优先：它带着明确的两侧，不该再问一遍。
            match start_compare.clone() {
                Some((kind, left, right)) => shell.open_or_activate(kind, left, right, cx),
                None => {
                    for (left, right) in diag_open_pair.clone() {
                        shell.diag_open_pair(left, right, cx);
                    }
                }
            }
            // 灌日志要在开路之后：得先有一个活动会话，行才有地方落。
            if let Some(n) = diag_log_lines {
                shell.diag_fill_log(n);
            }
            // 分离放在开路之后：先有标签，才有得分离。
            if let Some(index) = diag_detach {
                shell.diag_detach(index, cx);
            }
            // 按顺序逐条开：第二次会走"复用已有编辑窗"的路径，
            // 正好复现"先开文件夹窗、再点文本会话"那个错。
            for (saved, index) in diag_edit.clone() {
                shell.open_session_editor_for(saved, index, cx);
            }
            shell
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
        // 命令 → 执行：**一条通路，五条绑定**。
        //
        // 每条命令的注册长得一模一样（查作用域 → run_command → notify），
        // 差别只有"哪个 action 类型"和"哪个 CommandId"。手抄五遍的下场是
        // S15b 踩到的那次：新加 About/QuitApp 时漏了注册，按 Ctrl+Q 毫无反应，
        // 而代码看起来"命令表里有、菜单里也有"。
        //
        // 所以收成宏：加一条命令 = 一行 `bind!(...)`，抄不错也漏不掉。
        macro_rules! bind_command {
            ($id:expr, $action:ty) => {{
                let v = view.clone();
                cx.on_action(move |_: &$action, cx: &mut App| {
                    v.update(cx, |this, cx| {
                        // 作用域判定放在**执行前**：同一个键在文件夹页与文本页
                        // 指向不同命令，靠的就是这一步。
                        if ScopeRegistry::allows(cx, this.sessions.active(), $id) {
                            this.run_command($id, cx);
                            cx.notify();
                        }
                    });
                });
            }};
        }

        bind_command!(CommandId::ToggleTheme, ToggleTheme);
        bind_command!(CommandId::ToggleLanguage, ToggleLanguage);
        bind_command!(CommandId::ShowPrompt, ShowPrompt);
        bind_command!(CommandId::OpenSelfTest, OpenSelfTest);
        bind_command!(CommandId::BackHome, BackHome);
        bind_command!(CommandId::OpenOptions, OpenOptions);
        bind_command!(CommandId::QuitApp, QuitApp);
        bind_command!(CommandId::About, About);
        bind_command!(CommandId::ToggleSessionTree, ToggleSessionTree);
        bind_command!(CommandId::ToggleLogPanel, ToggleLogPanel);
        bind_command!(CommandId::NewFolderCompare, NewFolderCompare);
        bind_command!(CommandId::NewTextCompare, NewTextCompare);
        bind_command!(CommandId::CloseSession, CloseSession);
        bind_command!(CommandId::SaveSession, SaveSession);
        bind_command!(CommandId::SaveAsSession, SaveAsSession);
        bind_command!(CommandId::EditSession, EditSession);
        bind_command!(CommandId::CloseAllSessions, CloseAllSessions);

        // 上次的现场（逻辑像素）→ 物理像素：gpui 的 `px()` 是物理像素。
        // 存逻辑像素是因为 DPI 一变物理像素就变，而用户眼里的"这个窗口多大"不变。
        let scale = ScaleFactor::new(pc_platform::dpi::system_scale());
        let sc = scale.value();
        // 尺寸听谁的：读到现场就听它，否则听 config 的出厂默认。
        let (want_w, want_h, want_max) = if state_from_disk {
            (
                state.window.width,
                state.window.height,
                state.window.maximized,
            )
        } else {
            // config 里是整数（配置文本好写），现场里是逻辑像素（f32）。
            let s = config.effective();
            (
                s.window.width as f64,
                s.window.height as f64,
                s.window.maximized,
            )
        };
        let restore = Bounds {
            origin: point(px((state.window.x as f32) * sc), px((state.window.y as f32) * sc)),
            size: size(px((want_w as f32) * sc), px((want_h as f32) * sc)),
        };
        let open_bounds = if want_max {
            // Maximized 变体里的矩形是**恢复尺寸**，不是最大化尺寸——
            // 所以这里仍要传上次的普通尺寸，否则取消最大化后会变成满屏。
            WindowBounds::Maximized(restore)
        } else {
            WindowBounds::Windowed(restore)
        };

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
        // 主窗句柄留着：关窗回调是**进程级**的（选项窗关闭也会触发），
        // 要靠它判断"关的到底是哪个窗口"。
        let main_window = cx
            .open_window(options, move |window, cx| {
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
        // 诊断分发：下一帧执行（首帧的 dispatch tree 已经建好）。
        // gpui 只在活动窗口的分发树上找节点，而激活是异步的——
        // 同一帧内 dispatch 会静默落空。
        if let Some(total) = diag_task {
            let v = view.clone();
            cx.defer(move |cx| {
                v.update(cx, |shell, cx| {
                    shell.start_stress_task(cx, total, diag_cancel_after_ms);
                });
            });
        }

        if let Some(id) = diag_dispatch {
            cx.defer(move |cx| dispatch_command(cx, id));
        }

        // dump 模式：**同一个 defer 里**先跑诊断命令、再写快照。
        //
        // 为什么不分两个 defer：`cx.defer` 的执行顺序不是"注册顺序"这么直观，
        // 分成两个就会有"快照先跑、命令后跑"的窗口期，表现为
        // `--diag-dispatch` 在 dump 模式下永远看不到效果（这个坑踩过一次）。
        // 合成一次，顺序就由代码本身保证，不依赖框架细节。
        if let Some(path) = dump_state_to.clone() {
            let view_for_dump = view.clone();
            cx.defer(move |cx| {
                if let Some(id) = diag_dispatch {
                    dispatch_command(cx, id);
                }
                // 等首帧渲染完再 dump：窗口一建就 dump 会读到还没登记完的状态。
                write_dump(&view_for_dump, cx, path.as_path(), persist);
                cx.quit();
            });
            // dump 模式到此为止：压力任务、日志灌水这些演示不该跑。
            return;
        }

        // 关窗时收现场。注册点必须在这里（一次性），不能放 render：
        // render 每次重绘都跑一遍，会把同一个回调注册成一堆。
        //
        // 用强引用而不是 weak：关窗时根视图可能已被丢弃，weak 升不上来就什么都存不下，
        // 而这个回调是记录窗口尺寸的最后一次机会。
        {
            let shell = view.clone();
            let slot = outcome_in;
            // ⚠ 这个回调是**进程级**的：任何一个窗口关闭都会触发，包括选项窗。
            // 所以第一件事是判断"关的是不是主窗口"——不判断的话，
            // 关掉选项窗就会被当成"主窗结束"，现场被提前收走；
            // 而主窗关闭时又因为还有选项窗开着，事件循环继续跑，
            // 用户看到一个孤零零的选项窗，它改的配置也已经没有主人可回传。
            // 只取 id（`read` 是去读根视图，不是读窗口）。
            let main_id = main_window.window_id();
            // 主窗的原生句柄：`attach_window` 在开窗闭包里把它填上了，这里读的是填好的值。
            let main_hwnd_for_modal = view.read(cx).main_hwnd;
            cx.on_window_closed(move |cx: &mut App| {
                let main_alive = cx.windows().iter().any(|h| h.window_id() == main_id);

                // 解除模态：把主窗重新启用。**幂等**，多调无妨。
                // 这一句必须在所有关闭路径上都能执行到——收口在进程级的
                // `on_window_closed`，选项窗无论是点「关闭」、点 X、还是按 Esc 都走这里。
                pc_platform::modal::release(main_hwnd_for_modal);

                // 先看选项窗还在不在：它被关掉时**必须**把句柄清掉。
                // 不清的后果不是"多记一个已关的窗口"这么轻——主窗有一层
                // "选项开着就挡住命中"的遮挡层（见 `options_shield`），
                // 句柄留着它就一直挡着，用户会发现主窗点不动、也找不到原因。
                shell.update(cx, |s, cx| {
                    let gone = match s.options_window {
                        Some(h) => !cx.windows().iter().any(|w| w.window_id() == h.window_id()),
                        None => false,
                    };
                    if gone {
                        s.options_window = None;
                        cx.notify();
                    }
                    // 会话编辑窗同理：句柄不清，下次点新建会以为"还开着"而只去激活
                    // 一个已经不存在的窗口。
                    if let Some(h) = s.edit_window {
                        if !cx.windows().iter().any(|w| w.window_id() == h.window_id()) {
                            s.edit_window = None;
                            s.edit_kind = None;
                            cx.notify();
                        }
                    }
                    // 两个模态子窗可能同时开着（选项窗 + 编辑窗）。`release` 是幂等的，
                    // 但关掉其中一个就把主窗放行了——另一个还在，得把它重新禁上。
                    if let Some(h) = s.edit_window {
                        if let Ok(hwnd) = h.update(cx, |_, w, _| crate::hwnd_of(w)) {
                            pc_platform::modal::attach(main_hwnd_for_modal, hwnd);
                        }
                    } else if let Some(h) = s.options_window {
                        if let Ok(hwnd) = h.update(cx, |_, w, _| crate::hwnd_of(w)) {
                            pc_platform::modal::attach(main_hwnd_for_modal, hwnd);
                        }
                    }
                });

                if main_alive {
                    // 关的是选项窗：句柄已在上面清掉了，主窗继续。
                    return;
                }

                // 主窗没了：配套窗口一起收，然后退出。
                // 选项窗是"主窗的设置界面"，主窗不在时它没有意义。
                if let Some(handle) = shell.read(cx).options_window {
                    let _ = handle.update(cx, |_view, window, _cx| window.remove_window());
                }

                let (state, events) = {
                    let s = shell.read(cx);
                    // 事件无论如何都要带回去（要写日志）；现场只在 GUI 模式下落盘。
                    (persist.then(|| s.build_state_doc()), s.events.clone())
                };
                *slot.borrow_mut() = Some(RunOutcome { state, events });
                cx.quit();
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
pub(crate) fn apply_session_change(cx: &mut App, change: &SessionChange) {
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

/// 取窗口的 Win32 句柄（HWND）。拿不到返回 0。
///
/// 只在 Windows 上有意义；其它平台编译不过也没关系——本工程目前只做 Windows。
pub(crate) fn hwnd_of(window: &Window) -> isize {
    // 显式走 trait：`Window` 自己也有个 `window_handle()`，返回的是
    // gpui 的 `AnyWindowHandle`（不是原生句柄），名字撞了。
    match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get() as isize,
        _ => 0,
    }
}

/// 按 id 分发一次 action。
///
/// 抽出来是因为它有两个调用点（GUI 模式的启动诊断、dump 模式的"先执行再快照"），
/// 而两处的**顺序**都关键——写在两个地方迟早会有一处order 写反。
fn dispatch_command(cx: &mut App, id: CommandId) {
    match id {
        CommandId::ToggleTheme => cx.dispatch_action(&ToggleTheme),
        CommandId::ToggleLanguage => cx.dispatch_action(&ToggleLanguage),
        CommandId::ShowPrompt => cx.dispatch_action(&ShowPrompt),
        CommandId::OpenSelfTest => cx.dispatch_action(&OpenSelfTest),
        CommandId::BackHome => cx.dispatch_action(&BackHome),
        CommandId::OpenOptions => cx.dispatch_action(&OpenOptions),
        CommandId::QuitApp => cx.dispatch_action(&QuitApp),
        CommandId::About => cx.dispatch_action(&About),
        CommandId::ToggleSessionTree => cx.dispatch_action(&ToggleSessionTree),
        CommandId::ToggleLogPanel => cx.dispatch_action(&ToggleLogPanel),
        // 这三条 S17 起就有 action 了。**漏在这里的后果特别隐蔽**：
        // 菜单点得动、快捷键有效，只有 `--diag-dispatch` 一声不响什么都不做
        // （实测：诊断跑完还只有 1 个窗口）。
        CommandId::NewFolderCompare => cx.dispatch_action(&NewFolderCompare),
        CommandId::NewTextCompare => cx.dispatch_action(&NewTextCompare),
        CommandId::CloseSession => cx.dispatch_action(&CloseSession),
        CommandId::SaveSession => cx.dispatch_action(&SaveSession),
        CommandId::SaveAsSession => cx.dispatch_action(&SaveAsSession),
        CommandId::EditSession => cx.dispatch_action(&EditSession),
        CommandId::CloseAllSessions => cx.dispatch_action(&CloseAllSessions),
        // `Planned` 没有 action（也不占键位），这条分发永远走不到。
        // 列出来只为穷尽——**加命令时不用回来改这里**。
        CommandId::OpenSession | CommandId::RegisterShellMenu | CommandId::HelpDocs => {}
    }
}

/// 把 app 元信息、视图快照、配置、DPI 合成一份 JSON 写出去。
fn write_dump(view: &Entity<Shell>, cx: &mut App, path: &Path, persist: bool) {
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

    // 菜单结构：组顺序 + 每组的命令。它是"菜单由命令表长出来"这条约定的证据，
    // 也让"菜单里有没有这一项"变成可断言的事，不必靠点坐标去试。
    let menu_page = view.read(cx).menu_page();
    let menu: Vec<serde_json::Value> = view
        .read(cx)
        .commands
        .menu_groups(menu_page)
        .iter()
        .map(|(group, items)| {
            serde_json::json!({
                "group": group,
                "items": items.iter().map(|r| r.id.key()).collect::<Vec<_>>(),
            })
        })
        .collect();
    doc.insert("menu".to_string(), serde_json::Value::Array(menu));
    // 这一套菜单是按哪一页排的：三页三套（主页 4 组 / 两个比较页各 7 组）。
    // 「菜单按页不同」这条判据靠它，不靠数菜单栏上有几个字。
    doc.insert(
        "menu_page".to_string(),
        serde_json::Value::String(menu_page.key().to_string()),
    );

    // 会话页结构：树在不在、多宽、几层、标签几个。
    doc.insert("home".to_string(), view.read(cx).dump_home());

    // 当前是哪一页。判据靠它，不靠截图：
    // 「启动落在主页」「工具 → 地基自检能进去」都得能断言。
    doc.insert(
        "page".to_string(),
        serde_json::json!(view.read(cx).page.key()),
    );
    // 这个实例会不会写 state.json。分离出去的新实例必须是 false（单写者）。
    doc.insert("persist".to_string(), serde_json::json!(persist));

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
                    // ready / planned：菜单里都看得见，planned 点了给说明。
                    // 判据靠它数"还剩几条没接"，不用靠翻代码。
                    "state": row.id.state().key(),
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
    /// 会话树宽度（逻辑像素）。用户拖过分隔线就是他的值。
    ///
    /// 不用 `metrics.tree_width` 直接渲染：那个是**默认值**，一旦允许拖动，
    /// 渲染必须读"这条窗口此刻的宽度"，否则拖完一帧又跳回去。
    tree_width: f32,
    /// 正在拖树宽：`(按下时的鼠标窗口 x, 按下时的树宽)`。
    tree_drag: Option<(f32, f32)>,
    /// 会话树面板显示与否。
    ///
    /// 纯界面现场，所以不住 `pc-core`（那里放的是判定与数据）。
    /// S18 会把它写进 `state.json`：重启保持"上次是展开还是折叠"。
    session_tree_visible: bool,
    /// 会话树里**被收起来**的分组 id。空集合 = 全展开。
    ///
    /// 记"收起的"而不是"展开的"：默认值就是空集合，与旧栈"默认全开"一致；
    /// 反过来记得给每个分组预置一条，忘记预置就变成"打开时全是收起的"。
    tree_collapsed: std::collections::HashSet<&'static str>,
    /// 会话树当前选中的行 id。`None` = 还没点过。
    ///
    /// 按 **id** 不按行号：行号会随着展开/折叠和会话增删漂移，
    /// 按行号记会选中"旁边那一行"。
    /// 树上的光标：**可见行列表的下标**，不是行 id。
    ///
    /// 条目行的 id 是空的（动态行没有静态身份），按 id 记就选不中它们；
    /// 而键盘导航本来就是"在可见行里前后走"，下标是它天然的单位。
    /// 代价：折叠/展开后下标会指向别处——下一帧按同一位置继续，符合手感。
    tree_cursor: Option<usize>,
    /// 树的右键菜单开在哪一行（可见行下标）。`None` = 没开。
    tree_menu: Option<usize>,
    /// 会话树的滚动位置。
    ///
    /// 必须自己持一个：不给 `track_scroll` 时 gpui 内部自己记，而我们要拿它算
    /// 滚动条 thumb 的位置；键盘上下移动也要靠它把选中行滚进视野。
    tree_scroll: ScrollHandle,
    /// 会话树的滚动几何是不是已经量过一帧了。
    ///
    /// 首帧拿不到 `bounds`（布局还没跑），滚动条算不出来；量过一次后补一次重绘，
    /// 之后就不再要——用 `Cell` 是因为 `panel` 只借到 `&Shell`。
    tree_geom_settled: std::cell::Cell<bool>,
    /// 会话树滚动条的拖动状态（每条滚动条一份，不许共用）。
    tree_bar_drag: std::rc::Rc<crate::scroll::DragState>,
    /// 主页「最近会话」网格的滚动位置。
    ///
    /// **只滚这一块，不是整列**：整列要能滚，`quick_panel` 的 `flex_1` 就失效了
    /// （滚动容器按内容算高），快速入口会贴到详情栏下面。
    recent_scroll: ScrollHandle,
    /// 最近会话网格的几何量过一帧没有（和 `tree_geom_settled` 同一个理由）。
    recent_geom_settled: std::cell::Cell<bool>,
    /// 最近会话网格滚动条的拖动状态（每条滚动条一份）。
    recent_bar_drag: std::rc::Rc<crate::scroll::DragState>,
    /// 比较页底部的「日志」面板是否展开。
    ///
    /// 默认收起：它占的是表格的高度，而多数时候用户不看它。
    log_panel_open: bool,
    /// 日志面板的滚动位置。
    ///
    /// 必须自己持一个：不给 `track_scroll` 时 gpui 内部自己记，而我们要拿它算
    /// 滚动条 thumb 的位置与内容总高。
    log_scroll: ScrollHandle,
    /// 日志面板滚动条的拖动状态（每条滚动条一份，不许共用）。
    log_bar_drag: std::rc::Rc<crate::scroll::DragState>,
    /// 标签拖拽：`(哪条, 按下时的 x, 是否已越过起手阈值)`。
    tab_drag: Option<(pc_core::command::SessionId, f32, bool)>,
    /// 拖拽中算出来的**目标位置**（0..标签数-1，已按"移走被拖标签"折算过）。
    tab_hover: Option<usize>,
    /// 每个标签的 `(左边界, 宽度)`（窗口坐标），每帧由 `on_children_prepainted` 刷新。
    ///
    /// 为什么要它：插入位置要按**实际标签边界**算，等宽假设在名字长短不一时会插错。
    /// 宽度也要留着——判"拖到哪"用的是标签**中点**，没有宽度算不出来。
    tab_bounds: Vec<(f32, f32)>,
    /// 标签栏顶边（窗口坐标）。判"松手时在栏内还是栏外"要用它——
    /// 栏外 = 分离，栏内 = 重排。
    tab_strip_top: f32,
    /// 每个**一级菜单按钮**的 `(左边界, 宽度, 顶边, 底边)`（窗口坐标），每帧由
    /// `on_children_prepainted` 刷新，顺序与当前页的菜单组一致。
    ///
    /// 为什么要它：下拉面板要**紧贴它那一级按钮的左下角**。写死 `left(0)` 的结果是
    /// 三个页面的下拉全贴在窗口左边缘（实测被搭档当场指出来）；
    /// 用点击位置当左边界又会偏半个字宽（点在按钮中间）。只能量。
    menu_tab_bounds: Vec<(f32, f32, f32, f32)>,
    /// 主窗的原生句柄。开选项窗时要拿它建立 **系统级模态** 关系
    /// （子窗归它所有 + 它被 `EnableWindow(FALSE)` 禁用）。
    ///
    /// 0 = 还没拿到（`attach_window` 之前）。调用方按"拿不到就不做模态"处理。
    main_hwnd: isize,
    /// **已生效配置的共享单元**。选项窗每帧读它，用来跟主窗保持一致。
    ///
    /// 为什么不让选项窗去读 Shell 实体：那样在 Shell 正被 update 时会 panic
    /// （`--diag-dispatch open_options` 一启动就撞上——新窗口首帧 render
    /// 正好发生在 Shell 的 update 里）。共享一个 `Rc<RefCell<Settings>>`
    /// 是纯内存读，不碰实体借用，也就没有这个时序问题。
    live: Rc<std::cell::RefCell<Settings>>,
    /// 选项窗口的句柄。**只允许一个**。
    ///
    /// 选项窗持有配置的工作副本，点「应用」会把它推回主窗口。
    /// 允许开第二个的后果不是"多一个窗"这么简单：两个工作副本各改一半，
    /// 后应用的覆盖先应用的，用户看到的是"我明明改过"——配置来源不唯一。
    ///
    /// 句柄留着就能判"还开着吗"：`update` 返回 Err = 窗口已关，可以再开一个。
    options_window: Option<WindowHandle<options_window::OptionsWindow>>,
    /// 非会话页：主界面 / 自检页。
    ///
    /// 会话页（文件夹比较、文本比较）**不在这里**——它们跟随会话栈存在，
    /// 由 `ModuleKind` 决定。两套"当前是哪个页面"会打架，所以只留一套：
    /// 会话在栈里时看栈顶，栈空时看这里。
    page: Page,
    /// 本窗口的会话表。
    ///
    /// **Shell 负责会话生死**，会话自己不认识命令模块。
    /// 见 `pc_core::session` 的两级协调说明。
    sessions: SessionTable,
    /// 比较页的数据，按 `SessionId` 与栈一一对应。
    ///
    /// 为什么不合进 `SessionTable`：那边的 `SessionEntry` 是 `Copy` 的轻量身份，
    /// 存的是"这是谁、在哪个模块"；页面数据带字符串（两条路径），复制来复制去没意义。
    /// 两边靠 `SessionId` 对齐，**谁的会话、谁的数据，各存一份，不互相引用**。
    docs: Vec<(pc_core::command::SessionId, compare::CompareDoc)>,
    /// 会话历史（用户保存 / 自动保存两份列表）。
    ///
    /// M2 先进内存；落盘与启动恢复归 S18（那时它从 `state.json` 读进来）。
    store: SessionStore,
    /// 现在是不是"人在主页、会话还在栈里"。
    ///
    /// 旧栈主页是基座，标签栏在旁边——点回主页不等于关会话。所以这个标志与
    /// `sessions.at_home()` 是两件事：后者"栈里没有会话"，前者"有会话但先看主页"。
    viewing_home: bool,
    /// 标签右键菜单：开在哪条标签上。`None` = 没开。
    ///
    /// 存会话号而不是坐标：菜单项作用于"那条会话"，位置只是显示问题；
    /// 存坐标的话标签顺序一变（激活会移到栈顶），菜单就指向错的那条。
    tab_menu: Option<pc_core::command::SessionId>,
    /// 上次设过的窗口标题。**只在真的变了才去动系统窗口**——
    /// 每帧都调 `set_window_title` 会让系统反复重绘标题栏，拖窗口时能看出抖。
    window_title: String,
    /// 会话编辑窗口的句柄。**只允许一个**（两个窗同时编辑同一会话 = 两个工作副本打架）。
    ///
    /// 与选项窗同一个理由：句柄能判"还开着吗"，`bool` 在用户直接关窗时不会复位。
    edit_window: Option<WindowHandle<compare_edit::SessionEditWindow>>,
    /// 当前编辑窗是**哪种类型**的。
    ///
    /// 单独记一份是为了 dump 能断言"点文本会话弹的是文本编辑窗"。
    /// 窗口内部的 `kind` 读不到（`dump` 拿不到 `&mut App`，读不了实体），
    /// 而这条正是用户提过的错：编辑窗单例复用，类型没跟着换。
    edit_kind: Option<ModuleKind>,
    /// 文件系统能力（装配层注入）。界面不直接碰 `std::fs`。
    fs: Rc<dyn FileSystem>,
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
    /// 哪一项的**二级菜单**（浮动面板）开着。
    ///
    /// 二级菜单是**浮层**，不是"在下拉里缩进列出"——旧栈就是右边弹出的一块面板
    /// （`MainForm.pas` 的自绘菜单）。缩进列出来看着像分组，用户还得看半天才明白
    /// "这是另一层"。这里记"哪一项开着"，面板贴着那一行右边缘画。
    submenu: Option<CommandId>,
    /// 悬停/点击到那一行时的纵向坐标（窗口坐标）。二级面板顶端就放在这儿。
    ///
    /// 为什么用鼠标坐标而不是"算行高"：行高由字号、内边距、分隔线共同决定，
    /// 算出来迟早和实际差几像素；鼠标坐标是现成的、且天然就是用户指着的那个位置。
    submenu_y: f32,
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
        page: Page,
        fs: Rc<dyn FileSystem>,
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
        // 「已生效值」的共享单元要在 `config` 被移进结构体之前算好。
        let live = Rc::new(std::cell::RefCell::new(config.effective().clone()));

        // 栈里有会话就直进比较页（S18 恢复出来的那批），别把它们藏在主页后面；
        // 栈空则停在主页。
        let viewing_home = sessions.at_home();
        // 会话历史从现场里来：两份列表各自还原，不在启动时重算（重算等于丢历史）。
        let store = SessionStore::from_parts(
            state.history_saved.clone(),
            state.history_auto.clone(),
        );
        // 树宽来自现场（`state.json`）。存的是 f64，渲染要 f32；夹一次范围，
        // 免得手改出来的 0 或 99999 把界面画歪。
        let (tree_lo, tree_hi) = pc_core::state::TREE_WIDTH_RANGE;
        let tree_width = (state.ui.tree_width.clamp(tree_lo, tree_hi)) as f32;
        Self {
            theme,
            metrics,
            title: title.into(),
            config,
            i18n: I18n::new(lang),
            commands,
            sessions,
            docs: Vec::new(),
            store,
            viewing_home,
            fs,
            tree_width,
            tree_drag: None,
            session_tree_visible: true,
            tree_collapsed: session_tree::default_collapsed(),
            tree_cursor: None,
            tree_menu: None,
            tree_scroll: ScrollHandle::new(),
            tree_geom_settled: std::cell::Cell::new(false),
            tree_bar_drag: crate::scroll::DragState::shared(),
            log_panel_open: false,
            log_scroll: ScrollHandle::new(),
            log_bar_drag: crate::scroll::DragState::shared(),
            recent_scroll: ScrollHandle::new(),
            recent_geom_settled: std::cell::Cell::new(false),
            recent_bar_drag: crate::scroll::DragState::shared(),
            tab_drag: None,
            tab_hover: None,
            tab_bounds: Vec::new(),
            tab_strip_top: 0.0,
            menu_tab_bounds: Vec::new(),
            main_hwnd: 0,
            live,
            options_window: None,
            tab_menu: None,
            window_title: String::new(),
            edit_window: None,
            edit_kind: None,
            page,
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
            submenu: None,
            submenu_y: 0.0,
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
        self.main_hwnd = hwnd_of(window);
        self.capture_bounds(window);
        cx.observe_window_bounds(window, |this, window, _cx| {
            this.capture_bounds(window);
        })
        .detach();
        // 窗口失去激活就收起菜单（含二级浮层）。
        //
        // 主菜单是自绘的，没有系统菜单那套"点别处自动关"的行为——不主动收，它就一直
        // 挂在那儿盖着页面，用户切回来还以为"菜单本来就该是开着的"。
        cx.observe_window_activation(window, |this, window, cx| {
            // 只在**失活**时收：激活回来时不该顺手关掉用户刚打开的东西。
            // （gpui 在通知观察者之前就把 `active` 设好了，这里读到的是新值。）
            if window.is_window_active() {
                return;
            }
            if this.menu_open.is_some() || this.submenu.is_some() || this.tree_menu.is_some() {
                this.menu_open = None;
                this.submenu = None;
                this.tree_menu = None;
                cx.notify();
                // 再让系统立刻重画客户区：浮层画在客户区里，**少画一帧就等于没关**
                // （失活窗口可能推迟出帧，用户看到的就是"菜单还挂着"）。
                pc_platform::repaint::invalidate(this.main_hwnd);
            }
        })
        .detach();
    }

    /// 退出时整份重算现场。
    ///
    /// 会话栈每次现算而不是增量维护：栈是此刻的真相，增量维护迟早和它对不上。
    fn build_state_doc(&self) -> StateDoc {
        let mut doc = self.state.clone();
        doc.format = pc_core::state::SUPPORTED_FORMAT;
        // 树宽是这一帧的真相，不是启动时那份。
        doc.ui.tree_width = self.tree_width as f64;
        doc.sessions = self
            .sessions
            .stack()
            .iter()
            .map(|e| {
                // 页面数据按会话号找；找回会话必须连两条路径一起写，
                // 否则下次启动只能恢复出"知道有这么个会话、但打不开"的空壳。
                let doc = self
                    .docs
                    .iter()
                    .find(|(id, _)| *id == e.id)
                    .map(|(_, d)| d);
                SavedSession {
                    module: e.module.key().to_string(),
                    kind: doc.map(|d| d.kind.key().to_string()).unwrap_or_default(),
                    left: doc.map(|d| d.left.clone()).unwrap_or_default(),
                    right: doc.map(|d| d.right.clone()).unwrap_or_default(),
                    name: doc
                        .map(|d| compare::auto_name(&d.left, &d.right))
                        .unwrap_or_default(),
                }
            })
            .collect();

        // 会话历史：两份列表各自落盘。**每次写现场都整份覆盖**——
        // 增量合并会让"删了一条会话，下次启动它又回来了"。
        doc.history_saved = self.store.saved().to_vec();
        doc.history_auto = self.store.auto().to_vec();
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
    fn on_files_dropped(&mut self, paths: &[std::path::PathBuf], cx: &mut Context<Self>) {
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
        self.accept_compare_paths(paths, cx);
    }

    /// 拖进来**两个**路径 = 想比这两样。
    ///
    /// 只处理"两个"这一种：一个 / 三个都不猜——猜错的代价是给用户开一条他没要的会话，
    /// 还得自己去关。数量不对就只留日志那条记录。
    ///
    /// 落点规则：
    /// - 正看着比较页 → 填进当前会话的两侧（把路径换掉）；
    /// - 在主页 → 按拖进来的类型开一条新会话（两个目录 = 文件夹比较，两个文件 = 文本比较）。
    fn accept_compare_paths(&mut self, paths: &[std::path::PathBuf], cx: &mut Context<Self>) {
        if paths.len() != 2 {
            return;
        }
        let text = |p: &std::path::PathBuf| p.to_string_lossy().to_string();
        let (a, b) = (text(&paths[0]), text(&paths[1]));

        // 类型由**拖进来的东西**决定，不由当前页面决定：
        // 在一张文件夹比较页上拖进两个文件，用户要的是文本比较，不是"把这两个文件填进目录槽"。
        let kind = match (self.fs.is_dir(&a), self.fs.is_dir(&b)) {
            (Some(true), Some(true)) => ModuleKind::Folder,
            (Some(false), Some(false)) => ModuleKind::Text,
            // 一个目录一个文件：说不清要哪种比较。不猜，摆一句话出来。
            _ => {
                self.prompt = Some(PromptRequest::message(
                    keys::DROP_MISMATCH_TITLE,
                    keys::DROP_MISMATCH_BODY,
                ));
                return;
            }
        };
        self.open_or_activate(kind, a, b, cx);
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
        // **兜底**：模态没建立时，主窗的命令一律不执行。
        //
        // 正常情况下模态由系统做（`pc_platform::modal`：主窗被 `EnableWindow(FALSE)`），
        // 输入根本到不了这里。但拿不到 HWND 时（`main_hwnd == 0`，
        // 比如窗口还没 attach、或平台不支持）模态就没建立——那时如果不管，
        // 用户又能一边开着选项一边在主窗切语言，两边立刻不一致（实报过）。
        //
        // 所以这条不是"重复拦一遍"，是**只在那条路走不通时才拦**。
        // 放行两条：再次打开选项（等于"把它提到前面"）、退出（用户想走）。
        if self.options_window.is_some()
            && self.main_hwnd == 0
            && !matches!(id, CommandId::OpenOptions | CommandId::QuitApp)
        {
            if let Some(handle) = self.options_window {
                let _ = handle.update(cx, |_view, window, _cx| window.activate_window());
            }
            return;
        }

        // 还没接实现的命令：**统一在这里拦一次**，不散到每个分支里。
        //
        // 为什么要给菜单留这些项：规划里的菜单是成品形态，功能要一档一档接。
        // 不列出来用户不知道软件将来有什么；置灰禁用又会被当成"坏了"。
        // 所以列出来、点一下说清楚——这句话必须每条命令都一致，
        // 写在 run_command 入口就是"只有一处"。
        if id.state() == CommandState::Planned {
            self.show_planned(id);
            return;
        }
        match id {
            CommandId::ToggleTheme => self.toggle_theme(cx),
            CommandId::ToggleLanguage => self.toggle_language(),
            CommandId::ShowPrompt => self.open_prompt_demo(),
            CommandId::OpenOptions => self.open_options_window(cx),
            CommandId::OpenSelfTest => self.open_self_test(),
            CommandId::BackHome => self.back_home(),
            CommandId::QuitApp => cx.quit(),
            CommandId::About => self.show_about(),
            CommandId::ToggleSessionTree => self.toggle_session_tree(),
            CommandId::ToggleLogPanel => {
                self.log_panel_open = !self.log_panel_open;
                cx.notify();
            }
            // 「打开会话」与「帮助」仍是 Planned，上面入口已经拦掉，走不到这里。
            // 新建比较 = **先弹会话编辑窗**，确定后才开会话页。
            // 直接在主页开会话页等于"新建 = 立刻得到一张打不开的页面"（旧栈是编辑窗在前）。
            CommandId::NewFolderCompare => self.open_session_editor(ModuleKind::Folder, cx),
            CommandId::NewTextCompare => self.open_session_editor(ModuleKind::Text, cx),
            CommandId::CloseSession => self.close_active_session(cx),
            CommandId::CloseAllSessions => self.close_all_sessions(cx),
            CommandId::SaveSession => self.save_active_session(false, cx),
            // 另存为 = 开编辑窗改名/改路径，确认后新增一条副本（文档 §5.1）。
            CommandId::SaveAsSession => self.save_as_target_session(cx),
            CommandId::EditSession => self.edit_target_session(cx),
            // 「注册右键菜单」是一条**导航**：打开选项窗的「右键菜单」页。
            // 真正的写入在那一页的按钮上——不能让一条菜单项直接改注册表，
            // 用户还没看见"当前注册没注册"就被改了。
            CommandId::RegisterShellMenu => {
                self.open_options_window_at(Some(crate::option_view::PAGE_SHELL), cx)
            }
            // 上面开头已经拦过 Planned 并 return 了，这几条走不到。
            // 列出来只为让 match 穷尽——**加命令时不用回来改这里**。
            CommandId::OpenSession | CommandId::HelpDocs => {}
        }
    }

    /// 点了一条还没实现的命令。
    ///
    /// 附注写命令键名：它不是给用户看的句子（`docs/CONVENTIONS.md` · 文案：句子里不放变量），
    /// 但"刚才点的是哪条"必须留得下证据——不然用户报"点了没反应"时无从查起。
    fn show_planned(&mut self, id: CommandId) {
        self.prompt = Some(
            PromptRequest::message(keys::PROMPT_PLANNED_TITLE, keys::PROMPT_PLANNED_BODY)
                .with_note(id.key()),
        );
    }

    /// 关于：版本与阶段。
    ///
    /// 只报**能验证的事实**（版本号来自 Cargo，阶段来自这一档做到哪），
    /// 不写"功能强大"这类话——那种句子对用户没有任何用。
    fn show_about(&mut self) {
        self.prompt = Some(
            PromptRequest::message(keys::ABOUT_TITLE, keys::ABOUT_BODY)
                .with_note(format!("v{}", env!("CARGO_PKG_VERSION"))),
        );
    }

    /// 切到地基自检页。
    ///
    /// 只改 `page`，不动会话栈：自检页不是会话，它没有"关闭"这件事，
    /// 也就没有进出栈的语义（会话才有）。
    fn open_self_test(&mut self) {
        self.page = Page::SelfTest;
        self.viewing_home = true;
    }

    /// 回主界面。
    ///
    /// **不清会话栈**：主页是基座，会话还在栈里（旧栈也是这样——主页与标签并存，
    /// 点回主页不等于把手上的比较关掉）。要清就显式关会话。
    /// 清栈的写法会让"回主页看一眼再回来"变成"会话全没了"。
    fn back_home(&mut self) {
        self.page = Page::Home;
        self.viewing_home = true;
    }

    /// 明暗互切。
    ///
    /// **写配置，不只在内存里翻**。M1 是直接 `self.theme = self.theme.toggled()`，
    /// 于是主窗（内存里的主题）与选项窗（按 `config.effective()` 重建）各说各话：
    /// 菜单切成深色、选项窗还是浅色，重启又回到浅色。
    ///
    /// 病根是"同一个事实两处存"。现在只有一处：配置。切主题 = 改配置 → `adopt_config`
    /// 统一重建主题/度量/字体并写盘，与"在选项窗里改主题再应用"走**同一条路**。
    fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        let next = match self.settings().ui.theme.as_str() {
            "dark" => "light",
            _ => "dark",
        };
        let mut cfg = self.config.clone();
        if let Err(e) = cfg.set("ui.theme", next) {
            // 不静默：写不进去要让用户知道，否则他按了快捷键以为生效了。
            self.prompt = Some(
                PromptRequest::message(keys::PROMPT_CONFIG_FAILED_TITLE, keys::PROMPT_CONFIG_FAILED_BODY)
                    .with_note(e),
            );
            return;
        }
        self.adopt_config(cfg, cx);
    }

    /// 只用内置包互切：外部 `.lang` 在启动时加载，运行中不重读文件
    /// （界面层不做文件 IO）。重载外部包要等命令系统接上平台层。
    fn toggle_language(&mut self) {
        let next = if self.i18n.tag() == "zh-CN" {
            "en-US"
        } else {
            "zh-CN"
        };
        self.set_language(next);
    }

    /// 切到指定语言。菜单二级项与快捷键都走这里——**只留一条改语言的路**。
    pub(crate) fn set_language(&mut self, tag: &str) {
        let (pack, _) = pc_core::lang::load(tag, None);
        self.i18n = I18n::new(pack);
    }

    /// 打开选项窗口。
    ///
    /// **独立窗口**，不是盖在主界面上的遮罩：选项是"一次配置、长时间停留"的场景，
    /// 遮罩版只能挤在主窗口里（实测 620 宽），页多字小。独立窗口可以拉大、能挪到副屏。
    fn open_options_window(&mut self, cx: &mut Context<Self>) {
        self.open_options_window_at(None, cx);
    }

    /// 打开选项窗，并**停在指定那一页**（`None` = 上次/默认页）。
    ///
    /// 分出一个带页参数的原因：菜单里「注册右键菜单」是一条导航，
    /// 它得把用户直接送到「右键菜单」页；停在「常用」页等于让人自己找。
    fn open_options_window_at(
        &mut self,
        page: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        // 已经开着就把它提到前面，不再开第二个。
        //
        // `update` 成功 = 窗口还活着（顺手激活它）；失败 = 已经关了，句柄作废。
        // 用句柄而不是一个 `bool` 标记：bool 在"用户直接关窗"时不会复位，
        // 于是第二次点选项就再也开不出来——那比开两个更难查。
        if let Some(handle) = self.options_window {
            // 已经开着：提到前面，并且**如果要求了页就跳过去**——
            // 用户从菜单点「注册右键菜单」，窗口却停在「常用」页，等于没导航。
            let jumped = handle.update(cx, |view, window, cx| {
                window.activate_window();
                if let Some(key) = page {
                    view.jump_to(key);
                    cx.notify();
                }
            });
            if jumped.is_ok() {
                return;
            }
            self.options_window = None;
        }

        let shell = cx.entity().downgrade();
        let owner_hwnd = self.main_hwnd;
        let cfg = self.config.clone();
        let live = self.live.clone();
        let tag = self.i18n.tag().to_string();
        let title = self.i18n.t(keys::OPT_TITLE).to_string();
        let focus = cx.focus_handle();

        let bounds = WindowBounds::Windowed(Bounds::new(
            point(px(180.0), px(140.0)),
            // 680 而不是 620：定时间隔的下拉展开有五项（关闭 / 10 / 5 / 2 / 1 分钟），
            // 就地展开会把"排除系统文件夹"那一行挤出窗口（实测）。
            size(px(780.0), px(680.0)),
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
                // **系统级模态**：子窗归主窗所有，主窗被禁用。
                // 这一步之后，主窗收不到鼠标/键盘/焦点——应用层不用再自己盖遮罩、
                // 也不用拦快捷键（拦的那道只剩兜底，见 `run_command`）。
                pc_platform::modal::attach(owner_hwnd, hwnd_of(window));
                // 语言包用内置的当前语言；外部 `lang/<tag>.lang` 的覆盖在 M1 不重读，
                // 因为窗口不碰文件（见 `docs/CONVENTIONS.md` · 谁碰磁盘）。M6 接配置加载器后统一。
                let (pack, _) = pc_core::lang::load(&tag, None);
                cx.new(|cx| options_window::OptionsWindow::new(cfg, shell, live, pack, focus, cx))
            },
        );
        if let Ok(handle) = &opened {
            self.options_window = Some(handle.clone());
            if let Some(key) = page {
                // 刚开出来的窗口，跳到指定页。失败（窗口秒关）不影响主流程。
                handle
                    .update(cx, |view, _window, cx| {
                        view.jump_to(key);
                        cx.notify();
                    })
                    .ok();
            }
        }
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
    pub(crate) fn adopt_config(&mut self, cfg: ConfigService, cx: &mut Context<Self>) {
        let before = self.settings().clone();
        let changed = pc_core::option_spec::diff(&before, cfg.effective());
        let lang_changed = cfg.effective().ui.language != before.ui.language;

        self.config = cfg;

        // 键位可能刚改过（选项窗的快捷键页）：重建命令表并**重装绑定**。
        //
        // 必须先 `clear_key_bindings`：gpui 的 `bind_keys` 是**追加**，不清的话
        // 旧键位还留着——改走的那个键照样生效，新键位再叠一条，
        // 同一组键会触发两个动作（这类 bug 从界面上完全看不出来）。
        // 本项目没有别的键位来源（全在命令表里），清空是安全的。
        self.commands = CommandTable::build(&self.settings().keymap);
        cx.clear_key_bindings();
        cx.bind_keys(self.commands.key_bindings());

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

        // 先把"已生效值"写进共享单元：选项窗每帧拿它比对，用来保持一致。
        *self.live.borrow_mut() = self.settings().clone();

        // 选项窗：**推一次 + 让它自己拉**，两条各管一半。
        //
        // · 推：这里改完立刻同步过去，用户看不到中间那一帧的旧样子。
        //   此刻调用栈在 Shell 里，`handle.update` 到选项窗不会重入自己
        //   （从选项窗 apply 进来那条已经 `cx.defer` 到下一帧了）。
        // · 拉：选项窗每帧自己也比一次已生效值（`options_window::render` 开头）。
        //   推失败（窗口刚关、句柄失效）也不影响最终一致——下一帧它会自己发现。
        if let Some(handle) = self.options_window {
            let live = self.settings().clone();
            let svc = self.config.clone();
            if handle
                .update(cx, |view, _window, cx| {
                    view.adopt_effective(live, svc);
                    cx.notify();
                })
                .is_err()
            {
                // 窗口已经关了：句柄作废，别再拿它当"还开着"。
                self.options_window = None;
            }
        }
        // 顺带让其它窗口重画一帧（拉取兜底靠它触发）。
        cx.refresh_windows();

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

        // 窗口标题跟着**当前页**走：比较页带会话名，主页只写程序名。
        //
        // 只看活动会话名是不够的——回主页时会话栈还在（栈里还有那条），
        // 于是主页的标题栏仍写着 `t.txt - Plain Compare`，看着像"还在比较页"
        // （实测踩到）。标题是唯一"永远看得见"的位置，不能报错的页名。
        {
            let base = self.title.to_string();
            let want = match (self.showing_compare(), self.active_name()) {
                (true, Some(name)) => format!("{name} - {base}"),
                _ => base,
            };
            if want != self.window_title {
                window.set_window_title(&want);
                self.window_title = want;
            }
        }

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
        let drop_weak = cx.entity().downgrade();

        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(ui_family)
            // 根元素兜底字号：**没有显式 `text_size` 的文字一律按正文字号走**。
            // 不兜的话它会掉回 gpui 的窗口默认字号（跟主题无关），
            // 于是"改界面字号"时总有几处字纹丝不动——用户看到的就是"设置没生效"。
            .text_size(px(theme.font_size(FontRole::Body)))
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
                    // 选项是独立窗口，Esc 由它自己处理。
                    // 顺序：先收菜单（它是"最外层"的浮层），再关提示框。
                    if this.menu_open.is_some() || this.submenu.is_some() {
                        this.close_menu();
                        cx.notify();
                        return;
                    }
                    if this.prompt.is_some() {
                        this.prompt = None;
                        cx.notify();
                    }
                },
            ))
            // 左键按下就收「会话树右键菜单」。它长在树那一列里，挡板盖不到内容区
            // （见 `session_tree::tree_menu` 的注释），所以改在这里统一收：
            // 事件从命中元素往根上冒泡，卡片自己的「打开/删除」先执行并置空，
            // 冒到这里已经是 None，不会重复动作。
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(
                    |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                        if this.tree_menu.take().is_some() {
                            cx.notify();
                        }
                    },
                ),
            )
            .key_context(SCOPE_ROOT)
            .track_focus(&focus_handle)
            .child(menu_bar)
            // 页面正文。主界面与会话页在这里分家：
            //   · Home / SelfTest 由 `self.page` 决定（非会话页）
            //   · 会话页由会话栈决定（S17 接进来），不走这个 match
            // 正文。早先在这里挂过"鼠标进正文就收菜单"，**撤掉了**：
            // 下拉是 deferred 画在正文之上的兄弟，命中测试并不能保证菜单里的移动不落到
            // 这层上——结果是鼠标在菜单里一动就把菜单收了（二级面板也就永远进不去）。
            .child(if self.page == Page::Home {
                // 主页 / 比较页的分家：**会话在栈里且没被"回主页"按住**时才画比较页。
                // 两个条件都要，缺一个就出毛病：
                // 只看栈 → 点了"返回主界面"还赖在比较页上；
                // 只看标志 → 关掉最后一个会话后停在空的比较页上。
                if self.showing_compare() {
                    self.compare_page(cx)
                } else {
                    self.home_page(cx)
                }
            } else {
                self.self_test_page(cx)
            })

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
            // 选项开着时主窗不再蒙任何东西：降权由 `pc_platform::modal` 的系统级
            // "收不到输入"承担（owner 窗口被 `EnableWindow(FALSE)`，标题栏随之灰化）。
            // 自绘一层半透明蒙版必然把主题色洗淡，而选项窗是独立窗口、用的是同一个主题，
            // 两边一对比就是"颜色不一致"——视觉降权与主题一致性不可兼得，这里选后者。
            // 系统文件拖放。**类型参数必须是 `ExternalPaths`**（见 `on_files_dropped`
            // 的注释：gpui 把系统拖放翻译成内部拖放，载荷类型就是它）。
            // 元素级 `on_drop` 只给 `&T` 拿不到实体，所以降级成 weak 再 update。
            // 拖拽标签的"松手"挂在根上：元素级只有落在元素上才触发，
            // 而拖出标签栏（要分离）时鼠标已经不在标签栏里了。
            // 拖树宽：按下时在把手上记了起点（`tree_drag`），位移在这里算。
            //
            // 挂根元素而不是把手：根铺满整窗，鼠标拖到哪儿都收得到；元素级
            // `on_mouse_move` 只在鼠标停在那 8px 上时才来，一甩出去就断线。
            .on_mouse_move(cx.listener(
                |this: &mut Shell, ev: &MouseMoveEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                    let Some((x0, w0)) = this.tree_drag else {
                        return;
                    };
                    // 按钮松了却没收到 up（焦点跳走、拖出窗口）：就地收尾，
                    // 否则下次鼠标一动树宽就自己跑。
                    if !ev.dragging() {
                        this.tree_drag = None;
                        return;
                    }
                    let (lo, hi) = pc_core::state::TREE_WIDTH_RANGE;
                    let want = w0 + (f32::from(ev.position.x) - x0);
                    let nw = want.clamp(lo as f32, hi as f32);
                    if (nw - this.tree_width).abs() > 0.5 {
                        this.tree_width = nw;
                        cx.notify();
                    }
                },
            ))
            .on_mouse_up(MouseButton::Left, cx.listener(
                |this: &mut Shell, ev: &MouseUpEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                    let x = f32::from(ev.position.x);
                    let y = f32::from(ev.position.y);
                    let h = this.metrics.row_height.value();
                    Shell::finish_drag(this, x, y, h, cx);
                },
            ))
            .on_drop(move |paths: &ExternalPaths, _window, cx: &mut App| {
                let files: Vec<std::path::PathBuf> = paths.paths().to_vec();
                drop_weak
                    .update(cx, |this, cx| {
                        this.on_files_dropped(&files, cx);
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
            // 会话树：行数 + 滚动几何（`max_offset > 0` 才说明内容溢出、列表真能滚）。
            "tree": session_tree::dump(self),
            // 右下「最近会话」网格的内容（与界面同一份排序结果）。
            "recent": self.recent_names(),
            // 标签栏此刻在不在：主页上不该有（树 + 当前会话卡已经回答了同一件事）。
            // 报的是**画的那一处**用的判据（`tabs_visible`），两边不会各说各的。
            "tabs_visible": self.tabs_visible(),
            // 树宽：判据要能断言"拖完存下来的就是这个数"。
            "tree_width": self.tree_width,
            "a11y": self.dump_a11y(),
            "clipboard": self.dump_clipboard(),
            "fs": self.dump_fs(),
            "prompt": self.dump_prompt(),
            // 比较页：S17 的判据（进没进来、两侧就绪没有）都在这。
            "compare": self.dump_compare(),
            // 标签栏：S19 的判据（有几个标签、哪个是活动、关一个少一个）。
            "tabs": self.dump_tabs(),
            // 日志写入状态：正常为 null。异常时界面会同步显示一行提示，
            // 这里让它可断言——"界面说有"和"dump 说有"必须是同一件事。
            // 日志：写入异常 + **登记表** + 收发计数。
            //
            // 登记表进 dump 是为了回答"这条为什么没记"——没有它，
            // 用户只能说"我明明打开了日志却没内容"，我们只能猜。
            "menu": {
                "open": self.menu_open,
                "page": self.menu_page().key(),
                "groups": self
                    .commands
                    .menu_groups(self.menu_page())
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
