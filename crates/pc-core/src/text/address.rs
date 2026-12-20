//! 地址：`X%-Y-Z` —— **超大文件的"你在哪"**。
//!
//! ## 为什么不是全文行号
//!
//! 10 GB 的文件有上亿行，全文行号是 9~10 位数（`第 123456789 行`）。人记不住，
//! 说出来也没法核对，等于没给位置。
//!
//! ## 档必须是**整数个块**（2026-11-20 搭档定）
//!
//! 块是严格均匀的 5 MB——前面所有功夫（对齐读、跳读、相位）都是为了"定位可预期、
//! 可复现"。那么地址的"档"也必须落在块上，否则永远带着零头：
//!
//! ```text
//! ✗ 按字节切档：10 GiB 的 1% = 102.4 MiB = 20.48 块 → Y 会冒出 21，
//!   而且档起点不在块边界上，靠近边界的两个块会撞出同一个 Y（实测过）。
//! ✓ 按块切档：一档 = ⌈总块数 / 100⌉ 个块（整数）→
//!   10 GB / 5 MB = 2000 块 → 一档正好 20 块，Y ∈ 1..20，一档不剩零头。
//! ```
//!
//! ```text
//! 37%-7-8
//! │   │ └── Z：这一块内的第 8 行   （块内序号，恒可知）
//! │   └──── Y：这一档内的第 7 块   （档内序号，1 起）
//! └──────── X：第 37 档           （一档 = 整数个块）
//! ```
//!
//! ## "准不准"不是重点，"能不能复现"才是
//!
//! X% 是**块组的序号**推出来的，不一定等于"到那个字节恰好百分之几"（差不到一档）。
//! 这没关系：用户要的是**把这个值给别人，对方在另一台电脑上能定位到同一处**。
//! 所以口径只有一条硬要求——**同一个地址必须只对应一个块，反过来也只出这一个地址**
//! （`of` 与 `block_of` 严格互逆，见测试）。
//!
//! ## 为什么 Z 用块内序号
//!
//! 1. **小**：一块（5 MB）里几万行，Z 至多 5 位数，常在一屏内；
//! 2. **一定知道**：块读进来了，块内第几行就是数组下标，**不需要块表**；
//!    用全文行号就得知道"这一块之前有多少行"，那要扫过才有。

/// 一档装几个块（整数）。`⌈总块数/100⌉`，至少 1。
///
/// 取 ceil 而不是 floor：floor 会让总块数略多于 100×N 时档数超过 100
/// （2048 块 → 每档 20 块 → 会走到第 102 档），X 就不是"百分比"了。
pub fn band_blocks(total_blocks: u64) -> u64 {
    total_blocks.div_ceil(100).max(1)
}

/// 地址三段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Address {
    /// 全文定位（0~99）：`块号 / 总块数`——**与 `block` 解耦**，只回答"大致在哪"。
    ///
    /// 解耦的意思：它不由 `block`（第二段）推出来，也不参与第二段的计算。
    /// 用户看它估位置，看第二段找确切的那一块。
    pub percent: u32,
    /// **全文第几块**（1 起，单调）。
    ///
    /// 早先是"档内第几块"（`block % 每档块数 + 1`）：块数 ≤ 100 时每档就是一块，
    /// 这一位恒等于 1，滚到哪儿都不变——地址等于只有两段（2026-12-04 实报）。
    pub block: u64,
    /// 这一块内的第几行，**1 起**（**块内**号，不是文件行号）。
    ///
    /// 它由**驻留文本行表**决定（每读一块换一次），所以与 `block` 天然绑定：
    /// `(block, line_in_block)` 才是完整的坐标。
    pub line_in_block: u64,
}

impl Address {
    /// 按 `X%-Y-Z` 拼出来（界面与 dump 共用同一份，别各自拼）。
    pub fn format(&self) -> String {
        format!("{}%-{}-{}", self.percent, self.block, self.line_in_block)
    }
}

/// 由**地址坐标** `(y, z)`（都 1 起，载入模块给的）拼出地址。
///
/// 这里**只算百分比**（全文定位），`y` / `z` 原样带走——不在这一层做 ±1，
/// 也不在这里推块号（推就多一个写者，迟早与载入模块数的对不上）。
pub fn of(total_blocks: u64, y: u64, z: u64) -> Address {
    let block = y.saturating_sub(1);
    let _ = block;
    // 百分比 = 块号占全文的比（0~99）。与第二段**各算各的**：它只回答"大致在哪"。
    let percent = if total_blocks == 0 {
        0
    } else {
        ((block * 100) / total_blocks).min(99) as u32
    };
    Address {
        percent,
        block: y,
        line_in_block: z,
    }
}

/// 与 [`of`] 相同，但百分比**由调用方给**（分块页按字节算：与滚动条同一把尺子）。
///
/// 为什么不让 `of` 自己算：它只有 `(总块数, y, z)`，块内没有字节信息——按块号算出来的
/// 百分比是"整块跳变"的（3 块文件里第 2 块恒为 33%），块内拖动看不出过渡。
pub fn of_percent(y: u64, z: u64, percent: u32) -> Address {
    Address {
        percent: percent.min(99),
        block: y,
        line_in_block: z,
    }
}

/// 把"用户输入的目标"换算成**全局块号**（[`of`] 的逆运算）。
///
/// 与 `of` 严格互逆：`of` 拼出来的地址喂回这里，得到的还是同一个块。
/// 对不上就会出现"显示 37%-7-8，输入 37%-7-8 却跳到别处"——那种错用户会觉得见了鬼。
pub fn block_of(total_blocks: u64, target: Target) -> u64 {
    let per = band_blocks(total_blocks);
    let block = match target {
        // 只给了百分比：跳到这一档的**开头**。
        Target::Percent(p) => p as u64 * per,
        // 给了块号：**全文块号**（1 起），百分比只是旁注、不参与换算。
        Target::Block { block, .. } => block.saturating_sub(1),
        Target::Line { block, .. } => block.saturating_sub(1),
    };
    block.min(total_blocks.saturating_sub(1))
}

/// 行在块内的序号（`Target::Line` 才有；其余给 0）。
pub fn line_of(target: Target) -> u64 {
    match target {
        Target::Line { line_in_block, .. } => line_in_block.saturating_sub(1),
        _ => 0,
    }
}

/// 显示用投影：**同一个位置，两种写法**。
///
/// 内部只有一个自然序数（`seq`，0 起、严格递增）；下面是它的两种投影：
///
/// | 模式 | 投影 | 为什么 |
/// |---|---|---|
/// | 整篇载入 | `整数`（`seq+1`）**或** `X%-Y-Z` | 全文都在内存里，行号是真的 |
/// | 分块载入 | **只能** `X%-Y-Z` | 整数要"前面一共多少行"，扫过全文才有 |
///
/// 分块模式**不许**给整数：给了就是猜，猜出来的行号用户会当成事实
/// （2026-11-20 搭档：能复现的地址才算地址）。
pub enum Shown {
    /// `第 1234567 行`
    Integer(u64),
    /// `37%-7-8`
    Segments(String),
}

/// 投影成"给人看的地址"。
///
/// - `seq`：自然序数（0 起）；
/// - `total_blocks`：总块数；`y` / `z`：地址坐标（全文块号、块内行号，都 1 起）；
/// - `whole`：这份文件是不是**一次性完整载入**的。
pub fn shown(seq: u64, total_blocks: u64, y: u64, z: u64, whole: bool) -> Shown {
    if whole {
        Shown::Integer(seq + 1)
    } else {
        Shown::Segments(of(total_blocks, y, z).format())
    }
}

/// 用户输入的目标（三种粒度：只给百分比 / 到块 / 到行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// `37%`：这一档的**开头**（该档的第 1 块、第 1 行）。
    Percent(u32),
    /// `37%-7`：**全文第 7 块**的开头。
    ///
    /// `percent` 只是旁注：用户抄地址时连着 `%` 一起抄，解析时容忍它，但不参与
    /// 换算——位置由块号唯一决定（与显示侧"x% 与 y 解耦"同一条口径）。
    Block { percent: u32, block: u64 },
    /// `37%-7-8`：全文第 7 块的第 8 行。
    Line {
        percent: u32,
        block: u64,
        line_in_block: u64,
    },
}

/// 地址解析失败的原因。**每一种都要能对用户说一句话**（不静默）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// 空输入
    Empty,
    /// 百分比不是 0~100 的整数
    Percent,
    /// 段数不对（最多三段）
    Shape,
    /// 块号或行号不是正整数
    Number,
}

/// 解析 `37%` / `37%-7` / `37%-7-8`。
///
/// 宽容之处：允许首尾空格、允许全角 `％` 与全角连字符 `－`（中文输入法下极常见）、
/// 允许 `37 %- 7` 这种带空格的写法——这些都不该让用户重打一遍。
///
/// 严格之处：段数超过 3、百分比超过 100、块号/行号为 0 或非数字，**一律报错**：
/// 猜一个"大概位置"比拒绝更坏——用户会以为跳对了。
pub fn parse(input: &str) -> Result<Target, ParseError> {
    let s = input.trim();
    if s.is_empty() {
        return Err(ParseError::Empty);
    }
    // 全角 → 半角（只处理这两个真正会碰到的字符）
    let s: String = s
        .chars()
        .map(|c| match c {
            '％' => '%',
            '－' => '-',
            _ => c,
        })
        .collect();
    let mut parts = s.split('-');
    let head = parts.next().unwrap_or("").trim();
    let pct_str = head.strip_suffix('%').ok_or(ParseError::Percent)?.trim();
    let percent: u32 = pct_str.parse().map_err(|_| ParseError::Percent)?;
    if percent > 100 {
        return Err(ParseError::Percent);
    }
    let rest: Vec<&str> = parts.map(|p| p.trim()).collect();
    match rest.as_slice() {
        [] => Ok(Target::Percent(percent)),
        [b] => Ok(Target::Block {
            percent,
            block: positive(b)?,
        }),
        [b, l] => Ok(Target::Line {
            percent,
            block: positive(b)?,
            line_in_block: positive(l)?,
        }),
        _ => Err(ParseError::Shape),
    }
}

fn positive(s: &str) -> Result<u64, ParseError> {
    let n: u64 = s.parse().map_err(|_| ParseError::Number)?;
    if n == 0 {
        return Err(ParseError::Number); // 块号与行号都是 1 起
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 基准例子：2000 块，**全文第 747 块**（= 0 起的 746）的第 8 行。
    ///
    /// `x%` = 746/2000 = 37%（全文定位）；`y`/`z` 是载入模块给的坐标，原样带走。
    #[test]
    fn segments_carry_global_block_and_block_local_line() {
        assert_eq!(band_blocks(2000), 20);
        let a = of(2000, 747, 8);
        assert_eq!(a.percent, 37);
        assert_eq!(a.block, 747, "全文第 747 块（1 起）");
        assert_eq!(a.line_in_block, 8);
        assert_eq!(a.format(), "37%-747-8");
    }

    /// 每档块数取 ceil：2048 块 → 21 块/档，档数不会超过 100。
    #[test]
    fn band_count_never_exceeds_one_hundred() {
        for total in [0u64, 1, 62, 99, 100, 101, 2000, 2048, 200_000] {
            let per = band_blocks(total);
            assert!(per >= 1, "总块数 {total} 算出每档 {per} 块");
            if total > 0 {
                let x = of(total, total, 1).percent;
                assert!(x <= 99, "总块数 {total} 的最后一档算成 {x}%");
            }
        }
    }

    /// **块号全文连续**：块 0..19 的 Y 是 1..20（不再"每档从 1 重来"）；
    /// 百分比每 20 块进一格——两者**各算各的**。
    #[test]
    fn block_number_is_global_and_consecutive() {
        for b in 0u64..20 {
            let a = of(2000, b + 1, 1);
            assert_eq!(a.block, b + 1, "第 {b} 块的 Y 应是 {}", b + 1);
            assert_eq!(a.percent, 0);
        }
        let a = of(2000, 21, 1);
        assert_eq!((a.percent, a.block), (1, 21), "第 20 块：百分比进位，块号继续数");
    }

    /// **严格互逆**：`of` 算出的地址喂回 `block_of`，还是同一个块。
    ///
    /// 这是整个地址口径唯一的硬要求——用户把这个值报给别人，
    /// 对方要能定位到同一处（搭档 2026-11-20 的原话）。
    #[test]
    fn address_round_trips_through_block_of() {
        for total in [62u64, 2000, 2048] {
            let per = band_blocks(total);
            let mut blocks: Vec<u64> = vec![0, 1, per - 1, per, per + 1];
            blocks.push(total - 1);
            blocks.push(total / 2);
            for block in blocks.into_iter().filter(|b| *b < total) {
                let a = of(total, block + 1, 4);
                let target = parse(&a.format()).expect("自己拼的地址必须能解析");
                assert_eq!(
                    block_of(total, target),
                    block,
                    "总块数 {total}：地址 {} 反算成了另一个块",
                    a.format()
                );
                assert_eq!(line_of(target), 3, "Z 是 1 起，反算回 0 起");
            }
        }
    }

    /// 块 0 的第 1 行：`0%-1-1`。
    #[test]
    fn file_start() {
        assert_eq!(of(2000, 1, 1).format(), "0%-1-1");
    }

    /// 小块文件（62 块）：百分比按"块号占全文"算（第 5 块 → 8%），
    /// **Y 仍然是全文块号 6**——不再恒等于 1。
    #[test]
    fn small_file_still_has_a_global_block_number() {
        let a = of(62, 6, 1);
        assert_eq!(a.format(), "8%-6-1");
        assert_eq!(a.percent, 5 * 100 / 62);
    }

    /// **末块不足 5 MB**：不影响地址——X/Y 只由块号推出来，从不做"字节 ↔ 档"的除法。
    ///
    /// 末块短只让它的 Z 上限更小（块内行数少），块号 → 地址 → 块号 照样一一对应。
    #[test]
    fn short_last_block_still_maps_cleanly() {
        // 20 整块 + 一块 1234 字节 = 21 块
        let bs = 5 * 1024 * 1024u64;
        let total_bytes = bs * 20 + 1234;
        let total_blocks = total_bytes.div_ceil(bs);
        assert_eq!(total_blocks, 21);
        let last = total_blocks - 1;
        let a = of(total_blocks, last + 1, 1);
        let target = parse(&a.format()).expect("末块地址必须能解析");
        assert_eq!(block_of(total_blocks, target), last, "末块反算回自己");
        // 末块只有 1234 字节，但块号仍然是全文第 21 块 —— 地址里不含任何"字节数"
        assert_eq!(a.format(), "95%-21-1");
    }

    /// **同一个位置，两种投影**：整篇给整数行号，分块只给 `X%-Y-Z`。
    ///
    /// 分块模式**不许**给整数——那要"前面一共多少行"，扫过全文才有；猜一个数
    /// 用户会当成事实。
    #[test]
    fn projection_depends_on_mode() {
        // 2000 块、第 746 块第 4 行、自然序数 10000
        match shown(10000, 2000, 746, 3, true) {
            Shown::Integer(n) => assert_eq!(n, 10001, "整篇：整数行号（1 起）"),
            Shown::Segments(s) => panic!("整篇模式不该给三段式：{s}"),
        }
        // `y` / `z` 都 1 起：第 747 块、块内第 4 行。
        match shown(10000, 2000, 747, 4, false) {
            Shown::Segments(s) => assert_eq!(s, "37%-747-4", "分块：只有三段式"),
            Shown::Integer(n) => panic!("分块模式不许给整数行号：{n}"),
        }
    }

    /// 三种粒度都要能解析；全角与空格要宽容。
    #[test]
    fn parses_three_granularities() {
        assert_eq!(parse("37%"), Ok(Target::Percent(37)));
        assert_eq!(
            parse("37%-7"),
            Ok(Target::Block {
                percent: 37,
                block: 7
            })
        );
        assert_eq!(
            parse(" 37％－ 7 - 8 "),
            Ok(Target::Line {
                percent: 37,
                block: 7,
                line_in_block: 8
            })
        );
    }

    /// 不合法的一律**报错**，不猜一个"大概位置"。
    #[test]
    fn rejects_bad_input() {
        assert_eq!(parse(""), Err(ParseError::Empty));
        assert_eq!(parse("37"), Err(ParseError::Percent), "没写百分号");
        assert_eq!(parse("101%"), Err(ParseError::Percent));
        assert_eq!(parse("37%-0"), Err(ParseError::Number), "块号 1 起");
        assert_eq!(parse("37%-7-0"), Err(ParseError::Number));
        assert_eq!(parse("37%-a"), Err(ParseError::Number));
        assert_eq!(parse("37%-7-8-9"), Err(ParseError::Shape));
    }

    /// 只给百分比时落到**该档第一块**；给了块号则按**全文块号**算（百分比只是旁注）。
    #[test]
    fn percent_lands_on_band_start_and_block_is_global() {
        assert_eq!(block_of(2000, Target::Percent(37)), 740);
        assert_eq!(block_of(2000, Target::Block { percent: 37, block: 1 }), 0);
        assert_eq!(block_of(2000, Target::Block { percent: 37, block: 747 }), 746);
        // 百分比写错也不影响落点：位置由块号唯一决定。
        assert_eq!(block_of(2000, Target::Block { percent: 0, block: 747 }), 746);
    }
}
