//! Download thread: fetches byte ranges with ureq into the sparse file.

use super::{AudioCache, Shared, State};
use gengfi_model::{ErrorKind, GengfiError};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Network attempts per range before the download fails.
const MAX_ATTEMPTS: u32 = 3;
/// First retry delay (doubled for each further attempt).
const BACKOFF_BASE: Duration = Duration::from_millis(300);
/// Longest retry delay.
const BACKOFF_MAX: Duration = Duration::from_secs(2);
/// A lost connection is tried again for at least this long: a Wi-Fi drop then
/// goes unheard while buffered audio plays.
const OUTAGE_BUDGET: Duration = Duration::from_secs(20);
/// Size of the copy buffer between the socket and the file.
const COPY_BUF: usize = 32 * 1024;

/// Everything the download thread needs.
pub(crate) struct Job {
    pub shared: Arc<Shared>,
    pub agent: ureq::Agent,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub chunk: u64,
    /// Destination in the persistent cache: `(cache, key, extension)`.
    pub cache: Option<(Arc<AudioCache>, String, String)>,
}

/// The proxy for a download: `configured` (`[youtube] proxy`) when set, else
/// the system's proxy variables. The YouTube client picks the same way
/// (gengfi-ytm's transport): a stream URL is tied to the address that asked
/// for it, and a download from another one gets HTTP 403.
pub(crate) fn pick_proxy(configured: Option<&str>) -> Option<ureq::Proxy> {
    match configured.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => match ureq::Proxy::new(p) {
            Ok(proxy) => Some(proxy),
            Err(e) => {
                tracing::warn!("invalid proxy {p:?} ({e}): audio downloads go direct");
                None
            }
        },
        None => ureq::Proxy::try_from_env(),
    }
}

/// HTTP agent for media downloads: native TLS (SChannel), status codes as
/// values, an idle-read timeout so a stalled CDN connection is retried, and
/// the YouTube requests' proxy (see [`pick_proxy`]).
pub(crate) fn make_agent(proxy: Option<&str>) -> ureq::Agent {
    // Windows certificate store: ureq defaults to the bundled WebPki roots, which are
    // not compiled in (SChannel then rejects every chain).
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .proxy(pick_proxy(proxy))
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(15)))
        .timeout_per_read(Some(Duration::from_secs(15)))
        .max_redirects(5)
        .build()
        .into()
}

enum FetchError {
    /// Transient answer (5xx, 429): retry with backoff.
    Retry(GengfiError),
    /// No answer at all: retry with backoff for up to [`OUTAGE_BUDGET`].
    Offline(GengfiError),
    /// Permanent failure (expired URL, 4xx, disk error).
    Fatal(GengfiError),
    Cancelled,
}

/// What to fetch next.
enum Next {
    Range(u64, u64),
    /// No range support (or unknown length): fetch the whole resource.
    Whole,
    Done,
}

/// Thread entry point.
pub(crate) fn run(job: Job) {
    let path = job.shared.state.lock().path.clone();
    let mut file = match OpenOptions::new().write(true).open(&path) {
        Ok(f) => f,
        Err(e) => return fail(&job.shared, GengfiError::io(format!("cannot open {}: {e}", path.display()))),
    };
    let mut buf = vec![0u8; COPY_BUF];
    let mut ranges_supported = true;
    let mut failures = 0u32;
    let mut failing_since = Instant::now();
    loop {
        if job.shared.is_cancelled() {
            return;
        }
        let next = next_fetch(&mut job.shared.state.lock(), job.chunk, ranges_supported);
        let result = match next {
            Next::Done => break,
            Next::Range(start, end) => fetch(&job, &mut file, Some((start, end)), &mut buf, &mut ranges_supported),
            Next::Whole => fetch(&job, &mut file, None, &mut buf, &mut ranges_supported),
        };
        let offline = matches!(result, Err(FetchError::Offline(_)));
        match result {
            Ok(n) if n > 0 => failures = 0,
            Ok(_) => {
                failures += 1;
                if failures >= MAX_ATTEMPTS {
                    return fail(&job.shared, GengfiError::network("server returned no data"));
                }
            }
            Err(FetchError::Cancelled) => return,
            Err(FetchError::Fatal(e)) => return fail(&job.shared, e),
            Err(FetchError::Retry(e) | FetchError::Offline(e)) => {
                if failures == 0 {
                    failing_since = Instant::now();
                }
                failures += 1;
                if failures >= MAX_ATTEMPTS && (!offline || failing_since.elapsed() >= OUTAGE_BUDGET) {
                    return fail(&job.shared, e);
                }
                tracing::debug!(error = %e, attempt = failures, "audio download: retrying");
                let until = Instant::now() + (BACKOFF_BASE * 2u32.pow((failures - 1).min(8))).min(BACKOFF_MAX);
                let mut st = job.shared.state.lock();
                // Readers notify the condition too: they do not shorten the delay.
                while !job.shared.is_cancelled() && !job.shared.cond.wait_until(&mut st, until).timed_out() {}
            }
        }
    }
    drop(file);
    finish(&job);
}

/// Picks the next byte range: the first missing byte at/after the priority or
/// reader position, wrapping around to fill holes before it.
fn next_fetch(st: &mut State, chunk: u64, ranges_supported: bool) -> Next {
    let Some(total) = st.total else {
        return if ranges_supported { Next::Range(0, chunk) } else { Next::Whole };
    };
    if st.ranges.is_complete(total) {
        return Next::Done;
    }
    if !ranges_supported {
        return Next::Whole;
    }
    let target = st.priority.take().unwrap_or(st.reader_pos).min(total);
    let mut start = st.ranges.next_missing(target);
    if start >= total {
        start = st.ranges.next_missing(0);
    }
    let mut end = (start + chunk).min(total);
    if let Some(next) = st.ranges.next_covered_start(start) {
        end = end.min(next);
    }
    Next::Range(start, end)
}

/// Performs one request and streams its body into the file. Returns the number
/// of bytes written.
fn fetch(
    job: &Job,
    file: &mut File,
    range: Option<(u64, u64)>,
    buf: &mut [u8],
    ranges_supported: &mut bool,
) -> Result<u64, FetchError> {
    let mut req = job.agent.get(&job.url);
    for (k, v) in &job.headers {
        req = req.header(k.as_str(), v.as_str());
    }
    req = req.header("Accept-Encoding", "identity");
    if let Some((start, end)) = range {
        req = req.header("Range", format!("bytes={start}-{}", end.saturating_sub(1)));
    }
    let resp = req.call().map_err(classify_ureq)?;
    let status = resp.status().as_u16();
    let header = |name: &str| resp.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let offset = match status {
        206 => {
            let cr = header("content-range").unwrap_or_default();
            let (first, total) = parse_content_range(&cr)
                .ok_or_else(|| FetchError::Fatal(GengfiError::parse(format!("bad Content-Range: {cr:?}"))))?;
            if let Some(total) = total {
                let mut st = job.shared.state.lock();
                if st.total != Some(total) {
                    job.shared.set_total(&mut st, total);
                    job.shared.cond.notify_all();
                }
            }
            first
        }
        200 => {
            if range.is_some() {
                tracing::debug!("audio download: server ignores Range, fetching whole body");
            }
            *ranges_supported = false;
            let len = header("content-length").and_then(|v| v.trim().parse::<u64>().ok());
            let mut st = job.shared.state.lock();
            if let Some(len) = len
                && st.total != Some(len)
            {
                job.shared.set_total(&mut st, len);
                job.shared.cond.notify_all();
            }
            0
        }
        403 | 410 => {
            return Err(FetchError::Fatal(GengfiError::new(
                ErrorKind::StreamExpired,
                format!("HTTP {status} from media server (URL expired)"),
            )));
        }
        416 => {
            let st = job.shared.state.lock();
            return match (range, st.total) {
                (Some((start, _)), Some(total)) if start >= total => Ok(0),
                _ => Err(FetchError::Fatal(GengfiError::http(416, "range not satisfiable"))),
            };
        }
        404 => return Err(FetchError::Fatal(GengfiError::not_found("media URL returned 404"))),
        429 => return Err(FetchError::Retry(GengfiError::new(ErrorKind::RateLimited, "HTTP 429"))),
        500..=599 => return Err(FetchError::Retry(GengfiError::http(status, "media server error"))),
        _ => return Err(FetchError::Fatal(GengfiError::http(status, "unexpected media response"))),
    };

    let mut body = resp.into_body().into_reader();
    file.seek(SeekFrom::Start(offset))
        .map_err(|e| FetchError::Fatal(GengfiError::io(format!("seek in partial file: {e}"))))?;
    let mut pos = offset;
    loop {
        let n = match body.read(buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                let err = GengfiError::network(format!("reading media body: {e}"));
                // Progress is kept; the next request resumes from the first missing byte.
                return if pos > offset { Ok(pos - offset) } else { Err(FetchError::Offline(err)) };
            }
        };
        file.write_all(&buf[..n])
            .map_err(|e| FetchError::Fatal(GengfiError::io(format!("writing partial file: {e}"))))?;
        let end = pos + n as u64;
        let mut st = job.shared.state.lock();
        st.ranges.insert(pos, end);
        job.shared.downloaded.store(st.ranges.covered_len(), Ordering::Relaxed);
        pos = end;
        job.shared.cond.notify_all();
        if job.shared.is_cancelled() {
            return Err(FetchError::Cancelled);
        }
        if *ranges_supported
            && let Some(p) = st.priority
            && st.ranges.covered_end(p).is_none()
            && (p < offset || p >= pos + job.chunk)
        {
            // A reader jumped elsewhere: drop this request and fetch its position first.
            return Ok(pos - offset);
        }
    }
    if range.is_none() {
        // Whole-body download: its end is the end of the stream.
        let mut st = job.shared.state.lock();
        if st.total.is_none_or(|t| t != pos) && pos > 0 {
            job.shared.set_total(&mut st, pos);
        }
        job.shared.cond.notify_all();
    }
    Ok(pos - offset)
}

/// Parses `bytes a-b/total` (total may be `*`). Returns `(a, total)`.
pub(crate) fn parse_content_range(v: &str) -> Option<(u64, Option<u64>)> {
    let rest = v.trim().strip_prefix("bytes")?.trim_start();
    let (span, total) = rest.split_once('/')?;
    let (first, last) = span.trim().split_once('-')?;
    let first: u64 = first.trim().parse().ok()?;
    let last: u64 = last.trim().parse().ok()?;
    if last < first {
        return None;
    }
    let total = match total.trim() {
        "*" => None,
        t => Some(t.parse::<u64>().ok()?),
    };
    Some((first, total))
}

fn classify_ureq(e: ureq::Error) -> FetchError {
    use ureq::Error as E;
    match e {
        E::BadUri(_) | E::RequireHttpsOnly(_) | E::TlsRequired | E::InvalidProxyUrl => {
            FetchError::Fatal(GengfiError::invalid(format!("bad media URL: {e}")))
        }
        E::TooManyRedirects | E::RedirectFailed => FetchError::Fatal(GengfiError::network(e.to_string())),
        other => FetchError::Offline(GengfiError::network(other.to_string())),
    }
}

fn fail(shared: &Shared, e: GengfiError) {
    tracing::debug!(error = %e, "audio download failed");
    let mut st = shared.state.lock();
    st.error = Some(e);
    shared.cond.notify_all();
}

/// Marks the download complete and moves the file into the cache.
fn finish(job: &Job) {
    let mut st = job.shared.state.lock();
    if let Some((cache, key, ext)) = &job.cache {
        match cache.insert(&st.path, key, ext) {
            Ok(path) => {
                st.path = path;
                st.persisted = true;
            }
            Err(e) => tracing::warn!(error = %e, "audio cache: cannot store download"),
        }
    }
    st.complete = true;
    job.shared.cond.notify_all();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The downloads take `[youtube] proxy` when set, else the system's
    /// variables, like the YouTube client: a URL fetched from another
    /// address than the one that asked for it gets HTTP 403.
    #[test]
    fn downloads_take_youtubes_proxy() {
        let agent = make_agent(Some("http://127.0.0.1:8899"));
        let proxy = agent.config().proxy().expect("the configured proxy");
        assert_eq!((proxy.host(), proxy.port()), ("127.0.0.1", 8899));
        let from_env = |p: Option<ureq::Proxy>| p.map(|p| (p.host().to_owned(), p.port()));
        let system = from_env(ureq::Proxy::try_from_env());
        assert_eq!(from_env(pick_proxy(None)), system);
        assert_eq!(from_env(pick_proxy(Some("  "))), system);
        assert!(pick_proxy(Some("::not a proxy::")).is_none());
    }

    #[test]
    fn content_range() {
        assert_eq!(parse_content_range("bytes 0-99/1000"), Some((0, Some(1000))));
        assert_eq!(parse_content_range("bytes 500-999/*"), Some((500, None)));
        assert_eq!(parse_content_range("bytes 9-1/10"), None);
        assert_eq!(parse_content_range("items 0-1/2"), None);
        assert_eq!(parse_content_range(""), None);
    }

    fn state(total: Option<u64>) -> State {
        State {
            ranges: super::super::RangeSet::new(),
            total,
            reader_pos: 0,
            priority: None,
            error: None,
            complete: false,
            path: "x".into(),
            persisted: false,
        }
    }

    #[test]
    fn next_fetch_order() {
        let mut st = state(None);
        assert!(matches!(next_fetch(&mut st, 100, true), Next::Range(0, 100)));
        assert!(matches!(next_fetch(&mut st, 100, false), Next::Whole));
        let mut st = state(Some(1000));
        st.ranges.insert(0, 300);
        assert!(matches!(next_fetch(&mut st, 100, true), Next::Range(300, 400)));
        // Priority jump, bounded by the next downloaded range.
        st.ranges.insert(650, 1000);
        st.priority = Some(600);
        assert!(matches!(next_fetch(&mut st, 100, true), Next::Range(600, 650)));
        assert_eq!(st.priority, None);
        // Reader near the end: wrap around to the first hole.
        st.reader_pos = 900;
        assert!(matches!(next_fetch(&mut st, 100, true), Next::Range(300, 400)));
        st.ranges.insert(300, 650);
        assert!(matches!(next_fetch(&mut st, 100, true), Next::Done));
    }
}
