//! **文件模块门面 `FileManager`**（D 组第一块，2026-12-15）。
//!
//! 对外只有这一个名字：每一侧（第 0 栏 / 第 1 栏）一个实例。
//! 按契约（`docs/文本比较页/模块契约/文件模块.md`）：
//!
//! - `open(path) -> Opened { lines: Arc<Lines>, facts, rev }`：读、解码、切行、出事实；
//! - `write_blocks(&[(块号, content)])`：只写**编辑过的块**（整篇文件只有第 1 块）；
//!   `content` 是文本（含行尾），**编码由本模块按打开时判定做**（先编码还是先拼毛刺由它定）；
//!   未编辑 → 空表（不写盘）；块号不是 1 → 分块写回尚未实现，明确报错；
//! - `reload()`：外部改动后重读、重切行，产新 `Arc<Lines>`；
//! - 事实只给**窄问句**（编码/行数/字节/行尾汇总/只读/mtime/两个版本号）。
//!
//! 已知代价（契约里写明的）：整块文本写回会**重新编码块内未改行**（GBK/UTF-16 有残留风险）；
//! "未改字节逐字节不变"只对**未编辑块**成立。

use std::path::Path;
use std::sync::Arc;

use pc_core::text::contract::{
    Encoding, FileFacts, FileMeta, ReloadReason, ReloadNote,
};
use pc_core::text::file::facts_from_lines;
use pc_core::text::lines::Lines;

use crate::format::OpenError;
use crate::text_load::Detected;

/// 打开一个文件之后的成品（行表快照 + 事实 + 版本）。
#[derive(Debug, Clone)]
pub struct Opened {
    pub lines: Arc<Lines>,
    pub facts: FileFacts,
    pub rev: u64,
}

/// 重读的结果：有没有变、新旧版本、以及留痕（`ReloadNote`）。
#[derive(Debug, Clone)]
pub struct ReloadOutcome {
    pub changed: bool,
    pub note: ReloadNote,
}

/// 写回的结果：写后的文件字节数 + 新版本号。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Written {
    pub bytes: u64,
    pub rev: u64,
}

/// 文件模块门面：一侧一个实例。
#[derive(Debug, Clone)]
pub struct FileManager {
    path: String,
    facts: FileFacts,
    lines: Arc<Lines>,
    rev: u64,
    facts_rev: u64,
    /// 本侧文件的载入上限（字节）：打开时给定，重载同样守住。
    /// 超过它直接 `OpenError::TooLarge`（PlainCompare 文本比较页只有整篇一条路）。
    cap: u64,
    /// 只在测试里给定：不真读盘（见 [`FileManager::from_parts`]）。
    in_memory: bool,
}

impl FileManager {
    /// 打开：读、解码、切行、出事实。整篇读（PlainCompare 没有分块文件）。
    ///
    /// 上限取文本比较页的单侧上限 [`pc_core::text_rules::TEXT_LOAD_MAX_BYTES`]（128 MB）；
    /// 想要别的上限走 [`Self::open_with_cap`]（会话可按自己的设置给）。
    ///
    /// 失败给结构化的 [`OpenError`]（编号 + 文案键 + 参数），界面按 `AppError::msg` 渲染。
    pub fn open(path: &str) -> Result<Self, OpenError> {
        Self::open_with_cap(path, pc_core::text_rules::TEXT_LOAD_MAX_BYTES)
    }

    /// 同 [`Self::open`]，但载入上限由调用方给（= 本会话的 `text.chunk_mb` 字节数）。
    ///
    /// 上限收在文件门面这一处：超过 `cap` 的文件在 `std::fs::metadata` 之后立刻
    /// `TooLarge`，**不会**进 `std::fs::read`（130 MB 的文件不该先读进来再报错）。
    pub fn open_with_cap(path: &str, cap: u64) -> Result<Self, OpenError> {
        let o = crate::format::open_file_with_cap(path, cap)?;
        let meta = FileMeta {
            path: path.to_string(),
            plugin: o.plugin.to_string(),
            bytes: o.bytes,
            encoding: o.encoding.to_contract(),
            has_bom: o.had_bom,
            codepage: o.codepage,
            readonly: crate::fs_write::is_read_only(path),
            mtime_ns: crate::fs_write::mtime_ms(path) as i128 * 1_000_000,
        };
        let facts = facts_from_lines(&o.lines, meta);
        Ok(Self {
            path: path.to_string(),
            facts,
            lines: Arc::new(o.lines),
            rev: 1,
            facts_rev: 1,
            cap,
            in_memory: false,
        })
    }

    /// 测试用：直接用内容造一个（不碰盘；`write_blocks` 只会更新内存与事实）。
    pub fn from_parts(path: &str, text: &str) -> Self {
        let lines = Lines::split(text);
        let meta = FileMeta {
            path: path.to_string(),
            plugin: "text".to_string(),
            bytes: text.len() as u64,
            encoding: Encoding::Utf8,
            ..Default::default()
        };
        let facts = facts_from_lines(&lines, meta);
        Self {
            path: path.to_string(),
            facts,
            lines: Arc::new(lines),
            rev: 1,
            facts_rev: 1,
            cap: pc_core::text_rules::TEXT_LOAD_MAX_BYTES,
            in_memory: true,
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// 当前行表快照（只读共享，`Arc`）。
    pub fn lines(&self) -> &Arc<Lines> {
        &self.lines
    }

    pub fn facts_snapshot(&self) -> &FileFacts {
        &self.facts
    }

    // ------------------------------------------------------------ 窄问句

    pub fn encoding(&self) -> Encoding {
        self.facts.encoding
    }

    pub fn line_count(&self) -> u32 {
        self.facts.lines
    }

    pub fn bytes(&self) -> u64 {
        self.facts.bytes
    }

    pub fn is_readonly(&self) -> bool {
        self.facts.readonly
    }

    pub fn mtime_ns(&self) -> i128 {
        self.facts.mtime_ns
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn facts_rev(&self) -> u64 {
        self.facts_rev
    }

    // ------------------------------------------------------------ 重读

    /// 重读（旧口径，测试/单侧调用）：按用户重载记，第 0 栏。
    pub fn reload(&mut self) -> Result<ReloadOutcome, OpenError> {
        self.reload_as(0, ReloadReason::UserReload)
    }

    /// 重读并留痕：外部改动后重读、重切行，产新 `Arc<Lines>`；旧的由持有者自然释放。
    ///
    /// `side` 与 `reason` 由调用方给（`ReloadNote` 要回答"哪一栏、为什么"）：
    /// 文件模块自己分不清"外部改动确认"与"用户点重新载入"，也不该猜。
    /// 耗时按整次重读实测（读盘 + 解码 + 切行）。
    pub fn reload_as(
        &mut self,
        side: usize,
        reason: ReloadReason,
    ) -> Result<ReloadOutcome, OpenError> {
        let t0 = std::time::Instant::now();
        let old_facts = self.facts.clone();
        let old_rev = self.rev;
        let fresh = if self.in_memory {
            None
        } else {
            // 重读守同一条上限：外部把文件换成超大后重载同样拒绝（不整篇读进来）。
            Some(Self::open_with_cap(&self.path, self.cap)?)
        };
        let changed = match &fresh {
            Some(f) => f.facts != old_facts,
            None => false,
        };
        if let Some(mut f) = fresh {
            f.rev = old_rev + 1;
            f.facts_rev = self.facts_rev + 1;
            *self = f;
        } else {
            self.rev += 1;
            self.facts_rev += 1;
        }
        let note = ReloadNote {
            side: side.min(1),
            reason,
            rev_before: old_rev,
            rev_after: self.rev,
            lines: self.facts.lines,
            bytes: self.facts.bytes,
            took_ms: t0.elapsed().as_millis().min(u32::MAX as u128) as u32,
        };
        Ok(ReloadOutcome { changed, note })
    }

    /// **检测文件是否被外部修改**（心跳/激活/保存前问它）：改了给新的修改时间（ns），
    /// 没改给 `None`。
    ///
    /// 判据：磁盘 mtime 或大小与记下的事实不一致即算改过（单比 mtime 在 FAT 的 2 秒粒度上
    /// 会漏；大小一并比）；内存造的文件（`from_parts`）永远 `None`。
    pub fn check_modified(&self) -> Option<u64> {
        if self.in_memory {
            return None;
        }
        let mt = crate::fs_write::mtime_ms(&self.path) as i128 * 1_000_000;
        let size = crate::fs_write::file_size(&self.path);
        let changed = mt != self.facts.mtime_ns || size != Some(self.facts.bytes);
        if changed {
            Some((mt.max(0) as u64))
        } else {
            None
        }
    }

    // ------------------------------------------------------------ 写回

    /// 写回**编辑过的块**：`[(块号, content)]`，`content` 为文本（含行尾）。
    ///
    /// - 空表 → 没有编辑，不写盘；
    /// - 整篇文件只有第 1 块：把 `content` 按打开时判定的编码编成字节 → 原子写；
    /// - 块号不是 1（分块写回）→ 明确报错（PlainCompare 未实现毛刺拼块）。
    pub fn write_blocks(&mut self, blocks: &[(u32, String)]) -> Result<Option<Written>, OpenError> {
        self.write_blocks_with(blocks, false, None)
    }

    /// 保存写盘（带「编辑过程中是否保留备份」与写盘字节进度）：
    /// 原文件先留 `<名>.pcbak_<纯数字>`，写成功后按策略删光/只留最早一份（见 `backup_policy`）。
    pub fn write_blocks_with(
        &mut self,
        blocks: &[(u32, String)],
        keep_backup: bool,
        on_bytes: Option<&crate::SaveBytesSink>,
    ) -> Result<Option<Written>, OpenError> {
        if blocks.is_empty() {
            return Ok(None);
        }
        if blocks.len() != 1 || blocks[0].0 != 1 {
            return Err(OpenError::Internal(format!(
                "write_blocks: only whole-file block 1 is supported, got {:?}",
                blocks.iter().map(|(b, _)| *b).collect::<Vec<_>>()
            )));
        }
        let content = &blocks[0].1;
        let enc = Detected::from_contract(self.facts.encoding);
        let encoded = crate::text_load::encode(content, enc, self.facts.codepage)
            .map_err(OpenError::SaveUnsupported)?;
        if !self.in_memory {
            crate::backup_policy::write_with_backup_policy(
                Path::new(&self.path),
                &encoded,
                keep_backup,
                on_bytes,
            )
            .map_err(|e| OpenError::WriteFailed(pc_core::IoCause::new(&e)))?;
        } else if let Some(cb) = on_bytes {
            let n = encoded.len() as u64;
            cb(0, n);
            cb(n, n);
        }
        // 写进去的就是"现在这一版"：行表与事实一起换。
        let new_lines = Lines::split(content);
        let meta = FileMeta {
            path: self.path.clone(),
            plugin: self.facts.plugin.clone(),
            bytes: encoded.len() as u64,
            encoding: self.facts.encoding,
            has_bom: self.facts.has_bom,
            codepage: self.facts.codepage,
            readonly: self.facts.readonly,
            mtime_ns: if self.in_memory {
                self.facts.mtime_ns
            } else {
                crate::fs_write::mtime_ms(&self.path) as i128 * 1_000_000
            },
        };
        self.facts = facts_from_lines(&new_lines, meta);
        self.lines = Arc::new(new_lines);
        self.rev += 1;
        self.facts_rev += 1;
        Ok(Some(Written {
            bytes: self.facts.bytes,
            rev: self.rev,
        }))
    }
}
