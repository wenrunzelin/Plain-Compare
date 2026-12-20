//! **会话管理页（主页）的页级快捷键管理器（第二站；2026-12-16 定）**：
//! 放在会话管理页自己的代码域里；**主页成为活动页时**由本页代码建立并装载一次，
//! 只登记主页生效的会话页级命令。启动时不建、不预先登记。

use std::cell::RefCell;
use std::rc::Rc;

use pc_core::command::{CommandId, MenuPage};

use crate::commands::{page_bindings, CommandRow, PageReceiver, ShortcutBinding};
use crate::shortcuts::PageShortcutReceiver;

/// 会话管理页的页级快捷键登记表（第二站）。
#[derive(Debug, Default)]
pub(crate) struct HomeShortcuts {
    entries: RefCell<Vec<ShortcutBinding>>,
}

impl HomeShortcuts {
    pub(crate) fn register(&self, rows: &[CommandRow]) {
        *self.entries.borrow_mut() = page_bindings(rows, MenuPage::Home);
    }

    pub(crate) fn on_key(&self, binding: &str) -> Option<CommandId> {
        self.entries
            .borrow()
            .iter()
            .find(|e| e.binding == binding)
            .map(|e| e.id)
    }

    /// 给第一站的登记句柄（表由 `reload` 按当前命令表装载）。
    pub(crate) fn receiver(self: &Rc<Self>) -> Rc<PageReceiver> {
        self.clone()
    }
}

impl PageShortcutReceiver<CommandId, CommandRow> for HomeShortcuts {
    fn page_key(&self, binding: &str) -> Option<CommandId> {
        self.on_key(binding)
    }

    fn reload(&self, rows: &[CommandRow]) {
        self.register(rows);
    }
}

#[cfg(test)]
mod tests {
    use super::HomeShortcuts;
    use crate::commands::CommandTable;
    use pc_core::command::CommandId;
    use std::collections::BTreeMap;

    #[test]
    fn home_page_registry_holds_only_home_page_shortcuts() {
        let s = HomeShortcuts::default();
        s.register(CommandTable::build(&BTreeMap::new()).rows());
        assert_eq!(s.on_key("ctrl-n"), Some(CommandId::NewFolderCompare));
        assert_eq!(s.on_key("ctrl-shift-n"), Some(CommandId::NewTextCompare));
        assert_eq!(s.on_key("ctrl-shift-s"), Some(CommandId::ToggleSessionTree));
        // 比较页专属键不在主页二站
        assert_eq!(s.on_key("ctrl-c"), None);
        assert_eq!(s.on_key("ctrl-z"), None);
        assert_eq!(s.on_key("ctrl-f"), None);
    }
}
