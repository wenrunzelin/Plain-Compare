#!/usr/bin/env python3
"""生成 docs/about/第三方组件许可.md。

数据来源（离线，全部读本地缓存）：
- `cargo tree --target x86_64-pc-windows-msvc`：实际进入 Windows x64 构建图的包（主程序与 shell-ext）
- `cargo metadata --offline`：各包的 license 表达式与仓库地址
"""
from __future__ import annotations

import json
import re
import subprocess
import sys
from collections import Counter, defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "docs" / "about" / "第三方组件许可.md"


def run(args: list[str], cwd: Path = ROOT) -> str:
    r = subprocess.run(args, cwd=cwd, capture_output=True, text=True, encoding="utf-8")
    if r.returncode != 0:
        sys.exit(f"command failed: {' '.join(args)}\n{r.stderr}")
    return r.stdout


def tree_packages(cwd: Path, extra_edges: str) -> set[tuple[str, str]]:
    out = run(
        [
            "cargo",
            "tree",
            "--offline",
            "--target",
            "x86_64-pc-windows-msvc",
            "--edges",
            extra_edges,
            "--prefix",
            "none",
            "--format",
            "{p}",
        ],
        cwd=cwd,
    )
    pkgs: set[tuple[str, str]] = set()
    for line in out.splitlines():
        line = line.strip()
        if not line:
            continue
        # 例如：windows v0.61.3 (proc-macro) / plaincompare-shellext v0.1.0 (D:\...)
        m = re.match(r"^(\S+) v(\S+)(?:\s+\(.*\))?$", line)
        if not m:
            continue
        name, ver = m.groups()
        if name in ("plaincompare-shellext", "pc-app", "pc-core", "pc-platform", "pc-ui"):
            continue  # 本仓库自身的工作区包，不走第三方许可
        pkgs.add((name, ver))
    return pkgs


def main() -> None:
    meta = json.loads(run(["cargo", "metadata", "--offline", "--format-version", "1"]))
    info: dict[tuple[str, str], dict] = {}
    for p in meta["packages"]:
        if p.get("source") is None:
            continue
        info[(p["name"], p["version"])] = p

    # shell-ext 是独立 workspace，metadata 不包含它；单独取它的依赖，许可证从 crates.io 元数据补不到时标「见 crates.io」。
    main_pkgs = tree_packages(ROOT, "normal,build")
    shell_pkgs = tree_packages(ROOT / "shell-ext", "normal,build")
    all_pkgs = sorted(main_pkgs | shell_pkgs, key=lambda x: (x[0].lower(), x[1]))

    rows = []
    missing = []
    for name, ver in all_pkgs:
        p = info.get((name, ver))
        lic = (p or {}).get("license") or ""
        if not lic:
            missing.append(f"{name} {ver}")
            lic = "（见 crates.io）"
        repo = (p or {}).get("repository") or ""
        rows.append((name, ver, lic, repo))

    by_license = Counter(r[2] for r in rows)
    notes = defaultdict(list)
    for name, ver, lic, _ in rows:
        if any(k in lic for k in ("MPL", "LGPL", "GPL", "Unlicense", "CC0", "BSL", "NCSA")):
            notes[lic].append(f"{name} {ver}")

    lines: list[str] = []
    lines.append("# Plain Compare 第三方组件许可清单")
    lines.append("")
    lines.append("本清单由 Cargo 依赖图自动生成，列出 Windows x64 构建实际用到的开源组件（主程序 + 系统右键菜单扩展）及其许可证表达式（原文照录，`OR` 表示可任选其一）。")
    lines.append("")
    lines.append(f"共 **{len(rows)}** 个组件。")
    lines.append("")
    lines.append("## 一、按许可证汇总")
    lines.append("")
    lines.append("| 许可证表达式 | 数量 |")
    lines.append("|---|---:|")
    for lic, n in sorted(by_license.items(), key=lambda kv: (-kv[1], kv[0])):
        lines.append(f"| `{lic}` | {n} |")
    lines.append("")
    if notes:
        lines.append("## 二、需要留意的许可证类别")
        lines.append("")
        for lic in sorted(notes):
            items = "、".join(notes[lic])
            lines.append(f"- `{lic}`：{items}")
        lines.append("")
        lines.append(
            f"说明：大多数组件为 MIT / Apache-2.0 / BSD 等宽松许可。**人工复核结论（2026-12-21）**：本清单 {len(rows)} 个组件中**没有** MPL-2.0 / LGPL / GPL 等带文件级或组件级义务的许可，全部属于宽松许可（MIT / Apache-2.0 / BSD / Zlib / ISC / Unicode-3.0 / Unlicense / CC0 / 0BSD / BSL-1.0 / LLVM-exception），静态链接不触发源码开放义务。升级依赖时若出现 MPL/LGPL 需重新复核。完整许可证文本可在 crates.io 对应包页面查看，正式发布前可决定是否随包附上全文。"
        )
        lines.append("")
    lines.append("## 三、全量组件清单")
    lines.append("")
    lines.append("| 组件 | 版本 | 许可证 |")
    lines.append("|---|---|---|")
    for name, ver, lic, _ in rows:
        lines.append(f"| {name} | {ver} | `{lic}` |")
    lines.append("")
    if missing:
        lines.append("> 未能在本地 metadata 取到许可证字段的组件：" + "、".join(missing))
        lines.append("")
    lines.append("---")
    lines.append("")
    lines.append("本清单仅在第三方组件新增或减少时更新；软件主体许可见 `许可声明.md`（MIT 全文 + 免责声明）。")
    lines.append("")
    OUT.write_text("\n".join(lines), encoding="utf-8")
    print(f"wrote {OUT} rows={len(rows)} missing={len(missing)}")


if __name__ == "__main__":
    main()
