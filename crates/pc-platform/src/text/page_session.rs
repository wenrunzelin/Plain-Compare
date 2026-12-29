//! **控制器 `PageSession`**（D1：接真，2026-12-15）。
//!
//! 放在 `pc-platform`（装配层）：它要同时持具体门面 `FileManager`（本 crate）
//! 与对齐门面 `Aligner`（`pc-core`）——`pc-core` 不能向下依赖平台，所以控制器跟着装配层走。
//!
//! 三个门面各归其位：
//! - `FileManager × 2`：每侧一个（打开/写回/重读/事实窄问句）；
//! - `Aligner × 1`：一页一个（两栏的对齐表与编辑）；
//! - 视图（`ViewManager`）等 E 组再接。
//!
//! 控制器只做三件事：**装配、转交、挂事件**。不写业务、不搬数据、不做翻译。

use std::sync::Arc;

use pc_core::config::Settings;
use pc_core::IoCause;
use pc_core::text::align::{align, AlignOptions, Aligner, SideEditCarry};
use pc_core::text::contract::{Changed, NotReady, ReloadReason, SaveErr};
use pc_core::theme::NavRoles;

use crate::file_manager::{FileManager, ReloadOutcome, Written};
use crate::SaveBytesSink;
use crate::format::OpenError;

/// 装配失败。
///
/// F2-8：`Io` 不再扛裸字符串，改扛结构化 [`IoCause`]；每个变体有稳定编号与文案键
/// （见 [`pc_core::AppError`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachErr {
    /// 这一侧已经登记过（两个实现同时服务一侧 = 说不清谁的数据）。
    AlreadyAttached(usize),
    /// 侧只能是 0 / 1。
    BadSide(usize),
    Io(IoCause),
    /// 打开这一侧失败（读盘/解码/超上限/非文本）；编号与文案键沿用 [`OpenError`]。
    Open(OpenError),
}

impl std::fmt::Display for AttachErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = pc_core::AppError::code(self);
        match self {
            Self::AlreadyAttached(side) => write!(f, "{code} side={side}"),
            Self::BadSide(side) => write!(f, "{code} side={side}"),
            Self::Io(c) => write!(f, "{code} {}", c.technical()),
            Self::Open(e) => write!(f, "{code} {e}"),
        }
    }
}

impl std::error::Error for AttachErr {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(c) => Some(c),
            Self::Open(e) => Some(e),
            _ => None,
        }
    }
}

impl pc_core::AppError for AttachErr {
    fn code(&self) -> &'static str {
        match self {
            Self::AlreadyAttached(_) => "PC-E251",
            Self::BadSide(_) => "PC-E252",
            Self::Io(_) => "PC-E253",
            Self::Open(e) => pc_core::AppError::code(e),
        }
    }

    fn message_key(&self) -> &'static str {
        match self {
            Self::AlreadyAttached(_) => pc_core::lang::keys::ERR_ATTACH_ALREADY,
            Self::BadSide(_) => pc_core::lang::keys::ERR_ATTACH_BAD_SIDE,
            Self::Io(_) => pc_core::lang::keys::ERR_IO,
            Self::Open(e) => pc_core::AppError::message_key(e),
        }
    }

    fn args(&self) -> Vec<String> {
        match self {
            Self::AlreadyAttached(side) | Self::BadSide(side) => vec![side.to_string()],
            Self::Io(c) => vec![c.detail.clone()],
            Self::Open(e) => pc_core::AppError::args(e),
        }
    }
}

/// 一页（一次比较）的会话：两侧文件 + 一个对齐门面。
pub struct PageSession {
    sides: [Option<FileManager>; 2],
    aligner: Option<Aligner>,
    rev: [u64; 2],
    facts_rev: [u64; 2],
    /// 本会话的对齐规则（来自文本会话规则；忽略空白/大小写/行尾、对齐与行内粒度、配对门槛）。
    /// 打开/保存/重载后重建 `Aligner` 都走这一份，规则不会在重建时退回默认。
    align_options: AlignOptions,
    events: Vec<(usize, Changed)>,
    /// **视图要的配色角色**：页级初始化时由控制器从软件配置取出（见 [`Self::nav_roles`]）。
    /// 视图不自己读配置/主题表，也不发明颜色；具体色值由渲染层按主题取值表解析。
    nav_roles: NavRoles,
    /// 本会话的单侧载入上限（字节）：`PageSession::open` 交给 `FileManager::open_with_cap`。
    ///
    /// 默认 = [`pc_core::text_rules::TEXT_LOAD_MAX_BYTES`]（128 MB）；`with_settings` 按配置的
    /// `text.chunk_mb` 换算（本版固定 128 MB）。PlainCompare 的文本比较页只有整篇一条路，
    /// 超过上限直接 `TooLarge` 拒绝，不读盘——**PlainCompare 独有**（V2 有分块，没有这条限制）。
    load_cap: u64,
}

impl Default for PageSession {
    fn default() -> Self {
        Self::new()
    }
}

impl PageSession {
    pub fn new() -> Self {
        Self {
            sides: [None, None],
            aligner: None,
            rev: [0, 0],
            facts_rev: [0, 0],
            align_options: AlignOptions::default(),
            events: Vec::new(),
            nav_roles: NavRoles::builtin(),
            load_cap: pc_core::text_rules::TEXT_LOAD_MAX_BYTES,
        }
    }

    // ------------------------------------------------------------ 配置 → 配色角色

    /// **页级初始化（带配置）**：控制器从软件配置取出配色角色，之后经 [`Self::nav_roles`] 给视图。
    pub fn with_settings(s: &Settings) -> Self {
        let mut p = Self::new();
        p.nav_roles = NavRoles::from_settings(s);
        p.align_options = pc_core::SessionRules::from_settings(s)
            .text
            .to_align_options();
        // 载入上限跟配置的块大小走（本版固定 128 MB，clamp 已把它拉回 128）。
        p.load_cap = u64::from(s.text.chunk_mb.max(1)) * 1024 * 1024;
        p
    }

    /// 会话对齐规则（页级初始化取自会话/配置；之后切换忽略空白等经
    /// [`Self::set_align_options`] 改，重建对齐表都沿用这一份）。
    pub fn align_options(&self) -> AlignOptions {
        self.align_options
    }

    /// 改对齐规则；变了就按当前两侧快照重建 `Aligner`（调用方负责作废/刷新视图）。
    /// 返回是否真的变了。
    pub fn set_align_options(&mut self, opts: AlignOptions) -> bool {
        if self.align_options == opts {
            return false;
        }
        self.align_options = opts;
        self.rebuild_aligner_if_ready();
        true
    }

    /// 配置变更（换主题 / 皮肤）后重取配色角色；视图下次绘制向 [`Self::nav_roles`] 要。
    pub fn apply_settings(&mut self, s: &Settings) {
        self.nav_roles = NavRoles::from_settings(s);
    }

    /// **控制器门面**：视图要的配色角色。视图只认这里给的角色，不直接碰配置与主题取值表。
    pub fn nav_roles(&self) -> NavRoles {
        self.nav_roles
    }

    // ------------------------------------------------------------ 装配

    /// 登记一侧的文件门面（外部已打开好的）。
    pub fn attach_file(&mut self, side: usize, f: FileManager) -> Result<(), AttachErr> {
        if side > 1 {
            return Err(AttachErr::BadSide(side));
        }
        if self.sides[side].is_some() {
            return Err(AttachErr::AlreadyAttached(side));
        }
        self.rev[side] = f.rev();
        self.facts_rev[side] = f.facts_rev();
        self.sides[side] = Some(f);
        self.rebuild_aligner_if_ready();
        Ok(())
    }

    /// 打开：由控制器转交 `FileManager::open_with_cap → Arc<Lines>` 交给 `Aligner`。
    /// 两侧都就绪时自动建对齐表（默认规则）；之后可用 [`Self::attach_aligner`] 换成自己的。
    ///
    /// 超过本会话 `load_cap`（128 MB）的文件直接 `AttachErr::Open(TooLarge)`：
    /// PlainCompare 文本比较页只有整篇一条路，超限不读盘、不比较。
    pub fn open(&mut self, side: usize, path: &str) -> Result<(), AttachErr> {
        let fm = FileManager::open_with_cap(path, self.load_cap).map_err(AttachErr::Open)?;
        self.attach_file(side, fm)
    }

    /// 一页一个；换实现只影响后续计算。
    pub fn attach_aligner(&mut self, a: Aligner) {
        self.aligner = Some(a);
    }

    pub fn replace_aligner(&mut self, a: Aligner) {
        self.aligner = Some(a);
    }

    /// 取走一侧的门面（关页 / 换文件）：旧句柄释放、版本归零，**对齐门面一起丢**。
    pub fn detach(&mut self, side: usize) -> Option<FileManager> {
        if side > 1 {
            return None;
        }
        let gone = self.sides[side].take();
        if gone.is_some() {
            self.rev[side] = 0;
            self.facts_rev[side] = 0;
            self.aligner = None;
        }
        gone
    }

    /// 两侧都在 → 按默认规则建一个 `Aligner`（替换旧的）。
    fn rebuild_aligner_if_ready_with(&mut self, carry: Option<&SideEditCarry>) {
        let (Some(f0), Some(f1)) = (&self.sides[0], &self.sides[1]) else {
            self.aligner = None;
            return;
        };
        let l = Arc::clone(f0.lines());
        let r = Arc::clone(f1.lines());
        let grid = align(&l.lines, &r.lines, &self.align_options);
        // 规则要随门面走：建表用 `align_options`，之后编辑触发的重判/重配
        // （`rejudge_segment` / `realign_span`）与行内差异也必须同一份规则；
        // 漏传时 `Aligner::rules` 停在默认（ignore_eol=false 等），同一行文字
        // 两种行尾在重配里会被判成"改过"。
        let mut al = Aligner::new([l, r], grid).with_rules(self.align_options);
        if let Some(c) = carry {
            al.adopt_side_edits(c);
        }
        self.aligner = Some(al);
    }

    fn rebuild_aligner_if_ready(&mut self) {
        self.rebuild_aligner_if_ready_with(None);
    }

    // ------------------------------------------------------------ 取

    pub fn file(&self, side: usize) -> Result<&FileManager, NotReady> {
        self.sides
            .get(side)
            .and_then(|s| s.as_ref())
            .ok_or(NotReady { side })
    }

    pub fn aligner(&self) -> Result<&Aligner, NotReady> {
        self.aligner.as_ref().ok_or(NotReady { side: usize::MAX })
    }

    /// 编辑 / 查询用（视图在 E 组经它改；装配阶段测试也要）。
    pub fn aligner_mut(&mut self) -> Result<&mut Aligner, NotReady> {
        self.aligner.as_mut().ok_or(NotReady { side: usize::MAX })
    }

    pub fn rev(&self, side: usize) -> u64 {
        self.rev.get(side).copied().unwrap_or(0)
    }

    pub fn facts_rev(&self, side: usize) -> u64 {
        self.facts_rev.get(side).copied().unwrap_or(0)
    }

    // ------------------------------------------------------------ 命令

    /// **写回**：唯一写入口。`Aligner::getEditedDoc(side)` → `FileManager::write_blocks`。
    ///
    /// 没有编辑（块序列为空）→ 不写盘，返回 `Ok(None)`。
    /// **写成功 = 基线前移**：对齐门面按刚写出的快照重建（例外层折进新基线）——
    /// 再保存一次才是"没编辑 → 不写盘"；旧对齐行下标/撤销格随之失效（视图要 `invalidate`）。
    pub fn save(&mut self, side: usize) -> Result<Option<Written>, SaveErr> {
        self.save_with_policy(side, false)
    }

    /// 同 [`Self::save`]，并按「编辑过程中是否保留备份」清理备份（`TextRules.keep_backup`）。
    pub fn save_with_policy(
        &mut self,
        side: usize,
        keep_backup: bool,
    ) -> Result<Option<Written>, SaveErr> {
        if side > 1 {
            return Err(SaveErr::Io(IoCause::invalid(format!("bad side {side}"))));
        }
        let (blocks, carry) = {
            let Some(fm) = self.sides[side].as_ref() else {
                return Err(SaveErr::Io(IoCause::invalid(format!("side {side} is not attached"))));
            };
            if fm.is_readonly() {
                return Err(SaveErr::ReadOnly);
            }
            let Some(a) = self.aligner.as_ref() else {
                return Err(SaveErr::Io(IoCause::invalid("aligner is not attached")));
            };
            (a.get_edited_doc(side), a.export_side_edits(1 - side.min(1)))
        };
        if blocks.is_empty() {
            return Ok(None);
        }
        let (written, rev_now, facts_now) = {
            let Some(fm) = self.sides[side].as_mut() else {
                return Err(SaveErr::Io(IoCause::invalid(format!("side {side} is not attached"))));
            };
            let written = fm
                .write_blocks_with(&blocks, keep_backup, None)
                .map_err(|d| SaveErr::Io(IoCause::other(d.to_string())))?;
            (written, fm.rev(), fm.facts_rev())
        };
        self.rev[side] = rev_now;
        self.facts_rev[side] = facts_now;
        if written.is_some() {
            // 另一侧未保存编辑与脏标记经 carry 继承到重建后的新表（不能丢）。
            self.rebuild_aligner_if_ready_with(carry.as_ref());
            self.events.push((side, Changed::Structure));
        }
        Ok(written)
    }

    /// **重读**：外部改动后由控制器发起；变了就把对齐门面按新快照重建
    /// （外部改动与页内未保存编辑的冲突策略属页面，这里只保证快照与事实同步）。
    pub fn reload(&mut self, side: usize) -> Result<ReloadOutcome, SaveErr> {
        self.reload_as(side, ReloadReason::ExternalChange)
    }

    /// 重读一侧并带上原因（留痕用：`ReloadNote.reason` 由调用方给，文件模块不猜）。
    ///
    /// `UserReload` 时**即使文件事实没变也重建对齐门面**：用户点「重新载入」/选
    /// 「放弃并重新载入」要的是把页内未保存编辑丢掉、回到磁盘版，而磁盘版本可能没变。
    pub fn reload_as(
        &mut self,
        side: usize,
        reason: ReloadReason,
    ) -> Result<ReloadOutcome, SaveErr> {
        if side > 1 {
            return Err(SaveErr::Io(IoCause::invalid(format!("bad side {side}"))));
        }
        let Some(fm) = self.sides[side].as_mut() else {
            return Err(SaveErr::Io(IoCause::invalid(format!("side {side} is not attached"))));
        };
        let out = fm
            .reload_as(side, reason)
            .map_err(|d| SaveErr::Io(IoCause::other(d.to_string())))?;
        self.rev[side] = fm.rev();
        self.facts_rev[side] = fm.facts_rev();
        if out.changed || reason == ReloadReason::UserReload {
            self.rebuild_aligner_if_ready();
            self.events.push((side, Changed::Structure));
        }
        Ok(out)
    }

    /// **心跳**：问两侧文件「被外部修改了吗」。
    ///
    /// 返回序列 `[(栏名, 修改时间 ns), …]`：**空 = 都没改**；1 个 = 改了一栏；2 个 = 两栏都改了。
    /// 视图拿到后自行决定提示/重载（调 [`Self::reload`]）；控制器不自动重读。
    pub fn heartbeat(&self) -> Vec<(usize, u64)> {
        let mut out = Vec::new();
        for side in 0..2 {
            if let Some(fm) = self.sides[side].as_ref() {
                if let Some(mt) = fm.check_modified() {
                    out.push((side, mt));
                }
            }
        }
        out
    }

    // ------------------------------------------------------------ 广播

    /// 取走待处理事件（视图每帧调一次；取走即清）。
    pub fn pump(&mut self) -> Vec<(usize, Changed)> {
        std::mem::take(&mut self.events)
    }
}

// ============================================================================
// **文件操作全异步化的准备/完成两段式**（2026-12-19）
//
// 后台线程只碰 Send 的纯数据（FileManager / Aligner / blocks / 路径）；UI 线程只做
// `begin_*`（读快照、校验、拷贝 Arc 行表）与 `finish_*`（装回结果、维护版本与事件）。
// 同步方法 `open/save/reload_as/heartbeat` 保留给单测与 dump 同步路径；两者语义一致。
// ============================================================================

/// 打开两文件的结果（后台 `PageSession::build_open` 产出；主线程装回 `TextPage`）。
pub struct PreparedOpen {
    pub session: PageSession,
    /// 每侧：`Ok(只读)` / 打开失败。
    pub sides: [Result<bool, AttachErr>; 2],
}

impl PageSession {
    /// 后台准备：按会话设置/对齐规则打开两侧（读盘、解码、切行、对齐全在后台线程）。
    pub fn build_open(
        settings: &Settings,
        opts: AlignOptions,
        left: &str,
        right: &str,
    ) -> PreparedOpen {
        let mut s = Self::with_settings(settings);
        s.set_align_options(opts);
        let mut sides: [Result<bool, AttachErr>; 2] = [
            Err(AttachErr::BadSide(0)),
            Err(AttachErr::BadSide(1)),
        ];
        for (i, path) in [left, right].into_iter().enumerate() {
            match s.open(i, path) {
                Ok(()) => {
                    let ro = s.file(i).map(|f| f.is_readonly()).unwrap_or(false);
                    sides[i] = Ok(ro);
                }
                Err(e) => sides[i] = Err(e),
            }
        }
        PreparedOpen { session: s, sides }
    }
}

/// 重读批次作业（后台跑；不改本对象）。
pub struct ReloadBatchJob {
    sides: [Option<FileManager>; 2],
    rev: [u64; 2],
    facts_rev: [u64; 2],
    align_options: AlignOptions,
    requests: Vec<(usize, ReloadReason)>,
}

/// 重读批次结果（主线程经 `PageSession::finish_reload_batch` 装回）。
pub struct ReloadBatchDone {
    pub outcomes: Vec<(usize, Result<ReloadOutcome, SaveErr>)>,
    sides: [Option<FileManager>; 2],
    rev: [u64; 2],
    facts_rev: [u64; 2],
    rebuild: bool,
    new_aligner: Option<Aligner>,
}

impl PageSession {
    /// 主线程：拷一份当前快照交给后台重读（`sides` 经 `unique_sides` 归一，顺序保持）。
    pub fn begin_reload_batch(&self, sides: &[usize], reason: ReloadReason) -> ReloadBatchJob {
        let requests = sides.iter().map(|s| ((*s).min(1), reason)).collect();
        ReloadBatchJob {
            sides: [self.sides[0].clone(), self.sides[1].clone()],
            rev: self.rev,
            facts_rev: self.facts_rev,
            align_options: self.align_options,
            requests,
        }
    }

    /// 主线程：装回后台重读结果（版本/事实/对齐门面/结构事件），返回每侧留痕结果。
    pub fn finish_reload_batch(
        &mut self,
        done: ReloadBatchDone,
    ) -> Vec<(usize, Result<ReloadOutcome, SaveErr>)> {
        self.sides = done.sides;
        self.rev = done.rev;
        self.facts_rev = done.facts_rev;
        if done.rebuild {
            self.aligner = done.new_aligner;
        }
        for (side, res) in &done.outcomes {
            if let Ok(out) = res {
                if out.changed || out.note.reason == ReloadReason::UserReload {
                    self.events.push((*side, Changed::Structure));
                }
            }
        }
        done.outcomes
    }
}

impl ReloadBatchJob {
    /// 后台执行：逐侧重读（与同步 `reload_as` 同一份 `FileManager::reload_as`），
    /// 需要时在后台重建对齐表。
    pub fn run(mut self) -> ReloadBatchDone {
        let mut outcomes = Vec::with_capacity(self.requests.len());
        let mut rebuild = false;
        for (side, reason) in self.requests {
            let res = match self.sides.get_mut(side).and_then(|o| o.as_mut()) {
                Some(fm) => match fm.reload_as(side, reason) {
                    Ok(out) => {
                        self.rev[side] = fm.rev();
                        self.facts_rev[side] = fm.facts_rev();
                        if out.changed || reason == ReloadReason::UserReload {
                            rebuild = true;
                        }
                        Ok(out)
                    }
                    Err(d) => Err(SaveErr::Io(IoCause::other(d.to_string()))),
                },
                None => Err(SaveErr::Io(IoCause::invalid(format!(
                    "side {side} is not attached"
                )))),
            };
            outcomes.push((side, res));
        }
        let new_aligner = if rebuild {
            match (&self.sides[0], &self.sides[1]) {
                (Some(a), Some(b)) => {
                    let l = Arc::clone(a.lines());
                    let r = Arc::clone(b.lines());
                    let grid = align(&l.lines, &r.lines, &self.align_options);
                    Some(Aligner::new([l, r], grid).with_rules(self.align_options))
                }
                _ => None,
            }
        } else {
            None
        };
        ReloadBatchDone {
            outcomes,
            sides: self.sides,
            rev: self.rev,
            facts_rev: self.facts_rev,
            rebuild,
            new_aligner,
        }
    }
}

/// 保存一侧的后台作业（主线程先 flush 行内缓冲、取走编辑块）。
pub struct SaveJob {
    side: usize,
    fm: FileManager,
    other: Option<FileManager>,
    blocks: Vec<(u32, String)>,
    align_options: AlignOptions,
    /// 写成功后按「编辑过程中是否保留备份」清理备份（`TextRules.keep_backup`）。
    keep_backup: bool,
    /// 写盘字节进度回调（冻结条 / 退出进度页读）。
    on_bytes: Option<SaveBytesSink>,
    /// 未保存侧的编辑转移包（保存一侧后重建对齐表时继承，不丢另一侧编辑与脏标记）。
    carry: Option<SideEditCarry>,
    rev: [u64; 2],
    facts_rev: [u64; 2],
}

/// 保存一侧的后台结果（主线程经 `PageSession::finish_save` 装回）。
pub struct SaveDone {
    side: usize,
    written: Option<Written>,
    sides: [Option<FileManager>; 2],
    rev: [u64; 2],
    facts_rev: [u64; 2],
    rebuild: bool,
    new_aligner: Option<Aligner>,
}

impl PageSession {
    /// 主线程：校验只读/已挂载/取编辑块；无编辑返回 `Ok(None)`（不写盘，与同步 save 同口径）。
    /// `blocks` 取自当前对齐门面（调用方须先 flush 行内缓冲）。
    pub fn begin_save(&self, side: usize) -> Result<Option<SaveJob>, SaveErr> {
        self.begin_save_with(side, None, false)
    }

    /// 同 [`Self::begin_save`]，并带写盘字节进度回调与「编辑过程中是否保留备份」。
    pub fn begin_save_with(
        &self,
        side: usize,
        on_bytes: Option<SaveBytesSink>,
        keep_backup: bool,
    ) -> Result<Option<SaveJob>, SaveErr> {
        if side > 1 {
            return Err(SaveErr::Io(IoCause::invalid(format!("bad side {side}"))));
        }
        let Some(fm) = self.sides[side].as_ref() else {
            return Err(SaveErr::Io(IoCause::invalid(format!(
                "side {side} is not attached"
            ))));
        };
        if fm.is_readonly() {
            return Err(SaveErr::ReadOnly);
        }
        let Some(a) = self.aligner.as_ref() else {
            return Err(SaveErr::Io(IoCause::invalid("aligner is not attached")));
        };
        let blocks = a.get_edited_doc(side);
        if blocks.is_empty() {
            return Ok(None);
        }
        let carry = a.export_side_edits(1 - side.min(1));
        Ok(Some(SaveJob {
            side,
            fm: fm.clone(),
            other: self.sides[1 - side].clone(),
            blocks,
            align_options: self.align_options,
            keep_backup,
            on_bytes,
            carry,
            rev: self.rev,
            facts_rev: self.facts_rev,
        }))
    }

    /// 主线程：装回保存结果（新行表/版本/重建后的对齐门面/结构事件）。
    pub fn finish_save(&mut self, done: SaveDone) -> Option<Written> {
        self.sides = done.sides;
        self.rev = done.rev;
        self.facts_rev = done.facts_rev;
        if done.rebuild {
            self.aligner = done.new_aligner;
            self.events.push((done.side, Changed::Structure));
        }
        done.written
    }
}

impl SaveJob {
    /// 后台执行：写盘（整篇块 1 原子写）+ 写后按新行表重建对齐表。
    pub fn run(self) -> Result<SaveDone, SaveErr> {
        let SaveJob {
            side,
            mut fm,
            other,
            blocks,
            align_options,
            keep_backup,
            on_bytes,
            carry,
            mut rev,
            mut facts_rev,
        } = self;
        let written = fm
            .write_blocks_with(&blocks, keep_backup, on_bytes.as_ref())
            .map_err(|d| SaveErr::Io(IoCause::other(d.to_string())))?;
        rev[side] = fm.rev();
        facts_rev[side] = fm.facts_rev();
        let rebuild = written.is_some();
        let new_aligner = if rebuild {
            let pair = if side == 0 {
                other.as_ref().map(|o| (Arc::clone(fm.lines()), Arc::clone(o.lines())))
            } else {
                other.as_ref().map(|o| (Arc::clone(o.lines()), Arc::clone(fm.lines())))
            };
            match pair {
                Some((l, r)) => {
                    let grid = align(&l.lines, &r.lines, &align_options);
                    let mut al = Aligner::new([l, r], grid).with_rules(align_options);
                    if let Some(c) = carry.as_ref() {
                        al.adopt_side_edits(c);
                    }
                    Some(al)
                }
                None => None,
            }
        } else {
            None
        };
        let sides = if side == 0 {
            [Some(fm), other]
        } else {
            [other, Some(fm)]
        };
        Ok(SaveDone {
            side,
            written,
            sides,
            rev,
            facts_rev,
            rebuild,
            new_aligner,
        })
    }
}

/// 外部改动探测作业（后台跑 `FileManager::check_modified`，只读 mtime/size）。
pub struct HeartbeatJob {
    sides: [Option<FileManager>; 2],
}

impl PageSession {
    pub fn heartbeat_job(&self) -> HeartbeatJob {
        HeartbeatJob {
            sides: [self.sides[0].clone(), self.sides[1].clone()],
        }
    }
}

impl HeartbeatJob {
    pub fn run(self) -> Vec<(usize, u64)> {
        let mut out = Vec::new();
        for side in 0..2 {
            if let Some(fm) = self.sides[side].as_ref() {
                if let Some(mt) = fm.check_modified() {
                    out.push((side, mt));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod async_tests {
    use super::*;

    fn assert_send<T: Send>() {}

    #[test]
    fn async_jobs_are_send() {
        assert_send::<PageSession>();
        assert_send::<PreparedOpen>();
        assert_send::<ReloadBatchJob>();
        assert_send::<ReloadBatchDone>();
        assert_send::<SaveJob>();
        assert_send::<SaveDone>();
        assert_send::<HeartbeatJob>();
    }

    #[test]
    fn reload_batch_in_memory_matches_sync_semantics() {
        let mut s = PageSession::new();
        s.attach_file(0, FileManager::from_parts("a", "x\ny\n")).unwrap();
        s.attach_file(1, FileManager::from_parts("b", "x\nz\n")).unwrap();
        let before_rev = s.rev(0);
        let job = s.begin_reload_batch(&[0], ReloadReason::UserReload);
        let done = job.run();
        let outcomes = s.finish_reload_batch(done);
        assert_eq!(outcomes.len(), 1);
        let (side, res) = &outcomes[0];
        assert_eq!(*side, 0);
        let out = res.as_ref().unwrap();
        assert!(!out.changed, "内存文件没有变化");
        assert_eq!(out.note.reason, ReloadReason::UserReload);
        assert!(s.rev(0) > before_rev, "UserReload 版本前进");
        assert!(s.aligner().is_ok(), "两侧齐仍可对齐");
    }

    #[test]
    fn reload_batch_missing_side_reports_error_without_side_effect() {
        let s = PageSession::new();
        let job = s.begin_reload_batch(&[1], ReloadReason::ExternalChange);
        let done = job.run();
        assert_eq!(done.outcomes.len(), 1);
        assert!(done.outcomes[0].1.is_err());
    }

    #[test]
    fn heartbeat_job_in_memory_never_reports_modified() {
        let mut s = PageSession::new();
        s.attach_file(0, FileManager::from_parts("a", "x\n")).unwrap();
        let job = s.heartbeat_job();
        assert!(job.run().is_empty());
    }
}
