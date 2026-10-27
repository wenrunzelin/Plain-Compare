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
//! `选项配置规划.md` §20.1 定的八页：常用 / 外观 / 会话 / 文件（夹）比较 /
//! 文本比较 / 快捷键 / 配置管理 / 关于。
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
pub const PAGE_APPEARANCE: &str = "appearance";
pub const PAGE_SESSION: &str = "session";
pub const PAGE_FOLDER: &str = "folder";
pub const PAGE_TEXT: &str = "text";
pub const PAGE_KEYS: &str = "keys";
pub const PAGE_MANAGE: &str = "manage";
pub const PAGE_ABOUT: &str = "about";

pub const PAGES: &[Page] = &[
    Page {
        key: PAGE_COMMON,
        label_key: keys::PAGE_COMMON,
    },
    Page {
        key: PAGE_APPEARANCE,
        label_key: keys::PAGE_APPEARANCE,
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
    /// 键位表：一行一个命令，显示动作与当前键。
    KeyTable,
    /// 一组按钮（导入/导出/恢复默认）。
    Buttons,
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
    // ---- 外观 ----
    OptionView {
        key: "ui.theme",
        label_key: "opt.ui.theme",
        page: PAGE_APPEARANCE,
        widget: Widget::Select,
    },
    OptionView {
        key: "ui.font_ui_family",
        label_key: "opt.ui.font_ui_family",
        page: PAGE_APPEARANCE,
        widget: Widget::FontSelect,
    },
    OptionView {
        key: "ui.font_ui_size",
        label_key: "opt.ui.font_ui_size",
        page: PAGE_APPEARANCE,
        widget: Widget::Stepper,
    },
    OptionView {
        key: "ui.font_content_family",
        label_key: "opt.ui.font_content_family",
        page: PAGE_APPEARANCE,
        widget: Widget::FontSelect,
    },
    OptionView {
        key: "ui.font_content_size",
        label_key: "opt.ui.font_content_size",
        page: PAGE_APPEARANCE,
        widget: Widget::Stepper,
    },
    OptionView {
        key: "ui.font_unified",
        label_key: "opt.ui.font_unified",
        page: PAGE_APPEARANCE,
        widget: Widget::Checkbox,
    },
    OptionView {
        key: "ui.density",
        label_key: "opt.ui.density",
        page: PAGE_APPEARANCE,
        widget: Widget::Select,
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
    // ---- 快捷键 ----
    OptionView {
        key: "keymap",
        label_key: "opt.keys.table",
        page: PAGE_KEYS,
        widget: Widget::KeyTable,
    },
    // ---- 配置管理 ----
    OptionView {
        key: "log.keep_days",
        label_key: "opt.log.keep_days",
        page: PAGE_MANAGE,
        widget: Widget::Stepper,
    },
    OptionView {
        key: "log.dir",
        label_key: "opt.log.dir",
        page: PAGE_MANAGE,
        widget: Widget::Text,
    },
];

/// 某一页里由字段表驱动的项（按 `VIEWS` 的顺序）。
pub fn views_of(page: &str) -> Vec<&'static OptionView> {
    VIEWS.iter().filter(|v| v.page == page).collect()
}

pub fn view(key: &str) -> Option<&'static OptionView> {
    VIEWS.iter().find(|v| v.key == key)
}

/// 某页还没有选项可填的部分，用一句话交代"缺什么、等哪一版"。
///
/// 立空壳页最怕的是空白一片，用户以为坏了；写明缺什么，他心里有数。
pub fn pending_of(page: &str) -> &'static [(&'static str, &'static str)] {
    match page {
        PAGE_COMMON => &[
            ("opt.pending.context_menu", "opt.pending.m6"),
            ("opt.pending.date_format", "opt.pending.m6"),
            ("opt.pending.file_ops", "opt.pending.m6"),
        ],
        PAGE_SESSION => &[
            ("opt.pending.session_list", "opt.pending.m2"),
            ("opt.pending.session_spec", "opt.pending.m2"),
            ("opt.pending.session_compare", "opt.pending.m2"),
            ("opt.pending.session_filter", "opt.pending.m2"),
        ],
        PAGE_TEXT => &[
            ("opt.pending.encoding", "opt.pending.m2"),
            ("opt.pending.big_file", "opt.pending.m2"),
            ("opt.pending.ignore_three", "opt.pending.m2"),
            ("opt.pending.tab_width", "opt.pending.m2"),
        ],
        PAGE_KEYS => &[("opt.pending.rebind", "opt.pending.m6")],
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

/// 枚举值的显示名（`light` → `opt.theme.light`）。
///
/// 值的**合法列表**在 `pc_core::option_spec`，这里只补显示名——
/// 两者分开，换语言不用动配置模块。
pub fn choice_label(key: &str, value: &str) -> Option<&'static str> {
    match (key, value) {
        ("ui.theme", "light") => Some("opt.theme.light"),
        ("ui.theme", "dark") => Some("opt.theme.dark"),
        ("ui.language", "zh-CN") => Some("opt.lang.zh"),
        ("ui.language", "en-US") => Some("opt.lang.en"),
        ("ui.density", "compact") => Some("opt.density.compact"),
        ("ui.density", "normal") => Some("opt.density.normal"),
        ("ui.density", "comfortable") => Some("opt.density.comfortable"),
        ("diff.level", "1") => Some("opt.level.quick"),
        ("diff.level", "2") => Some("opt.level.normal"),
        ("diff.level", "3") => Some("opt.level.thorough"),
        _ => None,
    }
}

/// 这一项的合法取值（从值的规格里取，不在这里重复一份）。
pub fn choices_of(key: &str) -> &'static [&'static str] {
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

    #[test]
    fn appearance_page_carries_both_font_groups() {
        // 规划 20.3：界面字体与内容字体各有一族一字号，外加统一开关。
        let keys: Vec<&str> = views_of(PAGE_APPEARANCE).iter().map(|v| v.key).collect();
        for k in [
            "ui.font_ui_family",
            "ui.font_ui_size",
            "ui.font_content_family",
            "ui.font_content_size",
            "ui.font_unified",
        ] {
            assert!(keys.contains(&k), "外观页缺 {k}");
        }
    }

    #[test]
    fn pages_without_options_declare_what_is_missing() {
        // 空壳页必须写明缺什么，否则用户以为坏了。
        for page in [PAGE_SESSION, PAGE_TEXT] {
            assert!(views_of(page).is_empty(), "{page} 现在应当还没有选项");
            assert!(!pending_of(page).is_empty(), "{page} 是空壳，必须写明缺什么");
        }
    }
}
