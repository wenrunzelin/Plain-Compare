//! 命令元数据。
//!
//! 判据（见 `docs/CONVENTIONS.md` · 横切能力）：**加任何一个可执行动作，都先往这张表里加**。
//! 菜单、工具栏、右键菜单、快捷键全部由它生成。
//!
//! 旧栈的反面证据：`ShortCut(...)` **61 处**直接写在菜单构建的 `AddItem` 里，
//! 动作表 **0 处**。于是"键位可改"不是加一页界面，而是重构整个菜单构建。
//!
//! 本文件只有元数据（id / 名称键 / 默认键位 / 键位校验），没有执行逻辑——
//! 执行会改视图状态，属于 ui 层。

/// 命令标识。**稳定不变**：写进配置的 `[keymap]` 与 `--dump-state`，
/// 改名等于让所有用户的键位配置失效。
///
/// 变体按**菜单归属**排（会话 → 视图 → 工具 → 帮助 → 诊断），
/// 读这张表就等于读菜单，不用来回跳。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CommandId {
    // ---- 会话 ----
    /// 新建文件夹比较会话。
    NewFolderCompare,
    /// 新建文本比较会话。
    NewTextCompare,
    /// 打开一个已保存的会话。
    OpenSession,
    /// 把当前会话存进"用户保存"那一栏。
    SaveSession,
    /// 另存为：把当前会话复制一份进"用户保存"，名字自动加序号，不动原会话。
    SaveAsSession,
    /// 编辑会话：比较页可见时编辑当前标签，主页可见时编辑树上的选中项。
    EditSession,
    /// 关闭当前会话（最后一个关掉就回主页）。
    CloseSession,
    /// 关闭所有会话（逐个关，关完回主页）。
    CloseAllSessions,
    /// 回主界面。会话栈清空，主页是基座。
    BackHome,
    /// 退出程序。
    QuitApp,

    // ---- 视图 ----
    /// 主题明暗互切。
    ToggleTheme,
    /// 界面语言中英互切。
    ToggleLanguage,
    /// 会话树面板显隐。
    ToggleSessionTree,
    /// 日志面板显隐。
    ToggleLogPanel,

    // ---- 工具 ----
    /// 打开选项面板。
    OpenOptions,
    /// 打开地基自检页（M1 的验证现场）。
    ///
    /// 它**不是**给用户的功能，是给验收脚本与开发自检的入口：
    /// S9（任务取消）与 S11（提示/图标/拖放）的脚本点的是那一页上的控件。
    /// 页面默认隐藏，但入口必须留——否则那些判据从此没法重跑。
    OpenSelfTest,
    /// 注册系统右键菜单（写注册表）。属外部集成，M6。
    RegisterShellMenu,

    // ---- 帮助 ----
    /// 关于本程序。
    About,
    /// 打开使用说明。
    HelpDocs,

    // ---- 诊断（不进菜单）----
    /// 打开一个提示框。
    ///
    /// M1 加它的目的不是"要个对话框"，而是**给提示基座一条可调用的最小路径**：
    /// 没有入口就只能靠单测证明数据结构存在，证明不了"界面能把它画出来"。
    ShowPrompt,
}

/// 一条命令此刻能不能用。
///
/// 为什么要这个标记，而不是"没实现就别放进菜单"：
/// 规划 `06-界面与交互` 的菜单是**成品形态**，而功能要一档一档接。
/// 两者对不上时只有三种选择——
///
/// 1. 菜单里干脆不列 → 用户看不到这个软件将来有什么，也不知道自己少的是"没做"还是"没找到"；
/// 2. 列出来但置灰禁用 → 用户以为功能坏了（`06` 明确反对这条）；
/// 3. **列出来，点一下告诉它"还没做，在哪个阶段做"** ← 选这个。
///
/// 所以 `Planned` 的命令：照常出现在菜单里，点了弹一句说明，**不占键位**——
/// 键位得留给真能执行的动作，否则就是按下无反应的空键。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandState {
    /// 能执行。
    Ready,
    /// 还没接上实现。点了给说明，不执行。
    Planned,
}

impl CommandState {
    pub const fn key(self) -> &'static str {
        match self {
            CommandState::Ready => "ready",
            CommandState::Planned => "planned",
        }
    }
}

impl CommandId {
    /// 全部命令，按声明顺序。菜单与 dump 都遍历它。
    pub const ALL: [CommandId; 20] = [
        Self::NewFolderCompare,
        Self::NewTextCompare,
        Self::OpenSession,
        Self::SaveSession,
        Self::SaveAsSession,
        Self::EditSession,
        Self::CloseSession,
        Self::CloseAllSessions,
        Self::BackHome,
        Self::QuitApp,
        Self::ToggleTheme,
        Self::ToggleLanguage,
        Self::ToggleSessionTree,
        Self::ToggleLogPanel,
        Self::OpenOptions,
        Self::OpenSelfTest,
        Self::RegisterShellMenu,
        Self::About,
        Self::HelpDocs,
        Self::ShowPrompt,
    ];

    /// 稳定键名。配置的 `[keymap]` 用这个做键。
    pub const fn key(self) -> &'static str {
        match self {
            Self::NewFolderCompare => "new_folder_compare",
            Self::NewTextCompare => "new_text_compare",
            Self::OpenSession => "open_session",
            Self::SaveSession => "save_session",
            Self::SaveAsSession => "save_as_session",
            Self::EditSession => "edit_session",
            Self::CloseAllSessions => "close_all_sessions",
            Self::CloseSession => "close_session",
            Self::BackHome => "back_home",
            Self::QuitApp => "quit_app",
            Self::ToggleTheme => "toggle_theme",
            Self::ToggleLanguage => "toggle_language",
            Self::ToggleSessionTree => "toggle_session_tree",
            Self::ToggleLogPanel => "toggle_log_panel",
            Self::OpenOptions => "open_options",
            Self::OpenSelfTest => "open_self_test",
            Self::RegisterShellMenu => "register_shell_menu",
            Self::About => "about",
            Self::HelpDocs => "help_docs",
            Self::ShowPrompt => "show_prompt",
        }
    }

    /// 显示名走键表，这里只给键名——文案不在这儿拼。
    pub const fn name_key(self) -> &'static str {
        match self {
            Self::NewFolderCompare => "cmd.new_folder_compare",
            Self::NewTextCompare => "cmd.new_text_compare",
            Self::OpenSession => "cmd.open_session",
            Self::SaveSession => "cmd.save_session",
            Self::SaveAsSession => "cmd.save_as_session",
            Self::EditSession => "cmd.edit_session",
            Self::CloseAllSessions => "cmd.close_all_sessions",
            Self::CloseSession => "cmd.close_session",
            Self::BackHome => "cmd.back_home",
            Self::QuitApp => "cmd.quit_app",
            Self::ToggleTheme => "cmd.toggle_theme",
            Self::ToggleLanguage => "cmd.toggle_language",
            Self::ToggleSessionTree => "cmd.toggle_session_tree",
            Self::ToggleLogPanel => "cmd.toggle_log_panel",
            Self::OpenOptions => "cmd.open_options",
            Self::OpenSelfTest => "cmd.open_self_test",
            Self::RegisterShellMenu => "cmd.register_shell_menu",
            Self::About => "cmd.about",
            Self::HelpDocs => "cmd.help_docs",
            Self::ShowPrompt => "cmd.show_prompt",
        }
    }

    /// 内置默认键位。用户配置里有同名项时被覆盖。
    ///
    /// 格式是 gpui 认识的 `ctrl-shift-t`（短横线连接）。配置文件里也接受 `ctrl+shift+t`，
    /// 加载时统一归一化——用户手写加号更自然，而底层要短横线。
    ///
    /// **空串 = 这条命令故意没有快捷键**（菜单项）。三条判据守在这里（见单测）：
    /// 空串不能是"忘了写"、`Planned` 必须为空、非空之间不许撞。
    pub const fn default_binding(self) -> &'static str {
        match self {
            // 退出用 `ctrl-q`：`Alt+F4` 由系统处理，不需要我们绑。
            Self::QuitApp => "ctrl-q",
            Self::ToggleTheme => "ctrl-shift-t",
            Self::ToggleLanguage => "ctrl-shift-l",
            // 会话树面板显隐（`06-界面与交互` §十一）。
            Self::ToggleSessionTree => "ctrl-shift-s",
            // 新建比较 / 关闭会话：与常见编辑器一致（`06-界面与交互` §十一）。
            Self::NewFolderCompare => "ctrl-n",
            Self::NewTextCompare => "ctrl-shift-n",
            Self::CloseSession => "ctrl-w",
            // 编辑会话（`04-界面与交互设计.md` §5.1：Ctrl+E）。
            Self::EditSession => "ctrl-e",
            // 保存会话（§5.1：Ctrl+S）。
            Self::SaveSession => "ctrl-s",
            // 另存为、关闭所有会话：**故意不给键位**——两者都是"会改变一堆东西"的操作，
            // 顺手一个键就做掉太危险（另存为要新建一条记录、关闭全部会关掉所有标签）。
            // `ctrl-comma`：与常见编辑器/浏览器一致，用户不用学。
            Self::OpenOptions => "ctrl-comma",
            // 没有快捷键的那些——**每一条都写清楚为什么**：
            // - 自检页、关于：不是用户每天要做的事，占了键位就是让真命令少一个顺手键；
            // - 返回主页：主页是基座，回来靠关会话（Ctrl+W），不需要单独的键；
            // - 提示框：诊断用，入口在自检页的命令列表里。
            Self::BackHome | Self::OpenSelfTest | Self::About | Self::ShowPrompt => "",
            // 另存为 / 关闭所有会话：**故意不给键位**（前者新建一条记录、后者关掉所有标签，
            // 都不该顺手一个键就做掉）。
            Self::SaveAsSession | Self::CloseAllSessions => "",
            // `Planned` 一律没有键位。还没接的键位先记在这儿，接线时连同 action 一起加：
            //   open_session ctrl-o（二级菜单容器，本身不执行）/ help_docs f1 /
            //   toggle_log_panel（规划未定）
            Self::OpenSession | Self::ToggleLogPanel | Self::HelpDocs => "",
            // 注册右键菜单是"很久才做一次"的设置，菜单入口足够，不占键位。
            Self::RegisterShellMenu => "",
        }
    }

    /// 此刻能不能执行。`Planned` 的点击给说明，不执行。
    pub const fn state(self) -> CommandState {
        match self {
            // 会话这一组（M2 收尾）：新建 / 编辑 / 保存 / 另存为 / 关闭 / 关闭全部 都接上了。
            Self::NewFolderCompare
            | Self::NewTextCompare
            | Self::EditSession
            | Self::SaveSession
            | Self::SaveAsSession
            | Self::CloseSession
            | Self::CloseAllSessions
            | Self::BackHome
            | Self::QuitApp
            | Self::ToggleTheme
            | Self::ToggleLanguage
            | Self::ToggleSessionTree
            | Self::ToggleLogPanel
            | Self::OpenOptions
            | Self::OpenSelfTest
            | Self::About
            // 注册右键菜单：点了打开选项窗那一页（注册表是那一页上的按钮干的）。
            // 命令本身"能点"——它只是一条导航。
            | Self::RegisterShellMenu
            | Self::ShowPrompt => CommandState::Ready,
            // 「打开会话…」是**二级菜单的容器**，自己不执行动作（点它只会展开列表）。
            // 所以它不进 Ready——免得菜单以为它"能点"。
            // 「打开会话…」是二级菜单容器（点它只展开列表，自己不执行动作），
            // 「帮助」按搭档安排留到 M6——这两条仍是"没做"。
            Self::OpenSession | Self::HelpDocs => CommandState::Planned,
        }
    }

    /// 反查：配置里的键名 → 命令。未知返回 `None`（拼错了要能发现）。
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.key() == key)
    }

    /// 菜单归属：这条命令出现在哪个菜单下。`None` = 不进菜单（只有快捷键）。
    ///
    /// **菜单不手写**：渲染时按本函数分组，加一条命令就自动多一项
    /// （见 `docs/CONVENTIONS.md` · 界面由表长出来）。组标题用语言键；
    /// 「这一组出现在哪一页、排第几」由 [`MenuPage::groups`] 决定。
    pub const fn menu(self) -> Option<&'static str> {
        use crate::lang::keys as k;
        match self {
            Self::NewFolderCompare
            | Self::NewTextCompare
            | Self::OpenSession
            | Self::SaveSession
            | Self::SaveAsSession
            | Self::EditSession
            | Self::CloseSession
            | Self::CloseAllSessions
            | Self::BackHome
            | Self::QuitApp => Some(k::MENU_SESSION),
            Self::ToggleSessionTree | Self::ToggleLogPanel => Some(k::MENU_VIEW),
            // 语言放进「工具」：它是配置项，和"看哪儿"无关。
            // 主题**不进菜单**——它就在选项窗「外观」页，菜单里再来一份就是两处入口。
            // 「右键菜单…」进菜单：它是用户唯一会主动想起来"想加个右键"的地方，
            // 而选项窗里那一页藏在九页中间，只靠它等于让人自己找。
            Self::ToggleLanguage
            | Self::OpenOptions
            | Self::OpenSelfTest
            | Self::RegisterShellMenu => Some(k::MENU_TOOL),
            Self::ToggleTheme => None,
            Self::About | Self::HelpDocs => Some(k::MENU_HELP),
            // 诊断命令不进用户菜单：它的入口在自检页的命令列表里。
            Self::ShowPrompt => None,
        }
    }

    /// 这条命令在哪个作用域下生效。
    ///
    /// M2 全是全局。将来文件夹页的"复制"和文本页的"复制"
    /// 会是**两条不同的命令**、各自声明自己的作用域——
    /// 而不是一条命令里 if/else 判断"现在该复制什么"（那是 A-1 的语义开关）。
    pub const fn scope(self) -> Scope {
        let _ = self;
        SCOPE_ROOT
    }

    /// 这条命令要不要出现在**这一页**的菜单里。
    ///
    /// 菜单按页各构一份（`04-界面与交互设计.md` §5.4）：三个页面菜单栏不一样长，
    /// 同一个「会话」组里放的东西也不完全一样。这里只判"要不要出现"，
    /// 属于哪个组仍由 [`Self::menu`] 一处决定。
    ///
    /// 判据是"点了有没有意义"，不是"严格照抄文档"：
    /// - 主页没有活动会话，保存 / 另存为 / 关闭会话 / 关闭全部在那里只会弹
    ///   "没有作用对象"——**列出来比不列更糟**（一条点了没反应的菜单项）；
    /// - 「回到主页」只在比较页有意义（主页就是主页）；
    /// - 会话树在比较页整块不显示，切它看不出任何变化，所以只给主页。
    ///   （文档的比较页「视图」里有这一项，那是旧栈"树与比较页同窗"的形态。）
    pub const fn shown_on(self, page: MenuPage) -> bool {
        match self {
            Self::SaveSession
            | Self::SaveAsSession
            | Self::CloseSession
            | Self::CloseAllSessions
            | Self::BackHome => !matches!(page, MenuPage::Home),
            // 日志面板挂在**比较区**底部（`04` §5.2 视图菜单），主页没有比较区。
            Self::ToggleLogPanel => !matches!(page, MenuPage::Home),
            Self::ToggleSessionTree => matches!(page, MenuPage::Home),
            _ => true,
        }
    }
}

/// 菜单栏的三种形态（`04-界面与交互设计.md` §5.4）。
///
/// **骨架在这里定，不靠菜单构建时的书写顺序**（那张表是生成的）：
/// 主页四组；文件夹页七组（多「操作」）；文本页七组（多「文件」）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuPage {
    Home,
    FolderCompare,
    TextCompare,
}

impl MenuPage {
    /// 这一页的菜单组，**顺序即显示顺序**。
    ///
    /// 列出来的组即使暂时一条命令都没有，也会出现在菜单栏上（展开显示一句
    /// "这一组还没接上"）——骨架先立住，命令接上来自动填满。
    /// 没列出的组不会出现：主页就没有「操作 / 编辑 / 搜索」。
    pub const fn groups(self) -> &'static [&'static str] {
        use crate::lang::keys as k;
        match self {
            Self::Home => &[k::MENU_SESSION, k::MENU_VIEW, k::MENU_TOOL, k::MENU_HELP],
            Self::FolderCompare => &[
                k::MENU_SESSION,
                k::MENU_OPERATE,
                k::MENU_EDIT,
                k::MENU_SEARCH,
                k::MENU_VIEW,
                k::MENU_TOOL,
                k::MENU_HELP,
            ],
            Self::TextCompare => &[
                k::MENU_SESSION,
                k::MENU_FILE,
                k::MENU_EDIT,
                k::MENU_SEARCH,
                k::MENU_VIEW,
                k::MENU_TOOL,
                k::MENU_HELP,
            ],
        }
    }

    /// 供 `--dump-state` 断言（判据里要能看出"这是哪一套菜单"）。
    pub const fn key(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::FolderCompare => "folder_compare",
            Self::TextCompare => "text_compare",
        }
    }
}

/// 菜单组的显示顺序 —— **已并入 [`MenuPage::groups`]**（按页各构一份，2026-11-01）。
///
/// 留着这个别名只为兼容旧调用点，不要再往这里加组：加组等于"所有页都多一组"，
/// 而菜单本来就是要按页不同的东西。
pub const MENU_ORDER: &[&str] = MenuPage::Home.groups();

/// 键位字符串的问题。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingError {
    Empty,
    /// 出现了不认识的字符（只允许小写字母、数字、短横线）
    IllegalChar {
        ch: char,
    },
    /// 段数太多（修饰键 + 主键，最多 4 段）
    TooManyParts {
        parts: usize,
    },
    /// 有空段（连续两个短横线，或首尾有短横线）
    EmptyPart,
    /// 最后一段是修饰键，没有主键
    ModifierOnly,
    /// 修饰键后面又出现了主键（`a-b` 这种）
    NonModifierBeforeLast {
        segment: String,
    },
}

impl BindingError {
    /// 机器可读的原因文本（进日志，不进界面）。
    pub fn detail(&self) -> String {
        match self {
            Self::Empty => "empty".to_string(),
            Self::IllegalChar { ch } => format!("illegal char {ch:?}"),
            Self::TooManyParts { parts } => format!("too many parts ({parts})"),
            Self::EmptyPart => "empty segment".to_string(),
            Self::ModifierOnly => "modifier without a key".to_string(),
            Self::NonModifierBeforeLast { segment } => {
                format!("non-modifier before last segment ({segment})")
            }
        }
    }
}

const MODIFIERS: [&str; 8] = [
    "ctrl", "control", "alt", "shift", "cmd", "win", "super", "meta",
];

/// 归一化：加号 → 短横线，转小写，去首尾空白。
///
/// 用户在配置里写 `Ctrl+Shift+T` 是最自然的写法，没有理由强迫他记 gpui 的格式。
pub fn normalize_binding(s: &str) -> String {
    s.trim().to_ascii_lowercase().replace('+', "-")
}

/// 校验键位。**这一步不能省**：gpui 的 `KeyBinding::new` 解析失败会 panic，
/// 而键位来自用户可编辑的配置文件——一行写错就变成"程序打不开"。
///
/// 校验规则比 gpui 略严（只允许小写字母 / 数字 / 短横线），换来的是
/// "凡是过得去的，gpui 一定解得开"。
pub fn validate_binding(raw: &str) -> Result<String, BindingError> {
    let s = normalize_binding(raw);
    if s.is_empty() {
        return Err(BindingError::Empty);
    }
    if let Some(ch) = s
        .chars()
        .find(|c| !(c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-'))
    {
        return Err(BindingError::IllegalChar { ch });
    }

    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() > 4 {
        return Err(BindingError::TooManyParts { parts: parts.len() });
    }
    if parts.iter().any(|p| p.is_empty()) {
        return Err(BindingError::EmptyPart);
    }

    let (last, rest) = parts.split_last().expect("parts 非空");
    if MODIFIERS.contains(last) {
        return Err(BindingError::ModifierOnly);
    }
    for seg in rest {
        if !MODIFIERS.contains(seg) {
            return Err(BindingError::NonModifierBeforeLast {
                segment: (*seg).to_string(),
            });
        }
    }

    Ok(s)
}

// ---------------------------------------------------------------------------
// 作用域与活动页登记
// ---------------------------------------------------------------------------

/// 命令作用域。
///
/// **故意不做成枚举**：枚举等于"命令模块知道世界上有哪些页面"，
/// 于是每加一个页面都要回来改这里的 match。页面用常量自报家门，
/// 命令只声明"我在哪个作用域下可用"，两边靠常量对齐。
pub type Scope = &'static str;

/// 根上下文。
///
/// 它是最外层，**任何页面都在它之下**——所以它同时承担"全局命令的作用域"：
/// 切主题、切语言这类命令绑在 root 上，在任何页面里都生效。
///
/// ⚠ 不要用 `*` 之类的通配符：gpui 的 context predicate 有自己的语法，
/// 通配符不是合法字符，`KeyBinding::new` 会直接 panic（实测）。
pub const SCOPE_ROOT: Scope = "root";

/// 文件夹比较模块。
pub const SCOPE_FOLDER: Scope = "folder";

/// 文本比较模块。
pub const SCOPE_TEXT: Scope = "text";

/// 界面里的功能模块。
///
/// 这是**第一级协调（模块之间）的标识**：Shell 用它决定"当前活动的是哪个模块"，
/// 进而决定哪一批命令该生效。
///
/// 模块内部的协调（日志联动、双控件同步滚动）是**第二级**，不在这里——
/// 那由模块自己负责，Shell 不插手。两级分开的理由：模块间的事要有人仲裁，
/// 模块内的事仲裁者不该知道细节，否则 Shell 会随着模块变多变胖。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleKind {
    /// 空态：还没有打开比较。
    Empty,
    /// 文件夹比较。
    Folder,
    /// 文本比较。
    Text,
}

impl ModuleKind {
    /// 全部模块。校验与 dump 用。
    pub const ALL: [Self; 3] = [Self::Empty, Self::Folder, Self::Text];

    /// 反查：`state.json` 里存的键名 → 模块。未知返回 `None`。
    ///
    /// 有了它，状态文件里写错的模块名能被**发现并丢弃**，
    /// 而不是当成某个具体模块静默恢复出来。
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.key() == key)
    }

    /// 稳定键名，进 dump 与日志。
    pub const fn key(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Folder => "folder",
            Self::Text => "text",
        }
    }

    /// 这个模块主导的上下文。
    ///
    /// 空态落在 root 上：没有专属命令，只剩全局那些。
    pub const fn scope(self) -> Scope {
        match self {
            Self::Empty => SCOPE_ROOT,
            Self::Folder => SCOPE_FOLDER,
            Self::Text => SCOPE_TEXT,
        }
    }
}

/// 会话标识。
///
/// 一个比较会话一个（当前是一窗口一会话）。
///
/// 为什么命令侧必须有它：多开几个会话窗口之后，按一次快捷键不能
/// "每个会话都执行一遍"——必须知道这次按键属于哪个会话。
/// 登记的键因此是 `(会话, 类别)` 两项，缺一项都会串。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionId(pub u64);

impl SessionId {
    /// 单会话阶段的默认标识。多会话时由会话创建处依次分配。
    pub const FIRST: Self = Self(1);

    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl std::fmt::Display for SessionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "S{}", self.0)
    }
}

/// 活动页登记处。
///
/// **方向是页面来找命令模块，不是命令模块去问页面。**
/// 反过来（命令模块轮询"现在谁活着"）的代价：它必须知道有哪些页面、
/// 以及"哪个算当前页"的判定规则——每加一个页面都要改命令模块。
///
/// 登记的内容是 **`(会话, 类别)`** 两项：
/// - 类别决定"这条命令该不该响应"；
/// - 会话决定"响应的是哪一个窗口里的那一份状态"。
///
/// 只记类别，多开会串；只记会话，同屏多页面分不清。两者缺一不可。
#[derive(Debug, Clone, Default)]
pub struct ActiveScope {
    /// 每个会话各有一份作用域栈（由外到内）。
    sessions: std::collections::BTreeMap<SessionId, Vec<Scope>>,
}

impl ActiveScope {
    /// 没有任何会话登记时的状态：只有根上下文的命令可用。
    pub fn new() -> Self {
        Self {
            sessions: std::collections::BTreeMap::new(),
        }
    }

    /// 会话挂载页面时登记。
    ///
    /// 用**栈**而不是单个值：页面里还会嵌子面板（对话框、弹出层），
    /// 外层命令（切主题）在子面板里也该有效。重复登记同一作用域不叠两层。
    pub fn claim(&mut self, session: SessionId, scope: Scope) {
        let stack = self.sessions.entry(session).or_default();
        if !stack.contains(&scope) {
            stack.push(scope);
        }
    }

    /// 页面卸载时撤销。**只撤销自己的那一层，而且只动自己的会话。**
    pub fn release(&mut self, session: SessionId, scope: Scope) {
        if let Some(stack) = self.sessions.get_mut(&session) {
            stack.retain(|s| *s != scope);
            if stack.is_empty() {
                self.sessions.remove(&session);
            }
        }
    }

    /// 会话整个关闭时一次清干净。
    ///
    /// 有它才能避免"窗口关了，登记还留着"——那种残留会让菜单里
    /// 一直挂着一条点不动的命令。
    pub fn forget_session(&mut self, session: SessionId) {
        self.sessions.remove(&session);
    }

    /// 该会话当前最内层的页面。`None` 表示这个会话还没登记任何页面。
    pub fn current(&self, session: SessionId) -> Option<Scope> {
        self.sessions.get(&session).and_then(|s| s.last().copied())
    }

    /// 该会话的作用域栈（便于 dump 与排查）。
    pub fn stack_of(&self, session: SessionId) -> &[Scope] {
        self.sessions
            .get(&session)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// 给定作用域在该会话里此刻是否生效。
    ///
    /// 根上下文恒生效（任何页面都在它之下），其余看是否在栈里。
    pub fn allows_scope(&self, session: SessionId, scope: Scope) -> bool {
        if scope == SCOPE_ROOT {
            return true;
        }
        self.sessions
            .get(&session)
            .map(|s| s.contains(&scope))
            .unwrap_or(false)
    }

    /// 某条命令在某个会话里此刻是否该响应（菜单是否可点、快捷键是否触发）。
    pub fn allows(&self, session: SessionId, id: CommandId) -> bool {
        self.allows_scope(session, id.scope())
    }

    /// 当前登记着页面的会话。dump 与排查用。
    pub fn sessions(&self) -> impl Iterator<Item = SessionId> + '_ {
        self.sessions.keys().copied()
    }

    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }
}

/// 同一作用域下同一键位被两条命令占用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub binding: String,
    pub scope: Scope,
}

/// 找出键位冲突。
///
/// **跨作用域同键不算冲突**——那正是"文件夹页 Ctrl+C 复制文件、
/// 文本页 Ctrl+C 复制文本"的正确写法。只有同一作用域内撞键才是真冲突，
/// 因为那时两条绑定会同时匹配，谁赢取决于框架内部顺序。
pub fn conflicts(entries: &[(Scope, String)]) -> Vec<Conflict> {
    let mut buckets: std::collections::BTreeMap<(Scope, String), usize> =
        std::collections::BTreeMap::new();
    for (scope, binding) in entries {
        *buckets.entry((scope, binding.clone())).or_insert(0) += 1;
    }
    buckets
        .into_iter()
        .filter(|(_, n)| *n > 1)
        .map(|((scope, binding), _)| Conflict { binding, scope })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn command_keys_are_unique_and_stable() {
        let keys: HashSet<&str> = CommandId::ALL.iter().map(|c| c.key()).collect();
        assert_eq!(keys.len(), CommandId::ALL.len());
        assert_eq!(
            CommandId::from_key("toggle_theme"),
            Some(CommandId::ToggleTheme)
        );
        assert_eq!(CommandId::from_key("nope"), None);
    }

    #[test]
    fn default_bindings_are_valid() {
        // 空串 = **这条命令故意的没有快捷键**（菜单项 / 低频动作）。
        // 校验只对"想绑键"的那些成立；空串本身必须不是合法键位，
        // 否则两种情形（有键、没键）在数据上分不开。
        for c in CommandId::ALL {
            let b = c.default_binding();
            if b.is_empty() {
                assert_eq!(validate_binding(b), Err(BindingError::Empty), "{}", c.key());
                continue;
            }
            assert!(
                validate_binding(b).is_ok(),
                "{} 的默认键位不合法：{}",
                c.key(),
                b
            );
        }
    }

    #[test]
    fn planned_commands_never_take_a_shortcut() {
        // 还没实现的命令如果占了键位，用户按下去**什么都不发生**——
        // 那比"菜单里没有这一项"更糟：他以为程序坏了。
        for c in CommandId::ALL {
            if c.state() == CommandState::Planned {
                assert!(
                    c.default_binding().is_empty(),
                    "{} 还是 Planned，却占了键位 {}",
                    c.key(),
                    c.default_binding()
                );
            }
        }
    }

    #[test]
    fn menu_only_ready_commands_are_a_deliberate_list() {
        // 「能执行但故意不给快捷键」必须是明确的选择，不是漏写。
        // 谁新加一条 Ready 命令却忘了给键位，这里会红：要么补键位，
        // 要么把它加进这个清单并想清楚为什么。
        let mut menu_only: Vec<&str> = CommandId::ALL
            .iter()
            .filter(|c| c.state() == CommandState::Ready && c.default_binding().is_empty())
            .map(|c| c.key())
            .collect();
        menu_only.sort_unstable();
        // show_prompt 也在里面：它是诊断命令，入口在自检页的命令列表。
        // save_as_session / close_all_sessions 是**故意不给键**的：前者新建一条记录、
        // 后者关掉所有标签，都不该顺手一个键就做掉。
        // toggle_log_panel 同理：日志面板是个偶尔看一眼的东西，占一个键不划算。
        assert_eq!(
            menu_only,
            vec![
                "about",
                "back_home",
                "close_all_sessions",
                "open_self_test",
                "register_shell_menu",
                "save_as_session",
                "show_prompt",
                "toggle_log_panel",
            ]
        );
    }

    #[test]
    fn every_command_has_a_menu_slot_except_diagnostics() {
        // 用户能找到的入口只有菜单（M2 没有工具栏）。一条命令既不进菜单、
        // 又没有快捷键，就等于**不存在**——这种"写了但没人能用上"的功能最难发现。
        // 只查**已经能执行**的命令：`Planned` 的命令本来就还没入口，
        // 把它们算成"孤儿"等于逼着给没实现的命令挂菜单或键位。
        let orphans: Vec<&str> = CommandId::ALL
            .iter()
            .filter(|c| {
                c.state() == CommandState::Ready
                    && c.menu().is_none()
                    && c.default_binding().is_empty()
            })
            .map(|c| c.key())
            .collect();
        assert_eq!(orphans, vec!["show_prompt"], "只允许诊断命令不进菜单");
    }

    #[test]
    fn default_bindings_do_not_collide() {
        // 两个命令撞同一个键位，用户按下去只会触发其中一个，而且没有提示。
        // 没有快捷键的命令不参与比较：它们都是空串，一起比就变成"五个都撞"。
        let bound: Vec<&str> = CommandId::ALL
            .iter()
            .map(|c| c.default_binding())
            .filter(|b| !b.is_empty())
            .collect();
        let set: HashSet<&str> = bound.iter().copied().collect();
        assert_eq!(set.len(), bound.len(), "默认键位有冲突");
    }

    #[test]
    fn accepts_common_forms() {
        for s in ["ctrl-shift-t", "ctrl+shift+t", "F5", "alt-enter", "ctrl-a"] {
            assert!(validate_binding(s).is_ok(), "{s} 应当合法");
        }
    }

    #[test]
    fn normalizes_plus_and_case() {
        assert_eq!(normalize_binding("Ctrl+Shift+T"), "ctrl-shift-t");
        assert_eq!(validate_binding("Ctrl+Shift+T").unwrap(), "ctrl-shift-t");
    }

    #[test]
    fn rejects_modifier_only() {
        assert_eq!(validate_binding("ctrl"), Err(BindingError::ModifierOnly));
        assert_eq!(
            validate_binding("ctrl-shift"),
            Err(BindingError::ModifierOnly)
        );
    }

    #[test]
    fn rejects_non_modifier_before_last() {
        // `a-b` 不是"同时按 a 和 b"，gpui 会当成未知修饰键——提前拦掉。
        assert!(matches!(
            validate_binding("a-b"),
            Err(BindingError::NonModifierBeforeLast { .. })
        ));
    }

    #[test]
    fn rejects_illegal_chars_and_shapes() {
        assert!(matches!(
            validate_binding("ctrl-空"),
            Err(BindingError::IllegalChar { .. })
        ));
        assert_eq!(validate_binding("-t"), Err(BindingError::EmptyPart));
        assert_eq!(validate_binding("ctrl--t"), Err(BindingError::EmptyPart));
        assert_eq!(validate_binding(""), Err(BindingError::Empty));
        assert!(matches!(
            validate_binding("ctrl-alt-shift-cmd-t"),
            Err(BindingError::TooManyParts { .. })
        ));
    }

    // ---- 作用域登记（按会话） ----

    #[test]
    fn root_scope_is_always_available_in_every_session() {
        let a = ActiveScope::new();
        let s = SessionId::FIRST;
        assert!(a.allows_scope(s, SCOPE_ROOT));
        assert!(a.current(s).is_none(), "还没页面登记");
        assert!(!a.allows_scope(s, "folder"));
        for id in CommandId::ALL {
            assert!(a.allows(s, id), "全局命令在任何会话都该可用");
        }
    }

    #[test]
    fn claim_makes_scope_available_only_in_that_session() {
        let mut a = ActiveScope::new();
        let (s1, s2) = (SessionId(1), SessionId(2));
        a.claim(s1, "folder");

        assert!(a.allows_scope(s1, "folder"));
        assert!(a.allows_scope(s1, SCOPE_ROOT));
        assert!(
            !a.allows_scope(s2, "folder"),
            "另一个会话不该跟着拿到快捷键——多开会串就是这里漏了会话维度"
        );
    }

    #[test]
    fn two_sessions_hold_different_pages_independently() {
        let mut a = ActiveScope::new();
        let (s1, s2) = (SessionId(1), SessionId(2));
        a.claim(s1, "folder");
        a.claim(s2, "text");

        assert!(a.allows_scope(s1, "folder"));
        assert!(!a.allows_scope(s1, "text"));
        assert!(a.allows_scope(s2, "text"));
        assert!(!a.allows_scope(s2, "folder"));
        assert_eq!(a.session_count(), 2);
    }

    #[test]
    fn release_only_touches_own_session_and_own_scope() {
        let mut a = ActiveScope::new();
        let (s1, s2) = (SessionId(1), SessionId(2));
        a.claim(s1, "folder");
        a.claim(s1, "panel");
        a.claim(s2, "text");

        a.release(s1, "panel");
        assert!(a.allows_scope(s1, "folder"), "卸载子面板不该注销页面本身");
        assert_eq!(a.current(s1), Some("folder"));

        a.release(s1, "folder");
        assert_eq!(a.current(s1), None);
        assert!(a.allows_scope(s2, "text"), "会话 1 的注销不该影响会话 2");
    }

    #[test]
    fn nested_claim_keeps_outer_scope_alive() {
        let mut a = ActiveScope::new();
        let s = SessionId::FIRST;
        a.claim(s, "folder");
        a.claim(s, "dialog");
        assert_eq!(a.current(s), Some("dialog"));
        assert!(a.allows_scope(s, "folder"));
        assert!(a.allows_scope(s, "dialog"));
        assert!(a.allows_scope(s, SCOPE_ROOT));
    }

    #[test]
    fn claim_is_idempotent_per_session() {
        let mut a = ActiveScope::new();
        let s = SessionId::FIRST;
        a.claim(s, "folder");
        a.claim(s, "folder");
        assert_eq!(a.stack_of(s).len(), 1, "重复登记不该叠层");
    }

    #[test]
    fn forget_session_clears_everything_for_it() {
        let mut a = ActiveScope::new();
        let (s1, s2) = (SessionId(1), SessionId(2));
        a.claim(s1, "folder");
        a.claim(s2, "text");
        a.forget_session(s1);
        assert_eq!(a.session_count(), 1);
        assert!(!a.allows_scope(s1, "folder"));
        assert!(a.allows_scope(s2, "text"), "别的会话不该被牵连");
    }

    // ---- 键位冲突 ----

    #[test]
    fn cross_scope_same_key_is_allowed() {
        // 文件夹页与文本页都用 Ctrl+C —— 这正是要支持的用法。
        let c = conflicts(&[
            ("folder", "ctrl-c".to_string()),
            ("text", "ctrl-c".to_string()),
        ]);
        assert!(c.is_empty(), "跨作用域同键不该报冲突：{c:?}");
    }

    #[test]
    fn same_scope_same_key_is_a_conflict() {
        let c = conflicts(&[
            ("folder", "ctrl-c".to_string()),
            ("folder", "ctrl-c".to_string()),
        ]);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].scope, "folder");
        assert_eq!(c[0].binding, "ctrl-c");
    }

    #[test]
    fn default_bindings_of_shipped_commands_do_not_conflict() {
        let entries: Vec<(Scope, String)> = CommandId::ALL
            .iter()
            .filter(|c| !c.default_binding().is_empty())
            .map(|c| (c.scope(), c.default_binding().to_string()))
            .collect();
        assert!(conflicts(&entries).is_empty());
    }
}
