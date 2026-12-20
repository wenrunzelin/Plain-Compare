//! **保存的执行形状**（文件模块内部的功能块；纯逻辑，不做 IO）。
//!
//! 一件保存拆成三步，这里只负责中间一步：
//!
//! 1. **算形状**：`EditPlan::save_shape(total)` —— 稀疏还是整篇（按行数占比，见
//!    [`WHOLE_REWRITE_PCT`](crate::text::contract::WHOLE_REWRITE_PCT)）；
//! 2. **生成流块**：本模块 [`plan`] —— 把稀疏计划摊成"按文件顺序的一串块"，
//!    未改区间就是 [`Chunk::Kept`]（按地址给范围，**不带文本**）；
//! 3. **落盘**：按块顺序"读源 → 写目标"（文件模块自己的 IO 块，还没搬进 core）。
//!
//! 为什么先生成"块"再落盘：块是**可测的纯数据**——不用打开文件就能断言
//! "该搬哪几段、该写哪几行"；落盘那层只做顺序读写，出错也只能是 IO 错。
//!
//! ## 两条不变量（本身是判据）
//!
//! - 块**完整覆盖** `1..=total`：每个原行恰好出现在一个块里（`Kept` 范围或 `Replace`），
//!   或按 `Delete` 被跳过；插入块挂在锚之后；
//! - 块**按顺序**：`Kept` 的 `from` 递增、`Replace` 的 `at` 递增，天然可一遍流式写。

use crate::eol::Eol;
use crate::text::contract::{Addr, EditPlan, LineOp, RegionMode, RegionShape, RowRange};

/// 一个流块。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chunk {
    /// **原样搬**：`[from, to]`（含各自行尾），按 `origin` 读源字节，不解码。
    Kept { from: Addr, to: Addr },
    /// **替换一行**：写新文本，行尾沿用原行（原行尾由文件模块按地址取）。
    Replace { at: Addr, text: String },
    /// **插入**：写在这些行之后（`None` = 文件头），行尾显式给出。
    Insert {
        at: Option<Addr>,
        texts: Vec<String>,
        eol: Eol,
    },
}

/// 把计划摊成按文件顺序的块序列。
///
/// - `total` 是**原文件**行数（不是编辑后的）；
/// - 整篇重写也走这里：块的形状一样，区别只在落盘策略（写临时文件再替换，
///   避免在同一文件里大量 seek/局部覆盖）。
pub fn plan(plan: &EditPlan, total: u32) -> Vec<Chunk> {
    plan_range(
        plan,
        RowRange {
            from: Addr::line(1),
            to: Addr::line(total),
        },
    )
}

/// 只处理 `range` 这一段（真空段不进来）。
pub fn plan_range(plan: &EditPlan, range: RowRange) -> Vec<Chunk> {
    let mut out: Vec<Chunk> = Vec::new();
    let mut kept_from: Option<u32> = None;

    let mut close_kept = |out: &mut Vec<Chunk>, from: Option<u32>, to: u32| {
        if let Some(f) = from {
            if to >= f {
                out.push(Chunk::Kept {
                    from: Addr::line(f),
                    to: Addr::line(to),
                });
            }
        }
    };

    for z in range.from.z..=range.to.z {
        let at = Addr::line(z);
        let mut replaced: Option<&str> = None;
        let mut deleted = false;
        let mut inserts: Vec<&Vec<String>> = Vec::new();
        let mut insert_eol = Eol::Lf;

        // 同一地址可能同时有 InsertAfter 与 Replace：先处理行本身，再把插入挂上去。
        for op in &plan.ops {
            match op {
                LineOp::Replace { at: a, text } if *a == at => replaced = Some(text.as_str()),
                LineOp::Delete { at: a } if *a == at => deleted = true,
                LineOp::InsertAfter { at: Some(a), texts, eol } if *a == at => {
                    inserts.push(texts);
                    insert_eol = *eol;
                }
                _ => {}
            }
        }

        if deleted {
            close_kept(&mut out, kept_from.take(), z.saturating_sub(1));
        } else if let Some(text) = replaced {
            close_kept(&mut out, kept_from.take(), z.saturating_sub(1));
            out.push(Chunk::Replace {
                at,
                text: text.to_string(),
            });
        } else {
            if kept_from.is_none() {
                kept_from = Some(z);
            }
            // 插入挂在**这一行之后**：先把这一段原样搬收尾（含本行），再写插入行，
            // 否则块序会变成"插入在前、锚行在后"。
            if !inserts.is_empty() {
                close_kept(&mut out, kept_from.take(), z);
            }
        }

        for texts in inserts {
            out.push(Chunk::Insert {
                at: Some(at),
                texts: texts.clone(),
                eol: insert_eol,
            });
        }
    }
    close_kept(&mut out, kept_from.take(), range.to.z);

    // 文件头的插入（`at = None`）。
    for op in &plan.ops {
        if let LineOp::InsertAfter {
            at: None,
            texts,
            eol,
        } = op
        {
            out.insert(
                0,
                Chunk::Insert {
                    at: None,
                    texts: texts.clone(),
                    eol: *eol,
                },
            );
        }
    }
    out
}

/// 一个段：判定 + 段内块序列。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Region {
    pub shape: RegionShape,
    pub chunks: Vec<Chunk>,
}

/// **按段**切开：真空段只有一个 `Kept`；编辑段按 [`plan_range`] 摊块。
///
/// 落盘方按 `shape.mode` 决定怎么写：
/// `Copy` 直接搬；`Sparse` 逐块搬/写；`Buffered` 读进来拼完一次性写。
pub fn regions(plan: &EditPlan, total: u32) -> Vec<Region> {
    plan.save_shape(total)
        .regions
        .into_iter()
        .map(|shape| {
            let chunks = if shape.mode == RegionMode::Copy {
                vec![Chunk::Kept {
                    from: shape.range.from,
                    to: shape.range.to,
                }]
            } else {
                plan_range(plan, shape.range)
            };
            Region { shape, chunks }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 找出"有编辑的那一段"的形态（其余都是真空 `Copy`）。
    fn edit_mode(sh: &crate::text::contract::SaveShape) -> RegionMode {
        sh.regions
            .iter()
            .find(|r| r.mode != RegionMode::Copy)
            .map(|r| r.mode)
            .expect("至少有一段编辑区")
    }

    fn replace(z: u32, t: &str) -> LineOp {
        LineOp::Replace {
            at: Addr::line(z),
            text: t.to_string(),
        }
    }

    /// 改中间一行：前面一段原样搬、这一行替换、后面一段原样搬。
    #[test]
    fn one_replace_splits_into_three_chunks() {
        let p = EditPlan {
            base_rev: 1,
            ops: vec![replace(2, "B")], regions: Vec::new(),
        };
        assert_eq!(
            plan(&p, 3),
            vec![
                Chunk::Kept {
                    from: Addr::line(1),
                    to: Addr::line(1)
                },
                Chunk::Replace {
                    at: Addr::line(2),
                    text: "B".into()
                },
                Chunk::Kept {
                    from: Addr::line(3),
                    to: Addr::line(3)
                },
            ]
        );
        // 只改一行：无论占比多高都走稀疏（缓冲一次要读整段，反而更贵）。
        assert_eq!(edit_mode(&p.save_shape(3)), RegionMode::Sparse);
        // 四行成片地改（占 4/5 = 80%）才值得整段重写。
        let mut q = EditPlan {
            base_rev: 1,
            regions: Vec::new(),
            ops: (1..=4).map(|z| replace(z, "x")).collect(),
        };
        q.ops.push(replace(4, "y"));
        assert_eq!(edit_mode(&q.save_shape(5)), RegionMode::Buffered);
    }

    /// 删一行：不留 `Kept` 空段。
    #[test]
    fn delete_skips_without_empty_kept() {
        let p = EditPlan {
            base_rev: 1,
            ops: vec![LineOp::Delete { at: Addr::line(1) }], regions: Vec::new(),
        };
        assert_eq!(
            plan(&p, 2),
            vec![Chunk::Kept {
                from: Addr::line(2),
                to: Addr::line(2)
            }]
        );
    }

    /// 插入挂在锚**之后**：锚行先搬，插入行随后，再接下一行。
    ///
    /// 顺序写出来是 `行1 → x → 行2`，所以块序必须是
    /// `Kept{1..1} / Insert / Kept{2..2}`——不能把 `Kept` 先合到 `1..2` 再插，
    /// 那会把 `x` 排到第 2 行后面。
    #[test]
    fn insert_follows_its_anchor() {
        let p = EditPlan {
            base_rev: 1,
            regions: Vec::new(),
            ops: vec![LineOp::InsertAfter {
                at: Some(Addr::line(1)),
                texts: vec!["x".into()],
                eol: Eol::Lf,
            }],
        };
        assert_eq!(
            plan(&p, 2),
            vec![
                Chunk::Kept {
                    from: Addr::line(1),
                    to: Addr::line(1)
                },
                Chunk::Insert {
                    at: Some(Addr::line(1)),
                    texts: vec!["x".into()],
                    eol: Eol::Lf
                },
                Chunk::Kept {
                    from: Addr::line(2),
                    to: Addr::line(2)
                },
            ]
        );
    }

    /// 文件头插入：`Insert { at: None }` 必须排在所有块之前。
    #[test]
    fn insert_at_head_comes_first() {
        let p = EditPlan {
            base_rev: 1,
            regions: Vec::new(),
            ops: vec![LineOp::InsertAfter {
                at: None,
                texts: vec!["h".into()],
                eol: Eol::Lf,
            }],
        };
        assert_eq!(
            plan(&p, 1),
            vec![
                Chunk::Insert {
                    at: None,
                    texts: vec!["h".into()],
                    eol: Eol::Lf
                },
                Chunk::Kept {
                    from: Addr::line(1),
                    to: Addr::line(1)
                },
            ]
        );
    }

    /// **真空段不组装**：两次编辑相隔 1000 行，中间那段只出一个 `Kept`。
    #[test]
    fn long_quiet_run_is_one_kept_region() {
        let p = EditPlan {
            base_rev: 1,
            regions: Vec::new(),
            ops: vec![replace(1, "A"), replace(1001, "B")],
        };
        let rs = regions(&p, 1001);
        assert_eq!(rs.len(), 3, "编辑段 / 真空段 / 编辑段");
        assert_eq!(rs[1].shape.mode, RegionMode::Copy);
        assert_eq!(rs[1].shape.range.rows(), 999);
        assert_eq!(
            rs[1].chunks,
            vec![Chunk::Kept {
                from: Addr::line(2),
                to: Addr::line(1000)
            }],
            "真空段只有一个 Kept，不进内存"
        );
    }

    /// **密集段整段重写**：200 行里改 80 行（40% ≥ 1/3）→ `Buffered`。
    #[test]
    fn dense_region_is_buffered() {
        let ops: Vec<LineOp> = (1..=80).map(|z| replace(z, "x")).collect();
        let p = EditPlan {
            base_rev: 1,
            regions: Vec::new(),
            ops,
        };
        let sh = p.save_shape(200);
        assert_eq!(sh.regions[0].mode, RegionMode::Buffered);
        assert_eq!(sh.regions[0].dirty, 80);
        assert!(!sh.is_quiet());
    }

    /// **超上限退回稀疏**：5000 行全脏，缓冲整段会占内存。
    #[test]
    fn huge_dense_region_falls_back_to_sparse() {
        let ops: Vec<LineOp> = (1..=5000).map(|z| replace(z, "x")).collect();
        let p = EditPlan {
            base_rev: 1,
            regions: Vec::new(),
            ops,
        };
        let sh = p.save_shape(5000);
        assert_eq!(sh.regions.len(), 1);
        assert_eq!(sh.regions[0].mode, RegionMode::Sparse);
    }

    /// 空计划（没改任何行）：整段原样搬，真空。
    #[test]
    fn empty_plan_keeps_everything() {
        let p = EditPlan {
            base_rev: 1,
            ops: vec![], regions: Vec::new(),
        };
        assert_eq!(
            plan(&p, 2),
            vec![Chunk::Kept {
                from: Addr::line(1),
                to: Addr::line(2)
            }]
        );
        assert!(p.save_shape(2).is_quiet(), "没编辑 → 全真空");
    }
}
