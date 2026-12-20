#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""s195 文本比较页性能/内存预算（F2-9）。

## 守什么

三条上限（先在 32 GB / i5-12400F 上实测，再留余量定死）：

| 探针 | 夹具 | 量什么 | 上限 |
|---|---|---|---|
| 打开 128 MB | 两侧各约 128 MB（约 330 万对齐行） | `text:open` trace（读盘+解码+切行+整篇对齐+视图刷新） | 6000 ms |
| 一屏铺行 | 4000 行 × ~130 字符（含差异、折行） | `text.render` trace（一屏正文渲染） | 30 ms |
| 保存 1000 脏行 | 两侧各 20000 行（1.88 MB）均匀置脏 1000 行 | `text:save` trace（提交+整篇编码写盘+重建对齐） | 1000 ms |

数字口径：
- 量的是 **debug 构建 + 严格自检默认开启** 的 `target/debug/plaincompare.exe`，
  比 release 保守；上限给的是"退化报警线"，不是"跑分排名"。
- 打开探针是两侧同时进内存的总耗时（文本比较页永远成对打开）。
- 一屏铺行取窗口首帧的 `text.render`（视口 40 行，`text.render rows=40`）。
- 1000 脏行夹具用 `--diag-text-dirty 1000` 批量造现场：只测保存本身，
  不把逐行编辑/重算的造现场时间算进去；要求保存后脏标记消失、磁盘内容确实改了。

## 用法

    python tools/criteria/s195_perf_budget.py
"""

import json
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", ".."))
EXE = os.path.join(REPO, "target", "debug", "plaincompare.exe")
ROOT = os.path.join(REPO, "target", "perf_budget")

# ---- 三条上限（ms）：2026-12-17 实测 1679 / 3.5 / 241，留约 3.5–8 倍余量 ----
OPEN_128MB_MAX_MS = 6000
RENDER_SCREEN_MAX_MS = 30
SAVE_1000_DIRTY_MAX_MS = 1000

FAILS = []
PASSES = [0]


def check(name, ok, detail=""):
    print(("PASS " if ok else "FAIL ") + name + (("  " + detail) if detail else ""))
    if ok:
        PASSES[0] += 1
    else:
        FAILS.append(name)


def write_lines(path, lines):
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines) + "\n")


def ensure_open_fixture():
    """两侧各约 128 MiB；内容相同、行唯一（对齐走满锚点，贴近正常大文本）。"""
    a = os.path.join(ROOT, "open128_a.txt")
    b = os.path.join(ROOT, "open128_b.txt")
    target = 128 * 1024 * 1024
    line_tpl = "line %08d abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ\n"
    n = max(1, target // len(line_tpl))
    if (
        os.path.exists(a)
        and os.path.exists(b)
        and os.path.getsize(a) >= target
        and os.path.getsize(b) >= target
    ):
        return a, b, n
    with open(a, "wb") as fa, open(b, "wb") as fb:
        buf = []
        for i in range(n):
            buf.append((line_tpl % i).encode("ascii"))
            if len(buf) >= 4096:
                chunk = b"".join(buf)
                fa.write(chunk)
                fb.write(chunk)
                buf = []
        if buf:
            chunk = b"".join(buf)
            fa.write(chunk)
            fb.write(chunk)
    return a, b, n


def run(tag, args, timeout=300):
    trace = os.path.join(ROOT, tag + ".trace")
    if os.path.exists(trace):
        os.remove(trace)
    dump = os.path.join(ROOT, tag + ".json")
    if os.path.exists(dump):
        os.remove(dump)
    env = os.environ.copy()
    env["PC_TRACE"] = trace
    env["PC_DATA_DIR"] = os.path.join(ROOT, "data_" + tag)
    r = subprocess.run(
        [EXE] + args + ["--dump-state", dump],
        capture_output=True,
        text=True,
        timeout=timeout,
        env=env,
    )
    marks = []
    if os.path.exists(trace):
        with open(trace, encoding="utf-8", errors="replace") as f:
            for line in f:
                for key in ("text:open", "text.render", "text:save"):
                    if key in line:
                        marks.append(line.strip())
    return r, marks, dump


def parse_ms(marks, key, index=0):
    """从 trace 行取 `+ N.Nms  <key>...` 的毫秒数。"""
    hits = [m for m in marks if key in m]
    if len(hits) <= index:
        return None
    try:
        part = hits[index].split("ms", 1)[0]
        return float(part.rsplit("+", 1)[1].strip())
    except Exception:
        return None


def main():
    if not os.path.exists(EXE):
        print("找不到 %s（先 cargo build）" % EXE)
        return 2
    os.makedirs(ROOT, exist_ok=True)

    # ---------------------------------------------------------------- A 打开 128 MB
    a, b, n_lines = ensure_open_fixture()
    r, marks, dump = run(
        "open128", ["--diag-text-pair", a, b]
    )
    open_ms = parse_ms(marks, "text:open")
    ok_dump = False
    total_lines = 0
    if os.path.exists(dump):
        with open(dump, encoding="utf-8") as f:
            t = (json.load(f).get("view") or {}).get("text") or {}
        try:
            l0 = int(t["side0"]["lines"])
            l1 = int(t["side1"]["lines"])
            total_lines = l0 + l1
            ok_dump = l0 >= n_lines and l1 >= n_lines
        except Exception:
            ok_dump = False
    check("A1 128 MB 对打开成功且行数跟文件一致", r.returncode == 0 and ok_dump,
          "rc=%s lines=%s expect>=%s" % (r.returncode, total_lines, 2 * n_lines))
    check("A2 open 耗时在上限内", open_ms is not None and open_ms <= OPEN_128MB_MAX_MS,
          "text:open=%s ms（上限 %s ms）" % (open_ms, OPEN_128MB_MAX_MS))

    # ---------------------------------------------------------------- B 一屏铺行
    L, R = [], []
    for i in range(2000):
        s = (
            "line %05d abcdefghijklmnopqrstuvwxyz0123456789"
            "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 extra padding %d" % (i, i % 97)
        )
        L.append(s)
        R.append(s + "_changed" if i % 10 == 0 else s)
    ra = os.path.join(ROOT, "render_a.txt")
    rb = os.path.join(ROOT, "render_b.txt")
    write_lines(ra, L)
    write_lines(rb, R)
    r, marks, dump = run(
        "render", ["--diag-text-pair", ra, rb, "--diag-paint", "2"]
    )
    # 异步快照下真实窗口会画多帧（先空窗再出内容）：取**最大值**，别让空首帧 0.0ms 冒充铺行成本。
    render_hits = [parse_ms(marks, "text.render", i) for i in range(len(marks))]
    render_hits = [x for x in render_hits if x is not None]
    render_ms = max(render_hits) if render_hits else None
    check("B1 一屏铺行渲染成功", r.returncode == 0 and render_ms is not None, "rc=%s" % r.returncode)
    check("B2 一屏铺行耗时在上限内", render_ms is not None and render_ms <= RENDER_SCREEN_MAX_MS,
          "text.render=%s ms（上限 %s ms）" % (render_ms, RENDER_SCREEN_MAX_MS))

    # ---------------------------------------------------------------- C 保存 1000 脏行
    S = ["row %05d abcdefghijklmnopqrstuvwxyz0123456789" % i for i in range(20000)]
    sa = os.path.join(ROOT, "save_a.txt")
    sb = os.path.join(ROOT, "save_b.txt")
    write_lines(sa, S)
    write_lines(sb, S)
    r, marks, dump = run(
        "save1000",
        [
            "--diag-text-pair",
            sa,
            sb,
            "--diag-text-dirty",
            "1000",
            "--diag-text-save",
            "0",
        ],
    )
    save_ms = parse_ms(marks, "text:save")
    dirty_after = None
    rows_after = None
    if os.path.exists(dump):
        with open(dump, encoding="utf-8") as f:
            t = (json.load(f).get("view") or {}).get("text") or {}
        dirty_after = (t.get("dirty0"), t.get("dirty1"))
        rows_after = t.get("text_rows")
    head = ""
    if os.path.exists(sa):
        with open(sa, encoding="utf-8") as f:
            head = f.readline().strip()
    check(
        "C1 1000 脏行保存成功且落盘/清脏",
        r.returncode == 0
        and dirty_after == (False, False)
        and rows_after == 20000
        and head.startswith("dirty row 0"),
        "rc=%s dirty=%s rows=%s head=%r" % (r.returncode, dirty_after, rows_after, head),
    )
    check("C2 保存 1000 脏行耗时在上限内", save_ms is not None and save_ms <= SAVE_1000_DIRTY_MAX_MS,
          "text:save=%s ms（上限 %s ms）" % (save_ms, SAVE_1000_DIRTY_MAX_MS))

    print()
    if FAILS:
        print("s195: %d 通过, %d 失败 -> %s" % (PASSES[0], len(FAILS), ", ".join(FAILS)))
        return 1
    print("s195: %d 项全过（打开 128MB=%s ms / 一屏=%s ms / 保存 1000 脏行=%s ms）" % (
        PASSES[0], open_ms, render_ms, save_ms))
    return 0


if __name__ == "__main__":
    sys.exit(main())
