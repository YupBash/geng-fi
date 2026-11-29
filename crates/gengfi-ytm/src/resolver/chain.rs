//! Resolver chain: tries resolvers in order until one succeeds.

use gengfi_model::service::StreamResolver;
use gengfi_model::{ErrorKind, GengfiError, Result, StreamInfo, StreamPreferences, VideoId};
use std::sync::Arc;

/// Tries each resolver in order. Moves on to the next one on `Unavailable`,
/// `Parse`, `Network` and `Http` errors; any other error (e.g. `NotFound`) stops
/// the chain. When every resolver fails the errors are aggregated.
pub struct ChainResolver {
    resolvers: Vec<Arc<dyn StreamResolver>>,
}

impl ChainResolver {
    /// Chain over `resolvers` (in priority order).
    pub fn new(resolvers: Vec<Arc<dyn StreamResolver>>) -> Self {
        Self { resolvers }
    }

    /// Names of the chained resolvers.
    pub fn names(&self) -> Vec<String> {
        self.resolvers.iter().map(|r| r.name().to_owned()).collect()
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
        for r in &self.resolvers {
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
        let message = errors
            .iter()
            .map(|(name, e)| format!("{name}: {}", e.message))
            .collect::<Vec<_>>()
            .join("; ");
        Err(GengfiError::new(kind, message))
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

    #[test]
    fn stops_on_not_found_and_empty_chain() {
        let nf = fake("nf", Err(GengfiError::not_found("gone")));
        let next = fake("next", Ok(StreamInfo::default()));
        let chain = ChainResolver::new(vec![nf, next.clone()]);
        let e = chain.resolve(&VideoId::new("x"), &StreamPreferences::default()).unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound);
        assert_eq!(*next.calls.lock(), 0);
        let empty = ChainResolver::new(Vec::new());
        assert_eq!(empty.resolve(&VideoId::new("x"), &StreamPreferences::default()).unwrap_err().kind, ErrorKind::Unsupported);
    }
}
