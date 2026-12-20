//! 对齐表的"还差吗"判定：**还差就向文件载入模块再获取一次，最多两次**。
//!
//! 移植自 B 仓 `crates/pc-core/src/text/slide.rs`；2026-11-30 按新定位**改服务对象**：
//! 它不再服务视图、不知道屏幕、不知道块、不分侧"驻留覆盖"——
//! 它只回答一件事：**对齐表现在该向哪一侧再获取一次，还是够了，还是停**。
//!
//! ## 谁调它
//!
//! 只有对齐表。视图不知道它存在；文件载入模块也不知道（是它去调载入模块）。
//!
//! ```text
//! 视图（每次固定 1000 行）
//!   │ 报"要多少行"
//!   ▼
//! 对齐表 ──先要一次──▶ 文件载入模块（严格按块返回，对齐表不关心一次多少）
//!   │ 比较、配对
//!   │ 还差？──▶ judge() ──Fetch(side)──▶ 再要一次（同一次请求里最多 2 次）
//!   │                           └──Stop────▶ 按现状产出（缺行照旧）
//!   ▼
//! 视图取这一段（同构：一个下标 = 两侧）
//! ```
//!
//! ## 两种"缺"必须分开
//!
//! - **真缺**：对侧文件里根本没有这一行。获取多少次都没有——滑动改变不了它。
//! - **暂时缺**：对侧的行还没读到（在后面）。**第 2 次获取就是为了消掉它**。
//!
//! 所以 `Stop` 之后仍缺的，可能是真缺，也可能是"本来还能配上、但不再读了"的暂时缺。
//! 这是取舍：不拿磁盘和耐心换一个注定对不上的结果。
//!
//! ## 什么时候该"自动滑动一块"（2026-11-30 定）

//! **配对行数少于这块总行数的 20%~30%**（`LOW_PAIR_RATE_PERCENT`，先定 30，可调）
//! → 说明这块大量行配不上，值得往一个方向再滑一块。

//! **往哪个方向滑，由"已对齐的行落在块的哪一段"决定**：

//! | 已对齐的行落在 | 滑动方向 |
//! |---|---|
//! | **块头** | 往**文件头**方向滑一块（`Dir::TowardHead`） |
//! | **块尾** | 往**文件尾**方向滑一块（`Dir::TowardTail`） |
//! | 块中 | 按向尾处理（保守：不往回翻） |

//! 配对率正常时不需要滑，只是"行还没读够"——照常向尾读下一块（`Fetch`）。

//! ## 未配对的行：留在**临时对齐表**，不丢（2026-11-30 改）

//! 对齐表只存**对齐后的结果**；但"读进来没配上的行"**不能丢**——
//! 超大文件只要中间错位一处，后面的会**全都错位**。

//! 所以它们留在**临时对齐表**（staging）里，等对侧的行来了继续配。
//! 临时表与正式表同构（一行 = 两侧），但它**总有一侧是残缺的**（积压未配对的行）。
//! 每次载入的数据先进临时表过一遍，配出的结果再**成批**挪进正式表。

//! 为什么不在正式表里做：那要维护"每一行是否已匹配"的字段、要扫描，
//! 载入块时要、视图每次索取时还要检测边界——全是频繁操作。
//! 临时表把"载入 ↔ 对齐"的耦合**关在一个地方**，出问题好定位，也只有这一条通道。

//! ## 不属于本模块的三个数
//!
//! `PREFETCH_PERCENT = 90` / `RELEASE_PERCENT = 20`（块内预取/释放）归**文件载入模块**，
//! `STOP_LEAD_LINES = 5`（停在差异留前文）归**视图**。跨模块接口上都不出现。

/// 哪一侧。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub const fn other(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

/// 已对齐的行落在块的哪一段——决定往哪个方向滑。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pos {
    Head,
    Middle,
    Tail,
}

/// 滑动方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    TowardHead,
    TowardTail,
}

/// 为什么停。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    /// 两侧都到了文件头 / 尾，获取不动了。
    AtBoundary,
    /// 这一次请求已经获取 2 次还是不够。
    FetchLimit,
}

/// 该做什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GapAction {
    /// 够了：对齐表可以产出这一次要的行。
    Enough,
    /// 正常推进：向这一侧再读一块（向尾）。
    Fetch(Side),
    /// 配对率过低：按位置往一个方向**滑**一块。
    Slide { side: Side, dir: Dir },
    /// 停：按现状产出（缺行照旧）。
    Stop(StopReason),
}

/// 判定的输入——**全部是"这一次请求"的账，没有全局状态**。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GapInput {
    /// 这一次要补出几条对齐行（视图每次固定 1000，减去已有的）。
    pub want: usize,
    /// 现在已经配出几条。
    pub paired: usize,
    /// 两侧各有多少**尚未配上对**的尾行（左, 右）。
    pub pending: (usize, usize),
    /// 两侧是否已经到文件头 / 尾（左, 右）。
    pub eof: (bool, bool),
    /// 这一次请求已经读入多少行（两侧合计），用来算配对率。
    pub rows_read: usize,
    /// 已对齐的行落在块的哪一段（决定滑动方向）。
    pub pos: Pos,
    /// **这一次请求**已经获取过几次（0 或 1）。到 2 就停。
    pub fetches: u8,
}

/// 一次请求最多获取几次。
pub const MAX_FETCHES: u8 = 2;

/// 配对率下限（%）：**低于它就判定"这块配不上，滑一块"**。
///
/// 搭档记的是 20% 或 30%（2026-11-30）。先定 30——更早发现"这块对不上"，
/// 免得拿着一堆错误的配对往下走；数值可调。
pub const LOW_PAIR_RATE_PERCENT: usize = 30;

/// 还差吗？该向哪一侧再获取一次？
///
/// 判定顺序：
/// 1. 已配够 → `Enough`；
/// 2. 已获取 2 次 → `Stop(FetchLimit)`；
/// 3. **谁落后读谁**：`pending` 少的那侧是"行不够"的那侧 → 读它；
///    相等时读左侧（定死，免得两侧来回抖）；
/// 4. 该侧已到边界 → 换另一侧；另一侧也到边界 → `Stop(AtBoundary)`。
pub fn judge(input: &GapInput) -> GapAction {
    if input.paired >= input.want {
        return GapAction::Enough;
    }
    if input.fetches >= MAX_FETCHES {
        return GapAction::Stop(StopReason::FetchLimit);
    }

    // 谁落后读谁：积压多的一侧"超前"，落后的那侧才是缺行的。
    let behind = if input.pending.0 > input.pending.1 {
        Side::Right
    } else {
        Side::Left
    };

    // 配对率过低 → 这块大量行配不上，按"对齐行落在哪一段"滑一块。
    if pair_rate(input) < LOW_PAIR_RATE_PERCENT {
        let dir = match input.pos {
            Pos::Head => Dir::TowardHead,
            // 块中 / 块尾：往尾滑（不往回翻，避免来回抖）。
            Pos::Middle | Pos::Tail => Dir::TowardTail,
        };
        if !eof_toward(input, behind, dir) {
            return GapAction::Slide { side: behind, dir };
        }
        let other = behind.other();
        if !eof_toward(input, other, dir) {
            return GapAction::Slide { side: other, dir };
        }
        return GapAction::Stop(StopReason::AtBoundary);
    }

    // 配对率正常：只是行还没读够，照常向尾读。
    if !eof_of(input, behind) {
        return GapAction::Fetch(behind);
    }
    let other = behind.other();
    if !eof_of(input, other) {
        return GapAction::Fetch(other);
    }
    GapAction::Stop(StopReason::AtBoundary)
}

/// 这一侧能不能朝 `dir` 再读。
const fn eof_toward(input: &GapInput, side: Side, dir: Dir) -> bool {
    match dir {
        Dir::TowardHead => match side {
            Side::Left => input.eof.0,
            Side::Right => input.eof.1,
        },
        Dir::TowardTail => match side {
            Side::Left => input.eof.0,
            Side::Right => input.eof.1,
        },
    }
}

/// 配对率（%）：配出几条 / 读入几行。没读过时按 100（不触发"配对率低"）。
fn pair_rate(input: &GapInput) -> usize {
    if input.rows_read == 0 {
        return 100;
    }
    input.paired.saturating_mul(100) / input.rows_read
}

const fn eof_of(input: &GapInput, side: Side) -> bool {
    match side {
        Side::Left => input.eof.0,
        Side::Right => input.eof.1,
    }
}

/// 两块里**找不到接续点**时，该把哪一侧再读一次（`None` = 别读了，直接硬拼）。
///
/// 注意方向与 [`judge`] **相反**：这里滑**长**的那侧。
///
/// 理由：接续点只在两侧**尾部**找；找不到说明至少有一侧的尾部是"对方没有的内容"，
/// 而对方没有的那一侧 `pending` 必然更长。短的那侧尾部全是双方都有的行，再读只是
/// 把窗口往前挪，挪出来还是同样的行；**长的那侧**读一次才会把窗口推过那段独有的行。
/// （B 仓 2026-11-13 用单测纠正过方向。）
///
/// `pending` 是两侧尚未配上对的尾行数，`eof` 是"这一侧已经到文件尾了吗"，
/// `fetched` 是"这一次请求已经为它读过一次了吗"。
pub fn slide_on_anchor_miss(pending: (usize, usize), eof: (bool, bool), fetched: bool) -> Option<Side> {
    if fetched {
        return None;
    }
    match (eof.0, eof.1) {
        (true, true) => None,
        (true, false) => Some(Side::Right),
        (false, true) => Some(Side::Left),
        (false, false) => {
            // 长的那个尾部才可能"推过去"；一样长就定死左侧。
            if pending.0 >= pending.1 {
                Some(Side::Left)
            } else {
                Some(Side::Right)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(
        want: usize,
        paired: usize,
        pending: (usize, usize),
        eof: (bool, bool),
        fetches: u8,
    ) -> GapInput {
        // 默认"读入的行数 = 想要的行数"，即配对率 100%（正常情况）。
        GapInput {
            want,
            paired,
            pending,
            eof,
            rows_read: want,
            pos: Pos::Tail,
            fetches,
        }
    }

    fn input_rows(want: usize, paired: usize, rows_read: usize, fetches: u8) -> GapInput {
        GapInput {
            want,
            paired,
            pending: (0, 10),
            eof: (false, false),
            rows_read,
            pos: Pos::Tail,
            fetches,
        }
    }

    #[test]
    fn enough_when_already_paired() {
        let a = judge(&input(1000, 1000, (0, 0), (false, false), 0));
        assert_eq!(a, GapAction::Enough);
        // 配够了就不该再读，哪怕两侧都还有内容。
        let b = judge(&input(1000, 1200, (50, 50), (false, false), 0));
        assert_eq!(b, GapAction::Enough);
    }

    #[test]
    fn stops_after_two_fetches_even_if_still_short() {
        let a = judge(&input(1000, 600, (10, 0), (false, false), MAX_FETCHES));
        assert_eq!(a, GapAction::Stop(StopReason::FetchLimit));
    }

    #[test]
    fn fetches_the_side_that_is_behind() {
        // 左侧积压多（超前）→ 右侧落后 → 读右。
        let a = judge(&input(1000, 600, (40, 5), (false, false), 0));
        assert_eq!(a, GapAction::Fetch(Side::Right));
        // 右侧积压多 → 读左。
        let b = judge(&input(1000, 600, (5, 40), (false, false), 0));
        assert_eq!(b, GapAction::Fetch(Side::Left));
        // 相等 → 定死左侧（免得两侧来回抖）。
        let c = judge(&input(1000, 600, (10, 10), (false, false), 0));
        assert_eq!(c, GapAction::Fetch(Side::Left));
    }

    #[test]
    fn falls_back_to_the_other_side_at_boundary() {
        // 该读右侧，但右侧已到文件尾 → 读左侧。
        let a = judge(&input(1000, 600, (40, 5), (false, true), 0));
        assert_eq!(a, GapAction::Fetch(Side::Left));
        // 两侧都到边界 → 停。
        let b = judge(&input(1000, 600, (40, 5), (true, true), 0));
        assert_eq!(b, GapAction::Stop(StopReason::AtBoundary));
    }

    /// 读了一块、一行都没配上 → 配对率 0%，判定"滑一块"（不是干读下一块）。
    #[test]
    fn nothing_paired_triggers_a_slide() {
        let a = judge(&input(1000, 0, (0, 0), (false, false), 0));
        assert_eq!(
            a,
            GapAction::Slide {
                side: Side::Left,
                dir: Dir::TowardTail
            }
        );
    }

    /// 方向按"已对齐的行落在块的哪一段"：块头往头滑，块尾往尾滑。
    #[test]
    fn slide_direction_follows_position() {
        let mut head = input(1000, 200, (0, 10), (false, false), 0);
        head.rows_read = 4000; // 5%
        head.pos = Pos::Head;
        assert_eq!(
            judge(&head),
            GapAction::Slide {
                side: Side::Left,
                dir: Dir::TowardHead
            }
        );

        let mut tail = head;
        tail.pos = Pos::Tail;
        assert_eq!(
            judge(&tail),
            GapAction::Slide {
                side: Side::Left,
                dir: Dir::TowardTail
            }
        );

        // 块中按向尾（不往回翻）。
        let mut mid = head;
        mid.pos = Pos::Middle;
        assert_eq!(
            judge(&mid),
            GapAction::Slide {
                side: Side::Left,
                dir: Dir::TowardTail
            }
        );
    }

    /// `slide_on_anchor_miss` 与 `judge` **方向相反**：这里滑长的。
    #[test]
    fn anchor_miss_slides_the_longer_side_not_the_shorter() {
        // 左侧 pending 更长 → 滑左。
        assert_eq!(
            slide_on_anchor_miss((40, 5), (false, false), false),
            Some(Side::Left)
        );
        assert_eq!(
            slide_on_anchor_miss((5, 40), (false, false), false),
            Some(Side::Right)
        );
        // 一样长定死左侧。
        assert_eq!(
            slide_on_anchor_miss((10, 10), (false, false), false),
            Some(Side::Left)
        );
        // 已经读过一次 → 不再滑。
        assert_eq!(slide_on_anchor_miss((40, 5), (false, false), true), None);
        // 一侧到边界 → 只能滑另一侧。
        assert_eq!(
            slide_on_anchor_miss((40, 5), (true, false), false),
            Some(Side::Right)
        );
        // 两侧都到 → 硬拼。
        assert_eq!(slide_on_anchor_miss((40, 5), (true, true), false), None);
    }

    /// 配对率低于 20%~30% → 滑一块；正常就不滑。
    #[test]
    fn low_pair_rate_slides_normal_rate_fetches() {
        // 读 4000 行只配出 200 条（5%）→ 滑。
        let low = judge(&input_rows(1000, 200, 4000, 0));
        assert!(matches!(low, GapAction::Slide { .. }));

        // 读 4000 行配出 900 条（22.5%）→ 仍低于 30%，滑。
        let mid = judge(&input_rows(1000, 900, 4000, 0));
        assert!(matches!(mid, GapAction::Slide { .. }));

        // 读 2000 行配出 900 条（45%）→ 高于 30%，正常读下一块。
        let ok = judge(&input_rows(1000, 900, 2000, 0));
        assert_eq!(ok, GapAction::Fetch(Side::Left));
    }

    /// 还没读过（rows_read=0）时配对率按 100% 算，走正常读取。
    #[test]
    fn nothing_read_yet_counts_as_healthy() {
        let a = judge(&input_rows(1000, 0, 0, 0));
        assert_eq!(a, GapAction::Fetch(Side::Left));
    }
}
