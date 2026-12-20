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

mod find_ui;
mod key_input;
mod scan;
mod project;
mod refresh;
mod validate;
mod diag;
mod drag_select;
mod doc;
mod rows;
pub(crate) use doc::*;
pub(crate) use rows::*;
pub(crate) use validate::AfterValidate;
pub(crate) use diag::FolderDiag;
pub(crate) use crate::folder::view::row_from;
use pc_core::{FontRole, Role, SessionRecord};
use crate::folder::view::{ConfirmIntent, DblTarget};

use crate::{Shell, Theme};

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
        self.apply_special_mark(&rel, kind, cx);
        cx.notify();
    }

    /// 标一行特别差异（只改树叠层/计数/行集，不读盘、不重扫）；返回是否真标上。
    fn apply_special_mark(
        &mut self,
        rel: &str,
        kind: pc_core::RowKind,
        cx: &mut Context<Self>,
    ) -> bool {
        !self
            .apply_special_marks(vec![(rel.to_string(), kind)], cx)
            .is_empty()
    }

    /// 应用一组特别差异标记（页面入口 → 控制器核心 → 补写翻译后的日志）。
    pub(crate) fn apply_special_marks(
        &mut self,
        keys: Vec<(String, pc_core::RowKind)>,
        cx: &mut Context<Self>,
    ) -> Vec<(String, pc_core::RowKind)> {
        let applied = {
            let Some(doc) = self.active_doc_mut() else {
                return Vec::new();
            };
            let Some((ctrl, mut d)) = doc.drive_split() else {
                return Vec::new();
            };
            ctrl.apply_special_marks(keys, &mut *d.tree, &mut *d.view)
        };
        if !applied.is_empty() {
            let root0 = self
                .active_doc()
                .map(|d| d.path0.clone())
                .unwrap_or_default();
            for (rel, _) in &applied {
                let path = crate::progress::abs_line(&root0, rel);
                let action = self.i18n.t(keys::LOG_EXACT_MARKED_SPECIAL).to_string();
                self.log_folder_entry_at(&path, action);
            }
            cx.notify();
        }
        applied
    }

    /// 精确比较报告回控制器入口（O-07）：
    /// 只应用会话态效果（`changed=false` 不重扫盘）；候选键按当前树再过滤一次。
    pub(crate) fn on_exact_report_for(
        &mut self,
        owner: pc_core::command::SessionId,
        report: crate::folder::ops::OpReport,
        cx: &mut Context<Self>,
    ) {
        // P-01：精确比较窗只回打开它的会话；由该会话控制器过滤候选并应用特别差异。
        self.deliver_exact_report(owner, report, cx);
    }

    /// 精确比较窗口的回传通路（窗口只交 `OpReport`，不持有 Shell 弱引用）。
    pub(crate) fn exact_report_sink(
        &self,
        cx: &mut Context<Self>,
    ) -> crate::folder::ops::ExactReportSink {
        let shell = cx.entity().downgrade();
        let owner = self.session.active();
        std::rc::Rc::new(
            move |report: crate::folder::ops::OpReport, app: &mut gpui::App| {
                let _ = shell.update(app, |sh, cx| sh.on_exact_report_for(owner, report, cx));
            },
        )
    }

    /// 新建一个比较会话并立即进入它的页面。
    pub(crate) fn open_compare(&mut self, kind: ModuleKind, cx: &mut Context<Self>) {
        if kind == ModuleKind::Empty {
            return;
        }
        let (id, change) = self.session.push_session(kind);
        if let Some(change) = change {
            crate::apply_session_change(cx, &change);
        }
        let mut doc = CompareDoc::new(kind);
        // 新建会话的比较/过滤规则从**全局默认**起步（选项窗口「文件夹比较」页）。
        // 不从 `SessionRules::default()` 起步：那只是编译期常量，
        // 用户在选项里调过默认值就该按他的来。
        doc.set_rules(self.default_rules());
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
        self.session.insert_doc(id, doc);
        // 剪贴板引用计数：每开一个文件夹比较页 +1（从 0→1 时建立空剪贴板）。
        if kind == ModuleKind::Folder {
            self.clip.acquire();
        }
        // 进页面就等于离开主页：`viewing_home` 不清掉，新建完还是停在主页上。
        self.session.set_viewing_home(false);
        self.page = crate::Page::Home;
        // 新会话成为活动页：登记它的心跳任务（间隔取会话规则；0 = 不登记）。
        self.heartbeat_sync(cx);
        cx.notify();
    }

    /// 关掉当前活动会话。关掉最后一个自然回主页（栈空 = 主页）。
    ///
    /// **带未保存改动的文本页不许静默关**（T16 的另一半：改动不能凭一个快捷键
    /// 就消失）。闸门在这里，真正的关闭在 `close_session_unguarded`。
    pub(crate) fn close_active_session(&mut self, cx: &mut Context<Self>) {
        if self.session.at_home() {
            return;
        }
        if let Some(path) = self.dirty_text_path(cx) {
            let id = self.session.active();
            match self.diag_save_confirm {
                // 诊断直答：是 = 先存再关（保存异步：写完再关），否 = 不存直接关。
                Some(true) => {
                    let _ = self.save_dirty_text_sides_then(
                        crate::text::shell_state::AfterSave::CloseSession(id),
                        cx,
                    );
                }
                Some(false) => self.close_session_unguarded(id, cx),
                None => {
                    let req = pc_core::prompt::PromptRequest::confirm(
                        keys::TXT_DIRTY_CLOSE_TITLE,
                        keys::TXT_DIRTY_CLOSE_BODY,
                    )
                    .with_note(path);
                    self.prompt_action = Some(crate::PromptAction::CloseDirty(id));
                    self.show_prompt(req, cx);
                }
            }
            return;
        }
        self.close_session_unguarded(self.session.active(), cx);
    }

    /// 关会话（**不**过脏页闸门）。`close_active_session` 与提示回答之后走它。
    pub(crate) fn close_session_unguarded(
        &mut self,
        id: pc_core::command::SessionId,
        cx: &mut Context<Self>,
    ) {
        if self.session.at_home() {
            return;
        }
        let _ = id;
        // **转给 `close_session`，不要自己再写一遍 pop + retain。**
        //
        // 两条路各写一份"关闭"的结果是：一边加了归档、另一边没有，而菜单里
        // 「关闭会话」走的正是这一条——归档功能看着做了，实际永远不触发（踩过）。
        self.close_session(id, cx);
    }

    /// 新建会话的规则起点：全局默认配置 → `SessionRules`。
    ///
    /// 集中一处：新建文档、编辑窗"新建"预填、拖放/命令行进来，三处必须是同一份，
    /// 否则会出现"从菜单新建"和"拖进来"默认值不一样。
    pub(crate) fn default_rules(&self) -> pc_core::SessionRules {
        crate::folder::controller::FolderController::default_rules(self.config.effective())
    }

    /// 当前活动会话的页面数据（可写）。
    pub(crate) fn active_doc_mut(&mut self) -> Option<&mut CompareDoc> {
        self.session.active_doc_mut()
    }

    pub(crate) fn active_doc(&self) -> Option<&CompareDoc> {
        self.session.active_doc()
    }

    /// 按会话身份取页面数据（带会话身份的回调只写目标会话，不动活动页）。
    pub(crate) fn doc_mut_by_id(&mut self, id: pc_core::command::SessionId) -> Option<&mut CompareDoc> {
        self.session.doc_mut(id)
    }

    /// 当前活动文件夹会话的树门面（作业/快照/叠层都从这里读）。
    pub(in crate::folder) fn active_tree(&self) -> Option<&crate::folder::tree::FolderTree> {
        self.active_doc().map(|d| &d.tree)
    }

    pub(in crate::folder) fn active_tree_mut(&mut self) -> Option<&mut crate::folder::tree::FolderTree> {
        self.active_doc_mut().map(|d| &mut d.tree)
    }

    // ---- 视图现场访问（每会话 FolderView；页级不留单槽）
    pub(crate) fn find_query(&self) -> String {
        self.active_doc().map(|d| d.view.find_query.clone()).unwrap_or_default()
    }
    pub(crate) fn set_find_query(&mut self, s: String) {
        if let Some(d) = self.active_doc_mut() {
            d.view.find_query = s;
        }
    }
    pub(crate) fn find_nav_key(&self) -> Option<crate::selection::Key> {
        self.active_doc().and_then(|d| d.view.find_nav.clone())
    }
    pub(crate) fn set_find_nav(&mut self, k: Option<crate::selection::Key>) {
        if let Some(d) = self.active_doc_mut() {
            d.view.find_nav = k;
        }
    }
    pub(crate) fn diff_nav_key(&self) -> Option<crate::selection::Key> {
        self.active_doc().and_then(|d| d.view.diff_nav.clone())
    }
    pub(crate) fn set_diff_nav(&mut self, k: Option<crate::selection::Key>) {
        if let Some(d) = self.active_doc_mut() {
            d.view.diff_nav = k;
        }
    }
    pub(crate) fn find_focus_pending(&self) -> bool {
        self.active_doc().is_some_and(|d| d.view.find_focus_pending)
    }
    pub(crate) fn set_find_focus_pending(&mut self, v: bool) {
        if let Some(d) = self.active_doc_mut() {
            d.view.find_focus_pending = v;
        }
    }
    // ---- 页级每会话宿主访问（P-05：改名输入框实体与焦点两帧状态）
    pub(in crate::folder) fn rename_edit(&self) -> Option<&crate::folder::ops::RenameEdit> {
        self.active_doc().and_then(|d| d.chrome.rename_edit.as_ref())
    }
    pub(in crate::folder) fn rename_edit_mut(&mut self) -> Option<&mut crate::folder::ops::RenameEdit> {
        self.active_doc_mut().and_then(|d| d.chrome.rename_edit.as_mut())
    }
    pub(in crate::folder) fn take_rename_edit(&mut self) -> Option<crate::folder::ops::RenameEdit> {
        self.active_doc_mut().and_then(|d| d.chrome.rename_edit.take())
    }
    pub(in crate::folder) fn set_rename_edit(&mut self, e: Option<crate::folder::ops::RenameEdit>) {
        if let Some(d) = self.active_doc_mut() {
            d.chrome.rename_edit = e;
        }
    }

    /// 行内改名现场摘要（dump 用）：`(相对路径, 是否左侧, 进入编辑时的初值)`。
    /// 只吐标量/克隆值，不把 `RenameEdit` 内部状态交给域外。
    pub(crate) fn rename_edit_info(&self) -> Option<(String, bool, String)> {
        self.rename_edit()
            .map(|e| (e.rel.clone(), e.is_left, e.name.clone()))
    }

    // ---- 页级每会话宿主访问（P-01：滚动/查找框/操作框句柄/浮层现场；主页无会话时为 None）
    pub(in crate::folder) fn chrome(&self) -> Option<&crate::folder::chrome::FolderChrome> {
        self.active_doc().map(|d| &d.chrome)
    }
    pub(in crate::folder) fn chrome_mut(&mut self) -> Option<&mut crate::folder::chrome::FolderChrome> {
        self.active_doc_mut().map(|d| &mut d.chrome)
    }

    // ---- 跨域窄命令（DB-05/06）：app/session 只调这些，不拿 FolderChrome / 字段 ----
    pub(crate) fn mru_flyout(&self) -> Option<(f32, f32, Side)> {
        self.active_doc().and_then(|d| d.mru_flyout())
    }
    pub(crate) fn set_mru_flyout(&mut self, v: Option<(f32, f32, Side)>) {
        if let Some(d) = self.active_doc_mut() {
            d.set_mru_flyout(v);
        }
    }
    pub(crate) fn addr_menu(&self) -> Option<(f32, f32)> {
        self.active_doc().and_then(|d| d.addr_menu())
    }
    pub(crate) fn set_addr_menu(&mut self, v: Option<(f32, f32)>) {
        if let Some(d) = self.active_doc_mut() {
            d.set_addr_menu(v);
        }
    }
    pub(crate) fn filter_flyout_open(&self) -> bool {
        self.active_doc().is_some_and(|d| d.filter_flyout_open())
    }
    pub(crate) fn clear_tip_hover(&mut self) {
        if let Some(d) = self.active_doc_mut() {
            d.clear_tip_hover();
        }
    }
    pub(crate) fn ctx_menu_open(&self) -> bool {
        self.active_doc().is_some_and(|d| d.ctx_menu_open())
    }
    pub(crate) fn take_ctx_menu(&mut self) -> bool {
        self.active_doc_mut().is_some_and(|d| d.take_ctx_menu())
    }

    pub(crate) fn take_pending_restore(&mut self) -> Option<PendingRestore> {
        self.active_doc_mut().and_then(|d| d.view.pending_restore.take())
    }
    pub(crate) fn has_pending_restore(&self) -> bool {
        self.active_doc().is_some_and(|d| d.view.pending_restore.is_some())
    }

    // ---- 树作业只读查询（C-09：状态栏/进度浮层/dump 统一读控制器 `progress()` 快照）
    pub(crate) fn active_progress(&self) -> Option<crate::folder::controller::ProgressSnapshot> {
        let doc = self.active_doc()?;
        doc.folder_controller().map(|c| c.progress(&doc.tree))
    }
    pub(crate) fn scan_busy(&self) -> bool {
        self.active_progress().is_some_and(|p| p.scanning)
    }
    pub(crate) fn scan_dirs(&self) -> u64 {
        self.active_progress().map_or(0, |p| p.dirs)
    }
    pub(crate) fn scan_entries(&self) -> u64 {
        self.active_progress().map_or(0, |p| p.entries)
    }
    pub(crate) fn scan_files(&self) -> u64 {
        self.active_progress().map_or(0, |p| p.files)
    }
    pub(crate) fn scan_bytes(&self) -> u64 {
        self.active_progress().map_or(0, |p| p.bytes)
    }
    pub(crate) fn scan_total_files(&self) -> u64 {
        self.active_progress().map_or(0, |p| p.total_files)
    }
    pub(crate) fn scan_total_bytes(&self) -> u64 {
        self.active_progress().map_or(0, |p| p.total_bytes)
    }
    pub(crate) fn scan_total_dirs(&self) -> u64 {
        self.active_progress().map_or(0, |p| p.total_dirs)
    }
    pub(crate) fn scan_total_entries(&self) -> u64 {
        self.active_progress().map_or(0, |p| p.total_entries)
    }
    pub(crate) fn scan_current(&self) -> Option<String> {
        self.active_progress().and_then(|p| p.current)
    }
    pub(crate) fn verify_busy(&self) -> bool {
        self.active_progress().is_some_and(|p| p.verifying)
    }
    pub(crate) fn verify_done(&self) -> u64 {
        self.active_progress().map_or(0, |p| p.verify_done)
    }
    pub(crate) fn verify_total(&self) -> u64 {
        self.active_progress().map_or(0, |p| p.verify_total)
    }
    pub(crate) fn project_busy(&self) -> bool {
        self.active_progress().is_some_and(|p| p.project_busy)
    }
    pub(crate) fn project_batches(&self) -> usize {
        self.active_progress().map_or(0, |p| p.project_batches)
    }
    pub(crate) fn set_project_batches(&mut self, n: usize) {
        if let Some(t) = self.active_tree_mut() {
            t.project.batches = n;
        }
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
        match doc.folder_controller() {
            Some(c) => c.action_side(&doc.sel),
            None if doc.sel.is_empty() => None,
            None => Some(doc.sel.action_side()),
        }
    }

    /// 判断"此刻能不能按"的现场：把 [`Self::action_side`] 摊成 core 认的几个纯值。
    ///
    /// 三个数量要分开给：`has_selection`（有对象）、`single_selection`（恰好一项，
    /// 重命名要它）、`clip_has_items`（粘贴只看剪贴板，与选中无关）。
    pub(crate) fn command_context(&self) -> pc_core::command::CommandContext {
        // `clip_has_items` 只注入文件夹页命令上下文：主页/文本页不读取、不消费
        // 文件夹专用统一剪贴板（文本页编辑剪贴板走另一条通路）。
        let Some(doc) = self.active_doc() else {
            return pc_core::command::CommandContext::none();
        };
        match doc.folder_controller() {
            Some(c) => c.command_context(&doc.sel, !self.clip.is_empty()),
            None => {
                let n = doc.sel.len();
                match self.action_side() {
                    Some(side) => pc_core::command::CommandContext::selection_of(side.name(), n),
                    None => pc_core::command::CommandContext::none(),
                }
            }
        }
    }

    /// 两侧都就绪时，把这条会话记进自动保存列表（写策略归会话控制器）。
    pub(crate) fn remember_session(&mut self, id: pc_core::command::SessionId, now: i64) {
        self.session.remember_session(id, now);
    }

    /// 活动会话的自动保存记账（委托给 `remember_session`）。
    pub(crate) fn remember_active(&mut self, now: i64) {
        let id = self.session.active();
        self.remember_session(id, now);
    }

    /// 此刻画的是不是比较页。
    ///
    /// **判定只写这一处**：渲染与 dump 都必须给出同一个答案，否则验收脚本说"进来了"
    /// 而屏幕上还是主页，那种分歧最难查。
    pub(crate) fn showing_compare(&self) -> bool {
        self.page == crate::Page::Home
            && !self.session.viewing_home()
            && !self.session.at_home()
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

    /// 展开所有目录（工具栏「展开」/ 菜单「展开所有」`Ctrl+Shift+E`）。
    ///
    /// 只改展开集，行由 `start_projection` 重算——二十万行不能在主线程展平。
    pub(crate) fn expand_all(&mut self, cx: &mut Context<Self>) {
        {
            let Some(doc) = self.active_doc_mut() else {
                return;
            };
            let Some(tree) = doc.tree.snapshot_cloned() else {
                return;
            };
            // M2：展开集判定归视图模型；Shell 只起投影并重绘。
            doc.view_mut().expand_all_dirs(&tree.root);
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
            doc.view_mut().collapse_all_dirs();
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
        {
            let Some(doc) = self.active_doc_mut() else {
                return;
            };
            let Some(row) = doc.view.ctx_row else {
                return;
            };
            let Some(tree) = doc.tree.snapshot_cloned() else {
                return;
            };
            // M2：对象口径（目录=自己、文件=父目录、顶层文件不做）与展开集变更归视图模型。
            if !doc.view_mut().toggle_subtree_at(row, &tree.root, expand) {
                return;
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
        // E6b：新文本页 F7 / Shift+F7 → `ViewManager::f7`（跨页入口在 `text/entry.rs`）。
        if self.text_try_f7(backward, cx) {
            return;
        }
        let step = {
            let Some(doc) = self.active_doc() else {
                return;
            };
            let Some(tree) = doc.tree.snapshot_cloned() else {
                return;
            };
            // M3：差异取数 / 当前落点 / 越界环绕归视图模型（`nav.rs`）。
            doc.diff_step(&tree.root, doc.filter, backward)
        };
        let Some((rel, kind)) = step.hit else {
            let line = self.i18n.t(keys::LOG_NAV_DIFF_NONE).to_string();
            let roots = self.active_folder_roots_label();
            self.log_folder_entry_at(&roots, line);
            cx.notify();
            return;
        };
        let prev = self.diff_nav_key();
        if let Some(key) = self.jump_to_node(&rel, kind, prev, cx) {
            self.set_diff_nav(Some(key));
        }
        // 越界环绕（旧栈 `NavigateSpecialDiff`）：到端点后再按，回另一端并说明一句。
        if step.wrapped {
            let line = self.i18n.t(keys::LOG_NAV_WRAP).to_string();
            let roots = self.active_folder_roots_label();
            self.log_folder_entry_at(&roots, line);
        }
        cx.notify();
    }

    /// 跳到一个节点：展开祖先 → 认回行号 → 置于选中 → 不可见才滚。
    ///
    /// 返回新落点的**行身份**（找不到行就 `None`）。
    pub(crate) fn jump_to_node(
        &mut self,
        rel: &str,
        kind: pc_core::RowKind,
        prev: Option<crate::selection::Key>,
        cx: &mut Context<Self>,
    ) -> Option<crate::selection::Key> {
        let (place, batches) = {
            let doc = self.active_doc_mut()?;
            let tree = doc.tree.snapshot_cloned()?;
            // M3：展开祖先 / 落点行与侧别判定归视图模型；重投影、写回批次、滚动留 Shell。
            doc.view_mut().reveal_path(&tree.root, rel);
            // 折叠着的命中项现在才进行集——**行号必须在展开之后算**。
            let batches = doc.refresh_rows();
            let place = doc.view_mut().place_jump(rel, kind, prev.as_ref())?;
            (place, batches)
        };
        self.set_project_batches(batches);
        // **滚进视野**（04-§5.2 跳转四步的最后一步）。
        self.scroll_row_into_view(place.index);
        cx.notify();
        Some(place.key)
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
        if let Some(ch) = self.chrome() {
            ch.compare_scroll
                .scroll_to_item(index, gpui::ScrollStrategy::Center);
        }
    }

    /// 交换左右显示（`SwapSides` 命令 / 地址栏 ⇄ / `Ctrl+Shift+X`）。
    /// 新文本页只换视觉顺序；文件夹页换路径并重扫目录。
    pub(crate) fn swap_sides(&mut self, cx: &mut Context<Self>) {
        if self.text_try_swap(cx) {
            return;
        }
        // 交换左右（J-11）：正在改的那一格归属与落点都会变，先取消不提交。
        self.cancel_rename(cx);
        if self.dump_mode {
            let fs = self.fs.clone();
            let Some(doc) = self.active_doc_mut() else {
                return;
            };
            // C-09：交换驱动归控制器门面。
            match doc.drive_split() {
                Some((ctrl, mut d)) => ctrl.swap_sides(fs.as_ref(), &mut d),
                None => doc.swap(fs.as_ref()),
            }
            self.remember_active(pc_platform::clock::unix_now());
            let line = self.i18n.t(keys::LOG_OP_SWAP).to_string();
            let roots = self.active_folder_roots_label();
            self.log_folder_entry_at(&roots, line);
            self.start_scan(cx);
            cx.notify();
            return;
        }
        // UI 模式：先交换并清场（不碰盘），路径校验交后台，校验回来重建页面。
        let doc_id = self.session.active();
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        doc.swap_raw();
        self.remember_active(pc_platform::clock::unix_now());
        let line = self.i18n.t(keys::LOG_OP_SWAP).to_string();
        let roots = self.active_folder_roots_label();
        self.log_folder_entry_at(&roots, line);
        self.start_doc_validation(
            doc_id,
            crate::folder::page::AfterValidate::RefreshActive,
            cx,
        );
        cx.notify();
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
        // M1：选中/光标的判定在视图模型；Shell 只负责通知。
        doc.view_mut().click_at(index, sside, ctrl, shift);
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
        let sside = match side {
            Side::Left => crate::selection::SelSide::Left,
            Side::Right => crate::selection::SelSide::Right,
        };
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        // 规则 1/2/3 都在视图模型里（M1）；两条路都通知，与原行为一致。
        doc.view_mut().ctx_hit(index, sside, ctrl, shift);
        cx.notify();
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
        // M1：切侧判定（占位不切 / 无光标先落第一行）归视图模型。
        if doc.view_mut().switch_target_side(side) {
            cx.notify();
        }
    }

    /// 回车：确认光标行（选中它），或对"已选中的目录"改读作展开 / 折叠。
    ///
    /// 两个分支的判据是**这一行在目标侧是否已选中**：
    /// - 未选中 → 按目标侧单选这一行（`click` 会清掉其他选中，正是"确认"的语义）；
    /// - 已选中 + 目录 → 展开 / 折叠（树操作，与点左边的 `±` 同一条命令）；
    /// - 已选中 + 文件 → 什么也不做（再选一次没有意义）。
    pub(crate) fn confirm_cursor_row(&mut self, cx: &mut Context<Self>) {
        let intent = {
            let Some(doc) = self.active_doc_mut() else {
                return;
            };
            // M1：三分支判定归视图模型（未选中→单选、已选中目录→展开意图、已选中文件→无动作）。
            doc.view_mut().confirm_intent()
        };
        match intent {
            ConfirmIntent::Toggle(i) => self.toggle_tree_row(i, cx),
            ConfirmIntent::Select => cx.notify(),
            ConfirmIntent::None => {}
        }
    }

    /// 表格行被**双击**。
    ///
    /// 口径照旧栈 `DoGridDblClick`：**目录行展开/折叠；两侧都是文件就进文本比较**
    /// （判据与右键第一族同一条）。凑不出一对时要**说一句**——
    /// 双击是随手一点，静默失败与"程序没反应"长得一模一样。
    ///
    /// 来源：B @ 963cc32 / 因为双击入口的口径 B 期已定（含"失败要提示"那条）。
    /// 诊断入口的"双击第 n 行"：**行已经在就立刻点**，否则排队等投影。
    ///
    /// 与 `queue_diag_ctx` 一样的两段式：dump 模式下投影可能在开路时就同步落完了，
    /// 那时候 `pending` 永远不会被消费（实测：等 `if last` 那条路，一次都没跑到）。
    pub(crate) fn dbl_click_row(&mut self, index: usize, cx: &mut Context<Self>) {
        // 双击没能开文本页时的那一句：标题说"这是文本比较"，
        // 正文说"要两侧都是文本文件"——用户点的是文件行，得知道差在哪。
        let explain = |this: &mut Self, cx: &mut Context<Self>| {
            this.show_prompt(
                pc_core::PromptRequest::message(keys::CTX_TEXT_COMPARE, keys::CTX_TEXT_WITH_OTHER),
                cx,
            );
        };
        // M5：目录 / 成对 / 凑不出一对的归类归视图模型；开窗、读盘探测、弹提示留 Shell。
        let target = self
            .active_doc()
            .map(|d| d.dbl_click_target(index))
            .unwrap_or(DblTarget::NotPair);
        match target {
            DblTarget::Dir => {
                self.toggle_tree_row(index, cx);
            }
            DblTarget::Pair { rel_path } => {
                let pair = self
                    .active_doc()
                    .map(|d| (d.side_abs(false, &rel_path), d.side_abs(true, &rel_path)));
                let Some((l, r)) = pair else {
                    explain(self, cx);
                    return;
                };
                if !self.text_pair_ok(&l, &r) {
                    explain(self, cx);
                    return;
                }
                self.open_text_pair(l, r, cx);
            }
            DblTarget::NotPair => {
                // 只有一侧有这一项（或缺行 / 一侧是目录）：说清楚为什么没反应。
                explain(self, cx);
            }
        }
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
            self.set_project_batches(batches);
            return;
        }
        let before = self
            .chrome()
            .map(|c| c.compare_scroll.0.borrow().base_handle.offset().y)
            .unwrap_or(px(0.0));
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
        if let Some(ch) = self.chrome() {
            ch.compare_scroll
                .0
                .borrow()
                .base_handle
                .set_offset(point(px(0.0), before));
        }
        cx.notify();
    }

}

#[cfg(test)]
mod tests;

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
