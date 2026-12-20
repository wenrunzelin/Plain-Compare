//! 主界面此刻显示哪一页。
//!
//! M2 之前只有一页——`lib.rs` 里那块"验证现场"，一启动就满屏都是
//! 主题/度量/命令列表/图标占位。那是**给 --dump-state 和验收脚本看的**，
//! 不是给用户看的。
//!
//! 现在把它降级成 [`Page::SelfTest`]：默认藏在「工具 → 地基自检」后面，
//! 主界面（[`Page::Home`]）留给会话。
//!
//! ## 为什么用枚举而不是一个 `bool`
//!
//! `bool` 只能表达"两页"，而页面数只会增加（S17 起还有文件夹比较页与文本比较页）。
//! 用枚举时，加一页 = 加一个变体，`match` 会**编译期**逼着每处都处理它；
//! 用 `bool` 时会悄悄落进 `else` 分支，表现为"点了没反应"。
//!
//! ## 会话页为什么不在这里
//!
//! 文件夹比较页与文本比较页是**跟随会话存在**的（会话关掉，页就没了），
//! 它们由 `pc_core::session` 的会话栈决定，不能由这个枚举说了算——
//! 两套"当前是哪个页面"会打架。S17 接页面时，这里是"非会话页"的那部分，
//! 会话页由栈顶的 `ModuleKind` 决定。

/// 非会话页。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// 主界面：会话入口与空态。**默认页**。
    Home,
    /// 地基自检页（M1 的验证现场）。默认隐藏。
    SelfTest,
}

impl Page {
    /// 默认页。启动没指定 `--page` 时用它。
    pub const DEFAULT: Page = Page::Home;

    pub const ALL: [Page; 2] = [Page::Home, Page::SelfTest];

    /// 稳定键名：`--page` 参数、`--dump-state` 都用它。
    pub const fn key(self) -> &'static str {
        match self {
            Page::Home => "home",
            Page::SelfTest => "selftest",
        }
    }

    /// 反查。未知返回 `None`——拼错了要能当场发现，不能静默落回主页。
    pub fn from_key(s: &str) -> Option<Page> {
        Page::ALL.into_iter().find(|p| p.key() == s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip() {
        for p in Page::ALL {
            assert_eq!(Page::from_key(p.key()), Some(p));
        }
    }

    #[test]
    fn unknown_key_is_rejected() {
        // 「拼错了落回默认页」是最难查的一类：用户以为参数生效了。
        assert_eq!(Page::from_key("homee"), None);
        assert_eq!(Page::from_key(""), None);
    }
}
