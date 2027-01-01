//! 线程本地、默认关闭的子阶段计时收集器。
//!
//! 只在 worker 处理一次 IPC 请求期间启用（[`start_collection`] /
//! [`take_collection`]）。未启用时 [`StageTimer`] 的 finish 不做任何分配或
//! I/O。记录的字段全部是代码内固定的静态阶段名/结果码和数值，不接收路径、
//! 仓库名、分支名、URL、响应正文或凭据。

use std::cell::RefCell;
use std::time::Instant;

/// 一条脱敏子阶段耗时记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageMeasurement {
    pub stage: &'static str,
    pub outcome: &'static str,
    pub cache_hit: Option<bool>,
    pub duration_ms: u64,
    pub count: Option<u64>,
}

thread_local! {
    static ACTIVE: RefCell<Option<Vec<StageMeasurement>>> = const { RefCell::new(None) };
}

/// 开始为当前线程收集子阶段计时（覆盖之前未取走的记录）。
pub fn start_collection() {
    ACTIVE.with(|slot| {
        *slot.borrow_mut() = Some(Vec::new());
    });
}

/// 结束收集并返回本次记录的条目（未开始时返回空）。
pub fn take_collection() -> Vec<StageMeasurement> {
    ACTIVE.with(|slot| slot.borrow_mut().take().unwrap_or_default())
}

/// 当前线程是否正在收集子阶段计时。
pub fn is_collecting() -> bool {
    ACTIVE.with(|slot| slot.borrow().is_some())
}

/// 供单元测试检查当前是否还有未取走记录。
#[cfg(test)]
fn is_active() -> bool {
    is_collecting()
}

fn push(record: StageMeasurement) {
    ACTIVE.with(|slot| {
        if let Some(records) = slot.borrow_mut().as_mut() {
            records.push(record);
        }
    });
}

/// 一个子阶段计时器。未开启收集时 finish 静默丢弃。
#[derive(Debug)]
pub struct StageTimer {
    stage: &'static str,
    started: Option<Instant>,
}

impl StageTimer {
    pub fn start(stage: &'static str) -> Self {
        Self {
            stage,
            started: is_collecting().then(Instant::now),
        }
    }

    pub fn finish(
        self,
        outcome: &'static str,
        count: Option<u64>,
        cache_hit: Option<bool>,
    ) {
        let Some(started) = self.started else {
            return;
        };
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        push(StageMeasurement {
            stage: self.stage,
            outcome,
            cache_hit,
            duration_ms,
            count,
        });
    }

    /// `Result` 的便捷收尾：成功记 `ok`，失败用调用方提供的固定码。
    pub fn finish_result<T, E>(
        self,
        result: &Result<T, E>,
        error_outcome: impl FnOnce(&E) -> &'static str,
        count: Option<u64>,
        cache_hit: Option<bool>,
    ) {
        let outcome = match result {
            Ok(_) => "ok",
            Err(error) => error_outcome(error),
        };
        self.finish(outcome, count, cache_hit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_is_silent_without_collection() {
        assert!(!is_active());
        StageTimer::start("git.test").finish("ok", None, None);
        assert!(take_collection().is_empty());
    }

    #[test]
    fn collection_records_fixed_fields_and_can_be_cleared() {
        start_collection();
        StageTimer::start("git.refs.read").finish("ok", Some(42), Some(true));
        let result: Result<(), &'static str> = Err("git_fetch_failed");
        StageTimer::start("git.fetch").finish_result(&result, |code| code, None, Some(false));
        let records = take_collection();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].stage, "git.refs.read");
        assert_eq!(records[0].outcome, "ok");
        assert_eq!(records[0].count, Some(42));
        assert_eq!(records[0].cache_hit, Some(true));
        assert_eq!(records[1].stage, "git.fetch");
        assert_eq!(records[1].outcome, "git_fetch_failed");
        assert_eq!(records[1].cache_hit, Some(false));
        assert!(!is_active());
        // 未开始收集时取走为空
        assert!(take_collection().is_empty());
    }
}
