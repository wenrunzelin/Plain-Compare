#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""基座域（foundation）边界与迁移判据（F-01…F-17）。

锁在 `docs/基座域/验收与判据.md` §3。改动任何一项检查、数量、白名单都要先报搭档并改文档。
用法：
    python tools/criteria/foundation_verify.py
    python tools/criteria/foundation_verify.py --skip-test-count   # 跳过 F-16 的全量 cargo test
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


def rs_files(base_rel):
    base = os.path.join(ROOT, base_rel)
    out = []
    if not os.path.isdir(base):
        return out
    for r, ds, fs in os.walk(base):
        ds[:] = [d for d in ds if d != "target"]
        for f in fs:
            if f.endswith(".rs"):
                out.append(os.path.join(r, f))
    return sorted(out)


results = []


def check(cid, ok, detail=""):
    results.append((cid, bool(ok), detail))


# ---------- F-01 目录 ----------
missing = []
for crate in ("pc-core", "pc-platform", "pc-ui"):
    if not os.path.isdir(os.path.join(ROOT, "crates", crate, "src", "foundation")):
        missing.append(f"{crate}: foundation 不存在")
    if os.path.isdir(os.path.join(ROOT, "crates", crate, "src", "common")):
        missing.append(f"{crate}: src/common 仍存在")
check("F-01", not missing, "; ".join(missing) or "foundation 三处齐、common 三处无")

# ---------- F-02 旧路径清零 ----------
bad = []
for crate in ("pc-core", "pc-platform", "pc-ui", "pc-app"):
    for f in rs_files(f"crates/{crate}/src"):
        s = open(f, encoding="utf-8", errors="replace").read()
        for pat in ("mod common;", "crate::common::", "pc_core::common::", "pc_platform::common::", "pc_ui::common::"):
            if pat in s:
                bad.append(f"{os.path.relpath(f, ROOT)}:{pat}")
check("F-02", not bad, "; ".join(bad[:5]) or "无旧 common 路径")

# ---------- F-03 平台 session 域只剩 session_log ----------
sess_dir = os.path.join(ROOT, "crates", "pc-platform", "src", "session")
files = sorted(os.listdir(sess_dir)) if os.path.isdir(sess_dir) else []
mod = read("crates/pc-platform/src/session/mod.rs")
ok = files == ["mod.rs", "session_log.rs"] and "pub mod session;" not in mod and "pub use session::*" not in mod
check("F-03", ok, f"files={files}")

# ---------- F-04 PageSession 新路径 ----------
bad = []
for crate in ("pc-platform", "pc-ui", "pc-app"):
    for f in rs_files(f"crates/{crate}/src"):
        if "pc_platform::session::" in open(f, encoding="utf-8", errors="replace").read():
            bad.append(os.path.relpath(f, ROOT))
for f in rs_files("crates/pc-platform/tests"):
    if "pc_platform::session::" in open(f, encoding="utf-8", errors="replace").read():
        bad.append(os.path.relpath(f, ROOT))
ps = read("crates/pc-platform/src/text/page_session.rs")
ok = (
    not bad
    and "pub struct PageSession" in ps
    and "pub mod page_session;" in read("crates/pc-platform/src/text/mod.rs")
    and "pub use text::page_session;" in read("crates/pc-platform/src/lib.rs")
)
check("F-04", ok, f"残留={bad[:4]} page_session={bool(ps)}")

# ---------- F-05 / F-06 第一站在基座、第二站各回本域 ----------
found = read("crates/pc-ui/src/foundation/shortcuts.rs")
home_sc = read("crates/pc-ui/src/session/home/shortcuts.rs")
folder_sc = read("crates/pc-ui/src/folder/shortcuts.rs")
text_sc = read("crates/pc-ui/src/text/view/shortcuts.rs")
hits = []
for crate in ("pc-core", "pc-platform", "pc-ui"):
    for f in rs_files(f"crates/{crate}/src"):
        s = open(f, encoding="utf-8", errors="replace").read()
        if "struct PageShortcuts" in s or "PageShortcuts::new" in s:
            hits.append(os.path.relpath(f, ROOT))
ok = (
    not hits
    and "pub(crate) struct AppShortcutManager" in found
    and "pub(crate) trait PageShortcutReceiver" in found
    and "struct PageShortcuts" not in found
    and ("struct HomeShortcuts" in home_sc and "impl PageShortcutReceiver<CommandId, CommandRow> for HomeShortcuts" in home_sc and "MenuPage::Home" in home_sc)
    and ("struct FolderShortcuts" in folder_sc and "impl PageShortcutReceiver<CommandId, CommandRow> for FolderShortcuts" in folder_sc and "MenuPage::FolderCompare" in folder_sc)
    and ("struct TextShortcuts" in text_sc and "impl PageShortcutReceiver<CommandId, CommandRow> for TextShortcuts" in text_sc and "MenuPage::TextCompare" in text_sc)
)
check("F-05", ok, f"PageShortcuts残留={hits[:4]} 域管理器齐")

need = [
    ("crates/pc-ui/src/session/controller/mod.rs", "HomeShortcuts::default()"),
    ("crates/pc-ui/src/folder/controller/mod.rs", "FolderShortcuts::default()"),
    ("crates/pc-ui/src/text/view/page.rs", "TextShortcuts::default()"),
    ("crates/pc-ui/src/session/home/shortcuts.rs", "home_page_registry_holds_only_home_page_shortcuts"),
    ("crates/pc-ui/src/folder/shortcuts.rs", "folder_page_registry_holds_only_folder_page_shortcuts"),
    ("crates/pc-ui/src/text/view/shortcuts.rs", "text_page_registry_holds_only_text_page_shortcuts"),
]
miss = [f for f, token in need if token not in read(f)]
check("F-06", not miss, f"缺接线/测试={miss}")

# ---------- F-07 时间格式：hms 在基座，归档文件名戳在会话流程 ----------
bad = []
for crate in ("pc-core", "pc-platform", "pc-ui", "pc-app"):
    for f in rs_files(f"crates/{crate}/src"):
        rel = os.path.relpath(f, ROOT).replace("\\", "/")
        s = open(f, encoding="utf-8", errors="replace").read()
        if rel != "crates/pc-platform/src/foundation/clock.rs" and "{:02}:{:02}:{:02}" in s:
            bad.append(rel + ":hms")
        if rel != "crates/pc-ui/src/session/controller/flows.rs" and "{:04}{:02}{:02}-{:02}{:02}{:02}" in s:
            bad.append(rel + ":stamp")
clk = read("crates/pc-platform/src/foundation/clock.rs")
flows = read("crates/pc-ui/src/session/controller/flows.rs")
ok = (
    not bad
    and "pub fn hms" in clk
    and "filename_stamp" not in clk
    and "{:04}{:02}{:02}-{:02}{:02}{:02}" in flows
)
check("F-07", ok, f"越界格式={bad[:4]}")

# ---------- F-08 交接传输归会话流程、基座只留通用进程原语 ----------
sp = read("crates/pc-platform/src/foundation/spawn.rs")
flows = read("crates/pc-ui/src/session/controller/flows.rs")
ok = (
    "pub fn spawn_self" in sp
    and "handoff_launch" not in sp
    and "HANDOFF_FLAG" not in sp
    and "--open-session" not in sp
    and "fn handoff_launch" in flows
    and "const HANDOFF_FLAG" in flows
    and "--open-session" in flows
    and "spawn_self(" in flows
    and "atomic_write(" in flows
)
check("F-08", ok, "基座 spawn 仅通用原语；handoff 流程在会话 flows")

# ---------- F-09 剪贴板引用 ----------
bad = [os.path.relpath(f, ROOT) for f in rs_files("crates/pc-ui/src/session") if ".clip" in open(f, encoding="utf-8", errors="replace").read()]
doc = read("crates/pc-ui/src/folder/page/doc.rs")
ok = not bad and "clip.release()" in doc and "fn release_clip_ref" in doc and "session_teardown(shell, cx)" in flows and "release_clip_ref(shell)" in flows
check("F-09", ok, f"会话域={bad[:4]}")

# ---------- F-10 工具脚本路径 ----------
bad = []
for rel in ["scripts/check_layers.sh", "tools/check_ui_rules.py"]:
    if "src/common" in read(rel) or "common/config" in read(rel):
        bad.append(rel)
for f in sorted(os.listdir(os.path.join(ROOT, "tools", "criteria"))):
    if not f.endswith(".py") or f == "foundation_verify.py":
        continue
    p = os.path.join(ROOT, "tools", "criteria", f)
    s = open(p, encoding="utf-8", errors="replace").read()
    if "src/common" in s or '"common/' in s or "common/config" in s:
        bad.append("tools/criteria/" + f)
check("F-10", not bad, f"残留={bad[:5]}")

# ---------- F-11 文档 ----------
# 内部源码仓库要求 docs/基座域/ 六份文档齐全；公开镜像（只带运行代码/CONVENTIONS）不含内部文档，跳过。
if os.path.isdir(os.path.join(ROOT, "docs", "基座域")):
    docs = ["README.md", "架构-基座域.md", "迁移清单.md", "任务清单-落地.md", "验收与判据.md", "已完成任务清单.md"]
    miss = [d for d in docs if not os.path.exists(os.path.join(ROOT, "docs", "基座域", d))]
    readme = read("docs/基座域/README.md")
    check("F-11", not miss and "锁定" in readme, f"缺={miss}")
else:
    check("F-11", True, "公开镜像不含内部 docs/基座域，跳过")

# ---------- F-12 基座边界：白名单 + 业务类型/关键字引用棘轮 ----------
# 文件级白名单：这些文件是已登记存量债（产品专有命令表/配置/选项/壳胶水/页面），清理另立后续轮。
# 白名单自带「业务引用计数」基线：计数只许降不许升；白名单外文件任何业务引用即失败。
ALLOW = {}
# 新增 app 域后：foundation 不得引用 crate::app（产品规格/主壳），也不得引用业务域。
RE_FORBIDDEN = re.compile(
    r"(?:\b(?:crate|pc_core|pc_platform|pc_ui)::(?:folder|session|text|compare|text_rules|session_store|app)\b"
    r"|\b(?:CompareDoc|SessionDraft|PathProblem|FolderController|FolderView|FolderTree|FolderChrome|"
    r"FolderClipSlot|TextPage|TextState|TextMenuFlags|TextShellState|TextShortcuts|FolderShortcuts|"
    r"HomeShortcuts|SessionCatalog|SessionHost|SessionOps|SessionIntent|SessionChrome|HomeView|"
    r"SessionTable|SessionStore|SessionRecord|SessionRules|TextRules|SavedSession|DiffSettings|"
    r"TextSettings|OpLog|Handoff|ReloadReason|ReloadNote|SaveErr|ViewFilter|Aligner|FileManager|"
    r"PageSession|TreeOutcome)\b)"
)
viol = []
for crate in ("pc-core", "pc-platform", "pc-ui"):
    for f in rs_files(f"crates/{crate}/src/foundation"):
        rel = os.path.relpath(f, ROOT).replace("\\", "/")
        n = 0
        for line in open(f, encoding="utf-8", errors="replace"):
            code = line.split("//")[0]
            n += len(RE_FORBIDDEN.findall(code))
        base = ALLOW.get(rel)
        if base is None:
            if n > 0:
                viol.append(f"{rel}: 白名单外引用 {n}")
        elif n > base:
            viol.append(f"{rel}: {n} > 基线 {base}")
check("F-12", not viol, f"违规={viol[:6]}")

# ---------- F-13 UI 规则通过 ----------
p = subprocess.run(
    [sys.executable, os.path.join(ROOT, "tools", "check_ui_rules.py")],
    cwd=ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace",
)
check("F-13", p.returncode == 0 and "结果：通过" in p.stdout, (p.stdout or p.stderr).strip().splitlines()[-1] if (p.stdout or p.stderr).strip() else "no output")

# ---------- F-14 lib.rs 模块声明 ----------
bad = []
for crate in ("pc-core", "pc-platform", "pc-ui"):
    lib = read(f"crates/{crate}/src/lib.rs")
    if "mod foundation;" not in lib or "mod common;" in lib:
        bad.append(crate)
check("F-14", not bad, f"lib.rs 问题={bad}")

# ---------- F-15 会话域无放水标记 + 旧文件已删 ----------
sess_texts = "".join(open(f, encoding="utf-8", errors="replace").read() for f in rs_files("crates/pc-ui/src/session"))
gone = ["crates/pc-platform/src/session/session.rs"]
ok = "allow(dead_code)" not in sess_texts and all(not os.path.exists(os.path.join(ROOT, g)) for g in gone)
check("F-15", ok, "会话域无 allow(dead_code) 且旧平台 session 文件已删")

# ---------- F-16 测试数不减少 ----------
if "--skip-test-count" in sys.argv:
    check("F-16", True, "skipped")
else:
    p = subprocess.run(
        ["cargo", "test", "--workspace"],
        cwd=ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    passed = sum(int(m) for m in re.findall(r"test result: ok\. (\d+) passed", p.stdout))
    failed = sum(int(m) for m in re.findall(r"(\d+) failed", p.stdout))
    check("F-16", p.returncode == 0 and failed == 0 and passed >= 1435, f"passed={passed} failed={failed} rc={p.returncode}")

# ---------- F-17 门面判据（内部实现编译期不可达） ----------
p = subprocess.run(
    [sys.executable, os.path.join(ROOT, "tools", "criteria", "facade_verify.py")],
    cwd=ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace",
)
check("F-17", p.returncode == 0 and "门面判据：全过" in p.stdout, (p.stdout or p.stderr).strip().splitlines()[-1] if (p.stdout or p.stderr).strip() else "no output")

fails = [r for r in results if not r[1]]
for cid, ok, detail in results:
    print(("PASS " if ok else "FAIL ") + cid + "  " + detail)
print("-" * 56)
if fails:
    print(f"基座域判据：FAIL {len(fails)} / {len(results)}（{', '.join(r[0] for r in fails)}）")
    sys.exit(1)
print(f"基座域判据：全过（{len(results)} 项）")
