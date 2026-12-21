//! **选项窗渲染与键表页**（自 `options_window.rs` 拆出，E7）：`Render for OptionsWindow` 与
//! 快捷键表格/改键冲突/待生效块绘制。

use super::*;

impl Render for OptionsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 文案自愈：`I18n` 是构造时灌进来的**快照**，而主题、字号、字体族
        // 都是每次渲染从配置现算的。所以改完语言"主窗变了这里不变"——
        // 根因不是窗口是否独立，是这一处把派生状态缓存住了。
        //
        // 每帧比一次 tag（字符串比较，极便宜），不一致就按当前配置重建。
        // 两条路径都覆盖：
        //   · 选项窗内改语言 → apply 后下一帧自愈；
        //   · 主窗按快捷键切语言 → `sync_config` 换了 config，下一帧自愈。
        // 不搞"谁推给谁"：推送要在两个窗口之间架线，而架线正是这类 bug 的来源。
        // ① 先跟主窗对齐"已生效值"。
        //
        // 这是**拉**：每帧问一次主窗"现在生效的是什么"。它变了说明外面有人改了
        // 配置（菜单切主题、快捷键切语言、别处应用了设置），本窗口就把工作副本
        // 换成新的，未提交的草稿一并作废——那份草稿是建立在旧值上的。
        //
        // 之前靠主窗 `handle.update` 推过来，而那条路在 apply 时会重入自己
        // （见 `apply` 里的注释），可靠性没法保证。拉取没有这个问题。
        let live_now = self.live.borrow().clone();
        if live_now != self.seen_effective {
            // 外面有人改了配置（菜单切主题、快捷键切语言、别处应用了设置）。
            // 工作副本整体换成新的：旧草稿建立在旧值上，留着会写回旧内容。
            let mut fresh = ConfigService::boot(None);
            // 主题表是表结构、不在 flatten 里：先搬过去——否则自定义主题名
            // 在 `set_many("ui.theme", 自定义名)` 时找不到登记而整批失败。
            fresh.replace_themes(live_now.themes.clone());
            let pairs: Vec<(String, String)> = live_now
                .flatten()
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect();
            let _ = fresh.set_many(&pairs);
            self.seen_effective = live_now.clone();
            self.baseline = live_now;
            self.config = fresh;
            self.editing = None;
            self.edit_buf.clear();
            self.open_select = None;
            // 外观也跟着生效值走：多行框实体持有样式拷贝，一并转交。
            self.sync_ext_field_style(cx);
        }

        let want_tag = self.seen_effective.ui.language.clone();
        if self.i18n_want != want_tag {
            // 与主窗口/装配层同一条加载路径：外部语言包与内置语言覆盖都要生效，
            // 否则选了外部新语言时这里会一直退回内置包并每帧重载。
            self.i18n = I18n::new(pc_platform::lang_files::load_pack(&want_tag));
            self.i18n_want = want_tag;
        }

        // 字体列表只在首次渲染时枚举一次：枚举系统字体不算便宜，
        // 而它在一进程里不会变（装字体要重启程序才看得见，这点与其它软件一致）。
        if self.font_list.is_none() {
            let mut names = cx.text_system().all_font_names();
            // 以 `.` 开头的是 gpui / 系统的内部标识（`.SystemUIFont`、`.ZedMono`），
            // 不是用户能理解的字体名——列出来只会让人困惑，选了也没有意义。
            names.retain(|n| !n.starts_with('.'));
            names.sort_by_key(|n| n.to_lowercase());
            names.dedup();
            self.font_list = Some(names);
        }

        let theme = self.theme();
        let metrics = self.metrics();
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();
        let page_key = PAGES[self.page.min(PAGES.len() - 1)].key;

        // 「可比较的文本类型」的值在实体里，不在 config 里：每帧把 config 的规范形
        // 与它对齐，但**只在它没有焦点时**覆盖——否则用户打到一半就被整段重置。
        // `ext_synced` 记住"上次灌进去的是什么"，config 没变就不动它。
        if page_key == option_view::PAGE_TEXT {
            let want = pc_core::text_rules::parse_exts(&self.value("text.exts")).join("\n");
            let focused = self.ext_field.read(cx).focus_handle().is_focused(window);
            if !focused && self.ext_synced != want {
                self.ext_field
                    .update(cx, |f, cx| f.set_text(want.clone(), cx));
                self.ext_synced = want;
            }
        }

        // 左栏：八页
        // 宽度跟着字号走：最长页名「文件夹比较默认设置」九个字，
        // 12 倍小字号（默认 13 → 156）刚好放下；写死 156 的话字号一放大就折行。
        let mut tabs = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .flex_none()
            .w(px(small * 12.0));
        for (i, p) in PAGES.iter().enumerate() {
            let selected = i == self.page;
            let label = self.i18n.t(p.label_key).to_string();
            let pkey = p.key;
            let pick = cx.listener(
                move |this: &mut OptionsWindow,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<OptionsWindow>| {
                    this.page = i;
                    this.clear_theme_transient();
                    this.open_select = None;
                    this.notice = None;
                    // 进「常用」时重扫一次程序目录 lang/*.lang：用户可能手工放了语言文件进来。
                    if pkey == option_view::PAGE_COMMON {
                        this.refresh_external_langs();
                    }
                    cx.notify();
                },
            );
            let mut tab = div()
                .px_2()
                .py_1()
                .rounded_md()
                .text_size(px(small))
                .text_color(rgb(theme.color(if selected {
                    Role::TextPrimary
                } else {
                    Role::TextSecondary
                })))
                .child(label)
                .on_mouse_down(MouseButton::Left, pick);
            if selected {
                tab = tab.bg(rgb(theme.color(Role::Selection)));
            }
            tabs = tabs.child(tab);
        }

        // 右栏：当前页的项，按呈现表逐行渲染
        // `min_w(0)` 是给右栏的：body 的内容（尤其键位表）比可视区宽时，
        // 默认的 min-content 会把它顶成"比槽还宽"，于是整列横向溢出被窗口裁。
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(gap))
            .flex_1()
            .w_full()
            .min_w(px(0.0))
            // 右边留出滚动条的位置：不留的话最右那一列（键位框、下拉框）
            // 会**紧贴甚至压到滚动条上**——字号越大越明显（24 档实测贴住了）。
            .pr(px(gap / 2.0));
        let is_theme_page = page_key == option_view::PAGE_THEME;
        if is_theme_page {
            // 颜色主题页整页自绘并**占满可用高度**：左栏主题列表、右栏角色表各自在
            // 划定区域内滚动，外层不再整页滚动（所以也不套 body_scroll）。
            body = body
                .pr(px(0.0))
                .min_h(px(0.0))
                .child(self.theme_page(cx, theme, metrics, small));
        } else if page_key == option_view::PAGE_MANAGE {
            // 配置管理页整页自绘（导入 / 导出 / 恢复全部默认三行，没有配置键）。
            body = body.child(self.manage_page(cx, theme, metrics, small));
        } else if page_key == option_view::PAGE_ABOUT {
            // 关于页整页自绘（名称/版本/简介/文档/支持项目/QQ 群，只读、无配置键）。
            body = body.child(self.about_page(cx, theme, metrics, small));
        } else {
            for v in option_view::views_of(page_key) {
                let label = self.i18n.t(v.label_key).to_string();
                let row = match v.widget {
                    Widget::Select => self.select_row(cx, v.key, label, theme, metrics, small),
                    Widget::Stepper => self.stepper_row(cx, v.key, label, theme, metrics, small),
                    Widget::Checkbox => self.checkbox_row(cx, v.key, label, theme, metrics, small),
                    Widget::FontSelect => {
                        self.font_select_row(cx, v.key, label, theme, metrics, small)
                    }
                    Widget::Text => self.text_row(cx, v.key, label, theme, metrics, small),
                    Widget::ReadOnly => self.readonly_row(v.key, label, theme, metrics, small),
                    Widget::Lines => self.lines_row(label, theme, small),
                    Widget::Folder => self.folder_row(cx, v.key, label, theme, metrics, small),
                    Widget::KeyTable => self.key_table(cx, theme, metrics, small),
                    // 配置管理页整页自绘，走上面的分支；这里只为枚举穷尽。
                    Widget::Buttons => self.pending_block(page_key, theme, metrics, small),
                    // 主题页整页自绘（见上面的 `PAGE_THEME` 分支），逐行渲染走不到这里。
                    Widget::ThemePicker => div().into_any(),
                };
                // 说明文字跟行一起出现。这类规则（"0 = 不清理""达到上限先裁最旧的"）
                // 光看值猜不出来，只在 `default_config.toml` 的注释里写等于没写——
                // 用户改的是界面，不会去翻配置文件。
                let row = match option_view::note_key(v.key) {
                    Some(nk) => div()
                        .flex()
                        .flex_col()
                        .gap(px(small * 0.15))
                        .child(row)
                        .child(
                            div()
                                .text_size(px(theme.font_size(FontRole::Small)))
                                .text_color(rgb(theme.color(Role::TextSecondary)))
                                .child(self.i18n.t(nk).to_string()),
                        )
                        .into_any(),
                    None => row,
                };
                // 每项底部一条细分隔线：左右分散对齐的行（标签在左、值在右）在密集页里
                // 没有横线时，右边的值容易看成下一项的（搭档 2026-12-20 要求）。
                // 线包在说明文字外面：说明和它上面那行是一组，线落在组底部。
                // 键位表例外——它在 `key_table` 里逐行画线，这里不再套一层。
                let row = if matches!(v.widget, Widget::KeyTable) {
                    row
                } else {
                    div()
                        .w_full()
                        .pb(px(small * 0.45))
                        .border_b_1()
                        .border_color(rgb(theme.color(Role::Divider)))
                        .child(row)
                        .into_any()
                };
                body = body.child(row);
                // 语言包导入/导出紧跟「界面语言」下拉：同一件事的延伸，同组管理。
                if page_key == option_view::PAGE_COMMON && v.key == "ui.language" {
                    body = body.child(self.language_pack_block(cx, theme, metrics, small));
                }
            }
        }

        // 这一页还缺什么：**不管有没有字段都要显示**。
        // 只在空壳页显示的话，快捷键页（有表格）就漏了"改键还没做"这条——
        // 用户会以为改键本来就不支持，而不是"还没做"。
        let pending = option_view::pending_of(page_key);
        if !pending.is_empty() {
            body = body
                .child(
                    div()
                        .w_full()
                        .h(px(1.0))
                        .bg(rgb(theme.color(Role::Divider))),
                )
                .child(self.pending_block(page_key, theme, metrics, small));
        }

        // 右栏标题：**每页都有**。左栏那个页签只是"我在第几格"，
        // 而标题要说清"这一页改的是谁"——尤其「文件夹比较默认设置」这一页，
        // 它与会话编辑窗里的「比较 / 过滤」长得一样，但改这里只影响**新建**的会话。
        let page = &PAGES[self.page.min(PAGES.len() - 1)];
        // 恢复默认的两个入口（搭档要的"测试前清成出厂"那一下）：
        // 页级一个在页标题右边，全局一个在底栏「撤销改动」前面。
        let reset_page_now = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<OptionsWindow>| {
                this.reset_page(cx);
            },
        );
        let reset_all_now = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<OptionsWindow>| {
                this.reset_all(cx);
            },
        );
        // 关于页只读、配置管理页不是"选项"、颜色主题页没有可恢复的值。
        let can_reset_page = !matches!(
            page.key,
            option_view::PAGE_ABOUT | option_view::PAGE_MANAGE | option_view::PAGE_THEME
        );

        // 标题与页说明**留在滚动区外**：它们是"这一页是什么"的招牌，
        // 跟着行一起滚走的话，滚到下面就不知道自己在哪一页了。
        let page_title_text = self
            .i18n
            .t(option_view::page_title(page.key).unwrap_or(page.label_key))
            .to_string();
        let heading_size = theme.font_size(FontRole::Heading);
        let heading_color = rgb(theme.color(Role::TextPrimary));
        let title_row: AnyElement = if page_key == option_view::PAGE_THEME {
            // 颜色主题页：标题右边紧跟简短使用说明（角色表备注），占满标题行剩余宽度。
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(gap))
                .w_full()
                .child(
                    div()
                        .flex_none()
                        .text_size(px(heading_size))
                        .text_color(heading_color)
                        .child(page_title_text),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextSecondary)))
                        .child(self.i18n.t(keys::THEME_ROLES_NOTE).to_string()),
                )
                .into_any()
        } else {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(gap))
                .w_full()
                .child(
                    div()
                        // 标题可以比页签长：页签要保持短、要对齐，标题才说得全。
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(heading_size))
                        .text_color(heading_color)
                        .child(page_title_text),
                )
                .children(can_reset_page.then(|| {
                    crate::foundation::button::button_base(theme, true)
                        .child(self.i18n.t(keys::OPT_RESET_PAGE).to_string())
                        .on_mouse_down(MouseButton::Left, reset_page_now)
                        .into_any()
                }))
                .into_any()
        };
        let mut head = div()
            .flex()
            .flex_col()
            .gap(px(gap))
            .w_full()
            .min_w(px(0.0))
            .child(title_row);
        // 页说明紧贴标题（不跟着下面的行留 gap）：它是标题的注脚，不是一条设置。
        if let Some(nk) = option_view::page_note(page_key) {
            head = head.child(
                div()
                    .mt(px(-gap + 2.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(self.i18n.t(nk).to_string()),
            );
        }

        // 行区可滚：字号越大行越高，32 档下「文本比较」页根本装不进 680 高的窗口。
        // 内容高取滚动容器的**直接子元素**（这一列）的布局高度，与编辑窗同一个口径。
        // 颜色主题页例外：它整页占满高度，滚动条在页内的主题列表/角色表里各自管。
        let content_area: AnyElement = if is_theme_page {
            div()
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .flex()
                .flex_col()
                .child(body)
                .into_any_element()
        } else {
            let content_h = self
                .body_scroll
                .bounds_for_item(0)
                .map(|b| f32::from(b.size.height))
                .unwrap_or(0.0);
            let max_off_now: f32 = self.body_scroll.max_offset().height.into();
            if (self.body_max_off.get() - max_off_now).abs() > 0.5 {
                self.body_max_off.set(max_off_now);
                let id = cx.entity().entity_id();
                cx.defer(move |app| app.notify(id));
            }
            let body_bar = crate::scroll::v_scroll_bar(
                &self.body_scroll,
                content_h,
                theme,
                small,
                &self.body_drag,
                cx.entity().entity_id(),
            );
            div()
                .flex_1()
                .min_h(px(0.0))
                .flex()
                .flex_row()
                .gap(px(gap / 2.0))
                .child(
                    div()
                        .id("options-body")
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(0.0))
                        .overflow_y_scroll()
                        .track_scroll(&self.body_scroll)
                        .child(body),
                )
                .children(body_bar)
                .into_any_element()
        };
        let right_pane = div()
            .flex_1()
            // `min_w(0)` 不是装饰：flex 子项默认不肯缩到 min-content 以下，
            // 而一行中文没有空格，min-content 就是**整句宽**——
            // 说明文字一长，右边的值控件就被顶出窗口（实测那一版全看不见了）。
            .min_w(px(0.0))
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .gap(px(gap))
            .child(head)
            .child(content_area);
        let notice = self
            .notice
            .map(|k| self.i18n.f(k, &self.notice_args))
            .unwrap_or_else(|| self.i18n.t(keys::OPT_HINT).to_string());

        let apply = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<OptionsWindow>| {
                this.apply(cx);
            },
        );
        let revert = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<OptionsWindow>| {
                this.revert(cx);
            },
        );
        let close = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             w: &mut Window,
             _cx: &mut Context<OptionsWindow>| {
                let _ = this;
                w.remove_window();
            },
        );

        let btn = |label: String, theme: Theme| {
            crate::foundation::button::button_base(theme, true).child(label)
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            // 选项窗口是**独立渲染树**：主窗口把字体族挂在根元素上，
            // 这里不挂就还是 gpui 的默认字体——改了界面字体，选项窗口不会跟着变。
            .font_family(self.ui_family())
            // 根元素兜底字号：没写 `text_size` 的文字按正文字号走（否则掉回 gpui 默认，
            // 改界面字号时那一处永远不变）。
            .text_size(px(theme.font_size(FontRole::Body)))
            .gap(px(gap))
            .p_4()
            .bg(rgb(theme.color(Role::Surface)))
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(
                |this: &mut OptionsWindow,
                 ev: &KeyDownEvent,
                 w: &mut Window,
                 cx: &mut Context<OptionsWindow>| {
                    // **抓键态最优先**：这时整次按键都属于"新键位"。
                    // 不拦的话按 Ctrl+W 会一边抓键一边把会话关了（事件还会继续冒）。
                    if let Some(cmd) = this.key_capture {
                        if ev.keystroke.key == "escape" {
                            this.key_capture = None;
                            cx.notify();
                            return;
                        }
                        // 只按了修饰键：用户正在"按住 Ctrl"，等主键那一下。
                        if is_modifier_key(&ev.keystroke.key) {
                            return;
                        }
                        match binding_from_keystroke(&ev.keystroke) {
                            Some(raw) => this.assign_binding(cmd, &raw, cx),
                            None => {
                                this.key_capture = None;
                                this.notice = Some(keys::OPT_KEYS_BAD);
                                cx.notify();
                            }
                        }
                        return;
                    }
                    // 颜色主题页的逐键输入态最优先：「当前主题」文本框改名 / 角色 HEX 值。
                    // 这时 Enter 是「确认这一格」，Esc 是「放弃这一格」，不是应用/关窗。
                    if this.theme_name_editing {
                        match super::theme_page::theme_name_key(
                            &mut this.theme_name_buf,
                            &ev.keystroke.key,
                            ev.keystroke.key_char.as_deref(),
                        ) {
                            EditAction::Commit => this.commit_theme_name_edit(cx),
                            EditAction::Cancel => this.cancel_theme_name_edit(cx),
                            EditAction::Changed | EditAction::Ignored => {}
                        }
                        cx.notify();
                        return;
                    }
                    if this.theme_hex_edit.is_some() {
                        match super::theme_page::hex_key(
                            &mut this.theme_hex_buf,
                            &ev.keystroke.key,
                            ev.keystroke.key_char.as_deref(),
                        ) {
                            EditAction::Commit => this.commit_theme_hex(cx),
                            EditAction::Cancel => {
                                this.theme_hex_edit = None;
                                this.theme_hex_buf.clear();
                            }
                            EditAction::Changed | EditAction::Ignored => {}
                        }
                        cx.notify();
                        return;
                    }
                    if this.theme_chan_edit.is_some() {
                        match super::theme_page::chan_key(
                            &mut this.theme_chan_buf,
                            &ev.keystroke.key,
                            ev.keystroke.key_char.as_deref(),
                        ) {
                            EditAction::Commit => this.commit_theme_chan(cx),
                            EditAction::Cancel => {
                                this.theme_chan_edit = None;
                                this.theme_chan_buf.clear();
                            }
                            EditAction::Changed | EditAction::Ignored => {}
                        }
                        cx.notify();
                        return;
                    }

                    // 编辑态优先：这时 Enter 是「提交这一格」，不是「应用全部」，
                    // Esc 是「放弃这一格」，不是「关窗」——不分开处理会很难用。
                    if let Some(key) = this.editing {
                        // 逐键逻辑抽在 `edit_key` / `number_key` 里：纯函数，能单测。
                        // 键盘事件在自动化环境里合成不出来，所以那部分必须能脱离界面验证。
                        //
                        // 数字格另走一条：ASCII 全收的话用户能打出 `3a0`，
                        // 提交时才被告知"不合法"，值一个字符没变——只会以为控件坏了。
                        let (numeric, allow_dot) =
                            match option_spec::spec(key).map(|s| s.kind) {
                                Some(ValueKind::Int { .. }) => (true, false),
                                Some(ValueKind::Number { .. }) => (true, true),
                                _ => (false, false),
                            };
                        let action = if numeric {
                            number_key(
                                &mut this.edit_buf,
                                &ev.keystroke.key,
                                ev.keystroke.key_char.as_deref(),
                                allow_dot,
                            )
                        } else {
                            edit_key(
                                &mut this.edit_buf,
                                &ev.keystroke.key,
                                ev.keystroke.key_char.as_deref(),
                            )
                        };
                        match action {
                            EditAction::Commit => {
                                this.commit_edit(key);
                            }
                            EditAction::Cancel => this.editing = None,
                            EditAction::Changed | EditAction::Ignored => {}
                        }
                        cx.notify();
                        return;
                    }

                    if ev.keystroke.key == "escape" {
                        let _ = this;
                        w.remove_window();
                    } else if ev.keystroke.key == "enter" {
                        this.apply(cx);
                    }
                },
            ))
            .child(
                div()
                    .text_size(px(theme.font_size(FontRole::Heading)))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(self.i18n.t(keys::OPT_TITLE).to_string()),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(gap * 2.0))
                    .flex_1()
                    // 高度要给到"剩下多少"（`min_h(0)`），右栏才能比内容矮、才会滚动。
                    // 原来这里是 `items_start`：子元素按内容高算，永远不觉得"装不下"，
                    // 溢出部分直接被窗口底裁掉。
                    .min_h(px(0.0))
                    .child(tabs)
                    .child(right_pane),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(gap))
                    .child(
                        div()
                            .flex_1()
                            // 说明会随字号变长：不给 `min_w(0)` 它就把右边的按钮顶出窗口
                            // （字号 32 时"关闭"只露出半个字，实测）。
                            // `overflow_hidden` 也必须有：`min_w(0)` 只让它"可以被压缩"，
                            // 真正裁掉多余文字要靠它——否则长提示会从**左边**溢出去，
                            // 把整排按钮推到窗口右外面（实测：提示一长，按钮位置全变）。
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(notice),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            // 按钮组不许被压缩：宁可让说明换行。
                            .flex_none()
                            .gap(px(gap))
                            .child(
                                // 恢复默认也是"改配置"：只动工作副本，落盘仍要按「应用」。
                                btn(self.i18n.t(keys::OPT_RESET_ALL).to_string(), theme)
                                    .on_mouse_down(MouseButton::Left, reset_all_now),
                            )
                            .child(
                                btn(self.i18n.t(keys::OPT_REVERT).to_string(), theme)
                                    .on_mouse_down(MouseButton::Left, revert),
                            )
                            .child(
                                btn(self.i18n.t(keys::OPT_APPLY).to_string(), theme)
                                    .on_mouse_down(MouseButton::Left, apply),
                            )
                            .child(
                                btn(self.i18n.t(keys::OPT_CLOSE).to_string(), theme)
                                    .on_mouse_down(MouseButton::Left, close),
                            ),
                    ),
            )
    }
}

impl OptionsWindow {
    pub(super) fn key_table(&self, cx: &mut Context<Self>, theme: Theme, metrics: Metrics, small: f32) -> AnyElement {
        let keymap = &self.config.effective().keymap;
        let conflicts = self.binding_conflicts();
        let mono = theme.font_size(FontRole::Mono);

        // `w_full` + `min_w(0)`：这张表是**整行**的宽度基准。少了它，行宽按内容
        // 算（标签 + 键位框），一旦内容比右栏宽，整张表就溢出到窗口外，
        // 键位框右边被窗口裁掉——用户看到的正是「快捷键框显示不全」。
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(metrics.gap.value() / 2.0))
            .w_full()
            .min_w(px(0.0));
        col = col.child(
            div()
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextSecondary)))
                .child(self.i18n.t(keys::OPT_KEYS_CLICK).to_string()),
        );
        if !conflicts.is_empty() {
            col = col.child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::Danger)))
                    .child(self.i18n.t(keys::OPT_KEYS_CONFLICT_NOTE).to_string()),
            );
        }

        // **按站分组**（搭档 2026-11-17 定）：
        // 一站（应用级）/ 二站按页面（文件夹比较页、文本比较页）；
        // 同一个键在两个页面组里各出现一次是**正常**的，不是歧义——
        // 二站按当前活动会话进入对应会话页后再分发。
        //
        // 二站的命令若两页都出现（过滤器、查找、编辑会话那条），就两页都列一次：
        // 它们本来就是同一个命令、同一个键，改哪一处效果都一样。
        let mut rows: Vec<(usize, pc_core::CommandId)> = Vec::new();
        for id in pc_core::CommandId::ALL {
            use pc_core::command::Station;
            let group = if id.station() == Station::App {
                0
            } else if id.shown_on(pc_core::command::MenuPage::FolderCompare) {
                1
            } else if id.shown_on(pc_core::command::MenuPage::TextCompare) {
                2
            } else {
                0 // 兜底：没声明页面的按应用级处理，宁可多显示也不丢
            };
            rows.push((group, id));
        }
        rows.sort_by_key(|(g, _)| *g);
        // 名称与说明按搭档 2026-11-17 定：全局不带说明；两个页面各说"与对方可同键"。
        // 文案走键表（G-3）：三组标题与两条说明都在两个内置语言包里。
        const TITLE_KEYS: [&str; 3] = [
            keys::OPT_KEYS_GROUP_APP,
            keys::OPT_KEYS_GROUP_FOLDER,
            keys::OPT_KEYS_GROUP_TEXT,
        ];
        const NOTE_KEYS: [Option<&str>; 3] = [
            None,
            Some(keys::OPT_KEYS_NOTE_FOLDER),
            Some(keys::OPT_KEYS_NOTE_TEXT),
        ];
        let mut shown_group: Option<usize> = None;

        for (group, id) in rows {
            if shown_group != Some(group) {
                shown_group = Some(group);
                col = col.child(
                    div()
                        .mt(px(metrics.gap.value()))
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(self.i18n.t(TITLE_KEYS[group]).to_string()),
                );
                if let Some(note_key) = NOTE_KEYS[group] {
                    // 说明只写在**分组标题旁，一处**，不逐条标注。
                    col = col.child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(self.i18n.t(note_key).to_string()),
                    );
                }
            }
            let overridden = keymap.contains_key(id.key());
            let binding = keymap
                .get(id.key())
                .cloned()
                .unwrap_or_else(|| id.default_binding().to_string());
            let capturing = self.key_capture == Some(id.key());
            let conflicted = !binding.is_empty()
                && conflicts.iter().any(|(b, ids)| {
                    b == &binding && ids.iter().any(|other| *other != id)
                });

            let cmd_key = id.key();
            let start = cx.listener(
                move |this: &mut OptionsWindow,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<OptionsWindow>| {
                    this.key_capture = Some(cmd_key);
                    this.notice = None;
                    cx.notify();
                },
            );

            let shown = if capturing {
                self.i18n.t(keys::OPT_KEYS_PRESS).to_string()
            } else if binding.is_empty() {
                "—".to_string()
            } else {
                binding.clone()
            };
            let key_color = if capturing {
                Role::Accent
            } else if conflicted {
                Role::Danger
            } else if binding.is_empty() {
                Role::TextDisabled
            } else if overridden {
                Role::TextPrimary
            } else {
                Role::TextSecondary
            };

            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(metrics.gap.value()))
                    .w_full()
                    // 命令名与右侧键位框之间没有分隔线时，密集的键位行容易看串行。
                    .pb(px(small * 0.3))
                    .border_b_1()
                    .border_color(rgb(theme.color(Role::Divider)))
                    .child(
                        // 命令名吃掉"剩下的宽度"：`flex_1` 让它成为可让出的那一方，
                        // 键位框（`flex_none`）才不会被压扁。名字实在太长就裁掉——
                        // 宁可名字少几个字，也不能让键位看不见（键位才是这一页要改的东西）。
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextPrimary)))
                            .child(self.i18n.t(id.name_key()).to_string()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_none()
                            .gap(px(small * 0.5))
                            .children((!conflicted).then(|| {
                                div()
                                    .flex_none()
                                    .whitespace_nowrap()
                                    .text_size(px(small))
                                    .text_color(rgb(theme.color(Role::TextDisabled)))
                                    .child(if overridden {
                                        self.i18n.t(keys::OPT_KEYS_CUSTOM).to_string()
                                    } else {
                                        self.i18n.t(keys::OPT_KEYS_BUILTIN).to_string()
                                    })
                                    .into_any()
                            }))
                            .children(conflicted.then(|| {
                                div()
                                    .flex_none()
                                    .whitespace_nowrap()
                                    .text_size(px(small))
                                    .text_color(rgb(theme.color(Role::Danger)))
                                    .child(self.i18n.t(keys::OPT_KEYS_CONFLICT).to_string())
                                    .into_any()
                            }))
                            .child(
                                div()
                                    // 这一格是这一页的主角：`flex_none` + `nowrap`，
                                    // 宽度就是"键名 + 内边距"，谁也别想把它压扁。
                                    .flex_none()
                                    .whitespace_nowrap()
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .bg(rgb(theme.color(if capturing {
                                        Role::Selection
                                    } else {
                                        Role::SurfaceAlt
                                    })))
                                    .border_1()
                                    .border_color(rgb(theme.color(if capturing {
                                        Role::Accent
                                    } else {
                                        Role::Border
                                    })))
                                    .text_size(px(mono))
                                    .text_color(rgb(theme.color(key_color)))
                                    .child(shown)
                                    .on_mouse_down(MouseButton::Left, start),
                            )
                            // 固定附加键（如删除的 `Delete`）：与主键同时生效、不可改。
                            // 主键位框可点可改；这一组只读展示，标签「固定」放在键位框前面。
                            .children(id.hidden_bindings().iter().map(|hb| {
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .flex_none()
                                    .gap(px(small * 0.25))
                                    .child(
                                        div()
                                            .flex_none()
                                            .whitespace_nowrap()
                                            .text_size(px(small))
                                            .text_color(rgb(theme.color(Role::TextDisabled)))
                                            .child(self.i18n.t(keys::OPT_KEYS_FIXED).to_string()),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .whitespace_nowrap()
                                            .px_2()
                                            .py_1()
                                            .rounded_md()
                                            .bg(rgb(theme.color(Role::Surface)))
                                            .border_1()
                                            .border_color(rgb(theme.color(Role::Divider)))
                                            .text_size(px(mono))
                                            .text_color(rgb(theme.color(Role::TextSecondary)))
                                            .child((*hb).to_string()),
                                    )
                                    .into_any()
                            })),
                    ),
            );
        }
        col.into_any()
    }

    /// 把抓到的一组键落到某条命令上：校验 → 查冲突 → 写工作副本。
    ///
    /// 冲突**当场拒绝**并要求用户换一个：允许存下去的话，界面上会有两条命令
    /// 抢同一个键，"按下去谁生效"取决于注册顺序——那种 bug 从界面上看不出来。
    pub(super) fn assign_binding(&mut self, cmd: &'static str, raw: &str, cx: &mut Context<Self>) {
        let normalized = match pc_core::command::validate_binding(raw) {
            Ok(b) => b,
            Err(_) => {
                self.key_capture = None;
                self.notice = Some(keys::OPT_KEYS_BAD);
                cx.notify();
                return;
            }
        };
        let taken = pc_core::CommandId::ALL
            .iter()
            .any(|id| id.key() != cmd && self.effective_binding(*id) == normalized);
        self.key_capture = None;
        if taken {
            self.notice = Some(keys::OPT_KEYS_TAKEN);
            cx.notify();
            return;
        }
        match self.config.set_keymap(cmd, &normalized) {
            Ok(()) => self.notice = None,
            Err(_) => self.notice = Some(keys::OPT_KEYS_BAD),
        }
        cx.notify();
    }

    /// 某条命令当前生效的键位（有覆盖用覆盖，没有用内置）。
    pub(super) fn effective_binding(&self, id: pc_core::CommandId) -> String {
        self.config
            .effective()
            .keymap
            .get(id.key())
            .cloned()
            .unwrap_or_else(|| id.default_binding().to_string())
    }

    /// 冲突：同一组键被两条以上**会在同一页面都生效**（或含应用级先手）的命令用着。
    /// 跨页面不重叠的同键（文件夹页与文本页各自的 Ctrl+C）是正常用法，不算冲突。
    pub(super) fn binding_conflicts(&self) -> Vec<(String, Vec<pc_core::CommandId>)> {
        let keymap = &self.config.effective().keymap;
        let mut by_binding: Vec<(String, Vec<pc_core::CommandId>)> = Vec::new();
        for id in pc_core::CommandId::ALL {
            let binding = keymap
                .get(id.key())
                .cloned()
                .unwrap_or_else(|| id.default_binding().to_string());
            if binding.is_empty() {
                continue;
            }
            match by_binding.iter_mut().find(|(b, _)| *b == binding) {
                Some((_, ids)) => ids.push(id),
                None => by_binding.push((binding, vec![id])),
            }
        }
        let mut out = Vec::new();
        for (binding, ids) in by_binding {
            if ids.len() < 2 {
                continue;
            }
            let bad: Vec<pc_core::CommandId> = ids
                .iter()
                .copied()
                .filter(|a| ids.iter().any(|b| b != a && a.shares_page_with(*b)))
                .collect();
            if bad.len() >= 2 {
                out.push((binding, bad));
            }
        }
        out
    }

    /// 空壳页的"缺什么"。
    pub(super) fn pending_block(&self, page: &str, theme: Theme, metrics: Metrics, small: f32) -> AnyElement {
        let mut col = div().flex().flex_col().gap(px(metrics.gap.value() / 2.0));
        for (what, when) in option_view::pending_of(page) {
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(metrics.gap.value()))
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(self.i18n.t(what).to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextDisabled)))
                            .child(self.i18n.t(when).to_string()),
                    ),
            );
        }
        col.into_any()
    }
}
