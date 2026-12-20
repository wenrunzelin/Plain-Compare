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
use std::sync::Arc;

// ---- 四域目录（2026-12-16 迁移；旧根路径先经下方重导出保留，调用点分批改）----
/// 基座域：任何软件都可能需要的通用能力（主题/语言/通用控件/提示基座/快捷键第一站机制）。
mod foundation;
/// 应用域：本比较软件的产品规格与主壳装配（命令表/配置/选项窗/菜单/外壳流程/自检/快照）。
mod app;
/// 会话管理：主页/标签栏/会话树/会话编辑窗/会话打开与保存收尾。
mod session;
/// 文件夹比较页：比较页骨架/扫描投影/表格/树/地址栏/右键菜单/复制对齐/工具栏。
mod folder;
/// 文本比较页：文本页壳层 + 文本视图（`view/` 子目录）。
mod text;

// 兼容旧根路径（临时 `pub(crate) use`；调用点全部迁移后删除）。
pub use app::option_view;
#[allow(unused_imports)]
pub(crate) use app::{
    address, async_dump, commands, config_host, empty_page, heartbeat, menu_bar, options_window, page,
    page_view, paint, progress, self_test, shell_boot, shell_cmd, shell_dump, shell_glue, shell_ops,
    shell_prompt, shell_render, status,
};
#[allow(unused_imports)]
pub(crate) use foundation::{
    button, i18n, input, metrics, prompt_dialog, scroll, shortcuts, theme, trace,
};
#[allow(unused_imports)]
pub(crate) use folder::{
    ctx_menu, page as compare, selection, table, toolbar,
};
#[allow(unused_imports)]
pub(crate) use session::{home, ops, session_shell, session_tree, tabs};
#[allow(unused_imports)]
pub(crate) use text::{text_wrap, view};

use gpui::*;
use pc_core::cancel::{CancelToken, TaskStatus};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use pc_core::command::{CommandId, CommandState, ModuleKind, SCOPE_ROOT};
use pc_core::session::{SessionChange, SessionTable};
use pc_core::integration::FileSystem;
use pc_core::lang::{keys, LangPack};
use pc_core::a11y::{AccessNode, AccessRole, AccessState, AccessTree};
use pc_core::dragdrop::{DropRecord, DropTargetSpec, DropTargets, PayloadKind};
use pc_core::prompt::PromptRequest;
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

use commands::{
    About, BackHome, CloseAllSessions, CloseSession, EditSession, FilterAll, FilterDifferences,
    FilterSame, NewFolderCompare, NewTextCompare, OpenOptions, OpenSelfTest, QuitApp,
    SaveAsSession, SaveSession, ScopeRegistry, ShowPrompt, SwapSides, ToggleLanguage,
    ToggleLogPanel, ToggleSessionTree, ToggleTheme, ToggleToolbar,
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
pub(crate) use theme::ViewStyle;

pub use app::run::{run, LogProblem, RunOutcome, StartupOptions};
pub(crate) use shell_glue::*;

/// 把会话变更转告命令模块。
///
/// **只有 Shell 调它**——会话本身不认识 `ScopeRegistry`。
/// 这条边界让命令模块与会话彻底解耦：将来换命令实现、或把会话挪到别的 crate，
/// 会话那边一行都不用改。
impl Shell {
    /// 有没有浮层开着（菜单 / 二级菜单 / 右键菜单 / 标签菜单）。
    ///
    /// 只回答"键盘该不该先给浮层"，不涉及浮层内部怎么处理——
    /// 那属于浮层自己。查找条与行内改名框**不算**浮层：它们的键由元素自己接（三站）。
    pub(crate) fn overlay_open(&self, _cx: &App) -> bool {
        if self.menu_open.is_some()
            || self.ctx_menu_open()
            || self.session_chrome.tab_menu().is_some()
        {
            return true;
        }
        false
    }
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
/// 提示回答之后要做什么。
///
/// 提示本身只回答"用户点了哪个按钮"（`PromptResult`），**不携带业务动作**：
/// 动作放在这里，由 `on_prompt_result` 一处分发。于是"覆写确认"与"关页确认"
/// 共用同一套提示，不必各写一条回调。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PromptAction {
    /// 覆写确认：答「是」→ 只存这一侧。
    SaveSide(usize),
    /// 覆写确认：答「是」→ 存所有脏的侧。
    SaveAllDirty,
    /// 关脏页：答「是」→ 先存再关；答「否」→ 不存直接关。
    CloseDirty(pc_core::command::SessionId),
    /// 脏行撞线：答「是」→ 先保存；答「否」→ 继续编辑（这次操作完成后自动保存）。
    BudgetSave(usize),
    /// 一次操作就超出宽容度：只能先保存（消息框，确认即存）。
    BudgetTooBig(usize),
    /// 超大文件第一次保存：答「是」→ 照常保存（这一场不再问）；答「否」→ 不存。
    HugeSave(usize),
    /// 有未保存改动时点「重新载入」：保存并重载 / 放弃并重载 / 取消。
    ReloadDirty,
    /// 心跳发现磁盘文件被外部改过：确认 → 重新载入这几侧（丢弃本页未保存改动）。
    ExternalChanged(Vec<usize>),
}

pub struct Shell {
    theme: Theme,
    metrics: Metrics,
    title: SharedString,
    /// 配置宿主（Shell 收口）：配置服务 + 选项窗单例 + 共享已生效值 + 落盘/语言通道。
    /// 写只走 `self.config.set()`（Deref 到 ConfigService），读走 `self.settings()` 快照。
    config: crate::app::config_host::ConfigHost,
    i18n: I18n,
    commands: CommandTable,
    /// 软件级快捷键管理器（第一站 + 当前活动页/页级水道登记；见 `common/shortcuts.rs`）。
    shortcuts: crate::commands::ShortcutManager,
    /// 长任务状态。进度与取消按钮都读它。
    task: TaskStatus,
    /// 正在跑的任务的取消信号；没有任务时为 `None`。
    ///
    /// 存它是因为取消按钮要拿到"当前这一份"的旗，而任务自己也要在
    /// 每批之后检查**同一面**旗——两边拿到的必须是同一个 `Arc`。
    task_token: Option<CancelToken>,
    /// 会话树面板显示与否。
    ///
    /// 纯界面现场，所以不住 `pc-core`（那里放的是判定与数据）。
    /// S18 会把它写进 `state.json`：重启保持"上次是展开还是折叠"。
    /// 文本页左右两栏的编辑器。
    ///
    /// **一份组件挂两处**：行为（按键、右键、折行、行号、着色）只有
    /// `edit_demo` 里那一份；这里存的只是两个实例，将来改行为只改一处，
    /// 两栏同时生效。页面自己**不复制**任何编辑逻辑，只做装配与转发。
    ///
    /// 第一个字段是**这份编辑器属于哪条会话**（用左侧路径当键）：切会话时
    /// 键对不上就先不显示，免得把上一条会话的内容顶到新会话的脸上。
    // ⚠ 文本页的四个实体（两栏编辑器 + 两条单行框）与它们的订阅**不在这里**：
    // 它们属于**会话**（`CompareDoc.text_panes`）。Shell 上只留一个槽位的话，
    // 开第二条文本会话就把第一条顶掉，切回去只能空着——2026-11-18 搭档实报。
    /// 最近一次"有焦点的那一栏"（`true` = 左）。
    ///
    /// 只做**路由兜底**，不是数据副本：点工具栏/菜单那一刻焦点可能已经离开正文，
    /// 那时 `is_focused` 谁都问不出来，命令就会落回"还没接"（2026-11-16 搭档点破）。
    /// 页面每帧把"当前谁有焦点"记在这里，焦点空了就用上一次的值。
    /// **哪一栏有焦点**——存的是**名字**（数据侧 0/1），不是屏幕左右。
    ///
    /// 2026-12-11 改（"栏自己报名字"）：原来是 `Option<bool>`，写入按**位置**（屏幕左 = true），
    /// 读取却有三处当**名字**用（`named(0)` / `pane_of(0)` / 选区落在哪侧）——
    /// 用户一按交换，"焦点在哪栏"就说反了，症状正是"改这栏、动那栏"。
    /// 现在只存名字；要位置由 `TextPanes::name_at` 现算。
    /// 诊断：`--diag-text-caret/sel` 记下最后一次设置的那一侧（只给 `diagnostic` 行操作用）。
    diag_text_side: Option<usize>,

    /// 页级展示宿主（SM-07）：主页树/最近网格与标签栏的 gpui 实体与几何。
    session_chrome: crate::session::chrome::SessionChrome,
    /// 文件夹页诊断队列与开关（Shell 收口：定义归 `folder/page/diag.rs`）。
    folder_diag: crate::folder::page::FolderDiag,
    /// 文本页壳层守卫状态（Shell 收口：定义归 `text/shell_state.rs`）。
    text_shell: crate::text::shell_state::TextShellState,
    /// 表格的滚动状态。`uniform_list` 自己维护偏移，但**它不画滚动条**——
    /// 滚动条仍用 `crate::scroll` 那一份自绘实现，读的是它内部的 `base_handle`。
    /// 表格滚动条的拖动状态。
    /// 表格滚动条的首帧补画标记（同 `tree_geom_settled`）。
    /// 比较页表格**这一帧实际构造了几行**（虚拟化的效果指标）。
    ///
    /// 放在 `Shell` 上而不是 `CompareDoc` 里：它是渲染过程的产物，不是数据。
    /// 判据靠它断言"元素数不随总行数增长"——十万行时这个数应该还是几十。
    /// 定时重新比较的**代次**。装一次定时器 +1。
    ///
    /// gpui 的 timer 没法取消，只能让老任务自己发现"我这代已经作废"再退出：
    /// 启动、改间隔、手动刷新、切会话都重新装一次，所以任何时刻只有最后一代在跑。
    /// 不做这件事的话，改一次间隔就多一个循环，表现为"越改刷得越快"。
    auto_refresh_gen: u64,
    /// 全软件唯一心跳槽（活动页单槽任务；槽空即停）。
    heartbeat: crate::heartbeat::HeartbeatSlot,
    /// 当前唯一心跳任务的句柄；顶替/注销时丢弃即取消。
    heartbeat_task: Option<gpui::Task<()>>,
    /// dump 模式（`--dump-state`）：不跑后台任务，同步建树——
    /// 否则快照会在后台还没跑完的时候被写走，读出来是空表。
    dump_mode: bool,
    /// 比较页底部日志面板的页级现场（展开态 / 滚动句柄 / 拖动状态）。
    log_panel: crate::app::page_view::LogPanelState,
    /// 提交被驳回的那个输入框：等提示框关掉之后，把焦点**还回这个框**。
    ///
    /// 为什么要有它：提示框一出来焦点就走了，而地址栏的同步逻辑看到"没聚焦"就把
    /// 框里的字换回原路径 —— 用户刚打的字凭空消失，还得重打一遍。
    ///
    /// 存 `FocusHandle` 而不是"哪一侧"：驳回 + 弹提示 + 还焦点是**编辑控件的通用
    /// 动作**，将来重命名框、查找框要用同一套，不该再写一份"哪一格"的编号
    /// （2026-11-07 搭档定：调教好的行为要能复用）。
    reject_refocus: Option<FocusHandle>,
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
    /// 非会话页：主界面 / 自检页。
    ///
    /// 会话页（文件夹比较、文本比较）**不在这里**——它们跟随会话栈存在，
    /// 由 `ModuleKind` 决定。两套"当前是哪个页面"会打架，所以只留一套：
    /// 会话在栈里时看栈顶，栈空时看这里。
    page: Page,
    /// 会话控制器（SM-06）：唯一协调者，内持会话库/会话宿主/主页视图/主页快捷键第二站。
    session: crate::session::controller::SessionController,
    /// 上次设过的窗口标题。**只在真的变了才去动系统窗口**——
    /// 每帧都调 `set_window_title` 会让系统反复重绘标题栏，拖窗口时能看出抖。
    window_title: String,
    /// 会话编辑窗口的句柄。**只允许一个**（两个窗同时编辑同一会话 = 两个工作副本打架）。
    ///
    /// 与选项窗同一个理由：句柄能判"还开着吗"，`bool` 在用户直接关窗时不会复位。
    edit_window: Option<WindowHandle<session::ops::SessionEditWindow>>,
    /// 当前编辑窗是**哪种类型**的。
    ///
    /// 单独记一份是为了 dump 能断言"点文本会话弹的是文本编辑窗"。
    /// 窗口内部的 `kind` 读不到（`dump` 拿不到 `&mut App`，读不了实体），
    /// 而这条正是用户提过的错：编辑窗单例复用，类型没跟着换。
    edit_kind: Option<ModuleKind>,
    /// 文件系统能力（装配层注入）。界面不直接碰 `std::fs`。
    fs: Arc<dyn FileSystem>,
    /// 上次的程序现场。
    ///
    /// 视图现场（列宽）从这里读；窗口尺寸在运行时一路更新回去。
    /// 退出时整份重算交回装配层落盘——ui 自己不写文件。
    state: StateDoc,
    /// 当前打开的提示（**内容**）。`None` = 没有提示。
    ///
    /// 只存**一个**：同时弹两个对话框在交互上是错的是（用户不知道该回答哪个）。
    /// 后来的请求覆盖前面的，这是刻意的——覆盖比排队更符合"用户又点了一次"的直觉。
    ///
    /// 它同时是"有没有提示开着"的**唯一标记**（dump 也读它）：窗口是用户能随手
    /// 关掉的东西，另记一个 bool 一定会歪（关窗时没人去复位）。
    prompt: Option<PromptRequest>,
    /// 提示回答之后要做的那件事（见 `PromptAction`）。
    prompt_action: Option<PromptAction>,
    /// 诊断：覆写/关页确认怎么答。`Some(true)` = 是，`Some(false)` = 否，
    /// `None` = 真的弹框等人（判据点不到按钮，只能由它代答）。
    pub diag_save_confirm: Option<bool>,
    /// 系统文件对话框（浏览按钮）正在开着。
    ///
    /// 对话框改为**后台线程**弹（同步弹会把 gpui 嵌套消息循环套进 `App` 借用里，
    /// 定时任务重入 `borrow_mut` 直接 panic）；置位期间别重复弹第二个，
    /// 心跳也别抢在对话框上面弹提示。
    picker_busy: bool,
    /// 提示窗口的句柄。**只允许一个**（理由同上）。
    ///
    /// 提示从"主窗里的整页浮层"改成独立模态窗（搭档 2026-11-08：尽量减少
    /// 全屏式提示），主界面因此在提示期间**不变暗**。
    prompt_window: Option<WindowHandle<prompt_dialog::PromptWindow>>,
    /// 复制对话框的窗口句柄。
    ///
    /// 只存句柄、不存"开着没有"这个布尔：窗口是用户能随手关掉的东西，
    /// 自己记的标志一定会歪。要判开着就 `update` 一下，`Err` 即已关。
    /// 对齐类的对话框窗口句柄（粘贴 / 删除）。**只允许一个**。
    ///
    /// 与复制窗分开存：两族各有各的闸门，但"一次只能开一个操作窗"这条
    /// 要在两边都守（各查各的句柄，因此不会互相挡住）。
    /// 精确比较窗的句柄。**只允许一个**（同一时刻只核一对文件）。
    ///
    /// 与复制 / 对齐两族分开存：它不写盘、不改任何东西，是纯粹的"看一眼"，
    /// 所以它既不挡别人，也不该被别人挡（看着复制进度时也能核一对文件）。
    /// 已记为「精确比较的第一项」的那个文件：`(绝对路径, 末段名)`。
    ///
    /// 与文件夹比较那一族的 `folder_left` 同一套思路：记**绝对路径**而不是行号，
    /// 因为"选第一项"和"与它比"之间用户可能换标签、换会话。
    exact_first: Option<(String, String)>,
    /// 内部剪贴板（剪切 / 复制 / 粘贴用）。**不是系统剪贴板**——
    /// 要装的是"哪个侧哪个根下的条目"，系统那份格式里没有这个概念。
    ///
    /// 带引用计数（2026-12-18）：计数 = 当前开着的文件夹比较页数；减到 0 销毁剪贴板。
    clip: crate::folder::ops::FolderClipSlot,
    /// 正在**行内**改名的那个条目（表格那一格上挂着输入框）。
    ///
    /// 名字在格子上改，不在提示框里改：用户的眼睛钉在那个名字上，
    /// 弹一个居中输入框等于让他把名字抄到别处去改。
    /// 右键菜单里展开的是第几个父项（`None` = 没有子面板）。
    ///
    /// 存**下标**而不是命令：子面板内容每次都从 `entries()` 现算（可用性会随
    /// 选中行、记住的左侧变），存内容反而会拿到上一帧的旧值。
    /// 已记为「文件夹比较左侧」的那个目录：`(绝对路径, 末段名)`。
    ///
    /// 名字要写进子菜单标题「与"XX"进行比较」，而路径是真正拿去开会话的东西——
    /// 两个都存，省得每次再拆一次路径（也省得"拆法"在两处漂移）。
    folder_left: Option<(String, String)>,
    /// 已记为「文本比较左侧」的那个文件：`(绝对路径, 末段名)`。
    ///
    /// 三条线各记各的（`exact_first` / `folder_left` / 这一条），**互不覆盖**：
    /// 混用会让"选过精确比较的第一项"把文本比较那笔抹掉（旧栈 2026-10-19 定的）。
    text_left: Option<(String, String)>,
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
    /// 顶部菜单栏里**哪个组的下拉列表**开着（`menu_bar.rs` 的组键）。
    /// 原来这里写的"二级菜单"是错的：它就是一级下拉；`overlay_open()` 靠它判断浮层。
    menu_open: Option<&'static str>,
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
    /// 表格右键菜单：开着的位置与点中侧。`None` = 没开。
    ///
    /// 位置用**窗口坐标**（`MouseDownEvent.position` 就是它）：浮层相对比较页那个
    /// `relative` 容器绝对定位，两者同一个坐标系，少一次换算就少一处
    /// "菜单总是偏半个标题栏"的错。
    /// 上一次右键点中的侧别。
    ///
    /// 右键点状态列时它不属于任何一侧，此时沿用上一次（首次默认左侧）——
    /// 04-§5.2.1 的口径。复制族按它显隐，所以它必须活得比一个菜单久。
    /// 右键点中的那一行（展平后的下标）。
    ///
    /// 为什么要单独存：菜单项点击时菜单已经关了（`close_ctx_menu`），
    /// 而「展开 / 折叠此文件夹」要用这一行——从 `ctx_menu` 里读会读到 `None`。
    /// 「差别▾」下拉开着的位置（窗口坐标）。`None` = 没开。
    /// 地址栏 MRU 下拉开着的位置与归属哪一侧：`(x, y, side)`。`None` = 没开。
    /// 行号地址框旁那颗「左 / 右」下拉开着的位置（窗口坐标）。`None` = 没开。
    ///
    /// 与「差别▾」同一套定位法（窗口坐标 + 挡板）：这颗按钮在工具栏最右，
    /// 用元素局部坐标算出来会叠上页面偏移（实测菜单飘到表格中间）。
    /// 地址栏 MRU（最近用过的路径，最多 `MAX_PATH_MRU` 条）。
    ///
    /// 运行期一份、退出时写进 `state.json` 的 `ui.path_mru`。
    path_mru: Vec<String>,
    /// 「会话树▾」下拉开着的位置（窗口坐标）。`None` = 没开。
    ///
    /// 鼠标悬停在工具栏第几个按钮上（自绘悬停提示的锚点）。
    ///
    /// 存**下标**而不是坐标：位置由工具栏自己按固定宽度算（`lefts`），
    /// 与按钮同源；存坐标则要在这里再算一遍，两处一漂提示就跑到隔壁去了。
    /// 上一次 F3 / Shift+F3 的落点。**与 F7 分开**：两条导航各走各的基点，
    /// 按过 F7 之后按 F3 不该从"上一个差异"续着数。
    /// 上次查找词：下次 Ctrl+F 预填（04-§5.2「预填上次查找词」）。
    /// 查找框。**懒建**：没按过 Ctrl+F 就没有它，省一个常驻输入框。
    /// 查找框刚开出来、还没把焦点放进去（`render` 里消费一次）。
    ///
    /// 为什么不能当场设：命令入口（`dispatch`）拿不到 `window`，而
    /// `window.focus(&handle)` 需要它。所以只能"开的那一帧记一笔，下一次 `render` 设"，
    /// 而 `render` 里那一刻框已经建好、也已经在树上了。
    /// 刷新后要贴回去的现场。`Some` = 这次扫描是**刷新**（不是首次载入）。
    /// 诊断用：开会话时带上的过滤规则（`--diag-rule 键=值`，可重复）。
    ///
    /// 只由启动参数填，正常运行永远是空的。
    diag_rules: Vec<(String, String)>,
    /// 界面字体族。`config.toml` 的 `ui.font_ui_family`，默认跟随系统 UI 字体。
    ///
    /// 为什么不放进 `Theme`：字体族是**用户配置**，不是主题令牌——切浅色/深色不该改字体。
    /// 放 Theme 还会让它失去 `Copy`，牵连十几处传参。
    ui_family: SharedString,
    /// 内容字体族（表格、树、多行编辑框）。规划里"内容字体按控件类型分"就是这一项。
    content_family: SharedString,
    /// 内容字号。与界面字号分开：看数据的人常把内容调大、界面不动。
    content_size: f32,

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

/// 收浮层时要收多深。
///
/// 三种触发收的范围不同，但**清单只有这一份**（`Shell::dismiss_overlays`）：
/// 早先每处各列一遍，新增标签右键菜单时漏了两处——"点别处"和"切走再回来"
/// 都收不掉，被搭档当场实报（2026-11-06）。**加新浮层只改那一个函数**。
#[derive(Clone, Copy, PartialEq, Eq)]
enum DismissLayer {
    /// `Esc`：只收**最上面那一层**，收一层就走人（第二次 Esc 才关下一层）。
    Top,
    /// 鼠标点别处：收那些"挡板盖不到菜单栏/状态栏"的浮层。
    Pointer,
    /// 窗口失活：全收——失活之后一个鼠标事件都不会再有，挡板再大也等不到那一下。
    Deactivate,
}

/// 四个独立对话框窗口的句柄。
///
/// 以前是一个三元组，加第四个（精确比较）时改成结构体：`handles.3` 这种
/// 位置访问在渲染 / dump 两处各写一遍，加窗时必有一处漏掉且不报错。
pub(crate) struct DialogHandles {
    pub copy: Option<WindowHandle<folder::ops::CopyDialogWindow>>,
    pub align: Option<WindowHandle<folder::ops::AlignDialogWindow>>,
    pub prompt: Option<WindowHandle<prompt_dialog::PromptWindow>>,
    pub exact: Option<WindowHandle<folder::ops::ExactDialogWindow>>,
}


impl Focusable for Shell {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

