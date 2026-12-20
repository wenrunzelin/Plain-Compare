//! 精确比较只读分支的产物（O-07 / C-6）：`ExactReport` + 会话效果。
//!
//! 精确比较不改盘：`OpReport.changed` 恒为 `false`、不占写槽。
//! 会话态效果只对「判出不同且**来自某一行**」给候选键；「当前仍为两侧存在 +
//! 档位判相同、非目录」由控制器按当前树核对（`session_effect_qualified`），
//! 取消 / 相同 / 较新 / 独有 / 目录都不标。

use pc_core::exact::{ExactVerdict, METHOD_COUNT};
use pc_core::RowKind;

use crate::folder::ops::SessionEffect;

/// 一次精确比较的只读结果载荷。
#[derive(Debug, Clone)]
pub(crate) struct ExactReport {
    pub paths: [String; 2],
    /// 这一对来自哪一行（只有"与该行另一侧文件比较"才带；两行凑一对为 `None`）。
    pub origin: Option<(String, RowKind)>,
    pub checked: [bool; METHOD_COUNT],
    pub rows: Vec<ExactVerdict>,
    pub summary: String,
    pub any_different: bool,
    /// 用户取消（不是失败；取消不标记特别差异）。
    pub cancelled: bool,
}

impl ExactReport {
    /// 候选标记键：未取消、判出了「不相同」、且来自某一行（最多 1 个）。
    pub(crate) fn candidates(&self) -> Vec<(String, RowKind)> {
        if self.cancelled || !self.any_different {
            return Vec::new();
        }
        self.origin.iter().cloned().collect()
    }
}

/// 按当前树过滤候选键：`qualifies(rel, kind)` 必须判「当前仍两侧存在 +
/// 档位判相同、非目录」。不满足则不给任何会话效果（较新/独有/目录/已消失都不标）。
pub(crate) fn session_effect_qualified(
    report: &ExactReport,
    qualifies: impl Fn(&str, RowKind) -> bool,
) -> SessionEffect {
    let keys: Vec<(String, RowKind)> = report
        .candidates()
        .into_iter()
        .filter(|(rel, kind)| qualifies(rel, *kind))
        .collect();
    if keys.is_empty() {
        SessionEffect::None
    } else {
        SessionEffect::MarkSpecial(keys)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::ops::{OpOutcome, OpPayload, OpReport};
    use pc_core::exact::{ExactMethod, ExactOutcome};

    fn report(origin: Option<(&str, RowKind)>, any_different: bool, cancelled: bool) -> ExactReport {
        let mut rows: Vec<ExactVerdict> = ExactMethod::ORDER
            .iter()
            .copied()
            .map(ExactVerdict::idle)
            .collect();
        if any_different {
            let i = ExactMethod::Crc32.index();
            rows[i] = ExactVerdict::idle(ExactMethod::Crc32);
            rows[i].computed = true;
            rows[i].same = false;
        }
        ExactReport {
            paths: ["L/a.bin".into(), "R/a.bin".into()],
            origin: origin.map(|(r, k)| (r.to_string(), k)),
            checked: [true, false, false, false],
            rows,
            summary: String::new(),
            any_different,
            cancelled,
        }
    }

    #[test]
    fn op_report_from_exact_is_read_only_and_carries_payload_and_effect() {
        let raw = report(Some(("a.bin", RowKind::Both)), true, false);
        let op = OpReport::from_exact(raw);
        assert!(!op.changed, "精确比较恒 changed=false，控制器不重扫盘");
        assert!(op.affected.is_empty());
        assert!(matches!(op.payload, OpPayload::Exact(_)));
        assert_eq!(op.outcome, OpOutcome::Done);
        assert!(matches!(
            op.session_effect,
            SessionEffect::MarkSpecial(ref keys)
                if keys == &vec![("a.bin".to_string(), RowKind::Both)]
        ));
    }

    #[test]
    fn cancelled_or_same_or_no_origin_gives_no_effect() {
        for (raw, why) in [
            (report(Some(("a.bin", RowKind::Both)), true, true), "取消不标"),
            (report(Some(("a.bin", RowKind::Both)), false, false), "相同不标"),
            (report(None, true, false), "两行凑一对不标"),
        ] {
            let effect = session_effect_qualified(&raw, |_, _| true);
            assert!(matches!(effect, SessionEffect::None), "{why}");
            let op = OpReport::from_exact(raw);
            assert!(!op.changed, "{why}");
        }
    }

    #[test]
    fn effect_only_keeps_rows_still_markable_in_current_tree() {
        let raw = report(Some(("sub/x.bin", RowKind::Both)), true, false);
        // 当前树里仍两侧存在 + 档位判相同 + 非目录：标。
        let ok = session_effect_qualified(&raw, |rel, kind| {
            rel == "sub/x.bin" && kind == RowKind::Both
        });
        assert!(matches!(ok, SessionEffect::MarkSpecial(ref k) if k.len() == 1));
        // 较新/独有/已变目录/行已消失：qualify 返回 false → 不标。
        for why in ["newer", "unique", "dir", "gone"] {
            let none = session_effect_qualified(&raw, |_, _| {
                let _ = why;
                false
            });
            assert!(matches!(none, SessionEffect::None), "{why}");
        }
        // 行已不再"判相同"（例如刷新后变成较新）：不标。
        let changed_row = session_effect_qualified(&raw, |_, _| false);
        assert!(matches!(changed_row, SessionEffect::None));
    }

    #[test]
    fn idle_rows_are_not_counted_as_different() {
        let raw = report(Some(("a.bin", RowKind::Both)), true, false);
        assert_eq!(
            raw.rows[ExactMethod::Crc32.index()].outcome(),
            ExactOutcome::Different
        );
    }
}
