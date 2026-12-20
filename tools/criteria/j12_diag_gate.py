#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""J-12 诊断分级门控组（P-3 / P-06）。

守什么（针对 `target/release/plaincompare.exe`）：
1. 写盘 / 代操作类诊断参数在 release 下明确报错「仅调试构建可用」、非零退出、夹具零改动；
2. `--diag-align rename:<新名>` 这种当场落盘的写法同样被拒（`rename-open` 只读不拒）；
3. release 下只读诊断 `--dump-state` 正常出快照。
`main.rs` 分类表单测 `write_diag_flags_are_classified` 覆盖归类逻辑；debug 全量诊断由 G1/G2/j08 覆盖。

用法（先 cargo build -p pc-app --release）：python tools/criteria/j12_diag_gate.py
"""

import hashlib
import json
import os
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", ".."))
EXE = os.path.join(REPO, "target", "release", "plaincompare.exe")
ROOT = os.path.join(REPO, "target", "j12_gate")

FAILS = []
PASSES = [0]


def check(name, ok, detail=""):
    print(("PASS " if ok else "FAIL ") + name + (("  " + detail) if detail else ""))
    if ok:
        PASSES[0] += 1
    else:
        FAILS.append(name)


def digest_tree(root):
    out = []
    for base, _dirs, files in os.walk(root):
        for f in sorted(files):
            p = os.path.join(base, f)
            rel = os.path.relpath(p, root)
            with open(p, "rb") as fh:
                out.append((rel, hashlib.sha256(fh.read()).hexdigest()))
    return sorted(out)


def main():
    if not os.path.exists(EXE):
        print("找不到 %s（先 cargo build -p pc-app --release）" % EXE)
        return 2
    if os.path.isdir(ROOT):
        shutil.rmtree(ROOT)
    da = os.path.join(ROOT, "da")
    db = os.path.join(ROOT, "db")
    data = os.path.join(ROOT, "data")
    os.makedirs(da)
    os.makedirs(db)
    os.makedirs(data)
    for rel, text in (("a.txt", "aaa\n"), ("b.txt", "bbb\n")):
        with open(os.path.join(da, rel), "w", encoding="utf-8", newline="\n") as f:
            f.write(text)
    with open(os.path.join(db, "a.txt"), "w", encoding="utf-8", newline="\n") as f:
        f.write("aaa\n")
    before = digest_tree(ROOT)

    env = dict(os.environ, PC_DATA_DIR=data)
    write_cases = [
        (["--diag-copy-run"], "--diag-copy-run"),
        (["--diag-align-run"], "--diag-align-run"),
        (["--diag-align", "rename:new.txt"], "--diag-align rename"),
        (["--diag-text-save=0"], "--diag-text-save"),
        (["--diag-text-save-ask=0"], "--diag-text-save-ask"),
        (["--diag-save-fail"], "--diag-save-fail"),
        (["--diag-touch", "a.txt:5"], "--diag-touch"),
        (["--diag-shift-orig", "a.txt:5"], "--diag-shift-orig"),
        (["--diag-copy-cancel-after", "10"], "--diag-copy-cancel-after"),
    ]
    for args, name in write_cases:
        cp = subprocess.run(
            [EXE, "--diag-open-pair", da, db] + args,
            env=env, capture_output=True, text=True, timeout=60,
        )
        check(
            "release.reject." + name,
            cp.returncode != 0 and "仅调试构建可用" in cp.stderr,
            "rc=%d stderr=%s" % (cp.returncode, cp.stderr.strip()[:80]),
        )
    check("release.fixtures_untouched", digest_tree(ROOT) == before)

    # 只读诊断在 release 下正常出 dump。
    out = os.path.join(ROOT, "release_dump.json")
    cp = subprocess.run(
        [EXE, "--diag-open-pair", da, db, "--dump-state", out],
        env=env, capture_output=True, text=True, timeout=60,
    )
    ok = cp.returncode == 0 and os.path.exists(out)
    if ok:
        with open(out, "r", encoding="utf-8") as f:
            d = json.load(f)
        ok = d.get("view", {}).get("compare", {}).get("kind") == "folder"
    check("release.dump_state_ok", ok, "rc=%d" % cp.returncode)

    print("")
    print("结果：%d 通过 / %d 失败" % (PASSES[0], len(FAILS)))
    return 1 if FAILS else 0


if __name__ == "__main__":
    sys.exit(main())
