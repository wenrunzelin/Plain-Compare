//! 主题与产品配置的接线（从 `foundation/theme.rs` 拆出，2026-12-20）。
//!
//! 基座 `foundation/theme.rs` 只留角色/字号与内置色板（按索引取）；
//! 这里吃 `Settings`，避免 foundation 反向依赖应用域的配置模型。
//!
//! ## 主题身份：内置按索引、自定义按名字
//!
//! - 内置主题：`Theme::builtin(index)`；配置与界面里写的是**显示名**
//!   （语言包 `theme.builtin.<索引>`），程序内部不再用英文代号当键；
//! - 内置主题的用户覆盖：`settings.themes[显示名]`（`base` 为空）只存改过的角色；
//! - 自定义主题：`settings.themes[名字]`（`base` 非空）存全部 36 色，新增时从选中主题
//!   复制而来；解析时以 `base` 的解析结果为底再叠全部角色色；
//! - 优先级：用户覆盖 > 主题包 > 内置默认；环/过深退回索引 0（浅色）。
//!
//! ## 颜色主题页写入口（纯函数，好单测）
//!
//! [`save_theme_colors_into`] / [`create_custom_into`] / [`delete_custom_into`]：
//! 只改「主题表 + 当前主题名」两样，界面拿 `ConfigService::edit_themes` 把这两样
//! 交出来，其余配置不许绕开 `set`。

use std::collections::BTreeMap;

use pc_core::option_spec::{
    builtin_theme_index_of, builtin_theme_name, normalize_hex_color, valid_theme_name,
};
use pc_core::{Role, Settings, ThemeEntry};

use crate::foundation::theme::{parse_hex_color, Theme};

/// 把名字驻留成 `'static`（`Theme.name` 是 `&'static str`）。
///
/// 只用在内置显示名与配置里的自定义主题名：去重后每个不同名字只驻留一次，
/// 数量受限于语言包条目数 + 配置里的主题条目数（不是一个主题一次解析就漏一份）。
fn intern_name(name: &str) -> &'static str {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};
    static POOL: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut set = POOL
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(s) = set.get(name) {
        return s;
    }
    let leaked: &'static str = Box::leak(name.to_string().into_boxed_str());
    set.insert(leaked);
    leaked
}

fn role_by_key(key: &str) -> Option<Role> {
    Role::ALL.iter().copied().find(|r| r.key() == key)
}

fn apply_hex_colors(mut t: Theme, colors: &BTreeMap<String, String>) -> Theme {
    for (key, raw) in colors {
        let Some(role) = role_by_key(key) else {
            continue;
        };
        let Some(hex) = normalize_hex_color(raw) else {
            continue;
        };
        let Some(c) = parse_hex_color(&hex) else {
            continue;
        };
        t = t.with_role_color(role, c);
    }
    t
}

/// 解析某个主题名（不叠界面字号）。`depth` 兜环/过深。
fn resolve_depth(s: &Settings, name: &str, depth: u8) -> Theme {
    let language = &s.ui.language;
    if depth > 8 {
        return Theme::builtin(0);
    }
    let Some(entry) = s.themes.get(name) else {
        if let Some(idx) = builtin_theme_index_of(name, language) {
            return Theme::builtin(idx).set_name(intern_name(name));
        }
        // 配置写坏 / 手改出不存在的主題名：退回默认主题，不报错。
        let fallback = builtin_theme_name(0, language);
        return Theme::builtin(0).set_name(intern_name(&fallback));
    };
    if !entry.base.is_empty() {
        // 自定义主题：基底解析结果打底，再叠自己的全部角色色。
        let base = resolve_depth(s, &entry.base, depth + 1);
        let t = apply_hex_colors(base, &entry.colors);
        return t.as_custom(intern_name(name));
    }
    // 内置主题的用户覆盖（不知名条目在 clamp 已清掉；这里仍按索引兜底）。
    let base = match builtin_theme_index_of(name, language) {
        Some(idx) => Theme::builtin(idx),
        None => Theme::builtin(0),
    };
    apply_hex_colors(base, &entry.colors).set_name(intern_name(name))
}

impl Theme {
    /// 由配置建主题。
    ///
    /// 优先级：用户覆盖（`config.toml` 的角色色 / 自定义主题）> 主题包 > 内置默认。
    /// 用户改的「界面字号」是**界面基准字号**，其余界面角色按 `SMALL_RATIO` 等比例跟上
    /// ——见 [`Theme::set_ui_size`]。
    pub fn from_settings(s: &Settings) -> Self {
        let mut t = resolve_depth(s, &s.ui.theme, 0);
        t.set_ui_size(s.ui.font_ui_size as f32);
        t
    }
}

/// 某主题解析后的全部 36 个角色色（`角色键 -> #rrggbb`）。
pub(crate) fn theme_color_map(s: &Settings, name: &str) -> BTreeMap<String, String> {
    resolve_depth(s, name, 0).role_hex_map()
}

/// 配置里全部自定义主题名（按名字排序；不含内置主题）。
pub(crate) fn custom_theme_names(s: &Settings) -> Vec<String> {
    s.themes
        .iter()
        .filter(|(_, e)| !e.base.is_empty())
        .map(|(k, _)| k.clone())
        .collect()
}

/// 把一份角色色表规整成 `角色键 -> #rrggbb`；未知角色 / 坏色值都拒绝。
fn normalize_colors(colors: &BTreeMap<String, String>) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for (key, raw) in colors {
        let Some(role) = role_by_key(key) else {
            return Err(format!("unknown role: {key}"));
        };
        let hex = normalize_hex_color(raw).ok_or_else(|| format!("bad color: {raw}"))?;
        out.insert(role.key().to_string(), hex);
    }
    Ok(out)
}

/// 把选中主题的当前颜色存成「保存后的主题定义」。
///
/// - 内置主题：只把**与内置默认不同**的角色写进覆盖条目（键 = 当前语言显示名）；
///   全同则删掉覆盖；
/// - 自定义主题：整份 36 角色覆盖写回（`base` 不动）。
pub(crate) fn save_theme_colors_into(
    themes: &mut BTreeMap<String, ThemeEntry>,
    language: &str,
    name: &str,
    colors: &BTreeMap<String, String>,
) -> Result<(), String> {
    let norm = normalize_colors(colors)?;
    if let Some(idx) = builtin_theme_index_of(name, language) {
        let key = builtin_theme_name(idx, language);
        let defaults = Theme::builtin(idx).role_hex_map();
        let mut overrides: BTreeMap<String, String> = BTreeMap::new();
        for role in Role::ALL.iter() {
            let role_key = role.key();
            let want = norm.get(role_key);
            let def = defaults.get(role_key);
            if let (Some(w), Some(d)) = (want, def) {
                if w != d {
                    overrides.insert(role_key.to_string(), w.clone());
                }
            }
        }
        if overrides.is_empty() {
            themes.remove(&key);
        } else {
            themes.insert(
                key,
                ThemeEntry {
                    base: String::new(),
                    colors: overrides,
                },
            );
        }
        Ok(())
    } else if themes
        .get(name)
        .map(|e| !e.base.is_empty())
        .unwrap_or(false)
    {
        let base = themes.get(name).map(|e| e.base.clone()).unwrap_or_default();
        themes.insert(
            name.to_string(),
            ThemeEntry {
                base,
                colors: norm,
            },
        );
        Ok(())
    } else {
        Err(format!("not a theme: {name}"))
    }
}

/// 新增自定义主题：以 `copy_colors`（当前选中主题显示出来的颜色）为新主题的底。
///
/// 成功时把当前主题切到新名字（列表中选中即当前主题）。
pub(crate) fn create_custom_into(
    themes: &mut BTreeMap<String, ThemeEntry>,
    ui_theme: &mut String,
    language: &str,
    new_name: &str,
    base_theme: &str,
    copy_colors: &BTreeMap<String, String>,
) -> Result<(), String> {
    let name = new_name.trim();
    if !valid_theme_name(name) {
        return Err("bad theme name".to_string());
    }
    if builtin_theme_index_of(name, language).is_some() || themes.contains_key(name) {
        return Err("theme already exists".to_string());
    }
    let base = if let Some(idx) = builtin_theme_index_of(base_theme, language) {
        builtin_theme_name(idx, language)
    } else if themes
        .get(base_theme)
        .map(|e| !e.base.is_empty())
        .unwrap_or(false)
    {
        base_theme.to_string()
    } else {
        return Err("unknown base theme".to_string());
    };
    let colors = normalize_colors(copy_colors)?;
    if colors.len() != Role::COUNT {
        return Err("incomplete theme colors".to_string());
    }
    themes.insert(
        name.to_string(),
        ThemeEntry { base, colors },
    );
    *ui_theme = name.to_string();
    Ok(())
}

/// 删除自定义主题（内置不可删）。删的若是当前主题，自动回退到默认内置主题（索引 0）。
/// 返回是否真的删了。
pub(crate) fn delete_custom_into(
    themes: &mut BTreeMap<String, ThemeEntry>,
    ui_theme: &mut String,
    language: &str,
    name: &str,
) -> bool {
    let custom = themes
        .get(name)
        .map(|e| !e.base.is_empty())
        .unwrap_or(false);
    if !custom {
        return false;
    }
    themes.remove(name);
    if ui_theme == name {
        *ui_theme = builtin_theme_name(0, language);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::foundation::theme::Theme;
    use pc_core::{FontRole, Settings};

    const ZH: &str = "zh-CN";

    fn tname(index: usize) -> String {
        builtin_theme_name(index, ZH)
    }

    fn settings_with(theme: &str) -> Settings {
        let mut s = Settings::default();
        s.ui.language = ZH.to_string();
        s.ui.theme = theme.to_string();
        s
    }

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn settings_move_every_ui_role_together() {
        // 「界面字号」是**界面基准字号**：小字 / 标题 / 等宽都要跟着走。
        let mut s = Settings::default();
        s.ui.font_ui_size = 26.0;
        let t = Theme::from_settings(&s);
        assert_eq!(t.font_size(FontRole::Body), 26.0);
        assert_eq!(t.font_size(FontRole::Small), 19.0, "13/18 × 26 = 18.8 → 19");
        assert_eq!(t.font_size(FontRole::Heading), 35.0, "24/18 × 26 = 34.7 → 35");
        assert_eq!(t.font_size(FontRole::Mono), 20.0, "14/18 × 26 = 20.2 → 20");
    }

    #[test]
    fn default_ui_size_reproduces_the_builtin_table() {
        let t = Theme::from_settings(&Settings::default());
        assert_eq!(t.font_size(FontRole::Body), 18.0);
        assert_eq!(t.font_size(FontRole::Small), 13.0);
        assert_eq!(t.font_size(FontRole::Heading), 24.0);
        assert_eq!(t.font_size(FontRole::Mono), 14.0);
    }

    #[test]
    fn builtin_theme_resolves_by_display_name_and_keeps_index() {
        let mut s = settings_with(&tname(5)); // 樱粉
        let t = Theme::from_settings(&s);
        assert_eq!(t.builtin_index(), Some(5));
        assert_eq!(t.name, tname(5));
        assert_eq!(t.color(Role::Surface), Theme::builtin(5).color(Role::Surface));

        // 别的语言写法（英文包里的显示名）也认得出，解析到同一索引。
        s.ui.language = ZH.to_string();
        s.ui.theme = builtin_theme_name(5, "en-US");
        let t = Theme::from_settings(&s);
        assert_eq!(t.builtin_index(), Some(5));
    }

    #[test]
    fn builtin_theme_override_layers_over_palette() {
        let mut s = settings_with(&tname(0));
        save_theme_colors_into(
            &mut s.themes,
            ZH,
            &tname(0),
            &map(&[("surface", "#010203"), ("accent", "#abcdef")]),
        )
        .unwrap();
        assert!(s.themes[&tname(0)].base.is_empty(), "内置覆盖 base 为空");
        assert_eq!(s.themes[&tname(0)].colors.len(), 2, "只存与默认不同的角色");
        let t = Theme::from_settings(&s);
        assert_eq!(t.builtin_index(), Some(0));
        assert_eq!(t.color(Role::Surface), 0x010203);
        assert_eq!(t.color(Role::Accent), 0xabcdef);
        // 没改的角色仍走内置默认
        assert_eq!(t.color(Role::Success), Theme::builtin(0).color(Role::Success));
    }

    #[test]
    fn saving_unchanged_builtin_removes_override() {
        let mut s = settings_with(&tname(0));
        let defaults = theme_color_map(&s, &tname(0));
        save_theme_colors_into(&mut s.themes, ZH, &tname(0), &defaults).unwrap();
        assert!(s.themes.is_empty(), "全同于内置默认不留空覆盖");
    }

    #[test]
    fn custom_theme_copies_selected_and_resolves_own_name() {
        let mut s = settings_with(&tname(5)); // 樱粉
        let copied = theme_color_map(&s, &tname(5));
        create_custom_into(
            &mut s.themes,
            &mut s.ui.theme,
            ZH,
            "我的樱粉",
            &tname(5),
            &copied,
        )
        .unwrap();
        assert_eq!(s.ui.theme, "我的樱粉");
        assert_eq!(s.themes["我的樱粉"].base, tname(5));
        assert_eq!(s.themes["我的樱粉"].colors.len(), Role::COUNT);

        let t = Theme::from_settings(&s);
        assert_eq!(t.builtin_index(), None, "自定义主题按名字识别");
        assert_eq!(t.name, "我的樱粉");
        assert_eq!(t.color(Role::Surface), Theme::builtin(5).color(Role::Surface));

        // 改自定义主题里的一个角色
        let mut edited = theme_color_map(&s, "我的樱粉");
        edited.insert("surface".into(), "#123456".into());
        save_theme_colors_into(&mut s.themes, ZH, "我的樱粉", &edited).unwrap();
        assert_eq!(Theme::from_settings(&s).color(Role::Surface), 0x123456);
        // 基底名保持不变（自定义主题永远是独立的一份 36 色）
        assert_eq!(s.themes["我的樱粉"].base, tname(5));
    }

    #[test]
    fn custom_theme_rules_enforced() {
        let mut s = settings_with(&tname(0));
        let copied = theme_color_map(&s, &tname(0));
        // 内置显示名（任何语言）、重复名、非法名都拒绝
        assert!(create_custom_into(&mut s.themes, &mut s.ui.theme, ZH, &tname(0), &tname(0), &copied).is_err());
        assert!(create_custom_into(&mut s.themes, &mut s.ui.theme, ZH, &builtin_theme_name(1, "en-US"), &tname(0), &copied).is_err());
        assert!(create_custom_into(&mut s.themes, &mut s.ui.theme, ZH, "bad\nname", &tname(0), &copied).is_err());
        // 自定义主题名可以是从显示名派生的中文名（如「浅色-1」）
        assert!(create_custom_into(&mut s.themes, &mut s.ui.theme, ZH, "浅色-1", &tname(0), &copied).is_ok());
        create_custom_into(&mut s.themes, &mut s.ui.theme, ZH, "mine", &tname(0), &copied).unwrap();
        assert!(create_custom_into(&mut s.themes, &mut s.ui.theme, ZH, "mine", &tname(0), &copied).is_err());
        // 内置主题不可删
        assert!(!delete_custom_into(&mut s.themes, &mut s.ui.theme, ZH, &tname(0)));
        assert!(s.themes.get(&tname(0)).is_none());
        // 删当前自定义主题 → 回退默认内置主题
        assert!(delete_custom_into(&mut s.themes, &mut s.ui.theme, ZH, "mine"));
        assert_eq!(s.ui.theme, tname(0));
        assert!(!s.themes.contains_key("mine"));
    }

    #[test]
    fn adding_and_deleting_custom_themes_keeps_builtin_identity() {
        // 配置里存的是名字不是列表索引：增删自定义主题只动 themes 表与 ui.theme 的名字，
        // 内置 0..17 的索引来自固定语言表，不会被挤偏；剩下的自定义主题也不串位。
        let mut s = settings_with(&tname(5)); // 樱粉（索引 5）
        let copied = theme_color_map(&s, &tname(5));
        for name in ["甲", "乙", "丙"] {
            create_custom_into(&mut s.themes, &mut s.ui.theme, ZH, name, &tname(5), &copied)
                .unwrap();
        }
        // 当前是「丙」；切回内置樱粉再删中间的自定义主题「乙」
        s.ui.theme = tname(5).clone();
        assert!(delete_custom_into(&mut s.themes, &mut s.ui.theme, ZH, "乙"));
        assert_eq!(s.ui.theme, tname(5), "删别的自定义主题不动当前主题");
        assert_eq!(builtin_theme_index_of(&tname(5), ZH), Some(5));
        let t = Theme::from_settings(&s);
        assert_eq!(
            t.builtin_index(),
            Some(5),
            "删掉自定义主题后，内置主题仍按自己的索引解析"
        );
        assert_eq!(t.name, tname(5));
        // 剩下的自定义主题仍按名字解析到自己，不因「乙」被删而串位
        for name in ["甲", "丙"] {
            let t = resolve_depth(&s, name, 0);
            assert_eq!(t.name, name);
            assert_eq!(t.builtin_index(), None);
        }
    }

    #[test]
    fn cyclic_bases_fall_back_without_recursion() {
        let mut s = settings_with("a");
        s.themes.insert(
            "a".into(),
            ThemeEntry {
                base: "b".into(),
                colors: map(&[("surface", "#111111")]),
            },
        );
        s.themes.insert(
            "b".into(),
            ThemeEntry {
                base: "a".into(),
                colors: map(&[("surface", "#222222")]),
            },
        );
        // 不栈溢出；深度超限后退回浅色再叠色
        let t = Theme::from_settings(&s);
        assert_eq!(t.name, "a");
        assert_eq!(t.color(Role::Surface), 0x111111);
    }

    #[test]
    fn custom_theme_name_passes_through_ui_theme_setter() {
        let mut s = settings_with(&tname(0));
        let copied = theme_color_map(&s, &tname(0));
        create_custom_into(&mut s.themes, &mut s.ui.theme, ZH, "mine", &tname(0), &copied).unwrap();
        let mut svc = pc_core::ConfigService::boot(None);
        svc.edit_themes(|themes, ui_theme| {
            *themes = s.themes.clone();
            *ui_theme = tname(0);
        });
        svc.set("ui.theme", "mine").expect("自定义主题名应当可选");
        assert_eq!(svc.get("ui.theme").as_deref(), Some("mine"));
        // 没有登记的名字仍然拒绝
        assert!(svc.set("ui.theme", "nosuchtheme").is_err());
    }
}
