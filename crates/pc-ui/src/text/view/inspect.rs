//! **单行框模块**（E2）：与主窗口的当前行一一对应，把当前行的格子映射到单行框。
//!
//! 口径：单行框只是**当前行**（焦点行）的展开视图——给出这一行的 `text` 与 `spans`
//! （字节坐标，与主窗口同一坐标），另带 `minor`（次要差异在单行框里**必须**看得见，
//! 导航条不表示它）。不存副本：每次从主窗口当前这一窗现取。

use pc_core::text::align::Aligner;
use pc_core::text::contract::{CellOut, Kind, Span, ViewPair};

use super::window::{shown_left, ViewWindow};
use super::{Focus, InlineView, Selection};

/// 单行框里的一栏。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectSide {
    /// 这一侧有内容（有格子或行内缓冲）；`false` = 缺行（单行框画 45° 斜纹，可点击转正）。
    pub present: bool,
    /// 栏名（0/1）。
    pub side: usize,
    /// 屏幕槽位（0 = 屏幕左半，1 = 屏幕右半）。
    pub shown: usize,
    /// 给用户看的行号（缺行 / 插入行 → `None`）。
    pub no: Option<u32>,
    /// 这一格这一行的全文（单行框不折行）。
    pub text: String,
    /// 行内差异区间（字节偏移，落在 `text` 上；与主窗口同一坐标）。
    pub spans: Vec<Span>,
    /// 次要差异（只差空白之类）——单行框必须标出来。
    pub minor: bool,
    /// 光标字节列（焦点在这一侧且这一行时）；单行框里画光标/点哪落哪用。
    pub caret: Option<usize>,
    /// 输入法组字区（字节区间）。
    pub marked: Option<(usize, usize)>,
    /// 选区（字节区间，落在这行这一侧；可能跨行时取本行段）。
    pub sel: Option<(usize, usize)>,
}

/// 单行框的一整行：屏幕左右两栏（缺行 → `None`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectRow {
    pub row: usize,
    pub kind: Kind,
    /// 屏幕左半那一栏（`shown` 翻译后）。
    pub left: Option<InspectSide>,
    /// 屏幕右半那一栏。
    pub right: Option<InspectSide>,
}

impl InspectRow {
    /// 按**栏名**（0/1）取这一侧的框；缺行 → `None`。
    pub fn named(&self, side: usize) -> Option<&InspectSide> {
        match (&self.left, &self.right) {
            (Some(l), _) if l.side == side => Some(l),
            (_, Some(r)) if r.side == side => Some(r),
            _ => None,
        }
    }
}

/// 取焦点行（先在当前这一窗里找；滚出窗了就向对齐侧单行取一次，不留副本），按 `shown` 排左右。
pub(super) fn inspect_row(
    w: &ViewWindow,
    a: &Aligner,
    focus: Option<Focus>,
    shown: [usize; 2],
    inline: Option<&InlineView>,
    selection: Option<Selection>,
) -> Option<InspectRow> {
    let f = focus?;
    let row = f.row;
    let owned: ViewPair;
    let pair: &ViewPair = match w.row(row) {
        Some(p) => p,
        None => {
            owned = a.get_view(row, 1).rows.into_iter().next()?;
            &owned
        }
    };
    let cell_of = |side: usize| -> Option<&CellOut> {
        if side == 0 {
            pair.a.as_ref()
        } else {
            pair.b.as_ref()
        }
    };
    let mk = |side: usize, shown_slot: usize| -> Option<InspectSide> {
        let inline_here = inline.filter(|b| b.row == row && b.side == side);
        let c = cell_of(side);
        let present = c.is_some() || inline_here.is_some();
        // 行内缓冲优先：主窗口改字未落表时，单行框也必须立刻看到缓冲里的字（2026-12-16 修）。
        let text = match inline_here {
            Some(b) => b.text.clone(),
            None => c.map(|c| c.text.clone()).unwrap_or_default(),
        };
        let spans = if !present || inline_here.is_some() {
            Vec::new()
        } else {
            c.map(|c| c.spans.clone()).unwrap_or_default()
        };
        let focused = f.row == row && f.side == side;
        let caret = if focused {
            Some(
                inline_here
                    .map(|b| b.col)
                    .unwrap_or(f.col)
                    .min(text.len()),
            )
        } else {
            None
        };
        let sel = selection.and_then(|sel| {
            if sel.side != side {
                return None;
            }
            let (r0, c0, r1, c1) = if sel.anchor <= sel.head {
                (sel.anchor.0, sel.anchor.1, sel.head.0, sel.head.1)
            } else {
                (sel.head.0, sel.head.1, sel.anchor.0, sel.anchor.1)
            };
            if row < r0 || row > r1 {
                return None;
            }
            let s = if row == r0 { c0 } else { 0 }.min(text.len());
            let e = if row == r1 { c1 } else { text.len() }.min(text.len());
            (e > s).then_some((s, e))
        });
        Some(InspectSide {
            present,
            side,
            shown: shown_slot,
            no: c.and_then(|c| c.no),
            text,
            spans,
            minor: c.map(|c| c.minor).unwrap_or(false),
            caret,
            marked: inline_here.and_then(|b| b.marked),
            sel,
        })
    };
    let left = shown_left(shown);
    let right = 1 - left;
    Some(InspectRow {
        row,
        kind: pair.kind,
        left: mk(left, 0),
        right: mk(right, 1),
    })
}
