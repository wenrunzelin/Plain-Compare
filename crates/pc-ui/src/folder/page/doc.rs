//! **比较页数据模型**（自 compare.rs/model.rs 拆出，E7）：`Side`/`PathProblem`/`CompareDoc`/
//! `PendingRestore`/`SessionDraft`、会话记录拼装与存活/基线辅助。行为不变。

use super::*;


/// 比较的哪一侧。地址栏两行、拖放填哪边，都按它区分。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Left,
    Right,
}

impl Side {
    /// 内部侧别编号：0 = 第 0 栏、1 = 第 1 栏（视图模型按它认侧）。
    pub(crate) fn idx(self) -> usize {
        match self {
            Side::Left => 0,
            Side::Right => 1,
        }
    }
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
    /// 文本比较一侧文件**超过单侧上限 128 MB**（`pc_core::text_rules::TEXT_LOAD_MAX_BYTES`）。
    ///
    /// PlainCompare 文本比较页只有整篇一条路（无分块），超限不读盘、不比，直接拒绝：
    /// 打开前在这里拦（页面一句话），文件门面 `FileManager` 同守（重载/绕过界面）。
    /// **阻断**——与 `NotText` 不同，它是真的打不开（卡死/占满内存），不是"看着不像"。
    TooLarge,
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
            Self::TooLarge => keys::CMP_PROBLEM_TOO_LARGE,
        }
    }

    /// dump 用的短标签（不带界面语言，脚本据此断言）。
    pub(crate) const fn tag(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Missing => "missing",
            Self::WrongKind => "wrong_kind",
            Self::NotText => "not_text",
            Self::TooLarge => "too_large",
        }
    }
}

/// 一条比较会话的页面数据。
///
/// 一开始两侧都是空的（`Empty`），所以 `loaded()` 恒为假——页面显示"把两个文件夹
/// 拖进来"，而不是一张空表。拖放或以后的文件对话框填进来之后才可能就绪。
// 不再 `derive(Clone, Debug)`：会话里现在挂着编辑运行体（`TextPanes`），
// 其中的 `Subscription` 是 `FnOnce` 盒、**不可克隆**——克隆一份会话本来也没有意义
// （两栏编辑器不能有两份）。真要打印，用 `dump_state` 那条路。
pub(crate) struct CompareDoc {
    /// **待落的行地址 `y-z`**（2026-12-10）：打开时只登记，等**首帧布局之后**
    /// 再落一次。直接在打开里铺会被首帧布局重置回 0（实测 24 MB 文件落点变第 1 行，
    /// 小文件因为布局同步完成才看不出问题）。
    pub(in crate::folder) kind: ModuleKind,
    /// 两边的路径，按**名字 0 / 1**（数据侧身份，与屏幕左右无关）。
    ///
    /// 用户看得见的是"屏幕上左边显示的那一条"，那是 `shown` 管的事；这里只管
    /// "名字 0 是哪一份文件"。文件夹比较页从不交换，所以那边两者恰好重合。
    pub(in crate::folder) path0: String,
    pub(in crate::folder) path1: String,
    /// 这一侧的路径有没有问题（打不开 / 空 / 类型不对）。按名字记，不按位置。
    pub(in crate::folder) problem0: Option<PathProblem>,
    pub(in crate::folder) problem1: Option<PathProblem>,
    /// **单文件比较会话**：两侧根都是文件（04-§9.6 的「合成行」）。
    ///
    /// 这种会话里根**就是文件本身**，绝对路径不能再用"根 + 相对路径"拼——
    /// 那会拼成 `a.txt\a.txt`（旧栈实测表现为精确比较三行都"无法计算"）。
    /// 一律走 [`Self::side_abs`]。
    pub(in crate::folder) single_file: bool,
    /// 后台路径校验在途（UI 模式）：为真时 `loaded()` 为假（校验结果未回，不能开扫/开文本页）。
    pub(in crate::folder) probing: bool,
    /// 路径校验代次：每次发起 +1；完成时核对，过期结果丢弃。
    pub(in crate::folder) validate_gen: u64,
    /// 文件夹会话自己的控制器（每会话 1 个；文本会话恒为 `None`）。
    pub(in crate::folder) folder: Option<crate::folder::controller::FolderController>,
    /// 后台会话被编辑窗改了规则/路径，激活时需要按新规则重建（不动活动会话）。
    pub(in crate::folder) pending_rebuild: bool,
    /// 判断"这个文件能不能当文本"的探针。
    ///
    /// 做成字段而不是直接调：判据要能在单测里跑，而真探针要读磁盘——
    /// 测试里换成假函数，就不用为了验一句红字去造真文件。
    /// 生产代码一律用 `pc_platform::text_probe::looks_like_text`（与启动落点同一份）。
    pub(in crate::folder) text_probe: fn(&str) -> bool,
    /// 表格的行（视图模型）。由**树展平**得来，不是原始比较结果。
    ///
    /// 用 `Rc` 包着：`uniform_list` 的构建闭包要求 `'static`，按引用借进去活不够长。
    /// `Rc::clone` 是加一个计数，不复制行——十万行复制一次就白省了。
    /// 每会话视图模型（V-01：行表/选中/展开/过滤/查找现场/恢复快照/改名现场）。
    pub(in crate::folder) view: crate::folder::view::FolderView,
    /// 每会话页级宿主（P-05：行内改名输入框实体与焦点两帧状态）。
    pub(in crate::folder) chrome: crate::folder::chrome::FolderChrome,
    /// 建好的树。`None` = 还没建（空会话、或两侧不成立）。
    ///
    /// **树只在"路径或规则变了"时重建**；展开折叠只重算 `rows`（`flatten` 一遍），
    /// 不重读磁盘——否则点一下 `±` 就要把十万个文件重扫一次。
    pub(in crate::folder) tree: crate::folder::tree::FolderTree,
    /// 文本页每会话状态（V-07 / TS-01：view/filter/rules/log；文件夹会话不用）。
    pub(in crate::folder) text: crate::text::state::TextState,
    /// 地址栏左右两个输入框（`[左, 右]`）。**懒建**：输入框要主题、字体、字号，
    /// 而 `CompareDoc::new` 拿不到这些——在 `open_compare` 里建（那里有 `cx`）。
    pub(in crate::folder) addr_inputs: [Option<Entity<crate::TextField>>; 2],
    /// 工具栏藏起来了（「视图 → 工具栏」，按会话记住）。
    ///
    /// 藏的是**整行**（不是压成 0 高）：地址栏与表格要跟着上移，
    /// 留一条空白带等于"藏了个寂寞"。
    pub(in crate::folder) toolbar_hidden: bool,
}

impl std::ops::Deref for CompareDoc {
    type Target = crate::folder::view::FolderView;
    fn deref(&self) -> &Self::Target {
        &self.view
    }
}

pub(crate) use crate::folder::view::{PathRoots, PendingRestore, RestoreCause};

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
    pick(&doc.path0)
        .or_else(|| pick(&doc.path1))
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
    /// 文档页门面：保存当前会话所需的元数据（控制器/操作构建记录用）。
    pub(crate) fn save_meta(&self) -> crate::folder::controller::SessionMeta {
        self.session_meta()
    }

    /// 文档页门面：分离前的页内准备（现状无额外动作；入口留控制器调用）。
    pub(crate) fn prepare_detach(&mut self) {}

    /// 文档页门面：释放本页持有的跨页资源引用（文件夹页的条目剪贴板计数）。
    ///
    /// 分离时文档仍继续存在，只还引用、不做页内清理；关闭时由 [`Self::session_teardown`] 调用。
    /// 会话控制器不再按 `kind` 分支去动剪贴板（FND-06）。
    pub(crate) fn release_clip_ref(&self, shell: &mut Shell) {
        if self.kind == pc_core::command::ModuleKind::Folder {
            shell.clip.release();
        }
    }

    /// 文档页门面：关闭清理一次完成（控制器在 `host.take` 之后调用）。
    ///
    /// 页内自洽：取消在途作业、作废未提交行内改名、关闭本会话操作弹窗、释放页控制器、
    /// 归还本页持有的剪贴板引用。关闭日志与归档、跨页槽由控制器在调用前后完成。
    pub(crate) fn session_teardown(&mut self, shell: &mut Shell, cx: &mut Context<Shell>) {
        self.release_clip_ref(shell);
        self.cancel_work();
        self.chrome.rename_edit = None;
        self.view.inline_rename = None;
        if let Some(h) = self.chrome.windows.copy.take() {
            cx.defer(move |app| {
                let _ = h.update(app, |_v, w, _| w.remove_window());
            });
        }
        if let Some(h) = self.chrome.windows.align.take() {
            cx.defer(move |app| {
                let _ = h.update(app, |_v, w, _| w.remove_window());
            });
        }
        if let Some(h) = self.chrome.windows.exact.take() {
            cx.defer(move |app| {
                let _ = h.update(app, |_v, w, _| w.remove_window());
            });
        }
        if let Some(ctrl) = self.folder_controller_mut() {
            ctrl.close();
        }
    }

    /// 窗口的**度量**——单位是**对齐行**：两侧对齐的算一行，不是两侧相加。
    ///
    /// 三个概念必须分开（2026-11-27 搭档纠正过一次）：
    /// - **槽位**（`slots_*`）：两栏行表在窗口内的行数，**含缺行占位**。
    ///   三处等长是不变式，所以 `slots_active == slots_passive == rows`——**强制关系**。
    /// - **有内容**（`present_*`）：真正有字的行数，可以不等（缺行那一侧少）。
    /// - **格**（`both` / `one_side`）：两侧都有的格 + 只有一侧的格 = `rows`。
    ///
    /// 把 `present_*` 当"窗口两侧行数"报出来，看起来就像"两侧不等"——那是口径错位，
    /// 不是窗口错。
    pub(crate) fn new(kind: ModuleKind) -> Self {
        Self {
            kind,
            path0: String::new(),
            path1: String::new(),
            problem0: Some(PathProblem::Empty),
            problem1: Some(PathProblem::Empty),
            single_file: false,
            probing: false,
            validate_gen: 0,
            folder: (kind == ModuleKind::Folder).then(|| {
                crate::folder::controller::FolderController::new(
                    pc_core::SessionRules::default(),
                )
            }),
            pending_rebuild: false,
            text_probe: pc_platform::text_probe::looks_like_text,
            view: crate::folder::view::FolderView::new(),
            chrome: crate::folder::chrome::FolderChrome::new(),
            tree: crate::folder::tree::FolderTree::new(),
            text: crate::text::state::TextState::new(),
            addr_inputs: [None, None],
            toolbar_hidden: false,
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
    pub(crate) fn refresh(&mut self, fs: &dyn FileSystem) {
        // C-09：文件夹会话经控制器驱动门面；文本会话保留原分支（迁移延后）。
        if let Some((ctrl, mut d)) = self.drive_split() {
            ctrl.refresh_problems(fs, &mut d);
            return;
        }
        let (l, r) = Self::problems_of(
            fs,
            self.kind,
            &self.path0,
            &self.path1,
            self.text_probe,
        );
        self.problem0 = l;
        self.problem1 = r;
        // 单文件比较会话：文件夹比较页 + 两侧都不是目录。
        self.single_file = self.kind == ModuleKind::Folder
            && fs.is_dir(&self.path0) == Some(false)
            && fs.is_dir(&self.path1) == Some(false);
    }

    /// 这一侧某一行的**绝对路径**。
    ///
    /// 单文件会话里根就是文件，直接用根；其余情况才是"根 + 相对路径"。
    /// 所有"要拿盘上路径"的地方都该走这里，不要自己拼
    /// （拼错的表现是路径里出现 `a.txt\a.txt`，而功能只是"点了没反应"）。
    pub(crate) fn side_abs(&self, right: bool, rel: &str) -> String {
        self.ctx_roots().abs(right, rel)
    }

    /// 目标解析用的根信息（M5：路径拼接口径与 `side_abs` 同源，视图只拿只读副本）。
    pub(crate) fn ctx_roots(&self) -> PathRoots<'_> {
        PathRoots {
            path0: &self.path0,
            path1: &self.path1,
            single_file: self.single_file,
        }
    }

    /// 纯函数版：给定两侧路径，算出各自的问题。**不写回、不重扫**。
    ///
    /// `refresh`（真落盘之后复核）与 [`Self::problem_if_side_were`]（提交前试算）
    /// 共用这一份。两处各写一套的下场是"试算说能过、真提交又说不能"——
    /// 用户按了回车没反应，还找不到原因。
    pub(crate) fn problems_of(
        fs: &dyn FileSystem,
        kind: ModuleKind,
        left: &str,
        right: &str,
        text_probe: fn(&str) -> bool,
    ) -> (Option<PathProblem>, Option<PathProblem>) {
        let mut l = Self::side_problem(fs, left);
        let mut r = Self::side_problem(fs, right);
        if l.is_none() && r.is_none() {
            let dl = fs.is_dir(left);
            let dr = fs.is_dir(right);
            let mismatch = if kind == ModuleKind::Text {
                // 文本：两侧都必须是文件。
                dl != Some(false) || dr != Some(false)
            } else {
                // 文件夹：两侧同类型即可（目录对、文件对都行）。
                dl != dr
            };
            if mismatch {
                l = Some(PathProblem::WrongKind);
                r = Some(PathProblem::WrongKind);
            } else if kind == ModuleKind::Text {
                // 先看大小：PlainCompare 文本比较页只有整篇一条路，单侧超过上限（128 MB）
                // 直接拒绝比较（不读盘、不建文本页）。上限与文件门面 `FileManager` 同源
                // （`TEXT_LOAD_MAX_BYTES`），两边判出来必须是同一个结论；`== 上限`仍可比较。
                let limit = pc_core::text_rules::TEXT_LOAD_MAX_BYTES;
                let over = |path: &str| fs.size(path).is_some_and(|n| n > limit);
                if over(left) {
                    l = Some(PathProblem::TooLarge);
                }
                if over(right) {
                    r = Some(PathProblem::TooLarge);
                }
                // 两侧都是文件，再问一句"能不能当文本"（已经超限的一侧不再探：
                // 它缺的是一张票不是文本判定，别把 TooLarge 盖成 NotText）。
                // 判据与启动落点同一份（`text_probe`）：启动时两个 .exe 会被送去
                // 文件夹比较页，编辑窗里也必须给出同一句话，否则同一个选择
                // 换个入口就得到两种结果。
                if l.is_none() && !text_probe(left) {
                    l = Some(PathProblem::NotText);
                }
                if r.is_none() && !text_probe(right) {
                    r = Some(PathProblem::NotText);
                }
            }
        }
        (l, r)
    }

    /// 试算：把 `side` 换成 `path` 之后，这一侧会有什么问题。
    ///
    /// 地址栏回车**先走这一步**：不合法就弹提示、不落盘（2026-11-07 搭档定的
    /// 方案一）。以前是"先落盘再报错"，错误句子还挤在输入框里，长路径一糊就
    /// 看不清了——试算把错误挡在提交之前，框里只留用户自己打的字。
    pub(crate) fn problem_if_side_were(
        &self,
        fs: &dyn FileSystem,
        side: Side,
        path: &str,
    ) -> Option<PathProblem> {
        let (l, r) = match side {
            Side::Left => (path, self.path1.as_str()),
            Side::Right => (self.path0.as_str(), path),
        };
        let (pl, pr) = Self::problems_of(fs, self.kind, l, r, self.text_probe);
        match side {
            Side::Left => pl,
            Side::Right => pr,
        }
    }

    /// 填一侧并当场校验。
    pub(crate) fn set_side(&mut self, fs: &dyn FileSystem, side: Side, path: &str) {
        if let Some((ctrl, mut d)) = self.drive_split() {
            ctrl.set_side(fs, &mut d, side, path);
            return;
        }
        match side {
            Side::Left => self.path0 = path.trim().to_string(),
            Side::Right => self.path1 = path.trim().to_string(),
        }
        self.refresh(fs);
        // 建树不在这里做：它要放到后台线程（十万行在主线程会冻住界面），
        // 而"后台"要 `Context`。调用方紧跟一句 `Shell::start_scan`。
        // 这里只把旧的树作废，免得界面上还挂着上一对路径的内容。
        self.tree.clear();
        self.view.counts = pc_core::Counts::default();
        self.view.rows = std::sync::Arc::new(Vec::new());
        // 换了路径 = 换了一对文件，历史对比从头开始。
        self.tree.reset_history();
        self.view.first_sel_done = false;
    }

    /// 交换左右两侧（工具栏「交换」与地址栏 ⇄ 都走这里）。
    ///
    /// 三件事都得做，少一件就是"看着换了、其实是旧的"：
    /// 1. 路径互换；
    /// 2. 两侧问题**一起换**（不能重算一遍就完事：一目录一文件的错误状态是
    ///    两侧共同的结论，重算会把它算成另一侧"没问题"）；
    /// 3. 旧树作废（行集是上一对路径的，留着等于把 A 的结果挂在 B 的标题下）。
    pub(crate) fn swap(&mut self, fs: &dyn FileSystem) {
        if let Some((ctrl, mut d)) = self.drive_split() {
            ctrl.swap_sides(fs, &mut d);
            return;
        }
        std::mem::swap(&mut self.path0, &mut self.path1);
        std::mem::swap(&mut self.problem0, &mut self.problem1);
        // 换完再复核一次：文本页的"像不像文本"是逐侧的结论，必须跟着路径走。
        self.refresh(fs);
        self.tree.clear();
        self.view.counts = pc_core::Counts::default();
        self.tree.skipped_files = 0;
        self.tree.skipped_dirs = 0;
        self.view.rows = std::sync::Arc::new(Vec::new());
        // 左右互换后"这一侧被改过"的语义整体反了，历史作废。
        self.tree.reset_history();
        self.view.first_sel_done = false;
    }

    /// 两侧都可用。**这是唯一的"能不能往下走"判据**，别在别处另写一套。
    ///
    /// `NotText` 不算拦路虎：它只是提醒"这文件看着不像文本"，用户可以坚持打开
    /// （老编码文件、被误判的二进制都属于这一类）；`TooLarge` 是拦路虎——超 128 MB
    /// 的文本整篇载入不了，不打开。
    pub(crate) fn loaded(&self) -> bool {
        let blocks = |p: Option<PathProblem>| {
            matches!(
                p,
                Some(
                    PathProblem::Empty
                        | PathProblem::Missing
                        | PathProblem::WrongKind
                        | PathProblem::TooLarge
                )
            )
        };
        !self.probing && !blocks(self.problem0) && !blocks(self.problem1)
    }

    /// 后台校验（纯计算，可在后台线程跑）：两侧问题 + 是否单文件会话。
    pub(crate) fn compute_validation(
        fs: &dyn FileSystem,
        kind: ModuleKind,
        left: &str,
        right: &str,
        text_probe: fn(&str) -> bool,
    ) -> (Option<PathProblem>, Option<PathProblem>, bool) {
        let (p0, p1) = Self::problems_of(fs, kind, left, right, text_probe);
        let single_file = kind == ModuleKind::Folder
            && fs.is_dir(left) == Some(false)
            && fs.is_dir(right) == Some(false);
        (p0, p1, single_file)
    }

    /// 主线程：装回后台校验结果。
    pub(crate) fn apply_validation(
        &mut self,
        p0: Option<PathProblem>,
        p1: Option<PathProblem>,
        single_file: bool,
    ) {
        self.problem0 = p0;
        self.problem1 = p1;
        self.single_file = single_file;
        self.probing = false;
    }

    /// 只设路径并清场（**不碰磁盘**）：校验交后台 `compute_validation` → `apply_validation`。
    /// 文件夹会话经驱动字段（与原 `set_sides` 同一套清场动作）。
    pub(crate) fn set_sides_raw(&mut self, left: &str, right: &str) {
        if let Some((_ctrl, mut d)) = self.drive_split() {
            *d.path0 = left.trim().to_string();
            *d.path1 = right.trim().to_string();
            *d.problem0 = None;
            *d.problem1 = None;
            *d.single_file = false;
            d.tree.clear();
            d.view.counts = pc_core::Counts::default();
            d.view.rows = std::sync::Arc::new(Vec::new());
        } else {
            self.path0 = left.trim().to_string();
            self.path1 = right.trim().to_string();
            self.problem0 = None;
            self.problem1 = None;
            self.single_file = false;
            self.tree.clear();
            self.view.counts = pc_core::Counts::default();
            self.view.rows = std::sync::Arc::new(Vec::new());
        }
        self.probing = true;
    }

    /// 只设一侧并清场（**不碰磁盘**；动作同原 `set_side`）。
    pub(crate) fn set_side_raw(&mut self, side: Side, path: &str) {
        if let Some((_ctrl, mut d)) = self.drive_split() {
            match side {
                Side::Left => *d.path0 = path.trim().to_string(),
                Side::Right => *d.path1 = path.trim().to_string(),
            }
            *d.problem0 = None;
            *d.problem1 = None;
            *d.single_file = false;
            d.tree.clear();
            d.view.counts = pc_core::Counts::default();
            d.view.rows = std::sync::Arc::new(Vec::new());
            d.tree.reset_history();
            d.view.first_sel_done = false;
        } else {
            match side {
                Side::Left => self.path0 = path.trim().to_string(),
                Side::Right => self.path1 = path.trim().to_string(),
            }
            self.problem0 = None;
            self.problem1 = None;
            self.single_file = false;
            self.tree.clear();
            self.view.counts = pc_core::Counts::default();
            self.view.rows = std::sync::Arc::new(Vec::new());
            self.tree.reset_history();
            self.view.first_sel_done = false;
        }
        self.probing = true;
    }

    /// 交换两侧并清场（**不碰磁盘**；动作同原 `swap`）。
    pub(crate) fn swap_raw(&mut self) {
        if let Some((_ctrl, mut d)) = self.drive_split() {
            std::mem::swap(d.path0, d.path1);
            *d.problem0 = None;
            *d.problem1 = None;
            *d.single_file = false;
            d.tree.clear();
            d.view.counts = pc_core::Counts::default();
            d.tree.skipped_files = 0;
            d.tree.skipped_dirs = 0;
            d.view.rows = std::sync::Arc::new(Vec::new());
            d.tree.reset_history();
            d.view.first_sel_done = false;
        } else {
            std::mem::swap(&mut self.path0, &mut self.path1);
            self.problem0 = None;
            self.problem1 = None;
            self.single_file = false;
            self.tree.clear();
            self.view.counts = pc_core::Counts::default();
            self.tree.skipped_files = 0;
            self.tree.skipped_dirs = 0;
            self.view.rows = std::sync::Arc::new(Vec::new());
            self.tree.reset_history();
            self.view.first_sel_done = false;
        }
        self.probing = true;
    }

    // ---- 树与表格 ----

    /// 按当前两侧与规则**重建整棵树**，再展平成行。
    ///
    /// 只在"路径或规则变了"时调。展开折叠走 [`Self::refresh_rows`]——
    /// 点一下 `±` 就把十万个文件重扫一遍，那不是"慢一点"，是不能用。
    pub(crate) fn rebuild(&mut self, fs: &dyn FileSystem) -> usize {
        if !self.loaded() {
            self.tree.clear();
            self.view.expanded = pc_core::Expanded::default();
            self.view.rows = std::sync::Arc::new(Vec::new());
            return 0;
        }
        let opts = self.tree_options();
        let hasher = pc_platform::file_hash::FileHasher::new();
        // 两侧都是目录 → 走目录树；否则是"两个文件"的会话（表格里只有一行）。
        let both_dirs =
            fs.is_dir(&self.path0) == Some(true) && fs.is_dir(&self.path1) == Some(true);
        let outcome = if both_dirs {
            pc_core::build_tree(fs, &self.path0, &self.path1, &opts, &hasher)
        } else {
            pc_core::build_file_pair_tree(fs, &self.path0, &self.path1, &opts, &hasher)
        };

        // P4：收下本次的特别差异账，并用**这次扫描到的时间**刷新基线。
        self.adopt_outcome(outcome);
        self.refresh_rows()
    }

    /// 收下一次扫描的结果（P4 的账目 + 树本身）。
    ///
    /// **两条路共用**：界面刷新走 `finish_scan`，dump 模式的诊断刷新走 `rebuild`。
    /// 各写一份的代价不是"多几行"，而是"改了一处、另一处忘改"——两边的判据都绿，
    /// 界面上却是另一套行为（选中那条路已经踩过一次）。
    pub(crate) fn adopt_outcome(&mut self, outcome: pc_core::TreeOutcome) {
        let Self { tree, view, .. } = self;
        tree.adopt(outcome, &mut view.expanded);
    }

    /// 算法选择（右键「选择本侧较新 / 独有 / 所有文件」）。
    ///
    /// 判定全在 core 的 `select_algorithmic`（纯函数、有单测钉着）；这里只做三件事：
    /// 取目标侧 → 落选中集合 → 报回执。返回 `(选中数, 新展开的目录数)`。
    ///
    /// **选中先落、重投影后走**：`start_projection_keep` 按行身份把选中认回来，
    /// 所以与旧栈的「先展开 → 重算可见行 → 再落选中」最终一致，但少扫一遍树。
    /// 展开集改过（`expanded > 0`）时调用方必须重投影，否则命中项还藏在折叠里。
    pub(crate) fn select_algorithmic(&mut self, mode: pc_core::SelectMode) -> (usize, usize) {
        let Some(tree) = self.tree.snapshot_cloned() else {
            return (0, 0);
        };
        // 「本侧」= **选中行所在侧**（无选中才退光标侧），见 `Selection::action_side`。
        let side = self.view.sel.action_side();
        let out = pc_core::select_algorithmic(
            &tree.root,
            &self.view.expanded,
            self.filter,
            side.is_left(),
            mode,
        );
        // 展开集由调用方按行身份应用（core 选择算法是纯查询，不改 expanded）。
        for item in &out.to_expand {
            if let Some(node) = pc_core::find_row(&tree.root, &item.rel_path, item.kind) {
                self.view.expanded.expand(node);
            }
        }
        self.view.sel.select_keys(
            out.items.iter().map(|i| (i.rel_path.clone(), i.kind.key())),
            side,
        );
        self.view.last_select = Some((mode.key(), side.key(), out.items.len(), out.expanded));
        (out.items.len(), out.expanded)
    }

    /// 只重算行：树 + 展开态 + 过滤器 → 前序行序列。**不碰磁盘。**
    ///
    /// 返回**切成了几批**（`PROJECT_BATCH` 粒度）。同步路径不逐批重绘，
    /// 但它与后台路径用的是同一个批次大小——dump 读这个数就知道
    /// "界面那边会分几批推进"，而不是只能凭常量猜。
    /// 行集重排且**作废选中**：换过滤器这类"语义变了"的操作走这条。
    ///
    /// 与 [`Self::refresh_rows`] 的分工是硬的：那条按行身份**认回**（展开/折叠
    /// 只改可见性），这条整体作废。混用就会出现"换了过滤器选中还挂在原处"——
    /// 2026-11-05 实报的第三个 bug 正是诊断路径走了认回那条。
    pub(crate) fn refresh_rows_void(&mut self) -> usize {
        self.view.sel.clear();
        self.refresh_rows()
    }

    /// 选中项的 `(文件数, 字节)`——**只算当前这一侧、只算文件**。
    ///
    /// 三条口径：
    /// - 侧别读选中项自己的侧（单侧铁律保证整批同侧），不读光标侧；
    /// - **目录不计**：目录没有"大小"，混进去会让数字看着像总占用其实不是；
    /// - 字节取**选中那一侧**的大小：独有项另一侧是空的，取另一侧会得 0。
    ///
    /// 结果按 `Selection::version` 缓存，调用点不用管刷新。
    pub(crate) fn sel_summary(&self) -> (usize, u64) {
        let version = self.view.sel.version();
        let cached = self.sel_sum_cache.get();
        if cached.0 == version && version != 0 {
            return (cached.1, cached.2);
        }
        let mut files = 0usize;
        let mut bytes = 0u64;
        for row in self.view.rows.iter() {
            let Some(side) = self.view.sel.side_of(row) else {
                continue;
            };
            let (is_dir, size) = if side.is_left() {
                (row.left_is_dir, row.left_size)
            } else {
                (row.right_is_dir, row.right_size)
            };
            if !is_dir {
                files += 1;
                bytes = bytes.saturating_add(size);
            }
        }
        self.sel_sum_cache.set((version, files, bytes));
        (files, bytes)
    }

    /// 状态栏要的计数：**文件夹页读树、文本页读对齐结果**。
    ///
    /// 为什么不让文本页也往 `self.view.counts` 里塞：那是文件夹树的口径（`total` 是
    /// 条目数），而文本页的"项"是**对齐行**。两套数字共用一处字段，迟早会有人
    /// 拿条目数当行数用；分开取、同一个形状交出去，调用方不用知道自己是哪一页。
    ///
    /// 文本页没有跨块对齐（分块模式）时给全 0——状态栏显示"共 0 项"比显示一个
    /// 假的"相同 N"好，用户至少知道现在还没有比较结果。
    pub(crate) fn status_counts(&self, cx: &App) -> pc_core::Counts {
        // E6b：文本页计数来自 `TextPage::counts`（经 TextState 窄问句，不直接碰视图实体）。
        if let Some(c) = self.text.status_counts(cx) {
            return c;
        }
        self.view.counts
    }

    pub(crate) fn refresh_rows(&mut self) -> usize {
        project_rows(&self.tree, &mut self.view)
    }

    /// 接一批投影行。`replace = true` 的行批**替掉旧表**，否则往后追加。
    ///
    /// ⚠ `replace` 必须由调用方按"这是不是本次投影的第一批"给，**不能靠
    /// `rows.is_empty()` 猜**。原来就是猜的，于是展开/折叠（它不清旧行）走成了
    /// "旧表 + 整遍新表"：双击「系统工具」后，屏幕上先有原来 16 行，
    /// 后面又接了一遍"系统工具 + 它的子项 + 其余兄弟"，中间那段被跳过——
    /// 用户看到的正是"展开结果跑到了列表末尾，还把兄弟项复制了一遍"。
    /// 过滤切换与换路径能正常工作，只是因为那两条路恰好先清了 `rows`。
    ///
    /// 追加必须重建 `Arc`（`uniform_list` 的闭包要求 `'static`，而 `Vec` 不能原地长）。
    /// 代价写在明处：每批拷贝一次已有行。十万一批、百万十批，
    /// 总拷贝量 `n + 2n/10 + …` 约 5.5n 行 —— 百万级约 0.3 秒，摊在十个批次里。
    pub(crate) fn push_rows(&mut self, batch: Vec<crate::table::RowVM>, replace: bool) {
        let verifying = self.tree.verifying;
        self.view.apply_rows(batch, None, replace, verifying);
    }

    /// 翻转"展平后第 `index` 行"的展开态。
    ///
    /// 先按旧的行序列拿到 `(rel_path, kind)`，再改展开集——直接把 `FlatRow` 里的
    /// 引用拿去改会与树的借用打架（`flatten` 借的是 `self.tree`）。
    /// 只翻转展开态，**不重算行**——投影是 O(总行数)，
    /// 由调用方决定同步（dump）还是后台（界面）。
    /// 返回是否真的翻了（点在没有子项的行上不算）。
    pub(crate) fn toggle_row(&mut self, index: usize) -> bool {
        let Some(tree) = self.tree.snapshot_cloned() else {
            return false;
        };
        // M2：翻转判定归视图模型（无子项/越界返回 None）。
        let Some((rel_path, kind)) = self.view.toggle_row_at(index, &tree.root) else {
            return false;
        };
        // 打点：判据要知道"这一下翻的是哪一行"。没有它，双点点歪（点到表头、
        // 点到别的行）只会表现成"行数没变"，分不清是点歪了还是投影没跑。
        crate::trace::mark(format!("toggle:rel={rel_path} kind={kind:?} index={index}"));
        true
    }

    /// 一次设两侧再重建。
    ///
    /// 分成两次 `set_side` 会**白扫一遍**：设完左侧时右侧还是旧路径，
    /// 第一次重建拿到的是"新左 + 旧右"，扫完立刻被第二次覆盖。
    pub(crate) fn set_sides(&mut self, fs: &dyn FileSystem, left: &str, right: &str) {
        if let Some((ctrl, mut d)) = self.drive_split() {
            ctrl.set_sides(fs, &mut d, left, right);
            return;
        }
        self.path0 = left.trim().to_string();
        self.path1 = right.trim().to_string();
        self.refresh(fs);
        self.tree.clear();
        self.view.counts = pc_core::Counts::default();
        self.view.rows = std::sync::Arc::new(Vec::new());
    }

    /// 建树要用到的开关。**会话规则 → 引擎选项的唯一翻译处。**
    pub(crate) fn tree_options(&self) -> pc_core::TreeOptions {
        self.tree.options(self.rules())
    }

    /// 换视图过滤器。返回**是否真的换了**（同值不重算）。
    ///
    /// 这里**只清行、不动树**：过滤是纯内存操作，不用重扫磁盘——
    /// 这正是"在虚拟表上过滤"的意思。行由调用方 `start_projection` 重算。
    ///
    /// 清空旧行：投影确实会**替掉**旧表（`push_rows(.., replace = true)`），
    /// 但清空能让"从第一帧起就没有上一份过滤器的行"这件事不依赖批次的到达顺序。
    pub(crate) fn set_filter(&mut self, filter: pc_core::ViewFilter) -> bool {
        // M7：视图过滤器写入与清行归视图模型。
        self.view.apply_filter(filter)
    }
}

/// 把树按视图现场（展开/过滤/选中/行）铺成行集（C-09：控制器与 `CompareDoc` 共用）。
///
/// 行集重排：选中与光标按**行身份**认回（展开 / 折叠只改可见性，条目没变）。
/// 真正的"重新扫描 / 换过滤器"走 `start_projection`，那里是整体作废。
pub(crate) fn project_rows(
    tree: &crate::folder::tree::FolderTree,
    view: &mut crate::folder::view::FolderView,
) -> usize {
    let t = crate::trace::on().then(std::time::Instant::now);
    let snap = view.sel.snapshot();
    let Some(snap_tree) = tree.snapshot_cloned() else {
        view.rows = std::sync::Arc::new(Vec::new());
        view.counts = pc_core::Counts::default();
        if let Some(t) = t {
            crate::trace::took("project:rows rows=0", t);
        }
        return 0;
    };
    let mut rows: Vec<crate::table::RowVM> = Vec::new();
    let mut batch: Vec<crate::table::RowVM> = Vec::with_capacity(PROJECT_BATCH);
    let mut batches = 0usize;
    pc_core::flatten_into(&snap_tree.root, &view.expanded, view.filter, |row| {
        batch.push(row_from(row));
        if batch.len() >= PROJECT_BATCH {
            rows.append(&mut batch);
            batches += 1;
        }
    });
    if !batch.is_empty() {
        rows.append(&mut batch);
        batches += 1;
    }
    // 计数与行同源：`count_tree` 与 `flatten` 的口径由 core 的判据钉住。
    let counts = pc_core::count_tree(&snap_tree.root, view.filter);
    // M7：行集落地与「升级中把相同行标待定」统一走视图 `apply_rows`（与投影批次同一条）。
    view.apply_rows(rows, Some(counts), true, tree.verifying);
    let alive = tree.root().map(alive_of).unwrap_or_default();
    view.sel.restore(snap.0, snap.1, &alive);
    if let Some(t) = t {
        crate::trace::took(format!("project:rows rows={}", view.rows.len()), t);
    }
    batches
}

/// 树上所有行身份（`rel_path` + 行种类）。
///
/// 给 `Selection::restore` 判存活用：**折叠只是不可见，条目还在**，
/// 所以存活要看树、不看当前行集。
pub(crate) fn alive_of(
    root: &pc_core::Node,
) -> std::collections::HashSet<(String, &'static str)> {
    fn walk(node: &pc_core::Node, out: &mut std::collections::HashSet<(String, &'static str)>) {
        for c in &node.children {
            out.insert((c.rel_path.clone(), c.kind.key()));
            walk(c, out);
        }
    }
    let mut out = std::collections::HashSet::new();
    walk(root, &mut out);
    out
}


// ---------- 文档页门面：会话域（打开/编辑同步/记账）只经这些方法读写现场字段 ----------
impl CompareDoc {
    pub(crate) fn kind(&self) -> ModuleKind {
        self.kind
    }

    pub(crate) fn toolbar_hidden(&self) -> bool {
        self.toolbar_hidden
    }

    pub(crate) fn path0(&self) -> &String {
        &self.path0
    }

    pub(crate) fn path1(&self) -> &String {
        &self.path1
    }

    pub(in crate::folder) fn text(&self) -> &crate::text::state::TextState {
        &self.text
    }

    pub(in crate::folder) fn text_mut(&mut self) -> &mut crate::text::state::TextState {
        &mut self.text
    }

    pub(in crate::folder) fn view(&self) -> &crate::folder::view::FolderView {
        &self.view
    }

    pub(in crate::folder) fn view_mut(&mut self) -> &mut crate::folder::view::FolderView {
        &mut self.view
    }

    pub(in crate::folder) fn chrome(&self) -> &crate::folder::chrome::FolderChrome {
        &self.chrome
    }

    pub(in crate::folder) fn chrome_mut(&mut self) -> &mut crate::folder::chrome::FolderChrome {
        &mut self.chrome
    }

    pub(in crate::folder) fn tree(&self) -> &crate::folder::tree::FolderTree {
        &self.tree
    }

    pub(in crate::folder) fn tree_mut(&mut self) -> &mut crate::folder::tree::FolderTree {
        &mut self.tree
    }

    pub(crate) fn problem0(&self) -> Option<PathProblem> {
        self.problem0
    }

    pub(crate) fn problem1(&self) -> Option<PathProblem> {
        self.problem1
    }

    pub(crate) fn single_file(&self) -> bool {
        self.single_file
    }

    pub(crate) fn probing(&self) -> bool {
        self.probing
    }

    pub(crate) fn set_probing(&mut self, on: bool) {
        self.probing = on;
    }

    pub(crate) fn set_toolbar_hidden(&mut self, hidden: bool) {
        self.toolbar_hidden = hidden;
    }

    pub(crate) fn validate_gen(&self) -> u64 {
        self.validate_gen
    }

    pub(crate) fn bump_validate_gen(&mut self) -> u64 {
        self.validate_gen = self.validate_gen.wrapping_add(1);
        self.validate_gen
    }

    pub(crate) fn text_probe(&self) -> fn(&str) -> bool {
        self.text_probe
    }

    pub(crate) fn pending_rebuild(&self) -> bool {
        self.pending_rebuild
    }

    pub(crate) fn mark_pending_rebuild(&mut self) {
        self.pending_rebuild = true;
    }

    /// 只设两侧路径名字（测试夹具/打开前占位用；校验与问题另走 `set_sides_raw`/`apply_validation`）。
    pub(crate) fn set_paths_names(&mut self, left: &str, right: &str) {
        self.path0 = left.to_string();
        self.path1 = right.to_string();
    }

    /// 配置生效后的样式分发（文件夹文档门面）：刷新本会话名下的输入框与文件夹操作对话框。
    ///
    /// 这些实体建时把样式拷进了自己的字段（`TextField` 的 `Theme`/`Metrics`/字体，
    /// 各对话框窗口的 `Theme`/`Metrics`/`ui_family`），由会话控制器协调调用本方法；
    /// `app`/`Shell` 不再穿透文档去逐个实体转交。
    pub(crate) fn apply_style(
        &self,
        style: &crate::ViewStyle,
        cx: &mut gpui::App,
    ) {
        // 地址栏两格 + 查找框：内容字体与内容字号。
        for field in self.text_inputs() {
            let theme = style.theme;
            let metrics = style.metrics;
            let family = style.content_family.clone();
            let size = style.content_size;
            field.update(cx, |f, cx| {
                f.set_style(theme, metrics, family, size);
                cx.notify();
            });
        }
        // 复制 / 对齐 / 精确比较三个操作窗（若开着）：窗口自存的 Theme/Metrics/字体。
        if let Some(h) = self.chrome.windows.copy.clone() {
            let s = style.clone();
            let _ = h.update(cx, move |view, _w, cx| {
                view.set_style(&s);
                cx.notify();
            });
        }
        if let Some(h) = self.chrome.windows.align.clone() {
            let s = style.clone();
            let _ = h.update(cx, move |view, _w, cx| {
                view.set_style(&s);
                cx.notify();
            });
        }
        if let Some(h) = self.chrome.windows.exact.clone() {
            let s = style.clone();
            let _ = h.update(cx, move |view, _w, cx| {
                view.set_style(&s);
                cx.notify();
            });
        }
    }

    /// 这个会话里缓存了样式的输入框实体：地址栏两格 + 查找框（仅供本方法使用）。
    fn text_inputs(&self) -> Vec<Entity<crate::input::TextField>> {
        let mut out: Vec<_> = self.addr_inputs.iter().flatten().cloned().collect();
        if let Some(f) = &self.chrome.find_box {
            out.push(f.clone());
        }
        out
    }

    pub(crate) fn addr_inputs(&self) -> &[Option<Entity<crate::TextField>>; 2] {
        &self.addr_inputs
    }

    pub(in crate::folder) fn addr_inputs_mut(&mut self) -> &mut [Option<Entity<crate::TextField>>; 2] {
        &mut self.addr_inputs
    }

    /// 编辑已有会话后，把新类型/两侧/规则同步到正开着的这条文档（只改会话现场，不读盘）。
    ///
    /// 非活动会话置 `pending_rebuild` 并请求控制器重扫；活动页的刷新/校验由调用方随后走页入口。
    pub(crate) fn apply_edit_update(
        &mut self,
        kind: ModuleKind,
        left: &str,
        right: &str,
        rules: pc_core::SessionRules,
        is_active: bool,
        fs: &dyn pc_core::integration::FileSystem,
        dump_mode: bool,
    ) {
        self.kind = kind;
        if dump_mode {
            self.set_side(fs, Side::Left, left);
            self.set_side(fs, Side::Right, right);
        } else {
            // 只设路径清场，校验走后台（见 validate.rs）。
            self.set_sides_raw(left, right);
        }
        self.set_rules(rules);
        if !is_active {
            self.pending_rebuild = true;
            if let Some(ctrl) = self.folder_controller_mut() {
                ctrl.request_rescan();
            }
        }
    }

    /// 打开会话的异步路径：规则/诊断忽略空白/视图显隐 + 只设路径清场（不碰盘）。
    pub(crate) fn apply_open_async(
        &mut self,
        kind: ModuleKind,
        left: &str,
        right: &str,
        rules: Option<pc_core::SessionRules>,
        ignore_ws: Option<bool>,
        toolbar_hidden: Option<bool>,
    ) {
        self.kind = kind;
        if let Some(rules) = rules {
            self.set_rules(rules);
        }
        if kind == ModuleKind::Text {
            if let Some(on) = ignore_ws {
                self.rules_mut().text.ignore_whitespace = on;
            }
        }
        if let Some(hidden) = toolbar_hidden {
            self.toolbar_hidden = hidden;
        }
        self.set_sides_raw(left, right);
    }

    /// 打开会话的同步路径（dump/诊断同步）：规则顺序不变，两侧立即校验并建好现场。
    pub(crate) fn apply_open_sync(
        &mut self,
        kind: ModuleKind,
        left: &str,
        right: &str,
        rules: Option<pc_core::SessionRules>,
        ignore_ws: Option<bool>,
        toolbar_hidden: Option<bool>,
        fs: &dyn pc_core::integration::FileSystem,
    ) {
        self.kind = kind;
        if let Some(rules) = rules {
            self.set_rules(rules);
        }
        if kind == ModuleKind::Text {
            if let Some(on) = ignore_ws {
                self.rules_mut().text.ignore_whitespace = on;
            }
        }
        if let Some(hidden) = toolbar_hidden {
            self.toolbar_hidden = hidden;
        }
        self.set_sides(fs, left, right);
    }
}


// ---------- 跨域窄门面（DB-01…DB-06，2026-12-20）：域外只调这些，不拿内部 &mut / 字段 ----------
impl CompareDoc {
    // ---- 文本页状态 ----
    pub(crate) fn text_view(&self) -> Option<Entity<crate::view::TextView>> {
        self.text.view_entity()
    }

    pub(crate) fn text_view_ref(&self) -> Option<&Entity<crate::view::TextView>> {
        self.text.view_ref()
    }

    pub(crate) fn has_text_view(&self) -> bool {
        self.text.view_ref().is_some()
    }

    pub(crate) fn text_filter(&self) -> crate::view::TextFilter {
        self.text.filter_choice()
    }

    pub(crate) fn install_text_view(&mut self, view: Entity<crate::view::TextView>) {
        self.text.install_view(view);
    }

    pub(crate) fn clear_text_view(&mut self) {
        self.text.clear_view();
    }

    pub(crate) fn set_text_filter(&mut self, filter: crate::view::TextFilter) {
        self.text.set_filter(filter);
    }

    pub(crate) fn flip_ignore_whitespace(&mut self) -> bool {
        self.text.flip_ignore_whitespace()
    }

    // ---- 视图只读与选择/滚动窄命令 ----
    pub(crate) fn rows(&self) -> &std::sync::Arc<Vec<crate::table::RowVM>> {
        &self.view.rows
    }

    pub(crate) fn expanded(&self) -> &pc_core::Expanded {
        &self.view.expanded
    }

    pub(crate) fn filter(&self) -> pc_core::ViewFilter {
        self.view.filter
    }

    pub(crate) fn counts(&self) -> &pc_core::Counts {
        &self.view.counts
    }

    pub(crate) fn sel(&self) -> &crate::selection::Selection {
        &self.view.sel
    }

    pub(crate) fn dummy(&self) -> bool {
        self.view.dummy
    }

    pub(crate) fn last_select(&self) -> Option<(&'static str, &'static str, usize, usize)> {
        self.view.last_select
    }

    pub(crate) fn scroll_offset(&self) -> f32 {
        self.view.scroll_offset
    }

    pub(crate) fn set_scroll_offset(&mut self, v: f32) {
        self.view.scroll_offset = v;
    }

    /// 表格滚动句柄当前纵向偏移（窗口激活/切走时存取）。
    pub(crate) fn table_scroll_y(&self) -> f32 {
        f32::from(
            self.chrome
                .compare_scroll
                .0
                .borrow()
                .base_handle
                .offset()
                .y,
        )
    }

    /// 把表格滚动句柄落到指定纵向偏移（切回会话时恢复）。
    pub(crate) fn set_table_scroll_y(&self, y: f32) {
        self.chrome
            .compare_scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.0), px(y)));
    }

    /// 设置选中目标侧（「本侧」由选中行所在侧决定）。
    pub(crate) fn set_target_side(&mut self, side: crate::selection::SelSide) {
        self.view.sel_mut().set_target_side(side);
    }

    // ---- 树只读诊断 ----
    pub(crate) fn tree_jobs_busy(&self) -> bool {
        self.tree.scan.busy || self.tree.verify.busy || self.tree.project.busy
    }

    pub(crate) fn tree_snapshot_present(&self) -> bool {
        self.tree.snapshot().is_some()
    }

    pub(crate) fn tree_marks_list(&self) -> Vec<(String, &'static str)> {
        self.tree
            .marks
            .keys()
            .map(|(rel, kind)| (rel.clone(), kind.key()))
            .collect()
    }

    pub(crate) fn tree_marks_newly(&self) -> usize {
        self.tree.marks_newly
    }

    pub(crate) fn tree_skipped(&self) -> (usize, usize) {
        (self.tree.skipped_files, self.tree.skipped_dirs)
    }

    pub(crate) fn tree_special_pairs_len(&self) -> usize {
        self.tree.special_pairs.len()
    }

    // ---- 文件夹页级浮层/操作窗/表格渲染窄命令 ----
    pub(crate) fn mru_flyout(&self) -> Option<(f32, f32, Side)> {
        self.chrome.mru_flyout
    }

    pub(crate) fn set_mru_flyout(&mut self, v: Option<(f32, f32, Side)>) {
        self.chrome.mru_flyout = v;
    }

    pub(crate) fn addr_menu(&self) -> Option<(f32, f32)> {
        self.chrome.addr_menu
    }

    pub(crate) fn set_addr_menu(&mut self, v: Option<(f32, f32)>) {
        self.chrome.addr_menu = v;
    }

    pub(crate) fn filter_flyout_open(&self) -> bool {
        self.chrome.filter_flyout.is_some()
    }

    pub(crate) fn clear_tip_hover(&mut self) {
        self.chrome.tip_hover = None;
    }

    pub(crate) fn ctx_menu_open(&self) -> bool {
        self.chrome.ctx_menu.is_some()
    }

    pub(crate) fn take_ctx_menu(&mut self) -> bool {
        self.chrome.ctx_menu.take().is_some()
    }

    pub(crate) fn op_handle_copy(&self) -> Option<gpui::WindowHandle<crate::folder::ops::CopyDialogWindow>> {
        self.chrome.windows.copy.clone()
    }

    pub(crate) fn op_handle_align(&self) -> Option<gpui::WindowHandle<crate::folder::ops::AlignDialogWindow>> {
        self.chrome.windows.align.clone()
    }

    pub(crate) fn op_handle_exact(&self) -> Option<gpui::WindowHandle<crate::folder::ops::ExactDialogWindow>> {
        self.chrome.windows.exact.clone()
    }

    pub(crate) fn any_op_window_open(&self) -> bool {
        self.chrome.windows.copy.is_some()
            || self.chrome.windows.align.is_some()
            || self.chrome.windows.exact.is_some()
    }

    pub(crate) fn table_rows_rendered(&self) -> usize {
        self.chrome.compare_rows_rendered.get()
    }

    pub(crate) fn compare_scroll_metrics(&self) -> (f32, f32, f32) {
        let sc = self.chrome.compare_scroll.0.borrow();
        let h = &sc.base_handle;
        (
            f32::from(h.offset().y),
            f32::from(h.max_offset().height),
            f32::from(h.bounds().size.height),
        )
    }

    pub(crate) fn table_scroll_wiring(
        &self,
        view: gpui::EntityId,
    ) -> crate::table::ScrollWiring<'_> {
        crate::table::ScrollWiring {
            handle: &self.chrome.compare_scroll,
            drag: &self.chrome.compare_bar_drag,
            settled: &self.chrome.compare_geom_settled,
            view,
            rendered: &self.chrome.compare_rows_rendered,
            drag_sel: self.chrome.compare_drag.as_ref(),
        }
    }

    // ---- 文件夹控制器窄命令（域外不再拿 &mut FolderController） ----
    pub(crate) fn request_folder_rescan(&mut self) {
        if let Some(ctrl) = self.folder.as_mut() {
            ctrl.request_rescan();
        }
    }

    pub(crate) fn take_pending_rescan(&mut self) -> bool {
        self.folder
            .as_mut()
            .map(|ctrl| ctrl.take_pending_rescan())
            .unwrap_or(false)
    }

    pub(crate) fn reload_folder_shortcuts(&self, rows: &[crate::commands::CommandRow]) {
        if let Some(ctrl) = self.folder.as_ref() {
            ctrl.reload_shortcuts(rows);
        }
    }

    /// 路径判定（文件夹会话经控制器，文本会话走基础校验）。
    pub(crate) fn path_problem_if_side_were(
        &self,
        fs: &dyn FileSystem,
        side: Side,
        path: &str,
    ) -> Option<PathProblem> {
        match self.folder.as_ref() {
            Some(ctrl) => ctrl.problem_if_side_were(self, fs, side, path),
            None => self.problem_if_side_were(fs, side, path),
        }
    }

    /// 状态栏计数（文件夹会话读控制器摘要，文本会话读对齐结果）。
    pub(crate) fn status_counts_for_page(&self, cx: &App) -> pc_core::Counts {
        match self.folder.as_ref() {
            Some(ctrl) => ctrl.status_summary(self),
            None => self.status_counts(cx),
        }
    }
}
