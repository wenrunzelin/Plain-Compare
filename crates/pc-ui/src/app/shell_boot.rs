//! **Shell 启动与生命周期**（自 `lib.rs` 外移，E7）：`Shell::new` 初始化状态、主题/配置快照、
//! 窗口 bounds 捕获与挂窗（字体加载/焦点/根视图尺寸）、状态文档与日志发射。

use crate::*;

// ===== 分区索引（判断"某个方法该不该在这儿"用这张表）=====
//
// Shell 的身份是**三合一**，不是纯路由器。纯路由器只转发，
// 而它还要"开窗、记现场、管会话生死"——那是宿主才做的事。
//
// A. 宿主（必须做，谁也不能替）
//    new / attach_window / capture_bounds / build_state_doc / focus_handle
//    render（渲染**当前页的容器**，M2 之后页面自己渲染）
//
// B. 仲裁（决定"谁在前台""谁登记了什么"，但不替谁干活）
//    dispatch（把用户意图翻成命令）· 作用域判定走 ScopeRegistry
//    日志登记表在 LogPort 里，这里只转发
//
// C. 传令（转达，不筛选、不改写语义）
//    emit（日志事件）· on_files_dropped（拖放）· resolve_prompt（提示结果）
//
// D. 借住（M1 的空态验证页内容）
//    **已搬到 `empty_page.rs`**（2026-10-27）：任务演示、提示演示、图标条、
//    dump 素材、列宽，14 个方法整块移出。本 impl 块里不再有 D。
//    剩下的两处调用（dispatch → open_prompt_demo、render → column_width）
//    就是 M2 全部要改的地方。
//
// 判据：新东西属于 A/B/C 之外的，先问"它是不是某个页面的内容"——
// 是的话就别加在这里，加进去以后只能靠时候到才搬得动。
/// 记住窗口现场。**用 `window_bounds()`，不用 `bounds()`。**
///
/// 两者的区别正好是这里需要的那一点：
/// - `bounds()` 是**当前可绘制区**——最大化时它就是满屏尺寸，
///   拿它当"下次恢复的尺寸"，用户取消最大化后会得到一个和屏幕一样大的窗口。
/// - `window_bounds()` 是 gpui 明确为「关窗后按什么尺寸重开」提供的：
///   内部取 `GetWindowPlacement().rcNormalPosition`（最大化时给的是恢复尺寸），
///   且边框换算与开窗路径**互为逆运算**。
///
/// 实测后果：先前用 `bounds()` 存、开窗时当原点用，每次重启窗口往下飘 12 像素
/// （边框高度的一半，来自两条路径对 `border_offset` 的取值不一致）。
/// 一次看不出，重启十次就飘出屏幕了。
/// 当前生效值（只读快照）。渲染与判定都用它。
///
/// **写不许走这里**——`self.settings_mut` 故意不存在：
/// 一处直接改字段，就会出现"界面改了、配置模块不知道"的分叉。
/// 窗口现场的快照，供 `--dump-state` 断言。    /// 执行一条命令。**唯一的执行入口**——菜单、快捷键、将来的工具栏都走这里。
/// 处理一次文件拖放。
///
/// ⚠ gpui 0.2.2 的机制是**把系统拖放翻译成内部拖放**（`window.rs` 里
/// `PlatformInput::FileDrop` 的处理）：`Entered{paths}` 变成
/// `cx.active_drag = AnyDrag { value: Arc::new(paths) }`，`Submit` 变成一次合成的
/// `MouseUp`。而 `div().on_drop::<T>()` 是拿 `T` 的 `TypeId` 和 `active_drag` 的
/// 值类型比对——**`T` 必须是 `ExternalPaths`**，写 `FileDropEvent` 永远对不上，
/// 监听器一次都不会触发（实测：界面毫无反应，日志也没有）。
/// 拖进来**两个**路径 = 想比这两样。
///
/// 只处理"两个"这一种：一个 / 三个都不猜——猜错的代价是给用户开一条他没要的会话，
/// 还得自己去关。数量不对就只留日志那条记录。
///
/// 落点规则：
/// - 正看着比较页 → 填进当前会话的两侧（把路径换掉）；
/// - 在主页 → 按拖进来的类型开一条新会话（两个目录 = 文件夹比较，两个文件 = 文本比较）。
/// 记一条事件：**先外送（立刻落盘），再留一份**。
///
/// 顺序不能反：外送是为了用户当下就能在日志里看到；留一份是为了退出时的
/// `RunOutcome` 还能带上完整轨迹。
/// 送出一条事件。
///
/// **这里不做取舍**：只描述"哪来的、谁干的、多严重、什么事、附注什么"，
/// 记不记由出口按登记表决定（那才是日志模块该操心的事）。
/// 本函数只负责把出口的异常结果显示出来——写不进去时用户必须知道，
/// 否则他去主日志看不见新记录，只会得出"程序没记"。
/// 提示框关掉之后，把焦点还给刚才被驳回的那个输入框（没有就什么也不做）。
///
/// 与"驳回"那一对（`reject_refocus` 的注记）：那边记下句柄，这边把焦点放回去，
/// 用户看到的还是自己刚打的那串，接着改就行。
///
/// ⚠ 调用点必须**推到下一帧**（`cx.defer_in`）：点击那一串事件还没走完，
/// 根元素（`track_focus` 在根上）随后就把焦点拿走了，当场设的焦点等于没设（实测）。
/// 三个独立窗口的句柄，**给 dump 用**。
///
/// 为什么要有这个出口：`dump_state(&self)` 拿不到 `&mut App`，而窗口状态只能
/// 通过 `WindowHandle::update(cx, ..)` 读。先把句柄 clone 出来，调用方就没有
/// "同时借 view 和 cx" 的冲突了。
/// 弹一条提示（**独立模态窗口**，不再盖住主界面）。
///
/// 搭档 2026-11-08：这类整页铺满的提示"太强势"，改用模态对话框。
/// 形态与复制 / 粘贴窗口一致：owner + `EnableWindow(FALSE)`，主窗**不变暗**。
///
/// 只允许一个：新的进来先把旧的收掉（用户又说了一次话，旧问题已经过时）。
/// 关掉提示窗口（不产生结果）。`Esc` 由窗口自己处理，这里是兜底。
/// 这个窗口还开着吗——**按 `App` 的窗口表查，不碰窗口本身**。
///
/// 为什么不去 `handle.update(cx, ..)` 试一下：调用多半发生在 Shell 的更新里，
/// 而 `WindowHandle::update` 会走 `App::update_window`，中间任何订阅回调
/// 再碰 Shell 就是 `cannot update Shell while it is already being updated`
/// （2026-11-08 实测崩溃，栈在 `SubscriptionSet::retain` 里）。
/// 提示窗口那边点了按钮（或按了 Esc / 回车）：收尾并把结果记一笔。
///
/// **翻译只走 `PromptRequest::resolve` 一处**——三种提示的返回值语义在 core 定死，
/// 界面不各自判断（旧栈 `ShowMessage`/`Confirm`/`InputQuery` 三套返回值就是这么乱的）。
///
/// 结果目前没有业务消费者（重命名改成行内编辑了），所以这里只记账；
/// 将来谁要问一句再决定行为，接在这里，别各自去读 `req`。
/// 搭一棵无障碍树。
///
/// ⚠ gpui 0.2.2 **没有** accesskit 接口（全仓 grep 命中 0），所以这棵树现在
/// 只服务 dump 与单测，没有平台背板。真正接 UIA 要等框架支持或自己写 COM。
/// M1 只保证形状对、id 稳定、焦点顺序唯一。
/// 文本页那一段 dump：每侧文件元数据 + 脏标记。
///
/// 只报**已经记下来的**（打开那一刻的编码/行尾/字节数），不重新问磁盘：
/// dump 是快照，去读盘会让"没写盘"和"写了一遍"在快照里长得一样。
/// 图标表（含三个缩放档的资源 id）。
/// 执行一条命令。`cx` 是必需的：打开选项窗口要用它。
/// 手上带着 `window` 的那条入口：**先问"焦点在哪个元素"，再交给它**。
///
/// 菜单栏、工具栏、右键菜单都走这里；其余 9 个调用点手上没有 `window`
/// （有的是纯数据路径），为它们加一个参数只会把"缺 window"摊到更多地方。
///
/// 文本页的编辑命令因此**只有一处判定**：问焦点 → 找到那一栏编辑器 → 交给它。
/// 将来控制模块接管路由时，只换 `active_text_pane` 那一个函数体。
/// 关于：版本与阶段。
///
/// 只报**能验证的事实**（版本号来自 Cargo，阶段来自这一档做到哪），
/// 不写"功能强大"这类话——那种句子对用户没有任何用。
/// 回主界面。
///
/// **不清会话栈**：主页是基座，会话还在栈里（旧栈也是这样——主页与标签并存，
/// 点回主页不等于把手上的比较关掉）。要清就显式关会话。
/// 清栈的写法会让"回主页看一眼再回来"变成"会话全没了"。
/// 三条「选择本侧…」的共同实现：算并落选中 → 需要时重投影 → 记一行回执。
///
/// **只改内存**（选中集合与展开集），一个字节都不写盘——它是 P7 里唯一
/// 完全零风险的那一步，所以排在写盘之前先验。
/// 明暗互切。
///
/// **写配置，不只在内存里翻**。M1 是直接 `self.theme = self.theme.toggled()`，
/// 于是主窗（内存里的主题）与选项窗（按 `config.effective()` 重建）各说各话：
/// 菜单切成深色、选项窗还是浅色，重启又回到浅色。
///
/// 病根是"同一个事实两处存"。现在只有一处：配置。切主题 = 改配置 → `adopt_config`
/// 统一重建主题/度量/字体并写盘，与"在选项窗里改主题再应用"走**同一条路**。

impl Shell {
    pub(crate) fn new(
        sessions: SessionTable,
        mut state: StateDoc,
        sink: Option<Rc<dyn LogPort>>,
        save_config: Option<std::sync::Arc<dyn Fn(&Settings) -> Result<(), String> + Send + Sync>>,
        load_lang: Option<std::sync::Arc<dyn Fn(&str) -> LangPack + Send + Sync>>,
        focus_handle: FocusHandle,
        title: impl Into<SharedString>,
        theme: Theme,
        metrics: Metrics,
        config: ConfigService,
        lang: LangPack,
        commands: CommandTable,
        fs: Arc<dyn FileSystem>,
    ) -> Self {
        // 种一条默认列宽：让 `state.json` 从第一次运行就**自己说明自己**——
        // 用户打开文件能看到这个视图有哪几列可调，而不是要靠猜"能写什么"。
        // 也顺带保证 `--dump-state` 里恒有 `views.command_list.columns.name` 可断言。
        state
            .views
            .entry(VIEW_COMMAND_LIST.to_string())
            .or_default()
            .columns
            .entry(COL_NAME.to_string())
            .or_insert(f64::from(metrics.cmd_name_width.value()));

        let mut targets = DropTargets::new();
        // 只收路径：M1 还没有可以拖的行（列表要等 M2）。声明"收行"而收不到，
        // 等于给自己留一条永远不会成立的承诺。
        targets.register(DropTargetSpec {
            id: WINDOW_DROP_TARGET,
            accepts: &[PayloadKind::Paths],
            label_key: keys::DROP_HINT,
        });

        // 字体族与内容字号：一次算好，改配置时重算（见 `refresh_fonts`）。
        let fonts = Fonts::from_settings(config.effective());

        // 栈里有会话就直进比较页（S18 恢复出来的那批），别把它们藏在主页后面；
        // 栈空则停在主页。
        let viewing_home = sessions.at_home();
        // 会话历史从现场里来：两份列表各自还原，不在启动时重算（重算等于丢历史）。
        let mut catalog = crate::session::catalog::SessionCatalog::from_parts(
            state.history_saved.clone(),
            state.history_auto.clone(),
        );
        // **启动同步**：老记录的 `last_used_at` 是 0（那个字段是 2026-11-09 才有的），
        // 按创建时间补上，让"最近会话"一打开主页就是对的。
        // 不补也能跑（`last_used()` 会回退），但一半 0 一半有值的排序会跳；
        // 补过的值会在退出写盘时一起落下去，之后就一直是自洽的。
        catalog.fill_missing_last_used();
        // 树宽来自现场（`state.json`）。存的是 f64，渲染要 f32；夹一次范围，
        // 免得手改出来的 0 或 99999 把界面画歪。
        let (tree_lo, tree_hi) = pc_core::state::TREE_WIDTH_RANGE;
        let tree_width = (state.ui.tree_width.clamp(tree_lo, tree_hi)) as f32;
        // MRU 在 `state` 被 move 进结构体之前取出来：截断 + 规范化 + 去空
        // （手改过的 state 什么都可能有；`norm_path` 与历史记录用同一把尺子）。
        let path_mru: Vec<String> = state
            .ui
            .path_mru
            .iter()
            .map(|p| pc_core::session_store::norm_path(p))
            .filter(|p| !p.is_empty())
            .take(pc_core::state::MAX_PATH_MRU)
            .collect();
        // 软件级快捷键管理器启动时**只装一站应用级登记**；页级水槽由各页自己的代码
        // 在成为活动页时交上来（见 `common/shortcuts.rs::Shell::sync_shortcut_page`），
        // 启动时不预建、不预挂主页或文件夹页的页级管理器。
        let mut shortcuts = crate::commands::ShortcutManager::new();
        shortcuts.load_bindings(crate::commands::app_bindings(commands.rows()));
        let shell = Self {
            theme,
            metrics,
            title: title.into(),
            config: crate::app::config_host::ConfigHost::new(config, save_config, load_lang),
            i18n: I18n::new(lang),
            commands,
            shortcuts,
            session: crate::session::controller::SessionController::new(
                catalog,
                crate::session::host::SessionHost::new(sessions),
                crate::session::home::HomeView::new(viewing_home),
            ),
            fs,

            diag_text_side: None,
            session_chrome: crate::session::chrome::SessionChrome::new(tree_width),
            folder_diag: crate::folder::page::FolderDiag::default(),
            text_shell: crate::text::shell_state::TextShellState::default(),
            quit: crate::app::quit::ExitState::default(),
            auto_refresh_gen: 0,
            heartbeat: Default::default(),
            heartbeat_task: None,
            // dump 模式在 `run()` 里按 `dump_state_to` 置位。默认否：
            // 直连 `Shell::new` 的测试不该意外走同步路径。
            dump_mode: false,
            log_panel: crate::app::page_view::LogPanelState::new(),
            reject_refocus: None,
            menu_tab_bounds: Vec::new(),
            main_hwnd: 0,
            window_title: String::new(),
            edit_window: None,
            edit_kind: None,
            task: TaskStatus::Idle,
            task_token: None,
            state,
            prompt: None,
            prompt_action: None,
            diag_save_confirm: None,
            picker_busy: false,
            prompt_window: None,
            exact_first: None,
            clip: crate::folder::ops::FolderClipSlot::new(),
            folder_left: None,
            text_left: None,
            targets,
            last_drop: None,
            events: Vec::new(),
            sink,
            log_problem: None,
            access: None,
            focus_handle,
            menu_open: None,
            submenu: None,
            submenu_y: 0.0,
            path_mru,
            diag_rules: Vec::new(),
            ui_family: fonts.ui_family,
            content_family: fonts.content_family,
            content_size: fonts.content_size,
        };
        // 一站已装载；首个活动页的页级水槽在首帧 `render` 由该页自己登记。
        shell
    }

    pub(crate) fn settings(&self) -> &Settings {
        self.config.effective()
    }

    pub(crate) fn capture_bounds(&mut self, window: &mut Window) {
        let (bounds, maximized) = match window.window_bounds() {
            WindowBounds::Windowed(b) => (b, false),
            WindowBounds::Maximized(b) => (b, true),
            // 全屏也按最大化存：恢复尺寸仍是这个矩形。
            WindowBounds::Fullscreen(b) => (b, true),
        };

        let sc = ScaleFactor::new(pc_platform::dpi::system_scale()).value();
        let to_logical = |p: Pixels| -> f64 {
            let s = if sc > 0.0 && sc.is_finite() { sc } else { 1.0 };
            f64::from(f32::from(p)) / f64::from(s)
        };
        self.state.window = WindowState {
            x: to_logical(bounds.origin.x),
            y: to_logical(bounds.origin.y),
            width: to_logical(bounds.size.width),
            height: to_logical(bounds.size.height),
            maximized,
        };
    }

    /// 挂上尺寸观察。开窗时调一次。
    pub(crate) fn attach_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.main_hwnd = hwnd_of(window);
        // 退出闸（软件全局）：主窗关闭前问一句「还有没有未销号的阻塞项（写盘等）」——有就挡下
        // 这次关闭并记下退出意图（窗口留着），等写盘收尾后由 `try_finish_quit` 真正关窗。
        // 子窗不挂这道闸。
        let shell = cx.entity();
        window.on_window_should_close(cx, move |_window, cx| {
            let mut allow = true;
            let _ = shell.update(cx, |shell, cx| {
                allow = shell.allow_quit_now(crate::app::quit::QuitFlavor::CloseWindow, cx);
            });
            allow
        });
        self.capture_bounds(window);
        cx.observe_window_bounds(window, |this, window, _cx| {
            this.capture_bounds(window);
        })
        .detach();
        // 窗口失去激活就收起菜单（含二级浮层）。
        //
        // 主菜单是自绘的，没有系统菜单那套"点别处自动关"的行为——不主动收，它就一直
        // 挂在那儿盖着页面，用户切回来还以为"菜单本来就该是开着的"。
        cx.observe_window_activation(window, |this, window, cx| {
            // 激活回来时顺手问一次文本页文件有没有被外部改过（与定时心跳同一条路）。
            if window.is_window_active() {
                this.text_heartbeat_tick(cx);
                cx.notify();
                return;
            }
            // 失活之后 gpui 不会再给任何鼠标事件（指针在别的窗口上），
            // 浮层只能靠这一下收——漏一个就永远挂着（搭档实报过「失去焦点后不消失」）。
            if this.dismiss_overlays(DismissLayer::Deactivate, window, cx) {
                cx.notify();
                // 再让系统立刻重画客户区：浮层画在客户区里，**少画一帧就等于没关**
                // （失活窗口可能推迟出帧，用户看到的就是"菜单还挂着"）。
                pc_platform::repaint::invalidate(this.main_hwnd);
            }
        })
        .detach();
    }

    /// 退出时整份重算现场。
    ///
    /// 会话栈每次现算而不是增量维护：栈是此刻的真相，增量维护迟早和它对不上。
    pub(crate) fn build_state_doc(&self) -> StateDoc {
        let mut doc = self.state.clone();
        doc.format = pc_core::state::SUPPORTED_FORMAT;
        // 树宽是这一帧的真相，不是启动时那份。
        doc.ui.tree_width = self.session_chrome.tree_width() as f64;
        doc.ui.path_mru = self.path_mru.clone();
        doc.sessions = self
            .session.stack()
            .iter()
            .map(|e| {
                // 页面数据按会话号找；找回会话必须连两条路径一起写，
                // 否则下次启动只能恢复出"知道有这么个会话、但打不开"的空壳。
                let doc = self
                    .session.docs()
                    .iter()
                    .find(|(id, _)| *id == e.id)
                    .map(|(_, d)| d);
                SavedSession {
                    module: e.module.key().to_string(),
                    kind: doc.map(|d| d.kind().key().to_string()).unwrap_or_default(),
                    left: doc.map(|d| d.path0().clone()).unwrap_or_default(),
                    right: doc.map(|d| d.path1().clone()).unwrap_or_default(),
                    name: doc
                        .map(|d| compare::auto_name(&d.path0(), &d.path1()))
                        .unwrap_or_default(),
                }
            })
            .collect();

        // 会话历史：两份列表各自落盘。**每次写现场都整份覆盖**——
        // 增量合并会让"删了一条会话，下次启动它又回来了"。
        let snap = self.session.catalog().snapshot();
        doc.history_saved = snap.saved;
        doc.history_auto = snap.auto;
        doc
    }

    pub(crate) fn emit(&mut self, ev: LogEvent) {
        // 先克隆 Rc：下面要改 self 的其它字段，不能同时持着 self.sink 的借用。
        let sink = self.sink.clone();
        if let Some(sink) = sink {
            match sink.emit(&ev) {
                // 筛掉与写成功都不是异常。筛掉时把上一次的提示清掉：
                // 用户可能刚关掉了占用日志的那个编辑器。
                EmitOutcome::Filtered | EmitOutcome::Recorded => self.log_problem = None,
                EmitOutcome::Degraded(path) => {
                    self.log_problem = Some(LogProblem::AltPath(path))
                }
                EmitOutcome::Failed(detail) => self.log_problem = Some(LogProblem::Failed(detail)),
            }
        }
        self.events.push(ev.to_line());
        // 轨迹只留最近一段：长时间运行（或被灌噪音）时它会无限增长，
        // 而它只服务 dump 里的"最近发生了什么"。撑爆 dump 比丢失陈年轨迹更糟。
        const MAX_EVENTS: usize = 64;
        if self.events.len() > MAX_EVENTS {
            let drop = self.events.len() - MAX_EVENTS;
            self.events.drain(0..drop);
        }
    }
}
