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

pub use crate::foundation::keybinding::{
    normalize_binding, pretty_binding, validate_binding, BindingError,
};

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

    // ---- 操作（文件夹比较页，04-§5.2）----
    //
    // 这一组是 M5（文件操作闸门）的入口，现在全部是**占位**：
    // 菜单、工具栏、右键菜单三处都要有它们，用户才知道这个软件将来能干什么。
    // 一条也不接线——文件操作要先过「备份 → 操作 → 验证 → 清理」那条闸门。
    /// 把选中项复制到右侧（新替旧）。
    CopyToRight,
    /// 把选中项复制到左侧（新替旧）。
    CopyToLeft,
    /// 把**本侧独有**文件复制到对侧（源 = 选中行所在侧，目标 = 对侧）。
    ///
    /// 方向不写进命令名：这一条是"本侧 → 对侧"，哪边是"本侧"由**选中行**决定
    /// （旧栈 `DoCtxCopyUniqueClick` 同口径）。菜单文案按侧换成「…复制到右侧 / 左侧」。
    CopyUniqueToOther,
    /// 把**本侧较新**文件复制到对侧。
    CopyNewerToOther,
    /// 强制覆盖（左侧 → 右侧）。方向写在命令本身，不由程序替用户定。
    OverwriteToRight,
    /// 强制覆盖（右侧 → 左侧）。
    OverwriteToLeft,
    /// 同侧剪切（内部剪贴板，手动对齐用）。
    CutItems,
    /// 同侧复制（内部剪贴板）。
    CopyItems,
    /// 把剪贴板内容贴到落点行所在目录。
    PasteItems,
    /// 删除选中项（默认进回收站）。
    DeleteItems,
    /// 撤销上一步文件操作（只能撤一步；文件夹比较页，`Ctrl+Z`）。
    UndoFileOp,
    /// 右键「选择本侧较新文件」（算法选择，候选 = 整棵树 ∩ 视图过滤器）。
    SelectNewer,
    /// 右键「选择本侧独有文件」。
    SelectUnique,
    /// 右键「选择本侧所有文件」。
    SelectAll,

    // ---- 编辑 ----
    /// 展开全部目录。
    ExpandAll,
    /// 折叠全部目录。
    CollapseAll,
    /// 展开这一支（右键：目录 = 自己，文件 = 父目录）。
    ExpandThis,
    /// 折叠这一支。
    CollapseThis,
    /// 全刷新（把磁盘变动读进表格）。只有这一种刷新语义。
    RefreshTree,

    // ---- 搜索 ----
    /// 跳到下一个差异。
    NextDifference,
    /// 跳到上一个差异。
    PrevDifference,
    /// 按名字查找（整棵树，含折叠项）。
    FindFile,
    /// 查找下一个。
    FindNext,
    /// 查找上一个。
    FindPrev,

    // ---- 视图 ----
    /// 主题明暗互切。
    ToggleTheme,
    /// 界面语言中英互切。
    ToggleLanguage,
    /// 会话树面板显隐。
    ToggleSessionTree,
    /// 日志面板显隐。
    ToggleLogPanel,
    /// 工具栏显隐（按会话记住，04-§5.2）。
    ToggleToolbar,

    // ---- 视图过滤器（工具栏三按钮；**不进菜单**，04-§5.2 已把菜单那组删掉）----
    /// 显示所有项。
    FilterAll,
    /// 显示差异项（含独有、较新）。
    FilterDifferences,
    /// 显示相同项。
    FilterSame,
    /// 显示独有项（左独有 + 右独有）。
    FilterUnique,
    /// 显示左边独有项。
    FilterLeftOnly,
    /// 显示右边独有项。
    FilterRightOnly,
    /// 显示差异中的不独有项（较新 / 特别差异）。
    FilterDiffNonUnique,
    /// 显示左边较新项。
    FilterLeftNewer,
    /// 显示右边较新项。
    FilterRightNewer,
    /// 显示左边较新和左边独有项。
    FilterLeftNewerOrOnly,
    /// 显示右边较新和右边独有项。
    FilterRightNewerOrOnly,
    /// 显示**上下文**（文本页：每个差异段前后各留几行）。`04-§5.3.1` 的四按钮之一。
    FilterContext,
    /// 交换左右路径（地址栏 ⇄ 与工具栏「交换」同一动作）。
    SwapSides,

    // ---- 文本比较页（M4，04-§5.3.1 / §10）----
    //
    // 这一组只属于文本页。加它们的时候顺手核了 `shown_on`：
    // 那个 match 末尾有 `_ => true` 兜底，**不加分支就会同时出现在主页与文件夹页菜单里**
    // （M2 清单 §2.10 那次四条命令一起进主页菜单，就是它）。
    /// 把选中行复制到右侧（整行替换目标侧对应行，04-§10.6）。
    TextCopyToRight,
    /// 把选中行复制到左侧。
    TextCopyToLeft,
    /// 「忽略空白」开关：空白差异算不算区别（就是会话规则里的 `ignore_whitespace`）。
    ///
    /// 与设置页、会话编辑窗里那三项同**一条判据**，区别只是"就地可切"：
    /// 改完立刻重排，不用开编辑窗再点确定（那是"改规则"，这是"看一眼"）。
    ///
    /// 名字里 `Ws` = 空白，`Diff` = 算不算差异。按钮与菜单文案统一叫「忽略空白」，
    /// 与 `opt.text.ignore_ws` / `cmp.text.ignore.ws` 同一个说法。
    ToggleWsDiff,
    /// 保存文本页的鼠标落点所在栏（`Ctrl+S`；不进菜单，避免与「保存编辑过的文件」混淆）。
    ///
    /// 行为按鼠标落点（没进过正文则退到焦点侧）：落在某一栏 → 只保存该栏
    /// （等同地址栏该栏保存按钮，干净时不动）；都没有 → 保存两栏所有未保存侧。
    /// 与文件夹页的「保存会话」同键 `Ctrl+S`，靠页面作用域隔离（`shares_page_with`）。
    TextSave,
    /// 「文件 → 保存编辑过的文件」：检查两栏，**哪栏脏就保存哪栏**（两栏都脏就都保存）。
    ///
    /// 与 `Ctrl+S`（保存鼠标落点所在栏）分成两条命令：菜单项没有歧义地保存全部编辑过的栏；
    /// 不占快捷键（Ctrl+S 归 `TextSave`）。
    TextSaveEdited,
    /// 撤销上一次行级改动（行级复制 / 插入 / 删除）。
    ///
    /// `Ctrl+Z` 在文件夹页归 `UndoFileOp`（撤销上一步文件操作）；两页作用域不重叠。
    TextUndo,
    /// 重做上一次撤销（`Ctrl+Y`）。
    ///
    /// 与 `TextUndo` 是**一对**，必须同一层：撤销栈在会话（一步换两栏行表 + 对齐表），
    /// 所以重做也由会话做——栏内那套已经删掉了，别在这儿又长出一个"栏内重做"。
    TextRedo,
    FindText,
    TextCut,
    TextCopy,
    TextPaste,
    TextDelete,
    /// 重新读两侧文件并重排（文本页的「重新载入」）。
    ///
    /// **不绑 F5**：F5 已归文件夹页的「刷新」，同一个键在键表里只许绑一处。
    TextReload,
    /// 跳到指定位置（文本页工具栏的「跳转」）。
    ///
    /// 输入认三种：完整坐标 `A-0134-01234`、省字母 `0134-01234`、扁平行号 `1234`。
    /// 大文件上"按坐标找回来"是它的主场——用户从行号槽抄一串，回车就回去。
    TextGoto,

    // ---- 工具 ----
    /// 打开选项面板。
    OpenOptions,
    /// 注册系统右键菜单（写注册表）。属外部集成，M6。
    RegisterShellMenu,
    /// 注销系统右键菜单。
    UnregisterShellMenu,
    /// 编辑「默认文件夹比较设置」（只改文件夹一类会话的全局默认规则）。
    OpenFolderDefaults,
    /// 编辑「默认文本比较设置」。
    OpenTextDefaults,

    // ---- 帮助 ----
    /// 关于本程序。
    About,
    /// 打开帮助手册（随包 PDF）。
    HelpDocs,
    /// 检查更新。
    CheckUpdate,
    /// 表格内原位重命名（右键 F2，04-§5.2.1）。只在右键菜单里出现。
    RenameItem,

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

/// 快捷键管线里的站点。**浮层不在其中**：浮层不是"站"，它是优先于整条管线的一层。
pub enum Station {
    /// 一站：与窗口/会话无关。
    App,
    /// 二站：活动会话页。
    SessionPage,
}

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

/// 判断"此刻能不能按"所需要的现场。
///
/// 与 [`CommandState`] 是两件事，别合并：
/// - `state()` 回答**这个功能写了没有**（`Planned` / `Ready`）——它是静态的，随代码变；
/// - 这里回答**现在这一步能不能按**——它随用户的选中变，同一秒里可能从能变不能。
///
/// 两种"不可用"在界面上的表现**不一样**，所以必须分开：
/// `Planned` 照常可点，点了说清"还没做"（置灰会被当成坏了）；
/// 现场不满足则**置灰且不响应**（方向不对就是按不了，解释不了别的）。
///
/// 只有两个纯值，界面把现成的东西摘出来传进来——core 不认识 gpui，也不认识选中集。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandContext {
    /// 有没有选中项。空选中 = 没有操作对象。
    pub has_selection: bool,
    /// 「本侧」：**选中行**所在侧（不是光标行，见 04-§5.3）。存**名字** `0`/`1`。
    pub action_side: usize,
    /// 选中项**恰好一项**。重命名要它：多选时改名等于替用户猜"留哪个名字"。
    pub single_selection: bool,
    /// 内部剪贴板有内容。「粘贴」的可用性只看这一条——
    /// 与"有没有选中"无关（文件管理器里粘贴也不需要先选东西）。
    pub clip_has_items: bool,
    /// 文本页：选中的行里**有没有左侧内容**可以往右复制。
    ///
    /// 与 `has_selection` 分开，是因为文本页的"选中"是**一对行**：
    /// 选中的那几行可能全在右侧（左独有行往左复制没内容），
    /// 这时候按钮该灰着——灰着比"点了弹一句先选行"更早地把话说清楚。
    pub text_copy_left_ok: bool,
    /// 同上，往左复制（选中的行里有右侧内容）。
    pub text_copy_right_ok: bool,
    /// 文本页：撤销栈里有东西。
    pub text_undo_ok: bool,
    /// 文本页：重做栈里有东西。
    pub text_redo_ok: bool,
    /// 文件夹页：有「上一步文件操作」可以撤销（只能撤一步）。
    pub file_undo_ok: bool,
}

impl CommandContext {
    /// 没有选中项（主页、空会话、刚刷新完）。
    pub const fn none() -> Self {
        Self {
            has_selection: false,
            action_side: 0,
            single_selection: false,
            clip_has_items: false,
            text_copy_left_ok: false,
            text_copy_right_ok: false,
            text_undo_ok: false,
            text_redo_ok: false,
            file_undo_ok: false,
        }
    }

    /// 文本页的行级复制能不能做（两个方向各一个开关）。
    pub const fn with_text_copy(mut self, left_ok: bool, right_ok: bool) -> Self {
        self.text_copy_left_ok = left_ok;
        self.text_copy_right_ok = right_ok;
        self
    }

    /// 文本页的撤销能不能用。
    pub const fn with_text_undo(mut self, ok: bool) -> Self {
        self.text_undo_ok = ok;
        self
    }

    /// 文本页的重做能不能用。
    pub const fn with_text_redo(mut self, ok: bool) -> Self {
        self.text_redo_ok = ok;
        self
    }

    /// 选中了东西，`target` 是选中行所在侧（**名字** `0`/`1`）。
    pub const fn selection(target: usize) -> Self {
        Self {
            has_selection: true,
            action_side: target & 1,
            single_selection: true,
            clip_has_items: false,
            text_copy_left_ok: false,
            text_copy_right_ok: false,
            text_undo_ok: false,
            text_redo_ok: false,
            file_undo_ok: false,
        }
    }

    /// 选中了 `count` 项（`target` 是选中行所在侧，**名字** `0`/`1`）。
    pub const fn selection_of(target: usize, count: usize) -> Self {
        Self {
            has_selection: count > 0,
            action_side: target & 1,
            single_selection: count == 1,
            clip_has_items: false,
            text_copy_left_ok: false,
            text_copy_right_ok: false,
            text_undo_ok: false,
            text_redo_ok: false,
            file_undo_ok: false,
        }
    }

    /// 剪贴板里有没有东西（粘贴的可用性只看它）。
    pub const fn with_clip(mut self, has: bool) -> Self {
        self.clip_has_items = has;
        self
    }

    /// 文件夹页：有没有「上一步」可以撤销。
    pub const fn with_file_undo(mut self, ok: bool) -> Self {
        self.file_undo_ok = ok;
        self
    }
}

impl CommandId {
    /// **此刻**能不能按。只判"有没有对象"与"方向对不对"，不判业务规则
    /// （能不能覆盖、磁盘够不够那些在各驱动里）。
    ///
    /// 方向复制是本条的起因：工具栏上那两颗按钮画的就是箭头（`复制 →` / `← 复制`），
    /// 箭头指着哪边就是往哪边搬。选中行在左时，往左搬没有意义——**置灰**比
    /// "点了没反应"或"弹一句说不通"都直接。
    pub const fn available_in(self, ctx: CommandContext) -> bool {
        match self {
            // `action_side` 是**名字**（0/1）：本侧是 0 才允许"往 1 搬"。
            Self::CopyToRight => ctx.has_selection && ctx.action_side == 0,
            Self::CopyToLeft => ctx.has_selection && ctx.action_side == 1,
            // 强制覆盖是同一方向的"更强版本"：选中在左就只开放「左侧→右侧」那一项
            // （旧栈 `MainForm.pas` 的可用性口径：四项里两项有效、两项灰）。
            Self::OverwriteToRight => ctx.has_selection && ctx.action_side == 0,
            Self::OverwriteToLeft => ctx.has_selection && ctx.action_side == 1,
            // 「本侧 → 对侧」这两条方向是推出来的：只要有选中，方向就成立。
            Self::CopyUniqueToOther | Self::CopyNewerToOther => ctx.has_selection,
            // 对齐类（P7b）：剪切 / 复制 / 删除都要有对象；重命名还要**恰好一项**。
            // 置灰而不是"点了给一句说不通"——没有对象时这两颗按钮本来就是死的。
            Self::CutItems | Self::CopyItems | Self::DeleteItems => ctx.has_selection,
            Self::RenameItem => ctx.single_selection,
            // 粘贴只看剪贴板：没选东西也能粘（文件管理器同款）。
            Self::PasteItems => ctx.clip_has_items,
            // 文本页的行级复制：方向由"选中行在西侧"决定，没有选中就是死的。
            // 撤销：栈里有东西才亮（空栈的 Ctrl+Z 什么都不该发生，也不该响）。
            Self::TextUndo => ctx.text_undo_ok,
            // 重做：栈里有东西才亮（单独一份 `text_redo_ok`，撤销完一步后重做仍可用）。
            Self::TextRedo => ctx.text_redo_ok,
            // 上一步文件操作可撤销：只有最近一次成功操作留下记录时亮。
            Self::UndoFileOp => ctx.file_undo_ok,
            Self::TextCopyToRight => ctx.text_copy_right_ok,
            Self::TextCopyToLeft => ctx.text_copy_left_ok,
            _ => true,
        }
    }
}

impl CommandId {
    /// 这条命令如果是一条「换视图过滤器」，对应的枚举值。
    ///
    /// **唯一映射处**：工具栏按钮的选中态、下拉的勾选态、`dispatch` 的执行
    /// 都读它。三处各写一份 match，加一档就要改三处，漏一处就是"点了没反应"。
    pub const fn as_filter(self) -> Option<crate::ViewFilter> {
        use crate::ViewFilter as V;
        match self {
            Self::FilterAll => Some(V::All),
            Self::FilterDifferences => Some(V::Differences),
            Self::FilterSame => Some(V::Same),
            Self::FilterUnique => Some(V::Unique),
            Self::FilterLeftOnly => Some(V::LeftOnly),
            Self::FilterRightOnly => Some(V::RightOnly),
            Self::FilterDiffNonUnique => Some(V::DiffNonUnique),
            Self::FilterLeftNewer => Some(V::LeftNewer),
            Self::FilterRightNewer => Some(V::RightNewer),
            Self::FilterLeftNewerOrOnly => Some(V::LeftNewerOrOnly),
            Self::FilterRightNewerOrOnly => Some(V::RightNewerOrOnly),
            _ => None,
        }
    }

    /// 全部命令，按声明顺序。菜单与 dump 都遍历它。
    pub const ALL: [CommandId; 76] = [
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
        // 撤销上一步排「操作」组第一项（2026-12-25 搭档定）：菜单顺序按 ALL 遍历。
        Self::UndoFileOp,
        Self::CopyToRight,
        Self::CopyToLeft,
        Self::CopyUniqueToOther,
        Self::CopyNewerToOther,
        Self::OverwriteToRight,
        Self::OverwriteToLeft,
        Self::CutItems,
        Self::CopyItems,
        Self::PasteItems,
        Self::DeleteItems,
        Self::SelectNewer,
        Self::SelectUnique,
        Self::SelectAll,
        Self::ExpandAll,
        Self::CollapseAll,
        Self::ExpandThis,
        Self::CollapseThis,
        Self::RefreshTree,
        // 「搜索」组里的显示顺序 = 这里的顺序（`menu_groups` 就按 ALL 遍历）。
        // 查找三项排在差异导航之前：菜单叫「搜索」，先给"找内容"，再给"找差异"。
        Self::FindFile,
        Self::FindNext,
        Self::FindPrev,
        Self::NextDifference,
        Self::PrevDifference,
        Self::ToggleTheme,
        Self::ToggleLanguage,
        Self::ToggleSessionTree,
        Self::ToggleLogPanel,
        Self::ToggleToolbar,
        Self::FilterAll,
        Self::FilterDifferences,
        Self::FilterSame,
        Self::FilterUnique,
        Self::FilterLeftOnly,
        Self::FilterRightOnly,
        Self::FilterDiffNonUnique,
        Self::FilterLeftNewer,
        Self::FilterRightNewer,
        Self::FilterLeftNewerOrOnly,
        Self::FilterRightNewerOrOnly,
        Self::SwapSides,
        Self::OpenOptions,
        Self::RegisterShellMenu,
        Self::UnregisterShellMenu,
        Self::OpenFolderDefaults,
        Self::OpenTextDefaults,
        Self::About,
        Self::HelpDocs,
        Self::CheckUpdate,
        Self::RenameItem,
        Self::ShowPrompt,
        // 文本比较页（M4）。**漏在这里的后果是三处同时失效**：
        // 菜单不长出这一项、键位表里没有它、`--dump-state` 也查不到——
        // 而枚举、key()、shown_on() 全都写对了，看起来"明明加了"。
        Self::FilterContext,
        Self::TextCopyToRight,
        Self::TextCopyToLeft,
        Self::ToggleWsDiff,
        Self::TextReload,
        Self::TextSave,
        Self::TextSaveEdited,
        Self::TextUndo,
        Self::TextRedo,
        Self::FindText,
        Self::TextCut,
        Self::TextCopy,
        Self::TextPaste,
        Self::TextDelete,
        Self::TextGoto,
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
            Self::CopyToRight => "copy_to_right",
            Self::CopyToLeft => "copy_to_left",
            Self::CopyUniqueToOther => "copy_unique_to_other",
            Self::CopyNewerToOther => "copy_newer_to_other",
            Self::OverwriteToRight => "overwrite_to_right",
            Self::OverwriteToLeft => "overwrite_to_left",
            Self::CutItems => "cut_items",
            Self::CopyItems => "copy_items",
            Self::PasteItems => "paste_items",
            Self::DeleteItems => "delete_items",
            Self::UndoFileOp => "undo_file_op",
            Self::SelectNewer => "select_newer",
            Self::SelectUnique => "select_unique",
            Self::SelectAll => "select_all",
            Self::ExpandAll => "expand_all",
            Self::CollapseAll => "collapse_all",
            Self::RefreshTree => "refresh_tree",
            Self::NextDifference => "next_difference",
            Self::PrevDifference => "prev_difference",
            Self::FindFile => "find_file",
            Self::FindNext => "find_next",
            Self::FindPrev => "find_prev",
            Self::ToggleTheme => "toggle_theme",
            Self::ToggleLanguage => "toggle_language",
            Self::ToggleSessionTree => "toggle_session_tree",
            Self::ToggleLogPanel => "toggle_log_panel",
            Self::ToggleToolbar => "toggle_toolbar",
            Self::FilterAll => "filter_all",
            Self::FilterDifferences => "filter_differences",
            Self::FilterSame => "filter_same",
            Self::FilterUnique => "filter_unique",
            Self::FilterLeftOnly => "filter_left_only",
            Self::FilterRightOnly => "filter_right_only",
            Self::FilterDiffNonUnique => "filter_diff_non_unique",
            Self::FilterLeftNewer => "filter_left_newer",
            Self::FilterRightNewer => "filter_right_newer",
            Self::FilterLeftNewerOrOnly => "filter_left_newer_or_only",
            Self::FilterRightNewerOrOnly => "filter_right_newer_or_only",
            Self::FilterContext => "filter_context",
            Self::TextCopyToRight => "text_copy_to_right",
            Self::TextCopyToLeft => "text_copy_to_left",
            Self::ToggleWsDiff => "toggle_ws_diff",
            Self::TextReload => "text_reload",
            Self::TextSave => "text_save",
            Self::TextSaveEdited => "text_save_edited",
            Self::TextUndo => "text_undo",
            Self::TextRedo => "text_redo",
            Self::FindText => "find_text",
            Self::TextCut => "text_cut",
            Self::TextCopy => "text_copy",
            Self::TextPaste => "text_paste",
            Self::TextDelete => "text_delete",
            Self::TextGoto => "text_goto",
            Self::ExpandThis => "expand_this",
            Self::CollapseThis => "collapse_this",
            Self::SwapSides => "swap_sides",
            Self::OpenOptions => "open_options",
            Self::RegisterShellMenu => "register_shell_menu",
            Self::UnregisterShellMenu => "unregister_shell_menu",
            Self::OpenFolderDefaults => "open_folder_defaults",
            Self::OpenTextDefaults => "open_text_defaults",
            Self::About => "about",
            Self::HelpDocs => "help_docs",
            Self::CheckUpdate => "check_update",
            Self::RenameItem => "rename_item",
            Self::ShowPrompt => "show_prompt",
        }
    }

    /// 显示名走键表，这里只给键名——文案不在这儿拼。
    /// 菜单/按钮上的文案键，**按页面可能不同**。
    ///
    /// 目前只有一条：`FindFile` 在文件夹页是「查找文件名…」，在文本页是「查找文本…」——
    /// 同一条命令，两页查的不是一种东西（文件名 vs 文本内容）。
    /// 名字指着另一件事是最容易误导的一种错：用户在文本页点「查找文件名…」，
    /// 会以为这个框是去翻文件的。
    pub const fn name_key_on(self, page: MenuPage) -> &'static str {
        match (self, page) {
            (Self::FindFile, MenuPage::TextCompare) => crate::lang::keys::CMD_FIND_TEXT,
            _ => self.name_key(),
        }
    }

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
            Self::CopyToRight => "cmd.copy_to_right",
            Self::CopyToLeft => "cmd.copy_to_left",
            // 这两条的方向是推出来的，句子有两个版本；这里给默认那一版，
            // 右键菜单按 `to_right` 自己换成另一版（见 `ctx_menu::entries`）。
            Self::CopyUniqueToOther => "ctx.copy_unique_right",
            Self::CopyNewerToOther => "ctx.copy_newer_right",
            Self::OverwriteToRight => "cmd.overwrite_to_right",
            Self::OverwriteToLeft => "cmd.overwrite_to_left",
            Self::CutItems => "cmd.cut_items",
            Self::CopyItems => "cmd.copy_items",
            Self::PasteItems => "cmd.paste_items",
            Self::DeleteItems => "cmd.delete_items",
            Self::UndoFileOp => "cmd.undo_file_op",
            Self::SelectNewer => "ctx.select_newer",
            Self::SelectUnique => "ctx.select_unique",
            Self::SelectAll => "ctx.select_all",
            Self::ExpandAll => "cmd.expand_all",
            Self::CollapseAll => "cmd.collapse_all",
            Self::RefreshTree => "cmd.refresh_tree",
            Self::NextDifference => "cmd.next_difference",
            Self::PrevDifference => "cmd.prev_difference",
            Self::FindFile => "cmd.find_file",
            Self::FindNext => "cmd.find_next",
            Self::FindPrev => "cmd.find_prev",
            Self::ToggleTheme => "cmd.toggle_theme",
            Self::ToggleLanguage => "cmd.toggle_language",
            Self::ToggleSessionTree => "cmd.toggle_session_tree",
            Self::ToggleLogPanel => "cmd.toggle_log_panel",
            Self::ToggleToolbar => "cmd.toggle_toolbar",
            Self::FilterAll => "cmd.filter_all",
            Self::FilterDifferences => "cmd.filter_diff",
            Self::FilterSame => "cmd.filter_same",
            Self::FilterUnique => "cmd.filter_unique",
            Self::FilterLeftOnly => "cmd.filter_left_only",
            Self::FilterRightOnly => "cmd.filter_right_only",
            Self::FilterDiffNonUnique => "cmd.filter_diff_non_unique",
            Self::FilterLeftNewer => "cmd.filter_left_newer",
            Self::FilterRightNewer => "cmd.filter_right_newer",
            Self::FilterLeftNewerOrOnly => "cmd.filter_left_newer_or_only",
            Self::FilterRightNewerOrOnly => "cmd.filter_right_newer_or_only",
            Self::FilterContext => "cmd.filter_context",
            Self::TextCopyToRight => "cmd.text_copy_to_right",
            Self::TextCopyToLeft => "cmd.text_copy_to_left",
            Self::ToggleWsDiff => "cmd.toggle_ws_diff",
            Self::TextReload => "cmd.text_reload",
            Self::TextSave => "cmd.text_save",
            Self::TextSaveEdited => "cmd.text_save_edited",
            Self::TextUndo => "cmd.text_undo",
            Self::TextRedo => "cmd.text_redo",
            Self::FindText => "cmd.find_text",
            Self::TextCut => "cmd.text_cut",
            Self::TextCopy => "cmd.text_copy",
            Self::TextPaste => "cmd.text_paste",
            Self::TextDelete => "cmd.text_delete",
            Self::TextGoto => "cmd.text_goto",
            Self::ExpandThis => "ctx.expand_this",
            Self::CollapseThis => "ctx.collapse_this",
            Self::SwapSides => "cmd.swap_sides",
            Self::OpenOptions => "cmd.open_options",
            Self::RegisterShellMenu => "cmd.register_shell_menu",
            Self::UnregisterShellMenu => "cmd.unregister_shell_menu",
            Self::OpenFolderDefaults => "cmd.open_folder_defaults",
            Self::OpenTextDefaults => "cmd.open_text_defaults",
            Self::About => "cmd.about",
            Self::HelpDocs => "cmd.help_docs",
            Self::CheckUpdate => "cmd.check_update",
            Self::RenameItem => "cmd.rename_item",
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
            // 原来写 `ctrl-comma`：一是**显示**时直接上屏成了 `ctrl-comma`（内部名），
            // 二是"用逗号这个字符命名"在非英文布局下未必对应同一个物理键。
            // 换成字母组合：字母在各拉丁布局下位置稳定，`Ctrl+Alt+O` 也不易撞车。
            Self::OpenOptions => "ctrl-alt-o",
            // 刷新（04-§13.1）：F5 与工具栏「刷新」同一动作。
            Self::RefreshTree => "f5",
            // 导航与查找（04-§13.1）：F7 / Shift+F7 / Ctrl+F / F3 / Shift+F3。
            Self::NextDifference => "f7",
            Self::PrevDifference => "shift-f7",
            Self::FindFile => "ctrl-f",
            Self::FindNext => "f3",
            Self::FindPrev => "shift-f3",
            // 展开 / 折叠全部（04-§13.1）：整棵树收放的键，旧栈就是这个。
            Self::ExpandAll => "ctrl-shift-e",
            Self::CollapseAll => "ctrl-shift-c",
            // 交换左右是"看一眼另一边"的高频动作，值得一个键（04-§5.2 早先的菜单项
            // 被删掉了，键位保留下来给工具栏与地址栏那两处入口共用）。
            Self::SwapSides => "ctrl-shift-x",
            // 复制到对侧（04-§13.1 规划的键位）：方向就在键上，与文件管理器习惯一致。
            Self::CopyToRight => "ctrl-shift-right",
            Self::CopyToLeft => "ctrl-shift-left",
            // 没有快捷键的那些——**每一条都写清楚为什么**：
            // - 关于：不是用户每天要做的事，占了键位就是让真命令少一个顺手键；
            // - 帮助手册：菜单与选项窗「关于」页都有入口，不占键位；
            // - 返回主页：主页是基座，回来靠关会话（Ctrl+W），不需要单独的键；
            // - 提示框：诊断命令，不给菜单也不占键位（`--diag-dispatch show_prompt` 可触发）。
            Self::BackHome | Self::About | Self::HelpDocs | Self::ShowPrompt => "",
            // 另存为 / 关闭所有会话：**故意不给键位**（前者新建一条记录、后者关掉所有标签，
            // 都不该顺手一个键就做掉）。
            Self::SaveAsSession | Self::CloseAllSessions => "",
            // `Planned` 一律没有键位。还没接的键位先记在这儿，接线时连同 action 一起加：
            //   open_session ctrl-o（二级菜单容器，本身不执行）/ toggle_log_panel（规划未定）
            Self::OpenSession | Self::ToggleLogPanel => "",
            // 注册右键菜单是"很久才做一次"的设置，菜单入口足够，不占键位。
            Self::RegisterShellMenu => "",
            // 对齐类四条（P7b）：与文件管理器一致的键，用户不用学。
            Self::CutItems => "ctrl-x",
            Self::CopyItems => "ctrl-c",
            Self::PasteItems => "ctrl-v",
            // 删除条目：主键位 `Ctrl+D`（2026-12-18 搭档定，菜单/右键提示只显示它）；
            // 系统默认的 `Delete` 也生效，但不提示在界面（见 `hidden_bindings`）。
            // **不绑 `Delete` 为主键**：`Delete` 归有光标的地方（左右栏、单行框、
            // 行地址框、查找框）自己接；删除动作不是按一下就没——先走预演与确认框。
            Self::DeleteItems => "ctrl-d",
            Self::RenameItem => "f2",
            // 撤销上一步文件操作：与文本页的 `TextUndo` 同键，两页作用域不重叠。
            Self::UndoFileOp => "ctrl-z",
            // 下面这一批**全部是占位**（还没接实现）。`Planned` 一律不许占键位，
            // 单测 `planned_commands_never_take_a_shortcut` 守着这条。
            //
            // 规划里的键位记在这儿，接线时连同 action 一起补：
            //   expand_all ctrl-shift-e / collapse_all ctrl-shift-c /
            //   refresh_tree f5 / next_difference f7 / prev_difference shift-f7 /
            //   find_name ctrl-f / find_next f3 / find_prev shift-f3 /
            //   toggle_toolbar ctrl-shift-t（与切主题撞车，接线时二选一）/
            //   rename_item f2 / open_folder_defaults / open_text_defaults /
            //   unregister_shell_menu / check_update
            Self::OverwriteToRight
            | Self::OverwriteToLeft
            | Self::CopyUniqueToOther
            | Self::CopyNewerToOther
            | Self::ToggleToolbar
            | Self::UnregisterShellMenu
            | Self::OpenFolderDefaults
            | Self::OpenTextDefaults
            | Self::CheckUpdate
            // 三条选择器只在右键菜单里，不给快捷键（旧栈也没有）。
            | Self::SelectNewer
            | Self::SelectUnique
            | Self::SelectAll => "",
            // 视图过滤器**故意不给键**：它是"看哪一档"的选择，不是动作；
            // 而 11 档各占一个键，会把 F7/F3/F5 这些真要按的键全挤掉。
            // 「展开 / 折叠此文件夹」只在右键菜单里，同样不给键。
            Self::FilterAll
            | Self::FilterDifferences
            | Self::FilterSame
            | Self::FilterUnique
            | Self::FilterLeftOnly
            | Self::FilterRightOnly
            | Self::FilterDiffNonUnique
            | Self::FilterLeftNewer
            | Self::FilterRightNewer
            | Self::FilterLeftNewerOrOnly
            | Self::FilterRightNewerOrOnly
            | Self::FilterContext
            | Self::ExpandThis
            | Self::CollapseThis => "",
            // 文本页行级复制两条按 04-§10.6 取 `Ctrl+Shift+→/←`：与文件夹页的
            // `CopyToRight/Left` 同键，但两页分属不同页面作用域（`active_on` 不重叠），
            // 三个站按活动页登记，同一时刻只有一页的表在站上——不会互相顶掉。
            Self::TextCopyToRight => "ctrl-shift-right",
            Self::TextCopyToLeft => "ctrl-shift-left",
            // 文本页其余菜单项：与常见编辑器一致（剪切/复制/粘贴/删除）；
            // 与文件夹页同名键通过页面作用域隔离（见 `shares_page_with`）。
            Self::TextCut => "ctrl-x",
            Self::TextCopy => "ctrl-c",
            Self::TextPaste => "ctrl-v",
            // 文本删除与文件夹条目的删除统一为：主键 `Ctrl+D`，系统默认的 `Delete`
            // 作为固定附加键同时生效（见 `hidden_bindings`，2026-12-20 搭档定）。
            Self::TextDelete => "ctrl-d",
            // 保存文本页（Ctrl+S）：与文件夹页的「保存会话」同键，但两页作用域不重叠；
            // 文本页保存会话仍可用菜单「另存为 / 编辑会话」，不占 Ctrl+S。
            Self::TextSave => "ctrl-s",
            // 换页过滤器与低频动作：不占键位。
            Self::ToggleWsDiff
            | Self::TextReload
            | Self::TextSaveEdited => "",
            // 跳到行：`Ctrl+G` 是通用习惯（编辑器 / IDE 都一样），且本程序里没被占。
            Self::TextGoto => "ctrl-g",
            Self::TextUndo => "ctrl-z",
            // 与 Windows 记事本 / 大多数编辑器一致；`Ctrl+Shift+Z` 现在没人接
            // （键位表一条命令一个默认键），用户按它不会有反应，见清单 C-11。
            Self::TextRedo => "ctrl-y",
            // 文本页的「查找文本」命令是工具栏/查找框的旧入口，不带快捷键；
            // 菜单里的「查找文本…」由 `FindFile`（Ctrl+F，按页换名）承担。
            Self::FindText => "",
        }
    }

    /// **固定附加键位**（不可改；参与命中/执行；菜单/右键提示只读主键位 `default_binding`）。
    ///
    /// 文件夹页删除条目与文本页删除共用同一套：`Delete` 是系统默认键，
    /// 与 `Ctrl+D` 同时生效，但不能改（2026-12-18 定，2026-12-20 文本页对齐）。
    /// 菜单/右键提示只显示主键 `Ctrl+D`；选项窗「快捷键」页把 `Delete` 当成固定附加键
    /// 一并显示出来（标「固定」）。
    pub const fn hidden_bindings(self) -> &'static [&'static str] {
        match self {
            Self::DeleteItems | Self::TextDelete => &["delete"],
            _ => &[],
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
            | Self::About
            | Self::HelpDocs
            // 过滤器三连与交换：视图层已经能执行（`Shell::set_filter` / `swap_sides`），
            // 它们缺的只是"入口"，而入口就是工具栏与地址栏。
            | Self::FilterAll
            | Self::FilterDifferences
            | Self::FilterSame
            | Self::FilterUnique
            | Self::FilterLeftOnly
            | Self::FilterRightOnly
            | Self::FilterDiffNonUnique
            | Self::FilterLeftNewer
            | Self::FilterRightNewer
            | Self::FilterLeftNewerOrOnly
            | Self::FilterRightNewerOrOnly
            // 文本页那十条：**表与键位照 B**（它们本来就该是这个状态），
            // 但执行还没接（空壳阶段）——点下去由 `dispatch` 那句「还没接」兜住。
            //
            // 为什么不挂 `Planned`：`planned_commands_never_take_a_shortcut` 盯着
            // "没实现的命令不许占键位"（按下去什么都不发生比没有这一项更糟）。
            // 而这十条的键位（Ctrl+S / Ctrl+Z …）是既定口径，不该为了"暂时没实现"
            // 把键让出来——那会让用户以为这些操作没有快捷键。
            | Self::FilterContext
            | Self::ToggleWsDiff
            | Self::TextReload
            | Self::TextSave
            | Self::TextSaveEdited
            | Self::TextUndo
            | Self::TextRedo
            | Self::TextGoto
            | Self::TextCopyToRight
            | Self::TextCopyToLeft
            | Self::ExpandAll
            | Self::CollapseAll
            | Self::ExpandThis
            | Self::CollapseThis
            | Self::NextDifference
            | Self::PrevDifference
            | Self::FindFile
            | Self::FindNext
            | Self::FindPrev
            | Self::RefreshTree
            | Self::SwapSides
            | Self::ToggleToolbar
            // 三条「选择本侧…」是纯内存动作（只改选中集合），不写盘。
            | Self::SelectNewer
            | Self::SelectUnique
            | Self::SelectAll
            // 同步类四条（P7a-2）：走的是"预演 → 确认 → 执行（进度/取消）→ 报账"那条闸门。
            // 选择器三条不写盘，这四条**会写盘**。
            | Self::CopyToRight
            | Self::CopyToLeft
            | Self::CopyUniqueToOther
            | Self::CopyNewerToOther
            // 强制覆盖两条（P7a-3）：与方向复制同一条闸门，只是覆盖方式换成"无论新旧"。
            // 用户必须显式走这条菜单项——它不会被任何默认值选中（04-§5.2 / 01-§6.4）。
            | Self::OverwriteToRight
            | Self::OverwriteToLeft
            // 文本页编辑五条（2026-11-16 接上）：作用于**焦点所在那一栏**。
            | Self::FindText
            | Self::TextCut
            | Self::TextCopy
            | Self::TextPaste
            | Self::TextDelete
            | Self::ShowPrompt => CommandState::Ready,
            // 「打开会话…」是**二级菜单的容器**，自己不执行动作（点它只会展开列表）。
            // 所以它不进 Ready——免得菜单以为它"能点"。
            // 「打开会话…」是二级菜单容器（点它只展开列表，自己不执行动作）。
            // 右键菜单注册：界面入口在选项窗那一页，菜单这条撤了；功能属 M6（写注册表）。
            Self::OpenSession | Self::RegisterShellMenu => CommandState::Planned,
            // 以下尚未实现（`Planned`）：其中「检查更新」暂不挂任何菜单，
            // 等真正接上实现后再挂回「帮助」组；其余仍在选项窗或将来入口，不占主菜单。
            // 文件操作要先过 M5 那条闸门，不是"接个回调"就能开的。
            // 对齐类五条（P7b）已接线：见 `pc_ui::align_ops`。
            // 它们会写盘（粘贴 / 删除），走的是**对齐类**那条闸门与确认框，
            // 与同步类零引用。
            Self::CutItems
            | Self::CopyItems
            | Self::PasteItems
            | Self::DeleteItems
            | Self::RenameItem
            | Self::UndoFileOp => CommandState::Ready,
            Self::UnregisterShellMenu
            | Self::OpenFolderDefaults
            | Self::OpenTextDefaults
            | Self::CheckUpdate => CommandState::Planned,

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
            | Self::QuitApp => Some(k::MENU_SESSION),
            // 「主页」归**视图**（2026-11-06 搭档定）：它改的是"看哪儿"，
            // 不是"对这条会话做什么"。工具栏那颗「主页」与这一项是同一个入口，
            // 表述也统一成「主页」（原来菜单里叫「返回主界面」）。
            Self::BackHome
            | Self::ToggleSessionTree
            | Self::ToggleLogPanel
            | Self::ToggleToolbar => Some(k::MENU_VIEW),
            // 操作 / 编辑 / 搜索三组只属于文件夹比较页（04-§5.2）。
            Self::CopyToRight
            | Self::CopyToLeft
            | Self::OverwriteToRight
            | Self::OverwriteToLeft
            | Self::CutItems
            | Self::CopyItems
            | Self::PasteItems
            | Self::DeleteItems
            | Self::UndoFileOp => Some(k::MENU_OPERATE),
            Self::ExpandAll
            | Self::CollapseAll
            | Self::RefreshTree => Some(k::MENU_EDIT),
            // 文本页：行级复制归「编辑」，忽略空白与重新载入归「视图」「文件」。
            // 「上下文」是过滤器，**不进菜单**（04-§5.2 已把菜单那组删掉）。
            Self::TextCopyToRight | Self::TextCopyToLeft => Some(k::MENU_EDIT),
            // 「上下文」是过滤器，**不进菜单**（04-§5.2 已把菜单那组删掉）。
            Self::FilterContext => None,
            // 「忽略空白」进「视图」：它原来是「差异图」那一格（2026-11-11 差异图
            // 开关下线、缩略图常开），位置与"看什么"同组。**必须有菜单入口**：
            // 工具栏能被「视图 → 工具栏」整行藏起来，藏了以后这颗按钮就没了。
            Self::ToggleWsDiff => Some(k::MENU_VIEW),
            Self::TextReload | Self::TextSaveEdited => Some(k::MENU_FILE),
            // `Ctrl+S`（保存鼠标落点所在栏）只走快捷键与地址栏按钮，不再占菜单项。
            Self::TextSave => None,
            // 「跳转」**不进菜单**（搭档 2026-11-22）：行号地址框能直接跳了，
            // 同一个动作留两个入口只会让人猜"这两个是不是不一样"。
            // `Ctrl+G` 仍然有效——它把焦点送进地址框（那里才是唯一的跳转入口）。
            Self::TextGoto => None,
            // 「查找文本」不进主菜单：文本页的「搜索 → 查找文本…」由 `FindFile`
            // 按页换名承担（同一个 Ctrl+F）；`FindText` 只留给工具栏按钮与分派。
            Self::FindText => None,
            Self::TextUndo
            | Self::TextRedo
            | Self::TextCut
            | Self::TextCopy
            | Self::TextPaste
            | Self::TextDelete => Some(k::MENU_EDIT),
            Self::NextDifference
            | Self::PrevDifference
            | Self::FindFile
            | Self::FindNext
            | Self::FindPrev => Some(k::MENU_SEARCH),
            // 过滤器三连与交换**不进菜单**：04-§5.2 已把「视图过滤器」「交换左右面板」
            // 两条菜单项删掉了（同一个动作两处并存、其中一处点了没反应，比只有一处更糟）。
            // 它们的入口是工具栏的三个按钮 + 「差别▾」下拉、工具栏「交换」、地址栏 ⇄。
            // 「重命名」同样只出现在表格右键菜单里（原位改名，不是菜单动作）。
            Self::FilterAll
            | Self::FilterDifferences
            | Self::FilterSame
            | Self::FilterUnique
            | Self::FilterLeftOnly
            | Self::FilterRightOnly
            | Self::FilterDiffNonUnique
            | Self::FilterLeftNewer
            | Self::FilterRightNewer
            | Self::FilterLeftNewerOrOnly
            | Self::FilterRightNewerOrOnly
            | Self::SwapSides
            | Self::RenameItem
            // 「展开 / 折叠此文件夹」只在表格右键菜单里（04-§5.2.1）。
            | Self::ExpandThis
            | Self::CollapseThis => None,
            // 语言放进「工具」：它是配置项，和"看哪儿"无关。
            // 主题**不进菜单**——它就在选项窗「外观」页，菜单里再来一份就是两处入口。
            // 「工具」组只留两条（搭档 2026-11-05 定）：**语言**与**选项**。
            //
            // 原来这一组挂了六条，其中四条是"还没做"的占位（注册/注销右键菜单、
            // 两个默认设置）：菜单里挂着点了没反应的项，等于让用户失望一次。
            // 它们该去的地方是选项窗对应页，那里有说明、也有将来真正干活的那个按钮。
            Self::ToggleLanguage | Self::OpenOptions => Some(k::MENU_TOOL),
            Self::RegisterShellMenu
            | Self::UnregisterShellMenu
            | Self::OpenFolderDefaults
            | Self::OpenTextDefaults => None,
            Self::ToggleTheme => None,
            Self::About | Self::HelpDocs => Some(k::MENU_HELP),
            // 检查更新尚未实现：先不挂进任何菜单，等真正接上实现再挂回「帮助」组。
            Self::CheckUpdate => None,
            // 诊断命令不进用户菜单，也不占键位（`--diag-dispatch show_prompt` 可触发）。
            Self::ShowPrompt => None,
            // 算法选择只在**文件列表右键菜单**里（04-§5.2.1 头三项），不进主菜单与工具栏。
            Self::SelectNewer | Self::SelectUnique | Self::SelectAll => None,
            // 同步类两条同理：旧栈也只有右键入口。
            Self::CopyUniqueToOther | Self::CopyNewerToOther => None,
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

    /// 这条命令在**某一页**此刻是否生效（快捷键/菜单的作用域判定）。
    ///
    /// - 一站（应用级）：与页面无关，恒生效；
    /// - 二站（会话页级）：只看 `shown_on(page)`——文件夹页独有的条目命令
    ///   （`Ctrl+C/V/X` 等）在文本页**不生效**，不能抢文本页第三站的编辑键。
    pub const fn active_on(self, page: MenuPage) -> bool {
        matches!(self.station(), Station::App) || self.shown_on(page)
    }

    /// 这条命令在哪些页面会生效：bit0 = Home，bit1 = FolderCompare，bit2 = TextCompare。
    /// 应用级命令三页都置位（在任何页都会在第一站先被截获）。
    pub const fn active_page_mask(self) -> u8 {
        let mut m = 0u8;
        if self.active_on(MenuPage::Home) {
            m |= 1;
        }
        if self.active_on(MenuPage::FolderCompare) {
            m |= 2;
        }
        if self.active_on(MenuPage::TextCompare) {
            m |= 4;
        }
        m
    }

    /// 两条命令绑同一个键是否真会互相顶掉：
    /// - 应用级命令在任何页都先手，因此它和其它任何命令同键都冲突；
    /// - 两条会话页级命令只有**存在同一页面都生效**才冲突。
    /// 页面作用域不重叠的同键合法：例如文件夹页 `Ctrl+C` 与文本页 `Ctrl+C`
    /// 各自在自己的活动页登记，同一时刻只可能命中一个。
    pub const fn shares_page_with(self, other: Self) -> bool {
        (self.active_page_mask() & other.active_page_mask()) != 0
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
    /// - 「主页」只在比较页有意义（主页就是主页）；它属于「视图」组，
    ///   与工具栏那颗按钮同一条命令、同一个说法；
    /// - 会话树在比较页整块不显示，切它看不出任何变化，所以只给主页。
    ///   （文档的比较页「视图」里有这一项，那是旧栈"树与比较页同窗"的形态。）
    /// 这条命令属于**哪一站**。
    ///
    /// 管线（见 `A-文本比较-施工计划.md`「键盘：三站管线」）：
    /// 浮层 → 一站（应用级）→ 二站（活动会话页）→ 三站（活动元素）。
    ///
    /// **三站不进命令表**：元素级快捷键由元素自己的 `on_key_down` 接
    /// （编辑器已经是这么做的），命令表里只有前两站。
    pub const fn station(self) -> Station {
        if self.is_app_level() {
            Station::App
        } else {
            Station::SessionPage
        }
    }

    /// 与窗口/会话无关、整个软件唯一的动作。
    ///
    /// 判据：**换个页面它还在不在**。在 → 应用级；不在（或意义变了）→ 会话页级。
    const fn is_app_level(self) -> bool {
        matches!(
            self,
            Self::BackHome
                | Self::OpenOptions
                | Self::About
                | Self::QuitApp
                | Self::ToggleTheme
                | Self::ToggleLanguage
                | Self::ToggleToolbar
                | Self::ToggleLogPanel
                | Self::RegisterShellMenu
                | Self::CheckUpdate
                | Self::ShowPrompt
        )
    }

    /// 吃完之后要不要**继续往下传**（`做完继续传`）。
    ///
    /// **注册时声明，不在触发时现找**（2026-11-17 搭档定）。
    /// 现在还没有这类命令：将来"超大文件的全文查找"会是第一条——
    /// 二站扫全文并换窗口，然后把键继续传给三站去做窗口内高亮。
    pub const fn then_pass(self) -> bool {
        false
    }

    /// 这条命令是否需要**一个文件夹会话**才谈得上执行。
    ///
    /// 现在只用来兜住一件危险的事：条目级命令的键位是全局的（Ctrl+X / Ctrl+D），
    /// 文本会话里按下去会走同一条路，而 `clip_selected` / `delete_selected`
    /// 都作用在 `active_doc()` 上——也就是**正在比较的那两个文件**，
    /// 其中删除会写盘（2026-11-16 搭档点破）。
    ///
    /// ⚠ 这是**临时栅栏**，不是终态：终态是把这几条的键位从全局表里摘掉、
    /// 让表格/树自己接（与编辑器同构）。那时这个函数与调用处可以整段删掉。
    /// 记录在 `docs/CONVENTIONS.md`「临时栅栏」一节，别忘。
    pub const fn needs_folder_session(self) -> bool {
        matches!(
            self,
            Self::CutItems
                | Self::CopyItems
                | Self::PasteItems
                | Self::DeleteItems
                | Self::RenameItem
                | Self::UndoFileOp
        )
    }

    pub const fn shown_on(self, page: MenuPage) -> bool {
        match self {
            Self::SaveSession => matches!(page, MenuPage::FolderCompare),
            Self::SaveAsSession
            | Self::CloseSession
            | Self::CloseAllSessions
            | Self::BackHome => !matches!(page, MenuPage::Home),
            // 日志面板挂在**比较区**底部（`04` §5.2 视图菜单），主页没有比较区。
            Self::ToggleLogPanel | Self::ToggleToolbar => !matches!(page, MenuPage::Home),
            // 「会话树」**只给主页**（2026-11-06 改）：比较页根本不画树，
            // 那一项在那儿只能靠"改写成「主页」"来凑（旧口径），于是和
            // 视图组里的「主页」撞成两条同名项。回主页已有 [`Self::BackHome`]
            // 这一条（工具栏同一颗按钮），树开关就留在真能看见树的那个页面。
            Self::ToggleSessionTree => matches!(page, MenuPage::Home),
            // 文本页专属（与 `TextSave` 同档）：只在文本比较页出现。
            Self::TextGoto
            | Self::FindText
            | Self::TextCut
            | Self::TextCopy
            | Self::TextPaste
            | Self::TextDelete => matches!(page, MenuPage::TextCompare),
            // 文件夹页专属的三组：主页与文本页都没有它们（文本页自己那一组叫「文件」）。
            Self::CopyToRight
            | Self::CopyToLeft
            | Self::OverwriteToRight
            | Self::OverwriteToLeft
            | Self::CutItems
            | Self::CopyItems
            | Self::PasteItems
            | Self::DeleteItems
            // 同步类那两条只从右键进（旧栈也只有右键），但页面归属同属文件夹比较。
            | Self::CopyUniqueToOther
            | Self::CopyNewerToOther
            | Self::ExpandAll
            | Self::CollapseAll
            | Self::RefreshTree
            | Self::UndoFileOp => matches!(page, MenuPage::FolderCompare),
            // 查找三项**两页都要**（2026-11-11 搭档：文本页的「搜索」菜单原来是空的）：
            // 文件夹页查文件名，文本页查行内容，框是同一个位置、同一套键。
            Self::FindFile | Self::FindNext | Self::FindPrev => {
                matches!(page, MenuPage::FolderCompare | MenuPage::TextCompare)
            }
            // 差异导航两页都要（文本页的「上一个 / 下一个差异」是同一对命令）。
            Self::NextDifference | Self::PrevDifference => {
                matches!(page, MenuPage::FolderCompare | MenuPage::TextCompare)
            }
            // 文本页专属：加这一条之前它们是 `_ => true`，会同时出现在另两页菜单里。
            Self::FilterContext
            | Self::TextCopyToRight
            | Self::TextCopyToLeft
            | Self::ToggleWsDiff
            | Self::TextReload
            | Self::TextSave
            | Self::TextSaveEdited
            | Self::TextUndo
            | Self::TextRedo => matches!(page, MenuPage::TextCompare),
            // 「注销右键菜单」「默认设置」两条：**只给文件夹比较页**。
            //
            // ⚠ 定稿 §5.1 的主页菜单里也有这几项，但**主页不是这一档的作业面**：
            // 会话页的菜单已经收口并逐项校过，多出来的项等于把已定稿的样子改回去
            // （搭档 2026-11-04 当场指出来）。这一档只动文件夹比较页，
            // 主页与文本页的菜单**一个字都不动**；要加也是各自那一档的事。
            Self::UnregisterShellMenu
            | Self::OpenFolderDefaults
            | Self::OpenTextDefaults
            | Self::RenameItem => matches!(page, MenuPage::FolderCompare),
            _ => true,
        }
    }

    /// 这条命令在**工具栏**上有没有一个按钮。
    ///
    /// 为什么要单独一个谓词：工具栏与菜单是**两套入口、一份命令**。判据里那句
    /// 「既不进菜单、又没有快捷键 = 这条命令等于不存在」需要把工具栏算进来，
    /// 否则过滤器三连（只在工具栏）会被判成孤儿。
    pub const fn in_toolbar(self) -> bool {
        matches!(
            self,
            Self::BackHome
                | Self::FilterAll
                | Self::FilterDifferences
                | Self::FilterSame
                // 下拉里的 8 项也算工具栏入口（04-§6.2：入口 = 三个按钮 + 「差别▾」）
                | Self::FilterUnique
                | Self::FilterLeftOnly
                | Self::FilterRightOnly
                | Self::FilterDiffNonUnique
                | Self::FilterLeftNewer
                | Self::FilterRightNewer
                | Self::FilterLeftNewerOrOnly
                | Self::FilterRightNewerOrOnly
                | Self::CutItems
                | Self::CopyItems
                | Self::PasteItems
                | Self::CopyToRight
                | Self::CopyToLeft
                | Self::ExpandAll
                | Self::CollapseAll
                | Self::RefreshTree
                | Self::SwapSides
                | Self::OpenOptions
                // 文本页那 12 颗里属于命令表的这些（主页 / 四个过滤器 / 两个导航 /
                // 刷新 / 选项 已经在上面了）。
                | Self::FilterContext
                | Self::TextCopyToRight
                | Self::TextCopyToLeft
                | Self::ToggleWsDiff
                | Self::TextReload
                | Self::TextSave
                | Self::TextSaveEdited
                | Self::TextUndo
                | Self::TextRedo
                | Self::FindText
        )
    }

    /// 这条命令在**表格右键菜单**里有没有一项。
    ///
    /// 同一个理由的另一半：右键菜单是本项目最厚的一张菜单（04-§5.2.1），
    /// 里面的命令大半只在那一处出现。
    pub const fn in_context_menu(self) -> bool {
        matches!(
            self,
            Self::CopyToRight
                | Self::CopyToLeft
                | Self::CutItems
                | Self::CopyItems
                | Self::PasteItems
                | Self::DeleteItems
                | Self::RenameItem
                | Self::ExpandAll
                | Self::CollapseAll
                | Self::ExpandThis
                | Self::CollapseThis
                // 三条算法选择**只在右键菜单**（04-§5.2.1 头三项），
                // 所以 `in_context_menu` 是它们唯一的入口声明。
                | Self::SelectNewer
                | Self::SelectUnique
                | Self::SelectAll
                // 同步类两条：旧栈只有右键入口，没有键位。
                | Self::CopyUniqueToOther
                | Self::CopyNewerToOther
        )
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
        // show_prompt 也在里面：它是诊断命令，不给菜单也不占键位（`--diag-dispatch` 可调）。
        // save_as_session / close_all_sessions 是**故意不给键**的：前者新建一条记录、
        // 后者关掉所有标签，都不该顺手一个键就做掉。
        // toggle_log_panel 同理：日志面板是个偶尔看一眼的东西，占一个键不划算；
        // toggle_toolbar 也是（规划里那个 ctrl-shift-t 与"切主题"撞车，
        // 而它本来就是个"偶尔藏一下"的开关，不值得占一个专属键）。
        // 过滤器三连与「重命名」也一样：它们是**工具栏 / 右键菜单**上的东西，
        // 都占键位会把 F7/F3/F5 这些真要按的键挤掉。
        assert_eq!(
            menu_only,
            vec![
                "about",
                "back_home",
                "close_all_sessions",
                "collapse_this",
                // 同步类两条：只在右键菜单、不给键位（旧栈也没有）。
                "copy_newer_to_other",
                "copy_unique_to_other",
                "expand_this",
                "filter_all",
                "filter_context",
                "filter_diff_non_unique",
                "filter_differences",
                "filter_left_newer",
                "filter_left_newer_or_only",
                "filter_left_only",
                "filter_right_newer",
                "filter_right_newer_or_only",
                "filter_right_only",
                "filter_same",
                "filter_unique",
                "find_text",
                // 帮助手册：主菜单与关于页都有入口，不占键位。
                "help_docs",
                // 强制覆盖两条：只在主菜单「操作」里，不给键位（旧栈也没有）。
                "overwrite_to_left",
                "overwrite_to_right",
                "save_as_session",
                // 三条选择器：只在右键菜单、不给键位（旧栈也没有）。
                "select_all",
                "select_newer",
                "select_unique",
                "show_prompt",
                // 文本页剩下的无键位项：低频 / 开关类。
                // 「重新载入」「保存」「忽略空白」都是工具栏上的开关或低频补救动作，
                // 不该去挤 F7/F5 这些真要按的键；「查找文本」旧命令只留工具栏按钮。
                "text_reload",
                "text_save_edited",
                "toggle_log_panel",
                "toggle_toolbar",
                // 「忽略空白」同理：挂在工具栏与「视图」菜单上，不占键位——
                // 它是个"看一眼换个档"的开关，不该挤掉 F7/F5 这些真要按的键。
                "toggle_ws_diff",
            ]
        );
    }

    #[test]
    fn every_command_has_a_menu_slot_except_diagnostics() {
        // 用户能找到的入口只有三处：菜单、工具栏、右键菜单（外加快捷键）。
        // 一条命令**三处都没有、也没有键位**，就等于不存在——这种"写了但没人能用上"
        // 的功能最难发现。
        // 只查**已经能执行**的命令：`Planned` 的命令本来就还没入口，
        // 把它们算成"孤儿"等于逼着给没实现的命令挂菜单或键位。
        let orphans: Vec<&str> = CommandId::ALL
            .iter()
            .filter(|c| {
                c.state() == CommandState::Ready
                    && c.menu().is_none()
                    && c.default_binding().is_empty()
                    && !c.in_toolbar()
                    && !c.in_context_menu()
            })
            .map(|c| c.key())
            .collect();
        assert_eq!(orphans, vec!["show_prompt"], "只允许诊断命令不进菜单");
    }

    #[test]
    fn default_bindings_do_not_collide() {
        // 两个命令撞同一个键位，且会在同一页面都生效（或其中一条是应用级先手），
        // 用户按下去只会触发其中一个且没有提示——必须拦住。
        // 跨页面不重叠的同键合法（文件夹页 Ctrl+C 与文本页 Ctrl+C 各自在活动页生效）。
        // 没有快捷键的命令不参与比较（空串）。
        let mut bound: Vec<(CommandId, &str)> = Vec::new();
        for c in CommandId::ALL {
            let b = c.default_binding();
            if !b.is_empty() {
                bound.push((c, b));
            }
            for hidden in c.hidden_bindings() {
                bound.push((c, *hidden));
            }
        }
        for i in 0..bound.len() {
            for j in (i + 1)..bound.len() {
                if bound[i].1 == bound[j].1 {
                    assert!(
                        !bound[i].0.shares_page_with(bound[j].0),
                        "默认键位有冲突：{} 与 {} 都绑 {}（作用页重叠）",
                        bound[i].0.key(),
                        bound[j].0.key(),
                        bound[i].1
                    );
                }
            }
        }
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
        let mut bound: Vec<(CommandId, String)> = CommandId::ALL
            .iter()
            .filter(|c| !c.default_binding().is_empty())
            .map(|c| (*c, c.default_binding().to_string()))
            .collect();
        for c in CommandId::ALL {
            for hidden in c.hidden_bindings() {
                bound.push((c, (*hidden).to_string()));
            }
        }
        for i in 0..bound.len() {
            for j in (i + 1)..bound.len() {
                if bound[i].1 == bound[j].1 {
                    assert!(
                        !bound[i].0.shares_page_with(bound[j].0),
                        "默认键位冲突：{} 与 {} 都绑 {}",
                        bound[i].0.key(),
                        bound[j].0.key(),
                        bound[i].1
                    );
                }
            }
        }
    }

    #[test]
    fn directional_copy_follows_the_selection_side() {
        // 选中行在左 → 只有「复制到右侧」能用；反之则反。
        let left = CommandContext::selection(0);
        let right = CommandContext::selection(1);

        assert!(CommandId::CopyToRight.available_in(left));
        assert!(!CommandId::CopyToLeft.available_in(left));
        assert!(!CommandId::CopyToRight.available_in(right));
        assert!(CommandId::CopyToLeft.available_in(right));

        // 箭头指哪儿搬哪儿：方向不对不是"点了没反应"，是**根本不该能按**。
        // 强制覆盖是同一方向的更强版本，四项一起按这个规则走。
        for id in [
            CommandId::CopyToRight,
            CommandId::CopyToLeft,
            CommandId::OverwriteToRight,
            CommandId::OverwriteToLeft,
        ] {
            assert!(!id.available_in(CommandContext::none()), "{id:?} 没有选中项时不该可用");
        }
        // 强制覆盖与方向复制同步启停：选中在哪侧，就只开那一侧的两项。
        assert!(CommandId::OverwriteToRight.available_in(left));
        assert!(!CommandId::OverwriteToLeft.available_in(left));
        assert!(CommandId::OverwriteToLeft.available_in(right));
        assert!(!CommandId::OverwriteToRight.available_in(right));
    }

    #[test]
    fn to_other_side_copies_need_a_selection_but_no_direction() {
        // 「本侧 → 对侧」方向是推出来的：只要有选中就成立，两侧都行。
        for target in [0usize, 1] {
            let ctx = CommandContext::selection(target);
            assert!(CommandId::CopyUniqueToOther.available_in(ctx));
            assert!(CommandId::CopyNewerToOther.available_in(ctx));
        }
        assert!(!CommandId::CopyUniqueToOther.available_in(CommandContext::none()));
        assert!(!CommandId::CopyNewerToOther.available_in(CommandContext::none()));
    }

    #[test]
    fn find_name_wording_follows_the_page() {
        // 同一条命令、两页查的不是一种东西：文件夹页查文件名，文本页查文本内容。
        // 文案要是都叫「查找文件名…」，文本页那颗就是在指着另一件事。
        assert_eq!(
            CommandId::FindFile.name_key_on(MenuPage::TextCompare),
            crate::lang::keys::CMD_FIND_TEXT
        );
        assert_eq!(
            CommandId::FindFile.name_key_on(MenuPage::FolderCompare),
            "cmd.find_file"
        );
        // 其余命令不受页面影响。
        assert_eq!(
            CommandId::FindNext.name_key_on(MenuPage::TextCompare),
            CommandId::FindNext.name_key()
        );
    }

    #[test]
    fn availability_is_not_implementation_status() {
        // 两件事别合并：`Planned` 的命令在"现场"这一层是可用范围内——
        // 它照常可点、点了说清"还没做"；置灰会被当成坏了。
        let none = CommandContext::none();
        assert_eq!(CommandId::HelpDocs.state(), CommandState::Ready);
        assert_eq!(CommandId::CheckUpdate.state(), CommandState::Planned);
        assert!(CommandId::CheckUpdate.available_in(none));
        assert!(CommandId::HelpDocs.available_in(none));
        // 与选中无关的命令也不受现场影响。
        assert!(CommandId::RefreshTree.available_in(none));
        assert!(CommandId::FilterDifferences.available_in(none));
    }
}
