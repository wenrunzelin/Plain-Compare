//! 切行与行尾。
//!
//! ## 一条铁律：**内容与行尾分开存**
//!
//! 每行存 `text`（**不含**行尾）和一个独立的 `eol` 字段。理由（三头都占）：
//!
//! 1. **逐行能判行尾差异**：某一行是 `CRLF`、对面同一行是 `LF`，这是差异；
//!    如果行尾混在内容里，得先剥再比，剥完就分不出来了。
//! 2. **忽略行尾天然成立**：`ignore_eol` 打开时只丢 `eol` 字段，内容一个字节不动。
//! 3. **混合行尾不会被"文件级归一"掩盖**：只记"这个文件是 CRLF"的话，
//!    一个一万行的 CRLF 文件里混进一行 LF，永远判不出来（旧栈就栽在这）。
//!
//! 这不是我拍的——参考产品（ndd / RealCompare）每行就是
//! `lineEndFormat` + 一个"忽略行尾类型"的内容哈希；旧栈 `TextDiffModel` 也自认
//! "只记文件级风格"是**已偏离**（见规划库 `03-§3.2` 与 M4 计划 §10.3 C-2）。
//!
//! ## 为什么不用 `str::lines()`
//!
//! 两个坑，都在参考产品的源码注释里被写死过：
//!
//! - `lines()` 会把 `\r\n` 的 `\r` 剥掉；如果只按 `\n` 切，`\r` 就成了行内字符。
//! - 更重要的是：**一行中间有裸 `\r` 时它是行分隔符**（编辑器会显示成两行），
//!   `lines()` 不认。ndd 的原话是"还是要自己来识别行，不依赖于 `readLine`"。
//!
//! 所以这里手写扫描，三态（`CRLF` / `LF` / `CR`）都认。

pub use crate::eol::Eol;

/// 一行：内容（不含行尾）+ 行尾 + **两个隐形字段**。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub eol: Eol,
    /// 这一行**行首在原文件里的字节位置**。界面不显示它，它只服务两件事：
    ///
    /// 1. **保存**：没改的行按 `[origin, 下一行 origin)` 原样搬字节，不解码不重编码；
    /// 2. **回读**：滚回缓冲区里没有的行时，按它去源文件把那段读出来。
    ///
    /// 没有它，写回与回读都得"从头数行"才能换算出字节位置——1 GB 的文件上
    /// 那就是反复扫盘。
    pub origin: u64,
    /// 这一行有没有被改过。
    ///
    /// 保存时靠它分两路：`false` → 去源文件按字节搬；`true` → 去改动区拿新内容。
    /// 回读时同样分两路（见 [`Line::origin`]）。
    pub dirty: bool,
}

impl Line {
    /// 新行：位置还没定（`origin = 0`、不脏）。
    ///
    /// 真正的位置由 [`Lines::split`]（整篇读）或窗口存储（分块读）填。
    pub fn new(text: impl Into<String>, eol: Eol) -> Self {
        Self {
            text: text.into(),
            eol,
            origin: 0,
            dirty: false,
        }
    }

    /// 带上行首字节位置（切行时用）。
    pub fn at(mut self, origin: u64) -> Self {
        self.origin = origin;
        self
    }

    /// 这一行被改过。
    pub fn mark_dirty(&mut self) -> &mut Self {
        self.dirty = true;
        self
    }

    /// 空白行：去掉空白后什么都不剩（**只含换行符的行**也算）。
    ///
    /// 对齐时会先把这类行摘出去：空白行满地都是，让它参与配对，
    /// 任意一个空行都能跟任意一个空行"配上"，会把真实配对拉偏。
    pub fn is_blank(&self) -> bool {
        self.text.trim().is_empty()
    }
}

/// 整个文件的行序 + 行尾统计。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lines {
    pub lines: Vec<Line>,
}

impl Lines {
    /// 切行。**唯一的切行入口**。
    pub fn split(text: &str) -> Self {
        let bytes = text.as_bytes();
        let mut lines = Vec::new();
        let mut start = 0usize;
        let mut i = 0usize;
        while i < bytes.len() {
            match bytes[i] {
                b'\r' => {
                    // `\r\n` 是一个行尾；单独一个 `\r` 也是行尾。
                    let crlf = bytes.get(i + 1) == Some(&b'\n');
                    lines.push(
                        Line::new(&text[start..i], if crlf { Eol::CrLf } else { Eol::Cr })
                            .at(start as u64),
                    );
                    i += if crlf { 2 } else { 1 };
                    start = i;
                }
                b'\n' => {
                    lines.push(Line::new(&text[start..i], Eol::Lf).at(start as u64));
                    i += 1;
                    start = i;
                }
                _ => i += 1,
            }
        }
        // 末尾没有行尾的那一段也是一行；但"文件以行尾结束"时不再补空行。
        if start < bytes.len() {
            lines.push(Line::new(&text[start..], Eol::None).at(start as u64));
        }
        Self { lines }
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// 最后一行结束后的字节位置（= 这份内容占总字节数）。
    ///
    /// 脏行一直延续到文件末尾时，改动区间的**结束**用它——没有它，
    /// 最后一段脏行就没有尾巴。
    pub fn end_byte(&self) -> u64 {
        match self.lines.last() {
            Some(l) => l.origin + l.text.len() as u64 + l.eol.as_str().len() as u64,
            None => 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn get(&self, i: usize) -> Option<&Line> {
        self.lines.get(i)
    }

    /// 拼回原文（**写回时用它**）。
    ///
    /// 判据：`Lines::split(s).join() == s`，对任何 s 都成立（含混合行尾、
    /// 含末尾无换行）。这条不成立就等于"打开再保存把文件改了"。
    pub fn join(&self) -> String {
        let mut out = String::with_capacity(self.lines.iter().map(|l| l.text.len() + 2).sum());
        for l in &self.lines {
            out.push_str(&l.text);
            out.push_str(l.eol.as_str());
        }
        out
    }

    /// 行尾统计（信息栏显示"行尾"那一格）。
    pub fn eol_stats(&self) -> EolStats {
        let mut s = EolStats::default();
        for l in &self.lines {
            match l.eol {
                Eol::None => s.none += 1,
                Eol::Lf => s.lf += 1,
                Eol::CrLf => s.crlf += 1,
                Eol::Cr => s.cr += 1,
            }
        }
        s
    }
}

/// 行尾分布。界面按它显示 `CRLF` / `LF` / `Mixed` 这类标签。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EolStats {
    pub none: usize,
    pub lf: usize,
    pub crlf: usize,
    pub cr: usize,
}

impl EolStats {
    /// 这一份是纯某一种，还是混的。
    ///
    /// `none` 只在最后一行出现，不参与"混不混"的判断——否则
    /// "以 LF 结尾且末尾无换行"的普通文件会被判成混合行尾。
    pub fn is_mixed(&self) -> bool {
        let kinds = [self.lf, self.crlf, self.cr].iter().filter(|n| **n > 0).count();
        kinds > 1
    }

    /// 主导行尾（数量最多的那种）。全为空文件返回 `Eol::None`。
    pub fn dominant(&self) -> Eol {
        let items = [
            (Eol::Lf, self.lf),
            (Eol::CrLf, self.crlf),
            (Eol::Cr, self.cr),
        ];
        items
            .into_iter()
            .max_by_key(|(_, n)| *n)
            .filter(|(_, n)| *n > 0)
            .map(|(e, _)| e)
            .unwrap_or(Eol::None)
    }

    pub fn total(&self) -> usize {
        self.none + self.lf + self.crlf + self.cr
    }
}

// ---------------------------------------------------------------- 契约实现
//
// 文件模块对外的**正文投影**：只给值、不给所有权，一次要多少有上限。
// 这里是"文件模块"这一侧唯一需要知道的契约；对齐/视图的类型一个都不出现。

impl crate::text::contract::RowText for Lines {
    /// 按 `(1, z)` 取一行；`z` 越界返回 `None`（缺行不是空行，不拿 `""` 顶）。
    fn row(&self, at: crate::text::contract::Addr) -> Option<crate::text::contract::RowIn<'_>> {
        let i = at.z.checked_sub(1)? as usize;
        self.lines.get(i).map(|l| crate::text::contract::RowIn {
            addr: at,
            text: l.text.as_str(),
            eol: l.eol,
        })
    }

    /// 取一窗；`want` 与 `cap` 取小，到文件尾自然截断。
    fn rows(
        &self,
        start: crate::text::contract::Addr,
        want: usize,
        cap: usize,
    ) -> Vec<crate::text::contract::RowIn<'_>> {
        let from = start.z.saturating_sub(1) as usize;
        let n = want
            .min(cap)
            .min(self.lines.len().saturating_sub(from));
        (0..n)
            .filter_map(|k| {
                self.row(crate::text::contract::Addr::line(
                    start.z.saturating_add(k as u32),
                ))
            })
            .collect()
    }

    fn len(&self) -> u32 {
        self.lines.len() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(l: &Lines) -> Vec<&str> {
        l.lines.iter().map(|x| x.text.as_str()).collect()
    }

    #[test]
    fn splits_three_eol_kinds() {
        let l = Lines::split("a\nb\r\nc\rd");
        assert_eq!(texts(&l), vec!["a", "b", "c", "d"]);
        let eols: Vec<Eol> = l.lines.iter().map(|x| x.eol).collect();
        assert_eq!(eols, vec![Eol::Lf, Eol::CrLf, Eol::Cr, Eol::None]);
    }

    #[test]
    fn trailing_eol_does_not_add_a_phantom_line() {
        // 以行尾结束的文件，不该多出一个空行——否则两边一个带尾换行、
        // 一个不带，会凭空多出一条"差异"。
        assert_eq!(Lines::split("a\n").len(), 1);
        assert_eq!(Lines::split("a").len(), 1);
        // 但真的空行是空行。
        assert_eq!(Lines::split("a\n\n").len(), 2);
        assert_eq!(texts(&Lines::split("a\n\n")), vec!["a", ""]);
    }

    #[test]
    fn empty_text_has_no_lines() {
        assert_eq!(Lines::split("").len(), 0);
        assert!(Lines::split("").is_empty());
    }

    #[test]
    fn bare_cr_inside_a_line_is_a_line_break() {
        // 这条是参考产品源码注释里点名的坑：`str::lines()` 不认裸 `\r`，
        // 但编辑器会把 "a\rb" 显示成两行。只按 `\n` 切就会对比错误。
        let l = Lines::split("a\rb");
        assert_eq!(texts(&l), vec!["a", "b"]);
    }

    #[test]
    fn join_round_trips_everything() {
        // 写回的唯一保证：打开再保存，字节不变。
        for s in [
            "",
            "a",
            "a\n",
            "a\r\n",
            "a\r",
            "a\nb\r\nc\rd",
            "a\n\n\n",
            "\r\n\r\n",
            "中文\n第二行\r\n三",
        ] {
            assert_eq!(Lines::split(s).join(), s, "原文 {:?} 往返不一致", s);
        }
    }

    #[test]
    fn eol_stats_and_mixed() {
        let s = Lines::split("a\nb\r\nc").eol_stats();
        assert_eq!((s.lf, s.crlf, s.none), (1, 1, 1));
        assert!(s.is_mixed());
        assert_eq!(s.total(), 3);

        // 纯 LF + 末尾无换行，不算混合。
        let s = Lines::split("a\nb\nc").eol_stats();
        assert!(!s.is_mixed());
        assert_eq!(s.dominant(), Eol::Lf);

        // 空文件：没有行尾，也不叫混合。
        let s = Lines::split("").eol_stats();
        assert!(!s.is_mixed());
        assert_eq!(s.dominant(), Eol::None);
    }

    /// **读文件这一环的判据**：真实那对文件切出来的行表，内容**只有一份**、
    /// 分行与行尾都对。
    ///
    /// 三件事一起钉：
    /// 1. 行数/行尾与文件一致（405 行 LF、1029 行 CRLF）；
    /// 2. `split(原文).join() == 原文`——打开再保存字节不变（末行没被凭空补一行）；
    /// 3. **字节账**：`Σ每行文本 + Σ行尾 == 文件字节`。这一条是"只有一份拷贝"的
    ///    可测量形式：行表若把内容复制了两遍，这个和会翻倍。
    #[test]
    fn real_files_split_into_exactly_one_copy() {
        let paths: [String; 2] = [
            std::env::var("PC_P0_L")
                .unwrap_or_else(|_| r"D://Tools//16其它//1 网址收藏//Hy网址大全（备份）.html".into()),
            std::env::var("PC_P0_R")
                .unwrap_or_else(|_| r"D://Tools//16其它//1 网址收藏//Hy网址大全.html".into()),
        ];
        let (Ok(lb), Ok(rb)) = (std::fs::read(&paths[0]), std::fs::read(&paths[1])) else {
            eprintln!("跳过：夹具文件不在（{} / {}）", paths[0], paths[1]);
            return;
        };
        for (raw, want_lines, want_eol) in [(lb, 405usize, Eol::Lf), (rb, 1029usize, Eol::CrLf)] {
            let text = String::from_utf8(raw.clone()).expect("夹具是 UTF-8");
            let lines = Lines::split(&text);
            assert_eq!(lines.len(), want_lines, "行数不对：{}", &paths[0]);
            // 每行行尾一致（末行也在内：两份文件都以行尾结束，不该有 Eol::None）
            assert!(
                lines.lines.iter().all(|l| l.eol == want_eol),
                "行尾不全是 {:?}",
                want_eol
            );
            // 往返恒等（打开→保存，字节不变）
            assert_eq!(lines.join(), text, "往返不一致");
            // 字节账：一份内容 + 行尾 = 文件字节
            let body: usize = lines.lines.iter().map(|l| l.text.len()).sum();
            let eols: usize = lines.lines.iter().map(|l| l.eol.as_str().len()).sum();
            assert_eq!(
                body + eols,
                raw.len(),
                "字节账不平：正文 {body} + 行尾 {eols} != 文件 {}（说明行表里多存了一份）",
                raw.len()
            );
            // 行表自身的结构开销：每行一个 `Line`（正文之外的那点固定成本）
            eprintln!(
                "{} 行，正文 {} B + 行尾 {} B = {} B；Line {}/行（共 {} B）",
                lines.len(),
                body,
                eols,
                raw.len(),
                std::mem::size_of::<Line>(),
                lines.len() * std::mem::size_of::<Line>()
            );
        }
    }

    /// **契约实现**：按地址给行、越界给 `None`、一窗受 `cap` 限制。
    #[test]
    fn rowtext_impl_answers_by_address_and_respects_cap() {
        use crate::text::contract::{Addr, RowText};
        let l = Lines::split("a\nb\nc");
        assert_eq!(l.len(), 3);
        assert_eq!(l.row(Addr::line(2)).map(|r| r.text), Some("b"));
        assert_eq!(l.row(Addr::line(2)).map(|r| r.addr.z), Some(2));
        assert!(l.row(Addr::line(0)).is_none(), "z 从 1 起，0 越界");
        assert!(l.row(Addr::line(4)).is_none(), "过尾给 None，不是空串");

        let w = l.rows(Addr::line(2), 10, 2);
        assert_eq!(w.len(), 2, "cap=2 时最多两行");
        assert_eq!(w[0].text, "b");
        assert_eq!(w[1].text, "c");

        let tail = l.rows(Addr::line(3), 10, 10);
        assert_eq!(tail.len(), 1, "到文件尾自然截断");
    }

    #[test]
    fn blank_lines_are_only_whitespace() {
        assert!(Line::new("", Eol::Lf).is_blank());
        assert!(Line::new("   \t", Eol::Lf).is_blank());
        assert!(!Line::new("x", Eol::Lf).is_blank());
        // U+3000（全角空格）在 Unicode 里算空白，`trim` 会去掉它。
        assert!(Line::new("\u{3000}", Eol::Lf).is_blank());
    }
}
