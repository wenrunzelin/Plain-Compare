//! 地基类型：条目属性、写盘错误、以及平台要实现的写盘接口。
//!
//! 为什么 core 定接口、platform 实现（`StandardOpFs`）：core 的红线是不碰 Win32，
//! 而判据又必须能在内存假文件系统上穷举（备份失败、回滚也失败、取消）——
//! 真磁盘造不出"改名失败"这种局面。

use crate::cancel::CancelToken;

/// 一个路径的当前事实。**全部字段一次取齐**：分几次取会在并发改动下互相矛盾
/// （判"存在"时有、判"是目录"时没了）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EntryAttr {
    pub exists: bool,
    pub is_dir: bool,
    pub size: u64,
    /// 修改时间（UTC 秒）。取不到按 0——判"谁新"时 0 会被判成更旧，
    /// 方向是保守的（不会误覆盖）。
    pub mtime: i64,
    pub read_only: bool,
}

impl EntryAttr {
    /// 存在的普通文件。
    pub const fn is_file(&self) -> bool {
        self.exists && !self.is_dir
    }
}

/// 一次写盘动作怎么结束的。
///
/// F2-8：`Io` 不再扛裸字符串，改扛结构化的 [`crate::IoCause`]（稳定分类 + 技术细节；
/// `std::error::Error::source` 指向它），编号与文案键见 [`crate::AppError`]。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyError {
    /// 用户取消。半成品已清掉。
    Cancelled,
    /// 系统错误（分类在 `IoCause::kind`，细节在 `detail`；界面走 `err.io` + 细节参数）。
    Io(crate::IoCause),
}

impl CopyError {
    pub const fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }
}

impl std::fmt::Display for CopyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = crate::AppError::code(self);
        match self {
            Self::Cancelled => write!(f, "{code}"),
            Self::Io(c) => write!(f, "{code} {}", c.technical()),
        }
    }
}

impl std::error::Error for CopyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(c) => Some(c),
            Self::Cancelled => None,
        }
    }
}

impl crate::AppError for CopyError {
    fn code(&self) -> &'static str {
        match self {
            Self::Cancelled => "PC-E211",
            Self::Io(_) => "PC-E212",
        }
    }

    fn message_key(&self) -> &'static str {
        match self {
            Self::Cancelled => crate::lang::keys::ERR_CANCELLED,
            Self::Io(_) => crate::lang::keys::ERR_IO,
        }
    }

    fn args(&self) -> Vec<String> {
        match self {
            Self::Cancelled => Vec::new(),
            // `err.io = {0}`：参数是技术细节（OS 原话），不是文案。
            Self::Io(c) => vec![c.detail.clone()],
        }
    }
}

/// 一次「移入回收站」留下的可还原凭据（凭什么把它找回来）。
///
/// 字段由平台层填：`original` 是删除那一刻的绝对路径；`info` / `data` 是平台
/// 自己的定位信息（真盘是 `$I` / `$R` 两个条目的路径；假盘是内部 key）。
/// core 只保管、核对、交回给同一个 `OpFs` 实现去还原，不解释字段内容。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RecycleReceipt {
    /// 相对所属比较根的路径（由 core 填；界面/日志用）。
    pub rel: String,
    /// 删除那一刻的绝对路径。
    pub original: String,
    /// 平台凭据：回收站信息条目。
    pub info: String,
    /// 平台凭据：回收站数据条目。
    pub data: String,
}

/// 回收站不可用的原因码。**platform 只回码、文案在语言包里**
/// （与 03-§5 的"分层"同口径：core 不该知道中文，也不该知道盘符）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecycleReason {
    /// 路径为空 / 取不到卷。
    NoPath,
    /// 网络驱动器（UNC 或映射的网络盘）：没有回收站。
    NetworkDrive,
    /// 可移动介质（U 盘 / 移动硬盘）：默认不进回收站。
    Removable,
    /// 光驱等只读介质。
    Cdrom,
    /// 认不出是什么卷。
    UnknownVolume,
}

impl RecycleReason {
    /// 稳定短名（日志与判据读它，不读中文）。
    pub const fn key(self) -> &'static str {
        match self {
            Self::NoPath => "no_path",
            Self::NetworkDrive => "network_drive",
            Self::Removable => "removable",
            Self::Cdrom => "cdrom",
            Self::UnknownVolume => "unknown_volume",
        }
    }

    // 早先这里还有个 `word()`，直接回一句中文——**没有一个消费者**
    // （界面那句"回收站不可用，未删除"走的是公共键），却实打实地把中文漏进了 core。
    // 现在只留 `key()`：要解释原因时由界面自己拿键去查，句子在语言包里。
}

/// 把一个路径交给回收站的结果。
///
/// `Unavailable` 与 `Failed` **必须分开**：前者是"这个位置根本没有回收站"，
/// 后者是"有这个设施但这次没成"（被占用 / 权限 / 文件太大放不下）。
/// 对用户是同一句"没删成、要不要强制删除"，但日志与判据要能分开查。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecycleOutcome {
    /// 已移入回收站。
    Recycled,
    /// 这个位置不支持回收站，**盘上什么都没动**，要问用户。
    Unavailable(RecycleReason),
    /// 试过但没成，路径还在。
    Failed,
}

/// 写盘接口（机制层）。**每个方法都只做动作，不做判断**：
///
/// - 不判"要不要覆盖"——那是驱动的事；
/// - 不判"是不是只读"——`set_writable` 只负责设，判由调用方用 `attr` 做；
/// - 失败一律返回 `false` / `Err`，由驱动决定是中止、跳过还是回滚。
///
/// 返回 `bool` 而不是 `Result`：调用方对"为什么失败"只关心一件事——要不要回滚，
/// 而具体原因由平台写日志。`copy_file` 例外，它要区分"取消"与"系统错误"：
/// 取消不算失败（界面显示"已取消"，不弹错误框）。
pub trait OpFs {
    /// 取事实（一次取齐）。
    fn attr(&self, path: &str) -> EntryAttr;

    /// 列一层子项：`(名字, 是不是目录)`。读不了返回空表。
    fn list(&self, dir: &str) -> Vec<(String, bool)>;

    /// 分块复制，可取消、可报进度。失败/取消时目标不留半成品。
    fn copy_file(
        &self,
        src: &str,
        dst: &str,
        cancel: &CancelToken,
        on_progress: &mut dyn FnMut(u64, u64),
    ) -> Result<u64, CopyError>;

    /// 建目录（含中间层）。已存在也算成功。
    fn force_dir(&self, dir: &str) -> bool;

    /// 改名（同卷）。
    fn rename(&self, src: &str, dst: &str) -> bool;

    /// 删文件。
    fn remove_file(&self, path: &str) -> bool;

    /// 删**空**目录（永久删除一棵树时自底向上用）。目录非空返回 `false`。
    fn remove_dir(&self, dir: &str) -> bool;

    /// 改只读属性。
    fn set_writable(&self, path: &str, writable: bool) -> bool;

    /// 设修改时间（UTC 秒）。
    fn set_mtime(&self, path: &str, unix_secs: i64) -> bool;

    /// 目标卷的 `(可用, 总量)`。查不到返回 `None`（网络盘/无权限，不拦）。
    fn space(&self, dir: &str) -> Option<(u64, u64)>;

    /// 两个路径是不是在**同一个卷**上（同卷的剪切 = 改名，一个字节都不用写）。
    ///
    /// 判据按路径算，不看盘上对象是否存在：目标通常还不存在。
    fn same_volume(&self, a: &str, b: &str) -> bool;

    /// **只探测**：这个位置有没有回收站。`None` = 有。
    ///
    /// 单独一个方法是为了"先问、后动手"：确认框要在文件**还在**的时候就能说清
    /// "这些位置不支持回收站、将继续就会永久删除"。等删了一半再问，用户已经没有
    /// 退路了。默认实现说"有"（假文件系统不模拟回收站策略，`recycle` 会如实回）。
    fn recycle_available(&self, _path: &str) -> Option<RecycleReason> {
        None
    }

    /// 把一个路径交给回收站。
    ///
    /// 默认实现返回 `Unavailable(UnknownVolume)`：**"这个实现没有回收站"是
    /// 合法语义**（假文件系统在单测里就是这样），驱动会照"要问用户"处理。
    /// 真磁盘由 `StandardOpFs` 覆盖。
    fn recycle(&self, _path: &str) -> RecycleOutcome {
        RecycleOutcome::Unavailable(RecycleReason::UnknownVolume)
    }

    /// 移入回收站并带回可还原凭据（撤销「删除」用）。
    ///
    /// 默认实现只调 [`Self::recycle`]、不给凭据——**假盘/不支持凭据的实现
    /// 照样能删，只是这次删除不可撤销**（按「没凭据就不给撤销」处理）。
    fn recycle_with_receipt(&self, path: &str) -> (RecycleOutcome, Option<RecycleReceipt>) {
        (self.recycle(path), None)
    }

    /// 凭据对应的回收站条目是否还原得回来（只读核对：原位空着、桶里还在）。
    fn recycled_ok(&self, _receipt: &RecycleReceipt) -> bool {
        false
    }

    /// 按凭据把条目从回收站还原到原位。调用前应先用 [`Self::recycled_ok`] 核对过；
    /// 本方法只做动作与结果回报，不负责替调用方判断"该不该还原"。
    fn restore_recycled(&self, _receipt: &RecycleReceipt) -> bool {
        false
    }

    /// 现有内容的指纹（判据用：证明"一个字节都没写"）。
    ///
    /// 默认实现给空串——假文件系统不必实现它。
    fn fingerprint(&self, _path: &str) -> String {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::foundation::error::AppError;
    use crate::{IoCause, IoKind};

    /// F2-8：`CopyError` 有稳定编号与文案键；IO 原因挂在 `source` 上。
    #[test]
    fn copy_error_has_stable_code_key_and_source() {
        let c = CopyError::Cancelled;
        assert_eq!(c.code(), "PC-E211");
        assert_eq!(c.msg().key, crate::lang::keys::ERR_CANCELLED);
        assert!(std::error::Error::source(&c).is_none());

        let io = CopyError::Io(IoCause::with_kind(IoKind::StorageFull, "disk full"));
        assert_eq!(io.code(), "PC-E212");
        assert_eq!(io.message_key(), crate::lang::keys::ERR_IO);
        assert_eq!(io.args(), vec!["disk full".to_string()]);
        assert!(std::error::Error::source(&io).is_some());
        assert!(io.to_string().contains("storage_full"));
    }
}
