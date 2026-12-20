//! 读一个文本文件并解码成 `String`。
//!
//! ## 为什么在平台层
//!
//! 读盘是平台的事（`docs/CONVENTIONS.md` · 谁碰磁盘）。`pc-core::text` 只做
//! 判定：给它一个 `&str`，它负责切行、对齐、算差异。
//!
//! ## 编码判定顺序（`03-§3.5`）
//!
//! 1. BOM：UTF-8 / UTF-16 LE / UTF-16 BE —— 有 BOM 就以 BOM 为准；
//! 2. 无 BOM 的 UTF-16：**奇偶位 NUL**（`sniff_utf16`）。这一步必须排在严格 UTF-8
//!    之前——纯 ASCII 的 UTF-16 字节（`61 00 62 00`）是合法 UTF-8，先走 UTF-8 会
//!    把每个字符后面拖一个 NUL；
//! 3. **严格** UTF-8 校验（`from_utf8` 失败就是失败，不猜）；
//! 4. 纯 CJK 的无 BOM UTF-16：两个半位一个 0 都没有，奇偶位 NUL 认不出，靠
//!    "两边都读一遍、看谁像话"裁决（`guess_utf16_pure_cjk`）；
//! 5. 都不是 → 按 ANSI 兜底。
//!
//! 第 3 步按**固定代码页**走 `MultiByteToWideChar`：先 936（GBK / 等同 GB2312），
//! 不合法再 54936（GB18030，覆盖全部 Unicode）。**不读 `GetACP`**——
//! 那是旧栈 2026-10 定的铁律 C：中文机器 936、英文机器 1252，同一份文件在两台机器上
//! 会解出两段不同的文字，而且都"没报错"。代码页写死，结论才可复现。
//!
//! 两个代码页都解不了就**报错**，不做 lossy：
//! `�` 会把"文件坏了"变成"内容不同"，比打不开更坏。
//!
//! 为什么不能像早先那样"读失败就 `unwrap_or_default()`"：那会让一个 GBK 文件
//! 静默变成空串，用户看到的是"两个文件都空、所以相同"——比报错危险得多。
//! 所以这里**所有失败都有返回值**，由界面说话。

use std::path::Path;

use windows::Win32::Globalization::{MultiByteToWideChar, WideCharToMultiByte, MB_ERR_INVALID_CHARS};

/// 中文 Windows 的默认代码页。**写死**，不读 `GetACP`（见模块注释）。
pub const CP_GBK: u32 = 936;
/// GB18030：GBK 的超集，能表示全部 Unicode。
pub const CP_GB18030: u32 = 54936;

/// 判定出来的编码。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detected {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    /// 无 BOM 的 UTF-16 LE / BE。
    ///
    /// 为什么单开两档而不是复用上面两档：写盘时要**按原样还原**（N16：
    /// 打开→不改→保存，字节不变）。复用的话保存会给文件补一个 BOM，
    /// 用户没改过的文件凭空多两字节。
    Utf16LeNoBom,
    Utf16BeNoBom,
    /// 无 BOM、非 UTF-8：按系统 ANSI 处理。
    Ansi,
}

impl Detected {
    /// 与契约里的 [`pc_core::text::contract::Encoding`] 一一对应。
    ///
    /// 转换放在**平台侧**：`Detected` 是本 crate 的类型，`Encoding` 是契约类型，
    /// 两边都不该为了对方去依赖第三方——平台本来就已经依赖 `pc-core`。
    pub const fn to_contract(self) -> pc_core::text::contract::Encoding {
        use pc_core::text::contract::Encoding as E;
        match self {
            Self::Utf8 => E::Utf8,
            Self::Utf8Bom => E::Utf8Bom,
            Self::Utf16Le => E::Utf16Le,
            Self::Utf16Be => E::Utf16Be,
            Self::Utf16LeNoBom => E::Utf16LeNoBom,
            Self::Utf16BeNoBom => E::Utf16BeNoBom,
            Self::Ansi => E::Ansi,
        }
    }

    /// 契约编码 → 平台判定值（写回时平台 API 仍要 `Detected`）。
    pub const fn from_contract(e: pc_core::text::contract::Encoding) -> Self {
        use pc_core::text::contract::Encoding as C;
        match e {
            C::Utf8 => Self::Utf8,
            C::Utf8Bom => Self::Utf8Bom,
            C::Utf16Le => Self::Utf16Le,
            C::Utf16Be => Self::Utf16Be,
            C::Utf16LeNoBom => Self::Utf16LeNoBom,
            C::Utf16BeNoBom => Self::Utf16BeNoBom,
            C::Ansi => Self::Ansi,
        }
    }

    /// 稳定键名（进 dump）。显示用的文案在语言表里（`enc.*`）。
    pub const fn key(self) -> &'static str {
        match self {
            Self::Utf8 => "utf8",
            Self::Utf8Bom => "utf8_bom",
            Self::Utf16Le => "utf16le",
            Self::Utf16Be => "utf16be",
            Self::Utf16LeNoBom => "utf16le_nobom",
            Self::Utf16BeNoBom => "utf16be_nobom",
            Self::Ansi => "ansi",
        }
    }

    /// 这个编码是不是"猜的"。界面要把它显式说出来，别让用户以为文件本来就这样。
    pub const fn is_guess(self) -> bool {
        // 无 BOM 的 UTF-16 同样是"认出来的"，信息栏要说出来；
        // 有 BOM 的那两种不算猜，BOM 是文件自己声明的。
        matches!(self, Self::Ansi | Self::Utf16LeNoBom | Self::Utf16BeNoBom)
    }
}

/// 一次成功读取的结果。
#[derive(Debug, Clone)]
pub struct Loaded {
    pub text: String,
    pub encoding: Detected,
    /// 是否发生了有损解码（目前只有 ANSI 兜底会置它）。
    pub degraded: bool,
    /// 文件字节数（信息栏显示，不是 `text.len()`）。
    pub bytes: u64,
    /// 走代码页兜底时用的那个号（`None` = UTF-8/UTF-16 或解不了）。
    ///
    /// 信息栏要能说"GBK"而不是笼统的"ANSI"；写盘时也靠它还原。
    pub codepage: Option<u32>,
}

/// 读失败的原因。给界面挑文案用。
///
/// F2-8：`Io` 不再扛裸字符串，改扛结构化 [`pc_core::IoCause`]；
/// 每个变体有稳定编号与文案键（见 [`pc_core::AppError`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    /// 读不了（不存在、没权限、被占用）。
    Io(pc_core::IoCause),
    /// 超过本版能处理的体积上限。
    TooBig { bytes: u64, limit: u64 },
    /// 分块解码在某一块上失败（接续没接对，或这份文件根本不是这种编码）。
    ///
    /// 调用方应当**退回整文件路径**——本版不做 lossy，也不给半份内容。
    DecodeChunk(String),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = pc_core::AppError::code(self);
        match self {
            Self::Io(c) => write!(f, "{code} {}", c.technical()),
            Self::TooBig { bytes, limit } => write!(f, "{code} bytes={bytes} limit={limit}"),
            Self::DecodeChunk(d) => write!(f, "{code} {d}"),
        }
    }
}

impl std::error::Error for LoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(c) => Some(c),
            _ => None,
        }
    }
}

impl pc_core::AppError for LoadError {
    fn code(&self) -> &'static str {
        match self {
            Self::Io(_) => "PC-E221",
            Self::TooBig { .. } => "PC-E222",
            Self::DecodeChunk(_) => "PC-E223",
        }
    }

    fn message_key(&self) -> &'static str {
        match self {
            Self::Io(_) => pc_core::lang::keys::ERR_IO,
            Self::TooBig { .. } => pc_core::lang::keys::ERR_LOAD_TOO_BIG,
            Self::DecodeChunk(_) => pc_core::lang::keys::ERR_LOAD_DECODE_CHUNK,
        }
    }

    fn args(&self) -> Vec<String> {
        match self {
            Self::Io(c) => vec![c.detail.clone()],
            Self::TooBig { bytes, limit } => vec![bytes.to_string(), limit.to_string()],
            Self::DecodeChunk(d) => vec![d.clone()],
        }
    }
}

/// 本版单文件上限。**不是"拒绝比较"**，是本版还没有分块流式（P10-S）。
///
/// 与 `TextRules::HUGE_LIMIT_MB`（20MB）取同一个数：超过它的文件连读进来
/// 都要几百兆内存，初稿不做。
pub const DEFAULT_MAX_BYTES: u64 = 20 * 1024 * 1024;

/// 老名字，保留给"没接配置的调用方"（测试、命令行探针）。
///
/// **真值在 `Settings::text.whole_load_mb`**：一次性载入的上限是可配的，
/// 这里只是默认值。新代码请走 `format::open_file_with_cap`。
pub const MAX_BYTES: u64 = DEFAULT_MAX_BYTES;

/// **只判编码，不解全文**：给分块读用（它只要一个结论，正文自己一块块拼）。
///
/// 与 [`decode`] 的差别只有一处，而且是必须的：块尾那一刀会把一个多字节字符切成两半，
/// 严格 UTF-8 校验因此失败——若不处理，一份 UTF-8 文件会被判成 ANSI，
/// 后面每一块都按 GBK 解，整篇内容全错。所以这里先试
/// "把 UTF-8 的不完整尾巴裁掉再校一次"，通过就认 UTF-8。
///
/// 除此之外一律走 [`decode`] 同一套级联——**判定只有一个出处**。
pub fn probe(raw: &[u8]) -> (Detected, Option<u32>) {
    let k = pc_core::text::carry_len(raw, pc_core::text::TailKind::Utf8);
    if k > 0 && std::str::from_utf8(&raw[..raw.len() - k]).is_ok() {
        return (Detected::Utf8, None);
    }
    let l = decode(raw);
    (l.encoding, l.codepage)
}

/// 读并解码（上限 [`MAX_BYTES`]，即默认的一次性载入上限）。
pub fn load(path: &str) -> Result<Loaded, LoadError> {
    load_upto(path, MAX_BYTES)
}

/// 按给定上限读并解码。
///
/// 为什么要参数化：流式线的正确性要拿**整文件驱动**当 oracle 对拍，
/// 而被对拍的那一对文件可能远大于 20MB。把上限留给调用方，
/// 那个"硬线"才只有一处（`load` 的默认值），不会在诊断口旁边长出第二处。
///
/// ⚠ 上限只该在**判据**里放宽。界面上永远走 [`load`]——
/// 用户点开一个 2GB 的文件时，程序不该试着把它整个读进内存。
pub fn load_upto(path: &str, limit: u64) -> Result<Loaded, LoadError> {
    let p = Path::new(path);
    let bytes = std::fs::metadata(p)
        .map(|m| m.len())
        .map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?;
    if bytes > limit {
        return Err(LoadError::TooBig { bytes, limit });
    }
    let raw = std::fs::read(p).map_err(|e| LoadError::Io(pc_core::IoCause::new(&e)))?;
    Ok(decode(&raw))
}

/// 纯解码（单测直接喂字节，不碰磁盘）。
pub fn decode(raw: &[u8]) -> Loaded {
    let bytes = raw.len() as u64;

    // 1. BOM
    if let Some(rest) = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        let (text, degraded) = match std::str::from_utf8(rest) {
            Ok(s) => (s.to_string(), false),
            Err(_) => (String::from_utf8_lossy(rest).into_owned(), true),
        };
        return Loaded {
            text,
            encoding: Detected::Utf8Bom,
            degraded,
            bytes,
            codepage: None,
        };
    }
    if let Some(rest) = raw.strip_prefix(&[0xFF, 0xFE]) {
        return Loaded {
            text: utf16(rest, true),
            encoding: Detected::Utf16Le,
            degraded: false,
            bytes,
            codepage: None,
        };
    }
    if let Some(rest) = raw.strip_prefix(&[0xFE, 0xFF]) {
        return Loaded {
            text: utf16(rest, false),
            encoding: Detected::Utf16Be,
            degraded: false,
            bytes,
            codepage: None,
        };
    }

    // 1.5 无 BOM 的 UTF-16：靠"一半字节是 0"认。
    //
    // 为什么必须排在严格 UTF-8 **之前**：纯 ASCII 的 UTF-16 字节（`61 00 62 00`）
    // 是**合法 UTF-8**（NUL 是合法字符），先走 UTF-8 会把每个字符后面拖一个 NUL，
    // 用户看到的是"每行之间有空行"——比乱码更难查（旧栈 2021 年踩过：
    // `\r\n` 变成 `\r\0\n\0`）。
    if let Some((enc, skip)) = sniff_utf16(raw) {
        return Loaded {
            text: utf16(&raw[skip..], matches!(enc, Detected::Utf16Le | Detected::Utf16LeNoBom)),
            encoding: enc,
            degraded: false,
            bytes,
            codepage: None,
        };
    }

    // 3. 严格 UTF-8
    if let Ok(s) = std::str::from_utf8(raw) {
        return Loaded {
            text: s.to_string(),
            encoding: Detected::Utf8,
            degraded: false,
            bytes,
            codepage: None,
        };
    }

    // 3.5 纯 CJK 的无 BOM UTF-16（`中` = `2D 4E`，奇偶位一个 0 都没有）。
    //     排在这里而不是更前：命中它要有"严格 UTF-8 已经否掉"这个前提。
    if let Some(enc) = guess_utf16_pure_cjk(raw) {
        return Loaded {
            text: utf16(raw, enc == Detected::Utf16LeNoBom),
            encoding: enc,
            degraded: false,
            bytes,
            codepage: None,
        };
    }

    // 3. 固定代码页兜底：936 → 54936。**解不了就是解不了**，不拿 `�` 顶替。
    for cp in [CP_GBK, CP_GB18030] {
        if let Some(text) = codepage_to_string(raw, cp) {
            return Loaded {
                text,
                encoding: Detected::Ansi,
                degraded: false,
                bytes,
                codepage: Some(cp),
            };
        }
    }

    // 三个代码页都不认：这份字节不是文本。交给界面说"读不了"，不给半份乱码。
    Loaded {
        text: String::new(),
        encoding: Detected::Ansi,
        degraded: false,
        bytes,
        codepage: None,
    }
}

#[cfg(test)]
mod probe_tests {
    use super::*;

    /// **混排的 UTF-16 也得认**：CJK 字符没有 NUL、ASCII 才有，
    /// 所以"一半字节是 0"这种整齐的判据会漏掉 `中文 abc` 这种最常见的写法。
    #[test]
    fn mixed_cjk_utf16_looks_like_text() {
        for enc in [
            Detected::Utf16Le,
            Detected::Utf16Be,
            Detected::Utf16LeNoBom,
            Detected::Utf16BeNoBom,
        ] {
            let bytes = encode("第一行 abc\n第二行 def\n", enc, None).expect("编成 UTF-16");
            assert!(bytes_look_like_text(&bytes), "{enc:?} 被当成二进制了");
        }
    }

    /// 二进制仍然要否掉（PE 头 / 压缩包）。
    #[test]
    fn binary_is_not_text() {
        assert!(!bytes_look_like_text(&[0x4d, 0x5a, 0x00, 0x01, 0x02]));
        assert!(!bytes_look_like_text(&[0x50, 0x4b, 0x03, 0x04, 0x00, 0x00]));
    }
}

/// 按**已知编码**解一块（块里不含 BOM——BOM 只在文件开头，由调用方剥掉）。
///
/// 与 [`decode`] 的分工：那个负责"猜编码并解整篇"，这个负责"编码已定，解一段"。
/// 分块读每一块都走这里，否则 5 MB 的块每块都要重猜一次编码，块边界一抖就判歪。
pub fn decode_as(raw: &[u8], encoding: Detected, codepage: Option<u32>) -> String {
    match encoding {
        Detected::Utf8 | Detected::Utf8Bom => String::from_utf8_lossy(raw).into_owned(),
        Detected::Utf16Le | Detected::Utf16LeNoBom => utf16(raw, true),
        Detected::Utf16Be | Detected::Utf16BeNoBom => utf16(raw, false),
        Detected::Ansi => {
            // 代码页是打开那一刻定下的（`probe` 给的），这里不重猜。
            let cp = codepage.unwrap_or(CP_GBK);
            codepage_to_string(raw, cp).unwrap_or_else(|| String::from_utf8_lossy(raw).into_owned())
        }
    }
}

/// 编码对应的接续种类（给 `carry_len` 用）。
pub const fn tail_kind(encoding: Detected) -> pc_core::text::TailKind {
    match encoding {
        Detected::Utf16Le | Detected::Utf16LeNoBom => pc_core::text::TailKind::Utf16Le,
        Detected::Utf16Be | Detected::Utf16BeNoBom => pc_core::text::TailKind::Utf16Be,
        Detected::Ansi => pc_core::text::TailKind::Ansi,
        _ => pc_core::text::TailKind::Utf8,
    }
}

/// 严格版的 UTF-16 解码：遇到不成对的代理对就返回 `None`。
///
/// 与 [`utf16`] 的区别：那个是 lossy（坏字节变 `�`），这个**拒绝**。
/// 分块读必须要严格版——它靠"解不开"来判断"块边界没接对"。
pub(crate) fn utf16_strict(bytes: &[u8], little_endian: bool) -> Option<String> {
    if bytes.len() % 2 != 0 {
        return None;
    }
    let mut units: Vec<u16> = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0usize;
    while i + 1 < bytes.len() {
        let (a, b) = (bytes[i], bytes[i + 1]);
        units.push(if little_endian {
            u16::from_le_bytes([a, b])
        } else {
            u16::from_be_bytes([a, b])
        });
        i += 2;
    }
    String::from_utf16(&units).ok()
}

/// 无 BOM 的 UTF-16 嗅探。返回（判定结果, 要跳过的字节数）。
///
/// 判据：长度是偶数，且**某一侧**（奇数位或偶数位）的 0 字节占比超过 1/4。
/// 只认"另一侧 0 很少"的情形——两侧都是 0 的是全零文件，不是文本。
/// 这段字节像文本吗——**全工程唯一的一份判据**。
///
/// 三处要问同一个问题（能不能进文本页 / 文本插件收不收 / 解码器认不认），
/// 各写一份的代价已经付过一次：探针放行 UTF-16 了，插件那道门还卡着，
/// 症状是"没报 not_text，但打开就说读取失败"——比直接拒绝更难查。
///
/// 判据顺序（每一步都有理由）：
/// 1. **UTF-32 先否**：`FF FE 00 00` 与 UTF-16LE 只差两个字节，放进来是一屏乱码；
/// 2. **UTF-16 先过**：这类文件里成片是 NUL，先查 NUL 就把整类文件判死
///    （Excel 的"Unicode 文本"导出、`.reg`、重定向出来的 .txt 都是这个形状）。
///    BOM 认得就放行，无 BOM 的靠"一半字节是 0"的交替特征；
/// 3. **NUL → 二进制**（PE 头、压缩包、图片都是这个特征）；
/// 4. 剩下的交给解码器本身：`degraded = false` 就是文本。不能用"UTF-8 替换符比例"，
///    那会把整类 GBK 文件拒之门外（短 GBK 文件必然超标）。
pub fn bytes_look_like_text(head: &[u8]) -> bool {
    if head.is_empty() {
        // 空文件当文本：它确实能被当文本比（两边都空就是"一样"）。
        return true;
    }
    if head.starts_with(&[0xFF, 0xFE, 0x00, 0x00]) || head.starts_with(&[0x00, 0x00, 0xFE, 0xFF]) {
        return false; // UTF-32：这一版不支持，别假装能读
    }
    if head.starts_with(&[0xFF, 0xFE])
        || head.starts_with(&[0xFE, 0xFF])
        || sniff_utf16(head).is_some()
    {
        return true;
    }
    if head.contains(&0) {
        // 有 NUL 时**只**给 UTF-16 留一条路：纯汉字为主的（`中` = `2D 4E`，
        // 两个半位都没有 0，`sniff_utf16` 那套数 0 认不出，但它夹几个 ASCII 就会有 NUL）。
        // 其余一律算二进制——不能拿 `decode` 兜底：GBK/GB18030 几乎能解开任何字节
        // （`degraded = false`），一个 PE 头也会被判成"文本"。
        return guess_utf16_pure_cjk(head).is_some();
    }
    // 末尾可能截断在多字节字符中间，先削几个字节再判，别让边界误报。
    let trim = if head.len() > 8 { head.len() - 4 } else { head.len() };
    !decode(&head[..trim]).degraded
}

/// 按 UTF-16 解出来"像不像文字"。
///
/// 只看字节的 0 的分布不够：压缩/打包数据里也常常"一半字节是 0"——
/// 实测 `MZ 90 00 03 00 00 00 04 00` 重复 8 次（80 字节的二进制）恰好满足
/// "奇数位一半是 0"，于是被判成 UTF-16LE 文本。**解码结果要复核**：
/// 不许有替换符、不许有 NUL、除 `\t\r\n` 外不许有控制符。
fn utf16_text_looks_sane(raw: &[u8], little: bool) -> bool {
    let t = utf16(raw, little);
    if t.is_empty() {
        return false;
    }
    !t.chars().any(|c| {
        c == '\u{FFFD}' || c == '\0' || ((c as u32) < 0x20 && !matches!(c, '\t' | '\r' | '\n'))
    })
}

pub(crate) fn sniff_utf16(raw: &[u8]) -> Option<(Detected, usize)> {
    if raw.len() < 4 || raw.len() % 2 != 0 {
        return None;
    }
    let units = raw.len() / 2;
    let even0 = raw.iter().step_by(2).filter(|b| **b == 0).count();
    let odd0 = raw.iter().skip(1).step_by(2).filter(|b| **b == 0).count();
    // 门槛是"**有一侧**的 0 至少占一半，另一侧几乎没 0"。
    //
    // 为什么不是更松的 1/4：样本短的时候整数除法把门槛压到 1，于是一个前导 NUL
    // （`00 01 02 03 62 69 ...` 这种二进制）就被认成 UTF-16BE——实测把 `can_open`
    // 那条"二进制要否掉"的用例打红。一半是"一半字节是 0"的字面意思，也是最保守的。
    //
    // 中文（CJK）两个半位都不是 0，所以中文为主的混排靠下面的
    // `guess_utf16_pure_cjk` 认；这里只管"ASCII 占半壁"的那一类。
    let half = units.div_ceil(2);
    let quarter = (units / 4).max(1);
    let enc = if odd0 >= half && even0 <= quarter {
        Detected::Utf16LeNoBom
    } else if even0 >= half && odd0 <= quarter {
        Detected::Utf16BeNoBom
    } else {
        return None;
    };
    // 字节像，还得**读出来像**：不然打包数据也会被认成 UTF-16（见 `utf16_text_looks_sane`）。
    let little = matches!(enc, Detected::Utf16LeNoBom);
    if !utf16_text_looks_sane(raw, little) {
        return None;
    }
    Some((enc, 0))
}

/// 纯 CJK 的无 BOM UTF-16：两个半位**一个 0 都没有**，`sniff_utf16` 那套数 0 认不出。
///
/// 为什么不能只靠 UTF-16 一侧的"像不像话"：真的 GBK 中文按 UTF-16 读，会读成一串
/// 谚文（`D6 D0` → U+D0D6），汉字占比接近 0；而真的 UTF-16 中文按 936 读，
/// 会读成"随机字母夹生僻字"（ASCII 字母占三成以上）。**两边一起看**才分得开。
///
/// 只认无歧义的那一种，四条同时成立：
/// 1. 偶数字节、至少 8 字节（更短的样本判不出，宁可照旧走 936）；
/// 2. UTF-16 读出来没有替换字符（`from_utf16_lossy` 的痕迹）、没有控制符；
/// 3. 汉字占比 ≥ 60% —— 以汉字为主（夹几段 ASCII 没问题，真 UTF-16 文件常这样）；
/// 4. 936 读出来**明显不像中文**：ASCII 字母 ≥ 25% 且汉字 ≤ 30%。（真 GBK 中文
///    这一项是"汉字 ≈ 100%"，永远过不了；GBK 字节按 UTF-16 读则是一串谚文，
///    汉字占比只有三成上下，第 3 条也过不了。两条互为冗余。）
///
/// 第 4 条是这道判据的"刹车"：任何一份真 GBK 文件都过不了它（汉字占比接近 1），
/// 所以不会出现"中文文件被误判成 UTF-16、保存时把原文件写坏"。
pub(crate) fn guess_utf16_pure_cjk(raw: &[u8]) -> Option<Detected> {
    // **至少 16 字节（8 个码元）**才敢下"以汉字为主"这个结论。
    //
    // 8 太短：实测 `00 01 02 03 62 69 6e 61 72 79`（10 字节的二进制）按 UTF-16LE 读
    // 是 5 个字符，其中 3 个恰好落在汉字区——刚好够 60% 的门槛，于是一个 PE 片段
    // 被判成"纯汉字 UTF-16"。样本少于 8 个字符时，比例这个统计量没有意义。
    if raw.len() < 16 || raw.len() % 2 != 0 {
        return None;
    }
    let mut pick: Option<Detected> = None;
    for enc in [Detected::Utf16LeNoBom, Detected::Utf16BeNoBom] {
        let text = utf16(raw, enc == Detected::Utf16LeNoBom);
        if text.is_empty() || text.contains('\u{FFFD}') {
            continue;
        }
        if text.chars().any(|c| (c as u32) < 0x20 && !matches!(c, '\t' | '\r' | '\n')) {
            continue;
        }
        if han_ratio(&text) >= 0.6 {
            pick = Some(enc);
            break;
        }
    }
    let enc = pick?;

    if let Some(cp) = codepage_to_string(raw, CP_GBK) {
        let letters = ascii_letter_ratio(&cp);
        let han = han_ratio(&cp);
        if !(letters >= 0.25 && han <= 0.3) {
            return None;
        }
    }
    Some(enc)
}

/// 汉字（含扩展 A）与中文标点占全文的比例。
fn han_ratio(text: &str) -> f32 {
    ratio(text, |c| {
        matches!(c,
            '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{3000}'..='\u{303F}' | '\u{FF01}'..='\u{FF65}')
    })
}

/// ASCII 字母占全文的比例（判"随机字母乱插"用）。
fn ascii_letter_ratio(text: &str) -> f32 {
    ratio(text, |c| c.is_ascii_alphabetic())
}

fn ratio(text: &str, pred: impl Fn(char) -> bool) -> f32 {
    let mut total = 0usize;
    let mut hit = 0usize;
    for c in text.chars() {
        total += 1;
        if pred(c) {
            hit += 1;
        }
    }
    if total == 0 {
        0.0
    } else {
        hit as f32 / total as f32
    }
}

/// 代码页 → `String`。非法字节返回 `None`（`MB_ERR_INVALID_CHARS` 让系统替我们判）。
pub(crate) fn codepage_to_string(bytes: &[u8], cp: u32) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    // 先问长度，再填缓冲：`MultiByteToWideChar` 一次调用拿不到结果。
    let need = unsafe { MultiByteToWideChar(cp, MB_ERR_INVALID_CHARS, bytes, None) };
    if need <= 0 {
        return None;
    }
    let mut buf = vec![0u16; need as usize];
    let got = unsafe { MultiByteToWideChar(cp, MB_ERR_INVALID_CHARS, bytes, Some(&mut buf)) };
    if got <= 0 {
        return None;
    }
    buf.truncate(got as usize);
    String::from_utf16(&buf).ok()
}

/// `String` → 代码页字节（不校验可表示性，校验在 [`encode`] 里）。
///
/// 标志位**必须是 0**：`WC_ERR_INVALID_CHARS` 只对 UTF-8 与 GB18030 生效，
/// 对 936 传它会整调用失败（`ERROR_INVALID_FLAGS`）。
/// 代价是表示不了的字符会被换成 `?` —— 所以调用方必须回读校验，见 [`encode`]。
fn wide_to_codepage(text: &str, cp: u32) -> Result<Vec<u8>, String> {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.is_empty() {
        return Ok(Vec::new());
    }
    let need = unsafe { WideCharToMultiByte(cp, 0, &units, None, None, None) };
    if need <= 0 {
        return Err("code page conversion failed".into());
    }
    let mut buf = vec![0u8; need as usize];
    let got = unsafe { WideCharToMultiByte(cp, 0, &units, Some(&mut buf), None, None) };
    if got <= 0 {
        return Err("code page conversion failed".into());
    }
    buf.truncate(got as usize);
    Ok(buf)
}

/// `String` → 代码页字节。写盘（P10-4）用它把内容按**原编码**还原。
///
/// `WC_ERR_INVALID_CHARS`：这个字在目标代码页里表示不了就报错，
/// 不静默换成 `?`——那样保存一次就毁一个字，而且用户看不见。
pub fn encode(text: &str, encoding: Detected, codepage: Option<u32>) -> Result<Vec<u8>, String> {
    match encoding {
        Detected::Utf8 => Ok(text.as_bytes().to_vec()),
        Detected::Utf8Bom => {
            let mut v = vec![0xEF, 0xBB, 0xBF];
            v.extend_from_slice(text.as_bytes());
            Ok(v)
        }
        Detected::Utf16Le
        | Detected::Utf16Be
        | Detected::Utf16LeNoBom
        | Detected::Utf16BeNoBom => {
            let little = matches!(encoding, Detected::Utf16Le | Detected::Utf16LeNoBom);
            // **原样还原**：原来没有 BOM 的，写回去也不许补一个（N16）。
            let mut v = match encoding {
                Detected::Utf16Le => vec![0xFF, 0xFE],
                Detected::Utf16Be => vec![0xFE, 0xFF],
                _ => Vec::new(),
            };
            for u in text.encode_utf16() {
                let pair = if little {
                    u.to_le_bytes()
                } else {
                    u.to_be_bytes()
                };
                v.extend_from_slice(&pair);
            }
            Ok(v)
        }
        Detected::Ansi => {
            let cp = codepage.unwrap_or(CP_GBK);
            let bytes = wide_to_codepage(text, cp)?;
            // **编出来再解回去比一遍**：`WC_ERR_INVALID_CHARS` 只对 UTF-8 与 54936
            // 生效，936 传它直接失败（ERROR_INVALID_FLAGS）；不带它系统会把表示不了的
            // 字符换成 `?` 且不报错。两条路都不能用，所以自己验。
            //
            // 这一步只在保存时跑，代价可忽略；换来的是"保存一次毁一个字"不会发生。
            match codepage_to_string(&bytes, cp) {
                Some(back) if back == text => Ok(bytes),
                _ => Err("some characters cannot be represented in this code page".into()),
            }
        }
    }
}

fn utf16(bytes: &[u8], little_endian: bool) -> String {
    let mut units: Vec<u16> = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0usize;
    while i + 1 < bytes.len() {
        let (a, b) = (bytes[i], bytes[i + 1]);
        units.push(if little_endian {
            u16::from_le_bytes([a, b])
        } else {
            u16::from_be_bytes([a, b])
        });
        i += 2;
    }
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// F2-8：`LoadError` 有稳定编号与文案键；参数按位置进 `Msg`；IO 原因挂在 `source` 上。
    #[test]
    fn load_errors_have_stable_code_key_and_args() {
        use pc_core::AppError;
        let e = LoadError::TooBig { bytes: 300, limit: 100 };
        assert_eq!(e.code(), "PC-E222");
        assert_eq!(e.message_key(), "err.load.too_big");
        assert_eq!(e.msg().args, vec!["300".to_string(), "100".to_string()]);
        let e = LoadError::DecodeChunk("bad".into());
        assert_eq!(e.code(), "PC-E223");
        assert_eq!(e.msg().key, "err.load.decode_chunk");
        assert_eq!(e.msg().args, vec!["bad".to_string()]);
        let e = LoadError::Io(pc_core::IoCause::new(&std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no such file",
        )));
        assert_eq!(e.code(), "PC-E221");
        assert_eq!(e.message_key(), "err.io");
        assert!(std::error::Error::source(&e).is_some());
        assert!(e.to_string().contains("not_found"));
    }

    #[test]
    fn plain_utf8_is_detected() {
        let l = decode("中文 abc\n".as_bytes());
        assert_eq!(l.encoding, Detected::Utf8);
        assert!(!l.degraded);
        assert_eq!(l.text, "中文 abc\n");
    }

    #[test]
    fn utf8_bom_is_stripped() {
        let mut v = vec![0xEF, 0xBB, 0xBF];
        v.extend_from_slice("abc".as_bytes());
        let l = decode(&v);
        assert_eq!(l.encoding, Detected::Utf8Bom);
        assert_eq!(l.text, "abc", "BOM 不能留在正文里");
    }

    #[test]
    fn utf16_le_with_bom_decodes() {
        let mut v = vec![0xFF, 0xFE];
        for u in "中\n".encode_utf16() {
            v.extend_from_slice(&u.to_le_bytes());
        }
        let l = decode(&v);
        assert_eq!(l.encoding, Detected::Utf16Le);
        assert_eq!(l.text, "中\n");
    }

    #[test]
    fn utf16_be_with_bom_decodes() {
        let mut v = vec![0xFE, 0xFF];
        for u in "中\n".encode_utf16() {
            v.extend_from_slice(&u.to_be_bytes());
        }
        let l = decode(&v);
        assert_eq!(l.encoding, Detected::Utf16Be);
        assert_eq!(l.text, "中\n");
    }

    /// GBK 的「中」是 D6 D0，不是合法 UTF-8 —— 走 936 正解，**不是 lossy**。
    ///
    /// 这条钉的是"不许出现 `�`"：旧实现用 `from_utf8_lossy`，两个字节会变成
    /// 两个 U+FFFD，用户看到的是"内容不同"，而真相是"这份文件是 GBK"。
    #[test]
    fn gbk_bytes_decode_exactly_not_lossily() {
        let l = decode(&[0xD6, 0xD0, 0xCE, 0xC4]); // 「中文」
        assert_eq!(l.encoding, Detected::Ansi);
        assert_eq!(l.text, "中文");
        assert!(!l.degraded);
        assert!(!l.text.contains('\u{FFFD}'), "不许出现替换字符");
        assert_eq!(l.codepage, Some(CP_GBK));
        assert!(l.encoding.is_guess(), "代码页是猜的，信息栏要说出来");
    }

    /// GBK 表示不了的字节交给 GB18030（它的超集）。
    /// 无 BOM 的 UTF-16 LE：`a\0b\0`。必须先于 UTF-8 判定，
    /// 否则会被当成"a、NUL、b、NUL"的合法 UTF-8。
    #[test]
    fn utf16le_without_bom_is_recognised() {
        let l = decode(&[0x61, 0x00, 0x62, 0x00, 0x0A, 0x00]);
        assert_eq!(l.encoding, Detected::Utf16LeNoBom);
        assert_eq!(l.text, "ab\n");
        assert!(!l.degraded);
    }

    /// 无 BOM 的 UTF-16 BE：`\0a\0b`。
    #[test]
    fn utf16be_without_bom_is_recognised() {
        let l = decode(&[0x00, 0x61, 0x00, 0x62]);
        assert_eq!(l.encoding, Detected::Utf16BeNoBom);
        assert_eq!(l.text, "ab");
    }

    /// 纯 ASCII 的 UTF-8 不能被误判成 UTF-16：长度是奇数，直接排除。
    #[test]
    fn plain_ascii_utf8_is_not_mistaken_for_utf16() {
        let l = decode(b"abc");
        assert_eq!(l.encoding, Detected::Utf8);
        assert_eq!(l.text, "abc");
    }

    /// 全零不是文本：两侧 0 都多，判据要求"另一侧很少"，所以不认。
    #[test]
    fn all_zero_bytes_are_not_utf16() {
        let l = decode(&[0x00, 0x00, 0x00, 0x00]);
        assert_ne!(l.encoding, Detected::Utf16Le);
        assert_ne!(l.encoding, Detected::Utf16Be);
    }

    #[test]
    fn four_byte_gb18030_sequence_falls_through_to_54936() {
        // 「😀」的 GB18030 编码是 4 字节：94 39 FC 36。
        let l = decode(&[0x94, 0x39, 0xFC, 0x36]);
        assert_eq!(l.encoding, Detected::Ansi);
        assert_eq!(l.text, "😀");
        assert_eq!(l.codepage, Some(CP_GB18030));
    }

    /// 两个代码页都不认：不给半份乱码，交给界面说"读不了"。
    #[test]
    fn undecodable_bytes_give_an_empty_text_and_no_codepage() {
        // 0x81 是 GBK 的引导字节、0x20 是空格 —— 组合非法。
        let l = decode(&[0x81, 0x20, 0xFF]);
        assert_eq!(l.encoding, Detected::Ansi);
        assert_eq!(l.codepage, None);
        assert_eq!(l.text, "", "解不了就别给内容");
    }

    /// **写回的原样**（N16）：解码 → 编码必须字节相同。
    ///
    /// 没有这一条，"打开 GBK 文件改一个字保存"会把整份文件悄悄转成 UTF-8。
    #[test]
    fn gbk_round_trips_byte_for_byte() {
        let raw = vec![0xD6, 0xD0, 0xCE, 0xC4, 0x0D, 0x0A, 0x61];
        let l = decode(&raw);
        let back = encode(&l.text, l.encoding, l.codepage).expect("能编回去");
        assert_eq!(back, raw);
    }

    #[test]
    fn utf8_and_utf16_round_trip_too() {
        let cases: Vec<(Vec<u8>, Detected)> = vec![
            ("中文\n".as_bytes().to_vec(), Detected::Utf8),
            (
                {
                    let mut v = vec![0xEF, 0xBB, 0xBF];
                    v.extend_from_slice("中文\n".as_bytes());
                    v
                },
                Detected::Utf8Bom,
            ),
            (
                {
                    let mut v = vec![0xFF, 0xFE];
                    for u in "中文\n".encode_utf16() {
                        v.extend_from_slice(&u.to_le_bytes());
                    }
                    v
                },
                Detected::Utf16Le,
            ),
            (
                {
                    let mut v = vec![0xFE, 0xFF];
                    for u in "中文\n".encode_utf16() {
                        v.extend_from_slice(&u.to_be_bytes());
                    }
                    v
                },
                Detected::Utf16Be,
            ),
        ];
        for (raw, want) in cases {
            let l = decode(&raw);
            assert_eq!(l.encoding, want);
            let back = encode(&l.text, l.encoding, l.codepage).expect("能编回去");
            assert_eq!(back, raw, "{want:?} 往返不一致");
        }
    }

    /// 目标代码页表示不了的字要**报错**，不许静默换成 `?`。
    #[test]
    fn encoding_refuses_characters_the_codepage_cannot_represent() {
        // 「😀」不在 GBK 里（GB18030 才有）。
        let e = encode("😀", Detected::Ansi, Some(CP_GBK));
        assert!(e.is_err(), "表示不了就要报错");
        // 换 GB18030 就能编。
        assert!(encode("😀", Detected::Ansi, Some(CP_GB18030)).is_ok());
    }

    #[test]
    fn empty_file_is_utf8() {
        let l = decode(&[]);
        assert_eq!(l.encoding, Detected::Utf8);
        assert_eq!(l.text, "");
        assert_eq!(l.bytes, 0);
    }

    #[test]
    fn crlf_survives_decoding() {
        // 解码只负责字节 → 字符，行尾一个字节都不许动（切行是 core 的事）。
        let l = decode(b"a\r\nb");
        assert_eq!(l.text, "a\r\nb");
    }

    #[test]
    fn missing_file_is_an_error_not_an_empty_string() {
        let e = load("d:/definitely/not/here.txt");
        assert!(matches!(e, Err(LoadError::Io(_))));
    }
}

// ⚠ 暂时关闭（2026-11-18）：这个 e2e 模块依赖 `pc_core::text::{align, Lines}`，
// 本仓只搬了 `chunk`（`carry_len`）——比较那一层还没搬。搬比较时把这两行改回
// `#[cfg(test)]` 即可，测试代码原样保留，不用重写。
// 其余 24 条（解码 / BOM / UTF-16 / ANSI / 切行）照常跑。
#[cfg(any())]
mod e2e {
    //! 跨层的端到端：真文件 → 解码 → 切行 → 对齐 → 统计。
    //!
    //! 放在平台层是因为它要真读盘；判定全在 `pc-core::text`。
    //! 这一条比"三个单元各自绿"更能说明"页面拿到的东西是对的"。

    use super::*;
    use pc_core::text::{align, AlignOptions, Lines, RowKind};

    fn tmp(name: &str, body: &[u8]) -> String {
        let p = std::env::temp_dir().join(name);
        let _ = std::fs::write(&p, body);
        p.to_string_lossy().to_string()
    }

    #[test]
    fn one_inserted_line_shows_up_as_right_only() {
        let l = tmp("pc_txt_e2e_l.txt", "a\nb\nc\n".as_bytes());
        let r = tmp("pc_txt_e2e_r.txt", "a\nX\nb\nc\n".as_bytes());

        let a = load(&l).expect("左侧要能读");
        let b = load(&r).expect("右侧要能读");
        let rows = align::align(
            &Lines::split(&a.text),
            &Lines::split(&b.text),
            &AlignOptions::default(),
        );

        assert_eq!(rows.rows.len(), 4);
        assert_eq!(rows.stats.only1, 1);
        assert_eq!(rows.stats.same, 3);
        // 关键：插入之后行号没有整体错位。
        assert_eq!(rows.rows[2].left_cell.file_no(), Some(2));
        assert_eq!(rows.rows[2].right_cell.file_no(), Some(3));
        assert_eq!(rows.rows[1].kind, RowKind::Only1);
    }

    #[test]
    fn crlf_vs_lf_is_a_real_difference_by_default() {
        let l = tmp("pc_txt_e2e_lf.txt", "a\nb\n".as_bytes());
        let r = tmp("pc_txt_e2e_crlf.txt", "a\r\nb\r\n".as_bytes());

        let a = load(&l).expect("能读");
        let b = load(&r).expect("能读");
        let rows = align::align(
            &Lines::split(&a.text),
            &Lines::split(&b.text),
            &AlignOptions::default(),
        );
        assert_eq!(rows.stats.changed, 2, "两行行尾都变了");

        // 开了忽略行尾就一模一样。
        let opt = AlignOptions {
            ignore_eol: true,
            ..AlignOptions::default()
        };
        let rows = align::align(&Lines::split(&a.text), &Lines::split(&b.text), &opt);
        assert_eq!(rows.stats.same, 2);
    }

    #[test]
    fn saving_without_changes_keeps_the_bytes() {
        // 「打开 → 不改 → 保存」必须一个字节都不变（N16 的判据）。
        let body = "中文\r\n混合\n行尾\r".as_bytes();
        let p = tmp("pc_txt_e2e_rt.txt", body);
        let loaded = load(&p).expect("能读");
        let back = Lines::split(&loaded.text).join();
        assert_eq!(back.as_bytes(), body);
    }

    // ---- 纯 CJK 的无 BOM UTF-16（W6）----
    //
    // 这一类文件**一个 0 字节都没有**（`中` = `2D 4E`），奇偶位 NUL 那套认不出。
    // 判据是两句话：这份读对了、且**真的 GBK 文件不被读错**——
    // 后者比前者重要：误判会让"打开 → 保存"把原文件写坏。

    fn utf16_bytes(text: &str, little: bool) -> Vec<u8> {
        let mut v = Vec::new();
        for u in text.encode_utf16() {
            let b = if little { u.to_le_bytes() } else { u.to_be_bytes() };
            v.extend_from_slice(&b);
        }
        v
    }

    fn gbk(text: &str) -> Vec<u8> {
        encode(text, Detected::Ansi, Some(CP_GBK)).expect("GBK 编得出来")
    }

    #[test]
    fn utf16le_pure_cjk_without_bom_is_recognised() {
        let src = "中文字符测试，没有 BOM。\n第二行也一样：汉字很多。";
        let l = decode(&utf16_bytes(src, true));
        assert_eq!(l.encoding, Detected::Utf16LeNoBom);
        assert_eq!(l.text, src);
        assert_eq!(l.codepage, None, "认成 UTF-16 就不该再带代码页");
    }

    #[test]
    fn utf16be_pure_cjk_without_bom_is_recognised() {
        let src = "中文字符测试，没有 BOM。\n第二行也一样：汉字很多。";
        let l = decode(&utf16_bytes(src, false));
        assert_eq!(l.encoding, Detected::Utf16BeNoBom);
        assert_eq!(l.text, src);
    }

    /// **刹车**：真 GBK 中文（纯汉字）不许被读成 UTF-16。
    #[test]
    fn gbk_chinese_is_not_mistaken_for_utf16() {
        let src = "中文测试，这是一行普通的中文。\n第二行也一样，都是汉字。";
        let l = decode(&gbk(src));
        assert_eq!(l.encoding, Detected::Ansi);
        assert_eq!(l.codepage, Some(CP_GBK));
        assert_eq!(l.text, src);
    }

    /// **刹车**：GBK 的"代码 + 中文注释"（ASCII 多）同样不许误判。
    #[test]
    fn gbk_with_code_comments_is_not_mistaken_for_utf16() {
        let src = "// 中文注释：把总数算出来\nint total = 0;\nreturn total;\n";
        let l = decode(&gbk(src));
        assert_eq!(l.encoding, Detected::Ansi);
        assert_eq!(l.text, src);
    }

    /// 纯汉字的一份 UTF-16 改一个字存回去，字节仍然一样（不会偷偷转成别的编码）。
    #[test]
    fn pure_cjk_utf16_round_trips_byte_for_byte() {
        let src = "第一行纯汉字\n第二行也是纯汉字";
        let raw = utf16_bytes(src, true);
        let l = decode(&raw);
        let back = encode(&l.text, l.encoding, l.codepage).expect("能编回去");
        assert_eq!(back, raw);
    }
}
