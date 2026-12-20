//! 错误码与诊断事件。
//!
//! 判据（见 `docs/CONVENTIONS.md` · 错误码）：**core 返回错误码 + 参数，句子由 ui 渲染。**
//!
//! 这不只是为了翻译。旧栈实测的两个后果说明了它真正在解决什么：
//! 拒绝原因是内部枚举（`erNotText` / `erMissing`），界面各自拼句子，
//! 于是引擎报告要求的 `PC-E0xx` 落地 **0 处** —— 用户报"打不开"，查不到是哪一步拒的。
//! 错误码是**文案层与诊断层的共同基础**，定一次两处受益。

use std::fmt;

/// 日志与诊断的严重级。
///
/// 只有四级：多一级就没人分得清该用哪个，结果全是 `Info`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    /// 定宽标签，让日志文件按行对齐、grep 得到。
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Debug => "DEBUG",
            Self::Info => "INFO ",
            Self::Warn => "WARN ",
            Self::Error => "ERROR",
        }
    }
}

/// 错误码。
///
/// 编号段（后续按段扩，**已发布的号不重编**，否则日志里的历史记录会指错东西）：
///
/// | 段 | 范围 |
/// |---|---|
/// | `PC-E0xx` | 配置与落盘 |
/// | `PC-E1xx` | 语言包与文案 |
/// | `PC-E2xx` | 文件系统（读写/复制/装配，见各错误类型的 `AppError::code`） |
///
/// ⚠ 变体里的字段是**机器可读的参数**，不是给人看的句子。
/// `ConfigParse { path }` 只记住哪个文件坏了，怎么向用户描述由 ui 决定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErrCode {
    /// 配置文件解析失败。原文件已改名 `*.corrupt-<时间戳>` 留档。
    ConfigParse { path: String },
    /// 配置文件写入失败。
    ConfigWrite { path: String },
    /// 状态文件损坏（已备份后重建）。
    StateCorrupt { path: String },
    /// 状态项超出允许范围，已修正（如窗口跑到屏幕外、列宽超界）。
    StateOutOfRange { key: String },
    /// 状态文件写入失败。
    StateWrite { path: String },
    /// 配置项超出允许范围，已夹回合法值。
    ConfigOutOfRange { key: String },
    /// 语言包缺失，退回内置键表。
    LangMissing { tag: String },
    /// 路径无法访问。
    PathUnreadable { path: String },
}

impl ErrCode {
    /// 稳定编号。写进日志与 `--dump-state`，**不许随重构改**。
    pub const fn code(&self) -> &'static str {
        match self {
            Self::ConfigParse { .. } => "PC-E001",
            Self::ConfigWrite { .. } => "PC-E002",
            Self::StateCorrupt { .. } => "PC-E003",
            Self::StateOutOfRange { .. } => "PC-E005",
            Self::StateWrite { .. } => "PC-E006",
            Self::ConfigOutOfRange { .. } => "PC-E004",
            Self::LangMissing { .. } => "PC-E101",
            Self::PathUnreadable { .. } => "PC-E201",
        }
    }

    /// 文案键。ui 拿它去键表取句子；键缺失时退回显示编号本身。
    ///
    /// 放在这里而不是 ui 里，是为了"加一个错误码只改一处 + 键表加一条"，
    /// 而不是在 ui 里再维护一张平行的 match 表（两张表必然漂）。
    pub const fn message_key(&self) -> &'static str {
        match self {
            Self::ConfigParse { .. } => "err.config_parse",
            Self::ConfigWrite { .. } => "err.config_write",
            Self::StateCorrupt { .. } => "err.state_corrupt",
            Self::StateOutOfRange { .. } => "err.state_out_of_range",
            Self::StateWrite { .. } => "err.state_write",
            Self::ConfigOutOfRange { .. } => "err.config_out_of_range",
            Self::LangMissing { .. } => "err.lang_missing",
            Self::PathUnreadable { .. } => "err.path_unreadable",
        }
    }

    /// 参数对，供日志与键表填充 `{path}` 这类占位符。
    ///
    /// 返回借用而非 String 的 Vec，因为这个函数在错误路径上会被频繁调用，
    /// 而错误路径最不该再分配堆。
    pub fn args(&self) -> Vec<(&'static str, &str)> {
        match self {
            Self::ConfigParse { path }
            | Self::ConfigWrite { path }
            | Self::StateCorrupt { path }
            | Self::StateWrite { path }
            | Self::PathUnreadable { path } => vec![("path", path.as_str())],
            Self::LangMissing { tag } => vec![("tag", tag.as_str())],
            Self::ConfigOutOfRange { key } | Self::StateOutOfRange { key } => {
                vec![("key", key.as_str())]
            }
        }
    }
}

impl fmt::Display for ErrCode {
    /// 只给开发看：编号 + 参数。**这不是给用户看的句子**，
    /// 用户文案由 ui 走 `message_key()` 渲染。
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.code())?;
        for (k, v) in self.args() {
            write!(f, " {k}={v}")?;
        }
        Ok(())
    }
}

/// 一条诊断事件。
///
/// `detail` 只放**技术细节**（英文、路径、errno 之类），不放用户可见文案——
/// 否则 G-6（下层不得含中文字符串）会被破，文案层也就白建了。
#[derive(Debug, Clone)]
pub struct DiagEvent {
    pub level: Level,
    pub code: Option<ErrCode>,
    pub detail: String,
}

impl DiagEvent {
    pub fn new(level: Level, detail: impl Into<String>) -> Self {
        Self {
            level,
            code: None,
            detail: detail.into(),
        }
    }

    pub fn with_code(mut self, code: ErrCode) -> Self {
        self.code = Some(code);
        self
    }

    /// 渲染成一行日志：`[LEVEL] PC-Exxx k=v detail`。
    ///
    /// **一行一条，不折行**：日志是按行 grep 的，折行会把检索打散。
    /// 这不是洁癖——TOML 解析错误天然是多行的，实测第一次就撞上：
    /// 错误码在首行、说明在后面三行，`grep PC-E001` 只捞到半截。
    pub fn to_line(&self) -> String {
        let mut s = format!("[{}]", self.level.tag());
        if let Some(code) = &self.code {
            s.push(' ');
            s.push_str(&code.to_string());
        }
        if !self.detail.is_empty() {
            s.push(' ');
            let flat = self.detail.replace('\r', "").replace('\n', " | ");
            s.push_str(&flat);
        }
        s
    }
}

/// 底层 IO 失败的稳定分类（F2-8）。
///
/// 只看"能不能按类别分流/翻文案"，不看 OS 原话：`detail` 是给日志与兜底参数用的
/// 技术细节（英文/系统原话），分类才是判据与迁移能依赖的东西。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoKind {
    /// 路径/文件不存在。
    NotFound,
    /// 没权限 / 被占用。
    PermissionDenied,
    /// 目标已存在。
    AlreadyExists,
    /// 参数不合法（含调用方传错侧号这类程序错误）。
    InvalidInput,
    /// 磁盘空间不足。
    StorageFull,
    /// 其它（含平台注入的测试失败）。
    Other,
}

impl IoKind {
    /// 从 `std::io::ErrorKind` 归类；认不出的归 `Other`。
    pub fn from_io_kind(k: std::io::ErrorKind) -> Self {
        match k {
            std::io::ErrorKind::NotFound => Self::NotFound,
            std::io::ErrorKind::PermissionDenied => Self::PermissionDenied,
            std::io::ErrorKind::AlreadyExists => Self::AlreadyExists,
            std::io::ErrorKind::InvalidInput => Self::InvalidInput,
            std::io::ErrorKind::StorageFull => Self::StorageFull,
            _ => Self::Other,
        }
    }

    /// 稳定英文键（`PC_TRACE` 与日志用，不随语言变）。
    pub const fn key(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::PermissionDenied => "permission_denied",
            Self::AlreadyExists => "already_exists",
            Self::InvalidInput => "invalid_input",
            Self::StorageFull => "storage_full",
            Self::Other => "other",
        }
    }
}

/// 一次 IO 失败的结构化原因（替代裸 `String`，F2-8）。
///
/// **不是给用户看的句子**：`kind` 是稳定分类，`detail` 是 OS/平台报上来的技术细节
/// （只进日志与兜底参数）。它是 `std::error::Error`，所以外层错误可以用
/// [`std::error::Error::source`] 指到它。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IoCause {
    pub kind: IoKind,
    pub detail: String,
    /// OS 原生错误码（拿得到才有）。
    pub raw_os: Option<i32>,
}

impl IoCause {
    /// 由 `std::io::Error` 构造（区分稳定分类 + 保留原话与错误码）。
    pub fn new(e: &std::io::Error) -> Self {
        Self {
            kind: IoKind::from_io_kind(e.kind()),
            detail: e.to_string(),
            raw_os: e.raw_os_error(),
        }
    }

    /// 其它来源（平台层包装的上游错误串、程序性错误）：归 `Other`。
    pub fn other(detail: impl Into<String>) -> Self {
        Self {
            kind: IoKind::Other,
            detail: detail.into(),
            raw_os: None,
        }
    }

    /// 调用方/程序性错误（侧号越界、门面还没登记等）：归 `InvalidInput`。
    pub fn invalid(detail: impl Into<String>) -> Self {
        Self {
            kind: IoKind::InvalidInput,
            detail: detail.into(),
            raw_os: None,
        }
    }

    /// 显式指定分类（测试注入、已知分类的场景）。
    pub fn with_kind(kind: IoKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
            raw_os: None,
        }
    }

    /// 给日志/兜底参数的一行：`kind detail`（不含翻译）。
    pub fn technical(&self) -> String {
        if self.detail.is_empty() {
            self.kind.key().to_string()
        } else {
            format!("{}: {}", self.kind.key(), self.detail)
        }
    }
}

impl fmt::Display for IoCause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.detail.is_empty() {
            f.write_str(self.kind.key())
        } else {
            f.write_str(&self.detail)
        }
    }
}

impl std::error::Error for IoCause {}

/// **统一错误接口（F2-8）**：每个错误都给得出三件事——
///
/// - [`code()`](AppError::code)：稳定编号（`PC-Exxx`），写日志/判据，不随重构改；
/// - [`message_key()`](AppError::message_key) + [`args()`](AppError::args)：文案键与位置参数，
///   界面只认它（经 [`msg()`](AppError::msg) → `I18n::m` 成句）；
/// - 底层原因走 `std::error::Error::source`（IO 错误指到 [`IoCause`]）。
///
/// 为什么不再用 `Io(String)`：裸串既没有稳定分类，又被界面当句子直接拼进日志，
/// 想按原因分流或换文案时只能去抠字。现在字符串只在 `IoCause::detail` 里当技术细节。
pub trait AppError: std::error::Error {
    /// 稳定编号（`PC-Exxx`），**不许随重构改**。
    fn code(&self) -> &'static str;

    /// 文案键（语言包里的 `err.*`）；界面只认它。
    fn message_key(&self) -> &'static str;

    /// 位置参数，按 `{0}` `{1}` 顺序填；默认无参数。
    fn args(&self) -> Vec<String> {
        Vec::new()
    }

    /// 转成一句待渲染的话（键 + 参数）。
    fn msg(&self) -> crate::Msg {
        crate::Msg::of(self.message_key(), self.args())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn io_kind_maps_and_keys_are_stable() {
        let e = std::io::Error::new(std::io::ErrorKind::NotFound, "no such file");
        let c = IoCause::new(&e);
        assert_eq!(c.kind, IoKind::NotFound);
        assert_eq!(c.kind.key(), "not_found");
        assert_eq!(
            IoKind::from_io_kind(std::io::ErrorKind::PermissionDenied),
            IoKind::PermissionDenied
        );
        assert_eq!(IoKind::from_io_kind(std::io::ErrorKind::TimedOut), IoKind::Other);
        assert!(c.detail.contains("no such file"));
    }

    #[test]
    fn io_cause_constructors_set_kind_and_technical_line() {
        let c = IoCause::other("open failed: x");
        assert_eq!(c.kind, IoKind::Other);
        assert_eq!(c.technical(), "other: open failed: x");
        let c = IoCause::invalid("bad side 2");
        assert_eq!(c.kind, IoKind::InvalidInput);
        assert_eq!(c.technical(), "invalid_input: bad side 2");
    }

    #[test]
    fn code_is_stable_and_prefixed() {
        let e = ErrCode::ConfigParse {
            path: "config.toml".into(),
        };
        assert_eq!(e.code(), "PC-E001");
        assert!(e.code().starts_with("PC-E"));
    }

    #[test]
    fn display_carries_code_and_args_but_no_sentence() {
        let e = ErrCode::LangMissing {
            tag: "en-US".into(),
        };
        assert_eq!(e.to_string(), "PC-E101 tag=en-US");
    }

    #[test]
    fn message_key_matches_variant() {
        assert_eq!(
            ErrCode::StateCorrupt { path: "x".into() }.message_key(),
            "err.state_corrupt"
        );
    }

    #[test]
    fn diag_line_is_single_line() {
        let ev = DiagEvent::new(Level::Error, "open failed errno=2").with_code(
            ErrCode::PathUnreadable {
                path: "D:/x".into(),
            },
        );
        let line = ev.to_line();
        assert_eq!(line, "[ERROR] PC-E201 path=D:/x open failed errno=2");
        assert!(!line.contains('\n'));
    }

    #[test]
    fn multiline_detail_is_flattened() {
        // TOML 的解析错误天然是多行的；不压平的话日志一条会散成四行，
        // 按行 grep 就再也找不到那条带错误码的记录。
        let ev = DiagEvent::new(Level::Error, "invalid string\nexpected `\"`\r\n), parked");
        assert_eq!(
            ev.to_line(),
            "[ERROR] invalid string | expected `\"` | ), parked"
        );
    }
}
