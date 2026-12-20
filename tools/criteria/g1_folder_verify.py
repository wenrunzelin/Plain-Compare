#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""G1 文件夹比较页完整校验（含左右交换）。

## 守什么（任务清单 §G 的 G1）

装包前对文件夹比较页做一遍完整校验，决定"左右=真屏幕两半"要不要统一成 0/1 名字：

1. **名称 / 大小 / 时间 / 对齐**：同名同大小同时间 = 同；大小不同 = 特别差异；
   时间差超过容差（默认 2s）= 新/旧；仅一侧存在 = 独有；子目录与子项对齐；
2. **交换后的显示**：`SwapSides` 后左右路径互换、`left_only`/`right_only` 计数对调、
   `same`/`diff`/`special`/`total` 不变、每一行的左右单元格与新/旧方向全部镜像；
   交换两次回到原状；
3. **操作落点**（未交换）：重命名落在选中那一侧；删除落在作用侧（左/右）且另一侧不动；
   复制（新→旧）从源侧写到另一侧目录、源侧不动；
4. **交换后的操作落点**：左右换位后，同样的重命名 / 删除 / 复制按**交换后的列**落盘
   （左列现在指向原右目录），另一侧不动。

## 怎么驱动

- 全部走真实入口：`--diag-open-pair`（建会话）→ `--diag-dispatch swap_sides`（真实交换命令）
  / `--diag-addr left:… right:…`（地址栏换位，等价交换后的 path0/path1 状态，用来测交换后的操作；
  dump 模式不跑渲染帧，`--diag-dispatch swap_sides` 之后的地址框文字要等渲染才同步，所以
  交换后的操作落点用地址栏换位造同一现场）；
- 重命名 `--diag-align rename:<新名>`、删除 `--diag-align delete --diag-align-run`、
  复制 `--diag-copy left:newer --diag-copy-run`，都与界面同一入口；
- 每个用例一份全新夹具目录（`target/g1_verify/<tag>/`），不碰真实文件；
  `PC_DATA_DIR` 指向各自空目录，不碰用户配置。

## 用法

    python tools/criteria/g1_folder_verify.py
"""

import json
import os
import shutil
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", ".."))
EXE = os.path.join(REPO, "target", "debug", "plaincompare.exe")
ROOT = os.path.join(REPO, "target", "g1_verify")

FAILS = []
PASSES = [0]

T = 1700000000  # 固定时间戳：大小/时间判据只看相对差


def check(name, ok, detail=""):
    print(("PASS " if ok else "FAIL ") + name + (("  " + detail) if detail else ""))
    if ok:
        PASSES[0] += 1
    else:
        FAILS.append(name)


def wait_for(pred, timeout=1.5):
    """回收站删除经 Shell 执行偶尔滞后于进程退出：只加短暂等待，不改期望值。"""
    deadline = time.time() + timeout
    while True:
        if pred():
            return True
        if time.time() >= deadline:
            return False
        time.sleep(0.05)


def write_f(root, rel, text, mtime=T):
    p = os.path.join(root, rel)
    os.makedirs(os.path.dirname(p), exist_ok=True)
    with open(p, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
    os.utime(p, (mtime, mtime))


def build_full(root):
    """完整夹具（名称/大小/时间/对齐 五类都覆盖）。返回 (da, db) 相对路径。"""
    if os.path.exists(root):
        shutil.rmtree(root)
    da = os.path.join(root, "da")
    db = os.path.join(root, "db")
    # 名称/大小/时间都相同 → same
    write_f(da, "same.txt", "same\n")
    write_f(db, "same.txt", "same\n")
    # 时间差 1 秒（容差 2 秒内）→ 仍算 same
    write_f(da, "near.txt", "near\n", T)
    write_f(db, "near.txt", "near\n", T + 1)
    # 时间差 3 秒（超过容差）→ 右新/左旧
    write_f(da, "far.txt", "far\n", T)
    write_f(db, "far.txt", "far\n", T + 3)
    # 同名同时间、大小不同 → 特别差异（special）
    write_f(da, "size.txt", "abc", T)
    write_f(db, "size.txt", "abcd", T)
    # 仅左 / 仅右（文件）
    write_f(da, "only_l.txt", "left\n")
    write_f(db, "only_r.txt", "right\n")
    # 两侧都有的子目录：里面一个 same、一个仅左 → 子目录本身左新
    write_f(da, "sub/inner.txt", "inner\n")
    write_f(db, "sub/inner.txt", "inner\n")
    write_f(da, "sub/only_l_sub.txt", "sub-left\n")
    # 仅右子目录（带一个文件）
    write_f(db, "only_dir_r/r.txt", "r\n")
    return da, db


def build_swap_simple(root):
    """交换后操作落点用的简单夹具：两个文件 + 一个两侧同文件。"""
    if os.path.exists(root):
        shutil.rmtree(root)
    da = os.path.join(root, "da")
    db = os.path.join(root, "db")
    write_f(da, "only_l.txt", "left\n")
    write_f(db, "aaa_r.txt", "right\n")
    write_f(da, "same.txt", "same\n")
    write_f(db, "same.txt", "same\n")
    return da, db


def run(tag, root, args, data_tag=None):
    """跑一次 exe 并读回到 dump；路径参数一律相对 REPO（避免 Git Bash 路径被转换）。"""
    data = os.path.join(root, "_data_" + (data_tag or tag))
    os.makedirs(data, exist_ok=True)
    dump = os.path.join(root, tag + ".json")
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


def compare(info):
    return (info.get("view") or {}).get("compare") or {}


def rows_by_rel(info):
    out = {}
    for r in ((compare(info).get("tree") or {}).get("rows") or []):
        out[r.get("rel")] = r
    return out


def counts(info):
    return (compare(info).get("tree") or {}).get("counts") or {}


def rel_from_repo(p):
    return os.path.relpath(p, REPO).replace("\\", "/")


def files_under(root):
    """目录下所有文件的相对路径（排序）。"""
    out = []
    for base, _dirs, files in os.walk(root):
        for f in files:
            out.append(os.path.relpath(os.path.join(base, f), root).replace("\\", "/"))
    return sorted(out)


def read_text(path):
    with open(path, encoding="utf-8", newline="") as f:
        return f.read()


# ------------------------------------------------------------------ 1. 名称/大小/时间/对齐


def test_attributes_and_alignment():
    root = os.path.join(ROOT, "attr")
    da, db = build_full(root)
    rc, info = run("base", root, ["--diag-open-pair", rel_from_repo(da), rel_from_repo(db)])
    c = compare(info)
    check("attr.rc", rc == 0, "rc=%s" % rc)
    check("attr.page_is_folder", c.get("kind") == "folder" and c.get("showing") is True, str(c.get("kind")))
    check("attr.loaded", c.get("loaded") is True)
    check("attr.left_right", c.get("left") == rel_from_repo(da) and c.get("right") == rel_from_repo(db),
          "%s | %s" % (c.get("left"), c.get("right")))

    r = rows_by_rel(info)
    expect = {
        # rel: (kind, rel_kind, left, right)
        "same.txt": ("both", "same", "same", "same"),
        "near.txt": ("both", "same", "same", "same"),
        "far.txt": ("both", "right_newer", "older", "newer"),
        "size.txt": ("both", "special", "special", "special"),
        "only_l.txt": ("left_only", "left_only", "unique", "none"),
        "only_r.txt": ("right_only", "right_only", "none", "unique"),
        "only_dir_r": ("right_only", "right_only", "none", "unique"),
        "sub": ("both", "left_newer", "unique", "same"),
    }
    for rel, (kind, rk, l, rr) in expect.items():
        got = r.get(rel)
        ok = got is not None and (got.get("kind"), got.get("rel_kind"), got.get("left"), got.get("right")) == (kind, rk, l, rr)
        check("attr.row." + rel, ok, "got=%s" % (got,))

    got_counts = counts(info)
    want_counts = {"total": 11, "same": 3, "diff": 2, "left_only": 2, "right_only": 3, "special": 1}
    check("attr.counts", all(got_counts.get(k) == v for k, v in want_counts.items()),
          "got=%s want=%s" % (got_counts, want_counts))

    # 展开全部：子目录里的对齐（子项 rel/深度/左右列）
    rc2, info2 = run("expanded", root, ["--diag-open-pair", rel_from_repo(da), rel_from_repo(db), "--diag-expand", "all"])
    r2 = rows_by_rel(info2)
    sub_in = r2.get("sub/inner.txt")
    check("align.sub_inner",
          sub_in is not None and sub_in.get("depth") == 1 and sub_in.get("rel_kind") == "same"
          and sub_in.get("left") == "same" and sub_in.get("right") == "same",
          "got=%s" % (sub_in,))
    sub_l = r2.get("sub/only_l_sub.txt")
    check("align.sub_left_only",
          sub_l is not None and sub_l.get("depth") == 1 and sub_l.get("kind") == "left_only"
          and sub_l.get("left") == "unique" and sub_l.get("right") == "none",
          "got=%s" % (sub_l,))
    rr = r2.get("only_dir_r/r.txt")
    check("align.right_dir_child",
          rr is not None and rr.get("depth") == 1 and rr.get("kind") == "right_only"
          and rr.get("left") == "none" and rr.get("right") == "unique",
          "got=%s" % (rr,))
    return root, da, db


# ------------------------------------------------------------------ 2. 交换后的显示


def test_swap_display(root, da, db):
    args = ["--diag-open-pair", rel_from_repo(da), rel_from_repo(db)]
    _, base = run("swap_base", root, args)
    _, after = run("swap_once", root, args + ["--diag-dispatch", "swap_sides"])
    c0, c1 = compare(base), compare(after)
    check("swap.paths_flipped",
          c1.get("left") == c0.get("right") and c1.get("right") == c0.get("left"),
          "%s | %s" % (c1.get("left"), c1.get("right")))

    k0, k1 = counts(base), counts(after)
    ok = (
        k1.get("total") == k0.get("total")
        and k1.get("same") == k0.get("same")
        and k1.get("diff") == k0.get("diff")
        and k1.get("special") == k0.get("special")
        and k1.get("left_only") == k0.get("right_only")
        and k1.get("right_only") == k0.get("left_only")
    )
    check("swap.counts_mirror", ok, "before=%s after=%s" % (k0, k1))

    r0, r1 = rows_by_rel(base), rows_by_rel(after)
    expect_after = {
        "same.txt": ("both", "same", "same", "same"),
        "near.txt": ("both", "same", "same", "same"),
        "far.txt": ("both", "left_newer", "newer", "older"),
        "size.txt": ("both", "special", "special", "special"),
        "only_l.txt": ("right_only", "right_only", "none", "unique"),
        "only_r.txt": ("left_only", "left_only", "unique", "none"),
        "only_dir_r": ("left_only", "left_only", "unique", "none"),
        "sub": ("both", None, "same", "unique"),
    }
    for rel, (kind, rk, l, rr) in expect_after.items():
        got = r1.get(rel)
        if got is None:
            check("swap.row." + rel, False, "missing")
            continue
        ok = got.get("kind") == kind and got.get("left") == l and got.get("right") == rr
        if rk is not None:
            ok = ok and got.get("rel_kind") == rk
        check("swap.row." + rel, ok, "got=%s" % (got,))

    # 交换两次：回到原状（路径、计数、行左右列）
    _, twice = run("swap_twice", root, args + ["--diag-dispatch", "swap_sides", "--diag-dispatch", "swap_sides"])
    c2 = compare(twice)
    check("swap.twice_paths",
          c2.get("left") == c0.get("left") and c2.get("right") == c0.get("right"),
          "%s | %s" % (c2.get("left"), c2.get("right")))
    check("swap.twice_counts", counts(twice) == k0, "%s vs %s" % (counts(twice), k0))
    r2 = rows_by_rel(twice)
    check("swap.twice_rows",
          all((r2.get(k) or {}).get("kind") == v.get("kind")
              and (r2.get(k) or {}).get("left") == v.get("left")
              and (r2.get(k) or {}).get("right") == v.get("right")
              for k, v in r0.items()),
          "rows differ")


# ------------------------------------------------------------------ 3. 操作落点（未交换）


def copy_full(tag):
    src = os.path.join(ROOT, "attr")
    dst = os.path.join(ROOT, tag)
    if os.path.exists(dst):
        shutil.rmtree(dst)
    os.makedirs(dst)
    shutil.copytree(os.path.join(src, "da"), os.path.join(dst, "da"))
    shutil.copytree(os.path.join(src, "db"), os.path.join(dst, "db"))
    return os.path.join(dst, "da"), os.path.join(dst, "db"), dst


def row_index(info, rel):
    rows = ((compare(info).get("tree") or {}).get("rows") or [])
    for i, r in enumerate(rows):
        if r.get("rel") == rel:
            return i
    return None


def test_ops_unswapped():
    # 基准行序（选行下标要用）
    root = os.path.join(ROOT, "attr")
    _, base = run("ops_base", root, ["--diag-open-pair", rel_from_repo(os.path.join(root, "da")),
                                      rel_from_repo(os.path.join(root, "db"))])
    idx_only_l = row_index(base, "only_l.txt")
    idx_only_r = row_index(base, "only_r.txt")
    check("ops.base_rows_have_items", idx_only_l is not None and idx_only_r is not None)

    # 重命名（左）：只动左目录
    da, db, t = copy_full("op_ren_l")
    cr = ["--diag-open-pair", rel_from_repo(da), rel_from_repo(db)]
    run("ren_l", t, cr + ["--diag-select", "%d:left" % idx_only_l, "--diag-align", "rename:renamed_l.txt"])
    check("op.rename_left",
          os.path.exists(os.path.join(da, "renamed_l.txt")) and not os.path.exists(os.path.join(da, "only_l.txt"))
          and os.path.exists(os.path.join(db, "only_r.txt")) and not os.path.exists(os.path.join(db, "renamed_l.txt")),
          "da=%s db=%s" % (files_under(da), files_under(db)))

    # 重命名（右）：只动右目录
    da, db, t = copy_full("op_ren_r")
    cr = ["--diag-open-pair", rel_from_repo(da), rel_from_repo(db)]
    run("ren_r", t, cr + ["--diag-select", "%d:right" % idx_only_r, "--diag-align", "rename:renamed_r.txt"])
    check("op.rename_right",
          os.path.exists(os.path.join(db, "renamed_r.txt")) and not os.path.exists(os.path.join(db, "only_r.txt"))
          and os.path.exists(os.path.join(da, "only_l.txt")) and not os.path.exists(os.path.join(da, "renamed_r.txt")),
          "da=%s db=%s" % (files_under(da), files_under(db)))

    # 删除（左）：左目录清空，右目录一字不少
    da, db, t = copy_full("op_del_l")
    db_before = files_under(db)
    cr = ["--diag-open-pair", rel_from_repo(da), rel_from_repo(db)]
    run("del_l", t, cr + ["--diag-align", "delete", "--diag-align-run"])
    wait_for(lambda: files_under(da) == [])
    check("op.delete_left",
          files_under(da) == [] and files_under(db) == db_before,
          "da=%s db=%s" % (files_under(da), files_under(db)))

    # 删除（右）：右目录清空，左目录一字不少
    da, db, t = copy_full("op_del_r")
    da_before = files_under(da)
    cr = ["--diag-open-pair", rel_from_repo(da), rel_from_repo(db)]
    run("del_r", t, cr + ["--diag-side", "right", "--diag-align", "delete", "--diag-align-run"])
    wait_for(lambda: files_under(db) == [])
    check("op.delete_right",
          files_under(db) == [] and files_under(da) == da_before,
          "da=%s db=%s" % (files_under(da), files_under(db)))

    # 复制（左 → 右，新/独有项）：右目录得到 only_l.txt 与 sub/only_l_sub.txt，左目录不动
    da, db, t = copy_full("op_copy_lr")
    da_before = files_under(da)
    cr = ["--diag-open-pair", rel_from_repo(da), rel_from_repo(db)]
    run("copy_lr", t, cr + ["--diag-copy", "left:newer", "--diag-copy-run"])
    got_db = files_under(db)
    ok = (
        "only_l.txt" in got_db and "sub/only_l_sub.txt" in got_db
        and read_text(os.path.join(db, "only_l.txt")) == "left\n"
        and read_text(os.path.join(db, "sub/only_l_sub.txt")) == "sub-left\n"
        and files_under(da) == da_before
    )
    check("op.copy_left_to_right", ok, "db=%s da=%s" % (got_db, files_under(da)))


# ------------------------------------------------------------------ 4. 交换后的操作落点


def addr_swap(da, db):
    """地址栏换位：left 指向原右目录、right 指向原左目录（= 交换后的 path0/path1）。"""
    return ["--diag-addr", "left:" + rel_from_repo(db), "--diag-addr", "right:" + rel_from_repo(da)]


def test_ops_after_swap():
    da, db = build_swap_simple(os.path.join(ROOT, "swap_simple"))
    cr = ["--diag-open-pair", rel_from_repo(da), rel_from_repo(db)]
    sw = cr + addr_swap(da, db)

    # 地址栏换位后的显示：left/right 与两个地址框都跟着换
    _, info = run("after_swap_state", os.path.join(ROOT, "swap_simple"), sw)
    c = compare(info)
    a = info.get("addr") or {}
    check("after_swap.paths", c.get("left") == rel_from_repo(db) and c.get("right") == rel_from_repo(da),
          "%s | %s" % (c.get("left"), c.get("right")))
    check("after_swap.addr_fields",
          a.get("side0") == rel_from_repo(db) and a.get("side1") == rel_from_repo(da),
          "addr=%s | %s" % (a.get("side0"), a.get("side1")))
    r = rows_by_rel(info)
    check("after_swap.rows",
          (r.get("aaa_r.txt") or {}).get("kind") == "left_only"
          and (r.get("only_l.txt") or {}).get("kind") == "right_only",
          "aaa_r=%s only_l=%s" % (r.get("aaa_r.txt"), r.get("only_l.txt")))

    # 重命名：左列现在是原右目录（db）→ 改名落在 db；原左目录（da）不动
    root = os.path.join(ROOT, "swap_op_ren")
    da, db = build_swap_simple(root)
    run("sw_ren", root, ["--diag-open-pair", rel_from_repo(da), rel_from_repo(db)]
        + addr_swap(da, db) + ["--diag-align", "rename:zzz.txt"])
    check("after_swap.rename_left_col",
          os.path.exists(os.path.join(db, "zzz.txt")) and not os.path.exists(os.path.join(db, "aaa_r.txt"))
          and os.path.exists(os.path.join(da, "only_l.txt")) and not os.path.exists(os.path.join(da, "zzz.txt")),
          "da=%s db=%s" % (files_under(da), files_under(db)))

    # 删除：作用侧默认左（=交换后的原 db）→ db 清空，da 不动
    root = os.path.join(ROOT, "swap_op_del")
    da, db = build_swap_simple(root)
    da_before = files_under(da)
    run("sw_del", root, ["--diag-open-pair", rel_from_repo(da), rel_from_repo(db)]
        + addr_swap(da, db) + ["--diag-align", "delete", "--diag-align-run"])
    wait_for(lambda: files_under(db) == [])
    check("after_swap.delete_left_col",
          files_under(db) == [] and files_under(da) == da_before,
          "da=%s db=%s" % (files_under(da), files_under(db)))

    # 复制：从左列（=交换后的原 db）复制到右列（=原 da）→ da 得到 db 的独有文件 aaa_r.txt
    root = os.path.join(ROOT, "swap_op_copy")
    da, db = build_swap_simple(root)
    db_before = files_under(db)
    run("sw_copy", root, ["--diag-open-pair", rel_from_repo(da), rel_from_repo(db)]
        + addr_swap(da, db) + ["--diag-copy", "left:newer", "--diag-copy-run"])
    got_da = files_under(da)
    check("after_swap.copy_left_to_right",
          "aaa_r.txt" in got_da and read_text(os.path.join(da, "aaa_r.txt")) == "right\n"
          and files_under(db) == db_before,
          "da=%s db=%s" % (got_da, files_under(db)))


def main():
    if not os.path.exists(EXE):
        print("缺少可执行文件：%s（先 cargo build -p pc-app）" % EXE)
        return 2
    os.makedirs(ROOT, exist_ok=True)
    root, da, db = test_attributes_and_alignment()
    test_swap_display(root, da, db)
    test_ops_unswapped()
    test_ops_after_swap()
    print("\n结果：%d 通过 / %d 失败" % (PASSES[0], len(FAILS)))
    if FAILS:
        print("失败项：" + ", ".join(FAILS))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
