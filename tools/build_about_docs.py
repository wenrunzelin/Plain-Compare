#!/usr/bin/env python3
"""把 docs/about/*.md 渲染成 HTML，再用 Edge headless 打印成 PDF 到 resources/about/。

用法：python tools/build_about_docs.py
依赖：Windows 自带 Microsoft Edge（msedge.exe）。
"""
from __future__ import annotations

import html
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "docs" / "about"
OUT = ROOT / "resources" / "about"

EDGE_CANDIDATES = [
    Path(r"C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe"),
    Path(r"C:/Program Files/Microsoft/Edge/Application/msedge.exe"),
]

DOCS = [
    # 帮助手册与技术手册随版本更新（文件名带版本号）
    ("帮助手册.md", "PlainCompare-Help-0.1.2-zh-CN.pdf"),
    ("技术手册.md", "PlainCompare-TechManual-0.1.2-zh-CN.pdf"),
    # 许可与第三方组件许可不随版本变化（文件名与正文都不带版本号/构建日期）
    ("许可声明.md", "PlainCompare-License.pdf"),
    ("第三方组件许可.md", "PlainCompare-ThirdPartyLicenses.pdf"),
]

CSS = """
@page { size: A4; margin: 17mm 16mm 18mm 16mm; }
* { box-sizing: border-box; }
body { font-family: "Microsoft YaHei", "Segoe UI", "PingFang SC", sans-serif;
       font-size: 10.2pt; line-height: 1.68; color: #1f2933; margin: 0; }
h1 { font-size: 22pt; margin: 0 0 6pt 0; color: #14324a; letter-spacing: .3pt; }
h1 + p { margin-top: 0; }
h2 { font-size: 15pt; margin: 20pt 0 7pt 0; padding-bottom: 3pt;
     border-bottom: 1.2px solid #c9d6e2; color: #14324a; page-break-after: avoid; }
h3 { font-size: 12pt; margin: 14pt 0 5pt 0; color: #1d4e6b; page-break-after: avoid; }
h4 { font-size: 10.6pt; margin: 11pt 0 4pt 0; color: #24506b; page-break-after: avoid; }
p { margin: 4pt 0; }
ul, ol { margin: 4pt 0 6pt 0; padding-left: 20pt; }
li { margin: 2pt 0; }
li > ul, li > ol { margin: 2pt 0; }
strong { color: #102a3c; }
code { font-family: Consolas, "Cascadia Mono", monospace; font-size: 9.2pt;
       background: #f1f4f8; padding: 0 2.5pt; border-radius: 2px; }
pre { font-family: Consolas, "Cascadia Mono", monospace; font-size: 8.8pt;
      line-height: 1.5; background: #f6f8fa; border: 1px solid #dde4ec;
      border-radius: 3px; padding: 8pt 10pt; white-space: pre-wrap;
      word-break: break-word; page-break-inside: avoid; }
pre code { background: none; padding: 0; font-size: 8.8pt; }
blockquote { margin: 8pt 0; padding: 6pt 10pt; background: #f5f8fb;
             border-left: 3px solid #7fa7c4; color: #334e68; }
table { border-collapse: collapse; width: 100%; margin: 6pt 0 10pt 0;
        font-size: 9pt; line-height: 1.5; }
th, td { border: 0.6px solid #c8d3de; padding: 3.5pt 5pt; text-align: left;
         vertical-align: top; word-break: break-word; }
th { background: #eaf0f6; color: #14324a; font-weight: 600; }
tr { page-break-inside: avoid; }
hr { border: none; border-top: 1px solid #d7dfe8; margin: 14pt 0; }
a { color: #145a86; text-decoration: none; }
"""


def inline(text: str) -> str:
    out = html.escape(text)
    out = re.sub(r"`([^`]+)`", r"<code>\1</code>", out)
    out = re.sub(r"\*\*([^*]+)\*\*", r"<strong>\1</strong>", out)
    out = re.sub(r"\[([^\]]+)\]\(([^)]+)\)", r"<a href=\"\2\">\1</a>", out)
    return out


def split_table_row(line: str) -> list[str]:
    s = line.strip()
    if s.startswith("|"):
        s = s[1:]
    if s.endswith("|"):
        s = s[:-1]
    return [c.strip() for c in s.split("|")]


def is_table_sep(line: str) -> bool:
    s = line.strip()
    return bool(s) and set(s) <= set("|-: ") and "-" in s


def render_md(md: str) -> str:
    lines = md.splitlines()
    out: list[str] = []
    i = 0
    para: list[str] = []
    list_stack: list[str] = []  # 'ul' / 'ol'

    def flush_para() -> None:
        nonlocal para
        if para:
            joined = " ".join(x.strip() for x in para)
            out.append(f"<p>{inline(joined)}</p>")
            para = []

    def close_lists() -> None:
        nonlocal list_stack
        while list_stack:
            out.append(f"</{list_stack.pop()}>")

    while i < len(lines):
        raw = lines[i]
        line = raw.rstrip("\n")
        stripped = line.strip()

        if stripped.startswith("```"):
            flush_para()
            close_lists()
            i += 1
            buf = []
            while i < len(lines) and not lines[i].strip().startswith("```"):
                buf.append(lines[i])
                i += 1
            i += 1  # skip closing fence
            out.append("<pre><code>" + html.escape("\n".join(buf)) + "</code></pre>")
            continue

        if not stripped:
            flush_para()
            # 空行后若不再是列表项，就把列表关掉，避免后续段落被塞进 <ul>。
            j = i + 1
            while j < len(lines) and not lines[j].strip():
                j += 1
            nxt = lines[j] if j < len(lines) else ""
            if list_stack and not re.match(r"^\s*(?:[-*]|\d+\.)\s+", nxt):
                close_lists()
            i += 1
            continue

        if stripped.startswith("#"):
            flush_para()
            close_lists()
            m = re.match(r"^(#{1,6})\s+(.*)$", stripped)
            if m:
                lvl = len(m.group(1))
                out.append(f"<h{lvl}>{inline(m.group(2))}</h{lvl}>")
                i += 1
                continue

        if stripped in ("---", "***", "___"):
            flush_para()
            close_lists()
            out.append("<hr>")
            i += 1
            continue

        # table
        if stripped.startswith("|") and i + 1 < len(lines) and is_table_sep(lines[i + 1]):
            flush_para()
            close_lists()
            header = split_table_row(lines[i])
            i += 2
            rows = []
            while i < len(lines) and lines[i].strip().startswith("|"):
                rows.append(split_table_row(lines[i]))
                i += 1
            out.append("<table><thead><tr>" + "".join(f"<th>{inline(c)}</th>" for c in header) + "</tr></thead><tbody>")
            for r in rows:
                r = r + [""] * (len(header) - len(r))
                out.append("<tr>" + "".join(f"<td>{inline(c)}</td>" for c in r[: len(header)]) + "</tr>")
            out.append("</tbody></table>")
            continue

        if stripped.startswith(">"):
            flush_para()
            close_lists()
            buf = []
            while i < len(lines) and lines[i].strip().startswith(">"):
                buf.append(lines[i].strip()[1:].strip())
                i += 1
            out.append("<blockquote>" + inline(" ".join(buf)) + "</blockquote>")
            continue

        m_ul = re.match(r"^(\s*)[-*]\s+(.*)$", line)
        m_ol = re.match(r"^(\s*)\d+\.\s+(.*)$", line)
        if m_ul or m_ol:
            flush_para()
            kind = "ul" if m_ul else "ol"
            text = (m_ul or m_ol).group(2)
            # 简化：缩进变深压栈，变浅弹栈；同层复用。
            indent = len((m_ul or m_ol).group(1))
            want_depth = indent // 2 + 1
            while len(list_stack) > want_depth:
                out.append(f"</{list_stack.pop()}>")
            while len(list_stack) < want_depth:
                out.append(f"<{kind}>")
                list_stack.append(kind)
            out.append(f"<li>{inline(text)}</li>")
            i += 1
            continue

        # paragraph line
        if list_stack:
            # 连续缩进行视作上一列表项的延续（简化处理）
            out.append(f"<p>{inline(stripped)}</p>")
            i += 1
            continue
        para.append(line)
        i += 1

    flush_para()
    close_lists()
    return "\n".join(out)


def build() -> None:
    edge = next((p for p in EDGE_CANDIDATES if p.exists()), None)
    if not edge:
        sys.exit("msedge.exe not found")
    OUT.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix="pc-about-pdf-"))
    profile = tmp / "profile"
    try:
        for md_name, pdf_name in DOCS:
            src = SRC / md_name
            if not src.exists():
                print(f"skip missing {src}")
                continue
            body = render_md(src.read_text(encoding="utf-8"))
            title = html.escape(md_name.rsplit(".", 1)[0])
            doc = (
                "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\">"
                f"<title>{title}</title><style>{CSS}</style></head><body>"
                f"{body}</body></html>"
            )
            html_path = tmp / (src.stem + ".html")
            html_path.write_text(doc, encoding="utf-8")
            pdf_path = OUT / pdf_name
            args = [
                str(edge),
                "--headless=new",
                "--disable-gpu",
                "--no-pdf-header-footer",
                "--allow-file-access-from-files",
                f"--user-data-dir={profile}",
                f"--print-to-pdf={pdf_path}",
                html_path.resolve().as_uri(),
            ]
            r = subprocess.run(args, capture_output=True, text=True, encoding="utf-8", errors="replace")
            ok = pdf_path.exists() and pdf_path.stat().st_size > 1000
            print(f"{'OK ' if ok else 'FAIL'} {pdf_name} rc={r.returncode} size={pdf_path.stat().st_size if pdf_path.exists() else 0}")
            if not ok:
                print(r.stdout[-500:])
                print(r.stderr[-800:])
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    build()
