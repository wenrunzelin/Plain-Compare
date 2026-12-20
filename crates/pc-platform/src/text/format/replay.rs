//! **按行重放**：保存时把没改的行**逐字节照抄**，只重新编码脏行。
//!
//! ## 为什么不是"整篇重新编码"
//!
//! `plugin.save()` 那条路是把全文拼成一个 `String` 再编码成字节。它有两个问题：
//!
//! 1. **内存**：1 GB 文件的"全文拼一遍 + 编码一遍"峰值是原文件的三四倍；
//! 2. **改动了不该动的地方**：原文件里那些"编码痕迹"（CRLF 与 LF 混用、
//!    行尾多余的空格、BOM 之后紧跟的怪字节）会被统一重排。用户只改了一行，
//!    拿到的却是整篇重写——`git diff` 一看全是改动。
//!
//! 重放只碰脏行：其余字节从原文件**原样搬过来**，一个字节都不换。
//!
//! ## 口径
//!
//! - **行尾属于原行**：`Keep` 连行尾一起搬，`Replace` 沿用原行的行尾字节
//!   （原行是 CRLF 就还是 CRLF）——否则"只改一个字"也会把整篇的行尾换掉；
//! - **BOM 单独搬**：原文件有 BOM 就先写 BOM，行内容里不掺它；
//! - **末行没有行尾时不补**：原文没换行就保持没换行（`wc -l` 数出来的行数不变）；
//! - **插入行**自带行尾（除非它落在文件末尾且原文末行无行尾）。

use super::{OpenError, Opened};
use crate::text_load::{encode, Detected};
use pc_core::IoCause;
use std::collections::BTreeMap;

/// 重放的一步。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// 原样搬第 `n` 行（含它的行尾字节）。
    Keep(usize),
    /// 用新内容替换第 `n` 行（行尾沿用原行的）。
    Replace(usize, String),
    /// 丢掉第 `n` 行（连同它的行尾）。
    Drop(usize),
    /// 在这里插入一行新内容（自带行尾）。
    Insert(String),
    /// 在**第 `n` 行之后断行**：本行内容原样，然后写行尾，再写新行内容。
    ///
    /// 与 `Insert` 的差别只在**行尾写在哪一侧**：
    ///
    /// ```text
    /// Insert：  本行(含行尾) + 新行 + 行尾
    /// Break ：  本行(去掉行尾) + 行尾 + 新行
    /// ```
    ///
    /// 巨行的一段没有行尾，用 `Insert` 会把新行粘在段内容后面、行尾落到最后——
    /// 用户按一下回车，得到的是"两段合成一段 + 末尾多一个换行"。
    Break(usize, String),
}

/// 把原文件按 `steps` 重放成新字节。
///
/// `steps` 里出现的行号必须是**原文件**的行号（0 起），且整体非降序——
/// 走一遍原文件就能对上，不必建索引。
pub fn replay(
    original: &[u8],
    encoding: Detected,
    codepage: Option<u32>,
    had_bom: bool,
    steps: &[Step],
) -> Result<Vec<u8>, OpenError> {
    let eol = first_eol(original, encoding);
    replay_with_eol(original, encoding, codepage, had_bom, steps, eol)
}

/// 这份字节里**第一次出现的行尾**（给新插入的行选风格）。
///
/// 为什么不能恒用 `\n`：CRLF 文件里插一行，存完就变成混排行尾。用户看不出来，
/// 但下一版 diff 会把它当成"这一行改了"（行尾变了）。
///
/// 只看前 64 KB：文件头那几行最能代表风格；扫描代价有界，不必读全篇。
fn first_eol(body: &[u8], enc: Detected) -> &'static [u8] {
    let lim = body.len().min(64 * 1024);
    if is_utf16(enc) {
        let le = matches!(enc, Detected::Utf16Le | Detected::Utf16LeNoBom);
        let unit = |i: usize| -> Option<u16> {
            let (a, b) = (*body.get(i)?, *body.get(i + 1)?);
            Some(if le { u16::from_le_bytes([a, b]) } else { u16::from_be_bytes([a, b]) })
        };
        let mut i = 0usize;
        while i + 1 < lim {
            match unit(i) {
                Some(0x0D) => {
                    return match (le, unit(i + 2)) {
                        (true, Some(0x0A)) => &[0x0D, 0x00, 0x0A, 0x00],
                        (false, Some(0x0A)) => &[0x00, 0x0D, 0x00, 0x0A],
                        (true, _) => &[0x0D, 0x00],
                        (false, _) => &[0x00, 0x0D],
                    };
                }
                Some(0x0A) => return if le { &[0x0A, 0x00] } else { &[0x00, 0x0A] },
                _ => i += 2,
            }
        }
        return eol_of(enc);
    }
    for i in 0..lim {
        match body[i] {
            b'\r' => {
                return if body.get(i + 1) == Some(&b'\n') {
                    b"\r\n"
                } else {
                    b"\r"
                }
            }
            b'\n' => return b"\n",
            _ => {}
        }
    }
    eol_of(enc)
}

/// 同 [`replay`]，但**行尾由调用方给**（分块页从文件头算好，不必每块重扫）。
pub fn replay_with_eol(
    original: &[u8],
    encoding: Detected,
    codepage: Option<u32>,
    had_bom: bool,
    steps: &[Step],
    eol: &[u8],
) -> Result<Vec<u8>, OpenError> {
    let mut out: Vec<u8> = Vec::with_capacity(original.len());
    // BOM 原样搬（它不属于任何一行）
    let body = if had_bom {
        let n = bom_len(encoding, original);
        out.extend_from_slice(&original[..n.min(original.len())]);
        &original[n.min(original.len())..]
    } else {
        original
    };

    let mut cursor = 0usize; // 在 body 里的字节位置
    let mut line_no = 0usize;
    for step in steps {
        // **切点必须是行首 + 字符边界**：切错一个字节就是少字或半个汉字，
        // 后面整段解出来就是乱码（GBK 还不报错）。脏行很少，这点校验不心疼。
        //
        // `Insert` 不切：它只往当前位置写一行，游标可能在文件尾
        // （"在最后一行后面插一行"就是这样），那不是切点、也不需要合法切点。
        if !matches!(step, Step::Insert(_)) {
            debug_assert!(
                is_safe_cut(body, cursor, encoding),
                "切点 {cursor} 不是安全的行首/字符边界（编码 {encoding:?}）"
            );
        }
        match step {
            Step::Keep(n) => {
                copy_until(&mut out, &mut cursor, &mut line_no, body, *n, encoding);
                let (s, e) = line_span(body, cursor, encoding);
                out.extend_from_slice(&body[s..e]);
                cursor = e;
                line_no = n + 1;
            }
            Step::Replace(n, text) => {
                copy_until(&mut out, &mut cursor, &mut line_no, body, *n, encoding);
                let (s, e) = line_span(body, cursor, encoding);
                // **行尾沿用原行的**：只改内容不换行尾
                let eol = eol_bytes(&body[s..e], encoding);
                out.extend(encode_line(text, encoding, codepage)?);
                out.extend_from_slice(eol);
                cursor = e;
                line_no = n + 1;
            }
            Step::Drop(n) => {
                // 前面没提到的行照搬，这一行才真丢
                copy_until(&mut out, &mut cursor, &mut line_no, body, *n, encoding);
                let (_, e) = line_span(body, cursor, encoding);
                cursor = e;
                line_no = n + 1;
            }
            Step::Insert(text) => {
                out.extend(encode_line(text, encoding, codepage)?);
                out.extend_from_slice(eol);
            }
            Step::Break(n, text) => {
                copy_until(&mut out, &mut cursor, &mut line_no, body, *n, encoding);
                let (s, e) = line_span(body, cursor, encoding);
                // 本行**去掉自己的行尾**再写（段没有行尾，这一项就是 0）
                let own = eol_bytes(&body[s..e], encoding).len();
                out.extend_from_slice(&body[s..e - own]);
                cursor = e;
                line_no = n + 1;
                out.extend_from_slice(eol);
                out.extend(encode_line(text, encoding, codepage)?);
            }
        }
    }
    // 后面没提到的行照抄
    out.extend_from_slice(&body[cursor..]);
    Ok(out)
}

/// 重放的统计：让"到底走了快路还是慢路"可以被判据看见。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReplayStats {
    /// 整块原样搬运的块数（**没有拆行、没有编码**）。
    pub clean_blocks: usize,
    /// 走行级重放的块数（块里确实有脏行）。
    pub dirty_blocks: usize,
}

/// **按块重放**：干净块整块搬，脏块才拆行。
///
/// 这是保存超大文件的主路。1 GB 的文件通常只有几十行变了，那些变化挤在少数几块里；
/// 其余块**一个字节都不需要理解**——直接从源文件读 5 MB 写出去，比"拆成行再拼回去"
/// 快一到两个数量级（而且不必为它们做任何编码转换）。
///
/// ## 为什么按块是安全的
///
/// 块边界是**字节**边界，不是语义边界：一个跨块的行会被劈成"上一块的尾巴"和
/// "下一块的头"。既然干净块是**逐字节照抄**，这种劈法被原样保留——拼起来还是原来
/// 那一行，不需要毛刺池参与。毛刺池只在**块被重放**时才需要（那时才重新切行）。
///
/// ## 回退
///
/// 若某个脏块的**最后一行是半截**（块尾没有行尾），而脏行正好落在这半截上，
/// 那就无法在块内独立重放（后半截在下一块里）。这种情况返回 `None`，
/// 调用方退回整篇行级 [`replay`]——**宁可慢，不许错**。
pub fn replay_blocks(
    original: &[u8],
    block_bytes: usize,
    enc: Detected,
    codepage: Option<u32>,
    had_bom: bool,
    steps: &[Step],
) -> Result<Option<(Vec<u8>, ReplayStats)>, OpenError> {
    let block_bytes = block_bytes.max(1);
    let bom = if had_bom { bom_len(enc, original) } else { 0 }.min(original.len());
    let mut out: Vec<u8> = Vec::with_capacity(original.len());
    out.extend_from_slice(&original[..bom]);
    let body = &original[bom..];

    let mut stats = ReplayStats::default();
    // 步骤按行号排好（调用方给的顺序未必单调，这里兜一层）
    let mut idx = 0usize;
    let mut line_no = 0usize; // 当前单元首行在原文件里的行号
    let mut cur = 0usize; // body 内的字节游标

    while cur < body.len() {
        // **单元**：从 cur 开始累积块，直到某一块以行尾结束（或到文件尾）。
        //
        // 为什么要按单元而不是按块：一块末尾若"敞着"（没有行尾），它最后那行延续到
        // 下一块——按块切行会把这一行当成两行，行号随之错位（实测把 GBK 输出写成空）。
        // 单元以行尾收口，内部每一行都是完整的，按行切才正确。
        // 至少读一块，然后在**最后一个 LF** 处收口（尾巴留给下一单元）。
        let mut unit_end = (cur + block_bytes).min(body.len());
        if unit_end < body.len() {
            if let Some(i) = body[cur..unit_end].iter().rposition(|b| *b == b'\n') {
                let cut = cur + i + 1;
                // CR 与 LF 之间不许切：切点落在 LF 之后，天然不会劈开 CRLF
                if cut > cur {
                    unit_end = cut;
                }
            }
            // 这一块里一个 LF 都没有（巨行）：继续往后读到有 LF 或文件尾
            while unit_end < body.len()
                && !body[cur..unit_end].contains(&b'\n')
            {
                unit_end = (unit_end + block_bytes).min(body.len());
            }
            if unit_end < body.len() {
                if let Some(i) = body[cur..unit_end].iter().rposition(|b| *b == b'\n') {
                    let cut = cur + i + 1;
                    if cut > cur {
                        unit_end = cut;
                    }
                }
            }
        }
        let unit = &body[cur..unit_end];
        let (lines_in_unit, _) = count_lines(unit);
        let first = line_no;
        let last = line_no + lines_in_unit;

        while idx < steps.len() && steps[idx].line_no().is_some_and(|n| n < first) {
            idx += 1; // 落在更早单元里的步骤（正常不该有，跳过以免卡住）
        }
        let mut dirty_here: Vec<(usize, Step)> = Vec::new();
        let mut keep_here: Vec<(usize, Step)> = Vec::new();
        let mut probe = idx;
        while probe < steps.len() {
            match steps[probe].line_no() {
                Some(n) if n < last => {
                    // **Keep 不算脏**：它就是"这一行没改"，整块照抄时自然带上。
                    // 把它算脏会让每个单元都进慢路（实测 clean_blocks 恒为 0，
                    // 1 GB 文件每次保存都全文重编码一遍）。
                    if !matches!(steps[probe], Step::Keep(_)) {
                        dirty_here.push((probe, steps[probe].clone()));
                    } else {
                        keep_here.push((probe, steps[probe].clone()));
                    }
                    probe += 1;
                }
                Some(_) => break,
                None => {
                    // 插入步骤：跟着"它前面的位置"走，落在本单元就归本单元
                    dirty_here.push((probe, steps[probe].clone()));
                    probe += 1;
                }
            }
        }
        // 这一单元里有真改动时，**把本单元的 `Keep` 也带上**。
        //
        // 为什么（2026-11-20 实测）：`Insert` 落在"当前游标"处，而"在某个没改过的
        // 行后面插一行"时，不先把那一行搬过去，插入就落到了它**前面**——
        // 内容是新的、顺序是错的，保存后只看内容发现不了（差的是行的位置）。
        // 只有含真改动的单元才需要带：纯 Keep 的单元照样走整段照抄。
        if !dirty_here.is_empty() {
            dirty_here.extend(keep_here.drain(..));
            // **按输入顺序还原**，不按行号排：`Insert` 没有行号，它落在哪只由
            // "它在步骤序列里的位置"决定。按行号排会把它挤到所有脏行之后
            // （`None → usize::MAX`），于是"在某行**之前**插一行"变成"在所有脏行
            // **之后**插一行"——存出来的字节行序反了（2026-11-27 实测：粘 `P/Q`
            // 存成 `Qa/P`，`s155` T4）。这个排序的本意只是把拆出去的 `Keep`
            // 合并回来，按原始下标排等价且不破坏顺序。
            dirty_here.sort_by_key(|(i, _)| *i);
        }
        keep_here.clear();
        if dirty_here.is_empty() {
            // **快路**：整个单元照抄，一个字节都不解释
            out.extend_from_slice(unit);
            stats.clean_blocks += count_blocks(unit.len(), block_bytes);
        } else {
            // 慢路：只对这个单元做行级重放（行号换算成本单元内偏移）
            let shifted: Vec<Step> = dirty_here.iter().map(|(_, s)| shift_step(s, first)).collect();
            let piece = replay(unit, enc, codepage, false, &shifted)?;
            out.extend_from_slice(&piece);
            stats.dirty_blocks += count_blocks(unit.len(), block_bytes);
            idx = probe;
        }
        line_no = last;
        cur = unit_end;
    }
    Ok(Some((out, stats)))
}

/// 一段字节里有几块（末块可能不满）。
fn count_blocks(bytes: usize, block_bytes: usize) -> usize {
    bytes.div_ceil(block_bytes.max(1))
}

/// **流式重放**：读一块、写一块，内存 O(一个单元)，不把文件搬进内存。
///
/// 这是保存超大文件的主路。和 [`replay_blocks`] 的规则完全一样
/// （单元切分、干净单元照抄、脏单元行级重放），区别只在于**输入是文件、输出是写端**。
///
/// `replay_blocks` 仍保留：它吃 `&[u8]`，测试里拿来对账最方便
/// （两条路产出的字节必须一模一样，否则说明流式那版切错了）。
pub fn replay_stream<W: std::io::Write>(
    src_path: &str,
    out: &mut W,
    block_bytes: usize,
    enc: Detected,
    codepage: Option<u32>,
    had_bom: bool,
    total_bytes: u64,
    steps: &[Step],
) -> Result<ReplayStats, OpenError> {
    use std::io::Read as _;
    let block_bytes = block_bytes.max(1);
    let mut f = std::fs::File::open(src_path).map_err(|e| OpenError::Io(IoCause::new(&e)))?;
    let mut stats = ReplayStats::default();

    // BOM 原样搬（不属于任何一行）
    let bom = if had_bom {
        let mut head = vec![0u8; 4];
        let n = f.read(&mut head).map_err(|e| OpenError::Io(IoCause::new(&e)))?;
        head.truncate(n);
        let k = bom_len(enc, &head).min(head.len());
        out.write_all(&head[..k]).map_err(|e| OpenError::Io(IoCause::new(&e)))?;
        // 读多了要退回去
        if n > k {
            use std::io::Seek as _;
            f.seek(std::io::SeekFrom::Start(k as u64))
                .map_err(|e| OpenError::Io(IoCause::new(&e)))?;
        }
        k as u64
    } else {
        0
    };
    let _ = total_bytes;

    let mut idx = 0usize;
    let mut line_no = 0usize;
    let mut buf = vec![0u8; block_bytes];
    // 上一次切下来的尾巴（还没凑成完整行的那几个字节）
    let mut pending: Vec<u8> = Vec::new();
    loop {
        // 攒一个单元：读到"某块以行尾收口"或文件尾
        // 攒一个单元：先补上一次留下的尾巴，再读块，最后在**最后一个 LF** 处切。
        let mut unit: Vec<u8> = std::mem::take(&mut pending);
        let mut closed = false;
        loop {
            buf.resize(block_bytes, 0);
            let n = read_full(&mut f, &mut buf).map_err(|e| OpenError::Io(IoCause::new(&e)))?;
            if n > 0 {
                unit.extend_from_slice(&buf[..n]);
            }
            // 有 LF 就能切（切在最后一个 LF 之后，天然不劈 CRLF）
            if let Some(tail) = split_off_tail(&mut unit) {
                pending = tail;
                closed = true;
                break;
            }
            if n == 0 {
                // 没有 LF 了：整个剩下的就是一个单元（巨行/末行无换行）
                closed = true;
                break;
            }
        }
        let _ = closed;
        if unit.is_empty() {
            break;
        }
        let (lines_in_unit, _) = count_lines(&unit);
        let first = line_no;
        let last = line_no + lines_in_unit;
        while idx < steps.len() && steps[idx].line_no().is_some_and(|n| n < first) {
            idx += 1;
        }
        let mut dirty_here: Vec<(usize, Step)> = Vec::new();
        let mut keep_here: Vec<(usize, Step)> = Vec::new();
        let mut probe = idx;
        while probe < steps.len() {
            match steps[probe].line_no() {
                Some(n) if n < last => {
                    // **Keep 不算脏**：它就是"这一行没改"，整块照抄时自然带上。
                    // 把它算脏会让每个单元都进慢路（实测 clean_blocks 恒为 0，
                    // 1 GB 文件每次保存都全文重编码一遍）。
                    if !matches!(steps[probe], Step::Keep(_)) {
                        dirty_here.push((probe, steps[probe].clone()));
                    } else {
                        keep_here.push((probe, steps[probe].clone()));
                    }
                    probe += 1;
                }
                Some(_) => break,
                None => {
                    dirty_here.push((probe, steps[probe].clone()));
                    probe += 1;
                }
            }
        }
        // 这一单元里有真改动时，**把本单元的 `Keep` 也带上**。
        //
        // 为什么（2026-11-20 实测）：`Insert` 落在"当前游标"处，而"在某个没改过的
        // 行后面插一行"时，不先把那一行搬过去，插入就落到了它**前面**——
        // 内容是新的、顺序是错的，保存后只看内容发现不了（差的是行的位置）。
        // 只有含真改动的单元才需要带：纯 Keep 的单元照样走整段照抄。
        if !dirty_here.is_empty() {
            dirty_here.extend(keep_here.drain(..));
            // **按输入顺序还原**，不按行号排：`Insert` 没有行号，它落在哪只由
            // "它在步骤序列里的位置"决定。按行号排会把它挤到所有脏行之后
            // （`None → usize::MAX`），于是"在某行**之前**插一行"变成"在所有脏行
            // **之后**插一行"——存出来的字节行序反了（2026-11-27 实测：粘 `P/Q`
            // 存成 `Qa/P`，`s155` T4）。这个排序的本意只是把拆出去的 `Keep`
            // 合并回来，按原始下标排等价且不破坏顺序。
            dirty_here.sort_by_key(|(i, _)| *i);
        }
        keep_here.clear();
        if dirty_here.is_empty() {
            out.write_all(&unit).map_err(|e| OpenError::Io(IoCause::new(&e)))?;
            stats.clean_blocks += count_blocks(unit.len(), block_bytes);
        } else {
            let shifted: Vec<Step> = dirty_here.iter().map(|(_, s)| shift_step(s, first)).collect();
            let piece = replay(&unit, enc, codepage, false, &shifted)?;
            out.write_all(&piece).map_err(|e| OpenError::Io(IoCause::new(&e)))?;
            stats.dirty_blocks += count_blocks(unit.len(), block_bytes);
            idx = probe;
        }
        line_no = last;
        let _ = closed;
        let _ = bom;
    }
    Ok(stats)
}

/// 尽量读满（文件尾短读）。
fn read_full<R: std::io::Read>(f: &mut R, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut got = 0usize;
    while got < buf.len() {
        match f.read(&mut buf[got..])? {
            0 => break,
            n => got += n,
        }
    }
    Ok(got)
}

/// 把单元在**最后一个 LF** 处切开，尾巴交回给调用方（下个单元开头补上）。
///
/// 为什么需要：块大小与行长一般不对齐，块边界很少正好落在行尾。只看"这一块
/// 末尾是不是行尾"，单元会一路往后吞（实测 1 KB 块 + 22 字节行，400 行全被
/// 吞进一个单元 → `clean_blocks=0`，快路完全失效）。切在最后一个 LF 上，
/// 单元就能贴着块大小收口。
fn split_off_tail(unit: &mut Vec<u8>) -> Option<Vec<u8>> {
    let i = unit.iter().rposition(|b| *b == b'\n')?;
    let tail = unit.split_off(i + 1);
    Some(tail)
}

/// 统计一块里有几行、以及是否以行尾结束。末尾的半截行也算一行（它属于下一块）。
fn count_lines(block: &[u8]) -> (usize, bool) {
    let mut n = 0usize;
    let mut i = 0usize;
    while i < block.len() {
        match block[i] {
            b'\r' => {
                n += 1;
                i += if block.get(i + 1) == Some(&b'\n') { 2 } else { 1 };
            }
            b'\n' => {
                n += 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    let ends = block.last().map(|b| *b == b'\n' || *b == b'\r').unwrap_or(false);
    if !ends && !block.is_empty() {
        n += 1; // 半截行
    }
    (n, ends)
}

/// 把"全局行号"的步骤改成"本块内行号"（块首行 = 0）。
fn shift_step(s: &Step, first: usize) -> Step {
    match s {
        Step::Keep(n) => Step::Keep(n.saturating_sub(first)),
        Step::Replace(n, t) => Step::Replace(n.saturating_sub(first), t.clone()),
        Step::Drop(n) => Step::Drop(n.saturating_sub(first)),
        Step::Insert(t) => Step::Insert(t.clone()),
        Step::Break(n, t) => Step::Break(n.saturating_sub(first), t.clone()),
    }
}

/// **切点校验**：这个位置能不能安全地切？
///
/// 保存时干净的区间是"按行整段照抄"，切点必须同时满足两件事：
///
/// 1. **行首**：前面是行尾（或文件头）。少一个字节 = 少一个字符；
/// 2. **字符边界**：这里不能是某个多字节字符的中间。切在中间，后面整篇解出来
///    就是乱码（GBK 更狠——它不报错，只是每个双字节都错位）。
///
/// ## 为什么必须是"块内切行"给出的位置
///
/// 地址 `X%-Y-Z` 是**块粒度**的近似（Z 是块内第几行，脱离块没有意义），
/// 拿它去反推字节偏移，误差可以是一整行甚至半个字。**地址只用于定位与显示，
/// 绝不用于保存切点。**
pub fn is_safe_cut(body: &[u8], at: usize, enc: Detected) -> bool {
    if at == 0 {
        return true;
    }
    if at >= body.len() {
        return false;
    }
    // ① 行首：前面那一段必须是行尾
    let prev = body[at - 1];
    let line_start = prev == b'\n' || prev == b'\r';
    if !line_start {
        // UTF-16 的行尾是两字节（0A 00 / 0D 00 0A 00），单独看前一字节不够
        if matches!(enc, Detected::Utf16Le | Detected::Utf16LeNoBom) {
            if !(at >= 2 && body[at - 2] == 0x0A && prev == 0x00) {
                return false;
            }
        } else {
            return false;
        }
    }
    // ② 字符边界
    match enc {
        Detected::Utf8 | Detected::Utf8Bom => body[at] & 0xC0 != 0x80,
        Detected::Utf16Le | Detected::Utf16LeNoBom => at % 2 == 0,
        Detected::Utf16Be | Detected::Utf16BeNoBom => at % 2 == 0,
        Detected::Ansi => {
            // GBK：前一字节若是引导字节，当前字节就是它的尾字节 → 不能切
            let p = body[at - 1];
            !(0x81..=0xFE).contains(&p) || p == b'\n' || p == b'\r'
        }
    }
}

/// 保存时的一行（编辑器行表的投影）。
///
/// **删除的行在这里仍然出现**：`file_no` 保留、`text` 空、`deleted = true`。
/// 它不进输出，但**坐标还在**——段首切点要靠它算（"该原行行首 − 1"）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveRow {
    /// 原文件行号（0 起）；插入行为 `None`。
    pub file_no: Option<u32>,
    pub text: String,
    /// 被删了（`file_no` 仍在）。
    pub deleted: bool,
    /// 插入行的锚点：排在哪条原行之后（`None` = 文件开头）。
    pub anchor: Option<u32>,
    /// 这一行**改过没有**。`false` → 生成 `Keep`（原字节照抄，不重新编码）。
    ///
    /// 这是"干净块整块照抄"的前提：全脏的话每个单元都要拆行重编码，
    /// 1 GB 文件保存就等于全文过一遍编码器。
    pub dirty: bool,
}

impl SaveRow {
    pub fn normal(file_no: u32, text: impl Into<String>) -> Self {
        Self { file_no: Some(file_no), text: text.into(), deleted: false, anchor: None, dirty: true }
    }
    pub fn deleted(file_no: u32) -> Self {
        Self { file_no: Some(file_no), text: String::new(), deleted: true, anchor: None, dirty: true }
    }
    pub fn inserted(anchor: Option<u32>, text: impl Into<String>) -> Self {
        Self { file_no: None, text: text.into(), deleted: false, anchor, dirty: true }
    }
}

/// 一段连续脏行（**原文件行号**，半开区间）。
///
/// 只活在一次保存里：从行表聚合出来的投影，不是存储形态
/// （权威仍是编辑器行表，按行存——2026-11-20 搭档定的）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    /// 段首原行号（含）。
    pub start: u32,
    /// 段尾原行号（不含）。
    pub end: u32,
}

impl Run {
    pub fn len(&self) -> u32 {
        self.end.saturating_sub(self.start)
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// 把"脏行行号"聚合成段：**只合并相邻的**，绝不吞干净行。
///
/// ## 为什么不合并中间隔着的干净行
///
/// 合并意味着那些行也要重新编码，而重编码的字节未必与原文件一致
/// （行尾多余空格、CRLF/LF 混用、GBK 里"看起来一样"的异体字节）。
/// 用户只改了一行，不该让他看到别处的字节也变了——**这是 replay 唯一的承诺**。
///
/// ## 为什么段多也不贵
///
/// 同一块内的多个段**不增加 IO**：块只读一次、只重放一次，段只影响切点数量，
/// 而切点是内存里的偏移。所以"严格相邻"的代价几乎为零。
///
/// 插入行不属于原文件、不在 `dirty` 里；保存时归到它**前面那一段**
/// （锚前一原行，与顺序一致）。
pub fn runs_of(dirty: &[u32]) -> Vec<Run> {
    let mut sorted: Vec<u32> = dirty.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut out: Vec<Run> = Vec::new();
    for n in sorted {
        match out.last_mut() {
            Some(r) if r.end == n => r.end = n + 1, // 紧挨着 → 并进去
            _ => out.push(Run {
                start: n,
                end: n + 1,
            }),
        }
    }
    out
}

/// 由「保存行表」生成重放步骤。
///
/// 三条规则（2026-11-20 议定）：
///
/// 1. **删除的行号不变** → 生成 `Drop(file_no)`，它在坐标里仍占一个位置，
///    所以它前面/后面的原行切点都还落在行首上；
/// 2. **插入行不增加原行号** → 生成 `Insert`，**位置由行表顺序决定**；
///    `anchor` 只用来校验（必须等于它前面最近的一条原行号），不参与排版；
/// 3. 行表里没提到的原行 = 被删掉且没留在表里的（老调用方）→ 补 `Drop`。
///
/// 行号重复或倒退（说明行被拆/并过，重放表达不了）→ **返回空**，调用方回退整篇。
pub fn steps_from_save_rows(rows: &[SaveRow], original_lines: usize) -> Vec<Step> {
    // **只列脏行**：没改的行一个 `Step` 都不产生。
    //
    // 这不是省事，是规模问题：按行出步骤的话，10 GB / 3 亿行就是 3 亿个 `Step`
    // （`Replace` 还各带一个 `String`）——内存先炸，还没轮到磁盘慢。
    // 重放的语义本来就是"没提到的行原样照抄"（见 `replay` 的 `copy_until`），
    // 所以干净行**根本不出现**，条目数 = 脏行 + 插入行（就是段的规模）。
    let mut out = Vec::new();
    let mut next_orig = 0usize;
    let mut last_orig: Option<u32> = None;
    // 最近一条**产生了步骤**的原行号。插入前要对一下：锚在"干净行"之后时，
    // 必须先把那一行搬过去（`Step::Keep`），否则插入落到它**前面**
    // ——内容是新的、顺序是错的（2026-11-20 实测，s114 原来没覆盖插入）。
    let mut stepped: Option<u32> = None;
    for r in rows {
        match r.file_no {
            Some(n) => {
                let n = n as usize;
                if n < next_orig {
                    return Vec::new(); // 行号倒退/重复：重放表达不了，让调用方回退
                }
                if r.deleted {
                    out.push(Step::Drop(n));
                    stepped = Some(n as u32);
                } else if r.dirty {
                    out.push(Step::Replace(n, r.text.clone()));
                    stepped = Some(n as u32);
                }
                // 干净行：不产生条目（原字节照抄）
                next_orig = n + 1;
                last_orig = Some(n as u32);
            }
            None => {
                if r.deleted {
                    continue; // 删掉的插入行 = 本来就没有
                }
                debug_assert!(
                    r.anchor == last_orig,
                    "插入行的锚点 {:?} 与顺序不符（应为 {:?}）",
                    r.anchor,
                    last_orig
                );
                // 锚在干净行之后 → 先把那一行整段搬过去，插入才有落脚点。
                if let Some(n) = last_orig {
                    if stepped != Some(n) {
                        out.push(Step::Keep(n as usize));
                        stepped = Some(n);
                    }
                }
                out.push(Step::Insert(r.text.clone()));
            }
        }
    }
    let _ = original_lines; // 末尾没提到的行由重放自动照抄，不需要补 Drop
    out
}

/// 从"保存时的编辑器行表"生成重放步骤。
///
/// `rows`：`(原行号, 当前文本)`，原行号 `None` = 新插入的行。
/// `original_lines`：原文件行数（用来补上"末尾没提的行"）。
pub fn steps_from_rows(rows: &[(Option<usize>, String)], original_lines: usize) -> Vec<Step> {
    // 同一原行号出现两次 = 这一行被拆成了两行（在行中间按了回车）。
    // 那种情况重放表达不了，**返回空**让调用方回退到整篇保存（宁可慢，不许错）。
    let mut by_no: BTreeMap<usize, (usize, String)> = BTreeMap::new();
    let mut inserted: Vec<(usize, String)> = Vec::new();
    for (pos, (no, text)) in rows.iter().enumerate() {
        match no {
            Some(n) => {
                if by_no.insert(*n, (pos, text.clone())).is_some() {
                    return Vec::new();
                }
            }
            None => inserted.push((pos, text.clone())),
        }
    }
    // 按编辑器里的顺序走：每一步先补上"还没提到且被删掉"的原行（Drop），
    // 再处理这一行（Replace / Keep），插入的行就地 Insert。
    let mut out = Vec::new();
    let mut next_orig = 0usize;
    for (pos, (no, text)) in rows.iter().enumerate() {
        match no {
            Some(n) => {
                while next_orig < *n {
                    out.push(Step::Drop(next_orig));
                    next_orig += 1;
                }
                // 一律 Replace：不看原内容是否相同——那要再比一遍全文，
                // 省下的时间不如"脏行本来就没几个"来得实在。
                out.push(Step::Replace(*n, text.clone()));
                next_orig = n + 1;
            }
            None => {
                let _ = pos;
                out.push(Step::Insert(text.clone()));
            }
        }
    }
    while next_orig < original_lines {
        out.push(Step::Drop(next_orig));
        next_orig += 1;
    }
    let _ = inserted;
    out
}

impl Step {
    fn line_no(&self) -> Option<usize> {
        match self {
            Step::Keep(n) | Step::Replace(n, _) | Step::Drop(n) | Step::Break(n, _) => Some(*n),
            Step::Insert(_) => None,
        }
    }
}

/// BOM 的字节数（与编码配套）。
fn bom_len(enc: Detected, bytes: &[u8]) -> usize {
    match enc {
        Detected::Utf8Bom => 3,
        Detected::Utf16Le | Detected::Utf16Be => 2,
        _ => {
            // 认不出来就按实际字节判：EF BB BF / FF FE / FE FF
            if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
                3
            } else if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
                2
            } else {
                0
            }
        }
    }
}

/// 把游标推进到第 `n` 行，**中间的行原样搬进 `out`**。
///
/// 这里曾经写成"只跳过不搬运"，于是 `[Drop(1)]` 这种"只提到一行"的步骤
/// 会把第 0 行整行吞掉——测试当场抓住（`left: "c\n"`，`right: "a\nc\n"`）。
fn copy_until(
    out: &mut Vec<u8>,
    cursor: &mut usize,
    line_no: &mut usize,
    body: &[u8],
    n: usize,
    enc: Detected,
) {
    while *line_no < n {
        let (s, e) = line_span(body, *cursor, enc);
        if e <= *cursor {
            break; // 到头了
        }
        out.extend_from_slice(&body[s..e]);
        *cursor = e;
        *line_no += 1;
    }
}

/// 从 `at` 起这一行的字节区间（**含行尾**）。
///
/// **必须按编码切**：UTF-16 里一个行尾是两个字节（`0A 00` / `0D 00 0A 00`），
/// 按单字节找 `0x0A` 会把 `0D` 与它后面那个 `00` 劈开——那一行的内容被截掉一个码元，
/// 编码后整段错位。这条以前只按字节切，UTF-8/GBK 都对，所以没露过；
/// 分块页要保存 UTF-16 时才撞上（2026-11-20）。
fn line_span(body: &[u8], at: usize, enc: Detected) -> (usize, usize) {
    let utf16 = matches!(
        enc,
        Detected::Utf16Le | Detected::Utf16LeNoBom | Detected::Utf16Be | Detected::Utf16BeNoBom
    );
    if utf16 {
        let le = matches!(enc, Detected::Utf16Le | Detected::Utf16LeNoBom);
        // 一个码元 = 两字节；行尾码元是 U+000A / U+000D
        let unit = |i: usize| -> Option<u16> {
            let (a, b) = (*body.get(i)?, *body.get(i + 1)?);
            Some(if le {
                u16::from_le_bytes([a, b])
            } else {
                u16::from_be_bytes([a, b])
            })
        };
        let mut i = at;
        while let Some(c) = unit(i) {
            if c == 0x0A {
                return (at, i + 2);
            }
            if c == 0x0D {
                // CRLF：两个码元都要吃掉
                return (at, if unit(i + 2) == Some(0x0A) { i + 4 } else { i + 2 });
            }
            i += 2;
        }
        return (at, body.len());
    }
    let mut i = at;
    while i < body.len() && body[i] != b'\n' && body[i] != b'\r' {
        i += 1;
    }
    if i < body.len() {
        if body[i] == b'\r' && body.get(i + 1) == Some(&b'\n') {
            i += 2;
        } else {
            i += 1;
        }
    }
    (at, i)
}

/// 原行末尾的行尾字节（可能为空）。
/// 这是 UTF-16 吗（四个变体都算）。
fn is_utf16(enc: Detected) -> bool {
    matches!(
        enc,
        Detected::Utf16Le | Detected::Utf16LeNoBom | Detected::Utf16Be | Detected::Utf16BeNoBom
    )
}

fn eol_bytes(line: &[u8], enc: Detected) -> &[u8] {
    if is_utf16(enc) {
        // UTF-16 里一个行尾是**码元**（2 字节），CRLF 是两个码元（4 字节）。
        //
        // 必须按编码的字节序认：`0A 00` 是 LE、`00 0A` 是 BE。原来写死了 LE 的那四种
        // 字节组合，BE 的文件走 `Replace` 会把行尾当"没有行尾"丢掉——那一行与下一行
        // 就粘在一起了（而内容看着对，极难发现）。
        let le = matches!(enc, Detected::Utf16Le | Detected::Utf16LeNoBom);
        let unit = |at: usize| -> u16 {
            let (a, b) = (line[at], line[at + 1]);
            if le {
                u16::from_le_bytes([a, b])
            } else {
                u16::from_be_bytes([a, b])
            }
        };
        let mut units = 0usize;
        let mut end = line.len();
        while end >= 2 && units < 2 {
            let u = unit(end - 2);
            if u == 0x0A || u == 0x0D {
                units += 1;
                end -= 2;
            } else {
                break;
            }
        }
        return &line[end..];
    }
    if line.ends_with(b"\r\n") {
        &line[line.len() - 2..]
    } else if line.ends_with(b"\n") || line.ends_with(b"\r") {
        &line[line.len() - 1..]
    } else {
        &[]
    }
}

/// 新插入的行用哪种行尾：跟随文件里**第一种**行尾（`\n` 优先）。
/// 新插入一行时用哪个行尾字节。
///
/// UTF-16 的行尾是**两个字节**：原来恒给 `b"\n"`，插一行就等于往 UTF-16 文件里
/// 塞一个孤零零的 `0A`——那个字节与它后面的内容重新配对，整段错位。
fn eol_of(enc: Detected) -> &'static [u8] {
    match enc {
        Detected::Utf16Le | Detected::Utf16LeNoBom => b"\n\x00",
        Detected::Utf16Be | Detected::Utf16BeNoBom => b"\x00\n",
        _ => b"\n",
    }
}

fn encode_line(text: &str, enc: Detected, codepage: Option<u32>) -> Result<Vec<u8>, OpenError> {
    // **去掉 BOM 变体**：`encode` 对 `Utf8Bom`/`Utf16` 会自动加 BOM，而 BOM 只该在
    // 文件开头出现一次（重放时已单独搬过）。不去掉就会每改一行多一个 BOM——
    // 实测输出 `EF BB BF EF BB BF 42 0A`。
    let enc = match enc {
        Detected::Utf8Bom => Detected::Utf8,
        Detected::Utf16Le => Detected::Utf16LeNoBom,
        Detected::Utf16Be => Detected::Utf16BeNoBom,
        other => other,
    };
    encode(text, enc, codepage).map_err(OpenError::SaveUnsupported)
}

/// 从 `Opened` 拿编码三件套（编码 / 代码页 / BOM），重放时只关心这三样。
pub fn enc_of(opened: &Opened) -> (Detected, Option<u32>, bool) {
    (opened.encoding, opened.codepage, opened.had_bom)
}

// ---------------------------------------------------------------- 分块页：按块重放

/// 分块页的一处改动：按「块 + 块内行号」记。
///
/// **不是全局行号**：跳到文件的 50% 处改三行时，"这是文件第几行"根本算不出来
/// （前面没读过的块不知道几行）。块号是 IO 单位、行号是块内偏移，两者都**恒可知**。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowEdit {
    /// 这一行换成了新内容。
    Replace(String),
    /// 这一行删了（行号仍占位）。
    Drop,
    /// 在这一行之后插入若干行。
    InsertAfter(Vec<String>),
    /// 在这一行之后**断行**插入若干行（这一行是巨行的一段，本身没有行尾）。
    BreakAfter(Vec<String>),
}

/// 行号里表示"块内第一条原行之前"（与 `pc_core::cursor::BEFORE_FIRST` 同一个值）。
const BEFORE_FIRST: u32 = u32::MAX;

/// 每一行的起点（相对 `buf` 起点）。用 `line_span` 递归切，**与重放本身同一口径**。
///
/// 为什么不自己按 `0x0A` 数：CRLF 是一个行尾、UTF-16 的行尾是两个字节，
/// 自己数一遍就是第二份切行口径——两份口径迟早不一致，而症状是"改错行"。
fn line_starts(buf: &[u8], enc: Detected) -> Vec<usize> {
    let mut out = vec![0usize];
    let mut at = 0usize;
    while at < buf.len() {
        let (_, e) = line_span(buf, at, enc);
        if e <= at {
            break;
        }
        at = e;
        if at < buf.len() {
            out.push(at);
        }
    }
    out
}

fn read_range(f: &mut std::fs::File, start: u64, len: u64) -> std::io::Result<Vec<u8>> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    f.seek(SeekFrom::Start(start))?;
    let mut buf = vec![0u8; len as usize];
    let mut got = 0usize;
    while got < buf.len() {
        match f.read(&mut buf[got..])? {
            0 => break,
            n => got += n,
        }
    }
    buf.truncate(got);
    Ok(buf)
}

/// 原样照抄 `len` 字节（分块读，内存有界）。
fn copy_range<W: std::io::Write>(
    f: &mut std::fs::File,
    out: &mut W,
    start: u64,
    len: u64,
) -> Result<(), OpenError> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    if len == 0 {
        return Ok(());
    }
    f.seek(SeekFrom::Start(start))
        .map_err(|e| OpenError::Io(IoCause::new(&e)))?;
    let mut buf = vec![0u8; 1024 * 1024];
    let mut left = len;
    while left > 0 {
        let want = (buf.len() as u64).min(left) as usize;
        let n = f
            .read(&mut buf[..want])
            .map_err(|e| OpenError::Io(IoCause::new(&e)))?;
        if n == 0 {
            return Err(OpenError::Internal(
                "source ended earlier than expected while copying".into(),
            ));
        }
        out.write_all(&buf[..n])
            .map_err(|e| OpenError::Io(IoCause::new(&e)))?;
        left -= n as u64;
    }
    Ok(())
}

/// **按块重放**（分块页保存的唯一正路）：只重写脏行所在的那一段，其余字节原样照抄。
///
/// ## 为什么要它（而不是复用 `replay_stream`）
///
/// `replay_stream` 按**全局行号**匹配步骤：它从文件头顺序读、数行，读到脏行再改。
/// 这在跳读过的分块页上不成立——跳到 50% 时，"这是文件第几行"要前面每块的行数，
/// 而那份账没有（游标只有"连续已知前缀"）。**块号 + 块内行号**才是恒可知的坐标。
///
/// ## 单元：脏块扩到"整行"
///
/// 块边界是 5 MB 的字节边界，很少落在行尾，所以一个块的首/尾可能是半行：
///
/// - 脏块的**首行是从上一块延续过来**的（`tail_open(上一块)`）→ 单元往前扩，
///   扩到那一行的行首（否则只改半行，前半截还是旧内容）；
/// - 脏块的**末行延续到下一块** → 单元往后扩到那一行的行尾。
///
/// 扩完的单元从行首起、到行尾止，单元内的行都是完整的，于是"第几行"是可数的。
///
/// ## 代价
///
/// 读的字节数 = 单元大小（通常 1~3 块），内存 O(单元)，与文件多大无关；
/// 其余部分**整块 memcpy**，不解码、不切行、不碰编码器——那才是"未改字节不动"的保证。
pub fn replay_units<W: std::io::Write>(
    src_path: &str,
    out: &mut W,
    block_bytes: usize,
    enc: Detected,
    codepage: Option<u32>,
    had_bom: bool,
    total_bytes: u64,
    tail_open: &[Option<bool>],
    edits: &[(usize, Vec<(u32, RowEdit)>)],
) -> Result<ReplayStats, OpenError> {
    let block_bytes = block_bytes.max(1) as u64;
    let mut f = std::fs::File::open(src_path)
        .map_err(|e| OpenError::Io(IoCause::new(&e)))?;
    // BOM 原样搬（它不属于任何一行）
    let bom = if had_bom {
        let head = read_range(&mut f, 0, 4).map_err(|e| OpenError::Io(IoCause::new(&e)))?;
        bom_len(enc, &head) as u64
    } else {
        0
    };
    if bom > 0 {
        copy_range(&mut f, out, 0, bom)?;
    }
    let body = total_bytes.saturating_sub(bom);

    // ---- 把脏块聚成单元（相邻块并成一个，再按"半行"往两头扩）----
    let mut units: Vec<(usize, usize)> = Vec::new(); // [首块, 尾块]（含）
    for (b, _rows) in edits {
        let b = *b;
        match units.last_mut() {
            Some(u) if b <= u.1 + 1 => u.1 = b, // 挨着（或同一块）→ 并进同一个单元
            _ => units.push((b, b)),
        }
    }
    // 记住"这个单元是往两头扩出来的，还是本来就紧贴块边界"。
    //
    // 两者的区别在下面切行首/行尾时是决定性的：**没扩过的单元，切点必须落在块边界上**。
    // 不这么定，巨行段（整块同一行、两侧都没有行尾）会把自己的字节算进邻居的"行"里——
    // 改一行、隔壁段被覆盖，就是 2026-11-20 那个 517 字节 → 32 字节的毁行。
    let first_blocks: Vec<usize> = units.iter().map(|u| u.0).collect();
    for u in units.iter_mut() {
        // 尾部：这块的末行延续到下一块 → 扩一块；一直扩到"不延续"为止。
        // `tail_open` 的口径是"**这块能不能独立重放**"：巨行段与"自成一行的尾段"
        // 都是 `false`，所以扩到这里就停。
        while u.1 + 1 < tail_open.len() && tail_open[u.1] == Some(true) {
            u.1 += 1;
        }
        // 首部：这块的首行是从上一块延续过来的 → 往前扩
        while u.0 > 0 && tail_open[u.0 - 1] == Some(true) {
            u.0 -= 1;
        }
    }
    let expanded_back: Vec<bool> = units
        .iter()
        .zip(&first_blocks)
        .map(|(u, b)| u.0 < *b)
        .collect();

    // 新插入的行用哪种行尾：**从文件头看一次**，不按块重扫。
    // 恒用 `\n` 的后果是 CRLF 文件里插一行就变成混排行尾——用户看不出来，
    // 但下一版 diff 会把那一行当成"改过"（行尾变了）。
    let head_bytes = read_range(&mut f, 0, total_bytes.min(64 * 1024))
        .map_err(|e| OpenError::Io(IoCause::new(&e)))?;
    let eol = first_eol(&head_bytes, enc);
    let eol_text = if eol.contains(&0x0D) { "\r\n" } else { "\n" };

    let mut stats = ReplayStats::default();
    let mut written = bom; // 已经写出去多少字节（绝对偏移）
    for (ui, (b0, b1)) in units.iter().copied().enumerate() {
        let want_start = bom + b0 as u64 * block_bytes;
        let want_end = (bom + (b1 as u64 + 1) * block_bytes).min(total_bytes);
        // 扫描窗：单元两侧各多读一块，用来把边界挪到行首/行尾
        let scan_lo = want_start.saturating_sub(block_bytes).max(bom);
        let scan_hi = (want_end + block_bytes).min(total_bytes);
        let buf = read_range(&mut f, scan_lo, scan_hi - scan_lo)
            .map_err(|e| OpenError::Io(IoCause::new(&e)))?;
        let starts = line_starts(&buf, enc);

        // 单元起点 = 最后一个 <= want_start 的行首（文件头就是 0）。
        //
        // **没往前扩过**（上一块不是"敞着的"）→ 起点必须落在本单元第一块的块首：
        // 那一块的开头是别人的下半截（巨行段的续段、或自成一行的尾段），不是我们能切的地方。
        let want_start_rel = (want_start - scan_lo) as usize;
        let start_rel = if want_start == bom {
            0
        } else {
            let k = starts.partition_point(|&s| (scan_lo + s as u64) <= want_start);
            let found = if k == 0 {
                return Err(OpenError::Internal(
                    "no line start before the dirty row (row longer than one block); cannot save by block"
                        .into(),
                ));
            } else {
                starts[k - 1]
            };
            if expanded_back[ui] {
                found
            } else {
                found.max(want_start_rel)
            }
        };
        // 单元终点 = 第一个 >= want_end 的行首；没有就是文件尾。
        //
        // 同样**不许越过本单元最后一块的块尾**：最后一块的末行如果没在行尾结束、
        // 又不会跟下一块拼（巨行段），那块尾巴就是它自己的内容，多算进去同样是改错行。
        let end_rel = starts
            .iter()
            .copied()
            .find(|&s| (scan_lo + s as u64) >= want_end)
            .unwrap_or(buf.len())
            .min((want_end - scan_lo) as usize);
        let unit_start = scan_lo + start_rel as u64;
        let unit = &buf[start_rel..end_rel.max(start_rel)];

        // ---- 单元内的行号：块起点落在第几行 ----
        let inside = line_starts(unit, enc);
        let line_of_block = |b: usize| -> usize {
            let rel = (bom + b as u64 * block_bytes).saturating_sub(unit_start) as usize;
            let k = inside.partition_point(|&s| s <= rel);
            k.saturating_sub(1)
        };

        // ---- 组装步骤：先收"改/删"，再按行号顺序拼上插入 ----
        //
        // 分两遍是为了**顺序确定**：同一行可能先报 `InsertAfter` 后报 `Replace`，
        // 一遍扫过去就会既补 `Keep` 又补 `Replace`（同一行两条步骤 = 内容重复）。
        let mut head: Vec<Step> = Vec::new(); // 文件最前面的插入（块 0 的哨兵）
        let mut changed: std::collections::BTreeMap<usize, Step> = Default::default();
        let mut inserts: std::collections::BTreeMap<usize, Vec<String>> = Default::default();
        // 断行：巨行段之后的插入，行尾要写在新行**前面**
        let mut breaks: std::collections::BTreeMap<usize, Vec<String>> = Default::default();
        for (b, rows) in edits.iter().filter(|(b, _)| *b >= b0 && *b <= b1) {
            let base = line_of_block(*b);
            for (row, edit) in rows {
                if *row == BEFORE_FIRST {
                    if *b != 0 {
                        continue; // 只有块 0 认这个哨兵
                    }
                    // 文件最开头没有"上一行"可断——两种插入都按普通插入写（内容 + 行尾）
                    if let RowEdit::InsertAfter(lines) | RowEdit::BreakAfter(lines) = edit {
                        for l in lines {
                            head.push(Step::Insert(l.clone()));
                        }
                    }
                    continue;
                }
                let idx = base + *row as usize;
                if idx >= inside.len() {
                    return Err(OpenError::Internal(format!(
                        "edit block {b} row {row} out of range (block has {} rows)",
                        inside.len()
                    )));
                }
                match edit {
                    RowEdit::Replace(t) => {
                        changed.insert(idx, Step::Replace(idx, t.clone()));
                    }
                    RowEdit::Drop => {
                        changed.insert(idx, Step::Drop(idx));
                    }
                    RowEdit::InsertAfter(lines) => {
                        inserts.entry(idx).or_default().extend(lines.iter().cloned());
                    }
                    RowEdit::BreakAfter(lines) => {
                        breaks.entry(idx).or_default().extend(lines.iter().cloned());
                    }
                }
            }
        }
        let mut steps = head;
        let ids: std::collections::BTreeSet<usize> = changed
            .keys()
            .chain(inserts.keys())
            .chain(breaks.keys())
            .copied()
            .collect();
        for idx in ids {
            // ---- 这一行本身 ----
            match (changed.get(&idx), breaks.get(&idx)) {
                // 改过 + 断行：**行尾折进替换文本**。
                //
                // 为什么不在 `Replace` 后面再来一条 `Break`：`Replace` 已经把这一行
                // 吃掉了，`Break` 会再"搬一次本行"，内容就重复了。
                // 折进来正好等价：段没有行尾，所以 `内容 + 行尾 + 新行` 写出去就是
                // "在这一行中间断了行"。
                (Some(Step::Replace(_, t)), Some(lines)) => {
                    let mut t = t.clone();
                    for l in lines {
                        t.push_str(eol_text);
                        t.push_str(l);
                    }
                    steps.push(Step::Replace(idx, t));
                }
                (Some(st), Some(_)) => steps.push(st.clone()), // 删了就删了，断行没有意义
                (Some(st), None) => steps.push(st.clone()),
                // 没改内容、只断行：本行原样搬过去，再写"行尾 + 新行"
                (None, Some(lines)) => steps.push(Step::Break(idx, lines.join(eol_text))),
                // 锚在"没改过的行"之后：先把那一行搬过去，插入才落在它后面
                // （不补 `Keep` 就落到它前面——内容是新的、顺序错了）。
                (None, None) => {
                    if inserts.contains_key(&idx) {
                        steps.push(Step::Keep(idx));
                    }
                }
            }
            // ---- 普通插入（行尾在本行之后） ----
            if let Some(lines) = inserts.get(&idx) {
                for l in lines {
                    steps.push(Step::Insert(l.clone()));
                }
            }
        }

        // 临时追踪（PC_TRACE_STEPS=1）：看清"段内回车"到底算成了哪几步
        if std::env::var("PC_TRACE_STEPS").is_ok() {
            eprintln!(
                "[unit] blocks {b0}..{b1} unit_start={unit_start} len={} steps={:?} eol={:?}",
                unit.len(),
                steps,
                eol
            );
        }
        // 写：照抄到单元起点 → 重放单元 → 继续
        copy_range(&mut f, out, written, unit_start - written)?;
        let piece = replay_with_eol(unit, enc, codepage, false, &steps, eol)?;
        out.write_all(&piece)
            .map_err(|e| OpenError::Io(IoCause::new(&e)))?;
        stats.dirty_blocks += count_blocks(unit.len(), block_bytes as usize);
        written = scan_lo + end_rel as u64;
    }
    // 尾巴照抄
    copy_range(&mut f, out, written, total_bytes - written)?;
    let dirty_bytes: u64 = stats.dirty_blocks as u64 * block_bytes;
    stats.clean_blocks = count_blocks(
        (body.saturating_sub(dirty_bytes)) as usize,
        block_bytes as usize,
    );
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试用临时文件（放在系统临时目录下自己的子目录里）。
    fn tmp(name: &str, bytes: &[u8]) -> String {
        let dir = std::env::temp_dir().join("pc_replay_tests");
        std::fs::create_dir_all(&dir).expect("建临时目录");
        let p = dir.join(name);
        std::fs::write(&p, bytes).expect("写临时文件");
        p.to_string_lossy().to_string()
    }

    fn steps(v: &[(usize, &str)]) -> Vec<Step> {
        v.iter().map(|(n, t)| Step::Replace(*n, t.to_string())).collect()
    }

    /// **未改的行逐字节相同**：包括行尾多余空格、CRLF 与 LF 混用。
    #[test]
    fn untouched_lines_are_copied_byte_for_byte() {
        // 故意混用行尾 + 行尾空格 + 制表符
        let orig = b"alpha  \r\nbeta\tgamma\n  delta   \r\n";
        let out = replay(orig, Detected::Utf8, None, false, &steps(&[(1, "BETA")])).unwrap();
        assert_eq!(
            out,
            b"alpha  \r\nBETA\n  delta   \r\n".to_vec(),
            "只该换第 2 行的内容，行尾（\\n）与原样字节都不许动"
        );
        // 逐字节核对：删掉被改的那段，两边完全一致
        assert!(out.starts_with(b"alpha  \r\n"), "第一行一个字节都不许变");
        assert!(out.ends_with(b"  delta   \r\n"), "末行一个字节都不许变");
    }

    /// 改一行不改行尾：原行是 CRLF，改完还是 CRLF。
    #[test]
    fn replace_keeps_the_original_eol() {
        let orig = b"one\r\ntwo\r\n";
        let out = replay(orig, Detected::Utf8, None, false, &steps(&[(0, "ONE")])).unwrap();
        assert_eq!(out, b"ONE\r\ntwo\r\n".to_vec());
    }

    /// 删一行：只少那一行的字节。
    #[test]
    fn drop_removes_exactly_one_line() {
        let orig = b"a\nb\nc\n";
        let out = replay(orig, Detected::Utf8, None, false, &[Step::Drop(1)]).unwrap();
        assert_eq!(out, b"a\nc\n".to_vec());
    }

    /// 插入一行：位置对、内容对。
    #[test]
    fn insert_lands_in_place() {
        let orig = b"a\nc\n";
        let out = replay(
            orig,
            Detected::Utf8,
            None,
            false,
            &[Step::Keep(0), Step::Insert("b".into()), Step::Keep(1)],
        )
        .unwrap();
        assert_eq!(out, b"a\nb\nc\n".to_vec());
    }

    /// **编码不换**：GBK 文件改中文，写回去仍是 GBK 字节。
    #[test]
    fn keeps_the_original_encoding() {
        let orig: Vec<u8> = vec![
            0xD6, 0xD0, 0xCE, 0xC4, b'\n', // 中文
            0xB2, 0xE2, 0xCA, 0xD4, b'\n', // 测试
        ];
        let out = replay(
            &orig,
            Detected::Ansi,
            Some(936),
            false,
            &steps(&[(0, "汉字")]),
        )
        .unwrap();
        // 汉字 = BABA D7D6
        assert_eq!(
            out,
            vec![0xBA, 0xBA, 0xD7, 0xD6, b'\n', 0xB2, 0xE2, 0xCA, 0xD4, b'\n'],
            "改的那行按 GBK 编码，没改的那行原样"
        );
    }

    /// BOM 单独搬：UTF-8 BOM 三字节仍在最前面，且只出现一次。
    #[test]
    fn bom_is_kept_once() {
        let mut orig = vec![0xEF, 0xBB, 0xBF];
        orig.extend_from_slice(b"a\nb\n");
        let out = replay(&orig, Detected::Utf8Bom, None, true, &steps(&[(1, "B")])).unwrap();
        assert_eq!(&out[..3], &[0xEF, 0xBB, 0xBF]);
        assert_eq!(out, b"\xEF\xBB\xBFa\nB\n".to_vec());
    }

    /// 末行没有行尾：不补。
    #[test]
    fn no_trailing_eol_is_preserved() {
        let orig = b"a\nb";
        let out = replay(orig, Detected::Utf8, None, false, &steps(&[(0, "A")])).unwrap();
        assert_eq!(out, b"A\nb".to_vec(), "末行本来没有换行，重放也不许补");
    }

    /// **切点校验**：切在汉字中间必须被认出来（GBK 尤其危险——不报错，只是全错位）。
    #[test]
    fn cut_must_be_a_char_boundary() {
        // GBK「中文」= D6 D0 CE C4，加行尾
        let body = vec![0xD6, 0xD0, 0xCE, 0xC4, b'\n', b'a', b'\n'];
        assert!(is_safe_cut(&body, 0, Detected::Ansi), "文件头永远安全");
        assert!(!is_safe_cut(&body, 1, Detected::Ansi), "「中」的尾字节上不能切");
        assert!(!is_safe_cut(&body, 3, Detected::Ansi), "「文」的尾字节上不能切");
        assert!(is_safe_cut(&body, 5, Detected::Ansi), "换行之后是行首");

        // UTF-8「中」= E4 B8 AD
        let u8b = vec![0xE4, 0xB8, 0xAD, b'\n', b'x'];
        assert!(!is_safe_cut(&u8b, 1, Detected::Utf8), "续字节上不能切");
        assert!(!is_safe_cut(&u8b, 2, Detected::Utf8));
        assert!(is_safe_cut(&u8b, 4, Detected::Utf8));
    }

    /// **块边界劈开汉字**：脏行在下一块，保存出来的字节必须还能正确解码。
    #[test]
    fn block_split_inside_a_character_still_saves_cleanly() {
        // 「中文中文\n」= 9 字节；块取 5 → 块边界落在「中」的中间
        let text = "中文中文\n中文中文\n";
        let orig = crate::text_load::encode(text, Detected::Ansi, Some(936)).expect("编码");
        let steps = vec![Step::Replace(1, "汉字".into())];
        let r = replay_blocks(&orig, 5, Detected::Ansi, Some(936), false, &steps);
        let out = match r {
            Ok(Some((out, _))) => out,
            Ok(None) => {
                // 回退路径也要正确
                replay(&orig, Detected::Ansi, Some(936), false, &steps).expect("重放")
            }
            Err(e) => panic!("重放失败：{e:?}"),
        };
        // 解回来必须是「中文中文 / 汉字」——乱一个字节这里就过不去
        let decoded = crate::text_load::decode(&out);
        assert!(!decoded.degraded, "解出替换符 = 切点切坏了");
        assert_eq!(decoded.text, "中文中文\n汉字\n");
    }

    /// **1 GB 只有末尾几块变了**：前面全部走"整块照抄"，只有末尾那块拆行。
    #[test]
    fn clean_blocks_are_copied_whole() {
        // 4 块 × 16 字节，每块 2 行
        let mut orig = Vec::new();
        for b in 0..4 {
            orig.extend_from_slice(format!("b{b}-l0----------\n").as_bytes());
            orig.extend_from_slice(format!("b{b}-l1----------\n").as_bytes());
        }
        // 每行 16 字节 → 块取 32 = 每块 2 行，共 4 块
        assert_eq!(orig.len() % 32, 0);
        // 只改最后一块的第 2 行（全局行号 7）
        let steps = vec![Step::Replace(7, "CHANGED".into())];
        let (out, stats) = replay_blocks(&orig, 32, Detected::Utf8, None, false, &steps)
            .unwrap()
            .expect("不该回退");
        assert_eq!(stats.clean_blocks, 3, "前三块整块照抄");
        assert_eq!(stats.dirty_blocks, 1, "只有最后一块拆了行");
        // 前三块的字节完全没动
        assert_eq!(&out[..96], &orig[..96], "前三块（96 字节）一个字节都不许变");
        assert!(out.ends_with(b"CHANGED\n"));
    }

    /// 完全没改动：**全走快路**，输出与原文件逐字节相同。
    #[test]
    fn no_changes_copies_everything() {
        let orig = b"aaa\nbbb\nccc\nddd\n";
        let (out, stats) = replay_blocks(orig, 8, Detected::Utf8, None, false, &[])
            .unwrap()
            .expect("不该回退");
        assert_eq!(out, orig.to_vec());
        assert_eq!(stats.dirty_blocks, 0);
        assert_eq!(stats.clean_blocks, 2);
    }

    /// **块尾半截行不再回退**：单元会带上下一块一起处理，行号不错位。
    ///
    /// 之前这条是 `Ok(None)`（整文件回退）；现在按单元切，跨块的行在单元内是完整的。
    #[test]
    fn half_line_at_block_end_is_handled_in_a_unit() {
        // 块 8：块 0 = "aaa\nbbb\n"，块 1 = "ccc"（半截、到文件尾）
        let orig = b"aaa\nbbb\nccc";
        let steps = vec![Step::Replace(2, "CCC".into())];
        let (out, stats) = replay_blocks(orig, 8, Detected::Utf8, None, false, &steps)
            .unwrap()
            .expect("不该再回退");
        assert_eq!(out, b"aaa\nbbb\nCCC".to_vec());
        assert_eq!(stats.dirty_blocks, 1);
        assert_eq!(stats.clean_blocks, 1, "前一块整块照抄");
    }

    /// 跨块的行被改：单元把两块连起来，行号才不会错。
    #[test]
    fn line_spanning_blocks_is_replaced_as_one_line() {
        // "aaa\nbbb\n" = 8 字节正好一块；再 "cccc\nddd\n"，块 8 → 块 1 = "cccc\nddd\n"? 
        // 构造：块 8，"aaaa\nbb" + "bb\ncccc\n" → 第二块首行是第一块最后那行的延续
        let orig = b"aaaa\nbbbb\ncccc\n";
        // 块 6 → 块 0 = "aaaa\nb"（敞着），块 1 = "bbb\ncc"（敞着），块 2 = "cc\n"
        let steps = vec![Step::Replace(1, "BBBB".into())];
        let (out, _) = replay_blocks(orig, 6, Detected::Utf8, None, false, &steps)
            .unwrap()
            .expect("不该回退");
        assert_eq!(out, b"aaaa\nBBBB\ncccc\n".to_vec(), "跨块的那一行整体替换");
    }

    /// **干净块确实整块照抄**：多块文件只改一行，`clean_blocks` 必须 > 0。
    ///
    /// 这条在界面层暂时验不了（分块加载的页是只读的，保存被闸门挡住），
    /// 所以放在库层：只要 `SaveRow.dirty` 报得准，这里就该走快路。
    #[test]
    fn dirty_flags_let_clean_blocks_skip_encoding() {
        let mut orig = Vec::new();
        for i in 0..200 {
            orig.extend_from_slice(format!("line-{i:04} 内容填充\n").as_bytes());
        }
        let p = tmp("fastpath.txt", &orig);
        // 只改第 100 行，其余全是 Keep
        let mut rows = Vec::new();
        for i in 0..200u32 {
            let text = if i == 100 {
                "CHANGED".to_string()
            } else {
                format!("line-{i:04} 内容填充")
            };
            let mut r = SaveRow::normal(i, text);
            r.dirty = i == 100;
            rows.push(r);
        }
        let steps = steps_from_save_rows(&rows, 200);
        let mut out: Vec<u8> = Vec::new();
        let stats = replay_stream(&p, &mut out, 1024, Detected::Utf8, None, false, orig.len() as u64, &steps)
            .expect("流式");
        assert!(stats.clean_blocks > 0, "干净块没走快路：{:?}", stats);
        assert!(stats.dirty_blocks >= 1, "改的那一块应当是脏的");
        let got = String::from_utf8(out).expect("UTF-8");
        let lines: Vec<&str> = got.lines().collect();
        assert_eq!(lines[100], "CHANGED");
        assert_eq!(lines[99], "line-0099 内容填充");
        assert_eq!(lines.len(), 200);
        let _ = std::fs::remove_file(&p);
    }

    /// **保存管线端到端**：改一行 → 落盘 → 读回来，未改的行一个字节都不许变。
    ///
    /// 这条走的是真实保存路径的组合：`steps_from_save_rows` → `replay_stream` → 文件。
    /// 编辑器的接线（`save_rows`）不在这一层，但它产的正是 `SaveRow`，口径一致。
    #[test]
    fn save_pipeline_keeps_untouched_bytes() {
        // 原文件：混用行尾 + 行尾空格（这些最容易被"整篇重写"抹掉）
        let orig = b"alpha  \r\nbeta\ngamma   \r\ndelta\n";
        let p = tmp("pipeline.txt", orig);
        let rows = vec![
            SaveRow::normal(0, "alpha  "),
            SaveRow::normal(1, "BETA"), // 只改这一行
            SaveRow::normal(2, "gamma   "),
            SaveRow::normal(3, "delta"),
        ];
        let steps = steps_from_save_rows(&rows, 4);
        let mut out: Vec<u8> = Vec::new();
        replay_stream(&p, &mut out, 8, Detected::Utf8, None, false, orig.len() as u64, &steps)
            .expect("重放");
        assert_eq!(
            out,
            b"alpha  \r\nBETA\ngamma   \r\ndelta\n".to_vec(),
            "未改的三行（含行尾空格与 CRLF）必须逐字节不变"
        );
        let _ = std::fs::remove_file(&p);
    }

    /// **流式与内存版必须产出同样的字节**（两条路各写一遍，对不上就是切错了）。
    #[test]
    fn stream_matches_in_memory() {
        // 8 块 × 16 字节，改中间与末尾各一行
        let mut orig = Vec::new();
        for i in 0..16 {
            orig.extend_from_slice(format!("line-{i:02}------\n").as_bytes());
        }
        let p = tmp("stream.txt", &orig);
        let steps = vec![Step::Replace(3, "THREE".into()), Step::Replace(14, "FOURTEEN".into())];

        let (mem, stats_mem) =
            replay_blocks(&orig, 16, Detected::Utf8, None, false, &steps).unwrap().unwrap();
        let mut got: Vec<u8> = Vec::new();
        let stats_stream = replay_stream(
            &p,
            &mut got,
            16,
            Detected::Utf8,
            None,
            false,
            orig.len() as u64,
            &steps,
        )
        .expect("流式");
        assert_eq!(got, mem, "流式与内存版产出不同");
        // 单元边界两侧可以差一点（内存版按块内最后一个 LF 切，流式版按读到的最后
        // 一个 LF 切），但**总块数必须一致**——否则说明有一边漏了/多算了块。
        assert_eq!(
            stats_stream.clean_blocks + stats_stream.dirty_blocks,
            stats_mem.clean_blocks + stats_mem.dirty_blocks
        );
        let _ = std::fs::remove_file(&p);
    }

    /// 相邻脏行并成一段；中间隔一行干净就断成两段（**不吞干净行**）。
    #[test]
    fn runs_merge_only_adjacent_lines() {
        // 3,4,5 连成一段；7 单独；9,10 连成一段；乱序输入也要对
        let runs = runs_of(&[9, 3, 10, 7, 4, 5]);
        assert_eq!(
            runs,
            vec![
                Run { start: 3, end: 6 },
                Run { start: 7, end: 8 },
                Run { start: 9, end: 11 },
            ]
        );
        assert_eq!(runs[0].len(), 3);
    }

    /// 空输入 = 没有段（不是"一段空段"）。
    #[test]
    fn no_dirty_lines_means_no_runs() {
        assert!(runs_of(&[]).is_empty());
    }

    /// 重复行号（同一行改两次）只算一次。
    #[test]
    fn duplicate_lines_collapse() {
        assert_eq!(runs_of(&[2, 2, 2]), vec![Run { start: 2, end: 3 }]);
    }

    /// **删除的行号不变**：`Drop` 之后，后面的原行切点仍然落在行首上。
    #[test]
    fn deleted_row_keeps_its_file_number() {
        // 原 4 行，删掉第 2 行（file_no = 1）
        let rows = vec![
            SaveRow::normal(0, "a"),
            SaveRow::deleted(1),
            SaveRow::normal(2, "c"),
            SaveRow::normal(3, "d"),
        ];
        let steps = steps_from_save_rows(&rows, 4);
        assert_eq!(
            steps,
            vec![
                Step::Replace(0, "a".into()),
                Step::Drop(1),
                Step::Replace(2, "c".into()),
                Step::Replace(3, "d".into()),
            ]
        );
        let out = replay(b"a\nb\nc\nd\n", Detected::Utf8, None, false, &steps).unwrap();
        assert_eq!(out, b"a\nc\nd\n".to_vec(), "只少了被删的那一行");
    }

    /// **插入行锚在"前一条原行"之后**：位置由行表顺序决定。
    #[test]
    fn inserted_row_goes_after_its_anchor() {
        let rows = vec![
            SaveRow::normal(0, "a"),
            SaveRow::inserted(Some(0), "NEW"),
            SaveRow::normal(1, "b"),
        ];
        let steps = steps_from_save_rows(&rows, 2);
        assert_eq!(
            steps,
            vec![
                Step::Replace(0, "a".into()),
                Step::Insert("NEW".into()),
                Step::Replace(1, "b".into()),
            ]
        );
        let out = replay(b"a\nb\n", Detected::Utf8, None, false, &steps).unwrap();
        assert_eq!(out, b"a\nNEW\nb\n".to_vec());
    }

    /// `Insert` 的位置**只由步骤序列里的顺序**决定（它自身没有行号）。
    ///
    /// 单元内为了把拆出去的 `Keep` 合并回来会排一次序——那次排序**不能按行号**：
    /// `Insert` 的 `line_no()` 是 `None`，按 `unwrap_or(MAX)` 排会跑到所有脏行之后，
    /// 于是"在某行**之前**插一行"变成"在所有脏行**之后**插一行"，存出来的字节行序
    /// 反了（2026-11-27 实测：粘贴 `P`/`Q` 存成 `Qa`/`P`，`s155` T4）。
    #[test]
    fn insert_before_a_dirty_row_keeps_its_place_in_the_stream() {
        let orig = b"a\nb\nc\n";
        let path = tmp("stream_insert_before.txt", orig);
        let mut out: Vec<u8> = Vec::new();
        // 行表是 [P(新行), Qa(替换第 0 行), b, c] 时产出的正是这个形状
        let steps = vec![Step::Insert("P".into()), Step::Replace(0, "Qa".into())];
        replay_stream(
            &path,
            &mut out,
            5 * 1024 * 1024,
            Detected::Utf8,
            None,
            false,
            orig.len() as u64,
            &steps,
        )
        .expect("流式重放");
        assert_eq!(out, b"P\nQa\nb\nc\n".to_vec(), "插入行必须留在被替换的那一行之前");
    }

    /// 行号倒退（行被拆/并过）→ 返回空，调用方回退整篇。
    #[test]
    fn out_of_order_rows_fall_back() {
        let rows = vec![
            SaveRow::normal(2, "x"),
            SaveRow::normal(1, "y"), // 倒退
        ];
        assert!(steps_from_save_rows(&rows, 3).is_empty());
    }

    /// 从行表生成步骤：改动行 Replace，缺失行 Drop，新行 Insert。
    #[test]
    fn steps_from_editor_rows() {
        // 原 4 行；编辑器里：0 改成 X，1 被删（没出现），插一行 NEW，2、3 不动
        let rows = vec![
            (Some(0), "X".to_string()),
            (None, "NEW".to_string()),
            (Some(2), "c".to_string()),
            (Some(3), "d".to_string()),
        ];
        let s = steps_from_rows(&rows, 4);
        assert_eq!(
            s,
            vec![
                Step::Replace(0, "X".into()),
                Step::Insert("NEW".into()),
                Step::Drop(1),
                Step::Replace(2, "c".into()),
                Step::Replace(3, "d".into()),
            ]
        );
        // 走一遍真数据，确认结果就是"删了第 1 行、插了一行"
        let orig = b"a\nb\nc\nd\n";
        let out = replay(orig, Detected::Utf8, None, false, &s).unwrap();
        assert_eq!(out, b"X\nNEW\nc\nd\n".to_vec());
    }
    // ------------------------------------------------ 按块重放（分块页保存）

    /// 跑一次按块重放，返回 (结果字节, 统计)。
    fn units_run(
        name: &str,
        orig: &[u8],
        block: usize,
        enc: Detected,
        tail_open: &[Option<bool>],
        edits: &[(usize, Vec<(u32, RowEdit)>)],
    ) -> (Vec<u8>, ReplayStats) {
        let path = tmp(name, orig);
        let mut out: Vec<u8> = Vec::new();
        let st = replay_units(
            &path,
            &mut out,
            block,
            enc,
            None,
            false,
            orig.len() as u64,
            tail_open,
            edits,
        )
        .expect("按块重放");
        (out, st)
    }

    /// **只改一块里的一行**：其余字节逐字节不动（这是"未改字节不动"的最小证据）。
    ///
    /// 块取 15 字节：块 0 正好收在第三行的行尾（`aaaa\nbbbb\ncccc\n`），
    /// 于是"干净块整段照抄"这条一定被打到（`clean_blocks` 必须 ≥ 1）。
    #[test]
    fn block_edit_keeps_everything_else_byte_for_byte() {
        let orig = b"aaaa\nbbbb\ncccc\ndddd\n";
        let (out, st) = units_run(
            "units_one_row.txt",
            orig,
            15,
            Detected::Utf8,
            &[Some(false), Some(false)],
            &[(0, vec![(1, RowEdit::Replace("BBBB".into()))])],
        );
        assert_eq!(out, b"aaaa\nBBBB\ncccc\ndddd\n".to_vec());
        assert!(st.clean_blocks > 0, "其余的块必须整段照抄：{st:?}");
    }

    /// 块边界**切开一行**：改那一行时必须把整行都重写（不能只写块内那半截）。
    #[test]
    fn a_line_split_by_the_block_boundary_is_rewritten_whole() {
        let orig = b"aaaa\nbbbb\ncccc\ndddd\n";
        // 16 字节处正好落在 "dddd" 中间：块 0 以 'd' 收尾（敞着），块 1 的首行是拼起来的那行
        let (out, _) = units_run(
            "units_split_line.txt",
            orig,
            16,
            Detected::Utf8,
            &[Some(true), Some(false)],
            &[(1, vec![(0, RowEdit::Replace("整行都换了".into()))])],
        );
        assert_eq!(out, "aaaa\nbbbb\ncccc\n整行都换了\n".as_bytes().to_vec());
    }

    /// 删除 + 插入：删的行连同行尾一起消失，插的行自带行尾。
    #[test]
    fn block_edit_can_drop_and_insert() {
        let orig = b"a\nb\nc\nd\n";
        let (out, _) = units_run(
            "units_drop_insert.txt",
            orig,
            4,
            Detected::Utf8,
            &[Some(false), Some(false)],
            &[(
                0,
                vec![
                    (0, RowEdit::Drop),
                    (1, RowEdit::InsertAfter(vec!["NEW1".into(), "NEW2".into()])),
                ],
            )],
        );
        assert_eq!(out, b"b\nNEW1\nNEW2\nc\nd\n".to_vec());
    }

    /// BOM 只出现一次（改一行之后仍然是 EF BB BF 开头）。
    #[test]
    fn block_edit_keeps_the_bom_once() {
        let orig = b"\xEF\xBB\xBFaaa\nbbb\n";
        let path = tmp("units_bom.txt", orig);
        let mut out = Vec::new();
        replay_units(
            &path,
            &mut out,
            8,
            Detected::Utf8Bom,
            None,
            true,
            orig.len() as u64,
            &[Some(false)],
            &[(0, vec![(1, RowEdit::Replace("BBB".into()))])],
        )
        .unwrap();
        assert_eq!(out, b"\xEF\xBB\xBFaaa\nBBB\n".to_vec());
    }

    /// 末行**没有换行**：改它之后仍然没有（不许顺手补一个）。
    #[test]
    fn last_line_without_eol_stays_without_one() {
        let orig = b"a\nb\nc";
        // 块 0 = "a\nb\n"（整齐收口），块 1 = "c"（末行没有行尾）
        let (out, _) = units_run(
            "units_no_tail.txt",
            orig,
            4,
            Detected::Utf8,
            &[Some(false), Some(false)],
            &[(1, vec![(0, RowEdit::Replace("C".into()))])],
        );
        assert_eq!(out, b"a\nb\nC".to_vec());
    }

    /// GBK：只改一行，其余字节逐字节不动（编码不重猜）。
    #[test]
    fn block_edit_keeps_gbk_bytes_for_untouched_lines() {
        // "中文\n第二行\n" 的 GBK 字节
        let orig: Vec<u8> = vec![
            0xD6, 0xD0, 0xCE, 0xC4, 0x0A, 0xB5, 0xDA, 0xB6, 0xFE, 0xD0, 0xD0, 0x0A,
        ];
        let (out, _) = units_run(
            "units_gbk.txt",
            &orig,
            16,
            Detected::Ansi,
            &[Some(false)],
            &[(0, vec![(0, RowEdit::Replace("中文".into()))])],
        );
        // 那一行内容没变（同样两个汉字），逐字节应等于原文
        assert_eq!(out, orig);
    }

    /// **在没改过的行后面插一行**：插入必须落在它**后面**。
    ///
    /// 这条以前是错的：`Insert` 落在"当前游标"处，而干净行不产生步骤，
    /// 于是游标还停在上一处 → 插入落到锚行**前面**。内容是新的、顺序错了，
    /// 只看内容发现不了（s114 原来没有"插入"这一例）。
    #[test]
    fn inserting_after_a_clean_row_lands_after_it() {
        let rows = vec![
            SaveRow::normal(0, "a"),                     // 没改
            SaveRow::inserted(Some(0), "NEW".to_string()), // 在它后面插一行
            SaveRow::normal(1, "b"),
        ];
        let steps = steps_from_save_rows(&rows, 2);
        let out = replay(b"a\nb\n", Detected::Utf8, None, false, &steps).unwrap();
        assert_eq!(out, b"a\nNEW\nb\n".to_vec());
    }

    /// 同样的形状，在**当前行也改过**时不许多补一条 `Keep`（否则内容重复）。
    #[test]
    fn inserting_after_a_dirty_row_does_not_duplicate_it() {
        let mut r0 = SaveRow::normal(0, "A");
        r0.dirty = true;
        let rows = vec![r0, SaveRow::inserted(Some(0), "NEW".to_string())];
        let steps = steps_from_save_rows(&rows, 2);
        let out = replay(b"a\nb\n", Detected::Utf8, None, false, &steps).unwrap();
        assert_eq!(out, b"A\nNEW\nb\n".to_vec());
    }

    /// **单元不许跨到"自己是一段"的邻居块里**。
    ///
    /// 块 0 的末行没有行尾，又不会跟下一块拼（`tail_open = false`：它就是巨行的一段）
    /// → 它的行范围就到块尾为止。不夹住的话，`line_span` 会一路扫进块 1 的字节，
    /// 于是"改这一段"把下一段一起换掉（2026-11-20 的 517 → 32 字节）。
    #[test]
    fn a_segment_does_not_swallow_the_next_block() {
        let orig = b"aaaabbbbcccc\n";
        let path = tmp("units_segment.txt", orig);
        let mut out: Vec<u8> = Vec::new();
        replay_units(
            &path,
            &mut out,
            4,                  // 块 = 4 字节：块 0/1 都是"整块一行的一部分"
            Detected::Utf8,
            None,
            false,
            orig.len() as u64,
            &[Some(false), Some(false), Some(false)], // 谁都不跟邻居拼
            &[(0, vec![(0, RowEdit::Replace("Z".into()))])],
        )
        .expect("按块重放");
        // 只换掉块 0 的 4 个字节；块 1、块 2 原样。**不加行尾**（那一段本来就没有）
        assert_eq!(out, b"Zbbbbcccc\n".to_vec());
    }

    /// **UTF-16 的插入要给两个字节的行尾**：`eol_of` 原来恒给 `b"\n"`，
    /// 插一行等于往 UTF-16 文件里塞一个孤零零的 `0A`——它与后面的内容重新配对，
    /// 整段错位（而内容看着"多了几个怪字"，极难往"行尾只写了一个字节"上想）。
    #[test]
    fn inserting_a_line_into_utf16_writes_a_two_byte_eol() {
        // "aa\nbb\n" 的 UTF-16LE（无 BOM，BOM 由调用方单独搬）
        let orig: Vec<u8> = vec![0x61, 0x00, 0x61, 0x00, 0x0A, 0x00, 0x62, 0x00, 0x62, 0x00, 0x0A, 0x00];
        let rows = vec![
            SaveRow::normal(0, "aa"),
            SaveRow::inserted(Some(0), "NEW".to_string()),
            SaveRow::normal(1, "bb"),
        ];
        let steps = steps_from_save_rows(&rows, 2);
        let out = replay(&orig, Detected::Utf16LeNoBom, None, false, &steps).unwrap();
        let mut want: Vec<u8> = Vec::new();
        for ch in "aa".encode_utf16() { want.extend_from_slice(&ch.to_le_bytes()); }
        want.extend_from_slice(&[0x0A, 0x00]);
        for ch in "NEW".encode_utf16() { want.extend_from_slice(&ch.to_le_bytes()); }
        want.extend_from_slice(&[0x0A, 0x00]);
        for ch in "bb".encode_utf16() { want.extend_from_slice(&ch.to_le_bytes()); }
        want.extend_from_slice(&[0x0A, 0x00]);
        assert_eq!(out, want);
    }

    /// **UTF-16BE 的行尾也要保住**：`eol_bytes` 原来写死了 LE 的 `0D 00 0A 00`，
    /// BE 的文件走 `Replace` 会把行尾当"没有行尾"丢掉——两行就此粘成一行，
    /// 而内容一个字都没错，最难发现。
    #[test]
    fn be_replace_keeps_its_crlf() {
        let mut orig: Vec<u8> = Vec::new();
        for ch in "aa".encode_utf16() { orig.extend_from_slice(&ch.to_be_bytes()); }
        orig.extend_from_slice(&[0x00, 0x0D, 0x00, 0x0A]);
        for ch in "bb".encode_utf16() { orig.extend_from_slice(&ch.to_be_bytes()); }
        orig.extend_from_slice(&[0x00, 0x0D, 0x00, 0x0A]);
        let out = replay(
            &orig,
            Detected::Utf16BeNoBom,
            None,
            false,
            &[Step::Replace(0, "AA".to_string())],
        )
        .unwrap();
        let mut want: Vec<u8> = Vec::new();
        for ch in "AA".encode_utf16() { want.extend_from_slice(&ch.to_be_bytes()); }
        want.extend_from_slice(&[0x00, 0x0D, 0x00, 0x0A]);
        for ch in "bb".encode_utf16() { want.extend_from_slice(&ch.to_be_bytes()); }
        want.extend_from_slice(&[0x00, 0x0D, 0x00, 0x0A]);
        assert_eq!(out, want);
    }

}
