//! **文本页壳层事件与守卫的纯判定**（TS-04）：i18n 翻译、提示框、日志写入仍在 Shell；
//! 这里只放可脱离窗口单测的映射 / 判定。

use pc_core::lang::keys;
use pc_core::text::contract::ReloadNote;

use crate::i18n::I18n;
use crate::view::{OpenNote, SaveNote, TextEditKind};
use pc_platform::page_session::AttachErr;

/// 一条重载留痕的日志句：核心只给结构化字段（`ReloadNote`），句子在这里按键表成型。
pub(crate) fn reload_log_line(i18n: &I18n, note: &ReloadNote) -> String {
    i18n.f(
        keys::LOG_RELOAD_SUMMARY,
        &[
            note.side.to_string(),
            i18n.t(note.reason.label_key()).to_string(),
            note.lines.to_string(),
            note.bytes.to_string(),
            note.took_ms.to_string(),
            note.rev_before.to_string(),
            note.rev_after.to_string(),
        ],
    )
}

/// 编辑事实（`TextEditKind`）→ 日志动作文案键。
pub(crate) fn edit_log_key(kind: TextEditKind) -> &'static str {
    match kind {
        TextEditKind::Text => keys::LOG_TEXT_EDIT,
        TextEditKind::SplitRow => keys::LOG_TEXT_SPLIT,
        TextEditKind::InsertRow => keys::LOG_TEXT_INSERT_ROW,
        TextEditKind::DeleteRow => keys::LOG_TEXT_DELETE_ROW,
        TextEditKind::DeleteSelection => keys::LOG_TEXT_DELETE,
        TextEditKind::ClearRow => keys::LOG_TEXT_CLEAR_ROW,
        TextEditKind::ClearRows => keys::LOG_TEXT_CLEAR_ROWS,
        TextEditKind::ClearSide => keys::LOG_TEXT_CLEAR_SIDE,
        TextEditKind::Paste => keys::LOG_TEXT_PASTE,
        TextEditKind::Cut => keys::LOG_TEXT_CUT,
        TextEditKind::CopyToRight => keys::LOG_TEXT_COPY_RIGHT,
        TextEditKind::CopyToLeft => keys::LOG_TEXT_COPY_LEFT,
        TextEditKind::Undo => keys::LOG_TEXT_UNDO,
        TextEditKind::Redo => keys::LOG_TEXT_REDO,
    }
}

/// 哪些编辑日志不带「在哪一栏」后缀（整栏/全局动作）。
pub(crate) fn edit_log_plain(kind: TextEditKind) -> bool {
    matches!(
        kind,
        TextEditKind::CopyToRight
            | TextEditKind::CopyToLeft
            | TextEditKind::Undo
            | TextEditKind::Redo
    )
}

/// 侧名键（0 → 左、其余 → 右）。
pub(crate) fn edit_log_side_key(side: usize) -> &'static str {
    if side == 1 {
        keys::TXT_POS_RIGHT
    } else {
        keys::TXT_POS_LEFT
    }
}

/// 打开一侧的结果分类（日志事件）：`Loaded { readonly }` / `Failed(原因)`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpenLog<'a> {
    Loaded { readonly: bool },
    Failed(&'a AttachErr),
}

pub(crate) fn open_log_of(res: &Result<OpenNote, AttachErr>) -> OpenLog<'_> {
    match res {
        Ok(note) => OpenLog::Loaded {
            readonly: note.readonly,
        },
        Err(e) => OpenLog::Failed(e),
    }
}

/// 保存结果分类（日志事件）；`Nothing` 不写日志。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SaveLog<'a> {
    Saved,
    Nothing,
    ReadOnly,
    Failed(&'a pc_core::Msg),
}

pub(crate) fn save_log_of(note: &SaveNote) -> SaveLog<'_> {
    match note {
        SaveNote::Saved { .. } => SaveLog::Saved,
        SaveNote::Nothing => SaveLog::Nothing,
        SaveNote::ReadOnly => SaveLog::ReadOnly,
        SaveNote::Failed(msg) => SaveLog::Failed(msg),
    }
}

/// 保存前的外部改动守卫：打开时的 mtime 与盘上现值（毫秒）不同 → 拦下（除非用户已确认）。
/// 两边任一为 0（拿不到时间）按不拦处理。
pub(crate) fn save_stale_blocked(was_mtime_ns: i128, now_ms: i64, user_said_ok: bool) -> bool {
    if user_said_ok {
        return false;
    }
    let was_ms = (was_mtime_ns / 1_000_000) as i64;
    was_ms != 0 && now_ms != 0 && now_ms != was_ms
}

/// 重载的侧别列表：每侧只取一次、值钳到 0/1，保持首次出现顺序。
pub(crate) fn unique_sides(sides: &[usize]) -> Vec<usize> {
    let mut done = [false; 2];
    let mut out = Vec::new();
    for s in sides {
        let s = (*s).min(1);
        if !done[s] {
            done[s] = true;
            out.push(s);
        }
    }
    out
}

/// 工具栏某条命令此刻可不可点（纯映射；`flags` 来自 `TextPage::toolbar_flags`）：
/// 复制到右/左按落点栏互斥，上一/下一差异看有无差异段，剪切/复制看有无选区。
pub(crate) fn toolbar_cmd_enabled(
    cmd: pc_core::command::CommandId,
    flags: (bool, bool, bool, bool),
) -> bool {
    let (copy_left, copy_right, nav, sel) = flags;
    match cmd {
        pc_core::command::CommandId::TextCopyToRight => copy_right,
        pc_core::command::CommandId::TextCopyToLeft => copy_left,
        pc_core::command::CommandId::PrevDifference
        | pc_core::command::CommandId::NextDifference => nav,
        pc_core::command::CommandId::TextCut | pc_core::command::CommandId::TextCopy => sel,
        _ => true,
    }
}

/// 外部改动心跳的一步判定（在 `picker/prompt` 让路之后调）：
/// 没有命中 → 清忽略标记；与上次提示时相同 → 不重复弹；否则该弹。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeartbeatStep {
    ClearSeen,
    Skip,
    Prompt,
}

pub(crate) fn heartbeat_hits_step(
    hits: &[(usize, u64)],
    seen: Option<&[(usize, u64)]>,
) -> HeartbeatStep {
    if hits.is_empty() {
        return HeartbeatStep::ClearSeen;
    }
    if seen == Some(hits) {
        return HeartbeatStep::Skip;
    }
    HeartbeatStep::Prompt
}

/// 心跳命中的侧别列表（按命中顺序）。
pub(crate) fn hit_sides(hits: &[(usize, u64)]) -> Vec<usize> {
    hits.iter().map(|(s, _)| *s).collect()
}

/// 心跳提示的说明文字：命中的文件路径用 ` · ` 连接。
pub(crate) fn hit_note(hits: &[(usize, u64)], path0: &str, path1: &str) -> String {
    hits.iter()
        .map(|(side, _)| if *side == 0 { path0 } else { path1 })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// 「重新载入」遇到未保存改动时的提示正文键：两侧都脏 / 只左脏 / 只右脏。
pub(crate) fn reload_dirty_body_key(left_dirty: bool, right_dirty: bool) -> &'static str {
    if left_dirty && right_dirty {
        keys::TXT_RELOAD_DIRTY_BOTH
    } else if left_dirty {
        keys::TXT_RELOAD_DIRTY_LEFT
    } else {
        keys::TXT_RELOAD_DIRTY_RIGHT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_log_mapping_covers_all_kinds() {
        // 每个 kind 都有文案键；整栏/全局动作才走 plain。
        let kinds = [
            TextEditKind::Text,
            TextEditKind::SplitRow,
            TextEditKind::InsertRow,
            TextEditKind::DeleteRow,
            TextEditKind::DeleteSelection,
            TextEditKind::ClearRow,
            TextEditKind::ClearRows,
            TextEditKind::ClearSide,
            TextEditKind::Paste,
            TextEditKind::Cut,
            TextEditKind::CopyToRight,
            TextEditKind::CopyToLeft,
            TextEditKind::Undo,
            TextEditKind::Redo,
        ];
        for k in kinds {
            assert!(!edit_log_key(k).is_empty());
        }
        for k in [TextEditKind::CopyToRight, TextEditKind::CopyToLeft, TextEditKind::Undo, TextEditKind::Redo] {
            assert!(edit_log_plain(k));
        }
        for k in [TextEditKind::Text, TextEditKind::Paste, TextEditKind::Cut] {
            assert!(!edit_log_plain(k));
        }
        assert_eq!(edit_log_side_key(0), keys::TXT_POS_LEFT);
        assert_eq!(edit_log_side_key(1), keys::TXT_POS_RIGHT);
        assert_eq!(edit_log_side_key(9), keys::TXT_POS_LEFT, "只有 1 算右，其余按原逻辑落左");
    }

    #[test]
    fn open_and_save_log_events_classify() {
        let ok = Ok(OpenNote {
            readonly: true,
            ready: true,
        });
        assert_eq!(open_log_of(&ok), OpenLog::Loaded { readonly: true });
        let ok2 = Ok(OpenNote {
            readonly: false,
            ready: false,
        });
        assert_eq!(open_log_of(&ok2), OpenLog::Loaded { readonly: false });
        let err: Result<OpenNote, AttachErr> = Err(AttachErr::BadSide(2));
        assert_eq!(
            open_log_of(&err),
            OpenLog::Failed(&AttachErr::BadSide(2))
        );

        assert_eq!(save_log_of(&SaveNote::Saved { bytes: 3 }), SaveLog::Saved);
        assert_eq!(save_log_of(&SaveNote::Nothing), SaveLog::Nothing);
        assert_eq!(save_log_of(&SaveNote::ReadOnly), SaveLog::ReadOnly);
        let msg = pc_core::Msg::new("x");
        assert_eq!(save_log_of(&SaveNote::Failed(msg.clone())), SaveLog::Failed(&msg));
    }

    #[test]
    fn stale_guard_and_unique_sides() {
        // 打开时 1000ms，盘上 1000ms → 不拦；被人改到 2000ms → 拦；用户确认后放行。
        assert!(!save_stale_blocked(1_000_000_000, 1000, false));
        assert!(save_stale_blocked(1_000_000_000, 2000, false));
        assert!(!save_stale_blocked(1_000_000_000, 2000, true));
        // 任一边拿不到时间（0）→ 不拦。
        assert!(!save_stale_blocked(0, 2000, false));
        assert!(!save_stale_blocked(1_000_000_000, 0, false));

        assert_eq!(unique_sides(&[]), Vec::<usize>::new());
        assert_eq!(unique_sides(&[0, 1, 0, 1, 1]), vec![0, 1]);
        assert_eq!(unique_sides(&[5, 0, 2]), vec![1, 0]);
    }
    #[test]
    fn reload_log_line_uses_lang_pack_in_both_languages() {
        use crate::i18n::I18n;
        use pc_core::text::contract::{ReloadNote, ReloadReason};
        let note = ReloadNote {
            side: 1,
            reason: ReloadReason::UserReload,
            rev_before: 4,
            rev_after: 5,
            lines: 12,
            bytes: 34,
            took_ms: 7,
        };
        let zh = I18n::new(pc_core::lang::load("zh-CN", None).0);
        let line = reload_log_line(&zh, &note);
        assert_eq!(line, "重载第 1 栏（用户重载）：12 行 / 34 字节，7 ms，rev 4→5");
        let en = I18n::new(pc_core::lang::load("en-US", None).0);
        let line = reload_log_line(&en, &note);
        assert_eq!(line, "Reloaded side 1 (user reload): 12 lines / 34 bytes, 7 ms, rev 4→5");
    }

    #[test]
    fn heartbeat_and_reload_helpers() {
        let h = [(0usize, 10u64)];
        assert_eq!(heartbeat_hits_step(&[], None), HeartbeatStep::ClearSeen);
        assert_eq!(heartbeat_hits_step(&h, None), HeartbeatStep::Prompt);
        assert_eq!(heartbeat_hits_step(&h, Some(&h)), HeartbeatStep::Skip);
        let h2 = [(0usize, 10u64), (1, 20)];
        assert_eq!(heartbeat_hits_step(&h2, Some(&h)), HeartbeatStep::Prompt);
        assert_eq!(hit_sides(&h2), vec![0, 1]);
        assert_eq!(hit_note(&h2, "L/a", "R/b"), "L/a · R/b");
        assert_eq!(hit_note(&[], "L/a", "R/b"), "");
        assert_eq!(reload_dirty_body_key(true, true), keys::TXT_RELOAD_DIRTY_BOTH);
        assert_eq!(reload_dirty_body_key(true, false), keys::TXT_RELOAD_DIRTY_LEFT);
        assert_eq!(reload_dirty_body_key(false, true), keys::TXT_RELOAD_DIRTY_RIGHT);
        assert_eq!(reload_dirty_body_key(false, false), keys::TXT_RELOAD_DIRTY_RIGHT);
    }

    #[test]
    fn toolbar_command_enabled_maps_flags() {
        use pc_core::command::CommandId;
        let all_off = (false, false, false, false);
        assert!(!toolbar_cmd_enabled(CommandId::TextCopyToRight, all_off));
        assert!(!toolbar_cmd_enabled(CommandId::TextCopyToLeft, all_off));
        assert!(!toolbar_cmd_enabled(CommandId::NextDifference, all_off));
        assert!(!toolbar_cmd_enabled(CommandId::TextCut, all_off));
        assert!(toolbar_cmd_enabled(CommandId::FindText, all_off), "其余按钮恒可用");
        let (cl, cr, nav, sel) = (true, false, true, false);
        let f = (cl, cr, nav, sel);
        assert!(toolbar_cmd_enabled(CommandId::TextCopyToLeft, f));
        assert!(!toolbar_cmd_enabled(CommandId::TextCopyToRight, f));
        assert!(toolbar_cmd_enabled(CommandId::PrevDifference, f));
        assert!(!toolbar_cmd_enabled(CommandId::TextCopy, f));
        assert!(toolbar_cmd_enabled(CommandId::TextPaste, f));
    }

}
