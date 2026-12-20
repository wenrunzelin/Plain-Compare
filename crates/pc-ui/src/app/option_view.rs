//! 配置项的**呈现规格**：叫什么名、放哪一页、用什么控件。
//!
//! ## 为什么在 ui 而不是 core
//!
//! 这是"装修"的事（见 `docs/CONVENTIONS.md` · 配置边界）：同一个值，可以显示成下拉，也可以显示成
//! 三个单选按钮；可以放"外观"页，也可以放"常用"页。**这些都属于界面，
//! 不该让配置模块替装修做主**。
//!
//! 配置模块只管值的规格（类型、范围、合法取值、归谁），在 `pc_core::option_spec`。
//! 两张表靠**同一个键**关联，护栏 G-11 三表对账，漏哪边都报。
//!
//! ## 八页从哪来
//!
//! 原「外观」页拆成两页（2026-12-20）：字体字号 / 颜色主题——后者是主题颜色编辑器，
//! 由 `options_window::theme_page` 整页自绘；其余页仍按本表逐行渲染。
//!
//! M1 只有前四页与后三页有内容，**会话与文本比较先立空壳并写明缺什么**——
//! 页结构一次对齐规划，比"以后再加页"省一次返工。

use pc_core::option_spec::{self, ValueKind};
use pc_core::lang::keys;

/// 八个页的标识与显示名。顺序即界面顺序。
pub struct Page {
    pub key: &'static str,
    pub label_key: &'static str,
}

pub const PAGE_COMMON: &str = "common";
/// 字体字号页（原「外观」页的字体/疏密部分）。
pub const PAGE_FONTS: &str = "fonts";
/// 颜色主题页：主题列表 + 角色色编辑器（`options_window/theme_page.rs` 整页渲染）。
pub const PAGE_THEME: &str = "theme";
pub const PAGE_SESSION: &str = "session";
pub const PAGE_FOLDER: &str = "folder";
pub const PAGE_TEXT: &str = "text";
pub const PAGE_KEYS: &str = "keys";
/// 右键菜单（资源管理器集成）。没有配置值，整页是一个动作区。
pub const PAGE_SHELL: &str = "shell";
pub const PAGE_MANAGE: &str = "manage";
pub const PAGE_ABOUT: &str = "about";

pub const PAGES: &[Page] = &[
    Page {
        key: PAGE_COMMON,
        label_key: keys::PAGE_COMMON,
    },
    Page {
        key: PAGE_FONTS,
        label_key: keys::PAGE_FONTS,
    },
    Page {
        key: PAGE_THEME,
        label_key: keys::PAGE_THEME,
    },
    Page {
        key: PAGE_SESSION,
        label_key: keys::PAGE_SESSION,
    },
    Page {
        key: PAGE_FOLDER,
        label_key: keys::PAGE_FOLDER,
    },
    Page {
        key: PAGE_TEXT,
        label_key: keys::PAGE_TEXT,
    },
    Page {
        key: PAGE_KEYS,
        label_key: keys::PAGE_KEYS,
    },
    Page {
        key: PAGE_SHELL,
        label_key: keys::PAGE_SHELL,
    },
    Page {
        key: PAGE_MANAGE,
        label_key: keys::PAGE_MANAGE,
    },
    Page {
        key: PAGE_ABOUT,
        label_key: keys::PAGE_ABOUT,
    },
];

/// 用什么控件显示。
///
/// gpui 0.2.2 没有现成的下拉、复选框、输入框，所以这里的值决定我们自己怎么画。
/// `ReadOnly` 不是偷懒：文本输入要处理焦点、光标、IME，那是 M6 的活；
/// 现在**如实标注"暂不可改"**，比给一个点不动的假输入框好。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Widget {
    /// 下拉：点开一列选项，点一项即选中。
    Select,
    /// 步进：`− 值 +`，适合有范围的数字。
    Stepper,
    /// 复选框。
    Checkbox,
    /// 字体下拉：选项来自**系统已安装的字体**，不是让人手打。
    ///
    /// 手打字体名的毛病很实在：用户不知道机器上装了什么、拼错了也看不出来
    /// （写错一个字，系统静默回退到默认字体，界面上"看起来没变"）。
    FontSelect,
    /// 文本输入框（可编辑）。
    ///
    /// 只收 ASCII：字体名、路径都是英文。中文要等地基补 IME 组字（M6），
    /// 那时把这里换成真正的输入控件即可——呈现表不用改。
    Text,
    /// 只读文本（真的不可改，如版本号、程序维护的项）。
    ReadOnly,
    /// 多行文本：一行一条（可比较的文本类型用它）。
    ///
    /// 与 `Text` 的区别不只是高度：`Text` 是旧的一格输入（按 `key_char` 收 ASCII），
    /// 这个走地基的 `TextField`（多行、IME、回车换行都现成）。
    Lines,
    /// 目录：只读显示 + 「浏览…」按钮。
    ///
    /// **不给手打**（搭档定）：手打路径要额外验证（存在、可写、别差一个字符），
    /// 而这些验证在"点选"这条路上天然通过。取消选择 = 不改。
    Folder,
    /// 键位表：一行一个命令，显示动作与当前键。
    KeyTable,
    /// 一组按钮（导入/导出/恢复默认）。
    Buttons,
    /// 主题选择（整页自绘：主题列表 + 角色色编辑器）。
    ThemePicker,
}

/// 一条呈现规格。
pub struct OptionView {
    pub key: &'static str,
    pub label_key: &'static str,
    pub page: &'static str,
    pub widget: Widget,
}

/// 全部呈现规格。
///
/// 加一项：`option_spec` 加值的规格、这里加呈现、`Settings` 加字段——三处齐了才过 G-11。
pub const VIEWS: &[OptionView] = &[
    // ---- 常用 ----
    OptionView {
        key: "ui.language",
        label_key: "opt.ui.language",
        page: PAGE_COMMON,
        widget: Widget::Select,
    },
    // 日志两项放「常用」而不是「配置管理」（搭档 2026-11-01 定）：
    // 它们会被改（日志太多要调留存天数、C 盘吃紧要挪目录），
    // 而「配置管理」是导入/导出那种"偶尔来一次"的页。
    OptionView {
        key: "log.keep_days",
        label_key: "opt.log.keep_days",
        page: PAGE_COMMON,
        widget: Widget::Stepper,
    },
    OptionView {
        key: "log.dir",
        label_key: "opt.log.dir",
        page: PAGE_COMMON,
        widget: Widget::Folder,
    },
    // 主页右下「最近会话」按什么选：最多 5 个 / 只看今天和昨天（二选一）。
    OptionView {
        key: "ui.recent_mode",
        label_key: "opt.ui.recent_mode",
        page: PAGE_COMMON,
        widget: Widget::Select,
    },
    // 任务顺利完成时不弹结果窗（失败 / 取消等异常照弹）。
    OptionView {
        key: "ui.hide_result_dialogs",
        label_key: "opt.ui.hide_result_dialogs",
        page: PAGE_COMMON,
        widget: Widget::Checkbox,
    },
    // 日期时间格式：只作用于文件夹表格「已修改」列。
    OptionView {
        key: "ui.datetime_format",
        label_key: "opt.ui.datetime_format",
        page: PAGE_COMMON,
        widget: Widget::Select,
    },
    // 文件操作默认行为（每项都有真实消费者）。
    OptionView {
        key: "file_ops.delete_mode",
        label_key: "opt.file_ops.delete_mode",
        page: PAGE_COMMON,
        widget: Widget::Select,
    },
    OptionView {
        key: "file_ops.backup_before_copy",
        label_key: "opt.file_ops.backup_before_copy",
        page: PAGE_COMMON,
        widget: Widget::Checkbox,
    },
    OptionView {
        key: "file_ops.confirm_overwrite",
        label_key: "opt.file_ops.confirm_overwrite",
        page: PAGE_COMMON,
        widget: Widget::Checkbox,
    },
    // ---- 字体字号（原「外观」页的字体/疏密部分）----
    OptionView {
        key: "ui.font_ui_family",
        label_key: "opt.ui.font_ui_family",
        page: PAGE_FONTS,
        widget: Widget::FontSelect,
    },
    OptionView {
        key: "ui.font_ui_size",
        label_key: "opt.ui.font_ui_size",
        page: PAGE_FONTS,
        widget: Widget::Stepper,
    },
    OptionView {
        key: "ui.font_content_family",
        label_key: "opt.ui.font_content_family",
        page: PAGE_FONTS,
        widget: Widget::FontSelect,
    },
    OptionView {
        key: "ui.font_content_size",
        label_key: "opt.ui.font_content_size",
        page: PAGE_FONTS,
        widget: Widget::Stepper,
    },
    OptionView {
        key: "ui.font_unified",
        label_key: "opt.ui.font_unified",
        page: PAGE_FONTS,
        widget: Widget::Checkbox,
    },
    OptionView {
        key: "ui.density",
        label_key: "opt.ui.density",
        page: PAGE_FONTS,
        widget: Widget::Select,
    },
    // ---- 颜色主题（整页由 `theme_page` 自绘；这两项供规格对账与页面恢复默认）----
    OptionView {
        key: "ui.theme",
        label_key: "opt.ui.theme",
        page: PAGE_THEME,
        // 主题页整页自绘（主题列表 + 角色表）；这个标记只表示"值不是静态枚举"。
        widget: Widget::ThemePicker,
    },
    OptionView {
        key: "ui.theme_autosave_on_apply",
        label_key: "opt.ui.theme_autosave_on_apply",
        page: PAGE_THEME,
        widget: Widget::Checkbox,
    },
    // ---- 文件（夹）比较 ----
    OptionView {
        key: "diff.level",
        label_key: "opt.diff.level",
        page: PAGE_FOLDER,
        widget: Widget::Select,
    },
    OptionView {
        key: "diff.crc_sample_mb",
        label_key: "opt.diff.crc_sample_mb",
        page: PAGE_FOLDER,
        widget: Widget::Stepper,
    },
    OptionView {
        key: "diff.tolerance_sec",
        label_key: "opt.diff.tolerance_sec",
        page: PAGE_FOLDER,
        widget: Widget::Stepper,
    },
    OptionView {
        key: "diff.case_sensitive_sort",
        label_key: "opt.diff.case_sensitive_sort",
        page: PAGE_FOLDER,
        widget: Widget::Checkbox,
    },
    OptionView {
        key: "diff.auto_refresh_sec",
        label_key: "opt.diff.auto_refresh_sec",
        page: PAGE_FOLDER,
        widget: Widget::Select,
    },
    OptionView {
        key: "diff.verify_cache",
        label_key: "opt.diff.verify_cache",
        page: PAGE_FOLDER,
        widget: Widget::Checkbox,
    },
    OptionView {
        key: "diff.exclude_system_files",
        label_key: "opt.diff.exclude_system_files",
        page: PAGE_FOLDER,
        widget: Widget::Checkbox,
    },
    OptionView {
        key: "diff.exclude_system_folders",
        label_key: "opt.diff.exclude_system_folders",
        page: PAGE_FOLDER,
        widget: Widget::Checkbox,
    },
    // ---- 快捷键 ----
    OptionView {
        key: "keymap",
        label_key: "opt.keys.table",
        page: PAGE_KEYS,
        widget: Widget::KeyTable,
    },
    // ---- 会话 ----
    OptionView {
        key: "log.session_keep_days",
        label_key: "opt.log.session_keep_days",
        page: PAGE_SESSION,
        widget: Widget::Stepper,
    },
    OptionView {
        key: "log.session_keep_count",
        label_key: "opt.log.session_keep_count",
        page: PAGE_SESSION,
        widget: Widget::Stepper,
    },
    // ---- 配置管理 ----
    // 这里只剩"导入 / 导出 / 恢复全部默认"三件事（后两件还没接）——
    // 日志那两项已搬到「常用」页。
    // ---- 文本比较的默认值（新建文本会话的起点）----
    OptionView {
        key: "text.encoding",
        label_key: "opt.text.encoding",
        page: PAGE_TEXT,
        widget: Widget::Select,
    },
    // 超大文件阈值：**本版固定 128 MB，不可修改**（只读展示；规格范围 128..=128）。
    OptionView {
        key: "text.huge_file_mb",
        label_key: "opt.text.huge",
        page: PAGE_TEXT,
        widget: Widget::ReadOnly,
    },
    // **块大小 = 一次载入多少**（2026-12-08 合并）：整篇就是"一块"，
    // 所以"整篇上限"不再单独设一个量——文件 ≤ 一块走整篇，> 一块走分块。
    //
    // 以前这两项分开（`whole_load_mb` 可调、`chunk_mb` 只读），结果是
    // "能改的那项文本页不用"：用户调了没反应。现在只留这一项，且**可调**。
    OptionView {
        key: "text.chunk_mb",
        label_key: "opt.text.chunk",
        page: PAGE_TEXT,
        // 本版固定 128 MB，只读展示（与 huge_file_mb 同线）。
        widget: Widget::ReadOnly,
    },
    OptionView {
        key: "text.align",
        label_key: "opt.text.align",
        page: PAGE_TEXT,
        widget: Widget::Select,
    },
    OptionView {
        key: "text.inline",
        label_key: "opt.text.inline",
        page: PAGE_TEXT,
        widget: Widget::Select,
    },
    OptionView {
        key: "text.ignore_whitespace",
        label_key: "opt.text.ignore_ws",
        page: PAGE_TEXT,
        widget: Widget::Checkbox,
    },
    OptionView {
        key: "text.ignore_case",
        label_key: "opt.text.ignore_case",
        page: PAGE_TEXT,
        widget: Widget::Checkbox,
    },
    OptionView {
        key: "text.ignore_eol",
        label_key: "opt.text.ignore_eol",
        page: PAGE_TEXT,
        widget: Widget::Checkbox,
    },
    // 配对相似度门槛（0..=1000）。步进：用户多半只在"配对太松/太紧"时挪一档。
    OptionView {
        key: "text.pair_min",
        label_key: "opt.text.pair_min",
        page: PAGE_TEXT,
        widget: Widget::Stepper,
    },
    OptionView {
        key: "text.exts",
        label_key: "opt.text.exts",
        page: PAGE_TEXT,
        widget: Widget::Lines,
    },
    // 显示空白字符。关掉之后缩进照样按原貌渲染，只是看不见 `·` / `→`。
    OptionView {
        key: "text.show_ws",
        label_key: "opt.text.show_ws",
        page: PAGE_TEXT,
        widget: Widget::Checkbox,
    },
    // 软换行每行最多几列。0 = 跟随窗口宽度。
    //
    // 用步进而不是输入框：用户改这个多半是"试一下"，一步一步按比打字更顺手；
    // 范围 0..=400 与 `option_spec` 那一份必须一致（两边不一致时，界面上能按到
    // 一个存不进去的值——那种错很难看出来）。
    OptionView {
        key: "text.wrap_cols",
        label_key: "opt.text.wrap_cols",
        page: PAGE_TEXT,
        widget: Widget::Stepper,
    },
    // TAB 显示宽度（1..=16，默认 4）：只管显示——展开列数、软换行宽度、反缩进单位。
    OptionView {
        key: "text.tab_width",
        label_key: "opt.text.tab_width",
        page: PAGE_TEXT,
        widget: Widget::Stepper,
    },
    // 差异段之间的间距行数（0..=10，默认 2）：段首上方留白，只管显示（不占行号）。
    OptionView {
        key: "text.diff_gap",
        label_key: "opt.text.diff_gap",
        page: PAGE_TEXT,
        widget: Widget::Stepper,
    },
    // 脏行临时区的上限（MB，两侧池化共享）。
    //
    // 用步进：它是"内存安全阀"，用户多半只在老机器上往下调一档；
    // 范围 8..=1024 与 `option_spec` 那一份必须一致。
    OptionView {
        key: "text.dirty_budget_mb",
        label_key: "opt.text.dirty_budget_mb",
        page: PAGE_TEXT,
        widget: Widget::Stepper,
    },
    // 大文件警告的开关。**要在选项页里能改回来**：对话框上那个「不再提示」
    // 一旦勾了就再也见不到它，没有这一行用户就没法反悔。
    OptionView {
        key: "text.huge_warn",
        label_key: "opt.text.huge_warn",
        page: PAGE_TEXT,
        widget: Widget::Checkbox,
    },
];

/// 某一页里由字段表驱动的项（按 `VIEWS` 的顺序）。
pub fn views_of(page: &str) -> Vec<&'static OptionView> {
    VIEWS.iter().filter(|v| v.page == page).collect()
}

pub fn view(key: &str) -> Option<&'static OptionView> {
    VIEWS.iter().find(|v| v.key == key)
}

/// 这一项的**说明文字**：值本身看不出来的规则。
///
/// 为什么不能只留在 `default_config.toml` 的注释里：用户改值是在界面上改的，
/// 不会去翻配置文件；而"0 = 不清理""达到上限先裁最旧的"这类规则，
/// 光看一个 `30` 是猜不出来的，猜错了就会以为清理行为坏了。
pub fn note_key(key: &str) -> Option<&'static str> {
    match key {
        "diff.crc_sample_mb" => Some("opt.note.crc_sample_mb"),
        "text.huge_file_mb" => Some("opt.note.text_huge"),
        // 块大小兼"一次载入多少"：整篇就是一块，所以这一条注释要同时说清两件事。
        "text.chunk_mb" => Some("opt.note.text_chunk"),
        // 说明挂在最后一项上：三项忽略是一组，各挂一条会显得像三个不同的事。
        "text.ignore_eol" => Some("opt.note.text_ignore"),
        "text.pair_min" => Some("opt.note.text_pair_min"),
        "text.dirty_budget_mb" => Some("opt.note.text_dirty_budget"),
        "text.diff_gap" => Some("opt.note.text_diff_gap"),
        "text.exts" => Some("opt.note.text_exts"),
        "diff.tolerance_sec" => Some("opt.note.tolerance_sec"),
        "log.keep_days" => Some("opt.note.log_keep"),
        "log.session_keep_days" => Some("opt.note.session_keep_days"),
        "log.session_keep_count" => Some("opt.note.session_keep_count"),
        _ => None,
    }
}

/// 右栏标题：默认就用页签的名字；个别页要**另说一句**。
///
/// 现在只有「文件夹比较」这一页需要：页签保持短（左栏八个页签要对齐、要能一眼扫完），
/// 右栏标题才说全「文件夹比较默认设置」——那两个词的区别正是这一页的全部含义。
pub fn page_title(page: &str) -> Option<&'static str> {
    match page {
        PAGE_FOLDER => Some("page.folder.title"),
        PAGE_TEXT => Some("page.text.title"),
        PAGE_SHELL => Some(keys::PAGE_SHELL_TITLE),
        _ => None,
    }
}

/// 某一页的**页级说明**：这一页改的是谁、跟谁无关。
///
/// 为什么需要它：选项窗里八页都是"全局默认"，而会话编辑窗里那三页是"这条会话"。
/// 两处控件长得一样，用户很容易以为改这里就是改那条会话——
/// 标题只说了"是什么"，这行说明才说清"改了这一页，影响的是谁"。
pub fn page_note(page: &str) -> Option<&'static str> {
    match page {
        PAGE_FOLDER => Some("page.folder.note"),
        PAGE_TEXT => Some("page.text.note"),
        PAGE_SHELL => Some(keys::PAGE_SHELL_NOTE),
        _ => None,
    }
}

/// 某页还没有选项可填的部分，用一句话交代"缺什么、等哪一版"。
///
/// 立空壳页最怕的是空白一片，用户以为坏了；写明缺什么，他心里有数。
pub fn pending_of(page: &str) -> &'static [(&'static str, &'static str)] {
    match page {
        // 右键菜单已经不在这页挂着"待做"了：它自己成了「右键菜单」页（见 PAGE_SHELL）。
        // 日期时间格式与文件操作三项都已接上消费者，本页不再挂待做。
        PAGE_COMMON => &[],
        // 这一页没有配置值，整页就是一个动作区（注册 / 注销），没有"缺什么"。
        PAGE_SHELL => &[],
        // 会话页：**这一页不缺东西**。
        // 日志留存两项已接（关会话时归档 + 启动时清理）；会话清单就是会话树、
        // 逐条编辑就是会话编辑窗，都在主页和树上，不属于本页的配置项。
        // 曾经在这里挂过一条"会话清单与逐条编辑暂不提供"——那是假未做，
        // 用户看到会以为功能缺了，实际是他找错了地方。
        PAGE_SESSION => &[],
        // 编码 / 阈值 / 忽略三项 / TAB 宽度 / 差异段间距都已接上；
        // 本版文本比较页没有欠项。
        PAGE_TEXT => &[],
        // 快捷键页已经能改键、能看冲突（2026-11-01），不再有"缺什么"。
        PAGE_KEYS => &[],
        PAGE_MANAGE => &[
            ("opt.pending.import", "opt.pending.m6"),
            ("opt.pending.export", "opt.pending.m6"),
            ("opt.pending.reset_all", "opt.pending.m6"),
        ],
        PAGE_ABOUT => &[
            ("opt.pending.version", "opt.pending.done"),
            ("opt.pending.license", "opt.pending.m6"),
            ("opt.pending.links", "opt.pending.m6"),
        ],
        _ => &[],
    }
}

/// 枚举值在界面上的显示来源。
///
/// 为什么分两种而不是一律走键表：**语言名不能翻译**。
/// 界面停在英文时，中文那一项必须写「简体中文」——写成 Chinese 等于没写，
/// 用户正看不懂英文才需要找自己的语言。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChoiceLabel {
    /// 走键表，跟着界面语言变（主题、密度、档位这些）。
    Key(&'static str),
    /// 母语原名，任何界面语言下都一样（语言的"自称"）。
    Native(&'static str),
}

/// 枚举值的显示名（如 `compact` → `opt.density.compact`）。
///
/// 值的**合法列表**在 `pc_core::option_spec`，这里只补显示名——
/// 两者分开，换语言不用动配置模块。
pub fn choice_label(key: &str, value: &str) -> Option<ChoiceLabel> {
    match (key, value) {
        // 语言：名字来自 `lang::native_name`，**不进语言包**——
        // 进了就会跟着界面语言被翻译，那正是要修的毛病。
        ("ui.language", v) => pc_core::lang::native_name(v).map(ChoiceLabel::Native),
        ("ui.density", "compact") => Some(ChoiceLabel::Key("opt.density.compact")),
        ("ui.density", "normal") => Some(ChoiceLabel::Key("opt.density.normal")),
        ("ui.density", "comfortable") => Some(ChoiceLabel::Key("opt.density.comfortable")),
        ("ui.recent_mode", "count") => Some(ChoiceLabel::Key("opt.recent.count")),
        ("ui.recent_mode", "days") => Some(ChoiceLabel::Key("opt.recent.days")),
        ("ui.datetime_format", "system") => Some(ChoiceLabel::Key("opt.dt.system")),
        ("ui.datetime_format", "iso8601") => Some(ChoiceLabel::Key("opt.dt.iso8601")),
        ("ui.datetime_format", "relative") => Some(ChoiceLabel::Key("opt.dt.relative")),
        ("file_ops.delete_mode", "recycle") => Some(ChoiceLabel::Key("opt.del.recycle")),
        ("file_ops.delete_mode", "recycle_else_permanent") => {
            Some(ChoiceLabel::Key("opt.del.fallback"))
        }
        ("file_ops.delete_mode", "permanent") => Some(ChoiceLabel::Key("opt.del.permanent")),
        // 比较级别**直接复用会话编辑窗那三条文案**（`cmp.rule.level.N`）：
        // 两处各写一套，就会出现"快速 / 标准 / 彻底"对"一档 / 二档 / 三档"，
        // 用户读不出它们是同一件事（实测被提过）。而且"标准"听着像推荐项，
        // 实际默认是一档（快速）——名字本身在误导。
        // 档位名字由树模块的档位注册表生成（`LevelSpec::label_key`），不再手写第二份。
        ("diff.level", v) => v.parse::<u8>().ok().and_then(|n| {
            pc_core::level_registry()
                .levels()
                .iter()
                .find(|s| s.num == n)
                .map(|s| ChoiceLabel::Key(s.label_key))
        }),
        // 定时刷新：0 不是"0 秒"，是"关闭"——不翻译的话用户会以为它在狂刷。
        ("diff.auto_refresh_sec", "0") => Some(ChoiceLabel::Key("opt.refresh.off")),
        ("diff.auto_refresh_sec", "60") => Some(ChoiceLabel::Key("opt.refresh.60")),
        ("diff.auto_refresh_sec", "120") => Some(ChoiceLabel::Key("opt.refresh.120")),
        ("diff.auto_refresh_sec", "300") => Some(ChoiceLabel::Key("opt.refresh.300")),
        ("diff.auto_refresh_sec", "600") => Some(ChoiceLabel::Key("opt.refresh.600")),
        ("text.encoding", "auto") => Some(ChoiceLabel::Key("opt.enc.auto")),
        ("text.encoding", "utf8") => Some(ChoiceLabel::Key("opt.enc.utf8")),
        ("text.encoding", "utf16") => Some(ChoiceLabel::Key("opt.enc.utf16")),
        ("text.encoding", "ansi") => Some(ChoiceLabel::Key("opt.enc.ansi")),
        ("text.align", "diff") => Some(ChoiceLabel::Key("opt.align.diff")),
        ("text.align", "strict") => Some(ChoiceLabel::Key("opt.align.strict")),
        ("text.inline", "token") => Some(ChoiceLabel::Key("opt.inline.token")),
        ("text.inline", "char") => Some(ChoiceLabel::Key("opt.inline.char")),
        ("text.inline", "off") => Some(ChoiceLabel::Key("opt.inline.off")),
        _ => None,
    }
}

/// 这一项的合法取值（从值的规格里取，不在这里重复一份）。
/// 定时刷新的**显示顺序**：关闭、10、5、2、1 分钟（从长到短）。
///
/// 数据仍按升序存（`AUTO_REFRESH_VALUES`）：顺序是显示的事，值域是存储的事。
/// 与会话编辑窗同一顺序——两处不一致会让人以为"选项里选的是别的档"。
const AUTO_REFRESH_DISPLAY: &[&str] = &["0", "600", "300", "120", "60"];

pub fn choices_of(key: &str) -> &'static [&'static str] {
    if key == "diff.auto_refresh_sec" {
        return AUTO_REFRESH_DISPLAY;
    }
    match option_spec::spec(key).map(|s| s.kind) {
        Some(ValueKind::Choice(v)) => v,
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pc_core::option_spec::SPECS;

    #[test]
    fn every_page_has_a_label_key() {
        for p in PAGES {
            assert!(p.label_key.starts_with("page."), "页标签键: {}", p.label_key);
        }
    }

    #[test]
    fn every_visible_spec_has_a_view() {
        // 值的规格有、呈现没有 = 这一项在界面上永远看不见（旧栈 23 项隐形选项）。
        for s in SPECS {
            if s.kind == ValueKind::Hidden {
                continue;
            }
            assert!(
                view(s.key).is_some(),
                "配置项 {} 有值的规格却没有呈现规格",
                s.key
            );
        }
    }

    #[test]
    fn every_view_has_a_visible_spec() {
        // 反向：呈现里写了、值的规格里没有 = 界面上有个存不进去的假控件。
        for v in VIEWS {
            if v.key == "keymap" {
                continue; // 键位表是表结构，不走单值规格
            }
            let s = option_spec::spec(v.key).expect("呈现项必须有值的规格");
            assert_ne!(s.kind, ValueKind::Hidden, "{} 是隐藏项，不该出现在面板", v.key);
        }
    }

    #[test]
    fn every_view_belongs_to_a_real_page() {
        for v in VIEWS {
            assert!(
                PAGES.iter().any(|p| p.key == v.page),
                "{} 挂在不存在的页 {} 上",
                v.key,
                v.page
            );
        }
    }

    #[test]
    fn select_widgets_only_on_choices() {
        for v in VIEWS {
            if v.widget == Widget::Select {
                let s = option_spec::spec(v.key).expect("选项必须存在");
                assert!(
                    matches!(s.kind, ValueKind::Choice(_)),
                    "{} 用了下拉但值不是枚举",
                    v.key
                );
            }
        }
    }

    #[test]
    fn stepper_widgets_only_on_numbers() {
        for v in VIEWS {
            if v.widget == Widget::Stepper {
                let s = option_spec::spec(v.key).expect("选项必须存在");
                assert!(
                    matches!(s.kind, ValueKind::Int { .. } | ValueKind::Number { .. }),
                    "{} 用了步进但值不是数字",
                    v.key
                );
            }
        }
    }

    #[test]
    fn every_choice_value_has_a_display_name() {
        // 漏一个显示名，界面上就会出现英文原值（`zh-CN`）混在中文里。
        for v in VIEWS {
            for c in choices_of(v.key) {
                assert!(
                    choice_label(v.key, c).is_some(),
                    "{} 的取值 {} 没有显示名",
                    v.key,
                    c
                );
            }
        }
    }

    /// 定时档位那一项已经下线：选项表里不该再有它，间隔还在。
    ///
    /// 这条盯的是"删干净"——`option_view` 是界面的表，`option_spec` 是数据的表，
    /// 两张表少一张就会出现"界面上没有、命令行还能设"（或反过来）的怪状态。
    #[test]
    fn timer_level_option_is_gone_but_the_interval_stays() {
        assert!(
            view("diff.auto_refresh_level").is_none(),
            "选项表里不该再有这一项"
        );
        assert!(choices_of("diff.auto_refresh_level").is_empty());
        assert!(view("diff.auto_refresh_sec").is_some(), "定时间隔还在");
        assert!(!choices_of("diff.auto_refresh_sec").is_empty());
    }

    #[test]
    fn huge_note_quotes_the_hard_limit_from_code() {
        // 说明里那个「20 MB」必须与 `HUGE_LIMIT_MB` 一致。
        // 语言包里的数字是死的，常量是活的——这条测试把它们钉在一起：
        // 改常量忘了改文案，它会红（否则界面一直在说老数）。
        let (pack, _) = pc_core::lang::load("zh-CN", None);
        let note = pack.t("opt.note.text_huge");
        assert!(
            note.contains(&pc_core::text_rules::HUGE_LIMIT_MB.to_string()),
            "说明要和硬线一致：{note}"
        );
    }

    #[test]
    fn level_choices_are_generated_from_the_registry() {
        let reg = pc_core::level_registry();
        let nums: Vec<String> = reg.levels().iter().map(|s| s.num.to_string()).collect();
        assert_eq!(
            nums,
            pc_core::option_spec::DIFF_LEVEL_VALUES.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            "配置可选值与注册表档位编号一致"
        );
        for spec in reg.levels() {
            assert_eq!(
                choice_label("diff.level", &spec.num.to_string()),
                Some(ChoiceLabel::Key(spec.label_key))
            );
        }
        assert_eq!(choice_label("diff.level", "9"), None, "越界值没有档位文案");
    }

    #[test]
    fn level_names_come_from_the_session_dialog() {
        // 两处各起一套名字（"快速 / 标准 / 彻底"对"一档 / 二档 / 三档"）时，
        // 用户读不出它们是同一件事；而且"标准"听起来像推荐项——实际默认是一档。
        // 所以这里钉死：选项窗的档位文案就是会话编辑窗那三条。
        for (n, key) in [
            ("1", "cmp.rule.level.1"),
            ("2", "cmp.rule.level.2"),
            ("3", "cmp.rule.level.3"),
        ] {
            assert_eq!(
                choice_label("diff.level", n),
                Some(ChoiceLabel::Key(key)),
                "第 {n} 档"
            );
        }
    }

    #[test]
    fn auto_refresh_choices_are_longest_first_and_complete() {
        let shown = choices_of("diff.auto_refresh_sec");
        assert_eq!(
            shown,
            &["0", "600", "300", "120", "60"],
            "显示顺序：关闭在最前，其余从长到短（与会话编辑窗一致）"
        );
        // 显示顺序可以变，**集合不能变**：少一个值，界面上就永远选不到它。
        let mut displayed: Vec<&str> = shown.to_vec();
        displayed.sort_unstable();
        let mut allowed: Vec<&str> = match option_spec::spec("diff.auto_refresh_sec").map(|s| s.kind) {
            Some(ValueKind::Choice(v)) => v.to_vec(),
            other => panic!("定时间隔应当是可选值，实际 {other:?}"),
        };
        allowed.sort_unstable();
        assert_eq!(displayed, allowed, "显示表与值域必须是同一个集合");
    }

    #[test]
    fn language_names_are_native_never_translated() {
        // 语言那一项必须"自称"：任何界面语言下都写母语名。
        // 走键表就会被翻译（英文包里把中文写成 Chinese），等于没写。
        for tag in pc_core::lang::BUILTIN_TAGS {
            match choice_label("ui.language", tag) {
                Some(ChoiceLabel::Native(name)) => {
                    assert_eq!(
                        name,
                        pc_core::lang::native_name(tag).expect("内置包必须有母语名"),
                        "{tag} 母语名对不上"
                    );
                }
                _ => panic!("{tag} 应当用母语显示，不应走键表"),
            }
        }
        // 主题不走 choice_label 了（值就是显示名本身）；密度这类**该翻译**的仍走键表。
        assert!(matches!(
            choice_label("ui.density", "compact"),
            Some(ChoiceLabel::Key(_))
        ));
        assert!(choice_label("ui.theme", "light").is_none());
    }

    #[test]
    fn fonts_page_carries_both_font_groups_and_theme_page_is_separate() {
        // 原「外观」页拆两页（2026-12-20）：字体字号页管字体族/字号/统一开关/疏密，
        // 颜色主题页管主题选择（编辑器整页自绘）与「应用时自动保存主题色」开关。
        let fonts: Vec<&str> = views_of(PAGE_FONTS).iter().map(|v| v.key).collect();
        for k in [
            "ui.font_ui_family",
            "ui.font_ui_size",
            "ui.font_content_family",
            "ui.font_content_size",
            "ui.font_unified",
            "ui.density",
        ] {
            assert!(fonts.contains(&k), "字体字号页缺 {k}");
        }
        let theme: Vec<&str> = views_of(PAGE_THEME).iter().map(|v| v.key).collect();
        for k in ["ui.theme", "ui.theme_autosave_on_apply"] {
            assert!(theme.contains(&k), "颜色主题页缺 {k}");
        }
        assert!(!fonts.contains(&"ui.theme"), "主题选择不该留在字体字号页");
    }

    #[test]
    fn every_role_has_a_label_in_both_language_packs() {
        // 颜色主题页角色表的行标题走 `role.<角色键>`；漏一条会直接把键名显示给用户。
        for tag in pc_core::lang::BUILTIN_TAGS {
            let (pack, _) = pc_core::lang::load(tag, None);
            for role in pc_core::Role::ALL {
                let key = format!("role.{}", role.key());
                assert!(pack.has(&key), "{tag} 缺角色文案 {key}");
            }
            for g in [
                "theme.group.container",
                "theme.group.text",
                "theme.group.interact",
                "theme.group.diff_text",
                "theme.group.diff_row",
                "theme.group.table",
                "theme.group.status",
                "theme.group.text_compare",
                "theme.group.nav",
            ] {
                assert!(pack.has(g), "{tag} 缺分组标题 {g}");
            }
        }
    }

    #[test]
    fn pages_state_what_they_actually_lack() {
        // 判据两头都要钉：**缺的必须写明，不缺的不许挂**。
        //
        // 只钉前一头会逼着人往"不缺"的页上塞一条说明，用户读完以为功能缺了
        // （会话页就挂过"会话清单与逐条编辑暂不提供"，而会话树就是清单、
        // 编辑窗就是逐条编辑，2026-11-02 撤掉）。

        // 会话页：日志留存两项已接上，且确实不缺别的。
        assert!(
            !views_of(PAGE_SESSION).is_empty(),
            "会话页的日志留存两项要在"
        );
        assert!(
            pending_of(PAGE_SESSION).is_empty(),
            "会话页不缺东西，别挂假未做"
        );

        // 常用页：日期时间格式与文件操作三项都已接上消费者，不再挂待做。
        assert!(
            pending_of(PAGE_COMMON).is_empty(),
            "常用页的待做项已全部接消费者，不该再挂占位"
        );

        // 文本比较页：默认值全接上了，TAB 宽度与差异段间距也已实现，本页不再挂欠项。
        let text_keys: Vec<&str> = views_of(PAGE_TEXT).iter().map(|v| v.key).collect();
        assert!(text_keys.contains(&"text.tab_width"), "TAB 宽度要能改");
        assert!(text_keys.contains(&"text.diff_gap"), "差异段间距要能改");
        assert!(
            pending_of(PAGE_TEXT).is_empty(),
            "TAB 宽度与差异段间距已做，别再挂欠项"
        );
    }
}
