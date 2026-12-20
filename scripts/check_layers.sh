#!/usr/bin/env bash
# **层依赖闸门**：不许越层 import。
#
# 用法：scripts/check_layers.sh          # 报告 + 按"棘轮"判定
#       scripts/check_layers.sh --show   # 只报告，不判定
#
# 棘轮：每条规则的当前计数记在 BASELINE 里；**只许降，不许升**。
# 降到 0 之后把 BASELINE 改成 0，从此这条就是硬约束（再出现一个就算破约）。
#
# 为什么用棘轮而不是一步到位：今天 align 还 import lines、model 还 import align
# （都是 S2 要清的）。一步到位会让脚本长期红着、被人忽略；棘轮让"每降一次就锁住"。

set -u
cd "$(dirname "$0")/.." || exit 2

pass=0
fail=0

check() {
  local name="$1" pattern="$2" path="$3" baseline="$4" exclude="${5:-}"
  local n
  # 只数**代码行**：整行注释（`//` / `///` / `//!`）里提到类型名不算越界。
  n=$(grep -rnE "$pattern" --include='*.rs' "$path" 2>/dev/null \
        | { if [ -n "$exclude" ]; then grep -v "$exclude"; else cat; fi; } \
        | grep -vE '^([^:]+:)?[0-9]+:[[:space:]]*//' | wc -l | tr -d ' ')
  if [ "$n" -gt "$baseline" ]; then
    printf '  ✗ %-34s %s（基线 %s，现在 %s）\n' "$name" "越界增加" "$baseline" "$n"
    fail=$((fail + 1))
  elif [ "$n" -lt "$baseline" ]; then
    printf '  ↑ %-34s %s → %s（可以收紧基线了）\n' "$name" "$baseline" "$n"
    pass=$((pass + 1))
  else
    printf '  ✓ %-34s %s\n' "$name" "$n"
    pass=$((pass + 1))
  fi
}

echo "层依赖检查"
# 门面 `aligner.rs` 按契约持 `doc_lines: Arc<Lines>`（唯一允许处）；其余对齐文件不许。
check "对齐（除门面）不许 import 行表" 'text::lines'                 crates/pc-core/src/text/align 15 aligner.rs
check "对齐不许 import 平台/IO"        'pc_platform'                 crates/pc-core/src/text/align   0
check "模型不许 import 对齐"          'text::align'                 crates/pc-core/src/text/model    5
# `view/page.rs` 的 `file_facts` 是壳层要的文件事实窄口（`FileFacts` 透传），不算视图直用行表；
# 其余 view 文件（显示/编辑器/查找/窗口/导航/单行框/刷新）不许碰文件侧契约。
check "视图不许直接用文件侧契约"      'RowText|Persist|FileFacts'   crates/pc-ui/src/text/view 0 'view/page\.rs'
# UI 三块（显示 gpui.rs / 行内编辑器 edit.rs / 查找 find.rs）互不 import：
# 只经 `ViewManager` 内部接口拿快照（`inline_view` / `hit_marks` 等）；总控 `mod.rs` 与刷新序列
# `refresh.rs` 属于装配/调度层，允许直连内部模块。
check "UI 三块互不 import"            'super::(edit|find|gpui)|crate::view::(edit|find|gpui)|use (edit|find|gpui)::|view::(edit|find|gpui)' crates/pc-ui/src/text/view 0 'view/\(mod\|refresh\)\.rs'
check "契约不许出现内部表类型"        'AlignGrid|RowScript'         crates/pc-core/src/text/contract.rs 0
check "契约里不许有左右命名"          '\b(left|right)\b'           crates/pc-core/src/text/contract.rs 0
# 文件夹页四模块越界闸（J-18）：随模块落地逐条收紧到 0（只紧不松）。
check "控制器无 gpui"                  'gpui'                        crates/pc-ui/src/folder/controller 0
check "控制器不碰盘"                   'std::fs'                     crates/pc-ui/src/folder/controller 0
check "树无 gpui"                      'gpui'                        crates/pc-ui/src/folder/tree 0
check "树无 std::fs"                   'std::fs'                     crates/pc-ui/src/folder/tree 0
check "树不读 Settings"                'Settings'                    crates/pc-ui/src/folder/tree 0
check "视图无 gpui"                    'gpui'                        crates/pc-ui/src/folder/view 0
check "视图无 std::fs"                 'std::fs'                     crates/pc-ui/src/folder/view 0
check "视图不调操作入口"               'folder::ops'                 crates/pc-ui/src/folder/view 0
# 窗口/入口按职责归操作模块（O），但纯事务状态机仍无 gpui、可脱离窗口单测。
check "操作纯事务层无 gpui"            'gpui'                        crates/pc-ui/src/folder/ops 0 'align_dialog\.rs\|align_ops\.rs\|copy_dialog\.rs\|copy_ops\.rs\|dialog_run\.rs\|exact_dialog/\|windows\.rs' 
# 会话管理域（SM-08）：库/宿主/操作内核/主页视图互不引用，控制器只协调、不碰盘不通知页级。
check "会话库无 gpui"                  'gpui'                        crates/pc-ui/src/session/catalog 0
check "会话库不碰盘"                   'std::fs'                     crates/pc-ui/src/session/catalog 0
check "会话库不调其他门面/Shell"       'host::|ops::|home::|controller|chrome|Shell' crates/pc-ui/src/session/catalog 0
check "会话宿主不调其他门面"           'catalog::|ops::|home::|controller|chrome' crates/pc-ui/src/session/host 0
check "会话宿主不碰全局槽/盘/剪贴板"   'std::fs|heartbeat|arm_auto_refresh|sync_shortcut|log_mut|\.clip|cx\.' crates/pc-ui/src/session/host 0
check "会话操作内核无 gpui"            'gpui'                        crates/pc-ui/src/session/ops/mod.rs 0
check "会话操作内核不调库/宿主/Shell"  'catalog::|host::|controller|Shell|session_chrome' crates/pc-ui/src/session/ops/mod.rs 0
check "主页视图无 gpui"                'gpui'                        crates/pc-ui/src/session/home/view.rs 0
check "主页视图不碰盘/配置/Shell"      'std::fs|Settings|Shell'      crates/pc-ui/src/session/home/view.rs 0
check "主页视图不调其他门面"           'catalog::|host::|ops::|controller|chrome|session::tabs|home::mod' crates/pc-ui/src/session/home/view.rs 0
check "会话控制器不碰盘"               'std::fs'                     crates/pc-ui/src/session/controller 0
check "会话控制器不直接通知重绘"       'cx\.notify'                  crates/pc-ui/src/session/controller 0
check "会话控制器不引用页级"           'session_chrome|session_tree::|session::tabs|tree_scroll|recent_scroll' crates/pc-ui/src/session/controller 0
check "标签页级不直接写库/宿主/视图"   'catalog\.(add|remove|save|update|move|drop|set_)|host\.(activate|take|reorder|push|detach|insert)|view\.(tree_cursor|tree_menu|tree_collapsed|viewing_home)[[:space:]]*=[^=]|sessions\.|docs\.' crates/pc-ui/src/session/tabs.rs 0
check "树页级不直接写库/宿主/视图"     'catalog\.(add|remove|save|update|move|drop|set_)|host\.(activate|take|reorder|push|detach|insert)|view\.(tree_cursor|tree_menu|tree_collapsed|viewing_home)[[:space:]]*=[^=]|sessions\.|docs\.' crates/pc-ui/src/session/session_tree.rs 0
check "Shell 无会话现场实体字段"       '^\s*(pub(\(crate\))?\s+)?(store|sessions|docs|home_shortcuts|tree_scroll|tree_bar_drag|tree_geom_settled|recent_scroll|recent_bar_drag|recent_geom_settled|tab_drag|tab_hover|tab_bounds|tab_strip_top|tab_strip_bottom|tab_menu)\s*:' crates/pc-ui/src/lib.rs 0
check "无会话中间事件回调接口"         'RuntimeEvent|on_session_report|on_open_result|on_runtime_event' crates/pc-ui/src 0
# Shell 收口（2026-12-19）：配置宿主与页级状态结构归位后不得反向依赖 Shell/磁盘。
check "配置宿主不碰盘/不依赖 Shell"    'std::fs|crate::Shell|\bShell\b' crates/pc-ui/src/app/config_host.rs 0
check "文本壳层状态不依赖 Shell"       'crate::Shell|\bShell\b|std::fs' crates/pc-ui/src/text/shell_state.rs 0


if [ "${1:-}" = "--show" ]; then
  echo "（只报告，不判定）"
  exit 0
fi

if [ "$fail" -gt 0 ]; then
  echo "失败：$fail 条越界增加"
  exit 1
fi
echo "通过：$pass 条"
