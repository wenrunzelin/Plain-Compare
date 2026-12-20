//! **Shell 杂项操作**（自 `lib.rs` 外移，E7）：拖放文件落盘入口、失焦回焦、浮层收拢、
//! 无障碍树构建。

use crate::*;

impl Shell {
    /// 当前会话换了文件/路径之后重建内容：
    /// - 文本会话 → 重开文本视图 `reload_text_now`（清旧对齐/缓冲/撤销栈，按新路径读盘）；
    /// - 文件夹会话 → `start_scan` 重新扫描建树。
    ///
    /// **绝不能对文本会话调 `start_scan`**：那会把文本会话当文件夹比（走文件对树 +
    /// 表格投影），旧文本视图还挂着旧对齐，状态被搅坏，界面里点地址栏「浏览…」换文件会崩。
    pub(crate) fn refresh_after_paths_changed(&mut self, cx: &mut Context<Self>) {
        match self.active_doc().map(|d| d.kind()) {
            Some(pc_core::command::ModuleKind::Text) => self.reload_text_now(cx),
            _ => self.start_scan(cx),
        }
    }

    pub(crate) fn on_files_dropped(&mut self, paths: &[std::path::PathBuf], cx: &mut Context<Self>) {
        let rec = DropRecord::from_paths(WINDOW_DROP_TARGET, paths);
        // 带上文件名叫"拖的是不是我要的那个"当场可判——只报个数还得再猜。
        // 只记文件名不记路径：日志经常被贴进对话，全路径会带出用户目录结构。
        self.emit(
            LogEvent::new(SRC_DROP, Actor::User, Level::Info, "files-dropped").with_detail(format!(
                "target={} payload={} count={} sample={}",
                rec.target,
                rec.kind.key(),
                rec.count,
                rec.sample.as_deref().unwrap_or("-")
            )),
        );
        self.last_drop = Some(rec);
        self.accept_compare_paths(paths, cx);
    }

    pub(crate) fn accept_compare_paths(&mut self, paths: &[std::path::PathBuf], cx: &mut Context<Self>) {
        if paths.len() != 2 {
            return;
        }
        let text = |p: &std::path::PathBuf| p.to_string_lossy().to_string();
        let (a, b) = (text(&paths[0]), text(&paths[1]));

        // 类型由**拖进来的东西**决定，不由当前页面决定。
        //
        // 两个文件也走文件夹比较页（04-§9.6「合成行」）：一行、地址栏是两条完整路径、
        // 右键能直接进精确比较。文本比较页（P10）没建起来之前，把它送去那边
        // 等于"点了没反应"——而文本比较以后是**显式入口**，不靠类型猜。
        if self.dump_mode {
            let kind = match (self.fs.is_dir(&a), self.fs.is_dir(&b)) {
                (Some(true), Some(true)) => ModuleKind::Folder,
                (Some(false), Some(false)) => ModuleKind::Folder,
                _ => {
                    self.show_prompt(PromptRequest::message(
                        keys::DROP_MISMATCH_TITLE,
                        keys::DROP_MISMATCH_BODY,
                    ), cx);
                    return;
                }
            };
            self.open_or_activate(kind, a, b, cx);
            return;
        }
        // UI 模式：文件类型探测（is_dir）放后台线程，回来再开/提示。
        let fs = self.fs.clone();
        let (a_bg, b_bg) = (a.clone(), b.clone());
        let task = cx.background_executor().spawn(async move {
            match (fs.is_dir(&a_bg), fs.is_dir(&b_bg)) {
                (Some(true), Some(true)) => Some(ModuleKind::Folder),
                (Some(false), Some(false)) => Some(ModuleKind::Folder),
                _ => None,
            }
        });
        cx.spawn(async move |this, cx| {
            let kind = task.await;
            let _ = this.update(cx, |shell, cx| match kind {
                Some(kind) => shell.open_or_activate(kind, a, b, cx),
                None => shell.show_prompt(
                    PromptRequest::message(keys::DROP_MISMATCH_TITLE, keys::DROP_MISMATCH_BODY),
                    cx,
                ),
            });
        })
        .detach();
    }

    pub(crate) fn refocus_after_reject(&mut self, window: &mut Window, _cx: &mut Context<Self>) {
        let Some(handle) = self.reject_refocus.take() else {
            return;
        };
        window.focus(&handle);
    }

    /// 三处共用的浮层收口。返回"收掉了东西没有"（调用方据此决定要不要重绘）。
    ///
    /// 分层顺序（轻 → 深）：菜单 / 工具栏下拉 / 地址栏 MRU / 表格右键 / 标签右键 /
    /// 会话树右键 / 提示框。提示框在最深——它是模态，`Esc` 该最后才轮到它。
    pub(crate) fn dismiss_overlays(
        &mut self,
        how: DismissLayer,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if how == DismissLayer::Top {
            if self.menu_open.is_some() || self.submenu.is_some() {
                self.close_menu();
                return true;
            }
            if self.filter_flyout_open() {
                self.close_filter_flyout();
                return true;
            }
            if self.addr_menu().is_some() {
                self.close_addr_menu();
                return true;
            }
            if self.mru_flyout().is_some() {
                self.close_mru_flyout();
                return true;
            }
            if self.take_ctx_menu() {
                return true;
            }
            if self.session_chrome.take_tab_menu().is_some() {
                return true;
            }
            if self.session.take_view_menu() {
                return true;
            }
            // 复制对话框开着时 Esc = 关它（执行中则由窗口 `Drop` 立取消旗）。
            // 排在提示框之前：两者不会同时存在，但先问复制更符合直觉。
            if self.close_copy_window(cx) {
                return true;
            }
            // 对齐类的对话框（粘贴 / 删除）同理：执行中由窗口 `Drop` 立取消旗。
            if self.close_align_window(cx) {
                return true;
            }
            // 精确比较窗：它不执行任何操作，Esc 就是"看完了"。
            if self.close_exact_window(cx) {
                return true;
            }
            if self.prompt.is_some() {
                // 提示已经是独立模态窗（自己处理 Esc），这里是"系统级模态没建起来"
                // 时的兜底：主窗还能收到键，就别让提示挂在那儿。
                self.close_prompt_window(cx);
                return true;
            }
            return false;
        }

        // 点别处：这三个的挡板盖不到菜单栏与状态栏，靠根节点兜底。
        //   注意**不能**把工具栏下拉 / MRU 放进来：点开它们的那一下本身就会冒泡到根，
        //   在这里收掉等于"点了打不开"。
        let mut any = false;
        if self.session.take_view_menu() {
            any = true;
        }
        if self.take_ctx_menu() {
            any = true;
        }
        if self.session_chrome.take_tab_menu().is_some() {
            any = true;
        }
        if how == DismissLayer::Deactivate {
            // 失活是更狠的一档：连"自带整窗挡板"的也收（指针在别的窗口上，
            // 挡板永远等不到那一下鼠标）。提示框除外——切回来还要接着回答。
            if self.menu_open.is_some() || self.submenu.is_some() {
                self.close_menu();
                any = true;
            }
            if self.filter_flyout_open() {
                self.close_filter_flyout();
                any = true;
            }
            if self.mru_flyout().is_some() {
                self.close_mru_flyout();
                any = true;
            }
        }
        any
    }

    pub(crate) fn build_access_tree(&self, cx: &App) -> AccessTree {
        let mut list = AccessNode::new("shell.commands", AccessRole::List).with_name(keys::CMD_TITLE);
        for row in self.commands.rows() {
            // 树必须与屏幕上**实际可见**的命令一致：作用域过滤掉的命令不该出现在
            // 读屏顺序里，否则 Tab 会走到一个看不见的按钮上。
            if !ScopeRegistry::allows(cx, self.session.active(), row.id) {
                continue;
            }
            list = list.child(
                AccessNode::new(row.id.key(), AccessRole::Button)
                    .with_name(row.id.name_key())
                    .with_state(AccessState::focusable()),
            );
        }

        AccessTree::new(
            AccessNode::new("shell", AccessRole::Window)
                .with_name(keys::APP_TITLE)
                .child(AccessNode::new("shell.title", AccessRole::Text).with_name(keys::APP_TITLE))
                .child(
                    AccessNode::new("shell.tasks", AccessRole::Group).with_name(keys::TASK_LABEL),
                )
                .child(list)
                .child(
                    AccessNode::new("shell.icons", AccessRole::Group).with_name(keys::ICONS_TITLE),
                ),
        )
    }
}
