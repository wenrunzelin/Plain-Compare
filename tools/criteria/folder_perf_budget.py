#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""文件夹比较页性能预算（J-03）。

## 守什么

四条上限（debug 构建实测后留余量，量的是 `target/debug/plaincompare.exe`）：

| 探针 | 夹具 | 量什么（PC_TRACE） | 上限 |
|---|---|---|---|
| 打开大目录 | 两侧各 10 目录 × 50 文件（500 行/侧） | `scan:dump-rebuild`（扫盘+建树+投影） | 3000 ms |
| 一屏投影/全展开 | 同上，`--diag-expand all`（510 行） | `project:rows`（行集重排【投影】） | 100 ms |
| 刷新/回填重扫 | 同上，`--diag-refresh 1` | `scan:refresh`（重建+回填行集） | 3000 ms |
| 复制 1000 小文件 | 源侧 1000 个文件、目标空 | 进程墙钟 + 落盘文件数 1000 | 60000 ms |
| 100k 行审计 | `pc-core` 单测 `audit_handles_100k_rows_linearly` | 单测内断言（release ≤10ms；debug <5s） | 测试通过 |

口径：
- 打点是 `PC_TRACE=<文件>` 的时间线，字段定义见 `crates/pc-ui/src/foundation/trace.rs`；
  `scan:*` / `project:*` 由 `folder/page/{scan,doc,diag}.rs` 打点；
- 前三条用 `--dump-state` 的同步路径（不渲染帧），量的是纯扫盘/建树/投影成本；
- 复制测整条真实路径（预演→确认（dump 同步）→执行→落盘），所以给的是墙钟上限；
- 100k 行审计的 10ms 硬线在 release 构建的单测里断言（debug 放宽到 5s）。

用法：python tools/criteria/folder_perf_budget.py
"""

import os
import re
import shutil
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", ".."))
EXE = os.path.join(REPO, "target", "debug", "plaincompare.exe")
ROOT = os.path.join(REPO, "target", "folder_perf")

OPEN_MAX_MS = 3000
PROJECT_MAX_MS = 100
REFRESH_MAX_MS = 3000
COPY_MAX_MS = 60000

FAILS = []
PASSES = [0]


def check(name, ok, detail=""):
    print(("PASS " if ok else "FAIL ") + name + (("  " + detail) if detail else ""))
    if ok:
        PASSES[0] += 1
    else:
        FAILS.append(name)


def touch(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)


def build_pair():
    root = os.path.join(ROOT, "pair")
    if os.path.isdir(root):
        shutil.rmtree(root)
    da = os.path.join(root, "da")
    db = os.path.join(root, "db")
    for d in (da, db):
        for i in range(10):
            for j in range(50):
                touch(os.path.join(d, "dir%02d" % i, "f%03d.txt" % j), "same %d %d\n" % (i, j))
    data = os.path.join(root, "data")
    os.makedirs(data, exist_ok=True)
    return root, da, db, data


def build_copy():
    root = os.path.join(ROOT, "copy")
    if os.path.isdir(root):
        shutil.rmtree(root)
    da = os.path.join(root, "da")
    db = os.path.join(root, "db")
    for i in range(1000):
        touch(os.path.join(da, "f%04d.txt" % i), "small %d\n" % i)
    os.makedirs(db, exist_ok=True)
    data = os.path.join(root, "data")
    os.makedirs(data, exist_ok=True)
    return root, da, db, data


TRACE_AT = re.compile(r"\[trace\]\s+([0-9.]+)ms\b")


def parse_events(trace_path):
    """把 trace 行解析成 `(绝对毫秒, 原文)`；异步路径按"起点事件 → 终点事件"算跨度。"""
    ev = []
    if not os.path.exists(trace_path):
        return ev
    with open(trace_path, "r", encoding="utf-8", errors="replace") as f:
        for line in f:
            m = TRACE_AT.search(line)
            if m:
                ev.append((float(m.group(1)), line))
    return ev


def span_ms(ev, start_key, end_key, last=False):
    """起止事件时间差（ms）：`last=True` 取最后一对（刷新/后一次投影）。"""
    pairs = []
    for i, (t0, l0) in enumerate(ev):
        if start_key not in l0:
            continue
        for t1, l1 in ev[i + 1 :]:
            if end_key in l1:
                pairs.append(t1 - t0)
                break
    if not pairs:
        return None
    return pairs[-1] if last else pairs[0]


def run_trace(tag, da, db, data, extra):
    root = os.path.dirname(da)
    trace = os.path.join(root, tag + ".trace")
    dump = os.path.join(root, tag + ".json")
    for p in (trace, dump):
        if os.path.exists(p):
            os.remove(p)
    env = dict(os.environ, PC_DATA_DIR=data, PC_TRACE=trace)
    t0 = time.monotonic()
    cp = subprocess.run(
        [EXE, "--diag-open-pair", da, db] + extra + ["--dump-state", dump],
        env=env, capture_output=True, text=True, timeout=180,
    )
    wall = (time.monotonic() - t0) * 1000.0
    return cp, trace, dump, wall


def main():
    if not os.path.exists(EXE):
        print("找不到 %s（先 cargo build -p pc-app）" % EXE)
        return 2
    os.makedirs(ROOT, exist_ok=True)

    # A/B/C：打开、全展开一屏投影、刷新回填
    # 异步快照口径（真实 UI 异步路径）：打开/刷新/展开都由后台扫描/投影完成，
    # trace 打点是绝对毫秒时间线，按"起点事件 → 终点事件"算跨度（含线程交接）。
    root, da, db, data = build_pair()
    cp, trace, dump, wall = run_trace("open", da, db, data, [])
    ev = parse_events(trace)
    ms = span_ms(ev, "scan:start", "project:done")
    check("A open_rebuild", cp.returncode == 0 and ms is not None and ms <= OPEN_MAX_MS,
          "async open scan+project=%s ms（上限 %d，墙钟 %.0f ms）" % (ms, OPEN_MAX_MS, wall))
    check("A dump_ok", cp.returncode == 0 and os.path.exists(dump))

    cp, trace, dump, wall = run_trace("expand", da, db, data, ["--diag-expand", "all"])
    ev = parse_events(trace)
    ms = span_ms(ev, "project:start", "project:done", last=True)
    check("B project_rows", cp.returncode == 0 and ms is not None and ms <= PROJECT_MAX_MS,
          "async project=%s ms（上限 %d，墙钟 %.0f ms）" % (ms, PROJECT_MAX_MS, wall))

    cp, trace, dump, wall = run_trace("refresh", da, db, data, ["--diag-refresh", "1"])
    ev = parse_events(trace)
    ms = span_ms(ev, "scan:start", "scan:finish", last=True)
    check("C refresh_rebuild", cp.returncode == 0 and ms is not None and ms <= REFRESH_MAX_MS,
          "async refresh scan=%s ms（上限 %d，墙钟 %.0f ms）" % (ms, REFRESH_MAX_MS, wall))

    # D：复制 1000 个小文件（走真实预演→确认→执行→落盘）
    root, da, db, data = build_copy()
    trace = os.path.join(root, "copy.trace")
    dump = os.path.join(root, "copy.json")
    env = dict(os.environ, PC_DATA_DIR=data, PC_TRACE=trace)
    t0 = time.monotonic()
    cp = subprocess.run(
        [EXE, "--diag-open-pair", da, db, "--diag-copy", "left:newer", "--diag-copy-run",
         "--dump-state", dump],
        env=env, capture_output=True, text=True, timeout=180,
    )
    wall = (time.monotonic() - t0) * 1000.0
    copied = len(os.listdir(db))
    src_n = len(os.listdir(da))
    check("D copy_1000", cp.returncode == 0 and copied == 1000 and wall <= COPY_MAX_MS,
          "落盘 %d/%d，墙钟 %.0f ms（上限 %d）" % (copied, src_n, wall, COPY_MAX_MS))

    # E：100k 行树审计（单测内断言；release 硬线 ≤10ms）
    cp = subprocess.run(
        ["cargo", "test", "-p", "pc-core", "--lib", "audit_handles_100k_rows_linearly"],
        cwd=REPO, capture_output=True, text=True, timeout=600,
    )
    ok = cp.returncode == 0 and "1 passed" in cp.stdout
    check("E audit_100k", ok, "pc-core 单测通过（release 下断言 ≤10ms）")

    print("")
    print("结果：%d 通过 / %d 失败" % (PASSES[0], len(FAILS)))
    return 1 if FAILS else 0


if __name__ == "__main__":
    sys.exit(main())
