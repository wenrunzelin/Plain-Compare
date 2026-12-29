//! **比较页渲染 / Dump**（自 compare.rs 纯搬移，E7）：`compare_page` / `back_home_button` /
//! `scan_overlay` / `log_panel` / `dump_compare`。行为不变；文本页与文件夹页共用这层壳。

use crate::*;
use crate::compare::*;

/// 比较页底部「日志」面板的页级现场（文本/文件夹共用一套展示件）。
///
/// 展开态 + 滚动句柄 + 拖动状态；滚动条拖动状态必须每条一份，不许共用。
pub(crate) struct LogPanelState {
    pub open: bool,
    pub scroll: gpui::ScrollHandle,
    pub bar_drag: std::rc::Rc<crate::scroll::DragState>,
}

impl LogPanelState {
    pub(crate) fn new() -> Self {
        Self {
            open: false,
            scroll: gpui::ScrollHandle::new(),
            bar_drag: crate::scroll::DragState::shared(),
        }
    }
}

impl Shell {
    /// 比较页的 dump。S17 的判据（`loaded` / `kind`）都从这里出。
    pub(crate) fn dump_compare(&self) -> serde_json::Value {
        let doc = self.active_doc();
        serde_json::json!({
            "showing": self.showing_compare(),
            "kind": doc.map(|d| d.kind().key()),
            "left": doc.map(|d| d.path0().clone()),
            "right": doc.map(|d| d.path1().clone()),
            "left_problem": doc.and_then(|d| d.problem0()).map(PathProblem::tag),
            "right_problem": doc.and_then(|d| d.problem1()).map(PathProblem::tag),
            "loaded": doc.map(|d| d.loaded()).unwrap_or(false),
            // 工具栏藏没藏（P6：按会话记住，重启后应当保持）。
            "toolbar_hidden": doc.map(|d| d.toolbar_hidden()).unwrap_or(false),
            // 文本会话的规则。判"从历史打开带上了记录里的编码/阈值"用——
            // 只比 `left/right` 看不出规则有没有跟着上来。
            "text": doc.map(|d| serde_json::json!(d.rules().text)),
            // 历史记录：条数 + **每条会话自己的视图状态**。
            // 判"切换后有没有写回记录"（P6 的"按会话记住"）只能看这里——
            // 落盘发生在退出时，dump 模式不写 state。
            "store": {
                "saved": self.session.catalog().saved_count(),
                "auto": self.session.catalog().auto_count(),
                "records": self
                    .session.catalog()
                    .saved()
                    .iter()
                    .chain(self.session.catalog().auto().iter())
                    .map(|r| serde_json::json!({
                        "left": r.left,
                        "right": r.right,
                        "toolbar_hidden": r.toolbar_hidden,
                    }))
                    .collect::<Vec<_>>(),
            },
            // 工具栏与表格右键菜单：**自绘的东西只能自己报**。
            // 判据据此断言"14 个按钮 + 6 条分隔符、顺序与命令表同源"
            // 与"复制族按点中侧只露一项"。
            "toolbar": crate::toolbar::dump(
                &self.i18n,
                self.theme.font_size(FontRole::Small),
                self.command_context()
            ),
            // 「打开会话…」二级菜单的内容（不受开合影响，随时可读）。
            "session_menu": self.session_rows_json(),
            // 11 档视图过滤器：判据断言顺序、分组、图标掩码与「下拉 9 项」。
            "filters": self.dump_filters(),
            // 查找条：位置（在帮助按钮右边）+ 从左到右的顺序 + 各按钮的键。
            "find_bar": self.dump_find_bar(),
            "ctx_menu": self.dump_ctx_menu(),            // 会话编辑窗开着没有：判"新建先弹编辑窗"用（不泄漏窗内内容）。
            "edit_open": self.edit_window.is_some(),
            // 编辑窗是哪种类型：判"点文本会话弹的是文本编辑窗"用。
            "edit_kind": self.edit_kind.map(|k| k.key()),
            // 窗口化：总行数 vs 这一帧真正构造的行数。
            // 判据盯的是"后者不随前者增长"——十万行时它应该还是个位数。
            "table": {
                "rows_total": doc.map(|d| d.rows().len()).unwrap_or(0),
                "rows_rendered": doc.map(|d| d.table_rows_rendered()).unwrap_or(0),
                // 这一次投影切成了几批。判"两万行会不会真的分两批"用——
                // 只看 rows_total 分不出"一批推完"和"分两批推完"。
                "project_batches": self.project_batches(),
                "row_height": self.metrics.row_height.value(),
                // 滚动几何（临时诊断）：确认 uniform_list 的 base_handle 到底有没有
                // 维护 max_offset —— 自绘滚动条画不画得出来取决于它。
                "scroll": {
                    "offset": doc.map(|d| d.compare_scroll_metrics().0).unwrap_or(0.0),
                    "max_offset": doc.map(|d| d.compare_scroll_metrics().1).unwrap_or(0.0),
                    "bounds_h": doc.map(|d| d.compare_scroll_metrics().2).unwrap_or(0.0),
                },
            },
            // P4：特别差异登记表（判据要断言"连按两次刷新标记不许少"）。
            "suspects": doc
                .map(|d| {
                    d.tree_marks_list()
                        .into_iter()
                        .map(|(rel, kind)| serde_json::json!({ "rel": rel, "kind": kind }))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
            "marks_newly": doc.map(|d| d.tree_marks_newly()).unwrap_or(0),
            // 操作日志：判据要读"没有差异项 / 已从头继续 / 没有匹配项"这三句——
            // 措辞在截图上分不清，只能从数据里读。
            "log": doc.map(|d| d.log().texts()).unwrap_or_default(),
            // 树：行序列 + 计数 + 展开集。判据要能断言"折叠后这几行、展开后那几行"，
            // 只报总数看不出顺序对不对。
            "tree": doc.map(|d| serde_json::json!({
                "filter": d.filter().key(),
                // P0：判据读 `selected`（行+侧别）与 `cursor`。
                "selection": d.sel().dump(),
                // P7a：最近一次算法选择的回执（模式 / 侧 / 选中数 / 新展开的目录数）。
                "select": d.last_select().map(|(m, s, n, e)| serde_json::json!({
                    "mode": m, "side": s, "count": n, "expanded": e
                })),
                // 被过滤规则挡掉的条目数：判据据此断言"规则真的命中过"。
                "skipped": { "files": d.tree_skipped().0, "dirs": d.tree_skipped().1 },
                "expanded": d.expanded().len(),
                "dummy": d.dummy(),
                "counts": {
                    "total": d.counts().total,
                    "same": d.counts().same,
                    "diff": d.counts().diff,
                    "left_only": d.counts().only0,
                    "right_only": d.counts().only1,
                    "special": d.counts().special,
                    "containers": d.counts().containers,
                },
                // 人工标记（精确比较比出"不相同"的那一对）还留着几条。
                // 刷新不丢、条件变了才解除——判据要能看见这个数。
                "special_pairs": d.tree_special_pairs_len(),
                // 只导前 80 行：dump 是给判据读的，整棵树十万行会把状态文件撑爆。
                // 顺序断言看前 80 行足够——树的问题（少一层、错一位）前几行就露。
                "rows": d.rows().iter().take(80).map(|r| serde_json::json!({
                    "rel": r.rel_path,
                    "depth": r.depth,
                    "kind": r.row_kind.key(),
                    "rel_kind": r.rel.key(),
                    "left": r.left_disp.key(),
                    "right": r.right_disp.key(),
                    "children": r.has_children,
                    "open": r.expanded,
                })).collect::<Vec<_>>(),
            })),
        })
    }


    /// 空状态旁边那颗「回到主页」。
    ///
    /// 样式**照抄主页那两个入口**（`home::quick_panel` 的 `big_button`）：
    /// 同一档高度（`row_height × 3`）、同样的白底细边、同样的强调色字。
    /// 空状态是个死路，出路得长得像"能点的东西"；自己另画一颗小按钮，
    /// 只会像一句可选的注释（2026-11-21 搭档："这个按钮好别扭"）。
    ///
    /// 与工具栏那颗「主页」走**同一条命令**（`CommandId::BackHome`）：
    /// 两处各写一份"回主页"的动作，迟早一处忘了清浮层、另一处忘了收会话。
    pub(crate) fn back_home_button(&self, theme: &Theme, metrics: crate::Metrics, cx: &mut Context<Self>) -> AnyElement {
        let body = theme.font_size(FontRole::Body);
        let small = theme.font_size(FontRole::Small);
        let btn_h = metrics.row_height.value() * 3.0;
        let btn_min_w = small * 8.0;
        let label = self
            .i18n
            .t(pc_core::command::CommandId::BackHome.name_key())
            .to_string();
        div()
            .flex_none()
            .whitespace_nowrap()
            .ml(px(small * 1.2))
            .h(px(btn_h))
            .min_w(px(btn_min_w))
            .px_4()
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .bg(rgb(theme.color(Role::Surface)))
            .border_1()
            .border_color(rgb(theme.color(Role::Border)))
            .text_size(px(body))
            .text_color(rgb(theme.color(Role::Accent)))
            .cursor_pointer()
            .child(label)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this: &mut Shell, _ev, _w, cx| {
                    this.dispatch(pc_core::command::CommandId::BackHome, cx);
                    cx.notify();
                }),
            )
            .into_any_element()
    }


    /// 比较页。
    pub(crate) fn compare_page(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let metrics = self.metrics;
        let body = theme.font_size(FontRole::Body);

        let Some(doc) = self.active_doc() else {
            // 数据没了但栈还在：说明两处状态脱节。宁可回主页，也不画一张假页面。
            return self.home_page(cx);
        };

        let hint = if doc.loaded() {
            keys::CMP_READY
        } else if doc.kind() == ModuleKind::Text {
            keys::CMP_HINT_TEXT
        } else {
            keys::CMP_HINT_FOLDER
        };
        // 文本页导航条：**壳层页面装配**放在工具栏正下方、地址栏左边（紧贴两者）；
        // 它纵向贯穿地址栏与正文两行——地址栏因此在导航条右边、与正文同一宽度基准，
        // ⇄ 槽中心自然对准正文中间状态列。
        let text_nav = if doc.kind() == ModuleKind::Text {
            doc.text_view_ref()
                .map(|v| v.update(cx, |tv, cx| tv.nav_strip_el(cx)))
        } else {
            None
        };

        // 会话页**永远满屏**（旧栈口径）：树只在主页出现，收起树 = 收起整个树视图。
        // 如果这里也挂树，表格会窄掉一整栏，工具栏 15 个按钮在 900 宽的窗口里排不下。
        div()
            .relative()
            .flex_1()
            // **`min_h(0)` + `overflow_hidden` 都不能省**：这一列的最后两个孩子是
            // 日志面板与状态栏。没有 `min_h(0)` 时，这一页的"最小高度"是子元素
            // 最小高度之和（表格/正文那一块被内容撑住），窗口缩小时它不肯缩，
            // 多出来的那截连状态栏一起被**裁到窗口外**——表现就是"窗口缩小后
            // 状态栏不见了，非得把窗口拉回原来的高度才出现"（2026-11-21 实报）。
            .min_h(px(0.0))
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            // 04-§1.1 的竖排顺序：**标签栏 → 工具栏 → 地址栏 → 表格**。
            // 标签栏紧跟菜单栏：它回答"我现在在哪条会话"，属于窗口级的东西；
            // 塞在地址栏/工具栏下面会被当成页面内容，切会话时还得往下找。
            .children(crate::Shell::tabs_panel(self, theme, metrics, cx))
            // 工具栏只在文件夹比较页出现（文本页有自己的一套，还没做）。
            // 藏起来就整行不画：地址栏顺势上移，表格多两行。
            // 工具栏：两页各有自己的一套，但**位置是同一个**（标签栏之下、地址栏之上）。
            // 文本页那 13 颗原来画在页面内部 → 会被地址栏压在下面（2026-11-14 搭档指出）。
            .children(match doc.kind() {
                ModuleKind::Folder if !doc.toolbar_hidden() => {
                    Some(self.toolbar(theme, metrics, doc.filter(), cx))
                }
                // 文本页工具栏同样受「视图 → 工具栏」控制（按会话记住的显隐）。
                ModuleKind::Text if !doc.toolbar_hidden() => doc
                    .text_view_ref()
                    .map(|view| self.text_view_toolbar(view, theme, metrics, window, cx)),
                _ => None,
            })
            // 内容块：**左导航条、右地址栏+正文**（照 B 的 `text_page` 装配）。
            // 导航条从工具栏正下方起、纵向贯穿地址栏与正文（紧贴工具栏）；
            // 地址栏与正文同在右列、紧贴导航条右边，两者同一宽度基准（⇄ 对准中缝）。
            // 上一版把导航条放回正文内部，于是它比地址栏矮一头
            // （2026-11-14 搭档实报："导航条应该挨着工具栏了"）。
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .min_h(px(0.0))
                    .flex()
                    .flex_row()
                    .children(text_nav)
                    .child(
                        div()
                            .flex_1()
                            // **必须 h_full + min_h(0)**：只有 `flex_1` 时，这条链
                            // 上的高度会一路按"内容高度"算（实测整页 638 > 窗口），
                            // 于是行区里的导航条比正文长、压到底部单行框上。
                            .h_full()
                            .min_w(px(0.0))
                            .min_h(px(0.0))
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(self.address_bar(theme, metrics, window, doc, cx))
                            .child(
            // **文本页走自己那一套**（工具栏 13 颗 + 两栏行带），与文件夹页的
            // 树表没有任何共用——两页共用的只有标签栏、地址栏、日志面板、状态栏。
            // 空壳阶段 `doc.text` 只有路径，行是占位的：见 `text_page` 模块注释。
                if doc.kind() == ModuleKind::Text {
                    if let Some(view) = doc.text_view() {
                        AnyView::from(view).into_any_element()
                    } else {
                        // 硬阻断（缺路径/类型不对/超 128 MB）优先于「看着不像文本」的提醒：
                        // 一侧超限、另一侧不像文本时，要显示的是真正拦住打开的那一条。
                        let pick = |want: fn(&PathProblem) -> bool| {
                            [doc.problem0(), doc.problem1()]
                                .into_iter()
                                .flatten()
                                .find(|p| want(p))
                        };
                        let blocked = pick(|p| {
                            matches!(
                                p,
                                PathProblem::Missing
                                    | PathProblem::WrongKind
                                    | PathProblem::TooLarge
                            )
                        })
                        .or_else(|| pick(|p| matches!(p, PathProblem::NotText)))
                        .map(|p| self.i18n.t(p.key(doc.kind())).to_string());
                        div()
                            .flex_1()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .text_size(px(body))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(blocked.unwrap_or_else(|| {
                                self.i18n.t(keys::CMP_HINT_TEXT).to_string()
                            }))
                            .child(self.back_home_button(&theme, metrics, cx))
                            .into_any_element()
                    }
                } else if doc.rows().is_empty() && !doc.tree_snapshot_present() && !doc.dummy() {
                // 还没有行。
                //
                // **扫描中不能显示"该怎么开始"**（`hint` 是那句"选两个目录开始比较"）：
                // 用户刚点完"打开"，看到的如果是"还没开始"，第一反应是"我点漏了吗"，
                // 然后第二反应是"这软件卡了"——而实际上正在扫。
                // 所以扫描期间这一块报数（和状态栏同一份快照），扫完才回到 hint。
                // 两侧有一侧**根本打不开**（路径没了 / 类型不对）时，先把原因说出来。
                // 这时候提示"选两个目录开始比较"是在误导：用户明明选过了，
                // 而且地址栏里的红字已经按搭档的要求撤掉了。
                let blocked = [doc.problem0(), doc.problem1()]
                    .into_iter()
                    .flatten()
                    .find(|p| {
                        matches!(
                            p,
                            PathProblem::Missing | PathProblem::WrongKind
                        )
                    })
                    .map(|p| self.i18n.t(p.key(doc.kind())).to_string());
                let text = if let Some(msg) = blocked {
                    msg
                } else if self.scan_busy() {
                    // 「正在扫描第 94 / 300 个目录」：**有分母**才叫进度。
                    // 早先写"正在扫描 94 个目录"，读起来像"一共 94 个"，而且数字一直涨。
                    let dirs_unit = self.i18n.t(keys::STATUS_DIRS_UNIT).to_string();
                    if self.scan_total_dirs() > 0 {
                        format!(
                            "{} {} / {} {}",
                            self.i18n.t(keys::SCAN_SCANNING_ORDINAL),
                            self.scan_dirs(),
                            self.scan_total_dirs(),
                            dirs_unit
                        )
                    } else {
                        format!(
                            "{} {} {}",
                            self.i18n.t(keys::SCAN_SCANNING_ORDINAL),
                            self.scan_dirs(),
                            dirs_unit
                        )
                    }
                } else {
                    self.i18n.t(hint).to_string()
                };
                // 空状态（路径不存在 / 还没开始）是**死路**：除了读这句话，用户
                // 没有下一个动作可做。旁边挂一颗「回到主页」，出路就在手边
                // （2026-11-21 搭档：这一屏只有一句话，像卡住了）。
                div()
                    .flex_1()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .text_size(px(body))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(text)
                    .child(self.back_home_button(&theme, metrics, cx))
                    .into_any_element()
            } else {
                let datetime_format = self.settings().ui.datetime_format.clone();
                crate::table::table_panel(
                    &doc.rows(),
                    theme,
                    metrics,
                    &doc.table_scroll_wiring(cx.entity().entity_id()),
                    &doc.sel(),
                    // 正在行内改名的那一格（None = 没有在改名）。
                    self.inline_edit(),
                    &self.i18n,
                    &datetime_format,
                    cx,
                )
            })))
            // 日志面板在状态栏**上方**：状态栏是全局的，面板属于比较页。
            .child(self.log_panel(cx))
            .child(self.status_bar(theme, metrics, cx))
            // 右键菜单浮层。挂在**整页**上（不是表格里）：它要能盖住日志面板，
            // 而表格自己有 `overflow_hidden`，挂在里面会被裁掉一半。
            // 键盘不挂在这一层：焦点在**根元素**上（`track_focus` 在根），
            // gpui 的 `dispatch_path` 只从持有焦点的元素往上走，挂在这里的
            // `on_key_down` 永远不在路径里 —— 方向键与 `Ctrl+A` 全都不响应
            // （实报两个 bug）。分派点在 `Shell` 的根节点，逻辑见 `compare_key`。
            // 扫描进度（二/三档才出现）：绝对定位浮层。
            // 查找框**不挂这里**——它要贴菜单弹，坐标是窗口坐标，挂在根上（lib.rs）。
            .children(self.scan_overlay(theme, metrics, cx))
            // 右键菜单同理挂根（见 lib.rs）：坐标是鼠标位置（窗口坐标），
            // 挂在页面里会再叠一层页面顶部偏移。
            // 「差别▾」下拉**不挂在这里**：它用的是窗口坐标（鼠标位置），
            // 而这里挂会以自己的父元素为定位基准 —— 页面顶部离窗口顶差多少，
            // 菜单就往下偏多少（实测偏了 47px，看着像"菜单飘到表格里"）。
            // 挂到 `Shell` 根上，基准才是窗口。
            // 帧间隔打点（`PC_TRACE=1` 才有输出）。挂在这里是因为它包住整页：
            // 主线程被谁卡住都会体现在"两帧之间隔了多久"上，不用逐段去猜。
            .on_children_prepainted(
                |_bs: Vec<Bounds<Pixels>>, _w: &mut Window, _cx: &mut App| crate::trace::frame(),
            )
            .into_any_element()
    }


    /// 扫描进度浮层（04-§5.2.2）：**一档不弹，二/三档才弹**。
    ///
    /// 一档只比元数据，几万项的目录也是一眨眼的事——弹窗只会闪一下、反而打断；
    /// 二/三档要读文件内容，才值得让用户看见"还在跑"、并且能中止。
    ///
    /// 内容按"有没有尽头"来组织（2026-11-06 搭档实报：**只有不断增长的目录数 /
    /// 条目数，看着没有尽头**）：
    /// - 开跑前先预扫，拿到**总文件数与总字节**，于是有进度条；
    /// - 进度条按**字节**走（一个 4GB 的镜像和一个小 txt 都是"一项"，但等的时间
    ///   差三个数量级）；
    /// - 再补一格「正在比较：<文件>」——哈希大文件时那是唯一能看出还活着的地方。
    pub(crate) fn scan_overlay(
        &self,
        theme: Theme,
        metrics: crate::Metrics,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.scan_busy() {
            return None;
        }
        let doc = self.active_doc()?;
        // 按**本次建树用的档位**判，不按开关（04-§5.2.2）。
        if doc.tree_options().judge.level == pc_core::JudgeLevel::Fast {
            return None;
        }
        let small = theme.font_size(FontRole::Small);
        let pad = metrics.cell_padding_x.value();
        let card_w = small * 26.0;
        // 分母优先用字节；两侧都是空目录（0 字节）时退回文件数，免得除零。
        let (done, total) = if self.scan_total_bytes() > 0 {
            (self.scan_bytes(), self.scan_total_bytes())
        } else {
            (self.scan_entries(), self.scan_total_files().max(1))
        };
        let pct = if self.scan_total_bytes() > 0 || self.scan_total_files() > 0 {
            (done as f32 / total as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let bar_w = card_w - pad * 4.0;
        // 一行说完：`544 / 1310 个条目，87.5GB/80.3GB`（搭档 2026-11-06 定）。
        // 条目数给"还剩多少"，字节给"还要多久"——两个都要，但别占两行。
        let counts = self.scan_count_line();
        // `正在扫描 544 / 1310 个文件，1.2GB/2.5GB`：容量按实际大小自动换单位
        // （几十 MB 的对比还写 0.0GB 就看不出来了）。
        // 两个数**同一档单位**（`0.9 GB/1.2 GB`，不是 `900 MB/1.2 GB`）：
        // 单位规则只有一份，在 `pc_core::bytes`。
        let stats = if self.scan_total_bytes() > 0 {
            let (done, total) = pc_core::bytes::human_pair(self.scan_bytes(), self.scan_total_bytes());
            format!("{}，{}/{}", counts, done, total)
        } else {
            counts
        };
        let cancel = cx.listener(
            |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                this.cancel_scan(cx);
            },
        );
        let card = div()
            .flex()
            .flex_col()
            .gap(px(pad * 0.75))
            .p_2()
            .w(px(card_w))
            .bg(rgb(theme.color(Role::SurfaceRaised)))
            .border_1()
            .border_color(rgb(theme.color(Role::Border)))
            .rounded_md()
            .text_size(px(small))
            .text_color(rgb(theme.color(Role::TextPrimary)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .gap(px(pad))
                    .child(self.i18n.t(keys::STATUS_SCANNING).to_string())
                    .child(format!("{:.0}%", pct * 100.0)),
            )
            // 进度条：底槽 + 前景条。没有总数时前景条宽度为 0（旁边写着"正在统计…"）。
            .child(
                div()
                    .w_full()
                    .h(px(small * 0.55))
                    .rounded(px(2.0))
                    .bg(rgb(theme.color(Role::SurfaceAlt)))
                    .overflow_hidden()
                    .child(
                        div()
                            .w(px((bar_w * pct).max(0.0)))
                            .h_full()
                            .bg(rgb(theme.color(Role::Accent))),
                    ),
            )
            .child(
                div()
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(stats),
            )
            .child(
                div()
                    .w_full()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(match &self.scan_current() {
                        Some(name) => format!(
                            "{}：{}",
                            self.i18n.t(keys::SCAN_CURRENT),
                            name
                        ),
                        None => String::new(),
                    }),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .rounded(px(3.0))
                            .bg(rgb(theme.color(Role::Accent)))
                            .text_color(rgb(theme.color(Role::TextOnAccent)))
                            .child(self.i18n.t(keys::STATUS_CANCEL_SCAN).to_string())
                            .on_mouse_down(MouseButton::Left, cancel),
                    ),
            );
        Some(
            div()
                .absolute()
                .top(px(small * 3.0))
                .right(px(small * 0.6))
                .child(card)
                .into_any_element(),
        )
    }


    /// 比较页底部的「日志」面板：一行标题 + 展开后的最近几行。
    ///
    /// **只画最近 8 行、不滚动**：它回答的是"刚才那几步干了什么"；全量在归档文件里
    /// （会话关掉时写进 `LogsOfDeletedSession/`）。加滚动条要再租一个 `ScrollHandle`，
    /// 而真需要翻全量的人，要的其实不是滚动条，是一份能带走的文件。
    pub(crate) fn log_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let metrics = self.metrics;
        let small = theme.font_size(FontRole::Small);
        let row_h = metrics.row_height.value();
        let gap = metrics.gap.value();
        let pad = metrics.cell_padding_x.value();

        // 画最近 **200** 行：5 行不滚是"看一眼"，200 行能滚才是"翻一翻"。
        // 不画全部（上限 5000）：五万个元素一次塞给 gpui 会卡，而真要翻到三天前，
        // 用户该开的是归档文件，不是在这儿往上拖。
        let rows: Vec<(String, String)> = self
            .active_doc()
            .map(|d| {
                d.log()
                    .tail(200)
                    .into_iter()
                    .map(|(s, t)| (s.to_string(), t.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let total = self.active_doc().map(|d| d.log().len()).unwrap_or(0);

        let toggle = cx.listener(
            |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                this.log_panel.open = !this.log_panel.open;
                cx.notify();
            },
        );

        let head = div()
            .id("log-panel-head")
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(gap / 2.0))
            .px(px(pad * 2.5))
            .h(px(row_h))
            // **必须有底色**：表格最后一行常被视口截断，透明底会让那半行
            // 从标题这一条里透出来，看着像两段文字叠在一起（实测 916×600）。
            .bg(rgb(theme.color(Role::Surface)))
            .text_size(px(small))
            .text_color(rgb(theme.color(Role::TextSecondary)))
            .child(div().child(self.i18n.t(keys::LOG_PANEL_TITLE).to_string()))
            .child(
                div()
                    .text_color(rgb(theme.color(Role::TextDisabled)))
                    .child(format!("({total})")),
            )
            .on_mouse_down(MouseButton::Left, toggle);

        // 视口最多 6 行：**高度用算出来的 `h()`，不是 `max_h()`**。
        //
        // `max_h` 在这条链上不生效：容器会被内容撑到 897px，gpui 于是认为
        // "没有溢出"，`max_offset` 变成 0，滚动条画满整条轨道却拖不动（实测）。
        // 用确定高度就没有这个问题——内容少时取内容高，多了封顶 6 行。
        let line_h = row_h;
        let view_h = line_h * 6.0 + 2.0 * 5.0;
        // 内容高先算出来：高度要它，滚动条的 thumb 长度也要它。
        let content_h =
            rows.len() as f32 * line_h + rows.len().saturating_sub(1) as f32 * 2.0 + gap / 2.0;
        let box_h = content_h.min(view_h);

        let mut list = div()
            // `id` 不是装饰：`overflow_y_scroll` / `track_scroll` 都在
            // `StatefulInteractiveElement` 上，没有 id 就只是个普通 div。
            .id("log-panel-body")
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .px(px(pad * 2.5))
            .pb(px(gap / 2.0))
            .h(px(box_h))
            .overflow_y_scroll()
            // 每行都是**直接子元素**：`track_scroll` 记的就是直接子项的位置，
            // 套一层容器就量不出内容高，滚动条会永远不出现。
            .track_scroll(&self.log_panel.scroll);
        if rows.is_empty() {
            list = list.child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextDisabled)))
                    .child(self.i18n.t(keys::LOG_PANEL_EMPTY).to_string()),
            );
        } else {
            for (stamp, text) in &rows {
                list = list.child(
                    div()
                        // **不许压缩**：flex_col 的子项默认 flex_shrink: 1，
                        // 31 行会被压进 172px 的视口，实际内容高只剩视口那么点，
                        // gpui 据此算出 max_offset 约等于 0 —— 滚动条画满整条轨道却拖不动。
                        .flex_none()
                        .flex()
                        .flex_row()
                        .h(px(line_h))
                        .gap(px(gap))
                        .text_size(px(small))
                        .child(
                            div()
                                .flex_none()
                                .text_color(rgb(theme.color(Role::TextDisabled)))
                                .child(stamp.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(text.clone()),
                        ),
                );
            }
        }

        // 自绘滚动条：**需要时才出现**（没溢出 `v_scroll_bar` 返回 `None`）。
        // 滚动条的内容高用上面算好的 `content_h`（不要再量一遍：
        // 量出来的值受首帧布局影响，会让滑块长短一跳一跳，实测差一倍）。
        let bar = crate::scroll::v_scroll_bar(
            &self.log_panel.scroll,
            content_h,
            theme,
            small,
            &self.log_panel.bar_drag,
            cx.entity().entity_id(),
        );

        let body = div().w_full().flex().flex_row().child(list).children(bar);

        div()
            .w_full()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(rgb(theme.color(Role::Divider)))
            .child(head)
            .children(if self.log_panel.open { Some(body) } else { None })
            .into_any_element()
    }
}
