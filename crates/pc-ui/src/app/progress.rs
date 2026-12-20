//! 文件操作进度渲染（从 `foundation/progress.rs` 拆出，2026-12-20）。
//!
//! 通用对话框壳/版面算术/清单滚动仍在 `foundation/progress.rs`；这里只是
//! 依赖文件操作进度模型（`OpProgress`）的那部分渲染，经 `crate::progress::*` 统一导出。

pub(crate) use crate::folder::ops::OpProgress;
pub(crate) use crate::foundation::progress::*;

use gpui::*;
use pc_core::bytes::{human, human_pair};
use pc_core::lang::keys;
use pc_core::{FontRole, Role};

use crate::{Metrics, Theme};

/// 进度块：一根条 + 三行字。**四个操作共用这一份**，改口径只改这里。
///
/// 三行的顺序照旧栈 `CopyProgressForm`（字节 → 件数 → 当前项）：
/// 字节是"搬了多少"，件数是"还剩几件"，当前项回答"现在卡在哪个文件上"。
pub(crate) fn progress_block(
    theme: &Theme,
    metrics: &Metrics,
    i18n: &crate::i18n::I18n,
    width: f32,
    p: &OpProgress,
) -> AnyElement {
    let small = theme.font_size(FontRole::Small);
    let gap = px(metrics.gap.value());
    let percent = p.percent();
    let filled = (width * (percent as f32 / 100.0)).max(0.0);

    // 「已复制 x / y」两边必须**同一档单位**：否则会出现 `900.0 KB / 1.2 MB`，
    // 百分比还得用户自己心算（旧栈 `BytePairText` 就是为这个写的）。
    let (done_text, total_text) = human_pair(p.done(), p.total());
    let bytes_line = format!(
        "{} {} / {}（{}%）· {}/s",
        i18n.t(keys::PROGRESS_BYTES),
        done_text,
        total_text,
        percent,
        human(p.speed().max(0.0) as u64)
    );
    // 件数显示"正在第几个"：已完成 n 时正在做 n+1（旧栈 `FProgIndex + 1`）。
    let current_index = (p.files_done() + 1).min(p.files_total().max(1));
    let files_line = format!(
        "{} {} / {}",
        i18n.t(keys::PROGRESS_FILES),
        current_index,
        p.files_total()
    );

    let mut col = div()
        .flex()
        .flex_col()
        .gap(gap)
        .child(
            div()
                .w(px(width))
                .h(px(8.0))  // g8-ok: 进度条高 8px：图形尺寸
                .rounded_md()
                .bg(rgb(theme.color(Role::SurfaceAlt)))
                .child(
                    div()
                        .w(px(filled))
                        .h(px(8.0))  // g8-ok: 进度条高 8px
                        .rounded_md()
                        .bg(rgb(theme.color(Role::Accent))),
                ),
        )
        .child(
            div()
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextPrimary)))
                .child(bytes_line),
        )
        .child(
            div()
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextPrimary)))
                .child(files_line),
        );
    if !p.current().is_empty() {
        col = col.child(
            div()
                .text_size(px(small))
                // 三行同色、都用正文色：它们是一组信息，谁都不该比谁更弱。
                // 用次级色的后果是"正文黑、数据蓝灰"两类颜色并排（实报过）。
                .text_color(rgb(theme.color(Role::TextPrimary)))
                .child(format!(
                    "{}：{}",
                    i18n.t(keys::PROGRESS_CURRENT),
                    short_name(p.current())
                )),
        );
    }
    col.into_any_element()
}

/// 长路径掐头留尾：**尾部是文件名本体，比前面几层目录有用**（旧栈 `ShortName`）。
fn short_name(rel: &str) -> String {
    const MAX: usize = 64;
    let chars: Vec<char> = rel.chars().collect();
    if chars.len() <= MAX {
        return rel.to_string();
    }
    let tail: String = chars[chars.len() - (MAX - 1)..].iter().collect();
    format!("…{tail}")
}

/// 清单里一行的**路径**：根 + 相对路径 → 绝对路径，掐中间。
///
/// 为什么清单必须给绝对路径（2026-11-08 搭档报"完全看不出是删除哪个文件"）：
/// 相对路径在**两侧都可能存在**（左右根不同、里面同名同构），单看 `a\b.zip`
/// 根本没有信息量——用户要回答的是"盘上哪一个文件"。绝对路径自带盘符与根，
/// 一眼就能分清是哪一侧、也能直接拿去核实。
///
/// 长度靠 [`path_line`] 掐中间：留盘符 + 文件名，中间省略。
pub(crate) fn abs_line(root: &str, rel: &str) -> String {
    // 分隔符统一成**本机的**：core 里的路径一律用 `/`（跨平台），而用户在
    // Windows 上看到的应当是 `\`——清单里的路径是要被拿去核对、复制的。
    let joined = pc_core::join_rel(root, rel);
    let sep = std::path::MAIN_SEPARATOR;
    let native: String = joined
        .chars()
        .map(|c| if c == '/' || c == '\\' { sep } else { c })
        .collect();
    path_line(&native)
}

#[cfg(test)]
mod tests {
    #[test]
    fn abs_line_uses_the_native_separator() {
        // 清单里的路径是给人核对、复制的：分隔符要跟**本机**一致。
        // core 内部一律 `/`，出了这层就换成本机的（Windows 上是 `\`）。
        let got = super::abs_line("D:/data", "sub/x.txt");
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(got, format!("D:{sep}data{sep}sub{sep}x.txt"));
    }
}
