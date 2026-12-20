//! **主视图渲染**（自 `lib.rs` 外移，E7）：`Render for Shell` 一帧的菜单栏/标签栏/地址栏/
//! 工具栏/状态栏与无障碍树装配。

use crate::*;

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 这一帧 Shell 自己（菜单栏/标签栏/地址栏/工具栏/状态栏 + 无障碍树）花了多久。
        // 单独计时是为了回答："卡顿是不是这个 Shell 太大"——它每帧都要重建一遍，
        // 而它**不该**随文件大小变（它不碰行数据）。有这两个数就不用猜。
        let t_shell = crate::trace::on().then(std::time::Instant::now);
        // 文本页刚提交的编辑/撤销/重做先写进会话日志（日志面板本帧就能看到）。
        self.sync_text_edit_log(cx);
        // 页面活动登记：当前活动页如果变了，由该页自己的代码把页级水槽交到
        // 软件级管理器（槽里只留当前这一页；幂等，不是按键时轮询——见 `common/shortcuts.rs`）。
        self.sync_shortcut_page(cx);
        // ⚠ 「按活动页重建 keymap」的实验落点，**已回退**：
        // 在渲染里 `clear_key_bindings` + `bind_keys` 实测无效——
        // 一站（Ctrl+, 选项）与二站（Ctrl+S）都不响，元素级的 Ctrl+F 照旧（不经 keymap）。
        // 记录在 `docs/CONVENTIONS.md`「按页重建 keymap 试过一次，无效」。
        // 行内改名框的焦点：刚建出来的那一帧**请求**焦点，之后失去焦点就**提交**。
        // gpui 0.2.2 没有 `on_blur`，只能在每帧的这一处读一次焦点状态。
        self.sync_rename_focus(window, cx);
        // 两栏**逐行等高**：每帧**先折行、再补高**，同一帧里做完。
        //
        // 以前只在这里补高，折行留给子元素渲染——补高读到的永远是**上一帧**的条数。
        // 滚动一屏之后新滚进来的行还没折，两侧都算不出来，那一帧不补，两栏错开一行，
        // 再滚一下又对上（2026-11-23 搭档实报）。
        // 提示关掉之后该还的焦点，在这里补（提示不在主窗里了，它自己没法设主窗焦点）。
        self.sync_reject_refocus(window, cx);
        // 查找框刚开出来：这一帧把焦点推进去（推到下一帧，理由见那个函数）。
        self.sync_find_focus(window, cx);
        // 每次绘制顺手记一次尺寸。比只靠 bounds 观察者更稳：
        // 尺寸变化几乎必然会带来一次重绘。
        self.capture_bounds(window);

        // 工具栏没画（主页 / 文本页）就把悬停提示清掉：按钮消失时 `on_hover(false)`
        // 不会来，不清就会"带"到下一次进比较页（见 `toolbar` 里点击那段的注记）。
        if !self.showing_compare() {
            self.clear_tip_hover();
        }

        // 窗口标题跟着**当前页**走：比较页带会话名，主页只写程序名。
        //
        // 只看活动会话名是不够的——回主页时会话栈还在（栈里还有那条），
        // 于是主页的标题栏仍写着 `t.txt - Plain Compare`，看着像"还在比较页"
        // （实测踩到）。标题是唯一"永远看得见"的位置，不能报错的页名。
        {
            let base = self.title.to_string();
            let want = match (self.showing_compare(), self.active_name()) {
                (true, Some(name)) => format!("{name} - {base}"),
                _ => base,
            };
            if want != self.window_title {
                window.set_window_title(&want);
                self.window_title = want;
            }
        }

        // 无障碍树跟着这一帧的可见内容重建：它是"屏幕上有哪些控件"的镜像，
        // 不重建就会和界面脱节（命令增删、作用域切换都会变）。
        let t_access = crate::trace::on().then(std::time::Instant::now);
        let tree = self.build_access_tree(cx);
        if let Some(t) = t_access {
            crate::trace::took("shell.access", t);
        }
        self.access = Some(tree);


        let theme = self.theme;
        let metrics = self.metrics;
        let small = theme.font_size(FontRole::Small);
        // 字体族与内容字号：界面族挂在根元素（子元素继承），内容族给表格类控件。
        // 定义在 render 开头——命令列表在 1270 行附近就用到了，放到后面看不见。
        let ui_family = self.ui_family.clone();

        // 菜单栏由命令表生成；选项面板由字段元数据生成。两者都只是"表的视图"。
        let menu_bar = self.menu_bar(cx, theme, metrics, small);

        // 焦点句柄克隆一份：下面要在元素链上 `track_focus`，同时链上还借 `self` 别的字段。
        let focus_handle = self.focus_handle.clone();
        let drop_weak = cx.entity().downgrade();

        let root = div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(ui_family)
            // 根元素兜底字号：**没有显式 `text_size` 的文字一律按正文字号走**。
            // 不兜的话它会掉回 gpui 的窗口默认字号（跟主题无关），
            // 于是"改界面字号"时总有几处字纹丝不动——用户看到的就是"设置没生效"。
            .text_size(px(theme.font_size(FontRole::Body)))
            .items_center()
            // 纵向从顶部开始：菜单栏必须贴顶。用 `justify_center` 的话
            // 整个内容块（含菜单栏）会被压到窗口中间——实测菜单栏飘到标题正上方居中位置。
            // M1 的取舍是"整块内容顶对齐"；M2 由页面自己排版。
            //
            // ⚠ 别在别处改 `.size_full().flex().items_center().justify_center()` 这个组合：
            // 提示浮层的遮罩也是这套写法，第一次就改错了地方（浮层跑到顶上去了）。
            .justify_start()
            // 根层只在"菜单栏与页面之间"留缝：**有标签栏的时候不留**——
            // 标签栏紧贴菜单栏（04-§1.1 的竖排顺序），中间夹一条缝，
            // 标签看着就像独立的一块，还会让人以为"上面还有东西"。
            // 没有标签栏（主页 / 单会话）时照旧留那一格呼吸空间。
            .gap(px(if self.tabs_visible() {
                0.0
            } else {
                metrics.gap.value()
            }))
            .bg(rgb(theme.color(Role::Surface)))
            // 声明本页的 keymap 上下文：与 KeyBinding 的作用域配合，
            // 让"同一个键在不同页面指向不同命令"成为可能。
            //
            // ⚠ `track_focus` 不能省。只调 `key_context` 是不够的：
            // gpui 的 `context_stack()` 是**沿焦点元素往上**收集上下文的，
            // 而 `window.focus(&handle)` 只是把焦点给了一个句柄；
            // 没有元素认领这个句柄时，`focusable_node_id` 查不到，回退到 dispatch tree
            // 的根节点——而那个根节点上没有我们的 `key_context`，于是**栈是空的**，
            // 所有带上下文条件的绑定全部匹配不上。
            // 实测后果：keymap 里三条绑定都在（各 1 条命中），按下去却什么都不发生。
            // Esc 关掉最上面的浮层。先关选项面板，再关提示框——
            // 顺序不能反：面板是模态里更"深"的那一层。
            .on_key_down(cx.listener(
                |this: &mut Shell, ev: &KeyDownEvent, w: &mut Window, cx: &mut Context<Shell>| {
                    // 比较页的键盘（方向键 / Ctrl+A / 查找框回车与 Esc）**在这里分派**：
                    // 焦点只落在根元素上（`track_focus` 在根），gpui 的 `dispatch_path`
                    // 只从持有焦点的元素往上走 —— 挂在页面子元素上的 `on_key_down`
                    // 永远不在路径里，于是方向键与 Ctrl+A 全都不响应（2026-11-05 实报）。
                    // 输入框的顺序：**框自己的提交/取消键**先走（查找框的回车与 Esc），
                    // 然后才是页面键；而在打字时页面键**整类让位**
                    // （见 `Shell::text_input_focused` 的注记）。
                    // 行内改名框：**回车提交 / Esc 放弃**。排在最前——它是最"深"
                    // 的一层输入状态，别的键都该先让路。
                    if this.showing_compare() && this.rename_edit_key(ev, cx) {
                        return;
                    }
                    if this.showing_compare() && this.find_box_key(ev, w, cx) {
                        return;
                    }
                    // F3 / Shift+F3 **排在让位之前**：它不是"在框里打字的键"，
                    // 而是查找动作本身。放在让位之后的话，查找框一开着就没反应
                    // （2026-11-11 搭档实报"F3 失效"）。
                    if this.showing_compare() && this.find_step_key(ev, cx) {
                        return;
                    }
                    // `F7` / `Shift+F7`：与 F3 同一类"动作键"，同样排在让位之前。
                    if this.showing_compare() && this.text_diff_key(ev, cx) {
                        return;
                    }
                    if this.showing_compare()
                        && !this.text_input_focused(w, cx)
                        && this.compare_key(ev, cx)
                    {
                        return;
                    }
                    if ev.keystroke.key != "escape" {
                        return;
                    }
                    // 选项是独立窗口，Esc 由它自己处理。
                    // 收哪一层、先后顺序都在 `dismiss_overlays` 里（只此一份清单）。
                    if this.dismiss_overlays(DismissLayer::Top, w, cx) {
                        cx.notify();
                    }
                },
            ))
            // 左键按下就收「会话树右键菜单」。它长在树那一列里，挡板盖不到内容区
            // （见 `session_tree::tree_menu` 的注释），所以改在这里统一收：
            // 事件从命中元素往根上冒泡，卡片自己的「打开/删除」先执行并置空，
            // 冒到这里已经是 None，不会重复动作。
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(
                    |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                        // 三个右键菜单的挡板都盖不到菜单栏/状态栏，靠根这一层兜底；
                        // 清单同样在 `dismiss_overlays` 里。
                        if this.dismiss_overlays(DismissLayer::Pointer, _w, cx) {
                            cx.notify();
                        }
                    },
                ),
            )
            .key_context(SCOPE_ROOT)
            .track_focus(&focus_handle)
            // **快捷键总闸（capture 阶段，先于焦点元素）**：管理器查一站 → 活动页登记；
            // 没命中就不拦（水继续流到活动控件）。见 `common/shortcuts.rs`。
            .capture_key_down(cx.listener(
                |this: &mut Shell, ev: &KeyDownEvent, w: &mut Window, cx: &mut Context<Shell>| {
                    this.shortcut_capture_key(ev, w, cx);
                },
            ))
            .child(menu_bar)
            // 页面正文。主界面与会话页在这里分家：
            //   · Home / SelfTest 由 `self.page` 决定（非会话页）
            //   · 会话页由会话栈决定（S17 接进来），不走这个 match
            // 正文。早先在这里挂过"鼠标进正文就收菜单"，**撤掉了**：
            // 下拉是 deferred 画在正文之上的兄弟，命中测试并不能保证菜单里的移动不落到
            // 这层上——结果是鼠标在菜单里一动就把菜单收了（二级面板也就永远进不去）。
            .child(if self.page == Page::Home {
                // 主页 / 比较页的分家：**会话在栈里且没被"回主页"按住**时才画比较页。
                // 两个条件都要，缺一个就出毛病：
                // 只看栈 → 点了"返回主界面"还赖在比较页上；
                // 只看标志 → 关掉最后一个会话后停在空的比较页上。
                if self.showing_compare() {
                    self.compare_page(window, cx)
                } else {
                    self.home_page(cx)
                }
            } else {
                self.self_test_page(cx)
            })
            // 三个浮层都挂**根**上：它们的坐标是窗口坐标（鼠标位置 / 视口），
            // 挂在页面里会再叠加"页面顶部到窗口顶部"的偏移（实测偏 47px，
            // 表现为菜单飘到表格中间）。优先级：查找框 19 < 右键菜单 20 < 下拉 21。
            .children(self.find_overlay(theme, metrics, window, cx))
            .children(self.ctx_menu_overlay(theme, metrics, window, cx))
            // 标签右键菜单同理：锚点是"那条标签的左边界 + 标签条下沿"（窗口坐标），
            // 挡板要盖住整窗——点表格、点日志都算"点别处就收"。
            .children(self.tab_menu_overlay(theme, metrics, window, cx))
            .children(self.filter_flyout_overlay(theme, metrics, window, cx))
            // 行号地址旁那颗「左 / 右」：同样是窗口坐标的浮层。
            .children(self.addr_menu_overlay(theme, metrics, window, cx))
            .children(self.mru_flyout_overlay(theme, metrics, window, cx))

            // 日志出问题时**必须说出来**：用户打开主日志看不见新记录，
            // 若没人告诉他"写到备用文件了"，结论只能是"程序没记"。
            // 主句走键表、路径/错误作附注（§9.7：句子里不放变量）。
            .children(self.log_problem.as_ref().map(|p| {
                let (key, detail) = match p {
                    LogProblem::AltPath(d) => (keys::LOG_ALT, d.as_str()),
                    LogProblem::Failed(d) => (keys::LOG_FAILED, d.as_str()),
                };
                div()
                    .flex()
                    .flex_row()
                    .gap(px(metrics.gap.value()))
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::Danger)))
                            .child(self.i18n.t(key).to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(detail.to_string()),
                    )
            }))
            // 提示浮层。`absolute` + `size_full` 盖住整窗，内层 flex 居中。
            // 选项开着时主窗不再蒙任何东西：降权由 `pc_platform::modal` 的系统级
            // "收不到输入"承担（owner 窗口被 `EnableWindow(FALSE)`，标题栏随之灰化）。
            // 自绘一层半透明蒙版必然把主题色洗淡，而选项窗是独立窗口、用的是同一个主题，
            // 两边一对比就是"颜色不一致"——视觉降权与主题一致性不可兼得，这里选后者。
            // 系统文件拖放。**类型参数必须是 `ExternalPaths`**（见 `on_files_dropped`
            // 的注释：gpui 把系统拖放翻译成内部拖放，载荷类型就是它）。
            // 元素级 `on_drop` 只给 `&T` 拿不到实体，所以降级成 weak 再 update。
            // 拖拽标签的"松手"挂在根上：元素级只有落在元素上才触发，
            // 而拖出标签栏（要分离）时鼠标已经不在标签栏里了。
            // 拖树宽：按下时在把手上记了起点（`tree_drag`），位移在这里算。
            //
            // 挂根元素而不是把手：根铺满整窗，鼠标拖到哪儿都收得到；元素级
            // `on_mouse_move` 只在鼠标停在那 8px 上时才来，一甩出去就断线。
            .on_mouse_move(cx.listener(
                |this: &mut Shell, ev: &MouseMoveEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                    // 文件夹比较表的鼠标拖选：有拖选就走它（含跨栏失效判定），
                    // 根元素铺满整窗，鼠标甩出表格也收得到。
                    if this.folder_drag_move(ev, cx) {
                        return;
                    }
                    let Some((x0, w0)) = this.session_chrome.tree_drag() else {
                        return;
                    };
                    // 按钮松了却没收到 up（焦点跳走、拖出窗口）：就地收尾，
                    // 否则下次鼠标一动树宽就自己跑。
                    if !ev.dragging() {
                        this.session_chrome.set_tree_drag(None);
                        return;
                    }
                    let (lo, hi) = pc_core::state::TREE_WIDTH_RANGE;
                    let want = w0 + (f32::from(ev.position.x) - x0);
                    let nw = want.clamp(lo as f32, hi as f32);
                    if (nw - this.session_chrome.tree_width()).abs() > 0.5 {
                        this.session_chrome.set_tree_width(nw);
                        cx.notify();
                    }
                },
            ))
            .on_mouse_up(MouseButton::Left, cx.listener(
                |this: &mut Shell, ev: &MouseUpEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                    // 拖选松手：跨栏失效则恢复按下前选中；不拦后面树宽/标签的收尾。
                    this.folder_drag_end(ev, cx);
                    let x = f32::from(ev.position.x);
                    let y = f32::from(ev.position.y);
                    let h = this.metrics.row_height.value();
                    Shell::finish_drag(this, x, y, h, cx);
                },
            ))
            .on_drop(move |paths: &ExternalPaths, _window, cx: &mut App| {
                let files: Vec<std::path::PathBuf> = paths.paths().to_vec();
                drop_weak
                    .update(cx, |this, cx| {
                        this.on_files_dropped(&files, cx);
                        cx.notify();
                    })
                    .ok();
            });
        if let Some(t) = t_shell {
            crate::trace::took("shell.render", t);
        }
        root
    }
}
