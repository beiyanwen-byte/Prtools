//! PR 默认标题/正文生成（github_api.py:116-152 的 `build_default_title` /
//! `build_default_body`）。
//!
//! 仅从远端比较结果确定性生成；所有文本经 `redact_text` 脱敏 + 截断。
//! L4 backend 的 `compare` 动作需要（Python `github_api.build_default_*`）。

use serde_json::Value;

use prtools_common::redact;

/// github_api.py:50-53。
const MAX_TITLE_SUBJECT: usize = 120;
const MAX_SUMMARY_ENTRY: usize = 300;
const MAX_SUMMARY_ENTRIES: usize = 20;
const MAX_FILE_ENTRIES: usize = 50;

/// `_first_line`（github_api.py:110-115）：第一个非空行（strip 后）。
fn first_line(message: &Value) -> String {
    let Some(text) = message.as_str() else {
        return String::new();
    };
    for line in text.lines() {
        let candidate = line.trim();
        if !candidate.is_empty() {
            return candidate.to_string();
        }
    }
    String::new()
}

/// Python `redact_text(value, limit)`：非字符串 → ""（github_api.py:69-71）。
fn redact_value(value: &Value, limit: usize) -> String {
    match value.as_str() {
        Some(text) => redact(text, limit),
        None => String::new(),
    }
}

/// Python `redact_text(_first_line(commit.get("message")), limit)`。
fn subject_of(commit: &Value, limit: usize) -> String {
    let line = first_line(commit.get("message").unwrap_or(&Value::Null));
    redact(&line, limit)
}

/// `build_default_title`（github_api.py:116-125）。
pub fn build_default_title(commits: &[Value], base: &str, source: &str) -> String {
    let subjects: Vec<String> = commits
        .iter()
        .filter(|commit| commit.is_object())
        .map(|commit| subject_of(commit, MAX_TITLE_SUBJECT))
        .filter(|subject| !subject.is_empty())
        .collect();
    let title = if subjects.is_empty() {
        format!("Merge {source} into {base}")
    } else {
        subjects[0].clone()
    };
    let title = if subjects.len() > 1 {
        format!("{title} (+{} commits)", subjects.len())
    } else {
        title
    };
    title.chars().take(256).collect()
}

/// `build_default_body`（github_api.py:127-152）。
pub fn build_default_body(
    commits: &[Value],
    files: &[Value],
    base: &str,
    source: &str,
    base_sha: &str,
    source_sha: &str,
    truncated: bool,
) -> String {
    let subjects: Vec<String> = commits
        .iter()
        .filter(|commit| commit.is_object())
        .map(|commit| subject_of(commit, MAX_SUMMARY_ENTRY))
        .filter(|subject| !subject.is_empty())
        .collect();
    let mut lines: Vec<String> = vec!["## Summary".to_string(), String::new()];
    if subjects.is_empty() {
        lines.push("- No commit summary is available.".to_string());
    } else {
        for subject in subjects.iter().take(MAX_SUMMARY_ENTRIES) {
            lines.push(format!("- {subject}"));
        }
    }
    lines.extend(["".to_string(), "## Changed files".to_string(), String::new()]);
    if files.is_empty() {
        lines.push("- No changed files are available.".to_string());
    } else {
        for item in files.iter().take(MAX_FILE_ENTRIES) {
            let status = item.get("status").and_then(Value::as_str).unwrap_or("");
            // Python `type(value) is int`：排除 bool 与浮点（github_api.py:141-143）。
            let int_field = |key: &str| -> i64 {
                item.get(key)
                    .filter(|value| value.is_i64())
                    .and_then(Value::as_i64)
                    .unwrap_or(0)
            };
            let additions = int_field("additions");
            let deletions = int_field("deletions");
            lines.push(format!(
                "- {} ({}) +{additions}/-{deletions}",
                redact_value(item.get("filename").unwrap_or(&Value::Null), 4096),
                if status.is_empty() { "changed" } else { status }
            ));
        }
    }
    if truncated || subjects.len() > MAX_SUMMARY_ENTRIES || files.len() > MAX_FILE_ENTRIES {
        lines.extend(["".to_string(), "_The commit or file list was truncated._".to_string()]);
    }
    lines.extend([
        String::new(),
        format!("Generated from the GitHub comparison of `{base}` and `{source}` at"),
        format!(
            "`{}...{}`.",
            base_sha.chars().take(7).collect::<String>(),
            source_sha.chars().take(7).collect::<String>()
        ),
    ]);
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn title_uses_first_subject_and_counts() {
        let commits = vec![
            json!({"message": "feat: one\n\nbody"}),
            json!({"message": "fix: two"}),
        ];
        assert_eq!(
            build_default_title(&commits, "main", "feature"),
            "feat: one (+2 commits)"
        );
        assert_eq!(
            build_default_title(&[], "main", "feature"),
            "Merge feature into main"
        );
    }

    #[test]
    fn title_truncates_to_256_chars() {
        let long = "x".repeat(400);
        let commits = vec![json!({"message": long})];
        let title = build_default_title(&commits, "main", "feature");
        // redact(…, 120) 截断到 121 码点（含省略号），再整体截 256
        assert!(title.chars().count() <= 256);
    }

    #[test]
    fn body_sections_and_truncation_marker() {
        let commits = vec![json!({"message": "feat: alpha"})];
        let files = vec![json!({"filename": "a.rs", "status": "added", "additions": 3, "deletions": 1})];
        let body = build_default_body(&commits, &files, "main", "feature", "abcdef1234", "9876fedcba", false);
        assert!(body.contains("## Summary"));
        assert!(body.contains("- feat: alpha"));
        assert!(body.contains("## Changed files"));
        assert!(body.contains("- a.rs (added) +3/-1"));
        assert!(body.contains("`abcdef1...9876fed`."));
        assert!(!body.contains("truncated"));

        let body = build_default_body(&[], &[], "main", "feature", "", "", true);
        assert!(body.contains("- No commit summary is available."));
        assert!(body.contains("- No changed files are available."));
        assert!(body.contains("_The commit or file list was truncated._"));
    }

    #[test]
    fn non_integer_additions_default_to_zero() {
        let files = vec![json!({"filename": "a.rs", "additions": true, "deletions": 1.5})];
        let body = build_default_body(&[], &files, "m", "s", "", "", false);
        assert!(body.contains("+0/-0"), "{body}");
    }
}
