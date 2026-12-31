//! 会话级纯支撑函数（对齐 desktop_backend.py 的模块级辅助）。
//!
//! - [`bounded_prefix`]：`_bounded_prefix`（:78-85）——按紧凑 JSON 字符预算
//!   截取前缀（Python 按 `len(json.dumps(item))` 码点数；本实现按编码后
//!   Unicode 标量数，ASCII 一致）；
//! - [`response_fits`]：`_response_fits`（:74-75）——`encode_response({"ok":
//!   true, "data": data})` 的字符数 ≤ [`prtools_proto::MAX_RESPONSE_CHARS`]；
//! - [`snapshot_nonce`]：`uuid.uuid4().hex` 的等价物（32 位小写 hex；
//!   受控偏离：`RandomState` 哈希而非加密随机，碰撞后果仅为快照失配 →
//!   `snapshot_changed`，fail-safe，与 gitops nonce 同一裁决）；
//! - [`clock_hms`]：活动记录/Workflow 预览时间（受控偏离：UTC 而非本地时区，
//!   std 无时区数据库；与 common::diag_log 的 UTC 裁决一致）；
//! - [`iso8601_to_epoch`]：`datetime.fromisoformat(x).timestamp()` 的有界等价物
//!   （git `%aI` 形态：`YYYY-MM-DDTHH:MM:SS[.fff...](Z|±HH:MM)`）；
//! - [`expanduser`]：`Path.expanduser()` 的有界等价物（仅 `~` 前缀；
//!   `~user` 不移植，std 无 pwd 数据库——见 crate 文档偏离清单）；
//! - 十进制字符串的 max/自增（tag 版本建议的任意长度版本号，对齐 Python
//!   无界 int）。

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use prtools_proto::MAX_RESPONSE_CHARS;

/// `_bounded_prefix`（desktop_backend.py:78-85）：逐项扣减 `len(json.dumps(item))
/// + 1` 的预算；预算不足即停（不含该项）。
pub fn bounded_prefix<T: serde::Serialize + Clone>(items: &[T], mut budget: isize) -> Vec<T> {
    let mut result = Vec::new();
    for item in items {
        let json = serde_json::to_string(item).unwrap_or_default();
        budget -= json.chars().count() as isize + 1;
        if budget < 0 {
            break;
        }
        result.push(item.clone());
    }
    result
}

/// `_response_fits`（desktop_backend.py:74-75）。
///
/// 按 Python 语义计**字符数**（`ensure_ascii=False` 的紧凑 JSON + 换行）；
/// worker 端最终编码按 UTF-8 字节（proto::encode_line，已记录的保守偏离），
/// 因此本函数通过的结果在极端非 ASCII 下仍可能被 worker 拒绝为
/// `response_too_large`——方向安全。
pub fn response_fits(data: &Value) -> bool {
    let json = serde_json::json!({"ok": true, "data": data});
    let text = serde_json::to_string(&json).unwrap_or_default();
    text.chars().count() < MAX_RESPONSE_CHARS
}

/// 32 位小写 hex 快照 ID（`uuid.uuid4().hex` 的形态等价物）。
pub fn snapshot_nonce() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id() as u64;
    let state = RandomState::new();
    
    
    let first = state.hash_one((pid, nanos, counter, 0xa5a5_5a5a_1234_5678u64));
    
    
    let second = state.hash_one((counter, nanos, pid, first ^ 0x5dee_ce6b_1234_5678));
    format!("{first:016x}{second:016x}")
}

/// `datetime.now().astimezone().strftime("%H:%M:%S")` 的 UTC 等价物
/// （受控偏离：无时区数据库；格式逐字一致）。
pub fn clock_hms() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (h, m, s) = ((secs % 86_400) / 3600, (secs % 3600) / 60, secs % 60);
    format!("{h:02}:{m:02}:{s:02}")
}

/// `[!-~]{1,8192}`（desktop_backend.py:250/423 的 token 语法）。
pub fn token_syntax_ok(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 8192
        && token.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// `datetime.fromisoformat(value).timestamp()` 的有界等价物（仅用于排序/校验）。
///
/// 接受 git `%aI` 形态：`YYYY-MM-DDTHH:MM:SS` + 可选 `.fff…`（1-6 位及更多
/// 位按 Python 3.10 仅接受 3 或 6 位——这里放宽为 1-9 位并截断到纳秒，
/// 见 crate 文档）+ 必需偏移（`Z`/`z` 或 `±HH:MM`；Python 3.10 不接受 `Z`，
/// 但 git 永不输出 `Z`，接受它是更宽松方向）。超界/非法 → None。
pub fn iso8601_to_epoch(value: &str) -> Option<i64> {
    let bytes = value.as_bytes();
    // 日期部分
    if bytes.len() < 19 {
        return None;
    }
    let date = &value[0..10];
    let sep = value.as_bytes()[10];
    if sep != b'T' && sep != b't' && sep != b' ' {
        return None;
    }
    let (year, month, day) = parse_date(date)?;
    // 时间部分 HH:MM:SS
    let mut pos = 11usize;
    let hour = parse_u8_at(bytes, pos)?;
    pos += 2;
    if *bytes.get(pos)? != b':' {
        return None;
    }
    pos += 1;
    let minute = parse_u8_at(bytes, pos)?;
    if minute > 59 {
        return None;
    }
    pos += 2;
    if *bytes.get(pos)? != b':' {
        return None;
    }
    pos += 1;
    let second = parse_u8_at(bytes, pos)?;
    if second > 60 {
        return None;
    }
    pos += 2;
    // 可选小数秒（1-9 位；Python 3.10 仅 3/6 位——放宽方向）
    let mut fraction_nanos: i64 = 0;
    if bytes.get(pos) == Some(&b'.') {
        pos += 1;
        let mut digits = String::new();
        while pos < bytes.len() && bytes[pos].is_ascii_digit() {
            digits.push(bytes[pos] as char);
            pos += 1;
            if digits.len() == 9 {
                break;
            }
        }
        if digits.is_empty() {
            return None;
        }
        while digits.len() < 9 {
            digits.push('0');
        }
        fraction_nanos = digits.parse().ok()?;
    }
    // 偏移（必需；git %aI 永不省略。Python 3.10 的 naive datetime 按本地时区
    // 解释——本实现要求偏移，属更严格的已记录偏离）
    let offset_secs: i64 = match bytes.get(pos) {
        None => return None,
        Some(b'Z') | Some(b'z') => 0,
        Some(b'+') | Some(b'-') => {
            let sign = if bytes[pos] == b'-' { -1 } else { 1 };
            if bytes.len() < pos + 6 || bytes[pos + 3] != b':' {
                return None;
            }
            let oh = parse_u8_at(bytes, pos + 1)?;
            let om = parse_u8_at(bytes, pos + 4)?;
            if oh > 23 || om > 59 {
                return None;
            }
            sign * (oh as i64 * 3600 + om as i64 * 60)
        }
        _ => return None,
    };
    if hour > 23 {
        return None;
    }
    let days = days_from_civil(year, month, day)?;
    let epoch = days * 86_400 + hour as i64 * 3600 + minute as i64 * 60 + second as i64
        - offset_secs;
    if !(i64::MIN / 2..i64::MAX / 2).contains(&epoch) {
        return None;
    }
    Some(epoch).inspect(|_e| {
        // 小数秒只影响亚秒排序；Python timestamp() 为 float。这里返回整秒 +
        // 用 fraction 参与排序的需求不存在（git 日期精度为秒级常见），
        // 直接返回整秒（已记录：亚秒精度丢弃，仅影响同秒提交的排序稳定性，
        // Python 稳定排序下同值保持原序——本实现同样稳定）。
        let _ = fraction_nanos;
    })
}

fn parse_date(text: &str) -> Option<(i64, u32, u32)> {
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year: String = text[0..4].chars().collect();
    let month: String = text[5..7].chars().collect();
    let day: String = text[8..10].chars().collect();
    if !year.bytes().all(|b| b.is_ascii_digit())
        || !month.bytes().all(|b| b.is_ascii_digit())
        || !day.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let year: i64 = year.parse().ok()?;
    let month: u32 = month.parse().ok()?;
    let day: u32 = day.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || !(1..=9999).contains(&year) {
        return None;
    }
    Some((year, month, day))
}

fn parse_u8_at(bytes: &[u8], pos: usize) -> Option<u8> {
    let b = *bytes.get(pos)?;
    let b2 = *bytes.get(pos + 1)?;
    if !b.is_ascii_digit() || !b2.is_ascii_digit() {
        return None;
    }
    Some((b - b'0') * 10 + (b2 - b'0'))
}

/// Howard Hinnant `days_from_civil`（proleptic Gregorian，1970-01-01 = 0）。
fn days_from_civil(year: i64, month: u32, day: u32) -> Option<i64> {
    let month = i64::from(month);
    let day = i64::from(day);
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400; // [0, 399]
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// home 目录（POSIX `HOME` / Windows `USERPROFILE`；Python `expanduser` 的
/// 数据源等价物）。
pub fn home_dir_safe() -> Option<PathBuf> {
    #[cfg(windows)]
    let key = "USERPROFILE";
    #[cfg(not(windows))]
    let key = "HOME";
    std::env::var_os(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// `Path.expanduser()` 的有界等价物：仅处理前导 `~`（→ home dir）。
///
/// `~user` 形态不移植（std 无 pwd 数据库）：按原样返回，后续 resolve 失败 →
/// `git_repository_invalid`（fail-safe；GUI 永不发送 `~user`）。
pub fn expanduser(path: &str) -> PathBuf {
    if path == "~" {
        if let Some(home) = home_dir_safe() {
            return home;
        }
    } else if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = home_dir_safe() {
            return home.join(rest);
        }
    }
    PathBuf::from(path)
}

/// 十进制字符串数值比较（无前导零差异时等价于整数比较；调用方保证规范形态）。
pub fn compare_decimal(a: &str, b: &str) -> std::cmp::Ordering {
    match a.len().cmp(&b.len()) {
        std::cmp::Ordering::Equal => a.cmp(b),
        other => other,
    }
}

/// 十进制字符串 +1（"999" → "1000"；Python 无界 int 的等价物）。
pub fn increment_decimal(value: &str) -> String {
    let mut chars: Vec<char> = value.chars().collect();
    let mut carry = true;
    let mut index = chars.len();
    while carry && index > 0 {
        index -= 1;
        let digit = chars[index].to_digit(10).unwrap_or(0);
        let sum = digit + 1;
        if sum == 10 {
            chars[index] = '0';
        } else {
            chars[index] = char::from_digit(sum, 10).unwrap_or('0');
            carry = false;
        }
    }
    if carry {
        let mut out = String::with_capacity(chars.len() + 1);
        out.push('1');
        out.extend(chars);
        out
    } else {
        chars.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bounded_prefix_respects_budget() {
        let items = vec![json!({"name": "aaaa"}), json!({"name": "bbbb"})];
        // 每项 JSON 长度 15 + 1 = 16；预算 20 → 只装得下 1 项
        let prefix = bounded_prefix(&items, 20);
        assert_eq!(prefix.len(), 1);
        let prefix = bounded_prefix(&items, 1000);
        assert_eq!(prefix.len(), 2);
        let empty = bounded_prefix::<Value>(&[], 1000);
        assert!(empty.is_empty());
    }

    #[test]
    fn response_fits_counts_characters() {
        assert!(response_fits(&json!({"x": "y"})));
        let big = "x".repeat(MAX_RESPONSE_CHARS);
        assert!(!response_fits(&json!(big)));
    }

    #[test]
    fn snapshot_nonce_is_32_lowercase_hex() {
        let a = snapshot_nonce();
        let b = snapshot_nonce();
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    }

    #[test]
    fn clock_hms_format() {
        let t = clock_hms();
        assert_eq!(t.len(), 8);
        assert_eq!(t.as_bytes()[2], b':');
    }

    #[test]
    fn token_syntax() {
        assert!(token_syntax_ok("ghp_abc123"));
        assert!(!token_syntax_ok(""));
        assert!(!token_syntax_ok(&"x".repeat(8193)));
        assert!(!token_syntax_ok("has space"));
        assert!(!token_syntax_ok("has\nnewline"));
    }

    #[test]
    fn iso8601_parsing() {
        // 2026-01-01T00:00:00Z = 1767225600
        assert_eq!(iso8601_to_epoch("2026-01-01T00:00:00Z"), Some(1767225600));
        assert_eq!(
            iso8601_to_epoch("2026-01-01T08:00:00+08:00"),
            Some(1767225600)
        );
        assert_eq!(
            iso8601_to_epoch("2026-01-01T00:00:00-08:00"),
            Some(1767254400)
        );
        assert_eq!(
            iso8601_to_epoch("2026-01-01T00:00:00.123456+00:00"),
            Some(1767225600)
        );
        assert_eq!(iso8601_to_epoch("not a date"), None);
        assert_eq!(iso8601_to_epoch("2026-13-01T00:00:00Z"), None);
        assert_eq!(iso8601_to_epoch("2026-01-01T25:00:00Z"), None);
        assert_eq!(iso8601_to_epoch("2026-01-01T00:00:00"), None); // 无偏移 → None
    }

    #[test]
    fn decimal_increment_and_compare() {
        assert_eq!(increment_decimal("9"), "10");
        assert_eq!(increment_decimal("99"), "100");
        assert_eq!(increment_decimal("199"), "200");
        assert_eq!(increment_decimal("v".repeat(0).as_str()).len(), 1);
        assert_eq!(compare_decimal("9", "10"), std::cmp::Ordering::Less);
        assert_eq!(compare_decimal("100", "99"), std::cmp::Ordering::Greater);
        assert_eq!(compare_decimal("42", "42"), std::cmp::Ordering::Equal);
    }

    #[test]
    fn expanduser_handles_tilde() {
        if let Some(home) = home_dir_safe() {
            assert_eq!(expanduser("~/repo"), home.join("repo"));
            assert_eq!(expanduser("~"), home);
        }
        assert_eq!(expanduser("/abs/path"), PathBuf::from("/abs/path"));
        assert_eq!(expanduser("~user/x"), PathBuf::from("~user/x"));
    }

    #[test]
    fn days_from_civil_anchors() {
        assert_eq!(days_from_civil(1970, 1, 1), Some(0));
        assert_eq!(days_from_civil(1970, 1, 2), Some(1));
        assert_eq!(days_from_civil(2000, 3, 1), Some(11017));
        assert_eq!(days_from_civil(2026, 1, 1), Some(1767225600 / 86400));
    }
}
