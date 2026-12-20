//! 回车（拆行）的**决策树**——纯函数，不碰视图、不碰编辑器。
//!
//! 口径（搭档 2026-12-06）：
//!
//! - **前提**：同一时刻只有一栏在编辑，另一栏只配合；对齐模块是最优解，
//!   所以"目标行与对面那行匹配"或"对面是缺行"这两种情形，编辑**不改变已有匹配**。
//!   只有目标行本侧**上下有缺行**时才可能变。
//! - **先定 a，再定 b**：a 是前半、b 是后半。先按 a 落位；b 再从 a 的**后继**往下找。
//!   顺序反了会拼出"好你"这种串行错位，不是排版问题，是数据错。
//! - **匹配** = [`same_text`]（与对齐模块同一个指纹，一次只比一对）。
//!
//! 这里只产出"计划"，由视图层按 [`PlanOp`] 落地（对齐表 + 两栏行表 + 撤销 + 日志）。
//! 计划里的下标都是**窗口原始下标**；同一份计划里最多两处插入，**从后往前**执行即不漂。

use super::{same_text, AlignOptions};

/// 窗口里的一格：**本侧**与**对侧**各有没有内容（`None` = 缺行）。
///
/// 注意"本侧"是编辑的那一栏，不是屏幕左右——栏会交换，这一层不认左右。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub ours: Option<String>,
    pub theirs: Option<String>,
}

impl Cell {
    pub fn both(ours: &str, theirs: &str) -> Self {
        Self {
            ours: Some(ours.to_string()),
            theirs: Some(theirs.to_string()),
        }
    }
    pub fn ours_only(ours: &str) -> Self {
        Self {
            ours: Some(ours.to_string()),
            theirs: None,
        }
    }
    pub fn theirs_only(theirs: &str) -> Self {
        Self {
            ours: None,
            theirs: Some(theirs.to_string()),
        }
    }
    pub fn blank() -> Self {
        Self {
            ours: None,
            theirs: None,
        }
    }
}

/// 一步落地动作。下标都是**原始窗口下标**。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanOp {
    /// 往本侧那一格填内容（格子已经存在，不新增行）。
    FillOurs { at: usize, text: String },
    /// 把本侧那一格设为**缺行**（对侧还有内容 → 合法）。
    ClearOurs { at: usize },
    /// **保留空白行**：这一格原本是缺行、为粘贴转正成了空白行——它**不许**退回缺行。
    ///
    /// 口径（搭档 2026-12-06）：粘到缺行先把缺行变成"有内容的空白行"，之后就是普通粘贴；
    /// 若粘贴内容没有 a 行（以换行开头），这一格就**留成空白行**。
    KeepBlank { at: usize },
    /// 在 `at` **这一格之前**插入一个过渡行，并在本侧填入 `text`。
    InsertAbove { at: usize, text: String },
    /// 紧跟**上一个已落位的行**插入一行（粘贴第 3 行及以后）。
    ///
    /// 用相对位置而不是下标：插入之后原下标全漂，而这一串新行**在窗口里本来就不存在**，
    /// 除了"接在上一条后面"没有别的坐标可用。
    InsertAfterPrev { text: String },
}

/// 回车拆一行的完整计划。
///
/// `at` = 目标行（光标所在、本侧有内容）；`a` = 前半，`b` = 后半。
pub fn plan_enter_split(
    cells: &[Cell],
    at: usize,
    a: &str,
    b: &str,
    opt: &AlignOptions,
) -> Vec<PlanOp> {
    // 回车就是"粘两行"：`parts = [a, b]`。**只有一份实现**——分两套迟早对不上。
    plan_paste(cells, at, &[a.to_string(), b.to_string()], opt)
}

/// **粘贴（行间）**：一串待落位的行 `parts`。
///
/// 回车是它的**特例**：`parts = [a, b]`（目标行被切成两半）；粘贴可能 3 行、5 行……
/// 第一行（头）与目标行的处理跟回车**完全一样**（P1/P2/P3），后面的每一行都按
/// "从上一行的后继起、在连续缺行里逐一比；命中就占那一格，否则紧跟上一行插一行"。
///
/// `parts.len() == 1` 是**行内编辑**，不该进这里（调用方先判）。
pub fn plan_paste(
    cells: &[Cell],
    at: usize,
    parts: &[String],
    opt: &AlignOptions,
) -> Vec<PlanOp> {
    let mut ops = Vec::new();
    if parts.is_empty() {
        return ops;
    }
    let Some(target) = cells.get(at) else {
        return ops;
    };
    let head = &parts[0];
    let theirs = target.theirs.as_deref();

    // 本侧状态（模拟用）：P3 会让位成缺行，占缺行会把它填上。
    let mut ours: Vec<Option<String>> = cells.iter().map(|c| c.ours.clone()).collect();

    // **缺行目标先转正**：粘到缺行时这一格要先成为"有内容的空白行"，
    // 之后按普通粘贴处理（它不再是缺行，让位也不许退回缺行）。
    let promoted = target.ours.is_none() && theirs.is_some();
    if promoted {
        ops.push(PlanOp::KeepBlank { at });
        // **转正过来的格子 + 粘贴内容以换行开头**（没有 a 行）：这一格就留成空白行，
        // 后面的各行接在它下面，**不要**在它上面再插一个空行。
        // （只有转正过的格子这样：普通格子 a 为空是"行首回车"，那要插空行上去。）
        if head.is_empty() {
            for part in &parts[1..] {
                ops.push(PlanOp::InsertAfterPrev { text: part.clone() });
            }
            return ops;
        }
    }

    // **头一行**：与回车同一棵树（P1 / P2 / P3）。判定只按"头 vs 对侧那行"。
    let p3 = match theirs {
        None => {
            ops.push(PlanOp::FillOurs { at, text: head.clone() });
            ours[at] = Some(head.clone());
            false
        }
        Some(t) if same_text(head, t, opt) => {
            ops.push(PlanOp::FillOurs { at, text: head.clone() });
            ours[at] = Some(head.clone());
            false
        }
        Some(_) => {
            ops.push(PlanOp::InsertAbove { at, text: head.clone() });
            true // **待让位**：等下一行来了再决定（它要是正好配得上，就不用让）
        }
    };
    // 下一行从哪儿开始扫：P1/P2 从目标行的**后继**；P3 从**目标行本身**
    // （它刚让位成缺行，对侧那行还等着配）。`None` = 已经插过新行，后面一路往后接。
    let mut next_start: Option<usize> = Some(if p3 { at } else { at + 1 });
    let mut p3_pending = p3; // 原格还没让位

    // 剩下的每一行：先在一串连续缺行里找匹配，找不到就紧跟上一行插一行。
    for part in &parts[1..] {
        let mut placed = false;
        // P3 的原格：**先试它**（对面那行还在），配不上才让位。
        if p3_pending {
            p3_pending = false;
            let t = cells[at].theirs.as_deref().unwrap_or("");
            if same_text(part, t, opt) {
                ops.push(PlanOp::FillOurs { at, text: part.clone() });
                ours[at] = Some(part.clone());
                next_start = Some(at + 1);
                placed = true;
            } else {
                // 转正过来的格子**不退回缺行**（口径：留成空白行）；普通格子才让位。
                ops.push(if promoted {
                    PlanOp::KeepBlank { at }
                } else {
                    PlanOp::ClearOurs { at }
                });
                ours[at] = if promoted { Some(String::new()) } else { None };
                next_start = Some(at + 1);
            }
        }
        if placed {
            continue;
        }
        if let Some(start) = next_start {
            let mut i = start;
            while i < cells.len() {
                if ours[i].is_some() {
                    break; // 本侧有行：别人的行，不占
                }
                if cells[i].theirs.is_none() {
                    break; // 两侧都缺（过渡行）：不是落脚点
                }
                let t = cells[i].theirs.as_deref().unwrap_or("");
                if same_text(part, t, opt) {
                    ops.push(PlanOp::FillOurs { at: i, text: part.clone() });
                    ours[i] = Some(part.clone());
                    next_start = Some(i + 1);
                    placed = true;
                    break;
                }
                i += 1;
            }
        }
        if !placed {
            ops.push(PlanOp::InsertAfterPrev { text: part.clone() });
            next_start = None;
        }
    }
    // 只有头一行（行内粘贴）却走到 P3：原格也要让位，否则本侧还占着 a 的位置。
    if p3_pending {
        ops.push(if promoted {
            PlanOp::KeepBlank { at }
        } else {
            PlanOp::ClearOurs { at }
        });
    }
    ops
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opt() -> AlignOptions {
        AlignOptions::default()
    }

    /// P1 + 后继不是缺行 → 填 a、插 b。
    #[test]
    fn p1_theirs_missing_inserts_b_below() {
        let cells = vec![Cell::ours_only("ab"), Cell::ours_only("cd")];
        let ops = plan_enter_split(&cells, 0, "a", "b", &opt());
        assert_eq!(
            ops,
            vec![
                PlanOp::FillOurs { at: 0, text: "a".into() },
                PlanOp::InsertAfterPrev { text: "b".into() },
            ]
        );
    }

    /// P1 + 下方缺行命中 → 填进那一格，不插行。
    #[test]
    fn p1_missing_below_matching_b_fills_it() {
        let cells = vec![
            Cell::ours_only("ab"),
            Cell::theirs_only("b"), // 本侧缺、对面是 "b"
        ];
        let ops = plan_enter_split(&cells, 0, "a", "b", &opt());
        assert_eq!(
            ops,
            vec![
                PlanOp::FillOurs { at: 0, text: "a".into() },
                PlanOp::FillOurs { at: 1, text: "b".into() },
            ]
        );
    }

    /// P1 + 下方有缺行但都不匹配 → 还是要插行（不占人家的格子）。
    #[test]
    fn p1_missing_below_without_match_still_inserts() {
        let cells = vec![Cell::ours_only("ab"), Cell::theirs_only("zz")];
        let ops = plan_enter_split(&cells, 0, "a", "b", &opt());
        assert_eq!(
            ops,
            vec![
                PlanOp::FillOurs { at: 0, text: "a".into() },
                PlanOp::InsertAfterPrev { text: "b".into() },
            ]
        );
    }

    /// P2：a 与对面那行相同 → 保留 a，b 往下走。
    #[test]
    fn p2_a_matches_keeps_a_and_places_b() {
        let cells = vec![Cell::both("ab", "a"), Cell::ours_only("cd")];
        let ops = plan_enter_split(&cells, 0, "a", "b", &opt());
        assert_eq!(
            ops,
            vec![
                PlanOp::FillOurs { at: 0, text: "a".into() },
                PlanOp::InsertAfterPrev { text: "b".into() },
            ]
        );
    }

    /// P3：a 配不上、b 配得上 → a 上插一行，原格换成 b。
    #[test]
    fn p3_a_missing_b_matches_puts_a_above_and_b_in_place() {
        let cells = vec![Cell::both("ab", "b")];
        let ops = plan_enter_split(&cells, 0, "a", "b", &opt());
        assert_eq!(
            ops,
            vec![
                PlanOp::InsertAbove { at: 0, text: "a".into() },
                PlanOp::FillOurs { at: 0, text: "b".into() },
            ]
        );
    }

    /// P3：a、b 都配不上 → a 上插、原格让位、b 插在原格下面。
    #[test]
    fn p3_neither_matches_pushes_a_above_and_b_below() {
        let cells = vec![Cell::both("ab", "zz")];
        let ops = plan_enter_split(&cells, 0, "a", "b", &opt());
        assert_eq!(
            ops,
            vec![
                PlanOp::InsertAbove { at: 0, text: "a".into() },
                PlanOp::ClearOurs { at: 0 },
                PlanOp::InsertAfterPrev { text: "b".into() },
            ]
        );
    }

    /// **顺序**：a 必须先落位，b 才轮到原格——不能把后半放到前半前面。
    ///
    /// 本侧 "ab" 拆成 a="a" / b="b"，对面那一行是 "b"：
    /// a 配不上 → a 插到上面；b 配得上 → 原格填 b。
    /// 如果先试 b，就会得出"原格填 b、a 无处可去"，拼出 "b a" 的顺序错位。
    #[test]
    fn a_lands_before_b_never_after() {
        let cells = vec![Cell::both("ab", "b")];
        let ops = plan_enter_split(&cells, 0, "a", "b", &opt());
        assert_eq!(
            ops,
            vec![
                PlanOp::InsertAbove { at: 0, text: "a".into() },
                PlanOp::FillOurs { at: 0, text: "b".into() },
            ],
            "a 一定在上面；b 才允许占原格"
        );
    }

    /// **b 是空行**：只能配空行，不许配到任何有字的行。
    ///
    /// 空行的指纹与"有字的行"不同（`line_key` 比原文，不剥空白），
    /// 所以"回车把行末断出一个空行"不会去占别人的格子。
    #[test]
    fn empty_b_only_matches_empty_rows() {
        // 下方缺行、对面是空行 → 命中，填进那一格（不多一行）
        let cells = vec![Cell::ours_only("abc"), Cell::theirs_only("")];
        let ops = plan_enter_split(&cells, 0, "abc", "", &opt());
        assert_eq!(
            ops,
            vec![
                PlanOp::FillOurs { at: 0, text: "abc".into() },
                PlanOp::FillOurs { at: 1, text: "".into() },
            ]
        );

        // 下方缺行、对面有字 → **不**命中，老老实实插一行
        let cells = vec![Cell::ours_only("abc"), Cell::theirs_only("xyz")];
        let ops = plan_enter_split(&cells, 0, "abc", "", &opt());
        assert_eq!(
            ops,
            vec![
                PlanOp::FillOurs { at: 0, text: "abc".into() },
                PlanOp::InsertAfterPrev { text: "".into() },
            ]
        );

        // 只有空白字符的行**不等于**空行（默认不忽略空白）
        assert!(!same_text("", "   ", &opt()), "空行只与空行相同");
        assert!(same_text("", "", &opt()));
        assert!(!same_text("", "abc", &opt()));
    }

    // ---- 粘贴（行间）：缺行的转正与"没有 a 行" ----

    /// 粘到**缺行**：这一格先转正成空白行（`KeepBlank`），再按普通粘贴走。
    #[test]
    fn paste_into_missing_promotes_first() {
        let cells = vec![
            Cell::theirs_only("opp"), // 本侧缺、对面有
            Cell::ours_only("tail"),
        ];
        let parts = vec!["x".to_string(), "y".to_string()];
        let ops = plan_paste(&cells, 0, &parts, &opt());
        assert_eq!(ops.first(), Some(&PlanOp::KeepBlank { at: 0 }), "先转正");
    }

    /// 粘贴内容**以换行开头**（没有 a 行）：那一格留成空白行，其余各行接在下面。
    #[test]
    fn paste_starting_with_newline_keeps_the_blank_row() {
        // 目标行**本身是空行**（内容 ""），粘贴内容以换行开头 → a 就是这一行自己。
        let cells = vec![Cell::ours_only(""), Cell::ours_only("tail")];
        let parts = vec!["".to_string(), "x".to_string(), "y".to_string()];
        let ops = plan_paste(&cells, 0, &parts, &opt());
        assert_eq!(
            ops,
            vec![
                PlanOp::FillOurs { at: 0, text: "".into() }, // 空行留在原地
                PlanOp::InsertAfterPrev { text: "x".into() },
                PlanOp::InsertAfterPrev { text: "y".into() },
            ],
            "空行不动，后面各行接在它下面"
        );
        // 关键：**不许**在它上面再插一个空行
        assert!(!matches!(ops.first(), Some(PlanOp::InsertAbove { .. })));
    }

    /// 缺行 + 没有 a 行：**先转正，再留成空白行**（不退回缺行）。
    #[test]
    fn missing_cell_plus_newline_paste_keeps_blank_row() {
        let cells = vec![Cell::theirs_only("opp"), Cell::ours_only("tail")];
        let parts = vec!["".to_string(), "x".to_string()];
        let ops = plan_paste(&cells, 0, &parts, &opt());
        assert_eq!(
            ops,
            vec![
                PlanOp::KeepBlank { at: 0 },
                PlanOp::InsertAfterPrev { text: "x".into() },
            ]
        );
    }

    // ---- 粘贴（行间）：parts = 头 / 中间 / 尾 ----

    /// 粘贴两行 = 回车（同一棵树）：头配得上、尾接在下面。
    #[test]
    fn paste_two_lines_is_the_enter_case() {
        let cells = vec![Cell::both("ab", "a"), Cell::ours_only("next")];
        let parts = vec!["a".to_string(), "b".to_string()];
        let ops = plan_paste(&cells, 0, &parts, &opt());
        assert_eq!(ops, plan_enter_split(&cells, 0, "a", "b", &opt()));
    }

    /// 粘贴四行：头落目标行，中间两行接在下面，尾再接到中间后面。
    #[test]
    fn paste_four_lines_chains_below_the_head() {
        let cells = vec![Cell::both("ab", "a"), Cell::ours_only("next")];
        let parts = vec![
            "a".to_string(),
            "x".to_string(),
            "y".to_string(),
            "b".to_string(),
        ];
        let ops = plan_paste(&cells, 0, &parts, &opt());
        assert_eq!(
            ops,
            vec![
                PlanOp::FillOurs { at: 0, text: "a".into() },
                // x 与下一格对侧（"next"）不同 → 接在头后面
                PlanOp::InsertAfterPrev { text: "x".into() },
                // 之后不再命中原窗口的格子，一路往后接
                PlanOp::InsertAfterPrev { text: "y".into() },
                PlanOp::InsertAfterPrev { text: "b".into() },
            ]
        );
    }

    /// 粘贴的第二行能占下方缺行 → 占那一格，后面的接在它下面。
    #[test]
    fn paste_second_line_can_take_a_missing_cell() {
        let cells = vec![
            Cell::both("ab", "a"),
            Cell::theirs_only("x"), // 本侧缺、对面 "x"
            Cell::ours_only("tail"),
        ];
        let parts = vec!["a".to_string(), "x".to_string(), "y".to_string()];
        let ops = plan_paste(&cells, 0, &parts, &opt());
        assert_eq!(
            ops,
            vec![
                PlanOp::FillOurs { at: 0, text: "a".into() },
                PlanOp::FillOurs { at: 1, text: "x".into() }, // 占缺行
                PlanOp::InsertAfterPrev { text: "y".into() },
            ]
        );
    }

    /// P3：头配不上 → 头上插；**原格让位后**，第二行可以落回原格（它对面那行还在）。
    #[test]
    fn paste_head_pushed_up_then_second_line_takes_the_target() {
        let cells = vec![Cell::both("ab", "b")];
        let parts = vec!["a".to_string(), "b".to_string()];
        let ops = plan_paste(&cells, 0, &parts, &opt());
        assert_eq!(
            ops,
            vec![
                PlanOp::InsertAbove { at: 0, text: "a".into() },
                // 第二行正好配得上原格 → **不用让位**，直接填
                PlanOp::FillOurs { at: 0, text: "b".into() },
            ]
        );
    }

    /// 遇到**两侧都缺**的过渡行就停：那不是落脚点，也不越过它去找。
    #[test]
    fn blank_cell_stops_the_search() {
        let cells = vec![Cell::ours_only("ab"), Cell::blank(), Cell::theirs_only("b")];
        let ops = plan_enter_split(&cells, 0, "a", "b", &opt());
        assert_eq!(
            ops,
            vec![
                PlanOp::FillOurs { at: 0, text: "a".into() },
                PlanOp::InsertAfterPrev { text: "b".into() },
            ]
        );
    }
}
