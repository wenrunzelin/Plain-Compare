//! 主窗口：一窗成品（≤300 行）+ 显示数据（2026-12-15，E0/E1）。
//!
//! 只经 `Aligner` 的公开口取数（`count_rows` / `get_view` / `rev`）；
//! 不碰 `WholeAlign` / `Lines` / `AlignGrid`，不持全文。
//! 显示几何（折行/行高/像素命中）与 GPUI 绘制在接入渲染层时补；这里放**显示判定**。

use pc_core::text::align::Aligner;
use pc_core::text::contract::{CellOut, Kind, ViewPair, ViewSlice};

use super::TextFilter;

/// 一窗最多取多少行（保底 300 行；`want` 只许更小）。
pub const MAX_WANT: usize = 300;
/// 定位/恢复光标时上下留的上下文行数（导航点击、查找定位、光标出新窗都按这个留）。
pub const CONTEXT_ROWS: usize = 3;
/// 「上下文」过滤器在每段差异上下各保留多少行（与 `TextFilter::Context` 文档同口径）。
pub const FILTER_CONTEXT: usize = 5;

/// 一窗数据（主窗口的"内容半"）。
///
/// 一窗分两层（2026-12-15 搭档纠正）：**窗口** = 已取进来的 `want` 行（`base..base+len`），
/// **镜头** = 其中当前可见的那 `view_rows` 行（从 `top` 起）。窗口给滚动留缓冲；
/// 目标行在窗口内但不在镜头里时只滚镜头（不重取窗口），在镜头里就什么都不动。
#[derive(Debug)]
pub struct ViewWindow {
    /// 窗口起点（**显示行**下标；`filter == All` 时与对齐行下标相同）。
    start: usize,
    want: usize,
    slice: ViewSlice,
    /// 本窗每一行对应的**对齐行下标**（`slice.rows[i]` ↔ `ids[i]`；升序）。
    /// 过滤后窗口里不再是对齐表的连续下标，所以每一行都要带自己的身份。
    ids: Vec<usize>,
    /// 当前过滤器（全部 / 差异 / 相同 / 上下文）。
    filter: TextFilter,
    /// 非 `All` 时的**显示行 → 对齐行**投影；`All` 为 `None`（恒等）。
    visible: Option<Vec<usize>>,
    /// 显示行总数（过滤后）；`All` 时等于对齐表总行数。
    visible_total: usize,
    /// 投影需重算（换表 / 作废后置位；只扫一次整表）。
    proj_dirty: bool,
    /// 对齐表当前总行数（最近一次取数时记下；用来钳 `start`/做兜底落点）。
    total: usize,
    rev_seen: u64,
    fetched: bool,
    /// 镜头首行（**显示行**下标，落在这一窗内）。
    top: usize,
    /// 镜头一次能显示多少行（渲染层告知；默认 `MAX_WANT` = 整窗都在镜头里）。
    view_rows: usize,
}

impl Default for ViewWindow {
    fn default() -> Self {
        Self::new()
    }
}

impl ViewWindow {
    pub fn new() -> Self {
        Self {
            start: 0,
            want: MAX_WANT,
            slice: ViewSlice::default(),
            ids: Vec::new(),
            filter: TextFilter::All,
            visible: None,
            visible_total: 0,
            proj_dirty: false,
            total: 0,
            rev_seen: 0,
            fetched: false,
            top: 0,
            view_rows: MAX_WANT,
        }
    }

    // ------------------------------------------------------------ 只读查询

    pub fn visible(&self) -> (usize, usize) {
        (self.start, self.want)
    }

    pub fn base(&self) -> usize {
        self.slice.base
    }

    /// 镜头首行（全局对齐行下标，落在这一窗内）。
    pub fn view_top(&self) -> usize {
        self.top
    }

    /// 镜头一次能显示多少行。
    pub fn viewport_rows(&self) -> usize {
        self.view_rows
    }

    /// 显示行总数（过滤后的可见行数；`All` 时等于对齐表总行数）。
    pub fn display_total(&self) -> usize {
        self.visible_total
    }

    /// 本窗第 `i` 行对应的**对齐行下标**。
    pub fn row_id(&self, i: usize) -> Option<usize> {
        self.ids.get(i).copied()
    }

    /// 本窗各行的对齐行下标（升序）。
    pub fn row_ids(&self) -> &[usize] {
        &self.ids
    }

    fn slot_of(&self, row: usize) -> Option<usize> {
        self.ids.binary_search(&row).ok()
    }

    /// 对齐行 `row` 当前是否被过滤器保留（不要求在窗内）。
    pub fn is_visible_row(&self, row: usize) -> bool {
        match &self.visible {
            None => row < self.total,
            Some(v) => v.binary_search(&row).is_ok(),
        }
    }

    /// 对齐行 `row` 是否在**已取的这一窗**里。
    pub fn in_window(&self, row: usize) -> bool {
        self.slot_of(row).is_some()
    }

    /// 对齐行 `row` 是否在**镜头**里（可见；必然也在窗里）。
    pub fn in_camera(&self, row: usize) -> bool {
        let Some(slot) = self.slot_of(row) else {
            return false;
        };
        let disp = self.slice.base + slot;
        disp >= self.top && disp < self.top.saturating_add(self.view_rows)
    }

    fn clamp_top(&mut self) {
        let base = self.slice.base;
        let len = self.slice.rows.len();
        if len == 0 || self.visible_total == 0 {
            self.top = base;
            return;
        }
        self.top = self.top.clamp(base, base + len - 1);
    }

    /// 最近一次取数时看到的对齐表总行数。
    pub fn total(&self) -> usize {
        self.total
    }

    pub fn rows(&self) -> &[ViewPair] {
        &self.slice.rows
    }

    pub fn is_fetched(&self) -> bool {
        self.fetched
    }

    pub fn rev_seen(&self) -> u64 {
        self.rev_seen
    }

    /// 对齐行 `row` 是否在当前这一窗里；在就给出那一行。
    pub fn row(&self, row: usize) -> Option<&ViewPair> {
        let slot = self.slot_of(row)?;
        self.slice.rows.get(slot)
    }

    /// 取一格（缺行 = `None`）。
    pub fn cell(&self, row: usize, side: usize) -> Option<&CellOut> {
        let p = self.row(row)?;
        if side == 0 {
            p.a.as_ref()
        } else {
            p.b.as_ref()
        }
    }

    pub fn kind(&self, row: usize) -> Option<Kind> {
        self.row(row).map(|p| p.kind)
    }

    // ------------------------------------------------------------ 可见行导航（过滤器下跳过被隐藏的行）

    /// 对齐行 `row` 之后（显示顺序）的下一个可见对齐行。
    pub fn next_visible_row(&self, row: usize) -> Option<usize> {
        match &self.visible {
            None => (row + 1 < self.total).then_some(row + 1),
            Some(v) => {
                let i = v.partition_point(|&x| x <= row);
                v.get(i).copied()
            }
        }
    }

    /// 对齐行 `row` 之前（显示顺序）的上一个可见对齐行。
    pub fn prev_visible_row(&self, row: usize) -> Option<usize> {
        match &self.visible {
            None => (row > 0 && row - 1 < self.total).then_some(row - 1),
            Some(v) => {
                let i = v.partition_point(|&x| x < row);
                i.checked_sub(1).and_then(|j| v.get(j).copied())
            }
        }
    }

    pub fn first_visible_row(&self) -> Option<usize> {
        match &self.visible {
            None => (self.total > 0).then_some(0),
            Some(v) => v.first().copied(),
        }
    }

    pub fn last_visible_row(&self) -> Option<usize> {
        match &self.visible {
            None => self.total.checked_sub(1),
            Some(v) => v.last().copied(),
        }
    }

    /// 与 `row` 显示距离最近的可见对齐行（本身可见就是它；空视图返回 `row`）。
    pub fn nearest_visible_row(&self, row: usize) -> usize {
        match &self.visible {
            None => row.min(self.total.saturating_sub(1)),
            Some(v) => {
                if v.is_empty() {
                    return row;
                }
                match v.binary_search(&row) {
                    Ok(i) => v[i],
                    Err(i) => {
                        if i >= v.len() {
                            v[v.len() - 1]
                        } else if i == 0 {
                            v[0]
                        } else {
                            // 取显示距离更近的那一侧（并列偏前）。
                            let before = v[i - 1];
                            let after = v[i];
                            if row - before <= after - row {
                                before
                            } else {
                                after
                            }
                        }
                    }
                }
            }
        }
    }

    /// 对齐行 `row` 在**显示坐标**里的下标；被隐藏则取最近的可见行。
    fn display_of(&self, row: usize) -> usize {
        match &self.visible {
            None => row.min(self.visible_total.saturating_sub(1)),
            Some(v) => {
                if v.is_empty() {
                    return 0;
                }
                match v.binary_search(&row) {
                    Ok(i) => i,
                    Err(i) => i.min(v.len() - 1),
                }
            }
        }
    }

    fn aligned_at_display(&self, d: usize) -> Option<usize> {
        match &self.visible {
            None => (d < self.visible_total).then_some(d),
            Some(v) => v.get(d).copied(),
        }
    }

    // ------------------------------------------------------------ 取数 / 滚动

    /// 刷新：`rev` 没变什么都不做（`false`）；变了重取（`true`）。
    pub fn refresh(&mut self, a: &Aligner) -> bool {
        let rev = a.rev();
        if self.fetched && rev == self.rev_seen && !self.proj_dirty {
            return false;
        }
        self.fetch(a);
        true
    }

    /// 作废（下次 `refresh` 一定重取；过滤投影也重算）。
    ///
    /// 外部重载 / 换表后新 `Aligner` 的 `rev` 可能从 1 重起，光比 `rev` 认不出“换了一份表”；
    /// 壳在 `session.reload` / `open` 之后调 `ViewManager::invalidate()` 再刷新。
    pub fn invalidate(&mut self) {
        self.fetched = false;
        self.proj_dirty = true;
    }

    /// 只记过滤器档位（无对齐表时用）：下次刷新重算投影并重取。
    pub fn set_filter_only(&mut self, filter: TextFilter) {
        if self.filter != filter {
            self.filter = filter;
            self.proj_dirty = true;
            self.fetched = false;
        }
    }

    /// 换过滤器重算投影并重取（锚点对齐由 `ViewManager::set_filter` 接）。
    pub fn apply_filter(&mut self, a: &Aligner, filter: TextFilter) {
        if self.filter == filter {
            return;
        }
        let anchor = self
            .ids
            .first()
            .copied()
            .or_else(|| self.aligned_at_display(self.start))
            .unwrap_or(0);
        self.filter = filter;
        self.refresh_projection(a, true);
        // 投影换了下标体系：把窗口起点放到原锚在新投影里的位置附近。
        self.start = self.display_of(anchor);
        self.fetch(a);
    }

    /// 滚动到显示行 `start`（钳到 `[0, 末显示行]`；空表 0），重取一窗；镜头对齐新窗首行。
    pub fn scroll_to(&mut self, a: &Aligner, start: usize) {
        if self.proj_dirty {
            self.refresh_projection(a, false);
        }
        self.start = clamp_start(self.visible_total, start);
        self.fetch(a);
        self.top = self.base();
        self.clamp_top();
    }

    /// 相对滚动（滚轮/翻页）：负数是往上。按**显示行**步进。
    pub fn scroll_by(&mut self, a: &Aligner, delta: isize) {
        let next = (self.top as isize + delta).max(0) as usize;
        self.scroll_to(a, next);
    }

    /// 改 `want`（视口行数 + buffer；钳到 `1..=MAX_WANT`），重取一窗。
    pub fn set_want(&mut self, a: &Aligner, want: usize) {
        self.want = want.clamp(1, MAX_WANT);
        self.fetch(a);
    }

    /// 渲染层告知**镜头一次能显示多少行**（视口高 / 行高）；只钳镜头位置，不重取。
    pub fn set_viewport_rows(&mut self, rows: usize) {
        self.view_rows = rows.clamp(1, MAX_WANT);
        self.clamp_top();
    }

    /// **换窗定位**：把对齐行 `row` 带进窗——窗起点 = 目标前 [`CONTEXT_ROWS`] 行（顶/底就停），
    /// 镜头对齐到新窗首行。返回实际显示的那一行（被过滤器隐藏时取最近的可见行）。
    pub fn reveal(&mut self, a: &Aligner, row: usize) -> usize {
        if self.proj_dirty {
            self.refresh_projection(a, false);
        }
        let d = self.display_of(row);
        let shown = self.aligned_at_display(d).unwrap_or(row);
        let start = d.saturating_sub(CONTEXT_ROWS);
        self.scroll_to(a, start);
        shown
    }

    /// **只滚镜头**（不换窗、不重取）：对齐行 `row` 在窗内但不在镜头里时，把镜头首行移到
    /// 目标前 [`CONTEXT_ROWS`] 行（不许越出窗首，也不越过目标）；目标已在镜头里 → 不动。
    /// 返回镜头是否真的动了。目标不在窗内 → 不动（调用方先 `reveal` 换窗）。
    pub fn reveal_in_window(&mut self, row: usize) -> bool {
        let Some(slot) = self.slot_of(row) else {
            return false;
        };
        let disp = self.slice.base + slot;
        if disp >= self.top && disp < self.top.saturating_add(self.view_rows) {
            return false;
        }
        let base = self.base();
        let len = self.rows().len();
        let max_top = if len == 0 { base } else { base + len - 1 };
        let want_top = disp.saturating_sub(CONTEXT_ROWS).max(base).min(max_top);
        if want_top == self.top {
            return false;
        }
        self.top = want_top;
        self.clamp_top();
        true
    }

    fn refresh_projection(&mut self, a: &Aligner, force: bool) {
        let rev = a.rev();
        if !force && !self.proj_dirty && rev == self.rev_seen && self.visible_total_ok(a) {
            return;
        }
        self.visible = projection(a, self.filter);
        self.visible_total = self.visible.as_ref().map_or(a.count_rows(), |v| v.len());
        self.proj_dirty = false;
    }

    fn visible_total_ok(&self, a: &Aligner) -> bool {
        // 兜底：首帧或换表后 `visible_total` 尚未与当前表对齐 → 需要重算。
        if self.filter == TextFilter::All {
            return true;
        }
        self.visible.is_some() && self.total == a.count_rows() && self.rev_seen == a.rev()
    }

    fn fetch(&mut self, a: &Aligner) {
        let n = a.count_rows();
        self.total = n;
        let rev = a.rev();
        if self.proj_dirty
            || rev != self.rev_seen
            || (self.filter != TextFilter::All && self.visible.is_none())
        {
            self.visible = projection(a, self.filter);
            self.visible_total = self.visible.as_ref().map_or(n, |v| v.len());
            self.proj_dirty = false;
        } else if self.filter == TextFilter::All {
            self.visible_total = n;
        }
        self.start = clamp_start(self.visible_total, self.start);
        let want = self
            .want
            .min(self.visible_total.saturating_sub(self.start));
        let ids: Vec<usize> = if want == 0 {
            Vec::new()
        } else {
            match &self.visible {
                Some(v) => v[self.start..self.start + want].to_vec(),
                None => (self.start..self.start + want).collect(),
            }
        };
        let rows = fetch_pairs(a, &ids);
        self.ids = ids;
        self.slice = ViewSlice {
            base: self.start,
            rows,
        };
        self.rev_seen = rev;
        self.fetched = true;
        self.clamp_top();
    }
}

/// 由过滤器给出整表投影（显示行 → 对齐行）；`All` 返回 `None`（恒等，不占内存）。
///
/// - `Diff`：所有非 `Same` 行（`Changed` / `Only0` / `Only1` / 过渡 `Blank`）；
/// - `Same`：只有 `Same` 行；
/// - `Context`：差异行 + 每段上下各 [`FILTER_CONTEXT`] 行（邻域重叠自然合并）。
fn projection(a: &Aligner, filter: TextFilter) -> Option<Vec<usize>> {
    if filter == TextFilter::All {
        return None;
    }
    let n = a.count_rows();
    match filter {
        TextFilter::All => None,
        TextFilter::Diff => Some(
            (0..n)
                .filter(|&r| {
                    a.row_meta(r)
                        .is_some_and(|(k, _)| k != Kind::Same)
                })
                .collect(),
        ),
        TextFilter::Same => Some(
            (0..n)
                .filter(|&r| a.row_meta(r).is_some_and(|(k, _)| k == Kind::Same))
                .collect(),
        ),
        TextFilter::Context => {
            let mut keep = vec![false; n];
            for r in 0..n {
                if a.row_meta(r).is_some_and(|(k, _)| k != Kind::Same) {
                    let lo = r.saturating_sub(FILTER_CONTEXT);
                    let hi = (r + FILTER_CONTEXT + 1).min(n);
                    for k in &mut keep[lo..hi] {
                        *k = true;
                    }
                }
            }
            Some((0..n).filter(|&r| keep[r]).collect())
        }
    }
}

/// 按给定对齐行下标取成品行（相邻下标成段批量取，稀疏时逐行取）。
fn fetch_pairs(a: &Aligner, ids: &[usize]) -> Vec<ViewPair> {
    let mut out = Vec::with_capacity(ids.len());
    let mut i = 0usize;
    while i < ids.len() {
        let run_start = ids[i];
        let mut j = i + 1;
        while j < ids.len() && ids[j] == ids[j - 1] + 1 {
            j += 1;
        }
        let want = j - i;
        let vs = a.get_view(run_start, want);
        if vs.rows.len() != want {
            // 表在取数途中变短（不该发生）：逐行兜底，缺的就跳过。
            for &id in &ids[i..j] {
                if let Some(p) = a.get_view(id, 1).rows.pop() {
                    out.push(p);
                }
            }
        } else {
            out.extend(vs.rows);
        }
        i = j;
    }
    out
}

fn clamp_start(total: usize, start: usize) -> usize {
    if total == 0 {
        0
    } else {
        start.min(total - 1)
    }
}

// ------------------------------------------------------------ 显示判定（E1）

/// 导航条/点击定位：按 `y` 占整条比例换算成对齐行下标（0..total）。
pub fn row_at_fraction(total: usize, frac: f32) -> usize {
    if total == 0 {
        return 0;
    }
    let f = if frac.is_nan() {
        0.0
    } else {
        frac.clamp(0.0, 1.0)
    };
    ((f * total as f32) as usize).min(total - 1)
}

/// 屏幕左半是哪一栏的**名字**（0/1）：`shown[0]` 是屏幕左半边显示的栏名。
pub fn shown_left(shown: [usize; 2]) -> usize {
    if shown[0] == 1 {
        1
    } else {
        0
    }
}

/// 屏幕槽位（0=左半，1=右半）← 栏名字（0/1）。**左右翻译只有这一处**。
pub fn screen_slot(side: usize, shown: [usize; 2]) -> usize {
    usize::from(side != shown_left(shown))
}

/// 一格显示成什么（缺行 / 空行 / 插入行 / 有内容）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellState {
    Missing,
    Blank,
    Inserted,
    Content,
}

/// 三态判定：缺行 `None`；插入行 `addr = None`；空行 `text = ""`（有行号）；其余有内容。
pub fn cell_state(c: Option<&CellOut>) -> CellState {
    match c {
        None => CellState::Missing,
        Some(c) => {
            if c.addr.is_none() {
                CellState::Inserted
            } else if c.text.is_empty() {
                CellState::Blank
            } else {
                CellState::Content
            }
        }
    }
}

/// 主窗口行内要不要亮“次要差异”（`bands` 不表示 minor，主窗口必须看得见）。
pub fn row_is_minor(p: &ViewPair) -> bool {
    p.a.as_ref().is_some_and(|c| c.minor) || p.b.as_ref().is_some_and(|c| c.minor)
}

/// 这一显示行前面要不要留「差异段间距」（`text.diff_gap`，只管显示）。
///
/// 连续非 `Same` 行算一个差异段：某差异行的上一对齐行是 `Same` → 它是新段首行，
/// 上方留空白；显示首行（`display_first`）前一律不留。判定单放这里，渲染与单测同源。
pub fn gap_before_row(kind: Kind, prev_kind: Option<Kind>, display_first: bool) -> bool {
    !display_first && kind != Kind::Same && prev_kind == Some(Kind::Same)
}

/// 这一格有没有行内差异区间（底线）。
pub fn has_inline_spans(c: &CellOut) -> bool {
    !c.spans.is_empty()
}

/// 把字节列钳到文本长度内（光标落点用；不做字符边界细分——调用方若要再收）。
pub fn clamp_col(text: &str, col: usize) -> usize {
    col.min(text.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pc_core::text::align::{align, AlignOptions};
    use pc_core::text::contract::Kind;
    use std::sync::Arc;

    fn build(a: &[&str], b: &[&str]) -> Aligner {
        let l = Arc::new(pc_core::text::lines::Lines::split(&a.join("\n")));
        let r = Arc::new(pc_core::text::lines::Lines::split(&b.join("\n")));
        let g = align(&l.lines, &r.lines, &AlignOptions::default());
        Aligner::new([l, r], g)
    }

    #[test]
    fn fetch_clamps_and_truncates() {
        let a = build(&["a", "b", "c"], &["a", "B", "c"]);
        let mut w = ViewWindow::new();
        assert!(w.refresh(&a));
        assert_eq!(w.rows().len(), 3, "要 300 只给存在 3 行");
        assert_eq!(w.total(), 3);
        assert!(!w.refresh(&a), "rev 没变不重取");
        w.set_want(&a, 9999);
        assert_eq!(w.visible().1, MAX_WANT);
        w.set_want(&a, 0);
        assert_eq!(w.visible().1, 1);
    }

    #[test]
    fn scroll_clamps_and_empty_is_safe() {
        let a = build(&["a", "b", "c"], &["a", "b", "c"]);
        let mut w = ViewWindow::new();
        w.refresh(&a);
        w.scroll_to(&a, 2);
        assert_eq!((w.base(), w.rows().len()), (2, 1));
        w.scroll_to(&a, 99);
        assert_eq!((w.base(), w.rows().len()), (2, 1), "start 钳到末行，不报空窗");
        w.scroll_by(&a, -5);
        assert_eq!(w.base(), 0);
        w.reveal(&a, 2);
        assert_eq!(w.base(), 0, "上留 3 行：到顶就停");

        let e = build(&[], &[]);
        w.scroll_to(&e, 7);
        assert_eq!((w.base(), w.rows().len(), w.total()), (0, 0, 0));
    }

    #[test]
    fn reveal_keeps_three_rows_context() {
        let rows: Vec<String> = (0..20).map(|i| format!("l{i}")).collect();
        let refs: Vec<&str> = rows.iter().map(|s| s.as_str()).collect();
        let a = build(&refs, &refs);
        let mut w = ViewWindow::new();
        w.refresh(&a);
        w.reveal(&a, 10);
        assert_eq!(w.base(), 7, "目标 10，上留 3 行 → 从 7 起");
        assert_eq!(w.view_top(), 7, "换窗后镜头对齐新窗首行");
    }

    /// 窗口 vs 镜头：在窗口内只滚镜头（不重取窗口）；已在镜头里不动；窗口外才换窗。
    #[test]
    fn camera_reveal_within_window_and_noop_in_camera() {
        let rows: Vec<String> = (0..40).map(|i| format!("l{i}")).collect();
        let refs: Vec<&str> = rows.iter().map(|s| s.as_str()).collect();
        let a = build(&refs, &refs);
        let mut w = ViewWindow::new();
        w.refresh(&a);
        w.set_want(&a, 40);
        w.set_viewport_rows(10);
        assert_eq!((w.base(), w.view_top(), w.rows().len()), (0, 0, 40));

        // 命中 20：在窗口里、不在镜头（0..10）→ 只滚镜头到 17，窗口 base 不动
        assert!(w.reveal_in_window(20));
        assert_eq!((w.base(), w.view_top()), (0, 17));
        assert!(w.in_camera(20));
        // 已在镜头里 → 不动
        assert!(!w.reveal_in_window(20));
        assert_eq!(w.view_top(), 17);
        assert!(!w.reveal_in_window(18));
        // 在镜头上方 → 镜头滚到 5-3=2（不越窗首）
        assert!(w.reveal_in_window(5));
        assert_eq!(w.view_top(), 2);
        assert!(w.reveal_in_window(1));
        assert_eq!(w.view_top(), 0, "1 - 3 到顶就停 0");

        // 窗口外：reveal_in_window 什么都不做（调用方先 reveal 换窗）
        w.set_want(&a, 10); // 窗 0..10
        assert_eq!((w.base(), w.rows().len()), (0, 10));
        assert!(!w.reveal_in_window(30));
        assert_eq!(w.view_top(), 0);
        w.reveal(&a, 30); // 换窗：起点 30-3=27，镜头对齐 27
        assert_eq!((w.base(), w.view_top()), (27, 27));
        assert!(w.in_camera(30));
        assert!(!w.in_camera(26));
    }

    #[test]
    fn shown_translation_is_single_point() {
        assert_eq!(shown_left([0, 1]), 0);
        assert_eq!(shown_left([1, 0]), 1);
        assert_eq!(screen_slot(0, [0, 1]), 0);
        assert_eq!(screen_slot(1, [0, 1]), 1);
        assert_eq!(screen_slot(0, [1, 0]), 1, "交换后名字 0 在屏幕右半");
        assert_eq!(screen_slot(1, [1, 0]), 0);
    }

    #[test]
    fn cell_states_and_inline_markers() {
        // 第 0 栏多一行 "x"；第 1 栏那行缺行。
        let mut a = build(&["a", "x", "b"], &["a", "b"]);
        let mut w = ViewWindow::new();
        w.refresh(&a);
        let row = (0..w.rows().len())
            .find(|&r| w.kind(r) == Some(Kind::Only0))
            .expect("应有仅第 0 栏的行");
        assert_eq!(cell_state(w.cell(row, 0)), CellState::Content);
        assert_eq!(cell_state(w.cell(row, 1)), CellState::Missing);

        // 空行：有地址 + 空串（≠缺行）。
        let mut b = build(&["a", "b"], &["a", "b"]);
        b.set_row(0, 0, "").unwrap();
        b.mark_version();
        let mut w2 = ViewWindow::new();
        w2.refresh(&b);
        assert_eq!(cell_state(w2.cell(0, 0)), CellState::Blank);
        assert!(w2.cell(0, 0).unwrap().addr.is_some(), "空行仍有行号");

        // 插入行：无文件地址。
        let i = b.insert_row(0, pc_core::text::contract::InsertWhere::After);
        b.set_row(i, 0, "new").unwrap();
        b.mark_version();
        w2.refresh(&b);
        w2.reveal(&b, i);
        let row_i = (w2.base()..w2.base() + w2.rows().len())
            .find(|&r| cell_state(w2.cell(r, 0)) == CellState::Inserted)
            .expect("应有插入行");
        assert!(w2.cell(row_i, 0).unwrap().addr.is_none());

        // 改过的行有行内区间。
        let mut c = build(&["a", "b"], &["a", "c"]);
        c.mark_version();
        let mut w3 = ViewWindow::new();
        w3.refresh(&c);
        let r1 = (0..w3.rows().len()).find(|&r| w3.kind(r) == Some(Kind::Changed)).unwrap();
        assert!(has_inline_spans(w3.cell(r1, 0).unwrap()) || has_inline_spans(w3.cell(r1, 1).unwrap()));
        let _ = row;
    }

    #[test]
    fn diff_gap_only_before_new_change_block() {
        // 段首：差异行且上一对齐行是 Same；同一段内连续差异行、Same 行、显示首行都不留。
        assert!(gap_before_row(Kind::Changed, Some(Kind::Same), false));
        assert!(gap_before_row(Kind::Only0, Some(Kind::Same), false));
        assert!(gap_before_row(Kind::Only1, Some(Kind::Same), false));
        assert!(!gap_before_row(Kind::Changed, Some(Kind::Changed), false), "同一段内不重复留白");
        assert!(!gap_before_row(Kind::Only0, Some(Kind::Only1), false), "连续差异行同一段");
        assert!(!gap_before_row(Kind::Same, Some(Kind::Same), false));
        assert!(!gap_before_row(Kind::Same, Some(Kind::Changed), false), "Same 行上方不留");
        assert!(!gap_before_row(Kind::Changed, None, false), "文件首行不留");
        assert!(!gap_before_row(Kind::Changed, Some(Kind::Same), true), "显示首行不留");
    }
}
