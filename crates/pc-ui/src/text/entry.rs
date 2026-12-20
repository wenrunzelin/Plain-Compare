//! **文本页跨页入口**（A-04 / TS-06）：文件夹页只经这些入口碰文本页，
//! 不直接读 `CompareDoc.text` 字段；文本页的 gpui 调用（update/notify）也收在这里。

use crate::Shell;
use gpui::*;
use pc_core::command::ModuleKind;
use pc_core::lang::keys;

impl Shell {
    /// 文本页过滤器换档（工具栏全部/差异/相同/上下文共用这一条）。
    pub(crate) fn set_text_filter(&mut self, tf: crate::view::TextFilter, cx: &mut Context<Self>) {
        let Some(v) = self.active_doc().and_then(|d| d.text_view()) else {
            return;
        };
        let changed = v.update(cx, |tv, _| tv.page_mut().set_filter(tf));
        if changed {
            if let Some(doc) = self.active_doc_mut() {
                doc.set_text_filter(tf);
            }
            cx.notify();
        }
    }

    /// 文件夹页 `set_filter` 的文本分支：当前是文本页就处理并返回 `true`（调用方不再走树过滤）。
    /// 映射不到 `TextFilter` 的过滤器在文本页上不做任何事，但仍算"已识别为文本页"。
    pub(crate) fn text_try_set_filter(
        &mut self,
        filter: pc_core::ViewFilter,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.active_doc().is_some_and(|d| d.has_text_view()) {
            return false;
        }
        let Some(tf) = (match filter {
            pc_core::ViewFilter::All => Some(crate::view::TextFilter::All),
            pc_core::ViewFilter::Differences => Some(crate::view::TextFilter::Diff),
            pc_core::ViewFilter::Same => Some(crate::view::TextFilter::Same),
            _ => None,
        }) else {
            return true;
        };
        self.set_text_filter(tf, cx);
        true
    }

    /// 文本页 F7 / Shift+F7：按对齐表行下标跳到上/下一处差异段首。
    /// 返回 `true` = 当前是文本页（已处理）。
    pub(crate) fn text_try_f7(&mut self, backward: bool, cx: &mut Context<Self>) -> bool {
        let Some(v) = self.active_doc().and_then(|d| d.text_view()) else {
            return false;
        };
        let _ = v.update(cx, |tv, _| tv.page_mut().f7(!backward));
        cx.notify();
        true
    }

    /// 文本页交换左右显示（只换视觉顺序），并记一行交换日志。
    /// 返回 `true` = 当前是文本页（已处理）。
    pub(crate) fn text_try_swap(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(v) = self.active_doc().and_then(|d| d.text_view()) else {
            return false;
        };
        v.update(cx, |tv, cx| {
            tv.page_mut().swap_sides();
            cx.notify();
        });
        let action = self.i18n.t(keys::LOG_OP_SWAP).to_string();
        let line = self.log_entry_text("", "", &action);
        self.log_op(line);
        cx.notify();
        true
    }

    /// 关闭查找条时一并清掉文本页正文里的命中高亮。
    pub(crate) fn text_close_find(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = self.active_doc().and_then(|d| d.text_view()) {
            v.update(cx, |tv, _| tv.page_mut().find_close());
        }
        cx.notify();
    }

    /// 文本页自身的地址框是否拿着焦点（查找框回车归属判定用）。
    pub(crate) fn text_addr_focused(&self, window: &Window, cx: &App) -> bool {
        self.active_doc()
            .and_then(|d| d.text_view_ref())
            .map(|v| {
                v.read(cx)
                    .addr_box()
                    .read(cx)
                    .focus_handle()
                    .is_focused(window)
            })
            .unwrap_or(false)
    }

    /// 焦点是否落在文本页正文视图里（页面键整类让位判据）。
    pub(crate) fn text_view_focused(&self, window: &Window, cx: &App) -> bool {
        self.active_doc().is_some_and(|doc| {
            doc.text_view_ref()
                .is_some_and(|v| v.read(cx).focus_handle().is_focused(window))
        })
    }

    /// 目录/文本共用的"文本页有没有打开"窄问句（当前活动文档是文本页视图）。
    pub(crate) fn text_active_kind(&self) -> bool {
        self.active_doc().is_some_and(|d| d.kind() == ModuleKind::Text)
    }
}
