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

    /// 带参数的文案：模板里 `{0}` `{1}` 按顺序替换。
    ///
    /// 这是**唯一**把数字与路径塞进句子的地方（护栏 G-3 / G-6：下层只报
    /// 键 + 参数，句子在这里成型）。几条刻意的取舍：
    ///
    /// - **只认数字占位**，不做表达式、不做命名参数——模板要能被译者看懂，
    ///   参数顺序固定才不会出现"中文通顺、英文错位"；
    /// - 缺参数时原样留着 `{2}`，宁可看见占位符也不要静默吞掉半句；
    /// - 参数不自由拼：调用方传的是 `usize` / 文件名的字符串，量词与语序在模板里。
    pub fn f(&self, key: &str, args: &[String]) -> String {
        // 填充逻辑只有一份（`pc_core::lang::fill`）：右键菜单的标题在**装配层**拼
        // （要写进注册表），这里再写一遍的话，`{10}` 这种两位编号迟早有一处拆错。
        pc_core::lang::fill(self.t(key), args)
    }

    /// 渲染 core 递上来的一句话（键 + 参数）。
    pub fn m(&self, msg: &pc_core::Msg) -> String {
        self.f(msg.key, &msg.args)
    }

    pub fn tag(&self) -> &str {
        self.pack.tag()
    }

    /// 拷一份当前语言包（给需要自己持文案的纯视图组件，如文本页右键菜单）。
    pub fn pack_clone(&self) -> LangPack {
        self.pack.clone()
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

/// `tf!(i18n, keys::X, a, b)` = `i18n.f(keys::X, &[a.to_string(), b.to_string()])`。
///
/// 存在的理由只有一个：统计行在代码里会写成十几行字面量搭桥，
/// `("{}：{} 项", …)` 这种一眼看不出在说什么。宏让调用点保持"一句话一行"。
macro_rules! tf {
    ($i18n:expr, $key:expr) => {
        $i18n.t($key).to_string()
    };
    ($i18n:expr, $key:expr, $($arg:expr),+ $(,)?) => {
        $i18n.f($key, &[$($arg.to_string()),+])
    };
}

pub(crate) use tf;

#[cfg(test)]
mod tests {
    use super::*;
    use pc_core::lang::keys;
    use pc_core::Msg;

    fn i18n() -> I18n {
        I18n::new(pc_core::lang::load("zh-CN", None).0)
    }

    #[test]
    fn f_replaces_positional_args() {
        let i = i18n();
        assert_eq!(i.f(keys::STAT_NEW, &["3".to_string()]), "新建 3 个");
        // 一格里好几个数：顺序即模板里的 {0}{1}{2}，不许调用方自己拼。
        assert_eq!(
            i.f(
                keys::FACTS_DISK,
                &["1 GB".to_string(), "2 GB".to_string(), "3 GB".to_string()]
            ),
            "磁盘：可用 1 GB｜写入后剩 2 GB（共 3 GB）"
        );
    }

    #[test]
    fn missing_arg_keeps_the_placeholder() {
        // 宁可让用户看见 `{0}`（说明这里漏传了参数），也不要静默吞掉半句——
        // 少了那个词的句子看起来是完整的，错了也发现不了。
        let i = i18n();
        assert_eq!(
            i.f(keys::ERR_RENAME_BAD_CHAR, &[]),
            "名称里不能有这个字符：「{0}」。"
        );
    }

    #[test]
    fn no_args_returns_the_template_as_is() {
        let i = i18n();
        assert_eq!(i.f(keys::ERR_SRC_MISSING, &[]), "源文件不存在");
    }

    #[test]
    fn msg_renders_through_the_same_path() {
        let i = i18n();
        let m = Msg::new(keys::ERR_RENAME_SAME).with("a.txt");
        assert_eq!(i.m(&m), "新名称和原名一样（a.txt），不需要改。");
    }

    #[test]
    fn tf_macro_is_the_same_as_f() {
        let i = i18n();
        assert_eq!(tf!(i, keys::STAT_DIRS, 2), i.f(keys::STAT_DIRS, &["2".to_string()]));
        assert_eq!(tf!(i, keys::ERR_SRC_MISSING), "源文件不存在");
    }
}
