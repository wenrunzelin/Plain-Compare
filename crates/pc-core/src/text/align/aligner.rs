//! **对齐模块门面 `Aligner`**（2026-12-14 起；B 组逐个补能力）。
//!
//! 对外**只有这一个名字**：`A1 countRows` / `A2 bands` / `A10 markVersion` 已落；
//! `A3 getView`、`A4–A9` 与 `B1 getEditedDoc`、`D 组诊断`随后补。
//!
//! 肚子里两块数据（都是私有字段，不是第二个门面）：
//! - `doc_lines`：两侧行表快照（`Arc<Lines>`，只读；没改的行从这儿取字）；
//! - `table`：对齐表（暂时还是 `AlignGrid`，B 组会收成 `AlignerTable`）。
//!
//! `rev` 的语义（已定）：**跟撤销组走**。操作本身不动 `rev`；
//! 视图关闭一个撤销组时调 [`Aligner::mark_version`]，`rev` + 1。

use std::sync::Arc;

use std::collections::{BTreeMap, BTreeSet};

use crate::text::align::recompare::{recompare_slice, RowView};
use crate::text::align::{AlignGrid, AlignOptions, AlignRow, Anchor, RowAddr, RowKind, SideRef};
use crate::text::contract::{
    Addr, Audit, Band, CellOut, DeleteErr, InsertWhere, Kind, Reconciled, RowDump, RowErr, Span,
    Stats, Status, ViewPair, ViewSlice,
};
use crate::text::lines::Lines;

/// 段重配的长度上限（超了就不重配，保留重判结果；避免无锚点长文件跑全篇 Myers）。
const MAX_REALIGN: usize = 2048;

/// 对齐侧门面。
pub struct Aligner {
    doc_lines: [Arc<Lines>; 2],
    table: AlignGrid,
    /// 比较规则（行内差异、忽略开关）。视图不再自己带一套规则。
    rules: AlignOptions,
    /// **例外表**：稳定槽位 id → 编辑后的那一格（内容可改，id 不变）。
    slots: BTreeMap<u32, Slot>,
    /// 行 → 槽位 id（这一行的这一侧有没有例外）。
    /// 行序变化（插/删/重配）时只改这张表的键，**槽位 id 本身从不改**。
    row_slots: BTreeMap<usize, [Option<u32>; 2]>,
    next_slot: u32,
    /// 自上次 `markVersion` 以来改过的行（重配段的起点）。
    pending: BTreeSet<usize>,
    rev: u64,
    /// 有意删掉/置缺的原文件行号（每侧，1 起，整篇块 1）：`null_row` / `delete_row` /
    /// `restore_row(None,None)` 让某条原行地址离开表时记一笔，恢复原行时划掉。
    /// `PC_STRICT` 覆盖审计用它区分「有意置缺」与「意外丢行」。
    gone: [BTreeSet<u32>; 2],
}

/// **撤销/重做快照**（2026-12-17）：一段编辑组结束后的整份可变态。
///
/// 为什么不是逐条重放 `Prim`：`mark_version` 的 C2b 段重配对会**改行序/行数**
/// （如插入"对面的行"重配后 4 行并回 3 行），旧的行下标在重配后失效，逆操作
/// 按旧下标执行会改错行甚至破坏不变量。快照只复制对齐表（约 1 B/行）与例外表，
/// 两侧只读行表仍是 `Arc` 共享；撤销/重做恢复快照即精确回到组前/组后。
#[derive(Debug, Clone)]
pub struct AlignerSnapshot {
    table: AlignGrid,
    slots: BTreeMap<u32, Slot>,
    row_slots: BTreeMap<usize, [Option<u32>; 2]>,
    next_slot: u32,
    pending: BTreeSet<usize>,
    gone: [BTreeSet<u32>; 2],
}

/// 例外表的一条：一格的"编辑后内容"。`id` 是它的键（写上不变，删了不复用）。
#[derive(Debug, Clone)]
struct Slot {
    text: Box<str>,
    /// 原文件地址（用户插入的行为 `None`）。
    addr: Option<Addr>,
    /// 属于哪一栏（0/1）。
    side: u8,
}

/// **一侧未保存编辑的转移包**（保存另一侧后重建新对齐表时，把未保存侧的编辑差量
/// 原样交给新表继承；照 V2 `SideEditCarry` 语义，适配整篇 `Aligner`）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SideEditCarry {
    /// 侧（0/1）。
    pub side: usize,
    /// 被替换的原行（0 起原行号 → 新文本）；只含与新盘面不同的行。
    pub replaced: Vec<(u64, String)>,
    /// 被置缺/删掉的原行（0 起原行号）。
    pub deleted: Vec<u64>,
    /// 在锚点原行（0 起）之前插入的行；锚点 = 原行数表示文件尾。
    pub inserted_before: Vec<(u64, Vec<String>)>,
}

impl Aligner {
    /// **导出一侧未保存编辑**（保存另一侧后重建对齐表时取走并交给新表继承）。
    /// 无编辑 / 侧非法 → `None`。
    pub fn export_side_edits(&self, side: usize) -> Option<SideEditCarry> {
        if side > 1 {
            return None;
        }
        let side = side.min(1);
        let lc = self.doc_lines[side].lines.len() as u64;
        let view = self.get_view(0, self.table.len());
        let mut present = vec![false; lc as usize];
        let mut replaced: BTreeMap<u64, String> = BTreeMap::new();
        let mut inserted: BTreeMap<u64, Vec<String>> = BTreeMap::new();
        for (idx, pair) in view.rows.iter().enumerate() {
            let c = if side == 0 { pair.a.as_ref() } else { pair.b.as_ref() };
            let Some(c) = c else { continue };
            if let Some(ad) = c.addr {
                let z0 = u64::from(ad.z.saturating_sub(1));
                if z0 < lc {
                    present[z0 as usize] = true;
                    let orig = &self.doc_lines[side].lines[z0 as usize].text;
                    if c.text != *orig {
                        replaced.insert(z0, c.text.clone());
                    }
                }
            } else {
                // 插入行：找它后面最近的同侧原行地址作为锚点；没有 → 文件尾。
                let mut anchor = lc;
                for p2 in &view.rows[idx + 1..] {
                    let c2 = if side == 0 { p2.a.as_ref() } else { p2.b.as_ref() };
                    if let Some(c2) = c2 {
                        if let Some(ad2) = c2.addr {
                            anchor = u64::from(ad2.z.saturating_sub(1));
                            break;
                        }
                    }
                }
                inserted.entry(anchor).or_default().push(c.text.clone());
            }
        }
        let mut deleted: Vec<u64> = Vec::new();
        for z0 in 0..lc {
            if !present[z0 as usize] {
                deleted.push(z0);
            }
        }
        if replaced.is_empty() && deleted.is_empty() && inserted.is_empty() {
            return None;
        }
        Some(SideEditCarry {
            side,
            replaced: replaced.into_iter().collect(),
            deleted,
            inserted_before: inserted.into_iter().collect(),
        })
    }

    /// **继承另一侧未保存编辑**（保存一侧后重建新表时调）：把 `SideEditCarry` 重放到本表
    /// （插入 / 替换 / 置缺），最后按关组路径做段局部重配。
    pub fn adopt_side_edits(&mut self, carry: &SideEditCarry) {
        let side = carry.side.min(1);
        let lc = self.doc_lines[side].lines.len() as u64;
        // 1) 插入：锚点从大到小插，低位原行行号保持稳定。
        let mut ins = carry.inserted_before.clone();
        ins.sort_by(|a, b| b.0.cmp(&a.0));
        for (anchor, texts) in ins {
            let base = if anchor >= lc {
                self.table.len()
            } else {
                match self.row_of_orig_line(side, anchor + 1) {
                    Some(r) => r,
                    None => continue,
                }
            };
            for (i, text) in texts.iter().enumerate() {
                let r = self.insert_row(base + i, InsertWhere::Before);
                let _ = self.set_row(r, side, text);
            }
        }
        // 2) 替换。
        for (z0, text) in &carry.replaced {
            if let Some(r) = self.row_of_orig_line(side, z0 + 1) {
                let _ = self.set_row(r, side, text);
            }
        }
        // 3) 置缺。
        for z0 in &carry.deleted {
            if let Some(r) = self.row_of_orig_line(side, z0 + 1) {
                let _ = self.null_row(r, side);
            }
        }
        self.mark_version();
    }

    /// 原行号（1 起）→ 当前对齐行下标（扫表；整篇行数不大）。
    fn row_of_orig_line(&self, side: usize, z1: u64) -> Option<usize> {
        for row in 0..self.table.len() {
            if self.side_addr(row, side).map(|a| u64::from(a.z)) == Some(z1) {
                return Some(row);
            }
        }
        None
    }

    /// 一页一个（两侧行表 + 对齐表）。
    pub fn new(doc_lines: [Arc<Lines>; 2], table: AlignGrid) -> Self {
        Self {
            doc_lines,
            table,
            rules: AlignOptions::default(),
            slots: BTreeMap::new(),
            row_slots: BTreeMap::new(),
            next_slot: 1,
            pending: BTreeSet::new(),
            rev: 1,
            gone: [BTreeSet::new(), BTreeSet::new()],
        }
    }

    /// 换一套比较规则（行内差异边界会跟着变）。
    pub fn with_rules(mut self, rules: AlignOptions) -> Self {
        self.rules = rules;
        self
    }

    /// 撤消/重做用：拍一份当前可变态快照（只读两侧行表是 `Arc`，不复制）。
    pub fn snapshot(&self) -> AlignerSnapshot {
        AlignerSnapshot {
            table: self.table.clone(),
            slots: self.slots.clone(),
            row_slots: self.row_slots.clone(),
            next_slot: self.next_slot,
            pending: self.pending.clone(),
            gone: self.gone.clone(),
        }
    }

    /// 恢复快照并把版本号设成 `rev`（调用方给"当前 rev + 1"，保证撤销/重做也推进版本）。
    pub fn restore_snapshot(&mut self, snap: &AlignerSnapshot, rev: u64) {
        self.table = snap.table.clone();
        self.slots = snap.slots.clone();
        self.row_slots = snap.row_slots.clone();
        self.next_slot = snap.next_slot;
        self.pending = snap.pending.clone();
        self.gone = snap.gone.clone();
        self.rev = rev;
        self.strict_audit("restore_snapshot");
    }

    /// 这一侧的只读快照（写回要 `origin`、测试要 `ptr_eq` 时用）。
    pub fn lines(&self, side: usize) -> Option<&Arc<Lines>> {
        self.doc_lines.get(side)
    }

    /// 对齐表原样（**crate 内**测试/过渡用；对外不可见——`AlignGrid` 不出门）。
    pub(crate) fn table(&self) -> &AlignGrid {
        &self.table
    }

    // ---------------------------------------------------------------- A1

    /// **A1 `countRows()`**：对齐表行数 = 最末行下标 + 1。
    ///
    /// 视图以它为凭据建导航条；将来上超大文件加"块数"时接口不变。
    pub fn count_rows(&self) -> usize {
        self.table.len()
    }

    // ---------------------------------------------------------------- A2

    /// **A2 `bands()`**：逻辑差异段 `[from, to)`——**极大连续差异串**（相邻差异合成一段，
    /// 中间夹一行 `Same` / `Blank` 就断开），供 `F7` 跳段、段序号与状态栏 `差异段` 计数。
    ///
    /// - `class` 是兼容旧字段的**段级摘要**：段内有改过 → `0`，否则仅第 0 栏 `1` / 仅第 1 栏 `2`；
    /// - **着色不用它**：导航条按 `band_parts()` 的逐类型小段事实着色（2026-12-16 搭档定：
    ///   逻辑段不拆，颜色按实际差异类型拆；`minor` 仍不进段也不打断段）。
    pub fn bands(&self) -> Vec<Band> {
        let parts = self.band_parts();
        let mut out: Vec<Band> = Vec::new();
        for p in parts {
            if let Some(last) = out.last_mut() {
                if last.to == p.from {
                    last.to = p.to;
                    last.class = if last.class == 0 || p.class == 0 {
                        0
                    } else if last.class == 1 || p.class == 1 {
                        1
                    } else {
                        2
                    };
                    continue;
                }
            }
            out.push(p);
        }
        out
    }

    /// **A2b `band_parts()`**：着色块 `[from, to)`——按实际差异类型连续分段：
    /// 改过 `0`、仅第 0 栏 `1`、仅第 1 栏 `2`，相邻类型变了就断开（2026-12-16 搭档定）。
    ///
    /// - `minor`（不重要差异）**不单独成块**、也不打断已开的块；
    /// - 与 `bands()` 同源同版本（同一 `rev`），按需计算、不缓存。
    pub fn band_parts(&self) -> Vec<Band> {
        /// 正在收集的一块（只有块开着时才有效）。
        struct Acc {
            open: Option<usize>,
            class: u8,
        }

        fn close(out: &mut Vec<Band>, acc: &mut Acc, end: usize) {
            if let Some(s) = acc.open.take() {
                if end > s {
                    out.push(Band {
                        from: s,
                        to: end,
                        class: acc.class,
                    });
                }
            }
        }

        fn push_cls(out: &mut Vec<Band>, acc: &mut Acc, i: usize, class: u8) {
            match acc.open {
                None => {
                    acc.open = Some(i);
                    acc.class = class;
                }
                Some(_) if acc.class != class => {
                    close(out, acc, i);
                    acc.open = Some(i);
                    acc.class = class;
                }
                Some(_) => {}
            }
        }

        let n = self.table.len();
        let mut out: Vec<Band> = Vec::new();
        let mut acc = Acc {
            open: None,
            class: 0,
        };

        for i in 0..n {
            let (kind, minor) = self
                .table
                .row(i)
                .map(|r| (r.kind, r.minor))
                .unwrap_or((RowKind::Same, false));
            match kind {
                RowKind::Same | RowKind::Blank => close(&mut out, &mut acc, i),
                RowKind::Changed => {
                    // minor 行既不开块、也不关块：夹在差异块中间就属于那块。
                    if !minor {
                        push_cls(&mut out, &mut acc, i, 0);
                    }
                }
                RowKind::Only0 => push_cls(&mut out, &mut acc, i, 1),
                RowKind::Only1 => push_cls(&mut out, &mut acc, i, 2),
            }
        }
        close(&mut out, &mut acc, n);
        out
    }

    // ---------------------------------------------------------------- A3

    /// **A3 `getView(start, want)`**：给视图一窗成品。
    ///
    /// - `want` **由视图给**（默认 300，从不由这里决定）；
    /// - 越界**不报错**：要 1000 行而表里只有 500 → 返回 500；
    /// - 不存在的行**不补**（返回的表就是短的）；`start` 超出末行 → 空；
    /// - 文本从 `doc_lines` 取（没改的行）、行内差异由 `table` 摊平算好。
    pub fn get_view(&self, start: usize, want: usize) -> ViewSlice {
        let n = self.table.len();
        let end = start.saturating_add(want).min(n);
        if start >= end {
            return ViewSlice {
                base: start,
                rows: Vec::new(),
            };
        }
        let iopt = self.rules.inline_opts();
        let rows: Vec<ViewPair> = (start..end)
            .map(|row| {
                let (p0, p1) = (self.present(row, 0), self.present(row, 1));
                let t0 = self.eff_text(row, 0);
                let t1 = self.eff_text(row, 1);
                let kind = self
                    .table
                    .row(row)
                    .map(|r| r.kind)
                    .unwrap_or(RowKind::Same);
                let minor = self.table.row(row).map(|r| r.minor).unwrap_or(false);
                // 两侧都有字且改过：行内差异现算（编辑后的文本也要算）。
                let (sp0, sp1) = if p0 && p1 && kind == RowKind::Changed {
                    let (x, y) = (t0.clone().unwrap_or_default(), t1.clone().unwrap_or_default());
                    let (s0, s1) = crate::text::align::inline::diff(&x, &y, &iopt);
                    (s0, s1)
                } else {
                    (Vec::new(), Vec::new())
                };
                let _ = minor;
                ViewPair {
                    a: self.cell(row, 0, p0, t0, sp0),
                    b: self.cell(row, 1, p1, t1, sp1),
                    kind: kind_of(kind),
                }
            })
            .collect();
        ViewSlice { base: start, rows }
    }

    /// **过滤投影用的轻量行元数据**：`(kind, minor)`——不构造成品格子、不取文本。
    ///
    /// 视图过滤器（全部/差异/相同/上下文）换档时整表扫一遍只要这一份；
    /// 走 `get_view` 会把每一行的文本与行内差异都算出来，整表扫太重。
    pub fn row_meta(&self, row: usize) -> Option<(Kind, bool)> {
        let r = self.table.row(row)?;
        Some((kind_of(r.kind), r.minor))
    }

    // ---------------------------------------------------------------- A4

    /// **A4 `insertRow(锚点, 前/后)`**：插入一行，**两栏都缺行**；返回新行下标。
    pub fn insert_row(&mut self, anchor: usize, at: InsertWhere) -> usize {
        let pos = match at {
            InsertWhere::Before => anchor,
            InsertWhere::After => anchor.saturating_add(1),
        }
        .min(self.table.len());
        let row = AlignRow {
            a: None,
            b: None,
            kind: RowKind::Blank,
            minor: false,
            anchor: false,
        };
        let got = self.table.insert_at(pos, vec![row]);
        // 槽位 id 不动；只把"行→槽位"的键 + pending 的下标往后挪。
        self.shift_row_slots(pos, 1);
        let old = std::mem::take(&mut self.pending);
        for r in old {
            self.pending.insert(if r >= pos { r + 1 } else { r });
        }
        self.pending.insert(got);
        self.rejudge_segment(got);
        self.strict_audit("insert_row");
        got
    }

    // ---------------------------------------------------------------- A5

    /// **A5 `deleteRow(row)`**：只有**两栏都缺行**时才从表里去掉；否则报哪侧还有内容。
    pub fn delete_row(&mut self, row: usize) -> Result<(), DeleteErr> {
        if row >= self.table.len() {
            return Err(DeleteErr::BothPresent); // 越界按"不能删"处理，不改表
        }
        let (p0, p1) = (self.present(row, 0), self.present(row, 1));
        match (p0, p1) {
            (false, false) => {
                // 删掉整行前，把这一行还挂着的原文件地址记进 gone（覆盖审计用）。
                self.mark_side_gone(row, 0);
                self.mark_side_gone(row, 1);
                self.table.delete(row);
                self.shift_row_slots(row, 0);
                let old = std::mem::take(&mut self.pending);
                for r in old {
                    if r == row {
                        continue;
                    }
                    self.pending.insert(if r > row { r - 1 } else { r });
                }
                self.rejudge_segment(row);
                self.strict_audit("delete_row");
                Ok(())
            }
            (true, false) => Err(DeleteErr::LeftPresent),
            (false, true) => Err(DeleteErr::RightPresent),
            (true, true) => Err(DeleteErr::BothPresent),
        }
    }

    // ---------------------------------------------------------------- A6

    /// **A6 `setRow(row, side, text)`**：替换一格文本（粘贴 / 空行 `""` 都走它）。
    ///
    /// - 同一格反复改：**槽位 id 不变**，只改内容（苹果换梨）；
    /// - 改回与原文相同：删槽位、去掉例外（不留空壳）；
    /// - 栏缺行也能直接写：新建槽位（`addr = None`），不插入行、不动行数。
    pub fn set_row(&mut self, row: usize, side: usize, text: &str) -> Result<(), RowErr> {
        if row >= self.table.len() {
            return Err(RowErr::OutOfRange { row });
        }
        if side > 1 {
            return Err(RowErr::NoAddress { row, side });
        }
        let cur_slot = self.slot_of(row, side).filter(|id| self.slots.contains_key(id));
        match cur_slot {
            Some(id) => {
                let addr = self.slots.get(&id).and_then(|s| s.addr);
                let restored = addr
                    .and_then(|a| self.orig_text(side, a))
                    .as_deref()
                    == Some(text);
                if restored {
                    self.slots.remove(&id);
                    self.set_slot_of(row, side, None);
                } else if let Some(s) = self.slots.get_mut(&id) {
                    s.text = text.into();
                }
            }
            None => match self.side_ref(row, side) {
                Some(SideRef::Text(RowAddr::Blocked { block, row: r })) => {
                    let a = Addr {
                        y: block,
                        z: r.saturating_add(1),
                    };
                    if self.orig_text(side, a).as_deref() != Some(text) {
                        let id = self.alloc_slot(side, Some(a), text);
                        self.set_slot_of(row, side, Some(id));
                    }
                }
                Some(SideRef::Text(RowAddr::Insert { .. })) => {
                    let id = self.alloc_slot(side, None, text);
                    self.set_slot_of(row, side, Some(id));
                }
                Some(SideRef::Dirty(_)) => {
                    let id = self.alloc_slot(side, None, text);
                    self.set_slot_of(row, side, Some(id));
                }
                None => {
                    // 栏缺行：就地补内容（无文件地址，用插入地址表示存在）。
                    self.ensure_side_present(row, side);
                    let id = self.alloc_slot(side, None, text);
                    self.set_slot_of(row, side, Some(id));
                }
            },
        }
        self.pending.insert(row);
        self.rejudge_segment(row);
        self.strict_audit("set_row");
        Ok(())
    }

    // ---------------------------------------------------------------- A7

    /// **A7 `nullRow(row, side)`**：把一格设为缺行。**只做这一件事**——不检测、不删除。
    pub fn null_row(&mut self, row: usize, side: usize) -> Result<(), RowErr> {
        if row >= self.table.len() {
            return Err(RowErr::OutOfRange { row });
        }
        if side > 1 {
            return Err(RowErr::NoAddress { row, side });
        }
        if let Some(id) = self.slot_of(row, side) {
            self.slots.remove(&id);
            self.set_slot_of(row, side, None);
        }
        self.mark_side_gone(row, side);
        self.table.clear_side(row, side);
        self.pending.insert(row);
        self.rejudge_segment(row);
        self.strict_audit("null_row");
        Ok(())
    }

    // ---------------------------------------------------------------- A8

    /// **A8 `testNullRow(row)`**：两栏是否都缺行（纯查询，不改表）。
    pub fn test_null_row(&self, row: usize) -> bool {
        if row >= self.table.len() {
            return false;
        }
        !self.present(row, 0) && !self.present(row, 1)
    }

    // ---------------------------------------------------------------- A9

    /// **A9 `restoreRow(row, side, addr, text)`**：恢复一格的地址与文本（撤销用）。
    ///
    /// 三态：`(Some,Some)` 原文件行 / `(None,None)` 缺行 / `(None,Some)` 用户插入行；
    /// `(Some,None)` 非法。改回原文时删除槽位，不留空壳。
    pub fn restore_row(
        &mut self,
        row: usize,
        side: usize,
        addr: Option<Addr>,
        text: Option<&str>,
    ) -> Result<(), RowErr> {
        if row >= self.table.len() {
            return Err(RowErr::OutOfRange { row });
        }
        if side > 1 {
            return Err(RowErr::NoAddress { row, side });
        }
        let cur_slot = self.slot_of(row, side).filter(|id| self.slots.contains_key(id));
        match (addr, text) {
            (Some(a), Some(t)) => {
                if a.y == 1 {
                    self.gone[side].remove(&a.z);
                }
                self.table
                    .set_side(row, side, Some(SideRef::Text(row_addr(a))));
                if self.orig_text(side, a).as_deref() == Some(t) {
                    if let Some(id) = cur_slot {
                        self.slots.remove(&id);
                    }
                    self.set_slot_of(row, side, None);
                } else {
                    let id = match cur_slot {
                        Some(id) => {
                            if let Some(s) = self.slots.get_mut(&id) {
                                s.text = t.into();
                                s.addr = Some(a);
                            }
                            id
                        }
                        None => self.alloc_slot(side, Some(a), t),
                    };
                    self.set_slot_of(row, side, Some(id));
                }
            }
            (None, None) => {
                if let Some(id) = cur_slot {
                    self.slots.remove(&id);
                }
                self.set_slot_of(row, side, None);
                self.mark_side_gone(row, side);
                self.table.set_side(row, side, None);
            }
            (None, Some(t)) => {
                self.ensure_side_present(row, side);
                let id = match cur_slot {
                    Some(id) => {
                        if let Some(s) = self.slots.get_mut(&id) {
                            s.text = t.into();
                            s.addr = None;
                        }
                        id
                    }
                    None => self.alloc_slot(side, None, t),
                };
                self.set_slot_of(row, side, Some(id));
            }
            (Some(_), None) => return Err(RowErr::NoAddress { row, side }),
        }
        self.pending.insert(row);
        self.rejudge_segment(row);
        self.strict_audit("restore_row");
        Ok(())
    }

    // ---------------------------------------------------------------- 严格自检（F2-10）

    /// **`PC_STRICT` 开关**：`PC_STRICT=1` 强制开；`PC_STRICT=0` 强制关；没设时
    /// **debug 构建默认开**（release 默认关，除非显式设 1）。
    fn strict_on() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| match std::env::var("PC_STRICT") {
            Ok(v) => !(v.is_empty() || v == "0" || v.eq_ignore_ascii_case("false")),
            Err(_) => cfg!(debug_assertions),
        })
    }

    /// 把 `row` 这一侧挂着的原文件行号（整篇块 1）记成「有意置缺/删掉」。
    fn mark_side_gone(&mut self, row: usize, side: usize) {
        if let Some(a) = self.side_addr(row, side) {
            if a.y == 1 {
                self.gone[side].insert(a.z);
            }
        }
    }

    /// **每次写口之后的严格自检**（F2-10）：`check_invariants` + 覆盖审计。
    ///
    /// 覆盖审计用 `table.coverage(n0, n1)`（以原文件行数为准）：
    /// - `dup` 必须为空（同一行号出现两次或地址越界）；
    /// - `missing` 必须**恰好等于** `gone`（有意置缺/删掉的行）；多出来的是意外丢行，
    ///   少掉的是 gone 记账失真。两边对不上就 panic（`PC_STRICT` 模式下带现场）。
    fn strict_audit(&self, site: &str) {
        if !Self::strict_on() {
            return;
        }
        if let Err(e) = self.table.check_invariants() {
            panic!("PC_STRICT[{site}] 不变量不成立：{e}");
        }
        let n0 = self.doc_lines[0].lines.len();
        let n1 = self.doc_lines[1].lines.len();
        let cov = self.table.coverage(n0, n1);
        for side in 0..2 {
            if !cov.dup[side].is_empty() {
                panic!(
                    "PC_STRICT[{site}] 覆盖审计：第 {side} 侧行号重复/越界 {:?}",
                    cov.dup[side]
                );
            }
            let missing: BTreeSet<u32> = cov.missing[side].iter().copied().collect();
            if missing != self.gone[side] {
                let lost: Vec<u32> = missing
                    .difference(&self.gone[side])
                    .copied()
                    .collect();
                let phantom: Vec<u32> = self.gone[side]
                    .difference(&missing)
                    .copied()
                    .collect();
                panic!(
                    "PC_STRICT[{site}] 覆盖审计：第 {side} 侧意外丢行 {lost:?}，已删记录不符 {phantom:?}"
                );
            }
        }
    }

    // ---------------------------------------------------------------- 内部

    /// 拼一格成品（缺行 → `None`，不是空串）。
    fn cell(
        &self,
        row: usize,
        side: usize,
        present: bool,
        text: Option<String>,
        spans: Vec<crate::text::align::inline::Span>,
    ) -> Option<CellOut> {
        if !present {
            return None;
        }
        let addr = self.side_addr(row, side);
        Some(CellOut {
            addr,
            no: addr.map(|a| a.z),
            text: text.unwrap_or_default(),
            spans: spans
                .into_iter()
                .map(|x| Span {
                    start: x.start,
                    end: x.end,
                })
                .collect(),
            minor: self.table.row(row).map(|r| r.minor).unwrap_or(false),
        })
    }

    /// 把一栏"从没有到有"（插入行/栏缺行补字）：
    /// **先把 kind 设成非 `Blank`，再设 `Insert` 侧引用**——顺序反了的话
    /// `RowScript::rewrite` 会把"Blank + 两侧 None"判成 base 形态，把 `Insert` 丢掉
    /// （`parts(Insert)` 是 `None`，与 probe 的 `(None, None)` 相等）。
    fn ensure_side_present(&mut self, row: usize, side: usize) {
        if self.side_ref(row, side).is_some() {
            return;
        }
        let k = if side == 0 {
            RowKind::Only0
        } else {
            RowKind::Only1
        };
        self.table.set_kind(row, k, false);
        self.table.set_side(
            row,
            side,
            Some(SideRef::Text(RowAddr::Insert {
                anchor: Anchor::Start,
                k: (row as u32).saturating_add(1),
            })),
        );
    }

    /// 行序变化后重排"行→槽位"的键：`delta = 1` 插入（`>= at` 后移），
    /// `delta = 0` 删除第 `at` 行（去掉它、后面的前移）。**槽位 id 本身不动**。
    fn shift_row_slots(&mut self, at: usize, delta: isize) {
        if self.row_slots.is_empty() {
            return;
        }
        let old = std::mem::take(&mut self.row_slots);
        for (k, v) in old {
            if delta > 0 {
                self.row_slots.insert(if k >= at { k + 1 } else { k }, v);
            } else if k == at {
                // 被删那一行：它的槽位一起删（槽位不再被引用）
                for id in v.into_iter().flatten() {
                    self.slots.remove(&id);
                }
            } else {
                self.row_slots.insert(if k > at { k - 1 } else { k }, v);
            }
        }
    }

    fn alloc_slot(&mut self, side: usize, addr: Option<Addr>, text: &str) -> u32 {
        let id = self.next_slot.max(1);
        self.next_slot = id.saturating_add(1);
        self.slots.insert(
            id,
            Slot {
                text: text.into(),
                addr,
                side: side as u8,
            },
        );
        id
    }

    fn slot_of(&self, row: usize, side: usize) -> Option<u32> {
        self.row_slots.get(&row).and_then(|e| e[side])
    }

    fn set_slot_of(&mut self, row: usize, side: usize, id: Option<u32>) {
        let e = self.row_slots.entry(row).or_insert([None, None]);
        e[side] = id;
        if e.iter().all(|x| x.is_none()) {
            self.row_slots.remove(&row);
        }
    }

    fn side_ref(&self, row: usize, side: usize) -> Option<SideRef> {
        let r = self.table.row(row)?;
        if side == 0 {
            r.a
        } else {
            r.b
        }
    }

    /// 原文的这一行文本（按快照；地址越界给 `None`）。
    fn orig_text(&self, side: usize, a: Addr) -> Option<String> {
        self.doc_lines
            .get(side)?
            .lines
            .get(a.z.saturating_sub(1) as usize)
            .map(|l| l.text.clone())
    }

    /// 这一格"有没有这一行"：侧引用存在（文本行 / 插入行 / 例外槽位）。
    fn present(&self, row: usize, side: usize) -> bool {
        self.side_ref(row, side).is_some()
    }

    /// 这一格显示什么字：有槽位取槽位内容；否则原文件行取快照。
    fn eff_text(&self, row: usize, side: usize) -> Option<String> {
        if let Some(id) = self.slot_of(row, side) {
            if let Some(s) = self.slots.get(&id) {
                return Some(s.text.to_string());
            }
        }
        match self.side_ref(row, side)? {
            SideRef::Text(RowAddr::Blocked { block, row: r }) => {
                let a = Addr {
                    y: block,
                    z: r.saturating_add(1),
                };
                self.orig_text(side, a)
            }
            _ => None,
        }
    }

    fn side_addr(&self, row: usize, side: usize) -> Option<Addr> {
        match self.side_ref(row, side)? {
            SideRef::Text(RowAddr::Blocked { block, row: r }) => Some(Addr {
                y: block,
                z: r.saturating_add(1),
            }),
            SideRef::Text(RowAddr::Insert { .. }) | SideRef::Dirty(_) => None,
        }
    }

    /// 这一侧的**块脏清单**（从槽位现算：例外行很少，扫一遍很便宜）。
    fn slot_blocks(&self, side: usize) -> BTreeSet<u32> {
        self.slots
            .values()
            .filter(|s| s.side as usize == side)
            .map(|s| s.addr.map(|a| a.y).unwrap_or(1))
            .collect()
    }

    /// **C2 段重判**：把 `row` 所在**锚点段**内的结论重判一遍（不改配对、不改行数）。
    ///
    /// 范围 = 前后最近锚点之间（锚点是"两侧唯一且配在一起"的行，天然是段边界）。
    /// 判的是"这一格此刻与对面那格是什么关系"（`kind` / `minor` / 统计 / 差异段），
    /// 与整篇对齐共用同一套判定（`recompare::judge`），不会出现"载入判同、敲键判异"。
    ///
    /// ⚠ **不改变谁配谁**：配对是输入（`RowView` 按行给），这是引擎的硬约束
    /// （见 `recompare.rs` 头注释）。真正的"重配对"要整篇/下次重载（清单 C2b）。
    fn rejudge_segment(&mut self, row: usize) -> Reconciled {
        let n = self.table.len();
        if n == 0 {
            return Reconciled::default();
        }
        let at = row.min(n - 1);
        let anchor =
            |t: &AlignGrid, i: usize| t.row(i).map(|r| r.anchor).unwrap_or(false);
        let mut start = 0usize;
        for i in (0..at).rev() {
            if anchor(&self.table, i) {
                start = i + 1;
                break;
            }
        }
        let mut end = n;
        for i in (at + 1)..n {
            if anchor(&self.table, i) {
                end = i;
                break;
            }
        }
        if end <= start {
            return Reconciled::default();
        }
        // 先把两侧"此刻的值"抄出来（`RowView` 借本地串，之后才能可变借表）。
        let (mut ta, mut tb) = (Vec::with_capacity(end - start), Vec::with_capacity(end - start));
        let (mut pa, mut pb) = (Vec::new(), Vec::new());
        let (mut ea, mut eb) = (Vec::new(), Vec::new());
        for i in start..end {
            pa.push(self.present(i, 0));
            pb.push(self.present(i, 1));
            ta.push(self.eff_text(i, 0).unwrap_or_default());
            tb.push(self.eff_text(i, 1).unwrap_or_default());
            ea.push(self.eol_at(i, 0));
            eb.push(self.eol_at(i, 1));
        }
        let av: Vec<RowView<'_>> = (0..ta.len())
            .map(|k| RowView {
                present: pa[k],
                text: &ta[k],
                eol: ea[k],
            })
            .collect();
        let bv: Vec<RowView<'_>> = (0..tb.len())
            .map(|k| RowView {
                present: pb[k],
                text: &tb[k],
                eol: eb[k],
            })
            .collect();
        let r = recompare_slice(&mut self.table, start, &av, &bv, &self.rules);
        let mut rec = Reconciled {
            start: r.start,
            end: r.end,
            changed: r.changed,
        };
        // 两侧都缺 = 过渡行（`Blank`）：`judge` 为它给中性的 `Same`，
        // 但表的不变量要求 `Blank`——这里收回口径。
        for i in start..end {
            if !self.present(i, 0) && !self.present(i, 1) {
                if self.table.row(i).map(|r| r.kind) != Some(RowKind::Blank) {
                    self.table.set_kind(i, RowKind::Blank, false);
                    rec.changed += 1;
                }
            }
        }
        self.table.refresh_stats();
        rec
    }

    /// 这一格的行尾（快照里有就按原行；插入/无地址给 `Lf`）。
    fn eol_at(&self, row: usize, side: usize) -> crate::text::Eol {
        self.side_addr(row, side)
            .and_then(|a| self.doc_lines.get(side)?.lines.get(a.z.saturating_sub(1) as usize))
            .map(|l| l.eol)
            .unwrap_or(crate::text::Eol::Lf)
    }

    // ---------------------------------------------------------------- A10

    /// **A10 `markVersion()`**：关闭一个撤销组 → **重配涉及段**（C2b）→ `rev` + 1。
    ///
    /// 视图知道组边界（它管撤销栈；正常编辑与撤销/重做都要调）；操作本身不动 `rev`。
    pub fn mark_version(&mut self) -> u64 {
        self.realign_pending();
        self.rev = self.rev.saturating_add(1);
        self.strict_audit("mark_version");
        self.rev
    }

    /// 对上次 `mark_version` 以来改过的行所在段做段内重配（C2b）。
    fn realign_pending(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let rows: Vec<usize> = self.pending.iter().copied().collect();
        self.pending.clear();
        let n = self.table.len();
        if n == 0 {
            return;
        }
        // 每个被改行 → 它所在段（前后最近锚点之间）；重叠段合并。
        let mut segs: Vec<(usize, usize)> = rows
            .iter()
            .map(|&r| self.segment_bounds(r.min(n - 1)))
            .collect();
        segs.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for (s, e) in segs {
            if let Some(last) = merged.last_mut() {
                if s <= last.1 {
                    if e > last.1 {
                        last.1 = e;
                    }
                    continue;
                }
            }
            merged.push((s, e));
        }
        // 从右往左做：前面的段下标不受后面拼接影响。
        for (s, e) in merged.into_iter().rev() {
            self.realign_span(s, e);
        }
    }

    /// 段边界：从 `row` 向文件头 / 尾**直接扫到最近锚点**（撞到头/尾即止，半段也算一段）。
    /// 编辑行本身是锚点也兼容（不特殊合并）。
    fn segment_bounds(&self, row: usize) -> (usize, usize) {
        let n = self.table.len();
        let mut s = 0usize;
        for i in (0..row).rev() {
            if self.table.row(i).map(|r| r.anchor).unwrap_or(false) {
                s = i + 1;
                break;
            }
        }
        let mut e = n;
        for i in (row + 1)..n {
            if self.table.row(i).map(|r| r.anchor).unwrap_or(false) {
                e = i;
                break;
            }
        }
        (s, e.max(s))
    }

    /// **C2b 段内重配**：段内两侧文本（`doc_lines` + 例外表合成后的当前行）跑一次对齐，
    /// 把新行序列拼回表。行里的地址与槽位 id **原样保留**（抽屉换序、水果与地址不动）。
    ///
    /// 预算：段长超过 [`MAX_REALIGN`] 时不重配（保留 C2 的重判结果）——避免无锚点长文件
    /// 每次编辑跑全篇 Myers。
    fn realign_span(&mut self, s: usize, e: usize) {
        let old_len = e.saturating_sub(s);
        if old_len == 0 {
            return;
        }
        // **空占位行**（两侧都缺）不参与重配，也不许被对齐并掉（如"插一行占位"后 mark_version）：
        // 以第一处空行为界把段切开（右半先做：右边重排不改左半下标），空行本身原样留原位。
        if let Some(b) = (s..e).find(|&i| !self.present(i, 0) && !self.present(i, 1)) {
            self.realign_span(b + 1, e);
            self.realign_span(s, b);
            return;
        }
        // ⑥ 预算：段太长（Myers 预算会超）→ 在预算内找**第一处两栏相同的行**当分界，
        // 右半先做、左半后做（右半重排不改左半下标），递归进去。
        if old_len > MAX_REALIGN {
            let limit = s.saturating_add(MAX_REALIGN).min(e);
            let mut split = None;
            for i in s..limit {
                if self.present(i, 0) && self.present(i, 1) {
                    let (x, y) = (
                        self.eff_text(i, 0).unwrap_or_default(),
                        self.eff_text(i, 1).unwrap_or_default(),
                    );
                    if x == y {
                        split = Some(i);
                        break;
                    }
                }
            }
            if let Some(k) = split {
                self.realign_span(k + 1, e);
                self.realign_span(s, k);
            }
            return;
        }
        // 1) 组装段内两侧的"当前文本行"，并记每个输入行来自哪个旧对齐行。
        let mut l_lines: Vec<crate::text::lines::Line> = Vec::new();
        let mut r_lines: Vec<crate::text::lines::Line> = Vec::new();
        let mut l_src: Vec<(usize, SideRef)> = Vec::new();
        let mut r_src: Vec<(usize, SideRef)> = Vec::new();
        for row in s..e {
            if let Some(rf) = self.side_ref(row, 0) {
                let t = self.eff_text(row, 0).unwrap_or_default();
                l_lines.push(crate::text::lines::Line::new(t, self.eol_at(row, 0)));
                l_src.push((row, rf));
            }
            if let Some(rf) = self.side_ref(row, 1) {
                let t = self.eff_text(row, 1).unwrap_or_default();
                r_lines.push(crate::text::lines::Line::new(t, self.eol_at(row, 1)));
                r_src.push((row, rf));
            }
        }
        if l_lines.is_empty() && r_lines.is_empty() {
            return;
        }
        // 2) 段内对齐（同一套规则）。
        let g = crate::text::align::align(&l_lines, &r_lines, &self.rules);
        let gn = g.len();
        // 文本在段内各侧出现次数（判锚点：Same + 两侧在 + 文本各侧唯一）。
        let mut lc: BTreeMap<String, usize> = BTreeMap::new();
        let mut rc: BTreeMap<String, usize> = BTreeMap::new();
        for l in &l_lines {
            *lc.entry(l.text.clone()).or_insert(0) += 1;
        }
        for l in &r_lines {
            *rc.entry(l.text.clone()).or_insert(0) += 1;
        }
        // 3) 新行序列 + 旧行 → 新行映射。
        let mut new_rows: Vec<AlignRow> = Vec::with_capacity(gn);
        // 旧行→新行按 **(旧行, 侧)** 记：一行的左右两侧重配后可能落到**不同**新行。
        let mut old_to_new: BTreeMap<(usize, u8), usize> = BTreeMap::new();
        for i in 0..gn {
            let Some(gr) = g.row(i) else { continue };
            let decode = |sr: Option<SideRef>, src: &[(usize, SideRef)]| -> Option<(usize, SideRef)> {
                match sr {
                    Some(SideRef::Text(RowAddr::Blocked { row: idx, .. })) => {
                        src.get(idx as usize).copied()
                    }
                    _ => None,
                }
            };
            let a = decode(gr.a, &l_src);
            let b = decode(gr.b, &r_src);
            let anchor = match (gr.kind, &a, &b) {
                (RowKind::Same, Some(_), Some(_)) => match (&gr.a, &gr.b) {
                    (
                        Some(SideRef::Text(RowAddr::Blocked { row: li, .. })),
                        Some(SideRef::Text(RowAddr::Blocked { row: ri, .. })),
                    ) => {
                        let lt = &l_lines[*li as usize].text;
                        let rt = &r_lines[*ri as usize].text;
                        lt == rt && lc.get(lt) == Some(&1) && rc.get(rt) == Some(&1)
                    }
                    _ => false,
                },
                _ => false,
            };
            let (kind, minor) = if a.is_none() && b.is_none() {
                (RowKind::Blank, false)
            } else {
                (gr.kind, gr.minor)
            };
            if let Some((orow, _)) = a {
                old_to_new.insert((orow, 0), s + i);
            }
            if let Some((orow, _)) = b {
                old_to_new.insert((orow, 1), s + i);
            }
            new_rows.push(AlignRow {
                a: a.map(|(_, rf)| rf),
                b: b.map(|(_, rf)| rf),
                kind,
                minor,
                anchor,
            });
        }
        // 4) 换段（先删后插）。
        let delta = gn as isize - old_len as isize;
        for _ in s..e {
            self.table.delete(s);
        }
        self.table.insert_at(s, new_rows);
        // 5) 搬"行→槽位"的键：段内按映射去新行，后面按 delta 位移；**槽位 id 不动**。
        let old_slots = std::mem::take(&mut self.row_slots);
        for (k, v) in old_slots {
            if k >= s && k < e {
                // 两侧各自找新行：左格与右格可能在不同新行上。
                for (side, id) in v.into_iter().enumerate() {
                    let Some(id) = id else { continue };
                    let Some(&nk) = old_to_new.get(&(k, side as u8)) else {
                        continue; // 这一格被并掉（不该发生；槽位仍留在例外表）
                    };
                    if let Some(slot) = self.slots.get(&id) {
                        let ent = self.row_slots.entry(nk).or_insert([None, None]);
                        ent[slot.side as usize] = Some(id);
                    }
                }
            } else {
                let nk = if k >= e {
                    if delta >= 0 {
                        k + delta as usize
                    } else {
                        k.saturating_sub(delta.unsigned_abs())
                    }
                } else {
                    k
                };
                let ent = self.row_slots.entry(nk).or_insert([None, None]);
                for (i, id) in v.into_iter().enumerate() {
                    ent[i] = id;
                }
            }
        }
        self.table.refresh_stats();
    }

    // ---------------------------------------------------------------- C3

    /// **C3 `scan(side, pat, from_row)`**：从第 `from_row` 行起找文本，返回 `(行下标, 字节区间)`。
    ///
    /// 文本页查找用它：**流式逐行找**，不建全文索引、不留副本。
    /// 空串、越界、这一栏缺行 → `None`（不给"假命中"）。
    pub fn scan(
        &self,
        side: usize,
        pat: &str,
        from_row: usize,
    ) -> Option<(usize, std::ops::Range<usize>)> {
        if pat.is_empty() || side > 1 {
            return None;
        }
        let n = self.table.len();
        for row in from_row.min(n)..n {
            if !self.present(row, side) {
                continue;
            }
            let Some(t) = self.eff_text(row, side) else { continue };
            if let Some(off) = t.find(pat) {
                return Some((row, off..off + pat.len()));
            }
        }
        None
    }

    // ---------------------------------------------------------------- A13

    /// **A13 `Find(side, y, pat)`**：在**当前块**（块号 `y`，整篇 = 1）里找字符串。
    ///
    /// 返回 `[(对齐表行下标, [列…]), …]`——每个小组是一行；行内可能有多个命中，所以列是一串
    /// （**字节偏移**，落在行内 `text` 上）。**空 = 这一栏当前块里没有找到**。
    ///
    /// 为什么放在对齐模块：只有它持有当前块完整的行表（含例外表里的编辑后文本）。
    ///
    /// 做法（2026-12-15 搭档定）：**只扫一遍对齐表**——每一行按这一格的指向去行表
    /// （快照）或例外表（`row_slots → slots`）取一次对应文本再找；不反向遍历例外表。
    pub fn find(&self, side: usize, y: u32, pat: &str) -> Vec<(usize, Vec<usize>)> {
        let mut out = Vec::new();
        if side > 1 || pat.is_empty() || y == 0 {
            return out;
        }
        let n = self.table.len();
        for row in 0..n {
            if !self.present(row, side) {
                continue;
            }
            // 这一行属于哪一块：有文件地址取 `addr.y`；插入/补字行归第 1 块。
            let block = self.side_addr(row, side).map(|a| a.y).unwrap_or(1);
            if block != y {
                continue;
            }
            let Some(t) = self.eff_text(row, side) else { continue };
            let cols: Vec<usize> = t.match_indices(pat).map(|(i, _)| i).collect();
            if !cols.is_empty() {
                out.push((row, cols));
            }
        }
        out
    }

    /// **B1 `getEditedDoc(side)`**：编辑过的块序列 `[(块号, content)]`。
    ///
    /// - **只列编辑过的块**（没编辑的块不出现，所以块号不连续）；「编辑过」既包括改字/插行
    ///   的例外槽，也包括丢掉过原行的块（`null_row` / 删行记在 `gone`，哪怕没有改过一个字）；
    /// - 常规文件（< 128 MB）只有一块：`[(1, content)]`；
    /// - `content` = 该块这一栏**编辑后的完整文本**：各行文本 + 行尾（`\n` / `\r\n` / `\r`），
    ///   缺行**不出现**（这一栏没有这一行），空行只留行尾；
    /// - 编码与毛刺不归这里：交给文件模块（它知道 `facts` 与毛刺池）。
    ///
    /// 没有编辑 → 空表（文件模块按"整篇照搬"处理）。
    pub fn get_edited_doc(&self, side: usize) -> Vec<(u32, String)> {
        if side > 1 {
            return Vec::new();
        }
        let mut dirty_blocks = self.slot_blocks(side);
        // 置缺/删行不建槽位：没有改字的槽位时，靠 `gone`（离开原文件的行）认出这一侧脏，
        // 否则纯置缺既不算脏、也不会被保存。当前写回只支持整篇块 1（`write_blocks`），
        // `gone` 也只记块 1 的原行。
        if !self.gone[side].is_empty() {
            dirty_blocks.insert(1);
        }
        if dirty_blocks.is_empty() {
            return Vec::new();
        }
        let n = self.table.len();
        let mut by_block: BTreeMap<u32, String> = BTreeMap::new();
        // 先把脏块建出来：把整份文件的每一行都删光时，下面循环没有"仍存在的行"，
        // 不预置就会返回空表，`is_dirty` 仍为假、空文件写不出去。
        for b in &dirty_blocks {
            by_block.entry(*b).or_default();
        }
        // 插入行没有地址：归到"上一个有地址的行"的块；开头则归第 1 块。
        let mut last_block = 1u32;
        for row in 0..n {
            if let Some(a) = self.side_addr(row, 0).or_else(|| self.side_addr(row, 1)) {
                last_block = a.y.max(1);
            }
            if !self.present(row, side) {
                continue; // 缺行：这一栏没有这一行
            }
            let text = self.eff_text(row, side).unwrap_or_default();
            let eol = self
                .side_addr(row, side)
                .and_then(|a| self.doc_lines.get(side)?.lines.get(a.z.saturating_sub(1) as usize))
                .map(|l| l.eol)
                .unwrap_or(crate::text::Eol::Lf);
            let block = self.side_addr(row, side).map(|a| a.y).unwrap_or(last_block);
            let entry = by_block.entry(block).or_default();
            entry.push_str(&text);
            entry.push_str(eol_str(eol));
        }
        by_block
            .into_iter()
            .filter(|(b, _)| dirty_blocks.contains(b))
            .collect()
    }

    // ---------------------------------------------------------------- A12

    /// **A12 `status()`**：状态栏要的一版对齐结果（总数/相同/差异/仅左/仅右/次要/段数/粗粒度）。
    ///
    /// 数字与 `stats()` / `bands()` 同源同版本；**状态栏经门面取，不许去摸表**。
    pub fn status(&self) -> Status {
        Status::from(self.stats())
    }

    // ---------------------------------------------------------------- D 组

    /// **D1 `stats()`**：分项计数 + 是否粗粒度降级（与 `bands` 段数同源）。
    pub fn stats(&self) -> Stats {
        let s = &self.table.stats;
        Stats {
            rows: s.rows,
            same: s.same,
            changed: s.changed,
            only0: s.only0,
            only1: s.only1,
            minor: s.minor,
            groups: s.groups,
            coarse: s.coarse,
        }
    }

    /// **D2 `audit()`**：每侧每个行号是否恰好出现一次（`is_exact()`）。
    pub fn audit(&self) -> Audit {
        let n0 = self.doc_lines[0].lines.len();
        let n1 = self.doc_lines[1].lines.len();
        let cov = self.table.coverage(n0, n1);
        Audit {
            missing: cov.missing,
            dup: cov.dup,
        }
    }

    /// **D3 `dumpRows(range)`**：逐行 `row / kind / a / b / anchor`（诊断转储用）。
    pub fn dump_rows(&self, range: std::ops::Range<usize>) -> Vec<RowDump> {
        let start = range.start.min(self.table.len());
        let end = range.end.min(self.table.len());
        (start..end)
            .filter_map(|row| {
                let r = self.table.row(row)?;
                Some(RowDump {
                    row,
                    kind: kind_of(r.kind),
                    a: self.side_addr(row, 0),
                    b: self.side_addr(row, 1),
                    anchor: r.anchor,
                })
            })
            .collect()
    }

    /// 当前版本号（视图/导航条比它决定要不要重铺、要不要重取 `bands`）。
    pub fn rev(&self) -> u64 {
        self.rev
    }
}

fn eol_str(e: crate::text::Eol) -> &'static str {
    match e {
        crate::text::Eol::Lf => "\n",
        crate::text::Eol::CrLf => "\r\n",
        crate::text::Eol::Cr => "\r",
        crate::text::Eol::None => "",
    }
}

/// 契约 `Addr` → `RowAddr`（`(y, z)` → `块 y / 行 z-1`）。
fn row_addr(a: Addr) -> RowAddr {
    RowAddr::Blocked {
        block: a.y.max(1),
        row: a.z.saturating_sub(1),
    }
}

fn kind_of(k: RowKind) -> Kind {
    match k {
        RowKind::Same => Kind::Same,
        RowKind::Changed => Kind::Changed,
        RowKind::Only0 => Kind::Only0,
        RowKind::Only1 => Kind::Only1,
        RowKind::Blank => Kind::Blank,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::align::{align, AlignOptions, RowKind};
    use crate::text::contract::{Addr, DeleteErr, InsertWhere, Kind, RowErr};

    fn build(a: &[&str], b: &[&str]) -> Aligner {
        let l = Arc::new(Lines::split(&a.join("\n")));
        let r = Arc::new(Lines::split(&b.join("\n")));
        let table = align(&l.lines, &r.lines, &AlignOptions::default());
        Aligner::new([l, r], table)
    }

    /// **A1**：行数 = 最末行下标 + 1；空表为 0。
    #[test]
    fn count_rows_is_len() {
        let a = build(&["a", "b", "c"], &["a", "b", "c"]);
        assert_eq!(a.count_rows(), 3);
        let e = build(&[], &[]);
        assert_eq!(e.count_rows(), 0, "空表 0 行");
    }

    /// **A2**：相同 → 无段；改一行 → 一段 class 0；只一侧独有 → class 1/2。
    #[test]
    fn bands_classify_and_break_at_same() {
        let same = build(&["a", "b", "c"], &["a", "b", "c"]);
        assert!(same.bands().is_empty(), "全相同没有段");

        let changed = build(&["a", "B", "c"], &["a", "b", "c"]);
        assert_eq!(
            changed.bands(),
            vec![Band {
                from: 1,
                to: 2,
                class: 0
            }]
        );

        let left_only = build(&["a", "b", "c"], &["a", "c"]);
        let bs = left_only.bands();
        assert_eq!(bs.len(), 1);
        assert_eq!(bs[0].class, 1, "只有第 0 栏有 → class 1");
        assert_eq!(
            (bs[0].from, bs[0].to),
            (1, 2),
            "段只覆盖差异行，不外扩"
        );
    }

    /// **A2 / A2b**：相邻的改过 + 单侧独有：逻辑段仍合一段（`F7`/计数），
    /// 着色块按实际类型分开（不再合并成一种颜色，2026-12-16 定）。
    #[test]
    fn mixed_run_keeps_logical_band_but_splits_color_parts() {
        // 直接摆 kind：第 1 行改过、第 2 行只有第 0 栏、第 3 行只有第 1 栏；中间没有 Same。
        let mut m = build(&["a", "b", "c", "d", "e"], &["a", "b", "c", "d", "e"]);
        {
            let t = m.table_mut_for_test();
            assert!(t.set_kind(1, RowKind::Changed, false));
            assert!(t.set_kind(2, RowKind::Only0, false));
            assert!(t.set_kind(3, RowKind::Only1, false));
        }
        assert_eq!(
            m.bands(),
            vec![Band { from: 1, to: 4, class: 0 }],
            "逻辑段：极大连续差异串"
        );
        assert_eq!(
            m.band_parts(),
            vec![
                Band { from: 1, to: 2, class: 0 },
                Band { from: 2, to: 3, class: 1 },
                Band { from: 3, to: 4, class: 2 },
            ],
            "着色块：改过/仅左/仅右各自成块"
        );
    }

    /// **A2**：只有第 1 栏 → class 2。
    #[test]
    fn only_right_is_class_two() {
        let mut m = build(&["a", "b", "c"], &["a", "b", "c"]);
        assert!(m.table_mut_for_test().set_kind(1, RowKind::Only1, false));
        let bs = m.bands();
        assert_eq!(bs.len(), 1);
        assert_eq!(bs[0].class, 2);
    }

    /// **A2**：`minor` 单独一行（两侧都相同之外只差空白）**不出段**。
    #[test]
    fn minor_only_does_not_open_a_band() {
        let mut a = build(&["a", "b", "c"], &["a", "b", "c"]);
        // 把第 1 行标成"不重要差异"：它不开段。
        assert!(a.table_mut_for_test().set_kind(1, RowKind::Changed, true));
        assert!(a.bands().is_empty(), "minor 不进导航条");
    }

    /// **A2**：`minor` 夹在差异段中间时**不断段**。
    #[test]
    fn minor_inside_a_band_does_not_split_it() {
        let mut a = build(&["a", "B", "C", "d"], &["a", "b", "c", "d"]);
        assert!(a.table_mut_for_test().set_kind(2, RowKind::Changed, true));
        let bs = a.bands();
        assert_eq!(bs.len(), 1, "minor 行属于这一段，不切开");
        assert_eq!((bs[0].from, bs[0].to), (1, 3));
    }

    /// **A3**：`want` 由调用方给；越界不报错、不补行；`start` 超出末行给空。
    #[test]
    fn get_view_clamps_without_error() {
        let a = build(&["a", "b", "c"], &["a", "B", "c"]);
        let v = a.get_view(0, 300);
        assert_eq!(v.base, 0);
        assert_eq!(v.rows.len(), 3, "要 300 只给存在的 3 行");
        assert_eq!(v.rows[1].kind, Kind::Changed);
        assert_eq!(v.rows[1].a.as_ref().map(|c| c.text.as_str()), Some("b"));
        assert_eq!(v.rows[1].b.as_ref().map(|c| c.text.as_str()), Some("B"));
        assert!(!v.rows[1].a.as_ref().unwrap().spans.is_empty(), "改过的行要有行内区间");

        let tail = a.get_view(2, 10);
        assert_eq!((tail.base, tail.rows.len()), (2, 1), "到尾部自然截断");

        let far = a.get_view(9, 10);
        assert!(far.rows.is_empty(), "start 越界给空，不 panic");

        let zero = a.get_view(0, 0);
        assert!(zero.rows.is_empty(), "want=0 给空");
    }

    /// **A3**：缺行的格子是 `None`，不给空串（与 A6 的空行区分）。
    #[test]
    fn get_view_missing_cell_is_none() {
        // 第 0 栏多一行 `b`：这一行第 1 栏缺行。
        let a = build(&["a", "b", "c"], &["a", "c"]);
        let v = a.get_view(0, 8);
        let row = v
            .rows
            .iter()
            .find(|r| r.kind == Kind::Only0)
            .expect("应有一行只有第 0 栏");
        assert!(row.a.is_some(), "有字那侧要有格子");
        assert!(row.b.is_none(), "缺行那侧是 None，不是空串");
    }

    /// **A4**：插一行 → 两栏都缺行、行数 +1；前/后位置都对。
    #[test]
    fn insert_row_is_blank_and_positioned() {
        let mut a = build(&["a", "b"], &["a", "b"]);
        let i = a.insert_row(0, InsertWhere::After);
        assert_eq!(i, 1);
        assert_eq!(a.count_rows(), 3);
        assert!(a.test_null_row(1), "新行两栏都缺");
        assert_eq!(a.table().row(1).unwrap().kind, RowKind::Blank);
        assert_eq!(a.insert_row(1, InsertWhere::Before), 1, "插在前");
        assert_eq!(a.count_rows(), 4);
    }

    /// **A5**：只有两栏都缺才能删；有内容要报是哪一侧。
    #[test]
    fn delete_row_only_when_both_missing() {
        let mut a = build(&["a", "b"], &["a", "b"]);
        assert_eq!(a.delete_row(0), Err(DeleteErr::BothPresent));
        let i = a.insert_row(0, InsertWhere::After);
        assert_eq!(a.delete_row(i), Ok(()));
        assert_eq!(a.count_rows(), 2, "删掉插入行，回到两行");

        // 只一侧有内容：删一侧后测试 LeftPresent/RightPresent。
        a.null_row(0, 0).unwrap();
        assert_eq!(a.delete_row(0), Err(DeleteErr::RightPresent));
        a.null_row(0, 1).unwrap();
        assert!(a.test_null_row(0));
        assert_eq!(a.delete_row(0), Ok(()));
        assert_eq!(a.count_rows(), 1);
    }

    /// **A6**：栏缺行（另一栏在）→ 直接 `setRow`，不插入行、地址是 `None`。
    #[test]
    fn set_row_on_missing_cell_needs_no_insert() {
        let mut a = build(&["a", "b"], &["a", "b"]);
        a.null_row(0, 0).unwrap();
        assert_eq!(a.count_rows(), 2, "对齐行还在");
        a.set_row(0, 0, "补").unwrap();
        assert_eq!(a.count_rows(), 2, "不插行");
        let v = a.get_view(0, 4);
        let c = v.rows[0].a.as_ref().unwrap();
        assert_eq!(c.text, "补");
        assert!(c.addr.is_none(), "没有文件地址（这一栏原本没这一行）");
        assert!(!a.test_null_row(0), "补完就有这一行了");
    }

    /// **A6**：表里少一行（两栏都缺）→ 必须先 `insertRow` 再 `setRow`。
    #[test]
    fn set_row_on_inserted_blank_row_fills_cell() {
        let mut a = build(&["a"], &["a"]);
        let i = a.insert_row(0, InsertWhere::After);
        assert!(a.test_null_row(i), "插入行两栏都缺");
        a.set_row(i, 0, "x").unwrap();
        assert_eq!(a.count_rows(), 2);
        assert!(!a.test_null_row(i));
        assert_eq!(a.get_view(0, 4).rows[1].a.as_ref().map(|c| c.text.as_str()), Some("x"));
    }

    /// **A7 + A8**：`nullRow` 只置缺、不删；两栏都缺才 `testNullRow` 为真。
    #[test]
    fn null_row_never_deletes() {
        let mut a = build(&["a", "b"], &["a", "b"]);
        assert_eq!(a.count_rows(), 2);
        a.null_row(0, 0).unwrap();
        assert_eq!(a.count_rows(), 2, "只置缺，行还在");
        assert!(!a.test_null_row(0), "另一栏还有内容");
        assert_eq!(a.table().row(0).unwrap().kind, RowKind::Only1);
        a.null_row(0, 1).unwrap();
        assert!(a.test_null_row(0));
        assert_eq!(a.count_rows(), 2, "仍不删——删除由视图显式调 A5");
    }

    /// **A6**：`setRow` 写例外层、翻结论、不改行数；`getView` 看到新字与行内区间。
    #[test]
    fn set_row_edits_cell_and_kind() {
        let mut a = build(&["a", "b"], &["a", "b"]);
        let r0 = a.rev();
        a.set_row(1, 0, "B").unwrap();
        assert_eq!(a.count_rows(), 2, "不改行数");
        assert_eq!(a.rev(), r0, "操作不动 rev");
        let v = a.get_view(0, 8);
        assert_eq!(v.rows[1].kind, Kind::Changed);
        let cell = v.rows[1].a.as_ref().unwrap();
        assert_eq!(cell.text, "B");
        assert_eq!((cell.no, cell.addr.map(|x| x.z)), (Some(2), Some(2)));
        assert!(!cell.spans.is_empty(), "改过的行要有行内区间");
    }

    /// **A6**：空串 = 空行（仍在），不是缺行；`nullRow` 才是缺行。
    #[test]
    fn set_row_empty_string_is_blank_line_not_missing() {
        let mut a = build(&["a", "b"], &["a", "b"]);
        a.set_row(0, 0, "").unwrap();
        assert!(!a.test_null_row(0), "空行还在");
        let v = a.get_view(0, 4);
        assert_eq!(v.rows[0].a.as_ref().map(|c| c.text.as_str()), Some(""));
        assert!(v.rows[0].a.as_ref().unwrap().addr.is_some(), "空行有地址");
    }

    /// **A9**：三态恢复；`(Some, None)` 拒；插入行恢复成无地址。
    #[test]
    fn restore_row_three_states() {
        let mut a = build(&["a"], &["a"]);
        // 先整行置缺，再看三态恢复。
        a.null_row(0, 0).unwrap();
        a.null_row(0, 1).unwrap();
        // 插入行（无地址、有文本）
        a.restore_row(0, 0, None, Some("user")).unwrap();
        assert!(!a.test_null_row(0));
        let v = a.get_view(0, 4);
        assert_eq!(v.rows[0].a.as_ref().unwrap().text, "user");
        assert!(v.rows[0].a.as_ref().unwrap().addr.is_none(), "不伪造地址");
        assert_eq!(v.rows[0].kind, Kind::Only0);

        // 原文件行（有地址、有文本）
        let addr = Addr { y: 1, z: 1 };
        a.restore_row(0, 0, Some(addr), Some("a")).unwrap();
        a.restore_row(0, 1, Some(addr), Some("a")).unwrap();
        assert_eq!(a.get_view(0, 4).rows[0].a.as_ref().unwrap().addr, Some(addr));

        // 缺行
        a.restore_row(0, 1, None, None).unwrap();
        a.restore_row(0, 0, None, None).unwrap();
        assert_eq!(a.get_view(0, 4).rows[0].a, None);

        // 非法：有地址没字
        assert_eq!(
            a.restore_row(0, 0, Some(addr), None),
            Err(RowErr::NoAddress { row: 0, side: 0 })
        );
    }

    /// **例外层随插/删挪键**：编辑第 2 行后，在它前面插一行，字要跟着行走。
    #[test]
    fn exceptions_follow_rows_on_insert_and_delete() {
        let mut a = build(&["a", "b", "c"], &["a", "b", "c"]);
        a.set_row(2, 0, "Z").unwrap();
        let pos = a.insert_row(1, InsertWhere::After);
        assert_eq!(pos, 2);
        assert_eq!(
            a.get_view(0, 8)
                .rows
                .get(3)
                .and_then(|r| r.a.as_ref())
                .map(|c| c.text.as_str()),
            Some("Z"),
            "第 2 行变成第 3 行，例外跟着走"
        );
        a.delete_row(pos).unwrap();
        assert_eq!(
            a.get_view(0, 8)
                .rows
                .get(2)
                .and_then(|r| r.a.as_ref())
                .map(|c| c.text.as_str()),
            Some("Z"),
            "删掉插入行，例外挪回第 2 行"
        );
    }

    /// **B1**：没编辑 → 空表；编辑一行 → 单块全篇文本（含新字与行尾）。
    #[test]
    fn edited_doc_lists_only_edited_blocks() {
        let mut a = build(&["a", "b", "c"], &["a", "b", "c"]);
        assert!(a.get_edited_doc(0).is_empty(), "没编辑 → 不列块");

        a.set_row(1, 0, "B").unwrap();
        let doc = a.get_edited_doc(0);
        assert_eq!(doc.len(), 1, "<128MB 只有一块");
        assert_eq!(doc[0].0, 1);
        assert_eq!(
            doc[0].1, "a\nB\nc",
            "改后的字在；末行没有行尾（原文件如此）"
        );
        assert!(
            a.get_edited_doc(1).is_empty(),
            "另一栏没编辑 → 不列块（脏清单按栏记）"
        );
    }

    /// **B1**：缺行不写进内容（这一栏没有这一行），空行只留行尾。
    #[test]
    fn edited_doc_skips_missing_and_keeps_blank() {
        // 第 0 栏多一行 "x"；第 1 栏相应位置缺行。
        let mut a = build(&["a", "x", "b"], &["a", "b"]);
        a.set_row(1, 0, "y").unwrap();
        let c0 = a.get_edited_doc(0);
        assert_eq!(c0[0].1, "a\ny\nb", "第 0 栏三行都在");

        // 第 1 栏只改第 0 行；"x" 那行本来就没有 → 内容里不出现。
        a.set_row(0, 1, "A").unwrap();
        let c1 = a.get_edited_doc(1);
        assert_eq!(c1[0].1, "A\nb", "缺行不写；两行");
    }


    /// **B1**：纯置缺/删行（没有任何改字槽位）也要把那一侧的块算成脏：
    /// 否则 `get_edited_doc` 为空 → `is_dirty` 为假 → 保存直接跳过，原行漏删。
    #[test]
    fn edited_doc_marks_blocks_with_removed_original_rows() {
        let mut a = build(&["a", "b", "c"], &["a", "b", "c"]);
        a.null_row(1, 0).unwrap();
        assert_eq!(a.get_edited_doc(0), vec![(1, "a\nc".to_string())]);
        assert!(a.get_edited_doc(1).is_empty(), "另一侧没动，不脏");

        // 两侧置缺后删对齐行：两侧都脏，文本都不含被删行。
        let mut b = build(&["a", "b", "c"], &["a", "b", "c"]);
        b.null_row(1, 0).unwrap();
        b.null_row(1, 1).unwrap();
        b.delete_row(1).unwrap();
        assert_eq!(b.get_edited_doc(0), vec![(1, "a\nc".to_string())]);
        assert_eq!(b.get_edited_doc(1), vec![(1, "a\nc".to_string())]);

        // 全删光：脏块仍要出现在返回里（空串），否则空文件保存会被当成没编辑。
        let mut d = build(&["a", "b"], &["a", "b"]);
        for r in (0..2).rev() {
            d.null_row(r, 0).unwrap();
            d.null_row(r, 1).unwrap();
            d.delete_row(r).unwrap();
        }
        assert_eq!(d.get_edited_doc(0), vec![(1, String::new())]);
        assert_eq!(d.get_edited_doc(1), vec![(1, String::new())]);

        // 恢复原行（地址 + 原文）→ 不再丢行，回净。
        let mut e = build(&["a", "b"], &["a", "b"]);
        e.null_row(0, 0).unwrap();
        assert!(!e.get_edited_doc(0).is_empty());
        e.restore_row(0, 0, Some(Addr { y: 1, z: 1 }), Some("a")).unwrap();
        assert!(e.get_edited_doc(0).is_empty(), "恢复原行后不脏");
    }

    /// **B1**：插入行/删行都体现在内容里。
    #[test]
    fn edited_doc_reflects_insert_and_delete() {
        let mut a = build(&["a", "b", "c"], &["a", "b", "c"]);
        a.set_row(1, 0, "B").unwrap();
        let i = a.insert_row(0, InsertWhere::After);
        a.restore_row(i, 0, None, Some("new")).unwrap();
        a.restore_row(i, 1, None, Some("new")).unwrap();
        assert_eq!(a.get_edited_doc(0)[0].1, "a\nnew\nB\nc");

        // 删掉原来的第 3 行（c）：先两侧置缺，再删。
        a.null_row(3, 0).unwrap();
        a.null_row(3, 1).unwrap();
        a.delete_row(3).unwrap();
        // 末尾那行原来带 `\n`（它原本是中间行）：**行尾按原行保留**，不因变成末行就抹掉。
        assert_eq!(a.get_edited_doc(0)[0].1, "a\nnew\nB\n", "行没了，内容也少一行");
    }

    /// **C2**：段重判只覆盖"锚点之间"那一段。
    #[test]
    fn rejudge_scopes_to_anchor_segment() {
        let mut a = build(&["a", "b", "c", "d", "e"], &["a", "b", "X", "d", "e"]);
        // 把第 2 行改回去，这一段重判。
        a.set_row(2, 1, "c").unwrap();
        let rec = a.rejudge_segment(2);
        assert!(rec.start <= 2 && rec.end > 2, "范围要包住被改行");
        assert_eq!(a.table().row(2).unwrap().kind, RowKind::Same, "改回后判相同");
    }

    /// **C2**：开了忽略空白时，"只差空白"判 `Changed + minor`（进统计，不进导航段）。
    #[test]
    fn rejudge_marks_minor_when_ignoring_whitespace() {
        let opt = AlignOptions {
            ignore_whitespace: true,
            ..Default::default()
        };
        let mut a = build(&["a", "b"], &["a", "b"]).with_rules(opt);
        a.set_row(1, 0, "b  b").unwrap();
        a.set_row(1, 1, "b b").unwrap();
        let r = a.table().row(1).unwrap();
        assert_eq!(r.kind, RowKind::Changed);
        assert!(r.minor, "忽略空白后一样 → 不重要差异");
        assert_eq!(a.stats().minor, 1);
        assert!(a.bands().is_empty(), "minor 不进导航条");
    }

    /// **C2**：两侧都缺的过渡行仍是 `Blank`（`judge` 的中性 `Same` 要收回）。
    #[test]
    fn rejudge_keeps_void_rows_blank() {
        let mut a = build(&["a"], &["a"]);
        let i = a.insert_row(0, InsertWhere::After);
        assert!(a.test_null_row(i));
        assert_eq!(a.table().row(i).unwrap().kind, RowKind::Blank);
    }

    /// **C3**：逐行找；跳过缺行与空串；`from_row` 生效。
    #[test]
    fn scan_finds_next_occurrence() {
        let a = build(&["abc", "def", "abc"], &["abc", "def", "abc"]);
        assert_eq!(a.scan(0, "bc", 0), Some((0, 1..3)));
        assert_eq!(a.scan(0, "bc", 1), Some((2, 1..3)));
        assert_eq!(a.scan(0, "bc", 3), None);
        assert_eq!(a.scan(0, "", 0), None);
        assert_eq!(a.scan(1, "zzz", 0), None);

        let b = build(&["a", "x", "b"], &["a", "b"]);
        assert_eq!(b.scan(1, "x", 0), None, "缺行不假命中");
        assert_eq!(b.scan(0, "x", 0), Some((1, 0..1)));
    }

    /// **A13**：当前块找字符串——每行一组（行下标 + 多个列），空 = 没找到。
    #[test]
    fn find_writes_rows_and_columns() {
        let a = build(&["abc bc", "def", "abc"], &["abc bc", "def", "abc"]);
        let hits = a.find(0, 1, "bc");
        assert_eq!(
            hits,
            vec![(0, vec![1, 4]), (2, vec![1])],
            "第 0 行两处、第 2 行一处；第 1 行没有"
        );
        assert!(a.find(0, 1, "zzz").is_empty(), "没找到给空");
        assert!(a.find(0, 2, "bc").is_empty(), "块号 2 不存在（整篇只有 1）");
        assert!(a.find(0, 1, "").is_empty(), "空串不给无数命中");

        // 编辑后的字也参与查找（例外表优先）。
        let mut b = build(&["a", "b"], &["a", "b"]);
        b.set_row(0, 0, "xyz").unwrap();
        assert_eq!(b.find(0, 1, "y"), vec![(0, vec![1])]);
        // 缺行那一侧不命中。
        let c = build(&["a", "x", "b"], &["a", "b"]);
        assert!(c.find(1, 1, "x").is_empty());
        assert_eq!(c.find(0, 1, "x"), vec![(1, vec![0])]);

        // **只在例外表里的字**（插入行，没有文件行）：靠对齐表里的槽位引用定位到行下标。
        let mut d = build(&["a", "b"], &["a", "b"]);
        let i = d.insert_row(0, InsertWhere::After);
        d.set_row(i, 0, "ZZ").unwrap();
        assert_eq!(d.find(0, 1, "ZZ"), vec![(i, vec![0])], "例外槽位里的字也能找到");
        assert!(d.find(1, 1, "ZZ").is_empty(), "另一栏没有");
    }

    /// **A12**：状态栏接口的账——`diff = changed + only0 + only1`，与 `stats`/`bands` 同源。
    #[test]
    fn status_reflects_counts() {
        let mut a = build(&["a", "b", "c"], &["a", "B", "c"]);
        let st = a.status();
        assert_eq!(st.total, 3);
        assert_eq!((st.same, st.changed, st.only0, st.only1), (2, 1, 0, 0));
        assert_eq!(st.diff, 1);
        assert_eq!(st.groups, a.bands().len());
        assert!(!st.coarse);

        a.set_row(1, 0, "B").unwrap(); // 改成和右边一样
        let st2 = a.status();
        assert_eq!((st2.same, st2.changed, st2.diff), (3, 0, 0));
        assert!(st2.groups == 0);
    }

    /// **D 组**：stats 恒等、audit 精确、dump 行数与地址。
    #[test]
    fn diagnostics_stats_audit_dump() {
        let mut a = build(&["a", "b", "c"], &["a", "b", "c"]);
        a.set_row(1, 0, "B").unwrap();
        let st = a.stats();
        assert_eq!(st.rows, st.same + st.changed + st.only0 + st.only1, "恒等式");
        assert_eq!(st.changed, 1);
        assert_eq!(st.groups, a.bands().len(), "段数与 stats.groups 同源");

        let au = a.audit();
        assert!(au.is_exact(), "每侧每行恰好一次");
        assert!(au.missing.iter().all(|v| v.is_empty()));

        let d = a.dump_rows(0..3);
        assert_eq!(d.len(), 3);
        assert_eq!(d[1].kind, Kind::Changed);
        assert_eq!(d[1].a.map(|x| x.z), Some(2));
        // 锚点只标"两侧唯一且配在一起的相同行"：第 0/2 行是，改过的第 1 行不是。
        assert!(d[0].anchor && d[2].anchor, "未改的唯一行是锚点");
        assert!(!d[1].anchor, "改过的行不是锚点");
    }

    /// **C2b**：空占位行（两侧都缺）过了 `mark_version` 还在原位，不被对齐并掉。
    #[test]
    fn realign_keeps_blank_placeholder_row() {
        let mut a = build(&["a", "b", "c"], &["a", "b", "c"]);
        let i = a.insert_row(0, InsertWhere::After);
        assert_eq!(i, 1);
        assert!(a.test_null_row(1));
        a.mark_version();
        assert_eq!(a.count_rows(), 4, "插进来的空占位行不能被重配并掉");
        assert!(a.test_null_row(1), "还在原位（两栏都缺）");
        assert_eq!(a.table().row(1).map(|r| r.kind), Some(RowKind::Blank));

        // 空行夹在一段非锚点内容中间也一样：以它为界切开，左右各自重配、它不动。
        let mut b = build(&["x", "y", "z"], &["x", "Y", "z"]);
        let k = b.insert_row(1, InsertWhere::After);
        assert_eq!(k, 2);
        b.mark_version();
        assert_eq!(b.count_rows(), 4);
        assert!(b.test_null_row(2));
    }

    /// **C2b**：插入一行"对面的行" → 段内重配后配对修好，编辑文本与槽位不丢。
    #[test]
    fn realign_repairs_pairing_after_insert() {
        let mut a = build(&["a", "c"], &["a", "b", "c"]);
        let i = a.insert_row(0, InsertWhere::After);
        a.set_row(i, 0, "b").unwrap();
        assert_eq!(a.get_view(0, 10).rows[i].kind, Kind::Only0);
        let rev0 = a.rev();
        assert_eq!(a.mark_version(), rev0 + 1);

        assert_eq!(a.count_rows(), 3, "重配后收成 3 行（b 配上 b）");
        let v = a.get_view(0, 10);
        assert!(v.rows.iter().all(|r| r.kind == Kind::Same), "三行全相同");
        assert_eq!(
            a.get_edited_doc(0),
            vec![(1, "a\nb\nc".to_string())],
            "插入行的字还在（槽位没丢）"
        );
        assert!(a.audit().is_exact(), "每侧每行恰好一次");
    }

    /// **F2-10**：严格自检默认在 debug/test 构建开启；正常写口（置缺/删行/重配/撤销快照）
    /// 覆盖审计与 `gone` 记账一致，不误报。
    #[test]
    fn strict_audit_passes_through_edits_and_undo() {
        assert!(Aligner::strict_on(), "debug/test 构建默认开启 PC_STRICT");
        let mut a = build(&["a", "b", "c"], &["a", "b", "c"]);
        // 置缺一侧 → 该行进 gone；再改字、重配、整行删都仍对得上。
        a.null_row(1, 0).unwrap();
        a.set_row(1, 1, "B").unwrap();
        a.mark_version();
        let snap = a.snapshot();
        a.null_row(1, 1).unwrap();
        a.delete_row(1).unwrap();
        assert_eq!(a.count_rows(), 2);
        a.strict_audit("test_delete");
        // 快照恢复（撤销）：gone 一并恢复，第 1 行回来，再看严格审计仍过。
        a.restore_snapshot(&snap, a.rev() + 1);
        assert_eq!(a.count_rows(), 3);
        a.strict_audit("test_restore");
    }

    /// **F2-10**：表里悄悄少了一行（没进 `gone`）时，严格审计必须 panic 抓住——
    /// 这正是「状态跑歪了才发现」要防的那类。
    #[test]
    #[should_panic(expected = "意外丢行")]
    fn strict_audit_catches_silent_lost_line() {
        let mut a = build(&["a", "b", "c"], &["a", "b", "c"]);
        a.table.delete(0); // 直接删表行、不记 gone（模拟丢行）
        a.strict_audit("test_lost");
    }

    /// **C2b**：改字后重配——编辑内容不丢，结论仍为改过。
    #[test]
    fn realign_keeps_edited_text() {
        let mut a = build(&["a", "b", "c"], &["a", "b", "c"]);
        a.set_row(1, 0, "B").unwrap();
        a.mark_version();
        let v = a.get_view(0, 10);
        assert_eq!(v.rows[1].kind, Kind::Changed);
        assert_eq!(v.rows[1].a.as_ref().map(|c| c.text.as_str()), Some("B"));
        assert_eq!(a.get_edited_doc(0), vec![(1, "a\nB\nc".to_string())]);
    }

    /// **槽位模型**：反复改同一格 id 不变；改回原文删槽位；别的槽位 id 不漂。
    #[test]
    fn slot_ids_are_stable_and_not_shifted() {
        let mut a = build(&["a", "b"], &["a", "b"]);
        a.set_row(0, 0, "x").unwrap();
        let id = a.slot_of(0, 0).unwrap();
        a.set_row(0, 0, "y").unwrap();
        assert_eq!(a.slot_of(0, 0), Some(id), "反复改：id 不变");
        assert_eq!(a.slots.get(&id).map(|s| s.text.as_ref()), Some("y"));
        a.set_row(0, 0, "a").unwrap();
        assert!(a.slot_of(0, 0).is_none(), "改回原文：槽位删掉");
        assert!(a.slots.is_empty(), "不留空壳");

        a.set_row(1, 0, "Q").unwrap();
        let idb = a.slot_of(1, 0).unwrap();
        let i = a.insert_row(0, InsertWhere::After);
        a.set_row(i, 0, "new").unwrap();
        let idc = a.slot_of(i, 0).unwrap();
        assert_ne!(idb, idc);
        a.null_row(i, 0).unwrap();
        a.delete_row(i).unwrap();
        assert_eq!(a.slot_of(1, 0), Some(idb), "删别行不影响它的 id");
        assert_eq!(a.slots.get(&idb).map(|s| s.text.as_ref()), Some("Q"));
        assert!(!a.slots.contains_key(&idc), "被删行的槽位清掉");

        // **id 永不复用**：删掉的 idc 不会再分给别人，新分配的一律更大。
        a.set_row(1, 1, "R").unwrap();
        let idd = a.slot_of(1, 1).unwrap();
        assert!(idd > idc, "新 id 必须比被删掉的 idc 大：{idd} vs {idc}");
        assert_ne!(idd, idc);
    }

    /// **A10**：`rev` 只在 `mark_version` 时 +1；读操作不动它。
    #[test]
    fn rev_moves_only_on_mark_version() {
        let mut a = build(&["a", "b"], &["a", "b"]);
        let r0 = a.rev();
        let _ = a.count_rows();
        let _ = a.bands();
        assert_eq!(a.rev(), r0, "读不许动版本");
        assert_eq!(a.mark_version(), r0 + 1);
        assert_eq!(a.mark_version(), r0 + 2);
    }
}

#[cfg(test)]
impl Aligner {
    /// 测试用：临时拿可变表（B 组收成不透明表后换掉）。
    fn table_mut_for_test(&mut self) -> &mut AlignGrid {
        &mut self.table
    }
}
