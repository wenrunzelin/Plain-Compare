//! 两侧文件的块行取数（[`ChunkSource`] 的真实现）。
//!
//! 2026-12-01 定：文本行表归文件载入模块管，对齐模块要"第 y 块的行"时只找这里。
//!
//! ## 毛刺
//!
//! 块边界会劈开一行：`BlockRead.head` 是本块第一段的**前半截**（上一块的尾巴），
//! `tail` 是本块末尾还没写完的半截。这里**把 head 拼回第一行**，`tail` 不拼
//! （它没有下文，拼了就是半行当整行）。跨两块的完整行由下一块的 head 拼出来。

use pc_core::cursor::Cursor;
use pc_core::gap::Side;
use pc_core::text::chunk_source::{ChunkRows, ChunkSource};
use pc_core::window::{Overlap, RowWindow};

use crate::text_read::{accept_read, BlockReader};

/// 每侧驻留几块（与 `pc-ui` 的 `RESIDENT_BLOCKS` 同值：当前 + 上 + 下 + 余量）。
const RESIDENT: usize = 4;

/// 两侧各一个读者 + 各自的驻留窗口。
///
/// **驻留只有一份**：行缓存在 `RowWindow` 里，本类型不再另记一份"哪些块在内存"。
/// `last_served` 只是"最近给出的块号"，给诊断与判据用。
pub struct TwoSideChunks {
    readers: [BlockReader; 2],
    chunk: u64,
    /// 两侧的驻留窗口（4 块 LRU）。
    win: [RowWindow; 2],
    /// 行数账（`accept_read` 要用它记"这一块贡献了几行"）。
    cursor: [Cursor; 2],
    last_served: [Option<u32>; 2],
}

impl TwoSideChunks {
    /// **块账推进**（2026-12-10）：读到"视图要的第 `target_row` 条"为止，
    /// 顺手把"这块几行、末尾敞没敞"记进**调用方的游标**。
    ///
    /// 为什么放进文件模块：视图层原来自己持有一份 `RowWindow` 才能推进
    /// （`shell.window[side]`），等于视图多扛了一件文件层的事。这里用自己的驻留窗口
    /// （`self.win`）就够了，视图只递一个游标进来——**账在游标上，窗口不外泄**。
    pub fn advance_census(
        &mut self,
        side: pc_core::gap::Side,
        cur: &mut pc_core::cursor::Cursor,
        target_row: usize,
    ) -> usize {
        let i = if side == pc_core::gap::Side::Left { 0 } else { 1 };
        crate::text_read::advance_to_row(&mut self.readers[i], &mut self.win[i], cur, target_row)
            .unwrap_or(0)
    }

    pub fn open(left_path: &str, right_path: &str, chunk: u64) -> Result<Self, String> {
        let left = BlockReader::open(left_path, chunk).map_err(|e| format!("left open: {e:?}"))?;
        let right = BlockReader::open(right_path, chunk).map_err(|e| format!("right open: {e:?}"))?;
        Ok(Self::new(left, right, chunk))
    }

    /// 用**现成的两个 reader** 建（会话里已经有 reader 时走这条，别为对齐再开一份句柄）。
    pub fn new(left: BlockReader, right: BlockReader, chunk: u64) -> Self {
        let (lb, rb) = (left.block_count(), right.block_count());
        Self {
            readers: [left, right],
            chunk,
            win: [RowWindow::new(RESIDENT), RowWindow::new(RESIDENT)],
            cursor: [Cursor::new(lb), Cursor::new(rb)],
            last_served: [None, None],
        }
    }

    fn slot(side: Side) -> usize {
        match side {
            Side::Left => 0,
            Side::Right => 1,
        }
    }

    /// 这一侧的读手（显示推进 / 跳块用）。
    ///
    /// **读者只有这一份**：显示、对齐、保存问的全是同一个 `BlockReader`。
    /// 曾经两处各开一个（只读页给对齐另开一对句柄），代价是"可编辑时两份各说各话"。
    pub fn reader_mut(&mut self, side: Side) -> &mut BlockReader {
        &mut self.readers[Self::slot(side)]
    }

    /// **换掉这一侧的读手**（文件在磁盘上变了 → 重开 → 拿新的进来）。
    ///
    /// 三样一起重置：读手、驻留窗口、游标的"每块几行"账。
    /// 只换读手不换账，下一块就会按旧内容记的行数算行号——文件已改，那笔账不成立。
    pub fn replace_reader(&mut self, side: Side, reader: BlockReader) {
        let slot = Self::slot(side);
        let blocks = reader.block_count();
        self.readers[slot] = reader;
        self.win[slot] = RowWindow::new(RESIDENT);
        self.cursor[slot] = Cursor::new(blocks);
        self.last_served[slot] = None;
    }

    /// 这一侧一共几块（1 起；0 = 空文件）。
    ///
    /// 与 [`ChunkSource::last_block`] 同源，这里给"不需要 `ChunkSource` 在作用域里"的
    /// 调用方用（`pc-ui` 的跳转/地址）。
    /// 一块多少字节（**导航条按字节刻度**要用它把"行首偏移"折回全局字节）。
    ///
    /// 块是严格按字节切的正方形格子，所以 `(块号-1) * 本值 + 块内偏移` 就是全局字节——
    /// 这也是地址/百分比同源的根据。
    pub fn chunk_bytes(&self) -> u64 {
        self.chunk.max(1)
    }

    pub fn block_count(&self, side: Side) -> u32 {
        self.last_block(side)
    }
}

impl ChunkSource for TwoSideChunks {
    fn total_bytes(&self, side: Side) -> u64 {
        self.readers[Self::slot(side)].total_bytes()
    }

    fn total_blocks(&self, side: Side, chunk: u64) -> u32 {
        let bytes = self.readers[Self::slot(side)].total_bytes();
        if bytes == 0 {
            0
        } else {
            bytes.div_ceil(chunk.max(1)) as u32
        }
    }

    fn block_rows(&mut self, side: Side, y: u32) -> Result<ChunkRows, String> {
        let slot = Self::slot(side);
        let y = y.max(1);
        let chunk = self.chunk;
        let total = self.total_blocks(side, chunk);
        let idx = (y - 1) as usize;

        // **越过末块 = 这一侧没有这一块的行**，不是错误。
        // 两侧文件长短不同时，对齐要一直铺到**长的那侧**末尾：短的那侧超过末块
        // 就必须给"空块"（0 行），否则 `ensure` 会在短的那侧末尾报错中断——
        // 症状是"表只补到短文件的块数，滚过去窗口不动"（2026-12-06 实测）。
        if y > total.max(1) {
            return Ok(ChunkRows {
                block: y,
                last: true,
                rows: std::rc::Rc::new(Vec::new()),
                starts: Vec::new(),
                eols: Vec::new(),
                segs: Vec::new(),
                is_segment: false,
                overlap: Default::default(),
                had_bom: false,
            });
        }

        // **跳读补尾**：毛刺池要"上一块的尾半句"才能拼出跨块行。直接读第 y 块时
        // 池里是空的，首行会退化成半行——所以先把 y-1 读进来（顺带进缓存）。
        // 顺序读时这一块早就在窗口里，这行直接跳过。
        if y > 1 && self.win[slot].lines_of(idx - 1).is_none() {
            let prev = self.readers[slot]
                .read_at(idx - 1)
                .map_err(|e| format!("prefetch block {}: {e:?}", y - 1))?;
            accept_read(&mut self.win[slot], prev, &mut self.cursor[slot]);
        }

        // **缓存命中就不读盘**：`RowWindow` 里已经有这一块的行，直接用。
        // 毛刺在 `accept` 里就结算完了（跨块行拼成一行），所以这里拿到的都是完整行。
        if self.win[slot].lines_of(idx).is_none() {
            let b = self.readers[slot]
                .read_at(idx)
                .map_err(|e| format!("read block {y}: {e:?}"))?;
            if std::env::var("PC_BLOCK_TRACE").is_ok() {
                eprintln!(
                    "[block] read y={} disk_rows={} head={:?} tail={:?}",
                    y, b.rows.len(), b.head, b.tail.is_some()
                );
            }
            accept_read(&mut self.win[slot], b, &mut self.cursor[slot]);
        }

        let rows_rc = self.win[slot]
            .rows_rc(idx)
            .ok_or_else(|| format!("block {y} is not in the window cache"))?;
        let rows = rows_rc.as_slice();
        let overlap = self.win[slot]
            .overlap_of(idx)
            .cloned()
            .unwrap_or_else(Overlap::default);

        let is_segment = rows.iter().any(|r| r.is_long_segment());
        if std::env::var("PC_BLOCK_TRACE").is_ok() {
            eprintln!(
                "[block] side={:?} y={} rows={} total={} first_len={} first_kind={:?} last_len={} last_kind={:?}",
                side, y, rows.len(), total,
                rows.first().map(|r| r.text.len()).unwrap_or(0),
                rows.first().map(|r| r.kind),
                rows.last().map(|r| r.text.len()).unwrap_or(0),
                rows.last().map(|r| r.kind)
            );
        }
        self.last_served[slot] = Some(y);

        Ok(ChunkRows {
            block: y,
            rows: rows_rc.clone(),
            starts: rows.iter().map(|r| r.origin).collect(),
            last: y >= total,
            is_segment,
            overlap,
            eols: rows.iter().map(|r| r.eol).collect(),
            segs: rows
                .iter()
                .map(|r| match r.kind {
                    pc_core::window::RowKind::LongLine { head_cut, tail_cut } => {
                        (head_cut, tail_cut)
                    }
                    _ => (false, false),
                })
                .collect(),
            had_bom: matches!(
                self.readers[slot].encoding(),
                crate::text_load::Detected::Utf8Bom
                    | crate::text_load::Detected::Utf16Le
                    | crate::text_load::Detected::Utf16Be
            ),
        })
    }

    fn last_block(&self, side: Side) -> u32 {
        let bytes = self.readers[Self::slot(side)].total_bytes();
        if bytes == 0 {
            0
        } else {
            bytes.div_ceil(self.chunk.max(1)) as u32
        }
    }

    fn last_served(&self, side: Side) -> Option<u32> {
        self.last_served[Self::slot(side)]
    }

    fn has_block(&self, side: Side, y: u32) -> bool {
        let y = y.max(1);
        self.win[Self::slot(side)]
            .lines_of((y - 1) as usize)
            .is_some()
    }

    fn raw_bytes(&mut self, side: Side, y: u32) -> Result<Vec<u8>, String> {
        let y = y.max(1);
        self.readers[Self::slot(side)]
            .read_raw((y - 1) as usize)
            .map_err(|e| format!("read raw bytes of block {y}: {e:?}"))
    }

    fn encoding_key(&self, side: Side) -> &'static str {
        self.readers[Self::slot(side)].encoding().key()
    }

    fn read_rows(&self, side: Side) -> usize {
        self.win[Self::slot(side)].read_rows()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn tmp(name: &str, body: &[u8]) -> String {
        let p = std::env::temp_dir().join(format!("pc_twoside_{name}.txt"));
        let mut f = std::fs::File::create(&p).unwrap();
        f.write_all(body).unwrap();
        p.to_string_lossy().to_string()
    }

    #[test]
    fn reads_lines_and_line_starts() {
        let l = tmp("a", b"aaa\nbbb\nccc\n");
        let r = tmp("b", b"xxx\nyyy\nzzz\n");
        let mut t = TwoSideChunks::open(&l, &r, 4096).unwrap();
        let b = t.block_rows(Side::Left, 1).unwrap();
        assert_eq!(b.rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), vec!["aaa", "bbb", "ccc"]);
        assert_eq!(b.starts, vec![0, 4, 8], "行首字节：0/4/8");
        assert!(b.last);
    }

    /// 块边界劈开一行：**上一块尾半句 + 本块首段** 拼成完整行。
    #[test]
    fn a_line_split_across_two_blocks_is_joined() {
        // 每块 8 字节：`aaa\nbbbb` | `bb\nccc\n`
        // 块 1：rows=["aaa"]、tail="bbbb"；块 2：head="bb"、rows=["ccc"]
        // 跨块行 = "bbbb" + "bb" = "bbbbbb"
        let l = tmp("c", b"aaa\nbbbbbb\nccc\n");
        let r = tmp("d", b"aaa\nbbbbbb\nccc\n");
        let mut t = TwoSideChunks::open(&l, &r, 8).unwrap();
        let b1 = t.block_rows(Side::Left, 1).unwrap();
        assert_eq!(b1.rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), vec!["aaa"], "首块只出完整行");
        let b2 = t.block_rows(Side::Left, 2).unwrap();
        assert_eq!(b2.rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), vec!["bbbbbb", "ccc"], "跨块行拼成一行");
    }

    /// **跳读**：不先读第 1 块，直接读第 2 块——跨块行仍要拼出来。
    ///
    /// 这是导航条跳转的路径。`read_at` 会重置接续状态，不补读上一块的话
    /// 首行就会退化成半行。
    #[test]
    fn jumping_to_a_block_still_joins_the_split_line() {
        let l = tmp("g", b"aaa\nbbbbbb\nccc\n");
        let r = tmp("h", b"aaa\nbbbbbb\nccc\n");
        let mut t = TwoSideChunks::open(&l, &r, 8).unwrap();
        let b2 = t.block_rows(Side::Left, 2).unwrap();
        assert_eq!(b2.rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), vec!["bbbbbb", "ccc"], "跳读也要拼出跨块行");
    }

    /// **两条载入路径必须切出同样的行**（`text_load::load` 全量 vs `BlockReader` 流式）。
    ///
    /// 它们的编码判定本来就同源（都用 `probe` + `decode_as`），差别只在
    /// "保留原文的 `\r\n`" 与 "切行时去掉 `\r`"——所以**比行，不比原文**。
    /// 这条守的是：CRLF / 无尾换行 / UTF-8 BOM 三种情况下，两条路径行数一致。
    #[test]
    fn full_load_and_chunked_reader_split_the_same_lines() {
        use pc_core::text::Lines;
        for (name, body) in [
            ("crlf", &b"a\r\nb\r\nc\r\n"[..]),
            ("no_tail_nl", &b"a\nb\nc"[..]),
            ("bom", &[&[0xEF, 0xBB, 0xBF][..], b"a\nb\n"].concat()[..]),
        ] {
            let p = tmp(&format!("agree_{name}"), body);
            let full = crate::text_load::load(&p).unwrap();
            let full_lines = Lines::split(&full.text);
            let expect: Vec<String> = (0..full_lines.len())
                .map(|i| full_lines.get(i).unwrap().text.clone())
                .collect();

            let mut r = super::BlockReader::open(&p, 1 << 20).unwrap();
            let b = r.read_at(0).unwrap();
            let got: Vec<String> = b.rows.iter().map(|x| x.text.clone()).collect();
            assert_eq!(got, expect, "{name}: 两条路径切出的行必须一致");
        }
    }

    /// 行尾、BOM、累计读、编码键——四项都要能报出来（保存与判据要用）。
    #[test]
    fn eols_bom_read_rows_and_encoding_are_reported() {
        use pc_core::eol::Eol;
        let p = tmp("meta", b"a\r\nb\n");
        let mut t = TwoSideChunks::open(&p, &p, 1 << 20).unwrap();
        let b = t.block_rows(Side::Left, 1).unwrap();
        assert_eq!(b.eols, vec![Eol::CrLf, Eol::Lf], "每行的行尾要带上");
        assert!(!b.had_bom);
        assert_eq!(t.read_rows(Side::Left), 2, "累计读行数要记");
        assert_eq!(t.encoding_key(Side::Left), "utf8");
    }

    /// 带 BOM 的文件要报 `had_bom`，且行首的 BOM 不能留在文本里。
    #[test]
    fn bom_is_reported_and_stripped() {
        let p = tmp("bomset", &[&[0xEF, 0xBB, 0xBF][..], b"a\nb\n"].concat());
        let mut t = TwoSideChunks::open(&p, &p, 1 << 20).unwrap();
        let b = t.block_rows(Side::Left, 1).unwrap();
        assert!(b.had_bom, "要报出带 BOM");
        assert_eq!(b.rows[0].text, "a", "BOM 不能留在正文里");
    }

    /// `segs` 必须与 `lines` **等长**：调用方按同一套下标取段标记。
    ///
    /// 真实段标记（巨行截出的半句）不好在小夹具里造出来（要一行大于整块），
    /// 这里守的是"等长"这条契约——不等长会在取值时静默错位。
    #[test]
    fn segs_have_the_same_length_as_lines() {
        let p = tmp("seg", b"aa\nbb\ncc\ndd\n");
        let mut t = TwoSideChunks::open(&p, &p, 4).unwrap();
        for y in 1..=t.last_block(Side::Left) {
            let c = t.block_rows(Side::Left, y).unwrap();
            assert_eq!(c.segs.len(), c.len(), "第 {y} 块");
            assert_eq!(c.eols.len(), c.len(), "第 {y} 块");
        }
    }

    /// "这块加载过没"只查驻留，**不为了问一句去读一块**。
    #[test]
    fn has_block_reflects_residency_without_reading() {
        let p = tmp("hb", b"a\nb\nc\nd\n");
        let mut t = TwoSideChunks::open(&p, &p, 4).unwrap();
        assert!(!t.has_block(Side::Left, 1), "还没读过");
        assert_eq!(t.read_rows(Side::Left), 0, "问一句不该读盘");
        let _ = t.block_rows(Side::Left, 1).unwrap();
        assert!(t.has_block(Side::Left, 1), "读过之后就在了");
    }

    /// 原始字节 = 文件那一段，**不解码**（保存要按它原样搬）。
    #[test]
    fn raw_bytes_are_the_original_slice() {
        let p = tmp("rb", b"aaa\nbbb\nccc\n");
        let mut t = TwoSideChunks::open(&p, &p, 8).unwrap();
        assert_eq!(t.raw_bytes(Side::Left, 1).unwrap(), b"aaa\nbbb\n");
    }

    /// **同一块第二次要必须是缓存命中**（不读盘）：`read_rows` 不再增长。
    #[test]
    fn the_same_block_is_served_from_cache() {
        let p = tmp("cache", b"a\nb\nc\nd\n");
        let mut t = TwoSideChunks::open(&p, &p, 4).unwrap();
        let _ = t.block_rows(Side::Left, 1).unwrap();
        let first = t.read_rows(Side::Left);
        assert!(first > 0, "第一次要真读");
        let _ = t.block_rows(Side::Left, 1).unwrap();
        assert_eq!(t.read_rows(Side::Left), first, "第二次必须命中缓存，不再读盘");
    }

    #[test]
    fn resident_is_per_side() {
        let l = tmp("e", b"1\n2\n3\n4\n5\n");
        let r = tmp("f", b"1\n2\n3\n4\n5\n");
        let mut t = TwoSideChunks::open(&l, &r, 4).unwrap();
        let _ = t.block_rows(Side::Left, 2);
        let _ = t.block_rows(Side::Right, 1);
        assert_eq!(t.last_served(Side::Left), Some(2));
        assert_eq!(t.last_served(Side::Right), Some(1));
    }
}
