//! **跨页共用状态栏**（自 `session/home/status.rs` 拆出，2026-12-16 分类校正）：主页与文件夹页
//! 底部状态栏的布局与内容（会话数/当前页状态）。

use crate::*;

impl Shell {
    // ---------- 底：状态栏 ----------

    /// 状态栏：左"就绪"、中"会话数"、右版本。
    ///
    /// 规划里还有"选择情况（选了 1 个文件，37 KB）"与"磁盘可用空间"两格，
    /// 它们要选区的量与 `GetDiskFreeSpaceEx` 两个能力，S22 之后再补。
    /// 现在放三格而不是空着：位置定下来，将来只是往里填。
    pub(crate) fn status_bar(
        &self,
        theme: Theme,
        metrics: Metrics,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let small = theme.font_size(FontRole::Small);
        // 「已激活会话数」= 现在开着的会话（标签），不是历史记录条数。
        let open_sessions = self.session.docs().len();
        let h = metrics.row_height.value();
        let gap = metrics.gap.value();

        // 三段口径（`04-界面与交互设计.md` §1 的示意图）：
        //   左 = 我在哪 ｜ 中 = 计数 ｜ 右 = 磁盘与位置
        //
        // 左格**按页面分两种内容**（搭档 2026-11-04 定）：
        //   主页   = `Plain Compare v0.1.0 - 主页就绪`
        //   会话页 = 会话名称（**不带程序名与版本号**，那两样归主页；这格留给业务）
        // 原来左格写的是"未选择"，而主页根本没有"选择"这回事——那句话是从文件列表
        // 那一档提前搬过来的，放在主页上等于没回答"我在哪"。
        let active = self.active_doc();
        // **看的是"现在画的是哪一页"，不是 `page`**：`page` 只有 Home / SelfTest，
        // 比较页的 `page` 也是 Home（主页与会话页靠 `showing_compare()` 分家）。
        // 写成 `page == Home` 会让会话页也显示"程序名 + 版本 + 主页就绪"。
        let on_home = !self.showing_compare();
        // 右格（只有比较页有）：`左侧磁盘可用空间 D: 399 GB`。
        //
        // 主页不再显示磁盘：主页没有"正在操作哪个盘"这回事，那串容量对用户没有指导意义
        // （搭档 2026-11-08 定）。取不到盘符（相对路径、网络路径）时整段不显示——
        // 显示一个错的容量比不显示更糟。
        let mut right = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(gap / 2.0))
            .text_size(px(small))
            .text_color(rgb(theme.color(Role::TextSecondary)));
        // 文本页不显示磁盘（搭档 2026-11-22：文本页那一格留给"我在哪一行"，
        // 磁盘对文本比较没有指导意义——文件在哪个盘不影响比较）。
        let text_page = active.is_some_and(|d| d.has_text_view());
        if !on_home && !text_page {
            // 盘跟着**选择侧**走：选中右侧就是右盘（搭档 2026-11-08 补）。
            // 没选中时退到左侧——与中间那句"未选择"同一时刻出现，不给错位的信息。
            let side_left = self.action_side().map(|s| s.is_left()).unwrap_or(true);
            let root = active.and_then(|d| {
                let path = if side_left { &d.path0() } else { &d.path1() };
                pc_platform::disk::root_of(path)
            });
            if let Some(root) = root {
                let free = pc_platform::disk::free_space_label(&root);
                let label = if side_left {
                    keys::STATUS_DISK_LEFT
                } else {
                    keys::STATUS_DISK_RIGHT
                };
                right = right
                    .child(div().child(self.i18n.t(label).to_string()))
                    .child(
                        div()
                            .text_color(rgb(theme.color(Role::TextPrimary)))
                            // `root_of` 给的是 `D://`；状态栏里写 `D:` 就够，
                            // 反斜杠看着像路径，会让人以为后面还要接什么。
                            .child(root.trim_end_matches(['\\', '/']).to_string()),
                    );
                if let Some(free) = free {
                    right = right.child(
                        div()
                            .text_color(rgb(theme.color(Role::TextPrimary)))
                            .child(free),
                    );
                }
            }
        }

        // 中格（只有比较页有）：`已选择左侧文件 2 个，大小 1.5 GB`。
        //
        // 侧别读「本侧」（选中行所在侧），所以选右边时这行自己会变成"右侧"；
        // 字节与件数都是**只算文件、只算选中那一侧**（`CompareDoc::sel_summary`），
        // 且按选中世代缓存——状态栏每帧都读，不能每帧扫十万行。
        let sel_cell = {
            let (files, bytes) = active.map(|d| d.sel_summary()).unwrap_or((0, 0));
            let mut cell = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(gap / 2.0))
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextSecondary)));
            match self.action_side() {
                None => {
                    cell = cell.child(self.i18n.t(keys::STATUS_NO_SELECTION).to_string());
                }
                Some(side) => {
                    let label = if side.is_left() {
                        keys::STATUS_SEL_LEFT
                    } else {
                        keys::STATUS_SEL_RIGHT
                    };
                    cell = cell
                        .child(div().child(self.i18n.t(label).to_string()))
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(files.to_string()),
                        )
                        .child(div().child(self.i18n.t(keys::STATUS_SEL_FILES).to_string()))
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(pc_core::bytes::human(bytes)),
                        );
                }
            }
            cell
        };
        // 版本号从右边搬到左边（搭档定的：`Plain Compare v0.1.0 就绪` 一整句），
        // 右边只留"磁盘与位置"——同一句话里的东西分两头，读起来要来回找。

        // 中段的内容先单独算出来：主页放中间，比较页要它**顶到最左**（计数那格）。
        let page_status = {
                // 中段：有活动会话就报命中计数（04-§13.1），否则报会话数。
                // 计数在 `refresh_rows` 时就算好了，这里只负责画——
                // 每帧遍历十万个节点，滚动会直接卡。
                // 文本页的计数来自**对齐结果**（`status_counts` 里分家），
                // 不是文件夹树那一份：`total` 在那边是条目数，这边是行数。
                let counts = active.map(|d| d.status_counts_for_page(cx));
                let mut mid = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(metrics.gap.value() / 2.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)));
                if self.project_busy() {
                    // 树建好了，正在灌进视图：**这是"已经在长"的状态**，
                    // 所以报的是"已填充多少行"，而不是"还要多久"。
                    let n = self.active_doc().map(|d| d.rows().len()).unwrap_or(0);
                    mid = mid
                        .child(self.i18n.t(keys::STATUS_FILLING).to_string())
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(n.to_string()),
                        )
                        .child(self.i18n.t(keys::STATUS_ITEMS).to_string());
                } else if self.scan_busy() {
                    // 「正在扫描第 94 / 300 个目录 · 544 / 1310 个条目」：
                    // 开跑前预扫过，所以**两个数都有分母**。早先只报"已经处理了多少"，
                    // 数字一直涨、看不到头（2026-11-06 搭档实报）。
                    let cancel = cx.listener(
                        |this: &mut Shell,
                         _ev: &MouseDownEvent,
                         _w: &mut Window,
                         cx: &mut Context<Shell>| {
                            this.cancel_scan(cx);
                        },
                    );
                    // 只报条目（搭档 2026-11-06 定）：目录数是内部细节，
                    // 两行数字并排反而看不清"还剩多少"。
                    let entries = if self.scan_total_files() > 0 {
                        format!(
                            "{} / {} {}",
                            self.scan_files(),
                            self.scan_total_files(),
                            self.i18n.t(keys::SCAN_FILES_UNIT)
                        )
                    } else {
                        format!(
                            "{} {}",
                            self.scan_files(),
                            self.i18n.t(keys::SCAN_FILES_UNIT)
                        )
                    };
                    mid = mid
                        .child(self.i18n.t(keys::STATUS_SCANNING).to_string())
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(entries),
                        )
                        .child(
                            div()
                                .flex_none()
                                .px(px(metrics.gap.value() / 2.0))
                                .rounded(px(3.0))
                                .border_1()
                                .border_color(rgb(theme.color(Role::Divider)))
                                .text_color(rgb(theme.color(Role::Accent)))
                                .on_mouse_down(MouseButton::Left, cancel)
                                .child(self.i18n.t(keys::STATUS_CANCEL_SCAN).to_string()),
                        );
                } else if self.verify_busy() {
                    // 后台逐行校验：数字走的是"已验 / 要验"，不是扫描。
                    // 有它用户才知道那些画淡的 `=` 什么时候会变成定论。
                    let pct = if self.verify_total() > 0 {
                        self.verify_done() * 100 / self.verify_total()
                    } else {
                        0
                    };
                    mid = mid
                        .child(self.i18n.t(keys::SCAN_VERIFYING).to_string())
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(format!(
                                    "{}%（{} / {} {}）",
                                    pct,
                                    self.verify_done(),
                                    self.verify_total(),
                                    self.i18n.t(keys::SCAN_FILES_UNIT)
                                )),
                        );
                } else if let Some(c) = counts.filter(|_| self.showing_compare()) {
                    let num = |n: usize| {
                        div()
                            .text_color(rgb(theme.color(Role::TextPrimary)))
                            .child(n.to_string())
                    };
                    let label = |k: &'static str| div().child(self.i18n.t(k).to_string());
                    let sep = || {
                        div()
                            .text_color(rgb(theme.color(Role::TextDisabled)))
                            .child("｜")
                    };
                    // **文本页与文件夹页是两套口径**（照 B 的文本状态栏）：
                    //
                    // | 页 | 报什么 |
                    // | --- | --- |
                    // | 文件夹 | 共 N 项 ｜ 相同 ｜ 差异 ｜ 独有（左/右） ｜ 特别 |
                    // | 文本 | 差异 ｜ 相同 ｜ [不重要] ｜ 差异段 ｜ 行数 ｜ [粗粒度] |
                    //
                    // 文本页为什么不报"共 N 项 / 独有 / 特别"：那三项是**条目**概念
                    // （文件的"独有"是"这一侧没有这个文件"），而文本页里"独有"只是
                    // 一段缺行，"特别"根本没有这个判定。混在一行里读，用户会拿
                    // "独有 29" 去对"差异 20"，数字对不上还以为是错的。
                    // 文本页最该看的是**差异**（要改的地方）与**段**（F7 一站一站跳）。
                    let is_text = active.is_some_and(|d| d.has_text_view());
                    if is_text {
                        // 文本页的**一条**（搭档 2026-11-22 定的顺序与项目）：
                        //
                        //   总行数 N ｜ 相同 N ｜ 差异段 N ｜ 差异行 N ｜
                        //   左侧独有 N ｜ 右侧独有 N ｜ [不重要 N] ｜ [当前位置 左侧 N，N]
                        //
                        // 内容清单由 `text_status_items` 一处给出（界面与 dump 共用这一份：
                        // 两处各拼一遍，迟早一个改了一个没改）。这里只负责画。
                        for (i, (k, v)) in self.text_status_items(cx).into_iter().enumerate() {
                            if i > 0 {
                                mid = mid.child(sep());
                            }
                            mid = mid.child(label(k)).child(
                                div()
                                    .text_color(rgb(theme.color(Role::TextPrimary)))
                                    .child(v),
                            );
                        }
                    } else {
                        mid = mid
                            .child(label(keys::STATUS_TOTAL))
                            .child(num(c.total))
                            .child(label(keys::STATUS_ITEMS))
                            .child(sep())
                            .child(label(keys::STATUS_SAME))
                            .child(num(c.same))
                            .child(sep())
                            .child(label(keys::STATUS_DIFF))
                            .child(num(c.diff))
                            .child(sep())
                            .child(label(keys::STATUS_UNIQUE))
                            .child(num(c.only0 + c.only1))
                            .child(div().child("("))
                            .child(label(keys::STATUS_LEFT))
                            .child(num(c.only0))
                            .child(div().child("/"))
                            .child(label(keys::STATUS_RIGHT))
                            .child(num(c.only1))
                            .child(div().child(")"))
                            .child(sep())
                            .child(label(keys::STATUS_SPECIAL))
                            .child(num(c.special));
                    }
                    // 「已排除 N 项」：**只在真的排掉东西时出现**。
                    //
                    // 为什么必须有：用户填了排除规则，界面什么都不说的话，
                    // "规则没命中"（写错模式）和"过滤器没接上"看起来一模一样——
                    // 2026-11-04 就是这么来回折腾了两轮。有一个数在那儿，
                    // 填错的人立刻会想"为什么是 0"。
                    let skipped = self
                        .active_doc()
                        .map(|d| {
                            let (files, dirs) = d.tree_skipped();
                            files + dirs
                        })
                        .unwrap_or(0);
                    if skipped > 0 {
                        mid = mid
                            .child(sep())
                            .child(label(keys::STATUS_EXCLUDED))
                            .child(num(skipped))
                            .child(label(keys::STATUS_ITEMS));
                    }
                } else {
                    // 主页：`已激活会话数：3`。冒号跟着标签走（换语序时不散架）。
                    mid = mid
                        .child(self.i18n.t(keys::STATUS_ACTIVE_SESSIONS).to_string())
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(open_sessions.to_string()),
                        );
                }
                mid
            };

        // 左格（只有主页用）：`Plain Compare v0.1.0 - 主页就绪` 一整句。
        let left = 
                // 左格。主页一条读下来是"程序名 版本 - 状态"；
                // 会话页只有会话名（程序名与版本号归主页，比较页那格留给业务信息）。
                if on_home {
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(metrics.gap.value() / 2.0))
                        .text_size(px(small))
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(self.i18n.t(keys::APP_TITLE).to_string()),
                        )
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextDisabled)))
                                .child(format!("v{}", env!("CARGO_PKG_VERSION"))),
                        )
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextDisabled)))
                                .child("-"),
                        )
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextSecondary)))
                                .child(self.i18n.t(keys::STATUS_READY).to_string()),
                        )
                        .into_any_element()
                } else {
                    // 比较页不走这条链（见链尾的分叉）：它的左格是"命中计数"。
                    // 这里返回空，只为让类型对得上——**不参与布局**也做不到，
                    // 所以装配那段比较页根本不把 `left` 加进去。
                    div().into_any_element()
                };

        let bar = div()
            .w_full()
            .h(px(h))
            // 固定高度：别被上面那块 `flex_1` 分走尺寸。
            .flex_shrink_0()
            // 顶上一条分隔线跟着状态栏走：它俩是一个整体，
            // 分成两个绝对定位的元素迟早会错开。
            .border_t_1()
            .border_color(rgb(theme.color(Role::Divider)))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px(px(metrics.gap.value()))
            .bg(rgb(theme.color(Role::SurfaceAlt)))


            ;
        // 两页的格子不一样，所以**链尾分叉**，而不是靠空 div 占位：
        // 空 div 也是一个 flex 项，`justify_between` 照样给它分间距，
        // 结果计数被推到三分之一处（实测）。
        //
        //   主页   = 左：程序名 + 版本 + 就绪 ｜ 中：已激活会话数 ｜（右格不画）
        //   比较页 = 左：命中计数            ｜ 中：选择情况      ｜ 右：磁盘
        let bar = if on_home {
            bar.child(left).child(page_status).child(div())
        } else if text_page {
            // 文本页：**一条读下来就够**——计数、差异、段、当前位置都在 `page_status` 里。
            // 不再挂"未选择"（文本页没有"选中哪些文件"这回事）与磁盘（见上）。
            bar.child(page_status)
        } else {
            // 比较页：**计数与选择情况连成一组贴在左边**，中间一根竖线隔开，
            // 磁盘单独贴右。两者之间塞一个 `flex_1` 撑开——不用 `justify_between`
            // 三等分（那样选择情况会飘到中间，与计数之间的对应关系就断了）。
            //
            // 也不再放空占位：空 `div` 一样是 flex 项，照样分到间距（实测把计数推到 1/3）。
            let group = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(gap / 2.0))
                .child(page_status)
                .child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextDisabled)))
                        .child("｜"),
                )
                .child(sel_cell);
            bar.child(group).child(div().flex_1()).child(right)
        };
        bar.into_any_element()
    }
}
