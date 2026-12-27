//! The HTTP server: binding, worker threads, authentication and dispatch.

use crate::config::ApiConfig;
use crate::http::{ApiError, ApiRequest, Method, Reply};
use crate::registry::Registry;
use crate::routes::{self, Routed};
use crate::security::{GSI_ROUTE, host_ok, token_exempt, token_ok};
use crate::sse::{MAX_CLIENTS, SseHub};
use gengfi_model::api::Health;
use gengfi_model::{API_VERSION, Command, GengfiError, Result};
use gengfi_plugin::Host;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Worker threads kept ready to handle requests.
const WORKERS: usize = 4;
/// Most worker threads: more are added while slow requests (search, covers)
/// keep the others busy, so that Pause never waits for them.
const MAX_WORKERS: usize = 16;
/// An added worker without work ends after this long.
const EXTRA_WORKER_IDLE: Duration = Duration::from_secs(10);
/// Longest wait for the requests being handled at shutdown.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(2);

/// Overlay page (OBS browser source / second screen).
pub const OVERLAY_HTML: &str = include_str!("../assets/overlay.html");
/// Remote control page (phone / Steam overlay browser).
pub const REMOTE_HTML: &str = include_str!("../assets/remote.html");

/// Content-Security-Policy of the bundled pages (same-origin only).
const PAGE_CSP: &str = "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; \
                        script-src 'self' 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'";

struct Ctx {
    host: Arc<dyn Host>,
    token: String,
    port: u16,
    allow_lan: bool,
    max_body: usize,
    sse: Arc<SseHub>,
    routes: routes::RouteState,
}

/// Entry point of the local API server.
pub struct ApiServer;

impl ApiServer {
    /// Binds and starts serving. A busy port falls back to a random free one
    /// (check [`ApiServerHandle::port`]).
    pub fn start(config: ApiConfig, host: Arc<dyn Host>, token: String) -> Result<ApiServerHandle> {
        if !config.enabled {
            return Err(GengfiError::unavailable("the local API is disabled in the configuration"));
        }
        if token.len() < 16 {
            return Err(GengfiError::invalid("API token too short (16 characters minimum)"));
        }
        let ip = bind_ip(&config);
        let listener = match TcpListener::bind((ip, config.port)) {
            Ok(l) => l,
            Err(e) if config.port != 0 => {
                tracing::warn!("cannot bind {ip}:{}: {e}; falling back to a random port", config.port);
                TcpListener::bind((ip, 0)).map_err(|e| GengfiError::io(format!("cannot bind {ip}: {e}")))?
            }
            Err(e) => return Err(GengfiError::io(format!("cannot bind {ip}: {e}"))),
        };
        let port = listener.local_addr()?.port();
        let base_url = match ip {
            IpAddr::V4(v4) if v4.is_unspecified() => format!("http://127.0.0.1:{port}"),
            IpAddr::V4(v4) => format!("http://{v4}:{port}"),
            IpAddr::V6(v6) if v6.is_unspecified() => format!("http://[::1]:{port}"),
            IpAddr::V6(v6) => format!("http://[{v6}]:{port}"),
        };
        let (requests, queue) = crossbeam_channel::unbounded();
        let core = Arc::new(Core {
            ctx: Ctx {
                host,
                token,
                port,
                allow_lan: config.allow_lan,
                max_body: config.max_body_bytes(),
                sse: Arc::new(SseHub::default()),
                routes: routes::RouteState::default(),
            },
            listener,
            stop: AtomicBool::new(false),
            servers: Mutex::new(Vec::new()),
            failed_accepts: AtomicU32::new(0),
            requests: Mutex::new(Some(requests)),
            queue,
            idle: AtomicUsize::new(0),
            workers: AtomicUsize::new(0),
            threads: Registry::default(),
        });
        for _ in 0..WORKERS {
            Core::add_worker(&core, None);
        }
        if core.workers.load(Ordering::Acquire) == 0 {
            return Err(GengfiError::internal("cannot spawn any API worker thread"));
        }
        // Dropped on failure: ends the threads started so far.
        let inner = Arc::new(HandleInner { port, base_url, core });
        let server = inner.core.listen()?;
        let core = inner.core.clone();
        std::thread::Builder::new()
            .name("gengfi-api".into())
            .spawn(move || Core::take_requests(&core, &server))
            .map(|thread| inner.core.threads.push(thread))
            .map_err(|e| GengfiError::internal(format!("cannot spawn the API thread: {e}")))?;
        tracing::info!("local API listening on {}", inner.base_url);
        Ok(ApiServerHandle { inner })
    }
}

/// Hands a request to the workers.
type Requests = crossbeam_channel::Sender<tiny_http::Request>;

/// State shared by the threads of a server.
struct Core {
    ctx: Ctx,
    /// Kept to listen again after an accept error (see [`Core::listen_again`]).
    listener: TcpListener,
    stop: AtomicBool,
    servers: Mutex<Vec<Arc<tiny_http::Server>>>,
    /// Accept errors in a row.
    failed_accepts: AtomicU32,
    /// `None` once stopped: the closed channel ends the workers.
    requests: Mutex<Option<Requests>>,
    queue: crossbeam_channel::Receiver<tiny_http::Request>,
    /// Workers waiting for a request, and all of them.
    idle: AtomicUsize,
    workers: AtomicUsize,
    threads: Registry,
}

impl Core {
    /// A server on the shared listener.
    fn listen(&self) -> Result<Arc<tiny_http::Server>> {
        let server = tiny_http::Server::from_listener(self.listener.try_clone()?, None)
            .map_err(|e| GengfiError::io(format!("cannot listen: {e}")))?;
        let server = Arc::new(server);
        let mut servers = self.servers.lock().map_err(|_| GengfiError::internal("API state poisoned"))?;
        servers.push(server.clone());
        drop(servers);
        if self.stop.load(Ordering::Acquire) {
            server.unblock();
        }
        Ok(server)
    }

    /// Passes the requests of `server` on to the workers until shutdown.
    fn take_requests(core: &Arc<Core>, server: &tiny_http::Server) {
        while !core.stop.load(Ordering::Acquire) {
            match server.recv() {
                Ok(request) => {
                    core.failed_accepts.store(0, Ordering::Relaxed);
                    let Some(requests) = core.requests.lock().ok().and_then(|r| r.clone()) else { return };
                    let _ = requests.send(request);
                    if core.queue.len() > core.idle.load(Ordering::Acquire) {
                        Core::add_worker(core, Some(EXTRA_WORKER_IDLE));
                    }
                }
                Err(_) if core.stop.load(Ordering::Acquire) => return,
                Err(e) => {
                    // `tiny_http` accepts no connection after an accept error,
                    // even a passing one (a client gone already, no file handle
                    // left). The open connections of `server` still work.
                    tracing::warn!("API accept error, listening again: {e}");
                    let again = core.clone();
                    let spawned =
                        std::thread::Builder::new().name("gengfi-api".into()).spawn(move || Core::listen_again(&again));
                    match spawned {
                        Ok(thread) => core.threads.push(thread),
                        Err(e) => tracing::error!("cannot spawn the API thread: {e}"),
                    }
                }
            }
        }
    }

    /// Listens again after an accept error, later and later when it repeats.
    fn listen_again(core: &Arc<Core>) {
        loop {
            let failures = core.failed_accepts.fetch_add(1, Ordering::Relaxed);
            let slices = 1u32 << failures.min(9);
            for _ in 0..slices {
                std::thread::sleep(Duration::from_millis(100));
                if core.stop.load(Ordering::Acquire) {
                    return;
                }
            }
            match core.listen() {
                Ok(server) => return Core::take_requests(core, &server),
                Err(e) => tracing::warn!("API: {}", e.message),
            }
        }
    }

    /// Starts a worker, ending after `idle_limit` without a request when set.
    fn add_worker(core: &Arc<Core>, idle_limit: Option<Duration>) {
        if core.workers.fetch_add(1, Ordering::AcqRel) >= MAX_WORKERS {
            core.workers.fetch_sub(1, Ordering::AcqRel);
            return;
        }
        let worker = core.clone();
        let spawned = std::thread::Builder::new().name("gengfi-api-w".into()).spawn(move || {
            worker.work(idle_limit);
            worker.workers.fetch_sub(1, Ordering::AcqRel);
        });
        match spawned {
            Ok(thread) => core.threads.push(thread),
            Err(e) => {
                core.workers.fetch_sub(1, Ordering::AcqRel);
                tracing::error!("cannot spawn API worker: {e}");
            }
        }
    }

    /// Body of a worker thread.
    fn work(&self, idle_limit: Option<Duration>) {
        loop {
            self.idle.fetch_add(1, Ordering::AcqRel);
            let request = match idle_limit {
                Some(limit) => self.queue.recv_timeout(limit).ok(),
                None => self.queue.recv().ok(),
            };
            self.idle.fetch_sub(1, Ordering::AcqRel);
            match request {
                Some(request) if !self.stop.load(Ordering::Acquire) => handle(&self.ctx, request),
                _ => return,
            }
        }
    }

    /// Ends every thread once its request is done.
    fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        if let Ok(mut requests) = self.requests.lock() {
            *requests = None;
        }
        // Dropped here: closes the connections and the port.
        let servers = self.servers.lock().map(|mut s| std::mem::take(&mut *s)).unwrap_or_default();
        for server in servers {
            server.unblock();
        }
    }
}

fn bind_ip(config: &ApiConfig) -> IpAddr {
    if config.allow_lan {
        return IpAddr::V4(Ipv4Addr::UNSPECIFIED);
    }
    match config.bind.trim().parse::<IpAddr>() {
        Ok(ip) if ip.is_loopback() => ip,
        Ok(ip) => {
            tracing::warn!("api.bind {ip} is not a loopback address and allow_lan is off: using 127.0.0.1");
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        }
        Err(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
    }
}

struct HandleInner {
    port: u16,
    base_url: String,
    core: Arc<Core>,
}

impl Drop for HandleInner {
    fn drop(&mut self) {
        self.core.stop();
    }
}

/// Handle of a running server (cheap to clone).
#[derive(Clone)]
pub struct ApiServerHandle {
    inner: Arc<HandleInner>,
}

impl std::fmt::Debug for ApiServerHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiServerHandle").field("base_url", &self.inner.base_url).finish()
    }
}

impl ApiServerHandle {
    /// The port actually bound.
    pub fn port(&self) -> u16 {
        self.inner.port
    }

    /// e.g. `http://127.0.0.1:38411`.
    pub fn base_url(&self) -> &str {
        &self.inner.base_url
    }

    /// Connected event-stream clients.
    pub fn sse_clients(&self) -> usize {
        self.inner.core.ctx.sse.clients()
    }

    /// Stops accepting requests, ends event streams and joins the threads
    /// (a request stuck on the network is left behind). Idempotent; safe to
    /// call from any thread.
    pub fn shutdown(&self) {
        let core = &self.inner.core;
        core.stop();
        core.threads.join_all(SHUTDOWN_WAIT);
        core.ctx.sse.shutdown(SHUTDOWN_WAIT);
    }
}

fn handle(ctx: &Ctx, mut request: tiny_http::Request) {
    let method = Method::from_tiny(request.method());
    let headers: Vec<(String, String)> =
        request.headers().iter().map(|h| (h.field.as_str().as_str().to_owned(), h.value.as_str().to_owned())).collect();
    let mut req = ApiRequest::new(method, request.url(), headers);
    let outcome = match process(ctx, &mut req, &mut request) {
        Ok(Outcome::Routed(routed)) => routed,
        Ok(Outcome::EventStream) => return start_sse(ctx, request),
        Err(e) => Routed::Reply(Reply::error(&e)),
    };
    let (reply, shutdown) = match outcome {
        Routed::Reply(r) => (r, false),
        Routed::ReplyThenShutdown(r) => (r, true),
    };
    if let Err(e) = request.respond(reply.into_response()) {
        tracing::debug!("API response failed: {e}");
    }
    if shutdown {
        let host = ctx.host.clone();
        let spawned = std::thread::Builder::new().name("gengfi-api-shutdown".into()).spawn(move || {
            if let Err(e) = host.dispatch(Command::Shutdown) {
                tracing::warn!("shutdown request failed: {e}");
            }
        });
        if let Err(e) = spawned {
            tracing::error!("cannot spawn the shutdown thread: {e}");
        }
    }
}

/// What to do with a validated request.
enum Outcome {
    Routed(Routed),
    /// Hand the connection over to an SSE writer thread.
    EventStream,
}

/// Validates and routes a request.
fn process(ctx: &Ctx, req: &mut ApiRequest, request: &mut tiny_http::Request) -> Result<Outcome, ApiError> {
    if !host_ok(req.header("host"), ctx.port, ctx.allow_lan) {
        return Err(ApiError::forbidden_host());
    }
    let segments = req.segments.clone();
    let segs: Vec<&str> = segments.iter().map(String::as_str).collect();
    match segs.as_slice() {
        ["favicon.ico"] => return Ok(Outcome::Routed(Routed::Reply(Reply::empty(204)))),
        ["api", "v1", "health"] => {
            if req.method() != Method::Get {
                return Err(ApiError::method_not_allowed(req.method()));
            }
            let health =
                Health { ok: true, version: ctx.host.version(), api_version: API_VERSION, pid: std::process::id() };
            return Reply::json(&health).map(|r| Outcome::Routed(Routed::Reply(r)));
        }
        _ => {}
    }
    let origin = req.header("origin");
    if !token_exempt(req.method().as_str(), &segs, origin)
        && !token_ok(req.header("authorization"), &req.query, &ctx.token)
    {
        // A web page posting a game state is refused like a foreign Host.
        if segs == GSI_ROUTE && origin.is_some() {
            return Err(ApiError::forbidden_origin());
        }
        return Err(ApiError::unauthorized());
    }
    match segs.as_slice() {
        ["overlay"] | ["remote"] => {
            if req.method() != Method::Get {
                return Err(ApiError::method_not_allowed(req.method()));
            }
            let html = if segs[0] == "overlay" { OVERLAY_HTML } else { REMOTE_HTML };
            let reply = Reply::html(html)
                .with_header("Content-Security-Policy", PAGE_CSP)
                .with_header("Referrer-Policy", "no-referrer");
            Ok(Outcome::Routed(Routed::Reply(reply)))
        }
        ["api", "v1", "events"] => {
            if req.method() != Method::Get {
                return Err(ApiError::method_not_allowed(req.method()));
            }
            if ctx.sse.clients() >= MAX_CLIENTS {
                return Err(ApiError::new(503, GengfiError::unavailable("too many event-stream clients")));
            }
            Ok(Outcome::EventStream)
        }
        ["api", "v1", rest @ ..] => {
            req.body = read_body(request, ctx.max_body)?;
            routes::route(&ctx.host, &ctx.routes, req, rest, ctx.sse.clients()).map(Outcome::Routed)
        }
        _ => Err(ApiError::not_found(&req.path)),
    }
}

/// Hands the connection to an SSE writer thread.
fn start_sse(ctx: &Ctx, request: tiny_http::Request) {
    let events = ctx.host.subscribe();
    let writer = request.into_writer();
    match ctx.sse.spawn(writer, events) {
        Ok(true) => {}
        Ok(false) => tracing::debug!("event stream rejected: no free slot"),
        Err(e) => tracing::warn!("cannot start an event stream: {e}"),
    }
}

fn read_body(request: &mut tiny_http::Request, max: usize) -> Result<Vec<u8>, ApiError> {
    if request.body_length().is_some_and(|len| len > max) {
        return Err(ApiError::payload_too_large(max));
    }
    let mut body = Vec::new();
    request
        .as_reader()
        .take(max as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|e| ApiError::bad_request(&format!("cannot read the request body: {e}")))?;
    if body.len() > max {
        return Err(ApiError::payload_too_large(max));
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_plugin::testing::MockHost;
    use std::io::Write;
    use std::net::TcpStream;

    fn health(port: u16) -> std::io::Result<String> {
        let mut s = TcpStream::connect(("127.0.0.1", port))?;
        s.set_read_timeout(Some(Duration::from_secs(3)))?;
        write!(s, "GET /api/v1/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n")?;
        let mut answer = String::new();
        s.read_to_string(&mut answer)?;
        Ok(answer)
    }

    #[test]
    fn an_accept_error_does_not_end_the_api() {
        let config = ApiConfig { port: 0, ..Default::default() };
        let api = ApiServer::start(config, MockHost::new() as Arc<dyn Host>, "0123456789abcdef".into()).unwrap();
        // After its next connection, the accepting thread finds none waiting:
        // on a non-blocking listener, that is an error.
        api.inner.core.listener.set_nonblocking(true).unwrap();
        let _ = health(api.port());
        std::thread::sleep(Duration::from_millis(50));
        api.inner.core.listener.set_nonblocking(false).unwrap();
        for _ in 0..3 {
            assert!(health(api.port()).unwrap().starts_with("HTTP/1.1 200"));
        }
        api.shutdown();
    }
}
