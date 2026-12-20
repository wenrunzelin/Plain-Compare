//! 行尾（`\n` / `\r\n` / `\r` / 无）。
//!
//! 放在顶层而不是 `text` 里：`window::Row` 也要带行尾，而 `text` 依赖 `window`——
//! 放 `text` 会成环。

/// 行尾。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Eol {
    /// 没有行尾：只可能出现在最后一行（文件末尾没有换行符）。
    None,
    /// `\n`（Unix）。
    Lf,
    /// `\r\n`（Windows / PC）。
    CrLf,
    /// `\r`（老 Mac / 某些导出工具的裸回车）。
    Cr,
}

impl Eol {
    /// 这个行尾的实际字节。`None` 是空串。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
            Self::Cr => "\r",
        }
    }

    /// 稳定键名（进 dump 与日志）。
    pub const fn key(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Lf => "lf",
            Self::CrLf => "crlf",
            Self::Cr => "cr",
        }
    }

    /// 界面上的短标签用的**键名后缀**，文案在语言表里（core 不拼句子）。
    pub const fn is_break(self) -> bool {
        !matches!(self, Self::None)
    }
}

