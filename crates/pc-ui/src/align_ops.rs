//! 对齐类在界面侧的那一段（P7b）：剪切 / 复制 / 粘贴 / 删除 / 重命名。
//!
//! **界面不做业务判定**（02-§8.3 铁律 3）：只补缺、不覆盖、回收站不可用要不要问、
//! 剪切的源什么时候删，全在 `pc_core::align_ops`。这里只做四件事：
//!
//! 1. 把**本侧选中的行**变成要搬的条目（目录也算——对齐类是文件管理器的活儿）；
//! 2. 预演放后台（它要枚举整棵子树）；
//! 3. 开一个独立对话框窗口（[`crate::align_dialog`]），三段都在里面；
//! 4. 收尾：写日志 + 重扫表格。
//!
//! 与同步类的边界：**这里不调 `sync_ops` 的任何东西**，反之亦然。共用的只有
//! 地基（`fileops`）与界面公共件（`progress`）。

use gpui::*;
use pc_core::align_ops::{self, DeleteReport, PasteReport};
use pc_core::lang::keys;
use pc_core::prompt::PromptRequest;
use pc_core::{join_rel, OpFs, RowRef};
use pc_platform::StandardOpFs;

use crate::align_dialog::{AlignDialogWindow, DeleteArgs, Kind, PasteArgs};
use crate::i18n::tf;
use crate::selection::SelSide;
use crate::Shell;

/// 正在行内改名的那个条目。
///
/// 名字不在提示框里改，而是**就在表格那一格上**改（搭档 2026-11-08 定：
/// "在表格里直接编辑，或者在原位置附加一个编辑框"）。三个键收尾：
/// 回车 = 提交、`Esc` = 放弃、**失去焦点 = 提交**（与文件管理器一致）。
pub(crate) struct RenameEdit {
    pub root: String,
    pub rel: String,
    pub is_left: bool,
    pub is_dir: bool,
    /// 原名。用来判"根本没改"——`abc.txt` → ` abc.txt ` 不该走一遍审查流程。
    pub name: String,
    pub field: Entity<crate::input::TextField>,
    /// 刚建出来、还没拿到焦点。这一帧不能把"没焦点"当成"失焦"（会立刻提交）。
    pub focus_pending: bool,
    /// 曾经拿到过焦点。只有它之后失去焦点才算"用户走开了"。
    pub had_focus: bool,
}

/// 提交重命名用的一次性参数（走完就是历史，不留在 Shell 上）。
pub(crate) struct RenameTarget {
    pub root: String,
    pub rel: String,
    pub is_dir: bool,
}

impl Shell {
    // ------------------------------------------------------------ P7b-1 剪贴板

    /// 剪切 / 复制选中的项目到**内部剪贴板**（零写盘）。
    ///
    /// 目录照样能进（对齐类是文件管理器的活儿）：整棵搬由 `paste_rel` 保证
    /// 目录名留在目标路径里。
    pub(crate) fn clip_selected(&mut self, is_cut: bool, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else {
            return;
        };
        // 「本侧」唯一入口：读**选中行**所在侧（不是光标行）。
        let side = doc.sel.action_side();
        let root = if side == SelSide::Left {
            doc.left.clone()
        } else {
            doc.right.clone()
        };
        let items: Vec<RowRef> = doc
            .rows
            .iter()
            .filter(|r| doc.sel.side_of(r) == Some(side))
            .map(|r| RowRef {
                rel: r.rel_path.clone(),
                is_dir: r.is_dir,
            })
            .collect();

        if items.is_empty() {
            self.log_op(self.i18n.t(keys::LOG_ALIGN_NO_SELECTION).to_string());
            self.show_prompt(PromptRequest::message(
                keys::PROMPT_COPY_NO_SELECTION_TITLE,
                keys::PROMPT_COPY_NO_SELECTION_BODY,
            ), cx);
            return;
        }

        // 父子同时选中时子项是冗余的（父目录整棵已包含它）——不判会搬两遍。
        let items = align_ops::normalize_clip_items(&items);
        let n = items.len();
        self.clip.assign(items, is_cut, root, side == SelSide::Left);
        self.log_op(tf!(
            self.i18n,
            keys::LOG_WITH_COUNT,
            self.i18n.t(if is_cut {
                keys::LOG_ALIGN_CUT_READY
            } else {
                keys::LOG_ALIGN_COPY_READY
            }),
            n
        ));
        cx.notify();
    }

    // ------------------------------------------------------------ P7b-2 粘贴

    /// 粘贴。**落点只由选中行决定，不读光标**（搭档 2026-11-08 两次强调）。
    ///
    /// 规则两条（`align_ops::PasteDest`）：
    ///
    /// - 选中**恰好一项且是目录** → 粘进它（目标侧 = 选中侧）；
    /// - 其余（没选 / 选文件 / 选多项）→ 镜像到**来源侧的对侧**同层，
    ///   也就是"把这一批对齐到另一侧"。
    ///
    /// 早先这里是照旧栈 `PasteTargetOf` 拿光标行推落点。问题在于光标是随时会被
    /// 移走的半步：用户按 → 看一眼对侧，落点就变了；而光标还可能落在"在目标侧
    /// 并不存在"的占位行上，拿它拼目录会在用户看不见的地方把目录建出来。
    pub(crate) fn paste_clip(&mut self, cx: &mut Context<Self>) {
        if self.clip.is_empty() {
            self.log_op(self.i18n.t(keys::LOG_ALIGN_CLIP_EMPTY).to_string());
            self.show_prompt(PromptRequest::message(
                keys::PROMPT_COPY_NO_SELECTION_TITLE,
                keys::PROMPT_COPY_NO_SELECTION_BODY,
            ), cx);
            return;
        }
        if self.align_window_open(cx) {
            self.log_op(self.i18n.t(keys::LOG_ALIGN_BUSY).to_string());
            return;
        }
        let Some(doc) = self.active_doc() else {
            self.show_prompt(PromptRequest::message(
                keys::PROMPT_NO_TARGET_TITLE,
                keys::PROMPT_NO_TARGET_BODY,
            ), cx);
            return;
        };

        // ---- 落点只看**选中行**，一个字都不读光标 ----
        //
        // 搭档 2026-11-08 两次强调：表格里的文件操作只对选中行有效，光标行是
        // "选中的前奏曲"，是辅助的半步，不构成操作对象。粘贴若拿光标行推落点，
        // 用户"只是把光标挪过去比较着看"，粘贴就会落到一个他没打算的位置——
        // 而粘贴是写盘，这类错是"看起来成功、位置错了"，最难查。
        //
        // 两条规则，覆盖两种真实用途：
        //
        // | 选中的是什么 | 目标侧 | 落点 |
        // | --- | --- | --- |
        // | **恰好一项且是目录** | 选中行所在侧 | `Into(那个目录)`：把剪贴板里的东西搬进它（同侧整理 / 跨侧归位） |
        // | 其余（没选、选了文件、选了多项） | **来源侧的对面** | `Mirror`：与来源同一层，即"对齐到对侧" |
        //
        // 第二条为什么是"对面"而不是"选中侧"：粘贴的对象是**剪贴板**，不是选中行；
        // 用户没指定落点目录时，这个软件的默认语义就是"把这一批对齐到另一侧"。
        // 落到来源侧的同一层等于原地空操作，那样宁可拒绝（下面有一条专门的检查）。
        let (dst_is_left, dest) = {
            let side = doc.sel.action_side();
            let picked: Vec<&crate::table::RowVM> = doc
                .rows
                .iter()
                .filter(|r| doc.sel.side_of(r) == Some(side))
                .collect();
            // 第三条（2026-11-08 补）：**落点不能是正在搬的那棵树的自己**。
            //
            // 用户复制一个文件夹后选中它按粘贴，是最常见的动作。若照"选中一项目录
            // → 粘进它"办，就是 `sub` → `sub/sub` 自嵌套：要么失败，要么在源目录
            // 里造一层同名副本。更糟的是它看起来"成功了"。
            //
            // 所以判据是"这一项在不在待搬的树里"（等于某项，或是某项的子路径）；
            // 在，就当成"没指定落点"，走默认的镜像到对侧。
            let nested_in_clip = |rel: &str| {
                self.clip
                    .items
                    .iter()
                    .any(|i| i.rel == rel || pc_core::dir_prefix_of(&i.rel, rel))
            };
            match picked.as_slice() {
                [one]
                    if one.is_dir
                        && !one.rel_path.is_empty()
                        && !nested_in_clip(&one.rel_path) =>
                {
                    (
                        side == SelSide::Left,
                        align_ops::PasteDest::Into(one.rel_path.clone()),
                    )
                }
                _ => (
                    !self.clip.src_is_left,
                    align_ops::PasteDest::Mirror,
                ),
            }
        };
        let dst_root = if dst_is_left {
            doc.left.clone()
        } else {
            doc.right.clone()
        };

        let args = PasteArgs {
            src_root: self.clip.src_root.clone(),
            dst_root,
            items: self.clip.items.clone(),
            dest,
            dst_is_left,
            is_cut: self.clip.is_cut,
        };
        let plan = align_ops::plan_paste(
            &StandardOpFs::new(),
            &args.src_root,
            &args.dst_root,
            &args.items,
            &args.dest,
            args.is_cut,
        );
        self.open_align_window(Kind::Paste(args), Some(plan), None, cx);
    }

    // ------------------------------------------------------------ P7b-3 删除

    /// 删除选中的项目。**默认进回收站**；位置不支持回收站时先问一句。
    pub(crate) fn delete_selected(&mut self, cx: &mut Context<Self>) {
        if self.align_window_open(cx) {
            self.log_op(self.i18n.t(keys::LOG_ALIGN_BUSY).to_string());
            return;
        }
        let Some(doc) = self.active_doc() else {
            return;
        };
        let side = doc.sel.action_side();
        let (root, other) = if side == SelSide::Left {
            (doc.left.clone(), doc.right.clone())
        } else {
            (doc.right.clone(), doc.left.clone())
        };
        let items: Vec<RowRef> = doc
            .rows
            .iter()
            .filter(|r| doc.sel.side_of(r) == Some(side))
            .map(|r| RowRef {
                rel: r.rel_path.clone(),
                is_dir: r.is_dir,
            })
            .collect();
        if items.is_empty() {
            self.log_op(self.i18n.t(keys::LOG_ALIGN_NO_SELECTION).to_string());
            self.show_prompt(PromptRequest::message(
                keys::PROMPT_COPY_NO_SELECTION_TITLE,
                keys::PROMPT_COPY_NO_SELECTION_BODY,
            ), cx);
            return;
        }

        let fs = StandardOpFs::new();
        let plan = align_ops::plan_delete(&fs, &root, &items);
        // **先探测、后动手**：有条目的位置没有回收站，确认段就要说"会永久删除"。
        // 等删了一半再问，用户已经没有退路了（01-§3）。
        let asks_permanent = items
            .iter()
            .filter(|i| !i.rel.is_empty())
            .any(|i| fs.recycle_available(&join_rel(&root, &i.rel)).is_some());

        let args = DeleteArgs {
            roots: (root.clone(), other),
            root,
            items,
            asks_permanent,
        };
        self.open_align_window(Kind::Delete(args), None, Some(plan), cx);
    }

    // ------------------------------------------------------------ P7b-4 重命名

    /// 重命名选中的那一行（**只改名字**：不改内容、不搬位置、不动对侧）。
    ///
    /// **只认选中行，不认光标行**（搭档 2026-11-08 再次强调）：光标是"选中的
    /// 前奏曲"，是辅助的半步——按回车确认之前，它不构成操作对象。
    /// 所以这里不再有"选中为空就退到光标行"那一档：没有选中就不改名，
    /// 并明确告诉用户"先选中"。文件操作一旦替用户把半步补成一步，
    /// 用户就会遇到"我没选它、它却被改名了"。
    pub(crate) fn rename_selected(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else {
            return;
        };
        let side = doc.sel.action_side();
        let root = if side == SelSide::Left {
            doc.left.clone()
        } else {
            doc.right.clone()
        };
        // 只认**恰好一行**：多选时改名等于"猜用户想留哪个名字"，那是替用户做决定。
        let picked: Vec<&crate::table::RowVM> = doc
            .rows
            .iter()
            .filter(|r| doc.sel.side_of(r) == Some(side))
            .collect();
        let row = match picked.len() {
            1 => picked[0],
            0 => {
                self.log_op(self.i18n.t(keys::LOG_ALIGN_NO_SELECTION).to_string());
                self.show_prompt(PromptRequest::message(
                    keys::PROMPT_COPY_NO_SELECTION_TITLE,
                    keys::PROMPT_COPY_NO_SELECTION_BODY,
                ), cx);
                return;
            }
            _ => {
                self.log_op(self.i18n.t(keys::LOG_ALIGN_RENAME_ONE).to_string());
                self.show_prompt(PromptRequest::message(
                    keys::PROMPT_RENAME_ONE_TITLE,
                    keys::PROMPT_RENAME_ONE_BODY,
                ), cx);
                return;
            }
        };
        let rel = row.rel_path.clone();
        if rel.is_empty() {
            // 比较根那一行不能改名（它不是一个"条目"）。
            return;
        }
        let name = pc_core::name_of(&rel).to_string();
        let is_left = side == SelSide::Left;
        // **行内输入框**：初值就是当前名字，光标落在末尾（用户多半是改后缀）。
        // 复用 `input::TextField`——IME、光标、点哪落哪、横向滚动都在那里调教好了，
        // 这里不再另造一个"能打字的格子"。
        let theme = self.theme;
        let metrics = self.metrics;
        let family = self.content_family.clone();
        // **字号必须与名称列一致**（`table.rs` 用 `Small`）：差半号，编辑一开
        // 那格文字就会变大小，看着像"换了一行字的字体"。
        let size = theme.font_size(pc_core::FontRole::Small);
        let placeholder = name.clone();
        let seed = name.clone();
        // 光标停在**扩展名之前**（不是末尾）：F2 十有八九是改主名，扩展名不动。
        let caret = pc_core::align_ops::stem_chars(&name);
        let field = cx.new(|cx| {
            // `bare`：无边框、无内边距——文字待它原来待的地方，不右移、不撑高。
            let mut f = crate::input::TextField::new(theme, metrics, family, size, None, cx)
                .bare(true)
                .placeholder(placeholder);
            f.set_text_with_caret(seed, caret, cx);
            f
        });
        self.rename_edit = Some(RenameEdit {
            root,
            rel,
            is_left,
            is_dir: row.is_dir,
            name,
            field,
            focus_pending: true,
            had_focus: false,
        });
        cx.notify();
    }

    /// 编辑框的键：**回车 = 提交、`Esc` = 放弃**。
    ///
    /// 排在页面键之前分派（与查找框同层）：输入框聚焦时页面键整类让位，
    /// 但"框自己的收尾键"必须还能用——不然改了名字没有键能确认。
    pub(crate) fn rename_edit_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if self.rename_edit.is_none() {
            return false;
        }
        match ev.keystroke.key.as_str() {
            "enter" => {
                self.commit_rename(cx);
                cx.stop_propagation();
                true
            }
            "escape" => {
                self.cancel_rename(cx);
                cx.stop_propagation();
                true
            }
            _ => false,
        }
    }

    /// 收起编辑框，但**不提交**（`Esc` / 会话切换 / 行集重排时用）。
    pub(crate) fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        if self.rename_edit.take().is_some() {
            cx.notify();
        }
    }

    /// 提交：读一次框里的字，走三条拒线，落盘。
    ///
    /// 没改就直接收（不弹"新名称和原名一样"——用户只是点了一下又走开）。
    pub(crate) fn commit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.rename_edit.take() else {
            return;
        };
        let text = e.field.read(cx).text();
        if text.trim() == e.name {
            cx.notify();
            return;
        }
        self.apply_rename(
            RenameTarget {
                root: e.root,
                rel: e.rel,
                is_dir: e.is_dir,
            },
            &text,
            cx,
        );
        cx.notify();
    }

    /// 每帧检查一次焦点：**刚建出来的那一帧不算失焦，真正走开才算提交**。
    ///
    /// gpui 0.2.2 没有 `on_blur`，所以用"读焦点 + 推到下一帧执行"这条路。
    /// `had_focus` 是必须的：请求焦点与真正拿到之间隔一帧，少了它会立刻提交。
    pub(crate) fn sync_rename_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.rename_edit.as_ref() else {
            return;
        };
        let handle = e.field.read(cx).focus_handle();
        let focused = handle.is_focused(window);

        if e.focus_pending {
            self.rename_edit.as_mut().unwrap().focus_pending = false;
            // 焦点推到下一帧设：render 还没走完，根元素的 `track_focus` 随后
            // 会把焦点拿走（与"驳回后还焦点"同一个坑）。
            cx.defer_in(window, move |this, window, cx| {
                if this.rename_edit.is_some() {
                    window.focus(&handle);
                    cx.notify();
                }
            });
            return;
        }
        if focused {
            if let Some(e) = self.rename_edit.as_mut() {
                e.had_focus = true;
            }
            return;
        }
        if e.had_focus {
            // 真的走开了：提交（与文件管理器一致——点别处等于确认）。
            cx.defer_in(window, |this, _w, cx| this.commit_rename(cx));
        }
    }

    /// 给表格的"哪一格正在编辑"。
    pub(crate) fn inline_edit(&self) -> Option<crate::table::InlineEdit> {
        self.rename_edit.as_ref().map(|e| crate::table::InlineEdit {
            rel: e.rel.clone(),
            is_left: e.is_left,
            field: e.field.clone(),
        })
    }

    /// 提示框提交了名字：走一遍三条拒线，然后落盘。
    ///
    /// 拒线的判据在 core（`plan_rename`），失败原因是**整句**，直接显示不改写。
    pub(crate) fn apply_rename(&mut self, target: RenameTarget, new_name: &str, cx: &mut Context<Self>) {
        let fs = StandardOpFs::new();
        let mut plan = align_ops::plan_rename(&fs, &target.root, &target.rel, target.is_dir, new_name);
        if !plan.ok {
            let why = plan
                .last_error
                .as_ref()
                .map(|m| self.i18n.m(m))
                .unwrap_or_default();
            self.log_op(tf!(
                self.i18n,
                keys::ERR_WITH_REL,
                self.i18n.t(keys::LOG_ALIGN_RENAME_FAILED),
                why
            ));
            // 只有结论：标题就是一句话，原因在附注里。中间那行"原因见下"是
            // 同一件事说两遍（搭档 2026-11-08 点名删掉）。
            self.show_prompt(
                PromptRequest::title_only(keys::PROMPT_RENAME_FAILED_TITLE).with_note(why),
                cx,
            );
            return;
        }
        if align_ops::execute_rename(&fs, &target.root, &mut plan) {
            self.log_op(tf!(
                self.i18n,
                keys::LOG_ALIGN_RENAME_ARROW,
                self.i18n.t(keys::LOG_ALIGN_RENAME_DONE),
                plan.name,
                plan.new_name
            ));
            self.refresh_now(cx);
        } else {
            let why = plan
                .last_error
                .as_ref()
                .map(|m| self.i18n.m(m))
                .unwrap_or_default();
            self.log_op(tf!(
                self.i18n,
                keys::ERR_WITH_REL,
                self.i18n.t(keys::LOG_ALIGN_RENAME_FAILED),
                why
            ));
            self.show_prompt(
                PromptRequest::title_only(keys::PROMPT_RENAME_FAILED_TITLE).with_note(why),
                cx,
            );
        }
        cx.notify();
    }

    // ------------------------------------------------------------ 窗口与收尾

    /// 对齐对话框还开着吗。
    pub(crate) fn align_window_open(&self, cx: &mut Context<Self>) -> bool {
        // 按 `App` 的窗口表判活，不去 update 窗口（理由见 `close_align_window`）。
        self.align_window
            .as_ref()
            .is_some_and(|h| self.window_alive(cx, h))
    }

    /// Esc / 关闭：关掉对齐对话框窗口。
    pub(crate) fn close_align_window(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(handle) = self.align_window.take() else {
            return false;
        };
        // 同 `close_copy_window`：在 Shell 的更新里直接 update 另一个窗口会重入 Shell。
        cx.defer(move |app| {
            let _ = handle.update(app, |_view, window, _cx| window.remove_window());
        });
        true
    }

    fn open_align_window(
        &mut self,
        kind: Kind,
        paste_plan: Option<PasteReport>,
        delete_plan: Option<DeleteReport>,
        cx: &mut Context<Self>,
    ) {
        // 删除的标题与高度跟"问不问永久删除"有关，先取一次。
        let title_key = match &kind {
            Kind::Paste(_) => keys::DLG_PASTE_TITLE_CONFIRM,
            Kind::Delete(a) if a.asks_permanent => keys::DLG_DELETE_TITLE_ASK,
            Kind::Delete(_) => keys::DLG_DELETE_TITLE_CONFIRM,
        };
        let title = self.i18n.t(title_key).to_string();
        let tag = self.i18n.tag().to_string();
        let theme = self.theme;
        let metrics = self.metrics;
        let ui_family = self.ui_family.clone();
        let focus = cx.focus_handle();
        let shell = cx.entity().downgrade();
        // 结果段那个勾选框的初值：与"要不要静默"读同一个配置。
        let hide_results = self.settings().ui.hide_result_dialogs;
        let owner = self.main_hwnd;

        // 开窗先给一个**中性高度**，拿到句柄后立刻换成"按内容算"的那个
        // （`AlignDialogWindow::fit`）。为什么不在这里算：算高要知道"这一屏画哪几块"，
        // 那套判断属于窗口（`headline` / `facts` / `list_lines`），在这里再写一遍就是两份。
        const OPEN_H: f32 = 420.0;
        // 同上：主窗正中，取不到就退回旧常量。
        let (x, y) = pc_platform::window_rect::center_in_owner(
            owner,
            crate::progress::DLG_W,
            OPEN_H,
        )
        .unwrap_or((260.0, 180.0));
        let bounds = WindowBounds::Windowed(Bounds::new(
            point(px(x), px(y)),
            size(px(crate::progress::DLG_W), px(OPEN_H)),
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
                window.focus(&focus);
                // **系统级模态**：owner + 禁用主窗（不是盖一层遮罩）。
                pc_platform::modal::attach(owner, crate::hwnd_of(window));
                let (pack, _) = pc_core::lang::load(&tag, None);
                cx.new(|cx| {
                    AlignDialogWindow::new(
                        kind, paste_plan, delete_plan, hide_results, pack, theme, metrics,
                        ui_family, focus, shell, cx,
                    )
                })
            },
        );
        match opened {
            Ok(handle) => {
                self.align_window = Some(handle.clone());
                // 高度按内容收一次（三项的删除框不该占 560 那么高）。
                // 推到帧末做：在 Shell 的更新里直接 update 另一个窗口会重入 lease。
                let h = handle.clone();
                cx.defer(move |app| {
                    let _ = h.update(app, |view, window, _cx| {
                        window.resize(size(
                            px(crate::progress::DLG_W),
                            px(view.fit()),
                        ));
                    });
                });
                // 诊断：脚本点按钮的窗口期太短，直接替它点「是」。
                if self.diag_align_run {
                    if let Some(h) = self.align_window.clone() {
                        let _ = h.update(cx, |view, w, cx| view.confirm(cx, w));
                    }
                }
            }
            Err(e) => self.log_op(tf!(self.i18n, keys::ERR_DIALOG_OPEN, e)),
        }
    }

    /// 粘贴收尾：写日志 + 重扫；剪贴板按结局清理。
    pub(crate) fn finish_paste(
        &mut self,
        report: PasteReport,
        src_root: &str,
        cx: &mut Context<Self>,
    ) {
        let line = if report.cancelled {
            self.i18n.t(keys::LOG_ALIGN_PASTE_CANCELLED).to_string()
        } else if report.ok {
            self.i18n.t(keys::LOG_ALIGN_PASTE_DONE).to_string()
        } else {
            self.i18n.t(keys::LOG_ALIGN_PASTE_FAILED).to_string()
        };
        self.log_op(tf!(
            self.i18n,
            keys::LOG_WITH_PAREN,
            line,
            crate::align_dialog::paste_summary(&report, &self.i18n)
        ));
        for f in &report.failures {
            self.log_op(format!(
                "  {}",
                tf!(
                    self.i18n,
                    keys::ERR_WITH_REL,
                    crate::progress::abs_line(src_root, &f.rel),
                    self.i18n.m(&f.reason)
                )
            ));
        }
        // 剪切粘完就清剪贴板：源已经不在原处，留着只会让下一次粘贴报一堆"源不存在"。
        // 失败/取消时**不清**——用户多半要重试。
        if self.clip.is_cut && report.ok && !report.cancelled {
            self.clip.clear();
        }
        if report.counts.new > 0 || report.counts.dirs > 0 || report.counts.moved > 0 {
            self.refresh_now(cx);
        }
        // 顺利完成 + 用户勾了「不再提示」→ 关掉结果窗。异常（失败 / 取消 /
        // 剪切源没删干净）走不到这里，照常停在结果段。
        if self.settings().ui.hide_result_dialogs && paste_result_is_clean(&report) {
            self.close_align_window(cx);
            return;
        }
        self.fit_align_window(cx);
        cx.notify();
    }

    /// 结果段只有一两行：把窗口收到内容高度。
    ///
    /// 窗口的 `phase` 已经是 Done（窗口先改阶段、再叫这里），所以 `fit()`
    /// 算出来的是结果段的高度。`resize` 要 `&mut Window`——只有句柄拿得到，
    /// 所以这件事落在 Shell 这边，不在窗口自己的 `finish` 里。
    fn fit_align_window(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = self.align_window.clone() {
            cx.defer(move |app| {
                let _ = h.update(app, |view, window, _cx| {
                    window.resize(size(
                        px(crate::progress::DLG_W),
                        px(view.fit()),
                    ));
                });
            });
        }
    }

    /// 删除收尾：写日志 + 重扫。
    pub(crate) fn finish_delete(
        &mut self,
        report: DeleteReport,
        root: &str,
        cx: &mut Context<Self>,
    ) {
        let cancelled = report.cancelled;
        let line = if cancelled {
            self.i18n.t(keys::LOG_ALIGN_DELETE_CANCELLED).to_string()
        } else if report.ok {
            self.i18n.t(keys::LOG_ALIGN_DELETE_DONE).to_string()
        } else {
            self.i18n.t(keys::LOG_ALIGN_DELETE_FAILED).to_string()
        };
        self.log_op(tf!(
            self.i18n,
            keys::LOG_WITH_PAREN,
            line,
            crate::align_dialog::delete_summary(&report, &self.i18n)
        ));
        for f in &report.failures {
            self.log_op(format!(
                "  {}",
                tf!(
                    self.i18n,
                    keys::ERR_WITH_REL,
                    crate::progress::abs_line(root, &f.rel),
                    self.i18n.m(&f.reason)
                )
            ));
        }
        if report.guarded > 0 {
            self.log_op(format!(
                "  {}",
                tf!(
                    self.i18n,
                    keys::DLG_DELETE_GUARDED_LIST,
                    report.guarded,
                    report.guarded_list.join(self.i18n.t(keys::LIST_SEP_WIDE))
                )
            ));
        }
        if report.recycled + report.purged + report.forced > 0 {
            self.refresh_now(cx);
        }
        // 同上：干净且勾了才静默，异常一律停在结果段。
        if self.settings().ui.hide_result_dialogs && delete_result_is_clean(&report) {
            self.close_align_window(cx);
            return;
        }
        self.fit_align_window(cx);
        cx.notify();
    }
}

/// 这次粘贴的结果"干净"吗 —— 只有干净的才允许被「不再提示」吞掉。
///
/// 干净 = 成功、没取消、没有失败明细、剪切源全删干净（`sources_kept` 非空说明
/// 源没删掉，用户得自己收尾，那必须提示）。
pub(crate) fn paste_result_is_clean(r: &PasteReport) -> bool {
    r.ok && !r.cancelled && r.failures.is_empty() && r.sources_kept.is_empty()
}

/// 这次删除的结果"干净"吗。
///
/// 干净 = 成功、没取消、没有失败明细。`guarded`（根守卫主动跳过）与 `missing`
/// （本来就不在了）都算正常，不拦静默。
pub(crate) fn delete_result_is_clean(r: &DeleteReport) -> bool {
    r.ok && !r.cancelled && r.failed == 0 && r.failures.is_empty()
}
