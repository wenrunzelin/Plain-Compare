//! 会话树 —— **自绘的树，不是控件的包装**。
//!
//! ## 为什么没有"选树控件"这一步
//!
//! 旧栈那棵是 Win32 `SysTreeView32`（VCL `TTreeView`）：展开框、虚线连接、
//! 滚动条、键盘导航、右键菜单，全是控件自带的。新栈这一层没有控件库——
//! gpui 是**整窗自绘**，一棵树就是一堆自己画的 div。所以这里的活儿是
//! "把树的行为实现出来"，不是"从控件库里挑一个"。
//!
//! 已经实现的：层级缩进、展开/折叠三角、选中态、单击选中、双击执行
//! （分组双击折叠，入口双击新建）。
//! 还没做的（等 S16 有真实条目再一起做，现在没有可导航的对象）：
//! 上下键移动、Left/Right 折叠展开、右键菜单（打开/编辑/删除/重命名）。
//!
//! ## 结构照旧栈 `MainForm.RebuildSessionTree`
//!
//! ```text
//! 新建            ← 固定两个入口
//!   新建文件夹比较…
//!   新建文本比较…
//! 用户保存        ← 空也留一个光杆根（旧栈如此）
//! 自动保存        ← 一条自动会话都没有时**连根都不出现**（04-界面 §3.2）
//!   今天 / 昨天 / N 天前 / 超过 6 天前
//! ```
//!
//! ## 不造假数据
//!
//! 会话存储在 S16 才落，两条列表现在都是空的。**空就空着**：造几条假会话
//! 看着热闹，接线时反而要先摘掉。渲染代码、缩进、展开态、选中态现在就是最终形态，
//! S16 只是往 `rows()` 里填条目。

use std::collections::HashSet;

use gpui::*;

use pc_core::command::CommandId;
use pc_core::lang::keys;
use pc_core::{FontRole, Role};

use crate::{Metrics, Shell, Theme};

/// 树里的一行。
///
/// 渲染用的是**扁平的可见行列表**，不是递归：展开态决定"哪些行在列表里"。
/// 这样命中测试和将来的键盘导航（上/下 = 数组前后一格）都只有一个索引，
/// 不用在递归里维护"父节点在哪"。
pub(crate) struct TreeRow {
    /// 稳定 id。展开态与选中态按它记——按行号记会在重建树时错位。
    pub id: &'static str,
    pub label: String,
    pub depth: u16,
    pub has_children: bool,
    pub expanded: bool,
    /// `None` = 纯分组行（点了只选中）。
    pub command: Option<CommandId>,
    /// 这一行是会话历史里的条目时，记它是哪一份列表的第几条。
    ///
    /// `(true, i)` = 用户保存第 i 条，`(false, i)` = 自动保存第 i 条。
    /// 用"列表 + 下标"而不是复制一份记录：**树是视图，数据在 store 里**，
    /// 复制一份就会出现"点了树上的条目、store 已经删掉它"的错位。
    pub entry: Option<(bool, usize)>,
}

/// 根节点 id。分组 id 同时是展开态的键。
pub(crate) const NODE_NEW: &str = "new";
pub(crate) const NODE_SAVED: &str = "saved";
pub(crate) const NODE_AUTO: &str = "auto";
pub(crate) const NODE_NEW_FOLDER: &str = "new.folder";
pub(crate) const NODE_NEW_TEXT: &str = "new.text";

/// 时间分组的行 id（同时是展开态的键）。**静态**而不是拼出来的：
/// 展开集合是 `HashSet<&'static str>`，拼出来的 String 存不进去。
const GROUP_IDS: [&str; 8] = [
    "auto.g0", "auto.g1", "auto.g2", "auto.g3", "auto.g4", "auto.g5", "auto.g6", "auto.g7",
];

/// 当前可见的行（按顺序）。
///
/// `pub(crate)` 是为了 dump：结构要能断言，别只靠截图。
pub(crate) fn rows(shell: &Shell) -> Vec<TreeRow> {
    build(
        &|k| shell.i18n.t(k).to_string(),
        &|n| group_label(shell, n),
        shell.store.saved(),
        shell.store.auto(),
        pc_platform::clock::unix_now(),
        pc_platform::clock::utc_offset_secs(),
        &shell.tree_collapsed,
    )
}

/// 树的快照：行数 + 滚动几何。
///
/// 为什么要进 dump：截图上看不出"被裁掉"和"能滚但还没滚"的区别——
/// 前者是 bug，后者是正常的初始状态。只有 `max_offset` 能分辨。
pub(crate) fn dump(shell: &Shell) -> serde_json::Value {
    let handle = &shell.tree_scroll;
    serde_json::json!({
        "rows": rows(shell).len(),
        "viewport_h": f32::from(handle.bounds().size.height),
        "max_offset_y": f32::from(handle.max_offset().height),
        "offset_y": f32::from(handle.offset().y),
    })
}

/// 时间分组的显示名。
///
/// 「N 天前」里的 N 是变量，按文案规矩（句子里不放变量）拆成"数字 + 单位"两段渲染；
/// 其余三组是整句，直接查表。
fn group_label(shell: &Shell, group: u8) -> String {
    let t = &shell.i18n;
    match group {
        0 => t.t(keys::TREE_TODAY).to_string(),
        1 => t.t(keys::TREE_YESTERDAY).to_string(),
        7 => t.t(keys::TREE_OLDER).to_string(),
        n => format!("{} {}", n, t.t(keys::TREE_DAYS_AGO)),
    }
}

/// 真正的构建逻辑。**与 `Shell` 解耦**，好让结构本身能被单测锁住
/// （拿一个真 `Shell` 来测要拖进配置、日志、会话表一堆东西，
/// 而这里要断言的只是"有几行、谁是谁的孩子"）。
fn build(
    t: &dyn Fn(&'static str) -> String,
    group: &dyn Fn(u8) -> String,
    saved: &[pc_core::SessionRecord],
    auto: &[pc_core::SessionRecord],
    now: i64,
    tz: i32,
    collapsed: &HashSet<&'static str>,
) -> Vec<TreeRow> {
    let mut out = Vec::new();
    // 默认全展开：`tree_collapsed` 记的是"被收起来的"，空集合 = 都开着。
    // 反过来记 `expanded` 的话，默认值会变成"全收起"，与旧栈相反。
    let open = |id: &str| !collapsed.contains(id);

    // 根一：新建——固定两个入口，非会话节点。
    out.push(TreeRow {
        id: NODE_NEW,
        label: t(keys::TREE_NEW),
        depth: 0,
        has_children: true,
        expanded: open(NODE_NEW),
        command: None,
        entry: None,
    });
    if open(NODE_NEW) {
        out.push(TreeRow {
            id: NODE_NEW_FOLDER,
            label: t(keys::CMD_NEW_FOLDER_COMPARE),
            depth: 1,
            has_children: false,
            expanded: false,
            command: Some(CommandId::NewFolderCompare),
            entry: None,
        });
        out.push(TreeRow {
            id: NODE_NEW_TEXT,
            label: t(keys::CMD_NEW_TEXT_COMPARE),
            depth: 1,
            has_children: false,
            expanded: false,
            command: Some(CommandId::NewTextCompare),
            entry: None,
        });
    }

    // 根二：用户保存——旧栈空的时候也留着这个根（一个光杆分组），
    // 因为"保存过的东西放这儿"这件事本身要让人看见。
    out.push(TreeRow {
        id: NODE_SAVED,
        label: t(keys::TREE_SAVED),
        depth: 0,
        has_children: !saved.is_empty(),
        expanded: open(NODE_SAVED),
        command: None,
        entry: None,
    });
    if open(NODE_SAVED) {
        for (i, rec) in saved.iter().enumerate() {
            out.push(entry_row(rec, true, i, 1));
        }
    }

    // 根三：自动保存——按时间分组，**空组不显示**；一条都没有时连根都不加
    // （旧栈 `rootAuto.Delete`）：画一个空壳根会让人以为"加载失败"。
    if !auto.is_empty() {
        out.push(TreeRow {
            id: NODE_AUTO,
            label: t(keys::TREE_AUTO),
            depth: 0,
            has_children: true,
            expanded: open(NODE_AUTO),
            command: None,
            entry: None,
        });
        if open(NODE_AUTO) {
            // 分组顺序固定 0..=7，组内保持 store 里的顺序（它是"最近使用"的次序）。
            for g in 0u8..=7 {
                let members: Vec<(usize, &pc_core::SessionRecord)> = auto
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| {
                        pc_core::session_store::time_group(r.last_used(), now, tz) == g
                    })
                    .collect();
                if members.is_empty() {
                    continue;
                }
                let gid = GROUP_IDS[g as usize];
                out.push(TreeRow {
                    id: gid,
                    label: group(g),
                    depth: 1,
                    has_children: true,
                    expanded: open(gid),
                    command: None,
                    entry: None,
                });
                if open(gid) {
                    for (i, rec) in members {
                        out.push(entry_row(rec, false, i, 2));
                    }
                }
            }
        }
    }

    out
}

/// 一条会话记录 → 一行。
fn entry_row(rec: &pc_core::SessionRecord, saved: bool, index: usize, depth: u16) -> TreeRow {
    TreeRow {
        // 条目的 id 是空的：它不参与展开/选中，身份用 `entry` 表达。
        id: "",
        label: rec.name.clone(),
        depth,
        has_children: false,
        expanded: false,
        command: None,
        entry: Some((saved, index)),
    }
}

/// 会话树面板。折叠时返回 `None`。
/// 树与分隔线之间那条"可以抓"的宽度（逻辑像素）。
///
/// 1px 的分隔线本身太细，抓不住；给 8px 是"看着还是条线、点得中"的折中。
/// 它对布局的影响是**真实占位**：树的占位宽度 = `tree_width + TREE_SPLITTER_W + 1`。
pub(crate) const TREE_SPLITTER_W: f32 = 8.0;

pub(crate) fn panel(
    shell: &Shell,
    theme: Theme,
    metrics: Metrics,
    cx: &mut Context<Shell>,
) -> Option<AnyElement> {
    let small = theme.font_size(FontRole::Small);

    let mut list = div()
        // `id` 不是可选装饰：`overflow_y_scroll` / `track_scroll` 都是
        // `StatefulInteractiveElement` 上的方法，没有 id 就只是一个普通 div。
        .id("session-tree")
        .w_full()
        .flex()
        .flex_col()
        // 滚动挂在**放行的这一层**：`track_scroll` 记的是"直接子元素的位置"，
        // 键盘导航要 `scroll_to_item(行下标)` 就得让每个行都是它的直接子元素。
        .flex_1()
        .overflow_y_scroll()
        .track_scroll(&shell.tree_scroll);
    for (index, row) in rows(shell).into_iter().enumerate() {
        list = list.child(row_view(shell, row, index, theme, metrics, small, cx));
    }

    // 滚动条：自绘（gpui 不画），与编辑窗共用 `crate::scroll` 那一份实现。
    // 内容高是确定的（行数 × 定高），直接算，不去反推 `bounds()`。
    let content_h = rows(shell).len() as f32 * metrics.row_height.value();
    crate::scroll::repaint_once(&shell.tree_geom_settled, cx);
    let bar = crate::scroll::v_scroll_bar(
        &shell.tree_scroll,
        content_h,
        theme,
        small,
        &shell.tree_bar_drag,
        cx.entity().entity_id(),
    );

    // ⚠ 这里**不写 `h_full()`**：父级是 flex row，子元素默认 stretch 就会等高；
    // 写死 100% 会按"父的指定高度"算，叠在 `flex_1` 上会把下面的状态栏挤出可视区。
    let col = div()
        // 拖过就是用户的宽度（`Shell::tree_width`），不是 `metrics` 里的默认值。
        .w(px(shell.tree_width))
        .flex()
        .flex_col()
        .bg(rgb(theme.color(Role::SurfaceAlt)))
        .child(
            // 标题居中：旧栈 `HomeSessionTreeTitle` 就是 taCenter。
            div()
                .w_full()
                .h(px(metrics.row_height.value()))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextSecondary)))
                .child(shell.i18n.t(keys::TREE_TITLE).to_string()),
        )
        .child(
            // 行区：可滚的列表 + 右侧滚动条。`min_h(px(0.0))` 让它能比内容矮，
            // 否则 flex 子项按 min-content 撑开，溢出就被父级裁掉而不是滚动。
            div()
                .w_full()
                .flex_1()
                .min_h(px(0.0))
                .flex()
                .flex_row()
                .child(list)
                .children(bar),
        )
        // 键盘导航：树自己收键。焦点靠 `track_focus` 拿到——没有它，
        // `on_key_down` 永远等不到事件（见 `docs/CONVENTIONS.md` · 快捷键那条）。
        .track_focus(&shell.focus_handle)
        .on_key_down(cx.listener(
            |this: &mut Shell, ev: &KeyDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                tree_key(this, ev, cx);
            },
        ))
        .children(tree_menu(shell, theme, metrics, cx));

    // 右边一条竖线：面板与内容的分界。用 Divider 而不是 Border，
    // 和状态栏上面那条同一个理由——内部结构线比控件边框轻。
    //
    // ⚠ `max_h_full()` 是**滚动成立的前提**：stretch 不是"最多这么高"，
    // 而是"高度取行高"，而行高按**内容**算——30 条会话就把这一列撑到 1394px，
    // 溢出被 `main_row` 裁掉，滚动容器自己反而没高度可滚
    // （实测 `max_offset = 0`、滚轮完全没反应）。封一个 100% 的上限才被约束住。
    // 拖树宽：**按下只记起点**，位移由根元素上的 `on_mouse_move` 处理
    // （见 `Shell::render`）。
    //
    // 为什么不在这里收 move：元素级 move 只在鼠标停在把手上时才来，拖快一点
    // 甩出去就断线；而窗口级的 `on_mouse_event` 只能在 `Element::paint` 里登记，
    // 把把手包成自定义元素又会打乱它的布局（实测：包装后把手被挪到旁边 8px，
    // 点分隔线没有任何反应）。根元素本来就铺满整窗、也已经有 `on_mouse_up`，
    // move 事件在那里最稳。
    let start_drag = cx.listener(
        |this: &mut Shell,
         ev: &MouseDownEvent,
         _w: &mut Window,
         cx: &mut Context<Shell>| {
            this.tree_drag = Some((f32::from(ev.position.x), this.tree_width));
            // 不拦的话事件冒到树的行上，拖着拖着会把某一行选中。
            cx.stop_propagation();
            cx.notify();
        },
    );
    let handle = div()
        .id("tree-splitter")
        .flex_none()
        .w(px(TREE_SPLITTER_W))
        .h_full()
        .on_mouse_down(MouseButton::Left, start_drag);

    Some(
        div()
            // **绝对定位上下贴边**：这一条的真正作用不是"浮在上面"，是**拿到确定的高度**。
            // 高度链靠 flex 的 stretch 拿不到（stretch 的"行高"按内容算：
            // 34 条会话就把这一列撑到 1394px，滚不动、被外层裁掉）。
            // 贴住父容器上下边 → 高度 = 父容器高度，里面的列表才滚得起来。
            .absolute()
            .left(px(0.0))
            .top(px(0.0))
            .bottom(px(0.0))
            .flex()
            .flex_row()
            .child(col)
            // 把手夹在树与分隔线之间：这块 8px 就是"可以抓"的区域。
            .child(handle)
            .child(div().w(px(1.0)).bg(rgb(theme.color(Role::Divider))))
            .into_any_element(),
    )
}

/// 一行：缩进 + 展开三角 + 标签。
fn row_view(
    shell: &Shell,
    row: TreeRow,
    index: usize,
    theme: Theme,
    metrics: Metrics,
    small: f32,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let selected = shell.tree_cursor == Some(index);
    let indent = metrics.indent.value();
    let row_height = metrics.row_height.value();
    let pad_x = metrics.cell_padding_x.value();

    // 分组的字色是正文色（它是"标题"），条目次一档；选中一律用正文色
    // ——选中态只改底色不改字色，换色会让整行"跳"。
    let color = if selected || row.command.is_none() {
        Role::TextPrimary
    } else {
        Role::TextSecondary
    };

    // 展开标记照旧栈画成**带边框的小方块**（VCL `ShowButtons := True` 的观感）：
    // 先用过 `▾/▸`，默认字体把它们替换成很小的字形，放大 4 倍只剩一个点。
    // `+ / -` 是 ASCII，任何字体都不会走替换。
    // 没有子节点的行留同宽空白，这样同一层的标签左边缘对齐——
    // 树"看起来是树"主要靠这个。
    let mut opener = div()
        .w(px(indent))
        .h_full()
        .flex()
        .items_center()
        .justify_center();
    if row.has_children {
        let square = (small * 0.8).round();
        let sign = if row.expanded { "-" } else { "+" };
        opener = opener.child(
            div()
                .w(px(square))
                .h(px(square))
                .flex()
                .items_center()
                .justify_center()
                .border_1()
                .border_color(rgb(theme.color(Role::TextDisabled)))
                .text_size(px(square))
                .text_color(rgb(theme.color(Role::TextSecondary)))
                .child(sign),
        );
    }
    if row.has_children {
        let id = row.id;
        // 方块点了只折叠，不再往上冒泡去"选中"——旧栈里 +/- 与选中也是两件事。
        opener = opener.on_mouse_down(
            MouseButton::Left,
            cx.listener(
                move |this: &mut Shell,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    toggle(this, id);
                    cx.stop_propagation();
                    cx.notify();
                },
            ),
        );
    }

    let mut item = div()
        .w_full()
        .h(px(row_height))
        // **不许被压缩**：行的定高是"树的样子"，而 flex 子项默认 shrink=1——
        // 行数一多，它们会挤进可视区（每行矮一点），于是永远"没有溢出"，
        // 滚动条也就永远不会出现（实测 `max_offset = 0`，滚轮毫无反应）。
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        // 缩进按层算；`pad_x` 打头让 depth=0 也不贴边。
        .pl(px(indent * row.depth as f32 + pad_x))
        .pr(px(pad_x))
        .text_size(px(small))
        .text_color(rgb(theme.color(color)))
        .overflow_hidden()
        .child(opener)
        .child(div().flex_1().overflow_hidden().child(row.label));
    if selected {
        item = item.bg(rgb(theme.color(Role::Selection)));
    }

    let id = row.id;
    let command = row.command;
    let entry = row.entry;
    item.on_mouse_down(
        MouseButton::Left,
        cx.listener(
            move |this: &mut Shell, ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                // 点了就设光标：鼠标与键盘共用同一个光标，切换输入方式不会"两个选中"。
                select(this, index);
                if ev.click_count >= 2 {
                    // 双击历史条目 = 打开那条会话（树里点开 = 激活，S20 判据）。
                    if let Some((saved, index)) = entry {
                        this.open_history_entry(saved, index, cx);
                        return;
                    }
                    // 双击：分组折叠/展开；入口执行命令。旧栈 `SessionTreeDblClick`
                    // 就是这么分的——双击新建项 = 新建，双击别的 = 打开。
                    if command.is_some() {
                        if let Some(cmd) = command {
                            this.run_command(cmd, cx);
                        }
                    } else {
                        toggle(this, id);
                    }
                }
                cx.notify();
            },
        ),
    )
    .on_mouse_down(
        MouseButton::Right,
        cx.listener(
            move |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                this.tree_cursor = Some(index);
                this.tree_menu = Some(index);
                cx.notify();
            },
        ),
    )
    .into_any_element()
}

/// 树的右键菜单：只对**历史条目**给动作。
///
/// 分组行/根行不给菜单：它们能做的事（展开、折叠）双击和左右键都能做，
/// 多一个菜单只是多一条要维护的路径。
fn tree_menu(
    shell: &Shell,
    theme: Theme,
    metrics: Metrics,
    cx: &mut Context<Shell>,
) -> Option<AnyElement> {
    let index = shell.tree_menu?;
    let rows = rows(shell);
    let row = rows.get(index)?;
    let (saved, entry_index) = row.entry?;
    let small = theme.font_size(FontRole::Small);
    let h = metrics.row_height.value();

    let open = cx.listener(
        move |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
            this.tree_menu = None;
            this.open_history_entry(saved, entry_index, cx);
            cx.notify();
        },
    );
    let remove = cx.listener(
        move |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
            this.tree_menu = None;
            if saved {
                this.store.remove_saved(entry_index);
            } else {
                this.store.remove_auto(entry_index);
            }
            cx.notify();
        },
    );
    // 「编辑…」：直接开这一条的会话编辑窗。
    //
    // 不走命令表那条 `EditSession`：它的目标取"树上**选中**的那一行"，
    // 而右键点的那一行未必是选中的——用户右键 A、按编辑，改的却是 B，这不能算"能用"。
    // 这里按右键那一行取数，与「打开」同一套（`open_history_entry` / `open_session_editor_for`）。
    // 「保存到用户保存」：只对自动保存的条目出现。
    //
    // 用户保存的条目再点它没有意义（已经在用户保存里了），列出来只会让人怀疑
    // 这一项到底做什么。转过去之后**名字沿用当前这条**——名字是用户认得的那个。
    let kept_name = row.label.clone();
    let to_saved = cx.listener(
        move |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
            this.tree_menu = None;
            let name = kept_name.clone();
            if this.store.move_auto_to_saved(entry_index, name).is_some() {
                // 转过去之后这一行会消失（自动保存里没了），光标不要停在原地：
                // 停在原地指的是"下一条"，用户看着像自己点错了。
                this.tree_cursor = None;
            }
            cx.notify();
        },
    );
    let edit = cx.listener(
        move |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
            this.tree_menu = None;
            this.open_session_editor_for(saved, entry_index, cx);
            cx.notify();
        },
    );

    let card = div()
        .absolute()
        .top(px(h * (index as f32 + 1.0)))
        .left(px(metrics.cell_padding_x.value()))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .p_2()
        .min_w(px(small * 6.0))
        .bg(rgb(theme.color(Role::SurfaceRaised)))
        .border_1()
        .border_color(rgb(theme.color(Role::Border)))
        .rounded_md()
        .text_size(px(small))
        .text_color(rgb(theme.color(Role::TextPrimary)))
        .child(
            div()
                .px_2()
                .py_1()
                .rounded_md()
                .child(shell.i18n.t(keys::HOME_OPEN).to_string())
                .on_mouse_down(MouseButton::Left, open),
        )
        .child(
            div()
                .px_2()
                .py_1()
                .rounded_md()
                // 复用主页详情区那个「编辑」的文案：同一个动作，同一个词。
                .child(shell.i18n.t(keys::HOME_EDIT).to_string())
                .on_mouse_down(MouseButton::Left, edit),
        )
        .children((!saved).then(|| {
            div()
                .px_2()
                .py_1()
                .rounded_md()
                .child(shell.i18n.t(keys::TREE_TO_SAVED).to_string())
                .on_mouse_down(MouseButton::Left, to_saved)
                .into_any_element()
        }))
        .child(
            div()
                .px_2()
                .py_1()
                .rounded_md()
                .child(shell.i18n.t(keys::TREE_DELETE).to_string())
                .on_mouse_down(MouseButton::Left, remove),
        );

    // 点窗口里任何地方都关掉菜单。
    //
    // **不再靠"挡板"**：这棵浮层长在会话树这一列里，挡板就算 `size_full` 也只有
    // 一列宽（157px），点右边内容区命中不到——菜单会一直挂着（实测）。
    // 关掉它的动作交给 `Shell::render` 根节点上的 mouse_down（事件会从卡片冒泡上去，
    // 卡片自己的「打开/删除」先执行，然后把 `tree_menu` 置空，根节点再收一次是幂等的）。
    Some(deferred(card).with_priority(20).into_any_element())
}

/// 切换一行的展开态。**只对有子节点的行调用**（没有子节点的行没有三角）。
fn toggle(shell: &mut Shell, id: &'static str) {
    if !shell.tree_collapsed.remove(id) {
        shell.tree_collapsed.insert(id);
    }
}

fn select(shell: &mut Shell, index: usize) {
    shell.tree_cursor = Some(index);
}

/// 树的键盘导航：上下走光标、左右收/展当前分组、回车打开。
///
/// 只做这四键：Home/End/PageUp 属于"树很大时的便捷"，现在树上最多十几行，
/// 先不给每个键都写一套分支。
fn tree_key(shell: &mut Shell, ev: &KeyDownEvent, cx: &mut Context<Shell>) {
    let rows = rows(shell);
    if rows.is_empty() {
        return;
    }
    let mut cur = shell.tree_cursor.unwrap_or(0).min(rows.len() - 1);
    match ev.keystroke.key.as_str() {
        "down" => cur = (cur + 1).min(rows.len() - 1),
        "up" => cur = cur.saturating_sub(1),
        "left" | "right" => {
            if let Some(row) = rows.get(cur) {
                if row.has_children && !row.id.is_empty() {
                    // 左 = 收起，右 = 展开。已经在目标状态就什么都不做（不来回翻转）。
                    if ev.keystroke.key == "left" {
                        shell.tree_collapsed.insert(row.id);
                    } else {
                        shell.tree_collapsed.remove(row.id);
                    }
                }
            }
            shell.tree_cursor = Some(cur);
            cx.notify();
            return;
        }
        "enter" => {
            let Some(row) = rows.get(cur) else { return };
            if let Some((saved, index)) = row.entry {
                shell.open_history_entry(saved, index, cx);
            } else if let Some(cmd) = row.command {
                shell.run_command(cmd, cx);
            } else if row.has_children && !row.id.is_empty() {
                toggle(shell, row.id);
            }
            cx.notify();
            return;
        }
        _ => return,
    }
    shell.tree_cursor = Some(cur);
    // 键盘走到看不见的行上，光标就"消失"了——滚到它身上（`scroll_to_item`
    // 取的是**直接子元素**的下标，行就是这个列表的孩子，所以传行号即可）。
    shell.tree_scroll.scroll_to_item(cur);
    cx.notify();
}

/// 展开/收起的集合。给 `Shell::new` 用，默认空 = 全展开。
pub(crate) fn default_collapsed() -> HashSet<&'static str> {
    HashSet::new()
}

#[cfg(test)]
mod tests {
    // ⚠ 不能用 `use super::*`：本文件顶上有 `use gpui::*`，glob 会把 gpui 自己的
    // `test` 属性宏一起带进来，`#[test]` 于是解析到它、再展开成 `#[test]`——
    // 编译器报的是 "recursion limit reached while expanding #[test]"。
    // 只取用得到的那几个名字。
    use super::{build, TreeRow, NODE_AUTO, NODE_NEW, NODE_NEW_FOLDER, NODE_NEW_TEXT, NODE_SAVED};

    /// 用键名当标签：这些测试关心的是**结构**，不是译文。
    fn labels(key: &'static str) -> String {
        key.to_string()
    }

    fn rows_with(collapsed: &[&'static str]) -> Vec<TreeRow> {
        rows_of(&[], &[], collapsed)
    }

    /// 带数据的建树：两份列表各自给几条。
    fn rows_of(
        saved: &[pc_core::SessionRecord],
        auto: &[pc_core::SessionRecord],
        collapsed: &[&'static str],
    ) -> Vec<TreeRow> {
        build(
            &labels,
            &|n| format!("g{n}"),
            saved,
            auto,
            0,
            0,
            &collapsed.iter().copied().collect(),
        )
    }

    fn rec(name: &str) -> pc_core::SessionRecord {
        pc_core::SessionRecord {
            rules: pc_core::SessionRules::default(),
            kind: pc_core::SessionKind::Folder,
            name: name.to_string(),
            left: "d:/l".to_string(),
            right: "d:/r".to_string(),
            description: String::new(),
            created_at: 0,
            last_used_at: 0,
            toolbar_hidden: false,
        }
    }

    #[test]
    fn saved_and_auto_entries_show_up_under_their_roots() {
        // S20 的核心：树上的条目来自 store，不是画出来的假数据。
        // now=0、created_at=0 落在第 0 组（今天），所以自动保存那支只有一个分组。
        let rows = rows_of(&[rec("存起来的")], &[rec("刚才比过的")], &[]);
        let ids: Vec<&str> = rows.iter().map(|r| r.id).collect();
        let labels: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
        assert!(labels.contains(&"存起来的"), "用户保存的条目要出现在树上");
        assert!(labels.contains(&"刚才比过的"), "自动保存的条目要出现");
        assert!(
            ids.contains(&NODE_AUTO) && ids.contains(&"auto.g0"),
            "自动保存要有根与「今天」分组：{ids:?}"
        );
        // 用户保存的条目挂在 saved 根下，深度 1；自动保存的挂在分组下，深度 2。
        let saved_row = rows.iter().find(|r| r.entry == Some((true, 0))).unwrap();
        assert_eq!(saved_row.depth, 1);
        let auto_row = rows.iter().find(|r| r.entry == Some((false, 0))).unwrap();
        assert_eq!(auto_row.depth, 2);
    }

    #[test]
    fn empty_store_is_new_root_plus_bare_saved_root() {
        // 会话存储在 S16 才落，现在两条列表都是空的。空的时候就该长这样：
        // 新建（两个入口）+ 用户保存（光杆根）。**没有「主页/主界面」那一层**
        // ——那是自造的，旧栈的树根只有这三个。
        let rows = rows_with(&[]);
        let ids: Vec<&str> = rows.iter().map(|r| r.id).collect();
        assert_eq!(ids, vec![NODE_NEW, NODE_NEW_FOLDER, NODE_NEW_TEXT, NODE_SAVED]);
        let depths: Vec<u16> = rows.iter().map(|r| r.depth).collect();
        assert_eq!(depths, vec![0, 1, 1, 0]);
    }

    #[test]
    fn empty_auto_save_root_is_absent() {
        // 旧栈：一条自动会话都没有时连「自动保存」根都删掉（04-界面 §3.2）。
        // 画一个空壳根会让人以为"加载失败"。
        assert!(rows_with(&[]).iter().all(|r| r.id != NODE_AUTO));
    }

    #[test]
    fn collapsing_new_hides_its_entries() {
        let rows = rows_with(&[NODE_NEW]);
        let ids: Vec<&str> = rows.iter().map(|r| r.id).collect();
        assert_eq!(ids, vec![NODE_NEW, NODE_SAVED]);
        // 收起的根自己还在，只是 `expanded` 变成 false（三角要画成朝右）。
        assert!(!rows[0].expanded);
    }

    #[test]
    fn row_ids_are_unique() {
        // id 是展开态与选中态的键。重复 = 点一行动两行。
        let rows = rows_with(&[]);
        let mut ids: Vec<&str> = rows.iter().map(|r| r.id).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(before, ids.len());
    }

    #[test]
    fn only_action_rows_carry_commands() {
        // 分组的双击是"折叠"，不是"执行"——分组行带命令的话，
        // 双击「用户保存」会跑一条不该跑的命令。
        for row in rows_with(&[]) {
            let is_action = row.depth == 1;
            assert_eq!(row.command.is_some(), is_action, "行 {} 的命令归属不对", row.id);
        }
    }
}
