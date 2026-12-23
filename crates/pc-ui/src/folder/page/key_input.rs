//! **比较页键盘/焦点分派**（自 compare.rs 纯搬移，E7）：文本输入焦点让位、
//! 页面 `compare_key`、光标移动与 `Ctrl+A` 全选。查找框键（find_box_key/find_step_key）
//! 连同查找壳动作在 `compare/find_ui.rs`。行为不变。
//!
//! 文本页按键（`text_diff_key` 等）在 `text/shell.rs`；这里放两页共用/文件夹页的键路。

use super::*;

impl Shell {
    /// 焦点是不是落在**某个文本输入框**里（地址栏左右两格、查找框）。
    ///
    /// 判据是**焦点句柄**，不是"这一页有没有输入框"：这些框一直在，
    /// 只有真聚焦时才算"在打字"。
    ///
    /// 用途：根节点分派比较页键盘之前先问它一句——在打字时，页面的快捷键
    /// **整类让位**（2026-11-07 搭档实报：在地址栏里按左右键，表格光标行跟着挪；
    /// 改完按回车，那一行又变成选中行——"我一直编辑的是地址栏啊"）。
    ///
    /// **不逐键列举**：光标键现在由控件自己掐断（`input::field_owns_key`），
    /// 这一层兜的是剩下的（`Ctrl+A` 这类"框里不处理、页面会处理"的键），
    /// 以及将来新加的输入框。**加输入框只改这一个函数**。
    pub(crate) fn text_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.text_field_focused(window, cx) || self.text_view_focused(window, cx)
    }

    /// 焦点是不是落在**会自己处理文本编辑键的真实文本框**里
    /// （地址栏左右两格、查找框、行内改名框）——不含文本比较视图。
    ///
    /// 用途：根节点**捕获阶段**的页面快捷键要先问这一句（`shell_shortcuts.rs`），
    /// 否则 `Ctrl+C/X/V` / `Delete` 会被文件夹页快捷键抢走，导致改名框里粘贴名字
    /// 变成粘贴文件条目（2026-12-23 搭档实报）。
    pub(crate) fn text_field_focused(&self, window: &Window, cx: &App) -> bool {
        let addr = self.active_doc().is_some_and(|doc| {
            doc.addr_inputs
                .iter()
                .flatten()
                .any(|inp| inp.read(cx).focus_handle().is_focused(window))
        });
        // 行内重命名框也算：它在表格里打字时，方向键与 Ctrl+A 一样不该动表格。
        let renaming = self.rename_edit().is_some_and(|e| {
            e.field.read(cx).focus_handle().is_focused(window)
        });
        addr || renaming
            || self
                .chrome()
                .and_then(|c| c.find_box.as_ref())
                .is_some_and(|f| f.read(cx).focus_handle().is_focused(window))
    }

    /// 键盘上下移动**光标**（旧栈口径：选中不动）。
    ///
    /// 返回新行号，调用方据此滚进视野（`uniform_list` 的句柄在调用点手上）。
    /// 比较页的键盘分发（旧栈 `DoGridKeyDown`）：方向键移光标、`Ctrl+A` 全选本侧，
    /// 以及查找框的回车与 Esc。
    ///
    /// **必须由根节点调用**（`lib.rs` 的 `Render`）。为什么不在页面上挂监听：
    /// gpui 的 `dispatch_path` 只从**持有焦点的元素**往上走，而焦点落在根元素上
    /// （`track_focus` 在根），挂在页面子元素上的 `on_key_down` 根本不在路径里 ——
    /// 表现就是"按了没反应"（2026-11-05 实报：↑↓ 不动、`Ctrl+A` 无效）。
    ///
    /// 返回 `true` = 已消费，调用方不要再处理这个键。
    pub(crate) fn compare_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let key = ev.keystroke.key.as_str();
        // 打点：`PC_TRACE=1` 时能看到"键到底有没有走到这里、名字是什么"。
        // 这次两个 bug 的第一层排查就卡在"事件到没到"，有这一行不用再猜。
        crate::trace::mark(format!("key: {key} ctrl={}", ev.keystroke.modifiers.control));

        // 查找框的提交/取消不在这里：那是"框自己的键"，由 `find_box_key` 先分派，
        // 判据是查找条开着（而不是焦点在不在框里）。

        let page = self.menu_page();
        // 表格光标/确认/全选这一组**只属于文件夹比较页**（二站页面态键）。
        // 文本页的同类键由 `TextView` 第三站自己接（方向/回车/Ctrl+A 是编辑动作），
        // 焦点不在文本视图时也不能跑到文件夹页的表格动作上去。
        if page == pc_core::command::MenuPage::FolderCompare {
            // ← / → = 光标行在**同一行**换到另一侧：光标行只亮目标侧，
            // 所以切侧 = 换目标侧（行的位置不动）。
            if key == "left" || key == "right" {
                let side = if key == "left" {
                    crate::selection::SelSide::Left
                } else {
                    crate::selection::SelSide::Right
                };
                self.switch_cursor_side(side, cx);
                cx.stop_propagation();
                return true;
            }

            // 回车 = **确认光标行**（搭档 2026-11-05 定）：
            // 光标过去只表示"我在这一行"，按回车才把这一行变成选中行；
            // 若它**已经是选中行的目录**，回车改读作"展开 / 折叠此目录"。
            // 不跟手的理由：每移一行就改选中，等于每按一次方向键都动一次选中集，
            // 十万行上那是白花钱；而且用户滑过去看几行就把选中带跑了。
            if key == "enter" {
                self.confirm_cursor_row(cx);
                cx.stop_propagation();
                return true;
            }

            if ev.keystroke.modifiers.control && key.eq_ignore_ascii_case("a") {
                self.select_all_rows(cx);
                cx.stop_propagation();
                return true;
            }

            let delta = match key {
                "up" => Some(-1),
                "down" => Some(1),
                _ => None,
            };
            if let Some(d) = delta {
                self.move_cursor(d, cx);
                cx.stop_propagation();
                return true;
            }
        }

        // 其余带键位的命令（F5 刷新 / F7 差异 / F3 查找下一个 / Ctrl+F 查找…）：
        // 把这次按键拼成与命令表**同一个格式**（`Keystroke::unparse`），命中就执行。
        //
        // 这一段是"命令表里写了键、按下去没反应"的唯一防线。此前这些键只写进了
        // 命令表和 gpui 的 `KeyBinding`，而 gpui 只对 `actions!` 里**声明过 action**
        // 的命令生效——那张 action 表只有十来条（过滤、交换、会话那些），于是
        // F5 / F7 / F3 / Ctrl+F 全都按不动（2026-11-05 搭档实报"Ctrl+F 弹不出查找框"）。
        // 与其为每条命令补一个空 action，不如在这里按 binding 直接对表：加命令不用改两处。
        let binding = ev.keystroke.unparse();
        let hit = self.commands.hit_for(&binding, page);
        if let Some(id) = hit {
            self.dispatch(id, cx);
            cx.stop_propagation();
            return true;
        }
        false
    }

    pub(crate) fn move_cursor(&mut self, delta: i32, cx: &mut Context<Self>) -> Option<usize> {
        let (at, msg) = {
            let doc = self.active_doc_mut()?;
            let rows_len = doc.rows.len();
            // M1：光标移动判定归视图模型。
            let at = doc.view_mut().move_cursor(delta);
            let cursor_rel = at.and_then(|i| doc.rows.get(i).map(|r| r.rel_path.clone()));
            (
                at,
                format!(
                    "move_cursor delta={delta} rows={rows_len} at={at:?} cursor={cursor_rel:?}"
                ),
            )
        };
        crate::trace::mark(msg);
        // 光标移出视野时跟着滚：光标行是"我现在在哪"的指示，看不见就等于丢了。
        // 与跳转共用 `scroll_row_into_view`（已经是可见行就不动）。
        if let Some(i) = at {
            self.scroll_row_into_view(i);
            cx.notify();
        }
        at
    }

    /// `Ctrl+A`：全选**目标侧**的**可见行**——行级地基，不是算法选择。
    ///
    /// 三条别处会踩的差别（详见 `Selection::select_all_side`）：候选是 `doc.rows`
    /// 这串可见行（折叠在目录里的不选）、**目录行也选**、展开集一个字不动。
    /// 要"只选文件 + 把目录摊开"是右键那三项，走 `select_algorithmic`。
    pub(crate) fn select_all_rows(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        doc.view_mut().select_all_visible();
        cx.notify();
    }

}
