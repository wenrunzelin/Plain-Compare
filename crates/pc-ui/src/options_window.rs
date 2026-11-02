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
    i18n: I18n,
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
    /// 右键菜单注册状态。`None` = 还没查过（第一次进那一页时查一次，注册/注销后置空重查）。
    ///
    /// 不每帧查注册表：那是 IO，而这一页大部分时间没人看。
    shell_registered: std::cell::Cell<Option<bool>>,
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
        Self {
            config,
            live,
            seen_effective: baseline.clone(),
            baseline,
            page: 0,
            notice: None,
            open_select: None,
            editing: None,
            edit_buf: String::new(),
            font_list: None,
            font_state: std::collections::HashMap::new(),
            i18n: I18n::new(lang),
            shell,
            ext_field,
            ext_synced: String::new(),
            key_capture: None,
            shell_registered: std::cell::Cell::new(None),
            body_scroll: ScrollHandle::new(),
            body_drag: crate::scroll::DragState::shared(),
            // -1 而不是 0：第一帧 `max_offset` 就是 0，用 0 起头会"看起来没变"。
            body_max_off: std::cell::Cell::new(-1.0),
            focus_handle,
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
            ValueKind::Text { .. } | ValueKind::Hidden => return,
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

    /// 跳到某一页（按页标识，不是下标：页顺序会变，标识不会）。
    ///
    /// 找不到就留在原地——菜单里那条导航宁可不动，也不该跳到一页错的。
    pub fn jump_to(&mut self, page_key: &str) {
        if let Some(i) = PAGES.iter().position(|p| p.key == page_key) {
            self.page = i;
            self.open_select = None;
            self.notice = None;
        }
    }

    /// 恢复**当前页**的默认值（关于 / 配置管理两页没有这个按钮）。
    ///
    /// 只动工作副本：真正的落盘仍要按「应用」——恢复默认也是"改配置"，
    /// 不该点一下就悄悄写盘。`撤销改动` 仍然能把它撤回去。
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
        self.notice = Some(keys::OPT_RESET_DONE);
        cx.notify();
    }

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
    pub(crate) fn adopt_effective(&mut self, live: Settings, svc: ConfigService) {
        self.seen_effective = live.clone();
        self.baseline = live;
        self.config = svc;
        // 正在编辑的那一格作废：草稿是基于旧值打的，硬留下来会写回旧内容。
        self.editing = None;
        self.edit_buf.clear();
        self.open_select = None;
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
        self.notice = Some(keys::OPT_UNCHANGED);
        if failed > 0 {
            self.notice = Some(keys::OPT_ILLEGAL);
        }
        cx.notify();
    }

    // ---------- 控件 ----------

    fn select_row(
        &self,
        cx: &mut Context<Self>,
        key: &'static str,
        label: String,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let value = self.value(key);
        let shown = choice_text(&self.i18n, key, &value);
        let is_open = self.open_select == Some(key);

        let toggle = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                this.open_select = if this.open_select == Some(key) {
                    None
                } else {
                    Some(key)
                };
                cx.notify();
            },
        );

        let mut col = div().flex().flex_col().gap(px(2.0)).w_full();
        col = col.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(metrics.gap.value()))
                .child(
                    div()
                        .min_w(px(0.0))
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(label),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(rgb(theme.color(Role::SurfaceAlt)))
                        .border_1()
                        .border_color(rgb(theme.color(Role::Border)))
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(shown)
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextSecondary)))
                                .child(if is_open { "▴" } else { "▾" }),
                        )
                        .on_mouse_down(MouseButton::Left, toggle),
                ),
        );

        if is_open {
            // 就地展开一列：比浮层简单，也不会盖住别的行（M1 够用）。
            let mut list = div().flex().flex_col().gap(px(2.0)).pl(px(small * 1.5));
            // 定时重新比较级别只列到"比较级别"为止——与会话编辑窗一致。
            let shown: Vec<&'static str> = if key == "diff.auto_refresh_level" {
                option_view::level_choices_not_above(
                    option_view::choices_of(key),
                    &self.value("diff.level"),
                )
            } else {
                option_view::choices_of(key).to_vec()
            };
            for v in shown {
                let label = choice_text(&self.i18n, key, v);
                let selected = value.eq_ignore_ascii_case(v);
                let pick = cx.listener(
                    move |this: &mut OptionsWindow,
                          _ev: &MouseDownEvent,
                          _w: &mut Window,
                          cx: &mut Context<OptionsWindow>| {
                        this.set_value(key, v);
                        this.open_select = None;
                        cx.notify();
                    },
                );
                let mut item = div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(if selected {
                        Role::Accent
                    } else {
                        Role::TextPrimary
                    })))
                    .child(label)
                    .on_mouse_down(MouseButton::Left, pick);
                if selected {
                    item = item.bg(rgb(theme.color(Role::Selection)));
                }
                list = list.child(item);
            }
            col = col.child(list);
        }

        col.into_any()
    }

    /// 步进行：`标签   [−] 值 [+]`，**值可以直接点进去打字**。
    ///
    /// 三件事都得有，缺一件就不好用：
    /// - 加减是**看得见的按钮**（原先只有两个灰色字符，用户不知道能点）；
    /// - 点数字进编辑态：把 2000 改成 20，连点 1980 次减号不算"能编辑"；
    /// - 值下面的说明由 `option_view::note_key` 给，见 `render` 里的包装。
    fn stepper_row(
        &self,
        cx: &mut Context<Self>,
        key: &'static str,
        label: String,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let value = self.value(key);
        let editing = self.editing == Some(key);

        // 加减按钮：正在改这一格时**先提交草稿再加减**。
        // 用户打了 100 又去点加号，期望的是 101；把草稿丢掉、从旧值 30 算成 31
        // 是另一种结果，而且看起来像"我刚打的字被吞了"。
        let dec = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                if this.editing == Some(key) && !this.commit_edit(key) {
                    cx.notify();
                    return;
                }
                this.step(key, -1);
                cx.notify();
            },
        );
        let inc = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                if this.editing == Some(key) && !this.commit_edit(key) {
                    cx.notify();
                    return;
                }
                this.step(key, 1);
                cx.notify();
            },
        );
        let start = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                // 灌当前值当草稿：接着改比"从空白打起"少按几次退格。
                this.editing = Some(key);
                this.edit_buf = this.value(key);
                this.open_select = None;
                cx.notify();
            },
        );

        let cell = if editing {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(small * 0.125))
                .justify_center()
                .min_w(px(small * 4.0))
                .px_2()
                .py_1()
                .rounded_md()
                .bg(rgb(theme.color(Role::Surface)))
                .border_1()
                .border_color(rgb(theme.color(Role::Accent)))
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextPrimary)))
                .child(self.edit_buf.clone())
                .child(div().text_color(rgb(theme.color(Role::Accent))).child("|"))
        } else {
            div()
                .flex()
                .items_center()
                .justify_center()
                .min_w(px(small * 4.0))
                .px_2()
                .py_1()
                .rounded_md()
                .bg(rgb(theme.color(Role::SurfaceAlt)))
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextPrimary)))
                .child(value)
                .on_mouse_down(MouseButton::Left, start)
        };

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(metrics.gap.value()))
            .child(
                div()
                    .min_w(px(0.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(small * 0.25))
                    .child(step_button("−", theme, small, dec))
                    .child(cell)
                    .child(step_button("+", theme, small, inc)),
            )
            .into_any()
    }

    /// 多行文本行：标签在左、框占满右侧。
    ///
    /// 标签**顶对齐**：框有六行高，居中对齐会让标签飘在中间，读的人得先找它。
    fn lines_row(&self, label: String, theme: Theme, small: f32) -> AnyElement {
        div()
            .w_full()
            .flex()
            .flex_row()
            .items_start()
            .gap(px(12.0))
            .child(
                div()
                    .flex_none()
                    .w(px(small * 9.0))
                    .pt(px(4.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(label),
            )
            // 外面必须再包一层**横向**容器：`TextField` 自身在宽度未指定时写的是
            // `flex_1()`——在列里 flex 主轴是高度，它会被拉成整列高、内容从页面顶上
            // 开始画（实测：那串扩展名糊在所有行上面）。套一层 row，`flex_1` 才回到宽度。
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_row()
                    .items_start()
                    .child(self.ext_field.clone()),
            )
            .into_any()
    }

    fn checkbox_row(
        &self,
        cx: &mut Context<Self>,
        key: &'static str,
        label: String,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let on = self.value(key) == "true";
        // 两个元素都要接点击，而 `listener` 返回闭包（不 Copy）——
        // 同一个闭包用两次会被编译器拦下。各建一个，逻辑相同。
        let mark_listener = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                let next = if this.value(key) == "true" { "false" } else { "true" };
                this.set_value(key, next);
                cx.notify();
            },
        );
        let text_listener = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                let next = if this.value(key) == "true" { "false" } else { "true" };
                this.set_value(key, next);
                cx.notify();
            },
        );
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(metrics.gap.value()))
            .child(
                div()
                    .w(px(small * 1.1))
                    .h(px(small * 1.1))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(theme.color(Role::Border)))
                    .bg(rgb(theme.color(if on { Role::Accent } else { Role::Surface })))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::Surface)))
                    .child(if on { "✓" } else { "" })
                    .on_mouse_down(MouseButton::Left, mark_listener),
            )
            .child(
                div()
                    // 长标签要能换行，不能把复选框顶出窗口（字号放大后才会露出来）。
                    .min_w(px(0.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(label)
                    .on_mouse_down(MouseButton::Left, text_listener),
            )
            .into_any()
    }

    /// 字体下拉：选项来自系统已安装字体。
    ///
    /// `&mut self`：展开时要给这一处按 key 建/取滚动状态（`font_state`），
    /// 借用不可变的话只能靠 `Option`，反而到处要处理"取不到"。
    fn font_select_row(
        &mut self,
        cx: &mut Context<Self>,
        key: &'static str,
        label: String,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let value = self.value(key);
        let is_open = self.open_select == Some(key);

        let toggle = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                if this.open_select == Some(key) {
                    this.open_select = None;
                } else {
                    this.open_select = Some(key);
                    // 展开时滚到当前值：字体列表几百项，当前值按字母序可能排在最后，
                    // 不滚过去用户得自己翻——他会以为当前值不在列表里。
                    let cur = this.value(key);
                    if let Some(idx) = this
                        .font_list
                        .as_ref()
                        .and_then(|v| v.iter().position(|f| f.eq_ignore_ascii_case(&cur)))
                    {
                        // 立刻滚没用：这时列表还没布局，`scroll_to_item` 拿不到项的位置。
                        // 推到下一帧——那一帧列表已经画出来，滚才有目标。
                        // `defer` 的闭包只拿得到 `App`，所以要带上自己的 entity 句柄。
                        let me = cx.entity();
                        cx.defer(move |cx| {
                            me.update(cx, |this, cx| {
                                // 滚的是**这一处**下拉自己那份，不是别处的。
                                if let Some(st) = this.font_state.get(key) {
                                    st.scroll.scroll_to_item(idx);
                                }
                                cx.notify();
                            });
                        });
                    }
                }
                cx.notify();
            },
        );

        let mut col = div().flex().flex_col().gap(px(2.0)).w_full();
        col = col.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(metrics.gap.value()))
                .child(
                    div()
                        .min_w(px(0.0))
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(label),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px_2()
                        .py_1()
                        .min_w(px(180.0))
                        .rounded_md()
                        .bg(rgb(theme.color(Role::SurfaceAlt)))
                        .border_1()
                        .border_color(rgb(theme.color(Role::Border)))
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(if value.is_empty() {
                            "(default)".to_string()
                        } else {
                            value.clone()
                        })
                        .child(
                            div()
                                .text_color(rgb(theme.color(Role::TextSecondary)))
                                .child(if is_open { "▴" } else { "▾" }),
                        )
                        .on_mouse_down(MouseButton::Left, toggle),
                ),
        );

        if is_open {
            // 限高 + 真滚动：几百个字体必须能翻到底，不能靠"只显示前 24 个"糊弄。
            //
            // 滚动位置与拖动状态都**按 key 各取一份**：原先这里只有一份
            // `ScrollHandle`，外加上一个写死的元素 id `"font-list"`——两处字体下拉
            // 共用同一份，滚一个另一个跟着滚（实测反馈）。
            let fonts = self.font_list.as_deref().unwrap_or(&[]);
            let viewport_h = (small * 14.0).max(160.0);
            // 直接子项个数 = 字体数；空列表时有一个"(no fonts found)"占位行。
            let items = fonts.len().max(1);

            let state = self.font_state.entry(key).or_default();
            let scroll = state.scroll.clone();
            let drag = state.drag.clone();
            // 首帧 `max_offset` 还是 0（布局没跑过），滚动条会被判成"没有溢出"。
            // 一处补一帧就够：字体列表在进程内不变，量到一次之后几何就一直有效。
            if !state.settled.get() {
                state.settled.set(true);
                let id = cx.entity().entity_id();
                cx.defer(move |app| app.notify(id));
            }
            // 内容高优先用**真实布局**（首末子项的距离），量不到才退回"行数 × 估高"。
            // 估高会把滑块画在高一点或低一点的位置——字体行的实际高度由字号与
            // `py_1` 一起决定，估不准。
            let content_h = {
                let measured = crate::scroll::measured_content_h(&scroll, items);
                if measured > 0.0 {
                    measured
                } else {
                    items as f32 * small * 1.9
                }
            };

            let mut list = div()
                // id 必须带 key：两处字体下拉同时展开时，同名 id 会共用一份元素状态。
                .id(SharedString::from(format!("font-list-{key}")))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .pr(px(6.0))
                .max_h(px(viewport_h))
                .overflow_y_scroll()
                .track_scroll(&scroll);

            if fonts.is_empty() {
                list = list.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextDisabled)))
                        // 枚举不到系统字体时说清楚，而不是给个空列表。
                        .child("(no fonts found)"),
                );
            }

            for fam in fonts {
                let selected = value.eq_ignore_ascii_case(fam);
                let pick_name = fam.clone();
                let pick = cx.listener(
                    move |this: &mut OptionsWindow,
                          _ev: &MouseDownEvent,
                          _w: &mut Window,
                          cx: &mut Context<OptionsWindow>| {
                        this.set_value(key, &pick_name);
                        this.open_select = None;
                        cx.notify();
                    },
                );
                let mut item = div()
                    .px_2()
                    // 列表项用它**自己的字体**渲染：选之前就能看见长什么样。
                    .font_family(fam.clone())
                    .py_1()
                    .rounded_md()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(if selected {
                        Role::Accent
                    } else {
                        Role::TextPrimary
                    })))
                    .child(fam.clone())
                    .on_mouse_down(MouseButton::Left, pick);
                if selected {
                    item = item.bg(rgb(theme.color(Role::Selection)));
                }
                list = list.child(item);
            }

            // 滚动条走共用的那一份实现（`crate::scroll`）：能看位置、能拖、能点轨道跳页。
            let bar = crate::scroll::v_scroll_bar(
                &scroll,
                content_h,
                theme,
                small,
                &drag,
                cx.entity().entity_id(),
            );

            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(4.0))
                    .pl(px(small * 1.5))
                    .child(div().flex_1().min_w(px(0.0)).child(list))
                    .children(bar),
            );
        }

        col.into_any()
    }

    /// 文本项：平时是一行值（可点），点了变成输入框。
    ///
    /// 只用键盘的 ASCII 输入：字体名与路径都是英文。中文要等 IME 组字（M6），
    /// 那时把这里换成真正的输入控件即可，呈现表不用动。
    fn text_row(
        &self,
        cx: &mut Context<Self>,
        key: &'static str,
        label: String,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let value = self.value(key);
        let editing = self.editing == Some(key);

        let start = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                // 切换到这一项：把当前值灌进草稿，别让上一次的半截字串留着。
                this.editing = Some(key);
                this.edit_buf = this.value(key);
                this.open_select = None;
                cx.notify();
            },
        );

        let right = if editing {
            // 编辑态：框 + 草稿 + 光标。光标用一个竖线字符，M1 不做闪烁。
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .px_2()
                .py_1()
                .min_w(px(180.0))
                .rounded_md()
                .bg(rgb(theme.color(Role::Surface)))
                .border_1()
                .border_color(rgb(theme.color(Role::Accent)))
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextPrimary)))
                .child(self.edit_buf.clone())
                .child(
                    div()
                        .text_color(rgb(theme.color(Role::Accent)))
                        .child("|"),
                )
        } else {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .px_2()
                .py_1()
                .rounded_md()
                .bg(rgb(theme.color(Role::SurfaceAlt)))
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .text_size(px(small))
                .child(
                    div()
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(if value.is_empty() {
                            "—".to_string()
                        } else {
                            value
                        }),
                )
                .on_mouse_down(MouseButton::Left, start)
        };

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(metrics.gap.value()))
            .child(
                div()
                    .min_w(px(0.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(label),
            )
            .child(right)
            .into_any()
    }

    /// 右键菜单：状态 + 注册 / 注销。
    ///
    /// 三个必须说清的点（少一个用户就会以为"注册了但没用"）：
    /// 1. **认的是这个 exe**：注册项里写死了 exe 路径，程序挪了位置旧键就失效，
    ///    所以状态按"指向的是不是我"判，不是"有没有这个键"；
    /// 2. 注册失败要说话（写注册表可能被安全软件拦），不能静默；
    /// 3. 注销对"本来就没注册"也算成功——用户的目的是让它不在。
    fn shell_menu_block(
        &self,
        cx: &mut Context<Self>,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let gap = metrics.gap.value();
        let exe = std::env::current_exe().ok();
        let registered = match self.shell_registered.get() {
            Some(v) => v,
            None => {
                let v = exe
                    .as_deref()
                    .map(pc_platform::shell_menu::is_registered)
                    .unwrap_or(false);
                self.shell_registered.set(Some(v));
                v
            }
        };

        // 菜单文字按当前语言取好，带进 listener：注册表里存的是那一刻的文案，
        // 换语言后要再点一次「注册」才会更新（这是注册表本身的特性，不是漏了）。
        // 第二项是**前后两段**（中间夹左侧名字）——注册表里存的是拼好的整串，
        // 所以每次改左侧都必须重写一次（见 `shell_menu::set_left`）。
        // 第二项拆成**前缀 + 两种后缀**：中间夹左侧名字，文件用「精确比较」、
        // 文件夹用「比较」（文件夹比较没有"精确"一说）。挂点也按类型选，见 `with_slots`。
        let texts = pc_platform::shell_menu::ShellMenuText {
            left: self.i18n.t(keys::OPT_SHELL_LEFT_TEXT).to_string(),
            with_prefix: self.i18n.t(keys::OPT_SHELL_WITH_PREFIX).to_string(),
            with_file_suffix: self.i18n.t(keys::OPT_SHELL_WITH_SUFFIX_FILE).to_string(),
            with_dir_suffix: self.i18n.t(keys::OPT_SHELL_WITH_SUFFIX_DIR).to_string(),
        };
        let do_register = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                let ok = match std::env::current_exe() {
                    Ok(path) => pc_platform::shell_menu::register(&path, &texts).is_ok(),
                    Err(_) => false,
                };
                this.shell_registered.set(None);
                this.notice = Some(if ok {
                    keys::OPT_SHELL_DONE_ON
                } else {
                    keys::OPT_SHELL_FAILED
                });
                cx.notify();
            },
        );
        let do_unregister = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  _w: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                let ok = pc_platform::shell_menu::unregister().is_ok();
                this.shell_registered.set(None);
                this.notice = Some(if ok {
                    keys::OPT_SHELL_DONE_OFF
                } else {
                    keys::OPT_SHELL_FAILED
                });
                cx.notify();
            },
        );

        let button = |label: String, accent: bool| {
            div()
                .px_3()
                .py_1()
                .rounded_md()
                .bg(rgb(theme.color(Role::SurfaceAlt)))
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .text_size(px(small))
                .text_color(rgb(theme.color(if accent {
                    Role::Accent
                } else {
                    Role::TextPrimary
                })))
                .child(label)
        };

        div()
            .flex()
            .flex_col()
            .gap(px(gap / 2.0))
            .w_full()
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(if registered {
                        Role::Accent
                    } else {
                        Role::TextSecondary
                    })))
                    .child(
                        self.i18n
                            .t(if registered {
                                keys::OPT_SHELL_STATE_ON
                            } else {
                                keys::OPT_SHELL_STATE_OFF
                            })
                            .to_string(),
                    ),
            )
            // 「当前记住的左侧」：没有它，用户看不出第二项到底跟谁比。
            // 路径单独渲染（不塞进句子）：文案里不放变量是既定口径。
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(gap / 2.0))
                    .w_full()
                    .text_size(px(small))
                    .child(
                        div()
                            .flex_none()
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(self.i18n.t(keys::OPT_SHELL_LEFT_STATE).to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_color(rgb(theme.color(Role::TextPrimary)))
                            .child(
                                pc_platform::shell_menu::left_path().unwrap_or_else(|| "-".into()),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(gap))
                    .child(
                        button(self.i18n.t(keys::OPT_SHELL_REGISTER).to_string(), true)
                            .on_mouse_down(MouseButton::Left, do_register),
                    )
                    .child(
                        button(self.i18n.t(keys::OPT_SHELL_UNREGISTER).to_string(), false)
                            .on_mouse_down(MouseButton::Left, do_unregister),
                    ),
            )
            .into_any_element()
    }

    /// 目录项：只读一行路径 + 「浏览…」。
    ///
    /// **不给手打**（搭档定）：手打要验存在、可写、别差一个字符，这些在点选这条路上
    /// 天然都对。取消选择 = 不改。选完当场验可写：不可写就拒绝并说清原因，
    /// 而不是存下去、等下次启动静默回落到默认目录（那样用户只会以为"改了没生效"）。
    fn folder_row(
        &self,
        cx: &mut Context<Self>,
        key: &'static str,
        label: String,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        let value = self.value(key);
        let is_default = value.trim().is_empty();
        // 没选过时显示**真正的落点**（exe 旁的 Logs），不是一个空格子——
        // 用户得知道日志现在到底写在哪。
        let shown = if is_default {
            pc_platform::exe_dir()
                .map(|d| d.join("Logs").display().to_string())
                .unwrap_or_default()
        } else {
            value.clone()
        };
        let browse = cx.listener(
            move |this: &mut OptionsWindow,
                  _ev: &MouseDownEvent,
                  window: &mut Window,
                  cx: &mut Context<OptionsWindow>| {
                let owner = crate::hwnd_of(window);
                if let Some(dir) = pc_platform::picker::pick_folder(owner) {
                    match pc_platform::log::ensure_writable_dir(std::path::Path::new(&dir)) {
                        Ok(()) => this.set_value(key, &dir),
                        Err(_) => this.notice = Some(keys::OPT_LOG_DIR_BAD),
                    }
                }
                cx.notify();
            },
        );

        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(metrics.gap.value()))
            .child(
                div()
                    .min_w(px(0.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(small * 0.5))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .min_w(px(small * 10.0))
                            .max_w(px(small * 26.0))
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .bg(rgb(theme.color(Role::SurfaceAlt)))
                            .border_1()
                            .border_color(rgb(theme.color(Role::Border)))
                            .text_size(px(small))
                            .text_color(rgb(theme.color(if is_default {
                                Role::TextSecondary
                            } else {
                                Role::TextPrimary
                            })))
                            .child(shown),
                    )
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .bg(rgb(theme.color(Role::SurfaceAlt)))
                            .border_1()
                            .border_color(rgb(theme.color(Role::Border)))
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::Accent)))
                            .child(self.i18n.t(keys::CMP_BROWSE).to_string())
                            .on_mouse_down(MouseButton::Left, browse),
                    ),
            )
            .into_any()
    }

    fn readonly_row(
        &self,
        key: &'static str,
        label: String,
        theme: Theme,
        metrics: Metrics,
        small: f32,
    ) -> AnyElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(metrics.gap.value()))
            .child(
                div()
                    .min_w(px(0.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextDisabled)))
                    // 空值显示成「—」：留白会让人以为控件没渲染出来。
                    .child({
                        let v = self.value(key);
                        if v.is_empty() { "—".to_string() } else { v }
                    })
                    .child(
                        div()
                            .child(format!("· {}", self.i18n.t(keys::OPT_M6_ONLY))),
                    ),
            )
            .into_any()
    }

    /// 键位表：一行一个命令。M1 只读显示，改键要输入框（M6）。
    /// 快捷键表：一行一个命令，**键位可点改**，冲突的标红。
    ///
    /// 三件事一起做（缺一件这页就还是"只能看"）：
    /// 1. 点键位 → 进抓键态，下一键就是新键位（Esc 走人）；
    /// 2. 冲突**当场显示**：同一组键给了两条命令，按下去只会有一条生效——
    ///    用户不看这一页就永远不知道自己的 Ctrl+W 被谁抢了；
    /// 3. 标明这一条是内置值还是用户改过的，`恢复本页默认值` 才有"会变哪几条"的预期。
    fn key_table(&self, cx: &mut Context<Self>, theme: Theme, metrics: Metrics, small: f32) -> AnyElement {
        let keymap = &self.config.effective().keymap;
        let conflicts = self.binding_conflicts();
        let mono = theme.font_size(FontRole::Mono);

        // `w_full` + `min_w(0)`：这张表是**整行**的宽度基准。少了它，行宽按内容
        // 算（标签 + 键位框），一旦内容比右栏宽，整张表就溢出到窗口外，
        // 键位框右边被窗口裁掉——用户看到的正是「快捷键框显示不全」。
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(metrics.gap.value() / 2.0))
            .w_full()
            .min_w(px(0.0));
        col = col.child(
            div()
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::TextSecondary)))
                .child(self.i18n.t(keys::OPT_KEYS_CLICK).to_string()),
        );
        if !conflicts.is_empty() {
            col = col.child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::Danger)))
                    .child(self.i18n.t(keys::OPT_KEYS_CONFLICT_NOTE).to_string()),
            );
        }

        for id in pc_core::CommandId::ALL {
            let overridden = keymap.contains_key(id.key());
            let binding = keymap
                .get(id.key())
                .cloned()
                .unwrap_or_else(|| id.default_binding().to_string());
            let capturing = self.key_capture == Some(id.key());
            let conflicted = !binding.is_empty()
                && conflicts.iter().any(|(b, ids)| {
                    b == &binding && ids.iter().any(|other| *other != id)
                });

            let cmd_key = id.key();
            let start = cx.listener(
                move |this: &mut OptionsWindow,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<OptionsWindow>| {
                    this.key_capture = Some(cmd_key);
                    this.notice = None;
                    cx.notify();
                },
            );

            let shown = if capturing {
                self.i18n.t(keys::OPT_KEYS_PRESS).to_string()
            } else if binding.is_empty() {
                "—".to_string()
            } else {
                binding.clone()
            };
            let key_color = if capturing {
                Role::Accent
            } else if conflicted {
                Role::Danger
            } else if binding.is_empty() {
                Role::TextDisabled
            } else if overridden {
                Role::TextPrimary
            } else {
                Role::TextSecondary
            };

            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(metrics.gap.value()))
                    .w_full()
                    .child(
                        // 命令名吃掉"剩下的宽度"：`flex_1` 让它成为可让出的那一方，
                        // 键位框（`flex_none`）才不会被压扁。名字实在太长就裁掉——
                        // 宁可名字少几个字，也不能让键位看不见（键位才是这一页要改的东西）。
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextPrimary)))
                            .child(self.i18n.t(id.name_key()).to_string()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_none()
                            .gap(px(small * 0.5))
                            .children((!conflicted).then(|| {
                                div()
                                    .flex_none()
                                    .whitespace_nowrap()
                                    .text_size(px(small))
                                    .text_color(rgb(theme.color(Role::TextDisabled)))
                                    .child(if overridden {
                                        self.i18n.t(keys::OPT_KEYS_CUSTOM).to_string()
                                    } else {
                                        self.i18n.t(keys::OPT_KEYS_BUILTIN).to_string()
                                    })
                                    .into_any()
                            }))
                            .children(conflicted.then(|| {
                                div()
                                    .flex_none()
                                    .whitespace_nowrap()
                                    .text_size(px(small))
                                    .text_color(rgb(theme.color(Role::Danger)))
                                    .child(self.i18n.t(keys::OPT_KEYS_CONFLICT).to_string())
                                    .into_any()
                            }))
                            .child(
                                div()
                                    // 这一格是这一页的主角：`flex_none` + `nowrap`，
                                    // 宽度就是"键名 + 内边距"，谁也别想把它压扁。
                                    .flex_none()
                                    .whitespace_nowrap()
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .bg(rgb(theme.color(if capturing {
                                        Role::Selection
                                    } else {
                                        Role::SurfaceAlt
                                    })))
                                    .border_1()
                                    .border_color(rgb(theme.color(if capturing {
                                        Role::Accent
                                    } else {
                                        Role::Border
                                    })))
                                    .text_size(px(mono))
                                    .text_color(rgb(theme.color(key_color)))
                                    .child(shown)
                                    .on_mouse_down(MouseButton::Left, start),
                            ),
                    ),
            );
        }
        col.into_any()
    }

    /// 把抓到的一组键落到某条命令上：校验 → 查冲突 → 写工作副本。
    ///
    /// 冲突**当场拒绝**并要求用户换一个：允许存下去的话，界面上会有两条命令
    /// 抢同一个键，"按下去谁生效"取决于注册顺序——那种 bug 从界面上看不出来。
    fn assign_binding(&mut self, cmd: &'static str, raw: &str, cx: &mut Context<Self>) {
        let normalized = match pc_core::command::validate_binding(raw) {
            Ok(b) => b,
            Err(_) => {
                self.key_capture = None;
                self.notice = Some(keys::OPT_KEYS_BAD);
                cx.notify();
                return;
            }
        };
        let taken = pc_core::CommandId::ALL
            .iter()
            .any(|id| id.key() != cmd && self.effective_binding(*id) == normalized);
        self.key_capture = None;
        if taken {
            self.notice = Some(keys::OPT_KEYS_TAKEN);
            cx.notify();
            return;
        }
        match self.config.set_keymap(cmd, &normalized) {
            Ok(()) => self.notice = None,
            Err(_) => self.notice = Some(keys::OPT_KEYS_BAD),
        }
        cx.notify();
    }

    /// 某条命令当前生效的键位（有覆盖用覆盖，没有用内置）。
    fn effective_binding(&self, id: pc_core::CommandId) -> String {
        self.config
            .effective()
            .keymap
            .get(id.key())
            .cloned()
            .unwrap_or_else(|| id.default_binding().to_string())
    }

    /// 冲突：同一组键被两条以上命令用着（空键位不算）。
    fn binding_conflicts(&self) -> Vec<(String, Vec<pc_core::CommandId>)> {
        let keymap = &self.config.effective().keymap;
        let mut by_binding: Vec<(String, Vec<pc_core::CommandId>)> = Vec::new();
        for id in pc_core::CommandId::ALL {
            let binding = keymap
                .get(id.key())
                .cloned()
                .unwrap_or_else(|| id.default_binding().to_string());
            if binding.is_empty() {
                continue;
            }
            match by_binding.iter_mut().find(|(b, _)| *b == binding) {
                Some((_, ids)) => ids.push(id),
                None => by_binding.push((binding, vec![id])),
            }
        }
        by_binding.retain(|(_, ids)| ids.len() > 1);
        by_binding
    }

    /// 空壳页的"缺什么"。
    fn pending_block(&self, page: &str, theme: Theme, metrics: Metrics, small: f32) -> AnyElement {
        let mut col = div().flex().flex_col().gap(px(metrics.gap.value() / 2.0));
        for (what, when) in option_view::pending_of(page) {
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(metrics.gap.value()))
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(self.i18n.t(what).to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextDisabled)))
                            .child(self.i18n.t(when).to_string()),
                    ),
            );
        }
        col.into_any()
    }
}

impl Render for OptionsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 文案自愈：`I18n` 是构造时灌进来的**快照**，而主题、字号、字体族
        // 都是每次渲染从配置现算的。所以改完语言"主窗变了这里不变"——
        // 根因不是窗口是否独立，是这一处把派生状态缓存住了。
        //
        // 每帧比一次 tag（字符串比较，极便宜），不一致就按当前配置重建。
        // 两条路径都覆盖：
        //   · 选项窗内改语言 → apply 后下一帧自愈；
        //   · 主窗按快捷键切语言 → `sync_config` 换了 config，下一帧自愈。
        // 不搞"谁推给谁"：推送要在两个窗口之间架线，而架线正是这类 bug 的来源。
        // ① 先跟主窗对齐"已生效值"。
        //
        // 这是**拉**：每帧问一次主窗"现在生效的是什么"。它变了说明外面有人改了
        // 配置（菜单切主题、快捷键切语言、别处应用了设置），本窗口就把工作副本
        // 换成新的，未提交的草稿一并作废——那份草稿是建立在旧值上的。
        //
        // 之前靠主窗 `handle.update` 推过来，而那条路在 apply 时会重入自己
        // （见 `apply` 里的注释），可靠性没法保证。拉取没有这个问题。
        let live_now = self.live.borrow().clone();
        if live_now != self.seen_effective {
            // 外面有人改了配置（菜单切主题、快捷键切语言、别处应用了设置）。
            // 工作副本整体换成新的：旧草稿建立在旧值上，留着会写回旧内容。
            let mut fresh = ConfigService::boot(None);
            let pairs: Vec<(String, String)> = live_now
                .flatten()
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect();
            let _ = fresh.set_many(&pairs);
            self.seen_effective = live_now.clone();
            self.baseline = live_now;
            self.config = fresh;
            self.editing = None;
            self.edit_buf.clear();
            self.open_select = None;
        }

        let want_tag = self.seen_effective.ui.language.clone();
        if self.i18n.tag() != want_tag {
            let (pack, _) = pc_core::lang::load(&want_tag, None);
            self.i18n = I18n::new(pack);
        }

        // 字体列表只在首次渲染时枚举一次：枚举系统字体不算便宜，
        // 而它在一进程里不会变（装字体要重启程序才看得见，这点与其它软件一致）。
        if self.font_list.is_none() {
            let mut names = cx.text_system().all_font_names();
            // 以 `.` 开头的是 gpui / 系统的内部标识（`.SystemUIFont`、`.ZedMono`），
            // 不是用户能理解的字体名——列出来只会让人困惑，选了也没有意义。
            names.retain(|n| !n.starts_with('.'));
            names.sort_by_key(|n| n.to_lowercase());
            names.dedup();
            self.font_list = Some(names);
        }

        let theme = self.theme();
        let metrics = self.metrics();
        let small = theme.font_size(FontRole::Small);
        let gap = metrics.gap.value();
        let page_key = PAGES[self.page.min(PAGES.len() - 1)].key;

        // 「可比较的文本类型」的值在实体里，不在 config 里：每帧把 config 的规范形
        // 与它对齐，但**只在它没有焦点时**覆盖——否则用户打到一半就被整段重置。
        // `ext_synced` 记住"上次灌进去的是什么"，config 没变就不动它。
        if page_key == option_view::PAGE_TEXT {
            let want = pc_core::text_rules::parse_exts(&self.value("text.exts")).join("\n");
            let focused = self.ext_field.read(cx).focus_handle().is_focused(window);
            if !focused && self.ext_synced != want {
                self.ext_field
                    .update(cx, |f, cx| f.set_text(want.clone(), cx));
                self.ext_synced = want;
            }
        }

        // 左栏：八页
        // 宽度跟着字号走：最长页名「文件夹比较默认设置」九个字，
        // 12 倍小字号（默认 13 → 156）刚好放下；写死 156 的话字号一放大就折行。
        let mut tabs = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .flex_none()
            .w(px(small * 12.0));
        for (i, p) in PAGES.iter().enumerate() {
            let selected = i == self.page;
            let label = self.i18n.t(p.label_key).to_string();
            let pick = cx.listener(
                move |this: &mut OptionsWindow,
                      _ev: &MouseDownEvent,
                      _w: &mut Window,
                      cx: &mut Context<OptionsWindow>| {
                    this.page = i;
                    this.open_select = None;
                    this.notice = None;
                    cx.notify();
                },
            );
            let mut tab = div()
                .px_2()
                .py_1()
                .rounded_md()
                .text_size(px(small))
                .text_color(rgb(theme.color(if selected {
                    Role::TextPrimary
                } else {
                    Role::TextSecondary
                })))
                .child(label)
                .on_mouse_down(MouseButton::Left, pick);
            if selected {
                tab = tab.bg(rgb(theme.color(Role::Selection)));
            }
            tabs = tabs.child(tab);
        }

        // 右栏：当前页的项，按呈现表逐行渲染
        // `min_w(0)` 是给右栏的：body 的内容（尤其键位表）比可视区宽时，
        // 默认的 min-content 会把它顶成"比槽还宽"，于是整列横向溢出被窗口裁。
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(gap))
            .flex_1()
            .w_full()
            .min_w(px(0.0))
            // 右边留出滚动条的位置：不留的话最右那一列（键位框、下拉框）
            // 会**紧贴甚至压到滚动条上**——字号越大越明显（24 档实测贴住了）。
            .pr(px(gap / 2.0));
        for v in option_view::views_of(page_key) {
            let label = self.i18n.t(v.label_key).to_string();
            let row = match v.widget {
                Widget::Select => self.select_row(cx, v.key, label, theme, metrics, small),
                Widget::Stepper => self.stepper_row(cx, v.key, label, theme, metrics, small),
                Widget::Checkbox => self.checkbox_row(cx, v.key, label, theme, metrics, small),
                Widget::FontSelect => {
                    self.font_select_row(cx, v.key, label, theme, metrics, small)
                }
                Widget::Text => self.text_row(cx, v.key, label, theme, metrics, small),
                Widget::ReadOnly => self.readonly_row(v.key, label, theme, metrics, small),
                Widget::Lines => self.lines_row(label, theme, small),
                Widget::Folder => self.folder_row(cx, v.key, label, theme, metrics, small),
                Widget::KeyTable => self.key_table(cx, theme, metrics, small),
                // 按钮组 M6 才接（导入导出要文件对话框），先按待实现显示。
                Widget::Buttons => self.pending_block(page_key, theme, metrics, small),
            };
            // 说明文字跟行一起出现。这类规则（"0 = 不清理""达到上限先裁最旧的"）
            // 光看值猜不出来，只在 `default_config.toml` 的注释里写等于没写——
            // 用户改的是界面，不会去翻配置文件。
            let row = match option_view::note_key(v.key) {
                Some(nk) => div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(row)
                    .child(
                        div()
                            .text_size(px(theme.font_size(FontRole::Small)))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(self.i18n.t(nk).to_string()),
                    )
                    .into_any(),
                None => row,
            };
            body = body.child(row);
        }
        // 右键菜单页没有配置值，整页就是一个动作区（注册 / 注销）。
        if page_key == option_view::PAGE_SHELL {
            body = body.child(self.shell_menu_block(cx, theme, metrics, small));
        }

        // 这一页还缺什么：**不管有没有字段都要显示**。
        // 只在空壳页显示的话，快捷键页（有表格）就漏了"改键还没做"这条——
        // 用户会以为改键本来就不支持，而不是"还没做"。
        let pending = option_view::pending_of(page_key);
        if !pending.is_empty() {
            body = body
                .child(
                    div()
                        .w_full()
                        .h(px(1.0))
                        .bg(rgb(theme.color(Role::Divider))),
                )
                .child(self.pending_block(page_key, theme, metrics, small));
        }

        // 右栏标题：**每页都有**。左栏那个页签只是"我在第几格"，
        // 而标题要说清"这一页改的是谁"——尤其「文件夹比较默认设置」这一页，
        // 它与会话编辑窗里的「比较 / 过滤」长得一样，但改这里只影响**新建**的会话。
        let page = &PAGES[self.page.min(PAGES.len() - 1)];
        // 恢复默认的两个入口（搭档要的"测试前清成出厂"那一下）：
        // 页级一个在页标题右边，全局一个在底栏「撤销改动」前面。
        let reset_page_now = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<OptionsWindow>| {
                this.reset_page(cx);
            },
        );
        let reset_all_now = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<OptionsWindow>| {
                this.reset_all(cx);
            },
        );
        // 关于页只读、配置管理页不是"选项"——这两页不给恢复按钮。
        // 关于页只读；配置管理页不是"选项"；右键菜单页没有可恢复的值——
        // 它整页是一个动作（注册/注销），"恢复默认"在那里没有意义。
        let can_reset_page = !matches!(
            page.key,
            option_view::PAGE_ABOUT | option_view::PAGE_MANAGE | option_view::PAGE_SHELL
        );

        // 标题与页说明**留在滚动区外**：它们是"这一页是什么"的招牌，
        // 跟着行一起滚走的话，滚到下面就不知道自己在哪一页了。
        let mut head = div()
            .flex()
            .flex_col()
            .gap(px(gap))
            .w_full()
            .min_w(px(0.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(gap))
                    .w_full()
                    .child(
                        div()
                            // 标题可以比页签长：页签要保持短、要对齐，标题才说得全。
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(theme.font_size(FontRole::Heading)))
                            .text_color(rgb(theme.color(Role::TextPrimary)))
                            .child(
                                self.i18n
                                    .t(option_view::page_title(page.key).unwrap_or(page.label_key))
                                    .to_string(),
                            ),
                    )
                    .children(can_reset_page.then(|| {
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
                            .child(self.i18n.t(keys::OPT_RESET_PAGE).to_string())
                            .on_mouse_down(MouseButton::Left, reset_page_now)
                            .into_any()
                    })),
            );
        // 页说明紧贴标题（不跟着下面的行留 gap）：它是标题的注脚，不是一条设置。
        if let Some(nk) = option_view::page_note(page_key) {
            head = head.child(
                div()
                    .mt(px(-gap + 2.0))
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(self.i18n.t(nk).to_string()),
            );
        }

        // 行区可滚：字号越大行越高，32 档下「文本比较」页根本装不进 680 高的窗口。
        // 内容高取滚动容器的**直接子元素**（这一列）的布局高度，与编辑窗同一个口径。
        let content_h = self
            .body_scroll
            .bounds_for_item(0)
            .map(|b| f32::from(b.size.height))
            .unwrap_or(0.0);
        let max_off_now: f32 = self.body_scroll.max_offset().height.into();
        if (self.body_max_off.get() - max_off_now).abs() > 0.5 {
            self.body_max_off.set(max_off_now);
            let id = cx.entity().entity_id();
            cx.defer(move |app| app.notify(id));
        }
        let body_bar = crate::scroll::v_scroll_bar(
            &self.body_scroll,
            content_h,
            theme,
            small,
            &self.body_drag,
            cx.entity().entity_id(),
        );
        let right_pane = div()
            .flex_1()
            // `min_w(0)` 不是装饰：flex 子项默认不肯缩到 min-content 以下，
            // 而一行中文没有空格，min-content 就是**整句宽**——
            // 说明文字一长，右边的值控件就被顶出窗口（实测那一版全看不见了）。
            .min_w(px(0.0))
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .gap(px(gap))
            .child(head)
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .flex_row()
                    .gap(px(gap / 2.0))
                    .child(
                        div()
                            .id("options-body")
                            .flex_1()
                            .min_w(px(0.0))
                            .min_h(px(0.0))
                            .overflow_y_scroll()
                            .track_scroll(&self.body_scroll)
                            .child(body),
                    )
                    .children(body_bar),
            );
        let notice = self
            .notice
            .map(|k| self.i18n.t(k).to_string())
            .unwrap_or_else(|| self.i18n.t(keys::OPT_HINT).to_string());

        let apply = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<OptionsWindow>| {
                this.apply(cx);
            },
        );
        let revert = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             _w: &mut Window,
             cx: &mut Context<OptionsWindow>| {
                this.revert(cx);
            },
        );
        let close = cx.listener(
            |this: &mut OptionsWindow,
             _ev: &MouseDownEvent,
             w: &mut Window,
             _cx: &mut Context<OptionsWindow>| {
                let _ = this;
                w.remove_window();
            },
        );

        let btn = |label: String, theme: Theme| {
            div()
                .px_3()
                .py_1()
                .rounded_md()
                .bg(rgb(theme.color(Role::Surface)))
                .border_1()
                .border_color(rgb(theme.color(Role::Border)))
                .text_size(px(small))
                .text_color(rgb(theme.color(Role::Accent)))
                .child(label)
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            // 选项窗口是**独立渲染树**：主窗口把字体族挂在根元素上，
            // 这里不挂就还是 gpui 的默认字体——改了界面字体，选项窗口不会跟着变。
            .font_family(self.ui_family())
            // 根元素兜底字号：没写 `text_size` 的文字按正文字号走（否则掉回 gpui 默认，
            // 改界面字号时那一处永远不变）。
            .text_size(px(theme.font_size(FontRole::Body)))
            .gap(px(gap))
            .p_4()
            .bg(rgb(theme.color(Role::Surface)))
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(
                |this: &mut OptionsWindow,
                 ev: &KeyDownEvent,
                 w: &mut Window,
                 cx: &mut Context<OptionsWindow>| {
                    // **抓键态最优先**：这时整次按键都属于"新键位"。
                    // 不拦的话按 Ctrl+W 会一边抓键一边把会话关了（事件还会继续冒）。
                    if let Some(cmd) = this.key_capture {
                        if ev.keystroke.key == "escape" {
                            this.key_capture = None;
                            cx.notify();
                            return;
                        }
                        // 只按了修饰键：用户正在"按住 Ctrl"，等主键那一下。
                        if is_modifier_key(&ev.keystroke.key) {
                            return;
                        }
                        match binding_from_keystroke(&ev.keystroke) {
                            Some(raw) => this.assign_binding(cmd, &raw, cx),
                            None => {
                                this.key_capture = None;
                                this.notice = Some(keys::OPT_KEYS_BAD);
                                cx.notify();
                            }
                        }
                        return;
                    }
                    // 编辑态优先：这时 Enter 是「提交这一格」，不是「应用全部」，
                    // Esc 是「放弃这一格」，不是「关窗」——不分开处理会很难用。
                    if let Some(key) = this.editing {
                        // 逐键逻辑抽在 `edit_key` / `number_key` 里：纯函数，能单测。
                        // 键盘事件在自动化环境里合成不出来，所以那部分必须能脱离界面验证。
                        //
                        // 数字格另走一条：ASCII 全收的话用户能打出 `3a0`，
                        // 提交时才被告知"不合法"，值一个字符没变——只会以为控件坏了。
                        let (numeric, allow_dot) =
                            match option_spec::spec(key).map(|s| s.kind) {
                                Some(ValueKind::Int { .. }) => (true, false),
                                Some(ValueKind::Number { .. }) => (true, true),
                                _ => (false, false),
                            };
                        let action = if numeric {
                            number_key(
                                &mut this.edit_buf,
                                &ev.keystroke.key,
                                ev.keystroke.key_char.as_deref(),
                                allow_dot,
                            )
                        } else {
                            edit_key(
                                &mut this.edit_buf,
                                &ev.keystroke.key,
                                ev.keystroke.key_char.as_deref(),
                            )
                        };
                        match action {
                            EditAction::Commit => {
                                this.commit_edit(key);
                            }
                            EditAction::Cancel => this.editing = None,
                            EditAction::Changed | EditAction::Ignored => {}
                        }
                        cx.notify();
                        return;
                    }

                    if ev.keystroke.key == "escape" {
                        let _ = this;
                        w.remove_window();
                    } else if ev.keystroke.key == "enter" {
                        this.apply(cx);
                    }
                },
            ))
            .child(
                div()
                    .text_size(px(theme.font_size(FontRole::Heading)))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(self.i18n.t(keys::OPT_TITLE).to_string()),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(gap * 2.0))
                    .flex_1()
                    // 高度要给到"剩下多少"（`min_h(0)`），右栏才能比内容矮、才会滚动。
                    // 原来这里是 `items_start`：子元素按内容高算，永远不觉得"装不下"，
                    // 溢出部分直接被窗口底裁掉。
                    .min_h(px(0.0))
                    .child(tabs)
                    .child(right_pane),
            )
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
                            // 说明会随字号变长：不给 `min_w(0)` 它就把右边的按钮顶出窗口
                            // （字号 32 时"关闭"只露出半个字，实测）。
                            // `overflow_hidden` 也必须有：`min_w(0)` 只让它"可以被压缩"，
                            // 真正裁掉多余文字要靠它——否则长提示会从**左边**溢出去，
                            // 把整排按钮推到窗口右外面（实测：提示一长，按钮位置全变）。
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .text_size(px(small))
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(notice),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            // 按钮组不许被压缩：宁可让说明换行。
                            .flex_none()
                            .gap(px(gap))
                            .child(
                                // 恢复默认也是"改配置"：只动工作副本，落盘仍要按「应用」。
                                btn(self.i18n.t(keys::OPT_RESET_ALL).to_string(), theme)
                                    .on_mouse_down(MouseButton::Left, reset_all_now),
                            )
                            .child(
                                btn(self.i18n.t(keys::OPT_REVERT).to_string(), theme)
                                    .on_mouse_down(MouseButton::Left, revert),
                            )
                            .child(
                                btn(self.i18n.t(keys::OPT_APPLY).to_string(), theme)
                                    .on_mouse_down(MouseButton::Left, apply),
                            )
                            .child(
                                btn(self.i18n.t(keys::OPT_CLOSE).to_string(), theme)
                                    .on_mouse_down(MouseButton::Left, close),
                            ),
                    ),
            )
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
                    },
                    "value": self.config.get(v.key).unwrap_or_default(),
                }))
                .collect::<Vec<_>>(),
            "dirty": option_spec::differs(&self.baseline, self.config.effective()),
            "notice": self.notice,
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
