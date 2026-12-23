//! 精确比较窗（**独立模态窗口**，04-§11.10）。
//!
//! # 形态
//!
//! 6 行 × 4 列的表：表头 / 比较对象 / CRC32 / MD5 / SHA256 / 二进制比较。
//! 表下是"正在计算第 X 个文件 …"＋进度条＋（取消 / 关闭）。
//!
//! # 三条口径
//!
//! 1. **勾了才算。** 只有勾选的行才读文件——全勾等于把两个文件读四遍
//!    （三档哈希 + 逐字节），大文件上是几十分钟的事。取消勾选只清「结果」那一格，
//!    已算出的值留着：再勾回来不必重算。
//! 2. **二进制那一行不给摘要**：两个值列显示**文件大小**，结果列只写「相同 / 不相同」，
//!    首差偏移与差异字节数放在表下那句摘要里。结果列只有百来像素，塞长句会被挤没
//!    （旧栈在这一格上返工过：搭档原话"有，但不到，被遮住了"）。
//! 3. **取消只在计算过程中可用**。取消不是错误：没轮到的行标「已取消」
//!    （`pc_core::exact::mark_unrun_cancelled`），不能让它们停在「计算中…」——
//!    那看起来像程序卡死。
//!
//! # 分层
//!
//! 判定在 `pc_core::exact`（勾选集 → 队列、结果归类、取消补标），读字节在
//! `pc_platform::exact`（文件句柄、进度、可叫停），这个窗口只做两件事：
//! **收集意图**（勾了哪几个）与**显示**（六行格子 + 一句摘要）。

use gpui::*;
use pc_core::exact::{
    digest_same, BinaryDiff, ExactMethod, ExactOutcome, ExactVerdict, FileDigest, METHOD_COUNT,
};
use pc_core::lang::{keys, LangPack};
use pc_core::{CancelToken, DumpState, FontRole, Msg, Role};

use crate::folder::ops::exact_txn::{summary_for, ExactSeed, ExactTxn};
use crate::i18n::{tf, I18n};
use crate::{Metrics, Shell, Theme};

mod render;

/// 精确比较报告回传：只交 `OpReport`（开窗方构造，落到控制器 `on_exact_report`）。
pub(crate) type ExactReportSink = std::rc::Rc<dyn Fn(crate::folder::ops::OpReport, &mut App)>;

/// 窗口宽度。
///
/// 比公共的 `progress::DLG_W`（760）宽：这一窗有个四列表，
/// 摘要一列要放得下 32 位十六进制，760 会让两个值列挤成"看不全"。
/// 980 在 1366 宽的屏上也放得下（居中开窗）。
pub(crate) const EXACT_W: f32 = 980.0;

/// 开窗时的中性高度，拿到句柄后换成 `fit()` 算的。
const OPEN_H: f32 = 460.0;

/// 四列的宽度：方式 / 结果 / 第一个文件 / 第二个文件。
const COL_MODE: f32 = 170.0;
const COL_RESULT: f32 = 104.0;

/// 摘要每行最多放多少个十六进制字符。
///
/// SHA-256 是 64 位字符，一行放不下（在 300px 的列里会溢出到隔壁列）。
/// 折成两行比裁掉后半截好——用户来这里就是要**对账**，看不到后半截等于没给。
const HEX_WRAP: usize = 32;

pub(crate) struct ExactDialogWindow {
    i18n: I18n,
    theme: Theme,
    metrics: Metrics,
    ui_family: SharedString,
    focus_handle: FocusHandle,

    /// 精确比较任务纯状态机（O-02）：勾选态/逐行结论/排队/取消令牌/进度/摘要都在这里。
    txn: ExactTxn,
    /// 回传通路（O-07）：结果只作为 `OpReport` 交回控制器，窗口不直接改树。
    report_sink: ExactReportSink,

    /// 自己这个窗口的句柄：算完之后要把高度收回来，而那时的回调里拿不到 `Window`。
    ///
    /// `AnyWindowHandle` 只是"窗口 id + 根视图类型"，不持有实体，存着不会成环。
    me: Option<AnyWindowHandle>,
}

impl ExactDialogWindow {
    /// 配置变更（主题 / 密度 / 字体）后由所属域控制器/门面转交新样式。
    pub(crate) fn set_style(&mut self, style: &crate::ViewStyle) {
        self.theme = style.theme;
        self.metrics = style.metrics;
        self.ui_family = style.ui_family.clone();
    }

    /// 是否有精确比较任务在跑（异步验收静止判据用）。
    pub(crate) fn is_running(&self) -> bool {
        self.txn.running().is_some()
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        paths: [String; 2],
        pack: LangPack,
        theme: Theme,
        metrics: Metrics,
        ui_family: SharedString,
        focus_handle: FocusHandle,
        me: AnyWindowHandle,
        origin: Option<(String, pc_core::RowKind)>,
        report_sink: ExactReportSink,
        diag: Option<(Vec<ExactMethod>, bool)>,
        cx: &mut Context<Self>,
    ) -> Self {
        // 诊断种子在**这里**算：判据要的是"开窗那一刻就已经是这个状态"。
        // 开窗后再补一次会落在写快照之后（见 `ExactSeed` 的注释）。
        let i18n = I18n::new(pack);
        let seed = diag.map(|(methods, stop)| seed_rows(&methods, stop, &paths, &i18n));
        let txn = ExactTxn::new(paths, origin, seed);
        Self {
            i18n,
            theme,
            metrics,
            ui_family,
            focus_handle,
            txn,
            report_sink,
            me: Some(me),
        }
        .tap_notify(cx)
    }

    /// 首帧重绘一次：开窗那一刻布局还是零尺寸，`fit()` 量到的高度会偏。
    fn tap_notify(self, cx: &mut Context<Self>) -> Self {
        let id = cx.entity().entity_id();
        cx.defer(move |app| app.notify(id));
        self
    }

    /// 这个窗口**此刻**应有的高度。
    ///
    /// 算错一次的代价是**按钮被窗口底边裁掉**（搭档 2026-11-09 截图：取消/关闭
    /// 只剩半个"关闭"）。所以不再手写"六行 × 行高 + 常数"那种估法——
    /// 那是把"每行都是一行字"当成了前提，而这张表里有两处会**折行**：
    /// 比较对象那两条绝对路径、SHA-256 那 64 位十六进制。
    ///
    /// 现在按**每一行实际占几行字**算，再交给公共件 [`crate::progress::fit_height`]
    /// 加上标题、按钮与内边距——复制/粘贴/删除三个窗都走那一份，口径只在一处。
    /// 这个窗口**此刻**应有的高度（客户区）。
    ///
    /// 三条都会让它变，所以**按勾选态预留**，不留"等算完再改"的余地：
    ///
    /// 1. 表里有两处会折行——比较对象那两条绝对路径、SHA-256 的 64 位十六进制；
    /// 2. 勾上一档之后，那一行的值列**一定会**变成 `planned_value_lines` 那么高；
    /// 3. 二进制那行算完会多一句摘要，算的过程中还会多一行进度。
    ///
    /// 真因（2026-11-09 搭档截图：「取消 / 关闭」只剩半个）：开窗时一行都没算，
    /// 高度按"每行都是一行字"定好；用户勾上四档后内容变高，窗口却没跟着长，
    /// 底部按钮就被挤出客户区。**勾选当场就要把将来的高度算进去**。
    pub(crate) fn fit(&self) -> f32 {
        let small = FontRole::Small;
        let size = self.theme.font_size(small);
        let line_h = size * 1.6;
        let file_w = (EXACT_W - crate::progress::DLG_PAD - COL_MODE - COL_RESULT) / 2.0;
        let one = |lines: usize| (size * 1.9).max(line_h * lines as f32) + 1.0;

        let checked = self.txn.checked();
        let rows = self.txn.rows();
        let paths = self.txn.paths();

        // 表头：四个列名都是一行。
        let mut table = one(1);
        // 比较对象：两条路径折几行就占几行（左右取多的那侧）。
        let l = wrap_path(&paths[0], file_w - 10.0, size).len();
        let r = wrap_path(&paths[1], file_w - 10.0, size).len();
        table += one(l.max(r).max(1));
        // 四行方式：勾上的按"算完会有几行"预留，没勾的按当前实际（通常是空）。
        for m in ExactMethod::ORDER {
            let i = m.index();
            let lines = if checked[i] {
                planned_value_lines(m).max(1)
            } else if m.is_binary() {
                1
            } else {
                let row = &rows[i];
                if row.first.hex.is_empty() {
                    1
                } else {
                    wrap_hex(&row.first.hex).len().max(wrap_hex(&row.second.hex).len())
                }
            };
            table += one(lines);
        }

        // 表下那句摘要：二进制算完就有，勾上它的那一刻就预留。
        let mut blocks = Vec::new();
        let binary_checked = checked[ExactMethod::Binary.index()];
        if !self.txn.summary().is_empty() || binary_checked {
            blocks.push((small, 1));
        }
        // 进度行（一句文案 + 6px 条）：**只在真在算时**预留。
        // 一直预留的话，算完之后那段空白就永远留在按钮上方（约 30px），
        // 看起来像窗口算错了高度。算完会收回来（见 `sync_height`）。
        // 注：`fit` 只在开窗、勾选当场（还没 start_next）、算完收尾（已 start_next）
        // 三处调用，与改造前 `busy = running || !queue.is_empty()` 的结果一致。
        let mut extra = table;
        if self.txn.running().is_some() {
            extra += line_h + self.metrics.gap.value() / 2.0 + 6.0;
        }

        crate::progress::fit_height(&self.theme, &self.metrics, &blocks, None, extra)
    }

    // ---------------------------------------------------------------- 勾选与计算

    /// 点了一行的勾选框。
    ///
    /// 勾完**当场**按新内容调窗口高度（`fit` 已把"这一行算完会有多高"算进去）：
    /// 拖到结果出来再调，用户会看到按钮先被挤出去、再跳回来。
    pub(crate) fn toggle_check(
        &mut self,
        method: ExactMethod,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start = self.txn.toggle_check(method);
        let h = self.fit();
        window.resize(size(px(EXACT_W), px(h)));
        if start {
            self.start_next(cx);
        }
        cx.notify();
    }

    /// 取队列里的下一条开始算；没有就收工。
    fn start_next(&mut self, cx: &mut Context<Self>) {
        let Some(job) = self.txn.start_next() else {
            return;
        };
        let method = job.method;
        crate::folder::ops::dialog_run::spawn_exact_job(
            cx,
            job,
            move |view: &mut ExactDialogWindow, ev| match ev {
                crate::folder::ops::dialog_run::ExactEv::Progress { file, done, total } => {
                    view.txn.on_progress(file, done, total)
                }
                crate::folder::ops::dialog_run::ExactEv::Partial { which, hex } => {
                    view.txn.show_partial(method, which, hex)
                }
            },
            |view, verdict, cx| view.finish_one(verdict, cx),
        );
        cx.notify();
    }

    /// 一条方式算完：填回自己那一行，接着算队列里的下一条。
    fn finish_one(&mut self, verdict: ExactVerdict, cx: &mut Context<Self>) {
        let mark = self.txn.finish_one(verdict, &self.i18n);
        self.start_next(cx);
        // 全部算完：把"算着的时候多留的进度行"收回去。
        if self.txn.running().is_none() {
            self.sync_height(cx);
        }
        // 比出「不相同」且这一对**来自某一行** → 把那一行标成特别差异（04-§11.10）。
        // 只有"与该行另一侧文件比较"带 origin：拿两行凑一对（选第一项那条路）不标，
        // 因为"特别差异"讲的是同一行的这两个文件。
        //
        // 延后一帧回传：`mark_special_pair` 要改主窗的树并重投影，正在更新的这个
        // 窗口不该在自己的更新里动别人（复制 / 对齐两个窗都守这条）。
        if mark.is_some() {
            // 比出「不相同」且这一对**来自某一行** → 作为 `OpReport` 交回控制器
            // （会话态效果 `MarkSpecial` 由控制器按当前树过滤后应用；窗口不直接改树）。
            self.emit_report(false, cx);
        }
        cx.notify();
    }

    /// 把只读结果包成 `OpReport` 延后一帧交回（不在自身更新里动主窗）。
    fn emit_report(&self, cancelled: bool, cx: &mut Context<Self>) {
        let op = crate::folder::ops::OpReport::from_exact(self.txn.snapshot_report(cancelled));
        let sink = self.report_sink.clone();
        cx.defer(move |app| sink(op, app));
    }

    /// 让窗口高度跟上内容。
    ///
    /// **必须延后一帧**：`fit()` 用的是刚更新的状态，而窗口重排在本帧末尾；
    /// 就地 `resize` 会与正在进行的布局打架（复制窗那边实测过同样的坑）。
    /// 高度只在 `fit()` 里算一次——算高和画高用的是同一批函数。
    fn sync_height(&mut self, cx: &mut Context<Self>) {
        let h = self.fit();
        let Some(win) = self.me else {
            return;
        };
        cx.defer(move |app| {
            let _ = win.update(app, |_view, window, _cx| {
                window.resize(size(px(EXACT_W), px(h)));
            });
        });
    }

    /// 取消：立旗并清空"勾过但没轮到"的队列。
    pub(crate) fn cancel_running(&mut self, cx: &mut Context<Self>) {
        let was_active = self.txn.running().is_some() || self.txn.queued() > 0;
        self.txn.cancel_running();
        if was_active {
            // 取消也作为只读报告交回（changed=false、取消不标特别差异）。
            self.emit_report(true, cx);
        }
        // 队列清空了就不再预留进度行，高度跟着收。
        self.sync_height(cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, _cx: &mut Context<Self>) {
        // 关窗 = 放弃：旗子交给后台，`Drop` 也兜一道。
        self.txn.dismiss();
        window.remove_window();
    }

    /// 按钮字母快捷键 / 回车 / Esc 的统一入口（与鼠标按钮走同一条动作）。
    ///
    /// 无输入框：直接按 C 取消（计算中）、X 关闭；回车 = 关闭，Esc = 取消/关闭。
    pub(crate) fn handle_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::foundation::dialog_keys::{self, K_CANCEL, K_CLOSE};
        let running = self.txn.running().is_some();
        match ev.keystroke.key.as_str() {
            "escape" => {
                if running {
                    self.cancel_running(cx);
                } else {
                    self.close(window, cx);
                }
                cx.stop_propagation();
            }
            "enter" => {
                self.close(window, cx);
                cx.stop_propagation();
            }
            _ => {
                if running && dialog_keys::matches(ev, K_CANCEL, false) {
                    self.cancel_running(cx);
                    cx.stop_propagation();
                } else if dialog_keys::matches(ev, K_CLOSE, false) {
                    self.close(window, cx);
                    cx.stop_propagation();
                }
            }
        }
    }
}

/// 算**一条**方式，返回这一行的结论。
///
/// 抽成自由函数是为了让两条路径共用同一份判定：
/// - 窗口里那条（后台线程，边算边报进度）；
/// - 诊断那条（同步算完再快照，判据要确定性）。
/// 两处各写一遍的话，判据验的就不是用户走的那条路了。
pub(crate) fn compute_verdict(
    method: ExactMethod,
    a: &str,
    b: &str,
    cancel: &CancelToken,
    on: &mut dyn FnMut(usize, u64, u64),
    // 一个文件的摘要出来了就先报上去（`which` = 0 左 / 1 右）。
    // 参数是**引用**：调用方要立刻拷进界面状态，不必在这里克隆一次。
    on_partial: &mut dyn FnMut(usize, &str),
) -> ExactVerdict {
    let mut verdict = ExactVerdict::idle(method);
    match method.hash_kind() {
        Some(kind) => {
            match pc_platform::exact::digest_file(a, kind, cancel, &mut |d, t| on(0, d, t)) {
                Ok(hex) => {
                    // 先报给界面，再继续算第二个文件。
                    on_partial(0, &hex);
                    verdict.first = FileDigest {
                        ok: true,
                        hex,
                        err: None,
                    }
                }
                Err(e) => {
                    verdict.cancelled = is_cancel(&Some(e.clone()));
                    verdict.first.err = Some(e.clone());
                    verdict.err = Some(e);
                    return verdict;
                }
            }
            // 两个文件之间也要查一次取消：等下一块才退会慢半拍。
            if cancel.is_cancelled() {
                verdict.cancelled = true;
                verdict.err = Some(Msg::new(keys::ERR_CANCELLED));
                return verdict;
            }
            match pc_platform::exact::digest_file(b, kind, cancel, &mut |d, t| on(1, d, t)) {
                Ok(hex) => {
                    on_partial(1, &hex);
                    verdict.second = FileDigest {
                        ok: true,
                        hex,
                        err: None,
                    }
                }
                Err(e) => {
                    verdict.cancelled = is_cancel(&Some(e.clone()));
                    verdict.second.err = Some(e.clone());
                    verdict.err = Some(e);
                    return verdict;
                }
            }
            // 同算法同输入：十六进制串相同 ⇔ 内容相同。不读第二遍文件。
            verdict.computed = true;
            verdict.same = digest_same(&verdict.first.hex, &verdict.second.hex);
        }
        None => match pc_platform::exact::compare_binary(a, b, cancel, &mut |d, t| on(0, d, t)) {
            Ok(d) => {
                verdict.computed = true;
                verdict.same = d.same;
                verdict.bin = Some(d);
            }
            Err(e) => {
                verdict.cancelled = is_cancel(&Some(e.clone()));
                verdict.err = Some(e);
            }
        },
    }
    verdict
}

/// 这个错误是不是"被取消"。
///
/// 以**旗标**为准、文案只做兜底：旗标可靠（是我们自己立的），
/// 文案比较会在改语言时失效。
fn is_cancel(err: &Option<Msg>) -> bool {
    matches!(err.as_ref().map(|m| m.key), Some(keys::ERR_CANCELLED))
}

/// 路径末段（进度行里只写文件名，不写整条路径——那一行放不下）。
fn file_name(path: &str) -> String {
    path.rsplit(['\\', '/'])
        .next()
        .unwrap_or(path)
        .to_string()
}

impl Drop for ExactDialogWindow {
    /// 窗口被关掉 = 不再算了。
    fn drop(&mut self) {
        self.txn.dismiss();
    }
}

impl Focusable for ExactDialogWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl DumpState for ExactDialogWindow {
    /// 判据要读的东西：勾选态、每行的结论与值、正在算哪一行、进度。
    ///
    /// 有这一份，判据就不必截图——截图是在判自己的绘制结果。
    fn dump_state(&self) -> serde_json::Value {
        self.txn.dump()
    }
}

/// 前面有多少个字节完全相同（「最后一个相同的字节位置」）。
///
/// `first_offset` 是首个不同字节的 0 基偏移 —— 它本身就等于"前面相同的字节数"：
/// 偏移 8000 处不同 = 前 8000 个字节全同，显示 `8000/9875`。
/// 完全相同则等于总大小；第 0 个字节就不同则为 0（一个都不相同）。
///
/// 抽出来是为了单测：这个数差一，用户看到的 `8000` 就变成 `7999` 或 `8001`，
/// 而他正是拿它去跟别人的输出对账的。
fn same_bytes(d: &BinaryDiff, size: u64) -> u64 {
    if d.same {
        size
    } else {
        (d.first_offset.max(0) as u64).min(size)
    }
}

/// 把一条绝对路径折成若干行，**每行不超过 `width` 像素**。
///
/// 断点优先落在**路径分隔符之后**：路径本来就是一段一段的，在 `\` 后面断开
/// 最接近用户读路径的习惯（`D://Tools//1系统工具//` / `6 输入法\WindInput.exe`）。
/// 单段本身超宽时才硬切——否则一行会撑出格子。
///
/// 为什么不用布局引擎的自动换行：一两百像素宽的格子里，纯 ASCII 长串在 CSS 规则下
/// 压根没有断点（`\` 不是可断字符），结果不是不换行就是溢出。自己按字宽算，
/// 结果与窗口宽度、字号、DPI 无关，截图与判据看到的是同一份。
fn wrap_path(path: &str, width: f32, size: f32) -> Vec<String> {
    // 字宽：ASCII 0.55 个字号、其余 1 个（与 `ctx_menu::text_width` 同一口径）。
    let ch_w = |c: char| if c.is_ascii() { size * 0.55 } else { size };
    let line_w = |s: &str| s.chars().map(ch_w).sum::<f32>();

    // 先按"分隔符后"切成段，每段自带结尾的分隔符。
    let mut segs: Vec<String> = Vec::new();
    let mut cur = String::new();
    for c in path.chars() {
        cur.push(c);
        if c == '\\' || c == '/' {
            segs.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        segs.push(cur);
    }

    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for seg in segs {
        // 单段就超宽：先结束当前行，再把这段按字宽硬切。
        if line_w(&seg) > width {
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            let mut piece = String::new();
            for c in seg.chars() {
                if line_w(&piece) + ch_w(c) > width && !piece.is_empty() {
                    lines.push(std::mem::take(&mut piece));
                }
                piece.push(c);
            }
            line = piece;
            continue;
        }
        // 放不下就换行，本段从头开始。
        if !line.is_empty() && line_w(&line) + line_w(&seg) > width {
            lines.push(std::mem::take(&mut line));
        }
        line.push_str(&seg);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// 某一档**算完之后**值列会占几行。
///
/// 各档的十六进制长度是固定的（CRC32 8 位、MD5 32 位、SHA-256 64 位），
/// 所以"还没算"的时候也说得准——窗口高度按这个预留，勾上就不必再变。
fn planned_value_lines(m: ExactMethod) -> usize {
    if m.is_binary() {
        return 1;
    }
    let len = match m {
        ExactMethod::Crc32 => 8,
        ExactMethod::Md5 => 32,
        _ => 64,
    };
    wrap_hex(&"0".repeat(len)).len()
}

/// 十六进制串折行：每 [`HEX_WRAP`] 个字符一行。
fn wrap_hex(s: &str) -> Vec<String> {
    if s.len() <= HEX_WRAP {
        return vec![s.to_string()];
    }
    s.as_bytes()
        .chunks(HEX_WRAP)
        .map(|c| String::from_utf8_lossy(c).to_string())
        .collect()
}


/// 诊断：算好一批方式，给出开窗时的初始状态。
///
/// 用**同步**计算，不是"开窗后异步算再等"：判据要确定性，
/// 而快照就写在下一帧的 defer 里，等后台线程的窗口期根本不够。
/// 计算走的是与用户路径同一个 `compute_verdict`。
fn seed_rows(
    methods: &[ExactMethod],
    stop_after_first: bool,
    paths: &[String; 2],
    i18n: &I18n,
) -> ExactSeed {
    let mut checked = [false; METHOD_COUNT];
    for m in methods {
        checked[m.index()] = true;
    }
    let mut rows: Vec<ExactVerdict> = ExactMethod::ORDER
        .iter()
        .copied()
        .map(ExactVerdict::idle)
        .collect();
    let cancel = CancelToken::new();
    for (i, m) in methods.iter().enumerate() {
        if stop_after_first && i > 0 {
            break;
        }
        rows[m.index()] = compute_verdict(
            *m,
            &paths[0],
            &paths[1],
            &cancel,
            &mut |_, _, _| {},
            &mut |_, _| {},
        );
    }
    if stop_after_first {
        pc_core::exact::mark_unrun_cancelled(&mut rows, checked);
    }
    let any_different = pc_core::exact::any_different(&rows);
    let summary = summary_for(&rows, checked, i18n);
    ExactSeed {
        checked,
        rows,
        summary,
        any_different,
    }
}

#[cfg(test)]
mod tests;


impl Shell {
    /// 同上，`diag` 给诊断用：`(要勾的方式, 算完第一条就取消)`。
    ///
    /// 诊断为什么走**同步算完再快照**：`--dump-state` 在本帧的 `defer` 里就写快照，
    /// 而真正的异步路径要等后台线程算完（下一次事件循环）。判据要的是确定性，
    /// 不是"睡一会儿再赌它算完了"。两种路径共用 `compute_verdict`，
    /// 所以判据验的判定逻辑与用户走的是同一份。
    pub(crate) fn open_exact_window_diag(
        &mut self,
        a: String,
        b: String,
        // 这一对来自哪一行（只有"与该行另一侧比"才给）：比出「不相同」时标特别差异用。
        origin: Option<(String, pc_core::RowKind)>,
        diag: Option<(Vec<ExactMethod>, bool)>,
        cx: &mut Context<Self>,
    ) {
        // P-04：复制 / 对齐操作框开着时不叠窗（读/写都算）。精确比较自身已有旧窗时仍按
        // 原有语义替换（同一时刻只核一对文件）。
        if self.other_op_dialog_alive(cx, crate::app::shell_prompt::OpDialog::Exact) {
            let roots = self.active_folder_roots_label();
            let msg = self.i18n.t(keys::LOG_ALIGN_BUSY).to_string();
            self.log_folder_entry_at(&roots, msg);
            return;
        }
        // 已经开着一个就先收掉：同一时刻只核一对文件。
        if let Some(old) = self.chrome_mut().and_then(|c| c.windows.exact.take()) {
            cx.defer(move |app| {
                let _ = old.update(app, |_view, window, _cx| window.remove_window());
            });
        }

        let tag = self.i18n.tag().to_string();
        let theme = self.theme;
        let metrics = self.metrics;
        let ui_family = self.ui_family.clone();
        let focus = cx.focus_handle();
        let sink = self.exact_report_sink(cx);
        let owner = self.main_hwnd;
        let title = self.i18n.t(keys::EXACT_TITLE).to_string();

        let (x, y) = pc_platform::window_rect::center_in_owner(owner, EXACT_W, OPEN_H)
            .unwrap_or((260.0, 180.0));
        let bounds = WindowBounds::Windowed(Bounds::new(
            point(px(x), px(y)),
            size(px(EXACT_W), px(OPEN_H)),
        ));

        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(bounds),
                titlebar: Some(TitlebarOptions {
                    title: Some(title.into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                window.focus(&focus);
                // 系统级模态：owner + 禁用主窗（与复制 / 对齐两个窗同一套，
                // 见 `pc_platform::modal` 的模块注释：禁用而不是盖遮罩）。
                pc_platform::modal::attach(owner, crate::hwnd_of(window));
                let (pack, _) = pc_core::lang::load(&tag, None);
                // 顺手把"这个窗口自己"的句柄交给视图：算完之后要收高度，
                // 而那时的回调里只有一个 `Context`，拿不到 `Window`。
                let me = window.window_handle();
                cx.new(|cx| {
                    ExactDialogWindow::new(
                        [a, b], pack, theme, metrics, ui_family, focus, me, origin, sink, diag, cx,
                    )
                })
            },
        );

        match opened {
            Ok(handle) => {
                if let Some(ch) = self.chrome_mut() {
                    ch.windows.exact = Some(handle.clone());
                }
                // 高度按内容算：这个窗的行数固定，写死 460 会在小字号下留一大片空白。
                let h = handle.clone();
                cx.defer(move |app| {
                    let _ = h.update(app, |view, window, _cx| {
                        // `fit()` 给的是客户区高度，`resize` 收的也是客户区高度，直接给
                        // （实测：要 350.7，`GetClientRect` 回来 351）。
                        window.resize(size(px(EXACT_W), px(view.fit())));
                    });
                });
            }
            Err(e) => {
                let roots = self.active_folder_roots_label();
                let msg = tf!(self.i18n, keys::ERR_DIALOG_OPEN, e);
                self.log_folder_entry_at(&roots, msg);
            }
        }
    }

    /// Esc / 关闭：收掉精确比较窗。返回真表示这次按键被吃掉了。
    pub(crate) fn close_exact_window(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(handle) = self.chrome_mut().and_then(|c| c.windows.exact.take()) else {
            return false;
        };
        // 与复制窗同一条规矩：不许在自己的更新里 `update` 另一个窗口（会重入 lease）。
        cx.defer(move |app| {
            let _ = handle.update(app, |_view, window, _cx| window.remove_window());
        });
        true
    }
}


