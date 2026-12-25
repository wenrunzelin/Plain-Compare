//! 操作的**公共词汇**：要搬的一项、进度快照、一条失败。
//!
//! 这些是"两类操作都要说的同一件事"，不含任何判据：
//!
//! - [`RowRef`]：一个顶层条目（`rel` + 是不是目录）。同步类与对齐类都要它，
//!   旧栈同样放在地基里（`FileOps.Types.TRowRef`）；
//! - [`CopyProgress`]：进度窗读的那三个量。粘贴也要显示同一个进度窗，
//!   结构不同的话界面得为两种进度各写一套；
//! - [`Failure`] / [`FailureKind`]：一条失败怎么分类。分类**结构化**，
//!   界面按 `kind` 分流（回滚失败要单独弹高危窗），不靠文案抠字。
//!
//! 放这里而不是各自的驱动里：两边都用 → 放下面，谁也不引用谁。

/// 要操作的一个顶层条目。`rel` 是**该条目所在侧**的相对路径（`/` 分隔）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowRef {
    pub rel: String,
    pub is_dir: bool,
}

impl RowRef {
    pub fn file(rel: impl Into<String>) -> Self {
        Self {
            rel: rel.into(),
            is_dir: false,
        }
    }

    pub fn dir(rel: impl Into<String>) -> Self {
        Self {
            rel: rel.into(),
            is_dir: true,
        }
    }
}

/// 执行中的进度快照。**一分钱不多、一分钱不少**：旧栈进度窗显示的就是这几个量。
///
/// 为什么不能只给字节（早先就是只给字节，界面只剩一根进度条）：
///
/// - 用户要看得见"正在搬哪一个"——一个大文件搬十秒而进度条不动时，
///   没有文件名就分不清"卡住了"还是"在写大文件"；
/// - `文件 i / n` 是"这批还有多少件"的口径，与字节百分比互补：
///   很多小文件时字节数几乎不动，件数才在走。
#[derive(Debug, Clone, Default)]
pub struct CopyProgress {
    /// 已写字节（含之前那些文件）。
    pub bytes_done: u64,
    /// 要写的总字节（预演的 `bytes`，只算真要写的项）。
    pub bytes_total: u64,
    /// 已完成文件数。
    pub files_done: usize,
    /// 要写的文件总数（新建 + 覆盖）。
    pub files_total: usize,
    /// 正在写的那个文件的源 rel。
    pub current: String,
}

/// 一条失败怎么分类。**结构化字段，不是文案里的字眼**：界面按它分流，
/// 判定走 `report.rollback_failed > 0`（不是去 `reason` 里抠字）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    BackupFailed,
    CopyFailed,
    RollbackFailed,
    SourceMissing,
    DirFailed,
    /// 同卷移动（改名）失败。源保持不动。
    MoveFailed,
    /// 删除失败（永久删除没删成）。
    DeleteFailed,
    /// 回收站不可用 —— **盘上什么都没动**，要问用户。
    RecycleUnavailable,
    /// 复制到了目标，但源没删掉（切削的收尾）。**数据一份不少**。
    SourceKept,
    /// 撤销（逆操作）没做成。只用于 `UndoReport`。
    UndoFailed,
}

impl FailureKind {
    pub const fn key(self) -> &'static str {
        match self {
            Self::BackupFailed => "backup_failed",
            Self::CopyFailed => "copy_failed",
            Self::RollbackFailed => "rollback_failed",
            Self::SourceMissing => "source_missing",
            Self::DirFailed => "dir_failed",
            Self::MoveFailed => "move_failed",
            Self::DeleteFailed => "delete_failed",
            Self::RecycleUnavailable => "recycle_unavailable",
            Self::SourceKept => "source_kept",
            Self::UndoFailed => "undo_failed",
        }
    }
}

/// 一条失败。`backup` 只在 `RollbackFailed` 时有意义——那是"原文件现在叫什么名字"。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub rel: String,
    pub kind: FailureKind,
    /// 为什么失败：**键 + 参数**，不是句子（护栏 G-6）。界面用 `i18n.m(&reason)` 说。
    pub reason: crate::Msg,
    pub backup: String,
}

impl Failure {
    pub fn new(rel: impl Into<String>, kind: FailureKind, reason: crate::Msg) -> Self {
        Self {
            rel: rel.into(),
            kind,
            reason,
            backup: String::new(),
        }
    }
}

// ---------------------------------------------------------------- 撤销凭据（公共词汇）

/// 一次成功操作新建的文件：源、目标、写入后的体量。
///
/// 撤销「复制新增」时用它校验两件事：副本没被改过（`size + mtime`），
/// 以及原文件还在（`src_root + src_rel`）。只记事实，不含判据。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CreatedFile {
    pub src_rel: String,
    pub dst_rel: String,
    pub size: u64,
    pub mtime: i64,
}

/// 本次操作新建的目录（目标侧原来不存在）。
///
/// `src_rel` 非空 = 对应源侧同一条目录（剪切类撤销要把它建回去）；
/// 为空 = 只是目标的容器祖先（例如粘贴到新目录时顺手建出来的），撤销只删目标侧。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CreatedDir {
    pub src_rel: String,
    pub dst_rel: String,
}

/// 同卷剪切/移动的顶层条目（撤销＝改名回去）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MovedItem {
    pub src_rel: String,
    pub dst_rel: String,
    pub is_dir: bool,
}

/// 把 `dst_rel` 的缺失祖先目录按**由浅到深**记进 `created`（只记盘上此刻不存在的）。
///
/// 复制一个 `deep/nest/x.txt` 时，`deep`、`deep/nest` 可能在执行前并不存在、
/// 由写盘流程顺手建出来；不记下来，撤销删完文件会留下空壳目录。
pub fn note_missing_ancestors(
    fs: &dyn crate::fileops::OpFs,
    dst_root: &str,
    dst_rel: &str,
    created: &mut Vec<CreatedDir>,
) {
    let parts: Vec<&str> = dst_rel.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() <= 1 {
        return;
    }
    let mut anc = String::new();
    for seg in &parts[..parts.len() - 1] {
        if !anc.is_empty() {
            anc.push('/');
        }
        anc.push_str(seg);
        let path = crate::fileops::join_rel(dst_root, &anc);
        if !fs.attr(&path).exists && !created.iter().any(|d| d.dst_rel == anc) {
            created.push(CreatedDir {
                src_rel: String::new(),
                dst_rel: anc.clone(),
            });
        }
    }
}
