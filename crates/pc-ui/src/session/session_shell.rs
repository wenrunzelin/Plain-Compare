//! **会话打开 / 会话编辑窗壳层**（自 `compare.rs` 搬移，E7）：已开会话查找与激活、
//! 带规则打开、会话编辑窗的新建/编辑/保存收尾。页面命令（行选择/导航/展开）留在 `compare.rs`。

use std::rc::Rc;
use crate::compare::*;
use crate::Shell;
use gpui::*;
use pc_core::command::ModuleKind;
use pc_core::lang::keys;

impl Shell {
    /// 配置生效后的样式分发（会话域侧）：刷新开着的新建/编辑会话窗。
    pub(crate) fn restyle_session_editor(
        &mut self,
        style: &crate::ViewStyle,
        cx: &mut Context<Self>,
    ) {
        if let Some(handle) = self.edit_window {
            let s = style.clone();
            let _ = handle.update(cx, move |view, _w, cx| {
                view.set_style(&s, cx);
                cx.notify();
            });
        }
    }

    /// 主页第二站快捷键水道（薄转发：由会话控制器持管理器）。
    pub(crate) fn home_shortcut_channel(&mut self) -> Rc<crate::commands::PageReceiver> {
        self.session.home_shortcut_channel()
    }

    /// 会话意图入口：页级/编辑窗把一次最终意图送进来，由会话控制器协调落库与打开。
    pub(crate) fn dispatch_session_intent(
        &mut self,
        intent: crate::session::ops::SessionIntent,
        cx: &mut Context<Self>,
    ) {
        use crate::session::ops::SessionIntent;
        match intent {
            SessionIntent::CancelEditor => {}
            SessionIntent::CommitEditor {
                target,
                draft,
                save_to_user,
                open,
            } => {
                let toolbar_hidden = self
                    .active_doc()
                    .map(|d| d.toolbar_hidden())
                    .unwrap_or(false);
                let now = pc_platform::clock::unix_now();
                let outcome = self
                    .session
                    .dispatch(
                        SessionIntent::CommitEditor {
                            target,
                            draft,
                            save_to_user,
                            open,
                        },
                        toolbar_hidden,
                        now,
                    );
                match outcome {
                    Err(_reject) => {
                        // 编辑窗自己已做逐格校验；这里仅防历史记录被并发删掉的极端情况。
                        cx.notify();
                    }
                    Ok(out) => {
                        if let Some(up) = out.update_open {
                            self.sync_open_doc_after_edit(up, cx);
                        }
                        if let Some(req) = out.open {
                            self.open_or_activate_ruled(
                                req.kind,
                                req.left,
                                req.right,
                                Some(req.rules),
                                cx,
                            );
                        }
                        cx.notify();
                    }
                }
            }
            // 主页/树的纯现场与记录动作：控制器 dispatch 后由调用入口重绘。
            other => {
                let now = pc_platform::clock::unix_now();
                let toolbar_hidden = self
                    .active_doc()
                    .map(|d| d.toolbar_hidden())
                    .unwrap_or(false);
                if self.session.dispatch(other, toolbar_hidden, now).map(|o| o.changed).unwrap_or(false) {
                    cx.notify();
                }
            }
        }
    }

    /// 编辑已有会话后，若同路径会话正开着：同步它的两侧/规则（页内刷新沿用原入口）。
    fn sync_open_doc_after_edit(
        &mut self,
        up: crate::session::controller::OpenDocUpdate,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.find_open(up.kind, &up.old_left, &up.old_right) {
            let active = self.session.active();
            let fs = self.fs.clone();
            if let Some(doc) = self.session.doc_mut(id) {
                // 页面现场修改只经文档页门面（字段在 folder 域内封装）。
                doc.apply_edit_update(
                    up.kind,
                    &up.left,
                    &up.right,
                    up.rules.clone(),
                    id == active,
                    fs.as_ref(),
                    self.dump_mode,
                );
            }
            // 编辑会话可能改了路径：文本会话的「退出前清备份」挂号改按新路径重挂。
            if up.kind == ModuleKind::Text {
                if let Some((l, r)) = self
                    .session
                    .doc(id)
                    .map(|d| (d.path0().clone(), d.path1().clone()))
                {
                    crate::session::controller::register_text_backup_work(self, id, &l, &r);
                }
            }
            if self.dump_mode {
                if id == active {
                    self.refresh_after_paths_changed(cx);
                    self.arm_auto_refresh(cx);
                }
            } else {
                let after = if id == active {
                    crate::folder::page::AfterValidate::RefreshActive
                } else {
                    crate::folder::page::AfterValidate::None
                };
                self.start_doc_validation(id, after, cx);
            }
        }
    }

    /// 找**已打开**的同一条会话（类型 + 规范化路径，口径同 `session_store::same_session`）。
    pub(crate) fn find_open(
        &self,
        kind: ModuleKind,
        left: &str,
        right: &str,
    ) -> Option<pc_core::command::SessionId> {
        self.session.find_open(kind, left, right)
    }

    pub(crate) fn open_or_activate(
        &mut self,
        kind: ModuleKind,
        left: String,
        right: String,
        cx: &mut Context<Self>,
    ) {
        self.open_or_activate_ruled(kind, left, right, None, cx);
    }

    /// 同 `open_or_activate`，但可以**带着规则**进来。
    ///
    /// 从历史条目打开一条会话时，它自己的规则要跟着上页面（不然界面上是默认值，
    /// 用户一改再一存，他当初设的规则就被默认值吃掉了）。
    pub(crate) fn open_or_activate_ruled(
        &mut self,
        kind: ModuleKind,
        left: String,
        right: String,
        rules: Option<pc_core::SessionRules>,
        cx: &mut Context<Self>,
    ) {
        if self.dump_mode {
            return self.open_or_activate_ruled_sync(kind, left, right, rules, cx);
        }
        // UI 模式：路径校验（is_dir/文本探针）交后台，校验回来再启动读文件/扫描（见 validate.rs）。
        let existing = self.find_open(kind, &left, &right);
        if let Some(id) = existing {
            self.activate_session(id, cx);
        } else {
            self.open_compare(kind, cx);
        }
        let restore_hidden = if existing.is_none() {
            self.session.catalog()
                .toolbar_hidden_of(kind2kind(kind), &left, &right)
        } else {
            None
        };
        let doc_id = self.session.active();
        if let Some(doc) = self.active_doc_mut() {
            let ignore_ws = if kind == ModuleKind::Text {
                pc_platform::diag::get().ignore_ws
            } else {
                None
            };
            // 只设路径并清场（不碰盘）；校验在后台，`probing` 挡住未校验就开页。
            doc.apply_open_async(kind, &left, &right, rules, ignore_ws, restore_hidden);
        }
        self.start_doc_validation(
            doc_id,
            crate::folder::page::AfterValidate::Open {
                existing: existing.is_some(),
                kind,
            },
            cx,
        );
        cx.notify();
    }

    /// 打开/激活同步路径（dump 模式/诊断同步路径）：行为与旧版一致。
    fn open_or_activate_ruled_sync(
        &mut self,
        kind: ModuleKind,
        left: String,
        right: String,
        rules: Option<pc_core::SessionRules>,
        cx: &mut Context<Self>,
    ) {

        let existing = self.find_open(kind, &left, &right);
        if let Some(id) = existing {
            self.activate_session(id, cx);
        } else {
            self.open_compare(kind, cx);
        }
        // 无论新建还是激活，都按当前磁盘重新校验一次（编辑期间盘可能变了）。
        let fs = self.fs.clone();
        // 视图状态（工具栏显隐）只在**新建**时按记录恢复：已开着的会话有自己的
        // 运行期状态，激活它不该被记录覆盖回去（用户刚切过的话就被打回原样了）。
        let restore_hidden = if existing.is_none() {
            self.session.catalog().toolbar_hidden_of(kind2kind(kind), &left, &right)
        } else {
            None
        };
        if let Some(doc) = self.active_doc_mut() {
            // **先规则后两侧**：规则决定判定档位，反过来的话第一次重建会用旧规则
            // 扫一遍再被覆盖，白读一次目录。
            let ignore_ws = if kind == ModuleKind::Text {
                pc_platform::diag::get().ignore_ws
            } else {
                None
            };
            doc.apply_open_sync(
                kind,
                &left,
                &right,
                rules,
                ignore_ws,
                restore_hidden,
                fs.as_ref(),
            );
        }
        self.remember_active(pc_platform::clock::unix_now());
        // 规则/会话可能刚换过：自动刷新按本会话规则的间隔重装（全局选项只影响新会话默认）。
        self.arm_auto_refresh(cx);
        // 路径定下来才动手。**两条线在这里分家**（B 的原样口径）：
        //   - 文件夹会话（含"比两个文件"那种单文件会话）→ 扫目录/建树；
        //   - 文本会话 → 读两个文件并比较。
        //
        // ⚠ 文本会话**不能**再走 `start_scan`：那会把它当目录扫一遍，结果是
        // "文本会话里出现一张一行的文件夹表格"，主页记录点开就是空的。
        //
        // 两种"比两个单文件"的会话在这里分开的**依据是 kind，不是"是不是文件"**：
        // 文件夹会话比两个文件时页面仍是那张合成行表格（编辑窗也是文件夹那个），
        // 文本会话才是文本页（编辑窗是文本那个）。混成一谈，主页里两类记录就分不清。
        let is_text = self
            .active_doc()
            .map(|d| d.kind() == ModuleKind::Text)
            .unwrap_or(false);
        if is_text {
            self.reload_text(cx);
            // 诊断：填一行大文本（新视图 set_row_text）。
            {
                let fills = pc_platform::diag::get().text_fill.clone();
                for (row, bytes) in fills {
                    if let Some(v) = self.active_doc().and_then(|d| d.text_view()) {
                        let text = "x".repeat(bytes);
                        v.update(cx, |tv, _| {
                            tv.page_mut().set_row_text(row, 0, &text);
                        });
                    }
                }
            }
            // 性能基准：批量造 N 条脏行（保存 1000 脏行预算探针；F2-9）。
            if let Some(n) = pc_platform::diag::get().text_dirty_rows {
                if let Some(v) = self.active_doc().and_then(|d| d.text_view()) {
                    v.update(cx, |tv, _| {
                        let _ = tv.page_mut().diag_make_dirty_rows(n);
                    });
                }
            }
            if let Some(side) = pc_platform::diag::get().text_save {
                let _ = self.save_text_side_now(side, cx);
            }
            // 诊断：走**用户按 Ctrl+S 那条路**（会真的弹出问句）。
            if let Some(side) = pc_platform::diag::get().text_save_ask {
                let _ = self.save_text_side(side.min(1), cx);
            }
            // 诊断：**存完之后**再跳一次。
            if let Some(target) = pc_platform::diag::get().scroll3_rows {
                if let Some(v) = self.active_doc().and_then(|d| d.text_view()) {
                    v.update(cx, |tv, _| tv.page_mut().goto_row(target));
                }
            }
            // 诊断：**第二次改动 + 第二次保存**。
            if let Some((row, text)) = pc_platform::diag::get().text_edit2.clone() {
                if let Some(v) = self.active_doc().and_then(|d| d.text_view()) {
                    v.update(cx, |tv, _| {
                        tv.page_mut().set_row_text(row, 0, &text);
                    });
                }
            }
            if pc_platform::diag::get().text_save2 {
                let side = pc_platform::diag::get().text_save.unwrap_or(0);
                let _ = self.save_text_side_now(side, cx);
            }
            // 诊断：替用户按 N 次「忽略空白」（走 `toggle_ignore_whitespace`
            // 同一个入口：改规则 + 整篇重判 + 记一句日志）。
            for _ in 0..pc_platform::diag::get().toggle_ignore_ws.unwrap_or(0) {
                self.toggle_ignore_whitespace(cx);
            }
        } else {
            self.start_scan(cx);
        }
        // 会话进栈就记一行。放在**这一处**而不是每个入口各记一次：
        // 拖放、命令行、从历史打开、编辑窗确认，四条路最后都走这里，
        // 各记一次必然有的记有的漏（第一版就是只有"从历史打开"记了）。
        let key = if existing.is_some() {
            keys::LOG_OP_OPENED
        } else {
            keys::LOG_OP_CREATED
        };
        let action = self.i18n.t(key).to_string();
        // 文件夹页日志是「对象路径 | 操作方式」；文本页仍是「对象 | 行地址 | 操作方式」。
        let line = if kind == ModuleKind::Folder {
            let (l, r) = self
                .active_doc()
                .map(|d| (d.path0().to_string(), d.path1().to_string()))
                .unwrap_or_default();
            let obj = self.folder_roots_label(&l, &r);
            self.log_folder_entry(&obj, &action)
        } else {
            self.log_entry_text("", "", &action)
        };
        self.log_op(line);
        cx.notify();
    }

    /// 打开会话编辑窗（模态、单例）。
    ///
    /// "单例"不是洁癖：两个编辑窗同时编辑同一条会话，就是两个工作副本各改一半，
    /// 后确定的覆盖先确定的。已经有窗口就把它提到前面来——**但类型必须跟着换**。
    pub(crate) fn open_session_editor(&mut self, kind: ModuleKind, cx: &mut Context<Self>) {
        // 预填一份"空会话"，但**规则取全局默认**——用户打开这一窗就该看到
        // 默认值（他不是被问"要不要填"，而是被给了一个可改的起点）。
        let prefill = crate::session::ops::Prefill {
            name: String::new(),
            left: String::new(),
            right: String::new(),
            description: String::new(),
            rules: self.default_rules(),
            target: crate::session::ops::EditTarget::New,
        };
        self.open_session_editor_with(kind, Some(prefill), cx);
    }

    /// 带预填地开编辑窗。`Some((左, 右, (哪份列表, 第几条)))` = 编辑已有会话。
    ///
    /// ⚠ 复用路径**必须连 `kind` 一起重设**：编辑窗是单例，开着"文件夹比较"窗时
    /// 点一条文本会话的「编辑」，只把它激活就等于弹错窗口（标题、选目录/选文件全错）。
    pub(crate) fn open_session_editor_with(
        &mut self,
        kind: ModuleKind,
        prefill: Option<crate::session::ops::Prefill>,
        cx: &mut Context<Self>,
    ) {
        let title = crate::session::ops::title_for(kind, &self.i18n);
        if let Some(handle) = self.edit_window {
            // 克隆一份给闭包：`update` 里拿走之后，下面"新建窗口"那条路还要用。
            let for_reset = prefill.clone();
            let reset = handle.update(cx, move |view, window, cx| {
                view.reset_to(kind, for_reset, window, cx);
                window.activate_window();
                cx.notify();
            });
            if reset.is_ok() {
                self.edit_kind = Some(kind);
                return;
            }
            // 窗口已经没了（用户直接关的，回调还没轮到）：句柄作废，往下新建。
            self.edit_window = None;
            self.edit_kind = None;
        }

        let shell = cx.entity().downgrade();
        let owner = self.main_hwnd;
        let fs = self.fs.clone();
        let theme = self.theme;
        let metrics = self.metrics;
        let ui_family = self.ui_family.clone();
        let content_family = self.content_family.clone();
        let content_size = self.content_size;
        let focus = cx.focus_handle();
        let tag = self.i18n.tag().to_string();

        // 尺寸按三页的内容给：规范页四行 + 比较页六行 + 过滤页六行，
        // 小到 330 高时比较页会被裁掉一半（规则页不是"确认一下"的地方，得看得全）。
        let bounds = WindowBounds::Windowed(Bounds::new(
            point(px(200.0), px(120.0)),
            size(px(780.0), px(600.0)),
        ));
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(bounds),
                titlebar: Some(TitlebarOptions {
                    title: Some(title.clone().into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                window.focus(&focus);
                // **系统级模态**：owner + 禁用主窗。这样"再点一次新建"也开不出第二个。
                pc_platform::modal::attach(owner, crate::hwnd_of(window));
                let (pack, _) = pc_core::lang::load(&tag, None);
                cx.new(|cx| {
                    crate::session::ops::SessionEditWindow::new(
                        kind,
                        fs,
                        pack,
                        theme,
                        metrics,
                        ui_family,
                        content_family,
                        content_size,
                        focus,
                        shell,
                        cx,
                    )
                })
            },
        );
        if let Ok(handle) = opened {
            self.edit_window = Some(handle);
            self.edit_kind = Some(kind);
            // 新建出来的窗口也要预填（编辑已有会话、但刚才没有窗口的情况）。
            if let Some(p) = prefill {
                let _ = handle.update(cx, |view, window, cx| {
                    view.reset_to(kind, Some(p), window, cx);
                });
            }
        }
    }

    /// 编辑一条**已有**会话：开同一个编辑窗，预填两侧，确定后写回记录。
    pub(crate) fn open_session_editor_for(
        &mut self,
        saved: bool,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let rec = if saved {
            self.session.catalog().saved().get(index).cloned()
        } else {
            self.session.catalog().auto().get(index).cloned()
        };
        let Some(rec) = rec else {
            return;
        };
        let kind = kind2module(rec.kind);
        // 类型取自**记录本身**（不是当前页面、也不是上一个编辑窗的类型）。
        self.open_session_editor_with(
            kind,
            Some(crate::session::ops::Prefill {
                name: rec.name.clone(),
                left: rec.left.clone(),
                right: rec.right.clone(),
                description: rec.description.clone(),
                rules: rec.rules.clone(),
                target: crate::session::ops::EditTarget::Existing(saved, index),
            }),
            cx,
        );
    }
}
