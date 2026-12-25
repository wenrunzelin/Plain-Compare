#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""CLI 与 MCP 无界面入口端到端回归（0.1.1 起补上）。

## 为什么要单独有这一条

能力层（`pc_core::intent`）与两个前端（`--cli` / `--mcp`）的单元测试只守住
"表与协议处理器"这一层；真 exe 起进程、写盘、读目录、比三档，一直缺一条
可重复跑的黑盒判据（M1 的 s13_verify.py 已过时且不在门禁目录里）。

本脚本全部在独立 `PC_DATA_DIR` 下跑，不碰用户真实配置。守：

1. `--cli` 13 个能力都能出 JSON、退出码 0；错误分支退出码 2 且 stderr 有原因；
2. 写配置真的落盘（注释保留），读回一致；reset 回到全新目录的默认值；
3. 三档比较：`--level` 只接受 1/2/3（0/4/9/非数字必须报错）、同大小同时间不同内容
   在 2/3 档判不同、1 档仍按一档；`--filter` 非法值报错；
4. `--mcp`：initialize / 通知不回 / tools/list 与能力表一致（13 个）/
   tools/call（含对象参数 import_config）/ isError 与 JSON-RPC error 分开 /
   坏 JSON 回 -32700 / ping；MCP 改的配置 CLI 能读到（同一份文件）。

## 用法（先 cargo build -p pc-app；release 版也可用 --exe 指过去）

    python tools/criteria/cli_mcp_verify.py
    python tools/criteria/cli_mcp_verify.py --exe target/release/plaincompare.exe
"""

import argparse
import json
import os
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", ".."))
DEFAULT_EXE = os.path.join(REPO, "target", "debug", "plaincompare.exe")
ROOT = os.path.join(REPO, "target", "cli_mcp_verify")

FAILS = []
PASSES = [0]

CAPS = [
    "get_config",
    "set_config",
    "reset_config",
    "export_config",
    "import_config",
    "compare_result",
    "compare_tree",
    "compare_pair",
    "scan_dir",
    "list_commands",
    "audit_lang",
    "export_lang",
    "get_state",
]


def check(name, ok, detail=""):
    print(("PASS " if ok else "FAIL ") + name + (("  " + str(detail)) if detail else ""))
    if ok:
        PASSES[0] += 1
    else:
        FAILS.append(name)


def run_cli(exe, data_dir, *args):
    env = dict(os.environ, PC_DATA_DIR=data_dir)
    r = subprocess.run(
        [exe, "--cli", *args],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        env=env,
        timeout=60,
    )
    out = None
    if r.returncode == 0:
        try:
            out = json.loads(r.stdout)
        except Exception:
            out = None
    return r, out


def run_mcp(exe, data_dir, lines):
    env = dict(os.environ, PC_DATA_DIR=data_dir)
    payload = "".join(
        (ln if isinstance(ln, str) else json.dumps(ln, ensure_ascii=False)) + "\n"
        for ln in lines
    )
    r = subprocess.run(
        [exe, "--mcp"],
        input=payload,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        env=env,
        timeout=60,
    )
    outs = []
    for ln in r.stdout.splitlines():
        ln = ln.strip()
        if ln:
            try:
                outs.append(json.loads(ln))
            except Exception:
                outs.append({"_bad_line": ln})
    return r, outs


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--exe", default=DEFAULT_EXE)
    args = ap.parse_args()
    exe = args.exe if os.path.isabs(args.exe) else os.path.join(REPO, args.exe)
    if not os.path.exists(exe):
        print("找不到 %s（先 cargo build -p pc-app）" % exe)
        return 2

    if os.path.isdir(ROOT):
        shutil.rmtree(ROOT)
    data = os.path.join(ROOT, "data")
    data_fresh = os.path.join(ROOT, "data_fresh")
    a = os.path.join(ROOT, "a")
    b = os.path.join(ROOT, "b")
    os.makedirs(a)
    os.makedirs(b)

    # 同一时间、同大小、内容不同的两对文件；mtime 刻意对齐，一档才看不出差异
    # 一律二进制写：Windows 文本模式会把 \n 换成 \r\n，大小与字节比较都对不上预期
    for side, path in (("a", a), ("b", b)):
        with open(os.path.join(path, "same.txt"), "wb") as fh:
            fh.write(b"content-same\n")
    with open(os.path.join(a, "diff.txt"), "wb") as fh:
        fh.write(b"AAAA\n")
    with open(os.path.join(b, "diff.txt"), "wb") as fh:
        fh.write(b"BBBB\n")
    t = os.path.getmtime(os.path.join(a, "diff.txt"))
    os.utime(os.path.join(b, "diff.txt"), (t, t))
    with open(os.path.join(a, "left_only.txt"), "wb") as fh:
        fh.write(b"x\n")
    with open(os.path.join(b, "right_only.txt"), "wb") as fh:
        fh.write(b"y\n")

    # ---------------- CLI：配置类 ----------------
    r, out = run_cli(exe, data, "get_config", "--key", "ui.theme")
    check("cli.get_config", r.returncode == 0 and bool(out and out.get("value")), r.stderr.strip()[:80])
    theme0 = out.get("value") if out else None

    r, out = run_cli(exe, data, "get_config")
    check(
        "cli.get_config_all",
        r.returncode == 0 and bool(out and isinstance(out.get("values"), dict) and len(out["values"]) >= 15),
    )

    r, _ = run_cli(exe, data, "set_config", "--key", "ui.theme", "--value", "neon")
    check(
        "cli.set_config_bad_value_exit2",
        r.returncode == 2 and "Plain Compare:" in r.stderr,
        r.stderr.strip()[:80],
    )

    r, _ = run_cli(exe, data, "get_config", "--key", "no.such")
    check("cli.unknown_key_exit2", r.returncode == 2, r.stderr.strip()[:80])

    r, _ = run_cli(exe, data, "nope")
    check(
        "cli.unknown_capability_exit2",
        r.returncode == 2 and "可用" in r.stderr,
        r.stderr.strip()[:80],
    )

    r, _ = run_cli(exe, data, "get_config", "--key")
    check("cli.missing_value_exit2", r.returncode == 2, r.stderr.strip()[:80])

    r, out = run_cli(exe, data, "set_config", "--key", "log.keep_days", "--value", "45")
    cfg_path = os.path.join(data, "config.toml")
    body = open(cfg_path, encoding="utf-8").read() if os.path.exists(cfg_path) else ""
    check("cli.set_config_saved", r.returncode == 0 and out and out.get("saved") is True, out)
    check("cli.set_config_written", "keep_days = 45" in body)
    check("cli.set_config_keeps_comments", body.count("#") >= 20, body.count("#"))
    r, out = run_cli(exe, data, "get_config", "--key", "log.keep_days")
    check("cli.set_config_read_back", r.returncode == 0 and out and out.get("value") == "45", out)

    r, out = run_cli(exe, data, "export_config")
    exported = None
    if r.returncode == 0 and out:
        try:
            exported = json.loads(out["json"])
        except Exception:
            exported = None
    check("cli.export_config", bool(exported) and str(exported.get("format")) == "3", out and out.get("json", "")[:40])

    r, out = run_cli(exe, data, "import_config", "--json", json.dumps(exported or {}))
    check("cli.import_config", r.returncode == 0 and out and out.get("saved") is True and out.get("imported", 0) > 0, out)

    r, out = run_cli(exe, data, "reset_config")
    check("cli.reset_config", r.returncode == 0 and out and out.get("saved") is True, out)
    r, out = run_cli(exe, data, "get_config", "--key", "log.keep_days")
    _, fresh = run_cli(exe, data_fresh, "get_config", "--key", "log.keep_days")
    check(
        "cli.reset_config_restores_default",
        r.returncode == 0 and out and fresh and out.get("value") == fresh.get("value"),
        (out or {}).get("value"),
    )

    r, out = run_cli(exe, data, "list_commands")
    cmds = (out or {}).get("commands") or []
    theme_cmd = next((c for c in cmds if c.get("id") == "toggle_theme"), None)
    check(
        "cli.list_commands",
        r.returncode == 0 and len(cmds) > 50 and bool(theme_cmd) and theme_cmd.get("binding") == "ctrl-shift-t",
        len(cmds),
    )

    r, out = run_cli(exe, data, "audit_lang")
    check(
        "cli.audit_lang",
        r.returncode == 0
        and out
        and out.get("keys_zh") == out.get("keys_en")
        and out.get("only_in_zh") == []
        and out.get("only_in_en") == []
        and out.get("suspicious") == []
        and out.get("empty") == [],
        out,
    )
    lang_keys = out.get("keys_zh") if out else None

    lang_out = os.path.join(ROOT, "zh-CN.lang")
    r, out = run_cli(exe, data, "export_lang", "--tag", "zh-CN", "--path", lang_out)
    check(
        "cli.export_lang",
        r.returncode == 0
        and out
        and out.get("keys") == lang_keys
        and out.get("parse_issues") == 0
        and os.path.exists(lang_out)
        and open(lang_out, encoding="utf-8").read().startswith("# Plain Compare language file"),
        out and out.get("keys"),
    )
    r, _ = run_cli(exe, data, "export_lang", "--tag", "xx-XX", "--path", lang_out + ".bad")
    check("cli.export_lang_bad_tag_exit2", r.returncode == 2, r.stderr.strip()[:80])

    r, out = run_cli(exe, data, "get_state")
    check(
        "cli.get_state",
        r.returncode == 0
        and out
        and os.path.normcase(out.get("config_path", "")).startswith(os.path.normcase(data))
        and out.get("state") == {"absent": True},
        out and out.get("state"),
    )

    # ---------------- CLI：目录与比较类 ----------------
    r, out = run_cli(exe, data, "scan_dir", "--path", a)
    by_name = {e["name"]: e for e in (out or {}).get("entries", [])}
    check(
        "cli.scan_dir",
        r.returncode == 0
        and out
        and out.get("read_failed") is False
        and out.get("count") == 3
        and by_name.get("diff.txt", {}).get("size") == 5
        and by_name.get("diff.txt", {}).get("is_dir") is False,
        out and out.get("count"),
    )
    r, out = run_cli(exe, data, "scan_dir", "--path", os.path.join(ROOT, "nope"))
    check(
        "cli.scan_dir_missing_reports_read_failed",
        r.returncode == 0 and out and out.get("read_failed") is True,
        out,
    )

    r, out = run_cli(exe, data, "compare_pair", "--left", a, "--right", b)
    stats = (out or {}).get("stats") or {}
    check(
        "cli.compare_pair",
        r.returncode == 0
        and stats.get("both") == 2
        and stats.get("left_only") == 1
        and stats.get("right_only") == 1
        and stats.get("conflicts") == 0
        and stats.get("rows") == 4,
        stats,
    )

    def row(out, name):
        return next((x for x in (out or {}).get("rows", []) if x.get("left") == name), None)

    r1, o1 = run_cli(exe, data, "compare_result", "--left", a, "--right", b, "--level", "1")
    r2, o2 = run_cli(exe, data, "compare_result", "--left", a, "--right", b, "--level", "2")
    r3, o3 = run_cli(exe, data, "compare_result", "--left", a, "--right", b, "--level", "3")
    check(
        "cli.compare_result_level1",
        r1.returncode == 0 and o1 and o1.get("level") == "fast"
        and (row(o1, "diff.txt") or {}).get("status") == "same",
    )
    check(
        "cli.compare_result_level2_differs",
        r2.returncode == 0 and o2 and o2.get("level") == "crc32"
        and (row(o2, "diff.txt") or {}).get("status") == "special"
        and (row(o2, "same.txt") or {}).get("resolution") == "full",
    )
    check(
        "cli.compare_result_level3_differs",
        r3.returncode == 0 and o3 and o3.get("level") == "md5"
        and (row(o3, "diff.txt") or {}).get("status") == "special"
        and (row(o3, "same.txt") or {}).get("resolution") == "full"
        and (row(o3, "same.txt") or {}).get("level_used") == 3,
    )
    for bad in ("0", "4", "9", "abc"):
        r, _ = run_cli(exe, data, "compare_result", "--left", a, "--right", b, "--level", bad)
        check(
            "cli.compare_result_bad_level_%s_exit2" % bad,
            r.returncode == 2 and "level: must be 1, 2 or 3" in r.stderr,
            r.stderr.strip()[:70],
        )
    r, _ = run_cli(exe, data, "compare_tree", "--left", a, "--right", b, "--level", "7")
    check("cli.compare_tree_bad_level_exit2", r.returncode == 2, r.stderr.strip()[:70])
    r, _ = run_cli(exe, data, "compare_result", "--left", a)
    check("cli.compare_result_missing_right_exit2", r.returncode == 2 and "right" in r.stderr, r.stderr.strip()[:70])

    r, out = run_cli(exe, data, "compare_tree", "--left", a, "--right", b, "--filter", "differences")
    counts = (out or {}).get("counts") or {}
    check(
        "cli.compare_tree",
        r.returncode == 0
        and counts.get("filter") == "differences"
        and counts.get("left_only") == 1
        and counts.get("right_only") == 1
        and counts.get("total") == 2
        and len((out or {}).get("tree") or []) == 4
        and len((out or {}).get("flat") or []) == 2,
        counts,
    )
    r, _ = run_cli(exe, data, "compare_tree", "--left", a, "--right", b, "--filter", "no-such-filter")
    check("cli.compare_tree_bad_filter_exit2", r.returncode == 2, r.stderr.strip()[:70])

    # ---------------- MCP ----------------
    r, out = run_cli(exe, data, "export_config")
    exported_obj = json.loads(out["json"]) if out else {}
    reqs = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": 2, "method": "ping"},
        {"jsonrpc": "2.0", "id": 3, "method": "tools/list"},
        {"jsonrpc": "2.0", "id": 4, "method": "tools/call",
         "params": {"name": "get_config", "arguments": {"key": "ui.theme"}}},
        {"jsonrpc": "2.0", "id": 5, "method": "tools/call",
         "params": {"name": "set_config", "arguments": {"key": "log.keep_days", "value": 42}}},
        {"jsonrpc": "2.0", "id": 6, "method": "tools/call",
         "params": {"name": "set_config", "arguments": {"key": "ui.theme", "value": "neon"}}},
        {"jsonrpc": "2.0", "id": 7, "method": "tools/call",
         "params": {"name": "nope", "arguments": {}}},
        {"jsonrpc": "2.0", "id": 8, "method": "tools/call", "params": {"arguments": {}}},
        {"jsonrpc": "2.0", "id": 9, "method": "no/such/method"},
        {"jsonrpc": "2.0", "id": 10, "method": "tools/call",
         "params": {"name": "compare_result", "arguments": {"left": a, "right": b, "level": "3"}}},
        "not-json",
    ]
    r, outs = run_mcp(exe, data, reqs)
    by_id = {o.get("id"): o for o in outs if o.get("id") is not None}
    check("mcp.process_exits_cleanly", r.returncode == 0, r.stderr.strip()[:80])
    # 10 条带 id 的请求 + 1 条坏 JSON（id=null）；通知不回
    check("mcp.one_response_per_request_no_notification", len(outs) == 11 and len(by_id) == 10, len(outs))
    check("mcp.bad_json_parse_error", any(o.get("id") is None and o.get("error", {}).get("code") == -32700 for o in outs), outs[-1:])

    init = (by_id.get(1) or {}).get("result") or {}
    check(
        "mcp.initialize",
        init.get("protocolVersion") == "2024-11-05"
        and init.get("capabilities", {}).get("tools") is not None
        and init.get("serverInfo", {}).get("name") == "plain-compare",
        init.get("serverInfo"),
    )
    check("mcp.ping", (by_id.get(2) or {}).get("result") == {}, by_id.get(2))

    tools = ((by_id.get(3) or {}).get("result") or {}).get("tools") or []
    names = sorted(t.get("name") for t in tools)
    check("mcp.tools_list_matches_capabilities", names == sorted(CAPS), (len(tools), names[:3]))
    set_tool = next((t for t in tools if t.get("name") == "set_config"), {})
    get_tool = next((t for t in tools if t.get("name") == "get_config"), {})
    check(
        "mcp.tool_schema",
        set(set_tool.get("inputSchema", {}).get("required") or []) == {"key", "value"}
        and set_tool.get("annotations", {}).get("readOnlyHint") is False
        and get_tool.get("annotations", {}).get("readOnlyHint") is True
        and all("inputSchema" in t and "annotations" in t for t in tools),
    )

    def call_result(i):
        return (by_id.get(i) or {}).get("result") or {}

    c4 = call_result(4)
    check(
        "mcp.call_get_config",
        c4.get("isError") is False and theme0 in c4.get("content", [{}])[0].get("text", ""),
    )
    c5 = call_result(5)
    check("mcp.call_set_config", c5.get("isError") is False and '"saved": true' in c5.get("content", [{}])[0].get("text", ""))
    c6 = call_result(6)
    check("mcp.tool_failure_is_error", c6.get("isError") is True, c6.get("content", [{}])[0].get("text", "")[:50])
    c7 = call_result(7)
    check("mcp.unknown_tool_is_error_not_protocol", c7.get("isError") is True and by_id.get(7, {}).get("error") is None)
    check("mcp.tool_call_missing_name", (by_id.get(8) or {}).get("error", {}).get("code") == -32602)
    check("mcp.unknown_method", (by_id.get(9) or {}).get("error", {}).get("code") == -32601)

    c10 = call_result(10)
    try:
        cr = json.loads(c10.get("content", [{}])[0].get("text", "{}"))
    except Exception:
        cr = {}
    check(
        "mcp.call_compare_result",
        c10.get("isError") is False and cr.get("level") == "md5"
        and (next((x for x in cr.get("rows", []) if x.get("left") == "diff.txt"), {}) or {}).get("status") == "special",
    )
    # 两个前端写的是同一份配置：MCP 改成 42，CLI 必须读到 42
    r, out = run_cli(exe, data, "get_config", "--key", "log.keep_days")
    check("mcp_and_cli_share_config", r.returncode == 0 and out and out.get("value") == "42", out)

    # 对象参数（MCP 的 arguments 值可以是整个 JSON 对象）另开一次会话验证，
    # 免得 import_config 把上面刚设的 keep_days 又盖回去
    reqs2 = [{"jsonrpc": "2.0", "id": 1, "method": "tools/call",
              "params": {"name": "import_config", "arguments": {"json": exported_obj}}}]
    r, outs = run_mcp(exe, data, reqs2)
    imp = {}
    if outs:
        c = outs[0].get("result") or {}
        try:
            imp = json.loads(c.get("content", [{}])[0].get("text", "{}"))
        except Exception:
            imp = {}
        check("mcp.call_import_config_object_arg", c.get("isError") is False and imp.get("saved") is True, imp)
    else:
        check("mcp.call_import_config_object_arg", False, "no response")

    print("\n结果：%d 通过 / %d 失败" % (PASSES[0], len(FAILS)))
    if FAILS:
        print("失败项：" + ", ".join(FAILS))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
