//! **会话编辑窗过滤页**（自 `compare_edit/render.rs` 再拆出，E7）：包含/排除文件与文件夹四组
//! 路径列表的绘制与操作监听。

use super::*;

impl SessionEditWindow {
    /// 过滤页：包含/排除文件与文件夹四组路径列表（自 `render` 抽出的独立页块）。
    pub(super) fn filter_page(
        &self,
        cx: &Context<Self>,
        theme: Theme,
        small: f32,
        gap: f32,
        label_w: f32,
    ) -> AnyElement {
        // ---- 过滤页 ----
        let sys_files_toggle = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                this.rules.exclude_system_files = !this.rules.exclude_system_files;
                cx.notify();
            },
        );
        let sys_folders_toggle = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                this.rules.exclude_system_folders = !this.rules.exclude_system_folders;
                cx.notify();
            },
        );
            // 四条规则：前两条针对文件（浏览选文件），后两条针对文件夹（浏览选目录）。
            let rows: [(&'static str, bool); 4] = [
                ("cmp.rule.include_files", false),
                ("cmp.rule.exclude_files", false),
                ("cmp.rule.include_folders", true),
                ("cmp.rule.exclude_folders", true),
            ];
            let weak = cx.entity().downgrade();
            let mut col = div().w_full().flex().flex_col().gap(px(gap));
            for (which, (key, is_dir)) in rows.iter().enumerate() {
                let (key, is_dir) = (*key, *is_dir);
                let entries = self.entries(which);

                // 条目列表：一行一条，鼠标掠过时右侧出现删除按钮。
                // 空列表就写"不过滤"——空着不给字，用户会以为坏了。
                let mut list = div().w_full().flex().flex_col();
                if entries.is_empty() {
                    list = list.child(
                        div()
                            .px_2()
                            .py_1()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextDisabled)))
                            .child(self.i18n.t("cmp.rule.entries_empty").to_string()),
                    );
                }
                for (i, entry) in entries.iter().enumerate() {
                    let hovered = self.hover_entry == Some((which, i));
                    let on_hover = {
                        let weak = weak.clone();
                        move |is_hovered: &bool, _w: &mut Window, app: &mut App| {
                            weak.update(app, |this, cx| {
                                if *is_hovered {
                                    if this.hover_entry != Some((which, i)) {
                                        this.hover_entry = Some((which, i));
                                        cx.notify();
                                    }
                                } else if this.hover_entry == Some((which, i)) {
                                    // **只有"当前记的就是我"才清**。
                                    // 从一行移到相邻行时，两个元素的 enter/exit 会落在同一帧，
                                    // 顺序不保证：旧行的 exit 若照清不误，就会把新行刚设上的
                                    // 高亮抹掉——表现是"背景一闪就消失、× 出不来"。
                                    this.hover_entry = None;
                                    cx.notify();
                                }
                            })
                            .ok();
                        }
                    };
                    let on_delete = cx.listener(
                        move |this: &mut Self,
                            _ev: &MouseDownEvent,
                            _w: &mut Window,
                            cx: &mut Context<Self>| {
                            this.remove_entry(which, i, cx);
                        },
                    );
                    // 行高**写死**、删除按钮**绝对定位**：
                    // 让"鼠标掠过"不改变任何布局。悬浮按钮一旦参与布局，
                    // 行高就跟着变，指针所在的 hitbox 随之重算 —— 高亮会自己闪掉。
                    let row_h = small * 2.2;
                    let mut row = div()
                        .id(ElementId::NamedInteger(
                            SharedString::from("filter-entry"),
                            (which * 100 + i) as u64,
                        ))
                        .relative()
                        .w_full()
                        .h(px(row_h))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(gap / 2.0))
                        .px_2()
                        .text_size(px(small))
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                // 右边留出删除按钮的位置，文字不会钻到它下面。
                                .pr(px(small * 1.8))
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(entry.clone()),
                        );
                    if hovered {
                        row = row.bg(rgb(theme.color(Role::SurfaceAlt))).child(
                            div()
                                .absolute()
                                .top(px(0.0))
                                .right(px(6.0))
                                .bottom(px(0.0))
                                .flex()
                                .items_center()
                                .px_1()
                                .rounded_sm()
                                .text_color(rgb(theme.color(Role::Danger)))
                                .child("×")
                                .on_mouse_down(MouseButton::Left, on_delete),
                        );
                    }
                    list = list.child(row.on_hover(on_hover));
                }

                // 追加一行：输入后按按钮添加；文件行给**两个**按钮。
                //
                // 两个按钮不是"多一个入口"，是**两种判定**（见 `pc_core::filter`）：
                // `*.txt` 比名字（任意层级都算），`D://Tools//a.txt` 比路径（只算这一条）。
                // 合成一个按钮，用户就没法表达"我只要这一条"。
                // 文件夹行只给一个：文件夹的名字与它路径的最后一段本来就是一回事。
                let input = self.add_input[which].clone();
                let on_add_name = cx.listener(
                    move |this: &mut Self,
                        _ev: &MouseDownEvent,
                        _w: &mut Window,
                        cx: &mut Context<Self>| {
                        let text = this.add_input[which].read(cx).text();
                        this.add_entry(which, &text, AddMode::Name, cx);
                    },
                );
                let on_add_path = cx.listener(
                    move |this: &mut Self,
                        _ev: &MouseDownEvent,
                        _w: &mut Window,
                        cx: &mut Context<Self>| {
                        let text = this.add_input[which].read(cx).text();
                        this.add_entry(which, &text, AddMode::Path, cx);
                    },
                );
                let on_browse = cx.listener(
                    move |this: &mut Self,
                        _ev: &MouseDownEvent,
                        window: &mut Window,
                        cx: &mut Context<Self>| {
                        // 系统对话框走后台线程（同步弹会重入 gpui 借用，见 `pick` 注释）。
                        if this.picker_busy {
                            return;
                        }
                        let owner = crate::hwnd_of(window);
                        let wh = window.window_handle();
                        this.picker_busy = true;
                        cx.spawn(async move |this, cx| {
                            let picked = cx
                                .background_executor()
                                .spawn(async move {
                                    if is_dir {
                                        pc_platform::picker::pick_folder(owner)
                                    } else {
                                        pc_platform::picker::pick_file(owner)
                                    }
                                })
                                .await;
                            let focus = this.update(cx, |win, cx| {
                                win.picker_busy = false;
                                let Some(path) = picked else {
                                    cx.notify();
                                    return None;
                                };
                                // **只填进输入框，不直接入列表**。
                                // 选完就加等于替用户决定了"这条按路径算"——可他也许只想留下
                                // 文件名（`a.log`）或改成一个通配符（`*.log`）。
                                // 填进框里、光标落上去，他按「添加文件名」或「添加路径」都行，
                                // 还能先手改一改。
                                win.add_input[which]
                                    .update(cx, |f, cx| f.set_text(path, cx));
                                let handle = win.add_input[which].read(cx).focus_handle();
                                cx.notify();
                                Some(handle)
                            });
                            if let Ok(Some(handle)) = focus {
                                let _ = cx.update_window(wh, |_, window, _| {
                                    window.focus(&handle);
                                });
                            }
                        })
                        .detach();
                    },
                );
                let mut adder = div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap / 2.0))
                    .px_1()
                    .py_1()
                    .child(input)
                    .child(chip_button(
                        self.i18n.t(keys::CMP_BROWSE).to_string(),
                        theme,
                        small,
                        on_browse,
                    ));
                if is_dir {
                    adder = adder.child(chip_button(
                        self.i18n.t("cmp.rule.add_entry").to_string(),
                        theme,
                        small,
                        on_add_path,
                    ));
                } else {
                    adder = adder
                        .child(chip_button(
                            self.i18n.t("cmp.rule.add_name").to_string(),
                            theme,
                            small,
                            on_add_name,
                        ))
                        .child(chip_button(
                            self.i18n.t("cmp.rule.add_path").to_string(),
                            theme,
                            small,
                            on_add_path,
                        ));
                }

                let field_box = div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme.color(Role::Border)))
                    .bg(rgb(theme.color(Role::Surface)))
                    .overflow_hidden()
                    .child(list)
                    .child(div().w_full().h(px(1.0)).bg(rgb(theme.color(Role::Divider))))
                    .child(adder);

                col = col.child(
                    div()
                        .w_full()
                        .min_w(px(0.0))
                        .flex()
                        .flex_row()
                        // 标签顶对齐：这一格会长到好几行高。
                        .items_start()
                        .gap(px(gap))
                        .child(field_label(
                            self.i18n.t(key).to_string(),
                            theme,
                            small,
                            label_w,
                        ))
                        .child(field_box),
                );
            }
            col = col
                .child(check_item(
                    self.rules.exclude_system_files,
                    self.i18n.t("cmp.rule.sys_files").to_string(),
                    theme,
                    small,
                    sys_files_toggle,
                ))
                .child(check_item(
                    self.rules.exclude_system_folders,
                    self.i18n.t("cmp.rule.sys_folders").to_string(),
                    theme,
                    small,
                    sys_folders_toggle,
                ))
                .child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextSecondary)))
                        .child(self.i18n.t("cmp.rule.pattern_hint").to_string()),
                );
            col.into_any()
    }
}
