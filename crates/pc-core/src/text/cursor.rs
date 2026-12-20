//! 游标：**自然序数 `seq` ↔ 块坐标**的唯一换算。
//!
//! ## 内部只有一个标尺
//!
//! `seq`：全文连续、0 起、严格递增。排序、比较、范围、进度全用它。
//! 块坐标 `Loc { block, row }` 是"位置"的物理形式；`X%-Y-Z` 与"第几行"都是它的
//! **投影**（给人看、给人输），不参与运算。
//!
//! 这样换算点只剩这一处：
//!
//! ```text
//! seq  ←→  Loc        （本模块）
//! Loc  ←→  X%-Y-Z     （pc_core::address，只用于显示/输入）
//! Loc  ←→  字节偏移    （读取层，块内切行，局部算）
//! ```
//!
//! 换算散在三处（界面、dump、保存各一套）是今天多数 bug 的来源：
//! 一处改口径、另外两处不动，症状是"三个数各自自洽、拼起来不一致"。
//!
//! ## 为什么前缀和是懒的
//!
//! 游标是**逐步补全**的：扫描/读块才填 `per[i]`。没填的块就是"不知道几行"，
//! 必须能表达成 `None`——写成 0 会让 `seq` 整体前移，界面上看起来"文件变短了"。
//!
//! 因此 `prefix` 只在**连续已知的前缀**上有效（`known_prefix()` 之前）。

/// 块坐标。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Loc {
    pub block: u32,
    pub row: u32,
}

/// 游标：每块几行 + 前缀和（懒补全）。
#[derive(Debug, Clone)]
pub struct Cursor {
    /// 脏行表版本号（见 `dirty_rev`）。
    dirty_rev: u64,
    /// 每块的行数；`None` = 还没扫到/读到。
    per: Vec<Option<u32>>,
    /// `prefix[i]` = 前 `i` 块的行数之和。只有 `0..=known_prefix()` 这一段可信。
    prefix: Vec<u64>,
    /// 每块里的脏行：`块号 → {块内行号 → 改成了什么}`。
    ///
    /// 只存**真改过的行**（插入行也记在"锚在哪条原行之后"）。块被驱逐时它**不动**：
    /// 块重新读回来时靠它把改动盖回去——否则驱逐一次，用户的编辑就没了。
    dirty: std::collections::BTreeMap<usize, std::collections::BTreeMap<u32, Dirty>>,
    /// 这一块**末尾是不是"敞着的"**（没有行尾，最后一行延续到下一块）。
    ///
    /// **只存这一个 bit**：`head_shared[b]` 恒等于 `tail_open[b-1]`
    /// （块 b 的首行是否与上一块共享，完全由上一块有没有行尾决定）。
    /// 两个 bit 里有一个是冗余的——存一个、导出另一个，正是这次字段优化的精神。
    ///
    /// 有了它，"这块能不能独立重放"才能judged：敞着的块必须**连同下一块**
    /// 一起处理，否则跨块的那一行会被当成两行（行号错位）。
    tail_open: Vec<Option<bool>>,
}

impl crate::text::align::DirtySource for Cursor {
    fn text_at(&self, addr: crate::text::align::RowAddr) -> Option<Option<String>> {
        Cursor::text_at(self, addr)
    }
    fn inserts_of(&self, block: u32) -> Vec<(u32, Vec<String>)> {
        Cursor::inserts_of(self, block)
    }
    fn insert_at(&self, anchor: (u32, u32), idx: usize) -> Option<String> {
        let d = self.dirty_of(anchor.0 as usize)?.get(&anchor.1)?;
        d.insert_after.get(idx).cloned()
    }
}

impl Cursor {
    pub fn new(blocks: usize) -> Self {
        Self {
            per: vec![None; blocks],
            prefix: vec![0; blocks + 1],
            tail_open: vec![None; blocks],
            dirty: std::collections::BTreeMap::new(),
            dirty_rev: 0,
        }
    }

    pub fn blocks(&self) -> usize {
        self.per.len()
    }

    /// 记下某块的行数（扫描或读块时调；**唯一写入点**）。
    pub fn set(&mut self, block: usize, rows: u32) {
        if block >= self.per.len() {
            return;
        }
        if self.per[block] == Some(rows) {
            return;
        }
        self.per[block] = Some(rows);
        // 前缀和只往后推：`set` 乱序调用时，先把能算的算出来
        let mut i = block;
        while i < self.per.len() {
            match self.per[i] {
                Some(n) => {
                    self.prefix[i + 1] = self.prefix[i] + n as u64;
                    i += 1;
                }
                None => break,
            }
        }
    }

    /// 记下"这一块末尾敞着没有"（扫描/读块时一起给）。
    pub fn set_tail_open(&mut self, block: usize, open: bool) {
        if block < self.tail_open.len() {
            self.tail_open[block] = Some(open);
        }
    }

    pub fn tail_open(&self, block: usize) -> Option<bool> {
        self.tail_open.get(block).copied().flatten()
    }

    /// 这一块的首行是否与上一块共享（`None` = 不知道）。
    ///
    /// 块 0 恒 `false`（文件头一定是行首）。其余就等于上一块的 `tail_open`——
    /// **推导出来，不另存**。
    pub fn head_shared(&self, block: usize) -> Option<bool> {
        if block == 0 {
            return Some(false);
        }
        self.tail_open(block - 1)
    }

    pub fn rows_of(&self, block: usize) -> Option<u32> {
        self.per.get(block).copied().flatten()
    }

    /// 连续已知到第几块（不含）。
    pub fn known_prefix(&self) -> usize {
        let mut i = 0;
        while i < self.per.len() && self.per[i].is_some() {
            i += 1;
        }
        i
    }

    /// 已知部分的行数合计。
    pub fn known_rows(&self) -> u64 {
        self.prefix[self.known_prefix()]
    }

    /// `Loc → seq`。该块之前必须全部已知，否则 `None`（不猜）。
    pub fn seq_of(&self, loc: Loc) -> Option<u64> {
        let b = loc.block as usize;
        if b >= self.per.len() {
            return None;
        }
        self.per[b]?; // 本块也要已知
        if b > self.known_prefix() {
            return None;
        }
        let row = loc.row;
        let rows = self.per[b]?;
        if row >= rows {
            return None; // 行号越界
        }
        Some(self.prefix[b] + row as u64)
    }

    /// `seq → Loc`。落在未知区间就 `None`（不猜）。
    pub fn loc_of(&self, seq: u64) -> Option<Loc> {
        let known = self.known_prefix();
        if known == 0 || seq >= self.prefix[known] {
            return None;
        }
        // 二分：`prefix` 在 `0..=known` 上严格递增
        let mut lo = 0usize;
        let mut hi = known; // 找最大的 b，使 prefix[b] <= seq
        while lo < hi {
            let mid = (lo + hi + 1) / 2;
            if self.prefix[mid] <= seq {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        let block = lo;
        let row = (seq - self.prefix[block]) as u32;
        Some(Loc {
            block: block as u32,
            row,
        })
    }
}

/// 这一行被改成了什么。
///
/// **三个字段各自独立，不是三选一**（2026-11-20 接线时发现）：同一行完全可能
/// "内容改过、后面又插了一行"——先打字再按回车就是这个形状。写成枚举时
/// 后一次 `set_dirty` 会把前一次盖掉：改过的内容还在，插的那行没了
/// （或者反过来），而界面上一切正常，直到保存才发现少一行。
///
/// 判空的口径：三个字段都空 = 这一行没改，记录不该留在表里
/// （留着会让整块走慢路，`clean_blocks` 永远为 0）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dirty {
    /// 整行换掉（`Some` = 换成这个内容）。
    pub text: Option<String>,
    /// 整行删掉（行号仍占位）。
    pub deleted: bool,
    /// 在这一行**之后**插入的若干行（锚前一原行，与顺序一致）。
    ///
    /// **两套行地址**（2026-11-21 搭档定）：插入行在文件里没有位置，所以它靠两个坐标
    /// 定位——`(锚 = 前一条原行的 (块, 行))` + `(序数 = 这一串里的第几条)`。
    ///
    /// 为什么非要两套：连续插入多少行都锚**同一条**原行，光有锚分不出先后；
    /// 光有序数又不知道插在哪儿。序数就是这里的**下标**（`Vec` 的顺序）——
    /// 所以中间插一行会让后面各条的序数顺移，编辑器必须**整段重报**。
    pub insert_after: Vec<String>,
    /// 在**巨行的一段**之后断行插进来的若干行。
    ///
    /// 与 `insert_after` 差在**行尾写在前面还是后面**：
    ///
    /// ```text
    /// 普通行：[本行内容][行尾] + [新行内容][行尾]     ← 行尾是"本行的"
    /// 巨行段：[本段内容] + [行尾][新行内容]           ← 行尾是"新断出来的"
    /// ```
    ///
    /// 为什么不能混：巨行段本身**没有行尾**（段与段之间不是行边界）。按普通行的写法
    /// 去插，"新行"会先与段内容粘在一起、行尾落到它们后面——用户按一下回车，
    /// 得到的是"本段和新内容合成一段、末尾多一个换行"。
    pub break_after: Vec<String>,
}

impl Dirty {
    /// 整行换掉。
    pub fn replace(text: impl Into<String>) -> Self {
        Self {
            text: Some(text.into()),
            ..Self::default()
        }
    }

    /// 整行删掉。
    pub fn delete() -> Self {
        Self {
            deleted: true,
            ..Self::default()
        }
    }

    /// 在这一行之后插入。
    pub fn insert_after(lines: Vec<String>) -> Self {
        Self {
            insert_after: lines,
            ..Self::default()
        }
    }

    /// 什么都没记（这条记录该从表里摘掉）。
    pub fn is_empty(&self) -> bool {
        self.text.is_none()
            && !self.deleted
            && self.insert_after.is_empty()
            && self.break_after.is_empty()
    }
}

/// 行号里表示"**这一块第一条原行之前**"（只有"在文件最开头插行"用得上）。
///
/// 肮脏但必要：游标的脏表是按"锚在哪一条原行**之后**"记的，而文件第一条原行
/// 之前没有这样一条行。真行号从 0 起、且每块的行数远小于 `u32::MAX`，
/// 所以这个值不会与任何真行号冲突。
pub const BEFORE_FIRST: u32 = u32::MAX;

/// 编辑器报上来的一条改动——**意图**，不是整条记录。
///
/// 为什么不直接给 [`Dirty`]：那个结构有三块，一次编辑只动其中一块；
/// 整条覆盖会把另外两块冲掉（见 [`Dirty`] 的注记）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// 这一行换成了新内容。
    Replace(String),
    /// 这一行删了。
    Delete,
    /// 在这一行之后插入若干行。
    InsertAfter(Vec<String>),
    /// 在**巨行的一段**之后断行：新行属于"断出来的那一行"，行尾写在新行前面。
    BreakAfter(Vec<String>),
}

/// 一块被读回来时要怎么拼：**文件内容 + 脏行**。
///
/// 这是"块被驱逐、重读回来"时的唯一正确做法（2026-11-20 搭档描述的机制）：
///
/// ```text
/// 1. 整块 5 MB 一次读完（不要一行一行读盘）；
/// 2. 块内切行 → 得到 [(file_no, text)]；
/// 3. 逐行看**游标**：这一行脏不脏？
///      脏 → 不用文件的内容：Replace 用脏行、Delete 标记删除、Insert 在其后插入；
///      干净 → 直接用文件的内容。
/// ```
///
/// 关键在于**第 3 步的判据只有游标**：不扫全表、不去比对文本。
/// 于是成本是 O(脏行)，与文件大小无关。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeRow {
    /// 原文件行号（0 起）；插入行为 `None`。
    pub file_no: Option<u32>,
    pub text: String,
    /// 被删的行：**内容为空、行号保留**（保存切点要靠它）。
    pub deleted: bool,
}

impl Cursor {
    /// 记一条脏行**整条覆盖**（对账 / 测试用）。
    ///
    /// 产品里编辑走 [`Self::apply_edit`]：那条只动"这次改的那一块"，
    /// 不会把同一行上已有的插入冲掉。整条覆盖只适合"按当前界面重算一遍"
    /// 这种已经知道全貌的场合。
    /// 脏行表的**版本号**：每次改动 +1。
    ///
    /// 用途只有一个：对齐表要判断"我这张表是不是过时了"。改一行就重建整张表太贵，
    /// 比对版本号最便宜。
    pub fn dirty_rev(&self) -> u64 {
        self.dirty_rev
    }

    /// 第一个有脏行的块（作废重建从它起）。
    pub fn first_dirty_block(&self) -> Option<usize> {
        self.dirty.keys().next().copied()
    }

    pub fn set_dirty(&mut self, block: usize, row: u32, what: Dirty) {
        self.dirty_rev += 1;
        if block >= self.per.len() {
            return;
        }
        if what.is_empty() {
            self.clear_row_dirty(block, row);
            return;
        }
        self.dirty.entry(block).or_default().insert(row, what);
    }

    /// 落一条编辑意图（**产品里唯一的写入口**）。
    ///
    /// 三个意图各动自己那个字段：改写不动插入，插入不动改写。
    pub fn apply_edit(&mut self, block: usize, row: u32, edit: Edit) {
        self.dirty_rev += 1;
        if block >= self.per.len() {
            return;
        }
        let m = self.dirty.entry(block).or_default();
        let e = m.entry(row).or_default();
        match edit {
            Edit::Replace(t) => {
                e.text = Some(t);
                e.deleted = false; // 改写过的行不再是"删掉的行"
            }
            Edit::Delete => {
                e.deleted = true;
                e.text = None; // 删了就没有内容：留着会让保存写出旧文本
            }
            // **整段替换**，不是追加（2026-11-21 改）：
            // 编辑器报的是"锚点后面**现在**有哪几行"（一整段），不是一次增量。
            // 追加语义下，往新行里每打一个字就会多出一行（打完"abc"文件里 3 行）。
            //
            // 为什么让编辑器报整段：插入行的文本在**创建之后还会变**（打字、再回车、
            // 删掉其中一行），而游标只认坐标、看不见编辑器。整段重报是最省事且
            // 不会错的做法——顺序、条数、内容一次说清。
            Edit::InsertAfter(lines) => e.insert_after = lines,
            // 断行同理：编辑器报"这一段后面现在插了哪几行"，整段重报。
            Edit::BreakAfter(lines) => e.break_after = lines,
        }
        if e.is_empty() {
            m.remove(&row);
        }
        if m.is_empty() {
            self.dirty.remove(&block);
        }
    }

    /// 这一块有没有脏行（**块级判断 O(1)**：`None`/空 = 干净，整块照抄）。
    /// 按**行地址**取"编辑后的内容"。`Some(None)` 表示"这一行被删了"，
    /// `None` = 脏行表里没有它（还是文件原文）。
    ///
    /// 两种地址各有落点：
    ///
    /// | 地址 | 去哪找 |
    /// | --- | --- |
    /// | `Blocked{block,row}` | `dirty[block][row].text`（整行换掉） |
    /// | `Insert{anchor,k}` | `dirty[锚块][锚行].insert_after[k-1]`（第 k 条插入） |
    ///
    /// **`k` 是 1 起**、与 `RowAddr::Insert` 同一口径；插入串的序数就是 `Vec` 下标。
    pub fn text_at(
        &self,
        addr: crate::text::align::RowAddr,
    ) -> Option<Option<String>> {
        use crate::text::align::{Anchor, RowAddr};
        match addr {
            RowAddr::Blocked { block, row } => {
                let d = self.dirty_of(block as usize)?.get(&row)?;
                if d.deleted {
                    // 明确删除：这一格**没有文本**。
                    Some(None)
                } else {
                    // **没有改动文本 = 不是脏行**（2026-12-10）：以前这里写成
                    // `d.text.clone().map(Some)`，于是"有记录但 text 为 None"会返回
                    // `Some(None)`，被 `pick` 当成"被删了" → **整行取到空文本**。
                    // 症状：分块页改行/跳转后，两侧 Line 都是空串（`s133`/`s122` 红）。
                    match &d.text {
                        Some(t) => Some(Some(t.clone())),
                        None => None,
                    }
                }
            }
            RowAddr::Insert { anchor, k } => {
                let (block, row) = match anchor {
                    Anchor::Blocked { block, row } => (block, row),
                    // `Whole(n)`：整篇 = 第一块，`n` 1 起 → 块内行 `n-1`。
                    Anchor::Blocked { block, row } => (block, row),
                    // 插在文件最开头：`BEFORE_FIRST` 哨兵（只有块 0 认）。
                    Anchor::Start => (0, BEFORE_FIRST),
                };
                let d = self.dirty_of(block as usize)?.get(&row)?;
                d.insert_after.get(k.checked_sub(1)? as usize).cloned().map(Some)
            }
        }
    }

    /// 这一块的**插入行**：`(锚 = 块内行号 0 起, 依次插入的文本)`。
    ///
    /// 供**对齐模块**组装用（它要在地图上给这些行留位置）。游标是**按栏**的，
    /// 所以不带 `side`。
    pub fn inserts_of(&self, block: u32) -> Vec<(u32, Vec<String>)> {
        let Some(m) = self.dirty_of(block as usize) else {
            return Vec::new();
        };
        m.iter()
            .filter(|(_, d)| !d.insert_after.is_empty())
            .map(|(row, d)| (*row, d.insert_after.clone()))
            .collect()
    }

    pub fn dirty_of(&self, block: usize) -> Option<&std::collections::BTreeMap<u32, Dirty>> {
        match self.dirty.get(&block) {
            Some(m) if !m.is_empty() => Some(m),
            _ => None,
        }
    }

    pub fn clear_dirty(&mut self, block: usize) {
        self.dirty_rev += 1;
        self.dirty.remove(&block);
    }

    /// 清掉**一行**的脏标记（撤销回到原样时用）。
    ///
    /// 块空了就把这块从表里摘掉——`dirty_of` 用"有没有非空表"判块级干净，
    /// 留一个空表不算错但会多一次 hash 查找，也让 dump 的块数虚高。
    pub fn clear_row_dirty(&mut self, block: usize, row: u32) {
        let Some(m) = self.dirty.get_mut(&block) else {
            return;
        };
        m.remove(&row);
        if m.is_empty() {
            self.dirty.remove(&block);
        }
    }

    /// 这一行记了什么（`None` = 干净）。
    pub fn row_dirty(&self, block: usize, row: u32) -> Option<&Dirty> {
        self.dirty_of(block)?.get(&row)
    }

    /// 遍历脏块：`(块号, 块内行 → 改成了什么)`。按块号升序（保存按这个顺序走）。
    ///
    /// 给保存用：它要的是**游标的全貌**（包括那些已经被驱逐、不在窗口里的块）——
    /// 那些块的改动只有这里记着。不走 `dirty_of` 逐个问，是因为不知道有哪些块。
    pub fn dirty_blocks_iter(
        &self,
    ) -> impl Iterator<Item = (usize, &std::collections::BTreeMap<u32, Dirty>)> {
        self.dirty.iter().map(|(b, m)| (*b, m))
    }

    /// 每块的"末尾敞着"（保存按块重放要它决定单元往哪头扩）。
    ///
    /// 拷贝一份给平台层：那边不该知道游标长什么样，只该知道"第 b 块末行有没有延续"。
    pub fn tail_open_all(&self) -> Vec<Option<bool>> {
        self.tail_open.clone()
    }

    /// 脏行占的**内存字节数**（脏行临时区的上限就按它算）。
    ///
    /// 口径是"**真实占用**"，不是"文本长度"：
    ///
    /// - 每条脏行另有固定开销（`Dirty` 本身 ≈ 56 B + `BTreeMap` 节点 ≈ 16 B
    ///   + `String` 堆分配头 ≈ 16 B），这里按 `ROW_OVERHEAD = 96` 计入；
    /// - 插入行每条也各占一份（它也是一条 `String`）。
    ///
    /// 为什么必须算这份开销：把整篇"替换成空行"时文本是 0 字节，
    /// 但 100 万条空记录能吃掉 80 MB —— 只数 `len()` 的预算会一直显示 0。
    ///
    /// 为什么用 `len()` 而不是 `capacity()`：`capacity` 会在扩容时翻倍
    /// （一次 8 MB 的粘贴可能占 16 MB），但它是**瞬时**的，且随下一次 `shrink`
    /// 或丢弃消失；按 `len()` 记账 + 96 B/行的余量，判据可复现、用户看得懂。
    pub fn dirty_bytes(&self) -> usize {
        const ROW_OVERHEAD: usize = 96;
        let mut n = 0usize;
        for m in self.dirty.values() {
            for d in m.values() {
                n += ROW_OVERHEAD;
                if let Some(t) = &d.text {
                    n += t.len();
                }
                for l in &d.insert_after {
                    n += ROW_OVERHEAD + l.len();
                }
                for l in &d.break_after {
                    n += ROW_OVERHEAD + l.len();
                }
            }
        }
        n
    }

    /// 有脏行的块数（dump / 判据用，不是 O(1) 的热路径）。
    pub fn dirty_blocks(&self) -> usize {
        self.dirty.len()
    }

    /// 脏行总条数（**不含**插入行里的那些行——插入是一条记录）。
    pub fn dirty_rows(&self) -> usize {
        self.dirty.values().map(|m| m.len()).sum()
    }

    /// 拖到某块时**先问这一句**：游标里完全没有记录 → 直接拿文件内容，不必合并。
    ///
    /// 这是搭档 2026-11-20 定的口径：只有"游标里一个字都没有"的块才走纯文件路径；
    /// 只要记过（读过行数、或有过编辑）就按 [`Self::merge_block`] 拼。
    /// 合并本身也是 O(脏行)，但少一次整块的 Vec 复制。
    pub fn needs_merge(&self, block: usize) -> bool {
        self.dirty_of(block).is_some()
    }

    /// 把"文件里的这一块"和"游标里的脏行"拼成要显示的行。
    ///
    /// `file_rows`：块内从文件切出来的行（`(块内原行号, 文本)`，已含块首毛刺的修正）。
    /// 返回的行里，`deleted` 的那些**不显示**、但占着行号。
    pub fn merge_block(&self, block: usize, file_rows: &[(u32, String)]) -> Vec<MergeRow> {
        let dirty = self.dirty_of(block);
        let mut out: Vec<MergeRow> = Vec::with_capacity(file_rows.len());
        // "在文件最开头插入"的行没有前一条原行可锚，走 `BEFORE_FIRST` 这个哨兵，
        // 只有块 0 认它（别的块前面一定有行）。
        if block == 0 {
            if let Some(d) = dirty.and_then(|m| m.get(&BEFORE_FIRST)) {
                for l in &d.insert_after {
                    out.push(MergeRow {
                        file_no: None,
                        text: l.clone(),
                        deleted: false,
                    });
                }
            }
        }
        for (no, text) in file_rows {
            let d = dirty.and_then(|m| m.get(no));
            // 先定这一行本身：删了 → 空内容 + 删除标记；改过 → 用改后的；否则用文件。
            let (body, deleted) = match d {
                Some(d) if d.deleted => (String::new(), true),
                Some(d) => match &d.text {
                    Some(t) => (t.clone(), false),
                    None => (text.clone(), false),
                },
                None => (text.clone(), false),
            };
            out.push(MergeRow {
                file_no: Some(*no),
                text: body,
                deleted,
            });
            // 再补它后面的插入行（与"改过/删了"互不影响）
            if let Some(d) = d {
                for l in &d.insert_after {
                    out.push(MergeRow {
                        file_no: None,
                        text: l.clone(),
                        deleted: false,
                    });
                }
            }
        }
        out
    }
}

#[cfg(test)]

mod tests {
    use super::*;

    fn cursor(sizes: &[u32]) -> Cursor {
        let mut c = Cursor::new(sizes.len());
        for (i, n) in sizes.iter().enumerate() {
            c.set(i, *n);
        }
        c
    }

    /// **块被驱逐后再读回来：改动必须盖回去**（搭档描述的机制）。
    ///
    /// 只给游标 + 文件里的这一块，就该拼出"用户看到的那些行"：
    /// 改的替换、插的插在锚点后、删的标记删除（不显示但占行号）。
    #[test]
    fn merge_reapplies_dirty_over_reread_block() {
        let mut c = Cursor::new(4);
        c.set(0, 3);
        // 第 1 行改、第 2 行删、第 0 行后面插一行
        c.set_dirty(0, 1, Dirty::replace("EDITED"));
        c.set_dirty(0, 2, Dirty::delete());
        c.set_dirty(0, 0, Dirty::insert_after(vec!["NEW".into()]));

        // 从文件重读这一块（3 行）
        let file = vec![
            (0u32, "a".to_string()),
            (1, "b".to_string()),
            (2, "c".to_string()),
        ];
        let merged = c.merge_block(0, &file);
        assert_eq!(
            merged,
            vec![
                MergeRow { file_no: Some(0), text: "a".into(), deleted: false },
                MergeRow { file_no: None, text: "NEW".into(), deleted: false },
                MergeRow { file_no: Some(1), text: "EDITED".into(), deleted: false },
                MergeRow { file_no: Some(2), text: String::new(), deleted: true },
            ]
        );
    }

    /// **搭档描述的那个场景，端到端跑一遍**：
    ///
    /// 1 GB 文件 → 第 1 块改 1 行 → 拖到 50%（第 500 块）改 1 行 → 拖回第 1 块。
    ///
    /// 第 1 块的内容早被驱逐（窗口只留几块），重读回来时靠游标把改动盖回去。
    /// 按地址取内容：改过的行给改后的、删掉的给 `Some(None)`、没动过给 `None`。
    #[test]
    fn text_at_resolves_edited_and_deleted_rows() {
        use crate::text::align::{Anchor, RowAddr};
        let mut c = Cursor::new(4);
        c.set(0, 5);
        c.set_dirty(0, 1, Dirty::replace("改过"));
        c.set_dirty(0, 2, Dirty::delete());
        assert_eq!(
            c.text_at(RowAddr::Blocked { block: 0, row: 1 }),
            Some(Some("改过".into()))
        );
        assert_eq!(
            c.text_at(RowAddr::Blocked { block: 0, row: 2 }),
            Some(None),
            "删掉的行：有记录、但内容没了"
        );
        assert_eq!(
            c.text_at(RowAddr::Blocked { block: 0, row: 3 }),
            None,
            "没动过的行：脏行表里没有它"
        );
    }

    /// 插入行按 `(锚, 第 k 条)` 取——与 `RowAddr::Insert` 同一口径（`k` 1 起）。
    #[test]
    fn text_at_resolves_insert_rows_by_anchor_and_k() {
        use crate::text::align::{Anchor, RowAddr};
        let mut c = Cursor::new(4);
        c.set(0, 5);
        c.set_dirty(
            0,
            1,
            Dirty {
                text: None,
                deleted: false,
                insert_after: vec!["插1".into(), "插2".into()],
                break_after: Vec::new(),
            },
        );
        let at = |k| RowAddr::Insert {
            anchor: Anchor::Blocked { block: 0, row: 1 },
            k,
        };
        assert_eq!(c.text_at(at(1)), Some(Some("插1".into())));
        assert_eq!(c.text_at(at(2)), Some(Some("插2".into())));
        assert_eq!(c.text_at(at(3)), None, "没有第 3 条");
        assert_eq!(c.text_at(at(0)), None, "k 是 1 起");
    }

    /// 这条用例只验**数据层**：给定"从文件重读的块"，合并结果必须含用户的改动。
    #[test]
    fn edit_survives_eviction_and_return() {
        let blocks = 2000usize; // 10 GB / 5 MB
        let mut c = Cursor::new(blocks);
        // 块 0：3 行；块 500：3 行
        c.set(0, 3);
        c.set(500, 3);

        // ① 在第 1 块改第 2 行
        c.set_dirty(0, 1, Dirty::replace("user-edit@block0"));
        // ② 拖到 50%，改第 1 行
        c.set_dirty(500, 0, Dirty::replace("user-edit@block500"));

        // ③ 拖回第 1 块：块内容被驱逐后重新从文件读
        let refetched: Vec<(u32, String)> = (0..3).map(|i| (i, format!("file-{i}"))).collect();
        assert!(c.needs_merge(0), "有改动就必须合并，不能直接拿文件内容");
        let merged = c.merge_block(0, &refetched);
        assert_eq!(merged[0].text, "file-0", "没改的行仍用文件内容");
        assert_eq!(merged[1].text, "user-edit@block0", "改过的那行必须盖回来");
        assert_eq!(merged[2].text, "file-2");

        // ④ 另一块的改动互不干扰
        let refetched500: Vec<(u32, String)> = (0..3).map(|i| (i, format!("f{i}"))).collect();
        let m500 = c.merge_block(500, &refetched500);
        assert_eq!(m500[0].text, "user-edit@block500");
        assert_eq!(m500[1].text, "f1");

        // ⑤ 一个没记录过的块：**不合并**（搭档口径）
        assert!(!c.needs_merge(777), "游标里没记录的块直接走文件");
    }

    /// 干净块：**原样返回**（一个脏行都不用查外层）。
    #[test]
    fn clean_block_needs_no_dirty_lookup() {
        let c = Cursor::new(2);
        let file = vec![(0u32, "x".to_string()), (1, "y".to_string())];
        let merged = c.merge_block(0, &file);
        assert_eq!(merged.len(), 2);
        assert!(merged.iter().all(|r| !r.deleted && r.file_no.is_some()));
        assert_eq!(merged[1].text, "y");
        assert!(c.dirty_of(0).is_none());
    }

    /// 块级判断 O(1)：读回来的块先问一句"脏吗"，干净就整块照抄、不逐行比。
    #[test]
    fn dirty_is_per_block_and_cheap() {
        let mut c = Cursor::new(3);
        c.set_dirty(2, 5, Dirty::replace("z"));
        assert!(c.dirty_of(0).is_none());
        assert!(c.dirty_of(1).is_none());
        assert!(c.dirty_of(2).is_some());
    }

    /// **`head_shared` 由上一块的 `tail_open` 推导**：不另存一份。
    #[test]
    fn head_shared_is_derived_not_stored() {
        let mut c = Cursor::new(3);
        c.set(0, 2);
        c.set_tail_open(0, true); // 块 0 末尾没行尾 → 块 1 的首行是延续
        c.set_tail_open(1, false);
        assert_eq!(c.head_shared(0), Some(false), "文件头永远是行首");
        assert_eq!(c.head_shared(1), Some(true), "上一块敞着 → 本块首行共享");
        assert_eq!(c.head_shared(2), Some(false));
    }

    /// 不知道就是不知道（别把 `None` 当 `false`）。
    #[test]
    fn tail_open_unknown_is_none() {
        let c = Cursor::new(2);
        assert_eq!(c.tail_open(0), None);
        assert_eq!(c.head_shared(1), None, "上一块没读过 → 不知道，不是 false");
    }

    /// `seq ↔ Loc` 必须互逆。
    #[test]
    fn seq_and_loc_round_trip() {
        let c = cursor(&[3, 4, 2]);
        for (seq, want) in [
            (0u64, Loc { block: 0, row: 0 }),
            (2, Loc { block: 0, row: 2 }),
            (3, Loc { block: 1, row: 0 }),
            (6, Loc { block: 1, row: 3 }),
            (7, Loc { block: 2, row: 0 }),
        ] {
            assert_eq!(c.loc_of(seq), Some(want), "seq {seq}");
            assert_eq!(c.seq_of(want), Some(seq), "loc {want:?}");
        }
        assert_eq!(c.loc_of(9), None, "越界要给 None");
    }

    /// 未知块之后一律 `None`（**不猜**：猜出来的 seq 会让界面显示错位置）。
    #[test]
    fn unknown_blocks_yield_none() {
        let mut c = Cursor::new(3);
        c.set(0, 5);
        c.set(2, 7); // 块 1 未知
        assert_eq!(c.known_prefix(), 1);
        assert_eq!(c.known_rows(), 5);
        assert_eq!(c.seq_of(Loc { block: 2, row: 0 }), None);
        assert_eq!(c.loc_of(5), None);
        assert_eq!(c.loc_of(4), Some(Loc { block: 0, row: 4 }));
    }

    /// 补上缺的那块，前缀和自动接上。
    #[test]
    fn filling_a_gap_unlocks_later_blocks() {
        let mut c = Cursor::new(3);
        c.set(0, 5);
        c.set(2, 7);
        c.set(1, 3);
        assert_eq!(c.known_prefix(), 3);
        assert_eq!(c.known_rows(), 15);
        assert_eq!(c.seq_of(Loc { block: 2, row: 0 }), Some(8));
        assert_eq!(c.loc_of(8), Some(Loc { block: 2, row: 0 }));
    }

    /// `set` 幂等：同一块写两次同样的值，不要改动前缀和。
    #[test]
    fn set_same_value_is_idempotent() {
        let mut c = Cursor::new(2);
        c.set(0, 3);
        c.set(1, 4);
        let before = (c.known_rows(), c.known_prefix());
        c.set(1, 4);
        assert_eq!((c.known_rows(), c.known_prefix()), before);
    }

    /// **撤销回到原样**：这一行的脏标记要能摘掉，块空了整块都不算脏。
    ///
    /// 摘不掉会怎样：保存时按游标重放，那一行会被"重新编码一遍"——
    /// 用户按了撤销，文件字节却还是变了（哪怕内容一样，GBK/混用行尾都可能变）。
    #[test]
    fn clearing_one_row_makes_the_block_clean_again() {
        let mut c = Cursor::new(2);
        c.set(0, 3);
        c.set_dirty(0, 1, Dirty::replace("x"));
        assert_eq!(c.dirty_blocks(), 1);
        assert_eq!(c.dirty_rows(), 1);
        assert!(c.row_dirty(0, 1).is_some_and(|d| d.text.as_deref() == Some("x")));

        c.clear_row_dirty(0, 1);
        assert!(c.row_dirty(0, 1).is_none());
        assert_eq!(c.dirty_blocks(), 0, "空表要从块表里摘掉");
        assert!(!c.needs_merge(0), "整块回到干净");
        assert_eq!(c.dirty_rows(), 0);
    }

    /// 同一块两行脏：只清一行，另一行还在（别顺手把整块清了）。
    #[test]
    fn clearing_one_row_keeps_the_others() {
        let mut c = Cursor::new(2);
        c.set(0, 3);
        c.set_dirty(0, 0, Dirty::replace("a"));
        c.set_dirty(0, 2, Dirty::delete());
        c.clear_row_dirty(0, 0);
        assert_eq!(c.dirty_rows(), 1);
        assert!(c.row_dirty(0, 2).is_some_and(|d| d.deleted));
    }

    /// **同一行"改过 + 后面插了一行"两件事都要在**（枚举表达不了，2026-11-20 改）。
    ///
    /// 场景极普通：在第 3 行打字，然后按回车。先报 `Replace`，再报 `InsertAfter`。
    /// 写成"一条记录三选一"时后一条会把前一条冲掉，保存后不是少了改的内容、
    /// 就是少了插的那行——而界面上两样都在，看不出问题。
    #[test]
    fn replace_and_insert_on_one_row_both_survive() {
        let mut c = Cursor::new(2);
        c.set(0, 3);
        c.apply_edit(0, 1, Edit::Replace("改过的第 1 行".into()));
        c.apply_edit(0, 1, Edit::InsertAfter(vec!["新插的一行".into()]));

        let d = c.row_dirty(0, 1).expect("这一行必须有记录");
        assert_eq!(d.text.as_deref(), Some("改过的第 1 行"), "改写没被插入冲掉");
        assert_eq!(
            d.insert_after,
            vec!["新插的一行".to_string()],
            "插入没被改写冲掉"
        );

        // 合并出来的行顺序：改后的行 → 插的行
        let file = vec![
            (0u32, "a".to_string()),
            (1, "b".to_string()),
            (2, "c".to_string()),
        ];
        let m = c.merge_block(0, &file);
        assert_eq!(m.len(), 4);
        assert_eq!(m[1].text, "改过的第 1 行");
        assert_eq!(m[2].text, "新插的一行");
        assert_eq!(m[2].file_no, None, "插入行不属于原文件");
    }

    /// **在文件最开头插入**：没有前一条原行可锚，走 `BEFORE_FIRST` 哨兵。
    ///
    /// 少了它，用户在第一行按回车插一行，保存后那一行就没了（而界面上在）。
    /// 脏行计账：**文本 + 每行固定开销**（只数 len 的话"全替换成空行"会显示 0）。
    #[test]
    fn dirty_bytes_counts_the_per_row_overhead() {
        let mut c = Cursor::new(2);
        c.set(0, 4);
        assert_eq!(c.dirty_bytes(), 0, "没脏行就是 0");
        c.apply_edit(0, 0, Edit::Replace("abcd".into()));
        let one = c.dirty_bytes();
        assert!(one >= 96 + 4, "一行 = 96 B 开销 + 4 B 文本，实测 {one}");
        c.apply_edit(0, 1, Edit::Replace(String::new()));
        assert!(
            c.dirty_bytes() >= 2 * 96,
            "空行也要算开销（100 万条空记录能吃掉 80 MB）"
        );
        c.apply_edit(0, 1, Edit::InsertAfter(vec!["x".into(), "yy".into()]));
        let three = c.dirty_bytes();
        assert!(three > one + 2 * 96, "插入的每条也各占一份：{three}");
        c.clear_row_dirty(0, 0);
        c.clear_row_dirty(0, 1);
        assert_eq!(c.dirty_bytes(), 0, "清干净就归零");
    }

    #[test]
    fn insert_before_the_first_line_uses_the_sentinel() {
        let mut c = Cursor::new(2);
        c.set(0, 2);
        c.apply_edit(0, BEFORE_FIRST, Edit::InsertAfter(vec!["最前面一行".into()]));
        let file = vec![(0u32, "a".to_string()), (1, "b".to_string())];
        let m = c.merge_block(0, &file);
        assert_eq!(m.len(), 3);
        assert_eq!(m[0].text, "最前面一行");
        assert_eq!(m[1].text, "a");
        // 别的块不认这个哨兵（它前面一定有行）
        c.set(1, 2);
        let m1 = c.merge_block(1, &file);
        assert_eq!(m1.len(), 2);
    }

    /// 只插入：那一行本身仍是文件内容（别顺手把它也当脏的）。
    #[test]
    fn insert_alone_keeps_the_row_itself_unchanged() {
        let mut c = Cursor::new(1);
        c.set(0, 2);
        c.apply_edit(0, 0, Edit::InsertAfter(vec!["x".into()]));
        let file = vec![(0u32, "a".to_string()), (1, "b".to_string())];
        let m = c.merge_block(0, &file);
        assert_eq!(m[0].text, "a");
        assert_eq!(m[1].text, "x");
        assert_eq!(m[2].text, "b");
    }

    /// 删掉的行又被写内容：那是"改过"，不是"删了"（否则内容会被吞）。
    #[test]
    fn deleting_then_typing_turns_the_row_into_a_replacement() {
        let mut c = Cursor::new(1);
        c.set(0, 2);
        c.apply_edit(0, 0, Edit::Delete);
        c.apply_edit(0, 0, Edit::Replace("又写回来了".into()));
        let d = c.row_dirty(0, 0).expect("有记录");
        assert!(!d.deleted);
        assert_eq!(d.text.as_deref(), Some("又写回来了"));
    }

    /// 空游标：什么都不给（除"没有"以外）。
    #[test]
    fn empty_cursor_answers_nothing() {
        let c = Cursor::new(0);
        assert_eq!(c.known_prefix(), 0);
        assert_eq!(c.known_rows(), 0);
        assert_eq!(c.loc_of(0), None);
        assert_eq!(c.seq_of(Loc { block: 0, row: 0 }), None);
    }
}
