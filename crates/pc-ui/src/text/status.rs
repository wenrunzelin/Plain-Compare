//! **文本页状态栏内容清单**（自 `session/home/status.rs` 拆出，2026-12-16 分类校正）：
//! 界面与 `--dump-state` 共用的 `(标签键, 值)` 列表。

use crate::*;

impl Shell {
    /// 文本页状态栏的**内容清单**：`(标签键, 值)`，按显示顺序。
    ///
    /// 界面与 `--dump-state` 共用这一份。两处各拼一遍的话，改了一处另一处不知道——
    /// 判据读到的就永远是旧格式。
    pub(crate) fn text_status_items(&self, cx: &App) -> Vec<(&'static str, String)> {
        let mut out: Vec<(&'static str, String)> = Vec::new();
        let Some(d) = self.active_doc() else {
            return out;
        };
        // E6b：新文本页（`TextView`）——结构化数值由 `TextPage::status_parts` 给出，
        // 这里只做标签翻译与位置文案拼接。
        if let Some(v) = d.text_view_ref() {
            let Some(p) = v.read(cx).page().status_parts() else {
                return out;
            };
            out.push((keys::TXT_TOTAL_LINES, p.total.to_string()));
            out.push((keys::TXT_SAME, p.same.to_string()));
            out.push((keys::TXT_GROUPS, p.groups.to_string()));
            out.push((keys::TXT_DIFF_LINES, p.diff.to_string()));
            out.push((keys::TXT_LEFT_ONLY, p.left_only.to_string()));
            out.push((keys::TXT_RIGHT_ONLY, p.right_only.to_string()));
            if p.minor > 0 {
                out.push((keys::TXT_MINOR, p.minor.to_string()));
            }
            if let Some(pos) = p.position {
                let side = self.i18n.t(if pos.shown_right {
                    keys::TXT_POS_RIGHT
                } else {
                    keys::TXT_POS_LEFT
                });
                out.push((keys::TXT_POS, format!("{side} {}，{}", pos.line_no, pos.col)));
            }
            return out;
        }
        out
    }
}
