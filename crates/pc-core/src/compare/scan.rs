//! 把一侧目录读成**排好序的条目**。
//!
//! 只做三件：列出来、按规则剔除系统项、按名字键排序。
//! **不做配对、不做判定、不做"文件夹在前"的分组**——分组是配对之后的显示步骤。

use crate::compare::entry::name_key_cmp;
use crate::filter::{EntryFacts, FilterRules};
use crate::integration::{FileSystem, RawEntry};

/// 扫一侧目录要用到的开关。来源是会话规则（`SessionRules`），不是全局配置——
/// 同一个目录配不同规则比较，是合法用法。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanOptions {
    /// 排序区分大小写。**只影响显示顺序，不影响配对**（配对用同一把尺子的
    /// 不区分大小写形态，见 03-§1.4）。
    pub case_sensitive_sort: bool,
    /// 用户填的包含 / 排除规则（`04-§11.3` 会话编辑窗那四个输入框），
    /// **系统项的两个开关也在这里**（`exclude_system_files` / `exclude_system_dirs`）。
    ///
    /// 为什么不再单独留两个布尔：那会变成"同一件事两处入口"，一处记得关、一处忘了关。
    ///
    /// **2026-11-04 之前这里是空的**：`should_include` 写好了、单测也过了，
    /// 但从来没被扫描器调用——于是"排除 `.ttf`"填了等于没填（搭档实报）。
    /// 现在过滤发生在**枚举之后、配对之前**（`filter.rs` 的第 1 条口径）：
    /// 被排除的条目根本不进配对，也就不会造出伪"独有项"。
    pub filters: FilterRules,
}

impl Default for ScanOptions {
    /// 与出厂配置一致：不区分大小写、两类系统项都排除。
    fn default() -> Self {
        Self {
            case_sensitive_sort: false,
            // 出厂：四个输入框都空 = 不按名字过滤；系统项照旧排除。
            filters: FilterRules {
                exclude_system_files: true,
                exclude_system_dirs: true,
                ..FilterRules::default()
            },
        }
    }
}

/// 一次扫描的结果。
///
/// **被跳过的东西要计数**：用户开了"排除系统文件"，状态栏就该能说"跳过了 3 个"。
/// 静默吞掉的话，用户看到两侧都是 0 项会以为工具坏了（旧栈踩过）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanOutcome {
    pub entries: Vec<RawEntry>,
    pub skipped_files: usize,
    pub skipped_dirs: usize,
    /// 这一侧压根读不了（路径不存在 / 不是目录）。**不是"空目录"**。
    ///
    /// 空目录是合法结果（两侧都空 = 都相同），而这个标志要能让界面说出
    /// "这一侧打不开"，而不是显示一张空表。
    pub read_failed: bool,
}

/// 预扫出来的总量：**两侧合计**多少个文件、多少字节。
///
/// 它只有一个用途——让进度条有分母。所以只读目录项、不读文件内容，
/// 过滤规则与正式扫描**同一套**（否则进度条永远到不了 100%）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TreeTotals {
    pub files: u64,
    pub bytes: u64,
    /// 目录数（两侧合计）。给"正在扫描第 N 个目录"配分母用。
    pub dirs: u64,
    /// 条目数 = 文件 + 目录（两侧合计）。状态栏的"条目"也要有分母。
    pub entries: u64,
}

/// 预扫两侧，拿到总量。
///
/// 代价是一次纯目录走查（十几万项的目录约几秒），换来"有尽头"的进度条。
/// 不预扫的话只能报"已经处理了多少"，用户永远不知道还剩多少。
pub fn count_totals(
    fs: &dyn FileSystem,
    left_root: &str,
    right_root: &str,
    opts: &ScanOptions,
) -> TreeTotals {
    count_totals_cancellable(fs, left_root, right_root, opts, None)
}

/// 带取消的预扫：预扫现在与建树**同时**开跑，用户一按取消，这边也得跟着停——
/// 否则"取消"要等它把几十万个条目数完才生效（十几秒，正是按取消的人最不耐烦的时候）。
pub fn count_totals_cancellable(
    fs: &dyn FileSystem,
    left_root: &str,
    right_root: &str,
    opts: &ScanOptions,
    cancel: Option<&crate::cancel::CancelToken>,
) -> TreeTotals {
    // **两侧并行**，各自走一遍、各算各的（`FileSystem` 是 `Send + Sync`）。
    //
    // 预扫是纯读盘、两侧毫无共享状态，串着走等于把大目录的首载时间翻倍
    // （2026-11-07 实测 `C://Windows`：单侧约 13 秒，串行 26 秒，而正式扫描两遍一共 18 秒
    // ——最慢的那一段居然是"为了进度条先数一遍"）。
    let (l, r) = std::thread::scope(|scope| {
        let left = scope.spawn(move || {
            let mut t = TreeTotals::default();
            count_side(fs, left_root, "", opts, cancel, &mut t);
            t
        });
        let right = scope.spawn(move || {
            let mut t = TreeTotals::default();
            count_side(fs, right_root, "", opts, cancel, &mut t);
            t
        });
        // 线程 panic 不该把整套扫描带走：退化成"这一侧 0 项"，正式扫描会如实报错。
        (left.join().unwrap_or_default(), right.join().unwrap_or_default())
    });
    TreeTotals {
        files: l.files.saturating_add(r.files),
        bytes: l.bytes.saturating_add(r.bytes),
        dirs: l.dirs.saturating_add(r.dirs),
        entries: l.entries.saturating_add(r.entries),
    }
}

/// 一侧的目录走查：**只数数量**。
///
/// 与正式扫描的差别是"不做无用功"：
/// - **不排序**（`scan_dir_at` 会按名字排好序交给配对用，预扫根本不配对）；
/// - **不攒 Vec**（那一层的条目存下来也只用来数个数，几十万项平白多一次分配与释放）；
/// - **不拼路径**（除非规则里真有带分隔符的模式，见 `FilterRules::has_path_patterns`）。
///
/// 过滤判定仍走同一个 [`FilterRules::should_include`]——分母与正式扫描必须同一把尺子，
/// 否则进度条永远到不了 100%（这条有单测钉着）。
fn count_side(
    fs: &dyn FileSystem,
    dir: &str,
    prefix: &str,
    opts: &ScanOptions,
    cancel: Option<&crate::cancel::CancelToken>,
    t: &mut TreeTotals,
) {
    // 每进一个目录查一次：粒度是"目录"，不是"条目"——再细就白花在原子读上，
    // 而最坏情况下多走一个目录也就毫秒级。
    if cancel.is_some_and(|c| c.is_cancelled()) {
        return;
    }
    if fs.is_dir(dir) != Some(true) {
        return;
    }
    let root = dir.trim_end_matches(['\\', '/']);
    // 只有"带分隔符的模式"才需要 rel / abs；四个框都空时连字符串都不拼。
    let need_paths = opts.filters.has_path_patterns();
    for raw in fs.list_entries(dir) {
        // 两个缓冲放在分支外面：`EntryFacts` 只是借用，出了分支就得还活着。
        let rel_buf;
        let abs_buf;
        let facts = if need_paths {
            rel_buf = if prefix.is_empty() {
                raw.name.clone()
            } else {
                format!("{prefix}{}{}", std::path::MAIN_SEPARATOR, raw.name)
            };
            abs_buf = format!("{root}{}{}", std::path::MAIN_SEPARATOR, raw.name);
            EntryFacts {
                is_dir: raw.meta.is_dir,
                name: &raw.name,
                rel_path: &rel_buf,
                abs_path: &abs_buf,
            }
        } else {
            // 名字之外的两段给空串：没带分隔符的模式不会读它们（`matches_entry` 的判定）。
            EntryFacts {
                is_dir: raw.meta.is_dir,
                name: &raw.name,
                rel_path: "",
                abs_path: "",
            }
        };
        if !opts.filters.should_include(&facts) {
            continue;
        }
        if raw.meta.is_dir {
            t.dirs += 1;
            t.entries = t.files + t.dirs;
            let sub = format!("{root}{}{}", std::path::MAIN_SEPARATOR, raw.name);
            let rel = if prefix.is_empty() {
                raw.name.clone()
            } else {
                format!("{prefix}{}{}", std::path::MAIN_SEPARATOR, raw.name)
            };
            count_side(fs, &sub, &rel, opts, cancel, t);
        } else {
            t.files += 1;
            t.bytes += raw.meta.size;
            t.entries = t.files + t.dirs;
        }
    }
}

/// 读一侧目录。
///
/// 排序用 [`name_key_cmp`]，与配对键同一个函数——两处各写一份就会出现
/// "看着对齐、点开不对"。
pub fn scan_dir(fs: &dyn FileSystem, dir: &str, opts: &ScanOptions) -> ScanOutcome {
    scan_dir_at(fs, dir, "", opts)
}

/// 读一层目录，并给这一层一个**相对比较根的前缀**（根层传空串）。
///
/// 前缀是给过滤规则用的：`sub\*.log` 这种带分隔符的模式要比"相对路径"，
/// 而相对路径 = 前缀 + 名字。根层之外都靠它，否则这类模式永远匹配不上。
pub fn scan_dir_at(
    fs: &dyn FileSystem,
    dir: &str,
    prefix: &str,
    opts: &ScanOptions,
) -> ScanOutcome {
    let mut out = ScanOutcome::default();

    // 先判这一侧本身：不存在、或不是目录，都算"读不了"。
    // `is_dir` 取不到（None）时也归到读不了——没法定类型就没法比较。
    if fs.is_dir(dir) != Some(true) {
        out.read_failed = true;
        return out;
    }

    for raw in fs.list_entries(dir) {
        // **过滤在这里，就在枚举之后、配对之前**（`filter.rs` 第 1 条口径）。
        // 系统项开关也走同一条判定（`filters.exclude_system_*`），
        // 不再另写一份 `is_system_name`：两处各判一次，迟早一处记得关、一处忘了关。
        let rel = if prefix.is_empty() {
            raw.name.clone()
        } else {
            format!("{prefix}{}{}", std::path::MAIN_SEPARATOR, raw.name)
        };
        let abs = format!("{}{}{}", dir.trim_end_matches(['\\', '/']), std::path::MAIN_SEPARATOR, raw.name);
        let facts = EntryFacts {
            is_dir: raw.meta.is_dir,
            name: &raw.name,
            rel_path: &rel,
            abs_path: &abs,
        };
        if !opts.filters.should_include(&facts) {
            if raw.meta.is_dir {
                out.skipped_dirs += 1;
            } else {
                out.skipped_files += 1;
            }
            continue;
        }
        out.entries.push(raw);
    }

    out.entries.sort_by(|a, b| {
        name_key_cmp(&a.name, &b.name, opts.case_sensitive_sort)
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integration::EntryMeta;

    /// 假文件系统：一张固定的子项表。
    ///
    /// 这是抽象带来的直接好处——**判定不碰真磁盘**。"枚举失败""一侧读不到"
    /// 这些在真磁盘上很难凑出来的场景，这里一行就能造。
    struct Fixture {
        entries: Vec<RawEntry>,
        is_dir: Option<bool>,
    }

    impl Fixture {
        fn dir(names: &[(&str, bool, u64, i64)]) -> Self {
            Self {
                entries: names
                    .iter()
                    .map(|(n, d, s, t)| RawEntry {
                        name: (*n).to_string(),
                        meta: EntryMeta {
                            is_dir: *d,
                            size: *s,
                            mtime_ns: *t,
                        },
                    })
                    .collect(),
                is_dir: Some(true),
            }
        }
    }

    impl FileSystem for Fixture {
        fn impl_name(&self) -> &'static str {
            "fixture"
        }
        fn exists(&self, _path: &str) -> bool {
            self.is_dir.is_some()
        }
        fn size(&self, _path: &str) -> Option<u64> {
            None
        }
        fn list_names(&self, _path: &str) -> Vec<String> {
            self.entries.iter().map(|e| e.name.clone()).collect()
        }
        fn list_entries(&self, _dir: &str) -> Vec<RawEntry> {
            self.entries.clone()
        }
        /// 必须覆盖：trait 的默认实现用 `size` 反推（目录没有大小），而这里 `size`
        /// 恒为 `None`，不覆盖的话**任何存在的路径都会被当成目录** ——
        /// "把文件当目录扫"那条判据就永远绿不了。
        fn is_dir(&self, _path: &str) -> Option<bool> {
            self.is_dir
        }
        fn meta(&self, _path: &str) -> Option<EntryMeta> {
            self.is_dir.map(|d| EntryMeta {
                is_dir: d,
                size: 0,
                mtime_ns: 0,
            })
        }
    }

    fn names(out: &ScanOutcome) -> Vec<&str> {
        out.entries.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn entries_are_sorted_naturally() {
        // 故意乱序给进去：排序在 scan 里做，不指望文件系统按什么顺序返回。
        let fs = Fixture::dir(&[
            ("file10.txt", false, 1, 100),
            ("file2.txt", false, 2, 200),
            ("file1.txt", false, 3, 300),
        ]);
        let out = scan_dir(&fs, "d:", &ScanOptions::default());
        assert_eq!(names(&out), vec!["file1.txt", "file2.txt", "file10.txt"]);
        assert!(!out.read_failed);
    }

    #[test]
    fn folders_do_not_join_the_sort_key() {
        // 铁律：排序键只有名字。"文件夹在前"是配对之后的显示分组。
        // 所以这里 `zdir`（目录）必须排在 `afile`（文件）**后面**——名字序说了算。
        let fs = Fixture::dir(&[
            ("zdir", true, 0, 100),
            ("afile", false, 1, 100),
            ("bdir", true, 0, 100),
        ]);
        let out = scan_dir(&fs, "d:", &ScanOptions::default());
        assert_eq!(
            names(&out),
            vec!["afile", "bdir", "zdir"],
            "排序阶段不许把目录提前"
        );
    }

    #[test]
    fn system_items_are_skipped_and_counted() {
        let fs = Fixture::dir(&[
            ("Thumbs.db", false, 1, 100),
            ("desktop.ini", false, 1, 100),
            (".DS_Store", false, 1, 100),
            ("$RECYCLE.BIN", true, 0, 100),
            (".git", true, 0, 100),
            ("real.txt", false, 5, 100),
        ]);
        let out = scan_dir(&fs, "d:", &ScanOptions::default());
        assert_eq!(names(&out), vec!["real.txt"]);
        assert_eq!(out.skipped_files, 3);
        assert_eq!(out.skipped_dirs, 2);
    }

    #[test]
    fn exclusion_can_be_turned_off_per_kind() {
        let fs = Fixture::dir(&[
            ("Thumbs.db", false, 1, 100),
            (".git", true, 0, 100),
            ("real.txt", false, 5, 100),
        ]);
        // 只关文件那一条：文件夹仍然被排除。
        let opts = ScanOptions {
            filters: FilterRules {
                exclude_system_files: false,
                ..ScanOptions::default().filters
            },
            ..ScanOptions::default()
        };
        let out = scan_dir(&fs, "d:", &opts);
        // 顺序按名字键：不区分大小写时 r < t，所以 real.txt 在前。
        assert_eq!(names(&out), vec!["real.txt", "Thumbs.db"]);
        assert_eq!(out.skipped_files, 0);
        assert_eq!(out.skipped_dirs, 1);
    }

    #[test]
    fn missing_or_non_dir_path_is_a_failure_not_an_empty_dir() {
        // 不存在
        let gone = Fixture {
            entries: Vec::new(),
            is_dir: None,
        };
        let out = scan_dir(&gone, "d:", &ScanOptions::default());
        assert!(out.read_failed, "路径不存在要报读不了，不能当空目录");
        assert!(out.entries.is_empty());

        // 是个文件，不是目录
        let file = Fixture {
            entries: Vec::new(),
            is_dir: Some(false),
        };
        let out = scan_dir(&file, "f:", &ScanOptions::default());
        assert!(out.read_failed, "把文件当目录扫要报读不了");
    }

    #[test]
    fn empty_dir_is_a_success() {
        // 空目录是**合法结果**：两侧都空 → 全部相同。不能算失败。
        let fs = Fixture::dir(&[]);
        let out = scan_dir(&fs, "d:", &ScanOptions::default());
        assert!(!out.read_failed);
        assert!(out.entries.is_empty());
    }

    #[test]
    fn entries_keep_their_attributes() {
        // 一档判定全靠这三个字段；扫的时候丢了，后面怎么判都是错的。
        let fs = Fixture::dir(&[("a.bin", false, 12345, 1_700_000_000), ("sub", true, 0, 1_600_000_000)]);
        let out = scan_dir(&fs, "d:", &ScanOptions::default());
        let a = out.entries.iter().find(|e| e.name == "a.bin").unwrap();
        assert_eq!(a.meta.size, 12345);
        assert_eq!(a.meta.mtime_ns, 1_700_000_000);
        assert!(!a.meta.is_dir);
        let s = out.entries.iter().find(|e| e.name == "sub").unwrap();
        assert!(s.meta.is_dir);
        assert_eq!(s.meta.size, 0, "目录大小约定为 0");
    }

    #[test]
    fn both_sides_sorted_by_the_same_key() {
        // 两侧混着大小写时，用同一把尺子排出来的顺序必须完全一致（否则配对必错）。
        let left = Fixture::dir(&[("Beta", false, 1, 1), ("alpha", false, 1, 1), ("ALPHA2", false, 1, 1)]);
        let right = Fixture::dir(&[("ALPHA2", false, 1, 1), ("Beta", false, 1, 1), ("alpha", false, 1, 1)]);
        let l = scan_dir(&left, "d:", &ScanOptions::default());
        let r = scan_dir(&right, "d:", &ScanOptions::default());
        assert_eq!(names(&l), names(&r));
    }

    /// 预扫的两条口径：**两侧都数**、**跟着同一套过滤规则**（否则进度条永远到不了 100%）。
    #[test]
    fn count_totals_walks_both_sides_with_the_same_filters() {
        use std::collections::HashMap;

        /// 一棵能递归的小树：路径 → 子项。
        struct Tree(HashMap<String, Vec<RawEntry>>);
        impl Tree {
            fn file(name: &str, size: u64) -> RawEntry {
                RawEntry {
                    name: name.to_string(),
                    meta: EntryMeta {
                        is_dir: false,
                        size,
                        mtime_ns: 0,
                    },
                }
            }
            fn dir(name: &str) -> RawEntry {
                RawEntry {
                    name: name.to_string(),
                    meta: EntryMeta {
                        is_dir: true,
                        size: 0,
                        mtime_ns: 0,
                    },
                }
            }
        }
        impl FileSystem for Tree {
            fn impl_name(&self) -> &'static str {
                "tree"
            }
            fn exists(&self, path: &str) -> bool {
                self.0.contains_key(path)
            }
            fn size(&self, _path: &str) -> Option<u64> {
                None
            }
            fn list_names(&self, path: &str) -> Vec<String> {
                self.list_entries(path).into_iter().map(|e| e.name).collect()
            }
            fn list_entries(&self, dir: &str) -> Vec<RawEntry> {
                self.0.get(dir).cloned().unwrap_or_default()
            }
            fn is_dir(&self, path: &str) -> Option<bool> {
                Some(self.0.contains_key(path))
            }
        }

        // 路径分隔符必须跟平台一致：`count_side` 拼子目录用的是 `MAIN_SEPARATOR`。
        let sep = std::path::MAIN_SEPARATOR;
        let mut map = HashMap::new();
        for side in ["L", "R"] {
            map.insert(
                side.to_string(),
                vec![Tree::file("a.txt", 10), Tree::file("skip.log", 999), Tree::dir("sub")],
            );
            map.insert(
                format!("{side}{sep}sub"),
                vec![Tree::file("b.txt", 20)],
            );
        }
        let fs = Tree(map);

        let plain = count_totals(&fs, "L", "R", &ScanOptions::default());
        assert_eq!(plain.files, 6, "两侧各 3 个文件（含子目录里那个）");
        assert_eq!(plain.bytes, (10 + 999 + 20) * 2, "两侧字节数相加");

        // 排除 *.log 之后，总量要跟着变小——认的是同一套过滤规则。
        let mut opts = ScanOptions::default();
        opts.filters.exclude_files = "*.log".to_string();
        let filtered = count_totals(&fs, "L", "R", &opts);
        assert_eq!(filtered.files, 4, "两个 .log 不再计入");
        assert_eq!(filtered.bytes, 60, "(10+20) × 2 侧");
    }

    /// 预扫现在是"不拼路径"的快路径：**带分隔符的模式必须仍然生效**（且不 panic）。
    ///
    /// `count_side` 里有个开关（`FilterRules::has_path_patterns`）决定要不要为每个条目
    /// 拼 rel / abs。开关判错就会静默地少过滤或多过滤——分母跟着错，进度条永远差一截。
    #[test]
    fn path_pattern_still_filters_when_prescan_skips_building_paths() {
        let sep = std::path::MAIN_SEPARATOR;
        // 根下一层文件：模式里带分隔符，走"拼路径"那条分支；根下的文件不该被它误伤。
        let fs = Fixture::dir(&[("keep.txt", false, 10, 1), ("drop.log", false, 7, 1)]);
        let mut opts = ScanOptions::default();
        opts.filters.exclude_files = format!("sub{sep}*.log");
        let t = count_totals(&fs, "L", "L", &opts);
        // 注意 left 与 right 都传 "L"：预扫的口径是**两侧相加**，所以数量翻倍。
        assert_eq!(t.files, 4, "根下两个文件都保留（规则只该管 sub 下面的）");
        assert_eq!(t.bytes, 34, "(10+7) × 2 侧");

        // 同一个夹具换成"名字模式"，两边的结论必须一致（都是全保留）。
        let mut by_name = ScanOptions::default();
        by_name.filters.exclude_files = "*.logx".to_string();
        let t2 = count_totals(&fs, "L", "L", &by_name);
        assert_eq!((t2.files, t2.bytes), (t.files, t.bytes), "两种写法的分母一致");
    }

    /// 取消了就不再数：预扫现在跟建树同时跑，用户按取消时它必须一起停。
    ///
    /// 不查这个标志的话，`C://Windows` 那种目录要再数十几秒，"取消"按下去像没反应。
    #[test]
    fn cancelled_prescan_stops_immediately() {
        let fs = Fixture::dir(&[("a.txt", false, 1, 1), ("sub", true, 0, 1)]);
        let token = crate::cancel::CancelToken::new();
        token.cancel();
        let t = count_totals_cancellable(&fs, "L", "L", &ScanOptions::default(), Some(&token));
        assert_eq!(t.files, 0, "第一个目录就被挡下");
        assert_eq!(t.entries, 0);
    }
}
