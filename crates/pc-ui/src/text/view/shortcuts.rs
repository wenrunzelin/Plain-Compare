//! **文本比较页的页级快捷键管理器（第二站；2026-12-16 定）**：
//! 放在视图页级控制器 `TextPage` 里（`TextPage::shortcuts` / `TextPage::page_shortcut`），
//! 本模块只放页级登记表的装载与命中逻辑。
//!
//! - 只登记**文本比较页**的 `Station::SessionPage` 命令（`active_on(TextCompare)`）；
//! - 页激活/改键位时由 `TextPage::register_shortcuts` 装载一次（静态表），
//!   按键路径上只在本页表里查，不判页、不碰别的页面登记；
//! - 命中返回命令给壳层执行（`TextPage` 无 gpui，不直接驱动界面）；
//!   未命中返回 `None` —— 水道放行，交给视图内部继续往下到各元素（`TextView` 编辑键等）。
//!
//! 页管理器通过 [`PageShortcutReceiver`] 向软件级管理器登记自己：
//! 增长/删除页面类型时，只需增删本页模块与它自己的登记，不改公共管理器和别的页面。

use std::cell::RefCell;
use std::rc::Rc;

use pc_core::command::{CommandId, MenuPage};

use crate::commands::{page_bindings, CommandRow, PageReceiver, ShortcutBinding};
use crate::shortcuts::PageShortcutReceiver;

/// 文本比较页的页级快捷键登记表（第二站）。
#[derive(Debug, Default)]
pub(crate) struct TextShortcuts {
    entries: RefCell<Vec<ShortcutBinding>>,
}

impl TextShortcuts {
    /// 装载本页登记：只收 `active_on(TextCompare)` 的会话页级命令。
    pub(crate) fn register(&self, rows: &[CommandRow]) {
        *self.entries.borrow_mut() = page_bindings(rows, MenuPage::TextCompare);
    }

    /// 页级登记命中哪条命令；`None` = 本页没有处理这个键的功能（放行到控件）。
    pub(crate) fn on_key(&self, binding: &str) -> Option<CommandId> {
        self.entries
            .borrow()
            .iter()
            .find(|e| e.binding == binding)
            .map(|e| e.id)
    }

    pub(crate) fn receiver(self: &Rc<Self>) -> Rc<PageReceiver> {
        self.clone()
    }
}

impl PageShortcutReceiver<CommandId, CommandRow> for TextShortcuts {
    fn page_key(&self, binding: &str) -> Option<CommandId> {
        self.on_key(binding)
    }

    fn reload(&self, rows: &[CommandRow]) {
        self.register(rows);
    }
}

impl super::page::TextPage {
    /// 页级快捷键登记装载（打开视图 / 改键位时由文本页壳层调用）。
    pub(crate) fn register_shortcuts(&mut self, rows: &[CommandRow]) {
        self.shortcuts.register(rows);
    }


    /// 给软件级管理器的登记句柄（`Rc<PageReceiver>`）。
    pub(crate) fn shortcut_receiver(&self) -> Rc<PageReceiver> {
        self.shortcuts.receiver()
    }
}

#[cfg(test)]
mod tests {
    use super::TextShortcuts;
    use crate::commands::{CommandTable, PageReceiver};
    use pc_core::command::{CommandId, MenuPage};
    use std::collections::BTreeMap;

    fn rows() -> Vec<crate::commands::CommandRow> {
        CommandTable::build(&BTreeMap::new()).rows().to_vec()
    }

    #[test]
    fn text_page_registry_holds_only_text_page_shortcuts() {
        let s = TextShortcuts::default();
        s.register(&rows());
        // 文本页自己的二站键 + 两页共用键 + 文本编辑/复制方向键
        assert_eq!(s.on_key("ctrl-z"), Some(CommandId::TextUndo));
        assert_eq!(s.on_key("ctrl-y"), Some(CommandId::TextRedo));
        assert_eq!(s.on_key("ctrl-g"), Some(CommandId::TextGoto));
        assert_eq!(s.on_key("ctrl-f"), Some(CommandId::FindFile));
        assert_eq!(s.on_key("f3"), Some(CommandId::FindNext));
        assert_eq!(s.on_key("shift-f3"), Some(CommandId::FindPrev));
        assert_eq!(s.on_key("f7"), Some(CommandId::NextDifference));
        assert_eq!(s.on_key("shift-f7"), Some(CommandId::PrevDifference));
        assert_eq!(s.on_key("ctrl-s"), Some(CommandId::TextSave));
        // 编辑菜单其余项：剪切/复制/粘贴/删除、复制到对侧（均只在文本页表里）
        assert_eq!(s.on_key("ctrl-x"), Some(CommandId::TextCut));
        assert_eq!(s.on_key("ctrl-c"), Some(CommandId::TextCopy));
        assert_eq!(s.on_key("ctrl-v"), Some(CommandId::TextPaste));
        assert_eq!(s.on_key("delete"), Some(CommandId::TextDelete));
        assert_eq!(s.on_key("ctrl-d"), Some(CommandId::TextDelete), "删除主键 Ctrl+D 与固定附加键 Delete 都命中");
        assert_eq!(s.on_key("ctrl-shift-right"), Some(CommandId::TextCopyToRight));
        assert_eq!(s.on_key("ctrl-shift-left"), Some(CommandId::TextCopyToLeft));
        // 文件夹页独有键：文本页表里没有
        for k in ["ctrl-shift-e", "f5", "f2"] {
            assert_eq!(s.on_key(k), None, "{k} 不该在文本页二站命中");
        }
        // 三站编辑键（移动/退格/Tab/Enter/Ctrl+A 等）也不在二站，放行给 TextView 控件层
        for k in ["ctrl-a", "left", "right", "backspace", "tab", "shift-tab", "enter", "ctrl-enter"] {
            assert_eq!(s.on_key(k), None, "{k} 该流到控件");
        }
        // receiver 与内表同口径；reload 重装
        let r: std::rc::Rc<PageReceiver> = std::rc::Rc::new(TextShortcuts::default());
        r.reload(&rows());
        assert_eq!(r.page_key("ctrl-z"), Some(CommandId::TextUndo));
        assert_eq!(r.page_key("f5"), None);
        let _ = MenuPage::TextCompare;
    }
}
