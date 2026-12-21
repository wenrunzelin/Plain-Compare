//! 配置模型。
//!
//! 判据（见 `docs/CONVENTIONS.md` · 两处落盘）：**人有主意 → config；程序有记性 → state。**
//! 本文件只管 config：用户决策、低频写、人能读懂、能手改。程序现场（窗口位置、
//! 上次档位、会话列表）不在这里，那是 `state.json`。
//!
//! 四条纪律：
//!
//! 1. **判定不碰磁盘**：解析、合并、夹取、损坏判别全是纯函数，用字符串测。
//!    这样"旧格式读进来对不对"能写成单测，而不是靠手工试（见 `docs/CONVENTIONS.md` · 谁碰磁盘）。
//! 2. **字段都有默认值**：用户删掉一行不该让整份配置失效。
//! 3. **超范围夹取而不是拒绝**：改错一个数不该丢掉其它所有设置；
//!    但要如实报告被夹取的项，不许静默。
//! 4. **版本靠 `format` 号判断**，不靠"猜哪个键缺了"。
//!
//! S3 只登记 12 项：地基要的是「通道 + 默认值 + 校验 + 合并 + 落盘」这五件，
//! 77 项的完整登记表属于选项窗口（R5/M6），现在填进来只会变成没人读的常量。

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Deserializer};

/// 本代码认识的配置版本。文件里的 `format` 比它大，说明是更新版本写的，不猜。
pub const SUPPORTED_FORMAT: u32 = 3;

/// 一份完整配置。
///
/// `#[serde(default)]` 挂在容器上：任何缺失的字段取 `Default` 的对应值，
/// 所以用户删掉任意一行都不会导致整份配置失效。
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 配置版本。字段增删靠它判断，不靠猜。
    pub format: u32,
    pub ui: UiSettings,
    pub file_ops: FileOpsSettings,
    pub diff: DiffSettings,
    /// 文本比较的全局默认（选项窗「文本比较」页）。新建文本会话从这里快照。
    pub text: TextSettings,
    pub window: WindowSettings,
    pub log: LogSettings,
    /// 键位覆盖：命令键 -> 键位字符串。空表 = 全部用内置默认。
    ///
    /// 这是**用户决策**（他要改键位），所以归 config 不归 state。
    pub keymap: BTreeMap<String, String>,
    /// 用户自定义主题与对内置主题的角色色覆盖（`[themes.<名字>]` 表）。
    ///
    /// 与 `keymap` 一样是**表结构**，不进出 `flatten()`：由选项窗「颜色主题」页
    /// 专门编辑，写盘由 `option_spec::to_toml` 单独输出 `[themes.<名字>]`。
    /// - 内置主题的覆盖：`base` 为空串，`colors` 只存改过的角色；
    /// - 自定义主题：`base` 是新增时复制的基底主题，`colors` 存全部角色色。
    pub themes: BTreeMap<String, ThemeEntry>,
}

/// 一个用户主题条目（`config.toml` 的 `[themes.<名字>]`）。
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct ThemeEntry {
    /// 自定义主题的基底主题名（新增时复制自哪套）；内置主题的用户覆盖为空串。
    pub base: String,
    /// 角色键（`Role::key()` 的 snake_case）-> `#rrggbb`。
    pub colors: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct UiSettings {
    /// 语言代码（`zh-CN`）。存代码不存文件名，`.lang` 后缀由程序补。
    pub language: String,
    /// 主题名：`light` / `dark` 或 16 套样本配色（warm..obsidian），见 `pc_ui::foundation::theme`。
    pub theme: String,
    /// 界面字号（逻辑像素）。**接受整数写法**：用户手改 `18` 和 `18.0` 都算对。
    #[serde(deserialize_with = "lenient_f64")]
    pub font_ui_size: f64,
    /// 界面字体族。工具栏、按钮、单行输入这类控件用它。
    pub font_ui_family: String,
    /// 内容字体族。
    pub font_content_family: String,
    /// 内容字号。与界面字号分开：看数据的人常把内容调大，界面不动。
    pub font_content_size: f64,
    /// 界面与内容共用一套字体（族与字号都跟界面走）。
    ///
    /// 这是**用户的偷懒开关**，不是程序的推断：勾上之后改界面字号会同时改内容字号。
    pub font_unified: bool,
    /// 界面密度：compact / normal / comfortable。只影响疏密，不改字号。
    pub density: String,
    /// 主页「最近会话」按什么选：`count` = 最多 5 个 / `days` = 只看今天和昨天。
    ///
    /// 二选一而不是两个都限：两者叠起来会出现"明明昨天刚比过，名单里却没有"
    /// （昨天条数超过了 5 条），用户读不出规律。
    pub recent_mode: String,
    /// 任务顺利完成时**不弹结果窗**（复制 / 粘贴 / 删除共用这一个开关）。
    ///
    /// **只压"干净"的结果**：失败、取消、回滚失败、剪切源没删干净，一律照弹 ——
    /// 静默的目的是少打扰，不是把"出事了"藏起来。判据见 `CONVENTIONS`。
    pub hide_result_dialogs: bool,
    /// 日期时间显示格式：`system`（本地年月日时分秒）/ `iso8601`（UTC）/
    /// `relative`（刚刚 / N 分钟前 / N 小时前 / N 天前）。只影响主表「已修改」列；
    /// 日志时间戳保持固定格式便于按列切与 grep。
    pub datetime_format: String,
    /// 颜色主题页：点「应用」时，还没点「保存主题色」的主题色改动也一并保存。
    ///
    /// 默认开：用户改完颜色直接点「应用」不会丢；关掉后必须先点「保存主题色」。
    pub theme_autosave_on_apply: bool,
}

/// 文件操作默认行为（选项窗「常用」页）。
///
/// 这三项必须真有消费者才留：删除方式进 `AlignTxn`→`DeleteMode`；复制前备份进
/// `safe_copy_file` 的覆盖前备份步骤；覆盖确认进文本保存覆盖前的确认框。
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct FileOpsSettings {
    /// 删除方式：`recycle`（回收站优先，不可用先问）/ `recycle_else_permanent`
    /// （回收站优先，不支持则直接永久删除）/ `permanent`（直接永久删除）。
    pub delete_mode: String,
    /// 覆盖复制前先把目标改名为 `.pcbak_*` 备份（失败可回滚）。
    pub backup_before_copy: bool,
    /// 保存覆盖已有文件前先弹出确认。
    pub confirm_overwrite: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct DiffSettings {
    /// 比较档位 1/2/3。**三档是逐档累积的，不是各自独立的三套规则**：
    ///
    /// - 一档 = 时间 + 大小；
    /// - 二档 = **一档 + CRC32**（只对一档已判"相同"的文件对算指纹，大文件采样）；
    /// - 三档 = **一档 + 全文逐字节比对**（2026-11-06 起不再算 MD5：读一块比一块，
    ///   出现不同就收工；相同才读到底。比 MD5 快，且没有碰撞可能）。
    ///
    /// ⚠ 最容易被写错的地方：把二档读成"只看 CRC32"。若真那样，时间不同但内容相同的
    /// 两个文件会被判成"相同"——而它明明不是同一时刻的版本。**前档的判定永远保留**，
    /// 后档只是在"前档说相同"的前提下追加更强校验。
    pub level: u8,
    /// 大文件采样阈值（MB）。达到即降级为采样。
    pub crc_sample_mb: u32,
    /// 时间容差（秒）。文件时间差在这个范围内视为相同——复制/同步会带 1~2 秒误差，
    /// 写 0 会把"刚拷过来的同一份文件"全判成不同。
    pub tolerance_sec: u32,
    /// 排序区分大小写（只影响列表排序，不影响配对）。
    pub case_sensitive_sort: bool,
    /// 校验缓存（**二、三档共用**）：两侧大小与修改时间都没变就不再重读。
    ///
    /// 默认开。它把"每次读一遍内容"变成"只读动过的"，代价是"保留 mtime 改内容"
    /// 这类操作会漏判——想要绝对严格就关掉它（关掉 = 每次都真读）。
    /// 二档的采样结论不会被当成三档结论（`CacheEntry::usable_at` 按档位过滤）。
    pub verify_cache: bool,
    /// 定时重新比较的间隔（秒），0 = 关闭。只允许 0/60/120/300/600。
    ///
    /// **没有"定时用哪一档"这一项**（2026-11-06 删）：定时刷新按会话的比较级
    /// 别走，与手动 F5 同一条路。降档"省一次读盘"的收益已被校验缓存吃掉，
    /// 代价却是把全表结论静默降级——那笔账不划算。
    pub auto_refresh_sec: u32,
    /// 新建会话默认排除系统文件（desktop.ini / Thumbs.db 等）。
    pub exclude_system_files: bool,
    /// 新建会话默认排除系统文件夹（$RECYCLE.BIN / .git 等）。
    pub exclude_system_folders: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct WindowSettings {
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct LogSettings {
    /// 运行日志留存天数。
    pub keep_days: u32,
    /// **会话日志**最长保留天数（0 = 不按天数清）。
    ///
    /// 与上面 `keep_days` 分开：那是程序自己的诊断日志，这是"每条会话的日志留多久"。
    /// 归在同一段是结构上的选择——配置结构只有一层，护栏按「段.字段」逐项对账。
    pub session_keep_days: u32,
    /// **会话日志**最多保留条数（0 = 不按条数清）。
    pub session_keep_count: u32,
    /// 日志目录。**空串表示"用 exe 旁的 Logs"**——存绝对路径会让换机器即失效。
    pub dir: String,
    /// 哪些来源的记录要写进日志：`模块.控件` -> 门槛级别（含 `off` 表示不记）。
    ///
    /// 空表 = 全用内置默认登记表。写了就**逐项覆写**：只改你点名的来源，
    /// 没写的继续用内置值——与 `[keymap]`、语言包覆盖同一个口径。
    ///
    /// 为什么归 config 不归 state：这是**用户的主意**（他要日志多还是少），
    /// 不是程序的记性。程序记性在 `state.json`（见 `docs/CONVENTIONS.md` · 两处落盘）。
    pub sources: BTreeMap<String, String>,
}

// ---------- 默认值 ----------

impl Default for Settings {
    fn default() -> Self {
        Self {
            format: SUPPORTED_FORMAT,
            ui: UiSettings::default(),
            file_ops: FileOpsSettings::default(),
            diff: DiffSettings::default(),
            text: TextSettings::default(),
            window: WindowSettings::default(),
            log: LogSettings::default(),
            keymap: BTreeMap::new(),
            themes: BTreeMap::new(),
        }
    }
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            language: "zh-CN".to_string(),
            // 主题名 = 界面显示的名字（默认语言下的第一个内置主题，不写死中文）。
            theme: crate::option_spec::builtin_theme_name(0, "zh-CN"),
            font_ui_size: 18.0,
            font_ui_family: "Segoe UI".to_string(),
            font_content_family: "Consolas".to_string(),
            font_content_size: 14.0,
            font_unified: false,
            density: "normal".to_string(),
            recent_mode: "count".to_string(),
            hide_result_dialogs: false,
            datetime_format: "system".to_string(),
            theme_autosave_on_apply: true,
        }
    }
}

impl Default for FileOpsSettings {
    fn default() -> Self {
        Self {
            delete_mode: "recycle".to_string(),
            backup_before_copy: true,
            confirm_overwrite: true,
        }
    }
}

impl Default for DiffSettings {
    fn default() -> Self {
        Self {
            level: 1,
            crc_sample_mb: 100,
            // 2 秒是旧栈磨出来的值：复制/同步带来的时间差基本落在 1~2 秒内。
            tolerance_sec: 2,
            case_sensitive_sort: false,
            verify_cache: true,
            auto_refresh_sec: 0,
            // 系统名默认排除：不勾的话每对目录都会冒出 desktop.ini/Thumbs.db 的"不同"。
            exclude_system_files: true,
            exclude_system_folders: true,
        }
    }
}

/// 文本比较的**全局默认**。
///
/// 与 `DiffSettings` 是两个入口、两种会话：那张页改的是新建**文件夹**会话的起点，
/// 这张页改的是新建**文本**会话的起点。混成一张页会让用户以为"改一处两类都变"。
///
/// `exts`（可比较的文本类型）**不在会话里**：它是全局判定（文件夹页双击、
/// 会话编辑窗校验都查它），所以只存在这一层。
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct TextSettings {
    /// 编码：`auto` / `utf8` / `utf16` / `ansi`。
    pub encoding: String,
    /// 超大文件阈值（MB）：**本版固定 128，不可修改**；达到即**默认只读**。
    ///
    /// 它**不是**"能不能打开"的上限——那个由内存预算决定。这条只决定"默认给不给编辑"，
    /// 以及"多大开始算超大文件"（地址形态、未补全提示、扫描进度都挂在它上面）。
    pub huge_file_mb: u32,
    /// **一次性完整载入**的上限（MB）：已退役（2026-12-08 合并），恒等于 `chunk_mb`；
    /// 留着只为旧配置能解析，`clamp` 会拉回块大小并留痕。
    ///
    /// 与 `huge_file_mb` 是两件事：这条管**怎么读**（≤ 它一次读进来，比较一次给全、
    /// 全文搜索可用），`huge_file_mb` 管**给不给编辑**（≥ 它默认只读）。
    pub whole_load_mb: u32,
    /// 每块读写的字节数（MB）：**唯一出处**，**本版固定 128，不可修改**（2026-12-20 搭档定）。
    ///
    /// 代码不许再写死块大小——扫描网格、地址粒度、驻留预算都从这一项取。
    /// 界面只读展示；配置文件/CLI 里的其它值会被 `clamp` 拉回 128 并留记录。
    pub chunk_mb: u32,
    /// 对齐方式：`diff`（最小编辑脚本）/ `strict`（位置对齐）。
    pub align: String,
    /// 行内差异粒度：`token` / `char` / `off`。
    pub inline: String,
    /// 忽略空白（只影响统计，不改配对）。
    pub ignore_whitespace: bool,
    /// 忽略大小写。
    pub ignore_case: bool,
    /// 忽略行尾符。
    pub ignore_eol: bool,
    /// **配对相似度门槛**（0..=1000 的 Dice 分）：低于它的两行不算"改过"，
    /// 落成"这一侧独有"。
    ///
    /// 0 = 关（一律按顺序配成改过）。出厂 300。改这一项**不用改程序**：
    /// 它只是"读起来诚实 vs 表格长短"的取舍，用户自己调。
    pub pair_min: u32,
    /// 可比较的文本类型（规范形：分号分隔、小写、带点）。空 = 用内置默认表。
    pub exts: String,
    /// 把空格显示成 `·`、制表符显示成 `→`（旧栈【165】"显示空白字符要做"）。
    ///
    /// 只管**显示**，不改内容、不改判定：关了它，缩进依旧按原貌渲染，只是看不见差别。
    pub show_ws: bool,
    /// 软换行**每行最多多少列**（字符）。0 = 跟随窗口宽度（默认）。
    ///
    /// 为什么要有它：段宽本身是量出来的（窗口宽 ÷ 一列像素），但有人希望"每行固定 80 列"
    /// 这种习惯（终端感、截图整齐、同一个文件在不同窗口下折行位置一致）。
    /// ⚠ 设定值只是**上限**：窗口放不下时一律降到能放下的列数——
    /// 主视图没有横向滚动条，放不下还硬按 80 折就是**藏字**。
    pub wrap_cols: u32,
    /// TAB 显示宽度（1..=16，出厂 4）：只管显示——展开列数、软换行宽度、反缩进单位。
    pub tab_width: u32,
    /// 差异段之间的间距行数（0..=10，出厂 2）：段首上方留白，只管显示（不占行号）。
    pub diff_gap: u32,
    /// **脏行临时区**的上限（MB，默认 128，范围 8..=1024，两侧池化共享）。
    ///
    /// 管的是"编辑过程中改过的那些行占多少内存"：它们必须留在游标里（块被驱逐后
    /// 靠它把改动盖回去），于是随**改动量**涨、与文件多大无关。撞线时提示用户保存，
    /// 用户可以选择"继续编辑（这次操作完成后自动保存）"。
    ///
    /// 为什么不是"两侧各一半"：两侧同时大量编辑的概率很低，固定切分只会让
    /// 单侧白白少用一半；池化后单侧能改到接近整个上限，总量仍然封顶
    /// （2026-11-21 与搭档定）。
    pub dirty_budget_mb: u32,
    /// 打开大于 [`huge_file_mb`](Self::huge_file_mb) 的文件时，是否先弹一句警告。
    ///
    /// 勾了「不再提示」就置 false，**与阈值分开存**：用户想的是"别每次都问我"，
    /// 不是"把阈值调大到我的文件之上"——后者会让下次更大的文件也不提示。
    pub huge_warn: bool,
}

impl Default for TextSettings {
    fn default() -> Self {
        Self {
            encoding: "auto".to_string(),
            // 5 MB：只有真正的日志/导出文件才会撞上。
            huge_file_mb: crate::text_rules::DEFAULT_HUGE_MB,
            // **整篇上限 ≡ 块大小**（2026-12-08 合并）：整篇就是一块。
            // 这里的出厂值必须与 `chunk_mb` 的出厂值一致，否则 `parse("")` 与
            // `Settings::default()` 会给出两份不同的表（`empty_file_parses_to_default` 盯这个）。
            whole_load_mb: crate::text_rules::DEFAULT_CHUNK_MB,
            chunk_mb: crate::text_rules::DEFAULT_CHUNK_MB,
            align: "diff".to_string(),
            inline: "token".to_string(),
            // 空白/大小写：出厂关，且不自动打开——它们改变"内容是否相同"。
            ignore_whitespace: false,
            ignore_case: false,
            // **行尾出厂忽略**（2026-12-08 搭档定）：行尾是**文件格式**，不是内容。
            // 算进差异的话，"同一份文件换个编辑器存过"会显示成全文改写。
            ignore_eol: true,
            // 300：共同词不到三分之一的两行不该说成"改过"。实测这对基准文件
            // 从 450 降到 300，拆开的对数少一半，段数一档都不变。
            pair_min: crate::text_rules::DEFAULT_PAIR_MIN,
            exts: crate::text_rules::DEFAULT_TEXT_EXTS.to_string(),
            // 出厂就显示：空白差异是文本比较最难看出来的一类，先让人看见。
            show_ws: true,
            // 出厂要提示：第一次遇到大文件的人不知道它会慢。
            huge_warn: true,
            // 0 = 跟随窗口宽度。出厂不锁列数：各人的窗口大小、字号都不一样，
            // 锁死一个数必然有一半人遇到"右边一大片空白"或者"放不下"。
            wrap_cols: 0,
            tab_width: crate::text_rules::DEFAULT_TAB_WIDTH,
            diff_gap: crate::text_rules::DEFAULT_DIFF_GAP,
            dirty_budget_mb: crate::text_rules::DEFAULT_DIRTY_BUDGET_MB,
        }
    }
}

impl Default for WindowSettings {
    fn default() -> Self {
        Self {
            width: 900,
            height: 560,
            maximized: false,
        }
    }
}

impl Default for LogSettings {
    fn default() -> Self {
        Self {
            keep_days: 30,
            session_keep_days: 30,
            session_keep_count: 2000,
            dir: String::new(),
            // 默认登记表就在这里定义**一次**：`default_config.toml` 里那份
            // 必须与它逐项一致（`parse(default_template()) == Settings::default()`
            // 那条测试盯着）。用户打开配置文件就能看见默认值、直接改。
            //
            // 为什么默认不是空表：空表意味着"什么都没登记 = 一条日志都不写"，
            // 用户第一次找日志会发现文件是空的，还以为程序坏了。
            sources: BTreeMap::from([
                ("shell.drop".to_string(), "info".to_string()),
                ("shell.prompt".to_string(), "info".to_string()),
            ]),
        }
    }
}

// ---------- 解析与校验 ----------

/// 解析失败的原因。**不含句子**——怎么向用户描述由 ui 决定（见 `error.rs`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    /// TOML 语法错或类型不符。
    Syntax(String),
    /// 文件里的 `format` 比本代码支持的更新。
    UnsupportedFormat(u32),
    /// 旧版本号在迁移链里缺了一步（程序 bug；`MIGRATIONS` 必须覆盖 `1..SUPPORTED_FORMAT`）。
    MissingMigration(u32),
}

impl ConfigError {
    /// 映射到错误码。core 不知道文件路径，由调用方补。
    pub fn err_code(&self, path: &str) -> crate::ErrCode {
        crate::ErrCode::ConfigParse {
            path: path.to_string(),
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(msg) => write!(f, "syntax: {msg}"),
            Self::UnsupportedFormat(v) => {
                write!(f, "unsupported format {v} (supported: {SUPPORTED_FORMAT})")
            }
            Self::MissingMigration(v) => {
                write!(f, "no migration step from format {v}")
            }
        }
    }
}

/// 一处被夹取的项。
///
/// 必须被报告出来：夹取是"帮用户纠正"，但用户有权知道自己的设置没生效。
/// 静默夹取和静默丢配置一样坏。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClampRecord {
    pub key: &'static str,
    pub from: String,
    pub to: String,
}

/// 解析结果：配置本体 + 被夹取的项。
#[derive(Debug, Clone)]
pub struct ParsedConfig {
    pub settings: Settings,
    /// 空表示所有值都合法。
    pub clamps: Vec<ClampRecord>,
}

/// 从 TOML 文本解析。**不碰磁盘。**
pub fn parse(text: &str) -> Result<ParsedConfig, ConfigError> {
    let mut settings: Settings =
        toml::from_str(text).map_err(|e| ConfigError::Syntax(e.to_string()))?;

    if settings.format > SUPPORTED_FORMAT {
        return Err(ConfigError::UnsupportedFormat(settings.format));
    }

    let migrated = migrate(&mut settings)?;
    let mut clamps = settings.clamp();
    clamps.extend(migrated);
    Ok(ParsedConfig { settings, clamps })
}

/// 迁移一步：把 `from` 版本的配置改写成 `from + 1` 版本，返回要报告给用户的改写项。
///
/// **加新版本的骨架**（F2-12）：`SUPPORTED_FORMAT += 1`，在 [`MIGRATIONS`] 末尾追加
/// `(旧版本号, 函数)`；`parse` 里不再写散装 `if format < ...` 分支。
/// 版本号字段仍叫 `format`（历史名，已进 dump 与旧配置文件，不改名）。
type MigrationStep = fn(&mut Settings) -> Vec<ClampRecord>;

const MIGRATIONS: &[(u32, MigrationStep)] = &[(1, migrate_1_to_2), (2, migrate_2_to_3)];

/// format 1 → 2：行尾默认改为"忽略差异"（把行尾视为格式）。
///
/// 旧默认是「三项忽略全关」；不迁移的话 CRLF/LF 的同文行会被整片判成 Changed。
/// 只在旧版本配置里迁移一次，显式值按新默认走（format 2 起不再改用户值）。
fn migrate_1_to_2(settings: &mut Settings) -> Vec<ClampRecord> {
    if settings.text.ignore_eol {
        return Vec::new();
    }
    settings.text.ignore_eol = true;
    vec![ClampRecord {
        key: "text.ignore_eol",
        from: "false".to_string(),
        to: "true".to_string(),
    }]
}

/// format 2 → 3：主题从英文代号改为界面显示名（内置主题名 + 自定义主题名）。
///
/// 2 及以前 `ui.theme` 与主题表键/`base` 写的是代码名（`light` / `warm` / …）；
/// 3 起配置文件里写的就是界面显示的名字（`浅色` / `暖阳` / 用户自起的名字），
/// 记事本打开即可读改。这里按当前界面语言把旧代号译成显示名。
fn migrate_2_to_3(settings: &mut Settings) -> Vec<ClampRecord> {
    const LEGACY_CODES: &[&str] = &[
        "light", "dark", "warm", "latte", "moran", "sakura", "lotus", "lilac",
        "techblue", "lake", "celadon", "bamboo", "jade", "songshi", "dianqing",
        "qunqing", "night", "obsidian",
    ];
    let lang = settings.ui.language.clone();
    let map = |raw: &str| -> Option<String> {
        LEGACY_CODES
            .iter()
            .position(|c| *c == raw)
            .map(|i| crate::option_spec::builtin_theme_name(i, &lang))
    };
    let mut rec = Vec::new();
    if let Some(new) = map(&settings.ui.theme) {
        rec.push(ClampRecord {
            key: "ui.theme",
            from: settings.ui.theme.clone(),
            to: new.clone(),
        });
        settings.ui.theme = new;
    }
    let old = std::mem::take(&mut settings.themes);
    for (name, mut entry) in old {
        let new_name = match map(&name) {
            Some(n) => {
                rec.push(ClampRecord {
                    key: "themes",
                    from: name.clone(),
                    to: n.clone(),
                });
                n
            }
            None => name,
        };
        if let Some(b) = map(&entry.base) {
            entry.base = b;
        }
        settings.themes.insert(new_name, entry);
    }
    rec
}

/// 沿迁移链把配置逐版升到 [`SUPPORTED_FORMAT`]；缺一步就报 [`ConfigError::MissingMigration`]。
fn migrate(settings: &mut Settings) -> Result<Vec<ClampRecord>, ConfigError> {
    let mut rec = Vec::new();
    while settings.format < SUPPORTED_FORMAT {
        let from = settings.format;
        let Some((_, step)) = MIGRATIONS.iter().find(|(v, _)| *v == from) else {
            return Err(ConfigError::MissingMigration(from));
        };
        rec.extend(step(settings));
        settings.format = from + 1;
    }
    Ok(rec)
}

impl Settings {
    /// 把内置主题名统一成当前界面语言的显示名（`ui.theme` / 主题表键 / `base`）。
    ///
    /// 配置里写的可能是别的语言的内置名（用户从别处抄来，或刚切了界面语言）；
    /// 认出来就换成当前语言的规范写法。自定义主题名不受影响。
    /// 切换 `ui.language` 时也会调用它，所以内存里的 `Settings` 始终是规范形。
    pub fn canonicalize_theme_names(&mut self) -> Vec<ClampRecord> {
        let mut rec = Vec::new();
        let lang = self.ui.language.clone();
        if let Some(idx) = crate::option_spec::builtin_theme_index_of(&self.ui.theme, &lang) {
            let canon = crate::option_spec::builtin_theme_name(idx, &lang);
            if canon != self.ui.theme {
                rec.push(ClampRecord {
                    key: "ui.theme",
                    from: self.ui.theme.clone(),
                    to: canon.clone(),
                });
                self.ui.theme = canon;
            }
        }
        let old = std::mem::take(&mut self.themes);
        let mut kept_direct: Vec<(String, ThemeEntry)> = Vec::new();
        let mut aliased: Vec<(String, String, ThemeEntry)> = Vec::new();
        for (name, mut entry) in old {
            let canon_name = match crate::option_spec::builtin_theme_index_of(&name, &lang) {
                Some(idx) => crate::option_spec::builtin_theme_name(idx, &lang),
                None => name.clone(),
            };
            if !entry.base.is_empty() {
                if let Some(idx) = crate::option_spec::builtin_theme_index_of(&entry.base, &lang) {
                    entry.base = crate::option_spec::builtin_theme_name(idx, &lang);
                }
            }
            if canon_name == name {
                kept_direct.push((name, entry));
            } else {
                aliased.push((name, canon_name, entry));
            }
        }
        // 当前语言写法的条目先落座（那才是用户当前看到的名字）；别的语言写法只补空位。
        for (name, entry) in kept_direct {
            self.themes.insert(name, entry);
        }
        for (orig, canon, entry) in aliased {
            rec.push(ClampRecord {
                key: "themes",
                from: orig,
                to: canon.clone(),
            });
            self.themes.entry(canon).or_insert(entry);
        }
        rec
    }

    /// 把越界值夹回合法范围，并把空字符串还原成默认值。
    ///
    /// 返回被改动的项。规则集中在这里，是为了"范围只有一个出处"——
    /// 分散到各调用方，迟早出现两个地方对同一条规则不一致。
    pub fn clamp(&mut self) -> Vec<ClampRecord> {
        let mut rec = Vec::new();
        let d = Settings::default();

        rec.extend(clamp_u8("diff.level", &mut self.diff.level, 1, 3));
        rec.extend(clamp_u32(
            "diff.crc_sample_mb",
            &mut self.diff.crc_sample_mb,
            1,
            2048,
        ));
        rec.extend(clamp_u32(
            "window.width",
            &mut self.window.width,
            320,
            16384,
        ));
        rec.extend(clamp_u32(
            "window.height",
            &mut self.window.height,
            240,
            16384,
        ));
        rec.extend(clamp_u32("log.keep_days", &mut self.log.keep_days, 1, 3650));
        // 相似度门槛：0 = 关，1000 = 只有完全相同才算"改过"。越界一律夹回。
        rec.extend(clamp_u32("text.pair_min", &mut self.text.pair_min, 0, 1000));

        // 跨字段的两条：手改配置文件时最容易被写坏，而界面只列合法组合，
        // 一进去就会"显示 3、候选只有 1" —— 那看着像控件坏了。
        //
        // ① 定时间隔只允许那五档（与会话规则 `snap_auto_refresh_sec` 同一条，向下对齐：
        //    写 45 秒的人要的是"差不多半分钟"，向上取到 60 会变得比他想的更频繁）。
        let before = self.diff.auto_refresh_sec;
        self.diff.auto_refresh_sec = crate::session_rules::snap_auto_refresh_sec(before);
        if self.diff.auto_refresh_sec != before {
            rec.push(ClampRecord {
                key: "diff.auto_refresh_sec",
                from: before.to_string(),
                to: self.diff.auto_refresh_sec.to_string(),
            });
        }
        if !self.ui.font_ui_size.is_finite() {
            rec.push(ClampRecord {
                key: "ui.font_ui_size",
                from: self.ui.font_ui_size.to_string(),
                to: d.ui.font_ui_size.to_string(),
            });
            self.ui.font_ui_size = d.ui.font_ui_size;
        } else {
            let before = self.ui.font_ui_size;
            self.ui.font_ui_size = before.clamp(9.0, 32.0);
            if (self.ui.font_ui_size - before).abs() > f64::EPSILON {
                rec.push(ClampRecord {
                    key: "ui.font_ui_size",
                    from: before.to_string(),
                    to: self.ui.font_ui_size.to_string(),
                });
            }
        }

        // 空字符串在这里等于"没填"。而不是"故意设成空"——
        // 主题名、语言代码、字体族都没有"空"这个合法值。
        for (key, field, fallback) in [
            ("ui.language", &mut self.ui.language, &d.ui.language),
            (
                "ui.font_content_family",
                &mut self.ui.font_content_family,
                &d.ui.font_content_family,
            ),
        ] {
            if field.trim().is_empty() {
                rec.push(ClampRecord {
                    key,
                    from: String::new(),
                    to: fallback.clone(),
                });
                *field = fallback.clone();
            }
        }

        // 语言代码要能当文件名用（外部 `lang/<tag>.lang`）：手改出带空格/斜杠的写法则退回默认。
        if !crate::lang::valid_tag(&self.ui.language) {
            rec.push(ClampRecord {
                key: "ui.language",
                from: self.ui.language.clone(),
                to: d.ui.language.clone(),
            });
            self.ui.language = d.ui.language.clone();
        }

        // 文本比较的默认值：阈值夹到硬线内，三个枚举空就落默认，
        // 扩展名列表过一遍规整（用户在 TOML 里怎么写都行，落盘统一成规范形）。
        // 超大文件阈值与块大小：**本版固定 128 MB，不可修改**（2026-12-20 搭档定）。
        // 上下界取同一个值 = 128：旧配置里的 5 / 64 拉回 128 并留一条记录。
        rec.extend(clamp_u32(
            "text.huge_file_mb",
            &mut self.text.huge_file_mb,
            crate::text_rules::DEFAULT_HUGE_MB,
            crate::text_rules::HUGE_LIMIT_MB,
        ));
        rec.extend(clamp_u32(
            "text.chunk_mb",
            &mut self.text.chunk_mb,
            crate::text_rules::DEFAULT_CHUNK_MB,
            crate::text_rules::CHUNK_MAX_MB,
        ));
        // 一次性载入：先夹范围，再保证**不小于一块**（比一块还小就没法"整篇载入"）。
        rec.extend(clamp_u32(
            "text.whole_load_mb",
            &mut self.text.whole_load_mb,
            crate::text_rules::WHOLE_LOAD_MIN_MB,
            crate::text_rules::WHOLE_LOAD_MAX_MB,
        ));
        // **整篇上限 ≡ 块大小**（2026-12-08 合并）：整篇就是"一块"，没有第二个量。
        // 字段留着只为让旧配置能读进来；值一律跟着块大小走，差异记一条记录让人看见
        // （不静默改用户的东西，也不给"改它却没反应"的假开关）。
        if self.text.whole_load_mb != self.text.chunk_mb {
            rec.push(ClampRecord {
                key: "text.whole_load_mb",
                from: self.text.whole_load_mb.to_string(),
                to: self.text.chunk_mb.to_string(),
            });
            self.text.whole_load_mb = self.text.chunk_mb;
        }
        // 显示两项：TAB 显示宽度（1..=16）与差异段间距（0..=10），只管显示。
        rec.extend(clamp_u32(
            "text.tab_width",
            &mut self.text.tab_width,
            crate::text_rules::TAB_WIDTH_MIN,
            crate::text_rules::TAB_WIDTH_MAX,
        ));
        rec.extend(clamp_u32(
            "text.diff_gap",
            &mut self.text.diff_gap,
            0,
            crate::text_rules::DIFF_GAP_MAX,
        ));
        for (key, field, fallback) in [
            ("text.encoding", &mut self.text.encoding, &d.text.encoding),
            ("text.align", &mut self.text.align, &d.text.align),
            ("text.inline", &mut self.text.inline, &d.text.inline),
        ] {
            if field.trim().is_empty() {
                rec.push(ClampRecord {
                    key,
                    from: String::new(),
                    to: fallback.clone(),
                });
                *field = fallback.clone();
            }
        }
        let before = self.text.exts.clone();
        self.text.exts = crate::text_rules::normalize_exts(&before);
        if self.text.exts != before {
            rec.push(ClampRecord {
                key: "text.exts",
                from: before,
                to: self.text.exts.clone(),
            });
        }

        // 键位：命令名必须认识、键位必须能被 gpui 解析。
        // 后者尤其要紧——gpui 的 KeyBinding::new 解析失败会 panic，
        // 而键位来自用户可编辑的配置，那等于"一行写错就打不开"。
        let old_map = std::mem::take(&mut self.keymap);
        for (cmd_key, raw) in old_map {
            if crate::CommandId::from_key(&cmd_key).is_none() {
                rec.push(ClampRecord {
                    key: "keymap",
                    from: format!("{cmd_key}={raw}"),
                    to: "removed: unknown command".to_string(),
                });
                continue;
            }
            match crate::command::validate_binding(&raw) {
                Ok(normalized) => {
                    self.keymap.insert(cmd_key, normalized);
                }
                Err(e) => rec.push(ClampRecord {
                    key: "keymap",
                    from: format!("{cmd_key}={raw}"),
                    to: format!("removed: {}", e.detail()),
                }),
            }
        }

        // 日志来源：键必须是 `模块.控件`，值必须是已知级别或 off。
        //
        // 不合法就**丢弃并留痕**，不猜用户想写什么：这里一个字符写错，
        // 表现是"我明明打开了这个日志却一条都没有"，比直接报错难查得多。
        let old_sources = std::mem::take(&mut self.log.sources);
        for (src, raw) in old_sources {
            let level = raw.trim().to_ascii_lowercase();
            if !crate::log_reg::is_valid_source_key(&src) {
                rec.push(ClampRecord {
                    key: "log.sources",
                    from: format!("{src}={raw}"),
                    to: "removed: bad source key".to_string(),
                });
                continue;
            }
            if !crate::log_reg::is_known_level(&level) {
                rec.push(ClampRecord {
                    key: "log.sources",
                    from: format!("{src}={raw}"),
                    to: "removed: unknown level".to_string(),
                });
                continue;
            }
            self.log.sources.insert(src, level);
        }

        // 密度档只认三个已知值。写错了不是夹到边界而是退回默认：
        // 它没有大小顺序，夹取没有意义。
        const DENSITIES: [&str; 3] = ["compact", "normal", "comfortable"];
        if !DENSITIES.contains(&self.ui.density.as_str()) {
            rec.push(ClampRecord {
                key: "ui.density",
                from: self.ui.density.clone(),
                to: d.ui.density.clone(),
            });
            self.ui.density = d.ui.density.clone();
        }

        // 最近会话的取法也只认两个已知值（同密度：没有大小顺序，退回默认而不是夹取）。
        const RECENT_MODES: [&str; 2] = ["count", "days"];
        if !RECENT_MODES.contains(&self.ui.recent_mode.as_str()) {
            rec.push(ClampRecord {
                key: "ui.recent_mode",
                from: self.ui.recent_mode.clone(),
                to: d.ui.recent_mode.clone(),
            });
            self.ui.recent_mode = d.ui.recent_mode.clone();
        }

        // 日期格式：同样只认三个已知值，写错退回默认（没有排序意义的枚举不做边界夹取）。
        const DATETIME_FORMATS: [&str; 3] = ["system", "iso8601", "relative"];
        if !DATETIME_FORMATS.contains(&self.ui.datetime_format.as_str()) {
            rec.push(ClampRecord {
                key: "ui.datetime_format",
                from: self.ui.datetime_format.clone(),
                to: d.ui.datetime_format.clone(),
            });
            self.ui.datetime_format = d.ui.datetime_format.clone();
        }

        // 删除方式同理：不认识的写法退回「回收站优先」。
        const DELETE_MODES: [&str; 3] = ["recycle", "recycle_else_permanent", "permanent"];
        if !DELETE_MODES.contains(&self.file_ops.delete_mode.as_str()) {
            rec.push(ClampRecord {
                key: "file_ops.delete_mode",
                from: self.file_ops.delete_mode.clone(),
                to: d.file_ops.delete_mode.clone(),
            });
            self.file_ops.delete_mode = d.file_ops.delete_mode.clone();
        }

        // 主题名：配置文件里写的应当是当前界面语言的显示名；用户抄了别的语言写法
        // （`Light` 等）先统一成当前语言，再往下校验。
        let lang = self.ui.language.clone();
        rec.extend(self.canonicalize_theme_names());
        let default_theme = crate::option_spec::builtin_theme_name(0, &lang);

        // 主题表：名字 / 基底 / 角色键 / 色值都要能认。坏项剔除并如实留痕，不静默。
        // - 内置主题的条目只能是"覆盖"（base 强制清空）；
        // - 非内置主题必须有 base（否则它没有可解析的色板），自指 / 找不到的基底退回默认主题；
        // - 颜色值统一成小写 `#rrggbb`，未知角色键直接丢弃。
        let old_themes = std::mem::take(&mut self.themes);
        let mut kept: BTreeMap<String, ThemeEntry> = BTreeMap::new();
        for (name, entry) in old_themes {
            let builtin_idx = crate::option_spec::builtin_theme_index_of(&name, &lang);
            if builtin_idx.is_none() && !crate::option_spec::valid_theme_name(&name) {
                rec.push(ClampRecord {
                    key: "themes",
                    from: name.clone(),
                    to: "removed: bad theme name".to_string(),
                });
                continue;
            }
            let mut base = entry.base.trim().to_string();
            if builtin_idx.is_some() {
                base.clear();
            } else if base.is_empty() {
                rec.push(ClampRecord {
                    key: "themes",
                    from: name.clone(),
                    to: "removed: custom theme needs base".to_string(),
                });
                continue;
            } else if base == name {
                rec.push(ClampRecord {
                    key: "themes",
                    from: format!("{name}.base={base}"),
                    to: default_theme.clone(),
                });
                base = default_theme.clone();
            } else if let Some(bidx) = crate::option_spec::builtin_theme_index_of(&base, &lang) {
                base = crate::option_spec::builtin_theme_name(bidx, &lang);
            } else if !crate::option_spec::valid_theme_name(&base) {
                rec.push(ClampRecord {
                    key: "themes",
                    from: format!("{name}.base={base}"),
                    to: default_theme.clone(),
                });
                base = default_theme.clone();
            }
            let mut colors: BTreeMap<String, String> = BTreeMap::new();
            for (rk, raw) in entry.colors {
                let known = crate::foundation::theme::Role::ALL
                    .iter()
                    .any(|r| r.key() == rk);
                if !known {
                    rec.push(ClampRecord {
                        key: "themes",
                        from: format!("{name}.{rk}"),
                        to: "removed: unknown role".to_string(),
                    });
                    continue;
                }
                match crate::option_spec::normalize_hex_color(&raw) {
                    Some(hex) => {
                        colors.insert(rk, hex);
                    }
                    None => rec.push(ClampRecord {
                        key: "themes",
                        from: format!("{name}.{rk}={raw}"),
                        to: "removed: bad color".to_string(),
                    }),
                }
            }
            if base.is_empty() && colors.is_empty() {
                continue; // 空覆盖 = 没改，不留空表
            }
            kept.insert(name, ThemeEntry { base, colors });
        }
        // 基底指向不存在的自定义主题：退回默认主题（先收齐再查，允许基底写在后头）。
        let names: Vec<String> = kept.keys().cloned().collect();
        for entry in kept.values_mut() {
            if entry.base.is_empty() {
                continue;
            }
            let base_is_builtin =
                crate::option_spec::builtin_theme_index_of(&entry.base, &lang).is_some();
            if !base_is_builtin && !names.iter().any(|n| n == &entry.base) {
                rec.push(ClampRecord {
                    key: "themes",
                    from: format!("base={}", entry.base),
                    to: default_theme.clone(),
                });
                entry.base = default_theme.clone();
            }
        }
        self.themes = kept;

        // 当前主题必须指向内置主题或已登记的自定义主题；认不出退回默认主题。
        let theme_ok = crate::option_spec::builtin_theme_index_of(&self.ui.theme, &lang).is_some()
            || self
                .themes
                .get(&self.ui.theme)
                .map(|e| !e.base.is_empty())
                .unwrap_or(false);
        if !theme_ok {
            let from = self.ui.theme.clone();
            rec.push(ClampRecord {
                key: "ui.theme",
                from,
                to: default_theme.clone(),
            });
            self.ui.theme = default_theme;
        }

        rec
    }

    /// 拉平成 `(键, 值)` 列表。
    ///
    /// 用途只有一个：`--dump-state` 与选项窗口要能遍历全部配置项。
    /// 键名是**对外接口**（会被脚本断言、会被写进日志），改名按破坏性变更处理。
    pub fn flatten(&self) -> Vec<(&'static str, String)> {
        vec![
            ("format", self.format.to_string()),
            ("ui.language", self.ui.language.clone()),
            ("ui.theme", self.ui.theme.clone()),
            (
                "ui.theme_autosave_on_apply",
                self.ui.theme_autosave_on_apply.to_string(),
            ),
            ("ui.font_ui_size", self.ui.font_ui_size.to_string()),
            ("ui.font_ui_family", self.ui.font_ui_family.clone()),
            (
                "ui.font_content_family",
                self.ui.font_content_family.clone(),
            ),
            (
                "ui.font_content_size",
                self.ui.font_content_size.to_string(),
            ),
            ("ui.font_unified", self.ui.font_unified.to_string()),
            ("ui.density", self.ui.density.clone()),
            ("ui.recent_mode", self.ui.recent_mode.clone()),
            (
                "ui.hide_result_dialogs",
                self.ui.hide_result_dialogs.to_string(),
            ),
            ("ui.datetime_format", self.ui.datetime_format.clone()),
            ("file_ops.delete_mode", self.file_ops.delete_mode.clone()),
            (
                "file_ops.backup_before_copy",
                self.file_ops.backup_before_copy.to_string(),
            ),
            (
                "file_ops.confirm_overwrite",
                self.file_ops.confirm_overwrite.to_string(),
            ),
            ("diff.level", self.diff.level.to_string()),
            ("diff.crc_sample_mb", self.diff.crc_sample_mb.to_string()),
            ("diff.tolerance_sec", self.diff.tolerance_sec.to_string()),
            (
                "diff.case_sensitive_sort",
                self.diff.case_sensitive_sort.to_string(),
            ),
            ("diff.verify_cache", self.diff.verify_cache.to_string()),
            ("diff.auto_refresh_sec", self.diff.auto_refresh_sec.to_string()),
            (
                "diff.exclude_system_files",
                self.diff.exclude_system_files.to_string(),
            ),
            (
                "diff.exclude_system_folders",
                self.diff.exclude_system_folders.to_string(),
            ),
            ("text.encoding", self.text.encoding.clone()),
            ("text.huge_file_mb", self.text.huge_file_mb.to_string()),
            ("text.chunk_mb", self.text.chunk_mb.to_string()),
            ("text.whole_load_mb", self.text.whole_load_mb.to_string()),
            ("text.align", self.text.align.clone()),
            ("text.inline", self.text.inline.clone()),
            (
                "text.ignore_whitespace",
                self.text.ignore_whitespace.to_string(),
            ),
            ("text.ignore_case", self.text.ignore_case.to_string()),
            ("text.ignore_eol", self.text.ignore_eol.to_string()),
            ("text.pair_min", self.text.pair_min.to_string()),
            ("text.huge_warn", self.text.huge_warn.to_string()),
            ("text.show_ws", self.text.show_ws.to_string()),
            ("text.wrap_cols", self.text.wrap_cols.to_string()),
            ("text.tab_width", self.text.tab_width.to_string()),
            ("text.diff_gap", self.text.diff_gap.to_string()),
            ("text.dirty_budget_mb", self.text.dirty_budget_mb.to_string()),
            ("text.exts", self.text.exts.clone()),
            ("window.width", self.window.width.to_string()),
            ("window.height", self.window.height.to_string()),
            ("window.maximized", self.window.maximized.to_string()),
            (
                "log.session_keep_days",
                self.log.session_keep_days.to_string(),
            ),
            (
                "log.session_keep_count",
                self.log.session_keep_count.to_string(),
            ),
            ("log.keep_days", self.log.keep_days.to_string()),
            ("log.dir", self.log.dir.clone()),
            (
                "log.sources",
                self.log
                    .sources
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join(","),
            ),
        ]
    }
}

/// 首次运行写出去的默认文件。
///
/// **手写模板，不用 `toml::to_string`**：用序列化生成没有注释，而这个文件的
/// 第一读者是「想手改配置的用户」，注释就是它存在的意义。
///
/// 代价是模板与结构体可能漂——所以有一条测试盯着：
/// `parse(default_template())` 必须等于 `Settings::default()`。
pub fn default_template() -> String {
    // 模板放资源文件，不写成字符串字面量，三个原因：
    // 1. 它是**用户要读要改的文本**，放 .toml 里用户能照着改，写在代码里只有开发者看得见；
    // 2. G-6 判据是「core 不许含中文字符串」，中文注释写在 .rs 里会破线（实测一次 14 处）；
    // 3. 资源文件将来可以整体翻译成多语言，字符串字面量只能靠键表逐条拆。
    //
    // 与结构体漂移的风险由测试盯着：parse(default_template()) 必须等于 Settings::default()。
    include_str!("../../assets/default_config.toml").to_string()
}

// ---------- 宽松反序列化 ----------

/// 接受 `18` 与 `18.0` 两种写法的数字。
///
/// 不这么做的话，用户手改出 `font_ui_size = 18` 就会让**整份配置**判成损坏——
/// 为一个无害的写法丢掉所有设置，不合理。
fn lenient_f64<'de, D>(d: D) -> Result<f64, D::Error>
where
    D: Deserializer<'de>,
{
    struct NumVisitor;

    impl<'de> serde::de::Visitor<'de> for NumVisitor {
        type Value = f64;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a number (integer or float)")
        }

        fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<f64, E> {
            Ok(v)
        }
        fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<f64, E> {
            Ok(v as f64)
        }
        fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<f64, E> {
            Ok(v as f64)
        }
    }

    d.deserialize_any(NumVisitor)
}

// ---------- 夹取小工具 ----------

fn clamp_u8(key: &'static str, v: &mut u8, lo: u8, hi: u8) -> Option<ClampRecord> {
    if *v >= lo && *v <= hi {
        return None;
    }
    let from = v.to_string();
    *v = (*v).clamp(lo, hi);
    Some(ClampRecord {
        key,
        from,
        to: v.to_string(),
    })
}

fn clamp_u32(key: &'static str, v: &mut u32, lo: u32, hi: u32) -> Option<ClampRecord> {
    if *v >= lo && *v <= hi {
        return None;
    }
    let from = v.to_string();
    *v = (*v).clamp(lo, hi);
    Some(ClampRecord {
        key,
        from,
        to: v.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **出厂值**：超大文件 128 MB、块 128 MB（2026-12-20 对齐；块此前为 64）。
    ///
    /// 128 是"提示线"（不是能不能打开的上限）；块大小是**唯一输入**：
    /// 地址粒度、驻留预算、预取量都从它推；整篇上限 ≡ 块大小（≤128 MB 整篇比较，
    /// >128 MB 按 128 MB 块读且默认只读）。
    #[test]
    fn factory_values_for_huge_and_chunk() {
        let s = Settings::default();
        assert_eq!(s.text.huge_file_mb, 128);
        assert_eq!(s.text.chunk_mb, 128);
        assert_eq!(s.text.chunk_mb, crate::text_rules::DEFAULT_CHUNK_MB);
        assert_eq!(s.text.chunk_mb, s.text.huge_file_mb, "块大小与超大文件阈值同线");
    }

    /// 显示两项（TAB 宽度 1..=16 默认 4 / 差异段间距 0..=10 默认 2）：可调、越界被拒或被夹。
    #[test]
    fn display_options_default_and_bounds() {
        let mut s = Settings::default();
        assert_eq!(s.text.tab_width, 4);
        assert_eq!(s.text.diff_gap, 2);
        assert!(crate::option_spec::apply(&mut s, "text.tab_width", "8").is_ok());
        assert_eq!(s.text.tab_width, 8);
        assert!(crate::option_spec::apply(&mut s, "text.tab_width", "0").is_err());
        assert!(crate::option_spec::apply(&mut s, "text.tab_width", "17").is_err());
        assert!(crate::option_spec::apply(&mut s, "text.diff_gap", "0").is_ok());
        assert_eq!(s.text.diff_gap, 0);
        assert!(crate::option_spec::apply(&mut s, "text.diff_gap", "11").is_err());
        // 手改越界 → clamp 拉回并留痕
        s.text.tab_width = 99;
        s.text.diff_gap = 99;
        let recs = s.clamp();
        assert_eq!(s.text.tab_width, 16);
        assert_eq!(s.text.diff_gap, 10);
        assert!(recs.iter().any(|r| r.key == "text.tab_width"));
        assert!(recs.iter().any(|r| r.key == "text.diff_gap"));
    }

    /// **整篇上限 ≡ 块大小**（2026-12-08 合并）：整篇就是一块，不再有第二个量。
    ///
    /// 以前它是独立可调的项，但文本页根本不用它判边界（边界 = 块大小），
    /// 于是"调了没反应"。现在值一律跟着块大小，差异留一条记录。
    #[test]
    fn whole_load_equals_chunk_after_clamp() {
        let mut s = Settings::default();
        assert_eq!(s.text.whole_load_mb, s.text.chunk_mb);
        // 旧配置文件里写成别的值 → clamp 拉回块大小（本版块固定 128），并**留一条记录**
        s.text.whole_load_mb = 3;
        let recs = s.clamp();
        assert_eq!(s.text.whole_load_mb, 128, "整篇上限要跟着块大小");
        assert!(
            recs.iter().any(|r| r.key == "text.whole_load_mb"),
            "拉回时必须有记录"
        );
        // 它已退役：界面/CLI 一律拒绝（只有旧配置文件能带着它进来）
        assert!(
            crate::option_spec::apply(&mut s, "text.whole_load_mb", "256").is_err(),
            "退役项不该还能从界面/CLI 改"
        );
    }

    /// 块大小：**本版固定 128 MB，不可修改**（2026-12-20 搭档定）。
    ///
    /// 界面只读；CLI/导入走 `apply`，非 128 的整数值一律范围报错；
    /// 手改配置文件写成旧值（64）或别的值 → clamp 拉回 128 并留记录。
    #[test]
    fn chunk_mb_is_fixed_at_128_in_this_version() {
        let mut s = Settings::default();
        assert_eq!(s.text.chunk_mb, 128);
        assert!(crate::option_spec::apply(&mut s, "text.chunk_mb", "128").is_ok());
        for v in ["0", "8", "64", "129"] {
            assert!(
                crate::option_spec::apply(&mut s, "text.chunk_mb", v).is_err(),
                "{v} 不该被接受"
            );
        }
        // 旧配置 / 手改写出 64 或 999 → clamp 拉回 128 并留记录
        for old in [64u32, 999] {
            s.text.chunk_mb = old;
            let recs = s.clamp();
            assert_eq!(s.text.chunk_mb, 128);
            assert!(
                recs.iter().any(|r| r.key == "text.chunk_mb"),
                "拉回时必须留记录"
            );
        }
    }

    /// 超大文件阈值：**本版固定 128 MB，不可修改**（2026-12-20 搭档定）。
    #[test]
    fn huge_threshold_is_fixed_at_128_in_this_version() {
        let mut s = Settings::default();
        assert!(crate::option_spec::apply(&mut s, "text.huge_file_mb", "128").is_ok());
        for v in ["0", "5", "32", "64", "129"] {
            assert!(
                crate::option_spec::apply(&mut s, "text.huge_file_mb", v).is_err(),
                "{v} 不该被接受"
            );
        }
        // 旧配置里的 5 → clamp 拉回 128 并留记录
        s.text.huge_file_mb = 5;
        let recs = s.clamp();
        assert_eq!(s.text.huge_file_mb, 128);
        assert!(recs.iter().any(|r| r.key == "text.huge_file_mb"));
    }

    use super::*;

    #[test]
    fn default_template_matches_struct_defaults() {
        // 这条测试是模板与结构体不漂的唯一保证。模板改了忘了改 Default，
        // 或者反过来，它都会红。
        let parsed = parse(&default_template()).expect("默认模板必须能被自己解析");
        assert_eq!(parsed.settings, Settings::default());
        assert!(
            parsed.clamps.is_empty(),
            "默认模板不该产生夹取：{:?}",
            parsed.clamps
        );
    }

    /// `diff.auto_refresh_level` 已经删掉：老配置文件里带着它**不能读失败**。
    ///
    /// 这条踩过的坑是反过来的：早先少一个键会让整条记录读失败（`serde(default)`
    /// 就是为了这个加的）。这里确认"多一个键"是无害的——用户不会因为升级就丢配置。
    #[test]
    fn stale_timer_level_key_in_config_is_ignored() {
        let parsed = parse("[diff]\nlevel = 2\nauto_refresh_sec = 60\nauto_refresh_level = 3\n").unwrap();
        assert_eq!(parsed.settings.diff.level, 2);
        assert_eq!(parsed.settings.diff.auto_refresh_sec, 60);
        assert!(
            parsed.clamps.is_empty(),
            "没有需要夹取的东西了：{:?}",
            parsed.clamps
        );
    }

    #[test]
    fn clamp_snaps_the_timer_interval_to_an_allowed_step() {
        // 只允许 0/60/120/300/600，且**向下**对齐（写 45 秒的人要的是"差不多半分钟"，
        // 向上取到 60 会变得比他想的更频繁）。
        let parsed = parse("[diff]\nauto_refresh_sec = 45\n").unwrap();
        assert_eq!(parsed.settings.diff.auto_refresh_sec, 0);
        let parsed = parse("[diff]\nauto_refresh_sec = 700\n").unwrap();
        assert_eq!(parsed.settings.diff.auto_refresh_sec, 600);
        // 合法值原样留着，不能被"夹"出记录。
        let parsed = parse("[diff]\nauto_refresh_sec = 300\n").unwrap();
        assert_eq!(parsed.settings.diff.auto_refresh_sec, 300);
        assert!(parsed.clamps.is_empty(), "{:?}", parsed.clamps);
    }

    #[test]
    fn missing_fields_fall_back_to_default() {
        let parsed = parse("format = 1\n").unwrap();
        assert_eq!(parsed.settings, Settings::default());
    }

    #[test]
    fn datetime_and_file_ops_clamp_unknown_enum_values() {
        let parsed = parse(
            "[ui]\ndatetime_format = \"weird\"\n[file_ops]\ndelete_mode = \"nope\"\nbackup_before_copy = false\nconfirm_overwrite = false\n",
        )
        .unwrap();
        assert_eq!(parsed.settings.ui.datetime_format, "system");
        assert_eq!(parsed.settings.file_ops.delete_mode, "recycle");
        assert!(!parsed.settings.file_ops.backup_before_copy);
        assert!(!parsed.settings.file_ops.confirm_overwrite);
        assert_eq!(parsed.clamps.len(), 2, "{:?}", parsed.clamps);
    }

    #[test]
    fn new_option_specs_apply_to_settings() {
        let mut s = Settings::default();
        for (k, v) in [
            ("ui.datetime_format", "relative"),
            ("file_ops.delete_mode", "permanent"),
            ("file_ops.backup_before_copy", "false"),
            ("file_ops.confirm_overwrite", "false"),
        ] {
            crate::option_spec::apply(&mut s, k, v).unwrap_or_else(|e| panic!("{k}: {e}"));
        }
        assert_eq!(s.ui.datetime_format, "relative");
        assert_eq!(s.file_ops.delete_mode, "permanent");
        assert!(!s.file_ops.backup_before_copy);
        assert!(!s.file_ops.confirm_overwrite);
        assert!(crate::option_spec::apply(&mut s, "ui.datetime_format", "nope").is_err());
        assert!(crate::option_spec::apply(&mut s, "file_ops.delete_mode", "nope").is_err());
    }

    #[test]
    fn empty_file_parses_to_default() {
        let parsed = parse("").unwrap();
        assert_eq!(parsed.settings, Settings::default());
    }

    #[test]
    fn clamps_out_of_range_values() {
        let parsed = parse(
            r#"
format = 1
[diff]
level = 9
crc_sample_mb = 99999
[ui]
font_ui_size = 100.0
"#,
        )
        .unwrap();
        assert_eq!(parsed.settings.diff.level, 3);
        assert_eq!(parsed.settings.diff.crc_sample_mb, 2048);
        assert_eq!(parsed.settings.ui.font_ui_size, 32.0);
        let keys: Vec<_> = parsed.clamps.iter().map(|c| c.key).collect();
        assert!(keys.contains(&"diff.level"));
        assert!(keys.contains(&"diff.crc_sample_mb"));
        assert!(keys.contains(&"ui.font_ui_size"));
    }

    #[test]
    fn accepts_integer_for_float_field() {
        // 用户手改出 `18` 不该判整份损坏。
        let parsed = parse("format = 1\n[ui]\nfont_ui_size = 20\n").unwrap();
        assert_eq!(parsed.settings.ui.font_ui_size, 20.0);
        assert!(parsed.clamps.is_empty());
    }

    #[test]
    fn empty_strings_fall_back() {
        let parsed = parse(
            r#"
format = 1
[ui]
language = "  "
theme = ""
"#,
        )
        .unwrap();
        assert_eq!(parsed.settings.ui.language, "zh-CN");
        assert_eq!(parsed.settings.ui.theme, "浅色", "空主题名落回默认语言的第一个内置主题");
        assert_eq!(parsed.clamps.len(), 2);
    }

    #[test]
    fn rejects_syntax_error() {
        let err = parse("format = = 1").unwrap_err();
        assert!(matches!(err, ConfigError::Syntax(_)));
    }

    #[test]
    fn rejects_wrong_type() {
        let err = parse("format = 1\n[window]\nwidth = \"wide\"\n").unwrap_err();
        assert!(matches!(err, ConfigError::Syntax(_)));
    }

    #[test]
    fn rejects_future_format() {
        let err = parse("format = 99\n").unwrap_err();
        assert_eq!(err, ConfigError::UnsupportedFormat(99));
    }

    /// F2-12：旧版本配置沿迁移链升到当前版本，且只迁移一次（当前版本不再改用户值）。
    #[test]
    fn old_format_migrates_through_the_chain_once() {
        let old = parse("format = 1\n[text]\nignore_eol = false\n").unwrap();
        assert_eq!(old.settings.format, SUPPORTED_FORMAT, "版本要升到当前");
        assert!(old.settings.text.ignore_eol, "format 1 的 ignore_eol 要迁成 true");
        assert!(
            old.clamps.iter().any(|c| c.key == "text.ignore_eol"),
            "迁移要如实报告：{:?}",
            old.clamps
        );

        // 当前版本的显式 false 不再被改（迁移只对旧版本生效）。
        let cur = parse(&format!("format = {SUPPORTED_FORMAT}\n[text]\nignore_eol = false\n")).unwrap();
        assert!(!cur.settings.text.ignore_eol);
        assert!(cur.clamps.iter().all(|c| c.key != "text.ignore_eol"));
        // 已经默认 true 的旧配置不重复报告。
        let already = parse("format = 1\n[text]\nignore_eol = true\n").unwrap();
        assert_eq!(already.settings.format, SUPPORTED_FORMAT);
        assert!(already.clamps.iter().all(|c| c.key != "text.ignore_eol"));
    }

    /// F2-12：迁移链必须覆盖 `1..SUPPORTED_FORMAT` 的每一版；缺步要报错，不静默跳版。
    #[test]
    fn format_2_theme_codes_migrate_to_display_names() {
        // format 2 的老配置用英文代号（warm / sakura / light）当主题名；
        // format 3 起配置里写界面显示名，迁移按当前界面语言译过去并留痕。
        let old = parse(
            "format = 2\n[ui]\ntheme = \"warm\"\n[themes.MyTheme]\nbase = \"sakura\"\n[themes.MyTheme.colors]\nsurface = \"#010203\"\n[themes.light.colors]\naccent = \"#112233\"\n",
        )
        .unwrap();
        assert_eq!(old.settings.ui.theme, "暖阳");
        assert_eq!(old.settings.themes["MyTheme"].base, "樱粉");
        assert_eq!(old.settings.themes["浅色"].colors["accent"], "#112233");
        assert!(
            old.clamps.iter().any(|r| r.key == "ui.theme"),
            "迁移要留痕：{:?}",
            old.clamps
        );
    }

    #[test]
    fn switching_language_renames_builtin_themes_and_keeps_custom_names() {
        let mut s = Settings::default();
        assert_eq!(s.ui.theme, "浅色");
        s.themes.insert(
            "我的主题".into(),
            ThemeEntry {
                base: "浅色".into(),
                colors: BTreeMap::new(),
            },
        );
        crate::option_spec::apply(&mut s, "ui.language", "en-US").unwrap();
        assert_eq!(s.ui.theme, "Light", "内置主题名跟着界面语言走");
        assert!(s.themes.contains_key("我的主题"), "自定义名字不翻译");
        assert_eq!(s.themes["我的主题"].base, "Light", "基底的内置名也译过去");
    }

    #[test]
    fn migration_chain_covers_every_supported_version() {
        for v in 1..SUPPORTED_FORMAT {
            assert!(
                MIGRATIONS.iter().any(|(from, _)| *from == v),
                "缺少 format {v} → {} 的迁移步",
                v + 1
            );
            let mut s = Settings::default();
            s.format = v;
            let rec = migrate(&mut s).expect("链上每一版都要能迁到当前");
            assert_eq!(s.format, SUPPORTED_FORMAT);
            let _ = rec;
        }
        let mut zero = Settings::default();
        zero.format = 0;
        assert_eq!(migrate(&mut zero), Err(ConfigError::MissingMigration(0)));
    }

    #[test]
    fn unknown_keys_are_ignored_not_fatal() {
        // 旧版本里被删掉的键、或用户手写错的键，都不该让整份配置失效。
        // format 1 的老代号 \"dark\" 会在迁移链里译成当前语言的显示名。
        let parsed = parse("format = 1\n[ui]\ntheme = \"dark\"\ngone_in_v2 = true\n").unwrap();
        assert_eq!(parsed.settings.ui.theme, "深色");
    }

    #[test]
    fn flatten_covers_every_documented_key() {
        let flat = Settings::default().flatten();
        // 49 项：format + ui×12（含 datetime_format / theme_autosave_on_apply）+ file_ops×3
        // + diff×8 + text×17（含 chunk_mb / whole_load_mb / dirty_budget_mb / pair_min /
        // tab_width / diff_gap）+ window×3 + session×2 + log×3。主题表 `themes` 不进 flatten（同 keymap）。
        assert_eq!(flat.len(), 49, "登记项数变了就同步文档");
        for (k, _) in &flat {
            assert!(!k.is_empty());
        }
    }

    #[test]
    fn nan_font_size_falls_back() {
        // TOML 没有 NaN 字面量，但夹取逻辑要能挡住非有限值（防止别处构造出脏数据）。
        let mut s = Settings::default();
        s.ui.font_ui_size = f64::NAN;
        let rec = s.clamp();
        assert_eq!(s.ui.font_ui_size, 18.0);
        assert_eq!(rec.len(), 1);
    }
}
