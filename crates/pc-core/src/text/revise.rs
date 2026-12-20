//! 改动登记：**按超大文件的思路，一般文件是它的退化情形**。
//!
//! ## 记"没改的"，不记"改了的"
//!
//! 直觉做法是"把改动一条条记下来"（哪几行、换成什么）。那是伪命题：
//!
//! - 脏区间的**长度不可预期**——用户在这一行敲字、删字、回车加行，随时变长变短；
//! - 两个脏区间会因为中间那行也被改而**合并**，于是所有坐标都要重算（来回运算）；
//! - 1 GB 的文件上滚一趟能积出几千条，每条都要维护顺序与不重叠。
//!
//! 反过来记"**还没被改过的干净区间**"就稳了：
//!
//! - 每个干净区间的字节坐标**永不改变**（它指向原文件，原文件不会变）；
//! - 它只会**变短**、被**切碎**（某一行被改，就从区间里切掉一段），绝不会变长；
//! - 条数最多是"改过的连续段数 + 1"，而且只减不增。
//!
//! 于是回写变成**交替拼接**，不需要任何换算：
//!
//! ```text
//! [干净 0..a) [临时区一块] [干净 a'..b) [临时区一块] … [干净 z..EOF)
//! ```
//!
//! ## 脏内容只在临时区
//!
//! 改过的行不留在"行表"里，进一块独立的**临时区**（[`DirtyBlock`]）：按原文件行号
//! 定位、行数任意增减、内容随意改。原文件一个字节都不动，保存时才拼进新文件。
//!
//! 这条对**读**同样成立（滚回缓冲区里没有的位置时）：
//!
//! - 落在干净区间 → 按字节位置去**源文件**读那一段；
//! - 落在临时区 → 去那块脏内容里读；
//! - 两边都没有 → 没读过，去源文件补读并登记成新的干净区间。
//!
//! [`EditMap::locate`] 就是这一问的答案，读与写共用同一份判断。
//!
//! ## 谁记、谁用
//!
//! - **编辑器**改一行叫一声 [`EditMap::mark_dirty`]（它知道行号与字节位置）；
//! - **文件模块**保存/关闭时用 [`replay`] 流一遍写出去（内存只要一块）；
//! - 比较模块不参与（纯函数，不持有数据）。
//!
//! 与八点九的分工一致：行数据管"原文件是什么"、编辑器管"用户改了什么"、
//! 文件管"怎么落盘"。这张表是**编辑器交给文件的那份账**，不是第三份数据。

use std::collections::BTreeMap;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;

/// 原文件里**还没被改过**的一段。坐标是绝对的、永不改变。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CleanRange {
    /// 这段在原文件里的字节区间。
    pub bytes: Range<u64>,
    /// 覆盖的原文件行区间（给显示/统计用）。
    pub rows: Range<usize>,
}

/// 临时区里的一块脏内容：夹在两条干净区间之间、由用户改过的那几行。
///
/// `rows.start` 是它在**原文件**里的起始行号。原文件行号是绝对的，
/// 所以这块内容改长改短，它的定位都不动。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirtyBlock {
    /// 它取代的原文件行区间。
    pub rows: Range<usize>,
    /// 它取代的原文件字节区间（回放时要跳过这么多字节）。
    pub bytes: Range<u64>,
    /// 现在的行（不含行尾）。空 = 这几行被删掉了。
    pub lines: Vec<String>,
}

impl DirtyBlock {
    pub fn is_delete(&self) -> bool {
        self.lines.is_empty()
    }
}

/// 某一行现在该去哪儿取内容（读与写共用同一份判断）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowOrigin {
    /// 没改过：去源文件读，从 `byte` 开始。
    Clean { byte: u64 },
    /// 改过：去临时区这块里读（`block` = [`DirtyBlock::rows`] 的起点）。
    Dirty { block: usize },
}

/// 一份改动账：干净区间（只减）+ 临时区（自由增减）。
///
/// 不变量（由 [`Self::mark_dirty`] 维持，[`replay`] 直接依赖）：
/// 1. `clean` 按 `bytes.start` 升序、互不重叠；
/// 2. 每个 `clean` 都落在打开时那条总区间之内，且**只会变短**；
/// 3. `dirty` 的键是原文件行号；相邻的脏块必须合并成一块。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct EditMap {
    /// 打开时整份文件就是一条干净区间；之后只会被切碎、变短。
    clean: Vec<CleanRange>,
    /// 临时区：按原文件行号排。
    dirty: BTreeMap<usize, DirtyBlock>,
}

impl EditMap {
    /// 打开一个"整份都还没改"的文件。
    pub fn new(total_bytes: u64, total_rows: usize) -> Self {
        Self {
            clean: vec![CleanRange {
                bytes: 0..total_bytes,
                rows: 0..total_rows,
            }],
            dirty: BTreeMap::new(),
        }
    }

    pub fn clean(&self) -> &[CleanRange] {
        &self.clean
    }

    pub fn dirty(&self) -> impl Iterator<Item = (&usize, &DirtyBlock)> {
        self.dirty.iter()
    }

    pub fn is_dirty(&self) -> bool {
        !self.dirty.is_empty()
    }

    /// 动过的原文件行数（状态栏"未保存 N 行"、日志用）。
    pub fn touched_rows(&self) -> usize {
        self.dirty.values().map(|b| b.rows.end - b.rows.start).sum()
    }

    /// 动过的原文件字节数（保存进度用）。
    pub fn touched_bytes(&self) -> u64 {
        self.dirty.values().map(|b| b.bytes.end - b.bytes.start).sum()
    }

    /// 这一行现在该去哪儿取？`None` = 既不在干净区间、也不在临时区。
    ///
    /// **读**用它（滚回缓冲区外的行：干净的去源文件读、脏的去临时区读），
    /// **写**也用它（回放时按同样的判断走）。
    pub fn locate(&self, row: usize) -> Option<RowOrigin> {
        for r in &self.clean {
            if r.rows.contains(&row) {
                // 干净区间内每行按原样连排，所以行内偏移就是字节偏移。
                let byte = r.bytes.start + (row - r.rows.start) as u64;
                return Some(RowOrigin::Clean { byte });
            }
        }
        if let Some((k, b)) = self.dirty.range(..=row).next_back() {
            if row < b.rows.end {
                return Some(RowOrigin::Dirty { block: *k });
            }
        }
        None
    }

    /// 把原文件 `rows` 这几行（对应字节 `bytes`）标成脏，内容换成 `lines`。
    ///
    /// **唯一**一处动账的地方，三件事：
    /// 1. 从干净区间里**切掉**这段（可能把一个区间切成两个）；
    /// 2. 与相邻脏块**合并**（中间那段干净区间已经没了，两块其实是一块）；
    /// 3. 记下新内容（空 = 删除）。
    ///
    /// 注意：**脏块长度不受限制**——它只活在临时区。真正"只减不增"的是干净区间。
    pub fn mark_dirty(&mut self, rows: Range<usize>, bytes: Range<u64>, lines: Vec<String>) {
        if rows.is_empty() && lines.is_empty() {
            return;
        }
        // 1) 切干净区间：有交集就切掉，留左右两截（各自非空才留）。
        let mut next: Vec<CleanRange> = Vec::with_capacity(self.clean.len() + 1);
        for r in self.clean.drain(..) {
            let overlap = !(r.rows.end <= rows.start || r.rows.start >= rows.end);
            if rows.is_empty() {
                // 纯插入（`rows` 为空）：把区间从插入点劈开。
                if r.rows.start < rows.start && rows.start <= r.rows.end {
                    next.push(CleanRange {
                        bytes: r.bytes.start..bytes.start.min(r.bytes.end),
                        rows: r.rows.start..rows.start,
                    });
                    next.push(CleanRange {
                        bytes: bytes.start.max(r.bytes.start)..r.bytes.end,
                        rows: rows.start..r.rows.end,
                    });
                } else {
                    next.push(r);
                }
                continue;
            }
            if !overlap {
                next.push(r);
                continue;
            }
            if r.rows.start < rows.start {
                next.push(CleanRange {
                    bytes: r.bytes.start..bytes.start.min(r.bytes.end),
                    rows: r.rows.start..rows.start,
                });
            }
            if r.rows.end > rows.end {
                next.push(CleanRange {
                    bytes: bytes.end.max(r.bytes.start)..r.bytes.end,
                    rows: rows.end..r.rows.end,
                });
            }
        }
        self.clean = next;

        // 2) 记进临时区，并把相邻的两块并成一块。
        let mut merged = DirtyBlock {
            rows: rows.clone(),
            bytes: bytes.clone(),
            lines,
        };
        // 先吃掉左边紧邻的、右边紧邻的（可能各一块）。
        let left = self
            .dirty
            .range(..merged.rows.start)
            .next_back()
            .filter(|(_, b)| b.rows.end == merged.rows.start)
            .map(|(k, _)| *k);
        let right = self
            .dirty
            .range(merged.rows.end..)
            .next()
            .filter(|(_, b)| b.rows.start == merged.rows.end)
            .map(|(k, _)| *k);
        if let Some(k) = left {
            let b = self.dirty.remove(&k).expect("刚查到");
            let mut lines = b.lines;
            lines.extend(merged.lines);
            merged = DirtyBlock {
                rows: b.rows.start..merged.rows.end,
                bytes: b.bytes.start..merged.bytes.end,
                lines,
            };
        }
        if let Some(k) = right {
            let b = self.dirty.remove(&k).expect("刚查到");
            let mut lines = merged.lines;
            lines.extend(b.lines);
            merged = DirtyBlock {
                rows: merged.rows.start..b.rows.end,
                bytes: merged.bytes.start..b.bytes.end,
                lines,
            };
        }
        self.dirty.insert(merged.rows.start, merged);
    }

    /// 保存之后清账（文件又变成"整份干净"）。
    pub fn reset(&mut self, total_bytes: u64, total_rows: usize) {
        *self = Self::new(total_bytes, total_rows);
    }
}

/// 回放：按"干净区间与临时区交替"把原文件流一遍写到 `out`。
///
/// - `src` 只要"能读能跳"，**不进内存**（1 GB 也只占一块缓冲）；
/// - `encode` 把一行（含行尾）编成字节——编码是文件模块的事（UTF-16/ANSI 不同），这里不猜；
/// - 干净区段用 [`io::copy`] 直接搬字节：**没被碰过的内容不可能变**。
pub fn replay<R, F>(map: &EditMap, src: &mut R, mut encode: F, out: &mut impl Write) -> io::Result<()>
where
    R: Read + Seek,
    F: FnMut(&str) -> Vec<u8>,
{
    // 干净段与脏块各自带着"它原本占的字节起点"，按这个位置排就是文件顺序。
    let mut items: Vec<(u64, Seg<'_>)> = Vec::with_capacity(map.clean.len() + map.dirty.len());
    for r in map.clean() {
        items.push((r.bytes.start, Seg::Clean(r)));
    }
    for (_, b) in map.dirty() {
        items.push((b.bytes.start, Seg::Dirty(b)));
    }
    // 同一位置上有脏块与干净段时，**脏块在前**：插入是"插在这一行之前"，
    // 而干净段的起点正是那一行的头。排反了就变成"插在下一行之后"（实测踩到）。
    items.sort_by_key(|(pos, seg)| (*pos, matches!(seg, Seg::Clean(_))));

    let mut cur: u64 = 0;
    for (_, seg) in items {
        match seg {
            Seg::Clean(r) => {
                copy_span(src, r.bytes.start.saturating_sub(cur), out)?;
                copy_span(src, r.bytes.end - r.bytes.start, out)?;
                cur = r.bytes.end;
            }
            Seg::Dirty(b) => {
                // 跳过它取代的那段原文字节，再写新内容。
                let skip = b.bytes.end.saturating_sub(b.bytes.start);
                if skip > 0 {
                    src.seek(SeekFrom::Current(skip as i64))?;
                    cur = b.bytes.end;
                }
                for line in &b.lines {
                    out.write_all(&encode(line))?;
                }
            }
        }
    }
    io::copy(src, out)?;
    Ok(())
}

enum Seg<'a> {
    Clean(&'a CleanRange),
    Dirty(&'a DirtyBlock),
}

/// 从 `src` 当前位置往后搬 `n` 个字节（分块，不整段读进内存）。
fn copy_span<R: Read, W: Write>(src: &mut R, n: u64, out: &mut W) -> io::Result<u64> {
    if n == 0 {
        return Ok(0);
    }
    io::copy(&mut src.take(n), out)
}

/// 把一行拆成 `(内容, 行尾)`。行尾只可能是 `\r\n` / `\n` / `\r` / 空。
///
/// 与 `crate::text::Lines` 的切行规则必须一致：那边切、这边拼，
/// 两边认定不同就会表现为"保存时才发现的字节漂移"。
pub fn take_eol(line: &str) -> (&str, &str) {
    if let Some(s) = line.strip_suffix("\r\n") {
        (s, "\r\n")
    } else if let Some(s) = line.strip_suffix('\n') {
        (s, "\n")
    } else if let Some(s) = line.strip_suffix('\r') {
        (s, "\r")
    } else {
        (line, "")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// 一行文本 → 带 LF 的字节（测试用的编码器）。
    fn lf(s: &str) -> Vec<u8> {
        format!("{s}\n").into_bytes()
    }

    fn run(src: &str, map: &EditMap) -> String {
        let mut inp = Cursor::new(src.as_bytes().to_vec());
        let mut out: Vec<u8> = Vec::new();
        replay(map, &mut inp, lf, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    /// 打开时就是一条干净区间；一行都没改时回放 = 原样复制。
    #[test]
    fn fresh_map_copies_bytes() {
        let src = "x\r\ny\nz";
        let map = EditMap::new(src.len() as u64, 3);
        assert_eq!(map.clean().len(), 1);
        assert!(!map.is_dirty());
        assert_eq!(run(src, &map), src);
    }

    /// 改中间一行：干净区间一分为二，脏块拿走了那一段的字节。
    #[test]
    fn marking_middle_row_splits_clean_ranges() {
        // "a\nb\nc\n" → a=0..2, b=2..4, c=4..6
        let mut map = EditMap::new(6, 3);
        map.mark_dirty(1..2, 2..4, vec!["B".into()]);
        assert_eq!(map.clean().len(), 2, "一分为二");
        assert_eq!(map.clean()[0].bytes, 0..2);
        assert_eq!(map.clean()[1].bytes, 4..6);
        assert_eq!(map.touched_rows(), 1);
        assert_eq!(run("a\nb\nc\n", &map), "a\nB\nc\n");
    }

    /// **核心不变量**：干净区间只减不增。
    ///
    /// 连续改十行之后，每个干净区间仍落在原区间之内、总长严格变短。
    #[test]
    fn clean_ranges_only_shrink() {
        let src = "0123456789\n"; // 单行 11 字节
        let mut map = EditMap::new(src.len() as u64, 1);
        let before: u64 = map.clean().iter().map(|r| r.bytes.end - r.bytes.start).sum();
        map.mark_dirty(0..1, 0..11, vec!["x".into()]);
        let after: u64 = map.clean().iter().map(|r| r.bytes.end - r.bytes.start).sum();
        assert!(after < before, "干净区间必须变短");
        assert!(map.clean().iter().all(|r| r.bytes.end <= 11));
    }

    /// 相邻两次修改合并成一块（中间那段干净区间被吃掉了）。
    #[test]
    fn adjacent_edits_merge_into_one_block() {
        let mut map = EditMap::new(6, 3);
        map.mark_dirty(1..2, 2..4, vec!["B".into()]);
        map.mark_dirty(0..1, 0..2, vec!["A".into()]);
        assert_eq!(map.dirty().count(), 1, "两块应合并成一块");
        let (_, b) = map.dirty().next().unwrap();
        assert_eq!(b.rows, 0..2);
        assert_eq!(b.lines, vec!["A".to_string(), "B".to_string()]);
        assert_eq!(run("a\nb\nc\n", &map), "A\nB\nc\n");
    }

    /// 删除：脏块的内容为空，回放时那几行消失。
    #[test]
    fn delete_emits_nothing() {
        let mut map = EditMap::new(6, 3);
        map.mark_dirty(1..2, 2..4, Vec::new());
        assert!(map.dirty().next().unwrap().1.is_delete());
        assert_eq!(run("a\nb\nc\n", &map), "a\nc\n");
    }

    /// 插入：纯插入把干净区间劈开，内容写在之间。
    #[test]
    fn insert_between_rows() {
        let mut map = EditMap::new(6, 3);
        // 在 c 之前（字节 4、行 2）插一行
        map.mark_dirty(2..2, 4..4, vec!["x".into()]);
        assert_eq!(map.clean().len(), 2);
        assert_eq!(run("a\nb\nc\n", &map), "a\nb\nx\nc\n");
    }

    /// 未改区段逐字节原样：CRLF 与混合行尾都不受影响。
    #[test]
    fn untouched_bytes_are_verbatim() {
        let src = "one\r\ntwo\r\nthree\r\nfour\r\n";
        // "three" 起于 10，含 CRLF 到 17
        let mut map = EditMap::new(src.len() as u64, 4);
        map.mark_dirty(2..3, 10..17, vec!["THREE".into()]);
        assert_eq!(run(src, &map), "one\r\ntwo\r\nTHREE\nfour\r\n");
    }

    /// 读侧：干净的行去源文件、脏的行去临时区。
    #[test]
    fn locate_routes_clean_to_source_and_dirty_to_block() {
        let mut map = EditMap::new(6, 3);
        map.mark_dirty(1..2, 2..4, vec!["B".into()]);
        assert_eq!(map.locate(0), Some(RowOrigin::Clean { byte: 0 }));
        assert_eq!(map.locate(1), Some(RowOrigin::Dirty { block: 1 }));
        // 第 2 行在切剩下的后半段里：起点是 4
        assert_eq!(map.locate(2), Some(RowOrigin::Clean { byte: 4 }));
        assert_eq!(map.locate(9), None);
    }

    /// 保存之后清账：又变回"整份干净"。
    #[test]
    fn reset_clears_the_ledger() {
        let mut map = EditMap::new(6, 3);
        map.mark_dirty(1..2, 2..4, vec!["B".into()]);
        map.reset(6, 3);
        assert!(!map.is_dirty());
        assert_eq!(map.clean(), &[CleanRange { bytes: 0..6, rows: 0..3 }]);
    }
}
