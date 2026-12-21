//! 内容校验的磁盘实现：二档 CRC32、三档全文逐字节比对（历史键名 md5）、精确比较 MD5/SHA-256。
//!
//! 只管"读字节、算指纹"，**判不判差异不在这里**（那是 `pc-core::compare::judge` 的事）。
//!
//! # 两条与定稿对齐的口径
//!
//! 1. **二档大文件可以采样，但结论必须写「采样相同」。** 采样读的是**头 / 中 / 尾
//!    三段各 1MiB**，拼起来算一个 CRC。采样相同不等于内容相同——把这句话落到
//!    `HashOutcome::sampled` 上，判定的结论才会是「采样相同」而不是「相同」。
//! 2. **三档一律全量。** 三档存在的意义就是不接受采样带来的不确定性；现行实现走
//!    [`ContentHash::compare_pair`] 全文逐字节比对（不是 MD5），[`ContentHash::md5`]
//!    仅保留给精确比较/历史兼容实现，不提供采样参数。
//!
//! # 为什么流式
//!
//! 一个大文件整体 `read_to_end` 会把它全塞进内存——比较两个 4GB 的镜像就是 8GB。
//! 这里固定 64KiB 缓冲循环读，内存与文件大小无关。

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use md5::{Digest, Md5};
use pc_core::{ContentHash, FileCompare, HashOutcome};

/// 流式读取的缓冲大小。64KiB 是"系统调用次数"与"单次拷贝开销"之间的常规折中。
const BUF: usize = 64 * 1024;

/// 采样每段的字节数（头 / 中 / 尾各一段）。
const SAMPLE_CHUNK: u64 = 1024 * 1024;

/// 真文件的指纹源。
#[derive(Default, Clone)]
pub struct FileHasher {
    /// 取消令牌。读文件的循环每读若干 MB 问一次 —— 一个 4GB 的镜像要读十几秒，
    /// 只靠"条目批次"查取消的话，按钮按下去得等它读完（2026-11-05 实报"取消也卡死"）。
    cancel: Option<pc_core::CancelToken>,
    /// 每读一段报一次字节（**正在读的那一份**）。进度条要边走边涨就靠它。
    on_bytes: Option<std::sync::Arc<dyn Fn(u64) + Send + Sync>>,
}

/// 每读这么多字节问一次"该不该停"。取整 8MiB：够细（几十毫秒一次），
/// 又不会让一次原子读变成每次系统调用都查。
const CANCEL_EVERY: u64 = 8 * 1024 * 1024;

/// 逐字节比对用的缓冲。1MiB 一块：一次系统调用读多一点，`memcmp` 也吃满缓存行。
const CMP_BUF: usize = 1024 * 1024;

/// 到这里才值得为"两侧并行"开线程。16MiB 的 MD5 约 28ms，
/// 而线程创建是几十微秒——再小就没意义，反而给十万行的小文件树添乱。
const PARALLEL_MIN: u64 = 16 * 1024 * 1024;

impl FileHasher {
    pub const fn new() -> Self {
        Self {
            cancel: None,
            on_bytes: None,
        }
    }

    /// 带取消的指纹源：读文件中途可以停。
    pub fn with_cancel(cancel: pc_core::CancelToken) -> Self {
        Self {
            cancel: Some(cancel),
            on_bytes: None,
        }
    }

    /// 挂上"读了多少字节"的回调（每 8MiB 一次）。
    pub fn with_progress(mut self, cb: std::sync::Arc<dyn Fn(u64) + Send + Sync>) -> Self {
        self.on_bytes = Some(cb);
        self
    }

    fn report_bytes(&self, n: u64) {
        if let Some(f) = &self.on_bytes {
            f(n);
        }
    }

    fn stopped(&self) -> bool {
        self.cancel.as_ref().is_some_and(|c| c.is_cancelled())
    }
}

impl ContentHash for FileHasher {
    fn crc32(&self, path: &str, sample_mb: u32) -> HashOutcome {
        let Ok(size) = file_size(path) else {
            return HashOutcome::unreadable();
        };
        let threshold = u64::from(sample_mb) * 1024 * 1024;

        // 阈值写 0 或文件不够大 → 全量。**全量永远优先**：
        // 能确定的事不该用采样去换速度。
        if sample_mb == 0 || size < threshold {
            return match crc32_ranges(path, &[(0, size)], &|| self.stopped()) {
                Some(v) => HashOutcome::full(u128::from(v)),
                None => HashOutcome::unreadable(),
            };
        }

        // 头 / 中 / 尾三段。文件刚过阈值时三段可能重叠——重叠只是多读几个字节，
        // 不影响判定；真要避免得引入更复杂的取样策略，不值。
        let head = (0, SAMPLE_CHUNK.min(size));
        let mid_start = (size / 2).saturating_sub(SAMPLE_CHUNK / 2);
        let mid = (mid_start, SAMPLE_CHUNK.min(size - mid_start));
        let tail_start = size.saturating_sub(SAMPLE_CHUNK);
        let tail = (tail_start, SAMPLE_CHUNK.min(size - tail_start));

        match crc32_ranges(path, &[head, mid, tail], &|| self.stopped()) {
            Some(v) => HashOutcome::sampled(u128::from(v)),
            None => HashOutcome::unreadable(),
        }
    }

    fn md5(&self, path: &str) -> HashOutcome {
        let Ok(mut f) = File::open(Path::new(path)) else {
            return HashOutcome::unreadable();
        };
        let mut h = Md5::new();
        let mut buf = vec![0u8; BUF];
        let mut read = 0u64;
        loop {
            match f.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    h.update(&buf[..n]);
                    read += n as u64;
                    if read >= CANCEL_EVERY {
                        self.report_bytes(read);
                        read = 0;
                        if self.stopped() {
                            return HashOutcome::unreadable();
                        }
                    }
                }
                // 读一半失败：不给一个"看起来算完了"的指纹。
                Err(_) => return HashOutcome::unreadable(),
            }
        }
        let digest: [u8; 16] = h.finalize().into();
        HashOutcome::full(u128::from_be_bytes(digest))
    }

    /// 两侧同时算 MD5：MD5 是 CPU 密集的，单核只跑 ~570MB/s，
    /// 而两侧本来就是两份独立的数据，天然可以并行。
    ///
    /// 只对大文件开线程：线程本身要几十微秒，小于 `PARALLEL_MIN` 的文件
    /// 直接顺序算更划算（否则一棵十万小文件的树会开出十万个线程）。
    fn md5_pair(&self, left: &str, right: &str) -> (HashOutcome, HashOutcome) {
        let big = file_size(left).map_or(false, |s| s >= PARALLEL_MIN)
            || file_size(right).map_or(false, |s| s >= PARALLEL_MIN);
        if !big || self.stopped() {
            return (self.md5(left), self.md5(right));
        }
        // `scope` 而不是 `spawn`：借用 `self` 不必 'static，等两边都收工才返回。
        std::thread::scope(|s| {
            let l = s.spawn(|| self.md5(left));
            let r = self.md5(right);
            (l.join().unwrap_or_else(|_| HashOutcome::unreadable()), r)
        })
    }

    fn stop_requested(&self) -> bool {
        self.stopped()
    }

    /// 逐字节对读：**读到第一个不同的字节就收工**，读到底都相同才算相同。
    ///
    /// 为什么比 MD5 快：MD5 每字节都要过一遍压缩函数（单核 ~570MB/s，CPU 打满），
    /// 而这里只是读 + `memcmp`（内存带宽级）。三档要的是"两个文件一不一样"，
    /// 不是"指纹是多少"——相同才读到底，不同往往读几 MB 就结束。
    /// 顺带还更严格：不存在哈希碰撞。
    fn compare_pair(&self, left: &str, right: &str) -> FileCompare {
        // 大小不同直接下结论，连打开都省了。
        match (file_size(left), file_size(right)) {
            (Ok(a), Ok(b)) if a != b => return FileCompare::Differ,
            (Ok(_), Ok(_)) => {}
            _ => return FileCompare::Unreadable,
        }
        let (Ok(mut a), Ok(mut b)) = (File::open(Path::new(left)), File::open(Path::new(right)))
        else {
            return FileCompare::Unreadable;
        };
        let mut ba = vec![0u8; CMP_BUF];
        let mut bb = vec![0u8; CMP_BUF];
        let mut since_report = 0u64;
        loop {
            let na = read_full(&mut a, &mut ba);
            let nb = read_full(&mut b, &mut bb);
            if na != nb {
                // 一边先读到头：长度不同（大小相等时只可能是文件在变）。
                return FileCompare::Differ;
            }
            if na == 0 {
                return FileCompare::Same;
            }
            if ba[..na] != bb[..nb] {
                return FileCompare::Differ;
            }
            since_report += (na * 2) as u64;
            if since_report >= CANCEL_EVERY {
                self.report_bytes(since_report);
                since_report = 0;
                if self.stopped() {
                    return FileCompare::Unreadable;
                }
            }
        }
    }
}

/// 读满一块（`read` 可能短读，直接比大小会误判成"长度不同"）。
fn read_full(f: &mut File, buf: &mut [u8]) -> usize {
    let mut got = 0usize;
    while got < buf.len() {
        match f.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(_) => break,
        }
    }
    got
}

fn file_size(path: &str) -> std::io::Result<u64> {
    Ok(std::fs::metadata(path)?.len())
}

/// 按给定的 (起点, 长度) 依次读，喂进同一个 CRC。
///
/// 三段共用一具 hasher 是刻意的：**采样结果必须与"读了哪些段"绑定**，
/// 否则两段不同位置的内容可能算出同一个值，等于把采样变成"随便看看"。
fn crc32_ranges(
    path: &str,
    ranges: &[(u64, u64)],
    stop: &dyn Fn() -> bool,
) -> Option<u32> {
    let mut f = File::open(Path::new(path)).ok()?;
    let mut hasher = crc32fast::Hasher::new();
    let mut buf = vec![0u8; BUF];
    for &(start, len) in ranges {
        if len == 0 {
            continue;
        }
        f.seek(SeekFrom::Start(start)).ok()?;
        let mut left = len;
        let mut since_check = 0u64;
        while left > 0 {
            let want = (left as usize).min(buf.len());
            let n = f.read(&mut buf[..want]).ok()?;
            if n == 0 {
                // 文件在读的过程中变短了：不给结论，而不是拿半截算一个。
                return None;
            }
            hasher.update(&buf[..n]);
            left -= n as u64;
            // 大文件全量读时也要能被叫停：每 8MiB 问一次，与 md5 同一口径。
            since_check += n as u64;
            if since_check >= CANCEL_EVERY {
                since_check = 0;
                if stop() {
                    return None;
                }
            }
        }
    }
    Some(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("pc-hash-{tag}"));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn md5_matches_the_known_digest_of_abc() {
        // 用公开已知向量钉住实现：MD5("abc") = 900150983cd24fb0d6963f7d28e17f72
        // 这条能过，说明"读字节 → 算指纹"这一整条没错位。
        let d = tmp("abc");
        let f = d.join("abc.bin");
        fs::write(&f, b"abc").unwrap();
        let h = FileHasher::new();
        let out = h.md5(f.to_str().unwrap());
        assert_eq!(
            out.digest,
            Some(0x900150983cd24fb0d6963f7d28e17f72),
            "MD5(abc) 不对，指纹实现有问题"
        );
        assert!(!out.sampled, "MD5 一律全量");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn small_files_are_read_whole_even_with_a_threshold() {
        let d = tmp("small");
        let f = d.join("s.bin");
        fs::write(&f, b"hello").unwrap();
        let h = FileHasher::new();
        // 阈值 1MB，文件 5 字节 → 全量
        let out = h.crc32(f.to_str().unwrap(), 1);
        assert!(out.digest.is_some());
        assert!(!out.sampled, "小文件必须全量比");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn big_files_are_sampled_and_say_so() {
        let d = tmp("big");
        let f = d.join("b.bin");
        // 3MB，阈值 1MB → 走采样
        fs::write(&f, vec![7u8; 3 * 1024 * 1024]).unwrap();
        let h = FileHasher::new();
        let out = h.crc32(f.to_str().unwrap(), 1);
        assert!(out.digest.is_some());
        assert!(out.sampled, "超阈值必须标成采样——界面要据此说「采样相同」");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn sampled_and_full_digests_differ_when_content_differs() {
        // 采样也必须能分辨"内容不同"：改中间一段，采样的 CRC 要跟着变。
        let d = tmp("sample-diff");
        let a = d.join("a.bin");
        let b = d.join("b.bin");
        let mut bytes = vec![0u8; 3 * 1024 * 1024];
        fs::write(&a, &bytes).unwrap();
        // 改中间（正落在"中段"那 1MB 里）
        let mid = bytes.len() / 2;
        bytes[mid] = 0xFF;
        fs::write(&b, &bytes).unwrap();
        let h = FileHasher::new();
        let oa = h.crc32(a.to_str().unwrap(), 1);
        let ob = h.crc32(b.to_str().unwrap(), 1);
        assert_ne!(oa.digest, ob.digest, "中段变了，采样值必须变");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn missing_file_is_unreadable_not_zero() {
        // 读不了要给 None：给 0 会被判成"两侧指纹相同"，等于把所有缺失文件说成相同。
        let h = FileHasher::new();
        assert_eq!(h.crc32("Z:/nope/none.bin", 1).digest, None);
        assert_eq!(h.md5("Z:/nope/none.bin").digest, None);
    }

    /// 逐字节比对：相同 / 头不同 / 尾不同 / 长度不同 / 读不了，五种都得说对。
    #[test]
    fn compare_pair_is_exact_and_short_circuits() {
        let d = tmp("cmp");
        let write = |name: &str, data: &[u8]| {
            let p = d.join(name);
            fs::write(&p, data).unwrap();
            p.to_string_lossy().into_owned()
        };
        let mb = 1024 * 1024;
        let base = vec![7u8; 3 * mb + 123];

        let a = write("a.bin", &base);
        let same = write("same.bin", &base);
        let head = {
            let mut v = base.clone();
            v[5] = 8;
            write("head.bin", &v)
        };
        let tail = {
            let mut v = base.clone();
            let n = v.len();
            v[n - 1] = 9;
            write("tail.bin", &v)
        };
        let short = write("short.bin", &base[..base.len() - 1]);

        let h = FileHasher::new();
        assert_eq!(h.compare_pair(&a, &same), FileCompare::Same);
        assert_eq!(h.compare_pair(&a, &head), FileCompare::Differ, "第一个字节块就该发现");
        assert_eq!(h.compare_pair(&a, &tail), FileCompare::Differ, "差异在最后一个字节");
        assert_eq!(h.compare_pair(&a, &short), FileCompare::Differ, "长度不同");
        assert_eq!(
            h.compare_pair(&a, &d.join("nope.bin").to_string_lossy()),
            FileCompare::Unreadable,
            "读不了不能当成相同"
        );
    }
}
