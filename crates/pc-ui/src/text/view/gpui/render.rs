//! 渲染：一帧的 `SideInfo`、状态行、两栏正文、单行框、键盘与 `Render` 实现。

#![allow(dead_code)]

use std::cell::Cell;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use ::gpui::*;
use pc_core::lang::keys;
use pc_core::text::contract::{Kind, Span};
use pc_core::theme::Role;
use pc_core::FontRole;

use crate::view::window::row_is_minor;
use crate::view::{band_role, InlineView, StatusBar};
use crate::Theme;

use super::ime::InputElement;
use super::text::{byte_to_disp, char_bytes, display_row, fmt_bytes, mid_width, seam_glyph, shape};
use super::{BarDrag, TextCtxAct, TextView};

// ---------------------------------------------------------------- 渲染数据

#[derive(Debug, Clone)]
pub(super) struct CachedFold {
    pub(super) w: f32,
    pub(super) text: String,
    pub(super) tab: usize,
    pub(super) segs: Vec<(usize, usize)>,
}

#[derive(Default)]
pub(super) struct FoldCache {
    pub(super) map: HashMap<(usize, usize), CachedFold>,
}

/// 一侧一格在**这一帧**的显示信息（临时构造，不落表）。
struct SideInfo {
    present: bool,
    no: Option<u32>,
    text: String,
    spans: Vec<Span>,
    minor: bool,
    disp: Vec<char>,
    src_of: Vec<usize>,
    segs: Vec<(usize, usize)>,
    /// 光标字节列（正在行内编辑 → 缓冲光标；否则焦点列）。
    caret: Option<usize>,
    /// 行内差异显示位区间（已换算到显示坐标）。
    spans_disp: Vec<(usize, usize)>,
    /// 选区显示位区间。
    sel_disp: Option<(usize, usize)>,
    /// 查找命中显示位区间 + 是否当前命中。
    hits_disp: Vec<(usize, usize, bool)>,
    /// 输入法组字区显示位区间（组字中画下划线；不在组字 `None`）。
    marked_disp: Option<(usize, usize)>,
}

/// 点哪落哪的几何：每个视觉段的文本起点 `(x, y)`（窗口坐标）。
pub(super) type SegX = Rc<RefCell<HashMap<(usize, usize, usize), (f32, f32)>>>;

// ---------------------------------------------------------------- 渲染

impl TextView {
    fn build_side_info(
        &self,
        vm: &crate::view::ViewManager,
        row: usize,
        side: usize,
        kind: Kind,
        window: &Window,
        text_w: f32,
    ) -> Rc<SideInfo> {
        let cell = vm.cell(row, side);
        let inline: Option<InlineView> = vm
            .inline_view()
            .filter(|b| b.row == row && b.side == side);
        let focus = vm.focus();
        let caret_focus = focus
            .filter(|f| f.row == row && f.side == side)
            .map(|f| f.col);

        let present = cell.is_some() || inline.is_some();
        let no = cell.and_then(|c| c.no);
        let minor = cell.map(|c| c.minor).unwrap_or(false);
        let text = match &inline {
            Some(b) => b.text.clone(),
            None => cell.map(|c| c.text.clone()).unwrap_or_default(),
        };
        let spans = if inline.is_some() {
            Vec::new()
        } else {
            cell.map(|c| c.spans.clone()).unwrap_or_default()
        };
        let caret = match &inline {
            Some(b) => Some(b.col),
            None => caret_focus,
        };
        let (disp, src_of) = display_row(&text, vm.tab_width());
        let segs = if present {
            self.segs_for(row, side, &text, text_w, window)
        } else {
            vec![(0, 0)]
        };
        let spans_disp: Vec<(usize, usize)> = spans
            .iter()
            .map(|sp| {
                (
                    byte_to_disp(&text, &src_of, sp.start),
                    byte_to_disp(&text, &src_of, sp.end),
                )
            })
            .filter(|(a, b)| b > a)
            .collect();
        // 选区（只算本栏）
        let sel_disp = vm.selection().and_then(|sel| {
            if sel.side != side {
                return None;
            }
            let ((r0, c0), (r1, c1)) = if sel.anchor <= sel.head {
                (sel.anchor, sel.head)
            } else {
                (sel.head, sel.anchor)
            };
            if row < r0 || row > r1 {
                return None;
            }
            let s = if row == r0 { c0 } else { 0 }.min(text.len());
            let e = if row == r1 { c1 } else { text.len() }.min(text.len());
            if e <= s {
                return None;
            }
            Some((
                byte_to_disp(&text, &src_of, s),
                byte_to_disp(&text, &src_of, e),
            ))
        });
        // 输入法组字区（行内缓冲上的字节区间 → 显示位）
        let marked_disp = inline
            .as_ref()
            .and_then(|b| b.marked)
            .map(|(s, e)| {
                (
                    byte_to_disp(&text, &src_of, s),
                    byte_to_disp(&text, &src_of, e),
                )
            })
            .filter(|(a, b)| b > a);
        // 查找命中（字节区间 → 显示位）
        let mut hits_disp: Vec<(usize, usize, bool)> = Vec::new();
        for (s, e, is_cur) in vm.hit_marks(side, row) {
            let a = byte_to_disp(&text, &src_of, s);
            let b = byte_to_disp(&text, &src_of, e);
            if b > a {
                hits_disp.push((a, b, is_cur));
            }
        }
        let _ = kind;
        Rc::new(SideInfo {
            present,
            no,
            text,
            spans,
            minor,
            disp,
            src_of,
            segs,
            caret,
            spans_disp,
            sel_disp,
            hits_disp,
            marked_disp,
        })
    }
}

impl TextView {
    /// 行号槽宽度：在度量下限之上，按**两侧最长行号的位数**实测字形宽并留出右内边距。
    ///
    /// 为什么不能只靠 `metrics.gutter_width`：它是按 5 位数估的固定值；
    /// 行数到 10 万以上（6 位）时行号会溢出槽宽、贴到正文上或被裁掉。
    /// 这里每次渲染按当前内容字号实测 `"000…"`（与槽内同一字体、同倍率），
    /// 字号变了、文件换成长文件了都立刻跟上；渲染与输入法候选窗几何共用这一处。
    pub(super) fn gutter_width(&self, window: &Window) -> f32 {
        let max_lines = [0usize, 1]
            .into_iter()
            .filter_map(|s| self.page.file_facts(s))
            .map(|f| u64::from(f.lines))
            .max()
            .unwrap_or(0);
        let digits = max_lines.max(1).to_string().len();
        let sample = "0".repeat(digits);
        let no_w = f32::from(shape(&sample, self.size * 0.82, &self.family, window).width);
        self.metrics
            .gutter_width
            .value()
            .max(self.size * 2.0)
            .max(no_w + self.size * 0.5)
    }
}

impl Render for TextView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t_render = crate::trace::on().then(std::time::Instant::now);
        let theme = self.theme;
        let size = self.size;
        let line_h = self.line_h;
        let family = self.family.clone();
        let gutter_w = self.gutter_width(window);
        let pad_w = size * 0.4;
        let vp = self.viewport.get();
        let vp_w = if vp.0 > 0.0 { vp.0 } else { 900.0 };
        let vp_h = if vp.1 > 0.0 { vp.1 } else { line_h * 40.0 };
        let mw = mid_width(size);
        let pane_w = ((vp_w - mw) / 2.0).max(120.0);
        let text_w = (pane_w - gutter_w - pad_w).max(size * 4.0);

        // 告诉视图「镜头一次能显示多少行」：查找/光标定位据此决定是滚镜头还是换窗。
        let visible_rows = ((vp_h / line_h.max(1.0)).floor() as usize).max(1);
        let _ = self.page.interact(|vm, _a| vm.set_viewport_rows(visible_rows));

        let inspect = self.page.view_with(|vm, a| vm.inspect(a)).flatten();
        let status: Option<StatusBar> = self.page.view().status().cloned();
        let shown = self.page.view().shown();
        let tab_width = self.page.view().tab_width();
        let diff_gap = self.page.view().diff_gap();
        let hover = self.hover_row.get();
        // 导航条：差异段按**对齐表行下标**（0..total）定位，不按文件 x% / 块号。
        let nav_roles = self.page.view().nav_roles();
        let view_top = self.page.view().view_top();
        let vp_rows = self.page.view().viewport_rows();
        // 滚动条按**显示行**（过滤器生效后的可见行数）算比例，不是对齐表总行数。
        let total_rows = self.page.view().display_total();

        // ---- 状态行（两侧文件事实，按 shown 排屏幕左右）----
        let file_caption = |slot: usize| -> String {
            let Some(st) = &status else {
                return String::new();
            };
            let f = &st.files[slot];
            if !f.present {
                return String::new();
            }
            let eol = if f.mixed_eol {
                "mixed"
            } else {
                f.dominant_eol.key()
            };
            let mut s = format!(
                "{} · {} · {} · {}",
                f.encoding.key(),
                eol,
                f.lines,
                fmt_bytes(f.bytes)
            );
            if f.readonly {
                s.push_str(" · RO");
            }
            s
        };
        // 编码行（每侧表头）：保存冻结的一侧居中显示「仅浏览」+ 进度条（条过之处文字反色），
        // 其余照常显示 编码 · 行尾 · 行数 · 字节。
        let view_only = self.lang.t(pc_core::lang::keys::TXT_VIEW_ONLY).to_string();
        let header_font = size * 0.85;
        let cell_w = ((vp_w - 2.0 * pad_w - mw) / 2.0).max(1.0);
        let header_cell = |slot: usize| -> AnyElement {
            let side = shown[slot];
            if let Some(frac) = self.page.freeze_fraction(side) {
                return frozen_header_cell(theme, cell_w, frac, &view_only);
            }
            div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .child(file_caption(slot))
                .into_any_element()
        };
        let header = div()
            .flex_none()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .border_b_1()
            .border_color(rgb(theme.color(Role::Divider)))
            .bg(rgb(theme.color(Role::SurfaceRaised)))
            .px(px(pad_w))
            .py(px(size * 0.2))
            .text_size(px(header_font))
            .text_color(rgb(theme.color(Role::TextSecondary)))
            .child(header_cell(0))
            .child(div().flex_none().w(px(mw)).h_full())
            .child(header_cell(1));

        // ---- 两栏正文：从镜头首行起只画视口装得下的几行 ----
        let mut row_els: Vec<AnyElement> = Vec::new();
        let mut used_h = 0.0f32;
        {
            let vm = self.page.view();
            let al = self.page.aligner();
            let base = vm.base();
            let nrows = vm.rows().len();
            let start_i = vm.view_top().saturating_sub(base).min(nrows);
            // 过滤（差异/相同/上下文）下显示行在对齐表里是跳着的：相邻两段之间画一条
            // 反色分隔线（`全部` 过滤下相邻对齐行号连续，不会出现）。
            let mut prev_row: Option<usize> = None;
            for i in start_i..nrows {
                if used_h >= vp_h + line_h {
                    break;
                }
                // 过滤后窗口里的行不再是「base + i」连续下标：每行按自己的对齐行身份认。
                let Some(row) = vm.row_id_at(i) else {
                    continue;
                };
                if let Some(p) = prev_row {
                    if row != p + 1 {
                        used_h += 1.0;
                        row_els.push(
                            div()
                                .flex_none()
                                .w_full()
                                .h(px(1.0)) // g8-ok: 跳行分隔线 1px
                                .bg(rgb(theme.color(Role::TextSecondary)))
                                .into_any_element(),
                        );
                    }
                }
                prev_row = Some(row);
                let pair = &vm.rows()[i];
                let kind = pair.kind;
                // 差异段之间的间距（`text.diff_gap`，只管显示）：
                // 连续非 `Same` 行算一个差异段；某差异行的**上一对齐行是 Same** →
                // 它是新段的首行，在它上方留 `diff_gap` 行高的空白（整行宽的空白块，
                // 不占行号、不进对齐表、不参与点击命中）。显示行的第 0 行前不留白。
                let is_display_first = base == 0 && i == 0;
                let prev_kind = if row > 0 {
                    al.and_then(|a| a.row_meta(row - 1)).map(|(k, _)| k)
                } else {
                    None
                };
                let seg_lead =
                    diff_gap > 0 && crate::view::gap_before_row(kind, prev_kind, is_display_first);
                if seg_lead {
                    let gap_h = diff_gap as f32 * line_h;
                    used_h += gap_h;
                    row_els.push(
                        div()
                            .flex_none()
                            .w_full()
                            .h(px(gap_h))
                            .into_any_element(),
                    );
                }
                let minor_row = row_is_minor(pair);
                let focus_row = vm.focus().map(|f| f.row) == Some(row);
                let active = focus_row || hover == Some(row);

                // 屏幕左/右两半各一份 SideInfo（按栏名取格）
                let left_side = shown[0];
                let right_side = shown[1];
                let l = self.build_side_info(vm, row, left_side, kind, window, text_w);
                let r = self.build_side_info(vm, row, right_side, kind, window, text_w);
                let lines = l.segs.len().max(r.segs.len()).max(1);
                let row_h = lines as f32 * line_h;
                used_h += row_h;

                let row_bg = if active {
                    theme.color(Role::RowCursor)
                } else if row % 2 == 1 {
                    theme.color(Role::SurfaceAlt)
                } else {
                    theme.color(Role::Surface)
                };

                let seg_x_l = self.seg_x.clone();
                let seg_x_r = self.seg_x.clone();
                let hover_cell = self.hover_row.clone();
                let hover_side_l = self.hover_side.clone();
                let pane_l = self.pane_el(
                    row, left_side, &l, kind, theme, size, line_h, gutter_w, pad_w, row_bg, row_h,
                    seg_x_l, &hover_cell, &hover_side_l, cx,
                );
                let hover_side_r = self.hover_side.clone();
                let pane_r = self.pane_el(
                    row, right_side, &r, kind, theme, size, line_h, gutter_w, pad_w, row_bg, row_h,
                    seg_x_r, &hover_cell, &hover_side_r, cx,
                );

                // 中间状态列：**背景**按差异类型着色（与导航条同一套角色），
                // 符号本身不再按类型着色——有色背景上统一用反白字保证对比度。
                let mid_bg = match kind {
                    Kind::Changed => theme.color(band_role(0, &nav_roles)),
                    Kind::Only0 => theme.color(band_role(1, &nav_roles)),
                    Kind::Only1 => theme.color(band_role(2, &nav_roles)),
                    _ => row_bg,
                };
                let mid_fg = if kind.is_diff() {
                    theme.color(Role::TextOnAccent)
                } else {
                    theme.color(Role::TextSecondary)
                };
                let mid = div()
                    .flex_none()
                    .w(px(mw))
                    .h(px(row_h))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(mid_bg))
                    .border_l_1()
                    .border_r_1()
                    .border_color(rgb(theme.color(Role::Divider)))
                    .text_size(px(size * 0.9))
                    .text_color(rgb(mid_fg))
                    .child(seam_glyph(kind, minor_row));

                let row_el = div()
                    .flex_none()
                    .w_full()
                    .h(px(row_h))
                    .flex()
                    .flex_row()
                    .bg(rgb(row_bg))
                    .child(pane_l)
                    .child(mid)
                    .child(pane_r)
                    .into_any_element();
                row_els.push(row_el);
            }
        }

        // ---- 视口尺寸测量 + 滚轮 ----
        let vp_cell = self.viewport.clone();
        let probe = canvas(
            |_b, _w, _cx| (),
            move |bounds, _state, window, _cx| {
                let now = (
                    f32::from(bounds.size.width),
                    f32::from(bounds.size.height),
                );
                if (now.0 - vp_cell.get().0).abs() > 0.01
                    || (now.1 - vp_cell.get().1).abs() > 0.01
                {
                    vp_cell.set(now);
                    window.request_animation_frame();
                }
            },
        )
        .absolute()
        .inset_0();

        let wheel = cx.listener(move |this: &mut Self, ev: &ScrollWheelEvent, _w, cx| {
            let dy = f32::from(ev.delta.pixel_delta(px(1.0)).y);
            if dy == 0.0 {
                return;
            }
            let rows = (dy / this.line_h.max(1.0)).round() as isize;
            let delta = if rows == 0 {
                if dy > 0.0 { -1 } else { 1 }
            } else {
                -rows
            };
            this.scroll_rows(delta);
            cx.notify();
        });

        // ---- 主窗口右侧竖滚条：只走 ViewManager 的滚动口 ----
        let max_top = total_rows.saturating_sub(vp_rows.max(1));
        let v_at = if max_top > 0 {
            (view_top as f32 / max_top as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let v_len = if total_rows > 0 {
            (vp_rows.max(1) as f32 / total_rows as f32).clamp(0.06, 1.0)
        } else {
            1.0
        };
        let vbar = scroll_bar_el(
            true,
            (v_at, v_len),
            theme,
            cx.entity().downgrade(),
            self.bar_drag.clone(),
        );
        let body = div()
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .flex()
            .flex_row()
            .overflow_hidden()
            .bg(rgb(theme.color(Role::Surface)))
            .on_scroll_wheel(wheel)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .relative()
                    .overflow_hidden()
                    .child(probe)
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .w_full()
                            .flex()
                            .flex_col()
                            .children(row_els),
                    ),
            )
            .child(vbar);

        // ---- 底部单行框：上下两行（先左后右）+ 横向滚动条（可点击定光标、可拖选、可编辑） ----
        let weak = cx.entity().downgrade();
        let inspect_row = {
            let left = inspect.as_ref().and_then(|r| r.left.clone());
            let right = inspect.as_ref().and_then(|r| r.right.clone());
            let cur_row = inspect.as_ref().map(|r| r.row).unwrap_or(0);
            let font = size * 0.95;
            let label_w = font * 4.2;
            let avail = (vp_w - pad_w * 2.0 - label_w - font * 0.5).max(1.0);
            let text_w = |side: &Option<crate::view::InspectSide>| -> f32 {
                let Some(s) = side else { return 0.0 };
                let (disp, _) = display_row(&s.text, tab_width);
                let text: String = disp.iter().collect();
                if text.is_empty() {
                    0.0
                } else {
                    f32::from(shape(&text, size, &self.family, window).width)
                }
            };
            let max_w = text_w(&left).max(text_w(&right));
            let max_h = (max_w - avail).max(0.0);
            let h_frac = self.inspect_h.get().clamp(0.0, 1.0);
            let h_off = h_frac * max_h;
            let mut row_for = |label: &'static str, side: Option<crate::view::InspectSide>| -> AnyElement {
                let (cap, body): (String, AnyElement) = match side {
                    Some(s) => {
                        let (disp, src_of) = display_row(&s.text, tab_width);
                        let disp_text: String = disp.iter().collect();
                        let cap = format!(
                            "{} {}{}",
                            label,
                            s.no
                                .map(|n| n.to_string())
                                .unwrap_or_else(|| "·".to_string()),
                            if s.minor { " ≈" } else { "" }
                        );
                        let spans: Vec<(usize, usize)> = s
                            .spans
                            .iter()
                            .map(|sp| {
                                (
                                    byte_to_disp(&s.text, &src_of, sp.start),
                                    byte_to_disp(&s.text, &src_of, sp.end),
                                )
                            })
                            .filter(|(a, b)| b > a)
                            .collect();
                        let sel_disp = s.sel.map(|(x, y)| {
                            (
                                byte_to_disp(&s.text, &src_of, x),
                                byte_to_disp(&s.text, &src_of, y),
                            )
                        });
                        let marked_disp = s.marked.map(|(x, y)| {
                            (
                                byte_to_disp(&s.text, &src_of, x),
                                byte_to_disp(&s.text, &src_of, y),
                            )
                        });
                        let caret_disp = s
                            .caret
                            .map(|c| byte_to_disp(&s.text, &src_of, c));
                        let mut cuts = vec![0usize, disp.len()];
                        for (a, b) in &spans {
                            cuts.push(*a);
                            cuts.push(*b);
                        }
                        if let Some((a, b)) = sel_disp {
                            cuts.push(a);
                            cuts.push(b);
                        }
                        if let Some((a, b)) = marked_disp {
                            cuts.push(a);
                            cuts.push(b);
                        }
                        if let Some(c) = caret_disp {
                            cuts.push(c);
                        }
                        cuts.sort_unstable();
                        cuts.dedup();
                        cuts.retain(|c| *c <= disp.len());
                        let mut pieces: Vec<AnyElement> = Vec::new();
                        // 0 宽占位：量文字起点 x（点击落列要用）。
                        pieces.push(
                            div()
                                .flex_none()
                                .w(px(0.0))
                                .h(px(1.0))
                                .into_any_element(),
                        );
                        for w in cuts.windows(2) {
                            let (a, b) = (w[0], w[1]);
                            if e_is_empty(a, b, disp.len()) {
                                continue;
                            }
                            if caret_disp == Some(a) && a < disp.len() {
                                pieces.push(inspect_caret_bar(
                                    line_h,
                                    theme.color(Role::TextPrimary),
                                ));
                            }
                            let piece: String = disp[a..b].iter().collect();
                            let selected = sel_disp
                                .map(|(ss, se)| a >= ss && b <= se)
                                .unwrap_or(false);
                            let hot = spans.iter().any(|(s0, e0)| a >= *s0 && b <= *e0);
                            let composing = marked_disp
                                .map(|(ms, me)| a >= ms && b <= me)
                                .unwrap_or(false);
                            let mut d = div()
                                .flex_none()
                                .whitespace_nowrap()
                                .text_size(px(size))
                                .font_family(self.family.clone())
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(piece);
                            if selected {
                                d = d.bg(rgb(theme.color(Role::Selection)));
                            } else if hot {
                                d = d.bg(rgb(theme.color(Role::InlineHit)));
                            }
                            if composing {
                                d = d.border_b_1().border_color(rgb(theme.color(Role::Accent)));
                            }
                            pieces.push(d.into_any_element());
                        }
                        if caret_disp == Some(disp.len()) {
                            pieces.push(inspect_caret_bar(
                                line_h,
                                theme.color(Role::TextPrimary),
                            ));
                        }

                        let text_x = Rc::new(Cell::new(0.0f32));
                        let tx_paint = text_x.clone();
                        let inner = div()
                            .flex_none()
                            .flex()
                            .flex_row()
                            // 光标铺满整行高；文字保持自然高度、与光标垂直居中对齐
                            // （不加 items_center 的话文字会被拉高、基线偏上）。
                            .items_center()
                            .whitespace_nowrap()
                            .ml(px(-h_off))
                            .children(pieces)
                            .on_children_prepainted(
                                move |b: Vec<Bounds<Pixels>>, _w, _cx: &mut App| {
                                    if let Some(first) = b.first() {
                                        tx_paint.set(f32::from(first.origin.x));
                                    }
                                },
                            );

                        // 点哪落哪：单行框里点击/拖动 → 换算字节列 → 走门面 set_caret_at。
                        let click_text = s.text.clone();
                        let click_disp = disp_text.clone();
                        let click_src = src_of.clone();
                        let click_side = s.side;
                        let click_row = cur_row;
                        let x_down = text_x.clone();
                        let on_down = cx.listener(
                            move |this: &mut Self,
                                ev: &MouseDownEvent,
                                window: &mut Window,
                                cx: &mut Context<Self>| {
                                window.focus(&this.focus);
                                let rel = (f32::from(ev.position.x) - x_down.get()).max(0.0);
                                let shaped = shape(&click_disp, this.size, &this.family, window);
                                let mut byte = shaped.closest_index_for_x(px(rel));
                                byte = byte.min(click_disp.len());
                                while byte > 0 && !click_disp.is_char_boundary(byte) {
                                    byte -= 1;
                                }
                                let disp_col = click_disp[..byte].chars().count();
                                let src_char = click_src
                                    .get(disp_col)
                                    .copied()
                                    .unwrap_or_else(|| click_text.chars().count());
                                let cb = char_bytes(&click_text);
                                let col = cb.get(src_char).copied().unwrap_or(click_text.len());
                                this.page.interact(|vm, a| {
                                    vm.set_caret_at(
                                        a,
                                        click_row,
                                        click_side,
                                        col,
                                        ev.modifiers.shift,
                                    );
                                });
                                this.note_addr_side(click_side);
                                this.dragging.set(true);
                                cx.notify();
                            },
                        );
                        let drag_text = s.text.clone();
                        let drag_disp = disp_text.clone();
                        let drag_src = src_of.clone();
                        let drag_side = s.side;
                        let drag_row = cur_row;
                        let x_move = text_x.clone();
                        let on_move = cx.listener(
                            move |this: &mut Self,
                                ev: &MouseMoveEvent,
                                window: &mut Window,
                                cx: &mut Context<Self>| {
                                if !this.dragging.get()
                                    || ev.pressed_button != Some(MouseButton::Left)
                                {
                                    return;
                                }
                                let rel = (f32::from(ev.position.x) - x_move.get()).max(0.0);
                                let shaped = shape(&drag_disp, this.size, &this.family, window);
                                let mut byte = shaped.closest_index_for_x(px(rel));
                                byte = byte.min(drag_disp.len());
                                while byte > 0 && !drag_disp.is_char_boundary(byte) {
                                    byte -= 1;
                                }
                                let disp_col = drag_disp[..byte].chars().count();
                                let src_char = drag_src
                                    .get(disp_col)
                                    .copied()
                                    .unwrap_or_else(|| drag_text.chars().count());
                                let cb = char_bytes(&drag_text);
                                let col = cb.get(src_char).copied().unwrap_or(drag_text.len());
                                this.page.interact(|vm, a| {
                                    vm.set_caret_at(a, drag_row, drag_side, col, true);
                                });
                                this.note_addr_side(drag_side);
                                cx.notify();
                            },
                        );
                        let mut body_wrap = div()
                            .flex_1()
                            .min_w(px(0.0))
                            .h_full()
                            .relative()
                            .overflow_hidden();
                        if !s.present {
                            // 缺行：与主窗口缺行侧同一套 45° 斜纹；透明底上仍可点、可落光标、可输入转正。
                            body_wrap = body_wrap
                                .child(crate::paint::hatch(theme.color(Role::GridLine), 0.0));
                        }
                        (
                            cap,
                            body_wrap
                                .child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .flex()
                                        .items_center()
                                        .child(inner),
                                )
                                .on_mouse_down(MouseButton::Left, on_down)
                                .on_mouse_move(on_move)
                                .on_mouse_up(
                                    MouseButton::Left,
                                    cx.listener(|this: &mut Self, _ev, _w, _cx| {
                                        this.dragging.set(false);
                                    }),
                                )
                                .into_any_element(),
                        )
                    }
                    None => (
                        format!("{} ·", label),
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .h_full()
                            .flex()
                            .items_center()
                            .text_size(px(font))
                            .text_color(rgb(theme.color(Role::TextDisabled)))
                            .child("·")
                            .into_any_element(),
                    ),
                };
                div()
                    .flex_none()
                    .w_full()
                    .h(px(line_h))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(font * 0.5))
                    .child(
                        div()
                            .flex_none()
                            .w(px(label_w))
                            .text_size(px(font * 0.85))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(cap),
                    )
                    .child(body)
                    .into_any_element()
            };
            let h_len = if max_w > 0.0 {
                (avail / max_w).clamp(0.06, 1.0)
            } else {
                1.0
            };
            let hbar = scroll_bar_el(
                false,
                (h_frac, h_len),
                theme,
                weak.clone(),
                self.bar_drag.clone(),
            );
            div()
                .flex_none()
                .w_full()
                .flex()
                .flex_col()
                .mt(px(4.0))
                .border_t_1()
                .border_color(rgb(theme.color(Role::Divider)))
                .bg(rgb(theme.color(Role::SurfaceAlt)))
                .px(px(pad_w))
                .pt(px(size * 0.15))
                .pb(px(size * 0.1))
                .child(row_for("L", left))
                .child(row_for("R", right))
                .child(hbar)
                .into_any_element()
        };

        // ---- 键盘 ----
        let on_key = cx.listener(
            move |this: &mut Self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>| {
                let k = ev.keystroke.key.as_str();
                let m = ev.keystroke.modifiers;
                let (shift, ctrl) = (m.shift, m.control);
                let mut handled = true;
                match k {
                    // 方向/首尾：Ctrl 时按词跳（旧编辑器 `move_h(by_word)`）、
                    // Home/End 到文档首尾（旧 `home(ctrl)/end(ctrl)`）。
                    "left" => this.move_h(-1, ctrl, shift),
                    "right" => this.move_h(1, ctrl, shift),
                    "up" => this.move_v(-1, shift),
                    "down" => this.move_v(1, shift),
                    "home" => this.move_line_edge(false, ctrl, shift),
                    "end" => this.move_line_edge(true, ctrl, shift),
                    "pageup" => this.move_page(-1, shift, window),
                    "pagedown" => this.move_page(1, shift, window),
                    "backspace" => this.backspace(),
                    "delete" | "del" => this.delete_forward(),
                    // Ctrl+Enter：当前行下方插一空占位行（两栏缺行、画斜纹），整行不让位。
                    "enter" if ctrl => this.insert_line_below(),
                    "enter" => this.type_text("\n"),
                    // Tab 是缩进字符；Shift+Tab 是逆操作（反缩进一档）。
                    "tab" if !ctrl && !shift => this.type_text("\t"),
                    "tab" if !ctrl && shift => this.outdent(),
                    // Esc 一层一层退（旧编辑器口径）：先收右键菜单，再清选区；
                    // 都没有就不吃、继续往上传（交给页面/壳层收浮层），不是全吞掉。
                    "escape" => {
                        if this.ctx_menu.is_some() {
                            this.ctx_menu = None;
                        } else if this.page.view().selection().is_some() {
                            this.page.interact(|vm, _a| {
                                vm.set_selection(None);
                            });
                        } else {
                            handled = false;
                        }
                    }
                    "a" if ctrl => {
                        this.page.interact(|vm, a| {
                            vm.select_all(a);
                        });
                    }
                    "c" if ctrl => this.key_copy(),
                    "x" if ctrl => this.key_cut(),
                    "v" if ctrl => this.key_paste(),
                    // Ctrl+Z / Ctrl+Y **故意不接**（与旧编辑器同一条）：撤销栈是会话级的，
                    // 命令表在二站绑了 `text_undo`/`text_redo` → `Shell::text_history`；
                    // 这里再吃一遍会绕过二站反馈，且可能重复撤销。
                    _ => handled = false,
                }
                if handled {
                    // 自己处理的键掐断冒泡，别让页面再当"页面键"处理一遍。
                    cx.stop_propagation();
                    cx.notify();
                }
            },
        );

        // ---- 文本页右键菜单浮层（视图层；旧 EditDemo 的正文/行号槽两张表）----
        let ctx_overlay = self.ctx_menu.map(|m| {
            let small = theme.font_size(FontRole::Small);
            let row_h = small * 1.6;
            let (ox, oy) = self.ctx_origin.get();
            let mut x = m.x - ox;
            let mut y = m.y - oy;
            // 条目带上对应命令的快捷键（与主菜单编辑同一份键位：右键菜单加提示）。
            let items: Vec<(TextCtxAct, &'static str, String)> = if m.gutter {
                vec![(
                    TextCtxAct::DeleteMissing,
                    keys::CMD_TEXT_DELETE_MISSING,
                    String::new(),
                )]
            } else {
                use pc_core::command::CommandId;
                [
                    (TextCtxAct::Cut, keys::CMD_TEXT_CUT, Some(CommandId::TextCut)),
                    (TextCtxAct::Copy, keys::CMD_TEXT_COPY, Some(CommandId::TextCopy)),
                    (TextCtxAct::Paste, keys::CMD_TEXT_PASTE, Some(CommandId::TextPaste)),
                    (TextCtxAct::Delete, keys::CMD_TEXT_DELETE, Some(CommandId::TextDelete)),
                    (TextCtxAct::ClearRows, keys::CMD_TEXT_CLEAR_ROWS, None),
                ]
                .into_iter()
                .map(|(act, key, cmd)| {
                    let hint = cmd.map(|c| self.key_hint(c)).unwrap_or_default();
                    (act, key, hint)
                })
                .collect()
            };
            let widest = items
                .iter()
                .map(|(_, k, hint)| {
                    let lw = self.lang.t(k).chars().count() as f32 * small;
                    let hw = if hint.is_empty() {
                        0.0
                    } else {
                        hint.chars().count() as f32 * small * 0.62 + small
                    };
                    lw + hw
                })
                .fold(0.0f32, f32::max);
            let card_w = (widest + small * 2.0).max(small * 8.0);
            let card_h = row_h * items.len() as f32 + 10.0;
            let win = window.viewport_size();
            let max_x = (f32::from(win.width) - ox - card_w - 6.0).max(0.0);
            let max_y = (f32::from(win.height) - oy - card_h - 6.0).max(0.0);
            x = x.clamp(0.0, max_x);
            y = y.clamp(0.0, max_y);
            let mut card = div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .p_1()
                .w(px(card_w))
                .bg(rgb(theme.color(Role::SurfaceRaised)))
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .rounded_md()
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextPrimary)));
            for (act, key, hint) in items {
                let label = self.lang.t(key).to_string();
                let mut row_el = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(small * 2.0))
                    .px_2()
                    .h(px(row_h))
                    .rounded(px(3.0))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(theme.color(Role::Hover))))
                    .child(label);
                if !hint.is_empty() {
                    row_el = row_el.child(
                        div()
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(hint),
                    );
                }
                card = card.child(row_el.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(
                        move |this: &mut Self,
                              _ev: &MouseDownEvent,
                              _w: &mut Window,
                              cx: &mut Context<Self>| {
                            this.run_text_ctx(act, cx);
                            cx.stop_propagation();
                        },
                    ),
                ));
            }
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(
                        |this: &mut Self,
                         _ev: &MouseDownEvent,
                         _w: &mut Window,
                         cx: &mut Context<Self>| {
                            this.ctx_menu = None;
                            cx.stop_propagation();
                            cx.notify();
                        },
                    ),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(
                        |this: &mut Self,
                         _ev: &MouseDownEvent,
                         _w: &mut Window,
                         cx: &mut Context<Self>| {
                            this.ctx_menu = None;
                            cx.stop_propagation();
                            cx.notify();
                        },
                    ),
                )
                .child(card)
                .into_any_element()
        });

        let content_col = div()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .child(inspect_row);
        let origin_cell = self.ctx_origin.clone();
        let root = div()
            .relative()
            .flex_1()
            .w_full()
            .h_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .flex()
            .flex_row()
            .bg(rgb(theme.color(Role::Surface)))
            .font_family(family)
            .text_color(rgb(theme.color(Role::TextPrimary)))
            .track_focus(&self.focus)
            .on_key_down(on_key)
            .on_children_prepainted(move |b: Vec<Bounds<Pixels>>, _w, _cx: &mut App| {
                if let Some(first) = b.first() {
                    origin_cell.set((
                        f32::from(first.origin.x),
                        f32::from(first.origin.y),
                    ));
                }
            })
            .child(content_col)
            .children(ctx_overlay);

        let el = InputElement {
            view: cx.entity(),
            inner: Some(root.into_any_element()),
        };
        if let Some(t) = t_render {
            crate::trace::took(format!("text.render rows={visible_rows}"), t);
        }
        el
    }
}

#[allow(clippy::too_many_arguments)]
impl TextView {
    /// 一栏的一整行（逻辑行）：可选斜纹 + 行号槽 + 各视觉段文字 + 空白补高。
    fn pane_el(
        &self,
        row: usize,
        side: usize,
        info: &Rc<SideInfo>,
        kind: Kind,
        theme: Theme,
        size: f32,
        line_h: f32,
        gutter_w: f32,
        pad: f32,
        row_bg: u32,
        row_h: f32,
        seg_x: SegX,
        hover: &Rc<Cell<Option<usize>>>,
        hover_side: &Rc<Cell<Option<usize>>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut pane = div()
            .relative()
            .flex_1()
            .min_w(px(0.0))
            .h(px(row_h))
            .flex()
            .flex_row()
            .bg(rgb(row_bg));
        if !info.present {
            // 缺行：只在这个栏的正文区铺 45° 斜纹（行号槽空着）。
            pane = pane.child(crate::paint::hatch(theme.color(Role::GridLine), gutter_w));
        }
        let no_text = if info.present {
            info.no
                .map(|n| n.to_string())
                .unwrap_or_else(|| "·".to_string())
        } else {
            String::new()
        };
        let on_right_gutter = cx.listener(
            move |this: &mut Self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>| {
                window.focus(&this.focus);
                this.open_text_ctx(
                    f32::from(ev.position.x),
                    f32::from(ev.position.y),
                    row,
                    side,
                    true,
                    cx,
                );
            },
        );
        let gutter = div()
            .flex_none()
            .w(px(gutter_w))
            .h_full()
            .pr(px(size * 0.5))
            .flex()
            .justify_end()
            .items_center()
            .bg(rgb(row_bg))
            .text_size(px(size * 0.82))
            .text_color(rgb(theme.color(Role::TextSecondary)))
            .on_mouse_down(MouseButton::Right, on_right_gutter)
            .child(no_text);

        // ---- 各视觉段 ----
        let mut lines: Vec<AnyElement> = Vec::new();
        let caret_disp = info
            .caret
            .map(|c| byte_to_disp(&info.text, &info.src_of, c));
        let base_fg = match (kind, side) {
            (Kind::Only0, 0) => theme.color(Role::TextRemoved),
            (Kind::Only1, 1) => theme.color(Role::TextAdded),
            _ => theme.color(Role::TextPrimary),
        };
        let nsegs = info.segs.len().max(1);
        for si in 0..nsegs {
            let (a, b) = info.segs.get(si).copied().unwrap_or((0, 0));
            let is_last = si + 1 == info.segs.len();
            let mut cuts = vec![a, b];
            let mut push_in = |c: usize| {
                if c > a && c < b {
                    cuts.push(c);
                }
            };
            if let Some((s, e)) = info.sel_disp {
                push_in(s);
                push_in(e);
            }
            if let Some((s, e)) = info.marked_disp {
                push_in(s);
                push_in(e);
            }
            for (s, e) in &info.spans_disp {
                push_in(*s);
                push_in(*e);
            }
            for (s, e, _) in &info.hits_disp {
                push_in(*s);
                push_in(*e);
            }
            if let Some(c) = caret_disp {
                if c >= a && c <= b {
                    cuts.push(c);
                }
            }
            cuts.sort_unstable();
            cuts.dedup();
            cuts.retain(|c| *c >= a && *c <= b);

            let mut segs_children: Vec<AnyElement> = Vec::new();
            // 0 宽占位：量"文字起点 x"（点哪落哪要减它）。
            segs_children.push(
                div()
                    .flex_none()
                    .w(px(0.0))
                    .h(px(1.0))
                    .into_any_element(),
            );
            for w in cuts.windows(2) {
                let (s, e) = (w[0], w[1]);
                if e <= s {
                    continue;
                }
                if caret_disp == Some(s) && s < b {
                    segs_children.push(main_caret_bar(size, theme.color(Role::TextPrimary)));
                }
                let piece: String = info.disp[s..e].iter().collect();
                let selected = info
                    .sel_disp
                    .map(|(ss, se)| s >= ss && e <= se)
                    .unwrap_or(false);
                let hot = info
                    .spans_disp
                    .iter()
                    .any(|(ss, se)| s >= *ss && e <= *se);
                let hit = info
                    .hits_disp
                    .iter()
                    .find(|(ss, se, _)| s >= *ss && e <= *se);
                let is_current = hit.map(|(_, _, cur)| *cur).unwrap_or(false);
                let is_hit = hit.is_some();
                let (fg, bg) = if is_current {
                    (theme.color(Role::TextOnAccent), Some(theme.color(Role::Accent)))
                } else if let Some(sel_bg) = selected.then(|| theme.color(Role::Selection)) {
                    (base_fg, Some(sel_bg))
                } else if hot {
                    (base_fg, Some(theme.color(Role::InlineHit)))
                } else if is_hit {
                    (base_fg, Some(theme.color(Role::Selection)))
                } else {
                    (base_fg, None)
                };
                let composing = info
                    .marked_disp
                    .map(|(ms, me)| s >= ms && e <= me)
                    .unwrap_or(false);
                let mut d = div()
                    .flex_none()
                    .whitespace_nowrap()
                    .text_size(px(size))
                    .font_family(self.family.clone())
                    .text_color(rgb(fg))
                    .child(piece);
                if let Some(bg) = bg {
                    d = d.bg(rgb(bg));
                }
                if composing {
                    // 组字中：画下划线（这些字还没上屏）
                    d = d.border_b_1().border_color(rgb(theme.color(Role::Accent)));
                }
                segs_children.push(d.into_any_element());
            }
            if is_last && caret_disp == Some(b) {
                segs_children.push(main_caret_bar(size, theme.color(Role::TextPrimary)));
            }

            // 点哪落哪：这一段内的点击 → 换算显示位 → 源字符列 → 字节列
            let info_click = info.clone();
            let seg_x_click = seg_x.clone();
            let seg_x_drag = seg_x.clone();
            let key = (row, side, si);
            let on_down = cx.listener(
                move |this: &mut Self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>| {
                    window.focus(&this.focus);
                    let left = seg_x_click
                        .borrow()
                        .get(&key)
                        .map(|p| p.0)
                        .unwrap_or(0.0);
                    let rel = (f32::from(ev.position.x) - left).max(0.0);
                    let seg_text: String = info_click
                        .disp
                        .get(a..b)
                        .unwrap_or(&[])
                        .iter()
                        .collect();
                    let shaped = shape(&seg_text, this.size, &this.family, window);
                    let mut byte = shaped.closest_index_for_x(px(rel));
                    byte = byte.min(seg_text.len());
                    while byte > 0 && !seg_text.is_char_boundary(byte) {
                        byte -= 1;
                    }
                    let local = seg_text[..byte].chars().count();
                    let disp_col = (a + local).min(b);
                    let src_char = info_click
                        .src_of
                        .get(disp_col)
                        .copied()
                        .unwrap_or_else(|| info_click.text.chars().count());
                    let cb = char_bytes(&info_click.text);
                    let col = cb.get(src_char).copied().unwrap_or(info_click.text.len());
                    this.page.interact(|vm, al| {
                        vm.set_caret_at(al, row, side, col, ev.modifiers.shift);
                    });
                    this.note_addr_side(side);
                    this.dragging.set(true);
                    cx.notify();
                },
            );
            let hover_cell = hover.clone();
            let hover_side_cell = hover_side.clone();
            let info_drag = info.clone();
            let on_move = cx.listener(
                move |this: &mut Self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>| {
                    let mut moved = false;
                    if hover_cell.get() != Some(row) {
                        hover_cell.set(Some(row));
                        moved = true;
                    }
                    if hover_side_cell.get() != Some(side) {
                        hover_side_cell.set(Some(side));
                        moved = true;
                    }
                    if moved {
                        cx.notify();
                    }
                    // 按住左键拖动：按 anchor 扩选（跨段/跨行时各自元素都接这条）。
                    if !this.dragging.get() || ev.pressed_button != Some(MouseButton::Left) {
                        return;
                    }
                    let left = seg_x_drag
                        .borrow()
                        .get(&key)
                        .map(|p| p.0)
                        .unwrap_or(0.0);
                    let rel = (f32::from(ev.position.x) - left).max(0.0);
                    let seg_text: String = info_drag
                        .disp
                        .get(a..b)
                        .unwrap_or(&[])
                        .iter()
                        .collect();
                    let shaped = shape(&seg_text, this.size, &this.family, window);
                    let mut byte = shaped.closest_index_for_x(px(rel));
                    byte = byte.min(seg_text.len());
                    while byte > 0 && !seg_text.is_char_boundary(byte) {
                        byte -= 1;
                    }
                    let local = seg_text[..byte].chars().count();
                    let disp_col = (a + local).min(b);
                    let src_char = info_drag
                        .src_of
                        .get(disp_col)
                        .copied()
                        .unwrap_or_else(|| info_drag.text.chars().count());
                    let cb = char_bytes(&info_drag.text);
                    let col = cb.get(src_char).copied().unwrap_or(info_drag.text.len());
                    this.page.interact(|vm, al| {
                        vm.set_caret_at(al, row, side, col, true);
                    });
                    this.note_addr_side(side);
                    cx.notify();
                },
            );
            let info_right = info.clone();
            let seg_x_right = seg_x.clone();
            let key_right = (row, side, si);
            let on_right = cx.listener(
                move |this: &mut Self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>| {
                    window.focus(&this.focus);
                    let left = seg_x_right
                        .borrow()
                        .get(&key_right)
                        .map(|p| p.0)
                        .unwrap_or(0.0);
                    let rel = (f32::from(ev.position.x) - left).max(0.0);
                    let seg_text: String = info_right
                        .disp
                        .get(a..b)
                        .unwrap_or(&[])
                        .iter()
                        .collect();
                    let shaped = shape(&seg_text, this.size, &this.family, window);
                    let mut byte = shaped.closest_index_for_x(px(rel));
                    byte = byte.min(seg_text.len());
                    while byte > 0 && !seg_text.is_char_boundary(byte) {
                        byte -= 1;
                    }
                    let local = seg_text[..byte].chars().count();
                    let disp_col = (a + local).min(b);
                    let src_char = info_right
                        .src_of
                        .get(disp_col)
                        .copied()
                        .unwrap_or_else(|| info_right.text.chars().count());
                    let cb = char_bytes(&info_right.text);
                    let col = cb.get(src_char).copied().unwrap_or(info_right.text.len());
                    // 落在选区里就别把选区打散（先选好再右键）；否则先落光标再开菜单。
                    let keep_sel = this.page.view().selection_has(row, side, col);
                    if !keep_sel {
                        this.page.interact(|vm, al| {
                            vm.set_caret_at(al, row, side, col, false);
                        });
                        this.note_addr_side(side);
                    }
                    this.open_text_ctx(
                        f32::from(ev.position.x),
                        f32::from(ev.position.y),
                        row,
                        side,
                        false,
                        cx,
                    );
                },
            );
            let seg_x_probe = seg_x.clone();
            let line = div()
                .flex_none()
                .relative()
                .w_full()
                .h(px(line_h))
                .flex()
                .flex_row()
                .items_center()
                .overflow_hidden()
                .pl(px(pad))
                .children(segs_children)
                .on_children_prepainted(move |b: Vec<Bounds<Pixels>>, _w, _cx: &mut App| {
                    if let Some(first) = b.first() {
                        seg_x_probe.borrow_mut().insert(
                            key,
                            (f32::from(first.origin.x), f32::from(first.origin.y)),
                        );
                    }
                })
                .on_mouse_down(MouseButton::Left, on_down)
                .on_mouse_down(MouseButton::Right, on_right)
                .on_mouse_move(on_move)
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this: &mut Self, _ev, _w, _cx| {
                        this.dragging.set(false);
                    }),
                );
            lines.push(line.into_any_element());
        }
        // 补高：这一侧折出的段比对面少 → 余下的高度由行 bg 填充（空白段不画字）。
        pane.child(gutter).child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .flex()
                .flex_col()
                .children(lines),
        )
        .into_any_element()
    }
}

/// 一根画出来的滚动条（竖/横共用）：轨道 + 滑块；拖动走窗口级鼠标监听。
fn scroll_bar_el(
    vertical: bool,
    frac: (f32, f32),
    theme: Theme,
    weak: WeakEntity<TextView>,
    drag: Rc<Cell<Option<BarDrag>>>,
) -> AnyElement {
    let track = theme.color(Role::Divider);
    let thumb = theme.color(Role::Seam);
    let min_thumb = 24.0_f32;
    let span = Rc::new(Cell::new((0.0f32, 1.0f32)));
    let paint_span = span.clone();
    let mv_span = span.clone();
    let mv_weak = weak.clone();
    let mv_drag = drag.clone();
    let up_drag = drag.clone();
    let down_span = span.clone();
    let down_weak = weak.clone();
    let down_drag = drag.clone();
    let canvas_el = canvas(
        |_b, _w, _cx| (),
        move |bounds, _t, window, _cx| {
            let (x0, y0) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            if w <= 0.0 || h <= 0.0 {
                return;
            }
            let (start, long) = if vertical { (y0, h) } else { (x0, w) };
            paint_span.set((start, long));
            let mut quad = |x: f32, y: f32, qw: f32, qh: f32, c: u32| {
                window.paint_quad(PaintQuad {
                    bounds: Bounds {
                        origin: point(px(x), px(y)),
                        size: ::gpui::size(px(qw), px(qh)),
                    },
                    corner_radii: Corners::default(),
                    background: rgb(c).into(),
                    border_widths: Edges::default(),
                    border_color: transparent_black(),
                    border_style: BorderStyle::default(),
                });
            };
            quad(x0, y0, w, h, track);
            let (at, l) = frac;
            let tlen = (long * l.clamp(0.0, 1.0)).max(min_thumb).min(long);
            let travel = (long - tlen).max(0.0);
            let off = at.clamp(0.0, 1.0) * travel;
            if vertical {
                quad(x0 + 2.0, y0 + off, (w - 4.0).max(1.0), tlen, thumb);
            } else {
                quad(x0 + off, y0 + 2.0, tlen, (h - 4.0).max(1.0), thumb);
            }
            window.on_mouse_event(
                move |ev: &MouseMoveEvent, phase: DispatchPhase, _w: &mut Window, cx: &mut App| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if ev.pressed_button != Some(MouseButton::Left) {
                        return;
                    }
                    let Some(d) = mv_drag.get() else {
                        return;
                    };
                    if d.vertical != vertical {
                        return;
                    }
                    let (start, long) = mv_span.get();
                    if long <= 0.0 {
                        return;
                    }
                    let pos = if vertical {
                        f32::from(ev.position.y)
                    } else {
                        f32::from(ev.position.x)
                    };
                    let (at, l) = frac;
                    let tlen = (long * l.clamp(0.0, 1.0)).max(min_thumb).min(long);
                    let travel = (long - tlen).max(0.0);
                    if travel <= 0.0 {
                        return;
                    }
                    let top = (pos - start - d.grab).clamp(0.0, travel);
                    let f = top / travel;
                    let _ = mv_weak.update(cx, |this: &mut TextView, cx| {
                        if vertical {
                            this.scroll_to_frac_v(f, cx);
                        } else {
                            this.scroll_to_frac_h(f, cx);
                        }
                    });
                    let _ = at;
                },
            );
            let up_drag = up_drag.clone();
            window.on_mouse_event(
                move |ev: &MouseUpEvent, phase: DispatchPhase, _w: &mut Window, _cx: &mut App| {
                    if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                        up_drag.set(None);
                    }
                },
            );
        },
    )
    .size_full();
    let down = move |ev: &MouseDownEvent, _w: &mut Window, cx: &mut App| {
        let (start, long) = down_span.get();
        if long <= 0.0 {
            return;
        }
        let pos = if vertical {
            f32::from(ev.position.y)
        } else {
            f32::from(ev.position.x)
        };
        let rel = pos - start;
        let (at, l) = frac;
        let tlen = (long * l.clamp(0.0, 1.0)).max(min_thumb).min(long);
        let travel = (long - tlen).max(0.0);
        let off = at.clamp(0.0, 1.0) * travel;
        if rel >= off && rel <= off + tlen {
            down_drag.set(Some(BarDrag {
                vertical,
                grab: rel - off,
            }));
            return;
        }
        let page = (l.clamp(0.05, 0.95) / (1.0 - l.clamp(0.05, 0.95))).clamp(0.05, 1.0);
        let f = if rel < off {
            (at - page).max(0.0)
        } else {
            (at + page).min(1.0)
        };
        let _ = down_weak.update(cx, |this: &mut TextView, cx| {
            if vertical {
                this.scroll_to_frac_v(f, cx);
            } else {
                this.scroll_to_frac_h(f, cx);
            }
        });
    };
    let mut el = div()
        .flex_none()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, down)
        .child(canvas_el);
    el = if vertical {
        el.w(px(10.0)).h_full() // g8-ok: scrollbar track thickness is a fixed hit target
    } else {
        el.w_full().h(px(10.0)) // g8-ok: scrollbar track thickness is a fixed hit target
    };
    el.into_any_element()
}

/// 单行框切段：`[a,b)` 空段或起点越界 → 跳过。
fn e_is_empty(a: usize, b: usize, len: usize) -> bool {
    b <= a || a >= len
}

/// 单行框光标：纵向铺满自己那一行（上下都顶格），宽度 2.0px（与主窗一致）。
fn inspect_caret_bar(row_h: f32, color: u32) -> AnyElement {
    caret_bar_px(2.0, row_h, color)
}

/// 主窗口正文光标：宽度 2.0px（1.5px 在某些缩放比例下被系统当 1px 画；3.0px 过粗），
/// 高度几乎顶天立地（行高 = 字号 × 1.6，这里取字号的 1.55 倍，上下各留一点）。
fn main_caret_bar(size: f32, color: u32) -> AnyElement {
    caret_bar_px(2.0, size * 1.55, color)
}

fn caret_bar_px(w: f32, h: f32, color: u32) -> AnyElement {
    div()
        .flex_none()
        .w(px(w))
        .h(px(h))
        .bg(rgb(color))
        .into_any_element()
}

/// 保存冻结的编码行：居中「仅浏览」+ 写盘进度条（条过之处文字反色；V2 成熟实现原样移植）。
fn frozen_header_cell(theme: Theme, cell_w: f32, frac: f32, label: &str) -> AnyElement {
    let frac = if frac.is_finite() { frac.clamp(0.0, 1.0) } else { 0.0 };
    let normal = theme.color(Role::TextSecondary);
    let inv = theme.color(Role::TextOnAccent);
    let accent = theme.color(Role::Accent);
    let fill_w = cell_w * frac;
    let mut cell = div()
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .child(
            div()
                .w(px(cell_w))
                .flex()
                .justify_center()
                .text_color(rgb(normal))
                .child(label.to_string()),
        );
    if frac > 0.0 && frac < 1.0 {
        cell = cell
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .h_full()
                    .w(px(fill_w))
                    .bg(rgb(accent)),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .h_full()
                    .w(px(fill_w))
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .w(px(cell_w))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(rgb(inv))
                            .child(label.to_string()),
                    ),
            );
    }
    cell.into_any_element()
}
