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
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CommandId {
    ToggleTheme,
    ToggleLanguage,
    /// 打开一个提示框。
    ///
    /// M1 加它的目的不是"要个对话框"，而是**给提示基座一条可调用的最小路径**：
    /// 没有入口就只能靠单测证明数据结构存在，证明不了"界面能把它画出来"。
    ShowPrompt,
    /// 打开选项面板。
    ///
    /// 它是"选项界面"的唯一入口——不做成工具栏按钮，因为规划里主页没有工具栏
    /// （`06-界面与交互` §一），而选项属于"不常用但必须有"的那一类。
    OpenOptions,
}

impl CommandId {
    /// 全部命令，按声明顺序。菜单与 dump 都遍历它。
    pub const ALL: [CommandId; 4] = [
        Self::ToggleTheme,
        Self::ToggleLanguage,
        Self::ShowPrompt,
        Self::OpenOptions,
    ];

    /// 稳定键名。配置的 `[keymap]` 用这个做键。
    pub const fn key(self) -> &'static str {
        match self {
            Self::ToggleTheme => "toggle_theme",
            Self::ToggleLanguage => "toggle_language",
            Self::ShowPrompt => "show_prompt",
            Self::OpenOptions => "open_options",
        }
    }

    /// 显示名走键表，这里只给键名——文案不在这儿拼。
    pub const fn name_key(self) -> &'static str {
        match self {
            Self::ToggleTheme => "cmd.toggle_theme",
            Self::ToggleLanguage => "cmd.toggle_language",
            Self::ShowPrompt => "cmd.show_prompt",
            Self::OpenOptions => "cmd.open_options",
        }
    }

    /// 内置默认键位。用户配置里有同名项时被覆盖。
    ///
    /// 格式是 gpui 认识的 `ctrl-shift-t`（短横线连接）。配置文件里也接受 `ctrl+shift+t`，
    /// 加载时统一归一化——用户手写加号更自然，而底层要短横线。
    pub const fn default_binding(self) -> &'static str {
        match self {
            Self::ToggleTheme => "ctrl-shift-t",
            Self::ToggleLanguage => "ctrl-shift-l",
            Self::ShowPrompt => "ctrl-shift-p",
            // `ctrl-comma`：与常见编辑器/浏览器一致，用户不用学。
            Self::OpenOptions => "ctrl-comma",
        }
    }

    /// 反查：配置里的键名 → 命令。未知返回 `None`（拼错了要能发现）。
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.key() == key)
    }

    /// 菜单归属：这条命令出现在哪个菜单下。`None` = 不进菜单（只有快捷键）。
    ///
    /// **菜单不手写**：渲染时按本函数分组，加一条命令就自动多一项
    /// （见 `docs/CONVENTIONS.md` · 界面由表长出来）。组标题用语言键，顺序由 [`MENU_ORDER`] 决定。
    pub const fn menu(self) -> Option<&'static str> {
        match self {
            Self::ToggleTheme | Self::ToggleLanguage => Some(crate::lang::keys::MENU_VIEW),
            Self::ShowPrompt | Self::OpenOptions => Some(crate::lang::keys::MENU_TOOL),
        }
    }

    /// 这条命令在哪个作用域下生效。
    ///
    /// 现在两条都是全局。将来文件夹页的"复制"和文本页的"复制"
    /// 会是**两条不同的命令**、各自声明自己的作用域——
    /// 而不是一条命令里 if/else 判断"现在该复制什么"（那是 A-1 的语义开关）。
    pub const fn scope(self) -> Scope {
        match self {
            Self::ToggleTheme
            | Self::ToggleLanguage
            | Self::ShowPrompt
            | Self::OpenOptions => SCOPE_ROOT,
        }
    }
}

/// 菜单组的显示顺序。**没有列出的组不显示**——所以"给一条命令挂上菜单归属、
/// 再来这里加一行"，就是新增一个菜单的全部工作。
///
/// M1 只有查看 / 工具两组：会话与帮助暂时没有命令可挂，
/// 空菜单点开什么都没有，比没有这个菜单更让人困惑。
/// 等 M2 有会话操作、M6 有关于页时，加命令 + 加一行即可。
pub const MENU_ORDER: &[&str] = &[
    crate::lang::keys::MENU_VIEW,
    crate::lang::keys::MENU_TOOL,
];

/// 键位字符串的问题。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingError {
    Empty,
    /// 出现了不认识的字符（只允许小写字母、数字、短横线）
    IllegalChar { ch: char },
    /// 段数太多（修饰键 + 主键，最多 4 段）
    TooManyParts { parts: usize },
    /// 有空段（连续两个短横线，或首尾有短横线）
    EmptyPart,
    /// 最后一段是修饰键，没有主键
    ModifierOnly,
    /// 修饰键后面又出现了主键（`a-b` 这种）
    NonModifierBeforeLast { segment: String },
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
        self.sessions
            .get(&session)
            .and_then(|s| s.last().copied())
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
        assert_eq!(CommandId::from_key("toggle_theme"), Some(CommandId::ToggleTheme));
        assert_eq!(CommandId::from_key("nope"), None);
    }

    #[test]
    fn default_bindings_are_valid() {
        for c in CommandId::ALL {
            assert!(
                validate_binding(c.default_binding()).is_ok(),
                "{} 的默认键位不合法：{}",
                c.key(),
                c.default_binding()
            );
        }
    }

    #[test]
    fn default_bindings_do_not_collide() {
        // 两个命令撞同一个键位，用户按下去只会触发其中一个，而且没有提示。
        let set: HashSet<&str> = CommandId::ALL.iter().map(|c| c.default_binding()).collect();
        assert_eq!(set.len(), CommandId::ALL.len(), "默认键位有冲突");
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
        assert!(
            a.allows_scope(s2, "text"),
            "会话 1 的注销不该影响会话 2"
        );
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
            .map(|c| (c.scope(), c.default_binding().to_string()))
            .collect();
        assert!(conflicts(&entries).is_empty());
    }
}
