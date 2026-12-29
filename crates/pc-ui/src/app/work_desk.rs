//! **顶层登记管理处（在办事项挂号 / 销号）**。
//!
//! 各层 / 各会话 / 各模块自己的事在自己代码里做；需要「退出时必须等它结束」或
//! 「退出前替它收个尾」的，就到这儿的登记管理处**挂号**，办完回来**销号**：
//!
//! - [`WorkDesk::register_inflight`]：在办阻塞项（如文本写盘在途），带可选进度；
//!   顶层退出前只问 [`WorkDesk::is_busy`]，不解包、不碰登记方的数据；
//! - [`WorkDesk::register_quit_task`]：退出收尾项（如取消建表、清会话遗留备份），
//!   收尾动作由登记方在**自己的代码里**构造后交来；顶层只按 [`QuitPhase`] 时机
//!   转告「该收尾了」，执行完即由登记处销号；
//! - 每项挂号都带**会话特征**（[`WorkOwner`]：会话号 + 模块类别，封在 [`WorkTicket`] 里），
//!   多会话并存时顶层据此知道「这项事务 / 在途写盘是谁的」，可按会话查询；
//! - 登记处只带会话标识，不引用会话页、页面数据或保存/备份实现——数据不穿过门面体外流动。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use pc_core::command::{ModuleKind, SessionId};

/// **挂号项的会话特征**：标明这项事务/在途工作属于哪个会话（会话号 + 会话模块类别）。
///
/// 多个会话并存时，顶层控制器与诊断靠它知道「这是谁的挂号」；它只带标识，
/// 不引用会话页、页面数据或保存/备份实现（数据仍不穿过门面体外流动）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorkOwner {
    /// 会话号（`SessionId`）。
    pub(crate) session: SessionId,
    /// 会话所属模块（文本比较 / 文件夹比较 / 空态）。
    pub(crate) module: ModuleKind,
}

impl std::hash::Hash for WorkOwner {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.session.hash(state);
        self.module.key().hash(state);
    }
}

impl WorkOwner {
    pub(crate) const fn new(session: SessionId, module: ModuleKind) -> Self {
        Self { session, module }
    }

    /// 文本比较页会话的通用会话特征。
    pub(crate) const fn text(session: SessionId) -> Self {
        Self::new(session, ModuleKind::Text)
    }
}

impl std::fmt::Display for WorkOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.session, self.module.key())
    }
}

/// 挂号凭证：登记处签发，完成工作后交回销号。凭证自带**会话特征**（谁的挂号），
/// 即便登记方把凭证弄混，销号也只认这张凭证及其归属。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct WorkTicket {
    id: u64,
    owner: WorkOwner,
}

impl WorkTicket {
    /// 这张凭证归属的会话特征（多会话并存时用来分辨是谁的事务）。
    pub(crate) fn owner(self) -> WorkOwner {
        self.owner
    }

    /// 登记处内部序号（诊断/测试用）。
    pub(crate) fn id(self) -> u64 {
        self.id
    }
}

/// 顶层进度页 / dump 用的一条在途工作快照（带归属会话特征）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkProgressRow {
    /// 归属会话特征。
    pub(crate) owner: WorkOwner,
    /// 显示名（文件名）。
    pub(crate) name: String,
    /// 已写字节。
    pub(crate) done: u64,
    /// 总字节（0 = 未知）。
    pub(crate) total: u64,
}

/// 退出收尾动作的执行时机。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuitPhase {
    /// 一收到退出请求就执行（例如取消在途建表：不等、不挡退出）。
    OnQuitRequest,
    /// 真正放行退出前执行（例如清理会话遗留的 `.pcbak_`）。
    BeforeExit,
}

/// 一项在办事项的进度（后台线程只写原子；退出进度页 / 页面只读快照）。
pub(crate) struct WorkProgress {
    name: String,
    total: AtomicU64,
    done: AtomicU64,
}

impl WorkProgress {
    pub(crate) fn new(name: impl Into<String>, total: u64) -> Arc<Self> {
        Arc::new(Self {
            name: name.into(),
            total: AtomicU64::new(total),
            done: AtomicU64::new(0),
        })
    }

    /// 交给后台线程的字节进度回调（只写原子）。
    pub(crate) fn sink(
        self: &Arc<Self>,
    ) -> Arc<dyn Fn(u64, u64) + Send + Sync + 'static> {
        let p = Arc::clone(self);
        Arc::new(move |done: u64, total: u64| {
            if total > 0 {
                p.total.store(total, Ordering::Relaxed);
            }
            p.done.store(done, Ordering::Relaxed);
        })
    }

    /// 当前快照 `(已处理, 总字节)`。
    pub(crate) fn snapshot(&self) -> (u64, u64) {
        (
            self.done.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }
}

enum WorkKind {
    /// 阻塞项：完成前退出要暂缓；进度可由登记方更新。
    InFlight { progress: Option<Arc<WorkProgress>> },
    /// 收尾项：到时机由登记处触发登记方交来的收尾动作，随即销号。
    QuitTask {
        phase: QuitPhase,
        finish: Box<dyn FnOnce()>,
    },
    /// **待执行事务**（如：某栏有未保存编辑 = 待保存事务）：事务本身在会话页/控制器里做，
    /// 登记处只记「还有这项事务没销号」。它不挡普通退出闸的进度页（退出时应先由控制器
    /// 处置：保存成功、明确放弃、或终止后销号），退出收尾也不会替它代销。
    Pending,
}

struct WorkItem {
    ticket: WorkTicket,
    kind: WorkKind,
}

impl std::fmt::Debug for WorkDesk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkDesk")
            .field("items", &self.items.len())
            .field("owners", &self.owners())
            .field("busy", &self.is_busy())
            .field("pending", &self.has_pending())
            .finish()
    }
}

/// 顶层登记管理处：只做挂号 / 销号 / 判忙 / 到点执行收尾。
#[derive(Default)]
pub(crate) struct WorkDesk {
    next_id: u64,
    items: Vec<WorkItem>,
}

impl WorkDesk {
    fn alloc(&mut self, owner: WorkOwner) -> WorkTicket {
        self.next_id = self.next_id.wrapping_add(1);
        WorkTicket {
            id: self.next_id,
            owner,
        }
    }

    /// 挂一个阻塞项（在办中）。`owner` 是归属会话特征；登记方完成后必须 [`Self::unregister`] 销号。
    pub(crate) fn register_inflight(
        &mut self,
        owner: WorkOwner,
        progress: Option<Arc<WorkProgress>>,
    ) -> WorkTicket {
        let ticket = self.alloc(owner);
        self.items.push(WorkItem {
            ticket,
            kind: WorkKind::InFlight { progress },
        });
        ticket
    }

    /// 挂一项**待执行事务**（需要用户/页面去完成才会了结；完成、失败、取消、放弃都要销号）。
    /// `owner` 是归属会话特征：顶层控制器据此知道这项事务属于哪个会话。
    pub(crate) fn register_pending(&mut self, owner: WorkOwner) -> WorkTicket {
        let ticket = self.alloc(owner);
        self.items.push(WorkItem {
            ticket,
            kind: WorkKind::Pending,
        });
        ticket
    }

    /// 挂一个退出收尾项。动作由登记方在自己的代码里写好交来；
    /// 退出到该时机登记处会执行它并销号（登记方自己收完尾也应当来销号）。
    pub(crate) fn register_quit_task(
        &mut self,
        owner: WorkOwner,
        phase: QuitPhase,
        finish: impl FnOnce() + 'static,
    ) -> WorkTicket {
        let ticket = self.alloc(owner);
        self.items.push(WorkItem {
            ticket,
            kind: WorkKind::QuitTask {
                phase,
                finish: Box::new(finish),
            },
        });
        ticket
    }

    /// 销号。凭证不存在（已销过 / 已被退出收尾代销）→ `false`。
    pub(crate) fn unregister(&mut self, ticket: WorkTicket) -> bool {
        if let Some(pos) = self.items.iter().position(|it| it.ticket == ticket) {
            self.items.remove(pos);
            true
        } else {
            false
        }
    }

    /// 还有没有未销号的阻塞项（在途写盘；退出闸靠这一句决定要不要暂缓并显示进度页）。
    pub(crate) fn is_busy(&self) -> bool {
        self.items
            .iter()
            .any(|it| matches!(it.kind, WorkKind::InFlight { .. }))
    }

    /// 还有没有未销号的待执行事务（如待保存的脏栏；顶层据此在退出/关页前交给控制器处置）。
    pub(crate) fn has_pending(&self) -> bool {
        self.items
            .iter()
            .any(|it| matches!(it.kind, WorkKind::Pending))
    }

    /// 当前全部挂号项归属的会话特征（去重；多个会话时知道都涉及哪些会话）。
    pub(crate) fn owners(&self) -> Vec<WorkOwner> {
        let mut owners: Vec<WorkOwner> = self.items.iter().map(|it| it.ticket.owner).collect();
        owners.sort_by(|a, b| {
            a.session
                .cmp(&b.session)
                .then_with(|| a.module.key().cmp(b.module.key()))
        });
        owners.dedup();
        owners
    }

    /// 有待执行事务（如待保存脏栏）的会话特征（去重）。顶层控制器据此知道该找哪些会话处置，
    /// 不必把所有会话都问一遍。
    pub(crate) fn pending_owners(&self) -> Vec<WorkOwner> {
        self.owners_of(|k| matches!(k, WorkKind::Pending))
    }

    /// 有在途阻塞项（写盘等）的会话特征（去重）。
    pub(crate) fn busy_owners(&self) -> Vec<WorkOwner> {
        self.owners_of(|k| matches!(k, WorkKind::InFlight { .. }))
    }

    /// 某会话是否还有未销号的待执行事务。
    pub(crate) fn has_pending_for(&self, owner: WorkOwner) -> bool {
        self.items
            .iter()
            .any(|it| it.ticket.owner == owner && matches!(it.kind, WorkKind::Pending))
    }

    fn owners_of(&self, pred: impl Fn(&WorkKind) -> bool) -> Vec<WorkOwner> {
        let mut owners: Vec<WorkOwner> = self
            .items
            .iter()
            .filter(|it| pred(&it.kind))
            .map(|it| it.ticket.owner)
            .collect();
        owners.sort_by(|a, b| {
            a.session
                .cmp(&b.session)
                .then_with(|| a.module.key().cmp(b.module.key()))
        });
        owners.dedup();
        owners
    }

    /// 退出进度页 / dump 用：在途阻塞项的进度快照（带归属会话特征，按名字 + 会话排序，显示稳定）。
    pub(crate) fn progress_rows(&self) -> Vec<WorkProgressRow> {
        let mut rows: Vec<WorkProgressRow> = self
            .items
            .iter()
            .filter_map(|it| match &it.kind {
                WorkKind::InFlight {
                    progress: Some(p), ..
                } => {
                    let (done, total) = p.snapshot();
                    Some(WorkProgressRow {
                        owner: it.ticket.owner,
                        name: p.name.clone(),
                        done,
                        total,
                    })
                }
                _ => None,
            })
            .collect();
        rows.sort_by(|a, b| {
            a.name
                .cmp(&b.name)
                .then_with(|| a.owner.session.cmp(&b.owner.session))
                .then_with(|| a.owner.module.key().cmp(b.owner.module.key()))
        });
        rows
    }

    /// 执行某个时机的全部收尾项并销号；返回执行了几项。
    pub(crate) fn run_quit_phase(&mut self, phase: QuitPhase) -> usize {
        let mut run: Vec<Box<dyn FnOnce()>> = Vec::new();
        let mut keep = Vec::with_capacity(self.items.len());
        for item in self.items.drain(..) {
            match item.kind {
                WorkKind::QuitTask { phase: p, finish } if p == phase => run.push(finish),
                kind => keep.push(WorkItem {
                    ticket: item.ticket,
                    kind,
                }),
            }
        }
        self.items = keep;
        let n = run.len();
        for f in run {
            f();
        }
        n
    }

    /// 软件退出收尾：先挨个通知「立即收尾」（OnQuitRequest），再执行「放行前收尾」（BeforeExit）。
    pub(crate) fn settle_on_exit(&mut self) {
        self.run_quit_phase(QuitPhase::OnQuitRequest);
        self.run_quit_phase(QuitPhase::BeforeExit);
    }

    /// 当前未销号项数（诊断/测试用）。
    pub(crate) fn pending(&self) -> usize {
        self.items.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn text_owner(id: u64) -> WorkOwner {
        WorkOwner::text(SessionId(id))
    }

    #[test]
    fn inflight_blocks_until_unregistered() {
        let mut d = WorkDesk::default();
        assert!(!d.is_busy());
        let t = d.register_inflight(text_owner(1), None);
        assert_eq!(t.owner(), text_owner(1), "凭证自带会话特征");
        assert!(d.is_busy());
        assert!(d.unregister(t), "挂号凭证有效 → 销号成功");
        assert!(!d.is_busy());
        assert!(!d.unregister(t), "重复销号不报错也不再动表");
    }

    /// 取消 / 失败的任务也必须销号：阻塞项销号后退出不再被它挡；
    /// 已取消的收尾项退出时也不会再被触发。
    #[test]
    fn cancelled_or_failed_work_also_unregisters() {
        let mut d = WorkDesk::default();
        // 在途阻塞项（如写盘）被取消 / 失败：销号 → 不再判忙
        let t = d.register_inflight(text_owner(1), None);
        assert!(d.is_busy());
        assert!(d.unregister(t), "取消也走同一销号入口");
        assert!(!d.is_busy(), "取消后退出不应再被挡");
        assert_eq!(d.pending(), 0);

        // 收尾项（如取消建表挂号）被取消：销号 → 退出时不该再执行它的收尾动作
        let ran = Arc::new(AtomicUsize::new(0));
        let r = ran.clone();
        let t2 = d.register_quit_task(text_owner(1), QuitPhase::OnQuitRequest, move || {
            r.fetch_add(1, Ordering::SeqCst);
        });
        assert!(d.unregister(t2));
        d.settle_on_exit();
        assert_eq!(ran.load(Ordering::SeqCst), 0, "已取消任务的收尾不得再跑");
        assert_eq!(d.pending(), 0);
    }

    /// 待执行事务（如待保存脏栏）：挂号后 `has_pending` 为真但不进入进度页判忙；
    /// 完成/放弃销号后清掉；退出收尾不会替它代销。
    #[test]
    fn pending_transaction_registers_and_unregisters_without_blocking_progress() {
        let mut d = WorkDesk::default();
        let t = d.register_pending(text_owner(1));
        assert!(d.has_pending());
        assert!(!d.is_busy(), "待执行事务不直接触发保存进度页");
        d.settle_on_exit();
        assert!(d.has_pending(), "退出收尾不替待执行事务代销");
        assert!(d.unregister(t));
        assert!(!d.has_pending());
        assert_eq!(d.pending(), 0);
    }

    #[test]
    fn quit_task_runs_once_at_its_phase_and_is_removed() {
        let mut d = WorkDesk::default();
        let n1 = Arc::new(AtomicUsize::new(0));
        let n2 = Arc::new(AtomicUsize::new(0));
        let a = n1.clone();
        let b = n2.clone();
        d.register_quit_task(text_owner(1), QuitPhase::BeforeExit, move || {
            a.fetch_add(1, Ordering::SeqCst);
        });
        d.register_quit_task(text_owner(1), QuitPhase::OnQuitRequest, move || {
            b.fetch_add(1, Ordering::SeqCst);
        });
        // 只到「退出请求」时机：只跑 OnQuitRequest 那一项
        assert_eq!(d.run_quit_phase(QuitPhase::OnQuitRequest), 1);
        assert_eq!(n1.load(Ordering::SeqCst), 0);
        assert_eq!(n2.load(Ordering::SeqCst), 1);
        assert_eq!(d.pending(), 1);
        // 放行前收尾：跑 BeforeExit 并销号
        assert_eq!(d.run_quit_phase(QuitPhase::BeforeExit), 1);
        assert_eq!(n1.load(Ordering::SeqCst), 1);
        assert_eq!(d.pending(), 0);
        // 再跑不重复执行
        d.settle_on_exit();
        assert_eq!(n1.load(Ordering::SeqCst), 1);
        assert_eq!(n2.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn progress_rows_snapshot_sinks_updates() {
        let p = WorkProgress::new("a.txt", 100);
        assert_eq!(p.snapshot(), (0, 100), "初始：done=0、total 取文件大小");
        let sink = p.sink();
        sink(0, 200);
        assert_eq!(p.snapshot(), (0, 200), "首个回调改写实际总字节");
        sink(50, 200);
        sink(200, 200);
        sink(10, 0);
        assert_eq!(p.snapshot(), (10, 200), "total=0（未知）不覆盖已有总字节");

        let mut d = WorkDesk::default();
        let _keep = d.register_inflight(text_owner(3), Some(p));
        let rows = d.progress_rows();
        assert_eq!(
            rows,
            vec![WorkProgressRow {
                owner: text_owner(3),
                name: "a.txt".to_string(),
                done: 10,
                total: 200,
            }]
        );
        // 收尾项没有进度，不进进度行
        d.register_quit_task(text_owner(3), QuitPhase::BeforeExit, || {});
        assert_eq!(d.progress_rows().len(), 1);
    }

    /// 多会话并存：每张挂号都带会话特征，顶层能按会话分辨「谁的事务/谁在写盘」。
    #[test]
    fn tickets_carry_session_owner_and_top_can_query_by_session() {
        let mut d = WorkDesk::default();
        let (s7, s8) = (text_owner(7), text_owner(8));
        let p7 = d.register_pending(s7);
        let p8 = d.register_pending(s8);
        let f8 = d.register_quit_task(s8, QuitPhase::BeforeExit, || {});
        assert_eq!(p7.owner(), s7);
        assert_eq!(p8.owner(), s8);
        assert_eq!(f8.owner(), s8);
        assert_ne!(p7.id(), p8.id(), "不同挂号有不同序号");
        assert_eq!(d.pending_owners(), vec![s7, s8], "待执行事务按会话归属分开");
        assert!(d.pending_owners().iter().all(|o| o.module == ModuleKind::Text));
        assert!(d.has_pending_for(s7) && d.has_pending_for(s8));
        assert!(!d.has_pending_for(text_owner(9)));
        // 销掉 S7：只影响 S7，S8 的事务仍在
        assert!(d.unregister(p7));
        assert!(!d.has_pending_for(s7));
        assert!(d.has_pending_for(s8));
        assert_eq!(d.pending_owners(), vec![s8]);

        // 在途写盘也带归属：两个会话同时写盘，各自报自己的会话特征
        let pa = WorkProgress::new("a.txt", 10);
        let pb = WorkProgress::new("b.txt", 20);
        let _a = d.register_inflight(s7, Some(pa));
        let _b = d.register_inflight(s8, Some(pb));
        assert_eq!(d.busy_owners(), vec![s7, s8]);
        let rows = d.progress_rows();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].owner, s7);
        assert_eq!(rows[1].owner, s8);
        assert!(d.owners().contains(&s7) && d.owners().contains(&s8));
    }
}
