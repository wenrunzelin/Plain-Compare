//! 会话编辑窗口（模态）。
//!
//! ## 它是什么
//!
//! 点「新建文件夹比较 / 文本比较」先弹这个窗口：**先把两侧选清楚，再开比较页**。
//! 旧栈 `SessionEditForm.ExecuteNew` 就是这条路——先编辑、再打开。
//!
//! 为什么不在主窗里直接进比较页：那等于"新建 = 立刻开一条空会话"，
//! 用户看到的是一张打不开的页面。会话是**被创建出来的东西**，创建动作该有自己的确认点。
//!
//! ## 为什么必须模态
//!
//! 两个编辑窗同时开、编辑同一条会话，就是两个工作副本各改一半——后确定的覆盖先确定的。
//! 模态由系统做（`pc_platform::modal`：owner + `EnableWindow(FALSE)`）。
//!
//! ## 三页（`04-界面与交互设计.md` §11.3）
//!
//! | 页 | 内容 | 谁用 |
//! |---|---|---|
//! | 规范 | 名称 / 左右路径 / 描述 | 两种会话都有 |
//! | 比较 | 级别、时间容差、CRC 阈值、排序大小写、校验缓存、定时间隔 | 文件夹（文本页等 D2） |
//! | 过滤 | 四个通配符串 + 两个系统排除开关 | 仅文件夹 |
//!
//! 每一栏的口径与反例来自旧栈实机对照，逐条写在下面（"为什么是这样"），
//! 不引用外部文档——对外仓库里不该出现内部路径。
//!
//! ## 输入怎么做
//!
//! gpui 0.2.2 没有输入控件，这里自己收键：点单元格进编辑态，`edit_key` / `number_key`
//! 决定"这一下按的是什么"（纯函数，能单测）。**中文要等 IME（M6）**——
//! 现在名称、描述、通配符只能打 ASCII；自动名（左路径最后一段）本身可以是中文。
//! 路径仍然只靠「浏览…」选：手打路径收益低，拼错一个字符就是一条打不开的会话。

use std::sync::Arc;

use gpui::*;

use pc_core::command::ModuleKind;
use pc_core::integration::FileSystem;
use std::cell::Cell;

use pc_core::lang::{keys, LangPack};
use pc_core::DumpState;
use pc_core::{FontRole, Role, SessionRules};

use crate::compare::{CompareDoc, PathProblem, SessionDraft, Side};
use crate::i18n::I18n;

/// 「每行最多字符数」那一格的步长。
///
/// 步长 10 覆盖常见值（60 / 80 / 100 / 120）；到「自动（0）」只要往下按几次，
/// 从 0 往上一格就是 10——比"每按一次动 1"要少按十倍。
const WRAP_STEP: u32 = 10;
use crate::{edit_key, number_key, EditAction};
use crate::{Metrics, Shell, TextField, Theme};
use crate::foundation::form::{chip_button, check_item, field_label, radio_item, step_button, text_cell};

mod filter;
mod render;

/// 编辑窗的三页。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditPage {
    Spec,
    Compare,
    Filter,
}

/// 「追加一条过滤规则」的两种口径。
///
/// 文件行给两个按钮，是因为这两件事在**判定上不是一回事**：
/// `*.txt` 比名字（任意层级都算），`D:\Tools\a.txt` 比路径（只算这一条），
/// 见 `pc_core::filter`。一个按钮没法表达用户的意图。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AddMode {
    /// 只取文件名（含扩展名）：粘进完整路径时也只留最后一段。
    Name,
    /// 整条保留：路径就是路径。
    Path,
}

/// 正在编辑哪一格。
///
/// 文本格与数字格分开：数字格只收数字（`number_key`），文本格走 `edit_key`。
/// 没有这个区分，用户能在一块"秒数"里打出字母。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Tolerance,
    Crc,
    // 文本会话的「超大文件阈值」本版固定 128 MB、只读展示，不再是一个可编辑的格。
}

impl Field {
    fn numeric(self) -> bool {
        // 全都走数字键；留着这个方法是因为"哪些格走数字键"是要显式说清的规矩。
        matches!(self, Field::Tolerance | Field::Crc)
    }
}

/// 编辑窗标题：按类型取（文本比较 / 文件夹比较）。
pub(crate) fn title_for(kind: ModuleKind, i18n: &I18n) -> String {
    i18n.t(if kind == ModuleKind::Text {
        keys::CMP_TITLE_TEXT
    } else {
        keys::CMP_TITLE_FOLDER
    })
    .to_string()
}

pub(crate) use super::{EditTarget, Prefill};

// ---------- 文案键 ----------
//
// 集中一处而不是散在调用点：漏翻译时 `t()` 会回落成键名，一处对不上只用搜一处。

const KEY_ERR_NAME: &str = "cmp.err.name";
const KEY_ERR_LEFT: &str = "cmp.err.left";
const KEY_ERR_RIGHT: &str = "cmp.err.right";
const KEY_ERR_PATHS: &str = "cmp.err.paths";
const KEY_ERR_NUMBER: &str = "cmp.err.number";

pub struct SessionEditWindow {
    kind: ModuleKind,
    doc: CompareDoc,
    fs: Arc<dyn FileSystem>,
    i18n: I18n,
    theme: Theme,
    metrics: Metrics,
    ui_family: SharedString,
    content_family: SharedString,
    content_size: f32,
    focus_handle: FocusHandle,
    /// 主窗。确定之后把结果递回去（**必须走 `cx.defer`**，否则重入）。
    shell: WeakEntity<Shell>,
    /// 这个窗在干什么（新建 / 编辑已有 / 另存为）。
    target: EditTarget,
    page: EditPage,
    /// 规范页的两个文本字段（工作副本：点确定才交回去）。
    ///
    /// **文本一律走 [`TextField`]**：它接的是平台的 IME 通路（探针 R0-③ 验过的那条），
    /// 中文/emoji 都能输入。自己按 `key_char` 收键只能收 ASCII——
    /// 会话名、过滤通配符里都有中文，那条路走不通。
    name: Entity<TextField>,
    description: Entity<TextField>,
    /// 过滤页四条规则的"追加"输入框（条目列表本身从 `rules` 里解析出来，
    /// 不做第二份数据——两份就一定会出现"列表删了、字符串还在"）。
    add_input: [Entity<TextField>; 4],
    /// 鼠标停在哪一条上（`(第几条规则, 第几个条目)`），用来显示删除按钮。
    hover_entry: Option<(usize, usize)>,
    /// 比较 / 过滤两页的规则（工作副本；数值项在这里，文本项在实体里）。
    rules: SessionRules,
    /// 正在编辑哪一格 + 草稿。**不直接改值**：回车才提交，Esc 丢弃。
    editing: Option<Field>,
    buf: String,
    /// 底部一行提示（校验失败）。
    notice: Option<&'static str>,
    /// 上一帧渲染时读到的名字/描述（只给 dump 用，见 `dump_state`）。
    shown_name: String,
    shown_desc: String,
    /// 正文的滚动位置。**过滤页条目一多，内容就超过窗口高度**
    /// （实测三条条目就把底部两个勾选和提示挤出可视区）。
    body_scroll: ScrollHandle,
    /// 上一帧看到的"还能滚多少"。布局变了就补一帧——
    /// 否则第一帧 `max_offset` 还是 0，滚动条被算成"没有溢出"，再也不出现。
    body_max_off: Cell<f32>,
    /// 正文滚动条的拖动状态（与树上那条、输入框那条各是各的）。
    body_bar_drag: std::rc::Rc<crate::scroll::DragState>,
    /// 系统文件对话框（浏览…）正在开着：防连点（与地址栏 `picker_busy` 同一口径）。
    picker_busy: bool,
}

impl SessionEditWindow {
    /// 主题 / 密度 / 字体变更后由会话域转交新样式：窗体字段与全部输入框一起换。
    ///
    /// 输入框是独立 `TextField` 实体，各自拿着建窗时那份样式拷贝。
    pub(crate) fn set_style(
        &mut self,
        style: &crate::ViewStyle,
        cx: &mut Context<Self>,
    ) {
        self.theme = style.theme;
        self.metrics = style.metrics;
        self.ui_family = style.ui_family.clone();
        self.content_family = style.content_family.clone();
        self.content_size = style.content_size;
        let theme = style.theme;
        let metrics = style.metrics;
        let ui_family = style.ui_family.clone();
        let small = theme.font_size(FontRole::Small);
        for field in [
            &self.name,
            &self.description,
            &self.add_input[0],
            &self.add_input[1],
            &self.add_input[2],
            &self.add_input[3],
        ] {
            let family = ui_family.clone();
            field.update(cx, |f, cx| {
                f.set_style(theme, metrics, family, small);
                cx.notify();
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        kind: ModuleKind,
        fs: Arc<dyn FileSystem>,
        pack: LangPack,
        theme: Theme,
        metrics: Metrics,
        ui_family: SharedString,
        content_family: SharedString,
        content_size: f32,
        focus_handle: FocusHandle,
        shell: WeakEntity<Shell>,
        cx: &mut Context<Self>,
    ) -> Self {
        let small = theme.font_size(FontRole::Small);
        // 先克隆一份给闭包：`ui_family` 等下要整个搬进结构体。
        let family = ui_family.clone();
        let make = |cx: &mut Context<Self>| {
            crate::text_field(theme, metrics, family.clone(), small, None, cx)
        };
        Self {
            kind,
            doc: CompareDoc::new(kind),
            fs,
            i18n: I18n::new(pack),
            theme,
            metrics,
            ui_family,
            content_family,
            content_size,
            focus_handle,
            shell,
            target: EditTarget::New,
            page: EditPage::Spec,
            name: make(cx),
            // 描述是多行：三行高，回车换行（旧栈就是 memo）。
            description: {
                let f = make(cx);
                f.update(cx, |f, _| f.multiline_flag(3));
                f
            },
            add_input: [make(cx), make(cx), make(cx), make(cx)],
            hover_entry: None,
            rules: SessionRules::default(),
            editing: None,
            buf: String::new(),
            notice: None,
            shown_name: String::new(),
            shown_desc: String::new(),
            body_scroll: ScrollHandle::new(),
            // -1 而不是 0：第一帧 `max_offset` 就是 0，用 0 起头会"看起来没变"。
            body_max_off: Cell::new(-1.0),
            body_bar_drag: crate::scroll::DragState::shared(),
            picker_busy: false,
        }
    }

    /// 复用已开的编辑窗：**连类型一起换掉**，然后按需预填。
    ///
    /// 为什么不能只 `activate_window()`：编辑窗是单例，开着"文件夹比较"窗时
    /// 用户点一条**文本**会话的「编辑」，原来会把这个文件夹窗提到前面——
    /// 类型不对、标题不对、「浏览…」还按目录选。用户看到的就是"点错了窗口"。
    pub fn reset_to(
        &mut self,
        kind: ModuleKind,
        prefill: Option<Prefill>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.kind = kind;
        self.doc = CompareDoc::new(kind);
        // 一律回「规范」页：换类型后原来那一页可能不存在（文本没有过滤页）。
        self.page = EditPage::Spec;
        self.editing = None;
        self.buf.clear();
        self.notice = None;
        match prefill {
            Some(p) => {
                self.target = p.target;
                self.set_name(&p.name, cx);
                self.description.update(cx, |f, cx| f.set_text(p.description, cx));
                self.rules = p.rules.normalize();
                self.sync_rule_fields(cx);
                // 只设路径清场（不碰盘）；is_dir/文本探针校验放后台（`probing` 挡住未校验就允许确定）。
                if !p.left.is_empty() {
                    self.doc.set_side_raw(Side::Left, &p.left);
                }
                if !p.right.is_empty() {
                    self.doc.set_side_raw(Side::Right, &p.right);
                }
                if !p.left.is_empty() || !p.right.is_empty() {
                    self.refresh_validation(cx);
                }
            }
            None => {
                self.target = EditTarget::New;
                self.set_name("", cx);
                self.description.update(cx, |f, cx| f.set_text("", cx));
                // 新建：规则从出厂默认开始（快照式继承的第一步）。
                self.rules = SessionRules::default();
                self.sync_rule_fields(cx);
            }
        }
        window.set_window_title(&title_for(kind, &self.i18n));
    }

    fn ready(&self) -> bool {
        self.doc.loaded()
    }

    fn set_name(&mut self, name: &str, cx: &mut Context<Self>) {
        let name = name.to_string();
        self.name.update(cx, |f, cx| f.set_text(name, cx));
    }

    fn name_text(&self, cx: &App) -> String {
        self.name.read(cx).text()
    }

    /// 清空四条规则的追加输入框（重置窗口时用；条目本身在 `rules` 里）。
    fn sync_rule_fields(&mut self, cx: &mut Context<Self>) {
        for i in 0..4 {
            self.add_input[i].update(cx, |f, cx| f.set_text("", cx));
        }
        self.hover_entry = None;
    }

    /// 四条规则的条目（从 `;` 分隔的字符串解析出来）。
    ///
    /// **不另存一份列表**：两份就一定会有"列表删了、字符串还在"这类错位，
    /// 落盘时写的是字符串，界面又照列表画——两边不一致时根本看不出哪边对。
    fn entries(&self, which: usize) -> Vec<String> {
        let raw = match which {
            0 => &self.rules.include_files,
            1 => &self.rules.exclude_files,
            2 => &self.rules.include_folders,
            _ => &self.rules.exclude_folders,
        };
        raw.split(';')
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect()
    }

    fn set_entries(&mut self, which: usize, items: Vec<String>) {
        let joined = items.join(";");
        match which {
            0 => self.rules.include_files = joined,
            1 => self.rules.exclude_files = joined,
            2 => self.rules.include_folders = joined,
            _ => self.rules.exclude_folders = joined,
        }
    }

    fn add_entry(&mut self, which: usize, raw: &str, mode: AddMode, cx: &mut Context<Self>) {
        let item = match mode {
            AddMode::Path => raw.trim().to_string(),
            // 「文件名」按钮：粘进来一条完整路径时**只留最后一段**。
            // 不这么做，两个按钮的行为就一样了——用户点哪个都一样，
            // 那还不如只放一个（他点名前会以为会去掉目录）。
            AddMode::Name => raw
                .trim()
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or_default()
                .trim()
                .to_string(),
        };
        if item.is_empty() {
            return;
        }
        let mut items = self.entries(which);
        if !items.iter().any(|x| x.eq_ignore_ascii_case(&item)) {
            items.push(item);
            self.set_entries(which, items);
        }
        self.add_input[which].update(cx, |f, cx| f.set_text("", cx));
        cx.notify();
    }

    fn remove_entry(&mut self, which: usize, index: usize, cx: &mut Context<Self>) {
        let mut items = self.entries(which);
        if index < items.len() {
            items.remove(index);
            self.set_entries(which, items);
            self.hover_entry = None;
            cx.notify();
        }
    }

    /// 新建时名称跟左侧路径走：**左路径的最后一段**（不带路径）。
    ///
    /// 只在用户还没自己填过的时候跟：填过就不再动它，
    /// 否则改个路径会把用户起的名字吃掉。
    fn sync_auto_name(&mut self, cx: &mut Context<Self>) {
        if self.target != EditTarget::New {
            return;
        }
        if self.name_text(cx).trim().is_empty() {
            let auto = crate::compare::auto_name(&self.doc.path0(), &self.doc.path1());
            self.set_name(&auto, cx);
        }
    }

    /// 选一侧。`owner` 是**本窗口**的句柄：传 0 的话对话框会跑到别的窗口后面去。
    ///
    /// 系统对话框**不能在 gpui 的更新闭包里同步弹**（同地址栏 `address.rs` 的教训）：
    /// 模态对话框的嵌套消息循环会在当前 `App` 借用还没结束时继续分派事件/定时任务，
    /// 重入 `borrow_mut` → `RefCell already borrowed` panic，穿过 Win32 回调直接终止进程。
    /// 所以丢到后台线程弹，结果回来后在前台更新闭包里再改状态。
    fn pick(&mut self, side: Side, owner: isize, cx: &mut Context<Self>) {
        if self.picker_busy {
            return;
        }
        let kind = self.kind;
        self.picker_busy = true;
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    if kind == ModuleKind::Text {
                        pc_platform::picker::pick_file(owner)
                    } else {
                        pc_platform::picker::pick_folder(owner)
                    }
                })
                .await;
            let _ = this.update(cx, |win, cx| {
                win.picker_busy = false;
                if let Some(path) = picked {
                    win.doc.set_side_raw(side, &path);
                    win.sync_auto_name(cx);
                    win.refresh_validation(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 交换左右：**只换路径，名字不跟着变**（旧栈 `DoSwap` 同口径）。校验走后台。
    fn swap(&mut self, cx: &mut Context<Self>) {
        let (l, r) = (self.doc.path0().clone(), self.doc.path1().clone());
        self.doc.set_side_raw(Side::Left, &r);
        self.doc.set_side_raw(Side::Right, &l);
        self.refresh_validation(cx);
    }

    /// 后台校验两侧路径（is_dir/文本探针）；回来装回问题与单文件标记（代次防过期）。
    fn refresh_validation(&mut self, cx: &mut Context<Self>) {
        let kind = self.doc.kind();
        let left = self.doc.path0().clone();
        let right = self.doc.path1().clone();
        let probe = self.doc.text_probe();
        let validate_gen = self.doc.bump_validate_gen();
        self.doc.set_probing(true);
        let fs = self.fs.clone();
        let task = cx.background_executor().spawn(async move {
            CompareDoc::compute_validation(fs.as_ref(), kind, &left, &right, probe)
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |win, cx| {
                if win.doc.validate_gen() != validate_gen {
                    return;
                }
                win.doc.apply_validation(res.0, res.1, res.2);
                win.sync_auto_name(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// 提交正在编辑的那一格。返回是否成功（数字非法 → false，值保持不动）。
    fn commit_field(&mut self) -> bool {
        let Some(field) = self.editing.take() else {
            return true;
        };
        let draft = self.buf.trim().to_string();
        if draft.is_empty() {
            // 清空 = 放弃这次改动，不算失败（用户清空再回车，意思就是"算了"）。
            return true;
        }
        match field {
            Field::Tolerance => match draft.parse::<u32>() {
                Ok(v) if v <= 86_400 => self.rules.tolerance_sec = v,
                _ => {
                    self.notice = Some(KEY_ERR_NUMBER);
                    return false;
                }
            },
            Field::Crc => match draft.parse::<u32>() {
                Ok(v) if (1..=1_000_000).contains(&v) => self.rules.crc_sample_mb = v,
                _ => {
                    self.notice = Some(KEY_ERR_NUMBER);
                    return false;
                }
            },
        }
        self.notice = None;
        true
    }

    /// 数值格的草稿初值。文本格不需要它——那时值在 `TextField` 自己身上。
    fn value_of(&self, field: Field) -> String {
        match field {
            Field::Tolerance => self.rules.tolerance_sec.to_string(),
            Field::Crc => self.rules.crc_sample_mb.to_string(),
        }
    }

    /// 确定。三种去向（对齐旧栈 `ActNewFolderSession`）：
    /// - 打开：只进历史（自动保存组）并打开；
    /// - 保存并打开：进用户保存组并打开；
    /// - 保存：只进用户保存组，不打开。
    ///
    /// 编辑已有会话时三个按钮都走"更新记录"，区别只在要不要打开。
    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>, save_to_user: bool, open: bool) {
        // 正在编辑的那一格先提交：用户打完字直接点按钮，期待的是"按新值来"。
        if self.editing.is_some() && !self.commit_field() {
            cx.notify();
            return;
        }
        if !self.ready() {
            // 两侧没就绪：说清楚缺什么，别默默什么都不做。
            self.notice = Some(if self.doc.path0().trim().is_empty() {
                KEY_ERR_LEFT
            } else if self.doc.path1().trim().is_empty() {
                KEY_ERR_RIGHT
            } else {
                KEY_ERR_PATHS
            });
            self.page = EditPage::Spec;
            cx.notify();
            return;
        }
        if self.name_text(cx).trim().is_empty() {
            // 名称可以空着进来（自动名会补），但到了提交这一步必须有一个。
            self.sync_auto_name(cx);
            if self.name_text(cx).trim().is_empty() {
                self.notice = Some(KEY_ERR_NAME);
                self.page = EditPage::Spec;
                cx.notify();
                return;
            }
        }
        let draft = SessionDraft {
            kind: self.kind,
            name: self.name_text(cx),
            left: self.doc.path0().clone(),
            right: self.doc.path1().clone(),
            description: self.description.read(cx).text(),
            rules: self.rules.clone(),
        };
        let target = self.target;
        let shell = self.shell.clone();
        // 推到下一帧：我们正跑在自己的 update 里，就地让主窗开会话会重入。
        // 窗口只发**一次最终意图**（`CommitEditor`），落库/打开/收尾全由会话控制器做。
        cx.defer(move |cx| {
            shell
                .update(cx, |shell, cx| {
                    shell.dispatch_session_intent(
                        super::SessionIntent::CommitEditor {
                            target,
                            draft,
                            save_to_user,
                            open,
                        },
                        cx,
                    );
                })
                .ok();
        });
        window.remove_window();
    }
}

impl DumpState for SessionEditWindow {
    /// 编辑窗的快照：**只报能验证的事实**——类型、这次在干什么、两侧、规则、还能不能提交。
    /// 编辑窗是模态的，脚本点不到里面的按钮，这几个字段是它唯一能被断言的地方。
    fn dump_state(&self) -> serde_json::Value {
        serde_json::json!({
            "kind": self.kind.key(),
            "target": match self.target {
                EditTarget::New => "new",
                EditTarget::Existing(..) => "existing",
                EditTarget::SaveAs => "save_as",
            },
            // 文本在实体里，`dump_state` 拿不到 `cx`：报**上一帧渲染时读到的值**
            // （下一帧就一致了）。要精确值请看落盘后的 `state.json`。
            "name": self.shown_name,
            "description": self.shown_desc,
            "left": self.doc.path0(),
            "right": self.doc.path1(),
            "left_problem": self.doc.problem0().map(|p| p.tag()),
            "right_problem": self.doc.problem1().map(|p| p.tag()),
            "ready": self.ready(),
            "page": match self.page {
                EditPage::Spec => "spec",
                EditPage::Compare => "compare",
                EditPage::Filter => "filter",
            },
            // 规则：编辑窗里改的就是这几样，"改了有没有生效"全靠它断言。
            "rules": {
                "compare_level": self.rules.compare_level,
                "tolerance_sec": self.rules.tolerance_sec,
                "crc_sample_mb": self.rules.crc_sample_mb,
                "case_sensitive_sort": self.rules.case_sensitive_sort,
                "auto_refresh_sec": self.rules.auto_refresh_sec,
                "include_files": self.rules.include_files,
                "exclude_files": self.rules.exclude_files,
                "include_folders": self.rules.include_folders,
                "exclude_folders": self.rules.exclude_folders,
                "exclude_system_files": self.rules.exclude_system_files,
                "exclude_system_folders": self.rules.exclude_system_folders,
                // 文本会话那一套（编码/阈值/对齐/行内/三项忽略）：
                // 文本窗口的判据全靠这一段，不靠截图认字。
                "text": self.rules.text,
            },
        })
    }
}

// ---------- 小控件 ----------

/// 左对齐的字段名，固定宽让右侧控件成一条竖线。
/// 一行：`左/右` + 路径 +（问题）+ [浏览…]。
fn side_row(
    this: &SessionEditWindow,
    side: Side,
    on_browse: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let theme = this.theme;
    let small = theme.font_size(FontRole::Small);
    let gap = this.metrics.gap.value();

    let (label_key, path, problem) = match side {
        Side::Left => (keys::HOME_LEFT, this.doc.path0().clone(), this.doc.problem0()),
        Side::Right => (keys::HOME_RIGHT, this.doc.path1().clone(), this.doc.problem1()),
    };
    let shown = if path.is_empty() {
        this.i18n.t(keys::CMP_NO_PATH).to_string()
    } else {
        path.clone()
    };
    let (color, note) = match problem {
        None => (Role::TextPrimary, None),
        Some(PathProblem::Empty) => (Role::TextDisabled, None),
        Some(p) => (Role::Danger, Some(this.i18n.t(p.key(this.kind)).to_string())),
    };

    let mut line = div()
        .w_full()
        .min_w(px(0.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(gap))
        .child(field_label(
            this.i18n.t(label_key).to_string(),
            theme,
            small,
            small * 11.0,
        ))
        .child(
            div()
                .flex_1()
                // 长路径不许把整行撑破：`flex_1` 不配 `min_w(0)` 时最小宽度
                // 是内容宽度，一个长路径会把「浏览…」挤出窗口、把整列布局带歪
                //（2026-12-18 搭档实报：选完文件布局塌了，调窗口宽度才恢复）。
                .min_w(px(0.0))
                .truncate()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .bg(rgb(theme.color(Role::SurfaceAlt)))
                .font_family(this.content_family.clone())
                .text_size(px(this.content_size))
                .text_color(rgb(theme.color(color)))
                .child(shown),
        );
    if let Some(note) = note {
        line = line.child(
            div()
                .flex_none()
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::Danger)))
                .child(note),
        );
    }
    line.child(
        div()
            .flex_none()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(rgb(theme.color(Role::SurfaceAlt)))
            .border_1()
            .border_color(rgb(theme.color(Role::Border)))
            .text_size(px(small))
            .text_color(rgb(theme.color(Role::Accent)))
            .child(this.i18n.t(keys::CMP_BROWSE).to_string())
            .on_mouse_down(MouseButton::Left, on_browse),
    )
    .into_any_element()
}

impl Focusable for SessionEditWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}
