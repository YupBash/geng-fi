//! Runs [`Extension`]s, each on its own thread, isolated from the player and
//! from each other: every hook runs under `catch_unwind`, a panicking or failing
//! extension is marked `failed` and stopped without affecting the others.

use crate::bus::Subscription;
use crate::engine::EngineHandle;
use crossbeam_channel::{Receiver, Sender, TrySendError, select};
use gengfi_model::diagnostics::{ExtensionState, ExtensionStatus};
use gengfi_model::{GengfiError, Result};
use gengfi_plugin::{ExtHttpRequest, ExtHttpResponse, Extension, ExtensionContext, ExtensionManifest, Host};
use parking_lot::Mutex;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Maximum time an HTTP request waits for the extension's answer.
pub const HTTP_TIMEOUT: Duration = Duration::from_secs(5);
/// Maximum time [`ExtensionHost::stop_all`] waits for all threads.
pub const STOP_TIMEOUT: Duration = Duration::from_secs(3);
/// Pending HTTP requests per extension.
const HTTP_QUEUE: usize = 16;
/// Shortest accepted tick interval.
const MIN_TICK: Duration = Duration::from_millis(10);

/// Produces event subscriptions with a drop counter (e.g. [`EngineHandle::subscribe_counted`]).
pub type EventSource = Arc<dyn Fn() -> Subscription + Send + Sync>;

struct HttpCall {
    request: ExtHttpRequest,
    reply: Sender<Option<ExtHttpResponse>>,
}

struct Entry {
    manifest: ExtensionManifest,
    extension: Option<Box<dyn Extension>>,
    config: serde_json::Value,
    status: Arc<Mutex<ExtensionStatus>>,
    dropped: Arc<AtomicU64>,
    http_tx: Option<Sender<HttpCall>>,
    stop_tx: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

/// Registry and runner of extensions.
#[derive(Default)]
pub struct ExtensionHost {
    entries: Mutex<Vec<Entry>>,
    event_source: Mutex<Option<EventSource>>,
}

impl ExtensionHost {
    pub fn new() -> Self {
        Self::default()
    }

    /// Uses `source` instead of [`Host::subscribe`] for event subscriptions, which
    /// makes per-extension `events_dropped` accurate.
    pub fn set_event_source(&self, source: EventSource) {
        *self.event_source.lock() = Some(source);
    }

    /// Convenience: subscribe through the engine's bus.
    pub fn use_engine_events(&self, engine: &EngineHandle) {
        let engine = engine.clone();
        self.set_event_source(Arc::new(move || engine.subscribe_counted()));
    }

    /// Registers an extension with its config table. Ids must be unique and
    /// made of `[a-z0-9_-]`.
    pub fn register(&self, extension: Box<dyn Extension>, config: serde_json::Value, enabled: bool) -> Result<()> {
        let manifest = catch_unwind(AssertUnwindSafe(|| extension.manifest()))
            .map_err(|_| GengfiError::invalid("extension manifest() panicked"))?;
        let valid_id = !manifest.id.is_empty()
            && manifest.id.len() <= 64
            && manifest.id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
        if !valid_id {
            return Err(GengfiError::invalid(format!("invalid extension id {:?}", manifest.id)));
        }
        let mut entries = self.entries.lock();
        if entries.iter().any(|e| e.manifest.id == manifest.id) {
            return Err(GengfiError::invalid(format!("extension {:?} registered twice", manifest.id)));
        }
        let status = ExtensionStatus {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            version: manifest.version.clone(),
            description: manifest.description.clone(),
            state: if enabled { ExtensionState::Registered } else { ExtensionState::Disabled },
            events_dropped: 0,
            last_error: None,
        };
        entries.push(Entry {
            manifest,
            extension: enabled.then_some(extension),
            config,
            status: Arc::new(Mutex::new(status)),
            dropped: Arc::new(AtomicU64::new(0)),
            http_tx: None,
            stop_tx: None,
            thread: None,
        });
        Ok(())
    }

    /// Starts every enabled, not yet started extension on its own thread.
    pub fn start_all(&self, host: Arc<dyn Host>) {
        let source = self.event_source.lock().clone();
        let data_root = host.paths().extensions_data_dir();
        let mut entries = self.entries.lock();
        for entry in entries.iter_mut() {
            let Some(extension) = entry.extension.take() else { continue };
            let id = entry.manifest.id.clone();
            let subscription = match &source {
                Some(src) => src(),
                None => Subscription { receiver: host.subscribe(), dropped: Arc::new(AtomicU64::new(0)) },
            };
            entry.dropped = subscription.dropped.clone();
            let ctx = ExtensionContext::new(host.clone(), id.clone(), entry.config.clone(), data_root.join(&id));
            let (http_tx, http_rx) = crossbeam_channel::bounded(HTTP_QUEUE);
            let (stop_tx, stop_rx) = crossbeam_channel::bounded(1);
            let status = entry.status.clone();
            let spawned = std::thread::Builder::new()
                .name(format!("ext-{id}"))
                .spawn(move || run_extension(extension, ctx, subscription.receiver, http_rx, stop_rx, status));
            match spawned {
                Ok(handle) => {
                    entry.thread = Some(handle);
                    entry.http_tx = Some(http_tx);
                    entry.stop_tx = Some(stop_tx);
                }
                Err(e) => set_failed(&entry.status, format!("cannot spawn thread: {e}")),
            }
        }
    }

    /// Status of every registered extension.
    pub fn statuses(&self) -> Vec<ExtensionStatus> {
        self.entries
            .lock()
            .iter()
            .map(|e| {
                let mut s = e.status.lock().clone();
                s.events_dropped = e.dropped.load(Ordering::Relaxed);
                s
            })
            .collect()
    }

    /// Forwards an HTTP request to the extension thread and waits (at most
    /// [`HTTP_TIMEOUT`]) for its answer. `None` from the hook becomes a 404.
    pub fn http(&self, id: &str, request: ExtHttpRequest) -> Result<ExtHttpResponse> {
        let tx = {
            let entries = self.entries.lock();
            let entry = entries
                .iter()
                .find(|e| e.manifest.id == id)
                .ok_or_else(|| GengfiError::not_found(format!("extension {id:?}")))?;
            if entry.status.lock().state != ExtensionState::Running {
                return Err(GengfiError::unavailable(format!("extension {id:?} is not running")));
            }
            entry.http_tx.clone().ok_or_else(|| GengfiError::unavailable(format!("extension {id:?} is not running")))?
        };
        let (reply, answer) = crossbeam_channel::bounded(1);
        match tx.try_send(HttpCall { request, reply }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                return Err(GengfiError::new(
                    gengfi_model::ErrorKind::RateLimited,
                    format!("extension {id:?} is busy"),
                ));
            }
            Err(TrySendError::Disconnected(_)) => {
                return Err(GengfiError::unavailable(format!("extension {id:?} stopped")));
            }
        }
        match answer.recv_timeout(HTTP_TIMEOUT) {
            Ok(Some(resp)) => Ok(resp),
            Ok(None) => Ok(ExtHttpResponse::not_found()),
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                Err(GengfiError::network(format!("extension {id:?} did not answer in time")))
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                Err(GengfiError::unavailable(format!("extension {id:?} failed while handling the request")))
            }
        }
    }

    /// Asks every extension to stop and joins the threads (bounded by
    /// [`STOP_TIMEOUT`] overall; stragglers are detached and reported).
    pub fn stop_all(&self) {
        let mut running: Vec<(JoinHandle<()>, Arc<Mutex<ExtensionStatus>>)> = Vec::new();
        {
            let mut entries = self.entries.lock();
            for entry in entries.iter_mut() {
                entry.http_tx = None;
                if let Some(stop) = entry.stop_tx.take() {
                    let _ = stop.try_send(());
                }
                if let Some(handle) = entry.thread.take() {
                    running.push((handle, entry.status.clone()));
                }
            }
        }
        let deadline = Instant::now() + STOP_TIMEOUT;
        for (handle, status) in running {
            while !handle.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if handle.is_finished() {
                let _ = handle.join();
            } else {
                let mut s = status.lock();
                s.last_error = Some("did not stop in time".into());
                tracing::warn!("extension {} did not stop in time", s.id);
            }
        }
    }
}

fn set_failed(status: &Mutex<ExtensionStatus>, error: String) {
    let mut s = status.lock();
    tracing::warn!("extension {} failed: {error}", s.id);
    s.state = ExtensionState::Failed;
    s.last_error = Some(error);
}

fn panic_text(p: Box<dyn std::any::Any + Send>) -> String {
    format!("panicked: {}", crate::engine::panic_message(&*p))
}

/// Body of an extension thread.
fn run_extension(
    mut ext: Box<dyn Extension>,
    ctx: ExtensionContext,
    events: Receiver<gengfi_model::Event>,
    http: Receiver<HttpCall>,
    stop: Receiver<()>,
    status: Arc<Mutex<ExtensionStatus>>,
) {
    match catch_unwind(AssertUnwindSafe(|| ext.start(&ctx))) {
        Ok(Ok(())) => status.lock().state = ExtensionState::Running,
        Ok(Err(e)) => return set_failed(&status, format!("start failed: {e}")),
        Err(p) => return set_failed(&status, panic_text(p)),
    }
    // Asked again after each hook: an extension may tick faster while it has
    // something to follow.
    let interval = |ext: &dyn Extension| {
        catch_unwind(AssertUnwindSafe(|| ext.tick_interval())).map(|i| i.map(|d| d.max(MIN_TICK))).map_err(panic_text)
    };
    let mut last_tick = Instant::now();
    let mut every = match interval(&*ext) {
        Ok(i) => i,
        Err(e) => return set_failed(&status, e),
    };
    let mut events = events;
    let mut http = http;
    loop {
        let wait = every.map_or(Duration::from_secs(3600), |i| i.saturating_sub(last_tick.elapsed()));
        let outcome: std::result::Result<(), String> = select! {
            recv(stop) -> _ => break,
            recv(events) -> ev => match ev {
                Ok(ev) => catch_unwind(AssertUnwindSafe(|| ext.on_event(&ctx, &ev))).map_err(panic_text),
                Err(_) => {
                    events = crossbeam_channel::never();
                    Ok(())
                }
            },
            recv(http) -> call => match call {
                Ok(HttpCall { request, reply }) => {
                    match catch_unwind(AssertUnwindSafe(|| ext.on_http(&ctx, &request))) {
                        Ok(resp) => {
                            let _ = reply.send(resp);
                            Ok(())
                        }
                        Err(p) => {
                            let _ = reply.send(Some(ExtHttpResponse::text(500, "extension failed")));
                            Err(panic_text(p))
                        }
                    }
                }
                Err(_) => {
                    http = crossbeam_channel::never();
                    Ok(())
                }
            },
            default(wait) => Ok(()),
        };
        if let Err(e) = outcome {
            return set_failed(&status, e);
        }
        if every.is_some_and(|i| last_tick.elapsed() >= i) {
            if let Err(p) = catch_unwind(AssertUnwindSafe(|| ext.on_tick(&ctx))) {
                return set_failed(&status, panic_text(p));
            }
            last_tick = Instant::now();
        }
        every = match interval(&*ext) {
            Ok(i) => i,
            Err(e) => return set_failed(&status, e),
        };
    }
    let stopped = catch_unwind(AssertUnwindSafe(|| ext.stop(&ctx)));
    let mut s = status.lock();
    match stopped {
        Ok(()) => s.state = ExtensionState::Stopped,
        Err(p) => {
            s.state = ExtensionState::Failed;
            s.last_error = Some(panic_text(p));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::EventBus;
    use gengfi_model::{Command, Event};
    use gengfi_plugin::testing::MockHost;
    use std::sync::atomic::AtomicUsize;

    #[derive(Default, Clone)]
    struct Probe {
        events: Arc<Mutex<Vec<String>>>,
        ticks: Arc<AtomicUsize>,
        stopped: Arc<AtomicUsize>,
    }

    struct TestExt {
        id: &'static str,
        probe: Probe,
        tick: Option<Duration>,
        panic_on_notice: bool,
        fail_start: bool,
        slow_first_event: bool,
    }

    impl TestExt {
        fn new(id: &'static str, probe: &Probe) -> Self {
            Self {
                id,
                probe: probe.clone(),
                tick: None,
                panic_on_notice: false,
                fail_start: false,
                slow_first_event: false,
            }
        }
    }

    impl Extension for TestExt {
        fn manifest(&self) -> ExtensionManifest {
            ExtensionManifest::new(self.id, "Test", "1.0.0")
        }
        fn start(&mut self, ctx: &ExtensionContext) -> Result<()> {
            if self.fail_start {
                return Err(GengfiError::invalid("bad config"));
            }
            ctx.dispatch(Command::SetVolume { volume: 11 })
        }
        fn on_event(&mut self, _ctx: &ExtensionContext, event: &Event) {
            if self.slow_first_event && self.probe.events.lock().is_empty() {
                std::thread::sleep(Duration::from_millis(400));
            }
            self.probe.events.lock().push(event.name().to_owned());
            if self.panic_on_notice && matches!(event, Event::Notice { .. }) {
                panic!("boom on notice");
            }
        }
        fn tick_interval(&self) -> Option<Duration> {
            self.tick
        }
        fn on_tick(&mut self, _ctx: &ExtensionContext) {
            self.probe.ticks.fetch_add(1, Ordering::Relaxed);
        }
        fn on_http(&mut self, _ctx: &ExtensionContext, req: &ExtHttpRequest) -> Option<ExtHttpResponse> {
            match req.path.as_str() {
                "/echo" => {
                    Some(ExtHttpResponse::json(&serde_json::json!({ "method": req.method, "q": req.query_param("q") })))
                }
                "/panic" => panic!("http boom"),
                _ => None,
            }
        }
        fn stop(&mut self, _ctx: &ExtensionContext) {
            self.probe.stopped.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn wait_for(what: &str, mut cond: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if cond() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for {what}");
    }

    fn state_of(host: &ExtensionHost, id: &str) -> ExtensionStatus {
        host.statuses().into_iter().find(|s| s.id == id).unwrap()
    }

    #[test]
    fn delivers_events_ticks_and_stops() {
        let mock = MockHost::new();
        let probe = Probe::default();
        let host = ExtensionHost::new();
        let mut ext = TestExt::new("probe", &probe);
        ext.tick = Some(Duration::from_millis(20));
        host.register(Box::new(ext), serde_json::Value::Null, true).unwrap();
        host.start_all(mock.clone());
        wait_for("running", || state_of(&host, "probe").state == ExtensionState::Running);
        assert_eq!(mock.take_commands(), vec![Command::SetVolume { volume: 11 }]);
        mock.push_event(Event::Notice { message: "hello".into() });
        wait_for("events", || probe.events.lock().len() >= 2);
        assert_eq!(probe.events.lock()[..2], ["snapshot".to_string(), "notice".to_string()]);
        wait_for("ticks", || probe.ticks.load(Ordering::Relaxed) >= 3);
        host.stop_all();
        assert_eq!(probe.stopped.load(Ordering::Relaxed), 1);
        assert_eq!(state_of(&host, "probe").state, ExtensionState::Stopped);
    }

    #[test]
    fn http_forwarding() {
        let mock = MockHost::new();
        let probe = Probe::default();
        let host = ExtensionHost::new();
        host.register(Box::new(TestExt::new("web", &probe)), serde_json::Value::Null, true).unwrap();
        host.start_all(mock);
        wait_for("running", || state_of(&host, "web").state == ExtensionState::Running);
        let req = ExtHttpRequest {
            method: "GET".into(),
            path: "/echo".into(),
            query: vec![("q".into(), "x".into())],
            ..Default::default()
        };
        let resp = host.http("web", req).unwrap();
        assert_eq!(resp.status, 200);
        let v: serde_json::Value = serde_json::from_slice(&resp.body).unwrap();
        assert_eq!(v["q"], "x");
        let resp = host.http("web", ExtHttpRequest { path: "/nope".into(), ..Default::default() }).unwrap();
        assert_eq!(resp.status, 404);
        assert_eq!(
            host.http("missing", ExtHttpRequest::default()).unwrap_err().kind,
            gengfi_model::ErrorKind::NotFound
        );
        // A panicking handler answers 500 and marks the extension failed.
        let resp = host.http("web", ExtHttpRequest { path: "/panic".into(), ..Default::default() }).unwrap();
        assert_eq!(resp.status, 500);
        wait_for("failed", || state_of(&host, "web").state == ExtensionState::Failed);
        assert!(host.http("web", ExtHttpRequest::default()).is_err());
        host.stop_all();
    }

    #[test]
    fn panics_are_isolated() {
        let mock = MockHost::new();
        let (bad_probe, good_probe) = (Probe::default(), Probe::default());
        let host = ExtensionHost::new();
        let mut bad = TestExt::new("bad", &bad_probe);
        bad.panic_on_notice = true;
        host.register(Box::new(bad), serde_json::Value::Null, true).unwrap();
        host.register(Box::new(TestExt::new("good", &good_probe)), serde_json::Value::Null, true).unwrap();
        let mut failing = TestExt::new("nostart", &Probe::default());
        failing.fail_start = true;
        host.register(Box::new(failing), serde_json::Value::Null, true).unwrap();
        host.register(Box::new(TestExt::new("off", &Probe::default())), serde_json::Value::Null, false).unwrap();
        assert!(
            host.register(Box::new(TestExt::new("good", &Probe::default())), serde_json::Value::Null, true).is_err()
        );
        assert!(
            host.register(Box::new(TestExt::new("Bad Id", &Probe::default())), serde_json::Value::Null, true).is_err()
        );
        host.start_all(mock.clone());
        wait_for("good running", || state_of(&host, "good").state == ExtensionState::Running);
        wait_for("bad running", || state_of(&host, "bad").state == ExtensionState::Running);
        mock.push_event(Event::Notice { message: "x".into() });
        wait_for("bad failed", || state_of(&host, "bad").state == ExtensionState::Failed);
        assert!(state_of(&host, "bad").last_error.unwrap().contains("boom on notice"));
        mock.push_event(Event::Notice { message: "y".into() });
        wait_for("good got both", || good_probe.events.lock().iter().filter(|e| *e == "notice").count() == 2);
        assert_eq!(state_of(&host, "good").state, ExtensionState::Running);
        wait_for("nostart failed", || state_of(&host, "nostart").state == ExtensionState::Failed);
        assert!(state_of(&host, "nostart").last_error.unwrap().contains("bad config"));
        assert_eq!(state_of(&host, "off").state, ExtensionState::Disabled);
        host.stop_all();
        assert_eq!(state_of(&host, "good").state, ExtensionState::Stopped);
        assert_eq!(bad_probe.stopped.load(Ordering::Relaxed), 0, "failed extensions are not stopped again");
    }

    #[test]
    fn counts_dropped_events() {
        let mock = MockHost::new();
        let bus = Arc::new(EventBus::default());
        let probe = Probe::default();
        let host = ExtensionHost::new();
        let src = bus.clone();
        host.set_event_source(Arc::new(move || src.subscribe_counted()));
        let mut ext = TestExt::new("slow", &probe);
        ext.slow_first_event = true;
        host.register(Box::new(ext), serde_json::Value::Null, true).unwrap();
        host.start_all(mock);
        wait_for("running", || state_of(&host, "slow").state == ExtensionState::Running);
        for _ in 0..400 {
            bus.publish(Event::Notice { message: "flood".into() });
        }
        assert!(state_of(&host, "slow").events_dropped > 0);
        host.stop_all();
    }
}
