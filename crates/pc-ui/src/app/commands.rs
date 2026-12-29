//! 命令表。
//!
//! 从 `pc_core::command` 的元数据生成一份"本机可执行清单"，菜单、快捷键都读它。
//!
//! **不许在菜单构建里直接绑闭包**——旧栈就是这么写的：
//! `AddItem('复制', Shortcut::new(...), || ...)` 写了 61 处，
//! 于是"键位可改"变成重构整个菜单构建，而不是加一页界面。
//!
//! 这里的做法：元数据（有哪些命令、叫什么、默认键位）在 core，
//! 键位覆盖在 config，执行闭包在视图——四样分开，各自能单独改。

use std::collections::BTreeMap;

use gpui::{actions, Action, App, Global, KeyBinding, Keystroke};

use pc_core::command::{
    ActiveScope, CommandId, CommandState, MenuPage, Scope, SessionId, Station,
};

// gpui 的 action 是无字段结构体，所以一条命令一个类型。
// 这是唯一需要为"新增命令"改的样板代码，其余都在 `CommandId` 的 match 里。
actions!(
    plaincompare,
    [
        // 只有 **Ready** 的命令需要 action。`Planned` 的点了走提示、不进分发，
        // 所以这里没有它们——多定义一批空 action 只会让"到底实现了没"更难看清。
        ToggleTheme,
        ToggleLanguage,
        ShowPrompt,
        BackHome,
        OpenOptions,
        QuitApp,
        About,
        ToggleSessionTree,
        ToggleLogPanel,
        ToggleToolbar,
        NewFolderCompare,
        NewTextCompare,
        CloseSession,
        CloseAllSessions,
        SaveSession,
        SaveAsSession,
        EditSession,
        // 过滤器三连与交换：`Ready` 但没有默认键位（交换有 `ctrl-shift-x`）。
        // 给它们 action 是为了 **`--diag-dispatch` 能调**——判据要能绕过鼠标
        // 触发工具栏那条路，否则"点工具栏「差别」"只能靠截图。
        SwapSides,
        FilterAll,
        FilterDifferences,
        FilterSame
    ]
);

/// **带参数的 action**：把"哪条命令"当参数带进来。
///
/// 为什么不给 78 条命令各造一个类型：那等于把命令表抄成第二份清单，
/// 加一条命令要改两处。有了它，绑定只从命令表长出来，分发只有 `dispatch` 一处。
/// 它同时也是将来"快捷键管理模块"的出口：路由器交出去的就是"某条命令被按下"。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RunAction(pub CommandId);

impl Action for RunAction {
    fn name(&self) -> &'static str {
        "RunAction"
    }
    fn name_for_type() -> &'static str {
        "RunAction"
    }
    fn boxed_clone(&self) -> Box<dyn Action> {
        Box::new(self.clone())
    }
    fn partial_eq(&self, other: &dyn Action) -> bool {
        (other as &dyn std::any::Any)
            .downcast_ref::<RunAction>()
            .is_some_and(|o| o == self)
    }
    fn build(value: serde_json::Value) -> anyhow::Result<Box<dyn Action>> {
        let key = value
            .get("cmd")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("RunAction is missing the cmd field"))?;
        let id = CommandId::ALL
            .iter()
            .copied()
            .find(|c| c.key() == key)
            .ok_or_else(|| anyhow::anyhow!("unknown command: {key}"))?;
        Ok(Box::new(RunAction(id)))
    }
}

/// 活动页登记的全局容器。
///
/// gpui 的 `Global` 要求类型定义在认识 gpui 的层（core 不认识），所以在这里包一层。
/// **页面 claim 都走这里，谁都不用自己持有登记表**；命令模块也不去猜"现在谁活着"。
///
/// ⚠ `install` 必须在任何 `global` / `global_mut` 之前调用一次，
/// 否则 gpui 会 panic（global 未注册）。
pub struct ScopeRegistry(pub ActiveScope);

impl Global for ScopeRegistry {}

impl ScopeRegistry {
    /// 在 App 启动时装一次。之后任何地方都能 claim / release / 查询。
    pub fn install(cx: &mut App) {
        cx.set_global(ScopeRegistry(ActiveScope::new()));
    }

    /// 页面挂载时调这个——"我是会话 S，我活了，我这一类页面的命令可以用了"。
    ///
    /// 必须带会话：不带的话，两个窗口都开在文件夹页时，
    /// 一边按快捷键两边一起执行。
    pub fn claim(cx: &mut App, session: SessionId, scope: Scope) {
        cx.global_mut::<ScopeRegistry>().0.claim(session, scope);
    }

    /// 页面卸载时调。**只撤销自己那一层、只动自己会话**。
    pub fn release(cx: &mut App, session: SessionId, scope: Scope) {
        cx.global_mut::<ScopeRegistry>().0.release(session, scope);
    }

    /// 会话整个关闭时一次清干净，避免留下点不动的菜单项。
    pub fn forget_session(cx: &mut App, session: SessionId) {
        cx.global_mut::<ScopeRegistry>().0.forget_session(session);
    }

    pub fn current(cx: &App, session: SessionId) -> Option<Scope> {
        cx.global::<ScopeRegistry>().0.current(session)
    }

    pub fn session_count(cx: &App) -> usize {
        cx.global::<ScopeRegistry>().0.session_count()
    }

    /// 这条命令在这个会话里此刻是否该出现在菜单里、是否该响应快捷键。
    pub fn allows(cx: &App, session: SessionId, id: CommandId) -> bool {
        cx.global::<ScopeRegistry>().0.allows(session, id)
    }
}

/// 本产品实例化的快捷键登记 / 第一站管理器 / 页级水槽类型
/// （通用机制在 `foundation/shortcuts.rs`，这里只绑 `CommandId` / `MenuPage` / `CommandRow`）。
pub(crate) type ShortcutBinding = crate::foundation::shortcuts::ShortcutBinding<CommandId>;
pub(crate) type ShortcutManager =
    crate::foundation::shortcuts::AppShortcutManager<CommandId, MenuPage, CommandRow>;
pub(crate) type PageReceiver =
    dyn crate::foundation::shortcuts::PageShortcutReceiver<CommandId, CommandRow>;

/// 从命令表抽出**第一站（软件级应用命令）**的快捷键登记。
pub(crate) fn app_bindings(rows: &[CommandRow]) -> Vec<ShortcutBinding> {
    let mut out = Vec::new();
    for r in rows {
        if r.id.station() != pc_core::command::Station::App {
            continue;
        }
        if !r.binding.is_empty() {
            out.push(crate::foundation::shortcuts::ShortcutBinding {
                binding: r.binding.clone(),
                id: r.id,
            });
        }
        for hidden in r.id.hidden_bindings() {
            out.push(crate::foundation::shortcuts::ShortcutBinding {
                binding: (*hidden).to_string(),
                id: r.id,
            });
        }
    }
    out
}

/// 从命令表抽出**某一页的第二站（会话页级）**快捷键登记：
/// 只收 `Station::SessionPage` 且 `active_on(page)` 的命令（主键位 + 隐藏附加键位）。
/// 各页的页级管理器在自己的模块里调用它装载；页面登记完就是静态表。
pub(crate) fn page_bindings(
    rows: &[CommandRow],
    page: pc_core::command::MenuPage,
) -> Vec<ShortcutBinding> {
    let mut out = Vec::new();
    for r in rows {
        if r.id.station() != pc_core::command::Station::SessionPage || !r.id.active_on(page) {
            continue;
        }
        if !r.binding.is_empty() {
            out.push(crate::foundation::shortcuts::ShortcutBinding {
                binding: r.binding.clone(),
                id: r.id,
            });
        }
        for hidden in r.id.hidden_bindings() {
            out.push(crate::foundation::shortcuts::ShortcutBinding {
                binding: (*hidden).to_string(),
                id: r.id,
            });
        }
    }
    out
}

/// 一条命令在本机上的实际形态。
#[derive(Debug, Clone)]
pub struct CommandRow {
    pub id: CommandId,
    /// 生效的键位：配置覆盖优先，否则内置默认。
    pub binding: String,
}

/// 命令表。
pub struct CommandTable {
    rows: Vec<CommandRow>,
}

impl CommandTable {
    /// 由配置的 `[keymap]` 生成。
    ///
    /// 键位在 core 里已经校验并归一化过，这里拿到的都是干净字符串。
    /// 即便如此仍用 `Keystroke::parse` 复核一遍——`KeyBinding::new` 解析失败会 panic，
    /// 而"配置写错导致打不开"是绝不该发生的事。
    pub fn build(keymap: &BTreeMap<String, String>) -> Self {
        let rows = CommandId::ALL
            .iter()
            .map(|id| {
                let binding = keymap
                    .get(id.key())
                    .cloned()
                    .unwrap_or_else(|| id.default_binding().to_string());
                CommandRow { id: *id, binding }
            })
            .collect();
        Self { rows }
    }

    pub fn rows(&self) -> &[CommandRow] {
        &self.rows
    }

    /// 当前命令表里某条命令的**生效绑定**（改键优先、否则内置默认；空串 = 未绑定）。
    /// 每次现查、不缓存：右键提示等要在改键后不重启立即跟随。
    pub fn binding_of(&self, id: CommandId) -> &str {
        self.rows
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.binding.as_str())
            .unwrap_or("")
    }

    /// 按菜单分组，组的顺序与取舍由 `MenuPage` 决定（菜单按页各构一份）。
    ///
    /// **菜单由此生成，不手写**：加一条命令、给它一个 `menu()` 归属，
    /// 这里自动多一项，渲染代码一行不改；换页只换 `MenuPage`。
    ///
    /// 返回 `(组键, 该组的命令行)`——**空组也返回**：菜单栏要按骨架立住
    /// （比较页的「操作 / 编辑 / 搜索」现在一条命令都没有），由渲染层
    /// 给空组画一句"还没接上"，而不是让整组消失（那样用户以为菜单就这么多）。
    pub fn menu_groups(&self, page: MenuPage) -> Vec<(&'static str, Vec<&CommandRow>)> {
        page.groups()
            .iter()
            .map(|group| {
                let items: Vec<&CommandRow> = self
                    .rows
                    .iter()
                    .filter(|r| r.id.menu() == Some(*group) && r.id.shown_on(page))
                    .collect();
                (*group, items)
            })
            .collect()
    }

    /// 键位冲突自检：同一 `(键位, 作用域)` 上挂了不止一条命令。
    ///
    /// 2026-11-17 的教训：把二站全部改成带参 action 后**启动正常、所有键一起失效**，
    /// 而 gpui 遇到重复绑定**不报错、整批丢弃**——症状完全不像"冲突"。
    /// 所以先在这里查出来，再谈注册。
    ///
    /// 只查会真正注册的那些：`binding` 非空（或没键位）、且命令在某个页面上出现过。
    /// 键位冲突自检：同一键位上挂着不止一条**会在同一页面都生效**（或含应用级先手）
    /// 的命令。跨页面不重叠的同键合法（文件夹页 `Ctrl+C` 与文本页 `Ctrl+C` 各自生效）。
    pub fn binding_conflicts(&self) -> Vec<(String, String, Vec<&'static str>)> {
        use std::collections::BTreeMap;
        let mut groups: BTreeMap<&str, Vec<&CommandRow>> = BTreeMap::new();
        for row in &self.rows {
            if row.binding.is_empty() {
                continue;
            }
            if Keystroke::parse(&row.binding).is_err() {
                continue;
            }
            groups.entry(row.binding.as_str()).or_default().push(row);
        }
        let mut out = Vec::new();
        for (binding, rows) in groups {
            if rows.len() < 2 {
                continue;
            }
            let bad: Vec<&CommandRow> = rows
                .iter()
                .copied()
                .filter(|r| {
                    rows.iter()
                        .any(|o| !std::ptr::eq(*r, *o) && r.id.shares_page_with(o.id))
                })
                .collect();
            if bad.len() < 2 {
                continue;
            }
            out.push((
                binding.to_string(),
                bad[0].id.scope().to_string(),
                bad.iter().map(|r| r.id.key()).collect(),
            ));
        }
        out
    }

    /// 当前活动会话页**应当注册**的那些命令（一站 + 二站）。
    ///
    /// 这是"按活动会话重建 keymap"的数据来源：只注册这一份，
    /// **同类型的另一个会话根本不在表里**，按键自然到不了它
    /// （两个文本会话串键的根因就是"一张表全量注册、只管页面类型"）。
    ///
    /// 浮层不在其中：它不是站，是优先于整条管线的一层。
    pub fn active_rows(&self, page: MenuPage) -> Vec<&CommandRow> {
        self.rows
            .iter()
            .filter(|r| {
                r.id.state() == CommandState::Ready
                    && (r.id.station() == Station::App || r.id.shown_on(page))
            })
            .collect()
    }

    /// **按当前活动页对表**：这个按键（`Keystroke::unparse` 格式，含不上提示的附加键位）
    /// 命中哪条命令。
    ///
    /// 只认 `Ready` 且 `active_on(page)` 的命令——页面专属命令不会在别的页面命中。
    /// 所有键路（gpui action 反馈、`compare_key`、`find_step_key`、`text_diff_key`）
    /// 共用这一处，避免各写一份过滤、漏掉页面判定就会跨页抢键。
    pub fn hit_for(&self, binding: &str, page: pc_core::command::MenuPage) -> Option<CommandId> {
        self.rows
            .iter()
            .find(|r| {
                if r.id.state() != CommandState::Ready || !r.id.active_on(page) {
                    return false;
                }
                (!r.binding.is_empty() && r.binding.as_str() == binding)
                    || r.id.hidden_bindings().contains(&binding)
            })
            .map(|r| r.id)
    }

    /// 生成给 gpui 的键位绑定（**全量**，用于选项窗预览等场景）。
    pub fn key_bindings(&self) -> Vec<KeyBinding> {
        self.build_bindings(|_| true)
    }

    /// 只给**当前活动会话页**注册的那一份（一站 + 二站）。
    ///
    /// 主窗口用它：同类型的另一个会话根本不在表里，按键自然到不了它。
    pub fn key_bindings_for(&self, page: MenuPage) -> Vec<KeyBinding> {
        // **不按 `Ready` 过滤**：文本页那批 Planned 命令（Ctrl+S / Ctrl+Z / Ctrl+G…）
        // 的键位是既定口径，故意保留（见 `CommandId::state` 那边"为什么不挂 Planned"）。
        // 加了 Ready 过滤会把它们静默注销——按下没反应，比"按了弹说明"更糟。
        self.build_bindings(|r| {
            r.id.station() == Station::App || r.id.shown_on(page)
        })
    }

    fn build_bindings(&self, keep: impl Fn(&CommandRow) -> bool) -> Vec<KeyBinding> {
        let mut out = Vec::new();
        for row in &self.rows {
            if !keep(row) {
                continue;
            }
            if Keystroke::parse(&row.binding).is_err() {
                // 走到这里说明 core 的校验与 gpui 的解析规则不一致。
                // 宁可这条命令暂时没有快捷键，也不要 panic 掉整个程序。
                continue;
            }
            // 绑定带作用域：同一个键在不同作用域下可以指向不同命令，
            // gpui 靠 context_stack 匹配，不会互相抢。
            // 这就是"文件夹页 Ctrl+C 与文本页 Ctrl+C 各干各的"的实现方式。
            // **一站（应用级）不带作用域**：它的定义就是"与页面上下文无关"。
            // 带 `Some(scope)` 就必须等上下文栈里有那个作用域才触发，
            // 而一站命令（选项/关于/回主页…）压根不属于任何页面
            // ——这正是"按 Ctrl+, 没反应"的直接原因（2026-11-17 实测）。
            // 二站及以后仍按作用域走（它们的正确性另行验证）。
            // **第一批（只一站）**：应用级命令统一走带参 action。
            // 作用域必须是 `None`——一站的定义就是"与页面无关"（见 `Station`）。
            // 二站及以下暂不动，等这一批验过再换。
            if row.id.station() == Station::App {
                if !row.binding.is_empty() {
                    out.push(KeyBinding::new(&row.binding, RunAction(row.id), None));
                }
                continue;
            }
            // 隐藏附加键位（不上菜单提示，但同样要能触发）：统一走带参 action + 页面作用域。
            for hidden in row.id.hidden_bindings() {
                if Keystroke::parse(hidden).is_ok() {
                    out.push(KeyBinding::new(
                        hidden,
                        RunAction(row.id),
                        Some(row.id.scope()),
                    ));
                }
            }
            // **第二批（只文本页的二站命令）**：`shown_on(TextCompare)` 那些。
            // 文件夹页的二站命令**先不动**——万一这批又出问题，范围仍是一小撮，
            // 能立刻判断是不是"二站整体"的问题（2026-11-17 一次全换导致启动即退的教训）。
            // **二分定位（第一批：条目四件）**：再把 `CutItems/CopyItems/PasteItems/DeleteItems`
            // 也改走带参 action，**其余文件夹页命令仍走下面的老分支**。
            // 若"所有键失效"重现，嫌疑就缩到这四条（上次全接导致整批失效、查不出所以然）。
            // A 半批（树上/导航一类）：`FindFile / SelectXxx / ExpandXxx / CollapseXxx / RefreshTree`。
            // 与条目四件一起，都是"接了就验"的小批——上次全接导致整批失效、无从定位。
            let bisect_a = matches!(
                row.id,
                CommandId::CutItems
                    | CommandId::CopyItems
                    | CommandId::PasteItems
                    | CommandId::DeleteItems
                    | CommandId::FindFile
                    | CommandId::SelectNewer
                    | CommandId::SelectUnique
                    | CommandId::SelectAll
                    | CommandId::ExpandAll
                    | CommandId::CollapseAll
                    | CommandId::ExpandThis
                    | CommandId::CollapseThis
                    | CommandId::RefreshTree
                    // B1 半批（比较动作）：差异导航、复制到对侧、强制覆盖、忽略空白。
                    | CommandId::NextDifference
                    | CommandId::PrevDifference
                    | CommandId::CopyToRight
                    | CommandId::CopyToLeft
                    | CommandId::CopyUniqueToOther
                    | CommandId::CopyNewerToOther
                    | CommandId::OverwriteToRight
                    | CommandId::OverwriteToLeft
                    | CommandId::ToggleWsDiff
                    // B2 半批（过滤器九条）：最可疑的一批——与文本页同名同键、作用域不同。
                    | CommandId::FilterUnique
                    | CommandId::FilterLeftOnly
                    | CommandId::FilterRightOnly
                    | CommandId::FilterDiffNonUnique
                    | CommandId::FilterLeftNewer
                    | CommandId::FilterRightNewer
                    | CommandId::FilterLeftNewerOrOnly
                    | CommandId::FilterRightNewerOrOnly
                    | CommandId::FilterContext
            );
            if row.id.station() == Station::SessionPage
                && (row.id.shown_on(pc_core::command::MenuPage::TextCompare) || bisect_a)
            {
                if !row.binding.is_empty() {
                    out.push(KeyBinding::new(&row.binding, RunAction(row.id), Some(row.id.scope())));
                }
                continue;
            }

            let scope_opt = if row.id.station() == Station::App {
                None
            } else {
                Some(row.id.scope())
            };
            match row.id {
                CommandId::ToggleTheme => {
                    out.push(KeyBinding::new(&row.binding, ToggleTheme, scope_opt))
                }
                CommandId::ToggleLanguage => {
                    out.push(KeyBinding::new(&row.binding, ToggleLanguage, scope_opt))
                }
                CommandId::ShowPrompt => {
                    out.push(KeyBinding::new(&row.binding, ShowPrompt, scope_opt))
                }
                CommandId::BackHome => {
                    out.push(KeyBinding::new(&row.binding, BackHome, scope_opt))
                }
                CommandId::OpenOptions => {
                    out.push(KeyBinding::new(&row.binding, OpenOptions, scope_opt))
                }
                CommandId::QuitApp => {
                    out.push(KeyBinding::new(&row.binding, QuitApp, scope_opt))
                }
                CommandId::About => {
                    out.push(KeyBinding::new(&row.binding, About, scope_opt))
                }
                CommandId::ToggleSessionTree => {
                    out.push(KeyBinding::new(&row.binding, ToggleSessionTree, scope_opt))
                }
                CommandId::NewFolderCompare => {
                    out.push(KeyBinding::new(&row.binding, NewFolderCompare, scope_opt))
                }
                CommandId::NewTextCompare => {
                    out.push(KeyBinding::new(&row.binding, NewTextCompare, scope_opt))
                }
                CommandId::CloseSession => {
                    out.push(KeyBinding::new(&row.binding, CloseSession, scope_opt))
                }
                CommandId::SaveSession => {
                    out.push(KeyBinding::new(&row.binding, SaveSession, scope_opt))
                }
                CommandId::EditSession => {
                    out.push(KeyBinding::new(&row.binding, EditSession, scope_opt))
                }
                CommandId::SwapSides => {
                    out.push(KeyBinding::new(&row.binding, SwapSides, scope_opt))
                }
                // 另存为 / 关闭所有会话**没有键位**：`Keystroke::parse` 收到空串会跳过，
                // 走不到这里。列出来只为穷尽。
                CommandId::SaveAsSession | CommandId::CloseAllSessions => {}
                // `Planned` 的命令键位是空串，上面 `Keystroke::parse` 已经把它挡掉了，
                // 走不到这里。列出来只为让 match 穷尽——**加命令时不用回来改这里**。
                CommandId::OpenSession
                | CommandId::ToggleLogPanel
                | CommandId::RegisterShellMenu => {}
                // 过滤器三连是**工具栏专用的**，故意不占键位（见 `default_binding`）。
                // 它们有 action 只为 `--diag-dispatch` 能调。
                CommandId::FilterAll | CommandId::FilterDifferences | CommandId::FilterSame => {}
                // 其余全是 `Planned`（键位为空串，上面已挡掉）。加命令时不用回来改。
                _ => {}
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_with_a_menu_slot_lands_in_some_page() {
        // 判据：给命令挂了 `menu()`，就必须**至少在一页**的菜单里找得到它
        // （单页找不到是正常的：保存/关闭只出现在比较页，会话树只出现在主页）。
        // 一页都找不到 = "命令存在、菜单里没有"，肉眼很难发现。
        let t = CommandTable::build(&BTreeMap::new());
        for row in t.rows() {
            let Some(slot) = row.id.menu() else { continue };
            let found = [MenuPage::Home, MenuPage::FolderCompare, MenuPage::TextCompare]
                .iter()
                .any(|page| {
                    t.menu_groups(*page)
                        .iter()
                        .any(|(g, items)| g == &slot && items.iter().any(|r| r.id == row.id))
                });
            assert!(found, "命令 {} 有菜单归属却没出现在任何一页的菜单里", row.id.key());
        }
    }

    #[test]
    fn menu_layout_differs_by_page() {
        // 骨架：主页 4 组，两个比较页各 7 组；文件夹页用「操作」，文本页用「文件」。
        use pc_core::command::MenuPage;
        use pc_core::lang::keys as k;
        let t = CommandTable::build(&BTreeMap::new());

        let keys = |page| {
            t.menu_groups(page)
                .iter()
                .map(|(g, _)| *g)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            keys(MenuPage::Home),
            vec![k::MENU_SESSION, k::MENU_VIEW, k::MENU_TOOL, k::MENU_HELP]
        );
        let folder = keys(MenuPage::FolderCompare);
        assert_eq!(folder.len(), 7, "文件夹页应有七组：{folder:?}");
        assert!(folder.contains(&k::MENU_OPERATE), "文件夹页缺「操作」");
        assert!(!folder.contains(&k::MENU_FILE), "文件夹页不该有「文件」");
        let text = keys(MenuPage::TextCompare);
        assert_eq!(text.len(), 7, "文本页应有七组：{text:?}");
        assert!(text.contains(&k::MENU_FILE), "文本页缺「文件」");
        assert!(!text.contains(&k::MENU_OPERATE), "文本页不该有「操作」");
        // 两个比较页的组名不同，但「会话」都得排第一。
        assert_eq!(folder.first(), Some(&k::MENU_SESSION));
        assert_eq!(text.first(), Some(&k::MENU_SESSION));
    }

    #[test]
    fn home_page_hides_session_commands_that_need_a_target() {
        // 主页没有活动会话：保存 / 另存为 / 关闭 / 关闭全部 / 回到主页列出来只会
        // 弹"没有作用对象"，所以**不列**。比较页要列。
        use pc_core::command::MenuPage;
        let t = CommandTable::build(&BTreeMap::new());
        let home: Vec<&str> = t
            .menu_groups(MenuPage::Home)
            .iter()
            .flat_map(|(_, items)| items.iter().map(|r| r.id.key()))
            .collect();
        for gone in [
            "save_session",
            "save_as_session",
            "close_session",
            "close_all_sessions",
            "back_home",
        ] {
            assert!(!home.contains(&gone), "主页菜单不该有 {gone}");
        }
        let folder: Vec<&str> = t
            .menu_groups(MenuPage::FolderCompare)
            .iter()
            .flat_map(|(_, items)| items.iter().map(|r| r.id.key()))
            .collect();
        for want in ["save_session", "close_session", "back_home"] {
            assert!(folder.contains(&want), "比较页菜单该有 {want}");
        }
    }

    #[test]
    fn both_pages_have_their_menu_items() {
        // 两页一起钉，防的是"有人把某条命令的 `menu()` 改回去"：
        //
        // 1. 文件夹页的「操作 / 编辑 / 搜索」有占位项（2026-11-04 起）；
        // 2. 文本页的「文件 / 编辑 / 搜索」**也已经有项**——2026-11-14 空壳阶段
        //    把菜单按 B 摆对了（原来那版这里还是空组，测试写的是"文本页该有空组"；
        //    现在菜单已经是成品形态，**执行**还没接，两件事别混）。
        use pc_core::command::MenuPage;
        use pc_core::lang::keys as k;
        let t = CommandTable::build(&BTreeMap::new());
        for (page, groups) in [
            (
                MenuPage::FolderCompare,
                [k::MENU_OPERATE, k::MENU_EDIT, k::MENU_SEARCH],
            ),
            (
                MenuPage::TextCompare,
                [k::MENU_FILE, k::MENU_EDIT, k::MENU_SEARCH],
            ),
        ] {
            for want in groups {
                let items = t
                    .menu_groups(page)
                    .into_iter()
                    .find(|(g, _)| *g == want)
                    .map(|(_, items)| items.len())
                    .unwrap_or(0);
                assert!(items > 0, "{page:?} 的 {want} 该有项了");
            }
        }

        // 逐条点名几条关键的：光数个数看不出"是不是少了一条、换了一条"。
        let text_items: Vec<&str> = t
            .menu_groups(MenuPage::TextCompare)
            .into_iter()
            .flat_map(|(_, items)| items)
            .map(|c| c.id.key())
            .collect();
        for want in [
            "text_reload",
            "text_save_edited",
            "text_copy_to_right",
            "text_copy_to_left",
            "next_difference",
            "toggle_ws_diff",
        ] {
            assert!(
                text_items.contains(&want),
                "文本页菜单里少了 {want}（现有 {text_items:?}）"
            );
        }
        // 菜单里不再有「保存」一条：Ctrl+S 走鼠标落点所在栏，菜单项是「保存编辑过的文件」。
        assert!(
            !text_items.contains(&"text_save"),
            "Ctrl+S 的保存命令不该再占菜单项（现有 {text_items:?}）"
        );

        // 主页的空组没有意义（主页没有待接的骨架）。
        for (group, _) in t.menu_groups(MenuPage::Home) {
            assert!(
                t.menu_groups(MenuPage::Home)
                    .iter()
                    .any(|(g, items)| g == &group && !items.is_empty()),
                "主页的空组没有意义（主页没有待接的骨架）: {group}"
            );
        }
    }

    #[test]
    fn page_scoped_hits_do_not_leak_across_pages() {
        use pc_core::command::{CommandId, MenuPage};
        let t = CommandTable::build(&BTreeMap::new());
        // 文件夹页独有的编辑/操作键，在文本页不得命中文件夹页命令
        // （文本页若占同一个物理键，命中的必须是它自己那条文本命令）。
        for (key, folder_id) in [
            ("ctrl-c", CommandId::CopyItems),
            ("ctrl-x", CommandId::CutItems),
            ("ctrl-v", CommandId::PasteItems),
            ("ctrl-d", CommandId::DeleteItems),
            ("ctrl-shift-left", CommandId::CopyToLeft),
            ("ctrl-shift-right", CommandId::CopyToRight),
            ("ctrl-shift-e", CommandId::ExpandAll),
            ("ctrl-shift-c", CommandId::CollapseAll),
            ("f5", CommandId::RefreshTree),
            ("f2", CommandId::RenameItem),
        ] {
            assert_eq!(t.hit_for(key, MenuPage::FolderCompare), Some(folder_id), "{key} 文件夹页该命中");
            assert_eq!(t.hit_for(key, MenuPage::Home), None, "{key} 不得在主页命中");
            assert!(!folder_id.active_on(MenuPage::TextCompare));
            let on_text = t.hit_for(key, MenuPage::TextCompare);
            assert_ne!(on_text, Some(folder_id), "{key} 文本页不得命中文件夹页命令");
            assert!(
                on_text.is_none() || on_text.is_some_and(|id| id.active_on(MenuPage::TextCompare)),
                "{key} 文本页若命中必须是文本页自己的命令"
            );
        }
        // 文本页编辑/历史键只在文本页命中；与文件夹页同物理键的那几条
        // （ctrl-c/x/v、ctrl-shift-left/right、ctrl-z）在文件夹页命中的是文件夹页自己的命令。
        for (key, id) in [
            ("ctrl-z", CommandId::TextUndo),
            ("ctrl-y", CommandId::TextRedo),
            ("ctrl-g", CommandId::TextGoto),
        ] {
            assert_eq!(t.hit_for(key, MenuPage::TextCompare), Some(id), "{key} 文本页该命中");
        }
        // Ctrl+Z：文本页撤销文本编辑，文件夹页撤销上一步文件操作（同键、页面作用域隔离）。
        assert_eq!(t.hit_for("ctrl-z", MenuPage::FolderCompare), Some(CommandId::UndoFileOp));
        assert_eq!(t.hit_for("ctrl-y", MenuPage::FolderCompare), None);
        assert_eq!(t.hit_for("ctrl-g", MenuPage::FolderCompare), None);
        // 删除：两页统一为「主键 Ctrl+D + 固定附加键 Delete」，各自命中自己的删除命令。
        assert_eq!(
            t.hit_for("ctrl-d", MenuPage::FolderCompare),
            Some(CommandId::DeleteItems)
        );
        assert_eq!(
            t.hit_for("delete", MenuPage::FolderCompare),
            Some(CommandId::DeleteItems)
        );
        assert_eq!(
            t.hit_for("ctrl-d", MenuPage::TextCompare),
            Some(CommandId::TextDelete)
        );
        assert_eq!(
            t.hit_for("delete", MenuPage::TextCompare),
            Some(CommandId::TextDelete)
        );
        // 菜单/右键提示只读主键位：两页删除都只提示 ctrl-d，不把固定附加的 delete 印在菜单里
        // （选项窗「快捷键」页会把它作为「固定」附加键一并显示）。
        assert_eq!(t.binding_of(CommandId::DeleteItems), "ctrl-d");
        assert_eq!(t.binding_of(CommandId::TextDelete), "ctrl-d");
        for (key, text_id, folder_id) in [
            ("ctrl-x", CommandId::TextCut, CommandId::CutItems),
            ("ctrl-c", CommandId::TextCopy, CommandId::CopyItems),
            ("ctrl-v", CommandId::TextPaste, CommandId::PasteItems),
            ("ctrl-shift-left", CommandId::TextCopyToLeft, CommandId::CopyToLeft),
            ("ctrl-shift-right", CommandId::TextCopyToRight, CommandId::CopyToRight),
        ] {
            assert_eq!(t.hit_for(key, MenuPage::TextCompare), Some(text_id), "{key} 文本页");
            assert_eq!(t.hit_for(key, MenuPage::FolderCompare), Some(folder_id), "{key} 文件夹页");
        }
        // 两页共用的二站键照常两页命中；Ctrl+S 按页分家：
        // 文件夹页「保存会话」、文本页「文件→保存」。
        for (key, id) in [
            ("ctrl-f", CommandId::FindFile),
            ("f3", CommandId::FindNext),
            ("shift-f3", CommandId::FindPrev),
            ("f7", CommandId::NextDifference),
            ("shift-f7", CommandId::PrevDifference),
        ] {
            assert_eq!(t.hit_for(key, MenuPage::TextCompare), Some(id), "{key} 文本页");
            assert_eq!(t.hit_for(key, MenuPage::FolderCompare), Some(id), "{key} 文件夹页");
        }
        assert_eq!(t.hit_for("ctrl-s", MenuPage::FolderCompare), Some(CommandId::SaveSession));
        assert_eq!(t.hit_for("ctrl-s", MenuPage::TextCompare), Some(CommandId::TextSave));
        assert!(!CommandId::SaveSession.active_on(MenuPage::TextCompare));
        assert!(CommandId::TextSave.active_on(MenuPage::TextCompare));
        assert!(!CommandId::TextSave.active_on(MenuPage::FolderCompare));
        // 一站命令与页面无关。
        assert_eq!(t.hit_for("ctrl-q", MenuPage::Home), Some(CommandId::QuitApp));
        assert_eq!(t.hit_for("ctrl-q", MenuPage::TextCompare), Some(CommandId::QuitApp));
    }

    #[test]
    fn conflict_check_catches_user_overrides_too() {
        // 用户在选项窗里把两条命令改成同一个键：`build` 之后必须能被查出来。
        // 只查默认键位是不够的——重复绑定在 gpui 里**不报错、整批丢弃**。
        let mut over = BTreeMap::new();
        over.insert("text_save".to_string(), "ctrl-g".to_string()); // 撞 TextGoto
        let t = CommandTable::build(&over);
        let bad = t.binding_conflicts();
        assert!(!bad.is_empty(), "改键造成的重复也必须被查出来：{bad:#?}");
    }

    #[test]
    fn text_edit_menu_commands_have_shortcuts() {
        // 主菜单编辑剩余菜单项都有快捷键标注（撤销/重做原有）；「查找文本」旧命令
        // 只留工具栏按钮，不占全局 ctrl-f（那是 FindFile 按页换名的位置）。
        use pc_core::command::CommandId;
        for (id, key) in [
            (CommandId::TextUndo, "ctrl-z"),
            (CommandId::TextRedo, "ctrl-y"),
            (CommandId::TextCopyToRight, "ctrl-shift-right"),
            (CommandId::TextCopyToLeft, "ctrl-shift-left"),
            (CommandId::TextCut, "ctrl-x"),
            (CommandId::TextCopy, "ctrl-c"),
            (CommandId::TextPaste, "ctrl-v"),
            (CommandId::TextDelete, "ctrl-d"),
        ] {
            assert_eq!(id.default_binding(), key, "{}", id.key());
        }
        assert!(CommandId::FindText.default_binding().is_empty());
    }

    #[test]
    fn no_two_commands_share_a_key_in_the_same_scope() {
        // 这条红了说明两件事之一：给两条命令给了同一个默认键位，
        // 或者两条命令的作用域该不同却写成了同一个。
        // gpui 对重复绑定的处理是"整批丢弃且不报错"，所以必须在这里拦住。
        let t = CommandTable::build(&BTreeMap::new());
        let bad = t.binding_conflicts();
        assert!(
            bad.is_empty(),
            "同一 (键位, 作用域) 上挂了多条命令，注册会整批失效：{bad:#?}"
        );
    }

    #[test]
    fn active_rows_do_not_leak_across_pages() {
        // 这条盯的就是"两个同类型会话串键"的根：活动会话页只该注册自己那一份。
        // 文件夹页不注册文本页的编辑命令，文本页也不注册条目命令——
        // 少注册一条，按键就到不了不该到的会话。
        let t = CommandTable::build(&BTreeMap::new());
        let has = |page, k: &str| t.active_rows(page).iter().any(|r| r.id.key() == k);
        for page in [MenuPage::FolderCompare, MenuPage::TextCompare] {
            assert!(has(page, "back_home"), "一站命令两个页面都该有");
        }
        assert!(has(MenuPage::FolderCompare, "cut_items"));
        assert!(!has(MenuPage::TextCompare, "cut_items"), "文本页不该注册条目命令");
        assert!(has(MenuPage::TextCompare, "text_cut"));
        assert!(!has(MenuPage::FolderCompare, "text_cut"), "文件夹页不该注册文本编辑命令");
    }

    #[test]
    fn builds_one_row_per_command() {
        let t = CommandTable::build(&BTreeMap::new());
        assert_eq!(t.rows().len(), CommandId::ALL.len());
    }

    #[test]
    fn uses_default_binding_when_config_is_empty() {
        let t = CommandTable::build(&BTreeMap::new());
        for row in t.rows() {
            assert_eq!(row.binding, row.id.default_binding());
        }
    }

    #[test]
    fn config_overrides_default() {
        let mut km = BTreeMap::new();
        km.insert("toggle_theme".to_string(), "f5".to_string());
        let t = CommandTable::build(&km);
        let theme = t.rows().iter().find(|r| r.id == CommandId::ToggleTheme);
        assert_eq!(theme.unwrap().binding, "f5");
        // 没覆盖的那条仍用默认。
        let lang = t.rows().iter().find(|r| r.id == CommandId::ToggleLanguage);
        assert_eq!(lang.unwrap().binding, CommandId::ToggleLanguage.default_binding());
    }

    #[test]
    fn check_update_is_not_attached_to_any_menu_until_implemented() {
        // 检查更新还是 Planned：菜单里先不出现，等真正实现后再挂回「帮助」组。
        use pc_core::command::{CommandId, CommandState, MenuPage};
        use pc_core::lang::keys as k;
        let t = CommandTable::build(&BTreeMap::new());
        assert_eq!(CommandId::CheckUpdate.state(), CommandState::Planned);
        for page in [MenuPage::Home, MenuPage::FolderCompare, MenuPage::TextCompare] {
            let ids: Vec<CommandId> = t
                .menu_groups(page)
                .into_iter()
                .flat_map(|(_, items)| items)
                .map(|r| r.id)
                .collect();
            assert!(
                !ids.contains(&CommandId::CheckUpdate),
                "{page:?} 菜单不该出现检查更新"
            );
        }
        // 文件夹页「帮助」组保留已实现的帮助手册与关于。
        let help: Vec<CommandId> = t
            .menu_groups(MenuPage::FolderCompare)
            .into_iter()
            .find(|(g, _)| *g == k::MENU_HELP)
            .map(|(_, items)| items.into_iter().map(|r| r.id).collect())
            .unwrap_or_default();
        assert_eq!(help.len(), 2, "帮助组只该有已实现的两项：{help:?}");
        assert!(help.contains(&CommandId::HelpDocs));
        assert!(help.contains(&CommandId::About));
    }

    #[test]
    fn key_bindings_skip_unparsable_bindings() {
        // 模拟"core 校验漏了一种、gpui 解不开"的情形：不能 panic，只是少一条绑定。
        let mut km = BTreeMap::new();
        km.insert("toggle_theme".to_string(), "ctrl-".to_string());
        let t = CommandTable::build(&km);
        let bindings = t.key_bindings();
        // 至少 toggle_language 那条还在。
        assert!(!bindings.is_empty());
    }

    /// 撤销排在文件夹比较页「操作」组第一项（2026-12-25 搭档定）：菜单顺序按 `CommandId::ALL` 遍历。
    #[test]
    fn undo_is_first_in_folder_operate_menu() {
        use pc_core::command::{CommandId, MenuPage};
        use pc_core::lang::keys as k;
        let t = CommandTable::build(&BTreeMap::new());
        let items: Vec<CommandId> = t
            .menu_groups(MenuPage::FolderCompare)
            .into_iter()
            .find(|(g, _)| *g == k::MENU_OPERATE)
            .map(|(_, items)| items.iter().map(|r| r.id).collect())
            .unwrap_or_default();
        assert_eq!(
            items.first(),
            Some(&CommandId::UndoFileOp),
            "撤销应是「操作」组第一项：{items:?}"
        );
        assert_eq!(
            items.iter().filter(|id| **id == CommandId::UndoFileOp).count(),
            1,
            "只能出现一次"
        );
    }
}
