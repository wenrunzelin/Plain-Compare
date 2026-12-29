//! **地址栏壳层**（自 compare.rs 纯搬移，E7）：地址提交/还原、MRU 下拉、左右切换菜单、
//! 地址栏渲染与诊断入口。行为不变；文件夹/文本页共用这一条地址栏。

use crate::*;
use crate::compare::*;

impl Shell {
    /// 把一侧输入框的显示文字设成 `text`（不动路径）。
    fn set_addr_text(&self, side: Side, text: &str, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else {
            return;
        };
        let idx = if side == Side::Left { 0 } else { 1 };
        if let Some(inp) = &doc.addr_inputs()[idx] {
            let want = text.to_string();
            inp.update(cx, |f, cx| f.set_text(want.clone(), cx));
        }
    }

    /// 地址栏回车：把这个框里的路径提交上去。
    ///
    /// 四条口径：
    /// - **空串 = 放弃编辑**（还原成当前路径），不是"把这一侧清空"——清空一侧
    ///   该由重选路径来做，不该被一个误触的回车做掉；
    /// - 规范化走 `session_store::norm_path`（去尾部斜杠）：与"历史记录认不认得
    ///   是同一条会话"用同一把尺子，否则 `D://Tools//` 会攒出一条新记录；
    /// - 与当前路径相同就只还原文本、**不重扫**（用户只是点了一下回车）；
    /// - 路径**用不了就当场弹提示、不落盘**（2026-11-07 搭档定，方案一）：
    ///   以前是照设 + 框里红字，句子和路径抢同一条框，路径一长就糊成一团。
    ///   现在框里只有用户自己打的字，错误由弹窗说清楚；改对了再回车才生效。
    pub(crate) fn commit_addr(&mut self, side: Side, cx: &mut Context<Self>) {
        if self.dump_mode {
            return self.commit_addr_sync(side, cx);
        }
        let Some(doc) = self.active_doc() else {
            return;
        };
        let idx = if side == Side::Left { 0 } else { 1 };
        let Some(inp) = doc.addr_inputs()[idx].clone() else {
            return;
        };
        let raw = inp.read(cx).text();
        let path = pc_core::session_store::norm_path(&raw);
        let kind = doc.kind();
        let current = if side == Side::Left {
            doc.path0().clone()
        } else {
            doc.path1().clone()
        };
        if path.is_empty() || path == current {
            self.set_addr_text(side, &current, cx);
            cx.notify();
            return;
        }
        // 后台试算（不碰盘前先算）：把一侧换成输入路径后的两侧问题 + 单文件标记。
        let doc_id = self.session.active();
        let (l, r) = match side {
            Side::Left => (path.clone(), doc.path1().clone()),
            Side::Right => (doc.path0().clone(), path.clone()),
        };
        let probe = doc.text_probe();
        let validate_gen = {
            let Some(doc) = self.session.doc_mut(doc_id) else {
                return;
            };
            doc.bump_validate_gen()
        };
        let focus = inp.read(cx).focus_handle();
        let fs = self.fs.clone();
        let task = cx.background_executor().spawn(async move {
            crate::compare::CompareDoc::compute_validation(fs.as_ref(), kind, &l, &r, probe)
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |shell, cx| {
                shell.finish_commit_addr(doc_id, validate_gen, side, path, focus, res, cx);
            });
        })
        .detach();
    }

    /// 地址栏回车后台试算回来：拦线的弹提示、合法的落路径并重建页面。
    fn finish_commit_addr(
        &mut self,
        doc_id: pc_core::command::SessionId,
        validate_gen: u64,
        side: Side,
        path: String,
        focus: FocusHandle,
        res: (Option<PathProblem>, Option<PathProblem>, bool),
        cx: &mut Context<Self>,
    ) {
        let (kind, is_latest) = match self.session.doc(doc_id) {
            Some(doc) => (doc.kind(), doc.validate_gen() == validate_gen),
            None => return,
        };
        if !is_latest {
            return;
        }
        let problem = if side == Side::Left { res.0 } else { res.1 };
        if let Some(p) = problem.filter(|p| {
            matches!(
                p,
                PathProblem::Empty
                    | PathProblem::Missing
                    | PathProblem::WrongKind
                    | PathProblem::TooLarge
            )
        }) {
            self.show_prompt(
                pc_core::PromptRequest::message(keys::PROMPT_BAD_PATH_TITLE, p.key(kind))
                    .with_note(path.clone()),
                cx,
            );
            self.reject_refocus = Some(focus);
            cx.notify();
            return;
        }
        self.reject_refocus = None;
        self.cancel_rename(cx);
        let active = self.session.active() == doc_id;
        if let Some(doc) = self.session.doc_mut(doc_id) {
            doc.set_side_raw(side, &path);
            doc.apply_validation(res.0, res.1, res.2);
            if !active {
                doc.mark_pending_rebuild();
                doc.request_folder_rescan();
            }
        }
        if problem == Some(PathProblem::NotText) && active {
            let action = self.i18n.t(PathProblem::NotText.key(kind)).to_string();
            let line = if kind == pc_core::command::ModuleKind::Folder {
                self.log_folder_entry(&path, &action)
            } else {
                self.log_entry_text(&path, "", &action)
            };
            self.log_op(line);
        }
        if active {
            // 回填规范化后的路径 + 记一次使用 + MRU + 重建页面。
            self.set_addr_text(side, &path, cx);
            self.remember_active(pc_platform::clock::unix_now());
            self.push_mru(&path, cx);
            self.refresh_after_paths_changed(cx);
        }
        cx.notify();
    }

    /// 同步提交（dump 模式/诊断同步路径，行为与旧版一致）。
    fn commit_addr_sync(&mut self, side: Side, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else {
            return;
        };
        let idx = if side == Side::Left { 0 } else { 1 };
        let Some(inp) = doc.addr_inputs()[idx].clone() else {
            return;
        };
        let raw = inp.read(cx).text();
        let path = pc_core::session_store::norm_path(&raw);
        let kind = doc.kind();
        let current = if side == Side::Left {
            doc.path0().clone()
        } else {
            doc.path1().clone()
        };
        if path.is_empty() || path == current {
            self.set_addr_text(side, &current, cx);
            cx.notify();
            return;
        }
        let fs = self.fs.clone();
        // **先试算，再落盘**：不合法就不提交（2026-11-07 搭档定的方案一）。
        //
        // 以前是先 `set_side` 再靠框里的红字说明"这个路径不存在"——那句话和
        // 路径文字挤在同一条框里，路径一长就糊成一团。现在错误走弹窗，
        // 地址栏只负责显示路径本身。
        //
        // 拦的只有"真的不能用"的三种（没填 / 不存在 / 类型不对）；
        // `NotText` 与 `loaded()` 同口径**不拦**，只记一行日志（用户可能就是
        // 要打开那个老编码文件）。
        let problem = doc.path_problem_if_side_were(fs.as_ref(), side, &path);
        if let Some(p) = problem.filter(|p| {
            matches!(
                p,
                PathProblem::Empty
                    | PathProblem::Missing
                    | PathProblem::WrongKind
                    | PathProblem::TooLarge
            )
        }) {
            // 路径框保持编辑态、文字不动（用户可以直接改）；焦点本来就在框里，
            // 这里不抢也不放，只把提示摆出来。
            self.show_prompt(
                pc_core::PromptRequest::message(keys::PROMPT_BAD_PATH_TITLE, p.key(kind))
                    .with_note(path.clone()), cx);
            // 提示框关掉之后把焦点还回来（见 `Shell::refocus_after_reject`）：
            // 否则框里那串被打回的字会被"没聚焦就同步"的逻辑抹成原路径。
            self.reject_refocus = Some(inp.read(cx).focus_handle());
            cx.notify();
            return;
        }
        self.reject_refocus = None;
        // 换路径（J-11）：未提交的行内改名没有落脚点了，先取消不提交。
        self.cancel_rename(cx);
        if let Some(doc) = self.active_doc_mut() {
            doc.set_side(fs.as_ref(), side, &path);
        }
        // 不拦但要说出来：不然"看着不像文本"这句提示就凭空消失了。
        if problem == Some(PathProblem::NotText) {
            let action = self.i18n.t(PathProblem::NotText.key(kind)).to_string();
            let line = if kind == pc_core::command::ModuleKind::Folder {
                self.log_folder_entry(&path, &action)
            } else {
                self.log_entry_text(&path, "", &action)
            };
            self.log_op(line);
        }
        // 回填规范化后的路径：用户可能输了 `D://Tools//`，框里应当显示它被认成什么。
        self.set_addr_text(side, &path, cx);
        // 换了路径 = 用了一次这条会话：自动保存要跟上（与「浏览」按钮同一条路）。
        self.remember_active(pc_platform::clock::unix_now());
        // 换了路径 = 用了一次这条会话：自动保存/最近路径要跟上（与「浏览」按钮同一条路）。
        self.push_mru(&path, cx);
        // 按会话类型重建页面（文本重开视图 / 文件夹重扫）。
        self.refresh_after_paths_changed(cx);
        cx.notify();
    }

    /// 打开地址栏的 MRU 下拉。`side` = 选中之后填哪一侧。
    pub(crate) fn open_mru_flyout(&mut self, x: f32, y: f32, side: Side, cx: &mut Context<Self>) {
        // 同一时刻只开一个浮层（三个下拉互相盖住，点哪层都别扭）。
        self.close_filter_flyout();
        self.close_menu();
        self.set_mru_flyout(Some((x, y, side)));
        cx.notify();
    }

    pub(crate) fn close_mru_flyout(&mut self) {
        self.set_mru_flyout(None);
    }

    /// 画地址栏 MRU 下拉。`None` = 没开。
    ///
    /// 内容就是 `self.path_mru`（最近在前，最多 20 条）。点一条 = 填进那一侧
    /// 并**立即提交**（与手输回车同一条路：`commit_addr`），所以"选一条"之后
    /// 该有的动作（重扫、自动保存、标签名）一个都不少。
    pub(crate) fn mru_flyout_overlay(
        &self,
        theme: Theme,
        metrics: crate::Metrics,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (fx, fy, side) = self.mru_flyout()?;
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();
        let card_w = mru_card_w(small);

        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .p_1()
            .w(px(card_w))
            .overflow_hidden()
            .bg(rgb(theme.color(Role::SurfaceRaised)))
            .border_1()
            .border_color(rgb(theme.color(Role::Border)))
            .rounded_md()
            .text_size(px(small))
            .text_color(rgb(theme.color(Role::TextPrimary)));

        if self.path_mru.is_empty() {
            card = card.child(
                div()
                    .px_2()
                    .py_1()
                    .text_color(rgb(theme.color(Role::TextDisabled)))
                    .child(self.i18n.t(keys::ADDR_MRU_EMPTY).to_string()),
            );
        }
        for path in &self.path_mru {
            let p = path.clone();
            let pick = cx.listener(
                move |this: &mut Shell,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    this.close_mru_flyout();
                    this.set_addr_text(side, &p, cx);
                    this.commit_addr(side, cx);
                    cx.notify();
                },
            );
            card = card.child(
                div()
                    .px_2()
                    .h(px(small * 1.7))
                    .flex()
                    .items_center()
                    .rounded(px(3.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    // 路径用内容字体：它是"数据"，与框里那句同一种写法。
                    .font_family(self.content_family.clone())
                    .text_size(px(self.content_size))
                    .child(path.clone())
                    .on_mouse_down(MouseButton::Left, pick),
            );
        }

        let view = window.viewport_size();
        let win_w = f32::from(view.width);
        let left = fx.min((win_w - card_w - gap).max(0.0));
        let down = fy.max(0.0);

        let dismiss_left = cx.listener(
            |this: &mut Shell,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<Shell>| {
                this.close_mru_flyout();
                cx.notify();
            },
        );
        let dismiss_right = cx.listener(
            |this: &mut Shell,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<Shell>| {
                this.close_mru_flyout();
                cx.notify();
            },
        );
        let overlay = div()
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .occlude()
            .on_mouse_down(MouseButton::Right, dismiss_right)
            .on_mouse_down(MouseButton::Left, dismiss_left)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .items_start()
                    .pl(px(left))
                    .child(div().w(px(1.0)).h(px(down)))
                    .child(card.flex_none()),
            );
        Some(deferred(overlay).with_priority(21).into_any_element())
    }

    /// 记一条 MRU：去重、最近在前、最多 20 条。
    ///
    /// 用 `EqIgnoreCase`（只对 ASCII 生效，Windows 路径的盘符/目录名大小写本来就不敏感）；
    /// 中文路径没有大小写概念，退化成精确比较，正好也不会误合并。
    pub(crate) fn push_mru(&mut self, path: &str, cx: &mut Context<Self>) {
        let p = pc_core::session_store::norm_path(path);
        if p.is_empty() {
            return;
        }
        self.path_mru.retain(|x| !x.eq_ignore_ascii_case(&p));
        self.path_mru.insert(0, p);
        self.path_mru.truncate(pc_core::state::MAX_PATH_MRU);
        cx.notify();
    }

    /// 地址栏 Esc：放弃这次编辑，把框里的文字还原成当前路径。
    pub(crate) fn revert_addr(&mut self, side: Side, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else {
            return;
        };
        let current = if side == Side::Left {
            doc.path0().clone()
        } else {
            doc.path1().clone()
        };
        // `Esc` = 放弃这次编辑（不是"接受一个错值"）：标记一起清掉，
        // 下一帧的同步逻辑照常把框里的字对齐到真实路径。
        self.reject_refocus = None;
        self.set_addr_text(side, &current, cx);
        cx.notify();
    }

    /// 地址栏（04-§7.1）：**旧栈的单行布局**。
    ///
    /// ```text
    /// 左: [D:\Tools\…▾] [浏览…]    [⇄]    右: [G:\Tools\…▾] [浏览…]
    /// ```
    ///
    /// 三条都是踩过的：
    /// 1. **单行、左右各一半**（两个 `flex_1`），不是上下两行。旧栈
    ///    `TFolderPage.LayoutAddressBar` 就是按"半宽 − 标签 − 浏览按钮"算的；
    ///    两行形态在 640 宽的窗口里把地址栏顶到 60px 高，表格白少三行。
    /// 2. **标签与浏览按钮按字号量宽**（`small * 2.9` / 内容 + 内边距），不写死像素。
    ///    定稿 04-§7.1 明写这条：英文 `Left:` / `Browse...` 比中文长，写死 26px
    ///    会被裁成 `Lef`（旧栈截图当场撞过）。两侧取同一宽度，左右两栏才对得齐。
    /// 3. 路径框是**下拉框的样子**（边框 + 底色 + 右端三角）但这一版还不能编辑：
    ///    点它给一句说明。做成"看着能输入、点了没反应"比没有这个框更糟。
    pub(crate) fn address_bar(
        &self,
        theme: Theme,
        metrics: crate::Metrics,
        window: &Window,
        doc: &CompareDoc,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();
        let pad = metrics.cell_padding_x.value();
        // 标签宽度 = **文字本身多宽**（取两侧的较大者，好让左右两栏对齐）。
        //
        // 原来写的是 `small * 2.9`（两个字宽 + 一点余量）：中文「左」只有半个宽，
        // 那个常数就等于凭空塞了一格半的空白，再加上框与标签之间的间距，
        // 文字离输入框远得像两件事（2026-11-07 搭档实报）。
        // 英文 "Left"/"Right" 比中文宽，所以仍然取两者的最大值，不各算各的。
        let label_w = [keys::HOME_LEFT, keys::HOME_RIGHT]
            .into_iter()
            .map(|k| crate::toolbar::text_width(&self.i18n.t(k), small))
            .fold(0.0_f32, f32::max)
            + small * 0.2;
        let box_h = small * 2.0;

        // ⇄ 两页都要（B 2026-11-11 的口径）：文本页把左右两个**文件**换过来。
        // 04-§7.1 当时只写了文件夹页，但文本页也有地址栏——有地址栏却没有 ⇄ 是半套。
        let show_swap = matches!(doc.kind(), ModuleKind::Folder | ModuleKind::Text);

        let mut row = div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .flex_none()
            .gap(px(gap))
            .pl(px(pad * 2.5))
            // 右边多让出**竖向滚动条**那一条（只有文本页有）：左右两半各 `flex_1`，
            // 中间的 ⇄ 落在这一行的正中；而表格里结果列在两栏文字区的正中——
            // 那边右端被滚动条吃掉 10px，这边不跟着让，⇄ 会比结果列偏右 5px。
            .pr(px(pad * 2.5
                + if matches!(doc.kind(), ModuleKind::Text) {
                    10.0_f32
                } else {
                    0.0
                }))
            .py(px(gap / 2.0))
            .border_b_1()
            .border_color(rgb(theme.color(Role::Divider)));

        // **按显示顺序排**：`pos` 是屏幕上第几格，`side` 是它的**名字**（数据侧）。
        //
        // 交换之后左格显示的是名字 1（右文件）：标签、路径、问题标记全跟着名字走，
        // 所以这里只需要"把两个名字按 `shown` 排列"，一行数据都不用动。
        let order: [Side; 2] = {
            let sh = doc
                .text_view_ref()
                .map(|v| v.read(cx).page().shown())
                .unwrap_or([0, 1]);
            [
                if sh[0] == 0 { Side::Left } else { Side::Right },
                if sh[1] == 0 { Side::Left } else { Side::Right },
            ]
        };
        for (pos, side) in order.into_iter().enumerate() {
            let (label_key, path, problem) = match side {
                Side::Left => (keys::HOME_LEFT, doc.path0().clone(), doc.problem0()),
                Side::Right => (keys::HOME_RIGHT, doc.path1().clone(), doc.problem1()),
            };
            let shown = if path.is_empty() {
                self.i18n.t(keys::CMP_NO_PATH).to_string()
            } else {
                path.clone()
            };
            // 只留颜色，不留句子（句子改走弹窗与表格区占位，见 `commit_addr`）。
            let path_color = match problem {
                None => Role::TextPrimary,
                Some(PathProblem::Empty) => Role::TextDisabled,
                Some(_) => Role::Danger,
            };

            // 浏览：系统对话框**不能在 gpui 的更新闭包里同步弹**。
            //
            // 同步调用会让对话框的嵌套消息循环在当前 `App` 借用还没结束时
            // 继续分派 gpui 事件/定时任务（文本页 4 秒心跳就会在这时醒来），
            // 重入 `borrow_mut` → `RefCell already borrowed` panic，panic 穿过
            // Win32 回调（不能 unwind）直接终止进程——2026-12-16 搭档实报
            // "点浏览、什么都不做也退出"。
            //
            // 所以丢到后台线程弹（对话框自己在该线程跑模态循环，owner 仍会把
            // 主窗禁掉），结果回来后在前台更新闭包里再改状态。
            let browse = cx.listener(
                move |this: &mut Shell,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    if this.picker_busy {
                        return;
                    }
                    let kind = this
                        .active_doc()
                        .map(|d| d.kind())
                        .unwrap_or(ModuleKind::Folder);
                    let hwnd = this.main_hwnd;
                    // 记下是哪条会话：用户可能在对话框开着时切走，回来不能写错会话。
                    let session = this.session.active();
                    this.picker_busy = true;
                    cx.spawn(async move |this, cx| {
                        let picked = cx
                            .background_executor()
                            .spawn(async move {
                                if kind == ModuleKind::Text {
                                    pc_platform::picker::pick_file(hwnd)
                                } else {
                                    pc_platform::picker::pick_folder(hwnd)
                                }
                            })
                            .await;
                        let _ = this.update(cx, |shell, cx| {
                            shell.picker_busy = false;
                            if shell.session.active() != session {
                                return;
                            }
                            if let Some(path) = picked {
                                // 与手输回车同一条路：填进框 → `commit_addr`（校验、MRU、
                                // 文本重开视图 / 文件夹重扫都由它按会话类型处理）。
                                shell.set_addr_text(side, &path, cx);
                                shell.commit_addr(side, cx);
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                },
            );
            // 路径框：**真输入框**（P5）。走 `TextField` 就自动接上平台 IME
            // （`marked` 那段组字、光标、选区全在它里面），不再自己写一套键盘处理。
            let idx = if side == Side::Left { 0 } else { 1 };
            let input = doc.addr_inputs()[idx].clone();
            // 回车提交 / Esc 还原。挂在**外层容器**上而不是输入框上：
            // `TextField` 自己的 `on_key` 只管编辑（enter 在单行模式下不处理），
            // 冒泡到这里再决定"这一下回车是什么意思"。
            let addr_key = cx.listener(
                move |this: &mut Shell,
                      ev: &KeyDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    match ev.keystroke.key.as_str() {
                        "enter" => {
                            this.commit_addr(side, cx);
                            // **必须掐断**：不拦的话这一下回车还会被表格当成
                            // "重命名 / 进入目录"，等于一次回车干了两件事。
                            cx.stop_propagation();
                        }
                        "escape" => {
                            this.revert_addr(side, cx);
                            cx.stop_propagation();
                        }
                        _ => {}
                    }
                },
            );

            // 拖一个路径到框上 = 填进这一侧并提交（P5）。
            //
            // 窗口级的拖放只认"两个路径"（拖两个才是"想比这两样"），
            // 拖到某个框上则有明确的归属：就是要换这一侧。
            let addr_drop = {
                let weak = cx.entity().downgrade();
                move |paths: &ExternalPaths, _w: &mut Window, cx: &mut App| {
                    let files: Vec<std::path::PathBuf> = paths.paths().to_vec();
                    let Some(first) = files.first().cloned() else {
                        return;
                    };
                    let text = first.to_string_lossy().replace('\\', "/");
                    weak.update(cx, |this: &mut Shell, cx| {
                        this.set_addr_text(side, &text, cx);
                        this.commit_addr(side, cx);
                        cx.notify();
                    })
                    .ok();
                }
            };
            let mut field = div()
                .flex_1()
                .min_w(px(0.0))
                .h(px(box_h))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(gap / 2.0))
                .px(px(pad))
                .rounded(px(3.0))
                .bg(rgb(theme.color(Role::Surface)))
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .overflow_hidden()
                .on_key_down(addr_key)
                .on_drop(addr_drop);
            match &input {
                Some(inp) => {
                    // 文字与路径同步：**没聚焦时才覆盖**。聚焦时用户可能正打到一半，
                    // 一覆盖就等于把他刚敲的字抹掉（这一条不写，表现是"打了一个字就没了"）。
                    let focused = inp.read(cx).focus_handle().is_focused(window);
                    // 被打回的那一串**不许被同步回去**：提示框开着（或刚关掉还没
                    // 还回焦点）的那几帧里 `focused` 是假的，照同步就等于把用户
                    // 刚打的字抹成原路径——他看到的会是自己没打过的内容。
                    let pending = self.reject_refocus.as_ref() == Some(&inp.read(cx).focus_handle());
                    if !focused && !pending && inp.read(cx).text() != shown {
                        inp.update(cx, |f, cx| f.set_text(shown.clone(), cx));
                    }
                    // ⚠ `overflow_hidden` 不能省：输入框里的文字只被外层裁到框边，
                    // 而三角就压在这条框里 —— 长路径会从三角底下透出来，
                    // 看着像"字重影"（2026-11-07 搭档实报）。裁在三角左边为止。
                    field = field.child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .child(inp.clone()),
                    );
                }
                // 极端情况（会话不是从 `open_compare` 建的）：退回只读文字，
                // 不让地址栏整块消失。
                None => {
                    field = field.child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .font_family(self.content_family.clone())
                            .text_size(px(self.content_size))
                            .text_color(rgb(theme.color(path_color)))
                            .child(shown),
                    );
                }
            }
            // **不再往框里塞错误句子**（2026-11-07 搭档定）：句子与路径抢同一条框，
            // 路径一长就糊成一团。错误改走两个出口——提交时的弹窗（`commit_addr`）、
            // 两侧都不可用时表格区的占位文案（`compare_page`）。这里只留红色路径文字，
            // 那是"这一侧有问题"的标记，不占额外位置。
            // 三角 = MRU 下拉（P5）。给它一个可点的小方块，光画个 6px 的三角
            // 是点不中的（工具栏那颗三角踩过同样的坑）。
            let open_mru = cx.listener(
                move |this: &mut Shell,
                      ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    let (x, y) = (f32::from(ev.position.x), f32::from(ev.position.y));
                    // 卡片**右缘对齐框右缘**：点击点在三角里，框右缘 ≈ 点击点 + 一点；
                    // 宽度取 `mru_card_w` 那唯一一份算式（两处各写一份必漂）。
                    let left = x + small * 0.3 - mru_card_w(small);
                    this.open_mru_flyout(left, y, side, cx);
                },
            );
            field = field.child(
                div()
                    .flex_none()
                    .h_full()
                    .flex()
                    .items_center()
                    // 与输入框同底色：三角这一格是**压在文字上面的**，
                    // 透明底就等于让字从三角形里透出来。
                    .bg(rgb(theme.color(Role::Surface)))
                    .pl(px(small * 0.1))
                    .pr(px(small * 0.25))
                    .child(crate::paint::caret_down(
                        theme.color(Role::TextSecondary),
                        small * 0.5,
                    ))
                    .on_mouse_down(MouseButton::Left, open_mru),
            );

            let half = div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_row()
                .items_center()
                // 这一栏内部（标签 / 输入框 / 浏览）挨紧一点：标签是这一栏的
                // 前缀，不是独立的一格。外层的两栏间距仍然是 `gap`。
                .gap(px(small * 0.4))
                .child(
                    div()
                        .flex_none()
                        .w(px(label_w))
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextSecondary)))
                        .child(self.i18n.t(label_key).to_string()),
                )
                .child(field)
                .child(
                    // 浏览按钮：拖放照顾"手边有窗口"的人，这个按钮照顾
                    // "从我的电脑一层层点进去"的人。宽度由文字 + 内边距决定。
                    div()
                        .flex_none()
                        .h(px(box_h))
                        .flex()
                        .items_center()
                        .px(px(pad))
                        .rounded(px(3.0))
                        .bg(rgb(theme.color(Role::Surface)))
                        .border_1()
                        .border_color(rgb(theme.color(Role::Border)))
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::Accent)))
                        .child(self.i18n.t(keys::CMP_BROWSE).to_string())
                        .on_mouse_down(MouseButton::Left, browse),
                )
                // 「保存」：**每一侧一颗**，只存这一侧（与工具栏那颗"存脏的几侧"不同）。
                // 挂在 `half` 里面而不是行的兄弟：`half` 是 `flex_1`，⇄ 才落在行正中，
                // 而 ⇄ 必须跟表格那列结果符号竖直对齐（B 2026-11-11 的原文）。
                .children((doc.kind() == ModuleKind::Text).then(|| {
                    // 脏了才亮：干净时按下去什么都写不出去，亮着就是骗人。
                    // 脏标记去问**编辑器**（权威在它那儿），页面不存副本。
                    let side_idx = if side == Side::Left { 0 } else { 1 };
                    let dirty = doc
                        .text_view_ref()
                        .map(|v| v.read(cx).page().is_dirty(side_idx))
                        .unwrap_or(false);
                    // 只存这一侧（与工具栏那颗"存脏的几侧"不同，见上面的注记）。
                    let save_click = cx.listener(
                        move |this: &mut Shell,
                              _ev: &MouseDownEvent,
                              _w: &mut Window,
                              cx: &mut Context<Shell>| {
                            this.save_text_side(side_idx, cx);
                            cx.notify();
                        },
                    );
                    let label = self.i18n.t(keys::CMD_TEXT_SAVE).to_string();
                    let mut b = div()
                        .flex_none()
                        .h(px(box_h))
                        .flex()
                        .items_center()
                        .px(px(pad))
                        .rounded(px(3.0))
                        .text_size(px(small))
                        .child(label);
                    if dirty {
                        b = b
                            .bg(rgb(theme.color(Role::Accent)))
                            .text_color(rgb(theme.color(Role::TextOnAccent)))
                            .on_mouse_down(MouseButton::Left, save_click);
                    } else {
                        b = b
                            .bg(rgb(theme.color(Role::Surface)))
                            .border_1()
                            .border_color(rgb(theme.color(Role::Border)))
                            .text_color(rgb(theme.color(Role::TextDisabled)));
                    }
                    b.into_any_element()
                }));
            row = row.child(half);

            // ⇄ 夹在左右两半中间（旧栈就是 `cAddrEdge + half` 这个位置）。
            if pos == 0 && show_swap {
                let swap = cx.listener(
                    |this: &mut Shell,
                     _ev: &MouseDownEvent,
                     _w: &mut Window,
                     cx: &mut Context<Shell>| {
                        // 与工具栏「交换」同一条命令：两处各写一份动作就迟早不一样。
                        this.dispatch(pc_core::command::CommandId::SwapSides, cx);
                        cx.notify();
                    },
                );
                // 槽宽 = 中缝宽度（与正文中间那一列同一个数），按钮在槽里居中：
                // 按钮中心于是与中缝中心水平对齐，换字号也不会再错开
                // （写死 box_h 时两者各自为政，2026-11-16 搭档实报）。
                row = row.child(
                    div()
                        .flex_none()
                        .w(px((self.content_size * 1.8)))
                        .h(px(box_h))
                        .flex()
                        // 用**左内边距**定位（居中会落在半像素上，差 1px 就是取整来的）。
                        // 槽宽 = 中缝宽（`content_size*1.8`），按钮在槽里居中。
                        // 文本页地址栏在导航条右边、正文也在导航条右边：两者同宽同基准，
                        // 两半分割点自然正对正文中缝，不再需要额外微调。
                        .justify_start()
                        .pl(px(((self.content_size * 1.8) - box_h) / 2.0))
                        .child(
                    div()
                        .flex_none()
                        .w(px(box_h))
                        .h(px(box_h))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(3.0))
                        .bg(rgb(theme.color(Role::Surface)))
                        .border_1()
                        .border_color(rgb(theme.color(Role::Border)))
                        .child(crate::paint::tool_icon(
                            crate::paint::ToolIcon::Swap,
                            theme.color(Role::TextSecondary),
                            small,
                        ))
                        .on_mouse_down(MouseButton::Left, swap),
                        ),
                );
            }
        }

        // 地址框（`X%-Y-Z`）不在这儿：它搬到**工具栏最右**那一格了
        // （2026-11-21 搭档定："地址栏最右边的位置地址放到工具栏里的最右边"）。
        // 同一个方法 `text_addr_widget` 装配，两处只此一份。
        row.into_any_element()
    }

    /// 位置地址框：`X%-Y-Z`（文本页才有；回车跳转）。
    ///
    /// 为什么单独一个框而不是复用路径框：路径回答"打开哪个文件"，
    /// 地址回答"看到文件的哪一处"，两件事挤一个框，回车该做哪件事就说不清了。
    ///
    /// 位置在**工具栏最右**（不是地址栏右端）：地址栏那一行左右各一半被两个
    /// 路径框占满，把"看到哪儿"塞在它们右边，读起来像第三个路径框。
    /// 地址框该说"左"还是"右"。
    ///
    /// `side_right` 是**名字**（false = 名字 0），`flipped` = 当前显示顺序是 `[1,0]`。
    /// 用户只认屏幕：交换之后名字 0 显示在右边，地址框就要说"右"。
    /// 名字 + 显示顺序 → **是不是显示在右边**（标签用）。
    pub(crate) fn addr_label_right(name: usize, flipped: bool) -> bool {
        (name & 1 == 1) ^ flipped
    }

    /// `Ctrl+G`：把焦点送进行号地址框（**跳转的唯一入口**就是那颗框）。
    pub(crate) fn focus_addr(&mut self, cx: &mut Context<Self>) {
        // E6b：新文本页地址框在 `TextView` 上（`Ctrl+G` 请它下一帧接焦点）。
        if let Some(v) = self.active_doc().and_then(|d| d.text_view()) {
            v.update(cx, |tv, _| tv.mark_addr_focus());
            cx.notify();
            return;
        }
        cx.notify();
    }

    /// 打开「左 / 右」下拉（窗口坐标，与「差别▾」同一套定位法）。
    pub(crate) fn open_addr_menu(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        self.set_addr_menu(Some((x, y)));
        // 两级浮层叠在一起点哪层都别扭（与「差别▾」同一条）。
        self.close_menu();
        cx.notify();
    }

    pub(crate) fn close_addr_menu(&mut self) {
        self.set_addr_menu(None);
    }

    /// 行号地址看哪一栏（**名字** 0/1）。
    pub(crate) fn set_addr_side(&mut self, name: usize, cx: &mut Context<Self>) {
        if let Some(v) = self.active_doc().and_then(|d| d.text_view()) {
            v.update(cx, |tv, cx| {
                if tv.addr_side() != (name & 1) {
                    tv.flip_addr_side();
                }
                cx.notify();
            });
        }
        self.close_addr_menu();
        cx.notify();
    }

    /// 「左 / 右」下拉的卡片。两行、当前那一行打勾，点哪行切到哪侧。
    pub(crate) fn addr_menu_overlay(
        &self,
        theme: Theme,
        metrics: crate::Metrics,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (fx, fy) = self.addr_menu()?;
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();
        let cur_name = self
            .active_doc()
            .and_then(|d| d.text_view_ref())
            .map(|v| v.read(cx).addr_side())
            .unwrap_or(0);
        let card_w = small * 6.0;
        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .p_1()
            .w(px(card_w))
            .bg(rgb(theme.color(Role::SurfaceRaised)))
            .border_1()
            .border_color(rgb(theme.color(Role::Border)))
            .rounded_md()
            .text_size(px(small))
            .text_color(rgb(theme.color(Role::TextPrimary)));
        // 两项的文字按**显示**说（交换后名字 0 写"右"），勾选仍按**名字**——
        // 勾在"右"上，表示"我选的是现在显示在右边的那一栏"，正是用户的意思。
        let flipped = self
            .active_doc()
            .and_then(|d| d.text_view_ref())
            .map(|v| v.read(cx).page().shown()[0] == 1)
            .unwrap_or(false);
        for name in [0usize, 1] {
            let checked = name == cur_name;
            let label = if Self::addr_label_right(name, flipped) {
                self.i18n.t(keys::HOME_RIGHT).to_string()
            } else {
                self.i18n.t(keys::HOME_LEFT).to_string()
            };
            let row_bg = if checked {
                Role::SurfaceAlt
            } else {
                Role::SurfaceRaised
            };
            card = card.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap))
                    .px_2()
                    .h(px(small * 1.7))
                    .rounded(px(3.0))
                    .bg(rgb(theme.color(row_bg)))
                    .child(div().flex_1().child(label))
                    .children(checked.then(|| {
                        div()
                            .text_color(rgb(theme.color(Role::Accent)))
                            .child("\u{2713}")
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this: &mut Shell, _ev, _w, cx| {
                            this.set_addr_side(name, cx);
                        }),
                    ),
            );
        }
        let view = window.viewport_size();
        let win_w = f32::from(view.width);
        let left = fx.min((win_w - card_w - gap).max(0.0));
        let down = fy.max(0.0);
        let dismiss_left = cx.listener(
            |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                this.close_addr_menu();
                cx.notify();
            },
        );
        let dismiss_right = cx.listener(
            |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                this.close_addr_menu();
                cx.notify();
            },
        );
        let overlay = div()
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .occlude()
            .on_mouse_down(MouseButton::Right, dismiss_right)
            .on_mouse_down(MouseButton::Left, dismiss_left)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .items_start()
                    .pl(px(left))
                    .child(div().w(px(1.0)).h(px(down)))
                    .child(card.flex_none()),
            );
        Some(deferred(overlay).with_priority(22).into_any_element())
    }

    /// 诊断：命令行指定视图过滤器（等价于点工具栏那三个按钮之一）。
    ///
    /// dump 模式没有事件循环可等，所以同步投影；界面走 `set_filter`（后台）。
    /// 诊断：`<相对路径>:<秒>` —— 把该行基线前移 N 秒。
    ///
    /// 等价于"上次载入时这个文件是 N 秒前的样子，之后被改过"。
    /// 进程内造不出"改文件"，所以直接改基线——判的是比较逻辑，不是读盘。
    /// 诊断：`<left|right>:<路径>` —— 等价"打进地址栏 + 回车"。
    ///
    /// 走 `commit_addr`：判据验的就是那一条路（规范化、重扫、自动保存、MRU）。
    /// 键盘输入本身由 `TextField` 的 IME 通路负责，`s24a` 已经单独验过；
    /// 这里替的是"回车那一下"——判据合成不了真的按键。
    pub(crate) fn diag_addr(&mut self, spec: &str, cx: &mut Context<Self>) {
        let Some((side, path)) = spec.split_once(':') else {
            return;
        };
        let side = if side.eq_ignore_ascii_case("right") {
            Side::Right
        } else {
            Side::Left
        };
        self.set_addr_text(side, path, cx);
        self.commit_addr(side, cx);
    }

}
