//! 编辑之后**只重判改动附近**（增量入口里"重判结论"那一半）。
//!
//! ## 它为什么不重跑 Myers
//!
//! 有一条硬约束决定了这一层的形状：**对齐表的行数就是显示行数，行数不能变**。
//!
//! 行表是两栏编辑器的行序，也是保存的记账单位（撤销栈按下标记事、保存按行号/行下标
//! 重放）。窗口重排一旦改变行数，两栏的行数就开始不一致——从那一行往下，左右显示
//! 的根本不是同一件事，而撤销栈里记的下标也全偏了。所以在这一层**只允许改结论**
//! （`kind` / 行内区间 / `minor`），不允许改配对、更不允许改行数。
//!
//! 由此推出两件事：
//!
//! 1. **配对是输入，不是输出**。第 i 个对齐行的左行与右行是哪两条，进来时就定了
//!    （`RowView` 就是按对齐行下标给的），这里的活只是"这两条现在还一样吗"。
//! 2. **不能再调 [`super::align_slice`]**。它输出的是"谁和谁配"，而这一层
//!    不许改配对；拿它的结果去写第 i 行还会写错——它可能把左 i 配给右 j，
//!    而屏幕上第 i 行右边显示的是右 i。真正的窗口重配（回车/删行之后行数变了）
//!    是另一件事（窗口重配）。
//!
//! ## 代价：改了文字会不会"本该配到别处"
//!
//! 会，但那是**用户按了一次编辑**的局部后果，不是整篇结论：把第 10 行改成和第 30 行
//! 一模一样，真实工具也会在下次整篇比较时把这两行配起来。本层的口径是"这一行还
//! 等于对面那一行吗"，所以它给 `changed`，不给"移动"。这个偏差是**有意的**：
//! 用"每次敲键重跑一遍 Myers"换那点配对质量，10 万行文件上每敲一个字要几百毫秒。

use super::{AlignOptions, RowKind, AlignGrid};
use super::inline;
use crate::text::lines::Eol;

/// 默认窗口半径：改动那一行 ± 这么多行。
///
/// 为什么会有"半径"：重判的代价是每行一次 `Dice`/行内差异，本身很便宜，但**行内
/// 差异**（token LCS）在长行上不便宜。200 是"一屏之外再兜两屏"的量——用户看不见的
/// 地方晚一帧更新无所谓，看不见的地方压根不会更新才是问题。
pub const DEFAULT_WINDOW: usize = 200;

/// 一侧某一行的"此刻"。
///
/// `present = false` = 这一侧没有这一行（缺行占位）。**不能拿空串代替**：
/// 空行是内容，缺行是"没有"，两者判出来的结论不一样（`Changed` vs `LeftOnly`）。
#[derive(Debug, Clone, Copy)]
pub struct RowView<'a> {
    pub present: bool,
    pub text: &'a str,
    pub eol: Eol,
}

impl<'a> RowView<'a> {
    /// 这一侧没有这一行。
    pub const fn missing() -> Self {
        Self {
            present: false,
            text: "",
            eol: Eol::None,
        }
    }

    /// 这一侧有这一行。
    pub const fn new(text: &'a str, eol: Eol) -> Self {
        Self {
            present: true,
            text,
            eol,
        }
    }
}

/// 重判的结果（给调用方报数、给 dump 报数）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reconciled {
    /// 实际看过的对齐行区间 `[start, end)`。
    pub start: usize,
    pub end: usize,
    /// 其中有几行的结论**真的变了**（没变的不算，界面据此决定要不要重画）。
    pub changed: usize,
}

/// 重判 `at` 附近 `±k` 行的结论。
///
/// - `left` / `right` 必须与 `t.rows` **等长**，下标就是对齐行下标；
/// - `opt` 用会话规则（忽略大小写 / 空白 / 行尾、行内粒度），与整篇对齐同一份；
/// - 只改 `kind` / `left_spans` / `right_spans` / `minor`，**不动** `left` / `right` /
///   两侧的 `CellSide`（地址）/ `coarse`（那几样是配对与出身，不是结论）。
///
/// 统计与差异段跟着就地改：`stats` 逐行加减，`groups` 只重建受影响的那一串
/// （整篇重扫一遍的话，10 万行文件每敲一个字要几毫秒，敲起来就有黏手感）。
pub fn recompare(
    t: &mut AlignGrid,
    at: usize,
    k: usize,
    left: &[RowView<'_>],
    right: &[RowView<'_>],
    opt: &AlignOptions,
) -> Reconciled {
    let n = t.len();
    if n == 0 || left.len() != n || right.len() != n {
        // 长度对不上 = 调用方拿错了表（比如两栏已经不同步）。什么都不做比乱改安全：
        // 结论停在旧值上顶多是"晚一帧"，改成错的会一路传到保存。
        return Reconciled::default();
    }
    let start = at.saturating_sub(k).min(n);
    let end = (at.saturating_add(k).saturating_add(1)).min(n);
    recompare_slice(t, start, &left[start..end], &right[start..end], opt)
}

/// 同 [`recompare`]，但窗口**由调用方给**：`left` / `right` 只覆盖
/// `[start, start + left.len())` 这一段。
///
/// 为什么要有这一版：整篇页不复制整张行表（128 MB 文件上百万行，每敲一个字
/// 复制一遍就是几十兆的抖动）。它只把窗口那几百行取出来，直接喂这里。
pub fn recompare_slice(
    t: &mut AlignGrid,
    start: usize,
    left: &[RowView<'_>],
    right: &[RowView<'_>],
    opt: &AlignOptions,
) -> Reconciled {
    let n = t.len();
    let start = start.min(n);
    let end = start.saturating_add(left.len().min(right.len())).min(n);
    if start >= end {
        return Reconciled::default();
    }

    let mut changed = 0usize;
    for i in start..end {
        let (l, r) = (left[i - start], right[i - start]);
        let Some((kind, _lsp, _rsp, minor)) = judge(l, r, opt) else {
            continue;
        };
        // 两侧都空的格子 = **作废**：只把旧账减掉，不加新账。
        let void = !l.present && !r.present;
        let mut row = t.row(i).expect("i 在范围内");
        // 行内区间不再存在对齐表里（铺行时算），所以只比结论与"不重要"。
        if row.kind == kind && row.minor == minor {
            continue;
        }
        // 统计按"先减旧的、再加新的"走：分项各自加减，`rows` 不变（行数没动）。
        bump(&mut t.stats, row.kind, row.minor, false);
        if !void {
            bump(&mut t.stats, kind, minor, true);
        }
        t.set_kind(i, kind, minor);
        changed += 1;
    }

    if changed > 0 {
        rebuild_groups(t, start, end);
        t.stats.groups = t.groups.len();
    }
    Reconciled {
        start,
        end,
        changed,
    }
}

/// 判一行：两侧此刻是什么关系。`None` = 两侧都不存在（保持原样）。
pub fn judge_pair(
    l: RowView<'_>,
    r: RowView<'_>,
    opt: &AlignOptions,
) -> Option<(RowKind, Vec<inline::Span>, Vec<inline::Span>, bool)> {
    judge(l, r, opt)
}

/// 判一行：两侧此刻是什么关系。
///
/// **`(false, false)` 不是"没意见"，是"这一格作废"**（2026-11-23 定）。什么时候会有：
/// 并两行把本行搬到上一行去了（这一侧没了），对面那一格本来也缺——两栏都不占高度、
/// 屏幕上它已经不存在。这时给一个**中性的 `Same`**：统计里不加、差异段在这里断开、
/// 中缝即便画也画 `=`（而它高 0，根本看不见）。
///
/// 以前返回 `None`（"保持原样"）的后果：它停在并两行**之前**的 `LeftOnly` 上，
/// 旧账永远减不掉——屏幕上什么都没有，状态栏却报"左独有 1 / 差异 1 处"。
fn judge(
    l: RowView<'_>,
    r: RowView<'_>,
    opt: &AlignOptions,
) -> Option<(RowKind, Vec<inline::Span>, Vec<inline::Span>, bool)> {
    match (l.present, r.present) {
        (false, false) => Some((RowKind::Same, Vec::new(), Vec::new(), false)),
        (true, false) => Some((RowKind::Only0, Vec::new(), Vec::new(), false)),
        (false, true) => Some((RowKind::Only1, Vec::new(), Vec::new(), false)),
        (true, true) => {
            // 判"是不是同一行"的口径与整篇对齐**必须是同一个函数**，否则同两行
            // 在载入时判"相同"、敲一下空格判"不同"——两处各写一遍必然分叉。
            if super::line_key(l.text, l.eol, opt) == super::line_key(r.text, r.eol, opt) {
                return Some((RowKind::Same, Vec::new(), Vec::new(), false));
            }
            let (mut lsp, mut rsp) = (Vec::new(), Vec::new());
            if !matches!(opt.inline, super::InlineMode::Off) {
                let (a, b) = inline::diff(l.text, r.text, &opt.inline_opts());
                lsp = a;
                rsp = b;
            }
            // 不重要差异：只在开了忽略空白时才有意义（与 `super::changed_row` 同口径）。
            let minor = opt.ignore_whitespace
                && super::strip_ws(l.text) == super::strip_ws(r.text);
            Some((RowKind::Changed, lsp, rsp, minor))
        }
    }
}

/// 统计加减。`add = false` 是减。
fn bump(s: &mut super::AlignStats, kind: RowKind, minor: bool, add: bool) {
    let f = |v: &mut usize| {
        if add {
            *v += 1;
        } else {
            *v = v.saturating_sub(1);
        }
    };
    match kind {
        RowKind::Same => f(&mut s.same),
        RowKind::Changed => {
            f(&mut s.changed);
            if minor {
                f(&mut s.minor);
            }
        }
        RowKind::Only0 => f(&mut s.only0),
        RowKind::Only1 => f(&mut s.only1),
        // 过渡行不进统计（事务结束前它会变成别的种类）。
        RowKind::Blank => {}
    }
}

/// 只重建"被改动波及的那一串"差异段。
///
/// 做法：把 `[start, end)` 沿两侧扩到完整的"差异串"边界（`lo` / `hi`），
/// 再把旧表里落在这段里的段整段换掉。为什么不能"整表重扫"：`groups` 是 O(差异段)，
/// 但重扫是 O(行数)，十万行文件每敲一个字都扫一遍，打字就黏了。
fn rebuild_groups(t: &mut AlignGrid, start: usize, end: usize) {
    let n = t.len();
    let mut lo = start.min(n);
    while lo > 0 && t.kind_at(lo - 1).map(|k| k.is_diff()).unwrap_or(false) {
        lo -= 1;
    }
    let mut hi = end.min(n);
    while hi < n && t.kind_at(hi).map(|k| k.is_diff()).unwrap_or(false) {
        hi += 1;
    }
    // 旧段里凡与本串相交的都作废（段是极大差异串，所以要么整个落在里面，要么不相交）。
    let first = t
        .groups
        .iter()
        .position(|(_, e)| *e > lo)
        .unwrap_or(t.groups.len());
    let last = t
        .groups
        .iter()
        .rposition(|(s, _)| *s < hi)
        .map(|i| i + 1)
        .unwrap_or(first);
    let mut fresh: Vec<(usize, usize)> = Vec::new();
    let mut open: Option<usize> = None;
    for i in lo..hi {
        if t.kind_at(i).map(|k| k.is_diff()).unwrap_or(false) {
            if open.is_none() {
                open = Some(i);
            }
        } else if let Some(s) = open.take() {
            fresh.push((s, i));
        }
    }
    if let Some(s) = open {
        fresh.push((s, hi));
    }
    t.groups.splice(first..last, fresh);
}

/// 把一行摊成 `RowView`（借文字，不复制）。
pub fn view<'a>(text: &'a str, eol: Eol, present: bool) -> RowView<'a> {
    RowView {
        present,
        text,
        eol,
    }
}

/// **整表**重算统计与差异段（O(行数)）。
///
/// 什么时候用：行数被改过（回车 / 粘贴把新行插进来、删行把格子收回去）之后。
/// 那种时候"分项加减"也能算，但要同时算对"插进来的那几格原来算哪一类"，
/// 多一条容易错的账，不如整表数一遍——它只在**结构变动**那一下跑，不在每键路径上。
///
/// 与 `super::finish` 同一套口径（段 = 极大差异串），两处算出来的数必须一样。
pub fn recompute_stats(t: &mut AlignGrid) {
    let mut stats = super::AlignStats {
        rows: t.len(),
        coarse: t.stats.coarse,
        ..Default::default()
    };
    let mut groups: Vec<(usize, usize)> = Vec::new();
    let mut open: Option<usize> = None;
    for (i, r) in t.iter().enumerate() {
        // **两侧都没有这一行的格子**（并两行把本行搬走、对面本来也缺）：它已经不占
        // 高度、界面上不存在，统计与差异段都不该算它——否则状态栏会报"差异 1 处"，
        // 而屏幕上那一段什么都没有。
        //
        // 正常对齐不产生这种格子（Myers 不给"空对空"）；只有结构变动之后会剩一格。
        // 判据是"两侧都没有地址"：缺行/被删的行都不报地址（`row_cells` 已统一）。
        // 两侧都空的格**本身就不该存在**（2026-11-25 搭档定），这里只是兜住漏网的那一格。
        if r.a.is_none() && r.b.is_none() {
            continue;
        }
        // ** 不开段**（与整篇对齐同一口径）：它只是"忽略空白后一样"，
        // F7 停在那儿等于跳到整屏没有红色的地方。
        if r.kind.is_diff() && !r.minor {
            if open.is_none() {
                open = Some(i);
            }
        } else if r.minor {
            // minor 夹在真差异中间：不收段，它属于当前段。
        } else if let Some(s) = open.take() {
            groups.push((s, i));
        }
        match r.kind {
            RowKind::Same => stats.same += 1,
            RowKind::Changed => {
                stats.changed += 1;
                if r.minor {
                    stats.minor += 1;
                }
            }
            RowKind::Only0 => stats.only0 += 1,
            RowKind::Only1 => stats.only1 += 1,
            // 过渡行不算任何一类（它马上就会被填上）。
            RowKind::Blank => {}
        }
    }
    if let Some(s) = open {
        groups.push((s, t.len()));
    }
    stats.groups = groups.len();
    t.stats = stats;
    t.groups = groups;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::lines::Lines;

    /// 造一张"整篇相同"的对齐表（两侧同一份文字）。
    fn same_table(text: &str) -> (AlignGrid, Vec<String>) {
        let lines = Lines::split(text).lines;
        let rows = crate::text::align::align(&lines, &lines, &AlignOptions::default());
        (rows, lines.into_iter().map(|l| l.text).collect())
    }

    /// 从 `texts` 造两侧视图（都算"有这一行"）。
    fn views(texts: &[String]) -> Vec<RowView<'_>> {
        texts
            .iter()
            .map(|t| RowView::new(t.as_str(), Eol::Lf))
            .collect()
    }

    fn kinds(t: &AlignGrid) -> Vec<RowKind> {
        t.iter().map(|r| r.kind).collect()
    }

    /// 改一行：那一行从"相同"变"改过"，统计与差异段都跟着走。
    #[test]
    fn editing_a_line_turns_it_into_changed() {
        let (mut t, text) = same_table("a\nb\nc\nd\ne\n");
        assert_eq!(t.stats.same, 5);
        let mut now = text.clone();
        now[2] = "C".into();
        let l = views(&now);
        let r = views(&text);
        let rec = recompare(&mut t, 2, DEFAULT_WINDOW, &l, &r, &AlignOptions::default());
        assert_eq!(rec.changed, 1, "只该动这一行");
        assert_eq!(kinds(&t)[2], RowKind::Changed);
        assert_eq!((t.stats.same, t.stats.changed), (4, 1));
        assert_eq!(t.groups, vec![(2, 3)], "多出一个差异段");
        assert_eq!(t.stats.groups, 1);
        // 行内区间不再存在对齐表里（铺行时现算），所以这里只验结论与记账。
    }

    /// 改回去：统计与差异段必须**干净地**回到原状（加减不能漂）。
    #[test]
    fn editing_back_restores_every_counter() {
        let (mut t, text) = same_table("a\nb\nc\nd\ne\n");
        let origin = t.stats;
        let mut now = text.clone();
        now[1] = "B".into();
        let l = views(&now);
        let r = views(&text);
        recompare(&mut t, 1, DEFAULT_WINDOW, &l, &r, &AlignOptions::default());
        assert_eq!(t.stats.changed, 1);
        let back = views(&text);
        let rec = recompare(&mut t, 1, DEFAULT_WINDOW, &back, &r, &AlignOptions::default());
        assert_eq!(rec.changed, 1);
        assert_eq!(t.stats, origin, "改回原样之后统计必须一模一样");
        assert!(t.groups.is_empty());
    }

    /// 挨着已有差异段改一行：**两段并成一段**（段 = 相邻差异行）。
    #[test]
    fn editing_next_to_a_group_merges_them() {
        let a = Lines::split("a\nb\nc\nd\ne\n").lines;
        // `b`→`b!`、`d`→`d!`：词相同（标点不算词），仍配成"改过"，两组结构不变。
        let b = Lines::split("a\nb!\nc\nd!\ne\n").lines;
        let mut t = crate::text::align::align(&a, &b, &AlignOptions::default());
        assert_eq!(t.groups, vec![(1, 2), (3, 4)]);

        // 把第 3 行（对齐行 2，原本"相同"）也改掉 → 第 1、2、3 行连成一串。
        let rb: Vec<String> = vec!["a".into(), "b!".into(), "c".into(), "d!".into(), "e".into()];
        let mut la: Vec<String> = vec!["a".into(), "b".into(), "c".into(), "d".into(), "e".into()];
        la[2] = "C".into();
        let l = views(&la);
        let r = views(&rb);
        recompare(&mut t, 2, DEFAULT_WINDOW, &l, &r, &AlignOptions::default());
        assert_eq!(t.groups, vec![(1, 4)], "相邻的两段必须合成一段");
        assert_eq!(t.stats.groups, 1);
    }

    /// 窗口只覆盖 `±k`：窗外那行不会被重判（改动范围之外保持旧结论）。
    #[test]
    fn only_the_window_is_rejudged() {
        let (mut t, text) = same_table("a\nb\nc\nd\ne\nf\ng\n");
        let mut now = text.clone();
        now[0] = "A".into();
        now[6] = "G".into();
        let l = views(&now);
        let r = views(&text);
        let rec = recompare(&mut t, 3, 2, &l, &r, &AlignOptions::default());
        assert_eq!((rec.start, rec.end), (1, 6), "第 3 行 ±2");
        assert_eq!(rec.changed, 0, "窗口里没有改动");
        assert_eq!(kinds(&t)[0], RowKind::Same, "窗外那行不归这一窗管");
    }

    /// **反例夹具**：`A=[x,y,x] / B=[x,x]`，改 `A[1]` 之后，
    /// **局部重判与整表重判逐行一致**。
    ///
    /// 为什么它成立不是巧合：`recompare`/`recompare_slice` 都是**按格判定**，
    /// 不重排配对（配对早已由 `align` 定死）。所以"只重判窗口"与"重判全表"
    /// 在窗口内必然同值——这条单测守的就是这个前提，将来谁想在窗口里重排，
    /// 这里会先红。
    #[test]
    fn local_slice_matches_full_pass_on_the_x_y_x_fixture() {
        let a = Lines::split("x\ny\nx\n");
        let b = Lines::split("x\nx\n");
        let opt = AlignOptions::default();
        // 三行：x↔x、y↔缺、x↔x
        let base = crate::text::align::align(&a.lines, &b.lines, &opt);
        assert_eq!(base.len(), 3, "配对该是三行");

        // 改 `A[1]`：y → z（对面那一格仍是缺）
        let ltexts = ["x".to_string(), "z".to_string(), "x".to_string()];
        let lv = views(&ltexts);
        let rtexts = ["x".to_string(), String::new(), "x".to_string()];
        let mut rv = views(&rtexts);
        rv[1].present = false; // 中间那格对面没有这一行

        // ① 全表重判
        let mut full = crate::text::align::align(&a.lines, &b.lines, &opt);
        recompare(&mut full, 0, 100, &lv, &rv, &opt);
        // ② 只重判改动那一格（窗口半径 0）
        let mut local = crate::text::align::align(&a.lines, &b.lines, &opt);
        let rec = recompare(&mut local, 1, 0, &lv, &rv, &opt);

        assert_eq!((rec.start, rec.end), (1, 2), "窗口只该落在改动那一格");
        assert_eq!(kinds(&local), kinds(&full), "局部与全量逐行一致");
        assert_eq!(local.stats, full.stats, "计数也一致");
    }

    /// 缺行那一侧**不能**判成"改成空行"：还是"这一侧没有"。
    #[test]
    fn a_missing_side_stays_one_sided() {
        let a = Lines::split("a\nb\n").lines;
        let b = Lines::split("a\nb\nc\n").lines;
        let mut t = crate::text::align::align(&a, &b, &AlignOptions::default());
        assert_eq!(kinds(&t), vec![RowKind::Same, RowKind::Same, RowKind::Only1]);
        let l = vec![
            RowView::new("a", Eol::Lf),
            RowView::new("b", Eol::Lf),
            RowView::missing(),
        ];
        let r = vec![
            RowView::new("a", Eol::Lf),
            RowView::new("b", Eol::Lf),
            RowView::new("c", Eol::Lf),
        ];
        let rec = recompare(&mut t, 2, DEFAULT_WINDOW, &l, &r, &AlignOptions::default());
        assert_eq!(rec.changed, 0);
        assert_eq!(kinds(&t)[2], RowKind::Only1, "空串不是内容");
    }

    /// 只差行尾：内容一样也必须算"改过"（除非开了忽略行尾）。
    #[test]
    fn eol_difference_survives_the_rejudge() {
        let (mut t, text) = same_table("a\nb\n");
        let l = vec![RowView::new("a", Eol::CrLf), RowView::new("b", Eol::Lf)];
        let r = views(&text);
        recompare(&mut t, 0, DEFAULT_WINDOW, &l, &r, &AlignOptions::default());
        assert_eq!(t.row(0).unwrap().kind, RowKind::Changed, "CRLF vs LF 是差异");

        let opt = AlignOptions {
            ignore_eol: true,
            ..AlignOptions::default()
        };
        let rec = recompare(&mut t, 0, DEFAULT_WINDOW, &l, &r, &opt);
        assert_eq!(rec.changed, 1);
        assert_eq!(t.row(0).unwrap().kind, RowKind::Same, "开了忽略行尾就该一样");
    }

    /// 开了忽略空白：仍然报"改过"，但记成**不重要差异**（口径 D2：不藏行、不改配对）。
    #[test]
    fn ignore_whitespace_only_marks_minor() {
        let (mut t, text) = same_table("a b\nc\n");
        let l = vec![RowView::new("a  b", Eol::Lf), RowView::new("c", Eol::Lf)];
        let opt = AlignOptions {
            ignore_whitespace: true,
            ..AlignOptions::default()
        };
        let r = views(&text);
        recompare(&mut t, 0, DEFAULT_WINDOW, &l, &r, &opt);
        assert_eq!(t.row(0).unwrap().kind, RowKind::Changed);
        assert!(t.row(0).unwrap().minor, "只差空白的行要标成不重要");
        assert_eq!(t.stats.minor, 1);
        assert_eq!(t.stats.changed, 1, "不重要也还是差异行");
    }

    /// 长度对不上（两栏不同步）时**一行都不许改**。
    #[test]
    fn mismatched_inputs_do_nothing() {
        let (mut t, text) = same_table("a\nb\n");
        let before = t.clone();
        let l = views(&text);
        let r = views(&text[..1]);
        let rec = recompare(&mut t, 0, DEFAULT_WINDOW, &l, &r, &AlignOptions::default());
        assert_eq!(rec, Reconciled::default());
        assert_eq!(t, before);
    }

    /// 边界：`at` 越界、空表都不许 panic。
    #[test]
    fn out_of_range_is_harmless() {
        let (mut t, text) = same_table("a\nb\n");
        let l = views(&text);
        let r = views(&text);
        let rec = recompare(&mut t, 99, 5, &l, &r, &AlignOptions::default());
        assert_eq!(rec.changed, 0);
        let mut empty = AlignGrid::default();
        let rec = recompare(&mut empty, 0, 5, &[], &[], &AlignOptions::default());
        assert_eq!(rec, Reconciled::default());
    }

    /// 统计不漂：一百次"改一下再改回来"，每个分项都要回到原点。
    #[test]
    fn counters_do_not_drift_over_many_edits() {
        let (mut t, text) = same_table("a\nb\nc\n");
        let origin = t.stats;
        for _ in 0..100 {
            let mut now = text.clone();
            now[1] = "B".into();
            let l = views(&now);
            let r = views(&text);
            recompare(&mut t, 1, DEFAULT_WINDOW, &l, &r, &AlignOptions::default());
            recompare(&mut t, 1, DEFAULT_WINDOW, &r, &r, &AlignOptions::default());
        }
        assert_eq!(t.stats, origin);
        assert!(t.groups.is_empty());
    }
}
