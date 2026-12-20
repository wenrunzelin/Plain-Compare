//! 判断一个文件"能不能当文本比"。
//!
//! 系统右键菜单会把任意文件递进来（PDF、exe、压缩包）。直接开文本比较页会是
//! 一屏乱码，而用户以为自己选了"文本比较"——所以**先探一下再决定进哪一页**。
//!
//! 判据刻意从宽：只要不是明显的二进制乱码就当文本。
//! 从宽的理由：误判成文本顶多看一屏乱码（用户能自己看懂不对），
//! 误判成二进制则是"文件就在那儿却不让比"，更让人恼火。
//!
//! **NUL 不是"二进制"的充分条件**：UTF-16 文本里 ASCII 字符的高半字节必然是 0，
//! 于是整类 UTF-16 文件（Excel 的"Unicode 文本"导出、`.reg` 注册表导出、
//! Windows 自带工具重定向出来的 .txt）全被挡在门外。所以先认 UTF-16，再谈 NUL——
//! 判据与 `decode` 共用同一套（BOM / "一半是 0"的交替特征），不另写一份。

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
    // 判断只有一份（`text_load::bytes_look_like_text`）：探针、文本插件的
    // `can_open`、解码器认不认，三处问的是同一个问题。各写一份的后果已经付过——
    // 探针放行了 UTF-16、插件那道门还卡着，症状是"没报 not_text，打开却说读取失败"。
    crate::text_load::bytes_look_like_text(head)
}

#[cfg(test)]
mod tests {
    /// **GBK 文本必须被判成文本**：旧判据（UTF-8 替换符比例）把整类中文文件拒了。
    #[test]
    fn gbk_text_is_text() {
        let bytes = crate::text_load::encode("中文\n测试\n", crate::text_load::Detected::Ansi, Some(936))
            .expect("编成 GBK");
        let p = tmp("probe_gbk.txt", &bytes);
        assert!(super::looks_like_text(&p), "GBK 文件被当成二进制了");
        let _ = std::fs::remove_file(&p);
    }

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

    /// **UTF-16 文本必须能打开**（带 BOM 的、无 BOM 的都要）。
    ///
    /// 它们里面全是 NUL，旧判据（NUL 即二进制）把这类文件整类挡在门外——
    /// Excel 的"Unicode 文本"导出、`.reg` 注册表导出、Windows 自带工具重定向
    /// 出来的 .txt 都是这个形状。
    #[test]
    fn utf16_text_is_text() {
        use crate::text_load::{encode, Detected};
        for enc in [
            Detected::Utf16Le,
            Detected::Utf16Be,
            Detected::Utf16LeNoBom,
            Detected::Utf16BeNoBom,
        ] {
            let bytes = encode("aaa\nbbb\n", enc, None).expect("编成 UTF-16");
            let p = tmp(&format!("pc_probe_{enc:?}.txt"), &bytes);
            assert!(looks_like_text(&p), "{enc:?} 被当成二进制了");
            let _ = std::fs::remove_file(&p);
        }
    }

    /// UTF-32 的 BOM 与 UTF-16LE 只差两个字节——别把它当 UTF-16 放进来（那会是一屏乱码）。
    #[test]
    fn utf32_is_not_text() {
        let p = tmp("pc_probe_u32.txt", &[0xFF, 0xFE, 0x00, 0x00, 0x61, 0x00, 0x00, 0x00]);
        assert!(!looks_like_text(&p));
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
