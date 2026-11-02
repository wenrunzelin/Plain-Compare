//! 比较页（文件夹 / 文本共用一套骨架）。
//!
//! S17 只做到"**进来**"：地址栏两个路径 + 三条校验 + 页面进退。
//! 表格、扫描、差异判定是后面几档的事——所以中间那块如实写"两侧就绪"，
//! 而不是画一张空表格假装在工作。
//!
//! ## 页面跟会话走，不跟 `Page` 走
//!
//! [`crate::page::Page`] 管的是"非会话页"（主页 / 自检页）。比较页的出现与消失
//! 由会话栈决定：栈空了就回主页。所以这里的数据按 `SessionId` 存在 [`Shell`] 里，
//! 与 `SessionTable` 一一对应——**同一份状态只有一个主人**。
//!
//! ## 三条校验
//!
//! 旧栈 `MainForm.pas:3171` 的口径，按本档能力裁剪：
//!
//! | 校验 | 现在 |
//! |---|---|
//! | 路径不存在 | 做了（`FileSystem::is_dir` 返回 `None` 即"没有"） |
//! | 类型不对（文件夹会话给了文件） | 做了 |
//! | 文本会话的内容已不是文本 | **没做**：`FileSystem` 还不能读内容，等读文件那一档 |
//!
//! 第三条不是忘了：能力没有就写"没做"，别写个假通过——那种"校验过了但打开是空表"
//! 比不校验更伤人。

use gpui::*;

use pc_core::command::ModuleKind;
use pc_core::integration::FileSystem;
use pc_core::lang::keys;
use pc_core::{FontRole, Role, SessionRecord};

use crate::{Shell, Theme};

/// 比较的哪一侧。地址栏两行、拖放填哪边，都按它区分。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Left,
    Right,
}

/// 一侧路径的检查结果。`None`（在 [`CompareDoc`] 里）表示这一侧可用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PathProblem {
    /// 还没填。
    Empty,
    /// 路径不存在：删了、盘没挂、拼错。
    Missing,
    /// 类型不对：文件夹比较给了文件，或反之。
    WrongKind,
    /// 文本比较给了**不像文本**的文件（前 4KB 有 NUL 或大量坏字节）。
    ///
    /// 只提示、不阻断：探测是从宽的（老 GBK 文本也会有一两个坏字节），
    /// 真拦下来会让"我就要看这个文件"的用户卡死在这里没法往下走。
    NotText,
}

impl PathProblem {
    pub(crate) const fn key(self, kind: ModuleKind) -> &'static str {
        match self {
            Self::Empty => keys::CMP_NO_PATH,
            Self::Missing => keys::CMP_PROBLEM_MISSING,
            Self::WrongKind => match kind {
                ModuleKind::Text => keys::CMP_PROBLEM_WANT_FILE,
                _ => keys::CMP_PROBLEM_WANT_DIR,
            },
            Self::NotText => keys::CMP_PROBLEM_NOT_TEXT,
        }
    }

    /// dump 用的短标签（不带界面语言，脚本据此断言）。
    pub(crate) const fn tag(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Missing => "missing",
            Self::WrongKind => "wrong_kind",
            Self::NotText => "not_text",
        }
    }
}

/// 一条比较会话的页面数据。
///
/// 一开始两侧都是空的（`Empty`），所以 `loaded()` 恒为假——页面显示"把两个文件夹
/// 拖进来"，而不是一张空表。拖放或以后的文件对话框填进来之后才可能就绪。
#[derive(Debug, Clone)]
pub(crate) struct CompareDoc {
    pub kind: ModuleKind,
    pub left: String,
    pub right: String,
    pub left_problem: Option<PathProblem>,
    pub right_problem: Option<PathProblem>,
    /// 这条会话的比较/过滤规则。**跟着会话走**：从记录里开出来的用记录的，
    /// 新建的用出厂默认，改完之后写回记录（`remember_active` / 保存命令）。
    pub rules: pc_core::SessionRules,
    /// 判断"这个文件能不能当文本"的探针。
    ///
    /// 做成字段而不是直接调：判据要能在单测里跑，而真探针要读磁盘——
    /// 测试里换成假函数，就不用为了验一句红字去造真文件。
    /// 生产代码一律用 `pc_platform::text_probe::looks_like_text`（与启动落点同一份）。
    pub(crate) text_probe: fn(&str) -> bool,
    /// 这条会话的操作历史（日志面板的数据源）。
    ///
    /// **只在内存**：会话关掉时归档成一份文件，之后这里就没了。
    /// 放 doc 上而不是放全局：两处各存一份必然对不上（关一条、开一条就错位）。
    pub log: pc_core::oplog::OpLog,
}

/// 会话的显示名：取左侧路径最后一段，没有就右侧，都没有给一个占位。
///
/// 与"自动取名"是同一口径（不把整条路径当名字）——归档文件名要拿它拼，
/// 两处规则不一致就会出现"树里叫 a，归档文件叫 D__data_a"。
pub(crate) fn doc_display_name(doc: &CompareDoc) -> String {
    let pick = |p: &str| -> Option<String> {
        let t = p.trim().trim_end_matches(['\\', '/']);
        if t.is_empty() {
            return None;
        }
        std::path::Path::new(t)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
    };
    pick(&doc.left)
        .or_else(|| pick(&doc.right))
        .unwrap_or_else(|| "session".to_string())
}

/// 编辑窗收上来的东西：规范页（名字/两侧/描述）+ 比较页 + 过滤页的规则。
///
/// 一次传一个结构而不是六个参数：这几样**必须一起生效**——
/// 只带了新名字没带规则、或带了规则丢了描述，都是同一类事故，
/// 而分成六个参数时编译器不会提醒任何一处漏传。
#[derive(Debug, Clone)]
pub(crate) struct SessionDraft {
    pub kind: ModuleKind,
    /// 用户在规范页填的名字（未 sanitize；空串表示"没改"，由各去处自己回落）。
    pub name: String,
    pub left: String,
    pub right: String,
    pub description: String,
    pub rules: pc_core::SessionRules,
}

impl CompareDoc {
    pub(crate) fn new(kind: ModuleKind) -> Self {
        Self {
            kind,
            left: String::new(),
            right: String::new(),
            left_problem: Some(PathProblem::Empty),
            right_problem: Some(PathProblem::Empty),
            rules: pc_core::SessionRules::default(),
            text_probe: pc_platform::text_probe::looks_like_text,
            log: pc_core::oplog::OpLog::default(),
        }
    }

    /// 校验一侧路径。返回 `None` = 这一侧可用。
    /// 单侧的**基础**校验：填没填、在不在。类型一致性要看两侧，见 `refresh`。
    pub(crate) fn side_problem(fs: &dyn FileSystem, path: &str) -> Option<PathProblem> {
        let p = path.trim();
        if p.is_empty() {
            return Some(PathProblem::Empty);
        }
        if fs.is_dir(p).is_none() {
            return Some(PathProblem::Missing);
        }
        None
    }

    /// 两侧一起复核：**类型对不对是两侧的事**，单看一侧判不出来。
    ///
    /// 口径（搭档 2026-10-29 定的四态）：
    /// - 文件夹比较页也接"两个文件"——所以它只要求**两侧同类型**（都目录或都文件）；
    /// - 文本比较页要求两侧都是**文件**（两个目录进来比什么文本）；
    /// - 一目录一文件 → 两侧都标 `wrong_kind`。
    fn refresh(&mut self, fs: &dyn FileSystem) {
        let mut l = Self::side_problem(fs, &self.left);
        let mut r = Self::side_problem(fs, &self.right);
        if l.is_none() && r.is_none() {
            let dl = fs.is_dir(&self.left);
            let dr = fs.is_dir(&self.right);
            let mismatch = if self.kind == ModuleKind::Text {
                // 文本：两侧都必须是文件。
                dl != Some(false) || dr != Some(false)
            } else {
                // 文件夹：两侧同类型即可（目录对、文件对都行）。
                dl != dr
            };
            if mismatch {
                l = Some(PathProblem::WrongKind);
                r = Some(PathProblem::WrongKind);
            } else if self.kind == ModuleKind::Text {
                // 两侧都是文件，再问一句"能不能当文本"。
                // 判据与启动落点同一份（`text_probe`）：启动时两个 .exe 会被送去
                // 文件夹比较页，编辑窗里也必须给出同一句话，否则同一个选择
                // 换个入口就得到两种结果。
                if !(self.text_probe)(&self.left) {
                    l = Some(PathProblem::NotText);
                }
                if !(self.text_probe)(&self.right) {
                    r = Some(PathProblem::NotText);
                }
            }
        }
        self.left_problem = l;
        self.right_problem = r;
    }

    /// 填一侧并当场校验。
    pub(crate) fn set_side(&mut self, fs: &dyn FileSystem, side: Side, path: &str) {
        match side {
            Side::Left => self.left = path.trim().to_string(),
            Side::Right => self.right = path.trim().to_string(),
        }
        self.refresh(fs);
    }

    /// 两侧都可用。**这是唯一的"能不能往下走"判据**，别在别处另写一套。
    ///
    /// `NotText` 不算拦路虎：它只是提醒"这文件看着不像文本"，用户可以坚持打开
    /// （老编码文件、被误判的二进制都属于这一类）。
    pub(crate) fn loaded(&self) -> bool {
        let blocks = |p: Option<PathProblem>| {
            matches!(
                p,
                Some(PathProblem::Empty | PathProblem::Missing | PathProblem::WrongKind)
            )
        };
        !blocks(self.left_problem) && !blocks(self.right_problem)
    }
}

/// 模块类型 → 存储里的会话类型。
pub(crate) fn kind2kind(kind: ModuleKind) -> pc_core::SessionKind {
    match kind {
        ModuleKind::Text => pc_core::SessionKind::Text,
        _ => pc_core::SessionKind::Folder,
    }
}

/// 存储里的会话类型 → 模块类型。
pub(crate) fn kind2module(kind: pc_core::SessionKind) -> ModuleKind {
    match kind {
        pc_core::SessionKind::Text => ModuleKind::Text,
        pc_core::SessionKind::Folder => ModuleKind::Folder,
    }
}

/// 自动生成会话名：**左侧路径的最后一段**，不带路径。
///
/// 规则在旧栈里特意纠正过：不是"左 ⇄ 右"，也不是整条路径。
/// 理由很实际——树上一行放不下路径，而"左 ⇄ 右"在一侧名字很长时看不出在比什么；
/// 用户选的第一样东西才是他心里的"这次比较"。
/// 左侧为空时才退到右侧（先选右边的情况确实存在）。
pub(crate) fn auto_name(left: &str, right: &str) -> String {
    let base = |p: &str| {
        p.trim_end_matches(['\\', '/'])
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let l = base(left);
    if !l.is_empty() {
        return l;
    }
    let r = base(right);
    if !r.is_empty() {
        return r;
    }
    String::new()
}

/// 会话名的清洗：用户编辑过的名字要过这一道。
///
/// 为什么要管：会话名会进标题栏、标签、树、`state.json`。带控制字符或路径分隔符的名字
/// 轻则把显示搞乱，重则在落盘/恢复时被当成结构的一部分（注入式 bug 的典型入口）。
///
/// 规则：
/// - 去掉控制字符与换行/制表；
/// - 去掉 Windows 文件名非法字符 `< > : " / \ | ? *`（会话名将来可能被当成文件名用）；
/// - 首尾空白去掉；中间连续空白压成一个；
/// - 超过 64 个字符截断（标签与标题都放不下更长的）；
/// - 清完是空的 → 交回自动生成的名字，**不许出现空标签**。
pub(crate) fn sanitize_name(raw: &str, left: &str, right: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_space = false;
    for ch in raw.chars() {
        let bad = ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*');
        if bad {
            continue;
        }
        if ch == ' ' {
            if last_space {
                continue;
            }
            last_space = true;
        } else {
            last_space = false;
        }
        out.push(ch);
        if out.chars().count() >= 64 {
            break;
        }
    }
    let trimmed = out.trim().to_string();
    if trimmed.is_empty() {
        auto_name(left, right)
    } else {
        trimmed
    }
}

impl Shell {
    /// 新建一个比较会话并立即进入它的页面。
    pub(crate) fn open_compare(&mut self, kind: ModuleKind, cx: &mut Context<Self>) {
        if kind == ModuleKind::Empty {
            return;
        }
        let (id, change) = self.sessions.push(kind);
        if let Some(change) = change {
            crate::apply_session_change(cx, &change);
        }
        let mut doc = CompareDoc::new(kind);
        // 新建会话的比较/过滤规则从**全局默认**起步（选项窗口「文件夹比较」页）。
        // 不从 `SessionRules::default()` 起步：那只是编译期常量，
        // 用户在选项里调过默认值就该按他的来。
        doc.rules = self.default_rules();
        self.docs.push((id, doc));
        // 进页面就等于离开主页：`viewing_home` 不清掉，新建完还是停在主页上。
        self.viewing_home = false;
        self.page = crate::Page::Home;
        cx.notify();
    }

    /// 关掉当前活动会话。关掉最后一个自然回主页（栈空 = 主页）。
    pub(crate) fn close_active_session(&mut self, cx: &mut Context<Self>) {
        if self.sessions.at_home() {
            return;
        }
        // **转给 `close_session`，不要自己再写一遍 pop + retain。**
        //
        // 两条路各写一份"关闭"的结果是：一边加了归档、另一边没有，而菜单里
        // 「关闭会话」走的正是这一条——归档功能看着做了，实际永远不触发（踩过）。
        let id = self.sessions.active();
        self.close_session(id, cx);
    }

    /// 新建会话的规则起点：全局默认配置 → `SessionRules`。
    ///
    /// 集中一处：新建文档、编辑窗"新建"预填、拖放/命令行进来，三处必须是同一份，
    /// 否则会出现"从菜单新建"和"拖进来"默认值不一样。
    pub(crate) fn default_rules(&self) -> pc_core::SessionRules {
        pc_core::SessionRules::from_settings(self.config.effective())
    }

    /// 当前活动会话的页面数据（可写）。
    pub(crate) fn active_doc_mut(&mut self) -> Option<&mut CompareDoc> {
        let id = self.sessions.active();
        self.docs
            .iter_mut()
            .find(|(sid, _)| *sid == id)
            .map(|(_, doc)| doc)
    }

    pub(crate) fn active_doc(&self) -> Option<&CompareDoc> {
        let id = self.sessions.active();
        self.docs
            .iter()
            .find(|(sid, _)| *sid == id)
            .map(|(_, doc)| doc)
    }

    /// 两侧都就绪时，把这条会话记进自动保存列表。
    ///
    /// 只在**就绪**时记：两侧都没填的会话记进去，等于在历史上留一堆打不开的空条目。
    /// 同一路径对再次比较 → `add_auto` 就地更新时间，不会攒重复。
    ///
    /// **已经在用户保存里的不再抄一份到自动保存**：两份的话树上同一条会话出现两次，
    /// 用户点哪个都"对"，而且他刚点过保存，看见历史里还在会以为保存没生效。
    pub(crate) fn remember_active(&mut self, now: i64) {
        let Some(doc) = self.active_doc() else {
            return;
        };
        if !doc.loaded() {
            return;
        }
        let kind = doc.kind;
        let name = auto_name(&doc.left, &doc.right);
        let (left, right) = (doc.left.clone(), doc.right.clone());
        if self.store.find_saved(kind2kind(kind), &left, &right).is_some() {
            return;
        }
        self.store.add_auto(SessionRecord {
            kind: if kind == ModuleKind::Text {
                pc_core::SessionKind::Text
            } else {
                pc_core::SessionKind::Folder
            },
            name,
            left,
            right,
            description: String::new(),
            created_at: now,
            rules: doc.rules.clone(),
        });
    }

    /// 此刻画的是不是比较页。
    ///
    /// **判定只写这一处**：渲染与 dump 都必须给出同一个答案，否则验收脚本说"进来了"
    /// 而屏幕上还是主页，那种分歧最难查。
    pub(crate) fn showing_compare(&self) -> bool {
        self.page == crate::Page::Home
            && !self.viewing_home
            && !self.sessions.at_home()
            // 栈里有会话但**没有页面数据**（S18 恢复出来的会话目前就是这样）：
            // 画不出比较页，就老实回主页。少了这一条，dump 说"在比较页"、
            // 屏幕上却是主页——两处判定分家，是最难查的那种不一致。
            && self.active_doc().is_some()
    }

    /// 此刻该用哪一套菜单（菜单按页各构一份，`04-界面与交互设计.md` §5.4）。
    ///
    /// 和 [`Self::showing_compare`] 一样**只写一处**：菜单栏、dump、将来的工具栏
    /// 都从这里取，免得一处说"这是文本页"、另一处按文件夹页排菜单。
    pub(crate) fn menu_page(&self) -> pc_core::command::MenuPage {
        use pc_core::command::MenuPage;
        if !self.showing_compare() {
            return MenuPage::Home;
        }
        match self.active_doc().map(|d| d.kind) {
            Some(ModuleKind::Text) => MenuPage::TextCompare,
            Some(ModuleKind::Folder) => MenuPage::FolderCompare,
            // `Empty` = 还没有页面数据；上面 `showing_compare` 已经要求有活动文档，
            // 这里只是穷尽——真走到这儿就按主页那套排，宁少不多。
            None | Some(ModuleKind::Empty) => MenuPage::Home,
        }
    }

    /// 诊断入口：直接用两条路径开一条会话（等价于"拖进来两个路径"）。
    pub(crate) fn diag_open_pair(&mut self, left: String, right: String, cx: &mut Context<Self>) {
        let kind = match (self.fs.is_dir(&left), self.fs.is_dir(&right)) {
            (Some(false), Some(false)) => ModuleKind::Text,
            // 目录对、或类型不明：都按文件夹比较开——诊断入口只求把页面打开，
            // 类型不对会由下面的校验如实报出来（`wrong_kind`），不会被吞掉。
            _ => ModuleKind::Folder,
        };
        self.open_or_activate(kind, left, right, cx);
    }

    /// 找**已打开**的同一条会话（类型 + 规范化路径，口径同 `session_store::same_session`）。
    fn find_open(&self, kind: ModuleKind, left: &str, right: &str) -> Option<pc_core::command::SessionId> {
        let norm = |p: &str| pc_core::session_store::norm_path(p);
        let (l, r) = (norm(left), norm(right));
        self.docs.iter().find_map(|(id, doc)| {
            (doc.kind == kind
                && norm(&doc.left).eq_ignore_ascii_case(&l)
                && norm(&doc.right).eq_ignore_ascii_case(&r))
            .then_some(*id)
        })
    }

    /// 同一路径对只开一个标签：已经开着就激活它，不再新建一条。
    ///
    /// 旧栈这条是硬判据（`MainForm.pas:3181`）：同一对目录开两个标签，
    /// 用户会以为在读两份不同的东西。
    pub(crate) fn open_or_activate(
        &mut self,
        kind: ModuleKind,
        left: String,
        right: String,
        cx: &mut Context<Self>,
    ) {
        self.open_or_activate_ruled(kind, left, right, None, cx);
    }

    /// 同 `open_or_activate`，但可以**带着规则**进来。
    ///
    /// 从历史条目打开一条会话时，它自己的规则要跟着上页面（不然界面上是默认值，
    /// 用户一改再一存，他当初设的规则就被默认值吃掉了）。
    pub(crate) fn open_or_activate_ruled(
        &mut self,
        kind: ModuleKind,
        left: String,
        right: String,
        rules: Option<pc_core::SessionRules>,
        cx: &mut Context<Self>,
    ) {
        let existing = self.find_open(kind, &left, &right);
        if let Some(id) = existing {
            self.activate_session(id, cx);
        } else {
            self.open_compare(kind, cx);
        }
        // 无论新建还是激活，都按当前磁盘重新校验一次（编辑期间盘可能变了）。
        let fs = self.fs.clone();
        if let Some(doc) = self.active_doc_mut() {
            doc.set_side(fs.as_ref(), Side::Left, &left);
            doc.set_side(fs.as_ref(), Side::Right, &right);
            if let Some(rules) = rules {
                doc.rules = rules;
            }
        }
        self.remember_active(pc_platform::clock::unix_now());
        // 会话进栈就记一行。放在**这一处**而不是每个入口各记一次：
        // 拖放、命令行、从历史打开、编辑窗确认，四条路最后都走这里，
        // 各记一次必然有的记有的漏（第一版就是只有"从历史打开"记了）。
        let key = if existing.is_some() {
            keys::LOG_OP_OPENED
        } else {
            keys::LOG_OP_CREATED
        };
        let line = self.i18n.t(key).to_string();
        self.log_op(line);
        cx.notify();
    }

    /// 打开会话编辑窗（模态、单例）。
    ///
    /// "单例"不是洁癖：两个编辑窗同时编辑同一条会话，就是两个工作副本各改一半，
    /// 后确定的覆盖先确定的。已经有窗口就把它提到前面来——**但类型必须跟着换**。
    pub(crate) fn open_session_editor(&mut self, kind: ModuleKind, cx: &mut Context<Self>) {
        // 预填一份"空会话"，但**规则取全局默认**——用户打开这一窗就该看到
        // 默认值（他不是被问"要不要填"，而是被给了一个可改的起点）。
        let prefill = crate::compare_edit::Prefill {
            name: String::new(),
            left: String::new(),
            right: String::new(),
            description: String::new(),
            rules: self.default_rules(),
            target: crate::compare_edit::EditTarget::New,
        };
        self.open_session_editor_with(kind, Some(prefill), cx);
    }

    /// 带预填地开编辑窗。`Some((左, 右, (哪份列表, 第几条)))` = 编辑已有会话。
    ///
    /// ⚠ 复用路径**必须连 `kind` 一起重设**：编辑窗是单例，开着"文件夹比较"窗时
    /// 点一条文本会话的「编辑」，只把它激活就等于弹错窗口（标题、选目录/选文件全错）。
    pub(crate) fn open_session_editor_with(
        &mut self,
        kind: ModuleKind,
        prefill: Option<crate::compare_edit::Prefill>,
        cx: &mut Context<Self>,
    ) {
        let title = crate::compare_edit::title_for(kind, &self.i18n);
        if let Some(handle) = self.edit_window {
            // 克隆一份给闭包：`update` 里拿走之后，下面"新建窗口"那条路还要用。
            let for_reset = prefill.clone();
            let reset = handle.update(cx, move |view, window, cx| {
                view.reset_to(kind, for_reset, window, cx);
                window.activate_window();
                cx.notify();
            });
            if reset.is_ok() {
                self.edit_kind = Some(kind);
                return;
            }
            // 窗口已经没了（用户直接关的，回调还没轮到）：句柄作废，往下新建。
            self.edit_window = None;
            self.edit_kind = None;
        }

        let shell = cx.entity().downgrade();
        let owner = self.main_hwnd;
        let fs = self.fs.clone();
        let theme = self.theme;
        let metrics = self.metrics;
        let ui_family = self.ui_family.clone();
        let content_family = self.content_family.clone();
        let content_size = self.content_size;
        let focus = cx.focus_handle();
        let tag = self.i18n.tag().to_string();

        // 尺寸按三页的内容给：规范页四行 + 比较页六行 + 过滤页六行，
        // 小到 330 高时比较页会被裁掉一半（规则页不是"确认一下"的地方，得看得全）。
        let bounds = WindowBounds::Windowed(Bounds::new(
            point(px(200.0), px(120.0)),
            size(px(780.0), px(600.0)),
        ));
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(bounds),
                titlebar: Some(TitlebarOptions {
                    title: Some(title.clone().into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                window.focus(&focus);
                // **系统级模态**：owner + 禁用主窗。这样"再点一次新建"也开不出第二个。
                pc_platform::modal::attach(owner, crate::hwnd_of(window));
                let (pack, _) = pc_core::lang::load(&tag, None);
                cx.new(|cx| {
                    crate::compare_edit::SessionEditWindow::new(
                        kind,
                        fs,
                        pack,
                        theme,
                        metrics,
                        ui_family,
                        content_family,
                        content_size,
                        focus,
                        shell,
                        cx,
                    )
                })
            },
        );
        if let Ok(handle) = opened {
            self.edit_window = Some(handle);
            self.edit_kind = Some(kind);
            // 新建出来的窗口也要预填（编辑已有会话、但刚才没有窗口的情况）。
            if let Some(p) = prefill {
                let _ = handle.update(cx, |view, window, cx| {
                    view.reset_to(kind, Some(p), window, cx);
                });
            }
        }
    }

    /// 同一身份的那条**自动保存**记录摘掉。
    ///
    /// 用户一旦把会话存进「用户保存」，它就不该继续待在「自动保存」里：
    /// 两份的话树上同一条会话出现两次，点哪个都"对"；更像的是，用户会以为
    /// "我点了保存，历史里那条还在，说明保存没生效"。
    ///
    /// 身份口径与 `SessionStore::same_session` 一致（类型 + 规范化路径，名字不参与）。
    pub(crate) fn drop_auto_of(&mut self, kind: ModuleKind, left: &str, right: &str) {
        if let Some(i) = self.store.find_auto(kind2kind(kind), left, right) {
            self.store.remove_auto(i);
        }
    }

    /// 「保存 / 保存并打开」：先写进**用户保存**列表，再按需要打开。
    ///
    /// 与「打开」的区别在归属：打开只进自动保存（历史），这里进用户保存——
    /// 用户明确说"这条我要留着"，就得放他指定的那一组。
    pub(crate) fn finish_session_edit_saved(
        &mut self,
        draft: SessionDraft,
        open: bool,
        cx: &mut Context<Self>,
    ) {
        let SessionDraft {
            kind,
            name,
            left,
            right,
            description,
            rules,
        } = draft;
        // 名字：用户填了就用用户的（过一遍清洗），没填回落成自动名。
        let name = sanitize_name(&name, &left, &right);
        self.store.add_saved(pc_core::SessionRecord {
            kind: kind2kind(kind),
            name,
            left: left.clone(),
            right: right.clone(),
            description,
            created_at: pc_platform::clock::unix_now(),
            rules: rules.clone(),
        });
        // 存进用户保存之后，自动保存里那条同身份的记录要摘掉（见 `drop_auto_of`）。
        self.drop_auto_of(kind, &left, &right);
        if open {
            self.open_or_activate_ruled(kind, left, right, Some(rules), cx);
        } else {
            // 只保存不打开：停在主页，但树里要立刻能看到这条。
            cx.notify();
        }
    }

    /// 在历史两份列表里按身份找一条记录（保存命令与 Ctrl+E 都要用）。
    ///
    /// 先找用户保存、再找自动保存：同一条会话被"保存"过之后就在用户保存里，
    /// 那时候用户点编辑，改的应该是他明确留过的那一条。
    pub(crate) fn find_record(
        &self,
        kind: ModuleKind,
        left: &str,
        right: &str,
    ) -> Option<(bool, usize)> {
        let want = kind2kind(kind);
        let norm = pc_core::session_store::norm_path;
        let hit = |list: &[pc_core::SessionRecord], saved: bool| {
            list.iter()
                .position(|r| {
                    r.kind == want
                        && norm(&r.left).eq_ignore_ascii_case(&norm(left))
                        && norm(&r.right).eq_ignore_ascii_case(&norm(right))
                })
                .map(|i| (saved, i))
        };
        hit(self.store.saved(), true).or_else(|| hit(self.store.auto(), false))
    }

    /// 「另存为」确定：**新增一条副本**（名字按 `copy_name` 加序号），原会话不动。
    ///
    /// 与「保存」的区别就在这一句：保存是把当前这条写进用户保存，
    /// 另存为是**多出一条**——用户要的是"这份配置再来一份"。
    pub(crate) fn finish_session_save_as(&mut self, draft: SessionDraft, cx: &mut Context<Self>) {
        let SessionDraft {
            kind,
            name,
            left,
            right,
            description,
            rules,
        } = draft;
        let base = sanitize_name(&name, &left, &right);
        // `copy_name` 只看"原名带不带序号"，不看**列表里已经有什么**：
        // 连点两次另存为会得到两个「x.txt（1）」。所以撞名就再递增一轮。
        let mut name = pc_core::session_store::copy_name(&base);
        while self.store.saved().iter().any(|r| r.name == name) {
            name = pc_core::session_store::copy_name(&name);
        }
        self.store.add_saved(pc_core::SessionRecord {
            kind: kind2kind(kind),
            name,
            left,
            right,
            description,
            created_at: pc_platform::clock::unix_now(),
            rules,
        });
        cx.notify();
    }

    /// 编辑一条**已有**会话：开同一个编辑窗，预填两侧，确定后写回记录。
    pub(crate) fn open_session_editor_for(
        &mut self,
        saved: bool,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let rec = if saved {
            self.store.saved().get(index).cloned()
        } else {
            self.store.auto().get(index).cloned()
        };
        let Some(rec) = rec else {
            return;
        };
        let kind = kind2module(rec.kind);
        // 类型取自**记录本身**（不是当前页面、也不是上一个编辑窗的类型）。
        self.open_session_editor_with(
            kind,
            Some(crate::compare_edit::Prefill {
                name: rec.name.clone(),
                left: rec.left.clone(),
                right: rec.right.clone(),
                description: rec.description.clone(),
                rules: rec.rules.clone(),
                target: crate::compare_edit::EditTarget::Existing(saved, index),
            }),
            cx,
        );
    }

    /// 编辑一条**已有**会话后确定：更新记录，按新两侧重算名字。
    ///
    /// `save_to_user` 只在一种情况下改变结局：**这条本来就住在自动保存里**
    /// （用户从历史里点开一条、改了改、再点「保存」）——那就把它**移到用户保存**，
    /// 自动保存里那条摘掉。不移的话用户点了保存，历史里那条还留着：
    /// 同一会话两份、点哪个都对，而且看起来像"保存没生效"。
    ///
    /// 已经在用户保存里的（`saved == true`）只更新原位；点「打开」而不点保存的
    /// （`save_to_user == false`）也照旧，改的还只是历史里那条。
    pub(crate) fn finish_session_edit_existing(
        &mut self,
        saved: bool,
        index: usize,
        draft: SessionDraft,
        save_to_user: bool,
        cx: &mut Context<Self>,
    ) {
        let SessionDraft {
            kind: draft_kind,
            name,
            left,
            right,
            description,
            rules,
        } = draft;
        // 旧记录必须先取出来：
        // 1. 类型只能信它（不能猜、也不能看当前页面）；
        // 2. **路径可能刚被改掉**，改完就找不到"正开着的那条"了。
        let old = if saved {
            self.store.saved().get(index).cloned()
        } else {
            self.store.auto().get(index).cloned()
        };
        let Some(old) = old else {
            return;
        };
        // 名字：用户在这一次编辑里填了就用他的；没填且路径也没动 → 沿用原名；
        // 没填但路径改了 → 按新路径重算（名字本来就是"左文件夹名"那种自动名）。
        let same_paths = pc_core::session_store::same_session(&old, old.kind, &left, &right);
        let trimmed = name.trim();
        let name = if trimmed.is_empty() {
            if same_paths {
                old.name.clone()
            } else {
                sanitize_name("", &left, &right)
            }
        } else {
            sanitize_name(trimmed, &left, &right)
        };
        // 类型只信记录本身（界面传上来的 kind 可能是复用窗口时的旧值）。
        let _ = draft_kind;
        let rec = pc_core::SessionRecord {
            kind: old.kind,
            name,
            left: left.clone(),
            right: right.clone(),
            description,
            created_at: pc_platform::clock::unix_now(),
            rules: rules.clone(),
        };
        match (saved, save_to_user) {
            // 用户保存的：改原位。
            (true, _) => {
                let _ = self.store.update_saved(index, rec);
            }
            // 自动保存的 + 点了保存：**换组**——摘掉自动那条，进用户保存。
            (false, true) => {
                let _ = self.store.remove_auto(index);
                // 新路径下可能还留着另一条自动记录（改路径改成了某条已有的历史）：
                // 一起摘掉，否则又是"存过了但历史里还在"。
                self.drop_auto_of(kind2module(old.kind), &left, &right);
                let gone = self.store.find_saved(old.kind, &left, &right);
                match gone {
                    Some(i) => {
                        let _ = self.store.update_saved(i, rec);
                    }
                    None => {
                        self.store.add_saved(rec);
                    }
                }
            }
            // 自动保存的 + 点了打开：仍然只是"用过一次"，重算身份。
            (false, false) => {
                let _ = self.store.remove_auto(index);
                self.store.add_auto(rec);
            }
        }
        // 这条会话如果正开着，页面跟着改（否则界面上还是旧路径）。
        // 按**旧路径**找：新路径下还没人开过。
        if let Some(id) = self.find_open(kind2module(old.kind), &old.left, &old.right) {
            let fs = self.fs.clone();
            if let Some((_, doc)) = self.docs.iter_mut().find(|(sid, _)| *sid == id) {
                doc.kind = kind2module(old.kind);
                doc.set_side(fs.as_ref(), Side::Left, &left);
                doc.set_side(fs.as_ref(), Side::Right, &right);
                // 规则跟着这条会话走：编辑器里改完，开着的页面也要换新的。
                doc.rules = rules;
            }
        }
        cx.notify();
    }

    /// 编辑窗点了「打开」：建会话、填两侧、进比较页。
    ///
    /// 走到这里说明编辑窗已经校验过两侧（不然「打开」是灰的），所以这里不再判一遍；
    /// 但仍然用 `set_side` 重新校验——**磁盘可能在编辑期间变了**（U 盘拔了）。
    pub(crate) fn finish_session_edit(&mut self, draft: SessionDraft, cx: &mut Context<Self>) {
        let SessionDraft {
            kind,
            left,
            right,
            rules,
            ..
        } = draft;
        self.open_or_activate_ruled(kind, left, right, Some(rules), cx);
    }

    /// 比较页的 dump。S17 的判据（`loaded` / `kind`）都从这里出。
    pub(crate) fn dump_compare(&self) -> serde_json::Value {
        let doc = self.active_doc();
        serde_json::json!({
            "showing": self.showing_compare(),
            "kind": doc.map(|d| d.kind.key()),
            "left": doc.map(|d| d.left.clone()),
            "right": doc.map(|d| d.right.clone()),
            "left_problem": doc.and_then(|d| d.left_problem).map(PathProblem::tag),
            "right_problem": doc.and_then(|d| d.right_problem).map(PathProblem::tag),
            "loaded": doc.map(|d| d.loaded()).unwrap_or(false),
            // 文本会话的规则。判"从历史打开带上了记录里的编码/阈值"用——
            // 只比 `left/right` 看不出规则有没有跟着上来。
            "text": doc.map(|d| serde_json::json!(d.rules.text)),
            "store": { "saved": self.store.saved_count(), "auto": self.store.auto_count() },
            // 会话编辑窗开着没有：判"新建先弹编辑窗"用（不泄漏窗内内容）。
            "edit_open": self.edit_window.is_some(),
            // 编辑窗是哪种类型：判"点文本会话弹的是文本编辑窗"用。
            "edit_kind": self.edit_kind.map(|k| k.key()),
        })
    }

    /// 比较页。
    pub(crate) fn compare_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let metrics = self.metrics;
        let small = theme.font_size(FontRole::Small);
        let body = theme.font_size(FontRole::Body);
        let gap = metrics.gap.value();
        let pad = metrics.cell_padding_x.value();

        let Some(doc) = self.active_doc() else {
            // 数据没了但栈还在：说明两处状态脱节。宁可回主页，也不画一张假页面。
            return self.home_page(cx);
        };

        let title = if doc.kind == ModuleKind::Text {
            keys::CMP_TITLE_TEXT
        } else {
            keys::CMP_TITLE_FOLDER
        };

        // 浏览按钮的处理各建一个：`cx.listener` 要 `&mut Context`，
        // 放进 `row` 闭包里调两次会撞借用。先建好，再按侧传进去。
        let browse = |side: Side| {
            cx.listener(
                move |this: &mut Shell,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    let kind = this
                        .active_doc()
                        .map(|d| d.kind)
                        .unwrap_or(ModuleKind::Folder);
                    // 系统对话框是**阻塞**的：这一帧会停在调用里直到用户选完。
                    // 这是刻意的——它本来就是模态交互，主窗此刻也不该接受输入。
                    let picked = if kind == ModuleKind::Text {
                        pc_platform::picker::pick_file(this.main_hwnd)
                    } else {
                        pc_platform::picker::pick_folder(this.main_hwnd)
                    };
                    if let Some(path) = picked {
                        let fs = this.fs.clone();
                        if let Some(doc) = this.active_doc_mut() {
                            doc.set_side(fs.as_ref(), side, &path);
                        }
                        this.remember_active(pc_platform::clock::unix_now());
                    }
                    cx.notify();
                },
            )
        };
        let left_browse = browse(Side::Left);
        let right_browse = browse(Side::Right);

        let hint = if doc.loaded() {
            keys::CMP_READY
        } else if doc.kind == ModuleKind::Text {
            keys::CMP_HINT_TEXT
        } else {
            keys::CMP_HINT_FOLDER
        };

        div()
            .flex_1()
            .w_full()
            .flex()
            .flex_col()
            // 标签栏：比较页不画会话树，标签就是"我现在在哪条会话"的唯一出口。
            .children(crate::Shell::tabs_panel(self, theme, metrics, cx))
            .child(
                // 地址栏：两行路径 + 标题。位置固定在顶部：
                // 它将来要能编辑（M6 的输入框），位置先定死。
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(gap / 2.0))
                    .px(px(pad * 2.5))
                    .py(px(gap))
                    .border_b_1()
                    .border_color(rgb(theme.color(Role::Divider)))
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(self.i18n.t(title).to_string()),
                    )
                    .child(side_row(self, theme, doc, Side::Left, left_browse))
                    .child(side_row(self, theme, doc, Side::Right, right_browse)),
            )
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(body))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(self.i18n.t(hint).to_string()),
            )
            // 日志面板在状态栏**上方**：状态栏是全局的，面板属于比较页。
            .child(self.log_panel(cx))
            .child(self.status_bar(theme, metrics))
            .into_any_element()
    }

    /// 比较页底部的「日志」面板：一行标题 + 展开后的最近几行。
    ///
    /// **只画最近 8 行、不滚动**：它回答的是"刚才那几步干了什么"；全量在归档文件里
    /// （会话关掉时写进 `LogsOfDeletedSession/`）。加滚动条要再租一个 `ScrollHandle`，
    /// 而真需要翻全量的人，要的其实不是滚动条，是一份能带走的文件。
    pub(crate) fn log_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let metrics = self.metrics;
        let small = theme.font_size(FontRole::Small);
        let row_h = metrics.row_height.value();
        let gap = metrics.gap.value();
        let pad = metrics.cell_padding_x.value();

        // 画最近 **200** 行：5 行不滚是"看一眼"，200 行能滚才是"翻一翻"。
        // 不画全部（上限 5000）：五万个元素一次塞给 gpui 会卡，而真要翻到三天前，
        // 用户该开的是归档文件，不是在这儿往上拖。
        let rows: Vec<(String, String)> = self
            .active_doc()
            .map(|d| {
                d.log
                    .tail(200)
                    .into_iter()
                    .map(|(s, t)| (s.to_string(), t.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let total = self.active_doc().map(|d| d.log.len()).unwrap_or(0);

        let toggle = cx.listener(
            |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                this.log_panel_open = !this.log_panel_open;
                cx.notify();
            },
        );

        let head = div()
            .id("log-panel-head")
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(gap / 2.0))
            .px(px(pad * 2.5))
            .h(px(row_h))
            .text_size(px(small))
            .text_color(rgb(theme.color(Role::TextSecondary)))
            .child(div().child(self.i18n.t(keys::LOG_PANEL_TITLE).to_string()))
            .child(
                div()
                    .text_color(rgb(theme.color(Role::TextDisabled)))
                    .child(format!("({total})")),
            )
            .on_mouse_down(MouseButton::Left, toggle);

        // 视口最多 6 行：**高度用算出来的 `h()`，不是 `max_h()`**。
        //
        // `max_h` 在这条链上不生效：容器会被内容撑到 897px，gpui 于是认为
        // "没有溢出"，`max_offset` 变成 0，滚动条画满整条轨道却拖不动（实测）。
        // 用确定高度就没有这个问题——内容少时取内容高，多了封顶 6 行。
        let line_h = row_h;
        let view_h = line_h * 6.0 + 2.0 * 5.0;
        // 内容高先算出来：高度要它，滚动条的 thumb 长度也要它。
        let content_h =
            rows.len() as f32 * line_h + rows.len().saturating_sub(1) as f32 * 2.0 + gap / 2.0;
        let box_h = content_h.min(view_h);

        let mut list = div()
            // `id` 不是装饰：`overflow_y_scroll` / `track_scroll` 都在
            // `StatefulInteractiveElement` 上，没有 id 就只是个普通 div。
            .id("log-panel-body")
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .px(px(pad * 2.5))
            .pb(px(gap / 2.0))
            .h(px(box_h))
            .overflow_y_scroll()
            // 每行都是**直接子元素**：`track_scroll` 记的就是直接子项的位置，
            // 套一层容器就量不出内容高，滚动条会永远不出现。
            .track_scroll(&self.log_scroll);
        if rows.is_empty() {
            list = list.child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextDisabled)))
                    .child(self.i18n.t(keys::LOG_PANEL_EMPTY).to_string()),
            );
        } else {
            for (stamp, text) in &rows {
                list = list.child(
                    div()
                        // **不许压缩**：flex_col 的子项默认 flex_shrink: 1，
                        // 31 行会被压进 172px 的视口，实际内容高只剩视口那么点，
                        // gpui 据此算出 max_offset 约等于 0 —— 滚动条画满整条轨道却拖不动。
                        .flex_none()
                        .flex()
                        .flex_row()
                        .h(px(line_h))
                        .gap(px(gap))
                        .text_size(px(small))
                        .child(
                            div()
                                .flex_none()
                                .text_color(rgb(theme.color(Role::TextDisabled)))
                                .child(stamp.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(text.clone()),
                        ),
                );
            }
        }

        // 自绘滚动条：**需要时才出现**（没溢出 `v_scroll_bar` 返回 `None`）。
        // 滚动条的内容高用上面算好的 `content_h`（不要再量一遍：
        // 量出来的值受首帧布局影响，会让滑块长短一跳一跳，实测差一倍）。
        let bar = crate::scroll::v_scroll_bar(
            &self.log_scroll,
            content_h,
            theme,
            small,
            &self.log_bar_drag,
            cx.entity().entity_id(),
        );

        let body = div().w_full().flex().flex_row().child(list).children(bar);

        div()
            .w_full()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(rgb(theme.color(Role::Divider)))
            .child(head)
            .children(if self.log_panel_open { Some(body) } else { None })
            .into_any_element()
    }
}


/// 地址栏的一行：`左/右` + 路径 +（问题）+（浏览…）。
///
/// 做成自由函数而不是闭包：两侧各要一个 `cx.listener`，闭包里建两次会撞借用，
/// 而自由函数可以对每次调用各自泛型化（`impl Fn` 参数）。
fn side_row(
    shell: &Shell,
    theme: Theme,
    doc: &CompareDoc,
    side: Side,
    on_browse: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let small = theme.font_size(FontRole::Small);
    let gap = shell.metrics.gap.value();

    let (label_key, path, problem) = match side {
        Side::Left => (keys::HOME_LEFT, &doc.left, doc.left_problem),
        Side::Right => (keys::HOME_RIGHT, &doc.right, doc.right_problem),
    };
    let shown = if path.is_empty() {
        shell.i18n.t(keys::CMP_NO_PATH).to_string()
    } else {
        path.clone()
    };
    let (path_color, note) = match problem {
        None => (Role::TextPrimary, None),
        Some(PathProblem::Empty) => (Role::TextDisabled, None),
        Some(p) => (
            Role::Danger,
            Some(shell.i18n.t(p.key(doc.kind)).to_string()),
        ),
    };

    let mut line = div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(gap))
        .child(
            div()
                .w(px(small * 2.0))
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextSecondary)))
                .child(shell.i18n.t(label_key).to_string()),
        )
        .child(
            div()
                .flex_1()
                .overflow_hidden()
                // 路径用内容字体：它是"数据"，不是界面文案。
                .font_family(shell.content_family.clone())
                .text_size(px(shell.content_size))
                .text_color(rgb(theme.color(path_color)))
                .child(shown),
        );
    if let Some(note) = note {
        line = line.child(
            div()
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::Danger)))
                .child(note),
        );
    }
    line.child(
        // 浏览按钮：拖放照顾"手边有窗口"的人，这个按钮照顾"从我的电脑一层层点进去"的人。
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(rgb(theme.color(Role::Surface)))
            .border_1()
            .border_color(rgb(theme.color(Role::Border)))
            .text_size(px(small))
            .text_color(rgb(theme.color(Role::Accent)))
            .child(shell.i18n.t(keys::CMP_BROWSE).to_string())
            .on_mouse_down(MouseButton::Left, on_browse),
    )
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{auto_name, sanitize_name, CompareDoc, PathProblem, Side};
    use pc_core::command::ModuleKind;
    use pc_core::integration::FileSystem;

    /// 假文件系统：`d:` 前缀是目录，`f:` 前缀是文件，其余不存在。
    struct FakeFs;

    impl FileSystem for FakeFs {
        fn impl_name(&self) -> &'static str {
            "fake"
        }
        fn exists(&self, path: &str) -> bool {
            path.starts_with("d:") || path.starts_with("f:")
        }
        fn size(&self, path: &str) -> Option<u64> {
            path.starts_with("f:").then_some(10)
        }
        fn list_names(&self, _path: &str) -> Vec<String> {
            Vec::new()
        }
    }

    #[test]
    fn empty_path_is_not_an_error_but_blocks_loading() {
        let doc = CompareDoc::new(ModuleKind::Folder);
        assert_eq!(doc.left_problem, Some(PathProblem::Empty));
        assert!(!doc.loaded(), "两侧都空不能算就绪");
    }

    #[test]
    fn missing_path_reports_missing() {
        let fs = FakeFs;
        // 假文件系统只认 `d:` / `f:` 前缀，别的一律"不存在"。
        assert_eq!(
            CompareDoc::side_problem(&fs, "gone"),
            Some(PathProblem::Missing)
        );
        assert_eq!(
            CompareDoc::side_problem(&fs, "x:nothing"),
            Some(PathProblem::Missing)
        );
    }

    #[test]
    fn folder_page_accepts_two_files_but_not_a_mixed_pair() {
        // 四态里的第二态：两个文件（有一个不能当文本）也要能用文件夹比较页。
        let fs = FakeFs;
        let mut doc = CompareDoc::new(ModuleKind::Folder);
        doc.set_side(&fs, Side::Left, "f:a.bin");
        doc.set_side(&fs, Side::Right, "f:b.bin");
        assert!(doc.loaded(), "两个文件在文件夹页上应当可用");

        // 一目录一文件：说不清比什么，两侧都标出来。
        doc.set_side(&fs, Side::Right, "d:b");
        assert_eq!(doc.left_problem, Some(PathProblem::WrongKind));
        assert_eq!(doc.right_problem, Some(PathProblem::WrongKind));
    }

    /// 文本比较选了一个不像文本的文件：**红字提示，但照样能打开**。
    ///
    /// 与启动落点同一份判据（那儿是"两个二进制文件 → 文件夹比较页"）：
    /// 同一个文件换个入口进来，不能让用户得到两种相反的结论。
    #[test]
    fn text_page_warns_but_does_not_block_on_binary() {
        let mut doc = CompareDoc::new(ModuleKind::Text);
        // 假探针：只有 `.txt` 算文本，免得为了这句红字去磁盘上造文件。
        doc.text_probe = |p: &str| p.ends_with(".txt");

        doc.set_side(&FakeFs, Side::Left, "f:a.txt");
        doc.set_side(&FakeFs, Side::Right, "f:b.exe");
        assert_eq!(doc.left_problem, None, "文本文件不该被标");
        assert_eq!(
            doc.right_problem,
            Some(PathProblem::NotText),
            "二进制文件要标出来"
        );
        assert!(doc.loaded(), "只是提醒，不该拦住用户");
        assert_eq!(PathProblem::NotText.tag(), "not_text");

        // 两侧都不是文本 → 两侧都标。
        doc.set_side(&FakeFs, Side::Left, "f:c.exe");
        assert_eq!(doc.left_problem, Some(PathProblem::NotText));
    }

    #[test]
    fn text_page_requires_two_files() {
        let fs = FakeFs;
        let mut doc = CompareDoc::new(ModuleKind::Text);
        doc.set_side(&fs, Side::Left, "f:a.txt");
        doc.set_side(&fs, Side::Right, "f:b.txt");
        assert!(doc.loaded());
        // 文本页上给目录就是不合法。
        doc.set_side(&fs, Side::Right, "d:b");
        assert_eq!(doc.right_problem, Some(PathProblem::WrongKind));
    }

    #[test]
    fn both_sides_ready_means_loaded() {
        let fs = FakeFs;
        let mut doc = CompareDoc::new(ModuleKind::Folder);
        doc.set_side(&fs, Side::Left, "d:left");
        assert!(!doc.loaded(), "只填一侧还不能载入");
        doc.set_side(&fs, Side::Right, "d:right");
        assert!(doc.loaded());
    }

    #[test]
    fn side_paths_are_trimmed() {
        let fs = FakeFs;
        let mut doc = CompareDoc::new(ModuleKind::Folder);
        doc.set_side(&fs, Side::Left, "  d:left  ");
        assert_eq!(doc.left, "d:left");
    }

    #[test]
    fn default_name_is_the_left_folder_only() {
        // 旧栈特意纠正过：名字取**左侧最后一段**，不是"左 ⇄ 右"。
        assert_eq!(auto_name(r"D://work//Tools", r"E://backup//Other"), "Tools");
        assert_eq!(auto_name(r"D://a//b//", r"E://c"), "b");
        // 左侧还没选时退到右侧；两侧都空就空着（界面回退成类型名）。
        assert_eq!(auto_name("", r"E://c"), "c");
        assert_eq!(auto_name("", ""), "");
    }

    #[test]
    fn sanitize_strips_control_and_path_characters() {
        assert_eq!(sanitize_name("a\u{0}b", "d:/x", "d:/y"), "ab");
        assert_eq!(sanitize_name("  a/b:c*?  ", "d:/x", "d:/y"), "abc");
        assert_eq!(sanitize_name("a   b", "d:/x", "d:/y"), "a b");
    }

    #[test]
    fn sanitize_falls_back_when_everything_is_stripped() {
        // 全被清掉时**不许留空标签**：回落到自动名。
        assert_eq!(sanitize_name("///", "d:/left", "d:/right"), "left");
    }
}
