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

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui::*;
use pc_core::exact::{
    digest_same, BinaryDiff, ExactMethod, ExactOutcome, ExactVerdict, FileDigest, METHOD_COUNT,
};
use pc_core::lang::{keys, LangPack};
use pc_core::{CancelToken, DumpState, FontRole, Msg, Role};

use crate::i18n::{tf, I18n};
use crate::{Metrics, Shell, Theme};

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

/// 后台线程往界面推的事件。
enum Ev {
    /// 正在算第 `file` 个文件的第 `done/total` 个字节。
    Progress { file: usize, done: u64, total: u64 },
    /// **一个文件算完了**，摘要先出来（`which` = 0 左 / 1 右）。
    ///
    /// 为什么要单独报：大文件上两个摘要要算几分钟，"两个都算完才一次性交给界面"
    /// 会让表格在这几分钟里一片空白（搭档 2026-11-09 报的就是这个）。
    /// 算完一个就先显示一个——用户能看到进展，也能先拿这一个去对账。
    Partial { which: usize, hex: String },
}

/// 诊断用的初始状态：勾选态 + 已经算好的四行。
///
/// 为什么不在开窗后再"补一次勾选"：`cx.defer` 的执行顺序是注册顺序，
/// 而 `--dump-state` 的快照也排在一个 defer 里、比这里早注册——
/// 补的那一下必然落在写快照之后，判据读到的是"一档都没勾"。
/// 所以算好的状态**从构造函数进去**，不依赖任何时序。
pub(crate) struct DiagSeed {
    pub checked: [bool; METHOD_COUNT],
    pub rows: Vec<ExactVerdict>,
    pub summary: String,
    pub any_different: bool,
}

pub(crate) struct ExactDialogWindow {
    i18n: I18n,
    theme: Theme,
    metrics: Metrics,
    ui_family: SharedString,
    focus_handle: FocusHandle,

    /// 这一对文件的绝对路径：`[第一个, 第二个]`。
    paths: [String; 2],
    /// 四行勾选态，下标即行号。
    checked: [bool; METHOD_COUNT],
    /// 四行的结论。**勾选态与结论分开存**：取消勾选只影响显示，不影响已算出的值。
    rows: Vec<ExactVerdict>,
    /// 等着算的（点得快的时候会堆起来）。
    queue: VecDeque<ExactMethod>,
    /// 正在算的那一行。
    running: Option<ExactMethod>,
    /// 当前这次计算的取消旗。
    cancel: CancelToken,
    /// 进度：`(第几个文件, 已读, 总量)`。`None` = 没在算。
    progress: Option<(usize, u64, u64)>,
    /// 表下那句摘要（二进制首差 / 完成提示）。
    summary: String,
    /// 有没有算出"不相同"（交给 Shell 标特别差异要用）。
    any_different: bool,
    last_paint: Instant,
    /// 这次比较是**从哪一行**发起的（`rel + 行类别`）。
    ///
    /// 只有"与该行另一侧文件比较"这一条入口会带它。带上它，比出「不相同」时
    /// 才把那一对标成特别差异（04-§11.10：**同一行的两个文件**才标；
    /// 拿两行凑一对不算）。
    origin: Option<(String, pc_core::RowKind)>,
    /// 回传通路：标特别差异要动会话里的树，那在 `Shell` 手上。
    ///
    /// 用 `WeakEntity`：窗口比主窗活得更久时不至于把它吊着（关主窗就该一起消失）。
    shell: WeakEntity<Shell>,

    /// 自己这个窗口的句柄：算完之后要把高度收回来，而那时的回调里拿不到 `Window`。
    ///
    /// `AnyWindowHandle` 只是"窗口 id + 根视图类型"，不持有实体，存着不会成环。
    me: Option<AnyWindowHandle>,
}

impl ExactDialogWindow {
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
        shell: WeakEntity<Shell>,
        diag: Option<(Vec<ExactMethod>, bool)>,
        cx: &mut Context<Self>,
    ) -> Self {
        // 诊断种子在**这里**算：判据要的是"开窗那一刻就已经是这个状态"。
        // 开窗后再补一次会落在写快照之后（见 `DiagSeed` 的注释）。
        let i18n = I18n::new(pack);
        let seed = diag.map(|(methods, stop)| seed_rows(&methods, stop, &paths, &i18n));
        Self {
            i18n,
            theme,
            metrics,
            ui_family,
            focus_handle,
            paths,
            // 开局一个都不勾：勾了才读文件，不给用户"一开窗就在读 4GB"的惊吓。
            checked: seed.as_ref().map(|s| s.checked).unwrap_or([false; METHOD_COUNT]),
            rows: seed
                .as_ref()
                .map(|s| s.rows.clone())
                .unwrap_or_else(|| ExactMethod::ORDER.iter().copied().map(ExactVerdict::idle).collect()),
            queue: VecDeque::new(),
            running: None,
            cancel: CancelToken::new(),
            progress: None,
            summary: seed.as_ref().map(|s| s.summary.clone()).unwrap_or_default(),
            any_different: seed.as_ref().map(|s| s.any_different).unwrap_or(false),
            origin,
            shell,
            me: Some(me),
            last_paint: Instant::now(),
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

        // 表头：四个列名都是一行。
        let mut table = one(1);
        // 比较对象：两条路径折几行就占几行（左右取多的那侧）。
        let l = wrap_path(&self.paths[0], file_w - 10.0, size).len();
        let r = wrap_path(&self.paths[1], file_w - 10.0, size).len();
        table += one(l.max(r).max(1));
        // 四行方式：勾上的按"算完会有几行"预留，没勾的按当前实际（通常是空）。
        for m in ExactMethod::ORDER {
            let i = m.index();
            let lines = if self.checked[i] {
                planned_value_lines(m).max(1)
            } else if m.is_binary() {
                1
            } else {
                let row = &self.rows[i];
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
        let binary_checked = self.checked[ExactMethod::Binary.index()];
        if !self.summary.is_empty() || binary_checked {
            blocks.push((small, 1));
        }
        // 进度行（一句文案 + 6px 条）：**只在真在算（或排着队）时**预留。
        // 一直预留的话，算完之后那段空白就永远留在按钮上方（约 30px），
        // 看起来像窗口算错了高度。算完会收回来（见 `sync_height`）。
        let mut extra = table;
        let busy = self.running.is_some() || !self.queue.is_empty();
        if busy {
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
        let i = method.index();
        self.checked[i] = !self.checked[i];
        let h = self.fit();
        window.resize(size(px(EXACT_W), px(h)));
        if self.checked[i] {
            // 已经算过就直接显示结果（渲染按 `checked` 决定露不露），不重算。
            let done = self.rows[i].computed || self.rows[i].cancelled;
            if !done && !self.queue.contains(&method) && self.running != Some(method) {
                self.queue.push_back(method);
                self.start_next(cx);
            }
        } else {
            // 只清显示。**不动 `rows[i]`**：值留着，再勾回来不用重读一遍文件。
            if self.running == Some(method) {
                self.cancel.cancel();
            }
            self.queue.retain(|m| *m != method);
        }
        cx.notify();
    }

    /// 取队列里的下一条开始算；没有就收工。
    fn start_next(&mut self, cx: &mut Context<Self>) {
        if self.running.is_some() {
            return;
        }
        // 出队时再核一次勾选：排队之后用户可能又取消了。
        let method = loop {
            match self.queue.pop_front() {
                Some(m) if self.checked[m.index()] => break m,
                Some(_) => continue,
                None => return,
            }
        };

        self.running = Some(method);
        self.progress = Some((0, 0, 0));
        self.cancel = CancelToken::new();
        let cancel = self.cancel.clone();
        let [a, b] = self.paths.clone();

        let (tx, rx) = smol::channel::unbounded::<Ev>();

        // 后台：读文件、算、把进度推回去。**一窗口同时只算一条**——
        // 两条一起算会让进度条来回跳，用户看不出"到底在算第几个文件"。
        let task = cx.background_executor().spawn(async move {
            compute_verdict(
                method,
                &a,
                &b,
                &cancel,
                &mut |f, d, t| {
                    let _ = tx.try_send(Ev::Progress {
                        file: f,
                        done: d,
                        total: t,
                    });
                },
                &mut |which, hex| {
                    let _ = tx.try_send(Ev::Partial {
                        which,
                        hex: hex.to_string(),
                    });
                },
            )
        });

        // 进度：事件驱动 + 节流。每 64KiB 一次 notify 会把界面压死（几十万次）。
        cx.spawn(async move |this, cx| {
            while let Ok(ev) = rx.recv().await {
                let step = this
                    .update(cx, |view, cx| match ev {
                        Ev::Progress { file, done, total } => {
                            view.progress = Some((file, done, total));
                            // 进度事件很密（每 64KiB 一条），节流到 80ms 一帧。
                            if view.last_paint.elapsed() >= Duration::from_millis(80) {
                                view.last_paint = Instant::now();
                                cx.notify();
                            }
                        }
                        // **不节流**：一个方式只来两次（左右各一次），
                        // 而且这正是"算一个显示一个"的那一下，晚一帧都会显得没反应。
                        Ev::Partial { which, hex } => {
                            view.show_partial(method, which, hex, cx);
                        }
                    })
                    .is_ok();
                // 视图没了（窗口关掉）：停掉这个循环，别再往它身上推状态。
                if !step {
                    break;
                }
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            let verdict = task.await;
            let _ = this.update(cx, |view, cx| view.finish_one(verdict, cx));
        })
        .detach();

        cx.notify();
    }

    /// 一条方式算完：填回自己那一行，接着算队列里的下一条。
    fn finish_one(&mut self, verdict: ExactVerdict, cx: &mut Context<Self>) {
        let i = verdict.method.index();
        // 结论要在移进 `rows` 之前拿出来：字典里的那一份是"给界面看的"，判它是否成立要看原值。
        let (computed, same) = (verdict.computed, verdict.same);
        self.rows[i] = verdict;
        self.running = None;
        self.progress = None;
        self.summary = self.summary_line();
        self.any_different = pc_core::exact::any_different(&self.rows);
        self.start_next(cx);
        // 全部算完：把"算着的时候多留的进度行"收回去。
        if self.running.is_none() {
            self.sync_height(cx);
        }
        // 比出「不相同」且这一对**来自某一行** → 把那一行标成特别差异（04-§11.10）。
        // 只有"与该行另一侧文件比较"带 origin：拿两行凑一对（选第一项那条路）不标，
        // 因为"特别差异"讲的是同一行的这两个文件。
        //
        // 延后一帧回传：`mark_special_pair` 要改主窗的树并重投影，正在更新的这个
        // 窗口不该在自己的更新里动别人（复制 / 对齐两个窗都守这条）。
        if computed && !same {
            if let Some((rel, kind)) = self.origin.clone() {
                let shell = self.shell.clone();
                cx.defer(move |app| {
                    let _ = shell.update(app, |sh, cx| sh.mark_special_pair(rel, kind, cx));
                });
            }
        }
        cx.notify();
    }

    /// 一个文件的摘要先到了：**立刻填进表格**，不等另一个文件。
    ///
    /// 只填「值」，不动 `computed` / `same`——结论要两个都有才说得准；
    /// 结果列这时仍然显示「计算中…」（`outcome()` 还是 `Idle`）。
    /// 大文件上这一下差好几分钟：不先填的话整张表一直空着，像没在干活。
    fn show_partial(
        &mut self,
        method: ExactMethod,
        which: usize,
        hex: String,
        cx: &mut Context<Self>,
    ) {
        let i = method.index();
        let digest = FileDigest {
            ok: true,
            hex,
            err: None,
        };
        if which == 0 {
            self.rows[i].first = digest;
        } else {
            self.rows[i].second = digest;
        }
        cx.notify();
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

    /// 取消：立旗，并把"勾过但没轮到"的行标成已取消。
    pub(crate) fn cancel_running(&mut self, cx: &mut Context<Self>) {
        self.cancel.cancel();
        self.queue.clear();
        // 队列清空了就不再预留进度行，高度跟着收。
        self.sync_height(cx);
        cx.notify();
    }

    /// 表下那句摘要。
    ///
    /// 二进制行是它的主要用户：「首差 @0x…，共 N 字节不同」。
    /// 这一句**不塞进结果列**——100px 的结果列塞长句会被挤没。
    fn summary_line(&self) -> String {
        summary_for(&self.rows, self.checked, &self.i18n)
    }

    fn close(&mut self, window: &mut Window, _cx: &mut Context<Self>) {
        // 关窗 = 放弃：旗子交给后台，`Drop` 也兜一道。
        self.cancel.cancel();
        window.remove_window();
    }
}

/// 算**一条**方式，返回这一行的结论。
///
/// 抽成自由函数是为了让两条路径共用同一份判定：
/// - 窗口里那条（后台线程，边算边报进度）；
/// - 诊断那条（同步算完再快照，判据要确定性）。
/// 两处各写一遍的话，判据验的就不是用户走的那条路了。
fn compute_verdict(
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
        self.cancel.cancel();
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
        serde_json::json!({
            "paths": self.paths,
            "checked": self.checked,
            "running": self.running.map(|m| m.tag()),
            "queued": self.queue.len(),
            "progress": self.progress.map(|(file, done, total)| serde_json::json!({
                "file": file,
                "done": done,
                "total": total,
            })),
            "summary": self.summary,
            "any_different": self.any_different,
            "rows": self.rows.iter().map(|r| serde_json::json!({
                "method": r.method.tag(),
                "checked": self.checked[r.method.index()],
                "outcome": r.outcome().key(),
                "computed": r.computed,
                "same": r.same,
                "first": r.first.hex,
                "second": r.second.hex,
                "err": r.err.as_ref().map(|m| m.dump()),
                "cancelled": r.cancelled,
                "bin": r.bin.map(|d| serde_json::json!({
                    "same": d.same,
                    "size_a": d.size_a,
                    "size_b": d.size_b,
                    "first_offset": d.first_offset,
                    "diff_bytes": d.diff_bytes,
                })),
            })).collect::<Vec<_>>(),
        })
    }
}

impl Render for ExactDialogWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let small = theme.font_size(FontRole::Small);
        let gap = px(self.metrics.gap.value());
        let title = self.i18n.t(keys::EXACT_TITLE).to_string();
        window.set_window_title(&title);

        let table = self.table(small, cx);
        let summary = if self.summary.is_empty() {
            None
        } else {
            Some(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(self.summary.clone()),
            )
        };
        let running = self.running.is_some();
        let progress = running.then(|| self.progress_row(small, cx));

        let content = div()
            .flex()
            .flex_col()
            .gap(gap)
            .child(table)
            .children(summary)
            .children(progress)
            .into_any_element();

        let buttons = vec![
            self.button(
                self.i18n.t(keys::PROMPT_CANCEL).to_string(),
                false,
                small,
                running,
                cx,
                |this, cx, _w| {
                    this.cancel_running(cx);
                },
            ),
            self.button(
                self.i18n.t(keys::EXACT_CLOSE).to_string(),
                true,
                small,
                true,
                cx,
                |this, cx, window| {
                    this.close(window, cx);
                },
            ),
        ];

        crate::progress::dialog_panel(
            &theme,
            &self.metrics,
            &self.ui_family,
            title,
            content,
            buttons,
            Some(self.focus_handle.clone()),
        )
    }
}

impl ExactDialogWindow {
    /// 那个 6×4 的表。
    fn table(&self, small: f32, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let row_h = small * 1.9;
        let file_w = (EXACT_W - crate::progress::DLG_PAD - COL_MODE - COL_RESULT) / 2.0;
        let widths = [COL_MODE, COL_RESULT, file_w, file_w];

        // 行样式：**只有横线、没有竖线**（搭档 2026-11-09 定）。
        //
        // 表格的竖线在"每格内容长短不一"的场合只会添噪声：这里四列都是文本，
        // 对齐靠列宽就够，竖线反而把视线切碎。横线保留——它是"这是一行"的唯一提示。
        // 底色三档：表头一档（比正文深一点，一眼看出是表头）、数据行隔行浅灰、其余留白。
        let row = |cells: Vec<AnyElement>, head: bool, stripe: bool| {
            let mut r = div()
                .flex()
                .flex_row()
                .items_center()
                // **最小高度，不是固定高度**：SHA-256 的 64 位十六进制折成两行，
                // 写死高度会让第二行压到下一行的字上（实测「11 字节」被压穿）。
                .min_h(px(row_h))
                .w_full()
                .border_b_1()
                .border_color(rgb(theme.color(if head {
                    Role::Border
                } else {
                    Role::GridLine
                })));
            if head {
                // 表头**多一条顶边**：它是整张表的上沿，没有它表头像浮在半空。
                r = r
                    .border_t_1()
                    .bg(rgb(theme.color(Role::SurfaceAlt)));
            } else if stripe {
                r = r.bg(rgb(theme.color(Role::ZebraBand)));
            }
            for (i, c) in cells.into_iter().enumerate() {
                // `items_center` + 单元格自己撑满高度：勾选框与文字在行内垂直居中，
                // 而 SHA-256 折成两行时那一格自己往下长。
                r = r.child(
                    div()
                        .flex()
                        .items_center()
                        .w(px(widths[i]))
                        .min_h(px(row_h))
                        .px_1()
                        .child(c),
                );
            }
            r
        };

        let text = |s: String, role: Role, size: f32| -> AnyElement {
            div()
                .text_size(px(size))
                .text_color(rgb(theme.color(role)))
                .whitespace_nowrap()
                .overflow_hidden()
                .child(s)
                .into_any_element()
        };

        // **不画外框**：外框是四条线，其中左右两条正是用户不要的竖线。
        // 表格的上下边界交给"每行的下边框"——最后一行那条就是表格的下沿。
        let mut body = div().flex().flex_col().w_full();

        // 表头
        body = body.child(row(
            vec![
                text(self.i18n.t(keys::EXACT_COL_MODE).to_string(), Role::TextSecondary, small),
                text(self.i18n.t(keys::EXACT_COL_RESULT).to_string(), Role::TextSecondary, small),
                text(self.i18n.t(keys::EXACT_COL_FILE1).to_string(), Role::TextSecondary, small),
                text(self.i18n.t(keys::EXACT_COL_FILE2).to_string(), Role::TextSecondary, small),
            ],
            true,
            false,
        ));

        // 比较对象那一行：两条绝对路径，**完整显示**（搭档 2026-11-09）。
        //
        // 裁掉尾巴是最糟的选择：用户来这里就是想知道"到底是哪个文件、在哪一层目录"，
        // 而被裁掉的恰恰是文件名——它才是唯一有信息量的部分。
        // 所以按**分隔符**折行：路径本来就一段一段的，在 `\` 后面断开读起来最自然。
        let path_cell = |path: &str| -> AnyElement {
            let mut col = div().flex().flex_col();
            for line in wrap_path(path, file_w - 10.0, small) {
                col = col.child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .whitespace_nowrap()
                        .child(line),
                );
            }
            col.into_any_element()
        };
        body = body.child(row(
            vec![
                text(self.i18n.t(keys::EXACT_ROW_SUBJECT).to_string(), Role::TextSecondary, small),
                div().into_any_element(),
                path_cell(&self.paths[0]),
                path_cell(&self.paths[1]),
            ],
            false,
            false,
        ));

        // 四行方式
        for method in ExactMethod::ORDER {
            let i = method.index();
            let checked = self.checked[i];
            let verdict = &self.rows[i];

            // ---- 第 1 列：勾选框 + 方式名 ----
            let label = if method.is_binary() {
                self.i18n.t(keys::EXACT_ROW_BINARY).to_string()
            } else {
                method.tag().to_string()
            };
            let box_role = if checked { Role::Accent } else { Role::Border };
            let fill = if checked { Role::Accent } else { Role::Surface };
            let tick = if checked { "✓" } else { "" };
            let on_click = cx.listener(
                move |this: &mut Self, _ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>| {
                    this.toggle_check(method, window, cx);
                },
            );
            let mode_cell = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(self.metrics.gap.value()))
                .on_mouse_down(MouseButton::Left, on_click)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(14.0)) // g8-ok: 勾选框方块 14px：符号尺寸，不随字号变
                        .h(px(14.0)) // g8-ok: 勾选框方块 14px
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(theme.color(box_role)))
                        .bg(rgb(theme.color(fill)))
                        // 勾号比正文小一档：它要落在 14px 的方框里，用正文字号会顶出去。
                        .text_size(px(small * 0.8))
                        .text_color(rgb(theme.color(Role::Surface)))
                        .child(tick),
                )
                .child(
                    div()
                        .text_size(px(small))
                        .text_color(rgb(theme.color(Role::TextPrimary)))
                        .child(label),
                )
                .into_any_element();

            // ---- 第 2 列：结果 ----
            // **没勾就留空**（只有勾了才有"结果"这件事要说）。
            let result_cell = if !checked {
                div().into_any_element()
            } else {
                let (txt, role) = match verdict.outcome() {
                    ExactOutcome::Idle => (String::new(), Role::TextSecondary),
                    ExactOutcome::Same => (
                        self.i18n.t(keys::EXACT_RESULT_SAME).to_string(),
                        Role::TextPrimary,
                    ),
                    ExactOutcome::Different => (
                        self.i18n.t(keys::EXACT_RESULT_DIFF).to_string(),
                        Role::Danger,
                    ),
                    ExactOutcome::Failed => (
                        self.i18n.t(keys::EXACT_RESULT_FAILED).to_string(),
                        Role::Warn,
                    ),
                    ExactOutcome::Cancelled => (
                        self.i18n.t(keys::EXACT_RESULT_CANCELLED).to_string(),
                        Role::TextSecondary,
                    ),
                };
                let txt = if verdict.outcome() == ExactOutcome::Idle && self.running == Some(method) {
                    self.i18n.t(keys::EXACT_COMPUTING_SHORT).to_string()
                } else {
                    txt
                };
                text(txt, role, small)
            };

            // ---- 第 3、4 列：值 ----
            // 二进制给文件大小；三档哈希给十六进制（长串折行，别裁掉后半截）。
            let mut value_cells = Vec::new();
            for (which, digest) in [&verdict.first, &verdict.second].into_iter().enumerate() {
                // 二进制那一行：两个值列给「**最后一个相同的字节位置 / 本文件总字节数**」
                // （搭档 2026-11-09 定，形如 `8000/9875`，精确到字节）。
                //
                // 那个"位置"就是**前面有多少个字节完全相同**——`first_offset` 本身就是它
                // （首个不同字节的 0 基偏移）。完全相同则等于总大小；第 0 个字节就不同则为 0。
                // 两侧文件大小不同时各报各的：分母是这一列自己那个文件，不是最大值。
                let value = match verdict.bin {
                    Some(d) if verdict.computed => {
                        let size = if which == 0 { d.size_a } else { d.size_b };
                        format!("{} / {}", same_bytes(&d, size), size)
                    }
                    _ => digest.hex.clone(),
                };
                let cell = if value.is_empty() {
                    div().into_any_element()
                } else if method.is_binary() {
                    text(value, Role::TextPrimary, small)
                } else {
                    // 折成两行：64 位十六进制一行放不下，裁掉后半截等于没给。
                    let mut col = div().flex().flex_col();
                    for line in wrap_hex(&value) {
                        col = col.child(
                            div()
                                .text_size(px(small))
                                .text_color(rgb(theme.color(Role::TextPrimary)))
                                .whitespace_nowrap()
                                .child(line),
                        );
                    }
                    col.into_any_element()
                };
                value_cells.push(cell);
            }
            let v1 = value_cells.remove(0);
            let v2 = value_cells.remove(0);

            // 隔行浅灰：方法行按行序交替（比较对象那行占掉"第一行"，所以这里从 0 起）。
            let stripe = i % 2 == 0;
            body = body.child(row(vec![mode_cell, result_cell, v1, v2], false, stripe));
        }

        body.into_any_element()
    }

    /// 表下那一块：提示 + 进度条。
    fn progress_row(&self, small: f32, _cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let (file, done, total) = self.progress.unwrap_or((0, 0, 0));
        let percent = if total > 0 {
            (done.saturating_mul(100) / total).min(100) as f32
        } else {
            0.0
        };
        let line = tf!(
            self.i18n,
            keys::EXACT_COMPUTING,
            file + 1,
            file_name(&self.paths[file.min(1)]),
            percent as u32
        );
        let width = EXACT_W - crate::progress::DLG_PAD;
        let filled = (width * percent / 100.0).max(0.0);

        div()
            .flex()
            .flex_col()
            .gap(px(self.metrics.gap.value() / 2.0))
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(line),
            )
            // 进度条**自己画**、不复用 `progress_block`：那块的三行文案是
            // 「已复制 x/y · 速度」，精确比较要的是「第几个文件 · 百分比」，
            // 硬塞进去会显示成"正在复制 0 字节"。
            .child(
                div()
                    .w(px(width))
                    .h(px(6.0)) // g8-ok: 进度条高 6px：视觉元素，不随字号变
                    .rounded_sm()
                    .bg(rgb(theme.color(Role::Border)))
                    .child(
                        div()
                            .w(px(filled))
                            .h_full()
                            .rounded_sm()
                            .bg(rgb(theme.color(Role::Accent))),
                    ),
            )
            .into_any_element()
    }

    /// 一个按钮。`primary` 决定颜色；`enabled` 为假只变灰、不吃点击。
    fn button(
        &self,
        label: String,
        primary: bool,
        size: f32,
        enabled: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Context<Self>, &mut Window) + 'static,
    ) -> AnyElement {
        let theme = self.theme;
        let color = if !enabled {
            Role::TextDisabled
        } else if primary {
            Role::Accent
        } else {
            Role::TextSecondary
        };
        let base = div()
            .px_3()
            .py_1()
            .rounded_sm()
            .text_size(px(size))
            .text_color(rgb(theme.color(color)))
            .child(label);
        if !enabled {
            return base.into_any_element();
        }
        let handler = cx.listener(
            move |this: &mut Self,
                _ev: &MouseDownEvent,
                window: &mut Window,
                cx: &mut Context<Self>| {
                action(this, cx, window);
                cx.notify();
            },
        );
        base.on_mouse_down(MouseButton::Left, handler)
            .into_any_element()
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


/// 表下那句摘要（按"二进制那一行算出来了没有"决定说哪句）。
///
/// 抽成自由函数：构造函数（诊断路径）与窗口自己（用户路径）都说同一句，
/// 免得诊断验出来的文案和用户看到的不是一份。
fn summary_for(rows: &[ExactVerdict], checked: [bool; METHOD_COUNT], i18n: &I18n) -> String {
    let bin = ExactMethod::Binary.index();
    if !checked[bin] {
        return String::new();
    }
    let row = &rows[bin];
    let (true, Some(d)) = (row.computed, row.bin.as_ref()) else {
        return String::new();
    };
    if d.same {
        i18n.t(keys::EXACT_BINARY_SAME).to_string()
    } else {
        tf!(
            i18n,
            keys::EXACT_BINARY_DIFF,
            format!("{:x}", d.first_offset),
            d.diff_bytes
        )
    }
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
) -> DiagSeed {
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
    DiagSeed {
        checked,
        rows,
        summary,
        any_different,
    }
}

#[cfg(test)]
mod tests {
    // 文件头有 `use gpui::*`：glob 会把 gpui 的同名 `#[test]` 带进来（递归展开）。
    use super::{
        compute_verdict, file_name, planned_value_lines, same_bytes, wrap_hex, wrap_path, HEX_WRAP,
    };
    use pc_core::CancelToken;
    use pc_core::exact::ExactMethod;

    #[test]
    fn long_hex_is_wrapped_not_cut() {
        let sha = "b".repeat(64);
        let lines = wrap_hex(&sha);
        assert_eq!(lines.len(), 2, "64 位要折成两行");
        assert_eq!(lines[0].len(), HEX_WRAP);
        // 折行不能丢字符：拼回去必须与原文一模一样（"看不到后半截"等于没给）。
        assert_eq!(lines.concat(), sha);
    }

    #[test]
    fn short_hex_stays_on_one_line() {
        assert_eq!(wrap_hex("352441C2"), vec!["352441C2".to_string()]);
        assert!(wrap_hex("").is_empty() || wrap_hex("") == vec![String::new()]);
    }

    // ---- 算完一个文件就先报一个（搭档 2026-11-09：大文件上表格一片空白） ----

    #[test]
    fn left_digest_is_reported_before_the_right_file_is_read() {
        // 右文件**故意不存在**：如果实现是"两个都算完才一次性交给界面"，
        // 左边那份就永远报不出来——而左侧几 GB 的摘要正是用户最想先看到的那个。
        let dir = std::env::temp_dir().join(format!("pc-exact-partial-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let left = dir.join("left.bin");
        std::fs::write(&left, b"hello world").unwrap();
        let right = dir.join("definitely-missing.bin");

        let cancel = CancelToken::new();
        let mut seen: Vec<(usize, String)> = Vec::new();
        let v = compute_verdict(
            ExactMethod::Crc32,
            &left.to_string_lossy(),
            &right.to_string_lossy(),
            &cancel,
            &mut |_, _, _| {},
            &mut |which, hex| seen.push((which, hex.to_string())),
        );

        assert_eq!(seen.len(), 1, "左摘要必须**先**报出来：{seen:?}");
        assert_eq!(seen[0].0, 0, "报的是左侧（下标 0）");
        assert_eq!(seen[0].1.len(), 8, "CRC32 八位十六进制");
        assert!(v.err.is_some(), "右文件读不了，整行要如实报错");
        assert!(!v.computed, "没算完就不许说\"算完了\"");

        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- 勾选时预留的行数：算错一个，勾上那一刻窗口就差一行（按钮被挤出去） ----

    #[test]
    fn reserved_lines_match_the_finished_digest_length() {
        // 各档摘要的字符数是固定的：CRC32 8 位、MD5 32 位、SHA-256 64 位。
        // 折行宽度见 `HEX_WRAP`——64 位正好折两行，另两个一行放得下。
        assert_eq!(planned_value_lines(ExactMethod::Crc32), 1, "CRC32 八位一行");
        assert_eq!(planned_value_lines(ExactMethod::Md5), 1, "MD5 三十二位一行");
        assert_eq!(planned_value_lines(ExactMethod::Sha256), 2, "SHA-256 六十四位两行");
        // 二进制那一行值是 `8000 / 9875`，永远一行。
        assert_eq!(planned_value_lines(ExactMethod::Binary), 1);
    }

    // ---- 二进制那一行显示的「相同字节数/总字节数」 ----

    #[test]
    fn same_prefix_is_the_offset_of_the_first_difference() {
        // 9875 字节、第 8000 个字节开始不同（0 基偏移 8000）→ 前 8000 个相同。
        let d = pc_core::exact::BinaryDiff {
            same: false,
            size_a: 9875,
            size_b: 9875,
            first_offset: 8000,
            diff_bytes: 1875,
            has_a: true,
            has_b: true,
            byte_a: b'a',
            byte_b: b'b',
        };
        assert_eq!(same_bytes(&d, 9875), 8000);
    }

    #[test]
    fn identical_files_report_the_whole_size_as_same() {
        let d = pc_core::exact::BinaryDiff {
            same: true,
            size_a: 9875,
            size_b: 9875,
            first_offset: -1,
            diff_bytes: 0,
            ..Default::default()
        };
        assert_eq!(same_bytes(&d, 9875), 9875, "完全相同 = 全部字节都相同");
    }

    #[test]
    fn differing_at_the_very_first_byte_is_zero() {
        // 一个字节都不相同 → 0（不能因为 `-1` 表示"没有首差"就报成别的数）。
        let d = pc_core::exact::BinaryDiff {
            same: false,
            size_a: 10,
            size_b: 10,
            first_offset: 0,
            diff_bytes: 10,
            ..Default::default()
        };
        assert_eq!(same_bytes(&d, 10), 0);
    }

    #[test]
    fn shorter_side_never_reports_more_same_bytes_than_its_own_size() {
        // 一侧是另一侧的前缀：短的那边"相同字节数"等于它自己的长度，不能超过分母。
        let d = pc_core::exact::BinaryDiff {
            same: false,
            size_a: 3,
            size_b: 6,
            first_offset: 3,
            diff_bytes: 3,
            ..Default::default()
        };
        assert_eq!(same_bytes(&d, 3), 3);
        assert_eq!(same_bytes(&d, 6), 3);
    }

    // ---- 路径折行：完整显示，一个字符都不能丢 ----

    const W: f32 = 220.0;
    const SZ: f32 = 13.0;

    #[test]
    fn short_path_stays_on_one_line() {
        let p = r"D://a//b.txt";
        assert_eq!(wrap_path(p, W, SZ), vec![p.to_string()]);
    }

    #[test]
    fn long_path_breaks_after_separators_and_keeps_every_char() {
        let p = r"D://Tools//1系统工具//6 输入法//WindInput-Setup-0.129.0.exe";
        let lines = wrap_path(p, W, SZ);
        assert!(lines.len() > 1, "这条路径在 220px 里一行放不下：{lines:?}");
        // 折行不能丢字符：拼回去必须与原文一模一样（"看不到后半截"等于没给）。
        assert_eq!(lines.concat(), p);
        // 每行都得在宽度内，否则还是会溢出格子。
        for l in &lines {
            let w: f32 = l
                .chars()
                .map(|c| if c.is_ascii() { SZ * 0.55 } else { SZ })
                .sum();
            assert!(w <= W + 0.5, "这一行超宽了：{l:?} = {w}");
        }
        // 断点落在分隔符后：除了最后一行，每行都该以分隔符收尾。
        for l in &lines[..lines.len() - 1] {
            assert!(
                l.ends_with('\\') || l.ends_with('/'),
                "断点没落在分隔符后：{l:?}"
            );
        }
    }

    #[test]
    fn one_overlong_segment_is_hard_chopped() {
        // 文件名本身比格子还宽（没有分隔符可断）：只能硬切，但不能丢字符。
        let name = "a".repeat(200);
        let p = format!("D:////{name}");
        let lines = wrap_path(&p, W, SZ);
        assert!(lines.len() > 1);
        assert_eq!(lines.concat(), p);
    }

    #[test]
    fn empty_path_yields_one_empty_line() {
        // 不返回空 vec：调用方按行建 div，空 vec 会让那一格彻底没高度。
        assert_eq!(wrap_path("", W, SZ), vec![String::new()]);
    }

    #[test]
    fn progress_line_shows_only_the_file_name() {
        assert_eq!(file_name(r"D:\a\b\c.txt"), "c.txt");
        assert_eq!(file_name("/mnt/a/b.txt"), "b.txt");
        assert_eq!(file_name("bare.txt"), "bare.txt");
    }
}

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
        // 已经开着一个就先收掉：同一时刻只核一对文件。
        if let Some(old) = self.exact_window.take() {
            cx.defer(move |app| {
                let _ = old.update(app, |_view, window, _cx| window.remove_window());
            });
        }

        let tag = self.i18n.tag().to_string();
        let theme = self.theme;
        let metrics = self.metrics;
        let ui_family = self.ui_family.clone();
        let focus = cx.focus_handle();
        let shell = cx.entity().downgrade();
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
                        [a, b], pack, theme, metrics, ui_family, focus, me, origin, shell, diag, cx,
                    )
                })
            },
        );

        match opened {
            Ok(handle) => {
                self.exact_window = Some(handle.clone());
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
            Err(e) => self.log_op(tf!(self.i18n, keys::ERR_DIALOG_OPEN, e)),
        }
    }

    /// Esc / 关闭：收掉精确比较窗。返回真表示这次按键被吃掉了。
    pub(crate) fn close_exact_window(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(handle) = self.exact_window.take() else {
            return false;
        };
        // 与复制窗同一条规矩：不许在自己的更新里 `update` 另一个窗口（会重入 lease）。
        cx.defer(move |app| {
            let _ = handle.update(app, |_view, window, _cx| window.remove_window());
        });
        true
    }
}


