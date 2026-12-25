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
use pc_core::{FontRole, Role};

use crate::compare::Side;
use model::{file_name_of, overlaps, same_path};
use crate::i18n::tf;
use crate::{Metrics, Shell, Theme};

mod render;
mod model;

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
    /// 正在行内编辑文件名时的**文本右键菜单**（只有复制/剪切/粘贴/删除/全选族）。
    pub text: Option<TextMenuFlags>,
}

/// 文本右键菜单打开瞬间的状态：决定哪些条目出现、粘贴能不能点。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TextMenuFlags {
    /// 编辑的是文件名（非目录）：决定是否出现「全选-含扩展名」。
    pub is_file: bool,
    /// 当前有非空选区：决定是否出现复制 / 剪切 / 删除。
    pub has_selection: bool,
    /// 系统剪贴板有可粘贴文本：粘贴始终显示，无文本时置灰不可用。
    pub can_paste: bool,
    /// 有可撤销的编辑步骤：决定「撤销」是否可点（始终显示）。
    pub can_undo: bool,
}

/// 文本编辑右键菜单的动作（行内改名框专用；点击走 TextField 现成操作）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextAct {
    Undo,
    Copy,
    Cut,
    Paste,
    Delete,
    SelectAll,
    SelectAllExt,
}

impl TextAct {
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Undo => "text_undo",
            Self::Copy => "text_copy",
            Self::Cut => "text_cut",
            Self::Paste => "text_paste",
            Self::Delete => "text_delete",
            Self::SelectAll => "text_select_all",
            Self::SelectAllExt => "text_select_all_ext",
        }
    }
}

/// 菜单项的动作。
enum Act {
    /// 命令表里的命令：点它 = `dispatch`，与菜单栏、工具栏同一条路。
    Cmd(CommandId),
    /// 行内改名框的文本菜单动作。
    Text(TextAct),
    /// 「打开系统资源管理器」：要**行目标**，不在命令表里（它不是无参数的全局动作）。
    Reveal,
    /// 「资源管理器右键菜单」：同上，请系统自己画那份菜单。
    ShellMenu,
    /// 「复制名字」：把点中行那一侧的名字写进系统文本剪贴板（不进 FolderClip）。
    CopyName,
    /// 「选为文件夹比较左侧」：把点中那一行的目录记下来（不写盘，只记一笔）。
    PickFolderLeft,
    /// 「与"XX"进行比较」：拿记住的左侧 + 这一行，开一对新的根。
    PairFolderRight,
    /// 「与该行另一侧文件比较」：这一行两侧的文件互相比（**开一对文本页**）。
    TextHere,
    /// 「选为文本比较左侧」：记一笔（不写盘、不开页）。
    PickTextLeft,
    /// 「与"XX"进行文本比较」：拿记住的左侧 + 这一行，开一对文本页。
    PairTextWith,
    /// 「与该行另一侧文件比较」：这一行两侧的文件互相比。
    ExactHere,
    /// 「选为精确比较的第一项」：记一笔（不写盘、不开窗）。
    PickExactFirst,
    /// 「与"XX"精确比较」：拿记住的第一项 + 这一行，开精确比较窗。
    PairExact,
    /// 只用来展开子菜单的父项（自己不做任何事）。
    ExpandOnly,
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
    /// 生效快捷键单键（P-02 / P-1）：打开时从当前命令表现查，空/没有则 `None`（不画）。
    hint: Option<String>,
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
            hint: None,
        }
    }

    fn sep_at(mut self, first: bool) -> Self {
        self.sep = first;
        self
    }

    fn with_hint(mut self, hint: &str) -> Self {
        self.hint = Some(hint.to_string());
        self
    }
}

/// 菜单条目（M6）：Shell 取事实快照 → 纯模型构造（模型不再回头问 Shell）。
fn entries(shell: &Shell, side: Side) -> Vec<Entry> {
    let facts = shell.menu_facts(side);
    model::entries(&facts)
}

/// 行内编辑文件名时的文本右键菜单：只有文本常用操作，不带文件夹行菜单。
///
/// 「全选-含扩展名」只在编辑**文件名**（非目录）时出现；文件夹名没有扩展名这一项。
/// 快捷键列的是 TextField 自己固定处理的那几个键（与按键分流同一套行为）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TextMenuItem {
    label: &'static str,
    act: TextAct,
    hint: Option<&'static str>,
    usable: bool,
}

/// 文本菜单条目（纯构造，便于单测）：
/// - 撤销始终出现（无可撤销步骤时 `usable=false` 置灰，`Ctrl+Z` 与菜单同一动作）；
/// - 复制 / 剪切 / 删除只在**有文本选区**时出现；
/// - 粘贴始终出现（剪贴板无文本时 `usable=false` 置灰）；全选始终出现；
/// - 「全选-含扩展名」仅文件名（`is_file`）出现，文件夹不出现。
fn text_menu_items(flags: TextMenuFlags) -> Vec<TextMenuItem> {
    let mut v = Vec::new();
    v.push(TextMenuItem {
        label: keys::CMD_TEXT_UNDO,
        act: TextAct::Undo,
        hint: Some("Ctrl+Z"),
        usable: flags.can_undo,
    });
    if flags.has_selection {
        v.push(TextMenuItem {
            label: keys::CMD_COPY_ITEMS,
            act: TextAct::Copy,
            hint: Some("Ctrl+C"),
            usable: true,
        });
        v.push(TextMenuItem {
            label: keys::CMD_CUT_ITEMS,
            act: TextAct::Cut,
            hint: Some("Ctrl+X"),
            usable: true,
        });
    }
    v.push(TextMenuItem {
        label: keys::CMD_PASTE_ITEMS,
        act: TextAct::Paste,
        hint: Some("Ctrl+V"),
        usable: flags.can_paste,
    });
    if flags.has_selection {
        v.push(TextMenuItem {
            label: keys::CMD_DELETE_ITEMS,
            act: TextAct::Delete,
            hint: Some("Delete"),
            usable: true,
        });
    }
    v.push(TextMenuItem {
        label: keys::CTX_TEXT_SELECT_ALL,
        act: TextAct::SelectAll,
        hint: Some("Ctrl+A"),
        usable: true,
    });
    if flags.is_file {
        v.push(TextMenuItem {
            label: keys::CTX_TEXT_SELECT_ALL_EXT,
            act: TextAct::SelectAllExt,
            hint: None,
            usable: true,
        });
    }
    v
}

fn text_entries(flags: TextMenuFlags) -> Vec<Entry> {
    text_menu_items(flags)
        .into_iter()
        .map(|it| {
            let e = Entry::new(Label::Key(it.label), Act::Text(it.act), it.usable);
            match it.hint {
                Some(h) => e.with_hint(h),
                None => e,
            }
        })
        .collect()
}

impl Shell {
    /// 生成右键条目的事实快照（可用性/绑定/文本探测走 trait，目标与"左侧"是数据）。
    fn menu_facts(&self, side: Side) -> model::MenuFacts<'_> {
        let (ctx_path, file_target, folder_target, file_pair) = match self.active_doc() {
            Some(doc) => {
                let roots = doc.ctx_roots();
                let s = side.idx();
                (
                    doc.ctx_path(s, roots),
                    doc.ctx_file_target(s, roots),
                    doc.ctx_folder_target(s, roots),
                    doc.ctx_file_pair(roots),
                )
            }
            None => (None, None, None, None),
        };
        model::MenuFacts {
            side,
            commands: self,
            text: self,
            ctx_path,
            file_target,
            folder_target,
            file_pair,
            exact_first: self.exact_first.clone(),
            text_left: self.text_left.clone(),
            folder_left: self.folder_left.clone(),
        }
    }
}

impl model::CommandFacts for Shell {
    fn usable(&self, id: CommandId) -> bool {
        self.command_usable(id)
    }
    fn binding(&self, id: CommandId) -> Option<&str> {
        let b = self.commands.binding_of(id);
        (!b.is_empty()).then_some(b)
    }
}

impl model::TextProbe for Shell {
    fn side_ok(&self, path: &str) -> bool {
        self.text_side_ok(path)
    }
    fn pair_ok(&self, a: &str, b: &str) -> bool {
        self.text_pair_ok(a, b)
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

/// 菜单卡片与子面板各自的"边框 1 + 内边距 4"。
///
/// 子面板要贴父项行，就得把它自己的这一圈扣掉——两处用的是同一份卡片规格，
/// 所以写成一个常量，改一边不会漏另一边。
const PANEL_INSET: f32 = 5.0;

/// 卡片里每一行**顶端**的纵向偏移（相对卡片外框，不含子面板）。
///
/// 抽成纯函数是因为它有两个消费者：**画行**和**给子面板定位**。
/// 早先这两处各算一遍（绘制累加 `y_cursor`、定位另记 `sub_top`），
/// 于是"哪个父项决定面板位置"与"哪个父项高亮"可以不一致——
/// 2026-11-10 搭档截图就是面板挂到了下一个父项那一行。
///
/// 累加规则（与 `card` 的样式一一对应）：
/// 边框 1 + 上内边距 4 起算；每行 `row_h` 再夹一个项间距 1；
/// 分隔线是"上外边距 2 + 自身 1 + 下外边距 2"，连它前面的项间距一共 6。
fn row_tops(items: &[Entry], row_h: f32) -> Vec<f32> {
    const BORDER_AND_PAD: f32 = 5.0;
    const GAP: f32 = 1.0;
    let mut y = BORDER_AND_PAD;
    let mut out = Vec::with_capacity(items.len());
    for e in items {
        if e.sep {
            y += GAP + 5.0;
        }
        out.push(y);
        y += row_h + GAP;
    }
    out
}

impl Shell {
    /// 上一次右键点中的侧别（状态列右键要沿用它）。
    pub(crate) fn ctx_side(&self) -> Side {
        self.chrome().map(|c| c.ctx_side).unwrap_or(Side::Left)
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
        if let Some(doc) = self.active_doc_mut() {
            doc.view.ctx_row = Some(row);
            doc.chrome.ctx_side = side;
            doc.chrome.ctx_menu = Some(CtxState {
                x,
                y,
                side,
                col,
                text: None,
            });
            // **每次开菜单都从"没有子面板"起步**：二级面板只能由用户点一级菜单展开。
            // 不清的话，上一次展开过的那个父项会被记着，下次右键一出来就自带面板
            // （而且对应的可能已经是另一个行/另一个菜单）——2026-11-09 搭档抓到。
            doc.chrome.ctx_sub = None;
        }
        // 开着的一级菜单要收：两层浮层叠着，点哪一层都别扭。
        self.close_menu();
        cx.notify();
    }

    /// 行内改名框上的右键：开**文本编辑菜单**，不沿用文件夹行菜单。
    ///
    /// 菜单项与键盘快捷键走同一套 TextField 现成动作；菜单开着期间焦点留在改名框。
    pub(crate) fn open_text_ctx_menu(
        &mut self,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        let Some(ed) = self.rename_edit() else {
            return;
        };
        let is_left = ed.is_left;
        let is_file = !ed.is_dir;
        let field = ed.field.clone();
        let has_selection = field.read(cx).has_selection();
        let can_paste = crate::input::clipboard_has_text();
        let can_undo = field.read(cx).can_undo();
        let side = if is_left { Side::Left } else { Side::Right };
        if let Some(doc) = self.active_doc_mut() {
            doc.chrome.ctx_menu = Some(CtxState {
                x,
                y,
                side,
                col: side,
                text: Some(TextMenuFlags {
                    is_file,
                    has_selection,
                    can_paste,
                    can_undo,
                }),
            });
            doc.chrome.ctx_sub = None;
        }
        self.close_menu();
        cx.notify();
    }

    /// 点击行内改名文本菜单的一项：转给改名框（与按键同一条动作），再保持焦点。
    pub(crate) fn text_menu_act(
        &mut self,
        act: TextAct,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = self.rename_edit().map(|e| e.field.clone()) else {
            return;
        };
        let handle = field.read(cx).focus_handle();
        field.update(cx, |f, cx| match act {
            TextAct::Undo => f.menu_undo(cx),
            TextAct::Copy => f.menu_copy(),
            TextAct::Cut => f.menu_cut(cx),
            TextAct::Paste => f.menu_paste(cx),
            TextAct::Delete => f.menu_delete(cx),
            TextAct::SelectAll => f.menu_select_all(false, cx),
            TextAct::SelectAllExt => f.menu_select_all(true, cx),
        });
        window.focus(&handle);
        cx.notify();
    }

    pub(crate) fn close_ctx_menu(&mut self) {
        if let Some(ch) = self.chrome_mut() {
            ch.ctx_menu = None;
            // 收菜单就把子面板一起收：只清 `ctx_menu` 会留下一根"上次展开的是第几项"的尾巴。
            ch.ctx_sub = None;
        }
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
                Act::Text(t) => ("text", t.key().to_string()),
                Act::Reveal => ("reveal", "reveal".to_string()),
                Act::ShellMenu => ("shell_menu", "shell_menu".to_string()),
                Act::CopyName => ("copy_name", "copy_name".to_string()),
                Act::PickFolderLeft => ("pick_folder_left", "pick_folder_left".to_string()),
                Act::PairFolderRight => ("pair_folder_right", "pair_folder_right".to_string()),
                Act::TextHere => ("text_here", "text_here".to_string()),
                Act::PickTextLeft => ("pick_text_left", "pick_text_left".to_string()),
                Act::PairTextWith => ("pair_text_with", "pair_text_with".to_string()),
                Act::ExactHere => ("exact_here", "exact_here".to_string()),
                Act::PickExactFirst => ("pick_exact_first", "pick_exact_first".to_string()),
                Act::PairExact => ("pair_exact", "pair_exact".to_string()),
                Act::ExpandOnly => ("expand", "expand".to_string()),
            };
            serde_json::json!({
                "label": self.label_text(&e.label),
                "kind": kind,
                "target": target,
                "sep": e.sep,
                "arrow": e.arrow || !e.children.is_empty(),
                "usable": e.usable,
                "hint": e.hint,
                "children": e.children.iter().map(|c| {
                    let (ck, ct) = match c.act {
                        Act::Cmd(id) => ("cmd", id.key().to_string()),
                        Act::Text(t) => ("text", t.key().to_string()),
                        Act::PickFolderLeft => ("pick_folder_left", "pick_folder_left".to_string()),
                        Act::PairFolderRight => ("pair_folder_right", "pair_folder_right".to_string()),
                        Act::TextHere => ("text_here", "text_here".to_string()),
                        Act::PickTextLeft => ("pick_text_left", "pick_text_left".to_string()),
                        Act::PairTextWith => ("pair_text_with", "pair_text_with".to_string()),
                        Act::ExactHere => ("exact_here", "exact_here".to_string()),
                        Act::PickExactFirst => ("pick_exact_first", "pick_exact_first".to_string()),
                        Act::PairExact => ("pair_exact", "pair_exact".to_string()),
                        Act::CopyName => ("copy_name", "copy_name".to_string()),
                        Act::ExpandOnly => ("expand", "expand".to_string()),
                        _ => ("note", "note".to_string()),
                    };
                    serde_json::json!({
                        "label": self.label_text(&c.label),
                        "kind": ck,
                        "target": ct,
                        "usable": c.usable,
                        "hint": c.hint,
                    })
                }).collect::<Vec<_>>(),
            })
        };
        let collect = |side: Side| -> Vec<serde_json::Value> {
            entries(self, side).iter().map(one).collect()
        };
        let text_flags = self
            .chrome()
            .and_then(|c| c.ctx_menu)
            .and_then(|s| s.text);
        let text_open = text_flags.is_some();
        serde_json::json!({
            "open": self.chrome().is_some_and(|c| c.ctx_menu.is_some()),
            "text": text_open,
            "text_items": text_flags
                .map(|f| {
                    text_entries(f)
                        .iter()
                        .map(one)
                        .collect::<Vec<serde_json::Value>>()
                })
                .unwrap_or_default(),
            "side": match self.ctx_side() {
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
            "sub_open": self.chrome().and_then(|c| c.ctx_sub),
            "left": collect(Side::Left),
            "right": collect(Side::Right),
        })
    }


    /// 菜单项文字：固定键走 `t`，带参数的走 `m`（规则在模型，语言包由壳层给）。
    fn label_text(&self, label: &Label) -> String {
        model::label_text(label, &self.i18n)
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

    /// 右键点中那一行的身份（`rel_path + 行类别`）。判定在视图模型（M5）。
    pub(crate) fn ctx_row_identity(&self) -> Option<(String, pc_core::RowKind)> {
        self.active_doc()?.ctx_row_identity()
    }

    /// 「选为精确比较的第一项」：只记一笔。
    pub(crate) fn pick_exact_first(&mut self, col: Side, cx: &mut Context<Self>) {
        let Some((path, name)) = self.ctx_file_target(col) else {
            return;
        };
        let action = self.i18n.t(keys::LOG_CTX_EXACT_FIRST).to_string();
        self.log_folder_entry_at(&path, action);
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

    // ------------------------------------------------------------ 第一族：文本比较

    /// 这一侧能不能当文本比较的一侧。
    ///
    /// ⚠ 这一段在 B 里是 `pc_core::text::decide_entry`（内核的"入口判定"），
    /// 这里**不进内核**：判定只有两条——"是不是文件"和"像不像文本"，
    /// 而后者 A 早就有了（`pc_platform::text_probe`，文件夹页双击同一份）。
    /// 为了两条规则把整个 `pc_core::text` 搬来，等于把内核一起搬进门。
    ///
    /// 口径照 B（显式路径）：**扩展名认了就算数**；扩展名不认再嗅探头 8KB 兜底。
    /// 两条都不认 → 不是文本（`bin.dat` 那种含 NUL 的就在这一步被挡掉）。
    fn text_side_ok(&self, path: &str) -> bool {
        let p = std::path::Path::new(path);
        // 目录没有"内容"可比：不给假希望（s80 的 E1）。
        if !p.is_file() {
            return false;
        }
        let name = file_name_of(path);
        let exts = self.settings().text.exts.clone();
        pc_core::text_rules::is_text_ext_allowed(&name, &exts)
            || pc_platform::text_probe::looks_like_text(path)
    }

    /// 这两条路径能不能开一对文本页：两侧都能当文本看，且不是同一个文件。
    ///
    /// 最后那条不是洁癖：跟自己比的结果恒为"完全相同"，开出来只是浪费一次点击
    /// （s80 的 G1 就钉这个）。
    pub(crate) fn text_pair_ok(&self, a: &str, b: &str) -> bool {
        !same_path(a, b) && self.text_side_ok(a) && self.text_side_ok(b)
    }

    /// 「与该行另一侧文件比较」：开一对文本页。
    ///
    /// 处理器里再守一道：菜单时序与键盘都可能绕过"变灰"（与精确比较族同一理由）。
    pub(crate) fn text_here(&mut self, _col: Side, cx: &mut Context<Self>) {
        let Some((a, b)) = self.ctx_file_pair() else {
            return;
        };
        if !self.text_pair_ok(&a, &b) {
            return;
        }
        self.open_text_pair(a, b, cx);
    }

    /// 「选为文本比较左侧」：**只记一笔**。
    ///
    /// 与 `exact_first` / `select_first` **互不相干**：三条线各记各的
    /// （旧栈 2026-10-19 定的，混用会让两族互相覆盖）。
    pub(crate) fn pick_text_left(&mut self, col: Side, cx: &mut Context<Self>) {
        let Some((path, name)) = self.ctx_file_target(col) else {
            return;
        };
        if !self.text_side_ok(&path) {
            return;
        }
        let action = self.i18n.t(keys::LOG_CTX_TEXT_FIRST).to_string();
        self.log_folder_entry_at(&path, action);
        self.text_left = Some((path, name));
        cx.notify();
    }

    /// 「与"XX"进行文本比较」。
    pub(crate) fn pair_text_with(&mut self, col: Side, cx: &mut Context<Self>) {
        let Some((path, _)) = self.ctx_file_target(col) else {
            return;
        };
        let Some((first, _)) = self.text_left.clone() else {
            return;
        };
        if same_path(&first, &path) || !self.text_pair_ok(&first, &path) {
            return;
        }
        self.open_text_pair(first, path, cx);
    }

    /// 开一对文本页。**走生产那条 `open_or_activate`**，不新开第二条路。
    // `open_text_pair` 在 `compare.rs`（会话那一层）：B 原来这里是
    // `open_or_activate(ModuleKind::Text, ..)`，但 A 的 `open_or_activate` 会
    // `set_sides` + `start_scan`，把两个文本文件当目录扫。文本页的两侧就是两个文件，
    // 没有"扫目录"这一步，所以走自己那一条。


    // ------------------------------------------------------------ 第三族：文件夹比较会话

    /// 「选为文件夹比较左侧」：**只记一笔**，不写盘、不开窗、不动表格。
    ///
    /// 用户接下来的动作（把另一个目录拿来比）可能发生在几分钟后、甚至另一个会话里，
    /// 所以记的是**绝对路径**而不是行号。
    pub(crate) fn pick_folder_left(&mut self, col: Side, cx: &mut Context<Self>) {
        let Some((path, name)) = self.ctx_folder_target(col) else {
            return;
        };
        let action = self.i18n.t(keys::LOG_CTX_FOLDER_LEFT).to_string();
        self.log_folder_entry_at(&path, action);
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
        let rules = self.active_doc().map(|d| d.rules().clone());
        self.open_or_activate_ruled(ModuleKind::Folder, left, right, rules, cx);
    }

    // ------------------------------------------------------------ 资源管理器两项

    /// 右键点中的那一行在指定栏上的真实路径（M5：判定在视图模型，这里只转发）。
    fn ctx_target(&self, col: Side) -> Option<(String, bool)> {
        let doc = self.active_doc()?;
        doc.ctx_target(col.idx(), doc.ctx_roots())
    }

    /// 资源管理器两项只要「有路径」。
    fn ctx_path(&self, col: Side) -> Option<String> {
        let doc = self.active_doc()?;
        doc.ctx_path(col.idx(), doc.ctx_roots())
    }

    /// 第三族只认目录；返回 `(绝对路径, 末段名)`。
    fn ctx_folder_target(&self, col: Side) -> Option<(String, String)> {
        let doc = self.active_doc()?;
        doc.ctx_folder_target(col.idx(), doc.ctx_roots())
    }

    /// 第二族只认文件；返回 `(绝对路径, 末段名)`。
    fn ctx_file_target(&self, col: Side) -> Option<(String, String)> {
        let doc = self.active_doc()?;
        doc.ctx_file_target(col.idx(), doc.ctx_roots())
    }

    /// 「与该行另一侧文件比较」的目标：两侧都必须是文件。
    pub(crate) fn ctx_file_pair(&self) -> Option<(String, String)> {
        let doc = self.active_doc()?;
        doc.ctx_file_pair(doc.ctx_roots())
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

    /// 「复制名字」：把点中行在点中侧的真实名字（右名冲突/单侧回落都已解析）写进
    /// **系统文本剪贴板**——不是 `FolderClip`（条目剪贴板）；到任何文本控件 Ctrl+V 即可。
    /// 写不进（系统剪贴板被占）记一行失败日志，不弹窗。
    pub(crate) fn copy_ctx_name(&mut self, col: Side, cx: &mut Context<Self>) {
        let Some(path) = self.ctx_path(col) else {
            return;
        };
        let name = file_name_of(&path);
        if name.is_empty() {
            return;
        }
        if pc_platform::clipboard::write_text(&name) {
            let action = self.i18n.t(keys::LOG_CTX_COPY_NAME).to_string();
            self.log_folder_entry_at(&path, action);
        } else {
            let action = self.i18n.t(keys::LOG_CTX_COPY_NAME_FAILED).to_string();
            self.log_folder_entry_at(&path, action);
        }
        cx.notify();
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
        // 操作对象 = 目标路径；操作方式 = 资源管理器没有打开（失败时带原因）。
        let action = match e {
            OpenError::Gone => self.i18n.t(keys::LOG_EXPLORER_FAILED).to_string(),
            OpenError::Failed(why) => tf!(
                self.i18n,
                keys::ERR_WITH_REL,
                self.i18n.t(keys::LOG_EXPLORER_FAILED),
                why.clone()
            ),
        };
        self.log_folder_entry_at(path, action);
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

    // ---- 行顶端表：子面板要贴的正是父项那一行（2026-11-10 搭档截图） ----

    use super::{row_tops, Entry, Label, PANEL_INSET};

    fn row(label: &'static str) -> Entry {
        Entry::new(Label::Key(label), super::Act::ExpandOnly, true)
    }

    fn separator(label: &'static str) -> Entry {
        Entry::new(Label::Key(label), super::Act::ExpandOnly, true).sep_at(true)
    }

    #[test]
    fn first_row_starts_under_border_and_padding() {
        let items = vec![row("a"), row("b")];
        let tops = row_tops(&items, 20.0);
        // 边框 1 + 上内边距 4。
        assert_eq!(tops[0], 5.0);
        // 每行 20，再加项间距 1。
        assert_eq!(tops[1], 26.0);
    }

    /// **这就是那条 bug 的判据**：面板位置只能来自"当前打开的那一项"。
    ///
    /// 修复前 `sub_top` 是"任何可用父项都记一笔"，于是后一个父项覆盖前一个，
    /// 面板挂到下一行去。这里用"两个父项、开的是第一个"来钉住这个不对称。
    #[test]
    fn only_the_open_parent_decides_the_panel_position() {
        let items = vec![row("文本比较"), row("精确比较"), separator("—"), row("剪切")];
        let tops = row_tops(&items, 20.0);

        // 开第一族：位置就是第一行。
        assert_eq!(tops[0], 5.0);
        // 开第二族：位置是第二行，且**不是**分隔线之后那一行。
        assert_eq!(tops[1], 26.0);
        // 分隔线是"挂在第 3 项头顶"的：它自己占 5（上外边距 2 + 线 1 + 下外边距 2）
        // 再加一个项间距 1，所以第 3 项从 47 + 6 = 53 起，第 4 项再 +21。
        assert_eq!(tops[2], 53.0);
        assert_eq!(tops[3], 74.0);
    }

    #[test]
    fn separators_push_the_following_rows_down() {
        let without = row_tops(&[row("a"), row("b")], 20.0);
        let with = row_tops(&[row("a"), separator("—"), row("b")], 20.0);
        assert_eq!(without[1], 26.0);
        // 被分隔线"顶"下去的那一项，正好多让出 6。
        assert_eq!(with[1] - without[1], 6.0);
        // 分隔线自身也是一个条目（它仍然有一行），后面的行照常 +21。
        assert_eq!(with[2], 53.0);
    }

    /// 面板自己还有"边框 1 + 内边距 4"，所以 `mt` 要扣掉它，子项才和父项同一行。
    #[test]
    fn panel_inset_is_border_plus_padding() {
        assert_eq!(PANEL_INSET, 5.0);
        let tops = row_tops(&[row("a")], 20.0);
        // 第一行时 `mt` 会被夹到 0（`5 - 5`），面板外框正好落在卡片外框处。
        assert_eq!((tops[0] - PANEL_INSET).max(0.0), 0.0);
    }
}

#[cfg(test)]
mod text_menu_tests {
    use super::{text_menu_items, TextAct, TextMenuFlags};

    fn flags(is_file: bool, has_selection: bool, can_paste: bool) -> TextMenuFlags {
        TextMenuFlags {
            is_file,
            has_selection,
            can_paste,
            can_undo: true,
        }
    }

    #[test]
    fn no_selection_shows_only_paste_select_all_and_file_extra() {
        let file_items = text_menu_items(flags(true, false, true));
        assert_eq!(
            file_items.iter().map(|i| i.act).collect::<Vec<_>>(),
            vec![
                TextAct::Undo,
                TextAct::Paste,
                TextAct::SelectAll,
                TextAct::SelectAllExt
            ],
            "未选中文本时不出现复制/剪切/删除；撤销常显"
        );
        assert_eq!(
            file_items.iter().map(|i| i.hint).collect::<Vec<_>>(),
            vec![Some("Ctrl+Z"), Some("Ctrl+V"), Some("Ctrl+A"), None]
        );
        assert!(file_items.iter().all(|i| i.usable));

        let dir_items = text_menu_items(flags(false, false, true));
        assert_eq!(
            dir_items.iter().map(|i| i.act).collect::<Vec<_>>(),
            vec![TextAct::Undo, TextAct::Paste, TextAct::SelectAll],
            "文件夹名不出现全选-含扩展名"
        );
    }

    #[test]
    fn selection_adds_copy_cut_delete_in_order() {
        let items = text_menu_items(flags(true, true, true));
        assert_eq!(
            items.iter().map(|i| i.act).collect::<Vec<_>>(),
            vec![
                TextAct::Undo,
                TextAct::Copy,
                TextAct::Cut,
                TextAct::Paste,
                TextAct::Delete,
                TextAct::SelectAll,
                TextAct::SelectAllExt,
            ]
        );
        assert_eq!(
            items.iter().map(|i| i.hint).collect::<Vec<_>>(),
            vec![
                Some("Ctrl+Z"),
                Some("Ctrl+C"),
                Some("Ctrl+X"),
                Some("Ctrl+V"),
                Some("Delete"),
                Some("Ctrl+A"),
                None,
            ]
        );
    }

    #[test]
    fn paste_always_listed_but_disabled_without_clipboard_text() {
        let no_sel = text_menu_items(flags(true, false, false));
        assert_eq!(
            no_sel.iter().map(|i| i.act).collect::<Vec<_>>(),
            vec![
                TextAct::Undo,
                TextAct::Paste,
                TextAct::SelectAll,
                TextAct::SelectAllExt
            ]
        );
        let paste = no_sel.iter().find(|i| i.act == TextAct::Paste).unwrap();
        assert!(!paste.usable, "剪贴板无文本时粘贴置灰不可点");
        assert!(no_sel
            .iter()
            .filter(|i| i.act != TextAct::Paste)
            .all(|i| i.usable));

        let with_sel = text_menu_items(flags(false, true, false));
        assert_eq!(
            with_sel.iter().map(|i| i.act).collect::<Vec<_>>(),
            vec![
                TextAct::Undo,
                TextAct::Copy,
                TextAct::Cut,
                TextAct::Paste,
                TextAct::Delete,
                TextAct::SelectAll,
            ]
        );
        let paste = with_sel.iter().find(|i| i.act == TextAct::Paste).unwrap();
        assert!(!paste.usable);
    }

    #[test]
    fn undo_item_is_disabled_when_history_is_empty() {
        let mut f = flags(true, false, true);
        f.can_undo = false;
        let items = text_menu_items(f);
        let undo = items.iter().find(|i| i.act == TextAct::Undo).unwrap();
        assert!(!undo.usable, "没有可撤销步骤时撤销置灰");
        assert_eq!(undo.hint, Some("Ctrl+Z"));
        assert!(undo.label == pc_core::lang::keys::CMD_TEXT_UNDO);
    }
}
