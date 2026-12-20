//! 格式插件：把"字节"变成"行"，以及反过来。
//!
//! ## 分层（2026-11-18 定）
//!
//! | 能力 | 归属 | 判据 |
//! |---|---|---|
//! | BOM 判定、UTF-16 嗅探、严格 UTF-8、ANSI 936→GB18030、`probe`/`load_upto` | **平台**（`text_load`） | 与格式无关，任何文本都要 |
//! | 切行、行尾策略、写回、分块边界、能不能打开 | **插件** | 与格式有关：Word 不按 `\n` 切 |
//!
//! 插件拿到的是**字节 + 元数据**，不是字符串——Word 插件要自己解 zip/XML，
//! 纯文本插件才复用平台的解码器。这样"解码"只有一份实现，两种插件共用。

use crate::text_load::Detected;
use pc_core::text::{Lines, TailKind};
use pc_core::IoCause;

/// 一份待解析的源。
pub struct Source<'a> {
    pub bytes: &'a [u8],
    pub path: &'a str,
    pub size: u64,
    /// 是否整篇（`false` = 后面还有块，分块读时用）。
    pub complete: bool,
}

/// 插件解析出来的东西。**写回要按这里的元数据原样还原**（不改不保存则字节不变）。
pub struct Opened {
    pub lines: Lines,
    pub encoding: Detected,
    pub had_bom: bool,
    /// ANSI 走的是哪个代码页（`None` = UTF-8/UTF-16，或解不出来）。
    ///
    /// **写回要靠它**：`encode` 不收代码页时一律按 GBK 兜底，非 GBK 的 ANSI
    /// 文件写回去就是一堆乱码。所以打开时记下、写回时原样交回。
    pub codepage: Option<u32>,
    /// 文件字节数。状态栏显示的是它，不是 `text.len()`（UTF-16 差一倍）。
    pub bytes: u64,
    /// 产出它的插件 id：写回要找回**同一个**实现，不能按内容再猜一次。
    pub plugin: &'static str,
}

/// 打开/写回文本文件失败（结构化：稳定编号 + 文案键 + 参数，见 [`pc_core::AppError`]）。
///
/// 不再用 `Decode(String)` 扛裸串（F2-8 的遗留项）：裸串会把中文句子写进平台层（G-6），
/// 界面也只能把整段 Debug 拼给用户。现在 `Display` 只给编号与技术细节，
/// 用户看到的是 `I18n::m` 按 `message_key + args` 渲染的句子。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// 这个插件不认这种字节（不是支持的文本格式）。
    NotThisFormat,
    /// 读盘失败（不存在、没权限、被占用等）。
    Io(IoCause),
    /// 超过一次载入上限。
    TooLarge { bytes: u64, limit: u64 },
    /// 解码不完整（`encoding` 是编码稳定键，只进技术输出）。
    Decode { encoding: &'static str },
    /// 写回暂时不支持（插件缺失或编码无法表示，`detail` 只进技术输出）。
    SaveUnsupported(String),
    /// 保存前留备份失败（为免丢原件，这次没写）。
    BackupFailed(IoCause),
    /// 原子替换写入失败（临时文件已清理，原文件不动）。
    WriteFailed(IoCause),
    /// 内部重放/校验不变量失败（`detail` 只进日志，不是用户文案）。
    Internal(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = pc_core::AppError::code(self);
        match self {
            Self::NotThisFormat => write!(f, "{code} not_text"),
            Self::Io(c) | Self::BackupFailed(c) | Self::WriteFailed(c) => {
                write!(f, "{code} {}", c.technical())
            }
            Self::TooLarge { bytes, limit } => write!(f, "{code} bytes={bytes} limit={limit}"),
            Self::Decode { encoding } => write!(f, "{code} encoding={encoding}"),
            Self::SaveUnsupported(d) | Self::Internal(d) => write!(f, "{code} {d}"),
        }
    }
}

impl std::error::Error for OpenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(c) | Self::BackupFailed(c) | Self::WriteFailed(c) => Some(c),
            _ => None,
        }
    }
}

impl pc_core::AppError for OpenError {
    fn code(&self) -> &'static str {
        match self {
            Self::NotThisFormat => "PC-E261",
            Self::Io(_) => "PC-E262",
            Self::TooLarge { .. } => "PC-E263",
            Self::Decode { .. } => "PC-E264",
            Self::SaveUnsupported(_) => "PC-E265",
            Self::BackupFailed(_) => "PC-E266",
            Self::WriteFailed(_) => "PC-E267",
            Self::Internal(_) => "PC-E268",
        }
    }

    fn message_key(&self) -> &'static str {
        use pc_core::lang::keys;
        match self {
            Self::NotThisFormat => keys::ERR_OPEN_NOT_TEXT,
            Self::Io(_) => keys::ERR_IO,
            Self::TooLarge { .. } => keys::ERR_LOAD_TOO_BIG,
            Self::Decode { .. } => keys::ERR_OPEN_DECODE,
            Self::SaveUnsupported(_) => keys::ERR_SAVE_UNSUPPORTED,
            Self::BackupFailed(_) => keys::ERR_SAVE_BACKUP,
            Self::WriteFailed(_) => keys::ERR_SAVE_WRITE,
            Self::Internal(_) => keys::ERR_INTERNAL,
        }
    }

    fn args(&self) -> Vec<String> {
        match self {
            Self::Io(c) | Self::BackupFailed(c) | Self::WriteFailed(c) => vec![c.detail.clone()],
            Self::TooLarge { bytes, limit } => vec![bytes.to_string(), limit.to_string()],
            Self::Internal(d) => vec![d.clone()],
            // 面向用户的句子只说清楚发生了什么；编码键/插件细节留在 Display 里给日志。
            Self::NotThisFormat | Self::Decode { .. } | Self::SaveUnsupported(_) => Vec::new(),
        }
    }
}

/// 一种格式。
pub trait FormatPlugin: Send + Sync {
    fn id(&self) -> &'static str;

    /// 只看头几百字节就能答"这是不是我"。**不许读盘、不许解全文**。
    fn can_open(&self, head: &[u8]) -> bool;

    fn open(&self, src: &Source) -> Result<Opened, OpenError>;

    /// 写回。默认不支持——先让纯文本插件实现，Word 插件以后再说。
    fn save(&self, _opened: &Opened) -> Result<Vec<u8>, OpenError> {
        Err(OpenError::SaveUnsupported(format!("plugin {} has no writer", self.id())))
    }

    /// 分块时"这一块切到哪"，交给编码级的接续规则。
    fn split_block(&self, buf: &[u8]) -> usize {
        pc_core::text::carry_len(buf, TailKind::Utf8)
    }
}

/// 目前只有纯文本。将来加 Word，就在这张表里加一行。
pub static TEXT: crate::format::text::TextPlugin = crate::format::text::TextPlugin;

/// 按 id 找回插件（写回用）。
pub fn plugin_by_id(id: &str) -> Option<&'static dyn FormatPlugin> {
    let all: [&'static dyn FormatPlugin; 1] = [&TEXT];
    all.into_iter().find(|p| p.id() == id)
}

/// 按"头 + 路径"挑插件：**顺序即优先级**。
pub fn plugin_for(path: &str, head: &[u8]) -> Option<&'static dyn FormatPlugin> {
    let _ = path; // 暂时只看内容；将来按扩展名分流时用得上
    let all: [&'static dyn FormatPlugin; 1] = [&TEXT];
    all.into_iter().find(|p| p.can_open(head))
}

/// **文件模块的入口**：读盘 → 挑插件 → 解析（用默认的载入上限）。
///
/// 读多少、上限多少，只有这一处说了算——插件自己不读盘，免得阈值长出第二份。
/// 上限的真值是配置里的 `text.whole_load_mb`，调用方用
/// [`open_file_with_cap`] 把它传进来；这个函数只是"没接配置时"的入口。
pub fn open_file(path: &str) -> Result<Opened, OpenError> {
    open_file_with_cap(path, crate::text_load::DEFAULT_MAX_BYTES)
}

/// 同 [`open_file`]，但**载入上限由调用方给**（= `Settings::text.whole_load_mb`）。
///
/// 为什么要把上限当参数：它是用户可调的（老机器调小），写死在这儿就等于
/// 配置项只在界面上好看、实际不生效。
pub fn open_file_with_cap(path: &str, cap: u64) -> Result<Opened, OpenError> {
    let meta = std::fs::metadata(path).map_err(|e| OpenError::Io(IoCause::new(&e)))?;
    if meta.len() > cap {
        // PlainCompare 整篇载入：超过上限如实拒绝（错误键 `err.load.too_big` 带字节数与上限）。
        return Err(OpenError::TooLarge {
            bytes: meta.len(),
            limit: cap,
        });
    }
    let bytes = std::fs::read(path).map_err(|e| OpenError::Io(IoCause::new(&e)))?;
    let head = &bytes[..bytes.len().min(512)];
    let plugin = plugin_for(path, head).ok_or(OpenError::NotThisFormat)?;
    let src = Source {
        bytes: &bytes,
        path,
        size: meta.len(),
        complete: true,
    };
    plugin.open(&src)
}

/// **保存入口**：插件写回 → 临时文件 → 改名覆盖（原子）。
///
/// 为什么不用 `fs::write` 直接覆盖：写到一半崩了，原文件就没了。
/// 同目录改名在 NTFS 上是原子的；跨盘改名会失败，所以临时文件必须放同目录。
pub fn save_file(path: &str, opened: &Opened) -> Result<(), OpenError> {
    write_back(path, opened, None).map(|_| ())
}

/// 保存前先留一份 `<原路径>.pcbak_<时间戳>`，再原子替换。
///
/// **备份失败就不写**：那是唯一一份原件，宁可这次存不成（用户会看到原因），
/// 也不能在没有回退路径的情况下覆盖它。返回备份文件路径。
pub fn save_file_with_backup(
    path: &str,
    opened: &Opened,
    unix_secs: i64,
) -> Result<String, OpenError> {
    write_back(path, opened, Some(unix_secs)).map(|b| b.unwrap_or_default())
}

/// 两条保存入口共用的那一段：插件编码 → （可选）备份 → 原子替换。
///
/// 写在**同一个地方**是因为"编码用哪一份、临时文件叫什么、失败留不留半成品"
/// 这三件事必须一致；各写一份，迟早一条修了另一条没修（旧栈踩过）。
fn write_back(
    path: &str,
    opened: &Opened,
    backup_at: Option<i64>,
) -> Result<Option<String>, OpenError> {
    let plugin = plugin_by_id(opened.plugin).ok_or_else(|| {
        OpenError::SaveUnsupported(format!("missing plugin {}", opened.plugin))
    })?;
    let bytes = plugin.save(opened)?;
    let mut bak = None;
    if let Some(secs) = backup_at {
        let p = crate::fs_write::backup_file(path, secs)
            .map_err(|e| OpenError::BackupFailed(IoCause::new(&e)))?;
        bak = Some(p);
    }
    // 原子替换交给 `fs_write::write_file`：它管长路径前缀、per-进程临时文件、
    // 失败清场。这里不再自己拼临时文件名。
    crate::fs_write::write_file(path, &bytes)
        .map_err(|e| OpenError::WriteFailed(IoCause::new(&e)))?;
    Ok(bak)
}

mod replay;
mod text;

#[cfg(test)]
mod tests {
    use super::*;

    fn src<'a>(bytes: &'a [u8], path: &'a str) -> Source<'a> {
        Source {
            bytes,
            path,
            size: bytes.len() as u64,
            complete: true,
        }
    }

    #[test]
    fn plain_text_is_picked_by_content() {
        let p = plugin_for("a.txt", b"hello\nworld\n").expect("纯文本该被认出来");
        assert_eq!(p.id(), "text");
    }

    #[test]
    fn open_keeps_lines_and_encoding() {
        let p = plugin_for("a.txt", b"a\r\nb\r\n").unwrap();
        let o = p.open(&src(b"a\r\nb\r\n", "a.txt")).unwrap();
        assert_eq!(o.lines.len(), 2);
        assert_eq!(o.lines.get(0).map(|l| l.text.as_str()), Some("a"));
        assert!(matches!(o.encoding, Detected::Utf8));
        assert!(!o.had_bom);
    }

    #[test]
    fn utf8_bom_is_noted_so_save_can_restore_it() {
        let raw = b"\xEF\xBB\xBFa\nb\n";
        let p = plugin_for("a.txt", raw).unwrap();
        let o = p.open(&src(raw, "a.txt")).unwrap();
        assert!(o.had_bom);
        assert!(matches!(o.encoding, Detected::Utf8Bom));
        assert_eq!(o.lines.len(), 2, "BOM 不能算进第一行");
    }

    #[test]
    fn save_file_writes_back_atomically_and_leaves_no_temp() {
        let dir = std::env::temp_dir().join("pc_fmt_save");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.txt");
        let raw = b"one\r\ntwo\r\n";
        std::fs::write(&path, raw).unwrap();

        let p = path.to_string_lossy().to_string();
        let o = open_file(&p).expect("该能读");
        save_file(&p, &o).expect("该能写");

        assert_eq!(std::fs::read(&path).unwrap(), raw.to_vec(), "不改保存，字节不变");
        assert!(!dir.join("a.txt.pcsave").exists(), "临时文件不能留在盘上");
    }

    /// 带备份的保存：备份在、内容是**旧**字节、目标文件是**新**内容。
    ///
    /// 这条是 `s82` C3 的机制版：判据要的是"写之前留了备份（回退用）"。
    #[test]
    fn save_with_backup_keeps_old_bytes_in_pcbak() {
        let dir = std::env::temp_dir().join("pc_fmt_backup");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("a.txt");
        std::fs::write(&path, b"old\n").unwrap();
        let p = path.to_string_lossy().to_string();

        let mut o = open_file(&p).expect("该能读");
        o.lines = Lines::split("new\n");
        let bak = save_file_with_backup(&p, &o, 1_700_000_000).expect("该能写");

        assert_eq!(std::fs::read(&path).unwrap(), b"new\n".to_vec());
        assert_eq!(std::fs::read(&bak).unwrap(), b"old\n".to_vec(), "备份是旧内容");
        assert!(bak.contains(".pcbak_"), "备份文件名要能被一眼认出来：{bak}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 目标目录不存在：报错，而且**盘上不许留临时文件**。
    #[test]
    fn write_failure_leaves_no_temp_file() {
        let dir = std::env::temp_dir().join("pc_fmt_nodir");
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("a.txt").to_string_lossy().to_string();
        // 源文件放临时目录，不依赖仓库所在绝对路径（公开仓库/换机器都能跑）。
        let src_path = std::env::temp_dir().join("pc_fmt_src.txt");
        std::fs::write(&src_path, b"old\n").unwrap();
        let mut o = open_file(&src_path.to_string_lossy()).expect("该能读");
        let _ = std::fs::remove_file(&src_path);
        o.lines = Lines::split("x\n");
        assert!(save_file(&p, &o).is_err());
        assert!(!dir.exists(), "目录没被建出来");
    }

    #[test]
    fn save_round_trips_utf8_bytes() {
        // 打开 → 不改 → 写回：字节要一样（N16）。
        let raw = b"alpha\r\nbeta\r\n";
        let p = plugin_for("a.txt", raw).unwrap();
        let o = p.open(&src(raw, "a.txt")).unwrap();
        assert_eq!(p.save(&o).unwrap(), raw.to_vec());
    }
}
