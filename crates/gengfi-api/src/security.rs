//! Token authentication and `Host` header validation (DNS-rebinding protection).

use gengfi_model::api::TOKEN_QUERY_PARAM;

/// Compares two secrets in time independent of where they differ.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// `true` if the request carries `token` as `Authorization: Bearer` or as the
/// `token` query parameter.
pub fn token_ok(authorization: Option<&str>, query: &[(String, String)], token: &str) -> bool {
    if token.is_empty() {
        return false;
    }
    let bearer = authorization.and_then(|v| {
        let v = v.trim();
        let (scheme, rest) = v.split_once(' ')?;
        scheme.eq_ignore_ascii_case("bearer").then(|| rest.trim())
    });
    if bearer.is_some_and(|b| constant_time_eq(b.as_bytes(), token.as_bytes())) {
        return true;
    }
    query.iter().any(|(k, v)| k == TOKEN_QUERY_PARAM && constant_time_eq(v.as_bytes(), token.as_bytes()))
}

/// Accepts only loopback names with the server's port (`127.0.0.1:<port>`,
/// `localhost:<port>`, `[::1]:<port>`), unless LAN access is enabled.
pub fn host_ok(host: Option<&str>, port: u16, allow_lan: bool) -> bool {
    if allow_lan {
        return true;
    }
    let Some(host) = host else { return false };
    let host = host.trim().to_ascii_lowercase();
    let Some((name, p)) = host.rsplit_once(':') else { return false };
    if p.parse::<u16>().ok() != Some(port) {
        return false;
    }
    matches!(name, "127.0.0.1" | "localhost" | "[::1]")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens() {
        let q = vec![("token".to_string(), "s3cret".to_string())];
        assert!(token_ok(Some("Bearer s3cret"), &[], "s3cret"));
        assert!(token_ok(Some("bearer  s3cret "), &[], "s3cret"));
        assert!(token_ok(None, &q, "s3cret"));
        assert!(!token_ok(Some("Bearer nope"), &[], "s3cret"));
        assert!(!token_ok(Some("Basic s3cret"), &[], "s3cret"));
        assert!(!token_ok(None, &[], "s3cret"));
        assert!(!token_ok(Some("Bearer "), &[], ""));
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
    }

    #[test]
    fn hosts() {
        assert!(host_ok(Some("127.0.0.1:38411"), 38411, false));
        assert!(host_ok(Some("LOCALHOST:38411"), 38411, false));
        assert!(host_ok(Some("[::1]:38411"), 38411, false));
        assert!(!host_ok(Some("127.0.0.1:1"), 38411, false));
        assert!(!host_ok(Some("evil.example:38411"), 38411, false));
        assert!(!host_ok(Some("127.0.0.1"), 38411, false));
        assert!(!host_ok(None, 38411, false));
        assert!(host_ok(Some("192.168.1.5:38411"), 38411, true));
    }
}
