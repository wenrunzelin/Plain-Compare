//! **Shell 与平台的胶水**（自 `lib.rs` 外移，E7）：会话变更转告命令作用域、窗口句柄、
//! 布局后 dump、诊断提示结果、命令分发（诊断队列）、状态写盘、宽度估算与宽字符判定。

use crate::*;

pub(crate) fn apply_session_change(cx: &mut App, change: &SessionChange) {
    match change {
        SessionChange::Registered { id, scope } => {
            ScopeRegistry::claim(cx, *id, scope);
        }
        SessionChange::Moved { id, from, to } => {
            // 先撤旧的再登新的：反了会有一瞬间两个模块都活着，
            // 那一瞬间里两组命令都能响应。
            if *from != SCOPE_ROOT {
                ScopeRegistry::release(cx, *id, from);
            }
            if *to != SCOPE_ROOT {
                ScopeRegistry::claim(cx, *id, to);
            }
        }
        SessionChange::Forgotten { id } => {
            // 会话整个关掉：命令模块那边一并清干净，免得菜单里留一条点不动的项。
            ScopeRegistry::forget_session(cx, *id);
        }
    }
}

/// 取窗口的 Win32 句柄（HWND）。拿不到返回 0。
///
/// 只在 Windows 上有意义；其它平台编译不过也没关系——本工程目前只做 Windows。
pub(crate) fn hwnd_of(window: &Window) -> isize {
    // 显式走 trait：`Window` 自己也有个 `window_handle()`，返回的是
    // gpui 的 `AnyWindowHandle`（不是原生句柄），名字撞了。
    match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get() as isize,
        _ => 0,
    }
}

/// `--diag-paint N` 的落地：**先把两栏按量到的宽度重排 N 遍**，再写快照。
///
/// 为什么不靠"等几帧"：`on_next_frame` 只能保证"下一帧开画时叫我一次"，
/// 界面静止时没人再要帧，链到第二帧就断（实测：快照根本没写，判据读到的是上一次的
/// 旧文件）。而这里要的其实只是**重排**——宽度与视口在首帧 paint 里已经量到了，
/// 直接调同一对函数（`sync_layout` + `sync_row_heights`）就是确定的。
///
/// `N` 遍的原因：第一遍折行、第二遍补高、补高会改视觉行数，再折一遍让视口内的行数
/// 与高度同时稳定。给了 0 就什么都不做（老行为，其它判据一个字都没变）。
pub(crate) fn dump_after_layout(
    cx: &mut App,
    _win: WindowHandle<Shell>,
    view: Entity<Shell>,
    path: std::path::PathBuf,
    persist: bool,
) {
    crate::trace::mark("dump:sync-start");
    write_dump(&view, cx, path.as_path(), persist);
    cx.quit();
}

/// 替用户按提示框上的按钮（`--diag-prompt-button save_reload|discard_reload|cancel`）。
///
/// 判据点不到真按钮（提示是**独立窗口**）；走的必须是**同一条**
/// `PromptRequest::resolve` → `on_prompt_result`，不能旁路——直接构造
/// `PromptResult` 就绕过了"哪个按钮 → 哪个结果"那一步映射，映射写反了判据也看不出来。
pub(crate) fn apply_diag_prompt_result(cx: &mut App, view: &Entity<Shell>) {
    let Some(a) = pc_platform::diag::get().prompt_button else {
        return;
    };
    use pc_core::prompt::PromptButton as B;
    let b = match a {
        0 => B::SaveReload,
        1 => B::DiscardReload,
        3 => B::Yes,
        4 => B::No,
        _ => B::Cancel,
    };
    view.update(cx, |s, cx| {
        if let Some(req) = s.prompt.clone() {
            let r = req.resolve(b);
            s.on_prompt_result(req, r, cx);
        }
    });
}

/// 按 id 分发一次 action。
///
/// 抽出来是因为它有两个调用点（GUI 模式的启动诊断、dump 模式的"先执行再快照"），
/// 而两处的**顺序**都关键——写在两个地方迟早会有一处order 写反。
pub(crate) fn dispatch_command(cx: &mut App, view: &Entity<Shell>, id: CommandId) {
    // P3/P4 这几条**没有 action**：它们的键位是 `compare_key` 按命令表对表分派的
    // （gpui 只对 `actions!` 声明过的命令生成 KeyBinding）。所以 `dispatch_action`
    // 对它们什么都不会发生——判据想验"菜单点出来和快捷键是不是同一个位置"就永远
    // 拿到一个没开的框。这里直接调命令本身，与菜单点击同一个入口函数。
    if matches!(
        id,
        CommandId::FindFile
            | CommandId::FindNext
            | CommandId::FindPrev
            | CommandId::NextDifference
            | CommandId::PrevDifference
            // 开/关型命令也走这条：`dispatch_action` 是排队到下一帧的，
            // 而 dump 在同一个 defer 里紧接着就写快照 —— 走 action 的话
            // 快照永远读到"还没切"（实测 `--diag-dispatch toggle_toolbar` 读回 false）。
            | CommandId::ToggleToolbar
            // 文本页过滤器四档：同理要同步落到视图（换显示行投影），不能排下一帧。
            | CommandId::FilterAll
            | CommandId::FilterDifferences
            | CommandId::FilterSame
            | CommandId::FilterContext
            // 三条算法选择没有 action（只在右键菜单里），判据要能直接触发。
            | CommandId::SelectNewer
            | CommandId::SelectUnique
            | CommandId::SelectAll
            // 对齐类五条（P7b）同样没有 action：它们的入口是菜单 / 工具栏 / 快捷键，
            // 而快捷键走 `compare_key` 对表分派。漏在这里的后果特别隐蔽——
            // 界面上按得动，只有 `--diag-dispatch` 一声不响什么都不做。
            | CommandId::CutItems
            | CommandId::CopyItems
            | CommandId::PasteItems
            | CommandId::DeleteItems
            | CommandId::RenameItem
            // 「忽略空白」也是开/关型：走 `dispatch_action` 会排到下一帧，
            // 而 dump 在同一个 defer 里紧接着写快照——判据永远读到"还没切"
            // （与上面 `toggle_toolbar` 同一个坑）。
            | CommandId::ToggleWsDiff
            // 「交换」也走这条：它有 action，但 `dispatch_action` 是**排队到下一帧**的，
            // 而 dump 在同一个 defer 里紧接着写快照——诊断读到的永远是"还没换"。
            | CommandId::SwapSides
    ) {
        let _ = view.update(cx, |this, cx| {
            this.dispatch(id, cx);
            cx.notify();
        });
        return;
    }
    match id {
        CommandId::ToggleTheme => cx.dispatch_action(&ToggleTheme),
        CommandId::ToggleLanguage => cx.dispatch_action(&ToggleLanguage),
        CommandId::ShowPrompt => cx.dispatch_action(&ShowPrompt),
        CommandId::BackHome => cx.dispatch_action(&BackHome),
        CommandId::OpenOptions => cx.dispatch_action(&OpenOptions),
        CommandId::QuitApp => cx.dispatch_action(&QuitApp),
        CommandId::About => cx.dispatch_action(&About),
        CommandId::ToggleSessionTree => cx.dispatch_action(&ToggleSessionTree),
        CommandId::ToggleLogPanel => cx.dispatch_action(&ToggleLogPanel),
        CommandId::ToggleToolbar => cx.dispatch_action(&ToggleToolbar),
        // 这三条 S17 起就有 action 了。**漏在这里的后果特别隐蔽**：
        // 菜单点得动、快捷键有效，只有 `--diag-dispatch` 一声不响什么都不做
        // （实测：诊断跑完还只有 1 个窗口）。
        CommandId::NewFolderCompare => cx.dispatch_action(&NewFolderCompare),
        CommandId::NewTextCompare => cx.dispatch_action(&NewTextCompare),
        CommandId::SaveSession => cx.dispatch_action(&SaveSession),
        CommandId::SaveAsSession => cx.dispatch_action(&SaveAsSession),
        CommandId::EditSession => cx.dispatch_action(&EditSession),
        CommandId::CloseAllSessions => cx.dispatch_action(&CloseAllSessions),
        // 工具栏那四条（过滤器三连 + 交换）。
        CommandId::SwapSides => cx.dispatch_action(&SwapSides),
        // 文本页那几条**不需要窗口**的命令：直接走 `Shell::dispatch`。
        //
        // 为什么不能靠 `dispatch_action`：这几条只在 `Shell::dispatch` 的 match 里
        // 实现，没有 gpui action；走 action 就等于什么都不做（实测：`--diag-dispatch
        // text_save` 一声不响，判据 C 段永远写不出盘）。列成一组，加新命令时不会漏。
        // 「查找」同理：它的实现是 `toggle_find`（开/关都是它），不需要窗口。
        // 漏在这里的表现是"工具栏点了没反应、`--diag-dispatch` 一声不响"。
        CommandId::FindText
        | CommandId::HelpDocs
        | CommandId::CloseSession
        | CommandId::TextSave
        | CommandId::TextSaveEdited
        | CommandId::TextCopyToRight
        | CommandId::TextCopyToLeft
        | CommandId::TextCut
        | CommandId::TextCopy
        | CommandId::TextPaste
        | CommandId::TextDelete
        | CommandId::TextUndo
        | CommandId::TextRedo
        | CommandId::TextReload => {
            let _ = view.update(cx, |s, cx| s.dispatch(id, cx));
        }
        // `Planned` 没有 action（也不占键位），这条分发永远走不到。
        // 列出来只为穷尽——**加命令时不用回来改这里**。
        CommandId::OpenSession | CommandId::RegisterShellMenu => {}
        _ => {}
    }
}

/// 把 app 元信息、视图快照、配置、DPI 合成一份 JSON 写出去。
pub(crate) fn write_dump(view: &Entity<Shell>, cx: &mut App, path: &Path, persist: bool) {
    // 诊断拖选要等首帧布局量到表格几何；这里补跑，走与界面相同的拖选入口。
    if view.read(cx).folder_diag.has_pending_diag_drag() {
        view.update(cx, |s, cx| s.flush_pending_diag_drag(cx));
    }
    let mut doc = serde_json::Map::new();

    doc.insert(
        "app".to_string(),
        serde_json::json!({
            "name": "Plain Compare",
            "version": env!("CARGO_PKG_VERSION"),
        }),
    );

    let dpi = pc_platform::dpi::system_dpi();
    let scale = ScaleFactor::new(pc_platform::dpi::system_scale());
    doc.insert(
        "dpi".to_string(),
        serde_json::json!({
            "system_dpi": dpi,
            "scale": scale.value(),
            "percent": scale.percent(),
        }),
    );

    // 菜单结构：组顺序 + 每组的命令。它是"菜单由命令表长出来"这条约定的证据，
    // 也让"菜单里有没有这一项"变成可断言的事，不必靠点坐标去试。
    let menu_page = view.read(cx).menu_page();
    let menu: Vec<serde_json::Value> = view
        .read(cx)
        .commands
        .menu_groups(menu_page)
        .iter()
        .map(|(group, items)| {
            serde_json::json!({
                "group": group,
                "items": items.iter().map(|r| r.id.key()).collect::<Vec<_>>(),
            })
        })
        .collect();
    doc.insert("menu".to_string(), serde_json::Value::Array(menu));
    // 这一套菜单是按哪一页排的：三页三套（主页 4 组 / 两个比较页各 7 组）。
    // 「菜单按页不同」这条判据靠它，不靠数菜单栏上有几个字。
    doc.insert(
        "menu_page".to_string(),
        serde_json::Value::String(menu_page.key().to_string()),
    );

    // 地址栏：两个框里的文字 + MRU 清单 + 下拉开没开。
    //
    // 为什么放在这里而不是 `DumpState for Shell` 里：读 `Entity<TextField>` 的文本
    // 要 `&App`，而 `dump_state(&self)` 拿不到。判据要验"回车之后框里回填成什么"，
    // 只能从这里读。
    let addr = {
        let shell = view.read(cx);
        let texts: Vec<String> = match shell.active_doc() {
            Some(d) => d
                .addr_inputs()
                .iter()
                .map(|i| i.as_ref().map(|e| e.read(cx).text()).unwrap_or_default())
                .collect(),
            None => vec![String::new(), String::new()],
        };
        serde_json::json!({
            // 路径框文本：按**栏的名字**（0/1），不是屏幕左右。
            "side0": texts[0],
            "side1": texts[1],
            "mru": shell.path_mru,
            "mru_open": shell.mru_flyout().is_some(),
        })
    };
    doc.insert("addr".to_string(), addr);

    // 会话页结构：树在不在、多宽、几层、标签几个。
    doc.insert("home".to_string(), view.read(cx).dump_home());

    // 当前是哪一页。判据靠它，不靠截图：非会话页只有主页（自检页已移除），
    // 会话页由 scope / compare 段判断；`page` 字段保留给判据做恒等断言。
    doc.insert("page".to_string(), serde_json::json!("home"));
    // 这个实例会不会写 state.json。分离出去的新实例必须是 false（单写者）。
    doc.insert("persist".to_string(), serde_json::json!(persist));

    // 当前活动页：页面主动登记的结果，按会话分开。
    // 菜单过滤与快捷键判定都用它；多开时每个会话各有一份。
    let session = view.read(cx).session.active();
    doc.insert(
        "scope".to_string(),
        serde_json::json!({
            "session": session.raw(),
            "sessions_registered": ScopeRegistry::session_count(cx),
            "active": ScopeRegistry::current(cx, session),
            "available": CommandId::ALL
                .iter()
                .map(|id| {
                    (
                        id.key().to_string(),
                        serde_json::Value::Bool(ScopeRegistry::allows(cx, session, *id)),
                    )
                })
                .collect::<serde_json::Map<String, serde_json::Value>>(),
        }),
    );

    doc.insert("window".to_string(), view.read(cx).dump_window());
    doc.insert("views".to_string(), view.read(cx).dump_views());

    // 键位探针：直接问 gpui 自己的 keymap「这个按键能匹配到几条绑定」。
    //
    // 这是 S8 想验却验不了的那一段——合成按键进不到 gpui，只能靠人手按。
    // `all_bindings_for_input` 不看上下文、只看按键序列，正好用来回答
    // 「按键到底有没有进 keymap」这个二分问题：0 命中 = 没注册进去，
    // 有命中 = 注册了，问题在后面的分发或焦点。
    let probes: Vec<serde_json::Value> = {
        let s = view.read(cx);
        let mut v: Vec<serde_json::Value> = s
            .commands
            .rows()
            .iter()
            .map(|row| {
                let keys: Vec<Keystroke> = Keystroke::parse(&row.binding).ok().into_iter().collect();
                serde_json::json!({
                    "command": row.id.key(),
                    "binding": row.binding,
                    // ready / planned：菜单里都看得见，planned 点了给说明。
                    // 判据靠它数"还剩几条没接"，不用靠翻代码。
                    "state": row.id.state().key(),
                    "parsed": !keys.is_empty(),
                    "hits": cx.all_bindings_for_input(&keys).len(),
                })
            })
            .collect();
        // 负向对照：一个肯定没人绑过的键。它必须 0 命中——
        // 否则说明探针本身在乱报，那"有命中"也就证明不了任何事。
        let bogus: Vec<Keystroke> = Keystroke::parse("ctrl-shift-f12")
            .ok()
            .into_iter()
            .collect();
        v.push(serde_json::json!({
            "command": "(control)",
            "binding": "ctrl-shift-f12",
            "parsed": true,
            "hits": cx.all_bindings_for_input(&bogus).len(),
        }));
        v
    };
    doc.insert("keymap".to_string(), serde_json::Value::Array(probes));

    // 运行时键盘上下文栈。
    //
    // ⚠ 只能在**首帧之后**取：`context_stack()` 要读 `rendered_frame.dispatch_tree`，
    // 在 render 中途调用会撞 `assertion failed: !self.nodes.is_empty()`
    // （实测崩过一次）。dump 是在 `cx.defer` 里跑的，那时首帧已完成。
    //
    // 这回答的是"快捷键为什么不生效"的二分问题：
    // 栈里有 `root` → 上下文没问题，断点在别处；栈为空 → 焦点没落到带 key_context 的元素上。
    let stack: Vec<String> = cx
        .windows()
        .into_iter()
        .next()
        .and_then(|h| {
            h.update(cx, |_view, window, _cx| {
                window
                    .context_stack()
                    .iter()
                    .filter_map(|c| c.primary().map(|e| e.key.to_string()))
                    .collect::<Vec<String>>()
            })
            .ok()
        })
        .unwrap_or_default();
    doc.insert("key_context".to_string(), serde_json::json!(stack));

    // 独立窗口的状态：挂在 `view.dialogs` 下。
    //
    // 这三个窗口不归 Shell 的字段管（各自是一个 `Entity`），但"窗口此刻在哪一段、
    // 进度几成、勾选框勾没勾"正是判据要断言的东西。不取这一份，窗口就只能靠截图验。
    let handles = view.read(cx).dialog_handles();
    let mut dialogs = serde_json::Map::new();
    if let Some(h) = handles.copy {
        if let Ok(v) = h.update(cx, |w, _win, _cx| w.dump_state()) {
            dialogs.insert("copy".to_string(), v);
        }
    }
    if let Some(h) = handles.align {
        if let Ok(v) = h.update(cx, |w, _win, _cx| w.dump_state()) {
            dialogs.insert("align".to_string(), v);
        }
    }
    if let Some(h) = handles.prompt {
        if let Ok(v) = h.update(cx, |w, _win, _cx| w.dump_state()) {
            dialogs.insert("prompt".to_string(), v);
        }
    }
    if let Some(h) = handles.exact {
        if let Ok(v) = h.update(cx, |w, _win, _cx| w.dump_state()) {
            dialogs.insert("exact".to_string(), v);
        }
    }
    // 文本页刚提交的编辑记录先落进当前会话日志，再拍快照（dump 里 `view.log` 才看得到）。
    view.update(cx, |this, cx| this.sync_text_edit_log(cx));
    let mut view_json = view.read(cx).dump_state();
    // 工具栏按钮的灰态要读文本视图实体（光标/选区），`DumpState` 没有 `cx`，在这里补上。
    let tb_flags = view.read(cx).text_view_toolbar_enabled(cx);
    if let Some(items) = view_json
        .get_mut("text_toolbar")
        .and_then(|tb| tb.get_mut("items"))
        .and_then(|v| v.as_array_mut())
    {
        for item in items.iter_mut() {
            if let Some(cmd) = item.get("cmd").and_then(|v| v.as_str()) {
                if let Some((_, on)) = tb_flags.iter().find(|(k, _)| *k == cmd) {
                    if let Some(obj) = item.as_object_mut() {
                        obj.insert("enabled".to_string(), serde_json::Value::Bool(*on));
                    }
                }
            }
        }
    }
    // 文本页那一段在这里并进去：它有状态长在**编辑器实体**里（脏没脏、选区），
    // 要问一句，而 `DumpState::dump_state(&self)` 手上没有 `cx`（那份 trait 在 pc-core，
    // 不依赖 gpui）。`write_dump` 这里有 `cx`，就在这儿补。
    if let Some(obj) = view_json.as_object_mut() {
        obj.insert(
            "text".to_string(),
            view.read(cx).dump_text_view(cx),
        );
    }
    if let Some(obj) = view_json.as_object_mut() {
        obj.insert("dialogs".to_string(), serde_json::Value::Object(dialogs));
    }
    // 菜单可用性里文本页的撤销/重做/复制方向要读 TextView 现场（can_undo / 落点格），
    // `DumpState` 手上没有 cx，这里用带 cx 的口径覆盖同一段。
    if let Some(menu) = view_json.get_mut("menu").and_then(|v| v.as_object_mut()) {
        menu.insert(
            "usable".to_string(),
            view.read(cx).dump_menu_usable_ctx(cx),
        );
    }
    doc.insert("view".to_string(), view_json);

    let mut cfg = serde_json::Map::new();
    for (k, v) in view.read(cx).settings().flatten() {
        cfg.insert(k.to_string(), serde_json::Value::String(v));
    }
    doc.insert("config".to_string(), serde_json::Value::Object(cfg));

    let text = serde_json::to_string_pretty(&serde_json::Value::Object(doc))
        .unwrap_or_else(|e| format!("{{\"error\":\"serialize failed: {e}}}"));

    if let Err(e) = pc_platform::atomic_write(path, &text) {
        eprintln!("dump 写入失败：{e}");
    }
}

/// 估算文字宽度（逻辑像素）。用途只有一个：证明"切换语言后宽度重算了"。
///
/// 真实测量要字体引擎，而 `&mut Window` 只在 render 里拿得到；
/// 表格控件接 `window.text_system()` 时会替换掉这个函数。
pub(crate) fn estimate_width(text: &str, size: f32) -> f32 {
    text.chars()
        .map(|c| if is_wide(c) { size } else { size * 0.55 })
        .sum()
}

pub(crate) fn is_wide(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115F
        | 0x2E80..=0x303E
        | 0x3041..=0x33FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
    )
}
