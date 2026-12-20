//! 行内差异：只对"改过的行"算，粒度按 token。
//!
//! 来源：B @ 75031d6 `crates/pc-core/src/text/inline.rs` / 因为那一份是按 ndd 与
//! RealCompare 的口径打磨过的（token 三类、相邻热区合并、预算退化都验过），
//! 本仓只换掉文件头与 crate 内路径，算法一字未改。

/// 一段差异（字节区间，`[start, end)`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    pub fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    pub fn is_empty(&self) -> bool {
        self.end <= self.start
    }

    /// 在原始行上切出这一段。调用方保证落在字符边界（本模块产出的区间一定满足）。
    pub fn slice<'a>(&self, line: &'a str) -> &'a str {
        line.get(self.start..self.end).unwrap_or("")
    }
}

/// 行内差异的算法开关。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InlineOpts {
    /// 忽略大小写：`Foo` 与 `foo` 不算差异。
    pub ignore_case: bool,
    /// 忽略空白：空白 token 直接不参与比较。
    pub ignore_whitespace: bool,
    /// 逐字符粒度（`Inline::Char`）。`false` 时按 token（词 / 空白 / 标点）。
    pub per_char: bool,
}

/// 预算：token 数乘积的上限（`03-§3.4` 的 400 万）。
pub const MAX_CELLS: usize = 4_000_000;

// ------------------------------------------------------------------ 单行比较

/// **两段文本比较的结果**：各自要上色的字节区间（升序、已合并相邻）。
///
/// 这是"整块比较"调用的那一个口：`diff_line(x, y, 开关) -> LineDiff`。
///
/// ⚠ **中立函数**：运行时没有"左栏/右栏"，只有两段文本。调用方可以传 `(0栏, 1栏)`，
/// 也可以传 `(1栏, 0栏)`、`(0栏, 0栏)`——本模块不预设谁是参照、谁是"被改的"。
/// 所以字段叫 `x` / `y`（第一参数 / 第二参数），**不叫 left/right**。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LineDiff {
    /// 第一参数（`x`）的热区。
    pub x: Vec<Span>,
    /// 第二参数（`y`）的热区。
    pub y: Vec<Span>,
}

impl LineDiff {
    /// 两侧都没有热区（两行按当前开关算完全相同）。
    pub fn is_empty(&self) -> bool {
        self.x.is_empty() && self.y.is_empty()
    }

    /// 把一段文字切成 `(片段, 是否是热区)`，给渲染直接用（不必再算边界）。
    ///
    /// `spans` 指明用哪一组区间（[`LineDiff::x`] 或 [`LineDiff::y`]）——同样是中立的：
    /// 由调用方决定这一段文字是第一参数还是第二参数。
    pub fn segments<'a>(&self, line: &'a str, spans: &[Span]) -> Vec<(&'a str, bool)> {
        let mut out = Vec::new();
        let mut at = 0usize;
        for sp in spans {
            let (a, b) = (sp.start.min(line.len()), sp.end.min(line.len()));
            if a > at {
                out.push((&line[at..a], false));
            }
            if b > a {
                out.push((&line[a..b], true));
            }
            at = b.max(at);
        }
        if at < line.len() {
            out.push((&line[at..], false));
        }
        out
    }

    /// 热区一共盖了多少字节（判据用它量"标得是不是太宽"）。
    pub fn hot_bytes(&self) -> (usize, usize) {
        (
            self.x.iter().map(|s| s.len()).sum(),
            self.y.iter().map(|s| s.len()).sum(),
        )
    }
}

/// **单行比较的唯一入口**：两个字符串进来，结果结构体出去。
///
/// 算法分三步（都按"大厂做法 + 我们的场景"取）：
/// 1. 按 token 切（词 / 标点 / 空白；中文逐字），算每段的**哈希键**；
/// 2. 求两面公共子序列：小行直接 LCS 表；**大行先用"两侧都只出现一次"的 token 当锚点切段**
///    （patience 的做法），段内再求——这样 4M 预算的悬崖不再出现
///    （原来一超预算就整行标红，压缩过的 JS/HTML 正好全落在那里）；
/// 3. **字符级细化**：改动段两侧仍然相似时，在段内再按字符求一次，
///    把"整个词标红"收窄成"词里几个字标红"。
pub fn diff_line(x: &str, y: &str, opts: &InlineOpts) -> LineDiff {
    let tl = tokenize(x, opts);
    let tr = tokenize(y, opts);
    if tl.is_empty() || tr.is_empty() {
        // 一侧为空：另一侧整行都是热区（空行没有可标的东西）。
        let mut d = LineDiff::default();
        if !tl.is_empty() {
            d.x.push(Span::new(0, x.len()));
        }
        if !tr.is_empty() {
            d.y.push(Span::new(0, y.len()));
        }
        return d;
    }
    let kl = token_keys(x, &tl, opts);
    let kr = token_keys(y, &tr, opts);

    let mut runs: Vec<Run> = Vec::new();
    align_tokens(&kl, &kr, 0, kl.len(), 0, kr.len(), &mut runs);
    runs.sort_unstable_by_key(|r| r.l0);
    runs.retain(|r| r.l1 > r.l0 || r.r1 > r.r0);

    // 段 → 字节区间；段内还能细化就细化。
    let mut left_spans: Vec<Span> = Vec::new();
    let mut right_spans: Vec<Span> = Vec::new();
    for r in &runs {
        let lb = tok_byte(&tl, r.l0, r.l1, x.len());
        let rb = tok_byte(&tr, r.r0, r.r1, y.len());
        let mut refined = false;
        if lb.1 > lb.0 && rb.1 > rb.0 {
            if let Some((mut ls, mut rs)) =
                refine_chars(&x[lb.0..lb.1], &y[rb.0..rb.1], opts)
            {
                for sp in &mut ls {
                    sp.start += lb.0;
                    sp.end += lb.0;
                }
                for sp in &mut rs {
                    sp.start += rb.0;
                    sp.end += rb.0;
                }
                left_spans.append(&mut ls);
                right_spans.append(&mut rs);
                refined = true;
            }
        }
        if !refined {
            if lb.1 > lb.0 {
                left_spans.push(Span::new(lb.0, lb.1));
            }
            if rb.1 > rb.0 {
                right_spans.push(Span::new(rb.0, rb.1));
            }
        }
    }
    let mut d = LineDiff {
        x: merge(left_spans),
        y: merge(right_spans),
    };
    shrink_whole_line(x, y, opts, &mut d);
    d
}

/// 两侧几乎整行都标红时，先掐掉**字符级**的公共前后缀。
///
/// 为什么还需要这一步：切 token 时整行可能只有**一个** token（一长串没有空白的
/// 压缩内容），LCS 只有 1×1，必然判"整行都换了"；字符细化又因超预算不做。
/// 这时按字符退前后缀是 O(n) 的，能把"只改了中间几个字"救回来。
fn shrink_whole_line(left: &str, right: &str, opts: &InlineOpts, d: &mut LineDiff) {
    let nearly_all = |spans: &Vec<Span>, len: usize| -> bool {
        len > 0
            && spans.len() == 1
            && spans[0].start == 0
            && spans[0].end >= len - len / 10
    };
    if !nearly_all(&d.x, left.len()) || !nearly_all(&d.y, right.len()) {
        return;
    }
    let (lc, rc) = (fold_chars(left, opts), fold_chars(right, opts));
    let mut p = 0usize;
    while p < lc.len() && p < rc.len() && lc[p] == rc[p] {
        p += 1;
    }
    let mut sfx = 0usize;
    while sfx < lc.len() - p && sfx < rc.len() - p
        && lc[lc.len() - 1 - sfx] == rc[rc.len() - 1 - sfx]
    {
        sfx += 1;
    }
    let lb: Vec<usize> = left.char_indices().map(|(i, _)| i).chain([left.len()]).collect();
    let rb: Vec<usize> = right.char_indices().map(|(i, _)| i).chain([right.len()]).collect();
    let (lp, ls) = (lb[p], lb[lc.len() - sfx]);
    let (rp, rs) = (rb[p], rb[rc.len() - sfx]);
    d.x = if ls > lp { vec![Span::new(lp, ls)] } else { Vec::new() };
    d.y = if rs > rp { vec![Span::new(rp, rs)] } else { Vec::new() };
}

/// 一段"改动"：两侧的 token 下标区间（左闭右开）。
#[derive(Debug, Clone, Copy)]
struct Run {
    l0: usize,
    l1: usize,
    r0: usize,
    r1: usize,
}

/// token 区间的字节边界（`[start, end)`）。
fn tok_byte(toks: &[Tok], a: usize, b: usize, len: usize) -> (usize, usize) {
    if b <= a {
        let at = toks.get(a).map(|t| t.start).unwrap_or(len);
        return (at, at);
    }
    let start = toks.get(a).map(|t| t.start).unwrap_or(len);
    let end = toks.get(b - 1).map(|t| t.end).unwrap_or(len);
    (start.min(len), end.min(len))
}

fn merge(mut spans: Vec<Span>) -> Vec<Span> {
    spans.sort_unstable_by_key(|s| (s.start, s.end));
    let mut out: Vec<Span> = Vec::with_capacity(spans.len());
    for sp in spans {
        if sp.end <= sp.start {
            continue;
        }
        match out.last_mut() {
            Some(last) if sp.start <= last.end => last.end = last.end.max(sp.end),
            _ => out.push(sp),
        }
    }
    out
}

/// token 的哈希键：忽略大小写时先折平，再按字节算 FNV-1a（够快、无碰撞灾）。
fn token_keys(s: &str, toks: &[Tok], opts: &InlineOpts) -> Vec<u64> {
    toks.iter()
        .map(|t| {
            let piece = &s[t.start..t.end];
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            if opts.ignore_case {
                for ch in piece.chars().flat_map(char::to_lowercase) {
                    let mut buf = [0u8; 4];
                    for b in ch.encode_utf8(&mut buf).as_bytes() {
                        h ^= *b as u64;
                        h = h.wrapping_mul(0x0000_0100_0000_01b3);
                    }
                }
            } else {
                for b in piece.as_bytes() {
                    h ^= *b as u64;
                    h = h.wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
            h
        })
        .collect()
}

/// 求 `[l0,l1) × [r0,r1)` 上的公共子序列，把**没配上的部分**记成 `Run`。
///
/// 小段走 LCS 表；超出预算的段**先用唯一 token 当锚点切**（patience），
/// 没有锚点才整段记成一段改动。
fn align_tokens(
    kl: &[u64],
    kr: &[u64],
    l0: usize,
    l1: usize,
    r0: usize,
    r1: usize,
    runs: &mut Vec<Run>,
) {
    // 掐公共前后缀（同文的部分不需要配对计算）。
    let mut a = l0;
    let mut b = r0;
    while a < l1 && b < r1 && kl[a] == kr[b] {
        a += 1;
        b += 1;
    }
    let mut la = l1;
    let mut rb = r1;
    while la > a && rb > b && kl[la - 1] == kr[rb - 1] {
        la -= 1;
        rb -= 1;
    }
    if a >= la || b >= rb {
        if a < la || b < rb {
            runs.push(Run { l0: a, l1: la, r0: b, r1: rb });
        }
        return;
    }
    let n = la - a;
    let m = rb - b;
    if n.saturating_mul(m) <= MAX_REGION_CELLS {
        lcs_dp_keys(kl, kr, a, la, b, rb, runs);
        return;
    }
    // 大段：唯一 token 作锚点（两侧都只出现一次），按左侧顺序、右侧递增取一串。
    let anchors = unique_anchors(kl, a, la, kr, b, rb);
    if anchors.is_empty() {
        runs.push(Run { l0: a, l1: la, r0: b, r1: rb });
        return;
    }
    let (mut il, mut ir) = (a, b);
    for (al, ar) in anchors {
        if al > il || ar > ir {
            align_tokens(kl, kr, il, al, ir, ar, runs);
        }
        il = al + 1;
        ir = ar + 1;
    }
    if il < la || ir < rb {
        align_tokens(kl, kr, il, la, ir, rb, runs);
    }
}

/// LCS 表（小段用）。回溯时把"没配上的"收成连续段。
fn lcs_dp_keys(
    kl: &[u64],
    kr: &[u64],
    l0: usize,
    l1: usize,
    r0: usize,
    r1: usize,
    runs: &mut Vec<Run>,
) {
    let n = l1 - l0;
    let m = r1 - r0;
    let mut dp = vec![0u32; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[at(i, j)] = if kl[l0 + i] == kr[r0 + j] {
                dp[at(i + 1, j + 1)] + 1
            } else {
                dp[at(i + 1, j)].max(dp[at(i, j + 1)])
            };
        }
    }
    let (mut i, mut j) = (0usize, 0usize);
    let mut cur: Option<Run> = None;
    while i < n && j < m {
        if kl[l0 + i] == kr[r0 + j] {
            if let Some(r) = cur.take() {
                runs.push(r);
            }
            i += 1;
            j += 1;
            continue;
        }
        let r = cur.get_or_insert(Run {
            l0: l0 + i,
            l1: l0 + i,
            r0: r0 + j,
            r1: r0 + j,
        });
        if dp[at(i + 1, j)] >= dp[at(i, j + 1)] {
            i += 1;
            r.l1 = l0 + i;
        } else {
            j += 1;
            r.r1 = r0 + j;
        }
    }
    let r = cur.get_or_insert(Run {
        l0: l0 + i,
        l1: l0 + i,
        r0: r0 + j,
        r1: r0 + j,
    });
    r.l1 = l1;
    r.r1 = r1;
    if r.l1 == r.l0 && r.r1 == r.r0 {
        runs.pop();
    } else {
        runs.push(*r);
    }
}

/// 两侧都只出现一次的 key，按左侧顺序取右侧递增的最长子序列（patience 的标准一步）。
fn unique_anchors(
    kl: &[u64],
    l0: usize,
    l1: usize,
    kr: &[u64],
    r0: usize,
    r1: usize,
) -> Vec<(usize, usize)> {
    use std::collections::HashMap;
    let mut cl: HashMap<u64, (u32, usize)> = HashMap::new();
    for i in l0..l1 {
        let e = cl.entry(kl[i]).or_insert((0, i));
        e.0 += 1;
        e.1 = i;
    }
    let mut cr: HashMap<u64, (u32, usize)> = HashMap::new();
    for j in r0..r1 {
        let e = cr.entry(kr[j]).or_insert((0, j));
        e.0 += 1;
        e.1 = j;
    }
    let mut cand: Vec<(usize, usize)> = Vec::new();
    for i in l0..l1 {
        let k = kl[i];
        if cl.get(&k).map(|e| e.0) != Some(1) {
            continue;
        }
        if let Some(e) = cr.get(&k) {
            if e.0 == 1 {
                cand.push((i, e.1));
            }
        }
    }
    if cand.is_empty() {
        return cand;
    }
    let mut tails: Vec<usize> = Vec::new();
    let mut prev: Vec<Option<usize>> = vec![None; cand.len()];
    for idx in 0..cand.len() {
        let v = cand[idx].1;
        let pos = tails.partition_point(|&t| cand[t].1 < v);
        if pos > 0 {
            prev[idx] = Some(tails[pos - 1]);
        }
        if pos == tails.len() {
            tails.push(idx);
        } else {
            tails[pos] = idx;
        }
    }
    let mut out = Vec::with_capacity(tails.len());
    let mut cur = tails.last().copied();
    while let Some(i) = cur {
        out.push(cand[i]);
        cur = prev[i];
    }
    out.reverse();
    out
}

/// 段内字符级细化：两侧还相似时再按字符求一次，把"整个词标红"收窄。
///
/// 只在段内字符数乘积小于 [`REFINE_CELLS`] 时做（大段本来就不该逐字算）。
/// 细化后若两侧几乎全标红（≥90%），说明"这一段就是整体换了"——保留原样，
/// 免得把一个词拆成两半的碎块。
fn refine_chars(left: &str, right: &str, opts: &InlineOpts) -> Option<(Vec<Span>, Vec<Span>)> {
    // 数字是**语义原子**：`100` → `200` 只标那个 `2` 会让人以为"只改了一个数字"。
    // 这一条按 diff-match-patch 的 semantic 清理取：不在语义单位内部切刀。
    if is_numberish(left) || is_numberish(right) {
        return None;
    }
    let (lc, rc) = (left.chars().count(), right.chars().count());
    if lc == 0 || rc == 0 || lc.saturating_mul(rc) > REFINE_CELLS {
        return None;
    }
    let lf = fold_chars(left, opts);
    let rf = fold_chars(right, opts);
    let (n, m) = (lf.len(), rf.len());
    let mut dp = vec![0u32; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[at(i, j)] = if lf[i] == rf[j] {
                dp[at(i + 1, j + 1)] + 1
            } else {
                dp[at(i + 1, j)].max(dp[at(i, j + 1)])
            };
        }
    }
    let lb: Vec<usize> = left.char_indices().map(|(i, _)| i).chain([left.len()]).collect();
    let rb: Vec<usize> = right.char_indices().map(|(i, _)| i).chain([right.len()]).collect();
    let (mut i, mut j) = (0usize, 0usize);
    let mut ls: Vec<Span> = Vec::new();
    let mut rs: Vec<Span> = Vec::new();
    while i < n && j < m {
        if lf[i] == rf[j] {
            i += 1;
            j += 1;
            continue;
        }
        if dp[at(i + 1, j)] >= dp[at(i, j + 1)] {
            push_span_bytes(&mut ls, lb[i], lb[i + 1]);
            i += 1;
        } else {
            push_span_bytes(&mut rs, rb[j], rb[j + 1]);
            j += 1;
        }
    }
    while i < n {
        push_span_bytes(&mut ls, lb[i], lb[i + 1]);
        i += 1;
    }
    while j < m {
        push_span_bytes(&mut rs, rb[j], rb[j + 1]);
        j += 1;
    }
    // 太碎（几乎整段）就别细化：整体换更可读。
    let lhot: usize = ls.iter().map(|s| s.len()).sum();
    let rhot: usize = rs.iter().map(|s| s.len()).sum();
    if lhot * 10 >= left.len() * 9 || rhot * 10 >= right.len() * 9 {
        return None;
    }
    Some((ls, rs))
}

/// 纯数字（可带小数点、千分位、正负号）——**语义原子**，不往里切。
fn is_numberish(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() {
        return false;
    }
    let mut saw_digit = false;
    for ch in t.chars() {
        match ch {
            '0'..='9' => saw_digit = true,
            '.' | ',' | '-' | '+' | '_' | ' ' => {}
            _ => return false,
        }
    }
    saw_digit
}

fn push_span_bytes(v: &mut Vec<Span>, a: usize, b: usize) {
    if b <= a {
        return;
    }
    if let Some(last) = v.last_mut() {
        if last.end == a {
            last.end = b;
            return;
        }
    }
    v.push(Span::new(a, b));
}

fn fold_chars(s: &str, opts: &InlineOpts) -> Vec<char> {
    if opts.ignore_case {
        s.chars().flat_map(char::to_lowercase).collect()
    } else {
        s.chars().collect()
    }
}

/// 段内 LCS 表的预算（cell 数）。
const MAX_REGION_CELLS: usize = 4_000_000;
/// 字符级细化的预算（cell 数）。
const REFINE_CELLS: usize = 250_000;

/// 两段文本的行内差异，返回 `(第一参数, 第二参数)` 各自要上色的区间。
///
/// **谁是 0 栏、谁是 1 栏，由调用方决定**——本模块只有两段文本，没有立场。
/// 调用方按自己的场景取名字（`(0栏, 1栏)` / `(1栏, 0栏)` / 同一段两次），
/// 把返回的两组区间按同一个顺序安回去。
pub fn diff(x: &str, y: &str, opts: &InlineOpts) -> (Vec<Span>, Vec<Span>) {
    let d = diff_line(x, y, opts);
    (d.x, d.y)
}

/// 一个 token 的字节区间 + 它在比较里用的"归一形"。
#[derive(Debug, Clone, Copy)]
struct Tok {
    start: usize,
    end: usize,
}



fn tokenize(s: &str, opts: &InlineOpts) -> Vec<Tok> {
    // 逐字符粒度：每个字符自己一格（`Inline::Char`）。
    if opts.per_char {
        return s
            .char_indices()
            .map(|(i, ch)| Tok {
                start: i,
                end: i + ch.len_utf8(),
            })
            .collect();
    }

    // 三类：0 = 标点（逐字），1 = 词（连成段），2 = 空白（连成段）
    let kind_of = |ch: char| -> u8 {
        if ch.is_whitespace() {
            2
        } else if ch.is_alphanumeric() || ch == '_' {
            1
        } else {
            0
        }
    };

    let mut out: Vec<Tok> = Vec::new();
    let mut start = 0usize;
    let mut cur: Option<u8> = None;

    for (i, ch) in s.char_indices() {
        let kind = kind_of(ch);
        if kind == 2 && opts.ignore_whitespace {
            // 空白不进 token，但它**是边界**：否则 "a b" 会被连成一个词，
            // 而 "a  b" 是另一个词，忽略空白反而判出差异。
            if cur.take().is_some() {
                out.push(Tok { start, end: i });
            }
            continue;
        }
        match cur {
            // 词与空白可以续；标点自己一格（`kind != 0` 排除标点续接）。
            Some(prev) if prev == kind && kind != 0 => {}
            Some(_) => {
                out.push(Tok { start, end: i });
                start = i;
                cur = Some(kind);
            }
            None => {
                start = i;
                cur = Some(kind);
            }
        }
    }
    if cur.is_some() {
        out.push(Tok {
            start,
            end: s.len(),
        });
    }
    out
}


#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str, spans: &[Span]) -> String {
        spans.iter().map(|x| x.slice(s)).collect()
    }

    fn off() -> InlineOpts {
        InlineOpts::default()
    }

    #[test]
    fn identical_lines_have_no_spans() {
        let (l, r) = diff("abc", "abc", &off());
        assert!(l.is_empty() && r.is_empty());
    }

    #[test]
    fn one_word_changed_marks_that_word_only() {
        let a = "let x = parse(cfg, 1);";
        let b = "let x = parse(cfg, 1, true);";
        let (l, r) = diff(a, b, &off());
        assert!(l.is_empty(), "左边没删东西");
        let hot = text(b, &r);
        assert!(hot.contains("true"), "应标出 true，实际 {:?}", hot);
        assert!(!hot.contains("parse"), "不该把整行标红，实际 {:?}", hot);
    }

    #[test]
    fn chinese_changes_are_char_precise() {
        // 中文按字切：改一个字只标那个字，不会碎成"删 3 增 4"。
        let a = "总金额：100";
        let b = "总金额：200";
        let (_, r) = diff(a, b, &off());
        assert_eq!(text(b, &r), "200");
    }

    #[test]
    fn adjacent_hot_tokens_merge_into_one_span() {
        // 三个连续改动要显示成一块底色，不是三块。
        let a = "aaa";
        let b = "bbb";
        let (l, r) = diff(a, b, &off());
        assert_eq!(l.len(), 1, "左边应合并成一段");
        assert_eq!(r.len(), 1, "右边应合并成一段");
        assert_eq!(text(b, &r), "bbb");
    }

    #[test]
    fn spans_land_on_char_boundaries() {
        let a = "中文内容";
        let b = "中文改动";
        let (_, r) = diff(a, b, &off());
        for sp in &r {
            assert!(b.is_char_boundary(sp.start), "起点不在字符边界");
            assert!(b.is_char_boundary(sp.end), "终点不在字符边界");
        }
    }

    #[test]
    fn empty_side_marks_the_whole_other_side() {
        let (l, r) = diff("", "abc", &off());
        assert!(l.is_empty());
        assert_eq!(text("abc", &r), "abc");
    }

    #[test]
    fn ignore_case_treats_case_as_same() {
        let a = "Foo(1)";
        let b = "foo(1)";
        let o = InlineOpts {
            ignore_case: true,
            ..Default::default()
        };
        let (l, r) = diff(a, b, &o);
        assert!(l.is_empty() && r.is_empty(), "忽略大小写后应当无差异");
    }

    #[test]
    fn ignore_whitespace_drops_space_tokens() {
        let a = "a  b";
        let b = "a b";
        let o = InlineOpts {
            ignore_whitespace: true,
            ..Default::default()
        };
        let (l, r) = diff(a, b, &o);
        assert!(l.is_empty() && r.is_empty(), "忽略空白后应当无差异");
    }

    /// 结果结构体自带的 `segments`：切成"文字 + 是否热区"，渲染直接用。
    #[test]
    fn line_diff_segments_split_by_hot_areas() {
        let d = diff_line("abcXYZdef", "abcQdef", &off());
        assert_eq!(
            d.segments("abcXYZdef", &d.x),
            vec![("abc", false), ("XYZ", true), ("def", false)]
        );
        assert_eq!(
            d.segments("abcQdef", &d.y),
            vec![("abc", false), ("Q", true), ("def", false)]
        );
    }

    /// **中立性**：交换两个参数，结果必须整体镜像——本模块不预设"谁是参照"。
    ///
    /// 这条不是文字游戏：调用方会把 `(1栏, 0栏)` 甚至 `(0栏, 0栏)` 传进来
    /// （比如"这一行和那一行像不像"），若函数里藏着"第一条更重要"的偏好，
    /// 换序就会给出不一样的结论。
    #[test]
    fn diff_line_is_symmetric_under_swap() {
        let cases = [
            ("abc", "abd"),
            ("总金额：100", "总金额：200"),
            ("let x = 1;", "let x = 1 + 2;"),
            ("", "abc"),
            ("} ", "}"),
            ("aaaa", "aaab"),
        ];
        for (a, b) in cases {
            let ab = diff_line(a, b, &off());
            let ba = diff_line(b, a, &off());
            assert_eq!(ab.x, ba.y, "{a:?} ↔ {b:?} 交换后 x 应等于原来的 y");
            assert_eq!(ab.y, ba.x, "{a:?} ↔ {b:?} 交换后 y 应等于原来的 x");
        }
    }

    /// **超预算的长行不许整行标红**：唯一 token 当锚点切段后，改动只有那几处。
    ///
    /// 这是改造前最难看的一类：压缩过的 JS/HTML 一行几万字符，一超 4M 预算就整行红。
    #[test]
    fn long_line_is_refined_by_unique_anchors() {
        let mut a = String::new();
        for i in 0..2500 {
            a.push_str(&format!("t{i} "));
        }
        let b = a.replace("t1234 ", "CHANGED ");
        let d = diff_line(&a, &b, &off());
        let (lh, rh) = d.hot_bytes();
        assert!(
            rh * 20 < b.len(),
            "长行只该标改动处：热区 {rh} / 全长 {}",
            b.len()
        );
        // 换掉一个词：两侧各标被换掉的那一个词，别的一律不标。
        assert_eq!(lh, "t1234".len(), "左边只该标被换掉的词");
        assert_eq!(rh, "CHANGED".len(), "右边只该标新词");
        assert!(d.y.iter().all(|s| b.is_char_boundary(s.start) && b.is_char_boundary(s.end)));
    }

    /// 纯插入：左边没有热区，右边是被插入的那一段。
    #[test]
    fn insertion_marks_only_the_right_side() {
        let d = diff_line("let x = 1;", "let x = 1 + 2;", &off());
        assert!(d.x.is_empty(), "左边什么都没删");
        let hot: String = d.y.iter().map(|s| s.slice("let x = 1 + 2;")).collect();
        assert!(hot.contains('+') && hot.contains('2'), "应标出插入的 `+ 2`，实际 {hot:?}");
    }

    /// 数字是语义原子：`100` → `200` 标整个数字，不往里切一个字符。
    #[test]
    fn numbers_are_atomic_for_refinement() {
        let d = diff_line("总金额：100", "总金额：200", &off());
        let hot: String = d.y.iter().map(|s| s.slice("总金额：200")).collect();
        assert_eq!(hot, "200");
    }

    /// **真实夹具上的行内质量**：88 条"改过的行"逐行算，量热区占比。
    ///
    /// 判据只守两条底线（不锁死具体数字，免得以后改进反而红）：
    /// - 左右都标空 = 两行明明不同却一处没标，是错的；
    /// - 平均热区占比过高（> 0.5）= 又退化成"整行红"了。
    #[test]
    fn real_changed_rows_are_highlighted_tightly() {
        use crate::text::align::RowKind;
        let lp = std::env::var("PC_P0_L")
            .unwrap_or_else(|_| r"D://Tools//16其它//1 网址收藏//Hy网址大全（备份）.html".into());
        let rp = std::env::var("PC_P0_R")
            .unwrap_or_else(|_| r"D://Tools//16其它//1 网址收藏//Hy网址大全.html".into());
        let (Ok(lb), Ok(rb)) = (std::fs::read(&lp), std::fs::read(&rp)) else {
            eprintln!("跳过：夹具不在");
            return;
        };
        let left = crate::text::Lines::split(&String::from_utf8_lossy(&lb));
        let right = crate::text::Lines::split(&String::from_utf8_lossy(&rb));
        // 与会话默认同一口径（`TextRules::default().ignore_eol = true`）：
        // 不然 LF/CRLF 的每一行都会算 `Changed`，而它们正文其实一样。
        // 会话默认（`TextRules` 带着 pair_min=300）。
        let opt = crate::TextRules::default().to_align_options();
        let grid = crate::text::align::align_slice_with(&left.lines, &right.lines, 0, &opt);
        let mut ratios: Vec<f64> = Vec::new();
        let mut empty_both = 0usize;
        for row in grid.iter() {
            if row.kind != RowKind::Changed {
                continue;
            }
            let (Some(a), Some(b)) = (row.a.and_then(|s| s.file_no()), row.b.and_then(|s| s.file_no()))
            else {
                continue;
            };
            let lt = &left.lines[a as usize - 1].text;
            let rt = &right.lines[b as usize - 1].text;
            let d = diff_line(lt, rt, &off());
            if d.is_empty() {
                empty_both += 1;
            }
            let (lh, rh) = d.hot_bytes();
            let r = (lh as f64 / lt.len().max(1) as f64).max(rh as f64 / rt.len().max(1) as f64);
            ratios.push(r);
        }
        let n = ratios.len();
        let mean: f64 = ratios.iter().sum::<f64>() / n.max(1) as f64;
        let mut sorted = ratios.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        eprintln!(
            "行内质量：{} 条 changed，平均热区占比 {:.2}，中位 {:.2}，最大 {:.2}，两侧全空 {} 条",
            n,
            mean,
            sorted.get(n / 2).copied().unwrap_or(0.0),
            sorted.last().copied().unwrap_or(0.0),
            empty_both
        );
        assert_eq!(empty_both, 0, "有 {} 条改过的行两侧都没标红", empty_both);
        assert!(mean <= 0.5, "平均热区占比 {:.2} 过高（退化成整行红了）", mean);
    }

    #[test]
    fn huge_lines_fall_back_to_prefix_suffix() {
        // 造两行超过预算的完全不同内容：必须走退化路径且不 panic。
        let a = "x".repeat(3000);
        let b = "y".repeat(3000);
        let (l, r) = diff(&a, &b, &off());
        assert_eq!(l.len(), 1);
        assert_eq!(r.len(), 1);
        assert!(l[0].start == 0 && l[0].end == a.len());
    }

    #[test]
    fn truncation_never_breaks_a_char_on_fallback() {
        // 前后缀退化时的切割点必须落在字符边界。
        let a = format!("{}甲{}", "a".repeat(2000), "b".repeat(2000));
        let b = format!("{}乙{}", "a".repeat(2000), "b".repeat(2000));
        let (l, r) = diff(&a, &b, &off());
        for sp in l.iter().chain(r.iter()) {
            assert!(a.is_char_boundary(sp.start) && a.is_char_boundary(sp.end));
            assert!(b.is_char_boundary(sp.start) && b.is_char_boundary(sp.end));
        }
    }
}
