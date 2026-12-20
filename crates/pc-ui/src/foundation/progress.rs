//! 通用对话框面板与版面算术（**公共件**；2026-12-20 从进度渲染拆开）。
//!
//! 这里只留与文件操作无关的通用件：对话框外壳 [`dialog_panel`]、宽度/折行估算
//! （`DLG_W`/`text_em`/`wrap_lines`/`fit_height`...）与可滚清单 [`scroll_list`]、
//! 路径一行显示 [`path_line`]。文件操作进度的渲染在 `app/progress.rs`。

use gpui::*;
use pc_core::{FontRole, Role};

use crate::{Metrics, Theme};

/// 绝对路径的**一行显示**：短的原样，长的掐中间、两头都留。
///
/// 只掐尾（`short_name` 那种）会丢掉盘符——而"这些文件在哪一侧"正是删除确认框
/// 要回答的第一个问题。所以前半段留到盘符根（`D:\` / `\\server\share\`），
/// 后半段保证**文件名完整**，中间一个 `…`。
///
/// 为什么不在清单里就折行：行高是按"一行"算的，折行会让滑块比例失真；
/// 而一行放不下时，用户真正要读的是"哪个盘、哪个文件"。
pub(crate) fn path_line(abs: &str) -> String {
    const MAX: usize = 72;
    let chars: Vec<char> = abs.chars().collect();
    if chars.len() <= MAX {
        return abs.to_string();
    }
    // 前半段：到第一个分隔符（含）。`D:\a\b` → `D:\`；`\\srv\share\x` → `\\srv\`。
    let head_end = abs
        .char_indices()
        .find(|(i, c)| *i > 0 && (*c == '\\' || *c == '/'))
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    let head: String = chars[..abs[..head_end].chars().count()].iter().collect();
    let keep_tail = MAX.saturating_sub(head.chars().count() + 1);
    let tail: String = chars[chars.len() - keep_tail..].iter().collect();
    format!("{head}…{tail}")
}

/// 对话框的固定宽度。开窗、估宽、折行估算**只认这一个数**。
pub(crate) const DLG_W: f32 = 760.0;

/// `dialog_panel` 的内边距总和（`p_4()` 是上下 16、左右 16）。
pub(crate) const DLG_PAD: f32 = 32.0;

/// 一行文字的**宽度当量**：中文按 1 个字宽、ASCII 按 0.55。
///
/// 只用来估"这句话会不会折行"，不求精确——估偏一点点，后果是多几像素空白
/// 或少一行；估错的代价远小于"窗口跟着内容长"省下的那片空白。
pub(crate) fn text_em(line: &str) -> f32 {
    line.chars()
        .map(|c| if c.is_ascii() { 0.55 } else { 1.0 })
        .sum()
}

/// 一段文字在 `width` 宽、`size` 字号下**折成几行**（空串算 0 行）。
///
/// 对话框估高与提示窗估宽都用它：折行这件事只有一份算法，才不会
/// "这边以为一行、那边按两行留位"。
pub(crate) fn wrap_lines(text: &str, width: f32, size: f32) -> usize {
    if text.is_empty() {
        return 0;
    }
    let per_line = (width / size.max(1.0)).max(1.0);
    text.lines()
        .map(|line| {
            if line.is_empty() {
                1
            } else {
                (text_em(line) / per_line).ceil().max(1.0) as usize
            }
        })
        .sum()
}

/// 对话框正文里某段文字占几行（宽度按 `DLG_W` 减内边距算）。
pub(crate) fn text_rows(theme: &Theme, role: FontRole, text: &str) -> usize {
    wrap_lines(
        text,
        DLG_W - DLG_PAD,
        theme.font_size(role),
    )
}

/// 清单一行的高度。`scroll_list` 与 `fit_height` **必须用同一份**，
/// 否则估算的窗口高与实际排版差一行，滚动条会时有时无地闪。
fn list_line_h(theme: &Theme) -> f32 {
    theme.font_size(FontRole::Small) * 1.6 + 2.0
}

/// 清单区的**高度上限**（超过就滚动）。
fn list_cap_h(theme: &Theme) -> f32 {
    theme.font_size(FontRole::Small) * 16.0
}

/// 清单区实际占的高度：放得下就跟内容走，放不下就封顶（此时才出现滚动条）。
pub(crate) fn list_area_h(theme: &Theme, rows: usize) -> f32 {
    let line = list_line_h(theme);
    ((rows.max(1) as f32) * line).min(list_cap_h(theme)).max(line)
}

/// 按内容估一个确认框应有的**高度**（逻辑像素）。
///
/// 为什么必须估：gpui 0.2.2 没有"窗口高度自适应内容"，开窗那一刻就得给一个数。
/// 早先三个对话框都写死 `560 * 字号缩放`——三项的删除确认框下面空一大片，
/// 正是搭档说的"不协调"。
///
/// 估的规则（宁高勿低：估矮了会把按钮顶出窗口，那是旧栈踩过的坑）：
///
/// - 每个文字块按 `字号 × 1.6 × 折行数`；1.6 比实际行距宽一点，留出量；
/// - 块与块之间 `metrics.gap`；
/// - 清单单独给（它有自己的上限，见 [`list_area_h`]）；
/// - 标题行、按钮、上下内边距各算一份，末尾再留 12px。
///
/// `blocks` 是**这个阶段真正会画出来的文字块**（字号档, 行数）——调用方不许
/// 把没画的块算进来，也不许漏掉画了的，否则窗口就与内容对不上。
/// 非文字的东西（进度条、复选框）用 `extra_h` 补。
pub(crate) fn fit_height(
    theme: &Theme,
    metrics: &Metrics,
    blocks: &[(FontRole, usize)],
    list_rows: Option<usize>,
    extra_h: f32,
) -> f32 {
    let gap = metrics.gap.value();
    let mut content = 0.0_f32;
    let mut n = 0_usize;
    for (role, rows) in blocks {
        if *rows == 0 {
            continue;
        }
        content += theme.font_size(*role) * 1.6 * *rows as f32;
        n += 1;
    }
    if let Some(rows) = list_rows {
        content += list_area_h(theme, rows);
        n += 1;
    }
    if n > 1 {
        content += gap * (n - 1) as f32;
    }
    // 不是文字块的东西（进度条、复选框方框）由调用方按实测高度补进来。
    content += extra_h.max(0.0);
    if extra_h > 0.0 {
        // 它也是一个"块"，与相邻文字之间有 gap。
        content += gap;
    }

    let heading = theme.font_size(FontRole::Heading) * 1.6 + 8.0; // + `pb_2`
    let button = theme.font_size(FontRole::Small) * 1.5 + 8.0; // + `py_1` 上下
    let h = DLG_PAD + heading + content + gap * 2.0 + button + 12.0;
    // 下限 180：一句结论的对话框就是矮条（系统确认框也这样），再抬高只剩空白；
    // 上限 820：清单已经封顶，再高没意义。
    h.clamp(180.0, 820.0)
}

/// 对话框里的**可滚清单**（"将复制 / 将粘贴 / 将被删除"那一块）。
///
/// 三件事，前两件缺一件用户就会以为"只处理看得见这些"：
///
/// 1. 清单区自己可滚，**高度确定**（`h()` 而不是 `flex_1()`）——`overflow_y_scroll`
///    只有在高度确定时才判得出溢出，`flex_1` 给的"分配高度"它不认（实测：
///    滚轮不动、`max_offset` 一直是 0）；
/// 2. 溢出时**画出滚动条**。这里自绘、按行数比例算，不用 `v_scroll_bar`：那个在这个
///    窗口里恒返回 `None`（同样是 `max_offset` 为 0 的后果）。滑块比轨道短本身
///    就是"还有更多"的信号。
/// 3. **不溢出时不画**（2026-11-08 搭档报"没有需要滚动的情况仍然显示滚动条，
///    显得笨拙"）：一根永远不动的轨道会让用户去找"还有没有更多"；
///    同时清单区**收缩到内容高度**，不再留一大片空白。
///
/// 两个对话框（复制、粘贴/删除）共用这一份：首版各写一遍，滚动条的阈值就漂了。
pub(crate) fn scroll_list(
    theme: &Theme,
    id: &'static str,
    lines: Vec<String>,
    handle: &ScrollHandle,
) -> AnyElement {
    let small = theme.font_size(FontRole::Small);
    let rows_n = lines.len();
    // 行高与上限都从公共算术取（`fit_height` 用的是同一份）。
    let line_h = list_line_h(theme);
    let track_h = list_cap_h(theme);
    let content_h = rows_n as f32 * line_h;
    // 是否真溢出。留 1px 余量：行高是估的，卡在边界上会时有时无地闪一根条。
    let overflows = content_h > track_h + 1.0;
    let box_h = if overflows {
        track_h
    } else {
        content_h.max(line_h)
    };

    let mut body = div()
        .id(id)
        .h_full()
        .min_w(px(0.0))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .overflow_y_scroll()
        .track_scroll(handle);
    for line in lines {
        body = body.child(
            div()
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextSecondary)))
                .child(line),
        );
    }

    if !overflows {
        // 放得下：不占轨道那 8px，也不画滑块。清单区高度跟着内容走。
        return div()
            .flex()
            .flex_row()
            .w_full()
            .h(px(box_h))
            .child(body.flex_1())
            .into_any_element();
    }

    let visible_rows = (track_h / line_h).floor().max(1.0);
    let ratio = (visible_rows / rows_n.max(1) as f32).clamp(0.06, 1.0);
    let thumb_h = (track_h * ratio).max(18.0);
    let offset_y: f32 = handle.offset().y.into();
    let max_scroll = (rows_n as f32 - visible_rows).max(0.0) * line_h;
    let t = if max_scroll > 0.0 {
        ((-offset_y) / max_scroll).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let bar = div()
        .relative()
        .w(px(8.0))  // g8-ok: 自绘滚动条轨道宽 8px
        .h_full()
        .bg(rgb(theme.color(Role::Divider)))
        .child(
            div()
                .absolute()
                .right(px(1.0))
                .top(px((track_h - thumb_h) * t))
                .w(px(6.0))  // g8-ok: 自绘滚动条滑块宽 6px
                .h(px(thumb_h))
                .rounded_sm()
                .bg(rgb(theme.color(Role::TextDisabled))),
        );

    div()
        .flex()
        .flex_row()
        .w_full()
        .h(px(box_h))
        .child(body.flex_1())
        .child(bar)
        .into_any_element()
}



/// 对话框外壳：标题行 + 内容 + 底部按钮，**三段式共用一个壳**。
///
/// 复制用它，对齐的粘贴 / 删除 / 重命名也用它——差别只有标题与内容，
/// 壳（间距、底色、边框、按钮靠右）不该各写一遍。
///
/// `title` 传空串 = **不画标题行**。提示窗就是这么用的：它的标题栏里已经写着
/// 那句话，面板里再来一个 `Heading`（24）大标题，既是重复的一句，又比主界面
/// 任何一处都大（主界面最大只到 18）——提示因此比它要提醒的表更"大声"。
pub(crate) fn dialog_panel(
    theme: &Theme,
    metrics: &Metrics,
    ui_family: &SharedString,
    title: String,
    content: AnyElement,
    buttons: Vec<AnyElement>,
    focus: Option<FocusHandle>,
) -> AnyElement {
    let gap = px(metrics.gap.value());
    let heading = theme.font_size(FontRole::Heading);
    let body = theme.font_size(FontRole::Body);
    let mut root = div()
        .size_full()
        .flex()
        .flex_col()
        .gap(gap)
        .p_4()
        .font_family(ui_family.clone())
        .text_size(px(body))
        .bg(rgb(theme.color(Role::Surface)));
    if let Some(f) = focus {
        root = root.track_focus(&f);
    }
    if !title.is_empty() {
        root = root.child(
            div()
                .pb_2()
                .text_size(px(heading))
                .text_color(rgb(theme.color(Role::TextPrimary)))
                .child(title),
        );
    }
    root.child(content)
        .child(div().flex_1())
        .child(
            div()
                .flex()
                .flex_row()
                .justify_end()
                .gap(gap)
                .children(buttons),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    // ⚠ 不写 `use super::*`：文件顶上 `use gpui::*` 已经把 gpui 的 `test` 宏带进作用域，
    // glob 再引一次会让 `#[test]` 递归展开（options_window 那边踩过同一个坑）。
    //
    // 用例里用 `/` 作分隔符：`path_line` 同时认 `\` 与 `/`（只找**第一个**分隔符），
    // 而源码里的反斜杠要转义两次才写得清，读起来反而看不出在测什么。
    use super::path_line;

    #[test]
    fn short_path_is_untouched() {
        assert_eq!(path_line("D:/a/b.zip"), "D:/a/b.zip");
    }

    #[test]
    fn long_path_keeps_drive_and_file_name() {
        // 原始抱怨：清单里只有相对路径，看不出是哪个文件。掐中间时两头都要留——
        // 盘符给"哪一侧"，文件名给"哪一个"。
        let p = "D:/下载/工具/1 系统工具/7 安全和卸载/其它清理工具/一个特别特别长的目录名字/另一个长目录/还有一层/再深一层/DoubaoIME_0.9.0.0.exe";
        let out = path_line(p);
        assert!(out.starts_with("D:/…"), "{out}");
        assert!(out.ends_with("DoubaoIME_0.9.0.0.exe"), "{out}");
        assert!(out.chars().count() <= 72, "{} 太长", out.chars().count());
        assert!(out.contains('…'));
    }

    #[test]
    fn unc_path_keeps_its_prefix() {
        // 网络路径没有盘符：前缀留到第一个分隔符，也就是 `//`（或 `\\server\`）。
        let p = "//server/share/a/b/c/d/e/f/g/h/i/j/k/l/m/n/o/p/q/r/s/t/u/v/w/extremely-long-file-name.txt";
        let out = path_line(p);
        assert!(out.starts_with("//…"), "{out}");
        assert!(out.ends_with("extremely-long-file-name.txt"), "{out}");
    }
}
