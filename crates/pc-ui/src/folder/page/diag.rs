//! **比较页诊断入口**（自 compare.rs 纯搬移，E7）：`diag_key` / `diag_find` / 刷新与行操作 /
//! 排队式诊断（select/nav/copy/align/ctx/find）等。行为不变；只给脚本与验收用。

use super::*;

/// **文件夹页诊断队列与会话状态**（Shell 收口）：启动参数排队、等行集/投影落地后消费。
///
/// 定义放回文件夹页诊断模块（原散在 `Shell` 上 14 个字段）；Shell 只持一份实例。
/// 诊断解析本身（命令行参数 → 字段）仍跨页在 `common/app.rs`，本结构只管本页队列。
pub(crate) struct FolderDiag {
    /// `--diag-select drag:...` 的待执行参数（等首帧布局量到表格几何后，由 dump 写出前统一跑）。
    pub(in crate::folder) pending_diag_drag: Option<String>,
    /// 排队的资源管理器诊断（`--diag-ctx`）：要**有行**才能取到目标。
    pub(in crate::folder) pending_diag_ctx: Option<String>,
    /// 排队中的「双击第 n 行」：行集齐了才有得点。
    pub(in crate::folder) pending_diag_dbl: Option<usize>,
    /// 排队的对齐类动作。
    pub(in crate::folder) pending_diag_align: Option<String>,
    /// 对齐对话框打开后自动点「是」。
    pub(in crate::folder) diag_align_run: bool,
    /// 下一次复制对话框打开后自动点「是」。
    pub(in crate::folder) diag_copy_run: bool,
    /// 复制开始 N 毫秒后替用户点「取消」。
    pub(in crate::folder) diag_copy_cancel_after: Option<u64>,
    /// 假装磁盘放不下「旧文件 + 新文件」，摆出「先删旧」那一档。
    pub(in crate::folder) diag_prerelease: bool,
    /// 连勾选态一起模拟（配合 `diag_copy_run` 走"勾了才写"那条路）。
    pub(in crate::folder) diag_prerelease_tick: bool,
    /// 诊断排队的选中动作：界面模式要等后台投影最后一批落地才执行。
    pub(in crate::folder) pending_diag_select: Vec<String>,
    /// 诊断排队的「下一个/上一个差异」序列：界面模式要等行集齐了才跳。
    pub(in crate::folder) pending_diag_nav: Vec<String>,
    /// 诊断排队的复制：`(来源侧名字, 冲突策略)`（等最后一批行落地再走）。
    pub(in crate::folder) pending_diag_copy: Option<(usize, pc_core::ConflictMode)>,
    /// 诊断排队的查找词。
    pub(in crate::folder) pending_diag_find: Option<String>,
    /// 诊断排队的一次 F3 / Shift+F3（`true` = 后退），排在 `pending_diag_find` 之后。
    pub(in crate::folder) pending_diag_find_step: Option<bool>,
    /// 在途的异步作业计数（预演/改名/分段刷新/操作执行/配置写入等）：
    /// `async_dump` 判"静止"用，主线程增减（每次后台任务起手 +1、收尾 -1）。
    pub(in crate::folder) pending_async: usize,
    /// **异步快照模式**（`--dump-state` 默认走它）：界面诊断按"阶段 + 静止屏障"执行，
    /// 不再把 `dump_mode` 置真（那样会走同步旁路，验不到异步路径）。
    pub(in crate::folder) async_dump: bool,
    /// 文本页打开完成后的诊断造现场（`text_fill` / `text_dirty_rows` / `text_save` 等）
    /// 只对初始打开生效一次：打开请求送达时置位，`finish_text_open` 取走并执行。
    pub(in crate::folder) pending_text_open_diag: bool,
}

impl FolderDiag {
    /// 启动参数：异步快照模式开关（`--dump-state` 默认 / `--dump-state-sync` 对照）。
    pub(crate) fn set_async_dump(&mut self, on: bool) {
        self.async_dump = on;
    }

    /// 启动参数：复制操作诊断（自动确认 / 取消延时 / 预演档位与勾选态）。
    pub(crate) fn set_copy_diag(
        &mut self,
        run: bool,
        cancel_after: Option<u64>,
        prerelease: bool,
        prerelease_tick: bool,
    ) {
        self.diag_copy_run = run;
        self.diag_copy_cancel_after = cancel_after;
        self.diag_prerelease = prerelease;
        self.diag_prerelease_tick = prerelease_tick;
    }

    /// 启动参数：对齐操作诊断（对话框自动点「是」）。
    pub(crate) fn set_align_diag(&mut self, run: bool) {
        self.diag_align_run = run;
    }

    /// 一笔壳层后台任务起手（与 `leave_async` 成对，供静止屏障判"还有没有事没做完"）。
    pub(crate) fn enter_async(&mut self) {
        self.pending_async = self.pending_async.saturating_add(1);
    }

    /// 一笔壳层后台任务收尾。
    pub(crate) fn leave_async(&mut self) {
        self.pending_async = self.pending_async.saturating_sub(1);
    }

    /// 在途壳层异步作业数（只读标量）。
    pub(crate) fn pending_async_count(&self) -> usize {
        self.pending_async
    }

    /// 是否有排队的拖选诊断待补跑。
    pub(crate) fn has_pending_diag_drag(&self) -> bool {
        self.pending_diag_drag.is_some()
    }

    /// 取走一次「文本页打开后造现场」诊断标记。
    pub(crate) fn take_text_open_diag(&mut self) -> bool {
        let on = self.pending_text_open_diag;
        self.pending_text_open_diag = false;
        on
    }
}

impl Default for FolderDiag {
    fn default() -> Self {
        Self {
            pending_diag_drag: None,
            pending_diag_ctx: None,
            pending_diag_dbl: None,
            pending_diag_align: None,
            diag_align_run: false,
            diag_copy_run: false,
            diag_copy_cancel_after: None,
            diag_prerelease: false,
            diag_prerelease_tick: false,
            pending_diag_select: Vec::new(),
            pending_diag_nav: Vec::new(),
            pending_diag_copy: None,
            pending_diag_find: None,
            pending_diag_find_step: None,
            pending_async: 0,
            async_dump: false,
            pending_text_open_diag: false,
        }
    }
}

impl Shell {
    /// 诊断：按一个键（`up` / `down` / `ctrl-a` / `f3` / `shift-f3`）。
    ///
    /// **走的是界面同一条分派函数**：普通页面键走 `compare_key`，`F3` 走
    /// `find_step_key`（它与界面上的顺序一致，都排在焦点让位之前），不是另写一份逻辑 ——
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
            // F3 / Shift+F3：**走界面那条入口**（`find_step_key` 排在
            // `text_input_focused` 让位之前），不是 `compare_key`。
            // 这里要是接 `compare_key`，判据验的就是另一条路——"脚本绿、界面不动"。
            "f3" => ("f3", false),
            "shift-f3" => ("f3", false),
            // F7 / Shift+F7：同样走界面那条入口（`text_diff_key` 也排在让位之前）。
            "f7" => ("f7", false),
            "shift-f7" => ("f7", false),
            _ => return,
        };
        let modifiers = if control {
            Modifiers {
                control: true,
                ..Default::default()
            }
        } else if spec == "shift-f3" || spec == "shift-f7" {
            Modifiers {
                shift: true,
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
        if key == "f3" {
            self.find_step_key(&ev, cx);
            return;
        }
        if key == "f7" {
            // 与界面上按 F7 同一条入口（不是直接调 `diff_step`）：
            // 直接调就等于"判据绿、按键不灵"——那条路曾经把 F3 验成假的。
            self.text_diff_key(&ev, cx);
            return;
        }
        self.compare_key(&ev, cx);
    }

    /// 诊断：填词并立刻查（等价"Ctrl+F 输入 + 回车"）。
    pub(crate) fn diag_find(&mut self, needle: &str, cx: &mut Context<Self>) {
        self.set_find_query(needle.to_string());
        self.run_find(needle, false, true, cx);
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
        doc.tree.shift_baseline_by(rel, delta);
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
        doc.tree.shift_marks_by(rel, delta);
    }

    /// 诊断：按一次 F5（dump 模式下同步重建，界面走 `refresh_now`）。
    ///
    /// 收尾那两步（账目 / 日志）走的是**与界面同一份**：`adopt_outcome` 与 `log_refresh`。
    /// 早先这里只调 `rebuild`，日志一行都没有 —— 判据看得到"标记还在"，
    /// 看不到"这次刷新报了几项"，也就验不了"新检出 / 仍然可疑分开报"。
    pub(crate) fn diag_refresh(&mut self, cx: &mut Context<Self>) {
        if !self.dump_mode {
            // 界面/异步快照：走与用户按 F5 同一条入口（后台扫描或分段回填）。
            self.refresh_now(cx);
            return;
        }
        let fs = self.fs.clone();
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        let t = std::time::Instant::now();
        let batches = doc.rebuild(fs.as_ref());
        crate::trace::took("scan:refresh", t);
        self.set_project_batches(batches);
        self.log_refresh();
        // dump 走的 `rebuild` 不经过投影批次收尾，补上与界面同一句"已恢复…"。
        self.log_restored();
    }

    /// 诊断：执行一次展开族动作。`all` / `collapse` / `+rel` / `-rel`。
    ///
    /// dump 模式没有事件循环可等，所以直接改展开集 + 同步重算行；
    /// 界面路径走 `expand_all` 那几条（后台投影）。
    pub(crate) fn diag_expand_op(&mut self, op: &str, cx: &mut Context<Self>) {
        {
            let Some(doc) = self.active_doc_mut() else {
                return;
            };
            let Some(tree) = doc.tree.snapshot_cloned() else {
                return;
            };
            match op {
                "all" => doc.view.expanded.expand_all(&tree.root),
                "collapse" => doc.view.expanded.collapse_all(),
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
                        doc.view.expanded.expand_subtree(node);
                    } else {
                        doc.view.expanded.collapse_subtree(node);
                    }
                }
            }
        }
        if self.dump_mode {
            let batches = self.active_doc_mut().map(|d| d.refresh_rows()).unwrap_or(0);
            self.set_project_batches(batches);
        } else {
            // 界面/异步快照：与用户点展开同一条路（后台投影，按行身份保留选中）。
            self.start_projection_keep(cx);
        }
    }

    pub(crate) fn diag_set_filter(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(f) = pc_core::ViewFilter::ALL
            .iter()
            .copied()
            .find(|f| f.key() == key)
        else {
            return;
        };
        if !self.dump_mode {
            // 界面/异步快照：与工具栏换过滤器同一条路（后台重投影、整体作废选中）。
            self.set_filter(f, cx);
            return;
        }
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
        self.set_project_batches(batches);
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
            self.folder_diag.pending_diag_select = specs;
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
            self.folder_diag.pending_diag_nav = ops;
        }
    }

    /// 排队一次复制诊断（同上）：行集齐了才选得到东西。
    pub(crate) fn queue_diag_copy(
        &mut self,
        src: usize,
        mode: pc_core::ConflictMode,
        cx: &mut Context<Self>,
    ) {
        if self.dump_mode {
            self.run_select(pc_core::SelectMode::All, cx);
            self.copy_to_other(src, mode, cx);
        } else {
            self.folder_diag.pending_diag_copy = Some((src, mode));
        }
    }

    /// 排队一次对齐类诊断（同上）：行集齐了才有得选。
    pub(crate) fn queue_diag_align(&mut self, spec: String, cx: &mut Context<Self>) {
        if self.dump_mode {
            self.run_diag_align(&spec, cx);
        } else {
            self.folder_diag.pending_diag_align = Some(spec);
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
            self.folder_diag.pending_diag_ctx = Some(spec);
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
                // 第一族（文本比较）那两步：与右键菜单里的两项**同一个处理器**。
                "text-pick" => self.pick_text_left(col, cx),
                "text-with" => self.pair_text_with(col, cx),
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
                // 光标已存在（如异步投影落地后落在第一行）就不动它：只补"回车确认"。
                if self.action_side().is_none() {
                    let has_cursor = self
                        .active_doc()
                        .is_some_and(|d| d.sel.cursor_index(&d.rows).is_some());
                    if !has_cursor {
                        self.move_cursor(1, cx);
                    }
                    self.confirm_cursor_row(cx);
                }
                // 进入**行内编辑**，把新名字填进去，再走"回车提交"那条真实路径。
                self.rename_selected(cx);
                if let Some(e) = self.rename_edit() {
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
                            doc.view.sel
                                .select_keys([(k.rel().to_string(), k.kind())], SelSide::Left);
                            doc.view.sel.set_target_side(SelSide::Left);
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
                            doc.view.sel
                                .select_keys([(k.rel().to_string(), k.kind())], SelSide::Right);
                            doc.view.sel.set_target_side(SelSide::Right);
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
                            doc.view.sel.clear();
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
            self.folder_diag.pending_diag_find = Some(needle);
        }
    }

    /// 排队「找到第一处之后再按一次 F3 / Shift+F3」。
    ///
    /// 与 `queue_diag_find` 排同一队：界面模式下两者都要等行集齐，
    /// 而且**必须先查再有 F3**（顺序在消费那一段保证）。
    pub(crate) fn queue_diag_find_step(&mut self, backward: bool, cx: &mut Context<Self>) {
        if self.dump_mode {
            self.find_step_key_for_diag(backward, cx);
        } else {
            self.folder_diag.pending_diag_find_step = Some(backward);
        }
    }

    /// 诊断：按一次 `F3` / `Shift+F3`，**走界面那条入口**（`find_step_key`）。
    ///
    /// 键位从命令表取（用户把 F3 改掉，这里跟着改），造一个 `KeyDownEvent` 交给
    /// 与界面同一个函数。**不能直接调 `find_step`**——那样验的是另一条路，
    /// 而这个 bug 的形态恰恰是"行为函数没问题、键到不了它"。
    pub(crate) fn find_step_key_for_diag(&mut self, backward: bool, cx: &mut Context<Self>) {
        let id = if backward {
            pc_core::command::CommandId::FindPrev
        } else {
            pc_core::command::CommandId::FindNext
        };
        let binding = self
            .commands
            .rows()
            .iter()
            .find(|r| r.id == id)
            .map(|r| pc_core::command::pretty_binding(&r.binding))
            .unwrap_or_default();
        let Ok(mut ks) = Keystroke::parse(&binding) else {
            return;
        };
        ks.key_char = None;
        let ev = KeyDownEvent {
            keystroke: ks,
            is_held: false,
        };
        self.find_step_key(&ev, cx);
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
                doc.view.sel.set_target_side(side);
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
        if let Some(rest) = spec.strip_prefix("drag:") {
            // 几何要等首帧布局量完才有；先存下，由 dump 写出前（`write_dump`）统一跑，
            // 走与界面相同的三个拖选入口。
            self.folder_diag.pending_diag_drag = Some(rest.to_string());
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

    /// 诊断：`--diag-select drag:<起行>:<止行>:<left|right>[:cross]`。
    ///
    /// 用表格当前几何算出行中心坐标，走与界面相同的 `folder_row_mouse_down →
    /// folder_drag_move → folder_drag_end` 三个入口；`:cross` 让收点落在另一栏，
    /// 验"跨栏失效恢复按下前选中"。只在有真实几何（已布局）时有效。
    pub(crate) fn flush_pending_diag_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(rest) = self.folder_diag.pending_diag_drag.take() {
            self.diag_drag_select(&rest, cx);
        }
    }

    fn diag_drag_select(&mut self, rest: &str, cx: &mut Context<Self>) {
        let mut it = rest.split(':');
        let Some(from) = it.next().and_then(|s| s.parse::<usize>().ok()) else {
            return;
        };
        let Some(to) = it.next().and_then(|s| s.parse::<usize>().ok()) else {
            return;
        };
        let side = match it.next() {
            Some("right") => Side::Right,
            _ => Side::Left,
        };
        let cross = it.next() == Some("cross");
        let Some(g) = self.folder_table_geom() else {
            return;
        };
        if g.right <= g.left || g.bottom <= g.top {
            return;
        }
        let mid = (g.left + g.right) / 2.0;
        let x_of = |s: Side| match s {
            Side::Left => (g.left + mid) / 2.0,
            Side::Right => (mid + g.right) / 2.0,
        };
        let y_of = |i: usize| g.top + g.offset + (i as f32 + 0.5) * g.row_h;
        let end_side = if cross { Side::Right } else { side };
        let (_x0, y0) = (x_of(side), y_of(from));
        let (x1, y1) = (x_of(end_side), y_of(to));
        self.folder_row_mouse_down(from, side, false, false, y0, cx);
        let mv = MouseMoveEvent {
            position: point(px(x1), px(y1)),
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        };
        self.folder_drag_move(&mv, cx);
        let up = MouseUpEvent {
            button: MouseButton::Left,
            position: point(px(x1), px(y1)),
            modifiers: Modifiers::default(),
            click_count: 1,
        };
        self.folder_drag_end(&up, cx);
    }

    pub(crate) fn diag_toggle_path(&mut self, rel: &str, cx: &mut Context<Self>) {
        {
            let Some(doc) = self.active_doc_mut() else {
                return;
            };
            let Some(tree) = doc.tree.snapshot_cloned() else {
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
            doc.view.expanded.toggle_at(&node.rel_path, node.kind);
        }
        if self.dump_mode {
            // dump 模式没有事件循环可等，同步投影；界面走 `toggle_tree_row`（后台）。
            let batches = self.active_doc_mut().map(|d| d.refresh_rows()).unwrap_or(0);
            self.set_project_batches(batches);
        } else {
            self.start_projection_keep(cx);
        }
    }

    pub(crate) fn queue_diag_dbl(&mut self, row: usize, cx: &mut Context<Self>) {
        if self.active_doc().is_some_and(|d| !d.rows.is_empty()) {
            self.dbl_click_row(row, cx);
        } else {
            self.folder_diag.pending_diag_dbl = Some(row);
        }
    }


    /// 诊断入口：直接用两条路径开一条会话（等价于"拖进来两个路径"）。
    /// 往活动会话灌 `n` 行假数据。**只给诊断用**：正常操作造不出十万行，
    /// 而"窗口化到底有没有生效"必须能在十万行上验。
    pub(crate) fn diag_fill_rows(&mut self, n: usize) {
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        doc.view.rows = std::sync::Arc::new((0..n).map(crate::table::RowVM::dummy).collect());
        doc.view.dummy = true;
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
}
