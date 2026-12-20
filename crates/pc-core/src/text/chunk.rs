//! 块怎么收尾：**先对齐到行尾，实在对不齐才切在字符中间**。
//!
//! ## 为什么块尾要落在换行符上（2026-11-11 晚定）
//!
//! 按字节硬切 5MB，块尾会随机落在某一行中间。那样每块的行表都是"首行残缺、末行残缺"，
//! 块→行 VM 就得记住"这一行上半截在上一块"——记录能做，但**行号会随块大小漂**：
//! 换个块大小，同一个第 N 行落到不同的块里，缩略图、书签、"停在差异"全要跟着重算。
//!
//! 所以规则改成：
//!
//! 1. 先按块大小读一段；
//! 2. **逆向找最后一个换行符**，它之后（含它）就是本块的末尾；
//! 3. 读多出来的那截**不回退，直接丢**，下一块从换行符的下一个字节重新读。
//!
//! 代价是每块可能重读几 KB，换来的是**每一块都以整行开始、以整行结束**。
//! 这不是"只对可视区那三块做"——**所有块都做**。只对可视区做的话，每滚一屏就要
//! 重新对齐一次，块边界不稳定，等于把简单规则换成了会漂的规则。
//!
//! ## 兜底：一整块都没有换行符
//!
//! 一行超过 5MB（【177】的 4MB 单行就在这个量级边上）。这时只能硬切，
//! 尾巴那半个字交给 [`carry_len`] 接到下一块——**块内行不再完整**，
//! 这是本层唯一需要"跨块拼行"的情形，调用方用 [`BlockEnd::NoLine`] 认得出来。
//!
//! 这一层只管"切到哪"，不碰解码器、不读磁盘——所以能脱离平台单测，
//! 而这正是这一段最容易写错的地方（四种编码各有一套规则，UTF-16 还得按对搜）。

/// 块尾的字节该按哪套规则接续。
///
/// 为什么不直接用 `pc_platform::text_load::Detected`：那是平台层的类型（`pc-core` 在它下面，
/// 不能反向依赖）。这里只需区分"尾巴怎么算"，所以单开一个更小的枚举。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TailKind {
    Utf8,
    Utf16Le,
    Utf16Be,
    /// 单字节/双字节混排（GBK、GB18030）：引导字节落在末尾时要留。
    Ansi,
}

/// 这一块切到哪为止。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockEnd {
    /// 截到 `at`（**不含**）。`at` 落在某个行尾之后，所以下一块从行首开始。
    /// `at >= 1` 恒成立——否则调用方会原地打转。
    At(usize),
    /// 这一段里一个行尾都没有（单行超过一块）：只能硬切，
    /// 尾巴交给 [`carry_len`]，块内行不完整。
    NoLine,
}

/// 逆向找最后一个行尾，返回本块的末尾。
///
/// `buf` 要从**字符边界**开始（上一块已经对齐过，BOM 在不在都不影响：BOM 自身
/// 不是行尾字节，UTF-16 的两字节 BOM 也不会打乱按对的步进）。
///
/// 三种行尾都认（`\n` / `\r\n` / 裸 `\r`，见 [`super::lines::Eol`]）：
/// 单字节编码里搜 `0x0A` 或 `0x0D`，这两个字节**不可能出现在多字节序列内部**——
/// UTF-8 的续字节是 `80–BF`，GBK 的尾字节是 `40–7E` 与 `80–FE`，都不含它们。
pub fn block_end(buf: &[u8], kind: TailKind) -> BlockEnd {
    if matches!(kind, TailKind::Utf16Le | TailKind::Utf16Be) {
        return utf16_block_end(buf, matches!(kind, TailKind::Utf16Le));
    }
    // 末尾那个 `\r` 可能是 CRLF 的前半（`\n` 在下一块）：现在截在它后面，
    // 下一块开头就是 `\n`，这一行会被判成 `Cr` 而不是 `CrLf`。行数与内容都对，
    // 但**行尾类型**错——而行尾类型是一项差异判定。宁可往前再找一个行尾，
    // 把这一小截留到下一块重读。
    let last_cr = buf.len().checked_sub(1).filter(|&i| buf[i] == b'\r');
    let mut i = buf.len();
    while i > 0 {
        i -= 1;
        let b = buf[i];
        if b != b'\n' && b != b'\r' {
            continue;
        }
        if Some(i) == last_cr {
            continue;
        }
        return BlockEnd::At(i + 1);
    }
    BlockEnd::NoLine
}

/// UTF-16 版：**按两个字节一组**搜，不能逐字节搜。
///
/// 逐字节搜会在 `U+410A` 这种字符上误命中（LE 的字节是 `0A 41`，首字节就是 `0x0A`），
/// 把一行从中间劈开。按对搜看到的是 `0x410A`，不是 `0x000A`，不会误判。
fn utf16_block_end(buf: &[u8], little: bool) -> BlockEnd {
    let n = buf.len() / 2 * 2;
    let last_cr = (n >= 2).then(|| unit_at(buf, n - 2, little) == 0x000D).unwrap_or(false);
    let mut i = n;
    while i >= 2 {
        i -= 2;
        let u = unit_at(buf, i, little);
        if u != 0x000A && u != 0x000D {
            continue;
        }
        if last_cr && i + 2 == n {
            continue;
        }
        return BlockEnd::At(i + 2);
    }
    BlockEnd::NoLine
}

fn unit_at(buf: &[u8], i: usize, little: bool) -> u16 {
    let pair = [buf[i], buf[i + 1]];
    if little {
        u16::from_le_bytes(pair)
    } else {
        u16::from_be_bytes(pair)
    }
}

/// 把一段（从字符边界开始的）字节**切成行**，返回每行的 `[起, 止)` 字节范围。
///
/// 为什么不用 `Lines::split` 再回头数字节：`split` 吃的是 `&str`，丢掉了字节位置，
/// 而下一块的起点**必须是文件里的绝对字节**（接续点要用）。反过来先切字节再逐行解码，
/// 位置天然就有。
///
/// 与 `Lines::split` 必须**逐字一致**（三态行尾、末尾无换行也算一行、以行尾结束时
/// 不补空行）——两条切行逻辑分叉的话，同一份文件会切出不同的行数，
/// 而行数是比对的输入。判据里有一条专门拿两者对拍。
pub fn line_spans(buf: &[u8], kind: TailKind) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0usize;
    if matches!(kind, TailKind::Utf16Le | TailKind::Utf16Be) {
        let little = kind == TailKind::Utf16Le;
        let n = buf.len() / 2 * 2;
        let mut i = 0usize;
        while i < n {
            let u = unit_at(buf, i, little);
            if u == 0x000D {
                // `\r\n` 是一个行尾，单独一个 `\r` 也是。
                let mut end = i + 2;
                if end < n && unit_at(buf, end, little) == 0x000A {
                    end += 2;
                }
                out.push((start, end));
                start = end;
                i = end;
                continue;
            }
            if u == 0x000A {
                out.push((start, i + 2));
                start = i + 2;
                i += 2;
                continue;
            }
            i += 2;
        }
        if start < n {
            out.push((start, n));
        }
        return out;
    }
    let mut i = 0usize;
    while i < buf.len() {
        if buf[i] == b'\r' {
            let end = if buf.get(i + 1) == Some(&b'\n') {
                i + 2
            } else {
                i + 1
            };
            out.push((start, end));
            start = end;
            i = end;
            continue;
        }
        if buf[i] == b'\n' {
            out.push((start, i + 1));
            start = i + 1;
            i += 1;
            continue;
        }
        i += 1;
    }
    // 末尾没有行尾的那一段也是一行；以行尾结束时不再补空行。
    if start < buf.len() {
        out.push((start, buf.len()));
    }
    out
}

/// 这段字节里**第一个行尾之后**的位置。找不到行尾返回 `None`。
///
/// 往回读要它（[`crate::text::block`] 的反向操作）：`at` 是行首，要从它往前摸一块，
/// 起点必须落在**行首**上——取"这段里第一个行尾之后"就保证了这一点
/// （而"最后一个行尾"是往前切块用的，方向相反，别混）。
pub fn first_line_end(buf: &[u8], kind: TailKind) -> Option<usize> {
    if matches!(kind, TailKind::Utf16Le | TailKind::Utf16Be) {
        let little = kind == TailKind::Utf16Le;
        let n = buf.len() / 2 * 2;
        let mut i = 0usize;
        while i < n {
            let u = unit_at(buf, i, little);
            if u == 0x000D {
                let mut end = i + 2;
                if end < n && unit_at(buf, end, little) == 0x000A {
                    end += 2;
                }
                return Some(end);
            }
            if u == 0x000A {
                return Some(i + 2);
            }
            i += 2;
        }
        return None;
    }
    let mut i = 0usize;
    while i < buf.len() {
        match buf[i] {
            b'\r' => {
                return Some(if buf.get(i + 1) == Some(&b'\n') { i + 2 } else { i + 1 });
            }
            b'\n' => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// 末尾那个 `\r` 有几个字节（没有就是 0）。给"硬切"那条路用：
/// 硬切之后这个 `\r` 若被留在本块末尾，下一块开头的 `\n` 就配不上它了。
pub fn trailing_cr(buf: &[u8], kind: TailKind) -> usize {
    match kind {
        TailKind::Utf16Le | TailKind::Utf16Be => {
            let n = buf.len() / 2 * 2;
            if n >= 2 && unit_at(buf, n - 2, kind == TailKind::Utf16Le) == 0x000D {
                2
            } else {
                0
            }
        }
        _ => usize::from(buf.last() == Some(&b'\r')),
    }
}

/// `buf` 末尾有几个字节属于"还没写完的那一个字符"。
///
/// 返回 `0..=3`。调用方把这段字节接到下一块前面再解。
///
/// ⚠ `buf` 必须是**从字符边界开始的整段缓冲**，不是随便截的尾巴：
/// UTF-8 / UTF-16 从尾往前看就够，而单双字节混排（GBK）**必须从头顺扫**
/// ——尾字节落在 `81–FE` 既可能是引导字节、也可能只是一个双字节字符的尾字节，
/// 光看尾巴分不出来。
pub fn carry_len(buf: &[u8], kind: TailKind) -> usize {
    match kind {
        TailKind::Utf8 => utf8_carry(buf),
        TailKind::Utf16Le => utf16_carry(buf, true),
        TailKind::Utf16Be => utf16_carry(buf, false),
        TailKind::Ansi => ansi_carry(buf),
    }
}

/// UTF-8：往回找最后一个**引导字节**（`0xxxxxxx` 或 `11xxxxxx`），
/// 看它声明要几个字节、还差几个。
///
/// 最多看 4 个字节：这是 UTF-8 单个字符的长度上限。
fn utf8_carry(buf: &[u8]) -> usize {
    let n = buf.len().min(4);
    for back in 1..=n {
        let b = buf[buf.len() - back];
        // 续字节 `10xxxxxx`：继续往前找它的引导字节。
        if b & 0xC0 == 0x80 {
            continue;
        }
        let need = match b {
            0x00..=0x7F => 1,
            0xC0..=0xDF => 2,
            0xE0..=0xEF => 3,
            _ => 4, // 0xF0..=0xFF
        };
        // 一共有 `back` 个字节（含引导字节在内），够不够它声明的长度。
        return if back < need { back } else { 0 };
    }
    // 整段都是续字节（前面被 cut 掉了）：全留，让下一块带上真正的引导字节。
    n
}

/// UTF-16：先看奇偶，再看**代理对**（一个字符占 4 字节，高低代理各 2）。
fn utf16_carry(buf: &[u8], little: bool) -> usize {
    if buf.len() % 2 == 1 {
        // 奇数个字节：最后一个肯定只写了一半。
        return 1;
    }
    if buf.len() < 2 {
        return 0;
    }
    let (a, b) = (buf[buf.len() - 2], buf[buf.len() - 1]);
    let unit = if little {
        u16::from_le_bytes([a, b])
    } else {
        u16::from_be_bytes([a, b])
    };
    // 高位代理（D800–DBFF）后面必须跟低位代理；落在块尾就是"还没写完"。
    if (0xD800..=0xDBFF).contains(&unit) {
        2
    } else {
        0
    }
}

/// GBK / GB18030：**从头顺扫**，看最后一个字符有没有写完整。
///
/// 为什么不看尾巴：GBK 的尾字节也在 `81–FE` 里，和引导字节同一个区间——
/// 只看最后两个字节，"完整的一对"和"缺尾字节的引导"长得一模一样。
/// 唯一的确定性来源是**从头按对消费**：单字节（< 0x81）走一步，否则走一对。
/// 这要求开头是字符边界，而调用方保证了这一点（上一块已经把半个字接过来了）。
///
/// GB18030 的四字节序列（`引导, 数字, 引导, 数字`）顺扫时一并处理。
///
/// 万一半截留在末尾，返回"从最后一个字符的起点到末尾"的字节数（1–3）。
fn ansi_carry(buf: &[u8]) -> usize {
    let n = buf.len();
    let lead = |b: u8| (0x81..=0xFE).contains(&b);
    let digit = |b: u8| (0x30..=0x39).contains(&b);
    let mut i = 0usize;
    while i < n {
        let b = buf[i];
        if !lead(b) {
            i += 1;
            continue;
        }
        // 引导字节之后是数字 → 按 GB18030 的四字节序列试。
        if i + 1 < n && digit(buf[i + 1]) {
            if i + 2 < n && lead(buf[i + 2]) {
                if i + 3 < n && digit(buf[i + 3]) {
                    i += 4;
                    continue;
                }
                return n - i; // 缺第 4 位
            }
            return n - i; // 缺第 3 位
        }
        // 否则是双字节：后面还有字节就成对吃掉，没了就是半截。
        if i + 1 < n {
            i += 2;
            continue;
        }
        return 1;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_complete_char_keeps_nothing() {
        // 「中」= E4 B8 AD，完整。
        assert_eq!(carry_len(&[0xE4, 0xB8, 0xAD], TailKind::Utf8), 0);
        assert_eq!(carry_len(b"abc", TailKind::Utf8), 0);
    }

    /// 三字节汉字切成两半：留后半截（1 个字节）。
    #[test]
    fn utf8_three_byte_split() {
        assert_eq!(carry_len(&[0xE4, 0xB8], TailKind::Utf8), 2);
        assert_eq!(carry_len(&[0xE4], TailKind::Utf8), 1);
    }

    /// 四字节字符（emoji）切成 1+3：留后 3 个字节。
    #[test]
    fn utf8_four_byte_split() {
        let emoji = "😀".as_bytes(); // F0 9F 98 80
        assert_eq!(carry_len(&emoji[..1], TailKind::Utf8), 1);
        assert_eq!(carry_len(&emoji[..3], TailKind::Utf8), 3);
        assert_eq!(carry_len(&emoji[..4], TailKind::Utf8), 0);
    }

    /// 全是续字节（引导字节落在上一块）：整段都留，别把它当完整字符解出去。
    #[test]
    fn utf8_only_continuation_bytes_are_all_carried() {
        assert_eq!(carry_len(&[0xB8, 0xAD], TailKind::Utf8), 2);
    }

    #[test]
    fn utf16_odd_byte_and_surrogate() {
        // 奇数个字节：最后一个只写了一半。
        assert_eq!(carry_len(&[0x41], TailKind::Utf16Le), 1);
        assert_eq!(carry_len(&[0x41, 0x00, 0x42], TailKind::Utf16Le), 1);
        // 完整的两字节字符：不留。
        assert_eq!(carry_len(&[0x41, 0x00], TailKind::Utf16Le), 0);
        // 高位代理落在块尾：留 2 字节（它要和下一块的低位代理拼）。
        let hi_le = 0xD83Du16.to_le_bytes();
        assert_eq!(carry_len(&hi_le, TailKind::Utf16Le), 2);
        let hi_be = 0xD83Du16.to_be_bytes();
        assert_eq!(carry_len(&hi_be, TailKind::Utf16Be), 2);
    }

    /// 「中文」= D6 D0 CE C4：完整的双字节，不留。
    #[test]
    fn gbk_complete_pair_keeps_nothing() {
        assert_eq!(carry_len(&[0xD6, 0xD0], TailKind::Ansi), 0);
    }

    /// 引导字节落在块尾：留 1。
    #[test]
    fn gbk_lead_byte_at_tail() {
        assert_eq!(carry_len(&[0xD6], TailKind::Ansi), 1);
        assert_eq!(carry_len(&[0x41, 0xD6], TailKind::Ansi), 1);
    }

    /// GB18030 的四字节序列被切开：留缺的那几位。
    #[test]
    fn gb18030_four_byte_split() {
        // 「😀」的 GB18030 = 94 39 FC 36
        let b = [0x94, 0x39, 0xFC, 0x36];
        assert_eq!(carry_len(&b[..1], TailKind::Ansi), 1, "只写了引导字节");
        assert_eq!(carry_len(&b[..2], TailKind::Ansi), 2, "引导+数字");
        assert_eq!(carry_len(&b[..3], TailKind::Ansi), 3, "引导+数字+引导");
        assert_eq!(carry_len(&b[..4], TailKind::Ansi), 0, "四字节齐了");
    }

    #[test]
    fn empty_tail_is_zero() {
        for k in [
            TailKind::Utf8,
            TailKind::Utf16Le,
            TailKind::Utf16Be,
            TailKind::Ansi,
        ] {
            assert_eq!(carry_len(&[], k), 0);
        }
    }

    // ---- 块末点：逆向找最后一个行尾 ----

    /// 三种行尾都要认，而且都截在行尾**之后**。
    #[test]
    fn block_end_recognises_three_eols() {
        assert_eq!(block_end(b"ab\ncd", TailKind::Utf8), BlockEnd::At(3));
        assert_eq!(block_end(b"ab\r\ncd", TailKind::Utf8), BlockEnd::At(4));
        assert_eq!(block_end(b"ab\rcd", TailKind::Utf8), BlockEnd::At(3));
        // 结尾正好是行尾：整块都用上。
        assert_eq!(block_end(b"abcd\n", TailKind::Utf8), BlockEnd::At(5));
        assert_eq!(block_end(b"abcd\r\n", TailKind::Utf8), BlockEnd::At(6));
    }

    /// 一个行尾都没有 = 单行超过一块：老实说 `NoLine`，别硬编一个位置出来。
    #[test]
    fn block_end_without_any_eol() {
        assert_eq!(block_end(b"abcdef", TailKind::Utf8), BlockEnd::NoLine);
        assert_eq!(block_end(b"", TailKind::Utf8), BlockEnd::NoLine);
    }

    /// 末尾孤零零的 `\r` 不能当块末：它可能是 CRLF 的前半，`\n` 在下一块。
    /// 截在它后面的话，这一行会被判成 `Cr` 行尾——内容与行数都对，行尾类型错。
    #[test]
    fn block_end_skips_trailing_lone_cr() {
        // "a\nb\r"：应当退到第一个 \n，把 "b\r" 留到下一块重读。
        assert_eq!(block_end(b"a\nb\r", TailKind::Utf8), BlockEnd::At(2));
        // 只有那一个 \r：没有任何行尾可用。
        assert_eq!(block_end(b"ab\r", TailKind::Utf8), BlockEnd::NoLine);
    }

    /// GBK 的汉字里不含 `0x0A` / `0x0D`（尾字节是 40–7E 与 80–FE），可以逐字节搜。
    #[test]
    fn block_end_works_for_gbk() {
        // 「中」= D6 D0，「文」= CE C4
        let body = [0xD6, 0xD0, 0xCE, 0xC4, 0x0A];
        assert_eq!(block_end(&body, TailKind::Ansi), BlockEnd::At(5));
    }

    /// UTF-16 必须**按对**搜：`U+410A` 的 LE 字节是 `0A 41`，
    /// 首字节就是 `0x0A`，逐字节搜会把一行劈开。
    #[test]
    fn utf16_block_end_is_unit_aligned() {
        let mut raw = Vec::new();
        for u in "ab\u{410A}cd\n".encode_utf16() {
            raw.extend_from_slice(&u.to_le_bytes());
        }
        // 换行在最后一个单元：整段 12 字节全用上。
        assert_eq!(block_end(&raw, TailKind::Utf16Le), BlockEnd::At(raw.len()));
        // 若误按单字节搜，会在 U+410A 的第二个字节（0x0A）上命中，返回 4。
        assert!(matches!(
            block_end(&raw, TailKind::Utf16Le),
            BlockEnd::At(n) if n == raw.len()
        ));
        // 去掉结尾换行 → 一个行尾都没有。
        assert_eq!(
            block_end(&raw[..raw.len() - 2], TailKind::Utf16Le),
            BlockEnd::NoLine
        );
    }

    /// BE 那边同理，且 `\r\n` 是两单元，得截在 `\n` 之后。
    #[test]
    fn utf16_block_end_handles_crlf_and_be() {
        let mut raw = Vec::new();
        for u in "x\r\ny".encode_utf16() {
            raw.extend_from_slice(&u.to_be_bytes());
        }
        assert_eq!(block_end(&raw, TailKind::Utf16Be), BlockEnd::At(6));
    }

    /// 按字节切行与 `Lines::split` 必须逐字一致——两条切行逻辑分叉的话，
    /// 同一份文件会切出不同的行数，而行数是比对的输入。
    #[test]
    fn line_spans_match_lines_split_utf8() {
        for text in [
            "a\nb\n",
            "a\r\nb\rc",
            "",
            "\n",
            "只有一行没有换行",
            "混合\r\n行尾\n和裸回车\r结尾",
            "\n\n\n",
        ] {
            let spans = line_spans(text.as_bytes(), TailKind::Utf8);
            let split = super::super::lines::Lines::split(text);
            assert_eq!(spans.len(), split.lines.len(), "行数不一致：{text:?}");
            for (i, (s, e)) in spans.iter().enumerate() {
                let got = &text[*s..*e];
                let want = format!("{}{}", split.lines[i].text, split.lines[i].eol.as_str());
                assert_eq!(got, want, "第 {i} 行不一致：{text:?}");
            }
        }
    }

    /// UTF-16 那边同理（按对切，且 `\r\n` 是两单元）。
    #[test]
    fn line_spans_match_lines_split_utf16() {
        let text = "甲\r\n乙\n丙\r丁";
        let mut raw = Vec::new();
        for u in text.encode_utf16() {
            raw.extend_from_slice(&u.to_le_bytes());
        }
        let spans = line_spans(&raw, TailKind::Utf16Le);
        let split = super::super::lines::Lines::split(text);
        assert_eq!(spans.len(), split.lines.len());
        for (i, (s, e)) in spans.iter().enumerate() {
            let got = String::from_utf16(
                &raw[*s..*e]
                    .chunks(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect::<Vec<_>>(),
            )
            .unwrap();
            let want = format!("{}{}", split.lines[i].text, split.lines[i].eol.as_str());
            assert_eq!(got, want, "第 {i} 行不一致");
        }
    }

    /// 硬切那条路要用它：末尾是 `\r` 就把这一个（两字节的）`\r` 也留到下一块。
    #[test]
    fn trailing_cr_len() {
        assert_eq!(trailing_cr(b"ab\r", TailKind::Utf8), 1);
        assert_eq!(trailing_cr(b"ab\n", TailKind::Utf8), 0);
        assert_eq!(trailing_cr(b"", TailKind::Utf8), 0);
        assert_eq!(trailing_cr(&[0x0D, 0x00], TailKind::Utf16Le), 2);
        assert_eq!(trailing_cr(&[0x00, 0x0A], TailKind::Utf16Be), 0);
    }
}
