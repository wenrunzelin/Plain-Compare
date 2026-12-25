//! 对齐类驱动（P7b）：剪切 / 复制 / 粘贴 / 删除 / 重命名。
//!
//! # 与同步类的关系：**并列，零引用**
//!
//! 对齐类是把**文件管理器**的活儿搬进软件（用户逐个点名"搬这几项"），
//! 同步类是按算法把一侧对齐到另一侧（"把所有较新的搬过去"）。两者的
//! **判据完全不同**，所以各是一个驱动（`M3` P7a / P7b，搭档 2026-11-08 划线）：
//!
//! | | 同步类 `sync_ops` | 对齐类（本模块） |
//! | --- | --- | --- |
//! | 目标位置 | **镜像**：`a/b.txt` → 对侧 `a/b.txt` | **落点 + 条目名**：粘到哪个目录 |
//! | 遇同名 | 按四档门槛（新替旧是默认） | **一律不覆盖**，记 `blocked`，请用户先删 |
//! | 覆盖/备份 | 有（覆盖前改名备份） | 没有（不覆盖就不需要备份） |
//! | 同卷剪切 | 不存在这个概念 | **改名**，一个字节都不写 |
//!
//! 共用的只有下面那层地基（`fileops`）：路径拼接、备份还原、安全复制的六步、
//! 以及界面侧的确认框 / 进度窗。**本模块不得 `use crate::sync_ops`**——
//! 旧栈试过合并，被"共用判据"坑到拆成两个驱动才修好（TD-026 / TD-028）。
//!
//! # 三条必须守住的次序
//!
//! 1. **预演与执行同一份判据**（[`decide_paste`]）：确认框说 `blocked` 几项，
//!    执行完就必须是几项。两边各判一次迟早对不上。
//! 2. **清单先固化，执行只照清单写**：粘贴到自己的子目录时，边枚举边写会把
//!    刚建出来的目标又枚举进来（旧栈实测到的死循环）。
//! 3. **剪切的源，复制成功 + 校验通过之后才删**（02-§8.7 决策 1：宁可慢，不可丢）。
//!    校验是逐文件比"存在 + 大小"，不是只看目标目录在不在——只查目录会把
//!    被跳过的文件连同源一起丢掉（搭档 2026-10-16 实测过这一幕）。

use crate::cancel::CancelToken;
use crate::fileops::{safe_copy_file, CopyOutcome};
use crate::fileops::{join_rel, name_of, parent_rel, path_covers};
use crate::fileops::{note_missing_ancestors, CreatedDir, CreatedFile, MovedItem};
use crate::fileops::{CopyProgress, Failure, FailureKind, RowRef};
use crate::fileops::{OpFs, RecycleOutcome, RecycleReason, RecycleReceipt};

// ---------------------------------------------------------------- 剪贴板

/// 程序内部剪贴板（整个程序同时只有一份）。
///
/// 为什么不用系统剪贴板：这里要装的是**比较视图里的条目**，它的身份包含
/// "属于哪一侧的哪个根"——系统剪贴板那份格式里没有这个概念；而且剪切的
/// "粘贴成功后才删源"这张欠条也只能记在自己家里（旧栈 `FileOps.Clip` 同结论）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Clip {
    pub items: Vec<RowRef>,
    pub is_cut: bool,
    /// 来源侧的**比较根绝对路径**。只记侧别不够：用户剪完又去地址栏换了目录，
    /// 侧别还在、根已经换了，"同一个 rel"就会悄悄指向另一个文件。
    pub src_root: String,
    /// 来源侧的**名字**（`0` / `1`）：数据侧，与屏幕左右无关（搭档 2026-12-11）。
    pub src: usize,
}

impl Clip {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 装填：整批替换。空批按**清空**处理（不留上一批的残影）。
    pub fn assign(
        &mut self,
        items: Vec<RowRef>,
        is_cut: bool,
        src_root: impl Into<String>,
        src: usize,
    ) {
        self.items = items;
        self.is_cut = is_cut;
        self.src_root = src_root.into();
        self.src = src & 1;
        if self.items.is_empty() {
            self.clear();
        }
    }

    /// 清空。剪切粘贴成功之后必须调：源已经不在原处，留着只会报一堆"源不存在"。
    pub fn clear(&mut self) {
        self.items.clear();
        self.is_cut = false;
        self.src_root.clear();
        self.src = 0;
    }

    /// 项数（界面拼摘要用：句子在语言包里，core 只报数）。
    pub fn len(&self) -> usize {
        self.items.len()
    }
}

// ---------------------------------------------------------------- 落点换算

/// 目标 rel = 目标目录 + 条目名。
///
/// 三条映射（与旧栈 `PasteRel` 逐条一致）：
///
/// ```text
/// paste_rel("src", "lib", "lib/helper.js")  = "src/helper.js"
///     选中 lib 里的 helper.js、粘到 src 下
/// paste_rel("src", "",    "lib/deep/a.txt") = "src/lib/deep/a.txt"
///     选中 lib **目录**整棵粘到 src 下
/// paste_rel("",    "",    "a.txt")          = "a.txt"
///     目标就是比较根 → 原名不动
/// ```
///
/// ⚠ `src_parent` 必须按「前缀 + 分隔符」整体匹配：`lib` 不能把 `lib2/x` 也吃掉。
pub fn paste_rel(target_dir: &str, src_parent: &str, rel: &str) -> String {
    let rest = if src_parent.is_empty() {
        rel
    } else if rel.len() > src_parent.len()
        && rel.as_bytes()[src_parent.len()] == b'/'
        && rel.starts_with(src_parent)
    {
        &rel[src_parent.len() + 1..]
    } else {
        rel
    };
    if target_dir.is_empty() {
        rest.to_string()
    } else {
        format!("{target_dir}/{rest}")
    }
}

/// 目标目录里"这一项会落在哪"：`(dst_rel, 顶层名字)`。
///
/// 顶层名字用于判断"粘到自己里面"这类自杀动作——界面侧要用它给用户一句话。
pub fn paste_target_of(target_dir: &str, item: &RowRef) -> String {
    paste_rel(target_dir, parent_rel(&item.rel), &item.rel)
}

// ---------------------------------------------------------------- 判据

/// 一个条目对齐过去会怎样。**执行只认这个，不再重判"该不该写"**——
/// 唯一例外是执行期的那道覆盖护栏（目标在预演之后才冒出来）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteAction {
    /// 要写（目标是文件，且目标不存在）。
    Write,
    /// 要移动：同卷剪切 = 改名。
    Move,
    /// 目标已存在 → **不覆盖**，请用户先删。这就是对齐类的 `blocked`。
    Blocked,
    /// 源是文件、目标是目录（或反之）—— 不猜，单列。
    TypeConflict,
    /// 源在盘上已经不在了。
    Missing,
}

impl PasteAction {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Write => "write",
            Self::Move => "move",
            Self::Blocked => "blocked",
            Self::TypeConflict => "type_conflict",
            Self::Missing => "missing",
        }
    }
}

/// 粘贴的**落点**。两档，没有第三档——「从哪儿来」这件事必须在类型上就写死，
/// 不能靠调用方"顺手读一个当前行"。
///
/// 为什么不用一个 `target_dir: &str`：那样 `""` 既可能是"目标侧比较根"，
/// 也可能是"没有落点"，两种意思挤在一个空串里。更要紧的是——**谁来决定落点**
/// 会随实现漂移：先由光标推、后来有人改成由选中推，签名不会变，静默改语义。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasteDest {
    /// **镜像到目标侧同层**：`a/b.txt` → 目标侧 `a/b.txt`。
    /// 每项按自己的父目录落，选中多项时各自归位。
    Mirror,
    /// **全部粘进这个目录**（目标侧的 rel，`""` = 该侧比较根）。
    Into(String),
}

impl PasteDest {
    /// 一个源 rel 落到目标侧的哪个 rel。**落点换算的唯一实现**。
    pub fn dst_rel(&self, rel: &str) -> String {
        match self {
            // 镜像就是"rel 不动"：`a/b.txt` 在对侧还是 `a/b.txt`。
            // 写成 `paste_rel(parent, parent, rel)` 也等价，但直接返回更不容易被改坏。
            Self::Mirror => rel.to_string(),
            Self::Into(dir) => paste_rel(dir, parent_rel(rel), rel),
        }
    }

}

/// 单条判据：给定源 / 目标，算出"该怎么办"。
///
/// **对齐类没有覆盖方式这一维**（搭档 2026-10-19 定）：目标已有同名项一律不写，
/// 记 `Blocked`（"请先删除"），不是 `Skipped`（"程序按门槛跳过了"）。
/// 两句话给用户的指令完全不同：一个让他去删文件，一个说程序自己决定跳过。
///
/// 返回 `(动作, 源大小)`——源大小要带出来，确认框与进度条都要报字节。
pub fn decide_paste(fs: &dyn OpFs, src: &str, dst: &str) -> (PasteAction, u64) {
    let src_attr = fs.attr(src);
    if !src_attr.is_file() {
        return (PasteAction::Missing, 0);
    }
    let dst_attr = fs.attr(dst);
    if dst_attr.is_dir {
        // 目标位置是个目录、源是文件：类型冲突，不猜。
        return (PasteAction::TypeConflict, src_attr.size);
    }
    if dst_attr.exists {
        return (PasteAction::Blocked, src_attr.size);
    }
    (PasteAction::Write, src_attr.size)
}

// ---------------------------------------------------------------- 计数与报告

/// 对齐类粘贴的计数。**没有 `overwritten`**：对齐类不覆盖，这个字段永远是 0，
/// 留着只会让人以为"某个分支会覆盖"。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PasteCounts {
    /// 新建的文件。
    pub new: usize,
    /// 同卷移动的顶层条目（文件或目录都算一次）。
    pub moved: usize,
    /// 建出来的目录。
    pub dirs: usize,
    /// **目标已有同名项**——要用户先删的那一类。
    pub blocked: usize,
    pub conflicts: usize,
    pub missing: usize,
    pub failed: usize,
}

impl PasteCounts {
    /// 真要写的文件数（进度条的分母）。
    pub const fn writes(&self) -> usize {
        self.new
    }

    /// 一个字节都不用写：界面走「无需粘贴」，不进确认流程。
    pub const fn nothing_to_do(&self) -> bool {
        self.new == 0 && self.dirs == 0 && self.moved == 0
    }

    /// 全被同名项挡住——此时标题必须说「目标侧已有同名项」，不能说"已经是最新的"。
    pub const fn all_blocked(&self) -> bool {
        self.blocked > 0 && self.new == 0 && self.dirs == 0 && self.moved == 0
    }
}

/// 磁盘预检（对齐类单档：没有"先删旧"那条路）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PasteDisk {
    pub free: u64,
    pub total: u64,
    pub after: u64,
    /// 写不下 / 写完后低于安全余量 → 直接拦。
    pub short: bool,
    /// 够写但低于 10% → 提示碎片风险，不拦。
    pub low: bool,
}

/// 清单里的一条。**执行阶段照它写，不再枚举源目录。**
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasteEntry {
    /// 属于第几个顶层条目（`items` 的下标）——执行时按它分段。
    pub top: usize,
    pub src_rel: String,
    pub dst_rel: String,
    pub is_dir: bool,
    pub action: PasteAction,
    pub size: u64,
}

/// 一次粘贴预演 / 执行的完整报账。
#[derive(Debug, Clone, Default)]
pub struct PasteReport {
    pub ok: bool,
    pub counts: PasteCounts,
    /// 真要写的字节数。
    pub bytes: u64,
    pub cancelled: bool,
    /// 清单（预演产出，执行照抄）。
    pub entries: Vec<PasteEntry>,
    /// 真要写的 rel（确认框"将粘贴"清单，**全量**，不截断）。
    pub planned: Vec<String>,
    /// 被同名项挡住的 rel（确认框单列一段，告诉用户"去删这些"）。
    pub blocked_list: Vec<String>,
    pub failures: Vec<Failure>,
    pub disk: PasteDisk,
    /// 中止时的结论（键 + 参数）；取消走 `cancelled`，不再比一句"已取消"。
    pub last_error: Option<crate::Msg>,
    /// 剪切的源没删掉的条目（数据一份不少，告知用户自己收尾）。
    pub sources_kept: Vec<String>,
    /// 剪切后**因此变空**而被清理掉的文件夹数（按可见文件操作后的收尾）。
    pub pruned: usize,
    /// 本次粘贴是不是剪切（撤销按它区分「删副本」还是「移回原处」）。
    pub cut: bool,
    /// 成功后留给撤销的事实：本次新建的文件（`src_rel` / `dst_rel` / 写入后的体量）。
    pub created_files: Vec<CreatedFile>,
    /// 本次新建的目录（目标侧原来不存在；含粘贴落点顺手建出来的容器祖先）。
    pub created_dirs: Vec<CreatedDir>,
    /// 执行期才发现目标已存在而覆盖掉的（对齐类正常不会发生；非空 = 整批不可撤销）。
    pub overwrote_files: Vec<String>,
    /// 同卷剪切（改名搬家）的顶层条目：撤销 = 改名回去。
    pub moved_items: Vec<MovedItem>,
}

impl PasteReport {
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
}

// ---------------------------------------------------------------- 预演

/// 一棵子树里每个文件/目录的结局（与执行侧逐条对应，只是记账去处不同）。
/// 树内子项的落点：**父的落点 + 名字**。
///
/// 为什么不能再用 `PasteDest::dst_rel(child_rel)` 重算一次：那个函数回答的是
/// "一个**顶层**条目该落哪"——`Into(dir)` 会剥掉它原来的父目录，正是"粘进这个
/// 目录"的意思。对树内子项再剥一次，整棵树的层级就被拍平了。
///
/// 2026-11-08 的真 bug（搭档实测）：粘 `a/b/x.txt` 到 `dir`，`x.txt` 落到了
/// `dir` 根下而不是 `dir/a/b/`。用户看到的是"只建了文件夹、里面是空的"，
/// 而且剪切的完整性校验按树结构逐项比、当然找不到 → 源不敢删（保护生效）。
fn dst_child(dst_parent: &str, name: &str) -> String {
    if dst_parent.is_empty() {
        name.to_string()
    } else {
        format!("{dst_parent}/{name}")
    }
}

/// 取消旗是否已立（`None` = 不可取消，等同不取消）。
fn stop_requested(cancel: Option<&CancelToken>) -> bool {
    cancel.is_some_and(|c| c.is_cancelled())
}

/// 递归枚举子树写进计划。返回 `false` = 中途被取消（调用方丢弃半成品计划）。
fn plan_tree(
    fs: &dyn OpFs,
    src_root: &str,
    dst_root: &str,
    rel: &str,
    dst_rel: &str,
    top: usize,
    plan: &mut PasteReport,
    cancel: Option<&CancelToken>,
) -> bool {
    if stop_requested(cancel) {
        return false;
    }
    // 目录**先进清单**（父先子后）——空目录也要建出来。
    plan.counts.dirs += 1;
    plan.entries.push(PasteEntry {
        top,
        src_rel: rel.to_string(),
        dst_rel: dst_rel.to_string(),
        is_dir: true,
        action: PasteAction::Write,
        size: 0,
    });

    for (name, is_dir) in fs.list(&join_rel(src_root, rel)) {
        if stop_requested(cancel) {
            return false;
        }
        let child_rel = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        // 子项落点 = **父的落点 + 名字**，不重新问 `PasteDest`。
        let child_dst = dst_child(dst_rel, &name);
        if is_dir {
            if !plan_tree(fs, src_root, dst_root, &child_rel, &child_dst, top, plan, cancel) {
                return false;
            }
        } else {
            let (action, size) = decide_paste(
                fs,
                &join_rel(src_root, &child_rel),
                &join_rel(dst_root, &child_dst),
            );
            match action {
                PasteAction::Write => {
                    plan.counts.new += 1;
                    plan.bytes += size;
                    plan.planned.push(child_rel.clone());
                }
                PasteAction::Blocked => {
                    plan.counts.blocked += 1;
                    plan.blocked_list.push(child_rel.clone());
                }
                PasteAction::TypeConflict => plan.counts.conflicts += 1,
                PasteAction::Missing => plan.counts.missing += 1,
                // 子树里不会出现 Move：移动只在顶层判（整棵一起搬）。
                PasteAction::Move => {}
            }
            plan.entries.push(PasteEntry {
                top,
                src_rel: child_rel,
                dst_rel: child_dst,
                is_dir: false,
                action,
                size,
            });
        }
    }
    true
}

/// 预演：只读不写。确认框上的每个数都来自这里，执行时**再算一遍同一个函数**。
///
/// `items` 的 `rel` 是**源侧**相对路径，必须同侧（单侧铁律由选中模型保证）。
/// `dest` 是落点（[`PasteDest`]）——**由调用方先定好，本函数不猜**。
pub fn plan_paste(
    fs: &dyn OpFs,
    src_root: &str,
    dst_root: &str,
    items: &[RowRef],
    dest: &PasteDest,
    is_cut: bool,
) -> PasteReport {
    plan_paste_cancellable(fs, src_root, dst_root, items, dest, is_cut, None)
        .expect("无取消旗的预演不会取消")
}

/// 带取消的预演（O-04）：与 [`plan_paste`] 同一条判定、同样只读不写盘；
/// `cancel` 立旗后尽快停并返回 `None`（半成品计划丢弃，不留任何副作用）。
pub fn plan_paste_cancellable(
    fs: &dyn OpFs,
    src_root: &str,
    dst_root: &str,
    items: &[RowRef],
    dest: &PasteDest,
    is_cut: bool,
    cancel: Option<&CancelToken>,
) -> Option<PasteReport> {
    let mut plan = PasteReport::empty_ok();
    if src_root.trim().is_empty() || dst_root.trim().is_empty() {
        return Some(PasteReport::fail(crate::Msg::new(crate::lang::keys::ERR_ROOTS_EMPTY)));
    }

    for (i, item) in items.iter().enumerate() {
        if stop_requested(cancel) {
            return None;
        }
        if item.rel.is_empty() {
            continue;
        }
        let dst_rel = dest.dst_rel(&item.rel);
        let src_path = join_rel(src_root, &item.rel);
        let dst_path = join_rel(dst_root, &dst_rel);

        // 同卷的**剪切** = 改名：不写一个字节，也就不该参与空间预检。
        // ⚠ 只对剪切成立——同卷的复制照样要写第二份。
        // 也正因为是改名，这里**不往目录里面枚举**：整棵一起搬，冲突只可能是
        // "顶层同名项已存在"这一种，判一次就够。
        if is_cut && fs.same_volume(&src_path, &dst_path) {
            if fs.attr(&dst_path).exists {
                plan.counts.blocked += 1;
                plan.blocked_list.push(item.rel.clone());
                // 被挡的**也要进清单**：执行阶段照清单分派，不进清单就计数不到，
                // 确认框说"挡住 1 项"、执行报告说 0 项（实测过一次）。
                plan.entries.push(PasteEntry {
                    top: i,
                    src_rel: item.rel.clone(),
                    dst_rel,
                    is_dir: item.is_dir,
                    action: PasteAction::Blocked,
                    size: 0,
                });
            } else if !fs.attr(&src_path).exists {
                plan.counts.missing += 1;
                plan.entries.push(PasteEntry {
                    top: i,
                    src_rel: item.rel.clone(),
                    dst_rel,
                    is_dir: item.is_dir,
                    action: PasteAction::Missing,
                    size: 0,
                });
            } else {
                plan.counts.moved += 1;
                if item.is_dir {
                    plan.counts.dirs += 1;
                }
                // **不往上加 bytes**：改名不写一个字节，算进去会让
                // 「磁盘不够」误报——用户明明只是移动一个 4 GB 的文件换了目录。
                plan.planned.push(item.rel.clone());
                plan.entries.push(PasteEntry {
                    top: i,
                    src_rel: item.rel.clone(),
                    dst_rel,
                    is_dir: item.is_dir,
                    action: PasteAction::Move,
                    size: 0,
                });
            }
            continue;
        }

        if item.is_dir {
            if !fs.attr(&src_path).is_dir {
                plan.counts.missing += 1;
                plan.entries.push(PasteEntry {
                    top: i,
                    src_rel: item.rel.clone(),
                    dst_rel,
                    is_dir: true,
                    action: PasteAction::Missing,
                    size: 0,
                });
                continue;
            }
            if !plan_tree(fs, src_root, dst_root, &item.rel, &dst_rel, i, &mut plan, cancel) {
                return None;
            }
        } else {
            let (action, size) = decide_paste(fs, &src_path, &dst_path);
            match action {
                PasteAction::Write => {
                    plan.counts.new += 1;
                    plan.bytes += size;
                    plan.planned.push(item.rel.clone());
                }
                PasteAction::Blocked => {
                    plan.counts.blocked += 1;
                    plan.blocked_list.push(item.rel.clone());
                }
                PasteAction::TypeConflict => plan.counts.conflicts += 1,
                PasteAction::Missing => plan.counts.missing += 1,
                PasteAction::Move => {}
            }
            plan.entries.push(PasteEntry {
                top: i,
                src_rel: item.rel.clone(),
                dst_rel,
                is_dir: false,
                action,
                size,
            });
        }
    }

    if stop_requested(cancel) {
        return None;
    }
    // 空间预检：预演阶段就拦住，别等执行到一半再回滚。
    check_disk(fs, dst_root, &mut plan);
    if stop_requested(cancel) {
        return None;
    }
    Some(plan)
}

/// 写完之后的**安全余量**（与同步类同一组数字，但这是对齐类自己的一份判据）：
/// 低于 5% 直接拒绝；低于 10% 允许但提示碎片风险。另设绝对下限，
/// 免得 64 GB 的小盘按百分比算出来只有几百 MB 仍嫌紧。
const DISK_MIN_FREE_PCT: u64 = 5;
const DISK_WARN_FREE_PCT: u64 = 10;
const DISK_MIN_FREE_BYTES: u64 = 512 * 1024 * 1024;
const DISK_WARN_FREE_BYTES: u64 = 1024 * 1024 * 1024;

fn check_disk(fs: &dyn OpFs, dst_root: &str, plan: &mut PasteReport) {
    let Some((free, total)) = fs.space(dst_root) else {
        // 查不到（网络盘 / 无权限）→ 不拦，也不显示"未知"。
        return;
    };
    if free == 0 {
        return;
    }
    plan.disk.free = free;
    plan.disk.total = total;
    let after = free.saturating_sub(plan.bytes);
    plan.disk.after = after;
    if plan.bytes > free {
        plan.disk.short = true;
        plan.ok = false;
        plan.last_error = Some(
            crate::Msg::new(crate::lang::keys::ERR_NO_SPACE)
                .with(plan.bytes.to_string())
                .with(free.to_string()),
        );
        return;
    }
    if total > 0 {
        let min_free = (total * DISK_MIN_FREE_PCT / 100).max(DISK_MIN_FREE_BYTES);
        let warn_free = (total * DISK_WARN_FREE_PCT / 100).max(DISK_WARN_FREE_BYTES);
        if after < min_free {
            plan.disk.short = true;
            plan.ok = false;
            plan.last_error = Some(
                crate::Msg::new(crate::lang::keys::ERR_LOW_SPACE)
                    .with(after.to_string())
                    .with(DISK_MIN_FREE_PCT.to_string()),
            );
        } else if after < warn_free {
            plan.disk.low = true;
        }
    }
}

// ---------------------------------------------------------------- 执行

/// 执行一次粘贴。**先固化清单，再照清单写**。
///
/// `stamp` 是备份名用的时间串（只有"目标在预演之后冒出来"的竞态才会用到备份，
/// 对齐类本身不覆盖）。取消不算失败。
pub fn execute_paste(
    fs: &dyn OpFs,
    src_root: &str,
    dst_root: &str,
    items: &[RowRef],
    dest: &PasteDest,
    is_cut: bool,
    stamp: &str,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(CopyProgress),
) -> PasteReport {
    execute_paste_with_prune(
        fs, src_root, dst_root, items, dest, is_cut, &[], stamp, cancel, on_progress,
    )
}

/// 同 [`execute_paste`]，另带**剪切后要清理的空文件夹候选**（相对源根的目录 rel）。
///
/// 清理只调用 `remove_dir`（非空必失败），所以隐藏的相同文件还在的文件夹不会被删；
/// 候选按深到浅排，子目录先删，父目录才有机会变空。
#[allow(clippy::too_many_arguments)]
pub fn execute_paste_with_prune(
    fs: &dyn OpFs,
    src_root: &str,
    dst_root: &str,
    items: &[RowRef],
    dest: &PasteDest,
    is_cut: bool,
    prune_dirs: &[String],
    stamp: &str,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(CopyProgress),
) -> PasteReport {
    let plan = plan_paste(fs, src_root, dst_root, items, dest, is_cut);
    // 预演与执行之间隔着一个确认框，那几秒里目标盘可能被占满。
    // 清单生成失败还照清单写，等于把预检废掉。
    if !plan.ok {
        return PasteReport {
            ok: false,
            last_error: plan.last_error.clone().or_else(|| {
                Some(crate::Msg::new(crate::lang::keys::ERR_PLAN_FAILED))
            }),
            disk: plan.disk,
            ..Default::default()
        };
    }

    let mut report = PasteReport::empty_ok();
    report.disk = plan.disk;
    report.cut = is_cut;
    // 进度分母取自预演：只算真要写的项，被挡住的不占位。
    let files_total = plan.counts.writes();
    let bytes_total = plan.bytes;
    let mut files_done = 0usize;
    let mut bytes_done = 0u64;

    let mut cursor = 0usize;
    for (i, item) in items.iter().enumerate() {
        if item.rel.is_empty() {
            continue;
        }
        if cancel.is_cancelled() {
            report.cancelled = true;
            break;
        }

        while cursor < plan.entries.len() && plan.entries[cursor].top < i {
            cursor += 1;
        }
        let mut end = cursor;
        while end < plan.entries.len() && plan.entries[end].top == i {
            end += 1;
        }
        let seg = &plan.entries[cursor..end];
        cursor = end;

        // ---- 同卷剪切：直接改名（元数据操作，原子、不占新空间）----
        if seg.len() == 1 && seg[0].action == PasteAction::Move {
            let e = &seg[0];
            let src = join_rel(src_root, &e.src_rel);
            let dst = join_rel(dst_root, &e.dst_rel);
            // 按可见文件剪切时顶层项可以是深层文件：目标父目录可能还不存在，
            // 同卷改名不会替我们创建它（跨卷复制由 `safe_copy_file` 建）。
            let _ = fs.force_dir(crate::fileops::parent_dir_of(&dst));
            // 执行期护栏：预演之后目标可能冒出来了 —— 与预演同一条口径，不覆盖。
            if fs.attr(&dst).exists {
                report.counts.blocked += 1;
                continue;
            }
            if fs.rename(&src, &dst) {
                report.counts.moved += 1;
                if e.is_dir {
                    report.counts.dirs += 1;
                }
                report.moved_items.push(MovedItem {
                    src_rel: e.src_rel.clone(),
                    dst_rel: e.dst_rel.clone(),
                    is_dir: e.is_dir,
                });
            } else {
                report.ok = false;
                report.counts.failed += 1;
                report.failures.push(Failure::new(
                    e.src_rel.clone(),
                    FailureKind::MoveFailed,
                    crate::Msg::new(crate::lang::keys::ERR_MOVE_FAILED),
                ));
            }
            continue;
        }

        // ---- 跨卷（或复制）：照清单写 ----
        let mut wrote_this = false;
        for e in seg {
            if cancel.is_cancelled() {
                report.cancelled = true;
                break;
            }
            match e.action {
                PasteAction::Blocked => report.counts.blocked += 1,
                PasteAction::TypeConflict => report.counts.conflicts += 1,
                PasteAction::Missing => {
                    report.counts.missing += 1;
                    report.failures.push(Failure::new(
                        e.src_rel.clone(),
                        FailureKind::SourceMissing,
                        crate::Msg::new(crate::lang::keys::ERR_SRC_MISSING),
                    ));
                }
                PasteAction::Move => {}
                PasteAction::Write => {
                    let src = join_rel(src_root, &e.src_rel);
                    let dst = join_rel(dst_root, &e.dst_rel);
                    if e.is_dir {
                        let existed = fs.attr(&dst).exists;
                        if fs.force_dir(&dst) {
                            report.counts.dirs += 1;
                            if !existed {
                                report.created_dirs.push(CreatedDir {
                                    src_rel: e.src_rel.clone(),
                                    dst_rel: e.dst_rel.clone(),
                                });
                            }
                            // 目录建出来也算"写过"：空目录剪切要靠它删源。
                            wrote_this = true;
                        } else {
                            report.ok = false;
                            report.counts.failed += 1;
                            report.failures.push(Failure::new(
                                e.src_rel.clone(),
                                FailureKind::DirFailed,
                                crate::Msg::new(crate::lang::keys::ERR_DIR_FAILED),
                            ));
                        }
                        continue;
                    }

                    // 执行期护栏：目标在预演之后冒出来 → 不覆盖，记 blocked。
                    // 只靠"预演说没有"是不够的：确认框那几秒足够别的程序写文件。
                    let (again, _) = decide_paste(fs, &src, &dst);
                    match again {
                        PasteAction::Write => {}
                        PasteAction::Blocked => {
                            // 执行期才发现（预演之后目标冒出来了）：这条不在预演
                            // 清单里，得单独记一笔，否则执行报告的 blocked 少一项。
                            report.counts.blocked += 1;
                            report.blocked_list.push(e.src_rel.clone());
                            continue;
                        }
                        PasteAction::TypeConflict => {
                            report.counts.conflicts += 1;
                            continue;
                        }
                        PasteAction::Missing => {
                            report.counts.missing += 1;
                            continue;
                        }
                        PasteAction::Move => {}
                    }

                    let base = ProgressBase {
                        bytes_done,
                        files_done,
                        files_total,
                        bytes_total,
                    };
                    // 这次复制会顺手建出哪些目标祖先目录（撤销时要把空壳清掉）。
                    note_missing_ancestors(fs, dst_root, &e.dst_rel, &mut report.created_dirs);
                    let before = report.bytes;
                    let mut on = |done: u64, total: u64| {
                        on_progress(CopyProgress {
                            bytes_done: base.bytes_done + done,
                            bytes_total: base.bytes_total.max(total + base.bytes_done),
                            files_done: base.files_done,
                            files_total: base.files_total,
                            current: String::new(),
                        });
                    };
                    let (outcome, backup) =
                        safe_copy_file(fs, &src, &dst, stamp, cancel, &mut on);
                    match outcome {
                        CopyOutcome::Ok => {
                            report.counts.new += 1;
                            report.bytes += report_size(fs, &src);
                            wrote_this = true;
                            let a = fs.attr(&dst);
                            report.created_files.push(CreatedFile {
                                src_rel: e.src_rel.clone(),
                                dst_rel: e.dst_rel.clone(),
                                size: a.size,
                                mtime: a.mtime,
                            });
                        }
                        // 执行期撞上目标已存在而覆盖：对齐类正常不会走到；
                        // 记下来让整批失去撤销资格（不能假装是新增去删掉它）。
                        CopyOutcome::Overwritten => {
                            report.counts.new += 1;
                            report.bytes += report_size(fs, &src);
                            wrote_this = true;
                            report.overwrote_files.push(e.dst_rel.clone());
                        }
                        CopyOutcome::Cancelled => report.cancelled = true,
                        CopyOutcome::BackupFailed => {
                            report.ok = false;
                            report.counts.failed += 1;
                            report.failures.push(Failure::new(
                                e.src_rel.clone(),
                                FailureKind::BackupFailed,
                                crate::Msg::new(crate::lang::keys::ERR_BACKUP_FAILED),
                            ));
                        }
                        CopyOutcome::CopyFailed => {
                            report.ok = false;
                            report.counts.failed += 1;
                            report.failures.push(Failure::new(
                                e.src_rel.clone(),
                                FailureKind::CopyFailed,
                                crate::Msg::new(crate::lang::keys::ERR_COPY_FAILED),
                            ));
                        }
                        CopyOutcome::RollbackFailed => {
                            report.ok = false;
                            report.counts.failed += 1;
                            let mut f = Failure::new(
                                e.src_rel.clone(),
                                FailureKind::RollbackFailed,
                                crate::Msg::new(crate::lang::keys::ERR_ROLLBACK_FAILED)
                                    .with(backup.clone().unwrap_or_default()),
                            );
                            f.backup = backup.unwrap_or_default();
                            report.failures.push(f);
                        }
                        CopyOutcome::SourceMissing => {
                            report.counts.missing += 1;
                        }
                        CopyOutcome::Skipped | CopyOutcome::TypeConflict => {
                            report.counts.blocked += 1;
                        }
                    }
                    bytes_done += report.bytes.saturating_sub(before);
                    files_done += 1;
                }
            }
            if !report.ok {
                break;
            }
        }

        // ---- 剪切：**这一条确实写盘了**才删源 ----
        if is_cut && wrote_this && !report.cancelled && report.ok {
            let dst_rel = dest.dst_rel(&item.rel);
            cut_delete_source(
                fs,
                src_root,
                dst_root,
                &item.rel,
                &dst_rel,
                item.is_dir,
                &mut report,
            );
        }
        if report.cancelled || !report.ok {
            break;
        }
    }

    if is_cut && !report.cancelled && !prune_dirs.is_empty() {
        report.pruned = prune_empty_dirs(fs, src_root, prune_dirs);
    }
    report
}

/// 清理**因此变空**的文件夹：按路径深度从深到浅尝试 `remove_dir`。
///
/// `remove_dir` 按 `OpFs` 的契约只删空目录（非空返回 `false`），
/// 所以隐藏的同名文件、没删掉的文件都会让它自然失败，不需要在这里重新判断。
fn prune_empty_dirs(fs: &dyn OpFs, root: &str, dirs: &[String]) -> usize {
    let depth = |s: &str| s.matches('/').count();
    let mut sorted: Vec<&String> = dirs.iter().filter(|d| !d.is_empty()).collect();
    sorted.sort_by(|a, b| depth(b).cmp(&depth(a)).then_with(|| a.cmp(b)));
    sorted.dedup();
    let mut n = 0usize;
    for rel in sorted {
        let path = join_rel(root, rel);
        if fs.attr(&path).is_dir && fs.remove_dir(&path) {
            n += 1;
        }
    }
    n
}

/// 进度记账的上下文。单独成结构而不是四个参数：调用点会变成一串没人读得懂的数字。
#[derive(Clone, Copy)]
struct ProgressBase {
    bytes_done: u64,
    files_done: usize,
    files_total: usize,
    bytes_total: u64,
}

fn report_size(fs: &dyn OpFs, path: &str) -> u64 {
    fs.attr(path).size
}

/// 源目录是不是**整棵**都真的落到目标了：逐文件比"存在 + 大小"，子目录递归比。
///
/// 为什么不能只查"目标目录在不在"：跨卷复制遇到"目标已有、按口径不写"的条目时
/// 会跳过（记 blocked，不算失败），此时目标目录照样存在，但里面缺那些被跳过的文件。
/// 只看目录在不在就删源，等于把没搬过去的文件连同源一起丢掉——搭档 2026-10-16
/// 实测到的就是这一幕："粘贴没成功，原文件却被删除了"。
///
/// 剪切是全流程里唯一会**销毁**数据的一步，所以这一关必须逐个文件比。
fn tree_fully_copied(fs: &dyn OpFs, src_root: &str, src_rel: &str, dst_root: &str, dst_rel: &str) -> bool {
    if !fs.attr(&join_rel(dst_root, dst_rel)).is_dir {
        return false;
    }
    for (name, is_dir) in fs.list(&join_rel(src_root, src_rel)) {
        let s_child = format!("{src_rel}/{name}");
        let d_child = format!("{dst_rel}/{name}");
        if is_dir {
            if !tree_fully_copied(fs, src_root, &s_child, dst_root, &d_child) {
                return false;
            }
        } else {
            let s = fs.attr(&join_rel(src_root, &s_child));
            let d = fs.attr(&join_rel(dst_root, &d_child));
            // 比**大小 + 时间戳**，不只比大小：被挡住的目标文件与源恰好同样大小
            // 的情形真实存在（改一个字不改长度），只比大小就会把它当成"已复制"
            // 而删掉源——那一份内容就真的没了。复制成功时时间戳会被同步成源的
            // （`safe_copy_file` 第 4 步），所以正常路径这里必然通过。
            // 时间戳对不上时的后果是"源不删"，方向保守：数据一份不少。
            if !d.exists || d.size != s.size || d.mtime != s.mtime {
                return false;
            }
        }
    }
    true
}

/// 自底向上删一棵树。失败即停（剩下的留在盘上，由报告带出去）。
fn remove_tree(fs: &dyn OpFs, path: &str) -> bool {
    let mut ok = true;
    for (name, is_dir) in fs.list(path) {
        let child = format!("{path}/{name}");
        if is_dir {
            if !remove_tree(fs, &child) {
                ok = false;
            }
        } else if !fs.remove_file(&child) {
            ok = false;
        }
    }
    ok && fs.remove_dir(path)
}

/// 移动（剪切粘贴）的第二步：确认目标已就位之后，把源删掉。
///
/// 校验不过**绝不删源**：此时数据一份都不少（目标有新副本、源还在原处），
/// 用户自己删一下就行——比替他删掉安全。
fn cut_delete_source(
    fs: &dyn OpFs,
    src_root: &str,
    dst_root: &str,
    src_rel: &str,
    dst_rel: &str,
    is_dir: bool,
    report: &mut PasteReport,
) {
    if is_dir {
        if !tree_fully_copied(fs, src_root, src_rel, dst_root, dst_rel) {
            report.ok = false;
            report.sources_kept.push(src_rel.to_string());
            report.failures.push(Failure::new(
                src_rel,
                FailureKind::SourceKept,
                crate::Msg::new(crate::lang::keys::ERR_CUT_DIR_INCOMPLETE),
            ));
            return;
        }
        if !remove_tree(fs, &join_rel(src_root, src_rel)) {
            report.ok = false;
            report.sources_kept.push(src_rel.to_string());
            report.failures.push(Failure::new(
                src_rel,
                FailureKind::SourceKept,
                crate::Msg::new(crate::lang::keys::ERR_CUT_DIR_KEPT),
            ));
        }
        return;
    }

    let src = join_rel(src_root, src_rel);
    let dst = join_rel(dst_root, dst_rel);
    let s = fs.attr(&src);
    let d = fs.attr(&dst);
    if !d.exists || d.size != s.size || d.mtime != s.mtime {
        report.ok = false;
        report.sources_kept.push(src_rel.to_string());
        report.failures.push(Failure::new(
            src_rel,
            FailureKind::SourceKept,
            crate::Msg::new(crate::lang::keys::ERR_CUT_MISMATCH),
        ));
        return;
    }
    if !fs.remove_file(&src) {
        report.ok = false;
        report.sources_kept.push(src_rel.to_string());
        report.failures.push(Failure::new(
            src_rel,
            FailureKind::SourceKept,
            crate::Msg::new(crate::lang::keys::ERR_CUT_FILE_KEPT),
        ));
    }
}

// ---------------------------------------------------------------- 删除

/// 删除方式。三档，与「放回收站优先」复选框 × 磁盘支不支持的所有组合对应。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeleteMode {
    /// 用户勾了「放回收站优先」（默认）：不支持回收站就**停下来问**，绝不自己降级。
    #[default]
    Recycle,
    /// 用户没勾：直接删（进不进回收站是系统自己的事）。
    Permanent,
    /// 用户已经在「回收站不可用」里拍过板：支持的照常进回收站，不支持的就强删。
    RecycleElsePermanent,
}

impl DeleteMode {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Recycle => "recycle",
            Self::Permanent => "permanent",
            Self::RecycleElsePermanent => "recycle_else_permanent",
        }
    }

    /// 配置值（`file_ops.delete_mode`）→ 删除方式；不认识的写法退回最保守的 `Recycle`。
    pub fn from_config(raw: &str) -> Self {
        match raw {
            "permanent" => Self::Permanent,
            "recycle_else_permanent" => Self::RecycleElsePermanent,
            _ => Self::Recycle,
        }
    }
}

/// 单个条目的删除结局。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteOutcome {
    Recycled,
    /// 永久删掉了：用户显式选的，或系统移回收站失败后盘上已经没了（木已成舟）。
    Purged,
    /// 位置不支持回收站，用户拍板"强制删除"，已删掉。
    Forced,
    /// 回收站不可用 —— **盘上什么都没动**，交界面去问。
    RecycleUnavailable(RecycleReason),
    Missing,
    Failed,
}

/// 一次删除的汇总。确认框、日志、判据都读它。
///
/// ⚠ `files` / `dirs` / `bytes` 只统计**真的删掉了**的条目——被挡下的不计入。
/// 确认框说"共 5 个文件 12.3 MB"，删完的日志必须还是这个数，否则用户没法对账。
#[derive(Debug, Clone, Default)]
pub struct DeleteReport {
    pub ok: bool,
    /// 用户取消。**不是失败**，界面按这个标记说话（不再拿一句"已取消"去比）。
    pub cancelled: bool,
    pub recycled: usize,
    pub purged: usize,
    pub forced: usize,
    pub missing: usize,
    pub failed: usize,
    /// 命中根守卫而**主动跳过**的条目数——不是失败：这是我们按规则不删。
    pub guarded: usize,
    pub files: usize,
    pub dirs: usize,
    pub bytes: u64,
    /// 最近一次"回收站不可用"的原因（交界面翻译）。
    pub reason: Option<RecycleReason>,
    pub failures: Vec<Failure>,
    pub guarded_list: Vec<String>,
    /// 预演时逐条的体量（确认框用它列清单）。
    pub items: Vec<DeleteItem>,
    /// 删除后**因此变空**而被清理掉的文件夹数（按可见文件操作后的收尾）。
    pub pruned: usize,
    /// 成功移入回收站的条目凭据（能撤销的只有这些；与 `recycled` 对账）。
    pub receipts: Vec<RecycleReceipt>,
    /// 中止时的结论（键 + 参数）。
    pub last_error: Option<crate::Msg>,
}

impl DeleteReport {
    fn empty_ok() -> Self {
        Self {
            ok: true,
            ..Default::default()
        }
    }

    /// 有位置不支持回收站 → 界面必须停下来问用户。
    pub fn needs_ask(&self) -> bool {
        self.reason.is_some()
    }
}

/// 一个条目的体量：`(文件数, 目录数含自己, 字节)`。路径不存在时三个都是 0。
pub fn measure_path(fs: &dyn OpFs, path: &str, is_dir: bool) -> (usize, usize, u64) {
    measure_path_cancellable(fs, path, is_dir, None).unwrap_or((0, 0, 0))
}

/// 递归量体量（只读）；返回 `None` = 中途被取消。
fn measure_path_cancellable(
    fs: &dyn OpFs,
    path: &str,
    is_dir: bool,
    cancel: Option<&CancelToken>,
) -> Option<(usize, usize, u64)> {
    if stop_requested(cancel) {
        return None;
    }
    let attr = fs.attr(path);
    if !attr.exists {
        return Some((0, 0, 0));
    }
    if !is_dir {
        return Some((1, 0, attr.size));
    }
    let (mut files, mut dirs, mut bytes) = (0, 1, 0);
    for (name, child_is_dir) in fs.list(path) {
        if stop_requested(cancel) {
            return None;
        }
        let (f, d, b) = measure_path_cancellable(
            fs,
            &format!("{path}/{name}"),
            child_is_dir,
            cancel,
        )?;
        files += f;
        dirs += d;
        bytes += b;
    }
    Some((files, dirs, bytes))
}

/// 确认框里逐条列出来的一项（"• backup\（含 3 个文件）"）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteItem {
    pub rel: String,
    pub is_dir: bool,
    pub files: usize,
    pub dirs: usize,
    pub bytes: u64,
    /// 盘上已经没有了（确认框把它单列一行，不占"要删多少"的账）。
    pub missing: bool,
}

/// 预演：只读，不碰盘。`items` 必须**同侧**（单侧铁律），`root` 是那一侧的根。
///
/// `plan.items` 带每项自己的体量——确认框逐条列出来时要它，不能只报总数：
/// 用户要看清"这一批具体是哪些"，才知道自己有没有选错。
pub fn plan_delete(fs: &dyn OpFs, root: &str, items: &[RowRef]) -> DeleteReport {
    plan_delete_cancellable(fs, root, items, None).expect("无取消旗的预演不会取消")
}

/// 带取消的删除预演（O-04）：与 [`plan_delete`] 同一条判定；`cancel` 立旗后
/// 递归量体量会尽快停并返回 `None`（大子树预演可放后台、可取消）。
pub fn plan_delete_cancellable(
    fs: &dyn OpFs,
    root: &str,
    items: &[RowRef],
    cancel: Option<&CancelToken>,
) -> Option<DeleteReport> {
    let mut plan = DeleteReport::empty_ok();
    if root.trim().is_empty() {
        plan.ok = false;
        plan.last_error = Some(crate::Msg::new(crate::lang::keys::ERR_NO_DIR));
        return Some(plan);
    }
    for item in items {
        if item.rel.is_empty() {
            continue;
        }
        if stop_requested(cancel) {
            return None;
        }
        let (f, d, b) =
            measure_path_cancellable(fs, &join_rel(root, &item.rel), item.is_dir, cancel)?;
        let missing = f == 0 && d == 0;
        if missing {
            plan.missing += 1;
        } else {
            plan.files += f;
            plan.dirs += d;
            plan.bytes += b;
        }
        plan.items.push(DeleteItem {
            rel: item.rel.clone(),
            is_dir: item.is_dir,
            files: f,
            dirs: d,
            bytes: b,
            missing,
        });
    }
    if stop_requested(cancel) {
        return None;
    }
    Some(plan)
}

/// 永久删除一个条目（文件或整棵目录树）。
fn purge_path(fs: &dyn OpFs, path: &str, is_dir: bool) -> bool {
    if !is_dir {
        return fs.remove_file(path);
    }
    remove_tree(fs, path)
}

/// 删除一个条目。三档模式的全部差别都在这一个函数里（旧栈 `DeleteEntry` 同形）。
///
/// 「放回收站优先」承诺的是**优先、不是保证**（搭档 2026-10-06）：
/// 移不成时如果盘上已经没了就算木已成舟；还在盘上就交回去问用户。
fn delete_one(
    fs: &dyn OpFs,
    path: &str,
    is_dir: bool,
    mode: DeleteMode,
) -> (DeleteOutcome, Option<RecycleReceipt>) {
    if !fs.attr(path).exists {
        return (DeleteOutcome::Missing, None);
    }
    if mode == DeleteMode::Permanent {
        return (
            if purge_path(fs, path, is_dir) {
                DeleteOutcome::Purged
            } else {
                DeleteOutcome::Failed
            },
            None,
        );
    }
    let (rec, receipt) = fs.recycle_with_receipt(path);
    match rec {
        RecycleOutcome::Recycled => (DeleteOutcome::Recycled, receipt),
        RecycleOutcome::Unavailable(reason) => {
            if mode == DeleteMode::RecycleElsePermanent {
                return (
                    if purge_path(fs, path, is_dir) {
                        DeleteOutcome::Forced
                    } else {
                        DeleteOutcome::Failed
                    },
                    None,
                );
            }
            (DeleteOutcome::RecycleUnavailable(reason), None)
        }
        RecycleOutcome::Failed => {
            if !fs.attr(path).exists {
                // 系统已经删掉了（只是没进回收站）：木已成舟，照实记。
                return (DeleteOutcome::Purged, None);
            }
            if mode == DeleteMode::RecycleElsePermanent {
                return (
                    if purge_path(fs, path, is_dir) {
                        DeleteOutcome::Forced
                    } else {
                        DeleteOutcome::Failed
                    },
                    None,
                );
            }
            (
                DeleteOutcome::RecycleUnavailable(RecycleReason::UnknownVolume),
                None,
            )
        }
    }
}

/// 执行删除。逐个条目独立判定，一个失败不影响其余。
///
/// `roots` 是两侧的比较根（`(左, 右)`）：**根守卫**要它——删除集里任何条目只要
/// 覆盖到任一侧的比较根，一律跳过。推导期界面已经拦过一次，这里是写盘口上的
/// 兜底：不论谁绕过界面直接调本函数，根都删不掉。
pub fn execute_delete(
    fs: &dyn OpFs,
    roots: (&str, &str),
    root: &str,
    items: &[RowRef],
    mode: DeleteMode,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(CopyProgress),
) -> DeleteReport {
    execute_delete_with_prune(
        fs, roots, root, items, &[], mode, cancel, on_progress,
    )
}

/// 同 [`execute_delete`]，另带**删除后要清理的空文件夹候选**（相对 `root` 的目录 rel）。
///
/// 用 `remove_dir` 只删真正空的目录，非空（含被视图过滤器隐藏的相同文件）自然失败；
/// 按深到浅逐个尝试，不会因隐藏文件还在而误删父目录。
#[allow(clippy::too_many_arguments)]
pub fn execute_delete_with_prune(
    fs: &dyn OpFs,
    roots: (&str, &str),
    root: &str,
    items: &[RowRef],
    prune_dirs: &[String],
    mode: DeleteMode,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(CopyProgress),
) -> DeleteReport {
    let mut report = DeleteReport::empty_ok();
    if root.trim().is_empty() {
        report.ok = false;
        report.last_error = Some(crate::Msg::new(crate::lang::keys::ERR_NO_DIR));
        return report;
    }

    // 进度分母：先量一遍（只读）。取消时停在半路，分母不变——用户看到的是
    // "这批本来有多少件"，不是"到取消为止有多少件"。
    let total_files: usize = items
        .iter()
        .filter(|i| !i.rel.is_empty())
        .map(|i| measure_path(fs, &join_rel(root, &i.rel), i.is_dir).0)
        .sum();
    let total_dirs: usize = items
        .iter()
        .filter(|i| !i.rel.is_empty())
        .map(|i| measure_path(fs, &join_rel(root, &i.rel), i.is_dir).1)
        .sum();
    let mut done = 0usize;

    for item in items {
        if item.rel.is_empty() {
            continue;
        }
        if cancel.is_cancelled() {
            report.ok = false;
            // 取消不是失败：标记走 `cancelled`，界面不再去比一句"已取消"。
            report.cancelled = true;
            break;
        }
        let path = join_rel(root, &item.rel);

        // 根守卫（03-§5.3 第四点）。左右根嵌套时只有落到盘上绝对路径才判得出来。
        if path_covers(&path, roots.0) || path_covers(&path, roots.1) {
            report.guarded += 1;
            report.guarded_list.push(item.rel.clone());
            continue;
        }

        let (f, d, b) = measure_path(fs, &path, item.is_dir);
        let (outcome, receipt) = delete_one(fs, &path, item.is_dir, mode);
        match outcome {
            DeleteOutcome::Recycled => {
                report.recycled += 1;
                report.files += f;
                report.dirs += d;
                report.bytes += b;
                if let Some(mut rcpt) = receipt {
                    rcpt.rel = item.rel.clone();
                    report.receipts.push(rcpt);
                }
            }
            DeleteOutcome::Purged => {
                report.purged += 1;
                report.files += f;
                report.dirs += d;
                report.bytes += b;
            }
            DeleteOutcome::Forced => {
                report.forced += 1;
                report.files += f;
                report.dirs += d;
                report.bytes += b;
            }
            DeleteOutcome::Missing => report.missing += 1,
            DeleteOutcome::RecycleUnavailable(reason) => {
                report.failed += 1;
                // 只留第一个原因：同一批里同样的原因重复说不增加信息。
                if report.reason.is_none() {
                    report.reason = Some(reason);
                }
                report.failures.push(Failure::new(
                    item.rel.clone(),
                    FailureKind::RecycleUnavailable,
                    crate::Msg::new(crate::lang::keys::ERR_RECYCLE_UNAVAILABLE),
                ));
            }
            DeleteOutcome::Failed => {
                report.failed += 1;
                report.failures.push(Failure::new(
                    item.rel.clone(),
                    FailureKind::DeleteFailed,
                    crate::Msg::new(crate::lang::keys::ERR_DELETE_FAILED),
                ));
            }
        }
        done += f + d;
        on_progress(CopyProgress {
            bytes_done: 0,
            bytes_total: 0,
            files_done: done.min(total_files + total_dirs),
            files_total: total_files + total_dirs,
            current: item.rel.clone(),
        });
    }

    if !report.cancelled {
        report.ok = report.failed == 0;
        if !prune_dirs.is_empty() {
            report.pruned = prune_empty_dirs(fs, root, prune_dirs);
        }
    }
    report
}

// ---------------------------------------------------------------- 重命名

/// 名字里"主名"的长度（**字符数**）：扩展名之前那一段。
///
/// 界面用它决定重命名时光标停在哪：F2 十有八九是改主名，扩展名不动，
/// 光标落在末尾等于每次都得先按几个左键。
///
/// 返回 `None` = 该停在末尾。三种情况：
///
/// - 没有点（`README`）；
/// - 点开头（`.gitignore`——那是整个名字，不是扩展名）；
/// - 点结尾（`a.`，Windows 会把这个点吃掉，主名就是全长）。
///
/// 有多个点取**最后一个**（`a.tar.gz` → 光标在 `.gz` 之前），与资源管理器一致。
pub fn stem_chars(name: &str) -> Option<usize> {
    let chars: Vec<char> = name.chars().collect();
    let dot = chars.iter().rposition(|c| *c == '.')?;
    if dot == 0 || dot + 1 >= chars.len() {
        return None;
    }
    Some(dot)
}

/// 名字合法性（三条拒线里的第三条）。返回**键 + 参数**，句子在语言包里。
///
/// 拦四类：空 / `.` `..` / 非法字符 / **结尾是点**（Windows 会把它静默吃掉，
/// 不拦就会"改了名却和用户敲的不一样"）。
pub fn name_problem(name: &str) -> Option<crate::Msg> {
    let s = name.trim();
    if s.is_empty() {
        return Some(crate::Msg::new(crate::lang::keys::ERR_RENAME_EMPTY));
    }
    if s == "." || s == ".." {
        return Some(crate::Msg::new(crate::lang::keys::ERR_RENAME_DOTS));
    }
    for ch in s.chars() {
        if matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
            return Some(
                crate::Msg::new(crate::lang::keys::ERR_RENAME_BAD_CHAR).with(ch.to_string()),
            );
        }
    }
    if s.ends_with('.') {
        return Some(crate::Msg::new(crate::lang::keys::ERR_RENAME_TRAILING_DOT));
    }
    None
}

/// 一次重命名的预演结果：问用户之前算清，执行时不再做判定。
#[derive(Debug, Clone, Default)]
pub struct RenamePlan {
    pub ok: bool,
    /// 原 rel（`/` 分隔）。
    pub rel: String,
    /// 改完之后的 rel —— 局部刷新拿它认回这一行。
    pub new_rel: String,
    pub name: String,
    pub new_name: String,
    pub is_dir: bool,
    /// 失败原因：**键 + 参数**（界面译成句子），不改写、不吞。
    pub last_error: Option<crate::Msg>,
}

/// 预演：校验新名 → 算目标路径 → 与磁盘核对（源在不在、目标被占没有）。
/// **只读**，一个字节都不改。
pub fn plan_rename(
    fs: &dyn OpFs,
    root: &str,
    rel: &str,
    is_dir: bool,
    new_name: &str,
) -> RenamePlan {
    let mut plan = RenamePlan {
        rel: rel.to_string(),
        name: name_of(rel).to_string(),
        new_name: new_name.trim().to_string(),
        is_dir,
        ..Default::default()
    };
    if rel.is_empty() {
        plan.last_error = Some(crate::Msg::new(crate::lang::keys::ERR_RENAME_ROOT));
        return plan;
    }
    if root.trim().is_empty() {
        plan.last_error = Some(crate::Msg::new(crate::lang::keys::ERR_NO_DIR));
        return plan;
    }
    if let Some(why) = name_problem(new_name) {
        plan.last_error = Some(why);
        return plan;
    }

    // ① 换了等于没换。**区分大小写**地比：只改大小写是允许的（对齐时常用）。
    if plan.new_name == plan.name {
        plan.last_error = Some(
            crate::Msg::new(crate::lang::keys::ERR_RENAME_SAME).with(plan.name.clone()),
        );
        return plan;
    }

    let parent = parent_rel(rel);
    plan.new_rel = if parent.is_empty() {
        plan.new_name.clone()
    } else {
        format!("{parent}/{}", plan.new_name)
    };

    let old_path = join_rel(root, rel);
    let new_path = join_rel(root, &plan.new_rel);
    if !fs.attr(&old_path).exists {
        plan.last_error = Some(
            crate::Msg::new(crate::lang::keys::ERR_RENAME_GONE).with(old_path.clone()),
        );
        return plan;
    }

    // ② 目标被占 → 拒绝，**绝不覆盖**：对齐场景下几乎总是误操作。
    // 只改大小写时新旧是同一个文件的两种写法（Windows 不区分大小写，
    // `attr` 照样说 exists），必须放过，否则大小写永远改不成。
    if !old_path.eq_ignore_ascii_case(&new_path) && fs.attr(&new_path).exists {
        plan.last_error = Some(if fs.attr(&new_path).is_dir {
            crate::Msg::new(crate::lang::keys::ERR_RENAME_DIR_EXISTS).with(plan.new_name.clone())
        } else {
            crate::Msg::new(crate::lang::keys::ERR_RENAME_FILE_EXISTS).with(plan.new_name.clone())
        });
        return plan;
    }

    plan.ok = true;
    plan
}

/// 执行：一次改名（同目录改名 = 同卷原子操作，不写字节、不留副本）。
pub fn execute_rename(fs: &dyn OpFs, root: &str, plan: &mut RenamePlan) -> bool {
    if !plan.ok || root.trim().is_empty() {
        return false;
    }
    let old_path = join_rel(root, &plan.rel);
    let new_path = join_rel(root, &plan.new_rel);
    if fs.rename(&old_path, &new_path) {
        return true;
    }
    plan.last_error = Some(
        crate::Msg::new(crate::lang::keys::ERR_RENAME_FAILED)
            .with(plan.name.clone())
            .with(plan.new_name.clone()),
    );
    false
}

// ---------------------------------------------------------------- 小工具

/// 去掉冗余子项：父目录已整棵包含的子项不再单独搬。
///
/// 与同步类同名函数**各留一份**：那边的输入是同侧整批、这边是剪贴板内容，
/// 将来一边要改口径（比如对齐类要保留父子关系用于高亮）不会牵动另一边。
fn dedupe(items: &[RowRef]) -> Vec<RowRef> {
    let mut sorted: Vec<RowRef> = items.iter().filter(|i| !i.rel.is_empty()).cloned().collect();
    sorted.sort_by(|a, b| a.rel.cmp(&b.rel));
    let mut keep: Vec<RowRef> = Vec::with_capacity(sorted.len());
    for it in sorted {
        let redundant = keep.iter().any(|k| {
            k.is_dir && it.rel.len() > k.rel.len() && it.rel.starts_with(&k.rel)
                && it.rel.as_bytes()[k.rel.len()] == b'/'
        });
        if !redundant {
            keep.push(it);
        }
    }
    keep
}

/// 剪贴板装填前的规范化：去掉冗余子项 + 丢掉空 rel。
pub fn normalize_clip_items(items: &[RowRef]) -> Vec<RowRef> {
    dedupe(items)
}

#[cfg(test)]
mod tests;
