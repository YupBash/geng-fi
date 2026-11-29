//! Small helpers shared by the transport, auth and resolver modules.

use std::fmt::Write as _;

/// Percent-encodes `s` for use in a URL query component or a form body
/// (`application/x-www-form-urlencoded`, RFC 3986 unreserved set kept as is).
pub(crate) fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(b))
            }
            _ => {
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

/// Encodes key/value pairs as `k=v&k2=v2` (form body or query string).
pub(crate) fn form_encode<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let mut out = String::new();
    for (i, (k, v)) in pairs.into_iter().enumerate() {
        if i > 0 {
            out.push('&');
        }
        out.push_str(&url_encode(k));
        out.push('=');
        out.push_str(&url_encode(v));
    }
    out
}

/// Returns the raw (not decoded) value of query parameter `name` in `url`.
pub(crate) fn query_param<'a>(url: &'a str, name: &str) -> Option<&'a str> {
    let query = url.split_once('?')?.1;
    let query = query.split('#').next().unwrap_or(query);
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        (k == name).then_some(v)
    })
}

/// Truncates `s` to at most `max` bytes on a char boundary (for log/error messages).
pub(crate) fn truncate(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoding() {
        assert_eq!(url_encode("a b&c=d/é"), "a%20b%26c%3Dd%2F%C3%A9");
        assert_eq!(form_encode([("k", "v 1"), ("x", "=")]), "k=v%201&x=%3D");
    }

    #[test]
    fn query_params() {
        let url = "https://h/videoplayback?expire=1795937000&itag=140&clen=3264188#frag";
        assert_eq!(query_param(url, "expire"), Some("1795937000"));
        assert_eq!(query_param(url, "clen"), Some("3264188"));
        assert_eq!(query_param(url, "nope"), None);
        assert_eq!(query_param("no-query", "a"), None);
    }

    #[test]
    fn truncation() {
        assert_eq!(truncate("héllo", 2), "h");
        assert_eq!(truncate("abc", 10), "abc");
    }
}
