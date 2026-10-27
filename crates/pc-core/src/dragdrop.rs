//! 拖放的载荷与目标登记。**只留形状，不接文件系统**。
//!
//! 为什么要有登记表而不是直接在每个视图上挂回调：
//! 「这个视图收不收路径」「收不收行」是**可查询的事实**，菜单与帮助要读它
//! （拖不进来的地方不该显示"拖到此处"）。散在回调里就变成了隐形约定。
//!
//! 两种载荷分开的原因（见 `docs/CONVENTIONS.md` · 横切能力）：
//! - `Paths`：从资源管理器拖文件进来——**外部**数据，要过路径校验；
//! - `Rows`：从本工具自己的列表里拖行——**内部**数据，是索引不是路径。
//!
//! 混成一个 `Vec<String>` 会让"这串是路径还是行号"变成运行时猜谜。

use std::collections::BTreeMap;

/// 投放载荷的种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayloadKind {
    /// 文件系统路径。
    Paths,
    /// 列表行（索引）。
    Rows,
}

impl PayloadKind {
    pub const ALL: [PayloadKind; 2] = [PayloadKind::Paths, PayloadKind::Rows];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Paths => "paths",
            Self::Rows => "rows",
        }
    }
}

/// 一个投放目标。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DropTargetSpec {
    /// 稳定 id。全局唯一——两个视图用同一个 id 会互相顶掉登记。
    pub id: &'static str,
    /// 接受哪几种载荷。空数组 = 什么都不收（等于没登记）。
    pub accepts: &'static [PayloadKind],
    /// 提示文字的键名（如"把文件夹拖到这里"）。**不是句子**。
    pub label_key: &'static str,
}

impl DropTargetSpec {
    pub fn accepts(&self, kind: PayloadKind) -> bool {
        self.accepts.contains(&kind)
    }
}

/// 投放目标登记表。**纯数据**，不碰平台、不碰视图。
///
/// M1 只登记一个（整个窗口），M2 之后文件夹页、文本页各登记自己的目标。
#[derive(Debug, Default)]
pub struct DropTargets {
    specs: BTreeMap<&'static str, DropTargetSpec>,
}

impl DropTargets {
    pub fn new() -> Self {
        Self {
            specs: BTreeMap::new(),
        }
    }

    /// 登记。**重复 id 返回 `false` 且不覆盖**。
    ///
    /// 不许悄悄覆盖：两个视图撞 id 时，后者会把前者的"收不收行"改掉，
    /// 而前者以为自己还登记着——这类错误在界面上表现为"偶尔拖不进去"。
    pub fn register(&mut self, spec: DropTargetSpec) -> bool {
        if self.specs.contains_key(spec.id) {
            return false;
        }
        self.specs.insert(spec.id, spec);
        true
    }

    /// 注销。返回是否真的删掉了。
    ///
    /// 视图卸载时必须调：留着会让"这个视图能收拖放"变成假信息。
    pub fn unregister(&mut self, id: &str) -> bool {
        self.specs.remove(id).is_some()
    }

    pub fn len(&self) -> usize {
        self.specs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.specs.is_empty()
    }

    /// 按登记顺序（`BTreeMap` 的键序，稳定）取出全部目标。
    pub fn specs(&self) -> Vec<&DropTargetSpec> {
        self.specs.values().collect()
    }

    /// 这个目标收不收某种载荷。未登记的目标一律 `false`（不是 panic）。
    pub fn accepts(&self, id: &str, kind: PayloadKind) -> bool {
        self.specs.get(id).is_some_and(|s| s.accepts(kind))
    }
}

/// 一次投放的记录。进日志与 dump，用来证明"拖进来的东西确实到了"。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DropRecord {
    pub target: &'static str,
    pub kind: PayloadKind,
    pub count: usize,
    /// 第一个条目的**文件名**（不带目录）。
    ///
    /// 只留文件名不留全路径：dump 经常被贴进 issue 或聊天里，
    /// 全路径会带出用户目录结构；而"有没有收到、收到几个"文件名足够判断。
    pub sample: Option<String>,
}

impl DropRecord {
    /// 从拖进来的路径生成记录。
    ///
    /// 抽成独立函数而不是写在视图里，是因为**这段逻辑值得单测**：
    /// "只留文件名"这条规矩一旦破了（有人图省事塞了全路径），日志里就会带出
    /// 用户目录结构，而那种泄露不会报错、只在贴日志时被看见。
    pub fn from_paths(target: &'static str, paths: &[std::path::PathBuf]) -> Self {
        Self {
            target,
            kind: PayloadKind::Paths,
            count: paths.len(),
            sample: paths
                .first()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().to_string()),
        }
    }

    pub fn key(&self) -> String {
        format!(
            "{}:{}:{}",
            self.target,
            self.kind.key(),
            self.count
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: DropTargetSpec = DropTargetSpec {
        id: "window",
        accepts: &[PayloadKind::Paths],
        label_key: "drop.window",
    };

    #[test]
    fn register_and_query() {
        let mut t = DropTargets::new();
        assert!(t.register(WINDOW));
        assert_eq!(t.len(), 1);
        assert!(t.accepts("window", PayloadKind::Paths));
        // 只声明收路径，就不该收行。
        assert!(!t.accepts("window", PayloadKind::Rows));
    }

    #[test]
    fn duplicate_id_is_rejected_not_overwritten() {
        let mut t = DropTargets::new();
        assert!(t.register(WINDOW));
        let other = DropTargetSpec {
            id: "window",
            accepts: &[PayloadKind::Rows],
            label_key: "drop.other",
        };
        assert!(!t.register(other), "重复 id 必须被拒绝");
        // 原来的声明没被改掉——否则"收不收行"会随登记顺序变化。
        assert!(t.accepts("window", PayloadKind::Paths));
        assert!(!t.accepts("window", PayloadKind::Rows));
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn unregister_removes() {
        let mut t = DropTargets::new();
        t.register(WINDOW);
        assert!(t.unregister("window"));
        assert!(!t.unregister("window"), "重复注销应返回 false");
        assert!(t.is_empty());
        assert!(!t.accepts("window", PayloadKind::Paths));
    }

    #[test]
    fn unknown_target_is_false_not_panic() {
        let t = DropTargets::new();
        assert!(!t.accepts("nope", PayloadKind::Paths));
    }

    #[test]
    fn payload_kind_keys_are_ascii() {
        for k in PayloadKind::ALL {
            assert!(k.key().is_ascii());
        }
    }

    #[test]
    fn drop_record_keeps_only_file_name() {
        // 全路径会把用户目录结构带进日志与 dump，而 dump 经常被贴进对话。
        let paths = vec![
            std::path::PathBuf::from(r"D:\Users\someone\Documents\报表.xlsx"),
            std::path::PathBuf::from(r"D:\other\b.txt"),
        ];
        let r = DropRecord::from_paths("window", &paths);
        assert_eq!(r.count, 2);
        assert_eq!(r.sample.as_deref(), Some("报表.xlsx"));
        assert!(
            !r.sample.as_deref().unwrap().contains('\\'),
            "样本里不许出现路径分隔符"
        );
        assert_eq!(r.kind, PayloadKind::Paths);
    }

    #[test]
    fn drop_without_paths_is_recorded_as_zero() {
        // 平台偶尔只发 Submit 不发 Entered。把它记成"0 个"而不是"没发生"——
        // 否则排查"拖进去没反应"时会以为事件根本没到。
        let r = DropRecord::from_paths("window", &[]);
        assert_eq!(r.count, 0);
        assert!(r.sample.is_none());
    }
}
