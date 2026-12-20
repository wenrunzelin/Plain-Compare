#!/usr/bin/env python
# -*- coding: utf-8 -*-
"""会话管理域行为快照（SM 改造期间每步对照用）。

构造固定夹具（历史 saved/auto + 目录会话）并跑四个只读诊断场景：
  home    --dump-state（无参数）→ 主页树/最近/标签空态
  tabs    两条文件夹会话 + 标签右键菜单（--diag-tab-menu 0）
  history 从用户保存第 0 条打开（--diag-history saved:0）
  editor  打开第 0 条用户保存的会话编辑窗（--diag-edit saved:0）

只抽取会话管理域相关字段，夹具绝对路径归一成 <FIX>，写/比对基线 JSON。
用法：
  python tools/criteria/sm_session_snapshot.py --check     # 与基线比对（默认）
  python tools/criteria/sm_session_snapshot.py --write     # 重写基线（仅行为刻意变化时）
  python tools/criteria/sm_session_snapshot.py --show      # 打印本次快照
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
FIX = ROOT / "target" / "sm_fixture"
DATA = FIX / "data"
EXE = ROOT / "target" / "debug" / "plaincompare.exe"
BASELINE = ROOT / "tools" / "criteria" / "sm_session_baseline.json"


def build_fixture():
    if FIX.exists():
        shutil.rmtree(FIX)
    for d in ("data", "da", "db", "da2", "db2", "da3", "db3", "da4", "db4"):
        (FIX / d).mkdir(parents=True, exist_ok=True)
    for d in ("da", "db", "da2", "db2", "da3", "db3", "da4", "db4"):
        (FIX / d / "f.txt").write_text("x\n", encoding="utf-8")
    now = int(time.time())
    day = 86400

    def rec(kind, name, left, right, desc, created, used, hidden=False):
        return {
            "kind": kind,
            "name": name,
            "left": left,
            "right": right,
            "description": desc,
            "created_at": created,
            "last_used_at": used,
            "toolbar_hidden": hidden,
        }

    def p(name):
        return str(FIX / name).replace("\\", "/")

    saved = [
        rec("FOLDER", "SavedToday", p("da"), p("db"), "desc1", now - 100, now - 10),
        rec("TEXT", "SavedYesterday", "a.txt", "b.txt", "", now - 2 * day, now - day),
    ]
    auto = [
        rec("FOLDER", "AutoToday", p("da2"), p("db2"), "", now - 50, now - 20),
        rec("FOLDER", "AutoOld1", p("da3"), p("db3"), "", now - 5 * day, now - 5 * day),
        rec("TEXT", "AutoOld2", "c.txt", "d.txt", "", now - 12 * day, now - 12 * day),
        rec("FOLDER", "AutoYesterday", p("da4"), p("db4"), "", now - day, now - day),
    ]
    state = {"format": 2, "history_saved": saved, "history_auto": auto}
    (DATA / "state.json").write_text(
        json.dumps(state, ensure_ascii=False, indent=1), encoding="utf-8"
    )


def run_scenario(name, args, dump_path):
    dump_path.parent.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ)
    env["PC_DATA_DIR"] = str(DATA)
    cmd = [str(EXE), "--dump-state", str(dump_path), *args]
    proc = subprocess.run(cmd, cwd=str(ROOT), env=env, capture_output=True)
    if proc.returncode != 0:
        raise RuntimeError(
            f"{name} exit {proc.returncode}: {proc.stderr.decode('utf-8', 'replace')[:400]}"
        )
    return json.loads(dump_path.read_text(encoding="utf-8"))


def norm(o):
    """夹具路径归一成 <FIX>；其余保持原值。"""
    s = json.dumps(o, ensure_ascii=False)
    for pat in (
        str(FIX).replace("\\", "\\\\"),
        str(FIX).replace("\\", "/"),
        str(FIX),
        "target/sm_fixture",
        "target\\sm_fixture",
    ):
        s = s.replace(pat, "<FIX>")
    return json.loads(s)


def extract(d):
    view = d.get("view", {})
    cmpv = view.get("compare", {})
    return norm(
        {
            "home": d.get("home"),
            "tree_scroll": view.get("tree"),
            "recent": view.get("recent"),
            "tabs": view.get("tabs"),
            "tab_menu": view.get("tab_menu"),
            "tabs_visible": view.get("tabs_visible"),
            "sessions": view.get("sessions"),
            "page": d.get("page"),
            "menu_page": d.get("menu_page"),
            "edit_open": cmpv.get("edit_open"),
            "edit_kind": cmpv.get("edit_kind"),
            "tree_width": view.get("tree_width"),
        }
    )


def snapshot():
    if not EXE.exists():
        raise SystemExit(f"missing exe: {EXE}（先 cargo build -p pc-app）")
    build_fixture()
    out_dir = ROOT / "target" / "sm_snapshot"
    if out_dir.exists():
        shutil.rmtree(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    scenarios = {
        "home": [],
        "tabs": [
            "--diag-open-pair",
            "target/sm_fixture/da",
            "target/sm_fixture/db",
            "--diag-open-pair",
            "target/sm_fixture/da2",
            "target/sm_fixture/db2",
            "--diag-tab-menu",
            "0",
        ],
        "history": ["--diag-history", "saved:0"],
        "editor": ["--diag-edit", "saved:0"],
    }
    snap = {}
    for name, args in scenarios.items():
        d = run_scenario(name, args, out_dir / f"{name}.json")
        snap[name] = extract(d)
    return snap


def diff(a, b, path=""):
    out = []
    if type(a) is not type(b):
        return [f"{path or '.'}: {a!r} != {b!r}"]
    if isinstance(a, dict):
        for k in sorted(set(a) | set(b)):
            if k not in a:
                out.append(f"{path}.{k}: only in baseline = {b[k]!r}")
            elif k not in b:
                out.append(f"{path}.{k}: only in current = {a[k]!r}")
            else:
                out.extend(diff(a[k], b[k], f"{path}.{k}" if path else k))
    elif isinstance(a, list):
        if len(a) != len(b):
            out.append(f"{path}: len {len(a)} != {len(b)}")
        for i, (x, y) in enumerate(zip(a, b)):
            out.extend(diff(x, y, f"{path}[{i}]"))
    elif a != b:
        out.append(f"{path}: {a!r} != {b!r}")
    return out


def main():
    ap = argparse.ArgumentParser()
    g = ap.add_mutually_exclusive_group()
    g.add_argument("--check", action="store_true", help="与基线比对（默认）")
    g.add_argument("--write", action="store_true", help="重写基线")
    g.add_argument("--show", action="store_true", help="打印本次快照")
    ap.add_argument("--fail-soft", action="store_true", help="带差异也返回 0（用于改造期观察）")
    a = ap.parse_args()
    cur = snapshot()
    if a.show:
        print(json.dumps(cur, ensure_ascii=False, indent=1))
        return 0
    if a.write:
        BASELINE.write_text(
            json.dumps(cur, ensure_ascii=False, indent=1, sort_keys=True) + "\n",
            encoding="utf-8",
        )
        print(f"baseline written: {BASELINE}")
        return 0
    if not BASELINE.exists():
        print(f"missing baseline: {BASELINE}（先 --write）", file=sys.stderr)
        return 2
    base = json.loads(BASELINE.read_text(encoding="utf-8"))
    diffs = diff(cur, base)
    if diffs:
        print(f"snapshot DIFF ({len(diffs)}):")
        for line in diffs[:80]:
            print("  " + line)
        return 0 if a.fail_soft else 1
    print("snapshot OK（4 场景与基线一致）")
    return 0


if __name__ == "__main__":
    sys.exit(main())
