//! **刷新模块**：只放"版本变了之后必须按序做的事"（2026-12-15 定）。
//!
//! 不做业务判断、不管版本/撤销/组（那些在总控 `ViewManager`）。
//! 顺序固定：记旧光标锚 → 重取一窗 → 光标恢复（总控的定位器）→ 同步导航
//! （`rev` / 尺寸变才取一次 `bands`）→ 把新光标告诉编辑器 → **重拼状态栏**。
//! **状态栏拼装也在这里**（`status_bar`，含在最里面，不另立模块）——每次刷新
//! （外部 `refresh` 或内部 `reflow`）都必然重算状态栏，没有"刷新忘了带状态栏"的路。

use pc_core::text::align::Aligner;
use pc_core::text::contract::{Encoding, Eol};
use pc_platform::file_manager::FileManager;

use super::edit::Editor;
use super::nav::Nav;
use super::window::{shown_left, ViewWindow};
use super::Focus;

/// 一次刷新命令做完整批。返回给总控：这一窗是否因版本变化而重取（`changed`）。
pub(super) fn refresh_all(
    a: &Aligner,
    window: &mut ViewWindow,
    focus: &mut Option<Focus>,
    edit: &mut Editor,
    nav: &mut Nav,
    nav_size: usize,
    shown: [usize; 2],
    files: &[FileStatus; 2],
) -> (bool, StatusBar) {
    // ① 记旧光标锚（必须在重取之前）
    let anchor = focus.map(|f| super::capture_anchor(window, f));
    // ② 重取一窗（rev 没变就不动）
    let changed = window.refresh(a);
    // ③ 光标恢复（只在版本变过或窗内已没有这一格时做；总控的定位器）
    if let Some(f) = *focus {
        if changed || window.row(f.row).is_none() {
            *focus = super::relocate_focus(window, &anchor.unwrap_or_else(|| super::CaretAnchor {
                focus: f,
                addr: None,
                text: None,
                blank: false,
            }));
        }
        if let Some(nf) = *focus {
            if !window.in_window(nf.row) {
                // 光标跑出窗：把窗滚到包含它（上下留 3 行，顶/底就停）
                window.reveal(a, nf.row);
            } else {
                // 在窗内但不在镜头里：只滚镜头（不换窗）；在镜头里就不动。
                window.reveal_in_window(nf.row);
            }
        }
    } else if window.total() == 0 {
        *focus = None;
    }
    // ④ 同步导航：rev 变 / 尺寸变 / 还没有 → 取一次 `bands()`；否则不动（滚动不取）
    nav.sync(a, nav_size);
    // ⑤ 把恢复好的光标告诉编辑器（编辑器只显示它）
    edit.set_cursor(*focus);
    // ⑥ 状态栏：总与这一窗同版本（外部 refresh 用新读文件事实，reflow 用已存的）
    let status = status_bar(a, shown, files);
    (changed, status)
}

// ------------------------------------------------------------ 状态栏（刷新序列的一部分）

/// 一侧文件的显示事实（状态栏用；来自 `FileManager` 的窄问句与 `facts_snapshot`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileStatus {
    /// 这一侧打开了吗。
    pub present: bool,
    pub encoding: Encoding,
    /// 打开时的原始行数（`FileFacts::lines`；编辑后的“现在几行”看 `StatusBar::total`）。
    pub lines: u32,
    pub bytes: u64,
    pub readonly: bool,
    /// 主导行尾（新增行按它）。
    pub dominant_eol: Eol,
    /// 行尾混没混（混着就报“混合”，不只报主导那种）。
    pub mixed_eol: bool,
}

impl Default for FileStatus {
    fn default() -> Self {
        Self {
            present: false,
            encoding: Encoding::default(),
            lines: 0,
            bytes: 0,
            readonly: false,
            dominant_eol: Eol::None,
            mixed_eol: false,
        }
    }
}

/// 状态栏一版（刷新时现算；数字与一窗同版本，独有数按**显示左/右**换算）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusBar {
    /// 对齐表总行数。
    pub total: usize,
    pub same: usize,
    pub changed: usize,
    /// 有差异的总行数（改动 + 仅第 0 栏 + 仅第 1 栏）。
    pub diff: usize,
    /// **按显示左/右**换算后的“仅一侧独有”数（交换左右后对调）。
    pub left_only: usize,
    pub right_only: usize,
    /// 次要差异（只差空白；导航条不显示，状态栏要报）。
    pub minor: usize,
    /// 差异段数（= `bands().len()`）。
    pub groups: usize,
    pub coarse: bool,
    /// 两侧文件事实，按**显示左/右**排（`files[0]` = 屏幕左半那份）。
    /// 只读提醒：只在打开与保存时由壳层读这两个 `readonly` 报给用户（保存时提示可另存为）。
    pub files: [FileStatus; 2],
}

/// 读一侧文件门面的显示事实（`None` = 这一侧没开 → `present = false`）。
pub(super) fn file_status(fm: Option<&FileManager>) -> FileStatus {
    match fm {
        Some(fm) => {
            let f = fm.facts_snapshot();
            FileStatus {
                present: true,
                encoding: f.encoding,
                lines: f.lines,
                bytes: f.bytes,
                readonly: f.readonly,
                dominant_eol: f.dominant(),
                mixed_eol: f.is_mixed(),
            }
        }
        None => FileStatus::default(),
    }
}

/// 拼一版状态栏：`Aligner::status()` + 左右换算 + 两侧文件事实（按**栏名** 0/1 给）。
pub(super) fn status_bar(a: &Aligner, shown: [usize; 2], files: &[FileStatus; 2]) -> StatusBar {
    let s = a.status();
    let left = shown_left(shown);
    let right = 1 - left;
    // **状态栏的“左/右”按显示说**：交换之后屏幕左边是名字 1 的内容。
    let (left_only, right_only) = if left == 1 {
        (s.only1, s.only0)
    } else {
        (s.only0, s.only1)
    };
    StatusBar {
        total: s.total,
        same: s.same,
        changed: s.changed,
        diff: s.diff,
        left_only,
        right_only,
        minor: s.minor,
        groups: s.groups,
        coarse: s.coarse,
        files: [files[left].clone(), files[right].clone()],
    }
}
