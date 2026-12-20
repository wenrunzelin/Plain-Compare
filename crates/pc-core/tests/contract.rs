//! **契约一致性测试**（集成测试，按外部使用者的视角跑）。
//!
//! 这里不测"某个实现算得对不对"，只测"任何声称实现契约的东西都必须满足的性质"：
//! 越界语义、上限、不可变性、计划自洽。以后 `Doc`、`FileIo` 落地时，同一套断言照着跑。

use pc_core::text::contract::{
    Addr, CompareRules, EditPlan, Kind, LineOp, Pairing, PlanErr, RegionMode, RegionShape,
    RowRange, RowText,
};
use pc_core::text::lines::Lines;

fn lines(src: &str) -> Lines {
    Lines::split(src)
}

/// `RowText` 的语义：按 `(1,z)` 取；越界 `None`（不是空串）；一窗受 `cap` 限。
#[test]
fn row_text_semantics() {
    let l = lines("a\nb\nc");
    assert_eq!(l.len(), 3);

    let r = l.row(Addr::line(2)).expect("第 2 行存在");
    assert_eq!((r.addr.y, r.addr.z), (1, 2));
    assert_eq!(r.text, "b");

    assert!(l.row(Addr::line(0)).is_none(), "z 从 1 起");
    assert!(l.row(Addr::line(4)).is_none(), "越界给 None，不给空串");

    assert_eq!(l.rows(Addr::line(2), 10, 1).len(), 1, "cap 是硬上限");
    assert_eq!(l.rows(Addr::line(3), 10, 10).len(), 1, "到尾部自然截断");
    assert!(l.rows(Addr::line(9), 10, 10).is_empty(), "起点越界给空表");
}

/// 地址不变量：整篇 `y ≡ 1`，`z` 1 起；`file_no` 只回 `z`。
#[test]
fn addr_is_whole_and_one_based() {
    let a = Addr::line(7);
    assert_eq!(a.y, 1);
    assert_eq!(a.file_no(), 7);
    assert!(a.is_whole());
    // 边界：最大 z 不溢出。
    let max = Addr::line(u32::MAX);
    assert_eq!(max.z, u32::MAX);
    assert_eq!(RowRange { from: max, to: max }.rows(), 1);
}

/// 结论只有五种，且 `Same`/`Blank` 不算差异。
#[test]
fn kind_diff_flags() {
    assert!(!Kind::Same.is_diff());
    assert!(!Kind::Blank.is_diff());
    for k in [Kind::Changed, Kind::Only0, Kind::Only1] {
        assert!(k.is_diff());
    }
}

/// 写回计划的"稀疏 + 最终值 + 有序"三条，任何组装方都必须满足。
#[test]
fn edit_plan_semantics() {
    let dup = EditPlan {
        base_rev: 1,
        ops: vec![
            LineOp::Replace {
                at: Addr::line(2),
                text: "a".into(),
            },
            LineOp::Replace {
                at: Addr::line(2),
                text: "b".into(),
            },
        ],
        ..Default::default()
    };
    assert_eq!(dup.validate(), Err(PlanErr::DuplicateAddr(Addr::line(2))));

    let unsorted = EditPlan {
        base_rev: 1,
        ops: vec![
            LineOp::Delete { at: Addr::line(5) },
            LineOp::Delete { at: Addr::line(3) },
        ],
        ..Default::default()
    };
    assert!(matches!(unsorted.validate(), Err(PlanErr::Unsorted { .. })));

    // 正常计划：改一行 + 删一行 + 插两行，应当通过；分段自动算出来。
    let ok = EditPlan::new(
        1,
        vec![
            LineOp::Replace {
                at: Addr::line(1),
                text: "x".into(),
            },
            LineOp::Delete { at: Addr::line(3) },
            LineOp::InsertAfter {
                at: Some(Addr::line(3)),
                texts: vec!["p".into(), "q".into()],
                eol: pc_core::text::Eol::Lf,
            },
        ],
        10,
    );
    assert_eq!(ok.validate(), Ok(()));
    assert_eq!(ok.dirty_rows(), 2, "插入行不算脏行");
    assert!(ok.save_shape(10).regions.iter().any(|r| r.mode != RegionMode::Copy));
}

/// 分段表必须从 1 起、首尾相接；断链要被拒。
#[test]
fn regions_must_be_contiguous() {
    let mut p = EditPlan::default();
    p.regions = vec![
        RegionShape {
            range: RowRange {
                from: Addr::line(1),
                to: Addr::line(5),
            },
            dirty: 0,
            mode: RegionMode::Copy,
        },
        RegionShape {
            range: RowRange {
                from: Addr::line(7),
                to: Addr::line(9),
            },
            dirty: 0,
            mode: RegionMode::Copy,
        },
    ];
    assert!(matches!(p.validate(), Err(PlanErr::BadAnchor { .. })), "6 行漏了");
}

/// 比较规则默认值：编辑脚本 + 300；换配对策略不改别的。
#[test]
fn compare_rules_default() {
    let d = CompareRules::default();
    assert_eq!(d.pairing, Pairing::EditScript);
    assert_eq!(d.pair_min, 300);
    assert!(d.ignore_eol, "行尾默认忽略");
}
