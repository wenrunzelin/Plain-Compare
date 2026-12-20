#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""门面真伪判据（FA-01…FA-05）。

锁的是「模块内部实现对外不可达」：
- 组合模块的门面文件（mod.rs / 单文件模块）里，内部子模块必须私有（`mod x;`），
  不得 `pub(crate) mod x;` / `pub mod x;`（否则任意外部文件可穿透调用内部实现）；
- 除四域根与 crate 根外，全仓不许再出现对外可见的子模块声明；
- 门面之外的任何文件不得引用门面内部子模块的路径（编译期已禁止，本脚本防回归）；
- 登记的门面类型字段必须私有（只经方法调用，外部不能直接摸内部状态）。

Rust 的模块私有性是**编译期**强制：外部文件写 `crate::<域>::<模块>::<内部子模块>`
会直接编译失败。本脚本把这套边界锁进 CI，防止有人改回 `pub(crate) mod`。

用法：python tools/criteria/facade_verify.py
"""
import os
import re
import sys

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
CRATES = ("pc-core", "pc-platform", "pc-ui", "pc-app")

# 四域根与 crate 根是域装配入口，唯一允许声明可见子模块的位置。
DOMAIN_ROOTS = {
    f"crates/{c}/src/{d}/mod.rs"
    for c in ("pc-core", "pc-platform", "pc-ui")
    for d in ("foundation", "app", "folder", "session", "text")
}
CRATE_ROOTS = {f"crates/{c}/src/lib.rs" for c in CRATES}

# pc-ui crate 根的旧路径别名（lib.rs 重导出）——检查穿透时把别名展开成规范模块路径。
ALIASES = {
    "compare": "folder::page",
    "view": "text::view",
}

# 门面类型：字段必须全部私有（只能经门面方法读写）。
# 值是类型定义所在文件的相对路径。
ENCAPSULATED_TYPES = {
    "crates/pc-core/src/text/align/aligner.rs": ["Aligner", "AlignerSnapshot"],
    "crates/pc-platform/src/text/file_manager.rs": ["FileManager"],
    # 任务输入/状态对象字段私有；`PreparedOpen` / `ReloadBatchDone` 是后台回传的结果 DTO，
    # 本来就是给主线程读的返回值，不算门面内部状态。
    "crates/pc-platform/src/text/page_session.rs": [
        "PageSession", "ReloadBatchJob", "SaveJob", "HeartbeatJob",
    ],
    "crates/pc-ui/src/text/view/mod.rs": ["ViewManager"],
    "crates/pc-ui/src/session/catalog/mod.rs": ["SessionCatalog"],
    "crates/pc-ui/src/session/host/mod.rs": ["SessionHost"],
    "crates/pc-ui/src/folder/controller/mod.rs": ["FolderController"],
}

results = []


def check(cid, ok, detail=""):
    results.append((cid, bool(ok), detail))


def rel_rs_files():
    out = []
    for crate in CRATES:
        base = os.path.join(ROOT, "crates", crate, "src")
        if not os.path.isdir(base):
            continue
        for r, ds, fs in os.walk(base):
            ds[:] = [d for d in ds if d != "target"]
            for f in fs:
                if f.endswith(".rs"):
                    p = os.path.join(r, f)
                    out.append((os.path.relpath(p, ROOT).replace("\\", "/"), p))
    return sorted(out)


FILES = rel_rs_files()
TEXT = {rel: open(p, encoding="utf-8", errors="replace").read() for rel, p in FILES}


def strip_line_comments(line):
    # 足够用于模块声明扫描（不处理字符串内 `//` 的极端情况）
    i = line.find("//")
    return line[:i] if i >= 0 else line


# ---------- FA-01 子模块可见性：除域根外只许私有 `mod x;` ----------
decl_re = re.compile(r"^\s*(pub(?:\s*\(([^)]*)\))?\s+)?mod\s+([a-z_][a-z0-9_]*)\s*;")
leaked = []
all_mods = {}  # rel -> {child_name: visible}
for rel, s in TEXT.items():
    children = {}
    for raw in s.split("\n"):
        line = strip_line_comments(raw)
        m = decl_re.match(line)
        if not m:
            continue
        vis = m.group(1) or ""
        child = m.group(3)
        if rel == f"crates/pc-app/src/main.rs":
            continue
        if rel in DOMAIN_ROOTS or rel in CRATE_ROOTS:
            children[child] = vis.strip()
            continue
        if vis.strip():
            leaked.append(f"{rel}: {raw.strip()}")
        children[child] = vis.strip()
    all_mods[rel] = children
check("FA-01", not leaked, f"可见内部子模块={leaked[:6]}")

# ---------- FA-02 门面外不得引用内部子模块路径 ----------
# 先把每个组合模块（有内部子模块的 mod.rs / 单文件模块）的规范路径与其私有子模块名列出。
# 规范路径：相对于 src 的模块路径（不含 `.rs` / `mod.rs` / `/mod`）。
def module_prefix(rel):
    for c in CRATES:
        pre = f"crates/{c}/src/"
        if rel.startswith(pre):
            rest = rel[len(pre):-3]  # strip .rs
            if rest.endswith("/mod"):
                rest = rest[:-4]
            return rest.replace("/", "::")
    return None


# 只对「有子模块的组合模块」检查：其子模块对外私有（FA-01 已保证），外部文件不得出现路径。
deep_refs = []
for owner, children in all_mods.items():
    if owner in DOMAIN_ROOTS or owner in CRATE_ROOTS:
        continue
    if not children:
        continue
    prefix = module_prefix(owner)
    if not prefix:
        continue
    # owner 的目录（判断哪些文件属于门面内部）
    if owner.endswith("/mod.rs"):
        inside = owner.rsplit("/", 1)[0] + "/"
    else:
        inside = owner[:-3] + "/"
    pats = []
    for child in children:
        # 规范路径：crate::folder::ops::align_ops / pc_core::text::align::inline / pc_platform::...
        seg = prefix.replace("::", r"::")
        for root in ("crate", "pc_core", "pc_platform", "pc_ui"):
            pats.append(re.compile(rf"\b{root}::{seg}::{re.escape(child)}\b"))
        # 旧根别名（仅 pc-ui）
        base = prefix.split("::")[-1]
        for alias, target in ALIASES.items():
            if target == prefix:
                for root in ("crate",):
                    pats.append(re.compile(rf"\b{root}::{re.escape(alias)}::{re.escape(child)}\b"))
                break
    if not pats:
        continue
    for rel, s in TEXT.items():
        if rel.startswith(inside):
            continue
        # 只看代码行（去掉整行注释）
        code = "\n".join(strip_line_comments(l) for l in s.split("\n"))
        for pat in pats:
            m = pat.search(code)
            if m:
                deep_refs.append(f"{rel}: {m.group(0)}")
check("FA-02", not deep_refs, f"穿透引用={deep_refs[:8]}")

# ---------- FA-03 登记的门面类型字段必须私有 ----------
def struct_body(src, name):
    m = re.search(rf"\b(?:pub(?:\([^)]*\))?\s+)?struct\s+{re.escape(name)}\b[^{{;]*\{{", src)
    if not m:
        return None
    i = m.end()
    depth = 1
    start = i
    while i < len(src) and depth > 0:
        ch = src[i]
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
        i += 1
    return src[start : i - 1]


exposed_fields = []
field_re = re.compile(r"^\s*pub(?:\s*\([^)]*\))?\s+[A-Za-z_][A-Za-z0-9_]*\s*:")
field_re2 = re.compile(r"^\s*pub(?:\s*\([^)]*\))?\s+\w+\s*:")
for rel, names in ENCAPSULATED_TYPES.items():
    src = TEXT.get(rel, "")
    for name in names:
        body = struct_body(src, name)
        if body is None:
            exposed_fields.append(f"{rel}: 找不到 struct {name}")
            continue
        for line in body.split("\n"):
            code = strip_line_comments(line)
            if field_re2.match(code):
                exposed_fields.append(f"{rel}::{name}: {code.strip()}")
check("FA-03", not exposed_fields, f"外露字段={exposed_fields[:8]}")

# ---------- FA-04 门面列表存在且内部子模块全私有（复合门面登记） ----------
FACADES = [
    ("crates/pc-core/src/text/align/mod.rs", ["aligner", "inline", "recompare", "script", "split_plan"]),
    ("crates/pc-core/src/text/model/mod.rs", ["dirty_rows", "row_table", "staging", "undo_log", "view_data", "view_scroll"]),
    ("crates/pc-core/src/folder/compare/mod.rs", ["entry", "judge", "pair", "scan", "tree", "verify_cache"]),
    ("crates/pc-core/src/folder/fileops/mod.rs", ["backup", "copy", "paths", "report", "types", "testfs"]),
    ("crates/pc-platform/src/text/format/mod.rs", ["replay", "text"]),
    ("crates/pc-ui/src/folder/ops/mod.rs", [
        "align_dialog", "align_ops", "align_txn", "clip", "copy_dialog", "copy_ops", "copy_txn",
        "dialog_run", "exact_dialog", "exact_report", "exact_txn", "intent", "preview", "progress",
        "slot", "windows",
    ]),
    ("crates/pc-ui/src/folder/view/mod.rs", ["batch", "nav", "rows", "target"]),
    ("crates/pc-ui/src/folder/ctx_menu/mod.rs", ["render", "model"]),
    ("crates/pc-ui/src/folder/page.rs", ["find_ui", "key_input", "scan", "project", "refresh", "validate", "diag", "drag_select", "doc", "rows"]),
    ("crates/pc-ui/src/session/controller/mod.rs", ["flows"]),
    ("crates/pc-ui/src/session/home/mod.rs", ["dump", "shortcuts", "view"]),
    ("crates/pc-ui/src/session/ops/mod.rs", ["editor"]),
    ("crates/pc-ui/src/text/view/mod.rs", ["edit", "find", "inspect", "nav", "page", "refresh", "shortcuts", "window", "gpui", "history", "caret", "ctx"]),
    ("crates/pc-ui/src/text/view/gpui/mod.rs", ["ime", "render", "text"]),
    ("crates/pc-ui/src/foundation/input/mod.rs", ["render"]),
    ("crates/pc-ui/src/app/options_window/mod.rs", ["render", "theme_page", "widgets"]),
]
bad_facades = []
for rel, expected in FACADES:
    if rel not in TEXT:
        bad_facades.append(f"{rel} 不存在")
        continue
    children = all_mods.get(rel, {})
    for name in expected:
        if name not in children:
            bad_facades.append(f"{rel} 缺子模块 {name}")
        elif children[name]:
            bad_facades.append(f"{rel} 子模块 {name} 可见（{children[name]}）")
check("FA-04", not bad_facades, f"{bad_facades[:8]}")

# ---------- FA-05 门面必须经统一导出暴露能力（至少一条 `pub use`/`pub(crate) use` 或自身类型） ----------
# 防「空门面」：组合模块门面文件不能只声明 mod 而没有任何对外能力导出。
empty = []
for rel, expected in FACADES:
    s = TEXT.get(rel, "")
    if not re.search(r"\bpub(?:\(crate\))?\s+use\b", s) and not re.search(r"\bpub(?:\(crate\))?\s+(?:struct|enum|fn|trait)\b", s):
        empty.append(rel)
check("FA-05", not empty, f"无对外能力的门面={empty}")

fails = [r for r in results if not r[1]]
for cid, ok, detail in results:
    print(("PASS " if ok else "FAIL ") + cid + ("  " + detail if detail else ""))
print("-" * 56)
if fails:
    print(f"门面判据：FAIL {len(fails)} / {len(results)}（{', '.join(r[0] for r in fails)}）")
    sys.exit(1)
print(f"门面判据：全过（{len(results)} 项）")
