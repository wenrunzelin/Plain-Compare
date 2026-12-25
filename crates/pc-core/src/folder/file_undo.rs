//! **操作成功后的「一步撤销」**（2026-12-25 搭档定，D123）。
//!
//! 失败/取消的回滚在 `fileops` 里（`.pcbak_` 备份与还原）；本模块只管
//! **成功之后**能不能往回退一步，以及怎么退：
//!
//! | 原操作 | 撤销动作 | 前置校验 |
//! |---|---|---|
//! | 改名 | 改回原名 | 新名还在、原名空着 |
//! | 复制新增（同步/粘贴） | 删除新建的文件与目录 | 副本没被改过、原文件还在 |
//! | 跨卷剪切（复制后删源） | 先搬回源侧，再删目标副本 | 副本没改、原位空着、源卷空间够 |
//! | 同卷剪切（改名搬家） | 改名回原处 | 目标还在、原位空着 |
//! | 删除进回收站 | 按凭据从回收站还原 | 条目还在、原位空着 |
//!
//! 这里**只做逆操作本身**（计划只读、执行写盘）；「只保留最近一次」「混合批次
//! 整批不给撤销」「操作前分栏提示」都在界面/控制器层定，本模块不掺业务策略之外的东西。

use crate::cancel::CancelToken;
use crate::fileops::{
    join_rel, parent_dir_of, parent_rel, safe_copy_file_with_backup, CopyOutcome, CreatedDir,
    CreatedFile, Failure, FailureKind, MovedItem, OpFs, RecycleReceipt,
};
use crate::lang::keys;
use crate::Msg;

/// 撤销要执行的动作（原操作成功后留下的事实）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoAction {
    /// 改名：`root/old_rel` → `root/new_rel`；撤销 = 改回 `old_rel`。
    Rename {
        root: String,
        old_rel: String,
        new_rel: String,
    },
    /// 新增类（同步复制 / 对齐复制 / 跨卷剪切）：
    ///
    /// - `move_back == false`：删掉本次新建的文件与目录（先校验副本没改、原文件还在）；
    /// - `move_back == true`：跨卷剪切——先把副本搬回 `src_root`（查空间），
    ///   全部搬回成功后再删目标侧副本。
    CopyNew {
        src_root: String,
        dst_root: String,
        files: Vec<CreatedFile>,
        dirs: Vec<CreatedDir>,
        move_back: bool,
        bytes: u64,
    },
    /// 同卷剪切：把条目从 `dst_root` 改名回 `src_root`。
    Move {
        src_root: String,
        dst_root: String,
        items: Vec<MovedItem>,
    },
    /// 删除进回收站：按凭据逐条还原。
    Delete {
        root: String,
        receipts: Vec<RecycleReceipt>,
    },
}

/// 一步撤销记录：动作 + 撤销成功后要局部刷新的 rel 集合。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoRecord {
    pub action: UndoAction,
    pub affected: Vec<String>,
}

/// 受影响的 rel 直接记条目自身的相对路径（不是父目录）：`refresh_scoped` 会把
/// 空串/空集合折成「没有要刷的」——顶层条目只给父目录 `""` 等于没刷（2026-12-25 实测踩到）。
fn push_rel(affected: &mut Vec<String>, rel: &str) {
    if rel.is_empty() {
        return;
    }
    if !affected.iter().any(|x| x == rel) {
        affected.push(rel.to_string());
    }
}

impl UndoRecord {
    pub fn rename(
        root: impl Into<String>,
        old_rel: impl Into<String>,
        new_rel: impl Into<String>,
    ) -> Self {
        let old_rel = old_rel.into();
        let new_rel = new_rel.into();
        let mut affected = Vec::new();
        if !affected.iter().any(|x| *x == old_rel) {
            affected.push(old_rel.clone());
        }
        if !affected.iter().any(|x| *x == new_rel) {
            affected.push(new_rel.clone());
        }
        Self {
            action: UndoAction::Rename {
                root: root.into(),
                old_rel,
                new_rel,
            },
            affected,
        }
    }

    pub fn copy_new(
        src_root: impl Into<String>,
        dst_root: impl Into<String>,
        files: Vec<CreatedFile>,
        dirs: Vec<CreatedDir>,
        move_back: bool,
    ) -> Self {
        let bytes = files.iter().map(|f| f.size).sum();
        let mut affected = Vec::new();
        for f in &files {
            push_rel(&mut affected, &f.dst_rel);
            if move_back {
                push_rel(&mut affected, &f.src_rel);
            }
        }
        for d in &dirs {
            push_rel(&mut affected, &d.dst_rel);
            if move_back {
                push_rel(&mut affected, &d.src_rel);
            }
        }
        Self {
            action: UndoAction::CopyNew {
                src_root: src_root.into(),
                dst_root: dst_root.into(),
                files,
                dirs,
                move_back,
                bytes,
            },
            affected,
        }
    }

    pub fn move_items(
        src_root: impl Into<String>,
        dst_root: impl Into<String>,
        items: Vec<MovedItem>,
    ) -> Self {
        let mut affected = Vec::new();
        for it in &items {
            push_rel(&mut affected, &it.src_rel);
            push_rel(&mut affected, &it.dst_rel);
        }
        Self {
            action: UndoAction::Move {
                src_root: src_root.into(),
                dst_root: dst_root.into(),
                items,
            },
            affected,
        }
    }

    pub fn delete(root: impl Into<String>, receipts: Vec<RecycleReceipt>) -> Self {
        let mut affected = Vec::new();
        for r in &receipts {
            if !r.rel.is_empty() && !affected.iter().any(|x| *x == r.rel) {
                affected.push(r.rel.clone());
            }
        }
        Self {
            action: UndoAction::Delete {
                root: root.into(),
                receipts,
            },
            affected,
        }
    }

    /// 稳定短名（dump / 判据读它，不读中文）。
    pub fn kind(&self) -> &'static str {
        match self.action {
            UndoAction::Rename { .. } => "rename",
            UndoAction::CopyNew { move_back: false, .. } => "copy_new",
            UndoAction::CopyNew { move_back: true, .. } => "move_back",
            UndoAction::Move { .. } => "move",
            UndoAction::Delete { .. } => "recycle",
        }
    }
}

/// 计划阶段拦下的一条：哪一项、为什么（键 + 参数，界面用 `i18n.m` 说）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoBlock {
    pub path: String,
    pub reason: Msg,
}

/// 撤销计划（纯只读核对）。`ok == false` 时执行阶段一个字节都不会动。
#[derive(Debug, Clone, Default)]
pub struct UndoPlan {
    pub ok: bool,
    pub blocks: Vec<UndoBlock>,
    /// 跨卷移回需要的字节数。
    pub bytes: u64,
}

impl UndoPlan {
    fn push(&mut self, path: impl Into<String>, reason: Msg) {
        let path = path.into();
        self.blocks.push(UndoBlock {
            path: path.clone(),
            reason: reason.with(path),
        });
    }
}

/// 撤销结果。`changed = true` 时界面要刷新（并让控制器清掉这一步撤销记录）。
#[derive(Debug, Clone, Default)]
pub struct UndoReport {
    pub ok: bool,
    pub changed: bool,
    pub affected: Vec<String>,
    /// 计划阶段就拦下：一条都没动盘（记录应保留，用户处理后还可以再试）。
    pub blocks: Vec<UndoBlock>,
    pub failures: Vec<Failure>,
}

/// 计划撤销：只读核对所有前提（不改盘、不建目录）。
pub fn plan_undo(fs: &dyn OpFs, record: &UndoRecord) -> UndoPlan {
    let mut plan = UndoPlan::default();
    match &record.action {
        UndoAction::Rename {
            root,
            old_rel,
            new_rel,
        } => {
            let new_path = join_rel(root, new_rel);
            let old_path = join_rel(root, old_rel);
            if !fs.attr(&new_path).exists {
                plan.push(new_path, Msg::new(keys::UNDO_BLOCK_RENAME_NEW_MISSING));
            }
            if fs.attr(&old_path).exists {
                plan.push(old_path, Msg::new(keys::UNDO_BLOCK_RENAME_OLD_OCCUPIED));
            }
        }
        UndoAction::CopyNew {
            src_root,
            dst_root,
            files,
            dirs,
            move_back,
            bytes,
        } => {
            if *move_back {
                // 跨卷剪切撤销：目标副本在且没改；源侧原位空着；源卷空间够。
                for f in files {
                    let dst = join_rel(dst_root, &f.dst_rel);
                    let a = fs.attr(&dst);
                    if !a.is_file() || a.size != f.size || a.mtime != f.mtime {
                        plan.push(dst, Msg::new(keys::UNDO_BLOCK_COPY_CHANGED));
                    }
                    let src = join_rel(src_root, &f.src_rel);
                    if fs.attr(&src).exists {
                        plan.push(src, Msg::new(keys::UNDO_BLOCK_MOVE_OCCUPIED));
                    }
                }
                for d in dirs {
                    let dp = join_rel(dst_root, &d.dst_rel);
                    if !fs.attr(&dp).is_dir {
                        plan.push(dp, Msg::new(keys::UNDO_BLOCK_COPY_CHANGED));
                    }
                    if !d.src_rel.is_empty() {
                        let sp = join_rel(src_root, &d.src_rel);
                        if fs.attr(&sp).exists {
                            plan.push(sp, Msg::new(keys::UNDO_BLOCK_MOVE_OCCUPIED));
                        }
                    }
                }
                if plan.blocks.is_empty() && *bytes > 0 {
                    if let Some((free, _total)) = fs.space(src_root) {
                        if free < *bytes {
                            plan.blocks.push(UndoBlock {
                                path: src_root.clone(),
                                reason: Msg::new(keys::UNDO_BLOCK_SPACE)
                                    .with(bytes.to_string())
                                    .with(free.to_string()),
                            });
                        }
                    }
                }
                plan.bytes = *bytes;
            } else {
                // 复制新增撤销：副本没改、原文件还在；新建目录里没有别的多出来的东西。
                for f in files {
                    let dst = join_rel(dst_root, &f.dst_rel);
                    let a = fs.attr(&dst);
                    if !a.is_file() || a.size != f.size || a.mtime != f.mtime {
                        plan.push(dst, Msg::new(keys::UNDO_BLOCK_COPY_CHANGED));
                    }
                    let src = join_rel(src_root, &f.src_rel);
                    if !fs.attr(&src).is_file() {
                        plan.push(src, Msg::new(keys::UNDO_BLOCK_SOURCE_MISSING));
                    }
                }
                for d in dirs {
                    let dp = join_rel(dst_root, &d.dst_rel);
                    if !fs.attr(&dp).is_dir {
                        plan.push(dp, Msg::new(keys::UNDO_BLOCK_COPY_CHANGED));
                        continue;
                    }
                    let mut dirty = false;
                    for (name, _is_dir) in fs.list(&dp) {
                        let child = if d.dst_rel.is_empty() {
                            name.clone()
                        } else {
                            format!("{}/{}", d.dst_rel, name)
                        };
                        let known = files.iter().any(|f| f.dst_rel == child)
                            || dirs.iter().any(|x| x.dst_rel == child);
                        if !known {
                            dirty = true;
                            break;
                        }
                    }
                    if dirty {
                        plan.push(dp, Msg::new(keys::UNDO_BLOCK_DIR_DIRTY));
                    }
                }
            }
        }
        UndoAction::Move {
            src_root,
            dst_root,
            items,
        } => {
            for it in items {
                let dst = join_rel(dst_root, &it.dst_rel);
                let a = fs.attr(&dst);
                if !a.exists || a.is_dir != it.is_dir {
                    plan.push(dst, Msg::new(keys::UNDO_BLOCK_MOVE_MISSING));
                }
                let src = join_rel(src_root, &it.src_rel);
                if fs.attr(&src).exists {
                    plan.push(src, Msg::new(keys::UNDO_BLOCK_MOVE_OCCUPIED));
                }
            }
        }
        UndoAction::Delete { receipts, .. } => {
            for r in receipts {
                if !fs.recycled_ok(r) {
                    plan.push(r.original.clone(), Msg::new(keys::UNDO_BLOCK_RECYCLE_GONE));
                }
            }
        }
    }
    plan.ok = plan.blocks.is_empty();
    plan
}

fn fail(rel: &str, key: &'static str, path: &str) -> Failure {
    Failure::new(
        rel.to_string(),
        FailureKind::UndoFailed,
        Msg::new(key).with(path.to_string()),
    )
}

fn by_depth_desc(dirs: &[CreatedDir]) -> Vec<&CreatedDir> {
    let mut v: Vec<&CreatedDir> = dirs.iter().collect();
    v.sort_by(|a, b| {
        b.dst_rel
            .matches('/')
            .count()
            .cmp(&a.dst_rel.matches('/').count())
            .then_with(|| b.dst_rel.cmp(&a.dst_rel))
    });
    v
}

/// 执行撤销：先 `plan_undo`（不通过就一条都不动），再按动作做逆操作。
///
/// 中途失败不会把已经做完的回滚回去（那会把"还原出来的源文件"再删一次）；
/// 如实置 `ok=false`、带出失败明细，`changed` 仍为真——盘上已经变了，界面要刷新。
pub fn execute_undo(fs: &dyn OpFs, record: &UndoRecord) -> UndoReport {
    let plan = plan_undo(fs, record);
    let mut rep = UndoReport {
        ok: false,
        changed: false,
        affected: record.affected.clone(),
        blocks: plan.blocks,
        failures: Vec::new(),
    };
    if !plan.ok {
        return rep;
    }
    match &record.action {
        UndoAction::Rename {
            root,
            old_rel,
            new_rel,
        } => {
            let new_path = join_rel(root, new_rel);
            let old_path = join_rel(root, old_rel);
            if fs.rename(&new_path, &old_path) {
                rep.changed = true;
                rep.ok = true;
            } else {
                rep.failures
                    .push(fail(old_rel, keys::ERR_UNDO_RENAME_FAILED, &old_path));
            }
        }
        UndoAction::CopyNew {
            src_root: _,
            dst_root,
            files,
            dirs,
            move_back: false,
            ..
        } => {
            // 1) 删新建的文件；2) 删新建的目录（深的先删）。任一失败即停、如实报。
            for f in files {
                let p = join_rel(dst_root, &f.dst_rel);
                if fs.remove_file(&p) {
                    rep.changed = true;
                } else {
                    rep.failures
                        .push(fail(&f.dst_rel, keys::ERR_UNDO_DELETE_FAILED, &p));
                    break;
                }
            }
            if rep.failures.is_empty() {
                for d in by_depth_desc(dirs) {
                    let p = join_rel(dst_root, &d.dst_rel);
                    if fs.remove_dir(&p) {
                        rep.changed = true;
                    } else {
                        rep.failures
                            .push(fail(&d.dst_rel, keys::ERR_UNDO_DIR_FAILED, &p));
                        break;
                    }
                }
            }
            rep.ok = rep.failures.is_empty();
        }
        UndoAction::CopyNew {
            src_root,
            dst_root,
            files,
            dirs,
            move_back: true,
            ..
        } => {
            // 1) 回建源侧目录（只建原来属于源侧的那些）；2) 文件搬回；
            // 3) 全部搬回成功后才删目标副本。
            let mut dirs_asc: Vec<&CreatedDir> = dirs.iter().collect();
            dirs_asc.sort_by(|a, b| {
                a.src_rel
                    .matches('/')
                    .count()
                    .cmp(&b.src_rel.matches('/').count())
                    .then_with(|| a.src_rel.cmp(&b.src_rel))
            });
            for d in dirs_asc.iter().filter(|d| !d.src_rel.is_empty()) {
                let p = join_rel(src_root, &d.src_rel);
                if fs.force_dir(&p) {
                    if !fs.attr(&p).exists {
                        rep.failures
                            .push(fail(&d.src_rel, keys::ERR_UNDO_DIR_FAILED, &p));
                        break;
                    }
                } else {
                    rep.failures
                        .push(fail(&d.src_rel, keys::ERR_UNDO_DIR_FAILED, &p));
                    break;
                }
            }
            if rep.failures.is_empty() {
                for f in files {
                    let from = join_rel(dst_root, &f.dst_rel);
                    let to = join_rel(src_root, &f.src_rel);
                    let parent = parent_dir_of(&to).to_string();
                    let _ = fs.force_dir(&parent);
                    let cancel = CancelToken::new();
                    let (outcome, _backup) = safe_copy_file_with_backup(
                        fs,
                        &from,
                        &to,
                        "undo",
                        &cancel,
                        &mut |_d, _t| {},
                        true,
                    );
                    match outcome {
                        CopyOutcome::Ok => rep.changed = true,
                        _ => {
                            rep.failures
                                .push(fail(&f.src_rel, keys::ERR_UNDO_COPY_FAILED, &to));
                            break;
                        }
                    }
                }
            }
            if rep.failures.is_empty() {
                for f in files {
                    let p = join_rel(dst_root, &f.dst_rel);
                    if fs.remove_file(&p) {
                        rep.changed = true;
                    } else {
                        rep.failures
                            .push(fail(&f.dst_rel, keys::ERR_UNDO_DELETE_FAILED, &p));
                        break;
                    }
                }
            }
            if rep.failures.is_empty() {
                for d in by_depth_desc(dirs) {
                    let p = join_rel(dst_root, &d.dst_rel);
                    if fs.remove_dir(&p) {
                        rep.changed = true;
                    } else {
                        rep.failures
                            .push(fail(&d.dst_rel, keys::ERR_UNDO_DIR_FAILED, &p));
                        break;
                    }
                }
            }
            rep.ok = rep.failures.is_empty();
        }
        UndoAction::Move {
            src_root,
            dst_root,
            items,
        } => {
            for it in items {
                let from = join_rel(dst_root, &it.dst_rel);
                let to = join_rel(src_root, &it.src_rel);
                let parent = parent_dir_of(&to).to_string();
                let _ = fs.force_dir(&parent);
                if fs.rename(&from, &to) {
                    rep.changed = true;
                } else {
                    rep.failures
                        .push(fail(&it.src_rel, keys::ERR_UNDO_MOVE_FAILED, &to));
                    break;
                }
            }
            rep.ok = rep.failures.is_empty();
        }
        UndoAction::Delete { root, receipts } => {
            for r in receipts {
                let parent = join_rel(root, parent_rel(&r.rel));
                let _ = fs.force_dir(&parent);
                if fs.restore_recycled(r) {
                    rep.changed = true;
                } else {
                    rep.failures
                        .push(fail(&r.rel, keys::ERR_UNDO_RESTORE_FAILED, &r.original));
                    break;
                }
            }
            rep.ok = rep.failures.is_empty();
        }
    }
    rep
}

#[cfg(test)]
mod tests;
