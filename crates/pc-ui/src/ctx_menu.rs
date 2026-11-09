//! 文件列表右键菜单（`04-界面与交互设计.md` §5.2.1）。
//!
//! # 这一版是**占位菜单**，但顺序与分组是定稿的
//!
//! 菜单里 20 项，接线的一共 9 项（都是命令表里 `Planned` 的那几条），
//! 其余是"三族比较入口 / 选择族 / 树操作 / 资源管理器"的占位项。
//! 之所以先把空壳摆出来：用户看不到菜单就不知道这个软件将来能干什么，
//! 而**置灰**会被当成"坏了"（见 `pc_core::command::CommandState` 的三种选择）。
//!
//! # 两条不能省的规则
//!
//! 1. **「本侧」= 鼠标点中的那一侧**（右键点状态列时沿用上一次，首次默认左侧）。
//!    复制族按点中侧**只露一项**：点左侧就露「复制到右侧」，点右侧就露「复制到左侧」。
//!    顺序反过来（先弹菜单再算侧别）就会"菜单按上一行的侧别算"。
//! 2. **三族比较入口不加分隔符**，它们同属"对这一行做比较"一组；
//!    第一项之前也不加——菜单顶上那条线是多余的。

use gpui::*;
use pc_core::command::{CommandId, ModuleKind};
use pc_core::lang::keys;
use pc_core::prompt::PromptRequest;
use pc_core::{FontRole, Role, SideDisp};

use crate::compare::Side;
use crate::i18n::tf;
use crate::{Metrics, Shell, Theme};

/// 右键菜单开着的状态：位置 + 点中哪一侧。
///
/// 只存**菜单自己要用的**东西。点中哪一行不在这里——它要活到菜单关掉之后
/// （菜单项点击时菜单已经关了），所以放在 `Shell::ctx_row` 上。
#[derive(Debug, Clone, Copy)]
pub(crate) struct CtxState {
    pub x: f32,
    pub y: f32,
    /// 动作方向那一侧（复制族用它说"到右侧 / 到左侧"，与工具栏同一个口径）。
    pub side: Side,
    /// **鼠标点中的那一列**。资源管理器两项按它取"哪一侧的那份文件"——
    /// 点右侧半格就是右侧那份，与"动作方向"是两件事（选中在左、右键点右很常见）。
    pub col: Side,
}

/// 菜单项的动作。
enum Act {
    /// 命令表里的命令：点它 = `run_command`，与菜单栏、工具栏同一条路。
    Cmd(CommandId),
    /// 「打开系统资源管理器」：要**行目标**，不在命令表里（它不是无参数的全局动作）。
    Reveal,
    /// 「资源管理器右键菜单」：同上，请系统自己画那份菜单。
    ShellMenu,
    /// 「选为文件夹比较左侧」：把点中那一行的目录记下来（不写盘，只记一笔）。
    PickFolderLeft,
    /// 「与"XX"进行比较」：拿记住的左侧 + 这一行，开一对新的根。
    PairFolderRight,
    /// 「与该行另一侧文件比较」：这一行两侧的文件互相比。
    ExactHere,
    /// 「选为精确比较的第一项」：记一笔（不写盘、不开窗）。
    PickExactFirst,
    /// 「与"XX"精确比较」：拿记住的第一项 + 这一行，开精确比较窗。
    PairExact,
    /// 只用来展开子菜单的父项（自己不做任何事）。
    ExpandOnly,
    /// 占位项。值是要写进提示附注的键名——用户报"点了没反应"时能指出点的是哪一项。
    Note(&'static str),
}

/// 菜单项的文字。
///
/// 多数是固定键；「与"XX"…」这类带**左侧名字**的走「键 + 参数」（`Msg`）——
/// 句子结构在语言包里，名字是数据。拼字符串会立刻出事：英文那句的语序不一样。
enum Label {
    Key(&'static str),
    Args(pc_core::Msg),
}

struct Entry {
    label: Label,
    act: Act,
    /// 此刻能不能点。**生成时就定死**：dump 与画面读同一个值，
    /// 免得"菜单能点、dump 说不能"这种只能靠肉眼发现的错。
    usable: bool,
    /// 前面画一条分隔线。
    sep: bool,
    /// 子项。非空就是二级菜单（父项右侧带 `›`）。
    children: Vec<Entry>,
    /// 画 `›` 但没有子项：这一族还没接线（占位），点了给说明。
    arrow: bool,
}

impl Entry {
    fn new(label: Label, act: Act, usable: bool) -> Self {
        Self {
            label,
            act,
            usable,
            sep: false,
            children: Vec::new(),
            arrow: false,
        }
    }

    fn sep_at(mut self, first: bool) -> Self {
        self.sep = first;
        self
    }
}

/// 菜单内容。`shell` 只用来读状态（可用性、记住的左侧名字），不改任何东西。
fn entries(shell: &Shell, side: Side) -> Vec<Entry> {
    let to_right = side == Side::Left;
    let mut v = Vec::with_capacity(24);

    // ---- 三族比较入口：同属"对这一行做比较"一组，**彼此之间不画分隔符** ----

    // 第一族：文本比较。落点要文本比较页（P10），现在三项都是占位。
    v.push(
        Entry::new(
            Label::Key(keys::CTX_TEXT_COMPARE),
            Act::Note(keys::CTX_TEXT_COMPARE),
            true,
        )
        .arrow(),
    );
    // 第二族：精确比较。**已接线**：三项都落到精确比较窗。
    //
    // 与第三族的判据相反：这一族要**文件**（目录没有"内容"可比）；
    // 而「与该行另一侧文件比较」更严——两侧都得是文件，否则没有"另一侧"。
    v.push(exact_entry(shell, side));

    // 第三族：新建文件夹比较会话。**这一族已接线**：
    // 先把一个目录"选为左侧"，再把另一个目录拿来跟它比，开一对全新的根。
    v.push(folder_session_entry(shell, side));

    // ---- 选择族：算法选择（候选 = 整棵树 ∩ 视图过滤器），本侧较新 / 独有 / 所有 ----
    for (label, cmd, first) in [
        (keys::CTX_SELECT_NEWER, CommandId::SelectNewer, true),
        (keys::CTX_SELECT_UNIQUE, CommandId::SelectUnique, false),
        (keys::CTX_SELECT_ALL, CommandId::SelectAll, false),
    ] {
        v.push(
            Entry::new(
                Label::Key(label),
                Act::Cmd(cmd),
                shell.command_usable(cmd),
            )
            .sep_at(first),
        );
    }

    // ---- 复制族：**按点中侧只露一项**，三项一组 ----
    v.push(
        Entry::new(
            Label::Key(if to_right {
                keys::CMD_COPY_TO_RIGHT
            } else {
                keys::CMD_COPY_TO_LEFT
            }),
            Act::Cmd(if to_right {
                CommandId::CopyToRight
            } else {
                CommandId::CopyToLeft
            }),
            shell.command_usable(if to_right {
                CommandId::CopyToRight
            } else {
                CommandId::CopyToLeft
            }),
        )
        .sep_at(true),
    );
    // 这两条的**方向是推出来的**（本侧 → 对侧），所以文案按 `to_right` 换，
    // 命令只有一条：源在哪儿由"选中行所在侧"决定，不由菜单替用户猜两次。
    for (label, cmd) in [
        (
            if to_right {
                keys::CTX_COPY_UNIQUE_RIGHT
            } else {
                keys::CTX_COPY_UNIQUE_LEFT
            },
            CommandId::CopyUniqueToOther,
        ),
        (
            if to_right {
                keys::CTX_COPY_NEWER_RIGHT
            } else {
                keys::CTX_COPY_NEWER_LEFT
            },
            CommandId::CopyNewerToOther,
        ),
    ] {
        v.push(Entry::new(
            Label::Key(label),
            Act::Cmd(cmd),
            shell.command_usable(cmd),
        ));
    }

    // ---- 手动对齐四件 + 重命名（同侧，走内部剪贴板） ----
    for (label, cmd, first) in [
        (keys::CMD_CUT_ITEMS, CommandId::CutItems, true),
        (keys::CMD_COPY_ITEMS, CommandId::CopyItems, false),
        (keys::CMD_PASTE_ITEMS, CommandId::PasteItems, false),
        (keys::CMD_DELETE_ITEMS, CommandId::DeleteItems, false),
        (keys::CMD_RENAME_ITEM, CommandId::RenameItem, false),
    ] {
        v.push(
            Entry::new(
                Label::Key(label),
                Act::Cmd(cmd),
                shell.command_usable(cmd),
            )
            .sep_at(first),
        );
    }

    // ---- 树操作：前两项与主菜单「编辑」同款文案 + 同一个动作 ----
    for (label, cmd, first) in [
        (keys::CMD_EXPAND_ALL, CommandId::ExpandAll, true),
        (keys::CMD_COLLAPSE_ALL, CommandId::CollapseAll, false),
        (keys::CTX_EXPAND_THIS, CommandId::ExpandThis, false),
        (keys::CTX_COLLAPSE_THIS, CommandId::CollapseThis, false),
    ] {
        v.push(
            Entry::new(
                Label::Key(label),
                Act::Cmd(cmd),
                shell.command_usable(cmd),
            )
            .sep_at(first),
        );
    }

    // ---- 属性换成两项资源管理器动作（TD-031/032：属性窗口是系统的事，不自己画） ----
    //
    // 这两项**不复刻**系统菜单，只是把 shell 自己和 `explorer.exe` 请出来：
    // 系统扩展天天装，复刻必然过时且不全（见 `pc_platform::explorer` 的模块说明）。
    let has_target = shell.ctx_path(side).is_some();
    v.push(
        Entry::new(Label::Key(keys::CTX_EXPLORER), Act::Reveal, has_target).sep_at(true),
    );
    v.push(Entry::new(
        Label::Key(keys::CTX_EXPLORER_MENU),
        Act::ShellMenu,
        has_target,
    ));

    v
}

impl Entry {
    fn arrow(mut self) -> Self {
        self.arrow = true;
        self
    }
}

/// 第二族：「精确比较 ▸」。
///
/// 口径（04-§5.2.1）：
///
/// - **要文件，不要目录**：父项在"点中侧不是文件"时直接灰，进不去二级菜单；
/// - 「与该行另一侧文件比较」**两侧都得是文件**——一侧是空行时没有"另一侧"；
/// - 「与"XX"精确比较」要**设过第一项**、当前行不是同一项（同一个文件跟自己比，
///   结果恒定"相同"，没有意义，还会让人以为程序在敷衍）；
/// - 两族判据**故意各写一份**（04-§5.2.1 明确要求）：文本比较以后接文本页、
///   精确比较接这个窗，合起来会因为"另一族的改动"牵连本族。
fn exact_entry(shell: &Shell, side: Side) -> Entry {
    let picked = shell.ctx_file_target(side);
    let pair = shell.ctx_file_pair();
    let can_pick = picked.is_some();
    // 第二项：要第一项、要当前是文件、且不是同一个文件。
    let can_with = match (&shell.exact_first, &picked) {
        (Some((first, _)), Some((path, _))) => !same_path(first, path),
        _ => false,
    };
    let name = shell
        .exact_first
        .as_ref()
        .map(|(_, n)| n.clone())
        .unwrap_or_default();

    let children = vec![
        Entry::new(
            Label::Key(keys::CTX_WITH_OTHER),
            Act::ExactHere,
            pair.is_some(),
        ),
        Entry::new(
            Label::Key(keys::CTX_SET_EXACT_FIRST),
            Act::PickExactFirst,
            can_pick,
        ),
        Entry::new(
            Label::Args(pc_core::Msg::new(keys::CTX_EXACT_WITH).with(name)),
            Act::PairExact,
            can_with,
        ),
    ];
    let usable = children.iter().any(|c| c.usable);

    Entry {
        label: Label::Key(keys::CTX_EXACT_COMPARE),
        act: Act::ExpandOnly,
        usable,
        sep: false,
        children,
        arrow: true,
    }
}

/// 路径的末段名（「与"XX"精确比较」的标题要用）。
fn file_name_of(path: &str) -> String {
    path.trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .to_string()
}

/// 两条路径是不是**同一个**（大小写与分隔符都归一）。
///
/// 只用来挡"自己跟自己比"：所以要求**双向包含**，不是单向。
fn same_path(a: &str, b: &str) -> bool {
    pc_core::path_covers(a, b) && pc_core::path_covers(b, a)
}

/// 第三族：「新建文件夹比较会话 ▸」。
///
/// 口径（04-§5.2.1）：
///
/// - **判据与其它两族相反**：这一族要**目录**（文件、空行都灰）——它就是拿两个目录
///   当一对新根，文件没有"根"可言；
/// - **父子（含同一个）一律不许比**：上级包含下级时一侧的内容全在另一侧里，
///   算出来的"独有"没有意义，两个根嵌套还会踩删除根守卫。第二项直接灰，
///   处理器里再守一道（菜单时序 / 键盘都可能绕过）；
/// - **名字只取第一次选中的那个文件夹名**（`auto_name` 取左侧末段，天然满足）；
/// - 新标签**继承当前标签的会话设置**，同一对再开一次会切到已开的标签
///   （`open_or_activate_ruled` 自带去重）。
fn folder_session_entry(shell: &Shell, side: Side) -> Entry {
    let picked = shell.ctx_folder_target(side);
    let can_pick = picked.is_some();
    // 子菜单第二项：要有左侧、当前行是目录、且两个不是父子。
    let pair = match (&shell.folder_left, &picked) {
        (Some((left, _)), Some((right, _))) => !overlaps(left, right),
        _ => false,
    };
    let name = shell
        .folder_left
        .as_ref()
        .map(|(_, n)| n.clone())
        .unwrap_or_default();

    let children = vec![
        Entry::new(
            Label::Key(keys::CTX_SET_FOLDER_LEFT),
            Act::PickFolderLeft,
            can_pick,
        ),
        Entry::new(
            Label::Args(
                pc_core::Msg::new(keys::CTX_PAIR_WITH_FOLDER).with(name),
            ),
            Act::PairFolderRight,
            pair,
        ),
    ];
    let usable = children.iter().any(|c| c.usable);

    Entry {
        label: Label::Key(keys::CTX_NEW_FOLDER_SESSION),
        act: Act::ExpandOnly,
        usable,
        sep: false,
        children,
        arrow: true,
    }
}

/// 估算一段文字在给定字号下占多宽（像素）。
///
/// 整窗自绘拿不到单段文字的实际宽度（要字体度量），所以按**字宽分档**估：
/// CJK / 全角算一个字号，ASCII 算 0.56 个。宁可估宽——宽了只是面板大一点，
/// 估窄了字会溢出到面板外（2026-11-09 搭档截图抓到的那一条）。
fn text_width(s: &str, size: f32) -> f32 {
    s.chars()
        .map(|c| {
            if (c as u32) < 0x2E80 {
                size * 0.56
            } else {
                size
            }
        })
        .sum()
}

/// 两个路径是否**互相包含**（同一个也算）：三族第三族用它挡"父子不许比"。
///
/// 双向判一次就够：`path_covers` 已经归一了分隔符、尾斜杠与大小写。
fn overlaps(a: &str, b: &str) -> bool {
    pc_core::path_covers(a, b) || pc_core::path_covers(b, a)
}

impl Shell {
    /// 上一次右键点中的侧别（状态列右键要沿用它）。
    pub(crate) fn ctx_side(&self) -> Side {
        self.ctx_side
    }

    /// 右键按下：记下位置与侧别，把菜单开起来。
    ///
    /// 位置用**窗口坐标**（`MouseDownEvent.position` 就是它），画的时候
    /// 相对比较页那个 `relative` 容器定位——两者是同一个坐标系，
    /// 少一次换算就少一处"菜单位置差半个标题栏"的错。
    pub(crate) fn open_ctx_menu(
        &mut self,
        col: Side,
        x: f32,
        y: f32,
        row: usize,
        cx: &mut Context<Self>,
    ) {
        // 「本侧」按**选中行所在侧**优先（04-§5.2.1，2026-11-08 搭档定）。
        //
        // 点中侧只决定"菜单贴在哪一半"，不决定"动作针对哪一侧"：
        // 用户可以先在左侧选好一批，再把光标（或右键）落到右侧比较着看——
        // 此时「复制到左侧」这种方向是按**选中那侧**说的，否则菜单说"复制到左侧"、
        // 而真正要动的却是一批左侧项，指令自相矛盾。
        // 没有选中行时退回点中侧（状态列右键沿用它）。
        //
        // 侧别**只从 `Shell::action_side` 取**：它同时也是工具栏 / 主菜单判断
        // "哪一颗复制按钮可点"的同一份口径。两条判据必须同源——分开算过一次，
        // 结果菜单说"复制到左侧"、工具栏灰的确是"复制到右侧"。
        let side = match self.action_side() {
            Some(crate::selection::SelSide::Left) => Side::Left,
            Some(crate::selection::SelSide::Right) => Side::Right,
            None => col,
        };
        self.ctx_side = side;
        self.ctx_row = Some(row);
        self.ctx_menu = Some(CtxState { x, y, side, col });
        // **每次开菜单都从"没有子面板"起步**：二级面板只能由用户点一级菜单展开。
        // 不清的话，上一次展开过的那个父项会被记着，下次右键一出来就自带面板
        // （而且对应的可能已经是另一个行/另一个菜单）——2026-11-09 搭档抓到。
        self.ctx_sub = None;
        // 开着的一级菜单要收：两层浮层叠着，点哪一层都别扭。
        self.close_menu();
        cx.notify();
    }

    pub(crate) fn close_ctx_menu(&mut self) {
        self.ctx_menu = None;
        // 收菜单就把子面板一起收：只清 `ctx_menu` 会留下一根"上次展开的是第几项"的尾巴。
        self.ctx_sub = None;
    }

    /// dump：右键菜单的条目清单。
    ///
    /// 菜单是自绘的，外部脚本读不到文字，也点不到第 12 项——所以由程序自己报。
    /// 报**两侧**（左/右各一份）：复制族按点中侧只露一项，这一点必须能被断言，
    /// 否则"点了右侧却露出复制到右侧"这种错只能靠肉眼。
    pub(crate) fn dump_ctx_menu(&self) -> serde_json::Value {
        let one = |e: &Entry| -> serde_json::Value {
            let (kind, target) = match e.act {
                Act::Cmd(c) => ("cmd", c.key().to_string()),
                Act::Reveal => ("reveal", "reveal".to_string()),
                Act::ShellMenu => ("shell_menu", "shell_menu".to_string()),
                Act::PickFolderLeft => ("pick_folder_left", "pick_folder_left".to_string()),
                Act::PairFolderRight => ("pair_folder_right", "pair_folder_right".to_string()),
                Act::ExactHere => ("exact_here", "exact_here".to_string()),
                Act::PickExactFirst => ("pick_exact_first", "pick_exact_first".to_string()),
                Act::PairExact => ("pair_exact", "pair_exact".to_string()),
                Act::ExpandOnly => ("expand", "expand".to_string()),
                Act::Note(n) => ("note", n.to_string()),
            };
            serde_json::json!({
                "label": self.label_text(&e.label),
                "kind": kind,
                "target": target,
                "sep": e.sep,
                "arrow": e.arrow || !e.children.is_empty(),
                "usable": e.usable,
                "children": e.children.iter().map(|c| {
                    let (ck, ct) = match c.act {
                        Act::Cmd(id) => ("cmd", id.key().to_string()),
                        Act::PickFolderLeft => ("pick_folder_left", "pick_folder_left".to_string()),
                        Act::PairFolderRight => ("pair_folder_right", "pair_folder_right".to_string()),
                        Act::ExactHere => ("exact_here", "exact_here".to_string()),
                        Act::PickExactFirst => ("pick_exact_first", "pick_exact_first".to_string()),
                        Act::PairExact => ("pair_exact", "pair_exact".to_string()),
                        Act::ExpandOnly => ("expand", "expand".to_string()),
                        _ => ("note", "note".to_string()),
                    };
                    serde_json::json!({
                        "label": self.label_text(&c.label),
                        "kind": ck,
                        "target": ct,
                        "usable": c.usable,
                    })
                }).collect::<Vec<_>>(),
            })
        };
        let collect = |side: Side| -> Vec<serde_json::Value> {
            entries(self, side).iter().map(one).collect()
        };
        serde_json::json!({
            "open": self.ctx_menu.is_some(),
            "side": match self.ctx_side {
                Side::Left => "left",
                Side::Right => "right",
            },
            // 两项资源管理器动作各自的落点（绝对路径）：判据要看"点中右列时开的是右侧那份"。
            "target_left": self.ctx_path(Side::Left),
            "target_right": self.ctx_path(Side::Right),
            // 第二族的状态：记住的第一项、这一对文件（两侧都必须是文件才有）。
            "exact_first": self.exact_first.as_ref().map(|(p, n)| serde_json::json!({
                "path": p,
                "name": n,
            })),
            "exact_pair": self.ctx_file_pair(),
            // 第三族的状态：记住的左侧、展开的是第几个父项。
            "folder_left": self.folder_left.as_ref().map(|(p, n)| serde_json::json!({
                "path": p,
                "name": n,
            })),
            "folder_target_left": self.ctx_folder_target(Side::Left).map(|(p, _)| p),
            "folder_target_right": self.ctx_folder_target(Side::Right).map(|(p, _)| p),
            "sub_open": self.ctx_sub,
            "left": collect(Side::Left),
            "right": collect(Side::Right),
        })
    }

    /// 画右键菜单的浮层。`None` = 没开。
    pub(crate) fn ctx_menu_overlay(
        &self,
        theme: Theme,
        metrics: Metrics,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.ctx_menu?;
        let col = state.col;
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();
        let card_w = small * 16.0;
        let row_h = small * 1.55;
        let items = entries(self, state.side);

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

        // 子面板的纵向缩进：**按行累加**算出来（行高定死，见下）。
        // 卡片上内边距 4、项间距 1、分隔线自身 5 —— 三样就是全部，别再去估。
        let mut y_cursor = 4.0f32;
        let mut sub_top = 0.0f32;

        for (index, entry) in items.iter().enumerate() {
            if entry.sep {
                card = card.child(
                    div()
                        .my(px(2.0))
                        .h(px(1.0))
                        .w_full()
                        .bg(rgb(theme.color(Role::Border))),
                );
                y_cursor += 1.0 + 5.0;
            }
            let label = self.label_text(&entry.label);
            // 可用性在 `entries()` 里就定死了（dump 与画面读同一个值）。
            let usable = entry.usable;
            let label_color = if usable {
                Role::TextPrimary
            } else {
                Role::TextDisabled
            };
            // 行高**定死按字号算**（1.55 倍），不用 `py_1` 撑：
            // 20 行菜单按内边距撑出来会有 500 多像素，600 高的窗口里
            // 最后两项点不到（实测「资源管理器」那两项被窗口底边裁掉）。
            let base = |w: f32| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(gap * 2.0))
                    .px_2()
                    .h(px(row_h))
                    .w(px(w))
                    .rounded(px(3.0))
                    .text_color(rgb(theme.color(label_color)))
                    .child(label.clone())
            };
            let is_parent = !entry.children.is_empty();
            let open = self.ctx_sub == Some(index);
            if is_parent && usable {
                sub_top = y_cursor;
            }

            // 两条分支各自建行：`cx.listener` 返回的是 `impl Fn`，闭包是**不同类型**，
            // 先算出 listener 再统一挂上去编译不过（E0308）。
            let mut row = if !usable {
                base(card_w)
            } else {
                match entry.act {
                    Act::Cmd(cmd) => base(card_w).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(
                            move |this: &mut Shell,
                                  _ev: &MouseDownEvent,
                                  _w: &mut Window,
                                  cx: &mut Context<Shell>| {
                                this.close_ctx_menu();
                                this.run_command(cmd, cx);
                                cx.notify();
                            },
                        ),
                    ),
                    Act::Reveal => base(card_w).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(
                            move |this: &mut Shell,
                                  _ev: &MouseDownEvent,
                                  _w: &mut Window,
                                  cx: &mut Context<Shell>| {
                                this.close_ctx_menu();
                                this.reveal_in_explorer(col, cx);
                                cx.notify();
                            },
                        ),
                    ),
                    Act::ShellMenu => base(card_w).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(
                            move |this: &mut Shell,
                                  _ev: &MouseDownEvent,
                                  _w: &mut Window,
                                  cx: &mut Context<Shell>| {
                                this.close_ctx_menu();
                                this.open_shell_menu(col, cx);
                                cx.notify();
                            },
                        ),
                    ),
                    // 有子项的父项：**点一下展开 / 再点收起**（与菜单栏同一手感）。
                    // 为什么不"移上去就展开"：扫一眼菜单时面板会一路跟着闪，
                    // 想点下面那行时它总是先弹出来挡视线（菜单栏那边已经踩过）。
                    Act::ExpandOnly => base(card_w).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(
                            move |this: &mut Shell,
                                  _ev: &MouseDownEvent,
                                  _w: &mut Window,
                                  cx: &mut Context<Shell>| {
                                this.ctx_sub = if this.ctx_sub == Some(index) {
                                    None
                                } else {
                                    Some(index)
                                };
                                // 必须掐断冒泡：这一行是挡板的子元素，冒到挡板就是
                                // "点别处 → 关整个菜单"，刚展开的面板立刻又被关掉。
                                cx.stop_propagation();
                                cx.notify();
                            },
                        ),
                    ),
                    Act::Note(note) => base(card_w).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(
                            move |this: &mut Shell,
                                  _ev: &MouseDownEvent,
                                  _w: &mut Window,
                                  cx: &mut Context<Shell>| {
                                this.close_ctx_menu();
                                this.show_planned_note(note, cx);
                                cx.notify();
                            },
                        ),
                    ),
                    // 这些只会出现在子面板里；主面板分支留着是为了穷尽匹配。
                    Act::PickFolderLeft
                    | Act::PairFolderRight
                    | Act::ExactHere
                    | Act::PickExactFirst
                    | Act::PairExact => base(card_w),
                }
            };
            if entry.arrow || is_parent {
                row = row.child(
                    div()
                        .text_color(rgb(theme.color(Role::TextSecondary)))
                        .child("\u{203a}"),
                );
                if open {
                    row = row.bg(rgb(theme.color(Role::Hover)));
                }
            }
            card = card.child(row);
            y_cursor += row_h + 1.0;
        }

        // ---- 二级面板：**排在卡片右边**，不挂在行里 ----
        //
        // 挂在行里会被后面几行压住（菜单栏那边实测过：`ctrl-s` 印在面板上）。
        // 排在卡片右边还有个好处：指针在面板上 = 指针还在卡片里，收起判据只需要
        // "点别处 / 点别的项"，不用再赌面板自己的 hitbox。
        let sub = self
            .ctx_sub
            .and_then(|i| items.get(i))
            .filter(|e| !e.children.is_empty() && e.usable);

        // 面板宽度按**最长的那个子项**算，不写死：写死 13 个字宽时
        // 「与"Beyond Compare"进行比较」这种长句会溢出到面板外面
        // （2026-11-09 搭档截图指出）。总宽也要用它，所以在 `if let` 之前算。
        let panel_w = sub
            .map(|parent| {
                let widest = parent
                    .children
                    .iter()
                    .map(|c| text_width(&self.label_text(&c.label), small))
                    .fold(0.0f32, f32::max);
                // 左右内边距 8×2 + 边框圆角余量 12，再兜一个下限（都很短时别缩成一条）。
                (widest + 28.0).max(small * 15.0)
            })
            .unwrap_or(0.0);

        let mut body = div().flex().flex_row().items_start().child(card);
        if let Some(parent) = sub {
            let mut panel = div()
                // **紧贴一级菜单**：不留缝。留 `gap` 时面板会浮到离卡片 8px 处，
                // 看起来像两块不相干的东西（2026-11-09 搭档指出）。
                .ml(px(0.0))
                // **`mt` 不是 `pt`**：`pt` 是面板自己的内边距——它的背景与边框仍然从
                // 顶端开始，只有里面的字往下挪。第一版写成 `pt`，结果子面板顶上去了
                // 两行，和父项行完全对不上（2026-11-09 搭档截图指出）。
                .mt(px(sub_top))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .p_1()
                .w(px(panel_w))
                .bg(rgb(theme.color(Role::SurfaceRaised)))
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .rounded_md()
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextPrimary)));
            for child in &parent.children {
                let label = self.label_text(&child.label);
                let usable = child.usable;
                let label_color = if usable {
                    Role::TextPrimary
                } else {
                    Role::TextDisabled
                };
                let line = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .px_2()
                    .h(px(row_h))
                    .rounded(px(3.0))
                    .text_color(rgb(theme.color(label_color)))
                    .child(label);
                // 子面板里的动作编码。用 `u8` 而不是把 `Act` 搬进闭包：
                // `Act` 不是 `Copy`（`Msg` 里有 `Vec`），捕获它就得给整个枚举加约束。
                let act = match child.act {
                    Act::ExactHere => 1,
                    Act::PickExactFirst => 2,
                    Act::PairExact => 3,
                    Act::PickFolderLeft => 4,
                    Act::PairFolderRight => 5,
                    _ => 0,
                };
                panel = panel.child(if !usable || act == 0 {
                    line
                } else {
                    line.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(
                            move |this: &mut Shell,
                                  _ev: &MouseDownEvent,
                                  _w: &mut Window,
                                  cx: &mut Context<Shell>| {
                                this.close_ctx_menu();
                                match act {
                                    1 => this.exact_here(col, cx),
                                    2 => this.pick_exact_first(col, cx),
                                    3 => this.pair_exact(col, cx),
                                    4 => this.pick_folder_left(col, cx),
                                    _ => this.pair_folder_session(col, cx),
                                }
                                cx.stop_propagation();
                                cx.notify();
                            },
                        ),
                    )
                });
            }
            body = body.child(panel);
        }

        // 夹到窗口里：右键点在右边缘时菜单不能有一半出窗（那一半点不到）；
        // 点在下半屏时**向上挪**——贴底弹出会被窗口裁掉最后七八项。
        // 定位不用算像素，交给 flex：整页一层列，先放一个**可收缩的占位**，
        // 再放卡片。占位高度 = 鼠标在页内的纵坐标，卡片紧跟其下。
        let view = window.viewport_size();
        let win_w = f32::from(view.width);
        let page_top = self
            .menu_tab_bounds
            .first()
            .map(|(_, _, _, bottom)| *bottom)
            .unwrap_or(small * 2.4);
        let total_w = if sub.is_some() {
            card_w + panel_w
        } else {
            card_w
        };
        let left = state.x.min((win_w - total_w - gap).max(0.0));
        let down = (state.y - page_top).max(0.0);

        // 挡板：点别处就收。整页大小，压在内容上但不画东西。
        // 左右键各建一个监听器：`cx.listener` 返回的闭包不是 `Copy`，一个挂两处编译不过。
        let dismiss_left = cx.listener(
            |this: &mut Shell,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<Shell>| {
                this.close_ctx_menu();
                cx.notify();
            },
        );
        let dismiss_right = cx.listener(
            |this: &mut Shell,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<Shell>| {
                this.close_ctx_menu();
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
                    // 占位：高度等于鼠标位置；放得下就正好把卡片顶在那儿。
                    .child(div().w(px(1.0)).h(px(down)))
                    .child(body.flex_none()),
            );

        // `deferred` 必须：整窗自绘没有原生弹出层，绘制顺序就是层级，
        // 不延后会被表格的行盖住（主菜单被会话树盖掉过，同一个坑）。
        Some(deferred(overlay).with_priority(20).into_any_element())
    }

    /// 菜单项文字：固定键走 `t`，带参数的走 `m`（句子在语言包，名字是数据）。
    fn label_text(&self, label: &Label) -> String {
        match label {
            Label::Key(k) => self.i18n.t(k).to_string(),
            Label::Args(msg) => self.i18n.m(msg),
        }
    }

    // ------------------------------------------------------------ 第二族：精确比较

    /// 「与该行另一侧文件比较」：这一行两侧的文件互相比。
    ///
    /// 带上**行身份**（`rel + kind`）：比出"不相同"时界面要靠它把这一对标成
    /// 特别差异（04-§11.10）。没有它就只能开个窗看看，表格那边什么都不会变。
    pub(crate) fn exact_here(&mut self, _col: Side, cx: &mut Context<Self>) {
        let Some((a, b)) = self.ctx_file_pair() else {
            return;
        };
        let origin = self.ctx_row_identity();
        self.open_exact_window_diag(a, b, origin, None, cx);
    }

    /// 右键点中那一行的身份（`rel_path + 行类别`）。
    ///
    /// 用行类别而不是只看 `rel_path`：类型冲突拆出的两行 rel 相同，
    /// 只按 rel 找会标到另一行上去（界面上看起来像"标了没反应"）。
    pub(crate) fn ctx_row_identity(&self) -> Option<(String, pc_core::RowKind)> {
        let row = self.ctx_row?;
        let doc = self.active_doc()?;
        let r = doc.rows.get(row)?;
        if r.rel_path.is_empty() {
            return None;
        }
        Some((r.rel_path.clone(), r.row_kind))
    }

    /// 「选为精确比较的第一项」：只记一笔。
    pub(crate) fn pick_exact_first(&mut self, col: Side, cx: &mut Context<Self>) {
        let Some((path, name)) = self.ctx_file_target(col) else {
            return;
        };
        self.log_op(tf!(self.i18n, keys::LOG_CTX_EXACT_FIRST, path));
        self.exact_first = Some((path, name));
        cx.notify();
    }

    /// 「与"XX"精确比较」：拿记住的第一项 + 这一行，开窗。
    pub(crate) fn pair_exact(&mut self, col: Side, cx: &mut Context<Self>) {
        self.pair_exact_diag(col, None, cx);
    }

    /// 同上，诊断用：可以指定开窗时勾哪几档（判据要验"选第一项 → 与它比"这条路）。
    pub(crate) fn pair_exact_diag(
        &mut self,
        col: Side,
        diag: Option<(Vec<pc_core::ExactMethod>, bool)>,
        cx: &mut Context<Self>,
    ) {
        let Some((path, _)) = self.ctx_file_target(col) else {
            return;
        };
        let Some((first, _)) = self.exact_first.clone() else {
            return;
        };
        // 菜单里已经灰了，这里再守一道：键盘与菜单时序都可能绕过"变灰"。
        if same_path(&first, &path) {
            return;
        }
        self.open_exact_window_diag(first, path, None, diag, cx);
    }

    // ------------------------------------------------------------ 第三族：文件夹比较会话

    /// 「选为文件夹比较左侧」：**只记一笔**，不写盘、不开窗、不动表格。
    ///
    /// 用户接下来的动作（把另一个目录拿来比）可能发生在几分钟后、甚至另一个会话里，
    /// 所以记的是**绝对路径**而不是行号。
    pub(crate) fn pick_folder_left(&mut self, col: Side, cx: &mut Context<Self>) {
        let Some((path, name)) = self.ctx_folder_target(col) else {
            return;
        };
        self.log_op(tf!(self.i18n, keys::LOG_CTX_FOLDER_LEFT, path));
        self.folder_left = Some((path, name));
        cx.notify();
    }

    /// 「与"XX"进行比较」：拿记住的左侧 + 这一行，开一对**全新的根**。
    ///
    /// 三件事都交给 `open_or_activate_ruled`：
    /// 同一对已开着就切过去（不是开第二个重复标签）、新标签继承**当前标签**的规则、
    /// 会话进栈记一行日志。这里只负责"哪两个目录"和"父子不许比"。
    pub(crate) fn pair_folder_session(&mut self, col: Side, cx: &mut Context<Self>) {
        let Some((right, _)) = self.ctx_folder_target(col) else {
            return;
        };
        let Some((left, _)) = self.folder_left.clone() else {
            return;
        };
        // 菜单里已经灰了，这里再守一道：键盘 / 菜单时序都可能绕过"变灰"。
        // 上级包含下级时，一侧的内容全在另一侧里，"独有"没有意义；
        // 两个根嵌套还会踩删除根守卫（03-§5.3）。
        if overlaps(&left, &right) {
            return;
        }
        let rules = self.active_doc().map(|d| d.rules.clone());
        self.open_or_activate_ruled(ModuleKind::Folder, left, right, rules, cx);
    }

    // ------------------------------------------------------------ 资源管理器两项

    /// 右键点中的那一行在**指定列**上的真实路径（绝对路径）。
    ///
    /// 三条判据，都由"这一行在磁盘上到底是什么"决定：
    ///
    /// 1. **比较根不是条目**：`rel_path` 为空的是会话根那一行，它不是一个文件或文件夹，
    ///    没有"在资源管理器里打开"这回事 → `None`；
    /// 2. **点中那一列没有这一项**时退到**唯一存在的另一列**：一行里只有一个文件这件事
    ///    没有歧义（另一列是空白），不必让用户白撞；两列都没有才是 `None`；
    /// 3. 右侧同名冲突行：`rel_path` 用的是左名，右侧那份要用 `right_name` 重建最后一段
    ///    （否则会把一个**不存在**的路径交给 explorer）。
    fn ctx_target(&self, col: Side) -> Option<(String, bool)> {
        let row = self.ctx_row?;
        let doc = self.active_doc()?;
        let r = doc.rows.get(row)?;
        if r.rel_path.is_empty() {
            return None;
        }
        let has = |right: bool| {
            let disp = if right { r.right_disp } else { r.left_disp };
            disp != SideDisp::None
        };
        let right = match col {
            Side::Left if has(false) => false,
            Side::Right if has(true) => true,
            _ => match (has(false), has(true)) {
                (_, true) => true,
                (true, false) => false,
                (false, false) => return None,
            },
        };
        let root = if right { &doc.right } else { &doc.left };
        if root.is_empty() {
            return None;
        }
        let rel = if right && !r.right_name.is_empty() {
            match r.rel_path.rsplit_once('/') {
                Some((dir, _)) => format!("{dir}/{}", r.right_name),
                None => r.right_name.clone(),
            }
        } else {
            r.rel_path.clone()
        };
        // 单文件会话里根就是文件，`join_rel` 会拼成 `a.txt\a.txt`——交给 doc 判。
        Some((doc.side_abs(right, &rel), r.is_dir))
    }

    /// 资源管理器两项只要"有路径"。
    fn ctx_path(&self, col: Side) -> Option<String> {
        self.ctx_target(col).map(|(path, _)| path)
    }

    /// 第三族只认**目录**：文件与空行都算"没有目标"（文件没有"根"可言）。
    ///
    /// 返回 `(绝对路径, 末段名)`：名字要在子菜单标题里写「与"XX"进行比较」，
    /// 而左侧名就是第一次选中的那个文件夹名（会话名也用它，见 `auto_name`）。
    fn ctx_folder_target(&self, col: Side) -> Option<(String, String)> {
        let (path, is_dir) = self.ctx_target(col)?;
        if !is_dir {
            return None;
        }
        let name = path
            .trim_end_matches(['\\', '/'])
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or("")
            .to_string();
        Some((path, name))
    }

    /// 第二族只认**文件**：目录与空行都算"没有目标"。
    ///
    /// 与 [`Self::ctx_folder_target`] 正好相反的一对——两族判据故意各写一份
    /// （04-§5.2.1 要求），不要想着抽成一个"按类型取目标"的公共函数：
    /// 那样一改就会同时动到两族的可用性。
    fn ctx_file_target(&self, col: Side) -> Option<(String, String)> {
        let (path, is_dir) = self.ctx_target(col)?;
        if is_dir {
            return None;
        }
        Some((path.clone(), file_name_of(&path)))
    }

    /// 「与该行另一侧文件比较」的目标：**两侧都必须是文件**。
    ///
    /// 只认"两侧都有、而且都不是目录"——一侧是空行时没有"另一侧"可谈。
    /// 与点中哪一列无关：这一项要的是**一对**，不是一侧。
    pub(crate) fn ctx_file_pair(&self) -> Option<(String, String)> {
        let row = self.ctx_row?;
        let doc = self.active_doc()?;
        let r = doc.rows.get(row)?;
        if r.rel_path.is_empty() || r.is_dir {
            return None;
        }
        if r.left_disp == SideDisp::None || r.right_disp == SideDisp::None {
            return None;
        }
        if doc.left.is_empty() || doc.right.is_empty() {
            return None;
        }
        let right_rel = if r.right_name.is_empty() {
            r.rel_path.clone()
        } else {
            match r.rel_path.rsplit_once('/') {
                Some((dir, _)) => format!("{dir}/{}", r.right_name),
                None => r.right_name.clone(),
            }
        };
        Some((
            doc.side_abs(false, &r.rel_path),
            doc.side_abs(true, &right_rel),
        ))
    }

    /// 「打开系统资源管理器」：目录开它本身，文件开所在文件夹并选中它。

    pub(crate) fn reveal_in_explorer(&mut self, col: Side, cx: &mut Context<Self>) {
        let Some(path) = self.ctx_path(col) else {
            return;
        };
        if let Err(e) = pc_platform::explorer::reveal(std::path::Path::new(&path)) {
            self.report_open_failed(&path, &e, cx);
        }
    }

    /// 「资源管理器右键菜单」：在鼠标处弹出系统自己那份菜单。
    pub(crate) fn open_shell_menu(&mut self, col: Side, cx: &mut Context<Self>) {
        let Some(path) = self.ctx_path(col) else {
            return;
        };
        // 菜单**不许高过主界面上沿**：跑标题栏上面去，读者会以为它属于别的程序。
        // 上沿由主窗句柄现取（窗口可能被拖到副屏，写死屏幕坐标会错）。
        let window_top = pc_platform::window_rect::window_rect(self.main_hwnd).map(|(_, top, _, _)| top);
        if let Err(e) = pc_platform::explorer::shell_menu(std::path::Path::new(&path), window_top) {
            self.report_open_failed(&path, &e, cx);
        }
    }

    /// 两项共用的失败回执：**日志一行、提示一句**。
    ///
    /// 两类失败给不同的话，因为用户要做的事不同：
    /// 路径没了（"这个路径用不了" + 路径）他该刷新；系统没成（"资源管理器没有打开" + 原因）
    /// 他该报给我们。
    fn report_open_failed(
        &mut self,
        path: &str,
        e: &pc_platform::explorer::OpenError,
        cx: &mut Context<Self>,
    ) {
        use pc_platform::explorer::OpenError;
        let (title, detail) = match e {
            OpenError::Gone => (keys::PROMPT_BAD_PATH_TITLE, path.to_string()),
            OpenError::Failed(why) => (keys::PROMPT_EXPLORER_FAILED_TITLE, why.clone()),
        };
        self.log_op(tf!(
            self.i18n,
            keys::ERR_WITH_REL,
            self.i18n.t(keys::LOG_EXPLORER_FAILED),
            path
        ));
        self.show_prompt(PromptRequest::title_only(title).with_note(detail), cx);
    }
}

#[cfg(test)]
mod tests {
    // 不写 `use super::*`：这个模块的头上有 `use gpui::*`，glob 进来后
    // `#[test]` 会被解析成 gpui 那边的同名属性，展开成自己 → 递归上限报错。
    use super::text_width;

    /// 字号统一取 13（`Small` 在 100% DPI 下的典型值）。
    const S: f32 = 13.0;

    // ---- 子面板宽度：按最长子项估，估窄了字会溢出（2026-11-09 搭档截图抓到） ----

    #[test]
    fn cjk_char_is_one_em_and_ascii_is_narrower() {
        // 九个汉字 ≈ 9 个字号。
        assert!((text_width("选为文件夹比较左侧", S) - 9.0 * S).abs() < 0.5);
        // 纯 ASCII 每字按 0.56 个字号算（"Compare" 7 个字）。
        assert!((text_width("Compare", S) - 7.0 * S * 0.56).abs() < 0.5);
        // 空串不占宽。
        assert_eq!(text_width("", S), 0.0);
    }

    #[test]
    fn mixed_label_is_wider_than_the_cjk_part_alone() {
        // 「与"Beyond Compare"进行比较」：名字是 ASCII，两头是汉字。
        // 这条钉的是\"名字长的时候面板要跟着长\"，别退回到写死宽度。
        let short = text_width("与\"\"进行比较", S);
        let long = text_width("与\"Beyond Compare\"进行比较", S);
        assert!(long > short + 100.0, "长名字必须撑宽面板：{long} vs {short}");
    }

    #[test]
    fn widest_child_decides_the_panel_width() {
        // 与画面上那条公式一致：最长文字 + 左右内边距 16 + 边框余量 12。
        let widest = text_width("选为文件夹比较左侧", S);
        let w = (widest + 28.0).max(S * 15.0);
        assert!(w >= widest + 20.0, "文字两侧都要留出边距");
    }
}
