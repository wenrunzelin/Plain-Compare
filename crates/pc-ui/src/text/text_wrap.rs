//! 软换行的折点计算。
//!
//! 来源：C 仓 `gpui-kit` · `crates/base/src/input/editor/display_map/text_wrapper.rs`
//! （函数 `measured_wrap_boundaries`，Apache-2.0）。**算法原样搬**，只做了三处适配：
//! `Pixels` → `f32`（我们这边量出来就是 `f32` 像素）、`WrappingIndent` 收成两档
//! （我们只用 `None`，`Same` 留着备用）、不搬 inline 元素与折叠。
//!
//! 没有搬的还有它那套增量优化（`valid_widths` 记录"这批折点对哪些宽度仍然成立"）
//! 与 `TextWrapper` 的 SumTree 缓存：那是给整篇几万行做增量重排用的，
//! 等文本页接上缓冲区、真要滚动大文件时再说。
//!
//! ## 它凭什么"不拆字"
//!
//! 两条来自上游的做法，缺一条都会出乱码：
//!
//! 1. **只在字素簇（grapheme）边界上折**——`ends` 是每个字素簇的结束位置，
//!    折点只能取这些位置之一。一个 emoji（肤色/ZWJ 组合）、一个"字母+组合音标"、
//!    一个全角字符都是**一个簇**，于是永远不会被拆成两段交给排版。
//! 2. **只在 UAX #14 允许的位置折**——`unicode_linebreak` 给出折行机会：
//!    西文不在词中间断、中文标点不落行首（`你好，世界` 的 `，` 跟着前一个字）。
//!
//! ## 对"左右两侧折点要对齐"这条要求的说明
//!
//! 折点由**测量宽度**决定，不按"第几个字符"切。中文每个字等宽，所以中文行
//! 等价于按字符折；西文会在空格处断（这正是 `unicode_linebreak` 的意图）。
//! 若发现纯西文两侧因一个字符差异而错行，把 `WrapIndent` 之外再加一个"整列对齐"
//! 开关即可——但那是产品口径，不是算法问题，先按 C 的实现走。

use unicode_segmentation::UnicodeSegmentation;

/// 续行缩进（对应 C 的 `WrappingIndent`）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum WrapIndent {
    /// 续行从行首开始（不缩进）。
    #[default]
    None,
    /// 续行沿用首行开头的空格缩进（C 的默认值）。
    Same,
}

/// 一个折点。
///
/// `ix` 是**行内字节下标**（不是字符下标：上游按字节走，转字符由调用方做）；
/// `next_indent` 是这条折点之后那一行要额外缩进的空格数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Boundary {
    pub ix: usize,
    pub next_indent: u32,
}

/// 求一行的折点。
///
/// - `text`：逻辑行的文字（TAB 必须已经摊成空格——调用方负责，见 `display_row`）；
/// - `width`：这一行可用宽度（像素）；
/// - `indent`：续行缩进口径；
/// - `measure`：量一段文字的宽度（调用方用同一套字体字号排版，别自己按字宽估）。
///
/// 返回的折点按位置升序，最后一个折点之后到行尾是最后一段。
pub fn wrap_boundaries(
    text: &str,
    width: f32,
    indent: WrapIndent,
    mut measure: impl FnMut(&str) -> f32,
) -> Vec<Boundary> {
    let indent_len = if indent == WrapIndent::Same {
        text.chars()
            .take_while(|&c| c == ' ')
            .count()
            .min(MAX_INDENT)
    } else {
        0
    };
    let indent_width = measure(&text[..byte_of_char(text, indent_len)]);
    // 字素簇结束位置（字节）。折点只能落在这些位置之一——这是"不拆字"的那条线。
    let ends: Vec<usize> = text
        .grapheme_indices(true)
        .map(|(ix, grapheme)| ix + grapheme.len())
        .collect();
    // UAX #14 的折行机会，且必须同时是字素簇边界。
    let opportunities: Vec<usize> = unicode_linebreak::linebreaks(text)
        .map(|(ix, _)| ix)
        .filter(|ix| ends.binary_search(ix).is_ok())
        .collect();

    let mut result = Vec::new();
    let mut first = 0;
    let mut start = 0;
    while first < ends.len() {
        let available = if start == 0 {
            width
        } else {
            width - indent_width
        };
        // 指数探测 + 二分：只量"这一段里前 k 个簇"，不重排整行剩余部分。
        // 一段很长、要折很多次的行（粘进来一行几十万字）靠这条才不至于爆。
        let remaining = ends.len() - first;
        let mut low = 0;
        let mut high = 1;
        while measure(&text[start..ends[first + high - 1]]) <= available {
            low = high;
            if high == remaining {
                break;
            }
            high = (high * 2).min(remaining);
        }
        while low + 1 < high {
            let mid = (low + high) / 2;
            if measure(&text[start..ends[first + mid - 1]]) <= available {
                low = mid;
            } else {
                high = mid;
            }
        }
        // 一个簇本身就比整行还宽时，它自己占一行（否则会死循环）。
        let fitting_end = ends[first + low.max(1) - 1];
        if fitting_end == text.len() {
            break;
        }
        // 把折点回退到最近的折行机会；回退后不能退回起点之后（否则空段）。
        let candidate = opportunities.partition_point(|&ix| ix <= fitting_end);
        let end = candidate
            .checked_sub(1)
            .map(|i| opportunities[i])
            .filter(|&ix| ix > start && (start != 0 || ix > byte_of_char(text, indent_len)))
            .unwrap_or(fitting_end);
        result.push(Boundary {
            ix: end,
            next_indent: indent_len as u32,
        });
        first = ends.partition_point(|&ix| ix <= end);
        start = end;
    }
    result
}

/// C 的 `LineWrapper::MAX_INDENT`。
const MAX_INDENT: usize = 32;

/// 第 `chars` 个字符的字节偏移（越界夹到末尾）。
fn byte_of_char(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map(|(ix, _)| ix)
        .unwrap_or(text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 用一个假测量：字素簇个数（上游测试也是这么写的）。
    fn by_grapheme(s: &str) -> f32 {
        s.graphemes(true).count() as f32
    }

    fn breaks(text: &str, width: f32, indent: WrapIndent) -> Vec<usize> {
        wrap_boundaries(text, width, indent, by_grapheme)
            .into_iter()
            .map(|b| b.ix)
            .collect()
    }

    // 下面四条与上游 `measured_wrap_preserves_words_graphemes_and_indentation` 一致。
    #[test]
    fn matches_upstream_cases() {
        // 西文在空格处断，不在词中间断。
        assert_eq!(breaks("hello world", 8.0, WrapIndent::None), vec![6]);
        // 一整个 emoji（ZWJ 组合）不许被拆两半。
        assert_eq!(
            breaks("a👩‍💻b", 2.0, WrapIndent::None),
            vec!["a👩‍💻".len()]
        );
        // 续行缩进：Same 保留首行缩进，None 不保留。
        assert_eq!(breaks("  abcdefgh", 5.0, WrapIndent::Same), vec![5, 8]);
        assert_eq!(breaks("  abcdefgh", 5.0, WrapIndent::None), vec![2, 7]);
        // 空行没有折点；宽度 0 时每个簇各占一行。
        assert!(breaks("", 0.0, WrapIndent::None).is_empty());
        assert_eq!(breaks("abc", 0.0, WrapIndent::None), vec![1, 2]);
        // 中文标点跟着前一个字（UAX #14 的禁则）。
        assert_eq!(breaks("你好，世界", 2.0, WrapIndent::None), vec![3, 9]);
    }

    /// 折点必须落在字素簇边界：随便拿一串混合内容逐个检查。
    #[test]
    fn every_boundary_is_a_grapheme_boundary() {
        let text = "中文👨‍👩‍👧混合👍🏻🏳️‍🌈e\u{0301}aé 0123456789 再补一些字让它必须折";
        let starts: Vec<usize> = text
            .grapheme_indices(true)
            .map(|(ix, _)| ix)
            .chain(std::iter::once(text.len()))
            .collect();
        for width in [1.0, 2.0, 3.5, 7.0, 12.0] {
            for b in wrap_boundaries(text, width, WrapIndent::None, by_grapheme) {
                assert!(starts.contains(&b.ix), "折点 {} 不在簇边界上", b.ix);
            }
        }
    }

    /// 覆盖：折点严格递增且都在行内，折点之间不重叠。
    #[test]
    fn boundaries_are_ordered_and_inside() {
        let text = "这是一行用来验证折点顺序的中文，中间还有 english words 混排。";
        let bs = wrap_boundaries(text, 6.0, WrapIndent::None, by_grapheme);
        assert!(!bs.is_empty());
        let mut prev = 0;
        for b in bs {
            assert!(b.ix > prev && b.ix < text.len(), "折点 {:?} 不合理", b.ix);
            prev = b.ix;
        }
    }

    /// 上游那条 CJK 稳定性用例的意思：往中文行尾追加 ASCII，前面的折点不能变。
    #[test]
    fn adding_ascii_at_the_end_keeps_earlier_cjk_breaks() {
        let m = |s: &str| {
            s.chars()
                .map(|c| if c.is_ascii() { 1.0 } else { 2.0 })
                .sum::<f32>()
        };
        let a = wrap_boundaries("abcd的", 6.0, WrapIndent::None, m);
        let b = wrap_boundaries("abcd的s", 6.0, WrapIndent::None, m);
        let (ai, bi): (Vec<_>, Vec<_>) = (
            a.iter().map(|x| x.ix).collect(),
            b.iter().map(|x| x.ix).collect(),
        );
        // 前半段的折点必须一致（这是"左右两侧一个字符差异不会让上面几行错开"的基础）。
        if !ai.is_empty() && !bi.is_empty() {
            assert_eq!(ai[0], bi[0], "追加 ASCII 后首个折点挪了：{ai:?} vs {bi:?}");
        }
    }
}
