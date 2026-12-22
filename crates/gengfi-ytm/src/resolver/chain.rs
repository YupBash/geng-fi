//! Resolver chain: tries resolvers in order until one succeeds.

use crate::sync::Mutex;
use gengfi_model::service::StreamResolver;
use gengfi_model::{ErrorKind, GengfiError, Result, StreamInfo, StreamPreferences, VideoId};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A resolver whose streams the media server refuses comes after the others
/// for this long: as long as an address lasts.
const REFUSED_FOR: Duration = Duration::from_secs(6 * 3600);

/// Tries each resolver in order. Moves on to the next one on `Unavailable`,
/// `Parse`, `Network` and `Http` errors; any other error (e.g. `NotFound`) stops
/// the chain. When every resolver fails the errors are aggregated.
///
/// A resolver may also answer with addresses that the media server refuses
/// (see `docs/research/FINDINGS.md`): told so, the chain tries the others first.
pub struct ChainResolver {
    resolvers: Vec<Arc<dyn StreamResolver>>,
    /// When a stream of each resolver was last refused.
    refused: Mutex<Vec<Option<Instant>>>,
}

impl ChainResolver {
    /// Chain over `resolvers` (in priority order).
    pub fn new(resolvers: Vec<Arc<dyn StreamResolver>>) -> Self {
        let refused = Mutex::new(vec![None; resolvers.len()]);
        Self { resolvers, refused }
    }

    /// The resolvers in the order to try them at `now`: those refused lately
    /// come last, the oldest refusal first.
    fn order(&self, now: Instant) -> Vec<&Arc<dyn StreamResolver>> {
        let refused = self.refused.lock();
        let lately = |at: &Option<Instant>| at.filter(|at| now.duration_since(*at) < REFUSED_FOR);
        let mut order: Vec<_> = self.resolvers.iter().zip(refused.iter().map(lately)).collect();
        order.sort_by_key(|(_, at)| *at);
        order.into_iter().map(|(resolver, _)| resolver).collect()
    }

    /// Names of the chained resolvers, in the order they are tried now.
    pub fn names(&self) -> Vec<String> {
        self.order(Instant::now()).iter().map(|r| r.name().to_owned()).collect()
    }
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
        for r in self.order(Instant::now()) {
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
            self.refused.lock()[i] = Some(Instant::now());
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
        assert_eq!(first(Instant::now()), "b");
        assert_eq!(first(Instant::now() + REFUSED_FOR), "a");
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
