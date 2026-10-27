//! 日志出口：把 `LogEvent` 按登记表决定写不写，并真的落盘。
//!
//! 分工是这样的（见 `docs/CONVENTIONS.md` · Shell 边界）：
//!
//! - **模块**只描述发生了什么，发 `LogEvent`，不判断值不值得记；
//! - **这里**持有登记表，决定记不记——只有日志模块知道当前策略与量级；
//! - 装配层负责登记（"这个产品要留哪些记录"是产品决策，不是模块决策）。
//!
//! 内部可变性用 `RefCell`：`LogPort::emit` 拿的是 `&self`，
//! 而计数与登记表都要改。单线程 UI 里这是最轻的做法，不用锁。

use std::cell::RefCell;

use pc_core::{
    DiagEvent, EmitOutcome, Level, LogCounters, LogEvent, LogPort, LogRegistry, LogSource,
    RegistrationView,
};

use crate::log::AppLog;

/// 带筛选的日志出口。
pub struct LogSink {
    log: AppLog,
    registry: RefCell<LogRegistry>,
    counters: RefCell<LogCounters>,
}

impl LogSink {
    pub fn new(log: AppLog, registry: LogRegistry) -> Self {
        Self {
            log,
            registry: RefCell::new(registry),
            counters: RefCell::new(LogCounters::default()),
        }
    }

    /// 运行期登记。用于"用户改了点东西所以要临时多记一类"这种场景。
    ///
    /// 启动期的登记走 `LogRegistry`，构造时一次交给这里——那是产品决策，
    /// 写在装配层，一眼能看全"这个产品留了哪些记录"。
    pub fn register(&self, source: LogSource, min_level: Level) {
        self.registry.borrow_mut().register(source, min_level);
    }

    pub fn registry(&self) -> std::cell::Ref<'_, LogRegistry> {
        self.registry.borrow()
    }

    /// 不过滤地写一条诊断事件（启动、配置损坏、崩溃之类）。
    ///
    /// 这些不是"模块发生的事"，而是**程序自检**，不参与业务登记——
    /// 它们本来就少，且缺一条就没法排障。但调用方仍要克制：
    /// 这条口子一旦被当成便利用，白名单就名存实亡了。
    pub fn sys(&self, ev: &DiagEvent) -> EmitOutcome {
        self.write(ev)
    }

    fn write(&self, ev: &DiagEvent) -> EmitOutcome {
        match self.log.append_report(ev) {
            Ok(w) => {
                self.counters.borrow_mut().recorded += 1;
                match w.degraded {
                    // 降级不是致命：记录在，只是换了文件。把路径带出去让界面显示。
                    Some(_) => EmitOutcome::Degraded(w.path.display().to_string()),
                    None => EmitOutcome::Recorded,
                }
            }
            Err(e) => EmitOutcome::Failed(e.to_string()),
        }
    }
}

impl LogPort for LogSink {
    fn emit(&self, ev: &LogEvent) -> EmitOutcome {
        if !self.registry.borrow().allows(ev) {
            self.counters.borrow_mut().filtered += 1;
            return EmitOutcome::Filtered;
        }
        // 级别由 `DiagEvent` 加、时间由 `AppLog` 落笔那一刻取，
        // 所以这里只给正文——给了 `to_line` 就会多一份级别。
        self.write(&DiagEvent::new(ev.level, ev.body()))
    }

    fn registrations(&self) -> Vec<RegistrationView> {
        self.registry.borrow().entries()
    }

    fn counters(&self) -> LogCounters {
        *self.counters.borrow()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pc_core::Actor;

    fn sink(dir: &std::path::Path) -> LogSink {
        LogSink::new(AppLog::new(dir), LogRegistry::new())
    }

    #[test]
    fn filters_unregistered_and_records_registered() {
        let dir = std::env::temp_dir().join("pc-logsink-test");
        let _ = std::fs::remove_dir_all(&dir);
        let s = sink(&dir);
        s.register(LogSource::new("shell", "drop"), Level::Info);

        let dropped = LogEvent::new(
            LogSource::new("shell", "drop"),
            Actor::User,
            Level::Info,
            "files-dropped",
        )
        .with_detail("count=1");
        let moved = LogEvent::new(
            LogSource::new("shell", "mouse"),
            Actor::System,
            Level::Debug,
            "moved",
        );

        assert_eq!(s.emit(&dropped), EmitOutcome::Recorded);
        assert_eq!(s.emit(&moved), EmitOutcome::Filtered);

        let c = s.counters();
        assert_eq!(c.recorded, 1);
        assert_eq!(c.filtered, 1, "被筛掉的也要计数——不然没法回答\"日志为什么这么少\"");

        // 文件里只能有一条，且必须是拖放那条。
        let mut body = String::new();
        for e in std::fs::read_dir(&dir).unwrap() {
            let p = e.unwrap().path();
            if p.extension().and_then(|x| x.to_str()) == Some("log") {
                body.push_str(&std::fs::read_to_string(&p).unwrap());
            }
        }
        assert!(body.contains("kind=files-dropped"), "登记的事件没写进去: {body}");
        assert!(!body.contains("moved"), "未登记的事件混进日志了: {body}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn flood_of_noise_produces_no_lines() {
        let dir = std::env::temp_dir().join("pc-logsink-flood-test");
        let _ = std::fs::remove_dir_all(&dir);
        let s = sink(&dir);

        let mouse = LogEvent::new(
            LogSource::new("shell", "mouse"),
            Actor::System,
            Level::Debug,
            "moved",
        );
        for _ in 0..1000 {
            assert_eq!(s.emit(&mouse), EmitOutcome::Filtered);
        }
        assert_eq!(s.counters().filtered, 1000);
        assert_eq!(s.counters().recorded, 0);
        // 连日志文件都不该被创建：过滤发生在**打开文件之前**，
        // 否则"没记"也会变成一次磁盘写入（高频事件下这同样是灾难）。
        let logs = std::fs::read_dir(&dir)
            .map(|d| {
                d.filter_map(|e| e.ok())
                    .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("log"))
                    .count()
            })
            .unwrap_or(0);
        assert_eq!(logs, 0, "纯噪音不该产生任何日志文件");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
