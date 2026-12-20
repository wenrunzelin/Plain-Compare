#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""门面收债判据（FD-01…FD-07，2026-12-20 锁定）。

锁在 `docs/门面收债/验收与判据.md` §二。查“控制器/视图/文档现场不被穿透”：
字段可见性 + 控制器外不再直读 `session.host/catalog/view` + `session_shell` 不再直改页面内部/直写会话库。
用法：python tools/criteria/facade_debt_verify.py
"""
import os
import re
import sys

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
UI_SRC = os.path.join(ROOT, "crates", "pc-ui", "src")

results = []


def check(cid, ok, detail=""):
    results.append((cid, bool(ok), detail))


def read(p):
    try:
        return open(p, encoding="utf-8", errors="replace").read()
    except OSError:
        return ""


def rs_files(base):
    out = []
    for r, ds, fs in os.walk(base):
        ds[:] = [d for d in ds if d != "target"]
        for f in fs:
            if f.endswith(".rs"):
                out.append(os.path.relpath(os.path.join(r, f), ROOT).replace("\\", "/"))
    return sorted(out)


FILES = rs_files(os.path.join(ROOT, "crates"))
TEXT = {rel: read(os.path.join(ROOT, rel)) for rel in FILES}


def struct_body(src, name):
    m = re.search(rf"\bstruct\s+{re.escape(name)}\b[^{{]*\{{", src)
    if not m:
        return None
    i = m.end()
    depth = 1
    start = i
    while i < len(src) and depth > 0:
        if src[i] == "{":
            depth += 1
        elif src[i] == "}":
            depth -= 1
        i += 1
    return src[start : i - 1]


def field_vis(body):
    """返回字段行 [(vis, name)]；vis 为 'pub' / 'pub(crate)' / 'pub(in ...)' / ''。"""
    out = []
    for raw in body.split("\n"):
        line = raw.split("//")[0].strip()
        m = re.match(r"(pub(?:\s*\([^)]*\))?\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*:", line)
        if m:
            out.append(((m.group(1) or "").strip(), m.group(2)))
    return out


# ---------- FD-01 SessionController 字段私有 + 控制器外无 session.host/catalog/view 直读 ----------
ctrl_rel = "crates/pc-ui/src/session/controller/mod.rs"
ctrl_src = TEXT.get(ctrl_rel, "")
body = struct_body(ctrl_src, "SessionController")
leak = []
if body is None:
    leak.append("找不到 SessionController")
else:
    for vis, name in field_vis(body):
        if vis:
            leak.append(f"{name}: {vis}")
    if "pub(crate) struct SessionController" not in ctrl_src and "pub struct SessionController" not in ctrl_src:
        pass
direct = []
# 字段直读：「.session.host.」「.session.catalog.」「.session.view.」等；`session.catalog()`/`session.view()` 是门面方法，放行。
pat_direct = re.compile(r"\bsession\s*\.\s*(?:host|catalog|view)\s*\.")
for rel, s in TEXT.items():
    if not rel.startswith("crates/pc-ui/src/"):
        continue
    if rel.startswith("crates/pc-ui/src/session/controller/"):
        continue
    for i, line in enumerate(s.split("\n"), 1):
        code = line.split("//")[0]
        if pat_direct.search(code):
            direct.append(f"{rel}:{i}: {code.strip()[:100]}")
check("FD-01", not leak and not direct, f"字段泄漏={leak[:4]} 直读={direct[:6]}")

# ---------- FD-02 HomeView 字段私有 + session_shell 不直改页面内部 ----------
home_rel = "crates/pc-ui/src/session/home/view.rs"
home_src = TEXT.get(home_rel, "")
body = struct_body(home_src, "HomeView")
leak = []
if body is None:
    leak.append("找不到 HomeView")
else:
    for vis, name in field_vis(body):
        if vis:
            leak.append(f"{name}: {vis}")
sh_rel = "crates/pc-ui/src/session/session_shell.rs"
sh_src = TEXT.get(sh_rel, "")
bad_page = []
for pat, label in [
    (r"\.pending_rebuild\s*=", "pending_rebuild="),
    (r"\.set_sides_raw\s*\(", "set_sides_raw"),
    (r"\.set_side\s*\(", "set_side"),
    (r"\.set_rules\s*\(", "set_rules"),
    (r"\.folder_controller_mut\s*\(", "folder_controller_mut"),
    (r"doc\.kind\s*=", "doc.kind="),
]:
    if re.search(pat, sh_src):
        bad_page.append(label)
check("FD-02", not leak and not bad_page, f"HomeView 字段={leak[:4]} session_shell 直改={bad_page}")

# ---------- FD-03 session_shell 不直写会话库 + 旧未接流程已删 ----------
bad_cat = []
for pat in [
    r"session\s*\.\s*catalog\s*\.",  # 字段直写/直取（`catalog()` 只读方法放行）
    r"\.catalog\(\)\s*\.(?:add_saved|add_copy|add_auto|update_saved|remove_auto|remove_saved|drop_auto_of|find_saved|move_auto_to_saved)\b",
]:
    if re.search(pat, sh_src):
        bad_cat.append(pat)
dead_fns = []
for name in [
    "fn finish_session_edit_saved",
    "fn finish_session_save_as",
    "fn finish_session_edit_existing",
    "fn finish_session_edit(",
    "fn find_record",
    "fn drop_auto_of",
]:
    if name in sh_src:
        dead_fns.append(name)
check("FD-03", not bad_cat and not dead_fns, f"直写库={bad_cat} 旧函数残留={dead_fns}")

# ---------- FD-04 SessionChrome 字段只私有或 pub(in crate::session)；session 外不直读字段 ----------
chrome_rel = "crates/pc-ui/src/session/chrome/mod.rs"
chrome_src = TEXT.get(chrome_rel, "")
body = struct_body(chrome_src, "SessionChrome")
leak = []
if body is None:
    leak.append("找不到 SessionChrome")
else:
    for vis, name in field_vis(body):
        if vis and not vis.startswith("pub(in crate::session)") and vis != "pub(in crate::session)":
            leak.append(f"{name}: {vis}")
outer = []
# 直读字段才报；`self.session_chrome.tree_width()` 这类门面方法放行。
pat_chrome = re.compile(r"\.session_chrome\.([a-z_]+)\b(?!\s*\()")
for rel, s in TEXT.items():
    if not rel.startswith("crates/pc-ui/src/"):
        continue
    if rel.startswith("crates/pc-ui/src/session/"):
        continue
    for i, line in enumerate(s.split("\n"), 1):
        code = line.split("//")[0]
        if pat_chrome.search(code):
            outer.append(f"{rel}:{i}: {code.strip()[:90]}")
check("FD-04", not leak and not outer, f"字段可见性={leak[:4]} session 外直读={outer[:6]}")

# ---------- FD-05 CompareDoc 字段只私有 / pub(in crate::folder) ----------
doc_rel = "crates/pc-ui/src/folder/page/doc.rs"
doc_src = TEXT.get(doc_rel, "")
body = struct_body(doc_src, "CompareDoc")
leak = []
if body is None:
    leak.append("找不到 CompareDoc")
else:
    for vis, name in field_vis(body):
        if vis and vis != "pub(in crate::folder)":
            leak.append(f"{name}: {vis}")
check("FD-05", not leak, f"字段可见性={leak[:6]}")

# ---------- FD-06 FolderView 字段只私有 / pub(in crate::folder) ----------
fv_rel = "crates/pc-ui/src/folder/view/mod.rs"
fv_src = TEXT.get(fv_rel, "")
body = struct_body(fv_src, "FolderView")
leak = []
if body is None:
    leak.append("找不到 FolderView")
else:
    for vis, name in field_vis(body):
        if vis and vis != "pub(in crate::folder)":
            leak.append(f"{name}: {vis}")
check("FD-06", not leak, f"字段可见性={leak[:6]}")

# ---------- FD-07 session_shell 只经文档门面改会话文档 ----------
# 文档门面方法名由 folder/page/doc.rs 提供；session_shell 里对 doc 的修改只能调这些方法或页面入口。
bad_doc = []
for pat in [
    r"doc\.(?:kind|path0|path1|rules|toolbar_hidden|pending_rebuild|probing|validate_gen)\s*=",
    r"doc\.(?:set_sides_raw|swap_raw|set_side|set_rules|refresh)\s*\(",
    r"self\.run_compare_open\s*\(",
]:
    if re.search(pat, sh_src):
        bad_doc.append(pat)
has_facade = bool(re.search(r"doc\.apply_edit_update\s*\(", sh_src))
check("FD-07", not bad_doc and has_facade, f"直改={bad_doc} 未走文档门面 apply_edit_update")

fails = [r for r in results if not r[1]]
for cid, ok, detail in results:
    print(("PASS " if ok else "FAIL ") + cid + ("  " + detail if detail else ""))
print("-" * 56)
if fails:
    print(f"门面收债判据：FAIL {len(fails)} / {len(results)}（{', '.join(r[0] for r in fails)}）")
    sys.exit(1)
print(f"门面收债判据：全过（{len(results)} 项）")
