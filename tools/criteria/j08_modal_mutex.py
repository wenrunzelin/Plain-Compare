#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""J-08 操作模态互斥组（F-2 / P-04）。

守什么：
1. 三个操作框（复制 / 粘贴删除 / 精确比较）同一时刻只能开一个；
2. 被拒方只留一行繁忙日志，不叠窗、不建第二个句柄、不改盘；
3. 没有任何框时三个入口各自都开得起来（闸门不是粘住的）；
4. 关闭后能开另一框、`Drop` 关窗取消在途、exact 期间写槽仍空，由单测锁定
   （`ops/copy_txn.rs`/`align_txn.rs` 的 `dismiss_*`、`ops/slot.rs` 的只读测试）。

走真实入口：`--diag-copy`（预演后停在确认框）/ `--diag-align delete`（停在确认框）
/ `--diag-ctx 0:left:exact`（开精确比较窗，不勾档），一次启动里按实际顺序排队。

用法：python tools/criteria/j08_modal_mutex.py
"""

import json
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", ".."))
EXE = os.path.join(REPO, "target", "debug", "plaincompare.exe")
ROOT = os.path.join(REPO, "target", "j08_verify")

FAILS = []
PASSES = [0]
BUSY = ("已经有一个操作窗口开着，先处理完它", "上一次复制还没结束，这次先不动")


def check(name, ok, detail=""):
    print(("PASS " if ok else "FAIL ") + name + (("  " + detail) if detail else ""))
    if ok:
        PASSES[0] += 1
    else:
        FAILS.append(name)


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)


def fixture(tag):
    root = os.path.join(ROOT, tag)
    da = os.path.join(root, "da")
    db = os.path.join(root, "db")
    data = os.path.join(root, "data")
    if os.path.isdir(root):
        # 夹具是脚本自己造的，直接重建
        import shutil
        shutil.rmtree(root)
    os.makedirs(data, exist_ok=True)
    write(os.path.join(da, "a.txt"), "aaa\n")
    write(os.path.join(da, "b.txt"), "bbb\n")
    write(os.path.join(db, "a.txt"), "aaa\n")
    return root, da, db, data


def run(tag, extra):
    root, da, db, data = fixture(tag)
    out = os.path.join(root, "out.json")
    env = dict(os.environ, PC_DATA_DIR=data)
    args = [EXE, "--diag-open-pair", da, db] + extra + ["--dump-state", out]
    cp = subprocess.run(args, env=env, capture_output=True, text=True, timeout=60)
    if cp.returncode != 0 or not os.path.exists(out):
        check(tag + ".exit", False, cp.stderr[-200:])
        return None, root
    with open(out, "r", encoding="utf-8") as f:
        d = json.load(f)
    return d, root


def dialogs_of(d):
    return sorted((d.get("view", {}).get("dialogs") or {}).keys())


def log_of(d):
    return d.get("view", {}).get("compare", {}).get("log") or []


def has_busy(log):
    return any(any(b in line for b in BUSY) for line in log)


# 1) 复制框先开 → 删除框被拒：只有一个框、有繁忙日志、盘上一个字节没动。
d, root = run("copy_blocks_align", ["--diag-copy", "left:newer", "--diag-align", "delete"])
if d is not None:
    check("copy+align.only_copy", dialogs_of(d) == ["copy"], str(dialogs_of(d)))
    check("copy+align.busy_logged", has_busy(log_of(d)), str(log_of(d)[-2:]))
    check("copy+align.no_delete", os.path.exists(os.path.join(root, "da", "b.txt")))

# 2) 复制先发出（异步预演）→ 预演回来后复制框占窗；随后发出的精确比较被拒：
#    异步快照把"预演/开窗落定"当一拍，先发出的意图先占窗（与 1)/3) 同一口径）。
d, root = run("exact_blocks_copy", ["--diag-copy", "left:newer", "--diag-ctx", "0:left:exact"])
if d is not None:
    check("exact+copy.only_copy", dialogs_of(d) == ["copy"], str(dialogs_of(d)))
    check("exact+copy.busy_logged", has_busy(log_of(d)), str(log_of(d)[-2:]))
    # 只到确认框、没点「是」：盘上不出现新文件（不叠窗、不落盘）。
    check("exact+copy.no_copy_written", not os.path.exists(os.path.join(root, "db", "b.txt")))

# 3) 对齐框先开 → 精确比较被拒：只有 align。
d, root = run("align_blocks_exact", ["--diag-align", "delete", "--diag-ctx", "0:left:exact"])
if d is not None:
    check("align+exact.only_align", dialogs_of(d) == ["align"], str(dialogs_of(d)))
    check("align+exact.busy_logged", has_busy(log_of(d)), str(log_of(d)[-2:]))

# 4) 闸门不粘：没有框时三个入口各自都能开起来。
d, _ = run("copy_alone", ["--diag-copy", "left:newer"])
if d is not None:
    check("alone.copy_opens", dialogs_of(d) == ["copy"], str(dialogs_of(d)))
d, _ = run("align_alone", ["--diag-align", "delete"])
if d is not None:
    check("alone.align_opens", dialogs_of(d) == ["align"], str(dialogs_of(d)))
d, _ = run("exact_alone", ["--diag-ctx", "0:left:exact"])
if d is not None:
    check("alone.exact_opens", dialogs_of(d) == ["exact"], str(dialogs_of(d)))

# 5) 只读精确比较不碰写槽（静态证据：精确链路无 try_enter；行为由 slot.rs 只读单测锁定）。
exact_src = ""
for rel in ["crates/pc-ui/src/folder/ops/exact_txn.rs", "crates/pc-ui/src/folder/ops/exact_dialog/mod.rs"]:
    with open(os.path.join(REPO, rel), "r", encoding="utf-8") as f:
        exact_src += f.read()
check("exact.no_write_slot_take", "try_enter" not in exact_src)

print("")
print("结果：%d 通过 / %d 失败" % (PASSES[0], len(FAILS)))
sys.exit(1 if FAILS else 0)
