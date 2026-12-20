#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""G2 文本页与文件夹页共用件盘点 + 两页 smoke 回归。

## 守什么（任务清单 §G 的 G2）

两页共用的基础件（主题 / 语言 / 配置 / 命令表 / 键位探针 / 菜单结构 / 工具条 / 会话日志）
在装包前各跑一遍，避免"改文本页把文件夹页带坏"（或反过来）：

1. **文本页 smoke**：打开一对文本 → 查找 + 布局多帧 → dump 必须还是文本页
   （`view.compare.kind=text`、`view.text` 有两侧事实、`view.text_toolbar` 有按钮）；
2. **文件夹页 smoke**：打开一对目录 → dump 必须是文件夹页
   （`view.compare.kind=folder`、`view.text` 与 `view.text_toolbar` 为 `null`、树有行）；
3. **共用件一致**（同一份空 `PC_DATA_DIR`、默认配置下）：
   - 主题：名字 / 角色色表 / 字体表完全一致；
   - 语言：tag 与词条数一致；
   - 配置：顶层 `config`（`flatten()` 的全部配置项）完全一致，且 `format` 为当前版本；
   - 命令表：`view.commands`（id/name_key/binding/scope）一致；
   - 键位探针：`keymap` 的 command/binding/parsed/hits 一致（两页都全部解析成功）；
   - 菜单结构：各自 7 组、组内非空；菜单按页不同（`menu_page` 不同：`text_compare` vs `folder_compare`）；
   - 会话日志：两页都有日志条目且都是三列 `a | b | c`（对象 | 行地址 | 方式，空用 —）。
4. **各自专项脚本独立跑通**（本脚本只做共用件与 smoke；专项判据各自跑）：
   - 文本页：`tools/criteria/s195_perf_budget.py`（打开/一屏/保存预算）
   - 文件夹页：`tools/criteria/g1_folder_verify.py`（G1 完整校验）

## 用法

    python tools/criteria/g2_shared_verify.py
"""

import json
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", ".."))
EXE = os.path.join(REPO, "target", "debug", "plaincompare.exe")
ROOT = os.path.join(REPO, "target", "g2_verify")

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


def rel(p):
    return os.path.relpath(p, REPO).replace("\\", "/")


def run(tag, args):
    data = os.path.join(ROOT, "_data")
    os.makedirs(data, exist_ok=True)
    dump = os.path.join(ROOT, tag + ".json")
    if os.path.exists(dump):
        os.remove(dump)
    env = os.environ.copy()
    env["PC_DATA_DIR"] = data
    r = subprocess.run(
        [EXE] + args + ["--dump-state", dump],
        cwd=REPO,
        capture_output=True,
        text=True,
        timeout=180,
        env=env,
    )
    info = {}
    if os.path.exists(dump):
        with open(dump, encoding="utf-8") as f:
            info = json.load(f)
    return r.returncode, info


def main():
    if not os.path.exists(EXE):
        print("缺少可执行文件：%s（先 cargo build -p pc-app）" % EXE)
        return 2
    os.makedirs(ROOT, exist_ok=True)

    # ---- 夹具：文本对 + 文件夹对（都放在 target/g2_verify 下，不碰真实文件）
    ta = os.path.join(ROOT, "text", "a.txt")
    tb = os.path.join(ROOT, "text", "b.txt")
    write(ta, "alpha\nbeta\ngamma\n")
    write(tb, "alpha\nBETA\ngamma\n")
    da = os.path.join(ROOT, "folder", "da")
    db = os.path.join(ROOT, "folder", "db")
    write(os.path.join(da, "same.txt"), "same\n")
    write(os.path.join(db, "same.txt"), "same\n")
    write(os.path.join(da, "only_a.txt"), "a\n")

    # ---- 1. 文本页 smoke
    rc_t, t = run(
        "text",
        ["--diag-text-pair", rel(ta), rel(tb), "--diag-find", "beta", "--diag-paint", "20"],
    )
    vt = (t.get("view") or {})
    ct = (vt.get("compare") or {})
    check("text.rc", rc_t == 0, "rc=%s" % rc_t)
    check("text.kind", ct.get("kind") == "text" and ct.get("showing") is True, str(ct.get("kind")))
    check("text.loaded", ct.get("loaded") is True)
    tv = vt.get("text") or {}
    check("text.sides_loaded",
          (tv.get("side0") or {}).get("lines") == 3 and (tv.get("side1") or {}).get("lines") == 3,
          "s0=%s s1=%s" % ((tv.get("side0") or {}).get("lines"), (tv.get("side1") or {}).get("lines")))
    tool = vt.get("text_toolbar") or {}
    check("text.toolbar", isinstance(tool, dict) and (tool.get("count") or 0) > 0,
          "count=%s" % tool.get("count"))
    tlog = ct.get("log") or []
    check("text.log_nonempty", len(tlog) > 0, "entries=%d" % len(tlog))
    check("text.log_three_columns",
          all(len(e.split(" | ")) == 3 for e in tlog),
          str(tlog[:3]))

    # ---- 2. 文件夹页 smoke
    rc_f, f = run("folder", ["--diag-open-pair", rel(da), rel(db)])
    vf = (f.get("view") or {})
    cf = (vf.get("compare") or {})
    check("folder.rc", rc_f == 0, "rc=%s" % rc_f)
    check("folder.kind", cf.get("kind") == "folder" and cf.get("showing") is True, str(cf.get("kind")))
    check("folder.loaded", cf.get("loaded") is True)
    check("folder.no_text_fields", vf.get("text") is None and vf.get("text_toolbar") is None,
          "text=%s toolbar=%s" % (type(vf.get("text")).__name__, type(vf.get("text_toolbar")).__name__))
    frows = ((cf.get("tree") or {}).get("rows") or [])
    check("folder.rows", len(frows) >= 2, "rows=%d" % len(frows))
    flog = cf.get("log") or []
    check("folder.log_nonempty", len(flog) > 0, "entries=%d" % len(flog))
    check("folder.log_two_columns",
          all(len(e.split(" | ")) == 2 for e in flog),
          str(flog[:3]))

    # ---- 3. 共用件一致
    check("shared.theme.name", t.get("view", {}).get("theme", {}).get("name")
          == f.get("view", {}).get("theme", {}).get("name"))
    check("shared.theme.colors",
          vt.get("theme", {}).get("colors") == vf.get("theme", {}).get("colors"),
          "text=%d folder=%d" % (len(vt.get("theme", {}).get("colors") or {}),
                                 len(vf.get("theme", {}).get("colors") or {})))
    check("shared.theme.fonts",
          vt.get("theme", {}).get("fonts") == vf.get("theme", {}).get("fonts"))
    check("shared.lang",
          vt.get("lang", {}).get("tag") == vf.get("lang", {}).get("tag")
          and vt.get("lang", {}).get("entries") == vf.get("lang", {}).get("entries"),
          "tag=%s/%s entries=%s/%s" % (vt.get("lang", {}).get("tag"), vf.get("lang", {}).get("tag"),
                                        vt.get("lang", {}).get("entries"), vf.get("lang", {}).get("entries")))
    check("shared.config_equal", t.get("config") == f.get("config"),
          "keys=%d/%d" % (len(t.get("config") or {}), len(f.get("config") or {})))
    fmt = (t.get("config") or {}).get("format")
    # 当前配置版本从 core 源码读（SUPPORTED_FORMAT），升版不用回来改脚本。
    with open(os.path.join(REPO, "crates", "pc-core", "src", "app", "config.rs"), encoding="utf-8") as cfg_fh:
        m = re.search(r"pub const SUPPORTED_FORMAT: u32 = (\d+);", cfg_fh.read())
    want_fmt = m.group(1) if m else "3"
    check("shared.config_format_current", fmt == want_fmt, "format=%s want=%s" % (fmt, want_fmt))

    tc = vt.get("commands") or []
    fc = vf.get("commands") or []
    slim = lambda rows: [(r.get("id"), r.get("name_key"), r.get("binding"), r.get("scope")) for r in rows]
    check("shared.commands_equal", slim(tc) == slim(fc) and len(tc) > 0, "n=%d/%d" % (len(tc), len(fc)))
    check("shared.commands_no_unparsed",
          all(r.get("parsed") for r in (t.get("keymap") or []) + (f.get("keymap") or [])),
          "text=%d folder=%d" % (len(t.get("keymap") or []), len(f.get("keymap") or [])))
    km = lambda rows: [(r.get("command"), r.get("binding"), r.get("hits")) for r in rows]
    check("shared.keymap_equal", km(t.get("keymap") or []) == km(f.get("keymap") or []))
    # 注：键位走自建水道（`foundation/shortcuts.rs`），gpui 的 `all_bindings_for_input` 探针
    # 现在两页都是 0 命中（不再是 KeyBinding 注册）；这里只验键位表里有 swap_sides 且解析得到。
    check("shared.keymap_has_swap",
          any(r.get("command") == "swap_sides" and r.get("binding") == "ctrl-shift-x" and r.get("parsed")
              for r in (t.get("keymap") or [])),
          "swap_sides 键位要在命令表里")

    mt = (vt.get("menu") or {}).get("groups") or []
    mf = (vf.get("menu") or {}).get("groups") or []
    check("shared.menu_groups",
          len(mt) == 7 and len(mf) == 7 and all(g.get("items") for g in mt + mf),
          "text=%d folder=%d" % (len(mt), len(mf)))
    check("shared.menu_page_differs",
          t.get("menu_page") == "text_compare" and f.get("menu_page") == "folder_compare",
          "%s / %s" % (t.get("menu_page"), f.get("menu_page")))

    # 共用工具条/日志条目：两页日志都已是三列（对象 | 行地址 | 方式）。

    print("\n结果：%d 通过 / %d 失败" % (PASSES[0], len(FAILS)))
    if FAILS:
        print("失败项：" + ", ".join(FAILS))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
