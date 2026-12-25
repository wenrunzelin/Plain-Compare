//! **文件夹比较页的页级快捷键管理器（第二站；2026-12-16 定）**：
//! 放在文件夹比较页自己的代码域里（不占公共快捷键模块）；**文件夹页成为活动页时**
//! 由本页代码建立并装载一次，只登记 `active_on(FolderCompare)` 的会话页级命令。
//! 未命中放行到页面活动控件/表格。启动时不建、不预先登记。

use std::cell::RefCell;
use std::rc::Rc;

use pc_core::command::{CommandId, MenuPage};

use crate::commands::{page_bindings, CommandRow, PageReceiver, ShortcutBinding};
use crate::shortcuts::PageShortcutReceiver;
use crate::Shell;

/// 文件夹比较页的页级快捷键登记表（第二站）。
#[derive(Debug, Default)]
pub(crate) struct FolderShortcuts {
    entries: RefCell<Vec<ShortcutBinding>>,
}

impl FolderShortcuts {
    pub(crate) fn register(&self, rows: &[CommandRow]) {
        *self.entries.borrow_mut() = page_bindings(rows, MenuPage::FolderCompare);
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

impl Shell {
    /// 当前活动**文件夹会话**自己的水槽（每个文件夹比较页一份，挂在各自的 `CompareDoc`；
    /// 多条文件夹会话间切换会换水槽实例，互不串键）。没有活动文件夹页返回 `None`。
    pub(crate) fn folder_shortcut_channel(&mut self) -> Option<Rc<PageReceiver>> {
        let doc = self.active_doc_mut()?;
        if doc.kind != pc_core::command::ModuleKind::Folder {
            return None;
        }
        Some(doc.folder_controller_mut()?.shortcut_receiver())
    }
}

impl PageShortcutReceiver<CommandId, CommandRow> for FolderShortcuts {
    fn page_key(&self, binding: &str) -> Option<CommandId> {
        self.on_key(binding)
    }

    fn reload(&self, rows: &[CommandRow]) {
        self.register(rows);
    }
}

#[cfg(test)]
mod tests {
    use super::FolderShortcuts;
    use crate::commands::CommandTable;
    use pc_core::command::CommandId;
    use std::collections::BTreeMap;

    #[test]
    fn folder_page_registry_holds_only_folder_page_shortcuts() {
        let s = FolderShortcuts::default();
        s.register(CommandTable::build(&BTreeMap::new()).rows());
        assert_eq!(s.on_key("ctrl-c"), Some(CommandId::CopyItems));
        assert_eq!(s.on_key("ctrl-x"), Some(CommandId::CutItems));
        assert_eq!(s.on_key("ctrl-v"), Some(CommandId::PasteItems));
        assert_eq!(s.on_key("ctrl-shift-left"), Some(CommandId::CopyToLeft));
        assert_eq!(s.on_key("ctrl-shift-right"), Some(CommandId::CopyToRight));
        assert_eq!(s.on_key("f5"), Some(CommandId::RefreshTree));
        assert_eq!(s.on_key("f2"), Some(CommandId::RenameItem));
        assert_eq!(s.on_key("ctrl-f"), Some(CommandId::FindFile));
        assert_eq!(s.on_key("f7"), Some(CommandId::NextDifference));
        // 删除条目：主键 Ctrl+D，系统默认 Delete 也生效（Hidden 不上提示）。
        assert_eq!(s.on_key("ctrl-d"), Some(CommandId::DeleteItems));
        assert_eq!(s.on_key("delete"), Some(CommandId::DeleteItems));
        // Ctrl+Z 在文件夹页是「撤销上一步文件操作」（只撤一步）；文本页独有键不在文件夹页二站。
        assert_eq!(s.on_key("ctrl-z"), Some(CommandId::UndoFileOp));
        assert_eq!(s.on_key("ctrl-g"), None);
    }

    /// 文件夹页可多开：每条文件夹会话（各自的 CompareDoc）持有自己的二站管理器，
    /// 水槽实例不同 → 切会话时第一站会跟着换槽，不会串到上一条会话的表。
    #[test]
    fn each_folder_session_owns_a_distinct_manager() {
        use crate::commands::PageReceiver;
        use crate::compare::CompareDoc;
        use pc_core::command::ModuleKind;
        use std::rc::Rc;

        let mut a = CompareDoc::new(ModuleKind::Folder);
        let mut b = CompareDoc::new(ModuleKind::Folder);
        let sa = a.folder_controller_mut().unwrap().shortcuts();
        let sb = b.folder_controller_mut().unwrap().shortcuts();
        assert!(!Rc::ptr_eq(&sa, &sb));
        let ra: Rc<PageReceiver> = sa.receiver();
        let rb: Rc<PageReceiver> = sb.receiver();
        assert!(!Rc::ptr_eq(&ra, &rb));
        // 文本会话不建文件夹控制器，不占文件夹页管理器
        let t = CompareDoc::new(ModuleKind::Text);
        assert!(t.folder_controller().is_none());
    }
}
