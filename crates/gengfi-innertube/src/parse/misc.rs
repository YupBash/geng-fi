//! Response-level helpers: error payloads, visitor data and the `ytcfg` scrape.

use super::common::*;
use crate::YtCfg;
use crate::nav::{get, str_at};
use gengfi_model::*;
use serde_json::Value;

/// Detects an InnerTube error payload (`{"error":{"code":..,"message":..}}`) or an
/// alert-only response (an `ERROR` alert and no content) and converts it to a
/// `GengfiError`.
pub fn response_error(v: &Value) -> Option<GengfiError> {
    if let Some(err) = v.get("error") {
        let code = err
            .get("code")
            .and_then(Value::as_u64)
            .and_then(|c| u16::try_from(c).ok())
            .unwrap_or(0);
        let message = str_at(err, &["message"])
            .or_else(|| str_at(err, &["status"]))
            .unwrap_or("InnerTube error")
            .to_owned();
        return Some(match code {
            401 | 403 => GengfiError::auth(message),
            404 => GengfiError::not_found(message),
            429 => GengfiError::new(ErrorKind::RateLimited, message),
            0 => GengfiError::parse(message),
            c => GengfiError::http(c, message),
        });
    }
    if has_payload(v) {
        return None;
    }
    arr(v, &["alerts"]).iter().find_map(|a| {
        let r = a
            .get("alertRenderer")
            .or_else(|| a.get("alertWithButtonRenderer"))?;
        (str_at(r, &["type"]) == Some("ERROR")).then(|| {
            GengfiError::not_found(
                text_at(r, &["text"]).unwrap_or_else(|| "InnerTube alert".to_owned()),
            )
        })
    })
}

/// `responseContext.visitorData`.
pub fn visitor_data(v: &Value) -> Option<String> {
    string_at(v, &["responseContext", "visitorData"])
}

/// Maximum number of `ytcfg.set(` calls inspected in one page.
const MAX_YTCFG_CALLS: usize = 64;

/// Byte range of the balanced `{...}` object starting at `start` (which must be `{`),
/// skipping braces inside JSON strings.
fn balanced_object(s: &str, start: usize) -> Option<&str> {
    let bytes = s.as_bytes();
    if bytes.get(start) != Some(&b'{') {
        return None;
    }
    let (mut depth, mut in_str, mut escaped) = (0usize, false, false);
    for (i, &b) in bytes.iter().enumerate().skip(start) {
        if in_str {
            match (escaped, b) {
                (true, _) => escaped = false,
                (false, b'\\') => escaped = true,
                (false, b'"') => in_str = false,
                _ => {}
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => depth += 1,
            b'}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return s.get(start..=i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Every JSON object passed to `ytcfg.set({...})` in the page.
fn ytcfg_objects(html: &str) -> Vec<Value> {
    const NEEDLE: &str = "ytcfg.set(";
    let mut out = Vec::new();
    let mut pos = 0;
    while out.len() < MAX_YTCFG_CALLS {
        let Some(found) = html.get(pos..).and_then(|rest| rest.find(NEEDLE)) else {
            break;
        };
        let after = pos + found + NEEDLE.len();
        pos = after;
        let Some(rest) = html.get(after..) else { break };
        let trimmed = rest.trim_start();
        let start = after + (rest.len() - trimmed.len());
        if let Some(obj) = balanced_object(html, start)
            && let Ok(v @ Value::Object(_)) = serde_json::from_str::<Value>(obj)
        {
            pos = start + obj.len();
            out.push(v);
        }
    }
    out
}

/// First non-empty string among `paths` across all objects.
fn first_string(objs: &[Value], paths: &[&[&str]]) -> Option<String> {
    paths.iter().find_map(|p| {
        objs.iter().find_map(|o| {
            get(o, p)?
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
    })
}

/// Extracts client version / visitor data / api key / gl / hl from the
/// music.youtube.com HTML (regex-free balanced-brace scan of `ytcfg.set({...})`).
pub fn ytcfg(html: &str) -> YtCfg {
    let objs = ytcfg_objects(html);
    YtCfg {
        client_version: first_string(
            &objs,
            &[
                &["INNERTUBE_CLIENT_VERSION"],
                &["INNERTUBE_CONTEXT_CLIENT_VERSION"],
                &["INNERTUBE_CONTEXT", "client", "clientVersion"],
            ],
        ),
        visitor_data: first_string(
            &objs,
            &[
                &["VISITOR_DATA"],
                &["EOM_VISITOR_DATA"],
                &["INNERTUBE_CONTEXT", "client", "visitorData"],
            ],
        ),
        api_key: first_string(&objs, &[&["INNERTUBE_API_KEY"]]),
        gl: first_string(
            &objs,
            &[
                &["GL"],
                &["INNERTUBE_CONTEXT_GL"],
                &["INNERTUBE_CONTEXT", "client", "gl"],
            ],
        ),
        hl: first_string(
            &objs,
            &[
                &["HL"],
                &["INNERTUBE_CONTEXT_HL"],
                &["INNERTUBE_CONTEXT", "client", "hl"],
            ],
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn error_payloads() {
        let e =
            response_error(&json!({"error": {"code": 401, "message": "unauthenticated"}})).unwrap();
        assert_eq!(e.kind, ErrorKind::Auth);
        let e = response_error(&json!({"error": {"code": 429, "message": "slow down"}})).unwrap();
        assert_eq!(e.kind, ErrorKind::RateLimited);
        let e = response_error(&json!({"error": {"code": 500, "message": "boom"}})).unwrap();
        assert_eq!(
            (e.kind, e.message.as_str()),
            (ErrorKind::Http, "HTTP 500: boom")
        );
        let alert = json!({"alerts": [{"alertRenderer": {"type": "ERROR", "text": {"runs": [{"text": "Playlist does not exist."}]}}}]});
        assert_eq!(response_error(&alert).unwrap().kind, ErrorKind::NotFound);
        let ok = json!({"contents": {}, "alerts": [{"alertRenderer": {"type": "ERROR"}}]});
        assert!(response_error(&ok).is_none());
        assert!(response_error(&json!(null)).is_none());
        assert_eq!(
            visitor_data(&json!({"responseContext": {"visitorData": "Cgt"}})).as_deref(),
            Some("Cgt")
        );
    }

    #[test]
    fn ytcfg_scan() {
        let html = r#"<script>ytcfg.set("X", 1);ytcfg.set({"HL":"en","GL":"BE","INNERTUBE_API_KEY":"key}{",
            "INNERTUBE_CONTEXT":{"client":{"visitorData":"VD2","clientVersion":"1.2"}},"S":"a\"}b"});</script>
            <script>ytcfg.set( {"INNERTUBE_CLIENT_VERSION":"1.20261124.13.00","EOM_VISITOR_DATA":"EOM"} )</script>
            ytcfg.set({"broken": "#;
        let c = ytcfg(html);
        assert_eq!(c.client_version.as_deref(), Some("1.20261124.13.00"));
        assert_eq!(c.visitor_data.as_deref(), Some("EOM"));
        assert_eq!(c.api_key.as_deref(), Some("key}{"));
        assert_eq!((c.gl.as_deref(), c.hl.as_deref()), (Some("BE"), Some("en")));
        assert_eq!(ytcfg(""), YtCfg::default());
        assert_eq!(
            ytcfg("ytcfg.set({\"VISITOR_DATA\":\"V\"})")
                .visitor_data
                .as_deref(),
            Some("V")
        );
        assert_eq!(ytcfg("ytcfg.set(").client_version, None);
    }
}
