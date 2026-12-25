//! 内存假文件系统（**两个驱动的判据共用这一份**）。
//!
//! 为什么需要它：备份失败、回滚也失败、取消、回收站不可用、跨卷剪切这些局面
//! 在真磁盘上造不出来（要改权限 / 塞满盘 / 找一块 U 盘）。而它们恰恰是最需要
//! 证的那几条——"原文件不会丢"不能靠手点。
//!
//! 为什么放在地基而不是各驱动各写一份：旧栈两个驱动各带一套假盘，第二套少实现
//! 一个接口就悄悄不测那条路径。这里一份，`OpFs` 加方法时只有一个地方要补。
//!
//! 只在测试里编进来（`#[cfg(test)]`），不占发布产物。

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};

use crate::cancel::CancelToken;
use crate::fileops::BACKUP_MARK;
use crate::fileops::{CopyError, EntryAttr, OpFs, RecycleOutcome, RecycleReason, RecycleReceipt};

/// 假盘回收站里一条被删项的快照（还原时原样放回）。
#[derive(Default, Clone)]
struct TrashEntry {
    files: Vec<(String, Vec<u8>, i64)>,
    dirs: Vec<String>,
}

#[derive(Default)]
pub struct MemFs {
    pub files: RefCell<BTreeMap<String, Vec<u8>>>,
    pub dirs: RefCell<BTreeSet<String>>,
    pub mtime: RefCell<BTreeMap<String, i64>>,
    pub read_only: RefCell<BTreeSet<String>>,
    /// 这些路径"改不了名"（源路径精确匹配）。
    pub fail_rename_from: RefCell<BTreeSet<String>>,
    /// 这些路径"删不掉"（精确匹配）。
    pub fail_remove: RefCell<BTreeSet<String>>,
    pub fail_copy: Cell<bool>,
    pub sizes: RefCell<BTreeMap<String, u64>>,
    pub space: Cell<Option<(u64, u64)>>,
    /// 每写一个字节记一次，用来证"预演一个字节都没写"。
    pub writes: Cell<usize>,
    /// 被声明成"独立卷"的路径前缀。为空时**全部同卷**（默认）。
    pub volumes: RefCell<Vec<String>>,
    /// 这台"机器"有没有回收站。默认没有 —— 删除的默认结局是
    /// [`RecycleOutcome::Unavailable`]，正是要证的那条（"绝不静默降级"）。
    pub has_recycle: Cell<bool>,
    /// 进过回收站的路径（盘上已经不在，但测试仍能查到）。
    pub recycled: RefCell<BTreeSet<String>>,
    /// 回收站里的内容快照（按凭据 key 索引）：`restore_recycled` 靠它放回去。
    pub trash: RefCell<BTreeMap<String, TrashEntry>>,
    /// 凭据 key 的自增序号（同一路径删两次也不撞 key）。
    next_trash: Cell<u64>,
}

impl MemFs {
    pub fn new() -> Self {
        Self {
            space: Cell::new(None),
            ..Default::default()
        }
    }

    /// 带一对比较根的假盘（`/L` 与 `/R`）。**路径一律用 `/`**：
    /// core 的判据与 `join_rel` 都认它，假盘不必模拟 Windows 的反斜线。
    pub fn with_pair() -> Self {
        let fs = Self::new();
        fs.dir("/L").dir("/R");
        fs
    }

    pub fn file(&self, path: &str, body: &[u8], mtime: i64) -> &Self {
        // 真磁盘上文件必然在某个目录里，假盘照办：少了这一步，"忘了建父目录"的
        // 用例会得到与真机不同的结论（`attr` 说目录不存在 → 整条被判 Missing）。
        self.ensure_parent_dirs(path);
        self.files
            .borrow_mut()
            .insert(path.to_string(), body.to_vec());
        self.mtime.borrow_mut().insert(path.to_string(), mtime);
        self
    }

    /// 补齐 `path` 的所有祖先目录（含卷根那一级）。
    fn ensure_parent_dirs(&self, path: &str) {
        let Some(parent) = path.rfind('/') else {
            return;
        };
        let mut d = self.dirs.borrow_mut();
        let mut cur = String::new();
        for seg in path[..parent].split('/').filter(|s| !s.is_empty()) {
            cur.push('/');
            cur.push_str(seg);
            d.insert(cur.clone());
        }
    }

    pub fn dir(&self, path: &str) -> &Self {
        self.dirs.borrow_mut().insert(path.to_string());
        self
    }

    /// 声明这个路径的**报告大小**（不真分配）。造"大文件"只为了算磁盘预检。
    pub fn sized(&self, path: &str, size: u64) -> &Self {
        self.sizes.borrow_mut().insert(path.to_string(), size);
        self
    }

    /// 声明一个独立卷（带上末尾 `/`，与根同形）。
    pub fn volume(&self, prefix: &str) -> &Self {
        self.volumes.borrow_mut().push(prefix.to_string());
        self
    }

    pub fn with_recycle(&self) -> &Self {
        self.has_recycle.set(true);
        self
    }

    pub fn body(&self, path: &str) -> Option<Vec<u8>> {
        self.files.borrow().get(path).cloned()
    }

    pub fn has(&self, path: &str) -> bool {
        self.files.borrow().contains_key(path) || self.dirs.borrow().contains(path)
    }

    /// 盘上所有 `.pcbak_` 文件（判"备份该删的删了、该留的留着"）。
    pub fn backups(&self) -> Vec<String> {
        self.files
            .borrow()
            .keys()
            .chain(self.dirs.borrow().iter())
            .filter(|p| p.contains(BACKUP_MARK))
            .cloned()
            .collect()
    }

    /// 某个路径下面（含自己）还剩哪些文件。
    pub fn files_under(&self, prefix: &str) -> Vec<String> {
        let p = if prefix.ends_with('/') {
            prefix.to_string()
        } else {
            format!("{prefix}/")
        };
        self.files
            .borrow()
            .keys()
            .filter(|k| *k == prefix || k.starts_with(&p))
            .cloned()
            .collect()
    }

    /// 这个路径属于哪个卷（没有声明过的卷 → `None`，与另一个 `None` 判同卷）。
    fn volume_of(&self, path: &str) -> Option<String> {
        self.volumes
            .borrow()
            .iter()
            .filter(|v| path.starts_with(v.as_str()))
            .max_by_key(|v| v.len())
            .cloned()
    }
}

impl OpFs for MemFs {
    fn attr(&self, path: &str) -> EntryAttr {
        if let Some(body) = self.files.borrow().get(path) {
            let declared = self.sizes.borrow().get(path).copied();
            return EntryAttr {
                exists: true,
                is_dir: false,
                size: declared.unwrap_or(body.len() as u64),
                mtime: *self.mtime.borrow().get(path).unwrap_or(&0),
                read_only: self.read_only.borrow().contains(path),
            };
        }
        if self.dirs.borrow().contains(path) {
            return EntryAttr {
                exists: true,
                is_dir: true,
                size: 0,
                mtime: *self.mtime.borrow().get(path).unwrap_or(&0),
                read_only: false,
            };
        }
        EntryAttr::default()
    }

    fn list(&self, dir: &str) -> Vec<(String, bool)> {
        let prefix = format!("{dir}/");
        let mut out: BTreeMap<String, bool> = BTreeMap::new();
        for p in self.files.borrow().keys() {
            if let Some(rest) = p.strip_prefix(&prefix) {
                if !rest.contains('/') {
                    out.insert(rest.to_string(), false);
                }
            }
        }
        for p in self.dirs.borrow().iter() {
            if let Some(rest) = p.strip_prefix(&prefix) {
                if !rest.contains('/') {
                    out.insert(rest.to_string(), true);
                }
            }
        }
        out.into_iter().collect()
    }

    fn copy_file(
        &self,
        src: &str,
        dst: &str,
        cancel: &CancelToken,
        _on_progress: &mut dyn FnMut(u64, u64),
    ) -> Result<u64, CopyError> {
        if cancel.is_cancelled() {
            return Err(CopyError::Cancelled);
        }
        if self.fail_copy.get() {
            return Err(CopyError::Io(crate::IoCause::with_kind(crate::IoKind::Other, "磁盘写入失败（注入）")));
        }
        let Some(body) = self.body(src) else {
            return Err(CopyError::Io(crate::IoCause::with_kind(crate::IoKind::NotFound, "源不存在")));
        };
        self.writes.set(self.writes.get() + body.len());
        self.files.borrow_mut().insert(dst.to_string(), body.clone());
        Ok(body.len() as u64)
    }

    fn force_dir(&self, dir: &str) -> bool {
        let mut d = self.dirs.borrow_mut();
        // 建中间层，与 create_dir_all 同口径。
        let mut cur = String::new();
        for seg in dir.split('/').filter(|s| !s.is_empty()) {
            cur.push('/');
            cur.push_str(seg);
            d.insert(cur.clone());
        }
        true
    }

    fn rename(&self, src: &str, dst: &str) -> bool {
        if self.fail_rename_from.borrow().contains(src) {
            return false;
        }
        let file = self.files.borrow_mut().remove(src);
        let dir = self.dirs.borrow_mut().remove(src);
        if file.is_none() && !dir {
            return false;
        }
        if let Some(b) = file {
            self.files.borrow_mut().insert(dst.to_string(), b);
        }
        if dir {
            self.dirs.borrow_mut().insert(dst.to_string());
        }
        // 先取出再写：`if let Some(t) = map.borrow_mut().remove(..)` 的临时借用
        // 会活到整个块结束，块里再 borrow_mut 就是 "already borrowed"。
        let t = self.mtime.borrow_mut().remove(src);
        if let Some(t) = t {
            self.mtime.borrow_mut().insert(dst.to_string(), t);
        }
        true
    }

    fn remove_file(&self, path: &str) -> bool {
        if self.fail_remove.borrow().contains(path) {
            return false;
        }
        let had = self.files.borrow_mut().remove(path).is_some();
        self.mtime.borrow_mut().remove(path);
        had
    }

    fn remove_dir(&self, dir: &str) -> bool {
        if self.fail_remove.borrow().contains(dir) {
            return false;
        }
        // 非空目录删不掉：真磁盘的行为，假盘不能比它宽容。
        if !self.list(dir).is_empty() {
            return false;
        }
        self.dirs.borrow_mut().remove(dir)
    }

    fn set_writable(&self, path: &str, writable: bool) -> bool {
        let mut ro = self.read_only.borrow_mut();
        if writable {
            ro.remove(path);
        } else {
            ro.insert(path.to_string());
        }
        true
    }

    fn set_mtime(&self, path: &str, unix_secs: i64) -> bool {
        self.mtime.borrow_mut().insert(path.to_string(), unix_secs);
        true
    }

    fn space(&self, _dir: &str) -> Option<(u64, u64)> {
        self.space.get()
    }

    fn same_volume(&self, a: &str, b: &str) -> bool {
        self.volume_of(a) == self.volume_of(b)
    }

    fn recycle_available(&self, _path: &str) -> Option<RecycleReason> {
        if self.has_recycle.get() {
            None
        } else {
            Some(RecycleReason::Removable)
        }
    }

    fn recycle(&self, path: &str) -> RecycleOutcome {
        self.recycle_with_receipt(path).0
    }

    fn recycle_with_receipt(&self, path: &str) -> (RecycleOutcome, Option<RecycleReceipt>) {
        if !self.has_recycle.get() {
            return (RecycleOutcome::Unavailable(RecycleReason::Removable), None);
        }
        let mut snap = TrashEntry::default();
        if self.attr(path).is_dir {
            // 目录整棵进"回收站"：从盘上摘掉它和它下面的一切，先把内容留一份快照。
            let prefix = format!("{path}/");
            let keys: Vec<String> = self
                .files
                .borrow()
                .keys()
                .filter(|k| *k == path || k.starts_with(&prefix))
                .cloned()
                .collect();
            for k in keys {
                if let Some(b) = self.files.borrow_mut().remove(&k) {
                    let mt = self.mtime.borrow_mut().remove(&k).unwrap_or(0);
                    snap.files.push((k, b, mt));
                }
            }
            let dkeys: Vec<String> = self
                .dirs
                .borrow()
                .iter()
                .filter(|k| *k == path || k.starts_with(&prefix))
                .cloned()
                .collect();
            for k in dkeys {
                self.dirs.borrow_mut().remove(&k);
                snap.dirs.push(k);
            }
        } else if let Some(b) = self.files.borrow_mut().remove(path) {
            let mt = self.mtime.borrow_mut().remove(path).unwrap_or(0);
            snap.files.push((path.to_string(), b, mt));
        } else {
            return (RecycleOutcome::Failed, None);
        }
        self.recycled.borrow_mut().insert(path.to_string());
        let seq = self.next_trash.get() + 1;
        self.next_trash.set(seq);
        let key = format!("trash:{seq}");
        self.trash.borrow_mut().insert(key.clone(), snap);
        let rcpt = RecycleReceipt {
            rel: String::new(),
            original: path.to_string(),
            info: key.clone(),
            data: key,
        };
        (RecycleOutcome::Recycled, Some(rcpt))
    }

    fn recycled_ok(&self, receipt: &RecycleReceipt) -> bool {
        self.trash.borrow().contains_key(&receipt.info) && !self.has(&receipt.original)
    }

    fn restore_recycled(&self, receipt: &RecycleReceipt) -> bool {
        if self.has(&receipt.original) {
            return false;
        }
        let Some(snap) = self.trash.borrow_mut().remove(&receipt.info) else {
            return false;
        };
        self.ensure_parent_dirs(&receipt.original);
        for d in &snap.dirs {
            self.dirs.borrow_mut().insert(d.clone());
        }
        for (p, b, mt) in &snap.files {
            self.files.borrow_mut().insert(p.clone(), b.clone());
            self.mtime.borrow_mut().insert(p.clone(), *mt);
        }
        self.recycled.borrow_mut().remove(&receipt.original);
        true
    }
}
