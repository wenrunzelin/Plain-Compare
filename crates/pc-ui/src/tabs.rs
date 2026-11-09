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

use pc_core::command::{ModuleKind, SessionId};
use pc_core::lang::keys;
use pc_core::{FontRole, Role};

use crate::compare::auto_name;
use crate::Shell;

/// 起手阈值：按下后移动超过 4px 才算"在拖"，否则仍然是一次点击。
///
/// 没有这个阈值，手抖一下就把标签拖歪了——旧栈 `MainForm.pas:779` 同样是 4px。
const DRAG_THRESHOLD: f32 = 4.0;

/// 一条标签的显示数据（dump 也用这份，保证"看到的"和"断言的"同源）。
pub(crate) struct TabView {
    pub id: SessionId,
    pub kind: ModuleKind,
    pub name: String,
    pub active: bool,
}

/// 从会话栈 + 页面数据算出标签列表。
pub(crate) fn tabs(shell: &Shell) -> Vec<TabView> {
    let active = shell.sessions.active();
    shell
        .sessions
        .stack()
        .iter()
        .map(|e| {
            let doc = shell.docs.iter().find(|(id, _)| *id == e.id).map(|(_, d)| d);
            // 名字：**用户保存过就用记录里的名字**，没保存过才用自动名（左文件夹名）。
            //
            // 早先一律用自动名，于是"把会话另存为『我的备份对比』"之后标签还写着
            // `Tools`，看着像名字没生效；P5 把路径改成可编辑之后这个问题更明显
            // （换个目录，用户起的名字也跟着没了）。
            let name = match doc {
                Some(d) if !d.left.is_empty() || !d.right.is_empty() => {
                    let kind = if d.kind == ModuleKind::Text {
                        pc_core::SessionKind::Text
                    } else {
                        pc_core::SessionKind::Folder
                    };
                    shell
                        .store
                        .find_saved(kind, &d.left, &d.right)
                        .and_then(|i| shell.store.saved_at(i))
                        .map(|r| r.name.trim().to_string())
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| auto_name(&d.left, &d.right))
                }
                _ => shell
                    .i18n
                    .t(title_key(doc.map(|d| d.kind).unwrap_or(e.module)))
                    .to_string(),
            };
            TabView {
                id: e.id,
                kind: doc.map(|d| d.kind).unwrap_or(e.module),
                name,
                active: e.id == active,
            }
        })
        .collect()
}

/// 标签在"还没有路径"时的兜底标题。
///
/// 自由函数而不是 `impl ModuleKind`：`ModuleKind` 定义在 `pc-core`，
/// 跨 crate 不能给它加固有实现（孤儿规则）。
fn title_key(kind: ModuleKind) -> &'static str {
    match kind {
        ModuleKind::Text => keys::CMP_TITLE_TEXT,
        _ => keys::CMP_TITLE_FOLDER,
    }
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
                    this.tab_drag = Some((id, f32::from(ev.position.x), false));
                    this.tab_hover = None;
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
                    this.tab_menu = Some(id);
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
                this.tab_bounds = boxes;
                this.tab_strip_top = top;
            })
            .ok();
        });

        // 拖拽中：越过阈值才算"在拖"，并按鼠标 x 算目标位置。
        row = row.on_mouse_move(cx.listener(
            |this: &mut Shell, ev: &MouseMoveEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                let Some((id, start, moved)) = this.tab_drag else {
                    return;
                };
                let x = f32::from(ev.position.x);
                if !moved && (x - start).abs() < DRAG_THRESHOLD {
                    return;
                }
                this.tab_drag = Some((id, start, true));
                let Some(from) = this.sessions.stack().iter().position(|e| e.id == id) else {
                    return;
                };
                this.tab_hover = Some(Shell::drop_target(&this.tab_bounds, from, start, x));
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
                me.update(cx, |this, _cx| this.tab_strip_bottom = bottom).ok();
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
    let Some(&(from_left, from_w)) = bounds.get(from) else {
        // 还没采到几何（首帧）：保持原位，别乱跳。
        return from;
    };
    let grab = start - from_left;
    let dragged_left = x - grab;
    let dragged_right = dragged_left + from_w;

    let mut to = 0usize;
    for (i, (left, w)) in bounds.iter().enumerate() {
        if i == from {
            continue;
        }
        let center = left + w / 2.0;
        let counted = if i < from {
            // 左边的：左边缘还在它中点右侧 → 我还没越过去，它仍排在我前面。
            dragged_left >= center
        } else {
            // 右边的：我的右边缘过了它中点 → 我已经越过它了。
            dragged_right > center
        };
        if counted {
            to += 1;
        }
    }
    to
}

    /// 诊断入口：分离第 `index` 个标签（0 起）。
    pub(crate) fn diag_detach(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(id) = self.sessions.stack().get(index).map(|e| e.id) else {
            return;
        };
        self.detach_session(id, cx);
    }

    /// 诊断入口：给第 `index` 个标签开右键菜单（0 起）。
    ///
    /// 与鼠标右键走**同一个状态位**，所以 dump 报的就是屏幕上弹的那一份。
    pub(crate) fn diag_tab_menu(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(id) = self.sessions.stack().get(index).map(|e| e.id) else {
            return;
        };
        self.tab_menu = Some(id);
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
        shell.tree_drag = None;
        let Some((id, _, moved)) = shell.tab_drag.take() else {
            return;
        };
        let hover = shell.tab_hover.take();
        if !moved {
            // 没越过 4px：这就是一次点击。
            shell.activate_session(id, cx);
            return;
        }
        if y > shell.tab_strip_top + strip_h {
            shell.detach_session(id, cx);
            return;
        }
        // `tab_hover` 已经是**目标下标**（`drop_target` 扣过"被拖标签自己那一格"），
        // 这里不能再做 `at - 1` 的折算——那是老口径（插入位置）的算法。
        if let Some(to) = hover {
            if let Some(from) = shell.sessions.stack().iter().position(|e| e.id == id) {
                if shell.sessions.reorder(from, to) {
                    cx.notify();
                }
            }
        }
        cx.notify();
    }

    /// 把一条会话分离到新窗口。
    ///
    /// 三步，顺序不能换：**先写交接单 → 再拉起新实例 → 最后本窗口放手**。
    /// 反过来的话，中间失败就是"会话两边都没了"。
    pub(crate) fn detach_session(
        &mut self,
        id: pc_core::command::SessionId,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self
            .docs
            .iter()
            .find(|(sid, _)| *sid == id)
            .map(|(_, d)| d.clone())
        else {
            return;
        };
        let handoff = pc_core::Handoff {
            kind: if doc.kind == ModuleKind::Text {
                pc_core::SessionKind::Text
            } else {
                pc_core::SessionKind::Folder
            },
            name: auto_name(&doc.left, &doc.right),
            left: doc.left.clone(),
            right: doc.right.clone(),
        };
        let Ok(text) = handoff.to_json() else { return };
        let path = std::env::temp_dir().join(format!("plaincompare-handoff-{}.json", id.raw()));
        if pc_platform::atomic_write(&path, &text).is_err() {
            return;
        }
        let args = vec![
            "--open-session".to_string(),
            path.display().to_string(),
        ];
        if pc_platform::spawn::spawn_self(&args).is_err() {
            // 新实例没起来：**本窗口不放走这条会话**，用户还能继续用它。
            let _ = std::fs::remove_file(&path);
            return;
        }
        let Some((_entry, change)) = self.sessions.detach(id) else {
            return;
        };
        crate::apply_session_change(cx, &change);
        self.docs.retain(|(sid, _)| *sid != id);
        if self.sessions.at_home() {
            self.viewing_home = true;
        }
        cx.notify();
    }

    /// 关闭所有会话（菜单「关闭所有会话」）。逐个关，关完回主页。
    pub(crate) fn close_all_sessions(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<pc_core::command::SessionId> =
            self.sessions.stack().iter().map(|e| e.id).collect();
        if ids.is_empty() {
            return;
        }
        // 复用 `close_ids`：它已经处理了"关完最后一个回主页"与"一次通知"。
        self.close_ids(ids, cx);
    }

    /// 保存当前会话进「用户保存」。`as_copy` = 另存为（名字加序号、算新的一条）。
    ///
    /// 与编辑窗里的「保存」是同一件事的两条入口：这里作用于**当前标签**，
    /// 那里作用于编辑窗里选好的两侧。
    pub(crate) fn save_active_session(&mut self, as_copy: bool, cx: &mut Context<Self>) {
        let target = self
            .active_doc()
            .map(|d| (d.kind, d.left.clone(), d.right.clone(), d.loaded()));
        let Some((kind, left, right, loaded)) = target else {
            self.prompt_no_target(cx);
            return;
        };
        if !loaded {
            // 两侧没就绪就别存：存进去的是一条打不开的会话，比没存更糟。
            self.prompt_no_target(cx);
            return;
        }

        let base = crate::compare::sanitize_name("", &left, &right);
        let name = if as_copy {
            // 另存为：名字自动加序号（无序号 → （1），（N）→ （N+1）），不动原会话。
            pc_core::session_store::copy_name(&base)
        } else {
            base
        };
        let rec = pc_core::SessionRecord {
            kind: crate::compare::kind2kind(kind),
            name,
            left: left.clone(),
            right: right.clone(),
            description: String::new(),
            created_at: pc_platform::clock::unix_now(),
            last_used_at: pc_platform::clock::unix_now(),
            // 规则跟着会话走：从页面上存下来的这条要带上它当前的规则。
            rules: self
                .active_doc()
                .map(|d| d.rules.clone())
                .unwrap_or_default(),
            // 视图状态同理：存下来的这条带着"我现在的样子"。
            toolbar_hidden: self.active_doc().map(|d| d.toolbar_hidden).unwrap_or(false),
        };
        // 普通保存：用户保存里已有同一条就更新它（**别堆重复**）；
        // 另存为：永远新增，那是"复制一份"的语义。
        let existing = self
            .find_record(kind, &left, &right)
            .filter(|(saved, _)| *saved)
            .map(|(_, i)| i);
        match (as_copy, existing) {
            (false, Some(i)) => {
                let _ = self.store.update_saved(i, rec);
            }
            _ => {
                self.store.add_saved(rec);
                let _ = self.remember_active(pc_platform::clock::unix_now());
            }
        }
        // 存进用户保存之后，自动保存里那条同身份的要摘掉——否则同一条会话在树上
        // 出现两次，用户点过保存却看见历史里还在，会以为保存没生效。
        // 另存为不算：那是"复制一份"，原会话（含它在历史里的那条）都不该动。
        if !as_copy {
            self.drop_auto_of(kind, &left, &right);
        }
        cx.notify();
    }

    /// 另存为：**开会话编辑窗**（按目标会话的类型），确认后新增一条副本。
    ///
    /// 目标与「编辑会话」同一条口径：比较页 → 当前标签；主页 → 树上选中项。
    /// 面板里改动了路径也照改——副本是按编辑后的两侧建的。
    pub(crate) fn save_as_target_session(&mut self, cx: &mut Context<Self>) {
        // 预填"整份会话"：名字、描述、规则都要带上——副本 = 这一条再来一份，
        // 不只是两侧路径一样。
        let from_tab = if self.showing_compare() {
            let Some(doc) = self.active_doc() else {
                self.prompt_no_target(cx);
                return;
            };
            Some((
                doc.kind,
                crate::compare::auto_name(&doc.left, &doc.right),
                doc.left.clone(),
                doc.right.clone(),
                doc.rules.clone(),
            ))
        } else {
            None
        };
        let target = from_tab.or_else(|| {
            let (saved, index) = self.selected_history_entry()?;
            let rec = if saved {
                self.store.saved().get(index)
            } else {
                self.store.auto().get(index)
            }?;
            Some((
                crate::compare::kind2module(rec.kind),
                rec.name.clone(),
                rec.left.clone(),
                rec.right.clone(),
                rec.rules.clone(),
            ))
        });
        let Some((kind, name, left, right, rules)) = target else {
            self.prompt_no_target(cx);
            return;
        };
        self.open_session_editor_with(
            kind,
            Some(crate::compare_edit::Prefill {
                name,
                left,
                right,
                // 另存为：描述从记录里带不了（这里只有路径与规则），留空让用户填。
                description: String::new(),
                rules,
                target: crate::compare_edit::EditTarget::SaveAs,
            }),
            cx,
        );
    }

    /// 编辑当前目标会话（`04-界面与交互设计.md` §4 第 247 行：**编辑目标随视图切换**）。
    ///
    /// - 比较页可见 → 编辑**当前标签**那条会话；
    /// - 主页可见 → 编辑**会话树上选中的**那条。
    pub(crate) fn edit_target_session(&mut self, cx: &mut Context<Self>) {
        if self.showing_compare() {
            let target = self
                .active_doc()
                .map(|d| (d.kind, d.left.clone(), d.right.clone()));
            let Some((kind, left, right)) = target else {
                self.prompt_no_target(cx);
                return;
            };
            match self.find_record(kind, &left, &right) {
                Some((saved, index)) => self.open_session_editor_for(saved, index, cx),
                // 还没进过历史（例如刚从命令行/拖放拉起的临时比较）：
                // 按"新建"处理，两侧预填——用户想要的仍然是"改这两侧"。
                // 还没进过历史（例如刚从命令行/拖放拉起的临时比较）：
                // 按"新建"处理，两侧预填——用户想要的仍然是"改这两侧"。
                None => self.open_session_editor_with(
                    kind,
                    Some(crate::compare_edit::Prefill {
                        name: crate::compare::auto_name(&left, &right),
                        left,
                        right,
                        description: String::new(),
                        rules: self
                            .active_doc()
                            .map(|d| d.rules.clone())
                            .unwrap_or_default(),
                        target: crate::compare_edit::EditTarget::New,
                    }),
                    cx,
                ),
            }
            return;
        }
        match self.selected_history_entry() {
            Some((saved, index)) => self.open_session_editor_for(saved, index, cx),
            None => self.prompt_no_target(cx),
        }
    }

    /// 树上当前选中的历史条目。主页的「打开 / 编辑」与 Ctrl+E 共用这一处取数。
    pub(crate) fn selected_history_entry(&self) -> Option<(bool, usize)> {
        let i = self.tree_cursor?;
        crate::session_tree::rows(self)
            .get(i)
            .and_then(|r| r.entry)
    }

    /// 没有作用对象时的提示。**不静默**：点了没反应会被当成功能坏了。
    fn prompt_no_target(&mut self, cx: &mut Context<Self>) {
        self.show_prompt(
            crate::PromptRequest::message(keys::PROMPT_NO_TARGET_TITLE, keys::PROMPT_NO_TARGET_BODY),
            cx,
        );
    }

    /// 从树上打开一条历史会话。
    ///
    /// 两件事一起做，顺序不能反：
    /// 1. 打开（同一路径对已开着就激活，不新建）；
    /// 2. 把它在自动保存里的时间挪到今天——**打开过就算用过**，
    ///    否则它在树上永远沉在"超过 6 天前"（旧栈 `MainForm.pas:3164`）。
    pub(crate) fn open_history_entry(&mut self, saved: bool, index: usize, cx: &mut Context<Self>) {
        let rec = if saved {
            self.store.saved().get(index).cloned()
        } else {
            self.store.auto().get(index).cloned()
        };
        let Some(rec) = rec else {
            return;
        };
        let kind = match rec.kind {
            pc_core::SessionKind::Text => ModuleKind::Text,
            pc_core::SessionKind::Folder => ModuleKind::Folder,
        };
        // **已经开着就只切过去，不重扫**（搭档 2026-11-04 定，抄旧栈的口径）。
        //
        // 树、近期会话、菜单「打开会话」这些都是**切换入口**：用户从比较页回主页，
        // 再点同一个会话，期望是"回到刚才那张表"，而不是"重新读一遍磁盘"。
        // 以前这里直接走 `open_or_activate_ruled`，它对已开会话也会
        // `set_sides` + `start_scan`，屏幕上先闪成空表再重新长出来。
        //
        // 规则也不覆盖：切换是回到**活着的那个会话**，它有自己的规则与展开状态；
        // 历史条目里的 rules 是快照，只在真正新建会话时用。
        if let Some(id) = self.find_open(kind, &rec.left, &rec.right) {
            self.activate_session(id, cx);
            // 「最近用过」的时间两类都要刷：用户保存的那类以前从不刷新，
            // 于是它在主页「最近会话」里按保存时间排队，名额一满就被挤掉。
            self.store.touch_used(
                rec.kind,
                &rec.left,
                &rec.right,
                pc_platform::clock::unix_now(),
            );
            return;
        }
        self.open_or_activate_ruled(
            kind,
            rec.left.clone(),
            rec.right.clone(),
            Some(rec.rules.clone()),
            cx,
        );

        // 记日志的动作在 `open_or_activate_ruled` 里统一做（四条入口共用），
        // 这里不再单独记一次——否则一次打开会留下两行。
        self.store.touch_used(
            rec.kind,
            &rec.left,
            &rec.right,
            pc_platform::clock::unix_now(),
        );
        cx.notify();
    }

    /// 标签菜单的条目。**一份数据两处用**：画菜单与 dump 都问它，
    /// 否则判据说"有四项"而屏幕上只画了三项。
    ///
    /// 「关闭左侧 / 右侧」**只在真有时出现**，不是置灰（旧栈 `MainForm.pas:2740`）：
    /// 禁用项会被当成"功能坏了"，而它其实只是"这条标签在最左边"。
    fn tab_menu_items(
        &self,
        target: pc_core::command::SessionId,
    ) -> Vec<(String, Vec<pc_core::command::SessionId>)> {
        let ids: Vec<pc_core::command::SessionId> =
            self.sessions.stack().iter().map(|e| e.id).collect();
        let pos = ids.iter().position(|id| *id == target).unwrap_or(0);

        let mut items: Vec<(String, Vec<pc_core::command::SessionId>)> = vec![
            (self.i18n.t(keys::TAB_CLOSE).to_string(), vec![target]),
            (
                self.i18n.t(keys::TAB_CLOSE_OTHERS).to_string(),
                ids.iter().copied().filter(|id| *id != target).collect(),
            ),
        ];
        if pos > 0 {
            items.push((
                self.i18n.t(keys::TAB_CLOSE_LEFT).to_string(),
                ids[..pos].to_vec(),
            ));
        }
        if pos + 1 < ids.len() {
            items.push((
                self.i18n.t(keys::TAB_CLOSE_RIGHT).to_string(),
                ids[pos + 1..].to_vec(),
            ));
        }
        items.push((self.i18n.t(keys::TAB_CLOSE_ALL).to_string(), ids.clone()));
        items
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
        (
            bounds.get(pos).map(|(left, _)| *left).unwrap_or(0.0),
            strip_bottom,
        )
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
        let target = self.tab_menu?;
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();

        let ids: Vec<pc_core::command::SessionId> =
            self.sessions.stack().iter().map(|e| e.id).collect();
        let pos = ids.iter().position(|id| *id == target).unwrap_or(0);
        let (left, top) = Self::tab_menu_anchor(&self.tab_bounds, self.tab_strip_bottom, pos);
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
                    this.tab_menu = None;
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
                this.tab_menu = None;
                cx.notify();
            },
        );
        let dismiss_right = cx.listener(
            |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                this.tab_menu = None;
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

    /// 批量关掉一批会话。**一次通知一次**：逐条 notify 会让界面连闪。
    pub(crate) fn close_ids(
        &mut self,
        ids: Vec<pc_core::command::SessionId>,
        cx: &mut Context<Self>,
    ) {
        for id in ids {
            if let Some(change) = self.sessions.close(id) {
                crate::apply_session_change(cx, &change);
                self.docs.retain(|(sid, _)| *sid != id);
            }
        }
        if self.sessions.at_home() {
            self.viewing_home = true;
        }
        cx.notify();
    }

    /// 激活一条会话（移到栈顶），并回到它的页面。
    pub(crate) fn activate_session(&mut self, id: pc_core::command::SessionId, cx: &mut Context<Self>) {
        if !self.sessions.activate(id) {
            return;
        }
        // 激活会话 = 离开主页。不清这个标志的话，点标签后还停在主页上。
        self.viewing_home = false;
        self.page = crate::Page::Home;
        // 切过来就是"现在看这一页"：定时刷新（若开着）从这里重新算起，
        // 否则刚点开的会话可能下一秒就被刷一遍。
        self.arm_auto_refresh(cx);
        cx.notify();
    }

    /// 关掉**指定**会话（不一定是栈顶）。
    pub(crate) fn close_session(&mut self, id: pc_core::command::SessionId, cx: &mut Context<Self>) {
        let Some(change) = self.sessions.close(id) else {
            return;
        };
        crate::apply_session_change(cx, &change);
        // 归档：趁 doc 还在，把它的操作历史写成一份文件，再丢。
        // 最后补一行「关闭会话」——让归档文件读起来是一段完整的过程，不是半截。
        if let Some(pos) = self.docs.iter().position(|(sid, _)| *sid == id) {
            let (_, mut doc) = self.docs.remove(pos);
            let t = pc_platform::clock::now();
            let hms = format!("{:02}:{:02}:{:02}", t.hour, t.minute, t.second);
            doc.log.push(&hms, self.i18n.t(keys::LOG_OP_CLOSED).to_string());
            self.archive_session_log(&doc);
        }
        if self.sessions.at_home() {
            self.viewing_home = true;
        }
        cx.notify();
    }

    /// 往**当前会话**的操作历史里记一行（没有活动会话时什么也不做）。
    ///
    /// 时间戳在这里统一取：core 不读时钟，界面层取一次比"每个调用点各取一次"整齐。
    pub(crate) fn log_op(&mut self, text: impl Into<String>) {
        if self.sessions.at_home() {
            return;
        }
        let t = pc_platform::clock::now();
        let stamp = format!("{:02}:{:02}:{:02}", t.hour, t.minute, t.second);
        let id = self.sessions.active();
        if let Some((_, doc)) = self.docs.iter_mut().find(|(sid, _)| *sid == id) {
            doc.log.push(&stamp, text);
        }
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

    /// 把一条会话的操作历史归档到 `LogsOfDeletedSession/`。
    ///
    /// **失败不打扰用户**：归档是留档，不是关闭的前提。为它拦一次关闭、或者弹个框，
    /// 比丢一份日志更烦人。写不进去就算了（目录没权限、磁盘满）。
    fn archive_session_log(&self, doc: &crate::compare::CompareDoc) {
        if doc.log.is_empty() {
            return;
        }
        let Ok(exe_dir) = pc_platform::exe_dir() else {
            return;
        };
        let t = pc_platform::clock::now();
        let stamp = format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            t.year, t.month, t.day, t.hour, t.minute, t.second
        );
        let name = crate::compare::doc_display_name(doc);
        let kind = self.i18n.t(if doc.kind == ModuleKind::Text {
            keys::LOG_ARCH_KIND_TEXT
        } else {
            keys::LOG_ARCH_KIND_FOLDER
        });
        let header = vec![
            format!("{}: {}", self.i18n.t(keys::LOG_ARCH_SESSION), name),
            format!("{}: {kind}", self.i18n.t(keys::LOG_ARCH_KIND)),
            format!("{}: {}", self.i18n.t(keys::LOG_ARCH_LEFT), doc.left),
            format!("{}: {}", self.i18n.t(keys::LOG_ARCH_RIGHT), doc.right),
            format!("{}: {}", self.i18n.t(keys::LOG_ARCH_CLOSED), t.stamp()),
        ];
        let lines = doc.log.to_archive_lines(&header);
        let dir = pc_platform::session_log::dir(&exe_dir);
        let _ = pc_platform::session_log::write(&dir, &name, &stamp, &lines);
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
        let Some(target) = self.tab_menu else {
            return serde_json::json!({ "open": false });
        };
        let ids: Vec<pc_core::command::SessionId> =
            self.sessions.stack().iter().map(|e| e.id).collect();
        let pos = ids.iter().position(|id| *id == target).unwrap_or(0);
        let (left, top) = Self::tab_menu_anchor(&self.tab_bounds, self.tab_strip_bottom, pos);
        serde_json::json!({
            "open": true,
            "target": target.raw(),
            "index": pos,
            "left": left,
            "top": top,
            // 被对齐的那条标签的左边界（量不到就是 null，别报 0 冒充）
            "anchor_left": self.tab_bounds.get(pos).map(|(l, _)| *l),
            "strip_bottom": self.tab_strip_bottom,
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
