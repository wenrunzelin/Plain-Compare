//! **选项窗控件绘制**（自 `options_window.rs` 拆出，E7）：下拉选择行、步进器、多行文本行、
//! 复选行、字体选择、单行输入、Shell 菜单块、文件夹行、只读行。

use super::*;

impl OptionsWindow {
    // ---------- 控件 ----------

    pub(super) fn select_row(
        &self,
        cx: &mut Context<Self>,
        key: &'static str,
        label: String,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let value = self.value(key);
        let shown = choice_text(&self.i18n, key, &value);
        let is_open = self.open_select == Some(key);

        let toggle = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                this.open_select = if this.open_select == Some(key) {
                    None
                } else {
                    Some(key)
                };
                cx.notify();
            },
        );

        let mut col = div().flex().flex_col().gap(px(2.0)).w_full();
        col = col.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(metrics.gap.value()))
                .child(
                    div()
                        .min_w(px(0.0))
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(label),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(rgb(theme.color(Role::SurfaceAlt)))
                        .border_1()
                        .border_color(rgb(theme.color(Role::Border)))
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(shown)
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextSecondary)))
                                .child(if is_open { "▴" } else { "▾" }),
                        )
                        .on_mouse_down(MouseButton::Left, toggle),
                ),
        );

        if is_open {
            // 就地展开一列：比浮层简单，也不会盖住别的行（M1 够用）。
            let mut list = div().flex().flex_col().gap(px(2.0)).pl(px(small * 1.5));
            for v in option_view::choices_of(key).iter().copied() {
                let label = choice_text(&self.i18n, key, v);
                let selected = value.eq_ignore_ascii_case(v);
                let pick = cx.listener(
                    move |this: &mut OptionsWindow,
                          _ev: &MouseDownEvent,
                          _w: &mut Window,
                          cx: &mut Context<OptionsWindow>| {
                        this.set_value(key, v);
                        this.open_select = None;
                        cx.notify();
                    },
                );
                let mut item = div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(if selected {
                        Role::Accent
                    } else {
                        Role::TextPrimary
                    })))
                    .child(label)
                    .on_mouse_down(MouseButton::Left, pick);
                if selected {
                    item = item.bg(rgb(theme.color(Role::Selection)));
                }
                list = list.child(item);
            }
            col = col.child(list);
        }

        col.into_any()
    }

    pub(super) fn stepper_row(
        &self,
        cx: &mut Context<Self>,
        key: &'static str,
        label: String,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let value = self.value(key);
        let editing = self.editing == Some(key);

        // 加减按钮：正在改这一格时**先提交草稿再加减**。
        // 用户打了 100 又去点加号，期望的是 101；把草稿丢掉、从旧值 30 算成 31
        // 是另一种结果，而且看起来像"我刚打的字被吞了"。
        let dec = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                if this.editing == Some(key) && !this.commit_edit(key) {
                    cx.notify();
                    return;
                }
                this.step(key, -1);
                cx.notify();
            },
        );
        let inc = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                if this.editing == Some(key) && !this.commit_edit(key) {
                    cx.notify();
                    return;
                }
                this.step(key, 1);
                cx.notify();
            },
        );
        let start = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                // 灌当前值当草稿：接着改比"从空白打起"少按几次退格。
                this.editing = Some(key);
                this.edit_buf = this.value(key);
                this.open_select = None;
                cx.notify();
            },
        );

        let cell = if editing {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(small * 0.125))
                .justify_center()
                .min_w(px(small * 4.0))
                .px_2()
                .py_1()
                .rounded_md()
                .bg(rgb(theme.color(Role::Surface)))
                .border_1()
                .border_color(rgb(theme.color(Role::Accent)))
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextPrimary)))
                .child(self.edit_buf.clone())
                .child(div().text_color(rgb(theme.color(Role::Accent))).child("|"))
        } else {
            div()
                .flex()
                .items_center()
                .justify_center()
                .min_w(px(small * 4.0))
                .px_2()
                .py_1()
                .rounded_md()
                .bg(rgb(theme.color(Role::SurfaceAlt)))
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextPrimary)))
                .child(value)
                .on_mouse_down(MouseButton::Left, start)
        };

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(metrics.gap.value()))
            .child(
                div()
                    .min_w(px(0.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(small * 0.25))
                    .child(step_button("−", theme, small, dec))
                    .child(cell)
                    .child(step_button("+", theme, small, inc)),
            )
            .into_any()
    }

    /// 多行文本行：标签在左、框占满右侧。
    ///
    /// 标签**顶对齐**：框有六行高，居中对齐会让标签飘在中间，读的人得先找它。
    pub(super) fn lines_row(&self, label: String, theme: Theme, small: f32) -> AnyElement {
        div()
            .w_full()
            .flex()
            .flex_row()
            .items_start()
            .gap(px(12.0))
            .child(
                div()
                    .flex_none()
                    .w(px(small * 9.0))
                    .pt(px(4.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(label),
            )
            // 外面必须再包一层**横向**容器：`TextField` 自身在宽度未指定时写的是
            // `flex_1()`——在列里 flex 主轴是高度，它会被拉成整列高、内容从页面顶上
            // 开始画（实测：那串扩展名糊在所有行上面）。套一层 row，`flex_1` 才回到宽度。
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_row()
                    .items_start()
                    .child(self.ext_field.clone()),
            )
            .into_any()
    }

    pub(super) fn checkbox_row(
        &self,
        cx: &mut Context<Self>,
        key: &'static str,
        label: String,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let on = self.value(key) == "true";
        // 两个元素都要接点击，而 `listener` 返回闭包（不 Copy）——
        // 同一个闭包用两次会被编译器拦下。各建一个，逻辑相同。
        let mark_listener = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                let next = if this.value(key) == "true" { "false" } else { "true" };
                this.set_value(key, next);
                cx.notify();
            },
        );
        let text_listener = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                let next = if this.value(key) == "true" { "false" } else { "true" };
                this.set_value(key, next);
                cx.notify();
            },
        );
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(metrics.gap.value()))
            .child(
                div()
                    .w(px(small * 1.1))
                    .h(px(small * 1.1))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(theme.color(Role::Border)))
                    .bg(rgb(theme.color(if on { Role::Accent } else { Role::Surface })))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::Surface)))
                    .child(if on { "✓" } else { "" })
                    .on_mouse_down(MouseButton::Left, mark_listener),
            )
            .child(
                div()
                    // 长标签要能换行，不能把复选框顶出窗口（字号放大后才会露出来）。
                    .min_w(px(0.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(label)
                    .on_mouse_down(MouseButton::Left, text_listener),
            )
            .into_any()
    }

    /// 字体下拉：选项来自系统已安装字体。
    ///
    /// `&mut self`：展开时要给这一处按 key 建/取滚动状态（`font_state`），
    /// 借用不可变的话只能靠 `Option`，反而到处要处理"取不到"。
    pub(super) fn font_select_row(
        &mut self,
        cx: &mut Context<Self>,
        key: &'static str,
        label: String,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let value = self.value(key);
        let is_open = self.open_select == Some(key);

        let toggle = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                if this.open_select == Some(key) {
                    this.open_select = None;
                } else {
                    this.open_select = Some(key);
                    // 展开时滚到当前值：字体列表几百项，当前值按字母序可能排在最后，
                    // 不滚过去用户得自己翻——他会以为当前值不在列表里。
                    let cur = this.value(key);
                    if let Some(idx) = this
                        .font_list
                        .as_ref()
                        .and_then(|v| v.iter().position(|f| f.eq_ignore_ascii_case(&cur)))
                    {
                        // 立刻滚没用：这时列表还没布局，`scroll_to_item` 拿不到项的位置。
                        // 推到下一帧——那一帧列表已经画出来，滚才有目标。
                        // `defer` 的闭包只拿得到 `App`，所以要带上自己的 entity 句柄。
                        let me = cx.entity();
                        cx.defer(move |cx| {
                            me.update(cx, |this, cx| {
                                // 滚的是**这一处**下拉自己那份，不是别处的。
                                if let Some(st) = this.font_state.get(key) {
                                    st.scroll.scroll_to_item(idx);
                                }
                                cx.notify();
                            });
                        });
                    }
                }
                cx.notify();
            },
        );

        let mut col = div().flex().flex_col().gap(px(2.0)).w_full();
        col = col.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(metrics.gap.value()))
                .child(
                    div()
                        .min_w(px(0.0))
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(label),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px_2()
                        .py_1()
                        // 见上：宽度按字号算，字号放大时不裁字。
                        .min_w(px(small * 14.0))
                        .rounded_md()
                        .bg(rgb(theme.color(Role::SurfaceAlt)))
                        .border_1()
                        .border_color(rgb(theme.color(Role::Border)))
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(if value.is_empty() {
                            "(default)".to_string()
                        } else {
                            value.clone()
                        })
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextSecondary)))
                                .child(if is_open { "▴" } else { "▾" }),
                        )
                        .on_mouse_down(MouseButton::Left, toggle),
                ),
        );

        if is_open {
            // 限高 + 真滚动：几百个字体必须能翻到底，不能靠"只显示前 24 个"糊弄。
            //
            // 滚动位置与拖动状态都**按 key 各取一份**：原先这里只有一份
            // `ScrollHandle`，外加上一个写死的元素 id `"font-list"`——两处字体下拉
            // 共用同一份，滚一个另一个跟着滚（实测反馈）。
            let fonts = self.font_list.as_deref().unwrap_or(&[]);
            let viewport_h = (small * 14.0).max(160.0);
            // 直接子项个数 = 字体数；空列表时有一个"(no fonts found)"占位行。
            let items = fonts.len().max(1);

            let state = self.font_state.entry(key).or_default();
            let scroll = state.scroll.clone();
            let drag = state.drag.clone();
            // 首帧 `max_offset` 还是 0（布局没跑过），滚动条会被判成"没有溢出"。
            // 一处补一帧就够：字体列表在进程内不变，量到一次之后几何就一直有效。
            if !state.settled.get() {
                state.settled.set(true);
                let id = cx.entity().entity_id();
                cx.defer(move |app| app.notify(id));
            }
            // 内容高优先用**真实布局**（首末子项的距离），量不到才退回"行数 × 估高"。
            // 估高会把滑块画在高一点或低一点的位置——字体行的实际高度由字号与
            // `py_1` 一起决定，估不准。
            let content_h = {
                let measured = crate::scroll::measured_content_h(&scroll, items);
                if measured > 0.0 {
                    measured
                } else {
                    items as f32 * small * 1.9
                }
            };

            let mut list = div()
                // id 必须带 key：两处字体下拉同时展开时，同名 id 会共用一份元素状态。
                .id(SharedString::from(format!("font-list-{key}")))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .pr(px(6.0))
                .max_h(px(viewport_h))
                .overflow_y_scroll()
                .track_scroll(&scroll);

            if fonts.is_empty() {
                list = list.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextDisabled)))
                        // 枚举不到系统字体时说清楚，而不是给个空列表。
                        .child("(no fonts found)"),
                );
            }

            for fam in fonts {
                let selected = value.eq_ignore_ascii_case(fam);
                let pick_name = fam.clone();
                let pick = cx.listener(
                    move |this: &mut OptionsWindow,
                          _ev: &MouseDownEvent,
                          _w: &mut Window,
                          cx: &mut Context<OptionsWindow>| {
                        this.set_value(key, &pick_name);
                        this.open_select = None;
                        cx.notify();
                    },
                );
                let mut item = div()
                    .px_2()
                    // 列表项用它**自己的字体**渲染：选之前就能看见长什么样。
                    .font_family(fam.clone())
                    .py_1()
                    .rounded_md()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(if selected {
                        Role::Accent
                    } else {
                        Role::TextPrimary
                    })))
                    .child(fam.clone())
                    .on_mouse_down(MouseButton::Left, pick);
                if selected {
                    item = item.bg(rgb(theme.color(Role::Selection)));
                }
                list = list.child(item);
            }

            // 滚动条走共用的那一份实现（`crate::scroll`）：能看位置、能拖、能点轨道跳页。
            let bar = crate::scroll::v_scroll_bar(
                &scroll,
                content_h,
                theme,
                small,
                &drag,
                cx.entity().entity_id(),
            );

            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(4.0))
                    .pl(px(small * 1.5))
                    .child(div().flex_1().min_w(px(0.0)).child(list))
                    .children(bar),
            );
        }

        col.into_any()
    }

    /// 文本项：平时是一行值（可点），点了变成输入框。
    ///
    /// 只用键盘的 ASCII 输入：字体名与路径都是英文。中文要等 IME 组字（M6），
    /// 那时把这里换成真正的输入控件即可，呈现表不用动。
    pub(super) fn text_row(
        &self,
        cx: &mut Context<Self>,
        key: &'static str,
        label: String,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let value = self.value(key);
        let editing = self.editing == Some(key);

        let start = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                // 切换到这一项：把当前值灌进草稿，别让上一次的半截字串留着。
                this.editing = Some(key);
                this.edit_buf = this.value(key);
                this.open_select = None;
                cx.notify();
            },
        );

        let right = if editing {
            // 编辑态：框 + 草稿 + 光标。光标用一个竖线字符，M1 不做闪烁。
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .px_2()
                .py_1()
                .min_w(px(small * 14.0))
                .rounded_md()
                .bg(rgb(theme.color(Role::Surface)))
                .border_1()
                .border_color(rgb(theme.color(Role::Accent)))
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextPrimary)))
                .child(self.edit_buf.clone())
                .child(
                    div()
                        .text_color(rgb(theme.color(Role::Accent)))
                        .child("|"),
                )
        } else {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .px_2()
                .py_1()
                .rounded_md()
                .bg(rgb(theme.color(Role::SurfaceAlt)))
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .text_size(px(small))
                .child(
                    div()
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(if value.is_empty() {
                            "—".to_string()
                        } else {
                            value
                        }),
                )
                .on_mouse_down(MouseButton::Left, start)
        };

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(metrics.gap.value()))
            .child(
                div()
                    .min_w(px(0.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(label),
            )
            .child(right)
            .into_any()
    }

    pub(super) fn shell_menu_block(
        &self,
        cx: &mut Context<Self>,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let gap = metrics.gap.value();
        let exe = std::env::current_exe().ok();
        let registered = match self.shell_registered.get() {
            Some(v) => v,
            None => {
                let v = exe
                    .as_deref()
                    .map(pc_platform::shell_menu::is_registered)
                    .unwrap_or(false);
                self.shell_registered.set(Some(v));
                v
            }
        };

        // 菜单文字按当前语言取好，带进 listener：注册表里存的是那一刻的文案，
        // 换语言后要再点一次「注册」才会更新（这是注册表本身的特性，不是漏了）。
        // 第二项是**前后两段**（中间夹左侧名字）——注册表里存的是拼好的整串，
        // 所以每次改左侧都必须重写一次（见 `shell_menu::set_left`）。
        // 第二项拆成**前缀 + 两种后缀**：中间夹左侧名字，文件用「精确比较」、
        // 文件夹用「比较」（文件夹比较没有"精确"一说）。挂点也按类型选，见 `with_slots`。
        let texts = pc_platform::shell_menu::ShellMenuText {
            left: self.i18n.t(keys::OPT_SHELL_LEFT_TEXT).to_string(),
            with_prefix: self.i18n.t(keys::OPT_SHELL_WITH_PREFIX).to_string(),
            with_file_suffix: self.i18n.t(keys::OPT_SHELL_WITH_SUFFIX_FILE).to_string(),
            with_dir_suffix: self.i18n.t(keys::OPT_SHELL_WITH_SUFFIX_DIR).to_string(),
        };
        let do_register = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                let ok = match std::env::current_exe() {
                    Ok(path) => pc_platform::shell_menu::register(&path, &texts).is_ok(),
                    Err(_) => false,
                };
                this.shell_registered.set(None);
                this.notice = Some(if ok {
                    keys::OPT_SHELL_DONE_ON
                } else {
                    keys::OPT_SHELL_FAILED
                });
                cx.notify();
            },
        );
        let do_unregister = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                let ok = pc_platform::shell_menu::unregister().is_ok();
                this.shell_registered.set(None);
                this.notice = Some(if ok {
                    keys::OPT_SHELL_DONE_OFF
                } else {
                    keys::OPT_SHELL_FAILED
                });
                cx.notify();
            },
        );

        let button = |label: String, accent: bool| {
            div()
                .px_3()
                .py_1()
                .rounded_md()
                .bg(rgb(theme.color(Role::SurfaceAlt)))
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .text_size(px(small))
                .text_color(rgb(theme.color(if accent {
                    Role::Accent
                } else {
                    Role::TextPrimary
                })))
                .child(label)
        };

        div()
            .flex()
            .flex_col()
            .gap(px(gap / 2.0))
            .w_full()
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(if registered {
                        Role::Accent
                    } else {
                        Role::TextSecondary
                    })))
                    .child(
                        self.i18n
                            .t(if registered {
                                keys::OPT_SHELL_STATE_ON
                            } else {
                                keys::OPT_SHELL_STATE_OFF
                            })
                            .to_string(),
                    ),
            )
            // 「当前记住的左侧」：没有它，用户看不出第二项到底跟谁比。
            // 路径单独渲染（不塞进句子）：文案里不放变量是既定口径。
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(gap / 2.0))
                    .w_full()
                    .text_size(px(small))
                    .child(
                        div()
                            .flex_none()
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(self.i18n.t(keys::OPT_SHELL_LEFT_STATE).to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_color(rgb(theme.color(Role::TextPrimary)))
                            .child(
                                pc_platform::shell_menu::left_path().unwrap_or_else(|| "-".into()),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(gap))
                    .child(
                        button(self.i18n.t(keys::OPT_SHELL_REGISTER).to_string(), true)
                            .on_mouse_down(MouseButton::Left, do_register),
                    )
                    .child(
                        button(self.i18n.t(keys::OPT_SHELL_UNREGISTER).to_string(), false)
                            .on_mouse_down(MouseButton::Left, do_unregister),
                    ),
            )
            .into_any_element()
    }

    /// 目录项：只读一行路径 + 「浏览…」。
    ///
    /// **不给手打**（搭档定）：手打要验存在、可写、别差一个字符，这些在点选这条路上
    /// 天然都对。取消选择 = 不改。选完当场验可写：不可写就拒绝并说清原因，
    /// 而不是存下去、等下次启动静默回落到默认目录（那样用户只会以为"改了没生效"）。
    pub(super) fn folder_row(
        &self,
        cx: &mut Context<Self>,
        key: &'static str,
        label: String,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let value = self.value(key);
        let is_default = value.trim().is_empty();
        // 没选过时显示**真正的落点**（exe 旁的 Logs），不是一个空格子——
        // 用户得知道日志现在到底写在哪。
        let shown = if is_default {
            pc_platform::exe_dir()
                .map(|d| d.join("Logs").display().to_string())
                .unwrap_or_default()
        } else {
            value.clone()
        };
        let browse = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  window: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                // 系统对话框走后台线程（同步弹会重入 gpui 借用）。
                if this.picker_busy {
                    return;
                }
                let owner = crate::hwnd_of(window);
                this.picker_busy = true;
                cx.spawn(async move |this, cx| {
                    let dir = cx
                        .background_executor()
                        .spawn(async move { pc_platform::picker::pick_folder(owner) })
                        .await;
                    let _ = this.update(cx, |win, cx| {
                        win.picker_busy = false;
                        if let Some(dir) = dir {
                            match pc_platform::log::ensure_writable_dir(std::path::Path::new(&dir))
                            {
                                Ok(()) => win.set_value(key, &dir),
                                Err(_) => win.notice = Some(keys::OPT_LOG_DIR_BAD),
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            },
        );

        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(metrics.gap.value()))
            .child(
                div()
                    .min_w(px(0.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(small * 0.5))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .min_w(px(small * 10.0))
                            .max_w(px(small * 26.0))
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .bg(rgb(theme.color(Role::SurfaceAlt)))
                            .border_1()
                            .border_color(rgb(theme.color(Role::Border)))
                            .text_size(px(small))
                            .text_color(rgb(theme.color(if is_default {
                                Role::TextSecondary
                            } else {
                                Role::TextPrimary
                            })))
                            .child(shown),
                    )
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .bg(rgb(theme.color(Role::SurfaceAlt)))
                            .border_1()
                            .border_color(rgb(theme.color(Role::Border)))
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::Accent)))
                            .child(self.i18n.t(keys::CMP_BROWSE).to_string())
                            .on_mouse_down(MouseButton::Left, browse),
                    ),
            )
            .into_any()
    }

    pub(super) fn readonly_row(
        &self,
        key: &'static str,
        label: String,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(metrics.gap.value()))
            .child(
                div()
                    .min_w(px(0.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextDisabled)))
                    // 空值显示成「—」：留白会让人以为控件没渲染出来。
                    .child({
                        let v = self.value(key);
                        if v.is_empty() { "—".to_string() } else { v }
                    })
                    .child(
                        div()
                            .child(format!("· {}", self.i18n.t(keys::OPT_M6_ONLY))),
                    ),
            )
            .into_any()
    }
}
