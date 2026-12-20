#!/usr/bin/env python
# -*- coding: utf-8 -*-
"""会话管理域验收补充判据（SM-08）。

覆盖层检之外的检查（`scripts/check_layers.sh` 已管分层与 Shell 字段）：
  A. 会话旧字段引用清零：除 `session/host/mod.rs` 外无 `.sessions`/`.docs` 访问；
  B. 会话域系统文件选择全异步：每个 `pick_file/pick_folder` 都在
     `background_executor().spawn` 的后台闭包里，且入口有 `picker_busy` 防连点；
  C. 控制器纯装配无 gpui（`controller/mod.rs`）；
  D. 五模块独立单测存在（库/宿主/操作/视图/控制器），可脱离 Shell 单测；
  E. 无中间事件回调接口（双保险）。

用法：python tools/criteria/sm_session_verify.py
退出码 0 = 全过，1 = 有失败。
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "crates" / "pc-ui" / "src"
SESSION = SRC / "session"

fails = []


def rel(p: Path) -> str:
    return str(p.relative_to(ROOT)).replace("\\", "/")


def code_lines(p: Path):
    """返回 [(行号, 行)]，跳过整行注释。"""
    out = []
    for i, line in enumerate(p.read_text(encoding="utf-8").splitlines(), 1):
        if line.lstrip().startswith("//"):
            continue
        out.append((i, line))
    return out


# ---------- A. 旧 Shell 会话字段不外泄 ----------
for p in sorted(SESSION.rglob("*.rs")):
    if p == SESSION / "host" / "mod.rs":
        continue
    for i, line in code_lines(p):
        if re.search(r"\b(?:self|shell)\.(?:sessions|docs|store)\b", line):
            fails.append(f"A {rel(p)}:{i} 直接访问旧 Shell 会话字段: {line.strip()}")

# ---------- B. 系统文件/文件夹选择全异步 ----------
PICK = re.compile(r"pc_platform::picker::pick_(?:file|folder)\s*\(")
pick_seen = 0
for p in [SESSION / "ops" / "editor" / "mod.rs", SESSION / "ops" / "editor" / "filter.rs"]:
    lines = p.read_text(encoding="utf-8").splitlines()
    for i, line in enumerate(lines):
        if PICK.search(line):
            pick_seen += 1
            window = "\n".join(lines[max(0, i - 10) : i + 1])
            if "background_executor" not in window or ".spawn(" not in window:
                fails.append(f"B {rel(p)}:{i + 1} 疑似同步弹系统选择框")
    text = "\n".join(lines)
    if "picker_busy" not in text:
        fails.append(f"B {rel(p)} 缺少 picker_busy 防连点")
if pick_seen == 0:
    fails.append("B 未找到任何 pick_* 调用（判据可能失效）")

# ---------- C. 控制器 mod 不依赖 gpui ----------
ctrl = SESSION / "controller" / "mod.rs"
for i, line in code_lines(ctrl):
    if re.search(r"\bgpui\b", line):
        fails.append(f"C {rel(ctrl)}:{i} 控制器装配层引用 gpui: {line.strip()}")

# ---------- D. 五模块独立单测存在 ----------
need = {
    "会话库": SESSION / "catalog" / "mod.rs",
    "会话宿主": SESSION / "host" / "mod.rs",
    "会话操作": SESSION / "ops" / "mod.rs",
    "主页视图": SESSION / "home" / "view.rs",
    "会话控制器": SESSION / "controller" / "mod.rs",
}
for name, p in need.items():
    text = p.read_text(encoding="utf-8")
    n = len(re.findall(r"#\[test\]", text))
    if n == 0:
        fails.append(f"D {name} 缺少独立单测（{rel(p)}）")

# ---------- E. 无中间事件回调接口 ----------
CB = re.compile(r"RuntimeEvent|on_session_report|on_open_result|on_runtime_event")
for p in sorted(SRC.rglob("*.rs")):
    for i, line in code_lines(p):
        if CB.search(line):
            fails.append(f"E {rel(p)}:{i} 出现中间事件回调接口: {line.strip()}")

if fails:
    print(f"会话管理域补充判据：{len(fails)} 项失败")
    for f in fails:
        print("  ✗", f)
    sys.exit(1)

print("会话管理域补充判据：全过（A 旧字段清零 / B 异步浏览 / C 控制器无 gpui / D 五模块单测 / E 无中间回调）")
