//! The HTTP server: binding, worker threads, authentication and dispatch.

use crate::config::ApiConfig;
use crate::http::{ApiError, ApiRequest, Method, Reply};
use crate::routes::{self, Routed};
use crate::security::{GSI_ROUTE, host_ok, token_exempt, token_ok};
use crate::sse::{MAX_CLIENTS, SseHub};
use gengfi_model::api::Health;
use gengfi_model::{API_VERSION, Command, GengfiError, Result};
use gengfi_plugin::Host;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// Worker threads handling requests.
const WORKERS: usize = 4;
/// `recv_timeout` period, i.e. the worst-case shutdown latency of a worker.
const RECV_TIMEOUT: Duration = Duration::from_millis(250);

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
        let server = match tiny_http::Server::http((ip, config.port)) {
            Ok(s) => s,
            Err(e) if config.port != 0 => {
                tracing::warn!("cannot bind {ip}:{}: {e}; falling back to a random port", config.port);
                tiny_http::Server::http((ip, 0)).map_err(|e| GengfiError::io(format!("cannot bind {ip}: {e}")))?
            }
            Err(e) => return Err(GengfiError::io(format!("cannot bind {ip}: {e}"))),
        };
        let port = server
            .server_addr()
            .to_ip()
            .map(|a| a.port())
            .ok_or_else(|| GengfiError::internal("server is not listening on an IP socket"))?;
        let base_url = match ip {
            IpAddr::V4(v4) if v4.is_unspecified() => format!("http://127.0.0.1:{port}"),
            IpAddr::V4(v4) => format!("http://{v4}:{port}"),
            IpAddr::V6(v6) if v6.is_unspecified() => format!("http://[::1]:{port}"),
            IpAddr::V6(v6) => format!("http://[{v6}]:{port}"),
        };
        let server = Arc::new(server);
        let stop = Arc::new(AtomicBool::new(false));
        let sse = Arc::new(SseHub::default());
        let ctx = Arc::new(Ctx {
            host,
            token,
            port,
            allow_lan: config.allow_lan,
            max_body: config.max_body_bytes(),
            sse: sse.clone(),
            routes: routes::RouteState::default(),
        });
        let mut workers = Vec::with_capacity(WORKERS);
        for i in 0..WORKERS {
            let (server, stop, ctx) = (server.clone(), stop.clone(), ctx.clone());
            let spawned = std::thread::Builder::new()
                .name(format!("gengfi-api-{i}"))
                .spawn(move || worker_loop(&server, &stop, &ctx));
            match spawned {
                Ok(h) => workers.push(h),
                Err(e) => tracing::error!("cannot spawn API worker: {e}"),
            }
        }
        if workers.is_empty() {
            return Err(GengfiError::internal("cannot spawn any API worker thread"));
        }
        tracing::info!("local API listening on {base_url}");
        Ok(ApiServerHandle {
            inner: Arc::new(HandleInner { port, base_url, stop, sse, workers: Mutex::new(workers), server }),
        })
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
    stop: Arc<AtomicBool>,
    sse: Arc<SseHub>,
    workers: Mutex<Vec<JoinHandle<()>>>,
    server: Arc<tiny_http::Server>,
}

impl Drop for HandleInner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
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
        self.inner.sse.clients()
    }

    /// Stops accepting requests, ends event streams and joins the workers
    /// (within about a second). Idempotent; safe to call from any thread.
    pub fn shutdown(&self) {
        self.inner.stop.store(true, Ordering::Release);
        self.inner.server.unblock();
        let workers: Vec<JoinHandle<()>> = match self.inner.workers.lock() {
            Ok(mut w) => std::mem::take(&mut *w),
            Err(_) => Vec::new(),
        };
        let me = std::thread::current().id();
        for w in workers {
            if w.thread().id() != me {
                let _ = w.join();
            }
        }
        self.inner.sse.shutdown(Duration::from_secs(2));
    }
}

fn worker_loop(server: &tiny_http::Server, stop: &AtomicBool, ctx: &Ctx) {
    while !stop.load(Ordering::Acquire) {
        match server.recv_timeout(RECV_TIMEOUT) {
            Ok(Some(request)) => handle(ctx, request),
            Ok(None) => {}
            Err(e) => {
                tracing::debug!("API accept error: {e}");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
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
