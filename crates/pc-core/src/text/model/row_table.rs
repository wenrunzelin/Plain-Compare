//! **文本行表**：只存"读文件的结果"。
//!
//! **未接入**：接入时替换 `pc-ui/src/text/edit_core.rs` 的 `Row`（那张表里
//! `deleted` / `dirty` / `new` / `k` / `anchor` 都要进脏行表或撤销栈，见设计文档）。

use crate::text::{Eol, RowAddr};

/// 巨行的一段：这一段结尾是不是行尾。
///
/// 与"这一行是巨行的一段"合成一个 `Option`——不是巨行就根本没有这两个 bit。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seg {
    /// `true` = 这一段后面还有段（这一段的结尾不是行尾）。
    pub tail: bool,
}

/// 文件里的一行。
///
/// **没有"缺行"这个概念**——缺行是"对侧有、这一侧没有"，由对齐表造。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// 出身（读入时确定）。
    ///
    /// ⚠ **待统一**：复用的 [`RowAddr::Blocked`] 里 `row` 现在是**块内行号（0 起）**，
    /// 而 2026-11-29 的结论是"行上存**全局行号**、显示直接用、不查块表"。
    /// 接入前必须二选一：把 `Blocked.row` 改成全局行号，或行只记 `File(n)`、块内偏移另算。
    /// **不照抄旧语义**是这张表的前提——照抄了，"显示要查块表"那道绕路就又回来了。
    pub addr: RowAddr,
    /// 内容（不含行尾）。
    pub text: String,
    /// 这一行的行尾。
    pub eol: Eol,
    /// 巨行分段。
    pub seg: Option<Seg>,
}

/// 一块的起点。**进度是块的属性，不是行的属性**（同一块所有行共享一个值）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockMeta {
    /// 这一块开始时的已读比例，`0..=99`。
    ///
    /// **流式读的天花板是 99%**：100% 只留给"全文载入"，两者不能混用。
    pub start_pct: u8,
    /// 这一块第一行是文件第几行。
    pub start_line: u32,
    /// 块在文件里的起始字节（重读 / 保存定位）。
    pub start_byte: u64,
}

impl BlockMeta {
    pub fn new(start_pct: u8, start_line: u32, start_byte: u64) -> Self {
        debug_assert!(
            start_pct <= 99,
            "流式进度天花板是 99%：100% 只留给全文载入"
        );
        Self {
            start_pct,
            start_line,
            start_byte,
        }
    }
}

/// 载入形态：**载入时确定，不从别处反推**。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Load {
    /// 全文载入（一次读完）。
    Whole,
    /// 按块读。
    Chunked { blocks: Vec<BlockMeta> },
}

/// 一整个文件的文本行表。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowTable {
    pub load: Load,
    pub rows: Vec<Row>,
    /// 新行 / 插入行用哪个行尾。
    pub eol_default: Eol,
}

impl RowTable {
    pub fn whole(rows: Vec<Row>, eol_default: Eol) -> Self {
        Self {
            load: Load::Whole,
            rows,
            eol_default,
        }
    }

    pub fn chunked(blocks: Vec<BlockMeta>, rows: Vec<Row>, eol_default: Eol) -> Self {
        debug_assert!(!blocks.is_empty(), "分块载入至少要有一块");
        Self {
            load: Load::Chunked { blocks },
            rows,
            eol_default,
        }
    }

    /// 空文件：**1 个空行**，不是 0 行——光标要有地方站，显示行号是 1。
    pub fn empty_file(eol_default: Eol) -> Self {
        Self {
            load: Load::Whole,
            rows: vec![Row {
                addr: RowAddr::line(1),
                text: String::new(),
                eol: Eol::None,
                seg: None,
            }],
            eol_default,
        }
    }

    /// 全文载入？唯一判据是 `load`——不要从进度或行数去猜。
    pub fn is_whole(&self) -> bool {
        matches!(self.load, Load::Whole)
    }

    /// 分块的块表（全文载入时为空）。
    pub fn blocks(&self) -> &[BlockMeta] {
        match &self.load {
            Load::Whole => &[],
            Load::Chunked { blocks } => blocks,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_file_is_one_empty_row_not_zero() {
        let t = RowTable::empty_file(Eol::Lf);
        assert_eq!(t.rows.len(), 1);
        assert_eq!(t.rows[0].text, "");
        assert_eq!(t.rows[0].addr, RowAddr::line(1));
        assert!(t.is_whole());
    }

    #[test]
    fn load_is_the_only_way_to_tell_whole_from_chunked() {
        let whole = RowTable::whole(Vec::new(), Eol::Lf);
        assert!(whole.is_whole());
        assert!(whole.blocks().is_empty());

        let chunked = RowTable::chunked(
            vec![BlockMeta::new(0, 1, 0), BlockMeta::new(37, 5001, 3_000_000)],
            Vec::new(),
            Eol::Lf,
        );
        assert!(!chunked.is_whole());
        assert_eq!(chunked.blocks().len(), 2);
    }

    #[test]
    #[should_panic(expected = "天花板")]
    fn streaming_progress_never_reaches_100() {
        // 100% 是全文载入的专属标记，块不能占它。
        BlockMeta::new(100, 1, 0);
    }
}
