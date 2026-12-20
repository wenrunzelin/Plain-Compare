#!/usr/bin/env python
# -*- coding: utf-8 -*-
"""Shell 收口轮补充判据（2026-12-19）。

  A. Shell 字段数棘轮：`struct Shell` 字段 ≤ 52（本轮 83→52，只许降不许升）
  B. 已迁/已删字段不得回到 Shell（tree_width/tree_drag/log_panel_*/options_window/live/
     save_config/load_lang/pending_diag_*/hb_*/stale_ok_once/budget_armed/huge_warned）
  C. 选项窗口接线：句柄/live/保存/语言通道只在 ConfigHost，Shell 通过 config.window 等使用
  D. 页级状态结构存在：SessionChrome 树宽/拖拽、LogPanelState、FolderDiag、TextShellState
退出码 0 = 全过。
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "crates" / "pc-ui" / "src"
fails = []


def read(rel):
    return (SRC / rel).read_text(encoding="utf-8")


# ---------- A. Shell 字段数棘轮 ----------
lib = read("lib.rs")
a = lib.index("pub struct Shell {")
b = lib.index("\n}", a)
body = lib[a:b]
fields = re.findall(r"^\s{4}(?:pub(?:\(crate\))?\s+)?([a-z_0-9]+)\s*:", body, re.M)
LIMIT = 52
if len(fields) > LIMIT:
    fails.append(f"A Shell 字段数 {len(fields)} > 棘轮 {LIMIT}")
if len(set(fields)) != len(fields):
    fails.append("A Shell 字段重名")

# ---------- B. 已迁/已删字段不得回到 Shell ----------
FORBIDDEN = [
    "store", "sessions", "docs", "home_shortcuts", "tree_scroll", "recent_scroll",
    "tab_drag", "tab_hover", "tab_bounds", "tab_strip_top", "tab_strip_bottom", "tab_menu",
    "tree_width", "tree_drag", "log_panel_open", "log_scroll", "log_bar_drag",
    "pending_diag_drag", "pending_diag_ctx", "pending_diag_dbl", "pending_diag_align",
    "pending_diag_select", "pending_diag_nav", "pending_diag_copy", "pending_diag_find",
    "pending_diag_find_step", "diag_align_run", "diag_copy_run", "diag_copy_cancel_after",
    "diag_prerelease", "diag_prerelease_tick", "dirty_bytes", "budget_seen", "drag_grab",
    "active_side", "text_drag", "nav_bounds", "stale_ok_once", "hb_gen", "hb_seen",
    "huge_warned", "budget_armed", "text_view_sub", "options_window", "live",
    "save_config", "load_lang",
]
for f in FORBIDDEN:
    if f in fields:
        fails.append(f"B Shell 仍含已迁/已删字段: {f}")

# ---------- C. 选项窗口接线 ----------
cfg = read("app/config_host.rs")
for needle in ("window: Option<WindowHandle<OptionsWindow>>", "live: Rc<RefCell<Settings>>",
               "service: ConfigService", "load_lang", "save: Option"):
    if needle not in cfg:
        fails.append(f"C ConfigHost 缺少接线字段: {needle}")
cmd = read("app/shell_cmd.rs")
for needle in ("self.config.window", "self.config.service.clone()", "self.config.live.clone()",
               "self.config.save_now()", "self.config.sync_live()", "self.config.load_lang_pack("):
    if needle not in cmd:
        fails.append(f"C 选项窗/配置接线未走 ConfigHost: {needle}")
# Shell 结构体本身不再持以上字段
if "pub struct Shell" in lib and re.search(r"^\s{4}options_window\s*:", body, re.M):
    fails.append("C Shell 仍直接持有 options_window 字段")

# ---------- D. 页级状态结构 ----------
checks = [
    ("session/chrome/mod.rs", "tree_split: SplitterState"),
    ("session/chrome/mod.rs", "tab_strip: TabStripGeometry"),
    ("foundation/pane.rs", "pub(crate) struct ScrollPaneState"),
    ("foundation/pane.rs", "pub(crate) struct SplitterState"),
    ("foundation/pane.rs", "pub(crate) struct TabStripGeometry"),
    ("app/page_view.rs", "pub(crate) struct LogPanelState"),
    ("folder/page/diag.rs", "pub(crate) struct FolderDiag"),
    ("text/shell_state.rs", "pub(crate) struct TextShellState"),
    ("app/config_host.rs", "pub(crate) struct ConfigHost"),
]
for rel, needle in checks:
    if needle not in read(rel):
        fails.append(f"D {rel} 缺少 {needle}")
# 原先散在 Shell 上的字段定义不再在 lib.rs
for gone in ("pub(crate) struct LogPanelState", "pub(crate) struct FolderDiag", "pub(crate) struct TextShellState"):
    if gone in lib:
        fails.append(f"D {gone} 不应定义在 Shell 文件")

if fails:
    print(f"Shell 收口判据：{len(fails)} 项失败")
    for f in fails:
        print("  ✗", f)
    sys.exit(1)

print(f"Shell 收口判据：全过（Shell 字段 {len(fields)}/{LIMIT}，禁回字段 0，选项窗接线走 ConfigHost，页级状态结构齐）")
