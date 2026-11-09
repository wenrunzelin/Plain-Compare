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

use crate::i18n::tf;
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
    /// **单文件比较会话**：两侧根都是文件（04-§9.6 的「合成行」）。
    ///
    /// 这种会话里根**就是文件本身**，绝对路径不能再用"根 + 相对路径"拼——
    /// 那会拼成 `a.txt\a.txt`（旧栈实测表现为精确比较三行都"无法计算"）。
    /// 一律走 [`Self::side_abs`]。
    pub single_file: bool,
    /// 这条会话的比较/过滤规则。**跟着会话走**：从记录里开出来的用记录的，
    /// 新建的用出厂默认，改完之后写回记录（`remember_active` / 保存命令）。
    pub rules: pc_core::SessionRules,
    /// 判断"这个文件能不能当文本"的探针。
    ///
    /// 做成字段而不是直接调：判据要能在单测里跑，而真探针要读磁盘——
    /// 测试里换成假函数，就不用为了验一句红字去造真文件。
    /// 生产代码一律用 `pc_platform::text_probe::looks_like_text`（与启动落点同一份）。
    pub(crate) text_probe: fn(&str) -> bool,
    /// 表格的行（视图模型）。由**树展平**得来，不是原始比较结果。
    ///
    /// 用 `Rc` 包着：`uniform_list` 的构建闭包要求 `'static`，按引用借进去活不够长。
    /// `Rc::clone` 是加一个计数，不复制行——十万行复制一次就白省了。
    pub rows: std::sync::Arc<Vec<crate::table::RowVM>>,
    /// 建好的树。`None` = 还没建（空会话、或两侧不成立）。
    ///
    /// **树只在"路径或规则变了"时重建**；展开折叠只重算 `rows`（`flatten` 一遍），
    /// 不重读磁盘——否则点一下 `±` 就要把十万个文件重扫一次。
    pub tree: Option<std::sync::Arc<pc_core::TreeOutcome>>,
    /// 哪些行是展开的。按 `(rel_path, kind)` 记，见 `pc_core::Expanded`。
    pub expanded: pc_core::Expanded,
    /// 当前视图过滤器。默认全部。
    pub filter: pc_core::ViewFilter,
    /// 状态栏中段的计数。**随 `rows` 一起算**，不在渲染时算——
    /// 每帧遍历十万个节点，滚动会直接卡住。
    /// 建树时**被过滤规则挡掉**的文件 / 目录数（状态栏「已排除 N 项」读它）。
    ///
    /// 为什么要显示：用户填了排除规则，最怕"填了不知道生效没生效"。
    /// 2026-11-04 那次误判（填 `.TTF` 一点不生效）如果能看见「已排除 0 项」，
    /// 立刻就知道是规则没命中，而不是过滤器坏了。
    pub skipped_files: usize,
    pub skipped_dirs: usize,
    /// 选中集合 + 光标行（P0）。行集一重排就整体作废，见 `selection` 模块注释。
    pub sel: crate::selection::Selection,
    /// 选中项统计的缓存：`(选中世代, 文件数, 字节)`。
    ///
    /// 状态栏每帧都可能读它，而算一次是 O(行数)（十万行不能每帧扫）。
    /// 用 `Cell` 是为了让 `&self` 也能写——状态栏拿到的就是 `&CompareDoc`。
    /// **判断"要不要重算"只看世代号**，不靠调用点记得刷新。
    sel_sum_cache: std::cell::Cell<(u64, usize, u64)>,
    pub counts: pc_core::Counts,
    /// 表格里是 `--diag-big-rows` 灌的假行（压窗口化用），不是真树。
    pub dummy: bool,
    /// 地址栏左右两个输入框（`[左, 右]`）。**懒建**：输入框要主题、字体、字号，
    /// 而 `CompareDoc::new` 拿不到这些——在 `open_compare` 里建（那里有 `cx`）。
    pub addr_inputs: [Option<Entity<crate::TextField>>; 2],
    /// 工具栏藏起来了（「视图 → 工具栏」，按会话记住）。
    ///
    /// 藏的是**整行**（不是压成 0 高）：地址栏与表格要跟着上移，
    /// 留一条空白带等于"藏了个寂寞"。
    pub toolbar_hidden: bool,
    /// 后台升级是否在跑：跑的时候「相同」是**待定结论**，状态列画淡。
    pub verifying: bool,
    /// 内容校验缓存（会话级，**二档与三档共用**）。
    /// **跟着会话走**：换一对目录自然 miss（键里带路径）。
    ///
    /// 命中条件就是"两侧大小与修改时间都没变"，等于把这一行降回一档的判据；
    /// `diff.verify_cache` 关掉时 `tree_options()` 不给它，判定就退回每次真读。
    pub verify_cache: std::sync::Arc<pc_core::VerifyCache>,
    /// 特别差异登记表（P4）：行身份 → **首次可疑时**那一侧的修改时间。
    ///
    /// 会话内、**不持久化**（旧栈那条待拍板项，这里默认不落盘）：
    /// 关掉会话再开，历史对比从头开始——"载入时"本来就没有历史可比。
    pub marks: std::collections::HashMap<(String, pc_core::RowKind), i64>,
    /// 上一次建树时两侧的修改时间（基线）。**首次载入为空**。
    pub baseline: std::collections::HashMap<(String, pc_core::RowKind), (i64, i64)>,
    /// **人工标成「特别差异」的对**（04-§11.10）：行身份 → 标记那一刻两侧的修改时间。
    ///
    /// 与上面的 `marks` 是两件事：那个是"时间在容差内动过"的自动可疑项，
    /// 这个是"用户用精确比较看过、确实不相同"的人工结论。
    /// 两者最终都落成树里的 `SpecialDiff`（`pc_core` 判定，界面只是传进去）。
    ///
    /// **会话内、不持久化**：关掉会话再开就没有"核实过"这回事了；
    /// 刷新不会丢（`adopt_outcome` 把仍然有效的收回来，下次建树再交出去）。
    pub special_pairs: std::collections::HashMap<(String, pc_core::RowKind), (i64, i64)>,
    /// 上一次建树**新检出**的特别差异条数（报告要拆"新检出 / 仍然可疑"）。
    pub marks_newly: usize,
    /// 最近一次「选择本侧…」的回执：`(模式, 侧, 选中数, 新展开的目录数)`。
    ///
    /// 为什么不从日志文字里抠：措辞会变、还要过一遍语言包；判据要的是结构化事实。
    /// （模式与侧都存稳定短名，与 dump 里其它枚举同一口径。）
    pub last_select: Option<(&'static str, &'static str, usize, usize)>,
    /// 首次载入是否已经落过"默认选中第一行"。
    ///
    /// 为什么要这个默认：进页面时一行都没选，光标行归属不明 —— 两侧都亮
    /// 或者都不亮，两种都让人不知道"键盘要作哪一侧"（2026-11-05 搭档定：
    /// 默认选中左边第一行，光标与目标侧同时定下来）。
    pub first_sel_done: bool,
    /// 这条会话的操作历史（日志面板的数据源）。
    ///
    /// **只在内存**：会话关掉时归档成一份文件，之后这里就没了。
    /// 放 doc 上而不是放全局：两处各存一份必然对不上（关一条、开一条就错位）。
    pub log: pc_core::oplog::OpLog,
}

/// 刷新后要贴回去的现场（04-§5.2.2）。
///
/// 展开集合不用记：`Expanded` 按行身份存着，重建后 `prune` 一次就够。
/// 这里只记"选中 / 光标 / 滚动"——它们才是重建后会被清掉的东西。
pub(crate) struct PendingRestore {
    pub items: Vec<(crate::selection::Key, crate::selection::SelSide)>,
    pub cursor: Option<crate::selection::Key>,
    pub scroll: f32,
    /// 这份快照是**刷新**存的（`F5`）还是普通重投影（展开 / 折叠）存的。
    ///
    /// 决定要不要写「已恢复 X 个展开目录、Y 项选中」：点一下展开不该往日志里塞一行。
    pub from_refresh: bool,
}

/// 查找条的几何（窗口坐标，`find_bar_box` 算一次，渲染与 dump 共用）。
pub(crate) struct FindBarBox {
    pub left: f32,
    pub top: f32,
    pub h: f32,
    pub esc_w: f32,
    pub run_w: f32,
    pub next_w: f32,
    pub prev_w: f32,
    pub input_w: f32,
    pub btn_gap: f32,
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
            single_file: false,
            rules: pc_core::SessionRules::default(),
            text_probe: pc_platform::text_probe::looks_like_text,
            rows: std::sync::Arc::new(Vec::new()),
            tree: None,
            expanded: pc_core::Expanded::default(),
            filter: pc_core::ViewFilter::All,
            counts: pc_core::Counts::default(),
            dummy: false,
            log: pc_core::oplog::OpLog::default(),
            skipped_files: 0,
            skipped_dirs: 0,
            addr_inputs: [None, None],
            toolbar_hidden: false,
            verifying: false,
            verify_cache: std::sync::Arc::new(pc_core::VerifyCache::new()),
            marks: std::collections::HashMap::new(),
            baseline: std::collections::HashMap::new(),
            special_pairs: std::collections::HashMap::new(),
            marks_newly: 0,
            last_select: None,
            first_sel_done: false,
            sel: crate::selection::Selection::default(),
            sel_sum_cache: std::cell::Cell::new((0, 0, 0)),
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
        let (l, r) = Self::problems_of(
            fs,
            self.kind,
            &self.left,
            &self.right,
            self.text_probe,
        );
        self.left_problem = l;
        self.right_problem = r;
        // 单文件比较会话：文件夹比较页 + 两侧都不是目录。
        self.single_file = self.kind == ModuleKind::Folder
            && fs.is_dir(&self.left) == Some(false)
            && fs.is_dir(&self.right) == Some(false);
    }

    /// 这一侧某一行的**绝对路径**。
    ///
    /// 单文件会话里根就是文件，直接用根；其余情况才是"根 + 相对路径"。
    /// 所有"要拿盘上路径"的地方都该走这里，不要自己拼
    /// （拼错的表现是路径里出现 `a.txt\a.txt`，而功能只是"点了没反应"）。
    pub(crate) fn side_abs(&self, right: bool, rel: &str) -> String {
        let root = if right { &self.right } else { &self.left };
        if self.single_file {
            root.clone()
        } else {
            pc_core::join_rel(root, rel)
        }
    }

    /// 纯函数版：给定两侧路径，算出各自的问题。**不写回、不重扫**。
    ///
    /// `refresh`（真落盘之后复核）与 [`Self::problem_if_side_were`]（提交前试算）
    /// 共用这一份。两处各写一套的下场是"试算说能过、真提交又说不能"——
    /// 用户按了回车没反应，还找不到原因。
    fn problems_of(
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
                // 两侧都是文件，再问一句"能不能当文本"。
                // 判据与启动落点同一份（`text_probe`）：启动时两个 .exe 会被送去
                // 文件夹比较页，编辑窗里也必须给出同一句话，否则同一个选择
                // 换个入口就得到两种结果。
                if !text_probe(left) {
                    l = Some(PathProblem::NotText);
                }
                if !text_probe(right) {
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
            Side::Left => (path, self.right.as_str()),
            Side::Right => (self.left.as_str(), path),
        };
        let (pl, pr) = Self::problems_of(fs, self.kind, l, r, self.text_probe);
        match side {
            Side::Left => pl,
            Side::Right => pr,
        }
    }

    /// 填一侧并当场校验。
    pub(crate) fn set_side(&mut self, fs: &dyn FileSystem, side: Side, path: &str) {
        match side {
            Side::Left => self.left = path.trim().to_string(),
            Side::Right => self.right = path.trim().to_string(),
        }
        self.refresh(fs);
        // 建树不在这里做：它要放到后台线程（十万行在主线程会冻住界面），
        // 而"后台"要 `Context`。调用方紧跟一句 `Shell::start_scan`。
        // 这里只把旧的树作废，免得界面上还挂着上一对路径的内容。
        self.tree = None;
        self.counts = pc_core::Counts::default();
        self.rows = std::sync::Arc::new(Vec::new());
        // 换了路径 = 换了一对文件，历史对比从头开始。
        self.marks.clear();
        self.baseline.clear();
        self.marks_newly = 0;
        self.first_sel_done = false;
    }

    /// 交换左右两侧（工具栏「交换」与地址栏 ⇄ 都走这里）。
    ///
    /// 三件事都得做，少一件就是"看着换了、其实是旧的"：
    /// 1. 路径互换；
    /// 2. 两侧问题**一起换**（不能重算一遍就完事：一目录一文件的错误状态是
    ///    两侧共同的结论，重算会把它算成另一侧"没问题"）；
    /// 3. 旧树作废（行集是上一对路径的，留着等于把 A 的结果挂在 B 的标题下）。
    pub(crate) fn swap(&mut self, fs: &dyn FileSystem) {
        std::mem::swap(&mut self.left, &mut self.right);
        std::mem::swap(&mut self.left_problem, &mut self.right_problem);
        // 换完再复核一次：文本页的"像不像文本"是逐侧的结论，必须跟着路径走。
        self.refresh(fs);
        self.tree = None;
        self.counts = pc_core::Counts::default();
        self.skipped_files = 0;
        self.skipped_dirs = 0;
        self.rows = std::sync::Arc::new(Vec::new());
        // 左右互换后"这一侧被改过"的语义整体反了，历史作废。
        self.marks.clear();
        self.baseline.clear();
        self.marks_newly = 0;
        self.first_sel_done = false;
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

    // ---- 树与表格 ----

    /// 按当前两侧与规则**重建整棵树**，再展平成行。
    ///
    /// 只在"路径或规则变了"时调。展开折叠走 [`Self::refresh_rows`]——
    /// 点一下 `±` 就把十万个文件重扫一遍，那不是"慢一点"，是不能用。
    pub(crate) fn rebuild(&mut self, fs: &dyn FileSystem) -> usize {
        if !self.loaded() {
            self.tree = None;
            self.expanded = pc_core::Expanded::default();
            self.rows = std::sync::Arc::new(Vec::new());
            return 0;
        }
        let opts = self.tree_options();
        let hasher = pc_platform::file_hash::FileHasher::new();
        // 两侧都是目录 → 走目录树；否则是"两个文件"的会话（表格里只有一行）。
        let both_dirs =
            fs.is_dir(&self.left) == Some(true) && fs.is_dir(&self.right) == Some(true);
        let outcome = if both_dirs {
            pc_core::build_tree(fs, &self.left, &self.right, &opts, &hasher)
        } else {
            pc_core::build_file_pair_tree(fs, &self.left, &self.right, &opts, &hasher)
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
        self.marks = outcome.marks.active.clone();
        self.marks_newly = outcome.marks.newly;
        // 人工标记只收**仍然有效**的：core 已经按"两侧时间还是标记那一刻、档位有没有
        // 把内容验成相同"筛过一遍。这里直接替换，失效的就地消失（04-§11.10 的解除）。
        self.special_pairs = outcome.marks.special_pairs.clone();
        self.baseline = baseline_of(&outcome.root);
        // 树换了，旧的展开态可能指向已经不存在的路径。
        self.expanded.prune(&outcome.root);
        self.skipped_files = outcome.stats.skipped_files;
        self.skipped_dirs = outcome.stats.skipped_dirs;
        self.tree = Some(std::sync::Arc::new(outcome));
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
        let Some(tree) = self.tree.clone() else {
            return (0, 0);
        };
        // 「本侧」= **选中行所在侧**（无选中才退光标侧），见 `Selection::action_side`。
        let side = self.sel.action_side();
        let out = pc_core::select_algorithmic(
            &tree.root,
            &mut self.expanded,
            self.filter,
            side.is_left(),
            mode,
        );
        self.sel.select_keys(
            out.items.iter().map(|i| (i.rel_path.clone(), i.kind.key())),
            side,
        );
        self.last_select = Some((mode.key(), side.key(), out.items.len(), out.expanded));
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
        self.sel.clear();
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
        let version = self.sel.version();
        let cached = self.sel_sum_cache.get();
        if cached.0 == version && version != 0 {
            return (cached.1, cached.2);
        }
        let mut files = 0usize;
        let mut bytes = 0u64;
        for row in self.rows.iter() {
            let Some(side) = self.sel.side_of(row) else {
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

    pub(crate) fn refresh_rows(&mut self) -> usize {
        // 行集重排：选中与光标按**行身份**认回（展开 / 折叠只改可见性，条目没变）。
        // 真正的"重新扫描 / 换过滤器"走 `start_projection`，那里是整体作废——
        // M3 的 P2 判据要的是前者，P0 的 A6 要的是后者，两条路各有各的实现。
        let snap = self.sel.snapshot();
        let Some(tree) = self.tree.clone() else {
            self.rows = std::sync::Arc::new(Vec::new());
            self.counts = pc_core::Counts::default();
            return 0;
        };
        let mut rows: Vec<crate::table::RowVM> = Vec::new();
        let mut batch: Vec<crate::table::RowVM> = Vec::with_capacity(PROJECT_BATCH);
        let mut batches = 0usize;
        pc_core::flatten_into(&tree.root, &self.expanded, self.filter, |row| {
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
        // 还在后台升级：把"相同"标成**待定**（状态列画淡）。
        // 只有 `Same` 需要标——较新/独有/特别差异是元数据就定死的结论。
        if self.verifying {
            for r in rows.iter_mut() {
                r.unverified = r.rel.is_same();
            }
        }
        self.rows = std::sync::Arc::new(rows);
        let alive = self.tree.as_ref().map(|t| alive_of(&t.root)).unwrap_or_default();
        self.sel.restore(snap.0, snap.1, &alive);
        // 计数与行同源：`count_tree` 与 `flatten` 的口径由 core 的判据钉住，
        // 这里只是把两个结果一起取出来，避免状态栏和表格各算一套。
        self.counts = pc_core::count_tree(&tree.root, self.filter);
        self.dummy = false;
        batches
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
    pub(crate) fn push_rows(&mut self, mut batch: Vec<crate::table::RowVM>, replace: bool) {
        // 后台还在升级：这一批里的「相同」都是**待定结论**，状态列要画淡。
        if self.verifying {
            for r in batch.iter_mut() {
                r.unverified = r.rel.is_same();
            }
        }
        if replace {
            self.rows = std::sync::Arc::new(batch);
            return;
        }
        let mut next = Vec::with_capacity(self.rows.len() + batch.len());
        next.extend_from_slice(&self.rows);
        next.append(&mut batch);
        self.rows = std::sync::Arc::new(next);
    }

    /// 翻转"展平后第 `index` 行"的展开态。
    ///
    /// 先按旧的行序列拿到 `(rel_path, kind)`，再改展开集——直接把 `FlatRow` 里的
    /// 引用拿去改会与树的借用打架（`flatten` 借的是 `self.tree`）。
    /// 只翻转展开态，**不重算行**——投影是 O(总行数)，
    /// 由调用方决定同步（dump）还是后台（界面）。
    /// 返回是否真的翻了（点在没有子项的行上不算）。
    pub(crate) fn toggle_row(&mut self, index: usize) -> bool {
        let Some(tree) = self.tree.clone() else {
            return false;
        };
        let target = {
            let flat = pc_core::flatten(&tree.root, &self.expanded, self.filter);
            flat.get(index)
                .filter(|r| r.has_children)
                .map(|r| (r.node.rel_path.clone(), r.node.kind))
        };
        let Some((rel_path, kind)) = target else {
            return false;
        };
        // 打点：判据要知道"这一下翻的是哪一行"。没有它，双点点歪（点到表头、
        // 点到别的行）只会表现成"行数没变"，分不清是点歪了还是投影没跑。
        crate::trace::mark(format!("toggle:rel={rel_path} kind={kind:?} index={index}"));
        self.expanded.toggle_at(&rel_path, kind);
        true
    }

    /// 一次设两侧再重建。
    ///
    /// 分成两次 `set_side` 会**白扫一遍**：设完左侧时右侧还是旧路径，
    /// 第一次重建拿到的是"新左 + 旧右"，扫完立刻被第二次覆盖。
    pub(crate) fn set_sides(&mut self, fs: &dyn FileSystem, left: &str, right: &str) {
        self.left = left.trim().to_string();
        self.right = right.trim().to_string();
        self.refresh(fs);
        self.tree = None;
        self.counts = pc_core::Counts::default();
        self.rows = std::sync::Arc::new(Vec::new());
    }

    /// 建树要用到的开关。**会话规则 → 引擎选项的唯一翻译处。**
    pub(crate) fn tree_options(&self) -> pc_core::TreeOptions {
        pc_core::TreeOptions {
            scan: pc_core::ScanOptions {
                case_sensitive_sort: self.rules.case_sensitive_sort,
                // 会话编辑窗那四个输入框（包含/排除 文件/文件夹）走这一条。
                // 2026-11-04 之前这里根本没有它：填了 `.ttf` 也不会少一行。
                filters: pc_core::filter::FilterRules::from_session(&self.rules),
            },
            judge: pc_core::JudgeOptions {
                level: pc_core::JudgeLevel::from_u8(self.rules.compare_level),
                tolerance_sec: self.rules.tolerance_sec,
                crc_sample_mb: self.rules.crc_sample_mb,
            },
            // P4：把"记着的可疑项"与"上次的基线"交给建树。**克隆**：
            // 建树在后台线程，借不了 self；十万行的一次性复制约几毫秒，只在刷新时发生。
            marks: self.marks.clone(),
            baseline: self.baseline.clone(),
            // 人工标记跟着建树走：重建时由 core 按"时间戳还是标记那一刻"决定留不留。
            special_pairs: self.special_pairs.clone(),
            // 缓存开关是**会话规则**（编辑窗里有勾选框），不是全局配置：
            // 全局那份只用来决定"新建会话默认勾不勾"（`SessionRules::from_settings`）。
            verify_cache: if self.rules.verify_cache {
                Some(self.verify_cache.clone())
            } else {
                None
            },
        }
    }

    /// 换视图过滤器。返回**是否真的换了**（同值不重算）。
    ///
    /// 这里**只清行、不动树**：过滤是纯内存操作，不用重扫磁盘——
    /// 这正是"在虚拟表上过滤"的意思。行由调用方 `start_projection` 重算。
    ///
    /// 清空旧行：投影确实会**替掉**旧表（`push_rows(.., replace = true)`），
    /// 但清空能让"从第一帧起就没有上一份过滤器的行"这件事不依赖批次的到达顺序。
    pub(crate) fn set_filter(&mut self, filter: pc_core::ViewFilter) -> bool {
        if self.filter == filter {
            return false;
        }
        self.filter = filter;
        self.rows = std::sync::Arc::new(Vec::new());
        true
    }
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

/// 把建好的树摊成"下一次刷新要用的基线"：行身份 → 两侧修改时间。
///
/// 只看**文件**：目录不参与可疑判定（批量复制会把整棵树误报）。
fn baseline_of(
    root: &pc_core::Node,
) -> std::collections::HashMap<(String, pc_core::RowKind), (i64, i64)> {
    fn walk(
        node: &pc_core::Node,
        out: &mut std::collections::HashMap<(String, pc_core::RowKind), (i64, i64)>,
    ) {
        for c in &node.children {
            if !c.is_dir {
                let l = c.left.as_ref().map(|e| e.meta.mtime_ns).unwrap_or(0);
                let r = c.right.as_ref().map(|e| e.meta.mtime_ns).unwrap_or(0);
                out.insert((c.rel_path.clone(), c.kind), (l, r));
            }
            walk(c, out);
        }
    }
    let mut out = std::collections::HashMap::new();
    walk(root, &mut out);
    out
}

/// `FlatRow` → 一行视图模型。
///
/// **格式化在这里做，不在 core**：core 不认"千分位"和"本地时间"，
/// 那是显示口径，换语言/换区域就要变。
/// 一批投影结果。`counts` 只出现在**最后一批**——它是第二遍 O(n) 遍历，
/// 压在第一批前面会拖慢"先看到"。
struct ProjectBatch {
    rows: Vec<crate::table::RowVM>,
    counts: Option<pc_core::Counts>,
    /// 这是**本次投影的第一批** → 落地时替掉旧表（不是追加）。
    ///
    /// 由后台按"有没有发过"标，而不是由前台按"rows 空不空"猜：
    /// 展开/折叠时旧行还在，猜法必然猜错（见 `push_rows` 的说明）。
    first: bool,
}

/// 每批推多少行进视图。
///
/// **一万。** 这不是"性能数字"，是**责任边界**：
///
/// - 磁盘侧的耗时（读目录、算 CRC/MD5、比大文件）取决于用户的磁盘、目录结构和档位选择，
///   软件管不了。那些成本由**进度条**如实交代，用户看得见"正在扫描 N 个目录 / M 个条目"。
/// - UI 侧的成本是软件自己的责任，所以要做到**不成为瓶颈**：每批一万行，
///   一批的构造与重绘都在几十毫秒量级，不会出现"卡住不动"的观感。
///
/// 为什么不是十万：大目录不只是**文件个数多**，还常有**单个巨大的文件**，
/// 读一个大文件的时间可以是几万个小文件的指数倍。把批次压小，
/// UI 就不会在磁盘已经很慢的时候再叠一层自己的停顿。
///
/// 为什么不是一千：一般目录会推好几批，表格一格一格地长，反而像卡。
const PROJECT_BATCH: usize = 10_000;

/// 把"扫描中吐出来的一行"转成表格行。
///
/// 与 [`row_from`] 的差别只有两处：形状用简化版（连接线要到最终投影才有完整信息），
/// 分侧色（`left_disp`/`right_disp`）此时还没算——状态列符号已经准了，够看。
/// 地址栏 MRU 下拉的卡片宽度。
///
/// 一处算式、两处用（锚点按它反推左缘，卡片按它定宽）：分开写必然漂，
/// 表现是"卡片右缘与框右缘差半个字"。
fn mru_card_w(small: f32) -> f32 {
    small * 26.0
}

fn row_from_live(lr: &pc_core::LiveRow, expanded: bool) -> crate::table::RowVM {
    let n = &lr.node;
    let shape = pc_core::TreeShape {
        through: 0,
        last: false,
        present: true,
    };
    crate::table::RowVM {
        depth: lr.depth,
        rel_path: n.rel_path.clone(),
        row_kind: n.kind,
        name: n.name().to_string(),
        right_name: match (&n.left, &n.right) {
            (Some(l), Some(rt)) if l.name != rt.name => rt.name.clone(),
            _ => String::new(),
        },
        left_size: n.left.as_ref().map(|e| e.meta.size).unwrap_or(0),
        right_size: n.right.as_ref().map(|e| e.meta.size).unwrap_or(0),
        left_mtime: n.left.as_ref().map(|e| e.meta.mtime_ns).unwrap_or(0),
        right_mtime: n.right.as_ref().map(|e| e.meta.mtime_ns).unwrap_or(0),
        left_is_dir: n.left.as_ref().is_some_and(|e| e.meta.is_dir),
        right_is_dir: n.right.as_ref().is_some_and(|e| e.meta.is_dir),
        left_disp: n.left_disp,
        right_disp: n.right_disp,
        rel: n.relation(),
        special: matches!(n.bubbled, pc_core::RowStatus::SpecialDiff),
        has_children: lr.has_children,
        expanded,
        is_dir: n.is_dir,
        unverified: false,
        left_shape: shape,
        right_shape: shape,
    }
}

fn row_from(r: &pc_core::FlatRow<'_>) -> crate::table::RowVM {
    let n = r.node;
    let name = n.name().to_string();
    // 两侧同名（绝大多数）不存第二份：十万行省十兆。
    let right_name = match (&n.left, &n.right) {
        (Some(l), Some(rt)) if l.name != rt.name => rt.name.clone(),
        _ => String::new(),
    };
    // **只搬数值，不格式化**：格式化是每行成本，提前算就是把 O(总行数) 压在主线程上
    // （10 万条目光这一步就 13 秒）。渲染时只对可见的几十行做。
    let size_of = |e: Option<&pc_core::RawEntry>| -> u64 {
        e.map(|e| e.meta.size).unwrap_or(0)
    };
    let time_of = |e: Option<&pc_core::RawEntry>| -> i64 {
        e.map(|e| e.meta.mtime_ns).unwrap_or(0)
    };
    let is_dir_of = |e: Option<&pc_core::RawEntry>| -> bool {
        e.is_some_and(|e| e.meta.is_dir)
    };
    crate::table::RowVM {
        depth: r.depth,
        rel_path: n.rel_path.clone(),
        row_kind: n.kind,
        name,
        right_name,
        left_size: size_of(n.left.as_ref()),
        right_size: size_of(n.right.as_ref()),
        left_mtime: time_of(n.left.as_ref()),
        right_mtime: time_of(n.right.as_ref()),
        left_is_dir: is_dir_of(n.left.as_ref()),
        right_is_dir: is_dir_of(n.right.as_ref()),
        left_disp: n.left_disp,
        right_disp: n.right_disp,
        rel: n.relation(),
        // 整行橙黄底读的是**冒泡**状态，不是关系：含特别差异项的目录也要铺底。
        special: matches!(n.bubbled, pc_core::RowStatus::SpecialDiff),
        has_children: r.has_children,
        expanded: r.expanded,
        is_dir: n.is_dir,
        unverified: false,
        left_shape: r.left,
        right_shape: r.right,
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
    /// 把一对**标成「特别差异」**（04-§11.10：精确比较比出"不相同"）。
    ///
    /// 三步，顺序不能换：
    /// 1. 先确认这一行**现在还该标**——两侧都在、且档位判定仍是"相同"。
    ///    结论已经是较新 / 较旧 / 独行的行不标（定稿的解除清单）。
    /// 2. 把"标记那一刻的两侧时间"记进会话（下次建树交给 core，刷新才不会丢）。
    /// 3. **就地改树**（`Arc::make_mut`）+ 重算计数 + 重投影：
    ///    重建整棵树要重扫，而这里只改一个节点加一次冒泡重算。
    pub(crate) fn mark_special_pair(
        &mut self,
        rel: String,
        kind: pc_core::RowKind,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        let Some(tree) = doc.tree.clone() else {
            return;
        };
        // 指纹取**树里那一刻**的时间：与建树用的是同一份事实，不是界面上的拷贝。
        let Some(fp) = pc_core::pair_mtimes(&tree.root, &rel, kind) else {
            return;
        };
        // 目录行、结论已经说清楚的行（较新 / 较旧 / 独有）都不标。
        // 这几条判据在 core（`mark_special_pair` / `apply_special_pair`）**只有一份**，
        // 界面先问一遍再动账，免得"集合收下了、树却没标"（判据里那两条会打架）。
        let markable = pc_core::find_row(&tree.root, &rel, kind)
            .is_some_and(|n| !n.is_dir && n.verdict.status.is_same());
        if !markable {
            return;
        }

        let mut changed = false;
        if let Some(tree) = doc.tree.as_mut() {
            let t = std::sync::Arc::make_mut(tree);
            changed = pc_core::mark_special_pair(&mut t.root, &rel, kind);
            if changed {
                doc.counts = pc_core::count_tree(&t.root, doc.filter);
            }
        }
        // **只有真标上了才记账**：core 拒绝（目录 / 结论已明确）时不许留一条无效记录，
        // 否则下次刷新它会原样再交回来，越攒越多、还挡住"同一行重新标记"。
        if changed {
            doc.special_pairs.insert((rel.clone(), kind), fp);
            doc.refresh_rows();
            let path = format!("{}", rel.replace('/', "\\"));
            self.log_op(tf!(self.i18n, keys::LOG_EXACT_MARKED_SPECIAL, path));
        }
        cx.notify();
    }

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
        // 地址栏的两个输入框在这里建：要字体族与内容字号，`CompareDoc::new` 拿不到。
        // **每会话一套**：切标签时各自框里是自己的路径，不会串。
        let family = self.content_family.clone();
        let size = self.content_size;
        doc.addr_inputs = [
            Some(crate::text_field(
                self.theme,
                self.metrics,
                family.clone(),
                size,
                None,
                cx,
            )),
            Some(crate::text_field(
                self.theme,
                self.metrics,
                family,
                size,
                None,
                cx,
            )),
        ];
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

    /// 「本侧」：**选中行所在侧**。没有选中行（或不在比较页）→ `None`。
    ///
    /// 这一条口径有三个读者，读同一份：
    /// - 工具栏 / 主菜单的可用性（`CommandContext` → `CommandId::available_in`）；
    /// - 右键菜单里"方向复制"露哪一项（`ctx_menu`）；
    /// - 复制的源侧（`copy_from_action_side`）。
    ///
    /// 唯一的例外是 `run_select`：它正握着 `active_doc_mut` 的借用，就在里面读
    /// `doc.sel.action_side()`；规则仍是同一条，只是取用点不同。
    ///
    /// 读的是**选中行**、不是光标行（04-§5.3）：选中行在左、键盘把光标移到右，
    /// 用户要搬的仍是左边那批。早先右键菜单自己算过一遍侧别，与工具栏打架过一次。
    pub(crate) fn action_side(&self) -> Option<crate::selection::SelSide> {
        let doc = self.active_doc()?;
        if doc.sel.is_empty() {
            return None;
        }
        Some(doc.sel.action_side())
    }

    /// 判断"此刻能不能按"的现场：把 [`Self::action_side`] 摊成 core 认的几个纯值。
    ///
    /// 三个数量要分开给：`has_selection`（有对象）、`single_selection`（恰好一项，
    /// 重命名要它）、`clip_has_items`（粘贴只看剪贴板，与选中无关）。
    pub(crate) fn command_context(&self) -> pc_core::command::CommandContext {
        let n = self
            .active_doc()
            .map(|d| d.sel.len())
            .unwrap_or(0);
        let ctx = match self.action_side() {
            Some(side) => pc_core::command::CommandContext::selection_of(side.is_left(), n),
            None => pc_core::command::CommandContext::none(),
        };
        ctx.with_clip(!self.clip.is_empty())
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
        if self
            .store
            .find_saved(kind2kind(kind), &left, &right)
            .is_some()
        {
            // 已经在用户保存里：**不抄一份到自动保存**，但「最后使用时间」要刷新 ——
            // 主页「最近会话」读的就是它。以前这里直接 return，于是常用的保存会话
            // 时间永远停在"保存那一刻"，名额一满就被今天用过的自动会话挤掉
            // （2026-11-09 搭档实报：常用会话 `Tools` 从最近会话里消失）。
            self.store
                .touch_used(kind2kind(kind), &left, &right, now);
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
            last_used_at: now,
            rules: doc.rules.clone(),
            // 这条会话此刻的视图状态一起记下来：下次点开还是这个样子。
            toolbar_hidden: doc.toolbar_hidden,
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

    /// 开始扫描：**后台线程建树**，主线程只等结果。
    ///
    /// 为什么必须后台：十万行要在主线程跑几百毫秒到几秒，那期间窗口不重绘、
    /// 点不动——"界面冻结"就是这么来的。分片让出（每批 sleep 1ms）只能缓解，
    /// 不能解决：递归建树没法在中间安全地让出控制权。
    ///
    /// 进度用两个 `AtomicU64` 从后台写、前台读。**没有百分比**：目录边扫边发现，
    /// 扫完才知道一共多少，给个百分比就是编的。
    pub(crate) fn start_scan(&mut self, cx: &mut Context<Self>) {
        crate::trace::mark("scan:start");
        let fs = self.fs.clone();
        // dump 模式同步建：快照是一次性写的，后台还没跑完就会被写走（踩过）。
        if self.dump_mode {
            let batches = self
                .active_doc_mut()
                .map(|doc| doc.rebuild(fs.as_ref()))
                .unwrap_or(0);
            // 同步路径一次算完，但**批次粒度与后台路径一致**：
            // dump 因此能报出"界面会分几批推进"。
            self.project_batches = batches;
            return;
        }

        let Some(doc) = self.active_doc() else {
            return;
        };
        if !doc.loaded() {
            return;
        }
        let left = doc.left.clone();
        let right = doc.right.clone();
        // 缓存开关已经收在 `tree_options()` 里（读的是会话规则，
        // 因为判定跑在后台线程、读不到 Shell 的配置）。
        let mut opts = doc.tree_options();
        // **一档先建树、后台再升到目标档位**（2026-11-06 定的 A-full）。
        //
        // 为什么：三档在 80GB 的目录对上要读五分钟，这段时间表格只能是空的。
        // 一档只读元数据（和预扫同量级），一两秒就能把**结构与初步结论**摆上屏；
        // 之后 `begin_verify` 在后台按行把"相同"升级成"验过"。
        // 一档自己的结论（较新/较旧/独有）不会被升级改写，所以先给不冒风险。
        self.scan_target_level = opts.judge.level as u8;
        if self.scan_target_level > 1 {
            opts.judge.level = pc_core::JudgeLevel::Fast;
        }
        let session = self.sessions.active();

        // 同一时刻只跑一个扫描：换会话 / 换路径会把上一面旗放倒。
        if let Some(t) = &self.scan_token {
            t.cancel();
        }
        let token = pc_core::CancelToken::new();
        self.scan_token = Some(token.clone());
        // 新的扫描等于作废上一轮的后台升级：它的树马上就要被替换掉。
        if let Some(t) = &self.verify_token {
            t.cancel();
        }
        self.verify_busy = false;
        self.scan_busy = true;
        self.scan_dirs = 0;
        self.scan_entries = 0;
        self.scan_files = 0;
        self.scan_bytes = 0;
        self.scan_total_files = 0;
        self.scan_total_bytes = 0;
        self.scan_total_dirs = 0;
        self.scan_total_entries = 0;
        self.scan_current = None;
        self.live_started = false;
        self.live_stack.clear();

        self.scan_seq = self.scan_seq.wrapping_add(1);
        let scan_gen = self.scan_seq;

        // 进度走**通道**，不走"原子变量 + 定时器轮询"。
        // 轮询的毛病不只是多等一拍：它还要写三个共享原子、每拍醒来一次哪怕什么都没变。
        let (prog_tx, prog_rx) = smol::channel::unbounded::<pc_core::TreeProgress>();
        // 「扫一个填一个」：建树每判完一行就吐一条，界面按前序直接往后追加。
        let (live_tx, live_rx) = smol::channel::unbounded::<pc_core::LiveRow>();
        let bg_token = token.clone();
        let hash_token = token.clone();
        let bg_fs = fs.clone();

        let task = cx.background_executor().spawn(async move {
            // 这个点和上面的 `scan:start` 之间如果隔了一段时间，说明卡在**线程池排队**，
            // 而不是在扫盘——两者的修法完全不同（排队要减并发，扫盘要懒加载）。
            crate::trace::mark("scan:bg-begin");
            let both_dirs =
                bg_fs.is_dir(&left) == Some(true) && bg_fs.is_dir(&right) == Some(true);
            // 预扫（数总量）与建树**同时开跑**：分母晚到，行先上屏。
            //
            // 之前是"先数完再扫"：大目录光数一遍就要十几秒（`C://Windows` 实测 13 秒），
            // 这段时间表格一片空白——正是搭档说的"首次加载一个会话的时间明显变长"。
            // 现在预扫丢到旁边一个线程里，界面立刻开始出行；等它数完，进度从
            // "正在统计…" 切成百分比（`ScanProgressState::set_totals`）。
            //
            // 为什么不干脆去掉预扫：没有分母就没有百分比（2026-11-06 搭档实报过
            // "目录数一直涨、像永远走不到头"）。分母可以晚到，但不能没有。
            // 共享进度计数：建树线程写目录/条目/当前文件，哈希线程写已读字节。
            let state = std::sync::Arc::new(pc_core::ScanProgressState::new(None));
            // 先发一条"总量已知"的进度：界面从"正在统计…"切到带百分比的进度条。
            let _ = prog_tx.try_send(state.snapshot());
            // 带取消的指纹源：三档读全文时，取消要在**读文件的循环里**生效。
            // 只按条目批次查的话，一个 4GB 的镜像能让"取消"按钮按下去十几秒没反应
            // （2026-11-05 搭档实报：39G、三档，一分钟都是 0，取消也卡死）。
            //
            // 字节数**只在 `tick` 里按"判完一行的两侧大小"加一次**。
            //
            // 早先还让哈希循环按"读了多少"再加一遍 —— 同一批字节被记两次，
            // 分子就翻倍了（2026-11-06 搭档实报：80.3GB 的对比，分子跑到 160GB）。
            // 要"读到哪了"就看的"正在比较：<文件>"那一行，不要动分母。
            // 读到哪了要立刻反映到进度条上（一个 4GB 的文件要读十几秒）。
            // 这里只加"正在读"那一份，判完一行由 `finish_row` 结算并清零——
            // 两处各加一遍就是之前"分子翻倍"的成因。
            let state_for_hash = state.clone();
            let tx_for_hash = prog_tx.clone();
            let last_sent = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let on_bytes = std::sync::Arc::new(move |n: u64| {
                state_for_hash.add_inflight(n);
                // 节流 `100ms`：8MiB 一条，80GB 就是上万条，界面只看得见 10Hz 的变化。
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                let prev = last_sent.load(std::sync::atomic::Ordering::Relaxed);
                if now.saturating_sub(prev) >= 100
                    && last_sent
                        .compare_exchange(
                            prev,
                            now,
                            std::sync::atomic::Ordering::Relaxed,
                            std::sync::atomic::Ordering::Relaxed,
                        )
                        .is_ok()
                {
                    let _ = tx_for_hash.try_send(state_for_hash.snapshot());
                }
            });
            let hasher = pc_platform::file_hash::FileHasher::with_cancel(hash_token)
                .with_progress(on_bytes);
            let cb = {
                let state = state.clone();
                let tx = prog_tx.clone();
                std::sync::Arc::new(move |_p: pc_core::TreeProgress| {
                    // `try_send` 而不是 `send().await`：这个回调是同步的，且**绝不阻塞扫盘**。
                    // 通道是无界的，正常不会失败；真失败了（前台已经退掉）就丢这条进度——
                    // 进度是锦上添花，不能因为它把扫盘卡住。
                    let _ = tx.try_send(state.snapshot());
                })
            };
            let live_fn = std::sync::Arc::new(move |lr: pc_core::LiveRow| {
                let _ = live_tx.try_send(lr);
            });
            let control = pc_core::TreeControl {
                cancel: &bg_token,
                progress: Some(cb),
                // 分母不在这里传：它由旁边的预扫线程稍后 `set_totals` 补上。
                totals: None,
                state: Some(state.clone()),
                live: Some(live_fn),
            };
            let out = if both_dirs {
                let prescan_fs = bg_fs.clone();
                let prescan_left = left.clone();
                let prescan_right = right.clone();
                let prescan_opts = opts.scan.clone();
                let prescan_token = bg_token.clone();
                let prescan_state = state.clone();
                let prescan_tx = prog_tx.clone();
                std::thread::scope(|scope| {
                    scope.spawn(move || {
                        let t = pc_core::count_totals_cancellable(
                            prescan_fs.as_ref(),
                            &prescan_left,
                            &prescan_right,
                            &prescan_opts,
                            Some(&prescan_token),
                        );
                        prescan_state.set_totals(Some(t));
                        // 立刻推一帧：界面据此从"正在统计…"切到百分比，不用等下一次
                        // 批次回报（那一批可能还在读一个大文件）。
                        let _ = prescan_tx.try_send(prescan_state.snapshot());
                    });
                    pc_core::build_tree_controlled(
                        bg_fs.as_ref(),
                        &left,
                        &right,
                        &opts,
                        &hasher,
                        Some(&control),
                    )
                })
            } else {
                // 两个文件的会话：没有目录可扫，直接一行。
                pc_core::build_file_pair_tree(bg_fs.as_ref(), &left, &right, &opts, &hasher)
            };
            crate::trace::mark("scan:bg-end");
            out
        });

        // 实时行：攒一小批再交给界面（每行一次 notify 等于每行一次重绘）。
        //
        // 两道"别等"：满 128 行立刻放；**120ms 没来新行也放**。
        // 只按行数攒的话，"条目不多、单个极大"的目录（三档要读几分钟）一行都攒不满，
        // 界面直到扫完才第一次长出来——等于没做流式（2026-11-06 实测）。
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            /// 这一轮是被"来了新行"叫醒的，还是"等太久了"。
            enum Wake {
                Row(Result<pc_core::LiveRow, smol::channel::RecvError>),
                Idle,
            }
            const FLUSH_ROWS: usize = 128;
            const FLUSH_AFTER: std::time::Duration = std::time::Duration::from_millis(120);
            let mut batch: Vec<pc_core::LiveRow> = Vec::with_capacity(FLUSH_ROWS);
            loop {
                let wake = smol::future::or(
                    async { Wake::Row(live_rx.recv().await) },
                    async {
                        bg.timer(FLUSH_AFTER).await;
                        Wake::Idle
                    },
                )
                .await;
                match wake {
                    Wake::Row(Ok(lr)) => {
                        batch.push(lr);
                        if batch.len() < FLUSH_ROWS {
                            continue;
                        }
                    }
                    Wake::Row(Err(_)) => {
                        // 建树那边把发送端丢了 = 这一轮扫完了，剩下的先放出去。
                        if !batch.is_empty() {
                            let take = std::mem::take(&mut batch);
                            this.update(cx, |shell: &mut Shell, cx| {
                                shell.put_live_rows(take, scan_gen, cx)
                            })
                            .ok();
                        }
                        break;
                    }
                    // 等满了还没凑够一批：有多少放多少。
                    Wake::Idle if batch.is_empty() => continue,
                    Wake::Idle => {}
                }
                let take = std::mem::take(&mut batch);
                this.update(cx, |shell: &mut Shell, cx| shell.put_live_rows(take, scan_gen, cx))
                    .ok();
            }
        })
        .detach();

        // 进度：**事件驱动**（收到一条刷一条），不设轮询闹钟。
        //
        // 刷数字是"可以丢"的信息，唯一要管的是**别刷太勤**：扫盘每处理一批就报一次，
        // 十万行能报到上百次，每次都 `notify` 等于让界面连着重绘上百遍。
        // 所以按时间戳节流（100ms 内只更新数字、不重绘）——节流用"距上次多久"判断，
        // 仍然不需要定时器：下一次重绘由下一条进度自己带来。
        let progress = cx.spawn(async move |this, cx| {
            let mut last_paint = std::time::Instant::now();
            while let Ok(p) = prog_rx.recv().await {
                let paint = last_paint.elapsed() >= std::time::Duration::from_millis(100);
                let alive = this
                    .update(cx, |shell: &mut Shell, cx| {
                        // 换了新扫描、或已经收尾：这一路就该退。看序号而不是只看 `scan_busy`，
                        // 否则连续开两次扫描时，上一路的循环会被第二次立起的标志留住。
                        if shell.scan_seq != scan_gen || !shell.scan_busy {
                            return false;
                        }
                        shell.scan_dirs = p.dirs;
                        shell.scan_entries = p.entries;
                        shell.scan_files = p.files;
                        shell.scan_bytes = p.bytes;
                        if let Some(t) = p.totals {
                            shell.scan_total_files = t.files;
                            shell.scan_total_bytes = t.bytes;
                            shell.scan_total_dirs = t.dirs;
                            shell.scan_total_entries = t.entries;
                        }
                        shell.scan_current = p.current.as_ref().map(|s| s.to_string());
                        if paint {
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
                if paint {
                    last_paint = std::time::Instant::now();
                }
            }
        });

        // 收尾：后台一交卷就落地，不等闹钟。
        cx.spawn(async move |this, cx| {
            let out = task.await;
            progress.detach();
            this.update(cx, |shell: &mut Shell, cx| shell.finish_scan(session, out, cx))
                .ok();
        })
        .detach();
    }

    /// 把树投影成视图行 —— **在后台做，并且分批推**。
    ///
    /// 三段各管一件事，别混：
    ///
    /// | 段 | 在哪 | 成本 |
    /// |---|---|---|
    /// | 建树（读盘 + 配对 + 判定） | 后台线程 | 十万 0.8 s |
    /// | 展平 + 转视图模型 | 后台线程，**流式** | 十万 0.05 s |
    /// | 追加进 `rows` + 重绘 | **主线程** | 每批一次 `Arc` 交换 |
    ///
    /// 为什么分批：一次投完意味着用户要等**最后一行**算完才有东西看。
    /// 按 [`PROJECT_BATCH`] 一批推过去，十万以下一批就完（一般用户无感），
    /// 百万级则是每批各长一截——先看到的那截已经能读、能滚。
    /// 重投影但**认回选中与光标**（展开 / 折叠：只改可见性，条目没变）。
    ///
    /// `start_projection` 的默认语义是"作废"（换过滤器、重新扫描）；
    /// 树操作必须走这条，否则点一下「展开」选中就没了——而 P2 的验收
    /// （`s51a` D2）要的正是"认回原来那一行"。
    pub(crate) fn start_projection_keep(&mut self, cx: &mut Context<Self>) {
        if self.pending_restore.is_none() {
            if let Some(doc) = self.active_doc() {
                let (items, cursor) = doc.sel.snapshot();
                crate::trace::mark(format!(
                    "keep:snapshot items={} rels={:?}",
                    items.len(),
                    items.iter().map(|(k, _)| k.rel()).collect::<Vec<_>>()
                ));
                let scroll = f32::from(self.compare_scroll.0.borrow().base_handle.offset().y);
                self.pending_restore = Some(PendingRestore {
                    items,
                    cursor,
                    scroll,
                    // 展开 / 折叠存快照：不是刷新，别写"已恢复…"那行日志。
                    from_refresh: false,
                });
            }
        }
        self.start_projection(cx);
    }

    pub(crate) fn start_projection(&mut self, cx: &mut Context<Self>) {
        // 每次重投影都意味着行集变了（展开/折叠、换过滤器、重新扫描）。
        // **整体作废**，不按 rel_path 猜映射：重排之后同一路径可能已是另一个条目。
        if let Some(doc) = self.active_doc_mut() {
            doc.sel.clear();
        }
        let Some(doc) = self.active_doc() else {
            return;
        };
        let Some(tree) = doc.tree.clone() else {
            return;
        };
        let expanded = doc.expanded.clone();
        let filter = doc.filter;
        let session = self.sessions.active();

        // 投影序号：新投影作废旧任务的结果。后台旧任务会白算完（不中断遍历），
        // 这一档接受——它是纯 CPU，没有副作用；结果按序号丢弃。
        crate::trace::mark("project:start");
        self.project_seq = self.project_seq.wrapping_add(1);
        let seq = self.project_seq;
        self.project_busy = true;

        // 批次走**通道**，不走"std mpsc + 16ms 定时器轮询"。
        //
        // 轮询在这里的代价是实打实的：每一批都要等一个 16ms 的拍子才被取走，
        // 而且拍子是**按批叠加**的——百万行 100 批就是 1.6 秒的纯等待，
        // 比不分批还慢。通道则是"推过来就醒"，一批都不用等。
        let (tx, rx) = smol::channel::unbounded::<ProjectBatch>();
        cx.background_executor()
            .spawn(async move {
                let mut batch: Vec<crate::table::RowVM> = Vec::with_capacity(PROJECT_BATCH);
                // "发过没有"：决定下一批要不要标成 `first`（第一批替旧表）。
                let mut sent = false;
                pc_core::flatten_into(&tree.root, &expanded, filter, |row| {
                    batch.push(row_from(row));
                    if batch.len() >= PROJECT_BATCH {
                        let full = std::mem::replace(&mut batch, Vec::with_capacity(PROJECT_BATCH));
                        let _ = tx.try_send(ProjectBatch {
                            rows: full,
                            counts: None,
                            first: !sent,
                        });
                        sent = true;
                    }
                });
                // 计数放在最后：它是第二遍 O(n) 遍历，压在第一批前面会拖慢"先看到"。
                let counts = pc_core::count_tree(&tree.root, filter);
                let _ = tx.try_send(ProjectBatch {
                    rows: batch,
                    counts: Some(counts),
                    // 只有一批时（十万行以下都是），这一批**就是**第一批。
                    first: !sent,
                });
            })
            .detach();

        cx.spawn(async move |this, cx| {
            // 收到一批落一批。后台把 sender 丢掉的瞬间 `recv` 返回 `Err`——
            // 那就是"全部批都到了"，不必另设一个"最后一批"的标志。
            while let Ok(batch) = rx.recv().await {
                this.update(cx, |shell: &mut Shell, cx| {
                    shell.apply_projection(seq, session, batch, cx)
                })
                .ok();
            }
            this.update(cx, |shell: &mut Shell, cx| {
                if seq == shell.project_seq {
                    shell.project_busy = false;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// 一批投影结果落地。**只有第一批替换**，之后追加。
    ///
    /// 第一批替换而不是清空等：清空会让表格闪一下空白，
    /// 而"旧内容多留 50ms"比"闪一下"好得多。
    fn apply_projection(
        &mut self,
        seq: u64,
        session: pc_core::SessionId,
        batch: ProjectBatch,
        cx: &mut Context<Self>,
    ) {
        if seq != self.project_seq || self.sessions.active() != session {
            // 旧投影的批：整批丢掉。**这条打点就是"连点两次不重复接"的证据** ——
            // 没有它，判据只能看到"总行数没变多"，分不清是丢弃了还是压根没算。
            crate::trace::mark(format!("project:dropped seq={seq} cur={}", self.project_seq));
            return;
        }
        self.project_batches += 1;
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        // **主线程上的那一段**：`push_rows` 的 `Arc` 交换（追加时还要拷已有行）。
        // 这一段直接决定"卡不卡"——它跑在 UI 线程上，长 20ms 就是一帧掉。
        let t = std::time::Instant::now();
        let n = batch.rows.len();
        doc.push_rows(batch.rows, batch.first);
        crate::trace::took(format!("project:land rows={n} total={}", doc.rows.len()), t);
        let last = batch.counts.is_some();
        if last {
            // "行齐了"的唯一信号。判据靠它划断一次手势，不必去猜"还要不要再等一批"。
            crate::trace::mark(format!("project:done total={}", doc.rows.len()));
        }
        if let Some(c) = batch.counts {
            doc.counts = c;
            doc.dummy = false;
        }
        cx.notify();
        // 最后一批到了：先贴刷新现场（这也是"行齐了"的唯一信号），再跑诊断选中。
        if last {
            if let Some(r) = self.pending_restore.take() {
                self.restore_after_refresh(r, cx);
            } else {
                self.select_first_row_once(cx);
            }
        }
        if last && !self.pending_diag_select.is_empty() {
            let specs = std::mem::take(&mut self.pending_diag_select);
            for s in specs {
                self.diag_select(&s, cx);
            }
        }
        // 行集齐了才跳：先按顺序走 F7，再查找（与启动时那段的先后一致）。
        if last && (!self.pending_diag_nav.is_empty() || self.pending_diag_find.is_some()) {
            let ops = std::mem::take(&mut self.pending_diag_nav);
            for op in ops {
                self.navigate_difference(op == "prev", cx);
            }
            if let Some(needle) = self.pending_diag_find.take() {
                self.diag_find(&needle, cx);
            }
        }
        // 复制诊断：**行集齐了才有得选**。先铺一批选中，再走真实入口开窗。
        // 对齐类诊断：同样等最后一批行落地。
        if last {
            if let Some(spec) = self.pending_diag_align.take() {
                self.run_diag_align(&spec, cx);
            }
            if let Some(spec) = self.pending_diag_ctx.take() {
                self.run_diag_ctx(&spec, cx);
            }
        }
        if last && self.pending_diag_copy.is_some() {
            let (src_left, mode) = self
                .pending_diag_copy
                .take()
                .unwrap_or((true, pc_core::ConflictMode::NewerWins));
            self.run_select(pc_core::SelectMode::All, cx);
            self.copy_to_other(src_left, mode, cx);
        }
    }

    /// 扫描结束（完成或被取消）后的收尾。
    fn finish_scan(
        &mut self,
        session: pc_core::SessionId,
        out: pc_core::TreeOutcome,
        cx: &mut Context<Self>,
    ) {
        crate::trace::mark(format!(
            "scan:finish cancelled={} dirs={}",
            out.cancelled,
            out.stats.dirs_scanned
        ));
        self.scan_busy = false;
        self.scan_token = None;
        // 这期间用户切了会话：结果属于上一条，丢掉——写进去就是"切过去看到别人家的树"。
        if self.sessions.active() != session {
            cx.notify();
            return;
        }
        // 这次是刷新还是首次载入？**先读出来**：下面 doc 会可变借用 self，
        // 那时再读字段就冲突了（取消路径要用它决定"清空还是保留"）。
        let was_refresh = self.pending_restore.is_some();
        // `out` 后面会被 move 进 Arc，先把它自己的一个标量留下来。
        let cancelled = out.cancelled;
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        if cancelled {
            // 取消分两种（04-§5.2.2）：
            // - **首次载入**取消 → 不留半成品，空表；
            // - **刷新**取消 → 旧表原样保留（用户只是想中止这次重扫，不是想丢结果）。
            // 判别就是 `pending_restore`：刷新时它一定在。
            if !was_refresh {
                doc.tree = None;
                doc.rows = std::sync::Arc::new(Vec::new());
                doc.counts = pc_core::Counts::default();
                doc.skipped_files = 0;
                doc.skipped_dirs = 0;
            } else {
                // 旧表、计数、展开态全都不动；只需要把"这一轮没跑完"说一声。
                let line = self.i18n.t(keys::LOG_OP_REFRESH_CANCELLED).to_string();
                self.log_op(line);
            }
        } else {
            // P4：**后台扫描这条路才是刷新**（`rebuild` 只用于换路径/换规则/诊断）。
            // 账目、基线、展开态 prune、树本体都在 `adopt_outcome` 里收，
            // 与诊断那条同步路共用一份。
            doc.adopt_outcome(out);
        }
        // 取消的刷新不会再走投影批次，现场快照要在这里丢掉。
        if cancelled {
            self.pending_restore = None;
        }
        // 一档先上屏之后，把"相同"逐行验成真结论（目标档位 > 一档时才有这回事）。
        //
        // **标记要在投影之前立**：投影是在后台按批算行再推回来的，
        // 立晚了那批行就不带"未校验"，用户会以为已经验过。
        let will_verify = !cancelled && self.scan_target_level > 1;
        if let Some(doc) = self.active_doc_mut() {
            doc.verifying = will_verify;
        }
        // 投影（展平 + 每行转视图模型）也是 O(总行数)，必须在后台做。
        self.start_projection(cx);
        if will_verify {
            self.start_verify(cx);
        }
        // 刷新回执：只有"刷新"才写（首次载入由别处记「已打开」）。
        if was_refresh && !cancelled {
            self.log_refresh();
        }
        cx.notify();
    }

    /// 刷新的那几行日志（主句 + 数字段 + 有新检出时的提醒）。
    ///
    /// **两条路共用**：界面刷新在 `finish_scan` 里调，dump 模式的诊断刷新在
    /// `diag_refresh` 里调。分开写的后果是判据看不到日志（只能靠人眼在界面上确认），
    /// 而"日志对不对"恰恰是这类后台动作唯一能复查的痕迹。
    ///
    /// 文案形状（04-§5.2.2 的三态）：主句走键表，数字由界面拼在标签后面 ——
    /// `已刷新` / `与已载入一致 12 · 与已载入不同 3 · 修改时间可疑 1`。
    /// 第三段只在真有关键项时出现，免得每次刷新都挂一串 0。
    fn log_refresh(&mut self) {
        let main = self.i18n.t(keys::LOG_OP_REFRESH).to_string();
        self.log_op(main);
        let Some((same, diff, suspects, newly)) = self.active_doc().map(|d| {
            let c = d.counts;
            (
                c.same,
                c.total.saturating_sub(c.same),
                d.marks.len(),
                d.marks_newly,
            )
        }) else {
            return;
        };
        let same_l = self.i18n.t(keys::LOG_REFRESH_SAME).to_string();
        let diff_l = self.i18n.t(keys::LOG_REFRESH_DIFF).to_string();
        let susp_l = self.i18n.t(keys::LOG_REFRESH_SUSPECT).to_string();
        let mut parts = vec![format!("{same_l} {same}")];
        if diff > 0 {
            parts.push(format!("{diff_l} {diff}"));
        }
        if suspects > 0 {
            parts.push(format!("{susp_l} {suspects}"));
        }
        self.log_op(parts.join(" · "));
        if newly > 0 {
            let note = self.i18n.t(keys::LOG_SUSPECT_NEW).to_string();
            self.log_op(note);
        }
    }

    /// 用户点「取消」。
    pub(crate) fn cancel_scan(&mut self, cx: &mut Context<Self>) {
        // 取消扫描也要掐掉后台校验：它读的是同一批文件，留着只会白读。
        if let Some(t) = &self.verify_token {
            t.cancel();
        }
        self.verify_busy = false;
        self.verify_buf.clear();
        // 标记也要落下来：否则那些画淡的 `=` 会一直淡着，像是还在校验。
        if let Some(doc) = self.active_doc_mut() {
            doc.verifying = false;
            doc.refresh_rows();
        }
        if let Some(t) = &self.scan_token {
            t.cancel();
        }
        cx.notify();
    }

    /// 换视图过滤器：**不重扫磁盘，只重投影**。
    ///
    /// 大目录里用户真正关心的往往只是那几个差异项。过滤在内存的树上做，
    /// 行集从"一百万个"变成"几十个"——内存、投影、滚动全都跟着降下来。
    pub(crate) fn set_filter(&mut self, filter: pc_core::ViewFilter, cx: &mut Context<Self>) {
        let changed = self
            .active_doc_mut()
            .is_some_and(|doc| doc.set_filter(filter));
        if !changed {
            return;
        }
        self.start_projection(cx);
        cx.notify();
    }

    /// F5 / 工具栏「刷新」：重扫磁盘，扫完**按行身份把现场贴回去**（P4）。
    ///
    /// 展开态由 `Expanded` 自己活着（重建后 prune 一次），这里只存会被清掉的三样：
    /// 选中、光标、滚动位置。恢复在投影**最后一批**落地之后做——
    /// 早一步行还没齐，贴上去会被下一批的 `push_rows` 冲掉。
    pub(crate) fn refresh_now(&mut self, cx: &mut Context<Self>) {
        // 行集要重建，正在改的那个名字没有落脚点了：先收掉（不提交）。
        // 用户按 F5 是"重新读盘"，此刻提交一个基于旧行的改名是危险的。
        self.cancel_rename(cx);
        if let Some(doc) = self.active_doc() {
            let (items, cursor) = doc.sel.snapshot();
            let scroll = f32::from(self.compare_scroll.0.borrow().base_handle.offset().y);
            self.pending_restore = Some(PendingRestore {
                items,
                cursor,
                scroll,
                from_refresh: true,
            });
        }
        self.start_scan(cx);
        // 倒计时重来：手动刷完不该 5 秒后再被定时器刷一遍。
        //（定时器自己那一拍也走这里——重新装一次，等于"上一拍结束、下一拍重算"。）
        self.arm_auto_refresh(cx);
        cx.notify();
    }

    /// 定时重新比较（F-02）：到点重扫一次，**只有当前激活的比较页在跑**。
    ///
    /// `diff.auto_refresh_sec` 是五档之一（关闭 / 600 / 300 / 120 / 60），
    /// **`0` = 关闭**：不装定时器就是"这条功能不用"，不是"每 0 秒刷一次"。
    ///
    /// 代次作废见 `Shell::auto_refresh_gen`：每次重新装都把代次 +1，
    /// 老循环醒来发现对不上就自己退，保证任何时刻只有一个循环。
    pub(crate) fn arm_auto_refresh(&mut self, cx: &mut Context<Self>) {
        self.auto_refresh_gen = self.auto_refresh_gen.wrapping_add(1);
        let my_gen = self.auto_refresh_gen;
        let secs = self.settings().diff.auto_refresh_sec;
        if secs == 0 {
            return;
        }
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(u64::from(secs)))
                .await;
            let alive = this.update(cx, |shell, cx| {
                // 被重新装过：这一路退休（新的一路已经在跑）。
                if shell.auto_refresh_gen != my_gen {
                    return false;
                }
                shell.auto_refresh_tick(cx);
                true
            });
            if !alive.unwrap_or(false) {
                break;
            }
        })
        .detach();
    }

    /// 到点那一拍。两种情形直接跳过这一拍，**不排队**：
    /// - 当前不在比较页（主页 / 自检页没有可刷的东西）；
    /// - 上一轮还在扫（定时器是"到点看一眼"，堆几次扫描只会互相抢盘）。
    fn auto_refresh_tick(&mut self, cx: &mut Context<Self>) {
        if self.active_doc().is_none() {
            crate::trace::mark("auto-refresh:skip(no-page)");
            return;
        }
        if self.scan_busy {
            crate::trace::mark("auto-refresh:skip(busy)");
            return;
        }
        // 打点给判据用：`PC_TRACE=<文件>` 时它落在文件里。
        // 日志面板不收这类噪音（那是给用户看的），所以只能走时间线。
        crate::trace::mark("auto-refresh:fired");
        self.refresh_now(cx);
    }

    /// 首次载入后把**光标放到左边第一行**（04-§9.4 的补注，搭档 2026-11-05 定）。
    ///
    /// 不这么做的话，刚进页面时"没有光标"，光标行该亮哪一侧说不清 ——
    /// 两侧都亮过（实报），用户第一下按方向键也不知道会作用在哪边。
    ///
    /// **只放光标、不写选中集**：选中意味着"后续操作的对象"（复制 / 删除都看它），
    /// 程序替用户选中第一行，一按 Ctrl+X 就动了它。视觉上光标行已经是左侧浅蓝，
    /// 与"选中第一行"看起来一样，而键盘立刻跟手。
    /// 只在**第一次**给：换过滤器把选中作废之后不该又自动选回去。
    pub(crate) fn select_first_row_once(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        if doc.first_sel_done || doc.rows.is_empty() {
            return;
        }
        doc.first_sel_done = true;
        let rows = doc.rows.clone();
        // `move_cursor` 在"还没有光标"时直接落在第一行，且**不动选中集**。
        doc.sel.move_cursor(&rows, 0);
        cx.notify();
    }

    /// 刷新收尾：把现场贴回去。次序固定 **展开 → 选择 → 光标 → 滚动**
    /// （展开由 `finish_scan` 的 prune 保证，选择必须在光标之前，滚动最后）。
    fn restore_after_refresh(&mut self, r: PendingRestore, cx: &mut Context<Self>) {
        let from_refresh = r.from_refresh;
        {
            let Some(doc) = self.active_doc_mut() else {
                return;
            };
            let alive = doc.tree.as_ref().map(|t| alive_of(&t.root)).unwrap_or_default();
            let want = r.items.len();
            doc.sel.restore(r.items, r.cursor, &alive);
            crate::trace::mark(format!(
                "keep:restore want={want} got={} rows={} sel={:?}",
                doc.sel.len(),
                doc.rows.len(),
                doc.sel.rels()
            ));
        }
        // 行高没变，所以像素位置在刷新前后是同一个刻度。
        self.compare_scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.0), px(r.scroll)));
        // 「已恢复 X 个展开目录、Y 项选中」——**只有刷新才写**：
        // 这条快照也给展开 / 折叠用（`start_projection_keep`），那些动作不该每点一下
        // 就往日志里塞一行。数字照旧由界面拼在标签后面（文案里不放占位符）。
        if from_refresh {
            self.log_restored();
        }
        cx.notify();
    }

    /// 刷新报告的最后一段：「已恢复 X 个展开目录、Y 项选中」。
    ///
    /// 数字由界面拼在标签后面（文案里不放占位符）。界面路径在 `restore_after_refresh`
    /// 里调，dump 的诊断刷新在 `diag_refresh` 里调 —— 后者走 `rebuild`，
    /// 不经过投影批次的收尾，**不补这一句判据就永远看不到它**。
    fn log_restored(&mut self) {
        let Some((got, dirs)) = self.active_doc().map(|d| (d.sel.len(), d.expanded.len())) else {
            return;
        };
        // 0 个目录、0 项选中：没有现场可贴，别往日志里塞一行"已恢复 0 个…"。
        if got == 0 && dirs == 0 {
            return;
        }
        let head = self.i18n.t(keys::LOG_REFRESH_RESTORED).to_string();
        let dirs_unit = self.i18n.t(keys::LOG_REFRESH_DIRS).to_string();
        let sel_unit = self.i18n.t(keys::LOG_REFRESH_SELECTED).to_string();
        let line = format!("{head} {dirs} {dirs_unit}、{got} {sel_unit}");
        self.log_op(line);
    }

    /// 展开所有目录（工具栏「展开」/ 菜单「展开所有」`Ctrl+Shift+E`）。
    ///
    /// 只改展开集，行由 `start_projection` 重算——二十万行不能在主线程展平。
    pub(crate) fn expand_all(&mut self, cx: &mut Context<Self>) {
        {
            let Some(doc) = self.active_doc_mut() else {
                return;
            };
            let Some(tree) = doc.tree.clone() else {
                return;
            };
            doc.expanded.expand_all(&tree.root);
        }
        self.start_projection_keep(cx);
        cx.notify();
    }

    /// 收起所有目录（`Ctrl+Shift+C`）。
    pub(crate) fn collapse_all(&mut self, cx: &mut Context<Self>) {
        {
            let Some(doc) = self.active_doc_mut() else {
                return;
            };
            doc.expanded.collapse_all();
        }
        self.start_projection_keep(cx);
        cx.notify();
    }

    /// 展开 / 折叠**右键点中的那一支**（04-§5.2.1 树操作）。
    ///
    /// 对象口径（搭档定）：目录 = 它自己；文件 = 父目录；**顶层文件无效**
    /// （父是根，展开根等于全部展开，那不是用户点这一行想要的结果）。
    pub(crate) fn expand_this(&mut self, cx: &mut Context<Self>) {
        self.subtree_op(true, cx);
    }

    pub(crate) fn collapse_this(&mut self, cx: &mut Context<Self>) {
        self.subtree_op(false, cx);
    }

    fn subtree_op(&mut self, expand: bool, cx: &mut Context<Self>) {
        let Some(row) = self.ctx_row else {
            return;
        };
        let Some(doc) = self.active_doc() else {
            return;
        };
        let rows = doc.rows.clone();
        let Some(r) = rows.get(row) else {
            return;
        };
        // 文件 → 父目录；顶层文件（rel_path 里没有 '/'）→ 不做。
        let rel = if r.is_dir {
            r.rel_path.clone()
        } else {
            match r.rel_path.rsplit_once('/') {
                Some((parent, _)) => parent.to_string(),
                None => return,
            }
        };
        let Some(tree) = doc.tree.clone() else {
            return;
        };
        let Some(node) = pc_core::find_node(&tree.root, &rel) else {
            return;
        };
        {
            let Some(doc) = self.active_doc_mut() else {
                return;
            };
            if expand {
                doc.expanded.expand_subtree(node);
            } else {
                doc.expanded.collapse_subtree(node);
            }
        }
        self.start_projection_keep(cx);
        cx.notify();
    }

    /// F7 / Shift+F7：在**差异行全集**里前进 / 后退（P3）。
    ///
    /// 取数是"这一行自身是差异"（`verdict.status.is_difference()`）：
    /// **较新 / 较旧 / 独有 / 特别差异全算**。早先只收特别差异，于是
    /// "差异 56 / 独有 185 / 特别 0"的目录按下去只说"没有特别差异项"——
    /// 菜单写着「下一个差异」，取数就得是差异（2026-11-05 搭档实报）。
    /// 特别差异是差异的子集，Suspect 又落在 `verdict.status` 上，所以一并被覆盖。
    ///
    /// **集合来自整棵树，不受折叠影响**：折叠着的命中项也要能跳到，
    /// 跳之前只展开它那一支（`Expanded::reveal`）。行号是展开之后再算的。
    pub(crate) fn navigate_difference(&mut self, backward: bool, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else {
            return;
        };
        let Some(tree) = doc.tree.clone() else {
            return;
        };
        let filter = doc.filter;
        let hits: Vec<(String, pc_core::RowKind)> = pc_core::collect_differences(&tree.root, filter)
            .into_iter()
            .map(|n| (n.rel_path.clone(), n.kind))
            .collect();
        if hits.is_empty() {
            let line = self.i18n.t(keys::LOG_NAV_DIFF_NONE).to_string();
            self.log_op(line);
            cx.notify();
            return;
        }
        let cur = self.diff_nav.as_ref().and_then(|k| {
            hits.iter()
                .position(|(rel, kind)| rel == k.rel() && kind.key() == k.kind())
        });
        let n = hits.len();
        // 越界环绕（旧栈 `NavigateSpecialDiff`）：到端点后再按，回另一端并说明一句。
        let (next, wrapped) = if backward {
            match cur {
                Some(0) | None => (n - 1, cur.is_some()),
                Some(i) => (i - 1, false),
            }
        } else {
            match cur {
                Some(i) if i + 1 < n => (i + 1, false),
                Some(_) => (0, true),
                None => (0, false),
            }
        };
        let (rel, kind) = hits[next].clone();
        let prev = self.diff_nav.clone();
        if let Some(key) = self.jump_to_node(&rel, kind, prev, cx) {
            self.diff_nav = Some(key);
        }
        if wrapped {
            let line = self.i18n.t(keys::LOG_NAV_WRAP).to_string();
            self.log_op(line);
        }
        cx.notify();
    }

    /// Ctrl+F：打开查找条（懒建），并预填上次的词。
    ///
    /// **位置与入口无关**：`Ctrl+F` 和菜单「查找文件名…」都落到同一条查找条上
    /// （2026-11-05 搭档定：两处弹出来必须一致，早先一个贴鼠标、一个在右上角）。
    pub(crate) fn open_find(&mut self, cx: &mut Context<Self>) {
        if self.find_box.is_none() {
            let theme = self.theme;
            let metrics = self.metrics;
            let family = self.content_family.clone();
            let size = self.content_size;
            let placeholder = self.i18n.t(keys::FIND_PLACEHOLDER).to_string();
            let seed = self.find_query.clone();
            let field = cx.new(|cx| {
                let mut f = crate::input::TextField::new(
                    theme,
                    metrics,
                    family,
                    size,
                    // 宽度交给外面那层容器定：查找条的输入框要跟着窗口宽走，
                    // 在这里写死一个像素值，缩放窗口之后框和按钮就会错位。
                    None,
                    cx,
                );
                f = f.placeholder(placeholder);
                if !seed.is_empty() {
                    f.set_text(seed, cx);
                }
                f
            });
            self.find_box = Some(field);
        }
        cx.notify();
    }

    /// 再按一次 `Ctrl+F`（或菜单同一项）＝收起。
    ///
    /// 只给**命令入口**用：输入框里按 Ctrl+F 与在表格上按是同一件事，
    /// 所以这里必须是"开/关"，不然用户按两下就得靠鼠标去点叉。
    pub(crate) fn toggle_find(&mut self, cx: &mut Context<Self>) {
        if self.find_box.is_some() {
            self.close_find(cx);
        } else {
            self.open_find(cx);
        }
    }

    /// 收起查找条（叉按钮 / `Esc` 键共用这一个动作）。
    pub(crate) fn close_find(&mut self, cx: &mut Context<Self>) {
        if self.find_box.take().is_some() {
            cx.notify();
        }
    }

    /// F3 / Shift+F3：按当前查找词前进 / 后退。
    pub(crate) fn find_step(&mut self, backward: bool, cx: &mut Context<Self>) {
        let needle = self.current_find_text(cx);
        if needle.is_empty() {
            // 还没查过：等于「查找文件名…」（04-§5.2）。
            self.open_find(cx);
            return;
        }
        self.run_find(&needle, backward, false, cx);
    }

    /// 诊断：按一个键（`up` / `down` / `ctrl-a`）。
    ///
    /// **走的是界面同一条分派函数**（`compare_key`），不是另写一份逻辑 ——
    /// 否则判据绿了、界面上照样按不动（这正是这次两个 bug 的形态）。
    pub(crate) fn diag_key(&mut self, spec: &str, cx: &mut Context<Self>) {
        let (key, control) = match spec {
            "up" => ("up", false),
            "down" => ("down", false),
            "enter" => ("enter", false),
            "left" => ("left", false),
            "right" => ("right", false),
            "ctrl-a" => ("a", true),
            // 查找条的两颗键：判据要能验"Ctrl+F 与菜单点出来是不是同一个位置"、
            // "Esc 收得掉"。走的是同一条 `compare_key` —— 与界面上按下去没有分别。
            "ctrl-f" => ("f", true),
            "esc" => ("escape", false),
            _ => return,
        };
        let modifiers = if control {
            Modifiers {
                control: true,
                ..Default::default()
            }
        } else {
            Modifiers::default()
        };
        let ev = KeyDownEvent {
            keystroke: Keystroke {
                modifiers,
                key: key.to_string(),
                key_char: None,
            },
            is_held: false,
        };
        self.compare_key(&ev, cx);
    }

    /// 诊断：填词并立刻查（等价"Ctrl+F 输入 + 回车"）。
    pub(crate) fn diag_find(&mut self, needle: &str, cx: &mut Context<Self>) {
        self.find_query = needle.to_string();
        self.run_find(needle, false, true, cx);
    }

    /// 回车提交：从第一个命中起（旧栈「从第一项命中起」）。
    pub(crate) fn find_submit(&mut self, cx: &mut Context<Self>) {
        let needle = self.current_find_text(cx);
        if needle.is_empty() {
            return;
        }
        self.run_find(&needle, false, true, cx);
    }

    fn current_find_text(&mut self, cx: &mut Context<Self>) -> String {
        if let Some(b) = &self.find_box {
            let t = b.read(cx).text().trim().to_string();
            if !t.is_empty() {
                return t;
            }
        }
        self.find_query.trim().to_string()
    }

    /// 真正跑一次查找。`from_first` = 从第一个命中起（回车），否则接着上一次。
    fn run_find(
        &mut self,
        needle: &str,
        backward: bool,
        from_first: bool,
        cx: &mut Context<Self>,
    ) {
        self.find_query = needle.to_string();
        let Some(doc) = self.active_doc() else {
            return;
        };
        let Some(tree) = doc.tree.clone() else {
            return;
        };
        let filter = doc.filter;
        let hits: Vec<(String, pc_core::RowKind)> =
            pc_core::collect_by_name(&tree.root, filter, needle)
                .into_iter()
                .map(|n| (n.rel_path.clone(), n.kind))
                .collect();
        if hits.is_empty() {
            let line = self.i18n.t(keys::LOG_FIND_NONE).to_string();
            self.log_op(line);
            cx.notify();
            return;
        }
        let cur = if from_first {
            None
        } else {
            self.find_nav.as_ref().and_then(|k| {
                hits.iter()
                    .position(|(rel, kind)| rel == k.rel() && kind.key() == k.kind())
            })
        };
        let n = hits.len();
        let (next, wrapped) = if backward {
            match cur {
                Some(0) | None => (n - 1, cur.is_some()),
                Some(i) => (i - 1, false),
            }
        } else {
            match cur {
                Some(i) if i + 1 < n => (i + 1, false),
                Some(_) => (0, true),
                None => (0, false),
            }
        };
        let (rel, kind) = hits[next].clone();
        let prev = self.find_nav.clone();
        if let Some(key) = self.jump_to_node(&rel, kind, prev, cx) {
            self.find_nav = Some(key);
        }
        if wrapped {
            let line = self.i18n.t(keys::LOG_NAV_WRAP).to_string();
            self.log_op(line);
        }
        cx.notify();
    }

    /// 跳到一个节点：展开祖先 → 认回行号 → 置于选中 → 不可见才滚。
    ///
    /// 返回新落点的**行身份**（找不到行就 `None`）。
    fn jump_to_node(
        &mut self,
        rel: &str,
        kind: pc_core::RowKind,
        prev: Option<crate::selection::Key>,
        cx: &mut Context<Self>,
    ) -> Option<crate::selection::Key> {
        let (rows, index, batches) = {
            let doc = self.active_doc_mut()?;
            let tree = doc.tree.clone()?;
            doc.expanded.reveal(&tree.root, rel);
            // 折叠着的命中项现在才进行集——**行号必须在展开之后算**。
            let batches = doc.refresh_rows();
            let rows = doc.rows.clone();
            let index = rows
                .iter()
                .position(|r| r.rel_path == rel && r.row_kind == kind)?;

            // **落点侧别跟着内容走**（2026-11-05 搭档实报两个问题，同一个根）：
            // 1. 光标行只亮目标侧，跳到"这一侧是占位"的行（左独有 / 右独有 /
            //    类型冲突拆行）时，屏幕上**一格都不亮** —— 看着像没找到差异；
            // 2. `spot` 只在"这一侧真有项"时写选中，于是光标飘到那里、选中却没落下
            //    （判据读 dump 有选中，用户界面看不到，因为落的是空侧）。
            // 所以跳转时把目标侧切到**这一行有内容的那一侧**：光标有载体、选中也落得下。
            // 两侧都有项时保持用户原来的目标侧，不擅自改。
            let cur = doc.sel.target_side();
            let row = &rows[index];
            let side = if row.present(cur.is_left()) {
                cur
            } else if row.present(!cur.is_left()) {
                cur.other()
            } else {
                cur
            };
            doc.sel.set_target_side(side);
            doc.sel.spot(rows.as_slice(), index, prev.as_ref());
            (rows, index, batches)
        };
        self.project_batches = batches;
        // **滚进视野**（04-§5.2 跳转四步的最后一步）。
        self.scroll_row_into_view(index);
        cx.notify();
        rows.get(index).map(crate::selection::Key::of)
    }

    /// 把第 `index` 行滚进视野。**已经在视野里就不动**（用户手滑过的地方不被抢）。
    ///
    /// 必须走 `UniformListScrollHandle::scroll_to_item`。**不能用 `base_handle`**：
    /// 那是 `overflow_y_scroll` 容器那条路 —— `ScrollHandle::scroll_to_item` 只往
    /// `active_item` 里写一笔，等 `Scrollable` 在 prepaint 时消费；而 `uniform_list`
    /// 自己排、自己画，只认句柄上的 `deferred_scroll_to_item`。写错那一句不会报错，
    /// 表现就是"查找/跳转定位到了，视图却不动，得自己往下翻"
    /// （2026-11-05 搭档实报）。
    ///
    /// 策略取 `Center`：非严格滚动下只有"看不见"才动，要动就尽量居中，
    /// 命中行上下都留出上下文——贴在视口最上沿会让人以为"就这一行"。
    fn scroll_row_into_view(&self, index: usize) {
        self.compare_scroll
            .scroll_to_item(index, gpui::ScrollStrategy::Center);
    }

    /// 交换左右路径（工具栏「交换」/ 地址栏 ⇄ / `Ctrl+Shift+X` 三条入口同一动作）。
    ///
    /// 走 `start_scan` 而不是就地换两个字段：两侧换了之后**树要整棵重扫**
    /// （配对是按"左对右"算的，互换之后"较新"的方向全反）。
    pub(crate) fn swap_sides(&mut self, cx: &mut Context<Self>) {
        let fs = self.fs.clone();
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        doc.swap(fs.as_ref());
        self.remember_active(pc_platform::clock::unix_now());
        let line = self.i18n.t(keys::LOG_OP_SWAP).to_string();
        self.log_op(line);
        self.start_scan(cx);
        cx.notify();
    }

    /// 把一侧输入框的显示文字设成 `text`（不动路径）。
    fn set_addr_text(&self, side: Side, text: &str, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else {
            return;
        };
        let idx = if side == Side::Left { 0 } else { 1 };
        if let Some(inp) = &doc.addr_inputs[idx] {
            let want = text.to_string();
            inp.update(cx, |f, cx| f.set_text(want.clone(), cx));
        }
    }

    /// 地址栏回车：把这个框里的路径提交上去。
    ///
    /// 四条口径：
    /// - **空串 = 放弃编辑**（还原成当前路径），不是"把这一侧清空"——清空一侧
    ///   该由重选路径来做，不该被一个误触的回车做掉；
    /// - 规范化走 `session_store::norm_path`（去尾部斜杠）：与"历史记录认不认得
    ///   是同一条会话"用同一把尺子，否则 `D://Tools//` 会攒出一条新记录；
    /// - 与当前路径相同就只还原文本、**不重扫**（用户只是点了一下回车）；
    /// - 路径**用不了就当场弹提示、不落盘**（2026-11-07 搭档定，方案一）：
    ///   以前是照设 + 框里红字，句子和路径抢同一条框，路径一长就糊成一团。
    ///   现在框里只有用户自己打的字，错误由弹窗说清楚；改对了再回车才生效。
    pub(crate) fn commit_addr(&mut self, side: Side, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else {
            return;
        };
        let idx = if side == Side::Left { 0 } else { 1 };
        let Some(inp) = doc.addr_inputs[idx].clone() else {
            return;
        };
        let raw = inp.read(cx).text();
        let path = pc_core::session_store::norm_path(&raw);
        let kind = doc.kind;
        let current = if side == Side::Left {
            doc.left.clone()
        } else {
            doc.right.clone()
        };
        if path.is_empty() || path == current {
            self.set_addr_text(side, &current, cx);
            cx.notify();
            return;
        }
        let fs = self.fs.clone();
        // **先试算，再落盘**：不合法就不提交（2026-11-07 搭档定的方案一）。
        //
        // 以前是先 `set_side` 再靠框里的红字说明"这个路径不存在"——那句话和
        // 路径文字挤在同一条框里，路径一长就糊成一团。现在错误走弹窗，
        // 地址栏只负责显示路径本身。
        //
        // 拦的只有"真的不能用"的三种（没填 / 不存在 / 类型不对）；
        // `NotText` 与 `loaded()` 同口径**不拦**，只记一行日志（用户可能就是
        // 要打开那个老编码文件）。
        let problem = doc.problem_if_side_were(fs.as_ref(), side, &path);
        if let Some(p) = problem.filter(|p| {
            matches!(
                p,
                PathProblem::Empty | PathProblem::Missing | PathProblem::WrongKind
            )
        }) {
            // 路径框保持编辑态、文字不动（用户可以直接改）；焦点本来就在框里，
            // 这里不抢也不放，只把提示摆出来。
            self.show_prompt(
                pc_core::PromptRequest::message(keys::PROMPT_BAD_PATH_TITLE, p.key(kind))
                    .with_note(path.clone()), cx);
            // 提示框关掉之后把焦点还回来（见 `Shell::refocus_after_reject`）：
            // 否则框里那串被打回的字会被"没聚焦就同步"的逻辑抹成原路径。
            self.reject_refocus = Some(inp.read(cx).focus_handle());
            cx.notify();
            return;
        }
        self.reject_refocus = None;
        if let Some(doc) = self.active_doc_mut() {
            doc.set_side(fs.as_ref(), side, &path);
        }
        // 不拦但要说出来：不然"看着不像文本"这句提示就凭空消失了。
        if problem == Some(PathProblem::NotText) {
            let text = self.i18n.t(PathProblem::NotText.key(kind)).to_string();
            self.log_op(text);
        }
        // 回填规范化后的路径：用户可能输了 `D://Tools//`，框里应当显示它被认成什么。
        self.set_addr_text(side, &path, cx);
        // 换了路径 = 用了一次这条会话：自动保存要跟上（与「浏览」按钮同一条路）。
        self.remember_active(pc_platform::clock::unix_now());
        self.push_mru(&path, cx);
        self.start_scan(cx);
        cx.notify();
    }

    /// 打开地址栏的 MRU 下拉。`side` = 选中之后填哪一侧。
    pub(crate) fn open_mru_flyout(&mut self, x: f32, y: f32, side: Side, cx: &mut Context<Self>) {
        // 同一时刻只开一个浮层（三个下拉互相盖住，点哪层都别扭）。
        self.close_filter_flyout();
        self.close_menu();
        self.mru_flyout = Some((x, y, side));
        cx.notify();
    }

    pub(crate) fn close_mru_flyout(&mut self) {
        self.mru_flyout = None;
    }

    /// 画地址栏 MRU 下拉。`None` = 没开。
    ///
    /// 内容就是 `self.path_mru`（最近在前，最多 20 条）。点一条 = 填进那一侧
    /// 并**立即提交**（与手输回车同一条路：`commit_addr`），所以"选一条"之后
    /// 该有的动作（重扫、自动保存、标签名）一个都不少。
    pub(crate) fn mru_flyout_overlay(
        &self,
        theme: Theme,
        metrics: crate::Metrics,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (fx, fy, side) = self.mru_flyout?;
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();
        let card_w = mru_card_w(small);

        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .p_1()
            .w(px(card_w))
            .overflow_hidden()
            .bg(rgb(theme.color(Role::SurfaceRaised)))
            .border_1()
            .border_color(rgb(theme.color(Role::Border)))
            .rounded_md()
            .text_size(px(small))
            .text_color(rgb(theme.color(Role::TextPrimary)));

        if self.path_mru.is_empty() {
            card = card.child(
                div()
                    .px_2()
                    .py_1()
                    .text_color(rgb(theme.color(Role::TextDisabled)))
                    .child(self.i18n.t(keys::ADDR_MRU_EMPTY).to_string()),
            );
        }
        for path in &self.path_mru {
            let p = path.clone();
            let pick = cx.listener(
                move |this: &mut Shell,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    this.close_mru_flyout();
                    this.set_addr_text(side, &p, cx);
                    this.commit_addr(side, cx);
                    cx.notify();
                },
            );
            card = card.child(
                div()
                    .px_2()
                    .h(px(small * 1.7))
                    .flex()
                    .items_center()
                    .rounded(px(3.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    // 路径用内容字体：它是"数据"，与框里那句同一种写法。
                    .font_family(self.content_family.clone())
                    .text_size(px(self.content_size))
                    .child(path.clone())
                    .on_mouse_down(MouseButton::Left, pick),
            );
        }

        let view = window.viewport_size();
        let win_w = f32::from(view.width);
        let left = fx.min((win_w - card_w - gap).max(0.0));
        let down = fy.max(0.0);

        let dismiss_left = cx.listener(
            |this: &mut Shell,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<Shell>| {
                this.close_mru_flyout();
                cx.notify();
            },
        );
        let dismiss_right = cx.listener(
            |this: &mut Shell,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<Shell>| {
                this.close_mru_flyout();
                cx.notify();
            },
        );
        let overlay = div()
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .occlude()
            .on_mouse_down(MouseButton::Right, dismiss_right)
            .on_mouse_down(MouseButton::Left, dismiss_left)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .items_start()
                    .pl(px(left))
                    .child(div().w(px(1.0)).h(px(down)))
                    .child(card.flex_none()),
            );
        Some(deferred(overlay).with_priority(21).into_any_element())
    }

    /// 记一条 MRU：去重、最近在前、最多 20 条。
    ///
    /// 用 `EqIgnoreCase`（只对 ASCII 生效，Windows 路径的盘符/目录名大小写本来就不敏感）；
    /// 中文路径没有大小写概念，退化成精确比较，正好也不会误合并。
    pub(crate) fn push_mru(&mut self, path: &str, cx: &mut Context<Self>) {
        let p = pc_core::session_store::norm_path(path);
        if p.is_empty() {
            return;
        }
        self.path_mru.retain(|x| !x.eq_ignore_ascii_case(&p));
        self.path_mru.insert(0, p);
        self.path_mru.truncate(pc_core::state::MAX_PATH_MRU);
        cx.notify();
    }

    /// 地址栏 Esc：放弃这次编辑，把框里的文字还原成当前路径。
    pub(crate) fn revert_addr(&mut self, side: Side, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else {
            return;
        };
        let current = if side == Side::Left {
            doc.left.clone()
        } else {
            doc.right.clone()
        };
        // `Esc` = 放弃这次编辑（不是"接受一个错值"）：标记一起清掉，
        // 下一帧的同步逻辑照常把框里的字对齐到真实路径。
        self.reject_refocus = None;
        self.set_addr_text(side, &current, cx);
        cx.notify();
    }

    /// 地址栏（04-§7.1）：**旧栈的单行布局**。
    ///
    /// ```text
    /// 左: [D:\Tools\…▾] [浏览…]    [⇄]    右: [G:\Tools\…▾] [浏览…]
    /// ```
    ///
    /// 三条都是踩过的：
    /// 1. **单行、左右各一半**（两个 `flex_1`），不是上下两行。旧栈
    ///    `TFolderPage.LayoutAddressBar` 就是按"半宽 − 标签 − 浏览按钮"算的；
    ///    两行形态在 640 宽的窗口里把地址栏顶到 60px 高，表格白少三行。
    /// 2. **标签与浏览按钮按字号量宽**（`small * 2.9` / 内容 + 内边距），不写死像素。
    ///    定稿 04-§7.1 明写这条：英文 `Left:` / `Browse...` 比中文长，写死 26px
    ///    会被裁成 `Lef`（旧栈截图当场撞过）。两侧取同一宽度，左右两栏才对得齐。
    /// 3. 路径框是**下拉框的样子**（边框 + 底色 + 右端三角）但这一版还不能编辑：
    ///    点它给一句说明。做成"看着能输入、点了没反应"比没有这个框更糟。
    fn address_bar(
        &self,
        theme: Theme,
        metrics: crate::Metrics,
        window: &Window,
        doc: &CompareDoc,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();
        let pad = metrics.cell_padding_x.value();
        // 标签宽度 = **文字本身多宽**（取两侧的较大者，好让左右两栏对齐）。
        //
        // 原来写的是 `small * 2.9`（两个字宽 + 一点余量）：中文「左」只有半个宽，
        // 那个常数就等于凭空塞了一格半的空白，再加上框与标签之间的间距，
        // 文字离输入框远得像两件事（2026-11-07 搭档实报）。
        // 英文 "Left"/"Right" 比中文宽，所以仍然取两者的最大值，不各算各的。
        let label_w = [keys::HOME_LEFT, keys::HOME_RIGHT]
            .into_iter()
            .map(|k| crate::toolbar::text_width(&self.i18n.t(k), small))
            .fold(0.0_f32, f32::max)
            + small * 0.2;
        let box_h = small * 2.0;

        // ⇄ 只在文件夹比较页出现（04-§7.1：交换按钮仅文件夹比较）。
        let show_swap = doc.kind == ModuleKind::Folder;

        let mut row = div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .flex_none()
            .gap(px(gap))
            .px(px(pad * 2.5))
            .py(px(gap / 2.0))
            .border_b_1()
            .border_color(rgb(theme.color(Role::Divider)));

        for side in [Side::Left, Side::Right] {
            let (label_key, path, problem) = match side {
                Side::Left => (keys::HOME_LEFT, &doc.left, doc.left_problem),
                Side::Right => (keys::HOME_RIGHT, &doc.right, doc.right_problem),
            };
            let shown = if path.is_empty() {
                self.i18n.t(keys::CMP_NO_PATH).to_string()
            } else {
                path.clone()
            };
            // 只留颜色，不留句子（句子改走弹窗与表格区占位，见 `commit_addr`）。
            let path_color = match problem {
                None => Role::TextPrimary,
                Some(PathProblem::Empty) => Role::TextDisabled,
                Some(_) => Role::Danger,
            };

            // 浏览：系统对话框是**阻塞**的，这一帧会停在调用里直到用户选完。
            // 这是刻意的——它本来就是模态交互，主窗此刻也不该接受输入。
            let browse = cx.listener(
                move |this: &mut Shell,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    let kind = this
                        .active_doc()
                        .map(|d| d.kind)
                        .unwrap_or(ModuleKind::Folder);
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
                        // 换了一侧就重扫：旧树已经作废（`set_side` 里清的）。
                        this.start_scan(cx);
                    }
                    cx.notify();
                },
            );
            // 路径框：**真输入框**（P5）。走 `TextField` 就自动接上平台 IME
            // （`marked` 那段组字、光标、选区全在它里面），不再自己写一套键盘处理。
            let idx = if side == Side::Left { 0 } else { 1 };
            let input = doc.addr_inputs[idx].clone();
            // 回车提交 / Esc 还原。挂在**外层容器**上而不是输入框上：
            // `TextField` 自己的 `on_key` 只管编辑（enter 在单行模式下不处理），
            // 冒泡到这里再决定"这一下回车是什么意思"。
            let addr_key = cx.listener(
                move |this: &mut Shell,
                      ev: &KeyDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    match ev.keystroke.key.as_str() {
                        "enter" => {
                            this.commit_addr(side, cx);
                            // **必须掐断**：不拦的话这一下回车还会被表格当成
                            // "重命名 / 进入目录"，等于一次回车干了两件事。
                            cx.stop_propagation();
                        }
                        "escape" => {
                            this.revert_addr(side, cx);
                            cx.stop_propagation();
                        }
                        _ => {}
                    }
                },
            );

            // 拖一个路径到框上 = 填进这一侧并提交（P5）。
            //
            // 窗口级的拖放只认"两个路径"（拖两个才是"想比这两样"），
            // 拖到某个框上则有明确的归属：就是要换这一侧。
            let addr_drop = {
                let weak = cx.entity().downgrade();
                move |paths: &ExternalPaths, _w: &mut Window, cx: &mut App| {
                    let files: Vec<std::path::PathBuf> = paths.paths().to_vec();
                    let Some(first) = files.first().cloned() else {
                        return;
                    };
                    let text = first.to_string_lossy().replace('\\', "/");
                    weak.update(cx, |this: &mut Shell, cx| {
                        this.set_addr_text(side, &text, cx);
                        this.commit_addr(side, cx);
                        cx.notify();
                    })
                    .ok();
                }
            };
            let mut field = div()
                .flex_1()
                .min_w(px(0.0))
                .h(px(box_h))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(gap / 2.0))
                .px(px(pad))
                .rounded(px(3.0))
                .bg(rgb(theme.color(Role::Surface)))
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .overflow_hidden()
                .on_key_down(addr_key)
                .on_drop(addr_drop);
            match &input {
                Some(inp) => {
                    // 文字与路径同步：**没聚焦时才覆盖**。聚焦时用户可能正打到一半，
                    // 一覆盖就等于把他刚敲的字抹掉（这一条不写，表现是"打了一个字就没了"）。
                    let focused = inp.read(cx).focus_handle().is_focused(window);
                    // 被打回的那一串**不许被同步回去**：提示框开着（或刚关掉还没
                    // 还回焦点）的那几帧里 `focused` 是假的，照同步就等于把用户
                    // 刚打的字抹成原路径——他看到的会是自己没打过的内容。
                    let pending = self.reject_refocus.as_ref() == Some(&inp.read(cx).focus_handle());
                    if !focused && !pending && inp.read(cx).text() != shown {
                        inp.update(cx, |f, cx| f.set_text(shown.clone(), cx));
                    }
                    // ⚠ `overflow_hidden` 不能省：输入框里的文字只被外层裁到框边，
                    // 而三角就压在这条框里 —— 长路径会从三角底下透出来，
                    // 看着像"字重影"（2026-11-07 搭档实报）。裁在三角左边为止。
                    field = field.child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .child(inp.clone()),
                    );
                }
                // 极端情况（会话不是从 `open_compare` 建的）：退回只读文字，
                // 不让地址栏整块消失。
                None => {
                    field = field.child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .font_family(self.content_family.clone())
                            .text_size(px(self.content_size))
                            .text_color(rgb(theme.color(path_color)))
                            .child(shown),
                    );
                }
            }
            // **不再往框里塞错误句子**（2026-11-07 搭档定）：句子与路径抢同一条框，
            // 路径一长就糊成一团。错误改走两个出口——提交时的弹窗（`commit_addr`）、
            // 两侧都不可用时表格区的占位文案（`compare_page`）。这里只留红色路径文字，
            // 那是"这一侧有问题"的标记，不占额外位置。
            // 三角 = MRU 下拉（P5）。给它一个可点的小方块，光画个 6px 的三角
            // 是点不中的（工具栏那颗三角踩过同样的坑）。
            let open_mru = cx.listener(
                move |this: &mut Shell,
                      ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<Shell>| {
                    let (x, y) = (f32::from(ev.position.x), f32::from(ev.position.y));
                    // 卡片**右缘对齐框右缘**：点击点在三角里，框右缘 ≈ 点击点 + 一点；
                    // 宽度取 `mru_card_w` 那唯一一份算式（两处各写一份必漂）。
                    let left = x + small * 0.3 - mru_card_w(small);
                    this.open_mru_flyout(left, y, side, cx);
                },
            );
            field = field.child(
                div()
                    .flex_none()
                    .h_full()
                    .flex()
                    .items_center()
                    // 与输入框同底色：三角这一格是**压在文字上面的**，
                    // 透明底就等于让字从三角形里透出来。
                    .bg(rgb(theme.color(Role::Surface)))
                    .pl(px(small * 0.1))
                    .pr(px(small * 0.25))
                    .child(crate::paint::caret_down(
                        theme.color(Role::TextSecondary),
                        small * 0.5,
                    ))
                    .on_mouse_down(MouseButton::Left, open_mru),
            );

            let half = div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_row()
                .items_center()
                // 这一栏内部（标签 / 输入框 / 浏览）挨紧一点：标签是这一栏的
                // 前缀，不是独立的一格。外层的两栏间距仍然是 `gap`。
                .gap(px(small * 0.4))
                .child(
                    div()
                        .flex_none()
                        .w(px(label_w))
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextSecondary)))
                        .child(self.i18n.t(label_key).to_string()),
                )
                .child(field)
                .child(
                    // 浏览按钮：拖放照顾"手边有窗口"的人，这个按钮照顾
                    // "从我的电脑一层层点进去"的人。宽度由文字 + 内边距决定。
                    div()
                        .flex_none()
                        .h(px(box_h))
                        .flex()
                        .items_center()
                        .px(px(pad))
                        .rounded(px(3.0))
                        .bg(rgb(theme.color(Role::Surface)))
                        .border_1()
                        .border_color(rgb(theme.color(Role::Border)))
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::Accent)))
                        .child(self.i18n.t(keys::CMP_BROWSE).to_string())
                        .on_mouse_down(MouseButton::Left, browse),
                );
            row = row.child(half);

            // ⇄ 夹在左右两半中间（旧栈就是 `cAddrEdge + half` 这个位置）。
            if side == Side::Left && show_swap {
                let swap = cx.listener(
                    |this: &mut Shell,
                     _ev: &MouseDownEvent,
                     _w: &mut Window,
                     cx: &mut Context<Shell>| {
                        // 与工具栏「交换」同一条命令：两处各写一份动作就迟早不一样。
                        this.run_command(pc_core::command::CommandId::SwapSides, cx);
                        cx.notify();
                    },
                );
                row = row.child(
                    div()
                        .flex_none()
                        .w(px(box_h))
                        .h(px(box_h))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(3.0))
                        .bg(rgb(theme.color(Role::Surface)))
                        .border_1()
                        .border_color(rgb(theme.color(Role::Border)))
                        .child(crate::paint::tool_icon(
                            crate::paint::ToolIcon::Swap,
                            theme.color(Role::TextSecondary),
                            small,
                        ))
                        .on_mouse_down(MouseButton::Left, swap),
                );
            }
        }
        row.into_any_element()
    }

    /// 诊断：命令行指定视图过滤器（等价于点工具栏那三个按钮之一）。
    ///
    /// dump 模式没有事件循环可等，所以同步投影；界面走 `set_filter`（后台）。
    /// 诊断：`<相对路径>:<秒>` —— 把该行基线前移 N 秒。
    ///
    /// 等价于"上次载入时这个文件是 N 秒前的样子，之后被改过"。
    /// 进程内造不出"改文件"，所以直接改基线——判的是比较逻辑，不是读盘。
    /// 诊断：`<left|right>:<路径>` —— 等价"打进地址栏 + 回车"。
    ///
    /// 走 `commit_addr`：判据验的就是那一条路（规范化、重扫、自动保存、MRU）。
    /// 键盘输入本身由 `TextField` 的 IME 通路负责，`s24a` 已经单独验过；
    /// 这里替的是"回车那一下"——判据合成不了真的按键。
    pub(crate) fn diag_addr(&mut self, spec: &str, cx: &mut Context<Self>) {
        let Some((side, path)) = spec.split_once(':') else {
            return;
        };
        let side = if side.eq_ignore_ascii_case("right") {
            Side::Right
        } else {
            Side::Left
        };
        self.set_addr_text(side, path, cx);
        self.commit_addr(side, cx);
    }

    pub(crate) fn diag_touch(&mut self, spec: &str) {
        let Some((rel, secs)) = spec.rsplit_once(':') else {
            return;
        };
        let Ok(n) = secs.parse::<i64>() else {
            return;
        };
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        let delta = n.saturating_mul(1_000_000_000);
        for kind in [pc_core::RowKind::Both, pc_core::RowKind::ConflictLeft, pc_core::RowKind::ConflictRight] {
            if let Some(v) = doc.baseline.get_mut(&(rel.to_string(), kind)) {
                v.0 = v.0.saturating_sub(delta);
                v.1 = v.1.saturating_sub(delta);
            }
        }
    }

    /// 诊断：`<相对路径>:<秒>` —— 把已登记的首疑时间推 N 秒。
    ///
    /// 等价于"这一侧被同步成了另一个时间"：下次刷新 |now - orig| ≠ 0，
    /// 旧登记就压不住结论了（该解除）。
    pub(crate) fn diag_shift_orig(&mut self, spec: &str) {
        let Some((rel, secs)) = spec.rsplit_once(':') else {
            return;
        };
        let Ok(n) = secs.parse::<i64>() else {
            return;
        };
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        let delta = n.saturating_mul(1_000_000_000);
        for kind in [
            pc_core::RowKind::Both,
            pc_core::RowKind::ConflictLeft,
            pc_core::RowKind::ConflictRight,
        ] {
            if let Some(v) = doc.marks.get_mut(&(rel.to_string(), kind)) {
                *v = v.saturating_add(delta);
            }
        }
    }

    /// 诊断：按一次 F5（dump 模式下同步重建，界面走 `refresh_now`）。
    ///
    /// 收尾那两步（账目 / 日志）走的是**与界面同一份**：`adopt_outcome` 与 `log_refresh`。
    /// 早先这里只调 `rebuild`，日志一行都没有 —— 判据看得到"标记还在"，
    /// 看不到"这次刷新报了几项"，也就验不了"新检出 / 仍然可疑分开报"。
    pub(crate) fn diag_refresh(&mut self) {
        let fs = self.fs.clone();
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        let batches = doc.rebuild(fs.as_ref());
        self.project_batches = batches;
        self.log_refresh();
        // dump 走的 `rebuild` 不经过投影批次收尾，补上与界面同一句"已恢复…"。
        self.log_restored();
    }

    /// 诊断：执行一次展开族动作。`all` / `collapse` / `+rel` / `-rel`。
    ///
    /// dump 模式没有事件循环可等，所以直接改展开集 + 同步重算行；
    /// 界面路径走 `expand_all` 那几条（后台投影）。
    pub(crate) fn diag_expand_op(&mut self, op: &str) {
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        let Some(tree) = doc.tree.clone() else {
            return;
        };
        match op {
            "all" => doc.expanded.expand_all(&tree.root),
            "collapse" => doc.expanded.collapse_all(),
            _ => {
                let (expand, rel) = if let Some(r) = op.strip_prefix('+') {
                    (true, r)
                } else if let Some(r) = op.strip_prefix('-') {
                    (false, r)
                } else {
                    return;
                };
                let Some(node) = pc_core::find_node(&tree.root, rel) else {
                    return;
                };
                if expand {
                    doc.expanded.expand_subtree(node);
                } else {
                    doc.expanded.collapse_subtree(node);
                }
            }
        }
        let batches = doc.refresh_rows();
        self.project_batches = batches;
    }

    pub(crate) fn diag_set_filter(&mut self, key: &str) {
        let Some(f) = pc_core::ViewFilter::ALL
            .iter()
            .copied()
            .find(|f| f.key() == key)
        else {
            return;
        };
        let batches = {
            let Some(doc) = self.active_doc_mut() else {
                return;
            };
            if doc.set_filter(f) {
                // **作废**版：换过滤器是"语义变了"，不能按行身份认回
                // （界面的 `set_filter` 走 `start_projection`，同样是作废）。
                doc.refresh_rows_void()
            } else {
                0
            }
        };
        self.project_batches = batches;
    }

    /// 诊断：按相对路径展开一行（判据用，等价于点它左边的 `±`）。
    ///
    /// 给 rel_path 而不是行号：行号会随折叠状态变，rel_path 不会——
    /// 判据里写 `--diag-toggle Addons` 就一直指同一个目录。
    /// 诊断：按规格"点"一行（P0 判据用）。
    ///
    /// 规格 `<行号>:<left|right>[:ctrl|shift]`；`reset` 表示"重排一次行集"
    /// （用来验"行集重排后选中整体作废"）。
    /// 排队一段诊断选中动作（P0 判据用）。
    ///
    /// dump 模式是**同步**投影（`refresh_rows`），当场就能跑；
    /// 界面模式要等后台投影的最后一批落地，否则刚选中就被"重排作废"清掉。
    pub(crate) fn queue_diag_select(&mut self, specs: Vec<String>, cx: &mut Context<Self>) {
        if specs.is_empty() {
            return;
        }
        if self.dump_mode {
            for s in specs {
                self.diag_select(&s, cx);
            }
        } else {
            self.pending_diag_select = specs;
        }
    }

    /// 排队一段诊断导航（`next` / `prev` 序列）。
    ///
    /// 与 `queue_diag_select` 同一个理由：界面模式下开窗那一刻**还没有行集**
    /// （扫描在后台），当场跳什么都命中不了。dump 模式是同步投影，直接跑。
    pub(crate) fn queue_diag_nav(&mut self, ops: Vec<String>, cx: &mut Context<Self>) {
        if ops.is_empty() {
            return;
        }
        if self.dump_mode {
            for op in ops {
                self.navigate_difference(op == "prev", cx);
            }
        } else {
            self.pending_diag_nav = ops;
        }
    }

    /// 排队一次复制诊断（同上）：行集齐了才选得到东西。
    pub(crate) fn queue_diag_copy(
        &mut self,
        src_left: bool,
        mode: pc_core::ConflictMode,
        cx: &mut Context<Self>,
    ) {
        if self.dump_mode {
            self.run_select(pc_core::SelectMode::All, cx);
            self.copy_to_other(src_left, mode, cx);
        } else {
            self.pending_diag_copy = Some((src_left, mode));
        }
    }

    /// 排队一次对齐类诊断（同上）：行集齐了才有得选。
    pub(crate) fn queue_diag_align(&mut self, spec: String, cx: &mut Context<Self>) {
        if self.dump_mode {
            self.run_diag_align(&spec, cx);
        } else {
            self.pending_diag_align = Some(spec);
        }
    }

    /// 排队一次资源管理器诊断（`--diag-ctx <行>:<left|right>:<open|reveal|menu>`）。
    ///
    /// 为什么要有它：右键菜单是自绘的，脚本**点不到第 19、20 项**；而这两项只有在
    /// "那一列真有这一项"时才可点，所以"点中右列时开的是右侧那份"这种判据
    /// 只能靠把菜单摆出来、再读 dump 里的条目与落点。
    pub(crate) fn queue_diag_ctx(&mut self, spec: String, cx: &mut Context<Self>) {
        if self.dump_mode {
            self.run_diag_ctx(&spec, cx);
        } else {
            self.pending_diag_ctx = Some(spec);
        }
    }

    /// 跑一次右键菜单诊断。段与段之间用 `;` 分隔，**按顺序**执行，
    /// 所以"先记左侧、再与另一个目录比"这种两步动作能在同一个进程里跑完
    /// （`folder_left` 是内存状态，拆成两次起进程就丢了）。
    ///
    /// 每段走**与点击同一条入口**：`open` 只摆菜单，`reveal` / `menu` / `pick-left` /
    /// `pair` 连动作一起走。
    pub(crate) fn run_diag_ctx(&mut self, spec: &str, cx: &mut Context<Self>) {
        for one in spec.split(';') {
            let mut it = one.split(':');
            let row = it
                .next()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            let col = match it.next() {
                Some("right") => Side::Right,
                _ => Side::Left,
            };
            // 动作段可能自己带冒号（`exact:cmsb`），所以取**剩下全部**再拼回去。
            // 只取 `it.next()` 会把参数丢掉，表现是"诊断说勾了、dump 里一档都没勾"。
            let rest: Vec<&str> = it.collect();
            let act = if rest.is_empty() {
                "open".to_string()
            } else {
                rest.join(":")
            };
            // 位置用一个固定点：判据看的是**条目与落点**，不看菜单贴在哪儿。
            self.open_ctx_menu(col, 240.0, 120.0, row, cx);
            match act.as_str() {
                "reveal" => self.reveal_in_explorer(col, cx),
                "menu" => self.open_shell_menu(col, cx),
                // 第三族两步：记住左侧 → 与另一个目录比。
                "pick-left" => self.pick_folder_left(col, cx),
                "pair" => self.pair_folder_session(col, cx),
                // 第二族两步：记住第一项 → 与另一个文件比。
                // `pair-exact:<cmsb>[!]` 还能顺带指定开窗时勾哪几档。
                "pick-exact" => self.pick_exact_first(col, cx),
                _ if act == "pair-exact" || act.starts_with("pair-exact:") => {
                    let spec = act.strip_prefix("pair-exact:").unwrap_or("");
                    let (methods, stop) = parse_exact_spec(spec);
                    let diag = if methods.is_empty() && !stop {
                        None
                    } else {
                        Some((methods, stop))
                    };
                    self.pair_exact_diag(col, diag, cx);
                }
                // 人工标记（04-§11.10）：把点中那一对标成特别差异。
                // 与"在精确比较窗里比出不相同"走**同一个函数**（`mark_special_pair`），
                // 只是省掉了等结果——判据要的是"标了之后树/计数/刷新对不对"。
                "mark-special" => {
                    if let Some((rel, kind)) = self.ctx_row_identity() {
                        self.mark_special_pair(rel, kind, cx);
                    }
                }
                // 第二族一步：这一行两侧比。`exact:<cmsb>[!]` 指定勾哪几档、
                // 末尾的 `!` = 算第一条就取消（验"没轮到的行标已取消"）。
                // 不带冒号 = 只开窗、一档都不勾（验"开局四行都留空"）。
                _ if act == "exact" || act.starts_with("exact:") => {
                    let spec = act.strip_prefix("exact:").unwrap_or("");
                    let (methods, stop) = parse_exact_spec(spec);
                    if let Some((a, b)) = self.ctx_file_pair() {
                        let diag = if methods.is_empty() && !stop {
                            None
                        } else {
                            Some((methods, stop))
                        };
                        // 带上行身份：诊断这条要与用户点「与该行另一侧文件比较」**同一条路**，
                        // 否则"比出不相同 → 标特别差异"这一环在诊断里根本走不到。
                        let origin = self.ctx_row_identity();
                        self.open_exact_window_diag(a, b, origin, diag, cx);
                    }
                }
                _ => {}
            }
            if act != "open" {
                self.close_ctx_menu();
            }
        }
    }

    /// 跑一次对齐类诊断。`spec` 形如 `cut` / `copy` / `paste` / `delete` /
    /// `rename:<新名字>`（第二段用 `:` 隔开）。
    ///
    /// 走的是**界面同一条入口**（`clip_selected` / `paste_clip` / ...），不是
    /// 另写一份逻辑——否则判据绿了、界面上照样按不动（P7a 的两个 bug 就是这么来的）。
    pub(crate) fn run_diag_align(&mut self, spec: &str, cx: &mut Context<Self>) {
        let (op, arg) = spec.split_once(':').unwrap_or((spec, ""));
        match op {
            // 重命名只针对**一行**，而且必须是**选中**的那一行：
            // 光标 → 回车确认（这是真实用户的两步，`confirm_cursor_row` 就是那座桥）
            // → 改名。不能用 `Ctrl+A`：多选时改名是拒绝的，诊断会变成在测"拒线"。
            // 只进入编辑、不提交（截图与人工看效果用；判据用下面那个 `rename`）。
            "rename-open" => {
                self.move_cursor(1, cx);
                self.confirm_cursor_row(cx);
                self.rename_selected(cx);
            }
            "rename" => {
                // 已经有选中（脚本先走了 `--diag-select`）就用它；没有才补"光标 →
                // 回车确认"那两步——那才是真实用户把半步走成一步的路。
                if self.action_side().is_none() {
                    self.move_cursor(1, cx);
                    self.confirm_cursor_row(cx);
                }
                // 进入**行内编辑**，把新名字填进去，再走"回车提交"那条真实路径。
                self.rename_selected(cx);
                if let Some(e) = self.rename_edit.as_ref() {
                    let field = e.field.clone();
                    let text = arg.to_string();
                    field.update(cx, |f, cx| f.set_text(text, cx));
                }
                self.commit_rename(cx);
            }
            // 其余四条都要先有对象：`Ctrl+A` 那一套（**连目录一起选**，行级地基）。
            // 不用算法选择——它只选文件，测不到"整目录剪切"。
            _ => {
                self.select_all_rows(cx);
                match op {
                    "cut" => self.clip_selected(true, cx),
                    "copy" => self.clip_selected(false, cx),
                    "delete" => self.delete_selected(cx),
                    // 一条命令走完"跨侧粘贴"：装剪贴板（复制语义，不动源）→ 粘。
                    // **落点由选中决定**：这里选中的是左侧一批（多项）→ 镜像到右。
                    "paste" => {
                        self.clip_selected(false, cx);
                        self.paste_clip(cx);
                    }
                    // 走到"选中**恰好一项目录**"那条落点（`PasteDest::Into`）：
                    // 左表第一行（夹具里是目录）装进剪贴板 → 右表第一行（目录）粘贴。
                    // 这是 2026-11-08「只建文件夹、里面是空的」那个 bug 的现场：
                    // 树内子项的落点曾被重新算一遍，整棵树被拍平到落点根下。
                    "paste-into" => {
                        use crate::selection::{Key, SelSide};
                        // 用 `select_keys` 直接选，不依赖光标从哪儿起步
                        //（`move_cursor` 只在"已经有光标"时才可靠）。
                        let left = self
                            .active_doc()
                            .and_then(|d| {
                                d.rows
                                    .iter()
                                    .find(|r| r.left_disp != pc_core::SideDisp::None)
                                    .map(Key::of)
                            });
                        if let (Some(k), Some(doc)) = (left, self.active_doc_mut()) {
                            doc.sel
                                .select_keys([(k.rel().to_string(), k.kind())], SelSide::Left);
                            doc.sel.set_target_side(SelSide::Left);
                        }
                        self.clip_selected(false, cx);

                        let right = self
                            .active_doc()
                            .and_then(|d| {
                                d.rows
                                    .iter()
                                    .find(|r| r.right_disp != pc_core::SideDisp::None)
                                    .map(Key::of)
                            });
                        if let (Some(k), Some(doc)) = (right, self.active_doc_mut()) {
                            doc.sel
                                .select_keys([(k.rel().to_string(), k.kind())], SelSide::Right);
                            doc.sel.set_target_side(SelSide::Right);
                        }
                        self.paste_clip(cx);
                    }
                    // 剪切 + 粘贴（跨侧）：验证"整棵搬过去之后源才删"。
                    "cut-paste" => {
                        self.clip_selected(true, cx);
                        self.paste_clip(cx);
                    }
                    // 另一条路：**什么都没选**也要能粘（默认语义是"对齐到对侧"）。
                    "paste-empty" => {
                        self.clip_selected(false, cx);
                        if let Some(doc) = self.active_doc_mut() {
                            doc.sel.clear();
                        }
                        self.paste_clip(cx);
                    }
                    _ => {}
                }
            }
        }
    }

    /// 排队一个诊断查找词（同上）。
    pub(crate) fn queue_diag_find(&mut self, needle: String, cx: &mut Context<Self>) {
        if self.dump_mode {
            self.diag_find(&needle, cx);
        } else {
            self.pending_diag_find = Some(needle);
        }
    }

    pub(crate) fn diag_select(&mut self, spec: &str, cx: &mut Context<Self>) {
        // `side:left|right`：把**光标侧**挪到另一侧（等价于按 ←/→，选中一行不动）。
        //
        // 没有它，"选中在一侧、光标移到另一侧"这个场景就造不出来——
        // 而那正是「本侧」该读选中还是读光标的判定场（搭档 2026-11-08）。
        if let Some(rest) = spec.strip_prefix("side:") {
            let side = if rest == "right" {
                crate::selection::SelSide::Right
            } else {
                crate::selection::SelSide::Left
            };
            if let Some(doc) = self.active_doc_mut() {
                doc.sel.set_target_side(side);
            }
            return;
        }
        // `ctx:<行>:<侧>[:ctrl|shift]`：模拟右键命中（旧栈 `CtxHitAt`）——
        // 先按规则落选中，再开菜单。判据要验"右键会不会把这一行选上"。
        if let Some(rest) = spec.strip_prefix("ctx:") {
            let mut it = rest.split(':');
            let Some(idx) = it.next().and_then(|s| s.parse::<usize>().ok()) else {
                return;
            };
            let side = match it.next() {
                Some("right") => Side::Right,
                _ => Side::Left,
            };
            let (mut ctrl, mut shift) = (false, false);
            for m in it {
                match m {
                    "ctrl" => ctrl = true,
                    "shift" => shift = true,
                    _ => {}
                }
            }
            self.ctx_hit_row(idx, side, ctrl, shift, cx);
            return;
        }
        if spec == "reset" {
            self.start_projection(cx);
            return;
        }
        let mut it = spec.split(':');
        let Some(idx) = it.next().and_then(|s| s.parse::<usize>().ok()) else {
            return;
        };
        let side = match it.next() {
            Some("right") => Side::Right,
            _ => Side::Left,
        };
        let (mut ctrl, mut shift) = (false, false);
        for m in it {
            match m {
                "ctrl" => ctrl = true,
                "shift" => shift = true,
                _ => {}
            }
        }
        self.select_row(idx, side, ctrl, shift, cx);
    }

    pub(crate) fn diag_toggle_path(&mut self, rel: &str) {
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        let Some(tree) = doc.tree.clone() else {
            return;
        };
        /// 找**能展开的那一行**：冲突拆出的两行 rel_path 相同，
        /// 而只有一侧有子项——按 rel_path 取第一个会取到没子项的那一半，
        /// 于是想展开却什么都没发生。
        fn find<'a>(node: &'a pc_core::Node, rel: &str) -> Option<&'a pc_core::Node> {
            for c in &node.children {
                if c.rel_path == rel && c.is_dir && !c.children.is_empty() {
                    return Some(c);
                }
                if let Some(hit) = find(c, rel) {
                    return Some(hit);
                }
            }
            None
        }
        let Some(node) = find(&tree.root, rel) else {
            return;
        };
        if !node.is_dir || node.children.is_empty() {
            return;
        }
        doc.expanded.toggle_at(&node.rel_path, node.kind);
        // dump 模式没有事件循环可等，同步投影；界面走 `toggle_tree_row`（后台）。
        let batches = doc.refresh_rows();
        self.project_batches = batches;
    }

    /// 点 `±` 框：翻转"展平后第 `index` 行"的展开态。
    ///
    /// **滚动位置要原样保住**。展开/折叠只改被点行**下方**的内容，
    /// 所以偏移量不动，视野就不动——用户点的那一行还停在原处，不会"跳一下"。
    /// 折叠后总高变小时 gpui 自己会把偏移夹回合法范围，不用我们判。
    /// 点中一行（P0）：**只改选中模型**，不碰磁盘、不重投影。
    ///
    /// `side` 是点中的那一侧——选中是"行 + 侧"，不是整行。
    pub(crate) fn select_row(
        &mut self,
        index: usize,
        side: Side,
        ctrl: bool,
        shift: bool,
        cx: &mut Context<Self>,
    ) {
        let sside = match side {
            Side::Left => crate::selection::SelSide::Left,
            Side::Right => crate::selection::SelSide::Right,
        };
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        // `rows` 是 `Arc`：克隆只是引用计数 +1，不复制行。
        let rows = doc.rows.clone();
        doc.sel.click(&rows, index, sside, ctrl, shift);
        cx.notify();
    }

    /// 右键命中一行：**先按旧栈 `CtxHit` 的规则处理选中，再开菜单**。
    ///
    /// 三条规则（搭档 2026-11-08 复述，与旧栈 `SelectRowAt` / `CtxHit` 一致）：
    /// 1. 点中的行**本来就在选中集里** → **整片选择原样保留**（方便先选一批再右键操作）；
    /// 2. 不在选中集里 → 该行**成为**选中项，原来那批释放；
    /// 3. 按住 `Ctrl` / `Shift` → 走连选/切换（`select_row` 内部那段），不整体释放。
    ///
    /// 为什么必须在这里做、而不是等菜单项被点：菜单的**方向词**（复制到左/右）是按
    /// 「本侧」生成的，而「本侧」读的是选中侧——不先落选中，菜单就会按"上一次的选中"
    /// 说话，用户看到的指令与将要执行的动作对不上。
    pub(crate) fn ctx_hit_row(
        &mut self,
        index: usize,
        side: Side,
        ctrl: bool,
        shift: bool,
        cx: &mut Context<Self>,
    ) {
        let already = match self.active_doc() {
            Some(doc) => doc
                .rows
                .get(index)
                .and_then(|r| doc.sel.side_of(r))
                .is_some(),
            None => return,
        };
        // 已在选中集里 + 没按修饰键 → 一个字都不动（规则 1）。
        if already && !ctrl && !shift {
            cx.notify();
            return;
        }
        self.select_row(index, side, ctrl, shift, cx);
    }

    /// `←` / `→`：把光标行切到**同一行的另一侧**（搭档 2026-11-05 定）。
    ///
    /// 光标行只亮目标侧，所以"切侧"就是把目标侧换过去，行不动 —— 用户看到的是
    /// 浅蓝底色从左边那三列跳到右边那三列。
    ///
    /// 两条边界：
    /// - 还没有光标（刚进页面且投影未落地）→ 先按方向落第一行，再定侧；
    /// - **那一侧这一行没有项**（占位）→ 不切。切过去什么都不会亮，
    ///   用户只会以为"按键没反应"，比不动更糟。
    pub(crate) fn switch_cursor_side(&mut self, side: crate::selection::SelSide, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        let rows = doc.rows.clone();
        match doc.sel.cursor_index(&rows) {
            Some(i) => {
                if !rows[i].present(side.is_left()) {
                    // 这一侧是占位：切过去没有可作用的对象，保持原侧。
                    return;
                }
                // **只换光标行亮在哪一侧**，选中集不动（等回车确认才落选中）。
                doc.sel.set_target_side(side);
            }
            None => {
                if rows.is_empty() {
                    return;
                }
                doc.sel.move_cursor(&rows, 0);
                doc.sel.set_target_side(side);
            }
        }
        cx.notify();
    }

    /// 回车：确认光标行（选中它），或对"已选中的目录"改读作展开 / 折叠。
    ///
    /// 两个分支的判据是**这一行在目标侧是否已选中**：
    /// - 未选中 → 按目标侧单选这一行（`click` 会清掉其他选中，正是"确认"的语义）；
    /// - 已选中 + 目录 → 展开 / 折叠（树操作，与点左边的 `±` 同一条命令）；
    /// - 已选中 + 文件 → 什么也不做（再选一次没有意义）。
    pub(crate) fn confirm_cursor_row(&mut self, cx: &mut Context<Self>) {
        let (index, already, is_dir) = {
            let Some(doc) = self.active_doc() else {
                return;
            };
            let rows = doc.rows.clone();
            let Some(i) = doc.sel.cursor_index(&rows) else {
                return;
            };
            let row = &rows[i];
            (
                i,
                doc.sel.side_of(row) == Some(doc.sel.target_side()),
                row.is_dir,
            )
        };
        if already && is_dir {
            self.toggle_tree_row(index, cx);
            return;
        }
        if already {
            // 已选中的文件：不重复点一次（那会把选中集清成它自己，等于没做事）。
            return;
        }
        {
            let Some(doc) = self.active_doc_mut() else {
                return;
            };
            let rows = doc.rows.clone();
            let side = doc.sel.target_side();
            doc.sel.click(&rows, index, side, false, false);
        }
        cx.notify();
    }

    /// 焦点是不是落在**某个文本输入框**里（地址栏左右两格、查找框）。
    ///
    /// 判据是**焦点句柄**，不是"这一页有没有输入框"：这些框一直在，
    /// 只有真聚焦时才算"在打字"。
    ///
    /// 用途：根节点分派比较页键盘之前先问它一句——在打字时，页面的快捷键
    /// **整类让位**（2026-11-07 搭档实报：在地址栏里按左右键，表格光标行跟着挪；
    /// 改完按回车，那一行又变成选中行——"我一直编辑的是地址栏啊"）。
    ///
    /// **不逐键列举**：光标键现在由控件自己掐断（`input::field_owns_key`），
    /// 这一层兜的是剩下的（`Ctrl+A` 这类"框里不处理、页面会处理"的键），
    /// 以及将来新加的输入框。**加输入框只改这一个函数**。
    pub(crate) fn text_input_focused(&self, window: &Window, cx: &App) -> bool {
        let addr = self.active_doc().is_some_and(|doc| {
            doc.addr_inputs
                .iter()
                .flatten()
                .any(|inp| inp.read(cx).focus_handle().is_focused(window))
        });
        // 行内重命名框也算：它在表格里打字时，方向键与 Ctrl+A 一样不该动表格。
        let renaming = self.rename_edit.as_ref().is_some_and(|e| {
            e.field.read(cx).focus_handle().is_focused(window)
        });
        addr || renaming
            || self
                .find_box
                .as_ref()
                .is_some_and(|f| f.read(cx).focus_handle().is_focused(window))
    }

    /// 查找框自己的两个键：回车提交、`Esc` 收起。
    ///
    /// 与"页面的键"分开成两件事（`compare_key` 只管表格）：输入框聚焦时页面整类
    /// 让位，但**框自己的提交/取消**不能被一起让掉。判据是"查找条开着"，
    /// 与 04-§5.2 一致（框开着就算数，焦点在表格上也一样）。
    pub(crate) fn find_box_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if self.find_box.is_none() {
            return false;
        }
        // 提示框是模态，压在最上面：它的 `Esc` 不该被查找框截走。
        if self.prompt.is_some() {
            return false;
        }
        match ev.keystroke.key.as_str() {
            "enter" => {
                self.find_submit(cx);
                cx.stop_propagation();
                true
            }
            "escape" => {
                // 与左侧那颗叉同一个动作（按钮只是把这颗键搬到鼠标上）。
                self.close_find(cx);
                cx.stop_propagation();
                true
            }
            _ => false,
        }
    }

    /// 键盘上下移动**光标**（旧栈口径：选中不动）。
    ///
    /// 返回新行号，调用方据此滚进视野（`uniform_list` 的句柄在调用点手上）。
    /// 比较页的键盘分发（旧栈 `DoGridKeyDown`）：方向键移光标、`Ctrl+A` 全选本侧，
    /// 以及查找框的回车与 Esc。
    ///
    /// **必须由根节点调用**（`lib.rs` 的 `Render`）。为什么不在页面上挂监听：
    /// gpui 的 `dispatch_path` 只从**持有焦点的元素**往上走，而焦点落在根元素上
    /// （`track_focus` 在根），挂在页面子元素上的 `on_key_down` 根本不在路径里 ——
    /// 表现就是"按了没反应"（2026-11-05 实报：↑↓ 不动、`Ctrl+A` 无效）。
    ///
    /// 返回 `true` = 已消费，调用方不要再处理这个键。
    pub(crate) fn compare_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let key = ev.keystroke.key.as_str();
        // 打点：`PC_TRACE=1` 时能看到"键到底有没有走到这里、名字是什么"。
        // 这次两个 bug 的第一层排查就卡在"事件到没到"，有这一行不用再猜。
        crate::trace::mark(format!("key: {key} ctrl={}", ev.keystroke.modifiers.control));

        // 查找框的提交/取消不在这里：那是"框自己的键"，由 `find_box_key` 先分派，
        // 判据是查找条开着（而不是焦点在不在框里）。

        // ← / → = 光标行在**同一行**换到另一侧：光标行只亮目标侧，
        // 所以切侧 = 换目标侧（行的位置不动）。
        if key == "left" || key == "right" {
            let side = if key == "left" {
                crate::selection::SelSide::Left
            } else {
                crate::selection::SelSide::Right
            };
            self.switch_cursor_side(side, cx);
            cx.stop_propagation();
            return true;
        }

        // 回车 = **确认光标行**（搭档 2026-11-05 定）：
        // 光标过去只表示"我在这一行"，按回车才把这一行变成选中行；
        // 若它**已经是选中行的目录**，回车改读作"展开 / 折叠此目录"。
        // 不跟手的理由：每移一行就改选中，等于每按一次方向键都动一次选中集，
        // 十万行上那是白花钱；而且用户滑过去看几行就把选中带跑了。
        if key == "enter" {
            self.confirm_cursor_row(cx);
            cx.stop_propagation();
            return true;
        }

        if ev.keystroke.modifiers.control && key.eq_ignore_ascii_case("a") {
            self.select_all_rows(cx);
            cx.stop_propagation();
            return true;
        }

        let delta = match key {
            "up" => Some(-1),
            "down" => Some(1),
            _ => None,
        };
        if let Some(d) = delta {
            self.move_cursor(d, cx);
            cx.stop_propagation();
            return true;
        }

        // 其余带键位的命令（F5 刷新 / F7 差异 / F3 查找下一个 / Ctrl+F 查找…）：
        // 把这次按键拼成与命令表**同一个格式**（`Keystroke::unparse`），命中就执行。
        //
        // 这一段是"命令表里写了键、按下去没反应"的唯一防线。此前这些键只写进了
        // 命令表和 gpui 的 `KeyBinding`，而 gpui 只对 `actions!` 里**声明过 action**
        // 的命令生效——那张 action 表只有十来条（过滤、交换、会话那些），于是
        // F5 / F7 / F3 / Ctrl+F 全都按不动（2026-11-05 搭档实报"Ctrl+F 弹不出查找框"）。
        // 与其为每条命令补一个空 action，不如在这里按 binding 直接对表：加命令不用改两处。
        let binding = ev.keystroke.unparse();
        let hit = self
            .commands
            .rows()
            .iter()
            .find(|r| {
                if r.id.state() != pc_core::command::CommandState::Ready {
                    return false;
                }
                // 主键命中，或命中这条命令的**第二个键**（删除：`Delete` 与 `Ctrl+D`）。
                // 第二键不参与配置覆盖：它是内置的等价键，主键被用户改了它照样在。
                (!r.binding.is_empty() && r.binding.as_str() == binding.as_str())
                    || r.id.extra_bindings().contains(&binding.as_str())
            })
            .map(|r| r.id);
        if let Some(id) = hit {
            self.run_command(id, cx);
            cx.stop_propagation();
            return true;
        }
        false
    }

    pub(crate) fn move_cursor(&mut self, delta: i32, cx: &mut Context<Self>) -> Option<usize> {
        let at = {
            let doc = self.active_doc_mut()?;
            let rows = doc.rows.clone();
            let at = doc.sel.move_cursor(&rows, delta);
            crate::trace::mark(format!(
                "move_cursor delta={delta} rows={} at={at:?} cursor={:?}",
                rows.len(),
                at.map(|i| rows.get(i).map(|r| r.rel_path.as_str()).unwrap_or("?"))
            ));
            at
        };
        // 光标移出视野时跟着滚：光标行是"我现在在哪"的指示，看不见就等于丢了。
        // 与跳转共用 `scroll_row_into_view`（已经是可见行就不动）。
        if let Some(i) = at {
            self.scroll_row_into_view(i);
            cx.notify();
        }
        at
    }

    /// `Ctrl+A`：全选**目标侧**的**可见行**——行级地基，不是算法选择。
    ///
    /// 三条别处会踩的差别（详见 `Selection::select_all_side`）：候选是 `doc.rows`
    /// 这串可见行（折叠在目录里的不选）、**目录行也选**、展开集一个字不动。
    /// 要"只选文件 + 把目录摊开"是右键那三项，走 `select_algorithmic`。
    pub(crate) fn select_all_rows(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        let rows = doc.rows.clone();
        doc.sel.select_all_side(&rows);
        cx.notify();
    }

    pub(crate) fn toggle_tree_row(&mut self, index: usize, cx: &mut Context<Self>) {
        // dump 模式没有投影批次可等，同步走完（与 `diag_expand_op` 同一条路），
        // 否则判据在回车展开后读到的还是旧行集。
        if self.dump_mode {
            let batches = {
                let Some(doc) = self.active_doc_mut() else {
                    return;
                };
                if !doc.toggle_row(index) {
                    return;
                }
                doc.refresh_rows()
            };
            self.project_batches = batches;
            return;
        }
        let before = self.compare_scroll.0.borrow().base_handle.offset().y;
        let flipped = self
            .active_doc_mut()
            .is_some_and(|doc| doc.toggle_row(index));
        if !flipped {
            return;
        }
        // 展开一个万级目录，投影就是 O(n)——同样不能在主线程做。
        // 用 `keep`：展开只改"哪些行可见"，条目没变，选中与光标要认回（P2 口径）。
        self.start_projection_keep(cx);
        // 行数变了，`uniform_list` 会按新总高重排；偏移量显式写回，
        // 这是"视野不跳"的落点（判据：展开前后 `scroll.offset` 相同）。
        self.compare_scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.0), before));
        cx.notify();
    }

    /// 诊断入口：直接用两条路径开一条会话（等价于"拖进来两个路径"）。
    /// 往活动会话灌 `n` 行假数据。**只给诊断用**：正常操作造不出十万行，
    /// 而"窗口化到底有没有生效"必须能在十万行上验。
    pub(crate) fn diag_fill_rows(&mut self, n: usize) {
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        doc.rows = std::sync::Arc::new((0..n).map(crate::table::RowVM::dummy).collect());
        doc.dummy = true;
    }

    pub(crate) fn diag_open_pair(&mut self, left: String, right: String, cx: &mut Context<Self>) {
        // **两个文件也开文件夹比较页**（04-§9.6「合成行」）：表格里只有一行，
        // 地址栏是两条完整路径，右键还能直接进精确比较。文本比较页是另一条路（P10）。
        // 诊断入口与系统右键那条路（`--pair-with`）走同一个类型判定，判据才验得准。
        let _ = (&left, &right);
        let kind = ModuleKind::Folder;
        // 判据要能造出"填了过滤规则"的场景：规则必须在**第一次建树之前**就位，
        // 否则先按空规则扫一遍、再带规则重建，等于扫两次盘（dump 也会看到中间态）。
        let rules = if self.diag_rules.is_empty() {
            None
        } else {
            let mut r = self.default_rules();
            for (key, value) in &self.diag_rules {
                match key.as_str() {
                    "include_files" => r.include_files = value.clone(),
                    "exclude_files" => r.exclude_files = value.clone(),
                    "include_folders" => r.include_folders = value.clone(),
                    "exclude_folders" => r.exclude_folders = value.clone(),
                    // 比较级别：判 1/2/3 档的耗时差异要用它（判据也常需要"按某档打开"）。
                    "compare_level" => {
                        r.compare_level =
                            value.parse::<u8>().map_err(|_| ()).unwrap_or(r.compare_level)
                    }
                    // 拼错的键**不静默吞**：判据写成 `exclude_file` 却没有任何效果时，
                    // 最需要的就是一句"这个键我不认识"。
                    other => eprintln!("[diag-rule] 不认识的键：{other}"),
                }
            }
            Some(r)
        };
        self.open_or_activate_ruled(kind, left, right, rules, cx);
    }

    /// 找**已打开**的同一条会话（类型 + 规范化路径，口径同 `session_store::same_session`）。
    pub(crate) fn find_open(
        &self,
        kind: ModuleKind,
        left: &str,
        right: &str,
    ) -> Option<pc_core::command::SessionId> {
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
        // 视图状态（工具栏显隐）只在**新建**时按记录恢复：已开着的会话有自己的
        // 运行期状态，激活它不该被记录覆盖回去（用户刚切过的话就被打回原样了）。
        let restore_hidden = if existing.is_none() {
            self.store.toolbar_hidden_of(kind2kind(kind), &left, &right)
        } else {
            None
        };
        if let Some(doc) = self.active_doc_mut() {
            // **先规则后两侧**：规则决定判定档位，反过来的话第一次重建会用旧规则
            // 扫一遍再被覆盖，白读一次目录。
            if let Some(rules) = rules {
                doc.rules = rules;
            }
            if let Some(hidden) = restore_hidden {
                doc.toolbar_hidden = hidden;
            }
            doc.set_sides(fs.as_ref(), &left, &right);
        }
        self.remember_active(pc_platform::clock::unix_now());
        // 路径定下来才扫：上面刚把旧树作废，这里补上新的（后台线程）。
        self.start_scan(cx);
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
            last_used_at: pc_platform::clock::unix_now(),
            rules: rules.clone(),
            // 保存一条会话时，视图状态跟着当前会话走（不是"一律显示"）。
            toolbar_hidden: self.active_doc().map(|d| d.toolbar_hidden).unwrap_or(false),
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
            last_used_at: pc_platform::clock::unix_now(),
            rules,
            toolbar_hidden: self.active_doc().map(|d| d.toolbar_hidden).unwrap_or(false),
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
            created_at: old.created_at,
            last_used_at: old.last_used(),
            rules: rules.clone(),
            // 编辑会话不碰视图状态：那是"我现在怎么看"，不是可编辑的属性。
            toolbar_hidden: old.toolbar_hidden,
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
            // 路径变了要重扫（规则也可能变了，档位跟着换）。
            self.start_scan(cx);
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
            // 工具栏藏没藏（P6：按会话记住，重启后应当保持）。
            "toolbar_hidden": doc.map(|d| d.toolbar_hidden).unwrap_or(false),
            // 文本会话的规则。判"从历史打开带上了记录里的编码/阈值"用——
            // 只比 `left/right` 看不出规则有没有跟着上来。
            "text": doc.map(|d| serde_json::json!(d.rules.text)),
            // 历史记录：条数 + **每条会话自己的视图状态**。
            // 判"切换后有没有写回记录"（P6 的"按会话记住"）只能看这里——
            // 落盘发生在退出时，dump 模式不写 state。
            "store": {
                "saved": self.store.saved_count(),
                "auto": self.store.auto_count(),
                "records": self
                    .store
                    .saved()
                    .iter()
                    .chain(self.store.auto().iter())
                    .map(|r| serde_json::json!({
                        "left": r.left,
                        "right": r.right,
                        "toolbar_hidden": r.toolbar_hidden,
                    }))
                    .collect::<Vec<_>>(),
            },
            // 工具栏与表格右键菜单：**自绘的东西只能自己报**。
            // 判据据此断言"14 个按钮 + 6 条分隔符、顺序与命令表同源"
            // 与"复制族按点中侧只露一项"。
            "toolbar": crate::toolbar::dump(
                &self.i18n,
                self.theme.font_size(FontRole::Small),
                self.command_context()
            ),
            // 「打开会话…」二级菜单的内容（不受开合影响，随时可读）。
            "session_menu": self.session_rows_json(),
            // 11 档视图过滤器：判据断言顺序、分组、图标掩码与「下拉 9 项」。
            "filters": self.dump_filters(),
            // 查找条：位置（在帮助按钮右边）+ 从左到右的顺序 + 各按钮的键。
            "find_bar": self.dump_find_bar(),
            "ctx_menu": self.dump_ctx_menu(),            // 会话编辑窗开着没有：判"新建先弹编辑窗"用（不泄漏窗内内容）。
            "edit_open": self.edit_window.is_some(),
            // 编辑窗是哪种类型：判"点文本会话弹的是文本编辑窗"用。
            "edit_kind": self.edit_kind.map(|k| k.key()),
            // 窗口化：总行数 vs 这一帧真正构造的行数。
            // 判据盯的是"后者不随前者增长"——十万行时它应该还是个位数。
            "table": {
                "rows_total": doc.map(|d| d.rows.len()).unwrap_or(0),
                "rows_rendered": self.compare_rows_rendered.get(),
                // 这一次投影切成了几批。判"两万行会不会真的分两批"用——
                // 只看 rows_total 分不出"一批推完"和"分两批推完"。
                "project_batches": self.project_batches,
                "row_height": self.metrics.row_height.value(),
                // 滚动几何（临时诊断）：确认 uniform_list 的 base_handle 到底有没有
                // 维护 max_offset —— 自绘滚动条画不画得出来取决于它。
                "scroll": {
                    "offset": f32::from(self.compare_scroll.0.borrow().base_handle.offset().y),
                    "max_offset": f32::from(self.compare_scroll.0.borrow().base_handle.max_offset().height),
                    "bounds_h": f32::from(self.compare_scroll.0.borrow().base_handle.bounds().size.height),
                },
            },
            // P4：特别差异登记表（判据要断言"连按两次刷新标记不许少"）。
            "suspects": doc
                .map(|d| {
                    d.marks
                        .keys()
                        .map(|(rel, kind)| {
                            serde_json::json!({ "rel": rel, "kind": kind.key() })
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
            "marks_newly": doc.map(|d| d.marks_newly).unwrap_or(0),
            // 操作日志：判据要读"没有差异项 / 已从头继续 / 没有匹配项"这三句——
            // 措辞在截图上分不清，只能从数据里读。
            "log": doc.map(|d| d.log.texts()).unwrap_or_default(),
            // 树：行序列 + 计数 + 展开集。判据要能断言"折叠后这几行、展开后那几行"，
            // 只报总数看不出顺序对不对。
            "tree": doc.map(|d| serde_json::json!({
                "filter": d.filter.key(),
                // P0：判据读 `selected`（行+侧别）与 `cursor`。
                "selection": d.sel.dump(),
                // P7a：最近一次算法选择的回执（模式 / 侧 / 选中数 / 新展开的目录数）。
                "select": d.last_select.map(|(m, s, n, e)| serde_json::json!({
                    "mode": m, "side": s, "count": n, "expanded": e
                })),
                // 被过滤规则挡掉的条目数：判据据此断言"规则真的命中过"。
                "skipped": { "files": d.skipped_files, "dirs": d.skipped_dirs },
                "expanded": d.expanded.len(),
                "dummy": d.dummy,
                "counts": {
                    "total": d.counts.total,
                    "same": d.counts.same,
                    "diff": d.counts.diff,
                    "left_only": d.counts.left_only,
                    "right_only": d.counts.right_only,
                    "special": d.counts.special,
                    "containers": d.counts.containers,
                },
                // 人工标记（精确比较比出"不相同"的那一对）还留着几条。
                // 刷新不丢、条件变了才解除——判据要能看见这个数。
                "special_pairs": d.special_pairs.len(),
                // 只导前 80 行：dump 是给判据读的，整棵树十万行会把状态文件撑爆。
                // 顺序断言看前 80 行足够——树的问题（少一层、错一位）前几行就露。
                "rows": d.rows.iter().take(80).map(|r| serde_json::json!({
                    "rel": r.rel_path,
                    "depth": r.depth,
                    "kind": r.row_kind.key(),
                    "rel_kind": r.rel.key(),
                    "left": r.left_disp.key(),
                    "right": r.right_disp.key(),
                    "children": r.has_children,
                    "open": r.expanded,
                })).collect::<Vec<_>>(),
            })),
        })
    }

    /// 比较页。
    pub(crate) fn compare_page(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let metrics = self.metrics;
        let body = theme.font_size(FontRole::Body);

        let Some(doc) = self.active_doc() else {
            // 数据没了但栈还在：说明两处状态脱节。宁可回主页，也不画一张假页面。
            return self.home_page(cx);
        };

        let hint = if doc.loaded() {
            keys::CMP_READY
        } else if doc.kind == ModuleKind::Text {
            keys::CMP_HINT_TEXT
        } else {
            keys::CMP_HINT_FOLDER
        };

        // 会话页**永远满屏**（旧栈口径）：树只在主页出现，收起树 = 收起整个树视图。
        // 如果这里也挂树，表格会窄掉一整栏，工具栏 15 个按钮在 900 宽的窗口里排不下。
        div()
            .relative()
            .flex_1()
            .w_full()
            .flex()
            .flex_col()
            // 04-§1.1 的竖排顺序：**标签栏 → 工具栏 → 地址栏 → 表格**。
            // 标签栏紧跟菜单栏：它回答"我现在在哪条会话"，属于窗口级的东西；
            // 塞在地址栏/工具栏下面会被当成页面内容，切会话时还得往下找。
            .children(crate::Shell::tabs_panel(self, theme, metrics, cx))
            // 工具栏只在文件夹比较页出现（文本页有自己的一套，还没做）。
            // 藏起来就整行不画：地址栏顺势上移，表格多两行。
            .children(if doc.kind == ModuleKind::Folder && !doc.toolbar_hidden {
                Some(self.toolbar(theme, metrics, doc.filter, cx))
            } else {
                None
            })
            .child(self.address_bar(theme, metrics, window, doc, cx))
            .child(if doc.rows.is_empty() && doc.tree.is_none() && !doc.dummy {
                // 还没有行。
                //
                // **扫描中不能显示"该怎么开始"**（`hint` 是那句"选两个目录开始比较"）：
                // 用户刚点完"打开"，看到的如果是"还没开始"，第一反应是"我点漏了吗"，
                // 然后第二反应是"这软件卡了"——而实际上正在扫。
                // 所以扫描期间这一块报数（和状态栏同一份快照），扫完才回到 hint。
                // 两侧有一侧**根本打不开**（路径没了 / 类型不对）时，先把原因说出来。
                // 这时候提示"选两个目录开始比较"是在误导：用户明明选过了，
                // 而且地址栏里的红字已经按搭档的要求撤掉了。
                let blocked = [doc.left_problem, doc.right_problem]
                    .into_iter()
                    .flatten()
                    .find(|p| {
                        matches!(
                            p,
                            PathProblem::Missing | PathProblem::WrongKind
                        )
                    })
                    .map(|p| self.i18n.t(p.key(doc.kind)).to_string());
                let text = if let Some(msg) = blocked {
                    msg
                } else if self.scan_busy {
                    // 「正在扫描第 94 / 300 个目录」：**有分母**才叫进度。
                    // 早先写"正在扫描 94 个目录"，读起来像"一共 94 个"，而且数字一直涨。
                    let dirs_unit = self.i18n.t(keys::STATUS_DIRS_UNIT).to_string();
                    if self.scan_total_dirs > 0 {
                        format!(
                            "{} {} / {} {}",
                            self.i18n.t(keys::SCAN_SCANNING_ORDINAL),
                            self.scan_dirs,
                            self.scan_total_dirs,
                            dirs_unit
                        )
                    } else {
                        format!(
                            "{} {} {}",
                            self.i18n.t(keys::SCAN_SCANNING_ORDINAL),
                            self.scan_dirs,
                            dirs_unit
                        )
                    }
                } else {
                    self.i18n.t(hint).to_string()
                };
                div()
                    .flex_1()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(body))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(text)
                    .into_any_element()
            } else {
                crate::table::table_panel(
                    &doc.rows,
                    theme,
                    metrics,
                    &crate::table::ScrollWiring {
                        handle: &self.compare_scroll,
                        drag: &self.compare_bar_drag,
                        settled: &self.compare_geom_settled,
                        view: cx.entity().entity_id(),
                        rendered: &self.compare_rows_rendered,
                    },
                    &doc.sel,
                    // 正在行内改名的那一格（None = 没有在改名）。
                    self.inline_edit(),
                    &self.i18n,
                    cx,
                )
            })
            // 日志面板在状态栏**上方**：状态栏是全局的，面板属于比较页。
            .child(self.log_panel(cx))
            .child(self.status_bar(theme, metrics, cx))
            // 右键菜单浮层。挂在**整页**上（不是表格里）：它要能盖住日志面板，
            // 而表格自己有 `overflow_hidden`，挂在里面会被裁掉一半。
            // 键盘不挂在这一层：焦点在**根元素**上（`track_focus` 在根），
            // gpui 的 `dispatch_path` 只从持有焦点的元素往上走，挂在这里的
            // `on_key_down` 永远不在路径里 —— 方向键与 `Ctrl+A` 全都不响应
            // （实报两个 bug）。分派点在 `Shell` 的根节点，逻辑见 `compare_key`。
            // 扫描进度（二/三档才出现）：绝对定位浮层。
            // 查找框**不挂这里**——它要贴菜单弹，坐标是窗口坐标，挂在根上（lib.rs）。
            .children(self.scan_overlay(theme, metrics, cx))
            // 右键菜单同理挂根（见 lib.rs）：坐标是鼠标位置（窗口坐标），
            // 挂在页面里会再叠一层页面顶部偏移。
            // 「差别▾」下拉**不挂在这里**：它用的是窗口坐标（鼠标位置），
            // 而这里挂会以自己的父元素为定位基准 —— 页面顶部离窗口顶差多少，
            // 菜单就往下偏多少（实测偏了 47px，看着像"菜单飘到表格里"）。
            // 挂到 `Shell` 根上，基准才是窗口。
            // 帧间隔打点（`PC_TRACE=1` 才有输出）。挂在这里是因为它包住整页：
            // 主线程被谁卡住都会体现在"两帧之间隔了多久"上，不用逐段去猜。
            .on_children_prepainted(
                |_bs: Vec<Bounds<Pixels>>, _w: &mut Window, _cx: &mut App| crate::trace::frame(),
            )
            .into_any_element()
    }

    /// 扫描进度浮层（04-§5.2.2）：**一档不弹，二/三档才弹**。
    ///
    /// 一档只比元数据，几万项的目录也是一眨眼的事——弹窗只会闪一下、反而打断；
    /// 二/三档要读文件内容，才值得让用户看见"还在跑"、并且能中止。
    ///
    /// 内容按"有没有尽头"来组织（2026-11-06 搭档实报：**只有不断增长的目录数 /
    /// 条目数，看着没有尽头**）：
    /// - 开跑前先预扫，拿到**总文件数与总字节**，于是有进度条；
    /// - 进度条按**字节**走（一个 4GB 的镜像和一个小 txt 都是"一项"，但等的时间
    ///   差三个数量级）；
    /// - 再补一格「正在比较：<文件>」——哈希大文件时那是唯一能看出还活着的地方。
    /// 实时行的**唯一入口**：先判"这一批还属于当前这轮扫描吗"，再往下追。
    ///
    /// 为什么要判：发送端是在建树返回之后才丢的，通道里可能还剩几百条。
    /// 那几条会在 `finish_scan` + 第一批投影之后才被前台读到——不判就把它俩
    /// 当成新数据贴回去，**把刚投影好的整表盖成流式那半张**（少行、没前导线、
    /// 折叠态还是扫到一半时的），而且不会再有一次投影来纠正。
    pub(crate) fn put_live_rows(
        &mut self,
        rows: Vec<pc_core::LiveRow>,
        scan_gen: u64,
        cx: &mut Context<Self>,
    ) {
        if !self.scan_busy || self.scan_seq != scan_gen {
            return;
        }
        self.append_live_rows(rows, cx);
    }

    /// 收一批"边扫边吐"的行，按展开态过滤后追到表格里。
    ///
    /// 三条口径：
    /// - **前序**：建树吐的就是最终顺序（父在子前），这里只追加、不排序；
    /// - **折叠的目录不显示子项**：用一个"祖先是否展开"的栈配合 depth 判断，
    ///   否则扫完那张表会突然塌回折叠态（用户会以为丢了东西）；
    /// - 上限 20000 行：再多就是给主线程添堵，进度条已经能说明问题了。
    ///
    /// 这一层不管"这批是不是还有效"——调用方拿 [`Shell::put_live_rows`] 收口。
    pub(crate) fn append_live_rows(&mut self, rows: Vec<pc_core::LiveRow>, cx: &mut Context<Self>) {
        const LIVE_CAP: usize = 20_000;
        let Some(doc) = self.active_doc() else {
            return;
        };
        let expanded = doc.expanded.clone();
        // 第一批发下来时旧表让位：与投影"第一批替换"同口径，不清空等。
        if !self.live_started {
            self.live_started = true;
            if let Some(doc) = self.active_doc_mut() {
                doc.rows = std::sync::Arc::new(Vec::new());
            }
        }
        let mut room = LIVE_CAP.saturating_sub(self.active_doc().map_or(0, |d| d.rows.len()));
        let mut fresh: Vec<crate::table::RowVM> = Vec::new();
        for lr in rows {
            let d = lr.depth as usize;
            if self.live_stack.len() > d {
                self.live_stack.truncate(d);
            }
            let open = expanded.contains(&lr.node);
            let visible = self.live_stack.iter().all(|v| *v);
            if visible && room > 0 {
                fresh.push(row_from_live(&lr, open));
                room -= 1;
            }
            if lr.node.is_dir {
                self.live_stack.push(open);
            }
        }
        if fresh.is_empty() {
            return;
        }
        let before = self.active_doc().map_or(0, |d| d.rows.len());
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        // **原地追加**：`Arc::make_mut` 在这一帧没人读这张表时不复制。
        // 每批都 `out.clone()` 再整表换上去是平方级开销——十万行的扫描里，
        // 每 128 行克隆一次正在变长的整表，光拷贝就够卡一次。
        std::sync::Arc::make_mut(&mut doc.rows).extend(fresh);

        // 上屏节流：**首屏逐行长，屏外的攒着一起刷**（搭档 2026-11-06 定）。
        //
        // 一个目录两千个文件、每个文件判完都重绘一次，等于把扫描的时间挪去刷屏；
        // 而屏幕上一次只能看几十行，后面的行刷了也没人看。所以：
        // - 追加前还不到一屏（`LIVE_FIRST_SCREEN`）→ 立刻刷，用户看得见"长出来"；
        // - 已经超过一屏 → 最多 300ms 刷一次，剩下的等下一次（或者扫完的整表投影）。
        // 另外：**折叠的子树根本不会进 `fresh`**（上面按展开态过滤掉了），
        // 所以"藏在父目录里的子文件"天然不产生任何重绘——只有一个父行上屏。
        const LIVE_FIRST_SCREEN: usize = 40;
        const LIVE_PAINT_GAP: std::time::Duration = std::time::Duration::from_millis(300);
        let now = std::time::Instant::now();
        let first_screen = before < LIVE_FIRST_SCREEN;
        let due = self
            .live_painted_at
            .map_or(true, |t| now.duration_since(t) >= LIVE_PAINT_GAP);
        if first_screen || due {
            self.live_painted_at = Some(now);
            cx.notify();
        }
    }

    /// 起一轮**后台升级**：把一档给的"相同"逐行验成最终档位的结论。
    ///
    /// 三条边界：
    /// - 只处理"两侧都在、一档说相同、还没验过内容"的行（`verify_pass` 里判）；
    /// - 升级期间表格里的「相同」画淡 + 底栏写「校验中」——定稿要求
    ///   "只比过元数据的相同"不能和"验过的相同"长一个样；
    /// - 换路径 / F5 / 取消都会把它掐掉（新树马上要顶掉旧的）。
    fn start_verify(&mut self, cx: &mut Context<Self>) {
        let (tree, left, right, opts) = {
            let Some(doc) = self.active_doc() else {
                return;
            };
            if self.scan_target_level <= 1 {
                return;
            }
            let Some(tree) = doc.tree.clone() else {
                return;
            };
            let opts = doc.tree_options();
            (tree, doc.left.clone(), doc.right.clone(), opts)
        };
        let token = pc_core::CancelToken::new();
        if let Some(t) = &self.verify_token {
            t.cancel();
        }
        self.verify_token = Some(token.clone());
        self.verify_busy = true;
        self.verify_done = 0;
        self.verify_total = 0;
        type Batch = (Vec<(String, pc_core::RowKind, pc_core::Verdict)>, u64, u64, bool);
        let (tx, rx) = smol::channel::unbounded::<Batch>();
        let round = self.scan_seq;
        cx.background_executor()
            .spawn(async move {
                let hasher = pc_platform::file_hash::FileHasher::with_cancel(token.clone());
                let buf: std::cell::RefCell<Vec<(String, pc_core::RowKind, pc_core::Verdict)>> =
                    std::cell::RefCell::new(Vec::new());
                let tx_progress = tx.clone();
                let control = pc_core::VerifyControl {
                    cancel: &token,
                    on_row: Some(&|rel: &str, kind: pc_core::RowKind, v: pc_core::Verdict| {
                        buf.borrow_mut().push((rel.to_string(), kind, v));
                    }),
                    on_progress: Some(&|done: u64, total: u64| {
                        let batch = std::mem::take(&mut *buf.borrow_mut());
                        let _ = tx_progress.try_send((batch, done, total, false));
                    }),
                };
                let st = pc_core::verify_pass(&tree, &left, &right, &opts, &hasher, &control);
                let rest = std::mem::take(&mut *buf.borrow_mut());
                let _ = tx.try_send((rest, st.checked, st.total, true));
            })
            .detach();

        cx.spawn(async move |this, cx| {
            while let Ok((rows, done, total, finished)) = rx.recv().await {
                let stop = this
                    .update(cx, |shell: &mut Shell, cx| {
                        if shell.scan_seq != round {
                            return true;
                        }
                        shell.apply_verify(rows, done, total, finished, cx);
                        finished
                    })
                    .unwrap_or(true);
                if stop {
                    break;
                }
            }
        })
        .detach();
    }

    /// 收一批升级结果：**改树 → 重算冒泡/计数 → 重投影行**。
    ///
    /// 为什么整表重投影而不是逐行改 `RowVM`：一行变橙黄会连带父目录的冒泡、
    /// 底栏计数、排序稳定性，逐处打补丁比整表重算更容易漏。
    /// 代价是一次 `flatten + row_from`（十万行约几十毫秒），按批摊开可接受。
    fn apply_verify(
        &mut self,
        rows: Vec<(String, pc_core::RowKind, pc_core::Verdict)>,
        done: u64,
        total: u64,
        finished: bool,
        cx: &mut Context<Self>,
    ) {
        self.verify_done = done;
        self.verify_total = total;
        self.verify_buf.extend(rows);

        // 上屏节流：**400ms 一次**。核心那边每 80ms 就会推一批，逐批刷等于
        // 每 80ms 做一次"整树冒泡 + 整表重投影"（十万行各几十毫秒），扫描反而被拖慢。
        const PAINT_GAP: std::time::Duration = std::time::Duration::from_millis(400);
        let due = self
            .verify_applied_at
            .map_or(true, |t| t.elapsed() >= PAINT_GAP);
        if (!self.verify_buf.is_empty() && due) || finished {
            let batch = std::mem::take(&mut self.verify_buf);
            self.verify_applied_at = Some(std::time::Instant::now());
            if !batch.is_empty() {
                if let Some(doc) = self.active_doc_mut() {
                    if let Some(tree) = doc.tree.as_mut() {
                        // 树是共享的（渲染那边也拿了一份）：`make_mut` 在这一帧没人读时原地改，
                        // 否则复制一次——按批来，复制得起。
                        let t = std::sync::Arc::make_mut(tree);
                        // **一次走树**把整批写回：每行单独调 `apply_verdict` 是 O(n²)。
                        let mut pending: std::collections::HashMap<
                            (String, pc_core::RowKind),
                            pc_core::Verdict,
                        > = batch.into_iter().map(|(r, k, v)| ((r, k), v)).collect();
                        pc_core::apply_verdicts(&mut t.root, &mut pending);
                        pc_core::refresh_tree(&mut t.root);
                    }
                    doc.refresh_rows();
                }
            }
        }
        if finished {
            self.verify_busy = false;
            if let Some(doc) = self.active_doc_mut() {
                doc.verifying = false;
                doc.refresh_rows();
            }
            let line = self.i18n.t(keys::LOG_VERIFY_DONE).to_string();
            self.log_op(line);
            self.pending_restore = None;
        }
        cx.notify();
    }

    /// 「正在扫描 544 / 1310 个条目」——状态栏与小窗共用这一句。
    ///
    /// 总数来自预扫；预扫还没出结果时退回"正在统计文件…"。
    fn scan_count_line(&self) -> String {
        let unit = self.i18n.t(keys::SCAN_FILES_UNIT).to_string();
        if self.scan_total_files > 0 {
            format!(
                "{} {} / {} {}",
                self.i18n.t(keys::STATUS_SCANNING),
                self.scan_files,
                self.scan_total_files,
                unit
            )
        } else {
            self.i18n.t(keys::SCAN_COUNTING).to_string()
        }
    }

    pub(crate) fn scan_overlay(
        &self,
        theme: Theme,
        metrics: crate::Metrics,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.scan_busy {
            return None;
        }
        let doc = self.active_doc()?;
        // 按**本次建树用的档位**判，不按开关（04-§5.2.2）。
        if doc.tree_options().judge.level == pc_core::JudgeLevel::Fast {
            return None;
        }
        let small = theme.font_size(FontRole::Small);
        let pad = metrics.cell_padding_x.value();
        let card_w = small * 26.0;
        // 分母优先用字节；两侧都是空目录（0 字节）时退回文件数，免得除零。
        let (done, total) = if self.scan_total_bytes > 0 {
            (self.scan_bytes, self.scan_total_bytes)
        } else {
            (self.scan_entries, self.scan_total_files.max(1))
        };
        let pct = if self.scan_total_bytes > 0 || self.scan_total_files > 0 {
            (done as f32 / total as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let bar_w = card_w - pad * 4.0;
        // 一行说完：`544 / 1310 个条目，87.5GB/80.3GB`（搭档 2026-11-06 定）。
        // 条目数给"还剩多少"，字节给"还要多久"——两个都要，但别占两行。
        let counts = self.scan_count_line();
        // `正在扫描 544 / 1310 个文件，1.2GB/2.5GB`：容量按实际大小自动换单位
        // （几十 MB 的对比还写 0.0GB 就看不出来了）。
        // 两个数**同一档单位**（`0.9 GB/1.2 GB`，不是 `900 MB/1.2 GB`）：
        // 单位规则只有一份，在 `pc_core::bytes`。
        let stats = if self.scan_total_bytes > 0 {
            let (done, total) = pc_core::bytes::human_pair(self.scan_bytes, self.scan_total_bytes);
            format!("{}，{}/{}", counts, done, total)
        } else {
            counts
        };
        let cancel = cx.listener(
            |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                this.cancel_scan(cx);
            },
        );
        let card = div()
            .flex()
            .flex_col()
            .gap(px(pad * 0.75))
            .p_2()
            .w(px(card_w))
            .bg(rgb(theme.color(Role::SurfaceRaised)))
            .border_1()
            .border_color(rgb(theme.color(Role::Border)))
            .rounded_md()
            .text_size(px(small))
            .text_color(rgb(theme.color(Role::TextPrimary)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .gap(px(pad))
                    .child(self.i18n.t(keys::STATUS_SCANNING).to_string())
                    .child(format!("{:.0}%", pct * 100.0)),
            )
            // 进度条：底槽 + 前景条。没有总数时前景条宽度为 0（旁边写着"正在统计…"）。
            .child(
                div()
                    .w_full()
                    .h(px(small * 0.55))
                    .rounded(px(2.0))
                    .bg(rgb(theme.color(Role::SurfaceAlt)))
                    .overflow_hidden()
                    .child(
                        div()
                            .w(px((bar_w * pct).max(0.0)))
                            .h_full()
                            .bg(rgb(theme.color(Role::Accent))),
                    ),
            )
            .child(
                div()
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(stats),
            )
            .child(
                div()
                    .w_full()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(match &self.scan_current {
                        Some(name) => format!(
                            "{}：{}",
                            self.i18n.t(keys::SCAN_CURRENT),
                            name
                        ),
                        None => String::new(),
                    }),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .rounded(px(3.0))
                            .bg(rgb(theme.color(Role::Accent)))
                            .text_color(rgb(theme.color(Role::TextOnAccent)))
                            .child(self.i18n.t(keys::STATUS_CANCEL_SCAN).to_string())
                            .on_mouse_down(MouseButton::Left, cancel),
                    ),
            );
        Some(
            div()
                .absolute()
                .top(px(small * 3.0))
                .right(px(small * 0.6))
                .child(card)
                .into_any_element(),
        )
    }

    /// 查找条的几何（窗口坐标）。**渲染与 dump 共用这一份算式**。
    ///
    /// 位置只有一处来源：菜单栏最后一颗按钮（「帮助」）的右缘 + 一点间距。
    /// 两条入口（`Ctrl+F` / 菜单「查找文件名…」）都走这里，因此**位置与入口无关**——
    /// 早先是"菜单点下来贴鼠标、键盘走右上角"，同一个框两个位置（2026-11-05 搭档实报）。
    ///
    /// 竖直方向贴着菜单栏那一行：查找条和一级菜单按钮**同高同顶**，
    /// 它占的正是「帮助」右边那片空白（不再压工具栏，也不用往下找）。
    pub(crate) fn find_bar_box(
        &self,
        theme: Theme,
        metrics: crate::Metrics,
        win_w: f32,
    ) -> FindBarBox {
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();
        let pad_x = small * 0.6;
        let btn_gap = small * 0.4;
        let width_of = |label: String| crate::toolbar::text_width(&label, small) + pad_x * 2.0;

        let run_w = width_of(self.i18n.t(keys::FIND_RUN).to_string());
        let next_w = width_of(self.i18n.t(keys::FIND_NEXT).to_string());
        let prev_w = width_of(self.i18n.t(keys::FIND_PREV).to_string());

        // 量不到（首帧，还没画过菜单栏）用"窗口中间偏右"兜底：只影响一帧，
        // 但必须给个数——回退到 0 会让框闪一下再跳到右边。
        let (anchor_left, tab_top, tab_h) = match self.menu_tab_bounds.last() {
            Some((left, w, top, bottom)) => {
                (left + w + gap * 2.0, *top, (bottom - top).max(small * 2.0))
            }
            None => (win_w * 0.45, small * 0.35, small * 2.2),
        };

        // 高度按**内容**定：输入框自带内边距，比菜单按钮略高一点。
        // 取两者的大者，再竖直居中回菜单那一行 —— 否则输入框上下各溢出一两像素，
        // 看上去像没对齐。
        let input_h = crate::input::TextField::single_line_height(self.content_size, metrics);
        let h = tab_h.max(input_h);
        // 竖直居中回菜单那一行；夹一道 `>= 0`：输入框比菜单按钮高一点点
        // （半个像素级），不夹的话会顶到窗口外，最上面那几像素被裁掉。
        let top = (tab_top + (tab_h - h) * 0.5).max(0.0);

        // 关闭按钮是**方**的（叉叉不是字，不需要左右留白）：边长就取一行高。
        let esc_w = h;

        let fixed = esc_w + run_w + next_w + prev_w + btn_gap * 4.0;
        let margin = small * 0.6;
        let avail = (win_w - anchor_left - margin).max(small * 10.0);
        // 输入框吃剩下的宽度，但**不许无限长**：一路顶到窗口右缘会把查找条变成
        // 一条横贯全屏的带子，按钮离输入框越来越远。上限 24 个字宽够放一整个文件名。
        let input_w = (avail - fixed).clamp(small * 7.0, small * 24.0);
        let total = fixed + input_w;
        // 窗口窄到排不下时整体左移，别让「上一个」被裁到窗口外。
        let left = anchor_left.min((win_w - total - margin).max(0.0));

        FindBarBox {
            left,
            top,
            h,
            esc_w,
            run_w,
            next_w,
            prev_w,
            input_w,
            btn_gap,
        }
    }

    /// 查找条（Ctrl+F / 菜单「查找文件名…」）。
    ///
    /// 从左到右：**叉**（收起，自绘）、输入框、`查找`（回车）、`下一个`（F3）、`上一个`（Shift+F3）。
    /// 按钮做的事与键盘上的键**同一个函数**（`close_find` / `find_submit` / `find_step`），
    /// 不另写一份 —— 两套实现的下一步就是"按钮能点、键不灵"。
    ///
    /// **不自动抢焦点**：gpui 里聚焦要走 window，而命令入口拿不到 window；
    /// 用户点一下输入框就能输入（第一帧已经画出光标位置）。
    pub(crate) fn find_overlay(
        &self,
        theme: Theme,
        metrics: crate::Metrics,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let field = self.find_box.as_ref()?;
        let small = theme.font_size(FontRole::Small);
        let win_w = f32::from(window.viewport_size().width);
        let geo = self.find_bar_box(theme, metrics, win_w);

        // 按钮外观只写一次：边框、圆角、底色、字色，四处共用（内容各自加）。
        let button = || {
            div()
                .flex_none()
                .h_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .rounded(px(3.0))
                .bg(rgb(theme.color(Role::SurfaceRaised)))
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextPrimary)))
        };

        // 关闭按钮：**自绘的叉**，不是 `×` 字符、也不写 "Esc"。
        // 写 "Esc" 会和键盘上的 Esc 混成两件事（搭档 2026-11-05：有歧义），
        // 而 `×` 字形在哪个字体里居中、多粗都不一定 —— 画两条斜线最稳。
        let esc = button()
            .w(px(geo.esc_w))
            .child(crate::paint::cross(
                theme.color(Role::TextSecondary),
                small * 0.62,
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(
                    |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                        this.close_find(cx);
                    },
                ),
            );
        let run = button()
            .w(px(geo.run_w))
            .child(self.i18n.t(keys::FIND_RUN).to_string())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(
                    |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                        this.find_submit(cx);
                    },
                ),
            );
        let next = button()
            .w(px(geo.next_w))
            .child(self.i18n.t(keys::FIND_NEXT).to_string())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(
                    |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                        this.find_step(false, cx);
                    },
                ),
            );
        let prev = button()
            .w(px(geo.prev_w))
            .child(self.i18n.t(keys::FIND_PREV).to_string())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(
                    |this: &mut Shell, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Shell>| {
                        this.find_step(true, cx);
                    },
                ),
            );

        Some(
            deferred(
                div()
                    .absolute()
                    .left(px(geo.left))
                    .top(px(geo.top))
                    .h(px(geo.h))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(geo.btn_gap))
                    .child(esc)
                    .child(
                        // 输入框自己会 `flex_1`，外面这层固定宽度就是它的可用宽度。
                        div()
                            .flex_none()
                            .w(px(geo.input_w))
                            .flex()
                            .flex_row()
                            .items_center()
                            .child(field.clone()),
                    )
                    .child(run)
                    .child(next)
                    .child(prev),
            )
            .with_priority(19)
            .into_any_element(),
        )
    }

    /// dump：查找条的落点与按钮清单。
    ///
    /// 为什么必须报：查找条是自绘的，判据点不到"第 4 个按钮"，也读不到它画在哪。
    /// 这里把**渲染用的同一份几何**报出来，判据才能断言"位置在帮助按钮右边"、
    /// "两条入口同一个位置"、"从左到右五个元素"。
    pub(crate) fn dump_find_bar(&self) -> serde_json::Value {
        let theme = self.theme;
        let metrics = self.metrics;
        let geo = self.find_bar_box(theme, metrics, self.state.window.width as f32);
        let binding = |id: pc_core::command::CommandId| {
            self.commands
                .rows()
                .iter()
                .find(|r| r.id == id)
                .map(|r| r.binding.clone())
                .unwrap_or_default()
        };
        serde_json::json!({
            "open": self.find_box.is_some(),
            "left": geo.left,
            "top": geo.top,
            "height": geo.h,
            "input_width": geo.input_w,
            // 菜单栏最后一颗按钮的右缘：判据断言"查找条在它右边"的基准。
            "menu_right": self
                .menu_tab_bounds
                .last()
                .map(|(l, w, _, _)| l + w)
                .unwrap_or(0.0),
            // 从左到右的顺序（搭档 2026-11-05 定的排列：叉 / 输入框 / 查找 / 下一个 / 上一个）。
            "items": ["close", "input", "run", "next", "prev"],
            "bindings": {
                "run": "enter",
                "next": binding(pc_core::command::CommandId::FindNext),
                "prev": binding(pc_core::command::CommandId::FindPrev),
            },
        })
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
            // **必须有底色**：表格最后一行常被视口截断，透明底会让那半行
            // 从标题这一条里透出来，看着像两段文字叠在一起（实测 916×600）。
            .bg(rgb(theme.color(Role::Surface)))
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
        fn list_entries(&self, _dir: &str) -> Vec<pc_core::RawEntry> {
            // 这个假实现只服务于"路径校验"的几条单测，不需要子项。
            Vec::new()
        }
    }

    #[test]
    fn first_batch_of_a_projection_replaces_the_old_rows() {
        // 回归：展开/折叠走的是"旧的 rows 还在 + 新投影第一批到达"。
        // 原来的 `push_rows` 按"rows 空不空"判追加还是替换，于是新表**接在旧表后面**，
        // 屏幕上就出现"16 行 + 一遍新表（系统工具 + 子项 + 兄弟）"，
        // 中间那段被跳过、兄弟项还被复制了一遍（搭档 2026-11-04 截图为证）。
        use crate::table::RowVM;
        let mut doc = CompareDoc::new(ModuleKind::Folder);
        doc.rows = std::sync::Arc::new((0..16).map(RowVM::dummy).collect());
        doc.push_rows((0..29).map(RowVM::dummy).collect(), true);
        assert_eq!(doc.rows.len(), 29, "第一批必须替掉旧表，而不是接在 16 行后面");
    }

    #[test]
    fn later_batches_still_append() {
        // 十万行以上才会切批：第二批判 `first = false`，必须往后接。
        use crate::table::RowVM;
        let mut doc = CompareDoc::new(ModuleKind::Folder);
        doc.push_rows((0..10).map(RowVM::dummy).collect(), true);
        doc.push_rows((0..7).map(RowVM::dummy).collect(), false);
        assert_eq!(doc.rows.len(), 17, "后续批次要追加");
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

/// 解析 `--diag-ctx` 里精确比较那一档的写法：`cmsb`（任意子集）+ 可选的 `!`。
///
/// 字母取**算法名首字母**：`c` = CRC32、`m` = MD5、`s` = SHA256、`b` = 二进制。
/// 顺序不影响队列——队列按界面行序排（`ExactMethod::ORDER`），与这里写的顺序无关。
fn parse_exact_spec(spec: &str) -> (Vec<pc_core::ExactMethod>, bool) {
    let (body, stop) = match spec.strip_suffix('!') {
        Some(b) => (b, true),
        None => (spec, false),
    };
    let mut out = Vec::new();
    for ch in body.chars() {
        let m = match ch {
            'c' => pc_core::ExactMethod::Crc32,
            'm' => pc_core::ExactMethod::Md5,
            's' => pc_core::ExactMethod::Sha256,
            'b' => pc_core::ExactMethod::Binary,
            _ => continue,
        };
        if !out.contains(&m) {
            out.push(m);
        }
    }
    out.sort();
    (out, stop)
}
