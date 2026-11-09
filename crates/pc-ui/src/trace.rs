//! 时间线打点：`PC_TRACE=1` 时往 stderr 打一行行时间戳。
//!
//! 为什么要有它：用户报"载入有卡顿感"，而"卡顿"在代码里对应三件**完全不同**的事——
//! 扫盘、投影落地、重绘。猜哪一件都可能猜错，而且三者的修法互相不通用
//! （扫盘要懒加载、落地要改批次、重绘要减布局）。
//!
//! 十几行换一张时间线，比在代码里临时插 `eprintln!` 再删掉划算：
//! - 默认**不开**，开到关闭不改任何行为（只在 `mark` 里多一次 env 读取，且读的是一次性缓存）；
//! - 打点是"从进程启动起的毫秒数"，跨线程可比（后台线程的节点能和主线程的节点排在一行时间轴上）；
//! - 线程名一起打出来——"建树到底在不在主线程"这种问题一眼就能答，不用读 gpui 源码。

use std::sync::{Mutex, OnceLock};
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();
static ON: OnceLock<bool> = OnceLock::new();

/// 打点写到哪里：`PC_TRACE=1` → stderr；`PC_TRACE=<路径>` → 追加写那个文件。
///
/// 为什么要能写文件：界面程序从资源管理器启动时**没有控制台**，stderr 直接丢掉，
/// 用户报了现象也只能靠猜。给他一个路径，展开一次、把文件发过来，就不用远程复现。
/// （日志面板仍然只记"用户看得懂的事实"，点击 / 选中这类噪音不进面板 —— 这条不变。）
fn sink() -> Option<&'static std::path::Path> {
    use std::sync::OnceLock;
    static SINK: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    SINK.get_or_init(|| match std::env::var("PC_TRACE") {
        Ok(v) if v.is_empty() || v == "0" || v == "1" || v == "true" => None,
        Ok(v) => Some(std::path::PathBuf::from(v)),
        Err(_) => None,
    })
    .as_deref()
}

/// 打点的落点：能写文件就写文件，否则进 stderr。
fn emit(line: &str) {
    if let Some(p) = sink() {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
            let _ = writeln!(f, "{line}");
        }
        return;
    }
    eprintln!("{line}");
}

/// 这一进程是否开了打点（`PC_TRACE` 非空且不为 `0`）。
///
/// 缓存一次：`mark` 会在大目录的每个批次里被调用，每次去查 env 是无谓的开销。
pub(crate) fn on() -> bool {
    *ON.get_or_init(|| match std::env::var("PC_TRACE") {
        Ok(v) => !v.is_empty() && v != "0",
        Err(_) => false,
    })
}

/// 记一个时刻。`label` 自己带上下文（行数、批号），别指望读的人去翻代码。
pub(crate) fn mark(label: impl AsRef<str>) {
    if !on() {
        return;
    }
    let t = START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0;
    emit(&format!(
        "[trace] {t:8.1}ms  t={:?}  {}",
        std::thread::current().id(),
        label.as_ref()
    ));
}

/// 记一段耗时（`label` 之后跟一个毫秒数）。
///
/// 与 [`mark`] 分开是因为"花了多久"和"什么时候到"是两个问题：
/// 时间线上看到两个节点相差 40ms，不等于其中哪一段花了 40ms（可能是排队）。
pub(crate) fn took(label: impl AsRef<str>, start: Instant) {
    if !on() {
        return;
    }
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    emit(&format!("[trace]    +{ms:7.1}ms  {}", label.as_ref()));
}

/// 记一帧的 prepaint 时刻，并打出**距上一帧的间隔**。
///
/// 这是"卡顿感"最直接的量具：主线程卡住时，帧间隔会从 16ms 跳到几百毫秒。
/// 光看"某段代码花了多久"看不出来——卡住的时候，可能根本没走到那段代码。
pub(crate) fn frame() {
    if !on() {
        return;
    }
    static LAST: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
    let now = Instant::now();
    let mut g = LAST.get_or_init(|| Mutex::new(None)).lock().unwrap();
    let gap = g.map(|prev| now.duration_since(prev).as_secs_f64() * 1000.0);
    *g = Some(now);
    let since = START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0;
    match gap {
        Some(ms) => eprintln!("[trace] {since:8.1}ms  frame  gap={ms:6.1}ms"),
        None => eprintln!("[trace] {since:8.1}ms  frame  (first)"),
    }
}
