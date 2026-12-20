//! 会话操作历史——「日志面板」的数据源。
//!
//! ## 和「程序日志」是两件事
//!
//! | | 程序日志（`pc_platform::AppLog`） | 会话操作历史（本模块） |
//! |---|---|---|
//! | 给谁看 | 排障的人 | 用户自己 |
//! | 长什么样 | 英文 + 级别 + 时间戳，按天一个文件 | 一句中文，带 `HH:MM:SS` |
//! | 存在哪 | `Logs/`，一直写 | **只在内存**；会话关掉时才归档成一份文件 |
//!
//! 混在一起的两个后果都很实在：用户句子会污染排障日志（一搜全是业务文案），
//! 而排障日志的"按天分文件"也不适合"一会话一份"。
//!
//! ## 为什么时间戳是调用方给的
//!
//! core 不读时钟（`pc_platform::clock` 才是取时间的地方）。这样 `push` 在单测里
//! 可以喂固定时间，断言就是确定的字符串——不用为了验一行日志去等一秒。
//!
//! ## 为什么有上限
//!
//! 会话可能开一整天，日志不封顶就是内存泄漏。5000 行 ≈ 300KB，人翻不到底，
//! 但排查"刚才那步干了什么"够用。**超限丢最旧的**（丢新的等于把最近的操作弄丢）。

use std::collections::VecDeque;

/// 一个会话最多记多少行。
pub const DEFAULT_CAP: usize = 5000;

/// 会话操作历史（环形，超出上限丢最旧的）。
#[derive(Debug, Clone)]
pub struct OpLog {
    /// `HH:MM:SS`，与 `texts` 一一对应。
    stamps: VecDeque<String>,
    texts: VecDeque<String>,
    cap: usize,
}

impl Default for OpLog {
    fn default() -> Self {
        Self::new(DEFAULT_CAP)
    }
}

impl OpLog {
    pub fn new(cap: usize) -> Self {
        let cap = cap.max(1);
        Self {
            stamps: VecDeque::new(),
            texts: VecDeque::new(),
            cap,
        }
    }

    /// 记一行。`stamp` 形如 `14:05:09`（由界面层格式化后传入）。
    pub fn push(&mut self, stamp: &str, text: impl Into<String>) {
        if self.stamps.len() >= self.cap {
            self.stamps.pop_front();
            self.texts.pop_front();
        }
        self.stamps.push_back(stamp.to_string());
        self.texts.push_back(text.into());
    }

    pub fn len(&self) -> usize {
        self.stamps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.stamps.is_empty()
    }

    /// 全部内容（不带时间戳）。**给 dump 与判据用**：
    /// "有没有写那一行回执"只能从数据里读，截图上分辨不出措辞。
    pub fn texts(&self) -> Vec<String> {
        self.texts.iter().cloned().collect()
    }

    /// 最近一行。界面只画最近几行，判据一般也只看最后一句。
    pub fn last(&self) -> Option<&str> {
        self.texts.back().map(String::as_str)
    }

    pub fn cap(&self) -> usize {
        self.cap
    }

    /// 按记录顺序遍历 `(时间戳, 文本)`。
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.stamps
            .iter()
            .map(String::as_str)
            .zip(self.texts.iter().map(String::as_str))
    }

    /// 最近 `n` 行（面板只画得下几行，不必每次都把 5000 行丢给渲染）。
    pub fn tail(&self, n: usize) -> Vec<(&str, &str)> {
        let skip = self.stamps.len().saturating_sub(n);
        self.iter().skip(skip).collect()
    }

    /// 拼成归档文件的整行：`header` 在前，之后每行 `时间戳 文本`。
    ///
    /// 头行由界面层给（它才知道"这是哪个会话、什么时候关的"），core 不拼中文。
    pub fn to_archive_lines(&self, header: &[String]) -> Vec<String> {
        let mut out: Vec<String> = header.to_vec();
        // 空一行把头和正文隔开：头是元信息，正文是流水。
        if !out.is_empty() {
            out.push(String::new());
        }
        for (stamp, text) in self.iter() {
            out.push(format!("{stamp}  {text}"));
        }
        out
    }

    pub fn clear(&mut self) {
        self.stamps.clear();
        self.texts.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_order_and_pairs_stamp_with_text() {
        let mut log = OpLog::new(10);
        log.push("10:00:01", "a");
        log.push("10:00:02", "b");
        let got: Vec<(&str, &str)> = log.iter().collect();
        assert_eq!(got, vec![("10:00:01", "a"), ("10:00:02", "b")]);
    }

    #[test]
    fn over_cap_drops_the_oldest() {
        let mut log = OpLog::new(2);
        log.push("1", "a");
        log.push("2", "b");
        log.push("3", "c");
        let got: Vec<(&str, &str)> = log.iter().collect();
        // 丢最旧（"a"），留最近两条。
        assert_eq!(got, vec![("2", "b"), ("3", "c")]);
    }

    #[test]
    fn tail_returns_the_last_n() {
        let mut log = OpLog::new(10);
        for i in 0..5 {
            log.push(&i.to_string(), format!("l{i}"));
        }
        assert_eq!(log.tail(2), vec![("3", "l3"), ("4", "l4")]);
        // 要的比有的多 → 全给，不 panic。
        assert_eq!(log.tail(99).len(), 5);
    }

    #[test]
    fn archive_lines_put_header_first_then_a_blank_line() {
        let mut log = OpLog::new(10);
        log.push("10:00:01", "opened");
        let head = vec!["session: demo".to_string(), "kind: folder".to_string()];
        let lines = log.to_archive_lines(&head);
        assert_eq!(
            lines,
            vec![
                "session: demo".to_string(),
                "kind: folder".to_string(),
                String::new(),
                "10:00:01  opened".to_string(),
            ]
        );
    }

    #[test]
    fn cap_is_at_least_one() {
        let mut log = OpLog::new(0);
        log.push("1", "a");
        assert_eq!(log.len(), 1);
    }

    #[test]
    fn clear_empties_both_sides() {
        let mut log = OpLog::new(10);
        log.push("1", "a");
        log.clear();
        assert!(log.is_empty());
        assert_eq!(log.iter().count(), 0);
    }
}
