//! 提示基座：三种提示共用**一个描述结构 + 一个解析函数**。
//!
//! 旧栈的反面证据：`ShowMessage` / `Confirm` / `InputQuery` 各写一套，样式三种、
//! 按钮顺序两种、返回值三种。结果是「提示」这件事没有单一出处，改一次要改三处。
//!
//! 这里只留形状，不碰界面：
//!
//! - `PromptRequest` 是**要问什么**（键名 + 附注 + 按钮集），不含句子；
//! - `PromptResult` 是**问出来了什么**，不含界面动作；
//! - `resolve()` 是唯一把「用户点了哪个按钮」翻译成结果的地方，可单测。
//!
//! ⚠ 文案守 `docs/CONVENTIONS.md`：`title_key` / `body_key` 是**键名**，句子在语言包里；
//! 需要附带信息（路径、数量）时进 `note`，独立成一栏，**不拼进句子**。
//! 这样译者看到的永远是一句完整的话。

/// 提示的种类。界面按它决定画几个按钮、要不要输入框。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptKind {
    /// 只说一句话，一个「确定」。
    Message,
    /// 问是 / 否。
    Confirm,
    /// 要一行输入。
    Input,
    /// 有未保存改动时的"重新载入"三选一：保存并重载 / 放弃并重载 / 取消。
    ///
    /// 单独一个种类，是因为它的按钮集和"是/否"不一样：**三个按钮**，且
    /// "放弃"与"取消"必须能区分——都落到 `Dismissed` 的话，代码分不清
    /// 用户是想丢掉改动，还是想什么都不做。
    ReloadDirty,
    /// 脏页关闭/退出的三选一：**是（保存）/ 否（明确放弃）/ 取消（什么都不做）**。
    /// 与普通 `Confirm`（是/否二选一）分开：这里「否」必须落到 `Declined`（明确放弃），
    /// 关窗/取消落到 `Dismissed`——不能把关提示窗当成同意丢改动。
    ConfirmDiscard,
}

impl PromptKind {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Confirm => "confirm",
            Self::Input => "input",
            Self::ReloadDirty => "reload_dirty",
            Self::ConfirmDiscard => "confirm_discard",
        }
    }
}

/// 按钮。**四种就够了**：多一种就会出现「确定/好的/关闭」三选一的命名混乱。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptButton {
    Ok,
    Cancel,
    Yes,
    No,
    /// 重载三选一：先保存（只存脏的侧），再重载。
    SaveReload,
    /// 重载三选一：不保存，直接重载（改动丢弃）。
    DiscardReload,
}

impl PromptButton {
    /// 按钮文字走键表（`prompt.ok` 等），这里只给键名。
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Ok => "prompt.ok",
            Self::Cancel => "prompt.cancel",
            Self::Yes => "prompt.yes",
            Self::No => "prompt.no",
            Self::SaveReload => "prompt.save_reload",
            Self::DiscardReload => "prompt.discard_reload",
        }
    }

    /// 按钮的字母快捷键（同一提示内互不重复；大写显示）。
    pub const fn accelerator(self) -> char {
        match self {
            Self::Ok => 'O',
            Self::Cancel => 'C',
            Self::Yes => 'Y',
            Self::No => 'N',
            Self::SaveReload => 'S',
            Self::DiscardReload => 'D',
        }
    }

    /// 主按钮（回车默认触发）。每个提示**恰好一个**主按钮，
    /// 由 `buttons()` 的顺序保证（主按钮排第一）。
    pub const fn is_primary(self) -> bool {
        matches!(self, Self::Ok | Self::Yes | Self::SaveReload)
    }
}

/// 用户的选择。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PromptResult {
    /// 取消了（关窗、按 Esc、点了取消 / 否都算）。
    Dismissed,
    /// **明确拒绝**（第二个按钮），与"取消"分开。
    ///
    /// 现在只有"重新载入"用它：`DiscardReload` → `Declined`（丢改动重载）、
    /// `Cancel` → `Dismissed`（什么都不做）。混成一个就是静默丢数据。
    Declined,
    /// 确认了（无输入）。
    Confirmed,
    /// 提交了一行输入。**已 trim 且保证非空**——空输入按取消处理，
    /// 否则调用方到处要写「空串是不是有效值」的分支。
    Input(String),
}

/// 一次提问。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptRequest {
    pub kind: PromptKind,
    /// 标题的键名（不是句子）。
    pub title_key: &'static str,
    /// 正文的键名（不是句子）。
    pub body_key: &'static str,
    /// 附注：路径、数量、键名这类**不翻译**的信息。独立一栏渲染。
    pub note: Option<String>,
    /// 输入框初值（仅 `Input` 用）。
    pub input: String,
    /// 输入长度上限。0 表示不限。
    pub input_max: usize,
}

impl PromptRequest {
    pub fn message(title_key: &'static str, body_key: &'static str) -> Self {
        Self::new(PromptKind::Message, title_key, body_key)
    }

    pub fn confirm(title_key: &'static str, body_key: &'static str) -> Self {
        Self::new(PromptKind::Confirm, title_key, body_key)
    }

    /// 只有一句结论的提示（正文留空，细节全在 `note` 里）。
    ///
    /// 用在「标题本身就是完整的一句话、附注就是用户要看的那条信息」的场合
    /// （失败原因、那条用不了的路径）。再补一行"原因见下"只是把同一件事
    /// 说两遍——用户读到的字数变多，信息没变。
    pub fn title_only(title_key: &'static str) -> Self {
        Self::new(PromptKind::Message, title_key, "")
    }

    /// 有未保存改动时的"重新载入"三选一。
    pub fn reload_dirty(title_key: &'static str, body_key: &'static str) -> Self {
        Self::new(PromptKind::ReloadDirty, title_key, body_key)
    }

    /// 脏页关闭/退出三选一：是（保存）/ 否（明确放弃）/ 取消（不关不退）。
    pub fn confirm_discard(title_key: &'static str, body_key: &'static str) -> Self {
        Self::new(PromptKind::ConfirmDiscard, title_key, body_key)
    }

    pub fn input(title_key: &'static str, body_key: &'static str, initial: &str) -> Self {
        let mut r = Self::new(PromptKind::Input, title_key, body_key);
        r.input = initial.to_string();
        r
    }

    fn new(kind: PromptKind, title_key: &'static str, body_key: &'static str) -> Self {
        Self {
            kind,
            title_key,
            body_key,
            note: None,
            input: String::new(),
            // 默认 260：够放一条路径或一个名字，又不至于让人在这儿写作文。
            input_max: 260,
        }
    }

    /// 挂一条附注。**不拼进句子**——译者只需要翻 `body_key` 那一句。
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// 按钮集。**主按钮永远排第一**，界面按顺序渲染即得到正确的默认焦点。
    pub const fn buttons(&self) -> &'static [PromptButton] {
        match self.kind {
            PromptKind::Message => &[PromptButton::Ok],
            PromptKind::Confirm => &[PromptButton::Yes, PromptButton::No],
            PromptKind::Input => &[PromptButton::Ok, PromptButton::Cancel],
            PromptKind::ReloadDirty => &[
                PromptButton::SaveReload,
                PromptButton::DiscardReload,
                PromptButton::Cancel,
            ],
            PromptKind::ConfirmDiscard => &[
                PromptButton::Yes,
                PromptButton::No,
                PromptButton::Cancel,
            ],
        }
    }

    /// 把「点了哪个按钮」翻译成结果。**唯一的一处**，调用方不用各自判断。
    pub fn resolve(&self, button: PromptButton) -> PromptResult {
        // 先按种类过滤掉不该出现的按钮：越界调用按取消处理，不 panic。
        // 提示框是容错路径，不能因为界面上多画了一个按钮就把程序带崩。
        if !self.buttons().contains(&button) {
            return PromptResult::Dismissed;
        }

        match (self.kind, button) {
            (PromptKind::Message, PromptButton::Ok) => PromptResult::Confirmed,
            (PromptKind::Confirm, PromptButton::Yes) => PromptResult::Confirmed,
            (PromptKind::ReloadDirty, PromptButton::SaveReload) => PromptResult::Confirmed,
            (PromptKind::ReloadDirty, PromptButton::DiscardReload) => PromptResult::Declined,
            (PromptKind::ConfirmDiscard, PromptButton::Yes) => PromptResult::Confirmed,
            (PromptKind::ConfirmDiscard, PromptButton::No) => PromptResult::Declined,
            (PromptKind::Input, PromptButton::Ok) => {
                let text = self.input.trim();
                if text.is_empty() {
                    PromptResult::Dismissed
                } else {
                    PromptResult::Input(text.to_string())
                }
            }
            _ => PromptResult::Dismissed,
        }
    }

    /// 供 `--dump-state` 断言：这条提示长什么样，不读句子。
    pub fn dump(&self) -> String {
        let btns: Vec<&str> = self.buttons().iter().map(|b| b.label_key()).collect();
        format!(
            "kind={} title={} body={} buttons=[{}] note={}",
            self.kind.key(),
            self.title_key,
            self.body_key,
            btns.join(","),
            self.note.as_deref().unwrap_or("-")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_has_its_own_buttons() {
        assert_eq!(PromptRequest::message("t", "b").buttons().len(), 1);
        assert_eq!(PromptRequest::confirm("t", "b").buttons().len(), 2);
        assert_eq!(PromptRequest::input("t", "b", "").buttons().len(), 2);
    }

    #[test]
    fn primary_button_is_first() {
        for r in [
            PromptRequest::message("t", "b"),
            PromptRequest::confirm("t", "b"),
            PromptRequest::input("t", "b", ""),
        ] {
            assert!(
                r.buttons()[0].is_primary(),
                "{} 的第一个按钮不是主按钮，回车会落到次要动作上",
                r.kind.key()
            );
            // 恰好一个主按钮。
            let n = r.buttons().iter().filter(|b| b.is_primary()).count();
            assert_eq!(n, 1, "{} 的主按钮数量是 {n}", r.kind.key());
        }
    }

    #[test]
    fn confirm_yes_is_confirmed_no_is_dismissed() {
        let r = PromptRequest::confirm("t", "b");
        assert_eq!(r.resolve(PromptButton::Yes), PromptResult::Confirmed);
        assert_eq!(r.resolve(PromptButton::No), PromptResult::Dismissed);
    }

    #[test]
    fn input_trims_and_rejects_empty() {
        let mut r = PromptRequest::input("t", "b", "");
        r.input = "  hello  ".to_string();
        assert_eq!(
            r.resolve(PromptButton::Ok),
            PromptResult::Input("hello".to_string())
        );

        r.input = "   ".to_string();
        // 全空白按取消处理：否则调用方到处要判「空串算不算有效」。
        assert_eq!(r.resolve(PromptButton::Ok), PromptResult::Dismissed);
    }

    #[test]
    fn button_outside_the_set_is_dismissed_not_panic() {
        // 界面上多画一个按钮、或旧代码传错按钮，都不该让提示框崩掉程序。
        let r = PromptRequest::message("t", "b");
        assert_eq!(r.resolve(PromptButton::No), PromptResult::Dismissed);
        assert_eq!(r.resolve(PromptButton::Cancel), PromptResult::Dismissed);
    }

    /// 重载三选一：**三个按钮必须是三个不同的结果**。
    ///
    /// 尤其是「放弃」与「取消」：都落到 `Dismissed` 的话，界面那边分不清
    /// "用户想丢掉改动重读"和"用户什么都不想做"——最坏是把取消当成放弃，
    /// 静默丢掉改动。这一条钉的就是那个映射（判据 `s151` 从按钮进去验整条链）。
    #[test]
    fn reload_dirty_three_buttons_map_to_three_results() {
        let r = PromptRequest::reload_dirty("t", "b");
        assert_eq!(
            r.buttons(),
            &[
                PromptButton::SaveReload,
                PromptButton::DiscardReload,
                PromptButton::Cancel
            ],
            "顺序就是界面上的顺序：主按钮在最前"
        );
        assert_eq!(r.resolve(PromptButton::SaveReload), PromptResult::Confirmed);
        assert_eq!(r.resolve(PromptButton::DiscardReload), PromptResult::Declined);
        assert_eq!(r.resolve(PromptButton::Cancel), PromptResult::Dismissed);
        // 主按钮 = 回车触发的那个。
        assert!(PromptButton::SaveReload.is_primary());
        assert!(!PromptButton::DiscardReload.is_primary());
    }

    #[test]
    fn note_is_separate_from_body() {
        // 附注不参与句子：body_key 仍是那一句，路径只是额外一栏。
        let r = PromptRequest::message("t", "b").with_note(r"D:\data\a.txt");
        assert_eq!(r.body_key, "b");
        assert_eq!(r.note.as_deref(), Some(r"D:\data\a.txt"));
    }
}
