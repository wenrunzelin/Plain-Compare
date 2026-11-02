//! 会话级规则（纯数据 + 约束）。
//!
//! ## 为什么在 core
//!
//! 这些值是**数据约束**，不是界面细节：一条陈旧的历史记录里可能躺着
//! `auto_refresh_level = 3` 而比较级别只有一档，界面、命令行、将来导入旧配置
//! 三条路都得把它收窄。约束放 core，绕过界面的路径也跑得到。
//!
//! ## 快照式继承
//!
//! 新建会话时**拷一份**全局默认进来，此后互不影响；编辑已有会话用记录自己的那份。
//! 所以这里是一个可拷贝的值类型，不做"引用默认值"那种设计——
//! 引用的话，以后改默认值会把老会话一起改掉（旧栈 2026-10-05 定的口径）。
//!
//! ## 字段来源
//!
//! 照着旧栈 `core/SessionSettings.pas` 的 `TSessionSettings` 摘字段与默认值。
//! **键名不用旧栈的短键**（`lv` / `tol` / `crc`）：旧文件是 `defaults.dat` 的另一种格式，
//! 本来也不打算直读；`state.json` 里其余字段都是可读全名，这里跟着一致。
//! 每段的"为什么是这个默认值"写在字段上方——那些是被真实使用磨出来的。

/// 「定时重新比较」的全部可选项（秒）。`0` = 关闭。
///
/// **界面按这张表列项，读写也按这张表对齐**：任何一处自己写 `60/120/300/600`，
/// 下次改表必漏一处（旧栈把这条写在注释里，还专门给了 `SnapAutoRefreshSec`）。
pub const AUTO_REFRESH_CHOICES: [u32; 5] = [0, 60, 120, 300, 600];

/// 比较级别上限（一档 / 二档 / 三档）。
pub const MAX_COMPARE_LEVEL: u8 = 3;

/// 一条会话的规则：文件夹那套字段在外面，文本那套在 [`crate::TextRules`] 里。
///
/// 一次记录里两套都在（旧栈也是"统一一条记录，各用其中子集"）：
/// 传递只有一条路径，不会出现"文本窗口拿不到规则"这种事；
/// 而用不上的那一套全是默认值，不影响任何判定。
/// `serde(default)` 在**结构体上**：任何一个字段缺失都落回默认值。
///
/// 不是"多加一层保险"——实测撞过：一份只写了 `{"text": {...}}` 的规则对象
/// 会让整条记录读失败，程序按"文件损坏"处理（改名 `.corrupt` 再重建），
/// 用户的历史就这么没了。旧栈也是逐键回落默认值（`AObj.Get(cKeyX, 默认)`）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SessionRules {
    // ---- 比较 ----
    /// 比较级别：1 = 快速扫描（时间+大小）、2 = +CRC32、3 = +MD5。默认一档。
    pub compare_level: u8,
    /// 时间容差（秒）。默认 2：复制/同步常带 1~2 秒误差，0 会把它们全判成"变了"。
    pub tolerance_sec: u32,
    /// CRC 采样阈值（MB）：文件超过它就降级为抽样校验。默认 100。
    pub crc_sample_mb: u32,
    /// 排序区分大小写。默认不区分（配对不受它影响，它只管排序）。
    pub case_sensitive_sort: bool,
    /// 定时重新比较的间隔（秒，`0` = 关闭）。只允许 [`AUTO_REFRESH_CHOICES`] 里的值。
    pub auto_refresh_sec: u32,
    /// 定时重新比较用的档位，**不得高于** [`Self::compare_level`]。默认一档。
    pub auto_refresh_level: u8,

    // ---- 过滤 ----
    /// 包含文件（分号分隔通配符，空 = 全部）。
    pub include_files: String,
    /// 排除文件（用户自定义）。
    pub exclude_files: String,
    /// 包含文件夹（空 = 全部）。
    pub include_folders: String,
    /// 排除文件夹（用户自定义）。
    pub exclude_folders: String,
    /// 排除系统文件（`desktop.ini` / `Thumbs.db` 之流）。默认勾上。
    pub exclude_system_files: bool,
    /// 排除系统文件夹（`$RECYCLE.BIN` / `.git` / `.svn` / `.hg`）。默认勾上。
    pub exclude_system_folders: bool,

    // ---- 比较（文本会话）：编码 / 超大文件 / 对齐 / 行内粒度 / 三项忽略 ----
    /// 文本会话才用得上。旧记录没有这一层 → `serde(default)` 读出默认值。
    #[serde(default)]
    pub text: crate::TextRules,
}

impl Default for SessionRules {
    fn default() -> Self {
        Self {
            compare_level: 1,
            tolerance_sec: 2,
            crc_sample_mb: 100,
            case_sensitive_sort: false,
            auto_refresh_sec: 0,
            // 默认一档，与会话比较级别无关：比较级别是"结果要多准"，
            // 不代表用户愿意每次后台侦测都读全文。
            auto_refresh_level: 1,
            include_files: String::new(),
            exclude_files: String::new(),
            include_folders: String::new(),
            exclude_folders: String::new(),
            exclude_system_files: true,
            exclude_system_folders: true,
            text: crate::TextRules::default(),
        }
    }
}

impl SessionRules {
    /// 从**全局默认配置**造一份规则（新建会话时的起点）。
    ///
    /// 与 `SessionRules::default()` 的区别：那个是编译期常量（旧栈出厂值），
    /// 这个是"选项窗口里那份用户偏好"。用户在选项里调过默认值，新建会话就按他的来。
    ///
    /// 只搬比较页与两个系统名开关：过滤的四个通配符串**不放进全局默认**——
    /// "包含哪些文件"是每条会话自己的事，做成全局默认会变成"新会话莫名被过滤"。
    pub fn from_settings(s: &crate::Settings) -> Self {
        let d = &s.diff;
        Self {
            compare_level: d.level,
            tolerance_sec: d.tolerance_sec,
            crc_sample_mb: d.crc_sample_mb,
            case_sensitive_sort: d.case_sensitive_sort,
            auto_refresh_sec: d.auto_refresh_sec,
            auto_refresh_level: d.auto_refresh_level,
            include_files: String::new(),
            exclude_files: String::new(),
            include_folders: String::new(),
            exclude_folders: String::new(),
            exclude_system_files: d.exclude_system_files,
            exclude_system_folders: d.exclude_system_folders,
            // 文本那套的全局默认来自选项窗「文本比较」页（`[text]` 段）。
            text: crate::TextRules::from_settings(s),
        }
        // 配置是手改的，什么都可能有：走一遍和 state.json 同一条收窄路径。
        .normalize()
    }

    /// 读回来先收窄一遍：陈旧文件里什么都可能有。
    pub fn normalize(mut self) -> Self {
        self.compare_level = clamp_level(self.compare_level);
        self.tolerance_sec = self.tolerance_sec.min(86_400);
        self.crc_sample_mb = self.crc_sample_mb.clamp(1, 1_000_000);
        self.auto_refresh_sec = snap_auto_refresh_sec(self.auto_refresh_sec);
        self.auto_refresh_level = clamp_auto_refresh_level(self.auto_refresh_level, self.compare_level);
        self.include_files = self.include_files.trim().to_string();
        self.exclude_files = self.exclude_files.trim().to_string();
        self.include_folders = self.include_folders.trim().to_string();
        self.exclude_folders = self.exclude_folders.trim().to_string();
        self.text = self.text.normalize();
        self
    }

    /// 改比较级别时，定时档位的候选跟着变。
    ///
    /// 用这个方法而不是让界面自己算：收窄是**约束**，绕过界面的路径也得一致。
    pub fn with_compare_level(mut self, level: u8) -> Self {
        self.compare_level = clamp_level(level);
        self.auto_refresh_level = clamp_auto_refresh_level(self.auto_refresh_level, self.compare_level);
        self
    }

    /// 这个级别下"定时刷新档位"能选几项（一档 1 项、二档 2 项、三档 3 项）。
    pub fn auto_refresh_choices(&self) -> &'static [u8] {
        match self.compare_level {
            0 | 1 => &[1],
            2 => &[1, 2],
            _ => &[1, 2, 3],
        }
    }
}

/// 把级别夹进 1..=3。0 当一档：旧配置里不该有 0，但读到了也不能崩。
pub fn clamp_level(v: u8) -> u8 {
    v.clamp(1, MAX_COMPARE_LEVEL)
}

/// 把任意秒数**向下**对齐到最近的可选项（30→0、90→60、700→600）。
///
/// 向下而不是就近：旧配置里的值不该被放大成"比用户当初设的更频繁"。
pub fn snap_auto_refresh_sec(v: u32) -> u32 {
    AUTO_REFRESH_CHOICES
        .iter()
        .copied()
        .filter(|c| *c <= v)
        .max()
        .unwrap_or(0)
}

/// 把定时刷新档位夹到「不高于比较级别」。
pub fn clamp_auto_refresh_level(want: u8, compare_level: u8) -> u8 {
    clamp_level(want).min(clamp_level(compare_level))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_old_stack() {
        let r = SessionRules::default();
        assert_eq!(r.compare_level, 1);
        assert_eq!(r.tolerance_sec, 2, "复制/同步有 1~2 秒误差，0 太严");
        assert_eq!(r.crc_sample_mb, 100);
        assert_eq!(r.auto_refresh_sec, 0, "定时侦测出厂关闭");
        assert_eq!(r.auto_refresh_level, 1);
        assert!(r.exclude_system_files, "系统文件默认排除");
        assert!(r.exclude_system_folders, "系统文件夹默认排除");
        assert!(r.include_files.is_empty(), "留空 = 不过滤");
    }

    #[test]
    fn auto_refresh_snaps_down_never_up() {
        assert_eq!(snap_auto_refresh_sec(0), 0);
        assert_eq!(snap_auto_refresh_sec(30), 0, "30 秒向上会变成更频繁");
        assert_eq!(snap_auto_refresh_sec(59), 0);
        assert_eq!(snap_auto_refresh_sec(60), 60);
        assert_eq!(snap_auto_refresh_sec(90), 60);
        assert_eq!(snap_auto_refresh_sec(299), 120);
        assert_eq!(snap_auto_refresh_sec(600), 600);
        assert_eq!(snap_auto_refresh_sec(9_999), 600, "超过最大档按最大档");
    }

    #[test]
    fn auto_refresh_level_never_exceeds_compare_level() {
        assert_eq!(clamp_auto_refresh_level(3, 1), 1);
        assert_eq!(clamp_auto_refresh_level(3, 2), 2);
        assert_eq!(clamp_auto_refresh_level(2, 3), 2);
        assert_eq!(clamp_auto_refresh_level(0, 2), 1, "0 当一档");
    }

    #[test]
    fn lowering_compare_level_pulls_the_refresh_level_down() {
        let mut r = SessionRules::default();
        r = r.with_compare_level(3);
        r.auto_refresh_level = 3;
        // 回到一档：定时档位必须跟着降到一档，否则后台比前台更严。
        let r = r.with_compare_level(1);
        assert_eq!(r.compare_level, 1);
        assert_eq!(r.auto_refresh_level, 1);
        assert_eq!(r.auto_refresh_choices(), &[1]);
    }

    #[test]
    fn normalize_cleans_stale_or_dirty_values() {
        let dirty = SessionRules {
            compare_level: 9,
            tolerance_sec: 999_999,
            crc_sample_mb: 0,
            auto_refresh_sec: 700,
            auto_refresh_level: 3,
            include_files: "  *.txt  ".to_string(),
            ..SessionRules::default()
        }
        .normalize();
        assert_eq!(dirty.compare_level, 3);
        assert_eq!(dirty.tolerance_sec, 86_400);
        assert_eq!(dirty.crc_sample_mb, 1);
        assert_eq!(dirty.auto_refresh_sec, 600);
        assert_eq!(dirty.auto_refresh_level, 3);
        assert_eq!(dirty.include_files, "*.txt", "首尾空白要 trim");
    }

    #[test]
    fn new_sessions_take_the_text_defaults_from_config() {
        // 「文本比较默认设置」页改的值必须真的成为新建会话的起点，
        // 否则那张页就是死设置（用户改了、新会话还是出厂值）。
        let mut s = crate::Settings::default();
        s.text.encoding = "ansi".to_string();
        s.text.huge_file_mb = 7;
        s.text.align = "strict".to_string();
        s.text.inline = "char".to_string();
        s.text.ignore_case = true;

        let r = crate::SessionRules::from_settings(&s);
        assert_eq!(r.text.encoding, crate::Encoding::Ansi);
        assert_eq!(r.text.huge_file_mb, 7);
        assert_eq!(r.text.align, crate::TextAlign::Strict);
        assert_eq!(r.text.inline, crate::Inline::Char);
        assert!(r.text.ignore_case);
        // 扩展名是全局判定，不随会话走。
        assert!(!r.text.ignore_whitespace, "没勾的项不许被带过去");
    }

    #[test]
    fn a_partial_rules_object_still_loads() {
        // 只写了文本那一层（或者只有一两个字段）的规则对象，
        // 缺的部分必须落回默认值——否则整条记录读失败 = 用户历史全丢。
        let r: crate::SessionRules = serde_json::from_str("{\"text\":{\"huge_file_mb\":9}}").unwrap();
        assert_eq!(r.text.huge_file_mb, 9);
        assert_eq!(r.text.encoding, crate::Encoding::Auto);
        assert_eq!(r.compare_level, crate::SessionRules::default().compare_level);
        assert!(r.exclude_system_files, "文件夹那半边也要落到默认值");
    }

    #[test]
    fn normalize_also_tightens_the_text_layer() {
        // 一条陈旧记录里可能躺着 `huge_file_mb = 999`。收窄走同一条路，
        // 别只在界面里夹——命令行与导入旧配置也要落到同一个值。
        let dirty = crate::SessionRules {
            text: crate::TextRules {
                huge_file_mb: 999,
                ..crate::TextRules::default()
            },
            ..crate::SessionRules::default()
        }
        .normalize();
        assert_eq!(dirty.text.huge_file_mb, 20);
        // 忽略项不许被"顺手"改动：那是用户的判据。
        assert!(!dirty.text.ignore_case);
    }

    #[test]
    fn round_trips_through_json() {
        let r = SessionRules {
            compare_level: 2,
            tolerance_sec: 5,
            auto_refresh_sec: 120,
            auto_refresh_level: 2,
            include_files: "*.rs;*.toml".to_string(),
            exclude_folders: "target".to_string(),
            exclude_system_files: false,
            ..SessionRules::default()
        };
        let text = serde_json::to_string(&r).unwrap();
        let back: SessionRules = serde_json::from_str(&text).unwrap();
        assert_eq!(back, r);
        // 键名是可读全名（与 state.json 其余字段一致），不是旧栈的 `lv`/`tol` 短键。
        assert!(text.contains("\"compare_level\""));
        assert!(text.contains("\"auto_refresh_sec\""));
    }

    #[test]
    fn old_records_without_rules_get_defaults() {
        // 旧 state.json 里的会话记录没有 rules 字段：读出来必须是出厂值，不能报错。
        let r: SessionRules = serde_json::from_str("{}").unwrap_or_default();
        assert_eq!(r, SessionRules::default());
    }
}
