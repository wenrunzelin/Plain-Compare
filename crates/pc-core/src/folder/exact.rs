//! 精确比较的**判定部分**（纯逻辑，不碰磁盘、不碰界面）。
//!
//! # 这一层管什么
//!
//! 回答三个问题，都能单测：
//!
//! 1. **勾了哪些方式、按什么顺序算** —— [`queue`]。顺序固定为界面行序
//!    （CRC32 → MD5 → SHA256 → 二进制），勾选集本身无序，队列不能跟着它乱。
//! 2. **一条结论该怎么归类** —— [`Verdict::outcome`]。界面只按它查语言键，
//!    不再自己判"这算相同还是算失败"。
//! 3. **取消时那些没轮到的行怎么标** —— [`mark_unrun_cancelled`]。
//!
//! # 为什么不像"三档判定"那样做成一个 trait
//!
//! `compare::judge` 的 `ContentHash` 是给**整棵树**算指纹的，接口围绕
//! "u128 摘要 + 采样位"设计；精确比较要的是**十六进制串**（要显示给用户对账）
//! 和**逐字节差异明细**（首个差异偏移、差异字节数），两者形状完全不同。
//! 硬塞进一个 trait 会让两边都长出用不到的字段，还得在实现里写分支说"我这档不支持"。
//! 宁可是两个模块：一个算树，一个核对单个文件对。
//!
//! 读字节在 `pc_platform::exact`（那里才有文件句柄）；界面在
//! `pc_ui::exact_dialog`（只收集意图与显示）。

use crate::msg::Msg;

/// 四种比较方式，**顺序就是界面行序**，也是队列顺序。
///
/// 顺序是契约：判据读 `index()` 定位行，界面按它排行，队列按它排先后。
/// 二进制放最后——它最慢（要读两份到底），而且不看哈希。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExactMethod {
    Crc32,
    Md5,
    Sha256,
    Binary,
}

/// 方式总数（界面行数、勾选数组长度都用它）。
pub const METHOD_COUNT: usize = 4;

impl ExactMethod {
    /// 全部方式，按界面行序。
    pub const ORDER: [ExactMethod; METHOD_COUNT] = [
        ExactMethod::Crc32,
        ExactMethod::Md5,
        ExactMethod::Sha256,
        ExactMethod::Binary,
    ];

    /// 行下标：判据、勾选数组、dump 都用它对齐。
    pub const fn index(self) -> usize {
        match self {
            ExactMethod::Crc32 => 0,
            ExactMethod::Md5 => 1,
            ExactMethod::Sha256 => 2,
            ExactMethod::Binary => 3,
        }
    }

    pub const fn from_index(i: usize) -> Option<Self> {
        match i {
            0 => Some(ExactMethod::Crc32),
            1 => Some(ExactMethod::Md5),
            2 => Some(ExactMethod::Sha256),
            3 => Some(ExactMethod::Binary),
            _ => None,
        }
    }

    /// 算法名。**不翻译**——`CRC32` / `MD5` / `SHA256` 是算法名，
    /// 换语言也不叫别的（旧栈也是这个口径）。
    pub const fn tag(self) -> &'static str {
        match self {
            ExactMethod::Crc32 => "CRC32",
            ExactMethod::Md5 => "MD5",
            ExactMethod::Sha256 => "SHA256",
            ExactMethod::Binary => "BIN",
        }
    }

    /// 是不是"逐字节比"。它不是哈希：两个值列显示文件大小，不给摘要。
    pub const fn is_binary(self) -> bool {
        matches!(self, ExactMethod::Binary)
    }

    /// 哈希方式对应的算法；二进制返回 `None`。
    pub const fn hash_kind(self) -> Option<HashKind> {
        match self {
            ExactMethod::Crc32 => Some(HashKind::Crc32),
            ExactMethod::Md5 => Some(HashKind::Md5),
            ExactMethod::Sha256 => Some(HashKind::Sha256),
            ExactMethod::Binary => None,
        }
    }
}

/// 支持的三种哈希。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HashKind {
    Crc32,
    Md5,
    Sha256,
}

impl HashKind {
    /// 摘要的十六进制位数（用来校验平台层返回的形状）。
    pub const fn hex_len(self) -> usize {
        match self {
            HashKind::Crc32 => 8,
            HashKind::Md5 => 32,
            HashKind::Sha256 => 64,
        }
    }

    /// 大写还是小写。CRC32 按惯例大写（资源管理器与常见工具都是大写八位），
    /// 两种 SHA/MD5 按惯例小写。**这条口径写在这里，平台层照做**——
    /// 两处各定一次的话，表格里的值和对话框里的值会不一样，用户会以为算错了。
    pub const fn uppercase(self) -> bool {
        matches!(self, HashKind::Crc32)
    }
}

/// 单个文件的摘要结果。`ok` 为假时 `err` 说明原因。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileDigest {
    pub ok: bool,
    pub hex: String,
    pub err: Option<Msg>,
}

/// 逐字节比较的明细。
///
/// 与旧栈 `TBinaryDiff` 同形：这就是"严重怀疑"时要的信息——
/// 首差在哪儿、一共差多少字节、那一位上两侧各是什么。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BinaryDiff {
    pub same: bool,
    pub size_a: u64,
    pub size_b: u64,
    /// 首个差异的字节偏移；`same` 时为 -1（不是 0——0 是"第一个字节就不同"）。
    pub first_offset: i64,
    /// 差异字节总数（一侧缺失也算一个差异字节）。
    pub diff_bytes: u64,
    /// 首差那一处，A 侧有没有字节（A 更短就是 false）。
    pub has_a: bool,
    pub has_b: bool,
    pub byte_a: u8,
    pub byte_b: u8,
}

/// 一种方式的结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExactVerdict {
    pub method: ExactMethod,
    /// 真的算过（没勾、或被取消打断时是 false）。
    pub computed: bool,
    /// 相同 / 不相同。只有 `computed` 为真时才有意义。
    pub same: bool,
    pub first: FileDigest,
    pub second: FileDigest,
    /// 只有二进制方式会填。
    pub bin: Option<BinaryDiff>,
    /// 整行级错误（任一侧打不开）。
    pub err: Option<Msg>,
    /// 这一行是被取消打断的（与"算错"分开：取消不是错误）。
    pub cancelled: bool,
}

impl ExactVerdict {
    /// 还没算的那一行。
    pub fn idle(method: ExactMethod) -> Self {
        Self {
            method,
            computed: false,
            same: false,
            first: FileDigest::default(),
            second: FileDigest::default(),
            bin: None,
            err: None,
            cancelled: false,
        }
    }

    /// 归成界面要显示的那一种。
    ///
    /// 判定顺序**就是这张表**，改之前先想清楚：取消优先于"没算"，
    /// 因为取消的那一行也没算成，但它该说「已取消」而不是留空。
    pub fn outcome(&self) -> ExactOutcome {
        if self.cancelled {
            return ExactOutcome::Cancelled;
        }
        if !self.computed {
            return if self.err.is_some() {
                ExactOutcome::Failed
            } else {
                ExactOutcome::Idle
            };
        }
        if self.same {
            ExactOutcome::Same
        } else {
            ExactOutcome::Different
        }
    }
}

/// 一行最终显示成什么。界面只按它查语言键。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExactOutcome {
    /// 没勾选（什么都不显示）。
    Idle,
    Same,
    Different,
    Failed,
    Cancelled,
}

impl ExactOutcome {
    /// 判据与日志用的稳定名。
    pub const fn key(self) -> &'static str {
        match self {
            ExactOutcome::Idle => "idle",
            ExactOutcome::Same => "same",
            ExactOutcome::Different => "different",
            ExactOutcome::Failed => "failed",
            ExactOutcome::Cancelled => "cancelled",
        }
    }
}

/// 两个摘要算不算"相同"。
///
/// **只比字符串，忽略 ASCII 大小写**：同一算法、同一输入，十六进制串相同
/// 当且仅当内容相同——不需要再读一遍文件。忽略大小写是为了容得下
/// "平台层把 CRC32 写成小写"这种实现漂移，不至于把相同判成不同。
pub fn digest_same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.eq_ignore_ascii_case(b)
}

/// 按勾选集排出**待算队列**（顺序固定为界面行序）。
///
/// 勾了才算：不勾的行既不读文件、也不显示值——大文件上这一条最要紧，
/// 全勾等于把两个文件读四遍（CRC32/MD5/SHA256/逐字节）。
pub fn queue(checked: [bool; METHOD_COUNT]) -> Vec<ExactMethod> {
    ExactMethod::ORDER
        .iter()
        .copied()
        .filter(|m| checked[m.index()])
        .collect()
}

/// 取消之后，把"勾过但还没轮到"的行也标成已取消，返回标了几行。
///
/// 不做这一下，界面上那些行会停在「计算中…」或空白——用户看到的是
/// "程序卡住了"，而不是"我按了取消"。旧栈为这一条专门写过一段，值得留着。
pub fn mark_unrun_cancelled(rows: &mut [ExactVerdict], checked: [bool; METHOD_COUNT]) -> usize {
    let mut n = 0;
    for row in rows.iter_mut() {
        if !checked[row.method.index()] || row.computed || row.cancelled || row.err.is_some() {
            continue;
        }
        row.cancelled = true;
        row.err = Some(Msg::new(crate::lang::keys::ERR_CANCELLED));
        n += 1;
    }
    n
}

/// 有没有任何一行算出"不相同"（调用方据此标特别差异）。
pub fn any_different(rows: &[ExactVerdict]) -> bool {
    rows.iter()
        .any(|r| r.computed && !r.same && !r.cancelled)
}

#[cfg(test)]
mod tests {
    // 本模块没有 `use gpui::*`，可以放心 glob；留着是为了将来加别的用例时不用改。
    use super::*;

    #[test]
    fn queue_follows_the_row_order_not_the_click_order() {
        // 用户先勾 SHA256 再勾 CRC32：队列仍按界面行序，与点击顺序无关。
        let checked = [true, false, true, true];
        assert_eq!(
            queue(checked),
            vec![ExactMethod::Crc32, ExactMethod::Sha256, ExactMethod::Binary]
        );
        // 一个都没勾 = 空队列（什么都不读）。
        assert!(queue([false; METHOD_COUNT]).is_empty());
        // 全勾 = 四条，顺序即行序。
        assert_eq!(queue([true; METHOD_COUNT]).len(), METHOD_COUNT);
    }

    #[test]
    fn method_tags_are_algorithm_names_and_indices_match_the_row() {
        for m in ExactMethod::ORDER {
            assert_eq!(ExactMethod::from_index(m.index()), Some(m));
        }
        // 顺序是契约：数组顺序 == index 顺序。
        for (i, m) in ExactMethod::ORDER.iter().enumerate() {
            assert_eq!(m.index(), i);
        }
        assert_eq!(ExactMethod::Crc32.tag(), "CRC32");
        assert_eq!(ExactMethod::Binary.tag(), "BIN");
        // 二进制不是哈希：它没有 HashKind，两个值列显示大小。
        assert!(ExactMethod::Binary.hash_kind().is_none());
    }

    #[test]
    fn digest_comparison_ignores_ascii_case_but_not_length() {
        assert!(digest_same("abc123", "ABC123"));
        assert!(!digest_same("abc123", "abc124"));
        // 长度不同一律不同：8 位 CRC 与 32 位 MD5 不会因为前缀撞上就相等。
        assert!(!digest_same("abc", "abc0"));
    }

    #[test]
    fn outcome_prefers_cancelled_over_not_computed() {
        let mut v = ExactVerdict::idle(ExactMethod::Md5);
        assert_eq!(v.outcome(), ExactOutcome::Idle);

        // 有错误但没算成 → 失败（不是"留空"）。
        v.err = Some(Msg::new("err.cancelled"));
        assert_eq!(v.outcome(), ExactOutcome::Failed);

        // 取消优先：同样没算成，但该说「已取消」。
        v.cancelled = true;
        assert_eq!(v.outcome(), ExactOutcome::Cancelled);

        // 算成了才算相同/不相同。
        let mut ok = ExactVerdict::idle(ExactMethod::Crc32);
        ok.computed = true;
        ok.same = true;
        assert_eq!(ok.outcome(), ExactOutcome::Same);
        ok.same = false;
        assert_eq!(ok.outcome(), ExactOutcome::Different);
    }

    #[test]
    fn cancelled_run_does_not_leave_rows_stuck_on_computing() {
        // 勾了两行，只算完第一行就被取消：第二行必须标成「已取消」。
        let checked = [true, true, false, false];
        let mut rows: Vec<ExactVerdict> = ExactMethod::ORDER.iter().copied().map(ExactVerdict::idle).collect();
        rows[0].computed = true;
        rows[0].same = true;

        assert_eq!(mark_unrun_cancelled(&mut rows, checked), 1);
        assert_eq!(rows[1].outcome(), ExactOutcome::Cancelled);
        // 没勾的行不动（它该是「留空」，不是「已取消」）。
        assert_eq!(rows[2].outcome(), ExactOutcome::Idle);
        // 再调一次不会重复标（幂等：界面可能连点两次取消）。
        assert_eq!(mark_unrun_cancelled(&mut rows, checked), 0);
    }

    #[test]
    fn any_different_only_counts_rows_that_really_computed() {
        let mut rows: Vec<ExactVerdict> = ExactMethod::ORDER.iter().copied().map(ExactVerdict::idle).collect();
        assert!(!any_different(&rows));
        // 算出不同的那一行才算数。
        rows[0].computed = true;
        rows[0].same = false;
        assert!(any_different(&rows));
        // 取消的行带着"不同"也不算：它没算完。
        rows[0].cancelled = true;
        assert!(!any_different(&rows));
    }
}
