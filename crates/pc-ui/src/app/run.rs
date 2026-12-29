//! **启动装配**（自 `lib.rs` 外移，E7）：`run(opts)` 把配置/语言/会话表/主窗口装配起来，
//! 并把首帧前的命令队列、退出时的现场交回装配层。`RunOutcome`/`StartupOptions`/`LogProblem`
//! 仍由 crate 根重导出给 `pc-app`。

use crate::*;

/// 一次运行的产出。
///
/// 两样东西分开：`state` 是现场（要落盘），`events` 是**要写进日志的事实**
/// （拖进来几个文件、提示框点了哪个按钮）。
///
/// 为什么事件不在这里直接写日志：`docs/CONVENTIONS.md` 规定 ui 不碰文件。
/// ui 只负责"发生了什么"，落盘由装配层做——这样"写失败怎么办"只有一个地方要想。
#[derive(Default)]
pub struct RunOutcome {
    pub state: Option<StateDoc>,
    pub events: Vec<String>,
}

/// 启动参数。**不含任何框架类型**——这是装配层能拿到的全部入口信息。
pub struct StartupOptions {
    pub title: &'static str,
    /// 配置模块（唯一入口）。
    ///
    /// 界面只拿它读值与请求写，不自己解析 config.toml，也不自己判断合法性。
    pub config: ConfigService,
    pub lang: LangPack,
    pub dump_state_to: Option<PathBuf>,
    /// 快照是否走**异步模式**（`--dump-state` 默认 `true`：真窗口 + 真异步路径 + 静止屏障；
    /// `--dump-state-sync` 为 `false`：旧同步旁路，仅保留作对照）。
    pub dump_async: bool,
    /// 诊断：启动后先程序化分发一次该命令，用来验证
    /// 「keymap -> action -> 命令执行」这一段通路（跳过键盘输入层）。
    /// 可重复：按给定的顺序逐条跑（判据常要先造现场再触发命令）。
    pub diag_dispatch: Vec<CommandId>,
    /// 诊断：启动后自动跑一次压力任务（次数）。验证"能报进度、能取消、界面不卡"。
    pub diag_task: Option<u64>,
    /// 诊断：跑任务后多少毫秒自动取消。验证取消时延。
    pub diag_cancel_after_ms: Option<u64>,
    /// 诊断：发多少条**未登记**的高频事件（模拟鼠标移动）。
    ///
    /// 用来证明"白名单真的拦得住"：这些事件一条都不该进日志，
    /// 但 `filtered` 计数必须等于这个数——否则"没记"可能只是"没发"。
    pub diag_log_flood: Option<u64>,
    /// 上次的程序现场（窗口位置、会话栈、视图现场）。
    pub state: StateDoc,
    /// 这份现场是不是**从磁盘读来的**。
    ///
    /// 决定窗口尺寸听谁的：读到了就听 `state.json`（那是用户实际调成的大小），
    /// 读不到（首次运行 / 文件损坏已留档）才用 config 里的默认尺寸。
    /// 这不违反"一处事实"——config 只是**出厂默认**，不是第二份现状。
    pub state_from_disk: bool,
    /// 退出时是否回传现场。
    ///
    /// **dump 模式必须为 false**：探针不能改变被测对象。否则每跑一次
    /// `--dump-state`，用户真实的窗口现场就被探针开的那一份覆盖掉了。
    pub persist: bool,
    /// 写回配置。ui 不碰磁盘，落盘由装配层做（见 `docs/CONVENTIONS.md` · 谁碰磁盘）。
    pub save_config: Option<std::sync::Arc<dyn Fn(&Settings) -> Result<(), String> + Send + Sync>>,
    /// 重新加载语言包。改语言必须**整包换掉**，不能只改一个 tag。
    pub load_lang: Option<std::sync::Arc<dyn Fn(&str) -> LangPack + Send + Sync>>,
    /// 日志出口。
    ///
    /// ui 只做一件事：把"发生了什么"描述成 [`LogEvent`] 送出去。
    /// **记不记由出口决定**——它持有登记表，也由装配层按用户配置装好。
    /// 界面里不许出现 `if 值得记 { ... }`：那个判断一旦散落在这里，
    /// 改策略要动十处，而且每处都得先知道"日志量会不会爆"。
    pub log: Option<Rc<dyn LogPort>>,
    /// 诊断：启动后直接用这些路径各开一条比较会话（等价于"拖进来两个路径"）。
    ///
    /// 存在的理由：拖放没法在自动化里合成（`WM_DROPFILES` 要跨进程写内存），
    /// 而没有它，"进比较页 + 两侧就绪"这条判据就只剩肉眼。参数比坐标稳。
    ///
    /// **可重复给多次**：标签拖拽要先有几个标签才测得了，而从主页"双击会话开标签"
    /// 一旦开了第一条就跳进比较页、树跟着消失，再点不到了。给两次就能凑出多标签。
    pub diag_open_pair: Vec<(String, String)>,
    /// 诊断：开一条**文本比较空壳**会话（只建壳，不读盘）。
    ///
    /// 文本页要到阶段 1 才有真内容，而"页面画得对不对"现在就得能看、能截图。
    /// 与 `diag_open_pair` 分开：那条开的是文件夹会话（两个文件=合成行），
    /// 走的是另一条渲染分支。
    /// 可重复：每给一次就开一条文本会话（要验"两条文本会话来回切"就得开两条）。
    pub diag_text_pair: Vec<(String, String)>,
    /// 诊断：启动后依次切到第 n 个标签（0 起，可重复）。
    pub diag_activate: Vec<usize>,
    /// 诊断：给文本页某一侧设光标/选区，`side:r,c-r,c`（0 起）。
    pub diag_caret: Option<String>,
    /// 诊断：把光标落到某一侧，`r-c`（0 起）。
    pub diag_text_sel: Option<String>,
    /// 诊断：对光标那一侧做一次行操作（`insert` / `delete`）。
    pub diag_line_op: Option<String>,
    /// 诊断：把当前选中文字送系统剪贴板。
    pub diag_copy_sel: bool,
    /// 诊断：覆写 / 关页确认的答案（`true` = 是，`false` = 否，`None` = 真弹框）。
    pub diag_save_confirm: Option<bool>,
    /// 诊断：双击表格第 n 行（走真实入口 `dbl_click_row`）。
    pub diag_dbl_row: Option<usize>,
    /// 诊断：从「最近会话」里打开第 n 条（saved / auto）。
    pub diag_history: Option<(bool, usize)>,
    /// 诊断：开一个**编辑器试用窗**（第一步的验收台）。`Some("")` = 用内置样本文本。
    ///
    /// 为什么单开一个窗：文本页的两栏要等缓冲区与比较模块，而"光标准不准、
    /// 选区对不对、剪贴板通不通"现在就得能试。单开一个窗，进出的只有一份行数组，
    /// 试出来的问题就一定是内核的问题。
    pub diag_edit_demo: Option<String>,
    /// 诊断：开完之后展开这几个相对路径。**可重复给多次**。
    ///
    /// 展开折叠是鼠标点击的结果，判据造不出来——而没有它就只能截图看，
    /// 断言不到展开后第几行是什么。给 rel_path 而不是行号：
    /// 行号会随折叠状态变，rel_path 不会。
    pub diag_toggle: Vec<String>,
    /// 诊断：`Some(true)` = 目标侧设成左，`false` = 右，`None` = 不碰（默认左）。
    ///
    /// 为什么需要：目标侧平时靠"鼠标点中哪一侧"决定，判据点不到；
    /// 而「选择本侧…」的结果、以及将来粘贴落点，全看它。
    pub diag_side: Option<bool>,
    /// 诊断：按顺序"点"若干行（`<行号>:<left|right>[:ctrl|shift]`，`reset` = 重投影）。
    /// P0 的判据靠它造出单选 / Ctrl / Shift / 重排作废这四种现场。
    pub diag_select: Vec<String>,
    /// 诊断：开完之后把视图过滤器设成这个键（`all` / `differences` / `same` …）。
    pub diag_filter: Option<String>,
    /// 诊断：展开族动作，按顺序执行（`all` / `collapse` / `+rel` / `-rel`）。
    ///
    /// 全部展开、折叠某一支都是"点出来的"结果，判据合成不了鼠标点击；
    /// 没有它，P2 那三条判据就只能截图看。
    pub diag_expand: Vec<String>,
    /// 同上，但排在选中**之后**执行（判"展开后选中认回"必须这个顺序）。
    pub diag_expand_after: Vec<String>,
    /// 诊断：按顺序"按"若干次 F7 / Shift+F7（`next` / `prev`）。
    pub diag_nav: Vec<String>,
    /// 诊断：查找词，等价"Ctrl+F 输入 + 回车"。
    pub diag_find: Option<String>,
    /// 诊断：查完之后再按一次 F3 / Shift+F3（`true` = 后退）。
    ///
    /// 与 `diag_find` 配合验"查到第一处 → 接着往下一处"；单独用没有意义
    /// （没查过就按 F3 等于开查找框）。
    pub diag_find_step: Option<bool>,
    /// 诊断：按键序列（`up` / `down` / `ctrl-a`），喂给同一个 `compare_key`。
    pub diag_key: Vec<String>,
    /// 诊断：**选中之后**再换视图过滤器 —— P0「重排作废」的真实现场。
    pub diag_filter_after: Option<String>,
    /// 诊断：连按 F5 的次数（每次一项）。刷新是异步的，dump 模式下同步跑。
    pub diag_refresh: Vec<String>,
    /// 诊断：`<相对路径>:<秒>` —— 把该行的基线前移 N 秒（造"上次载入时的样子"）。
    pub diag_touch: Vec<String>,
    /// 诊断：`<相对路径>:<秒>` —— 把已登记的首疑时间推 N 秒（模拟"这一侧被同步成别的时间"）。
    pub diag_shift_orig: Vec<String>,
    /// 诊断：地址栏输入，`<left|right>:<路径>`，等价"打进框里 + 回车"。
    ///
    /// 走的是**同一个提交函数**（`commit_addr`）：键盘输入本身由 `TextField`
    /// 的 IME 通路负责（`s24a` 已验过），这里替的是"回车那一下"。
    pub diag_addr: Vec<String>,
    /// 诊断：开这条会话时带上过滤规则，`(键, 值)` 可重复给多次。
    ///
    /// 键就是 `SessionRules` 上那四个字段名：`include_files` / `exclude_files` /
    /// `include_folders` / `exclude_folders`（值 = 分号分隔的通配符）。
    /// 会话编辑窗那四个输入框自动化填不进去；没有它，"过滤规则到底生效没生效"
    /// 就只剩肉眼看表——2026-11-04 搭档实报过它不生效（引擎根本没接这条规则）。
    pub diag_rules: Vec<(String, String)>,
    /// 诊断：往当前会话的操作历史里灌 N 行。
    ///
    /// 存在的理由和 `diag_open_pair` 一样——**判据要能造出那个场景**：
    /// 「日志多到装不下时滚动条出不出现」这种判据，靠正常操作造不出 20 行。
    pub diag_log_lines: Option<u32>,
    /// 往比较页灌这么多假行，用来压"十万行"下的窗口化与滚动。
    pub diag_big_rows: Option<usize>,
    /// 启动就直接比较这两样（系统右键菜单、命令行拖入都走这条）。
    ///
    /// 与 `diag_open_pair` 的区别：这条**由装配层判好类型**再传进来
    /// （目录对 = 文件夹比较，两个可当文本的文件 = 文本比较），
    /// 判断不了就压根不进来 → 落在主页。判类型要读文件内容，那是装配层的事。
    pub start_compare: Option<(ModuleKind, String, String)>,
    /// 两个非文本文件：先按文件夹会话开合成行，再自动打开精确比较窗（`(左, 右)`）。
    pub start_exact_pair: Option<(String, String)>,
    /// 诊断：直接把第 n 个标签分离出去（等价于"把它拖到标签栏外松手"）。
    ///
    /// 为什么要这条参数：拖拽手势在自动化里不稳（一次成一次不成），
    /// 而"写交接单 → 拉新实例 → 本窗口放手"这段才是真正会出错的地方。
    /// 把这段从手势里摘出来，判据就不再依赖鼠标时序。
    pub diag_detach: Option<usize>,
    /// 诊断：启动就给第 n 个标签开右键菜单。
    ///
    /// 为什么要这条参数：菜单的落点是**算出来的**（当前标签左边界 + 标签条下沿），
    /// 鼠标右键在无界面模式里合成不出来，而"贴哪条标签、贴在哪个高度"正是要验的东西。
    pub diag_tab_menu: Option<usize>,
    /// 诊断：启动就把工具栏「差别▾」的下拉摆出来。
    ///
    /// 为什么要它：那颗三角只有几像素宽，脚本点不中（实测横扫 296–330 全落空）；
    /// 而浮层的三条收口（`Esc` / 点别处 / 失活）都得先有个开着的浮层才验得了。
    pub diag_filter_flyout: bool,
    /// 诊断：启动就打开某条历史会话的**编辑窗**（`(true, i)` = 用户保存第 i 条）。
    ///
    /// 为什么需要它：用户提过"点文本会话别弹出文件夹编辑窗"。这条错误只在
    /// **编辑窗单例复用**时出现，靠手点要凑场景；给个参数就能断言 `edit_kind`。
    ///
    /// 是 `Vec` 而不是一个：传两次就能复现"先开文件夹窗、再点文本会话"的复用路径。
    pub diag_edit: Vec<(bool, usize)>,
    /// 诊断：启动就走一次复制（`Some(true)` = 源在左）。
    /// 诊断：自动跑一次复制。存**来源侧名字**（0/1）。
    pub diag_copy: Option<usize>,
    /// 诊断：复制对话框打开后直接开始执行（不等点「是」）。
    pub diag_copy_run: bool,
    /// 诊断：复制开始 N 毫秒后替用户点「取消」。`None` = 正常跑到底。
    pub diag_copy_cancel_after: Option<u64>,
    /// 诊断：假装磁盘"放不下旧文件 + 新文件"，把「先删旧」那一档摆出来。
    ///
    /// 真实磁盘上凑不出这个局面（要有几百 GB 的旧文件才逼得出来），
    /// 而它恰恰是**唯一需要用户拍板**的一档。旧栈也是用静默钩子模拟勾选
    /// （`FQuietPrerelease`），这里只是把"局面"也一起模拟出来。
    pub diag_prerelease: bool,
    /// 诊断：连「先删旧」的勾选态一起模拟（`--diag-prerelease=tick`）。
    pub diag_prerelease_tick: bool,
    /// 诊断：启动就走一次对齐类动作（`--diag-align cut|copy|paste|delete|rename:<名字>`）。
    ///
    /// 对齐类的入口要**有选中行**才走得通，而脚本点不到表格里的行；
    /// 有了它整条链路（剪贴板 → 预演 → 窗口 → 落盘）可以在真盘上跑一遍。
    pub diag_align: Option<String>,
    /// 诊断：对齐对话框打开后直接点「是」（`--diag-align-run`）。
    pub diag_align_run: bool,
    /// 诊断：在表格第 N 行、某一列上开右键菜单，并可选地走一遍资源管理器那一项
    /// （`--diag-ctx <行>:<left|right>:<open|reveal|menu>`）。
    ///
    /// 菜单是自绘的，脚本点不到第 19、20 项；而这两项要 **真有目标** 才可点，
    /// "点中右列时开的是右侧那份"这种判据只能靠它把菜单摆出来再看 dump。
    pub diag_ctx: Option<String>,
    /// 诊断：这次复制用哪种覆盖方式（`--diag-copy left:force` 的第二段）。
    ///
    /// 强制覆盖与「新替旧」在盘上的差别只有一处——目标更新的那些也照写。
    /// 没有这个参数，就只能靠手点菜单项才看得见那条路。
    pub diag_copy_mode: pc_core::ConflictMode,
    /// 启动时要不要按 `state.json` 恢复会话栈。
    ///
    /// 分离出去的新实例要传 `false`：它是**接手一条会话**来的，
    /// 恢复上一份现场等于把原窗口的所有标签又开一遍——"分离"变成"整套复制"。
    /// 窗口尺寸、列宽这些现场仍然照常恢复。
    pub restore_sessions: bool,
    /// 文件系统能力。
    ///
    /// 界面**不自己 `std::fs`**：路径存不存在、是文件还是目录，这些都从这一层问。
    /// 好处不只是"能换成假实现做测试"——同一份校验在真机与验收脚本里走的是同一段代码。
    pub fs: Arc<dyn FileSystem>,
}

/// 日志写入的异常。正常运行时是 `None`。
///
/// 两种都要显示在界面上：日志是排障依据，用户打不开主文件却没人告诉他，
/// 唯一的结论就是"程序没记"。
///
/// 注意 `EmitOutcome::Filtered` **不在**这里——"这条不该记"是策略生效，
/// 不是异常。把筛选结果当错误显示，等于把正常变噪音。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LogProblem {
    /// 主文件被占用，记录改写到备用文件（含备用文件路径）。
    AltPath(String),
    /// 连备用文件都写不进去（含技术详情）。
    Failed(String),
}

/// 启动应用，开主窗口。
///
/// 返回**退出时的程序现场**（`persist` 为 false 时返回 `None`）。
/// 落盘由装配层负责：ui 只产出数据，"写失败怎么办"只有一个地方要想
/// （见 `docs/CONVENTIONS.md` · 谁碰磁盘）。
pub fn run(opts: StartupOptions) -> RunOutcome {
    // 时间线从这里起算：后面所有 `mark` 都是"距启动多少毫秒"，
    // 于是"窗口出现 / 扫完 / 第一行上屏"能排在同一根轴上比。
    trace::mark("run:enter");
    let StartupOptions {
        title,
        config,
        lang,
        dump_state_to,
        diag_dispatch,
        diag_task,
        diag_cancel_after_ms,
        diag_log_flood,
        state,
        state_from_disk,
        persist,
        log,
        save_config,
        load_lang,
        fs,
        diag_open_pair,
        diag_text_pair,
        diag_activate,
        diag_caret,
        diag_text_sel,
        diag_line_op,
        diag_copy_sel,
        diag_save_confirm,
        diag_dbl_row,
        diag_history,
        diag_edit_demo: _,
        diag_toggle,
        diag_side,
        diag_select,
        diag_filter,
        diag_expand,
        diag_expand_after,
        diag_nav,
        diag_find,
        diag_find_step,
        diag_key,
        diag_filter_after,
        diag_refresh,
        diag_touch,
        diag_addr,
        diag_shift_orig,
        diag_rules,
        diag_log_lines,
        diag_big_rows,
        start_compare,
        start_exact_pair,
        diag_detach,
        diag_tab_menu,
        diag_filter_flyout,
        diag_edit,
        diag_copy,
        diag_copy_run,
        diag_copy_cancel_after,
        diag_prerelease,
        diag_prerelease_tick,
        diag_copy_mode,
        diag_align,
        diag_align_run,
        diag_ctx,
        restore_sessions,
        dump_async,
    } = opts;

    // 关窗那一刻把现场与事件放进这个槽，事件循环结束后交回装配层。
    let outcome: Rc<RefCell<Option<RunOutcome>>> = Rc::new(RefCell::new(None));
    let outcome_in = outcome.clone();

    // 拆成两段量：`Application::new()`（平台 + 字体系统 + 键盘表）与
    // `run()`（事件循环起跑到回调）。这两段的优化手段完全不同，
    // 合成一个数就只剩"慢"，不知道该动哪儿。
    let app_build = std::time::Instant::now();
    let application = Application::new();
    trace::took("app:build", app_build);
    application.run(move |cx: &mut App| {
        // 时间线上这一段是"框架起来了"：从 `run:enter` 到这里是 `Application::new()`
        // 的初始化，到 `win:open-done` 才是原生窗口真的存在。
        trace::mark("app:init");
        // 作用域登记表必须先装：任何 global 查询都依赖它，漏了会 panic。
        ScopeRegistry::install(cx);

        let theme = Theme::from_settings(config.effective());
        let metrics = Metrics::new(
            &theme,
            Density::from_name(&config.effective().ui.density),
        );
        let table = CommandTable::build(&config.effective().keymap);

        // 快捷键不再注册成 gpui `KeyBinding` / `RunAction`（那会在根节点之前抢事件）；
        // 统一由软件级快捷键管理器在根捕获阶段被动接管（见 `common/shortcuts.rs`）。
        // `table` 仍交给 `Shell::new`，由管理器装载一站登记。
        cx.clear_key_bindings();
        let _ = &table;

        let state_for_view = state.clone();
        let async_plan_slot: Rc<std::cell::RefCell<Option<crate::app::async_dump::AsyncDumpPlan>>> =
            Rc::new(std::cell::RefCell::new(None));
        let plan_slot_in = async_plan_slot.clone();
        let diag_dispatch_for_plan = diag_dispatch.clone();
        let async_dump_path = dump_state_to.clone().unwrap_or_default();
        let view = cx.new(|cx| {
            // Shell 作为协调者，在这里**恢复会话栈**并把结果转告命令模块。
            // 会话本身不知道命令模块存在——这条边界是两级协调的第一级。
            let mut sessions = SessionTable::new();
            // 恢复会话栈：**连两条路径一起还原**，否则恢复出来的会话没有页面
            // （只在状态栏数得出来，界面上一个都看不见——这个坑踩过）。
            let mut restored: Vec<(pc_core::command::SessionId, compare::CompareDoc)> = Vec::new();
            for saved in state_for_view.sessions.iter().filter(|_| restore_sessions) {
                let Some(module) = ModuleKind::from_key(&saved.module) else {
                    continue;
                };
                if module == ModuleKind::Empty {
                    continue; // 主页不是会话
                }
                let (id, change) = sessions.push(module);
                if let Some(change) = change.as_ref() {
                    apply_session_change(cx, change);
                }
                // 类型优先看记录里的 kind；旧文件没有这一项就按 module 推。
                let kind = ModuleKind::from_key(&saved.kind).unwrap_or(module);
                let mut doc = compare::CompareDoc::new(kind);
                // 恢复会话的自动刷新间隔沿用全局当前默认（旧行为），其余规则保持默认。
                doc.set_auto_refresh_sec(config.effective().diff.auto_refresh_sec);
                // 路径可能已经不在了（U 盘拔了、目录改名）：**照样恢复**，
                // 由校验把问题标在那一侧——用户能看见"这条会话还在，只是左路径没了"，
                // 比默默丢掉这条会话好得多。
                if !saved.left.is_empty() {
                    doc.set_side(fs.as_ref(), compare::Side::Left, &saved.left);
                }
                if !saved.right.is_empty() {
                    doc.set_side(fs.as_ref(), compare::Side::Right, &saved.right);
                }
                restored.push((id, doc));
            }
            // 上次是空栈（停在主页）就保持空：不凭空造一个会话出来，
            // 否则"把会话全关了"这件事下次启动就不算数了。
            let mut shell = Shell::new(
                sessions,
                state_for_view.clone(),
                log.clone(),
                save_config.clone(),
                load_lang.clone(),
                cx.focus_handle(),
                title,
                theme,
                metrics,
                config.clone(),
                lang,
                table,
                fs.clone(),
            );
            // 页面数据按会话号对齐：栈已经在上面的循环里建好，这里只是挂上内容。
            shell.diag_save_confirm = diag_save_confirm;
            crate::session::controller::restore_docs(&mut shell, restored);
            // 剪贴板引用计数 = 开着的文件夹比较页数（启动恢复的会话也算）。
            let folder_docs = shell
                .session.docs()
                .iter()
                .filter(|(_, d)| d.kind() == ModuleKind::Folder)
                .count();
            shell.set_folder_clip_refs(folder_docs);
            // 同步 dump（`--dump-state-sync`/旧口径）才开 `dump_mode`（不开后台任务、走同步旁路）；
            // 默认 `--dump-state` 走异步快照：真窗口、真异步路径，等静止屏障再写快照。
            shell.dump_mode = dump_state_to.is_some() && !dump_async;
            shell.folder_diag.set_async_dump(dump_async);
            // 诊断：带过滤规则开会话（判据造"用户填了过滤规则"的场景）。
            shell.diag_rules = diag_rules.clone();
            // **启动一律落在主页**，除非这次"有人指定了要开什么"：
            // 系统右键菜单/命令行给了两条路径（`start_compare`），或诊断入口指定了一对。
            // 否则恢复出来的会话只回到标签与树上，**不自动跳进比较页**——
            // 双击 exe 是想先看看有哪些会话，不是想接着上次那条继续（用户报过这个）。
            if start_compare.is_none() && diag_open_pair.is_empty() && diag_text_pair.is_empty() {
                shell.session.set_viewing_home(true);
            }
            // 诊断入口要在**视图构造这就做完**，不能丢进 `cx.defer`：
            // dump 模式在一次事件循环之后才快照，延迟到那时就断言不到了
            // （`--diag-dispatch` 在 dump 模式下失效就是这个原因）。
            // 命令行/右键菜单进来的比较优先：它带着明确的两侧，不该再问一遍。
            match start_compare.clone() {
                Some((kind, left, right)) => {
                    shell.open_or_activate(kind, left, right, cx);
                    // 两个非文本文件：文件夹页开好（合成行）后直接摆出精确比较窗。
                    if let Some((a, b)) = start_exact_pair.clone() {
                        shell.open_exact_window_diag(a, b, None, None, cx);
                    }
                }
                None => {
                    // 文本空壳优先：它自带两条路径，与"文件夹会话"是两条不同的渲染分支。
                    // 文本诊断要在**开会话之前**知道编辑落在哪一栏：`sel.target_side`
                    // 是开会话之后才设的（见下面 `set_target_side`），那时诊断已经跑完了。
                    for (left, right) in diag_text_pair.clone() {
                        shell.diag_text_shell(left, right, cx);
                    }
                    for (left, right) in diag_open_pair.clone() {
                        shell.diag_open_pair(left, right, cx);
                    }
                }
            }
            // 预演模拟与自动确认开关先就位（同步/异步快照同一份）。
            shell.folder_diag.set_copy_diag(
                diag_copy_run,
                diag_copy_cancel_after,
                diag_prerelease,
                diag_prerelease_tick,
            );
            shell.folder_diag.set_align_diag(diag_align_run);
            if dump_async {
                // 异步快照：只开会话（已在上面发起），其余诊断按阶段在静止屏障后跑。
                if let Some((saved, index)) = diag_history {
                    shell.open_history_entry(saved, index, cx);
                }
                *plan_slot_in.borrow_mut() = Some(crate::app::async_dump::AsyncDumpPlan {
                    path: async_dump_path.clone(),
                    persist,
                    diag_dispatch: diag_dispatch_for_plan.clone(),
                    diag_toggle: diag_toggle.clone(),
                    diag_expand: diag_expand.clone(),
                    diag_side,
                    diag_filter: diag_filter.clone(),
                    diag_select: diag_select.clone(),
                    diag_dbl_row,
                    diag_expand_after: diag_expand_after.clone(),
                    diag_touch: diag_touch.clone(),
                    diag_addr: diag_addr.clone(),
                    diag_refresh: diag_refresh.clone(),
                    diag_shift_orig: diag_shift_orig.clone(),
                    diag_filter_after: diag_filter_after.clone(),
                    diag_nav: diag_nav.clone(),
                    diag_find: diag_find.clone(),
                    diag_key: diag_key.clone(),
                    diag_find_step,
                    diag_big_rows,
                    diag_log_lines,
                    diag_detach,
                    diag_caret: diag_caret.clone(),
                    diag_text_sel: diag_text_sel.clone(),
                    diag_line_op: diag_line_op.clone(),
                    diag_copy_sel,
                    diag_activate: diag_activate.clone(),
                    diag_tab_menu,
                    diag_filter_flyout,
                    diag_edit: diag_edit.clone(),
                    diag_copy,
                    diag_copy_mode,
                    diag_align: diag_align.clone(),
                    diag_ctx: diag_ctx.clone(),
                });
            } else {
            // 展开要在开路、灌行之后：得先有树，行才有地方展开。
            for rel in diag_toggle.clone() {
                shell.diag_toggle_path(&rel, cx);
            }
            // 展开族动作：与逐个 toggle 同一个阶段（先有树才谈得上展开）。
            for op in diag_expand.clone() {
                shell.diag_expand_op(&op, cx);
            }
            // 目标侧：放在过滤器之后、选择之前（选择读它）。
            if let Some(left) = diag_side {
                if let Some(doc) = shell.active_doc_mut() {
                    doc.set_target_side(if left {
                        crate::selection::SelSide::Left
                    } else {
                        crate::selection::SelSide::Right
                    });
                }
            }
            // 过滤器要在展开之后设：它决定"哪些行存在"，与展开态正交。
            if let Some(key) = diag_filter.clone() {
                shell.diag_set_filter(&key, cx);
            }
            // 进页默认选中左边第一行。界面路径由投影最后一批落（`apply_projection`），
            // dump 路径没有那一批，所以在这里补一次——两边必须给同一个答案，
            // 否则判据说"没选中"、屏幕上却选着（这类分歧最难查）。
            shell.select_first_row_once(cx);
            // 选中放在过滤之后：行集定了，行号才有意义。
            //
            // ⚠ **不能在这里直接执行**：界面路径的投影是异步的，这里跑的时候
            // 行还是空的，而扫描完成后的 `start_projection` 会按"行集重排"把
            // 选中清掉——表现为"判据说选中了，屏幕上一点颜色都没有"（实测）。
            // 所以交给 `queue_diag_select`：dump 模式立刻跑，界面模式等最后一批落地。
            shell.queue_diag_select(diag_select.clone(), cx);
            // 「双击第 n 行」：行集齐了才点得到，所以走 queue（与选中同一条理由）。
            if let Some(row) = diag_dbl_row {
                shell.queue_diag_dbl(row, cx);
            }
            // 「从最近会话打开第 n 条」：走真实入口（主页/会话树点的是同一个函数）。
            if let Some((saved, index)) = diag_history {
                shell.open_history_entry(saved, index, cx);
            }
            // "选中之后再展开"：dump 模式下上一步已经同步跑完，这里能验"认回"。
            for op in diag_expand_after.clone() {
                shell.diag_expand_op(&op, cx);
            }
            // 诊断的刷新分两段，顺序是判据的一部分：
            //   touch（造历史差）→ 刷一次 → reset-baseline（模拟用户同步）→ 剩下的次数
            // 这样能在一个进程里演完"检出 → 同步 → 解除"。
            for spec in diag_touch.clone() {
                shell.diag_touch(&spec);
            }
            // 地址栏：与"打进框里再回车"同一条路（`commit_addr`）。
            for spec in diag_addr.clone() {
                shell.diag_addr(&spec, cx);
            }
            let mut plan: Vec<usize> = diag_refresh
                .clone()
                .iter()
                .map(|s| s.parse().unwrap_or(1))
                .collect();
            if let Some(first) = plan.first_mut() {
                if *first > 0 {
                    shell.diag_refresh(cx);
                    *first -= 1;
                }
            }
            // 模拟"用户同步了这一侧"：把它已登记的首疑时间推走，下一刷就该解除。
            for spec in diag_shift_orig.clone() {
                shell.diag_shift_orig(&spec);
            }
            // 刷新：每次"按一下 F5"。放在导航之前——导航要跑在刷新后的行集上。
            for n in plan {
                for _ in 0..n {
                    shell.diag_refresh(cx);
                }
            }
            // "选中之后再换过滤器"：换过滤器 = 行集重排 → 选中与光标整体作废。
            // 这是 P0 那条"重排作废"在界面上唯一能亲手点到的入口（工具栏 11 档）。
            if let Some(key) = diag_filter_after.clone() {
                shell.diag_set_filter(&key, cx);
            }
            // 键盘排在选中之后：它测的正是"选中之后再按方向键/全选"。
            //
            // 但**排在查找之后**（见下面 `queue_diag_find`）：查找是"先打字再按键"，
            // 顺序反了就没法验"查完之后按 Esc / 再按 Ctrl+F 会怎样"。
            // 这两组互不影响（方向键/全选不看查找词），所以只调这一处顺序。
            // 导航与查找排在最后：它们依赖"最终的行集与展开态"。
            //
            // 界面模式下**行集还不存在**（扫描在后台线程，这个闭包是开窗时跑的），
            // 此处直接跑等于对着空表跳——一行都命中不了，日志写一句"没有匹配项"
            // 就结束（2026-11-05 实测：GUI 里 `--diag-find` 从来没生效过，dump 模式却正常）。
            // 所以交给 `queue_diag_nav` / `queue_diag_find`：dump 模式当场跑，
            // 界面模式排到"最后一批投影落地"之后再跑。
            shell.queue_diag_nav(diag_nav.clone(), cx);
            if let Some(needle) = diag_find.clone() {
                shell.queue_diag_find(needle, cx);
            }
            // 键盘（方向键 / 全选 / F7 / Ctrl+F）：排在查找之后，
            // 这样"查一次 → 再按键"才表达得出来。
            for spec in diag_key.clone() {
                shell.diag_key(&spec, cx);
            }
            // F3 / Shift+F3 排在"填词并查一次"之后：它测的正是"接着上一处往下"。
            if let Some(backward) = diag_find_step {
                shell.queue_diag_find_step(backward, cx);
            }
            // 灌行同理：先有活动会话，行才有地方落。
            if let Some(n) = diag_big_rows {
                shell.diag_fill_rows(n);
            }
            // 灌日志要在开路之后：得先有一个活动会话，行才有地方落。
            if let Some(n) = diag_log_lines {
                shell.diag_fill_log(n);
            }
            // 分离放在开路之后：先有标签，才有得分离。
            if let Some(index) = diag_detach {
                shell.diag_detach(index, cx);
            }
            // 文本页"造现场"：光标/选区 → 行操作 → 剪贴板。
            // 顺序就是依赖顺序：先有光标位置，行操作才知道动哪一行。
            if let Some(spec) = diag_caret.clone() {
                shell.diag_text_caret(&spec, cx);
            }
            if let Some(spec) = diag_text_sel.clone() {
                shell.diag_text_sel(&spec, cx);
            }
            if let Some(op) = diag_line_op.clone() {
                shell.diag_line_op(&op, cx);
            }
            if diag_copy_sel {
                shell.diag_copy_sel(cx);
            }
            // 切标签放在开路之后（要先有标签）。顺序有意义：连着切几次
            // 正好造出"开第二条会话、再切回第一条"的现场。
            for index in diag_activate.clone() {
                shell.diag_activate(index, cx);
            }
            // 标签右键菜单放在最后：位置要用**这一帧量到的**标签几何，
            // 早于开路就一个标签都没有。
            if let Some(index) = diag_tab_menu {
                shell.diag_tab_menu(index, cx);
            }
            // 「差别▾」的下拉：位置固定在工具栏那一行下方（与点三角算出来的落点同形）。
            if diag_filter_flyout {
                let m = shell.metrics;
                shell.open_filter_flyout(m.gap.value() * 12.0, m.row_height.value(), cx);
            }
            // 按顺序逐条开：第二次会走"复用已有编辑窗"的路径，
            // 正好复现"先开文件夹窗、再点文本会话"那个错。
            for (saved, index) in diag_edit.clone() {
                shell.open_session_editor_for(saved, index, cx);
            }
            // 复制对话框排在最后：它要有会话、**也要有行**。
            // 启动闭包跑的时候扫描还在后台，`rows` 是空的——直接调用会以
            // "没有选中项"收场。所以界面模式下排队，等最后一批投影落地再走。
            if let Some(src_side) = diag_copy {
                shell.queue_diag_copy(src_side, diag_copy_mode, cx);
            }
            if let Some(spec) = diag_align.clone() {
                shell.queue_diag_align(spec, cx);
            }
            if let Some(spec) = diag_ctx.clone() {
                shell.queue_diag_ctx(spec, cx);
            }
            // 定时重新比较（F-02）：装一次，之后由代次自己续命。
            // dump 模式不装：快照是一次性写的，进程下一拍就退，装了也跑不到。
            if !shell.dump_mode {
                shell.arm_auto_refresh(cx);
            }
            }
            shell
        });

        // 动作处理器：**App 级**，这是本项目当前唯一走通的路径。
        //
        // 两条试过但不行的路：
        // - `div().on_action(...)`（元素级）：只在「焦点元素的 dispatch 路径」上触发，
        //   而焦点在 entity、没绑到那个 div 上，action 落进空处。
        // - `Context::on_action(...)`（窗口级）：写在 render 里会 panic，
        //   因为它在首帧 render 中途去取 dispatch_tree 的活动节点，那时还没建立。
        //
        // ⚠ 已知限制：App 级是全进程共享的。**多开会话时**每个窗口各注册一份，
        // 一次按键会让所有窗口的处理器都跑。届时需要在 handler 里判断
        // "这个 action 属于哪个会话"——登记表已按 (会话, 类别) 存好了，
        // 缺的是"哪个会话此刻是活动窗口"这一条信息（gpui 侧拿）。
        // 单窗口阶段无歧义，先以可用为先。
        // 命令 → 执行：**一条通路，五条绑定**。
        //
        // 每条命令的注册长得一模一样（查作用域 → dispatch → notify），
        // 差别只有"哪个 action 类型"和"哪个 CommandId"。手抄五遍的下场是
        // S15b 踩到的那次：新加 About/QuitApp 时漏了注册，按 Ctrl+Q 毫无反应，
        // 而代码看起来"命令表里有、菜单里也有"。
        //
        // 所以收成宏：加一条命令 = 一行 `bind!(...)`，抄不错也漏不掉。
        macro_rules! bind_command {
            ($id:expr, $action:ty) => {{
                let v = view.clone();
                cx.on_action(move |_: &$action, cx: &mut App| {
                    v.update(cx, |this, cx| {
                        // 作用域判定放在**执行前**：同一个键在文件夹页与文本页
                        // 指向不同命令，靠的就是这一步。
                        if ScopeRegistry::allows(cx, this.session.active(), $id) {
                            this.dispatch($id, cx);
                            cx.notify();
                        }
                    });
                });
            }};
        }

        bind_command!(CommandId::ToggleTheme, ToggleTheme);
        bind_command!(CommandId::ToggleLanguage, ToggleLanguage);
        bind_command!(CommandId::ShowPrompt, ShowPrompt);
        bind_command!(CommandId::BackHome, BackHome);
        bind_command!(CommandId::OpenOptions, OpenOptions);
        bind_command!(CommandId::QuitApp, QuitApp);
        bind_command!(CommandId::About, About);
        bind_command!(CommandId::ToggleSessionTree, ToggleSessionTree);
        bind_command!(CommandId::ToggleLogPanel, ToggleLogPanel);
        bind_command!(CommandId::ToggleToolbar, ToggleToolbar);
        bind_command!(CommandId::NewFolderCompare, NewFolderCompare);
        bind_command!(CommandId::NewTextCompare, NewTextCompare);
        bind_command!(CommandId::CloseSession, CloseSession);
        bind_command!(CommandId::SaveSession, SaveSession);
        bind_command!(CommandId::SaveAsSession, SaveAsSession);
        bind_command!(CommandId::EditSession, EditSession);
        bind_command!(CommandId::CloseAllSessions, CloseAllSessions);
        // 工具栏那四条。前三条没有默认键位，注册的是 action——
        // 让 `--diag-dispatch filter_diff` 能走同一条路（判据不必去点鼠标）。
        bind_command!(CommandId::SwapSides, SwapSides);
        bind_command!(CommandId::FilterAll, FilterAll);
        bind_command!(CommandId::FilterDifferences, FilterDifferences);
        bind_command!(CommandId::FilterSame, FilterSame);

        // 上次的现场（逻辑像素）→ 物理像素：gpui 的 `px()` 是物理像素。
        // 存逻辑像素是因为 DPI 一变物理像素就变，而用户眼里的"这个窗口多大"不变。
        let scale = ScaleFactor::new(pc_platform::dpi::system_scale());
        let sc = scale.value();
        // 尺寸听谁的：读到现场就听它，否则听 config 的出厂默认。
        let (want_w, want_h, want_max) = if state_from_disk {
            (
                state.window.width,
                state.window.height,
                state.window.maximized,
            )
        } else {
            // config 里是整数（配置文本好写），现场里是逻辑像素（f32）。
            let s = config.effective();
            (
                s.window.width as f64,
                s.window.height as f64,
                s.window.maximized,
            )
        };
        let restore = Bounds {
            origin: point(px((state.window.x as f32) * sc), px((state.window.y as f32) * sc)),
            size: size(px((want_w as f32) * sc), px((want_h as f32) * sc)),
        };
        let open_bounds = if want_max {
            // Maximized 变体里的矩形是**恢复尺寸**，不是最大化尺寸——
            // 所以这里仍要传上次的普通尺寸，否则取消最大化后会变成满屏。
            WindowBounds::Maximized(restore)
        } else {
            WindowBounds::Windowed(restore)
        };

        let options = WindowOptions {
            window_bounds: Some(open_bounds),
            titlebar: Some(TitlebarOptions {
                title: Some("Plain Compare".into()),
                ..Default::default()
            }),
            ..Default::default()
        };

        let window_view = view.clone();
        let focus = view.read(cx).focus_handle.clone();
        // 主窗句柄留着：关窗回调是**进程级**的（选项窗关闭也会触发），
        // 要靠它判断"关的到底是哪个窗口"。
        trace::mark("win:open-begin");
        let main_window = cx
            .open_window(options, move |window, cx| {
                // 焦点必须显式给根视图：gpui 不会自动聚焦，
                // 拿不到焦点时按键事件根本不会分发到这里（表现是"快捷键没反应"）。
                window.focus(&focus);
                // 开窗这一刻就挂上尺寸观察：关窗回调拿不到 Window，
                // 所以要一路记下来，不能等关窗再取。
                window_view.update(cx, |shell, cx| shell.attach_window(window, cx));
                window_view
            })
            .expect("打开主窗口失败");
        trace::mark("win:open-done");

        // 诊断噪音：先灌一批**未登记**的高频事件，再看 dump 里 filtered 的计数。
        // 放在 dump 之前，这样同一次运行里就能同时验"拦住了"和"计数对得上"。
        if let Some(n) = diag_log_flood {
            let v = view.clone();
            cx.defer(move |cx| {
                v.update(cx, |shell, _| {
                    for _ in 0..n {
                        shell.emit(LogEvent::new(
                            SRC_MOUSE,
                            Actor::System,
                            Level::Debug,
                            "moved",
                        ));
                    }
                });
            });
        }

        // dump 与诊断分发都要等窗口渲染过一帧再执行：
        // dispatch_tree 是首次 render 时建立的，提前 dispatch 会 unwrap None 而 panic。
        // 诊断分发：下一帧执行（首帧的 dispatch tree 已经建好）。
        // gpui 只在活动窗口的分发树上找节点，而激活是异步的——
        // 同一帧内 dispatch 会静默落空。
        if let Some(total) = diag_task {
            let v = view.clone();
            cx.defer(move |cx| {
                v.update(cx, |shell, cx| {
                    shell.start_stress_task(cx, total, diag_cancel_after_ms);
                });
            });
        }

        // dump 模式下**不在这里排队**：下面那个 defer 自己会跑一次诊断命令再写快照。
        // 两处都排的后果不是"多跑一遍白花钱"，而是开/关型命令（`Ctrl+F` 这种 toggle）
        // 一开一关互相抵消，判据永远读到"没打开"。
        if !diag_dispatch.is_empty() && dump_state_to.is_none() {
            let view = view.clone();
            let ids = diag_dispatch.clone();
            cx.defer(move |cx| {
                for id in ids {
                    dispatch_command(cx, &view, id);
                }
                apply_diag_prompt_result(cx, &view);
            });
        }

        // dump 模式：**同一个 defer 里**先跑诊断命令、再写快照。
        //
        // 为什么不分两个 defer：`cx.defer` 的执行顺序不是"注册顺序"这么直观，
        // 分成两个就会有"快照先跑、命令后跑"的窗口期，表现为
        // `--diag-dispatch` 在 dump 模式下永远看不到效果（这个坑踩过一次）。
        // 合成一次，顺序就由代码本身保证，不依赖框架细节。
        if dump_async && dump_state_to.is_some() {
            // 异步快照：开真窗口后由驱动在 gpui 主循环里按阶段推进（见 common/async_dump.rs）。
            let v = view.clone();
            cx.defer(move |cx| {
                let _ = v.update(cx, |shell, cx| {
                    if let Some(plan) = async_plan_slot.take() {
                        shell.begin_async_dump(plan, cx);
                    }
                });
            });
            return;
        }
        if let Some(path) = dump_state_to.clone() {
            let view_for_dump = view.clone();
            let win_for_dump = main_window;
            cx.defer(move |cx| {
                for id in diag_dispatch.clone() {
                    dispatch_command(cx, &view_for_dump, id);
                }
                // 提示框是**独立窗口**，判据点不到按钮；这里替用户按一下
                // （走同一条 `on_prompt_result`，不旁路）。
                apply_diag_prompt_result(cx, &view_for_dump);
                // `--diag-paint N`：**先让真实事件循环跑 N 帧**再写快照。
                //
                // 为什么非跑帧不可：软折行（`sync_layout`）、视口尺寸（paint 里量）、
                // 两栏补高（要等折行结果）都只在渲染阶段成立。不跑帧就转储，
                // "一侧折行、另一侧补高"这类几何事实永远读不到——每行都是等高一条，
                // 2026-11-22 的错行就是这么漏掉的。
                //
                // 不用 `window.draw()` 手工画：那条路里窗口没有真实的布局与测量，
                // 实测拿到的仍是"全篇不折行"（且会在借用的 `App` 上 abort）。
                // 走 `on_next_frame` 才是真帧：画完一帧、量完视口、折完行。
                dump_after_layout(cx, win_for_dump, view_for_dump, path, persist);
            });
            // dump 模式到此为止：压力任务、日志灌水这些演示不该跑。
            return;
        }

        // 关窗时收现场。注册点必须在这里（一次性），不能放 render：
        // render 每次重绘都跑一遍，会把同一个回调注册成一堆。
        //
        // 用强引用而不是 weak：关窗时根视图可能已被丢弃，weak 升不上来就什么都存不下，
        // 而这个回调是记录窗口尺寸的最后一次机会。
        {
            let shell = view.clone();
            let slot = outcome_in;
            // ⚠ 这个回调是**进程级**的：任何一个窗口关闭都会触发，包括选项窗。
            // 所以第一件事是判断"关的是不是主窗口"——不判断的话，
            // 关掉选项窗就会被当成"主窗结束"，现场被提前收走；
            // 而主窗关闭时又因为还有选项窗开着，事件循环继续跑，
            // 用户看到一个孤零零的选项窗，它改的配置也已经没有主人可回传。
            // 只取 id（`read` 是去读根视图，不是读窗口）。
            let main_id = main_window.window_id();
            // 主窗的原生句柄：`attach_window` 在开窗闭包里把它填上了，这里读的是填好的值。
            let main_hwnd_for_modal = view.read(cx).main_hwnd;
            cx.on_window_closed(move |cx: &mut App| {
                let main_alive = cx.windows().iter().any(|h| h.window_id() == main_id);

                // 解除模态：把主窗重新启用。**幂等**，多调无妨。
                // 这一句必须在所有关闭路径上都能执行到——收口在进程级的
                // `on_window_closed`，选项窗无论是点「关闭」、点 X、还是按 Esc 都走这里。
                pc_platform::modal::release(main_hwnd_for_modal);

                // 先看选项窗还在不在：它被关掉时**必须**把句柄清掉。
                // 不清的后果不是"多记一个已关的窗口"这么轻——主窗有一层
                // "选项开着就挡住命中"的遮挡层（见 `options_shield`），
                // 句柄留着它就一直挡着，用户会发现主窗点不动、也找不到原因。
                shell.update(cx, |s, cx| {
                    let gone = match s.config.window {
                        Some(h) => !cx.windows().iter().any(|w| w.window_id() == h.window_id()),
                        None => false,
                    };
                    if gone {
                        s.config.window = None;
                        cx.notify();
                    }
                    // 会话编辑窗同理：句柄不清，下次点新建会以为"还开着"而只去激活
                    // 一个已经不存在的窗口。
                    if let Some(h) = s.edit_window {
                        if !cx.windows().iter().any(|w| w.window_id() == h.window_id()) {
                            s.edit_window = None;
                            s.edit_kind = None;
                            cx.notify();
                        }
                    }
                    // 两个模态子窗可能同时开着（选项窗 + 编辑窗）。`release` 是幂等的，
                    // 但关掉其中一个就把主窗放行了——另一个还在，得把它重新禁上。
                    if let Some(h) = s.edit_window {
                        if let Ok(hwnd) = h.update(cx, |_, w, _| crate::hwnd_of(w)) {
                            pc_platform::modal::attach(main_hwnd_for_modal, hwnd);
                        }
                    } else if let Some(h) = s.config.window {
                        if let Ok(hwnd) = h.update(cx, |_, w, _| crate::hwnd_of(w)) {
                            pc_platform::modal::attach(main_hwnd_for_modal, hwnd);
                        }
                    }
                    // 模态窗关掉 = 主窗刚被重新启用：无论刚才关的是哪个子窗（复制/粘贴/删除/精确比较），
                    // 都补一次重绘通知。局部刷新可能发生在主窗被禁用的那段时间里，那次 notify
                    // 未必能落成主窗的一帧；这里兜底，保证屏幕上的树与内存里的新树一致（2026-12-25 实报）。
                    cx.notify();
                });

                if main_alive {
                    // 关的是选项窗：句柄已在上面清掉了，主窗继续。
                    return;
                }

                // 主窗没了：配套窗口一起收，然后退出。
                // 选项窗是"主窗的设置界面"，主窗不在时它没有意义。
                if let Some(handle) = shell.read(cx).config.window {
                    let _ = handle.update(cx, |_view, window, _cx| window.remove_window());
                }

                let (state, events) = {
                    let s = shell.read(cx);
                    // 事件无论如何都要带回去（要写日志）；现场只在 GUI 模式下落盘。
                    (persist.then(|| s.build_state_doc()), s.events.clone())
                };
                *slot.borrow_mut() = Some(RunOutcome { state, events });
                cx.quit();
            })
            // ⚠ 必须 detach：Subscription 一被丢弃就自动注销，
            // 直接丢掉返回值等于"注册了一个立刻被取消的回调"，
            // 表现是关窗时什么都没存下（编译器用 must_use 提示了这一点）。
            .detach();
        }
    });

    outcome.borrow_mut().take().unwrap_or_default()
}
