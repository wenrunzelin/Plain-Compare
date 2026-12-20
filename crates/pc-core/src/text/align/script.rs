//! 对齐表的**紧凑编码**（2026-12-08 阶段 2.3）。
//!
//! ## 为什么
//!
//! 原来的 `AlignRow` 是 36 B/行：两个 `Option<SideRef>`（各 16 B）加类型与 minor。
//! 10 GB 文件（约 1.7 亿行）就是 **6.1 GB**，而且这笔账与块大小无关——块按需补，
//! 表却只增不减。实测单价刚好等于 `size_of::<AlignRow>()`（36.0 B/行）。
//!
//! ## 编码
//!
//! 对齐是一串**走位**：`Same`/`Changed` 两侧各进一行，`LeftOnly` 只左进，
//! `RightOnly` 只右进，`Blank` 都不进。所以每行只需要 1 字节：
//!
//! ```text
//! bit 0-2  类型（0 Same / 1 Changed / 2 LeftOnly / 3 RightOnly / 4 Blank）
//! bit 3    minor
//! bit 4    例外（地址不服从走位，完整行存在 `exc` 里）
//! ```
//!
//! 每 `CP_STEP` 行存一个 checkpoint（左/右各 `(块, 行)`），随机访问从最近的
//! checkpoint 走最多 `CP_STEP` 步。地址**不服从走位**的行（编辑过、插入行、
//! 配对被打乱）进 `exc` 稀疏表——建表时**自动**判定，不依赖调用方声明。
//!
//! ## 互逆
//!
//! `from_rows` 之后逐行 `get(i)` 必须与输入**逐字段相等**，含例外行。
//! 这条有单测（`roundtrip_all_kinds`、`exceptions_survive`），改编码先看它。

use std::collections::BTreeMap;

use super::{AlignRow, RowKind, SideRef};
use crate::text::align::RowAddr;

/// 每多少行一个 checkpoint（16 B）。
const CP_STEP: usize = 256;

/// 位掩码：类型占低 3 位。
const KIND_MASK: u8 = 0b0000_0111;
const BIT_MINOR: u8 = 0b0000_1000;
const BIT_EXC: u8 = 0b0001_0000;
/// 这一行是**唯一匹配行**（两侧都只出现一次且配在一起）。
///
/// 一个位就够：分块拼接是"逐行扫到第一个带锚的行"，不需要预先区分头尾。
const BIT_ANCHOR: u8 = 0b0010_0000;

fn kind_code(k: RowKind) -> u8 {
    match k {
        RowKind::Same => 0,
        RowKind::Changed => 1,
        RowKind::Only0 => 2,
        RowKind::Only1 => 3,
        RowKind::Blank => 4,
    }
}

fn kind_of(code: u8) -> RowKind {
    match code & KIND_MASK {
        1 => RowKind::Changed,
        2 => RowKind::Only0,
        3 => RowKind::Only1,
        4 => RowKind::Blank,
        _ => RowKind::Same,
    }
}

/// 地址拆成 `(块, 行)`；`None` = 这一侧没有这一行。
/// 这一行种类的走位推进：`(左推进, 右推进)`。
fn cursor_adv(k: RowKind) -> (bool, bool) {
    match k {
        RowKind::Same | RowKind::Changed => (true, true),
        RowKind::Only0 => (true, false),
        RowKind::Only1 => (false, true),
        RowKind::Blank => (false, false),
    }
}

/// 这一侧的值**无法用走位 base 编码**（插入/脏行索引：`parts` 给 `None`）。
fn unencodable_side(s: Option<SideRef>) -> bool {
    matches!(
        s,
        Some(SideRef::Text(RowAddr::Insert { .. })) | Some(SideRef::Dirty(_))
    )
}

fn row_has_unencodable(row: &AlignRow) -> bool {
    unencodable_side(row.a) || unencodable_side(row.b)
}

fn parts(s: Option<SideRef>) -> Option<(u32, u32)> {
    match s {
        Some(SideRef::Text(RowAddr::Blocked { block, row })) => Some((block, row)),
        // 插入行 / 脏行索引：不参与走位，一律当例外
        Some(_) => None,
        None => None,
    }
}

fn join(p: Option<(u32, u32)>) -> Option<SideRef> {
    p.map(|(b, r)| SideRef::Text(RowAddr::Blocked { block: b, row: r }))
}

/// 走位状态：两侧"下一行"在哪。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct Cursor {
    l: Option<(u32, u32)>,
    r: Option<(u32, u32)>,
}

impl Cursor {
    /// 这一行按走位应该长什么样；同时把游标推到下一行。
    fn step(&mut self, code: u8) -> (Option<(u32, u32)>, Option<(u32, u32)>) {
        let k = kind_of(code);
        let out = match k {
            RowKind::Same | RowKind::Changed => {
                let v = (self.l, self.r);
                self.l = self.l.map(|(b, r)| (b, r + 1));
                self.r = self.r.map(|(b, r)| (b, r + 1));
                v
            }
            RowKind::Only0 => {
                let v = (self.l, None);
                self.l = self.l.map(|(b, r)| (b, r + 1));
                v
            }
            RowKind::Only1 => {
                let v = (None, self.r);
                self.r = self.r.map(|(b, r)| (b, r + 1));
                v
            }
            // 两侧都没有：游标不动
            RowKind::Blank => (None, None),
        };
        out
    }
}

/// 紧凑的对齐行表。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowScript {
    ops: Vec<u8>,
    /// 第 n 个 checkpoint 对应第 `n * CP_STEP` 行**之前**的走位状态。
    cps: Vec<(Option<(u32, u32)>, Option<(u32, u32)>)>,
    /// 地址不服从走位的行：完整行。
    exc: BTreeMap<u32, AlignRow>,
    /// **游标缓存**：`(行号, 该行之前的状态)`。
    ///
    /// 顺序读（铺行、遍历、对账）时每行只需一步；没有它，每行都要从 checkpoint
    /// 走 ≤256 步——26 万行的文件铺一次行就是 6800 万步（实测界面"无响应"）。
    cache: std::cell::Cell<(u32, Cursor)>,
}

impl Default for RowScript {
    fn default() -> Self {
        Self {
            ops: Vec::new(),
            cps: Vec::new(),
            exc: BTreeMap::new(),
            cache: std::cell::Cell::new((u32::MAX, Cursor::default())),
        }
    }
}

impl RowScript {
    /// 从完整行建编码表。**例外自动判定**：与走位不符的进 `exc`。
    pub fn from_rows(rows: &[AlignRow]) -> Self {
        let mut out = Self::default();
        out.ops.reserve(rows.len());
        // **游标初值取第一行的地址**：文件从第 5000 行开始（分块页的块中间）时，
        // 起点不是 (0,0)。不这么做，第一行就会被判成"例外"（实测就是这么红的）。
        let mut cur = match rows.first() {
            Some(f) => Cursor {
                l: parts(f.a),
                r: parts(f.b),
            },
            None => Cursor { l: None, r: None },
        };
        for (i, row) in rows.iter().enumerate() {
            if i % CP_STEP == 0 {
                out.cps.push((cur.l, cur.r));
            }
            let mut code = kind_code(row.kind);
            if row.minor {
                code |= BIT_MINOR;
            }
            // 唯一匹配行的标记只占一个空闲位（表仍是 1 B/行，内存账不变）。
            if row.anchor {
                code |= BIT_ANCHOR;
            }
            // 走位推一遍，看是否与真实地址一致
            let mut probe = cur;
            let (el, er) = probe.step(code);
            // ⚠ 首行/游标为空时 `Insert` 侧 `parts=None` 会与 probe 的 `(None,None)` 相等而被
            // 当成 base 丢掉（删行重建表时实测：插入行的侧引用没了 → 不变量破）。
            if row_has_unencodable(row) || (parts(row.a), parts(row.b)) != (el, er) {
                code |= BIT_EXC;
                out.exc.insert(i as u32, row.clone());
                // 例外行之后，游标按**真实地址**续上（+1 表示"这一行用掉了"）
                cur.l = parts(row.a).map(|(b, r)| (b, r + 1)).or(cur.l);
                cur.r = parts(row.b).map(|(b, r)| (b, r + 1)).or(cur.r);
            } else {
                cur = probe;
            }
            out.ops.push(code);
        }
        // 末尾也记一个，`get(len)` 边界好算
        if out.ops.len() % CP_STEP == 0 {
            out.cps.push((cur.l, cur.r));
        }
        out
    }

    pub fn len(&self) -> usize {
        self.ops.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }

    /// 缓存失效（表一变就得清）。
    fn invalidate(&mut self) {
        self.cache = std::cell::Cell::new((u32::MAX, Cursor { l: None, r: None }));
    }

    /// 第 `i` 行**之前**的走位状态：缓存命中就 O(1)，否则从 checkpoint 走 ≤256 步。
    fn cursor_at(&self, i: usize) -> Cursor {
        let (ci, cur) = self.cache.get();
        if ci == i as u32 {
            return cur;
        }
        // 往前走一小段（顺序访问的主路径）
        if (ci as usize) < i && i - ci as usize <= CP_STEP {
            return self.advance_from(cur, ci as usize, i);
        }
        let cp = i / CP_STEP;
        let start = cp * CP_STEP;
        let base = match self.cps.get(cp) {
            Some((l, r)) => Cursor { l: *l, r: *r },
            None => Cursor { l: None, r: None },
        };
        self.advance_from(base, start, i)
    }

    /// 从 `from` 走到 `to`（不含），返回 `to` 之前的状态。
    fn advance_from(&self, mut cur: Cursor, from: usize, to: usize) -> Cursor {
        for k in from..to.min(self.ops.len()) {
            let c = self.ops[k];
            if c & BIT_EXC != 0 {
                if let Some(e) = self.exc.get(&(k as u32)) {
                    cur.l = parts(e.a).map(|(b, r)| (b, r + 1)).or(cur.l);
                    cur.r = parts(e.b).map(|(b, r)| (b, r + 1)).or(cur.r);
                }
            } else {
                cur.step(c);
            }
        }
        cur
    }

    /// 取第 `i` 行（物化）。命中缓存时 O(1)，最坏 O(CP_STEP)。
    pub fn get(&self, i: usize) -> Option<AlignRow> {
        if i >= self.ops.len() {
            return None;
        }
        let code = self.ops[i];
        let mut cur = self.cursor_at(i);
        if code & BIT_EXC != 0 {
            let row = self.exc.get(&(i as u32)).copied()?;
            // 例外行之后按它存的地址续，并把缓存推到下一行
            cur.l = parts(row.a).map(|(b, r)| (b, r + 1)).or(cur.l);
            cur.r = parts(row.b).map(|(b, r)| (b, r + 1)).or(cur.r);
            self.cache.set((i as u32 + 1, cur));
            return Some(row);
        }
        let (l, r) = cur.step(code);
        // **顺手把缓存推到下一行**：顺序读时下一次就是 O(1)
        self.cache.set((i as u32 + 1, cur));
        Some(AlignRow {
            a: join(l),
            b: join(r),
            kind: kind_of(code),
            minor: code & BIT_MINOR != 0,
            anchor: code & BIT_ANCHOR != 0,
        })
    }

    fn cursor_before(&self, i: usize) -> Cursor {
        let cp = i / CP_STEP;
        match self.cps.get(cp) {
            Some((l, r)) => Cursor { l: *l, r: *r },
            // 理论上不会缺（建表时每段都记了）；缺了就从零走，靠例外自纠
            None => Cursor { l: None, r: None },
        }
    }

    /// 末尾游标（追加行时从这儿续）。从最后一个 checkpoint 走 ≤256 步。
    fn end_cursor(&self) -> Cursor {
        let mut cur = self.cursor_before(self.ops.len());
        for k in (self.ops.len() / CP_STEP) * CP_STEP..self.ops.len() {
            let c = self.ops[k];
            if c & BIT_EXC != 0 {
                if let Some(e) = self.exc.get(&(k as u32)) {
                    cur.l = parts(e.a).map(|(b, r)| (b, r + 1)).or(cur.l);
                    cur.r = parts(e.b).map(|(b, r)| (b, r + 1)).or(cur.r);
                }
            } else {
                cur.step(c);
            }
        }
        cur
    }

    /// 追加一批行（分批补表时用）。**从末尾游标续**，判定规则与建表一致。
    pub fn extend(&mut self, rows: &[AlignRow]) {
        self.invalidate();
        let mut cur = self.end_cursor();
        for row in rows {
            let i = self.ops.len();
            if i % CP_STEP == 0 {
                self.cps.push((cur.l, cur.r));
            }
            let mut code = kind_code(row.kind);
            if row.minor {
                code |= BIT_MINOR;
            }
            // 唯一匹配行的标记只占一个空闲位（表仍是 1 B/行，内存账不变）。
            if row.anchor {
                code |= BIT_ANCHOR;
            }
            let mut probe = cur;
            let (el, er) = probe.step(code);
            if (parts(row.a), parts(row.b)) != (el, er) {
                code |= BIT_EXC;
                self.exc.insert(i as u32, *row);
                cur.l = parts(row.a).map(|(b, r)| (b, r + 1)).or(cur.l);
                cur.r = parts(row.b).map(|(b, r)| (b, r + 1)).or(cur.r);
            } else {
                cur = probe;
            }
            self.ops.push(code);
        }
        if self.ops.len() % CP_STEP == 0 {
            self.cps.push((cur.l, cur.r));
        }
    }

    /// `[start, end)` 的迭代：**从 start 起步**，O(end - start)。
    pub fn iter_range(&self, start: usize, end: usize) -> impl Iterator<Item = AlignRow> + '_ {
        let n = end.min(self.ops.len());
        let mut i = start.min(n);
        let mut cur = self.cursor_at(i);
        std::iter::from_fn(move || {
            if i >= n {
                return None;
            }
            let code = self.ops[i];
            let out = if code & BIT_EXC != 0 {
                let row = self.exc.get(&(i as u32)).copied();
                if let Some(e) = row {
                    cur.l = parts(e.a).map(|(b, r)| (b, r + 1)).or(cur.l);
                    cur.r = parts(e.b).map(|(b, r)| (b, r + 1)).or(cur.r);
                }
                row
            } else {
                let (l, r) = cur.step(code);
                Some(AlignRow {
                    a: join(l),
                    b: join(r),
                    kind: kind_of(code),
                    minor: code & BIT_MINOR != 0,
                    anchor: code & BIT_ANCHOR != 0,
                })
            };
            i += 1;
            out
        })
    }

    /// 前 `end` 行的迭代（区间迭代用）：一次前向走，O(end)。
    pub fn iter_upto(&self, end: usize) -> impl Iterator<Item = AlignRow> + '_ {
        let n = end.min(self.ops.len());
        // 游标：从第 0 行之前开始，逐条推进（与 `get` 的推导规则一致）
        let mut cur = self.cursor_before(0);
        let mut i = 0usize;
        std::iter::from_fn(move || {
            if i >= n {
                return None;
            }
            let code = self.ops[i];
            let out = if code & BIT_EXC != 0 {
                let row = self.exc.get(&(i as u32)).copied();
                // 例外行之后按它存的地址续（与建表时一致）
                if let Some(e) = row {
                    cur.l = parts(e.a).map(|(b, r)| (b, r + 1)).or(cur.l);
                    cur.r = parts(e.b).map(|(b, r)| (b, r + 1)).or(cur.r);
                }
                row
            } else {
                let (l, r) = cur.step(code);
                Some(AlignRow {
                    a: join(l),
                    b: join(r),
                    kind: kind_of(code),
                    minor: code & BIT_MINOR != 0,
                    anchor: code & BIT_ANCHOR != 0,
                })
            };
            i += 1;
            out
        })
    }

    /// 第 `i` 行是什么类型（**不解整行**；导航/对账的热点走这里）。
    pub fn kind_at(&self, i: usize) -> Option<RowKind> {
        let code = *self.ops.get(i)?;
        if code & BIT_EXC != 0 {
            return self.exc.get(&(i as u32)).map(|r| r.kind);
        }
        Some(kind_of(code))
    }

    /// 按行迭代（物化）。**一次前向走**：游标只推进，不回查。
    ///
    /// 为什么不能写成 `(0..len).map(|i| self.get(i))`：`get` 每次要从 checkpoint
    /// 走到 i（≤256 步），套在循环里就是 O(n×256)——26 万行要跑 6800 万步，
    /// 铺一次行界面就"无响应"（2026-12-08 实报）。
    pub fn iter(&self) -> impl Iterator<Item = AlignRow> + '_ {
        self.iter_upto(self.ops.len())
    }

    /// 改结论：先看走位能不能表达，不能才进例外表。
    pub fn set_kind(&mut self, i: usize, kind: RowKind, minor: bool) -> bool {
        let Some(mut row) = self.get(i) else {
            return false;
        };
        row.kind = kind;
        row.minor = minor;
        self.rewrite(i, row);
        true
    }

    /// 改某一侧地址。`side` 是**名字**：`0` = 第一侧。
    pub fn set_side(&mut self, i: usize, side: usize, v: Option<SideRef>) -> bool {
        let Some(mut row) = self.get(i) else {
            return false;
        };
        if side == 0 {
            row.a = v;
        } else {
            row.b = v;
        }
        self.rewrite(i, row);
        true
    }

    /// 同时改两侧地址。
    pub fn set_sides(&mut self, i: usize, l: Option<SideRef>, r: Option<SideRef>) -> bool {
        let Some(mut row) = self.get(i) else {
            return false;
        };
        row.a = l;
        row.b = r;
        self.rewrite(i, row);
        true
    }

    /// 把第 `i` 行改写成 `row`：与走位一致就只改字节，否则进例外表。
    fn rewrite(&mut self, i: usize, row: AlignRow) {
        // 改这一行会让走位游标在它之后可能偏位（例如把一侧清成缺行，下一行那一侧的
        // 真实文件行号会跳号）。先记下**下一行此刻的真实解码值**，写完本行后把下一行
        // 强制入例外——它带着真实地址，游标由此重同步，后面的 base 行才不会读错。
        let next_before = if i + 1 < self.len() { self.get(i + 1) } else { None };
        let old_code = self.ops[i];
        let old_adv = cursor_adv(kind_of(old_code));
        let mut code = kind_code(row.kind);
        if row.minor {
            code |= BIT_MINOR;
        }
        // 锚点位也要带上：例外收回 base 行时不能把仍是 Same 的锚点抹掉。
        // （改过/非 Same 的行不再是锚点：锚点的定义就是"两侧唯一且同文的 Same 行"。）
        if row.anchor && row.kind == RowKind::Same {
            code |= BIT_ANCHOR;
        }
        let mut cur = self.cursor_before(i);
        for k in (i / CP_STEP) * CP_STEP..i {
            let c = self.ops[k];
            if c & BIT_EXC != 0 {
                if let Some(e) = self.exc.get(&(k as u32)) {
                    cur.l = parts(e.a).map(|(b, r)| (b, r + 1)).or(cur.l);
                    cur.r = parts(e.b).map(|(b, r)| (b, r + 1)).or(cur.r);
                }
            } else {
                cur.step(c);
            }
        }
        let mut probe = cur;
        let (el, er) = probe.step(code);
        if !row_has_unencodable(&row) && (parts(row.a), parts(row.b)) == (el, er) {
            self.exc.remove(&(i as u32));
        } else {
            code |= BIT_EXC;
            self.exc.insert(i as u32, row);
        }
        let new_exc = code & BIT_EXC != 0;
        let old_exc = old_code & BIT_EXC != 0;
        let new_adv = cursor_adv(row.kind);
        self.ops[i] = code;
        // 只有当走位**可能变了**（例外进出 / 推进的侧变了）才需要把下一行钉成例外重同步；
        // 像 `set_kind(Same→Changed)` 这种推进两侧都没变的不必动下一行（保体积）。
        if (new_exc || old_exc || new_adv != old_adv) {
            if let Some(nr) = next_before {
                self.ops[i + 1] |= BIT_EXC;
                self.exc.insert((i + 1) as u32, nr);
            }
        }
        self.invalidate();
    }

    /// 删掉第 `at` 条，返回它（整格移除用）。
    pub fn remove(&mut self, at: usize) -> Option<AlignRow> {
        let gone = self.get(at)?;
        self.replace_range(at, at + 1, Vec::new());
        Some(gone)
    }

    /// 把 `[s, e)` 换成 `cells`（并两行 / 拆行用）。
    pub fn replace_range(&mut self, s: usize, e: usize, cells: Vec<AlignRow>) {
        let mut all: Vec<AlignRow> = self.iter().collect();
        let s = s.min(all.len());
        let e = e.min(all.len()).max(s);
        all.splice(s..e, cells);
        *self = Self::from_rows(&all);
        self.invalidate();
    }

    /// 在第 `at` 条**之前**插入一批行（插入行落位）。
    ///
    /// 插一条会把从 `at` 往后的走位整体挪一行，所以这里**整表重编码**——
    /// 简单、可证明正确；插入是低频动作（一次粘贴一批行），不值得为它写增量。
    pub fn insert(&mut self, at: usize, rows: Vec<AlignRow>) {
        if rows.is_empty() {
            return;
        }
        let mut all: Vec<AlignRow> = self.iter().collect();
        let at = at.min(all.len());
        for (k, r) in rows.into_iter().enumerate() {
            all.insert(at + k, r);
        }
        *self = Self::from_rows(&all);
        self.invalidate();
    }

    /// 截断到前 `n` 行（checkpoint 与例外一起裁）。
    pub fn truncate(&mut self, n: usize) {
        if n >= self.ops.len() {
            return;
        }
        self.ops.truncate(n);
        self.exc = self.exc.split_off(&(n as u32));
        // checkpoint 只保留"行号 < 截断后行数"的那些（多留一个末尾的不影响正确性）
        self.cps.truncate(n / CP_STEP + 1);
        self.invalidate();
    }

    /// 占多少字节（估算：操作码 + checkpoint + 例外行）。
    pub fn bytes(&self) -> usize {
        self.ops.len()
            + self.cps.len() * std::mem::size_of::<(Option<(u32, u32)>, Option<(u32, u32)>)>()
            + self.exc.len() * (std::mem::size_of::<AlignRow>() + 8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(l: Option<(u32, u32)>, r: Option<(u32, u32)>, kind: RowKind, minor: bool) -> AlignRow {
        AlignRow { anchor: Default::default(),
            a: join(l),
            b: join(r),
            kind,
            minor,
        }
    }

    /// **锚点位不能被改结论抹掉**：行先落成例外表，再 `set_kind` 收回 base 编码时，
    /// 若漏写 `BIT_ANCHOR`，该行就悄悄丢了锚点（真文件回车撤销后退化：段边界算错）。
    #[test]
    fn set_kind_preserves_anchor_bit() {
        let mut rows = vec![
            row(Some((0, 0)), Some((0, 0)), RowKind::Same, false),
            row(Some((0, 1)), Some((0, 1)), RowKind::Same, false),
        ];
        rows[0].anchor = true;
        let mut rs = RowScript::from_rows(&rows);
        assert!(rs.get(0).unwrap().anchor, "建表：锚点位写入");
        // 仍是 Same（如重判重写结论但没改同文）：重写 base 字节时必须保留锚点位。
        rs.set_kind(0, RowKind::Same, false);
        assert!(rs.get(0).unwrap().anchor, "重写结论不能抹掉锚点位");
        // 改成 Changed：不再是同文的 Same 行，锚点自然消失。
        rs.set_kind(0, RowKind::Changed, false);
        assert!(!rs.get(0).unwrap().anchor, "改过的行不当锚点");
    }

    /// **互逆**：各种类型混排（含缺行、Blank），逐行取回来必须逐字段相等。
    #[test]
    fn roundtrip_all_kinds() {
        let mut rows = Vec::new();
        let (mut l, mut r) = (0u32, 0u32);
        for i in 0..700usize {
            match i % 5 {
                0 => {
                    rows.push(row(Some((0, l)), Some((0, r)), RowKind::Same, false));
                    l += 1;
                    r += 1;
                }
                1 => {
                    rows.push(row(Some((0, l)), Some((0, r)), RowKind::Changed, i % 10 == 1));
                    l += 1;
                    r += 1;
                }
                2 => {
                    rows.push(row(Some((0, l)), None, RowKind::Only0, false));
                    l += 1;
                }
                3 => {
                    rows.push(row(None, Some((0, r)), RowKind::Only1, false));
                    r += 1;
                }
                _ => {
                    rows.push(row(None, None, RowKind::Blank, false));
                }
            }
        }
        let sc = RowScript::from_rows(&rows);
        assert_eq!(sc.len(), rows.len());
        for (i, want) in rows.iter().enumerate() {
            let got = sc.get(i).expect("第 i 行要在");
            assert_eq!(&got, want, "第 {i} 行往返不一致");
        }
        // 没有例外时应当是纯 1 B/行 + checkpoint
        assert!(sc.bytes() < rows.len() * 2, "不该有例外：{}", sc.bytes());
    }

    /// 例外：地址跳着走（插入行 / 配对打乱）——必须原样存回来。
    #[test]
    fn exceptions_survive() {
        let rows = vec![
            row(Some((0, 5)), Some((0, 5)), RowKind::Same, false),
            // 跳到第 40 行（不是 6）→ 例外
            row(Some((0, 40)), Some((0, 9)), RowKind::Same, false),
            row(Some((0, 41)), Some((0, 10)), RowKind::Changed, false),
        ];
        let sc = RowScript::from_rows(&rows);
        for (i, want) in rows.iter().enumerate() {
            assert_eq!(&sc.get(i).unwrap(), want, "第 {i} 行");
        }
        assert_eq!(sc.exc.len(), 1, "只该有一条例外");
    }

    /// 改结论/地址之后仍能取回新值（改回走位能表达的值时，例外要收掉）。
    #[test]
    fn mutation_keeps_inverse() {
        let rows = vec![
            row(Some((0, 0)), Some((0, 0)), RowKind::Same, false),
            row(Some((0, 1)), Some((0, 1)), RowKind::Same, false),
        ];
        let mut sc = RowScript::from_rows(&rows);
        assert!(sc.set_kind(0, RowKind::Changed, true));
        let got = sc.get(0).unwrap();
        assert_eq!(got.kind, RowKind::Changed);
        assert!(got.minor);
        // 改回 Same：例外应当不存在（走位就能表达）
        assert!(sc.set_kind(0, RowKind::Same, false));
        assert!(sc.exc.is_empty(), "改回走位表达得出来的值，例外要收掉");
        assert_eq!(sc.get(0).unwrap().kind, RowKind::Same);
    }

    /// 体积：10 万行 ≤ 0.15 MB。
    #[test]
    fn size_budget() {
        let rows: Vec<AlignRow> = (0..100_000u32)
            .map(|i| row(Some((0, i)), Some((0, i)), RowKind::Same, false))
            .collect();
        let sc = RowScript::from_rows(&rows);
        assert!(
            sc.bytes() <= 150_000,
            "10 万行应当 ≤ 0.15 MB，实际 {} B",
            sc.bytes()
        );
    }
}
