//! G4 Workflow 页状态模块。
//!
//! 切片 1a：运行列表核心状态机（加载/重置/过期/过滤投影/结果文案 +
//! 详情卡片文案构建）；懒加载 jobs、审批、详情/分支关联调度留桩（切片 1b）。
//!
//! 语义权威：`prtools/app/desktop_gui.py`（行号随方法标注）。

use serde_json::{json, Value};

use crate::app_state::{
    AppState, Job, JobKind, Page, WORKFLOW_EMPTY, WORKFLOW_ENVIRONMENTS, WORKFLOW_JOB_FAILURES,
    WORKFLOW_JOB_TERMINAL, WORKFLOW_NO_MATCH, WORKFLOW_SELECT_RUN,
};
use crate::ipc::ClientError;

/// 详情/预览票据（Python `(row, key, recover)` 的 Rust 化：行以 index 引用；
/// run_id/attempt/sha 取自 key 的末三段，Python `run_id, attempt, sha = key[-3:]`）。
#[derive(Clone, Debug)]
pub struct WorkflowDetailTicket {
    pub row_index: usize,
    pub key: String,
    pub run_id: i64,
    pub attempt: i64,
    pub sha: String,
    pub recover: bool,
}

/// 懒加载（jobs/审批）在飞票据（Python 闭包捕获的
/// `generation`/`repository`/行对象身份；行以 index 引用）。
#[derive(Clone, Debug)]
pub struct WorkflowRunTicket {
    pub row_index: usize,
    pub generation: u64,
    pub repository: String,
}

/// 投影后的行视图（对齐 Tk Treeview 的 values + 显示顺序）。
#[derive(Clone, Debug)]
pub struct WorkflowRowView {
    pub iid: String,
    pub state: String,
    pub env: String,
    pub time: String,
    pub run_label: String,
    pub failed: bool,
}

/// `_workflow_job_groups`（desktop_gui.py:1432-1452）。
#[derive(Default)]
pub struct WorkflowJobGroups {
    pub success: Vec<(String, String, Value)>,
    pub pending: Vec<(String, String, Value)>,
    pub failed: Vec<(String, String, Value)>,
    pub other: Vec<(String, String, Value)>,
}

impl WorkflowJobGroups {
    pub fn get(&self, key: &str) -> &Vec<(String, String, Value)> {
        match key {
            "success" => &self.success,
            "pending" => &self.pending,
            "failed" => &self.failed,
            _ => &self.other,
        }
    }
}

/// Python `WORKFLOW_JOB_TIMESTAMP` 形状校验（受控偏离：手工字符检查替代正则）。
fn iso_timestamp_shape(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() < 19 || bytes.len() > 64 {
        return false;
    }
    for (index, byte) in bytes.iter().enumerate() {
        let expect_digit = matches!(index, 0..=3 | 5..=6 | 8..=9 | 11..=12 | 14..=15 | 17..=18);
        match index {
            4 | 7 => {
                if *byte != b'-' {
                    return false;
                }
            }
            10 => {
                if *byte != b'T' {
                    return false;
                }
            }
            13 | 16 => {
                if *byte != b':' {
                    return false;
                }
            }
            _ => {
                if expect_digit && !byte.is_ascii_digit() {
                    return false;
                }
            }
        }
    }
    let rest = &text[19..];
    if rest.is_empty() {
        return true;
    }
    if let Some(frac) = rest.strip_prefix('.') {
        let digits = frac.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 || digits > 6 {
            return false;
        }
        return zone_shape_ok(&frac[digits..]);
    }
    zone_shape_ok(rest)
}

fn zone_shape_ok(zone: &str) -> bool {
    if zone == "Z" {
        return true;
    }
    let bytes = zone.as_bytes();
    if bytes.len() != 6 || (bytes[0] != b'+' && bytes[0] != b'-') {
        return false;
    }
    bytes[1].is_ascii_digit()
        && bytes[2].is_ascii_digit()
        && bytes[3] == b':'
        && bytes[4].is_ascii_digit()
        && bytes[5].is_ascii_digit()
        && zone[1..3].parse::<u8>().map(|h| h < 24).unwrap_or(false)
        && zone[4..6].parse::<u8>().map(|m| m < 60).unwrap_or(false)
}

/// ISO 时间戳 → UTC epoch 秒（受控偏离：无 chrono，手工按日历换算；
/// 解析失败返回 None）。
fn iso_to_utc_epoch(text: &str) -> Option<i64> {
    if !iso_timestamp_shape(text) {
        return None;
    }
    let year: i64 = text[0..4].parse().ok()?;
    let month: i64 = text[5..7].parse().ok()?;
    let day: i64 = text[8..10].parse().ok()?;
    let hour: i64 = text[11..13].parse().ok()?;
    let minute: i64 = text[14..16].parse().ok()?;
    let second: i64 = text[17..19].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // days_from_civil（Howard Hinnant 算法）。
    let years = if month <= 2 { year - 1 } else { year };
    let era = if years >= 0 { years } else { years - 399 } / 400;
    let year_of_era = years - era * 400;
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    let mut epoch = days * 86_400 + hour * 3_600 + minute * 60 + second;
    // 时区偏移 → UTC。
    let rest = &text[19..];
    let zone = if let Some(frac) = rest.strip_prefix('.') {
        &frac[frac
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .count()..]
    } else {
        rest
    };
    if let Some(offset) = zone_offset_seconds(zone) {
        epoch -= offset;
    }
    Some(epoch)
}

fn zone_offset_seconds(zone: &str) -> Option<i64> {
    if zone == "Z" || zone.is_empty() {
        return Some(0);
    }
    let sign = match zone.as_bytes()[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let hours: i64 = zone[1..3].parse().ok()?;
    let minutes: i64 = zone[4..6].parse().ok()?;
    Some(sign * (hours * 3_600 + minutes * 60))
}

fn epoch_to_text(epoch: i64) -> String {
    let days = epoch.div_euclid(86_400);
    let secs = epoch.rem_euclid(86_400);
    // civil_from_days（Howard Hinnant 算法）。
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02} +0000",
        year,
        m,
        d,
        secs / 3_600,
        (secs % 3_600) / 60
    )
}

pub fn workflow_job_groups(run: &Value) -> WorkflowJobGroups {
    let mut groups = WorkflowJobGroups::default();
    if let Some(jobs) = run.get("jobs").and_then(Value::as_array) {
        for job in jobs {
            let state = job
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string();
            let mut label = match job.get("environment").and_then(Value::as_str) {
                Some(env) if !env.is_empty() => env.to_string(),
                _ => format!(
                    "环境未知: {}",
                    job.get("job_name").and_then(Value::as_str).unwrap_or("")
                ),
            };
            if state == "success" {
                label += if job.get("sync_confirmed").map(python_truthy).unwrap_or(false) {
                    " ✓"
                } else {
                    " (同步未确认)"
                };
                groups.success.push((label, state, job.clone()));
            } else if state == "waiting" || state == "in_progress" {
                groups.pending.push((label, state, job.clone()));
            } else if WORKFLOW_JOB_FAILURES.contains(&state.as_str()) {
                groups.failed.push((label, state, job.clone()));
            } else {
                groups.other.push((label, state, job.clone()));
            }
        }
    }
    // 真实失败排在取消之前（desktop_gui.py:1450-1452）。
    groups.failed.sort_by_key(|(_, state, _)| state == "cancelled");
    groups
}

/// `_workflow_local_time`（desktop_gui.py:1453-1459）。
///
/// 受控偏离：无时区库——时间以 UTC 原样展示（后缀保留原偏移）。
pub fn workflow_local_time(value: &Value) -> String {
    match value.as_str() {
        Some(text) if !text.is_empty() => {
            if iso_timestamp_shape(text) {
                let normalized = text.replacen('Z', "+00:00", 1);
                let base = normalized[..16].to_string();
                let zone = if normalized.len() > 19 {
                    let rest = &normalized[19..];
                    if let Some(frac) = rest.strip_prefix('.') {
                        let digits = frac.chars().take_while(|c| c.is_ascii_digit()).count();
                        &frac[digits..]
                    } else {
                        rest
                    }
                } else {
                    "+00:00"
                };
                format!("{base} {zone}")
            } else {
                text.to_string()
            }
        }
        _ => "—".to_string(),
    }
}

/// `_workflow_job_instant`（desktop_gui.py:1460-1467）。
pub fn workflow_job_instant(value: &Value) -> Option<i64> {
    let text = value.as_str()?;
    if text.len() > 64 {
        return None;
    }
    iso_to_utc_epoch(text)
}

/// `_workflow_job_time`（desktop_gui.py:1469-1481）。
pub fn workflow_job_time(job: &Value) -> (Option<i64>, &'static str) {
    let state = job.get("state").and_then(Value::as_str).unwrap_or("");
    if state == "success" {
        if let Some(sync) = workflow_job_instant(job.get("sync_completed_at").unwrap_or(&Value::Null)) {
            return (Some(sync), "Argo 同步与健康检查 / Argo sync & health");
        }
    }
    if WORKFLOW_JOB_TERMINAL.contains(&state) {
        if let Some(end) = workflow_job_instant(job.get("completed_at").unwrap_or(&Value::Null)) {
            return (Some(end), "Job 完成 / Job completion");
        }
    }
    (None, "")
}

/// `_workflow_display_job_time`（desktop_gui.py:1482-1491）。
pub fn workflow_display_job_time(instant: Option<i64>) -> String {
    instant.map(epoch_to_text).unwrap_or_else(|| "—".to_string())
}

/// `_workflow_job_environments`（desktop_gui.py:1492-1498）。
pub fn workflow_job_environments(job: &Value) -> Vec<String> {
    let name = match job.get("environment").and_then(Value::as_str) {
        Some(name) if !name.trim().is_empty() => name.trim().to_string(),
        _ => return Vec::new(),
    };
    let segment = name
        .split('/')
        .rev()
        .map(str::trim)
        .find(|part| !part.is_empty())
        .unwrap_or("")
        .to_string();
    if segment.is_empty() {
        vec![name]
    } else {
        vec![name, segment]
    }
}

fn python_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().map(|n| n != 0.0).unwrap_or(false),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

pub fn workflow_run_identity(row: &Value) -> (String, i64, i64) {
    (
        row.get("tag")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        row.get("id").and_then(Value::as_i64).unwrap_or(0),
        row.get("run_attempt").and_then(Value::as_i64).unwrap_or(1),
    )
}

fn workflow_row_state(row: &Value) -> String {
    let mut state = row
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    if let Some(conclusion) = row.get("conclusion").and_then(Value::as_str) {
        if !conclusion.is_empty() {
            state.push_str(" / ");
            state.push_str(conclusion);
        }
    }
    state
}

impl AppState {
    /// `_tag_workflow_files` 的 Workflow 侧别名（desktop_gui.py:883-884）。
    fn current_workflow_files(&self) -> Vec<String> {
        match &self.repo_info {
            Some(info) => info.workflow_files.clone(),
            None => self.workflow_files.clone(),
        }
    }

    /// `_workflow_detail_key`（desktop_gui.py:1888-1891）。
    pub fn workflow_detail_key(&self, row: &Value) -> String {
        let (tag, id, attempt) = workflow_run_identity(row);
        format!(
            "{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}",
            self.connection_generation,
            self.workflow_generation,
            self.workflow_detail_scope,
            tag,
            id,
            attempt,
            row.get("sha")
                .map(|value| value.as_str().unwrap_or("None"))
                .unwrap_or("None"),
        )
    }

    /// `_workflow_needs_retry`（desktop_gui.py:3995-4000）。
    pub fn workflow_needs_retry(&self) -> bool {
        if self.repo_info.is_none() {
            return false;
        }
        !self.workflow_loaded || self.workflow_load_error || self.workflow_stale
    }

    /// `_queue_workflow_load`（desktop_gui.py:1392-1398）：只置 pending，由
    /// [`AppState::drain_pending_jobs`] 在 UI 帧或后台任务完成后启动。
    pub fn queue_workflow_load(&mut self) {
        if self.repo_info.is_none() || self.workflow_loaded || self.initial_fetch_pending {
            return;
        }
        self.workflow_load_pending = true;
    }

    /// `load_workflow_tags`（desktop_gui.py:1399-1431）。
    pub fn load_workflow_tags(
        &mut self,
        reset: bool,
        update_status: bool,
        revalidate_tags: bool,
    ) -> Option<Job> {
        if self.repo_info.is_none() {
            self.workflow_result = "先连接仓库 / Connect a repository first".to_string();
            return None;
        }
        if !reset && !(self.workflow_loaded && self.workflow_has_more) {
            return None;
        }
        if reset && revalidate_tags {
            self.mark_workflow_stale();
        }
        if self.busy {
            if reset {
                self.workflow_load_pending = true;
                self.workflow_revalidate_pending |= revalidate_tags;
            }
            return None;
        }
        self.workflow_load_pending = false;
        self.workflow_revalidate_pending = false;
        let mut workflow_name = self.workflow_name.trim().to_string();
        if workflow_name.is_empty() {
            let files = self.current_workflow_files();
            if files.len() != 1 {
                self.workflow_result = "未找到唯一支持的 Workflow；请检查默认分支并 Fetch / \
No unique supported workflow; check the default branch and Fetch"
                    .to_string();
                return None;
            }
            workflow_name = files[0].clone();
            self.workflow_name = workflow_name.clone();
        }
        self.busy = true;
        self.read_only_worker = true;
        self.association_worker = false;
        if update_status {
            self.status =
                "读取 Workflow Tag 和部署状态… / Loading workflow tags and deployments…"
                    .to_string();
        }
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: true,
            kind: JobKind::LoadWorkflowRuns {
                reset,
                revalidate_tags,
                update_status,
            },
        })
    }

    /// `_clear_workflow_rows`（desktop_gui.py:1343-1353）。
    pub fn clear_workflow_rows(&mut self) {
        self.workflow_generation += 1;
        self.cancel_workflow_detail();
        self.workflow_exact_override = None;
        self.workflow_rows.clear();
        self.workflow_visible_ids.clear();
        self.workflow_visible_order.clear();
        self.workflow_row_views.clear();
        self.workflow_selected_index = None;
        self.pending_workflow_approval_row = None;
        self.workflow_show_related = false;
    }

    /// `_reset_workflow_view`（desktop_gui.py:1354-1370）。
    pub fn reset_workflow_view(&mut self, preserve_filters: bool) {
        self.workflow_loaded = false;
        self.workflow_load_pending = false;
        self.workflow_revalidate_pending = false;
        self.workflow_stale = false;
        self.workflow_has_more = false;
        self.workflow_refreshed_at.clear();
        self.workflow_snapshot_notices.clear();
        self.workflow_load_error = false;
        self.clear_workflow_rows();
        if !preserve_filters {
            self.workflow_environment = None;
            self.workflow_all_statuses = false;
        }
        self.rebuild_workflow_environments();
        self.workflow_selected();
        self.render_workflow_result();
    }

    /// `_mark_workflow_stale`（desktop_gui.py:1371-1385）。
    pub fn mark_workflow_stale(&mut self) {
        if !self.workflow_loaded {
            return;
        }
        self.workflow_generation += 1;
        self.cancel_workflow_detail();
        self.workflow_stale = true;
        self.workflow_has_more = false;
        self.pending_workflow_approval_row = None;
        for row in &mut self.workflow_rows {
            if let Some(map) = row.as_object_mut() {
                map.remove("branch_association");
                if map.get("approval_state").and_then(Value::as_str) == Some("loading") {
                    map.remove("approval_state");
                }
            }
        }
        self.workflow_selected();
        self.render_workflow_result();
    }

    /// `_invalidate_workflow_tag_dependencies`（desktop_gui.py:1386-1391）。
    pub fn invalidate_workflow_tag_dependencies(&mut self) {
        self.tag_sync_blocked = true;
        self.tag_load_pending = false;
        self.revoke_tag_freshness("Tag 真值需重新核验 / Remote tags need revalidation");
        self.mark_workflow_stale();
    }

    /// `_rebuild_workflow_environments`（desktop_gui.py:1500-1526）。
    pub fn rebuild_workflow_environments(&mut self) {
        let reserved: Vec<String> = WORKFLOW_ENVIRONMENTS
            .iter()
            .filter_map(|(key, _)| key.map(str::to_string))
            .collect();
        let mut dynamic: Vec<(String, String)> = Vec::new();
        for row in &self.workflow_rows {
            if row.get("jobs_error").map(python_truthy).unwrap_or(false)
                || row.get("jobs").is_none()
            {
                continue;
            }
            if let Some(jobs) = row.get("jobs").and_then(Value::as_array) {
                for job in jobs {
                    for name in workflow_job_environments(job) {
                        let folded = name.to_lowercase();
                        if reserved.iter().any(|key| key.eq_ignore_ascii_case(&folded)) {
                            continue;
                        }
                        if !dynamic.iter().any(|(key, _)| *key == folded) {
                            dynamic.push((folded, name.clone()));
                        }
                    }
                }
            }
        }
        let key = self.workflow_environment.clone();
        let key_folded = key.as_ref().map(|k| k.to_lowercase());
        let in_reserved = key_folded
            .as_ref()
            .map(|k| reserved.iter().any(|item| item.eq_ignore_ascii_case(k)))
            .unwrap_or(true);
        let in_dynamic = key_folded
            .as_ref()
            .map(|k| dynamic.iter().any(|(item, _)| item == k))
            .unwrap_or(true);
        let mut label_of_current = String::new();
        if !in_reserved && !in_dynamic {
            if let Some(current) = &key {
                label_of_current = current.clone();
                dynamic.push((current.to_lowercase(), current.clone()));
            }
        }
        dynamic.sort_by(|a, b| a.0.cmp(&b.0));
        let mut labels: Vec<String> = WORKFLOW_ENVIRONMENTS
            .iter()
            .map(|(_, label)| label.to_string())
            .collect();
        let mut options: Vec<(Option<String>, String)> = WORKFLOW_ENVIRONMENTS
            .iter()
            .map(|(key, label)| (key.map(str::to_string), label.to_string()))
            .collect();
        for (identity, mut label) in dynamic {
            while labels.contains(&label) {
                label += " (Env)";
            }
            labels.push(label.clone());
            options.push((Some(identity), label));
        }
        self.workflow_environment_options = options;
        // 环境下拉的选中项由 UI 依据 key 匹配（Python current(index)）。
        let _ = key_folded;
        let _ = label_of_current;
    }

    /// `_workflow_environment_changed`（desktop_gui.py:1527-1538）。
    pub fn workflow_environment_changed(&mut self, index: usize) {
        let Some((key, _)) = self.workflow_environment_options.get(index) else {
            return;
        };
        if *key == self.workflow_environment {
            return;
        }
        self.workflow_environment = key.clone();
        self.workflow_all_statuses = false;
        self.project_workflow_rows(None);
    }

    /// `_workflow_status_changed`（desktop_gui.py:1539-1543）。
    pub fn workflow_status_changed(&mut self, index: usize) {
        if self.workflow_environment.is_none() {
            return;
        }
        self.workflow_all_statuses = index == 1;
        self.project_workflow_rows(None);
    }

    /// `_workflow_representative_job`（desktop_gui.py:1544-1560）。
    fn representative_job(&self, row: &Value) -> Option<(Value, Option<i64>)> {
        if row.get("jobs_error").map(python_truthy).unwrap_or(false) {
            return None;
        }
        row.get("jobs")?;
        let mut representative: Option<Value> = None;
        let mut latest: Option<i64> = None;
        if let Some(jobs) = row.get("jobs").and_then(Value::as_array) {
            for job in jobs {
                if !self.workflow_all_statuses
                    && job.get("state").and_then(Value::as_str) != Some("success")
                {
                    continue;
                }
                let environments = workflow_job_environments(job);
                let environment_folded = self
                    .workflow_environment
                    .as_ref()
                    .map(|key| key.to_lowercase());
                let matched = environment_folded
                    .map(|key| {
                        environments
                            .iter()
                            .any(|name| name.to_lowercase() == key)
                    })
                    .unwrap_or(false);
                if !matched {
                    continue;
                }
                let (instant, _) = workflow_job_time(job);
                if representative.is_none()
                    || instant
                        .map(|value| latest.is_none_or(|latest| value > latest))
                        .unwrap_or(false)
                {
                    representative = Some(job.clone());
                    latest = instant;
                }
            }
        }
        representative.map(|job| (job, latest))
    }

    /// `_workflow_default_values`（desktop_gui.py:1601-1615）。
    fn workflow_default_values(&self, row: &Value) -> ((String, String, String), bool) {
        let groups = workflow_job_groups(row);
        let state = workflow_row_state(row);
        let mut counts = String::new();
        for (key, marker) in [
            ("success", "✓"),
            ("pending", "◷"),
            ("failed", "✕"),
            ("other", "·"),
        ] {
            let items = groups.get(key);
            if !items.is_empty() {
                if !counts.is_empty() {
                    counts.push_str(" · ");
                }
                counts.push_str(marker);
                counts.push_str(&items.len().to_string());
            }
        }
        let jobs_error = row.get("jobs_error").map(python_truthy).unwrap_or(false);
        let unavailable = if jobs_error {
            "读取失败 / unavailable".to_string()
        } else {
            "—".to_string()
        };
        (
            (
                state,
                if counts.is_empty() {
                    unavailable
                } else {
                    counts
                },
                workflow_local_time(row.get("created_at").unwrap_or(&Value::Null)),
            ),
            !groups.failed.is_empty(),
        )
    }

    /// `_workflow_tags_loaded`（desktop_gui.py:1564-1600）。
    pub fn workflow_tags_loaded(&mut self, result: &Value, reset: bool, update_status: bool) {
        self.workflow_load_pending = false;
        let rows_valid = result
            .get("runs")
            .and_then(Value::as_array)
            .map(|rows| rows.iter().all(Value::is_object))
            .unwrap_or(false);
        if !rows_valid {
            self.workflow_load_failed(
                &ClientError::new("workflow_invalid", "Invalid workflow data returned by backend."),
                reset,
                update_status,
                false,
            );
            return;
        }
        if result.get("origin_branches").is_some() {
            self.origin_branches_loaded(result);
        }
        let preview = result.get("time").and_then(Value::as_str).map(str::to_string);
        let mut restore: Option<(String, i64, i64)> = None;
        if reset {
            if let Some((_, index)) = self.workflow_visible_selection() {
                restore = Some(workflow_run_identity(&self.workflow_rows[index]));
            }
            self.clear_workflow_rows();
            self.workflow_refreshed_at = preview.clone().unwrap_or_else(|| {
                // 受控偏离：无本地时区，UTC 时间戳。
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|duration| duration.as_secs() as i64)
                    .unwrap_or(0);
                epoch_to_text(now)
            });
        }
        if matches!(result.get("tags_fresh"), Some(Value::Bool(false))) && self.tags_fresh {
            self.revoke_tag_freshness("Tags 未同步；需刷新 / Tags not synchronized; refresh required");
        }
        self.workflow_loaded = true;
        self.workflow_stale = preview.is_some();
        self.workflow_load_error = false;
        self.workflow_has_more = result.get("has_more").map(python_truthy).unwrap_or(false);
        self.workflow_snapshot_notices.clear();
        if preview.is_some() {
            self.workflow_snapshot_notices
                .push("上次会话内缓存，正在更新 / Cached preview; refreshing".to_string());
        }
        if result.get("scan_limited").map(python_truthy).unwrap_or(false) {
            self.workflow_snapshot_notices
                .push("已达到历史扫描上限 / History scan limit reached.".to_string());
        }
        if let Some(warning) = result.get("warning").and_then(Value::as_str) {
            if !warning.is_empty() {
                self.workflow_snapshot_notices
                    .push("部分历史加载失败，可继续重试 / Some history could not be loaded; retry is available.".to_string());
            }
        }
        if let Some(rows) = result.get("runs").and_then(Value::as_array) {
            for row in rows {
                self.workflow_rows.push(row.clone());
            }
        }
        self.rebuild_workflow_environments();
        if update_status {
            self.status = "Workflow 数据已加载 / Workflow data loaded".to_string();
        }
        self.project_workflow_rows(restore);
    }

    /// `_project_workflow_rows`（desktop_gui.py:1616-1666）。
    ///
    /// 受控偏离：无 Tk 树；产出 `workflow_row_views`（显示顺序）与
    /// `workflow_visible_ids`/`workflow_selected_index`。
    pub fn project_workflow_rows(&mut self, restore: Option<(String, i64, i64)>) {
        let old_selection = self
            .workflow_visible_selection()
            .map(|(iid, _)| iid)
            .unwrap_or_default();
        let filtered = self.workflow_environment.is_some();
        let mut dated: Vec<(i64, String)> = Vec::new();
        let mut undated: Vec<String> = Vec::new();
        let mut views: Vec<WorkflowRowView> = Vec::new();
        let mut restored: Option<String> = None;
        for (index, row) in self.workflow_rows.iter().enumerate() {
            let iid = index.to_string();
            let (state, env, time, failed) = if filtered {
                match self.representative_job(row) {
                    None => continue,
                    Some((job, instant)) => {
                        let state = job
                            .get("state")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown")
                            .to_string();
                        let env = workflow_job_environments(&job)
                            .first()
                            .cloned()
                            .unwrap_or_default();
                        let time = workflow_display_job_time(instant);
                        let failed = WORKFLOW_JOB_FAILURES.contains(&state.as_str());
                        (state, env, time, failed)
                    }
                }
            } else {
                let ((state, env, time), failed) = self.workflow_default_values(row);
                (state, env, time, failed)
            };
            if filtered {
                if let Some((_, instant)) = self.representative_job(row) {
                    if let Some(instant) = instant {
                        dated.push((instant, iid.clone()));
                    } else {
                        undated.push(iid.clone());
                    }
                }
            } else {
                undated.push(iid.clone());
            }
            if let Some(restore) = &restore {
                if workflow_run_identity(row) == *restore {
                    restored = Some(iid.clone());
                }
            }
            views.push(WorkflowRowView {
                iid: iid.clone(),
                state,
                env,
                time,
                run_label: format!(
                    "#{} / {}",
                    row.get("run_number").and_then(Value::as_i64).unwrap_or(0),
                    row.get("run_attempt").and_then(Value::as_i64).unwrap_or(1)
                ),
                failed,
            });
        }
        dated.sort_by_key(|item| std::cmp::Reverse(item.0));
        let order: Vec<String> = dated
            .into_iter()
            .map(|(_, iid)| iid)
            .chain(undated)
            .collect();
        self.workflow_row_views = views;
        self.workflow_visible_ids = order.iter().cloned().collect();
        self.workflow_visible_order = order;
        let selected = if !old_selection.is_empty()
            && self.workflow_visible_ids.contains(&old_selection)
        {
            Some(old_selection)
        } else {
            restored.clone()
        };
        if let Some(selected) = &selected {
            self.workflow_selected_index = Some(selected.clone());
        } else if !self
            .workflow_selected_index
            .as_ref()
            .map(|current| self.workflow_visible_ids.contains(current))
            .unwrap_or(false)
        {
            self.workflow_selected_index = None;
        }
        self.workflow_selected();
        self.render_workflow_result();
    }

    /// `_render_workflow_result`（desktop_gui.py:1667-1693，逐字）。
    pub fn render_workflow_result(&mut self) {
        if !self.workflow_loaded && !self.workflow_load_error {
            self.workflow_result = "打开页面时加载 / Loaded when opened".to_string();
            return;
        }
        let loaded = self.workflow_rows.len();
        let shown = self.workflow_visible_order.len();
        let mut lines = Vec::new();
        lines.push(format!(
            "{} · 已加载 {} 个 Tag · 当前显示 {} 个 / {} tags loaded · {} shown · 首批刷新 / First batch: {}",
            self.workflow_name.trim(),
            loaded,
            shown,
            loaded,
            shown,
            if self.workflow_refreshed_at.is_empty() {
                "—"
            } else {
                &self.workflow_refreshed_at
            }
        ));
        lines.push("仅在已加载记录内筛选 / Filters apply only to loaded records. \
仅匹配当前远端 Tag 和目标提交、每 Tag 一个运行；状态不会自动更新，Job 成功不代表当前环境版本。 \
/ Current remote tags and target commits only, one run per tag; not live. Job success does not identify the current deployment.".to_string());
        if self.workflow_stale {
            lines.push(
                "Workflow 数据过期；请刷新后再加载更多 / Workflow data is stale; use Workflow Refresh."
                    .to_string(),
            );
        }
        if self.workflow_load_error {
            lines.push(
                "Workflow 加载失败；已有数据显示可能已过时 / Load failed; displayed data may be stale"
                    .to_string(),
            );
        } else if shown == 0 {
            if self.workflow_environment.is_some() {
                lines.push(WORKFLOW_NO_MATCH.to_string());
                if self.workflow_has_more {
                    lines.push("可加载更多 / More records can be loaded".to_string());
                }
            } else {
                lines.push(WORKFLOW_EMPTY.to_string());
            }
        }
        let jobs_unavailable = self
            .workflow_rows
            .iter()
            .filter(|row| row.get("jobs_error").map(python_truthy).unwrap_or(false))
            .count();
        lines.extend(self.workflow_snapshot_notices.iter().cloned());
        if jobs_unavailable > 0 {
            lines.push(format!(
                "{} 条的部署 Job 未能读取，可刷新重试 / Jobs unavailable for {} runs.",
                jobs_unavailable, jobs_unavailable
            ));
        }
        self.workflow_result = lines.join("\n");
    }

    /// `_workflow_load_failed`（desktop_gui.py:1694-1708）。
    pub fn workflow_load_failed(
        &mut self,
        error: &ClientError,
        reset: bool,
        update_status: bool,
        revalidate_tags: bool,
    ) {
        self.workflow_load_pending = false;
        self.workflow_load_error = true;
        if error.code == "workflow_stale" {
            self.invalidate_workflow_tag_dependencies();
        } else if reset {
            self.mark_workflow_stale();
            self.workflow_has_more = false;
        }
        if revalidate_tags && error.code != "workflow_stale" {
            self.revoke_tag_freshness("Tag 真值需重新核验 / Remote tags need revalidation");
        }
        if update_status {
            self.status = error.message.clone();
        }
        self.workflow_selected();
        self.render_workflow_result();
    }

    /// `_workflow_visible_selection`（desktop_gui.py:1709-1715）。
    pub fn workflow_visible_selection(&self) -> Option<(String, usize)> {
        let iid = self.workflow_selected_index.as_ref()?;
        if !self.workflow_visible_ids.contains(iid) {
            return None;
        }
        let index: usize = iid.parse().ok()?;
        self.workflow_rows.get(index).map(|_| (iid.clone(), index))
    }

    /// `_open_workflow_run`（desktop_gui.py:2147-2151）：选中运行 id 为正整数时
    /// 生成 GitHub Actions 运行链接。
    pub fn workflow_open_url(&self) -> Option<String> {
        let (_, index) = self.workflow_visible_selection()?;
        let run_id = self
            .workflow_rows
            .get(index)?
            .get("id")
            .and_then(Value::as_i64)?;
        if run_id <= 0 {
            return None;
        }
        let repository = self
            .repo_info
            .as_ref()
            .map(|info| info.repository.trim())
            .filter(|repository| !repository.is_empty())?;
        Some(format!(
            "https://github.com/{repository}/actions/runs/{run_id}"
        ))
    }

    /// `_workflow_local_exact`（desktop_gui.py:1848-1855）。
    pub fn workflow_local_exact(&self, row: &Value) -> Vec<String> {
        let Some(sha) = row.get("sha").and_then(Value::as_str) else {
            return Vec::new();
        };
        if sha.is_empty() {
            return Vec::new();
        }
        let shas = self
            .workflow_exact_override
            .as_ref()
            .unwrap_or(&self.remote_branch_shas);
        let mut names: Vec<String> = shas
            .iter()
            .filter(|(_, tip)| !tip.is_empty() && tip.eq_ignore_ascii_case(sha))
            .map(|(name, _)| name.clone())
            .collect();
        names.sort_by(|a, b| {
            a.to_lowercase()
                .cmp(&b.to_lowercase())
                .then_with(|| a.cmp(b))
        });
        names
    }

    /// 列头标题（desktop_gui.py:1624-1631）。
    pub fn workflow_column_titles(&self) -> (&'static str, &'static str, &'static str) {
        if self.workflow_environment.is_some() {
            (
                "Job 状态 / Job status",
                "环境 / Env",
                "部署时间 / Deploy time",
            )
        } else {
            ("状态 / Status", "Env / 部署", "创建时间 / Created")
        }
    }

    /// `_workflow_selected`（desktop_gui.py:1716-1846）。
    ///
    /// 详情卡片文案写入 `workflow_detail_message`（UI 渲染）；调度与懒加载
    /// 授权在切片 1b 接入（`schedule_workflow_detail`/`authorize_workflow_jobs`
    /// 当前为桩）。
    pub fn workflow_selected(&mut self) {
        // Python :1720-1721：pending 审批意图不指向当前行时立即取消（含无选中）。
        let selected_before = self.workflow_visible_selection();
        if self.pending_workflow_approval_row != selected_before.map(|(_, index)| index) {
            self.pending_workflow_approval_row = None;
        }
        let selection = self.workflow_visible_selection();
        let Some((iid, index)) = selection else {
            let mut message = WORKFLOW_SELECT_RUN.to_string();
            if self.workflow_visible_ids.is_empty() {
                if self.workflow_load_error {
                    message = "Workflow 加载失败 / Workflow load failed".to_string();
                } else if self.workflow_loaded {
                    message = if self.workflow_environment.is_some() {
                        WORKFLOW_NO_MATCH.to_string()
                    } else {
                        WORKFLOW_EMPTY.to_string()
                    };
                }
            }
            self.workflow_detail_message = message;
            return;
        };
        if self.pending_workflow_approval_row != Some(index) {
            self.pending_workflow_approval_row = None;
        }
        if self.workflow_selected_index.as_deref() != Some(iid.as_str()) {
            if let Some(previous) = &self.workflow_selected_index {
                if let Ok(previous_index) = previous.parse::<usize>() {
                    if let Some(row) = self.workflow_rows.get_mut(previous_index) {
                        if let Some(map) = row.as_object_mut() {
                            map.remove("branch_association");
                        }
                    }
                }
            }
            self.cancel_workflow_detail();
            self.workflow_show_related = false;
            self.workflow_selected_index = Some(iid.clone());
        }
        let row = self.workflow_rows[index].clone();
        let mut cards: Vec<String> = Vec::new();
        // ---- 运行摘要与触发者 ----
        cards.push(
            [
                format!(
                    "Tag / ref: {}",
                    row.get("tag")
                        .and_then(Value::as_str)
                        .filter(|text| !text.is_empty())
                        .unwrap_or("—")
                ),
                format!(
                    "Workflow 状态 / Workflow status: {} / {}",
                    row.get("status")
                        .and_then(Value::as_str)
                        .filter(|text| !text.is_empty())
                        .unwrap_or("unknown"),
                    row.get("conclusion")
                        .and_then(Value::as_str)
                        .filter(|text| !text.is_empty())
                        .unwrap_or("—")
                ),
                format!(
                    "运行编号 / Run: #{} · 尝试 / attempt {} · 创建时间 / Created: {}",
                    row.get("run_number")
                        .and_then(Value::as_i64)
                        .filter(|value| *value != 0)
                        .map(|value| value.to_string())
                        .unwrap_or_else(|| "—".to_string()),
                    row.get("run_attempt").and_then(Value::as_i64).unwrap_or(1),
                    workflow_local_time(row.get("created_at").unwrap_or(&Value::Null))
                ),
                format!(
                    "触发者 / Run actor: {}",
                    row.get("actor")
                        .and_then(Value::as_str)
                        .filter(|text| !text.is_empty())
                        .unwrap_or("—")
                ),
                "触发者是启动运行的账号，不代表审批人或部署执行者。 / The actor triggered this run; it is not an approver or deployment executor.".to_string(),
            ]
            .join("\n"),
        );
        // 卡片标题作为首行（对齐 Python Labelframe 标题参与文本收集）。
        cards[0] = format!(
            "运行摘要与触发者 / Run summary & trigger actor\n{}",
            cards[0]
        );
        // ---- 环境审批 ----
        let mut approval_lines: Vec<String> = Vec::new();
        let approval_state = row
            .get("approval_state")
            .and_then(Value::as_str)
            .unwrap_or("not_loaded");
        match approval_state {
            "loading" => approval_lines.push("读取中 / Loading…".to_string()),
            "not_loaded" => {
                if self.pending_workflow_approval_row == Some(index) {
                    approval_lines.push("等待读取审批记录 / Review history queued".to_string());
                } else {
                    approval_lines.push(
                        "选择此行读取审批记录 / Select this row to read review history"
                            .to_string(),
                    );
                }
            }
            "unavailable" => approval_lines.push(
                "审批记录不可用，无法确认审批人 / Review history unavailable".to_string(),
            ),
            _ => {
                let records = row
                    .get("approvals")
                    .and_then(|approvals| approvals.get("records"))
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if records.is_empty() {
                    approval_lines.push("未找到审批记录 / No review records found".to_string());
                }
                for record in &records {
                    let state = record.get("state").and_then(Value::as_str).unwrap_or("");
                    let state_text = match state {
                        "approved" => "已批准",
                        "rejected" => "已拒绝",
                        "pending" => "待审批",
                        other => other,
                    };
                    approval_lines.push(format!(
                        "{} · {} / {}: @{}",
                        record.get("environment").and_then(Value::as_str).unwrap_or(""),
                        state_text,
                        state,
                        record.get("user").and_then(Value::as_str).unwrap_or("")
                    ));
                }
                if row
                    .get("approvals")
                    .and_then(|approvals| approvals.get("truncated"))
                    .map(python_truthy)
                    .unwrap_or(false)
                {
                    approval_lines
                        .push("审批记录已截断 / Review history truncated".to_string());
                }
            }
        }
        approval_lines.push("记录按 Workflow 运行返回，可能包含其他重跑尝试；审批人不等同于实际执行者。 / History is returned for the workflow run and may include other attempts; approvers are not deployment executors.".to_string());
        cards.push(format!(
            "环境审批 / Environment approvals\n{}",
            approval_lines.join("\n")
        ));
        // ---- 部署 Job ----
        let mut job_lines: Vec<String> = Vec::new();
        if row.get("jobs_error").map(python_truthy).unwrap_or(false) {
            job_lines.push("部署 Job 未能读取 / Deployment jobs unavailable".to_string());
        } else if row.get("jobs").is_none() {
            if row.get("jobs_loading").map(python_truthy).unwrap_or(false) {
                job_lines.push("正在读取部署 Job… / Loading deployment jobs…".to_string());
            } else if row.get("jobs_waiting").map(python_truthy).unwrap_or(false) {
                job_lines.push("等待读取部署 Job / Deployment jobs queued".to_string());
            } else {
                job_lines
                    .push("选择此行后读取部署 Job / Select this row to read deployment jobs".to_string());
            }
        } else if row
            .get("jobs")
            .and_then(Value::as_array)
            .map(Vec::is_empty)
            .unwrap_or(true)
        {
            job_lines.push("没有检测到部署 Job（可能尚未运行或 Job 名称不同） / No deploy jobs detected (not run yet or job names differ)".to_string());
        } else {
            let groups = workflow_job_groups(&row);
            for (key, title) in [
                ("success", "成功 / Succeeded"),
                ("pending", "等待或运行 / Waiting or running"),
                ("failed", "失败或取消 / Failed or cancelled"),
                ("other", "跳过或其他 / Skipped or other"),
            ] {
                let items = groups.get(key);
                job_lines.push(format!(
                    "{}:{}",
                    title,
                    if items.is_empty() { " —" } else { "" }
                ));
                for (name, state, job) in items {
                    let (instant, source) = workflow_job_time(job);
                    let mut time_text = workflow_display_job_time(instant);
                    if state == "waiting" {
                        time_text += " · 未开始 / Not started";
                    } else if time_text != "—" {
                        time_text += &format!(" · {source}");
                        if state != "success" {
                            time_text += " · 非成功部署 / Not a successful deployment";
                        }
                    }
                    job_lines.push(format!("{name} ({state}) · {time_text}"));
                }
            }
        }
        job_lines.push("✓ 表示该次 Job 的 Argo 同步及健康检查步骤成功；同步未确认不代表失败。Job 成功不保证环境当前仍运行该版本。 / ✓ means this job's Argo sync and health checks succeeded; unconfirmed sync is not a failure, and job success does not prove the environment still runs this version.".to_string());
        cards.push(format!(
            "部署 Job / Deployment jobs\n{}",
            job_lines.join("\n")
        ));
        // ---- 分支关联 ----
        let mut branch_lines: Vec<String> = Vec::new();
        let branches = row
            .get("branch_association")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let local_exact = self.workflow_local_exact(&row);
        let exact: Vec<String> = branches
            .get("exact")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_else(|| local_exact.clone());
        let exact_count = branches
            .get("exact_count")
            .and_then(Value::as_i64)
            .unwrap_or(exact.len() as i64);
        let preview_checked = self.workflow_preview_key == Some(self.workflow_detail_key(&row));
        if row
            .get("sha")
            .and_then(Value::as_str)
            .map(|sha| !sha.is_empty())
            .unwrap_or(false)
            && (!preview_checked || self.workflow_preview_state != "readable")
        {
            branch_lines.push("本地精确预览待复核或仅部分可用 / Local tip preview not verified or partial; last observed matches".to_string());
        }
        let exact_names = if exact.is_empty() {
            "—".to_string()
        } else {
            exact
                .iter()
                .take(100)
                .map(|name| format!("origin/{name}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        branch_lines.push(format!(
            "已知分支头匹配（{}） / Known branch-tip matches ({}): {}",
            exact_count, exact_count, exact_names
        ));
        if exact_count > std::cmp::min(exact.len() as i64, 100) {
            branch_lines.push(format!(
                "分支头匹配列表已截断，共 {} 个 / Tip match list truncated ({} known)",
                exact_count, exact_count
            ));
        }
        let state = branches.get("status").and_then(Value::as_str);
        if self.workflow_stale
            || state == Some("unavailable")
            || row
                .get("sha")
                .and_then(Value::as_str)
                .map(|sha| sha.is_empty())
                .unwrap_or(true)
            || (preview_checked && self.workflow_preview_state == "unavailable")
        {
            branch_lines.push("关联分支不可用 / Branch association unavailable".to_string());
            if preview_checked
                && self.workflow_preview_state == "unavailable"
                && !self.workflow_stale
            {
                branch_lines
                    .push("展开其他关联分支以重试 / Expand other reachable branches to retry".to_string());
            }
        } else if state.is_none() {
            branch_lines.push(
                if self.pending_workflow_detail.is_some() && preview_checked {
                    "查询中 / Looking up reachable history".to_string()
                } else {
                    "仅精确匹配，历史未覆盖 / Exact only; history not covered".to_string()
                },
            );
        } else {
            let related: Vec<String> = branches
                .get("related")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let count = branches
                .get("related_count")
                .and_then(Value::as_i64)
                .unwrap_or(related.len() as i64);
            let known = state == Some("complete")
                && !branches.get("truncated").map(python_truthy).unwrap_or(false);
            if self.workflow_show_related || exact.is_empty() {
                let related_names = if related.is_empty() {
                    if known {
                        "无 / None".to_string()
                    } else {
                        "未知 / Unknown".to_string()
                    }
                } else {
                    related
                        .iter()
                        .take(100)
                        .map(|name| format!("origin/{name}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                branch_lines.push(format!(
                    "其他已知关联分支（关联 {}） / Other known associated branches ({}): {}",
                    count, count, related_names
                ));
                if count > std::cmp::min(related.len() as i64, 100)
                    || branches.get("truncated").map(python_truthy).unwrap_or(false)
                {
                    branch_lines.push("关联列表已截断 / Association list truncated".to_string());
                }
            } else {
                branch_lines.push(format!(
                    "其他已知关联分支（关联 {}） / Other known associated branches ({})（可展开 / expand）",
                    count, count
                ));
            }
            if !known {
                branch_lines
                    .push("历史关联仅部分可用 / History coverage is partial".to_string());
            }
        }
        branch_lines
            .push("关联分支不代表 Tag 创建来源。 / Branch associations do not prove where the tag was created.".to_string());
        cards.push(format!(
            "分支关联 / Branch associations\n{}",
            branch_lines.join("\n")
        ));
        self.workflow_detail_message = cards.join("\n\n");
        // Python：jobs 由 _workflow_selected 授权（:1738）；审批仅由选中事件
        // 授权（:2009，_authorize_workflow_approvals）——headless 下由测试/UI
        // 显式调用 authorize_workflow_approvals；无返回通道的任务入队
        // `spawned_jobs`，由 drain 按序消费（对齐 _run_async 事件队列）。
        if let Some(job) = self.authorize_workflow_jobs(index) {
            self.spawned_jobs.push(job);
        }
        self.schedule_workflow_detail(index);
    }

    /// `_cancel_workflow_detail`（desktop_gui.py:1856-1864）。
    pub fn cancel_workflow_detail(&mut self) {
        self.workflow_detail_scope += 1;
        self.pending_workflow_detail = None;
        self.workflow_preview_key = None;
        self.workflow_preview_snapshot = None;
    }

    /// `_leave_workflow_details`（desktop_gui.py:1865-1871）。
    pub fn leave_workflow_details(&mut self) {
        self.cancel_workflow_detail();
        self.pending_workflow_approval_row = None;
        if let Some((_, index)) = self.workflow_visible_selection() {
            if let Some(row) = self.workflow_rows.get_mut(index) {
                if let Some(map) = row.as_object_mut() {
                    map.remove("branch_association");
                }
            }
        }
    }

    /// `_workflow_still_current`（Python 闭包 `still_current`，:2046-2050）。
    fn workflow_run_ticket_current(&self, ticket: &WorkflowRunTicket) -> bool {
        ticket.generation == self.workflow_generation
            && self
                .repo_info
                .as_ref()
                .map(|info| info.repository == ticket.repository)
                .unwrap_or(false)
            && ticket.row_index < self.workflow_rows.len()
    }

    /// `_authorize_workflow_jobs`（desktop_gui.py:2015-2034）。
    ///
    /// WF-11：部署 Job 仅为选中行懒加载。返回待执行任务；无返回通道的调用方
    /// （workflow_selected）经 `spawned_job` 暂存、drain 消费。
    pub fn authorize_workflow_jobs(&mut self, row_index: usize) -> Option<Job> {
        if self.workflow_stale || self.repo_info.is_none() {
            return None;
        }
        let row = self.workflow_rows.get(row_index)?;
        // Python `row.get("jobs") is None`：缺失与 null 都视为待加载。
        if matches!(row.get("jobs"), Some(value) if !value.is_null())
            || row.get("jobs_error").map(python_truthy).unwrap_or(false)
            || row.get("jobs_loading").map(python_truthy).unwrap_or(false)
            || row.get("jobs_waiting").map(python_truthy).unwrap_or(false)
        {
            return None;
        }
        if self.busy {
            if let Some(row) = self.workflow_rows.get_mut(row_index) {
                if let Some(map) = row.as_object_mut() {
                    map.insert("jobs_waiting".to_string(), Value::Bool(true));
                }
            }
            return None;
        }
        self.queue_workflow_jobs(row_index)
    }

    /// `_queue_workflow_jobs`（desktop_gui.py:2035-2091）。
    pub fn queue_workflow_jobs(&mut self, row_index: usize) -> Option<Job> {
        let row = self.workflow_rows.get(row_index)?;
        let run_id = row.get("id").and_then(Value::as_i64);
        let valid = matches!(run_id, Some(id) if id > 0) && self.repo_info.is_some();
        if !valid {
            if let Some(row) = self.workflow_rows.get_mut(row_index) {
                if let Some(map) = row.as_object_mut() {
                    map.insert(
                        "jobs_error".to_string(),
                        Value::String("Deployment jobs unavailable; refresh to retry.".to_string()),
                    );
                }
            }
            self.workflow_selected();
            return None;
        }
        if self.busy {
            if let Some(row) = self.workflow_rows.get_mut(row_index) {
                if let Some(map) = row.as_object_mut() {
                    map.insert("jobs_waiting".to_string(), Value::Bool(true));
                }
            }
            self.workflow_selected();
            return None;
        }
        let run_id = run_id.unwrap_or(0);
        if let Some(row) = self.workflow_rows.get_mut(row_index) {
            if let Some(map) = row.as_object_mut() {
                map.remove("jobs_waiting");
                map.insert("jobs_loading".to_string(), Value::Bool(true));
            }
        }
        let repository = self
            .repo_info
            .as_ref()
            .map(|info| info.repository.clone())
            .unwrap_or_default();
        self.workflow_jobs_inflight = Some(WorkflowRunTicket {
            row_index,
            generation: self.workflow_generation,
            repository,
        });
        self.busy = true;
        self.read_only_worker = true;
        self.association_worker = true;
        self.status = "读取部署 Job… / Loading deployment jobs…".to_string();
        // Python `rerender_if_selected()` 在发起后立即重投影。
        self.project_workflow_rows(None);
        let selection = self.workflow_visible_selection();
        if matches!(selection, Some((_, index)) if index == row_index) {
            self.workflow_selected();
        }
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: false,
            kind: JobKind::WorkflowRunJobs { run_id },
        })
    }

    /// `loaded`/`failed`（desktop_gui.py:2053-2085）。
    pub fn workflow_jobs_result(&mut self, result: Result<Value, ClientError>) {
        let Some(ticket) = self.workflow_jobs_inflight.take() else {
            return;
        };
        let current = self.workflow_run_ticket_current(&ticket);
        if !current {
            return;
        }
        let row_index = ticket.row_index;
        match result {
            Ok(value) => {
                if let Some(row) = self.workflow_rows.get_mut(row_index) {
                    if let Some(map) = row.as_object_mut() {
                        map.remove("jobs_loading");
                        map.remove("jobs_waiting");
                        match value.get("jobs").filter(|jobs| jobs.is_array()) {
                            Some(jobs) => {
                                map.insert("jobs".to_string(), jobs.clone());
                            }
                            None => {
                                map.insert(
                                    "jobs_error".to_string(),
                                    Value::String(
                                        "Deployment jobs unavailable; refresh to retry."
                                            .to_string(),
                                    ),
                                );
                            }
                        }
                    }
                }
            }
            Err(error) => {
                if let Some(row) = self.workflow_rows.get_mut(row_index) {
                    if let Some(map) = row.as_object_mut() {
                        map.remove("jobs_loading");
                        map.remove("jobs_waiting");
                        map.insert(
                            "jobs_error".to_string(),
                            Value::String(
                                "Deployment jobs unavailable; refresh to retry.".to_string(),
                            ),
                        );
                    }
                }
                if error.code == "workflow_stale" {
                    self.invalidate_workflow_tag_dependencies();
                    return;
                }
            }
        }
        // `rerender_if_selected`（:2052-2057）。
        if self.workflow_run_ticket_current(&ticket) {
            self.project_workflow_rows(None);
            if matches!(self.workflow_visible_selection(), Some((_, index)) if index == row_index) {
                self.workflow_selected();
            }
        }
    }

    /// `_authorize_workflow_approvals`（desktop_gui.py:2009-2014）。
    pub fn authorize_workflow_approvals(&mut self, row_index: usize) -> Option<Job> {
        if self.workflow_stale {
            return None;
        }
        let selected = self.workflow_visible_selection();
        if !matches!(selected, Some((_, index)) if index == row_index) {
            return None;
        }
        let state = self
            .workflow_rows
            .get(row_index)
            .and_then(|row| row.get("approval_state"))
            .and_then(Value::as_str)
            .unwrap_or("not_loaded");
        if state != "not_loaded" {
            return None;
        }
        self.queue_workflow_approvals(row_index)
    }

    /// `_queue_workflow_approvals`（desktop_gui.py:2092-2146）。
    pub fn queue_workflow_approvals(&mut self, row_index: usize) -> Option<Job> {
        let row = self.workflow_rows.get(row_index)?;
        let run_id = row.get("id").and_then(Value::as_i64);
        let valid = matches!(run_id, Some(id) if id > 0) && self.repo_info.is_some();
        if !valid {
            if let Some(row) = self.workflow_rows.get_mut(row_index) {
                if let Some(map) = row.as_object_mut() {
                    map.insert("approval_state".to_string(), Value::String("unavailable".into()));
                }
            }
            self.workflow_selected();
            return None;
        }
        if self.busy {
            self.pending_workflow_approval_row = Some(row_index);
            self.workflow_selected();
            return None;
        }
        self.pending_workflow_approval_row = None;
        if let Some(row) = self.workflow_rows.get_mut(row_index) {
            if let Some(map) = row.as_object_mut() {
                map.insert("approval_state".to_string(), Value::String("loading".into()));
            }
        }
        let repository = self
            .repo_info
            .as_ref()
            .map(|info| info.repository.clone())
            .unwrap_or_default();
        self.workflow_approvals_inflight = Some(WorkflowRunTicket {
            row_index,
            generation: self.workflow_generation,
            repository,
        });
        self.busy = true;
        self.read_only_worker = true;
        self.association_worker = false;
        self.status = "读取环境审批记录… / Loading environment review history…".to_string();
        if matches!(self.workflow_visible_selection(), Some((_, index)) if index == row_index) {
            self.workflow_selected();
        }
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: true,
            kind: JobKind::WorkflowRunApprovals {
                run_id: run_id.unwrap_or(0),
            },
        })
    }

    /// `loaded`/`failed`（desktop_gui.py:2108-2141）。
    pub fn workflow_approvals_result(&mut self, result: Result<Value, ClientError>) {
        let Some(ticket) = self.workflow_approvals_inflight.take() else {
            return;
        };
        let current = self.workflow_run_ticket_current(&ticket);
        if !current {
            return;
        }
        let row_index = ticket.row_index;
        match result {
            Ok(value) => {
                let records = value.get("records").and_then(Value::as_array);
                let valid = records
                    .map(|records| {
                        records.len() <= 500
                            && records.iter().all(|item| {
                                item.is_object()
                                    && item.get("environment").and_then(Value::as_str).is_some()
                                    && matches!(
                                        item.get("state").and_then(Value::as_str),
                                        Some("approved") | Some("rejected") | Some("pending")
                                    )
                                    && item.get("user").and_then(Value::as_str).is_some()
                            })
                    })
                    .unwrap_or(false);
                if let Some(row) = self.workflow_rows.get_mut(row_index) {
                    if let Some(map) = row.as_object_mut() {
                        if valid {
                            map.insert("approval_state".to_string(), Value::String("loaded".into()));
                            map.insert("approvals".to_string(), value);
                        } else {
                            map.insert(
                                "approval_state".to_string(),
                                Value::String("unavailable".into()),
                            );
                        }
                    }
                }
                self.status = if valid {
                    "环境审批记录已读取 / Environment review history loaded".to_string()
                } else {
                    "审批记录响应无效 / Invalid environment review history".to_string()
                };
            }
            Err(error) => {
                if let Some(row) = self.workflow_rows.get_mut(row_index) {
                    if let Some(map) = row.as_object_mut() {
                        map.insert(
                            "approval_state".to_string(),
                            Value::String("unavailable".into()),
                        );
                    }
                }
                self.status = error.message.clone();
                if error.code == "workflow_stale" {
                    self.invalidate_workflow_tag_dependencies();
                    return;
                }
            }
        }
        // `rerender_if_selected`（:2106-2108）：审批不改变投影，仅刷新详情。
        if self.workflow_run_ticket_current(&ticket)
            && matches!(self.workflow_visible_selection(), Some((_, index)) if index == row_index)
        {
            self.workflow_selected();
        }
    }

    /// `_schedule_workflow_detail`（desktop_gui.py:1897-1914）。
    ///
    /// 受控偏离：无 `after_idle` 定时器——直接置 pending，由 drain 消费。
    pub fn schedule_workflow_detail(&mut self, row_index: usize) {
        self.schedule_workflow_detail_impl(row_index, true);
    }

    fn schedule_workflow_detail_impl(&mut self, row_index: usize, recover: bool) {
        let Some(row) = self.workflow_rows.get(row_index) else {
            return;
        };
        if self.workflow_stale
            || self.repo_info.is_none()
            || self.pending_workflow_detail.is_some()
        {
            return;
        }
        let sha = row.get("sha").and_then(Value::as_str).unwrap_or("");
        if sha.is_empty() {
            return;
        }
        if row.get("branch_association").is_some() {
            return;
        }
        if self.selected_page != Page::Workflow {
            return;
        }
        let key = self.workflow_detail_key(row);
        if self.workflow_preview_key.as_deref() == Some(key.as_str())
            && (self.workflow_preview_state == "unavailable"
                || (!self.workflow_local_exact(row).is_empty() && !self.workflow_show_related))
        {
            return;
        }
        let (tag, run_id, attempt) = workflow_run_identity(row);
        let _ = tag;
        self.pending_workflow_detail = Some(WorkflowDetailTicket {
            row_index,
            key,
            run_id,
            attempt,
            sha: sha.to_string(),
            recover,
        });
    }

    /// `_workflow_detail_current`（desktop_gui.py:1892-1896）。
    fn workflow_detail_current(&self, ticket: &WorkflowDetailTicket) -> bool {
        if self.selected_page != Page::Workflow || self.workflow_stale {
            return false;
        }
        match self.workflow_visible_selection() {
            Some((_, index)) if index == ticket.row_index => {
                self.workflow_rows
                    .get(ticket.row_index)
                    .map(|row| self.workflow_detail_key(row) == ticket.key)
                    .unwrap_or(false)
            }
            _ => false,
        }
    }

    /// `_load_workflow_detail`（desktop_gui.py:1915-2000，双阶段）。
    pub fn load_workflow_detail(&mut self) -> Option<Job> {
        if self.busy {
            return None;
        }
        let ticket = self.pending_workflow_detail.clone()?;
        if !self.workflow_detail_current(&ticket) {
            self.pending_workflow_detail = None;
            return None;
        }
        if self.workflow_preview_key.as_deref() != Some(ticket.key.as_str()) {
            // 阶段一：复核本地分支头（update_status=False、association=True）。
            self.busy = true;
            self.read_only_worker = true;
            self.association_worker = true;
            return Some(Job {
                generation: self.connection_generation,
                refresh_activity: false,
                kind: JobKind::WorkflowDetailPreview,
            });
        }
        // 阶段二：run_id/attempt/sha 形态的关联查询。
        self.busy = true;
        self.read_only_worker = true;
        self.association_worker = true;
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: false,
            kind: JobKind::WorkflowDetailAssociation {
                run_id: ticket.run_id,
                attempt: ticket.attempt,
                sha: ticket.sha.clone(),
            },
        })
    }

    fn workflow_detail_recheck(&mut self, row_index: usize) {
        // `recheck_context`（desktop_gui.py:1962-1966）。
        self.workflow_preview_key = None;
        self.schedule_workflow_detail_impl(row_index, false);
        self.workflow_selected();
    }

    /// `preview_failed`（desktop_gui.py:1935-1943）。
    fn workflow_detail_preview_failed(&mut self, ticket: &WorkflowDetailTicket) {
        self.pending_workflow_detail = None;
        self.workflow_preview_key = Some(ticket.key.clone());
        self.workflow_preview_state = "unavailable".to_string();
        self.workflow_show_related = false;
        self.workflow_selected();
    }

    /// `preview_loaded`（desktop_gui.py:1944-1961）。
    pub fn workflow_detail_preview_result(&mut self, result: Result<Value, ClientError>) {
        let Some(ticket) = self.pending_workflow_detail.clone() else {
            return;
        };
        if !self.workflow_detail_current(&ticket) {
            return;
        }
        let value = match result {
            Ok(value) => value,
            Err(_) => {
                self.workflow_detail_preview_failed(&ticket);
                return;
            }
        };
        if !crate::app_state::is_valid_tag_view(&value) {
            self.workflow_detail_preview_failed(&ticket);
            return;
        }
        self.apply_preview_branch_gate(&value);
        if self.tags_fresh
            && !value.get("tags_fresh").map(python_truthy).unwrap_or(false)
        {
            self.tag_sync_blocked = true;
            self.revoke_tag_freshness("Tags 未同步；请刷新 / Tags not synchronized; refresh required");
        }
        if value.get("workflow_stale").map(python_truthy).unwrap_or(false) {
            self.mark_workflow_stale();
            return;
        }
        let historical = self.preview_has_historical_branches(&value);
        if historical {
            self.workflow_exact_override = Some(self.remote_branch_shas.clone());
        }
        let cache_state = value
            .get("cache_state")
            .and_then(Value::as_str)
            .unwrap_or("unavailable");
        let snapshot = value.get("snapshot").cloned();
        if historical
            || cache_state == "unavailable"
            || !snapshot.as_ref().map(python_truthy).unwrap_or(false)
        {
            self.workflow_detail_preview_failed(&ticket);
            return;
        }
        self.pending_workflow_detail = None;
        // Python observed = {name: sha}；Rust 转成 String（None → ""，与
        // `workflow_local_exact` 的空 tip 守卫等价）。
        let observed = self.observe_preview_branches(&value);
        let observed_strings: std::collections::HashMap<String, String> = observed
            .into_iter()
            .map(|(name, sha)| {
                (
                    name,
                    sha.as_str().map(str::to_string).unwrap_or_default(),
                )
            })
            .collect();
        self.workflow_exact_override = Some(observed_strings);
        self.workflow_preview_key = Some(ticket.key.clone());
        self.workflow_preview_state = cache_state.to_string();
        self.workflow_preview_snapshot = snapshot;
        self.schedule_workflow_detail_impl(ticket.row_index, ticket.recover);
        self.workflow_selected();
    }

    /// `loaded`/`failed`（desktop_gui.py:1967-1999）。
    pub fn workflow_detail_association_result(&mut self, result: Result<Value, ClientError>) {
        let Some(ticket) = self.pending_workflow_detail.clone() else {
            return;
        };
        if !self.workflow_detail_current(&ticket) {
            return;
        }
        let row_index = ticket.row_index;
        let value = match result {
            Ok(value) => value,
            Err(error) => {
                self.pending_workflow_detail = None;
                if error.code == "workflow_stale" {
                    self.invalidate_workflow_tag_dependencies();
                } else if error.code == "workflow_unverified" {
                    self.mark_workflow_stale();
                } else if error.code == "snapshot_changed" && ticket.recover {
                    self.workflow_detail_recheck(row_index);
                } else {
                    self.workflow_detail_loaded_value(
                        &ticket,
                        json!({"status": "unavailable"}),
                    );
                }
                return;
            }
        };
        let snapshot_matches = value.get("snapshot") == self.workflow_preview_snapshot.as_ref();
        let unavailable = value.get("status").and_then(Value::as_str) == Some("unavailable");
        if !snapshot_matches && !unavailable {
            if ticket.recover {
                self.workflow_detail_recheck(row_index);
            } else {
                self.workflow_detail_loaded_value(
                    &ticket,
                    json!({"status": "unavailable"}),
                );
            }
            return;
        }
        self.workflow_detail_loaded_value(&ticket, value);
    }

    /// `loaded` 正常路径：写入 `row.branch_association` 并刷新详情。
    fn workflow_detail_loaded_value(&mut self, ticket: &WorkflowDetailTicket, value: Value) {
        self.pending_workflow_detail = None;
        if let Some(row) = self.workflow_rows.get_mut(ticket.row_index) {
            if let Some(map) = row.as_object_mut() {
                map.insert("branch_association".to_string(), value);
            }
        }
        self.workflow_selected();
    }

    /// `_workflow_related_changed`（desktop_gui.py:1872-1886）。
    pub fn workflow_related_changed(&mut self) {
        let Some((_, index)) = self.workflow_visible_selection() else {
            self.workflow_selected();
            return;
        };
        let row = self.workflow_rows[index].clone();
        if self.workflow_show_related {
            let association = row
                .get("branch_association")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let retry_association = matches!(
                association.get("status").and_then(Value::as_str),
                Some("partial") | Some("unavailable")
            );
            if retry_association
                || (self.workflow_preview_key == Some(self.workflow_detail_key(&row))
                    && self.workflow_preview_state == "unavailable")
            {
                // 仅显式展开会重试失败的探测；失效票据同时丢弃过期完成。
                self.cancel_workflow_detail();
                if let Some(row) = self.workflow_rows.get_mut(index) {
                    if let Some(map) = row.as_object_mut() {
                        map.remove("branch_association");
                    }
                }
            }
        }
        if !self.workflow_show_related && !self.workflow_local_exact(&row).is_empty() {
            self.cancel_workflow_detail();
            if let Some(row) = self.workflow_rows.get_mut(index) {
                if let Some(map) = row.as_object_mut() {
                    map.remove("branch_association");
                }
            }
        }
        self.workflow_selected();
    }
}
