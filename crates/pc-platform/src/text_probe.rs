//! 判断一个文件"能不能当文本比"。
//!
//! 系统右键菜单会把任意文件递进来（PDF、exe、压缩包）。直接开文本比较页会是
//! 一屏乱码，而用户以为自己选了"文本比较"——所以**先探一下再决定进哪一页**。
//!
//! 判据刻意从宽：只要前 4KB 里没有 NUL、且不是明显的二进制乱码，就当文本。
//! 从宽的理由：误判成文本顶多看一屏乱码（用户能自己看懂不对），
//! 误判成二进制则是"文件就在那儿却不让比"，更让人恼火。

use std::fs::File;
use std::io::Read;

/// 探多少字节。4KB 足以覆盖"是不是二进制"的判断，又不必读整个大文件。
const PROBE: usize = 4096;

/// 这个文件看起来是文本吗？读不到（不存在、没权限）返回 `false`。
pub fn looks_like_text(path: &str) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut buf = vec![0u8; PROBE];
    let Ok(n) = f.read(&mut buf) else {
        return false;
    };
    let head = &buf[..n];
    if head.is_empty() {
        // 空文件当文本：它确实能被当文本比（两边都空就是"一样"）。
        return true;
    }
    // NUL 是二进制最强的信号（UTF-16 文本也有 NUL，但那种文件不该按 UTF-8 比）。
    if head.contains(&0u8) {
        return false;
    }
    // 非法 UTF-8 连续段太多 → 当二进制。允许少量坏字节（老 GBK 文本会有一两个）。
    let bad = String::from_utf8_lossy(head).chars().filter(|c| *c == '\u{FFFD}').count();
    bad * 100 <= head.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn tmp(name: &str, bytes: &[u8]) -> String {
        let p = std::env::temp_dir().join(name);
        let mut f = File::create(&p).unwrap();
        f.write_all(bytes).unwrap();
        p.to_string_lossy().to_string()
    }

    #[test]
    fn plain_text_is_text() {
        let p = tmp("pc_probe_text.txt", "hello\nworld\n".as_bytes());
        assert!(looks_like_text(&p));
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn nul_bytes_mean_binary() {
        let p = tmp("pc_probe_bin.bin", &[0x4d, 0x5a, 0x00, 0x01, 0x02]);
        assert!(!looks_like_text(&p));
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn empty_file_counts_as_text() {
        let p = tmp("pc_probe_empty.txt", b"");
        assert!(looks_like_text(&p));
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn missing_file_is_not_text() {
        assert!(!looks_like_text("d:/definitely/not/here.txt"));
    }
}
