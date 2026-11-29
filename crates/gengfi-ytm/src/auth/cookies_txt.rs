//! Netscape `cookies.txt` import/export.

use gengfi_model::{GengfiError, Result};

/// Maximum accepted input size.
const MAX_INPUT: usize = 4 * 1024 * 1024;
/// Maximum number of cookies kept.
const MAX_COOKIES: usize = 512;

fn is_youtube_domain(domain: &str) -> bool {
    let d = domain.trim_start_matches('.').to_ascii_lowercase();
    d == "youtube.com" || d.ends_with(".youtube.com")
}

/// Parses a Netscape cookies.txt export and returns a `Cookie` header made of the
/// non-expired `youtube.com` cookies (`#HttpOnly_` lines included, later duplicates
/// override earlier ones). `now_secs` is the current unix time.
pub fn parse_cookies_txt(input: &str, now_secs: u64) -> Result<String> {
    if input.len() > MAX_INPUT {
        return Err(GengfiError::invalid("cookies.txt is too large"));
    }
    let mut cookies: Vec<(String, String)> = Vec::new();
    for raw in input.lines() {
        let mut line = raw.trim_end_matches('\r').trim_start_matches('\u{feff}');
        if let Some(rest) = line.strip_prefix("#HttpOnly_") {
            line = rest;
        } else if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let mut fields: Vec<&str> = line.split('\t').collect();
        if fields.len() < 7 {
            // Some exporters replace tabs with spaces.
            fields = line.split_whitespace().collect();
        }
        if fields.len() < 6 {
            continue;
        }
        let (domain, expiry, name) = (fields[0], fields[4], fields[5]);
        let value = fields.get(6..).map(|v| v.join("\t")).unwrap_or_default();
        if !is_youtube_domain(domain) || name.is_empty() {
            continue;
        }
        let expiry: u64 = expiry.trim().parse::<f64>().map(|e| e.max(0.0) as u64).unwrap_or(0);
        if expiry != 0 && expiry < now_secs {
            continue;
        }
        if let Some(existing) = cookies.iter_mut().find(|(n, _)| n == name) {
            existing.1 = value;
        } else if cookies.len() < MAX_COOKIES {
            cookies.push((name.to_owned(), value));
        }
    }
    if cookies.is_empty() {
        return Err(GengfiError::invalid(
            "no valid youtube.com cookies found in the cookies.txt export",
        ));
    }
    Ok(cookies
        .iter()
        .map(|(n, v)| format!("{n}={v}"))
        .collect::<Vec<_>>()
        .join("; "))
}

/// Serializes a `Cookie` header into a Netscape cookies.txt file for `.youtube.com`
/// (used to hand the browser session to yt-dlp).
pub fn to_cookies_txt(cookie_header: &str) -> String {
    let mut out = String::from("# Netscape HTTP Cookie File\n");
    for pair in cookie_header.split(';') {
        if let Some((name, value)) = pair.split_once('=') {
            let (name, value) = (name.trim(), value.trim());
            if name.is_empty() || name.contains(['\t', '\n']) || value.contains(['\t', '\n']) {
                continue;
            }
            out.push_str(&format!(".youtube.com\tTRUE\t/\tTRUE\t0\t{name}\t{value}\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_netscape_file() {
        let txt = "# Netscape HTTP Cookie File\n\
            .youtube.com\tTRUE\t/\tTRUE\t1900000000\tSAPISID\tabc/def\n\
            #HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t1900000000\tHSID\th1\n\
            .youtube.com\tTRUE\t/\tTRUE\t100\tEXPIRED\tx\n\
            .google.com\tTRUE\t/\tTRUE\t0\tNID\tn\n\
            music.youtube.com\tFALSE\t/\tTRUE\t0\tSESSION\ts\n\
            .youtube.com\tTRUE\t/\tTRUE\t1900000000\tSAPISID\tnewer\n";
        let cookie = parse_cookies_txt(txt, 1_800_000_000).unwrap();
        assert_eq!(cookie, "SAPISID=newer; HSID=h1; SESSION=s");
    }

    #[test]
    fn empty_is_error_and_roundtrip() {
        assert!(parse_cookies_txt("# nothing\n", 0).is_err());
        let txt = to_cookies_txt("SAPISID=a; HSID=b");
        assert_eq!(parse_cookies_txt(&txt, 0).unwrap(), "SAPISID=a; HSID=b");
    }
}
