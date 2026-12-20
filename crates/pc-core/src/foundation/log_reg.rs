//! 日志登记与筛选。
//!
//! ## 这一层解决什么
//!
//! 如果让调用方决定"这条值不值得记"，只会走向两个极端：
//!
//! - 到处写 `if 重要 { log(...) }`——判断散落在十个模块里，改策略要改十处，
//!   而且每处判断都得先知道"日志量会不会爆"，那是日志模块该操心的事；
//! - 或者什么都记——鼠标移动、逐帧重绘也进日志，一天几百 MB，
//!   `grep` 一条真正的错误要翻过十万行噪音。
//!
//! 所以规矩是：**发送方只描述发生了什么，记不记由这里决定。**
//!
//! 发送方给出四件事：来源（模块 + 控件）、操作者、级别、类别与附注。
//! 登记表说"这个来源、这个级别以上要记"。**没登记 = 不记**（白名单）——
//! 这样"顺手加一条日志"不会变成"顺手制造噪音"，必须显式来登记。
//!
//! 与命令作用域（`command::ScopeRegistry`）同一个模型：**push**，不是 pull。
//! 模块自己来登记，日志模块不需要知道"有哪些模块"，加一个模块不用改这里。
//!
//! ## 对话边界（见 `docs/CONVENTIONS.md` · Shell 边界）
//!
//! 主界面（Shell）是路由器：它把"发生了什么"转达出去，**不做取舍**。
//! 取舍在这里，因为只有日志模块知道当前策略、当前量级、当前磁盘状况。

use crate::error::Level;

/// 日志来源：**模块 + 控件**两级。
///
/// 两级是必要的。光看模块名分不出"拖放"和"鼠标移动"——它们在同一个模块里，
/// 价值却差着几个数量级；只看控件名又分不清两个模块里都叫 `click` 的控件。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub struct LogSource {
    /// 模块标识，如 `shell` / `folder` / `text`。与命令作用域同一套命名。
    pub module: &'static str,
    /// 控件或动作标识，如 `drop` / `prompt` / `mouse`。
    pub control: &'static str,
}

impl LogSource {
    pub const fn new(module: &'static str, control: &'static str) -> Self {
        Self { module, control }
    }

    /// `shell.drop`。进 dump 与排障输出。
    pub fn key(&self) -> String {
        format!("{}.{}", self.module, self.control)
    }
}

/// 配置里的来源键是否合法：恰好一段模块名 + 一段控件名。
///
/// 单独抽成函数是为了让**配置校验**与**运行时构造**用同一条判据。
/// 两边各写一份的话，配置放行了、运行时认不出，表现是
/// "我明明在配置里打开了这个日志，却一条都没有"——这类静默不一致最难查。
pub fn is_valid_source_key(key: &str) -> bool {
    match key.split_once('.') {
        Some((module, control)) => {
            !module.is_empty() && !control.is_empty() && !control.contains('.')
        }
        None => false,
    }
}

/// 配置里允许写的级别串（含 `off`）。
pub fn is_known_level(s: &str) -> bool {
    matches!(s, "debug" | "info" | "warn" | "error" | "off")
}

/// 级别串 → 门槛。`off` 与未知值都返回 `None`（= 不记）。
pub fn level_from_key(s: &str) -> Option<Level> {
    match s {
        "debug" => Some(Level::Debug),
        "info" => Some(Level::Info),
        "warn" => Some(Level::Warn),
        "error" => Some(Level::Error),
        _ => None,
    }
}

/// 门槛 → 级别串（写配置与 dump 用）。`display` 的逆运算。
pub fn level_key(level: Level) -> &'static str {
    match level {
        Level::Debug => "debug",
        Level::Info => "info",
        Level::Warn => "warn",
        Level::Error => "error",
    }
}

/// 谁发起的这件事。
///
/// 分开记的理由：用户操作是"要能复述给用户听"的事实（他拖了哪个文件、点了哪个按钮），
/// 系统回调与程序自检则属于"我们自己关心"的。混在一起后，
/// 用户报问题时那份日志里一半是我们自己的心跳。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Actor {
    /// 用户直接操作。
    User,
    /// 平台/框架回调（拖放投放、窗口事件）。
    System,
    /// 程序自身（启动、保存、恢复现场）。
    Program,
}

impl Actor {
    pub const fn key(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::System => "system",
            Self::Program => "program",
        }
    }
}

/// 一条待记录的日志事件。
///
/// **时间不在里面**：时间由写入方在真正落笔那一刻取。
/// 采集时取时间会让"排队等待写入"的条目时间失真，而日志的时间戳
/// 唯一的价值就是"相对真实发生的时刻"。
#[derive(Clone, Debug)]
pub struct LogEvent {
    pub source: LogSource,
    pub actor: Actor,
    pub level: Level,
    /// 事件类别，如 `files-dropped` / `prompt-resolved`。
    ///
    /// 与 `source.control` 的区别：控件是"谁发的"，类别是"发了什么"——
    /// 同一个控件会发多种事件，筛选与统计要能分开看。
    pub kind: &'static str,
    /// 附注：数字、文件名、路径、错误详情。
    ///
    /// ⚠ 不写用户可见的整句（见 `docs/CONVENTIONS.md` · 文案）——这里是机器与开发者看的行。
    pub detail: String,
}

impl LogEvent {
    pub fn new(source: LogSource, actor: Actor, level: Level, kind: &'static str) -> Self {
        Self {
            source,
            actor,
            level,
            kind,
            detail: String::new(),
        }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }

    /// 正文：`module.control actor=user kind=drop count=1`。
    ///
    /// **不含级别、不含时间**：级别由写入方（`DiagEvent`）统一加一份，
    /// 时间由 `AppLog` 在落笔那一刻取。两边都加就会出现
    /// `[INFO ] [INFO ] ...` 这种双份级别（实测撞过一次）。
    pub fn body(&self) -> String {
        let mut s = format!(
            "{}.{} actor={} kind={}",
            self.source.module,
            self.source.control,
            self.actor.key(),
            self.kind
        );
        if !self.detail.is_empty() {
            s.push(' ');
            s.push_str(&self.detail);
        }
        s
    }

    /// 一行文本：`[LEVEL] module.control actor=user kind=drop count=1`。
    ///
    /// 给"不进日志文件、只放进内存轨迹"的场景用（dump 里的 `events`）。
    /// 写进日志文件时用 [`LogEvent::body`]，让 `DiagEvent` 负责加级别。
    pub fn to_line(&self) -> String {
        format!("[{}] {}", self.level.tag(), self.body())
    }
}

/// 一次"发送"的结局。
///
/// `Filtered` **不是异常**：它表示日志策略认为这条不该记。
/// 调用方不该为此做任何事，更不该显示给用户——把它当错误处理，
/// 等于把"这条不值得记"变成一条新的噪音。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EmitOutcome {
    /// 被登记表筛掉，未写入。
    Filtered,
    /// 已写入主日志。
    Recorded,
    /// 已写入，但主文件被占用、改写了备用文件（含路径）。
    Degraded(String),
    /// 连备用文件都写不进去（含技术详情）。
    Failed(String),
}

/// 登记表的只读视图，供 dump 与排障。
///
/// 键是 `String` 而不是两段 `&'static str`：登记表要能装下**用户配置**里
/// 写进来的来源名，那些不是编译期常量。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegistrationView {
    pub key: String,
    pub min_level: Level,
}

/// 发送与筛选的计数。用来回答"日志为什么这么少/这么多"。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LogCounters {
    pub recorded: u64,
    pub filtered: u64,
}

/// 日志出口。
///
/// ui 只认这个 trait：它不知道日志写在哪、怎么筛选、文件被占用时怎么办。
/// 实现放在平台层（`pc_platform::LogSink`），装配放装配层。
pub trait LogPort {
    fn emit(&self, ev: &LogEvent) -> EmitOutcome;
    /// 当前登记表。
    fn registrations(&self) -> Vec<RegistrationView>;
    /// 累计计数。
    fn counters(&self) -> LogCounters;
}

/// 登记表：来源 → 该来源的最低记录级别。
///
/// 用 `BTreeMap` 而不是 `HashMap`：条目只有几十个，有序输出让 dump 稳定可比，
/// 也就不会有"两次 dump 顺序不同"这种假差异。
#[derive(Debug, Default, Clone)]
pub struct LogRegistry {
    entries: std::collections::BTreeMap<String, Level>,
}

impl LogRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// 登记一个来源。`min_level` 以下的级别不记。
    ///
    /// 重复登记**以后者为准**：便于测试里临时抬门槛，也便于装配层覆写模块的默认值。
    pub fn register(&mut self, source: LogSource, min_level: Level) {
        self.entries.insert(source.key(), min_level);
    }

    /// 按 `模块.控件` 登记。装配层从配置读出来的就是这种键。
    pub fn register_key(&mut self, key: impl Into<String>, min_level: Level) {
        self.entries.insert(key.into(), min_level);
    }

    /// 注销。返回是否真的存在。
    pub fn unregister(&mut self, source: LogSource) -> bool {
        self.entries.remove(&source.key()).is_some()
    }

    pub fn min_level(&self, source: LogSource) -> Option<Level> {
        self.entries.get(&source.key()).copied()
    }

    /// 核心判定：该不该写。
    ///
    /// **没登记就是false**。这一条是白名单的全部意义——
    /// 新加的事件默认静默，想让它进日志必须显式登记，
    /// 而登记那一刻人一定会想一次"这会不会太多"。
    pub fn allows(&self, ev: &LogEvent) -> bool {
        match self.entries.get(&ev.source.key()) {
            Some(min) => ev.level >= *min,
            None => false,
        }
    }

    pub fn entries(&self) -> Vec<RegistrationView> {
        self.entries
            .iter()
            .map(|(key, min)| RegistrationView {
                key: key.clone(),
                min_level: *min,
            })
            .collect()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DROP: LogSource = LogSource::new("shell", "drop");
    const MOUSE: LogSource = LogSource::new("shell", "mouse");

    fn ev(source: LogSource, level: Level) -> LogEvent {
        LogEvent::new(source, Actor::User, level, "test")
    }

    #[test]
    fn unregistered_source_is_silent() {
        let reg = LogRegistry::new();
        // 白名单：没登记的事件一条都不记，哪怕它是 Error。
        assert!(!reg.allows(&ev(DROP, Level::Error)));
    }

    #[test]
    fn registered_source_records_from_its_threshold() {
        let mut reg = LogRegistry::new();
        reg.register(DROP, Level::Info);
        assert!(!reg.allows(&ev(DROP, Level::Debug)));
        assert!(reg.allows(&ev(DROP, Level::Info)));
        assert!(reg.allows(&ev(DROP, Level::Error)));
    }

    #[test]
    fn mouse_noise_is_filtered_while_drop_is_kept() {
        // 这条是这一层存在的理由：同一个模块里，一个控件要记、一个不要。
        let mut reg = LogRegistry::new();
        reg.register(DROP, Level::Info);
        assert!(reg.allows(&ev(DROP, Level::Info)));
        assert!(!reg.allows(&ev(MOUSE, Level::Info)));
    }

    #[test]
    fn re_register_overrides_the_threshold() {
        let mut reg = LogRegistry::new();
        reg.register(DROP, Level::Info);
        reg.register(DROP, Level::Debug);
        assert!(reg.allows(&ev(DROP, Level::Debug)));
        assert_eq!(reg.len(), 1, "重复登记不该多出一条");
    }

    #[test]
    fn unregister_stops_recording() {
        let mut reg = LogRegistry::new();
        reg.register(DROP, Level::Info);
        assert!(reg.unregister(DROP));
        assert!(!reg.allows(&ev(DROP, Level::Error)));
        assert!(!reg.unregister(DROP), "重复注销应返回 false");
    }

    #[test]
    fn level_appears_exactly_once_when_writing() {
        // 这条是撞出来的：`LogEvent::to_line` 与 `DiagEvent::to_line` 各加一次级别，
        // 日志行变成 `[INFO ] [INFO ] shell.drop ...`。
        let ev = LogEvent::new(DROP, Actor::User, Level::Info, "x");
        assert!(
            !ev.body().contains("[INFO"),
            "正文不该带级别: {}",
            ev.body()
        );
        assert_eq!(
            ev.to_line().matches("[INFO ]").count(),
            1,
            "{}",
            ev.to_line()
        );
    }

    #[test]
    fn line_carries_all_four_facts() {
        let ev = LogEvent::new(DROP, Actor::System, Level::Info, "files-dropped")
            .with_detail("count=2 sample=a.txt");
        let line = ev.to_line();
        assert!(line.contains("[INFO ]"), "缺级别: {line}");
        assert!(line.contains("shell.drop"), "缺来源: {line}");
        assert!(line.contains("actor=system"), "缺操作者: {line}");
        assert!(line.contains("kind=files-dropped"), "缺类别: {line}");
        assert!(line.contains("sample=a.txt"), "缺附注: {line}");
        assert!(!line.contains('\n'), "必须一行一条");
    }

    #[test]
    fn line_without_detail_has_no_trailing_space() {
        let line = LogEvent::new(DROP, Actor::User, Level::Info, "x").to_line();
        assert!(!line.ends_with(' '), "行尾不该留空格: {line:?}");
    }

    #[test]
    fn config_keys_are_validated_by_the_same_rule_as_runtime() {
        assert!(is_valid_source_key("shell.drop"));
        assert!(is_valid_source_key("folder.copy"));
        // 缺点、多段、空段、空串都不合法。
        assert!(!is_valid_source_key("shell"));
        assert!(!is_valid_source_key("shell."));
        assert!(!is_valid_source_key(".drop"));
        assert!(!is_valid_source_key("shell.drop.deep"));
        assert!(!is_valid_source_key(""));
    }

    #[test]
    fn level_keys_round_trip_and_off_means_silent() {
        for lv in [Level::Debug, Level::Info, Level::Warn, Level::Error] {
            assert_eq!(level_from_key(level_key(lv)), Some(lv));
        }
        assert_eq!(level_from_key("off"), None, "off 应当等于不登记");
        assert_eq!(level_from_key("verbose"), None);
        assert!(is_known_level("off"));
        assert!(!is_known_level("silent"));
    }

    /// 配置里写 `off` 的来源，等价于"这个来源不记"。
    #[test]
    fn off_removes_the_source_from_recording() {
        let mut reg = LogRegistry::new();
        if let Some(lv) = level_from_key("off") {
            reg.register(DROP, lv);
        }
        assert!(
            !reg.allows(&ev(DROP, Level::Error)),
            "off 不该让人以为打开了"
        );
    }

    #[test]
    fn entries_come_out_sorted() {
        let mut reg = LogRegistry::new();
        reg.register(MOUSE, Level::Info);
        reg.register(DROP, Level::Info);
        let keys: Vec<String> = reg.entries().iter().map(|r| r.key.clone()).collect();
        assert_eq!(keys, vec!["shell.drop", "shell.mouse"]);
    }
}
