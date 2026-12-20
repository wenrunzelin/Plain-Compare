//! 每会话操作窗句柄（O 的窗口层）。
//!
//! 复制 / 对齐 / 精确三个操作弹窗按职责归文件操作模块；窗口句柄随会话保存，
//! 由页级每会话宿主 `FolderChrome` 持这份存储（页级不解释句柄语义，只做装配）。

use gpui::WindowHandle;

use crate::folder::ops::align_dialog::AlignDialogWindow;
use crate::folder::ops::copy_dialog::CopyDialogWindow;
use crate::folder::ops::exact_dialog::ExactDialogWindow;

#[derive(Default)]
pub(crate) struct OpWindows {
    pub copy: Option<WindowHandle<CopyDialogWindow>>,
    pub align: Option<WindowHandle<AlignDialogWindow>>,
    pub exact: Option<WindowHandle<ExactDialogWindow>>,
}

impl OpWindows {
    pub(crate) fn new() -> Self {
        Self::default()
    }
}
