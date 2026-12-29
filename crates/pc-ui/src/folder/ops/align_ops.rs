//! 对齐类在界面侧的那一段（P7b）：剪切 / 复制 / 粘贴 / 删除 / 重命名。
//!
//! **界面不做业务判定**（02-§8.3 铁律 3）：只补缺、不覆盖、回收站不可用要不要问、
//! 剪切的源什么时候删，全在 `pc_core::align_ops`。这里只做四件事：
//!
//! 1. 把**本侧选中的行**变成要搬的条目（目录也算——对齐类是文件管理器的活儿）；
//! 2. 预演放后台（它要枚举整棵子树）；
//! 3. 开一个独立对话框窗口（[`crate::folder::ops::align_dialog`]），三段都在里面；
//! 4. 收尾：写日志 + 重扫表格。
//!
//! 与同步类的边界：**这里不调 `sync_ops` 的任何东西**，反之亦然。共用的只有
//! 地基（`fileops`）与界面公共件（`progress`）。

use gpui::*;
use pc_core::align_ops::{self, DeleteReport, PasteReport};
use pc_core::lang::keys;
use pc_core::prompt::PromptRequest;
use pc_core::CancelToken;
use pc_platform::StandardOpFs;

use crate::folder::ops::align_dialog::AlignDialogWindow;
use crate::folder::ops::align_txn::{
    delete_result_is_clean, paste_result_is_clean, DeleteArgs, Kind, PasteArgs,
};
use crate::folder::ops::intent::{self, OpsIntent, RenameSubmit, RenameTarget};
use crate::folder::ops::preview::{self, DeletePreview, Preview};
use crate::folder::ops::slot::WriteTicket;
use crate::folder::ops::visible_targets::{self, VisibleTargets};
use crate::i18n::tf;
use crate::selection::SelSide;
use crate::Shell;

/// 正在行内改名的那个条目。
///
/// 名字不在提示框里改，而是**就在表格那一格上**改（搭档 2026-11-08 定：
/// "在表格里直接编辑，或者在原位置附加一个编辑框"）。三个键收尾：
/// 回车 = 提交、`Esc` = 放弃、**失去焦点 = 提交**（与文件管理器一致）。
pub(crate) struct RenameEdit {
    pub(in crate::folder) root: String,
    pub(in crate::folder) rel: String,
    pub(in crate::folder) is_left: bool,
    pub(in crate::folder) is_dir: bool,
    /// 原名。用来判"根本没改"——`abc.txt` → ` abc.txt ` 不该走一遍审查流程。
    pub(in crate::folder) name: String,
    pub(in crate::folder) field: Entity<crate::input::TextField>,
    /// 刚建出来、还没拿到焦点。这一帧不能把"没焦点"当成"失焦"（会立刻提交）。
    pub(in crate::folder) focus_pending: bool,
    /// 曾经拿到过焦点。只有它之后失去焦点才算"用户走开了"。
    pub(in crate::folder) had_focus: bool,
}

impl Shell {
    // ------------------------------------------------------------ P7b-1 剪贴板

    /// 剪切 / 复制选中的项目到**内部剪贴板**（零写盘）。
    ///
    /// 目录照样能进（对齐类是文件管理器的活儿）：整棵搬由 `paste_rel` 保证
    /// 目录名留在目标路径里。
    /// 启动恢复后按当前文件夹会话数对齐内部剪贴板引用计数。
    pub(crate) fn set_folder_clip_refs(&mut self, n: usize) {
        self.clip.set_refs(n);
    }

    /// 内部剪贴板快照（`--dump-state` 口径；字段是 dump 契约，不把 `FolderClipSlot` 交给域外）。
    pub(crate) fn dump_folder_clip(&self) -> serde_json::Value {
        serde_json::json!({
            "count": self.clip.len(),
            "cut": self.clip.is_cut(),
            "src": self.clip.src(),
            "src_root": self.clip.src_root(),
            "rels": self.clip.items().iter().map(|i| i.rel.clone()).collect::<Vec<_>>(),
            "is_dir": self.clip.items().iter().map(|i| i.is_dir).collect::<Vec<_>>(),
            // 2026-12-18 新增：活动文件夹比较页计数与剪贴板存活（计数归零即销毁）。
            "refs": self.clip.refs(),
            "alive": self.clip.is_alive(),
        })
    }

    pub(crate) fn clip_selected(&mut self, is_cut: bool, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else {
            return;
        };
        // 「本侧」唯一入口：读**选中行**所在侧（不是光标行）。
        let side = doc.sel.action_side();
        let (path0, path1) = (doc.path0.clone(), doc.path1.clone());
        let root = if side == SelSide::Left {
            path0.clone()
        } else {
            path1.clone()
        };
        // 操作对象由 `visible_targets::resolve` 统一给出：内容全部可见的选中文件夹
        // 整棵作为目录条目；里面有被视图过滤器隐藏的文件时退回逐文件（隐藏文件不跟着搬），
        // 同时带出剪切成功后要清理的空目录候选。
        let VisibleTargets { items, prune_dirs } =
            visible_targets::resolve(
                &doc.rows,
                &doc.sel,
                side,
                doc.tree.root(),
                doc.filter,
            );

        if items.is_empty() {
            let roots = self.folder_roots_label(&path0, &path1);
            let msg = self.i18n.t(keys::LOG_ALIGN_NO_SELECTION).to_string();
            self.log_folder_entry_at(&roots, msg);
            self.show_prompt(PromptRequest::message(
                keys::PROMPT_ALIGN_NO_FILES_TITLE,
                keys::PROMPT_ALIGN_NO_FILES_BODY,
            ), cx);
            return;
        }

        // 归一保留兜底：解析后都是文件，但别让将来改动把冗余子项带进来。
        let items = align_ops::normalize_clip_items(&items);
        let n = items.len();
        let summary = tf!(
            self.i18n,
            keys::LOG_WITH_COUNT,
            self.i18n.t(if is_cut {
                keys::LOG_ALIGN_CUT_READY
            } else {
                keys::LOG_ALIGN_COPY_READY
            }),
            n
        );
        let op = self
            .i18n
            .t(if is_cut {
                keys::LOG_FOLDER_OP_CUT
            } else {
                keys::LOG_FOLDER_OP_COPY
            })
            .to_string();
        // 汇总 + 受影响清单（同一时间戳）：对象列 = 被选条目的绝对路径。
        let mut lines = vec![self.log_folder_entry(&root, &summary)];
        for it in &items {
            let path = crate::progress::abs_line(&root, &it.rel);
            lines.push(self.log_folder_entry(&path, &op));
        }
        let prune_dirs = if is_cut { prune_dirs } else { Vec::new() };
        self.clip.assign_with_prune(items, is_cut, root, side.name(), prune_dirs);
        self.log_folder_lines(lines);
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
            let roots = self.active_folder_roots_label();
            let msg = self.i18n.t(keys::LOG_ALIGN_CLIP_EMPTY).to_string();
            self.log_folder_entry_at(&roots, msg);
            self.show_prompt(PromptRequest::message(
                keys::PROMPT_COPY_NO_SELECTION_TITLE,
                keys::PROMPT_COPY_NO_SELECTION_BODY,
            ), cx);
            return;
        }
        // P-04：三个操作框同一时刻只允许一个（读/写都算）——别的框开着直接拒绝。
        if self.other_op_dialog_alive(cx, crate::app::shell_prompt::OpDialog::Align) {
            let roots = self.active_folder_roots_label();
            let msg = self.i18n.t(keys::LOG_ALIGN_BUSY).to_string();
            self.log_folder_entry_at(&roots, msg);
            return;
        }
        // 唯一写槽（文件操作模块）：被占直接回执 Busy——不预演/不开窗/不碰盘，不排队。
        let ticket = match self.active_write_slot() {
            Some(slot) => match slot.try_enter() {
                Ok(ticket) => Some(ticket),
                Err(_) => {
                    let roots = self.active_folder_roots_label();
                    let msg = self.i18n.t(keys::LOG_ALIGN_BUSY).to_string();
                    self.log_folder_entry_at(&roots, msg);
                    return;
                }
            },
            None => None,
        };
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
        let (dst, dest) = {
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
            // 所以判据是"这一项与待搬的树有没有重叠"：
            // 等于某项、在某个待搬项之下，**或者本身是某个待搬项的祖先目录**。
            // 第三条对应现在的形态：剪贴板存的是展开后的文件（目录不进剪贴板），
            // 复制目录后选中它自己直接粘贴时，选中的正是这些文件的祖先目录——
            // 漏掉它就会被判成「没指定落点」→ `Into(自己)` → 文件落回原位、全部 Blocked。
            let nested_in_clip = |rel: &str| {
                visible_targets::overlaps_clip(rel, self.clip.items())
            };
            match picked.as_slice() {
                [one]
                    if one.is_dir
                        && !one.rel_path.is_empty()
                        && !nested_in_clip(&one.rel_path) =>
                {
                    (
                        side.name(),
                        align_ops::PasteDest::Into(one.rel_path.clone()),
                    )
                }
                // 镜像：落到**来源侧的对侧**（名字只有 0/1，对侧就是 `1 - src`）。
                _ => (1 - self.clip.src(), align_ops::PasteDest::Mirror),
            }
        };
        let dst_root = if dst == 0 {
            doc.path0.clone()
        } else {
            doc.path1.clone()
        };

        let args = PasteArgs {
            src_root: self.clip.src_root().to_string(),
            dst_root,
            items: self.clip.items().to_vec(),
            dest,
            dst,
            is_cut: self.clip.is_cut(),
            prune_dirs: if self.clip.is_cut() {
                self.clip.prune_dirs().to_vec()
            } else {
                Vec::new()
            },
        };
        // 预演统一入口：UI 模式**一律后台**（文件操作全异步）；dump 模式同步保快照终态。
        let cancel = CancelToken::new();
        if self.dump_mode {
            let fs = StandardOpFs::new();
            let pv = preview::preview_paste(&fs, &args, &cancel);
            self.on_paste_preview(pv, args, ticket, cx);
        } else {
            self.pending_async_enter();
            let args_bg = args.clone();
            let cancel_bg = cancel.clone();
            let task = cx.background_executor().spawn(async move {
                let fs = StandardOpFs::new();
                preview::preview_paste(&fs, &args_bg, &cancel_bg)
            });
            cx.spawn(async move |this, cx| {
                let pv = task.await;
                let _ = this.update(cx, |shell: &mut Shell, cx| {
                    shell.on_paste_preview(pv, args, ticket, cx);
                });
            })
            .detach();
        }
    }

    /// 粘贴预演回来（同步小操作 / 后台大操作同一出口）。
    fn on_paste_preview(
        &mut self,
        pv: Preview<PasteReport>,
        args: PasteArgs,
        ticket: Option<WriteTicket>,
        cx: &mut Context<Self>,
    ) {
        self.pending_async_leave();
        match pv {
            Preview::Ready(plan) => {
                self.open_align_window(Kind::Paste(args), Some(plan), None, ticket, cx)
            }
            // 取消：不弹窗、不写盘；ticket 在本函数返回时释放（写槽复位）。
            Preview::Cancelled => {}
        }
    }

    // ------------------------------------------------------------ P7b-3 删除

    /// 删除选中的项目。**默认进回收站**；位置不支持回收站时先问一句。
    pub(crate) fn delete_selected(&mut self, cx: &mut Context<Self>) {
        // P-04：三个操作框同一时刻只允许一个（读/写都算）——别的框开着直接拒绝。
        if self.other_op_dialog_alive(cx, crate::app::shell_prompt::OpDialog::Align) {
            let roots = self.active_folder_roots_label();
            let msg = self.i18n.t(keys::LOG_ALIGN_BUSY).to_string();
            self.log_folder_entry_at(&roots, msg);
            return;
        }
        // 唯一写槽（同复制/粘贴）：被占直接回执 Busy——不预演/不开窗/不碰盘，不排队。
        let ticket = match self.active_write_slot() {
            Some(slot) => match slot.try_enter() {
                Ok(ticket) => Some(ticket),
                Err(_) => {
                    let roots = self.active_folder_roots_label();
                    let msg = self.i18n.t(keys::LOG_ALIGN_BUSY).to_string();
                    self.log_folder_entry_at(&roots, msg);
                    return;
                }
            },
            None => None,
        };
        let Some(doc) = self.active_doc() else {
            return;
        };
        let side = doc.sel.action_side();
        let (root, other) = if side == SelSide::Left {
            (doc.path0.clone(), doc.path1.clone())
        } else {
            (doc.path1.clone(), doc.path0.clone())
        };
        let VisibleTargets { items, prune_dirs } =
            visible_targets::resolve(
                &doc.rows,
                &doc.sel,
                side,
                doc.tree.root(),
                doc.filter,
            );
        if items.is_empty() {
            let roots = self.folder_roots_label(&doc.path0, &doc.path1);
            let msg = self.i18n.t(keys::LOG_ALIGN_NO_SELECTION).to_string();
            self.log_folder_entry_at(&roots, msg);
            self.show_prompt(PromptRequest::message(
                keys::PROMPT_ALIGN_NO_FILES_TITLE,
                keys::PROMPT_ALIGN_NO_FILES_BODY,
            ), cx);
            return;
        }

        let delete_mode = pc_core::align_ops::DeleteMode::from_config(
            &self.settings().file_ops.delete_mode,
        );
        let args = DeleteArgs {
            roots: (root.clone(), other),
            root,
            items,
            prune_dirs,
            mode: delete_mode,
            asks_permanent: false,
            has_unavailable: false,
        };
        // 预演统一入口：量体量 + 回收站预判都在预演里完成；UI 模式一律后台（dump 同步）。
        let cancel = CancelToken::new();
        if self.dump_mode {
            let fs = StandardOpFs::new();
            let pv = preview::preview_delete(&fs, &args, &cancel);
            self.on_delete_preview(pv, args, ticket, cx);
        } else {
            self.pending_async_enter();
            let args_bg = args.clone();
            let cancel_bg = cancel.clone();
            let task = cx.background_executor().spawn(async move {
                let fs = StandardOpFs::new();
                preview::preview_delete(&fs, &args_bg, &cancel_bg)
            });
            cx.spawn(async move |this, cx| {
                let pv = task.await;
                let _ = this.update(cx, |shell: &mut Shell, cx| {
                    shell.on_delete_preview(pv, args, ticket, cx);
                });
            })
            .detach();
        }
    }

    /// 删除预演回来（同步小操作 / 后台大操作同一出口）。
    fn on_delete_preview(
        &mut self,
        pv: Preview<DeletePreview>,
        mut args: DeleteArgs,
        ticket: Option<WriteTicket>,
        cx: &mut Context<Self>,
    ) {
        self.pending_async_leave();
        match pv {
            Preview::Ready(DeletePreview {
                plan,
                asks_permanent,
                has_unavailable,
            }) => {
                args.asks_permanent = asks_permanent;
                args.has_unavailable = has_unavailable;
                self.open_align_window(Kind::Delete(args), None, Some(plan), ticket, cx)
            }
            Preview::Cancelled => {}
        }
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
            doc.path0.clone()
        } else {
            doc.path1.clone()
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
                let roots = self.folder_roots_label(&doc.path0, &doc.path1);
                let msg = self.i18n.t(keys::LOG_ALIGN_NO_SELECTION).to_string();
                self.log_folder_entry_at(&roots, msg);
                self.show_prompt(PromptRequest::message(
                    keys::PROMPT_COPY_NO_SELECTION_TITLE,
                    keys::PROMPT_COPY_NO_SELECTION_BODY,
                ), cx);
                return;
            }
            _ => {
                let roots = self.folder_roots_label(&doc.path0, &doc.path1);
                let msg = self.i18n.t(keys::LOG_ALIGN_RENAME_ONE).to_string();
                self.log_folder_entry_at(&roots, msg);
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
        let row_kind = row.row_kind;
        let row_is_dir = row.is_dir;
        let is_left = side == SelSide::Left;
        if let Some(doc) = self.active_doc_mut() {
            doc.view.inline_rename = Some(crate::folder::view::InlineRename::new(
                &rel,
                row_kind,
                if is_left { 0 } else { 1 },
                row_is_dir,
                &name,
            ));
        }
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
        let (sel_a, sel_b) = Self::rename_initial_selection(&name);
        // 光标停在**扩展名之前**（不是末尾）：F2 十有八九是改主名，扩展名不动。
        let caret = pc_core::align_ops::stem_chars(&name);
        let field = cx.new(|cx| {
            // `bare`：无边框、无内边距——文字待它原来待的地方，不右移、不撑高。
            let mut f = crate::input::TextField::new(theme, metrics, family, size, None, cx)
                .bare(true)
                .placeholder(placeholder)
                .select_all_end(Some(Self::rename_select_all_end));
            f.set_text_with_caret(seed, caret, cx);
            // F2 开框即选中主名（资源管理器习惯）：直接打字替换主名，Ctrl+C 复制的就是主名；
            // 无扩展名的文件/目录选整名。扩展名留着不动，改完回车即替换。
            f.select_range(sel_a, sel_b, cx);
            f
        });
        self.set_rename_edit(Some(RenameEdit {
            root,
            rel,
            is_left,
            is_dir: row_is_dir,
            name,
            field,
            focus_pending: true,
            had_focus: false,
        }));
        cx.notify();
    }

    /// 行内改名开框时的初始选区（字符下标 `(start, end)`）：主名部分；
    /// 没有扩展名（含目录）选整名。`stem_chars` 与插入光标用的是同一把尺。
    fn rename_initial_selection(name: &str) -> (usize, usize) {
        (0, Self::rename_select_all_end(name))
    }

    /// 行内改名框 `Ctrl+A` 的全选终点：整个名字文本（不含扩展名）；
    /// 无扩展名 / 目录则选全名。与 [`Self::rename_initial_selection`] 同口径。
    fn rename_select_all_end(name: &str) -> usize {
        let n = name.chars().count();
        pc_core::align_ops::stem_chars(name).unwrap_or(n).min(n)
    }

    /// 编辑框的键：**回车 = 提交、`Esc` = 放弃**。
    ///
    /// 排在页面键之前分派（与查找框同层）：输入框聚焦时页面键整类让位，
    /// 但"框自己的收尾键"必须还能用——不然改了名字没有键能确认。
    pub(crate) fn rename_edit_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if self.rename_edit().is_none() {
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
        let had = self.take_rename_edit().is_some();
        if had {
            self.close_ctx_menu();
        }
        if let Some(doc) = self.active_doc_mut() {
            doc.view.inline_rename = None;
        }
        if had {
            cx.notify();
        }
    }

    /// 提交：读一次框里的字，走三条拒线，落盘。
    ///
    /// 没改就直接收（不弹"新名称和原名一样"——用户只是点了一下又走开）。
    pub(crate) fn commit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.take_rename_edit() else {
            return;
        };
        self.close_ctx_menu();
        if let Some(doc) = self.active_doc_mut() {
            doc.view.inline_rename = None;
        }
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
        let Some(e) = self.rename_edit() else {
            return;
        };
        let handle = e.field.read(cx).focus_handle();
        let focused = handle.is_focused(window);

        if e.focus_pending {
            if let Some(e) = self.rename_edit_mut() {
                e.focus_pending = false;
            }
            // 焦点推到下一帧设：render 还没走完，根元素的 `track_focus` 随后
            // 会把焦点拿走（与"驳回后还焦点"同一个坑）。
            cx.defer_in(window, move |this, window, cx| {
                if this.rename_edit().is_some() {
                    window.focus(&handle);
                    cx.notify();
                }
            });
            return;
        }
        if focused {
            if let Some(e) = self.rename_edit_mut() {
                e.had_focus = true;
            }
            return;
        }
        if e.had_focus {
            // 真的走开了：提交（与文件管理器一致——点别处等于确认）。
            cx.defer_in(window, |this, _w, cx| this.commit_rename(cx));
        }
    }

    /// 配置生效后的样式分发（文件夹壳层侧）：刷新行内改名框。
    ///
    /// 会话文档名下的地址栏/查找框/操作对话框由 `CompareDoc::apply_style` 自己管；
    /// 行内改名框挂在 `Shell` 上（不属于某个会话文档），所以由这里转交。
    pub(crate) fn restyle_folder_shell(
        &mut self,
        style: &crate::ViewStyle,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = self.rename_edit().map(|e| e.field.clone()) else {
            return;
        };
        let theme = style.theme;
        let metrics = style.metrics;
        let family = style.content_family.clone();
        let small = theme.font_size(pc_core::FontRole::Small);
        field.update(cx, |f, cx| {
            f.set_style(theme, metrics, family, small);
            cx.notify();
        });
    }

    /// 给表格的"哪一格正在编辑"。
    pub(crate) fn inline_edit(&self) -> Option<crate::table::InlineEdit> {
        self.rename_edit().map(|e| crate::table::InlineEdit {
            rel: e.rel.clone(),
            is_left: e.is_left,
            field: e.field.clone(),
        })
    }

    /// 提示框提交了名字：走一遍三条拒线，然后落盘。
    ///
    /// 拒线的判据在 core（`plan_rename`），失败原因是**整句**，直接显示不改写。
    pub(crate) fn apply_rename(&mut self, target: RenameTarget, new_name: &str, cx: &mut Context<Self>) {
        if self.dump_mode {
            return self.apply_rename_sync(target, new_name, cx);
        }
        // 日志对象列要用原路径（target 随后移进意图）；所属会话先记下（后台完成时不串活动页）。
        let log_root = target.root.clone();
        let owner = self.session.active();
        let intent = OpsIntent::Rename {
            target,
            new_name: new_name.to_string(),
        };
        // 预演（三条拒线核对）+ 执行改名全在后台线程（都走 `StandardOpFs`），主线程只装回报告。
        self.pending_async_enter();
        let task = cx.background_executor().spawn(async move {
            let fs = StandardOpFs::new();
            let cancel = CancelToken::new();
            intent::submit_rename(&fs, &intent, &cancel)
        });
        cx.spawn(async move |this, cx| {
            let submit = task.await;
            let _ = this.update(cx, |shell, cx| {
                shell.finish_rename(owner, log_root, submit, cx);
            });
        })
        .detach();
    }

    /// 同步重命名（dump 模式/诊断同步路径）。
    fn apply_rename_sync(&mut self, target: RenameTarget, new_name: &str, cx: &mut Context<Self>) {
        let fs = StandardOpFs::new();
        let cancel = CancelToken::new();
        let log_root = target.root.clone();
        let intent = OpsIntent::Rename {
            target,
            new_name: new_name.to_string(),
        };
        let submit = intent::submit_rename(&fs, &intent, &cancel);
        let owner = self.session.active();
        self.finish_rename(owner, log_root, submit, cx);
    }

    /// 后台改名完成：按原口径写日志 / 交报告 / 失败提示（主线程）。
    fn finish_rename(
        &mut self,
        owner: pc_core::command::SessionId,
        log_root: String,
        submit: RenameSubmit,
        cx: &mut Context<Self>,
    ) {
        self.pending_async_leave();
        match submit {
            RenameSubmit::Cancelled => {}
            RenameSubmit::Done { plan, report } => {
                let old_path = crate::progress::abs_line(&log_root, &plan.rel);
                let new_path = crate::progress::abs_line(&log_root, &plan.new_rel);
                let obj = format!("{old_path} → {new_path}");
                let action = self.i18n.t(keys::LOG_FOLDER_OP_RENAME).to_string();
                let lines = vec![self.log_folder_entry(&obj, &action)];
                // 改名成功 = 一步撤销：记下原名与新名，撤销就是改回去。
                let undo = pc_core::file_undo::UndoRecord::rename(
                    log_root.clone(),
                    plan.rel.clone(),
                    plan.new_rel.clone(),
                );
                self.deliver_op_report(owner, report.with_undo(Some(undo)), lines, cx);
            }
            RenameSubmit::Failed { plan, report } => {
                let why = plan
                    .last_error
                    .as_ref()
                    .map(|m| self.i18n.m(m))
                    .unwrap_or_default();
                let old_path = crate::progress::abs_line(&log_root, &plan.rel);
                let action = tf!(
                    self.i18n,
                    keys::LOG_WITH_DASH,
                    self.i18n.t(keys::LOG_ALIGN_RENAME_FAILED),
                    why.clone()
                );
                let lines = vec![self.log_folder_entry(&old_path, &action)];
                // 失败同样交结构化报告（changed=false，不重扫）；再给用户提示原因。
                self.deliver_op_report(owner, report, lines, cx);
                self.show_prompt(
                    PromptRequest::title_only(keys::PROMPT_RENAME_FAILED_TITLE).with_note(why),
                    cx,
                );
            }
        }
        cx.notify();
    }

    // ------------------------------------------------------------ 窗口与收尾

    /// Esc / 关闭：关掉对齐对话框窗口。
    pub(crate) fn close_align_window(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(handle) = self.chrome_mut().and_then(|c| c.windows.align.take()) else {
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
        ticket: Option<WriteTicket>,
        cx: &mut Context<Self>,
    ) {
        // P-04：预演回调在后台跑，开窗前再查一次模态互斥（入口那次查的是预演开始时）。
        if self.other_op_dialog_alive(cx, crate::app::shell_prompt::OpDialog::Align) {
            let roots = self.active_folder_roots_label();
            let msg = self.i18n.t(keys::LOG_ALIGN_BUSY).to_string();
            self.log_folder_entry_at(&roots, msg);
            return;
        }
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

        let owner_session = self.session.active();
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
                        ui_family, focus, shell, owner_session, ticket, cx,
                    )
                })
            },
        );
        match opened {
            Ok(handle) => {
                if let Some(ch) = self.chrome_mut() {
                    ch.windows.align = Some(handle.clone());
                }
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
                if self.folder_diag.diag_align_run {
                    if let Some(h) = self.chrome().and_then(|c| c.windows.align.clone()) {
                        if self.dump_mode {
                            // dump 模式：同一帧同步跑完再写快照，判据不必赌后台线程（J-16）。
                            // 结果交回本层落盘：我们正在 Shell 更新里，窗口内不能回调 shell.update。
                            let done = h
                                .update(cx, |view, _w, cx| view.confirm_sync(cx))
                                .ok()
                                .flatten();
                            if let Some((result, root, dst_root, planned)) = done {
                                match result {
                                    crate::folder::ops::align_txn::AlignResult::Paste(r) => {
                                        self.finish_paste(
                                            owner_session, r, &root, &dst_root, &planned, cx,
                                        );
                                    }
                                    crate::folder::ops::align_txn::AlignResult::Delete(r) => {
                                        self.finish_delete(owner_session, r, &root, &planned, cx);
                                    }
                                }
                            }
                        } else {
                            let _ = h.update(cx, |view, w, cx| view.confirm(cx, w));
                        }
                    }
                }
            }
            Err(e) => {
                let roots = self.active_folder_roots_label();
                let msg = tf!(self.i18n, keys::ERR_DIALOG_OPEN, e);
                self.log_folder_entry_at(&roots, msg);
            }
        }
    }

    /// 粘贴收尾：写日志 + 重扫；剪贴板按结局清理。
    pub(crate) fn finish_paste(
        &mut self,
        owner: pc_core::command::SessionId,
        report: PasteReport,
        src_root: &str,
        dst_root: &str,
        planned: &[String],
        cx: &mut Context<Self>,
    ) {
        let line = if report.cancelled {
            self.i18n.t(keys::LOG_ALIGN_PASTE_CANCELLED).to_string()
        } else if report.ok {
            self.i18n.t(keys::LOG_ALIGN_PASTE_DONE).to_string()
        } else {
            self.i18n.t(keys::LOG_ALIGN_PASTE_FAILED).to_string()
        };
        let mut lines: Vec<String> = Vec::new();
        // 汇总行：对象 = 粘贴落点根；操作方式 = 粘贴结果 + 统计。
        let text = tf!(
            self.i18n,
            keys::LOG_WITH_PAREN,
            line,
            crate::folder::ops::align_dialog::paste_summary(&report, &self.i18n)
        );
        lines.push(self.log_folder_entry(dst_root, &text));
        // 批量操作：汇总之后逐条列受影响的文件（落点绝对路径）。
        if report.ok && !report.cancelled {
            let op = self.i18n.t(keys::LOG_FOLDER_OP_PASTE).to_string();
            for rel in planned {
                let path = crate::progress::abs_line(dst_root, rel);
                lines.push(self.log_folder_entry(&path, &op));
            }
        }
        let fail_label = self.i18n.t(keys::LOG_ALIGN_PASTE_FAILED).to_string();
        for f in &report.failures {
            let path = crate::progress::abs_line(src_root, &f.rel);
            let action = tf!(
                self.i18n,
                keys::LOG_WITH_DASH,
                fail_label,
                self.i18n.m(&f.reason)
            );
            lines.push(self.log_folder_entry(&path, &action));
        }
        // 剪切粘完就清剪贴板：源已经不在原处，留着只会让下一次粘贴报一堆"源不存在"。
        // 失败/取消时**不清**——用户多半要重试。
        if self.clip.is_cut() && report.ok && !report.cancelled {
            self.clip.clear();
        }
        let undo = paste_undo_record(&report, src_root, dst_root);
        self.deliver_op_report(
            owner,
            crate::folder::ops::OpReport::from_paste(&report).with_undo(undo),
            lines,
            cx,
        );
        // 顺利完成 + 用户勾了「不再提示」→ 关掉结果窗。异常（失败 / 取消 /
        // 剪切源没删干净）走不到这里，照常停在结果段。
        if self.settings().ui.hide_result_dialogs && paste_result_is_clean(&report) {
            self.close_align_window_of(owner, cx);
            return;
        }
        self.fit_align_window_of(owner, cx);
        cx.notify();
    }

    /// 结果段只有一两行：把窗口收到内容高度。
    ///
    /// 窗口的 `phase` 已经是 Done（窗口先改阶段、再叫这里），所以 `fit()`
    /// 算出来的是结果段的高度。`resize` 要 `&mut Window`——只有句柄拿得到，
    /// 所以这件事落在 Shell 这边，不在窗口自己的 `finish` 里。
    /// 指定会话的对齐窗句柄（不一定活动）。
    pub(crate) fn align_handle_of(
        &self,
        session: pc_core::command::SessionId,
    ) -> Option<WindowHandle<AlignDialogWindow>> {
        self.session.doc(session).and_then(|d| d.chrome.windows.align.clone())
    }

    /// 关掉指定会话的对齐窗（P-01：回调只动所属会话的句柄）。
    pub(crate) fn close_align_window_of(
        &mut self,
        session: pc_core::command::SessionId,
        cx: &mut Context<Self>,
    ) -> bool {
        let handle = if self.session.active() == session {
            self.chrome_mut().and_then(|c| c.windows.align.take())
        } else {
            self.doc_mut_by_id(session)
                .and_then(|d| d.chrome.windows.align.take())
        };
        let Some(handle) = handle else {
            return false;
        };
        cx.defer(move |app| {
            let _ = handle.update(app, |_view, window, _cx| window.remove_window());
        });
        true
    }

    fn fit_align_window_of(&mut self, session: pc_core::command::SessionId, cx: &mut Context<Self>) {
        if let Some(h) = self.align_handle_of(session) {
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
        owner: pc_core::command::SessionId,
        report: DeleteReport,
        root: &str,
        planned: &[String],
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
        let mut lines: Vec<String> = Vec::new();
        // 汇总行：对象 = 被删一侧根；操作方式 = 删除结果 + 统计。
        let text = tf!(
            self.i18n,
            keys::LOG_WITH_PAREN,
            line,
            crate::folder::ops::align_dialog::delete_summary(&report, &self.i18n)
        );
        lines.push(self.log_folder_entry(root, &text));
        // 批量操作：汇总之后逐条列受影响项（跳过本来就不存在 / 根守卫 / 失败的项）。
        if !cancelled {
            let op = self.i18n.t(keys::LOG_FOLDER_OP_DELETE).to_string();
            let skipped: std::collections::HashSet<&str> = report
                .failures
                .iter()
                .map(|f| f.rel.as_str())
                .chain(report.guarded_list.iter().map(String::as_str))
                .collect();
            for rel in planned {
                if skipped.contains(rel.as_str()) {
                    continue;
                }
                let path = crate::progress::abs_line(root, rel);
                lines.push(self.log_folder_entry(&path, &op));
            }
        }
        let fail_label = self.i18n.t(keys::LOG_ALIGN_DELETE_FAILED).to_string();
        for f in &report.failures {
            let path = crate::progress::abs_line(root, &f.rel);
            let action = tf!(
                self.i18n,
                keys::LOG_WITH_DASH,
                fail_label,
                self.i18n.m(&f.reason)
            );
            lines.push(self.log_folder_entry(&path, &action));
        }
        if report.guarded > 0 {
            let action = tf!(
                self.i18n,
                keys::DLG_DELETE_GUARDED_LIST,
                report.guarded,
                report.guarded_list.join(self.i18n.t(keys::LIST_SEP_WIDE))
            );
            lines.push(self.log_folder_entry(root, &action));
        }
        let undo = delete_undo_record(&report, root);
        self.deliver_op_report(
            owner,
            crate::folder::ops::OpReport::from_delete(&report).with_undo(undo),
            lines,
            cx,
        );
        // 同上：干净且勾了才静默，异常一律停在结果段。
        if self.settings().ui.hide_result_dialogs && delete_result_is_clean(&report) {
            self.close_align_window_of(owner, cx);
            return;
        }
        self.fit_align_window_of(owner, cx);
        cx.notify();
    }
}

/// 粘贴成功后的「一步撤销」候选（只在干净成功时给）。
///
/// - 剪切：同卷是改名搬家（`moved_items`）→ 移回；跨卷是复制后删源（`created_files`）
///   → 搬回原处再删副本。
/// - 复制：删掉新建的文件与目录（`created_*`）。
/// - 任何覆盖（执行期竞态）或失败/取消 → `None`（整批不可撤销，并作废上一步）。
fn paste_undo_record(
    report: &pc_core::align_ops::PasteReport,
    src_root: &str,
    dst_root: &str,
) -> Option<pc_core::file_undo::UndoRecord> {
    let clean = report.ok
        && !report.cancelled
        && report.failures.is_empty()
        && report.overwrote_files.is_empty();
    if !clean {
        return None;
    }
    let has_created = !report.created_files.is_empty() || !report.created_dirs.is_empty();
    if report.cut && !report.moved_items.is_empty() {
        if has_created {
            // 同一批里既有改名搬家又有复制（正常不会同批出现）：宁可不给撤销。
            return None;
        }
        Some(pc_core::file_undo::UndoRecord::move_items(
            src_root,
            dst_root,
            report.moved_items.clone(),
        ))
    } else if has_created {
        Some(pc_core::file_undo::UndoRecord::copy_new(
            src_root,
            dst_root,
            report.created_files.clone(),
            report.created_dirs.clone(),
            report.cut,
        ))
    } else {
        None
    }
}

/// 删除成功后的「一步撤销」候选：**整批都进了回收站且有凭据**才给。
///
/// 有一项是永久删除/强删（`purged` / `forced`）或没拿到凭据 → 整批不可撤销
/// （混合批次整批不给撤销，D123）。
fn delete_undo_record(
    report: &pc_core::align_ops::DeleteReport,
    root: &str,
) -> Option<pc_core::file_undo::UndoRecord> {
    let clean = report.ok
        && !report.cancelled
        && report.failures.is_empty()
        && report.recycled > 0
        && report.purged == 0
        && report.forced == 0
        && report.receipts.len() == report.recycled;
    if !clean {
        return None;
    }
    Some(pc_core::file_undo::UndoRecord::delete(
        root,
        report.receipts.clone(),
    ))
}

#[cfg(test)]
mod tests {
    use super::Shell;

    /// F2 行内改名初选：有扩展名只选主名（扩展名留给用户不动），无扩展名/目录选整名。
    #[test]
    fn rename_initial_selection_covers_stem_only() {
        assert_eq!(Shell::rename_initial_selection("a.txt"), (0, 1));
        assert_eq!(Shell::rename_initial_selection("report.2026.txt"), (0, 11));
        assert_eq!(Shell::rename_initial_selection("Makefile"), (0, 8));
        assert_eq!(Shell::rename_initial_selection("folder"), (0, 6));
        assert_eq!(Shell::rename_initial_selection(".gitignore"), (0, 10));
        assert_eq!(Shell::rename_initial_selection("中文.txt"), (0, 2), "按字符不按字节");
    }

    #[test]
    fn paste_undo_record_classifies_copy_cut_and_rejects_overwrite() {
        use super::paste_undo_record;
        use pc_core::fileops::{CreatedDir, CreatedFile, MovedItem};
        let f = || CreatedFile {
            src_rel: "a.txt".into(),
            dst_rel: "a.txt".into(),
            size: 3,
            mtime: 1,
        };
        let mut r = pc_core::PasteReport { ok: true, ..Default::default() };
        r.created_files = vec![f()];
        assert_eq!(paste_undo_record(&r, "L", "R").unwrap().kind(), "copy_new");

        let mut m = pc_core::PasteReport { ok: true, cut: true, ..Default::default() };
        m.moved_items = vec![MovedItem { src_rel: "a.txt".into(), dst_rel: "a.txt".into(), is_dir: false }];
        assert_eq!(paste_undo_record(&m, "L", "R").unwrap().kind(), "move");

        let mut c = pc_core::PasteReport { ok: true, cut: true, ..Default::default() };
        c.created_files = vec![f()];
        assert_eq!(paste_undo_record(&c, "L", "R").unwrap().kind(), "move_back");

        let mut d = pc_core::PasteReport { ok: true, ..Default::default() };
        d.created_dirs = vec![CreatedDir { src_rel: "sub".into(), dst_rel: "sub".into() }];
        assert!(paste_undo_record(&d, "L", "R").is_some());

        let mut ow = r.clone();
        ow.overwrote_files.push("a.txt".into());
        assert!(paste_undo_record(&ow, "L", "R").is_none());
        let mut bad = r.clone();
        bad.ok = false;
        assert!(paste_undo_record(&bad, "L", "R").is_none());
        let mut cancel = r.clone();
        cancel.cancelled = true;
        assert!(paste_undo_record(&cancel, "L", "R").is_none());
        let empty = pc_core::PasteReport { ok: true, ..Default::default() };
        assert!(paste_undo_record(&empty, "L", "R").is_none());
    }

    #[test]
    fn delete_undo_record_requires_all_recycled_with_receipts() {
        use super::delete_undo_record;
        use pc_core::fileops::RecycleReceipt;
        let rcpt = |n: &str| RecycleReceipt {
            rel: n.into(),
            original: format!("L/{n}"),
            info: format!("i-{n}"),
            data: format!("r-{n}"),
        };
        let mut d = pc_core::DeleteReport {
            ok: true,
            recycled: 2,
            receipts: vec![rcpt("a"), rcpt("b")],
            ..Default::default()
        };
        assert_eq!(delete_undo_record(&d, "L").unwrap().kind(), "recycle");

        let mut purged = d.clone();
        purged.purged = 1;
        assert!(delete_undo_record(&purged, "L").is_none(), "含永久删除 → 整批不可撤销");
        let mut forced = d.clone();
        forced.forced = 1;
        assert!(delete_undo_record(&forced, "L").is_none());
        let mut no_receipt = d.clone();
        no_receipt.receipts.pop();
        assert!(delete_undo_record(&no_receipt, "L").is_none(), "缺凭据就不给撤销");
        let mut bad = d.clone();
        bad.ok = false;
        assert!(delete_undo_record(&bad, "L").is_none());
        let mut cancel = d.clone();
        cancel.cancelled = true;
        assert!(delete_undo_record(&cancel, "L").is_none());
        let empty = pc_core::DeleteReport::default();
        assert!(delete_undo_record(&empty, "L").is_none());
        d.recycled = 0;
        d.receipts.clear();
        assert!(delete_undo_record(&d, "L").is_none());
    }
}
