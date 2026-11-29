//! Parser for request headers pasted from browser developer tools.
//!
//! Accepted formats:
//! * Chrome "Copy request headers" (`name: value` lines, HTTP/2 pseudo headers such
//!   as `:authority:` are skipped) and the older two-lines-per-header layout
//!   (`cookie:` on one line, the value on the next);
//! * Firefox "Raw" headers (request line first, then `Name: value` lines);
//! * a JSON object `{"cookie": "...", "x-goog-authuser": "0", ...}`;
//! * a cURL command (`curl 'url' -H 'k: v' -b 'cookies'`), bash or Windows `cmd`
//!   quoting.

use super::BrowserCredentials;
use gengfi_model::{GengfiError, Result};

/// Maximum accepted input size (a real header dump is a few KiB).
const MAX_INPUT: usize = 256 * 1024;

/// Parses pasted headers into browser credentials. Fails with `InvalidInput` when
/// the input has no cookie or the cookie lacks `SAPISID` / `__Secure-3PAPISID`.
pub fn parse_browser_headers(input: &str) -> Result<BrowserCredentials> {
    if input.len() > MAX_INPUT {
        return Err(GengfiError::invalid("pasted headers are too large"));
    }
    let input = input.trim().trim_start_matches('\u{feff}');
    let pairs = if input.starts_with('{') {
        parse_json(input)?
    } else if is_curl(input) {
        parse_curl(input)
    } else {
        parse_lines(input)
    };
    let mut cookies: Vec<String> = Vec::new();
    let mut creds = BrowserCredentials {
        cookie: String::new(),
        authuser: "0".to_owned(),
        page_id: None,
        user_agent: None,
    };
    for (name, value) in pairs {
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match name.trim().to_ascii_lowercase().as_str() {
            "cookie" => cookies.push(value.to_owned()),
            "x-goog-authuser" => creds.authuser = value.to_owned(),
            "x-goog-pageid" => creds.page_id = Some(value.to_owned()),
            "user-agent" => creds.user_agent = Some(value.to_owned()),
            _ => {}
        }
    }
    if cookies.is_empty() {
        return Err(GengfiError::invalid(
            "no Cookie header found: copy the request headers of a signed-in \
             music.youtube.com request (e.g. a POST to /youtubei/v1/browse)",
        ));
    }
    creds.cookie = cookies.join("; ");
    creds.validate()?;
    Ok(creds)
}

fn parse_json(input: &str) -> Result<Vec<(String, String)>> {
    let v: serde_json::Value = serde_json::from_str(input)
        .map_err(|e| GengfiError::invalid(format!("invalid JSON headers: {e}")))?;
    let obj = v
        .as_object()
        .ok_or_else(|| GengfiError::invalid("JSON headers must be an object"))?;
    Ok(obj
        .iter()
        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned())))
        .collect())
}

fn parse_lines(input: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut pending_name: Option<String> = None;
    for (i, raw) in input.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = pending_name.take() {
            out.push((name, line.to_owned()));
            continue;
        }
        // HTTP/2 pseudo headers (`:authority: x`, `:method: POST`).
        if line.starts_with(':') {
            continue;
        }
        // Firefox request line (`POST /youtubei/v1/browse HTTP/2`).
        if i == 0 && !line.contains(':') {
            continue;
        }
        match line.split_once(':') {
            Some((name, "")) if is_header_name(name) => pending_name = Some(name.to_owned()),
            Some((name, value)) if is_header_name(name) => {
                out.push((name.to_owned(), value.trim().to_owned()))
            }
            _ => {}
        }
    }
    out
}

fn is_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_curl(input: &str) -> bool {
    let lower = input.get(..5).unwrap_or("").to_ascii_lowercase();
    lower == "curl " || lower == "curl\t"
}

/// Shell-like tokenizer supporting single quotes, double quotes, backslash escapes
/// (bash, including `$'...'` strings) and line continuations. Windows `cmd`
/// copies (`^` escapes) are normalized first.
fn tokenize(input: &str) -> Vec<String> {
    let cmd_style = input.contains("^\"") || input.contains("^\r\n") || input.contains("^\n");
    let normalized;
    let input = if cmd_style {
        normalized = strip_cmd_carets(input);
        normalized.as_str()
    } else {
        input
    };
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_token = false;
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if !cmd_style => match chars.next() {
                Some('\n' | '\r') | None => {}
                Some(n) => {
                    cur.push(n);
                    in_token = true;
                }
            },
            '\'' if !cmd_style => {
                in_token = true;
                for n in chars.by_ref() {
                    if n == '\'' {
                        break;
                    }
                    cur.push(n);
                }
            }
            '$' if !cmd_style && chars.peek() == Some(&'\'') => {
                chars.next();
                in_token = true;
                while let Some(n) = chars.next() {
                    match n {
                        '\'' => break,
                        '\\' => {
                            if let Some(e) = chars.next() {
                                cur.push(e);
                            }
                        }
                        _ => cur.push(n),
                    }
                }
            }
            '"' => {
                in_token = true;
                while let Some(n) = chars.next() {
                    match n {
                        '"' => break,
                        '\\' if !cmd_style || chars.peek() == Some(&'"') => {
                            if let Some(e) = chars.next() {
                                cur.push(e);
                            }
                        }
                        _ => cur.push(n),
                    }
                }
            }
            c if c.is_whitespace() => {
                if in_token {
                    tokens.push(std::mem::take(&mut cur));
                    in_token = false;
                }
            }
            c => {
                cur.push(c);
                in_token = true;
            }
        }
    }
    if in_token {
        tokens.push(cur);
    }
    tokens
}

/// Removes `cmd` escapes: `^` + newline (continuation) and `^X` -> `X`.
fn strip_cmd_carets(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars();
    while let Some(c) = chars.next() {
        if c != '^' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('\r' | '\n') | None => out.push(' '),
            Some(n) => out.push(n),
        }
    }
    out
}

fn parse_curl(input: &str) -> Vec<(String, String)> {
    let tokens = tokenize(input);
    let mut out = Vec::new();
    let mut it = tokens.into_iter().skip(1);
    while let Some(tok) = it.next() {
        match tok.as_str() {
            "-H" | "--header" => {
                if let Some((k, v)) = it.next().as_deref().and_then(|h| h.split_once(':')) {
                    out.push((k.trim().to_owned(), v.trim().to_owned()));
                }
            }
            "-b" | "--cookie" => {
                if let Some(v) = it.next() {
                    out.push(("cookie".to_owned(), v));
                }
            }
            "-A" | "--user-agent" => {
                if let Some(v) = it.next() {
                    out.push(("user-agent".to_owned(), v));
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const COOKIE: &str = "HSID=h1; SAPISID=sap/123; __Secure-3PAPISID=p3; SID=s";

    #[test]
    fn chrome_lines_with_pseudo_headers() {
        let input = format!(
            ":authority: music.youtube.com\n:method: POST\n:path: /youtubei/v1/browse\n\
             accept: */*\ncookie: {COOKIE}\nuser-agent: Mozilla/5.0 Test\n\
             x-goog-authuser: 1\nx-goog-pageid: 12345\n"
        );
        let c = parse_browser_headers(&input).unwrap();
        assert_eq!(c.cookie, COOKIE);
        assert_eq!(c.authuser, "1");
        assert_eq!(c.page_id.as_deref(), Some("12345"));
        assert_eq!(c.user_agent.as_deref(), Some("Mozilla/5.0 Test"));
    }

    #[test]
    fn chrome_two_line_layout() {
        let input = format!("accept:\n*/*\ncookie:\n{COOKIE}\nx-goog-authuser:\n0\n");
        let c = parse_browser_headers(&input).unwrap();
        assert_eq!(c.cookie, COOKIE);
        assert_eq!(c.authuser, "0");
    }

    #[test]
    fn firefox_raw() {
        let input = format!(
            "POST /youtubei/v1/browse?prettyPrint=false HTTP/2\r\nHost: music.youtube.com\r\n\
             User-Agent: Mozilla/5.0 (Windows NT 10.0; rv:140.0) Gecko/20100101 Firefox/140.0\r\n\
             Cookie: {COOKIE}\r\nX-Goog-AuthUser: 0\r\n"
        );
        let c = parse_browser_headers(&input).unwrap();
        assert_eq!(c.cookie, COOKIE);
        assert!(c.user_agent.unwrap().contains("Firefox"));
    }

    #[test]
    fn json_object() {
        let input = format!(r#"{{"Cookie":"{COOKIE}","X-Goog-AuthUser":"2","n":1}}"#);
        let c = parse_browser_headers(&input).unwrap();
        assert_eq!(c.cookie, COOKIE);
        assert_eq!(c.authuser, "2");
    }

    #[test]
    fn curl_bash() {
        let input = format!(
            "curl 'https://music.youtube.com/youtubei/v1/browse?prettyPrint=false' \\\n  \
             -H 'accept: */*' \\\n  -b '{COOKIE}' \\\n  -H 'x-goog-authuser: 3' \\\n  \
             -H $'user-agent: Mozilla \\'quoted\\'' \\\n  --data-raw '{{\"a\":1}}'"
        );
        let c = parse_browser_headers(&input).unwrap();
        assert_eq!(c.cookie, COOKIE);
        assert_eq!(c.authuser, "3");
        assert_eq!(c.user_agent.as_deref(), Some("Mozilla 'quoted'"));
    }

    #[test]
    fn curl_cmd_and_header_cookie() {
        let input = "curl ^\"https://music.youtube.com/youtubei/v1/browse^\" ^\r\n  \
             -H ^\"cookie: SAPISID=abc; SID=x^\" ^\r\n  -H ^\"x-goog-authuser: 0^\"";
        let c = parse_browser_headers(input).unwrap();
        assert_eq!(c.cookie, "SAPISID=abc; SID=x");
    }

    #[test]
    fn rejects_unsigned_or_empty() {
        assert!(parse_browser_headers("accept: */*\ncookie: SID=1; HSID=2").is_err());
        assert!(parse_browser_headers("accept: */*").is_err());
        assert!(parse_browser_headers("").is_err());
        assert!(parse_browser_headers("{not json").is_err());
    }
}
