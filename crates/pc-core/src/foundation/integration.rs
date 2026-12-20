//! 外部集成：文件系统抽象 + 剪贴板多格式表。**两者都只留位。**
//!
//! ## 为什么要 `FileSystem` trait
//!
//! M2 要比较十万个文件。如果比较逻辑直接调 `std::fs`，测"十万文件怎么分组"就得真建十万个文件——
//! 一次几十分钟、还要清理。有了这层抽象，测试给一个内存实现，毫秒级。
//!
//! 这不是"为了测试才抽象"：真实场景里还有"压缩包内比较"（M6 之后）需要另一套实现，
//! 到那时调用方一行不用改。
//!
//! 接口只留三个方法，都是"判定需要的事实"：
//! - `exists`：存在性（递归下钻到处要用）
//! - `size`：大小（一档比较的核心依据）
//! - `list_names`：子项名字（目录比较的入口）
//!
//! **刻意不给 `read` / `write`**：M1 不搬文件，先不开口子。
//! 写盘能力一旦提前留出来，就会有人顺手用它——而安全策略五条（`README` §安全策略）
//! 规定唯一的写盘动作必须由用户显式触发，这条得等 M5 建好闸门再开。
//!
//! ## 为什么要剪贴板格式表
//!
//! gpui 的 `ClipboardItem` 只支持 **字符串 / 图片**两种 entry（实测 0.2.2）。
//! 而比较工具需要"复制文件列表"（`CF_HDROP`）和"复制为 HTML 表格"。
//! 所以格式表必须自己定，不能照抄框架的能力——否则"支持哪些格式"会被框架的口径绑死。

use std::fmt;

/// 一个条目在文件系统里的**事实**：是不是目录、多大、什么时候改的。
///
/// 三个字段都是"读到的"，不带任何判断——目录大小约定为 0（目录没有跨文件系统
/// 可比的大小，定稿 02-§5.1 也是这么定的），`mtime_ns` 是 Unix 秒。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EntryMeta {
    pub is_dir: bool,
    pub size: u64,
    /// 修改时间（Unix 纳秒）。取不到时给 0——调用方要能区分"1970 年"和"不知道"，
    /// 所以判"时间相同"之前先看 `size` 与 `is_dir`，不单靠这个字段。
    ///
    /// 用纳秒而不是秒：容差调成 0 时，"同一秒内改过两次"的两个文件在秒级下会被判成
    /// 相同。Windows 的 FILETIME 本来就是 100ns 精度，降成秒是我们自己丢的。
    pub mtime_ns: i64,
}

/// 目录里的一个子项：名字 + 属性。**列目录必须连属性一起给。**
///
/// 为什么不做成"先列名字、再逐项问属性"：十万项 × 两侧 × 3 次 `stat` 是六十万次
/// 系统调用，而 `read_dir` 在 Windows 上本来就顺带读到了这些属性。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawEntry {
    pub name: String,
    pub meta: EntryMeta,
}

/// 文件系统抽象（规格里的 `IFileSystem`）。
///
/// 路径一律用 `&str` 而不是 `Path`：这一层只关心"能不能读到"，不做路径拼接，
/// 也就不需要平台路径类型。真正的路径运算在 `pc-platform`。
/// `Send + Sync` 不是可选的：建树要放到后台线程上跑（否则十万行会把界面冻住），
/// 而"后台"在 Rust 里的含义就是 `Send`。这一条约束是**段 6 用得上**才加的，
/// 加得晚一点就意味所有实现都要改一遍。
pub trait FileSystem: Send + Sync {
    /// 实现名（`std` / `mem` / `zip`）。进 dump，用来确认跑的是哪个实现。
    fn impl_name(&self) -> &'static str;

    /// 存在性。**不返回 Result**：不存在与读不了在这里都算"没有"，
    /// 因为调用方（比较逻辑）对这两种情况的处理完全一样——当成一项差异。
    fn exists(&self, path: &str) -> bool;

    /// 字节数。拿不到（不存在、是目录、被占用）返回 `None`。
    fn size(&self, path: &str) -> Option<u64>;

    /// 子项名字，**不含路径、已排序**。
    ///
    /// 排序放在实现里而不是调用方：不同实现的目录枚举顺序不同，
    /// 让调用方各自排一次，就会出现"两边排序规则不一致"导致的假差异。
    fn list_names(&self, path: &str) -> Vec<String>;

    /// 列出子项**连同属性**。这是比较引擎真正要用的入口。
    ///
    /// **必须实现，不给默认实现**：默认实现只能拿 `list_names` + 逐项 `size` 拼，
    /// 拿不到修改时间，只能给 0 —— 而一档判定全靠时间，属性全 0 会让"所有文件都相同"，
    /// 这种错不会报错、只会让整张表看起来对。宁可在实现处麻烦一次。
    fn list_entries(&self, dir: &str) -> Vec<RawEntry>;

    /// 单个条目的属性。取不到返回 `None`。
    ///
    /// 默认实现用 `size` + `is_dir` 拼，`mtime_ns` 给 0——只用于"检查某一侧路径
    /// 是不是目录"这种单点查询，**不要拿它去喂比较引擎**（用 [`Self::list_entries`]）。
    fn meta(&self, path: &str) -> Option<EntryMeta> {
        if !self.exists(path) {
            return None;
        }
        let size = self.size(path);
        Some(EntryMeta {
            is_dir: size.is_none(),
            size: size.unwrap_or(0),
            mtime_ns: 0,
        })
    }

    /// 这一侧是目录吗？不存在或读不了返回 `None`。
    ///
    /// 默认实现用 `size` 反推：**目录没有字节数，文件有**。
    /// 之所以给默认实现而不是强制每层重写：这条判据只用于"路径类型对不对"，
    /// 各实现的差异（符号链接、网络盘）不该在这一层放大成三份代码。
    fn is_dir(&self, path: &str) -> Option<bool> {
        if !self.exists(path) {
            return None;
        }
        Some(self.size(path).is_none())
    }
}

/// 剪贴板格式。
///
/// 四种覆盖比较工具的实际需要：复制为文本、复制为文件列表、复制为 HTML 表格（贴进 Excel）、
/// 复制为图片（截图式粘贴）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ClipFormat {
    /// 纯文本（`CF_UNICODETEXT`）
    Text,
    /// 文件列表（`CF_HDROP`）——gpui 不支持，必须自己写
    FileList,
    /// HTML 片段（`HTML Format`）——贴进 Excel 保留表格
    Html,
    /// 位图（`CF_BITMAP`）
    Image,
}

impl ClipFormat {
    pub const ALL: [ClipFormat; 4] = [
        ClipFormat::Text,
        ClipFormat::FileList,
        ClipFormat::Html,
        ClipFormat::Image,
    ];

    /// 稳定键名。dump 与日志都用它。
    pub const fn key(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::FileList => "file_list",
            Self::Html => "html",
            Self::Image => "image",
        }
    }

    /// 这一种**本工程**是否已经实现了读写。
    ///
    /// 现在全是 `false`：M1 只登记格式，读写等 M5/M6。
    /// 单独留这个函数而不是写死空数组，是为了让"哪些能用了"成为**可查询的事实**——
    /// 界面上要据此禁用菜单项，而不是等用户点了才发现没实现。
    pub const fn implemented(self) -> bool {
        false
    }
}

impl fmt::Display for ClipFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key())
    }
}

/// 剪贴板能力快照。平台层填 `available`（系统此刻真有的格式），
/// `declared` 是本工程认得的全部格式。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipboardSnapshot {
    /// 本工程声明的格式（顺序固定，dump 稳定）
    pub declared: Vec<ClipFormat>,
    /// 系统剪贴板此刻真有数据的格式（平台检测）
    pub available: Vec<ClipFormat>,
}

impl ClipboardSnapshot {
    /// 缺失声明：声明了但当前系统里没有数据。
    pub fn missing(&self) -> Vec<ClipFormat> {
        self.declared
            .iter()
            .copied()
            .filter(|f| !self.available.contains(f))
            .collect()
    }

    pub fn implemented(&self) -> Vec<ClipFormat> {
        self.declared
            .iter()
            .copied()
            .filter(|f| f.implemented())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 内存文件系统：这就是抽象带来的第一个收益——不用碰真磁盘就能测判定。
    struct MemFs(Vec<(&'static str, u64)>);

    impl FileSystem for MemFs {
        fn impl_name(&self) -> &'static str {
            "mem"
        }
        fn exists(&self, path: &str) -> bool {
            self.0.iter().any(|(p, _)| *p == path)
        }
        fn size(&self, path: &str) -> Option<u64> {
            self.0.iter().find(|(p, _)| *p == path).map(|(_, s)| *s)
        }
        fn list_names(&self, _path: &str) -> Vec<String> {
            let mut v: Vec<String> = self.0.iter().map(|(p, _)| p.to_string()).collect();
            v.sort();
            v
        }
        fn list_entries(&self, _path: &str) -> Vec<RawEntry> {
            // 这个假实现只关心"名字 + 大小"，时间给 0——它测的是剪贴板格式表，
            // 不是比较判定；判定用的假实现在 `compare::scan` 的单测里。
            self.0
                .iter()
                .map(|(p, s)| RawEntry {
                    name: p.to_string(),
                    meta: EntryMeta {
                        is_dir: false,
                        size: *s,
                        mtime_ns: 0,
                    },
                })
                .collect()
        }
    }

    #[test]
    fn trait_is_usable_without_disk() {
        let fs = MemFs(vec![("a.txt", 10), ("b.txt", 20)]);
        assert!(fs.exists("a.txt"));
        assert!(!fs.exists("c.txt"));
        assert_eq!(fs.size("b.txt"), Some(20));
        assert_eq!(fs.size("c.txt"), None);
        assert_eq!(fs.list_names("/"), vec!["a.txt", "b.txt"]);
        assert_eq!(fs.impl_name(), "mem");
    }

    #[test]
    fn all_formats_have_ascii_keys_and_are_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for f in ClipFormat::ALL {
            assert!(f.key().is_ascii());
            assert!(seen.insert(f.key()), "格式键重复：{}", f.key());
        }
    }

    #[test]
    fn nothing_is_implemented_yet() {
        // 这条测试是"诚实的记账"：哪天有人实现了 Text，这里会红，
        // 提醒去更新 dump 与界面禁用逻辑，而不是悄悄变成"说没实现其实能用"。
        for f in ClipFormat::ALL {
            assert!(!f.implemented(), "{} 已实现，请同步更新此处与界面", f.key());
        }
    }

    #[test]
    fn snapshot_reports_missing() {
        let snap = ClipboardSnapshot {
            declared: ClipFormat::ALL.to_vec(),
            available: vec![ClipFormat::Text],
        };
        assert_eq!(
            snap.missing(),
            vec![ClipFormat::FileList, ClipFormat::Html, ClipFormat::Image]
        );
        assert!(snap.implemented().is_empty());
    }
}
