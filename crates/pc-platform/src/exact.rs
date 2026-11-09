//! 精确比较的**读盘部分**：算一个文件的十六进制摘要、逐字节比一对文件。
//!
//! 判定（勾选了什么、算了怎么归类）在 `pc_core::exact`；这里只负责
//! "打开文件、读字节、报进度、能被叫停"。
//!
//! # 三条与旧栈对齐的口径
//!
//! 1. **CRC32 大写 8 位，MD5 / SHA-256 小写。** 与表格里那一列同一个口径
//!    （`HashKind::uppercase` 是唯一出处），否则用户在两个地方看到不同的写法，
//!    会以为算错了。
//! 2. **固定 64KiB 缓冲流式读**：一个 4GB 的镜像整体读进内存就是 4GB，
//!    两个文件（或四种方式各读一遍）叠加会直接把内存吃穿。
//! 3. **每读一块查一次取消**。查取消是原子读，代价可以忽略；不查的后果是
//!    大文件上按了「取消」要等十几秒——旧栈为这一条专门修过一次。
//!
//! # 为什么二进制比较要读到末尾
//!
//! 首差偏移一找到就能判"不相同"，但用户要的还有**差异字节总数**。
//! 中途停会让这个数只统计到前一小段，看着像"只差几个字节"，是错的。
//! 所以：首差记下来，之后继续读完，只数不报。

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use pc_core::exact::{BinaryDiff, HashKind};
use pc_core::lang::keys;
use pc_core::{CancelToken, Msg};
use sha2::{Digest as _, Sha256};

/// 流式读取的缓冲大小。64KiB 是系统调用次数与单次拷贝开销的常规折中。
const BUF: usize = 64 * 1024;

/// 逐字节比较的块大小。1MiB：一次系统调用读多一点，`memcmp` 也能吃满缓存。
const CMP_BUF: usize = 1024 * 1024;

/// 算一个文件的摘要，返回**给用户看的十六进制串**。
///
/// `on_bytes(done, total)` 每读一块报一次：`total` 是文件长度，
/// 界面据此画"第几个文件、几成"。
pub fn digest_file(
    path: &str,
    kind: HashKind,
    cancel: &CancelToken,
    on_bytes: &mut dyn FnMut(u64, u64),
) -> Result<String, Msg> {
    let (mut file, total) = open(path)?;
    let mut buf = vec![0u8; BUF];
    let mut done: u64 = 0;
    let mut crc = crc32fast::Hasher::new();
    let mut md5 = md5::Md5::new();
    let mut sha = Sha256::new();

    loop {
        if cancel.is_cancelled() {
            return Err(Msg::new(keys::ERR_CANCELLED));
        }
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                return Err(Msg::of(keys::ERR_EXACT_READ, vec![path.to_string(), e.to_string()]));
            }
        };
        let chunk = &buf[..n];
        // 只喂被勾的那一路：三路都算等于读三遍 CPU，而用户只关心他勾的那个。
        match kind {
            HashKind::Crc32 => crc.update(chunk),
            HashKind::Md5 => md5.update(chunk),
            HashKind::Sha256 => sha.update(chunk),
        }
        done += n as u64;
        on_bytes(done, total);
    }

    let hex = match kind {
        HashKind::Crc32 => format!("{:08X}", crc.finalize()),
        HashKind::Md5 => format!("{:x}", md5.finalize()),
        HashKind::Sha256 => format!("{:x}", sha.finalize()),
    };
    debug_assert_eq!(hex.len(), kind.hex_len());
    Ok(hex)
}

/// 逐字节比一对文件。
///
/// 两侧各开一个流、**分块同时读**：大文件也不会把内存吃穿，还能边读边报进度。
/// 一侧先到末尾时，剩余部分按"对方缺失"继续比下去（长度不同必然不相同）。
pub fn compare_binary(
    a: &str,
    b: &str,
    cancel: &CancelToken,
    on_bytes: &mut dyn FnMut(u64, u64),
) -> Result<BinaryDiff, Msg> {
    let (mut fa, sa) = open(a)?;
    let (mut fb, sb) = open(b)?;
    let total = sa + sb;

    let mut ba = vec![0u8; CMP_BUF];
    let mut bb = vec![0u8; CMP_BUF];
    let mut off: u64 = 0;
    let mut diff_bytes: u64 = 0;
    let mut first: Option<(u64, bool, bool, u8, u8)> = None;
    let mut read_total: u64 = 0;

    loop {
        if cancel.is_cancelled() {
            return Err(Msg::new(keys::ERR_CANCELLED));
        }
        let na = read_block(&mut fa, &mut ba, a)?;
        let nb = read_block(&mut fb, &mut bb, b)?;
        if na == 0 && nb == 0 {
            break;
        }
        let n = na.max(nb);
        for i in 0..n {
            let ca = if i < na { Some(ba[i]) } else { None };
            let cb = if i < nb { Some(bb[i]) } else { None };
            if ca == cb {
                continue;
            }
            diff_bytes += 1;
            if first.is_none() {
                first = Some((
                    off + i as u64,
                    ca.is_some(),
                    cb.is_some(),
                    ca.unwrap_or(0),
                    cb.unwrap_or(0),
                ));
            }
        }
        off += n as u64;
        read_total += (na + nb) as u64;
        on_bytes(read_total, total);
    }

    Ok(match first {
        None => BinaryDiff {
            same: true,
            size_a: sa,
            size_b: sb,
            first_offset: -1,
            diff_bytes: 0,
            has_a: false,
            has_b: false,
            byte_a: 0,
            byte_b: 0,
        },
        Some((at, has_a, has_b, byte_a, byte_b)) => BinaryDiff {
            same: false,
            size_a: sa,
            size_b: sb,
            first_offset: at as i64,
            diff_bytes,
            has_a,
            has_b,
            byte_a,
            byte_b,
        },
    })
}

/// 打开文件并取长度（进度要用总字节）。
fn open(path: &str) -> Result<(File, u64), Msg> {
    let file = File::open(Path::new(path)).map_err(|e| {
        Msg::of(keys::ERR_EXACT_OPEN, vec![path.to_string(), e.to_string()])
    })?;
    let total = file
        .metadata()
        .map_err(|e| Msg::of(keys::ERR_EXACT_OPEN, vec![path.to_string(), e.to_string()]))?
        .len();
    Ok((file, total))
}

/// 读一块，返回实际读到的字节数（0 = 读到末尾）。
fn read_block(file: &mut File, buf: &mut [u8], path: &str) -> Result<usize, Msg> {
    loop {
        match file.read(buf) {
            Ok(n) => return Ok(n),
            // `Interrupted` 不是失败：被信号打断就再读一次。
            // ⚠ 不能把它当"读到末尾"返回 0——那会让两个不同的文件被判成相同，
            // 而且只在偶尔被信号打断时出现，是最难查的那类错。
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return Err(Msg::of(
                    keys::ERR_EXACT_READ,
                    vec![path.to_string(), e.to_string()],
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    // 本文件顶上没有 `use gpui::*`，glob 安全；仍显式导入，省得将来加依赖时踩坑。
    use super::{compare_binary, digest_file};
    use pc_core::exact::HashKind;
    use pc_core::CancelToken;
    use std::io::Write;

    fn tmp(name: &str, bytes: &[u8]) -> String {
        let dir = std::env::temp_dir().join("pc-exact-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        let mut f = std::fs::File::create(&p).unwrap();
        f.write_all(bytes).unwrap();
        p.to_string_lossy().to_string()
    }

    fn noop(_: u64, _: u64) {}

    #[test]
    fn digests_match_the_known_values_of_abc() {
        // 三个"标准答案"钉住三档算法与**大小写口径**：
        // CRC32 大写八位，MD5 / SHA-256 小写。
        let f = tmp("abc.bin", b"abc");
        let cancel = CancelToken::new();
        assert_eq!(
            digest_file(&f, HashKind::Crc32, &cancel, &mut noop).unwrap(),
            "352441C2"
        );
        assert_eq!(
            digest_file(&f, HashKind::Md5, &cancel, &mut noop).unwrap(),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            digest_file(&f, HashKind::Sha256, &cancel, &mut noop).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn empty_file_has_a_digest_too() {
        // 空文件不是"读不了"：它有确定的摘要。这条挡的是"没读到就返回空串"。
        let f = tmp("empty.bin", b"");
        let cancel = CancelToken::new();
        assert_eq!(
            digest_file(&f, HashKind::Crc32, &cancel, &mut noop).unwrap(),
            "00000000"
        );
        assert_eq!(
            digest_file(&f, HashKind::Md5, &cancel, &mut noop).unwrap(),
            "d41d8cd98f00b204e9800998ecf8427e"
        );
    }

    #[test]
    fn binary_reports_the_first_offset_and_how_many_bytes_differ() {
        let a = tmp("bin-a.bin", b"hello world");
        let b = tmp("bin-b.bin", b"hellO world");
        let cancel = CancelToken::new();
        let d = compare_binary(&a, &b, &cancel, &mut noop).unwrap();
        assert!(!d.same);
        assert_eq!(d.first_offset, 4, "第 5 个字节开始不同（下标 4）");
        assert_eq!(d.diff_bytes, 1);
        assert!(d.has_a && d.has_b);
        assert_eq!((d.byte_a, d.byte_b), (b'o', b'O'));
        assert_eq!((d.size_a, d.size_b), (11, 11));
    }

    #[test]
    fn identical_files_are_same_with_no_offset() {
        let a = tmp("same-a.bin", b"same bytes");
        let b = tmp("same-b.bin", b"same bytes");
        let cancel = CancelToken::new();
        let d = compare_binary(&a, &b, &cancel, &mut noop).unwrap();
        assert!(d.same);
        // -1 而不是 0：0 的意思是"第一个字节就不同"，两者不能混。
        assert_eq!(d.first_offset, -1);
        assert_eq!(d.diff_bytes, 0);
    }

    #[test]
    fn shorter_side_counts_as_differing_bytes() {
        // 一侧更短：多出来的那些字节逐一算差异，总数为长度差。
        let a = tmp("short-a.bin", b"abc");
        let b = tmp("short-b.bin", b"abcdef");
        let cancel = CancelToken::new();
        let d = compare_binary(&a, &b, &cancel, &mut noop).unwrap();
        assert!(!d.same);
        assert_eq!(d.first_offset, 3);
        assert_eq!(d.diff_bytes, 3);
        // 首差那一处 A 侧已经没有字节了。
        assert!(!d.has_a && d.has_b);
    }

    #[test]
    fn cancel_stops_the_read_and_says_so() {
        let f = tmp("cancel.bin", &vec![7u8; 4096]);
        let cancel = CancelToken::new();
        cancel.cancel();
        let err = digest_file(&f, HashKind::Md5, &cancel, &mut noop).unwrap_err();
        assert_eq!(err.key, pc_core::lang::keys::ERR_CANCELLED);
    }

    #[test]
    fn missing_file_reports_the_path_not_a_silent_empty_digest() {
        let cancel = CancelToken::new();
        let err = digest_file(
            r"Q:\definitely\not\here.bin",
            HashKind::Crc32,
            &cancel,
            &mut noop,
        )
        .unwrap_err();
        assert_eq!(err.key, pc_core::lang::keys::ERR_EXACT_OPEN);
        assert!(err.args[0].contains("not\\here.bin") || err.args[0].contains("not/here.bin"));
    }
}
