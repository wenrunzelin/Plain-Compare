#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""依赖 / 构建卫生检查（F2-14）。

两件事：
1. **未用依赖清理**：每个 crate 的 `[dependencies]` 必须在自己的 `src/` 里被真正引用
   （`\b标识\b`，`md-5` 的 Rust 标识是 `md5`）；workspace 的 `[workspace.dependencies]`
   每一项必须至少被一个 crate 用上。
2. **`cargo deny`**：advisories / bans / licenses / sources 四类（配置见仓库根 `deny.toml`）。
   本机源走 rsproxy、公告库离线：默认 `--offline`；没有安装 cargo-deny 时只跑第 1 项并给出提示。

用法：
    python tools/check_deps_hygiene.py            # 两项都跑（有 cargo-deny 时）
    python tools/check_deps_hygiene.py --no-deny  # 只查未用依赖
"""

import os
import re
import shutil
import subprocess
import sys
import tomllib

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, ".."))
CRATES = os.path.join(ROOT, "crates")

# 包名 → Rust 代码里的标识（别名不在这张表里就是包名的 '-' 换 '_'）
ALIASES = {"md-5": "md5"}

FAILS = []


def check(name, ok, detail=""):
    print(("PASS " if ok else "FAIL ") + name + (("  " + detail) if detail else ""))
    if not ok:
        FAILS.append(name)


def load_toml(path):
    with open(path, "rb") as f:
        return tomllib.load(f)


def rust_src_text(crate_dir):
    parts = []
    for base, _dirs, files in os.walk(os.path.join(crate_dir, "src")):
        for f in files:
            if f.endswith(".rs"):
                with open(os.path.join(base, f), encoding="utf-8", errors="replace") as fh:
                    parts.append(fh.read())
    return "\n".join(parts)


def check_unused():
    workspace = load_toml(os.path.join(ROOT, "Cargo.toml"))
    ws_deps = list((workspace.get("workspace", {}).get("dependencies") or {}).keys())
    used_ws = set()

    for name in sorted(os.listdir(CRATES)):
        cdir = os.path.join(CRATES, name)
        toml_path = os.path.join(cdir, "Cargo.toml")
        if not os.path.isfile(toml_path):
            continue
        data = load_toml(toml_path)
        deps = data.get("dependencies") or {}
        src = rust_src_text(cdir)
        for dep in deps:
            if dep in ws_deps:
                used_ws.add(dep)
            ident = ALIASES.get(dep, dep.replace("-", "_"))
            hit = re.search(r"\b" + re.escape(ident) + r"\b", src) is not None
            check(f"unused.{name}.{dep}", hit, "" if hit else ("src 里没有引用 `%s`" % ident))

    # workspace 里的公共依赖：至少要被一个 crate 用上
    for dep in ws_deps:
        # workspace 自己也定义内部 crate 的 path 依赖（pc-core 等），它们同样要被 crates 用上
        used = dep in used_ws
        check(f"workspace_dep_used.{dep}", used, "" if used else "没有任何 crate 的 [dependencies] 引用它")


def check_deny():
    exe = shutil.which("cargo-deny")
    if not exe:
        print("SKIP cargo deny：未安装 cargo-deny（`cargo install cargo-deny --locked`）")
        return
    deny = os.path.join(ROOT, "deny.toml")
    check("deny.config_exists", os.path.isfile(deny), deny)
    if not os.path.isfile(deny):
        return
    for mode in (["--offline", "check"],):
        r = subprocess.run(
            [exe] + mode,
            cwd=ROOT,
            capture_output=True,
            text=True,
            timeout=600,
        )
        out = (r.stdout or "") + (r.stderr or "")
        summary = [ln for ln in out.splitlines() if ln.startswith(("advisories ", "error[", "error:"))]
        detail = summary[-1] if summary else ("rc=%d" % r.returncode)
        check("deny." + "".join(mode), r.returncode == 0, detail)
        if r.returncode != 0:
            print(out[-3000:])


def main():
    args = set(sys.argv[1:])
    check_unused()
    if "--no-deny" not in args:
        check_deny()
    print("\n结果：%d 失败" % len(FAILS))
    if FAILS:
        print("失败项：" + ", ".join(FAILS))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
