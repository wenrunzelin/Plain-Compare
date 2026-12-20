#!/usr/bin/env python
# -*- coding: utf-8 -*-
"""文件操作全异步化判据（2026-12-19）。

静态核对「UI 交互路径的磁盘 IO 都经后台线程、主线程只做开始/装回」以及关键守卫存在：
  A. 文本页：异步两段式 API 存在（pc-platform PageSession + pc-ui TextPage/TextView），
     async_io.rs 的打开/重载/保存/心跳均用 background_executor，且带 load_gen/io_busy 守卫；
     dump_mode 同步分支保留（快照终态）。
  B. 文件夹页：预演/重命名/分段刷新走后台；path 校验异步协调器存在。
  C. 入口：拖入类型探测、地址栏提交、会话编辑窗校验、打开/换会话路径校验走后台。
  D. 会话生命周期：关闭归档 / 分离交接单 / 配置落盘 / 语言包重载走后台。
  E. 系统文件选择框全异步（双保险）。
  F. 仅允许的同步点：dump_mode 分支、启动装配/退出落盘、诊断 trace——脚本清单列出。

用法：python tools/criteria/async_fs_verify.py
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "crates" / "pc-ui" / "src"
fails = []


def read(rel):
    return (ROOT / rel).read_text(encoding="utf-8")


def need(rel, *needles):
    text = read(rel)
    for n in needles:
        if n not in text:
            fails.append(f"{rel} 缺少：{n}")


def code_only(text):
    return "\n".join(
        line for line in text.splitlines() if not line.lstrip().startswith("//")
    )


# A. 文本页异步两段式
need(
    "crates/pc-platform/src/text/page_session.rs",
    "pub struct PreparedOpen",
    "pub fn build_open",
    "pub struct ReloadBatchJob",
    "pub fn begin_reload_batch",
    "pub fn finish_reload_batch",
    "pub struct SaveJob",
    "pub fn begin_save",
    "pub fn finish_save",
    "pub struct HeartbeatJob",
    "pub fn heartbeat_job",
)
need(
    "crates/pc-ui/src/text/async_io.rs",
    "pub(crate) fn open_text_live(",
    "pub(crate) fn reload_text_sides(",
    "pub(crate) fn save_text_side_live(",
    "pub(crate) fn text_heartbeat_tick(",
    "pub(crate) fn save_dirty_text_sides_then(",
    "if self.dump_mode",
)
async_io_code = code_only(read("crates/pc-ui/src/text/async_io.rs"))
if async_io_code.count("background_executor().spawn") < 4:
    fails.append("text/async_io.rs 后台 spawn 数量不足（打开/重载/保存探测/写盘/心跳/初始并发）")
need(
    "crates/pc-ui/src/text/view/page.rs",
    "io_busy: bool",
    "if self.io_busy",
    "pub fn install_prepared_open",
    "pub fn finish_reload_batch",
    "pub fn finish_save",
    "pub fn heartbeat_job",
)
need(
    "crates/pc-ui/src/text/shell_state.rs",
    "pub(in crate::text) load_gen: u64",
    "pub(in crate::text) loading: Option<SessionId>",
    "pub(in crate::text) saves: HashMap<SessionId, PendingSaves>",
    "enum AfterSave",
    "ReloadVerify { doc: SessionId, sides: Vec<usize> }",
    "CloseSession(SessionId)",
)
# 同步实现只保留给 dump/单测；调度器在 async_io.rs
shell_text = read("crates/pc-ui/src/text/shell.rs")
for fn in (
    "open_text_live_sync",
    "reload_text_sides_sync",
    "save_text_side_live_sync",
    "text_heartbeat_tick_sync",
):
    if f"fn {fn}(" not in shell_text:
        fails.append(f"text/shell.rs 缺少同步路径 {fn}（dump 模式用）")

# B. 文件夹页预演/重命名/分段刷新 + 校验协调器
align_code = code_only(read("crates/pc-ui/src/folder/ops/align_ops.rs"))
if "route_preview(" in align_code:
    fails.append("folder/ops/align_ops.rs 仍走同步预演路由 route_preview")
if align_code.count("background_executor().spawn") < 3:
    fails.append("folder/ops/align_ops.rs 后台 spawn 不足（粘贴/删除预演 + 重命名）")
if "intent::submit_rename" not in align_code:
    fails.append("folder/ops/align_ops.rs 缺重命名提交")
need(
    "crates/pc-ui/src/folder/page/refresh.rs",
    "fn start_scoped_refresh",
    "background_executor().spawn",
    "fn finish_scoped_refresh",
)
need(
    "crates/pc-ui/src/folder/page/validate.rs",
    "pub(crate) enum AfterValidate",
    "pub(crate) fn start_doc_validation",
    "background_executor().spawn",
    "fn finish_doc_validation",
)
need(
    "crates/pc-ui/src/folder/page/doc.rs",
    "pub(in crate::folder) probing: bool",
    "pub(in crate::folder) validate_gen: u64",
    "pub(crate) fn compute_validation",
    "pub(crate) fn apply_validation",
    "pub(crate) fn set_sides_raw",
    "pub(crate) fn set_side_raw",
    "pub(crate) fn swap_raw",
)

# C. 入口异步
sql = code_only(read("crates/pc-ui/src/app/shell_ops.rs"))
if "background_executor().spawn" not in sql:
    fails.append("app/shell_ops.rs 拖入类型探测未异步")
need("crates/pc-ui/src/app/address.rs", "fn finish_commit_addr", "background_executor().spawn")
need("crates/pc-ui/src/session/ops/editor/mod.rs", "fn refresh_validation", "background_executor().spawn")
need("crates/pc-ui/src/session/session_shell.rs", "start_doc_validation")
need(
    "crates/pc-ui/src/session/session_shell.rs",
    "apply_open_async",
    "apply_open_sync",
    "apply_edit_update",
)
need("crates/pc-ui/src/folder/page.rs", "swap_raw()")

# D. 会话生命周期 / 配置
flows = code_only(read("crates/pc-ui/src/session/controller/flows.rs"))
if flows.count("background_executor()\n        .spawn") + flows.count("background_executor().spawn") < 2:
    fails.append("session/controller/flows.rs 分离交接单/关闭归档未同时异步")
# `save_config_async` 收在 shell_cmd.rs（工程纪律：config_host 不依赖 Shell，见层检条目）；
# config_host 只持可 Send+Sync 的保存/语言通道。
need("crates/pc-ui/src/app/config_host.rs", "Arc<dyn Fn(&Settings) -> Result<(), String> + Send + Sync>", "load_lang")
need("crates/pc-ui/src/app/shell_cmd.rs", "pub(crate) fn save_config_async", "background_executor().spawn")

# G. 真实异步快照（判据默认不再走 dump_mode 同步旁路，2026-12-19）
main = read("crates/pc-app/src/main.rs")
need("crates/pc-app/src/main.rs", '"--dump-state" | "--dump-state-async"', '"--dump-state-sync"', "dump_async = true;", "dump_async = false;")
need("crates/pc-ui/src/app/run.rs", "dump_state_to.is_some() && !dump_async", "begin_async_dump(", "pub dump_async: bool")
need(
    "crates/pc-ui/src/app/async_dump.rs",
    "async-dump:start",
    "async-dump:done",
    "fn run_async_dump_step",
    "fn dispatch_diag_in_shell",
    "Duration::from_secs(60)",
)
need(
    "crates/pc-ui/src/app/async_state.rs",
    "pub(crate) fn pending_async_enter",
    "pub(crate) fn pending_async_leave",
    "pub(crate) fn async_busy",
    "tree_jobs_busy()",
    "text_view_ref()",
    "is_running()",
)
# 预演/改名/分段刷新/分离/配置这些"壳层里看不出来"的后台任务必须有成对计数；
# 三个操作窗执行段用实体查询（不另存忙标志）。
for rel, needle in [
    ("crates/pc-ui/src/folder/ops/copy_ops.rs", "pending_async_enter"),
    ("crates/pc-ui/src/folder/ops/align_ops.rs", "pending_async_enter"),
    ("crates/pc-ui/src/folder/page/refresh.rs", "pending_async_enter"),
    ("crates/pc-ui/src/session/controller/flows.rs", "pending_async_enter"),
]:
    need(rel, needle, "pending_async_leave")
need("crates/pc-ui/src/folder/ops/copy_dialog.rs", "fn is_running")
need("crates/pc-ui/src/folder/ops/align_dialog.rs", "fn is_running")
need("crates/pc-ui/src/folder/ops/exact_dialog/mod.rs", "fn is_running")
# 界面诊断走真实异步入口（展开/折叠、过滤、刷新），不再在界面模式调同步投影
need(
    "crates/pc-ui/src/folder/page/diag.rs",
    "self.refresh_now(cx);",
    "self.start_projection_keep(cx);",
    "self.set_filter(f, cx);",
)
# 判据脚本默认使用 --dump-state（异步）；只有对照实验可以显式用 --dump-state-sync
for p in sorted((ROOT / "tools" / "criteria").glob("*.py")):
    if p.name in ("async_fs_verify.py", "async_accept_verify.py"):
        continue
    txt = p.read_text(encoding="utf-8")
    if "--dump-state-sync" in txt:
        fails.append(f"{p.name} 使用了旧同步旁路 --dump-state-sync（判据应默认走异步）")

# E. 系统文件选择框全异步（双保险）
PICK = re.compile(r"pc_platform::picker::pick_(?:file|folder)\s*\(")
for p in SRC.rglob("*.rs"):
    if p.name.endswith("tests.rs"):
        continue
    lines = p.read_text(encoding="utf-8").splitlines()
    for i, line in enumerate(lines):
        if PICK.search(line):
            window = "\n".join(lines[max(0, i - 10) : i + 1])
            if "background_executor" not in window or ".spawn(" not in window:
                fails.append(f"{p.relative_to(ROOT)}:{i + 1} 疑似同步弹系统选择框")

# F. 仅允许的同步点清单（只做提示，不判失败）
print("允许保留同步 IO 的位置（非 UI 交互路径）：")
print("  · dump_mode 同步分支（仅 --dump-state-sync / 诊断同步口径；默认 --dump-state 走真实异步路径）")
print("  · pc-app 启动装配读 config/state/lang/CLI 与退出 save_state（进程生命周期）")
print("  · 诊断 trace 追加写（PC_TRACE）与 dump 快照写盘")
print("  · 单元测试/临时夹具")

if fails:
    print(f"文件操作全异步化判据：{len(fails)} 项失败")
    for f in fails:
        print("  ✗", f)
    sys.exit(1)

print("文件操作全异步化判据：全过（文本/文件夹/校验/入口/生命周期/配置/系统选择框）")
