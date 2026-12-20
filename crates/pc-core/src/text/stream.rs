//! **写回流块的纯执行**（文件模块内部功能块；不做 IO）。
//!
//! 真 IO 是"按块读源 → 按块写目标"，还没搬进 core；这里先把**语义**钉住：
//! 给定源字节与 `Stream`，拼出来的目标字节必须是什么。这样：
//!
//! - 单测能在不碰磁盘的情况下验"未编辑 = 逐字节相同"；
//! - 以后真 IO 只要"按同样的顺序读/写"，行为就是这里算出来的那份。
//!
//! 两条不变量（本身就是判据）：
//! - **不重编码**：`Copy` 段原样字节搬，`Text` 段也不做任何编码转换；
//! - **不猜行尾**：行尾是 `Text` 内容的一部分，由 Doc 决定，这里不补不改。

use crate::text::contract::{Stream, StreamErr, StreamOp};

/// 按流块拼出目标字节（纯函数，便于判据与调试）。
pub fn apply(source: &[u8], s: &Stream) -> Result<Vec<u8>, StreamErr> {
    s.validate(source.len() as u64)?;
    let mut out = Vec::with_capacity(s.out_len() as usize);
    for op in &s.ops {
        match op {
            StreamOp::Copy { from, len } => {
                let from = *from as usize;
                let len = *len as usize;
                out.extend_from_slice(&source[from..from + len]);
            }
            StreamOp::Text { bytes } => out.extend_from_slice(bytes),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::contract::{Stream, StreamErr, StreamOp, WriteMode};

    fn stream(ops: Vec<StreamOp>) -> Stream {
        Stream {
            base_rev: 1,
            ops,
            mode: WriteMode::Sparse,
        }
    }

    /// **未编辑 = 逐字节相同**：整篇原样搬。
    #[test]
    fn whole_copy_is_byte_identical() {
        let src = b"a\r\nb\nc\r";
        let s = Stream::whole_copy(src.len() as u64, 1);
        assert_eq!(apply(src, &s).unwrap(), src);
    }

    /// 搬一段 + 写一段：中间那行被替换，前后原样。
    #[test]
    fn copy_and_text_splice() {
        let src = b"aaa\nbbb\nccc\n";
        // 保留 "aaa\n"，把 "bbb\n" 换成 "B!\n"，保留 "ccc\n"
        let s = stream(vec![
            StreamOp::Copy { from: 0, len: 4 },
            StreamOp::Text { bytes: b"B!\n".to_vec() },
            StreamOp::Copy { from: 8, len: 4 },
        ]);
        assert_eq!(apply(src, &s).unwrap(), b"aaa\nB!\nccc\n");
    }

    /// **不重编码**：非 UTF-8 字节也原样穿过（GBK 文件靠这条）。
    #[test]
    fn invalid_utf8_passes_through() {
        let src: &[u8] = &[0xC4, 0xE3, 0xBA, 0xC3]; // GBK "你好"
        let s = Stream::whole_copy(src.len() as u64, 1);
        assert_eq!(apply(src, &s).unwrap(), src);
        let s2 = stream(vec![StreamOp::Text { bytes: vec![0xFF, 0xFE] }]);
        assert_eq!(apply(src, &s2).unwrap(), vec![0xFF, 0xFE]);
    }

    /// 越界 / 乱序 / 空流（源非空）都要拒。
    #[test]
    fn rejects_bad_streams() {
        let src = b"abcdef";
        let oob = stream(vec![StreamOp::Copy { from: 4, len: 9 }]);
        assert!(matches!(apply(src, &oob), Err(StreamErr::OutOfRange { .. })));

        let disorder = stream(vec![
            StreamOp::Copy { from: 3, len: 3 },
            StreamOp::Copy { from: 0, len: 2 },
        ]);
        assert!(matches!(
            apply(src, &disorder),
            Err(StreamErr::NotOrdered { .. })
        ));

        let empty = stream(vec![]);
        assert_eq!(apply(src, &empty), Err(StreamErr::Empty));
        assert_eq!(apply(b"", &empty).unwrap(), Vec::<u8>::new(), "空文件空流");
    }

    /// 写出来的长度账要能对上（判据/日志用）。
    #[test]
    fn out_len_matches_output() {
        let src = b"12\n34\n";
        let s = stream(vec![
            StreamOp::Copy { from: 0, len: 3 },
            StreamOp::Text { bytes: b"x\n".to_vec() },
        ]);
        assert_eq!(apply(src, &s).unwrap().len(), s.out_len() as usize);
    }
}
