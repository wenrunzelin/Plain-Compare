//! 文本页每会话状态（V-07 / TS-01）：原挂在 `CompareDoc` 上的文本字段归这里。
//!
//! `CompareDoc` 只留两页共用骨架（路径/问题/探针/地址框/工具栏开关 + 规则/日志分发口）；
//! 文本页自己的 4 项现场集中在本结构，文件夹页代码不再直接读它们。

use gpui::Entity;
use pc_core::oplog::OpLog;

use crate::view::{TextFilter, TextView};

pub(crate) struct TextState {
    /// 文本页 gpui 实体（一页一个；`None` = 不是文本会话或还没开出来）。
    pub(in crate::text) view: Option<Entity<TextView>>,
    /// 工具栏过滤器选中项（与 `ViewManager::filter` 同步）。
    pub(in crate::text) filter: TextFilter,
    /// 文本会话规则（忽略空白/大小写/行尾等；文件夹会话规则归 `FolderController`）。
    pub(in crate::text) rules: pc_core::SessionRules,
    /// 文本会话操作日志（只在内存；会话关掉时归档）。
    pub(in crate::text) log: OpLog,
}

impl TextState {
    /// 状态栏计数（文本页读对齐结果；无视图/无结果 → `None`）。
    pub(crate) fn status_counts(&self, cx: &gpui::App) -> Option<pc_core::Counts> {
        self.view.as_ref()?.read(cx).page().counts()
    }

    /// 翻转会话规则里的「忽略空白」开关，返回新值（不碰视图；同步视图由调用方做）。
    pub(crate) fn flip_ignore_whitespace(&mut self) -> bool {
        let next = !self.rules.text.ignore_whitespace;
        self.rules.text.ignore_whitespace = next;
        next
    }

    pub(crate) fn new() -> Self {
        Self {
            view: None,
            filter: TextFilter::All,
            rules: pc_core::SessionRules::default(),
            log: OpLog::default(),
        }
    }

    /// 装文本页视图并复位过滤器（`CompareDoc::install_text_view` 的域内落点）。
    pub(crate) fn install_view(&mut self, view: Entity<TextView>) {
        self.view = Some(view);
        self.filter = TextFilter::All;
    }

    /// 清文本页视图并复位过滤器。
    pub(crate) fn clear_view(&mut self) {
        self.view = None;
        self.filter = TextFilter::All;
    }

    /// 工具栏过滤器选中项（只改文本页状态）。
    pub(crate) fn set_filter(&mut self, filter: TextFilter) {
        self.filter = filter;
    }

    // ---- 会话文档门面（CompareDoc，folder 域）读取文本页状态用的窄口 ----
    pub(crate) fn view_entity(&self) -> Option<Entity<TextView>> {
        self.view.clone()
    }

    pub(crate) fn view_ref(&self) -> Option<&Entity<TextView>> {
        self.view.as_ref()
    }

    pub(crate) fn filter_choice(&self) -> TextFilter {
        self.filter
    }

    pub(crate) fn rules(&self) -> &pc_core::SessionRules {
        &self.rules
    }

    pub(crate) fn rules_mut(&mut self) -> &mut pc_core::SessionRules {
        &mut self.rules
    }

    pub(crate) fn set_rules(&mut self, rules: pc_core::SessionRules) {
        self.rules = rules;
    }

    pub(crate) fn log(&self) -> &OpLog {
        &self.log
    }

    pub(crate) fn log_mut(&mut self) -> &mut OpLog {
        &mut self.log
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flip_ignore_whitespace_toggles_the_rule() {
        let mut s = TextState::new();
        let before = s.rules.text.ignore_whitespace;
        assert_eq!(s.flip_ignore_whitespace(), !before);
        assert_eq!(s.rules.text.ignore_whitespace, !before);
        assert_eq!(s.flip_ignore_whitespace(), before);
    }
}
