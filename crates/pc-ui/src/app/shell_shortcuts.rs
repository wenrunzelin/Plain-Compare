//! 快捷键第一站的 Shell 接线（从 `foundation/shortcuts.rs` 拆出，2026-12-20）。
//!
//! 基座 [`AppShortcutManager`] 只提供泛型机制；这里按本产品命令表/页面枚举
//! 实例化（`crate::commands::ShortcutManager` / `PageReceiver`），并做活动页切槽。

use std::rc::Rc;

use gpui::*;
use pc_core::command::MenuPage;

use crate::Shell;

impl Shell {
    /// 页面活动状态变化时把当前页自己的水槽登记到第一站（幂等；渲染入口每帧对一下，
    /// 不是按键时现查）。**启动时不做**：主页/文件夹页/文本页各自在自己的代码里
    /// 交出水槽，哪一页活动才登记哪一页。
    pub(crate) fn sync_shortcut_page(&mut self, cx: &mut Context<Self>) {
        // 心跳单槽对齐当前活动页：切页/回主页/失活即注销，槽空即停（幂等）。
        self.heartbeat_sync(cx);
        match self.menu_page() {
            MenuPage::Home => {
                // 主页只有一页：主页自己的管理器（首次活动建立）留在主页状态里。
                let receiver = Some(self.home_shortcut_channel());
                self.enter_active_shortcut_channel(MenuPage::Home, receiver);
            }
            MenuPage::FolderCompare => {
                // 文件夹页可多开：每条文件夹会话各自持有二站管理器，切会话即换水槽实例。
                let receiver = self.folder_shortcut_channel();
                self.enter_active_shortcut_channel(MenuPage::FolderCompare, receiver);
            }
            MenuPage::TextCompare => {
                // 文本页同样每条会话一份（挂在各自的 TextPage 上），切会话即换水槽实例。
                let receiver = self.text_shortcut_channel(cx);
                self.enter_active_shortcut_channel(MenuPage::TextCompare, receiver);
            }
        }
    }

    /// 把「当前活动页及其水槽」对齐到第一站单槽：实例没变就什么都不做；
    /// 换了页面/换了同页的另一条会话 → 按当前命令表重装该槽并替换旧槽。
    /// `receiver = None`（页实例还没准备好）→ 摘空，放行给控件。
    fn enter_active_shortcut_channel(
        &mut self,
        page: MenuPage,
        receiver: Option<Rc<crate::commands::PageReceiver>>,
    ) {
        let Some(receiver) = receiver else {
            if self.shortcuts.active_page().is_some() {
                self.shortcuts.leave_page();
            }
            return;
        };
        if self.shortcuts.is_active(page, &receiver) {
            return;
        }
        receiver.reload(self.commands.rows());
        self.shortcuts.enter_page(page, receiver);
    }

    /// 改键位后重建全部登记：一站应用表 + 当前活动页自己的二站表。
    pub(crate) fn reload_shortcuts(&mut self) {
        self.shortcuts.load_bindings(crate::commands::app_bindings(self.commands.rows()));
        self.shortcuts.reload_active(self.commands.rows());
        // 文件夹页控制器的第二站管理器也由它自己重载（每会话一份，未建则不动）。
        if let Some(d) = self.active_doc() {
            d.reload_folder_shortcuts(self.commands.rows());
        }
    }

    /// **根节点捕获阶段总闸**：
    /// 1. 第一站（软件级）命中 → 分发 + 截断；
    /// 2. 否则第二站（槽里当前活动页自己的管理器）命中 → 分发 + 截断；
    /// 3. 都不中 → **不拦**，事件自然流到活动控件（第三站）。
    /// 浮层开着时，命中的快捷键由浮层吃掉（只截断不执行），与旧口径一致。
    pub(crate) fn shortcut_capture_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // 第三站优先：焦点在真实文本框（改名框 / 地址栏 / 查找框）里时，
        // 框自己会处理的键（`Ctrl+C/X/V`、`Ctrl+A`、光标/删除）不许被页面快捷键抢走——
        // 否则 F2 改名框里 Ctrl+C/Ctrl+V 会走到文件夹页的条目剪贴板（2026-12-23 实报）。
        if self.text_field_focused(window, cx)
            && crate::input::field_claims_key(
                ev.keystroke.key.as_str(),
                ev.keystroke.modifiers.control,
            )
        {
            return false;
        }
        let binding = ev.keystroke.unparse();
        let id = self
            .shortcuts
            .on_key(&binding)
            .or_else(|| self.shortcuts.page_on_key(&binding));
        let Some(id) = id else {
            return false;
        };
        if self.overlay_open(cx) {
            cx.stop_propagation();
            return true;
        }
        self.dispatch_in(id, window, cx);
        cx.stop_propagation();
        true
    }
}

#[cfg(test)]
mod tests {
    // 不写 `use super::*`：文件顶上的 gpui 预导入含 `test` 宏，glob 进来会递归展开 `#[test]`。
    use crate::commands::{app_bindings, CommandRow, CommandTable, PageReceiver, ShortcutManager};
    use crate::shortcuts::PageShortcutReceiver;
    use pc_core::command::{CommandId, MenuPage};
    use std::collections::BTreeMap;
    use std::rc::Rc;

    fn table() -> Vec<CommandRow> {
        CommandTable::build(&BTreeMap::new()).rows().to_vec()
    }

    struct StubPage(fn(&str) -> Option<CommandId>);
    impl PageShortcutReceiver<CommandId, CommandRow> for StubPage {
        fn page_key(&self, binding: &str) -> Option<CommandId> {
            (self.0)(binding)
        }
        fn reload(&self, _rows: &[CommandRow]) {}
    }

    fn stub(f: fn(&str) -> Option<CommandId>) -> Rc<PageReceiver> {
        Rc::new(StubPage(f))
    }

    /// 启动后只有第一站应用级登记：还没有哪一页活动 → 页级槽为空。
    #[test]
    fn app_station_only_handles_app_level_keys() {
        let rows = table();
        let mut m = ShortcutManager::new();
        m.load_bindings(app_bindings(&rows));
        assert_eq!(m.on_key("ctrl-q"), Some(CommandId::QuitApp));
        assert_eq!(m.on_key("ctrl-shift-t"), Some(CommandId::ToggleTheme));
        for page_key in [
            "ctrl-c", "ctrl-x", "ctrl-v", "ctrl-z", "ctrl-y", "ctrl-f", "ctrl-g",
            "f3", "f7", "ctrl-s", "f5", "ctrl-n",
        ] {
            assert_eq!(m.on_key(page_key), None, "{page_key} 归页自己的第二站");
            assert_eq!(m.page_on_key(page_key), None, "启动时没有登记任何页面");
        }
        assert_eq!(m.active_page(), None);
    }

    /// 换活动页只替换那一个槽：同一时刻只有一页的页级管理器在站上，旧页摘掉，
    /// 水只流到当前活动页自己的表。
    #[test]
    fn only_the_active_page_channel_is_registered() {
        let mut m = ShortcutManager::new();
        m.load_bindings(app_bindings(&table()));
        m.enter_page(
            MenuPage::TextCompare,
            stub(|k| (k == "ctrl-z").then_some(CommandId::TextUndo)),
        );
        assert_eq!(m.active_page(), Some(MenuPage::TextCompare));
        assert_eq!(m.page_on_key("ctrl-z"), Some(CommandId::TextUndo));
        assert_eq!(m.page_on_key("ctrl-c"), None);

        // 换到文件夹页：文本页水槽被替换掉，不留在槽里。
        m.enter_page(
            MenuPage::FolderCompare,
            stub(|k| (k == "ctrl-c").then_some(CommandId::CopyItems)),
        );
        assert_eq!(m.active_page(), Some(MenuPage::FolderCompare));
        assert_eq!(m.page_on_key("ctrl-c"), Some(CommandId::CopyItems));
        assert_eq!(m.page_on_key("ctrl-z"), None, "旧页水槽已摘掉");

        // 离开页面 / 非页界面：摘空，放行给控件。
        m.leave_page();
        assert_eq!(m.active_page(), None);
        assert_eq!(m.page_on_key("ctrl-c"), None);
    }

    /// 不假设不同页的键位互不相同：两页都登记同一个 `ctrl-c`，谁活动谁接管，不打架。
    #[test]
    fn same_binding_on_two_pages_is_resolved_by_active_page() {
        let mut m = ShortcutManager::new();
        m.load_bindings(app_bindings(&table()));
        m.enter_page(
            MenuPage::Home,
            stub(|k| (k == "ctrl-c").then_some(CommandId::ShowPrompt)),
        );
        assert_eq!(m.page_on_key("ctrl-c"), Some(CommandId::ShowPrompt));
        m.enter_page(
            MenuPage::FolderCompare,
            stub(|k| (k == "ctrl-c").then_some(CommandId::CopyItems)),
        );
        assert_eq!(m.page_on_key("ctrl-c"), Some(CommandId::CopyItems));
        m.enter_page(
            MenuPage::Home,
            stub(|k| (k == "ctrl-c").then_some(CommandId::ShowPrompt)),
        );
        assert_eq!(m.page_on_key("ctrl-c"), Some(CommandId::ShowPrompt));
    }

    /// 同一页下换会话实例（文本页切标签）：水槽换了才算换了，`is_active` 能识别。
    #[test]
    fn same_page_new_receiver_is_not_active() {
        let mut m = ShortcutManager::new();
        let a = stub(|k| (k == "ctrl-z").then_some(CommandId::TextUndo));
        let b = stub(|k| (k == "ctrl-z").then_some(CommandId::TextUndo));
        m.enter_page(MenuPage::TextCompare, a.clone());
        assert!(m.is_active(MenuPage::TextCompare, &a));
        assert!(!m.is_active(MenuPage::TextCompare, &b));
        assert!(!m.is_active(MenuPage::FolderCompare, &a));
        m.enter_page(MenuPage::TextCompare, b.clone());
        assert!(m.is_active(MenuPage::TextCompare, &b));
    }

    /// 撤销只在第二站（文件夹页页级）：第一站（软件级）没有它，别的页面也没有。
    #[test]
    fn undo_lives_only_in_folder_page_station() {
        use crate::commands::page_bindings;
        let rows = table();
        let app = app_bindings(&rows);
        assert!(
            app.iter().all(|b| b.id != CommandId::UndoFileOp),
            "第一站（软件级）不该有撤销"
        );
        let folder = page_bindings(&rows, MenuPage::FolderCompare);
        assert!(
            folder
                .iter()
                .any(|b| b.binding == "ctrl-z" && b.id == CommandId::UndoFileOp),
            "文件夹页第二站该把 Ctrl+Z 交给撤销"
        );
        for page in [MenuPage::Home, MenuPage::TextCompare] {
            let page_rows = page_bindings(&rows, page);
            assert!(
                page_rows.iter().all(|b| b.id != CommandId::UndoFileOp),
                "{page:?} 不该有文件撤销"
            );
        }
    }
}
