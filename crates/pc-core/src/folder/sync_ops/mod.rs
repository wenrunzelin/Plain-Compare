//! 同步类驱动：把一侧的条目**按镜像 rel** 复制到另一侧（02-§8.2 的 `sync_ops`）。
//!
//! 与对齐类（`align_ops`，剪切/复制/粘贴）**互相零引用**（铁律 1）：两类的判据
//! 完全不同——同步类要四种覆盖门槛 + 备份 + 回滚；对齐类只补缺、同名记 Blocked。
//! 共用的只有 [`crate::fileops`] 那层不含判据的地基。
//!
//! # 六步（03-§4.1，与 [`safe_copy_file`] 的注释逐条对应）
//!
//! 备份 → 建目录 → 分块复制（可取消/进度）→ 同步时间戳 → 删备份；
//! 任一步失败或取消 → 清半成品、备份改名回原位。
//!
//! # 为什么预演与执行各有一份递归
//!
//! 不是重复代码，是**两个消费者**：预演只读、只记账；执行写盘、要回滚。
//! 它们共享的是 [`decide_entry`] 这一条判据——"预览说覆盖 1 个、日志说覆盖 3 个"
//! 比不预览更糟，所以判据只能有一份（03-§4.5 第 5 条）。
//!
//! 但**清单只生成一次**：`execute_copy_items` 内部先调 [`plan_copy_items`]，
//! 再照 `report.entries` 写。执行阶段不再枚举源目录——源在复制过程中被别的程序
//! 改动也不会把新内容带进来（03-§4.6.3）。

use crate::cancel::CancelToken;
use crate::fileops::{note_missing_ancestors, CreatedDir, CreatedFile};
use crate::fileops::{dir_prefix_of, join_rel, parent_rel};
use crate::fileops::OpFs;

/// 覆盖门槛（01-§6.4）。后两者判定完全相同，差别只在措辞，**绝不允许成为默认值**。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConflictMode {
    /// 只补缺：目标已存在就跳过，不覆盖。
    FillMissing,
    /// 新替旧（保护性默认）：只覆盖来源较新的。
    #[default]
    NewerWins,
    /// 强制覆盖：目标存在就覆盖，不管时间。必须由用户显式选择。
    ForceOverwrite,
    /// 强制旧覆盖新：与强制覆盖同一判定，措辞不同。
    ForceOlderWins,
}

impl ConflictMode {
    /// 稳定短名（日志 / 判据 / 会话配置读它，不读中文）。
    pub const fn key(self) -> &'static str {
        match self {
            Self::FillMissing => "fill",
            Self::NewerWins => "newer",
            Self::ForceOverwrite => "force",
            Self::ForceOlderWins => "forceold",
        }
    }

    /// 名字 → 模式。认不出就用 `default`（**不 panic**：配置里写错一个词不该打不开页面）。
    pub fn from_key(key: &str, default: Self) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "fill" => Self::FillMissing,
            "newer" => Self::NewerWins,
            "force" => Self::ForceOverwrite,
            "forceold" => Self::ForceOlderWins,
            _ => default,
        }
    }

    /// 给用户看的措辞（确认框"覆盖方式"那一行）。
    ///
    /// **带上解释，不只给名字**（旧栈 `CopyModeWord` 同口径）：用户在这一屏要回答的是
    /// "会不会动到我不想动的文件"，光说"强制覆盖"回答不了这个问题——
    /// 必须说清"无论新旧，用选定侧覆盖另一侧"。
    pub const fn word_key(self) -> &'static str {
        match self {
            Self::FillMissing => crate::lang::keys::MODE_FILL_MISSING,
            Self::NewerWins => crate::lang::keys::MODE_NEWER_WINS,
            Self::ForceOverwrite => crate::lang::keys::MODE_FORCE_OVERWRITE,
            Self::ForceOlderWins => crate::lang::keys::MODE_FORCE_OLDER_WINS,
        }
    }

    /// 是不是"用户显式选的强力模式"。界面据此加一句警告，不要让它看起来像默认。
    pub const fn is_force(self) -> bool {
        matches!(self, Self::ForceOverwrite | Self::ForceOlderWins)
    }
}

// `CopyOutcome` 与 `safe_copy_file` **已下沉到地基**（`fileops::copy`）：
// 它们不含业务判据（"决定了要写之后怎么保证原目标不丢"），而对齐类粘贴
// 也要用同一套机制。留在这里会让两个驱动互相引用——旧栈正是被这条逼出
// 两份逐字相同的 `SafeCopyFile`。这里只 re-export，本模块的调用点一个字不用改。
pub use crate::fileops::{safe_copy_file, CopyOutcome};
// 同理：这两样是**两类操作共用的词汇**（"要搬的一项""一条失败怎么分类"），
// 不含判据，所以住在地基。同步类照旧用这两个名字。
pub use crate::fileops::{CopyProgress, Failure, FailureKind, RowRef};

/// 计数。字段与旧栈 `TOpReport.Counts` 对齐，界面按它出摘要。
///
/// `blocked` 是**对齐类**才用的计数，同步类恒为 0——但类型共用，
/// 所以必须显式置零（旧栈踩过：不清零，界面读到的是栈上的垃圾数）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CopyCounts {
    pub new: usize,
    pub overwritten: usize,
    pub skipped: usize,
    pub conflicts: usize,
    pub failed: usize,
    pub missing: usize,
    pub dirs: usize,
    pub blocked: usize,
}

impl CopyCounts {
    /// 真要写盘的条目数（新建 + 覆盖）。进度条的分母用它。
    pub const fn writes(&self) -> usize {
        self.new + self.overwritten
    }

    /// 一个字节都不用写：界面走「无需复制」，不进确认流程。
    pub const fn nothing_to_do(&self) -> bool {
        self.writes() == 0 && self.dirs == 0
    }
}

/// 磁盘预检（需求 6.1.6）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiskFacts {
    pub free: u64,
    pub total: u64,
    /// 写完之后剩多少（按选定的口径：峰值或净增）。
    pub after: u64,
    /// 连净增都不够 → 直接拒绝。
    pub short: bool,
    /// 够写但低于安全余量 → 提示碎片风险，不拦。
    pub low: bool,
    /// 峰值不够、先删旧才够 → 要用户勾选（放弃回滚保护），默认不放行。
    pub needs_prerelease: bool,
}

/// 预演给一条目定的动作。执行只认这个，不再重判"该不该写"。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanAction {
    Write,
    Skipped,
    TypeConflict,
    Missing,
}

impl PlanAction {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Write => "write",
            Self::Skipped => "skipped",
            Self::TypeConflict => "type_conflict",
            Self::Missing => "missing",
        }
    }
}

/// 清单里的一条。**执行阶段照它写，不再枚举源目录。**
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanEntry {
    /// 属于第几个顶层条目（`items` 的下标）——执行时按它分段。
    pub top: usize,
    pub src_rel: String,
    /// 目标 rel。同步类是**镜像**：与 `src_rel` 相同。
    /// 留这个字段是因为执行要按它拼路径，将来若改口径也不用动调用方。
    pub dst_rel: String,
    pub is_dir: bool,
    pub action: PlanAction,
    pub size: u64,
    /// 这一条是**覆盖已有目标**（预演时目标已存在且门槛允许覆盖）。
    ///
    /// 撤销按它分流：`Write && !overwrites` 是新增（完成后可撤销），
    /// `Write && overwrites` 是覆盖（整批不可撤销，确认框要分栏提示）。
    pub overwrites: bool,
}

/// 一次预演 / 执行的完整报账。
#[derive(Debug, Clone, Default)]
pub struct CopyReport {
    /// 整体是否成功。「全部跳过」与「用户取消」都不算失败。
    pub ok: bool,
    pub counts: CopyCounts,
    /// 真正要写的字节数（新建 + 覆盖的源大小之和）。
    pub bytes: u64,
    /// 被覆盖的旧文件大小之和（算"净增"用）。
    pub bytes_overwrite_old: u64,
    /// 客观发生过的备份次数（与成败无关）。
    pub backups: usize,
    /// 回滚失败条数。**> 0 是界面必须单独弹高危窗的触发条件。**
    pub rollback_failed: usize,
    pub cancelled: bool,
    /// 用户选了"先删旧腾地方"而被提前删掉的旧文件数。这些项**没有回滚保护**。
    pub prereleased: usize,
    /// 清单（预演产出，执行照抄）。
    pub entries: Vec<PlanEntry>,
    /// 成功后留给撤销的事实：本次**新建**的文件（写入成功且目标此前不存在）。
    pub created_files: Vec<CreatedFile>,
    /// 本次**新建**的目录（目标侧原来不存在；含顺手建出来的容器祖先）。
    pub created_dirs: Vec<CreatedDir>,
    /// 本次**覆盖掉**的旧文件（目标 rel，执行期逐条记）。非空 = 整批不可撤销。
    pub overwrote_files: Vec<String>,
    /// 真要写的 rel（确认框"将复制"清单，**全量**，不截断）。
    pub planned: Vec<String>,
    pub failures: Vec<Failure>,
    /// 受影响的目录对 `(左父 rel, 右父 rel)`——刷新时按它做局部刷新。
    pub dirty_pairs: Vec<(String, String)>,
    pub disk: DiskFacts,
    /// 只在中止时有一句结论（**键 + 参数**，句子在语言包里）。
    /// 取消不算失败：那条路走 `cancelled`，不再是"比一句 '已取消'"。
    pub last_error: Option<crate::Msg>,
}

impl CopyReport {
    fn empty_ok() -> Self {
        Self {
            ok: true,
            ..Default::default()
        }
    }

    fn fail(message: crate::Msg) -> Self {
        Self {
            ok: false,
            last_error: Some(message),
            ..Default::default()
        }
    }

    /// 有回滚失败 → 界面必须单独一档提示（03-§4.5 第 2 条）。
    pub fn has_rollback_failure(&self) -> bool {
        self.rollback_failed > 0
    }

    /// 当前磁盘上是什么状态——失败提示必须能回答这个。
    pub fn worst(&self) -> Option<&Failure> {
        self.failures
            .iter()
            .find(|f| f.kind == FailureKind::RollbackFailed)
            .or_else(|| self.failures.first())
    }
}

/// 单条门槛判定：给定源 / 目标与模式，算出"该怎么办"。
///
/// **预演与执行都调它**——一份判据两处消费，这是"预览跟结果对得上"的保证。
pub fn decide_entry(
    fs: &dyn OpFs,
    src: &str,
    dst: &str,
    mode: ConflictMode,
) -> (CopyOutcome, u64) {
    let src_attr = fs.attr(src);
    if !src_attr.is_file() {
        return (CopyOutcome::SourceMissing, 0);
    }
    let dst_attr = fs.attr(dst);

    // 类型冲突（源文件 vs 目标目录）不猜：单列，交用户定（FR-C-10）。
    if dst_attr.exists && dst_attr.is_dir {
        return (CopyOutcome::TypeConflict, src_attr.size);
    }

    if !should_overwrite_exist(mode, dst_attr.exists, src_attr.mtime, dst_attr.mtime) {
        (CopyOutcome::Skipped, src_attr.size)
    } else if dst_attr.exists {
        (CopyOutcome::Overwritten, src_attr.size)
    } else {
        (CopyOutcome::Ok, src_attr.size)
    }
}

/// 覆盖门槛的纯判定（可单独测，不碰磁盘）。目标不存在时四种模式都该补缺。
pub fn should_overwrite_exist(
    mode: ConflictMode,
    dst_exists: bool,
    src_mtime: i64,
    dst_mtime: i64,
) -> bool {
    if !dst_exists {
        return true;
    }
    match mode {
        ConflictMode::FillMissing => false,
        ConflictMode::NewerWins => src_mtime > dst_mtime,
        ConflictMode::ForceOverwrite | ConflictMode::ForceOlderWins => true,
    }
}

/// 去掉冗余子项：父目录已整棵包含的子项不再单独搬。
///
/// 输入必须**按 rel 排序**（本函数自己排）。父子同时被选中时，子项是冗余的——
/// 不判的话同一批文件会被写两遍，计数虚高、备份也会打两次。
pub fn dedupe_items(items: &[RowRef]) -> Vec<RowRef> {
    let mut sorted: Vec<RowRef> = items.iter().filter(|i| !i.rel.is_empty()).cloned().collect();
    sorted.sort_by(|a, b| a.rel.cmp(&b.rel));
    let mut keep: Vec<RowRef> = Vec::with_capacity(sorted.len());
    for it in sorted {
        let redundant = keep
            .iter()
            .any(|k| k.is_dir && dir_prefix_of(&k.rel, &it.rel));
        if !redundant {
            keep.push(it);
        }
    }
    keep
}

// ---------------------------------------------------------------- 预演

/// 一棵子树里每个文件的结局（与执行侧的判据逐条对应，只是记账去处不同）。
fn plan_tree(
    fs: &dyn OpFs,
    src_root: &str,
    dst_root: &str,
    rel: &str,
    mode: ConflictMode,
    top: usize,
    report: &mut CopyReport,
) {
    report.counts.dirs += 1;
    // 目录自身先入清单（父先子后）：执行时按顺序建目录，子项才有地方落。
    report.entries.push(PlanEntry {
        top,
        src_rel: rel.to_string(),
        dst_rel: rel.to_string(),
        is_dir: true,
        action: PlanAction::Write,
        size: 0,
    overwrites: false,
    });

    let src_dir = join_rel(src_root, rel);
    let mut children = fs.list(&src_dir);
    children.sort_by(|a, b| a.0.cmp(&b.0));

    for (name, is_dir) in children {
        let child_rel = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        if is_dir {
            plan_tree(fs, src_root, dst_root, &child_rel, mode, top, report);
        } else {
            let src = join_rel(src_root, &child_rel);
            let dst = join_rel(dst_root, &child_rel);
            let (outcome, size) = decide_entry(fs, &src, &dst, mode);
            match outcome {
                CopyOutcome::Ok => {
                    report.counts.new += 1;
                    report.bytes += size;
                    report.planned.push(child_rel.clone());
                    report.entries.push(PlanEntry {
                        top,
                        src_rel: child_rel.clone(),
                        dst_rel: child_rel,
                        is_dir: false,
                        action: PlanAction::Write,
                        size,
    overwrites: false,
                    });
                }
                CopyOutcome::Overwritten => {
                    report.counts.overwritten += 1;
                    report.bytes += size;
                    report.bytes_overwrite_old += fs.attr(&dst).size;
                    report.planned.push(child_rel.clone());
                    report.entries.push(PlanEntry {
                        top,
                        src_rel: child_rel.clone(),
                        dst_rel: child_rel,
                        is_dir: false,
                        action: PlanAction::Write,
                        size,
    overwrites: true,
                    });
                }
                CopyOutcome::Skipped => {
                    report.counts.skipped += 1;
                    report.entries.push(PlanEntry {
                        top,
                        src_rel: child_rel.clone(),
                        dst_rel: child_rel,
                        is_dir: false,
                        action: PlanAction::Skipped,
                        size,
    overwrites: false,
                    });
                }
                CopyOutcome::TypeConflict => {
                    report.counts.conflicts += 1;
                    report.entries.push(PlanEntry {
                        top,
                        src_rel: child_rel.clone(),
                        dst_rel: child_rel,
                        is_dir: false,
                        action: PlanAction::TypeConflict,
                        size,
    overwrites: false,
                    });
                }
                _ => {
                    report.counts.missing += 1;
                    report.entries.push(PlanEntry {
                        top,
                        src_rel: child_rel.clone(),
                        dst_rel: child_rel,
                        is_dir: false,
                        action: PlanAction::Missing,
                        size,
    overwrites: false,
                    });
                }
            }
        }
    }
}

/// 预演：只读不写，先算一遍"这批条目复制过去会做什么"。
///
/// 必要性（01-§6.4 / FR-C-05）：覆盖门槛必须由用户显式决定，而要让用户决定，
/// 就得先告诉他代价——"将新建 3 个、覆盖 2 个、跳过 5 个，写入 4.2 MB"。
/// 等干完再报数，用户已经没有拒绝的机会了。
///
/// `items` 必须同侧（由调用方保证），`rel` 是**源侧**相对路径。
pub fn plan_copy_items(
    fs: &dyn OpFs,
    src_root: &str,
    dst_root: &str,
    items: &[RowRef],
    mode: ConflictMode,
) -> CopyReport {
    let mut report = CopyReport::empty_ok();
    if src_root.trim().is_empty() || dst_root.trim().is_empty() {
        return CopyReport::fail(crate::Msg::new(crate::lang::keys::ERR_ROOTS_EMPTY));
    }
    let items = dedupe_items(items);

    for (i, item) in items.iter().enumerate() {
        if item.rel.is_empty() {
            continue;
        }
        let src = join_rel(src_root, &item.rel);
        let dst = join_rel(dst_root, &item.rel);
        let attr = fs.attr(&src);
        if item.is_dir {
            if !attr.exists || !attr.is_dir {
                // 树与磁盘不一致：源目录已不在。
                report.counts.missing += 1;
                report.entries.push(PlanEntry {
                    top: i,
                    src_rel: item.rel.clone(),
                    dst_rel: item.rel.clone(),
                    is_dir: true,
                    action: PlanAction::Missing,
                    size: 0,
    overwrites: false,
                });
                continue;
            }
            plan_tree(fs, src_root, dst_root, &item.rel, mode, i, &mut report);
        } else {
            let (outcome, size) = decide_entry(fs, &src, &dst, mode);
            match outcome {
                CopyOutcome::Ok => {
                    report.counts.new += 1;
                    report.bytes += size;
                    report.planned.push(item.rel.clone());
                    report.entries.push(PlanEntry {
                        top: i,
                        src_rel: item.rel.clone(),
                        dst_rel: item.rel.clone(),
                        is_dir: false,
                        action: PlanAction::Write,
                        size,
    overwrites: false,
                    });
                }
                CopyOutcome::Overwritten => {
                    report.counts.overwritten += 1;
                    report.bytes += size;
                    report.bytes_overwrite_old += fs.attr(&dst).size;
                    report.planned.push(item.rel.clone());
                    report.entries.push(PlanEntry {
                        top: i,
                        src_rel: item.rel.clone(),
                        dst_rel: item.rel.clone(),
                        is_dir: false,
                        action: PlanAction::Write,
                        size,
    overwrites: true,
                    });
                }
                CopyOutcome::Skipped => {
                    report.counts.skipped += 1;
                    report.entries.push(PlanEntry {
                        top: i,
                        src_rel: item.rel.clone(),
                        dst_rel: item.rel.clone(),
                        is_dir: false,
                        action: PlanAction::Skipped,
                        size,
    overwrites: false,
                    });
                }
                CopyOutcome::TypeConflict => {
                    report.counts.conflicts += 1;
                    report.entries.push(PlanEntry {
                        top: i,
                        src_rel: item.rel.clone(),
                        dst_rel: item.rel.clone(),
                        is_dir: false,
                        action: PlanAction::TypeConflict,
                        size,
    overwrites: false,
                    });
                }
                _ => {
                    report.counts.missing += 1;
                    report.entries.push(PlanEntry {
                        top: i,
                        src_rel: item.rel.clone(),
                        dst_rel: item.rel.clone(),
                        is_dir: false,
                        action: PlanAction::Missing,
                        size,
    overwrites: false,
                    });
                }
            }
        }
    }

    // 空间预检放在**预演**里：不够就当场 ok=false，界面在执行前拦住。
    // 否则复制到一半失败，回滚全是白做的。
    check_disk_space(fs, dst_root, &mut report);
    report
}

/// 写完之后的**安全余量**（搭档 2026-10-19：磁盘留不足空余，碎片会暴增）：
/// 低于 5% 直接拒绝（NTFS 元数据/USN/快照都要地方写）；低于 10% 允许但提示。
/// 另设绝对下限，免得 64 GB 小盘按百分比算出来只有几百 MB 仍嫌紧。
const DISK_MIN_FREE_PCT: u64 = 5;
const DISK_WARN_FREE_PCT: u64 = 10;
const DISK_MIN_FREE_BYTES: u64 = 512 * 1024 * 1024;
const DISK_WARN_FREE_BYTES: u64 = 1024 * 1024 * 1024;

fn check_disk_space(fs: &dyn OpFs, dst_root: &str, report: &mut CopyReport) {
    report.disk = DiskFacts::default();
    if dst_root.trim().is_empty() {
        return;
    }
    let Some((free, total)) = fs.space(dst_root) else {
        return; // 查不到（网络盘 / 无权限）→ 不拦
    };
    report.disk.free = free;
    report.disk.total = total;
    if free == 0 {
        return;
    }

    // 两种口径的"写完后剩余"：
    //   峰值（保留旧文件做回滚）= 可用 − (新建 + 覆盖的新文件)
    //   净增（先删旧，放弃回滚）  = 可用 − (峰值口径 − 可释放的旧文件)
    let after_peak = free as i128 - report.bytes as i128;
    let after_net = free as i128 - (report.bytes as i128 - report.bytes_overwrite_old as i128);

    let after = if after_peak >= 0 {
        after_peak
    } else if report.bytes_overwrite_old > 0 && after_net >= 0 {
        report.disk.needs_prerelease = true;
        after_net
    } else {
        report.disk.short = true;
        report.ok = false;
        report.last_error = Some(if report.bytes_overwrite_old > 0 {
            crate::Msg::new(crate::lang::keys::ERR_NO_SPACE_EVEN_AFTER)
                .with((report.bytes - report.bytes_overwrite_old).to_string())
                .with(free.to_string())
        } else {
            crate::Msg::new(crate::lang::keys::ERR_NO_SPACE)
                .with(report.bytes.to_string())
                .with(free.to_string())
        });
        return;
    };
    report.disk.after = after.max(0) as u64;

    // 安全余量按选定的口径统一判。**必须在第②档之后、不能被它跳过**：
    // 否则"先删旧刚好够写、但写完只剩 2%"会被放行——碎片风险恰恰出在边界上。
    if total > 0 {
        let min_free = (total * DISK_MIN_FREE_PCT / 100).max(DISK_MIN_FREE_BYTES);
        let warn_free = (total * DISK_WARN_FREE_PCT / 100).max(DISK_WARN_FREE_BYTES);
        if after < min_free as i128 {
            report.disk.short = true;
            report.disk.needs_prerelease = false; // 连安全余量都保不住 → 不是"删旧就能干"
            report.ok = false;
            report.last_error = Some(
                crate::Msg::new(crate::lang::keys::ERR_LOW_SPACE)
                    .with(after.to_string())
                    .with(DISK_MIN_FREE_PCT.to_string()),
            );
            return;
        } else if after < warn_free as i128 {
            report.disk.low = true;
        }
    }

    // 需要用户拍板时才失败（默认不放行）：先删旧要放弃回滚保护，必须逐次选择。
    if report.disk.needs_prerelease {
        report.ok = false;
        report.last_error = Some(
            crate::Msg::new(crate::lang::keys::ERR_ROLLBACK_SPACE)
                .with(report.bytes.to_string())
                .with(free.to_string())
                .with(report.bytes_overwrite_old.to_string()),
        );
    }
}

// ---------------------------------------------------------------- 执行

/// 一个文件条目一次复制的记账（含门槛判定与类型冲突）。
///
/// 文件与"子树里的单个文件"共用这一条路径——不写两遍。
/// 守卫写法固定为「写结局 → 记账 → 退出」：记账只在这里做，下面不再重复。
/// 进度记账的上下文：之前文件累计的字节、已完成件数、这批的总件数/总字节。
///
/// 单独成结构而不是四个参数：`copy_one_entry` 已经有九个数要传了，
/// 再散着传，调用点会变成一串没人读得懂的数字。
#[derive(Debug, Clone, Copy)]
pub struct ProgressBase {
    pub bytes_done: u64,
    pub files_done: usize,
    pub files_total: usize,
    pub bytes_total: u64,
}

#[allow(clippy::too_many_arguments)]
fn copy_one_entry(
    fs: &dyn OpFs,
    src: &str,
    dst: &str,
    mode: ConflictMode,
    stamp: &str,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(CopyProgress),
    prog: ProgressBase,
    rel: &str,
    dst_rel: &str,
    report: &mut CopyReport,
    prerelease: bool,
    backup_before_copy: bool,
) {
    let (decided, size) = decide_entry(fs, src, dst, mode);
    match decided {
        CopyOutcome::TypeConflict => {
            report.counts.conflicts += 1;
            return;
        }
        CopyOutcome::Skipped => {
            report.counts.skipped += 1;
            return;
        }
        CopyOutcome::SourceMissing => {
            report.counts.missing += 1;
            report.failures.push(Failure {
                rel: rel.to_string(),
                kind: FailureKind::SourceMissing,
                reason: crate::Msg::new(crate::lang::keys::ERR_SRC_MISSING),
                backup: String::new(),
            });
            return;
        }
        _ => {}
    }

    // 「先删旧腾地方」：只有用户勾了那条才会传 true。
    // 代价必须明写：这些项**没有备份可回滚**，复制失败旧文件是真没了。
    if prerelease && decided == CopyOutcome::Overwritten {
        if !fs.remove_file(dst) {
            report.ok = false;
            report.counts.failed += 1;
            report.failures.push(Failure {
                rel: rel.to_string(),
                kind: FailureKind::CopyFailed,
                reason: crate::Msg::new(crate::lang::keys::ERR_PRERELEASE_FAILED),
                backup: String::new(),
            });
            return;
        }
        report.prereleased += 1;
    }

    // 平台只报"这个文件写了多少"，这里换成"整批写了多少 + 第几个 + 哪个文件"。
    let mut sink = |done: u64, _total: u64| {
        on_progress(CopyProgress {
            bytes_done: prog.bytes_done + done,
            bytes_total: prog.bytes_total,
            files_done: prog.files_done,
            files_total: prog.files_total,
            current: rel.to_string(),
        });
    };
    let (outcome, backup) = crate::fileops::safe_copy_file_with_backup(
        fs,
        src,
        dst,
        stamp,
        cancel,
        &mut sink,
        backup_before_copy,
    );
    if backup.is_some() {
        report.backups += 1;
    }

    match outcome {
        CopyOutcome::Ok => {
            report.counts.new += 1;
            report.bytes += size;
            report.planned.push(rel.to_string());
            let a = fs.attr(dst);
            report.created_files.push(CreatedFile {
                src_rel: rel.to_string(),
                dst_rel: dst_rel.to_string(),
                size: a.size,
                mtime: a.mtime,
            });
        }
        CopyOutcome::Overwritten => {
            report.counts.overwritten += 1;
            report.bytes += size;
            report.planned.push(rel.to_string());
            report.overwrote_files.push(dst_rel.to_string());
        }
        CopyOutcome::Cancelled => report.cancelled = true,
        // 三种失败**必须分开记账**——合成一条"复制失败"就是把最坏情况静默吞掉：
        // CopyFailed 时目标已还原、原文件完好，用户什么都不用做；
        // RollbackFailed 时原文件**不在原位**，用户必须知道它在哪。
        CopyOutcome::BackupFailed => {
            report.ok = false;
            report.counts.failed += 1;
            report.failures.push(Failure {
                rel: rel.to_string(),
                kind: FailureKind::BackupFailed,
                reason: crate::Msg::new(crate::lang::keys::ERR_BACKUP_FAILED),
                backup: backup.clone().unwrap_or_default(),
            });
        }
        CopyOutcome::CopyFailed => {
            report.ok = false;
            report.counts.failed += 1;
            report.failures.push(Failure {
                rel: rel.to_string(),
                kind: FailureKind::CopyFailed,
                reason: crate::Msg::new(crate::lang::keys::ERR_COPY_FAILED),
                backup: String::new(),
            });
        }
        CopyOutcome::RollbackFailed => {
            report.ok = false;
            report.counts.failed += 1;
            report.rollback_failed += 1;
            report.failures.push(Failure {
                rel: rel.to_string(),
                kind: FailureKind::RollbackFailed,
                reason: crate::Msg::new(crate::lang::keys::ERR_ROLLBACK_FAILED)
                    .with(backup.clone().unwrap_or_default()),
                backup: backup.unwrap_or_default(),
            });
        }
        // 守卫已挡过，这里不会到；真到就是"源在判定与复制之间被删了"。
        CopyOutcome::SourceMissing | CopyOutcome::TypeConflict | CopyOutcome::Skipped => {
            report.ok = false;
            report.counts.missing += 1;
            report.failures.push(Failure {
                rel: rel.to_string(),
                kind: FailureKind::SourceMissing,
                reason: crate::Msg::new(crate::lang::keys::ERR_SRC_MISSING),
                backup: String::new(),
            });
        }
    }
}

/// 执行：**先固化清单，再照清单写**，返回报账。
///
/// 返回值 = `report.ok`。「全部跳过」与「用户取消」都不算失败。
///
/// `prerelease` 只在用户勾了"先删除目标侧旧文件（放弃回滚保护）"时为真。
pub fn execute_copy_items(
    fs: &dyn OpFs,
    src_root: &str,
    dst_root: &str,
    items: &[RowRef],
    mode: ConflictMode,
    stamp: &str,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(CopyProgress),
    prerelease: bool,
) -> CopyReport {
    execute_copy_items_with_backup(
        fs, src_root, dst_root, items, mode, stamp, cancel, on_progress, prerelease, true,
    )
}

/// 同 [`execute_copy_items`]，显式指定覆盖前是否备份目标（配置项 `file_ops.backup_before_copy`）。
#[allow(clippy::too_many_arguments)]
pub fn execute_copy_items_with_backup(
    fs: &dyn OpFs,
    src_root: &str,
    dst_root: &str,
    items: &[RowRef],
    mode: ConflictMode,
    stamp: &str,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(CopyProgress),
    prerelease: bool,
    backup_before_copy: bool,
) -> CopyReport {
    if src_root.trim().is_empty() || dst_root.trim().is_empty() {
        return CopyReport::fail(crate::Msg::new(crate::lang::keys::ERR_ROOTS_EMPTY));
    }

    // 预演与执行之间隔着一个确认框，那几秒里目标盘可能被占满。
    // 清单生成失败还照清单写，等于把预检废掉。
    let plan = plan_copy_items(fs, src_root, dst_root, items, mode);
    // ⚠ 一种豁免：预检说"峰值不够、先删旧够"，而用户**已经勾了**那条复选框。
    // 旧栈这里是无条件中止（`if not PlanCopyItems then Exit`），于是"先删旧腾地方"
    // 那条路永远走不通——预演自己就会把它判成 Ok=False。这里按设计意图放行：
    // 用户拍过板了，代价（失去回滚保护）由 `prerelease` 那条路径自己承担。
    let allowed_despite_disk = plan.disk.needs_prerelease && prerelease;
    if !plan.ok && !allowed_despite_disk {
        let mut r = CopyReport::fail(plan.last_error.clone().unwrap_or_else(|| {
            crate::Msg::new(crate::lang::keys::ERR_PLAN_FAILED)
        }));
        r.disk = plan.disk;
        return r;
    }

    let mut report = CopyReport::empty_ok();
    report.disk = plan.disk;
    let items = dedupe_items(items);

    // 进度记账：分母取自预演（只算真要写的项），分子随每个文件递进。
    let files_total = plan.counts.writes();
    let bytes_total = plan.bytes;
    let mut files_done = 0usize;
    let mut bytes_done = 0u64;

    let mut cursor = 0usize;
    for (i, item) in items.iter().enumerate() {
        if item.rel.is_empty() {
            continue;
        }
        // 这条条目会影响两侧的哪一层 —— 刷新时按它决定重扫。
        let parent = parent_rel(&item.rel).to_string();
        if !report.dirty_pairs.contains(&(parent.clone(), parent.clone())) {
            report.dirty_pairs.push((parent.clone(), parent.clone()));
        }

        if cancel.is_cancelled() {
            report.cancelled = true;
            break;
        }

        // 这个顶层条目在清单里的区间 [cursor, end)
        while cursor < plan.entries.len() && plan.entries[cursor].top < i {
            cursor += 1;
        }
        let mut end = cursor;
        while end < plan.entries.len() && plan.entries[end].top == i {
            end += 1;
        }

        for entry in &plan.entries[cursor..end] {
            if cancel.is_cancelled() {
                report.cancelled = true;
                break;
            }
            match entry.action {
                PlanAction::Skipped => report.counts.skipped += 1,
                PlanAction::TypeConflict => report.counts.conflicts += 1,
                PlanAction::Missing => {
                    report.counts.missing += 1;
                    report.failures.push(Failure {
                        rel: entry.src_rel.clone(),
                        kind: FailureKind::SourceMissing,
                        reason: crate::Msg::new(crate::lang::keys::ERR_SRC_MISSING),
                        backup: String::new(),
                    });
                }
                PlanAction::Write => {
                    let src = join_rel(src_root, &entry.src_rel);
                    let dst = join_rel(dst_root, &entry.dst_rel);
                    if entry.is_dir {
                        let existed = fs.attr(&dst).exists;
                        if fs.force_dir(&dst) {
                            report.counts.dirs += 1;
                            if !existed {
                                report.created_dirs.push(CreatedDir {
                                    src_rel: entry.src_rel.clone(),
                                    dst_rel: entry.dst_rel.clone(),
                                });
                            }
                        } else {
                            report.ok = false;
                            report.failures.push(Failure {
                                rel: entry.src_rel.clone(),
                                kind: FailureKind::DirFailed,
                                reason: crate::Msg::new(crate::lang::keys::ERR_DIR_FAILED),
                                backup: String::new(),
                            });
                        }
                    } else {
                        // 记下这次会顺手建出来的目标祖先目录（撤销时要把空壳也清掉）。
                        note_missing_ancestors(fs, dst_root, &entry.dst_rel, &mut report.created_dirs);
                        let before_bytes = report.bytes;
                        copy_one_entry(
                            fs,
                            &src,
                            &dst,
                            mode,
                            stamp,
                            cancel,
                            on_progress,
                            ProgressBase {
                                bytes_done,
                                files_done,
                                files_total,
                                bytes_total,
                            },
                            &entry.src_rel,
                            &entry.dst_rel,
                            &mut report,
                            prerelease,
                            backup_before_copy,
                        );
                        // 这个文件写完了：把它的字节并进累计，件数 +1。
                        // 用本文件写成功的那部分算（`report.bytes` 只记成功的）。
                        bytes_done += report.bytes.saturating_sub(before_bytes);
                        files_done += 1;
                    }
                }
            }
            if !report.ok {
                break;
            }
        }

        cursor = end;
        if report.cancelled || !report.ok {
            break;
        }
    }

    report
}

#[cfg(test)]
mod tests;
