//! Resolver chain: tries resolvers in order until one succeeds.

use crate::sync::Mutex;
use gengfi_model::paths::write_atomic;
use gengfi_model::service::StreamResolver;
use gengfi_model::time::now_ms;
use gengfi_model::{ErrorKind, GengfiError, Result, StreamInfo, StreamPreferences, VideoId};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

/// A resolver whose streams the media server refuses comes after the others
/// for this long: as long as an address lasts.
const REFUSED_FOR_MS: u64 = 6 * 3600 * 1000;
/// File name of what [`ChainResolver::remembered_in`] keeps in the data directory.
pub const REFUSED_FILE_NAME: &str = "refused_streams.json";

/// Tries each resolver in order. Moves on to the next one on `Unavailable`,
/// `Parse`, `Network` and `Http` errors; any other error (e.g. `NotFound`) stops
/// the chain. When every resolver fails the errors are aggregated.
///
/// A resolver may also answer with addresses that the media server refuses
/// (see `docs/research/FINDINGS.md`): told so, the chain tries the others first.
pub struct ChainResolver {
    resolvers: Vec<Arc<dyn StreamResolver>>,
    /// When a stream of each resolver was last refused (Unix time, ms).
    refused: Mutex<Vec<Option<u64>>>,
    /// Where the refusals are kept for the next start.
    file: Option<PathBuf>,
}

impl ChainResolver {
    /// Chain over `resolvers` (in priority order).
    pub fn new(resolvers: Vec<Arc<dyn StreamResolver>>) -> Self {
        let refused = Mutex::new(vec![None; resolvers.len()]);
        Self { resolvers, refused, file: None }
    }

    /// Keeps the refusals in `file`, and takes up those of the last run: the
    /// media server refuses the same visitor again after a restart.
    pub fn remembered_in(mut self, file: PathBuf) -> Self {
        let kept: BTreeMap<String, u64> =
            std::fs::read(&file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        *self.refused.lock() = self.resolvers.iter().map(|r| kept.get(r.name()).copied()).collect();
        self.file = Some(file);
        self
    }

    /// Best effort: without the file, the next start finds out by itself.
    fn save(&self, refused: &[Option<u64>]) {
        let Some(file) = &self.file else { return };
        let kept: BTreeMap<&str, u64> =
            self.resolvers.iter().zip(refused).filter_map(|(r, at)| Some((r.name(), (*at)?))).collect();
        let saved = serde_json::to_vec(&kept).map_err(Into::into).and_then(|bytes| write_atomic(file, &bytes));
        if let Err(e) = saved {
            tracing::debug!("refused streams not saved: {e}");
        }
    }

    /// The resolvers in the order to try them at `now`: those refused lately
    /// come last, the oldest refusal first.
    fn order(&self, now: u64) -> Vec<&Arc<dyn StreamResolver>> {
        let refused = self.refused.lock();
        let lately = |at: &Option<u64>| at.filter(|at| lasts(*at, now));
        let mut order: Vec<_> = self.resolvers.iter().zip(refused.iter().map(lately)).collect();
        order.sort_by_key(|(_, at)| *at);
        order.into_iter().map(|(resolver, _)| resolver).collect()
    }

    /// Names of the chained resolvers, in the order they are tried now.
    pub fn names(&self) -> Vec<String> {
        self.order(now_ms()).iter().map(|r| r.name().to_owned()).collect()
    }
}

/// Whether a refusal of `at` still counts at `now`. One from the future (the
/// clock was set back) doesn't, but for the moment `refused` may add.
fn lasts(at: u64, now: u64) -> bool {
    at <= now + 1000 && now.saturating_sub(at) < REFUSED_FOR_MS
}

fn skippable(kind: ErrorKind) -> bool {
    matches!(kind, ErrorKind::Unavailable | ErrorKind::Parse | ErrorKind::Network | ErrorKind::Http)
}

impl StreamResolver for ChainResolver {
    fn name(&self) -> &str {
        "chain"
    }

    fn resolve(&self, id: &VideoId, prefs: &StreamPreferences) -> Result<StreamInfo> {
        let mut errors: Vec<(String, GengfiError)> = Vec::new();
        for r in self.order(now_ms()) {
            match r.resolve(id, prefs) {
                Ok(s) => {
                    if !errors.is_empty() {
                        tracing::debug!(video = %id.as_str(), resolver = r.name(), "resolved after {} failure(s)", errors.len());
                    }
                    return Ok(s);
                }
                Err(e) if skippable(e.kind) => {
                    tracing::debug!(video = %id.as_str(), resolver = r.name(), "resolver failed: {e}");
                    errors.push((r.name().to_owned(), e));
                }
                Err(e) => return Err(e),
            }
        }
        if errors.is_empty() {
            return Err(GengfiError::unsupported("no stream resolver configured"));
        }
        // Prefer reporting "unavailable" (content problem) over transport noise.
        let kind = if errors.iter().any(|(_, e)| e.kind == ErrorKind::Unavailable) {
            ErrorKind::Unavailable
        } else {
            errors.last().map(|(_, e)| e.kind).unwrap_or(ErrorKind::Unavailable)
        };
        let message = errors.iter().map(|(name, e)| format!("{name}: {}", e.message)).collect::<Vec<_>>().join("; ");
        Err(GengfiError::new(kind, message))
    }

    fn refused(&self, stream: &StreamInfo) {
        if let Some(i) = self.resolvers.iter().position(|r| r.name() == stream.resolver) {
            tracing::warn!(resolver = %stream.resolver, "the media server refuses its streams: trying the others first");
            let now = now_ms();
            let mut refused = self.refused.lock();
            // After the others, even within the same millisecond.
            let last = refused.iter().flatten().filter(|at| lasts(**at, now)).max();
            refused[i] = Some(last.map_or(now, |last| now.max(last + 1)));
            self.save(&refused);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::Mutex;

    struct Fake {
        name: &'static str,
        result: Result<StreamInfo>,
        calls: Mutex<u32>,
    }

    impl StreamResolver for Fake {
        fn name(&self) -> &str {
            self.name
        }
        fn resolve(&self, _: &VideoId, _: &StreamPreferences) -> Result<StreamInfo> {
            *self.calls.lock() += 1;
            self.result.clone()
        }
    }

    fn fake(name: &'static str, result: Result<StreamInfo>) -> Arc<Fake> {
        Arc::new(Fake { name, result, calls: Mutex::new(0) })
    }

    #[test]
    fn falls_through_and_aggregates() {
        let a = fake("a", Err(GengfiError::unavailable("age")));
        let b = fake("b", Err(GengfiError::network("down")));
        let ok = fake("c", Ok(StreamInfo { resolver: "c".into(), ..Default::default() }));
        let chain = ChainResolver::new(vec![a.clone(), b.clone(), ok.clone()]);
        assert_eq!(chain.resolve(&VideoId::new("x"), &StreamPreferences::default()).unwrap().resolver, "c");
        assert_eq!(chain.names(), ["a", "b", "c"]);

        let chain = ChainResolver::new(vec![a.clone(), b.clone()]);
        let e = chain.resolve(&VideoId::new("x"), &StreamPreferences::default()).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Unavailable);
        assert_eq!(e.message, "a: age; b: down");
    }

    fn stream_of(name: &str) -> StreamInfo {
        StreamInfo { resolver: name.into(), ..Default::default() }
    }

    fn answers(chain: &ChainResolver) -> String {
        chain.resolve(&VideoId::new("x"), &StreamPreferences::default()).unwrap().resolver
    }

    /// YouTube hands out addresses that stop after 1 MiB (HTTP 403) to some
    /// clients, for a while.
    #[test]
    fn a_resolver_whose_streams_are_refused_comes_last() {
        let ok = |name| fake(name, Ok(stream_of(name)));
        let chain = ChainResolver::new(vec![ok("a"), ok("b"), ok("c")]);
        assert_eq!(answers(&chain), "a");
        chain.refused(&stream_of("a"));
        assert_eq!(answers(&chain), "b");
        chain.refused(&stream_of("b"));
        assert_eq!(answers(&chain), "c");
        // All of them: the one refused the longest ago may work again.
        chain.refused(&stream_of("c"));
        assert_eq!(answers(&chain), "a");
        chain.refused(&stream_of("a"));
        assert_eq!(answers(&chain), "b");
    }

    #[test]
    fn a_refused_resolver_still_helps_when_the_others_fail() {
        let down = fake("b", Err(GengfiError::network("down")));
        let chain = ChainResolver::new(vec![fake("a", Ok(stream_of("a"))), down.clone()]);
        chain.refused(&stream_of("a"));
        assert_eq!(answers(&chain), "a");
        assert_eq!(*down.calls.lock(), 1, "asked first");
    }

    #[test]
    fn a_refusal_is_forgotten_after_a_while() {
        let chain = ChainResolver::new(vec![fake("a", Ok(stream_of("a"))), fake("b", Ok(stream_of("b")))]);
        chain.refused(&stream_of("a"));
        let first = |at| chain.order(at)[0].name().to_owned();
        assert_eq!(first(now_ms()), "b");
        assert_eq!(first(now_ms() + REFUSED_FOR_MS), "a");
    }

    /// The visitor data outlives the app, so does the refusal: the first song
    /// after a restart must not stumble again.
    #[test]
    fn a_refusal_is_remembered_after_a_restart() {
        let file = std::env::temp_dir().join(format!("gengfi-chain-{}", std::process::id())).join(REFUSED_FILE_NAME);
        let _ = std::fs::remove_file(&file);
        let start = |names: &[&'static str]| {
            ChainResolver::new(names.iter().map(|n| fake(n, Ok(stream_of(n))) as Arc<dyn StreamResolver>).collect())
                .remembered_in(file.clone())
        };
        assert_eq!(answers(&start(&["a", "b", "c"])), "a", "no file yet");
        start(&["a", "b", "c"]).refused(&stream_of("a"));
        let again = start(&["a", "b", "c"]);
        assert_eq!(again.names(), ["b", "c", "a"]);
        // The ones of the last run are kept along with the new ones.
        again.refused(&stream_of("b"));
        assert_eq!(start(&["a", "b", "c"]).names(), ["c", "a", "b"]);
        // By name: another list of resolvers changes nothing.
        assert_eq!(start(&["b", "c"]).names(), ["c", "b"]);

        let write = |text: String| std::fs::write(&file, text).unwrap();
        write(format!(r#"{{"a":{}}}"#, now_ms() - REFUSED_FOR_MS));
        assert_eq!(answers(&start(&["a", "b"])), "a", "too old");
        write(format!(r#"{{"a":{}}}"#, now_ms() + 60_000));
        assert_eq!(answers(&start(&["a", "b"])), "a", "the clock was set back");
        write("nonsense".into());
        assert_eq!(answers(&start(&["a", "b"])), "a");
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    /// Copies kept offline, for instance.
    #[test]
    fn a_refused_stream_of_nobody_changes_nothing() {
        let chain = ChainResolver::new(vec![fake("a", Ok(stream_of("a"))), fake("b", Ok(stream_of("b")))]);
        chain.refused(&stream_of("offline"));
        chain.refused(&stream_of(""));
        assert_eq!(answers(&chain), "a");
    }

    #[test]
    fn stops_on_not_found_and_empty_chain() {
        let nf = fake("nf", Err(GengfiError::not_found("gone")));
        let next = fake("next", Ok(StreamInfo::default()));
        let chain = ChainResolver::new(vec![nf, next.clone()]);
        let e = chain.resolve(&VideoId::new("x"), &StreamPreferences::default()).unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound);
        assert_eq!(*next.calls.lock(), 0);
        let empty = ChainResolver::new(Vec::new());
        assert_eq!(
            empty.resolve(&VideoId::new("x"), &StreamPreferences::default()).unwrap_err().kind,
            ErrorKind::Unsupported
        );
    }
}
