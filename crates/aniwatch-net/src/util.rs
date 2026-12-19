use std::borrow::Cow;

use reqwest::header::HeaderMap;

/// Parses `Retry-After` integer seconds from HTTP headers, clamped to at least 1s.
#[must_use]
pub(crate) fn parse_retry_after_secs(headers: &HeaderMap, default_secs: u64) -> u64 {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(default_secs)
        .max(1)
}

/// Appends percent-encoded `input` into `out` using an ASCII hex lookup table.
pub(crate) fn push_url_encoded(out: &mut String, input: &str) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            b' ' => out.push_str("%20"),
            _ => {
                out.push('%');
                out.push(HEX[(byte >> 4) as usize] as char);
                out.push(HEX[(byte & 0x0f) as usize] as char);
            }
        }
    }
}

/// Percent-encodes a URL query/form component, borrowing `input` when no escaping is needed.
#[must_use]
pub(crate) fn url_encode_component(input: &str) -> Cow<'_, str> {
    let needs_encoding = input.bytes().any(|b| {
        !matches!(
            b,
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~'
        )
    });
    if !needs_encoding {
        return Cow::Borrowed(input);
    }
    let mut out = String::with_capacity(input.len() + input.len() / 2);
    push_url_encoded(&mut out, input);
    Cow::Owned(out)
}

/// Parses an ISO-8601 date/timestamp (`YYYY-MM-DD` or `YYYY-MM-DDTHH:MM:SS[.fff][Z|+HH:MM|-HH:MM|+HHMM|-HHMM]`)
/// into UTC Unix seconds without panicking on non-ASCII or malformed inputs.
#[must_use]
pub(crate) fn parse_iso8601_unix_secs(iso: &str) -> Option<i64> {
    let s = iso.trim();
    let bytes = s.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year: i64 = s.get(0..4)?.parse().ok()?;
    let month: i64 = s.get(5..7)?.parse().ok()?;
    let day: i64 = s.get(8..10)?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    let (hour, min, sec, tz_tail) = if bytes.len() >= 19 {
        if (bytes[10] != b'T' && bytes[10] != b't' && bytes[10] != b' ')
            || bytes[13] != b':'
            || bytes[16] != b':'
        {
            return None;
        }
        let hour: i64 = s.get(11..13)?.parse().ok()?;
        let min: i64 = s.get(14..16)?.parse().ok()?;
        let sec: i64 = s.get(17..19)?.parse().ok()?;
        if !(0..=23).contains(&hour) || !(0..=59).contains(&min) || !(0..=60).contains(&sec) {
            return None;
        }
        (hour, min, sec, s.get(19..).unwrap_or(""))
    } else if bytes.len() == 10 {
        (0, 0, 0, "")
    } else {
        return None;
    };

    // Howard Hinnant's civil-from-days inverse (days since 1970-01-01).
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;

    let mut total = days * 86_400 + hour * 3600 + min * 60 + sec;

    let mut tz = tz_tail;
    if let Some(after_dot) = tz.strip_prefix('.') {
        let digits = after_dot
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        tz = &after_dot[digits..];
    }

    if let Some(rest) = tz.strip_prefix('+') {
        if let Some((oh, om)) = parse_tz_offset(rest) {
            total -= oh * 3600 + om * 60;
        }
    } else if let Some(rest) = tz.strip_prefix('-') {
        if let Some((oh, om)) = parse_tz_offset(rest) {
            total += oh * 3600 + om * 60;
        }
    }

    Some(total)
}

/// Returns a compact lowercase alphanumeric key for studio name matching (e.g. `"WIT STUDIO"` -> `"witstudio"`).
#[must_use]
pub(crate) fn studio_compact_key(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
        }
    }
    out
}

/// Returns a studio key with leading/trailing `"studio"` words stripped (e.g. `"Studio Pierrot"` -> `"pierrot"`).
///
/// Falls back to [`studio_compact_key`] when stripping would leave an empty string.
#[must_use]
pub(crate) fn studio_core_key(raw: &str) -> String {
    let mut words: Vec<&str> = raw
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    if words.len() > 1
        && words
            .first()
            .is_some_and(|w| w.eq_ignore_ascii_case("studio") || w.eq_ignore_ascii_case("studios"))
    {
        words.remove(0);
    }
    if words.len() > 1
        && words
            .last()
            .is_some_and(|w| w.eq_ignore_ascii_case("studio") || w.eq_ignore_ascii_case("studios"))
    {
        words.pop();
    }
    let mut out = String::with_capacity(raw.len());
    for word in words {
        for ch in word.chars() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
        }
    }
    if out.is_empty() {
        studio_compact_key(raw)
    } else {
        out
    }
}

fn parse_tz_offset(rest: &str) -> Option<(i64, i64)> {
    let b = rest.as_bytes();
    if b.len() >= 5 && b[2] == b':' {
        let oh = rest.get(0..2)?.parse::<i64>().ok()?;
        let om = rest.get(3..5)?.parse::<i64>().ok()?;
        return ((0..=23).contains(&oh) && (0..=59).contains(&om)).then_some((oh, om));
    }
    if b.len() >= 4 && b[..4].iter().all(u8::is_ascii_digit) {
        let oh = rest.get(0..2)?.parse::<i64>().ok()?;
        let om = rest.get(2..4)?.parse::<i64>().ok()?;
        return ((0..=23).contains(&oh) && (0..=59).contains(&om)).then_some((oh, om));
    }
    None
}
