#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""应用域（app）拆分与通用件抽取判据（AS-01…AS-08，2026-12-20 锁定）。

锁在 `docs/应用域/验收与判据.md` §二。改动任何一项检查、基线都要先报搭档并改文档。
用法：python tools/criteria/app_split_verify.py
"""
import os
import re
import subprocess
import sys

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))


def read(rel):
    p = os.path.join(ROOT, rel)
    if not os.path.exists(p):
        return ""
    return open(p, encoding="utf-8", errors="replace").read()


def exists(rel):
    return os.path.exists(os.path.join(ROOT, rel))


def rs_files(base_rel):
    base = os.path.join(ROOT, base_rel)
    out = []
    if not os.path.isdir(base):
        return out
    for r, ds, fs in os.walk(base):
        ds[:] = [d for d in ds if d != "target"]
        for f in fs:
            if f.endswith(".rs"):
                out.append(os.path.relpath(os.path.join(r, f), ROOT).replace("\\", "/"))
    return sorted(out)


results = []


def check(cid, ok, detail=""):
    results.append((cid, bool(ok), detail))


# ---------- AS-01 基座里的 33 文件债已清出 ----------
gone = [
    "crates/pc-core/src/foundation/command.rs",
    "crates/pc-core/src/foundation/config.rs",
    "crates/pc-core/src/foundation/config_service.rs",
    "crates/pc-core/src/foundation/intent.rs",
    "crates/pc-core/src/foundation/option_spec.rs",
    "crates/pc-core/src/foundation/state.rs",
    "crates/pc-platform/src/foundation/shell_menu.rs",
    "crates/pc-ui/src/foundation/app.rs",
    "crates/pc-ui/src/foundation/commands.rs",
    "crates/pc-ui/src/foundation/menu_bar.rs",
    "crates/pc-ui/src/foundation/option_view.rs",
    "crates/pc-ui/src/foundation/page.rs",
    "crates/pc-ui/src/foundation/address.rs",
    "crates/pc-ui/src/foundation/page_view.rs",
    "crates/pc-ui/src/foundation/heartbeat.rs",
    "crates/pc-ui/src/foundation/status.rs",
    "crates/pc-ui/src/foundation/config_host.rs",
    "crates/pc-ui/src/foundation/empty_page.rs",
    "crates/pc-ui/src/foundation/self_test.rs",
    "crates/pc-ui/src/foundation/async_dump.rs",
    "crates/pc-ui/src/foundation/paint.rs",
    "crates/pc-ui/src/foundation/shell_boot.rs",
    "crates/pc-ui/src/foundation/shell_cmd.rs",
    "crates/pc-ui/src/foundation/shell_glue.rs",
    "crates/pc-ui/src/foundation/shell_ops.rs",
    "crates/pc-ui/src/foundation/shell_prompt.rs",
    "crates/pc-ui/src/foundation/shell_render.rs",
    "crates/pc-ui/src/foundation/shell_dump.rs",
]
still = [f for f in gone if exists(f)]
# options_window 目录与两个拆分子文件
for sub in ("mod", "render", "widgets"):
    if exists(f"crates/pc-ui/src/foundation/options_window/{sub}.rs"):
        still.append(f"crates/pc-ui/src/foundation/options_window/{sub}.rs")
pf = read("crates/pc-ui/src/foundation/progress.rs")
if any(tok in pf for tok in ("OpProgress", "progress_block", "folder::ops")):
    still.append("foundation/progress.rs 仍含文件操作进度")
pp = read("crates/pc-platform/src/foundation/paths.rs")
if any(tok in pp for tok in ("fn data_dir", "fn migrate_legacy_files", "PlainCompare")):
    still.append("foundation/paths.rs 仍含产品目录策略")
kb = read("crates/pc-core/src/foundation/keybinding.rs")
if not ("pub fn validate_binding" in kb and "pub fn pretty_binding" in kb):
    still.append("foundation/keybinding.rs 缺键位通用机制")
check("AS-01", not still, f"残留={still[:6]}")

# ---------- AS-02 foundation 不依赖 app/业务域；F-12 白名单空 ----------
fv = read("tools/criteria/foundation_verify.py")
allow_empty = bool(re.search(r"ALLOW\s*=\s*\{\s*\}", fv))
forbid_app = "crate::app" in fv
bad = []
for crate in ("pc-core", "pc-platform", "pc-ui"):
    for rel in rs_files(f"crates/{crate}/src/foundation"):
        s = open(os.path.join(ROOT, rel), encoding="utf-8", errors="replace").read()
        for i, raw in enumerate(s.split("\n"), 1):
            code = raw.split("//")[0]
            if re.search(r"crate::app\b|\bapp::(?:command|config|option_spec|state|paths|shell_menu|progress|commands|shell_|option_view|menu_bar|page|address|page_view|status|heartbeat|config_host|empty_page|self_test|async_dump|paint|run)\b", code):
                bad.append(f"{rel}:{i}")
            if re.search(r"\b(CommandRow|ShortcutBinding)\b", code) and "Vec<ShortcutBinding" not in code and "ShortcutBinding<" not in code and "ShortcutBinding {" not in code and "pub struct ShortcutBinding" not in code:
                bad.append(f"{rel}:{i}:product-type")
check("AS-02", allow_empty and forbid_app and not bad, f"allow_empty={allow_empty} forbid_app={forbid_app} 违规={bad[:6]}")

# ---------- AS-03 app 落位 ----------
need = [
    "crates/pc-core/src/app/mod.rs",
    "crates/pc-core/src/app/command.rs",
    "crates/pc-core/src/app/config.rs",
    "crates/pc-core/src/app/config_service.rs",
    "crates/pc-core/src/app/intent.rs",
    "crates/pc-core/src/app/option_spec.rs",
    "crates/pc-core/src/app/state.rs",
    "crates/pc-core/src/app/theme_roles.rs",
    "crates/pc-platform/src/app/mod.rs",
    "crates/pc-platform/src/app/paths.rs",
    "crates/pc-platform/src/app/shell_menu.rs",
    "crates/pc-ui/src/app/mod.rs",
    "crates/pc-ui/src/app/run.rs",
    "crates/pc-ui/src/app/commands.rs",
    "crates/pc-ui/src/app/menu_bar.rs",
    "crates/pc-ui/src/app/option_view.rs",
    "crates/pc-ui/src/app/options_window/mod.rs",
    "crates/pc-ui/src/app/options_window/render.rs",
    "crates/pc-ui/src/app/options_window/widgets.rs",
    "crates/pc-ui/src/app/page.rs",
    "crates/pc-ui/src/app/address.rs",
    "crates/pc-ui/src/app/page_view.rs",
    "crates/pc-ui/src/app/progress.rs",
    "crates/pc-ui/src/app/heartbeat.rs",
    "crates/pc-ui/src/app/status.rs",
    "crates/pc-ui/src/app/config_host.rs",
    "crates/pc-ui/src/app/empty_page.rs",
    "crates/pc-ui/src/app/self_test.rs",
    "crates/pc-ui/src/app/async_dump.rs",
    "crates/pc-ui/src/app/paint.rs",
    "crates/pc-ui/src/app/shell_boot.rs",
    "crates/pc-ui/src/app/shell_cmd.rs",
    "crates/pc-ui/src/app/shell_glue.rs",
    "crates/pc-ui/src/app/shell_ops.rs",
    "crates/pc-ui/src/app/shell_prompt.rs",
    "crates/pc-ui/src/app/shell_render.rs",
    "crates/pc-ui/src/app/shell_dump.rs",
    "crates/pc-ui/src/app/shell_shortcuts.rs",
]
miss = [f for f in need if not exists(f)]
check("AS-03", not miss, f"缺={miss[:6]}")

# ---------- AS-04 兼容导出 ----------
core_lib = read("crates/pc-core/src/lib.rs")
plat_lib = read("crates/pc-platform/src/lib.rs")
ui_lib = read("crates/pc-ui/src/lib.rs")
errs = []
if "pub use app::{command, config, config_service, intent, option_spec, state};" not in core_lib:
    errs.append("core lib 根重导出")
if "mod app;" not in plat_lib or "pub use app::shell_menu;" not in plat_lib:
    errs.append("platform lib app/shell_menu")
if "pub mod paths" not in plat_lib or "data_dir" not in plat_lib:
    errs.append("platform paths 合并导出")
if "mod app;" not in ui_lib or "pub use app::option_view;" not in ui_lib:
    errs.append("ui lib app/option_view")
for name in ("commands", "menu_bar", "options_window", "page", "address", "page_view", "progress", "heartbeat", "status", "config_host", "shell_cmd"):
    if not re.search(rf"pub\(crate\)\s+use\s+app::\{{[^}}]*\b{name}\b", ui_lib, re.S) and f"app::{name}" not in ui_lib:
        errs.append(f"ui lib 缺 alias {name}")
for m in ("command", "config", "config_service", "intent", "option_spec", "state"):
    if f"pub mod {m};" in read("crates/pc-core/src/foundation/mod.rs") and m != "command":
        errs.append(f"core foundation 仍声明 {m}")
ui_found_mod = read("crates/pc-ui/src/foundation/mod.rs")
for m in ("commands", "menu_bar", "options_window", "option_view", "shell_cmd", "config_host", "paint"):
    if f"pub mod {m};" in ui_found_mod or f"pub(crate) mod {m};" in ui_found_mod:
        errs.append(f"ui foundation 仍声明 {m}")
check("AS-04", not errs, f"问题={errs[:6]}")

# ---------- AS-05 通用表单控件抽取 ----------
form = read("crates/pc-ui/src/foundation/form.rs")
need_fns = ["field_label", "text_cell", "radio_item", "check_item", "step_button", "chip_button"]
miss_fn = [f for f in need_fns if f"pub(crate) fn {f}" not in form]
editor_files = rs_files("crates/pc-ui/src/session/ops/editor")
defs = []
for rel in editor_files:
    s = open(os.path.join(ROOT, rel), encoding="utf-8", errors="replace").read()
    for f in need_fns:
        if re.search(rf"^\s*fn\s+{f}\s*\(", s, re.M):
            defs.append(f"{rel}:{f}")
editor_all = "".join(open(os.path.join(ROOT, rel), encoding="utf-8", errors="replace").read() for rel in editor_files)
uses_form = ("foundation::form" in editor_all) or ("crate::form" in editor_all)
side_row_ok = "fn side_row(" in editor_all and "field_label(" in editor_all
check("AS-05", not miss_fn and not defs and uses_form and side_row_ok, f"缺fn={miss_fn} 旧定义={defs} uses={uses_form} side_row={side_row_ok}")

# ---------- AS-06 通用几何抽取 ----------
pane = read("crates/pc-ui/src/foundation/pane.rs")
pane_types = ["ScrollPaneState", "SplitterState", "TabStripGeometry", "TabDragState"]
miss_t = [t for t in pane_types if f"struct {t}" not in pane]
chrome = read("crates/pc-ui/src/session/chrome/mod.rs")
use_missing = [t for t in pane_types if t not in chrome]
old_fields = []
# 只查 struct 本体字段：`use ... ScrollHandle` / `fn new(tree_width: f32)` 不算旧字段。
m = re.search("struct\\s+SessionChrome\\s*\\{", chrome)
body = chrome[m.end(): chrome.find("\n}", m.end())] if m else ""
scan = body.replace("TabDragState", "")
for pat in ("ScrollHandle", "DragState", "tree_width: f32", "tab_bounds: Vec<", "tree_drag: Option<(f32, f32)>", "tree_scroll:", "recent_scroll:", "tab_strip_top: f32"):
    if pat in scan:
        old_fields.append(pat)
check("AS-06", not miss_t and not use_missing and not old_fields, f"缺类型={miss_t} Chrome缺={use_missing} 旧字段={old_fields[:6]}")

# ---------- AS-07 业务字段留会话域 ----------
biz_ok = (
    "tab_menu" in body and "tab_hover" in body and "tab_drag" in body and "SessionId" in body
    and "SessionChrome" in chrome
)
# 调用点不再直接摸滚动/几何内部（可走方法或组件成员）
tabs = read("crates/pc-ui/src/session/tabs.rs")
call_ok = "session_chrome" in tabs and "tab_strip" in tabs and "TabDragState" in tabs
check("AS-07", biz_ok and call_ok, f"biz={biz_ok} calls={call_ok}")

# ---------- AS-08 文档锁定（公开镜像不含内部 docs 时只查 CONVENTIONS 口径） ----------
conv = read("docs/CONVENTIONS.md")
if os.path.isdir(os.path.join(ROOT, "docs", "应用域")):
    docs = ["README.md", "架构-应用域.md", "任务清单-落地.md", "验收与判据.md", "已完成任务清单.md"]
    miss_d = [d for d in docs if not exists(f"docs/应用域/{d}")]
    arch = read("docs/基座域/架构-基座域.md")
    readme = read("docs/应用域/README.md")
    ok = (
        not miss_d
        and "app/" in conv
        and ("已清零" in arch or "清零" in arch)
        and "锁定" in readme
    )
    check("AS-08", ok, f"缺文档={miss_d} conv={'app/' in conv} arch={'清零' in arch}")
else:
    check("AS-08", "app/" in conv, f"公开镜像不含内部 docs/应用域，跳过；conv={'app/' in conv}")

fails = [r for r in results if not r[1]]
for cid, ok, detail in results:
    print(("PASS " if ok else "FAIL ") + cid + "  " + detail)
print("-" * 56)
if fails:
    print(f"应用域判据：FAIL {len(fails)} / {len(results)}（{', '.join(r[0] for r in fails)}）")
    sys.exit(1)
print(f"应用域判据：全过（{len(results)} 项）")
