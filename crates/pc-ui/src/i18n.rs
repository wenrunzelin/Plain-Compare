//! 文案渲染通道。
//!
//! 全工程只有这里能把「键」变成「句子」（见 `docs/CONVENTIONS.md` · 分层）。
//! core 提供键表数据，ui 提供渲染——换语言只换数据，不动代码。
//!
//! ⚠ 视图里**不许出现裸文案**（护栏 G-3 从 S6 起是硬拦）。
//! 新增一句用户可见的字，做法是：`pc_core::lang::keys` 加一个常量 →
//! 两个内置 `.lang` 各加一行 → 视图用 `i18n.t(keys::X)`。

use pc_core::lang::LangPack;

/// 文案通道。
pub struct I18n {
    pack: LangPack,
}

impl I18n {
    pub fn new(pack: LangPack) -> Self {
        Self { pack }
    }

    /// 取一条文案。缺键时返回键名本身（便于一眼看出漏翻）。
    ///
    /// 生命周期与 `pc_core::lang::LangPack::t` 一致：返回值可能来自键表，
    /// 也可能是 `key` 本身。
    pub fn t<'a>(&'a self, key: &'a str) -> &'a str {
        self.pack.t(key)
    }

    pub fn tag(&self) -> &str {
        self.pack.tag()
    }

    pub fn entries(&self) -> Vec<(&str, &str)> {
        self.pack.entries_sorted()
    }

    /// 一次取多条，给"一行里若干「标签 + 值」"的场景用。
    ///
    /// 返回 `(值, 标签文案)` 而不是拼好的字符串：拼字符串就要决定分隔符与顺序，
    /// 而那两样恰好是随语言变的东西。交给布局层用间距分开最稳。
    pub fn labeled(&self, pairs: &[(&'static str, String)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(label_key, value)| (self.t(label_key).to_string(), value.clone()))
            .collect()
    }
}
