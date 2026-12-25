# tools/criteria — 黑盒验收脚本（当前有效门禁组）

这组脚本不是产品代码，是「验收尺子」：启动真实的 `plaincompare.exe`（真窗口、独立的
`PC_DATA_DIR` 数据目录），用 `--dump-state` 异步快照 / `PC_TRACE` 时间线 / 真实文件夹具来断言
行为，不需要人工看界面，也不需要猜坐标。

## 运行前提

- Windows 10+，Python 3（只用标准库）；
- 在仓库根目录先构建被测程序：
  ```bash
  cargo build -p pc-app              # 生成 target/debug/plaincompare.exe
  cargo build --release -p pc-app    # 只有 j12_diag_gate.py 用 release 版
  ```
- 在仓库根目录执行脚本：`python tools/criteria/<脚本>.py`。脚本按仓库相对路径找 exe，
  临时夹具/快照都写在 `target/` 下，不会碰真实用户配置；退出码 0 = 全过。

## 脚本清单

| 脚本 | 守什么 |
|---|---|
| `g1_folder_verify.py` | 文件夹比较页端到端校验（判定/对齐/左右交换/日志/过滤等 41 项） |
| `g2_shared_verify.py` | 文本页与文件夹页共用件（主题/语言/配置/命令/键位/菜单/日志）与两页 smoke 回归 |
| `j08_modal_mutex.py` | 复制 / 粘贴删除 / 精确比较三个操作框同一时刻只能开一个；被拒方留繁忙日志、不写盘 |
| `j12_diag_gate.py` | 诊断分级门控（release 下拒绝写盘/代操作类诊断，只读 `--dump-state` 正常） |
| `cli_mcp_verify.py` | CLI（`--cli` 13 个能力）与 MCP（`--mcp` stdio JSON-RPC）端到端回归（49 项；独立 `PC_DATA_DIR`，debug 默认，可用 `--exe target/release/plaincompare.exe` 测 release 产物） |
| `folder_perf_budget.py` | 文件夹页性能预算（打开 / 投影 / 刷新 / 复制耗时上限，按 trace 时间线量） |
| `s195_perf_budget.py` | 文本页性能/内存预算（打开 128 MB 文本、一屏绘制、1000 脏行保存） |
| `async_accept_verify.py` | 真实异步验收：`--dump-state` 默认走真窗口异步路径（trace 有 `async-dump:start/done`、无同步旁路标记） |
| `async_fs_verify.py` | 文件操作全异步化的静态核对（两段式 API、`load_gen/io_busy`、后台执行点、系统对话框异步等） |
| `sm_session_snapshot.py` + `sm_session_baseline.json` | 会话管理域行为快照：`--check` 对照基线（home/tabs/history/editor 四场景） |
| `sm_session_verify.py` | 会话管理域补充判据（旧字段清零、异步浏览、控制器无 gpui、无中间回调等） |
| `shell_slim_verify.py` | Shell 收口结构棘轮（字段 ≤52、禁回字段、ConfigHost 接线） |
| `foundation_verify.py` | 基座域边界与会话域净化（F-01~F-17：目录正名/PageSession 迁出/三站快捷键/时间格式/交接协议/存量债白名单与引用计数棘轮；含全量单测） |
| `facade_verify.py` | 门面真伪（FA-01~FA-05：内部子模块私有、无穿透路径、门面字段私有、登记门面结构/非空） |
| `facade_debt_verify.py` | 现场字段封装（FD-01~FD-07：`SessionController`/`HomeView` 字段私有、`SessionChrome`/`CompareDoc`/`FolderView` 域内可见、控制器外无直读、`session_shell` 只走文档页门面） |
| `app_split_verify.py` | 应用域拆分与通用件抽取（AS-01~AS-08：33 个产品专有文件已迁出 foundation、白名单清空、app 落位与根重导出、`foundation/form.rs` 通用控件、`foundation/pane.rs` 通用几何） |
| `domain_boundary_verify.py` | 域界收口（DB-01~DB-09：字段私有到域、无 DerefMut/内部 &mut 出口、域外不穿透、CompareDoc/Shell 窄门面名单、SessionChrome 出口、基座不碰业务域、文档口径、样式分发归域） |

## 注意

- 性能预算类脚本（`folder_perf_budget.py` / `s195_perf_budget.py`）要跑几分钟并生成较大夹具；
  它们量的是**稳态值**，首次运行受安全软件扫描影响较大，以预算脚本自带的余量为准。
- `async_fs_verify.py` / `sm_session_verify.py` / `shell_slim_verify.py` / `facade_verify.py` / `facade_debt_verify.py` 是**源码静态检查**，
  不需要先构建 exe；其余脚本需要对应构建产物。
- 本目录只放当前有效的门禁组；开发期间的编号试验脚本不随公开仓分发。
