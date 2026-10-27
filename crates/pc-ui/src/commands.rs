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

use pc_core::command::{ActiveScope, CommandId, Scope, SessionId};

// gpui 的 action 是无字段结构体，所以一条命令一个类型。
// 这是唯一需要为"新增命令"改的样板代码，其余都在 `CommandId` 的 match 里。
actions!(
    plaincompare,
    [ToggleTheme, ToggleLanguage, ShowPrompt, OpenOptions]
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

    /// 按菜单分组，顺序由 `MENU_ORDER` 决定。
    ///
    /// **菜单由此生成，不手写**：加一条命令、给它一个 `menu()` 归属，
    /// 这里自动多一项，渲染代码一行不改。
    /// 返回 `(组键, 该组的命令行)`；没有命令的组不出现（空菜单比没菜单更费解）。
    pub fn menu_groups(&self) -> Vec<(&'static str, Vec<&CommandRow>)> {
        let mut out: Vec<(&'static str, Vec<&CommandRow>)> = Vec::new();
        for group in pc_core::command::MENU_ORDER {
            let items: Vec<&CommandRow> = self
                .rows
                .iter()
                .filter(|r| r.id.menu() == Some(*group))
                .collect();
            if !items.is_empty() {
                out.push((*group, items));
            }
        }
        out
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
                CommandId::OpenOptions => {
                    out.push(KeyBinding::new(&row.binding, OpenOptions, Some(ctx)))
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_with_a_menu_slot_lands_in_some_group() {
        // 判据：给命令挂了 `menu()`，就必须能在菜单里找到它。
        // 漏挂 `MENU_ORDER` 的表现是"命令存在、菜单里没有"，肉眼很难发现。
        let t = CommandTable::build(&BTreeMap::new());
        let groups = t.menu_groups();
        for row in t.rows() {
            if let Some(slot) = row.id.menu() {
                let found = groups
                    .iter()
                    .any(|(g, items)| *g == slot && items.iter().any(|r| r.id == row.id));
                assert!(found, "命令 {} 有菜单归属却没出现在菜单里", row.id.key());
            }
        }
    }

    #[test]
    fn empty_groups_are_omitted() {
        let t = CommandTable::build(&BTreeMap::new());
        for (group, items) in t.menu_groups() {
            assert!(!items.is_empty(), "空菜单组不该出现: {group}");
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
