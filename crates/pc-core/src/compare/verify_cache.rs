//! 内容校验结果的**会话级缓存**。
//!
//! 二档（CRC32）与三档（逐字节比对）都要读文件内容，而大多数文件在两次刷新之间
//! 根本没变过。判据只有一条：**两侧的大小与修改时间都没变 ⇒ 上次验过的结论仍然成立**。
//!
//! 这就是一档用的那把尺子（时间 + 大小），所以缓存命中相当于把这一行降回一档。
//! 这是**明确的取舍**，不是偷偷优化：
//! - 正常复制 / 保存都会改 mtime，命中即"确实没动过"；
//! - 但工具保留 mtime 地改内容（`copy /b` 后再 utime、某些同步软件）会漏判。
//!   所以它必须能关（`config.toml` 的 `diff.verify_cache`），关掉就等于每次全验。
//!
//! 键里带**两侧**的路径、大小、时间：任何一侧变了就 miss，不会串。
//!
//! ## 存的是"结论"，不是"相同/不同"
//!
//! 条目里存整条 [`Verdict`]（含 `level_used` 与分辨率），因为二档和三档的结论
//! **强度不一样**：二档对 200MB 的文件只读了首/中/尾三块，那种"相同"撑不住三档
//! 要的全量结论。查表时按档位过滤（[`CacheEntry::usable_at`]）：
//! - **不同**可以用：CRC 不等就已经证明内容不等，更高档位不会反口；
//! - **相同**只能用"验到目标档位或更深"的那一条。

use crate::compare::judge::Verdict;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Mutex;

/// 缓存条目上限。一条键值约 24 字节，十万条约 2.4MB——比一棵十万行的树小得多。
///
/// 超了直接清空，而不是做 LRU：这是"加速"用的旁路数据，清空的代价只是下一轮多读几遍，
/// 而 LRU 要在每次命中时改链表，把省下的时间又还回去。
const CAP: usize = 100_000;

/// 一条校验结论。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheEntry {
    /// 上次验出来的结论：含"相同 / 不同"、分辨率（Meta / Sampled / Full）与验到第几档。
    pub verdict: Verdict,
    /// 被当作结论用掉的次数（诊断用：能看出"这次少读了多少文件"）。
    pub hits: u32,
}

impl CacheEntry {
    /// 这条结论能不能当作 `target` 档位的结果用。
    ///
    /// 两条规矩都是从"判定是累积的"推出来的：
    /// - **不同单调**：二档 CRC 不等就已经证明内容不等，三档再读一遍也不会变；
    /// - **相同要够强**：二档采样相同只是"在这三段里没发现不同"，而三档承诺的是
    ///   "读到底都相同"。拿二档的相同当三档结论，就是漏掉差异藏在没采样的段里的文件。
    pub fn usable_at(&self, target: u8) -> bool {
        !self.verdict.status.is_same() || self.verdict.level_used >= target
    }
}

/// 键：两侧路径 + 大小 + 修改时间，压成一个 u64。
///
/// 用哈希而不是把六个字段原样塞进键：十万条 × 两个字符串的键太占内存，
/// 而 SipHash 的碰撞概率在这个量级可以忽略（真撞了也只是"跳过一次校验"，
/// 而键里本来就含大小与时间）。
pub fn key_of(
    left: &str,
    left_size: u64,
    left_mtime: i64,
    right: &str,
    right_size: u64,
    right_mtime: i64,
) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    left.hash(&mut h);
    left_size.hash(&mut h);
    left_mtime.hash(&mut h);
    right.hash(&mut h);
    right_size.hash(&mut h);
    right_mtime.hash(&mut h);
    h.finish()
}

/// 会话里的校验缓存。**跨刷新保留、换会话重建**（键里带绝对路径，换一对目录自然 miss）。
#[derive(Debug, Default)]
pub struct VerifyCache {
    map: Mutex<HashMap<u64, CacheEntry>>,
}

impl VerifyCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// 查一次（不改命中计数）。`None` = 没验过（或已经因为超限被清空）。
    pub fn lookup(&self, key: u64) -> Option<CacheEntry> {
        let m = self.map.lock().ok()?;
        m.get(&key).copied()
    }

    /// 按档位取一条**能用**的结论；取到就记一次命中。
    ///
    /// `target` 是本次要验到第几档：二档传 2、三档传 3。不够强的条目在这里被挡下，
    /// 调用方照常去读文件（判完会覆盖成更强的结论）。
    pub fn pick(&self, key: u64, target: u8) -> Option<Verdict> {
        let mut m = self.map.lock().ok()?;
        let e = m.get_mut(&key)?;
        if !e.usable_at(target) {
            return None;
        }
        e.hits = e.hits.saturating_add(1);
        Some(e.verdict)
    }

    /// 记一条结论。
    pub fn remember(&self, key: u64, verdict: Verdict) {
        let Ok(mut m) = self.map.lock() else {
            return;
        };
        if m.len() >= CAP && !m.contains_key(&key) {
            m.clear();
        }
        // 覆盖是**单向变强**的：只有不够强的条目会被挡下去重新验，
        // 验完写回来的 level 不会更小（同档位重算也是等价的结论）。
        m.insert(
            key,
            CacheEntry {
                verdict,
                hits: 0,
            },
        );
    }

    pub fn len(&self) -> usize {
        self.map.lock().map(|m| m.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 累计命中多少条（报告里说"跳过 N 个已校验文件"）。
    pub fn hits(&self) -> u64 {
        self.map
            .lock()
            .map(|m| m.values().map(|e| u64::from(e.hits)).sum())
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compare::judge::{Resolution, RowStatus};

    fn v(same: bool, level: u8) -> Verdict {
        Verdict {
            status: if same {
                RowStatus::Same(if level >= 3 {
                    Resolution::Full
                } else {
                    Resolution::Sampled
                })
            } else {
                RowStatus::SpecialDiff
            },
            level_used: level,
        }
    }

    #[test]
    fn same_metadata_same_key_and_any_change_misses() {
        let k = key_of("D:/a.bin", 10, 1000, "E:/a.bin", 10, 1000);
        assert_eq!(
            k,
            key_of("D:/a.bin", 10, 1000, "E:/a.bin", 10, 1000),
            "同样的元数据必须得到同一把键"
        );
        assert_ne!(k, key_of("D:/a.bin", 11, 1000, "E:/a.bin", 10, 1000), "大小变了");
        assert_ne!(k, key_of("D:/a.bin", 10, 1001, "E:/a.bin", 10, 1000), "时间变了");
        assert_ne!(
            k,
            key_of("D:/a.bin", 10, 1000, "E:/b.bin", 10, 1000),
            "路径变了（另一对文件不能共用结论）"
        );
    }

    #[test]
    fn remembers_and_counts_hits() {
        let c = VerifyCache::new();
        let k = key_of("l", 1, 2, "r", 1, 2);
        assert!(c.lookup(k).is_none());
        c.remember(k, v(true, 3));
        assert_eq!(c.lookup(k).map(|e| e.verdict), Some(v(true, 3)));
        assert_eq!(c.pick(k, 3), Some(v(true, 3)));
        assert_eq!(c.hits(), 1, "取到才记命中");
        assert_eq!(c.len(), 1);
    }

    /// **二档的"相同"不能当三档结论用**，但二档的"不同"可以。
    ///
    /// 这是把缓存从三档推广到二档时唯一要小心的地方：采样只读了 3 段，
    /// 拿它去满足"读到底都相同"就是漏判。
    #[test]
    fn sampled_same_is_too_weak_for_level3_but_differ_is_not() {
        let c = VerifyCache::new();
        let k = key_of("l", 1, 2, "r", 1, 2);

        c.remember(k, v(true, 2));
        assert_eq!(c.pick(k, 2), Some(v(true, 2)), "二档自己可以用");
        assert_eq!(c.pick(k, 3), None, "二档的采样相同撑不住三档");

        c.remember(k, v(false, 2));
        assert_eq!(
            c.pick(k, 3).map(|x| x.status),
            Some(RowStatus::SpecialDiff),
            "不同是单调的：CRC 不等 ⇒ 内容不等"
        );

        c.remember(k, v(true, 3));
        assert_eq!(
            c.pick(k, 2).map(|x| x.level_used),
            Some(3),
            "反方向可以用（三档结论比二档强）"
        );
    }
}
