//! Keeps a stored `Cookie` header up to date with the `Set-Cookie` headers
//! YouTube sends back, the way a browser does.
//!
//! Google renews some sign-in cookies while a session is used
//! (`__Secure-1PSIDTS` / `__Secure-3PSIDTS`, the `SIDCC` family) and clears
//! `LOGIN_INFO` when it ends a session whose cookies were renewed elsewhere
//! (the browser they were copied from). A client that ignores those headers
//! keeps sending stale values.

/// Sign-in cookies: their deletion means YouTube ended the session, so they are
/// never dropped from the header (validation tells what is left), and a new
/// value is saved right away.
const SESSION_COOKIES: &[&str] = &[
    "SID",
    "HSID",
    "SSID",
    "APISID",
    "SAPISID",
    "LOGIN_INFO",
    "__Secure-1PSID",
    "__Secure-3PSID",
    "__Secure-1PAPISID",
    "__Secure-3PAPISID",
    "__Secure-1PSIDTS",
    "__Secure-3PSIDTS",
];

/// Most cookies kept in the header.
const MAX_COOKIES: usize = 200;
/// Longest header produced (Google rejects much larger ones).
const MAX_HEADER_LEN: usize = 16 * 1024;

/// `true` for the cookies that carry the sign-in itself.
pub fn is_session_cookie(name: &str) -> bool {
    SESSION_COOKIES.contains(&name)
}

/// What [`merge_set_cookies`] changed.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct CookieUpdate {
    /// The new `Cookie` header, `None` when nothing changed.
    pub cookie: Option<String>,
    /// A sign-in cookie got a new value (save it now).
    pub session_rotated: bool,
    /// YouTube deleted a sign-in cookie: it ended this session.
    pub session_ended: bool,
}

impl std::fmt::Debug for CookieUpdate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CookieUpdate")
            .field("changed", &self.cookie.is_some())
            .field("session_rotated", &self.session_rotated)
            .field("session_ended", &self.session_ended)
            .finish()
    }
}

/// Merges the `Set-Cookie` values of a response from `host` into
/// `cookie_header` (`a=1; b=2`). `now` is the current unix time.
pub fn merge_set_cookies(cookie_header: &str, host: &str, set_cookies: &[String], now: u64) -> CookieUpdate {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let mut cookies: Vec<(String, String)> = cookie_header
        .split(';')
        .filter_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            let k = k.trim();
            (!k.is_empty()).then(|| (k.to_owned(), v.trim().to_owned()))
        })
        .collect();
    let mut update = CookieUpdate::default();
    let mut changed = false;
    for line in set_cookies {
        let Some(c) = SetCookie::parse(line, now) else { continue };
        if !applies_to(c.domain.as_deref(), &host) {
            continue;
        }
        let session = is_session_cookie(&c.name);
        let existing = cookies.iter().position(|(n, _)| *n == c.name);
        if c.deleted {
            if session {
                update.session_ended = true;
            } else if let Some(i) = existing {
                cookies.remove(i);
                changed = true;
            }
            continue;
        }
        match existing {
            Some(i) if cookies[i].1 == c.value => {}
            Some(i) => {
                cookies[i].1 = c.value;
                update.session_rotated |= session;
                changed = true;
            }
            None => {
                let len: usize = cookies.iter().map(|(n, v)| n.len() + v.len() + 3).sum();
                if cookies.len() < MAX_COOKIES && len + c.name.len() + c.value.len() + 3 <= MAX_HEADER_LEN {
                    update.session_rotated |= session;
                    cookies.push((c.name, c.value));
                    changed = true;
                }
            }
        }
    }
    if changed {
        update.cookie = Some(cookies.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("; "));
    }
    update
}

/// The hosts whose own (host-only) cookies are kept: the API hosts.
fn is_api_host(host: &str) -> bool {
    matches!(host, "music.youtube.com" | "www.youtube.com" | "youtube.com")
}

/// `true` when a cookie set by `host` with `domain` (`None` = host-only) is
/// one the stored YouTube header carries.
fn applies_to(domain: Option<&str>, host: &str) -> bool {
    let is_youtube = |d: &str| d == "youtube.com" || d.ends_with(".youtube.com");
    match domain {
        // A host may set a cookie for itself or a parent domain only.
        Some(d) => d == "youtube.com" && is_youtube(host),
        None => is_api_host(host),
    }
}

/// The parts of a `Set-Cookie` header used here.
struct SetCookie {
    name: String,
    value: String,
    /// `Domain` attribute, lowercased, without the leading dot.
    domain: Option<String>,
    /// Max-Age <= 0, an `Expires` in the past or an empty value.
    deleted: bool,
}

impl SetCookie {
    fn parse(line: &str, now: u64) -> Option<SetCookie> {
        let mut parts = line.split(';');
        let (name, value) = parts.next()?.split_once('=')?;
        let (name, value) = (name.trim(), value.trim().trim_matches('"'));
        let valid = |s: &str| s.bytes().all(|b| b.is_ascii_graphic() && b != b',' && b != b';');
        if name.is_empty() || !valid(name) || name.contains('=') || !valid(value) {
            return None;
        }
        let (mut domain, mut max_age, mut expires) = (None, None, None);
        for attr in parts {
            let (k, v) = attr.split_once('=').unwrap_or((attr, ""));
            let v = v.trim();
            match k.trim().to_ascii_lowercase().as_str() {
                "domain" if !v.is_empty() => domain = Some(v.trim_start_matches('.').to_ascii_lowercase()),
                "max-age" => max_age = v.parse::<i64>().ok(),
                "expires" => expires = parse_cookie_date(v),
                _ => {}
            }
        }
        let deleted = value.is_empty()
            || match max_age {
                Some(age) => age <= 0,
                None => expires.is_some_and(|e| e <= now),
            };
        Some(SetCookie { name: name.to_owned(), value: value.to_owned(), domain, deleted })
    }
}

/// Unix time of a cookie `Expires` date (`Thu, 09-Dec-2027 09:00:00 GMT`).
pub fn parse_cookie_date(s: &str) -> Option<u64> {
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let (mut day, mut month, mut year, mut time) = (None, None, None, None);
    for token in s.split(|c: char| c == ' ' || c == '-' || c == ',').filter(|t| !t.is_empty()) {
        let lower = token.to_ascii_lowercase();
        if time.is_none() && token.contains(':') {
            let mut hms = token.split(':').map(|p| p.parse::<u64>().ok());
            let (h, m, s) = (hms.next()??, hms.next()??, hms.next().flatten().unwrap_or(0));
            time = (h < 24 && m < 60 && s < 61).then_some(h * 3600 + m * 60 + s);
        } else if month.is_none()
            && let Some(i) = MONTHS.iter().position(|m| lower.starts_with(m))
        {
            month = Some(i as u64 + 1);
        } else if let Ok(n) = token.parse::<u64>() {
            if day.is_none() && token.len() <= 2 && (1..=31).contains(&n) {
                day = Some(n);
            } else if year.is_none() {
                year = Some(match n {
                    0..=69 => 2000 + n,
                    70..=99 => 1900 + n,
                    n => n,
                });
            }
        }
    }
    let (day, month, year) = (day?, month?, year?);
    if !(1970..=9999).contains(&year) {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 + time.unwrap_or(0))
}

/// Days since 1970-01-01 of a proleptic Gregorian date (`year` >= 1970).
fn days_from_civil(year: u64, month: u64, day: u64) -> u64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_765_270_000; // 2025-12-09

    /// Cookie header as copied from a signed-in browser (values shortened).
    const STORED: &str = "VISITOR_INFO1_LIVE=vis1; HSID=Ah1; SSID=As1; APISID=ap1/x; SAPISID=sap1/y; \
         __Secure-1PAPISID=sap1/y; __Secure-3PAPISID=sap1/y; SID=g.a000sid; __Secure-1PSID=g.a0001p; \
         __Secure-3PSID=g.a0003p; LOGIN_INFO=AFmmF2sw:QUQ3; __Secure-1PSIDTS=sidts-OLD1; \
         __Secure-3PSIDTS=sidts-OLD3; SIDCC=AKEyXzOLD; __Secure-1PSIDCC=AKEyX1OLD; __Secure-3PSIDCC=AKEyX3OLD";

    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    /// `Set-Cookie` headers of a `youtubei/v1/browse` answer that renews the
    /// timestamp and consistency cookies (Google's attribute spelling).
    fn rotation() -> Vec<String> {
        lines(&[
            "__Secure-1PSIDTS=sidts-NEW1; expires=Thu, 09-Dec-2027 09:00:00 GMT; path=/; domain=.youtube.com; \
             Secure; HttpOnly; priority=high",
            "__Secure-3PSIDTS=sidts-NEW3; expires=Thu, 09-Dec-2027 09:00:00 GMT; path=/; domain=.youtube.com; \
             Secure; HttpOnly; priority=high; SameSite=none",
            "SIDCC=AKEyXzNEW; expires=Wed, 09-Dec-2026 09:00:00 GMT; path=/; domain=.youtube.com; priority=high",
            "__Secure-1PSIDCC=AKEyX1NEW; expires=Wed, 09-Dec-2026 09:00:00 GMT; path=/; domain=.youtube.com; \
             Secure; HttpOnly; priority=high",
            "__Secure-3PSIDCC=AKEyX3NEW; expires=Wed, 09-Dec-2026 09:00:00 GMT; path=/; domain=.youtube.com; \
             Secure; HttpOnly; priority=high; SameSite=none",
            "YSC=ysc2; Domain=.youtube.com; Path=/; Secure; HttpOnly; SameSite=none",
        ])
    }

    #[test]
    fn rotated_cookies_replace_the_stored_ones() {
        let up = merge_set_cookies(STORED, "music.youtube.com", &rotation(), NOW);
        let cookie = up.cookie.clone().expect("changed");
        let get = |n: &str| crate::auth::cookie_value(&cookie, n).map(str::to_owned);
        assert_eq!(get("__Secure-1PSIDTS").as_deref(), Some("sidts-NEW1"));
        assert_eq!(get("__Secure-3PSIDTS").as_deref(), Some("sidts-NEW3"));
        assert_eq!(get("SIDCC").as_deref(), Some("AKEyXzNEW"));
        assert_eq!(get("__Secure-3PSIDCC").as_deref(), Some("AKEyX3NEW"));
        // New cookies are added, the others are kept as they were, in order.
        assert_eq!(get("YSC").as_deref(), Some("ysc2"));
        assert_eq!(get("SAPISID").as_deref(), Some("sap1/y"));
        assert!(cookie.starts_with("VISITOR_INFO1_LIVE=vis1; HSID=Ah1; "), "{cookie}");
        assert_eq!(cookie.matches("SIDCC=").count(), 3, "no duplicates: {cookie}");
        assert!(up.session_rotated && !up.session_ended);
    }

    #[test]
    fn consistency_cookies_alone_are_not_a_rotation() {
        let only_cc = lines(&["SIDCC=AKEyXzNEW; expires=Wed, 09-Dec-2026 09:00:00 GMT; path=/; domain=.youtube.com"]);
        let up = merge_set_cookies(STORED, "music.youtube.com", &only_cc, NOW);
        assert!(up.cookie.is_some());
        assert!(!up.session_rotated && !up.session_ended);
        // The same values again: nothing to save.
        let same = lines(&["SIDCC=AKEyXzOLD; path=/; domain=.youtube.com"]);
        assert_eq!(merge_set_cookies(STORED, "music.youtube.com", &same, NOW), CookieUpdate::default());
    }

    /// What YouTube sends when the copied cookies were renewed by the browser
    /// they come from: it clears `LOGIN_INFO`.
    #[test]
    fn cleared_sign_in_cookie_ends_the_session_but_is_kept() {
        let ended = lines(&[
            "LOGIN_INFO=; Domain=.youtube.com; Expires=Thu, 01-Jan-1970 00:00:10 GMT; Path=/; Secure; HttpOnly",
            "VISITOR_INFO1_LIVE=; Domain=.youtube.com; Max-Age=0; Path=/",
        ]);
        let up = merge_set_cookies(STORED, "music.youtube.com", &ended, NOW);
        assert!(up.session_ended);
        let cookie = up.cookie.expect("VISITOR_INFO1_LIVE removed");
        assert!(cookie.contains("LOGIN_INFO=AFmmF2sw:QUQ3"), "sign-in cookies are never dropped");
        assert!(!cookie.contains("VISITOR_INFO1_LIVE"), "{cookie}");
    }

    #[test]
    fn other_domains_and_hosts_are_ignored() {
        let foreign = lines(&[
            "SID=evil; Domain=.google.com; Path=/",
            "__Secure-3PSIDTS=evil; Domain=.example.com; Path=/",
            "SIDCC=evil; Domain=www.youtube.com; Path=/",
        ]);
        assert_eq!(merge_set_cookies(STORED, "music.youtube.com", &foreign, NOW), CookieUpdate::default());
        // A response from another site never touches the YouTube cookies.
        assert_eq!(merge_set_cookies(STORED, "accounts.google.com", &rotation(), NOW), CookieUpdate::default());
        // Host-only cookies of the API hosts are fine.
        let host_only = lines(&["PREF=f6=40000000; Path=/; Secure"]);
        let up = merge_set_cookies(STORED, "music.youtube.com", &host_only, NOW);
        assert!(up.cookie.unwrap().ends_with("; PREF=f6=40000000"));
        assert_eq!(merge_set_cookies(STORED, "s.youtube.com", &host_only, NOW), CookieUpdate::default());
    }

    #[test]
    fn garbage_and_limits() {
        let junk = lines(&["", "novalue", "=x; Domain=.youtube.com", "a b=c; Domain=.youtube.com", "\u{0}=1"]);
        assert_eq!(merge_set_cookies(STORED, "music.youtube.com", &junk, NOW), CookieUpdate::default());
        let many: Vec<String> = (0..400).map(|i| format!("C{i}=v; Domain=.youtube.com")).collect();
        let up = merge_set_cookies(STORED, "music.youtube.com", &many, NOW);
        let cookie = up.cookie.unwrap();
        assert!(cookie.split("; ").count() <= MAX_COOKIES);
        assert!(cookie.len() <= MAX_HEADER_LEN);
        assert!(cookie.starts_with(STORED));
    }

    #[test]
    fn expiry_dates() {
        assert_eq!(parse_cookie_date("Thu, 01-Jan-1970 00:00:10 GMT"), Some(10));
        assert_eq!(parse_cookie_date("Wed, 09 Dec 2026 09:00:00 GMT"), Some(1_796_806_800));
        assert_eq!(parse_cookie_date("Thu, 09-Dec-27 09:00:00 GMT"), Some(1_828_342_800));
        assert_eq!(parse_cookie_date("not a date"), None);
        let future = lines(&["YSC=new; Domain=.youtube.com; Expires=Thu, 09-Dec-2027 09:00:00 GMT"]);
        assert!(merge_set_cookies(STORED, "www.youtube.com", &future, NOW).cookie.unwrap().contains("YSC=new"));
        let past = lines(&["SIDCC=x; Domain=.youtube.com; Expires=Mon, 01-Jan-1990 00:00:00 GMT"]);
        assert!(!merge_set_cookies(STORED, "www.youtube.com", &past, NOW).cookie.unwrap().contains("SIDCC=AKEyXzOLD"));
    }
}
