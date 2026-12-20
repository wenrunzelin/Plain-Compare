//! 会话交接（分离到新窗口时用）。
//!
//! 为什么走文件而不是进程间消息：新实例要能"干净地"接手一条会话——
//! 它启动时读一份文件就够了，不必与老实例共享内存或握手。
//! 旧栈 `MainForm.pas:3441` 也是这条思路（写一份 `.dat` 再拉起新实例）。
//!
//! 文件里只放"这条会话是什么"，不放窗口位置、不放历史：
//! 那些是**各自窗口的现场**，跟着交接跑过去只会让两个实例互相踩着写。

use serde::{Deserialize, Serialize};

use crate::session_store::SessionKind;

/// 一份交接单。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handoff {
    pub kind: SessionKind,
    #[serde(default)]
    pub name: String,
    pub left: String,
    pub right: String,
}

impl Handoff {
    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|e| e.to_string())
    }

    /// 解析。**失败要说人话**：这条路径只在"拉起新实例"时走，
    /// 静默失败的表现是"新窗口没出来"，最难查。
    pub fn parse(text: &str) -> Result<Self, String> {
        serde_json::from_str::<Self>(text).map_err(|e| format!("handoff parse: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let h = Handoff {
            kind: SessionKind::Folder,
            name: "a ⇄ b".to_string(),
            left: "d:/a".to_string(),
            right: "d:/b".to_string(),
        };
        let text = h.to_json().unwrap();
        assert_eq!(Handoff::parse(&text).unwrap(), h);
    }

    #[test]
    fn missing_name_is_allowed() {
        // 名字只是显示用；缺了不该让整份交接作废。
        let text = r#"{"kind":"TEXT","left":"d:/a","right":"d:/b"}"#;
        let h = Handoff::parse(text).unwrap();
        assert_eq!(h.kind, SessionKind::Text);
        assert_eq!(h.name, "");
    }

    #[test]
    fn broken_json_reports_reason() {
        let e = Handoff::parse("{oops").unwrap_err();
        assert!(e.starts_with("handoff parse:"), "{e}");
    }
}
