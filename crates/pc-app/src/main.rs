//! pc-app · 装配层
//!
//! 读配置 → 建主题 → 注入视图 → 跑事件循环。**只有装配与生命周期，不含任何判定。**
//!
//! ⚠ 本 crate 不许 `use gpui`（护栏 G-4）：不靠自觉，靠依赖表里没有 gpui。
//! 开窗点唯一在 `pc_ui::run()`。一旦这里能碰 gpui，绘制逻辑就会顺着「反正也能用」
//! 渗进装配层——而 G-4 是全工程唯一由编译器强制的红线，开口子等于放弃它。

mod cli;
mod mcp;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use pc_core::command::{CommandId, ModuleKind};
use pc_core::config::default_template;
use pc_core::state::StateDoc;
use pc_core::{
    ConfigService, DiagEvent, ErrCode, LangPack, Level, LogPort, LogRegistry, Settings,
};
use pc_platform::LogSink;
use pc_platform::config_io;
use pc_platform::AppLog;

const APP_NAME: &str = "Plain Compare";

/// 用法说明。
///
/// ⚠ 这里是欠账：最终要走 `t(Key)`（S6 建文案层）。护栏 G-3 现在是提示级，
/// 会把这几行中文数进去——那是如实计数，不是漏报。
const HELP: &str = "\
用法: plaincompare [选项]

无界面模式（不开窗口，给脚本与 AI 工具用）:
  --cli <能力> [--参数 值] 执行一次能力并把结果打成 JSON，成功退出码 0、失败 2
                        能力: get_config / set_config / reset_config /
                              export_config / import_config / list_commands /
                              audit_lang / export_lang / get_state /
                              scan_dir / compare_pair / compare_result / compare_tree
  --mcp                 在 stdio 上说 MCP（JSON-RPC 2.0），供 AI 工具调用；
                        tools 列表由同一张能力表生成，与 --cli 一一对应

界面模式（默认）:
  --dump-state <文件>   异步快照：开真窗口走真实异步路径，等后台静止后把视图状态写成 JSON 退出
  --dump-state-sync <文件>  同步快照（旧口径，dump_mode 同步旁路；对照/排障用）
  --diag-paint <帧数>   配合 --dump-state：写快照前强制画这么多帧
                        （软折行、视口尺寸、两栏补高都只在渲染阶段成立）
  --diag-dispatch <命令> 启动后程序化分发一次该命令（验证 keymap -> action 通路）
  --diag-open-pair <左> <右> 启动后程序化开一条会话（判据得先有会话才能验别的）
  --diag-rule <键=值>    配合 --diag-open-pair：给这条会话带一条过滤规则，可重复
                         键：include_files / exclude_files / include_folders / exclude_folders
                         值：分号分隔通配符（例 `exclude_files=*.ttf`）
  --diag-log-lines <条数> 往日志面板灌这么多条假日志（造装不下的场景，正常操作造不出来）
  --diag-tab-menu <下标> 启动后给第 n 个标签开右键菜单（判「菜单贴在哪个位置」用）
  --diag-filter-flyout   启动后把工具栏「差别▾」的下拉摆出来（判「Esc 收不收得掉」用）
  --diag-ctx <行>:<left|right>:<open|reveal|menu>
                         在表格第 N 行、某一列上开右键菜单；带 reveal/menu 时
                         连资源管理器那一项一起走一遍（菜单是自绘的，脚本点不到）
  --diag-side left|right 把目标侧设成这一侧（「选择本侧…」「粘贴落到哪」都要它）
  --diag-big-rows <行数> 往比较页表格灌这么多假行（压十万行下的窗口化与滚动）
  --diag-copy-cancel-after <毫秒> 配合 --diag-copy-run：开始复制后这么多毫秒替用户点「取消」
  --diag-task <次数>     启动后自动跑一次压力任务（验证进度、取消、界面不卡）
  --diag-cancel-after <毫秒> 配合 --diag-task，跑这么多毫秒后自动取消
  --diag-panic          故意触发一次 panic，用于验证崩溃记录（仅调试版）
  --compare-pair <左> <右> 由系统右键菜单调用：直接比较选中的两个文件/文件夹
  --pair-left <路径>     由系统右键菜单调用：把这个路径记为「比较左侧」，不开窗口
  --pair-with <路径>     由系统右键菜单调用：与记住的左侧一起打开比较页
  --register-shell      注册系统右键菜单（安装器调用；需 exe 同目录有 plaincompare_shellext.dll）
  --shell-strategy <值> 配合 --register-shell：win10 / win11 / auto（默认按系统自动识别）
  --unregister-shell    注销系统右键菜单（卸载器调用）
  --version, -V         打印版本
  --help, -h            打印本帮助";

/// 判据脚本会传、但**本阶段还没实现**的诊断口 → 它要吞掉几个值。
///
/// ## 为什么要有这张表
///
/// `tools/criteria/` 里的判据是从旧栈整批拷过来的（35 个脚本、几百条断言）。
/// 它们调用的诊断口有一多半属于还没做的阶段：文本页、分块读、坐标行号、保存闸门。
/// 参数解析若照着"不认识就退出"处理，第一条就 `exit 2`、dump 根本不会写出来——
/// 于是脚本拿到的是「exe 不认识这个参数」，而不是「红在哪一条」。
/// 那既排不出活的清单，也看不出"这条判据在等哪一块代码"。
///
/// 所以把两件事分开：
///
/// - **认识的未实现** → 记账（stderr + `PC_DIAG_UNIMPL`）、继续跑、照样出 dump。
///   断言会因为"视图里没有那一块"而红，那才是真话。
/// - **真写错的参数**（不在表里）→ 照旧报错退出，不留"静默吞掉"的口子。
///
/// ## 怎么退场
///
/// 某一块做完，就把对应几行从表里删掉，让上面真正的解析分支接手。
/// 表里每一条都挂着它是为哪个阶段登记的——删的时候不会误伤。
///
/// ⚠ 值必须吞掉（arity 不能填 0 了事）：`--diag-text-pair <左> <右>` 的路径若漏在
/// 外面，会变成两个位置参数被当成"要比较的一对文件"，启动就去比两份不存在的东西。
const PENDING_DIAG: &[(&str, usize)] = &[
    // 阶段 1 · 页面骨架（整篇驱动）——`--diag-text-pair` 已接（只建空壳，不读盘）
    // 阶段 2 · 对比业务（行内高亮、选区、光标落点）
    ("--diag-text-tip", 1),
    ("--diag-text-edit", 1),
    ("--diag-text-del", 1),
    ("--diag-text-save", 1),
    ("--diag-text-save-ask", 1),
    // 阶段 3 · 基础编辑（点击落点、单元格编辑）
    ("--diag-click", 1),
    ("--diag-cell-edit", 1),
    ("--diag-cell-text", 1),
    ("--diag-line-op", 1),
    // 阶段 4 · 超大文件（分块 / 按需 / 块表 / 回溯 / 滑动 / 坐标 / 跳转）
    ("--diag-huge", 1),
    ("--diag-text-driver", 1),
    ("--diag-text-stream", 0),
    ("--diag-text-back", 1),
    ("--diag-text-cpl", 1),
    ("--diag-text-seek", 0),
    ("--diag-text-seek-frac", 1),
    ("--diag-text-seek-row", 1),
    ("--diag-text-seek-frames", 1),
    ("--diag-text-gap-fill", 1),
    ("--diag-text-cancel-before", 1),
    ("--diag-text-goto", 1),
    ("--diag-text-diff", 1),
    ("--diag-find-repeat", 1),
    ("--diag-goto-enter", 1),
    // 阶段 5 · 编辑保存（保存闸门 / 关窗保存）
    ("--diag-exit-save", 0),
];

/// 试用窗的内置样本文本。
///
/// 刻意带上这几样：中文（字符 ≠ 字节）、TAB 缩进、行尾空格、空行、
/// 一条超长行（试裁切与拖动）、以及几个重复出现的词（试查找与回绕）。
/// 放在装配层（`pc-app`）而不是界面层：界面层不持有一份"样例数据"，
/// 它只负责把给它的行显示出来。
const SAMPLE_EDIT_TEXT: &str = "PlainCompare · 编辑内核试用\n\
\n\
一、定位与选区\n\
  1. 在这一行中间点一下 —— 光标应该落在两个汉字之间\n\
\t2. 这一行以 TAB 开头（试 TAB 不被吞、也不会被换成空格）\n\
  3. 这一行结尾留了三个空格   \n\
  4. 下面是一个空行：\n\
\n\
  5. 这一行很长，用来试拖动选中与右边缘裁切：绝对路径 绝对路径 绝对路径 绝对路径 相对路径 相对路径 相对路径 相对路径 相对路径 长行结尾\n\
\n\
二、选词与选行\n\
  双击「绝对路径」这四个字：应该正好选中这个词（不多不少）\n\
  三击这一行任意处：应该选中整行（含行尾那个换行）\n\
  Shift + 点上面某一行：应该得到一个跨行选区\n\
  拖动鼠标划过三五行：选区应跟着鼠标走，行尾那一小截也该涂上\n\
\n\
三、剪贴板与撤销\n\
  Ctrl+C 复制选中的几行 → 点到最后 → Ctrl+V 粘上来\n\
  Ctrl+X 剪切一段 → Ctrl+Z 撤销一次 → Ctrl+Y 重做\n\
  Ctrl+A 全选 → 直接打字：应该整篇被替换掉\n\
  Ctrl+F 查找「绝对路径」→ 回车下一处，Shift+回车上一处（末尾会绕回开头）\n\
  Ctrl+G 输入行号 → 回车：光标应落在那一行的行首\n\
\n\
（窗口底部那一行会写出光标位置、选了几行几个字、以及上一步做了什么。）\n";

fn main() -> ExitCode {
    // ⚠ 崩溃记录必须早于任何可能 panic 的代码——包括参数解析。
    // 装晚了就会出现"启动就崩、什么都没留下"的最坏情况。
    let exe_dir = pc_platform::exe_dir().unwrap_or_else(|_| PathBuf::from("."));
    // 用户数据（配置 / 现场 / 会话历史）放**用户目录**，不放 exe 旁边。
    // 原来放 exe 同级 = 开发期就是 `target/debug/`：`cargo clean`、换构建、
    // 甚至"收工时清场"都会把用户保存的会话一起删掉（2026-11-04 搭档实报）。
    let data_dir = pc_platform::data_dir();
    pc_platform::migrate_legacy_files(&exe_dir, &data_dir);
    pc_platform::crash::install(data_dir.join("Logs"));

    match run(exe_dir, data_dir) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("{}: {}", APP_NAME, msg);
            ExitCode::from(2)
        }
    }
}

/// `exe_dir` = 程序目录（只用来取随程序走的资源：语言包）；\
/// `data_dir` = 用户数据目录（配置、现场、日志、会话归档）。
///
/// 两者分开是 **2026-11-04 的一条实报教训**：合在一起时，用户数据跟着 `exe` 住在
/// `target/debug/`，一次清场或一次 `cargo clean` 就把会话历史清空。
/// P-06 分级门控：写盘 / 代操作类诊断参数**仅调试构建可用**（release 明确拒绝）。
const WRITE_DIAG_FLAGS: &[&str] = &[
    "--diag-copy-run",
    "--diag-copy-cancel-after",
    "--diag-align-run",
    "--diag-text-save",
    "--diag-text-save-ask",
    "--diag-save-fail",
    "--diag-touch",
    "--diag-shift-orig",
    "--diag-task",
];

/// 参数里是否带了写盘 / 代操作类诊断（返回命中的旗标名）。
fn write_diag_requested(args: &[String]) -> Option<&'static str> {
    for (i, a) in args.iter().enumerate() {
        let name = a.split('=').next().unwrap_or(a);
        if let Some(f) = WRITE_DIAG_FLAGS.iter().find(|f| **f == name) {
            return Some(*f);
        }
        // `--diag-align rename:<新名>` 当场落盘改名（不等 run 旗），同样只许调试构建用；
        // `rename-open` 只进入编辑框、不提交，保持只读。
        if name == "--diag-align" {
            if let Some(v) = args.get(i + 1) {
                if v.starts_with("rename") && !v.starts_with("rename-open") {
                    return Some("--diag-align rename");
                }
            }
        }
    }
    None
}

fn run(exe_dir: PathBuf, data_dir: PathBuf) -> Result<(), String> {
    // 写盘 / 代操作类诊断：release 构建一律拒绝（非零退出、不执行、夹具零改动）。
    #[cfg(not(debug_assertions))]
    {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if let Some(flag) = write_diag_requested(&args) {
            return Err(format!("{flag} 仅调试构建可用"));
        }
    }
    let mut dump_state_to: Option<PathBuf> = None;
    // `--dump-state` 默认走**异步快照**（真实 UI 异步路径 + 静止屏障）；
    // `--dump-state-sync` 保留旧同步旁路（仅用于对照/排障）。
    let mut dump_async = true;
    // **可重复**：判据一次要按顺序跑好几条（先把当前行复制到对侧，再保存）。
    // 收成 `Option` 时后一条会把前一条顶掉，`s82` 的 C 段就永远造不出"脏"。
    let mut diag_dispatch: Vec<CommandId> = Vec::new();
    // 判据里还没实现的那一截诊断口（见 `PENDING_DIAG`）：只记账，不拦启动。
    let mut diag_pending: Vec<String> = Vec::new();
    // `--diag-dispatch` 给了个还没做的命令名：先收着，等参数解析完再判。
    // 判据是"脚本还是人手敲错"，只能看 `--dump-state` 在不在——而它可能排在后面。
    let mut unknown_command: Option<String> = None;
    let mut diag_task: Option<u64> = None;
    let mut diag_cancel_after_ms: Option<u64> = None;
    let mut diag_log_flood: Option<u64> = None;
    // 可重复：每给一次开一条会话（多条标签才测得了拖拽）。
    let mut diag_open_pair: Vec<(String, String)> = Vec::new();
    // 文本空壳会话：只把路径挂上去，页面能画、内容没有。
    let mut diag_text_pair: Vec<(String, String)> = Vec::new();
    let mut diag_stream_all = false;
    let mut diag_chunk_bytes: Option<u64> = None;
    let mut diag_huge_mb: Option<u64> = None;
    let mut diag_save_fail: Option<usize> = None;
    let mut diag_budget_mb: Option<u32> = None;
    let mut diag_budget_answer: Option<bool> = None;
    let mut diag_text_fill: Vec<(usize, usize)> = Vec::new();
    let mut diag_text_dirty: Option<usize> = None;
    let mut diag_type2: Option<(usize, usize, String)> = None;
    let mut diag_missing: Option<usize> = None;
    // **删除并设为缺行**：逗号分隔的行号（一次操作 = 一组撤销）。
    let mut diag_del_missing: Vec<usize> = Vec::new();
    let mut diag_del_missing_right = false;
    let mut diag_insert_row: Option<usize> = None;
    let mut diag_select_rows: Option<(usize, usize)> = None;
    let mut diag_clear_rows: Option<(usize, usize)> = None;
    let mut diag_viewport: Option<(f32, f32)> = None;
    let mut diag_dump_align: Option<std::path::PathBuf> = None;
    let mut diag_missing_right: Option<usize> = None;
    let mut diag_make_editable: Option<usize> = None;
    let mut diag_stale_before_save = false;
    let mut diag_scroll2: Option<usize> = None;
    let mut diag_text_addr: Option<(u32, u32)> = None;
    let mut diag_text_back: Option<usize> = None;
    let mut diag_text_block: Option<usize> = None;
    let mut diag_nav_frac: Option<f32> = None;
    let mut diag_undo: Option<usize> = None;
    let mut diag_redo: Option<usize> = None;
    let mut diag_scroll3: Option<usize> = None;
    let mut diag_edit2: Option<(usize, String)> = None;
    let mut diag_save2 = false;
    let mut diag_bench_tamper: Option<usize> = None;
    let mut diag_bench_open: Vec<usize> = Vec::new();
    let mut diag_bench_commit = false;
    let mut diag_landing: Vec<(usize, usize)> = Vec::new();
    let mut diag_caret_only: Vec<(usize, usize)> = Vec::new();
    let mut diag_resident: Option<usize> = None;
    let mut diag_avail_mb: Option<u64> = None;
    let mut diag_force_readonly = false;
    let mut diag_free_mb: Option<u64> = None;
    let mut diag_overlap: Option<usize> = None;
    let mut diag_used_mb: Option<u64> = None;
    let mut diag_text_frac: Option<f32> = None;
    /// `--diag-paint N`：写快照前强制画几帧（见 `TextStreamDiag::paint_frames`）。
    let mut diag_paint: usize = 0;
    /// `--diag-nav-wheel N`：写快照前让导航条滚轮走 N 格（见 `TextStreamDiag::nav_wheel`）。
    let mut diag_nav_wheel: i32 = 0;
    /// `--diag-scroll-steps N`：模拟翻 N 页（见 `TextStreamDiag::scroll_steps`）。
    let mut diag_scroll_steps: usize = 0;
    /// `--diag-addr-side left|right`：行号地址看哪一侧。
    let mut diag_addr_right: Option<bool> = None;
    /// `--diag-text-click <side>:<行>:<列>`：模拟一次按下。
    let mut diag_text_click: Option<(bool, usize, usize)> = None;
    /// `--diag-goto <地址>`：在地址框里回车。
    let mut diag_goto: Option<String> = None;
    /// `--diag-active-side left|right`：切活动侧。
    let mut diag_text_join: Option<(usize, Option<usize>)> = None;
    let mut diag_text_join_next: Option<(usize, Option<usize>)> = None;
    let mut diag_text_cut_rows: Option<(usize, usize)> = None;
    // 0 保存并重载 / 1 放弃并重载 / 2 取消：替用户按重载提示上的按钮。
    let mut diag_prompt_button: Option<u8> = None;
    let mut diag_text_edit_right: Option<(usize, String)> = None;
    let mut diag_align_from: usize = 0;
    let mut diag_paste: Option<String> = None;
    let mut diag_text_click2: Option<(bool, usize, usize)> = None;
    let mut diag_active_right: Option<bool> = None;
    // 会话规则里带上「忽略空白」（载入那一次对齐就按它算）。
    let mut diag_ignore_ws: Option<bool> = None;
    // 打开之后按几次「忽略空白」那颗按钮（含整篇重判）。
    let mut diag_toggle_ignore_ws: Option<usize> = None;
    let mut diag_text_active: Option<usize> = None;
    let mut diag_text_hover: Option<usize> = None;
    let mut diag_strip_h: Option<f32> = None;
    let mut diag_scroll_rows: Option<usize> = None;
    let mut diag_align_get: Option<usize> = None;
    let mut diag_align_all = false;
    let mut diag_wheel_down: Option<usize> = None;
    let mut diag_wheel_up: Option<usize> = None;
    let mut diag_text_advance: Option<isize> = None;
    let mut diag_text_edit: Option<(usize, String)> = None;
    let mut diag_text_type: Option<(usize, usize, String)> = None;
    let mut diag_text_enter: Option<(usize, usize)> = None;
    let mut diag_text_del: Option<usize> = None;
    let mut diag_text_save: Option<usize> = None;
    let mut diag_text_save_ask: Option<usize> = None;
    let mut diag_jump_percent: Option<u32> = None;
    let mut diag_view_w: Option<f32> = None;
    let mut diag_view_h: Option<f32> = None;
    // `--diag-activate <下标>`：启动后切到第 n 个标签（可重复，按顺序切）。
    let mut diag_activate: Vec<usize> = Vec::new();
    // 文本页"造现场"的四个口（阶段 2 的编辑/选区用）：都是判据在用的名字。
    let mut diag_caret: Option<String> = None;
    let mut diag_text_sel: Option<String> = None;
    let mut diag_line_op: Option<String> = None;
    let mut diag_copy_sel = false;
    // 覆写/关页确认的答案：`allow` = 是，`deny` = 否。不传 = 真弹框等人。
    let mut diag_save_confirm: Option<bool> = None;
    // 诊断：双击表格第 n 行（判「双击文本文件进不进文本页」）。
    let mut diag_dbl_row: Option<usize> = None;
    // 诊断：从「最近会话」里打开第 n 条（saved / auto 两张表）。
    let mut diag_history: Option<(bool, usize)> = None;
    // 编辑器试用窗的初始文本（第一步的验收台）。
    let mut diag_edit_demo: Option<String> = None;
    let mut diag_rules: Vec<(String, String)> = Vec::new();
    let mut diag_toggle: Vec<String> = Vec::new();
    let mut diag_select: Vec<String> = Vec::new();
    let mut diag_filter: Option<String> = None;
    // 诊断：展开族（`all` / `collapse` / `+相对路径` / `-相对路径`），可重复。
    let mut diag_expand: Vec<String> = Vec::new();
    // 同上，但在**选中之后**执行：判"展开后选中认回原来那一行"只能这个顺序。
    let mut diag_expand_after: Vec<String> = Vec::new();
    // 诊断：导航（`next` / `prev`），可重复；顺序即按键顺序（P3 判据靠它）。
    let mut diag_nav: Vec<String> = Vec::new();
    // 诊断：查找词，等价"Ctrl+F 输入 + 回车"。
    let mut diag_find: Option<String> = None;
    let mut diag_find_step: Option<bool> = None;
    // 诊断：按键序列（`up` / `down` / `ctrl-a`），按顺序"按"下去。
    // P0 的键盘路径（方向键移光标、Ctrl+A 全选本侧）在 dump 里没有窗口可造，
    // 只能由程序把 KeyDownEvent 递给同一个分派函数 `Shell::compare_key`。
    let mut diag_key: Vec<String> = Vec::new();
    // 诊断：**选中之后**再换视图过滤器（P0 的"重排作废"就发生在这一刻）。
    let mut diag_filter_after: Option<String> = None;
    // 诊断：启动后连按 N 次 F5（刷新）。可重复给，次数即"连按几次"。
    let mut diag_refresh: Vec<String> = Vec::new();
    // 诊断：把某行的基线**前移 N 秒**（模拟"上次载入时它是 N 秒前的样子"）。
    // 判"容差内的小幅改动会不会被检出"必须能造出这个历史差。
    let mut diag_touch: Vec<String> = Vec::new();
    let mut diag_addr: Vec<String> = Vec::new();
    // 诊断：把某行已登记的"首次可疑时间"推 N 秒（模拟"这一侧被同步成了别的时间"）。
    let mut diag_shift_orig: Vec<String> = Vec::new();
    // 诊断：往当前会话灌 N 行日志（判据要造"装不下"这个场景）。
    let mut diag_log_lines: Option<u32> = None;
    let mut diag_big_rows: Option<usize> = None;
    // 分离过来的实例：读一份交接单开路，并且**不写 state.json**（单写者）。
    let mut open_session: Option<PathBuf> = None;
    let mut diag_detach: Option<usize> = None;
    // 诊断：`--diag-tab-menu <下标>` → 直接给第 n 个标签开右键菜单。
    // 菜单的**位置**是算出来的（标签左边界 + 标签条下沿），只有真开一次才报得出来；
    // 鼠标右键没法在无界面模式里合成。
    let mut diag_tab_menu: Option<usize> = None;
    // 诊断：`--diag-filter-flyout` → 启动就把「差别▾」的下拉摆出来。
    // 三角只有几像素宽，脚本点不中（实测横扫 296–330 一个都没命中）；
    // 而"Esc / 点别处 / 失活"三条收口都得有个开着的浮层才验得了。
    let mut diag_filter_flyout = false;
    // 诊断：`--diag-side left|right` → 目标侧。默认左侧（旧栈 `FTargetSide` 的出厂值）。
    let mut diag_side: Option<bool> = None;
    // 诊断：`--diag-copy left|right` → 启动就走一次复制（预演 → 打开复制对话框）。
    // 复制对话框是独立模态窗口，脚本点不到里面的按钮；没有这条参数就只能在
    // 人工测试里看见它。
    // 来源侧**名字**（0/1）；参数仍按用户熟悉的 left/right 写。
    let mut diag_copy: Option<usize> = None;
    // 诊断：`--diag-align cut|copy|paste|delete|rename:<名字>` → 启动就走一次对齐类动作。
    // 对齐类要"有选中行"才走得通，而脚本点不到表格行；这个参数让整条链路
    // （剪贴板 → 预演 → 对话框 → 落盘）能在真盘上跑一遍。
    let mut diag_align: Option<String> = None;
    // 诊断：`--diag-ctx <行>:<left|right>:<open|reveal|menu>` → 表格右键菜单那两项。
    // 菜单是自绘的，脚本点不到第 19、20 项。
    let mut diag_ctx: Option<String> = None;
    // 诊断：`--diag-copy-run` → 打开复制对话框后**直接开始执行**（不等点「是」）。
    // 进度段只有几秒，脚本点按钮的窗口期太短；有这条参数才能稳定截到它。
    let mut diag_copy_run = false;
    // 诊断：复制开始 N 毫秒后替用户点「取消」（真盘取消的判据要用）。
    let mut diag_copy_cancel_after: Option<u64> = None;
    // 诊断：`--diag-align-run` → 对齐对话框打开后直接点「是」（脚本点不到窗口按钮）。
    let mut diag_align_run = false;
    // 诊断：这次复制用哪种覆盖方式。默认「新替旧」——与菜单里那条默认项一致。
    let mut diag_copy_mode = pc_core::ConflictMode::NewerWins;
    // 诊断：假装磁盘放不下「旧文件 + 新文件」，把需要用户拍板的那一档摆出来。
    let mut diag_prerelease = false;
    // 连勾选态一起模拟：`--diag-prerelease=tick`。旧栈的 `FQuietPrerelease` 同一个用途。
    let mut diag_prerelease_tick = false;
    // 诊断：`--diag-edit saved:0` / `--diag-edit auto:1` → 直接开那条的编辑窗。
    let mut diag_edit: Vec<(bool, usize)> = Vec::new();
    // 位置参数：资源管理器右键菜单会这样递两个路径过来。
    let mut positional: Vec<String> = Vec::new();
    // 右键「设为比较左侧」：只记路径，处理完直接退出（不开窗口）。
    // 解析阶段只收着，因为要用当前语言包里的文案模板重写「与 X 比较」那一项。
    let mut pair_left: Option<String> = None;
    // 注册 / 注销系统右键菜单：安装器/卸载器经命令行调用；便携版没有界面入口。
    // 留命令行入口是为了绿色版批量部署（以及让判据不必点坐标）。
    let mut pair_with_error: Option<String> = None;
    let mut shell_status = false;
    let mut shell_forget = false;
    let mut shell_register = false;
    // 安装器检测系统后显式传 `win10` / `win11`；不带则按当前系统自动识别。
    let mut shell_strategy: Option<String> = None;
    let mut shell_unregister = false;

    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--dump-state" | "--dump-state-async" => {
                // ⚠ 必须给输出文件。旧栈的实测后果：不给的话下一个参数会被当成文件名，
                // 于是生成一个名叫 `--no-lang-dialog` 的垃圾文件。
                let p = it.next().ok_or("--dump-state 需要一个输出文件路径")?;
                dump_state_to = Some(PathBuf::from(p));
                dump_async = true;
            }
            "--dump-state-sync" => {
                // 旧同步旁路（dump_mode=true）：只给对照/排障用，判据默认不用它。
                let p = it.next().ok_or("--dump-state-sync 需要一个输出文件路径")?;
                dump_state_to = Some(PathBuf::from(p));
                dump_async = false;
            }
            // 命令行模式：不开窗口，把能力跑完就退出。
            // 剩下的参数全部交给 cli 模块（它自己解析 `--key value`）。
            "--cli" => {
                let rest: Vec<String> = it.by_ref().collect();
                return cli::run(&data_dir, &rest);
            }
            // MCP：stdio 上的 JSON-RPC，长驻到 stdin 关闭。
            "--mcp" => {
                return mcp::serve(&data_dir);
            }
            "--version" | "-V" => {
                println!("{} {}", APP_NAME, env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            // 程序化分发一次命令。用途：验证「keymap 匹配出来的 action 能被执行到」
            // 这一段——键盘输入层在自动化环境里无法合成（见 S8 记录），
            // 但 action 之后的所有环节都能被它覆盖。
            "--diag-dispatch" => {
                let v = it.next().ok_or("--diag-dispatch 需要一个命令名")?;
                match CommandId::from_key(&v) {
                    Some(id) => diag_dispatch.push(id),
                    // 判据里还有一截命令属于没做的阶段（`text_save` / `text_copy_to_right`）。
                    // 先收着：dump 模式（脚本）下记账继续跑，GUI 模式照旧当场报错——
                    // 人手敲错一个命令名该立刻知道，不该"启动了一切正常、什么都没发生"。
                    None => unknown_command = Some(v),
                }
            }
            // 诊断：启动即用两条路径开一条比较会话。
            // 拖放没法在自动化里合成，而"进比较页 + 两侧就绪"这条判据不能只靠肉眼。
            // 诊断：直接把第 n 个标签分离出去（见 startup 里的说明）。
            "--diag-detach" => {
                let v = it.next().ok_or("--diag-detach 需要一个标签下标")?;
                diag_detach = Some(v.parse::<usize>().map_err(|e| format!("下标不是数字：{e}"))?);
            }
            // 诊断：给第 n 个标签开右键菜单（判"菜单贴在哪个位置"要用）。
            "--diag-tab-menu" => {
                let v = it.next().ok_or("--diag-tab-menu 需要一个标签下标")?;
                diag_tab_menu =
                    Some(v.parse::<usize>().map_err(|e| format!("下标不是数字：{e}"))?);
            }
            "--diag-filter-flyout" => diag_filter_flyout = true,
            "--diag-side" => {
                let v = it.next().ok_or("--diag-side 需要 left 或 right")?;
                diag_side = Some(match v.as_str() {
                    "left" => true,
                    "right" => false,
                    other => return Err(format!("--diag-side 只认 left/right，收到：{other}")),
                });
            }
            "--diag-copy" => {
                let v = it.next().ok_or("--diag-copy 需要 left 或 right")?;
                // `left` / `right`，可带 `:模式`（newer / fill / force / forceold）。
                let (side, mode) = match v.split_once(':') {
                    Some((s, m)) => (s, Some(m)),
                    None => (v.as_str(), None),
                };
                diag_copy = Some(match side {
                    "left" => 0,
                    "right" => 1,
                    other => return Err(format!("--diag-copy 只认 left/right，收到：{other}")),
                });
                if let Some(m) = mode {
                    diag_copy_mode = match m {
                        "newer" => pc_core::ConflictMode::NewerWins,
                        "fill" => pc_core::ConflictMode::FillMissing,
                        "force" => pc_core::ConflictMode::ForceOverwrite,
                        "forceold" => pc_core::ConflictMode::ForceOlderWins,
                        other => {
                            return Err(format!(
                                "--diag-copy 的模式只认 newer/fill/force/forceold，收到：{other}"
                            ))
                        }
                    };
                }
            }
            "--diag-align" => {
                let v = it
                    .next()
                    .ok_or("--diag-align 需要 cut / copy / paste / delete / rename:<名字>")?;
                let op = v.split(':').next().unwrap_or("");
                if !matches!(
                    op,
                    "cut"
                        | "copy"
                        | "paste"
                        | "paste-empty"
                        | "cut-paste"
                        | "paste-into"
                        | "delete"
                        | "rename"
                        | "rename-open"
                ) {
                    return Err(format!(
                        "--diag-align 只认 cut/copy/paste/delete/rename，收到：{v}"
                    ));
                }
                diag_align = Some(v);
            }
            "--diag-align-run" => diag_align_run = true,
            // 诊断：在表格第 N 行、某一列上开右键菜单，可选地走资源管理器那一项。
            // 菜单是自绘的，脚本点不到第 19、20 项。
            "--diag-ctx" => {
                let v = it
                    .next()
                    .ok_or("--diag-ctx 需要 <行>:<left|right>:<动作>[;<行>:<left|right>:<动作>]")?;
                // 多段是为了"先记左侧、再与另一个目录比"这类两步动作：
                // `folder_left` 是内存状态，拆成两次起进程就丢了。
                for one in v.split(';') {
                    let parts: Vec<&str> = one.split(':').collect();
                    let act = parts.get(2).copied().unwrap_or("open");
                    // 认得的动作。文本比较那两步（`text-pick` / `text-with`）
                    // 与另外两族是同一层的处理器，2026-11-14 接上。
                    let known = matches!(
                        act,
                        "open" | "reveal" | "menu" | "pick-left" | "pair"
                            | "pick-exact" | "pair-exact" | "mark-special"
                            | "text-pick" | "text-with"
                    ) || act == "exact"
                        || act.starts_with("exact:");
                    if parts.len() < 2
                        || parts[0].parse::<usize>().is_err()
                        || !matches!(parts[1], "left" | "right")
                        || !known
                    {
                        return Err(format!(
                            "--diag-ctx 每段都应写成 <行>:<left|right>:<动作>（open/reveal/menu/pick-left/pair/pick-exact/pair-exact/exact[:cmsb[!]]/text-pick/text-with），收到：{one}"
                        ));
                    }
                }
                diag_ctx = Some(v);
            }
            "--diag-copy-run" => diag_copy_run = true,
            "--diag-copy-cancel-after" => {
                let v = it.next().ok_or("--diag-copy-cancel-after 需要毫秒数")?;
                diag_copy_cancel_after = Some(
                    v.parse::<u64>()
                        .map_err(|e| format!("--diag-copy-cancel-after 不是数字：{e}"))?,
                );
            }
            "--diag-prerelease" => diag_prerelease = true,
            "--diag-prerelease=tick" => {
                diag_prerelease = true;
                diag_prerelease_tick = true;
            }
            "--diag-edit" => {
                let v = it.next().ok_or("--diag-edit 需要 <saved|auto>:<下标>")?;
                let (list, idx) = v.split_once(':').ok_or("格式应为 saved:0 或 auto:1")?;
                let saved = match list {
                    "saved" => true,
                    "auto" => false,
                    _ => return Err(format!("列表只能是 saved / auto，收到 {}", list)),
                };
                let index = idx
                    .parse::<usize>()
                    .map_err(|e| format!("下标不是数字：{e}"))?;
                diag_edit.push((saved, index));
            }
            // 资源管理器右键「与 xxx 精确比较」：右侧是这次右键的对象，
            // 左侧取注册表里记住的那条。展开成两个位置参数，后面的四态判定照旧走。
            // 资源管理器右键「直接比较选中的两个」：展开成两个位置参数，
            // 与 `--pair-with` 汇合到同一套启动路由（文本优先，否则精确比较）。
            "--compare-pair" => {
                let left = it.next().ok_or("--compare-pair 需要左路径")?;
                let right = it.next().ok_or("--compare-pair 需要右路径")?;
                positional.push(left);
                positional.push(right);
            }
            "--pair-with" => {
                let right = it.next().ok_or("--pair-with 需要一个路径")?;
                match pc_platform::shell_menu::left_path() {
                    // 左侧在盘上已经不在了：**清掉记录**（04-§12.2「下次启动自动清掉」）。
                    Some(left) if !std::path::Path::new(&left).exists() => {
                        let _ = pc_platform::shell_menu::clear_left();
                        pair_with_error = Some(format!(
                            "上次记下的左侧文件已经不在了：\n{left}\n\n请在要当左侧的文件上重新选择「设为 Plain Compare 比较左侧」。"
                        ));
                    }
                    Some(left) => {
                        positional.push(left);
                        positional.push(right);
                    }
                    // 没设过左侧却出现了这一项：注册表里的键是旧的。
                    None => {
                        pair_with_error = Some(
                            "还没有设过比较左侧。\n\n先在一个文件上右键选择「设为 Plain Compare 比较左侧」，再对另一个文件选「与…比较」。"
                                .to_string(),
                        );
                    }
                }
            }
            "--pair-left" => {
                let v = it.next().ok_or("--pair-left 需要一个路径")?;
                pair_left = Some(v);
            }
            // 只读状态：判据与用户排查都用它（`reg.exe` 在很多环境里被策略拦掉）。
            "--shell-status" => shell_status = true,
            // 忘掉记住的左侧（与 `--pair-left` 对称，判据用完要能还原现场）。
            "--forget-left" => shell_forget = true,
            "--register-shell" => shell_register = true,
            "--shell-strategy" => {
                let v = it.next().ok_or("--shell-strategy 需要 win10|win11|auto")?;
                shell_strategy = Some(v);
            }
            "--unregister-shell" => shell_unregister = true,
            // 会话分离：新实例从这里接手一条会话。
            "--open-session" => {
                let v = it.next().ok_or("--open-session 需要一份交接文件")?;
                open_session = Some(PathBuf::from(v));
            }
            "--diag-rule" => {
                let raw = it.next().ok_or("--diag-rule 需要 键=值")?;
                let (k, v) = raw
                    .split_once('=')
                    .ok_or("--diag-rule 的格式是 键=值")?;
                diag_rules.push((k.to_string(), v.to_string()));
            }
            "--diag-open-pair" => {
                let left = it.next().ok_or("--diag-open-pair 需要左路径")?;
                let right = it.next().ok_or("--diag-open-pair 需要右路径")?;
                diag_open_pair.push((left, right));
            }
            // 从主页「最近会话 / 已保存会话」里打开第 n 条：走**真实入口**
            // （`open_history_entry`）。点树是鼠标手势，自动化里合成不了。
            "--diag-history" => {
                let v = it.next().ok_or("--diag-history 需要 saved:N 或 auto:N")?;
                let (list, idx) = v.split_once(':').ok_or("格式应为 saved:0 或 auto:1")?;
                let saved = match list {
                    "saved" => true,
                    "auto" => false,
                    other => return Err(format!("列表只能是 saved / auto，收到 {other}")),
                };
                let index = idx
                    .parse::<usize>()
                    .map_err(|e| format!("--diag-history 的下标不是数字：{e}"))?;
                diag_history = Some((saved, index));
            }
            // 编辑器试用窗：`--diag-edit-demo <文件|->`。给 `-` 用内置样本文本。
            //
            // 为什么单开一个窗而不是塞进文本比较页：文本页的两栏要等缓冲区与比较模块，
            // 而"光标准不准、选区对不对、剪贴板通不通"现在就得能试。单开一个窗，
            // 进出的只有一份行数组，试出来的问题就一定是编辑内核的问题。
            "--diag-edit-demo" => {
                let v = it.next().ok_or("--diag-edit-demo 需要一个文件路径（或用 - 取样本文本）")?;
                let text = if v == "-" {
                    SAMPLE_EDIT_TEXT.to_string()
                } else {
                    std::fs::read(&v)
                        .map_err(|e| format!("读不了 {v}：{e}"))
                        .map(|bytes| String::from_utf8_lossy(&bytes).to_string())?
                };
                diag_edit_demo = Some(text);
            }
            // 双击表格第 n 行：走**真实入口**（`dbl_click_row`），不是另写一条路。
            // 双击是鼠标手势，自动化里合成不了，所以只能由程序替用户点。
            "--diag-dbl-row" => {
                let v = it.next().ok_or("--diag-dbl-row 需要行号")?;
                diag_dbl_row = Some(
                    v.parse::<usize>()
                        .map_err(|e| format!("--diag-dbl-row 的行号不是数字：{e}"))?,
                );
            }
            // 开一条**文本比较空壳**：只建壳，不读盘、不切行、不对齐。
            // 阶段 1 之前，"页面画得对不对"只能靠它看（真实入口要等类型判定接上）。
            "--diag-save-confirm" => {
                let ans = it.next().ok_or("--diag-save-confirm 需要 allow|deny")?;
                diag_save_confirm = Some(match ans.as_str() {
                    "allow" => true,
                    "deny" => false,
                    other => {
                        return Err(format!("--diag-save-confirm 只认 allow|deny：{other}"))
                    }
                });
            }
            "--diag-caret" => {
                diag_caret = Some(it.next().ok_or("--diag-caret 需要 side:r,c-r,c")?.to_string());
            }
            "--diag-text-sel" => {
                diag_text_sel = Some(it.next().ok_or("--diag-text-sel 需要 r-c")?.to_string());
            }
            "--diag-line-op" => {
                diag_line_op = Some(it.next().ok_or("--diag-line-op 需要 insert|delete")?.to_string());
            }
            "--diag-copy-sel" => diag_copy_sel = true,
            "--diag-activate" => {
                let v = it
                    .next()
                    .ok_or("--diag-activate 需要一个标签下标（0 起）")?;
                diag_activate.push(
                    v.parse::<usize>()
                        .map_err(|e| format!("--diag-activate 的下标不是数字：{e}"))?,
                );
            }
            // 分块窗口的三个口子：强制走分块、块大小、驻留块数。
            //
            // 判据 `s90` 靠它在一个几十 KB 的夹具上验"块数封顶 / 累计读照记 /
            // 驻留远小于累计"——用真 5 MB 块跑 6000 行要造 20 MB 文件。
            "--diag-text-stream-all" => diag_stream_all = true,
            "--diag-text-chunk" => {
                let v = it.next().ok_or("--diag-text-chunk 需要字节数")?;
                diag_chunk_bytes = Some(
                    v.parse::<u64>()
                        .map_err(|e| format!("--diag-text-chunk 不是数字：{e}"))?,
                );
            }
            // 保存前把文件写一下（模拟别的程序刚存过）：验外部改动检测。
            "--diag-stale-before-save" => diag_stale_before_save = true,
            // 编辑之后再滚到第 N 行：验"滚走再撤销"（撤销栈该清）。
            "--diag-text-scroll2" => {
                let v = it.next().ok_or("--diag-text-scroll2 需要行号")?;
                diag_scroll2 = Some(
                    v.parse::<usize>()
                        .map_err(|e| format!("--diag-text-scroll2 不是数字：{e}"))?,
                );
            }
            // 第一次存完之后**再改一行**：验"改→存→再改→再存"（第二次存不许把上次插入的行再插一遍）
            "--diag-text-edit2" => {
                let v = it.next().ok_or("--diag-text-edit2 需要 行:内容")?;
                let (a, b) = v
                    .split_once(':')
                    .ok_or("--diag-text-edit2 的格式是 行:内容")?;
                let row = a
                    .parse::<usize>()
                    .map_err(|e| format!("--diag-text-edit2 的行号不是数字：{e}"))?;
                diag_edit2 = Some((row, b.to_string()));
            }
            // **再存一次**
            "--diag-text-save2" => diag_save2 = true,
            // 故意改掉某一侧**窗口外**的一行：验「窗外不动」这条断言真的会咬（只给判据）。
            "--diag-bench-open" => {
                let v = it.next().ok_or("--diag-bench-open 需要行号")?;
                diag_bench_open.push(
                    v.parse::<usize>()
                        .map_err(|e| format!("--diag-bench-open 的行号不是数字：{e}"))?,
                );
            }
            "--diag-bench-commit" => diag_bench_commit = true,
            // 只移光标（不置落点）：模拟方向键 / 跳转，验总台的兜底换段。
            "--diag-text-caret-only" => {
                let v = it.next().ok_or("--diag-text-caret-only 需要 行:列")?;
                let (r, c) = v
                    .split_once(':')
                    .ok_or("--diag-text-caret-only 的格式是 行:列")?;
                diag_caret_only.push((
                    r.parse::<usize>()
                        .map_err(|e| format!("--diag-text-caret-only 的行号不是数字：{e}"))?,
                    c.parse::<usize>()
                        .map_err(|e| format!("--diag-text-caret-only 的列号不是数字：{e}"))?,
                ));
            }
            // 落点：与鼠标按下同一个写点（`set_click_point`），可给多次。
            "--diag-landing" => {
                let v = it.next().ok_or("--diag-landing 需要 行:列")?;
                let (r, c) = v
                    .split_once(':')
                    .ok_or("--diag-landing 的格式是 行:列")?;
                diag_landing.push((
                    r.parse::<usize>()
                        .map_err(|e| format!("--diag-landing 的行号不是数字：{e}"))?,
                    c.parse::<usize>()
                        .map_err(|e| format!("--diag-landing 的列号不是数字：{e}"))?,
                ));
            }
            "--diag-bench-tamper" => {
                let v = it.next().ok_or("--diag-bench-tamper 需要 active 或 passive")?;
                diag_bench_tamper = Some(match v.as_str() {
                    "active" => 0,
                    "passive" => 1,
                    other => {
                        return Err(format!(
                            "--diag-bench-tamper 只认 active/passive，收到：{other}"
                        ))
                    }
                });
            }
            // 保存之后**再**滚一次：验"别的会话存过了 → 我这边重读"。
            "--diag-text-scroll3" => {
                let v = it.next().ok_or("--diag-text-scroll3 需要行号")?;
                diag_scroll3 = Some(
                    v.parse::<usize>()
                        .map_err(|e| format!("--diag-text-scroll3 不是数字：{e}"))?,
                );
            }
            // 按几次撤销。
            "--diag-text-undo" => {
                let v = it.next().ok_or("--diag-text-undo 需要次数")?;
                diag_undo = Some(
                    v.parse::<usize>()
                        .map_err(|e| format!("--diag-text-undo 不是数字：{e}"))?,
                );
            }
            // 撤销之后按几次重做（与撤销对称）。
            "--diag-text-redo" => {
                let v = it.next().ok_or("--diag-text-redo 需要次数")?;
                diag_redo = Some(
                    v.parse::<usize>()
                        .map_err(|e| format!("--diag-text-redo 不是数字：{e}"))?,
                );
            }
            // 把某一行标成"这一侧没有"（对齐来的缺行占位）
            "--dump-align" => {
                diag_dump_align = Some(std::path::PathBuf::from(
                    it.next().ok_or("--dump-align 需要文件路径")?,
                ));
            }
            "--diag-viewport" => {
                let v = it.next().ok_or("--diag-viewport 需要 宽x高")?;
                let (w, h) = v.split_once('x').ok_or("--diag-viewport 格式是 宽x高")?;
                diag_viewport = Some((
                    w.parse().map_err(|e| format!("宽不是数字：{e}"))?,
                    h.parse().map_err(|e| format!("高不是数字：{e}"))?,
                ));
            }
            "--diag-text-clear" => {
                let v = it.next().ok_or("--diag-text-clear 需要 起:止")?;
                let (a, b) = v.split_once(':').ok_or("--diag-text-clear 格式是 起:止")?;
                diag_clear_rows = Some((
                    a.parse().map_err(|e| format!("起不是数字：{e}"))?,
                    b.parse().map_err(|e| format!("止不是数字：{e}"))?,
                ));
            }
            "--diag-select-rows" => {
                let v = it.next().ok_or("--diag-select-rows 需要 起:止")?;
                let (a, b) = v.split_once(':').ok_or("--diag-select-rows 格式是 起:止")?;
                diag_select_rows = Some((
                    a.parse().map_err(|e| format!("起不是数字：{e}"))?,
                    b.parse().map_err(|e| format!("止不是数字：{e}"))?,
                ));
            }
            "--diag-insert-row" => {
                let v = it.next().ok_or("--diag-insert-row 需要行号")?;
                diag_insert_row = Some(
                    v.parse::<usize>()
                        .map_err(|e| format!("--diag-insert-row 不是数字：{e}"))?,
                );
            }
            "--diag-del-missing" => {
                let v = it.next().ok_or("--diag-del-missing 需要行号（逗号分隔）")?;
                // `right:0,1` = 在**右栏**做（验"操作里没有左/右"）。
                let (list, right) = match v.strip_prefix("right:") {
                    Some(rest) => (rest.to_string(), true),
                    None => (v.to_string(), false),
                };
                diag_del_missing_right = right;
                for one in list.split(',') {
                    diag_del_missing.push(
                        one.trim()
                            .parse::<usize>()
                            .map_err(|e| format!("--diag-del-missing 不是数字：{e}"))?,
                    );
                }
            }
            "--diag-text-missing" => {
                let v = it.next().ok_or("--diag-text-missing 需要行号")?;
                // `left:N` / `right:N` 指定落在哪一栏；只写数字 = 左栏（老用法）。
                let (right, num) = match v.split_once(':') {
                    Some(("right", n)) => (true, n),
                    Some(("left", n)) => (false, n),
                    Some((other, _)) => {
                        return Err(format!("--diag-text-missing 只认 left/right，收到：{other}"))
                    }
                    None => (false, v.as_str()),
                };
                let n = num
                    .parse::<usize>()
                    .map_err(|e| format!("--diag-text-missing 不是数字：{e}"))?;
                if right {
                    diag_missing_right = Some(n);
                } else {
                    diag_missing = Some(n);
                }
            }
            // 回车**之后**再打字（先开行、再输入，与用户顺序一致）
            "--diag-text-type2" => {
                let v = it.next().ok_or("--diag-text-type2 需要 行:列:文本")?;
                let mut p = v.splitn(3, ':');
                let row = p
                    .next()
                    .ok_or("--diag-text-type2 的格式是 行:列:文本")?
                    .parse::<usize>()
                    .map_err(|e| format!("--diag-text-type2 的行号不是数字：{e}"))?;
                let col = p
                    .next()
                    .ok_or("--diag-text-type2 的格式是 行:列:文本")?
                    .parse::<usize>()
                    .map_err(|e| format!("--diag-text-type2 的列号不是数字：{e}"))?;
                let text = p.next().unwrap_or_default().to_string();
                diag_type2 = Some((row, col, text));
            }
            // 把一行填成 N 字节（造脏行占用）。
            "--diag-text-fill" => {
                let v = it.next().ok_or("--diag-text-fill 需要 行:字节数")?;
                let (a, b) = v
                    .split_once(':')
                    .ok_or("--diag-text-fill 的格式是 行:字节数")?;
                let row = a
                    .parse::<usize>()
                    .map_err(|e| format!("--diag-text-fill 的行号不是数字：{e}"))?;
                let bytes = b
                    .parse::<usize>()
                    .map_err(|e| format!("--diag-text-fill 的字节数不是数字：{e}"))?;
                diag_text_fill.push((row, bytes));
            }
            // 性能基准：均匀把 N 行标成脏（造「保存 1000 脏行」现场；不走逐行撤销组开销）。
            "--diag-text-dirty" => {
                let v = it.next().ok_or("--diag-text-dirty 需要行数")?;
                diag_text_dirty = Some(
                    v.parse::<usize>()
                        .map_err(|e| format!("--diag-text-dirty 不是数字：{e}"))?,
                );
            }
            // 撞线那一问怎么答：`save` = 先保存，`continue` = 继续编辑（下次自动保存）。
            "--diag-budget-answer" => {
                let v = it.next().ok_or("--diag-budget-answer 需要 save|continue")?;
                diag_budget_answer = Some(match v.as_str() {
                    "save" => true,
                    "continue" => false,
                    other => return Err(format!("--diag-budget-answer 只认 save|continue，收到 {other}")),
                });
            }
            // 打开后把某一侧切成可编辑（替用户点那颗按钮）。
            "--diag-text-editable" => {
                let v = it.next().ok_or("--diag-text-editable 需要 0|1")?;
                diag_make_editable = Some(
                    v.parse::<usize>()
                        .map_err(|e| format!("--diag-text-editable 不是数字：{e}"))?,
                );
            }
            // 覆盖脏行临时区上限（MB）：判据用它把"撞线"压到几条改动之内。
            "--diag-budget-mb" => {
                let v = it.next().ok_or("--diag-budget-mb 需要 MB 数")?;
                diag_budget_mb = Some(
                    v.parse::<u32>()
                        .map_err(|e| format!("--diag-budget-mb 不是数字：{e}"))?,
                );
            }
            // 让保存写到第 N 字节就失败：验"写失败之后原文件完好"。
            "--diag-save-fail" => {
                let v = it.next().ok_or("--diag-save-fail 需要字节数")?;
                diag_save_fail = Some(
                    v.parse::<usize>()
                        .map_err(|e| format!("--diag-save-fail 不是数字：{e}"))?,
                );
            }
            // 把"超过多大就默认只读"的门槛调成 N MB：`s90` 要在几百 KB 的夹具上
            // 验"只读闸门"，而按真配置（128 MB）那夹具是可写的。
            "--diag-text-huge-mb" => {
                let v = it.next().ok_or("--diag-text-huge-mb 需要 MB 数")?;
                diag_huge_mb = Some(
                    v.parse::<u64>()
                        .map_err(|e| format!("--diag-text-huge-mb 不是数字：{e}"))?,
                );
            }
            "--diag-text-paste" => {
                let v = it.next().ok_or("--diag-text-paste 需要一段文本")?;
                diag_paste = Some(v.to_string());
            }
            "--diag-align-from" => {
                let v = it.next().ok_or("--diag-align-from 需要一个行号")?;
                diag_align_from = v.parse().map_err(|_| format!("--diag-align-from 要数字：{v}"))?;
            }
            "--diag-text-edit" => {
                let v = it.next().ok_or("--diag-text-edit 需要 行号:内容")?;
                let (n, t) = v
                    .split_once(':')
                    .ok_or("--diag-text-edit 格式是 行号:内容")?;
                let row = n
                    .parse::<usize>()
                    .map_err(|e| format!("行号不是数字：{e}"))?;
                diag_text_edit = Some((row, t.to_string()));
            }
            // 像用户那样敲字：`行:列:内容`。走输入法同一条写口（`insert`），
            // 不是 `set_row_text`——判据要验的正是打字这条路。
            "--diag-text-type" => {
                let v = it.next().ok_or("--diag-text-type 需要 行:列:内容")?;
                let mut parts = v.splitn(3, ':');
                let row = parts
                    .next()
                    .and_then(|x| x.parse::<usize>().ok())
                    .ok_or("--diag-text-type 的行号不对")?;
                let col = parts
                    .next()
                    .and_then(|x| x.parse::<usize>().ok())
                    .ok_or("--diag-text-type 的列号不对")?;
                let text = parts.next().unwrap_or("").to_string();
                diag_text_type = Some((row, col, text));
            }
            // 在 `行:列` 按回车（劈行）
            "--diag-text-enter" => {
                let v = it.next().ok_or("--diag-text-enter 需要 行:列")?;
                let (r, c) = v.split_once(':').ok_or("--diag-text-enter 格式是 行:列")?;
                let row = r
                    .parse::<usize>()
                    .map_err(|e| format!("行号不是数字：{e}"))?;
                let col = c
                    .parse::<usize>()
                    .map_err(|e| format!("列号不是数字：{e}"))?;
                diag_text_enter = Some((row, col));
            }
            "--diag-text-del" => {
                let v = it.next().ok_or("--diag-text-del 需要行号")?;
                diag_text_del = Some(
                    v.parse::<usize>()
                        .map_err(|e| format!("行号不是数字：{e}"))?,
                );
            }
            "--diag-text-save" => {
                let v = it.next().ok_or("--diag-text-save 需要 0|1")?;
                diag_text_save = Some(
                    v.parse::<usize>()
                        .map_err(|e| format!("--diag-text-save 不是数字：{e}"))?,
                );
            }
            // 走用户按 Ctrl+S 那条路（会真的弹出问句，判据据此验提示是否存在）。
            "--diag-text-save-ask" => {
                let v = it.next().ok_or("--diag-text-save-ask 需要 0|1")?;
                diag_text_save_ask = Some(
                    v.parse::<usize>()
                        .map_err(|e| format!("--diag-text-save-ask 不是数字：{e}"))?,
                );
            }
            "--diag-text-jump" => {
                let v = it.next().ok_or("--diag-text-jump 需要百分比")?;
                diag_jump_percent = Some(
                    v.parse::<u32>()
                        .map_err(|e| format!("--diag-text-jump 不是数字：{e}"))?,
                );
            }
            "--diag-text-view-w" => {
                let v = it.next().ok_or("--diag-text-view-w 需要像素数")?;
                diag_view_w = Some(v.parse::<f32>().map_err(|e| format!("不是数字：{e}"))?);
            }
            "--diag-text-view-h" => {
                let v = it.next().ok_or("--diag-text-view-h 需要像素数")?;
                diag_view_h = Some(v.parse::<f32>().map_err(|e| format!("不是数字：{e}"))?);
            }
            "--diag-text-advance" => {
                let v = it.next().ok_or("--diag-text-advance 需要行数")?;
                diag_text_advance = Some(
                    v.parse::<isize>()
                        .map_err(|e| format!("--diag-text-advance 不是数字：{e}"))?,
                );
            }
            "--diag-wheel-down" => {
                let v = it.next().ok_or("--diag-wheel-down 需要格数")?;
                diag_wheel_down = Some(v.parse::<usize>().map_err(|e| format!("{e}"))?);
            }
            "--diag-wheel-up" => {
                let v = it.next().ok_or("--diag-wheel-up 需要格数")?;
                diag_wheel_up = Some(v.parse::<usize>().map_err(|e| format!("{e}"))?);
            }
            "--diag-align-all" => {
                diag_align_all = true;
            }
            "--diag-align-get" => {
                let v = it.next().ok_or("--diag-align-get 需要条数")?;
                diag_align_get = Some(
                    v.parse::<usize>()
                        .map_err(|e| format!("--diag-align-get 不是数字：{e}"))?,
                );
            }
            "--diag-text-scroll" => {
                let v = it.next().ok_or("--diag-text-scroll 需要 行号 或 行地址 y-z")?;
                if let Some((a, b)) = v.split_once('-') {
                    diag_text_addr = Some((
                        a.parse::<u32>().map_err(|e| format!("行地址 y 不是数字：{e}"))?,
                        b.parse::<u32>().map_err(|e| format!("行地址 z 不是数字：{e}"))?,
                    ));
                } else {
                    diag_scroll_rows = Some(
                        v.parse::<usize>()
                            .map_err(|e| format!("--diag-text-scroll 不是数字：{e}"))?,
                    );
                }
            }
            // **导航条点击**：在 frac 处落一次（与用户点导航条同一条路）。
            "--diag-nav-frac" => {
                let v = it.next().ok_or("--diag-nav-frac 需要比例")?;
                diag_nav_frac = Some(
                    v.parse::<f32>()
                        .map_err(|e| format!("--diag-nav-frac 不是数字：{e}"))?,
                );
            }
            // 撤销之前跳回第 y 块（1 起）。
            "--diag-text-block" => {
                let v = it.next().ok_or("--diag-text-block 需要块号")?;
                diag_text_block = Some(
                    v.parse::<usize>()
                        .map_err(|e| format!("--diag-text-block 不是数字：{e}"))?,
                );
            }
            // 撤销之前先滚回这一行（验"滚走再滚回还能撤"）。
            "--diag-text-back" => {
                let v = it.next().ok_or("--diag-text-back 需要行号")?;
                diag_text_back = Some(
                    v.parse::<usize>()
                        .map_err(|e| format!("--diag-text-back 不是数字：{e}"))?,
                );
            }
            "--diag-resident" => {
                let v = it.next().ok_or("--diag-resident 需要块数")?;
                diag_resident = Some(
                    v.parse::<usize>()
                        .map_err(|e| format!("--diag-resident 不是数字：{e}"))?,
                );
            }
            // 诊断：把"可用物理内存"注入成一个固定值（MB），验预算降级。
            //
            // 判据要在 4 GB 档位上验"128 MB 文件必须走分块"，但不能真改物理内存；
            // 注入之后 `mem::facts()` 与 `Budget` 走的是同一条判断。
            "--diag-avail-mb" => {
                let v = it.next().ok_or("--diag-avail-mb 需要 MB 数")?;
                diag_avail_mb = Some(
                    v.parse::<u64>()
                        .map_err(|e| format!("--diag-avail-mb 不是数字：{e}"))?,
                );
            }
            // 诊断：把页面强制压成只读（验"只读闸门"用，不需要参数）。
            "--diag-force-readonly" => {
                diag_force_readonly = true;
            }
            // 诊断：覆盖**对齐上下文**的行数（`0` = 不读）。
            //
            // 判据要验"读上下文没有动正文"：同一份夹具读两遍，一遍带、一遍不带，
            // 正文必须一模一样。没有这个口就只能靠"看着像没变"。
            "--diag-overlap" => {
                let v = it.next().ok_or("--diag-overlap 需要行数")?;
                diag_overlap = Some(
                    v.parse::<usize>()
                        .map_err(|e| format!("--diag-overlap 不是数字：{e}"))?,
                );
            }
            // 诊断：假装别的文本会话已经占了 N MB（验跨会话的内存总账）。
            // 诊断：走拖动同一个入口滚到 F（0..1）。
            // 诊断：在右栏设活动行，模拟"鼠标掠过右栏某一行"。
            "--diag-text-active" => {
                let v = it.next().ok_or("--diag-text-active 需要行号")?;
                diag_text_active = Some(
                    v.parse::<usize>()
                        .map_err(|e| format!("--diag-text-active 不是数字：{e}"))?,
                );
            }
            // 诊断：只设"掠过行"（高亮），用来验"掠过不动单行框"。
            "--diag-text-hover" => {
                let v = it.next().ok_or("--diag-text-hover 需要行号")?;
                diag_text_hover = Some(
                    v.parse::<usize>()
                        .map_err(|e| format!("--diag-text-hover 不是数字：{e}"))?,
                );
            }
            // 诊断：单行对比区横滚到 F（0..1），走横滚条拖动同一个入口。
            "--diag-strip-h" => {
                let v = it.next().ok_or("--diag-strip-h 需要 0..1 的比例")?;
                diag_strip_h = Some(
                    v.parse::<f32>()
                        .map_err(|e| format!("--diag-strip-h 不是数字：{e}"))?,
                );
            }
            "--diag-text-frac" => {
                let v = it.next().ok_or("--diag-text-frac 需要 0..1 的比例")?;
                diag_text_frac = Some(
                    v.parse::<f32>()
                        .map_err(|e| format!("--diag-text-frac 不是数字：{e}"))?,
                );
            }
            // 诊断：写快照之前强制画 N 帧（折行 / 视口 / 两栏补高都在渲染阶段才成立）。
            "--diag-paint" => {
                let v = it.next().ok_or("--diag-paint 需要帧数")?;
                diag_paint = v
                    .parse::<usize>()
                    .map_err(|e| format!("--diag-paint 不是数字：{e}"))?;
            }
            // 诊断：把活动侧切到左/右（查找只动活动侧，判据要能来回切）。
            "--diag-active-side" => {
                let v = it.next().ok_or("--diag-active-side 需要 left|right")?;
                diag_active_right = Some(match v.as_str() {
                    "left" => false,
                    "right" => true,
                    other => return Err(format!("--diag-active-side 只认 left|right：{other}")),
                });
            }
            // 诊断：在某一行的行首按退格（= 与上一行合并）。`行` 或 `行:列`。
            "--diag-text-join" => {
                let v = it.next().ok_or("--diag-text-join 需要行号")?;
                diag_text_join = Some(parse_row_col(&v, "--diag-text-join")?);
            }
            // 诊断：在某一行的**行末**按 Delete（= 把下一行搬上来）。`行` 或 `行:列`。
            "--diag-text-join-next" => {
                let v = it.next().ok_or("--diag-text-join-next 需要行号")?;
                diag_text_join_next = Some(parse_row_col(&v, "--diag-text-join-next")?);
            }
            // 诊断：改**右侧**某一行的内容（`行:内容`）。
            "--diag-text-edit-right" => {
                let v = it.next().ok_or("--diag-text-edit-right 需要 行:内容")?;
                let (r, t) = v.split_once(':').ok_or("--diag-text-edit-right 格式是 行:内容")?;
                let r: usize = r.parse().map_err(|e| format!("行号不是数字：{e}"))?;
                diag_text_edit_right = Some((r, t.to_string()));
            }
            // 诊断：替用户按提示上的按钮（重载三选一 save_reload|discard_reload|cancel；
            // 是/否确认框与脏页三选一用 yes|no|cancel）。
            "--diag-prompt-button" => {
                let v = it
                    .next()
                    .ok_or("--diag-prompt-button 需要 save_reload|discard_reload|yes|no|cancel")?;
                diag_prompt_button = Some(match v.as_str() {
                    "save_reload" => 0,
                    "discard_reload" => 1,
                    "cancel" => 2,
                    "yes" => 3,
                    "no" => 4,
                    other => {
                        return Err(format!(
                            "--diag-prompt-button 只认 save_reload|discard_reload|yes|no|cancel：{other}"
                        ))
                    }
                });
            }
            // 诊断：选中若干整行再按 Delete（`起:止`，0 起、含止）。
            "--diag-text-cut-rows" => {
                let v = it.next().ok_or("--diag-text-cut-rows 需要 起:止")?;
                let (a, b) = v
                    .split_once(':')
                    .ok_or("--diag-text-cut-rows 格式是 起:止")?;
                let a: usize = a.parse().map_err(|e| format!("起始行不是数字：{e}"))?;
                let b: usize = b.parse().map_err(|e| format!("结束行不是数字：{e}"))?;
                diag_text_cut_rows = Some((a, b));
            }
            // 诊断：会话规则里带上「忽略空白」——在**读盘对齐之前**生效。
            "--diag-ignore-ws" => {
                let v = it.next().ok_or("--diag-ignore-ws 需要 0|1")?;
                diag_ignore_ws = Some(match v.as_str() {
                    "0" => false,
                    "1" => true,
                    other => return Err(format!("--diag-ignore-ws 只认 0|1：{other}")),
                });
            }
            // 诊断：打开之后替用户按 N 次「忽略空白」（走按钮同一个入口）。
            "--diag-toggle-ignore-ws" => {
                let v = it.next().ok_or("--diag-toggle-ignore-ws 需要次数")?;
                diag_toggle_ignore_ws =
                    Some(v.parse::<usize>().map_err(|e| format!("次数不是数字：{e}"))?);
            }
            // 诊断：**第二次按下**（`<left|right>:<行>:<列>`）——造"两栏代数追平"现场。
            "--diag-text-click2" => {
                let v = it.next().ok_or("--diag-text-click2 需要 left|right:行:列")?;
                let mut it2 = v.split(':');
                let side = it2.next().unwrap_or("");
                let row: usize = it2
                    .next()
                    .and_then(|x| x.parse().ok())
                    .ok_or_else(|| format!("--diag-text-click2 行号不对：{v}"))?;
                let col: usize = it2
                    .next()
                    .and_then(|x| x.parse().ok())
                    .ok_or_else(|| format!("--diag-text-click2 列号不对：{v}"))?;
                diag_text_click2 = Some(match side {
                    "left" => (false, row, col),
                    "right" => (true, row, col),
                    other => return Err(format!("--diag-text-click2 只认 left/right：{other}")),
                });
            }
            // 诊断：在行号地址框里敲进去并回车（走 `jump_to_addr` 同一个入口）。
            "--diag-goto" => {
                let v = it.next().ok_or("--diag-goto 需要一段地址")?;
                diag_goto = Some(v);
            }
            // 诊断：模拟一次按下 `<left|right>:<行>:<列>`（状态栏「当前位置」只认按下）。
            "--diag-text-click" => {
                let v = it.next().ok_or("--diag-text-click 需要 left|right:行:列")?;
                let mut it2 = v.split(':');
                let side = it2.next().unwrap_or("");
                let row = it2
                    .next()
                    .and_then(|s| s.parse::<usize>().ok())
                    .ok_or_else(|| format!("--diag-text-click 行号不对：{v}"))?;
                let col = it2
                    .next()
                    .and_then(|s| s.parse::<usize>().ok())
                    .ok_or_else(|| format!("--diag-text-click 列号不对：{v}"))?;
                let right = match side {
                    "left" => false,
                    "right" => true,
                    other => return Err(format!("--diag-text-click 侧别只认 left|right：{other}")),
                };
                diag_text_click = Some((right, row, col));
            }
            // 诊断：行号地址看哪一侧（左 / 右）。
            "--diag-addr-side" => {
                let v = it.next().ok_or("--diag-addr-side 需要 left|right")?;
                diag_addr_right = Some(match v.as_str() {
                    "left" => false,
                    "right" => true,
                    other => return Err(format!("--diag-addr-side 只认 left|right：{other}")),
                });
            }
            // 诊断：写快照之前模拟"翻 N 页"（每步都折行 + 对行高）。
            "--diag-scroll-steps" => {
                let v = it.next().ok_or("--diag-scroll-steps 需要页数")?;
                diag_scroll_steps = v
                    .parse::<usize>()
                    .map_err(|e| format!("--diag-scroll-steps 不是数字：{e}"))?;
            }
            // 诊断：写快照之前让导航条滚轮走 N 格（正 = 下）。
            "--diag-nav-wheel" => {
                let v = it.next().ok_or("--diag-nav-wheel 需要格数")?;
                diag_nav_wheel = v
                    .parse::<i32>()
                    .map_err(|e| format!("--diag-nav-wheel 不是整数：{e}"))?;
            }
            "--diag-used-mb" => {
                let v = it.next().ok_or("--diag-used-mb 需要 MB 数")?;
                diag_used_mb = Some(
                    v.parse::<u64>()
                        .map_err(|e| format!("--diag-used-mb 不是数字：{e}"))?,
                );
            }
            // 诊断：把"磁盘剩余空间"注成固定值（MB），验空间闸。
            "--diag-free-mb" => {
                let v = it.next().ok_or("--diag-free-mb 需要 MB 数")?;
                diag_free_mb = Some(
                    v.parse::<u64>()
                        .map_err(|e| format!("--diag-free-mb 不是数字：{e}"))?,
                );
            }
            "--diag-text-pair" => {
                let left = it.next().ok_or("--diag-text-pair 需要左路径")?;
                let right = it.next().ok_or("--diag-text-pair 需要右路径")?;
                diag_text_pair.push((left, right));
            }
            // 诊断：跑一次压力任务。验证三条判据（能报进度 / 能取消 / 界面不卡）。
            // 展开某个相对路径。判据要断言展开后第几行是什么，
            // 而展开是鼠标点击的结果，命令行造不出来。
            "--diag-toggle" => {
                let v = it.next().ok_or("--diag-toggle 需要一个相对路径")?;
                diag_toggle.push(v.to_string());
            }
            // P0 的选中：`<行号>:<left|right>[:ctrl|shift]`，可重复（按顺序执行，
            // 于是 Ctrl / Shift 这种"连续动作"能一次造出来）。`reset` = 触发一次重投影。
            "--diag-select" => {
                let v = it
                    .next()
                    .ok_or("--diag-select 需要 行号:侧[:修饰键] 或 reset")?;
                diag_select.push(v.to_string());
            }
            // 视图过滤器。判"大目录只看差异"要用它造出非默认视图。
            "--diag-filter" => {
                let v = it.next().ok_or("--diag-filter 需要一个过滤器键")?;
                diag_filter = Some(v.to_string());
            }
            // 展开族：判据要能造出"全部展开 / 折叠某一支"的现场（P2）。
            // 值：`all` = 全部展开，`collapse` = 全部收起，
            // `+rel` = 展开这一支，`-rel` = 折叠这一支。
            "--diag-expand" => {
                let v = it
                    .next()
                    .ok_or("--diag-expand 需要 all / collapse / +相对路径 / -相对路径")?;
                diag_expand.push(v.to_string());
            }
            // 再给一份"选中之后再展开"的动作（顺序是判据的一部分）。
            "--diag-expand-after" => {
                let v = it
                    .next()
                    .ok_or("--diag-expand-after 需要 all / collapse / +相对路径 / -相对路径")?;
                diag_expand_after.push(v.to_string());
            }
            "--diag-nav" => {
                let v = it.next().ok_or("--diag-nav 需要 next / prev")?;
                diag_nav.push(v.to_string());
            }
            "--diag-touch" => {
                let v = it.next().ok_or("--diag-touch 需要 <相对路径>:<秒>")?;
                diag_touch.push(v.to_string());
            }
            "--diag-addr" => {
                let v = it.next().ok_or("--diag-addr 需要 <left|right>:<路径>")?;
                diag_addr.push(v.to_string());
            }
            "--diag-shift-orig" => {
                let v = it.next().ok_or("--diag-shift-orig 需要 <相对路径>:<秒>")?;
                diag_shift_orig.push(v.to_string());
            }
            "--diag-refresh" => {
                // 值 = 连按几次（`2` 就是"连按两次 F5"，判"标记不许少"用）。
                let v = it.next().ok_or("--diag-refresh 需要次数")?;
                diag_refresh.push(v.to_string());
            }
            "--diag-filter-after" => {
                let v = it.next().ok_or("--diag-filter-after 需要一个过滤器键")?;
                diag_filter_after = Some(v.to_string());
            }
            "--diag-key" => {
                let v = it
                    .next()
                    .ok_or("--diag-key 需要 up / down / left / right / enter / ctrl-a / ctrl-f / esc / f3 / shift-f3")?;
                diag_key.push(v.to_string());
            }
            "--diag-find" => {
                let v = it.next().ok_or("--diag-find 需要一个查找词")?;
                diag_find = Some(v.to_string());
            }
            "--diag-find-step" => {
                let v = it.next().ok_or("--diag-find-step 需要 next / prev")?;
                diag_find_step = Some(match v.as_str() {
                    "next" => false,
                    "prev" => true,
                    other => return Err(format!("--diag-find-step 要 next 或 prev，收到：{other}").into()),
                });
            }
            "--diag-big-rows" => {
                let v = it.next().ok_or("--diag-big-rows 需要一个行数")?;
                diag_big_rows = Some(
                    v.parse::<usize>()
                        .map_err(|e| format!("行数不是数字：{e}"))?,
                );
            }
            "--diag-log-lines" => {
                let v = it.next().ok_or("--diag-log-lines 需要一个行数")?;
                diag_log_lines = Some(v.parse::<u32>().map_err(|e| format!("行数不是数字：{e}"))?);
            }
            "--diag-task" => {
                let v = it.next().ok_or("--diag-task 需要一个次数")?;
                diag_task = Some(v.parse::<u64>().map_err(|e| format!("次数不是数字：{e}"))?);
            }
            "--diag-cancel-after" => {
                let v = it.next().ok_or("--diag-cancel-after 需要毫秒数")?;
                diag_cancel_after_ms =
                    Some(v.parse::<u64>().map_err(|e| format!("毫秒不是数字：{e}"))?);
            }
            // 诊断：灌一批未登记的高频事件，验证白名单真的拦得住。
            "--diag-log-flood" => {
                let v = it.next().ok_or("--diag-log-flood 需要一个次数")?;
                diag_log_flood = Some(v.parse::<u64>().map_err(|e| format!("次数不是数字：{e}"))?);
            }
            // 仅供诊断：验证崩溃记录能生成。release 版不编译这个分支，
            // 所以用户拿到的包里不存在"一条命令就能让它崩"的入口。
            #[cfg(debug_assertions)]
            "--diag-panic" => {
                panic!("diagnostic panic triggered by --diag-panic");
            }
            "--help" | "-h" => {
                println!("{}", HELP);
                return Ok(());
            }
            other if other.starts_with('-') => {
                // 已登记、但本阶段还没实现的诊断口：吞掉属于它的值，记一笔，继续跑。
                // 判断顺序在"未知参数"之前——两组都靠 `starts_with('-')` 进场，
                // 谁先谁后决定了"认识"能不能盖住"不认识"。
                if let Some((name, arity)) =
                    PENDING_DIAG.iter().find(|(name, _)| *name == other)
                {
                    for _ in 0..*arity {
                        let _ = it.next();
                    }
                    diag_pending.push((*name).to_string());
                } else {
                    return Err(format!("未知参数：{}（--help 看用法）", other));
                }
            }
            // 不带 `-` 的一律当路径收着：右键菜单/命令行拖入就是这种形状。
            //
            // ⚠ 注册表里那条命令写的是 `"%1" "%2"`（为了支持"选中两个一起比"），
            // 但只选一个时 Windows **不会**把 `%2` 展开，而是原样递一个字面量 `%2`。
            // 不过滤的话它就变成一个"路径叫 %2"的位置参数，两个文件比变成
            // "一个文件 + 一个不存在的东西"——四态判定直接落空。
            path if path.starts_with('%') && path.len() == 2 => {}
            path => positional.push(path.to_string()),
        }
    }

    // 没实现的命令名：参数解析完了才判得了（`--dump-state` 可能排在 `--diag-dispatch` 后面）。
    if let Some(name) = unknown_command {
        if dump_state_to.is_some() {
            diag_pending.push(format!("--diag-dispatch {name}"));
        } else {
            return Err(format!("未知命令名：{}", name));
        }
    }

    // 分块窗口的诊断开关：解析完就定死（`OnceLock`，进程内只设一次）。
    //
    // 放在这里而不是解析循环里：循环在处理每个参数时 `diag_text_*` 还在变，
    // 定死了就只认第一个（`s90` 一次只传一组）。也保证"没传任何诊断参数"时
    // 就是默认值（不强制分块、块大小用配置）。
    pc_platform::diag::set(pc_platform::diag::TextStreamDiag {
        force_stream: diag_stream_all,
        chunk_bytes: diag_chunk_bytes,
        resident: diag_resident,
        huge_bytes: diag_huge_mb.map(|mb| mb.saturating_mul(1024 * 1024)),
        avail_bytes: diag_avail_mb.map(|mb| mb.saturating_mul(1024 * 1024)),
        force_readonly: diag_force_readonly,
        free_bytes: diag_free_mb.map(|mb| mb.saturating_mul(1024 * 1024)),
        text_save_ask: diag_text_save_ask,
        fail_after: diag_save_fail,
        budget_mb: diag_budget_mb,
        text_fill: diag_text_fill,
        text_dirty_rows: diag_text_dirty,
        text_type2: diag_type2,
        text_missing: diag_missing,
        text_del_missing: diag_del_missing,
        text_del_missing_right: diag_del_missing_right,
        text_insert_row: diag_insert_row,
        text_select_rows: diag_select_rows,
        text_clear_rows: diag_clear_rows,
        text_viewport: diag_viewport,
        dump_align: diag_dump_align,
        text_missing_right: diag_missing_right,
        budget_answer: diag_budget_answer,
        make_editable: diag_make_editable,
        stale_before_save: diag_stale_before_save,
        scroll2_rows: diag_scroll2,
        text_addr: diag_text_addr,
        text_back: diag_text_back,
        text_block: diag_text_block,
        nav_frac: diag_nav_frac,
        scroll3_rows: diag_scroll3,
        text_edit2: diag_edit2,
        align_from: diag_align_from,
        text_paste: diag_paste,
        text_save2: diag_save2,
        bench_tamper: diag_bench_tamper,
        bench_open: diag_bench_open,
        bench_commit: diag_bench_commit,
        landing: diag_landing,
        caret_only: diag_caret_only,
        text_undo: diag_undo,
        text_redo: diag_redo,
        scroll_rows: diag_scroll_rows,
        align_get: diag_align_get,
        align_all: diag_align_all,
        wheel_down: diag_wheel_down,
        wheel_up: diag_wheel_up,
        advance_rows: diag_text_advance,
        text_edit: diag_text_edit,
        text_type: diag_text_type,
        text_enter: diag_text_enter,
        text_del: diag_text_del,
        text_save: diag_text_save,
        jump_percent: diag_jump_percent,
        view: match (diag_view_w, diag_view_h) {
            (Some(w), Some(h)) => Some((w, h)),
            _ => None,
        },
        overlap_rows: diag_overlap,
        used_mb: diag_used_mb,
        text_frac: diag_text_frac,
        text_active: diag_text_active,
        text_hover: diag_text_hover,
        strip_h: diag_strip_h,
        paint_frames: diag_paint,
        nav_wheel: diag_nav_wheel,
        scroll_steps: diag_scroll_steps,
        addr_right: diag_addr_right,
        text_click: diag_text_click,
        goto: diag_goto,
        text_join: diag_text_join,
        text_join_next: diag_text_join_next,
        text_cut_rows: diag_text_cut_rows,
        prompt_button: diag_prompt_button,
        text_edit_right: diag_text_edit_right,
        text_click2: diag_text_click2,
        active_right: diag_active_right,
        ignore_ws: diag_ignore_ws,
        toggle_ignore_ws: diag_toggle_ignore_ws,
    });

    // 「还没做」必须说出来，不能静默吞掉——不然判据的红会看起来像"功能坏了"。
    // 两个去处：
    //
    // 1. stderr：人手敲 `--diag-text-pair` 时当场看得见；
    // 2. `PC_DIAG_UNIMPL` 指的文件：判据脚本把 exe 的 stderr 吞了（`capture_output`），
    //    总跑器给每次调用设这个变量，于是"这一条为什么红"能一路带进报告。
    if !diag_pending.is_empty() {
        for name in &diag_pending {
            eprintln!("{APP_NAME}: 诊断口尚未实现：{name}");
        }
        if let Some(path) = std::env::var_os("PC_DIAG_UNIMPL") {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(PathBuf::from(path))
            {
                for name in &diag_pending {
                    let _ = writeln!(f, "{name}");
                }
            }
        }
    }

    // 便携定位：配置、状态、日志默认都在 exe 旁边。不写注册表、不写用户目录，
    // 这样"复制整个目录"就是迁移。
    //
    // 这一份是**读配置之前**的日志：那时还不知道用户把日志目录改到哪了，
    // 先落在 exe 旁边——启动早期的失败（配置坏了、语言包缺了）不能因为
    // "还没读到日志目录"而丢掉。读完配置后换成用户选的目录（见下面 `log`）。
    let boot_log = AppLog::new(data_dir.join("Logs"));

    let mode = if dump_state_to.is_some() { "dump" } else { "gui" };
    let started = DiagEvent::new(
        Level::Info,
        format!("start version={} mode={}", env!("CARGO_PKG_VERSION"), mode),
    );
    // 日志是诊断手段，不该成为新的失败点：写不进去就退到 stderr，继续启动。
    match boot_log.append(&started) {
        // 把日志的**绝对路径**写进去：不然用户报"日志里没看到"时，
        // 第一件事永远是互相确认"你看的是哪个文件"（实测就是这么绕了一圈）。
        Ok(path) => {
            let _ = boot_log.append(&DiagEvent::new(
                Level::Info,
                format!("log file {}", path.display()),
            ));
        }
        Err(e) => eprintln!("{}: 日志写入失败（继续运行）：{}", APP_NAME, e),
    }

    // 双击启动时 Windows 给控制台子系统分配的那个黑窗口，在 GUI 模式藏掉。
    //
    // 位置有讲究：必须在 `--cli` / `--mcp` 两条分支 return **之后**（它们要 stdout），
    // 又要在建窗之前（黑窗口晚一帧才消失会很怪）。
    if pc_platform::console::hide_own_console() {
        let _ = boot_log.append(&DiagEvent::new(
            Level::Info,
            "console hidden (own console)".to_string(),
        ));
    }

    // ⚠ 必须在建主窗口之前读完：主题决定窗口首帧的颜色，
    // 读晚了会先闪一帧默认色（见 `docs/CONVENTIONS.md` · 启动时序）。
    let config_path = data_dir.join("config.toml");
    let config = load_config(&config_path, &boot_log);
    // 之后所有取配置都经 `config.effective()`，写经 `config.set()`。
    let settings = config.effective().clone();

    // 日志落点：用户选了就用用户的，留空 = exe 旁的 `Logs`；选过的目录不可写
    // （盘拔了、网络路径断了）就回落并留痕——**不能静默**，否则用户看着
    // 自己选的目录里一条日志都没有，只会以为日志功能坏了。
    let (log_dir, log_dir_problem) = resolve_log_dir(&settings.log.dir, &data_dir);
    // 崩溃报告跟着日志目录走：先按 exe 旁装一道（读配置前就可能崩），这里改过去。
    pc_platform::crash::install(log_dir.clone());
    let log = AppLog::new(log_dir.clone());
    let today = pc_platform::clock::now();
    let purged = pc_platform::log::purge_old_logs(
        &log_dir,
        settings.log.keep_days,
        (
            today.year as i32,
            today.month as u32,
            today.day as u32,
        ),
    );
    let _ = log.append(&DiagEvent::new(
        Level::Info,
        format!(
            "log dir={} keep_days={} purged={}",
            log_dir.display(),
            settings.log.keep_days,
            purged
        ),
    ));
    if let Some(reason) = &log_dir_problem {
        let _ = log.append(&DiagEvent::new(
            Level::Warn,
            format!("log dir fallback: {}", reason),
        ));
    }

    // 老版本生成的 config.toml 里没有新加的段（比如 `[log.sources]`），
    // 缺少的项会**静默用默认值**——用户打开文件看不见这一项，也就无从改起。
    // 这里如实说一声，而不是替他改文件（改用户的配置比不提示更糟）。
    if let Ok(text) = std::fs::read_to_string(&config_path) {
        if !text.contains("[log.sources]") {
            let _ = log.append(&DiagEvent::new(
                Level::Info,
                "config.toml has no [log.sources]; using built-in defaults (delete the file to regenerate)"
                    .to_string(),
            ));
        }
    }
    let lang = load_lang(&exe_dir, &settings.ui.language, &log);

    // 已装右键菜单的用户：启动时把当前语言文案与可文本比较扩展名表同步给 DLL
    // （DLL 只读注册表）。便携版未注册，这里什么都不写。
    if let Ok(exe) = std::env::current_exe() {
        let _ = pc_platform::shell_menu::sync_metadata(
            &exe,
            &shell_texts(&lang),
            &text_exts_value(&settings),
        );
    }

    // 会话日志归档：每次启动清一次。
    //
    // 不复刻旧栈的 last-purge.txt 每日标记：读一遍目录 + 删几个文件是毫秒级，
    // 而那个标记文件会多出"标记丢了 / 写不进去"两条分支。
    // 规则（条数未达上限时一份都不清）在 pc_core::log_archive，那边有单测。
    {
        let dir = pc_platform::session_log::dir(&data_dir);
        let removed = pc_platform::session_log::purge(
            &dir,
            settings.log.session_keep_days,
            settings.log.session_keep_count,
            pc_platform::clock::unix_now(),
            pc_platform::clock::utc_offset_secs(),
        );
        if removed > 0 {
            let _ = log.append(&DiagEvent::new(
                Level::Info,
                format!("session log archive: purged {removed}"),
            ));
        }
    }

    // 「与左侧比较」走不通：当面说一句。
    //
    // dump 模式（判据）只写 stderr——弹一个等点击的框会让脚本卡死在那儿，
    // 而"自动化被对话框挡住"是排查起来最费时的一类问题。
    if let Some(msg) = pair_with_error {
        if dump_state_to.is_some() {
            eprintln!("{APP_NAME}: {msg}");
        } else {
            pc_platform::modal::message_box(APP_NAME, &msg);
        }
        return Ok(());
    }

    // 只读：注册状态 + 记住的左侧。一行一条，脚本好读。
    if shell_status {
        let exe = std::env::current_exe().map_err(|e| format!("取不到程序路径：{e}"))?;
        println!("registered={}", pc_platform::shell_menu::is_registered(&exe));
        println!("strategy={}", pc_platform::shell_menu::detect_strategy().name());
        println!("build={}", pc_platform::shell_menu::windows_build());
        println!("arch={}", pc_platform::shell_menu::host_arch());
        println!(
            "left={}",
            pc_platform::shell_menu::left_path().unwrap_or_default()
        );
        println!(
            "left_kind={}",
            pc_platform::shell_menu::left_kind().unwrap_or_default()
        );
        return Ok(());
    }

    if shell_forget {
        pc_platform::shell_menu::clear_left().map_err(|e| format!("清不掉左侧：{e}"))?;
        return Ok(());
    }

    // 注册 / 注销系统右键菜单：安装器/卸载器调用；便携版没有界面入口。
    if shell_register || shell_unregister {
        let exe = std::env::current_exe().map_err(|e| format!("取不到程序路径：{e}"))?;
        if shell_register {
            let strategy = match shell_strategy.as_deref() {
                Some(s) => pc_platform::shell_menu::MenuStrategy::parse(s)
                    .ok_or_else(|| format!("未知右键菜单策略：{s}"))?,
                None => pc_platform::shell_menu::detect_strategy(),
            };
            let exts = text_exts_value(&settings);
            pc_platform::shell_menu::register(&exe, &shell_texts(&lang), &exts, strategy)
                .map_err(|e| format!("注册失败：{e}"))?;
        } else {
            pc_platform::shell_menu::unregister().map_err(|e| format!("注销失败：{e}"))?;
        }
        return Ok(());
    }

    // 右键「设为比较左侧」到这里才处理：只记路径与类型（菜单标题由 DLL 现读）。
    // 处理完**直接退出**：这一步全程无窗口闪烁。
    if let Some(path) = pair_left {
        pc_platform::shell_menu::set_left(&path)
            .map_err(|e| format!("记不了比较左侧：{e}"))?;
        let _ = log.append(&DiagEvent::new(
            Level::Info,
            format!("shell menu: left = {path}"),
        ));
        return Ok(());
    }

    // 现场也在开窗之前读：窗口位置只能在建窗时给，事后挪窗口会闪一下。
    let state_path = data_dir.join("state.json");
    let (mut state, state_from_disk) = load_state(&state_path, &log);

    // 屏幕外校正（见 `docs/CONVENTIONS.md` · 屏幕外校正）：拔掉副屏之后，
    // 上次记的位置可能完全落在不存在的区域里——窗口"打开了"但用户永远看不到。
    let monitors = pc_platform::monitors::logical_monitors();
    let (window, fixes) = state.window.corrected(&monitors);
    state.window = window;
    for f in &fixes {
        let _ = log.append(
            &DiagEvent::new(
                Level::Warn,
                format!("state fixed {}: {} -> {}", f.key, f.from, f.to),
            )
            .with_code(ErrCode::StateOutOfRange {
                key: f.key.clone(),
            }),
        );
    }

    // dump 是**只读探针**：不能落 state。
    // 否则每跑一次 `--dump-state`，用户真实的窗口现场就被探针开的那一份覆盖了。
    // 交接单：读进来就当成"要开这条会话"，读完删掉（它只在启动那一瞬有用）。
    let mut detached = false;
    if let Some(path) = open_session.as_ref() {
        match config_io::read(path) {
            Ok(Some(text)) => match pc_core::Handoff::parse(&text) {
                Ok(h) => {
                    diag_open_pair = vec![(h.left, h.right)];
                    detached = true;
                    let _ = std::fs::remove_file(path);
                }
                Err(e) => {
                    let _ = log.append(
                        &DiagEvent::new(Level::Error, format!("handoff: {e}")).with_code(
                            ErrCode::PathUnreadable {
                                path: path.display().to_string(),
                            },
                        ),
                    );
                }
            },
            _ => {
                let _ = log.append(
                    &DiagEvent::new(Level::Error, "handoff missing").with_code(
                        ErrCode::PathUnreadable {
                            path: path.display().to_string(),
                        },
                    ),
                );
            }
        }
    }

    // 启动落点（04-§9.6 / §12.2）：
    //   1. 两个目录 → 文件夹比较页
    //   2. 两个文件 → **同样是文件夹比较页**，表格里只有一行（"合成行"）
    //   3. 其它（单路径 / 混合 / 无参数）→ 主页
    //
    // 第 2 条 2026-11-09 改过一次：以前两个能当文本的文件会被送去**文本比较页**，
    // 而那条路（P10）还没建起来——右键"与 X 比较"点完看到的是一个空页面。
    // 定稿 §9.6 写得很清楚：两个文件按文件夹比较页开，地址栏是两条完整路径、
    // 表格一行、右键还能直接进精确比较。文本比较以后是**显式入口**（右键「文本比较」），
    // 不在"给了两条路径"时替用户猜。
    // 两个文件：都在可文本比较范围（扩展名认，或嗅探像文本）→ 文本比较页；
    // 其余（含二进制/混合）→ 文件夹比较页的合成行 + 自动打开精确比较窗。
    let mut start_exact_pair: Option<(String, String)> = None;
    let start_compare = match positional.as_slice() {
        [a, b] => {
            let dir_a = std::path::Path::new(a).is_dir();
            let dir_b = std::path::Path::new(b).is_dir();
            match (dir_a, dir_b) {
                (true, true) => Some((ModuleKind::Folder, a.clone(), b.clone())),
                (false, false) => {
                    let same = a.eq_ignore_ascii_case(b);
                    let both_text = !same
                        && text_file_comparable(a, &settings.text.exts)
                        && text_file_comparable(b, &settings.text.exts);
                    if both_text {
                        Some((ModuleKind::Text, a.clone(), b.clone()))
                    } else {
                        start_exact_pair = Some((a.clone(), b.clone()));
                        Some((ModuleKind::Folder, a.clone(), b.clone()))
                    }
                }
                // 一目录一文件：说不清比什么，回主页，不猜。
                _ => None,
            }
        }
        _ => None,
    };

    // **单写者**：分离出去的新实例不写 state.json——
    // 两个实例各写一份，先退出的那份会被后退出的覆盖掉。
    let persist = dump_state_to.is_none() && !detached;

    // 日志出口：登记表 + 落盘。
    //
    // 三条边界，各管一段：
    // - **模块**（ui）只描述发生了什么，发 `LogEvent`，不判断值不值得记；
    // - **登记表**决定记不记——它是"哪些来源写日志"的唯一出处；
    // - **装配层**（这里）把用户配置翻成登记表。这是产品决策，一眼能看全。
    //
    // 为什么配置能管这件事：日志多还是少是**用户的主意**（他要不要留鼠标轨迹），
    // 按 `docs/CONVENTIONS.md` 归 `config.toml`。程序记性（窗口位置等）才归 `state.json`。
    let mut registry = LogRegistry::new();
    for (key, level_key) in &settings.log.sources {
        // `off` 由 `level_from_key` 返回 None = 不登记 = 不记。
        // 显式写 off 比删掉那一行好：下次打开配置还看得见这条曾经存在。
        if let Some(level) = pc_core::log_reg::level_from_key(level_key) {
            registry.register_key(key.clone(), level);
        }
    }
    let sink = std::rc::Rc::new(LogSink::new(AppLog::new(log_dir.clone()), registry));
    let log_port: std::rc::Rc<dyn LogPort> = sink.clone();

    // 写回配置：ui 不碰磁盘（见 `docs/CONVENTIONS.md` · 谁碰磁盘），落盘只在这里发生。
    //
    // 模板取**当前文件**而不是内置模板：用户手加的注释和自定义项都保住。
    // 文件读不了才退回内置模板——那种情况下能写出一个正确的配置比保注释重要。
    let save_path = config_path.clone();
    let sync_exe = std::env::current_exe().ok();
    let sync_dir = exe_dir.clone();
    let sync_log_dir = log_dir.clone();
    let save_config: std::sync::Arc<dyn Fn(&Settings) -> Result<(), String> + Send + Sync> =
        std::sync::Arc::new(move |s: &Settings| {
            let template = std::fs::read_to_string(&save_path)
                .unwrap_or_else(|_| pc_core::config::default_template());
            let text = pc_core::option_spec::to_toml(s, &template);
            pc_platform::atomic_write(&save_path, &text).map_err(|e| e.to_string())?;
            // 配置落盘后把语言文案与文本类型表同步给右键菜单 DLL（未注册时无操作）。
            if let Some(exe) = &sync_exe {
                let l = load_lang(&sync_dir, &s.ui.language, &AppLog::new(sync_log_dir.clone()));
                let _ = pc_platform::shell_menu::sync_metadata(
                    exe,
                    &shell_texts(&l),
                    &text_exts_value(s),
                );
            }
            Ok(())
        });

    // 重载语言包：改语言必须整包换掉，只改 tag 会留一半旧文案。
    // 与启动时同一个加载函数，外部 `lang/<tag>.lang` 也照样生效。
    let reload_dir = exe_dir.clone();
    let reload_log_dir = log_dir.clone();
    let reload_lang: std::sync::Arc<dyn Fn(&str) -> LangPack + Send + Sync> = std::sync::Arc::new(move |tag: &str| {
        let l = AppLog::new(reload_log_dir.clone());
        load_lang(&reload_dir, tag, &l)
    });

    let outcome = pc_ui::run(pc_ui::StartupOptions {
        title: APP_NAME,
        config: config.clone(),
        lang,
        dump_state_to,
        dump_async,
        diag_dispatch,
        diag_log_lines,
        diag_big_rows,
        diag_activate,
        diag_caret,
        diag_text_sel,
        diag_line_op,
        diag_copy_sel,
        diag_save_confirm,
        diag_task,
        diag_cancel_after_ms,
        diag_log_flood,
        state,
        state_from_disk,
        persist,
        log: Some(log_port),
        save_config: Some(save_config),
        load_lang: Some(reload_lang),
        // 文件系统能力由装配层注入：界面只问"在不在、是文件还是目录"，
        // 不自己 `std::fs`（见 `pc_core::integration::FileSystem` 的说明）。
        fs: std::sync::Arc::new(pc_platform::std_fs::StdFileSystem::new()),
        diag_open_pair,
        diag_text_pair,
        diag_dbl_row,
        diag_history,
        diag_edit_demo,
        diag_rules,
        diag_toggle,
        diag_select,
        diag_filter,
        diag_expand,
        diag_expand_after,
        diag_nav,
        diag_find,
        diag_find_step,
        diag_key,
        diag_filter_after,
        diag_refresh,
        diag_touch,
        diag_addr,
        diag_shift_orig,
        diag_detach,
        diag_tab_menu,
        diag_filter_flyout,
        diag_side,
        diag_copy,
        diag_copy_run,
        diag_copy_cancel_after,
        diag_align,
        diag_align_run,
        diag_ctx,
        diag_prerelease,
        diag_prerelease_tick,
        diag_copy_mode,
        diag_edit,
        start_compare,
        start_exact_pair,
        // **启动不恢复会话栈**（用户明确要求）：
        // - 双击 exe → 进主页，只看会话管理；
        // - 右键菜单/命令行 → 只开指定的那一条；
        // - 分离出来的实例 → 只接手交接的那一条。
        // 也就是说"上次开着哪些标签"不再自动重开——用户要接着用，从树上点。
        // 窗口尺寸、会话历史（树上的条目）、列宽这些现场照旧恢复。
        // 旗子保留：将来若要"继续上次"（比如启动参数 `--restore`），打开它就行。
        restore_sessions: false,
    });

    // ⚠ 不再在这里补写 `outcome.events`：事件在发生的那一刻已由 sink 写过一遍，
    // 这里再写就是**同一件事两行日志**。`events` 保留只为 dump 里的轨迹。

    if let Some(doc) = outcome.state {
        save_state(&state_path, &doc, &log);
    }
    Ok(())
}

/// 读状态。**四种结局都不许让程序打不开。**
///
/// | 情况 | 处理 |
/// |---|---|
/// | 文件不存在 | 用默认现场（首次运行），等退出时才写 |
/// | 读不了（权限/占用） | 用默认现场，日志记 Error |
/// | 解析失败 / 版本过高 | 原文件改名 `*.corrupt-<时间戳>` 留档，重建默认，日志记 Error |
/// | 值越界 | 夹回并留痕（`PC-E005`），不静默 |
///
/// 与 config 的同一条规矩：**损坏不静默、也不销毁**。状态丢了历史就没了，
/// 所以留档之后立刻重建——否则用户下次打开目录发现文件消失，会以为程序把现场吞了。
/// 读现场。返回 `(现场, 是否来自磁盘)`。
///
/// 第二个值是给界面用的：**只有"首次运行"才拿 config 里的窗口尺寸当默认**。
/// 没有这一位就只能靠"数值等于默认值"去猜，那种猜法在用户恰好把窗口调成
/// 默认大小的那天会失效。
fn load_state(path: &Path, log: &AppLog) -> (StateDoc, bool) {
    let path_str = path.display().to_string();

    match config_io::read(path) {
        Err(e) => {
            let _ = log.append(
                &DiagEvent::new(Level::Error, format!("state read failed: {e}"))
                    .with_code(ErrCode::PathUnreadable {
                        path: path_str.clone(),
                    }),
            );
            (StateDoc::default(), false)
        }

        Ok(None) => {
            // 首次运行。这里不写文件：写入统一发生在退出时，
            // 免得"启动就写一次、退出又写一次"，白白多一次磁盘操作。
            let _ = log.append(&DiagEvent::new(Level::Info, "state absent, first run"));
            (StateDoc::default(), false)
        }

        Ok(Some(text)) => match pc_core::state::parse(&text) {
            Ok((doc, repairs)) => {
                let doc_from_disk = true;
                for r in &repairs {
                    let _ = log.append(
                        &DiagEvent::new(
                            Level::Warn,
                            format!("state repaired {}: {} -> {}", r.key, r.from, r.to),
                        )
                        .with_code(ErrCode::StateOutOfRange { key: r.key.clone() }),
                    );
                }
                (doc, doc_from_disk)
            }
            Err(e) => {
                let parked = config_io::park_corrupt(path);
                let detail = match &parked {
                    Ok(p) => format!("state corrupt ({e}), parked as {}", p.display()),
                    Err(pe) => format!("state corrupt ({e}), park failed: {pe}"),
                };
                let _ = log.append(
                    &DiagEvent::new(Level::Error, detail).with_code(e.err_code(&path_str)),
                );

                if parked.is_ok() {
                    let fresh = StateDoc::default();
                    if let Ok(text) = pc_core::state::to_json(&fresh) {
                        let _ = pc_platform::atomic_write(path, &text);
                    }
                }
                (StateDoc::default(), false)
            }
        },
    }
}

/// 退出时落盘。失败只记日志：现场存不下来是遗憾，不该变成"关不掉"。
fn save_state(path: &Path, doc: &StateDoc, log: &AppLog) {
    let path_str = path.display().to_string();
    let text = match pc_core::state::to_json(doc) {
        Ok(t) => t,
        Err(e) => {
            let _ = log.append(&DiagEvent::new(
                Level::Warn,
                format!("state serialize failed: {e}"),
            ));
            return;
        }
    };

    match pc_platform::atomic_write(path, &text) {
        Ok(()) => {
            let _ = log.append(&DiagEvent::new(
                Level::Info,
                format!(
                    "state saved window={}x{}@{},{} maximized={} sessions={} bytes={}",
                    doc.window.width,
                    doc.window.height,
                    doc.window.x,
                    doc.window.y,
                    doc.window.maximized,
                    doc.sessions.len(),
                    text.len()
                ),
            ));
        }
        Err(e) => {
            let _ = log.append(
                &DiagEvent::new(Level::Warn, format!("state write failed: {e}"))
                    .with_code(ErrCode::StateWrite {
                        path: path_str.clone(),
                    }),
            );
        }
    }
}

/// 系统右键菜单要用的八条文案（跟着当前语言走）。
///
/// 收成一处：注册、启动同步、换语言同步都从这里取。
fn shell_texts(lang: &LangPack) -> pc_platform::shell_menu::ShellMenuText {
    use pc_core::lang::keys;
    pc_platform::shell_menu::ShellMenuText {
        set_left: lang.t(keys::SHELL_MENU_SET_LEFT).to_string(),
        with_prefix: lang.t(keys::SHELL_MENU_WITH_PREFIX).to_string(),
        with_file_text_suffix: lang.t(keys::SHELL_MENU_WITH_FILE_TEXT).to_string(),
        with_file_exact_suffix: lang.t(keys::SHELL_MENU_WITH_FILE_EXACT).to_string(),
        with_dir_suffix: lang.t(keys::SHELL_MENU_WITH_DIR).to_string(),
        compare_files_text: lang.t(keys::SHELL_MENU_COMPARE_FILES_TEXT).to_string(),
        compare_files_exact: lang.t(keys::SHELL_MENU_COMPARE_FILES_EXACT).to_string(),
        compare_folders: lang.t(keys::SHELL_MENU_COMPARE_FOLDERS).to_string(),
    }
}

/// 文本类型表（规范形、分号分隔）：DLL 用它决定菜单标题写「文本比较」还是「精确比较」。
fn text_exts_value(s: &Settings) -> String {
    pc_core::text_rules::parse_exts(&s.text.exts).join(";")
}

/// 这个路径能不能进文本比较页：只认配置里的可文本比较扩展名（与 DLL 标题同一口径；
/// 不做内容嗅探，保证“标题说文本比较、点开就是文本比较”）。
fn text_file_comparable(path: &str, exts: &str) -> bool {
    let name = std::path::Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    pc_core::text_rules::is_text_ext_allowed(name, exts)
}

/// 加载语言包：内置打底，exe 旁 `lang/<tag>.lang` 覆盖。
///
/// 三条都不许让程序打不开：读不了用内置、语言代码不认识退回 zh-CN、
/// 某一行写坏就跳过那一行。语言是显示问题，不是启动问题。
fn load_lang(exe_dir: &Path, requested: &str, log: &AppLog) -> LangPack {
    let path = exe_dir.join("lang").join(format!("{requested}.lang"));

    let external = match config_io::read(&path) {
        Ok(v) => v,
        Err(e) => {
            // 读不了（权限/占用）不是"没有"——记一条，但继续用内置。
            let _ = log.append(&DiagEvent::new(
                Level::Warn,
                format!("lang read failed: {e} path={}", path.display()),
            ));
            None
        }
    };

    let (pack, report) = pc_core::lang::load(requested, external.as_deref());

    if report.fell_back {
        let _ = log.append(
            &DiagEvent::new(
                Level::Warn,
                format!(
                    "lang {} not builtin, fell back to {}",
                    report.requested, report.resolved
                ),
            )
            .with_code(ErrCode::LangMissing {
                tag: report.requested.clone(),
            }),
        );
    }

    for issue in &report.issues {
        let _ = log.append(&DiagEvent::new(
            Level::Warn,
            format!("lang {:?} at line {}", issue.kind, issue.line),
        ));
    }

    let _ = log.append(&DiagEvent::new(
        Level::Info,
        format!(
            "lang tag={} entries={} external={}",
            report.resolved, report.entries, report.external_used
        ),
    ));

    pack
}

/// 读配置。**三种结局都不许让程序打不开。**
///
/// | 情况 | 处理 |
/// 日志目录：配置里写了就用写的，留空 = exe 旁的 `Logs`。
///
/// 返回 `(目录, 回落原因)`。用户选的目录不可写（盘拔了、网络路径断了、权限没了）时
/// 回落到默认——**但要把原因交回去记一条**：静默回落等于让用户去自己选的目录里
/// 找日志，那里一条都没有，他只会认为日志功能坏了。
///
/// 只在这里判断落点：启动日志与 `mcp` 的 `get_state` 都调它，
/// 免得两处各写一套、报出来的路径还不一样。
pub(crate) fn resolve_log_dir(configured: &str, data_dir: &Path) -> (PathBuf, Option<String>) {
    let default = data_dir.join("Logs");
    let raw = configured.trim();
    if raw.is_empty() {
        return (default, None);
    }
    let dir = PathBuf::from(raw);
    match pc_platform::log::ensure_writable_dir(&dir) {
        Ok(()) => (dir, None),
        Err(e) => (default, Some(format!("{}: {e}", dir.display()))),
    }
}

/// |---|---|
/// | 文件不存在 | 写默认模板，用默认值（首次运行） |
/// | 读不了（权限/占用） | 用默认值，日志记 Error |
/// | 解析失败 | 原文件改名 `*.corrupt-<时间戳>` 留档，用默认值继续 |
/// | 值超范围 | 夹回合法值，日志记 Warn 与 `PC-E004` |
///
/// 为什么损坏不重建：损坏的文件是排障线索，删掉就永远不知道原来写了什么。
fn load_config(path: &Path, log: &AppLog) -> ConfigService {
    let path_str = path.display().to_string();

    // 读文件这一步只有装配层能做（core 不碰磁盘）。
    // 拿到内容之后，"读得懂吗、缺项怎么办、越界夹不夹"全交给配置模块判定——
    // 这样"配置坏了"只有一套说法，不会 app 一套、界面一套。
    let text = match config_io::read(path) {
        Err(e) => {
            let mut cfg = ConfigService::boot(None);
            cfg.mark("read-failed", e.to_string());
            let _ = log.append(
                &DiagEvent::new(Level::Error, format!("config read failed: {e}")).with_code(
                    ErrCode::ConfigParse {
                        path: path_str.clone(),
                    },
                ),
            );
            cfg.register(pc_core::option_spec::OWNER_SHELL, pc_core::option_spec::SPECS);
            return cfg;
        }
        Ok(None) => {
            // 首次运行：写一份带注释的模板，用户打开就能看见有哪些项、怎么改。
            match pc_platform::atomic_write(path, &default_template()) {
                Ok(()) => {
                    let _ = log.append(&DiagEvent::new(Level::Info, "config created from template"));
                }
                Err(e) => {
                    // 写不了也要能启动：只读目录里跑程序是合法场景。
                    let _ = log.append(
                        &DiagEvent::new(Level::Warn, format!("config write failed: {e}"))
                            .with_code(ErrCode::ConfigWrite {
                                path: path_str.clone(),
                            }),
                    );
                }
            }
            let mut cfg = ConfigService::boot(None);
            cfg.register(pc_core::option_spec::OWNER_SHELL, pc_core::option_spec::SPECS);
            return cfg;
        }
        Ok(Some(t)) => t,
    };

    let mut cfg = ConfigService::boot(Some(&text));

    if let Some(err) = cfg.parse_error().map(|s| s.to_string()) {
        let parked = config_io::park_corrupt(path);
        let detail = match &parked {
            Ok(p) => format!("config corrupt, parked as {}", p.display()),
            // 连改名都失败：文件留在原地，下次启动会再报一次。
            // 这比静默覆盖安全——至少用户的原始内容还在。
            Err(pe) => format!("config corrupt, park failed: {pe}"),
        };
        cfg.mark("parked", detail.clone());
        let _ = log.append(
            &DiagEvent::new(Level::Error, format!("{detail} ({err})"))
                .with_code(ErrCode::ConfigParse {
                    path: path_str.clone(),
                }),
        );

        // 留档之后立刻重建一份默认配置。
        // 不重建的话，用户下次打开目录会发现 config.toml 消失了，
        // 以为程序把配置吞了——留档是给排障用的，不该制造新的困惑。
        if parked.is_ok() {
            if let Err(we) = pc_platform::atomic_write(path, &default_template()) {
                let _ = log.append(
                    &DiagEvent::new(Level::Warn, format!("config rebuild failed: {we}")).with_code(
                        ErrCode::ConfigWrite {
                            path: path_str.clone(),
                        },
                    ),
                );
            }
        }
    }

    // 启动记事统一从配置模块取：夹取、缺项、解析失败都在这儿，
    // 别再让 app 自己判断一遍"哪些算异常"。
    for n in cfg.notes() {
        let level = if n.kind == "clamped" { Level::Warn } else { Level::Info };
        let _ = log.append(&DiagEvent::new(level, format!("config {}: {}", n.kind, n.detail)));
    }

    cfg.register(pc_core::option_spec::OWNER_SHELL, pc_core::option_spec::SPECS);
    cfg
}

/// 解析诊断参数里的 `行` 或 `行:列`（列可选：不给就是"行首/行末"，由调用方定）。
///
/// 两条诊断口共用：`--diag-text-join`（退格）与 `--diag-text-join-next`（Delete）。
/// 给列是为了造出**行中删字符**那条路——它和"顶到行边再按一次"完全不是一回事，
/// 判据必须能把两者分开验。
fn parse_row_col(v: &str, flag: &str) -> Result<(usize, Option<usize>), String> {
    let parse = |x: &str, what: &str| {
        x.parse::<usize>()
            .map_err(|e| format!("{flag} 的{what}不是数字：{e}"))
    };
    match v.split_once(':') {
        Some((r, c)) => Ok((parse(r, "行号")?, Some(parse(c, "列号")?))),
        None => Ok((parse(v, "行号")?, None)),
    }
}

#[cfg(test)]
mod diag_gate_tests {
    use super::write_diag_requested;

    #[test]
    fn write_diag_flags_are_classified() {
        let a = vec!["--dump-state=out.json".to_string()];
        assert!(write_diag_requested(&a).is_none(), "只读类诊断不在拒绝名单");
        let b = vec!["--diag-copy-run".to_string()];
        assert_eq!(write_diag_requested(&b), Some("--diag-copy-run"));
        let c = vec!["--diag-align-run".to_string()];
        assert_eq!(write_diag_requested(&c), Some("--diag-align-run"));
        let d = vec!["--diag-text-save=0".to_string()];
        assert_eq!(write_diag_requested(&d), Some("--diag-text-save"));
        let e = vec!["--diag-align".to_string(), "rename:x.txt".to_string()];
        assert_eq!(write_diag_requested(&e), Some("--diag-align rename"));
        let f = vec!["--diag-align".to_string(), "rename-open".to_string()];
        assert!(write_diag_requested(&f).is_none(), "rename-open 只进编辑框不落盘");
        assert!(write_diag_requested(&[]).is_none());
    }
}
