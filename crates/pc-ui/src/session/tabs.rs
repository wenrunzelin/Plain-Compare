//! 标签栏：一个会话一个标签。
//!
//! 它是**多会话的可视化出口**。在此之前"新建"只能一条一条走，栈里压着几个会话
//! 界面上看不出来——那正是 S19 要解决的事。
//!
//! 规则照旧栈 `MainForm.pas`：
//! - 标签彼此紧挨，当前会话高亮；
//! - 点标签 = 激活（栈语义下"移到栈顶"）；
//! - 标签上的 × = 关掉这个会话（不一定是最右边的那个）；
//! - 只有一个会话时标签栏仍然显示（它同时是"我现在在哪条会话"的说明）。

use gpui::*;

use pc_core::command::SessionId;
use pc_core::lang::keys;
use pc_core::{FontRole, Role};

use crate::session::controller::TabView;
use crate::Shell;

/// 起手阈值：按下后移动超过 4px 才算"在拖"，否则仍然是一次点击。
///
/// 没有这个阈值，手抖一下就把标签拖歪了——旧栈 `MainForm.pas:779` 同样是 4px。
const DRAG_THRESHOLD: f32 = 4.0;

/// 标签列表（渲染与 dump 同源；数据由控制器从宿主/库快照派生）。
fn tabs(shell: &Shell) -> Vec<TabView> {
    shell.session.tabs_snapshot(&|k| shell.i18n.t(k).to_string())
}

impl Shell {
    /// 活动会话的显示名（没有活动会话时 `None`）。
    ///
    /// 状态栏与窗口标题都用它——两处各自算一遍，迟早出现"标题写着 A、状态栏写着 B"。
    pub(crate) fn active_name(&self) -> Option<String> {
        tabs(self).into_iter().find(|t| t.active).map(|t| t.name)
    }

    /// 标签栏该不该出现。**只写一处**：画的那边与 dump 的那边都问它，
    /// 否则判据说"有标签"而屏幕上一行都没有（或者反过来）。
    pub(crate) fn tabs_visible(&self) -> bool {
        // 主页不挂标签栏：主页的"当前会话"卡 + 会话树已经回答"我在哪、有哪些会话"，
        // 多一行标签只会和树打架——树没选中任何条目时，标签却显示某条是活动的，
        // 两处指向不一致；点了标签还会改变会话栈顺序，而主页根本不显示标签顺序。
        if !self.showing_compare() {
            return false;
        }
        // `04-界面与交互设计.md` §1：**打开 ≥2 个会话时显示**。
        // 只有一个会话时标签栏是纯噪音——它占掉一整行，却不提供任何选择余地。
        tabs(self).len() >= 2
    }

    /// 标签栏。主页与"只有一个会话"时返回 `None`。
    pub(crate) fn tabs_panel(
        &self,
        theme: crate::Theme,
        metrics: crate::Metrics,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.tabs_visible() {
            return None;
        }
        let items = tabs(self);
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();
        let h = metrics.row_height.value();

        let mut row = div()
            .w_full()
            .h(px(h))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .px(px(gap))
            .border_b_1()
            .border_color(rgb(theme.color(Role::Divider)))
            .bg(rgb(theme.color(Role::SurfaceAlt)));

        for tab in items {
            let id = tab.id;
            // 点标签 = 激活。栈语义下"激活"就是移到栈顶，顺序随之变化。
            let on_pick = cx.listener(
                move |this: &mut Shell,
                      ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    // 双击 = 关闭（旧栈 LCL 标签没有 `CS_DBLCLKS`，只能自己比时差；
                    // gpui 的 `MouseDownEvent` 直接给 `click_count`，不用手搓）。
                    if ev.click_count >= 2 {
                        this.close_session(id, cx);
                        return;
                    }
                    // 单击**先只记账**：松手时还没越过阈值才当"点击激活"。
                    // 按下即激活的话，拖到一半就把别的标签激活了，顺序会跳。
                    this.session_chrome.tab_drag = Some((id, crate::foundation::pane::TabDragState::new(f32::from(ev.position.x))));
                    this.session_chrome.tab_hover = None;
                    cx.notify();
                },
            );
            let on_close = cx.listener(
                move |this: &mut Shell,
                      ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    // 点 × 不要再冒泡到标签本身：否则"关掉"会先激活它一下再关，
                    // 表现为别的标签闪一下。
                    if ev.button == MouseButton::Left {
                        this.close_session(id, cx);
                        cx.stop_propagation();
                    }
                },
            );

            let bg = if tab.active {
                Role::Surface
            } else {
                Role::SurfaceAlt
            };
            let fg = if tab.active {
                Role::TextPrimary
            } else {
                Role::TextSecondary
            };
            let on_menu = cx.listener(
                move |this: &mut Shell,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    this.session_chrome.tab_menu = Some(id);
                    cx.notify();
                },
            );
            let mut item = div()
                .h(px(h - 4.0))
                .max_w(px(small * 18.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(gap / 2.0))
                .px(px(gap))
                .rounded_md()
                .bg(rgb(theme.color(bg)))
                .text_size(px(small))
                .text_color(rgb(theme.color(fg)))
                .child(div().overflow_hidden().child(tab.name))
                .child(
                    div()
                        .px_1()
                        .text_color(rgb(theme.color(Role::TextDisabled)))
                        .child("×")
                        .on_mouse_down(MouseButton::Left, on_close),
                );
            if tab.active {
                // 当前会话多一条上边线：靠底色区分的那点差别在浅色主题里太弱。
                item = item.border_t_2().border_color(rgb(theme.color(Role::Accent)));
            }
            // 按下与右键挂在**整条标签**上，不是挂在文字上：
            // 挂在文字上时，点标签的留白什么都不发生（实测拖拽一直没触发）。
            item = item
                .on_mouse_down(MouseButton::Left, on_pick)
                .on_mouse_down(MouseButton::Right, on_menu);
            row = row.child(item);
        }

        // 每帧采一次标签边界：插入位置按它算，不用等宽假设。
        // ⚠ 这个回调是**普通闭包**（拿 `&mut App`，不是 `Context<Shell>`），
        // 所以只能降级实体再 update，不能走 `cx.listener`。
        let me = cx.entity().downgrade();
        row = row.on_children_prepainted(move |bounds: Vec<Bounds<Pixels>>, _w, cx: &mut App| {
            let boxes: Vec<(f32, f32)> = bounds
                .iter()
                .map(|b| (f32::from(b.origin.x), f32::from(b.size.width)))
                .collect();
            let top = bounds.first().map(|b| f32::from(b.origin.y)).unwrap_or(0.0);
            me.update(cx, |this, _cx| {
                this.session_chrome.tab_strip.set_bounds(boxes, top);
            })
            .ok();
        });

        // 拖拽中：越过阈值才算"在拖"，并按鼠标 x 算目标位置。
        row = row.on_mouse_move(cx.listener(
            |this: &mut Shell, ev: &MouseMoveEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                let Some((id, drag)) = this.session_chrome.tab_drag else {
                    return;
                };
                let x = f32::from(ev.position.x);
                if !drag.moved && (x - drag.start_x).abs() < DRAG_THRESHOLD {
                    return;
                }
                this.session_chrome.tab_drag = Some((
                    id,
                    crate::foundation::pane::TabDragState { start_x: drag.start_x, moved: true },
                ));
                let Some(from) = this.session.stack().iter().position(|e| e.id == id) else {
                    return;
                };
                this.session_chrome.tab_hover = Some(Shell::drop_target(this.session_chrome.tab_strip.bounds(), from, drag.start_x, x));
                cx.notify();
            },
        ));

        // ⚠ 右键菜单**不挂在这条带子里**，改挂 `Shell` 根（见 `tab_menu_overlay`）：
        // 它得盖住整页——点表格、点日志都算"点别处就收"。挂在带子里时挡板只有一行高，
        // 点下面的内容根本命中不到，菜单就一直挂着（主菜单踩过同一个坑，
        // 见 `menu_bar` 里"挡板挂在 w_full 列上"那段注记）。

        // 外面这层只有一个子元素，**唯一用途是量出标签条的窗口矩形**：
        // 菜单挂在根上、坐标是窗口坐标，锚点要"这条带子的下沿"。
        // 用子元素反推（标签高 h-4、上下各留 2px）也能算，但那是猜的常数，
        // 改一次内边距就悄悄偏 2px；量出来的不会。
        let me = cx.entity().downgrade();
        let strip = div()
            .w_full()
            .flex_shrink_0()
            .on_children_prepainted(move |bounds: Vec<Bounds<Pixels>>, _w, cx: &mut App| {
                let bottom = bounds
                    .first()
                    .map(|b| f32::from(b.origin.y + b.size.height))
                    .unwrap_or(0.0);
                me.update(cx, |this, _cx| this.session_chrome.tab_strip.set_bottom(bottom)).ok();
            })
            .child(row);
        Some(strip.into_any_element())
    }

/// 拖动中的**目标下标**：把被拖标签放到哪儿（0..标签数-1，已扣除"它自己占的那一格"）。
///
/// 判据不是"光标越过谁的左边界"——那样向左要拖满**一整个**标签宽度，
/// 第二个标签想挪到最左就得把光标拖到标签条外面去，实际上永远挪不动
/// （老实现就是 `x < lefts[i]`，左边界的 lefts[0] 差不多就是 0，越不过去）。
///
/// 现在的判据：把被拖标签当成**真的跟着光标走**，用它的**左边缘**比左邻居的中点、
/// **右边缘**比右邻居的中点。越过中点就换位，左右各半格，两个方向手感对称。
///
/// `start` 是按下时的光标 x（用来算"按在标签内的哪个偏移"，全程不变）；
/// `bounds` 是每帧采到的 `(左边界, 宽度)`。
pub fn drop_target(bounds: &[(f32, f32)], from: usize, start: f32, x: f32) -> usize {
    crate::foundation::pane::drop_target(bounds, from, start, x)
}

    /// 诊断入口：分离第 `index` 个标签（0 起）。
    pub(crate) fn diag_detach(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(id) = self.session.stack().get(index).map(|e| e.id) else {
            return;
        };
        self.detach_session(id, cx);
    }

    /// 诊断入口：切到第 `index` 个标签（0 起）。
    ///
    /// 走的是**点击标签那一条路**（`activate_session`），不是另写一条：
    /// 切标签是鼠标手势，脚本合不出来，而"切回旧会话内容没了"这类毛病
    /// 恰恰只在切换时出现（2026-11-18 搭档实报）。
    pub(crate) fn diag_activate(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(id) = self.session.stack().get(index).map(|e| e.id) else {
            return;
        };
        self.activate_session(id, cx);
    }

    /// 诊断入口：给第 `index` 个标签开右键菜单（0 起）。
    ///
    /// 与鼠标右键走**同一个状态位**，所以 dump 报的就是屏幕上弹的那一份。
    pub(crate) fn diag_tab_menu(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(id) = self.session.stack().get(index).map(|e| e.id) else {
            return;
        };
        self.session_chrome.tab_menu = Some(id);
        cx.notify();
    }

    /// 松手时的收尾：栏内重排、栏外分离、没拖动就激活。
    ///
    /// 分段判据（旧栈 `MainForm.pas:832-900`）：
    /// **离开标签栏才算分离**，只是横向挪动仍然只是重排。
    pub(crate) fn finish_drag(
        shell: &mut Shell,
        // 横向位置不用了：目标下标在拖动过程中已经算好（`tab_hover`），
        // 松手这一刻只看纵向——出栏 = 分离，栏内 = 落位。
        _x: f32,
        y: f32,
        strip_h: f32,
        cx: &mut Context<Shell>,
    ) {
        // 树宽拖动也走这一条松手：两个手势互斥，但收尾都在这里清干净，
        // 免得"松了手还粘着"（下次鼠标一动树宽自己跑）。
        shell.session_chrome.set_tree_drag(None);
        let Some((id, drag)) = shell.session_chrome.tab_drag.take() else {
            return;
        };
        let hover = shell.session_chrome.tab_hover.take();
        if !drag.moved {
            // 没越过 4px：这就是一次点击 → 控制器流程激活。
            shell.activate_session(id, cx);
            return;
        }
        if y > shell.session_chrome.tab_strip.top() + strip_h {
            // 拖出栏外 → 控制器流程分离。
            shell.detach_session(id, cx);
            return;
        }
        // `tab_hover` 已经是**目标下标**（`drop_target` 扣过"被拖标签自己那一格"）。
        // 栏内落位：重排是控制器的宿主命令。
        if let Some(to) = hover {
            if shell.session.reorder_tab(id, to) {
                cx.notify();
            }
        }
        cx.notify();
    }

    /// 薄壳转发：分离流程在控制器（`controller/flows`）；业务顺序不在页级。
    pub(crate) fn detach_session(&mut self, id: SessionId, cx: &mut Context<Self>) {
        crate::session::controller::detach_session(self, id, cx);
        cx.notify();
    }

    /// 薄壳转发：关闭全部会话。
    pub(crate) fn close_all_sessions(&mut self, cx: &mut Context<Self>) {
        crate::session::controller::close_all_sessions(self, cx);
        cx.notify();
    }

    /// 薄壳转发：保存当前会话（`as_copy` = 另存为）。
    pub(crate) fn save_active_session(&mut self, as_copy: bool, cx: &mut Context<Self>) {
        crate::session::controller::save_active_session(self, as_copy, cx);
        cx.notify();
    }

    /// 薄壳转发：另存为开编辑窗。
    pub(crate) fn save_as_target_session(&mut self, cx: &mut Context<Self>) {
        crate::session::controller::save_as_target_session(self, cx);
        cx.notify();
    }

    /// 薄壳转发：编辑当前目标会话。
    pub(crate) fn edit_target_session(&mut self, cx: &mut Context<Self>) {
        crate::session::controller::edit_target_session(self, cx);
        cx.notify();
    }

    /// 树上当前选中的历史条目：`(用户保存?, 下标)`（取数在控制器流程）。
    pub(crate) fn selected_history_entry(&self) -> Option<(bool, usize)> {
        crate::session::controller::selected_history_entry(self)
    }

    /// 薄壳转发：历史条目打开。
    pub(crate) fn open_history_entry(&mut self, saved: bool, index: usize, cx: &mut Context<Self>) {
        crate::session::controller::open_history_entry(self, saved, index, cx);
        cx.notify();
    }

    /// 标签菜单条目（数据由控制器给；渲染与 dump 同值）。
    fn tab_menu_items(&self, target: SessionId) -> Vec<(String, Vec<SessionId>)> {
        self.session
            .tab_menu_items(&|k| self.i18n.t(k).to_string(), target)
    }

    /// 菜单锚点：**当前标签的左边界** + **标签条下沿**（窗口坐标）。
    ///
    /// 两个都取自实测几何（`tab_bounds` / `tab_strip_bottom`），不写死常数：
    /// - 左边对齐当前标签，不是对齐页面左缘（早先是 `left(px(gap))`，
    ///   于是不管右键哪条标签，菜单都贴在窗口最左边——搭档实报）；
    /// - 上边贴标签条下沿，与标签**垂直紧贴**。
    ///
    /// 还没量到几何（首帧）时左边界退回 0：宁可一帧贴左，也别画到窗口外。
    pub(crate) fn tab_menu_anchor(
        bounds: &[(f32, f32)],
        strip_bottom: f32,
        pos: usize,
    ) -> (f32, f32) {
        crate::foundation::pane::TabStripGeometry::anchor_of(bounds, strip_bottom, pos)
    }

    /// 标签右键菜单浮层。
    ///
    /// 挂 `Shell` 根（窗口坐标），与右键菜单 / 各种下拉同一条口径：
    /// - 坐标系是**窗口**，挂在页面里会再叠一次"页面顶部到窗口顶部"的偏移；
    /// - 挡板是**整窗**大小，点任何地方都收得住。之前挡板只有标签条那一行高，
    ///   点下面的表格命中不到，菜单就一直挂着（搭档报的"失去焦点后不消失"）。
    pub(crate) fn tab_menu_overlay(
        &self,
        theme: crate::Theme,
        metrics: crate::Metrics,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let target = self.session_chrome.tab_menu?;
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();

        let ids: Vec<pc_core::command::SessionId> =
            self.session.stack().iter().map(|e| e.id).collect();
        let pos = ids.iter().position(|id| *id == target).unwrap_or(0);
        let (left, top) = self.session_chrome.tab_strip.anchor(pos);
        // 夹右边界：最右那条标签上弹菜单时，别让面板一半出窗（那一半点不到）。
        // 宽度按面板自己的 min_w 估：这里只要"不出窗"，不需要像素级精确。
        let card_w = small * 9.0 + gap * 2.0;
        let win_w = f32::from(window.viewport_size().width);
        let left = left.min((win_w - card_w - gap).max(0.0));

        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .p_2()
            .min_w(px(small * 9.0))
            .bg(rgb(theme.color(Role::SurfaceRaised)))
            .border_1()
            .border_color(rgb(theme.color(Role::Border)))
            .rounded_md()
            .text_size(px(small))
            .text_color(rgb(theme.color(Role::TextPrimary)));

        for (label, victims) in self.tab_menu_items(target) {
            let on_pick = cx.listener(
                move |this: &mut Shell,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    this.close_ids(victims.clone(), cx);
                    this.session_chrome.tab_menu = None;
                    cx.notify();
                },
            );
            card = card.child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .child(label)
                    .on_mouse_down(MouseButton::Left, on_pick),
            );
        }

        // 挡板：点别处就收。左右键各建一个监听器——`cx.listener` 返回的闭包不是
        // `Copy`，一个挂两处编译不过。
        let dismiss_left = cx.listener(
            |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                this.session_chrome.tab_menu = None;
                cx.notify();
            },
        );
        let dismiss_right = cx.listener(
            |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                this.session_chrome.tab_menu = None;
                cx.notify();
            },
        );

        let overlay = div()
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .occlude()
            .on_mouse_down(MouseButton::Left, dismiss_left)
            .on_mouse_down(MouseButton::Right, dismiss_right)
            .child(card.absolute().top(px(top)).left(px(left)));

        // `deferred` 必须：整窗自绘没有原生弹出层，绘制顺序就是层级，
        // 不延后会被页面内容盖住（见 CONVENTIONS 那条）。
        Some(deferred(overlay).with_priority(21).into_any_element())
    }

    /// 薄壳转发：批量关闭（一次通知一次）。
    /// 批量关闭入口：逐个过脏页闸门（一次只弹一个确认框）。
    pub(crate) fn close_ids(&mut self, ids: Vec<SessionId>, cx: &mut Context<Self>) {
        crate::session::controller::request_close_ids(self, ids, cx);
        cx.notify();
    }

    /// 薄壳转发：激活会话（控制器流程）。
    pub(crate) fn activate_session(&mut self, id: SessionId, cx: &mut Context<Self>) {
        crate::session::controller::activate_session(self, id, cx);
        cx.notify();
    }

    /// 用户入口关闭指定会话（标签 × / 关闭命令）：先过脏页闸门，有未保存修改时弹三选一。
    pub(crate) fn close_session(&mut self, id: SessionId, cx: &mut Context<Self>) {
        crate::session::controller::request_close_session(self, id, cx);
        cx.notify();
    }

    /// **立即关闭**指定会话（不过脏页闸门）：给已确认保存/放弃与内部收尾用。
    pub(crate) fn close_session_now(&mut self, id: SessionId, cx: &mut Context<Self>) {
        crate::session::controller::close_session(self, id, cx);
        cx.notify();
    }

    /// 往**目标会话**的操作历史里记一行（带会话身份入口只写目标会话）。
    pub(crate) fn log_op_to(&mut self, id: pc_core::command::SessionId, text: impl Into<String>) {
        let stamp = pc_platform::clock::now().hms();
        if let Some(doc) = self.session.doc_mut(id) {
            doc.log_line(&stamp, text);
        }
    }

    /// 往**目标会话**一次记多行（共用同一个时间戳）：批量操作的汇总行与受影响清单
    /// 必须落在一起，不能一行 21:20:23、下一行 21:20:24。
    pub(crate) fn log_op_lines_to(
        &mut self,
        id: pc_core::command::SessionId,
        texts: Vec<String>,
    ) {
        let stamp = pc_platform::clock::now().hms();
        if let Some(doc) = self.session.doc_mut(id) {
            for text in texts {
                doc.log_line(&stamp, text);
            }
        }
    }

    /// 往**当前会话**的操作历史里记一行（没有活动会话时什么也不做）。
    ///
    /// 时间戳在这里统一取：core 不读时钟，界面层取一次比"每个调用点各取一次"整齐。
    pub(crate) fn log_op(&mut self, text: impl Into<String>) {
        if self.session.at_home() {
            return;
        }
        let id = self.session.active();
        self.log_op_to(id, text);
    }

    /// 诊断：往当前会话的操作历史里灌 N 行（判据用，见 `StartupOptions::diag_log_lines`）。
    ///
    /// 文案走语言键而不是 `format!` 拼序号：句子不塞变量是既定口径，
    /// 而判据关心的只是**行数**，不是每行写了什么。
    pub(crate) fn diag_fill_log(&mut self, n: u32) {
        let line = self.i18n.t(keys::LOG_DIAG_LINE).to_string();
        for _ in 0..n {
            self.log_op(line.clone());
        }
    }

    /// 标签栏的 dump。
    pub(crate) fn dump_tabs(&self) -> serde_json::Value {
        let items: Vec<serde_json::Value> = tabs(self)
            .into_iter()
            .map(|t| {
                serde_json::json!({
                    "id": t.id.raw(),
                    "kind": t.kind.key(),
                    "name": t.name,
                    "active": t.active,
                })
            })
            .collect();
        serde_json::json!({ "count": items.len(), "items": items })
    }

    /// 标签右键菜单的 dump。
    ///
    /// 三件事必须能从数据里读，不靠截图：
    /// - **锚点**：菜单左边界 = 被右键那条标签的左边界，上边 = 标签条下沿；
    /// - **条目**：一条数据两处用（`tab_menu_items`），屏幕上画几条这里就报几条；
    /// - **开没开**：判据要能断言"点别处之后它关了"。
    pub(crate) fn dump_tab_menu(&self) -> serde_json::Value {
        let Some(target) = self.session_chrome.tab_menu else {
            return serde_json::json!({ "open": false });
        };
        let ids: Vec<pc_core::command::SessionId> =
            self.session.stack().iter().map(|e| e.id).collect();
        let pos = ids.iter().position(|id| *id == target).unwrap_or(0);
        let (left, top) = self.session_chrome.tab_strip.anchor(pos);
        serde_json::json!({
            "open": true,
            "target": target.raw(),
            "index": pos,
            "left": left,
            "top": top,
            // 被对齐的那条标签的左边界（量不到就是 null，别报 0 冒充）
            "anchor_left": self.session_chrome.tab_strip.bounds().get(pos).map(|(l, _)| *l),
            "strip_bottom": self.session_chrome.tab_strip.bottom(),
            "items": self
                .tab_menu_items(target)
                .into_iter()
                .map(|(label, _)| label)
                .collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::Shell;

    /// `Shell::tab_menu_anchor` 是关联函数（它是"标签这一族"的行为，不是散落的工具），
    /// 测试里走类型名调用。
    fn tab_menu_anchor(bounds: &[(f32, f32)], strip_bottom: f32, pos: usize) -> (f32, f32) {
        Shell::tab_menu_anchor(bounds, strip_bottom, pos)
    }

    /// 菜单左边对齐**被右键那条标签**，不是页面左缘（搭档实报的那条）。
    ///
    /// 早先写的是 `left(px(gap))`，于是不管右键哪条标签，面板都贴在窗口最左边
    /// ——截图里第二条标签的菜单从页面左边缘弹出来。
    #[test]
    fn menu_aligns_to_the_clicked_tab_not_the_page_edge() {
        // 两条标签：第一条 8..68，第二条 70..120。
        let bounds = [(8.0, 60.0), (70.0, 50.0)];
        assert_eq!(tab_menu_anchor(&bounds, 34.0, 0), (8.0, 34.0));
        assert_eq!(tab_menu_anchor(&bounds, 34.0, 1), (70.0, 34.0));
    }

    /// 上边贴标签条**下沿**：菜单与标签垂直紧贴，不留缝也不压住标签。
    #[test]
    fn menu_hangs_flush_under_the_strip() {
        let bounds = [(8.0, 60.0)];
        assert_eq!(tab_menu_anchor(&bounds, 34.0, 0).1, 34.0);
    }

    /// 首帧还没量到几何：退回 0（贴左），别拿越界下标去取。
    #[test]
    fn missing_geometry_falls_back_to_zero() {
        assert_eq!(tab_menu_anchor(&[], 0.0, 3), (0.0, 0.0));
    }
}
