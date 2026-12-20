//! 文本显示辅助：TAB 展开、字符/字节/显示位换算、折行与量宽（零状态纯函数）。
//!
//! 从 `gpui.rs` 拆出（E7）：只依赖 `gpui` 的排版测量接口，不持页面状态。

#![allow(dead_code)]

use ::gpui::*;
use pc_core::text::contract::Kind;

/// TAB 的出厂显示宽度（照旧层 `TAB_WIDTH`）。实际宽度随会话 `TextRules.tab_width` 走，
/// 由调用方传入（`TextView` 从 `ViewManager::tab_width` 取，见 `text.tab_width`）。
pub(crate) const TAB_WIDTH: usize = pc_core::text_rules::DEFAULT_TAB_WIDTH as usize;

// ---------------------------------------------------------------- 纯文本显示辅助

/// 把一行摊成**显示串**：TAB 展开到下一个 `tab_width` 的倍数。
/// 返回 `(显示字符, 每个显示位对应的源字符列 + 末尾哨兵)`（照旧层 `display_row`）。
pub(super) fn display_row(line: &str, tab_width: usize) -> (Vec<char>, Vec<usize>) {
    let tab_width = tab_width.max(1);
    let mut disp: Vec<char> = Vec::new();
    let mut src_of: Vec<usize> = Vec::new();
    let mut src_len = 0usize;
    for (col, ch) in line.chars().enumerate() {
        src_len = col + 1;
        if ch == '\t' {
            let n = tab_width - (disp.len() % tab_width);
            for _ in 0..n {
                disp.push(' ');
                src_of.push(col);
            }
        } else {
            disp.push(ch);
            src_of.push(col);
        }
    }
    src_of.push(src_len);
    (disp, src_of)
}

/// 每个源字符列对应的字节偏移（末尾哨兵 = 文本字节长）。
pub(super) fn char_bytes(text: &str) -> Vec<usize> {
    let n = text.chars().count();
    let mut out = vec![0usize; n + 1];
    for (i, (b, _)) in text.char_indices().enumerate() {
        out[i] = b;
    }
    out[n] = text.len();
    out
}

/// 字节偏移 → UTF-16 偏移（单元格内文本坐标，给输入法接口用）。
pub(super) fn byte_to_u16(text: &str, byte: usize) -> usize {
    let mut b = byte.min(text.len());
    while b > 0 && !text.is_char_boundary(b) {
        b -= 1;
    }
    text[..b].chars().map(char::len_utf16).sum()
}

/// UTF-16 偏移 → 字节偏移（单元格内文本坐标；末尾越界钳到 len）。
pub(super) fn u16_to_byte(text: &str, off: usize) -> usize {
    let mut seen = 0usize;
    for (b, ch) in text.char_indices() {
        if seen >= off {
            return b;
        }
        seen += ch.len_utf16();
    }
    text.len()
}

/// 源字符列 → 显示位（第一个 `>= col` 的显示位；没有就取末尾哨兵）。
pub(super) fn disp_index(src_of: &[usize], col: usize) -> usize {
    src_of
        .iter()
        .position(|&s| s >= col)
        .unwrap_or_else(|| src_of.len().saturating_sub(1))
}

/// 字节偏移 → 显示位。字节不在字符边界就向下取整到所在字符。
pub(super) fn byte_to_disp(text: &str, src_of: &[usize], byte: usize) -> usize {
    let cb = char_bytes(text);
    let byte = byte.min(text.len());
    let char_col = match cb.binary_search(&byte) {
        Ok(i) => i,
        Err(i) => i.saturating_sub(1),
    };
    disp_index(src_of, char_col)
}

/// 按真实排版量宽度的一次 `shape`（照旧层 `shape`）。
pub(super) fn shape(text: &str, size: f32, family: &SharedString, window: &Window) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: font(family.clone()),
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text.to_string().into(), px(size), &[run], None)
}

/// 折行（显示位区间）：返回该行切成哪几段（**显示字符**区间，至少一段 `(0,0)`）。
///
/// 与旧层 `wrap_row` 同一套判定：放得下就不排版（`n * size * 1.2 <= text_w`），
/// 否则摊 TAB 后交给 `text_wrap::wrap_boundaries`（测量走真 `shape`）。
pub(super) fn wrap_text(
    text: &str,
    text_w: f32,
    size: f32,
    family: &SharedString,
    window: &Window,
    tab_width: usize,
) -> Vec<(usize, usize)> {
    let n = text.chars().count();
    if n == 0 {
        return vec![(0, 0)];
    }
    let text_w = text_w.max(size * 2.0);
    if !text.contains('\t') && n as f32 * size * 1.2 <= text_w {
        return vec![(0, n)];
    }
    let (disp, _) = display_row(text, tab_width);
    if disp.is_empty() {
        return vec![(0, 0)];
    }
    if disp.len() as f32 * size * 1.2 <= text_w {
        return vec![(0, disp.len())];
    }
    let disp_text: String = disp.iter().collect();
    let mut char_of_byte = vec![0usize; disp_text.len() + 1];
    {
        let mut c = 0usize;
        for (b, ch) in disp_text.char_indices() {
            for k in b..b + ch.len_utf8() {
                char_of_byte[k] = c;
            }
            c += 1;
        }
        char_of_byte[disp_text.len()] = c;
    }
    let bounds = crate::text_wrap::wrap_boundaries(
        &disp_text,
        text_w,
        crate::text_wrap::WrapIndent::None,
        |s| f32::from(shape(s, size, family, window).width),
    );
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut start = 0usize;
    for b in bounds {
        let cut = char_of_byte.get(b.ix).copied().unwrap_or(disp.len());
        if cut > start {
            out.push((start, cut));
            start = cut;
        }
    }
    if start < disp.len() || out.is_empty() {
        out.push((start, disp.len()));
    }
    out
}

pub(super) fn prev_boundary(text: &str, col: usize) -> usize {
    let mut c = col.min(text.len());
    if c == 0 {
        return 0;
    }
    c -= 1;
    while c > 0 && !text.is_char_boundary(c) {
        c -= 1;
    }
    c
}

pub(super) fn next_boundary(text: &str, col: usize) -> usize {
    let mut c = col.min(text.len());
    if c >= text.len() {
        return text.len();
    }
    c += 1;
    while c < text.len() && !text.is_char_boundary(c) {
        c += 1;
    }
    c.min(text.len())
}

pub(super) fn fmt_bytes(n: u64) -> String {
    const K: f64 = 1024.0;
    let f = n as f64;
    if f < K {
        format!("{n} B")
    } else if f < K * K {
        format!("{:.1} KB", f / K)
    } else {
        format!("{:.1} MB", f / (K * K))
    }
}

pub(super) fn mid_width(size: f32) -> f32 {
    size * 1.8
}

pub(super) fn seam_glyph(kind: Kind, minor: bool) -> &'static str {
    if minor {
        return "≈";
    }
    match kind {
        Kind::Same => "=",
        Kind::Blank => "",
        _ => "≠",
    }
}

// ---------------------------------------------------------------- 纯逻辑单测

#[cfg(test)]
mod tests {
    // 只引纯函数：`use super::*` 会把 GPUI 类型拖进测试上下文，宏展开顶到递归上限。
    use super::{
        byte_to_disp, byte_to_u16, char_bytes, disp_index, display_row, fmt_bytes, next_boundary,
        prev_boundary, seam_glyph, u16_to_byte,
    };
    use pc_core::text::contract::Kind;

    #[test]
    fn display_expands_tabs_and_maps_back() {
        let (disp, src) = display_row("a\tb", 4);
        assert_eq!(disp.len(), 1 + 3 + 1);
        assert_eq!(disp.iter().collect::<String>(), "a   b");
        assert_eq!(src.len(), disp.len() + 1);
        assert_eq!(disp_index(&src, 0), 0);
        assert_eq!(disp_index(&src, 1), 1);
        assert_eq!(disp_index(&src, 2), 4);
        let cb = char_bytes("a\tb");
        assert_eq!(cb, vec![0, 1, 2, 3]);
        assert_eq!(byte_to_disp("a\tb", &src, 2), 4, "b 字节 2 → 显示位 4");
        assert_eq!(byte_to_disp("a\tb", &src, 1), 1, "tab 字节 1 → 显示位 1");
        // TAB 宽度可配：宽度 8 时 a 后补到第 8 列；宽度 1 时一个 TAB 只占 1 列
        let (d8, _) = display_row("a\tb", 8);
        assert_eq!(d8.len(), 1 + 7 + 1);
        assert_eq!(d8.iter().collect::<String>(), "a       b");
        let (d1, _) = display_row("a\tb", 1);
        assert_eq!(d1.iter().collect::<String>(), "a b");
        // 宽度 0 兜底为 1，不除零
        let (d0, _) = display_row("a\tb", 0);
        assert_eq!(d0.iter().collect::<String>(), "a b");
    }

    #[test]
    fn display_handles_cjk_and_edges() {
        let (disp, src) = display_row("中\t文", 4);
        assert_eq!(disp.len(), 1 + 3 + 1);
        assert_eq!(disp_index(&src, 1), 1);
        assert_eq!(disp_index(&src, 2), 4);
        let (empty, src_e) = display_row("", 4);
        assert!(empty.is_empty());
        assert_eq!(src_e, vec![0]);
        assert_eq!(byte_to_disp("", &src_e, 0), 0);
    }

    #[test]
    fn byte_boundaries_round_trip_utf8() {
        let s = "a中b";
        let cb = char_bytes(s);
        assert_eq!(cb, vec![0, 1, 4, 5]);
        // 落在多字节字符内部（字节 2）→ 向下取到 'a' 之后的位置
        let mut c = 2;
        while c > 0 && !s.is_char_boundary(c) {
            c -= 1;
        }
        assert_eq!(c, 1);
        assert_eq!(prev_boundary(s, 4), 1);
        assert_eq!(next_boundary(s, 1), 4);
        assert_eq!(next_boundary(s, 4), 5);
        assert_eq!(prev_boundary(s, 0), 0);
    }

    #[test]
    fn seam_glyph_covers_minor_before_kind() {
        assert_eq!(seam_glyph(Kind::Changed, true), "≈");
        assert_eq!(seam_glyph(Kind::Same, false), "=");
        assert_eq!(seam_glyph(Kind::Only0, false), "≠");
        assert_eq!(seam_glyph(Kind::Blank, false), "");
    }

    #[test]
    fn bytes_format_readable() {
        assert_eq!(fmt_bytes(0), "0 B");
        assert_eq!(fmt_bytes(1024), "1.0 KB");
        assert_eq!(fmt_bytes(1024 * 1024), "1.0 MB");
    }
    /// 输入法单元格内 UTF-16 ↔ 字节换算：汉字（3 字节 / 1 UTF-16）与四字节字（2 UTF-16）。
    #[test]
    fn u16_byte_roundtrip_for_ime_ranges() {
        let s = "a你b\u{1F600}c";
        assert_eq!(u16_to_byte(s, 0), 0);
        assert_eq!(u16_to_byte(s, 1), 1);
        assert_eq!(u16_to_byte(s, 2), 1 + "你".len());
        assert_eq!(u16_to_byte(s, 3), 1 + "你".len() + 1);
        assert_eq!(u16_to_byte(s, 5), 1 + "你".len() + 1 + "\u{1F600}".len());
        assert_eq!(u16_to_byte(s, 99), s.len());
        assert_eq!(byte_to_u16(s, 0), 0);
        assert_eq!(byte_to_u16(s, 1 + "你".len()), 2);
        assert_eq!(byte_to_u16(s, 1 + "你".len() + 1), 3);
        assert_eq!(byte_to_u16("", 5), 0);
    }

}
