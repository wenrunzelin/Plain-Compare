//! 配置模块：**配置的唯一入口**，与界面层的 Shell 同构。
//!
//! ## 它管什么——以及不管什么
//!
//! **它不是必经闸门。** 在有这个模块之前，各个房间已经能自己读配置、自己判断生效；
//! 它做的事是**集中管理**，不是"卡在启动链上收过路费"。
//!
//! 具体只裁决**值**这件事：
//!
//! 1. **一处补齐**：文件缺项、值越界 → 用内置默认补齐。各房间不再各写一套兜底；
//! 2. **一处收集**：各房间（`shell` / `folder` / `text` / `session`）把自己的
//!    值规格交上来，模块合成一张表——"有哪些项、归谁"只有一个答案；
//! 3. **一处校验**：`set` 是唯一写入口，范围与枚举只在这里判一次；
//! 4. **一处管理**：导入、导出、恢复默认、写回文本，都在这里；
//! 5. **一处记账**：启动补过什么、丢过什么，`notes` 说一遍就够。
//!
//! **明确不管的三件事**（越界就成了新的庞然大物）：
//!
//! - 不替房间决定"这个值怎么用"——`diff.level = 3` 意味着什么，是文件夹模块的事；
//! - 不替装修模块决定"这一项怎么呈现"——叫什么名、放哪一页、用什么控件，
//!   是界面层的事（`pc_ui::option_view`）；
//! - 不强制房间每次来取——房间可以持一份 [`ConfigService::effective`] 快照自己用，
//!   只要**口径**来自这里（同一套默认、同一套校验），就是对的。
//!
//! 一句话：**它管「值」，不管「用途」与「呈现」。**（见 `docs/CONVENTIONS.md` · 配置边界）

use std::collections::BTreeMap;

use crate::config::{self, Settings, ThemeEntry};
use crate::option_spec::{self, OptionSpec, ValueKind};

/// 启动时发生过的事。写日志用，也进 dump。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigNote {
    /// 稳定键名，进日志与断言。
    pub kind: &'static str,
    /// 附注：路径、键名、数量。**不写句子**（见 `docs/CONVENTIONS.md` · 文案）。
    pub detail: String,
}

impl ConfigNote {
    fn new(kind: &'static str, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }
}

/// 配置模块。
///
/// 可克隆是为了让界面拿一份只读视图——**写永远是同一个实例**，
/// 不要在两个副本上各改一半（那是两份真值）。
#[derive(Clone)]
pub struct ConfigService {
    /// 当前生效值。**对外只读**——写必须走 [`ConfigService::set`]。
    effective: Settings,
    /// 各房间交上来的值规格，按 owner 分组。
    registry: BTreeMap<&'static str, Vec<OptionSpec>>,
    /// 启动过程中补过什么、丢过什么。
    notes: Vec<ConfigNote>,
    /// 启动时解析失败的原因（有值时说明用默认跑起来了）。
    parse_error: Option<String>,
}

impl ConfigService {
    /// 启动第一步。
    ///
    /// `text` 是配置文件内容：`None` = 文件不存在（首次运行）。
    /// **任何输入都不会让它失败**——配置坏了就用默认起来，这是"不许打不开"的底线。
    pub fn boot(text: Option<&str>) -> Self {
        let mut notes = Vec::new();
        let (effective, parse_error) = match text {
            None => {
                notes.push(ConfigNote::new("first-run", "defaults"));
                (Settings::default(), None)
            }
            Some(t) => match config::parse(t) {
                Ok(parsed) => {
                    if !parsed.clamps.is_empty() {
                        for c in &parsed.clamps {
                            notes.push(ConfigNote::new(
                                "clamped",
                                format!("{}={} -> {}", c.key, c.from, c.to),
                            ));
                        }
                    }
                    (parsed.settings, None)
                }
                Err(e) => {
                    let detail = e.to_string();
                    notes.push(ConfigNote::new("parse-failed", detail.clone()));
                    (Settings::default(), Some(detail))
                }
            },
        };

        Self {
            effective,
            registry: BTreeMap::new(),
            notes,
            parse_error,
        }
    }

    /// 房间登记自己的值规格。启动时各模块调用一次。
    ///
    /// 参数是"这一批项归谁"——将来 `folder` 页的过滤项由文件夹模块交上来，
    /// 配置模块不需要知道它们是什么，只管收下、合成、分发。
    pub fn register(&mut self, owner: &'static str, specs: &'static [OptionSpec]) {
        self.registry.insert(owner, specs.to_vec());
        // 收下时立刻补一次：某个房间登记了项，而当前值不合法（被手改坏了），
        // 就在启动阶段修好，别等渲染到那一页才炸。
        let base = Settings::default();
        for s in specs {
            if s.kind == ValueKind::Hidden {
                continue;
            }
            if option_spec::value_of(&self.effective, s.key).is_none() {
                self.notes
                    .push(ConfigNote::new("missing-key", s.key.to_string()));
                let default_value = option_spec::value_of(&base, s.key).unwrap_or_default();
                let _ = option_spec::apply(&mut self.effective, s.key, &default_value);
            }
        }
    }

    /// 哪个房间登记的。
    pub fn owner_of(&self, key: &str) -> Option<&'static str> {
        self.registry
            .iter()
            .find(|(_, specs)| specs.iter().any(|s| s.key == key))
            .map(|(owner, _)| *owner)
    }

    /// 登记情况（dump 与排障用）。
    pub fn registrations(&self) -> BTreeMap<&'static str, Vec<&'static str>> {
        self.registry
            .iter()
            .map(|(owner, specs)| (*owner, specs.iter().map(|s| s.key).collect()))
            .collect()
    }

    /// 当前生效值（只读）。
    ///
    /// 房间**持有这份快照自己用是允许的**——不必每读一个值都回来问一次。
    /// 前提只有一条：写要回到 [`ConfigService::set`]，否则就分叉成两份真值。
    pub fn effective(&self) -> &Settings {
        &self.effective
    }

    pub fn get(&self, key: &str) -> Option<String> {
        option_spec::value_of(&self.effective, key)
    }

    /// 当前用户主题表（自定义主题 + 内置主题覆盖）。只读。
    pub fn themes(&self) -> &BTreeMap<String, ThemeEntry> {
        &self.effective.themes
    }

    /// 颜色主题页写入口：**只**把主题表与当前主题名交给调用方改。
    ///
    /// 不开放整个 `Settings`：主题页的编辑器只该动这两处（改值仍要过
    /// `save_theme_colors_into` 等校验），其余配置不许绕开 `set`。
    pub fn edit_themes<R>(
        &mut self,
        f: impl FnOnce(&mut BTreeMap<String, ThemeEntry>, &mut String) -> R,
    ) -> R {
        f(&mut self.effective.themes, &mut self.effective.ui.theme)
    }

    /// 整表替换主题表（撤销改动时把基线主题表搬回来）。调用方负责先校验/规整。
    pub fn replace_themes(&mut self, themes: BTreeMap<String, ThemeEntry>) {
        self.effective.themes = themes;
    }

    /// 唯一的写入口。范围、枚举、类型都在这里校验。
    ///
    /// 界面、CLI、MCP 都走它——所以"界面拦得住的值"与"命令行设得进的值"永远一致。
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        option_spec::apply(&mut self.effective, key, value)
    }

    /// 一次改多项（导入用）。**全成功才留下**：一半成功一半失败最难查。
    pub fn set_many(&mut self, pairs: &[(String, String)]) -> Result<usize, String> {
        let mut probe = self.effective.clone();
        for (k, v) in pairs {
            // 错在哪里要带上键名：导入一次性几十项，只说"有一项不合法"等于没说。
            option_spec::apply(&mut probe, k, v).map_err(|e| format!("{k}: {e}"))?;
        }
        self.effective = probe;
        Ok(pairs.len())
    }

    /// 把**若干项**恢复成出厂值，返回真正改动的条数。
    ///
    /// 给选项窗的「恢复本页默认值」用：一页一页地回，不必把别的页也清掉。
    /// 只碰调用方点名的键——键位不在其中（那是 [`Self::reset_keymap`] 的事）。
    ///
    /// 走 `set` 而不是直接改结构体：一页里也有跨字段规则（自动刷新档位不得高于
    /// 比较档位），绕过校验会把界面置成一个选不出来的组合。
    pub fn reset_keys(&mut self, keys: &[&str]) -> usize {
        let defaults = Settings::default().flatten();
        let mut changed = 0usize;
        for key in keys {
            let Some((_, want)) = defaults.iter().find(|(k, _)| k == key) else {
                continue;
            };
            if self.get(key).as_deref() != Some(want.as_str()) && self.set(key, want).is_ok() {
                changed += 1;
            }
        }
        changed
    }

    /// 改一条键位（`binding` 为空 = 删掉这条覆盖，回到内置键位）。
    ///
    /// 校验三关与载入时同一套：命令名得认识、键位得过 [`validate_binding`]。
    /// **冲突不在这里拦**——那是界面的判断（同一组键给两条命令，按下去只有一条生效，
    /// 界面要看得到、用户要知道是哪两条），core 只保证"存进来的是合法键位"。
    pub fn set_keymap(&mut self, command: &str, binding: &str) -> Result<(), String> {
        if crate::CommandId::from_key(command).is_none() {
            return Err(format!("unknown command: {command}"));
        }
        if binding.trim().is_empty() {
            self.effective.keymap.remove(command);
            return Ok(());
        }
        let normalized = crate::command::validate_binding(binding).map_err(|e| e.detail())?;
        self.effective.keymap.insert(command.to_string(), normalized);
        Ok(())
    }

    /// 键位表回出厂（= 清空覆盖，全部用内置键位）。
    pub fn reset_keymap(&mut self) {
        self.effective.keymap.clear();
        self.notes.push(ConfigNote::new("reset-keymap", "all built-in"));
    }

    /// 恢复**所有选项**默认值，**连键位一起**。
    ///
    /// 与 [`Self::reset_to_defaults`] 的差别只有一句：那个保留用户键位（那是历史行为），
    /// 这个不保留——界面上「恢复所有选项默认值」按字面就是这个意思，
    /// 搭档也明确要它作为"测试前清成出厂"的那一下。
    /// 两者都只动工作副本，落盘仍要按「应用」。
    pub fn reset_all_options(&mut self) {
        self.effective = Settings::default();
        self.notes
            .push(ConfigNote::new("reset-all", "keymap cleared"));
    }

    /// 恢复全部默认。**不动键位表**——那是用户的肌肉记忆，不在"恢复默认"的语义里。
    pub fn reset_to_defaults(&mut self) {
        let keymap = std::mem::take(&mut self.effective.keymap);
        self.effective = Settings::default();
        self.effective.keymap = keymap;
        self.notes
            .push(ConfigNote::new("reset-defaults", "kept keymap"));
    }

    /// 写回文本：以模板为骨架只替换值（注释要保住）。
    pub fn save_text(&self, template: &str) -> String {
        option_spec::to_toml(&self.effective, template)
    }

    /// 导出成 JSON：`{ "键": "值", ... }`，与 `flatten()` 的键完全一致。
    pub fn export_json(&self) -> String {
        let map: serde_json::Map<String, serde_json::Value> = self
            .effective
            .flatten()
            .into_iter()
            .map(|(k, v)| (k.to_string(), serde_json::Value::String(v)))
            .collect();
        serde_json::to_string_pretty(&serde_json::Value::Object(map))
            .unwrap_or_else(|_| "{}".to_string())
    }

    /// 导入 JSON。键不认识、值不合法都直接失败，不半途而废。
    ///
    /// 导出的是**完整快照**（含 `format` 这类不可编辑项），
    /// 导入只应用**可编辑项**——否则"导出再导入"会永远失败在 `format` 上。
    pub fn import_json(&mut self, text: &str) -> Result<usize, String> {
        let v: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("json: {e}"))?;
        let obj = v
            .as_object()
            .ok_or_else(|| "json: top-level value must be an object".to_string())?;
        let pairs: Vec<(String, String)> = obj
            .iter()
            .filter(|(k, _)| {
                option_spec::spec(k)
                    .map(|s| s.kind != ValueKind::Hidden)
                    .unwrap_or(false)
            })
            .map(|(k, val)| {
                let s = match val {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                (k.clone(), s)
            })
            .collect();
        if pairs.is_empty() {
            return Err("json: no editable keys".to_string());
        }
        self.set_many(&pairs)
    }

    /// 补记一条启动记事。
    ///
    /// 给装配层用：文件读不了、留档成功/失败这类**只有碰文件的人才知道**的事，
    /// 由它补进来，最终和模块自己的记事一起落日志。
    pub fn mark(&mut self, kind: &'static str, detail: impl Into<String>) {
        self.notes.push(ConfigNote::new(kind, detail));
    }

    pub fn notes(&self) -> &[ConfigNote] {
        &self.notes
    }

    pub fn parse_error(&self) -> Option<&str> {
        self.parse_error.as_deref()
    }

    /// dump 用：当前值 + 登记情况 + 启动记事。
    pub fn dump(&self) -> serde_json::Value {
        let owners = self.registrations();
        serde_json::json!({
            "values": self
                .effective
                .flatten()
                .into_iter()
                .map(|(k, v)| (k.to_string(), serde_json::Value::String(v)))
                .collect::<serde_json::Map<String, serde_json::Value>>(),
            "owners": owners,
            "notes": self
                .notes
                .iter()
                .map(|n| serde_json::json!({ "kind": n.kind, "detail": n.detail }))
                .collect::<Vec<_>>(),
            "parse_error": self.parse_error,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_template;
    use crate::option_spec::{OWNER_FOLDER, SPECS};

    #[test]
    fn boot_without_file_uses_defaults_and_says_so() {
        let c = ConfigService::boot(None);
        assert_eq!(c.effective(), &Settings::default());
        assert!(c.notes().iter().any(|n| n.kind == "first-run"));
        assert_eq!(c.parse_error(), None);
    }

    #[test]
    fn broken_file_still_boots_with_defaults() {
        // 「配置坏了也要能起来」是底线，不是尽力而为。
        let c = ConfigService::boot(Some("this is not toml = = ="));
        assert_eq!(c.effective(), &Settings::default());
        assert!(c.parse_error().is_some());
    }

    #[test]
    fn out_of_range_values_are_clamped_and_noted() {
        let c = ConfigService::boot(Some("format = 1\n[diff]\nlevel = 9\n"));
        assert_eq!(c.get("diff.level").as_deref(), Some("3"), "越界应夹回");
        assert!(
            c.notes()
                .iter()
                .any(|n| n.kind == "clamped" && n.detail.contains("diff.level")),
            "夹取必须留痕: {:?}",
            c.notes()
        );
    }

    #[test]
    fn set_is_the_single_write_path_and_validates() {
        let mut c = ConfigService::boot(None);
        assert!(c.set("ui.theme", "深色").is_ok());
        assert_eq!(c.get("ui.theme").as_deref(), Some("深色"));
        assert!(c.set("ui.theme", "neon").is_err());
        assert!(c.set("nope.nope", "1").is_err());
        assert_eq!(
            c.get("ui.theme").as_deref(),
            Some("深色"),
            "失败不能改坏现值"
        );
    }

    #[test]
    fn register_records_the_owner() {
        let mut c = ConfigService::boot(None);
        c.register(OWNER_FOLDER, SPECS);
        assert!(c.registrations().contains_key(OWNER_FOLDER));
    }

    #[test]
    fn export_import_round_trip() {
        let mut c = ConfigService::boot(None);
        c.set("ui.theme", "深色").unwrap();
        c.set("log.keep_days", "30").unwrap();
        let json = c.export_json();

        let mut fresh = ConfigService::boot(None);
        let n = fresh.import_json(&json).expect("导出的东西必须能导回来");
        let editable = SPECS.iter().filter(|s| s.kind != ValueKind::Hidden).count();
        assert_eq!(n, editable, "可编辑项应当全部导入");
        assert_eq!(fresh.get("ui.theme").as_deref(), Some("深色"));
        assert_eq!(fresh.get("log.keep_days").as_deref(), Some("30"));
    }

    #[test]
    fn bad_import_changes_nothing() {
        let mut c = ConfigService::boot(None);
        let before = c.effective().clone();
        let bad = r#"{"ui.theme":"深色","ui.font_ui_size":"999"}"#;
        assert!(c.import_json(bad).is_err());
        assert_eq!(c.effective(), &before, "失败时一项都不许变");
    }

    #[test]
    fn set_keymap_normalizes_and_rejects_junk() {
        let mut c = ConfigService::boot(None);
        // 用户写 `Ctrl+Shift+K` 也认，存成短横线形。
        c.set_keymap("toggle_theme", "Ctrl+Shift+K").unwrap();
        assert_eq!(
            c.effective().keymap.get("toggle_theme").map(|s| s.as_str()),
            Some("ctrl-shift-k")
        );
        // 不认识的命令、残缺的键位都拒绝。
        assert!(c.set_keymap("no_such_command", "ctrl-k").is_err());
        assert!(c.set_keymap("toggle_theme", "ctrl-").is_err());
        // 空串 = 删掉覆盖，回到内置。
        c.set_keymap("toggle_theme", "").unwrap();
        assert!(c.effective().keymap.is_empty());
    }

    #[test]
    fn reset_keys_only_touches_the_page_and_keeps_keymap() {
        let mut c = ConfigService::boot(None);
        c.set("ui.theme", "深色").unwrap();
        c.set("ui.font_ui_size", "24").unwrap();
        c.set("diff.level", "3").unwrap();
        c.set_keymap("toggle_theme", "ctrl-shift-k").unwrap();

        assert_eq!(c.reset_keys(&["ui.theme", "ui.font_ui_size"]), 2);
        assert_eq!(c.get("ui.theme").as_deref(), Some("浅色"));
        assert_eq!(c.get("ui.font_ui_size").as_deref(), Some("18"));
        assert_eq!(c.get("diff.level").as_deref(), Some("3"), "别的页不该被动");
        assert_eq!(
            c.effective().keymap.get("toggle_theme").map(|s| s.as_str()),
            Some("ctrl-shift-k"),
            "恢复某页不该动键位"
        );
        // 已经是默认值的那一项不算"改动"。
        assert_eq!(c.reset_keys(&["ui.theme"]), 0);
    }

    #[test]
    fn reset_all_options_clears_everything_including_keys() {
        let mut c = ConfigService::boot(None);
        c.set("ui.theme", "深色").unwrap();
        c.set_keymap("toggle_theme", "ctrl-shift-k").unwrap();
        c.reset_all_options();
        assert_eq!(c.get("ui.theme").as_deref(), Some("浅色"));
        assert!(c.effective().keymap.is_empty(), "全部恢复要连键位一起");
    }

    #[test]
    fn reset_keeps_keymap() {
        let mut c = ConfigService::boot(None);
        c.effective
            .keymap
            .insert("toggle_theme".to_string(), "f5".to_string());
        c.set("ui.theme", "深色").unwrap();
        c.reset_to_defaults();
        assert_eq!(c.get("ui.theme").as_deref(), Some("浅色"));
        assert_eq!(
            c.effective().keymap.get("toggle_theme").map(|s| s.as_str()),
            Some("f5"),
            "恢复默认不该抹掉用户的键位"
        );
    }

    #[test]
    fn themes_only_change_counts_as_a_config_diff() {
        use crate::config::ThemeEntry;
        let mut c = ConfigService::boot(None);
        let before = c.effective().clone();
        // 空覆盖写进去不改变值（save_theme_colors_into 对全同内置默认会删条目），
        // 这里直接验证「主题表有变化」时 differs 为真、diff 有记录。
        let mut with_theme = before.clone();
        with_theme.themes.insert(
            "mine".into(),
            ThemeEntry {
                base: "浅色".into(),
                colors: std::collections::BTreeMap::from([("surface".to_string(), "#010203".to_string())]),
            },
        );
        assert!(option_spec::differs(&before, &with_theme));
        let d = option_spec::diff(&before, &with_theme);
        assert!(d.iter().any(|x| x.key == "themes"), "{d:?}");
        // edit_themes 只交主题表与当前主题名；改别的配置仍要走 set
        c.edit_themes(|themes, ui_theme| {
            *themes = with_theme.themes.clone();
            *ui_theme = "浅色".into();
        });
        assert!(option_spec::differs(&before, c.effective()));
        assert_eq!(c.themes().len(), 1);
        // 全部恢复默认连主题表一起清
        c.reset_all_options();
        assert!(c.themes().is_empty());
    }

    #[test]
    fn save_text_keeps_comments() {
        let mut c = ConfigService::boot(None);
        c.set("ui.theme", "深色").unwrap();
        let text = c.save_text(&default_template());
        assert!(text.contains("theme = \"深色\""));
        assert!(text.contains('#'), "注释是 config.toml 存在的理由");
        let again = ConfigService::boot(Some(&text));
        assert_eq!(again.get("ui.theme").as_deref(), Some("深色"));
    }

    #[test]
    fn dump_carries_values_notes_and_parse_error() {
        let c = ConfigService::boot(Some("bad = = "));
        let d = c.dump();
        assert!(d["values"].as_object().is_some());
        assert!(d["parse_error"].as_str().is_some());
    }
}
