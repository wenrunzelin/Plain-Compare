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

use gpui::{actions, App, Global, KeyBinding, Keystroke};

use pc_core::command::{ActiveScope, CommandId, MenuPage, Scope, SessionId};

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
        OpenSelfTest,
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

    /// 生成给 gpui 的键位绑定。
    pub fn key_bindings(&self) -> Vec<KeyBinding> {
        let mut out = Vec::new();
        for row in &self.rows {
            if Keystroke::parse(&row.binding).is_err() {
                // 走到这里说明 core 的校验与 gpui 的解析规则不一致。
                // 宁可这条命令暂时没有快捷键，也不要 panic 掉整个程序。
                continue;
            }
            // 绑定带作用域：同一个键在不同作用域下可以指向不同命令，
            // gpui 靠 context_stack 匹配，不会互相抢。
            // 这就是"文件夹页 Ctrl+C 与文本页 Ctrl+C 各干各的"的实现方式。
            let ctx = row.id.scope();
            match row.id {
                CommandId::ToggleTheme => {
                    out.push(KeyBinding::new(&row.binding, ToggleTheme, Some(ctx)))
                }
                CommandId::ToggleLanguage => {
                    out.push(KeyBinding::new(&row.binding, ToggleLanguage, Some(ctx)))
                }
                CommandId::ShowPrompt => {
                    out.push(KeyBinding::new(&row.binding, ShowPrompt, Some(ctx)))
                }
                CommandId::OpenSelfTest => {
                    out.push(KeyBinding::new(&row.binding, OpenSelfTest, Some(ctx)))
                }
                CommandId::BackHome => {
                    out.push(KeyBinding::new(&row.binding, BackHome, Some(ctx)))
                }
                CommandId::OpenOptions => {
                    out.push(KeyBinding::new(&row.binding, OpenOptions, Some(ctx)))
                }
                CommandId::QuitApp => {
                    out.push(KeyBinding::new(&row.binding, QuitApp, Some(ctx)))
                }
                CommandId::About => {
                    out.push(KeyBinding::new(&row.binding, About, Some(ctx)))
                }
                CommandId::ToggleSessionTree => {
                    out.push(KeyBinding::new(&row.binding, ToggleSessionTree, Some(ctx)))
                }
                CommandId::NewFolderCompare => {
                    out.push(KeyBinding::new(&row.binding, NewFolderCompare, Some(ctx)))
                }
                CommandId::NewTextCompare => {
                    out.push(KeyBinding::new(&row.binding, NewTextCompare, Some(ctx)))
                }
                CommandId::CloseSession => {
                    out.push(KeyBinding::new(&row.binding, CloseSession, Some(ctx)))
                }
                CommandId::SaveSession => {
                    out.push(KeyBinding::new(&row.binding, SaveSession, Some(ctx)))
                }
                CommandId::EditSession => {
                    out.push(KeyBinding::new(&row.binding, EditSession, Some(ctx)))
                }
                CommandId::SwapSides => {
                    out.push(KeyBinding::new(&row.binding, SwapSides, Some(ctx)))
                }
                // 另存为 / 关闭所有会话**没有键位**：`Keystroke::parse` 收到空串会跳过，
                // 走不到这里。列出来只为穷尽。
                CommandId::SaveAsSession | CommandId::CloseAllSessions => {}
                // `Planned` 的命令键位是空串，上面 `Keystroke::parse` 已经把它挡掉了，
                // 走不到这里。列出来只为让 match 穷尽——**加命令时不用回来改这里**。
                CommandId::OpenSession
                | CommandId::ToggleLogPanel
                | CommandId::RegisterShellMenu
                | CommandId::HelpDocs => {}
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
    fn folder_groups_are_filled_and_text_groups_are_still_skeletons() {
        // 两个方向一起钉：
        // 1. 文件夹页的「操作 / 编辑 / 搜索」**已经有占位项**（2026-11-04）——
        //    这里红了说明有人把占位命令的 `menu()` 或 `shown_on()` 改回去了；
        // 2. 文本页的「文件 / 编辑 / 搜索」**仍是空组**——骨架留着，展开画
        //    "还没接上"。文本页那一档还没开工，空组是对现状最诚实的画法。
        use pc_core::command::MenuPage;
        use pc_core::lang::keys as k;
        let t = CommandTable::build(&BTreeMap::new());
        for want in [k::MENU_OPERATE, k::MENU_EDIT, k::MENU_SEARCH] {
            let items = t
                .menu_groups(MenuPage::FolderCompare)
                .into_iter()
                .find(|(g, _)| *g == want)
                .map(|(_, items)| items.len())
                .unwrap_or(0);
            assert!(items > 0, "文件夹页的 {want} 该有占位项了");
        }
        let empty: Vec<&str> = t
            .menu_groups(MenuPage::TextCompare)
            .into_iter()
            .filter(|(_, items)| items.is_empty())
            .map(|(g, _)| g)
            .collect();
        assert!(
            !empty.is_empty(),
            "文本页应该有空组（骨架）——如果这里为空，说明有人把空组过滤掉了"
        );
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
    fn key_bindings_skip_unparsable_bindings() {
        // 模拟"core 校验漏了一种、gpui 解不开"的情形：不能 panic，只是少一条绑定。
        let mut km = BTreeMap::new();
        km.insert("toggle_theme".to_string(), "ctrl-".to_string());
        let t = CommandTable::build(&km);
        let bindings = t.key_bindings();
        // 至少 toggle_language 那条还在。
        assert!(!bindings.is_empty());
    }
}
