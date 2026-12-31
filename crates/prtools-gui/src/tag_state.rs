//! G3 Tags 页状态模块。
//!
//! 切片 2：数据模型、常量、纯函数（对齐 `prtools/app/desktop_gui.py`）；
//! 状态机（预览/历史调度、弹窗、workflow link 等）见切片 3。

use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};

use crate::app_state::{
    is_valid_tag_view, python_truthy, AppState, Job, JobKind, Page, DEPLOY_WORKFLOW,
    POM_TAG_BRANCHES,
};
use crate::ipc::ClientError;

/// 计算中占位文案（`desktop_gui.py:39`）。
pub const TAG_COMPUTING: &str = "计算中 / Computing";
/// 单次自动可达 Tag 检查的分支头上限（`desktop_gui.py:42`）。
pub const REACHABLE_TAG_LIMIT: usize = 32;
/// Workflow 运行查找中提示（`desktop_gui.py:54`）。
pub const TAG_WORKFLOW_LOOKUP_PENDING: &str =
    "正在查找 GitHub Workflow 运行… / Looking up GitHub Workflow run…";
/// Workflow 运行链接文案模板（`desktop_gui.py:55`）。
pub const TAG_WORKFLOW_LINK_TEXT: &str =
    "在 GitHub 查看 Workflow 运行 #{number} / Open workflow run on GitHub #{number}";
/// Tag 已创建但 Workflow 运行尚未出现（`desktop_gui.py:56-60`）。
pub const TAG_WORKFLOW_NOT_FOUND: &str = "Tag 已创建成功；GitHub Workflow 运行尚未出现（not yet），可稍后手动重新查找 / \
Tag created successfully; the GitHub Workflow run is not yet available; look it up again manually later";
/// Tag 已创建但 Workflow 运行链接查找失败（`desktop_gui.py:61-64`）。
pub const TAG_WORKFLOW_LOOKUP_FAILED: &str = "Tag 已创建成功；GitHub Workflow 运行链接暂不可用（查找失败） / \
Tag created successfully; the GitHub Workflow run link is temporarily unavailable (lookup failed)";
/// Tag 已创建但数据已变化，链接需重新查找（`desktop_gui.py:65-69`）。
pub const TAG_WORKFLOW_LOOKUP_STALE: &str = "Tag 已创建成功；GitHub Workflow 运行链接暂不可用（Tag 数据已变化，请重新查找） / \
Tag created successfully; the GitHub Workflow run link is temporarily unavailable (Tag data changed; look it up again)";
/// 重新查找按钮文案（`desktop_gui.py:70`）。
pub const TAG_WORKFLOW_RETRY_LABEL: &str = "重新查找 Workflow 运行 / Look up workflow run again";

/// 会话失效错误码 → 安全文案（`desktop_gui.py:71-75`）。
pub fn safe_session_lost_message(code: &str) -> Option<&'static str> {
    match code {
        "repository_changed" => {
            Some("仓库已切换，请重新连接 / Repository changed; reconnect to continue")
        }
        "github_auth_failed" => {
            Some("GitHub 认证已失效，请重新连接 / GitHub authentication expired; reconnect to continue")
        }
        "github_auth_required" => {
            Some("需要 GitHub 认证，请重新连接 / GitHub authentication required; reconnect to continue")
        }
        _ => None,
    }
}

/// Tag 异步操作的代际快照：连接代际 / 快照代际 / 历史作用域。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TagScope {
    pub connection_generation: u64,
    pub snapshot_generation: u64,
    pub history_scope: u64,
}

/// 待执行的 Tag 调度意图（对应 Python `_pending_tag_preview` / `_pending_tag_history`）。
#[derive(Clone, Debug)]
pub enum TagScheduled {
    Preview { scope: TagScope, recover: bool },
    History {
        scope: TagScope,
        targets: Vec<String>,
        next_index: usize,
        recover: bool,
    },
}

/// Tags 列表中一行（对应 Python `_tag_rows` 的值）。
#[derive(Clone, Debug, Default)]
pub struct TagRow {
    pub branch: Value,
    pub tags: String,
    pub relation: String,
    pub tag_action: bool,
}

/// Tag 创建对话框状态（对应 Python `_tag_dialog`）。
#[derive(Clone, Debug, Default)]
pub struct TagDialog {
    pub branch: String,
    pub repository: String,
    pub target_sha: String,
    pub online: bool,
    pub input: String,
    pub pending_suggestion: bool,
    pub suggestion_status: String,
}

/// Tag 创建/校验错误对话框状态（对应 Python `_tag_error_dialog`）。
#[derive(Clone, Debug, Default)]
pub struct TagErrorDialog {
    pub title: String,
    pub message: String,
}

/// Workflow 运行查找上下文（对应 Python `_tag_workflow_lookup_context`）。
#[derive(Clone, Debug, Default)]
pub struct TagWorkflowContext {
    pub token: u64,
    pub tag: String,
    pub sha: String,
    pub branch: String,
    pub repository: String,
    pub connection_generation: u64,
    pub workflow_name: String,
    pub workflow_stale_snapshot: bool,
    pub workflow_has_more_snapshot: bool,
}

/// Tag 建议来源（对应 Python 建议状态来源分类）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagSuggestionKind {
    Pom,
    RefreshFetch,
    Builtin,
    Configured,
}

/// 是否需要 POM Tag 建议（转调 `prtools_gitops::tags::uses_pom_tag_suggestion`）。
pub fn uses_pom_tag_suggestion(workflow_files: &[String], branch: &str) -> bool {
    prtools_gitops::tags::uses_pom_tag_suggestion(workflow_files, branch)
}

/// 是否允许创建 Tag（转调 `prtools_gitops::tags::allows_tag_creation`）。
pub fn allows_tag_creation(workflow_files: &[String], branch: &str) -> bool {
    prtools_gitops::tags::allows_tag_creation(workflow_files, branch)
}

/// 大小写不敏感的 glob 匹配（Python `fnmatch.fnmatchcase` 近似）。
///
/// 受控偏离：仅支持 `*`（任意序列）与 `?`（任意单字符）；不实现 `[seq]`
/// 字符类，`[`/`]` 按字面匹配。双方均以 `to_lowercase()` 归一化（近似
/// Python `casefold()`）。
pub fn fnmatch_casefold(name: &str, pattern: &str) -> bool {
    let name: Vec<char> = name.to_lowercase().chars().collect();
    let pattern: Vec<char> = pattern.to_lowercase().chars().collect();
    let mut ni = 0usize;
    let mut pi = 0usize;
    let mut star_pi: Option<usize> = None;
    let mut star_ni = 0usize;
    while ni < name.len() {
        if pi < pattern.len() && (pattern[pi] == '?' || pattern[pi] == name[ni]) {
            ni += 1;
            pi += 1;
        } else if pi < pattern.len() && pattern[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ni = ni;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ni += 1;
            ni = star_ni;
        } else {
            return false;
        }
    }
    while pi < pattern.len() && pattern[pi] == '*' {
        pi += 1;
    }
    pi == pattern.len()
}

/// 分支过滤匹配（逐行移植 `desktop_gui.py:2382-2389`）。
///
/// Python 原函数仅 `casefold()` name，query 由调用方预先 `strip().casefold()`；
/// 此处对 query 额外做 `trim().to_lowercase()` 以便独立调用，语义一致。
pub fn matches_branch_filter(name: &str, query: &str) -> bool {
    let mut name = name.to_lowercase();
    let query = query.trim().to_lowercase();
    if query.starts_with("origin/") {
        name = format!("origin/{name}");
    }
    if query.contains('*') || query.contains('?') {
        fnmatch_casefold(&name, &query)
    } else {
        name.contains(&query)
    }
}

/// `_tag_time_key`（desktop_gui.py:2165-2166）：
/// 按创建时间倒序、名称大小写不敏感、原名升序。
pub fn tag_time_key(tag: &Value) -> (i64, String, String) {
    let created = tag
        .get("created_epoch")
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
        .unwrap_or(0);
    let name = tag.get("name").and_then(Value::as_str).unwrap_or("");
    (-created, name.to_lowercase(), name.to_string())
}

impl AppState {
    /// `_begin_ref_sync`（desktop_gui.py:1055-1072）。
    pub fn begin_ref_sync(&mut self, combined: bool) {
        self.branch_fetch_deferred = false;
        self.online_tag_available = false;
        self.remote_fresh = false;
        self.tags_fresh = false;
        self.tag_load_pending = false;
        self.tag_sync_blocked = false;
        self.tag_preview_failed = false;
        self.tag_operation_notice.clear();
        self.clear_tag_workflow_link();
        self.invalidate_tag_associations();
        self.invalidate_selection();
        // desktop_gui.py:1066-1070 `_begin_ref_sync`：combined 标记过期，
        // 非 combined 仅重置 Workflow 视图（保留筛选）。
        if combined {
            self.mark_workflow_stale();
        } else {
            self.reset_workflow_view(true);
        }
        self.tag_freshness_notice =
            "正在刷新；已显示数据可能过期 / Refreshing; displayed data may be stale".to_string();
        self.render_branch_tags(true);
    }

    /// `refresh_tags`（desktop_gui.py:1125-1138）。
    pub(crate) fn can_refresh_tags(&self) -> bool {
        self.repo_info.is_some() && (!self.busy || self.association_worker) && !self.pending_ref_refresh
    }

    pub fn refresh_tags(&mut self) -> Option<Job> {
        if !self.can_refresh_tags() {
            return None;
        }
        self.initial_fetch_pending = false;
        self.begin_ref_sync(true);
        if self.busy {
            self.pending_ref_refresh = true;
            return None;
        }
        self.busy = true;
        self.read_only_worker = true;
        self.association_worker = false;
        self.status = "刷新远程分支和 Tags… / Refreshing remote branches and tags…".to_string();
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: true,
            kind: JobKind::RefreshTags,
        })
    }

    /// `_queue_branch_tag_load`（desktop_gui.py:1290-1296）：只置 pending，
    /// 由 [`AppState::drain_pending_jobs`] 启动任务。
    pub fn queue_branch_tag_load(&mut self) {
        if self.repo_info.is_none()
            || !self.remote_fresh
            || self.tags_fresh
            || self.tag_sync_blocked
        {
            return;
        }
        self.tag_load_pending = true;
    }

    /// `load_branch_tags`（desktop_gui.py:1173-1220）。
    pub fn load_branch_tags(&mut self, update_status: bool, after_load: bool) -> Option<Job> {
        if after_load {
            self.tag_workflow_after_load = true;
        }
        if self.repo_info.is_none() {
            self.status = "先连接本地仓库 / Connect a local repository first".to_string();
            self.finish_branch_tag_load();
            return None;
        }
        if self.tags_fresh || self.tag_sync_blocked {
            self.tag_load_pending = false;
            self.finish_branch_tag_load();
            return None;
        }
        if !self.remote_fresh {
            self.finish_branch_tag_load();
            return None;
        }
        if self.busy {
            // 排队中的刷新会在完成后消费 continuation。
            self.tag_load_pending = true;
            return None;
        }
        self.tag_load_pending = false;
        self.invalidate_tag_associations();
        self.tag_freshness_notice = "正在同步 Tags / Synchronizing tags".to_string();
        self.render_branch_tags(true);
        self.busy = true;
        self.read_only_worker = true;
        self.association_worker = false;
        if update_status {
            self.status = "同步远程 Tags… / Synchronizing remote tags…".to_string();
        }
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: true,
            kind: JobKind::LoadBranchTags,
        })
    }

    /// `load_branch_tags.finish`（desktop_gui.py:1175-1187）。
    ///
    /// 返回待执行的 workflow 查找任务（Python 经事件循环接管；Rust 必须
    /// 把 Job 交回执行器，否则任务丢失）。
    pub(crate) fn finish_branch_tag_load(&mut self) -> Option<Job> {
        if self.tag_workflow_after_load {
            self.tag_workflow_after_load = false;
            // 对齐 `_queue_tag_workflow_lookup`：先置 pending 再启动。
            self.tag_workflow_lookup_pending = true;
            return self.maybe_start_tag_workflow_lookup();
        }
        None
    }

    /// `_branch_tags_failed`（desktop_gui.py:1221-1231）。
    pub fn branch_tags_failed(&mut self, error: &ClientError) {
        if matches!(
            error.code.as_str(),
            "fetch_required" | "branch_unverified" | "repository_changed"
        ) {
            self.local_refs_changed();
        }
        self.tags_fresh = false;
        self.tag_load_pending = false;
        self.tag_sync_blocked = true;
        // desktop_gui.py:1227 `_branch_tags_failed` → `_mark_workflow_stale()`。
        self.mark_workflow_stale();
        self.tag_freshness_notice =
            "Tag 加载失败；数据过期，请刷新重试 / Tag loading failed; stale data. Press Refresh to retry."
                .to_string();
        self.render_branch_tags(true);
        self.status = error.message.clone();
    }

    /// `_branch_tags_loaded`（desktop_gui.py:1239-1267）。
    pub fn branch_tags_loaded(&mut self, result: &Value, schedule_history: bool) {
        if !is_valid_tag_view(result) {
            self.branch_tags_failed(&ClientError::new(
                "tag_list_invalid",
                "Invalid tag list returned by backend.",
            ));
            return;
        }
        self.apply_preview_branch_gate(result);
        self.cancel_tag_history();
        self.tag_preview_failed = false;
        self.tag_snapshot_generation += 1;
        let snapshot = result.get("snapshot").cloned();
        if snapshot != self.tag_snapshot {
            self.tag_history.clear();
        }
        self.tag_snapshot = snapshot;
        self.tag_cache_state = result
            .get("cache_state")
            .and_then(Value::as_str)
            .unwrap_or("unavailable")
            .to_string();
        self.tag_limited = result.get("limited").map(python_truthy).unwrap_or(false);
        self.tags_fresh =
            result.get("tags_fresh").map(python_truthy).unwrap_or(false) && self.remote_fresh;
        if self.tags_fresh {
            self.tag_freshness_notice.clear();
        }
        // desktop_gui.py:1256-1257 `_branch_tags_loaded`：结果显式携带
        // workflow_stale 时标记过期。
        if result.get("workflow_stale").map(python_truthy).unwrap_or(false) {
            self.mark_workflow_stale();
        }
        self.branch_tag_data = result
            .get("branches")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut tags = result
            .get("tags")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        tags.sort_by_key(tag_time_key);
        self.tag_names = tags;
        self.tag_exact_by_sha.clear();
        for tag in &self.tag_names {
            if let Some(sha) = tag.get("sha").and_then(Value::as_str) {
                if !sha.is_empty() {
                    self.tag_exact_by_sha
                        .entry(sha.to_lowercase())
                        .or_default()
                        .push(tag.clone());
                }
            }
        }
        self.render_branch_tags(false);
        if schedule_history {
            self.schedule_tag_history(true, true);
        }
    }

    /// `_matching_tags`（desktop_gui.py:2168-2170）。
    pub fn matching_tags(&self) -> Vec<Value> {
        let query = self.tag_search.trim().to_lowercase();
        self.tag_names
            .iter()
            .filter(|tag| {
                tag.get("name")
                    .and_then(Value::as_str)
                    .map(|name| name.to_lowercase().contains(&query))
                    .unwrap_or(false)
            })
            .cloned()
            .collect()
    }

    /// `_cancel_tag_history`（desktop_gui.py:2180-2189）。
    pub fn cancel_tag_history(&mut self) {
        self.reachable_pending.clear();
        self.reachable_by_tip.clear();
        self.tag_history_scope += 1;
        self.pending_tag_history = None;
        self.pending_tag_preview = None;
        self.tag_preview_checking = false;
        self.tag_preview_inflight = None;
        self.tag_history_inflight = None;
    }

    /// `_leave_tag_details`（desktop_gui.py:2191-2194）。
    pub fn leave_tag_details(&mut self) {
        self.pending_tag_branch = None;
        self.verifying_tag_branch = None;
        self.cancel_tag_history();
    }

    /// `_invalidate_tag_associations`（desktop_gui.py:2196-2199）。
    pub fn invalidate_tag_associations(&mut self) {
        self.cancel_tag_history();
        self.tag_snapshot_generation += 1;
        self.tag_snapshot = None;
    }

    /// `_tag_workflow_files`（desktop_gui.py:883-884）：以 `repo_info` 为准。
    fn tag_workflow_files(&self) -> Vec<String> {
        match &self.repo_info {
            Some(info) => info.workflow_files.clone(),
            None => self.workflow_files.clone(),
        }
    }

    fn current_tag_scope(&self) -> TagScope {
        TagScope {
            connection_generation: self.connection_generation,
            snapshot_generation: self.tag_snapshot_generation,
            history_scope: self.tag_history_scope,
        }
    }

    /// `_tag_history_current`（desktop_gui.py:2319-2321）。
    pub(crate) fn tag_history_current(&self, scope: TagScope) -> bool {
        self.selected_page == Page::Tags && scope == self.current_tag_scope()
    }

    /// `_queue_tag_preview`（desktop_gui.py:2201-2215）。
    ///
    /// 受控偏离：无 250ms 定时器；`debounce` 忽略，直接置 pending 由 drain 消费。
    pub fn queue_tag_preview(&mut self, _debounce: bool, recover: bool) {
        self.cancel_tag_history();
        if self.repo_info.is_none()
            || self.selected_page != Page::Tags
            || self.initial_fetch_pending
            || self.online_tag_available
        {
            return;
        }
        let scope = self.current_tag_scope();
        self.tag_preview_checking = true;
        self.pending_tag_preview = Some(TagScheduled::Preview { scope, recover });
    }

    /// `_load_tag_preview`（desktop_gui.py:2217-2246）。
    pub fn load_tag_preview(&mut self) -> Option<Job> {
        if self.busy {
            return None;
        }
        let Some(TagScheduled::Preview { scope, recover }) = self.pending_tag_preview.take() else {
            return None;
        };
        if !self.tag_history_current(scope) {
            return None;
        }
        self.tag_preview_inflight = Some(scope);
        self.tag_preview_inflight_recover = recover;
        self.busy = true;
        self.read_only_worker = true;
        self.association_worker = true;
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: false,
            kind: JobKind::TagPreview,
        })
    }

    /// `_load_tag_preview.failed`（desktop_gui.py:2225-2230）。
    pub(crate) fn mark_tag_preview_failed(&mut self) {
        self.tag_preview_checking = false;
        self.tag_preview_failed = true;
        self.tags_fresh = false;
        self.tag_sync_blocked = true;
        self.render_branch_tags(true);
    }

    /// `_apply_preview_branch_gate`（desktop_gui.py:2248-2252）。
    pub fn apply_preview_branch_gate(&mut self, result: &Value) {
        if matches!(result.get("branches_fresh"), Some(Value::Bool(false))) {
            self.invalidate_preview_branch_gate();
        }
    }

    /// `_invalidate_preview_branch_gate`（desktop_gui.py:2254-2258）。
    pub fn invalidate_preview_branch_gate(&mut self) {
        if self.remote_fresh {
            self.remote_fresh = false;
            self.invalidate_selection();
        }
    }

    fn preview_observed_branches(&self, result: &Value) -> HashMap<String, Value> {
        let mut observed = HashMap::new();
        if let Some(branches) = result.get("branches").and_then(Value::as_array) {
            for branch in branches {
                if let Some(name) = branch.get("name").and_then(Value::as_str) {
                    observed.insert(
                        name.to_string(),
                        branch.get("sha").cloned().unwrap_or(Value::Null),
                    );
                }
            }
        }
        observed
    }

    fn preview_branches_differ(&self, observed: &HashMap<String, Value>, limited: bool) -> bool {
        for (name, sha) in observed {
            let expected = self.remote_branch_shas.get(name).map(String::as_str);
            let got = sha.as_str();
            if expected != got {
                return true;
            }
        }
        if !limited {
            if observed.len() != self.remote_branch_shas.len() {
                return true;
            }
            for (name, expected) in &self.remote_branch_shas {
                match observed.get(name).and_then(Value::as_str) {
                    Some(got) if got == expected => {}
                    _ => return true,
                }
            }
        }
        false
    }

    /// `_observe_preview_branches`（desktop_gui.py:2260-2267）。
    pub fn observe_preview_branches(&mut self, result: &Value) -> HashMap<String, Value> {
        let observed = self.preview_observed_branches(result);
        let no_signal = matches!(result.get("branches_fresh"), None | Some(Value::Null));
        let limited = result.get("limited").map(python_truthy).unwrap_or(false);
        if self.remote_fresh && no_signal && self.preview_branches_differ(&observed, limited) {
            self.invalidate_preview_branch_gate();
        }
        observed
    }

    /// `_preview_has_historical_branches`（desktop_gui.py:2269-2278）。
    pub fn preview_has_historical_branches(&self, result: &Value) -> bool {
        let partial = result.get("cache_state").and_then(Value::as_str) == Some("partial");
        let tags_fresh = result.get("tags_fresh").map(python_truthy).unwrap_or(false);
        if !(self.remote_fresh
            && matches!(result.get("branches_fresh"), Some(Value::Bool(true)))
            && partial
            && !tags_fresh)
        {
            return false;
        }
        let observed = self.preview_observed_branches(result);
        let limited = result.get("limited").map(python_truthy).unwrap_or(false);
        self.preview_branches_differ(&observed, limited)
    }

    /// `_schedule_tag_history`（desktop_gui.py:2297-2317）。
    ///
    /// 受控偏离：忽略 250ms/`after_idle` 定时器，直接置 pending。
    pub fn schedule_tag_history(&mut self, recover: bool, _debounce: bool) {
        let has_snapshot = self
            .tag_snapshot
            .as_ref()
            .map(python_truthy)
            .unwrap_or(false);
        if !has_snapshot
            || self.selected_page != Page::Tags
            || self.tag_preview_checking
            || self.tag_preview_failed
            || self.pending_tag_history.is_some()
        {
            return;
        }
        let query = self.tag_search.trim().to_string();
        if query.is_empty() && !self.tag_show_related {
            return;
        }
        let mut targets: Vec<String> = Vec::new();
        for tag in self.matching_tags() {
            if let Some(sha) = tag.get("sha").and_then(Value::as_str) {
                if !sha.is_empty() {
                    let folded = sha.to_lowercase();
                    if !targets.contains(&folded) {
                        targets.push(folded);
                    }
                }
            }
        }
        if !targets
            .iter()
            .any(|sha| !self.tag_history.contains_key(sha))
        {
            return;
        }
        let scope = self.current_tag_scope();
        self.pending_tag_history = Some(TagScheduled::History {
            scope,
            targets,
            next_index: 0,
            recover,
        });
    }

    /// `_load_next_tag_history`（desktop_gui.py:2323-2373）。
    pub fn load_next_tag_history(&mut self) -> Option<Job> {
        if self.busy {
            return None;
        }
        let Some(TagScheduled::History {
            scope,
            targets,
            next_index,
            recover,
        }) = self.pending_tag_history.clone()
        else {
            return None;
        };
        if !self.tag_history_current(scope) {
            self.pending_tag_history = None;
            return None;
        }
        let Some(sha) = targets
            .iter()
            .find(|sha| !self.tag_history.contains_key(*sha))
            .cloned()
        else {
            self.pending_tag_history = None;
            self.render_branch_tags(true);
            return None;
        };
        // 保持 pending 以便完成后继续下一个 sha。
        self.pending_tag_history = Some(TagScheduled::History {
            scope,
            targets,
            next_index,
            recover,
        });
        let snapshot = self.tag_snapshot.clone();
        self.tag_history_inflight = Some((scope, sha.clone(), snapshot.clone()));
        self.busy = true;
        self.read_only_worker = true;
        self.association_worker = true;
        self.render_branch_tags(true);
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: false,
            kind: JobKind::TagAssociations { sha, snapshot },
        })
    }

    /// `_load_next_tag_history.failed`（desktop_gui.py:2344-2360）。
    pub(crate) fn tag_association_failed(&mut self, sha: &str, error: &ClientError) {
        if error.code == "snapshot_changed" {
            let recover = match &self.pending_tag_history {
                Some(TagScheduled::History { recover, .. }) => *recover,
                _ => true,
            };
            self.pending_tag_history = None;
            self.local_refs_changed();
            self.tag_preview_failed = true;
            if recover {
                self.queue_tag_preview(false, false);
            }
            self.render_branch_tags(true);
        } else {
            self.tag_history.insert(
                sha.to_string(),
                json!({"status": "unavailable"}),
            );
            self.render_branch_tags(true);
        }
    }

    /// `_local_refs_changed`（desktop_gui.py:2345-2354）。
    pub fn local_refs_changed(&mut self) {
        self.remote_fresh = false;
        self.tags_fresh = false;
        self.tag_sync_blocked = true;
        self.invalidate_selection();
        self.invalidate_tag_associations();
        self.tag_history.clear();
        // TODO G4：self._workflow_exact_override = {};
        self.tag_freshness_notice =
            "本地引用已变化；请刷新后再写入 / Local refs changed; refresh before writing".to_string();
        self.render_branch_tags(true);
    }

    /// `_revoke_tag_freshness`（desktop_gui.py:2375-2379）。
    pub fn revoke_tag_freshness(&mut self, notice: &str) {
        self.tags_fresh = false;
        self.invalidate_tag_associations();
        self.tag_freshness_notice = notice.to_string();
        self.render_branch_tags(true);
    }

    /// `_load_reachable_tags`（desktop_gui.py:2407-2454）。
    pub fn load_reachable_tags(&mut self) -> Option<Job> {
        if self.reachable_pending.is_empty()
            || self.selected_page != Page::Tags
            || self.tag_preview_checking
            || self.initial_fetch_pending
            || self.busy
            || !(self.tags_fresh || self.online_tag_available || self.tag_sync_blocked)
        {
            return None;
        }
        let sha = self
            .reachable_pending
            .iter()
            .find(|candidate| !self.reachable_inflight.contains(*candidate))
            .cloned()?;
        self.reachable_pending.retain(|candidate| candidate != &sha);
        self.reachable_inflight.insert(sha.clone());
        let scope = self.current_tag_scope();
        let query = self.tag_search.trim().to_string();
        // Python 在发起时捕获 `_tag_snapshot`（desktop_gui.py:2427），完成时
        // 与捕获值比较而非当前值。
        let snapshot = self.tag_snapshot.clone();
        self.reachable_job_inflight = Some((scope, sha.clone(), snapshot));
        self.busy = true;
        self.read_only_worker = true;
        self.association_worker = true;
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: false,
            kind: JobKind::ReachableTags { sha, query },
        })
    }

    /// `_clear_tag_workflow_link`（desktop_gui.py:2916-2927）。
    pub fn clear_tag_workflow_link(&mut self) {
        self.tag_workflow_lookup_generation += 1;
        self.tag_workflow_lookup_context = None;
        self.tag_workflow_lookup_state = "idle".to_string();
        self.tag_workflow_lookup_pending = false;
        self.tag_workflow_after_load = false;
        self.tag_workflow_link_run_id = None;
        self.tag_workflow_link_run_number = None;
        self.tag_workflow_message.clear();
        self.tag_workflow_link_label.clear();
    }

    /// `_queue_tag_workflow_lookup`（desktop_gui.py:2951-2953）。
    pub fn queue_tag_workflow_lookup(&mut self) {
        self.tag_workflow_lookup_pending = true;
        let _ = self.maybe_start_tag_workflow_lookup();
    }

    /// `_maybe_start_tag_workflow_lookup`（desktop_gui.py:2955-2963）。
    pub fn maybe_start_tag_workflow_lookup(&mut self) -> Option<Job> {
        if !self.tag_workflow_lookup_pending || self.busy {
            return None;
        }
        let Some(context) = self.tag_workflow_lookup_context.clone() else {
            self.tag_workflow_lookup_pending = false;
            return None;
        };
        if !self.tag_workflow_context_current(&context) {
            self.tag_workflow_lookup_pending = false;
            return None;
        }
        self.tag_workflow_lookup_pending = false;
        self.start_tag_workflow_lookup(&context)
    }

    /// `_resume_tag_request`（desktop_gui.py:2668-2678）。
    pub fn resume_tag_request(&mut self) -> Option<Job> {
        if self.busy || self.tag_preview_checking {
            return None;
        }
        let branch = self.pending_tag_branch.take()?;
        if self.repo_info.is_none() || self.selected_page != Page::Tags {
            return None;
        }
        for index in 0..self.tag_rows.len() {
            let key = index.to_string();
            let Some(row) = self.tag_rows.get(&key) else {
                continue;
            };
            if !row.tag_action {
                continue;
            }
            let name = row.branch.get("name").and_then(Value::as_str).unwrap_or("");
            if name == branch {
                let branch_info = row.branch.clone();
                return self.confirm_create_tag(&branch_info);
            }
        }
        self.status =
            "分支已不在当前列表，请重新选择 / Branch no longer listed; select again".to_string();
        None
    }

    /// `_tag_branch_filter_changed`（desktop_gui.py:2153-2156）。
    pub fn tag_branch_filter_changed(&mut self) {
        self.tag_branch_default_active = false;
        self.queue_tag_preview(true, true);
        self.render_branch_tags(false);
    }

    /// `_tag_filter_changed`（desktop_gui.py:2158-2163）。
    ///
    /// 受控偏离：无 `_update_controls` 对应控件状态刷新。
    pub fn tag_filter_changed(&mut self) {
        self.tag_show_related = false;
        self.queue_tag_preview(true, true);
        self.render_branch_tags(false);
    }

    /// `_tag_related_changed`（desktop_gui.py:2172-2178）。
    pub fn tag_related_changed(&mut self) {
        if self.tag_show_related {
            self.tag_history.retain(|_, data| {
                data.get("status").and_then(Value::as_str) == Some("complete")
                    && !data.get("truncated").map(python_truthy).unwrap_or(false)
            });
        }
        self.queue_tag_preview(false, true);
        self.render_branch_tags(false);
    }

    /// 列表行创建 Tag 点击目标（`_tag_list_click` 的纯行查找部分，
    /// desktop_gui.py:2660-2666）。弹窗确认在切片 3c。
    pub fn tag_list_action_clicked(&mut self, row_index: &str) -> Option<String> {
        let row = self.tag_rows.get(row_index)?;
        if !row.tag_action {
            return None;
        }
        row.branch
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// `_render_branch_tags`（desktop_gui.py:2456-2658）。
    ///
    /// 受控偏离：无 canvas 几何/滚动/条目句柄（`preserve_scroll` 忽略）；
    /// 无 `_tag_history_after_id` 定时器（`history_pending` 仅看
    /// `pending_tag_history`）；`matching_targets` 按首次出现有序去重替代
    /// Python 无序 set，语义等价且输出更稳定。
    pub fn render_branch_tags(&mut self, _preserve_scroll: bool) {
        self.tag_rows.clear();
        let branch_query = self.tag_branch_search.trim().to_lowercase();
        let tag_query = self.tag_search.trim().to_lowercase();
        let effective_branch_query: &str =
            if !tag_query.is_empty() && self.tag_branch_default_active {
                ""
            } else {
                branch_query.as_str()
            };
        let matches = self.matching_tags();
        if !tag_query.is_empty() {
            self.tag_candidates = matches
                .iter()
                .filter_map(|tag| tag.get("name").and_then(Value::as_str).map(str::to_string))
                .collect();
        } else {
            self.tag_candidates.clear();
        }
        let mut matching_targets: Vec<String> = Vec::new();
        for tag in &matches {
            if let Some(sha) = tag.get("sha").and_then(Value::as_str) {
                if !sha.is_empty() {
                    let folded = sha.to_lowercase();
                    if !matching_targets.contains(&folded) {
                        matching_targets.push(folded);
                    }
                }
            }
        }
        let use_history = !tag_query.is_empty() || self.tag_show_related;
        let history_pending = use_history
            && !self.tag_preview_checking
            && self.pending_tag_history.is_some();
        let tag_history = self.tag_history.clone();
        let tag_exact_by_sha = self.tag_exact_by_sha.clone();
        let reachable_by_tip = self.reachable_by_tip.clone();
        let branch_tag_data = self.branch_tag_data.clone();
        let workflow_files = self.tag_workflow_files();
        let mut related_by_branch: HashMap<String, Vec<Value>> = HashMap::new();
        if use_history {
            for sha in &matching_targets {
                let known = tag_history.get(sha);
                let tags: Vec<Value> = tag_exact_by_sha
                    .get(sha)
                    .map(|list| {
                        list.iter()
                            .filter(|tag| {
                                tag_name_matches(tag, &tag_query)
                            })
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                let exact_names: HashSet<String> = known
                    .and_then(|known| known.get("exact"))
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                if let Some(related_items) = known
                    .and_then(|known| known.get("related"))
                    .and_then(Value::as_array)
                {
                    for name_value in related_items {
                        if let Some(name) = name_value.as_str() {
                            if !exact_names.contains(name) {
                                related_by_branch
                                    .entry(name.to_string())
                                    .or_default()
                                    .extend(tags.iter().cloned());
                            }
                        }
                    }
                }
            }
        }
        type Entry = (Value, Vec<Value>, bool, i64);
        let mut exact: Vec<Entry> = Vec::new();
        let mut related: Vec<Entry> = Vec::new();
        let mut pending: Vec<String> = Vec::new();
        let mut skipped: usize = 0;
        let check_tips = (self.tags_fresh || self.online_tag_available || self.tag_sync_blocked)
            && !self.tag_preview_failed
            && (!use_history || self.online_tag_available);
        for branch in &branch_tag_data {
            let name = branch.get("name").and_then(Value::as_str).unwrap_or("");
            if !effective_branch_query.is_empty()
                && !matches_branch_filter(name, effective_branch_query)
            {
                continue;
            }
            let branch_sha = branch
                .get("sha")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_lowercase();
            let tip_tags: Vec<Value> = tag_exact_by_sha
                .get(&branch_sha)
                .map(|list| {
                    list.iter()
                        .filter(|tag| tag_name_matches(tag, &tag_query))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            let mut tags = tip_tags.clone();
            if let Some(related_items) = related_by_branch.get(name) {
                tags.extend(related_items.iter().cloned());
            }
            tags.sort_by_key(tag_time_key);
            let special_branch = (name == "env-d1" || POM_TAG_BRANCHES.contains(&name))
                && allows_tag_creation(&workflow_files, name);
            let reachable_raw = reachable_by_tip.get(&branch_sha);
            if check_tips
                && !branch_sha.is_empty()
                && reachable_raw.is_none()
                && (!effective_branch_query.is_empty()
                    || special_branch
                    || (self.online_tag_available
                        && matches_branch_filter(name, &branch_query)))
            {
                let mut counted: HashSet<String> = pending.iter().cloned().collect();
                counted.extend(reachable_by_tip.keys().cloned());
                counted.extend(self.reachable_inflight.iter().cloned());
                if counted.len() < self.reachable_tag_limit {
                    if !pending.contains(&branch_sha) {
                        pending.push(branch_sha.clone());
                    }
                } else {
                    skipped += 1;
                }
            }
            let reachable_has_names = reachable_raw
                .and_then(|result| result.get("names"))
                .map(python_truthy)
                .unwrap_or(false);
            if tags.is_empty()
                && !reachable_has_names
                && (!tag_query.is_empty()
                    || ((branch_query.is_empty() || self.tag_branch_default_active)
                        && !special_branch))
            {
                continue;
            }
            let mut shown_tags: Vec<Value> = tags.iter().take(5).cloned().collect();
            if !tag_query.is_empty()
                && !tip_tags.is_empty()
                && !tip_tags.iter().any(|tip| shown_tags.contains(tip))
            {
                if let Some(last) = shown_tags.last_mut() {
                    *last = tip_tags[0].clone();
                } else {
                    shown_tags.push(tip_tags[0].clone());
                }
            }
            let latest = tags.first().map(tag_created_epoch).unwrap_or(0);
            let entry: Entry = (branch.clone(), shown_tags, !tip_tags.is_empty(), -latest);
            if !tip_tags.is_empty() || tag_query.is_empty() {
                exact.push(entry);
            } else {
                related.push(entry);
            }
        }
        self.reachable_pending = pending.clone();
        exact.sort_by_key(entry_order_key);
        related.sort_by_key(entry_order_key);
        let mut visible: Vec<Entry> = Vec::with_capacity(exact.len() + related.len());
        visible.extend(exact.iter().cloned());
        visible.extend(related.iter().cloned());
        let snapshot_truthy = self
            .tag_snapshot
            .as_ref()
            .map(python_truthy)
            .unwrap_or(false);
        let mut rendered: usize = 0;
        for (branch, shown_tags, tip_match, _latest) in &visible {
            let name = branch.get("name").and_then(Value::as_str).unwrap_or("");
            let branch_sha = branch
                .get("sha")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_lowercase();
            let computing = history_pending
                && !branch_sha.is_empty()
                && matching_targets.contains(&branch_sha)
                && !tag_history.contains_key(&branch_sha);
            let tag_names_joined = shown_tags
                .iter()
                .filter_map(|tag| tag.get("name").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(", ");
            let reachable = reachable_by_tip
                .get(&branch_sha)
                .filter(|value| python_truthy(value));
            let reachable_names_truthy = reachable
                .and_then(|result| result.get("names"))
                .map(python_truthy)
                .unwrap_or(false);
            let reachable_has_error = reachable
                .and_then(|result| result.as_object())
                .map(|object| object.contains_key("error"))
                .unwrap_or(false);
            let history_covered = use_history
                && snapshot_truthy
                && !history_pending
                && !self.tag_limited
                && self.tag_cache_state == "readable"
                && matching_targets.iter().all(|sha| {
                    tag_history
                        .get(sha)
                        .map(|item| {
                            item.get("status").and_then(Value::as_str) == Some("complete")
                                && !item.get("truncated").map(python_truthy).unwrap_or(false)
                        })
                        .unwrap_or(false)
                });
            let tag_names: String = if computing {
                TAG_COMPUTING.to_string()
            } else if reachable_names_truthy {
                let mut names = reachable
                    .and_then(|result| result.get("names"))
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                if reachable
                    .and_then(|result| result.get("local"))
                    .map(python_truthy)
                    .unwrap_or(false)
                {
                    names.push_str("（本地缓存 / Local cache）");
                }
                if reachable
                    .and_then(|result| result.get("shallow"))
                    .map(python_truthy)
                    .unwrap_or(false)
                {
                    names.push_str("（浅克隆 / Shallow history）");
                }
                names
            } else if reachable_has_error {
                let error_text = reachable
                    .and_then(|result| result.get("error"))
                    .map(json_scalar_display)
                    .unwrap_or_else(|| "None".to_string());
                let base = if tag_names_joined.is_empty() {
                    "历史查询失败 / History unavailable".to_string()
                } else {
                    tag_names_joined.clone()
                };
                format!("{base}: {error_text}")
            } else if !tag_names_joined.is_empty() {
                tag_names_joined.clone()
            } else if pending.contains(&branch_sha) {
                TAG_COMPUTING.to_string()
            } else if reachable
                .and_then(|result| result.get("shallow"))
                .map(python_truthy)
                .unwrap_or(false)
            {
                "浅克隆历史中未找到 / No match in shallow history".to_string()
            } else if let Some(result) = reachable {
                let local = result
                    .get("local")
                    .map(python_truthy)
                    .unwrap_or(false);
                if local {
                    "本地未找到可达 Tag / No local reachable tags".to_string()
                } else {
                    "无可达 Tag / No reachable tags".to_string()
                }
            } else if self.tag_preview_checking {
                "正在复核本地缓存 / Checking local cache".to_string()
            } else if self.tag_preview_failed {
                "本地复核失败，请刷新 / Cache check failed; refresh".to_string()
            } else if history_covered {
                "无可达 Tag / No reachable tags".to_string()
            } else if skipped > 0 {
                "分支过多，未查询 / Too many branches; not checked".to_string()
            } else {
                "— 未知是否有可达 Tag / Reachable tags unknown —".to_string()
            };
            let relation = if !tag_query.is_empty() && *tip_match {
                "分支头匹配 / Fetched tip match"
            } else if !tag_query.is_empty() {
                "关联分支 / Reachable branch"
            } else {
                ""
            };
            let tag_action = allows_tag_creation(&workflow_files, name);
            self.tag_rows.insert(
                rendered.to_string(),
                TagRow {
                    branch: branch.clone(),
                    tags: tag_names,
                    relation: relation.to_string(),
                    tag_action,
                },
            );
            rendered += 1;
        }
        let coverage_limited = self.tag_limited
            || matches!(self.tag_cache_state.as_str(), "partial" | "unavailable")
            || matches
                .iter()
                .any(|tag| !tag.get("sha").map(python_truthy).unwrap_or(false));
        let outcomes: Vec<Option<Value>> = if use_history {
            matching_targets
                .iter()
                .map(|sha| tag_history.get(sha).cloned())
                .collect()
        } else {
            Vec::new()
        };
        let missing = !matching_targets.is_empty()
            && (!use_history || outcomes.iter().any(|item| item.is_none()));
        let incomplete = coverage_limited
            || outcomes.iter().any(|item| {
                item.as_ref()
                    .map(|value| {
                        python_truthy(value)
                            && (value.get("status").and_then(Value::as_str) != Some("complete")
                                || value
                                    .get("truncated")
                                    .map(python_truthy)
                                    .unwrap_or(false))
                    })
                    .unwrap_or(false)
            });
        let coverage = if self.tag_preview_checking {
            "正在复核；仅显示上次观察 / Checking local refs; last observed view"
        } else if self.tag_preview_failed {
            "本地复核不可用；仅显示上次观察 / Local revalidation unavailable; last observed view"
        } else if self.pending_tag_history.is_some() || !pending.is_empty() {
            "正在查询可达历史 / Looking up reachable history"
        } else if reachable_by_tip.values().any(|result| {
            result
                .as_object()
                .map(|object| object.contains_key("error"))
                .unwrap_or(false)
        }) {
            "部分分支历史查询失败 / Some branch history checks failed"
        } else if skipped > 0 {
            "部分分支未查询，请缩小筛选范围 / Some branches not checked; narrow the filter"
        } else if !reachable_by_tip.is_empty() {
            "按分支查询可达历史 / Reachability checked per branch"
        } else if incomplete {
            "关联部分不可用或受限 / Associations partial, unavailable or limited"
        } else if missing || !snapshot_truthy {
            "仅精确匹配，历史未覆盖 / Exact only; history not covered"
        } else {
            "已覆盖当前范围 / Current scope covered"
        };
        let mut checked: HashSet<String> = reachable_by_tip.keys().cloned().collect();
        checked.extend(pending.iter().cloned());
        if !self.tag_preview_checking
            && !self.tag_preview_failed
            && !missing
            && !incomplete
            && snapshot_truthy
            && skipped == 0
        {
            for index in 0..rendered {
                let key = index.to_string();
                if let Some(row) = self.tag_rows.get_mut(&key) {
                    let branch_sha = row
                        .branch
                        .get("sha")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_lowercase();
                    if branch_sha.is_empty() || checked.contains(&branch_sha) {
                        continue;
                    }
                    if row.tags.starts_with("— 未知") {
                        row.tags = "— 无 Tag / no tags —".to_string();
                    }
                }
            }
        }
        let cache_notice = match self.tag_cache_state.as_str() {
            "missing" => Some("无本地 Tag 缓存 / No local Tag cache"),
            "unavailable" => Some("本地 Tag 缓存不可用 / Local Tag cache unavailable"),
            "partial" => Some("仅部分本地 Tag 缓存可用 / Partial local Tag cache"),
            _ => None,
        };
        let freshness = if self.tag_preview_checking || self.tag_preview_failed {
            "缓存预览 / Cached preview".to_string()
        } else if !self.tag_freshness_notice.is_empty() {
            self.tag_freshness_notice.clone()
        } else if self.tags_fresh {
            "Tags 已同步 / Tags synchronized".to_string()
        } else {
            "本地缓存，未同步 / Local cache, not synchronized".to_string()
        };
        let counts = if !tag_query.is_empty() {
            let mut text = format!(
                "已知 Tag 候选 / Known tag candidates: {} · 已知分支头匹配 / Known tip matches: {}",
                matches.len(),
                exact.len()
            );
            if !related.is_empty()
                || !(missing || incomplete || self.tag_preview_checking || self.tag_preview_failed)
            {
                text.push_str(&format!(
                    " · 已知其他可达 / Known other reachable: {}",
                    related.len()
                ));
            }
            text
        } else {
            format!(
                "显示分支 / Branches shown: {} · 每行最多 / Up to 5 Tags per row",
                rendered
            )
        };
        let workflow_notice = if self.repo_info.is_some() && workflow_files.len() != 1 {
            "未找到唯一支持的 Workflow；已隐藏创建入口 / No unique supported workflow; Tag creation hidden"
        } else {
            ""
        };
        let mut parts: Vec<String> = Vec::new();
        if !self.tag_operation_notice.is_empty() {
            parts.push(self.tag_operation_notice.clone());
        }
        parts.push(freshness);
        if let Some(notice) = cache_notice {
            parts.push(notice.to_string());
        }
        parts.push(coverage.to_string());
        parts.push(counts);
        if !workflow_notice.is_empty() {
            parts.push(workflow_notice.to_string());
        }
        parts.push("关联不代表创建来源 / Associations do not prove tag origin".to_string());
        self.tag_result = parts.join(" · ");
    }

    /// `_tag_workflow_context_current`（desktop_gui.py:2905-2914）。
    ///
    /// 受控偏离：Python 用对象身份（`is`）；此处用 token + repository 等价判断。
    pub fn tag_workflow_context_current(&self, context: &TagWorkflowContext) -> bool {
        context.token == self.tag_workflow_lookup_generation
            && context.connection_generation == self.connection_generation
            && !context.repository.is_empty()
            && self
                .repo_info
                .as_ref()
                .map(|info| info.repository == context.repository)
                .unwrap_or(false)
    }

    /// `_render_tag_workflow_link_surface`（desktop_gui.py:2929-2949）。
    ///
    /// hint/retry 由 UI 从 `tag_workflow_message` 与 state 派生；这里只维护
    /// 链接文案（对应 `tag_workflow_link.configure(text=...)`）。
    pub fn render_tag_workflow_link_surface(&mut self) {
        let state = self.tag_workflow_lookup_state.as_str();
        if state == "idle" || state == "waiting_for_tags" {
            self.tag_workflow_link_label.clear();
            return;
        }
        if state == "found" && self.tag_workflow_link_run_id.is_some() {
            let number = self.tag_workflow_link_run_number.unwrap_or(0);
            // Python `TAG_WORKFLOW_LINK_TEXT.format(number=...)`：`#` 保留。
            self.tag_workflow_link_label =
                TAG_WORKFLOW_LINK_TEXT.replace("{number}", &number.to_string());
            return;
        }
        self.tag_workflow_link_label.clear();
    }

    /// `_start_tag_workflow_lookup`（desktop_gui.py:2965-3002）。
    pub fn start_tag_workflow_lookup(&mut self, context: &TagWorkflowContext) -> Option<Job> {
        if !self.tag_workflow_context_current(context) {
            return None;
        }
        if self.busy {
            self.tag_workflow_lookup_pending = true;
            return None;
        }
        let mut workflow_name = self.workflow_name.trim().to_string();
        if workflow_name.is_empty() {
            let files = self.tag_workflow_files();
            if files.len() != 1 {
                let error = ClientError::new("workflow_unavailable", "No unique supported workflow.");
                self.tag_workflow_lookup_failed(&error);
                return None;
            }
            workflow_name = files[0].clone();
        }
        let mut context = context.clone();
        context.workflow_name = workflow_name.clone();
        // TODO G4：workflow_stale_snapshot / workflow_has_more_snapshot 暂无字段。
        context.workflow_stale_snapshot = false;
        context.workflow_has_more_snapshot = false;
        self.tag_workflow_lookup_context = Some(context);
        self.tag_workflow_lookup_state = "pending".to_string();
        self.tag_workflow_message = TAG_WORKFLOW_LOOKUP_PENDING.to_string();
        self.render_tag_workflow_link_surface();
        self.busy = true;
        self.read_only_worker = true;
        self.association_worker = true;
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: false,
            kind: JobKind::TagWorkflowLookup { workflow_name },
        })
    }

    /// `_tag_workflow_lookup_loaded`（desktop_gui.py:3004-3044）。
    pub fn tag_workflow_lookup_loaded(&mut self, result: &Value) {
        let Some(context) = self.tag_workflow_lookup_context.clone() else {
            return;
        };
        if !self.tag_workflow_context_current(&context) {
            return;
        }
        let invalid = |message: &str| ClientError::new("workflow_invalid", message);
        let Some(runs) = result.get("runs").and_then(Value::as_array) else {
            let error = invalid("Invalid workflow data returned by backend.");
            self.tag_workflow_lookup_failed(&error);
            return;
        };
        let mut matched: Option<(i64, i64)> = None;
        for row in runs {
            let Some(row) = row.as_object() else {
                continue;
            };
            let Some(reference) = row.get("ref").and_then(Value::as_str) else {
                continue;
            };
            if reference != context.tag {
                continue;
            }
            let Some(sha) = row.get("sha").and_then(Value::as_str) else {
                let error = invalid("Invalid workflow run data returned by backend.");
                self.tag_workflow_lookup_failed(&error);
                return;
            };
            if sha.is_empty() || sha.to_lowercase() != context.sha {
                if sha.is_empty() {
                    let error = invalid("Invalid workflow run data returned by backend.");
                    self.tag_workflow_lookup_failed(&error);
                    return;
                }
                continue;
            }
            let run_id = row.get("id").and_then(Value::as_i64);
            let run_number = row.get("run_number").and_then(Value::as_i64);
            match (run_id, run_number) {
                (Some(id), Some(number)) if id > 0 && number > 0 => {
                    matched = Some((id, number));
                }
                _ => {
                    let error = invalid("Invalid workflow run data returned by backend.");
                    self.tag_workflow_lookup_failed(&error);
                    return;
                }
            }
            break;
        }
        match matched {
            Some((id, number)) => {
                self.tag_workflow_link_run_id = Some(id);
                self.tag_workflow_link_run_number = Some(number);
                self.tag_workflow_lookup_state = "found".to_string();
                self.tag_workflow_message.clear();
            }
            None => {
                self.tag_workflow_lookup_state = "not_found".to_string();
                self.tag_workflow_message = TAG_WORKFLOW_NOT_FOUND.to_string();
            }
        }
        // TODO G4：restore_workflow_view_snapshot（无 workflow stale/has_more 字段）。
        self.render_tag_workflow_link_surface();
    }

    /// `_tag_workflow_lookup_failed`（desktop_gui.py:3046-3057）。
    pub fn tag_workflow_lookup_failed(&mut self, error: &ClientError) {
        self.tag_workflow_lookup_state = "failed".to_string();
        self.tag_workflow_link_run_id = None;
        self.tag_workflow_link_run_number = None;
        self.tag_workflow_message = if error.code == "workflow_stale" {
            TAG_WORKFLOW_LOOKUP_STALE.to_string()
        } else {
            TAG_WORKFLOW_LOOKUP_FAILED.to_string()
        };
        // TODO G4：restore_workflow_view_snapshot（无 workflow stale/has_more 字段）。
        self.render_tag_workflow_link_surface();
    }

    /// `_retry_tag_workflow_lookup`（desktop_gui.py:3068-3074）。
    pub fn retry_tag_workflow_lookup(&mut self) -> Option<Job> {
        let context = self.tag_workflow_lookup_context.clone()?;
        if !matches!(
            self.tag_workflow_lookup_state.as_str(),
            "not_found" | "failed"
        ) || self.busy
        {
            return None;
        }
        self.start_tag_workflow_lookup(&context)
    }

    /// `confirm_create_tag`（desktop_gui.py:2680-2719）。
    pub fn confirm_create_tag(&mut self, branch_info: &Value) -> Option<Job> {
        if self.tag_dialog.is_some() {
            return None;
        }
        let branch = branch_info
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if let Some(verifying) = self.verifying_tag_branch.clone() {
            self.status =
                format!("正在核对 origin/{verifying} / Verifying branch on GitHub");
            return None;
        }
        if self.busy || self.tag_preview_checking {
            self.pending_tag_branch = Some(branch.clone());
            self.status = format!(
                "后台任务结束后将核对 origin/{branch}，无需重复点击 / Tag review queued"
            );
            return None;
        }
        self.pending_tag_branch = None;
        if self.online_tag_available && self.repo_info.is_some() && !branch.is_empty() {
            self.verifying_tag_branch = Some(branch.clone());
            self.busy = true;
            self.read_only_worker = false;
            self.association_worker = false;
            self.status =
                "正在核对 GitHub 分支和工作流… / Verifying GitHub branch and workflow…".to_string();
            return Some(Job {
                generation: self.connection_generation,
                refresh_activity: true,
                kind: JobKind::PrepareOnlineTag { branch },
            });
        }
        let target_sha = self.remote_branch_shas.get(&branch).cloned();
        if self.tag_preview_failed
            || self.repo_info.is_none()
            || !self.remote_fresh
            || !self.tags_fresh
            || branch.is_empty()
            || target_sha.is_none()
        {
            self.tag_result =
                "请先 Fetch 并选择有效远程分支 / Fetch and select a valid remote branch first"
                    .to_string();
            return None;
        }
        self.show_tag_dialog(&branch, &target_sha.unwrap(), false)
    }

    /// `_show_tag_dialog`（desktop_gui.py:2720-2866）。
    pub fn show_tag_dialog(
        &mut self,
        branch: &str,
        target_sha: &str,
        online: bool,
    ) -> Option<Job> {
        let workflow_files = self.tag_workflow_files();
        if !allows_tag_creation(&workflow_files, branch) {
            self.tag_result =
                "该分支没有唯一支持的 Workflow / No unique supported workflow for this branch"
                    .to_string();
            return None;
        }
        let pom_suggestion = uses_pom_tag_suggestion(&workflow_files, branch);
        let refresh_suggestion = branch == "env-d1" && !online;
        let configured_rule = self.tag_suggestion_branches.iter().any(|b| b == branch);
        let builtin_suggestion = workflow_files.len() == 1
            && workflow_files[0] == DEPLOY_WORKFLOW
            && !pom_suggestion
            && !configured_rule;
        let pending_suggestion =
            pom_suggestion || refresh_suggestion || builtin_suggestion || configured_rule;
        let suggestion_status = if pom_suggestion {
            "正在读取所选分支的 pom.xml… / Reading the selected branch's pom.xml…"
        } else if refresh_suggestion {
            "正在 Fetch 整个远端仓库的 Tag… / Fetching all origin tags…"
        } else {
            "正在读取整个远端仓库的 Tag… / Checking all origin tags…"
        };
        let repository = self
            .repo_info
            .as_ref()
            .map(|info| info.repository.clone())
            .unwrap_or_default();
        self.tag_dialog = Some(TagDialog {
            branch: branch.to_string(),
            repository,
            target_sha: target_sha.to_string(),
            online,
            input: String::new(),
            pending_suggestion,
            suggestion_status: suggestion_status.to_string(),
        });
        if !pending_suggestion {
            return None;
        }
        self.busy = true;
        self.read_only_worker = false;
        self.association_worker = false;
        self.status = suggestion_status.to_string();
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: true,
            kind: JobKind::SuggestTagName {
                branch: branch.to_string(),
            },
        })
    }

    /// `_show_tag_dialog.current_target`（desktop_gui.py:2750-2758）。
    ///
    /// 受控偏离：Python 捕获打开时的 connection generation；Rust 直接比较当前
    /// generation（弹窗期间断开即失效，语义等价）。
    fn tag_dialog_target_current(&self, dialog: &TagDialog) -> bool {
        if dialog.online {
            return self.online_tag_available;
        }
        self.remote_fresh
            && self.tags_fresh
            && !self.tag_preview_checking
            && !self.tag_preview_failed
            && self
                .remote_branch_shas
                .get(&dialog.branch)
                .map(String::as_str)
                == Some(dialog.target_sha.as_str())
    }

    /// `_show_tag_dialog.confirm`（desktop_gui.py:2779-2791）。
    pub fn tag_dialog_confirm(&mut self) -> Option<Job> {
        let dialog = self.tag_dialog.clone()?;
        let name = dialog.input.trim().to_string();
        if name.is_empty()
            || dialog.pending_suggestion
            || !self.tag_dialog_target_current(&dialog)
            || self.busy
        {
            return None;
        }
        self.tag_dialog = None;
        self.clear_tag_workflow_link();
        self.busy = true;
        self.read_only_worker = false;
        self.association_worker = false;
        self.status = "检查远端 Tag 重名并创建… / Checking for a remote tag name conflict…"
            .to_string();
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: true,
            kind: JobKind::CreateRemoteTag {
                branch: dialog.branch,
                tag_name: name,
                expected_sha: Some(dialog.target_sha),
            },
        })
    }

    /// 关闭弹窗（`dialog.destroy` 的状态部分）。
    pub fn tag_dialog_cancel(&mut self) {
        self.tag_dialog = None;
    }

    /// `_tag_created`（desktop_gui.py:2868-2876）。
    pub fn tag_created(&mut self, result: &Value) -> Option<Job> {
        self.revoke_tag_freshness("新建 Tag 待同步 / New Tag awaits synchronization");
        // desktop_gui.py:2868-2876 `_tag_created` → `_mark_workflow_stale()`。
        self.mark_workflow_stale();
        let tag = result.get("tag").map(json_scalar_display).unwrap_or_default();
        let branch = result
            .get("branch")
            .map(json_scalar_display)
            .unwrap_or_default();
        self.tag_operation_notice = format!(
            "已在 GitHub 创建 Tag {tag} → origin/{branch} / Remote tag created at the selected branch tip"
        );
        self.render_branch_tags(true);
        let context = self.new_tag_workflow_context(result);
        self.load_branch_tags(true, context.is_some())
    }

    /// `_new_tag_workflow_context`（desktop_gui.py:2878-2903）。
    fn new_tag_workflow_context(&mut self, result: &Value) -> Option<TagWorkflowContext> {
        let tag = result.get("tag").and_then(Value::as_str).unwrap_or("");
        let sha = result.get("sha").and_then(Value::as_str).unwrap_or("");
        let branch = result.get("branch").and_then(Value::as_str).unwrap_or("");
        let repository = self
            .repo_info
            .as_ref()
            .map(|info| info.repository.clone())
            .unwrap_or_default();
        if tag.trim().is_empty() || sha.trim().is_empty() || repository.trim().is_empty() {
            self.clear_tag_workflow_link();
            return None;
        }
        self.tag_workflow_lookup_generation += 1;
        let context = TagWorkflowContext {
            token: self.tag_workflow_lookup_generation,
            tag: tag.to_string(),
            sha: sha.to_lowercase(),
            branch: branch.to_string(),
            repository,
            connection_generation: self.connection_generation,
            workflow_name: String::new(),
            workflow_stale_snapshot: false,
            workflow_has_more_snapshot: false,
        };
        self.tag_workflow_lookup_state = "waiting_for_tags".to_string();
        self.tag_workflow_lookup_pending = false;
        self.tag_workflow_link_run_id = None;
        self.tag_workflow_link_run_number = None;
        self.tag_workflow_message.clear();
        // Python `self._tag_workflow_lookup_context = {...}`（desktop_gui.py:2893-2902）。
        self.tag_workflow_lookup_context = Some(context.clone());
        self.render_tag_workflow_link_surface();
        Some(context)
    }

    /// `_tag_create_failed`（desktop_gui.py:3098-3116）。
    pub fn tag_create_failed(&mut self, error: &ClientError) {
        self.clear_tag_workflow_link();
        if matches!(error.code.as_str(), "branch_changed" | "branch_unverified") {
            self.local_refs_changed();
            // desktop_gui.py:3101-3103 `_tag_create_failed`：本地引用失效 → 标记过期。
            self.mark_workflow_stale();
        }
        if matches!(
            error.code.as_str(),
            "tag_exists" | "github_write_uncertain" | "tag_sync_failed"
        ) {
            self.tag_sync_blocked = true;
            self.revoke_tag_freshness("Tags 已过期；请刷新 / Tags are stale; refresh required");
            // desktop_gui.py:3104-3109：同步类失败 → 标记过期。
            self.mark_workflow_stale();
        }
        self.tag_operation_notice = format!(
            "远端 Tag 创建未成功：{} / Remote Tag creation was not confirmed.",
            error.message
        );
        self.render_branch_tags(true);
        self.status = error.message.clone();
        let mut message = error.message.clone();
        if error.code == "github_write_uncertain" {
            message.push_str("\n请先到 GitHub 核实 Tag 是否已创建，再决定是否重试。");
        }
        self.tag_error_dialog = Some(TagErrorDialog {
            title: "远端 Tag 创建失败 / Remote Tag creation failed".to_string(),
            message,
        });
    }

    /// `_valid_repository_identifier`（desktop_gui.py:3076-3087）。
    fn valid_repository_identifier(repository: &str) -> bool {
        let (owner, name) = match repository.split_once('/') {
            Some(parts) => parts,
            None => return false,
        };
        if name.contains('/') || name == "." || name == ".." {
            return false;
        }
        let valid_owner = !owner.is_empty()
            && owner.len() <= 39
            && owner
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        let valid_name = !name.is_empty()
            && name.len() <= 100
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-');
        valid_owner && valid_name
    }

    /// `_open_tag_workflow_run`（desktop_gui.py:3089-3096）：返回可打开的 URL。
    pub fn tag_workflow_run_url(&self) -> Option<String> {
        let run_id = self.tag_workflow_link_run_id?;
        if run_id <= 0 {
            return None;
        }
        let repository = self
            .repo_info
            .as_ref()
            .map(|info| info.repository.clone())?;
        if !Self::valid_repository_identifier(&repository) {
            return None;
        }
        Some(format!(
            "https://github.com/{repository}/actions/runs/{run_id}"
        ))
    }
}

/// Python `tag_query in tag["name"].casefold()`（tag 名缺失视为不匹配）。
fn tag_name_matches(tag: &Value, tag_query: &str) -> bool {
    tag.get("name")
        .and_then(Value::as_str)
        .map(|name| name.to_lowercase().contains(tag_query))
        .unwrap_or(false)
}

/// Python `(latest or 0)` 的 `created_epoch` 数值提取。
fn tag_created_epoch(tag: &Value) -> i64 {
    tag.get("created_epoch")
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_f64().map(|number| number as i64))
        })
        .unwrap_or(0)
}

/// 行排序键：Python `(item[3], item[0]["name"].casefold(), item[0]["name"])`。
fn entry_order_key(item: &(Value, Vec<Value>, bool, i64)) -> (i64, String, String) {
    let name = item.0.get("name").and_then(Value::as_str).unwrap_or("");
    (item.3, name.to_lowercase(), name.to_string())
}

/// 错误/占位等标量的 Python `str()` 近似显示。
fn json_scalar_display(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        other => other.to_string(),
    }
}
