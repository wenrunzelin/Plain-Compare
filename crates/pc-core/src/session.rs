//! 会话栈。
//!
//! Shell 持有的不是一张平表，而是一个**栈 + 固定基座**：
//!
//! ```text
//!   ┌──────────┐
//!   │  会话 S3  │ ← 栈顶 = 活动会话
//!   │  会话 S2  │
//!   ├──────────┤
//!   │ 主页 HOME │ ← 固定基座，永不弹出
//!   └──────────┘
//! ```
//!
//! 三条规矩，每条都对应一个具体的坏结果：
//!
//! 1. **主页有且只有一个，不参与进出栈。** 若它也能被关掉，用户关完最后一个
//!    会话就没有落脚点了——程序只剩一片空白，连"再开一个"的入口都没有。
//! 2. **出栈有两种去向，语义必须分开**：关闭销毁 vs 分离到别的窗口。
//!    混成一个"关闭"，用户会以为窗口一分离内容就丢了，不敢用。
//! 3. **栈顶才是活动会话。** 激活栈中间的某个会话 = 把它移到栈顶（最近使用优先），
//!    而不是"跳过去但栈不变"——那样会留下一个再也回不去的中间态。
//!
//! 本文件是**纯数据**：不碰 gpui、不碰文件、不碰命令模块。
//! 「改状态」与「通知命令模块」故意分开——前者能单测，后者要 App。

use crate::command::{ModuleKind, SCOPE_ROOT, Scope, SessionId};

/// 主页的固定标识。
///
/// 永远在栈底，不参与进出栈。不可能是正常分配的号——`next` 从 1 起。
pub const HOME: SessionId = SessionId(0);

/// 一个会话在 Shell 眼里的样子。
///
/// 会话自己还有更多状态（比较的两侧、当前档位…），那些是它自己的事，
/// Shell 只关心"它是谁、在哪个模块"。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionEntry {
    pub id: SessionId,
    pub module: ModuleKind,
}

/// 一次会话变更——告诉调用方该向命令模块登记或撤销什么。
///
/// 空态模块不产生 `Registered`：根上下文恒生效，不需要登记。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionChange {
    /// 新会话带着某个模块作用域登记。
    Registered { id: SessionId, scope: Scope },
    /// 模块切换：先撤 `from`、再登 `to`（顺序反了会有一瞬间两个模块都活着）。
    Moved {
        id: SessionId,
        from: Scope,
        to: Scope,
    },
    /// 本窗口不再拥有这个会话（关闭销毁，或分离出去）。
    ///
    /// 两种情况在命令模块侧要做的动作一样：把它的登记清干净。
    /// 区别在于会话本身还在不在——那是 Shell 与目标窗口的事，与命令模块无关。
    Forgotten { id: SessionId },
}

impl SessionChange {
    /// 若 `from` 是根上下文则不必撤销（它恒存在）。
    pub fn scope_to_release(&self) -> Option<Scope> {
        match self {
            Self::Moved { from, .. } if *from != SCOPE_ROOT => Some(*from),
            _ => None,
        }
    }

    /// 需要登记的作用域。
    pub fn scope_to_claim(&self) -> Option<Scope> {
        match self {
            Self::Registered { scope, .. } | Self::Moved { to: scope, .. }
                if *scope != SCOPE_ROOT =>
            {
                Some(*scope)
            }
            _ => None,
        }
    }
}

/// 会话栈。
#[derive(Debug, Default)]
pub struct SessionTable {
    /// 标签顺序（不含主页）。**只表示显示顺序，不表示"谁在前谁活动"**。
    ///
    /// 这两件事必须分开：合成"栈顶=活动"会带来两个后果——
    /// 用户点几次标签后顺序一直在变，记不住自己在哪条；拖拽只能从非活动标签
    /// 拖到活动标签（反过来目标被"激活"顶走了）。
    stack: Vec<SessionEntry>,
    /// 当前活动会话。`None` = 停在主页。
    active: Option<SessionId>,
    next: u64,
}

impl SessionTable {
    pub fn new() -> Self {
        Self {
            stack: Vec::new(),
            active: None,
            next: 1,
        }
    }

    /// 栈内会话（不含主页），由底到顶。
    pub fn stack(&self) -> &[SessionEntry] {
        &self.stack
    }

    /// 当前活动会话：栈顶；空栈则主页。
    ///
    /// 返回值恒有效——这样界面不必处理"没有任何活动会话"这种状态，
    /// 那种状态只会让每处调用都要写一层 None 分支。
    pub fn active(&self) -> SessionId {
        self.active
            .filter(|id| self.stack.iter().any(|e| e.id == *id))
            .unwrap_or(HOME)
    }

    /// 活动会话的模块；停在主页时是空态。
    pub fn active_module(&self) -> ModuleKind {
        self.stack
            .iter()
            .find(|e| e.id == self.active())
            .map(|e| e.module)
            .unwrap_or(ModuleKind::Empty)
    }

    /// 活动会话的条目；停在主页时 `None`（主页不是会话）。
    pub fn active_entry(&self) -> Option<SessionEntry> {
        self.stack.iter().find(|e| e.id == self.active()).copied()
    }

    /// 是否停在主页（栈空）。
    pub fn at_home(&self) -> bool {
        self.stack.is_empty()
    }

    /// 栈里有没有会话（主页不算）。
    ///
    /// clippy 的 `len_without_is_empty`：有 `len` 就该有它，
    /// 否则每个调用点都要写 `len() == 0`，读起来还得想一下。
    pub fn is_empty(&self) -> bool {
        self.stack.is_empty()
    }

    pub fn len(&self) -> usize {
        self.stack.len()
    }

    /// 进栈：新建会话并成为活动会话。
    ///
    /// 会话号**只增不复用**：复用的号出现在日志与 crash 报告里会指向两个不同的会话，
    /// 排障时最容易被误导。
    pub fn push(&mut self, module: ModuleKind) -> (SessionId, Option<SessionChange>) {
        let id = SessionId(self.next);
        self.next += 1;
        self.stack.push(SessionEntry { id, module });
        self.active = Some(id);

        let change = (module != ModuleKind::Empty).then(|| SessionChange::Registered {
            id,
            scope: module.scope(),
        });
        (id, change)
    }

    /// 出栈：弹出栈顶并销毁。
    ///
    /// 只弹栈顶是刻意的——栈语义下"关掉中间那个"没有意义，
    /// 想关别的先激活它（激活即移到栈顶）。
    pub fn pop(&mut self) -> Option<(SessionId, SessionChange)> {
        // "弹出"现在是"关掉当前活动会话"：活动会话可能在标签栏中间，
        // 从末尾弹出会关错人（这就是"点几次标签后搞不清目标"的一半来源）。
        let id = self.active?;
        let change = self.close(id)?;
        Some((id, change))
    }

    /// 关闭指定会话（销毁）。主页永远关不掉。
    ///
    /// 与 `pop` 的区别：这个可以关栈中间的会话，`pop` 只动栈顶。
    pub fn close(&mut self, id: SessionId) -> Option<SessionChange> {
        if id == HOME {
            // 主页是基座，不是会话。返回 None 让调用方知道"什么也没发生"。
            return None;
        }
        let pos = self.stack.iter().position(|e| e.id == id)?;
        self.stack.remove(pos);
        if self.active == Some(id) {
            // 活动会话被关掉：接替它的是**左邻居**（关完还在原地附近，不乱跳）。
            self.active = pos
                .checked_sub(1)
                .and_then(|i| self.stack.get(i))
                .or_else(|| self.stack.get(pos))
                .map(|e| e.id);
        }
        Some(SessionChange::Forgotten { id })
    }

    /// 分离：把会话从本窗口移出，交给别的窗口。
    ///
    /// **会话本身还活着**，所以不是"关闭"——本窗口只需把命令登记清掉，
    /// 由接手的窗口重新登记。混进 `close` 会让用户以为分离即销毁。
    pub fn detach(&mut self, id: SessionId) -> Option<(SessionEntry, SessionChange)> {
        if id == HOME {
            return None;
        }
        let pos = self.stack.iter().position(|e| e.id == id)?;
        let entry = self.stack.remove(pos);
        if self.active == Some(id) {
            self.active = pos
                .checked_sub(1)
                .and_then(|i| self.stack.get(i))
                .or_else(|| self.stack.get(pos))
                .map(|e| e.id);
        }
        Some((entry, SessionChange::Forgotten { id }))
    }

    /// 接管：从别的窗口收下一个会话（放在栈顶并激活）。
    pub fn adopt(&mut self, entry: SessionEntry) -> Option<SessionChange> {
        if self.stack.iter().any(|e| e.id == entry.id) {
            // 已经在栈里，说明调用方顺序出错；不重复登记。
            return None;
        }
        self.stack.push(entry);
        self.active = Some(entry.id);
        (entry.module != ModuleKind::Empty).then(|| SessionChange::Registered {
            id: entry.id,
            scope: entry.module.scope(),
        })
    }

    /// 激活栈里某个会话——**移到栈顶**。
    ///
    /// 不是"跳过去但栈不变"：那样会留下一个再也回不去的中间态，
    /// 用户会觉得标签顺序莫名其妙。
    pub fn activate(&mut self, id: SessionId) -> bool {
        if id == HOME {
            // 回主页 = 栈保持不动，只是当前不再指向任何会话？
            // 不：主页是基座，回主页意味着栈必须空。这里不允许"跳过会话回主页"，
            // 否则栈里会留下看不见的会话。要回主页请逐个关闭。
            return false;
        }
        if !self.stack.iter().any(|e| e.id == id) {
            return false;
        }
        // **原地激活**：只改"谁是活动"，不动标签顺序。
        self.active = Some(id);
        true
    }

    /// 把栈里第 `from` 个会话移到第 `to` 个位置（标签拖拽重排）。
    ///
    /// **只动顺序，不动"谁是活动会话"**：活动会话是栈顶，重排若把栈顶挪走，
    /// 活动会话就变了——那不是拖拽的语义。所以重排后活动会话仍然是原来那一个，
    /// 由调用方决定要不要顺带激活拖过去的那条。
    pub fn reorder(&mut self, from: usize, to: usize) -> bool {
        if from >= self.stack.len() || to >= self.stack.len() || from == to {
            return false;
        }
        let entry = self.stack.remove(from);
        self.stack.insert(to, entry);
        true
    }

    /// 会话切换模块。同模块返回 `None`（没有变更就不必打扰命令模块）。
    pub fn switch_module(&mut self, id: SessionId, module: ModuleKind) -> Option<SessionChange> {
        let entry = self.stack.iter_mut().find(|e| e.id == id)?;
        if entry.module == module {
            return None;
        }
        let from = entry.module;
        entry.module = module;
        Some(SessionChange::Moved {
            id,
            from: from.scope(),
            to: module.scope(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{SCOPE_FOLDER, SCOPE_TEXT};

    #[test]
    fn empty_stack_means_home() {
        let t = SessionTable::new();
        assert!(t.at_home());
        assert_eq!(t.active(), HOME);
        assert_eq!(t.active_module(), ModuleKind::Empty);
        assert!(t.active_entry().is_none(), "主页不是会话");
    }

    #[test]
    fn push_makes_it_active() {
        let mut t = SessionTable::new();
        let (a, _) = t.push(ModuleKind::Folder);
        assert_eq!(t.active(), a);
        assert!(!t.at_home());
        let (b, _) = t.push(ModuleKind::Text);
        assert_eq!(t.active(), b, "后进的是栈顶");
        assert_eq!(t.len(), 2);
    }

    #[test]
    fn ids_increase_and_never_reuse() {
        let mut t = SessionTable::new();
        let (a, _) = t.push(ModuleKind::Empty);
        t.pop();
        let (b, _) = t.push(ModuleKind::Empty);
        assert!(b.raw() > a.raw(), "弹出后新建不该复用旧号");
    }

    #[test]
    fn pop_only_takes_the_top() {
        let mut t = SessionTable::new();
        let (a, _) = t.push(ModuleKind::Folder);
        let (b, _) = t.push(ModuleKind::Text);
        let (popped, change) = t.pop().unwrap();
        assert_eq!(popped, b);
        assert_eq!(change, SessionChange::Forgotten { id: b });
        assert_eq!(t.active(), a, "弹掉栈顶后露出下面那个");
        assert_eq!(t.active_module(), ModuleKind::Folder);
    }

    #[test]
    fn pop_on_empty_returns_none() {
        let mut t = SessionTable::new();
        assert!(t.pop().is_none());
    }

    #[test]
    fn close_can_take_a_middle_session() {
        let mut t = SessionTable::new();
        let (a, _) = t.push(ModuleKind::Empty);
        let (b, _) = t.push(ModuleKind::Empty);
        let (c, _) = t.push(ModuleKind::Empty);
        t.close(b);
        assert_eq!(t.len(), 2);
        assert_eq!(t.active(), c, "关中间的会话不该动栈顶");
        let ids: Vec<_> = t.stack().iter().map(|e| e.id).collect();
        assert_eq!(ids, vec![a, c]);
    }

    #[test]
    fn home_can_never_be_closed_detached_or_activated() {
        // 主页是基座。它要是能被关掉，用户关完最后一个会话就没有落脚点了。
        let mut t = SessionTable::new();
        assert!(t.close(HOME).is_none());
        assert!(t.detach(HOME).is_none());
        assert!(!t.activate(HOME));
    }

    #[test]
    fn detach_removes_without_implying_destroy() {
        // 分离：本窗口不再拥有，但会话还活着——所以只产生 Forgotten（撤登记），
        // 调用方把 entry 交给目标窗口去 adopt。
        let mut t = SessionTable::new();
        let (a, _) = t.push(ModuleKind::Folder);
        let (entry, change) = t.detach(a).unwrap();
        assert_eq!(entry.id, a);
        assert_eq!(entry.module, ModuleKind::Folder);
        assert_eq!(change, SessionChange::Forgotten { id: a });
        assert!(t.at_home(), "分离完本窗口空了");
    }

    #[test]
    fn adopt_puts_it_on_top_and_registers() {
        let mut t = SessionTable::new();
        let (existing, _) = t.push(ModuleKind::Empty);
        let incoming = SessionEntry {
            id: SessionId(99),
            module: ModuleKind::Text,
        };
        let change = t.adopt(incoming).unwrap();
        assert_eq!(
            change,
            SessionChange::Registered {
                id: SessionId(99),
                scope: SCOPE_TEXT
            }
        );
        assert_eq!(t.active(), SessionId(99), "接管过来的会话成为栈顶");
        assert_eq!(t.len(), 2);
        assert_eq!(t.stack()[0].id, existing);
    }

    #[test]
    fn adopt_is_idempotent() {
        let mut t = SessionTable::new();
        let e = SessionEntry {
            id: SessionId(7),
            module: ModuleKind::Folder,
        };
        t.adopt(e);
        assert!(t.adopt(e).is_none(), "重复接管不该再登记一次");
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn activate_keeps_the_tag_where_it_is() {
        // 激活 ≠ 移到末尾。标签顺序是**显示顺序**，用户点几次不该让标签跳位置；
        // 顺序变了会带来两个真问题：记不住自己在哪条、拖拽只能单向拖。
        let mut t = SessionTable::new();
        let (a, _) = t.push(ModuleKind::Folder);
        let (b, _) = t.push(ModuleKind::Text);
        assert!(t.activate(a));
        assert_eq!(t.active(), a);
        let ids: Vec<_> = t.stack().iter().map(|e| e.id).collect();
        assert_eq!(ids, vec![a, b], "激活不许改动显示顺序");
    }

    #[test]
    fn closing_active_hands_over_to_the_left_neighbour() {
        let mut t = SessionTable::new();
        let (a, _) = t.push(ModuleKind::Folder);
        let (b, _) = t.push(ModuleKind::Text);
        let (_c, _) = t.push(ModuleKind::Folder);
        t.activate(b);
        t.close(b);
        assert_eq!(t.active(), a, "关掉活动会话后应当落到左邻居上");
    }

    #[test]
    fn activate_unknown_returns_false() {
        let mut t = SessionTable::new();
        assert!(!t.activate(SessionId(404)));
    }

    #[test]
    fn switching_module_releases_old_and_claims_new() {
        let mut t = SessionTable::new();
        let (id, _) = t.push(ModuleKind::Folder);
        let change = t.switch_module(id, ModuleKind::Text).unwrap();
        assert_eq!(change.scope_to_release(), Some(SCOPE_FOLDER));
        assert_eq!(change.scope_to_claim(), Some(SCOPE_TEXT));
    }

    #[test]
    fn switching_to_same_module_reports_nothing() {
        let mut t = SessionTable::new();
        let (id, _) = t.push(ModuleKind::Folder);
        assert!(t.switch_module(id, ModuleKind::Folder).is_none());
    }

    #[test]
    fn switching_from_empty_only_claims() {
        let mut t = SessionTable::new();
        let (id, _) = t.push(ModuleKind::Empty);
        let change = t.switch_module(id, ModuleKind::Folder).unwrap();
        assert_eq!(change.scope_to_release(), None, "根上下文不用撤");
        assert_eq!(change.scope_to_claim(), Some(SCOPE_FOLDER));
    }
}
