//! 文本比较会话的规则（编码 / 超大文件 / 对齐 / 行内粒度 / 三项忽略）。
//!
//! ## 为什么单独一个模块、却挂在 [`crate::SessionRules`] 里
//!
//! 旧栈是**一条记录、两套字段**（文件夹与文本各用其中子集，`03-§10.2`）。
//! 照这个来的话，会话记录只有一处 `rules`，进程里也只有一条传递路径
//! （草稿、文档、历史记录都用它），不必为文本再造一条。
//! 但两套字段关心的东西完全不同，混在一个 struct 里读代码要来回跳，
//! 所以**数据结构上分一层**：`SessionRules.text` 是这套，文件夹字段仍在外面。
//!
//! ## 默认值全部来自真实使用
//!
//! 每个"为什么是这个默认值"写在字段上方——那是被磨出来的，不是随手填的。

/// 超大文件阈值的**软件硬线**（MB）。超过它一律按超大文件处理，用户不能越过。
pub const HUGE_LIMIT_MB: u32 = 128;
/// 超大文件的出厂阈值（MB）：**本版固定 128，不可修改**（2026-12-20 搭档定）。
///
/// 这条线是**默认策略**，不是"能不能打开"——能不能打开由内存预算（`pc_core::budget`）
/// 与只读/可写分档决定。界面只读、配置/导入里的其它值都被夹回 128；
/// 放开往上/往下调（含多系统/多芯片适配）等下一版。
/// 配对相似度门槛的出厂值（0..=1000 的 Dice 分）。
///
/// 300 = "共同词不到三分之一"就不配成"改过"。实测基准文件：
/// 450 会把 40 对"一行换一行"拆成删+加（表长 40 行），300 只拆 22 对，段数一档不变。
pub const DEFAULT_PAIR_MIN: u32 = crate::text::align::PAIR_MIN;

pub const DEFAULT_HUGE_MB: u32 = 128;
/// 块大小的**默认值**（MB）。真值在设置里（`text.chunk_mb`），这里只作出厂值。
///
/// 出厂 128，与超大文件阈值（[`DEFAULT_HUGE_MB`]）对齐（2026-12-20 搭档定）：
/// ≤ 128 MB 整篇一次载入、比较一次给全；> 128 MB 按 128 MB 块读且默认只读。
/// 它同时决定地址粒度（`X%-Y-Z` 的 Y）、扫描网格、驻留预算，
/// **本版固定 128 MB，不可修改**（界面只读、配置/导入里的其它值夹回 128）。
pub const DEFAULT_CHUNK_MB: u32 = 128;

/// 文本比较页的单侧文件上限（字节）：**128 MB**（= 本版固定的块大小）。
///
/// PlainCompare 的文本比较页只有整篇一条路（无分块/流式支线）：两侧都要整篇读进内存，
/// 超过上限的文件**直接拒绝比较**（2026-12-30 搭档定，PlainCompare 独有；V2 有分块、没有这条限制）。
/// 拒不读盘、不建文本页，只在页面上说一句话：
/// - 打开前：路径校验给 `PathProblem::TooLarge`（`problems_of`）；
/// - 文件门面：`FileManager` 的载入上限同取这一条线（`OpenError::TooLarge`），
///   重载/绕过界面的调用同样守住。
///
/// 边界：**`== 128 MB` 仍可比较**（`s195` 的 128 MB 夹具），只有严格大于才拒绝。
pub const TEXT_LOAD_MAX_BYTES: u64 = DEFAULT_CHUNK_MB as u64 * 1024 * 1024;

/// **一次性完整载入**的上限（MB）：意愿值，默认 128。
///
/// 与 [`DEFAULT_HUGE_MB`] 是两件事，别并：
///
/// - 这一条管**怎么读**：≤ 它 → 一次读进内存，比较一次给全、全文搜索可用；
/// - `huge_file_mb` 管**提示**：≥ 它 → 提醒保存会重写整个文件（不决定只读）。
///
/// 128 是**意愿上限**，不是每台机器都吃这个量：实际载入量 =
/// `min(它, budget.available() × 1000 ÷ writable_permille)`（见
/// `pc_core::budget::Budget::whole_load_cap`）。8 GB 空机算出来约 340 MB、
/// 4 GB 空机约 68 MB——同一份配置在两种机器上给不同的实际量，
/// 配置项才不会"只在小机器上出事"。
pub const DEFAULT_WHOLE_LOAD_MB: u32 = 128;

/// 脏行临时区的**出厂上限**（MB，两侧池化共享）。
///
/// 它护的是"编辑过程中"那部分内存：用户改过的行要留在游标里（块被驱逐后靠它
/// 把改动盖回去），所以它随**改动量**涨，与文件多大无关。
///
/// 128 MB 的数怎么来的（2026-11-21 与搭档定）：整程序峰值 = 驻留窗口 20 MB/侧
/// + 编辑器行副本 20 MB/侧 + 保存时单元与解码副本 ≈ 30 MB + 本项。
/// 本项 128 MB 时峰值 ≈ 240 MB，在"空闲 1 GB"的机器上很安全；
/// 而且它比"按 4 GB 安全阀切一半"更准：护的是**分配失败**（会丢编辑），
/// 不是别的进程内存（Rust 不会写坏别人的地址空间）。
pub const DEFAULT_DIRTY_BUDGET_MB: u32 = 128;
/// 脏行预算允许的范围（MB）：下限给一次大粘贴留余地，上限防"设成 4 GB 等于没设"。
pub const DIRTY_BUDGET_MIN_MB: u32 = 8;
pub const DIRTY_BUDGET_MAX_MB: u32 = 1024;

/// TAB 显示宽度的出厂值（旧层 OPT-E-11）：展开到下一个 `tab_width` 的倍数。
///
/// **只管显示**（画行、列定位、软换行宽度、反缩进单位），不改变文件内容与比较结论。
pub const DEFAULT_TAB_WIDTH: u32 = 4;
pub const TAB_WIDTH_MIN: u32 = 1;
pub const TAB_WIDTH_MAX: u32 = 16;

/// 差异段之间的间距行数（旧层 OPT-E-12 / TD-048「分段间距 2」）。
///
/// **只管显示**：连续非 `Same` 行构成一个差异段，段首上方留出 `diff_gap` 行高的空白，
/// 让相邻差异段一眼能分清；不占行号、不改对齐、不改编辑坐标。0 = 不留间距。
///
/// **本版固定为 0（2026-12-27 搭档定）**：空白带不要了，配置里不再暴露这一项；
/// 字段、`clamp_diff_gap`、渲染留白与 `gap_before_row` 都原样保留，将来要开回来只改这里。
pub const DEFAULT_DIFF_GAP: u32 = 0;
/// 编辑过程中是否保留备份（`text.keep_backup`）的出厂值：**false**（保存成功后删备份、不留）。
pub const DEFAULT_KEEP_BACKUP: bool = false;
/// 间距行数的上限（留白机制保留，当前[`clamp_diff_gap`]恒返回 0，不生效）。
pub const DIFF_GAP_MAX: u32 = 10;

/// 一次性载入允许的范围（MB）。
///
/// - 小于 1 MB：连一个小配置文件都要走分块，白白多一层；
/// - 大于 64 MB：一次读 64 MB 在 HDD 上要半秒、现表示下要 288 MB 内存，开文件时肉眼可见地卡。
pub const WHOLE_LOAD_MIN_MB: u32 = 1;
pub const WHOLE_LOAD_MAX_MB: u32 = 256;

/// 块大小的范围常量（MB）：物理上限（读一块上百毫秒 / 驻留过大）。
///
/// **本版固定使用 [`DEFAULT_CHUNK_MB`] = 128**（2026-12-20 搭档定）：配置与导入的
/// 其它值都被夹回 128，`option_spec` 的范围也是 128..=128；这两个常量保留给
/// 派生测试与下一版放开时用。
pub const CHUNK_MIN_MB: u32 = 1;
pub const CHUNK_MAX_MB: u32 = 128;

/// 单侧驻留**字节预算**（MB）：块数由它和块大小算出来，不是一个固定块数。
///
/// 为什么不再写死"4 块"（2026-12-08 搭档定）：块 8 MB 时 4 块只有 32 MB，
/// 无感；块 128 MB 时 4 块是 512 MB/侧、两侧 1 GB——**块越大，固定块数越荒唐**。
///
/// 384 MB 的取法：64 MB 块 → 6 块（封顶 4）；128 MB 块 → **3 块**（当前 + 上一 + 下一），
/// 正好是"稳一点但不浪费"那一档；块再大（256）→ 落到下限 2。
pub const RESIDENT_BUDGET_MB: u64 = 384;

/// 驻留块数的上下限：下限 2 = 当前 + 预读（再少就会"向上回读立即被驱逐"，
/// `s91` 实测起点不前移）；上限 4 = 当前 + 上一 + 下一 + 一块余量。
pub const RESIDENT_MIN: usize = 2;
pub const RESIDENT_MAX: usize = 4;

/// 给定的块大小下，单侧驻留几块。**只由块大小决定**（见 [`RESIDENT_BUDGET_MB`]）。
pub fn resident_blocks(chunk_mb: u32) -> usize {
    let per_block = (chunk_mb as u64).max(1);
    let n = RESIDENT_BUDGET_MB / per_block;
    (n as usize).clamp(RESIDENT_MIN, RESIDENT_MAX)
}

/// 块大小 → 派生量。**改块大小时只改 `chunk_mb`，其余一律从这里算。**
///
/// 现在只有"驻留字节"一项（预取行数是**视图侧**口径，与块大小无关，故意不放这里）。
/// 阶段 3/4 的"分段大小、瞬态上限"也会加到这里——它们都必须能由 `chunk_mb` 推出，
/// 否则抬到 128 MB 时会踩"某处写死了 8 MB"的坑。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Derived {
    /// 一块多少字节。
    pub chunk_bytes: u64,
    /// 单侧驻留几块（由块大小与预算算出，不是固定值）。
    pub resident_blocks: usize,
    /// 这些块驻留在内存里是多少字节（**单侧**；两侧再乘 2）。
    pub resident_bytes: u64,
}

pub fn derived(chunk_mb: u32) -> Derived {
    let chunk_bytes = chunk_mb as u64 * 1024 * 1024;
    let resident_blocks = resident_blocks(chunk_mb);
    Derived {
        chunk_bytes,
        resident_blocks,
        resident_bytes: chunk_bytes * resident_blocks as u64,
    }
}

/// 软换行「每行最多多少列」的上限（0 = 跟随窗口，也是默认）。
///
/// 为什么封在 400：一屏再宽也就两三百列，再往上填没有意义，只会让用户
/// 觉得"改了没反应"（值存进去了，窗口却没有那么宽）。
pub const WRAP_COLS_MAX: u32 = 400;

/// 内置的「可比较的文本类型」（33 项，照旧栈 `cDefaultTextExts`）。
///
/// 为什么按扩展名而不是内容嗅探：判定要快、要可预期。嗅探只在用户**亲手选中**
/// 某个文件时兜底（文件夹页双击、会话编辑窗校验），不在这里。
/// 不含无扩展名的文件（`.gitignore` 这类）——那要"整名匹配"，等真有人提再说。
pub const DEFAULT_TEXT_EXTS: &str = ".txt;.log;.md;.ini;.cfg;.conf;.json;.xml;.html;.htm;\
.css;.js;.ts;.pas;.c;.h;.cpp;.hpp;.cs;.java;.py;.sh;.bat;.ps1;.sql;.csv;.yaml;.yml;\
.toml;.properties;.reg;.diff;.patch";

/// 把一个扩展名列表规整成**规范形**（分号分隔、小写、带前导点、去重、保序）。
///
/// 分隔符接受换行 / 回车 / 分号 / 逗号 / 空格 / Tab —— 用户从任何地方粘进来都能用
/// （旧栈 `NormalizeTextExts` 同一套）。返回空串 = 列表是空的。
pub fn normalize_exts(raw: &str) -> String {
    let mut seen: Vec<String> = Vec::new();
    let mut out = String::new();
    for piece in raw.split(['\r', '\n', ';', ',', ' ', '\t']) {
        let mut ext = piece.trim().to_lowercase();
        if ext.is_empty() {
            continue;
        }
        if !ext.starts_with('.') {
            ext.insert(0, '.');
        }
        if seen.iter().any(|e| *e == ext) {
            continue;
        }
        if !out.is_empty() {
            out.push(';');
        }
        out.push_str(&ext);
        seen.push(ext);
    }
    out
}

/// 规范形 → 列表。**空 = 用内置默认表**（不是"一个都不算文本"）：
/// 用户把编辑框清空的意思是"我不管了，按你内置的来"，旧栈也是这么解释的。
pub fn parse_exts(raw: &str) -> Vec<String> {
    let norm = normalize_exts(raw);
    let norm = if norm.is_empty() {
        DEFAULT_TEXT_EXTS.to_string()
    } else {
        norm
    };
    norm.split(';').map(|s| s.to_string()).collect()
}

/// 列表 → 规范形（给界面"一行一个"用：先把换行换成规范形再存）。
pub fn join_exts(exts: &[String]) -> String {
    normalize_exts(&exts.join(";"))
}

/// 这个文件名是不是"可比较的文本"。
///
/// **只此一份**：文件夹页双击、会话编辑窗校验、将来的配置窗口都调它——
/// 各写一份的下场是"双击能进、会话不让存"。无扩展名一律不放行。
pub fn is_text_ext_allowed(file_name: &str, raw: &str) -> bool {
    let lower = file_name.to_lowercase();
    let Some(dot) = lower.rfind('.') else {
        return false;
    };
    // `.gitignore` 这种"点在开头、后面没有别的点"的，扩展名是空的：不放行。
    if dot == 0 || dot + 1 >= lower.len() {
        return false;
    }
    let ext = &lower[dot..];
    parse_exts(raw).iter().any(|e| e == ext)
}

/// 文本编码。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Encoding {
    /// 自动检测（BOM → 严格 UTF-8 → ANSI 兜底）。默认。
    Auto,
    /// 强制 UTF-8。
    Utf8,
    /// 强制 UTF-16。
    Utf16,
    /// 强制系统默认 ANSI（简体中文 Windows 上是 GBK）。
    Ansi,
}

impl Default for Encoding {
    fn default() -> Self {
        Self::Auto
    }
}

/// 两侧行的配对方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    /// 最小编辑脚本派生的行配对：容忍中间插入/删除造成的整体位移。默认。
    Diff,
    /// 位置对齐：第 N 行对第 N 行。日志、CSV、定长记录那种"行号必须对上"的场合用。
    Strict,
}

impl Default for TextAlign {
    fn default() -> Self {
        Self::Diff
    }
}

/// 行内差异的粒度。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Inline {
    /// token 级：对中文友好（"总金额"→"金额合计"不会碎成删 3 增 4）。默认。
    Token,
    /// 字符级：更细，但中文行会碎。
    Char,
    /// 不做行内高亮，只标整行。
    Off,
}

impl Default for Inline {
    fn default() -> Self {
        Self::Token
    }
}

/// 文本会话的规则。缺字段（旧记录）一律走默认值——见 struct 上的 `serde(default)`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TextRules {
    /// 编码。默认自动检测。
    pub encoding: Encoding,
    /// 超大文件阈值（MB）：**本版固定 128，不可修改**；达到即**默认只读** +
    /// 超过它按 [`DEFAULT_CHUNK_MB`] 分块载入。旧记录里的旧值会被 `clamp_huge` 收回 128。
    pub huge_file_mb: u32,
    /// 对齐方式。默认最小编辑脚本（diff）。
    pub align: TextAlign,
    /// 行内差异粒度。默认 token 级。
    pub inline: Inline,
    /// 忽略空白：**关**。打开后行照原样显示，"去掉空格/TAB 后相同"的行只算**不重要差异**
    /// （只影响统计，不改配对、不藏行）。
    pub ignore_whitespace: bool,
    /// 忽略大小写：**关**。它改变"有没有差异"的结论，绝不替用户打开（文本铁律 A）。
    pub ignore_case: bool,
    /// 忽略行尾符（LF / CRLF 差异不算差异）：**关**，理由同上。
    pub ignore_eol: bool,
    /// **配对相似度门槛**（0..=1000 Dice 分）：低于它不配成"改过"，落成独有。
    /// 0 = 关（一律按顺序配）。出厂 [`DEFAULT_PAIR_MIN`]，**配置文件可调，不必改程序**。
    pub pair_min: u32,
    /// 软换行**每行最多几列**（字符）。0 = 跟随窗口宽度。
    ///
    /// 与全局设置那一份是**两个地方**：这里这一份属于这条会话，全局那份只是
    /// 新建会话时的起点（见 [`TextRules::from_settings`]）。文本页读的是这一份。
    /// ⚠ 设定值只是上限：窗口放不下时降到放得下的列数——主视图没有横滚，硬折就是藏字。
    pub wrap_cols: u32,
    /// 显示空白字符（`·` 空格 / `→` TAB）：**开**。
    ///
    /// 它只是"看不看得见"，不改任何判定；所以可以随会话走，也可以照全局默认来。
    pub show_ws: bool,
    /// 打开超大文件之前先问一句：**开**。
    ///
    /// 关掉 = 直接按分块只读打开。这是**这条会话**的口径，不影响别的会话。
    pub huge_warn: bool,
    /// TAB 显示宽度（1..=16，出厂 4）：只管显示（展开列数 / 软换行 / 反缩进单位）。
    pub tab_width: u32,
    /// 差异段之间的间距行数（本版固定 0，见 [`DEFAULT_DIFF_GAP`]）：段首上方留白的行数，
    /// 只管显示；字段保留是为了将来可以重新放开。
    pub diff_gap: u32,
    /// 编辑过程中是否保留备份：false = 保存成功后删除备份（不留任何备份）；
    /// true = 只保留一个备份文件（会话打开时的原始文件），多于一个时删除更新的。
    pub keep_backup: bool,
}

impl Default for TextRules {
    fn default() -> Self {
        Self {
            encoding: Encoding::default(),
            huge_file_mb: DEFAULT_HUGE_MB,
            align: TextAlign::default(),
            inline: Inline::default(),
            // **空白 / 大小写**出厂全关，且不许自动打开：它们改变"内容是否相同"，
            // 等于替用户改判据。
            ignore_whitespace: false,
            ignore_case: false,
            // **行尾出厂就忽略**（2026-12-08 搭档定）。这是唯一的例外，理由不同：
            // 行尾是**文件格式**（LF/CRLF 是存盘约定），不是内容。把它算进差异，
            // 会让"同一个文件换个编辑器存过"显示成**全文改写**——
            // 实测：16 KB 的 HTML 备份与新版只差行尾，相同数 0、差异段 1（看着像全坏了）。
            // 用户要严格时自己关掉这一项即可，选项一直都在。
            ignore_eol: true,
            pair_min: DEFAULT_PAIR_MIN,
            // 软换行跟随窗口；空白可见；大文件先问——三项都取"最不容易误事"的那一档。
            wrap_cols: 0,
            show_ws: true,
            huge_warn: true,
            tab_width: DEFAULT_TAB_WIDTH,
            diff_gap: DEFAULT_DIFF_GAP,
            keep_backup: DEFAULT_KEEP_BACKUP,
        }
    }
}

impl TextRules {
    /// 超大文件阈值：**本版固定 128 MB，不可修改**（2026-12-20 搭档定）。
    ///
    /// 无论传进来什么（旧配置里的 5、界面输入、导入），一律回到 [`DEFAULT_HUGE_MB`]；
    /// 下一版放开多系统/多芯片适配时，只改这里与 `option_spec` 的范围。
    pub fn clamp_huge(_v: u32) -> u32 {
        DEFAULT_HUGE_MB
    }

    /// 把脏行预算夹进 [`DIRTY_BUDGET_MIN_MB`]..=[`DIRTY_BUDGET_MAX_MB`]。
    pub fn clamp_dirty_budget(v: u32) -> u32 {
        v.clamp(DIRTY_BUDGET_MIN_MB, DIRTY_BUDGET_MAX_MB)
    }

    /// 把"每行最多几列"夹进 0..=[`WRAP_COLS_MAX`]。
    pub fn clamp_wrap(v: u32) -> u32 {
        v.min(WRAP_COLS_MAX)
    }

    /// 把 TAB 显示宽度夹进 [`TAB_WIDTH_MIN`]..=[`TAB_WIDTH_MAX`]。
    pub fn clamp_tab_width(v: u32) -> u32 {
        v.clamp(TAB_WIDTH_MIN, TAB_WIDTH_MAX)
    }

    /// 差异段间距**本版硬编码 0**（2026-12-27 搭档定）：不管传进来什么一律回到 0；
    /// 上限 [`DIFF_GAP_MAX`] 与渲染留白保留，将来要放开只改这里。
    pub fn clamp_diff_gap(_v: u32) -> u32 {
        DEFAULT_DIFF_GAP
    }

    /// 从**全局默认配置**造一份文本规则（新建文本会话时的起点）。
    ///
    /// `exts` 不在这里：可比较的文本类型是**全局判定**（文件夹页双击也算它），
    /// 不随会话走，所以留在 config 里，不进 `SessionRules`。
    pub fn from_settings(s: &crate::Settings) -> Self {
        let t = &s.text;
        let enc = match t.encoding.as_str() {
            "utf8" => Encoding::Utf8,
            "utf16" => Encoding::Utf16,
            "ansi" => Encoding::Ansi,
            _ => Encoding::Auto,
        };
        let align = match t.align.as_str() {
            "strict" => TextAlign::Strict,
            _ => TextAlign::Diff,
        };
        let inline = match t.inline.as_str() {
            "char" => Inline::Char,
            "off" => Inline::Off,
            _ => Inline::Token,
        };
        Self {
            encoding: enc,
            huge_file_mb: t.huge_file_mb,
            align,
            inline,
            ignore_whitespace: t.ignore_whitespace,
            ignore_case: t.ignore_case,
            ignore_eol: t.ignore_eol,
            pair_min: Self::clamp_pair_min(t.pair_min),
            // 全局那三项只是**起点**：编辑会话窗里改的是这条会话自己那一份。
            wrap_cols: Self::clamp_wrap(t.wrap_cols),
            show_ws: t.show_ws,
            huge_warn: t.huge_warn,
            tab_width: Self::clamp_tab_width(t.tab_width),
            diff_gap: Self::clamp_diff_gap(DEFAULT_DIFF_GAP),
            keep_backup: t.keep_backup,
        }
        // 配置是手改的，什么都可能有：走一遍与记录同一条收窄路径。
        .normalize()
    }

    /// 读回来收窄一遍（陈旧记录里什么都可能有）。
    pub fn normalize(self) -> Self {
        Self {
            huge_file_mb: Self::clamp_huge(self.huge_file_mb),
            wrap_cols: Self::clamp_wrap(self.wrap_cols),
            tab_width: Self::clamp_tab_width(self.tab_width),
            diff_gap: Self::clamp_diff_gap(self.diff_gap),
            ..self
        }
    }
    /// 会话规则 → 对齐开关。
    ///
    /// **唯一的一份映射**：载入时的整篇对齐、编辑之后的增量重判、切换忽略项之后的
    /// 重判，三处都从这里取。三处各写一遍的代价已经见过一次——忽略空白只接在
    /// 其中一处，症状是"按钮亮了、结论没变"。
    /// 相似度门槛夹进 0..=1000（0 = 关）。
    pub fn clamp_pair_min(v: u32) -> u32 {
        v.min(1000)
    }

    pub fn to_align_options(self) -> crate::text::AlignOptions {
        use crate::text::{AlignMode, AlignOptions, InlineMode};
        AlignOptions {
            mode: match self.align {
                TextAlign::Diff => AlignMode::Diff,
                TextAlign::Strict => AlignMode::Strict,
            },
            inline: match self.inline {
                Inline::Token => InlineMode::Token,
                Inline::Char => InlineMode::Char,
                Inline::Off => InlineMode::Off,
            },
            ignore_case: self.ignore_case,
            ignore_whitespace: self.ignore_whitespace,
            ignore_eol: self.ignore_eol,
            // 门槛来自**会话规则**（配置文件 `text.pair_min`），不是硬编码。
            pair_min: self.pair_min,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 三项忽略与两个枚举**逐项**对上：错一项的后果是"界面上开了、实际没生效"。
    #[test]
    fn rules_become_align_options_one_to_one() {
        use crate::text::{AlignMode, InlineMode};
        let r = TextRules {
            align: TextAlign::Strict,
            inline: Inline::Char,
            ignore_whitespace: true,
            ignore_case: true,
            ignore_eol: true,
            ..TextRules::default()
        };
        let o = r.to_align_options();
        assert_eq!(o.mode, AlignMode::Strict);
        assert_eq!(o.inline, InlineMode::Char);
        assert!(o.ignore_whitespace && o.ignore_case && o.ignore_eol);
        // 出厂值：diff + token；空白/大小写忽略**关**，行尾忽略**开**（格式不是内容）。
        let d = TextRules::default().to_align_options();
        assert_eq!((d.mode, d.inline), (AlignMode::Diff, InlineMode::Token));
        assert!(!d.ignore_whitespace && !d.ignore_case && d.ignore_eol);
    }

    #[test]
    fn defaults_match_the_design_table() {
        // 03-§10.2 那张表：编码自动、阈值 5、对齐 diff、行内 token；
        // 忽略：空白/大小写关，**行尾开**（2026-12-08 改，理由见 `Default` 那里）。
        let r = TextRules::default();
        assert_eq!(r.encoding, Encoding::Auto);
        assert_eq!(r.huge_file_mb, DEFAULT_HUGE_MB);
        assert_eq!(r.align, TextAlign::Diff);
        assert_eq!(r.inline, Inline::Token);
        assert!(!r.ignore_whitespace);
        assert!(!r.ignore_case);
        assert!(r.ignore_eol, "行尾是格式不是内容：出厂就忽略");
    }

    #[test]
    fn ext_list_normalizes_any_separator() {
        // 用户从任何地方粘：换行、分号、逗号、空格、Tab 都得认；
        // 补前导点、转小写、去重（大小写不同算同一个）、保序。
        let got = normalize_exts("TXT, .Html\nmd;txt\t.log");
        assert_eq!(got, ".txt;.html;.md;.log");
        assert_eq!(normalize_exts("   "), "", "全空白 = 空列表");
    }

    #[test]
    fn empty_ext_list_means_builtin_defaults() {
        // 清空编辑框的意思是"按你内置的来"，不是"一个都不算文本"。
        assert_eq!(parse_exts("").len(), DEFAULT_TEXT_EXTS.split(';').count());
        assert!(is_text_ext_allowed("a.md", ""));
        assert!(!is_text_ext_allowed("a.exe", ""));
    }

    #[test]
    fn ext_match_is_case_insensitive_and_needs_an_extension() {
        let exts = ".txt;.html";
        assert!(is_text_ext_allowed("A.TXT", exts));
        assert!(is_text_ext_allowed("D:////x////Index.HTML", exts));
        assert!(!is_text_ext_allowed("a.md", exts), "不在表里");
        assert!(!is_text_ext_allowed("Makefile", exts), "无扩展名不放行");
        assert!(!is_text_ext_allowed(".gitignore", exts), "点开头也不算扩展名");
        assert!(!is_text_ext_allowed("tail.", exts), "点结尾没有扩展名");
    }

    #[test]
    fn join_round_trips_through_the_ui_form() {
        // 界面里一行一个，存之前转规范形；再解析回来必须同序同值。
        let lines: Vec<String> = vec![".TXT".into(), "html".into(), ".md".into()];
        let joined = join_exts(&lines);
        assert_eq!(joined, ".txt;.html;.md");
        assert_eq!(parse_exts(&joined), vec![".txt", ".html", ".md"]);
    }

    #[test]
    fn from_settings_maps_strings_and_clamps() {
        let mut s = crate::Settings::default();
        s.text.encoding = "ansi".to_string();
        s.text.align = "strict".to_string();
        s.text.inline = "off".to_string();
        s.text.huge_file_mb = 999;
        s.text.ignore_eol = true;
        let r = TextRules::from_settings(&s);
        assert_eq!(r.encoding, Encoding::Ansi);
        assert_eq!(r.align, TextAlign::Strict);
        assert_eq!(r.inline, Inline::Off);
        assert_eq!(
            r.huge_file_mb,
            crate::text_rules::HUGE_LIMIT_MB,
            "配置里的越界值也要收窄到当前硬线"
        );
        assert!(r.ignore_eol);

        // 不认识的值一律落默认，不 panic、不保留垃圾
        s.text.encoding = "utf-9".to_string();
        assert_eq!(TextRules::from_settings(&s).encoding, Encoding::Auto);
    }

    #[test]
    fn huge_threshold_is_fixed_at_128_in_this_version() {
        // 本版固定 128：旧配置的 5、界面/导入传进来的任何值都回到 128。
        for v in [0, 5, 20, 21, 64, 128, 129, 9_999] {
            assert_eq!(
                TextRules::clamp_huge(v),
                crate::text_rules::DEFAULT_HUGE_MB,
                "{v} 应固定为 128"
            );
        }
        assert_eq!(crate::text_rules::DEFAULT_HUGE_MB, 128);
        assert_eq!(crate::text_rules::HUGE_LIMIT_MB, 128);
    }

    #[test]
    fn tab_width_and_diff_gap_map_from_settings_and_clamp() {
        assert_eq!(DEFAULT_TAB_WIDTH, 4);
        assert_eq!(DEFAULT_DIFF_GAP, 0, "差异段间距本版固定 0");
        let mut s = crate::Settings::default();
        assert_eq!(s.text.tab_width, 4);
        // 全局默认 → 会话规则照抄（TAB 宽可改；diff_gap 一律钉死 0）
        s.text.tab_width = 8;
        let r = TextRules::from_settings(&s);
        assert_eq!(r.tab_width, 8);
        assert_eq!(r.diff_gap, 0);
        // 越界收窄：TAB 宽 1..=16；diff_gap 不管传什么都回 0（留白机制保留但当前不生效）
        assert_eq!(TextRules::clamp_tab_width(0), 1);
        assert_eq!(TextRules::clamp_tab_width(99), 16);
        assert_eq!(TextRules::clamp_diff_gap(3), 0);
        assert_eq!(TextRules::clamp_diff_gap(99), 0);
        let dirty = TextRules {
            tab_width: 0,
            diff_gap: 99,
            ..TextRules::default()
        }
        .normalize();
        assert_eq!(dirty.tab_width, 1);
        assert_eq!(dirty.diff_gap, 0);
    }

    #[test]
    fn normalize_only_widens_the_threshold() {
        let dirty = TextRules {
            huge_file_mb: 999,
            ..TextRules::default()
        }
        .normalize();
        assert_eq!(dirty.huge_file_mb, crate::text_rules::HUGE_LIMIT_MB);
        // 别的字段不能被"顺手改一下"：忽略项是用户的判据，不该由收窄逻辑动。
        assert!(!dirty.ignore_whitespace);
    }

    #[test]
    fn round_trips_through_json() {
        let r = TextRules {
            encoding: Encoding::Ansi,
            huge_file_mb: 12,
            align: TextAlign::Strict,
            inline: Inline::Off,
            ignore_whitespace: true,
            ignore_case: true,
            ignore_eol: false,
            pair_min: 275,
            // 这几项也要真走一遍读写：它们是**按会话存**的显示口径，
            // 落盘丢了就等于每次打开会话都回到出厂值。
            wrap_cols: 120,
            show_ws: false,
            huge_warn: false,
            keep_backup: true,
            tab_width: 8,
            diff_gap: 0,
        };
        let text = serde_json::to_string(&r).unwrap();
        // 落盘用可读值，不是数字下标：手改 state.json 的人能看懂。
        assert!(text.contains("\"ansi\""));
        assert!(text.contains("\"strict\""));
        assert!(text.contains("\"off\""));
        assert_eq!(serde_json::from_str::<TextRules>(&text).unwrap(), r);
    }

    #[test]
    fn missing_fields_fall_back_to_default() {
        // 旧记录里的 `rules` 没有 `text` 这一层，或者只写了半个对象：
        // 都必须读出默认值，而不是整条记录读失败（那会把用户历史全丢）。
        let r: TextRules = serde_json::from_str("{}").unwrap();
        assert_eq!(r, TextRules::default());
        let r: TextRules = serde_json::from_str("{\"huge_file_mb\": 8}").unwrap();
        assert_eq!(r.huge_file_mb, 8);
        assert_eq!(r.encoding, Encoding::Auto);
    }
}

#[cfg(test)]
mod chunk_default_tests {
    use super::*;

    /// 出厂值必须**自洽**：块大小在范围内、整篇上限 ≡ 块大小，且与超大文件阈值对齐为 128。
    ///
    /// 2026-12-20 起块大小出厂 128：与 `huge_file_mb` 同一条线——≤128 MB 整篇比较（一次给全、
    /// 全文搜索可用），>128 MB 按 128 MB 块读且默认只读。
    #[test]
    fn chunk_defaults_are_consistent() {
        let c = DEFAULT_CHUNK_MB;
        assert!((CHUNK_MIN_MB..=CHUNK_MAX_MB).contains(&c), "块默认值越界：{c}");
        assert_eq!(c, DEFAULT_HUGE_MB, "块大小出厂值应与超大文件阈值同线");
        // **不再有"整篇上限"这个独立量**（2026-12-08 合并）：整篇 = 一块。
        // 旧常量留着只为让旧配置能解析；出厂值必须与块大小一致。
        assert_eq!(
            crate::config::TextSettings::default().whole_load_mb,
            c,
            "整篇上限必须等于块大小"
        );
    }
}

#[cfg(test)]
mod derived_tests {
    use super::*;

    /// 派生量必须**只由块大小决定**，且 64/128 两档都在预算量级内。
    #[test]
    fn derived_follows_chunk_only() {
        let d8 = derived(8);
        let d64 = derived(64);
        let d128 = derived(128);
        assert_eq!(d64.chunk_bytes, 64 * 1024 * 1024);
        assert_eq!(d128.chunk_bytes, 2 * d64.chunk_bytes, "128 是 64 的两倍");
        // 驻留块数**随块大小下降**：8 MB → 4（封顶），64 MB → 4，128 MB → 3
        assert_eq!(d8.resident_blocks, RESIDENT_MAX);
        assert_eq!(d64.resident_blocks, 4);
        assert_eq!(d128.resident_blocks, 3, "128 MB 时 3 块（当前+上一+下一）");
        // 单侧驻留字节：64 MB×4 = 256 MB；128 MB×3 = 384 MB（不翻倍，这就是收益）
        assert_eq!(d64.resident_bytes >> 20, 256);
        assert_eq!(d128.resident_bytes >> 20, 384);
        assert_eq!(d128.resident_bytes, d128.chunk_bytes * 3);
    }
}
