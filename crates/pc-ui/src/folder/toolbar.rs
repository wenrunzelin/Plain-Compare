//! 文件夹比较页工具栏（`04-界面与交互设计.md` §6.2）。
//!
//! # 为什么工具栏也是"表的视图"
//!
//! 15 个按钮里 **没有一个是手写的**：每个按钮 = 一条 [`CommandId`] + 一个图标 + 一条文案键。
//! 于是"这个按钮点了执行什么"与菜单、快捷键、右键菜单**同源**——不会出现
//! "工具栏复制成功、菜单复制没反应"这种两套实现漂移。
//!
//! # 为什么图标全是自绘
//!
//! `⇄` `⇒` `▾` 不在 GB2312/GBK 里，中文字体不保证有；换西文字体更会变成方框。
//! 工具栏上这些符号是**必读**的（哪边复制到哪边），缺字形不是难看，是读不出（04-§6.4）。
//! 画法与状态符号同一套：`canvas` + `PathBuilder`，配色只从 `Role` 取。
//!
//! # 按钮顺序 = 分组的顺序
//!
//! 04-§6.2 的分组是 6 条分隔符切出来的七段（2026-11-06 搭档定的顺序）：
//! `[主页] | [刷新][展开][折叠] | [全部][差别▾][相同] |
//!  [复制>][<复制] | [剪切][复制][粘贴] | [交换] | [选项]`。
//! 组号写在表里（`group`），分隔符由"换组"自动插入——加按钮不会漏画分隔符。
//!
//! 排序口径：**看哪儿 → 怎么算 → 挑什么 → 拿内容怎么办 → 会话级设置**。
//! 「刷新」紧跟「主页」是因为它是这一页上最常按的那一颗；剪贴板三连贴近跨侧复制
//! （都是"把内容搬走"），交换、选项各自独占一格，点错的机会最小。

use gpui::*;
// `id` / `on_hover` 来自这两个 trait，`use gpui::*` 不带 trait，得显式引。
use gpui::{InteractiveElement, StatefulInteractiveElement};
use pc_core::command::CommandId;
use pc_core::lang::keys;
use pc_core::{FontRole, Role, ViewFilter};

use crate::paint::{self, ToolIcon};
use crate::{Metrics, Shell, Theme};

/// 一个工具栏按钮。
struct ToolItem {
    /// 点了执行哪条命令。**与菜单同源**，不许在这里内联动作。
    cmd: CommandId,
    icon: ToolIcon,
    /// 文案键。不复用 `cmd.*` 的场合只有两个：
    /// 「会话树」（命令叫「打开会话…」，说的是另一件事）与两个「复制」
    /// （方向由图标表达，文字都只有"复制"二字，见 04-§6.2 的文案来源说明）。
    label: &'static str,
    /// 组号：**换了组就在前面插一条分隔符**。这就是那 5 条竖线。
    group: u8,
    /// 右端画下拉三角（会话树▾ / 差别▾）。
    drop_down: bool,
    /// 图标画在**文字后面**（「复制 →」而不是「→ 复制」）。
    ///
    /// 只有两个方向复制用：它们与普通按钮不同 —— 图标不是"这是什么功能"，
    /// 而是"往哪边去"，跟数字/单位一样属于**后置标注**，读起来是「复制(到)右边」。
    /// 图标在前时第一眼读到的是箭头，容易被当成"前进/后退"（2026-11-05 搭档实报）。
    icon_tail: bool,
}

const ITEMS: [ToolItem; 14] = [
    ToolItem {
        cmd: CommandId::BackHome,
        icon: ToolIcon::Home,
        label: keys::TOOL_HOME,
        group: 0,
        drop_down: false,
        icon_tail: false,
    },
    // ---- 1 组：刷新 / 展开 / 折叠 ----
    // 「刷新」打头：它是这一页上按得最多的一颗（改完文件回来第一件事）。
    ToolItem {
        cmd: CommandId::RefreshTree,
        icon: ToolIcon::Refresh,
        label: keys::CMD_REFRESH_TREE,
        group: 1,
        drop_down: false,
        icon_tail: false,
    },
    ToolItem {
        cmd: CommandId::ExpandAll,
        icon: ToolIcon::Expand,
        label: keys::TOOL_EXPAND,
        group: 1,
        drop_down: false,
        icon_tail: false,
    },
    ToolItem {
        cmd: CommandId::CollapseAll,
        icon: ToolIcon::Collapse,
        label: keys::TOOL_COLLAPSE,
        group: 1,
        drop_down: false,
        icon_tail: false,
    },
    // ---- 2 组：视图过滤器三连 ----
    ToolItem {
        cmd: CommandId::FilterAll,
        icon: ToolIcon::All,
        label: keys::CMD_FILTER_ALL,
        group: 2,
        drop_down: false,
        icon_tail: false,
    },
    ToolItem {
        cmd: CommandId::FilterDifferences,
        icon: ToolIcon::Diff,
        label: keys::CMD_FILTER_DIFF,
        group: 2,
        drop_down: true,
        icon_tail: false,
    },
    ToolItem {
        cmd: CommandId::FilterSame,
        icon: ToolIcon::Same,
        label: keys::CMD_FILTER_SAME,
        group: 2,
        drop_down: false,
        icon_tail: false,
    },
    // ---- 3 组：跨侧复制（哪边复制到哪边）----
    // 两个「复制」的**文字一样、图标相反**：符号不进语言资源（04-§6.2）。
    ToolItem {
        cmd: CommandId::CopyToRight,
        icon: ToolIcon::ArrowRight,
        label: keys::CMD_COPY_ITEMS,
        group: 3,
        drop_down: false,
        icon_tail: true,
    },
    ToolItem {
        cmd: CommandId::CopyToLeft,
        icon: ToolIcon::ArrowLeft,
        label: keys::CMD_COPY_ITEMS,
        group: 3,
        drop_down: false,
        // 右边这颗**不后置**：它保持「← 复制」，与左边改后的「复制 →」
        // 形成面对面的一对（两个箭头都在中间、指向彼此）。两个都后置的话
        // 会变成「复制 → 复制 ←」，箭头一左一右隔着一整个按钮，读不出配对。
        icon_tail: false,
    },
    // ---- 4 组：内部剪贴板 ----
    ToolItem {
        cmd: CommandId::CutItems,
        icon: ToolIcon::Cut,
        label: keys::CMD_CUT_ITEMS,
        group: 4,
        drop_down: false,
        icon_tail: false,
    },
    ToolItem {
        cmd: CommandId::CopyItems,
        icon: ToolIcon::Copy,
        label: keys::CMD_COPY_ITEMS,
        group: 4,
        drop_down: false,
        icon_tail: false,
    },
    ToolItem {
        cmd: CommandId::PasteItems,
        icon: ToolIcon::Paste,
        label: keys::CMD_PASTE_ITEMS,
        group: 4,
        drop_down: false,
        icon_tail: false,
    },
    // ---- 5 组：交换两侧 ----
    ToolItem {
        cmd: CommandId::SwapSides,
        icon: ToolIcon::Swap,
        label: keys::CMD_SWAP_SIDES,
        group: 5,
        drop_down: false,
        icon_tail: false,
    },
    // ---- 6 组：会话设置 ----
    ToolItem {
        // ⚠ 这一格是**会话设置**，不是程序全局选项（2026-11-04 搭档纠的接线错位）。
        // 旧栈那颗齿轮抄的是 BC 的 "Session Settings"：它改的是这条会话怎么比
        // （路径、规则、过滤），而全局选项是"程序长什么样"（主题、字体、日志）。
        // 两件事放同一个齿轮上，用户会去会话设置里找主题、去全局选项里找排除规则。
        cmd: CommandId::EditSession,
        icon: ToolIcon::Gear,
        // 文案：2026-11-11 搭档定「选项」→「编辑会话」，与文本页工具栏同一颗同一样。
        // 叫「选项」时用户以为点开是程序全局选项（主题/字体/日志），
        // 而它开的是**这条会话**的设置（路径、规则、过滤）——名字指着另一件事。
        // 现在两页都用命令自己的文案，不再另立短词。
        // 来源：B @ 963cc32 / 因为这条改名 B 期已定，口径照搬。
        label: keys::TOOL_EDIT_SESSION,
        group: 6,
        drop_down: false,
        icon_tail: false,
    },
];

/// 一个按钮排出来多宽。**渲染与 dump 共用这一份**（两处各算一遍必然走样）。
///
/// 构成 = 图标 + 间隙 + 文字 +（下拉三角那一整块）+ 右侧留白 + 换语言余量。
/// 其中「三角那一整块」是三样之和：三角形本身 `small*0.5`、包着它的可点方块
/// 左右各 `small*0.35`、以及与正文之间的 `inter` —— 少算任何一项，最后那个字
/// 就会被 `overflow_hidden` 裁掉半个（2026-11-05 实报）。
fn item_width(item: &ToolItem, label: &str, font: f32) -> f32 {
    let inter = font * 0.25;
    // 三角那一块 = 三角(0.5) + 左内边距(0.1) + 右内边距(0.35) + 与正文的间隙(0.05)。
    // 左右内边距**故意不等**：左边几乎贴死文字（与间隙合计 2px，2026-11-05 搭档两轮
    // 定下来的：先 7.8 → 3.9，再 3.9 → 2），右边留够，好让 6.5px 的三角仍然点得中。
    let caret_box_w = if item.drop_down {
        font * (0.5 + 0.1 + 0.35 + 0.05)
    } else {
        0.0
    };
    // 下限：两字按钮在旧栈 44px（8pt）下换算过来约 3.4 个字宽，
    // 保证图标 + 短词不会挤成一条缝。
    let min_w = font * 3.4;
    let content = font + inter + text_width(label, font) + caret_box_w;
    // 文字右侧留白**收到 `0.3` 个字宽**（原 0.5）：整排按钮那 0.2 的差就是几十像素，
    // 正好是「差别」补足三角盒所需的量 —— 用右侧本来就富余的空间，
    // 换按钮的文字显示完整（2026-11-05 搭档："往右边挤一下"）。
    // 留白不能再小：文字贴到 caret 上会看着像连在一起的符号。
    (content + font * 0.3).max(min_w) + font * 0.25
}

/// 估算一段文字占多宽。
///
/// **为什么要估**：gpui 没有"只量不排"的公开口子，而按钮宽度又必须够——
/// 写死像素在换字号/换语言时会把「展开」裁成「展」（04-§3.5 踩过）。
/// 估法按字符类别给系数：CJK 一个字约一个字号宽，西文约半个。估宽了只是多几像素留白，
/// 估窄了才会裁字，所以系数取上限。
///
/// `pub(crate)`：查找条的按钮宽度也用这一份算式（两处各写一套，换字号后必然走样）。
pub(crate) fn text_width(text: &str, font: f32) -> f32 {
    text.chars()
        .map(|c| {
            if (c as u32) >= 0x2e80 {
                font
            } else if c == ' ' {
                font * 0.3
            } else {
                font * 0.6
            }
        })
        .sum()
}

/// dump：工具栏的按钮清单。
///
/// **判据只能这么读**：工具栏是自绘的，外部脚本读不到按钮上的字，
/// 更点不到"第 9 个按钮"。所以由程序自己把"有几个、什么顺序、绑了哪条命令、
/// 哪条还没接"报出来，脚本对这份清单做断言（与标签右键菜单同一套做法）。
pub(crate) fn dump(
    i18n: &crate::i18n::I18n,
    font: f32,
    ctx: pc_core::command::CommandContext,
) -> serde_json::Value {
    let mut last_group: Option<u8> = None;
    let mut separators = 0;
    let items: Vec<serde_json::Value> = ITEMS
        .iter()
        .map(|item| {
            if last_group.is_some_and(|g| g != item.group) {
                separators += 1;
            }
            last_group = Some(item.group);
            serde_json::json!({
                "cmd": item.cmd.key(),
                "label": item.label,
                // 图标是几何，报个名字让判据能钉住"哪个按钮画的什么"
                "icon": format!("{:?}", item.icon),
                "group": item.group,
                "drop_down": item.drop_down,
                "state": item.cmd.state().key(),
                // 「此刻能不能按」——方向复制会随选中行所在侧变，判据要能断言。
                "usable": item.cmd.available_in(ctx),
                // 图标在文字前还是后（方向复制是后置的）
                "icon_tail": item.icon_tail,
                // 悬停提示用的是**命令全名**（不是按钮上的短词）：
                // 换语言后按钮文字被裁时，用户靠它认功能。
                "tip": item.cmd.name_key(),
                // 按钮实际排出来的宽度（与渲染同一个算式）：
                // 判据要能断言"文字 + 三角盒都装得下"，而不是靠截图数像素。
                "width": item_width(item, i18n.t(item.label), font),
            })
        })
        .collect();
    serde_json::json!({
        "count": ITEMS.len(),
        "separators": separators,
        // 分组间隔是线条还是灰块，判据要能断言（2.0 = 线条）
        "separator_px": 2.0,
        "items": items,
    })
}

impl Shell {
    /// 当前这一页的工具栏。主页没有工具栏（04-§6.1），由调用方决定要不要画。
    pub(crate) fn toolbar(
        &self,
        theme: Theme,
        metrics: Metrics,
        filter: ViewFilter,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();
        let pad = metrics.cell_padding_x.value();
        let icon_size = small;
        let btn_h = small * 2.2;
        // 宽度按"图标 + 文字 + 留白"算，再夹一个下限。
        //
        // 定稿的 44px 是旧栈 8pt 下的值（15×44 + 5×10 = 710）。这里字号是 13，
        // 按同样口径换算：2 字按钮 ≈ 49px，15 个加起来 ≈ 700，加上分隔符与页边距
        // **能塞进 1000 宽窗口**——这条不能靠"看起来差不多"，因为按钮挤出去的表现
        // 是"选项按钮不见了"，用户不会想到是工具栏排不下（04-§6.2 的 D-35）。
        // 按钮宽度的算式与下限都在 `item_width` 里（dump 也读那一份）。
        // 分组之间用**2px 线条**，不是带字的灰块（2026-11-05 搭档定）：
        // 一块灰块要吃掉 10px 宽，五组就是 50px —— 那正是「选项」被挤出窗口、
        // 文字被裁掉的那点空间。线条只要 2px，省下的给按钮宽度。
        let sep_w = 2.0_f32;

        let mut row = div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .flex_none()
            // 悬停提示是**绝对定位**在工具栏行里的子元素，所以要一个定位基准。
            .relative()
            // 按钮间距 2px：`gap` 那一档（8px）在 15 个按钮上就是 112px，
            // 排不下的时候它是最先该让出来的一处。
            .gap(px(2.0))
            // 左右边距从 `pad*2.5`（约 20px）收到 `pad*0.5`（约 4px）：
            // 两侧各让出 16px，正好补上「会话树」「差别」差的那一点
            // （2026-11-05 搭档实测：就差几像素显示不全）。
            .px(px(pad * 0.5))
            .py(px(gap / 2.0))
            .border_b_1()
            .border_color(rgb(theme.color(Role::Divider)));
        let mut last_group: Option<u8> = None;
        for (idx, item) in ITEMS.iter().enumerate() {
            // 换组 = 一条竖线。**由数据决定**，不写"第几个按钮之后"。
            if last_group.is_some_and(|g| g != item.group) {
                row = row.child(
                    div()
                        .flex_none()
                        .w(px(sep_w))
                        .h(px(btn_h * 0.6))
                        // 线两边各留 2px：贴死按钮会看着像按钮的左边框。
                        .mx(px(2.0))
                        // 用 `Border` 而不是 `Divider`：后者是给表内分隔用的浅灰，
                        // 2px 宽也几乎看不见；分组线要比它实一点才读得出"这是另一组"。
                        .bg(rgb(theme.color(Role::Border))),
                );
            }
            last_group = Some(item.group);

            let label = self.i18n.t(item.label).to_string();
            // 选中态读**唯一映射**（`as_filter`），不在这里再列一遍 11 条。
            let active = item.cmd.as_filter() == Some(filter);
            // 宽度：图标 + 间隙 + 文字 +（下拉三角**那一整块**）+ 一点留白，再夹下限。
            // 不写 `px_2` 内边距：15 个按钮各吃 16px 横向内边距，整排就多出 240px，
            // 在 1000 宽窗口里足以把「选项」挤出屏幕（实测在 916 宽时已挤出去）。
            // 宽度走 `item_width` 那**唯一一份**算式（dump 也读它）：
            // 下拉按钮的三角块三样宽度都得进算式，少算一样就差 2~3px，
            // 最后半个字被 `overflow_hidden` 裁掉（2026-11-05 搭档实测）。
            let inter = small * 0.25;
            let btn_w = item_width(item, &label, small);

            // 「此刻能不能按」：方向复制会随选中行所在侧变（`CommandContext`）。
            //
            // 注意与「功能做没做」分开：**占位命令不置灰**——置灰会被当成"坏了"
            // （`CommandState` 的说明），那些按钮点下去会说清"还没做"。
            // 现场不满足的才置灰，并且**不挂点击**：点了没反应比灰着更让人困惑。
            let usable = self.command_usable(item.cmd);
            // 前景色：选中态走反白，其次按可用性与主文字色。
            let fg = if active {
                Role::TextOnAccent
            } else if usable {
                Role::TextPrimary
            } else {
                Role::TextDisabled
            };

            let cmd = item.cmd;
            let click = cx.listener(
                move |this: &mut Shell,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    // 点工具栏先收菜单：两者都在顶部，菜单留着会盖住刚发生的变化。
                    this.close_menu();
                    // **点完就收悬停提示**：这一下可能把页面换掉（「主页」回主页），
                    // 按钮随之消失，`on_hover(false)` 再也不会来——提示就"挂"在那儿，
                    // 下次进比较页鼠标还没碰它就自己弹出来（2026-11-07 搭档实报）。
                    if let Some(ch) = this.chrome_mut() {
                        ch.tip_hover = None;
                    }
                    this.dispatch(cmd, cx);
                    cx.notify();
                },
            );

            // 正文（图标 + 文字）**单独挂点击**，不挂整颗按钮：挂整颗的话，
            // 点三角会连带执行正文动作，「差别」的下拉永远打不开。
            let icon_el = paint::tool_icon(item.icon, theme.color(fg), icon_size);
            let text_el = div()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(label);
            let body = div()
                .flex()
                .flex_1()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(inter))
                .min_w(px(0.0));
            // 方向复制：文字在前、箭头在后（「复制 →」）。其余按钮仍是图标在前 ——
            // 那是"这是什么功能"，本来就该先看到。
            let body = if item.icon_tail {
                body.child(text_el).child(icon_el)
            } else {
                body.child(icon_el).child(text_el)
            };
            // 不可用就不挂监听：点了不能有任何反应（连悬停提示都不该变）。
            let body = if usable {
                body.on_mouse_down(MouseButton::Left, click)
            } else {
                body
            };

            // 正文与三角之间的间隙：下拉按钮收到 0.05 个字宽（≈0.65px），
            // 配合三角框左侧 0.1 的内边距（≈1.3px），两段合计 **2px**
            // （2026-11-05 搭档两轮：7.8 → 3.9 → 2）。
            let head_gap = if item.drop_down {
                small * 0.05
            } else {
                inter
            };
            let mut btn = div()
                .flex_none()
                .h(px(btn_h))
                .w(px(btn_w))
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(head_gap))
                .rounded(px(3.0))
                // **不设 `overflow_hidden`**：悬停提示是按钮的子元素、要往上溢出到
                // 按钮上方。文字那一侧本来就`text_el` 自己裁（`.overflow_hidden()`），
                // 按钮这一层的裁剪只多余，留着反而把提示切掉。
                .text_size(px(small))
                .text_color(rgb(theme.color(fg)))
                .child(body);

            if item.drop_down {
                let caret = paint::caret_down(
                    theme.color(Role::TextSecondary),
                    icon_size * 0.5,
                );
                // 三角只有 6px 宽，不给内边距实际上点不中——所以给它一个可点的小方块。
                // 左右内边距不对称：左边几乎贴死文字（0.1），右边留够（0.35）。
                // 三角本身只有 6.5px 宽，右边不给内边距就点不中了。
                let mut caret_box = div()
                    .flex_none()
                    .h_full()
                    .flex()
                    .items_center()
                    .pl(px(small * 0.1))
                    .pr(px(small * 0.35));
                // 两个下拉共用同一套坐标算法：垂直**贴工具栏**（菜单顶固定在按钮行底
                // + 4px，不跟鼠标高低走）；水平对齐**按钮左边**而不是三角——贴着三角
                // 会被误认成右边那颗按钮的下拉（2026-11-05 搭档当场看错）。
                // 点击点在三角里 ⇒ 按钮右缘 ≈ 点击点 + small*0.6。
                if item.cmd == CommandId::FilterDifferences {
                    // 「差别▾」：三角开过滤器下拉（04-§6.2）。
                    caret_box = caret_box.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(
                            move |this: &mut Shell,
                                  ev: &MouseDownEvent,
                                  _w: &mut Window,
                                  cx: &mut Context<Shell>| {
                                let (x, y) = (f32::from(ev.position.x), f32::from(ev.position.y));
                                let left = x - btn_w + small * 0.6;
                                this.open_filter_flyout(left, y + btn_h * 0.5 + 4.0, cx);
                            },
                        ),
                    );
                }
                // 「会话树▾」已下线（2026-11-06 搭档定）：回主页有「主页」这一颗，
                // 会话清单在菜单「打开会话…」与主页的会话树里，工具栏不必再来一份。
                btn = btn.child(caret_box.child(caret));
            }
            if active {
                btn = btn.bg(rgb(theme.color(Role::Accent)));
            }
            // 悬停提示改成**自绘**（2026-11-05 搭档定位置）：gpui 的内建 tooltip
            // 固定画在鼠标右下 1px，改不了基准；而这里要的是"tip 左边界 = 按钮左边界 + 3、
            // 下沿贴按钮顶并压进去 3px"，只能按按钮矩形自己摆。
            // 记下标就行，文案与位置在循环之后的浮层里统一取（同一次渲染，不会错位）。
            // 提示是**按钮自己的子元素**：位置就相对按钮，不用去算"按钮在工具栏里
            // 第几个、左边多少"。早先按工具栏行累加 x 再绝对定位，实测偏右 7.65px
            // （`deferred` 脱离原来的 padding 基准），等于每换一次字号就要重新标定。
            let ent = cx.entity();
            let hover_idx = idx;
            let mut tip_child: Option<AnyElement> = None;
            if self.chrome().and_then(|c| c.tip_hover) == Some(idx) {
                let binding = self
                    .commands
                    .rows()
                    .iter()
                    .find(|r| r.id == item.cmd)
                    .map(|r| r.binding.clone())
                    .unwrap_or_default();
                let name = self.i18n.t(item.cmd.name_key()).to_string();
                let text = if binding.is_empty() {
                    name
                } else {
                    format!("{name}    {binding}")
                };
                // 水平：左边界 = 按钮左 + 3（`left(3)`，按钮无内边距，基准就是按钮左）；
                // 垂直：下沿用 `bottom` 摆，不用知道提示自身多高 ——
                // 底边距按钮底 = btn_h − 5，即底边落在按钮顶往下 **5px** 处
                // （先定 3px，搭档 2026-11-05 要求再降 2px）。
                //
                // **为什么要摆在按钮上方**（搭档 2026-11-05 说清的理由，别再"优化"到下方）：
                // 摆在下方本身没问题，问题是**鼠标指针会挡住提示的开头** —— 系统箭头从
                // 热点向下约 19px、向右约 11px，贴在按钮下方的卡片左上角正好在它的斜边
                // 覆盖范围内，而提示开头就是命令全名，被遮掉的正是第一个字。
                // 挪到按钮上方以后，遮住的是菜单栏（本来就无关紧要），因此不需要给提示
                // 额外留"避让指针"的空白。
                let card = div()
                    .absolute()
                    .left(px(3.0))
                    .bottom(px(btn_h - 5.0))
                    .whitespace_nowrap()
                    .flex_none()
                    .px(px(small * 0.7))
                    .py(px(small * 0.4))
                    .bg(rgb(theme.color(Role::SurfaceRaised)))
                    .border_1()
                    .border_color(rgb(theme.color(Role::Border)))
                    .rounded(px(3.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(text);
                tip_child = Some(deferred(card).with_priority(22).into_any_element());
            }
            // `on_hover` 在 `Stateful<Div>` 上（gpui 的交互回调都要求元素先有 id），
            // 所以这里换一个绑定：`.id()` 之后类型变了，不能继续塞回 `btn`。
            let stateful = btn
                .id(gpui::ElementId::Name(
                    format!("toolbar-{}", item.cmd.key()).into(),
                ))
                .on_hover(move |hovered, _w, app| {
                    let h = *hovered;
                    ent.update(app, |this, cx| {
                        if let Some(ch) = this.chrome_mut() {
                            if h {
                                ch.tip_hover = Some(hover_idx);
                            } else if ch.tip_hover == Some(hover_idx) {
                                ch.tip_hover = None;
                            }
                        }
                        cx.notify();
                    });
                });
            // 提示挂在按钮里面（要在 `.id()` 之前塞，Stateful 也能接 child，
            // 但放在这里更清楚：它是按钮的一部分）。
            let stateful = match tip_child {
                Some(el) => stateful.child(el),
                None => stateful,
            };
            row = row.child(stateful);
        }

        row.into_any_element()
    }
}

impl Shell {
    /// 打开「差别▾」下拉。位置用窗口坐标，与右键菜单同一套定位法。
    pub(crate) fn open_filter_flyout(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        if let Some(ch) = self.chrome_mut() {
            ch.filter_flyout = Some((x, y));
        }
        // 一级菜单开着时不开下拉：两层浮层叠在一起，点哪层都别扭。
        self.close_menu();
        cx.notify();
    }

    pub(crate) fn close_filter_flyout(&mut self) {
        if let Some(ch) = self.chrome_mut() {
            ch.filter_flyout = None;
        }
    }

    /// dump：11 个过滤器的清单（判据读它断言顺序、分组、图标掩码、文案键）。
    ///
    /// 自绘下拉的外部脚本点不到"第 3 项"，只能由程序把表报出来。
    pub(crate) fn dump_filters(&self) -> serde_json::Value {
        let current = self
            .active_doc()
            .map(|d| d.filter)
            .unwrap_or(ViewFilter::All);
        let items: Vec<serde_json::Value> = ViewFilter::ALL
            .iter()
            .map(|v| {
                serde_json::json!({
                    "key": v.key(),
                    "label": v.label_key(),
                    "group": v.group(),
                    "glyph": v.glyph(),
                    "current": *v == current,
                    // 「全部 / 相同」不在下拉里（工具栏各有专属按钮）
                    "in_dropdown": !matches!(v, ViewFilter::All | ViewFilter::Same),
                })
            })
            .collect();
        serde_json::json!({
            "current": current.key(),
            "count": ViewFilter::ALL.len(),
            "dropdown_count": items.iter().filter(|i| i["in_dropdown"] == true).count(),
            "open": self.chrome().is_some_and(|c| c.filter_flyout.is_some()),
            "items": items,
        })
    }

    /// 画「差别▾」下拉。`None` = 没开。
    pub(crate) fn filter_flyout_overlay(
        &self,
        theme: Theme,
        metrics: Metrics,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (fx, fy) = self.chrome()?.filter_flyout?;
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();
        let card_w = small * 17.0;
        let current = self.active_doc().map(|d| d.filter).unwrap_or(ViewFilter::All);
        let glyph_colors = [
            theme.color(Role::DiffSame),
            theme.color(Role::DiffNewer),
            theme.color(Role::DiffOlder),
            theme.color(Role::DiffUnique),
        ];
        let dim = theme.color(Role::Divider);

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

        let mut last_group: Option<u8> = None;
        for vf in ViewFilter::ALL {
            // 下拉 9 项 = 11 项去掉「全部」「相同」（这两项工具栏已有专属按钮）。
            if matches!(vf, ViewFilter::All | ViewFilter::Same) {
                continue;
            }
            if last_group.is_some_and(|g| g != vf.group()) {
                card = card.child(
                    div()
                        .my(px(2.0))
                        .h(px(1.0))
                        .w_full()
                        .bg(rgb(theme.color(Role::Border))),
                );
            }
            last_group = Some(vf.group());

            let checked = vf == current;
            let label = self.i18n.t(vf.label_key()).to_string();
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
                    .child(paint::filter_glyph(vf, glyph_colors, dim, small))
                    .child(div().flex_1().child(label))
                    // 勾选态用文字勾：自绘一个勾更像"图标"，但这一栏的语义是
                    // "当前生效的是哪一档"，短横 + 高亮底已经足够，不再加一层图形。
                    .children(checked.then(|| {
                        div()
                            .text_color(rgb(theme.color(Role::Accent)))
                            .child("\u{2713}")
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(
                            move |this: &mut Shell,
                                       _ev: &MouseDownEvent,
                                       _w: &mut Window,
                                       cx: &mut Context<Shell>| {
                                this.close_filter_flyout();
                                this.set_filter(vf, cx);
                                cx.notify();
                            },
                        ),
                    ),
            );
        }

        // 定位：与右键菜单同一套（占位撑高 + 放不下时 flex 往上顶），
        // 但下拉挂在**整页顶部**，所以基准是窗口顶而不是鼠标点。
        let view = window.viewport_size();
        let win_w = f32::from(view.width);
        let left = fx.min((win_w - card_w - gap).max(0.0));
        let down = fy.max(0.0);

        let dismiss_left = cx.listener(
            |this: &mut Shell,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<Shell>| {
                this.close_filter_flyout();
                cx.notify();
            },
        );
        let dismiss_right = cx.listener(
            |this: &mut Shell,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<Shell>| {
                this.close_filter_flyout();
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

}

