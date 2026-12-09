//! Request/response plumbing between `tiny_http` and the route handlers.

use gengfi_model::api::{ApiErrorBody, parse_query};
use gengfi_model::{ErrorKind, GengfiError};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// HTTP methods the API understands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Head,
    Options,
    Other,
}

impl Method {
    pub fn from_tiny(m: &tiny_http::Method) -> Self {
        match m {
            tiny_http::Method::Get => Method::Get,
            tiny_http::Method::Post => Method::Post,
            tiny_http::Method::Put => Method::Put,
            tiny_http::Method::Patch => Method::Patch,
            tiny_http::Method::Delete => Method::Delete,
            tiny_http::Method::Head => Method::Head,
            tiny_http::Method::Options => Method::Options,
            _ => Method::Other,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
            Method::Head => "HEAD",
            Method::Options => "OPTIONS",
            Method::Other => "OTHER",
        }
    }
}

/// A parsed request (body already read and size-checked).
#[derive(Clone, Debug, Default)]
pub struct ApiRequest {
    pub method: Option<Method>,
    /// Raw path (no query), e.g. `/api/v1/track/abc`.
    pub path: String,
    /// Percent-decoded path segments (empty segments removed).
    pub segments: Vec<String>,
    pub query: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl ApiRequest {
    /// Splits `url` (path + optional query) into its parts.
    pub fn new(method: Method, url: &str, headers: Vec<(String, String)>) -> Self {
        let (path, query) = match url.split_once('?') {
            Some((p, q)) => (p, q),
            None => (url, ""),
        };
        let segments = path.split('/').filter(|s| !s.is_empty()).map(decode_path_segment).collect();
        Self {
            method: Some(method),
            path: path.to_owned(),
            segments,
            query: parse_query(query),
            headers,
            body: Vec::new(),
        }
    }

    pub fn method(&self) -> Method {
        self.method.unwrap_or(Method::Other)
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    pub fn query_param(&self, name: &str) -> Option<&str> {
        self.query.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// Non-empty query parameter.
    pub fn query_nonempty(&self, name: &str) -> Option<&str> {
        self.query_param(name).filter(|v| !v.is_empty())
    }

    /// Deserializes the JSON body (400 on malformed input).
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, ApiError> {
        serde_json::from_slice(&self.body)
            .map_err(|e| ApiError::from(GengfiError::invalid(format!("invalid JSON body: {e}"))))
    }
}

/// Percent-decodes a path segment (`+` stays literal, unlike in queries).
pub fn decode_path_segment(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Some(v) = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// An error with the HTTP status to answer with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiError {
    pub status: u16,
    pub error: GengfiError,
}

impl ApiError {
    pub fn new(status: u16, error: GengfiError) -> Self {
        Self { status, error }
    }
    pub fn method_not_allowed(method: Method) -> Self {
        Self::new(405, GengfiError::invalid(format!("method {} not allowed here", method.as_str())))
    }
    pub fn not_found(what: &str) -> Self {
        Self::new(404, GengfiError::not_found(format!("no route for {what}")))
    }
    pub fn unauthorized() -> Self {
        Self::new(401, GengfiError::auth("missing or invalid API token"))
    }
    pub fn forbidden_host() -> Self {
        Self::new(403, GengfiError::new(ErrorKind::Auth, "Host header not allowed"))
    }
    pub fn forbidden_origin() -> Self {
        Self::new(403, GengfiError::new(ErrorKind::Auth, "Origin header not allowed"))
    }
    pub fn payload_too_large(limit: usize) -> Self {
        Self::new(413, GengfiError::invalid(format!("request body larger than {limit} bytes")))
    }
    pub fn bad_request(m: &str) -> Self {
        Self::new(400, GengfiError::invalid(m))
    }
}

impl From<GengfiError> for ApiError {
    fn from(error: GengfiError) -> Self {
        Self { status: error.http_status(), error }
    }
}

/// A response ready to be sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub content_type: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Reply {
    /// `200` JSON response.
    pub fn json<T: Serialize>(value: &T) -> Result<Reply, ApiError> {
        let body = serde_json::to_vec(value)
            .map_err(|e| ApiError::from(GengfiError::internal(format!("serialization: {e}"))))?;
        Ok(Reply { status: 200, content_type: "application/json".into(), headers: Vec::new(), body })
    }

    pub fn bytes(status: u16, content_type: &str, body: Vec<u8>) -> Reply {
        Reply { status, content_type: content_type.into(), headers: Vec::new(), body }
    }

    pub fn html(body: &str) -> Reply {
        Reply::bytes(200, "text/html; charset=utf-8", body.as_bytes().to_vec())
    }

    pub fn empty(status: u16) -> Reply {
        Reply { status, content_type: String::new(), headers: Vec::new(), body: Vec::new() }
    }

    pub fn with_header(mut self, name: &str, value: &str) -> Reply {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// Error body ([`ApiErrorBody`]) with the error's status.
    pub fn error(err: &ApiError) -> Reply {
        let body = serde_json::to_vec(&ApiErrorBody { error: err.error.clone() }).unwrap_or_default();
        Reply { status: err.status, content_type: "application/json".into(), headers: Vec::new(), body }
    }

    /// Converts into a `tiny_http` response. Invalid header names/values are skipped.
    pub fn into_response(self) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
        let mut resp = tiny_http::Response::from_data(self.body).with_status_code(self.status);
        let mut add = |name: &str, value: &str| {
            if let Ok(h) = tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes()) {
                resp.add_header(h);
            }
        };
        if !self.content_type.is_empty() {
            add("Content-Type", &self.content_type);
        }
        add("X-Content-Type-Options", "nosniff");
        if !self.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("cache-control")) {
            add("Cache-Control", "no-store");
        }
        for (k, v) in &self.headers {
            add(k, v);
        }
        resp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_parsing() {
        let r = ApiRequest::new(Method::Get, "/api/v1/track/a%2Fb+c?token=x&q=hello%20world", Vec::new());
        assert_eq!(r.segments, ["api", "v1", "track", "a/b+c"]);
        assert_eq!(r.query_param("q"), Some("hello world"));
        assert_eq!(r.path, "/api/v1/track/a%2Fb+c");
        assert_eq!(decode_path_segment("%zz%4"), "%zz%4");
        assert_eq!(decode_path_segment("%C3%A9"), "é");
    }

    #[test]
    fn errors_map_statuses() {
        let e: ApiError = GengfiError::not_found("x").into();
        assert_eq!(e.status, 404);
        let r = Reply::error(&ApiError::unauthorized());
        assert_eq!(r.status, 401);
        let body: ApiErrorBody = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(body.error.kind, ErrorKind::Auth);
    }
}
