//! 选项窗口：**独立窗口**，不是盖在主界面上的遮罩。
//!
//! ## 为什么独立
//!
//! 遮罩版只能挤在主窗口里（实测 620 宽），字小、页多、眼睛累。选项界面是
//! "一次性配置、长时间停留"的场景，值得一个自己的窗口：可以拉大、可以挪到副屏、
//! 关掉不影响主界面。
//!
//! ## 它是什么、不是什么
//!
//! 它是**入口**：显示当前值、把用户的选择传回去。合法性由配置模块判
//! （`ConfigService::set`），它自己不做第二套校验。
//!
//! ## 控件形态由呈现表决定
//!
//! 每行用什么控件，看 `option_view::Widget`——下拉 / 步进 / 复选框 / 只读 / 表格。
//! gpui 0.2.2 没有现成的输入框，所以文本类标"暂不可改"（要 IME，M6 做）。
//! 这不是偷懒：给一个点不动的假输入框，比明说"暂时不行"更让人恼火。

use gpui::*;
use pc_core::lang::{keys, LangPack};
use pc_core::option_spec::{self, ValueKind};
use pc_core::{ConfigService, DumpState, FontRole, Role, Settings};

use crate::i18n::I18n;
use crate::option_view::{self, ChoiceLabel, Widget, PAGES};
use crate::{Metrics, Shell, TextField, Theme};

mod about_page;
mod lang_pack;
mod manage_page;
mod render;
mod theme_page;
mod widgets;

/// 随包帮助手册文件名（`resources/about/` 下）；选项窗「关于」页按钮与主菜单
/// 「帮助 → 帮助手册」共用同一份，改名只改这里。
pub(crate) const HELP_PDF: &str = "PlainCompare-Help-0.1.1-zh-CN.pdf";

/// 一处字体下拉自己的滚动状态（滚动位置 + 拖动 + 首帧补画标记）。
///
/// 三样必须**按 key 分开**持有：共用会导致"滚一个另一个跟着滚"、
/// "拖 A 的滚动条 B 跟着动"（两处字体下拉实测反馈就是这个）。
struct FontSelectState {
    scroll: ScrollHandle,
    drag: std::rc::Rc<crate::scroll::DragState>,
    /// 首帧几何补过没有（`max_offset` 要等一帧 paint 才量得到）。
    settled: std::cell::Cell<bool>,
}

impl Default for FontSelectState {
    fn default() -> Self {
        Self {
            scroll: ScrollHandle::new(),
            drag: crate::scroll::DragState::shared(),
            settled: std::cell::Cell::new(false),
        }
    }
}

/// 枚举值的显示文本。
///
/// 两种来源在这里合流：走键表的跟着界面语言变，母语的（语言自称）永远不变。
/// 集中一处，是因为**同一个值在"当前值"和"下拉列表里"必须长得一样**——
/// 分开写两次，早晚出现"上面写 English、下面写 英文"。
fn choice_text(i18n: &I18n, key: &str, value: &str) -> String {
    match option_view::choice_label(key, value) {
        Some(ChoiceLabel::Key(k)) => i18n.t(k).to_string(),
        Some(ChoiceLabel::Native(s)) => s.to_string(),
        None => value.to_string(),
    }
}

/// 编辑一格文本时，一个按键该干什么。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditAction {
    /// 回车：提交这一格。
    Commit,
    /// Esc：放弃这一格。
    Cancel,
    /// 草稿变了（打字 / 退格）。
    Changed,
    /// 不关心（修饰键、功能键）。
    Ignored,
}

/// 处理编辑态下的一个按键。
///
/// **抽成纯函数是为了能测**：键盘事件在自动化环境里合成不出来，
/// 但"按了这些键之后草稿该是什么"完全可以用单测钉死。
/// "事件到不到得了"由 gpui 负责——它与 Esc/Enter 走同一条路径，那两条已经验过。
pub fn edit_key(buf: &mut String, key: &str, key_char: Option<&str>) -> EditAction {
    match key {
        "enter" => EditAction::Commit,
        "escape" => EditAction::Cancel,
        "backspace" => {
            buf.pop();
            EditAction::Changed
        }
        _ => match key_char {
            // `key_char` 是"真能打出来的字符"（考虑 Shift 与键盘布局），
            // `key` 只是键帽上印的字。取前者才不会把 Shift+S 记成 "shift-s"。
            Some(c) if !c.is_empty() && !c.chars().any(|ch| ch.is_control()) => {
                buf.push_str(c);
                EditAction::Changed
            }
            _ => EditAction::Ignored,
        },
    }
}

/// 处理一次编辑态下的按键，**数字格专用**：只收数字（`Number` 类还收小数点）。
///
/// 为什么不复用 [`edit_key`]：那里 ASCII 全收，用户能打出 `3a0`，回车才被告知
/// "值不合法"——值一个字符都没变，只觉得控件坏了。不如当场打不进去。
///
/// `allow_dot` 只对小数项（字号）为真：整数项里敲进一个点，
/// 无论后面打什么都是非法值，没有"先打点再打数字"这种输入顺序。
pub fn number_key(
    buf: &mut String,
    key: &str,
    key_char: Option<&str>,
    allow_dot: bool,
) -> EditAction {
    match key {
        "enter" => EditAction::Commit,
        "escape" => EditAction::Cancel,
        "backspace" => {
            buf.pop();
            EditAction::Changed
        }
        _ => match key_char {
            Some(c) if !c.is_empty() && c.chars().all(|ch| ch.is_ascii_digit()) => {
                buf.push_str(c);
                EditAction::Changed
            }
            Some(".") if allow_dot && !buf.contains('.') => {
                buf.push('.');
                EditAction::Changed
            }
            _ => EditAction::Ignored,
        },
    }
}

/// 步进器上的一个加减按钮。
///
/// 单独抽出来是因为它必须**看起来像按钮**：原先只有两个灰色字符加一层透明点击区，
/// 用户不知道那里能点（反馈原话："那个 30 和 2000 怎么不能编辑"）。
fn step_button(
    text: &'static str,
    theme: Theme,
    small: f32,
    on: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_center()
        // 点击区是字高的 1.6 倍：小字号下 16px 的方块点起来太费劲。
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

/// 选项窗口的视图。
pub struct OptionsWindow {
    /// 工作副本：改动先落这里，点「应用」才回到主窗口。
    config: ConfigService,
    /// 撤销点：打开窗口或上次应用时的样子。
    baseline: Settings,
    /// 主窗"已生效值"的共享单元。
    ///
    /// 用它而不是去读 Shell 实体：读实体要求那个实体此刻没在被 update，
    /// 而选项窗首帧渲染恰好可能发生在 Shell 的 update 里（会 panic）。
    live: std::rc::Rc<std::cell::RefCell<Settings>>,
    /// 上次看到的**已生效值**（主窗那份）。
    ///
    /// 每帧拿它跟主窗比一次：不一致 = 外面有人改了配置（菜单切主题、
    /// 快捷键切语言、另一个入口应用了设置），本窗口就地跟上。
    /// 用户自己的未提交改动不会动它——工作副本领先、已生效值没变，两者分得清。
    seen_effective: Settings,
    /// 当前页下标。
    page: usize,
    /// 底部一行结果（语言键）。
    notice: Option<&'static str>,
    /// `notice` 的语气参数（`{0}` `{1}`）：只有带数字/路径的提示会用到；
    /// 普通提示留空即可，`i18n.f` 对没有占位符的模板原样返回。
    notice_args: Vec<String>,
    /// 哪个下拉展开着。
    open_select: Option<&'static str>,
    /// 正在编辑哪个文本项（`None` = 没在编辑）。
    editing: Option<&'static str>,
    /// 编辑中的草稿。**不直接改配置**：回车才提交，Esc 丢弃。
    edit_buf: String,
    /// 字体列表的滚动位置。**每处字体下拉各一份**。
    ///
    /// 必须自己持一个：不给 `track_scroll` 时 gpui 内部自己管滚动状态，
    /// 实测展开时列表不从顶部开始（第一项莫名是 Corbel）——
    /// A/B 开头的字体被滚出视野，用户会以为列表里根本没有 Arial。
    ///
    /// 更必须**按 key 分开**：原先只有一份，两个字体下拉共用同一个
    /// `ScrollHandle`（外加上同一个元素 id），滚一个另一个跟着滚（实测反馈）。
    font_state: std::collections::HashMap<&'static str, FontSelectState>,
    /// 系统已安装的字体族（首次渲染时枚举一次）。
    ///
    /// 字体这项**必须给列表让人选**：用户不知道机器上装了什么，
    /// 手打拼错一个字，系统会静默回退到默认字体——界面上"看起来没变"，
    /// 他会以为是程序的问题。
    font_list: Option<Vec<String>>,
    /// 外部语言（程序目录 `lang/*.lang`）：语言下拉的可选项与显示名。
    /// 打开选项窗与导入语言文件后各扫一次（目录 IO，不每帧扫）。
    external_langs: Vec<pc_platform::lang_files::ExternalLang>,
    i18n: I18n,
    /// 上次按哪个语言代码重载过文案包：外部语言文件缺失时加载会回退默认 tag，
    /// 只比 `tag()` 会每帧重载；记住"请求过谁"就不会循环。
    i18n_want: String,
    /// 主窗口：点「应用」把新配置交回去。
    ///
    /// 用 weak：主窗口先关掉时这里不该把它撑住。
    shell: WeakEntity<Shell>,
    /// 「可比较的文本类型」那一格：**多行输入框实体**。
    ///
    /// 为什么不像别的项那样把值放在 `config` 里逐键提交：这一格的内容是"一行一条"，
    /// 打字过程中每一帧都写 config 会把半行也存进去（`.t` 也会被当成扩展名）。
    /// 所以值只在**点「应用」那一刻**写回，平时存在它自己身上。
    ext_field: Entity<TextField>,
    /// 上一次灌进 `ext_field` 的内容（避免每帧覆盖用户正在打的字）。
    ext_synced: String,
    /// 快捷键页正在"等用户按新键"的那条命令（`None` = 没在抓）。
    ///
    /// 抓键期间**所有按键都归它**：别让 Ctrl+W 之类一边抓键一边把会话关了。
    key_capture: Option<&'static str>,
    /// 右栏（当前页的所有行）的滚动位置。
    ///
    /// 为什么要滚：**界面字号最大可到 32**，那一档下「文本比较」页（九行 + 一个四行框）
    /// 远超 680 高的默认窗；不给滚动的话下面的行直接被窗口底裁掉，用户连"有这一项"都看不到。
    body_scroll: ScrollHandle,
    /// 右栏滚动条的拖动状态。
    body_drag: std::rc::Rc<crate::scroll::DragState>,
    /// 上一帧的"还能滚多少"：变了补一帧，否则首帧量不到、条不出现。
    body_max_off: std::cell::Cell<f32>,
    focus_handle: FocusHandle,
    /// 系统文件对话框（浏览…）正在开着：防连点。
    picker_busy: bool,
    /// 颜色主题页：「当前主题」文本框是否处于改名输入态。
    theme_name_editing: bool,
    /// 「当前主题」文本框内容（选中主题名，或用户改的新名字）。
    theme_name_buf: String,
    /// 文本框内容对应的选中主题名：选中主题变了/离开页面时用它判断要不要把文本框同步回主题名。
    theme_name_for: String,
    /// 颜色主题页：正在编辑哪一个角色的 HEX（`Role as usize`）。
    theme_hex_edit: Option<usize>,
    /// HEX 输入草稿。
    theme_hex_buf: String,
    /// 未保存的主题色改动：主题名 -> (角色键 -> `#rrggbb`)。
    ///
    /// 点「保存主题色」才写进工作副本的 `themes` 表；点「应用」时若勾选了
    /// `ui.theme_autosave_on_apply`，也一并写入。
    theme_drafts: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    /// 颜色主题页：正在编辑哪个角色的哪个通道（`角色下标, 0=R/1=G/2=B`）。
    theme_chan_edit: Option<(usize, usize)>,
    /// R/G/B 数字输入草稿。
    theme_chan_buf: String,
    /// 颜色主题页：主题列表自己的滚动状态（滚动条只画在列表区域内）。
    theme_list_scroll: ScrollHandle,
    theme_list_drag: std::rc::Rc<crate::scroll::DragState>,
    theme_list_max_off: std::cell::Cell<f32>,
    /// 颜色主题页：角色表自己的滚动状态（滚动条只画在角色表区域内）。
    theme_roles_scroll: ScrollHandle,
    theme_roles_drag: std::rc::Rc<crate::scroll::DragState>,
    theme_roles_max_off: std::cell::Cell<f32>,
}

/// 只按了修饰键吗（Ctrl/Shift/Alt/平台键/功能键）。
///
/// 抓键时这类按键要**跳过**：用户是"先按住 Ctrl、再按 T"，
/// 抓住第一个 Ctrl 存成键位是没意义的。
fn is_modifier_key(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "shift" | "control" | "ctrl" | "alt" | "platform" | "cmd" | "command" | "win" | "super"
            | "fn" | "function"
    )
}

/// 一次按键 → 我们的键位写法（`ctrl-shift-t`）。纯函数，好单测。
///
/// 返回 `None` 表示这个键**用不了**：只由修饰键组成，或者键名里有非 `[a-z0-9]`
/// 的字符（某些输入法布局下 `key` 会是非 ASCII，存进去 `validate_binding` 也会拒）。
fn binding_from_keystroke(k: &Keystroke) -> Option<String> {
    let key = k.key.to_ascii_lowercase();
    if is_modifier_key(&key) {
        return None;
    }
    if !key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()) {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    if k.modifiers.control {
        parts.push("ctrl");
    }
    if k.modifiers.alt {
        parts.push("alt");
    }
    if k.modifiers.shift {
        parts.push("shift");
    }
    // 平台键（Win/Cmd）不进键位：Windows 上它几乎都被系统先吃掉，
    // 存下来"看起来能用、按下去没反应"。
    parts.push(key.as_str());
    Some(parts.join("-"))
}

impl OptionsWindow {
    pub fn new(
        config: ConfigService,
        shell: WeakEntity<Shell>,
        live: std::rc::Rc<std::cell::RefCell<Settings>>,
        lang: LangPack,
        focus_handle: FocusHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let baseline = config.effective().clone();
        // 多行框先建出来（外观按已生效值算，与 `theme()` 同一条规矩）。
        let theme = Theme::from_settings(&baseline);
        let metrics = Metrics::new(
            &theme,
            crate::Density::from_name(&baseline.ui.density),
        );
        let size = theme.font_size(FontRole::Small);
        let ext_field = crate::text_field(
            theme,
            metrics,
            baseline.ui.font_ui_family.clone().into(),
            size,
            None,
            cx,
        );
        // 4 行：够看清"一行一个"的形态，又不会把下面的行挤出窗口
        // （6 行时底部按钮被顶出可视区，实测）。内容本身可滚动。
        ext_field.update(cx, |f, _| f.multiline_flag(4));
        let i18n_want = lang.tag().to_string();
        Self {
            config,
            live,
            seen_effective: baseline.clone(),
            baseline,
            page: 0,
            notice: None,
            notice_args: Vec::new(),
            open_select: None,
            editing: None,
            edit_buf: String::new(),
            font_list: None,
            external_langs: pc_platform::lang_files::list_external(),
            font_state: std::collections::HashMap::new(),
            i18n: I18n::new(lang),
            i18n_want,
            shell,
            ext_field,
            ext_synced: String::new(),
            key_capture: None,
            body_scroll: ScrollHandle::new(),
            body_drag: crate::scroll::DragState::shared(),
            // -1 而不是 0：第一帧 `max_offset` 就是 0，用 0 起头会"看起来没变"。
            body_max_off: std::cell::Cell::new(-1.0),
            focus_handle,
            picker_busy: false,
            theme_name_editing: false,
            theme_name_buf: String::new(),
            theme_name_for: String::new(),
            theme_hex_edit: None,
            theme_hex_buf: String::new(),
            theme_drafts: std::collections::BTreeMap::new(),
            theme_chan_edit: None,
            theme_chan_buf: String::new(),
            theme_list_scroll: ScrollHandle::new(),
            theme_list_drag: crate::scroll::DragState::shared(),
            theme_list_max_off: std::cell::Cell::new(-1.0),
            theme_roles_scroll: ScrollHandle::new(),
            theme_roles_drag: crate::scroll::DragState::shared(),
            theme_roles_max_off: std::cell::Cell::new(-1.0),
        }
    }

    /// 界面外观按**已生效值**算，不按工作副本。
    ///
    /// 这一条是"选项窗和主窗口不一致"的根。原先用工作副本：用户在下拉里
    /// 选深色，本窗口立刻变深，而主窗要等点「应用」才变——**看起来已经生效了，
    /// 实际没生效**。现在改成：没点应用之前，这一页永远是主窗现在真正的样子。
    ///
    /// 代价是失去"即时预览"。但"应用 / 撤销"本来就是这个语义，
    /// 预览可以等 M6 做"悬停预览"时再谈——那时要给它一条独立通道，
    /// 而不是让工作副本假扮生效值。
    /// 跳到某一页（按页标识，不是下标：页顺序会变，标识不会）。
    ///
    /// 找不到就留在原地——菜单里那条导航宁可不动，也不该跳到一页错的。
    pub fn jump_to(&mut self, page_key: &str) {
        if let Some(i) = PAGES.iter().position(|p| p.key == page_key) {
            self.page = i;
            self.open_select = None;
            self.notice = None;
            self.clear_theme_transient();
        }
    }

    /// 恢复**当前页**的默认值（关于 / 配置管理两页没有这个按钮）。
    ///
    /// 只动工作副本：真正的落盘仍要按「应用」——恢复默认也是"改配置"，
    /// 不该点一下就悄悄写盘。`撤销改动` 仍然能把它撤回去。
    /// 主窗口改了配置（切主题等）时同步过来。
    ///
    /// 不这么做的话会出现另一种"配置来源不唯一"：主窗口已经换成深色，
    /// 这个窗口还按旧值画——用户看到两个窗口两个样，而且不知道信哪个。
    ///
    /// `baseline` 一起更新：主窗口改的算"已生效"，不该在这里显示成"待应用"，
    /// 否则点一下「应用」反而把主窗口刚改回去的值又推一遍。
    /// 主窗说"生效值变了"，本窗口跟上。
    ///
    /// 与 `render` 开头那次拉取是同一件事，只是由主窗推过来（不用等下一帧）。
    /// 两条都留着：推是为了"立刻"，拉是为了"漏了也能自愈"。
    /// 步进行：`标签   [−] 值 [+]`，**值可以直接点进去打字**。
    ///
    /// 三件事都得有，缺一件就不好用：
    /// - 加减是**看得见的按钮**（原先只有两个灰色字符，用户不知道能点）；
    /// - 点数字进编辑态：把 2000 改成 20，连点 1980 次减号不算"能编辑"；
    /// - 值下面的说明由 `option_view::note_key` 给，见 `render` 里的包装。
    /// 右键菜单：状态 + 注册 / 注销。
    ///
    /// 三个必须说清的点（少一个用户就会以为"注册了但没用"）：
    /// 1. **认的是这个 exe**：注册项里写死了 exe 路径，程序挪了位置旧键就失效，
    ///    所以状态按"指向的是不是我"判，不是"有没有这个键"；
    /// 2. 注册失败要说话（写注册表可能被安全软件拦），不能静默；
    /// 3. 注销对"本来就没注册"也算成功——用户的目的是让它不在。
    /// 键位表：一行一个命令。M1 只读显示，改键要输入框（M6）。
    /// 快捷键表：一行一个命令，**键位可点改**，冲突的标红。
    ///
    /// 三件事一起做（缺一件这页就还是"只能看"）：
    /// 1. 点键位 → 进抓键态，下一键就是新键位（Esc 走人）；
    /// 2. 冲突**当场显示**：同一组键给了两条命令，按下去只会有一条生效——
    ///    用户不看这一页就永远不知道自己的 Ctrl+W 被谁抢了；
    /// 3. 标明这一条是内置值还是用户改过的，`恢复本页默认值` 才有"会变哪几条"的预期。
    fn theme(&self) -> Theme {
        Theme::from_settings(&self.seen_effective)
    }

    /// 当前工作副本里的界面字体族。
    ///
    /// **读工作副本而不是主窗口的**：将来字体项能改时，改一下这里就跟着变，
    /// 不用等点「应用」。现在字体项是只读的，等于显示配置值。
    fn ui_family(&self) -> SharedString {
        self.seen_effective.ui.font_ui_family.clone().into()
    }

    fn metrics(&self) -> Metrics {
        Metrics::new(
            &self.theme(),
            crate::Density::from_name(&self.seen_effective.ui.density),
        )
    }

    fn value(&self, key: &str) -> String {
        self.config.get(key).unwrap_or_default()
    }

    /// 带参数的底栏提示（`{0}` 由渲染层用 `i18n.f` 填）。
    fn set_notice_with(&mut self, key: &'static str, args: Vec<String>) {
        self.notice = Some(key);
        self.notice_args = args;
    }

    /// 改一个值：走配置模块的 `set`（它会校验），失败就提示并保持原值。
    fn set_value(&mut self, key: &str, value: &str) {
        match self.config.set(key, value) {
            Ok(()) => self.notice = None,
            Err(_) => self.notice = Some(keys::OPT_ILLEGAL),
        }
    }

    /// 提交正在编辑的那一格。返回"能不能接着动这一格"（非法值 → false，值不变）。
    ///
    /// 空草稿 = 放弃这次改动，**不算失败**：用户清空输入框再回车，意思就是"算了"，
    /// 这时候回一句"值不合法"只会让人以为清空操作出错了。
    fn commit_edit(&mut self, key: &str) -> bool {
        let draft = self.edit_buf.trim().to_string();
        self.editing = None;
        if draft.is_empty() {
            self.notice = None;
            return true;
        }
        match self.config.set(key, &draft) {
            Ok(()) => {
                self.notice = None;
                true
            }
            Err(_) => {
                self.notice = Some(keys::OPT_ILLEGAL);
                false
            }
        }
    }

    /// 步进：选择类循环、数字类加减、开关取反。
    fn step(&mut self, key: &str, delta: i32) {
        let Some(spec) = option_spec::spec(key) else {
            return;
        };
        let cur = self.value(key);
        let next = match spec.kind {
            ValueKind::Choice(values) => {
                let n = values.len() as i32;
                let idx = values
                    .iter()
                    .position(|v| v.eq_ignore_ascii_case(&cur))
                    .unwrap_or(0) as i32;
                values[((idx + delta).rem_euclid(n)) as usize].to_string()
            }
            ValueKind::Int { min, max } => {
                let v: i64 = cur.parse().unwrap_or(min);
                (v + delta as i64).clamp(min, max).to_string()
            }
            ValueKind::Number { min, max, step } => {
                let v: f64 = cur.parse().unwrap_or(min as f64);
                let nv = v + (delta as f64) * step as f64;
                format!("{:.1}", nv.clamp(min as f64, max as f64))
            }
            ValueKind::Bool => (cur != "true").to_string(),
            ValueKind::Language => {
                // 语言列表是动态的（内置 + 外部），步进只在内置与外部之间循环。
                let choices = self.language_choices();
                let n = choices.len() as i32;
                if n == 0 {
                    return;
                }
                let idx = choices
                    .iter()
                    .position(|v| v.eq_ignore_ascii_case(&cur))
                    .unwrap_or(0) as i32;
                choices[((idx + delta).rem_euclid(n)) as usize].clone()
            }
            ValueKind::Text { .. } | ValueKind::Hidden | ValueKind::Theme => return,
        };
        self.set_value(key, &next);
    }

    /// 点「应用」：先把改动写盘（回调由主窗口提供），再回传主窗口。
    fn apply(&mut self, cx: &mut Context<Self>) {
        // 正在编辑的那一格先提交。用户打完数字直接点「应用」，期待的是"按新值保存"；
        // 草稿没提交就去比对，比的是旧值 —— 于是提示"没有变化"，
        // 而他明明刚改过（实测反馈就是这个）。
        if let Some(key) = self.editing {
            if !self.commit_edit(key) {
                // 非法值：留在窗口里让他改。这时候说"已保存"是骗人。
                cx.notify();
                return;
            }
        }
        // 「可比较的文本类型」的值在多行框里，点「应用」这一刻才写回工作副本——
        // 逐键写会把半行（`.t`）也当成扩展名存进去。
        let exts = self.ext_field.read(cx).text();
        self.set_value("text.exts", &exts);

        // 颜色主题页：勾选了「点击应用时未保存的主题自动保存」→ 选中主题的色稿/改名按
        // 「保存主题色」同一口径提交（改名=另存为新主题），其它主题的草稿再逐个提交。
        // 按**工作副本**里的开关判断：用户可能刚把它关掉再点应用。
        if self.config.effective().ui.theme_autosave_on_apply {
            if let Err(k) = self.commit_theme_before_apply() {
                // 改名不合法/已存在：不应用，留窗口让用户先改（与单格非法值不应用同口径）。
                self.notice = Some(k);
                cx.notify();
                return;
            }
        }

        if !option_spec::differs(&self.baseline, self.config.effective()) {
            self.notice = Some(keys::OPT_UNCHANGED);
            cx.notify();
            return;
        }
        self.baseline = self.config.effective().clone();
        self.notice = Some(keys::OPT_CHANGED);

        // 把新配置交给主窗口：它会重建主题、度量、语言，并写盘。
        //
        // ⚠ **推到下一帧**，不能就地调用。
        // 这条 apply 正跑在本窗口自己的 `update` 里；主窗的 `adopt_config`
        // 会把新配置同步回来（`handle.update` 到本窗口），那是**重入同一个 entity**。
        // 实测后果很怪：本窗口这句先改了，主窗那边整段改动哑掉——
        // 表现为"选项窗变了、主窗没变"，正好和没修之前反过来。
        if let Some(shell) = self.shell.upgrade() {
            let cfg = self.config.clone();
            cx.defer(move |cx| {
                shell.update(cx, |shell, cx| {
                    shell.adopt_config(cfg, cx);
                    cx.notify();
                });
            });
        }
        cx.notify();
    }

    fn reset_page(&mut self, cx: &mut Context<Self>) {
        let page = PAGES[self.page.min(PAGES.len() - 1)].key;
        if page == option_view::PAGE_KEYS {
            // 快捷键页的"默认值"= 清掉用户覆盖，全部回到内置键位。
            self.config.reset_keymap();
        } else {
            // 「keymap」这项没有值的规格（它是一张表），跳过去。
            let keys: Vec<&'static str> = option_view::views_of(page)
                .iter()
                .map(|v| v.key)
                .filter(|k| option_spec::spec(k).is_some())
                .collect();
            self.config.reset_keys(&keys);
        }
        self.after_reset(cx);
    }

    /// 恢复**所有**选项默认值（连键位一起）。
    fn reset_all(&mut self, cx: &mut Context<Self>) {
        self.config.reset_all_options();
        self.after_reset(cx);
    }

    /// 恢复默认之后的收尾：草稿作废、多行框强制重灌、给一句结果。
    ///
    /// 少了这三步，"恢复默认"会看起来只生效了一半：正在编辑的那一格还留着旧草稿，
    /// 多行框还显示恢复前的内容。
    fn after_reset(&mut self, cx: &mut Context<Self>) {
        self.editing = None;
        self.edit_buf.clear();
        self.ext_synced.clear();
        self.open_select = None;
        self.theme_drafts.clear();
        self.clear_theme_transient();
        self.notice = Some(keys::OPT_RESET_DONE);
        cx.notify();
    }

    pub(crate) fn adopt_effective(&mut self, live: Settings, svc: ConfigService, cx: &mut Context<Self>) {
        self.seen_effective = live.clone();
        self.baseline = live;
        self.config = svc;
        // 正在编辑的那一格作废：草稿是基于旧值打的，硬留下来会写回旧内容。
        self.editing = None;
        self.edit_buf.clear();
        self.open_select = None;
        // 主题草稿是用户还没保存的编辑：外面改了别的配置不丢它，只清瞬时输入态
        // （文本框内容保留；选中主题真变了时 `theme_page` 会按 `theme_name_for` 同步）。
        self.end_theme_inputs();
        self.sync_ext_field_style(cx);
    }

    /// 把当前生效外观推给多行输入框实体。
    ///
    /// 选项窗自己每帧按 `seen_effective` 重算主题；但 `ext_field` 是独立
    /// `TextField` 实体，建窗时拿的是一份样式拷贝，不推的话切主题后它还是旧底色/旧字色。
    pub(crate) fn sync_ext_field_style(&mut self, cx: &mut Context<Self>) {
        let theme = Theme::from_settings(&self.seen_effective);
        let metrics = Metrics::new(
            &theme,
            crate::Density::from_name(&self.seen_effective.ui.density),
        );
        let family: SharedString = self.seen_effective.ui.font_ui_family.clone().into();
        let size = theme.font_size(FontRole::Small);
        self.ext_field.update(cx, |f, cx| {
            f.set_style(theme, metrics, family, size);
            cx.notify();
        });
    }

    fn revert(&mut self, cx: &mut Context<Self>) {
        // 撤销 = 用基线重建一份配置服务（`boot(None)` 拿到默认，再逐项设回去）。
        // 正在编辑的草稿一并丢掉：它的去处只有一个，就是被撤销。
        self.editing = None;
        self.edit_buf.clear();
        // 清掉"上次灌进去的内容"，下一帧必然按基线重灌：
        // 用户可能改了多行框却没应用，撤销就该把那段没提交的字也撤掉。
        self.ext_synced.clear();
        let mut fresh = ConfigService::boot(None);
        // 主题表要先搬回：基线若选的是自定义主题，下一行 `set("ui.theme", 名字)`
        // 校验要看 `themes` 里有没有它（顺序反了会验证失败）。
        fresh.replace_themes(self.baseline.themes.clone());
        let mut failed = 0;
        for (k, v) in self.baseline.flatten() {
            if option_spec::spec(k).map(|s| s.kind != ValueKind::Hidden).unwrap_or(false)
                && fresh.set(k, &v).is_err()
            {
                failed += 1;
            }
        }
        // 键位表是表结构，单值接口设不进去，单独带过来
        let mut settings = fresh.effective().clone();
        settings.keymap = self.baseline.keymap.clone();
        // 用一份"已就位"的服务替换：boot 之后再逐项 set，等价于把基线搬回来
        self.config = fresh;
        for (k, v) in settings.flatten() {
            if k == "log.sources" || k == "format" {
                continue;
            }
            let _ = self.config.set(k, &v);
        }
        self.config.replace_themes(self.baseline.themes.clone());
        self.theme_drafts.clear();
        self.clear_theme_transient();
        self.notice = Some(keys::OPT_UNCHANGED);
        if failed > 0 {
            self.notice = Some(keys::OPT_ILLEGAL);
        }
        cx.notify();
    }
}

impl Focusable for OptionsWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl DumpState for OptionsWindow {
    fn dump_state(&self) -> serde_json::Value {
        let page = &PAGES[self.page.min(PAGES.len() - 1)];
        serde_json::json!({
            "page": page.key,
            "page_label": page.label_key,
            "pages": PAGES.iter().map(|p| p.key).collect::<Vec<_>>(),
            "rows": option_view::views_of(page.key)
                .iter()
                .map(|v| serde_json::json!({
                    "key": v.key,
                    "label": v.label_key,
                    "widget": match v.widget {
                        Widget::Select => "select",
                        Widget::Stepper => "stepper",
                        Widget::Checkbox => "checkbox",
                        Widget::FontSelect => "fontselect",
                        Widget::Text => "text",
                        Widget::ReadOnly => "readonly",
                        Widget::Lines => "lines",
                        Widget::Folder => "folder",
                        Widget::KeyTable => "keytable",
                        Widget::Buttons => "buttons",
                        Widget::ThemePicker => "themepicker",
                    },
                    "value": self.config.get(v.key).unwrap_or_default(),
                }))
                .collect::<Vec<_>>(),
            "dirty": option_spec::differs(&self.baseline, self.config.effective()),
            "notice": self.notice,
            "theme": {
                "selected": self.selected_theme_name(),
                "names": Self::theme_names(self.config.effective()),
                "custom": crate::app::theme_roles::custom_theme_names(self.config.effective()),
                "unsaved": self.theme_drafts.keys().cloned().collect::<Vec<_>>(),
                "current_name": self.theme_name_buf,
                "name_editing": self.theme_name_editing,
                "hex_editing": self
                    .theme_hex_edit
                    .and_then(|i| Role::ALL.get(i).map(|r| r.key())),
                "chan_editing": self.theme_chan_edit.map(|(i, ch)| format!("{i}:{ch}")),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    // ⚠ 不写 `use super::*`：文件顶上已经有 `use gpui::*`，glob 会连带把 gpui 的
    // `test` 宏拉进来，报"recursion limit reached"（本项目踩过）。只取要用的两样。
    use super::{binding_from_keystroke, is_modifier_key};
    use gpui::{Keystroke, Modifiers};

    /// 按键 → 键位写法（合成键盘事件在自动化里做不出来，只能把这段单独测）。
    #[test]
    fn keystroke_becomes_our_binding_syntax() {
        let k = |key: &str, ctrl: bool, alt: bool, shift: bool| Keystroke {
            key: key.to_string(),
            modifiers: Modifiers {
                control: ctrl,
                alt,
                shift,
                platform: false,
                function: false,
            },
            key_char: None,
        };
        assert_eq!(
            binding_from_keystroke(&k("t", true, false, true)).as_deref(),
            Some("ctrl-shift-t")
        );
        // 大写来自键盘布局，存之前统一小写。
        assert_eq!(
            binding_from_keystroke(&k("F5", false, false, false)).as_deref(),
            Some("f5")
        );
        assert_eq!(
            binding_from_keystroke(&k("comma", true, false, false)).as_deref(),
            Some("ctrl-comma")
        );
        // 只按修饰键：用户还在"按住 Ctrl"，不能就这么存。
        assert_eq!(binding_from_keystroke(&k("control", true, false, false)), None);
        assert!(is_modifier_key("Shift"));
        // 非 ASCII 键名（某些输入法布局）：存进去 `validate_binding` 也会拒。
        assert_eq!(binding_from_keystroke(&k("中", false, false, false)), None);
        // 平台键不进键位：Win 那一下系统先吃，存下来"看着能用、按下去没反应"。
        let win_t = Keystroke {
            key: "t".to_string(),
            modifiers: Modifiers {
                control: true,
                platform: true,
                ..Default::default()
            },
            key_char: None,
        };
        assert_eq!(binding_from_keystroke(&win_t).as_deref(), Some("ctrl-t"));
    }
}
