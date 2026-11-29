//! Small time helpers shared by parsers and UIs.

use std::time::{SystemTime, UNIX_EPOCH};

/// Current unix time in milliseconds.
pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Current unix time in seconds.
pub fn now_secs() -> u64 {
    now_ms() / 1000
}

/// Parses "3:45", "1:02:03" or "45" into milliseconds.
pub fn parse_duration_text(text: &str) -> Option<u64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let mut total: u64 = 0;
    let mut parts = 0;
    for part in text.split(':') {
        let v: u64 = part.trim().parse().ok()?;
        total = total.checked_mul(60)?.checked_add(v)?;
        parts += 1;
    }
    (parts <= 3).then_some(total * 1000)
}

/// Formats milliseconds as "m:ss" or "h:mm:ss".
pub fn format_duration_ms(ms: u64) -> String {
    let secs = ms / 1000;
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// Parses "+10", "-5", "1:23", "83" (seconds) into a seek target relative to `current_ms`.
/// Returns the absolute target position in ms.
pub fn parse_seek_spec(spec: &str, current_ms: u64) -> Option<u64> {
    let spec = spec.trim();
    if let Some(rest) = spec.strip_prefix('+') {
        let delta = parse_duration_text(rest)?;
        Some(current_ms.saturating_add(delta))
    } else if let Some(rest) = spec.strip_prefix('-') {
        let delta = parse_duration_text(rest)?;
        Some(current_ms.saturating_sub(delta))
    } else {
        parse_duration_text(spec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration_text("3:45"), Some(225_000));
        assert_eq!(parse_duration_text("1:02:03"), Some(3_723_000));
        assert_eq!(parse_duration_text("45"), Some(45_000));
        assert_eq!(parse_duration_text(""), None);
        assert_eq!(parse_duration_text("a:b"), None);
        assert_eq!(parse_duration_text("1:2:3:4"), None);
        assert_eq!(format_duration_ms(225_000), "3:45");
        assert_eq!(format_duration_ms(3_723_000), "1:02:03");
        assert_eq!(format_duration_ms(0), "0:00");
    }

    #[test]
    fn seek_specs() {
        assert_eq!(parse_seek_spec("+10", 5_000), Some(15_000));
        assert_eq!(parse_seek_spec("-10", 5_000), Some(0));
        assert_eq!(parse_seek_spec("1:00", 5_000), Some(60_000));
    }
}
