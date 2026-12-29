//! **命令分派与页面壳动作**（自 `lib.rs` 外移，E7）：`dispatch_in/dispatch_for/dispatch`、
//! 计划内提示、自检/选择/主页/主题/语言/选项窗/配置采纳等壳层命令。

use crate::*;

impl Shell {
    pub(crate) fn dispatch_in(
        &mut self,
        id: CommandId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // **路 A 的接缝**（2026-11-17 定）：在这一刻把"给谁"定下来，再往下传。
        //
        // 现在 `target` 只来自 `sessions.active()`，与"handler 里现问"结果相同，
        // 所以行为不变；差别在**结构**：以后要按会话隔离，只需让 `dispatch_for`
        // 按 `target` 取对应的会话页/文档，而不必逐个改 handler 里的 `active_doc()`。
        //
        // 为什么需要它：gpui 的作用域只到"页面类型"，两个同类会话共用一套键位；
        // "按下去动的是哪一个"全靠 handler 自觉取活动会话——那是约定，不是保证。
        let target = self.session.active();
        self.dispatch_for(id, target, window, cx);
    }

    /// 按**指定的会话**分发一条命令。
    ///
    /// `target` 是 core 的 `SessionId`（主页是 `HOME`，恒有效）。
    pub(crate) fn dispatch_for(
        &mut self,
        id: CommandId,
        target: pc_core::command::SessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = target; // 见上：暂时与"现问"等价，等隔离需求落地时在这里分流。
        let _ = window;
        self.dispatch(id, cx);
    }

    pub(crate) fn dispatch(&mut self, id: CommandId, cx: &mut Context<Self>) {
        // 退出暂缓的全窗口保存进度页：没有任何按钮/快捷键——一切命令一律不执行（等写盘收尾续退）。
        if self.quit.guard.pending().is_some() {
            return;
        }
        // **兜底**：模态没建立时，主窗的命令一律不执行。
        //
        // 正常情况下模态由系统做（`pc_platform::modal`：主窗被 `EnableWindow(FALSE)`），
        // 输入根本到不了这里。但拿不到 HWND 时（`main_hwnd == 0`，
        // 比如窗口还没 attach、或平台不支持）模态就没建立——那时如果不管，
        // 用户又能一边开着选项一边在主窗切语言，两边立刻不一致（实报过）。
        //
        // 所以这条不是"重复拦一遍"，是**只在那条路走不通时才拦**。
        // 放行两条：再次打开选项（等于"把它提到前面"）、退出（用户想走）。
        if self.config.window.is_some()
            && self.main_hwnd == 0
            && !matches!(id, CommandId::OpenOptions | CommandId::QuitApp)
        {
            if let Some(handle) = self.config.window {
                let _ = handle.update(cx, |_view, window, _cx| window.activate_window());
            }
            return;
        }

        // 还没接实现的命令：**统一在这里拦一次**，不散到每个分支里。
        //
        // 为什么要给菜单留这些项：规划里的菜单是成品形态，功能要一档一档接。
        // 不列出来用户不知道软件将来有什么；置灰禁用又会被当成"坏了"。
        // 所以列出来、点一下说清楚——这句话必须每条命令都一致，
        // 写在 dispatch 入口就是"只有一处"。
        if id.state() == CommandState::Planned {
            self.show_planned(id, cx);
            return;
        }
        // 11 条「换视图过滤器」共用一条路：映射在 `as_filter` 一处，
        // 这里不再列 11 个分支（列了就会漏一档，漏了就是"点了没反应"）。
        if let Some(vf) = id.as_filter() {
            self.set_filter(vf, cx);
            return;
        }
        match id {
            CommandId::ToggleTheme => self.toggle_theme(cx),
            CommandId::ToggleLanguage => self.toggle_language(),
            CommandId::ShowPrompt => self.open_prompt_demo(cx),
            CommandId::OpenOptions => self.open_options_window(cx),
            CommandId::BackHome => self.back_home(),
            // 退出闸（软件全局）：还有异步写盘/待保存事务 → 暂缓退出（进度页/确认框），收尾后再退出。
            CommandId::QuitApp => {
                if self.allow_quit_now(crate::app::quit::QuitFlavor::QuitApp, cx) {
                    cx.quit();
                }
            }
            // 「关于」直接落到选项窗的「关于」页（搭档 2026-11-05 定）。
            // 原来弹一个只有两行字的框：版本号在这儿、许可与致谢在那儿，
            // 用户看完还得自己再找一次。选项窗本来就是"关于程序本身"的地方。
            CommandId::About => {
                self.open_options_window_at(Some(crate::option_view::PAGE_ABOUT), cx)
            }
            // 「帮助 → 帮助手册」直接打开随包 PDF；与关于页同名文件同一入口，
            // 缺失或系统打不开时用提示说明，不静默失败。
            CommandId::HelpDocs => self.open_help_docs(cx),
            CommandId::ToggleSessionTree => self.toggle_session_tree(cx),
            CommandId::ExpandAll => self.expand_all(cx),
            CommandId::CollapseAll => self.collapse_all(cx),
            CommandId::ExpandThis => self.expand_this(cx),
            CommandId::CollapseThis => self.collapse_this(cx),
            // 导航与查找（P3）。F7 走"特别差异全集"，见 `navigate_difference` 的说明。
            CommandId::NextDifference => self.navigate_difference(false, cx),
            CommandId::PrevDifference => self.navigate_difference(true, cx),
            // `Ctrl+F` 是开/关：开着再按一次就收（搭档 2026-11-05 定，
            // 免得要去点右上角那颗叉）。
            CommandId::FindFile => self.toggle_find(cx),
            CommandId::FindNext => self.find_step(false, cx),
            CommandId::FindPrev => self.find_step(true, cx),
            // 刷新（P4）：F5 与工具栏「刷新」同一动作；扫完把现场贴回去。
            CommandId::RefreshTree => self.refresh_now(cx),
            CommandId::ToggleLogPanel => {
                self.log_panel.open = !self.log_panel.open;
                cx.notify();
            }
            // 「视图 → 工具栏」：按会话记住（P6）。
            CommandId::ToggleToolbar => self.toggle_toolbar(cx),
            // 「打开会话」仍是 Planned，上面入口已经拦掉，走不到这里。
            // 新建比较 = **先弹会话编辑窗**，确定后才开会话页。
            // 直接在主页开会话页等于"新建 = 立刻得到一张打不开的页面"（旧栈是编辑窗在前）。
            CommandId::NewFolderCompare => self.open_session_editor(ModuleKind::Folder, cx),
            CommandId::NewTextCompare => self.open_session_editor(ModuleKind::Text, cx),
            CommandId::CloseSession => self.close_active_session(cx),
            CommandId::CloseAllSessions => self.close_all_sessions(cx),
            CommandId::SaveSession => self.save_active_session(false, cx),
            // 另存为 = 开编辑窗改名/改路径，确认后新增一条副本（文档 §5.1）。
            CommandId::SaveAsSession => self.save_as_target_session(cx),
            CommandId::EditSession => self.edit_target_session(cx),
            // 「忽略空白」已接：它改的是会话规则（判定，不是显示），
            // 工具栏那颗、视图菜单、会话编辑窗那一格共用这一个字段。
            CommandId::ToggleWsDiff => self.toggle_ignore_whitespace(cx),
            // 文本页那十条还挂在 `Planned` 上（空壳阶段），上面那道闸会先拦住；
            // 这里列出来只为让 `match` 穷尽——别在这组里补实现，
            // 补了就是"菜单能点、页面没数据"。
            // 这四条正常情况下由 `dispatch_in` 接走（它手上有 window，
            // 能问出"焦点在哪一栏"）；走到这里说明没有 window，
            // 也就没有可作用的编辑器——按"还没接"说明，不静默。
            // 「查找」已经接了：查找条挂在菜单栏右边，开/关都是 `toggle_find`。
            // 原来它和下面这几条一起落到 `show_planned`——工具栏那颗按钮点了只弹一句
            // "还没接"，而菜单项走的是另一条路（所以"菜单能开、按钮不能"）。
            CommandId::FindText => self.toggle_find(cx),
            // 文本页剪辑四件（主菜单编辑项 / 二站快捷键）：转交视图的同一套编辑动作。
            CommandId::TextCut
            | CommandId::TextCopy
            | CommandId::TextPaste
            | CommandId::TextDelete => self.dispatch_text_edit(id, cx),
            // 「上下文」是过滤器（工具栏四颗之一），菜单下线、入口在工具栏。
            CommandId::FilterContext => self.set_text_filter(crate::view::TextFilter::Context, cx),
            // 「跳转」不再有按钮与菜单项（行号地址框就是入口），但 `Ctrl+G` 仍有效：
            // 它只做一件事——把焦点送进那颗地址框。
            CommandId::TextGoto => self.focus_addr(cx),
            // 重新载入：两侧都从磁盘重读，重建对齐与两栏。验证"存盘到底对不对"
            // 只能靠它——拿内存里的字重排，存错了也看不出来。
            CommandId::TextReload => self.text_reload(cx),
            // 跨侧复制：把光标那一行搬到对侧同一行（行号对齐着放）。
            CommandId::TextCopyToRight => {
                self.copy_line_to(true, cx);
            }
            CommandId::TextCopyToLeft => {
                self.copy_line_to(false, cx);
            }
            // 右键菜单只在安装时由安装器注册，便携版不提供界面入口；
            // 这条命令已不进菜单（保留枚举只为编号稳定）。
            CommandId::RegisterShellMenu => {}
            // 保存分两个入口、语义各不混淆：
            // - `Ctrl+S`（`TextSave`）：保存鼠标落点所在那一栏（无落点退到焦点侧）；
            // - 文件菜单「保存编辑过的文件」（`TextSaveEdited`）：两栏哪栏脏存哪栏；
            // - 地址栏每侧按钮：只存那一侧，见 `save_text_side`。
            // 撤销：**会话级**（一步换两栏行表 + 对齐表），由页面做。
            CommandId::TextUndo => self.text_history(true, cx),
            // 重做走同一条路（`back = false`）：栈在会话，栏内没有第二套。
            CommandId::TextRedo => self.text_history(false, cx),
            CommandId::TextSave => {
                self.text_save_command(cx);
            }
            CommandId::TextSaveEdited => {
                let _ = self.save_dirty_text_sides(cx);
            }
            CommandId::SwapSides => self.swap_sides(cx),
            // 同步类四条（P7a-2）。前两条的方向写在命令上（用户按的是方向），
            // 后两条的源是**选中行所在侧**（「本侧」），所以先跑一遍算法选择
            // ——它会把选中集换成"本侧较新 / 独有"那一批，用户因此看得见要复制什么
            // （旧栈 `CopyAlgoToSide` 也是这个次序）。
            CommandId::CopyToRight => {
                self.copy_to_other(0, pc_core::ConflictMode::NewerWins, cx)
            }
            CommandId::CopyToLeft => {
                self.copy_to_other(1, pc_core::ConflictMode::NewerWins, cx)
            }
            CommandId::CopyUniqueToOther => {
                self.run_select(pc_core::SelectMode::Unique, cx);
                self.copy_from_action_side(pc_core::ConflictMode::FillMissing, cx);
            }
            CommandId::CopyNewerToOther => {
                self.run_select(pc_core::SelectMode::Newer, cx);
                self.copy_from_action_side(pc_core::ConflictMode::NewerWins, cx);
            }
            // 强制覆盖两条（P7a-3）：同一批选中、同一条闸门与确认框，
            // 只是覆盖方式换成「无论新旧」。方向写在命令上（菜单项写的就是
            // 「左侧→右侧」），不读「本侧」——用户点的是有方向的那一项，
            // 动作就该是他点的那个方向；可用性那层已经保证只开到对的那侧。
            CommandId::OverwriteToRight => {
                self.copy_to_other(0, pc_core::ConflictMode::ForceOverwrite, cx)
            }
            CommandId::OverwriteToLeft => {
                self.copy_to_other(1, pc_core::ConflictMode::ForceOverwrite, cx)
            }
            // 对齐类五条（P7b）。与同步类**零引用**：判据在 `pc_core::align_ops`，
            // 界面这边只负责"收集意图 → 开窗 → 收结果"。
            // **闸门：条目级命令只在文件夹会话里执行。**
            //
            // 这两组命令（CutItems / CopyItems / PasteItems / DeleteItems / RenameItem）
            // 与文件夹的"条目"绑在一起，但键位是全局的（Ctrl+X/C/V/D）。
            // 文本会话里按下去会走同一条路，而 `clip_selected` / `delete_selected`
            // 都作用在 `active_doc()` 上——也就是**正在比较的那两个文件**。
            // `delete_selected` 会写盘：看着文本页、按一下 Ctrl+D 就把文件删了，
            // 这种错必须在这里拦死（2026-11-16 搭档点破）。
            //
            // "哪几条算条目级"这个知识放在**命令表**上（`needs_folder_session`），
            // 分派处只读它——将来加条目级命令改命令表就够，不会漏在 UI 里。
            id if id.needs_folder_session()
                && !self.active_doc().is_some_and(|d| d.kind() == ModuleKind::Folder) =>
            {
                // 静默返回：这不是"功能没接"，而是"当前这一页没有条目"。
                // 给提示反而像出错——用户只是按了个不属于这一页的键。
            }
            // 剪切 / 复制只装内部剪贴板，一个字节都不写盘（所以不需要确认框）。
            CommandId::CutItems => self.clip_selected(true, cx),
            CommandId::CopyItems => self.clip_selected(false, cx),
            CommandId::PasteItems => self.paste_clip(cx),
            CommandId::DeleteItems => self.delete_selected(cx),
            CommandId::RenameItem => self.rename_selected(cx),
            // 撤销上一步文件操作（只能撤一步；记录在会话控制器里）。
            CommandId::UndoFileOp => self.undo_last_file_op(cx),
            // 三条「选择本侧…」共用一条路（04-§5.2.1 右键头三项）。
            CommandId::SelectNewer => self.run_select(pc_core::SelectMode::Newer, cx),
            CommandId::SelectUnique => self.run_select(pc_core::SelectMode::Unique, cx),
            CommandId::SelectAll => self.run_select(pc_core::SelectMode::All, cx),
            // 上面开头已经拦过 Planned 并 return 了，这几条走不到。
            // 列出来只为让 match 穷尽——**加命令时不用回来改这里**。
            CommandId::OpenSession
            | CommandId::UnregisterShellMenu
            | CommandId::OpenFolderDefaults
            | CommandId::OpenTextDefaults
            | CommandId::CheckUpdate
            // 过滤器在上面统一拦截了，这里只为让 match 穷尽。
            | CommandId::FilterAll
            | CommandId::FilterDifferences
            | CommandId::FilterSame
            | CommandId::FilterUnique
            | CommandId::FilterLeftOnly
            | CommandId::FilterRightOnly
            | CommandId::FilterDiffNonUnique
            | CommandId::FilterLeftNewer
            | CommandId::FilterRightNewer
            | CommandId::FilterLeftNewerOrOnly
            | CommandId::FilterRightNewerOrOnly => {}
        }
    }

    /// 主菜单「帮助 → 帮助手册」：打开 `resources/about/` 下的帮助 PDF。
    ///
    /// 与选项窗「关于」页的帮助手册按钮共用同一文件名；缺失或系统打不开时不静默，
    /// 用提示说明原因，并把文件路径放进附注。
    fn open_help_docs(&mut self, cx: &mut Context<Self>) {
        let path = pc_platform::paths::about_dir().join(crate::app::options_window::HELP_PDF);
        if let Err(err) = pc_platform::open::open_path(&path) {
            let note = if path.is_file() {
                format!("{}\n{err}", path.display())
            } else {
                path.display().to_string()
            };
            self.show_prompt(
                PromptRequest::message(
                    keys::PROMPT_HELP_DOCS_FAILED_TITLE,
                    keys::PROMPT_HELP_DOCS_FAILED_BODY,
                )
                .with_note(note),
                cx,
            );
        }
    }

    /// 点了一条还没实现的**菜单项**（右键菜单里那些占位项，它们不在命令表里）。
    ///
    /// 附注写该项的键名：与 `show_planned` 同一个理由——用户报"点了没反应"时
    /// 要能指出点的是哪一项，而界面上的文字会随语言变，键名不变。
    pub(crate) fn show_planned_note(&mut self, note: &str, cx: &mut Context<Self>) {
        self.show_prompt(
            PromptRequest::message(keys::PROMPT_PLANNED_TITLE, keys::PROMPT_PLANNED_BODY)
                .with_note(note),
            cx,
        );
    }

    /// 点了一条还没实现的命令。
    ///
    /// 附注写命令键名：它不是给用户看的句子（`docs/CONVENTIONS.md` · 文案：句子里不放变量），
    /// 但"刚才点的是哪条"必须留得下证据——不然用户报"点了没反应"时无从查起。
    pub(crate) fn show_planned(&mut self, id: CommandId, cx: &mut Context<Self>) {
        self.show_prompt(
            PromptRequest::message(keys::PROMPT_PLANNED_TITLE, keys::PROMPT_PLANNED_BODY)
                .with_note(id.key()),
            cx,
        );
    }

    pub(crate) fn run_select(&mut self, mode: pc_core::SelectMode, cx: &mut Context<Self>) {
        let (n, _added, left) = {
            let Some(doc) = self.active_doc_mut() else {
                return;
            };
            // 日志里的侧别必须与「算出来的那侧」一致：读 `action_side`（选中侧优先），
            // 不是 `target_side`（光标侧）——否则会出现"日志说右侧、结果在左侧"。
            let left = doc.sel().action_side().is_left();
            let (n, added) = doc.select_algorithmic(mode);
            // 命中项藏在折叠目录里 → 展开集变了，行集必须跟着重算。
            //
            // 这里用**同步**的 `refresh_rows`，不用展开/折叠那条异步 `start_projection`：
            // ① 异步那条会先 `sel.clear()`，选中要等下一帧从快照恢复——用户会看见
            //    "蓝色的行闪一下就没了"；② 它跑在后台，判据在同一帧 dump 只能读到空集合。
            // 代价是主线程展平一遍（十万行约 0.05 s），对一次用户动作可接受。
            if added > 0 {
                doc.refresh_rows();
            }
            (n, added, left)
        };
        let key = match (left, mode) {
            (true, pc_core::SelectMode::Newer) => keys::LOG_SEL_LEFT_NEWER,
            (true, pc_core::SelectMode::Unique) => keys::LOG_SEL_LEFT_UNIQUE,
            (true, pc_core::SelectMode::All) => keys::LOG_SEL_LEFT_ALL,
            (false, pc_core::SelectMode::Newer) => keys::LOG_SEL_RIGHT_NEWER,
            (false, pc_core::SelectMode::Unique) => keys::LOG_SEL_RIGHT_UNIQUE,
            (false, pc_core::SelectMode::All) => keys::LOG_SEL_RIGHT_ALL,
        };
        // 整句带参数：中文「已选择左侧较新项 3 项」、英文「Selected 3 newer file(s)
        // on the left」——数量放在哪、量词怎么写，都是语言的事。
        let action = crate::i18n::tf!(self.i18n, key, n);
        // 文件夹页：对象列 = 作用那一侧的根路径；文本页仍走三列格式。
        let folder_obj = self.active_doc().and_then(|d| {
            (d.kind() == pc_core::command::ModuleKind::Folder).then(|| {
                if left { d.path0().clone() } else { d.path1().clone() }
            })
        });
        let line = match folder_obj {
            Some(obj) => self.log_folder_entry(&obj, &action),
            None => self.log_entry_text("", "", &action),
        };
        self.log_op(line);
        cx.notify();
    }

    pub(crate) fn back_home(&mut self) {
        self.session.set_viewing_home(true);
    }

    pub(crate) fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        // 在浅/深两套基线之间切（内置索引 0 ↔ 1）；配置里写的是当前语言的显示名。
        let next_idx = if self.theme.builtin_index() == Some(1) { 0 } else { 1 };
        let language = self.settings().ui.language.clone();
        let next = pc_core::option_spec::builtin_theme_name(next_idx, &language);
        let mut cfg = self.config.service.clone();
        if let Err(e) = cfg.set("ui.theme", &next) {
            // 不静默：写不进去要让用户知道，否则他按了快捷键以为生效了。
            self.show_prompt(
                PromptRequest::message(keys::PROMPT_CONFIG_FAILED_TITLE, keys::PROMPT_CONFIG_FAILED_BODY)
                    .with_note(e), cx);
            return;
        }
        self.adopt_config(cfg, cx);
    }

    /// 只用内置包互切：外部 `.lang` 在启动时加载，运行中不重读文件
    /// （界面层不做文件 IO）。重载外部包要等命令系统接上平台层。
    pub(crate) fn toggle_language(&mut self) {
        let next = if self.i18n.tag() == "zh-CN" {
            "en-US"
        } else {
            "zh-CN"
        };
        self.set_language(next);
    }

    /// 切到指定语言。菜单二级项与快捷键都走这里——**只留一条改语言的路**。
    pub(crate) fn set_language(&mut self, tag: &str) {
        // 走平台层同一条加载路径：外部语言包与内置覆盖也生效（与启动/选项窗一致）。
        self.i18n = I18n::new(pc_platform::lang_files::load_pack(tag));
    }

    /// 打开选项窗口。
    ///
    /// **独立窗口**，不是盖在主界面上的遮罩：选项是"一次配置、长时间停留"的场景，
    /// 遮罩版只能挤在主窗口里（实测 620 宽），页多字小。独立窗口可以拉大、能挪到副屏。
    pub(crate) fn open_options_window(&mut self, cx: &mut Context<Self>) {
        self.open_options_window_at(None, cx);
    }

    /// 打开选项窗，并**停在指定那一页**（`None` = 上次/默认页）。
    ///
    /// 分出一个带页参数的原因：菜单里「注册右键菜单」是一条导航，
    /// 它得把用户直接送到「右键菜单」页；停在「常用」页等于让人自己找。
    pub(crate) fn open_options_window_at(
        &mut self,
        page: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        // 已经开着就把它提到前面，不再开第二个。
        //
        // `update` 成功 = 窗口还活着（顺手激活它）；失败 = 已经关了，句柄作废。
        // 用句柄而不是一个 `bool` 标记：bool 在"用户直接关窗"时不会复位，
        // 于是第二次点选项就再也开不出来——那比开两个更难查。
        if let Some(handle) = self.config.window {
            // 已经开着：提到前面，并且**如果要求了页就跳过去**——
            // 用户从菜单点「注册右键菜单」，窗口却停在「常用」页，等于没导航。
            let jumped = handle.update(cx, |view, window, cx| {
                window.activate_window();
                if let Some(key) = page {
                    view.jump_to(key);
                    cx.notify();
                }
            });
            if jumped.is_ok() {
                return;
            }
            self.config.window = None;
        }

        let shell = cx.entity().downgrade();
        let owner_hwnd = self.main_hwnd;
        let cfg = self.config.service.clone();
        let live = self.config.live.clone();
        let tag = self.i18n.tag().to_string();
        let title = self.i18n.t(keys::OPT_TITLE).to_string();
        let focus = cx.focus_handle();

        let bounds = WindowBounds::Windowed(Bounds::new(
            point(px(180.0), px(140.0)),
            // 680 而不是 620：定时间隔的下拉展开有五项（关闭 / 10 / 5 / 2 / 1 分钟），
            // 就地展开会把"排除系统文件夹"那一行挤出窗口（实测）。
            size(px(780.0), px(740.0)),
        ));

        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(bounds),
                titlebar: Some(TitlebarOptions {
                    title: Some(title.into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                // 焦点必须显式给：窗口拿不到焦点时 Esc/Enter 都不响应。
                window.focus(&focus);
                // **系统级模态**：子窗归主窗所有，主窗被禁用。
                // 这一步之后，主窗收不到鼠标/键盘/焦点——应用层不用再自己盖遮罩、
                // 也不用拦快捷键（拦的那道只剩兜底，见 `dispatch`）。
                pc_platform::modal::attach(owner_hwnd, hwnd_of(window));
                // 语言包用内置的当前语言；外部 `lang/<tag>.lang` 的覆盖在 M1 不重读，
                // 因为窗口不碰文件（见 `docs/CONVENTIONS.md` · 谁碰磁盘）。M6 接配置加载器后统一。
                let (pack, _) = pc_core::lang::load(&tag, None);
                cx.new(|cx| options_window::OptionsWindow::new(cfg, shell, live, pack, focus, cx))
            },
        );
        if let Ok(handle) = &opened {
            self.config.window = Some(handle.clone());
            if let Some(key) = page {
                // 刚开出来的窗口，跳到指定页。失败（窗口秒关）不影响主流程。
                handle
                    .update(cx, |view, _window, cx| {
                        view.jump_to(key);
                        cx.notify();
                    })
                    .ok();
            }
        }
        if opened.is_err() {
            self.emit(
                LogEvent::new(SRC_OPTIONS, Actor::Program, Level::Warn, "options-window-failed")
                    .with_detail("open_window returned err"),
            );
        }
    }

    /// 改一个布尔设置并**立刻落盘**（结果窗里那个「不再提示」用）。
    ///
    /// 走的是 `ConfigService::set` + `save_config`，与选项窗同一条路：
    /// 两条路各写一份，就会出现"选项窗改了生效、对话框改了下次启动又变回去"。
    pub(crate) fn set_ui_flag(&mut self, key: &str, on: bool, cx: &mut Context<Self>) {
        let v = if on { "true" } else { "false" };
        if self.config.set(key, v).is_ok() {
            if self.dump_mode {
                let _ = self.config.save_now();
            } else {
                // 写盘交后台（配置落盘不占 UI 线程）。
                self.save_config_async(cx, |_shell, _res, _cx| {});
            }
            self.config.sync_live();
        }
    }

    /// 接管选项窗口交回来的新配置：**先写盘，再让改动生效**。
    ///
    /// 顺序是刻意的：写盘失败时界面保持能看到的状态，用户不会以为"改了但下次启动又变回去"
    /// 却不知道原因——失败会记一条日志，改动仍然生效（他刚点的）。
    pub(crate) fn adopt_config(&mut self, cfg: ConfigService, cx: &mut Context<Self>) {
        let before = self.settings().clone();
        let changed = pc_core::option_spec::diff(&before, cfg.effective());
        let lang_changed = cfg.effective().ui.language != before.ui.language;

        self.config.service = cfg;

        // 键位可能刚改过（选项窗的快捷键页）：重建命令表并**重装绑定**。
        //
        // 必须先 `clear_key_bindings`：gpui 的 `bind_keys` 是**追加**，不清的话
        // 旧键位还留着——改走的那个键照样生效，新键位再叠一条，
        // 同一组键会触发两个动作（这类 bug 从界面上完全看不出来）。
        // 本项目没有别的键位来源（全在命令表里），清空是安全的。
        self.commands = CommandTable::build(&self.settings().keymap);
        // 快捷键走软件级管理器（capture 阶段），不再注册 gpui KeyBinding；
        // 改键后重建一站 + 当前活动页的登记表。
        cx.clear_key_bindings();
        self.reload_shortcuts();

        // 写盘：dump 模式同步；UI 模式后台写，失败回来补一条日志（不拦生效）。
        if self.dump_mode {
            if let Err(e) = self.config.save_now() {
                self.emit_config_write_failed(e);
            }
        } else {
            self.save_config_async(cx, |shell, res, _cx| {
                if let Err(e) = res {
                    shell.emit_config_write_failed(e);
                }
            });
        }

        // 语言整包换：只改 tag 不改包，界面会留着一半旧文案。
        // UI 模式语言包加载（可能读外部 lang 文件）也放后台；回来时语言没再变才套用。
        if lang_changed {
            let tag = self.settings().ui.language.clone();
            if self.dump_mode {
                if let Some(pack) = self.config.load_lang_pack(&tag) {
                    self.i18n = I18n::new(pack);
                }
            } else if let Some(load) = self.config.load_lang.clone() {
                let tag_bg = tag.clone();
                self.pending_async_enter();
                let task = cx.background_executor().spawn(async move { load(&tag_bg) });
                cx.spawn(async move |this, cx| {
                    let pack = task.await;
                    let _ = this.update(cx, |shell, cx| {
                        shell.pending_async_leave();
                        if shell.settings().ui.language == tag {
                            shell.i18n = I18n::new(pack);
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }

        // 字体族要先重算：它不在 `Theme` 里，换主题不会带上它。
        let fonts = Fonts::from_settings(self.settings());
        self.ui_family = fonts.ui_family;
        self.content_family = fonts.content_family;
        self.content_size = fonts.content_size;

        // 主题与度量按新设置重建：与启动路径同一个入口，免得"启动一套、改完另一套"。
        self.theme = Theme::from_settings(self.settings());
        self.metrics = Metrics::new(
            &self.theme,
            Density::from_name(&self.settings().ui.density),
        );
        // 样式分发：app 只造一份 `ViewStyle` 快照，按视图归属交给各域控制器/门面；
        // 不再由 Shell 遍历会话文档、逐个实体推样式（门面规矩：控制器协调自己名下的视图）。
        let style = crate::ViewStyle {
            theme: self.theme,
            metrics: self.metrics,
            ui_family: self.ui_family.clone(),
            content_family: self.content_family.clone(),
            content_size: self.content_size,
        };
        self.session.apply_style(&style, cx);
        self.restyle_folder_shell(&style, cx);
        self.restyle_session_editor(&style, cx);
        self.restyle_prompt_window(&style, cx);

        // 先把"已生效值"写进共享单元：选项窗每帧拿它比对，用来保持一致。
        self.config.sync_live();

        // 定时重新比较：只有"间隔这一项变了"才重装。
        // 每改任何设置都重装等于把倒计时清零——用户会觉得"我一进选项它就不刷了"。
        if before.diff.auto_refresh_sec != self.settings().diff.auto_refresh_sec {
            self.arm_auto_refresh(cx);
        }

        // 选项窗：**推一次 + 让它自己拉**，两条各管一半。
        //
        // · 推：这里改完立刻同步过去，用户看不到中间那一帧的旧样子。
        //   此刻调用栈在 Shell 里，`handle.update` 到选项窗不会重入自己
        //   （从选项窗 apply 进来那条已经 `cx.defer` 到下一帧了）。
        // · 拉：选项窗每帧自己也比一次已生效值（`options_window::render` 开头）。
        //   推失败（窗口刚关、句柄失效）也不影响最终一致——下一帧它会自己发现。
        if let Some(handle) = self.config.window {
            let live = self.settings().clone();
            let svc = self.config.service.clone();
            if handle
                .update(cx, |view, _window, cx| {
                    view.adopt_effective(live, svc, cx);
                    cx.notify();
                })
                .is_err()
            {
                // 窗口已经关了：句柄作废，别再拿它当"还开着"。
                self.config.window = None;
            }
        }
        // 顺带让其它窗口重画一帧（拉取兜底靠它触发）。
        cx.refresh_windows();

        let detail = changed
            .iter()
            .map(|c| format!("{}={}", c.key, c.to))
            .collect::<Vec<_>>()
            .join(" ");
        self.emit(
            LogEvent::new(SRC_OPTIONS, Actor::User, Level::Info, "config-applied")
                .with_detail(format!("changed={} {detail}", changed.len())),
        );
    }

    fn emit_config_write_failed(&mut self, e: String) {
        self.emit(
            LogEvent::new(SRC_OPTIONS, Actor::User, Level::Warn, "config-write-failed")
                .with_detail(e),
        );
    }
}

impl crate::Shell {
    /// 后台写配置（UI 模式）：模板读取 + 原子写都在后台线程；完成后回主线程收尾。
    /// 未注入通道（测试/分离窗）直接视为成功。
    pub(crate) fn save_config_async(
        &mut self,
        cx: &mut gpui::Context<Self>,
        on_done: impl FnOnce(&mut Self, Result<(), String>, &mut gpui::Context<Self>) + 'static,
    ) {
        let Some(save) = self.config.save.clone() else {
            on_done(self, Ok(()), cx);
            return;
        };
        let settings = self.settings().clone();
        self.pending_async_enter();
        let task = cx.background_executor().spawn(async move { save(&settings) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |shell, cx| {
                shell.pending_async_leave();
                on_done(shell, res, cx);
            });
        })
        .detach();
    }
}
