//! 无障碍节点树。**只留结构，没有平台对接**。
//!
//! ⚠ 事实先记下来：gpui 0.2.2 **没有** accesskit / AccessibilityNode 这类接口
//! （全仓 grep 命中 0）。所以这一层在当前框架下只能自己维护一棵树，
//! 靠 dump 证明"位留了、形状对"，真正接到系统读屏（UIA / MSAA）要等框架支持
//! 或自己写 COM 实现——那是 M6 的事，M1 只保证**数据形状先定下来**。
//!
//! 三条设计约束，都是为了"将来接平台时不用重构"：
//!
//! 1. **节点按 id 标识**，不靠索引。索引会随界面增删漂移，读屏软件记的是 id。
//! 2. **名称走键表**（`name_key`），不存句子——与 `docs/CONVENTIONS.md` 一致，
//!    无障碍名称也是"用户可见文案"，同样要多语言。
//! 3. **状态单独一个结构**，不散在字段里：`focusable` / `focused` / `disabled` /
//!    `expanded` 这四个是 UIA 的最小公共集，多一个都要有对应的平台映射。

/// 无障碍角色。取 UIA 的常用子集。
///
/// 不照抄 UIA 的 40 多个角色：现在只有空窗口，列一堆用不上的名字
/// 就是旧栈"54 个令牌、0 个消费者"的老路。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessRole {
    /// 窗口本身（读屏软件进入的根）
    Window,
    /// 分组容器（面板、工具条）
    Group,
    /// 一段静态文字
    Text,
    /// 可点击的按钮
    Button,
    /// 列表容器
    List,
    /// 列表里的一项
    ListItem,
}

impl AccessRole {
    pub const ALL: [AccessRole; 6] = [
        AccessRole::Window,
        AccessRole::Group,
        AccessRole::Text,
        AccessRole::Button,
        AccessRole::List,
        AccessRole::ListItem,
    ];

    /// 稳定键名。dump 与将来的 UIA 映射都靠它。
    pub const fn key(self) -> &'static str {
        match self {
            Self::Window => "window",
            Self::Group => "group",
            Self::Text => "text",
            Self::Button => "button",
            Self::List => "list",
            Self::ListItem => "list_item",
        }
    }
}

/// 节点的状态位。默认全假 = 静态展示节点。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccessState {
    /// 能否获得键盘焦点（决定它是否进焦点顺序）
    pub focusable: bool,
    /// 当前是否持有焦点
    pub focused: bool,
    /// 是否禁用（读屏会播报"不可用"）
    pub disabled: bool,
    /// 展开状态；`None` = 这个节点没有展开语义
    pub expanded: Option<bool>,
}

impl AccessState {
    /// 可聚焦且当前未聚焦——按钮的常见初值。
    pub const fn focusable() -> Self {
        Self {
            focusable: true,
            focused: false,
            disabled: false,
            expanded: None,
        }
    }
}

/// 一个无障碍节点。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessNode {
    /// 稳定 id（如 `shell.title`）。读屏软件靠它跟踪同一个控件。
    pub id: &'static str,
    /// 名称的键名。`None` = 纯容器，不播报。
    pub name_key: Option<&'static str>,
    pub role: AccessRole,
    pub state: AccessState,
    pub children: Vec<AccessNode>,
}

impl AccessNode {
    pub fn new(id: &'static str, role: AccessRole) -> Self {
        Self {
            id,
            name_key: None,
            role,
            state: AccessState::default(),
            children: Vec::new(),
        }
    }

    pub fn with_name(mut self, name_key: &'static str) -> Self {
        self.name_key = Some(name_key);
        self
    }

    pub fn with_state(mut self, state: AccessState) -> Self {
        self.state = state;
        self
    }

    pub fn child(mut self, child: AccessNode) -> Self {
        self.children.push(child);
        self
    }

    /// 含自己。
    pub fn node_count(&self) -> usize {
        1 + self.children.iter().map(Self::node_count).sum::<usize>()
    }

    /// 焦点顺序：**深度优先、按子节点登记顺序**。
    ///
    /// 为什么不让调用方自己遍历：焦点顺序必须唯一且稳定，
    /// 两处各排一次就会不一致（Tab 顺序与读屏顺序不同是最典型的无障碍缺陷）。
    pub fn collect_focus_order(&self, out: &mut Vec<&'static str>) {
        if self.state.focusable {
            out.push(self.id);
        }
        for c in &self.children {
            c.collect_focus_order(out);
        }
    }
}

/// 整棵无障碍树。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessTree {
    pub root: AccessNode,
}

impl AccessTree {
    pub fn new(root: AccessNode) -> Self {
        Self { root }
    }

    pub fn node_count(&self) -> usize {
        self.root.node_count()
    }

    pub fn focus_order(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        self.root.collect_focus_order(&mut out);
        out
    }

    /// 按角色统计节点数。dump 用它证明"树真的搭起来了"，而不是只报个总数。
    pub fn role_counts(&self) -> Vec<(&'static str, usize)> {
        let mut counts = std::collections::BTreeMap::new();
        fn walk(n: &AccessNode, c: &mut std::collections::BTreeMap<&'static str, usize>) {
            *c.entry(n.role.key()).or_insert(0) += 1;
            for ch in &n.children {
                walk(ch, c);
            }
        }
        walk(&self.root, &mut counts);
        counts.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> AccessTree {
        AccessTree::new(
            AccessNode::new("shell", AccessRole::Window)
                .with_name("app.title")
                .child(AccessNode::new("shell.title", AccessRole::Text).with_name("app.title"))
                .child(
                    AccessNode::new("shell.commands", AccessRole::List)
                        .with_name("cmd.title")
                        .child(
                            AccessNode::new("shell.commands.0", AccessRole::Button)
                                .with_name("cmd.toggle_theme")
                                .with_state(AccessState::focusable()),
                        )
                        .child(
                            AccessNode::new("shell.commands.1", AccessRole::Button)
                                .with_name("cmd.toggle_language")
                                .with_state(AccessState::focusable()),
                        ),
                ),
        )
    }

    #[test]
    fn counts_nodes_and_roles() {
        let t = tree();
        assert_eq!(t.node_count(), 5);
        let roles = t.role_counts();
        assert!(roles.contains(&("window", 1)));
        assert!(roles.contains(&("button", 2)));
        assert!(roles.contains(&("list", 1)));
        assert!(roles.contains(&("text", 1)));
    }

    #[test]
    fn focus_order_is_dfs_and_only_focusable() {
        // 只有两个按钮可聚焦；窗口与文字节点不该进焦点顺序。
        assert_eq!(
            tree().focus_order(),
            vec!["shell.commands.0", "shell.commands.1"]
        );
    }

    #[test]
    fn ids_are_unique() {
        // 读屏软件靠 id 跟踪控件，重复 id 会让焦点跳到错误位置。
        fn walk(n: &AccessNode, seen: &mut std::collections::BTreeSet<&'static str>) {
            assert!(seen.insert(n.id), "无障碍节点 id 重复：{}", n.id);
            for c in &n.children {
                walk(c, seen);
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        walk(&tree().root, &mut seen);
    }

    #[test]
    fn role_keys_are_ascii() {
        for r in AccessRole::ALL {
            assert!(r.key().is_ascii());
        }
    }
}
