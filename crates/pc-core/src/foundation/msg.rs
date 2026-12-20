//! 一句给用户看的话，**以「键 + 参数」的形式存在**。
//!
//! ## 为什么 core 不许攒句子
//!
//! 护栏 G-6：`pc-core` / `pc-platform` 里不得出现中文。理由不只是"分层好看"——
//! 旧栈把中文散在下层，结果是**换语言要改代码**，而且同一句话在不同分支里
//! 各写一遍，改一处漏一处（`已取消` 曾被三个模块各写一次）。
//!
//! 现在的分工：
//!
//! - core 只说**发生了什么**：`Msg { key, args }`，键是稳定英文名，参数是数据
//!   （路径、数量、字节数）；
//! - ui 负责**说出来**：`I18n::f(key, args)` 拿语言包里那一句做占位替换。
//!
//! ## 参数怎么传
//!
//! 位置参数，`{0}` `{1}` 按顺序替换（见 `I18n::f`）。**不做命名参数**：
//! 命名参数要求 core 知道模板里有哪些名字，那就又把文案结构漏回下层了。
//!
//! 参数**不翻译**——它们是文件名、数字、盘符。要翻译的部分（"个"、"项"、
//! 量词与语序）全在模板里，那是译者该管的事。
//!
//! ## 判据怎么读
//!
//! 判据不读句子，读 [`Msg::key`] 与 [`Msg::args`]——与 `FailureKind::key`
//! 同一套态度：**结构化的东西不进文案**。

/// 一句待渲染的话：稳定键名 + 位置参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Msg {
    /// 语言包里的键（如 `err.copy.backup_failed`）。
    pub key: &'static str,
    /// 位置参数，按 `{0}` `{1}` 顺序填。数字也一律转成字符串——
    /// 界面只做替换，不做类型判断。
    pub args: Vec<String>,
}

impl Msg {
    /// 不带参数的一句。
    pub const fn new(key: &'static str) -> Self {
        Self {
            key,
            args: Vec::new(),
        }
    }

    /// 带参数的一句（`{0}` `{1}` …）。
    pub fn of(key: &'static str, args: Vec<String>) -> Self {
        Self { key, args }
    }

    /// 链式追加参数。数字直接给 `usize` / `u64` 都行——参数一律存成字符串，
    /// 界面只做占位替换，不做类型判断。
    pub fn with(mut self, arg: impl ToString) -> Self {
        self.args.push(arg.to_string());
        self
    }

    /// 判据与日志用的稳定形式：`key("a", "b")`。**不含任何翻译**。
    pub fn dump(&self) -> String {
        if self.args.is_empty() {
            return format!("{}()", self.key);
        }
        let quoted: Vec<String> = self.args.iter().map(|a| format!("{a:?}")).collect();
        format!("{}({})", self.key, quoted.join(", "))
    }
}

impl From<&'static str> for Msg {
    fn from(key: &'static str) -> Self {
        Self::new(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dump_is_stable_and_translation_free() {
        assert_eq!(Msg::new("err.x").dump(), "err.x()");
        assert_eq!(
            Msg::new("err.x").with("a.txt").with(3).dump(),
            "err.x(\"a.txt\", \"3\")"
        );
    }
}
