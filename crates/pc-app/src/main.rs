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
  --page <home|selftest> 启动落在哪一页（默认 home；selftest = 地基自检页）
  --dump-state <文件>   把当前视图状态写成 JSON 后退出（可测性钩子）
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
  --pair-left <路径>     由系统右键菜单调用：把这个路径记为「比较左侧」，不开窗口
  --pair-with <路径>     由系统右键菜单调用：与记住的左侧一起打开比较页
  --register-shell      注册系统右键菜单（与「系统右键菜单」页那两个按钮同一套）
  --unregister-shell    注销系统右键菜单
  --version, -V         打印版本
  --help, -h            打印本帮助";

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
fn run(exe_dir: PathBuf, data_dir: PathBuf) -> Result<(), String> {
    let mut dump_state_to: Option<PathBuf> = None;
    let mut diag_dispatch: Option<CommandId> = None;
    let mut diag_task: Option<u64> = None;
    let mut diag_cancel_after_ms: Option<u64> = None;
    let mut diag_log_flood: Option<u64> = None;
    let mut start_page: Option<pc_ui::Page> = None;
    // 可重复：每给一次开一条会话（多条标签才测得了拖拽）。
    let mut diag_open_pair: Vec<(String, String)> = Vec::new();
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
    let mut diag_copy: Option<bool> = None;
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
    // 注册 / 注销系统右键菜单：界面里那两个按钮走同一条路。
    // 留命令行入口是为了绿色版批量部署（以及让判据不必点坐标）。
    let mut pair_with_error: Option<String> = None;
    let mut shell_status = false;
    let mut shell_forget = false;
    let mut shell_register = false;

    let mut shell_unregister = false;

    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--dump-state" => {
                // ⚠ 必须给输出文件。旧栈的实测后果：不给的话下一个参数会被当成文件名，
                // 于是生成一个名叫 `--no-lang-dialog` 的垃圾文件。
                let p = it.next().ok_or("--dump-state 需要一个输出文件路径")?;
                dump_state_to = Some(PathBuf::from(p));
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
            // 启动落在哪一页。自检页默认隐藏之后，**验收脚本需要一条不靠点坐标的路**
            // 进去：坐标会随界面改动失效，参数不会。
            "--page" => {
                let v = it.next().ok_or("--page 需要一个页面名（home / selftest）")?;
                start_page = Some(pc_ui::Page::from_key(&v).ok_or_else(|| {
                    format!("未知页面：{}（可用：home / selftest）", v)
                })?);
            }
            "--diag-dispatch" => {
                let v = it.next().ok_or("--diag-dispatch 需要一个命令名")?;
                diag_dispatch = CommandId::from_key(&v);
                if diag_dispatch.is_none() {
                    return Err(format!("未知命令名：{}", v));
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
                    "left" => true,
                    "right" => false,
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
                    if parts.len() < 2
                        || parts[0].parse::<usize>().is_err()
                        || !matches!(parts[1], "left" | "right")
                        || !{
                            let a = parts.get(2).copied().unwrap_or("open");
                            matches!(
                                a,
                                "open" | "reveal" | "menu" | "pick-left" | "pair"
                                    | "pick-exact" | "pair-exact" | "mark-special"
                            ) || a == "exact"
                                || a.starts_with("exact:")
                        }
                    {
                        return Err(format!(
                            "--diag-ctx 每段都应写成 <行>:<left|right>:<动作>（open/reveal/menu/pick-left/pair/pick-exact/pair-exact/exact[:cmsb[!]]），收到：{one}"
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
                let v = it.next().ok_or("--diag-key 需要 up / down / ctrl-a")?;
                diag_key.push(v.to_string());
            }
            "--diag-find" => {
                let v = it.next().ok_or("--diag-find 需要一个查找词")?;
                diag_find = Some(v.to_string());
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
                return Err(format!("未知参数：{}（--help 看用法）", other));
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
        println!(
            "left={}",
            pc_platform::shell_menu::left_path().unwrap_or_default()
        );
        return Ok(());
    }

    if shell_forget {
        pc_platform::shell_menu::clear_left().map_err(|e| format!("清不掉左侧：{e}"))?;
        return Ok(());
    }

    // 注册 / 注销系统右键菜单：界面上的两个按钮走同一套函数，这里只是命令行入口。
    if shell_register || shell_unregister {
        let exe = std::env::current_exe().map_err(|e| format!("取不到程序路径：{e}"))?;
        if shell_register {
            pc_platform::shell_menu::register(&exe, &shell_texts(&lang))
                .map_err(|e| format!("注册失败：{e}"))?;
        } else {
            pc_platform::shell_menu::unregister().map_err(|e| format!("注销失败：{e}"))?;
        }
        return Ok(());
    }

    // 右键「设为比较左侧」到这里才处理：要把「与 X 比较」那一项的标题按当前语言
    // 重新写进注册表（注册表里存的是那一刻算好的字符串，不是活的模板）。
    // 处理完**直接退出**：A-14 要求这一步全程无窗口闪烁——选个左侧弹一整个应用出来，
    // 等于把用户的上下文打断。
    if let Some(path) = pair_left {
        let exe = std::env::current_exe().map_err(|e| format!("取不到程序路径：{e}"))?;
        pc_platform::shell_menu::set_left(&exe, &path, &shell_texts(&lang))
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
    let start_compare = match positional.as_slice() {
        [a, b] => {
            let dir_a = std::path::Path::new(a).is_dir();
            let dir_b = std::path::Path::new(b).is_dir();
            match (dir_a, dir_b) {
                (true, true) | (false, false) => {
                    Some((ModuleKind::Folder, a.clone(), b.clone()))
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
    let save_config: std::rc::Rc<dyn Fn(&Settings) -> Result<(), String>> =
        std::rc::Rc::new(move |s: &Settings| {
            let template = std::fs::read_to_string(&save_path)
                .unwrap_or_else(|_| pc_core::config::default_template());
            let text = pc_core::option_spec::to_toml(s, &template);
            pc_platform::atomic_write(&save_path, &text).map_err(|e| e.to_string())
        });

    // 重载语言包：改语言必须整包换掉，只改 tag 会留一半旧文案。
    // 与启动时同一个加载函数，外部 `lang/<tag>.lang` 也照样生效。
    let reload_dir = exe_dir.clone();
    let reload_log_dir = log_dir.clone();
    let reload_lang: std::rc::Rc<dyn Fn(&str) -> LangPack> = std::rc::Rc::new(move |tag: &str| {
        let l = AppLog::new(reload_log_dir.clone());
        load_lang(&reload_dir, tag, &l)
    });

    let outcome = pc_ui::run(pc_ui::StartupOptions {
        title: APP_NAME,
        config: config.clone(),
        lang,
        dump_state_to,
        diag_dispatch,
        diag_log_lines,
        diag_big_rows,
        start_page,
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
        diag_rules,
        diag_toggle,
        diag_select,
        diag_filter,
        diag_expand,
        diag_expand_after,
        diag_nav,
        diag_find,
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

/// 系统右键菜单要用的四条文案（跟着当前语言走）。
///
/// 收成一处：`--register-shell` 与 `--pair-left` 两条路都要它，各写一遍必对不齐。
fn shell_texts(lang: &LangPack) -> pc_platform::shell_menu::ShellMenuText {
    use pc_core::lang::keys;
    pc_platform::shell_menu::ShellMenuText {
        left: lang.t(keys::OPT_SHELL_LEFT_TEXT).to_string(),
        with_prefix: lang.t(keys::OPT_SHELL_WITH_PREFIX).to_string(),
        with_file_suffix: lang.t(keys::OPT_SHELL_WITH_SUFFIX_FILE).to_string(),
        with_dir_suffix: lang.t(keys::OPT_SHELL_WITH_SUFFIX_DIR).to_string(),
    }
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
