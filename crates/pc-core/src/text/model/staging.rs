//! **临时对齐表（`Staging`，装配台）**：文件与正式对齐表之间的**唯一通道**。
//!
//! **未接入**（2026-11-30 建结构）。它比正式表多两件事：
//!
//! 1. **保留未配对的行**（`left_open` / `right_open`）——超大文件只要中间错位一处，
//!    后面的会全都错位，所以这些行**不能丢**，等对侧的行来了继续配；
//! 2. **每行多两个 `read` 位**：标"哪一侧已经读到"，用来区分"未读"与"真缺"。
//!
//! 正式表只有 `CellSide::NONE` 一种空，它必须**只**表示真缺行；
//! 临时表里还有第二种空——对侧还没读到。混在一起就会把"暂时的空"当成"文件里没有"。

use std::ops::Range;

use crate::text::{CellSide, RowKind};

use super::row_table::Row;

/// 临时表的一行 = 正式表的一行（4 字段）+ "哪一侧已经读到"。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagingRow {
    pub left: CellSide,
    pub right: CellSide,
    pub kind: RowKind,
    pub minor: bool,
    /// 这一侧**已经读过并确认**了吗。
    ///
    /// `false` = 还没读到（不是缺行）；`true` + `addr = None` = 真缺行。
    pub read: (bool, bool),
}

impl StagingRow {
    pub fn new(left: CellSide, right: CellSide, kind: RowKind, read: (bool, bool)) -> Self {
        Self {
            left,
            right,
            kind,
            minor: false,
            read,
        }
    }

    /// 这一行能不能合并进正式表。
    ///
    /// 唯一规则：**未读的侧不许是缺行**——`NONE` 只能由"已读且没有地址"产生。
    /// 未读的侧若已经是 `NONE`，说明我们还没读到那侧，此时合并会把"暂时空"写成"真缺行"。
    pub fn mergeable(&self) -> bool {
        (self.read.0 || self.left.is_present()) && (self.read.1 || self.right.is_present())
    }
}

/// 装配台：一次补全期间的临时容器。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Staging {
    /// 已配出的行（与正式表同构，多一个 `read`）。
    pub rows: Vec<StagingRow>,
    /// 两侧还没配上对的行——**保留，不丢**。
    pub left_open: Vec<Row>,
    pub right_open: Vec<Row>,
    /// 这批结果将覆盖正式表的区间 `[from, to)`。
    pub span: Range<usize>,
}

impl Staging {
    /// 这一批里有没有"还不能合并"的行（未读侧却是缺行）。
    pub fn unmergeable(&self) -> usize {
        self.rows.iter().filter(|r| !r.mergeable()).count()
    }

    /// 能不能整体合并进正式表：没有未就绪的行，且 open 区已经配完。
    ///
    /// 注意 `open` 非空**不一定是问题**：一侧到文件尾时，另一侧的积压会一直留着，
    /// 那是正常的（等下一次补全继续配）。所以这里只看 `rows`。
    pub fn ready(&self) -> bool {
        self.unmergeable() == 0
    }

    /// 清空已配对的行（合并之后调用）；`open` **保留**。
    pub fn take_rows(&mut self) -> Vec<StagingRow> {
        std::mem::take(&mut self.rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{CellSide, RowAddr, RowKind};

    fn side(n: u32) -> CellSide {
        CellSide::file(n)
    }

    #[test]
    fn unread_side_must_not_be_missing() {
        // 左侧未读、却已经是 NONE（还没读到）→ 不能合并。
        let r = StagingRow::new(CellSide::NONE, side(3), RowKind::Only1, (false, true));
        assert!(!r.mergeable(), "未读侧是 NONE，合并会把\"暂时空\"写成\"真缺行\"");

        // 左侧已读、且确实没有这一行 → 可以合并（真缺行）。
        let ok = StagingRow::new(CellSide::NONE, side(3), RowKind::Only1, (true, true));
        assert!(ok.mergeable());
    }

    #[test]
    fn both_present_is_always_mergeable() {
        let r = StagingRow::new(side(1), side(1), RowKind::Same, (false, false));
        assert!(r.mergeable(), "两侧都有内容时，读没读过都不影响合并");
    }

    #[test]
    fn ready_reports_unready_rows() {
        let mut s = Staging::default();
        s.rows.push(StagingRow::new(side(1), side(1), RowKind::Same, (true, true)));
        assert!(s.ready());
        assert_eq!(s.unmergeable(), 0);

        s.rows.push(StagingRow::new(
            CellSide::NONE,
            side(2),
            RowKind::Only1,
            (false, true),
        ));
        assert!(!s.ready());
        assert_eq!(s.unmergeable(), 1);
    }

    #[test]
    fn open_rows_survive_a_merge() {
        let mut s = Staging::default();
        s.rows.push(StagingRow::new(side(1), side(1), RowKind::Same, (true, true)));
        s.left_open.push(Row {
            addr: RowAddr::line(7),
            text: "还没配上".into(),
            eol: crate::text::Eol::Lf,
            seg: None,
        });
        let rows = s.take_rows();
        assert_eq!(rows.len(), 1);
        assert!(s.rows.is_empty());
        assert_eq!(s.left_open.len(), 1, "open 区必须保留，否则错位会传下去");
    }
}
