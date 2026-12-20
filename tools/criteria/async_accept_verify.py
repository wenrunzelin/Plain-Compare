#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""真实异步验收（2026-12-19）：跑真可执行文件、真窗口、真异步路径。

## 守什么

1. **默认 `--dump-state` 走的是真实异步路径**：trace 必须有 `async-dump:start/done`，
   文件夹扫描有 `scan:bg-begin`、投影有 `project:land`，**不得**出现同步旁路标记
   （`scan:dump-rebuild` / `project:rows` / `dump:sync-start`）。
2. **异步读盘/写盘/重建都等到静止才出快照**：
   - 文本保存（后台 mtime 守卫 → 写盘 + 重建对齐）后：盘上内容已变、脏标记清零、有 `text:save`；
   - 文本重载（`text_reload` 命令）：重载日志已落、行数不变；
   - 关脏页（`--diag-save-confirm allow` + `close_session`）：先异步保存、写完再关 → 文件已变且会话已关；
3. **路径校验/地址栏/重命名/复制/删除都经后台并落定**：
   - 地址栏换路径后 `left` 改变且有第二轮后台扫描（校验 → 重开扫描）；
   - 重命名真正落盘；
   - 复制预演 → 确认 → 后台执行 → 落盘（`--diag-copy-run`）；
   - 删除预演 → 确认 → 后台执行 → 落盘（`--diag-align-run`）；
4. **旧同步旁路仍可显式选**（`--dump-state-sync`）用于对照/排障（有 `dump:sync-start`，无 `async-dump:start`）。

用法：python tools/criteria/async_accept_verify.py
"""
import json
import os
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", ".."))
EXE = os.path.join(REPO, "target", "debug", "plaincompare.exe")
ROOT = os.path.join(REPO, "target", "async_accept")

FAILS = []
PASSES = [0]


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


def make_case(tag):
    root = os.path.join(ROOT, tag)
    if os.path.isdir(root):
        shutil.rmtree(root)
    da = os.path.join(root, "da")
    db = os.path.join(root, "db")
    data = os.path.join(root, "data")
    os.makedirs(data, exist_ok=True)
    # 顺序：aaa_l.txt（左独有） < dir/x.txt（同） < same.txt（同） < zzz_r.txt（右独有）
    write(os.path.join(da, "aaa_l.txt"), "left-only\n")
    write(os.path.join(da, "same.txt"), "same\n")
    write(os.path.join(da, "zzz_r.txt"), "same\n")
    write(os.path.join(db, "same.txt"), "same\n")
    write(os.path.join(db, "zzz_r.txt"), "same\n")
    write(os.path.join(da, "dir", "x.txt"), "x\n")
    write(os.path.join(db, "dir", "x.txt"), "x\n")
    write(os.path.join(db, "zzz_r.txt"), "same\n")
    # 右独有：名字排最后
    write(os.path.join(db, "zzzz_r.txt"), "right-only\n")
    return root, da, db, data


def make_text(tag, lines=20):
    root = os.path.join(ROOT, tag)
    if os.path.isdir(root):
        shutil.rmtree(root)
    data = os.path.join(root, "data")
    os.makedirs(data, exist_ok=True)
    la = os.path.join(root, "a.txt")
    lb = os.path.join(root, "b.txt")
    body = [f"line {i:03d} abcdefghijklmnopqrstuvwxyz" for i in range(lines)]
    write(la, "\n".join(body) + "\n")
    write(lb, "\n".join(body) + "\n")
    return root, la, lb, data


def run(tag, args, data, cwd=None, state="--dump-state", timeout=120):
    trace = os.path.join(os.path.dirname(data), tag + ".trace")
    dump = os.path.join(os.path.dirname(data), tag + ".json")
    for p in (trace, dump):
        if os.path.exists(p):
            os.remove(p)
    env = dict(os.environ, PC_DATA_DIR=data, PC_TRACE=trace)
    cp = subprocess.run(
        [EXE] + args + [state, dump],
        cwd=cwd or REPO,
        env=env,
        capture_output=True,
        text=True,
        timeout=timeout,
    )
    info = {}
    if os.path.exists(dump):
        with open(dump, encoding="utf-8") as f:
            info = json.load(f)
    tr = ""
    if os.path.exists(trace):
        with open(trace, encoding="utf-8", errors="replace") as f:
            tr = f.read()
    return cp.returncode, info, tr


def cmpv(d):
    return (d.get("view") or {}).get("compare") or {}


def log_of(d):
    return cmpv(d).get("log") or []


def rels(d):
    return [r.get("rel") for r in ((cmpv(d).get("tree") or {}).get("rows") or [])]


def main():
    if not os.path.exists(EXE):
        print("缺少可执行文件：%s（先 cargo build -p pc-app）" % EXE)
        return 2
    os.makedirs(ROOT, exist_ok=True)

    # ------------------------------------------------------------ 1 文件夹打开（异步）
    root, da, db, data = make_case("open")
    rc, d, tr = run("open", ["--diag-open-pair", da, db], data)
    c = cmpv(d)
    check("1.1 folder.open.rc", rc == 0, "rc=%s" % rc)
    check("1.2 folder.open.loaded", c.get("kind") == "folder" and c.get("loaded") is True, str(c.get("kind")))
    check("1.3 folder.open.rows", len(rels(d)) >= 5, "rows=%s" % rels(d))
    check("1.4 async.marker.start_done",
          "async-dump:start" in tr and "async-dump:done" in tr)
    check("1.5 async.scan_bg", "scan:bg-begin" in tr and "scan:dump-rebuild" not in tr)
    check("1.6 async.no_sync_dump", "dump:sync-start" not in tr)

    # ------------------------------------------------------------ 2 展开（后台投影）
    rc, d, tr = run("expand", ["--diag-open-pair", da, db, "--diag-expand", "all"], data)
    rr = rels(d)
    check("2.1 expand.child_visible", "dir/x.txt" in rr, "rows=%d" % len(rr))
    check("2.2 expand.project_async", "project:land" in tr and "async-dump:done" in tr)

    # ------------------------------------------------------------ 3 地址栏换路径（校验→重扫）
    rc, d, tr = run("addr", ["--diag-open-pair", da, db, "--diag-addr", "left:" + db], data)
    c = cmpv(d)
    check("3.1 addr.left_changed", c.get("left") == db, "left=%s" % c.get("left"))
    check("3.2 addr.rows_reloaded",
          "zzzz_r.txt" in rels(d) and "aaa_l.txt" not in rels(d) and len(rels(d)) >= 4,
          "rows=%s" % rels(d))
    check("3.3 addr.second_scan_bg", tr.count("scan:bg-begin") >= 2, "n=%d" % tr.count("scan:bg-begin"))

    # ------------------------------------------------------------ 4 重命名（后台提交）
    root, da, db, data = make_case("rename")
    rc, d, tr = run("rename", [
        "--diag-open-pair", da, db,
        "--diag-select", "1:left",
        "--diag-align", "rename:renamed.txt",
    ], data)
    check("4.1 rename.disk",
          os.path.exists(os.path.join(da, "renamed.txt"))
          and not os.path.exists(os.path.join(da, "aaa_l.txt")),
          str(sorted(os.listdir(da))))
    check("4.2 rename.log", any("重命名" in x for x in log_of(d)), str(log_of(d)[-1:]))
    check("4.3 rename.async_done", "async-dump:done" in tr)

    # ------------------------------------------------------------ 5 复制（预演→确认→后台执行→落盘）
    root, da, db, data = make_case("copy")
    rc, d, tr = run("copy", [
        "--diag-open-pair", da, db, "--diag-copy", "left:newer", "--diag-copy-run",
    ], data)
    got = os.path.join(db, "aaa_l.txt")
    ok = os.path.exists(got) and open(got, encoding="utf-8").read() == "left-only\n"
    check("5.1 copy.written", ok, str(sorted(os.listdir(db))))
    check("5.2 copy.log", any("复制" in x for x in log_of(d)), str(log_of(d)[-2:]))
    check("5.3 copy.async_done", "async-dump:done" in tr)

    # ------------------------------------------------------------ 6 删除（预演→确认→后台执行→落盘）
    root, da, db, data = make_case("delete")
    rc, d, tr = run("delete", [
        "--diag-open-pair", da, db, "--diag-align", "delete", "--diag-align-run",
    ], data)
    check("6.1 delete.left_emptied", len(os.listdir(da)) == 0, str(os.listdir(da)))
    check("6.2 delete.right_intact", len(os.listdir(db)) >= 4, str(sorted(os.listdir(db))))
    check("6.3 delete.log", any("删除" in x for x in log_of(d)), str(log_of(d)[-2:]))
    check("6.4 delete.async_done", "async-dump:done" in tr)

    # ------------------------------------------------------------ 7 文本打开（后台读盘+对齐）
    root, la, lb, data = make_text("topen")
    rc, d, tr = run("topen", ["--diag-text-pair", la, lb], data)
    t = (d.get("view") or {}).get("text") or {}
    check("7.1 text.open.lines",
          (t.get("side0") or {}).get("lines") == 20 and (t.get("side1") or {}).get("lines") == 20)
    check("7.2 text.open.async_trace", "text:open" in tr and "text:open lines=" in tr)
    check("7.3 text.open.async_done",
          "async-dump:start" in tr and "async-dump:done" in tr and "dump:sync-start" not in tr)

    # ------------------------------------------------------------ 8 文本保存（后台写盘+重建对齐）
    root, la, lb, data = make_text("tsave", 200)
    rc, d, tr = run("tsave", [
        "--diag-text-pair", la, lb, "--diag-text-dirty", "25", "--diag-text-save", "0",
    ], data)
    t = (d.get("view") or {}).get("text") or {}
    head = open(la, encoding="utf-8").readline().strip()
    check("8.1 text.save.disk", head.startswith("dirty row 0"), repr(head[:40]))
    check("8.2 text.save.dirty_cleared",
          t.get("dirty0") is False and t.get("dirty1") is False,
          "dirty=%s/%s" % (t.get("dirty0"), t.get("dirty1")))
    check("8.3 text.save.async_trace", "text:save side=0" in tr, "")
    check("8.4 text.save.async_done", "async-dump:done" in tr)

    # ------------------------------------------------------------ 9 文本重载（后台重读）
    root, la, lb, data = make_text("treload")
    rc, d, tr = run("treload", [
        "--diag-text-pair", la, lb, "--diag-dispatch", "text_reload",
    ], data)
    t = (d.get("view") or {}).get("text") or {}
    logs = log_of(d)
    check("9.1 text.reload.logged",
          sum(1 for x in logs if "重载第 0 栏" in x) >= 1
          and sum(1 for x in logs if "重载第 1 栏" in x) >= 1,
          str(logs[-3:]))
    check("9.2 text.reload.lines",
          (t.get("side0") or {}).get("lines") == 20 and (t.get("side1") or {}).get("lines") == 20)
    check("9.3 text.reload.async_done", "async-dump:done" in tr)

    # ------------------------------------------------------------ 10 关脏页：先异步保存、写完再关
    root, la, lb, data = make_text("tclose", 200)
    rc, d, tr = run("tclose", [
        "--diag-text-pair", la, lb, "--diag-text-dirty", "10",
        "--diag-save-confirm", "allow", "--diag-dispatch", "close_session",
    ], data)
    head = open(la, encoding="utf-8").readline().strip()
    sess = (d.get("view") or {}).get("sessions") or {}
    check("10.1 close_dirty.saved_first", head.startswith("dirty row 0"), repr(head[:40]))
    check("10.2 close_dirty.closed_after_save", sess.get("depth") == 0, str(sess))
    check("10.3 close_dirty.async_done", "async-dump:done" in tr)

    # ------------------------------------------------------------ 11 对照：旧同步旁路可显式选
    root, da, db, data = make_case("sync")
    rc, d, tr = run("sync", ["--diag-open-pair", da, db], data, state="--dump-state-sync")
    check("11.1 sync_contrast.dump_ok", rc == 0 and cmpv(d).get("loaded") is True, "rc=%s" % rc)
    check("11.2 sync_contrast.markers",
          "dump:sync-start" in tr and "async-dump:start" not in tr)

    print("")
    print("结果：%d 通过 / %d 失败" % (PASSES[0], len(FAILS)))
    if FAILS:
        print("失败项：" + ", ".join(FAILS))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
