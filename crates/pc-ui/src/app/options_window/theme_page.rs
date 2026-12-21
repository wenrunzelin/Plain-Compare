//! 选项窗「颜色主题」页：主题列表 + 角色色编辑器（2026-12-20；多轮按截图调整）。
//!
//! 布局（搭档定，第五轮按截图箭头调整）：
//! - 页面标题行（由 `render.rs` 渲染）：`颜色主题` 右边紧跟简短使用说明（角色表备注）；
//! - 左栏（固定宽，不参与整页滚动）：
//!   顶部「新增主题 / 删除主题」→ **主题列表（自己竖向滚动）**
//!   → 底部一行主题备注「列表中选中的主题就是当前主题」；
//! - 右栏（占满剩余高度）：
//!   首行左「当前主题」标签 + **短文本框**（固定约 12 个小字号宽）、右「保存主题色」
//!   （有未保存改动时按钮左侧显示提示）→ **角色表（自己竖向滚动）**
//!   → 底部选项「点击应用时未保存的主题自动保存」。
//!
//! 口径：
//! - **主题名就是界面显示的名字**：内置主题走语言包 `theme.builtin.<索引>`（浅色/暖阳/…），
//!   自定义主题就是用户起的名字；配置 `ui.theme` 与 `[themes.<名字>]` 里写的是同一个名字。
//!   程序内部不使用英文代号，内置主题按索引（`Theme::builtin(index)`）识别；
//! - **列表中选中的主题就是当前主题**：点列表项直接改工作副本的 `ui.theme`（点「应用」生效）；
//! - 再点一次当前选中的主题 = **放弃未保存改动**，回到已保存颜色（不再设「恢复本主题默认」按钮）；
//! - **每个角色占一行**：角色名 + 色块 + HEX + R/G/B 三个数字框（0..=255），不拆两行；
//! - 改颜色先落草稿（`theme_drafts`），点「保存主题色」才写进工作副本的 `themes` 表；
//!   点「应用」时按 `ui.theme_autosave_on_apply` 决定要不要连草稿一起保存；
//! - **颜色输入**：每行 = 色块 + HEX 文本框 + R/G/B 三个**数字文本框**（0..=255；Esc 放弃、
//!   Enter/失焦提交），不再用只能拖的滑条——数字框才能精确调整；
//! - **当前主题文本框**平时显示选中主题的名字；把它改成另一个名字再点「保存主题色」=
//!   以当前选中主题显示色为底**新建自定义主题**并切为当前主题（与其它内置主题名重名会拒绝）；
//!   「新增主题」按钮把文本框填成 `<当前主题名>-1`（已被占用则 `-2` / `-3`…）；
//! - 删除主题：只允许自定义主题；删的若正是当前主题，自动回退到默认内置主题（索引 0）。

use std::collections::BTreeMap;

use gpui::*;
use pc_core::lang::keys;
use pc_core::{FontRole, Role, Settings};

use super::{EditAction, OptionsWindow};
use crate::{Metrics, Theme};

/// 角色表分组（顺序即编辑器里的显示顺序）。每组带一个文案键。
const ROLE_GROUPS: &[(&str, &[Role])] = &[
    (
        "theme.group.container",
        &[
            Role::Surface,
            Role::SurfaceAlt,
            Role::SurfaceRaised,
            Role::Border,
            Role::Divider,
        ],
    ),
    (
        "theme.group.text",
        &[
            Role::TextPrimary,
            Role::TextSecondary,
            Role::TextDisabled,
            Role::TextOnAccent,
        ],
    ),
    (
        "theme.group.interact",
        &[
            Role::Accent,
            Role::AccentHover,
            Role::Selection,
            Role::Hover,
            Role::FocusRing,
        ],
    ),
    (
        "theme.group.diff_text",
        &[
            Role::DiffNewer,
            Role::DiffOlder,
            Role::DiffUnique,
            Role::DiffSpecial,
            Role::DiffSame,
        ],
    ),
    (
        "theme.group.diff_row",
        &[
            Role::RowSpecial,
            Role::RowSpecialSelected,
            Role::RowPlaceholder,
            Role::RowCursor,
        ],
    ),
    (
        "theme.group.table",
        &[Role::ZebraBand, Role::GridLine, Role::Seam, Role::GuideLine],
    ),
    (
        "theme.group.status",
        &[Role::Warn, Role::Danger, Role::Success],
    ),
    (
        "theme.group.text_compare",
        &[Role::TextAdded, Role::TextRemoved, Role::InlineHit],
    ),
    (
        "theme.group.nav",
        &[Role::NavChanged, Role::NavLeftOnly, Role::NavRightOnly],
    ),
];

/// HEX 输入格按键：只收十六进制字符与 `#`，最长 7 字符；Enter 提交 / Esc 放弃。
pub(crate) fn hex_key(buf: &mut String, key: &str, key_char: Option<&str>) -> EditAction {
    match key {
        "enter" => EditAction::Commit,
        "escape" => EditAction::Cancel,
        "backspace" => {
            buf.pop();
            EditAction::Changed
        }
        _ => match key_char {
            Some(c) if !c.is_empty() && c.chars().all(|ch| ch.is_ascii_hexdigit() || ch == '#') => {
                if buf.len() < 7 {
                    buf.push_str(c);
                    EditAction::Changed
                } else {
                    EditAction::Ignored
                }
            }
            _ => EditAction::Ignored,
        },
    }
}

/// R/G/B 数字文本框按键：只收数字，最长 3 位（0..=255）；Enter 提交 / Esc 放弃。
pub(crate) fn chan_key(buf: &mut String, key: &str, key_char: Option<&str>) -> EditAction {
    match key {
        "enter" => EditAction::Commit,
        "escape" => EditAction::Cancel,
        "backspace" => {
            buf.pop();
            EditAction::Changed
        }
        _ => match key_char {
            Some(c) if !c.is_empty() && c.chars().all(|ch| ch.is_ascii_digit()) => {
                if buf.len() < 3 {
                    buf.push_str(c);
                    EditAction::Changed
                } else {
                    EditAction::Ignored
                }
            }
            _ => EditAction::Ignored,
        },
    }
}

/// 「当前主题」文本框按键：收任意非控制字符（空格可、中文可，与 `valid_theme_name` 同规），
/// 但拒绝 `"` 与 `\`；最长 32 字符。
pub(crate) fn theme_name_key(buf: &mut String, key: &str, key_char: Option<&str>) -> EditAction {
    match key {
        "enter" => EditAction::Commit,
        "escape" => EditAction::Cancel,
        "backspace" => {
            buf.pop();
            EditAction::Changed
        }
        _ => match key_char {
            Some(c) if !c.is_empty() => {
                let mut changed = false;
                for ch in c.chars() {
                    if !ch.is_control()
                        && ch != '"'
                        && ch != '\\'
                        && buf.chars().count() < 32
                    {
                        buf.push(ch);
                        changed = true;
                    }
                }
                if changed {
                    EditAction::Changed
                } else {
                    EditAction::Ignored
                }
            }
            _ => EditAction::Ignored,
        },
    }
}

/// 取颜色某个通道（0=R,1=G,2=B）。
pub(crate) fn channel_of(color: u32, ch: usize) -> u8 {
    match ch {
        0 => ((color >> 16) & 0xff) as u8,
        1 => ((color >> 8) & 0xff) as u8,
        _ => (color & 0xff) as u8,
    }
}

/// 改颜色某个通道，保留其余两个通道。
pub(crate) fn set_channel(color: u32, ch: usize, val: u8) -> u32 {
    let shift = match ch {
        0 => 16,
        1 => 8,
        _ => 0,
    };
    (color & !(0xff << shift)) | ((val as u32) << shift)
}

/// 新增主题时给文本框的默认名字：`<当前主题>-1`；已被占用就依次 `-2`、`-3`…。
///
/// 名字总长受 `valid_theme_name` 的 32 字符上限约束：基底太长时截短再加后缀。
pub(crate) fn next_copy_name(selected: &str, existing: &[String]) -> String {
    let taken = |n: &str| existing.iter().any(|e| e == n);
    for i in 1..=9999u32 {
        let suffix = format!("-{i}");
        let max_base = 32usize.saturating_sub(suffix.len()).max(1);
        let base: String = selected.chars().take(max_base).collect();
        let base = if base.is_empty() {
            "theme".to_string()
        } else {
            base
        };
        let cand = format!("{base}{suffix}");
        if !taken(&cand) {
            return cand;
        }
    }
    format!("{selected}-1")
}

impl OptionsWindow {
    /// 主题列表：内置在前、自定义按名字追加。
    ///
    /// **显示顺序**：浅色（索引 0）打头 → 暖阳…黑曜石（索引 2..=17）→ 深色（索引 1）垫底。
    /// 深色紧挨浅色夹在彩色主题中间显得突兀（搭档 2026-12-20 定）；顺序只是显示，
    /// 内置身份仍是固定索引，选中/删除/保存一律按名字。
    pub(super) fn theme_names(s: &Settings) -> Vec<String> {
        let builtin = pc_core::option_spec::builtin_theme_names(&s.ui.language);
        let mut out = Vec::with_capacity(builtin.len() + 4);
        if let Some(first) = builtin.first() {
            out.push(first.clone());
        }
        for n in builtin.iter().skip(2) {
            out.push(n.clone());
        }
        if let Some(dark) = builtin.get(1) {
            out.push(dark.clone());
        }
        for n in crate::app::theme_roles::custom_theme_names(s) {
            if !out.contains(&n) {
                out.push(n);
            }
        }
        out
    }

    /// 当前选中的主题名（= 工作副本的 `ui.theme`；不在列表里则退回默认内置主题索引 0）。
    pub(super) fn selected_theme_name(&self) -> String {
        let s = self.config.effective();
        if Self::theme_names(s).iter().any(|n| n == &s.ui.theme) {
            s.ui.theme.clone()
        } else {
            pc_core::option_spec::builtin_theme_name(0, &s.ui.language)
        }
    }

    /// 选中主题保存后的颜色（工作副本解析结果）。
    fn selected_saved_colors(&self, selected: &str) -> BTreeMap<String, String> {
        crate::app::theme_roles::theme_color_map(self.config.effective(), selected)
    }

    /// 选中主题**显示出来**的颜色（保存值 + 未保存草稿）。
    pub(super) fn selected_display_colors(&self, selected: &str) -> BTreeMap<String, String> {
        let mut m = self.selected_saved_colors(selected);
        if let Some(d) = self.theme_drafts.get(selected) {
            for (k, v) in d {
                m.insert(k.clone(), v.clone());
            }
        }
        m
    }

    /// 让「当前主题」文本框回到选中主题的**显示名**（切换主题/放弃编辑时用）。
    fn reset_theme_name_buffer(&mut self, selected: &str) {
        self.theme_name_for = selected.to_string();
        self.theme_name_buf = selected.to_string();
        self.theme_name_editing = false;
    }

    /// 文本框内容是否已改成另一个名字（= 保存时另存为新自定义主题）。
    ///
    /// 空文本框视为不改名；与选中主题的**显示名**相同也视为不改名
    /// （显示名 = 内置走语言包、自定义就是自己名字）。
    fn theme_name_changed(&self, selected: &str) -> Option<String> {
        let typed = self.theme_name_buf.trim().to_string();
        if typed.is_empty() || typed == selected {
            None
        } else {
            Some(typed)
        }
    }

    /// 写一条角色色草稿；草稿回到与保存值完全一致时把该主题的草稿删掉（不再算未保存）。
    fn set_role_hex_draft(&mut self, cx: &mut Context<Self>, role_key: &str, hex: String) {
        let selected = self.selected_theme_name();
        let saved = self.selected_saved_colors(&selected);
        let mut draft = self.theme_drafts.remove(&selected).unwrap_or_default();
        draft.insert(role_key.to_string(), hex);
        let mut disp = saved.clone();
        for (k, v) in &draft {
            disp.insert(k.clone(), v.clone());
        }
        if disp != saved {
            self.theme_drafts.insert(selected, draft);
        }
        cx.notify();
    }

    /// 进入某角色某通道（0=R / 1=G / 2=B）的数字输入态（草稿框填当前值）。
    pub(super) fn begin_theme_chan_edit(
        &mut self,
        role_idx: usize,
        ch: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(role) = Role::ALL.get(role_idx).copied() else {
            return;
        };
        let selected = self.selected_theme_name();
        let disp = self.selected_display_colors(&selected);
        let hex = disp
            .get(role.key())
            .cloned()
            .unwrap_or_else(|| format!("#{:06x}", Theme::light().color(role)));
        let cur = crate::foundation::theme::parse_hex_color(&hex).unwrap_or(0);
        self.theme_chan_edit = Some((role_idx, ch));
        self.theme_chan_buf = channel_of(cur, ch).to_string();
        self.theme_hex_edit = None;
        self.theme_hex_buf.clear();
        self.theme_name_editing = false;
        self.notice = None;
        cx.notify();
    }

    /// 提交 R/G/B 数字：0..=255 合法就写进草稿，不合法提示并保持原值。
    pub(super) fn commit_theme_chan(&mut self, cx: &mut Context<Self>) {
        let Some((idx, ch)) = self.theme_chan_edit.take() else {
            return;
        };
        let raw = std::mem::take(&mut self.theme_chan_buf);
        let Ok(val) = raw.trim().parse::<u16>() else {
            self.notice = Some(keys::OPT_ILLEGAL);
            cx.notify();
            return;
        };
        if val > 255 {
            self.notice = Some(keys::OPT_ILLEGAL);
            cx.notify();
            return;
        }
        let Some(role) = Role::ALL.get(idx).copied() else {
            return;
        };
        let selected = self.selected_theme_name();
        let disp = self.selected_display_colors(&selected);
        let cur_hex = disp
            .get(role.key())
            .cloned()
            .unwrap_or_else(|| format!("#{:06x}", Theme::light().color(role)));
        let cur = crate::foundation::theme::parse_hex_color(&cur_hex).unwrap_or(0);
        let next = set_channel(cur, ch, val as u8);
        self.notice = None;
        self.set_role_hex_draft(cx, role.key(), format!("#{:06x}", next));
    }

    /// 进入某个角色的 HEX 编辑态（草稿框先填当前显示值）。
    pub(super) fn begin_theme_hex_edit(&mut self, role_idx: usize, cx: &mut Context<Self>) {
        let Some(role) = Role::ALL.get(role_idx).copied() else {
            return;
        };
        let selected = self.selected_theme_name();
        let disp = self.selected_display_colors(&selected);
        self.theme_hex_edit = Some(role_idx);
        self.theme_hex_buf = disp.get(role.key()).cloned().unwrap_or_default();
        self.theme_chan_edit = None;
        self.theme_chan_buf.clear();
        self.theme_name_editing = false;
        self.notice = None;
        cx.notify();
    }

    /// 提交 HEX 草稿：合法就写进草稿，不合法提示并保持原值。
    pub(super) fn commit_theme_hex(&mut self, cx: &mut Context<Self>) {
        let Some(idx) = self.theme_hex_edit.take() else {
            return;
        };
        let raw = std::mem::take(&mut self.theme_hex_buf);
        if let Some(hex) = pc_core::option_spec::normalize_hex_color(&raw) {
            if let Some(role) = Role::ALL.get(idx).copied() {
                self.notice = None;
                self.set_role_hex_draft(cx, role.key(), hex);
                return;
            }
        }
        self.notice = Some(keys::OPT_ILLEGAL);
        cx.notify();
    }

    /// 点「当前主题」文本框进入改名编辑态。
    pub(super) fn begin_theme_name_edit(&mut self, cx: &mut Context<Self>) {
        self.theme_name_editing = true;
        self.theme_hex_edit = None;
        self.theme_hex_buf.clear();
        self.theme_chan_edit = None;
        self.theme_chan_buf.clear();
        self.notice = None;
        cx.notify();
    }

    /// Enter：结束改名输入（名字留给「保存主题色」用）。
    pub(super) fn commit_theme_name_edit(&mut self, cx: &mut Context<Self>) {
        self.theme_name_editing = false;
        cx.notify();
    }

    /// Esc：放弃改名输入，文本框回到当前选中主题名。
    pub(super) fn cancel_theme_name_edit(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected_theme_name();
        self.reset_theme_name_buffer(&selected);
        cx.notify();
    }

    /// 点「新增主题」：文本框填成 `<当前显示名>-1`（占用则 -2/-3…），等用户改名/直接保存。
    pub(super) fn begin_add_theme(&mut self, cx: &mut Context<Self>) {
        let working = self.config.effective().clone();
        let selected = self.selected_theme_name();
        let names = Self::theme_names(&working);
        // 列表里显示的就是主题名：建议名与重名判断都按这些名字来（浅色-1、暖阳-1…）。
        let suggested = next_copy_name(&selected, &names);
        self.theme_name_for = selected;
        self.theme_name_buf = suggested;
        self.theme_name_editing = true;
        self.theme_hex_edit = None;
        self.theme_hex_buf.clear();
        self.theme_chan_edit = None;
        self.theme_chan_buf.clear();
        self.notice = None;
        cx.notify();
    }

    /// 点击主题列表某一项：
    /// - 点别的主题 → 选中它（工作副本 `ui.theme`），文本框跟着显示它的名字；
    /// - 再点一次当前选中的主题 → **放弃未保存的改色草稿**，回到已保存颜色。
    pub(super) fn select_theme_from_list(&mut self, name: &str, cx: &mut Context<Self>) {
        let selected = self.selected_theme_name();
        if name == selected && self.config.effective().ui.theme == name {
            // 再点本主题 = 放弃未保存改动（搭档定：不设「恢复本主题默认」按钮）。
            let had_draft = self.theme_drafts.remove(&selected).is_some();
            self.theme_hex_edit = None;
            self.theme_hex_buf.clear();
            self.reset_theme_name_buffer(&selected);
            self.theme_roles_scroll
                .set_offset(point(px(0.0), px(0.0)));
            self.notice = if had_draft {
                Some(keys::THEME_DISCARDED)
            } else {
                None
            };
            cx.notify();
            return;
        }
        self.theme_hex_edit = None;
        self.theme_hex_buf.clear();
        match self.config.set("ui.theme", name) {
            Ok(()) => {
                self.reset_theme_name_buffer(name);
                self.theme_roles_scroll
                    .set_offset(point(px(0.0), px(0.0)));
                self.notice = None;
            }
            Err(_) => self.notice = Some(keys::OPT_ILLEGAL),
        }
        cx.notify();
    }

    /// 删除选中的主题：只允许自定义主题；删的若是当前主题自动回退 `light`。
    pub(super) fn delete_selected_theme(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected_theme_name();
        let language = self.config.effective().ui.language.clone();
        let mut deleted = false;
        self.config.edit_themes(|themes, ui_theme| {
            deleted = crate::app::theme_roles::delete_custom_into(
                themes, ui_theme, &language, &selected,
            );
        });
        if deleted {
            self.theme_drafts.remove(&selected);
            self.theme_hex_edit = None;
            self.theme_hex_buf.clear();
            let now = self.selected_theme_name();
            self.reset_theme_name_buffer(&now);
            self.theme_roles_scroll
                .set_offset(point(px(0.0), px(0.0)));
            self.notice = None;
        } else {
            self.notice = Some(keys::THEME_ONLY_CUSTOM_DELETABLE);
        }
        cx.notify();
    }

    /// 提交「保存主题色」：文本框名字 = 当前主题名 → 保存颜色；名字不同 → 新建自定义主题。
    ///
    /// 返回 `Err(提示键)` 时不改动配置。抽成不带提示/不 notify 的内部版，供「应用」自动保存共用。
    fn commit_selected_theme(&mut self) -> Result<(), &'static str> {
        self.theme_name_editing = false;
        let selected = self.selected_theme_name();
        let language = self.config.effective().ui.language.clone();
        let colors = self.selected_display_colors(&selected);
        if let Some(typed) = self.theme_name_changed(&selected) {
            // 与**其它内置主题**的名字重名会在列表里出现两个同名的，用户分不清，直接拒绝。
            let clashes_builtin = pc_core::option_spec::builtin_theme_names(&language)
                .iter()
                .any(|n| n != &selected && n == &typed);
            if clashes_builtin {
                return Err(keys::THEME_NAME_INVALID);
            }
            // 改了名字 = 以当前选中主题的显示色为底新建自定义主题，并切为当前主题。
            let res = self.config.edit_themes(|themes, ui_theme| {
                crate::app::theme_roles::create_custom_into(
                    themes, ui_theme, &language, &typed, &selected, &colors,
                )
            });
            if res.is_err() {
                return Err(keys::THEME_NAME_INVALID);
            }
            let new_name = self.config.effective().ui.theme.clone();
            self.theme_drafts.remove(&selected);
            self.theme_hex_edit = None;
            self.theme_hex_buf.clear();
            self.theme_chan_edit = None;
            self.theme_chan_buf.clear();
            self.theme_name_buf = new_name.clone();
            self.theme_name_for = new_name;
            self.theme_roles_scroll
                .set_offset(point(px(0.0), px(0.0)));
            return Ok(());
        }
        let res = self.config.edit_themes(|themes, _ui_theme| {
            crate::app::theme_roles::save_theme_colors_into(themes, &language, &selected, &colors)
        });
        match res {
            Ok(()) => {
                self.theme_drafts.remove(&selected);
                self.theme_hex_edit = None;
                self.theme_hex_buf.clear();
                self.theme_chan_edit = None;
                self.theme_chan_buf.clear();
                self.theme_name_buf = selected.clone();
                self.theme_name_for = selected;
                Ok(())
            }
            Err(_) => Err(keys::OPT_ILLEGAL),
        }
    }

    /// 「保存主题色」按钮。
    pub(super) fn save_selected_theme_colors(&mut self, cx: &mut Context<Self>) {
        match self.commit_selected_theme() {
            Ok(()) => self.notice = Some(keys::THEME_COLORS_SAVED),
            Err(k) => self.notice = Some(k),
        }
        cx.notify();
    }

    /// 「应用」且勾选「点击应用时未保存的主题自动保存」时调用：
    /// 先按「保存主题色」同一口径提交选中主题（含改名另存），再把其它主题的草稿提交。
    /// 返回 `Err(提示键)` = 改名不合法等，调用方应中止本次应用让用户先改。
    pub(super) fn commit_theme_before_apply(&mut self) -> Result<(), &'static str> {
        let selected = self.selected_theme_name();
        let dirty = self.selected_display_colors(&selected) != self.selected_saved_colors(&selected);
        let renamed = self.theme_name_changed(&selected).is_some();
        if dirty || renamed {
            self.commit_selected_theme()?;
        }
        self.commit_all_theme_drafts();
        Ok(())
    }

    /// 把**所有**未保存草稿写进工作副本（其它主题的草稿；选中主题由 `commit_theme_before_apply` 先处理）。
    pub(super) fn commit_all_theme_drafts(&mut self) -> bool {
        let drafts = std::mem::take(&mut self.theme_drafts);
        let mut any = false;
        let mut failed: Vec<(String, BTreeMap<String, String>)> = Vec::new();
        for (name, draft) in drafts {
            let snapshot = self.config.effective().clone();
            let language = snapshot.ui.language.clone();
            let mut colors = crate::app::theme_roles::theme_color_map(&snapshot, &name);
            for (k, v) in &draft {
                colors.insert(k.clone(), v.clone());
            }
            let mut ok = false;
            self.config.edit_themes(|themes, _ui_theme| {
                ok = crate::app::theme_roles::save_theme_colors_into(
                    themes, &language, &name, &colors,
                )
                .is_ok();
            });
            if ok {
                any = true;
            } else {
                failed.push((name, draft));
            }
        }
        for (name, draft) in failed {
            self.theme_drafts.insert(name, draft);
        }
        any
    }

    /// 只清输入态（HEX / R,G,B 数字 / 改名编辑），不动文本框内容与未保存草稿。
    pub(super) fn end_theme_inputs(&mut self) {
        self.theme_name_editing = false;
        self.theme_hex_edit = None;
        self.theme_hex_buf.clear();
        self.theme_chan_edit = None;
        self.theme_chan_buf.clear();
    }

    /// 离开颜色主题页/打开其它页时清掉瞬时编辑态，并让文本框下次回到选中主题名。
    /// 未保存的颜色草稿保留（换页回来还在）。
    pub(super) fn clear_theme_transient(&mut self) {
        self.end_theme_inputs();
        self.theme_name_for.clear();
        self.theme_name_buf.clear();
    }

    /// 首行左侧的「当前主题」控件（颜色主题页专用；与「新增主题」按钮同一行）。
    ///
    /// 文本框固定宽度（约 12 个小字号宽），内容就是主题名本身（内置主题 = 当前语言的
    /// 「浅色 / 暖阳 / 科技蓝…」，自定义主题 = 用户起的名字），不露英文代号。
    pub(super) fn theme_current_control(
        &mut self,
        cx: &mut Context<Self>,
        theme: Theme,
        small: f32,
    ) -> AnyElement {
        let editing_name = self.theme_name_editing;
        let start_name_edit = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<OptionsWindow>| {
                this.begin_theme_name_edit(cx);
            },
        );
        let name_text = if editing_name {
            format!("{}|", self.theme_name_buf)
        } else {
            self.theme_name_buf.clone()
        };
        let mut name_box = div()
            .flex_none()
            .w(px(small * 12.0))
            .min_w(px(0.0))
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .overflow_hidden()
            .border_color(rgb(theme.color(if editing_name {
                Role::FocusRing
            } else {
                Role::Border
            })))
            .bg(rgb(theme.color(Role::Surface)))
            .text_size(px(small))
            .text_color(rgb(theme.color(Role::TextPrimary)))
            // 固定宽度：很长的自定义名不换行、不撑高，超出的裁掉。
            .child(div().whitespace_nowrap().overflow_hidden().child(name_text));
        if !editing_name {
            name_box = name_box.on_mouse_down(MouseButton::Left, start_name_edit);
        }
        div()
            .flex()
            .flex_row()
            .items_center()
            .flex_none()
            .gap(px(small * 0.5))
            .child(
                div()
                    .flex_none()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(self.i18n.t(keys::THEME_CURRENT_LABEL).to_string()),
            )
            .child(name_box)
            .into_any()
    }

    /// 右栏顶部右侧的「保存主题色」控件（颜色主题页专用）。
    ///
    /// 有未保存改色草稿时在按钮左侧显示「有未保存改动」提示。
    pub(super) fn theme_save_control(
        &mut self,
        cx: &mut Context<Self>,
        theme: Theme,
        small: f32,
    ) -> AnyElement {
        let selected = self.selected_theme_name();
        let dirty =
            self.selected_saved_colors(&selected) != self.selected_display_colors(&selected);
        let save_click = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<OptionsWindow>| {
                this.save_selected_theme_colors(cx);
            },
        );
        let mut row = div()
            .flex()
            .flex_row()
            .items_center()
            .flex_none()
            .gap(px(small * 0.6));
        if dirty {
            row = row.child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::Warn)))
                    .child(self.i18n.t(keys::THEME_UNSAVED).to_string()),
            );
        }
        row.child(
            crate::foundation::button::button_base(theme, true)
                .text_size(px(small))
                .child(self.i18n.t(keys::THEME_SAVE_COLORS).to_string())
                .on_mouse_down(MouseButton::Left, save_click),
        )
        .into_any()
    }

    /// 本页界面：左栏（新增/删除按钮、主题列表滚动区、主题备注）+ 右栏（当前主题文本框、
    /// 角色表备注、角色表滚动区、自动保存开关）。
    ///
    /// 整页占满可用高度（外层不再整页滚动）；列表与角色表各自在划定区域内滚动。
    pub(super) fn theme_page(
        &mut self,
        cx: &mut Context<Self>,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let gap = metrics.gap.value();
        let working = self.config.effective().clone();
        let selected = self.selected_theme_name();
        // 选中主题变了（外部切换/首次渲染）或文本框空着：文本框跟到当前主题的显示名。
        if !self.theme_name_editing
            && (self.theme_name_for != selected || self.theme_name_buf.trim().is_empty())
        {
            self.theme_name_for = selected.clone();
            self.theme_name_buf = selected.clone();
        }
        let names = Self::theme_names(&working);
        let display = self.selected_display_colors(&selected);
        let editing_hex = self.theme_hex_edit;
        let editing_chan = self.theme_chan_edit;

        // ================= 左栏 =================
        let mut left = div()
            .flex_none()
            .w(px(small * 10.5))
            .h_full()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .gap(px(gap / 2.0));

        // 新增 / 删除按钮
        let add_click = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<OptionsWindow>| {
                this.begin_add_theme(cx);
            },
        );
        let del_click = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<OptionsWindow>| {
                this.delete_selected_theme(cx);
            },
        );
        left = left.child(
            div()
                .flex()
                .flex_row()
                .gap(px(gap / 2.0))
                .w_full()
                .flex_none()
                .child(
                    div().flex_1().min_w(px(0.0)).child(
                        crate::foundation::button::button_base(theme, true)
                            .text_size(px(small))
                            .child(self.i18n.t(keys::THEME_ADD).to_string())
                            .on_mouse_down(MouseButton::Left, add_click),
                    ),
                )
                .child(
                    div().flex_1().min_w(px(0.0)).child(
                        crate::foundation::button::button_base(theme, true)
                            .text_size(px(small))
                            .child(self.i18n.t(keys::THEME_DELETE).to_string())
                            .on_mouse_down(MouseButton::Left, del_click),
                    ),
                ),
        );

        // 主题列表（自己单独竖向滚动，滚动条只出现在列表区域内）
        let hover_bg = theme.color(Role::Hover);
        let selection_bg = theme.color(Role::Selection);
        let mut list = div().w_full().flex().flex_col().gap(px(1.0));
        for name in &names {
            let is_sel = name == &selected;
            let label = name.clone();
            let click_name = name.clone();
            let pick = cx.listener(
                move |this: &mut OptionsWindow,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<OptionsWindow>| {
                    this.select_theme_from_list(&click_name, cx);
                },
            );
            let mut row = div()
                .flex()
                .flex_row()
                .items_center()
                .w_full()
                .px_2()
                .py_1()
                .rounded_md()
                .text_size(px(small))
                .text_color(rgb(theme.color(if is_sel {
                    Role::TextPrimary
                } else {
                    Role::TextSecondary
                })))
                .child(label)
                .on_mouse_down(MouseButton::Left, pick);
            if is_sel {
                row = row.bg(rgb(selection_bg));
            } else {
                row = row.hover(move |d| d.bg(rgb(hover_bg)));
            }
            list = list.child(row);
        }
        let list_content_h = self
            .theme_list_scroll
            .bounds_for_item(0)
            .map(|b| f32::from(b.size.height))
            .unwrap_or(0.0);
        let list_max_now: f32 = self.theme_list_scroll.max_offset().height.into();
        if (self.theme_list_max_off.get() - list_max_now).abs() > 0.5 {
            self.theme_list_max_off.set(list_max_now);
            let id = cx.entity().entity_id();
            cx.defer(move |app| app.notify(id));
        }
        let list_bar = crate::scroll::v_scroll_bar(
            &self.theme_list_scroll,
            list_content_h,
            theme,
            small,
            &self.theme_list_drag,
            cx.entity().entity_id(),
        );
        left = left.child(
            div()
                .flex_1()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .w_full()
                .flex()
                .flex_row()
                .gap(px(small * 0.2))
                .child(
                    div()
                        .id("theme-list-scroll")
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(0.0))
                        .overflow_y_scroll()
                        .track_scroll(&self.theme_list_scroll)
                        .child(list),
                )
                .children(list_bar),
        );

        // 左下角：主题备注（固定，不随列表滚动）
        left = left.child(
            div()
                .w_full()
                .flex_none()
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextSecondary)))
                .child(self.i18n.t(keys::THEME_LIST_NOTE).to_string()),
        );

        // ================= 右栏 =================
        let mut right = div()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .gap(px(gap / 2.0));

        // 首行：左「当前主题」标签 + 短文本框，右「保存主题色」（与左栏新增/删除同一行）。
        right = right.child(
            div()
                .w_full()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(gap / 2.0))
                .child(self.theme_current_control(cx, theme, small))
                .child(div().flex_1())
                .child(self.theme_save_control(cx, theme, small)),
        );

        // 角色表（自己单独竖向滚动，滚动条只出现在角色表区域内）
        let mono = theme.font_size(FontRole::Mono);
        let mut table = div().w_full().flex().flex_col().gap(px(gap / 3.0));
        for (group_key, roles) in ROLE_GROUPS {
            table = table.child(
                div()
                    .mt(px(gap / 2.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(self.i18n.t(group_key).to_string()),
            );
            for role in roles.iter() {
                let idx = *role as usize;
                let role_key = role.key();
                let hex = display
                    .get(role_key)
                    .cloned()
                    .unwrap_or_else(|| format!("#{:06x}", theme.color(*role)));
                let color_u32 =
                    crate::foundation::theme::parse_hex_color(&hex).unwrap_or(theme.color(*role));
                let is_hex_edit = editing_hex == Some(idx);
                let role_label = self.i18n.t(&format!("role.{role_key}")).to_string();

                let start_hex = cx.listener(
                    move |this: &mut OptionsWindow,
                          _ev: &MouseDownEvent,
                          _w: &mut Window,
                          cx: &mut Context<OptionsWindow>| {
                        this.begin_theme_hex_edit(idx, cx);
                    },
                );
                let mut hex_box = div()
                    .flex_none()
                    .px_1()
                    .py(px(small * 0.1))
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme.color(if is_hex_edit {
                        Role::FocusRing
                    } else {
                        Role::Border
                    })))
                    .bg(rgb(theme.color(Role::Surface)))
                    .text_size(px(mono))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(if is_hex_edit {
                        format!("{}|", self.theme_hex_buf)
                    } else {
                        hex.clone()
                    });
                if !is_hex_edit {
                    hex_box = hex_box.on_mouse_down(MouseButton::Left, start_hex);
                }

                let swatch = div()
                    .flex_none()
                    .w(px(small * 1.3))
                    .h(px(small * 1.3))
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme.color(Role::Border)))
                    .bg(rgb(color_u32));

                // 一个角色占一行：角色名 + 色块 + HEX + R/G/B 三个数字框（0..=255），
                // 不再拆成两行（搭档按截图要求合并）。
                let role_name = div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(role_label);

                let mut channels = div()
                    .flex()
                    .flex_none()
                    .flex_row()
                    .items_center()
                    .gap(px(small * 0.35));
                let cur_u32 = crate::foundation::theme::parse_hex_color(&hex).unwrap_or(color_u32);
                let chan_w = small * 2.9;
                for ch in 0..3usize {
                    let val = channel_of(cur_u32, ch);
                    let ch_label = match ch {
                        0 => "R",
                        1 => "G",
                        _ => "B",
                    };
                    let is_chan_edit = editing_chan == Some((idx, ch));
                    let start_chan = cx.listener(
                        move |this: &mut OptionsWindow,
                              _ev: &MouseDownEvent,
                              _w: &mut Window,
                              cx: &mut Context<OptionsWindow>| {
                            this.begin_theme_chan_edit(idx, ch, cx);
                            cx.stop_propagation();
                        },
                    );
                    let mut chan_box = div()
                        .flex_none()
                        .w(px(chan_w))
                        .px_1()
                        .py(px(small * 0.1))
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme.color(if is_chan_edit {
                            Role::FocusRing
                        } else {
                            Role::Border
                        })))
                        .bg(rgb(theme.color(Role::Surface)))
                        .text_size(px(mono))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(if is_chan_edit {
                            format!("{}|", self.theme_chan_buf)
                        } else {
                            val.to_string()
                        });
                    if !is_chan_edit {
                        chan_box = chan_box.on_mouse_down(MouseButton::Left, start_chan);
                    }
                    channels = channels.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(small * 0.2))
                            .child(
                                div()
                                    .text_size(px(small))
                                    .text_color(rgb(theme.color(Role::TextSecondary)))
                                    .child(ch_label),
                            )
                            .child(chan_box),
                    );
                }

                table = table.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(small * 0.35))
                        .w_full()
                        // 一行一个角色：横向细线把「角色名 ←→ 色块 / HEX / RGB」绑成一行，
                        // 避免密集的表里把右边的值看成下一行的（搭档 2026-12-20 要求）。
                        .pb(px(small * 0.12))
                        .border_b_1()
                        .border_color(rgb(theme.color(Role::Divider)))
                        .child(role_name)
                        .child(swatch)
                        .child(hex_box)
                        .child(channels),
                );
            }
        }
        let roles_content_h = self
            .theme_roles_scroll
            .bounds_for_item(0)
            .map(|b| f32::from(b.size.height))
            .unwrap_or(0.0);
        let roles_max_now: f32 = self.theme_roles_scroll.max_offset().height.into();
        if (self.theme_roles_max_off.get() - roles_max_now).abs() > 0.5 {
            self.theme_roles_max_off.set(roles_max_now);
            let id = cx.entity().entity_id();
            cx.defer(move |app| app.notify(id));
        }
        let roles_bar = crate::scroll::v_scroll_bar(
            &self.theme_roles_scroll,
            roles_content_h,
            theme,
            small,
            &self.theme_roles_drag,
            cx.entity().entity_id(),
        );
        right = right.child(
            div()
                .flex_1()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .w_full()
                .flex()
                .flex_row()
                .gap(px(small * 0.2))
                .child(
                    div()
                        .id("theme-roles-scroll")
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(0.0))
                        .overflow_y_scroll()
                        .track_scroll(&self.theme_roles_scroll)
                        .child(table),
                )
                .children(roles_bar),
        );

        // 右栏底部：点「应用」时未保存的主题自动保存
        let autosave_label = self.i18n.t(keys::OPT_UI_THEME_AUTOSAVE).to_string();
        right = right.child(
            div().w_full().flex_none().child(self.checkbox_row(
                cx,
                "ui.theme_autosave_on_apply",
                autosave_label,
                theme,
                metrics,
                small,
            )),
        );

        div()
            .w_full()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_row()
            .gap(px(gap * 1.5))
            .min_w(px(0.0))
            .child(left)
            .child(right)
            .into_any()
    }
}

#[cfg(test)]
mod tests {
    // ⚠ 不写 `use super::*`：父模块有 `use gpui::*`，会把 gpui 的 `test` 宏拉进来
    // 报递归展开超限（本项目踩过）。只取要用的。
    use super::{
        chan_key, channel_of, hex_key, next_copy_name, set_channel, theme_name_key, ROLE_GROUPS,
    };
    use crate::app::options_window::EditAction;
    use pc_core::Role;

    #[test]
    fn hex_key_accepts_hex_and_caps_length() {
        let mut buf = String::new();
        for (key, ch) in [("a", Some("a")), ("5", Some("5")), ("f", Some("f")), ("#", Some("#"))] {
            let _ = hex_key(&mut buf, key, ch);
        }
        assert_eq!(buf, "a5f#");
        // 非十六进制字符打不进去
        assert_eq!(hex_key(&mut buf, "g", Some("g")), EditAction::Ignored);
        // 最长 7 字符（#rrggbb）
        buf = "#123456".to_string();
        assert_eq!(hex_key(&mut buf, "a", Some("a")), EditAction::Ignored);
        assert_eq!(hex_key(&mut buf, "backspace", None), EditAction::Changed);
        assert_eq!(buf, "#12345");
        assert_eq!(hex_key(&mut buf, "enter", None), EditAction::Commit);
        assert_eq!(hex_key(&mut buf, "escape", None), EditAction::Cancel);
    }

    #[test]
    fn theme_name_key_accepts_display_names_including_cjk() {
        let mut buf = String::new();
        for (k, c) in [
            ("m", Some("m")),
            ("y", Some("y")),
            ("-", Some("-")),
            ("1", Some("1")),
            ("_", Some("_")),
        ] {
            let _ = theme_name_key(&mut buf, k, c);
        }
        assert_eq!(buf, "my-1_");
        // 显示名是「浅色 / 暖阳」这类本地化名字：中文、中文后缀都能打进去
        buf.clear();
        for ch in ["浅", "色", "-", "1"] {
            assert_eq!(theme_name_key(&mut buf, ch, Some(ch)), EditAction::Changed);
        }
        assert_eq!(buf, "浅色-1");
        // 空格/标点仍拒绝
        // 空格现在允许（英文内置名就带空格，自定义名也可带空格）；引号仍拒绝
        assert_eq!(theme_name_key(&mut buf, " ", Some(" ")), EditAction::Changed);
        assert_eq!(buf.ends_with(' '), true);
        assert_eq!(theme_name_key(&mut buf, "\"", Some("\"")), EditAction::Ignored);
        // 上限 32 字符（按字符算，中文一个字算一个）
        buf = "字".repeat(32);
        assert_eq!(theme_name_key(&mut buf, "b", Some("b")), EditAction::Ignored);
        assert_eq!(theme_name_key(&mut buf, "backspace", None), EditAction::Changed);
        assert_eq!(theme_name_key(&mut buf, "enter", None), EditAction::Commit);
        assert_eq!(theme_name_key(&mut buf, "escape", None), EditAction::Cancel);
    }

    #[test]
    fn chan_key_accepts_digits_only_up_to_three() {
        let mut buf = String::new();
        for d in ["2", "5", "5"] {
            assert_eq!(chan_key(&mut buf, d, Some(d)), EditAction::Changed);
        }
        assert_eq!(buf, "255");
        // 满 3 位 / 非数字都打不进去
        assert_eq!(chan_key(&mut buf, "9", Some("9")), EditAction::Ignored);
        assert_eq!(chan_key(&mut buf, "a", Some("a")), EditAction::Ignored);
        assert_eq!(chan_key(&mut buf, "-", Some("-")), EditAction::Ignored);
        assert_eq!(chan_key(&mut buf, "backspace", None), EditAction::Changed);
        assert_eq!(buf, "25");
        assert_eq!(chan_key(&mut buf, "enter", None), EditAction::Commit);
        assert_eq!(chan_key(&mut buf, "escape", None), EditAction::Cancel);
    }

    #[test]
    fn next_copy_name_appends_first_free_suffix() {
        let existing: Vec<String> = ["light", "light-1", "light-2", "mine"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(next_copy_name("light", &existing), "light-3");
        assert_eq!(next_copy_name("mine", &existing), "mine-1");
        // 基底到 32 上限：截短基底再拼后缀，结果仍合法
        let long = "a".repeat(32);
        let got = next_copy_name(&long, &existing);
        assert!(pc_core::option_spec::valid_theme_name(&got), "{got}");
        assert!(got.ends_with("-1"));
        assert_eq!(got.chars().count(), 32);
        // 中文显示名做基底同样可用（新增主题的默认名现在是「浅色-1」这类）
        let cn: Vec<String> = ["浅色".to_string()].into_iter().collect();
        assert_eq!(next_copy_name("浅色", &cn), "浅色-1");
    }

    #[test]
    fn channel_read_write_preserves_other_channels() {
        let c = 0x112233;
        assert_eq!(channel_of(c, 0), 0x11);
        assert_eq!(channel_of(c, 1), 0x22);
        assert_eq!(channel_of(c, 2), 0x33);
        assert_eq!(set_channel(c, 0, 0xaa), 0xaa2233);
        assert_eq!(set_channel(c, 1, 0xbb), 0x11bb33);
        assert_eq!(set_channel(c, 2, 0xcc), 0x1122cc);
        assert_eq!(set_channel(c, 0, 0), 0x002233);
    }

    #[test]
    fn role_groups_cover_every_role_exactly_once() {
        let mut seen = Vec::new();
        for (_, roles) in ROLE_GROUPS {
            for r in roles.iter() {
                seen.push(*r);
            }
        }
        for r in Role::ALL {
            assert_eq!(
                seen.iter().filter(|x| **x == r).count(),
                1,
                "角色 {} 在角色表分组里应当恰好出现一次",
                r.key()
            );
        }
        assert_eq!(seen.len(), Role::COUNT);
    }

    #[test]
    fn theme_list_shows_light_first_and_dark_last() {
        // 显示顺序：浅色打头 → 暖阳…黑曜石 → 深色垫底；中间仍是索引 2..=17 原顺序。
        // 顺序只是显示：内置身份仍是固定索引，查询照旧。
        let mut s = pc_core::Settings::default();
        s.ui.language = "zh-CN".to_string();
        let builtin = pc_core::option_spec::builtin_theme_names("zh-CN");
        let names = super::OptionsWindow::theme_names(&s);
        assert_eq!(names.len(), builtin.len());
        assert_eq!(names[0], builtin[0], "浅色打头");
        assert_eq!(names[names.len() - 1], builtin[1], "深色垫底");
        assert_eq!(&names[1..names.len() - 1], &builtin[2..], "中间保持 2..=17 原顺序");
        assert_eq!(
            pc_core::option_spec::builtin_theme_index_of(&names[names.len() - 1], "zh-CN"),
            Some(1),
            "垫底的仍是内置索引 1"
        );
    }
}
