//! 输入与响应校验：对齐 `prtools/app/github_api.py` 的手写正则
//! （`_repo_parts`、`_branch_valid`、token/sha 语法、`_workflow_timestamp`、
//! `_patch_is_complete`、deploy job 名解析），不引入 regex 依赖。

use serde_json::Value;

use crate::error::ApiError;
use prtools_proto::ErrorCode as EC;

/// workflow job 的 Argo sync 步骤名（github_api.py:48，小写；比较用 casefold）。
pub const ARGO_SYNC_STEP: &str = "sync the argo cd application and wait for a healthy state";

/// 终态 conclusion 集合（github_api.py:44-47）。
pub const WORKFLOW_TERMINAL_CONCLUSIONS: [&str; 9] = [
    "success",
    "failure",
    "cancelled",
    "timed_out",
    "action_required",
    "startup_failure",
    "skipped",
    "neutral",
    "stale",
];

/// `[A-Za-z0-9_-]{1,39}`（owner / reviewer login，github_api.py:394,702,910）。
pub fn is_login(s: &str) -> bool {
    let n = s.chars().count();
    (1..=39).contains(&n) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// `[A-Za-z0-9_.-]{1,100}`（repository name，github_api.py:395,543）。
pub fn is_repo_name(s: &str) -> bool {
    let n = s.chars().count();
    (1..=100).contains(&n) && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// `[0-9a-fA-F]{min,max}`（commit sha）。
pub fn is_hex(s: &str, min: usize, max: usize) -> bool {
    let n = s.chars().count();
    n >= min && n <= max && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `[0-9a-fA-F]{40}`。
pub fn is_sha40(s: &str) -> bool {
    is_hex(s, 40, 40)
}

/// `[!-~]{1,8192}`（token 语法，github_api.py:37,496）。
pub fn token_syntax_ok(token: &str) -> bool {
    let count = token.chars().count();
    (1..=8192).contains(&count) && token.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// 手写 `_branch_valid`（github_api.py:400-408）。
pub fn branch_valid(branch: &str) -> bool {
    let count = branch.chars().count();
    if count == 0 || count > 255 {
        return false;
    }
    if branch == "." || branch == ".." || branch == "@" {
        return false;
    }
    if branch.contains("..")
        || branch.starts_with('-')
        || branch.starts_with('/')
        || branch.ends_with('/')
        || branch.ends_with('.')
        || branch.contains("//")
        || branch.contains("@{")
    {
        return false;
    }
    if branch.chars().any(|c| {
        matches!(
            c,
            '\u{0}'..='\u{20}' | '\u{7f}' | '~' | '^' | ':' | '?' | '*' | '\\' | '['
        )
    }) {
        return false;
    }
    branch
        .split('/')
        .all(|part| !part.starts_with('.') && !part.ends_with(".lock"))
}

/// 手写 `_repo_parts`（github_api.py:390-397）。
pub fn repo_parts(repository: &str) -> Result<(&str, &str), ApiError> {
    let parts: Vec<&str> = repository.split('/').collect();
    let ok = parts.len() == 2
        && is_login(parts[0])
        && parts[1] != "."
        && parts[1] != ".."
        && is_repo_name(parts[1]);
    if ok {
        Ok((parts[0], parts[1]))
    } else {
        Err(ApiError::new(EC::InvalidRepository))
    }
}

/// Python `casefold` 的最小实现（ASCII 下与 to_lowercase 相同；
/// 追加 ß → ss 的全等差异）。
pub fn casefold(s: &str) -> String {
    s.chars()
        .flat_map(|c| {
            if c == 'ß' {
                "ss".chars().collect::<Vec<char>>()
            } else {
                c.to_lowercase().collect::<Vec<char>>()
            }
        })
        .collect()
}

/// 手写 `re.search(r"\bdeploy\b", text, re.I)`（github_api.py:632）。
pub fn contains_word_ci(text: &str, word: &str) -> bool {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let chars: Vec<char> = text.chars().collect();
    let word_chars: Vec<char> = word.chars().collect();
    if word_chars.is_empty() || chars.len() < word_chars.len() {
        return false;
    }
    for i in 0..=chars.len() - word_chars.len() {
        if i > 0 && is_word(chars[i - 1]) {
            continue; // \b 前置边界
        }
        if !chars[i..i + word_chars.len()]
            .iter()
            .zip(&word_chars)
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
        {
            continue;
        }
        let end = i + word_chars.len();
        if end == chars.len() || !is_word(chars[end]) {
            return true;
        }
    }
    false
}

/// 解析 job 名中的部署环境：手写
/// `re.fullmatch(r".*\(([^()]+)\)\s*/\s*deploy\s*", name, re.I)` 的第 1 组
///（github_api.py:634）。`.*` 贪婪回溯 → 从右向左找第一个可行 '('。
pub fn extract_environment(name: &str) -> Option<String> {
    let chars: Vec<char> = name.chars().collect();
    let n = chars.len();
    for open in (0..n).rev() {
        if chars[open] != '(' {
            continue;
        }
        // ([^()]+)：至少一个非括号字符，遇到 '(' 或 ')' 即止
        let mut close = open + 1;
        while close < n && chars[close] != '(' && chars[close] != ')' {
            close += 1;
        }
        if close == open + 1 || close >= n || chars[close] != ')' {
            continue;
        }
        if is_deploy_tail(&chars[close + 1..]) {
            let env: String = chars[open + 1..close].iter().collect();
            return Some(env.trim().to_string());
        }
    }
    None
}

/// `\s*/\s*deploy\s*` 且必须到达串尾（fullmatch 尾段）。
fn is_deploy_tail(chars: &[char]) -> bool {
    let mut i = 0;
    while i < chars.len() && crate::url::is_py_space(chars[i]) {
        i += 1;
    }
    if i >= chars.len() || chars[i] != '/' {
        return false;
    }
    i += 1;
    while i < chars.len() && crate::url::is_py_space(chars[i]) {
        i += 1;
    }
    let word: &[char] = &['d', 'e', 'p', 'l', 'o', 'y'];
    if i + word.len() > chars.len() {
        return false;
    }
    for (k, w) in word.iter().enumerate() {
        if !chars[i + k].eq_ignore_ascii_case(w) {
            return false;
        }
    }
    i += word.len();
    while i < chars.len() && crate::url::is_py_space(chars[i]) {
        i += 1;
    }
    i == chars.len()
}

/// 已折算到 UTC 的工作流时间戳（github_api.py:100-113）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct WorkflowTimestamp {
    pub epoch_secs: i64,
    pub micros: u32,
}

/// Python datetime 的可表示范围（用于 fromisoformat / astimezone 的
/// ValueError / OverflowError 判定，github_api.py:110-113）。
const DATETIME_MIN_EPOCH: i64 = -62_135_596_800; // 0001-01-01T00:00:00Z
const DATETIME_MAX_EPOCH: i64 = 253_402_300_799; // 9999-12-31T23:59:59Z（秒级上界）

/// 手写 `_WORKFLOW_TIMESTAMP` fullmatch + 日历校验 + UTC 折算：
/// `YYYY-MM-DDTHH:MM:SS[.f{1,6}](Z|±HH:MM)`；无效（含越界）→ `None`。
pub fn parse_workflow_timestamp(value: Option<&Value>) -> Option<WorkflowTimestamp> {
    let text = value.and_then(Value::as_str)?;
    if text.chars().count() > 64 {
        return None;
    }
    let b = text.as_bytes();
    if b.len() < 19 {
        return None;
    }
    let digits = |slice: &[u8]| -> Option<i64> {
        if slice.is_empty() || !slice.iter().all(u8::is_ascii_digit) {
            return None;
        }
        Some(slice.iter().fold(0i64, |acc, d| acc * 10 + (d - b'0') as i64))
    };
    let year = digits(&b[0..4])?;
    if b[4] != b'-' {
        return None;
    }
    let month = digits(&b[5..7])?;
    if b[7] != b'-' {
        return None;
    }
    let day = digits(&b[8..10])?;
    if b[10] != b'T' {
        return None; // 正则字面量 'T'（小写 t 不接受）
    }
    let hour = digits(&b[11..13])?;
    if b[13] != b':' {
        return None;
    }
    let minute = digits(&b[14..16])?;
    if b[16] != b':' {
        return None;
    }
    let second = digits(&b[17..19])?;
    let mut i = 19;
    let mut micros = 0u32;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let start = i;
        while i < b.len() && i - start < 6 && b[i].is_ascii_digit() {
            i += 1;
        }
        let frac_len = i - start;
        if frac_len == 0 {
            return None;
        }
        if i < b.len() && b[i].is_ascii_digit() {
            return None; // 第 7 位小数 → {1,6} 之外
        }
        let mut frac = 0u32;
        for &d in &b[start..i] {
            frac = frac * 10 + (d - b'0') as u32;
        }
        micros = frac * 10u32.pow((6 - frac_len) as u32);
    }
    // 偏移：Z 或 ±HH:MM（[01][0-9]|2[0-3] 小时、[0-5][0-9] 分钟）
    let offset_secs: i64 = if i < b.len() && b[i] == b'Z' && i + 1 == b.len() {
        0
    } else if i < b.len() && (b[i] == b'+' || b[i] == b'-') && i + 6 == b.len() {
        let sign: i64 = if b[i] == b'+' { 1 } else { -1 };
        let offset_hour = digits(&b[i + 1..i + 3])?;
        if b[i + 3] != b':' {
            return None;
        }
        let offset_minute = digits(&b[i + 4..i + 6])?;
        if offset_hour > 23 || offset_minute > 59 {
            return None;
        }
        sign * (offset_hour * 3600 + offset_minute * 60)
    } else {
        return None;
    };
    if !(1..=12).contains(&month) {
        return None;
    }
    if day < 1 || day > days_in_month(year, month) {
        return None;
    }
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let local_wall = days_from_civil(year, month, day) * 86400 + hour * 3600 + minute * 60 + second;
    let utc = local_wall - offset_secs;
    // Python 两道范围闸：fromisoformat 要求本地 datetime 在 1..=9999 年；
    // astimezone(utc) 要求 UTC 瞬间同样可表示（OverflowError → None）。
    if !(DATETIME_MIN_EPOCH..=DATETIME_MAX_EPOCH).contains(&local_wall) {
        return None;
    }
    if !(DATETIME_MIN_EPOCH..=DATETIME_MAX_EPOCH).contains(&utc) {
        return None;
    }
    Some(WorkflowTimestamp {
        epoch_secs: utc,
        micros,
    })
}

impl WorkflowTimestamp {
    /// Python `datetime.isoformat()`（UTC）形态：秒级无小数；有微秒时固定 6 位。
    pub fn iso_utc(&self) -> String {
        let days = self.epoch_secs.div_euclid(86400);
        let secs_of_day = self.epoch_secs.rem_euclid(86400);
        let (year, month, day) = civil_from_days(days);
        let (hour, minute, second) = (
            secs_of_day / 3600,
            (secs_of_day % 3600) / 60,
            secs_of_day % 60,
        );
        let base = format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}");
        if self.micros > 0 {
            format!("{base}.{:06}+00:00", self.micros)
        } else {
            format!("{base}+00:00")
        }
    }
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0, // 调用方已先校验 1..=12
    }
}

/// Howard Hinnant `days_from_civil`（公历日期 → 距 1970-01-01 的天数）。
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Howard Hinnant `civil_from_days`（逆变换）。
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// hunk 头的一侧：`-COUNT[,TOTAL]` / `+COUNT[,TOTAL]`，COUNT{1,10}。
/// 返回（行数计, 余下文本）；无逗号时行数计为 1（Python `group(n) or "1"`）。
fn parse_hunk_side(text: &str, sign: char) -> Option<(i64, &str)> {
    let rest = text.strip_prefix(sign)?;
    let digit_end = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_end == 0 || digit_end > 10 {
        return None;
    }
    let after_start = &rest[digit_end..];
    if let Some(comma_rest) = after_start.strip_prefix(',') {
        let digit_end2 = comma_rest.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digit_end2 == 0 || digit_end2 > 10 {
            return None;
        }
        let count = comma_rest[..digit_end2].parse::<i64>().ok()?;
        Some((count, &comma_rest[digit_end2..]))
    } else {
        Some((1, after_start))
    }
}

/// 手写 `_patch_is_complete`（github_api.py:411-452）：保守核对 hunk 行计数、
/// 增删行数与元数据一致后，才允许把 patch 视作完整。
pub fn patch_is_complete(patch: &str, item: &Value) -> bool {
    let Some(obj) = item.as_object() else {
        return false;
    };
    let get_int = |key: &str| -> Option<i64> { obj.get(key).and_then(Value::as_i64) };
    let (Some(additions), Some(deletions), Some(changes)) =
        (get_int("additions"), get_int("deletions"), get_int("changes"))
    else {
        return false;
    };
    if additions < 0 || deletions < 0 || changes < 0 || changes != additions + deletions {
        return false;
    }
    let mut old_left: Option<i64> = None;
    let mut new_left: Option<i64> = None;
    let mut seen_additions: i64 = 0;
    let mut seen_deletions: i64 = 0;
    let mut saw_hunk = false;
    let mut lines: Vec<&str> = patch.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    for line in lines {
        if let Some(rest) = line.strip_prefix("@@ ") {
            // 新 hunk 只允许在上一个 hunk 完全耗尽（None 或 0）时开始
            if old_left.is_some_and(|v| v != 0) || new_left.is_some_and(|v| v != 0) {
                return false;
            }
            let Some((old_count, after_old)) = parse_hunk_side(rest, '-') else {
                return false;
            };
            let Some(after_space) = after_old.strip_prefix(' ') else {
                return false;
            };
            let Some((new_count, after_new)) = parse_hunk_side(after_space, '+') else {
                return false;
            };
            if !after_new.starts_with(" @@") {
                return false;
            }
            old_left = Some(old_count);
            new_left = Some(new_count);
            saw_hunk = true;
        } else if line == "\\ No newline at end of file" {
            if !saw_hunk {
                return false;
            }
        } else if old_left.is_none() || line.is_empty() {
            return false;
        } else {
            match line.as_bytes()[0] {
                b' ' => {
                    old_left = old_left.map(|v| v - 1);
                    new_left = new_left.map(|v| v - 1);
                }
                b'-' => {
                    old_left = old_left.map(|v| v - 1);
                    seen_deletions += 1;
                }
                b'+' => {
                    new_left = new_left.map(|v| v - 1);
                    seen_additions += 1;
                }
                _ => return false,
            }
        }
        if let (Some(o), Some(n)) = (old_left, new_left) {
            if o < 0 || n < 0 {
                return false;
            }
        }
    }
    saw_hunk
        && old_left == Some(0)
        && new_left == Some(0)
        && seen_additions == additions
        && seen_deletions == deletions
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn login_and_repo_name_validators() {
        assert!(is_login("sample-owner"));
        assert!(is_login("example-user_enterprise"));
        assert!(!is_login(""));
        assert!(is_login("-leading"), "前导 '-' 合法");
        assert!(!is_login("with space"));
        assert!(!is_login(&"x".repeat(40)));
        assert!(is_repo_name("sample-repo.json"));
        assert!(!is_repo_name(""));
        assert!(!is_repo_name(&"x".repeat(101)));
        assert!(!is_repo_name("a/b"));
    }

    #[test]
    fn sha_and_token_syntax() {
        assert!(is_sha40(&"a".repeat(40)));
        assert!(!is_sha40(&"a".repeat(39)));
        assert!(!is_sha40(&"g".repeat(40)));
        assert!(is_hex("0123456789abcdefABCDEF", 7, 64));
        assert!(token_syntax_ok("synthetic-token_1"));
        assert!(!token_syntax_ok(""));
        assert!(!token_syntax_ok("has space"));
        assert!(!token_syntax_ok(&"x".repeat(8193)));
        assert!(!token_syntax_ok("tökén"));
    }

    #[test]
    fn branch_valid_matches_git_rules() {
        for valid in ["main", "release/v1", "v1.0.1", "feature-x_2", "release/v1.lock2"] {
            assert!(branch_valid(valid), "{valid} 应合法");
        }
        for invalid in [
            "", ".", "..", "@", "/leading", "trailing/", "trailing.", "a..b", "release//nested",
            "release/.hidden", "release/v1.lock", "a b", "a~b", "a^b", "a:b", "a?b", "a*b",
            "a\\b", "a[b", "a@{b",
        ] {
            assert!(!branch_valid(invalid), "{invalid} 应非法");
        }
    }

    #[test]
    fn repo_parts_validates_owner_and_name() {
        assert_eq!(
            repo_parts("example-user_enterprise/sample-repo").unwrap(),
            ("example-user_enterprise", "sample-repo")
        );
        for bad in ["../untrusted", "owner", "a/b/c", "Bad Owner/r", "o/..", "o/."] {
            let err = repo_parts(bad).unwrap_err();
            assert_eq!(err.code, EC::InvalidRepository, "{bad}");
        }
    }

    #[test]
    fn workflow_timestamp_parses_and_normalizes_to_utc() {
        let parse = |v: Value| parse_workflow_timestamp(Some(&v));
        assert_eq!(
            parse(json!("2026-01-02T09:00:00Z")).unwrap().iso_utc(),
            "2026-01-02T09:00:00+00:00"
        );
        assert_eq!(
            parse(json!("2026-01-02T15:35:00+05:30")).unwrap().iso_utc(),
            "2026-01-02T10:05:00+00:00"
        );
        assert_eq!(
            parse(json!("2026-01-02T04:30:00-05:30")).unwrap().iso_utc(),
            "2026-01-02T10:00:00+00:00"
        );
        assert_eq!(
            parse(json!("2026-01-02T10:00:00.2Z")).unwrap().iso_utc(),
            "2026-01-02T10:00:00.200000+00:00"
        );
        assert_eq!(
            parse(json!("2026-01-02T15:29:59.999999+05:30"))
                .unwrap()
                .iso_utc(),
            "2026-01-02T09:59:59.999999+00:00"
        );
        // 序比较跨偏移成立
        let early = parse(json!("2026-01-02T10:00:00.2Z")).unwrap();
        let later = parse(json!("2026-01-02T10:01:00Z")).unwrap();
        assert!(early < later);
        // 无效集合（对齐 test_workflow_jobs_downgrade_bad_timing… 的取值表）
        for bad in [
            "",
            "2026-01-02T10:00:00",
            "2026-01-02T10:00Z",
            "2026-02-30T10:00:00Z",
            "2026-01-02T10:00:60Z",
            "2026-01-02T10:00:00.1234567Z",
            "2026-01-02T10:00:00+01:60",
            "2026-01-02T10:00:00+24:00",
            "0001-01-01T00:00:00+00:01",
            "9999-12-31T23:59:59-00:01",
        ] {
            assert_eq!(parse(json!(bad)), None, "{bad} 应无效");
        }
        assert_eq!(parse(json!(123)), None, "非字符串 → None");
        assert_eq!(parse_workflow_timestamp(None), None);
        assert_eq!(parse(json!("x".repeat(65))), None, "超长 → None");
    }

    #[test]
    fn deploy_job_name_extraction() {
        assert_eq!(
            extract_environment("dev (cluster/d1) / deploy").as_deref(),
            Some("cluster/d1")
        );
        assert_eq!(extract_environment("Deploy application"), None);
        assert_eq!(extract_environment("build / build"), None);
        assert_eq!(extract_environment("a (b(c)) / DEPLOY  ").as_deref(), None);
        assert_eq!(extract_environment("x (env) / deploy").as_deref(), Some("env"));
        assert_eq!(extract_environment("x (env) / deployment"), None, "非 fullmatch");
        assert_eq!(extract_environment("() / deploy"), None);
    }

    #[test]
    fn contains_word_deploy_is_case_insensitive_with_boundaries() {
        assert!(contains_word_ci("dev (d1) / deploy", "deploy"));
        assert!(contains_word_ci("Deploy application", "deploy"));
        assert!(!contains_word_ci("deployment step", "deploy"));
        assert!(!contains_word_ci("build / build", "deploy"));
    }

    #[test]
    fn argo_step_name_matches_casefold() {
        assert_eq!(
            casefold("SYNC THE ARGO CD APPLICATION AND WAIT FOR A HEALTHY STATE"),
            ARGO_SYNC_STEP
        );
        assert_eq!(casefold(ARGO_SYNC_STEP), ARGO_SYNC_STEP);
    }

    /// 对齐 test_github_api.py::test_patch_validation_accepts_realistic_hunks…
    #[test]
    fn patch_validation_accepts_realistic_hunks_and_rejects_truncation() {
        let item = json!({"additions": 2, "deletions": 1, "changes": 3});
        let patch_text = "@@ -1,2 +1,2 @@ section\n context\n-old\n+new\n@@ -5,0 +6 @@\n+last\n\\ No newline at end of file\n";
        assert!(patch_is_complete(patch_text, &item));
        assert!(!patch_is_complete(patch_text.replace("+last\n", "").as_str(), &item));
        assert!(!patch_is_complete(
            patch_text,
            &json!({"additions": 3, "deletions": 1, "changes": 4})
        ));
    }

    #[test]
    fn patch_validation_rejects_bad_metadata_and_shapes() {
        assert!(!patch_is_complete("@@ -0,0 +1 @@\n+one\n", &json!({})));
        assert!(!patch_is_complete("@@ -0,0 +1 @@\n+one\n", &json!({"additions": -1, "deletions": 0, "changes": -1})));
        assert!(!patch_is_complete("no hunk here\n", &json!({"additions": 0, "deletions": 0, "changes": 0})));
        // 与 Python `_patch_is_complete` 输出一致：单行 context hunk 计数完全耗尽 → 完整
        assert!(patch_is_complete(
            "@@ -1,1 +1,1 @@\n context only\n",
            &json!({"additions": 0, "deletions": 0, "changes": 0})
        ));
        assert!(!patch_is_complete(
            "\n@@ -0,0 +1 @@\n+one\n",
            &json!({"additions": 1, "deletions": 0, "changes": 1})
        ));
    }
}
