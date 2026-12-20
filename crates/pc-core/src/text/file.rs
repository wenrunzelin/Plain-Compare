//! **文件事实的构造**（文件模块内部功能块；纯函数，不做 IO）。
//!
//! 事实只来自两处：
//! - IO 侧判定出来的元信息（编码 / BOM / 字节数 / 只读 / mtime / 路径 / 插件）；
//! - 切好行的 `Lines`（行数、行尾汇总）。
//!
//! 逐行行尾、正文、当前行数、脏行数、对齐统计**一律不进这里**——它们各有权威。
//! 这样"小本子"退化成这些事实的缓存，不再是第二个数据源。

use crate::text::contract::{Eol, FileFacts, FileMeta};
use crate::text::lines::Lines;

/// 由行表 + 打开时的元信息造一份事实。
///
/// `lines` 是**打开时**那一份；编辑之后的"现在几行"问编辑层，这里永远报原始行数。
pub fn facts_from_lines(lines: &Lines, meta: FileMeta) -> FileFacts {
    let mut lf = 0u32;
    let mut crlf = 0u32;
    let mut cr = 0u32;
    let mut none = 0u32;
    for line in &lines.lines {
        match line.eol {
            Eol::Lf => lf += 1,
            Eol::CrLf => crlf += 1,
            Eol::Cr => cr += 1,
            Eol::None => none += 1,
        }
    }
    // 汇总只放**出现过的**行尾，`None` 保留（它表示"末行没有换行符"）。
    let mut eol_summary = Vec::with_capacity(4);
    for (e, n) in [(Eol::Lf, lf), (Eol::CrLf, crlf), (Eol::Cr, cr), (Eol::None, none)] {
        if n > 0 {
            eol_summary.push((e, n));
        }
    }
    FileFacts {
        path: meta.path,
        plugin: meta.plugin,
        bytes: meta.bytes,
        lines: lines.lines.len() as u32,
        encoding: meta.encoding,
        has_bom: meta.has_bom,
        codepage: meta.codepage,
        eol_summary,
        readonly: meta.readonly,
        mtime_ns: meta.mtime_ns,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::contract::Encoding;

    fn meta() -> FileMeta {
        FileMeta {
            path: "a.txt".into(),
            plugin: "text".into(),
            bytes: 42,
            encoding: Encoding::Utf8,
            ..Default::default()
        }
    }

    /// 行数与行尾汇总来自行表；逐行行尾**不在**事实里。
    #[test]
    fn counts_lines_and_summarises_eols() {
        let l = Lines::split("a\r\nb\nc\rd");
        let f = facts_from_lines(&l, meta());
        assert_eq!(f.lines, 4);
        // 汇总顺序固定 Lf → CrLf → Cr → None；并列时取先出现的那个（可预期，别随哈希序变）。
        assert_eq!(f.dominant(), Eol::Lf);
        assert!(f.is_mixed(), "三种行尾混排");
        assert_eq!(f.bytes, 42);
        assert_eq!(f.encoding, Encoding::Utf8);
    }

    /// 单一 LF + 末行无换行：**不算混合**（`None` 不参与判断）。
    #[test]
    fn trailing_none_is_not_mixed() {
        let l = Lines::split("a\nb");
        let f = facts_from_lines(&l, meta());
        assert!(!f.is_mixed());
        assert_eq!(f.dominant(), Eol::Lf);
        assert_eq!(f.eol_summary, vec![(Eol::Lf, 1), (Eol::None, 1)]);
    }

    /// 空文件：0 行、没有主导行尾。
    #[test]
    fn empty_file_has_no_dominant() {
        let l = Lines::split("");
        let f = facts_from_lines(&l, meta());
        assert_eq!(f.lines, 0);
        assert_eq!(f.dominant(), Eol::None);
        assert!(!f.is_mixed());
    }

    /// 编码键名稳定（dump 与语言表都靠它）。
    #[test]
    fn encoding_keys_are_stable() {
        assert_eq!(Encoding::Utf8Bom.key(), "utf8_bom");
        assert_eq!(Encoding::Utf16LeNoBom.key(), "utf16le_nobom");
        assert_eq!(Encoding::Ansi.key(), "ansi");
    }
}
