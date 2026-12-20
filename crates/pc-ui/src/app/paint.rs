//! 自绘的小几何：状态列符号、树形前导线、`±` 框、文本视图的缺失行斜纹。
//!
//! # 为什么不用字符
//!
//! 04-§9.2 明确要求这些符号**自绘为几何图形**：中文字体不保证有 `≠` `→` `±` 这些字形，
//! Linux 下还会缺字。而它们是比较表里**必读**的信息——缺字形不是"难看"，是"读不出"。
//!
//! # 为什么用 `canvas` 而不是拼 div
//!
//! 前导线要画虚线、`>` `<` 要画尖端、斜纹要画 45° 线——拼 div 只能凑出矩形，
//! 斜线得靠旋转盒子，两层缩放一放大就歪。`canvas` 直接给出画布原点，
//! 用 `PathBuilder` 画线，像素位置可算可断言。
//!
//! 所有颜色都从 `Role` 取（护栏 G-1 会拦住字面量）。

use gpui::{canvas, point, px, rgb, AnyElement, IntoElement, PathBuilder, Pixels, Styled};
use pc_core::{Relation, SideDisp, TreeShape, ViewFilter};


/// 一条线的粗细。取整像素：0.5px 的线在 100% 缩放下会被抗锯齿抹成灰。
const STROKE: f32 = 1.0;

fn stroke_path(build: impl FnOnce(&mut PathBuilder)) -> Option<gpui::Path<Pixels>> {
    let mut pb = PathBuilder::stroke(px(STROKE));
    build(&mut pb);
    pb.build().ok()
}

/// 状态列符号（04-§9.2）：`=` 相同、`≠` 差异、`→` 仅左侧、`←` 仅右侧、`><` 特别差异。
///
/// 尺寸固定 14×14：状态列宽 6%，在 1000 宽的窗口里约 60px，放得下且有留白。
pub(crate) fn status_symbol(rel: Relation, color: u32) -> AnyElement {
    canvas(
        |_b, _w, _cx| (),
        move |bounds, _, window, _cx| {
            let x = |dx: f32| bounds.origin.x + px(dx);
            let y = |dy: f32| bounds.origin.y + px(dy);
            let (cx, cy) = (7.0, 7.0);

            let path = stroke_path(|pb| match rel {
                // `=`：两横
                Relation::Same => {
                    pb.move_to(point(x(3.0), y(5.0)));
                    pb.line_to(point(x(11.0), y(5.0)));
                    pb.move_to(point(x(3.0), y(9.0)));
                    pb.line_to(point(x(11.0), y(9.0)));
                }
                // `≠`：两横 + 一斜（差异，方向由字色给，不由符号给）
                Relation::LeftNewer | Relation::RightNewer => {
                    pb.move_to(point(x(3.0), y(5.0)));
                    pb.line_to(point(x(11.0), y(5.0)));
                    pb.move_to(point(x(3.0), y(9.0)));
                    pb.line_to(point(x(11.0), y(9.0)));
                    pb.move_to(point(x(9.0), y(2.5)));
                    pb.line_to(point(x(5.0), y(11.5)));
                }
                // `→`：横线 + 箭头
                Relation::LeftOnly => {
                    pb.move_to(point(x(2.0), y(cy)));
                    pb.line_to(point(x(11.0), y(cy)));
                    pb.move_to(point(x(8.0), y(cy - 3.0)));
                    pb.line_to(point(x(11.0), y(cy)));
                    pb.line_to(point(x(8.0), y(cy + 3.0)));
                }
                // `←`
                Relation::RightOnly => {
                    pb.move_to(point(x(12.0), y(cy)));
                    pb.line_to(point(x(3.0), y(cy)));
                    pb.move_to(point(x(6.0), y(cy - 3.0)));
                    pb.line_to(point(x(3.0), y(cy)));
                    pb.line_to(point(x(6.0), y(cy + 3.0)));
                }
                // `><`：两个尖角**尖对尖**，中间留 2px 空隙。
                // 尖越过中心会交叉成一个 X —— 那是取消，不是特别差异。
                Relation::Special => {
                    pb.move_to(point(x(2.0), y(3.5)));
                    pb.line_to(point(x(cx - 1.0), y(cy)));
                    pb.line_to(point(x(2.0), y(10.5)));
                    pb.move_to(point(x(12.0), y(3.5)));
                    pb.line_to(point(x(cx + 1.0), y(cy)));
                    pb.line_to(point(x(12.0), y(10.5)));
                }
            });
            if let Some(path) = path {
                window.paint_path(path, rgb(color));
            }
        },
    )
    .w(px(14.0))  // g8-ok: 状态符号 14px：图形尺寸
    .h(px(14.0))  // g8-ok: 状态符号 14px
    .flex_none()
    .into_any_element()
}

/// 过滤器图标：「两列 × 三行」的格子（04-§6.2）。
///
/// 两列 = 左右两侧，三行 = 相同 / 较新 / 独有。点亮的格子表示
/// **这种状态在这一侧会被这个过滤器留下**；掩码来自 `ViewFilter::glyph()`——
/// 下拉 9 项与将来菜单里的 11 项共用这一份，两处各画一套必然走样。
///
/// 暗格画细边框而不是留空：整块留白会让图标看起来"缺了一块"。
pub(crate) fn filter_glyph(
    filter: ViewFilter,
    colors: [u32; 4],
    dim: u32,
    size: f32,
) -> AnyElement {
    let mask = filter.glyph();
    canvas(
        |_b, _w, _cx| (),
        move |bounds, _, window, _cx| {
            // 按 13×13 的方格设计，再按 `size` 等比缩放（与工具栏图标同一套做法）。
            let k = size / 13.0;
            let x = |dx: f32| bounds.origin.x + px(dx * k);
            let y = |dy: f32| bounds.origin.y + px(dy * k);
            let (cw, ch, gx, gy) = (5.4_f32, 3.2_f32, 1.2_f32, 1.0_f32);

            for r in 0..3usize {
                for c in 0..2usize {
                    if !mask[r][c] {
                        continue;
                    }
                    let (ax, ay) = (c as f32 * (cw + gx), r as f32 * (ch + gy));
                    let mut pb = PathBuilder::fill();
                    pb.add_polygon(
                        &[
                            point(x(ax), y(ay)),
                            point(x(ax + cw), y(ay)),
                            point(x(ax + cw), y(ay + ch)),
                            point(x(ax), y(ay + ch)),
                        ],
                        true,
                    );
                    if let Ok(path) = pb.build() {
                        let color = match (r, c) {
                            (0, _) => colors[0],
                            (1, 0) => colors[1],
                            (1, 1) => colors[2],
                            _ => colors[3],
                        };
                        window.paint_path(path, rgb(color));
                    }
                }
            }

            let mut pb = PathBuilder::stroke(px(1.0));
            for r in 0..3usize {
                for c in 0..2usize {
                    if mask[r][c] {
                        continue;
                    }
                    let (ax, ay) = (c as f32 * (cw + gx), r as f32 * (ch + gy));
                    pb.move_to(point(x(ax), y(ay)));
                    pb.line_to(point(x(ax + cw), y(ay)));
                    pb.line_to(point(x(ax + cw), y(ay + ch)));
                    pb.line_to(point(x(ax), y(ay + ch)));
                    pb.close();
                }
            }
            if let Ok(path) = pb.build() {
                window.paint_path(path, rgb(dim));
            }
        },
    )
    .w(px(size))
    .h(px(size))
    .flex_none()
    .into_any_element()
}

/// `±` 展开框：一个方框，里面画 `-`（展开着）或 `+`（折叠着）。
///
/// 只有**这一侧有项、且有子项**时才画（04-§9.2 细则 2：占位侧不画框）。
pub(crate) fn expand_box(expanded: bool, color: u32) -> AnyElement {
    canvas(
        |_b, _w, _cx| (),
        move |bounds, _, window, _cx| {
            let x = |dx: f32| bounds.origin.x + px(dx);
            let y = |dy: f32| bounds.origin.y + px(dy);
            let path = stroke_path(|pb| {
                // 方框
                pb.move_to(point(x(1.0), y(1.0)));
                pb.line_to(point(x(9.0), y(1.0)));
                pb.line_to(point(x(9.0), y(9.0)));
                pb.line_to(point(x(1.0), y(9.0)));
                pb.close();
                // 横杠
                pb.move_to(point(x(3.0), y(5.0)));
                pb.line_to(point(x(7.0), y(5.0)));
                // 折叠时再加一竖 = `+`
                if !expanded {
                    pb.move_to(point(x(5.0), y(3.0)));
                    pb.line_to(point(x(5.0), y(7.0)));
                }
            });
            if let Some(path) = path {
                window.paint_path(path, rgb(color));
            }
        },
    )
    .w(px(10.0))  // g8-ok: 树前导线端 10px
    .h(px(10.0))  // g8-ok: 树前导线端 10px
    .flex_none()
    .into_any_element()
}

/// 前导树线：祖先层的竖虚线 + 本层的连接线。
///
/// 四条定案（04-§9.2 / 03-7A）：
/// 1. **分左右各画各的** —— 传进来的 `shape` 就是某一侧的；
/// 2. **占位侧只竖直穿过** —— `shape.present == false` 时只画 `through` 里的竖线，
///    不分叉、不画横线（否则那一侧看起来像"树被截断"）；
/// 3. **形状一次长好** —— `shape` 由全量兄弟算出，不随折叠/过滤重算；
/// 4. **根层与子层同等对待** —— 第 0 层有子项照样画框，只是上面没有父节点。
pub(crate) fn guide_lines(
    shape: TreeShape,
    depth: u16,
    indent: f32,
    row_h: f32,
    color: u32,
) -> AnyElement {
    let width = indent * f32::from(depth) + indent;
    canvas(
        |_b, _w, _cx| (),
        move |bounds, _, window, _cx| {
            let x = |dx: f32| bounds.origin.x + px(dx);
            let y = |dy: f32| bounds.origin.y + px(dy);
            // 竖虚线：每层一条，本层在 indent 的中线处。
            let mut pb = PathBuilder::stroke(px(STROKE)).dash_array(&[px(2.0), px(2.0)]);
            for level in 0..depth {
                if shape.through & (1u64 << level) == 0 {
                    continue;
                }
                let cx = indent * f32::from(level) + indent / 2.0;
                pb.move_to(point(x(cx), y(0.0)));
                pb.line_to(point(x(cx), y(row_h)));
            }
            // 本层：从上一层的竖线位置连到本行的名字起点。
            if depth > 0 {
                let cx = indent * f32::from(depth - 1) + indent / 2.0;
                let mid = row_h / 2.0;
                // 从上方连下来（父节点的竖线到本行中线）
                if shape.through & (1u64 << (depth - 1)) != 0 {
                    // 已被上面的循环画过整段，不用补
                } else {
                    pb.move_to(point(x(cx), y(0.0)));
                    pb.line_to(point(x(cx), y(mid)));
                }
                // 横线：只在**这一侧有项**时画；占位侧只竖着穿过去。
                if shape.present {
                    pb.move_to(point(x(cx), y(mid)));
                    pb.line_to(point(x(indent * f32::from(depth)), y(mid)));
                    // 不是末梢 → 从拐点往下连，穿过子行
                    if !shape.last {
                        pb.move_to(point(x(cx), y(mid)));
                        pb.line_to(point(x(cx), y(row_h)));
                    }
                }
            }
            if let Ok(path) = pb.build() {
                window.paint_path(path, rgb(color));
            }
        },
    )
    .w(px(width))
    .h(px(row_h))
    .flex_none()
    .into_any_element()
}

/// 45° 斜纹：**只给文本比较视图的"没有行号侧"**用（04-§4.2）。
///
/// ⚠ 文件夹比较表格**不用**它。04-§4.1 已废弃"占位格更浅底色 + 45° 斜纹"：
/// 那张表里占位格与普通格同底色，底色与内容解耦。两者别混——
/// 文本视图缺的是**整行**（要一眼分开"空行"与"没有这一行"），
/// 文件夹表格缺的是**同一行里的一格内容**（另一侧有项），性质不同。
pub(crate) fn hatch(color: u32, left: f32) -> AnyElement {
    canvas(
        |_b, _w, _cx| (),
        move |bounds, _, window, _cx| {
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            if w <= 0.0 || h <= 0.0 {
                return;
            }
            let mut pb = PathBuilder::stroke(px(1.0));
            // 45° 斜线：从左边每隔 `step` 起一条，画到顶。
            // 12px 一档：8px 在深色下密得像一块灰布，比里面的内容还抢眼。
            let step = 12.0;
            let left = left.max(0.0).min(w);
            let mut start = -h;
            while start < w {
                // 只画 `left` 右边那一段：行号槽自己会被不透明底色盖住，
                // 这里再裁一次是为了"底板"与"裁切"两件事不互相依赖。
                let x0 = start.max(left);
                if start + h > left {
                    pb.move_to(point(bounds.origin.x + px(x0), bounds.origin.y + px(h - (x0 - start))));
                    pb.line_to(point(bounds.origin.x + px(start + h), bounds.origin.y + px(0.0)));
                }
                start += step;
            }
            if let Ok(path) = pb.build() {
                window.paint_path(path, rgb(color));
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

/// 这一侧的显示类别 → 文字色。与图标同一个取色函数（03-§8.2）。
pub(crate) fn text_role(disp: SideDisp) -> pc_core::Role {
    match disp {
        SideDisp::None => pc_core::Role::TextSecondary,
        SideDisp::Same => pc_core::Role::DiffSame,
        SideDisp::Newer => pc_core::Role::DiffNewer,
        SideDisp::Older => pc_core::Role::DiffOlder,
        SideDisp::Unique => pc_core::Role::DiffUnique,
        SideDisp::Special => pc_core::Role::DiffSpecial,
    }
}

/// 工具栏的 15 个图标（04-§6.2）。
///
/// **为什么全是几何而不是字体字形**：`⇄` `⇒` `▾` 这些符号不在 GB2312/GBK 里，
/// 中文字体不保证有，换成西文字体更会变成方框（04-§6.4 的定案）。
/// 图标走位图/自绘，于是字号、字体、DPI、语言怎么换都不掉字。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolIcon {
    Home,
    /// 全部：2×2 的四个方框。
    All,
    /// 差别：`≠`。
    Diff,
    /// 相同：`=`。
    Same,
    Cut,
    Copy,
    Paste,
    ArrowRight,
    ArrowLeft,
    Expand,
    Collapse,
    Refresh,
    Swap,
    Gear,
}

impl ToolIcon {
    /// 稳定键名。只给 `--dump-state` 用：自绘图标在外部脚本里既读不到也点不到，
    /// 判据要断言"这两颗按钮的箭头相反、且一颗在前一颗在后"，只能让程序自己报。
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::All => "all",
            Self::Diff => "diff",
            Self::Same => "same",
            Self::Cut => "cut",
            Self::Copy => "copy",
            Self::Paste => "paste",
            Self::ArrowRight => "arrow_right",
            Self::ArrowLeft => "arrow_left",
            Self::Expand => "expand",
            Self::Collapse => "collapse",
            Self::Refresh => "refresh",
            Self::Swap => "swap",
            Self::Gear => "gear",
        }
    }
}

/// 画一个工具栏图标。`size` 由调用方按字号给出（图标不能比字还小，也不能撑破行）。
pub(crate) fn tool_icon(kind: ToolIcon, color: u32, size: f32) -> AnyElement {
    canvas(
        |_b, _w, _cx| (),
        move |bounds, _, window, _cx| {
            // 全部坐标按 0..14 的方格设计，再按 `size` 等比缩放——
            // 这样一处改动（尺寸）不会让某几条线错位。
            let k = size / 14.0;
            let x = |dx: f32| bounds.origin.x + px(dx * k);
            let y = |dy: f32| bounds.origin.y + px(dy * k);
            let mut pb = PathBuilder::stroke(px(1.0));
            match kind {
                ToolIcon::Home => {
                    pb.move_to(point(x(2.0), y(7.0)));
                    pb.line_to(point(x(7.0), y(2.0)));
                    pb.line_to(point(x(12.0), y(7.0)));
                    pb.move_to(point(x(4.5), y(6.5)));
                    pb.line_to(point(x(4.5), y(12.0)));
                    pb.line_to(point(x(9.5), y(12.0)));
                    pb.line_to(point(x(9.5), y(6.5)));
                }
                ToolIcon::All => {
                    for (ax, ay) in [(2.0_f32, 2.0_f32), (8.0, 2.0), (2.0, 8.0), (8.0, 8.0)] {
                        pb.move_to(point(x(ax), y(ay)));
                        pb.line_to(point(x(ax + 4.0), y(ay)));
                        pb.line_to(point(x(ax + 4.0), y(ay + 4.0)));
                        pb.line_to(point(x(ax), y(ay + 4.0)));
                        pb.close();
                    }
                }
                ToolIcon::Diff => {
                    pb.move_to(point(x(2.0), y(4.5)));
                    pb.line_to(point(x(12.0), y(4.5)));
                    pb.move_to(point(x(2.0), y(9.5)));
                    pb.line_to(point(x(12.0), y(9.5)));
                    pb.move_to(point(x(9.5), y(2.0)));
                    pb.line_to(point(x(4.5), y(12.0)));
                }
                ToolIcon::Same => {
                    pb.move_to(point(x(2.0), y(5.0)));
                    pb.line_to(point(x(12.0), y(5.0)));
                    pb.move_to(point(x(2.0), y(9.0)));
                    pb.line_to(point(x(12.0), y(9.0)));
                }
                ToolIcon::Cut => {
                    // 剪刀：两片刀刃交叉 + 两个握环。
                    pb.move_to(point(x(4.0), y(2.0)));
                    pb.line_to(point(x(10.0), y(10.0)));
                    pb.move_to(point(x(10.0), y(2.0)));
                    pb.line_to(point(x(4.0), y(10.0)));
                    for cx in [3.2_f32, 10.8] {
                        circle_into(&mut pb, &x, &y, cx, 12.0, 1.6);
                    }
                }
                ToolIcon::Copy => {
                    pb.move_to(point(x(2.0), y(2.0)));
                    pb.line_to(point(x(8.5), y(2.0)));
                    pb.line_to(point(x(8.5), y(8.5)));
                    pb.line_to(point(x(2.0), y(8.5)));
                    pb.close();
                    pb.move_to(point(x(5.5), y(5.5)));
                    pb.line_to(point(x(12.0), y(5.5)));
                    pb.line_to(point(x(12.0), y(12.0)));
                    pb.line_to(point(x(5.5), y(12.0)));
                    pb.close();
                }
                ToolIcon::Paste => {
                    // 剪贴板：一个带夹子的方框。
                    pb.move_to(point(x(3.0), y(4.0)));
                    pb.line_to(point(x(11.0), y(4.0)));
                    pb.line_to(point(x(11.0), y(12.5)));
                    pb.line_to(point(x(3.0), y(12.5)));
                    pb.close();
                    pb.move_to(point(x(5.5), y(4.0)));
                    pb.line_to(point(x(5.5), y(2.0)));
                    pb.line_to(point(x(8.5), y(2.0)));
                    pb.line_to(point(x(8.5), y(4.0)));
                }
                ToolIcon::ArrowRight => {
                    pb.move_to(point(x(2.0), y(7.0)));
                    pb.line_to(point(x(11.5), y(7.0)));
                    pb.move_to(point(x(8.5), y(4.0)));
                    pb.line_to(point(x(11.5), y(7.0)));
                    pb.line_to(point(x(8.5), y(10.0)));
                }
                ToolIcon::ArrowLeft => {
                    pb.move_to(point(x(12.0), y(7.0)));
                    pb.line_to(point(x(2.5), y(7.0)));
                    pb.move_to(point(x(5.5), y(4.0)));
                    pb.line_to(point(x(2.5), y(7.0)));
                    pb.line_to(point(x(5.5), y(10.0)));
                }
                ToolIcon::Expand => {
                    pb.move_to(point(x(2.0), y(2.0)));
                    pb.line_to(point(x(12.0), y(2.0)));
                    pb.line_to(point(x(12.0), y(12.0)));
                    pb.line_to(point(x(2.0), y(12.0)));
                    pb.close();
                    pb.move_to(point(x(4.5), y(7.0)));
                    pb.line_to(point(x(9.5), y(7.0)));
                    pb.move_to(point(x(7.0), y(4.5)));
                    pb.line_to(point(x(7.0), y(9.5)));
                }
                ToolIcon::Collapse => {
                    pb.move_to(point(x(2.0), y(2.0)));
                    pb.line_to(point(x(12.0), y(2.0)));
                    pb.line_to(point(x(12.0), y(12.0)));
                    pb.line_to(point(x(2.0), y(12.0)));
                    pb.close();
                    pb.move_to(point(x(4.5), y(7.0)));
                    pb.line_to(point(x(9.5), y(7.0)));
                }
                ToolIcon::Refresh => {
                    // 一段开口的圆 + 一个箭头：整圈画满就成了"圆圈"，看不出是刷新。
                    arc_into(&mut pb, &x, &y, 7.0, 7.0, 4.8, 40.0, 320.0);
                    pb.move_to(point(x(9.6), y(2.6)));
                    pb.line_to(point(x(11.6), y(5.6)));
                    pb.line_to(point(x(8.2), y(5.4)));
                }
                ToolIcon::Swap => {
                    // 一上一下两个反向箭头（⇄ 的几何版）。
                    pb.move_to(point(x(2.0), y(5.0)));
                    pb.line_to(point(x(11.5), y(5.0)));
                    pb.move_to(point(x(8.5), y(2.5)));
                    pb.line_to(point(x(11.5), y(5.0)));
                    pb.line_to(point(x(8.5), y(7.5)));
                    pb.move_to(point(x(12.0), y(9.0)));
                    pb.line_to(point(x(2.5), y(9.0)));
                    pb.move_to(point(x(5.5), y(6.5)));
                    pb.line_to(point(x(2.5), y(9.0)));
                    pb.line_to(point(x(5.5), y(11.5)));
                }
                ToolIcon::Gear => {
                    circle_into(&mut pb, &x, &y, 7.0, 7.0, 3.6);
                    for (dx, dy) in [(0.0_f32, -1.0_f32), (0.0, 1.0), (-1.0, 0.0), (1.0, 0.0)] {
                        pb.move_to(point(x(7.0 + dx * 4.6), y(7.0 + dy * 4.6)));
                        pb.line_to(point(x(7.0 + dx * 6.4), y(7.0 + dy * 6.4)));
                    }
                }
            }
            if let Ok(path) = pb.build() {
                window.paint_path(path, rgb(color));
            }
        },
    )
    .w(px(size))
    .h(px(size))
    .flex_none()
    .into_any_element()
}

/// 往路径里加一个圆（8 段折线）。折线不是"偷懒"：14px 下 8 段已经看不出棱角，
/// 而真曲线要多一组控制点参数，判据反而不好写。
fn circle_into(
    pb: &mut PathBuilder,
    x: &impl Fn(f32) -> Pixels,
    y: &impl Fn(f32) -> Pixels,
    cx: f32,
    cy: f32,
    r: f32,
) {
    let steps = 8;
    for i in 0..=steps {
        let a = i as f32 / steps as f32 * std::f32::consts::TAU;
        let px_ = cx + r * a.cos();
        let py = cy + r * a.sin();
        if i == 0 {
            pb.move_to(point(x(px_), y(py)));
        } else {
            pb.line_to(point(x(px_), y(py)));
        }
    }
    pb.close();
}

/// 一段圆弧（同样是折线），用于「刷新」那个开口圆。
fn arc_into(
    pb: &mut PathBuilder,
    x: &impl Fn(f32) -> Pixels,
    y: &impl Fn(f32) -> Pixels,
    cx: f32,
    cy: f32,
    r: f32,
    from_deg: f32,
    to_deg: f32,
) {
    let steps = 14;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let deg = from_deg + (to_deg - from_deg) * t;
        let a = deg.to_radians();
        let px_ = cx + r * a.cos();
        let py = cy + r * a.sin();
        if i == 0 {
            pb.move_to(point(x(px_), y(py)));
        } else {
            pb.line_to(point(x(px_), y(py)));
        }
    }
}

/// 下拉三角（地址栏路径框、带下拉的工具栏按钮共用）。
///
/// 04-§6.4：`▾` 不许当字符用——它会把装饰串进语言资源，字号一大还扎眼。
pub(crate) fn caret_down(color: u32, size: f32) -> AnyElement {
    canvas(
        |_b, _w, _cx| (),
        move |bounds, _, window, _cx| {
            let x = |dx: f32| bounds.origin.x + px(dx);
            let y = |dy: f32| bounds.origin.y + px(dy);
            let mut pb = PathBuilder::fill();
            pb.add_polygon(
                &[
                    point(x(0.0), y(0.0)),
                    point(x(size), y(0.0)),
                    point(x(size / 2.0), y(size * 0.62)),
                ],
                true,
            );
            if let Ok(path) = pb.build() {
                window.paint_path(path, rgb(color));
            }
        },
    )
    .w(px(size))
    .h(px(size * 0.7))
    .flex_none()
    .into_any_element()
}

/// 名称列前的图标：目录一个方框、文件一个实心点。
///
/// 自绘的理由与状态符号相同：字体里有没有 `📁` 全看运气，而且 emoji 会有彩色的
/// 字体回退，在深色底上反而更扎眼。这里用 12×12 的几何，配色跟随文字色。
pub(crate) fn shape_icon(is_dir: bool, color: u32) -> AnyElement {
    canvas(
        |_b, _w, _cx| (),
        move |bounds, _, window, _cx| {
            let x = |dx: f32| bounds.origin.x + px(dx);
            let y = |dy: f32| bounds.origin.y + px(dy);
            if is_dir {
                // 文件夹：上面一条短边（凸起）+ 主体方框。
                let path = stroke_path(|pb| {
                    pb.move_to(point(x(1.0), y(4.0)));
                    pb.line_to(point(x(4.0), y(4.0)));
                    pb.line_to(point(x(5.0), y(2.5)));
                    pb.line_to(point(x(10.0), y(2.5)));
                    pb.line_to(point(x(10.0), y(9.5)));
                    pb.line_to(point(x(1.0), y(9.5)));
                    pb.close();
                });
                if let Some(path) = path {
                    window.paint_path(path, rgb(color));
                }
            } else {
                // 文件：4×4 的实心点。
                let mut pb = PathBuilder::fill();
                pb.add_polygon(
                    &[
                        point(x(4.0), y(6.0)),
                        point(x(8.0), y(6.0)),
                        point(x(8.0), y(10.0)),
                        point(x(4.0), y(10.0)),
                    ],
                    true,
                );
                if let Ok(path) = pb.build() {
                    window.paint_path(path, rgb(color));
                }
            }
        },
    )
    .w(px(12.0))  // g8-ok: ± 框 12px
    .h(px(12.0))  // g8-ok: ± 框 12px
    .flex_none()
    .into_any_element()
}

/// 关闭叉（查找条最左边那颗按钮）。
///
/// 不用 `×` / `✕` 字符：这两颗字的字形是否存在、居不居中、粗细是否一致，
/// 全看当前字体（与状态符号不用 `≠` 是同一个理由，04-§9.2）。
/// 两条对角线画出来，尺寸与位置都是我们说了算。
pub(crate) fn cross(color: u32, size: f32) -> AnyElement {
    canvas(
        |_b, _w, _cx| (),
        move |bounds, _, window, _cx| {
            let x = |dx: f32| bounds.origin.x + px(dx);
            let y = |dy: f32| bounds.origin.y + px(dy);
            let path = stroke_path(|pb| {
                pb.move_to(point(x(0.0), y(0.0)));
                pb.line_to(point(x(size), y(size)));
                pb.move_to(point(x(size), y(0.0)));
                pb.line_to(point(x(0.0), y(size)));
            });
            if let Some(path) = path {
                window.paint_path(path, rgb(color));
            }
        },
    )
    .w(px(size))
    .h(px(size))
    .flex_none()
    .into_any_element()
}
