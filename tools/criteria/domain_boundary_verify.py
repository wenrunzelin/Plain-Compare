#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""域界收口判据（DB-01…DB-09，2026-12-20 锁定）。

锁在 `docs/域界收口/验收与判据.md` §二。查“字段私有到域 + 域外只经窄门面 + 不出口内部 &mut”：
字段可见性 / 无 DerefMut / 域内方法不返回内部 &mut / 域外不穿透调用 / facade 名单 / SessionChrome 出口 /
基座不执行业务域 / 文档 / 样式分发归域（app 不集中穿透视图实体）。
用法：python tools/criteria/domain_boundary_verify.py
"""
import os
import re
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
        ds[:] = [d for d in ds if d not in ("target", ".git")]
        for f in fs:
            if f.endswith(".rs"):
                out.append(os.path.relpath(os.path.join(r, f), ROOT).replace("\\", "/"))
    return sorted(out)


def strip_comments(s):
    out = []
    for line in s.split("\n"):
        # 去掉 // 之后（字符串里的 // 在这些文件里不涉及字段声明）
        out.append(line.split("//")[0])
    return "\n".join(out)


def struct_body(src, name):
    m = re.search(r"\b(?:pub(?:\([^)]*\))?\s+)?struct\s+" + re.escape(name) + r"(?:\s*<[^>]*>)?\s*\{", src)
    if not m:
        return None
    i = m.end()
    depth = 1
    while i < len(src) and depth > 0:
        if src[i] == "{":
            depth += 1
        elif src[i] == "}":
            depth -= 1
        i += 1
    return src[m.end(): i - 1]


def field_vis(body):
    out = []
    for raw in body.split("\n"):
        line = raw.split("//")[0].strip()
        m = re.match(r"(pub(?:\s*\([^)]*\))?\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*:", line)
        if m:
            out.append(((m.group(1) or "").strip(), m.group(2)))
    return out


results = []


def check(cid, ok, detail=""):
    results.append((cid, bool(ok), detail))


# ---------- DB-01 字段可见性 ----------
FIELD_RULES = [
    ("crates/pc-ui/src/folder/page/doc.rs", "CompareDoc", {"", "pub(in crate::folder)"}),
    ("crates/pc-ui/src/folder/view/mod.rs", "FolderView", {"", "pub(in crate::folder)"}),
    ("crates/pc-ui/src/folder/chrome/mod.rs", "FolderChrome", {"", "pub(in crate::folder)"}),
    ("crates/pc-ui/src/folder/tree/mod.rs", "FolderTree", {"", "pub(in crate::folder)"}),
    ("crates/pc-ui/src/folder/page/diag.rs", "FolderDiag", {"", "pub(in crate::folder)"}),
    ("crates/pc-ui/src/folder/ops/align_ops.rs", "RenameEdit", {"", "pub(in crate::folder)"}),
    ("crates/pc-ui/src/folder/controller/mod.rs", "DriveState", {"", "pub(in crate::folder)"}),
    ("crates/pc-ui/src/session/chrome/mod.rs", "SessionChrome", {"", "pub(in crate::session)"}),
    ("crates/pc-ui/src/session/home/view.rs", "HomeView", {""}),
    ("crates/pc-ui/src/text/state.rs", "TextState", {"", "pub(in crate::text)"}),
    ("crates/pc-ui/src/text/shell_state.rs", "TextShellState", {"", "pub(in crate::text)"}),
    ("crates/pc-ui/src/text/shell_state.rs", "PendingSaves", {"", "pub(in crate::text)"}),
]
bad = []
for rel, st, allowed in FIELD_RULES:
    src = strip_comments(read(rel))
    body = struct_body(src, st)
    if body is None:
        bad.append(f"{rel}: 找不到 struct {st}")
        continue
    for vis, name in field_vis(body):
        if vis not in allowed:
            bad.append(f"{rel}:{st}.{name} 可见性={vis or '私有(未知)'}")
check("DB-01", not bad, f"违规={bad[:8]}")

# ---------- DB-02 CompareDoc 无 DerefMut、无外露可变访问器 ----------
doc_src = strip_comments(read("crates/pc-ui/src/folder/page/doc.rs"))
bad = []
if re.search(r"impl\s+(?:std::ops::)?DerefMut\s+for\s+CompareDoc", doc_src):
    bad.append("CompareDoc 仍有 DerefMut")
for name in (
    "view_mut", "text_mut", "chrome_mut", "tree_mut", "addr_inputs_mut",
    "sel_mut", "rows_mut", "expanded_mut",
):
    if re.search(r"pub\(crate\)\s+fn\s+" + name + r"\s*\(", doc_src):
        bad.append(f"CompareDoc::pub(crate) {name}")
check("DB-02", not bad, f"违规={bad[:8]}")

# ---------- DB-03 域内方法不返回内部类型 &mut；FolderView 方法收域 ----------
# `CompareDoc` 是跨域文档门面句柄（字段域内可见、方法为窄门面）；允许 `&mut CompareDoc` 句柄返回。
INTERNAL_TYPES = (
    "FolderView", "FolderChrome", "FolderTree", "FolderController", "FolderDiag",
    "RenameEdit", "DriveState",
    "TextState", "SessionChrome", "HomeView", "SessionController", "SessionCatalog",
    "SessionHost", "Selection", "Expanded", "TreeOutcome", "ScanJob", "VerifyJob",
    "LiveJob", "ProjectJob", "CompareDrag", "FolderClipSlot", "TextShellState",
)
sig_re = re.compile(r"pub\(crate\)\s+fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(")
bad = []
for base in ("crates/pc-ui/src/folder", "crates/pc-ui/src/session", "crates/pc-ui/src/text"):
    for rel in rs_files(base):
        s = strip_comments(read(rel))
        for m in sig_re.finditer(s):
            # 取参数/返回签名：到 `{` 或 `;`（跳过括号里的内容，但直接扫到函数体起点即可）
            j = m.end()
            depth = 1
            while j < len(s) and depth > 0:
                if s[j] == "(":
                    depth += 1
                elif s[j] == ")":
                    depth -= 1
                j += 1
            k = s.find("{", j)
            semi = s.find(";", j)
            end = min(x for x in (k if k != -1 else 10**9, semi if semi != -1 else 10**9))
            if end >= 10**9:
                continue
            sig = s[m.start():end]
            ret = sig.split("->", 1)[1] if "->" in sig else ""
            if "&mut" in ret and any(re.search(r"\b" + t + r"\b", ret) for t in INTERNAL_TYPES):
                bad.append(f"{rel}:{m.group(1)}")
# FolderView 的方法（impl FolderView 内）不得 pub(crate)/pub
fv_src = strip_comments(read("crates/pc-ui/src/folder/view/mod.rs"))
for m in re.finditer(r"pub(?:\(crate\))?\s+fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(", fv_src):
    # 行首缩进的 impl 内方法：只认 4 空格缩进且 pub(crate)/pub
    line_start = fv_src.rfind("\n", 0, m.start()) + 1
    line = fv_src[line_start:m.start() + len(m.group(0))]
    if line.startswith("    pub"):
        bad.append(f"folder/view/mod.rs:{m.group(1)} 仍对域外可见")
check("DB-03", not bad, f"违规={bad[:8]}")

# ---------- DB-04 域外不穿透调用/不摸字段 ----------
bad = []
banned_calls = (
    r"\.chrome\s*\(", r"\.chrome_mut\s*\(", r"\.text_mut\s*\(", r"\.view_mut\s*\(",
    r"\.tree_mut\s*\(", r"\.tree\s*\(", r"\.sel_mut\s*\(", r"\.rows_mut\s*\(",
    r"\.expanded_mut\s*\(", r"\.addr_inputs_mut\s*\(", r"\.text\(\)\.(?:view|filter|rules|log)\b",
    # 2026-12-20 漏网补漏：域外不直拿这些内部状态/访问器（走窄命令 rename_edit_info/log_line/set_auto_refresh_sec/剪贴板门面）。
    r"\.rename_edit\s*\(", r"\.rename_edit_mut\s*\(", r"\.take_rename_edit\s*\(", r"\.set_rename_edit\s*\(",
    r"\.rules_mut\s*\(", r"\.log_mut\s*\(", r"\.clip\s*\.",
)
for rel in rs_files("crates/pc-ui/src"):
    if rel.startswith("crates/pc-ui/src/folder/"):
        continue
    s = strip_comments(read(rel))
    for pat in banned_calls:
        for m in re.finditer(pat, s):
            line_no = s[:m.start()].count("\n") + 1
            bad.append(f"{rel}:{line_no}:{pat}")
    # 域外不得直读域内壳层状态字段（方法调用 `.field.method(` 允许；裸 `.field.x` 拒绝）。
    for owner, home in (("folder_diag", "crates/pc-ui/src/folder/"), ("text_shell", "crates/pc-ui/src/text/")):
        if rel.startswith(home):
            continue
        for m in re.finditer(r"\.\s*" + owner + r"\s*\.\s*([a-z_][A-Za-z0-9_]*)\b(?!\s*\()", s):
            line_no = s[:m.start()].count("\n") + 1
            bad.append(f"{rel}:{line_no}:{owner}.{m.group(1)}")
check("DB-04", not bad, f"穿透={bad[:8]}")

# ---------- DB-05 窄门面名单 ----------
doc_facade = [
    "text_view", "text_view_ref", "has_text_view", "install_text_view", "clear_text_view",
    "set_text_filter", "text_filter", "flip_ignore_whitespace",
    "rows", "expanded", "filter", "counts", "sel", "dummy", "last_select", "scroll_offset",
    "set_scroll_offset", "table_scroll_y", "set_table_scroll_y", "set_target_side",
    "tree_jobs_busy", "tree_snapshot_present", "tree_marks_list", "tree_marks_newly",
    "tree_skipped", "tree_special_pairs_len",
    "mru_flyout", "set_mru_flyout", "addr_menu", "set_addr_menu", "filter_flyout_open",
    "clear_tip_hover", "ctx_menu_open", "take_ctx_menu",
    "op_handle_copy", "op_handle_align", "op_handle_exact", "any_op_window_open",
    "table_rows_rendered", "compare_scroll_metrics", "table_scroll_wiring",
    "request_folder_rescan", "take_pending_rescan", "reload_folder_shortcuts",
    "path_problem_if_side_were", "status_counts_for_page",
]
page_src = strip_comments(read("crates/pc-ui/src/folder/page.rs"))
shell_facade = [
    "mru_flyout", "set_mru_flyout", "addr_menu", "set_addr_menu", "filter_flyout_open",
    "clear_tip_hover", "ctx_menu_open", "take_ctx_menu",
]
miss = [f"CompareDoc::{n}" for n in doc_facade if not re.search(r"pub\(crate\)\s+fn\s+" + n + r"\s*\(", doc_src)]
miss += [f"Shell::{n}" for n in shell_facade if not re.search(r"pub\(crate\)\s+fn\s+" + n + r"\s*\(", page_src)]
check("DB-05", not miss, f"缺门面={miss[:8]}")

# ---------- DB-06 SessionChrome 出口 + Shell chrome 收域 ----------
bad = []
if not re.search(r"pub\(in crate::folder\)\s+fn\s+chrome\s*\(", page_src):
    bad.append("Shell::chrome 未收为 pub(in crate::folder)")
if not re.search(r"pub\(in crate::folder\)\s+fn\s+chrome_mut\s*\(", page_src):
    bad.append("Shell::chrome_mut 未收为 pub(in crate::folder)")
if re.search(r"pub\(crate\)\s+fn\s+chrome(?:_mut)?\s*\(", page_src):
    bad.append("Shell::chrome 仍有 pub(crate)")
sc_src = strip_comments(read("crates/pc-ui/src/session/chrome/mod.rs"))
for m in sig_re.finditer(sc_src):
    j = m.end(); depth = 1
    while j < len(sc_src) and depth > 0:
        if sc_src[j] == "(": depth += 1
        elif sc_src[j] == ")": depth -= 1
        j += 1
    k = sc_src.find("{", j); semi = sc_src.find(";", j)
    end = min(k if k != -1 else 10**9, semi if semi != -1 else 10**9)
    sig = sc_src[m.start():end]
    ret = sig.split("->", 1)[1] if "->" in sig else ""
    if "&mut" in ret:
        bad.append(f"SessionChrome::{m.group(1)} 返回 &mut")
for rel in rs_files("crates/pc-ui/src"):
    if rel.startswith("crates/pc-ui/src/session/"):
        continue
    s = strip_comments(read(rel))
    for m in re.finditer(r"session_chrome\s*\.\s*(tree|recent|tree_split|tab_strip|tab_drag|tab_hover|tab_menu)\b(?!\s*\()", s):
        bad.append(f"{rel}:{s[:m.start()].count(chr(10))+1}:session_chrome.{m.group(1)}")
check("DB-06", not bad, f"违规={bad[:8]}")

# ---------- DB-08 基座不执行业务域状态：foundation 不得 impl Shell / 摸业务域壳层字段 ----------
bad = []
for rel in rs_files("crates/pc-ui/src/foundation"):
    s = strip_comments(read(rel))
    if re.search(r"\bimpl\s+Shell\b", s):
        bad.append(f"{rel}: impl Shell")
    for pat in (r"\.folder_diag\b", r"\.text_shell\b", r"\.session\b", r"\.clip\b"):
        for m in re.finditer(pat, s):
            line_no = s[:m.start()].count("\n") + 1
            bad.append(f"{rel}:{line_no}:{pat}")
if exists("crates/pc-ui/src/foundation/async_state.rs") or not exists("crates/pc-ui/src/app/async_state.rs"):
    bad.append("async_state.rs 应在 app/（异步快照编排归应用域）")
check("DB-08", not bad, f"违规={bad[:8]}")

# ---------- DB-09 样式分发归域：主题经控制器/门面下发，app 不集中穿透视图实体 ----------
bad = []
app_style_files = rs_files("crates/pc-ui/src/app")
for rel in app_style_files:
    s = strip_comments(read(rel))
    for pat in (
        r"\brestyle_open_views\b",
        r"\.text_inputs\s*\(",
        r"\.rename_input_field\s*\(",
    ):
        for m in re.finditer(pat, s):
            line_no = s[:m.start()].count("\n") + 1
            bad.append(f"{rel}:{line_no}:{pat}")
cmd_src = strip_comments(read("crates/pc-ui/src/app/shell_cmd.rs"))
for pat in (
    r"\.op_handle_copy\s*\(",
    r"\.op_handle_align\s*\(",
    r"\.op_handle_exact\s*\(",
):
    for m in re.finditer(pat, cmd_src):
        bad.append(f"app/shell_cmd.rs:{cmd_src[:m.start()].count(chr(10))+1}:{pat}")
# 主题变更必须经会话控制器/各域薄入口，不再由 Shell 遍历 docs 推开
if not re.search(r"self\.session\.apply_style\s*\(", cmd_src):
    bad.append("shell_cmd 未经 SessionController::apply_style 分发样式")
for needle in ("self.restyle_folder_shell(", "self.restyle_session_editor(", "self.restyle_prompt_window("):
    if needle not in cmd_src:
        bad.append(f"shell_cmd 缺域入口：{needle}")
check("DB-09", not bad, f"违规={bad[:8]}")

# ---------- DB-07 文档 ----------
conv = read("docs/CONVENTIONS.md")
if os.path.isdir(os.path.join(ROOT, "docs", "域界收口")):
    docs = ["README.md", "规则与口径.md", "任务清单-落地.md", "验收与判据.md", "已完成任务清单.md"]
    miss_d = [d for d in docs if not exists(f"docs/域界收口/{d}")]
    ok = not miss_d and "锁定" in read("docs/域界收口/README.md") and "域界收口" in conv
    check("DB-07", ok, f"缺文档={miss_d} conv={'域界收口' in conv}")
else:
    check("DB-07", "域界收口" in conv, f"公开镜像不含内部 docs，只查 CONVENTIONS：{'域界收口' in conv}")

fails = [r for r in results if not r[1]]
for cid, ok, detail in results:
    print(("PASS " if ok else "FAIL ") + cid + "  " + detail)
print("-" * 56)
if fails:
    print(f"域界收口判据：FAIL {len(fails)} / {len(results)}（{', '.join(r[0] for r in fails)}）")
    sys.exit(1)
print(f"域界收口判据：全过（{len(results)} 项）")
