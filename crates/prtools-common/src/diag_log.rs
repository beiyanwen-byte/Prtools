//! 诊断日志：对齐 `prtools/app/desktop_client.py:19,32-50` 的 `_log_event`。
//!
//! - 文件：`desktop.log`；超过 256KB 时轮换为 `desktop.log.1`（替换旧文件）。
//! - 行格式：`时间\t动作\t结果码[\t耗时ms]`；耗时缺省时省略第 4 列。
//! - 隐私：不写路径、仓库名、凭据、原始错误消息（desktop_client.py:33-36）。
//! - 所有 I/O 失败静默忽略，绝不影响调用方。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// 轮换阈值（desktop_client.py:19）。
pub const LOG_MAX_BYTES: u64 = 256 * 1024;

const LOG_FILE: &str = "desktop.log";
const ROTATED_FILE: &str = "desktop.log.1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimingRecord<'a> {
    pub platform: &'a str,
    pub mode: &'a str,
    pub stage: &'a str,
    pub cache_hit: Option<bool>,
    pub duration_ms: u64,
    pub outcome: &'a str,
    pub count: Option<u64>,
}

impl<'a> TimingRecord<'a> {
    pub fn new(
        platform: &'a str,
        mode: &'a str,
        stage: &'a str,
        cache_hit: Option<bool>,
        duration_ms: u64,
        outcome: &'a str,
        count: Option<u64>,
    ) -> Self {
        Self { platform, mode, stage, cache_hit, duration_ms, outcome, count }
    }
}

#[derive(Debug, Clone)]
pub struct DiagLog {
    directory: PathBuf,
    max_bytes: u64,
}

impl DiagLog {
    /// 使用默认 256KB 轮换阈值的日志器。
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
            max_bytes: LOG_MAX_BYTES,
        }
    }

    /// 自定义阈值（供小尺寸轮换的单测使用）。
    pub fn with_max_bytes(directory: impl Into<PathBuf>, max_bytes: u64) -> Self {
        Self {
            directory: directory.into(),
            max_bytes,
        }
    }

    /// 追加一行诊断日志；失败静默。
    ///
    /// `duration_ms` 为 `None` 时省略耗时列（对齐 Python `duration_ms=None`）。
    pub fn log_event(&self, action: &str, outcome: &str, duration_ms: Option<u64>) {
        let _ = self.write_event(action, outcome, duration_ms);
    }

    /// 只记录脱敏阶段耗时：平台/本地模式固定标识、阶段、缓存命中、数量和固定结果码。
    /// 不接收路径、仓库名、分支名、URL、响应正文或凭据。
    pub fn log_timing(&self, timing: TimingRecord) {
        let detail = timing_detail(&timing);
        let lines = format!(
            "{}\n{}\n",
            timing_line("timing", timing.outcome, Some(timing.duration_ms)),
            timing_line(&detail, timing.outcome, Some(timing.duration_ms)),
        );
        let _ = self.append_lines(&lines);
    }

    /// 批量写入脱敏子阶段计时（每条一行 `platform=... stage=...`）。
    ///
    /// 只写明细行，不重复写通用 `timing` 头；一次打开/追加以减少 Windows
    /// 文件系统开销。
    pub fn log_timings(&self, timings: &[TimingRecord<'_>]) {
        if timings.is_empty() {
            return;
        }
        let mut lines = String::new();
        for timing in timings {
            let detail = timing_detail(timing);
            lines.push_str(&timing_line(
                &detail,
                timing.outcome,
                Some(timing.duration_ms),
            ));
            lines.push('\n');
        }
        let _ = self.append_lines(&lines);
    }

    fn write_event(
        &self,
        action: &str,
        outcome: &str,
        duration_ms: Option<u64>,
    ) -> std::io::Result<()> {
        let line = format!("{}\n", timing_line(action, outcome, duration_ms));
        self.append_lines(&line)
    }

    fn append_lines(&self, lines: &str) -> std::io::Result<()> {
        fs::create_dir_all(&self.directory)?;
        let path = self.directory.join(LOG_FILE);
        if path.exists()
            && fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > self.max_bytes
        {
            // os.replace 语义：目标存在则覆盖（desktop_client.py:43）
            let _ = fs::rename(&path, self.directory.join(ROTATED_FILE));
        }
        let mut file = fs::OpenOptions::new().create(true).append(true).open(&path)?;
        file.write_all(lines.as_bytes())
    }
}

fn timing_detail(timing: &TimingRecord<'_>) -> String {
    let platform = if timing.platform == "windows" { "win" } else { "unix" };
    let mode = if timing.mode == "wsl" { "wsl" } else { "local" };
    let cache = match timing.cache_hit {
        Some(true) => "cache=hit",
        Some(false) => "cache=miss",
        None => "cache=na",
    };
    let count = timing
        .count
        .map(|value| format!(" count={value}"))
        .unwrap_or_default();
    format!(
        "platform={platform} mode={mode} stage={} {cache}{count}",
        timing.stage
    )
}

fn timing_line(action: &str, outcome: &str, duration_ms: Option<u64>) -> String {
    match duration_ms {
        Some(ms) => format!("{}\t{}\t{}\t{}ms", utc_timestamp(), action, outcome, ms),
        None => format!("{}\t{}\t{}", utc_timestamp(), action, outcome),
    }
}

/// UTC ISO 8601 秒级时间戳，如 `2026-12-21T08:30:00+00:00`。
///
/// 偏离说明：Python 用本地时区（`datetime.now().astimezone()`）；Rust std 无
/// 时区数据库且本 crate 零依赖，L0 采用 UTC。格式仍为 ISO 8601 带偏移。
pub fn utc_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_epoch_seconds(secs)
}

/// 纪元秒 → `YYYY-MM-DDTHH:MM:SS+00:00`（Howard Hinnant civil_from_days 算法）。
pub fn format_epoch_seconds(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // civil_from_days
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!("{year:04}-{month:02}-{d:02}T{h:02}:{m:02}:{s:02}+00:00")
}

/// 便捷函数：在 `directory` 下记录一条日志（等价 `DiagLog::new(dir).log_event(..)`）。
pub fn log_event(directory: &Path, action: &str, outcome: &str, duration_ms: Option<u64>) {
    DiagLog::new(directory).log_event(action, outcome, duration_ms);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "prtools-common-diag-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn timestamp_format_is_iso8601() {
        // 已知纪元：2026-12-21T00:00:00Z = 1797331200 秒
        assert_eq!(format_epoch_seconds(1_797_811_200), "2026-12-21T00:00:00+00:00");
        assert_eq!(format_epoch_seconds(0), "1970-01-01T00:00:00+00:00");
        assert_eq!(format_epoch_seconds(951_782_400), "2000-02-29T00:00:00+00:00");
    }

    #[test]
    fn writes_tab_separated_lines() {
        let dir = temp_dir("lines");
        let log = DiagLog::new(&dir);
        log.log_event("compare", "ok", Some(12));
        log.log_event("connect", "error", None);
        let text = fs::read_to_string(dir.join(LOG_FILE)).expect("read log");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        let cols: Vec<&str> = lines[0].split('\t').collect();
        assert_eq!(cols.len(), 4, "时间\\t动作\\t结果码\\t耗时: {lines:?}");
        assert_eq!(cols[1], "compare");
        assert_eq!(cols[2], "ok");
        assert!(cols[3].ends_with("ms"), "duration column: {}", cols[3]);
        let cols2: Vec<&str> = lines[1].split('\t').collect();
        assert_eq!(cols2.len(), 3, "duration omitted when None: {lines:?}");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn timing_details_use_fixed_fields_and_no_private_values() {
        let dir = temp_dir("timing");
        let log = DiagLog::new(&dir);
        log.log_timing(TimingRecord::new(
            "windows", "local", "branch.remote.list", Some(false), 15050, "ok", Some(42),
        ));
        let text = fs::read_to_string(dir.join(LOG_FILE)).expect("read timing log");
        assert!(text.contains("platform=win"));
        assert!(text.contains("mode=local"));
        assert!(text.contains("stage=branch.remote.list"));
        assert!(text.contains("cache=miss"));
        assert!(text.contains("count=42"));
        assert!(text.contains("15050ms"));
        assert!(!text.contains("C:\\"));
        assert!(!text.contains("github.com"));
        assert!(!text.contains("ghp_"));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn batch_timing_writes_only_detail_lines_without_private_values() {
        let dir = temp_dir("batch-timing");
        let log = DiagLog::new(&dir);
        log.log_timings(&[
            TimingRecord::new(
                "windows",
                "local",
                "repo.checkout_identity",
                None,
                120,
                "ok",
                Some(2),
            ),
            TimingRecord::new(
                "windows",
                "local",
                "git.refs.read",
                None,
                340,
                "git_refs_unavailable",
                Some(936),
            ),
        ]);
        let Ok(text) = fs::read_to_string(dir.join(LOG_FILE)) else {
            panic!("read batch timing");
        };
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("platform=win mode=local stage=repo.checkout_identity"));
        assert!(lines[0].contains("count=2"));
        assert!(lines[0].ends_with("120ms"));
        assert!(lines[1].contains("stage=git.refs.read"));
        assert!(lines[1].contains("git_refs_unavailable"));
        assert!(!text.contains("C:\\"));
        assert!(!text.contains("github.com"));
        assert!(!text.contains("main"));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rotates_at_limit_keeping_one_old_file() {
        let dir = temp_dir("rotate");
        let log = DiagLog::with_max_bytes(&dir, 1024);
        for i in 0..40 {
            log.log_event("load_branches", "ok", Some(i));
        }
        let rotated = dir.join(ROTATED_FILE);
        let current = dir.join(LOG_FILE);
        assert!(rotated.exists(), "desktop.log.1 must exist after rotation");
        assert!(current.exists());
        let rotated_len = fs::metadata(&rotated).expect("meta .1").len();
        let current_len = fs::metadata(&current).expect("meta").len();
        assert!(rotated_len > 1024, "rotated file exceeded threshold");
        assert!(current_len <= rotated_len, "current file is the fresh one");
        // 再写一条：内容追加到新文件
        log.log_event("activity", "ok", None);
        let text = fs::read_to_string(&current).expect("read current");
        assert!(text.contains("activity\tok"), "new lines go to fresh file");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn write_failure_is_silent() {
        // 指向一个"文件"充当目录的路径，制造 I/O 失败
        let dir = temp_dir("silent");
        fs::write(&dir, b"not a directory").expect("create blocking file");
        let log = DiagLog::new(&dir); // create_dir_all 会失败
        log.log_event("compare", "ok", None); // 不得 panic
        let log2 = DiagLog::new(dir.join("sub").join("deeper"));
        log2.log_event("compare", "ok", None); // 父路径是文件，亦失败但静默
        fs::remove_file(&dir).ok();
    }
}
