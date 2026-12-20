//! 纯文本插件：平台解码器 + 切行，两行胶水。
//!
//! 自己**不做**编码判定——那在 `crate::text_load`（BOM / UTF-16 / 严格 UTF-8 / ANSI）。
//! 这里只决定"字节是不是我得管"（探针）与"行怎么切、怎么写回"。

use super::{FormatPlugin, OpenError, Opened, Source};
use crate::text_load::{decode, Detected};
use pc_core::text::Lines;

pub struct TextPlugin;

impl FormatPlugin for TextPlugin {
    fn id(&self) -> &'static str {
        "text"
    }

    /// 探针：**只看有没有 NUL**。
    ///
    /// 二进制文件几乎一定在前几百字节里有 NUL；纯文本（含 UTF-16）虽然有 NUL，
    /// 但那由 `decode` 判出来了——所以这里只挡"明显不是文本"的，剩下的交给解码器。
    fn can_open(&self, head: &[u8]) -> bool {
        // **不再自己判**：与探针、解码器共用一份（`text_load::bytes_look_like_text`）。
        //
        // 这里原来的判据要求"奇数位全 NUL 或偶数位全 NUL"，对**混排**的 UTF-16
        // （`中文 abc`：CJK 没有 NUL、ASCII 才有）必然不成立，于是插件拒收、
        // 界面报"读取失败"——而探针那边已经放行了。两套判据的结果不一致时，
        // 用户看到的是最难查的那一种：没说不支持，只说读不出来。
        crate::text_load::bytes_look_like_text(head)
    }

    fn open(&self, src: &Source) -> Result<Opened, OpenError> {
        let l = decode(src.bytes);
        if l.degraded {
            // 解不干净就不给内容：`�` 会把"文件坏了"变成"内容不同"。
            return Err(OpenError::Decode {
                encoding: l.encoding.key(),
            });
        }
        let had_bom = !matches!(l.encoding, Detected::Utf8 | Detected::Utf16LeNoBom | Detected::Utf16BeNoBom | Detected::Ansi);
        Ok(Opened {
            lines: Lines::split(&l.text),
            encoding: l.encoding,
            had_bom,
            codepage: l.codepage,
            bytes: l.bytes,
            plugin: "text",
        })
    }

    /// 写回：按打开时记下的编码与行尾还原。
    ///
    /// 编码用平台那份 `encode`（与 `decode` 同一张表，BOM/UTF-16/ANSI 都在里面）：
    /// **打开→不改→保存，字节不变**。不做"猜一个更合适的编码"——
    /// 那等于悄悄"另存为"，用户不会知道文件被改了编码。
    fn save(&self, opened: &Opened) -> Result<Vec<u8>, OpenError> {
        let text = opened.lines.join();
        // 代码页原样交回：ANSI 文件不是 GBK 的时候，写回按 GBK 兜底就是乱码。
        crate::text_load::encode(&text, opened.encoding, opened.codepage)
            .map_err(OpenError::SaveUnsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(raw: &[u8]) -> Opened {
        TextPlugin
            .open(&Source {
                bytes: raw,
                path: "x.txt",
                size: raw.len() as u64,
                complete: true,
            })
            .expect("该能读")
    }

    #[test]
    fn binary_with_nul_is_rejected_by_probe() {
        assert!(!TextPlugin.can_open(b"\x00\x01\x02\x03binary"));
    }

    #[test]
    fn utf16_like_bytes_are_still_text() {
        // 纯 ASCII 的 UTF-16LE：`61 00 62 00`
        assert!(TextPlugin.can_open(b"a\x00b\x00c\x00"));
    }

    #[test]
    fn lf_file_splits_and_saves_identically() {
        let raw = b"x\ny\n";
        let o = open(raw);
        assert_eq!(o.lines.len(), 2);
        assert_eq!(TextPlugin.save(&o).unwrap(), raw.to_vec());
    }

    #[test]
    fn crlf_file_keeps_its_eol_on_save() {
        let raw = b"x\r\ny\r\n";
        let o = open(raw);
        assert_eq!(TextPlugin.save(&o).unwrap(), raw.to_vec());
    }

    /// ANSI（GBK）文件：打开→不改→保存，**字节不变**。
    ///
    /// 这条盯的是"代码页有没有跟着走"：`encode` 不收代码页时一律按 GBK 兜底，
    /// 所以 GBK 恰好能蒙对——真正会坏的例子在下面那条（Big5）。
    #[test]
    fn ansi_gbk_round_trips() {
        let text = "中文 abc\n第二行\n";
        let raw = crate::text_load::encode(text, Detected::Ansi, Some(936)).unwrap();
        let o = open(&raw);
        assert_eq!(o.encoding, Detected::Ansi);
        assert_eq!(o.codepage, Some(936), "打开时要记下代码页");
        assert_eq!(TextPlugin.save(&o).unwrap(), raw);
    }

    /// ANSI（GB18030）文件：写回必须按**记下的代码页**，不能按 GBK 兜底。
    ///
    /// 判据是"打开→不改→存回，字节不变"。GB18030 里有些字 GBK 编不出来，
    /// 按 GBK 兜底会写坏或写到一半失败——这条就是拦那个的。
    /// （ANSI 的**判定**只试 GBK 与 GB18030 两支，见 `text_load`；其它代码页的文件
    /// 现在会被当 GBK 读，这是已知限制。）
    #[test]
    fn ansi_gb18030_round_trips_by_recorded_codepage() {
        // `𠀀` 在 GB18030 里是 4 字节，GBK 编不出来。
        let text = "中文 𠀀\n第二行\n";
        let Ok(raw) = crate::text_load::encode(text, Detected::Ansi, Some(54936)) else {
            panic!("GB18030 编不出来，测试夹具本身有问题");
        };
        let o = open(&raw);
        assert_eq!(o.encoding, Detected::Ansi);
        assert_eq!(o.codepage, Some(54936), "打开时要记下代码页");
        assert_eq!(TextPlugin.save(&o).unwrap(), raw);
    }

    /// 没有 BOM 的 UTF-16：写回也不许补 BOM。
    #[test]
    fn utf16_without_bom_stays_without_bom() {
        let text = "a\nb\n";
        let raw = crate::text_load::encode(text, Detected::Utf16LeNoBom, None).unwrap();
        let o = open(&raw);
        assert_eq!(o.encoding, Detected::Utf16LeNoBom);
        let back = TextPlugin.save(&o).unwrap();
        assert_eq!(back, raw);
        assert_ne!(&back[..2], &[0xFF, 0xFE], "原样还原：不许补 BOM");
    }
}
