//! 呈现接缝：**进编辑器的内容必须先过比较模块**，不许直接写进去。
//!
//! ## 为什么要有这一层
//!
//! 编辑器负责"显示与输入"，但它不知道哪几行不同、差异在哪几个字上——那是比较
//! 模块的事。若把行文本直接塞给编辑器，着色就只能在编辑器里"顺手再算一遍"：
//! 同一件事两个实现，必然一个对一个错（而且错的那个在界面上更好看，最难发现）。
//!
//! 所以行数据进编辑器之前先经过 [`Presenter`]：
//!
//! ```text
//! 块读 → 行（原数据） → Presenter → 行 + 标记 → 编辑器渲染
//! ```
//!
//! ## 比较模块没完成时怎么办
//!
//! 用 [`RawPresenter`]：**原样返回，不加任何标记**。界面表现与"没有比较"完全一致
//! （不着色、不标差异），但接口已经在位——比较模块做完后换成它的实现即可，
//! 编辑器一行都不用改。
//!
//! 这就是"先做接口"的意思：**空实现要真的能用**，而不是留个 `todo!()` 等以后填。

/// 一行的标记。来自比较模块。
///
/// 现在只有"没有比较"这一档；比较模块落地后在这里加 `Equal/Same/Different/
/// OnlyLeft/OnlyRight`，编辑器按它上色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RowMark {
    /// 还没比较（`RawPresenter` 的产物）。
    #[default]
    Uncompared,
}

/// 交给编辑器渲染的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowView {
    pub text: String,
    pub mark: RowMark,
}

impl RowView {
    pub fn raw(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            mark: RowMark::Uncompared,
        }
    }
}

/// 行 → 可显示的行。**比较模块挂在这里**。
pub trait Presenter {
    /// 把一块的行变成可渲染的行（顺序、条数都必须保持一致）。
    ///
    /// 为什么按块传：着色是"这一行和对面那一行比"，比较模块需要块级上下文；
    /// 一行一行问等于把分块读的好处丢掉。
    fn present(&self, block: usize, lines: &[String]) -> Vec<RowView>;
}

/// **空实现**：原样返回、不加标记。
///
/// 比较模块没接上时用它。刻意不叫 `NoopPresenter`：它不是"什么都不做"，
/// 它是"如实反映——还没比较"，界面据此不着色（而不是假装全都相同）。
#[derive(Debug, Default, Clone, Copy)]
pub struct RawPresenter;

impl Presenter for RawPresenter {
    fn present(&self, _block: usize, lines: &[String]) -> Vec<RowView> {
        lines.iter().map(RowView::raw).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 空实现必须**原样返回**：条数一致、内容一致、标记是"未比较"。
    #[test]
    fn raw_presenter_returns_input_verbatim() {
        let lines: Vec<String> = ["a", "b", ""].iter().map(|s| s.to_string()).collect();
        let out = RawPresenter.present(7, &lines);
        assert_eq!(out.len(), lines.len());
        for (o, l) in out.iter().zip(lines.iter()) {
            assert_eq!(&o.text, l);
            assert_eq!(o.mark, RowMark::Uncompared);
        }
    }

    /// `RowMark` 的默认值是"未比较"——新增标记时别把默认改错（默认错会让
    /// 没比较的行看起来像"相同"，那是撒谎）。
    #[test]
    fn default_mark_is_uncompared() {
        assert_eq!(RowMark::default(), RowMark::Uncompared);
    }
}
