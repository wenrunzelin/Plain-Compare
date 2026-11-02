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
//! | 比较 | 级别、时间容差、CRC 阈值、排序大小写、定时刷新 + 档位 | 文件夹（文本页等 D2） |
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

use std::rc::Rc;

use gpui::*;

use pc_core::command::ModuleKind;
use pc_core::integration::FileSystem;
use std::cell::Cell;

use pc_core::lang::{keys, LangPack};
use pc_core::DumpState;
use pc_core::{FontRole, Role, SessionRules};

use crate::compare::{CompareDoc, PathProblem, SessionDraft, Side};
use crate::i18n::I18n;
use crate::{edit_key, number_key, EditAction};
use crate::{Metrics, Shell, TextField, Theme};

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
    /// 文本会话的「超大文件阈值（MB）」。取值范围 1..=硬线，见 `TextRules::clamp_huge`。
    Huge,
}

impl Field {
    fn numeric(self) -> bool {
        // 全都走数字键；留着这个方法是因为"哪些格走数字键"是要显式说清的规矩。
        matches!(self, Field::Tolerance | Field::Crc | Field::Huge)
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

/// 这个编辑窗在干什么。
///
/// 三种去向差别在**提交时写哪儿**，不在界面：新建=建一条、编辑已有=改那一条、
/// 另存为=**新增一条副本**（名字加序号，原会话不动）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditTarget {
    New,
    Existing(bool, usize),
    SaveAs,
}

/// 开窗时带进来的东西：一条会话的完整内容（含它自己的规则）。
///
/// 新建时是 `None`；编辑/另存为时来自那条记录——**规则必须一起带**，
/// 否则界面上显示的是出厂默认，用户一点「保存」就把自己的规则冲掉了。
#[derive(Debug, Clone)]
pub(crate) struct Prefill {
    pub name: String,
    pub left: String,
    pub right: String,
    pub description: String,
    pub rules: SessionRules,
    pub target: EditTarget,
}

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
    fs: Rc<dyn FileSystem>,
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
}

impl SessionEditWindow {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        kind: ModuleKind,
        fs: Rc<dyn FileSystem>,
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
                let fs = self.fs.clone();
                if !p.left.is_empty() {
                    self.doc.set_side(fs.as_ref(), Side::Left, &p.left);
                }
                if !p.right.is_empty() {
                    self.doc.set_side(fs.as_ref(), Side::Right, &p.right);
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
            let auto = crate::compare::auto_name(&self.doc.left, &self.doc.right);
            self.set_name(&auto, cx);
        }
    }

    /// 选一侧。`owner` 是**本窗口**的句柄：传 0 的话对话框会跑到别的窗口后面去。
    fn pick(&mut self, side: Side, owner: isize, cx: &mut Context<Self>) {
        let picked = if self.kind == ModuleKind::Text {
            pc_platform::picker::pick_file(owner)
        } else {
            pc_platform::picker::pick_folder(owner)
        };
        if let Some(path) = picked {
            self.doc.set_side(self.fs.as_ref(), side, &path);
            self.sync_auto_name(cx);
        }
    }

    /// 交换左右：**只换路径，名字不跟着变**（旧栈 `DoSwap` 同口径）。
    fn swap(&mut self) {
        let (l, r) = (self.doc.left.clone(), self.doc.right.clone());
        self.doc.set_side(self.fs.as_ref(), Side::Left, &r);
        self.doc.set_side(self.fs.as_ref(), Side::Right, &l);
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
            // 阈值**夹取而不是报错**：20 是程序硬线（超过一律按超大文件处理），
            // 用户打 100 的意图是"尽量大"，回一句"不合法"只会让他反复试。
            // 旧栈的 `TSpinEdit` 也是这么做的（MaxValue 到顶就不动）。
            Field::Huge => match draft.parse::<u32>() {
                Ok(v) => self.rules.text.huge_file_mb = pc_core::TextRules::clamp_huge(v),
                Err(_) => {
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
            Field::Huge => self.rules.text.huge_file_mb.to_string(),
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
            self.notice = Some(if self.doc.left.trim().is_empty() {
                KEY_ERR_LEFT
            } else if self.doc.right.trim().is_empty() {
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
            left: self.doc.left.clone(),
            right: self.doc.right.clone(),
            description: self.description.read(cx).text(),
            rules: self.rules.clone(),
        };
        let target = self.target;
        let shell = self.shell.clone();
        // 推到下一帧：我们正跑在自己的 update 里，就地让主窗开会话会重入。
        cx.defer(move |cx| {
            shell
                .update(cx, |shell, cx| match target {
                    EditTarget::Existing(saved, index) => shell.finish_session_edit_existing(
                        saved,
                        index,
                        draft.clone(),
                        // 「保存 / 保存并打开」才算用户认可这条会话：
                        // 原来住在自动保存里的，这一刻要移进用户保存（见函数注释）。
                        save_to_user,
                        cx,
                    ),
                    // 另存为：**只有点「保存 / 保存并打开」才新增副本**。
                    // 点「打开」= 只想看看这两侧，不落库——否则用户没保存，记录却多了一条。
                    EditTarget::SaveAs if save_to_user => shell.finish_session_save_as(draft, cx),
                    EditTarget::SaveAs => shell.finish_session_edit(draft, cx),
                    EditTarget::New if save_to_user => {
                        shell.finish_session_edit_saved(draft, open, cx)
                    }
                    EditTarget::New => shell.finish_session_edit(draft, cx),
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
            "left": self.doc.left,
            "right": self.doc.right,
            "left_problem": self.doc.left_problem.map(|p| p.tag()),
            "right_problem": self.doc.right_problem.map(|p| p.tag()),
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
                "auto_refresh_level": self.rules.auto_refresh_level,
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
fn field_label(text: String, theme: Theme, small: f32, w: f32) -> AnyElement {
    div()
        .w(px(w))
        .flex_none()
        .text_size(px(small))
        .text_color(rgb(theme.color(Role::TextSecondary)))
        .child(text)
        .into_any()
}

/// 可点的文本格：`editing` 时显示草稿 + 光标。
///
/// `width = None` 表示"占满剩余宽度"（名称、路径这类长文本），
/// `Some(w)` 用于数字格（短、要固定宽，否则 +/− 按钮被推得老远）。
fn text_cell(
    value: String,
    editing: bool,
    buf: &str,
    theme: Theme,
    small: f32,
    width: Option<f32>,
    on_start: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let base = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(small * 0.15))
        .overflow_hidden()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .text_size(px(small));
    let sized = match width {
        Some(w) => base.w(px(w)).flex_none(),
        None => base.flex_1(),
    };
    if editing {
        sized
            .bg(rgb(theme.color(Role::Surface)))
            .border_color(rgb(theme.color(Role::Accent)))
            .text_color(rgb(theme.color(Role::TextPrimary)))
            .child(buf.to_string())
            .child(div().text_color(rgb(theme.color(Role::Accent))).child("|"))
            .into_any()
    } else {
        sized
            .bg(rgb(theme.color(Role::SurfaceAlt)))
            .border_color(rgb(theme.color(Role::Border)))
            .text_color(rgb(theme.color(Role::TextPrimary)))
            .child(if value.is_empty() {
                "—".to_string()
            } else {
                value
            })
            .on_mouse_down(MouseButton::Left, on_start)
            .into_any()
    }
}

/// 单选项：`( ) 文本`。选中时圆心填实；`enabled=false` 变淡且不可点。
fn radio_item(
    selected: bool,
    text: String,
    enabled: bool,
    theme: Theme,
    small: f32,
    on: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let fg = if !enabled {
        Role::TextDisabled
    } else if selected {
        Role::TextPrimary
    } else {
        Role::TextSecondary
    };
    let dot = if selected {
        div()
            .w(px(small * 0.5))
            .h(px(small * 0.5))
            .rounded_full()
            .bg(rgb(theme.color(if enabled {
                Role::Accent
            } else {
                Role::TextDisabled
            })))
            .into_any()
    } else {
        div().into_any()
    };
    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(small * 0.4))
        .child(
            div()
                .w(px(small))
                .h(px(small))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(rgb(theme.color(if selected {
                    Role::Accent
                } else {
                    Role::Border
                })))
                .child(dot),
        )
        .child(
            div()
                .text_size(px(small))
                .text_color(rgb(theme.color(fg)))
                .child(text),
        );
    if enabled {
        row = row.on_mouse_down(MouseButton::Left, on);
    }
    row.into_any()
}

/// 复选框。`enabled=false` 变淡且不可点。
fn check_item(
    checked: bool,
    text: String,
    theme: Theme,
    small: f32,
    on: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(small * 0.4))
        .child(
            div()
                .w(px(small))
                .h(px(small))
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .bg(rgb(theme.color(if checked {
                    Role::Accent
                } else {
                    Role::Surface
                })))
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::Surface)))
                .child(if checked { "✓" } else { "" }),
        )
        .child(
            div()
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextPrimary)))
                .child(text),
        )
        .on_mouse_down(MouseButton::Left, on)
        .into_any()
}

/// 数字格的加减按钮（与选项窗同一套外观）。
fn step_button(
    text: &'static str,
    theme: Theme,
    small: f32,
    on: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(small * 1.6))
        .h(px(small * 1.6))
        .rounded_md()
        .bg(rgb(theme.color(Role::SurfaceAlt)))
        .border_1()
        .border_color(rgb(theme.color(Role::Border)))
        .text_size(px(small))
        .text_color(rgb(theme.color(Role::Accent)))
        .child(text)
        .on_mouse_down(MouseButton::Left, on)
        .into_any()
}

/// 过滤页底部那一排小按钮（浏览… / 添加文件名 / 添加路径）。
///
/// 抽出来只为了一件事：**这三个按钮必须长得一样**。
/// 三处各写一遍样式，改一处忘两处，界面上就会出现"两个高一个矮"。
fn chip_button(
    label: String,
    theme: Theme,
    small: f32,
    on: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .flex_none()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme.color(Role::Border)))
        .text_size(px(small))
        .text_color(rgb(theme.color(Role::Accent)))
        .child(label)
        .on_mouse_down(MouseButton::Left, on)
        .into_any_element()
}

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
        Side::Left => (keys::HOME_LEFT, &this.doc.left, this.doc.left_problem),
        Side::Right => (keys::HOME_RIGHT, &this.doc.right, this.doc.right_problem),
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
                .overflow_hidden()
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

impl Render for SessionEditWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let small = theme.font_size(FontRole::Small);
        let body = theme.font_size(FontRole::Body);
        let gap = self.metrics.gap.value();
        let pad = self.metrics.cell_padding_x.value();
        // 字段名列宽：4 倍字号时"包含文件夹"会折成两行、7 倍时"CRC 阈值（MB）"
        // 还是差一点，8.5 倍能放下旧文案；现在叫「CRC32 采样阈值（MB）」，
        // 8.5 倍又会把"（MB）"折到第二行（实测），给到 11 倍。
        let label_w = small * 11.0;
        let num_w = small * 3.5;

        let title = if self.kind == ModuleKind::Text {
            keys::CMP_TITLE_TEXT
        } else {
            keys::CMP_TITLE_FOLDER
        };

        // 两侧各一个监听：先建好再传给 `side_row`，避免闭包里借 `cx` 两次。
        let browse = |side: Side| {
            cx.listener(
                move |this: &mut Self,
                    _ev: &MouseDownEvent,
                    window: &mut Window,
                    cx: &mut Context<Self>| {
                    // 对话框归**本窗口**所有：owner 传 0 会跑到主窗后面去。
                    this.pick(side, crate::hwnd_of(window), cx);
                    cx.notify();
                },
            )
        };
        let left_browse = browse(Side::Left);
        let right_browse = browse(Side::Right);

        let cancel = cx.listener(
            |_this: &mut Self,
             _ev: &MouseDownEvent,
             window: &mut Window,
             _cx: &mut Context<Self>| {
                window.remove_window();
            },
        );
        let open = cx.listener(
            |this: &mut Self,
                _ev: &MouseDownEvent,
                window: &mut Window,
                cx: &mut Context<Self>| {
                this.commit(window, cx, false, true);
            },
        );
        let save = cx.listener(
            |this: &mut Self,
                _ev: &MouseDownEvent,
                window: &mut Window,
                cx: &mut Context<Self>| {
                this.commit(window, cx, true, false);
            },
        );
        let save_open = cx.listener(
            |this: &mut Self,
                _ev: &MouseDownEvent,
                window: &mut Window,
                cx: &mut Context<Self>| {
                this.commit(window, cx, true, true);
            },
        );
        // 交换左右：两侧都合法时才有意义，但**始终可点**——用户可能先换再选。
        let swap = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                this.swap();
                cx.notify();
            },
        );
        let open_color = if self.ready() {
            Role::Accent
        } else {
            Role::TextDisabled
        };
        let page = self.page;
        // 页签：点了只切页，不改数据。
        let page_tab = |want: EditPage, label: String| {
            let on_pick = cx.listener(
                move |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                    this.page = want;
                    // 换页回顶部：留着上一页的滚动位置，新页会从半截开始。
                    this.body_scroll.set_offset(point(px(0.0), px(0.0)));
                    cx.notify();
                },
            );
            let mut el = div()
                .px_2()
                .py_1()
                .rounded_md()
                .text_size(px(small))
                .child(label)
                .on_mouse_down(MouseButton::Left, on_pick);
            el = if want == page {
                el.bg(rgb(theme.color(Role::SurfaceAlt)))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
            } else {
                el.text_color(rgb(theme.color(Role::TextSecondary)))
            };
            el
        };

        // 文本格的"点进去改"监听：每格一个（`cx.listener` 的闭包不能复用）。
        let start = |field: Field| {
            cx.listener(
                move |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                    this.editing = Some(field);
                    this.buf = this.value_of(field);
                    this.notice = None;
                    cx.notify();
                },
            )
        };
        let start_tol = start(Field::Tolerance);
        let start_crc = start(Field::Crc);
        let start_huge = start(Field::Huge);
        let editing = self.editing;

        // ---- 规范页 ----
        let spec_page = {
            let mut col = div().w_full().flex().flex_col().gap(px(gap));
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap))
                    .child(field_label(
                        self.i18n.t("cmp.rule.name").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(self.name.clone()),
            );
            col = col
                .child(side_row(self, Side::Left, left_browse))
                .child(side_row(self, Side::Right, right_browse));
            col = col.child(
                div().w_full().flex().flex_row().justify_end().child(
                    div()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme.color(Role::Border)))
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::Accent)))
                        .child(self.i18n.t(keys::CMP_SWAP).to_string())
                        .on_mouse_down(MouseButton::Left, swap),
                ),
            );
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap))
                    .child(field_label(
                        self.i18n.t("cmp.rule.description").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(self.description.clone()),
            );
            col.into_any()
        };

        // ---- 比较页（文件夹）----
        // 定时刷新的五个档只按 `AUTO_REFRESH_CHOICES` 列：界面里不许再写一遍那些秒数。
        // 显示顺序**从长到短**（关闭、10 分钟、5、2、1）：默认值在最左，
        // 越往右越频繁——和"时间轴"一致，比递增更好读。数据本身仍按升序存。
        let mut order: Vec<u32> = pc_core::AUTO_REFRESH_CHOICES.to_vec();
        let off = order.remove(0);
        order.reverse();
        order.insert(0, off);
        let refresh_choices: Vec<(u32, String)> = order
            .iter()
            .map(|sec| {
                let key = match sec {
                    0 => "cmp.rule.refresh.off",
                    60 => "cmp.rule.refresh.60",
                    120 => "cmp.rule.refresh.120",
                    300 => "cmp.rule.refresh.300",
                    _ => "cmp.rule.refresh.600",
                };
                (*sec, self.i18n.t(key).to_string())
            })
            .collect();
        let level_now = self.rules.compare_level;
        let refresh_on = self.rules.auto_refresh_sec > 0;
        let short_levels: Vec<u8> = self.rules.auto_refresh_choices().to_vec();

        // 每个可点项都要自己的监听：先建好，再按顺序拼进页面。
        let level_picks: Vec<_> = (1..=3u8)
            .map(|lv| {
                cx.listener(
                    move |this: &mut Self,
                        _ev: &MouseDownEvent,
                        _w: &mut Window,
                        cx: &mut Context<Self>| {
                        // 收窄定时档位是**数据约束**，交给 core（`with_compare_level`）。
                        this.rules = this.rules.clone().with_compare_level(lv);
                        cx.notify();
                    },
                )
            })
            .collect();
        let refresh_picks: Vec<_> = refresh_choices
            .iter()
            .map(|(sec, _)| {
                let sec = *sec;
                cx.listener(
                    move |this: &mut Self,
                        _ev: &MouseDownEvent,
                        _w: &mut Window,
                        cx: &mut Context<Self>| {
                        this.rules.auto_refresh_sec = sec;
                        cx.notify();
                    },
                )
            })
            .collect();
        let short_picks: Vec<_> = short_levels
            .iter()
            .map(|lv| {
                let lv = *lv;
                cx.listener(
                    move |this: &mut Self,
                        _ev: &MouseDownEvent,
                        _w: &mut Window,
                        cx: &mut Context<Self>| {
                        this.rules.auto_refresh_level = lv;
                        cx.notify();
                    },
                )
            })
            .collect();
        let case_toggle = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                this.rules.case_sensitive_sort = !this.rules.case_sensitive_sort;
                cx.notify();
            },
        );
        let tol_dec = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                this.rules.tolerance_sec = this.rules.tolerance_sec.saturating_sub(1);
                cx.notify();
            },
        );
        let tol_inc = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                this.rules.tolerance_sec = (this.rules.tolerance_sec + 1).min(86_400);
                cx.notify();
            },
        );
        let crc_dec = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                this.rules.crc_sample_mb = this.rules.crc_sample_mb.saturating_sub(1).max(1);
                cx.notify();
            },
        );
        let crc_inc = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                this.rules.crc_sample_mb = (this.rules.crc_sample_mb + 1).min(1_000_000);
                cx.notify();
            },
        );

        let compare_page = {
            let mut col = div().w_full().flex().flex_col().gap(px(gap));
            // 比较级别：三行单选（级联到定时档位）
            let mut levels = div().w_full().flex().flex_col().gap(px(gap / 2.0));
            let mut picks = level_picks.into_iter();
            for lv in 1..=3u8 {
                let text = self
                    .i18n
                    .t(match lv {
                        1 => "cmp.rule.level.1",
                        2 => "cmp.rule.level.2",
                        _ => "cmp.rule.level.3",
                    })
                    .to_string();
                levels = levels.child(radio_item(
                    level_now == lv,
                    text,
                    true,
                    theme,
                    small,
                    picks.next().unwrap(),
                ));
            }
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap))
                    .child(field_label(
                        self.i18n.t("cmp.rule.level").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(levels),
            );
            // 时间容差 / CRC 阈值：± 与"点数字直接改"都给
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap / 2.0))
                    .child(field_label(
                        self.i18n.t("cmp.rule.tolerance").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(step_button("−", theme, small, tol_dec))
                    .child(text_cell(
                        self.rules.tolerance_sec.to_string(),
                        editing == Some(Field::Tolerance),
                        &self.buf,
                        theme,
                        small,
                        Some(num_w),
                        start_tol,
                    ))
                    .child(step_button("+", theme, small, tol_inc)),
            );
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap / 2.0))
                    .child(field_label(
                        self.i18n.t("cmp.rule.crc").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(step_button("−", theme, small, crc_dec))
                    .child(text_cell(
                        self.rules.crc_sample_mb.to_string(),
                        editing == Some(Field::Crc),
                        &self.buf,
                        theme,
                        small,
                        Some(num_w),
                        start_crc,
                    ))
                    .child(step_button("+", theme, small, crc_inc)),
            );
            col = col.child(check_item(
                self.rules.case_sensitive_sort,
                self.i18n.t("cmp.rule.case_sort").to_string(),
                theme,
                small,
                case_toggle,
            ));
            // 定时重新比较：五档
            let mut chips = div().flex().flex_row().items_center().gap(px(gap));
            let mut picks = refresh_picks.into_iter();
            for (sec, text) in refresh_choices {
                chips = chips.child(radio_item(
                    self.rules.auto_refresh_sec == sec,
                    text,
                    true,
                    theme,
                    small,
                    picks.next().unwrap(),
                ));
            }
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap))
                    .child(field_label(
                        self.i18n.t("cmp.rule.refresh").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(chips),
            );
            // 定时用的档位：**只列不高于比较级别的档**；定时关闭时整组禁用。
            let mut shorts = div().flex().flex_row().items_center().gap(px(gap));
            let mut picks = short_picks.into_iter();
            for lv in short_levels {
                let text = self
                    .i18n
                    .t(match lv {
                        1 => "cmp.rule.level.short.1",
                        2 => "cmp.rule.level.short.2",
                        _ => "cmp.rule.level.short.3",
                    })
                    .to_string();
                shorts = shorts.child(radio_item(
                    self.rules.auto_refresh_level == lv,
                    text,
                    refresh_on,
                    theme,
                    small,
                    picks.next().unwrap(),
                ));
            }
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap))
                    .child(field_label(
                        self.i18n.t("cmp.rule.refresh.level").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(shorts),
            );
            if !refresh_on {
                col = col.child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextDisabled)))
                        .child(self.i18n.t("cmp.rule.refresh_hint").to_string()),
                );
            }
            col.into_any()
        };

        // ---- 比较页（文本）----
        //
        // 五组：编码（四选一）、超大文件阈值（数值 + 说明）、对齐方式（二选一）、
        // 行内差异粒度（三选一）、三项忽略（三个开关 + 一行说明）。
        //
        // **不编联动**：项目旧栈这五组互相不牵连，谁也不能替谁改值。
        // 唯一"约束"是阈值的 1..=20，那是硬线，夹在 core（`TextRules::clamp_huge`）。
        let text_page = {
            let mut col = div().w_full().flex().flex_col().gap(px(gap));

            // 编码
            let encodings: [(pc_core::Encoding, &'static str); 4] = [
                (pc_core::Encoding::Auto, "cmp.text.enc.auto"),
                (pc_core::Encoding::Utf8, "cmp.text.enc.utf8"),
                (pc_core::Encoding::Utf16, "cmp.text.enc.utf16"),
                (pc_core::Encoding::Ansi, "cmp.text.enc.ansi"),
            ];
            let mut chips = div().flex().flex_row().items_center().gap(px(gap));
            for (value, key) in encodings {
                let on = cx.listener(
                    move |this: &mut Self,
                        _ev: &MouseDownEvent,
                        _w: &mut Window,
                        cx: &mut Context<Self>| {
                        this.rules.text.encoding = value;
                        cx.notify();
                    },
                );
                chips = chips.child(radio_item(
                    self.rules.text.encoding == value,
                    self.i18n.t(key).to_string(),
                    true,
                    theme,
                    small,
                    on,
                ));
            }
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap))
                    .child(field_label(
                        self.i18n.t("cmp.text.encoding").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(chips),
            );

            // 超大文件阈值：± 与"点数字直接改"，与文件夹页那两个数值格同一套
            let huge_dec = cx.listener(
                |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                    let v = this.rules.text.huge_file_mb.saturating_sub(1);
                    this.rules.text.huge_file_mb = pc_core::TextRules::clamp_huge(v);
                    cx.notify();
                },
            );
            let huge_inc = cx.listener(
                |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                    let v = this.rules.text.huge_file_mb.saturating_add(1);
                    this.rules.text.huge_file_mb = pc_core::TextRules::clamp_huge(v);
                    cx.notify();
                },
            );
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap / 2.0))
                    .child(field_label(
                        self.i18n.t("cmp.text.huge").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(step_button("−", theme, small, huge_dec))
                    .child(text_cell(
                        self.rules.text.huge_file_mb.to_string(),
                        editing == Some(Field::Huge),
                        &self.buf,
                        theme,
                        small,
                        Some(num_w),
                        start_huge,
                    ))
                    .child(step_button("+", theme, small, huge_inc)),
            );
            // 上限是常量（`HUGE_LIMIT_MB`），数字从代码来——文案里写死一个 20，
            // 哪天改常量就变成"界面说 20、程序按 30 办"。
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(self.i18n.t("cmp.text.huge.hint").to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(format!("{} MB", pc_core::text_rules::HUGE_LIMIT_MB)),
                    ),
            );

            // 对齐方式
            let aligns: [(pc_core::TextAlign, &'static str); 2] = [
                (pc_core::TextAlign::Diff, "cmp.text.align.diff"),
                (pc_core::TextAlign::Strict, "cmp.text.align.strict"),
            ];
            let mut chips = div().flex().flex_row().items_center().gap(px(gap));
            for (value, key) in aligns {
                let on = cx.listener(
                    move |this: &mut Self,
                        _ev: &MouseDownEvent,
                        _w: &mut Window,
                        cx: &mut Context<Self>| {
                        this.rules.text.align = value;
                        cx.notify();
                    },
                );
                chips = chips.child(radio_item(
                    self.rules.text.align == value,
                    self.i18n.t(key).to_string(),
                    true,
                    theme,
                    small,
                    on,
                ));
            }
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap))
                    .child(field_label(
                        self.i18n.t("cmp.text.align").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(chips),
            );

            // 行内差异粒度
            let inlines: [(pc_core::Inline, &'static str); 3] = [
                (pc_core::Inline::Token, "cmp.text.inline.token"),
                (pc_core::Inline::Char, "cmp.text.inline.char"),
                (pc_core::Inline::Off, "cmp.text.inline.off"),
            ];
            let mut chips = div().flex().flex_row().items_center().gap(px(gap));
            for (value, key) in inlines {
                let on = cx.listener(
                    move |this: &mut Self,
                        _ev: &MouseDownEvent,
                        _w: &mut Window,
                        cx: &mut Context<Self>| {
                        this.rules.text.inline = value;
                        cx.notify();
                    },
                );
                chips = chips.child(radio_item(
                    self.rules.text.inline == value,
                    self.i18n.t(key).to_string(),
                    true,
                    theme,
                    small,
                    on,
                ));
            }
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap))
                    .child(field_label(
                        self.i18n.t("cmp.text.inline").to_string(),
                        theme,
                        small,
                        label_w,
                    ))
                    .child(chips),
            );

            // 三项忽略：各一个开关，默认全关
            let ws_toggle = cx.listener(
                |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                    this.rules.text.ignore_whitespace = !this.rules.text.ignore_whitespace;
                    cx.notify();
                },
            );
            let case_toggle = cx.listener(
                |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                    this.rules.text.ignore_case = !this.rules.text.ignore_case;
                    cx.notify();
                },
            );
            let eol_toggle = cx.listener(
                |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                    this.rules.text.ignore_eol = !this.rules.text.ignore_eol;
                    cx.notify();
                },
            );
            let mut ignores = div().flex().flex_row().items_center().gap(px(gap));
            ignores = ignores
                .child(check_item(
                    self.rules.text.ignore_whitespace,
                    self.i18n.t("cmp.text.ignore.ws").to_string(),
                    theme,
                    small,
                    ws_toggle,
                ))
                .child(check_item(
                    self.rules.text.ignore_case,
                    self.i18n.t("cmp.text.ignore.case").to_string(),
                    theme,
                    small,
                    case_toggle,
                ))
                .child(check_item(
                    self.rules.text.ignore_eol,
                    self.i18n.t("cmp.text.ignore.eol").to_string(),
                    theme,
                    small,
                    eol_toggle,
                ));
            col = col
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(gap))
                        .child(field_label(
                            self.i18n.t("cmp.text.ignore").to_string(),
                            theme,
                            small,
                            label_w,
                        ))
                        .child(ignores),
                )
                .child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextSecondary)))
                        .child(self.i18n.t("cmp.text.ignore.hint").to_string()),
                );
            col.into_any()
        };

        // ---- 过滤页 ----
        let sys_files_toggle = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                this.rules.exclude_system_files = !this.rules.exclude_system_files;
                cx.notify();
            },
        );
        let sys_folders_toggle = cx.listener(
            |this: &mut Self, _ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>| {
                this.rules.exclude_system_folders = !this.rules.exclude_system_folders;
                cx.notify();
            },
        );
        let filter_page = {
            // 四条规则：前两条针对文件（浏览选文件），后两条针对文件夹（浏览选目录）。
            let rows: [(&'static str, bool); 4] = [
                ("cmp.rule.include_files", false),
                ("cmp.rule.exclude_files", false),
                ("cmp.rule.include_folders", true),
                ("cmp.rule.exclude_folders", true),
            ];
            let weak = cx.entity().downgrade();
            let mut col = div().w_full().flex().flex_col().gap(px(gap));
            for (which, (key, is_dir)) in rows.iter().enumerate() {
                let (key, is_dir) = (*key, *is_dir);
                let entries = self.entries(which);

                // 条目列表：一行一条，鼠标掠过时右侧出现删除按钮。
                // 空列表就写"不过滤"——空着不给字，用户会以为坏了。
                let mut list = div().w_full().flex().flex_col();
                if entries.is_empty() {
                    list = list.child(
                        div()
                            .px_2()
                            .py_1()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextDisabled)))
                            .child(self.i18n.t("cmp.rule.entries_empty").to_string()),
                    );
                }
                for (i, entry) in entries.iter().enumerate() {
                    let hovered = self.hover_entry == Some((which, i));
                    let on_hover = {
                        let weak = weak.clone();
                        move |is_hovered: &bool, _w: &mut Window, app: &mut App| {
                            weak.update(app, |this, cx| {
                                if *is_hovered {
                                    if this.hover_entry != Some((which, i)) {
                                        this.hover_entry = Some((which, i));
                                        cx.notify();
                                    }
                                } else if this.hover_entry == Some((which, i)) {
                                    // **只有"当前记的就是我"才清**。
                                    // 从一行移到相邻行时，两个元素的 enter/exit 会落在同一帧，
                                    // 顺序不保证：旧行的 exit 若照清不误，就会把新行刚设上的
                                    // 高亮抹掉——表现是"背景一闪就消失、× 出不来"。
                                    this.hover_entry = None;
                                    cx.notify();
                                }
                            })
                            .ok();
                        }
                    };
                    let on_delete = cx.listener(
                        move |this: &mut Self,
                            _ev: &MouseDownEvent,
                            _w: &mut Window,
                            cx: &mut Context<Self>| {
                            this.remove_entry(which, i, cx);
                        },
                    );
                    // 行高**写死**、删除按钮**绝对定位**：
                    // 让"鼠标掠过"不改变任何布局。悬浮按钮一旦参与布局，
                    // 行高就跟着变，指针所在的 hitbox 随之重算 —— 高亮会自己闪掉。
                    let row_h = small * 2.2;
                    let mut row = div()
                        .id(ElementId::NamedInteger(
                            SharedString::from("filter-entry"),
                            (which * 100 + i) as u64,
                        ))
                        .relative()
                        .w_full()
                        .h(px(row_h))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(gap / 2.0))
                        .px_2()
                        .text_size(px(small))
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                // 右边留出删除按钮的位置，文字不会钻到它下面。
                                .pr(px(small * 1.8))
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .child(entry.clone()),
                        );
                    if hovered {
                        row = row.bg(rgb(theme.color(Role::SurfaceAlt))).child(
                            div()
                                .absolute()
                                .top(px(0.0))
                                .right(px(6.0))
                                .bottom(px(0.0))
                                .flex()
                                .items_center()
                                .px_1()
                                .rounded_sm()
                                .text_color(rgb(theme.color(Role::Danger)))
                                .child("×")
                                .on_mouse_down(MouseButton::Left, on_delete),
                        );
                    }
                    list = list.child(row.on_hover(on_hover));
                }

                // 追加一行：输入后按按钮添加；文件行给**两个**按钮。
                //
                // 两个按钮不是"多一个入口"，是**两种判定**（见 `pc_core::filter`）：
                // `*.txt` 比名字（任意层级都算），`D://Tools//a.txt` 比路径（只算这一条）。
                // 合成一个按钮，用户就没法表达"我只要这一条"。
                // 文件夹行只给一个：文件夹的名字与它路径的最后一段本来就是一回事。
                let input = self.add_input[which].clone();
                let on_add_name = cx.listener(
                    move |this: &mut Self,
                        _ev: &MouseDownEvent,
                        _w: &mut Window,
                        cx: &mut Context<Self>| {
                        let text = this.add_input[which].read(cx).text();
                        this.add_entry(which, &text, AddMode::Name, cx);
                    },
                );
                let on_add_path = cx.listener(
                    move |this: &mut Self,
                        _ev: &MouseDownEvent,
                        _w: &mut Window,
                        cx: &mut Context<Self>| {
                        let text = this.add_input[which].read(cx).text();
                        this.add_entry(which, &text, AddMode::Path, cx);
                    },
                );
                let on_browse = cx.listener(
                    move |this: &mut Self,
                        _ev: &MouseDownEvent,
                        window: &mut Window,
                        cx: &mut Context<Self>| {
                        let owner = crate::hwnd_of(window);
                        let picked = if is_dir {
                            pc_platform::picker::pick_folder(owner)
                        } else {
                            pc_platform::picker::pick_file(owner)
                        };
                        // **只填进输入框，不直接入列表**。
                        // 选完就加等于替用户决定了"这条按路径算"——可他也许只想留下
                        // 文件名（`a.log`）或改成一个通配符（`*.log`）。
                        // 填进框里、光标落上去，他按「添加文件名」或「添加路径」都行，
                        // 还能先手改一改。
                        if let Some(path) = picked {
                            this.add_input[which]
                                .update(cx, |f, cx| f.set_text(path, cx));
                            let handle = this.add_input[which].read(cx).focus_handle();
                            window.focus(&handle);
                            cx.notify();
                        }
                    },
                );
                let mut adder = div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap / 2.0))
                    .px_1()
                    .py_1()
                    .child(input)
                    .child(chip_button(
                        self.i18n.t(keys::CMP_BROWSE).to_string(),
                        theme,
                        small,
                        on_browse,
                    ));
                if is_dir {
                    adder = adder.child(chip_button(
                        self.i18n.t("cmp.rule.add_entry").to_string(),
                        theme,
                        small,
                        on_add_path,
                    ));
                } else {
                    adder = adder
                        .child(chip_button(
                            self.i18n.t("cmp.rule.add_name").to_string(),
                            theme,
                            small,
                            on_add_name,
                        ))
                        .child(chip_button(
                            self.i18n.t("cmp.rule.add_path").to_string(),
                            theme,
                            small,
                            on_add_path,
                        ));
                }

                let field_box = div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme.color(Role::Border)))
                    .bg(rgb(theme.color(Role::Surface)))
                    .overflow_hidden()
                    .child(list)
                    .child(div().w_full().h(px(1.0)).bg(rgb(theme.color(Role::Divider))))
                    .child(adder);

                col = col.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        // 标签顶对齐：这一格会长到好几行高。
                        .items_start()
                        .gap(px(gap))
                        .child(field_label(
                            self.i18n.t(key).to_string(),
                            theme,
                            small,
                            label_w,
                        ))
                        .child(field_box),
                );
            }
            col = col
                .child(check_item(
                    self.rules.exclude_system_files,
                    self.i18n.t("cmp.rule.sys_files").to_string(),
                    theme,
                    small,
                    sys_files_toggle,
                ))
                .child(check_item(
                    self.rules.exclude_system_folders,
                    self.i18n.t("cmp.rule.sys_folders").to_string(),
                    theme,
                    small,
                    sys_folders_toggle,
                ))
                .child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextSecondary)))
                        .child(self.i18n.t("cmp.rule.pattern_hint").to_string()),
                );
            col.into_any()
        };

        let body_el: AnyElement = match self.page {
            EditPage::Spec => spec_page,
            // 文本会话的比较页是另一批字段（编码、超大文件、对齐、行内粒度、三项忽略）。
            EditPage::Compare if self.kind == ModuleKind::Text => text_page,
            EditPage::Compare => compare_page,
            EditPage::Filter => filter_page,
        };

        let notice = self
            .notice
            .map(|k| self.i18n.t(k).to_string())
            .unwrap_or_default();

        div()
            .size_full()
            .flex()
            .flex_col()
            // 编辑窗是独立渲染树：字体族不挂就在这里掉回默认字体。
            .font_family(self.ui_family.clone())
            // 字号同理：根元素兜底成正文字号，没写 `text_size` 的文字才跟着界面字号走。
            .text_size(px(theme.font_size(FontRole::Body)))
            .gap(px(gap))
            .p_4()
            .bg(rgb(theme.color(Role::Surface)))
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(
                |this: &mut Self,
                 ev: &KeyDownEvent,
                 window: &mut Window,
                 cx: &mut Context<Self>| {
                    // 编辑态优先：这时 Enter 是「提交这一格」、Esc 是「放弃这一格」，
                    // 不是「打开」也不是「关窗」——不分开处理会很难用。
                    if let Some(field) = this.editing {
                        let action = if field.numeric() {
                            number_key(
                                &mut this.buf,
                                &ev.keystroke.key,
                                ev.keystroke.key_char.as_deref(),
                                false,
                            )
                        } else {
                            edit_key(
                                &mut this.buf,
                                &ev.keystroke.key,
                                ev.keystroke.key_char.as_deref(),
                            )
                        };
                        match action {
                            EditAction::Commit => {
                                this.commit_field();
                            }
                            EditAction::Cancel => this.editing = None,
                            EditAction::Changed | EditAction::Ignored => {}
                        }
                        cx.notify();
                        return;
                    }
                    match ev.keystroke.key.as_str() {
                        "escape" => window.remove_window(),
                        "enter" => {
                            // 焦点在"追加条目"那一行时，回车是**加一条**，不是提交整个窗口。
                            let mut added = false;
                            for i in 0..4 {
                                let focused = this.add_input[i]
                                    .read(cx)
                                    .focus_handle()
                                    .is_focused(window);
                                if focused {
                                    let text = this.add_input[i].read(cx).text();
                                    if !text.trim().is_empty() {
                                        // 回车没有按钮可选，按输入内容判：
                                        // 带分隔符的当路径，否则当文件名（文件夹行两者同义）。
                                        let mode = if text.contains(['\\', '/']) {
                                            AddMode::Path
                                        } else {
                                            AddMode::Name
                                        };
                                        this.add_entry(i, &text, mode, cx);
                                        added = true;
                                    }
                                }
                            }
                            if !added {
                                this.commit(window, cx, false, true);
                            }
                        }
                        _ => {}
                    }
                },
            ))
            .child(
                div()
                    .text_size(px(body))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(self.i18n.t(title).to_string()),
            )
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(self.i18n.t(keys::CMP_EDIT_HINT).to_string()),
            )
            .child(
                // 页签**按类型给**：文件夹比较有「规范 / 比较 / 过滤」三页，
                // 文本比较只有「规范 / 比较」两页——文本比较没有"过滤哪些文件"这一层。
                div()
                    .flex()
                    .flex_row()
                    .gap(px(gap / 2.0))
                    .child(page_tab(
                        EditPage::Spec,
                        self.i18n.t(keys::CMP_PAGE_SPEC).to_string(),
                    ))
                    .child(page_tab(
                        EditPage::Compare,
                        self.i18n.t(keys::CMP_PAGE_COMPARE).to_string(),
                    ))
                    .children((self.kind != ModuleKind::Text).then(|| {
                        page_tab(
                            EditPage::Filter,
                            self.i18n.t(keys::CMP_PAGE_FILTER).to_string(),
                        )
                    })),
            )
            .child({
                // 正文可滚：过滤页条目一多，内容就超过窗口高度
                // （实测三条就把底部两个勾选和提示挤出可视区）。
                // 滚动条自绘（gpui 不画），没有溢出时不出现、不占位。
                //
                // 内容高取 `ScrollHandle` 记下的**第一个子元素的布局尺寸**：
                // 一开始想用 `on_children_prepainted` 回调去量，但 gpui 在
                // "带 track_scroll 的 div" 上**不往回调里装 children 的 bounds**
                // （源码里那条分支只填 `state.child_bounds`），回调永远收到空数组。
                let content_h = self
                    .body_scroll
                    .bounds_for_item(0)
                    .map(|b| f32::from(b.size.height))
                    .unwrap_or(0.0);
                // `max_offset` 或内容高变了就补一帧——两个都来自上一帧的 paint，
                // 不补的话滚动条要么不出现，要么尺寸停在旧值。
                let max_off_now: f32 = self.body_scroll.max_offset().height.into();
                if (self.body_max_off.get() - max_off_now).abs() > 0.5 {
                    self.body_max_off.set(max_off_now);
                    let id = cx.entity().entity_id();
                    cx.defer(move |app| app.notify(id));
                }
                let bar = crate::scroll::v_scroll_bar(
                    &self.body_scroll,
                    content_h,
                    theme,
                    small,
                    &self.body_bar_drag,
                    cx.entity().entity_id(),
                );
                div()
                    .flex_1()
                    .w_full()
                    .min_h(px(0.0))
                    .flex()
                    .flex_row()
                    .gap(px(gap / 2.0))
                    .child(
                        div()
                            .id("session-edit-body")
                            .flex_1()
                            .min_h(px(0.0))
                            .overflow_y_scroll()
                            .track_scroll(&self.body_scroll)
                            .child(body_el),
                    )
                    .children(bar)
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(gap))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::Danger)))
                            .child(notice),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(gap))
                            .child(
                                div()
                                    .px(px(pad * 2.0))
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(rgb(theme.color(Role::Border)))
                                    .text_size(px(small))
                                    .text_color(rgb(theme.color(Role::TextSecondary)))
                                    .child(self.i18n.t(keys::CMP_CANCEL).to_string())
                                    .on_mouse_down(MouseButton::Left, cancel),
                            )
                            .child(
                                div()
                                    .px(px(pad * 2.0))
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(rgb(theme.color(Role::Border)))
                                    .text_size(px(small))
                                    .text_color(rgb(theme.color(open_color)))
                                    .child(self.i18n.t(keys::CMP_SAVE).to_string())
                                    .on_mouse_down(MouseButton::Left, save),
                            )
                            .child(
                                div()
                                    .px(px(pad * 2.0))
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(rgb(theme.color(Role::Border)))
                                    .text_size(px(small))
                                    .text_color(rgb(theme.color(open_color)))
                                    .child(self.i18n.t(keys::CMP_SAVE_OPEN).to_string())
                                    .on_mouse_down(MouseButton::Left, save_open),
                            )
                            .child(
                                div()
                                    .px(px(pad * 2.0))
                                    .py_1()
                                    .rounded_md()
                                    .bg(rgb(theme.color(Role::SurfaceAlt)))
                                    .border_1()
                                    .border_color(rgb(theme.color(Role::Border)))
                                    .text_size(px(small))
                                    .text_color(rgb(theme.color(open_color)))
                                    .child(self.i18n.t(keys::HOME_OPEN).to_string())
                                    .on_mouse_down(MouseButton::Left, open),
                            ),
                    ),
            )
    }
}

impl Focusable for SessionEditWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}
