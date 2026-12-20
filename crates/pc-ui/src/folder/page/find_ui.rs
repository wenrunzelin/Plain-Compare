//! **查找壳层**（自 compare.rs/key_input.rs 纯搬移，E7）：查找框开关与焦点、提交/步进、
//! 文件夹侧命中导航（run_find）、查找框键（回车/Esc/F3）、几何算式、查找条渲染与 dump。
//! 文本页查找分支在 `text/shell.rs::run_find_text`；数据层在 `view/find.rs`。

use super::*;

/// 查找条的几何（窗口坐标，`find_bar_box` 算一次，渲染与 dump 共用）。
pub(crate) struct FindBarBox {
    pub left: f32,
    pub top: f32,
    pub h: f32,
    pub esc_w: f32,
    pub run_w: f32,
    pub next_w: f32,
    pub prev_w: f32,
    pub input_w: f32,
    pub btn_gap: f32,
}

impl Shell {
    /// 查找条的几何（窗口坐标）。**渲染与 dump 共用这一份算式**。
    ///
    /// 位置只有一处来源：菜单栏最后一颗按钮（「帮助」）的右缘 + 一点间距。
    /// 两条入口（`Ctrl+F` / 菜单「查找文件名…」）都走这里，因此**位置与入口无关**——
    /// 早先是"菜单点下来贴鼠标、键盘走右上角"，同一个框两个位置（2026-11-05 搭档实报）。
    ///
    /// 竖直方向贴着菜单栏那一行：查找条和一级菜单按钮**同高同顶**，
    /// 它占的正是「帮助」右边那片空白（不再压工具栏，也不用往下找）。
    pub(crate) fn find_bar_box(
        &self,
        theme: Theme,
        metrics: crate::Metrics,
        win_w: f32,
    ) -> FindBarBox {
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();
        let pad_x = small * 0.6;
        let btn_gap = small * 0.4;
        let width_of = |label: String| crate::toolbar::text_width(&label, small) + pad_x * 2.0;

        let run_w = width_of(self.i18n.t(keys::FIND_RUN).to_string());
        let next_w = width_of(self.i18n.t(keys::FIND_NEXT).to_string());
        let prev_w = width_of(self.i18n.t(keys::FIND_PREV).to_string());

        // 量不到（首帧，还没画过菜单栏）用"窗口中间偏右"兜底：只影响一帧，
        // 但必须给个数——回退到 0 会让框闪一下再跳到右边。
        let (anchor_left, tab_top, tab_h) = match self.menu_tab_bounds.last() {
            Some((left, w, top, bottom)) => {
                (left + w + gap * 2.0, *top, (bottom - top).max(small * 2.0))
            }
            None => (win_w * 0.45, small * 0.35, small * 2.2),
        };

        // 高度按**内容**定：输入框自带内边距，比菜单按钮略高一点。
        // 取两者的大者，再竖直居中回菜单那一行 —— 否则输入框上下各溢出一两像素，
        // 看上去像没对齐。
        let input_h = crate::input::TextField::single_line_height(self.content_size, metrics);
        let h = tab_h.max(input_h);
        // 竖直居中回菜单那一行；夹一道 `>= 0`：输入框比菜单按钮高一点点
        // （半个像素级），不夹的话会顶到窗口外，最上面那几像素被裁掉。
        let top = (tab_top + (tab_h - h) * 0.5).max(0.0);

        // 关闭按钮是**方**的（叉叉不是字，不需要左右留白）：边长就取一行高。
        let esc_w = h;

        let fixed = esc_w + run_w + next_w + prev_w + btn_gap * 4.0;
        let margin = small * 0.6;
        let avail = (win_w - anchor_left - margin).max(small * 10.0);
        // 输入框吃剩下的宽度，但**不许无限长**：一路顶到窗口右缘会把查找条变成
        // 一条横贯全屏的带子，按钮离输入框越来越远。上限 24 个字宽够放一整个文件名。
        let input_w = (avail - fixed).clamp(small * 7.0, small * 24.0);
        let total = fixed + input_w;
        // 窗口窄到排不下时整体左移，别让「上一个」被裁到窗口外。
        let left = anchor_left.min((win_w - total - margin).max(0.0));

        FindBarBox {
            left,
            top,
            h,
            esc_w,
            run_w,
            next_w,
            prev_w,
            input_w,
            btn_gap,
        }
    }

    /// 查找条（Ctrl+F / 菜单「查找文件名…」）。
    ///
    /// 从左到右：**叉**（收起，自绘）、输入框、`查找`（回车）、`下一个`（F3）、`上一个`（Shift+F3）。
    /// 按钮做的事与键盘上的键**同一个函数**（`close_find` / `find_submit` / `find_step`），
    /// 不另写一份 —— 两套实现的下一步就是"按钮能点、键不灵"。
    ///
    /// **开出来就把焦点放进输入框**（`open_find` 记一笔，`sync_find_focus` 在下一帧设）。
    /// 命令入口拿不到 window，所以只能走"下一帧"这条——见 `sync_find_focus` 的注记。
    pub(crate) fn find_overlay(
        &self,
        theme: Theme,
        metrics: crate::Metrics,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let field = self.chrome()?.find_box.as_ref()?;
        let small = theme.font_size(FontRole::Small);
        let win_w = f32::from(window.viewport_size().width);
        let geo = self.find_bar_box(theme, metrics, win_w);

        // 按钮外观只写一次：边框、圆角、底色、字色，四处共用（内容各自加）。
        let button = || {
            div()
                .flex_none()
                .h_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .rounded(px(3.0))
                .bg(rgb(theme.color(Role::SurfaceRaised)))
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextPrimary)))
        };

        // 关闭按钮：**自绘的叉**，不是 `×` 字符、也不写 "Esc"。
        // 写 "Esc" 会和键盘上的 Esc 混成两件事（搭档 2026-11-05：有歧义），
        // 而 `×` 字形在哪个字体里居中、多粗都不一定 —— 画两条斜线最稳。
        let esc = button()
            .w(px(geo.esc_w))
            .child(crate::paint::cross(
                theme.color(Role::TextSecondary),
                small * 0.62,
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(
                    |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                        this.close_find(cx);
                    },
                ),
            );
        let run = button()
            .w(px(geo.run_w))
            .child(self.i18n.t(keys::FIND_RUN).to_string())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(
                    |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                        this.find_submit(cx);
                    },
                ),
            );
        let next = button()
            .w(px(geo.next_w))
            .child(self.i18n.t(keys::FIND_NEXT).to_string())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(
                    |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                        this.find_step(false, cx);
                    },
                ),
            );
        let prev = button()
            .w(px(geo.prev_w))
            .child(self.i18n.t(keys::FIND_PREV).to_string())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(
                    |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                        this.find_step(true, cx);
                    },
                ),
            );

        Some(
            deferred(
                div()
                    .absolute()
                    .left(px(geo.left))
                    .top(px(geo.top))
                    .h(px(geo.h))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(geo.btn_gap))
                    .child(esc)
                    .child(
                        // 输入框自己会 `flex_1`，外面这层固定宽度就是它的可用宽度。
                        div()
                            .flex_none()
                            .w(px(geo.input_w))
                            .flex()
                            .flex_row()
                            .items_center()
                            .child(field.clone()),
                    )
                    .child(run)
                    .child(next)
                    .child(prev),
            )
            .with_priority(19)
            .into_any_element(),
        )
    }

    /// dump：查找条的落点与按钮清单。
    ///
    /// 为什么必须报：查找条是自绘的，判据点不到"第 4 个按钮"，也读不到它画在哪。
    /// 这里把**渲染用的同一份几何**报出来，判据才能断言"位置在帮助按钮右边"、
    /// "两条入口同一个位置"、"从左到右五个元素"。
    pub(crate) fn dump_find_bar(&self) -> serde_json::Value {
        let theme = self.theme;
        let metrics = self.metrics;
        let geo = self.find_bar_box(theme, metrics, self.state.window.width as f32);
        let binding = |id: pc_core::command::CommandId| {
            self.commands
                .rows()
                .iter()
                .find(|r| r.id == id)
                .map(|r| pc_core::command::pretty_binding(&r.binding))
                .unwrap_or_default()
        };
        serde_json::json!({
            "open": self.chrome().is_some_and(|c| c.find_box.is_some()),
            "left": geo.left,
            "top": geo.top,
            "height": geo.h,
            "input_width": geo.input_w,
            // 菜单栏最后一颗按钮的右缘：判据断言"查找条在它右边"的基准。
            "menu_right": self
                .menu_tab_bounds
                .last()
                .map(|(l, w, _, _)| l + w)
                .unwrap_or(0.0),
            // 从左到右的顺序（搭档 2026-11-05 定的排列：叉 / 输入框 / 查找 / 下一个 / 上一个）。
            "items": ["close", "input", "run", "next", "prev"],
            "bindings": {
                "run": "enter",
                "next": binding(pc_core::command::CommandId::FindNext),
                "prev": binding(pc_core::command::CommandId::FindPrev),
            },
        })
    }


    /// Ctrl+F：打开查找条（懒建），并预填上次的词。
    ///
    /// **位置与入口无关**：`Ctrl+F` 和菜单「查找文件名…」都落到同一条查找条上
    /// （2026-11-05 搭档定：两处弹出来必须一致，早先一个贴鼠标、一个在右上角）。
    pub(crate) fn open_find(&mut self, cx: &mut Context<Self>) {
        if !self.chrome().is_some_and(|c| c.find_box.is_some()) {
            let theme = self.theme;
            let metrics = self.metrics;
            let family = self.content_family.clone();
            let size = self.content_size;
            let placeholder = self.i18n.t(keys::FIND_PLACEHOLDER).to_string();
            let seed = self.find_query();
            let field = cx.new(|cx| {
                let mut f = crate::input::TextField::new(
                    theme,
                    metrics,
                    family,
                    size,
                    // 宽度交给外面那层容器定：查找条的输入框要跟着窗口宽走，
                    // 在这里写死一个像素值，缩放窗口之后框和按钮就会错位。
                    None,
                    cx,
                );
                f = f.placeholder(placeholder);
                if !seed.is_empty() {
                    f.set_text(seed, cx);
                }
                f
            });
            if let Some(ch) = self.chrome_mut() {
                ch.find_box = Some(field);
            }
        }
        // 开框就把焦点给输入框：开查找框的目的就是"打字"，
        // 让用户再点一次鼠标才输得上，等于每次查找多一步
        // （2026-11-11 搭档实报）。真正设焦点在 `sync_find_focus` 里。
        self.set_find_focus_pending(true);
        cx.notify();
    }

    /// 再按一次 `Ctrl+F`（或菜单同一项）＝收起。
    ///
    /// 只给**命令入口**用：输入框里按 Ctrl+F 与在表格上按是同一件事，
    /// 所以这里必须是"开/关"，不然用户按两下就得靠鼠标去点叉。
    pub(crate) fn toggle_find(&mut self, cx: &mut Context<Self>) {
        if self.chrome().is_some_and(|c| c.find_box.is_some()) {
            self.close_find(cx);
        } else {
            self.open_find(cx);
        }
    }

    /// 收起查找条（叉按钮 / `Esc` 键共用这一个动作）。
    pub(crate) fn close_find(&mut self, cx: &mut Context<Self>) {
        // 收起就把正文里的命中高亮一起清掉：留着的话"关掉查找框，字还是黄的"，
        // 看不出那是上一次查找的残留。
        self.text_close_find(cx);
        if self.chrome_mut().and_then(|c| c.find_box.take()).is_some() {
            // 标记一并作废：收了框还留着"待设焦点"，下一次开框会先抢一次旧句柄。
            self.set_find_focus_pending(false);
            cx.notify();
        }
    }

    /// 查找框刚开出来：把焦点推进去。
    ///
    /// **必须推到下一帧**（`cx.defer_in`）：这一帧里框才刚 `cx.new` 出来、还没画到树上，
    /// 当场 `window.focus(&handle)` 找不到它，焦点会掉回根元素——表现就是
    /// "框开着，但直接打字没反应，得先点一下"。下一帧框已经在树上了才设得进去。
    pub(crate) fn sync_find_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.find_focus_pending() {
            return;
        }
        let Some(handle) = self
            .chrome()
            .and_then(|c| c.find_box.clone())
            .map(|f| f.read(cx).focus_handle())
        else {
            // 这一帧框已经不在了（刚开就关了）：标记作废，别留到下一次。
            self.set_find_focus_pending(false);
            return;
        };
        self.set_find_focus_pending(false);
        cx.defer_in(window, move |this, window, cx| {
            // 下一帧可能已经关框了，再确认一次"框还在"。
            if this.chrome().is_some_and(|c| c.find_box.is_some()) {
                window.focus(&handle);
                cx.notify();
            }
        });
    }

    /// F3 / Shift+F3：按当前查找词前进 / 后退。
    pub(crate) fn find_step(&mut self, backward: bool, cx: &mut Context<Self>) {
        let needle = self.current_find_text(cx);
        if needle.is_empty() {
            // 还没查过：等于「查找文件名…」（04-§5.2）。
            self.open_find(cx);
            return;
        }
        self.run_find(&needle, backward, false, cx);
    }

    /// 回车提交：从第一个命中起（旧栈「从第一项命中起」）。
    pub(crate) fn find_submit(&mut self, cx: &mut Context<Self>) {
        let needle = self.current_find_text(cx);
        if needle.is_empty() {
            return;
        }
        self.run_find(&needle, false, true, cx);
    }

    fn current_find_text(&mut self, cx: &mut Context<Self>) -> String {
        // 读输入框实体留 Shell；"框里有字用框、否则用 find_query" 的判定归视图模型（M4）。
        let boxed = self
            .chrome()
            .and_then(|c| c.find_box.clone())
            .map(|b| b.read(cx).text());
        let Some(doc) = self.active_doc() else {
            return boxed.map(|t| t.trim().to_string()).unwrap_or_default();
        };
        doc.find_text_from(boxed.as_deref())
    }

    /// 真正跑一次查找。`from_first` = 从第一个命中起（回车），否则接着上一次。
    pub(crate) fn run_find(
        &mut self,
        needle: &str,
        backward: bool,
        from_first: bool,
        cx: &mut Context<Self>,
    ) {
        self.set_find_query(needle.to_string());
        if self.run_find_text(needle, backward, from_first, cx) {
            return;
        }
        let step = {
            let Some(doc) = self.active_doc() else {
                return;
            };
            let Some(tree) = doc.tree.snapshot_cloned() else {
                return;
            };
            // M4：命中集取数 / 起点 `from_first` / 环绕 / 空结果归视图模型
            // （与差异导航共用 `step_hits` / `NavStep`）。
            doc.find_step(&tree.root, doc.filter, needle, backward, from_first)
        };
        let Some((rel, kind)) = step.hit else {
            let line = self.i18n.t(keys::LOG_FIND_NONE).to_string();
            let roots = self.active_folder_roots_label();
            self.log_folder_entry_at(&roots, line);
            cx.notify();
            return;
        };
        let prev = self.find_nav_key();
        if let Some(key) = self.jump_to_node(&rel, kind, prev, cx) {
            self.set_find_nav(Some(key));
        }
        if step.wrapped {
            let line = self.i18n.t(keys::LOG_NAV_WRAP).to_string();
            let roots = self.active_folder_roots_label();
            self.log_folder_entry_at(&roots, line);
        }
        cx.notify();
    }


    /// 查找框自己的两个键：回车提交、`Esc` 收起。
    ///
    /// 与"页面的键"分开成两件事（`compare_key` 只管表格）：输入框聚焦时页面整类
    /// 让位，但**框自己的提交/取消**不能被一起让掉。判据是"查找条开着"，
    /// 与 04-§5.2 一致（框开着就算数，焦点在表格上也一样）。
    /// 这一下回车 / Esc 归谁。
    ///
    /// 抽成纯函数：**焦点在判据里造不出来**（要真窗口），而这条规则必须能测。
    /// 规则很简单——查找框拿着焦点就是它的；否则若**另一个输入框**（行号地址框）
    /// 拿着焦点，就让给那个框；两者都没有才归页面（正文里按回车 = 下一处）。
    pub(crate) fn enter_owner(find_focused: bool, other_input_focused: bool) -> Option<&'static str> {
        if find_focused {
            Some("find")
        } else if other_input_focused {
            None
        } else {
            Some("find")
        }
    }

    pub(crate) fn find_box_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.chrome().is_some_and(|c| c.find_box.is_some()) {
            return false;
        }
        // 提示框是模态，压在最上面：它的 `Esc` 不该被查找框截走。
        if self.prompt.is_some() {
            return false;
        }
        // **焦点在行号地址框里时，回车是"跳到这一行"**，不是"下一处查找"。
        // 原来这里不看焦点，只要查找框开着就抢回车——于是"查找框开着且找到目标时，
        // 地址框里按回车永远跳到下一个命中"（2026-11-22 搭档实报）。
        let find_focused = self
            .chrome()
            .and_then(|c| c.find_box.clone())
            .map(|f| f.read(cx).focus_handle().is_focused(window))
            .unwrap_or(false);
        let other_input_focused = self.text_addr_focused(window, cx);
        if Self::enter_owner(find_focused, other_input_focused).is_none() {
            return false;
        }
        match ev.keystroke.key.as_str() {
            "enter" => {
                self.find_submit(cx);
                cx.stop_propagation();
                true
            }
            "escape" => {
                // 与左侧那颗叉同一个动作（按钮只是把这颗键搬到鼠标上）。
                self.close_find(cx);
                cx.stop_propagation();
                true
            }
            _ => false,
        }
    }

    /// `F3` / `Shift+F3`：按当前查找词前进 / 后退。
    ///
    /// 来源：B @ `963cc32` 的 `find_step_key`（按 A 的字段名改了指代：`find_field()` → `find_box`）。
    ///
    /// **不走 `compare_key` 的让位判据**：焦点在查找框里时页面键整类让位
    /// （打字时方向键不该动表格），但 F3 不是"在框里打字的键"，它就是查找动作——
    /// "输完词直接按 F3"是最常见的用法，那时焦点正在框里。让位之后的表现是
    /// "查找框开着时 F3 完全没反应"（2026-11-11 搭档实报）。
    ///
    /// 所以它必须**排在 `!text_input_focused` 那道闸之前**（见 `lib.rs` 的分派顺序），
    /// 而"哪颗键算 F3"仍从命令表查——与 `compare_key` 同一套对表方式，
    /// 用户把 F3 改成别的键，这里跟着改，不用改两处。
    pub(crate) fn find_step_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if !self.chrome().is_some_and(|c| c.find_box.is_some()) {
            return false;
        }
        // 提示框是模态，压在最上面（与 `find_box_key` 同一条理由）。
        if self.prompt.is_some() {
            return false;
        }
        let binding = ev.keystroke.unparse();
        let hit = self.commands.hit_for(&binding, self.menu_page());
        match hit {
            Some(pc_core::command::CommandId::FindNext) => {
                self.find_step(false, cx);
                cx.stop_propagation();
                true
            }
            Some(pc_core::command::CommandId::FindPrev) => {
                self.find_step(true, cx);
                cx.stop_propagation();
                true
            }
            _ => false,
        }
    }

}
