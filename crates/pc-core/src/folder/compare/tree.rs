//! 树与冒泡：每层的行 → 带父子关系的节点树，再自底向上滚出三个结论。
//!
//! 段 1–3 只处理**一层**：读条目、配对、判状态。这一层把同样的三步套进递归，
//! 于是得到一棵树；然后**自底向上**给每个节点补三个字段（03-§8.2）：
//!
//! ```text
//!   verdict      条目自身状态，不冒泡（文件比元数据/内容；目录恒 Same）
//!   left_disp    左侧的分侧冒泡显示类别   → 名称列文字色与图标色
//!   right_disp   右侧的分侧冒泡显示类别   → 同上
//!   bubbled      子树整体的冒泡状态       → 行底色（特别差异整行橙黄底）
//! ```
//!
//! 加上第四个，只在状态列与统计里用：
//!
//! ```text
//!   relation     这一行两侧是什么关系 → 状态列符号、状态栏计数
//! ```
//!
//! # 最贵的一条口径：`relation` 不是 `bubbled`
//!
//! `bubbled` 回答"这一侧的内容里有没有对侧没有的东西"，所以**两侧都有的目录**
//! 只要子树里有独有文件，它的 `bubbled` 就是 `LeftOnly`。
//!
//! 但这一行两侧明明都有 —— 关系层不能把它说成"只在左边有"。所以 [`Node::relation`]
//! 先取 `bubbled`、再收一道：两侧都有的条目，`LeftOnly`/`RightOnly` 一律收敛成
//! 「差异」。不收这一道，状态栏的「独有」就会把容器目录算进去而虚高
//! （旧栈 826 项那次实测：43 → 66）。颜色**不**读 `relation`。
//!
//! # 冒泡是分侧的
//!
//! 一侧只统计「**该侧有项**」的子项。对侧的独有项不该把这一侧也染成独有：
//! 左边有个 `only_left.txt`，右侧的该目录应当是"右侧没有这一项"（[`SideDisp::None`]），
//! 而不是"右侧也是独有"。
//!
//! # 与旧栈不同的一处：类型冲突行也下钻
//!
//! 两侧同名、一侧文件一侧目录 → 拆成上下两行（03-§8.5）。旧栈把两行的
//! `GroupIsDir` 都取**左侧**，于是"左文件 + 右目录"时，右侧那个目录**不会下钻**，
//! 它里面的内容在树里完全不存在——统计不到，也复制不过去。
//!
//! 这里改成：**下钻看这一行自己有没有目录型条目**（[`Node::is_dir`]），
//! 显示分组仍按左侧（段 5 处理）。拆行只影响"谁跟谁配"，不该让一侧的子树消失。

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::compare::{
    judge_rows, judge_rows_with, ContentHash, JudgeInput, JudgeOptions, Resolution, RowStatus,
    Verdict,
};
use crate::compare::{pair_rows, PairRow, RowKind};
use crate::compare::{scan_dir_at, ScanOptions, ScanOutcome, TreeTotals};
use crate::integration::{FileSystem, RawEntry};

/// 一侧的**显示类别**。名称列的文字色与图标色都取它（同一个取色函数）。
///
/// 比 [`RowStatus`] 少一维、多一个 `None`：
/// - 少一维是因为「相同」的分辨率不影响颜色（只影响界面的说明文字）；
/// - `None` 是"**这一侧没有这一项**"（画占位行 + 斜线阴影），不是"相同"。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SideDisp {
    /// 这一侧没有这一项 → 占位行
    None,
    Same,
    /// 这一侧较新（红）
    Newer,
    /// 这一侧较旧（灰）
    Older,
    /// 这一侧独有（蓝）
    Unique,
    /// 特别差异：时间相同（或元数据相同）但内容不同（橙黄）
    Special,
}

impl SideDisp {
    /// 冒泡用的严重度。**较新与较旧同属一档**：子项里同时出现"这侧较新""这侧较旧"
    /// 时没法都体现，取较新（红比灰更该被看见）。
    pub const fn rank(self) -> u8 {
        match self {
            Self::None | Self::Same => 0,
            Self::Newer | Self::Older => 1,
            Self::Special => 2,
            Self::Unique => 3,
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Same => "same",
            Self::Newer => "newer",
            Self::Older => "older",
            Self::Unique => "unique",
            Self::Special => "special",
        }
    }

    /// 这一侧要有东西才算"有项"。`None` 与 `Same` 的严重度相同，但语义完全不同。
    pub const fn has_item(self) -> bool {
        !matches!(self, Self::None)
    }
}

/// 取更严重的一个。同级取 [`SideDisp::Newer`]（红比灰更该被看见）。
fn more_severe(a: SideDisp, b: SideDisp) -> SideDisp {
    match b.rank().cmp(&a.rank()) {
        Ordering::Greater => b,
        Ordering::Equal if b == SideDisp::Newer => SideDisp::Newer,
        _ => a,
    }
}

/// 自身状态在某一侧呈现成什么。**不冒泡**，只翻译侧别。
fn base_side_disp(status: RowStatus, left_side: bool) -> SideDisp {
    match status {
        RowStatus::Same(_) => SideDisp::Same,
        RowStatus::LeftNewer => {
            if left_side {
                SideDisp::Newer
            } else {
                SideDisp::Older
            }
        }
        RowStatus::RightNewer => {
            if left_side {
                SideDisp::Older
            } else {
                SideDisp::Newer
            }
        }
        RowStatus::LeftOnly => {
            if left_side {
                SideDisp::Unique
            } else {
                SideDisp::None
            }
        }
        RowStatus::RightOnly => {
            if left_side {
                SideDisp::None
            } else {
                SideDisp::Unique
            }
        }
        RowStatus::SpecialDiff => SideDisp::Special,
    }
}

/// **两侧关系**。状态列符号与状态栏计数都读它。
///
/// 注意 `LeftNewer` 有两个来源：真的"左侧较新"，以及"两侧都有、但子树含左独有项"
/// 收敛来的「差异」。收敛的理由见模块注释——不收敛会让「独有」虚高。
/// 这个合并是定稿里既定的（03-§8.2 那张表），不是实现偷懒。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relation {
    Same,
    LeftNewer,
    RightNewer,
    LeftOnly,
    RightOnly,
    Special,
}

impl Relation {
    /// 从裸状态翻译。**只做翻译**，两侧都有的收敛在 [`Node::relation`] 里。
    pub const fn from_status(status: RowStatus) -> Self {
        match status {
            RowStatus::Same(_) => Self::Same,
            RowStatus::LeftNewer => Self::LeftNewer,
            RowStatus::RightNewer => Self::RightNewer,
            RowStatus::LeftOnly => Self::LeftOnly,
            RowStatus::RightOnly => Self::RightOnly,
            RowStatus::SpecialDiff => Self::Special,
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Same => "same",
            Self::LeftNewer => "left_newer",
            Self::RightNewer => "right_newer",
            Self::LeftOnly => "left_only",
            Self::RightOnly => "right_only",
            Self::Special => "special",
        }
    }

    pub const fn is_same(self) -> bool {
        matches!(self, Self::Same)
    }

    /// "仅存在于一侧"。**只对真正的单侧项成立**，容器目录不算。
    pub const fn is_unique(self) -> bool {
        matches!(self, Self::LeftOnly | Self::RightOnly)
    }
}

/// 视图过滤器。定稿 04-§8 是 11 项（去掉过一项冗余），这里逐项照搬。
///
/// 为什么段 4 就要它：`共 N 项` 的口径是**命中项数**——"命中"指命中当前过滤器。
/// 没有这一层就写不出"显示相同项时容器目录要留下但不计数"那条判据。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ViewFilter {
    All,
    Differences,
    Same,
    Unique,
    LeftOnly,
    RightOnly,
    /// 差异里排除独有（较新 / 较旧 / 特别差异）
    DiffNonUnique,
    LeftNewer,
    RightNewer,
    LeftNewerOrOnly,
    RightNewerOrOnly,
}

impl ViewFilter {
    pub const ALL: [ViewFilter; 11] = [
        ViewFilter::All,
        ViewFilter::Differences,
        ViewFilter::Same,
        ViewFilter::Unique,
        ViewFilter::LeftOnly,
        ViewFilter::RightOnly,
        ViewFilter::DiffNonUnique,
        ViewFilter::LeftNewer,
        ViewFilter::RightNewer,
        ViewFilter::LeftNewerOrOnly,
        ViewFilter::RightNewerOrOnly,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Differences => "differences",
            Self::Same => "same",
            Self::Unique => "unique",
            Self::LeftOnly => "left_only",
            Self::RightOnly => "right_only",
            Self::DiffNonUnique => "diff_non_unique",
            Self::LeftNewer => "left_newer",
            Self::RightNewer => "right_newer",
            Self::LeftNewerOrOnly => "left_newer_or_only",
            Self::RightNewerOrOnly => "right_newer_or_only",
        }
    }

    /// 下拉里的文案键。**唯一来源**：工具栏「差别▾」与将来菜单里的滤镜项都读它，
    /// 各自写一份 match 迟早出现"下拉叫显示独有项、菜单叫显示左边独有"。
    pub const fn label_key(self) -> &'static str {
        use crate::lang::keys as k;
        match self {
            Self::All => k::CMD_FILTER_ALL,
            Self::Differences => k::CMD_FILTER_DIFF_FULL,
            Self::Same => k::CMD_FILTER_SAME,
            Self::Unique => k::CMD_FILTER_UNIQUE,
            Self::LeftOnly => k::CMD_FILTER_LEFT_ONLY,
            Self::RightOnly => k::CMD_FILTER_RIGHT_ONLY,
            Self::DiffNonUnique => k::CMD_FILTER_DIFF_NON_UNIQUE,
            Self::LeftNewer => k::CMD_FILTER_LEFT_NEWER,
            Self::RightNewer => k::CMD_FILTER_RIGHT_NEWER,
            Self::LeftNewerOrOnly => k::CMD_FILTER_LEFT_NEWER_OR_ONLY,
            Self::RightNewerOrOnly => k::CMD_FILTER_RIGHT_NEWER_OR_ONLY,
        }
    }

    /// 过滤器在下拉里的分组（04-§6.2 的三条分隔线）。
    ///
    /// 0 = 显示差异项；1 = 独有族；2 = 较新族；3 = 组合族。
    /// 「全部 / 相同」不参与下拉（工具栏各有专属按钮），但仍给一个组号，
    /// 免得调用方为它们写特判。
    pub const fn group(self) -> u8 {
        match self {
            Self::All | Self::Differences => 0,
            Self::Same => 0,
            Self::Unique | Self::LeftOnly | Self::RightOnly | Self::DiffNonUnique => 1,
            Self::LeftNewer | Self::RightNewer => 2,
            Self::LeftNewerOrOnly | Self::RightNewerOrOnly => 3,
        }
    }

    /// 图标掩码：`[行][列]`，行 = 相同 / 较新 / 独有，列 = 左 / 右。
    ///
    /// 这是**过滤器的唯一图标来源**（04-§6.2：下拉 9 项与主菜单 11 项共用一份，
    /// 两处各画一套必然走样）。语义不是"某个样本行"，而是"这种状态在这一侧
    /// 会不会被留下"——所以「左较新」只点亮第 2 行第 0 列，与样本行无关。
    pub const fn glyph(self) -> [[bool; 2]; 3] {
        let f = false;
        let t = true;
        match self {
            Self::All => [[t, t], [t, t], [t, t]],
            Self::Differences => [[f, f], [t, t], [t, t]],
            Self::Same => [[t, t], [f, f], [f, f]],
            Self::Unique => [[f, f], [f, f], [t, t]],
            Self::LeftOnly => [[f, f], [f, f], [t, f]],
            Self::RightOnly => [[f, f], [f, f], [f, t]],
            Self::DiffNonUnique => [[f, f], [t, t], [f, f]],
            Self::LeftNewer => [[f, f], [t, f], [f, f]],
            Self::RightNewer => [[f, f], [f, t], [f, f]],
            Self::LeftNewerOrOnly => [[f, f], [t, f], [t, f]],
            Self::RightNewerOrOnly => [[f, f], [f, t], [f, t]],
        }
    }

    /// 这一关系是否命中该过滤器。
    pub const fn passes(self, rel: Relation) -> bool {
        use Relation as R;
        match self {
            Self::All => true,
            Self::Differences => !matches!(rel, R::Same),
            Self::Same => matches!(rel, R::Same),
            Self::Unique => matches!(rel, R::LeftOnly | R::RightOnly),
            Self::LeftOnly => matches!(rel, R::LeftOnly),
            Self::RightOnly => matches!(rel, R::RightOnly),
            Self::DiffNonUnique => matches!(rel, R::LeftNewer | R::RightNewer | R::Special),
            Self::LeftNewer => matches!(rel, R::LeftNewer),
            Self::RightNewer => matches!(rel, R::RightNewer),
            Self::LeftNewerOrOnly => matches!(rel, R::LeftNewer | R::LeftOnly),
            Self::RightNewerOrOnly => matches!(rel, R::RightNewer | R::RightOnly),
        }
    }
}

/// 建树的输入开关。扫描与判定各取一组，树本身不引入新设置。
// 不再 `Copy`：`scan.filters` 带四个 String（用户填的包含/排除规则）。
#[derive(Clone, Debug, Default)]
pub struct TreeOptions {
    pub scan: ScanOptions,
    pub judge: JudgeOptions,
    /// 上一轮仍然有效的特别差异登记：行身份 → **首次可疑时**那一侧的修改时间。
    ///
    /// 为什么"首次"而不是"上次"：旧栈的坑就在这儿——基线被刷新覆盖后，
    /// 第二次刷新算出来 d = 0，可疑项被自己洗掉。这里保存首次时间，
    /// 只要这一侧相对它仍是"小幅变动"，标记就一直成立。
    pub marks: std::collections::HashMap<(String, RowKind), i64>,
    /// 上一次刷新时两侧的修改时间（基线）。**首次载入是空的**——
    /// 那时没有"历史"可比，谁都不该被标成可疑。
    pub baseline: std::collections::HashMap<(String, RowKind), (i64, i64)>,
    /// **人工标成「特别差异」的对**（04-§11.10：精确比较比出"不相同"的那一对）：
    /// 行身份 → 标记那一刻两侧的修改时间。
    ///
    /// 为什么不只记行身份：标记要能**自己解除**。用户把一侧同步过去（复制会改 mtime）
    /// 或又改了一次文件，两侧时间就不再等于标记那一刻——那时结论该回到扫描结果
    /// （相同 / 较新 / 独有），橙黄底必须掉。旧栈只记 rel、刷新时无条件重打
    /// （`ReapplySpecialMarks`），所以同步完还挂着橙黄。
    pub special_pairs: std::collections::HashMap<(String, RowKind), (i64, i64)>,
    /// 内容校验缓存（会话级，**二档与三档共用**）。`None` = 每次都真读（关掉开关时就是这样）。
    pub verify_cache: Option<std::sync::Arc<crate::compare::VerifyCache>>,
}

impl PartialEq for TreeOptions {
    /// 缓存是**运行期状态**，不参与"两套选项是否相同"的判断——
    /// 否则同一份配置带不带缓存会被当成两种配置，白重算一遍。
    fn eq(&self, other: &Self) -> bool {
        self.scan == other.scan
            && self.judge == other.judge
            && self.marks == other.marks
            && self.baseline == other.baseline
            && self.special_pairs == other.special_pairs
    }
}

impl Eq for TreeOptions {}

/// 建树产出的特别差异账。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpecialMarks {
    /// 本次仍然有效 / 新检出的：行身份 → 首次可疑时间。
    pub active: std::collections::HashMap<(String, RowKind), i64>,
    /// 其中**本次新检出**的条数（报告要拆"新检出 / 仍然可疑"，否则每次刷新都重弹一遍）。
    pub newly: usize,
    /// 人工标记里**本次仍然有效**的那些（两侧时间与标记那一刻一致）。交回界面接着用。
    pub special_pairs: std::collections::HashMap<(String, RowKind), (i64, i64)>,
}

/// 建树过程里"发生过什么"的账。**静默吞掉的都要能报出来**。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TreeStats {
    /// 真的去枚举了的目录数（两侧合计）。它是"递归有没有跑野"的量具。
    pub dirs_scanned: usize,
    pub skipped_files: usize,
    pub skipped_dirs: usize,
    /// 读不了的目录数（含根）。0 才是正常的。
    pub read_failed: usize,
}

/// 建树结果。`root` 是**虚拟根**（`rel_path` 为空、不出行），`children` 才是第一层。
#[derive(Clone, Debug)]
pub struct TreeOutcome {
    pub root: Node,
    pub stats: TreeStats,
    /// 特别差异登记表的**本次结果**（界面收下、下次刷新再交回来）。
    pub marks: SpecialMarks,
    /// 被取消了：`root` 是**空的**，不要拿它去显示（"取消后不留半成品"）。
    pub cancelled: bool,
    /// 到最后为止的进度。取消时就是"已完成 N"的那个 N。
    pub progress: TreeProgress,
}

/// 建树过程中的进度。
///
/// **有总数**（2026-11-06 起）：开跑前先预扫一次拿总量（`count_totals`），
/// 于是进度条有分母、用户知道还剩多少。早先只报"已经处理了多少"，
/// 目录数一直涨、没有尽头，看着像卡死（搭档实报）。
///
/// 字节数按**两侧合计**统计，与条目数同口径。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeProgress {
    /// 读过的目录数（两侧合计）。
    pub dirs: u64,
    /// 处理过的条目数（两侧合计，含被跳过与单侧的）。
    pub entries: u64,
    /// 处理过的**文件**数（两侧合计，目录不算）。界面报"个文件"用它。
    pub files: u64,
    /// 已处理完的**文件字节数**（两侧合计）。进度条按它走，不按条目数——
    /// 一个 4GB 的镜像和一个小 txt 是"两项"，但等的时间差三个数量级。
    pub bytes: u64,
    /// 预扫得到的总量；`None` = 还在预扫（界面显示"正在统计…"）。
    pub totals: Option<TreeTotals>,
    /// 当前正在处理的文件（相对路径）。哈希大文件时这一格就是唯一的"活着"的证据。
    pub current: Option<std::sync::Arc<str>>,
}

/// 扫描过程中吐给界面的一行（只带行本身，子项随后自己来）。
#[derive(Clone, Debug)]
pub struct LiveRow {
    /// 这一行的节点。`children` 一定是空的——子项会作为后续的 `LiveRow` 单独来。
    pub node: Node,
    pub depth: u16,
    pub has_children: bool,
}

/// 升级完一批之后：把一条新结论按行身份写回树。
///
/// 命中返回 `true`。**类型冲突拆出的两行 `rel_path` 相同**，所以必须连 `kind` 一起比。
pub fn apply_verdict(node: &mut Node, rel: &str, kind: RowKind, v: Verdict) -> bool {
    if node.rel_path == rel && node.kind == kind {
        node.verdict = v;
        node.bubbled = v.status;
        return true;
    }
    for c in &mut node.children {
        if apply_verdict(c, rel, kind, v) {
            return true;
        }
    }
    false
}

/// 一次走树、把**一批**新结论写回去。
///
/// 为什么不是"每行调一次 `apply_verdict`"：那个是"从根开始找这一行"，
/// 一万行就是一万次整树遍历（O(n²)）。这里反过来——按路径建一张表，
/// 走树时顺手取走；表空了就提前收工。
pub fn apply_verdicts(
    node: &mut Node,
    pending: &mut std::collections::HashMap<(String, RowKind), Verdict>,
) -> usize {
    if pending.is_empty() {
        return 0;
    }
    let mut hit = 0;
    if let Some(v) = pending.remove(&(node.rel_path.clone(), node.kind)) {
        node.verdict = v;
        node.bubbled = v.status;
        hit = 1;
    }
    for c in &mut node.children {
        hit += apply_verdicts(c, pending);
        if pending.is_empty() {
            break;
        }
    }
    hit
}

/// 改完之后重算冒泡（`bubbled` / 分侧显示）：**自底向上**，子节点先算好。
///
/// 为什么必须重算：父目录的橙黄底读的是 `bubbled`——子项从"相同"升级成
/// "特别差异"之后，父行不重算就还是黑的，用户会以为差异藏在子目录里。
pub fn refresh_tree(node: &mut Node) {
    for c in &mut node.children {
        refresh_tree(c);
    }
    node.refresh_display();
}

/// 升级遍历的控制：能不能停、报进度、把变了的行吐给界面。
pub struct VerifyControl<'a> {
    pub cancel: &'a crate::cancel::CancelToken,
    /// 有结论的行回调：`(rel_path, kind, 新结论)`。**只回调"变了"的行**。
    pub on_row: Option<&'a dyn Fn(&str, RowKind, Verdict)>,
    /// `(已校验, 总数)`，按时间节流后调用。
    pub on_progress: Option<&'a dyn Fn(u64, u64)>,
}

/// 一次升级遍历的账。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VerifyStats {
    /// 真正去校验了多少行。
    pub checked: u64,
    /// 该验的总数（`checked` 走到它就算完）。
    pub total: u64,
    /// 结论变了的行数（其余是"验过还是相同"）。
    pub changed: u64,
    pub cancelled: bool,
}

/// 把一档（或二档）的树升级成**最终档位**的结论。
///
/// 为什么要有这一趟：三档在 80GB 的目录对上要读五分钟，这段时间里用户只能看空表。
/// 先用一档把**结构和初步结论**摆上屏（秒级），再在后台按行升级——
/// 用户看到的表从"未校验"逐渐变成"已校验"，而不是干等。
///
/// **只升不降**：一档判「较新 / 较旧 / 独有 / 特别差异」的行不进这一趟——
/// 它们不会因为读了内容而改判，白读。只处理"一档说相同、但还没验过内容"的行。
pub fn verify_pass(
    tree: &TreeOutcome,
    left_root: &str,
    right_root: &str,
    opts: &TreeOptions,
    hashes: &dyn ContentHash,
    control: &VerifyControl<'_>,
) -> VerifyStats {
    let target = opts.judge.level as u8;
    let total = count_pending(&tree.root, target);
    let mut st = VerifyStats {
        total,
        ..Default::default()
    };
    let mut last = std::time::Instant::now();
    walk_verify(
        &tree.root,
        left_root,
        right_root,
        opts,
        target,
        hashes,
        control,
        &mut st,
        &mut last,
    );
    st
}

/// 数一数有多少行要验（分母）。走一遍树，纯内存。
fn count_pending(node: &Node, target: u8) -> u64 {
    let mut n = u64::from(needs_verify(node, target));
    for c in &node.children {
        n += count_pending(c, target);
    }
    n
}

/// 这一行要不要再验：两侧都在、是文件、结论是"相同"、且验的档位还不够。
fn needs_verify(node: &Node, target: u8) -> bool {
    !node.is_dir
        && node.left.is_some()
        && node.right.is_some()
        && node.verdict.status.is_same()
        && node.verdict.level_used < target
}

#[allow(clippy::too_many_arguments)]
fn walk_verify(
    node: &Node,
    left_root: &str,
    right_root: &str,
    opts: &TreeOptions,
    target: u8,
    hashes: &dyn ContentHash,
    control: &VerifyControl<'_>,
    st: &mut VerifyStats,
    last: &mut std::time::Instant,
) {
    if st.cancelled || control.cancel.is_cancelled() {
        st.cancelled = true;
        return;
    }
    if needs_verify(node, target) {
        let rel = &node.rel_path;
        let lp = join_abs(left_root, rel);
        let rp = join_abs(right_root, rel);
        let (Some(l), Some(r)) = (node.left.as_ref(), node.right.as_ref()) else {
            return;
        };
        let v = crate::compare::judge_pair(
            opts.judge,
            &l.meta,
            &r.meta,
            Some(&lp),
            Some(&rp),
            hashes,
            opts.verify_cache.as_deref(),
        );
        st.checked += 1;
        // 「验过还是相同」不算变化——但**分辨率**变了（Meta → Full），
        // 界面要靠它把"未校验"的标记摘掉，所以只要 verdict 不同就报。
        if v != node.verdict {
            st.changed += 1;
            if let Some(f) = control.on_row {
                f(rel, node.kind, v);
            }
        }
        if last.elapsed() >= std::time::Duration::from_millis(80) {
            *last = std::time::Instant::now();
            if let Some(f) = control.on_progress {
                f(st.checked, st.total);
            }
        }
    }
    for c in &node.children {
        walk_verify(c, left_root, right_root, opts, target, hashes, control, st, last);
        if st.cancelled {
            return;
        }
    }
}

/// 相对路径拼成绝对路径（根的斜杠规范化与建树一致）。
fn join_abs(root: &str, rel: &str) -> String {
    if rel.is_empty() {
        return root.to_string();
    }
    format!("{}/{}", root.trim_end_matches(['\\', '/']), rel)
}

/// 建树的外部控制：能不能停、做到哪了、总共多少。
pub struct TreeControl<'a> {
    pub cancel: &'a crate::cancel::CancelToken,
    /// 每处理完一批就回报一次。`None` = 不关心进度。
    ///
    /// 用 `Arc<dyn Fn>` 而不是 `&dyn Fn`：**读文件的循环也要能往进度里塞字节**
    /// （见 [`ScanProgressState`]），而它和建树不在同一个借用范围里。
    pub progress: Option<std::sync::Arc<dyn Fn(TreeProgress) + Send + Sync>>,
    /// 预扫出来的总量（`count_totals` 的结果）。有它进度条才有分母。
    pub totals: Option<TreeTotals>,
    /// 共享的进度计数。给了就用它（哈希线程也要往上加字节），没给就自己建一个。
    pub state: Option<std::sync::Arc<ScanProgressState>>,
    /// **边扫边吐行**：每判完一行就回调一次，界面据此把表格一行行填上。
    ///
    /// 为什么不是"扫完再一次给"：八十个 GB 的目录要跑几分钟，这段时间表格空着，
    /// 用户只能盯着一句"正在扫描"（2026-11-06 搭档实报）。吐出来的是**最终顺序**
    /// （前序），所以界面直接往后追加就行，不用二次排序。
    pub live: Option<std::sync::Arc<dyn Fn(LiveRow) + Send + Sync>>,
}

/// 进度的**共享计数**：建树线程写目录/条目/当前文件，读文件的循环写字节。
///
/// 为什么必须是共享的：三档读一个大文件要几十秒，这段时间里建树线程根本没"走完一行"，
/// 进度就冻在上一格（2026-11-06 搭档实报：80GB 的对比卡在 0%）。
/// 字节数只能由真正在读的人加，而读发生在哈希线程里。
#[derive(Debug)]
pub struct ScanProgressState {
    dirs: std::sync::atomic::AtomicU64,
    entries: std::sync::atomic::AtomicU64,
    files: std::sync::atomic::AtomicU64,
    /// 已判完的那些行的字节。
    done: std::sync::atomic::AtomicU64,
    /// **当前这一行正在读的字节**。进度条要边走边涨，就得把它算进去——
    /// 读一个 4GB 的镜像要十几秒，只等"判完再涨"的话那十几秒一直是 0（搭档实报）。
    inflight: std::sync::atomic::AtomicU64,
    current: std::sync::Mutex<Option<std::sync::Arc<str>>>,
    /// 预扫得到的总量。**可以晚到**：预扫与建树现在同时开跑，先出的是行，
    /// 之后才接到分母（2026-11-07）。
    ///
    /// 之前是 `Option<TreeTotals>`（构造时定死），于是只能"先数完再扫"——
    /// 大目录光数一遍就要十几秒，这段时间表格一片空白，正是搭档说的"首次加载明显变长"。
    totals: std::sync::Mutex<Option<TreeTotals>>,
}

impl ScanProgressState {
    pub fn new(totals: Option<TreeTotals>) -> Self {
        Self {
            dirs: Default::default(),
            entries: Default::default(),
            files: Default::default(),
            done: Default::default(),
            inflight: Default::default(),
            current: std::sync::Mutex::new(None),
            totals: std::sync::Mutex::new(totals),
        }
    }

    /// 预扫结束：把分母接上。已经在跑的进度下一步就会带上它，界面由"正在统计…"切到百分比。
    pub fn set_totals(&self, totals: Option<TreeTotals>) {
        if let Ok(mut t) = self.totals.lock() {
            *t = totals;
        }
    }

    /// 拍一张快照给界面。三条计数各读一次，不保证同一瞬间——进度条不需要那么准。
    pub fn snapshot(&self) -> TreeProgress {
        use std::sync::atomic::Ordering::Relaxed;
        TreeProgress {
            dirs: self.dirs.load(Relaxed),
            entries: self.entries.load(Relaxed),
            files: self.files.load(Relaxed),
            // 分子 = 已判完的 + 正在读的。两者不重叠（换行时把 inflight 清零）。
            bytes: self.done.load(Relaxed) + self.inflight.load(Relaxed),
            totals: *self.totals.lock().unwrap_or_else(|e| e.into_inner()),
            current: self.current.lock().ok().and_then(|c| c.clone()),
        }
    }

    pub fn add_dir(&self) {
        self.dirs.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn add_entries(&self, n: u64, files: u64) {
        if n > 0 {
            self.entries.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
        }
        if files > 0 {
            self.files.fetch_add(files, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// 当前这一行**正在读**的字节（哈希线程按块加）。换行时由 `finish_row` 清零。
    pub fn add_inflight(&self, n: u64) {
        if n > 0 {
            self.inflight
                .fetch_add(n, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// 一行判完了：把它的大小记进"已完成"，正在读的归零（不然会重复计）。
    pub fn finish_row(&self, bytes: u64) {
        if bytes > 0 {
            self.done.fetch_add(bytes, std::sync::atomic::Ordering::Relaxed);
        }
        self.inflight.store(0, std::sync::atomic::Ordering::Relaxed);
    }

    /// 一行开始：把"正在读"清零（上一行可能被取消/提前返回，留着就串到这一行）。
    pub fn begin_row(&self) {
        self.inflight.store(0, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn set_current(&self, rel: &str) {
        if let Ok(mut c) = self.current.lock() {
            *c = Some(std::sync::Arc::from(rel));
        }
    }
}

/// 一行的**身份**。展开态、选中集、光标行、滚动锚点都拿它当键。
///
/// **不能只用 `rel_path`**：类型冲突拆出的两行 `rel_path` 完全相同（都是 `x`），
/// 而其中一行可能有子项、另一行没有。用 `rel_path` 当键，展开一行会让另一行
/// 也被当成已展开——定稿 02-§9.5 那句"一个 RelPath 一个展开态、两侧共用"
/// 的前提是"一行两侧"，拆行之后这个前提不再成立。
///
/// 也不用"拼一个带后缀的字符串"：文件名里可能出现任何字符，
/// 拼出来的键迟早和某个真实路径撞上。用类型区分，是唯一不会撞的做法。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RowId<'a> {
    pub rel_path: &'a str,
    pub kind: RowKind,
}

/// 树上的一个节点 = 一行 + 它的子项。
#[derive(Clone, Debug)]
pub struct Node {
    /// 相对根的路径，用 `/` 拼（`sub/a.txt`）。根为空串。
    ///
    /// **它是磁盘相对路径，不是行身份**——行身份用 [`Node::row_id`]。
    pub rel_path: String,
    pub left: Option<RawEntry>,
    pub right: Option<RawEntry>,
    /// 这一行是怎么来的（配对 / 单侧独有 / 类型冲突拆出的上/下半行）。
    pub kind: RowKind,
    /// 条目**自身**状态，不冒泡。
    pub verdict: Verdict,
    /// 这一行是目录语义（下钻与否看它，**不看左侧分组**）。
    pub is_dir: bool,
    /// **显示分组**：这一行排"目录组"还是"文件组"（03-§1.3 规则 1）。
    ///
    /// 与 `is_dir` 是两件事：
    /// - 普通行两者相同；
    /// - **类型冲突拆出的两行都跟随左侧条目**（定稿 03-§8.5），所以
    ///   "左文件 + 右目录"时，右侧那个目录行也进**文件组**——
    ///   `is_dir` 是 `true`（要下钻），`group_is_dir` 是 `false`（跟着左伙伴排队）。
    ///   不这么分，两行会被拆到两个组里，显示上不相邻。
    pub group_is_dir: bool,
    /// 这一侧有没有这一项。**只有根节点**可能 `has_left == true` 而 `left == None`
    /// （根没有条目，它代表"这一侧的根目录"）。
    pub has_left: bool,
    pub has_right: bool,
    pub children: Vec<Node>,
    /// 分侧冒泡显示类别。建树时自底向上填好。
    pub left_disp: SideDisp,
    pub right_disp: SideDisp,
    /// 子树整体冒泡状态。行底色读它。
    pub bubbled: RowStatus,
}

impl Node {
    /// 虚拟根。`has_left` / `has_right` 由左右根路径是否为空决定。
    fn root(left_present: bool, right_present: bool, children: Vec<Node>) -> Self {
        let mut node = Self {
            rel_path: String::new(),
            left: None,
            right: None,
            kind: RowKind::Both,
            verdict: Verdict {
                status: RowStatus::Same(Resolution::Meta),
                level_used: 1,
            },
            is_dir: true,
            group_is_dir: true,
            has_left: left_present,
            has_right: right_present,
            children,
            left_disp: SideDisp::None,
            right_disp: SideDisp::None,
            bubbled: RowStatus::Same(crate::compare::Resolution::Meta),
        };
        node.refresh_display();
        node
    }

    /// 显示名。两侧都有时取左侧（定稿 03-§8.5 固定左侧），单侧只有那一个。
    pub fn name(&self) -> &str {
        if let Some(l) = &self.left {
            &l.name
        } else if let Some(r) = &self.right {
            &r.name
        } else {
            ""
        }
    }

    /// 行身份。**别拿 `rel_path` 当行身份**（见 [`RowId`]）。
    pub fn row_id(&self) -> RowId<'_> {
        RowId {
            rel_path: &self.rel_path,
            kind: self.kind,
        }
    }

    /// 这一行的关系。**先取 bubbled，再收一道**（见模块注释）。
    pub fn relation(&self) -> Relation {
        let rel = Relation::from_status(self.bubbled);
        if self.has_left && self.has_right && rel.is_unique() {
            // 两侧都有 → 关系是「差异」，不是「独有」。
            // 归到 LeftNewer 是定稿的写法：它是关系层唯一的"差异"代表，
            // 颜色层不读这里（颜色走分侧的 left_disp / right_disp）。
            Relation::LeftNewer
        } else {
            rel
        }
    }

    /// 这一行会不会出现在屏幕上（容器目录算"会"）。
    ///
    /// **容器目录**：自身不命中过滤器，但子树里有命中项，于是必须显示出来
    /// ——否则那些命中项无路可达。它出现在屏幕上、但**不计入** `共 N 项`。
    pub fn passes_filter(&self, filter: ViewFilter) -> bool {
        if self.is_dir && !self.children.is_empty() {
            if self.children.iter().any(|c| c.passes_filter(filter)) {
                return true;
            }
            // 子树里没有命中项：目录自身确实有差异时仍留下。
            !self.verdict.status.is_same()
                && filter.passes(Relation::from_status(self.verdict.status))
        } else {
            filter.passes(self.relation())
        }
    }

    /// 完全展开时的行数（不含自己）。`subtree_len() - counts.total == counts.containers`。
    pub fn subtree_len(&self) -> usize {
        self.children
            .iter()
            .map(|c| 1 + c.subtree_len())
            .sum::<usize>()
    }

    /// 这一侧的分侧冒泡：自身状态 + 该侧**有项**的子项，取最严重。
    fn side_disp(&self, left_side: bool) -> SideDisp {
        let present = if left_side { self.has_left } else { self.has_right };
        if !present {
            return SideDisp::None;
        }
        let mut out = base_side_disp(self.verdict.status, left_side);
        if !self.is_dir {
            return out;
        }
        for child in &self.children {
            let child_present = if left_side {
                child.has_left
            } else {
                child.has_right
            };
            if child_present {
                let d = if left_side {
                    child.left_disp
                } else {
                    child.right_disp
                };
                out = more_severe(out, d);
            }
        }
        out
    }

    /// 整行冒泡：本行状态 + 子树，按同一份优先级取最严重。
    ///
    /// `Same` 之间不比分辨率：目录的「相同」永远是"只比过元数据"——
    /// 目录本身不验内容，分辨率为 `Full` 只可能是文件。子项全相同时
    /// 保持父节点自己的 `Same(Meta)`，不冒充"全量验过"。
    fn bubbled_status(&self) -> RowStatus {
        let mut out = self.verdict.status;
        if !self.is_dir {
            return out;
        }
        for child in &self.children {
            if severity(child.bubbled) > severity(out) {
                out = child.bubbled;
            }
        }
        out
    }

    /// 自底向上填三个冒泡字段。**子节点必须先算好**——
    /// `build_level` 是"先递归建子树、再回头调本函数"，天然满足。
    fn refresh_display(&mut self) {
        self.left_disp = self.side_disp(true);
        self.right_disp = self.side_disp(false);
        self.bubbled = self.bubbled_status();
    }
}

/// 冒泡严重度（03-§8.2）：独有 > 特别差异 > 较新/较旧 > 相同。
fn severity(s: RowStatus) -> u8 {
    match s {
        RowStatus::Same(_) => 0,
        RowStatus::LeftNewer | RowStatus::RightNewer => 1,
        RowStatus::SpecialDiff => 2,
        RowStatus::LeftOnly | RowStatus::RightOnly => 3,
    }
}

/// 状态栏的五桶。`total` 是**命中项数**，不是表格行数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub total: usize,
    pub same: usize,
    pub diff: usize,
    /// 只有名字 0 那一侧有的项数（文件夹页从不交换，所以也等于"屏幕左侧独有"）。
    pub only0: usize,
    /// 只有名字 1 那一侧有的项数。
    pub only1: usize,
    pub special: usize,
    /// 容器目录数：显示出来但不计入 `total` 的目录。
    pub containers: usize,
}

/// 按过滤器统计。**与展开状态无关**：藏在折叠目录里的命中项照样计入。
///
/// 一次后序遍历（O(n)）。不用 [`Node::passes_filter`] 逐个问是因为那会退化成
/// O(n · 深度)：十万行的树上每层都重扫子树，慢得没有理由。
pub fn count_tree(root: &Node, filter: ViewFilter) -> Counts {
    let mut counts = Counts::default();
    for child in &root.children {
        walk_count(child, filter, &mut counts);
    }
    counts
}

/// 返回：这棵子树里有没有可见项（父节点据此判断自己要不要当容器留下）。
fn walk_count(node: &Node, filter: ViewFilter, counts: &mut Counts) -> bool {
    let mut child_visible = false;
    for child in &node.children {
        child_visible |= walk_count(child, filter, counts);
    }

    let visible = if node.is_dir && !node.children.is_empty() {
        child_visible
            || (!node.verdict.status.is_same()
                && filter.passes(Relation::from_status(node.verdict.status)))
    } else {
        filter.passes(node.relation())
    };

    if visible {
        let rel = node.relation();
        if filter.passes(rel) {
            counts.total += 1;
            match rel {
                Relation::Same => counts.same += 1,
                Relation::LeftNewer | Relation::RightNewer => counts.diff += 1,
                Relation::LeftOnly => counts.only0 += 1,
                Relation::RightOnly => counts.only1 += 1,
                Relation::Special => counts.special += 1,
            }
        } else {
            counts.containers += 1;
        }
    }
    visible
}

// ---------------------------------------------------------------- 分段增量刷新（T-06 / C-4）

/// 分段刷新结果。
pub struct ScopedOutcome {
    /// 是否真的产了新快照（取消 / 空范围时为 `false`）。
    pub changed: bool,
    /// `affected` 含树里找不到的父目录等无法确定范围的情况：调用方应回退全量扫描。
    pub fallback: bool,
    pub cancelled: bool,
    pub stats: TreeStats,
    pub marks: SpecialMarks,
}

/// **分段增量刷新**：只重建受影响路径的「父目录段」与「被操作子树/新目录子树」，
/// 兄弟子树复用不重扫；祖先链自底向上重算冒泡。旧快照在取消或失败时保持不变。
pub fn refresh_scoped(
    root: &mut Node,
    fs: &dyn FileSystem,
    left_root: &str,
    right_root: &str,
    opts: &TreeOptions,
    hashes: &dyn ContentHash,
    affected: &[String],
    control: Option<&TreeControl<'_>>,
) -> ScopedOutcome {
    let mut norm: Vec<String> = affected
        .iter()
        .map(|s| {
            s.trim()
                .trim_matches(['/', '\\'])
                .replace('\\', "/")
        })
        .filter(|s| !s.is_empty())
        .collect();
    norm.sort_by(|a, b| a.len().cmp(&b.len()).then(a.cmp(b)));
    let mut top: Vec<String> = Vec::new();
    for p in norm {
        if top
            .iter()
            .any(|t| p == *t || p.starts_with(&format!("{t}/")))
        {
            continue;
        }
        if !top.contains(&p) {
            top.push(p);
        }
    }
    if top.is_empty() {
        return ScopedOutcome {
            changed: false,
            fallback: false,
            cancelled: false,
            stats: TreeStats::default(),
            marks: SpecialMarks::default(),
        };
    }
    // 每个父目录段 → 受影响的孩子名字（只用于定位；父段本身会整段重扫）。
    let mut parents: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    let mut fallback = false;
    for p in &top {
        let (par, name) = match p.rsplit_once('/') {
            Some((a, b)) => (a.to_string(), b.to_string()),
            None => (String::new(), p.clone()),
        };
        if !par.is_empty() && !node_is_dir(root, &par) {
            fallback = true;
            break;
        }
        parents.entry(par).or_default().push(name);
    }
    if fallback {
        return ScopedOutcome {
            changed: false,
            fallback: true,
            cancelled: false,
            stats: TreeStats::default(),
            marks: SpecialMarks::default(),
        };
    }
    let rebuild: std::collections::HashSet<String> = top.iter().cloned().collect();

    let mut work = root.clone();
    let mut run = Run::new(control);
    let mut stats = TreeStats::default();
    let old_children = std::mem::take(&mut work.children);
    work.children = sync_level(
        fs,
        old_children,
        left_root,
        right_root,
        "",
        &parents,
        &rebuild,
        opts,
        hashes,
        &mut stats,
        &mut run,
    );
    work.refresh_display();
    run.report();
    if run.cancelled || run.cancel.is_some_and(|c| c.is_cancelled()) {
        return ScopedOutcome {
            changed: false,
            fallback: false,
            cancelled: true,
            stats,
            marks: SpecialMarks::default(),
        };
    }
    *root = work;
    let marks = SpecialMarks {
        active: run.marks_active,
        newly: run.marks_newly,
        special_pairs: run.special_pairs,
    };
    ScopedOutcome {
        changed: true,
        fallback: false,
        cancelled: false,
        stats,
        marks,
    }
}

fn node_is_dir(root: &Node, rel: &str) -> bool {
    find_node(root, rel).is_some_and(|n| n.is_dir)
}

fn sync_level(
    fs: &dyn FileSystem,
    old_children: Vec<Node>,
    left_dir: &str,
    right_dir: &str,
    prefix: &str,
    parents: &std::collections::HashMap<String, Vec<String>>,
    rebuild: &std::collections::HashSet<String>,
    opts: &TreeOptions,
    hashes: &dyn ContentHash,
    stats: &mut TreeStats,
    run: &mut Run<'_>,
) -> Vec<Node> {
    if run.stop() {
        return old_children;
    }
    let order: Vec<(String, RowKind)> = old_children
        .iter()
        .map(|n| (n.rel_path.clone(), n.kind))
        .collect();
    let mut old_map: std::collections::HashMap<(String, RowKind), Node> = old_children
        .into_iter()
        .map(|n| ((n.rel_path.clone(), n.kind), n))
        .collect();

    // 本层不需要重扫：只下钻到含受影响后代的目录，其余原样复用。
    if !parents.contains_key(prefix) {
        let mut out = Vec::with_capacity(order.len());
        for key in order {
            let mut node = old_map.remove(&key).expect("order key exists");
            if node.is_dir {
                let has_deep = parents.keys().any(|p| {
                    p == &node.rel_path || p.starts_with(&format!("{}/", node.rel_path))
                });
                if has_deep {
                    // 祖先自己那一对条目也可能刚变过（复制到原来缺失的一侧会把单侧目录链
                    // 在另一侧建出来）——先按盘上事实刷新，再往下钻。
                    refresh_ancestor_self(fs, &mut node, left_dir, right_dir);
                    let sub_l = sub_dir_for_descent(fs, left_dir, &node.rel_path, node.left.as_ref());
                    let sub_r = sub_dir_for_descent(fs, right_dir, &node.rel_path, node.right.as_ref());
                    node.children = sync_level(
                        fs,
                        node.children.clone(),
                        &sub_l,
                        &sub_r,
                        &node.rel_path,
                        parents,
                        rebuild,
                        opts,
                        hashes,
                        stats,
                        run,
                    );
                    node.refresh_display();
                }
            }
            out.push(node);
        }
        return out;
    }

    // 本层父段整段重扫：两侧目录列表 → 配对 → 判定（与 build_level 同一套口径）。
    let lo = scan_side(fs, left_dir, prefix, &opts.scan, stats, run);
    let ro = scan_side(fs, right_dir, prefix, &opts.scan, stats, run);
    let (rows, _) = pair_rows(&lo.entries, &ro.entries);
    let left_paths = full_paths(&lo.entries, left_dir);
    let right_paths = full_paths(&ro.entries, right_dir);
    let rel_of = |row: &PairRow| -> String {
        let name = row
            .left
            .map(|i| lo.entries[i].name.as_str())
            .or_else(|| row.right.map(|j| ro.entries[j].name.as_str()))
            .unwrap_or("");
        join_rel(prefix, name)
    };
    if let Some(first) = rows.first() {
        run.set_current(&rel_of(first));
    }
    let mut judged = 0usize;
    let verdicts = {
        let run = &mut *run;
        judge_rows_with(
            &JudgeInput {
                options: opts.judge,
                cache: opts.verify_cache.as_deref(),
                left: &lo.entries,
                right: &ro.entries,
                left_paths: &left_paths,
                right_paths: &right_paths,
                rows: &rows,
            },
            hashes,
            |row| {
                let bytes = row
                    .left
                    .map(|i| lo.entries[i].meta.size)
                    .unwrap_or(0)
                    + row
                        .right
                        .map(|j| ro.entries[j].meta.size)
                        .unwrap_or(0);
                let is_file = |i: Option<usize>, side: &[RawEntry]| -> u64 {
                    i.map(|i| u64::from(!side[i].meta.is_dir)).unwrap_or(0)
                };
                run.tick(
                    u64::from(row.left.is_some()) + u64::from(row.right.is_some()),
                    is_file(row.left, &lo.entries) + is_file(row.right, &ro.entries),
                    bytes,
                );
                judged += 1;
                if let Some(next) = rows.get(judged) {
                    run.set_current(&rel_of(next));
                }
                !run.stop()
            },
        )
    };
    if verdicts.is_empty() && !rows.is_empty() {
        run.cancel_now();
        return Vec::new();
    }
    let groups = row_groups(&rows, &lo.entries, &ro.entries);
    let mut left_slots: Vec<Option<RawEntry>> = lo.entries.into_iter().map(Some).collect();
    let mut right_slots: Vec<Option<RawEntry>> = ro.entries.into_iter().map(Some).collect();
    let mut out: Vec<Node> = Vec::with_capacity(rows.len());
    for idx in 0..rows.len() {
        let row = &rows[idx];
        let verdict = verdicts[idx];
        if run.stop() {
            return old_children_placeholder();
        }
        let left = row.left.and_then(|i| left_slots[i].take());
        let right = row.right.and_then(|j| right_slots[j].take());
        let is_dir = left.as_ref().is_some_and(|e| e.meta.is_dir)
            || right.as_ref().is_some_and(|e| e.meta.is_dir);
        let group_is_dir = groups[idx];
        let name = left
            .as_ref()
            .or(right.as_ref())
            .map(|e| e.name.as_str())
            .unwrap_or("");
        let rel_path = join_rel(prefix, name);
        let sub_left = sub_dir(left_dir, left.as_ref());
        let sub_right = sub_dir(right_dir, right.as_ref());
        let mut node = Node {
            rel_path: rel_path.clone(),
            left,
            right,
            kind: row.kind,
            verdict,
            is_dir,
            group_is_dir,
            has_left: row.left.is_some(),
            has_right: row.right.is_some(),
            children: Vec::new(),
            left_disp: SideDisp::None,
            right_disp: SideDisp::None,
            bubbled: verdict.status,
        };
        if is_dir {
            let old = old_map.get(&(rel_path.clone(), row.kind));
            let need_rebuild = rebuild.contains(&rel_path);
            // 和上面的下钻条件同一把尺子：`p == rel_path` 表示**本目录自己**就是受影响
            // 那一层的父段（它的孩子变了），漏了等号就会把整棵子树原样克隆成旧结论。
            let has_deep = parents
                .keys()
                .any(|p| p == &rel_path || p.starts_with(&format!("{rel_path}/")));
            if need_rebuild || old.is_none() {
                node.children = build_level(
                    fs, &sub_left, &sub_right, &rel_path, opts, hashes, stats, run,
                );
            } else if has_deep {
                let old_children = old.map(|n| n.children.clone()).unwrap_or_default();
                node.children = sync_level(
                    fs,
                    old_children,
                    &sub_left,
                    &sub_right,
                    &rel_path,
                    parents,
                    rebuild,
                    opts,
                    hashes,
                    stats,
                    run,
                );
            } else if let Some(old) = old {
                node.children = old.children.clone();
            }
        }
        apply_special_mark(opts, run, &mut node);
        apply_special_pair(opts, run, &mut node);
        node.refresh_display();
        out.push(node);
    }
    out
}

fn old_children_placeholder() -> Vec<Node> {
    Vec::new()
}

// ---------------------------------------------------------------- 全树审计（T-08 / T-1）

/// 审计发现的一条不变量破坏。首条带行身份与期望 / 实际，便于定位。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditIssue {
    pub rel_path: String,
    pub kind: RowKind,
    pub what: &'static str,
    pub expected: String,
    pub actual: String,
}

impl std::fmt::Display for AuditIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "rel_path={:?} kind={} what={} expected={} actual={}",
            self.rel_path,
            self.kind.key(),
            self.what,
            self.expected,
            self.actual
        )
    }
}

impl AuditIssue {
    fn at(node: &Node, what: &'static str, expected: impl Into<String>, actual: impl Into<String>) -> Self {
        Self {
            rel_path: node.rel_path.clone(),
            kind: node.kind,
            what,
            expected: expected.into(),
            actual: actual.into(),
        }
    }
}

/// **纯函数全树审计**（只读、O(n)、纯内存）：返回 `Err` 时带上全部发现的 issue。
///
/// 只检查结构不变量，不读盘、不看是否正在扫描：
/// - 冒泡三字段（`bubbled` / 左侧显示 / 右侧显示）与自底向上重算一致；
/// - `subtree_len() - Counts.total == Counts.containers`，且 `Counts` 等于按 `All` 重算；
/// - `children` 按配对键有序（不区分大小写的自然序）；
/// - 行身份 `(rel_path, kind)` 全局唯一，且类型冲突双行成对紧邻；
/// - `has_left/has_right` 与 `left/right` 一致（虚拟根按"根目录存在"另行判定）；
/// - `verdict.level_used` 不越界，`Same(分辨率)` 与档位一致（Sampled/Full 不得来自一档）。
pub fn audit_tree(root: &Node) -> Result<(), Vec<AuditIssue>> {
    let mut issues: Vec<AuditIssue> = Vec::new();

    // 子树规模 vs Counts。
    let counts = count_tree(root, ViewFilter::All);
    let subtree_len = root.subtree_len();
    let expect_containers = subtree_len.saturating_sub(counts.total);
    if subtree_len < counts.total || expect_containers != counts.containers {
        issues.push(AuditIssue::at(
            root,
            "subtree_len_vs_counts",
            format!("containers={expect_containers}"),
            format!(
                "subtree_len={subtree_len} total={} containers={}",
                counts.total, counts.containers
            ),
        ));
    }

    let mut seen: std::collections::HashSet<(String, RowKind)> = std::collections::HashSet::new();
    audit_node(root, true, &mut issues, &mut seen);

    if issues.is_empty() {
        Ok(())
    } else {
        Err(issues)
    }
}

fn audit_node(
    node: &Node,
    is_root: bool,
    issues: &mut Vec<AuditIssue>,
    seen: &mut std::collections::HashSet<(String, RowKind)>,
) {
    if is_root {
        if !node.rel_path.is_empty() {
            issues.push(AuditIssue::at(node, "root_rel", "", &node.rel_path));
        }
        if node.left.is_some() || node.right.is_some() {
            issues.push(AuditIssue::at(node, "root_entries", "none", "some"));
        }
        if node.kind != RowKind::Both {
            issues.push(AuditIssue::at(node, "root_kind", RowKind::Both.key(), node.kind.key()));
        }
    } else {
        if !seen.insert((node.rel_path.clone(), node.kind)) {
            issues.push(AuditIssue::at(
                node,
                "row_id_unique",
                "unique",
                "duplicate (rel_path+kind)",
            ));
        }
        if node.has_left != node.left.is_some() {
            issues.push(AuditIssue::at(
                node,
                "has_left",
                format!("{}", node.left.is_some()),
                format!("{}", node.has_left),
            ));
        }
        if node.has_right != node.right.is_some() {
            issues.push(AuditIssue::at(
                node,
                "has_right",
                format!("{}", node.right.is_some()),
                format!("{}", node.has_right),
            ));
        }
        let kind_ok = match node.kind {
            RowKind::Both => node.left.is_some() && node.right.is_some(),
            RowKind::LeftOnly | RowKind::ConflictLeft => {
                node.left.is_some() && node.right.is_none()
            }
            RowKind::RightOnly | RowKind::ConflictRight => {
                node.right.is_some() && node.left.is_none()
            }
        };
        if !kind_ok {
            issues.push(AuditIssue::at(
                node,
                "kind_entries",
                format!("consistent with {}", node.kind.key()),
                format!(
                    "left={} right={}",
                    node.left.is_some(),
                    node.right.is_some()
                ),
            ));
        }
    }

    // 判定档位与分辨率的自洽。
    if node.verdict.level_used < 1 || node.verdict.level_used > 3 {
        issues.push(AuditIssue::at(node, "level_used_range", "1..=3", format!("{}", node.verdict.level_used)));
    }
    match node.verdict.status {
        RowStatus::Same(Resolution::Meta) if node.verdict.level_used != 1 => {
            issues.push(AuditIssue::at(
                node,
                "same_meta_level",
                "1",
                format!("{}", node.verdict.level_used),
            ));
        }
        RowStatus::Same(Resolution::Sampled) | RowStatus::Same(Resolution::Full)
            if node.verdict.level_used < 2 =>
        {
            issues.push(AuditIssue::at(
                node,
                "same_content_level",
                ">=2",
                format!("{}", node.verdict.level_used),
            ));
        }
        _ => {}
    }

    // 冒泡三字段与重算一致。
    let bubbled = node.bubbled_status();
    if bubbled != node.bubbled {
        issues.push(AuditIssue::at(
            node,
            "bubbled",
            format!("{bubbled:?}"),
            format!("{:?}", node.bubbled),
        ));
    }
    let left_disp = node.side_disp(true);
    if left_disp != node.left_disp {
        issues.push(AuditIssue::at(node, "left_disp", left_disp.key(), node.left_disp.key()));
    }
    let right_disp = node.side_disp(false);
    if right_disp != node.right_disp {
        issues.push(AuditIssue::at(node, "right_disp", right_disp.key(), node.right_disp.key()));
    }

    for (i, child) in node.children.iter().enumerate() {
        if i > 0 {
            let prev = &node.children[i - 1];
            if crate::compare::name_key_cmp(prev.name(), child.name(), false)
                == Ordering::Greater
            {
                issues.push(AuditIssue::at(
                    child,
                    "children_sorted",
                    format!("<= {:?}", prev.name()),
                    format!("{:?}", child.name()),
                ));
            }
        }
        if child.kind == RowKind::ConflictLeft {
            let paired = node.children.get(i + 1).is_some_and(|n| {
                n.kind == RowKind::ConflictRight && n.rel_path == child.rel_path
            });
            if !paired {
                issues.push(AuditIssue::at(
                    child,
                    "conflict_pair",
                    "ConflictRight follows",
                    "missing",
                ));
            }
        }
        if child.kind == RowKind::ConflictRight {
            let paired = i > 0
                && node.children[i - 1].kind == RowKind::ConflictLeft
                && node.children[i - 1].rel_path == child.rel_path;
            if !paired {
                issues.push(AuditIssue::at(
                    child,
                    "conflict_pair",
                    "ConflictLeft precedes",
                    "missing",
                ));
            }
        }
        audit_node(child, false, issues, seen);
    }
}

/// `PC_STRICT` 解析（与文本页同一口径）：`1` 强开、`0`/空/false 强关、未设时 debug 开 release 关。
pub fn strict_tree_enabled_from(value: Option<&str>, debug_build: bool) -> bool {
    match value {
        Some(v) => !(v.is_empty() || v == "0" || v.eq_ignore_ascii_case("false")),
        None => debug_build,
    }
}

/// 树审计的 `PC_STRICT` 开关（进程内只解析一次）。
pub fn strict_tree_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let env = std::env::var("PC_STRICT").ok();
        strict_tree_enabled_from(env.as_deref(), cfg!(debug_assertions))
    })
}

/// **仅在快照变化点**调用：审计失败直接 panic，带首条 issue 与 `strict:tree` 标记。
/// 开关关闭时只做一次原子读，零扫描开销。
pub fn audit_tree_strict(root: &Node, site: &str) {
    if !strict_tree_on() {
        return;
    }
    if let Err(issues) = audit_tree(root) {
        let first = &issues[0];
        panic!(
            "PC_STRICT[{site}] strict:tree audit failed ({} issue(s)): {first}",
            issues.len()
        );
    }
}

/// 建树。两侧根路径都可以为空（"这一侧压根没有"），空侧不算读失败。
pub fn build_tree(
    fs: &dyn FileSystem,
    left_root: &str,
    right_root: &str,
    opts: &TreeOptions,
    hashes: &dyn ContentHash,
) -> TreeOutcome {
    build_tree_controlled(fs, left_root, right_root, opts, hashes, None)
}

/// 带取消与进度的建树。
///
/// **取消检查在批次边界上**（`pc_core::cancel::DEFAULT_BATCH`），不是只在入口：
/// 只在入口查就是旧栈"点取消要等 8 秒"的来源。
///
/// 取消后返回**空树**（`cancelled = true`），不返回半成品——
/// 半棵树拿去显示，用户会以为剩下的都没差异。
pub fn build_tree_controlled(
    fs: &dyn FileSystem,
    left_root: &str,
    right_root: &str,
    opts: &TreeOptions,
    hashes: &dyn ContentHash,
    control: Option<&TreeControl<'_>>,
) -> TreeOutcome {
    let mut run = Run::new(control);
    let mut stats = TreeStats::default();
    let children = build_level(fs, left_root, right_root, "", opts, hashes, &mut stats, &mut run);
    // 收尾报一次进度：小目录走不满一个批次，不报的话进度条一直停在 0。
    run.report();
    let marks = SpecialMarks {
        active: std::mem::take(&mut run.marks_active),
        newly: run.marks_newly,
        special_pairs: std::mem::take(&mut run.special_pairs),
    };
    if run.cancelled {
        return TreeOutcome {
            root: Node::root(!left_root.is_empty(), !right_root.is_empty(), Vec::new()),
            stats,
            // 取消：这一轮什么都没验，账目原样交回（不留半成品）。
            marks: SpecialMarks::default(),
            cancelled: true,
            progress: run.state.snapshot(),
        };
    }
    TreeOutcome {
        root: Node::root(!left_root.is_empty(), !right_root.is_empty(), children),
        stats,
        marks,
        cancelled: false,
        progress: run.state.snapshot(),
    }
}

/// 一次建树的记账 + 取消检查。
struct Run<'a> {
    cancel: Option<&'a crate::cancel::CancelToken>,
    live: Option<std::sync::Arc<dyn Fn(LiveRow) + Send + Sync>>,
    progress_fn: Option<std::sync::Arc<dyn Fn(TreeProgress) + Send + Sync>>,
    /// 共享计数：哈希线程也会往上加字节（见 `ScanProgressState`）。
    state: std::sync::Arc<ScanProgressState>,
    /// 距上次检查攒了多少条目。
    pending: u64,
    /// 上次汇报的时刻。
    ///
    /// **只按条目数攒批是不够的**：三档会在 `judge_rows` 里连着读好几个大文件，
    /// 那一段一个条目都不"完成"，于是界面一直停在"0 个目录 / 0 个条目"，
    /// 取消也点不动（2026-11-05 搭档实报：39G、三档、一分钟还是 0）。
    /// 所以再加一道**时间**阈值：100ms 到了就报一次、查一次取消。
    last_report: std::time::Instant,
    cancelled: bool,
    /// 本次仍然有效的特别差异（行身份 → 首次可疑时间），由 `apply_special_mark` 填。
    marks_active: std::collections::HashMap<(String, RowKind), i64>,
    /// 人工标记里仍然有效的（见 `TreeOptions::special_pairs`）。
    special_pairs: std::collections::HashMap<(String, RowKind), (i64, i64)>,
    /// 本次新检出的条数。
    marks_newly: usize,
}

/// 两次汇报之间的最长间隔。
const REPORT_EVERY: std::time::Duration = std::time::Duration::from_millis(100);

impl<'a> Run<'a> {
    fn new(control: Option<&'a TreeControl<'a>>) -> Self {
        // 特别差异账从这里开始记，建完树由 `build_tree_controlled` 收走。
        let state = control.and_then(|c| c.state.clone()).unwrap_or_else(|| {
            std::sync::Arc::new(ScanProgressState::new(control.and_then(|c| c.totals)))
        });
        Self {
            cancel: control.map(|c| c.cancel),
            live: control.and_then(|c| c.live.clone()),
            progress_fn: control.and_then(|c| c.progress.clone()),
            state,
            pending: 0,
            last_report: std::time::Instant::now(),
            cancelled: false,
            marks_active: std::collections::HashMap::new(),
            marks_newly: 0,
            special_pairs: std::collections::HashMap::new(),
        }
    }

    /// 处理了 `n` 个条目、`bytes` 个文件字节（一行两侧都可能有，所以不是恒等于 1）。
    /// 够一批**或者够 100ms** 就报进度 + 查取消。
    fn tick(&mut self, n: u64, files: u64, bytes: u64) {
        self.state.add_entries(n, files);
        self.state.finish_row(bytes);
        self.pending += n;
        if self.pending >= crate::cancel::DEFAULT_BATCH || self.due() {
            self.pending = 0;
            self.flush();
        }
    }

    /// 记下"正在处理哪个文件"：哈希大文件时，进度条可能好几十秒不动，
    /// 这一格是用户唯一能看出"它还在干活"的地方。
    fn set_current(&mut self, rel: &str) {
        self.state.begin_row();
        self.state.set_current(rel);
    }

    /// 读完一个目录。**也顺手报一次**：一个目录里可能只有几个大文件，
    /// 「条目批」永远攒不满，但用户该看到"目录数在涨、还活着"。
    fn dir_done(&mut self) {
        self.state.add_dir();
        if self.due() {
            self.flush();
        }
    }

    fn due(&self) -> bool {
        self.last_report.elapsed() >= REPORT_EVERY
    }

    fn flush(&mut self) {
        self.last_report = std::time::Instant::now();
        self.report();
        if self.cancel.is_some_and(|c| c.is_cancelled()) {
            self.cancelled = true;
        }
    }

    fn report(&self) {
        if let Some(f) = &self.progress_fn {
            f(self.state.snapshot());
        }
    }

    /// 外部发现"该停"（例如读文件的循环返回了取消）时置位。
    fn cancel_now(&mut self) {
        self.cancelled = true;
    }

    fn stop(&self) -> bool {
        self.cancelled
    }
}

/// 建一层：读 → 配对 → 判定 → 建节点 → 对目录递归。
fn build_level(
    fs: &dyn FileSystem,
    left_dir: &str,
    right_dir: &str,
    prefix: &str,
    opts: &TreeOptions,
    hashes: &dyn ContentHash,
    stats: &mut TreeStats,
    run: &mut Run<'_>,
) -> Vec<Node> {
    // 进了这一层就查一次：上一层的最后一批可能刚好跨过取消。
    // 取消后返回空，让父层跟着收手（已建的子树会被 drop 掉，不留半成品）。
    if run.stop() {
        return Vec::new();
    }
    // 两个前缀是同一串（相对路径按"配对后的名字"算，两侧一致），
    // 过滤规则里的 `sub\*.log` 靠它才匹配得上。
    let lo = scan_side(fs, left_dir, prefix, &opts.scan, stats, run);
    let ro = scan_side(fs, right_dir, prefix, &opts.scan, stats, run);
    let (rows, _) = pair_rows(&lo.entries, &ro.entries);

    let left_paths = full_paths(&lo.entries, left_dir);
    let right_paths = full_paths(&ro.entries, right_dir);
    // 判之前先把"当前文件"摆上：哈希一个大文件时进度条会停在那儿，
    // 这一格是用户唯一能看出"它还在干活"的地方。
    let rel_of = |row: &PairRow| -> String {
        let name = row
            .left
            .map(|i| lo.entries[i].name.as_str())
            .or_else(|| row.right.map(|j| ro.entries[j].name.as_str()))
            .unwrap_or("");
        join_rel(prefix, name)
    };
    if let Some(first) = rows.first() {
        run.set_current(&rel_of(first));
    }
    // 逐行判，判完一行就记账（报进度 + 查取消）：三档判一行可能读掉几个 GB，
    // 整层判完才记账的话界面会一直停在 0。
    let mut judged = 0usize;
    let verdicts = {
        let run = &mut *run;
        judge_rows_with(
            &JudgeInput {
                options: opts.judge,
                cache: opts.verify_cache.as_deref(),
                left: &lo.entries,
                right: &ro.entries,
                left_paths: &left_paths,
                right_paths: &right_paths,
                rows: &rows,
            },
            hashes,
            |row| {
                let bytes = row
                    .left
                    .map(|i| lo.entries[i].meta.size)
                    .unwrap_or(0)
                    + row
                        .right
                        .map(|j| ro.entries[j].meta.size)
                        .unwrap_or(0);
                // 条目数含目录，"文件数"只数文件——界面那两处报的是后者。
                let is_file = |i: Option<usize>, side: &[RawEntry]| -> u64 {
                    i.map(|i| u64::from(!side[i].meta.is_dir)).unwrap_or(0)
                };
                run.tick(
                    u64::from(row.left.is_some()) + u64::from(row.right.is_some()),
                    is_file(row.left, &lo.entries) + is_file(row.right, &ro.entries),
                    bytes,
                );
                // 这一行判完了 → "当前文件"推进到下一行（等它读大文件时显示的是它自己）。
                judged += 1;
                if let Some(next) = rows.get(judged) {
                    run.set_current(&rel_of(next));
                }
                // 记账时可能已经发现"该停了"（批次到了、令牌已置位）——让判定别继续。
                !run.stop()
            },
        )
    };
    // 判定中途被叫停（三档在读大文件时用户按了取消）：这一层放弃，往上收手。
    // 空判定 + 非空行集 = 取消；空目录本来就没有行，不在此列。
    if verdicts.is_empty() && !rows.is_empty() {
        run.cancel_now();
        return Vec::new();
    }

    // 条目按行取走后会从槽里消失：`take` 而不是 `clone`，十万行时省一遍名字复制。
    // 分组要先算：它读的是条目本身，槽里的条目一旦被 `take` 走就没了。
    let groups = row_groups(&rows, &lo.entries, &ro.entries);
    let mut left_slots: Vec<Option<RawEntry>> = lo.entries.into_iter().map(Some).collect();
    let mut right_slots: Vec<Option<RawEntry>> = ro.entries.into_iter().map(Some).collect();

    // **吐行的顺序 = 屏幕上的顺序**，不是配对顺序。
    // `children` 的顺序是引擎口径（配对顺序，判据拿它验"排序键只有名称"），
    // 而屏幕上是文件夹在前（分组要到 `flatten::emit_level` 才做）。流式行是直接往
    // 表格里追加的，两边顺序不一致就会看到"文件插在目录中间"，扫完投影时整表再跳一次。
    // 所以：**遍历按显示顺序、落地仍按配对下标**——树的顺序一个字节都不动。
    let mut order: Vec<usize> = Vec::with_capacity(rows.len());
    order.extend((0..rows.len()).filter(|&i| groups[i]));
    order.extend((0..rows.len()).filter(|&i| !groups[i]));

    let mut nodes: Vec<Option<Node>> = (0..rows.len()).map(|_| None).collect();
    for idx in order {
        let row = &rows[idx];
        let verdict = verdicts[idx];
        // 记账已经在 `judge_rows_with` 的回调里做过（判一行记一次），这里只查停。
        if run.stop() {
            return Vec::new();
        }
        let left = row.left.and_then(|i| left_slots[i].take());
        let right = row.right.and_then(|j| right_slots[j].take());

        let is_dir = left.as_ref().is_some_and(|e| e.meta.is_dir)
            || right.as_ref().is_some_and(|e| e.meta.is_dir);
        // 显示分组：普通行就是 is_dir；类型冲突的两行**都跟随左侧条目**
        // （03-§8.5），否则两行会被拆进两个组、显示上不相邻。
        let group_is_dir = groups[idx];
        let name = left
            .as_ref()
            .or(right.as_ref())
            .map(|e| e.name.as_str())
            .unwrap_or("");
        let rel_path = join_rel(prefix, name);

        // 子目录路径要在把条目搬进 `node` 之前算好。
        let sub_left = sub_dir(left_dir, left.as_ref());
        let sub_right = sub_dir(right_dir, right.as_ref());
        let mut node = Node {
            rel_path,
            left,
            right,
            kind: row.kind,
            verdict,
            is_dir,
            group_is_dir,
            has_left: row.left.is_some(),
            has_right: row.right.is_some(),
            children: Vec::new(),
            left_disp: SideDisp::None,
            right_disp: SideDisp::None,
            bubbled: verdict.status,
        };
        // **先吐这一行，再下钻**：前序保证"父在子前"，界面直接往后追加就是最终顺序。
        // 子项会作为后续的 `LiveRow` 单独到来（这里的快照 children 为空）。
        if let Some(sink) = &run.live {
            sink(LiveRow {
                node: node.clone(),
                depth: rel_depth(&node.rel_path),
                has_children: is_dir,
            });
        }
        // 下钻：哪一侧是目录就从哪一侧进（独有目录只有一侧）。
        // 类型冲突拆出的两行各自看自己那一侧——见模块注释里与旧栈的差异。
        // 路径先复制一份：`node` 已经拿走了 `rel_path`，而这里还要往下传。
        let sub_path = node.rel_path.clone();
        if is_dir {
            node.children =
                build_level(fs, &sub_left, &sub_right, &sub_path, opts, hashes, stats, run);
        }
        // P4：历史可疑落到状态上（改 Status 再冒泡，不只改底色——
        // 旧栈踩过"整行黄着、状态列还是 =、统计说特别 0"）。
        apply_special_mark(opts, run, &mut node);
        // 人工标记**放在后面**：它压过上面那条"两侧时间一致就解除"——
        // 用户已经逐字节看过这两个文件不一样，时间一致只说明拷贝时保留了时间戳。
        apply_special_pair(opts, run, &mut node);
        node.refresh_display();
        nodes[idx] = Some(node);
    }
    // 回到配对顺序交付：`children` 的顺序是引擎口径，界面分组是显示层的事。
    nodes
        .into_iter()
        .map(|n| n.expect("每一行都要落回配对位置"))
        .collect()
}

/// 每行归哪个显示组（`true` = 文件夹组）。
///
/// **整层先算一遍再遍历**：显示顺序（文件夹在前）要靠它排，而它原本是在
/// 建节点的循环里顺手算的——先有鸡还是先有蛋。
///
/// 类型冲突拆出的两行**都跟随左侧条目**（03-§8.5）：只有上半行拿得到左侧条目，
/// 所以下半行照抄上一行算出来的组，否则两行会被拆进两个组、显示上不相邻。
fn row_groups(rows: &[PairRow], left: &[RawEntry], right: &[RawEntry]) -> Vec<bool> {
    let dir_of = |e: &RawEntry| e.meta.is_dir;
    let mut out = Vec::with_capacity(rows.len());
    let mut pending: Option<bool> = None;
    for row in rows {
        let g = match row.kind {
            RowKind::ConflictRight => pending.unwrap_or(false),
            RowKind::ConflictLeft => {
                let g = row.left.map(|i| dir_of(&left[i])).unwrap_or(false);
                pending = Some(g);
                g
            }
            _ => {
                row.left.map(|i| dir_of(&left[i])).unwrap_or(false)
                    || row.right.map(|j| dir_of(&right[j])).unwrap_or(false)
            }
        };
        out.push(g);
    }
    out
}

/// 把"历史可疑"落到这一行上（P4）。
///
/// 两条来源都要，保留条件却不同：
/// - **新证据**：这一侧相对*上次刷新*的修改时间变过、幅度在容差内 → 检出，首次建立原始时间；
/// - **旧登记**：相对*首次可疑时间*没再动过 → 保留
///   （这一条治的就是"第二次刷新把自己洗掉"）。
///
/// 结论已经说得清楚时一律让位：
/// - 一侧没了（独有）→ 不标；
/// - 时间差超出容差（较新 / 较旧）→ 不标（04-§5.2.2 明确要求解除）；
/// - 判定层已经判成特别差异（时间相同、内容不同）→ 不标：那个结论每次扫描都重算得一样，
///   没有"记住"的必要，登记表只管"档位判定说相同、但历史上有小幅变动"这一种；
/// - 两侧**完全一致**（修改时间一模一样）→ 用户同步过了 → 解除。
///
/// **标记只解释结论，不能覆盖结论。**
fn apply_special_mark(opts: &TreeOptions, run: &mut Run<'_>, node: &mut Node) {
    if node.is_dir {
        // 目录不参与：批量复制会把整棵目录树误报成可疑（04-§5.2.2）。
        return;
    }
    // 只有"档位判定为相同"的行才需要这张表 —— 其余结论已经说清楚了。
    if !node.verdict.status.is_same() {
        return;
    }
    let key = (node.rel_path.clone(), node.kind);
    let tol = i64::from(opts.judge.tolerance_sec) * 1_000_000_000;
    // 新证据要"变过"（d > 0）；旧登记只要"仍在区间内"（d 可以为 0）——
    // 文件从首次检出后没再动，标记必须留住（这正是旧栈被洗掉的那种情形）。
    let changed = |now: Option<i64>, base: i64| -> bool {
        now.is_some_and(|n| {
            let d = (n - base).abs();
            d > 0 && d <= tol
        })
    };
    // 旧登记只在"这一侧**根本没动过**"时才压过结论（严格相等）：
    // 用户同步（复制会改 mtime）或再改一次（fresh 会接住）都不走这条——
    // 那正是"按比较标准重新评价"，不是无脑保留。
    let still = |now: Option<i64>, orig: i64| -> bool { now == Some(orig) };
    let l_now = node.left.as_ref().map(|e| e.meta.mtime_ns);
    let r_now = node.right.as_ref().map(|e| e.meta.mtime_ns);

    // 两侧**完全一致**（修改时间一模一样）＝ 用户同步过了：复制 / 覆盖会连时间一起带过去。
    //
    // 这一条不能省，也不能用"档位判定为相同"代替：容差内的"相同"（l=1001, r=1000）
    // 正是可疑项**本身**。少了它，用户把文件复制到另一侧之后，那一侧的新时间相对基线
    // 又落在容差内 → 被判成"新证据"、标记继续挂着，直到用户再改一次文件 ——
    // 旧栈"同步完橙黄底还挂着"说的就是这个。
    if matches!((l_now, r_now), (Some(l), Some(r)) if l == r) {
        return;
    }

    let fresh = opts
        .baseline
        .get(&key)
        .is_some_and(|(bl, br)| changed(l_now, *bl) || changed(r_now, *br));
    let orig = opts.marks.get(&key).copied();
    let holds = orig.is_some_and(|o| still(l_now, o) || still(r_now, o));
    if !(fresh || holds) {
        return;
    }
    if fresh && orig.is_none() {
        run.marks_newly += 1;
    }
    run.marks_active
        .insert(key, orig.unwrap_or_else(|| l_now.or(r_now).unwrap_or(0)));
    if !matches!(node.verdict.status, RowStatus::SpecialDiff) {
        node.verdict.status = RowStatus::SpecialDiff;
    }
}

/// 人工标的「特别差异」：用户用精确比较看过这一对，结论是"不相同"。
///
/// 与上面那条可疑项判定**各管一段**：
/// - 可疑项是"时间在容差内动过"，靠历史基线猜；
/// - 这一条是"用户亲眼看过的不同"，不用猜，但必须**能自己解除**。
///
/// 解除的四条（04-§11.10 那份清单在这里落地）：
///
/// | 情形 | 判据 | 结果 |
/// | --- | --- | --- |
/// | 有人改过文件 / 同步过 | 两侧时间 ≠ 标记那一刻 | 不收进 active → 解除 |
/// | 一侧被删 | `left` / `right` 少一个 | 同上 |
/// | 二档及以上验成「相同」 | `level_used >= 2 && is_same()` | 同上（内容说了算） |
/// | 结论已是较新 / 较旧 / 独有 | 显式列举这三档 | 不覆盖，也不记账（结论已经说清楚） |
///
/// **准入是"结论没说清楚"而不是"结论是相同"**（2026-11-09 修）：判定层自己
/// 判出特别差异时照样要记账，否则降回一档就再也想不起来（见函数末尾的注释）。
///
/// 旧栈只记 rel、刷新时无条件重打（`ReapplySpecialMarks`），所以同步完橙黄还挂着；
/// 记下时间戳之后，这条标记和 P4 的可疑项一样会自己掉。
fn apply_special_pair(opts: &TreeOptions, run: &mut Run<'_>, node: &mut Node) {
    if node.is_dir {
        // 目录不参与：与可疑项同一条口径（批量复制会把整棵目录树误报）。
        return;
    }
    let key = (node.rel_path.clone(), node.kind);
    let Some(&(lm, rm)) = opts.special_pairs.get(&key) else {
        return;
    };
    let l_now = node.left.as_ref().map(|e| e.meta.mtime_ns);
    let r_now = node.right.as_ref().map(|e| e.meta.mtime_ns);
    // 谁动过、或一侧没了 → 这是新的事实，标记作废（不进 active 就自动解除）。
    if l_now != Some(lm) || r_now != Some(rm) {
        return;
    }
    // 二档及以上真读过内容，且判「相同」→ 与用户的核实矛盾，以内容为准。
    if node.verdict.level_used >= 2 && node.verdict.status.is_same() {
        return;
    }
    // 只有「结论已经说清楚」（较新 / 较旧 / 独有）才拒绝盖上去。
    //
    // **判成特别差异的也要收**：这一条以前写的是 `!is_same() { return; }`，等于
    // 只要结论不是"相同"就把账丢掉。两个实测出来的坑（2026-11-09）：
    // ① 升到二档、判定层自己说内容不同 → 账在升档那一轮丢了，降回一档这一行
    //    按元数据判"相同"，用户亲眼看过的结论想不起来；
    // ② 同一行既是「历史可疑」又有人工标记（F7 查阅 → 精确比较 → 比出不同，
    //    正是定稿设计的流程）→ `apply_special_mark` 先跑、先把 status 改成
    //    特别差异，账就被挤掉了；可疑期一过，橙黄和结论一起消失。
    // 准入该看的是"结论说清楚没有"，不是"结论是不是相同"。
    if matches!(
        node.verdict.status,
        RowStatus::LeftNewer | RowStatus::RightNewer | RowStatus::LeftOnly | RowStatus::RightOnly
    ) {
        return;
    }
    run.special_pairs.insert(key, (lm, rm));
    node.verdict.status = RowStatus::SpecialDiff;
}

/// 按**行身份**找节点：类型冲突拆出的两行 rel 相同、kind 不同，
/// 只按 rel 找会打到另一行上去（界面上看着像"标了没反应"）。
pub fn find_row<'a>(root: &'a Node, rel_path: &str, kind: RowKind) -> Option<&'a Node> {
    fn walk<'a>(node: &'a Node, rel: &str, kind: RowKind) -> Option<&'a Node> {
        for c in &node.children {
            if c.rel_path == rel && c.kind == kind {
                return Some(c);
            }
            if let Some(hit) = walk(c, rel, kind) {
                return Some(hit);
            }
        }
        None
    }
    walk(root, rel_path, kind)
}

fn find_row_mut<'a>(root: &'a mut Node, rel_path: &str, kind: RowKind) -> Option<&'a mut Node> {
    // 先确认在不在（不可变借用），再拿可变引用：两段分开写，借用检查器才放行。
    find_row(root, rel_path, kind)?;
    fn walk<'a>(node: &'a mut Node, rel: &str, kind: RowKind) -> Option<&'a mut Node> {
        if let Some(pos) = node
            .children
            .iter()
            .position(|c| c.rel_path == rel && c.kind == kind)
        {
            return Some(&mut node.children[pos]);
        }
        for c in &mut node.children {
            if let Some(hit) = walk(c, rel, kind) {
                return Some(hit);
            }
        }
        None
    }
    walk(root, rel_path, kind)
}

/// 这一对**当前**两侧的修改时间（纳秒），两侧都在才返回。
///
/// 标记就是拿它当指纹：界面标的那一刻记下来，下次建树时对不上就解除。
pub fn pair_mtimes(root: &Node, rel_path: &str, kind: RowKind) -> Option<(i64, i64)> {
    let node = find_row(root, rel_path, kind)?;
    let l = node.left.as_ref()?.meta.mtime_ns;
    let r = node.right.as_ref()?.meta.mtime_ns;
    Some((l, r))
}

/// 就地标成「特别差异」（不重建树）。
///
/// 给"用户刚比完一对、结论是不相同"这一刻用：重建要重扫整棵树，而这里只需改一个
/// 节点，再用 [`refresh_tree`] 自底向上重算冒泡——父目录的橙黄底读的是 `bubbled`，
/// 不重算的话差异会藏在子目录里看不见（旧栈 `RecomputeAncestors` 同一个意思）。
///
/// 返回 `false` = 这一行**不该标**（不存在 / 结论已经是较新·较旧·独有）。
pub fn mark_special_pair(root: &mut Node, rel_path: &str, kind: RowKind) -> bool {
    let Some(node) = find_row_mut(root, rel_path, kind) else {
        return false;
    };
    // 目录不参与：与建树时那条口径一致（批量复制会把整棵目录树误报成可疑）。
    if node.is_dir {
        return false;
    }
    // 标记只在"档位判定为相同"的行上成立（04-§11.10 的解除清单：较新 / 较旧 /
    // 独有都是"结论已经说清楚"，不该被标记盖住）。
    if !node.verdict.status.is_same() {
        return false;
    }
    node.verdict.status = RowStatus::SpecialDiff;
    refresh_tree(root);
    true
}

/// 批量标特别差异（T-07 / C-6 树侧）：只改叠层与节点显示，**不读盘、不重扫**。
///
/// 对每个 `(rel, kind)` 再过滤一次资格（与 [`mark_special_pair`] 同口径：行存在、
/// 非目录、两侧都有、当前结论仍为「相同」）；不合资格的静默丢弃。
/// 全部标完只做**一次** `refresh_tree` 自底向上重算冒泡。返回实际标上的键（去重）。
pub fn apply_special_marks(root: &mut Node, keys: &[(String, RowKind)]) -> Vec<(String, RowKind)> {
    let mut applied: Vec<(String, RowKind)> = Vec::new();
    for (rel, kind) in keys {
        let qualified = find_row(root, rel, *kind).is_some_and(|n| {
            !n.is_dir
                && n.left.is_some()
                && n.right.is_some()
                && n.verdict.status.is_same()
        });
        if !qualified {
            continue;
        }
        if let Some(node) = find_row_mut(root, rel, *kind) {
            node.verdict.status = RowStatus::SpecialDiff;
            applied.push((rel.clone(), *kind));
        }
    }
    if !applied.is_empty() {
        refresh_tree(root);
    }
    applied
}

/// 相对路径的层级：根层是 0，`a\b` 是 2。**只给"边扫边吐行"算缩进用**。
fn rel_depth(rel: &str) -> u16 {
    // 根层的条目没有分隔符 → 0。**不能 +1**：那样根行会变成第 1 层，
    // 界面按"祖先展开"过滤时会把第二行起全挡掉（实测只有第一行进表）。
    rel.chars()
        .filter(|c| *c == '/' || *c == '\\')
        .count() as u16
}

/// 读一层的一侧。**空路径 = 这一侧没有这一项**，返回空结果且不算读失败。
fn scan_side(
    fs: &dyn FileSystem,
    dir: &str,
    prefix: &str,
    opts: &ScanOptions,
    stats: &mut TreeStats,
    run: &mut Run<'_>,
) -> ScanOutcome {
    if dir.is_empty() {
        return ScanOutcome::default();
    }
    stats.dirs_scanned += 1;
    run.dir_done();
    let out = scan_dir_at(fs, dir, prefix, opts);
    if out.read_failed {
        stats.read_failed += 1;
    }
    stats.skipped_files += out.skipped_files;
    stats.skipped_dirs += out.skipped_dirs;
    out
}

/// 条目的完整路径。core 只做字符串拼接，不认识平台路径类型。
fn full_paths(entries: &[RawEntry], dir: &str) -> Vec<String> {
    entries.iter().map(|e| join_path(dir, &e.name)).collect()
}

fn join_path(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        return name.to_string();
    }
    format!("{}/{name}", dir.trim_end_matches(['\\', '/']))
}

/// 子目录路径。这一侧没有、或这一侧不是目录 → 空串（下游据此跳过扫描）。
fn sub_dir(parent: &str, entry: Option<&RawEntry>) -> String {
    match entry {
        Some(e) if e.meta.is_dir => join_path(parent, &e.name),
        _ => String::new(),
    }
}

/// 下钻旧节点时，把**祖先节点自己**的一对条目按盘上现状对齐一遍。
///
/// 局部刷新的 `affected` 只列"内容变过的目录"；但一次复制/粘贴/改名还会让原来只在
/// 一侧的祖先目录在另一侧新长出来（例：把 `deep/nest/x.txt` 复制到右侧，右侧同时
/// 长出 `deep` 与 `deep/nest`）。旧节点右侧还是 `None`，只重扫子树不改它自己，
/// 界面上 `deep` 那一行就永远停在「仅左侧」。这里只探两侧是否存在同名目录
/// （每层 2 次 stat，不扫目录内容），只有"两侧有无"的集合变了才重写节点自身字段；
/// 没变就保持原样（不碰已有条目的元数据，也不白改结论）。
fn refresh_ancestor_self(fs: &dyn FileSystem, node: &mut Node, left_dir: &str, right_dir: &str) {
    let name = node
        .rel_path
        .rsplit('/')
        .next()
        .unwrap_or(&node.rel_path)
        .to_string();
    let probe = |side_dir: &str| -> Option<RawEntry> {
        // 这一侧前缀为空 = 这一层目录在本侧根本不存在（不要拿相对路径去问盘）。
        if side_dir.is_empty() {
            return None;
        }
        let p = join_path(side_dir, &name);
        if fs.is_dir(&p) == Some(true) {
            let meta = fs.meta(&p).unwrap_or(crate::integration::EntryMeta {
                is_dir: true,
                size: 0,
                mtime_ns: 0,
            });
            Some(RawEntry { name: name.clone(), meta })
        } else {
            None
        }
    };
    let now_left = probe(left_dir);
    let now_right = probe(right_dir);
    let had_left = node.left.is_some();
    let had_right = node.right.is_some();
    if now_left.is_some() == had_left && now_right.is_some() == had_right {
        return;
    }
    node.left = now_left;
    node.right = now_right;
    node.has_left = node.left.is_some();
    node.has_right = node.right.is_some();
    node.is_dir = true;
    node.group_is_dir = true;
    node.kind = match (node.has_left, node.has_right) {
        (true, true) => RowKind::Both,
        (true, false) => RowKind::LeftOnly,
        (false, true) => RowKind::RightOnly,
        (false, false) => RowKind::Both,
    };
    node.verdict = match node.kind {
        RowKind::LeftOnly | RowKind::ConflictLeft => Verdict {
            status: RowStatus::LeftOnly,
            level_used: 1,
        },
        RowKind::RightOnly | RowKind::ConflictRight => Verdict {
            status: RowStatus::RightOnly,
            level_used: 1,
        },
        RowKind::Both => Verdict {
            status: RowStatus::Same(Resolution::Meta),
            level_used: 1,
        },
    };
}

/// 局部刷新下钻旧节点时，这一侧要扫的子目录路径。
///
/// 与 [`sub_dir`] 的区别：旧节点这一侧没有条目（`entry = None`）时，**不能直接给空串**——
/// 刚做过复制/粘贴/改名，原来单侧的目录链在缺失的那一侧可能已经长出来了（例如把
/// `deep/nest/x.txt` 复制到右侧，旧树里 `deep` 只有左侧）。空串会让 `scan_side` 认为
/// 这一侧没有、重扫后仍是旧结论，表现就是"操作完成不自动刷新"。所以按 `前缀/名字`
/// 探一次，真是目录就用它；仍不存在才给空串。这一侧是文件（类型冲突）时照旧给空串。
fn sub_dir_for_descent(
    fs: &dyn FileSystem,
    parent: &str,
    rel_path: &str,
    entry: Option<&RawEntry>,
) -> String {
    match entry {
        Some(e) if e.meta.is_dir => join_path(parent, &e.name),
        Some(_) => String::new(),
        None => {
            if parent.is_empty() {
                return String::new();
            }
            let name = rel_path.rsplit('/').next().unwrap_or(rel_path);
            let p = join_path(parent, name);
            if fs.is_dir(&p) == Some(true) {
                p
            } else {
                String::new()
            }
        }
    }
}

fn join_rel(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}/{name}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integration::EntryMeta;
    use std::collections::HashMap;

    /// 内存树：路径 → 子项表。`is_dir` 就看注册过没有。
    ///
    /// 建树要递归读目录，所以这一套比前几段的"一张平表"更必需——
    /// 否则判据得先真建十几层目录才能跑。
    struct MemTree {
        dirs: HashMap<String, Vec<RawEntry>>,
    }

    impl MemTree {
        fn new() -> Self {
            Self {
                dirs: HashMap::new(),
            }
        }
        fn dir(mut self, path: &str, entries: Vec<RawEntry>) -> Self {
            self.dirs.insert(path.to_string(), entries);
            self
        }
    }

    impl FileSystem for MemTree {
        fn impl_name(&self) -> &'static str {
            "memtree"
        }
        fn exists(&self, path: &str) -> bool {
            self.dirs.contains_key(path)
        }
        fn size(&self, _path: &str) -> Option<u64> {
            None
        }
        fn list_names(&self, path: &str) -> Vec<String> {
            self.dirs
                .get(path)
                .map(|v| v.iter().map(|e| e.name.clone()).collect())
                .unwrap_or_default()
        }
        fn list_entries(&self, path: &str) -> Vec<RawEntry> {
            self.dirs.get(path).cloned().unwrap_or_default()
        }
        fn is_dir(&self, path: &str) -> Option<bool> {
            Some(self.dirs.contains_key(path))
        }
    }

    /// 一档判定就够了：这一段的判据全在树上，不在指纹上。
    struct NoHash;
    impl ContentHash for NoHash {
        fn crc32(&self, _path: &str, _sample_mb: u32) -> crate::compare::HashOutcome {
            crate::compare::HashOutcome::unreadable()
        }
        fn md5(&self, _path: &str) -> crate::compare::HashOutcome {
            crate::compare::HashOutcome::unreadable()
        }
    }

    fn f(name: &str, size: u64, secs: i64) -> RawEntry {
        RawEntry {
            name: name.to_string(),
            meta: EntryMeta {
                is_dir: false,
                size,
                mtime_ns: secs * 1_000_000_000,
            },
        }
    }

    fn d(name: &str, secs: i64) -> RawEntry {
        RawEntry {
            name: name.to_string(),
            meta: EntryMeta {
                is_dir: true,
                size: 0,
                mtime_ns: secs * 1_000_000_000,
            },
        }
    }

    fn build(fs: &MemTree) -> TreeOutcome {
        build_tree(fs, "L", "R", &TreeOptions::default(), &NoHash)
    }

    fn child<'a>(node: &'a Node, name: &str) -> &'a Node {
        node.children
            .iter()
            .find(|c| c.name() == name)
            .unwrap_or_else(|| panic!("no child named {name}"))
    }

    fn all(fs: &MemTree) -> Counts {
        count_tree(&build(fs).root, ViewFilter::All)
    }

    // ---- 建树形状 ----

    #[test]
    fn empty_roots_make_an_empty_tree() {
        let fs = MemTree::new().dir("L", vec![]).dir("R", vec![]);
        let out = build(&fs);
        assert!(out.root.children.is_empty());
        assert_eq!(out.stats.read_failed, 0);
        assert_eq!(count_tree(&out.root, ViewFilter::All), Counts::default());
        assert_eq!(out.root.bubbled, RowStatus::Same(Resolution::Meta));
    }

    #[test]
    fn rel_paths_are_joined_with_a_slash() {
        let fs = MemTree::new()
            .dir("L", vec![d("sub", 100)])
            .dir("L/sub", vec![f("a.txt", 5, 100)])
            .dir("R", vec![d("sub", 100)])
            .dir("R/sub", vec![f("a.txt", 5, 100)]);
        let out = build(&fs);
        let sub = child(&out.root, "sub");
        assert_eq!(sub.rel_path, "sub");
        assert_eq!(child(sub, "a.txt").rel_path, "sub/a.txt");
    }

    #[test]
    fn every_level_is_read_once_per_side() {
        let fs = MemTree::new()
            .dir("L", vec![d("a", 100)])
            .dir("L/a", vec![d("b", 100)])
            .dir("L/a/b", vec![])
            .dir("R", vec![d("a", 100)])
            .dir("R/a", vec![d("b", 100)])
            .dir("R/a/b", vec![]);
        let out = build(&fs);
        // 根 + a + b，每层两侧各一次。
        assert_eq!(out.stats.dirs_scanned, 6);
        assert_eq!(out.stats.read_failed, 0);
    }

    #[test]
    fn one_missing_root_still_builds_a_one_sided_tree() {
        // 右侧根不存在：不是"崩溃"，是"右侧全空"——每一行都是左独有。
        let fs = MemTree::new().dir("L", vec![f("a.txt", 1, 100), f("b.txt", 1, 100)]);
        let out = build(&fs);
        assert_eq!(out.stats.read_failed, 1, "读不了的那一侧要记账");
        assert_eq!(out.root.children.len(), 2);
        assert!(out.root.children.iter().all(|c| c.relation() == Relation::LeftOnly));
        assert_eq!(count_tree(&out.root, ViewFilter::All).only0, 2);
    }

    #[test]
    fn expand_all_shows_every_row_and_collapse_all_puts_them_back() {
        let fs = MemTree::new()
            .dir("L", vec![d("a", 100), d("b", 100)])
            .dir("L/a", vec![d("a1", 100), f("a.txt", 5, 100)])
            .dir("L/a/a1", vec![f("deep.txt", 5, 100)])
            .dir("R", vec![d("a", 100), d("b", 100)])
            .dir("R/a", vec![d("a1", 100), f("a.txt", 5, 100)])
            .dir("R/a/a1", vec![f("deep.txt", 5, 100)]);
        let out = build(&fs);
        let mut ex = Expanded::default();
        // 收起态只有第一层两行。
        assert_eq!(flatten(&out.root, &ex, ViewFilter::All).len(), 2);

        ex.expand_all(&out.root);
        let counts = count_tree(&out.root, ViewFilter::All);
        // 「全部展开后的行数 = 全展开计数」——P2 的验收判据在这里钉住。
        assert_eq!(
            flatten(&out.root, &ex, ViewFilter::All).len(),
            counts.total + counts.containers,
            "全展开的行数必须等于 命中项 + 容器"
        );

        ex.collapse_all();
        assert_eq!(flatten(&out.root, &ex, ViewFilter::All).len(), 2);
    }

    #[test]
    fn collapse_subtree_only_touches_that_branch() {
        let fs = MemTree::new()
            .dir("L", vec![d("a", 100), d("b", 100)])
            .dir("L/a", vec![f("a.txt", 5, 100)])
            .dir("L/b", vec![f("b.txt", 5, 100)])
            .dir("R", vec![d("a", 100), d("b", 100)])
            .dir("R/a", vec![f("a.txt", 5, 100)])
            .dir("R/b", vec![f("b.txt", 5, 100)]);
        let out = build(&fs);
        let mut ex = Expanded::default();
        ex.expand_all(&out.root);
        let before = flatten(&out.root, &ex, ViewFilter::All).len();

        let a = child(&out.root, "a");
        ex.collapse_subtree(a);
        let after = flatten(&out.root, &ex, ViewFilter::All).len();
        // 少的正好是 a 那一支的子项；b 那一支还开着。
        assert_eq!(before - after, a.subtree_len(), "只动被折叠的那一支");
        assert!(!ex.contains(a), "自己也要收起");
        assert!(ex.contains(child(&out.root, "b")), "兄弟支不许被连累");
    }

    #[test]
    fn filter_glyphs_are_distinct_and_show_both_sides() {
        use std::collections::BTreeSet;
        let all: BTreeSet<[[bool; 2]; 3]> = ViewFilter::ALL.iter().map(|f| f.glyph()).collect();
        // 11 档各有自己的掩码：两档撞了，下拉里就会有两项长得一模一样。
        assert_eq!(all.len(), ViewFilter::ALL.len(), "每档的掩码都要能区分");
        // 「全部」六格全亮；「左独有」只亮左下格。
        assert!(ViewFilter::All.glyph().iter().all(|r| r[0] && r[1]));
        assert_eq!(ViewFilter::LeftOnly.glyph(), [[false, false], [false, false], [true, false]]);
        assert_eq!(ViewFilter::RightOnly.glyph(), [[false, false], [false, false], [false, true]]);
        // 下拉 9 项 = 11 项去掉「全部」「相同」（04-§6.2）。
        let dropdown = ViewFilter::ALL
            .iter()
            .filter(|f| !matches!(f, ViewFilter::All | ViewFilter::Same))
            .count();
        assert_eq!(dropdown, 9, "下拉必须是 9 项");
    }

    #[test]
    fn empty_dirs_on_both_sides_are_same() {
        let fs = MemTree::new()
            .dir("L", vec![d("empty", 100)])
            .dir("L/empty", vec![])
            .dir("R", vec![d("empty", 999_999)])
            .dir("R/empty", vec![]);
        let out = build(&fs);
        let e = child(&out.root, "empty");
        assert_eq!(e.relation(), Relation::Same);
        assert_eq!(e.left_disp, SideDisp::Same);
        assert_eq!(e.right_disp, SideDisp::Same);
    }

    // ---- 目录不比自身元数据 ----

    #[test]
    fn directory_verdict_ignores_its_own_timestamp() {
        // 两侧目录时间差半个月，但内容一样 → 必须是"相同"。
        // 按时间判会让父节点莫名"较新"，而它下面每行都是黑的，用户无从判断。
        let fs = MemTree::new()
            .dir("L", vec![d("pack", 100)])
            .dir("L/pack", vec![f("a.txt", 1, 100)])
            .dir("R", vec![d("pack", 9_000_000)])
            .dir("R/pack", vec![f("a.txt", 1, 100)]);
        let out = build(&fs);
        let pack = child(&out.root, "pack");
        assert_eq!(pack.verdict.status, RowStatus::Same(Resolution::Meta));
        assert_eq!(pack.relation(), Relation::Same);
        assert_eq!(pack.bubbled, RowStatus::Same(Resolution::Meta));
    }

    // ---- 分侧冒泡 ----

    #[test]
    fn left_unique_does_not_paint_the_right_side() {
        // 分侧冒泡的核心：左边有独有的，右侧该目录是"没有这一项"，
        // 不是"右侧也独有"。
        let fs = MemTree::new()
            .dir("L", vec![d("pack", 100)])
            .dir("L/pack", vec![f("a.txt", 1, 100), f("only_left.txt", 1, 100)])
            .dir("R", vec![d("pack", 100)])
            .dir("R/pack", vec![f("a.txt", 1, 100)]);
        let out = build(&fs);
        let pack = child(&out.root, "pack");
        assert_eq!(pack.left_disp, SideDisp::Unique);
        // 右侧不因为左侧的独有项而变蓝；它自己的子项全相同。
        assert_eq!(pack.right_disp, SideDisp::Same);
        // 但这一行两侧都有 → 关系是"差异"，不是"独有"。
        assert_eq!(pack.relation(), Relation::LeftNewer);
        assert_eq!(pack.bubbled, RowStatus::LeftOnly);
    }

    #[test]
    fn both_sides_with_unique_items_stay_a_single_diff_row() {
        let fs = MemTree::new()
            .dir("L", vec![d("pack", 100)])
            .dir("L/pack", vec![f("only_l.txt", 1, 100)])
            .dir("R", vec![d("pack", 100)])
            .dir("R/pack", vec![f("only_r.txt", 1, 100)]);
        let out = build(&fs);
        let pack = child(&out.root, "pack");
        assert_eq!(pack.left_disp, SideDisp::Unique);
        assert_eq!(pack.right_disp, SideDisp::Unique);
        assert_eq!(pack.relation(), Relation::LeftNewer, "两侧都有 → 差异");
        assert!(!pack.relation().is_unique());
    }

    #[test]
    fn child_newer_bubbles_as_display_not_as_status() {
        // 子文件左较新 → 父目录的**显示类别**红，但**自身状态**仍是相同。
        // 这两件事分开存，才不会让"目录自己较新"这种假结论流到状态列。
        let fs = MemTree::new()
            .dir("L", vec![d("pack", 100)])
            .dir("L/pack", vec![f("a.txt", 10, 5000)])
            .dir("R", vec![d("pack", 100)])
            .dir("R/pack", vec![f("a.txt", 10, 1000)]);
        let out = build(&fs);
        let pack = child(&out.root, "pack");
        assert_eq!(pack.verdict.status, RowStatus::Same(Resolution::Meta));
        assert_eq!(pack.left_disp, SideDisp::Newer);
        assert_eq!(pack.right_disp, SideDisp::Older);
        assert_eq!(pack.bubbled, RowStatus::LeftNewer);
    }

    #[test]
    fn special_diff_bubbles_to_the_row_background() {
        // 特别差异要整行橙黄底：底色读 bubbled，所以它必须冒到父目录。
        let fs = MemTree::new()
            .dir("L", vec![d("pack", 100)])
            .dir("L/pack", vec![f("a.txt", 10, 100)])
            .dir("R", vec![d("pack", 100)])
            .dir("R/pack", vec![f("a.txt", 20, 100)]);
        let out = build(&fs);
        let pack = child(&out.root, "pack");
        assert_eq!(pack.bubbled, RowStatus::SpecialDiff);
        assert_eq!(pack.left_disp, SideDisp::Special);
        assert_eq!(pack.relation(), Relation::Special);
    }

    #[test]
    fn unique_outranks_special_and_newer() {
        // 三种差异同在一棵子树里，冒泡取最严重的（独有）。
        let fs = MemTree::new()
            .dir("L", vec![d("pack", 100)])
            .dir(
                "L/pack",
                vec![f("a.txt", 10, 5000), f("b.txt", 10, 100), f("only.txt", 1, 100)],
            )
            .dir("R", vec![d("pack", 100)])
            .dir("R/pack", vec![f("a.txt", 10, 1000), f("b.txt", 20, 100)]);
        let out = build(&fs);
        let pack = child(&out.root, "pack");
        assert_eq!(pack.bubbled, RowStatus::LeftOnly);
        assert_eq!(pack.left_disp, SideDisp::Unique);
    }

    #[test]
    fn more_severe_prefers_newer_at_equal_rank() {
        // 子项里一个左较新、一个右较新：两侧图标都是红（同级取较新）。
        let fs = MemTree::new()
            .dir("L", vec![d("pack", 100)])
            .dir("L/pack", vec![f("a.txt", 10, 5000), f("b.txt", 10, 1000)])
            .dir("R", vec![d("pack", 100)])
            .dir("R/pack", vec![f("a.txt", 10, 1000), f("b.txt", 10, 5000)]);
        let out = build(&fs);
        let pack = child(&out.root, "pack");
        assert_eq!(pack.left_disp, SideDisp::Newer);
        assert_eq!(pack.right_disp, SideDisp::Newer);
    }

    #[test]
    fn side_disp_none_means_this_side_has_no_item() {
        let fs = MemTree::new().dir("L", vec![d("only_dir", 100)]).dir("L/only_dir", vec![]);
        let out = build(&fs);
        let n = child(&out.root, "only_dir");
        assert_eq!(n.left_disp, SideDisp::Unique);
        assert_eq!(n.right_disp, SideDisp::None);
        assert!(!n.right_disp.has_item());
    }

    // ---- 类型冲突下的下钻（与旧栈不同的一处）----

    #[test]
    fn conflict_row_descends_into_the_right_directory() {
        // 左 `x` 是文件、右 `x` 是目录。拆两行后，右侧那行必须下钻——
        // 否则目录里的内容在树里根本不存在，统计不到也复制不过去。
        let fs = MemTree::new()
            .dir("L", vec![f("x", 10, 100)])
            .dir("R", vec![d("x", 100)])
            .dir("R/x", vec![f("inner.txt", 1, 100)]);
        let out = build(&fs);
        assert_eq!(out.root.children.len(), 2, "拆成上下两行");

        let upper = &out.root.children[0];
        let lower = &out.root.children[1];
        assert_eq!(upper.kind, RowKind::ConflictLeft);
        assert_eq!(lower.kind, RowKind::ConflictRight);
        assert!(!upper.is_dir);
        assert!(lower.is_dir);
        assert_eq!(lower.children.len(), 1, "右侧目录里的项必须进树");
        assert_eq!(child(lower, "inner.txt").rel_path, "x/inner.txt");
        assert_eq!(lower.left_disp, SideDisp::None, "这一侧整侧是占位");
        assert_eq!(lower.right_disp, SideDisp::Unique);
    }

    #[test]
    fn conflict_rows_have_distinct_row_ids() {
        // 拆出的两行 rel_path 相同（都是 `x`）。展开态 / 选中集 / 光标行都拿身份当键，
        // 只用 rel_path 会让"展开右目录"把左文件行也当成已展开。
        let fs = MemTree::new()
            .dir("L", vec![f("x", 10, 100)])
            .dir("R", vec![d("x", 100)])
            .dir("R/x", vec![f("inner.txt", 1, 100)]);
        let out = build(&fs);
        let upper = &out.root.children[0];
        let lower = &out.root.children[1];

        assert_eq!(upper.rel_path, lower.rel_path, "磁盘相对路径本来就相同");
        assert_ne!(upper.row_id(), lower.row_id(), "行身份必须分得开");

        // 普通行的身份就是 rel_path，不因加这一层而改变。
        let plain = MemTree::new()
            .dir("L", vec![f("a.txt", 1, 100)])
            .dir("R", vec![f("a.txt", 1, 100)]);
        let p = build(&plain);
        assert_eq!(p.root.children[0].row_id().rel_path, "a.txt");
        assert_eq!(p.root.children[0].row_id().kind, RowKind::Both);
    }

    #[test]
    fn conflict_rows_share_the_left_entry_group() {
        // 03-§8.5：拆出的两行**都跟随左侧条目分组**，否则它们会被分进
        // 目录组和文件组，显示上不相邻——用户看到的是"中间隔了一堆文件的两行"。
        //
        // 左文件 + 右目录 → 两行都算"文件组"，尽管下面那行 is_dir 是 true（要下钻）。
        let fs = MemTree::new()
            .dir("L", vec![d("a_dir", 100), f("x", 10, 100)])
            .dir("R", vec![d("a_dir", 100), d("x", 100)]);
        let out = build(&fs);
        let x = out
            .root
            .children
            .iter()
            .find(|c| c.rel_path == "x" && c.kind == RowKind::ConflictLeft)
            .expect("上半行");
        let y = out
            .root
            .children
            .iter()
            .find(|c| c.rel_path == "x" && c.kind == RowKind::ConflictRight)
            .expect("下半行");
        assert!(y.is_dir, "下半行是目录，要下钻");
        assert!(!x.group_is_dir && !y.group_is_dir, "两行都跟随左侧（文件）分组");

        // 左目录 + 右文件 → 两行都算"目录组"。
        let fs = MemTree::new()
            .dir("L", vec![d("x", 100)])
            .dir("R", vec![f("x", 10, 100)]);
        let out = build(&fs);
        assert!(
            out.root.children.iter().all(|c| c.group_is_dir),
            "左目录时两行都进目录组"
        );
    }

    #[test]
    fn directories_come_first_and_conflict_rows_stay_adjacent() {
        // 显示顺序 = 目录组在前、组内保持配对顺序（稳定划分）。
        // 冲突两行夹在一堆文件中间也必须仍然相邻。
        let fs = MemTree::new()
            .dir("L", vec![d("zz_dir", 100), f("a.txt", 1, 100), f("m", 10, 100)])
            .dir("R", vec![d("zz_dir", 100), f("a.txt", 1, 100), d("m", 100)]);
        let out = build(&fs);
        let rows = flatten(&out.root, &Expanded::default(), ViewFilter::All);
        let order: Vec<&str> = rows.iter().map(|r| r.node.rel_path.as_str()).collect();
        assert_eq!(order, vec!["zz_dir", "a.txt", "m", "m"], "目录在前，冲突两行相邻");
        assert_eq!(rows[2].node.kind, RowKind::ConflictLeft);
        assert_eq!(rows[3].node.kind, RowKind::ConflictRight);
    }

    #[test]
    fn conflict_row_descends_into_the_left_directory() {
        let fs = MemTree::new()
            .dir("L", vec![d("x", 100)])
            .dir("L/x", vec![f("inner.txt", 1, 100)])
            .dir("R", vec![f("x", 10, 100)]);
        let out = build(&fs);
        let upper = &out.root.children[0];
        assert_eq!(upper.kind, RowKind::ConflictLeft);
        assert!(upper.is_dir);
        assert_eq!(upper.children.len(), 1);
        assert_eq!(upper.left_disp, SideDisp::Unique);
        assert_eq!(upper.right_disp, SideDisp::None);
    }

    // ---- 统计口径 ----

    #[test]
    fn counts_ignore_the_root() {
        // 根是虚拟节点，不出行、不计数。
        let fs = MemTree::new()
            .dir("L", vec![f("a.txt", 1, 100)])
            .dir("R", vec![f("a.txt", 1, 100)]);
        let c = all(&fs);
        assert_eq!(c.total, 1, "只有 a.txt 一行，根不算");
        assert_eq!(c.same, 1);
    }

    #[test]
    fn container_dirs_count_as_diff_not_unique() {
        // ⚠ 826 项那次的坑：含独有文件的目录若按裸冒泡计"独有"，
        // 独有数会从 43 虚高到 66。这里把两个数都钉住。
        let fs = MemTree::new()
            .dir("L", vec![d("A", 100), d("B", 100), f("top.txt", 1, 100)])
            .dir("L/A", vec![f("a1.txt", 1, 100), f("a2.txt", 1, 100)])
            .dir("L/B", vec![f("b1.txt", 1, 100)])
            .dir("R", vec![d("A", 100), d("B", 100), f("top.txt", 1, 100)])
            .dir("R/A", vec![f("a1.txt", 1, 100)])
            .dir("R/B", vec![f("b1.txt", 1, 100)]);
        let c = all(&fs);
        // 真正的独有项只有 a2.txt 一个。
        assert_eq!(c.only0, 1);
        assert_eq!(c.only1, 0);
        // 目录 A 是"两侧都有、子树含独有项" → 计入差异。
        assert_eq!(c.diff, 1);
        // 裸冒泡会数出 2 个独有（a2.txt + 目录 A），这就是虚高的来源。
        let naive = naively_count_unique(&build(&fs).root);
        assert_eq!(naive, 2, "裸冒泡确实会虚高，这条是对照组");
    }

    /// 对照组：按 `bubbled` 直接数"独有"，即不收 `relation` 那道。
    fn naively_count_unique(node: &Node) -> usize {
        let mut n = node
            .children
            .iter()
            .filter(|c| matches!(c.bubbled, RowStatus::LeftOnly | RowStatus::RightOnly))
            .count();
        for c in &node.children {
            n += naively_count_unique(c);
        }
        n
    }

    #[test]
    fn counts_buckets_add_up_to_total() {
        let fs = MemTree::new()
            .dir(
                "L",
                vec![f("same.txt", 1, 100), f("newer.txt", 1, 5000), f("l.txt", 1, 100)],
            )
            .dir(
                "R",
                vec![f("same.txt", 1, 100), f("newer.txt", 1, 1000), f("r.txt", 1, 100)],
            );
        let c = all(&fs);
        assert_eq!(
            c.same + c.diff + c.only0 + c.only1 + c.special,
            c.total,
            "五桶必须正好铺满 total"
        );
        assert_eq!(c.total, 4, "same / newer / l.txt / r.txt");
        assert_eq!(c.same, 1);
        assert_eq!(c.diff, 1);
        assert_eq!(c.only0, 1);
        assert_eq!(c.only1, 1);
    }

    #[test]
    fn show_all_has_no_containers() {
        let fs = MemTree::new()
            .dir("L", vec![d("A", 100)])
            .dir("L/A", vec![f("x.txt", 1, 100)])
            .dir("R", vec![d("A", 100)])
            .dir("R/A", vec![f("y.txt", 1, 100)]);
        let c = all(&fs);
        assert_eq!(c.containers, 0);
        assert_eq!(c.total, 3, "目录 A + 两个独有文件");
        assert_eq!(build(&fs).root.subtree_len(), 3);
    }

    #[test]
    fn show_same_keeps_the_container_but_does_not_count_it() {
        // 「显示相同项」时：Addons 自身是 `≠`（子树里有左独有文件），
        // 不命中"相同"，但子树里有一个相同项 note.txt → 它必须显示出来带路。
        let fs = MemTree::new()
            .dir("L", vec![d("Addons", 100), f("same.txt", 1, 100)])
            .dir("L/Addons", vec![f("note.txt", 1, 100), f("only.txt", 1, 100)])
            .dir("R", vec![d("Addons", 100), f("same.txt", 1, 100)])
            .dir("R/Addons", vec![f("note.txt", 1, 100)]);
        let out = build(&fs);
        let addons = child(&out.root, "Addons");
        let c = count_tree(&out.root, ViewFilter::Same);

        assert_eq!(c.total, 2, "same.txt 与 Addons/note.txt");
        assert_eq!(c.same, 2);
        assert_eq!(c.containers, 1, "Addons 显示出来但不计数");

        // 口径落在代码上的两个可断言点：
        assert!(
            addons.passes_filter(ViewFilter::Same),
            "容器目录必须显示（否则命中项无路可达）"
        );
        assert!(
            !ViewFilter::Same.passes(addons.relation()),
            "但它自身不是相同项，不许计入 N"
        );
        assert_eq!(addons.relation(), Relation::LeftNewer);
    }

    #[test]
    fn show_same_drops_a_dir_whose_subtree_has_no_same_item() {
        // 容器只因为"子树里有命中项"才留下。子树里一个命中项都没有，就没理由显示它。
        let fs = MemTree::new()
            .dir("L", vec![d("Addons", 100)])
            .dir("L/Addons", vec![f("only.txt", 1, 100)])
            .dir("R", vec![d("Addons", 100)])
            .dir("R/Addons", vec![]);
        let out = build(&fs);
        let addons = child(&out.root, "Addons");
        assert!(!addons.passes_filter(ViewFilter::Same));
        assert_eq!(count_tree(&out.root, ViewFilter::Same).total, 0);
        assert_eq!(count_tree(&out.root, ViewFilter::Same).containers, 0);
    }

    #[test]
    fn show_differences_hides_same_files_but_keeps_parents() {
        let fs = MemTree::new()
            .dir("L", vec![d("A", 100)])
            .dir("L/A", vec![f("same.txt", 1, 100), f("only.txt", 1, 100)])
            .dir("R", vec![d("A", 100)])
            .dir("R/A", vec![f("same.txt", 1, 100)]);
        let out = build(&fs);
        let c = count_tree(&out.root, ViewFilter::Differences);
        assert_eq!(c.total, 2, "A（差异）+ only.txt（独有）");
        assert_eq!(c.same, 0);
        assert_eq!(c.containers, 0);
    }

    #[test]
    fn unique_filter_excludes_containers() {
        let fs = MemTree::new()
            .dir("L", vec![d("A", 100)])
            .dir("L/A", vec![f("only.txt", 1, 100)])
            .dir("R", vec![d("A", 100)])
            .dir("R/A", vec![]);
        let out = build(&fs);
        let c = count_tree(&out.root, ViewFilter::Unique);
        assert_eq!(c.total, 1, "只有 only.txt；目录 A 不是独有");
        assert_eq!(c.only0, 1);
        assert_eq!(c.containers, 1);
    }

    #[test]
    fn passes_filter_matches_count_tree() {
        // 两个入口（单个节点问 / 整树统计）必须同口径，否则渲染与状态栏会打架。
        let fs = MemTree::new()
            .dir("L", vec![d("A", 100), f("same.txt", 1, 100), f("only.txt", 1, 100)])
            .dir("L/A", vec![f("deep.txt", 1, 100)])
            .dir("R", vec![d("A", 100), f("same.txt", 1, 100)])
            .dir("R/A", vec![f("deep.txt", 1, 100)]);
        let out = build(&fs);
        for filter in ViewFilter::ALL {
            let mut shown = 0;
            count_shown(&out.root, filter, &mut shown);
            let c = count_tree(&out.root, filter);
            assert_eq!(
                shown,
                c.total + c.containers,
                "过滤器的可显示集合与统计不一致：{}",
                filter.key()
            );
        }
    }

    fn count_shown(node: &Node, filter: ViewFilter, acc: &mut usize) {
        for c in &node.children {
            if c.passes_filter(filter) {
                *acc += 1;
            }
            count_shown(c, filter, acc);
        }
    }

    #[test]
    fn filters_partition_every_relation() {
        // 每一关系在 11 项里至少被一项命中；「全部」命中一切。
        for rel in [
            Relation::Same,
            Relation::LeftNewer,
            Relation::RightNewer,
            Relation::LeftOnly,
            Relation::RightOnly,
            Relation::Special,
        ] {
            assert!(ViewFilter::All.passes(rel));
            let hits: Vec<&str> = ViewFilter::ALL
                .iter()
                .filter(|f| f.passes(rel))
                .map(|f| f.key())
                .collect();
            assert!(hits.len() >= 2, "{} 只被一项命中，过滤器太窄", rel.key());
        }
        // 「差异」与「相同」互补、不重叠。
        for rel in [
            Relation::Same,
            Relation::LeftNewer,
            Relation::LeftOnly,
            Relation::Special,
        ] {
            assert_ne!(
                ViewFilter::Differences.passes(rel),
                ViewFilter::Same.passes(rel)
            );
        }
    }

    #[test]
    fn view_filter_keys_are_unique_and_snake_case() {
        let mut seen = std::collections::BTreeSet::new();
        for f in ViewFilter::ALL {
            assert!(seen.insert(f.key()));
            assert!(f.key().chars().all(|c| c.is_ascii_lowercase() || c == '_'));
        }
        assert_eq!(seen.len(), 11, "定稿是 11 项");
    }

    #[test]
    fn counts_do_not_depend_on_any_expansion_state() {
        // 建树阶段没有"展开"这个概念，统计必须直接是全量口径：
        // 深层命中项照样计入，哪怕没人展开过它。
        let fs = MemTree::new()
            .dir("L", vec![d("a", 100)])
            .dir("L/a", vec![d("b", 100)])
            .dir("L/a/b", vec![d("c", 100)])
            .dir("L/a/b/c", vec![f("deep.txt", 1, 100)])
            .dir("R", vec![d("a", 100)])
            .dir("R/a", vec![d("b", 100)])
            .dir("R/a/b", vec![d("c", 100)])
            .dir("R/a/b/c", vec![]);
        let c = all(&fs);
        assert_eq!(c.total, 4, "a / b / c 三层目录 + deep.txt");
        assert_eq!(c.only0, 1, "只有 deep.txt 是独有");
        assert_eq!(c.diff, 3, "a / b / c 三层容器都是差异");
    }

    #[test]
    fn skipped_system_items_are_counted_across_levels() {
        let fs = MemTree::new()
            .dir("L", vec![d("sub", 100)])
            .dir("L/sub", vec![f("Thumbs.db", 1, 100), f("a.txt", 1, 100)])
            .dir("R", vec![d("sub", 100)])
            .dir("R/sub", vec![f(".DS_Store", 1, 100), f("a.txt", 1, 100)]);
        let out = build(&fs);
        assert_eq!(out.stats.skipped_files, 2, "两层的系统文件都要记账");
        assert_eq!(all(&fs).total, 2, "sub + a.txt");
    }

    #[test]
    fn tree_options_default_is_the_cheapest_scan() {
        let o = TreeOptions::default();
        assert_eq!(o.judge.level, crate::compare::JudgeLevel::Fast);
        assert!(o.scan.filters.exclude_system_files);
    }

    // ---- 边扫边吐（LiveRow） ----

    /// 「边扫边吐」的行序必须与展平**逐行一致**。
    ///
    /// 界面拿到这些行只往后追加、不排序（`append_live_rows`），所以顺序错一位，
    /// 屏幕上是整张表错行，而不是某一行错色。深度也要对——缩进和"祖先展开了没有"
    /// 都靠它，深度错了会把子项挂到隔壁目录底下。
    ///
    /// 顺序里最容易被忽略的一段：**文件夹在前**是显示层的分组（`emit_level`），
    /// 不是建树的配对顺序。吐行不按显示顺序来，用户就会看到文件插在目录中间，
    /// 扫完投影时整表再跳一次（2026-11-06 实测）。
    /// 分母**可以晚到**：预扫与建树同时开跑，先出的是行，之后才接上总量。
    ///
    /// 这条是"首次加载明显变长"的修法的一半：以前构造时就得给 totals，
    /// 只能先数完再扫；大目录光数一遍十几秒，那段时间表格一片空白。
    #[test]
    fn totals_can_arrive_after_the_scan_starts() {
        let st = ScanProgressState::new(None);
        assert!(st.snapshot().totals.is_none(), "还没数完 = 界面显示「正在统计…」");
        st.set_totals(Some(crate::compare::TreeTotals {
            files: 3,
            bytes: 30,
            dirs: 1,
            entries: 4,
        }));
        let t = st.snapshot().totals.expect("接上了");
        assert_eq!((t.files, t.bytes), (3, 30), "接上之后下一次快照就能读到");
    }

    /// **只计文件**：目录不进结果集，哪怕模式是「所有」。
    #[test]
    fn select_never_returns_directories() {
        let fs = MemTree::new()
            .dir("L", vec![d("folder", 100), f("a.txt", 10, 100)])
            .dir("R", vec![d("folder", 100), f("a.txt", 10, 100)])
            .dir("L/folder", vec![f("inner.txt", 5, 100)])
            .dir("R/folder", vec![f("inner.txt", 5, 100)]);
        let out = build_tree(&fs, "L", "R", &TreeOptions::default(), &NoHash);
        let expanded = Expanded::default();
        let r = select_algorithmic(&out.root, &expanded, ViewFilter::All, true, SelectMode::All);
        assert!(
            r.items.iter().all(|i| i.rel_path.ends_with(".txt")),
            "目录不该进结果：{:?}",
            r.items
        );
        assert_eq!(r.items.len(), 2, "根下 a.txt + folder/inner.txt");
    }

    /// 「独有」= 本侧有、对侧没有；换一侧就换一批。
    #[test]
    fn select_unique_follows_the_side() {
        let fs = MemTree::new()
            .dir("L", vec![f("only_l.txt", 10, 100), f("both.txt", 10, 100)])
            .dir("R", vec![f("both.txt", 10, 100), f("only_r.txt", 10, 100)]);
        let out = build_tree(&fs, "L", "R", &TreeOptions::default(), &NoHash);
        let expanded = Expanded::default();
        let left = select_algorithmic(&out.root, &expanded, ViewFilter::All, true, SelectMode::Unique);
        assert_eq!(
            left.items.iter().map(|i| i.rel_path.as_str()).collect::<Vec<_>>(),
            vec!["only_l.txt"]
        );
        let right = select_algorithmic(&out.root, &expanded, ViewFilter::All, false, SelectMode::Unique);
        assert_eq!(
            right.items.iter().map(|i| i.rel_path.as_str()).collect::<Vec<_>>(),
            vec!["only_r.txt"]
        );
    }

    /// 「较新」看**本侧**的分侧状态：右侧较新时，选左侧较新应当一个都没有。
    #[test]
    fn select_newer_reads_the_side_status() {
        // 右侧 mtime 更大 = 右侧较新。
        let fs = MemTree::new()
            .dir("L", vec![f("a.txt", 10, 100)])
            .dir("R", vec![f("a.txt", 10, 300)]);
        let out = build_tree(&fs, "L", "R", &TreeOptions::default(), &NoHash);
        let expanded = Expanded::default();
        let left = select_algorithmic(&out.root, &expanded, ViewFilter::All, true, SelectMode::Newer);
        assert!(left.items.is_empty(), "左侧不较新：{:?}", left.items);
        let right = select_algorithmic(&out.root, &expanded, ViewFilter::All, false, SelectMode::Newer);
        assert_eq!(right.items.len(), 1, "右侧较新应命中一行");
    }

    /// **折叠在目录里的命中项也要选上**，并把它的严格祖先展开；
    /// 而"自己命中"的目录不展开（这条保住了「选择所有」不把整棵树摊开）。
    #[test]
    fn select_expands_strict_ancestors_only() {
        let fs = MemTree::new()
            .dir("L", vec![d("sub", 100), d("other", 100)])
            .dir("R", vec![])
            .dir("L/sub", vec![d("deep", 100)])
            .dir("L/sub/deep", vec![f("hit.txt", 3, 100)])
            // other 下面只有空目录：一个命中项都没有，所以它不该被展开。
            .dir("L/other", vec![d("empty", 100)]);
        let out = build_tree(&fs, "L", "R", &TreeOptions::default(), &NoHash);
        let mut expanded = Expanded::default();
        let r = select_algorithmic(&out.root, &expanded, ViewFilter::All, true, SelectMode::Unique);
        let rels: Vec<&str> = r.items.iter().map(|i| i.rel_path.as_str()).collect();
        assert!(rels.contains(&"sub/deep/hit.txt"), "深处的命中项要在结果里：{rels:?}");
        // 纯查询：选择算法本身不改展开集，只交出要展开的严格祖先。
        assert!(expanded.is_empty(), "select_algorithmic 不得修改 expanded");
        assert_eq!(r.expanded, 2, "只展开两个严格祖先：{rels:?}");
        assert_eq!(r.to_expand.len(), 2);
        // 调用方按行身份应用。
        for item in &r.to_expand {
            let node = find_row(&out.root, &item.rel_path, item.kind).expect("祖先在树里");
            expanded.expand(node);
        }
        assert_eq!(expanded.len(), 2);
        assert!(expanded.contains(find_row(&out.root, "sub", RowKind::LeftOnly).unwrap()));
        assert!(expanded.contains(find_row(&out.root, "sub/deep", RowKind::LeftOnly).unwrap()));
        assert!(!expanded.contains(find_row(&out.root, "other", RowKind::LeftOnly).unwrap()));
    }

    /// 视图过滤器照样生效：切到「只看左侧独有」时，「本侧较新」不该给东西。
    #[test]
    fn select_respects_the_view_filter() {
        let fs = MemTree::new()
            .dir("L", vec![f("a.txt", 10, 100)])
            .dir("R", vec![f("a.txt", 10, 300)]);
        let out = build_tree(&fs, "L", "R", &TreeOptions::default(), &NoHash);
        let expanded = Expanded::default();
        let r = select_algorithmic(
            &out.root,
            &expanded,
            ViewFilter::LeftOnly,
            false,
            SelectMode::Newer,
        );
        assert!(r.items.is_empty(), "过滤器挡住的行不进候选：{:?}", r.items);
    }

    #[test]
    fn live_rows_stream_in_the_same_preorder_as_flatten() {
        let fs = MemTree::new()
            .dir("L", vec![f("b.txt", 10, 100), d("a", 100), d("only", 100)])
            .dir("R", vec![f("b.txt", 10, 100), d("a", 100)])
            .dir("L/a", vec![f("x.txt", 5, 100), d("sub", 100)])
            .dir("R/a", vec![f("x.txt", 5, 100), d("sub", 100)])
            .dir("L/a/sub", vec![f("deep.txt", 1, 100)])
            .dir("R/a/sub", vec![f("deep.txt", 2, 200)])
            .dir("L/only", vec![]);

        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = seen.clone();
        let live: std::sync::Arc<dyn Fn(LiveRow) + Send + Sync> =
            std::sync::Arc::new(move |lr: LiveRow| {
                assert!(
                    lr.node.children.is_empty(),
                    "吐出来的行只带自己这一行，子项随后单独来"
                );
                if let Ok(mut v) = sink.lock() {
                    v.push((lr.node.rel_path.clone(), lr.depth, lr.has_children));
                }
            });
        let token = crate::cancel::CancelToken::new();
        let control = TreeControl {
            cancel: &token,
            progress: None,
            totals: None,
            state: None,
            live: Some(live),
        };
        let out = build_tree_controlled(
            &fs,
            "L",
            "R",
            &TreeOptions::default(),
            &NoHash,
            Some(&control),
        );
        assert!(!out.cancelled);

        let mut expanded = Expanded::default();
        expanded.expand_all(&out.root);
        // `has_children` 用 `is_dir` 算，不用展平那个"有子项"：吐行时子项还没建，
        // 空目录会先报"有子项"，投影之后自然修正——这里只钉住"文件不许带展开框"。
        let want: Vec<(String, u16, bool)> = flatten(&out.root, &expanded, ViewFilter::All)
            .iter()
            .map(|r| (r.node.rel_path.clone(), r.depth, r.node.is_dir))
            .collect();
        let got = seen.lock().map(|v| v.clone()).unwrap_or_default();

        assert_eq!(got.len(), want.len(), "吐的行数与展平行数一致");
        assert_eq!(got, want, "顺序 / 深度 / 有没有展开框都要与展平一致");
    }
}

// ============================ 展开态与展平（段 5 的数据侧） ============================

/// 展开态。**按 `(rel_path, kind)` 记**，见 [`Expanded`] 的说明。
///
/// 它回答"这一行是不是展开的"，不回答"这一行在屏幕上第几行"——后者由 [`flatten`] 算。
#[derive(Clone, Debug, Default)]
pub struct Expanded {
    /// `rel_path` → 展开过的 kind 位掩码。
    ///
    /// 用 `HashMap<String, u8>` 而不是 `HashSet<RowKey>`：查询走 `&str`，
    /// **一次分配都不用**；只有真正去展开某一行时才写一次。
    open: HashMap<String, u8>,
}

/// 一行在展开集里的位。普通行只需要一位，冲突拆出的两行各占一位
/// ——它们的 `rel_path` 相同，不能共用。
const fn kind_bit(kind: RowKind) -> u8 {
    match kind {
        RowKind::ConflictLeft => 1,
        RowKind::ConflictRight => 2,
        _ => 4,
    }
}

impl Expanded {
    pub fn contains(&self, node: &Node) -> bool {
        self.open
            .get(node.rel_path.as_str())
            .is_some_and(|m| m & kind_bit(node.kind) != 0)
    }

    /// 翻转。返回翻转之后是不是展开。
    pub fn toggle(&mut self, node: &Node) -> bool {
        self.toggle_at(&node.rel_path, node.kind)
    }

    /// 按 `(rel_path, kind)` 翻转。
    ///
    /// 为什么要这一版：UI 手里只有"展平后第 i 行"，而它借用了树；
    /// 先记下 `(rel_path, kind)` 再改展开集，才不会与树的借用打架。
    pub fn toggle_at(&mut self, rel_path: &str, kind: RowKind) -> bool {
        let bit = kind_bit(kind);
        let slot = self.open.entry(rel_path.to_string()).or_insert(0);
        *slot ^= bit;
        *slot & bit != 0
    }

    pub fn expand(&mut self, node: &Node) {
        *self.open.entry(node.rel_path.clone()).or_insert(0) |= kind_bit(node.kind);
    }

    pub fn collapse(&mut self, node: &Node) {
        if let Some(m) = self.open.get_mut(node.rel_path.as_str()) {
            *m &= !kind_bit(node.kind);
        }
    }

    /// 展开所有**有子项的目录**（工具栏「展开」/ 菜单「展开所有」）。
    ///
    /// 只登记目录：给文件记展开态没有意义，还会让展开集随文件数膨胀
    /// （十万行的目录里 99% 是文件）。
    pub fn expand_all(&mut self, root: &Node) {
        fn walk(this: &mut Expanded, node: &Node) {
            for c in &node.children {
                if c.is_dir && !c.children.is_empty() {
                    this.expand(c);
                }
                walk(this, c);
            }
        }
        walk(self, root);
    }

    /// 全部收起。**不是** `clear()` 的别名：清空与"逐个 collapse"在这里等价，
    /// 但走 `clear()` 能一次把 `open` 里的空槽也丢掉。
    pub fn collapse_all(&mut self) {
        self.open.clear();
    }

    /// 展开这一支：自己 + 所有子目录（右键「展开此文件夹」）。
    pub fn expand_subtree(&mut self, node: &Node) {
        if node.is_dir && !node.children.is_empty() {
            self.expand(node);
        }
        for c in &node.children {
            if c.is_dir && !c.children.is_empty() {
                self.expand_subtree(c);
            }
        }
    }

    /// 收起这一支：自己 + 所有子目录。子目录的展开态也要清掉——
    /// 只收父目录的话，下次展开父目录，里面还是一片"早先展开过"的旧样子。
    pub fn collapse_subtree(&mut self, node: &Node) {
        self.collapse(node);
        for c in &node.children {
            if c.is_dir {
                self.collapse_subtree(c);
            }
        }
    }

    /// 记着的条数（一项 = 一条 rel_path，不管它开了几行）。
    pub fn len(&self) -> usize {
        self.open.len()
    }

    pub fn is_empty(&self) -> bool {
        self.open.is_empty()
    }

    /// 把这一行的**所有祖先**展开（F7 / 查找跳转要用）。
    ///
    /// 只展开命中路径上的那一支，别的支保持原样——"跳到下一个差异"不该顺手把
    /// 用户收着的目录全打开。只走一条分支，所以是一遍遍历，不是逐级 `find_node`。
    pub fn reveal(&mut self, root: &Node, rel_path: &str) {
        fn walk(this: &mut Expanded, node: &Node, rel: &str) {
            for c in &node.children {
                let hit = rel == c.rel_path
                    || (rel.len() > c.rel_path.len()
                        && rel.as_bytes().get(c.rel_path.len()) == Some(&b'/')
                        && rel.starts_with(c.rel_path.as_str()));
                if !hit {
                    continue;
                }
                if c.is_dir && !c.children.is_empty() {
                    this.expand(c);
                }
                walk(this, c, rel);
                return;
            }
        }
        walk(self, root, rel_path);
    }

    /// 剪掉树上已经不存在的路径。
    ///
    /// **重新载入之后必须调一次**：目录里删掉了一个子目录，它的展开态若留着，
    /// 下次同名目录建出来会"莫名其妙已经是展开的"。
    pub fn prune(&mut self, root: &Node) {
        let mut alive: std::collections::HashSet<&str> = std::collections::HashSet::new();
        collect_paths(root, &mut alive);
        self.open.retain(|k, _| alive.contains(k.as_str()));
    }
}

/// 收集**差异行**（"下一个差异 / 上一个差异"的取数），按树序（= 显示序），
/// **不受折叠影响**。
///
/// 谓词是**这一行自身**的 `verdict`，不是 `bubbled`：
/// 父目录冒泡成差异是因为"子树里有"，把它也收进来，导航就会先停在容器上、
/// 再停一次它的子项——同一处差异看两遍（旧栈 `CollectSuspectMatches` 同理，
/// 只看节点自身）。
///
/// **为什么不是只收 `SpecialDiff`**（2026-11-05 搭档实报的 bug）：
/// 菜单那一项叫「下一个差异」，可早先只收特别差异，于是一个"差异 56 / 独有 185 /
/// 特别 0"的目录按下去直接说"没有特别差异项"——两个按钮等于失效。
/// 菜单写着"差异"，取数就得是**差异**：较新 / 较旧 / 独有 / 特别全算。
/// 特别差异只是差异的一个子集，包含进来之后它照样能被巡到。
///
/// 过滤条件跟视图一致：被过滤器挡住的项不跳（04-§5.2「仍受视图过滤器约束」）。
///
/// P4 的 Suspect 标记会通过建树输入落到 `verdict.status` 上，所以这条函数**不用改**
/// 就同时覆盖"判定层"与"刷新检出 / 手动标记"两类。
pub fn collect_differences<'a>(root: &'a Node, filter: ViewFilter) -> Vec<&'a Node> {
    fn walk<'a>(node: &'a Node, filter: ViewFilter, out: &mut Vec<&'a Node>) {
        for c in &node.children {
            if c.verdict.status.is_difference() && c.passes_filter(filter) {
                out.push(c);
            }
            walk(c, filter, out);
        }
    }
    let mut out = Vec::new();
    walk(root, filter, &mut out);
    out
}

/// 按名字找行（Ctrl+F / F3 用）：**整棵树**、不受折叠影响、仍受视图过滤器约束。
///
/// `needle` 先转小写，比较时也转小写——中文没有大小写，英文明细大小写不该影响
/// "我记得它叫 Readme" 这种查找。名字只比**最后一段**，不是整个相对路径：
/// 用户找的是文件名，不是它在哪一层。
pub fn collect_by_name<'a>(
    root: &'a Node,
    filter: ViewFilter,
    needle: &str,
) -> Vec<&'a Node> {
    let needle = needle.to_lowercase();
    fn walk<'a>(node: &'a Node, filter: ViewFilter, needle: &str, out: &mut Vec<&'a Node>) {
        for c in &node.children {
            if c.name().to_lowercase().contains(needle) && c.passes_filter(filter) {
                out.push(c);
            }
            walk(c, filter, needle, out);
        }
    }
    let mut out = Vec::new();
    if !needle.is_empty() {
        walk(root, filter, &needle, &mut out);
    }
    out
}

/// 按 `rel_path` 找节点。类型冲突拆出的两行 `rel_path` 相同，所以**优先要有子项的那一行**
/// ——「展开此文件夹」拿错一半就什么都不会发生（`diag_toggle_path` 踩过）。
pub fn find_node<'a>(root: &'a Node, rel_path: &str) -> Option<&'a Node> {
    fn walk<'a>(node: &'a Node, rel: &str, fallback: &mut Option<&'a Node>) -> Option<&'a Node> {
        for c in &node.children {
            if c.rel_path == rel {
                if c.is_dir && !c.children.is_empty() {
                    return Some(c);
                }
                if fallback.is_none() {
                    *fallback = Some(c);
                }
            }
            if let Some(hit) = walk(c, rel, fallback) {
                return Some(hit);
            }
        }
        None
    }
    let mut fallback = None;
    walk(root, rel_path, &mut fallback).or(fallback)
}

fn collect_paths<'a>(node: &'a Node, out: &mut std::collections::HashSet<&'a str>) {
    for c in &node.children {
        out.insert(c.rel_path.as_str());
        collect_paths(c, out);
    }
}

/// 一侧的前导树线形状。**左右两侧各算各的**（03-7A / 04-§9.2）：
/// 左右两侧的独有项不同，本来就是两棵不同的树。
///
/// 形状**一次长好**：它由"全量兄弟集合"决定，不随折叠 / 过滤器重算。
/// 于是过滤之后个别可见行的连接线会停在半空——这是"线不随显示方式变化"的必然结果，
/// 不是缺陷。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TreeShape {
    /// bit i 置位 = 第 i 层在**这一侧**还有后续兄弟，竖线要穿过这一行。
    pub through: u64,
    /// 本行在该侧是最后一个兄弟（末梢：不往下拐）。
    pub last: bool,
    /// 这一侧有没有这一项。`false` = 占位侧：**只竖直穿过**，不分叉、不画横线、不画 `±`。
    pub present: bool,
}

/// 展平后的一行。**它就是屏幕上的一行**：折叠子树的子项不在这里面。
#[derive(Clone, Copy, Debug)]
pub struct FlatRow<'a> {
    pub node: &'a Node,
    /// 缩进层级，根层为 0。
    pub depth: u16,
    pub left: TreeShape,
    pub right: TreeShape,
    /// 有子项（画不画 `±` 框看它）。
    pub has_children: bool,
    /// 现在是展开的（`±` 框画成折叠态）。
    pub expanded: bool,
}

/// 「算法选择」的三种口径（右键头三项，04-§5.2.1）。
///
/// 与旧栈 `cSelModeNewer / cSelModeUnique / cSelModeAll` 一一对应；
/// 三种都**只计文件**——软件针对文件，文件夹只起对齐作用（搭档 2026-10-10）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectMode {
    /// 本侧较新。
    Newer,
    /// 本侧有、对侧没有。
    Unique,
    /// 本侧有的全部文件。
    All,
}

impl SelectMode {
    /// 稳定短名（dump / 日志 / 判据读它，不读中文）。
    pub fn key(self) -> &'static str {
        match self {
            SelectMode::Newer => "newer",
            SelectMode::Unique => "unique",
            SelectMode::All => "all",
        }
    }
}

/// 一条命中项：**行身份**（`rel_path` + `kind`），不是磁盘路径。
///
/// 用行身份的理由与选中集合一致：类型冲突会把同一路径拆成两行，
/// 只给 `rel_path` 会让两行一起被选中（04-§8.5）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectItem {
    pub rel_path: String,
    pub kind: RowKind,
}

/// 算法选择的结果。
#[derive(Clone, Debug, Default)]
pub struct SelectOutcome {
    /// 命中项（只文件），按树的前序给出。
    pub items: Vec<SelectItem>,
    /// 需要补进展开集的**严格祖先**目录（按后序收集；调用方按行身份展开）。
    /// `select_algorithmic` **不改**传入的 `Expanded`，只把要展开的目录交出来。
    pub to_expand: Vec<SelectItem>,
    /// `to_expand.len()`：补进展开集的严格祖先目录数。`0` = 展开集不必动，界面不用重投影。
    pub expanded: usize,
}

/// 算法选择（右键「选择本侧较新 / 独有 / 所有文件」）。
///
/// 口径逐条对标旧栈 `FolderPage.ApplySideSelection`：
///
/// 1. **候选 = 整棵树 ∩ 视图过滤器**，不是"当前可见行"——折叠在目录里的项也参与
///    （这正是它与 `Ctrl+A` 的区别：后者只选可见行）；
/// 2. 命中项若藏在折叠目录里，**把它的严格祖先补进展开集**，让结果真的看得见；
///    **只补严格祖先**——自己命中不展开，否则「选择所有文件」会把整棵树摊开；
/// 3. **只计文件**：目录不进结果集，也不计数。
///
/// `expanded` 是**就地修改**的：调用方据此决定要不要重投影（`expanded > 0`）。
pub fn select_algorithmic(
    root: &Node,
    expanded: &Expanded,
    filter: ViewFilter,
    left_side: bool,
    mode: SelectMode,
) -> SelectOutcome {
    let mut out = SelectOutcome::default();
    for child in &root.children {
        walk_select(child, expanded, filter, left_side, mode, &mut out);
    }
    out.expanded = out.to_expand.len();
    out
}

/// 后序走一遍：返回"这棵子树里（含自己）有没有命中项"。
///
/// 与 [`flatten_into`] 的 `mark_hits` 同一个形状——不逐节点重扫子树，
/// 十万行上那样会退化成 O(n·深度)。
fn walk_select(
    node: &Node,
    expanded: &Expanded,
    filter: ViewFilter,
    left_side: bool,
    mode: SelectMode,
    out: &mut SelectOutcome,
) -> bool {
    let mut in_subtree = false;
    for child in &node.children {
        in_subtree |= walk_select(child, expanded, filter, left_side, mode, out);
    }
    let hit = select_hit(node, filter, left_side, mode);
    if hit {
        out.items.push(SelectItem {
            rel_path: node.rel_path.clone(),
            kind: node.kind,
        });
    }
    // 只补**严格祖先**：`in_subtree` 只看孩子，自己命中不算。
    if in_subtree && node.is_dir && !node.rel_path.is_empty() && !expanded.contains(node) {
        out.to_expand.push(SelectItem {
            rel_path: node.rel_path.clone(),
            kind: node.kind,
        });
    }
    in_subtree || hit
}

/// 单条命中判定。**纯函数**：只看节点 + 过滤器 + 侧 + 模式，
/// 所以"先展开、再按可见行复查"两趟是同一个口径（旧栈注释的原话）。
fn select_hit(node: &Node, filter: ViewFilter, left_side: bool, mode: SelectMode) -> bool {
    if node.rel_path.is_empty() {
        return false; // 根不占行
    }
    if node.is_dir {
        return false; // 软件针对文件；文件夹只起对齐作用
    }
    if !node.passes_filter(filter) {
        return false; // 被视图过滤器挡住 → 不在候选内
    }
    let (present, other, disp) = if left_side {
        (node.has_left, node.has_right, node.left_disp)
    } else {
        (node.has_right, node.has_left, node.right_disp)
    };
    if !present {
        return false; // 本侧没有这一项 → 不可能是「本侧…」
    }
    match mode {
        SelectMode::Unique => !other,
        SelectMode::Newer => disp == SideDisp::Newer,
        SelectMode::All => true,
    }
}

/// 树 + 展开态 + 过滤器 → 屏幕上从上到下的一串行。
///
/// 口径与 [`count_tree`] 严格一致：展平出来的行数 = `total + containers`。
/// 两条路径各写一份子集判断，迟早出现"表里有这一行、状态栏不认"。
pub fn flatten<'a>(root: &'a Node, expanded: &Expanded, filter: ViewFilter) -> Vec<FlatRow<'a>> {
    let mut out = Vec::new();
    flatten_into(root, expanded, filter, |row| out.push(row.clone()));
    out
}

/// 展平，但**边展边交付**：每产出一行就交给 `sink`，不先攒成整张表。
///
/// 存在的理由是"大目录先看到一部分"：一次攒齐意味着用户要等到**最后一行**
/// 算完才有东西看；流式交付让调用方可以每攒够一批就推一次界面
/// （`pc-ui` 的 `PROJECT_BATCH`）。
///
/// 口径与 [`flatten`] **逐字相同**（后者就是收集版）：两条路径各写一份遍历，
/// 迟早出现"表里有这行、计数不认"。
///
/// `sink` 拿到的是借用 `root` 的行，**当场消费**，不能存起来。
pub fn flatten_into<'a, F>(root: &'a Node, expanded: &Expanded, filter: ViewFilter, mut sink: F)
where
    F: FnMut(&FlatRow<'a>),
{
    // 第一遍：后序算出"这棵子树里有没有命中项"。用它代替逐节点调 `passes_filter`，
    // 否则每次都要重扫子树（十万行的树上会退化成 O(n·深度)）。
    let mut hit: HashMap<usize, bool> = HashMap::new();
    for child in &root.children {
        mark_hits(child, filter, &mut hit);
    }
    // 第二遍：前序产出。折叠的子项不进结果，但仍要参与"有没有命中项"的判断。
    emit_level(
        &root.children,
        0,
        0,
        0,
        expanded,
        filter,
        &hit,
        &mut sink,
    );
}

/// 这棵子树里有没有"会显示出来"的行。
///
/// **与 [`Node::passes_filter`] 逐字同口径**，只是走一次后序（O(n)）而不是逐节点重扫。
/// 注意这里读的是 `verdict`（**自身**状态）而不是 `relation`：
/// 定稿 04-§9.1 把"这一行显不显示"交给 `Status`，`relation` 只管状态列与计数。
/// 混用会在"显示差异中的不独有项"这类过滤器上露馅——
/// 含左独有文件的目录 `relation` 是"差异"，但它那里的差异**全部来自独有项**，
/// 按 `relation` 判定会让它出现在"不独有差异"视图里。
fn mark_hits(node: &Node, filter: ViewFilter, hit: &mut HashMap<usize, bool>) -> bool {
    let mut child_hit = false;
    for c in &node.children {
        child_hit |= mark_hits(c, filter, hit);
    }
    let visible = if node.is_dir && !node.children.is_empty() {
        child_hit
            || (!node.verdict.status.is_same()
                && filter.passes(Relation::from_status(node.verdict.status)))
    } else {
        filter.passes(node.relation())
    };
    hit.insert(node as *const Node as usize, visible);
    visible
}

fn node_hit(node: &Node, hit: &HashMap<usize, bool>) -> bool {
    hit.get(&(node as *const Node as usize)).copied().unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
fn emit_level<'a, F>(
    siblings: &'a [Node],
    depth: u16,
    through_left: u64,
    through_right: u64,
    expanded: &Expanded,
    filter: ViewFilter,
    hit: &HashMap<usize, bool>,
    out: &mut F,
) where
    F: FnMut(&FlatRow<'a>),
{
    // **文件夹在前**（03-§1.3 规则 1）：稳定划分，两组、组内保持配对顺序。
    //
    // 为什么放在这里而不是建树时排：`children` 的顺序是**引擎口径**（配对顺序），
    // 判据拿它验"排序键只有名称"；显示分组是**显示口径**，放核心会把两件事搅在一起。
    // 而且分组只影响行序，不影响任何判定结果。
    //
    // 冲突拆出的两行按 `group_is_dir`（跟随左侧）排，所以它们始终相邻。
    let mut ordered: Vec<&Node> = Vec::with_capacity(siblings.len());
    ordered.extend(siblings.iter().filter(|n| n.group_is_dir));
    ordered.extend(siblings.iter().filter(|n| !n.group_is_dir));

    for (i, &node) in ordered.iter().enumerate() {
        if !node_hit(node, hit) {
            continue;
        }
        // 「最后一个兄弟」是**分侧**的：左侧后面可能没有带左项的兄弟，右侧还有。
        // 而且要在**分组后的序列**上算——分组改变了谁在后面。
        let last_left = !ordered[i + 1..].iter().any(|x| x.has_left);
        let last_right = !ordered[i + 1..].iter().any(|x| x.has_right);

        let has_children = node.is_dir && !node.children.is_empty();
        let open = has_children && expanded.contains(node);
        out(&FlatRow {
            node,
            depth,
            left: TreeShape {
                through: through_left,
                last: last_left,
                present: node.has_left,
            },
            right: TreeShape {
                through: through_right,
                last: last_right,
                present: node.has_right,
            },
            has_children,
            expanded: open,
        });

        if open {
            let next_left = next_through(through_left, last_left, depth);
            let next_right = next_through(through_right, last_right, depth);
            emit_level(
                &node.children,
                depth + 1,
                next_left,
                next_right,
                expanded,
                filter,
                hit,
                out,
            );
        }
    }
}

/// 子层的穿透位：本层不是末梢 → 竖线要穿过子行。
///
/// 深度超过 64 层就不画线了（位串放不下）——真到那个深度，画出来的线也没法看。
fn next_through(through: u64, last: bool, depth: u16) -> u64 {
    if last || depth >= 64 {
        through
    } else {
        through | (1u64 << depth)
    }
}

/// 两个**文件**的比较：造一棵只有一行的树。
///
/// 文件夹比较页也接"两个文件"（启动落点四态之一：两文件且不都能当文本）。
/// 此时没有目录可读，但表格要有一行，状态列照常给 `=` / `≠` / `<>`。
pub fn build_file_pair_tree(
    fs: &dyn FileSystem,
    left_file: &str,
    right_file: &str,
    opts: &TreeOptions,
    hashes: &dyn ContentHash,
) -> TreeOutcome {
    let name = |p: &str| {
        std::path::Path::new(p)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| p.to_string())
    };
    let left = fs.meta(left_file).map(|meta| RawEntry {
        name: name(left_file),
        meta,
    });
    let right = fs.meta(right_file).map(|meta| RawEntry {
        name: name(right_file),
        meta,
    });

    let mut stats = TreeStats {
        dirs_scanned: 0,
        ..TreeStats::default()
    };
    let (left_entries, right_entries) = match (&left, &right) {
        (Some(l), Some(r)) => (vec![l.clone()], vec![r.clone()]),
        (Some(l), None) => (vec![l.clone()], Vec::new()),
        (None, Some(r)) => (Vec::new(), vec![r.clone()]),
        (None, None) => (Vec::new(), Vec::new()),
    };
    if left.is_none() {
        stats.read_failed += 1;
    }
    if right.is_none() {
        stats.read_failed += 1;
    }

    // **按位置配成一行**，不按名字配（04-§9.6「合成行」）。
    //
    // `pair_rows` 是按名字配的：`a.txt` 与 `b.txt` 会配成"左独有 + 右独有"两行，
    // 而用户此刻要的是"这两个文件比一下"——名字不同恰恰是重点，不是障碍。
    // 这条规矩只在本函数里成立：它只服务"两侧根都是文件"这一种会话，
    // 不会污染目录比较的配对（那边名字不同就该是两行）。
    let rows = match (&left, &right) {
        (Some(_), Some(_)) => vec![PairRow {
            left: Some(0),
            right: Some(0),
            kind: RowKind::Both,
        }],
        (Some(_), None) => vec![PairRow {
            left: Some(0),
            right: None,
            kind: RowKind::LeftOnly,
        }],
        (None, Some(_)) => vec![PairRow {
            left: None,
            right: Some(0),
            kind: RowKind::RightOnly,
        }],
        (None, None) => Vec::new(),
    };
    let left_paths = vec![left_file.to_string()];
    let right_paths = vec![right_file.to_string()];
    let verdicts = judge_rows(
        &JudgeInput {
            options: opts.judge,
            cache: opts.verify_cache.as_deref(),
            left: &left_entries,
            right: &right_entries,
            left_paths: &left_paths,
            right_paths: &right_paths,
            rows: &rows,
        },
        hashes,
    );
    // 单个文件对也会在三档里读全文；读文件中途被取消 → 这一轮作废（返回空树 + cancelled）。
    if verdicts.is_empty() && !rows.is_empty() {
        return TreeOutcome {
            root: Node::root(left.is_some(), right.is_some(), Vec::new()),
            stats,
            marks: SpecialMarks::default(),
            cancelled: true,
            progress: TreeProgress::default(),
        };
    }

    let mut children = Vec::new();
    for (row, verdict) in rows.iter().zip(verdicts) {
        let l = row.left.map(|i| left_entries[i].clone());
        let r = row.right.map(|j| right_entries[j].clone());
        let rel = l
            .as_ref()
            .or(r.as_ref())
            .map(|e| e.name.clone())
            .unwrap_or_default();
        let mut node = Node {
            rel_path: rel,
            is_dir: false,
            group_is_dir: false,
            has_left: row.left.is_some(),
            has_right: row.right.is_some(),
            left: l,
            right: r,
            kind: row.kind,
            verdict,
            children: Vec::new(),
            left_disp: SideDisp::None,
            right_disp: SideDisp::None,
            bubbled: verdict.status,
        };
        node.refresh_display();
        children.push(node);
    }

    TreeOutcome {
        root: Node::root(!left_file.is_empty(), !right_file.is_empty(), children),
        stats,
        marks: SpecialMarks::default(),
        cancelled: false,
        progress: TreeProgress {
            entries: (left_entries.len() + right_entries.len()) as u64,
            bytes: left_entries.iter().chain(right_entries.iter()).map(|e| e.meta.size).sum(),
            ..Default::default()
        },
    }
}

#[cfg(test)]
mod flatten_tests {
    use super::*;
    use crate::integration::EntryMeta;
    use std::collections::HashMap;

    struct MemTree {
        dirs: HashMap<String, Vec<RawEntry>>,
    }
    impl MemTree {
        fn new() -> Self {
            Self {
                dirs: HashMap::new(),
            }
        }
        fn dir(mut self, path: &str, entries: Vec<RawEntry>) -> Self {
            self.dirs.insert(path.to_string(), entries);
            self
        }
    }
    impl FileSystem for MemTree {
        fn impl_name(&self) -> &'static str {
            "memtree"
        }
        fn exists(&self, path: &str) -> bool {
            self.dirs.contains_key(path)
        }
        fn size(&self, _p: &str) -> Option<u64> {
            None
        }
        fn list_names(&self, path: &str) -> Vec<String> {
            self.dirs
                .get(path)
                .map(|v| v.iter().map(|e| e.name.clone()).collect())
                .unwrap_or_default()
        }
        fn list_entries(&self, path: &str) -> Vec<RawEntry> {
            self.dirs.get(path).cloned().unwrap_or_default()
        }
        fn is_dir(&self, path: &str) -> Option<bool> {
            Some(self.dirs.contains_key(path))
        }
    }
    struct NoHash;
    impl ContentHash for NoHash {
        fn crc32(&self, _p: &str, _s: u32) -> crate::compare::HashOutcome {
            crate::compare::HashOutcome::unreadable()
        }
        fn md5(&self, _p: &str) -> crate::compare::HashOutcome {
            crate::compare::HashOutcome::unreadable()
        }
    }
    fn f(name: &str, size: u64, secs: i64) -> RawEntry {
        RawEntry {
            name: name.to_string(),
            meta: EntryMeta {
                is_dir: false,
                size,
                mtime_ns: secs * 1_000_000_000,
            },
        }
    }
    fn d(name: &str, secs: i64) -> RawEntry {
        RawEntry {
            name: name.to_string(),
            meta: EntryMeta {
                is_dir: true,
                size: 0,
                mtime_ns: secs * 1_000_000_000,
            },
        }
    }
    fn build(fs: &MemTree) -> TreeOutcome {
        build_tree(fs, "L", "R", &TreeOptions::default(), &NoHash)
    }
    fn names(rows: &[FlatRow<'_>]) -> Vec<String> {
        rows.iter().map(|r| r.node.rel_path.clone()).collect()
    }

    /// 三层的样本：a/{b/{c}, m}, z。a 与 z 是兄弟，a 不末梢。
    fn deep() -> MemTree {
        MemTree::new()
            .dir("L", vec![d("a", 100), f("z.txt", 1, 100)])
            .dir("L/a", vec![d("b", 100), f("m.txt", 1, 100)])
            .dir("L/a/b", vec![d("c", 100)])
            .dir("L/a/b/c", vec![f("deep.txt", 1, 100)])
            .dir("R", vec![d("a", 100), f("z.txt", 1, 100)])
            .dir("R/a", vec![d("b", 100), f("m.txt", 1, 100)])
            .dir("R/a/b", vec![d("c", 100)])
            .dir("R/a/b/c", vec![f("deep.txt", 1, 100)])
    }

    /// 用户填的排除规则必须真的生效（2026-11-04 搭档实报：填了 `.ttf` 还在表里）。
    ///
    /// 这一条钉两件事：**被排除的文件不进树**，**被排除的目录连子树都不读**。
    /// 后者更重要——只在前一层过滤、仍下钻的话，"排除 .git" 会白读整棵 .git。
    #[test]
    fn user_exclude_rules_drop_files_and_whole_subtrees() {
        let fs = MemTree::new()
            .dir("L", vec![d("fonts", 100), f("a.ttf", 1, 100), f("b.txt", 1, 100)])
            .dir("L/fonts", vec![f("x.ttf", 1, 100), f("y.txt", 1, 100)])
            .dir("R", vec![d("fonts", 100), f("a.ttf", 1, 100), f("b.txt", 1, 100)])
            .dir("R/fonts", vec![f("x.ttf", 1, 100), f("y.txt", 1, 100)]);
        let mut opts = TreeOptions::default();
        opts.scan.filters.exclude_files = "*.ttf".to_string();

        let out = build_tree(&fs, "L", "R", &opts, &NoHash);
        let expanded = Expanded::default();
        let rows = flatten(&out.root, &expanded, ViewFilter::All);
        assert_eq!(names(&rows), vec!["fonts", "b.txt"], "a.ttf 该被排除");

        // 目录级排除：整棵子树都不该出现（连子项也不读）。
        let mut opts = TreeOptions::default();
        opts.scan.filters.exclude_folders = "fonts".to_string();
        let out = build_tree(&fs, "L", "R", &opts, &NoHash);
        let rows = flatten(&out.root, &Expanded::default(), ViewFilter::All);
        assert_eq!(names(&rows), vec!["a.ttf", "b.txt"], "fonts 整棵子树该被排除");
    }

    #[test]
    fn collapsed_tree_is_only_the_first_level() {
        let out = build(&deep());
        let rows = flatten(&out.root, &Expanded::default(), ViewFilter::All);
        assert_eq!(names(&rows), vec!["a", "z.txt"]);
        assert_eq!(rows[0].depth, 0);
        assert!(rows[0].has_children);
        assert!(!rows[0].expanded);
        assert!(!rows[1].has_children);
    }

    #[test]
    fn expanding_one_level_inserts_children_right_after_it() {
        let out = build(&deep());
        let mut ex = Expanded::default();
        let a = &out.root.children[0];
        ex.expand(a);
        let rows = flatten(&out.root, &ex, ViewFilter::All);
        assert_eq!(names(&rows), vec!["a", "a/b", "a/m.txt", "z.txt"]);
        assert_eq!(rows[1].depth, 1);
        assert_eq!(rows[2].depth, 1);
        assert_eq!(rows[3].depth, 0, "z.txt 回到根层");
    }

    #[test]
    fn expanding_deeply_nests_with_the_right_indent() {
        let out = build(&deep());
        let mut ex = Expanded::default();
        let a = &out.root.children[0];
        ex.expand(a);
        ex.expand(&a.children[0]); // a/b
        ex.expand(&a.children[0].children[0]); // a/b/c
        let rows = flatten(&out.root, &ex, ViewFilter::All);
        assert_eq!(
            names(&rows),
            vec!["a", "a/b", "a/b/c", "a/b/c/deep.txt", "a/m.txt", "z.txt"]
        );
        assert_eq!(
            rows.iter().map(|r| r.depth).collect::<Vec<_>>(),
            vec![0, 1, 2, 3, 1, 0]
        );
    }

    #[test]
    fn collapse_hides_the_whole_subtree() {
        let out = build(&deep());
        let mut ex = Expanded::default();
        let a = &out.root.children[0];
        ex.expand(a);
        ex.expand(&a.children[0]);
        assert_eq!(flatten(&out.root, &ex, ViewFilter::All).len(), 5);
        ex.collapse(a);
        // 折叠父级 → 子级的展开态留着（下次展开父级还在），但子项不出现。
        assert_eq!(names(&flatten(&out.root, &ex, ViewFilter::All)), vec!["a", "z.txt"]);
        assert!(ex.contains(&a.children[0]), "子级的展开态不该被父级折叠清掉");
    }

    #[test]
    fn expanded_count_is_per_row_not_per_path() {
        let out = build(&deep());
        let mut ex = Expanded::default();
        ex.expand(&out.root.children[0]);
        assert!(ex.contains(&out.root.children[0]));
        assert!(!ex.contains(&out.root.children[1]));
        ex.toggle(&out.root.children[0]);
        assert!(!ex.contains(&out.root.children[0]));
        assert_eq!(ex.len(), 1, "清掉展开位不等于删掉这条记录");
    }

    #[test]
    fn prune_drops_paths_that_are_gone() {
        let out = build(&deep());
        let mut ex = Expanded::default();
        ex.expand(&out.root.children[0]);
        ex.expand(&out.root.children[0].children[0]);
        // 换一棵没有 a/b 的树
        let small = MemTree::new()
            .dir("L", vec![d("a", 100)])
            .dir("L/a", vec![f("m.txt", 1, 100)])
            .dir("R", vec![d("a", 100)])
            .dir("R/a", vec![f("m.txt", 1, 100)]);
        let out2 = build(&small);
        ex.prune(&out2.root);
        assert!(ex.contains(&out2.root.children[0]), "还在的路径要保住");
        assert_eq!(ex.len(), 1, "a/b 已经不在了，要剪掉");
    }

    // ---- 前导树线形状 ----

    #[test]
    fn ancestor_line_passes_through_when_a_later_sibling_follows() {
        // a 后面还有 z.txt → a 的子行要在第 0 层画竖线（穿过）。
        let out = build(&deep());
        let mut ex = Expanded::default();
        ex.expand(&out.root.children[0]);
        let rows = flatten(&out.root, &ex, ViewFilter::All);
        let b = &rows[1]; // a/b
        assert_eq!(b.left.through & 1, 1, "第 0 层要穿过");
        assert!(!b.left.last);
        // m.txt 是 a 的最后一个子项 → 末梢。
        let m = &rows[2];
        assert!(m.left.last);
    }

    #[test]
    fn last_sibling_does_not_extend_the_line() {
        let out = build(&deep());
        let mut ex = Expanded::default();
        let a = &out.root.children[0];
        ex.expand(a);
        ex.expand(&a.children[0]); // a/b
        let rows = flatten(&out.root, &ex, ViewFilter::All);
        // a/b 是 a 的第一个子项（后面还有 m.txt）→ 它的子行第 1 层要穿过。
        let c = &rows[2]; // a/b/c
        assert_eq!(c.left.through & 1, 1, "第 0 层：a 后面还有 z.txt");
        assert_eq!(c.left.through & 2, 2, "第 1 层：b 后面还有 m.txt");
        // a/b/c 是 b 的唯一子项 → 它的子行第 2 层不穿过（末梢）。
        let deep_row = &rows[3];
        assert_eq!(deep_row.left.through & 4, 0, "第 2 层是末梢，不往下拐");
        assert!(deep_row.left.last);
    }

    #[test]
    fn sibling_last_is_computed_per_side() {
        // 左侧 a 是最后一个带左项的兄弟，右侧 a 后面还有 r_only.txt。
        // 于是同一行：左侧末梢、右侧不末梢。
        let fs = MemTree::new()
            .dir("L", vec![d("a", 100)])
            .dir("L/a", vec![f("x.txt", 1, 100)])
            .dir("R", vec![d("a", 100), f("r_only.txt", 1, 100)])
            .dir("R/a", vec![f("x.txt", 1, 100)]);
        let out = build(&fs);
        let rows = flatten(&out.root, &Expanded::default(), ViewFilter::All);
        let a = &rows[0];
        assert_eq!(a.node.rel_path, "a");
        assert!(a.left.last, "左侧 a 后面没有带左项的兄弟");
        assert!(!a.right.last, "右侧 a 后面还有 r_only.txt");
    }

    #[test]
    fn placeholder_side_has_no_shape_of_its_own() {
        // 右侧没有这一项 → 该侧 present=false，渲染时不画分叉/±，只竖着穿。
        let fs = MemTree::new()
            .dir("L", vec![d("only", 100)])
            .dir("L/only", vec![f("x.txt", 1, 100)])
            .dir("R", vec![]);
        let out = build(&fs);
        let rows = flatten(&out.root, &Expanded::default(), ViewFilter::All);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].left.present);
        assert!(!rows[0].right.present);
    }

    // ---- 与统计同口径 ----

    #[test]
    fn flattened_rows_match_counts_total_plus_containers() {
        // 展平的行必须正好等于「命中项 + 容器目录」。两条路径口径分家，
        // 就会出现"表里有这行、状态栏不认"。
        let fs = MemTree::new()
            .dir("L", vec![d("A", 100), f("same.txt", 1, 100), f("only.txt", 1, 100)])
            .dir("L/A", vec![f("note.txt", 1, 100), f("a2.txt", 1, 100)])
            .dir("R", vec![d("A", 100), f("same.txt", 1, 100)])
            .dir("R/A", vec![f("note.txt", 1, 100)]);
        let out = build(&fs);
        for filter in ViewFilter::ALL {
            // 全部展开才是"所有可显示行"。
            let mut ex = Expanded::default();
            for c in &out.root.children {
                ex.expand(c);
                for g in &c.children {
                    ex.expand(g);
                }
            }
            let rows = flatten(&out.root, &ex, filter);
            let c = count_tree(&out.root, filter);
            assert_eq!(
                rows.len(),
                c.total + c.containers,
                "过滤器 {} 上行数与统计不一致",
                filter.key()
            );
        }
    }

    #[test]
    fn filter_keeps_the_container_and_hides_its_children_when_collapsed() {
        let fs = MemTree::new()
            .dir("L", vec![d("Addons", 100)])
            .dir("L/Addons", vec![f("note.txt", 1, 100), f("only.txt", 1, 100)])
            .dir("R", vec![d("Addons", 100)])
            .dir("R/Addons", vec![f("note.txt", 1, 100)]);
        let out = build(&fs);
        let rows = flatten(&out.root, &Expanded::default(), ViewFilter::Same);
        assert_eq!(names(&rows), vec!["Addons"], "容器目录要在，子项折叠着");
    }

    // ---- 文件对 ----

    #[test]
    fn every_flattened_row_passes_the_filter() {
        // 展平里的后序命中判定（`mark_hits`）必须与 `Node::passes_filter` 同口径。
        // 这两个入口分家，就会出现"表里有这一行、但它按规矩不该显示"。
        let fs = MemTree::new()
            .dir("L", vec![d("A", 100), f("same.txt", 1, 100), f("only.txt", 1, 100)])
            .dir("L/A", vec![f("note.txt", 1, 100), f("a2.txt", 1, 100)])
            .dir("R", vec![d("A", 100), f("same.txt", 1, 100)])
            .dir("R/A", vec![f("note.txt", 1, 100)]);
        let out = build(&fs);
        let mut ex = Expanded::default();
        expand_all(&out.root, &mut ex);

        for filter in ViewFilter::ALL {
            let rows = flatten(&out.root, &ex, filter);
            assert!(
                rows.iter().all(|r| r.node.passes_filter(filter)),
                "过滤器 {} 上有不该显示的行",
                filter.key()
            );
            let expect = count_visible(&out.root, filter);
            assert_eq!(rows.len(), expect, "过滤器 {} 上行数不对", filter.key());
        }
    }

    fn expand_all(node: &Node, ex: &mut Expanded) {
        for c in &node.children {
            if c.is_dir && !c.children.is_empty() {
                ex.expand(c);
            }
            expand_all(c, ex);
        }
    }

    fn count_visible(node: &Node, filter: ViewFilter) -> usize {
        node.children
            .iter()
            .map(|c| usize::from(c.passes_filter(filter)) + count_visible(c, filter))
            .sum()
    }

    // ---- 取消与进度（段 6）----

    /// 造一个两侧各 `n` 个文件的目录：够大，会跨过批次边界。
    fn big(n: usize) -> MemTree {
        let left: Vec<RawEntry> = (0..n).map(|i| f(&format!("l{i:05}"), 1, 100)).collect();
        let right: Vec<RawEntry> = (0..n).map(|i| f(&format!("r{i:05}"), 1, 100)).collect();
        MemTree::new().dir("L", left).dir("R", right)
    }

    #[test]
    fn cancel_stops_mid_way_and_leaves_no_half_tree() {
        // 旧栈的坑：取消只在入口查一次，点下去要等整个循环跑完（实测 8 秒）。
        // 这里每 2048 个条目查一次，所以取消之后**很快**就停，而且返回空树。
        use crate::cancel::CancelToken;

        let fs = big(6000);
        let cancel = CancelToken::new();
        let reports = std::sync::Arc::new(std::sync::Mutex::new(0u32));
        // 第一次报进度就把旗子放下——模拟用户在建树途中点了取消。
        let (rep, tok) = (reports.clone(), cancel.clone());
        let cb = move |_p: TreeProgress| {
            *rep.lock().unwrap() += 1;
            tok.cancel();
        };
        let control = TreeControl {
            cancel: &cancel,
            progress: Some(std::sync::Arc::new(cb)),
            totals: None,
            state: None,
            live: None,
        };
        let out = build_tree_controlled(
            &fs,
            "L",
            "R",
            &TreeOptions::default(),
            &NoHash,
            Some(&control),
        );

        assert!(out.cancelled, "取消要如实报出来");
        assert!(out.root.children.is_empty(), "取消后不留半成品");
        assert!(*reports.lock().unwrap() >= 1, "至少要报过一次进度");
        assert!(
            out.progress.entries >= crate::cancel::DEFAULT_BATCH,
            "停得太早：一批都还没跑完就检查了（{}）",
            out.progress.entries
        );
        assert!(
            out.progress.entries < 12000,
            "停得太晚：两万条目全跑完了才停（{}）",
            out.progress.entries
        );
    }

    #[test]
    fn progress_is_reported_even_for_a_small_tree() {
        // 小目录走不满一个批次，靠收尾那一次 report——不报的话进度条永远停在 0。
        use crate::cancel::CancelToken;

        let fs = MemTree::new()
            .dir("L", vec![f("a.txt", 1, 100), f("b.txt", 1, 100)])
            .dir("R", vec![f("a.txt", 1, 100), f("b.txt", 1, 100)]);
        let cancel = CancelToken::new();
        let last = std::sync::Arc::new(std::sync::Mutex::new(TreeProgress::default()));
        let sink = last.clone();
        let cb = move |p: TreeProgress| *sink.lock().unwrap() = p;
        let control = TreeControl {
            cancel: &cancel,
            progress: Some(std::sync::Arc::new(cb)),
            totals: None,
            state: None,
            live: None,
        };
        let out = build_tree_controlled(
            &fs,
            "L",
            "R",
            &TreeOptions::default(),
            &NoHash,
            Some(&control),
        );
        assert!(!out.cancelled);
        assert_eq!(out.progress.entries, 4, "两侧各两个条目");
        assert_eq!(out.progress.dirs, 2, "两侧各读了一个目录");
        assert_eq!(*last.lock().unwrap(), out.progress, "最后一次回报就是最终值");
    }

    #[test]
    fn no_control_means_no_cancel_and_full_tree() {
        // `build_tree` 是"不想管取消"的入口：不开旗、不报进度，照常建完整棵树。
        let fs = big(100);
        let out = build_tree(&fs, "L", "R", &TreeOptions::default(), &NoHash);
        assert!(!out.cancelled);
        assert_eq!(out.root.children.len(), 200, "两侧各 100 个，全部单侧");
        assert_eq!(out.progress.entries, 200);
    }

    #[test]
    fn flatten_into_yields_exactly_what_flatten_collects() {
        // 流式与收集版必须是同一条遍历：界面走 `flatten_into`（分批推），
        // dump/判据走 `flatten`（一次收）。两条路径分家，判据验的行序
        // 就和屏幕上的对不上了。
        let fs = MemTree::new()
            .dir("L", vec![d("A", 100), f("same.txt", 1, 100), f("only.txt", 1, 100)])
            .dir("L/A", vec![f("note.txt", 1, 100), f("a2.txt", 1, 100)])
            .dir("R", vec![d("A", 100), f("same.txt", 1, 100)])
            .dir("R/A", vec![f("note.txt", 1, 100)]);
        let out = build(&fs);
        for filter in ViewFilter::ALL {
            let collected = flatten(&out.root, &Expanded::default(), filter);
            let mut streamed = Vec::new();
            flatten_into(&out.root, &Expanded::default(), filter, |r| streamed.push(r.clone()));
            assert_eq!(
                collected.len(),
                streamed.len(),
                "{}: 行数不同",
                filter.key()
            );
            for (a, b) in collected.iter().zip(&streamed) {
                assert_eq!(a.node.rel_path, b.node.rel_path, "{}: 行序不同", filter.key());
                assert_eq!(a.depth, b.depth);
                assert_eq!(a.left, b.left);
                assert_eq!(a.right, b.right);
            }
        }
    }

    #[test]
    fn file_pair_makes_a_one_row_tree() {
        struct Two;
        impl FileSystem for Two {
            fn impl_name(&self) -> &'static str {
                "two"
            }
            fn exists(&self, p: &str) -> bool {
                p == "L/a.bin" || p == "R/a.bin"
            }
            fn size(&self, _p: &str) -> Option<u64> {
                Some(10)
            }
            fn list_names(&self, _p: &str) -> Vec<String> {
                Vec::new()
            }
            fn list_entries(&self, _p: &str) -> Vec<RawEntry> {
                Vec::new()
            }
            fn is_dir(&self, p: &str) -> Option<bool> {
                self.exists(p).then_some(false)
            }
            fn meta(&self, p: &str) -> Option<EntryMeta> {
                self.exists(p).then_some(EntryMeta {
                    is_dir: false,
                    size: 10,
                    mtime_ns: 1_000 * 1_000_000_000,
                })
            }
        }
        let out = build_file_pair_tree(&Two, "L/a.bin", "R/a.bin", &TreeOptions::default(), &NoHash);
        assert_eq!(out.root.children.len(), 1);
        let rows = flatten(&out.root, &Expanded::default(), ViewFilter::All);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].node.name(), "a.bin");
        assert_eq!(rows[0].node.relation(), Relation::Same);
    }

    /// **名字不同也要配成一行**（04-§9.6「合成行」）。
    ///
    /// `pair_rows` 是按名字配的：`a.txt` 与 `b.txt` 会配成"左独有 + 右独有"两行。
    /// 而"与另一个文件比较"的场景里，名字不同恰恰是常态——用户要的是比内容，
    /// 不是找同名文件。这条规矩只属于单文件对，不能漏到目录比较那边去。
    #[test]
    fn file_pair_pairs_by_position_even_when_names_differ() {
        struct Two;
        impl FileSystem for Two {
            fn impl_name(&self) -> &'static str {
                "two"
            }
            fn exists(&self, p: &str) -> bool {
                p == "L/a.txt" || p == "R/b.txt"
            }
            fn size(&self, _p: &str) -> Option<u64> {
                Some(10)
            }
            fn list_names(&self, _p: &str) -> Vec<String> {
                Vec::new()
            }
            fn list_entries(&self, _p: &str) -> Vec<RawEntry> {
                Vec::new()
            }
            fn is_dir(&self, p: &str) -> Option<bool> {
                self.exists(p).then_some(false)
            }
            fn meta(&self, p: &str) -> Option<EntryMeta> {
                self.exists(p).then_some(EntryMeta {
                    is_dir: false,
                    size: 10,
                    mtime_ns: 1_000 * 1_000_000_000,
                })
            }
        }
        let out = build_file_pair_tree(&Two, "L/a.txt", "R/b.txt", &TreeOptions::default(), &NoHash);
        let rows = flatten(&out.root, &Expanded::default(), ViewFilter::All);
        assert_eq!(rows.len(), 1, "名字不同也必须是一行");
        assert_eq!(rows[0].node.kind, RowKind::Both);
        // 左边那个名字是行身份，右边那个名字跟着走（表里右边一列显示它）。
        assert_eq!(rows[0].node.name(), "a.txt");
        assert_eq!(
            rows[0].node.right.as_ref().map(|e| e.name.as_str()),
            Some("b.txt")
        );
    }
    /// 升级遍历：一档说"相同"的行，验过内容后要能改判；一档已经判死的行不进这一趟。
    ///
    /// 这是"一档先上屏、三档后台升级"的核心判据——它必须做到两件事：
    /// 1. 该验的都验到（`total` 与 `checked` 相等）；
    /// 2. **不该验的一次都不验**（较新 / 独有 / 目录）。
    #[test]
    fn verify_pass_upgrades_only_rows_that_metadata_called_same() {
        use crate::compare::{FileCompare, HashOutcome};
        use std::cell::Cell;

        /// 假哈希源：内容"全都不同"，用来把一档的 Same 逼成 SpecialDiff。
        struct AllDiffer(Cell<usize>);
        impl ContentHash for AllDiffer {
            fn crc32(&self, _p: &str, _s: u32) -> HashOutcome {
                HashOutcome::unreadable()
            }
            fn md5(&self, _p: &str) -> HashOutcome {
                HashOutcome::unreadable()
            }
            fn compare_pair(&self, _l: &str, _r: &str) -> FileCompare {
                self.0.set(self.0.get() + 1);
                FileCompare::Differ
            }
        }

        // a.txt：两侧元数据完全相同 → 一档判 Same，需要升级。
        // b.txt：时间差 100 秒 → 一档判较新，不该被验。
        // sub/c.txt：两侧相同 → 也要验（验证遍历能下钻）。
        let fs = MemTree::new()
            .dir(
                "L",
                vec![f("a.txt", 10, 1000), f("b.txt", 10, 1000), d("sub", 1000)],
            )
            .dir("L/sub", vec![f("c.txt", 5, 1000)])
            .dir(
                "R",
                vec![f("a.txt", 10, 1000), f("b.txt", 10, 1100), d("sub", 1000)],
            )
            .dir("R/sub", vec![f("c.txt", 5, 1000)]);

        let mut fast = TreeOptions::default();
        fast.judge.level = crate::compare::JudgeLevel::Fast;
        let out = build_tree(&fs, "L", "R", &fast, &NoHash);

        let mut deep = TreeOptions::default();
        deep.judge.level = crate::compare::JudgeLevel::Md5;

        let h = AllDiffer(Cell::new(0));
        let cancel = crate::cancel::CancelToken::new();
        let changes = std::cell::RefCell::new(Vec::new());
        let control = VerifyControl {
            cancel: &cancel,
            on_row: Some(&|rel: &str, _k, v| changes.borrow_mut().push((rel.to_string(), v))),
            on_progress: None,
        };
        let st = verify_pass(&out, "L", "R", &deep, &h, &control);

        assert_eq!(st.total, 2, "只该验 a.txt 与 sub/c.txt");
        assert_eq!(st.checked, 2);
        assert_eq!(st.changed, 2, "两个都改判成特别差异");
        assert_eq!(h.0.get(), 2, "比较调用次数必须等于该验的行数");
        let got: Vec<String> = changes.borrow().iter().map(|(r, _)| r.clone()).collect();
        assert!(got.contains(&"a.txt".to_string()));
        assert!(got.contains(&"sub/c.txt".to_string()), "子目录也要下钻");
    }
}

/// P4 的「历史可疑」判定矩阵（2026-11-05）。
///
/// 这些语义住在 core（`apply_special_mark`），所以判据也钉在这一层：
/// 上层（`s53a`）测的是"基线/账目/现场贴回"的接线，而"哪种结论下该保留、哪种该解除"
/// 是纯函数级的事——只有在这里才能**造出"用户同步过"那种状态**（磁盘时间一模一样），
/// 而真实目录要在进程运行中改盘，端到端脚本做不到。
#[cfg(test)]
mod mark_tests {
    use super::*;
    use crate::compare::{ContentHash, HashOutcome};
    use crate::integration::{EntryMeta, FileSystem};
    use std::collections::BTreeMap;

    const TOL: i64 = 2;

    /// 一层假盘：`L/a.txt` 这样的完整路径 → (字节数, mtime 秒)。
    ///
    /// 只做一层：P4 的判定与层级无关（目录一律不参与），一层就够，也省得
    /// 在测试里维护一棵目录树的结构。
    struct Fs {
        files: BTreeMap<String, (u64, i64)>,
    }

    impl Fs {
        fn new() -> Self {
            Self {
                files: BTreeMap::new(),
            }
        }
        fn put(mut self, path: &str, size: u64, secs: i64) -> Self {
            self.files.insert(path.to_string(), (size, secs));
            self
        }
        /// 改这一侧的时间（模拟"用户又存了一次"）。
        fn touch(&mut self, path: &str, secs: i64) {
            if let Some(v) = self.files.get_mut(path) {
                v.1 = secs;
            }
        }
        fn del(&mut self, path: &str) {
            self.files.remove(path);
        }
        /// "把左边复制到右边"：连大小与时间一起带过去（复制保 mtime）。
        fn copy(&mut self, path: &str) {
            let src = path.to_string();
            let dst = path.replacen("L/", "R/", 1);
            let v = self.files[&src];
            self.files.insert(dst, v);
        }
        /// "改名"：同一侧的路径换一个名字，属性不变。
        fn rename(&mut self, from: &str, to: &str) {
            if let Some(v) = self.files.remove(from) {
                self.files.insert(to.to_string(), v);
            }
        }
    }

    impl FileSystem for Fs {
        fn impl_name(&self) -> &'static str {
            "mark-fs"
        }
        fn exists(&self, path: &str) -> bool {
            // 目录：只要下面还有文件就算存在（合成目录，见 `list_entries`）。
            self.files.contains_key(path)
                || path == "L"
                || path == "R"
                || self.files.keys().any(|p| p.starts_with(&format!("{path}/")))
        }
        fn size(&self, path: &str) -> Option<u64> {
            self.files.get(path).map(|v| v.0)
        }
        fn list_names(&self, path: &str) -> Vec<String> {
            self.list_entries(path).into_iter().map(|e| e.name).collect()
        }
        fn list_entries(&self, dir: &str) -> Vec<RawEntry> {
            let prefix = format!("{dir}/");
            let mut out: Vec<RawEntry> = Vec::new();
            for (p, (size, secs)) in &self.files {
                let Some(name) = p.strip_prefix(&prefix) else {
                    continue;
                };
                match name.split_once('/') {
                    None => out.push(RawEntry {
                        name: name.to_string(),
                        meta: EntryMeta {
                            is_dir: false,
                            size: *size,
                            mtime_ns: secs * 1_000_000_000,
                        },
                    }),
                    // 多级路径：中间那层合成一条目录行（同一层只出一条）。
                    Some((dname, _)) => {
                        if !out.iter().any(|e| e.name == dname) {
                            out.push(RawEntry {
                                name: dname.to_string(),
                                meta: EntryMeta {
                                    is_dir: true,
                                    size: 0,
                                    mtime_ns: 0,
                                },
                            });
                        }
                    }
                }
            }
            out.sort_by(|a, b| a.name.cmp(&b.name));
            out
        }
    }

    /// 内容一档用不到（一档只比元数据），读不了就是读不了。
    struct NoHash;
    impl ContentHash for NoHash {
        fn crc32(&self, _p: &str, _s: u32) -> HashOutcome {
            HashOutcome::unreadable()
        }
        fn md5(&self, _p: &str) -> HashOutcome {
            HashOutcome::unreadable()
        }
    }

    fn key(rel: &str) -> (String, RowKind) {
        (rel.to_string(), RowKind::Both)
    }

    fn opts(baseline: &[(&str, i64, i64)], marks: &[(&str, i64)]) -> TreeOptions {
        let mut o = TreeOptions {
            judge: JudgeOptions {
                tolerance_sec: TOL as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        for (rel, l, r) in baseline {
            o.baseline
                .insert(key(rel), (*l * 1_000_000_000, *r * 1_000_000_000));
        }
        for (rel, orig) in marks {
            o.marks.insert(key(rel), *orig * 1_000_000_000);
        }
        o
    }

    fn build(fs: &Fs, o: &TreeOptions) -> TreeOutcome {
        build_tree(fs, "L", "R", o, &NoHash)
    }

    // ---- 人工标记：精确比较比出「不相同」之后的那一对（04-§11.10） ----

    /// 二档用的假哈希：两侧永远"内容相同"（用来验"内容说了算"那条解除）。
    struct SameHash;
    impl ContentHash for SameHash {
        fn crc32(&self, _path: &str, _sample_mb: u32) -> crate::compare::HashOutcome {
            crate::compare::HashOutcome::full(0)
        }
        fn md5(&self, _path: &str) -> crate::compare::HashOutcome {
            crate::compare::HashOutcome::full(0)
        }
    }

    /// 记一条人工标记（时间按秒给，内部换纳秒，与 `opts` 同一口径）。
    fn mark_pair(o: &mut TreeOptions, rel: &str, l: i64, r: i64) {
        o.special_pairs
            .insert(key(rel), (l * 1_000_000_000, r * 1_000_000_000));
    }

    /// **元数据完全一致、内容不同**：这正是"特别差异"要说的那件事。
    ///
    /// 注意两侧时间**一模一样**——P4 那条可疑判定会把它当成"用户同步过了"直接放过；
    /// 人工标记必须压过它，否则用户刚亲眼看过的不相同，界面却显示"相同"。
    #[test]
    fn manual_mark_beats_the_synced_pair_shortcut() {
        let fs = Fs::new()
            .put("L/a.txt", 10, 1000)
            .put("R/a.txt", 10, 1000);
        let mut o = opts(&[], &[]);
        mark_pair(&mut o, "a.txt", 1000, 1000);
        let out = build(&fs, &o);
        assert_eq!(status(&out, "a.txt"), RowStatus::SpecialDiff);
        assert_eq!(out.marks.special_pairs.len(), 1, "账要交回去，刷新才不会丢");
    }

    /// **刷新不丢**：文件没动过，把上一轮的账交回去，重建后仍是特别差异。
    #[test]
    fn manual_mark_survives_a_refresh() {
        let fs = Fs::new()
            .put("L/a.txt", 10, 1000)
            .put("R/a.txt", 10, 1000);
        let mut o = opts(&[], &[]);
        mark_pair(&mut o, "a.txt", 1000, 1000);
        let first = build(&fs, &o);

        let mut again = opts(&[], &[]);
        again.special_pairs = first.marks.special_pairs.clone();
        let second = build(&fs, &again);
        assert_eq!(status(&second, "a.txt"), RowStatus::SpecialDiff);
    }

    /// **人工标记与「历史可疑」落在同一行**：账不许被挤掉（2026-11-09 实测的坑）。
    ///
    /// 触发路径就是定稿设计的查阅流程：F7 跳到可疑项 → 精确比较 → 比出不同 → 标记。
    /// `apply_special_mark` 先跑、把 status 改成特别差异；旧判据 `!is_same()` 直接
    /// return，账就没了。可疑期一过，橙黄和"我看过它不同"一起消失。
    #[test]
    fn manual_mark_survives_the_suspicion_on_the_same_row() {
        // 上一轮：基线 1000/1000，本轮右侧是 1001 → 命中「容差内变动」。
        let fs = Fs::new()
            .put("L/a.txt", 10, 1000)
            .put("R/a.txt", 10, 1001);
        let mut o = opts(&[("a.txt", 1000, 1000)], &[("a.txt", 1000)]);
        mark_pair(&mut o, "a.txt", 1000, 1001);

        let out = build(&fs, &o);

        assert_eq!(
            status(&out, "a.txt"),
            RowStatus::SpecialDiff,
            "可疑项照旧标着"
        );
        assert_eq!(
            out.marks.special_pairs.len(),
            1,
            "人工标记的账被可疑项挤掉了：可疑期一过就再也想不起来"
        );
    }

    /// **升档不该丢账**：二档判定层自己说"内容不同"，账也要留住。
    ///
    /// 丢掉之后的后果是下一步才显形：用户降回一档，这一行按元数据判"相同"，
    /// 而用户亲眼看过的结论已经找不回来了。
    #[test]
    fn manual_mark_survives_a_level_upgrade() {
        /// 左右两侧 CRC 一定不同（按路径前缀给不同指纹）。
        struct Differ;
        impl ContentHash for Differ {
            fn crc32(&self, p: &str, _s: u32) -> HashOutcome {
                if p.starts_with('R') {
                    HashOutcome::full(2)
                } else {
                    HashOutcome::full(1)
                }
            }
            fn md5(&self, _p: &str) -> HashOutcome {
                HashOutcome::unreadable()
            }
        }
        let fs = Fs::new()
            .put("L/a.txt", 10, 1000)
            .put("R/a.txt", 10, 1000);
        let mut o = opts(&[], &[]);
        mark_pair(&mut o, "a.txt", 1000, 1000);
        o.judge.level = crate::compare::JudgeLevel::Crc32;

        let out = build_tree(&fs, "L", "R", &o, &Differ);

        assert_eq!(status(&out, "a.txt"), RowStatus::SpecialDiff);
        assert_eq!(
            out.marks.special_pairs.len(),
            1,
            "升档后账丢了：降回一档会彻底失忆"
        );
    }

    /// **有人动过文件**：指纹对不上 → 标记解除（04-§11.10 的解除清单）。
    #[test]
    fn manual_mark_is_released_when_a_side_changes() {
        // 标的那一刻是 1000/1000；之后右侧被改成了 1001。
        let fs = Fs::new()
            .put("L/a.txt", 10, 1000)
            .put("R/a.txt", 10, 1001);
        let mut o = opts(&[], &[]);
        mark_pair(&mut o, "a.txt", 1000, 1000);
        let out = build(&fs, &o);
        assert!(out.marks.special_pairs.is_empty(), "时间对不上，标记作废");
        assert_eq!(
            status(&out, "a.txt"),
            RowStatus::Same(Resolution::Meta),
            "回到扫描结论（容差内 → 相同）"
        );
    }

    /// 一侧被删 → 变独有，标记解除。
    #[test]
    fn manual_mark_is_released_when_a_side_disappears() {
        let fs = Fs::new().put("L/a.txt", 10, 1000);
        let mut o = opts(&[], &[]);
        mark_pair(&mut o, "a.txt", 1000, 1000);
        let out = build(&fs, &o);
        assert!(out.marks.special_pairs.is_empty());
        assert_eq!(status(&out, "a.txt"), RowStatus::LeftOnly);
    }

    /// 二档真读过内容、而且判「相同」→ 以内容为准，标记解除。
    ///
    /// 这就是"比较条件变了"那种情形：用户把档位调高二档，内容验出来是一样的，
    /// 之前那次"不相同"的结论就被新证据推翻了。
    #[test]
    fn manual_mark_yields_to_a_content_verified_same() {
        let fs = Fs::new()
            .put("L/a.txt", 10, 1000)
            .put("R/a.txt", 10, 1000);
        let mut o = opts(&[], &[]);
        o.judge.level = crate::compare::JudgeLevel::Crc32;
        mark_pair(&mut o, "a.txt", 1000, 1000);
        let out = build_tree(&fs, "L", "R", &o, &SameHash);
        assert!(
            out.marks.special_pairs.is_empty(),
            "内容验成相同，人工标记要让位"
        );
        assert!(status(&out, "a.txt").is_same());
    }

    /// 就地标记（用户刚比完那一刻）：改状态 + 父目录跟着冒泡。
    #[test]
    fn in_place_mark_also_bubbles_to_the_parent() {
        let fs = Fs::new()
            .put("L/d/a.txt", 10, 1000)
            .put("R/d/a.txt", 10, 1000);
        let mut out = build(&fs, &opts(&[], &[]));
        assert_eq!(status(&out, "d"), RowStatus::Same(Resolution::Meta));

        assert!(mark_special_pair(&mut out.root, "d/a.txt", RowKind::Both));
        assert_eq!(status(&out, "d/a.txt"), RowStatus::SpecialDiff);
        // 父目录自己的 verdict 不变（它没被判过），要变的是**冒泡**——橙黄底读的就是它。
        let parent = find(&out.root, "d").expect("父目录行");
        assert_eq!(
            parent.bubbled,
            RowStatus::SpecialDiff,
            "父目录的橙黄底读 bubbled，不重算就藏起来了"
        );
        assert_eq!(parent.relation(), Relation::Special, "关系层也要跟着变");
    }

    /// 目录行不接受标记（与建树时"目录不参与"同一条口径）。
    #[test]
    fn in_place_mark_refuses_directories() {
        let fs = Fs::new()
            .put("L/d/a.txt", 10, 1000)
            .put("R/d/a.txt", 10, 1000);
        let mut out = build(&fs, &opts(&[], &[]));
        assert!(!mark_special_pair(&mut out.root, "d", RowKind::Both));
        assert_ne!(status(&out, "d"), RowStatus::SpecialDiff);
    }

    /// 结论已经说清楚的行（较新 / 较旧 / 独有）不接受标记。
    #[test]
    fn in_place_mark_refuses_when_the_conclusion_is_clear() {
        let fs = Fs::new()
            .put("L/a.txt", 10, 5000)
            .put("R/a.txt", 10, 1000);
        let mut out = build(&fs, &opts(&[], &[]));
        assert!(!mark_special_pair(&mut out.root, "a.txt", RowKind::Both));
        assert_eq!(status(&out, "a.txt"), RowStatus::LeftNewer);
    }

    /// `pair_mtimes` 是标记的指纹来源：两侧都在才给，缺一侧返回 `None`。
    #[test]
    fn pair_mtimes_needs_both_sides() {
        let fs = Fs::new()
            .put("L/a.txt", 10, 1000)
            .put("R/a.txt", 10, 2000);
        let out = build(&fs, &opts(&[], &[]));
        assert_eq!(
            pair_mtimes(&out.root, "a.txt", RowKind::Both),
            Some((1000 * 1_000_000_000, 2000 * 1_000_000_000))
        );

        let one_side = Fs::new().put("L/b.txt", 10, 1000);
        let out2 = build(&one_side, &opts(&[], &[]));
        assert_eq!(pair_mtimes(&out2.root, "b.txt", RowKind::LeftOnly), None);
    }

    fn find<'a>(n: &'a Node, rel: &str) -> Option<&'a Node> {
        if n.rel_path == rel {
            return Some(n);
        }
        n.children.iter().find_map(|c| find(c, rel))
    }

    fn status(out: &TreeOutcome, rel: &str) -> RowStatus {
        find(&out.root, rel)
            .map(|n| n.verdict.status)
            .unwrap_or_else(|| panic!("树里没有 {rel}"))
    }

    /// 首次载入没有历史可比，谁都不该被标。
    #[test]
    fn first_load_marks_nothing() {
        let fs = Fs::new()
            .put("L/a.txt", 10, 1000)
            .put("R/a.txt", 10, 1000);
        let out = build(&fs, &opts(&[], &[]));
        assert!(out.marks.active.is_empty());
        assert_eq!(out.marks.newly, 0);
    }

    /// 容差内的小幅改动 → 检出，并计入「新检出」。
    #[test]
    fn small_change_is_detected() {
        let fs = Fs::new()
            .put("L/a.txt", 10, 1001)
            .put("R/a.txt", 10, 1000);
        let out = build(&fs, &opts(&[("a.txt", 1000, 1000)], &[]));
        assert_eq!(status(&out, "a.txt"), RowStatus::SpecialDiff);
        assert_eq!(out.marks.newly, 1);
        assert_eq!(out.marks.active.len(), 1);
    }

    /// **磁盘没再动**：第二次刷新必须留住，且不许再报一次「新检出」。
    ///
    /// 旧栈就是在这里被洗掉的：基线被覆盖成 T1，d 变 0。留的是**首次可疑时间**，
    /// 所以第二次 `still()` 严格相等 → 保住。
    #[test]
    fn second_refresh_keeps_mark_without_reporting_new() {
        let fs = Fs::new()
            .put("L/a.txt", 10, 1001)
            .put("R/a.txt", 10, 1000);
        let out = build(&fs, &opts(&[("a.txt", 1001, 1000)], &[("a.txt", 1001)]));
        assert_eq!(status(&out, "a.txt"), RowStatus::SpecialDiff);
        assert_eq!(out.marks.active.len(), 1, "没再动过，标记必须留住");
        assert_eq!(out.marks.newly, 0, "不是新检出，不许再报一次");
    }

    /// **用户同步过**：把左侧复制到右侧（连时间一起）→ 两侧时间戳一模一样 → 解除。
    ///
    /// 这是 2026-11-05 复查时补的一条：只看"档位判定为相同"不够 ——
    /// 容差内的相同（1001 / 1000）正是可疑项本身；而同步之后那一侧的新时间
    /// 相对基线又落在容差内，会被当成"新证据"，标记一直挂着（旧栈的橙黄底就是这么留下的）。
    #[test]
    fn synced_pair_releases_the_mark() {
        let mut fs = Fs::new()
            .put("L/a.txt", 10, 1001)
            .put("R/a.txt", 10, 1000);
        fs.copy("L/a.txt"); // 用户把左侧盖到右侧，时间一起过去
        let out = build(&fs, &opts(&[("a.txt", 1001, 1000)], &[("a.txt", 1001)]));
        assert_eq!(status(&out, "a.txt"), RowStatus::Same(Resolution::Meta));
        assert!(
            out.marks.active.is_empty(),
            "两侧已完全一致，标记必须让位"
        );
    }

    /// 一侧被删 → 变独有，标记解除（结论说得清楚时不再挂特别差异）。
    #[test]
    fn deleted_side_releases_the_mark() {
        let mut fs = Fs::new()
            .put("L/a.txt", 10, 1001)
            .put("R/a.txt", 10, 1000);
        fs.del("R/a.txt");
        let out = build(&fs, &opts(&[("a.txt", 1001, 1000)], &[("a.txt", 1001)]));
        assert_eq!(status(&out, "a.txt"), RowStatus::LeftOnly);
        assert!(out.marks.active.is_empty());
    }

    /// 改动的幅度超出容差 → 结论变「较新」、标记解除；原始时间不再被留住。
    ///
    /// 以前这里会挂住：`holds` 拿"任一侧等于首疑时间"判，右侧本来就没动过，
    /// 于是一路成立，把已经明确的「较新」压成特别差异。
    #[test]
    fn beyond_tolerance_releases_the_mark() {
        let fs = Fs::new()
            .put("L/a.txt", 10, 1010)
            .put("R/a.txt", 10, 1000);
        let out = build(&fs, &opts(&[("a.txt", 1000, 1000)], &[("a.txt", 1000)]));
        assert_eq!(status(&out, "a.txt"), RowStatus::LeftNewer);
        assert!(out.marks.active.is_empty(), "超容差不再是可疑项");
    }

    /// 改名：旧标记随旧身份一起丢弃，新名字那一行按正常判定，不继承特别差异。
    #[test]
    fn renamed_item_drops_the_old_mark() {
        let mut fs = Fs::new()
            .put("L/a.txt", 10, 1001)
            .put("R/a.txt", 10, 1000);
        fs.rename("L/a.txt", "L/b.txt");
        fs.rename("R/a.txt", "R/b.txt");
        let out = build(&fs, &opts(&[("a.txt", 1001, 1000)], &[("a.txt", 1001)]));
        assert!(out.marks.active.is_empty(), "旧身份已经不在了");
        assert_eq!(
            status(&out, "b.txt"),
            RowStatus::Same(Resolution::Meta),
            "新名字按自己的时间判定，不继承任何标记"
        );
    }
}


#[cfg(test)]
mod audit_tests {
    use super::*;
    use crate::compare::{ContentHash, FileCompare, HashOutcome};
    use crate::integration::{EntryMeta, FileSystem, RawEntry};

    fn meta(is_dir: bool, size: u64, secs: i64) -> EntryMeta {
        EntryMeta { is_dir, size, mtime_ns: secs * 1_000_000_000 }
    }
    fn raw(name: &str, m: EntryMeta) -> RawEntry {
        RawEntry { name: name.to_string(), meta: m }
    }

    /// 极简内存盘：路径 → 条目表。
    struct MemFs(std::collections::HashMap<String, Vec<RawEntry>>);
    impl MemFs {
        fn new() -> Self { Self(Default::default()) }
        fn dir(&mut self, path: &str) -> &mut Self {
            let (parent, name) = match path.rsplit_once('/') {
                Some((p, n)) => (p, n),
                None => ("", path),
            };
            self.0.entry(parent.to_string()).or_default().push(raw(name, meta(true, 0, 1000)));
            self.0.entry(path.to_string()).or_default();
            self
        }
        fn file(&mut self, path: &str, size: u64) -> &mut Self {
            let (parent, name) = match path.rsplit_once('/') {
                Some((p, n)) => (p, n),
                None => ("", path),
            };
            self.0.entry(parent.to_string()).or_default().push(raw(name, meta(false, size, 1000)));
            self
        }
    }
    impl FileSystem for MemFs {
        fn impl_name(&self) -> &'static str {
            "memfs-audit"
        }
        fn exists(&self, path: &str) -> bool {
            self.0.contains_key(path)
        }
        fn size(&self, _path: &str) -> Option<u64> {
            None
        }
        fn list_names(&self, path: &str) -> Vec<String> {
            self.0
                .get(path)
                .map(|v| v.iter().map(|e| e.name.clone()).collect())
                .unwrap_or_default()
        }
        fn list_entries(&self, dir: &str) -> Vec<RawEntry> {
            let mut v = self.0.get(dir).cloned().unwrap_or_default();
            v.sort_by(|a, b| crate::compare::name_key_cmp(&a.name, &b.name, false));
            v
        }
        fn is_dir(&self, path: &str) -> Option<bool> {
            Some(self.0.contains_key(path))
        }
    }
    struct NoHash;
    impl ContentHash for NoHash {
        fn compare_pair(&self, _l: &str, _r: &str) -> FileCompare {
            FileCompare::Unreadable
        }
        fn crc32(&self, _p: &str, _m: u32) -> HashOutcome {
            HashOutcome::unreadable()
        }
        fn md5(&self, _p: &str) -> HashOutcome {
            HashOutcome::unreadable()
        }
    }

    fn sample_tree() -> Node {
        let mut fs = MemFs::new();
        fs.file("L/a.txt", 3).file("R/a.txt", 3);
        fs.file("L/same.txt", 4).file("R/same.txt", 4);
        fs.file("L/only.txt", 1);
        fs.dir("L/sub").file("L/sub/x.txt", 2);
        fs.dir("R/sub").file("R/sub/x.txt", 3);
        // 类型冲突：左文件 / 右目录
        fs.file("L/mix", 1);
        fs.dir("R/mix").file("R/mix/inner.txt", 9);
        let out = build_tree(&fs, "L", "R", &TreeOptions::default(), &NoHash);
        assert!(!out.cancelled);
        out.root
    }

    #[test]
    fn audit_accepts_a_normal_built_tree() {
        let root = sample_tree();
        assert_eq!(audit_tree(&root), Ok(()));
        // 样本确实带类型冲突双行。
        let mix: Vec<_> = root.children.iter().filter(|c| c.rel_path == "mix").collect();
        assert_eq!(mix.len(), 2);
        assert_eq!(mix[0].kind, RowKind::ConflictLeft);
        assert_eq!(mix[1].kind, RowKind::ConflictRight);
    }

    #[test]
    fn audit_catches_each_kind_of_broken_tree_with_location() {
        // 1) bubbled 被改坏。
        let mut r = sample_tree();
        r.children[0].bubbled = RowStatus::LeftNewer;
        let e = audit_tree(&r).unwrap_err();
        assert_eq!(e[0].what, "bubbled");
        assert_eq!(e[0].rel_path, r.children[0].rel_path);
        assert!(!e[0].expected.is_empty() && !e[0].actual.is_empty());
        assert!(format!("{}", e[0]).contains("kind="));

        // 2) 分侧显示被改坏。
        let mut r = sample_tree();
        r.children[0].left_disp = SideDisp::Unique;
        let e = audit_tree(&r).unwrap_err();
        assert_eq!(e[0].what, "left_disp");
        assert_eq!(e[0].rel_path, r.children[0].rel_path);

        // 3) 类型冲突双行拆散。
        let mut r = sample_tree();
        let pos = r.children.iter().position(|c| c.kind == RowKind::ConflictRight).unwrap();
        r.children.remove(pos);
        let e = audit_tree(&r).unwrap_err();
        assert!(e.iter().any(|i| i.what == "conflict_pair"));
        assert!(e.iter().any(|i| i.rel_path == "mix" && i.kind == RowKind::ConflictLeft));

        // 4) 行身份重复。
        let mut r = sample_tree();
        let dup = r.children[0].clone();
        r.children.push(dup);
        let e = audit_tree(&r).unwrap_err();
        assert!(e.iter().any(|i| i.what == "row_id_unique"));
        assert!(e.iter().any(|i| i.what == "children_sorted"));

        // 5) has_left 与 left 不一致。
        let mut r = sample_tree();
        r.children[0].has_left = !r.children[0].has_left;
        let e = audit_tree(&r).unwrap_err();
        assert!(e.iter().any(|i| i.what == "has_left"));

        // 6) 分级分辨率越权：一档给了 Sampled / Full。
        let mut r = sample_tree();
        r.children[0].verdict = Verdict { status: RowStatus::Same(Resolution::Sampled), level_used: 1 };
        r.refresh_display();
        let e = audit_tree(&r).unwrap_err();
        assert!(e.iter().any(|i| i.what == "same_content_level"));

        // 7) 虚拟根被塞了条目。
        let mut r = sample_tree();
        r.left = Some(raw("root", meta(true, 0, 1000)));
        let e = audit_tree(&r).unwrap_err();
        assert!(e.iter().any(|i| i.what == "root_entries"));
    }

    #[test]
    fn strict_switch_follows_text_page_semantics() {
        assert!(strict_tree_enabled_from(Some("1"), false));
        assert!(strict_tree_enabled_from(Some("yes"), false));
        assert!(!strict_tree_enabled_from(Some("0"), true));
        assert!(!strict_tree_enabled_from(Some(""), true));
        assert!(!strict_tree_enabled_from(Some("false"), true));
        assert!(strict_tree_enabled_from(None, true), "未设时 debug 开");
        assert!(!strict_tree_enabled_from(None, false), "未设时 release 关");
        // debug/test 构建默认开启；正常树不 panic。
        assert!(strict_tree_on());
        audit_tree_strict(&sample_tree(), "unit");
    }

    #[test]
    #[should_panic(expected = "strict:tree")]
    fn strict_audit_panics_with_first_issue() {
        let mut r = sample_tree();
        r.children[0].bubbled = RowStatus::LeftNewer;
        audit_tree_strict(&r, "unit_bad");
    }

    #[test]
    fn audit_handles_100k_rows_linearly() {
        // 100 个目录 × 1000 个文件 = ~100100 行；只验证不崩、通过、耗时可接受。
        let mut fs = MemFs::new();
        for d in 0..100 {
            let l = format!("L/d{d}");
            let r = format!("R/d{d}");
            fs.dir(&l);
            fs.dir(&r);
            for f in 0..1000 {
                let name = format!("f{f}.txt");
                fs.file(&format!("{l}/{name}"), f as u64);
                fs.file(&format!("{r}/{name}"), f as u64);
            }
        }
        let out = build_tree(&fs, "L", "R", &TreeOptions::default(), &NoHash);
        assert!(!out.cancelled);
        let nodes = out.root.subtree_len();
        assert!(nodes >= 100_000, "nodes={nodes}");
        let t = std::time::Instant::now();
        assert_eq!(audit_tree(&out.root), Ok(()));
        let spent = t.elapsed();
        // debug 构建不做 10ms 硬断言；release 构建下应 ≤10ms。
        if !cfg!(debug_assertions) {
            assert!(spent.as_millis() <= 10, "audit 100k took {spent:?}");
        } else {
            assert!(spent.as_secs() < 5, "audit 100k took {spent:?}");
        }
    }

    #[test]
    fn apply_special_marks_filters_and_updates_overlay_counts_display() {
        let mut root = sample_tree();
        let before = count_tree(&root, ViewFilter::All);
        let keys = vec![
            ("a.txt".to_string(), RowKind::Both),              // 相同文件 → 标
            ("a.txt".to_string(), RowKind::Both),              // 重复键 → 只算一次
            ("only.txt".to_string(), RowKind::LeftOnly),       // 独有 → 不标
            ("sub".to_string(), RowKind::Both),                // 目录 → 不标
            ("sub/x.txt".to_string(), RowKind::Both),          // 大小不同（特别差异）→ 不标
            ("mix".to_string(), RowKind::ConflictLeft),        // 冲突行（单侧）→ 不标
            ("nope.txt".to_string(), RowKind::Both),           // 不存在 → 不标
        ];
        let applied = apply_special_marks(&mut root, &keys);
        assert_eq!(applied, vec![("a.txt".to_string(), RowKind::Both)]);
        let node = find_row(&root, "a.txt", RowKind::Both).unwrap();
        assert_eq!(node.verdict.status, RowStatus::SpecialDiff);
        assert_eq!(node.left_disp, SideDisp::Special);
        assert_eq!(node.right_disp, SideDisp::Special);
        let after = count_tree(&root, ViewFilter::All);
        assert_eq!(after.special, before.special + 1);
        assert_eq!(after.diff, before.diff);
        assert_eq!(after.same, before.same - 1);
        assert_eq!(audit_tree(&root), Ok(()), "标记后树仍满足全部不变量");
        // 已标过的键再次提交 → 结论已不是相同，不再标。
        assert!(apply_special_marks(&mut root, &[("a.txt".to_string(), RowKind::Both)]).is_empty());
    }

    #[test]
    fn apply_special_marks_bubbles_to_parent_without_rescanning() {
        let mut fs = MemFs::new();
        fs.dir("L/d").file("L/d/f.txt", 5);
        fs.dir("R/d").file("R/d/f.txt", 5);
        let out = build_tree(&fs, "L", "R", &TreeOptions::default(), &NoHash);
        let mut root = out.root;
        assert_eq!(count_tree(&root, ViewFilter::All).special, 0);
        let applied = apply_special_marks(&mut root, &[("d/f.txt".to_string(), RowKind::Both)]);
        assert_eq!(applied.len(), 1);
        let dir = find_row(&root, "d", RowKind::Both).unwrap();
        assert_eq!(dir.left_disp, SideDisp::Special, "父目录左侧冒泡成特别差异");
        assert_eq!(dir.right_disp, SideDisp::Special);
        assert_eq!(dir.bubbled, RowStatus::SpecialDiff);
        assert_eq!(root.bubbled, RowStatus::SpecialDiff);
        // 文件自身 + 冒泡成特别差异的父目录 d 都进 special 桶（count_tree 口径）。
        assert_eq!(count_tree(&root, ViewFilter::All).special, 2);
        assert_eq!(audit_tree(&root), Ok(()));
    }
}


#[cfg(test)]
mod scoped_tests {
    use super::*;
    use crate::compare::{ContentHash, FileCompare, HashOutcome};
    use crate::compare::VerifyCache;
    use crate::integration::{EntryMeta, FileSystem, RawEntry};
    use std::collections::HashMap;
    use std::sync::Mutex;

    fn meta(is_dir: bool, size: u64, secs: i64) -> EntryMeta {
        EntryMeta { is_dir, size, mtime_ns: secs * 1_000_000_000 }
    }

    struct CountingFs {
        dirs: Mutex<HashMap<String, Vec<RawEntry>>>,
        scans: Mutex<HashMap<String, usize>>,
    }

    impl CountingFs {
        fn new() -> Self {
            Self { dirs: Mutex::new(HashMap::new()), scans: Mutex::new(HashMap::new()) }
        }
        fn add_dir_entry(&self, dir: &str, name: &str, is_dir: bool, size: u64, secs: i64) {
            let mut m = self.dirs.lock().unwrap();
            let v = m.entry(dir.to_string()).or_default();
            v.retain(|e| e.name != name);
            v.push(RawEntry { name: name.to_string(), meta: meta(is_dir, size, secs) });
            v.sort_by(|a, b| crate::compare::name_key_cmp(&a.name, &b.name, false));
            if is_dir {
                m.entry(if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") })
                    .or_default();
            }
        }
        fn file(&self, path: &str, size: u64, secs: i64) {
            let (dir, name) = path.rsplit_once('/').unwrap();
            self.add_dir_entry(dir, name, false, size, secs);
        }
        fn dir(&self, path: &str) {
            let (dir, name) = match path.rsplit_once('/') {
                Some((a, b)) => (a, b),
                None => ("", path),
            };
            self.add_dir_entry(dir, name, true, 0, 1000);
        }
        fn reset_scans(&self) {
            self.scans.lock().unwrap().clear();
        }
        fn scan_count(&self, path: &str) -> usize {
            self.scans.lock().unwrap().get(path).copied().unwrap_or(0)
        }
    }

    impl FileSystem for CountingFs {
        fn impl_name(&self) -> &'static str { "counting" }
        fn exists(&self, path: &str) -> bool { self.dirs.lock().unwrap().contains_key(path) }
        fn size(&self, _path: &str) -> Option<u64> { None }
        fn list_names(&self, path: &str) -> Vec<String> {
            self.dirs.lock().unwrap().get(path).map(|v| v.iter().map(|e| e.name.clone()).collect()).unwrap_or_default()
        }
        fn list_entries(&self, dir: &str) -> Vec<RawEntry> {
            *self.scans.lock().unwrap().entry(dir.to_string()).or_insert(0) += 1;
            self.dirs.lock().unwrap().get(dir).cloned().unwrap_or_default()
        }
        fn is_dir(&self, path: &str) -> Option<bool> {
            Some(self.dirs.lock().unwrap().contains_key(path))
        }
    }

    struct NoHash;
    impl ContentHash for NoHash {
        fn compare_pair(&self, _l: &str, _r: &str) -> FileCompare { FileCompare::Unreadable }
        fn crc32(&self, _p: &str, _m: u32) -> HashOutcome { HashOutcome::unreadable() }
        fn md5(&self, _p: &str) -> HashOutcome { HashOutcome::unreadable() }
    }

    fn fixture() -> CountingFs {
        let fs = CountingFs::new();
        {
            let mut m = fs.dirs.lock().unwrap();
            m.entry("L".to_string()).or_default();
            m.entry("R".to_string()).or_default();
        }
        fs.dir("L/sub");
        fs.dir("R/sub");
        fs.file("L/a.txt", 3, 100);
        fs.file("R/a.txt", 3, 100);
        fs.file("L/b.txt", 4, 100);
        fs.file("R/b.txt", 4, 100);
        fs.file("L/sub/x.txt", 5, 100);
        fs.file("R/sub/x.txt", 5, 100);
        fs.file("L/sub/y.txt", 6, 100);
        fs.file("R/sub/y.txt", 6, 100);
        fs
    }

    fn opts() -> TreeOptions {
        TreeOptions {
            verify_cache: Some(std::sync::Arc::new(VerifyCache::new())),
            ..TreeOptions::default()
        }
    }

    fn rows_of(node: &Node, out: &mut Vec<String>) {
        for c in &node.children {
            out.push(format!(
                "{}|{:?}|{:?}|{}|{:?}|{:?}",
                c.rel_path, c.kind, c.verdict, c.bubbled.key(), c.left_disp, c.right_disp
            ));
            rows_of(c, out);
        }
    }

    fn assert_equivalent(a: &Node, b: &Node) {
        let mut ra = Vec::new();
        let mut rb = Vec::new();
        rows_of(a, &mut ra);
        rows_of(b, &mut rb);
        assert_eq!(ra, rb, "增量结果必须与全量重建逐项一致");
        assert_eq!(count_tree(a, ViewFilter::All), count_tree(b, ViewFilter::All));
        assert_eq!(audit_tree(a), Ok(()));
        assert_eq!(audit_tree(b), Ok(()));
    }

    #[test]
    fn scoped_matches_full_for_parent_segment_and_reuses_siblings() {
        let fs = fixture();
        let o = opts();
        let out = build_tree(&fs, "L", "R", &o, &NoHash);
        let base = out.root;

        // 改根段一个文件时间；父段（根层）重扫，sub 兄弟子树零重扫。
        fs.file("L/a.txt", 3, 200);
        fs.reset_scans();
        let mut scoped = base.clone();
        let r = refresh_scoped(&mut scoped, &fs, "L", "R", &o, &NoHash, &["a.txt".into()], None);
        assert!(r.changed && !r.fallback && !r.cancelled);
        assert_eq!(fs.scan_count("L"), 1);
        assert_eq!(fs.scan_count("R"), 1);
        assert_eq!(fs.scan_count("L/sub"), 0, "兄弟子树不重扫");
        assert_eq!(fs.scan_count("R/sub"), 0, "兄弟子树不重扫");
        let full = build_tree(&fs, "L", "R", &o, &NoHash).root;
        assert_equivalent(&scoped, &full);

        // 改子目录里的文件：只重扫子目录父段，根层零重扫。
        fs.file("L/sub/x.txt", 5, 300);
        fs.reset_scans();
        let mut scoped2 = scoped.clone();
        let r2 = refresh_scoped(
            &mut scoped2,
            &fs,
            "L",
            "R",
            &o,
            &NoHash,
            &["sub/x.txt".into()],
            None,
        );
        assert!(r2.changed && !r2.fallback);
        assert_eq!(fs.scan_count("L"), 0, "祖先层不重扫");
        assert_eq!(fs.scan_count("R"), 0, "祖先层不重扫");
        assert_eq!(fs.scan_count("L/sub"), 1);
        assert_eq!(fs.scan_count("R/sub"), 1);
        let full2 = build_tree(&fs, "L", "R", &o, &NoHash).root;
        assert_equivalent(&scoped2, &full2);
    }

    #[test]
    fn scoped_rebuilds_affected_new_subtree() {
        let fs = fixture();
        let o = opts();
        let base = build_tree(&fs, "L", "R", &o, &NoHash).root;

        // 新目录（含子文件）在两侧出现，受影响路径 "newdir"。
        fs.dir("L/newdir");
        fs.dir("R/newdir");
        fs.file("L/newdir/inner.txt", 7, 100);
        fs.file("R/newdir/inner.txt", 7, 100);
        let mut scoped = base.clone();
        let r = refresh_scoped(&mut scoped, &fs, "L", "R", &o, &NoHash, &["newdir".into()], None);
        assert!(r.changed && !r.fallback);
        let full = build_tree(&fs, "L", "R", &o, &NoHash).root;
        assert_equivalent(&scoped, &full);

        // 删除子树：旧树里 "sub" 应被移除。
        fs.dirs.lock().unwrap().remove("L/sub");
        fs.dirs.lock().unwrap().remove("R/sub");
        {
            let mut m = fs.dirs.lock().unwrap();
            for root in ["L", "R"] {
                if let Some(v) = m.get_mut(root) {
                    v.retain(|e| e.name != "sub");
                }
            }
        }
        let mut scoped2 = scoped.clone();
        let r2 = refresh_scoped(&mut scoped2, &fs, "L", "R", &o, &NoHash, &["sub".into()], None);
        assert!(r2.changed);
        let full2 = build_tree(&fs, "L", "R", &o, &NoHash).root;
        assert_equivalent(&scoped2, &full2);
        assert!(find_node(&scoped2, "sub").is_none(), "被删子树应从树里移除");
    }

    #[test]
    fn scoped_cancel_leaves_old_tree_untouched_and_unknown_parent_falls_back() {
        let fs = fixture();
        let o = opts();
        let base = build_tree(&fs, "L", "R", &o, &NoHash).root;
        let mut scoped = base.clone();
        let token = crate::cancel::CancelToken::new();
        token.cancel();
        let control = TreeControl {
            cancel: &token,
            progress: None,
            totals: None,
            state: None,
            live: None,
        };
        let r = refresh_scoped(
            &mut scoped,
            &fs,
            "L",
            "R",
            &o,
            &NoHash,
            &["a.txt".into()],
            Some(&control),
        );
        assert!(!r.changed && r.cancelled, "取消不产生新快照");
        assert_equivalent(&scoped, &base);

        // 未知父路径 → 回退全量（fallback=true，树不动）。
        let mut s2 = base.clone();
        let r2 = refresh_scoped(
            &mut s2,
            &fs,
            "L",
            "R",
            &o,
            &NoHash,
            &["ghost/file.txt".into()],
            None,
        );
        assert!(r2.fallback && !r2.changed);
        assert_equivalent(&s2, &base);

        // 空 affected → 无变化。
        let mut s3 = base.clone();
        let r3 = refresh_scoped(&mut s3, &fs, "L", "R", &o, &NoHash, &[], None);
        assert!(!r3.changed && !r3.fallback);
    }

    /// 单侧祖先目录下发生操作（复制/粘贴把文件搬进原来只有一侧的目录链）：
    /// 受影响的是深层目录（`deep/nest`），旧树里 `deep` 只有左侧。
    /// 下钻时必须按路径重新探右侧目录——旧条目里右侧是 `None` 不代表操作后还没有。
    #[test]
    fn scoped_deep_single_sided_ancestor_picks_up_new_other_side() {
        let fs = CountingFs::new();
        {
            let mut m = fs.dirs.lock().unwrap();
            m.entry("L".to_string()).or_default();
            m.entry("R".to_string()).or_default();
        }
        fs.dir("L/deep");
        fs.dir("L/deep/nest");
        fs.file("L/deep/nest/x.txt", 3, 100);
        let o = opts();
        let base = build_tree(&fs, "L", "R", &o, &NoHash).root;
        assert!(find_node(&base, "deep/nest/x.txt").is_some());
        assert_eq!(find_node(&base, "deep").map(|n| n.right.is_some()), Some(false));

        // 模拟「本侧独有文件复制到右侧」：右侧长出 deep/nest/x.txt。
        fs.dir("R/deep");
        fs.dir("R/deep/nest");
        fs.file("R/deep/nest/x.txt", 3, 100);
        let mut scoped = base.clone();
        let r = refresh_scoped(
            &mut scoped,
            &fs,
            "L",
            "R",
            &o,
            &NoHash,
            &["deep/nest".into()],
            None,
        );
        assert!(r.changed && !r.fallback && !r.cancelled);
        let node = find_node(&scoped, "deep/nest/x.txt").expect("x.txt 仍在树里");
        assert!(node.right.is_some(), "复制后右侧必须出现 x.txt");
        assert_eq!(node.kind, RowKind::Both);
        let full = build_tree(&fs, "L", "R", &o, &NoHash).root;
        assert_equivalent(&scoped, &full);
    }

    #[test]
    fn scoped_rescan_descends_into_sibling_branch_whose_child_changed() {
        // 同批里既有根层目录（d3）又有更深目录（d0/d1）的复制新增：根层被重扫时，
        // d0 的孩子变了（parents 的键就是 d0 自己），必须继续往下钻，不能克隆旧子树。
        let fs = CountingFs::new();
        {
            let mut m = fs.dirs.lock().unwrap();
            m.entry("L".to_string()).or_default();
            m.entry("R".to_string()).or_default();
        }
        fs.dir("L/d0");
        fs.dir("L/d0/d1");
        fs.file("L/d0/d1/same.txt", 4, 100);
        fs.dir("R/d0");
        fs.dir("R/d0/d1");
        fs.file("R/d0/d1/same.txt", 4, 100);
        fs.file("R/d0/d1/root.txt", 3, 100);
        fs.dir("R/d3");
        fs.file("R/d3/root.txt", 3, 100);
        let o = opts();
        let base = build_tree(&fs, "L", "R", &o, &NoHash).root;
        assert_eq!(find_node(&base, "d0/d1/root.txt").map(|n| n.kind), Some(RowKind::RightOnly));
        assert_eq!(find_node(&base, "d3/root.txt").map(|n| n.kind), Some(RowKind::RightOnly));

        // 模拟复制到左侧：d0/d1 与 d3 都新长出文件。
        fs.dir("L/d3");
        fs.file("L/d0/d1/root.txt", 3, 100);
        fs.file("L/d3/root.txt", 3, 100);
        let mut scoped = base.clone();
        let r = refresh_scoped(
            &mut scoped,
            &fs,
            "L",
            "R",
            &o,
            &NoHash,
            &["d3".into(), "d0/d1".into()],
            None,
        );
        assert!(r.changed && !r.fallback && !r.cancelled);
        let deep = find_node(&scoped, "d0/d1/root.txt").expect("d0/d1/root.txt 必须在树里");
        assert_eq!(deep.kind, RowKind::Both, "深一层分支的新增文件也要刷新");
        let root = find_node(&scoped, "d3/root.txt").expect("d3/root.txt 必须在树里");
        assert_eq!(root.kind, RowKind::Both);
        let full = build_tree(&fs, "L", "R", &o, &NoHash).root;
        assert_equivalent(&scoped, &full);
    }
}
