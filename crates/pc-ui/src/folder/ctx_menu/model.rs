//! 右键菜单条目模型（M6）：纯构造，吃事实快照不吃 `&Shell`。
//!
//! 移进来的只有「条目列表 + 可用性 + 标签 + 分隔 + 提示键」的**纯构造**；
//! 动作执行（开窗、写日志、开资源管理器）、语言包文字渲染与面板绘制仍在父模块/渲染侧。
//!
//! 快照 [`MenuFacts`] 由 Shell 从当前状态取好：
//! - 可用性 / 生效绑定走 [`CommandFacts`]（命令表 + 当前上下文）；
//! - 文本探测走 [`TextProbe`]（读盘嗅探由 Shell/平台提供）；
//! - 目标解析（点中栏路径、文件/目录目标、两侧文件对）与三族记住的"左侧"是纯数据。

use pc_core::command::CommandId;
use pc_core::lang::keys;

use crate::compare::Side;

use super::{Act, Entry, Label};

/// 命令事实：某个命令此刻能不能点、生效绑定是什么。
pub(crate) trait CommandFacts {
    fn usable(&self, id: CommandId) -> bool;
    /// 生效绑定（空串/无 = 没绑键，不画提示）。
    fn binding(&self, id: CommandId) -> Option<&str>;
}

/// 文本探测事实：「这一侧能不能当文本看」「两条路径能不能开一对文本页」。
pub(crate) trait TextProbe {
    fn side_ok(&self, path: &str) -> bool;
    fn pair_ok(&self, a: &str, b: &str) -> bool;
}

/// 生成菜单条目所需的事实快照（按菜单那一侧取好）。
pub(crate) struct MenuFacts<'a> {
    /// 动作方向那一侧（复制族按它只露一项）。
    pub side: Side,
    pub commands: &'a dyn CommandFacts,
    pub text: &'a dyn TextProbe,
    /// 点中那一栏的路径（资源管理器两项「有目标」判据）。
    pub ctx_path: Option<String>,
    /// 点中那一栏的文件目标 `(绝对路径, 末段名)`（仅文件）。
    pub file_target: Option<(String, String)>,
    /// 点中那一栏的目录目标 `(绝对路径, 末段名)`（仅目录）。
    pub folder_target: Option<(String, String)>,
    /// 这一行两侧的文件对（两侧都必须是文件）。
    pub file_pair: Option<(String, String)>,
    /// 已记住的「精确比较第一项」/「文本比较左侧」/「文件夹比较左侧」。
    pub exact_first: Option<(String, String)>,
    pub text_left: Option<(String, String)>,
    pub folder_left: Option<(String, String)>,
}

/// 路径的末段名（「与"XX"精确比较」的标题要用）。
pub(super) fn file_name_of(path: &str) -> String {
    path.trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .to_string()
}

/// 两条路径是不是**同一个**（大小写与分隔符都归一）。
///
/// 只用来挡"自己跟自己比"：所以要求**双向包含**，不是单向。
pub(super) fn same_path(a: &str, b: &str) -> bool {
    pc_core::path_covers(a, b) && pc_core::path_covers(b, a)
}

/// 两个目录路径是否有父子（含相同）包含关系：上级包含下级时一侧内容全在另一侧里，
/// 「独有」没有意义，两个根嵌套还会踩删除根守卫。
pub(super) fn overlaps(a: &str, b: &str) -> bool {
    pc_core::path_covers(a, b) || pc_core::path_covers(b, a)
}

/// 菜单项文字：固定键走 `t`，带参数的走 `m`（句子在语言包，名字是数据）。
pub(super) fn label_text(label: &Label, i18n: &crate::I18n) -> String {
    match label {
        Label::Key(k) => i18n.t(k).to_string(),
        Label::Args(msg) => i18n.m(msg),
    }
}

/// 菜单内容（纯构造；`facts` 只读）。
pub(crate) fn entries(facts: &MenuFacts<'_>) -> Vec<Entry> {
    let to_right = facts.side == Side::Left;
    let mut v = Vec::with_capacity(24);

    // ---- 三族比较入口：同属"对这一行做比较"一组，**彼此之间不画分隔符** ----
    v.push(text_entry(facts));
    v.push(exact_entry(facts));
    v.push(folder_session_entry(facts));

    // ---- 选择族：算法选择（候选 = 整棵树 ∩ 视图过滤器），本侧较新 / 独有 / 所有 ----
    for (label, cmd, first) in [
        (keys::CTX_SELECT_NEWER, CommandId::SelectNewer, true),
        (keys::CTX_SELECT_UNIQUE, CommandId::SelectUnique, false),
        (keys::CTX_SELECT_ALL, CommandId::SelectAll, false),
    ] {
        v.push(
            Entry::new(Label::Key(label), Act::Cmd(cmd), facts.commands.usable(cmd)).sep_at(first),
        );
    }

    // ---- 复制族：**按点中侧只露一项**，三项一组 ----
    let copy_cmd = if to_right {
        CommandId::CopyToRight
    } else {
        CommandId::CopyToLeft
    };
    v.push(
        Entry::new(
            Label::Key(if to_right {
                keys::CMD_COPY_TO_RIGHT
            } else {
                keys::CMD_COPY_TO_LEFT
            }),
            Act::Cmd(copy_cmd),
            facts.commands.usable(copy_cmd),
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
            facts.commands.usable(cmd),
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
            Entry::new(Label::Key(label), Act::Cmd(cmd), facts.commands.usable(cmd)).sep_at(first),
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
            Entry::new(Label::Key(label), Act::Cmd(cmd), facts.commands.usable(cmd)).sep_at(first),
        );
    }

    // ---- 复制名字 + 资源管理器两项（不复刻系统菜单，请系统自己来） ----
    let has_target = facts.ctx_path.is_some();
    let has_name = facts
        .ctx_path
        .as_deref()
        .is_some_and(|p| !file_name_of(p).is_empty());
    v.push(
        Entry::new(Label::Key(keys::CTX_COPY_NAME), Act::CopyName, has_name).sep_at(true),
    );
    v.push(Entry::new(Label::Key(keys::CTX_EXPLORER), Act::Reveal, has_target));
    v.push(Entry::new(
        Label::Key(keys::CTX_EXPLORER_MENU),
        Act::ShellMenu,
        has_target,
    ));

    fill_hints(facts, &mut v);
    v
}

/// 从当前命令表**现查**生效绑定填进右键项（改键后重新打开即跟随；空不填）。
fn fill_hints(facts: &MenuFacts<'_>, items: &mut [Entry]) {
    for e in items.iter_mut() {
        if let Act::Cmd(id) = e.act {
            if let Some(b) = facts.commands.binding(id) {
                if !b.is_empty() {
                    e.hint = Some(b.to_string());
                }
            }
        }
        fill_hints(facts, &mut e.children);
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
fn exact_entry(f: &MenuFacts<'_>) -> Entry {
    let picked = f.file_target.as_ref();
    let pair = f.file_pair.as_ref();
    let can_pick = picked.is_some();
    // 第二项：要第一项、要当前是文件、且不是同一个文件。
    let can_with = match (&f.exact_first, picked) {
        (Some((first, _)), Some((path, _))) => !same_path(first, path),
        _ => false,
    };
    let name = f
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
        hint: None,
    }
}

/// 第一族：「文本比较 ▸」。
///
/// 口径（04-§5.2.1 + 旧栈 `UpdateTextCompareItems`）：
///
/// - 三项都要"**这一侧能当文本看**"：不是文件、或内容像二进制，三项全灰；
/// - 「与该行另一侧文件比较」更严：**两侧都得像文本**才算可用；
/// - 「与"XX"…」还要：选过第一项、不是同一个文件、**第一项现在读起来也是文本**
///   （选完之后文件可能被换成二进制了）；
/// - 菜单亮着 ⇔ 点下去能开：可用性与处理器共用 `decide_entry(.., explicit=true)`。
fn text_entry(f: &MenuFacts<'_>) -> Entry {
    let picked = f.file_target.as_ref();
    let pair = f.file_pair.as_ref();

    let can_here = pair
        .map(|(a, b)| f.text.pair_ok(a, b))
        .unwrap_or(false);
    let can_pick = picked
        .map(|(p, _)| f.text.side_ok(p))
        .unwrap_or(false);
    let can_with = match (&f.text_left, picked) {
        (Some((first, _)), Some((path, _))) => {
            !same_path(first, path) && f.text.pair_ok(first, path)
        }
        _ => false,
    };
    let name = f
        .text_left
        .as_ref()
        .map(|(_, n)| n.clone())
        .unwrap_or_default();

    let children = vec![
        Entry::new(
            Label::Key(keys::CTX_TEXT_WITH_OTHER),
            Act::TextHere,
            can_here,
        ),
        Entry::new(
            Label::Key(keys::CTX_TEXT_PICK_LEFT),
            Act::PickTextLeft,
            can_pick,
        ),
        Entry::new(
            Label::Args(pc_core::Msg::new(keys::CTX_TEXT_WITH).with(name)),
            Act::PairTextWith,
            can_with,
        ),
    ];
    let usable = children.iter().any(|c| c.usable);

    Entry {
        label: Label::Key(keys::CTX_TEXT_COMPARE),
        act: Act::ExpandOnly,
        usable,
        sep: false,
        children,
        arrow: true,
        hint: None,
    }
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
fn folder_session_entry(f: &MenuFacts<'_>) -> Entry {
    let picked = f.folder_target.as_ref();
    let can_pick = picked.is_some();
    // 子菜单第二项：要有左侧、当前行是目录、且两个不是父子。
    let pair = match (&f.folder_left, picked) {
        (Some((left, _)), Some((right, _))) => !overlaps(left, right),
        _ => false,
    };
    let name = f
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
            Label::Args(pc_core::Msg::new(keys::CTX_PAIR_WITH_FOLDER).with(name)),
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
        hint: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compare::Side;

    struct Cmds {
        usable: Vec<(CommandId, bool)>,
        bind: Vec<(CommandId, &'static str)>,
    }
    impl Cmds {
        fn all_usable(bind: &[(CommandId, &'static str)]) -> Self {
            Self {
                usable: Vec::new(),
                bind: bind.to_vec(),
            }
        }
    }
    impl CommandFacts for Cmds {
        fn usable(&self, id: CommandId) -> bool {
            self.usable
                .iter()
                .find(|(c, _)| *c == id)
                .map(|(_, u)| *u)
                .unwrap_or(true)
        }
        fn binding(&self, id: CommandId) -> Option<&str> {
            self.bind
                .iter()
                .find(|(c, _)| *c == id)
                .map(|(_, b)| *b)
        }
    }

    struct Probe {
        text_files: Vec<&'static str>,
        pairs_ok: Vec<(&'static str, &'static str)>,
    }
    impl TextProbe for Probe {
        fn side_ok(&self, path: &str) -> bool {
            self.text_files.contains(&path)
        }
        fn pair_ok(&self, a: &str, b: &str) -> bool {
            self.pairs_ok
                .iter()
                .any(|(x, y)| (*x == a && *y == b) || (*x == b && *y == a))
        }
    }

    fn facts<'a>(cmds: &'a Cmds, probe: &'a Probe) -> MenuFacts<'a> {
        MenuFacts {
            side: Side::Left,
            commands: cmds,
            text: probe,
            ctx_path: None,
            file_target: None,
            folder_target: None,
            file_pair: None,
            exact_first: None,
            text_left: None,
            folder_left: None,
        }
    }

    fn find<'a>(items: &'a [Entry], act: impl Fn(&Act) -> bool) -> &'a Entry {
        items.iter().find(|e| act(&e.act)).expect("应存在该菜单项")
    }

    fn is_cmd(target: CommandId) -> impl Fn(&Act) -> bool {
        move |a| matches!(a, Act::Cmd(c) if *c == target)
    }

    #[test]
    fn m6_no_target_disables_entry_groups_and_explorer() {
        let cmds = Cmds::all_usable(&[]);
        let probe = Probe {
            text_files: vec![],
            pairs_ok: vec![],
        };
        let f = facts(&cmds, &probe);
        let items = entries(&f);
        // 三族父项全灰（没有目标）
        assert!(items
            .iter()
            .filter(|e| matches!(e.act, Act::ExpandOnly))
            .all(|e| !e.usable));
        // 复制名字与资源管理器两项灰（没有目标就没有名字可抄）
        assert!(!find(&items, |a| matches!(a, Act::CopyName)).usable);
        assert!(!find(&items, |a| matches!(a, Act::Reveal)).usable);
        assert!(!find(&items, |a| matches!(a, Act::ShellMenu)).usable);
        // 没有给任何 bind → 所有命令项没有 hint
        assert!(items.iter().all(|e| e.hint.is_none()));
    }

    #[test]
    fn m6_file_targets_drive_text_and_exact_groups() {
        let cmds = Cmds::all_usable(&[(CommandId::CopyItems, "Ctrl+C")]);
        let probe = Probe {
            text_files: vec!["L/a.txt", "R/a.txt", "L/b.txt"],
            pairs_ok: vec![("L/a.txt", "R/a.txt"), ("L/b.txt", "L/a.txt")],
        };
        let mut f = facts(&cmds, &probe);
        f.ctx_path = Some("L/a.txt".into());
        f.file_target = Some(("L/a.txt".into(), "a.txt".into()));
        f.file_pair = Some(("L/a.txt".into(), "R/a.txt".into()));
        let items = entries(&f);
        // 有目标 → 「复制名字」可点
        assert!(find(&items, |a| matches!(a, Act::CopyName)).usable);
        // 文本族：三项都可点（pair 可开、单侧是文本、第一项未设时 pair_with 灰）
        let text = items
            .iter()
            .find(|e| e.children.iter().any(|c| matches!(c.act, Act::TextHere)))
            .unwrap();
        assert!(text.usable);
        assert!(text.children[0].usable, "两侧都像文本 → 可直接比");
        assert!(text.children[1].usable, "这一侧是文本 → 可设第一项");
        assert!(!text.children[2].usable, "没设过第一项 → 与 XX 比灰");
        // 精确族：pair 可点、可设第一项
        let exact = items
            .iter()
            .find(|e| e.children.iter().any(|c| matches!(c.act, Act::ExactHere)))
            .unwrap();
        assert!(exact.children[0].usable);
        assert!(exact.children[1].usable);
        assert!(!exact.children[2].usable);

        // 设过第一项且不同文件 → 「与 XX 比」可点；同一文件 → 灰。
        f.exact_first = Some(("L/a.txt".into(), "a.txt".into()));
        f.text_left = Some(("L/b.txt".into(), "b.txt".into()));
        let items = entries(&f);
        let exact = items
            .iter()
            .find(|e| e.children.iter().any(|c| matches!(c.act, Act::ExactHere)))
            .unwrap();
        assert!(!exact.children[2].usable, "同一文件不跟自己比");
        let text = items
            .iter()
            .find(|e| e.children.iter().any(|c| matches!(c.act, Act::TextHere)))
            .unwrap();
        assert!(text.children[2].usable, "第一项是文本且不是同一文件");
        // 绑定提示现查填入（含子项）
        assert_eq!(find(&items, is_cmd(CommandId::CopyItems)).hint.as_deref(), Some("Ctrl+C"));
        assert!(find(&items, is_cmd(CommandId::CutItems)).hint.is_none());
    }

    #[test]
    fn m6_folder_targets_and_copy_direction() {
        let cmds = Cmds::all_usable(&[]);
        let probe = Probe {
            text_files: vec![],
            pairs_ok: vec![],
        };
        let mut f = facts(&cmds, &probe);
        f.ctx_path = Some("L/dir1".into());
        f.folder_target = Some(("L/dir1".into(), "dir1".into()));
        let items = entries(&f);
        let folder = items
            .iter()
            .find(|e| e.children.iter().any(|c| matches!(c.act, Act::PickFolderLeft)))
            .unwrap();
        assert!(folder.usable);
        assert!(folder.children[0].usable);
        assert!(!folder.children[1].usable, "没有左侧 → 与 XX 比灰");
        // 左侧 = 父目录（包含关系）→ 不许比；无关目录 → 可点。
        f.folder_left = Some(("L".into(), "L".into()));
        let items = entries(&f);
        let folder = items
            .iter()
            .find(|e| e.children.iter().any(|c| matches!(c.act, Act::PickFolderLeft)))
            .unwrap();
        assert!(!folder.children[1].usable, "父子目录不许比");
        f.folder_left = Some(("L/other".into(), "other".into()));
        let items = entries(&f);
        let folder = items
            .iter()
            .find(|e| e.children.iter().any(|c| matches!(c.act, Act::PickFolderLeft)))
            .unwrap();
        assert!(folder.children[1].usable);

        // 复制族按点中侧只露一项（左 → CopyToRight；右 → CopyToLeft）。
        f.side = Side::Left;
        let items = entries(&f);
        assert!(items.iter().any(|e| matches!(e.act, Act::Cmd(CommandId::CopyToRight))));
        assert!(!items.iter().any(|e| matches!(e.act, Act::Cmd(CommandId::CopyToLeft))));
        f.side = Side::Right;
        let items = entries(&f);
        assert!(items.iter().any(|e| matches!(e.act, Act::Cmd(CommandId::CopyToLeft))));
        assert!(!items.iter().any(|e| matches!(e.act, Act::Cmd(CommandId::CopyToRight))));
    }
}
