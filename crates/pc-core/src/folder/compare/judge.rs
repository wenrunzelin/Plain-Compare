//! 三档判定。**逐档累积**：二档 = 一档 + CRC32，三档 = 一档 + 全文逐字节比对
//! （历史键名仍叫 `md5`；大文件先做 CRC 采样，但采样只用于否定，相同必须全文比过）。
//!
//! # 一档（时间 + 大小）
//!
//! 顺序照 03-§2.1：**先比时间，再比大小**。
//!
//! | 情况 | 结论 |
//! |---|---|
//! | 两侧都是目录 | **相同**，不看元数据（目录的时间只反映"名字表被改过"，不携带内容信息） |
//! | 时间差超出容差 | 较新 / 较旧（**不再看大小**） |
//! | 时间相同、大小不同 | 特别差异（时间一样却不是同一份内容） |
//! | 时间相同、大小相同 | 相同 → **这才进下一档** |
//!
//! # 为什么必须"累积"
//!
//! 后档只对**前档判为相同**的文件对追加校验，前档的结论永远保留。
//! 若把二档理解成"只看 CRC32"，时间不同但内容相同的两个文件会被判成"相同"——
//! 而它明明不是同一时刻的版本。`crc_is_not_computed_for_rows_already_decided`
//! 这条判据盯的就是"不该算的别算"。
//!
//! # 「相同」分三种分辨率
//!
//! 定稿对二档有硬要求：**大文件采样得到的相同不能与全量校验共用「相同」两个字**。
//! 所以结论里带 [`Resolution`]：只比过元数据 / 内容只采样过 / 全量比过。
//! 界面上「采样相同」要能说明"只比了首中尾三段"——否则等于替用户承诺了一件没做的事。

use crate::compare::{PairRow, RowKind};
use crate::integration::{EntryMeta, RawEntry};

/// 比较档位。数值与 `config.diff.level` 一致（1/2/3）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JudgeLevel {
    /// 一档：时间 + 大小
    Fast = 1,
    /// 二档：一档 + CRC32
    Crc32 = 2,
    /// 三档：一档 + 全文逐字节比对（历史键名 md5；不计算 MD5 哈希）
    Md5 = 3,
}

impl JudgeLevel {
    /// 越界一律退回一档：配置写坏不该让比较跑不起来（与"配置损坏退回默认"同一态度）。
    pub const fn from_u8(n: u8) -> Self {
        match n {
            3 => Self::Md5,
            2 => Self::Crc32,
            _ => Self::Fast,
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Crc32 => "crc32",
            Self::Md5 => "md5",
        }
    }
}

/// 「相同」验到什么程度。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    /// 只比了元数据（时间 + 大小）
    Meta,
    /// 比过内容，但大文件只采样了首 / 中 / 尾三段
    Sampled,
    /// 全量比过内容
    Full,
}

impl Resolution {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Meta => "meta",
            Self::Sampled => "sampled",
            Self::Full => "full",
        }
    }
}

/// 一行的判定结果。与 03-§8.1 的六种着色语义一一对应。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowStatus {
    /// 相同。**带分辨率**：只比元数据 / 采样比过 / 全量比过。
    Same(Resolution),
    LeftNewer,
    RightNewer,
    LeftOnly,
    RightOnly,
    /// 时间相同（或元数据相同）但内容不同
    SpecialDiff,
}

impl RowStatus {
    /// 稳定键名，进 dump 与日志。
    pub const fn key(self) -> &'static str {
        match self {
            Self::Same(_) => "same",
            Self::LeftNewer => "left_newer",
            Self::RightNewer => "right_newer",
            Self::LeftOnly => "left_only",
            Self::RightOnly => "right_only",
            Self::SpecialDiff => "special",
        }
    }

    pub const fn resolution(self) -> Option<Resolution> {
        match self {
            Self::Same(r) => Some(r),
            _ => None,
        }
    }

    pub const fn is_same(self) -> bool {
        matches!(self, Self::Same(_))
    }

    pub const fn is_difference(self) -> bool {
        !self.is_same()
    }
}

/// 判定结果：状态 + 这个结论是哪一档给的。
///
/// `level_used` 不是装饰：界面上要能回答"这行到底验过内容没有"，
/// 而同一个 `Same` 可能是一档给的、也可能是三档全量给的。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub status: RowStatus,
    pub level_used: u8,
}

/// 判定要用到的设置。来源是会话规则，不是全局配置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JudgeOptions {
    pub level: JudgeLevel,
    /// 时间容差（秒）。复制/同步会带 1~2 秒误差，写 0 会把"刚拷过来的同一份文件"全判成不同。
    pub tolerance_sec: u32,
    /// 大文件采样阈值（MB）。达到即降级为采样。
    pub crc_sample_mb: u32,
}

impl Default for JudgeOptions {
    fn default() -> Self {
        Self {
            level: JudgeLevel::Fast,
            tolerance_sec: 2,
            crc_sample_mb: 100,
        }
    }
}

/// 采样规则声明（T-3：算法本期不变，仅声明化）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SamplingRule {
    NoSample,
    /// 头 / 中 / 尾各一块；块大小固定 1 MiB，阈值取会话规则 `crc_sample_mb`。
    HeadMidTail { chunk_bytes: u64, threshold_from_rules: bool },
}

impl SamplingRule {
    pub const fn key(self) -> &'static str {
        match self {
            Self::NoSample => "none",
            Self::HeadMidTail { .. } => "head_mid_tail",
        }
    }
}

/// 档位插件声明：稳定键/编号/文案键/是否读内容/升级来源/采样规则。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LevelSpec {
    pub key: &'static str,
    pub num: u8,
    pub label_key: &'static str,
    pub needs_content: bool,
    pub upgrade_from: &'static [&'static str],
    pub sampling: SamplingRule,
}

pub type LevelInfo = LevelSpec;

/// 一行配对的判定输入（插件只读这些事实，不碰盘、不碰配置）。
pub struct PairInput<'a> {
    pub opts: JudgeOptions,
    pub left: &'a EntryMeta,
    pub right: &'a EntryMeta,
    pub left_path: Option<&'a str>,
    pub right_path: Option<&'a str>,
}

/// 档位插件契约（仅编译期扩展：只内置 fast/crc32/md5）。
pub trait ScanLevel: Send + Sync {
    fn spec(&self) -> LevelSpec;
    fn judge(&self, row: &PairInput<'_>, io: &dyn ContentHash, cache: Option<&crate::compare::VerifyCache>) -> Verdict;
    fn refine(&self, row: &PairInput<'_>, prior: Verdict, io: &dyn ContentHash, cache: Option<&crate::compare::VerifyCache>) -> Verdict;
}

/// 档位注册表：只内置 3 档；按 key/num 双向查找；越界退最低档。
pub struct LevelRegistry {
    plugins: Vec<Box<dyn ScanLevel>>,
    specs: Vec<LevelInfo>,
}

impl LevelRegistry {
    pub fn builtin() -> Self {
        Self::from_plugins(vec![Box::new(FastLevel), Box::new(Crc32Level), Box::new(Md5Level)])
    }
    fn from_plugins(plugins: Vec<Box<dyn ScanLevel>>) -> Self {
        let specs = plugins.iter().map(|p| p.spec()).collect();
        Self { plugins, specs }
    }
    pub fn levels(&self) -> &[LevelInfo] { &self.specs }
    pub fn by_key(&self, key: &str) -> Option<&dyn ScanLevel> {
        self.plugins.iter().find(|p| p.spec().key == key).map(|p| p.as_ref())
    }
    pub fn by_num(&self, num: u8) -> &dyn ScanLevel {
        self.plugins.iter().find(|p| p.spec().num == num).unwrap_or(&self.plugins[0]).as_ref()
    }
    pub fn accepts_prior(&self, target_key: &str, prior_key: &str) -> bool {
        self.by_key(target_key).is_some_and(|p| p.spec().upgrade_from.contains(&prior_key))
    }
    /// 按声明解析升级链（测试链式插件用；不跳级）。
    pub fn upgrade_chain(&self, target_key: &str) -> Vec<&str> {
        let mut chain: Vec<&str> = Vec::new();
        let mut cur = self.by_key(target_key);
        while let Some(p) = cur {
            let spec = p.spec();
            chain.push(spec.key);
            cur = spec.upgrade_from.iter().find_map(|k| self.by_key(k));
        }
        chain.reverse();
        chain
    }
}

pub fn level_registry() -> &'static LevelRegistry {
    static REG: std::sync::OnceLock<LevelRegistry> = std::sync::OnceLock::new();
    REG.get_or_init(LevelRegistry::builtin)
}

fn base_verdict(opts: JudgeOptions, left: &EntryMeta, right: &EntryMeta) -> Verdict {
    if left.is_dir {
        return Verdict { status: RowStatus::Same(Resolution::Meta), level_used: 1 };
    }
    let tol = i64::from(opts.tolerance_sec) * 1_000_000_000;
    let diff = left.mtime_ns.saturating_sub(right.mtime_ns);
    if diff.unsigned_abs() as i128 > tol as i128 {
        return Verdict {
            status: if diff > 0 { RowStatus::LeftNewer } else { RowStatus::RightNewer },
            level_used: 1,
        };
    }
    if left.size != right.size {
        return Verdict { status: RowStatus::SpecialDiff, level_used: 1 };
    }
    Verdict { status: RowStatus::Same(Resolution::Meta), level_used: 1 }
}

fn cache_key_for(row: &PairInput<'_>) -> Option<u64> {
    let (Some(lp), Some(rp)) = (row.left_path, row.right_path) else { return None; };
    Some(crate::compare::key_of(lp, row.left.size, row.left.mtime_ns, rp, row.right.size, row.right.mtime_ns))
}

fn cached_hit(row: &PairInput<'_>, cache: Option<&crate::compare::VerifyCache>) -> Option<Verdict> {
    let k = cache_key_for(row)?;
    cache?.pick(k, row.opts.level as u8)
}

/// 一档插件：时间 + 大小（不读内容）。
pub struct FastLevel;
impl ScanLevel for FastLevel {
    fn spec(&self) -> LevelSpec {
        LevelSpec { key: "fast", num: 1, label_key: "cmp.rule.level.1", needs_content: false, upgrade_from: &[], sampling: SamplingRule::NoSample }
    }
    fn judge(&self, row: &PairInput<'_>, _io: &dyn ContentHash, _cache: Option<&crate::compare::VerifyCache>) -> Verdict {
        base_verdict(row.opts, row.left, row.right)
    }
    fn refine(&self, _row: &PairInput<'_>, prior: Verdict, _io: &dyn ContentHash, _cache: Option<&crate::compare::VerifyCache>) -> Verdict { prior }
}

/// 二档插件：一档 + CRC32（大文件采样如实标 Sampled/Full；读不了退回一档）。
pub struct Crc32Level;
impl ScanLevel for Crc32Level {
    fn spec(&self) -> LevelSpec {
        LevelSpec { key: "crc32", num: 2, label_key: "cmp.rule.level.2", needs_content: true, upgrade_from: &["fast"], sampling: SamplingRule::HeadMidTail { chunk_bytes: 1024 * 1024, threshold_from_rules: true } }
    }
    fn judge(&self, row: &PairInput<'_>, io: &dyn ContentHash, cache: Option<&crate::compare::VerifyCache>) -> Verdict {
        let base = base_verdict(row.opts, row.left, row.right);
        if base.status.is_same() && base.level_used == 1 { self.refine(row, base, io, cache) } else { base }
    }
    fn refine(&self, row: &PairInput<'_>, prior: Verdict, io: &dyn ContentHash, cache: Option<&crate::compare::VerifyCache>) -> Verdict {
        if !prior.status.is_same() { return prior; }
        let (Some(lp), Some(rp)) = (row.left_path, row.right_path) else { return prior; };
        if let Some(v) = cached_hit(row, cache) { return v; }
        let key = cache_key_for(row);
        let lc = io.crc32(lp, row.opts.crc_sample_mb);
        let rc = io.crc32(rp, row.opts.crc_sample_mb);
        let v = match (lc.digest, rc.digest) {
            (Some(a), Some(b)) => {
                if a != b {
                    Verdict { status: RowStatus::SpecialDiff, level_used: 2 }
                } else {
                    Verdict { status: RowStatus::Same(if lc.sampled || rc.sampled { Resolution::Sampled } else { Resolution::Full }), level_used: 2 }
                }
            }
            _ => prior,
        };
        cache_put(cache, key, v);
        v
    }
}

/// 三档插件（历史键名 md5）：一档 + 全文逐字节比对；大文件仅用 CRC 采样做否定，
/// 相同必须 Full；不调用 crc32 插件本身。
pub struct Md5Level;
impl ScanLevel for Md5Level {
    fn spec(&self) -> LevelSpec {
        LevelSpec { key: "md5", num: 3, label_key: "cmp.rule.level.3", needs_content: true, upgrade_from: &["fast"], sampling: SamplingRule::HeadMidTail { chunk_bytes: 1024 * 1024, threshold_from_rules: true } }
    }
    fn judge(&self, row: &PairInput<'_>, io: &dyn ContentHash, cache: Option<&crate::compare::VerifyCache>) -> Verdict {
        let base = base_verdict(row.opts, row.left, row.right);
        if base.status.is_same() && base.level_used == 1 { self.refine(row, base, io, cache) } else { base }
    }
    fn refine(&self, row: &PairInput<'_>, prior: Verdict, io: &dyn ContentHash, cache: Option<&crate::compare::VerifyCache>) -> Verdict {
        if !prior.status.is_same() { return prior; }
        let (Some(lp), Some(rp)) = (row.left_path, row.right_path) else { return prior; };
        if let Some(v) = cached_hit(row, cache) { return v; }
        let key = cache_key_for(row);
        let threshold = u64::from(row.opts.crc_sample_mb) * 1024 * 1024;
        if row.opts.crc_sample_mb > 0 && row.left.size >= threshold {
            let lc = io.crc32(lp, row.opts.crc_sample_mb);
            let rc = io.crc32(rp, row.opts.crc_sample_mb);
            if let (Some(a), Some(b)) = (lc.digest, rc.digest) {
                if a != b {
                    let v = Verdict { status: RowStatus::SpecialDiff, level_used: 2 };
                    cache_put(cache, key, v);
                    return v;
                }
            }
        }
        let v = match io.compare_pair(lp, rp) {
            FileCompare::Same => Verdict { status: RowStatus::Same(Resolution::Full), level_used: 3 },
            FileCompare::Differ => Verdict { status: RowStatus::SpecialDiff, level_used: 3 },
            _ => {
                let lc = io.crc32(lp, row.opts.crc_sample_mb);
                let rc = io.crc32(rp, row.opts.crc_sample_mb);
                match (lc.digest, rc.digest) {
                    (Some(a), Some(b)) => Verdict {
                        status: if a != b { RowStatus::SpecialDiff } else { RowStatus::Same(if lc.sampled || rc.sampled { Resolution::Sampled } else { Resolution::Full }) },
                        level_used: 2,
                    },
                    _ => prior,
                }
            }
        };
        cache_put(cache, key, v);
        v
    }
}

/// 一次判定的输入。
pub struct JudgeInput<'a> {
    pub options: JudgeOptions,
    /// 内容校验缓存（**二档、三档共用**，可关）。`None` = 每次都真读。
    /// 存的是整条结论（含档位），所以二档的"采样相同"不会被当成三档结论。
    pub cache: Option<&'a crate::compare::VerifyCache>,
    pub left: &'a [RawEntry],
    pub right: &'a [RawEntry],
    /// 与 `left` 一一对应的完整路径（core 不拼路径，由调用方给）。
    pub left_paths: &'a [String],
    pub right_paths: &'a [String],
    pub rows: &'a [PairRow],
}

/// 内容指纹的来源。**做成 trait 是为了判据不碰真文件**：
/// "CRC32 不同""MD5 读不了"这些在真磁盘上很难凑，这里一行就能造。
pub trait ContentHash {
    /// CRC32。文件大于等于 `sample_mb` 时允许只采样，`sampled` 要如实报。
    fn crc32(&self, path: &str, sample_mb: u32) -> HashOutcome;
    /// MD5，**一律全量**（保留接口供精确比较/历史兼容实现；三档已改用 `compare_pair` 逐字节比对）。
    fn md5(&self, path: &str) -> HashOutcome;

    /// 逐字节比一对文件。
    ///
    /// **三档用它代替"两侧各算一遍 MD5"**：MD5 是 CPU 密集的（单核 ~570MB/s），
    /// 而"读两块、比一块"只要 I/O，读到第一个不同的字节就能下结论 ——
    /// 相同才需要读到底。比 MD5 快，而且没有碰撞可能（更严格）。
    ///
    /// 默认实现退回 MD5：判据里的假哈希源不必实现它。
    fn compare_pair(&self, left: &str, right: &str) -> FileCompare {
        let (l, r) = self.md5_pair(left, right);
        match (l.digest, r.digest) {
            (Some(a), Some(b)) if a == b => FileCompare::Same,
            (Some(_), Some(_)) => FileCompare::Differ,
            _ => FileCompare::Unreadable,
        }
    }

    /// 一次算一对文件的 MD5。
    ///
    /// 默认逐个来；真实现两类一共就一次全量读，能并行就并行——
    /// MD5 是 CPU 密集的（这台机器单核 ~570MB/s），两侧同时算能把墙钟时间砍近一半。
    /// 判据里的假哈希源用默认实现即可，不受影响。
    fn md5_pair(&self, left: &str, right: &str) -> (HashOutcome, HashOutcome) {
        (self.md5(left), self.md5(right))
    }

    /// 有没有人按了"取消"。
    ///
    /// 三档对 39GB 的目录就是读 78GB 内容 —— 一个 4GB 的镜像能连着读十几秒，
    /// 这期间如果只按"条目批次"查取消，按钮按下去要等这一整批算完才生效
    /// （2026-11-05 搭档实报"取消也卡死"）。所以让**读文件的循环自己**也查一次：
    /// 实现方每读若干 MB 问一遍，为真就立刻返回，别等这一批。
    ///
    /// 默认 `false`：测试里的假哈希源不关心取消。
    fn stop_requested(&self) -> bool {
        false
    }
}

/// 两个文件比下来的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileCompare {
    /// 读到底、每一块都相同。
    Same,
    /// 找到不同（或在不同的位置结束）。
    Differ,
    /// 读不了（不存在 / 没权限 / 被取消）。**不能当成"相同"**。
    Unreadable,
}

/// 一次指纹计算的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HashOutcome {
    /// 指纹值（CRC32 占低 32 位）。`None` = 读不了 / 被取消。
    ///
    /// **读不了不判差异，也不当成相同**：结论退回上一档，并如实标出分辨率。
    pub digest: Option<u128>,
    pub sampled: bool,
}

impl HashOutcome {
    pub const fn full(digest: u128) -> Self {
        Self {
            digest: Some(digest),
            sampled: false,
        }
    }
    pub const fn sampled(digest: u128) -> Self {
        Self {
            digest: Some(digest),
            sampled: true,
        }
    }
    pub const fn unreadable() -> Self {
        Self {
            digest: None,
            sampled: false,
        }
    }
}

/// 逐行判定。顺序与输入的 `rows` 一一对应。
pub fn judge_rows(input: &JudgeInput<'_>, hashes: &dyn ContentHash) -> Vec<Verdict> {
    judge_rows_with(input, hashes, |_| true)
}

/// 逐行判，并且**每判完一行回调一次**。
///
/// 回调给调用方记账用（报进度 / 查取消），返回 `false` 表示"别再判了"。
/// 为什么必须逐行：三档判一行就可能连着读掉几个 GB，一整层判完才 tick 一次的话，
/// 界面会一直停在"0 个目录 / 0 个条目"，取消也要等这一层跑完
/// （2026-11-05 搭档实报：39G、三档、一分钟没动静）。
///
/// 返回空 = 中途被叫停（调用方据此收手并置 `cancelled`）。
pub fn judge_rows_with(
    input: &JudgeInput<'_>,
    hashes: &dyn ContentHash,
    mut on_row: impl FnMut(&PairRow) -> bool,
) -> Vec<Verdict> {
    let mut out = Vec::with_capacity(input.rows.len());
    for row in input.rows {
        // 每个文件对**判之前**问两句：哈希源自己说停（读文件时按的取消），
        // 或者调用方记账时发现该停（条目批次 / 时间到了且令牌已置位）。
        if hashes.stop_requested() {
            return Vec::new();
        }
        out.push(judge_one(input, row, hashes));
        if !on_row(row) {
            return Vec::new();
        }
    }
    out
}

fn judge_one(input: &JudgeInput<'_>, row: &PairRow, hashes: &dyn ContentHash) -> Verdict {
    match row.kind {
        RowKind::LeftOnly | RowKind::ConflictLeft => Verdict {
            status: RowStatus::LeftOnly,
            level_used: 1,
        },
        RowKind::RightOnly | RowKind::ConflictRight => Verdict {
            status: RowStatus::RightOnly,
            level_used: 1,
        },
        RowKind::Both => {
            let li = row.left.expect("both 行必须有左下标");
            let ri = row.right.expect("both 行必须有右下标");
            judge_pair(
                input.options,
                &input.left[li].meta,
                &input.right[ri].meta,
                input.left_paths.get(li).map(String::as_str),
                input.right_paths.get(ri).map(String::as_str),
                hashes,
                input.cache,
            )
        }
    }
}

/// 两侧都有的那一行怎么判：按目标档查注册表插件（档位隔离；内置 3 档）。
pub(crate) fn judge_pair(
    opts: JudgeOptions,
    left: &EntryMeta,
    right: &EntryMeta,
    left_path: Option<&str>,
    right_path: Option<&str>,
    hashes: &dyn ContentHash,
    cache: Option<&crate::compare::VerifyCache>,
) -> Verdict {
    judge_pair_with(level_registry(), opts, left, right, left_path, right_path, hashes, cache)
}

/// 框架核心：按注册表声明的 `upgrade_from` 串出升级链（首档 `judge`，其后逐档 `refine`），
/// 前一档判出不同就立即停（**不跳级、也不白读内容**）。
/// 独立成带注册表参数的函数，便于单测用 spy / 链式假插件断言"谁被调了"。
fn judge_pair_with(
    reg: &LevelRegistry,
    opts: JudgeOptions,
    left: &EntryMeta,
    right: &EntryMeta,
    left_path: Option<&str>,
    right_path: Option<&str>,
    hashes: &dyn ContentHash,
    cache: Option<&crate::compare::VerifyCache>,
) -> Verdict {
    let target = reg.by_num(opts.level as u8);
    let chain = reg.upgrade_chain(target.spec().key);
    let row = PairInput { opts, left, right, left_path, right_path };
    let mut keys = chain.into_iter();
    let Some(first_key) = keys.next() else {
        return base_verdict(opts, left, right);
    };
    let Some(first) = reg.by_key(first_key) else {
        return base_verdict(opts, left, right);
    };
    let mut verdict = first.judge(&row, hashes, cache);
    for key in keys {
        if !verdict.status.is_same() {
            break;
        }
        if let Some(plugin) = reg.by_key(key) {
            verdict = plugin.refine(&row, verdict, hashes, cache);
        }
    }
    verdict
}

/// 记一条结论进缓存。**只记二档及以上的。**
///
/// 一档的"相同"根本没读过内容（`level_used == 1`），记下来等于把"没验"当成"验过"，
/// 下一轮直接跳过——那是最坏的一种"优化"。读不了的结论也走这条，同样不记。
fn cache_put(
    cache: Option<&crate::compare::VerifyCache>,
    key: Option<u64>,
    v: Verdict,
) {
    if let (Some(c), Some(k)) = (cache, key) {
        if v.level_used >= 2 {
            c.remember(k, v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compare::pair_rows;
    use std::cell::Cell;
    use std::collections::HashMap;

    fn file(size: u64, secs: i64) -> EntryMeta {
        EntryMeta {
            is_dir: false,
            size,
            mtime_ns: secs * 1_000_000_000,
        }
    }

    fn dir(secs: i64) -> EntryMeta {
        EntryMeta {
            is_dir: true,
            size: 0,
            mtime_ns: secs * 1_000_000_000,
        }
    }

    fn entry(name: &str, meta: EntryMeta) -> RawEntry {
        RawEntry {
            name: name.to_string(),
            meta,
        }
    }

    /// 假指纹源：按路径查表，并记录被调用了几次（用来验"不该算的别算"）。
    struct FakeHash {
        crc: HashMap<String, HashOutcome>,
        md5: HashMap<String, HashOutcome>,
        crc_calls: Cell<usize>,
        md5_calls: Cell<usize>,
        cmp_calls: Cell<usize>,
        cmp: Option<FileCompare>,
    }

    impl FakeHash {
        fn new() -> Self {
            Self {
                crc: HashMap::new(),
                md5: HashMap::new(),
                crc_calls: Cell::new(0),
                md5_calls: Cell::new(0),
                cmp_calls: Cell::new(0),
                cmp: None,
            }
        }
        fn with_crc(mut self, path: &str, out: HashOutcome) -> Self {
            self.crc.insert(path.to_string(), out);
            self
        }
        fn with_compare(mut self, out: FileCompare) -> Self {
            self.cmp = Some(out);
            self
        }
        fn with_md5(mut self, path: &str, out: HashOutcome) -> Self {
            self.md5.insert(path.to_string(), out);
            self
        }
    }

    impl ContentHash for FakeHash {
        fn compare_pair(&self, _l: &str, _r: &str) -> FileCompare {
            self.cmp_calls.set(self.cmp_calls.get() + 1);
            self.cmp.unwrap_or(FileCompare::Unreadable)
        }
        fn crc32(&self, path: &str, _sample_mb: u32) -> HashOutcome {
            self.crc_calls.set(self.crc_calls.get() + 1);
            self.crc.get(path).copied().unwrap_or(HashOutcome::unreadable())
        }
        fn md5(&self, path: &str) -> HashOutcome {
            self.md5_calls.set(self.md5_calls.get() + 1);
            self.md5.get(path).copied().unwrap_or(HashOutcome::unreadable())
        }
    }

    /// 造一对同名的行，返回 (输入用的两串条目, 行, 路径)。
    fn one_pair(l: EntryMeta, r: EntryMeta) -> (Vec<RawEntry>, Vec<RawEntry>, Vec<String>, Vec<String>) {
        let left = vec![entry("a.txt", l)];
        let right = vec![entry("a.txt", r)];
        (
            left,
            right,
            vec!["L/a.txt".to_string()],
            vec!["R/a.txt".to_string()],
        )
    }

    fn judge(opts: JudgeOptions, l: EntryMeta, r: EntryMeta, hashes: &dyn ContentHash) -> Verdict {
        let (left, right, lp, rp) = one_pair(l, r);
        let (rows, _) = pair_rows(&left, &right);
        let input = JudgeInput {
            options: opts,
            cache: None,
            left: &left,
            right: &right,
            left_paths: &lp,
            right_paths: &rp,
            rows: &rows,
        };
        judge_rows(&input, hashes).remove(0)
    }

    fn judge_cached(
        opts: JudgeOptions,
        l: EntryMeta,
        r: EntryMeta,
        hashes: &dyn ContentHash,
        cache: &crate::compare::VerifyCache,
    ) -> Verdict {
        let (left, right, lp, rp) = one_pair(l, r);
        let (rows, _) = pair_rows(&left, &right);
        let input = JudgeInput {
            options: opts,
            cache: Some(cache),
            left: &left,
            right: &right,
            left_paths: &lp,
            right_paths: &rp,
            rows: &rows,
        };
        judge_rows(&input, hashes).remove(0)
    }

    fn opts(level: JudgeLevel) -> JudgeOptions {
        JudgeOptions {
            level,
            ..JudgeOptions::default()
        }
    }

    #[test]
    fn dirs_are_same_regardless_of_their_timestamps() {
        // 目录时间不携带内容信息：批量复制会把它整体刷新，按它比会让父节点莫名"较新"。
        let h = FakeHash::new();
        let v = judge(opts(JudgeLevel::Fast), dir(1000), dir(9_000_000), &h);
        assert_eq!(v.status, RowStatus::Same(Resolution::Meta));
    }

    #[test]
    fn newer_side_is_decided_by_time_before_size() {
        let h = FakeHash::new();
        // 左更新，而且大小也不同 —— 结论仍是"左较新"，不是特别差异。
        let v = judge(opts(JudgeLevel::Fast), file(100, 1000), file(200, 500), &h);
        assert_eq!(v.status, RowStatus::LeftNewer);
        let v = judge(opts(JudgeLevel::Fast), file(200, 500), file(100, 1000), &h);
        assert_eq!(v.status, RowStatus::RightNewer);
    }

    #[test]
    fn same_time_different_size_is_special() {
        let h = FakeHash::new();
        let v = judge(opts(JudgeLevel::Fast), file(100, 1000), file(200, 1000), &h);
        assert_eq!(v.status, RowStatus::SpecialDiff);
    }

    #[test]
    fn tolerance_boundary_is_inclusive() {
        let h = FakeHash::new();
        // 默认容差 2 秒：差 2 秒算相同，差 3 秒算不同。
        let v = judge(opts(JudgeLevel::Fast), file(10, 1002), file(10, 1000), &h);
        assert_eq!(v.status, RowStatus::Same(Resolution::Meta));
        let v = judge(opts(JudgeLevel::Fast), file(10, 1003), file(10, 1000), &h);
        assert_eq!(v.status, RowStatus::LeftNewer);
    }

    #[test]
    fn level1_does_not_touch_content_hashes() {
        let h = FakeHash::new();
        let _ = judge(opts(JudgeLevel::Fast), file(10, 1000), file(10, 1000), &h);
        assert_eq!(h.crc_calls.get(), 0, "一档不该读内容");
        assert_eq!(h.md5_calls.get(), 0);
    }

    #[test]
    fn level2_upgrades_to_special_when_crc_differs() {
        let h = FakeHash::new()
            .with_crc("L/a.txt", HashOutcome::full(0xAAAA))
            .with_crc("R/a.txt", HashOutcome::full(0xBBBB));
        let v = judge(opts(JudgeLevel::Crc32), file(10, 1000), file(10, 1000), &h);
        assert_eq!(v.status, RowStatus::SpecialDiff);
        assert_eq!(v.level_used, 2);
    }

    #[test]
    fn level2_keeps_same_when_crc_matches() {
        let h = FakeHash::new()
            .with_crc("L/a.txt", HashOutcome::full(0xAAAA))
            .with_crc("R/a.txt", HashOutcome::full(0xAAAA));
        let v = judge(opts(JudgeLevel::Crc32), file(10, 1000), file(10, 1000), &h);
        assert_eq!(v.status, RowStatus::Same(Resolution::Full));
        assert_eq!(v.level_used, 2);
        assert_eq!(h.md5_calls.get(), 0, "二档不该算 MD5");
    }

    #[test]
    fn sampled_crc_must_not_be_called_plain_same() {
        // 定稿的硬要求：采样相同 ≠ 相同，分辨率要如实标 Sampled。
        let h = FakeHash::new()
            .with_crc("L/a.txt", HashOutcome::sampled(0xAAAA))
            .with_crc("R/a.txt", HashOutcome::sampled(0xAAAA));
        let v = judge(opts(JudgeLevel::Crc32), file(10, 1000), file(10, 1000), &h);
        assert_eq!(v.status, RowStatus::Same(Resolution::Sampled));
    }

    #[test]
    fn crc_is_not_computed_for_rows_already_decided() {
        // 累积的核心：一档已判"较新"的行，二档不许再去读内容。
        // 这条能过，才说明"后档只在前档判相同的前提下追加"落进了代码。
        let h = FakeHash::new()
            .with_crc("L/a.txt", HashOutcome::full(0xAAAA))
            .with_crc("R/a.txt", HashOutcome::full(0xBBBB));
        let v = judge(opts(JudgeLevel::Md5), file(10, 1000), file(10, 5000), &h);
        assert_eq!(v.status, RowStatus::RightNewer);
        assert_eq!(h.crc_calls.get(), 0, "一档已判差异，二档不该读内容");
        assert_eq!(h.md5_calls.get(), 0, "二档都没跑，三档更不该跑");
    }

    #[test]
    fn level3_reports_full_resolution() {
        // 三档判"不同"：level_used 记 3（结论确实来自第三档）。
        let h = FakeHash::new().with_compare(FileCompare::Differ);
        let v = judge(opts(JudgeLevel::Md5), file(10, 1000), file(10, 1000), &h);
        assert_eq!(v.status, RowStatus::SpecialDiff);
        assert_eq!(v.level_used, 3);
    }

    /// 三档走的是**逐字节比对**，不是"两侧各算一遍 MD5"。
    ///
    /// MD5 单核 ~570MB/s（CPU 打满），比字节只是读 + memcmp，而且读到第一个
    /// 不同的字节就能下结论——三档要的是"一不一样"，不是"指纹是多少"。
    /// 校验缓存：**两侧大小与时间都没变，第二次不再读盘**。
    ///
    /// 这是"刷新痛苦"的正解——三档读一遍 80GB 要五分钟，第二次按 F5 应当只走目录。
    /// 判据盯两件事：命中后 `compare_pair` 一次都不该调；元数据一变必须 miss。
    #[test]
    fn verify_cache_skips_the_second_read() {
        use crate::compare::VerifyCache;

        let cache = VerifyCache::new();
        let h = FakeHash::new().with_compare(FileCompare::Same);

        let v1 = judge_cached(
            opts(JudgeLevel::Md5),
            file(10, 1000),
            file(10, 1000),
            &h,
            &cache,
        );
        assert_eq!(v1.status, RowStatus::Same(Resolution::Full));
        assert_eq!(h.cmp_calls.get(), 1, "第一次要真读");

        let v2 = judge_cached(
            opts(JudgeLevel::Md5),
            file(10, 1000),
            file(10, 1000),
            &h,
            &cache,
        );
        assert_eq!(v2.status, v1.status, "命中后结论必须一样");
        assert_eq!(h.cmp_calls.get(), 1, "命中缓存不该再读盘");

        // 时间动了一下（仍在容差内，所以还会走到三档）→ 键变了 → 必须 miss。
        let _ = judge_cached(
            opts(JudgeLevel::Md5),
            file(10, 1001),
            file(10, 1000),
            &h,
            &cache,
        );
        assert_eq!(h.cmp_calls.get(), 2, "时间变了要重新比");
    }

    /// **二档也走缓存**：CRC 同样要读文件（大文件每对读 6MB），刷新时不该重读。
    ///
    /// 这是"刷新痛苦"在二档上的同一个解法。判据盯的是 `crc32` 的调用次数：
    /// 第二次必须一次都不调。
    #[test]
    fn level2_verifies_through_the_cache() {
        use crate::compare::VerifyCache;

        let cache = VerifyCache::new();
        let h = FakeHash::new()
            .with_crc("L/a.txt", HashOutcome::full(0xAAAA))
            .with_crc("R/a.txt", HashOutcome::full(0xAAAA));

        let v1 = judge_cached(
            opts(JudgeLevel::Crc32),
            file(10, 1000),
            file(10, 1000),
            &h,
            &cache,
        );
        assert_eq!(v1.status, RowStatus::Same(Resolution::Full));
        assert_eq!(v1.level_used, 2);
        assert_eq!(h.crc_calls.get(), 2, "第一次两侧各算一次 CRC");

        let v2 = judge_cached(
            opts(JudgeLevel::Crc32),
            file(10, 1000),
            file(10, 1000),
            &h,
            &cache,
        );
        assert_eq!(v2, v1, "命中后结论必须一样");
        assert_eq!(h.crc_calls.get(), 2, "命中缓存不该再读文件");
    }

    /// **二档的"采样相同"不能顶替三档**：换档位之后必须真读到底。
    ///
    /// 二档对 200MB 的文件只读头/中/尾三段，那三段一样不代表文件一样。
    /// 缓存里存了档位（`level_used`），就是为这条——不存的话切到三档会"秒完成"，
    /// 而结论其实只验了 3MB。
    #[test]
    fn sampled_same_from_level2_does_not_skip_the_level3_read() {
        use crate::compare::VerifyCache;

        let cache = VerifyCache::new();
        let h = FakeHash::new()
            .with_crc("L/a.txt", HashOutcome::sampled(0xAAAA))
            .with_crc("R/a.txt", HashOutcome::sampled(0xAAAA))
            .with_compare(FileCompare::Same);

        let v2 = judge_cached(
            opts(JudgeLevel::Crc32),
            file(10, 1000),
            file(10, 1000),
            &h,
            &cache,
        );
        assert_eq!(v2.status, RowStatus::Same(Resolution::Sampled));

        let v3 = judge_cached(
            opts(JudgeLevel::Md5),
            file(10, 1000),
            file(10, 1000),
            &h,
            &cache,
        );
        assert_eq!(h.cmp_calls.get(), 1, "三档必须真比一遍");
        assert_eq!(v3.status, RowStatus::Same(Resolution::Full));
        assert_eq!(v3.level_used, 3);
    }

    /// 反方向随便用：二档判出的"不同"到三档照样成立（CRC 不等 ⇒ 内容不等）。
    #[test]
    fn differ_from_level2_is_reused_at_level3() {
        use crate::compare::VerifyCache;

        let cache = VerifyCache::new();
        let h = FakeHash::new()
            .with_crc("L/a.txt", HashOutcome::full(0xAAAA))
            .with_crc("R/a.txt", HashOutcome::full(0xBBBB))
            .with_compare(FileCompare::Same);

        let v2 = judge_cached(
            opts(JudgeLevel::Crc32),
            file(10, 1000),
            file(10, 1000),
            &h,
            &cache,
        );
        assert_eq!(v2.status, RowStatus::SpecialDiff);

        let v3 = judge_cached(
            opts(JudgeLevel::Md5),
            file(10, 1000),
            file(10, 1000),
            &h,
            &cache,
        );
        assert_eq!(v3.status, RowStatus::SpecialDiff, "不同是单调的");
        assert_eq!(h.cmp_calls.get(), 0, "缓存已经给出结论，不必再读");
        assert_eq!(h.crc_calls.get(), 2, "也不该再算一遍 CRC");
    }

    #[test]
    fn level3_compares_bytes_instead_of_hashing() {
        let h = FakeHash::new().with_compare(FileCompare::Same);
        let v = judge(opts(JudgeLevel::Md5), file(10, 1000), file(10, 1000), &h);
        assert_eq!(v.status, RowStatus::Same(Resolution::Full));
        assert_eq!(v.level_used, 3);
        assert_eq!(h.cmp_calls.get(), 1, "该走逐字节比对");
        assert_eq!(h.md5_calls.get(), 0, "三档不该再算 MD5");

        let h = FakeHash::new().with_compare(FileCompare::Differ);
        let v = judge(opts(JudgeLevel::Md5), file(10, 1000), file(10, 1000), &h);
        assert_eq!(v.status, RowStatus::SpecialDiff);
    }

    /// 三档**不再先算一遍 CRC**：两份文件各读一遍全文就够了。
    ///
    /// 先 CRC 再 MD5 = 同一批字节读两遍。39GB 的目录对就是 156GB 读盘，
    /// 而"卡死、磁盘一直响"正是这么来的（2026-11-05 实报）。
    /// MD5 相等必然 CRC 相等，跳过它不改变任何结论。
    #[test]
    fn level3_skips_the_redundant_crc_pass() {
        // 小文件（< 采样阈值）三档不先算 CRC，也不算 MD5，直接逐字节比对。
        let h = FakeHash::new().with_compare(FileCompare::Same);
        let v = judge(opts(JudgeLevel::Md5), file(10, 1000), file(10, 1000), &h);
        assert_eq!(v.status, RowStatus::Same(Resolution::Full));
        assert_eq!(h.crc_calls.get(), 0, "三档不该再读一遍 CRC");
        assert_eq!(h.md5_calls.get(), 0, "三档不算 MD5");
        assert_eq!(h.cmp_calls.get(), 1, "三档走逐字节比对");
    }

    /// 逐行判时，回调说"停"就立刻停，别把这一层剩下的行判完。
    #[test]
    fn judge_rows_with_stops_when_the_callback_says_so() {
        let left = vec![
            entry("a.txt", file(10, 1000)),
            entry("b.txt", file(10, 1000)),
            entry("c.txt", file(10, 1000)),
        ];
        let right = left.clone();
        let (rows, _) = pair_rows(&left, &right);
        let lp = vec!["L/a.txt".to_string(), "L/b.txt".to_string(), "L/c.txt".to_string()];
        let rp = vec!["R/a.txt".to_string(), "R/b.txt".to_string(), "R/c.txt".to_string()];
        let input = JudgeInput {
            options: opts(JudgeLevel::Fast),
            cache: None,
            left: &left,
            right: &right,
            left_paths: &lp,
            right_paths: &rp,
            rows: &rows,
        };
        let seen = std::cell::Cell::new(0);
        let out = judge_rows_with(&input, &FakeHash::new(), |_| {
            seen.set(seen.get() + 1);
            false
        });
        assert!(out.is_empty(), "回调说停 → 整层的判定作废");
        assert_eq!(seen.get(), 1, "只判了一行就该停");
    }

    #[test]
    fn level3_upgrades_sampled_same_to_full_same() {
        // 三档存在的意义：把二档"采样相同"的不确定性消掉。
        let h = FakeHash::new().with_compare(FileCompare::Same);
        let v = judge(opts(JudgeLevel::Md5), file(10, 1000), file(10, 1000), &h);
        assert_eq!(v.status, RowStatus::Same(Resolution::Full));
        assert_eq!(v.level_used, 3);
    }

    #[test]
    fn unreadable_hash_falls_back_instead_of_claiming_verdict() {
        // 哈希读不了：不判差异，也不假装验过——退回上一档的结论。
        let h = FakeHash::new(); // 查不到任何路径 → unreadable
        let v = judge(opts(JudgeLevel::Crc32), file(10, 1000), file(10, 1000), &h);
        assert_eq!(v.status, RowStatus::Same(Resolution::Meta));
        assert_eq!(v.level_used, 1);

        // 二档采样成功、三档比对读不了 → 停在"采样相同"，不是"全量相同"。
        let h = FakeHash::new()
            .with_crc("L/a.txt", HashOutcome::sampled(0xAAAA))
            .with_crc("R/a.txt", HashOutcome::sampled(0xAAAA))
            .with_compare(FileCompare::Unreadable);
        let v = judge(opts(JudgeLevel::Md5), file(10, 1000), file(10, 1000), &h);
        assert_eq!(v.status, RowStatus::Same(Resolution::Sampled));
        assert_eq!(v.level_used, 2);
    }

    /// 单侧行（独有项）**一个字节都不读**——哪怕开的是最强档。
    ///
    /// 独有项的含义是"另一侧没有这个文件"，没有任何内容可比；去读它只会白花时间
    /// （而且大目录里独有项可能占一半）。这条在改目录枚举/缓存时最容易被踩坏：
    /// 有人把"取内容"提到配对之前，或者给所有行都走一遍抽样。
    #[test]
    fn single_sided_rows_keep_their_side_and_read_nothing() {
        for level in [JudgeLevel::Fast, JudgeLevel::Crc32, JudgeLevel::Md5] {
            let left = vec![entry("only.txt", file(10, 1000))];
            let right: Vec<RawEntry> = Vec::new();
            let lp = vec!["L/only.txt".to_string()];
            let rp: Vec<String> = Vec::new();
            let (rows, _) = pair_rows(&left, &right);
            let input = JudgeInput {
                options: opts(level),
                cache: None,
                left: &left,
                right: &right,
                left_paths: &lp,
                right_paths: &rp,
                rows: &rows,
            };
            let h = FakeHash::new();
            let out = judge_rows(&input, &h);
            assert_eq!(out[0].status, RowStatus::LeftOnly, "档位 {level:?}");
            assert_eq!(out[0].level_used, 1, "独有项的结论只到一档");
            assert_eq!(h.crc_calls.get(), 0, "CRC32 不该被调用（{level:?}）");
            assert_eq!(h.md5_calls.get(), 0, "MD5 不该被调用（{level:?}）");
            assert_eq!(h.cmp_calls.get(), 0, "逐字节比对不该被调用（{level:?}）");
        }
    }

    #[test]
    fn status_keys_are_unique_and_snake_case() {
        let all = [
            RowStatus::Same(Resolution::Meta),
            RowStatus::Same(Resolution::Sampled),
            RowStatus::Same(Resolution::Full),
            RowStatus::LeftNewer,
            RowStatus::RightNewer,
            RowStatus::LeftOnly,
            RowStatus::RightOnly,
            RowStatus::SpecialDiff,
        ];
        for s in all {
            assert!(s.key().chars().all(|c| c.is_ascii_lowercase() || c == '_'));
        }
        // 四种"差异"状态必须互不相同；三种"相同"共用同一个 key（靠分辨率区分）。
        let diffs: Vec<&str> = all.iter().filter(|s| s.is_difference()).map(|s| s.key()).collect();
        let uniq: std::collections::BTreeSet<&str> = diffs.iter().copied().collect();
        assert_eq!(uniq.len(), diffs.len());
    }

    #[test]
    fn level_parsing_falls_back_to_fast() {
        assert_eq!(JudgeLevel::from_u8(1), JudgeLevel::Fast);
        assert_eq!(JudgeLevel::from_u8(2), JudgeLevel::Crc32);
        assert_eq!(JudgeLevel::from_u8(3), JudgeLevel::Md5);
        assert_eq!(JudgeLevel::from_u8(0), JudgeLevel::Fast);
        assert_eq!(JudgeLevel::from_u8(9), JudgeLevel::Fast);
    }


    // ------------------------------------------------ T-04 / T-05 档位插件与采样声明

    struct SpyLevel {
        spec: LevelSpec,
        inner: Box<dyn ScanLevel>,
        log: std::sync::Arc<std::sync::Mutex<Vec<&'static str>>>,
    }

    impl ScanLevel for SpyLevel {
        fn spec(&self) -> LevelSpec {
            self.spec
        }
        fn judge(
            &self,
            row: &PairInput<'_>,
            io: &dyn ContentHash,
            cache: Option<&crate::compare::VerifyCache>,
        ) -> Verdict {
            self.log.lock().unwrap().push(self.spec.key);
            self.inner.judge(row, io, cache)
        }
        fn refine(
            &self,
            row: &PairInput<'_>,
            prior: Verdict,
            io: &dyn ContentHash,
            cache: Option<&crate::compare::VerifyCache>,
        ) -> Verdict {
            self.log.lock().unwrap().push(self.spec.key);
            self.inner.refine(row, prior, io, cache)
        }
    }

    type SpyLog = std::sync::Arc<std::sync::Mutex<Vec<&'static str>>>;

    fn spy_registry() -> (LevelRegistry, SpyLog) {
        let log: SpyLog = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let reg = LevelRegistry::from_plugins(vec![
            Box::new(SpyLevel {
                spec: FastLevel.spec(),
                inner: Box::new(FastLevel),
                log: log.clone(),
            }),
            Box::new(SpyLevel {
                spec: Crc32Level.spec(),
                inner: Box::new(Crc32Level),
                log: log.clone(),
            }),
            Box::new(SpyLevel {
                spec: Md5Level.spec(),
                inner: Box::new(Md5Level),
                log: log.clone(),
            }),
        ]);
        (reg, log)
    }

    fn opts_with(level: JudgeLevel, crc_sample_mb: u32) -> JudgeOptions {
        JudgeOptions {
            level,
            crc_sample_mb,
            ..JudgeOptions::default()
        }
    }

    fn judge_with(
        reg: &LevelRegistry,
        o: JudgeOptions,
        l: EntryMeta,
        r: EntryMeta,
        h: &dyn ContentHash,
    ) -> Verdict {
        judge_pair_with(reg, o, &l, &r, Some("L/a.txt"), Some("R/a.txt"), h, None)
    }

    #[test]
    fn registry_has_exactly_three_builtin_levels_and_falls_back_to_lowest() {
        let reg = level_registry();
        let keys: Vec<&str> = reg.levels().iter().map(|s| s.key).collect();
        assert_eq!(keys, vec!["fast", "crc32", "md5"], "只内置 3 档");
        // 不加载外部插件：构造入口是编译期固定的 builtin，注册表条目与内置清单一致。
        assert_eq!(reg.levels().len(), 3);
        for spec in reg.levels() {
            assert_eq!(reg.by_key(spec.key).unwrap().spec().num, spec.num);
            assert_eq!(reg.by_num(spec.num).spec().key, spec.key);
            assert_eq!(
                format!("{}", spec.label_key),
                format!("cmp.rule.level.{}", spec.num)
            );
        }
        assert_eq!(reg.by_num(0).spec().key, "fast", "越界退最低档");
        assert_eq!(reg.by_num(99).spec().key, "fast", "越界退最低档");
        assert!(reg.by_key("unknown").is_none());
    }

    #[test]
    fn level_specs_declare_sampling_and_upgrade_consistently() {
        let reg = level_registry();
        let by_key = |k: &str| reg.by_key(k).unwrap().spec();
        assert!(!by_key("fast").needs_content);
        assert_eq!(by_key("fast").sampling, SamplingRule::NoSample);
        assert!(by_key("fast").upgrade_from.is_empty());

        let expected_sampling = SamplingRule::HeadMidTail {
            chunk_bytes: 1024 * 1024,
            threshold_from_rules: true,
        };
        assert!(by_key("crc32").needs_content);
        assert_eq!(by_key("crc32").sampling, expected_sampling);
        assert!(by_key("md5").needs_content);
        assert_eq!(by_key("md5").sampling, expected_sampling);

        assert_eq!(by_key("crc32").upgrade_from, &["fast"]);
        assert_eq!(by_key("md5").upgrade_from, &["fast"], "md5 直接自 fast 升级，不经 crc32 插件");
        assert!(reg.accepts_prior("crc32", "fast"));
        assert!(reg.accepts_prior("md5", "fast"));
        assert!(!reg.accepts_prior("md5", "crc32"));
        assert!(!reg.accepts_prior("fast", "fast"));
        assert_eq!(reg.upgrade_chain("fast"), vec!["fast"]);
        assert_eq!(reg.upgrade_chain("crc32"), vec!["fast", "crc32"]);
        assert_eq!(reg.upgrade_chain("md5"), vec!["fast", "md5"]);
        assert_eq!(SamplingRule::NoSample.key(), "none");
        assert_eq!(expected_sampling.key(), "head_mid_tail");
    }

    #[test]
    fn spy_reports_exact_plugin_set_per_level() {
        let (reg, log) = spy_registry();

        // 一档：只调 {fast}，内容接口 0 次。
        let h = FakeHash::new();
        let v = judge_with(&reg, opts(JudgeLevel::Fast), file(4, 1000), file(4, 1000), &h);
        assert_eq!(v.status, RowStatus::Same(Resolution::Meta));
        assert_eq!(*log.lock().unwrap(), vec!["fast"]);
        assert_eq!(h.crc_calls.get(), 0);
        assert_eq!(h.md5_calls.get(), 0);
        assert_eq!(h.cmp_calls.get(), 0);

        // 二档：只调 {fast, crc32}。
        log.lock().unwrap().clear();
        let h = FakeHash::new()
            .with_crc("L/a.txt", HashOutcome::full(7))
            .with_crc("R/a.txt", HashOutcome::full(7));
        let v = judge_with(&reg, opts(JudgeLevel::Crc32), file(4, 1000), file(4, 1000), &h);
        assert_eq!(v.status, RowStatus::Same(Resolution::Full));
        assert_eq!(v.level_used, 2);
        assert_eq!(*log.lock().unwrap(), vec!["fast", "crc32"]);
        assert_eq!(h.crc_calls.get(), 2);
        assert_eq!(h.cmp_calls.get(), 0);
        assert_eq!(h.md5_calls.get(), 0);

        // 三档：只调 {fast, md5}；不调 crc32 插件；采样只用于否定，相同仍是 Full。
        log.lock().unwrap().clear();
        let big = 2 * 1024 * 1024;
        let h = FakeHash::new()
            .with_crc("L/a.txt", HashOutcome::sampled(9))
            .with_crc("R/a.txt", HashOutcome::sampled(9))
            .with_compare(FileCompare::Same);
        let v = judge_with(
            &reg,
            opts_with(JudgeLevel::Md5, 1),
            file(big, 1000),
            file(big, 1000),
            &h,
        );
        assert_eq!(v.status, RowStatus::Same(Resolution::Full), "md5 相同必须全文比过");
        assert_eq!(v.level_used, 3);
        assert_eq!(*log.lock().unwrap(), vec!["fast", "md5"], "crc32 插件不该被调");
        assert_eq!(h.crc_calls.get(), 2, "md5 内部直接用 ContentHash::crc32 做否定采样");
        assert_eq!(h.cmp_calls.get(), 1, "采样相同仍要走逐字节比对");
        assert_eq!(h.md5_calls.get(), 0, "md5 三档不走 MD5 哈希");
    }

    #[test]
    fn spy_stops_before_deeper_plugin_when_earlier_verdict_differs() {
        let (reg, log) = spy_registry();
        let h = FakeHash::new();
        let v = judge_with(&reg, opts(JudgeLevel::Md5), file(4, 9000), file(4, 1000), &h);
        assert_eq!(v.status, RowStatus::LeftNewer);
        assert_eq!(*log.lock().unwrap(), vec!["fast"], "一档已判差异，后续插件不调");
        assert_eq!(h.crc_calls.get(), 0);
        assert_eq!(h.cmp_calls.get(), 0);
    }

    /// 链式假插件：按自己声明的 `upgrade_from` 串链，验证不跳级且前档差异立即停。
    struct FakeChainLevel {
        key: &'static str,
        num: u8,
        from: &'static [&'static str],
        differ: bool,
        log: SpyLog,
    }

    impl ScanLevel for FakeChainLevel {
        fn spec(&self) -> LevelSpec {
            LevelSpec {
                key: self.key,
                num: self.num,
                label_key: "fake.level",
                needs_content: self.num > 1,
                upgrade_from: self.from,
                sampling: SamplingRule::NoSample,
            }
        }
        fn judge(
            &self,
            _row: &PairInput<'_>,
            _io: &dyn ContentHash,
            _cache: Option<&crate::compare::VerifyCache>,
        ) -> Verdict {
            self.log.lock().unwrap().push(self.key);
            Verdict {
                status: if self.differ {
                    RowStatus::SpecialDiff
                } else {
                    RowStatus::Same(Resolution::Meta)
                },
                level_used: self.num,
            }
        }
        fn refine(
            &self,
            _row: &PairInput<'_>,
            prior: Verdict,
            _io: &dyn ContentHash,
            _cache: Option<&crate::compare::VerifyCache>,
        ) -> Verdict {
            self.log.lock().unwrap().push(self.key);
            Verdict {
                status: if self.differ {
                    RowStatus::SpecialDiff
                } else {
                    prior.status
                },
                level_used: self.num,
            }
        }
    }

    fn fake_chain(b_differ: bool) -> (LevelRegistry, SpyLog) {
        let log: SpyLog = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let reg = LevelRegistry::from_plugins(vec![
            Box::new(FakeChainLevel {
                key: "a",
                num: 1,
                from: &[],
                differ: false,
                log: log.clone(),
            }),
            Box::new(FakeChainLevel {
                key: "b",
                num: 2,
                from: &["a"],
                differ: b_differ,
                log: log.clone(),
            }),
            Box::new(FakeChainLevel {
                key: "c",
                num: 3,
                from: &["b"],
                differ: false,
                log: log.clone(),
            }),
        ]);
        (reg, log)
    }

    #[test]
    fn fake_chain_upgrade_follows_declaration_without_skipping() {
        let (reg, log) = fake_chain(false);
        assert_eq!(reg.upgrade_chain("c"), vec!["a", "b", "c"]);
        let h = FakeHash::new();
        let v = judge_with(
            &reg,
            JudgeOptions { level: JudgeLevel::Md5, ..JudgeOptions::default() },
            file(4, 1000),
            file(4, 1000),
            &h,
        );
        assert_eq!(*log.lock().unwrap(), vec!["a", "b", "c"], "按声明逐档升级，不跳级");
        assert_eq!(v.level_used, 3);
        assert_eq!(h.crc_calls.get(), 0, "假插件不碰内容");

        // 中档判出不同 → 后档不再调。
        let (reg2, log2) = fake_chain(true);
        let v2 = judge_with(
            &reg2,
            JudgeOptions { level: JudgeLevel::Md5, ..JudgeOptions::default() },
            file(4, 1000),
            file(4, 1000),
            &h,
        );
        assert_eq!(*log2.lock().unwrap(), vec!["a", "b"]);
        assert_eq!(v2.status, RowStatus::SpecialDiff);
        assert_eq!(v2.level_used, 2);
    }

    #[test]
    fn md5_sampling_only_denies_and_same_is_always_full() {
        let reg = level_registry();
        let big = 2 * 1024 * 1024;
        let o = opts_with(JudgeLevel::Md5, 1);

        // 采样不同 → 立即否定，不再逐字节读。
        let h = FakeHash::new()
            .with_crc("L/a.txt", HashOutcome::sampled(1))
            .with_crc("R/a.txt", HashOutcome::sampled(2))
            .with_compare(FileCompare::Same);
        let v = judge_with(reg, o, file(big, 1000), file(big, 1000), &h);
        assert_eq!(v.status, RowStatus::SpecialDiff);
        assert_eq!(v.level_used, 2);
        assert_eq!(h.cmp_calls.get(), 0, "采样已否定，不必全文比");
        assert_eq!(h.crc_calls.get(), 2);

        // 采样相同 → 必须全文比，结论 Full。
        let h = FakeHash::new()
            .with_crc("L/a.txt", HashOutcome::sampled(5))
            .with_crc("R/a.txt", HashOutcome::sampled(5))
            .with_compare(FileCompare::Same);
        let v = judge_with(reg, o, file(big, 1000), file(big, 1000), &h);
        assert_eq!(v.status, RowStatus::Same(Resolution::Full));
        assert_eq!(v.level_used, 3);
        assert_eq!(h.cmp_calls.get(), 1);
    }

    #[test]
    fn crc32_threshold_extremes_keep_resolution_honest() {
        let reg = level_registry();
        let big = 2 * 1024 * 1024;

        // 阈值为 0（关闭采样）→ 走全量，相同标 Full。
        let h = FakeHash::new()
            .with_crc("L/a.txt", HashOutcome::full(11))
            .with_crc("R/a.txt", HashOutcome::full(11));
        let v = judge_with(reg, opts_with(JudgeLevel::Crc32, 0), file(big, 1000), file(big, 1000), &h);
        assert_eq!(v.status, RowStatus::Same(Resolution::Full));
        assert_eq!(v.level_used, 2);

        // 阈值极小 / 文件达到阈值 → 采样结论必须标 Sampled，不能冒充 Full。
        let h = FakeHash::new()
            .with_crc("L/a.txt", HashOutcome::sampled(3))
            .with_crc("R/a.txt", HashOutcome::sampled(3));
        let v = judge_with(reg, opts_with(JudgeLevel::Crc32, 1), file(big, 1000), file(big, 1000), &h);
        assert_eq!(v.status, RowStatus::Same(Resolution::Sampled));
        assert_eq!(v.level_used, 2);

        // 阈值极大 → 不会采样出 Sampled；这里假源给全量，结论 Full（真阈值边界见 pc-platform file_hash）。
        let h = FakeHash::new()
            .with_crc("L/a.txt", HashOutcome::full(4))
            .with_crc("R/a.txt", HashOutcome::full(4));
        let v = judge_with(
            reg,
            opts_with(JudgeLevel::Crc32, u32::MAX),
            file(big, 1000),
            file(big, 1000),
            &h,
        );
        assert_eq!(v.status, RowStatus::Same(Resolution::Full));
    }
}
