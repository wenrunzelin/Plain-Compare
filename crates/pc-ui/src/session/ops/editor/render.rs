//! **会话编辑窗渲染**（自 `compare_edit.rs` 拆出，E7）：`Render for SessionEditWindow` 与
//! 过滤页块 `filter_page`。

use super::*;

impl Render for SessionEditWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // `dump_state` 拿不到 `cx`，所以每帧把两个输入框的值抄到字段上，
        // 供 dump 与判据读（差一帧，下一帧就一致）。
        // ⚠ 这两行**一直是漏的**：字段声明了、dump 也报了，但从来没人赋值，
        // 于是 dump 里 `name` / `description` 永远是空串。2026-11-04 名称搬到标题时补上。
        self.shown_name = self.name.read(cx).text();
        self.shown_desc = self.description.read(cx).text();

        let theme = self.theme;
        let small = theme.font_size(FontRole::Small);
        let gap = self.metrics.gap.value();
        let pad = self.metrics.cell_padding_x.value();
        // 字段名列宽：4 倍字号时"包含文件夹"会折成两行、7 倍时"CRC 阈值（MB）"
        // 还是差一点，8.5 倍能放下旧文案；现在叫「CRC32 采样阈值（MB）」，
        // 8.5 倍又会把"（MB）"折到第二行（实测），给到 11 倍。
        let label_w = small * 11.0;
        let num_w = small * 3.5;


        // 两侧各一个监听：先建好再传给 `side_row`，避免闭包里借 `cx` 两次。
        let browse = |side: Side| {
            cx.listener(
                move |this: &mut Self,
                    _ev: &MouseDownEvent,
                    window: &mut Window,
                    cx: &mut Context<Self>| {
                    // 对话框归**本窗口**所有：owner 传 0 会跑到主窗后面去。
                    this.pick(side, crate::hwnd_of(window), cx);
                    cx.notify();
                },
            )
        };
        let left_browse = browse(Side::Left);
        let right_browse = browse(Side::Right);

        let cancel = cx.listener(
            |_this: &mut Self,
             _ev: &MouseDownEvent,
             window: &mut Window,
             _cx: &mut Context<Self>| {
                window.remove_window();
            },
        );
        let open = cx.listener(
            |this: &mut Self,
                _ev: &MouseDownEvent,
                window: &mut Window,
                cx: &mut Context<Self>| {
                this.commit(window, cx, false, true);
            },
        );
        let save = cx.listener(
            |this: &mut Self,
                _ev: &MouseDownEvent,
                window: &mut Window,
                cx: &mut Context<Self>| {
                this.commit(window, cx, true, false);
            },
        );
        let save_open = cx.listener(
            |this: &mut Self,
                _ev: &MouseDownEvent,
                window: &mut Window,
                cx: &mut Context<Self>| {
                this.commit(window, cx, true, true);
            },
        );
        // 交换左右：两侧都合法时才有意义，但**始终可点**——用户可能先换再选。
        let swap = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                this.swap(cx);
                cx.notify();
            },
        );
        let open_color = if self.ready() {
            Role::Accent
        } else {
            Role::TextDisabled
        };
        let page = self.page;
        // 页签：点了只切页，不改数据。
        let page_tab = |want: EditPage, label: String| {
            let on_pick = cx.listener(
                move |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                    this.page = want;
                    // 换页回顶部：留着上一页的滚动位置，新页会从半截开始。
                    this.body_scroll.set_offset(point(px(0.0), px(0.0)));
                    cx.notify();
                },
            );
            let mut el = div()
                .px_2()
                .py_1()
                .rounded_md()
                .text_size(px(small))
                .child(label)
                .on_mouse_down(MouseButton::Left, on_pick);
            el = if want == page {
                el.bg(rgb(theme.color(Role::SurfaceAlt)))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
            } else {
                el.text_color(rgb(theme.color(Role::TextSecondary)))
            };
            el
        };

        // 文本格的"点进去改"监听：每格一个（`cx.listener` 的闭包不能复用）。
        let start = |field: Field| {
            cx.listener(
                move |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                    this.editing = Some(field);
                    this.buf = this.value_of(field);
                    this.notice = None;
                    cx.notify();
                },
            )
        };
        let start_tol = start(Field::Tolerance);
        let start_crc = start(Field::Crc);
        let editing = self.editing;

        // ---- 规范页 ----
        let spec_page = {
            let mut col = div().w_full().flex().flex_col().gap(px(gap));
            col = col
                .child(side_row(self, Side::Left, left_browse))
                .child(side_row(self, Side::Right, right_browse));
            col = col.child(
                div().w_full().flex().flex_row().justify_end().child(
                    div()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme.color(Role::Border)))
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::Accent)))
                        .child(self.i18n.t(keys::CMP_SWAP).to_string())
                        .on_mouse_down(MouseButton::Left, swap),
                ),
            );
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap))
                    .child(field_label(
                        self.i18n.t("cmp.rule.description").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(self.description.clone()),
            );
            col.into_any()
        };

        // ---- 比较页（文件夹）----
        // 定时刷新的五个档只按 `AUTO_REFRESH_CHOICES` 列：界面里不许再写一遍那些秒数。
        // 显示顺序**从长到短**（关闭、10 分钟、5、2、1）：默认值在最左，
        // 越往右越频繁——和"时间轴"一致，比递增更好读。数据本身仍按升序存。
        let mut order: Vec<u32> = pc_core::AUTO_REFRESH_CHOICES.to_vec();
        let off = order.remove(0);
        order.reverse();
        order.insert(0, off);
        let refresh_choices: Vec<(u32, String)> = order
            .iter()
            .map(|sec| {
                let key = match sec {
                    0 => "cmp.rule.refresh.off",
                    60 => "cmp.rule.refresh.60",
                    120 => "cmp.rule.refresh.120",
                    300 => "cmp.rule.refresh.300",
                    _ => "cmp.rule.refresh.600",
                };
                (*sec, self.i18n.t(key).to_string())
            })
            .collect();
        let level_now = self.rules.compare_level;

        // 每个可点项都要自己的监听：先建好，再按顺序拼进页面。
        let level_picks: Vec<_> = (1..=3u8)
            .map(|lv| {
                cx.listener(
                    move |this: &mut Self,
                        _ev: &MouseDownEvent,
                        _w: &mut Window,
                        cx: &mut Context<Self>| {
                        // 收窄定时档位是**数据约束**，交给 core（`with_compare_level`）。
                        this.rules = this.rules.clone().with_compare_level(lv);
                        cx.notify();
                    },
                )
            })
            .collect();
        let refresh_picks: Vec<_> = refresh_choices
            .iter()
            .map(|(sec, _)| {
                let sec = *sec;
                cx.listener(
                    move |this: &mut Self,
                        _ev: &MouseDownEvent,
                        _w: &mut Window,
                        cx: &mut Context<Self>| {
                        this.rules.auto_refresh_sec = sec;
                        cx.notify();
                    },
                )
            })
            .collect();
        let case_toggle = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                this.rules.case_sensitive_sort = !this.rules.case_sensitive_sort;
                cx.notify();
            },
        );
        // 校验缓存（二、三档）：关掉就等于每次都真读。
        let cache_toggle = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                this.rules.verify_cache = !this.rules.verify_cache;
                cx.notify();
            },
        );
        let tol_dec = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                this.rules.tolerance_sec = this.rules.tolerance_sec.saturating_sub(1);
                cx.notify();
            },
        );
        let tol_inc = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                this.rules.tolerance_sec = (this.rules.tolerance_sec + 1).min(86_400);
                cx.notify();
            },
        );
        let crc_dec = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                this.rules.crc_sample_mb = this.rules.crc_sample_mb.saturating_sub(1).max(1);
                cx.notify();
            },
        );
        let crc_inc = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                this.rules.crc_sample_mb = (this.rules.crc_sample_mb + 1).min(1_000_000);
                cx.notify();
            },
        );

        let compare_page = {
            let mut col = div().w_full().flex().flex_col().gap(px(gap));
            // 比较级别：三行单选（定时刷新跟着它走，不再单独选档）
            let mut levels = div().w_full().flex().flex_col().gap(px(gap / 2.0));
            let mut picks = level_picks.into_iter();
            for lv in 1..=3u8 {
                let text = self
                    .i18n
                    .t(match lv {
                        1 => "cmp.rule.level.1",
                        2 => "cmp.rule.level.2",
                        _ => "cmp.rule.level.3",
                    })
                    .to_string();
                levels = levels.child(radio_item(
                    level_now == lv,
                    text,
                    true,
                    theme,
                    small,
                    picks.next().unwrap(),
                ));
            }
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap))
                    .child(field_label(
                        self.i18n.t("cmp.rule.level").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(levels),
            );
            // 时间容差 / CRC 阈值：± 与"点数字直接改"都给
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap / 2.0))
                    .child(field_label(
                        self.i18n.t("cmp.rule.tolerance").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(step_button("−", theme, small, tol_dec))
                    .child(text_cell(
                        self.rules.tolerance_sec.to_string(),
                        editing == Some(Field::Tolerance),
                        &self.buf,
                        theme,
                        small,
                        Some(num_w),
                        start_tol,
                    ))
                    .child(step_button("+", theme, small, tol_inc)),
            );
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap / 2.0))
                    .child(field_label(
                        self.i18n.t("cmp.rule.crc").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(step_button("−", theme, small, crc_dec))
                    .child(text_cell(
                        self.rules.crc_sample_mb.to_string(),
                        editing == Some(Field::Crc),
                        &self.buf,
                        theme,
                        small,
                        Some(num_w),
                        start_crc,
                    ))
                    .child(step_button("+", theme, small, crc_inc)),
            );
            col = col.child(check_item(
                self.rules.case_sensitive_sort,
                self.i18n.t("cmp.rule.case_sort").to_string(),
                theme,
                small,
                case_toggle,
            ));
            // 校验缓存：**二、三档共用**的一条开关（它管"要不要重新算"，不管"结论多准"）。
            col = col.child(check_item(
                self.rules.verify_cache,
                self.i18n.t("cmp.rule.verify_cache").to_string(),
                theme,
                small,
                cache_toggle,
            ));
            col = col.child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextDisabled)))
                    .child(self.i18n.t("cmp.rule.verify_cache_hint").to_string()),
            );
            // 定时重新比较：五档
            let mut chips = div().flex().flex_row().items_center().gap(px(gap));
            let mut picks = refresh_picks.into_iter();
            for (sec, text) in refresh_choices {
                chips = chips.child(radio_item(
                    self.rules.auto_refresh_sec == sec,
                    text,
                    true,
                    theme,
                    small,
                    picks.next().unwrap(),
                ));
            }
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap))
                    .child(field_label(
                        self.i18n.t("cmp.rule.refresh").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(chips),
            );
            // 定时刷新**不再单独选档**（2026-11-06 删）：它按会话的比较级别走，
            // 与手动 F5 同一条路。原来那个"更低的档"省下的只是一次读盘，
            // 代价却把全表结论静默降级——校验缓存上线之后这笔账就不划算了。
            // 这里留一句说明，因为"定时到底按几档比"是用户会问的问题。
            col = col.child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextDisabled)))
                    .child(self.i18n.t("cmp.rule.refresh_hint").to_string()),
            );
            col.into_any()
        };

        // ---- 比较页（文本）----
        //
        // 五组：编码（四选一）、超大文件阈值（只读固定 128）、对齐方式（二选一）、
        // 行内差异粒度（三选一）、三项忽略（三个开关 + 一行说明）。
        //
        // **不编联动**：项目旧栈这五组互相不牵连，谁也不能替谁改值。
        // 阈值本版固定 128 MB、不可修改，夹在 core（`TextRules::clamp_huge`）。
        let text_page = {
            let mut col = div().w_full().flex().flex_col().gap(px(gap));

            // 编码
            let encodings: [(pc_core::Encoding, &'static str); 4] = [
                (pc_core::Encoding::Auto, "cmp.text.enc.auto"),
                (pc_core::Encoding::Utf8, "cmp.text.enc.utf8"),
                (pc_core::Encoding::Utf16, "cmp.text.enc.utf16"),
                (pc_core::Encoding::Ansi, "cmp.text.enc.ansi"),
            ];
            let mut chips = div().flex().flex_row().items_center().gap(px(gap));
            for (value, key) in encodings {
                let on = cx.listener(
                    move |this: &mut Self,
                        _ev: &MouseDownEvent,
                        _w: &mut Window,
                        cx: &mut Context<Self>| {
                        this.rules.text.encoding = value;
                        cx.notify();
                    },
                );
                chips = chips.child(radio_item(
                    self.rules.text.encoding == value,
                    self.i18n.t(key).to_string(),
                    true,
                    theme,
                    small,
                    on,
                ));
            }
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap))
                    .child(field_label(
                        self.i18n.t("cmp.text.encoding").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(chips),
            );

            // 超大文件阈值：**本版固定 128 MB，不可修改**（2026-12-20 搭档定）。
            // 只读展示数字，不给 ± 与输入格；`TextRules::clamp_huge` 固定回 128。
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap / 2.0))
                    .child(field_label(
                        self.i18n.t("cmp.text.huge").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(
                        div()
                            .w(px(num_w))
                            .flex()
                            .justify_center()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextPrimary)))
                            .child(format!("{}", pc_core::text_rules::HUGE_LIMIT_MB)),
                    ),
            );
            // 上限是常量（`HUGE_LIMIT_MB`），数字从代码来——文案里写死一个 20，
            // 哪天改常量就变成"界面说 20、程序按 30 办"。
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(self.i18n.t("cmp.text.huge.hint").to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(format!("{} MB", pc_core::text_rules::HUGE_LIMIT_MB)),
                    ),
            );

            // 对齐方式
            let aligns: [(pc_core::TextAlign, &'static str); 2] = [
                (pc_core::TextAlign::Diff, "cmp.text.align.diff"),
                (pc_core::TextAlign::Strict, "cmp.text.align.strict"),
            ];
            let mut chips = div().flex().flex_row().items_center().gap(px(gap));
            for (value, key) in aligns {
                let on = cx.listener(
                    move |this: &mut Self,
                        _ev: &MouseDownEvent,
                        _w: &mut Window,
                        cx: &mut Context<Self>| {
                        this.rules.text.align = value;
                        cx.notify();
                    },
                );
                chips = chips.child(radio_item(
                    self.rules.text.align == value,
                    self.i18n.t(key).to_string(),
                    true,
                    theme,
                    small,
                    on,
                ));
            }
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap))
                    .child(field_label(
                        self.i18n.t("cmp.text.align").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(chips),
            );

            // 行内差异粒度
            let inlines: [(pc_core::Inline, &'static str); 3] = [
                (pc_core::Inline::Token, "cmp.text.inline.token"),
                (pc_core::Inline::Char, "cmp.text.inline.char"),
                (pc_core::Inline::Off, "cmp.text.inline.off"),
            ];
            let mut chips = div().flex().flex_row().items_center().gap(px(gap));
            for (value, key) in inlines {
                let on = cx.listener(
                    move |this: &mut Self,
                        _ev: &MouseDownEvent,
                        _w: &mut Window,
                        cx: &mut Context<Self>| {
                        this.rules.text.inline = value;
                        cx.notify();
                    },
                );
                chips = chips.child(radio_item(
                    self.rules.text.inline == value,
                    self.i18n.t(key).to_string(),
                    true,
                    theme,
                    small,
                    on,
                ));
            }
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap))
                    .child(field_label(
                        self.i18n.t("cmp.text.inline").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(chips),
            );

            // 三项忽略：各一个开关，默认全关
            let ws_toggle = cx.listener(
                |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                    this.rules.text.ignore_whitespace = !this.rules.text.ignore_whitespace;
                    cx.notify();
                },
            );
            let case_toggle = cx.listener(
                |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                    this.rules.text.ignore_case = !this.rules.text.ignore_case;
                    cx.notify();
                },
            );
            let eol_toggle = cx.listener(
                |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                    this.rules.text.ignore_eol = !this.rules.text.ignore_eol;
                    cx.notify();
                },
            );
            let mut ignores = div().flex().flex_row().items_center().gap(px(gap));
            ignores = ignores
                .child(check_item(
                    self.rules.text.ignore_whitespace,
                    self.i18n.t("cmp.text.ignore.ws").to_string(),
                    theme,
                    small,
                    ws_toggle,
                ))
                .child(check_item(
                    self.rules.text.ignore_case,
                    self.i18n.t("cmp.text.ignore.case").to_string(),
                    theme,
                    small,
                    case_toggle,
                ))
                .child(check_item(
                    self.rules.text.ignore_eol,
                    self.i18n.t("cmp.text.ignore.eol").to_string(),
                    theme,
                    small,
                    eol_toggle,
                ));
            col = col
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(gap))
                        .child(field_label(
                            self.i18n.t("cmp.text.ignore").to_string(),
                            theme,
                            small,
                            label_w,
                        ))
                        .child(ignores),
                )
                .child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextSecondary)))
                        .child(self.i18n.t("cmp.text.ignore.hint").to_string()),
                );

            // ---- 显示与打开口径（与「选项 → 文本比较」那三项同一套话）----
            //
            // 这三项是**这条会话**的口径，全局那一份只是新建会话时的起点
            // （`TextRules::from_settings`）。放在最下面：上面五组决定"怎么比"，
            // 这三项决定"看得见什么、什么时候问一句"。
            let show_ws_toggle = cx.listener(
                |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                    this.rules.text.show_ws = !this.rules.text.show_ws;
                    cx.notify();
                },
            );
            let huge_warn_toggle = cx.listener(
                |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                    this.rules.text.huge_warn = !this.rules.text.huge_warn;
                    cx.notify();
                },
            );
            col = col.child(check_item(
                self.rules.text.show_ws,
                self.i18n.t("opt.text.show_ws").to_string(),
                theme,
                small,
                show_ws_toggle,
            ));

            // 每行最多字符数：0 = 跟随窗口，显示成「自动」。
            //
            // 为什么给 ± 而不是输入框：0 在这里是"自动"而不是数字零——输入框里
            // 打一个 0 看着像没设。步长 10 也正好覆盖常见值。
            let wrap_dec = cx.listener(
                |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                    let v = this.rules.text.wrap_cols.saturating_sub(WRAP_STEP);
                    this.rules.text.wrap_cols = pc_core::TextRules::clamp_wrap(v);
                    cx.notify();
                },
            );
            let wrap_inc = cx.listener(
                |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                    let v = this.rules.text.wrap_cols.saturating_add(WRAP_STEP);
                    this.rules.text.wrap_cols = pc_core::TextRules::clamp_wrap(v);
                    cx.notify();
                },
            );
            let wrap_text = if self.rules.text.wrap_cols == 0 {
                self.i18n.t("cmp.text.wrap.auto").to_string()
            } else {
                self.rules.text.wrap_cols.to_string()
            };
            col = col
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(gap / 2.0))
                        .child(field_label(
                            self.i18n.t("cmp.text.wrap_cols").to_string(),
                            theme,
                            small,
                            label_w,
                        ))
                        .child(step_button("−", theme, small, wrap_dec))
                        .child(
                            div()
                                .w(px(num_w))
                                .flex()
                                .justify_center()
                                .text_size(px(small))
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(wrap_text),
                        )
                        .child(step_button("+", theme, small, wrap_inc)),
                )
                .child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextSecondary)))
                        .child(self.i18n.t("cmp.text.wrap.hint").to_string()),
                )
                .child(check_item(
                    self.rules.text.huge_warn,
                    self.i18n.t("opt.text.huge_warn").to_string(),
                    theme,
                    small,
                    huge_warn_toggle,
                ));

            // TAB 显示宽度（1..=16，出厂 4）与差异段间距（0..=10，出厂 2）：只管显示。
            // 用 ± 步进（步长 1）：都只需微调，点一下最直接。
            let tab_dec = cx.listener(
                |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                    let v = this.rules.text.tab_width.saturating_sub(1);
                    this.rules.text.tab_width = pc_core::TextRules::clamp_tab_width(v);
                    cx.notify();
                },
            );
            let tab_inc = cx.listener(
                |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                    let v = this.rules.text.tab_width.saturating_add(1);
                    this.rules.text.tab_width = pc_core::TextRules::clamp_tab_width(v);
                    cx.notify();
                },
            );
            let gap_dec = cx.listener(
                |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                    let v = this.rules.text.diff_gap.saturating_sub(1);
                    this.rules.text.diff_gap = pc_core::TextRules::clamp_diff_gap(v);
                    cx.notify();
                },
            );
            let gap_inc = cx.listener(
                |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                    let v = this.rules.text.diff_gap.saturating_add(1);
                    this.rules.text.diff_gap = pc_core::TextRules::clamp_diff_gap(v);
                    cx.notify();
                },
            );
            col = col
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(gap / 2.0))
                        .child(field_label(
                            self.i18n.t("opt.text.tab_width").to_string(),
                            theme,
                            small,
                            label_w,
                        ))
                        .child(step_button("−", theme, small, tab_dec))
                        .child(
                            div()
                                .w(px(num_w))
                                .flex()
                                .justify_center()
                                .text_size(px(small))
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(self.rules.text.tab_width.to_string()),
                        )
                        .child(step_button("+", theme, small, tab_inc)),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(gap / 2.0))
                        .child(field_label(
                            self.i18n.t("opt.text.diff_gap").to_string(),
                            theme,
                            small,
                            label_w,
                        ))
                        .child(step_button("−", theme, small, gap_dec))
                        .child(
                            div()
                                .w(px(num_w))
                                .flex()
                                .justify_center()
                                .text_size(px(small))
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(self.rules.text.diff_gap.to_string()),
                        )
                        .child(step_button("+", theme, small, gap_inc)),
                );
            col.into_any()
        };

        let filter_page = self.filter_page(cx, theme, small, gap, label_w);

        let body_el: AnyElement = match self.page {
            EditPage::Spec => spec_page,
            // 文本会话的比较页是另一批字段（编码、超大文件、对齐、行内粒度、三项忽略）。
            EditPage::Compare if self.kind == ModuleKind::Text => text_page,
            EditPage::Compare => compare_page,
            EditPage::Filter => filter_page,
        };

        let notice = self
            .notice
            .map(|k| self.i18n.t(k).to_string())
            .unwrap_or_default();

        div()
            .size_full()
            .flex()
            .flex_col()
            // 编辑窗是独立渲染树：字体族不挂就在这里掉回默认字体。
            .font_family(self.ui_family.clone())
            // 字号同理：根元素兜底成正文字号，没写 `text_size` 的文字才跟着界面字号走。
            .text_size(px(theme.font_size(FontRole::Body)))
            .gap(px(gap))
            .p_4()
            .bg(rgb(theme.color(Role::Surface)))
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(
                |this: &mut Self,
                 ev: &KeyDownEvent,
                 window: &mut Window,
                 cx: &mut Context<Self>| {
                    // 编辑态优先：这时 Enter 是「提交这一格」、Esc 是「放弃这一格」，
                    // 不是「打开」也不是「关窗」——不分开处理会很难用。
                    if let Some(field) = this.editing {
                        let action = if field.numeric() {
                            number_key(
                                &mut this.buf,
                                &ev.keystroke.key,
                                ev.keystroke.key_char.as_deref(),
                                false,
                            )
                        } else {
                            edit_key(
                                &mut this.buf,
                                &ev.keystroke.key,
                                ev.keystroke.key_char.as_deref(),
                            )
                        };
                        match action {
                            EditAction::Commit => {
                                this.commit_field();
                            }
                            EditAction::Cancel => this.editing = None,
                            EditAction::Changed | EditAction::Ignored => {}
                        }
                        cx.notify();
                        return;
                    }
                    match ev.keystroke.key.as_str() {
                        "escape" => window.remove_window(),
                        "enter" => {
                            // 焦点在"追加条目"那一行时，回车是**加一条**，不是提交整个窗口。
                            let mut added = false;
                            for i in 0..4 {
                                let focused = this.add_input[i]
                                    .read(cx)
                                    .focus_handle()
                                    .is_focused(window);
                                if focused {
                                    let text = this.add_input[i].read(cx).text();
                                    if !text.trim().is_empty() {
                                        // 回车没有按钮可选，按输入内容判：
                                        // 带分隔符的当路径，否则当文件名（文件夹行两者同义）。
                                        let mode = if text.contains(['\\', '/']) {
                                            AddMode::Path
                                        } else {
                                            AddMode::Name
                                        };
                                        this.add_entry(i, &text, mode, cx);
                                        added = true;
                                    }
                                }
                            }
                            if !added {
                                this.commit(window, cx, false, true);
                            }
                        }
                        _ => {}
                    }
                },
            ))
            .child(
                // 名称放在标题位置（页签**外面**）：切到「比较 / 过滤」也看得见。
                //
                // 用常规输入框（有底色和边框）而不是"看起来像标题的裸文字"：
                // 那块地方得让人一眼知道可以改。左侧标签与下面「左 / 右」
                // 共用同一列宽，于是四行的标签是一条竖线。
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap))
                    .child(field_label(
                        self.i18n.t("cmp.rule.name").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(self.name.clone()),
            )
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(self.i18n.t(keys::CMP_EDIT_HINT).to_string()),
            )
            .child(
                // 页签**按类型给**：文件夹比较有「规范 / 比较 / 过滤」三页，
                // 文本比较只有「规范 / 比较」两页——文本比较没有"过滤哪些文件"这一层。
                div()
                    .flex()
                    .flex_row()
                    .gap(px(gap / 2.0))
                    .child(page_tab(
                        EditPage::Spec,
                        self.i18n.t(keys::CMP_PAGE_SPEC).to_string(),
                    ))
                    .child(page_tab(
                        EditPage::Compare,
                        self.i18n.t(keys::CMP_PAGE_COMPARE).to_string(),
                    ))
                    .children((self.kind != ModuleKind::Text).then(|| {
                        page_tab(
                            EditPage::Filter,
                            self.i18n.t(keys::CMP_PAGE_FILTER).to_string(),
                        )
                    })),
            )
            .child({
                // 正文可滚：过滤页条目一多，内容就超过窗口高度
                // （实测三条就把底部两个勾选和提示挤出可视区）。
                // 滚动条自绘（gpui 不画），没有溢出时不出现、不占位。
                //
                // 内容高取 `ScrollHandle` 记下的**第一个子元素的布局尺寸**：
                // 一开始想用 `on_children_prepainted` 回调去量，但 gpui 在
                // "带 track_scroll 的 div" 上**不往回调里装 children 的 bounds**
                // （源码里那条分支只填 `state.child_bounds`），回调永远收到空数组。
                let content_h = self
                    .body_scroll
                    .bounds_for_item(0)
                    .map(|b| f32::from(b.size.height))
                    .unwrap_or(0.0);
                // `max_offset` 或内容高变了就补一帧——两个都来自上一帧的 paint，
                // 不补的话滚动条要么不出现，要么尺寸停在旧值。
                let max_off_now: f32 = self.body_scroll.max_offset().height.into();
                if (self.body_max_off.get() - max_off_now).abs() > 0.5 {
                    self.body_max_off.set(max_off_now);
                    let id = cx.entity().entity_id();
                    cx.defer(move |app| app.notify(id));
                }
                let bar = crate::scroll::v_scroll_bar(
                    &self.body_scroll,
                    content_h,
                    theme,
                    small,
                    &self.body_bar_drag,
                    cx.entity().entity_id(),
                );
                div()
                    .flex_1()
                    .w_full()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .flex()
                    .flex_row()
                    .gap(px(gap / 2.0))
                    .child(
                        div()
                            .id("session-edit-body")
                            .flex_1()
                            .min_h(px(0.0))
                            .min_w(px(0.0))
                            .overflow_y_scroll()
                            .track_scroll(&self.body_scroll)
                            .child(body_el),
                    )
                    .children(bar)
            })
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
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::Danger)))
                            .child(notice),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(gap))
                            .child(
                                div()
                                    .px(px(pad * 2.0))
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(rgb(theme.color(Role::Border)))
                                    .text_size(px(small))
                                    .text_color(rgb(theme.color(Role::TextSecondary)))
                                    .child(self.i18n.t(keys::CMP_CANCEL).to_string())
                                    .on_mouse_down(MouseButton::Left, cancel),
                            )
                            .child(
                                div()
                                    .px(px(pad * 2.0))
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(rgb(theme.color(Role::Border)))
                                    .text_size(px(small))
                                    .text_color(rgb(theme.color(open_color)))
                                    .child(self.i18n.t(keys::CMP_SAVE).to_string())
                                    .on_mouse_down(MouseButton::Left, save),
                            )
                            .child(
                                div()
                                    .px(px(pad * 2.0))
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(rgb(theme.color(Role::Border)))
                                    .text_size(px(small))
                                    .text_color(rgb(theme.color(open_color)))
                                    .child(self.i18n.t(keys::CMP_SAVE_OPEN).to_string())
                                    .on_mouse_down(MouseButton::Left, save_open),
                            )
                            .child(
                                div()
                                    .px(px(pad * 2.0))
                                    .py_1()
                                    .rounded_md()
                                    .bg(rgb(theme.color(Role::SurfaceAlt)))
                                    .border_1()
                                    .border_color(rgb(theme.color(Role::Border)))
                                    .text_size(px(small))
                                    .text_color(rgb(theme.color(open_color)))
                                    .child(self.i18n.t(keys::HOME_OPEN).to_string())
                                    .on_mouse_down(MouseButton::Left, open),
                            ),
                    ),
            )
    }
}
