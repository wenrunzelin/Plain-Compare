//! **软件级快捷键管理器（第一站；2026-12-20 泛型化）**：
//!
//! 整个软件一份，只管到"页级"这条水道：
//! - 启动时从命令表抽出**应用级**快捷键登记（`Station::App`），由应用层转换为
//!   [`ShortcutBinding<Id>`] 后交给 [`AppShortcutManager::load_bindings`]；
//! - 第二站（页级管理器）归各页自己的代码：文本页在 `text/view/shortcuts.rs` /
//!   `TextPage`，文件夹页在 `folder/shortcuts.rs`，会话管理页在
//!   `session/home/shortcuts.rs`。它们实现 [`PageShortcutReceiver<Id, Row>`]，但
//!   **不预先挂在这里**：哪一页成为活动页，哪一页的代码才把自己的二站句柄交上来
//!   （`enter_page(page, receiver)`），**同一时刻槽里最多一页**，换页即替换、旧页自动摘掉；
//!   非页面的界面（地基自检）调 `leave_page()` 摘空；
//! - 分发**只按活动页身份**：第一站没中 → 交给槽里那一个水槽；**不按快捷键在各页
//!   之间查表、不广播、也不假设不同页的键位互不相同**。就算主页将来也登记
//!   `Ctrl+C`，文件夹页也登记 `Ctrl+C`，谁活动谁接管，不会打架；
//! - 活动页水槽也没接 → 返回 `None`，调用方**不拦**，事件沿 gpui 焦点分发流到当前
//!   活动控件（第三站）。
//!
//! 本模块**不认识具体命令类型**：`Id`（命令标识）、`Page`（页枚举）、`Row`（命令行）
//! 都由应用层实例化（`app/commands.rs` 的 `ShortcutManager` / `PageReceiver`），
//! 基座只提供通用机制。`impl Shell` 的接线在 `app/shell_shortcuts.rs`。

use std::rc::Rc;

/// 一条快捷键登记（按键串 → 命令标识）。管理器只存这份数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShortcutBinding<Id> {
    pub binding: String,
    pub id: Id,
}

/// **页级快捷键水槽（第二站接口）**：由各活动页自己的页级管理器实现。
pub(crate) trait PageShortcutReceiver<Id: Copy + 'static, Row> {
    /// 本页的页级登记有没有处理这个键；命中返回命令给壳层执行，`None` = 放行到控件。
    fn page_key(&self, binding: &str) -> Option<Id>;
    /// 改键位后重装本页登记（各页按自己的页面作用域过滤）。
    fn reload(&self, rows: &[Row]);
}

/// 当前活动页的页级水槽（一页一份；换页整体替换）。
struct ActivePageChannel<Id: Copy + 'static, Page: Copy + Eq + 'static, Row> {
    page: Page,
    receiver: Rc<dyn PageShortcutReceiver<Id, Row>>,
}

/// **软件级全局快捷键管理器（第一站）**：应用级登记 + 当前活动页的唯一页级水槽。
pub(crate) struct AppShortcutManager<Id: Copy + 'static, Page: Copy + Eq + 'static, Row> {
    app_entries: Vec<ShortcutBinding<Id>>,
    /// 当前活动页交上来的页级水槽。**同一时刻最多一个页面**：没有活动页登记时为 `None`。
    active: Option<ActivePageChannel<Id, Page, Row>>,
}

impl<Id: Copy + 'static, Page: Copy + Eq + 'static, Row> std::fmt::Debug
    for AppShortcutManager<Id, Page, Row>
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppShortcutManager")
            .field("app_entries", &self.app_entries.len())
            .field("active", &self.active.is_some())
            .finish()
    }
}

impl<Id: Copy + 'static, Page: Copy + Eq + 'static, Row> Default
    for AppShortcutManager<Id, Page, Row>
{
    fn default() -> Self {
        Self::new()
    }
}

impl<Id: Copy + 'static, Page: Copy + Eq + 'static, Row> AppShortcutManager<Id, Page, Row> {
    pub(crate) fn new() -> Self {
        Self {
            app_entries: Vec::new(),
            active: None,
        }
    }

    /// 启动 / 改键位后装载**第一站**（应用级）登记（由应用层按命令表抽出）。
    pub(crate) fn load_bindings(&mut self, bindings: Vec<ShortcutBinding<Id>>) {
        self.app_entries = bindings;
    }

    /// **页面成为活动页时登记它的页级水槽**：由该页自己的代码交上来。
    /// 槽里只有一页——换页即替换（旧页随之摘掉），不做多页并存。
    pub(crate) fn enter_page(
        &mut self,
        page: Page,
        receiver: Rc<dyn PageShortcutReceiver<Id, Row>>,
    ) {
        self.active = Some(ActivePageChannel { page, receiver });
    }

    /// 没有页级水槽的活动界面（如地基自检页）：把当前活动页登记摘掉。
    pub(crate) fn leave_page(&mut self) {
        self.active = None;
    }

    pub(crate) fn active_page(&self) -> Option<Page> {
        self.active.as_ref().map(|a| a.page)
    }

    /// 当前登记的是不是这一页、这一个水槽实例（切同一页下的另一条会话时用它识别变化）。
    pub(crate) fn is_active(
        &self,
        page: Page,
        receiver: &Rc<dyn PageShortcutReceiver<Id, Row>>,
    ) -> bool {
        match &self.active {
            Some(a) => a.page == page && Rc::ptr_eq(&a.receiver, receiver),
            None => false,
        }
    }

    /// 改键位后让当前活动页水槽重装自己的表（未活动的页不留旧表，激活时按新表重建）。
    pub(crate) fn reload_active(&self, rows: &[Row]) {
        if let Some(a) = &self.active {
            a.receiver.reload(rows);
        }
    }

    /// **第一站入口（被动）**：只查应用级登记；没有 → `None`（交活动页水槽）。
    pub(crate) fn on_key(&self, binding: &str) -> Option<Id> {
        self.app_entries
            .iter()
            .find(|e| e.binding == binding)
            .map(|e| e.id)
    }

    /// **第二站入口（被动）**：把按键交给槽里登记的当前活动页水槽；
    /// 没有活动页 / 页级登记没命中 → `None`（放行给控件）。
    pub(crate) fn page_on_key(&self, binding: &str) -> Option<Id> {
        self.active.as_ref()?.receiver.page_key(binding)
    }
}
