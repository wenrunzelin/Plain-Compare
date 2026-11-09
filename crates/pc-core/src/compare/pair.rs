//! 配对：两串排好序的条目 → 行（配对 / 独有 / 类型冲突拆两行）。
//!
//! # 只有一把尺子
//!
//! 双指针同步扫描要求两侧**按同一个键单调递增**。所以配对键就是排序键
//! （[`crate::compare::entry::name_key_cmp`]），不另设一套。
//! 两侧各排一次、各用一套规则，就会出现"界面上看着对齐、点开才发现配错了"。
//!
//! # 为什么「文件夹在前」不能进这个键
//!
//! 那是**显示分组**，必须在配对之后做。一旦把它并进排序键，同名但类型不同的条目
//! 会在两侧落进不同的分区：一侧的目录排到目录区、另一侧的同名文件排到文件区，
//! 指针于是一边卡住、另一边一路推进，**其后所有本该配对的同名文件全被判成独有**。
//! 旧栈实测后果：12 行的目录树判成 17 行。这里的 [`type_conflict_does_not_derail_later_pairs`]
//! 就是那条坑的回归判据。
//!
//! # 类型冲突：拆两行，不改磁盘
//!
//! 两侧同名、但一侧是文件另一侧是目录时，**不强行配对**（文件与目录没有内容可比）：
//! 左条目留在原行、右条目下移一行，两行各带一个占位空行（03-§8.5）。
//! 拆分后它们分别落为「仅左侧有 / 仅右侧有」，各自着色。这只影响显示配对，
//! 不碰磁盘上的任何东西。

use std::cmp::Ordering;

use crate::compare::entry::name_key_cmp;
use crate::integration::RawEntry;

/// 一行是怎么来的。
///
/// `Hash` 是给 [`crate::compare::tree::RowId`] 用的：行身份要能进 `HashMap`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RowKind {
    /// 两侧都有、同名同类型 → 交给判定
    Both,
    /// 仅左侧有
    LeftOnly,
    /// 仅右侧有
    RightOnly,
    /// 类型冲突拆出的**上半行**：左侧有内容，右侧是占位
    ConflictLeft,
    /// 类型冲突拆出的**下半行**：右侧有内容，左侧是占位
    ConflictRight,
}

impl RowKind {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Both => "both",
            Self::LeftOnly => "left_only",
            Self::RightOnly => "right_only",
            Self::ConflictLeft => "conflict_left",
            Self::ConflictRight => "conflict_right",
        }
    }

    /// 是不是类型冲突拆出来的行。树与显示分组要靠它把两行当成一件事。
    pub const fn is_conflict(self) -> bool {
        matches!(self, Self::ConflictLeft | Self::ConflictRight)
    }
}

/// 一行。两侧各存**条目下标**而不是条目本身：条目在 `ScanOutcome` 里，
/// 行只记"指向哪一条"，判定与渲染再按需去取，避免把名字复制两遍。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairRow {
    pub left: Option<usize>,
    pub right: Option<usize>,
    pub kind: RowKind,
}

impl PairRow {
    fn left_only(i: usize, kind: RowKind) -> Self {
        Self {
            left: Some(i),
            right: None,
            kind,
        }
    }
    fn right_only(j: usize, kind: RowKind) -> Self {
        Self {
            left: None,
            right: Some(j),
            kind,
        }
    }
    fn both(i: usize, j: usize) -> Self {
        Self {
            left: Some(i),
            right: Some(j),
            kind: RowKind::Both,
        }
    }
}

/// 配对结果的计数。状态栏与判据都用它。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PairStats {
    pub both: usize,
    pub left_only: usize,
    pub right_only: usize,
    /// 类型冲突的**对数**（行数贡献是它的两倍）。
    pub conflicts: usize,
}

/// 配对。输入必须是两侧 [`crate::compare::scan::scan_dir`] 的产物（已按名字键排序）。
///
/// 没排序就调用不会崩，但会漏配——所以 `debug` 下直接断言，让它在测试里立刻现形。
pub fn pair_rows(left: &[RawEntry], right: &[RawEntry]) -> (Vec<PairRow>, PairStats) {
    // 断言消息用英文：pc-core 不许出现中文字符串（护栏 G-6）。这条不是文案，
    // 是给写代码的人看的调试信息，英文反而更短。
    debug_assert!(
        is_sorted(left),
        "left entries are not sorted by the pairing key; run scan_dir first"
    );
    debug_assert!(
        is_sorted(right),
        "right entries are not sorted by the pairing key; run scan_dir first"
    );

    let mut rows = Vec::with_capacity(left.len().max(right.len()));
    let mut stats = PairStats::default();
    let (mut i, mut j) = (0usize, 0usize);

    while i < left.len() && j < right.len() {
        // 配对固定用**不区分大小写**的自然序（03-§1.4：配对不依赖大小写设置）。
        // `name_key_cmp` 末尾有原始字节 tie-break，所以 `File.txt` 与 `file.txt`
        // 判不出相等 → 不配对。这不是缺陷：名字字符串不同就是两个目录项，
        // 强行配上会让"改名"看起来像"同一个文件"。
        match name_key_cmp(&left[i].name, &right[j].name, false) {
            Ordering::Less => {
                rows.push(PairRow::left_only(i, RowKind::LeftOnly));
                stats.left_only += 1;
                i += 1;
            }
            Ordering::Greater => {
                rows.push(PairRow::right_only(j, RowKind::RightOnly));
                stats.right_only += 1;
                j += 1;
            }
            Ordering::Equal => {
                if left[i].meta.is_dir == right[j].meta.is_dir {
                    rows.push(PairRow::both(i, j));
                    stats.both += 1;
                } else {
                    // 类型冲突：左留原行、右下移一行（03-§8.5）。
                    rows.push(PairRow::left_only(i, RowKind::ConflictLeft));
                    rows.push(PairRow::right_only(j, RowKind::ConflictRight));
                    stats.conflicts += 1;
                }
                i += 1;
                j += 1;
            }
        }
    }

    // 剩下的都是单侧独有。
    while i < left.len() {
        rows.push(PairRow::left_only(i, RowKind::LeftOnly));
        stats.left_only += 1;
        i += 1;
    }
    while j < right.len() {
        rows.push(PairRow::right_only(j, RowKind::RightOnly));
        stats.right_only += 1;
        j += 1;
    }

    (rows, stats)
}

fn is_sorted(entries: &[RawEntry]) -> bool {
    entries.windows(2).all(|w| {
        name_key_cmp(&w[0].name, &w[1].name, false) != Ordering::Greater
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compare::scan::scan_dir;
    use crate::compare::entry::name_key_cmp;
    use crate::integration::{EntryMeta, FileSystem};
    use std::collections::BTreeSet;

    /// 假文件系统：`path` 是唯一标识，`list_entries` 直接把条目表吐出来。
    struct Flat(Vec<RawEntry>);

    impl FileSystem for Flat {
        fn impl_name(&self) -> &'static str {
            "flat"
        }
        fn exists(&self, _p: &str) -> bool {
            true
        }
        fn size(&self, _p: &str) -> Option<u64> {
            None
        }
        fn list_names(&self, _p: &str) -> Vec<String> {
            self.0.iter().map(|e| e.name.clone()).collect()
        }
        fn list_entries(&self, _p: &str) -> Vec<RawEntry> {
            self.0.clone()
        }
        fn is_dir(&self, _p: &str) -> Option<bool> {
            Some(true)
        }
    }

    fn file(name: &str, size: u64, mtime: i64) -> RawEntry {
        RawEntry {
            name: name.to_string(),
            meta: EntryMeta {
                is_dir: false,
                size,
                mtime_ns: mtime,
            },
        }
    }

    fn dir(name: &str, mtime: i64) -> RawEntry {
        RawEntry {
            name: name.to_string(),
            meta: EntryMeta {
                is_dir: true,
                size: 0,
                mtime_ns: mtime,
            },
        }
    }

    /// 走真路径：scan 排序 → pair。**故意乱序给进去**，验的是"排序之后才配"。
    fn pair_of(l: Vec<RawEntry>, r: Vec<RawEntry>) -> (Vec<PairRow>, PairStats) {
        let lf = Flat(l);
        let rf = Flat(r);
        let lo = scan_dir(&lf, "d:", &Default::default());
        let ro = scan_dir(&rf, "d:", &Default::default());
        pair_rows(&lo.entries, &ro.entries)
    }

    fn kinds(rows: &[PairRow]) -> Vec<RowKind> {
        rows.iter().map(|r| r.kind).collect()
    }

    #[test]
    fn identical_sides_pair_one_to_one() {
        let (rows, st) = pair_of(
            vec![file("a.txt", 1, 100), file("b.txt", 2, 100)],
            vec![file("b.txt", 2, 100), file("a.txt", 1, 100)],
        );
        assert_eq!(kinds(&rows), vec![RowKind::Both, RowKind::Both]);
        assert_eq!(st.both, 2);
        assert_eq!(st.left_only + st.right_only, 0);
    }

    #[test]
    fn extra_items_on_either_side_become_unique_rows() {
        let (rows, st) = pair_of(
            vec![file("a.txt", 1, 100), file("only_left.txt", 1, 100)],
            vec![file("a.txt", 1, 100), file("only_right.txt", 1, 100)],
        );
        // a 配对；其余两项各自独有，按名字排：only_left < only_right
        assert_eq!(
            kinds(&rows),
            vec![RowKind::Both, RowKind::LeftOnly, RowKind::RightOnly]
        );
        assert_eq!(st.both, 1);
        assert_eq!(st.left_only, 1);
        assert_eq!(st.right_only, 1);
    }

    #[test]
    fn empty_sides_produce_no_rows() {
        let (rows, st) = pair_of(vec![], vec![]);
        assert!(rows.is_empty());
        assert_eq!(st, PairStats::default());

        let (rows, st) = pair_of(vec![], vec![file("a.txt", 1, 1)]);
        assert_eq!(kinds(&rows), vec![RowKind::RightOnly]);
        assert_eq!(st.right_only, 1);

        let (rows, st) = pair_of(vec![file("a.txt", 1, 1)], vec![]);
        assert_eq!(kinds(&rows), vec![RowKind::LeftOnly]);
        assert_eq!(st.left_only, 1);
    }

    #[test]
    fn same_name_different_kind_splits_into_two_rows() {
        // 03-§8.5：左文件 + 右目录 → 不配对，左留原行、右下移一行。
        let (rows, st) = pair_of(vec![file("x", 10, 100)], vec![dir("x", 200)]);
        assert_eq!(
            kinds(&rows),
            vec![RowKind::ConflictLeft, RowKind::ConflictRight],
            "类型冲突必须拆成上下两行"
        );
        // 上半行只有左、下半行只有右——各自落成"仅一侧有"。
        assert_eq!(rows[0].left, Some(0));
        assert_eq!(rows[0].right, None);
        assert_eq!(rows[1].left, None);
        assert_eq!(rows[1].right, Some(0));
        assert_eq!(st.conflicts, 1);
        assert_eq!(st.both, 0);
    }

    #[test]
    fn type_conflict_does_not_derail_later_pairs() {
        // ⚠ 这是"12 行判成 17 行"那条坑的回归判据。
        // 排序键若掺了"是不是目录"，两侧的 `x` 会落进不同分区，指针错位，
        // 其后本该配对的 `alpha.txt` 就被判成独有。
        let lf = Flat(vec![file("a.txt", 1, 1), dir("x", 1), file("alpha.txt", 1, 1)]);
        let rf = Flat(vec![file("a.txt", 1, 1), file("x", 1, 1), file("alpha.txt", 1, 1)]);
        let lo = scan_dir(&lf, "d:", &Default::default());
        let ro = scan_dir(&rf, "d:", &Default::default());
        let (rows, _) = pair_rows(&lo.entries, &ro.entries);

        // 名字序是 a.txt < alpha.txt < x，所以冲突那两行排在最后。
        assert_eq!(
            kinds(&rows),
            vec![
                RowKind::Both,
                RowKind::Both,
                RowKind::ConflictLeft,
                RowKind::ConflictRight,
            ]
        );
        // 关键断言：alpha.txt 那一行两侧**都是 alpha.txt**。
        let alpha = &rows[1];
        assert_eq!(alpha.kind, RowKind::Both);
        assert_eq!(lo.entries[alpha.left.unwrap()].name, "alpha.txt");
        assert_eq!(ro.entries[alpha.right.unwrap()].name, "alpha.txt");
    }

    #[test]
    fn natural_order_aligns_on_both_sides() {
        // 两侧给进去的顺序不同，但都按自然序排 → 逐项配上。
        let (rows, st) = pair_of(
            vec![file("f10", 1, 1), file("f2", 1, 1), file("f1", 1, 1)],
            vec![file("f1", 1, 1), file("f10", 1, 1), file("f2", 1, 1)],
        );
        assert_eq!(st.both, 3);
        assert_eq!(st.left_only + st.right_only, 0);
        assert!(rows.iter().all(|r| r.kind == RowKind::Both));
    }

    #[test]
    fn different_case_is_not_the_same_name() {
        // 名字字符串不同就是两个目录项。判成"配对"会让改名看起来像同一个文件。
        let (rows, st) = pair_of(
            vec![file("File.txt", 1, 1)],
            vec![file("file.txt", 1, 1)],
        );
        assert_eq!(st.both, 0, "大小写不同不该配对");
        assert_eq!(st.left_only, 1);
        assert_eq!(st.right_only, 1);
        assert_eq!(
            kinds(&rows),
            vec![RowKind::LeftOnly, RowKind::RightOnly]
        );
    }

    #[test]
    fn leading_zero_is_not_the_same_name() {
        // 自然序判平（数值都是 1），但名字不同 → 不配对。
        // 这条能过，说明 tie-break 起的是"保证只有真正同名才配"的作用，
        // 不只是"排序稳定"。
        let (rows, st) = pair_of(vec![file("file01", 1, 1)], vec![file("file1", 1, 1)]);
        assert_eq!(st.both, 0);
        assert_eq!(
            kinds(&rows),
            vec![RowKind::LeftOnly, RowKind::RightOnly]
        );
    }

    #[test]
    fn every_index_appears_exactly_once() {
        // 双指针最容易犯的错是"某个下标被用了两次"或"整段被跳过"。
        // 这条把两侧下标都收一遍：必须与输入长度恰好对应。
        let left: Vec<RawEntry> = (0..40)
            .map(|i| file(&format!("l{i:02}"), 1, 1))
            .chain([dir("both", 1)])
            .collect();
        let right: Vec<RawEntry> = (0..25)
            .map(|i| file(&format!("r{i:02}"), 1, 1))
            .chain([dir("both", 1)])
            .collect();
        let lf = Flat(left);
        let rf = Flat(right);
        let lo = scan_dir(&lf, "d:", &Default::default());
        let ro = scan_dir(&rf, "d:", &Default::default());
        let (rows, _) = pair_rows(&lo.entries, &ro.entries);

        let mut li: Vec<usize> = rows.iter().filter_map(|r| r.left).collect();
        let mut ri: Vec<usize> = rows.iter().filter_map(|r| r.right).collect();
        li.sort_unstable();
        ri.sort_unstable();
        let expect_l: Vec<usize> = (0..lo.entries.len()).collect();
        let expect_r: Vec<usize> = (0..ro.entries.len()).collect();
        assert_eq!(li, expect_l, "左侧有条目没被任何行用到（或用了两次）");
        assert_eq!(ri, expect_r, "右侧有条目没被任何行用到（或用了两次）");
    }

    #[test]
    fn row_count_conservation() {
        // 行数 = 配对行 + 左独有 + 右独有 + 冲突×2
        let (rows, st) = pair_of(
            vec![file("a", 1, 1), file("b", 1, 1), file("x", 1, 1)],
            vec![file("a", 1, 1), file("c", 1, 1), dir("x", 1)],
        );
        assert_eq!(
            rows.len(),
            st.both + st.left_only + st.right_only + st.conflicts * 2
        );
    }

    #[test]
    fn row_kinds_have_unique_ascii_keys() {
        let all = [
            RowKind::Both,
            RowKind::LeftOnly,
            RowKind::RightOnly,
            RowKind::ConflictLeft,
            RowKind::ConflictRight,
        ];
        let set: BTreeSet<&str> = all.iter().map(|k| k.key()).collect();
        assert_eq!(set.len(), all.len());
        assert!(set.iter().all(|k| k.is_ascii()));
    }

    #[test]
    fn pairing_uses_the_same_key_as_sorting() {
        // 配对键必须与排序键是同一把尺子。这里直接比一次：
        // 若两处规则有差，这对名字就会在"排序说相等"与"配对说不等"之间打架。
        assert_eq!(name_key_cmp("a2", "a10", false), Ordering::Less);
        assert_eq!(name_key_cmp("a10", "a2", false), Ordering::Greater);
    }
}
