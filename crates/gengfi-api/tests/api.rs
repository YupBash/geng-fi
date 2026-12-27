//! End-to-end tests: a real server on a random port, a `MockHost` behind it and
//! the real `gengfi_client::Client` (plus raw TCP requests for edge cases).

use gengfi_api::{ApiConfig, ApiServer, ApiServerHandle};
use gengfi_client::Client;
use gengfi_model::{Command, ErrorKind, Event, OverlayAction, SearchFilter, VideoId};
use gengfi_plugin::testing::{MockHost, sample_track};
use gengfi_plugin::{ExtHttpResponse, Host};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

// Link workaround (see build.rs): make the MinGW import libraries native
// libraries of this test crate itself, so the linker searches them before any
// dependency rlib that embeds a raw-dylib import library for the same DLLs
// (otherwise the binary crashes with STATUS_ACCESS_VIOLATION before main).
#[cfg(all(windows, target_env = "gnu"))]
#[link(name = "kernel32")]
#[link(name = "ole32")]
#[link(name = "oleaut32")]
unsafe extern "system" {}

const TOKEN: &str = "test-token-0123456789abcdef";

fn start() -> (Arc<MockHost>, ApiServerHandle, Client) {
    let host = MockHost::new();
    let config = ApiConfig { port: 0, ..Default::default() };
    let server = ApiServer::start(config, host.clone() as Arc<dyn Host>, TOKEN.into()).unwrap();
    let client = Client::new(server.base_url(), TOKEN);
    (host, server, client)
}

/// Minimal HTTP/1.1 exchange; returns (status, raw head, body).
fn raw(port: u16, method: &str, path: &str, host_header: &str, extra: &str, body: &[u8]) -> (u16, String, Vec<u8>) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\nContent-Length: {}\r\n{extra}\r\n",
        body.len()
    );
    s.write_all(head.as_bytes()).unwrap();
    s.write_all(body).unwrap();
    let mut buf = Vec::new();
    let _ = s.read_to_end(&mut buf);
    let split = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(buf.len());
    let head = String::from_utf8_lossy(&buf[..split]).into_owned();
    let body = buf.get(split + 4..).unwrap_or_default().to_vec();
    let status = head.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    (status, head, body)
}

fn local(port: u16) -> String {
    format!("127.0.0.1:{port}")
}

fn auth() -> String {
    format!("Authorization: Bearer {TOKEN}\r\n")
}

fn wait_for(what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

#[test]
fn health_needs_no_token_but_everything_else_does() {
    let (_host, server, client) = start();
    let health = Client::new(server.base_url(), "").health().unwrap();
    assert!(health.ok);
    assert_eq!(health.version, "0.0.0-test");
    assert_eq!(health.api_version, gengfi_model::API_VERSION);
    let err = Client::new(server.base_url(), "wrong-token").state().unwrap_err();
    assert_eq!(err.kind, ErrorKind::Auth);
    let (status, _, _) = raw(server.port(), "GET", "/api/v1/state", &local(server.port()), "", b"");
    assert_eq!(status, 401);
    let (status, _, _) =
        raw(server.port(), "GET", &format!("/api/v1/state?token={TOKEN}"), &local(server.port()), "", b"");
    assert_eq!(status, 200);
    assert!(client.state().is_ok());
    server.shutdown();
}

#[test]
fn host_header_is_checked() {
    let (_host, server, _client) = start();
    let port = server.port();
    let (status, head, _) = raw(port, "GET", "/api/v1/health", &format!("evil.example:{port}"), "", b"");
    assert_eq!(status, 403, "{head}");
    let (status, _, _) = raw(port, "GET", "/api/v1/health", &format!("localhost:{port}"), "", b"");
    assert_eq!(status, 200);
    let (status, _, _) = raw(port, "GET", "/api/v1/health", "127.0.0.1:1", "", b"");
    assert_eq!(status, 403);
    server.shutdown();
}

#[test]
fn commands_are_dispatched() {
    let (host, server, client) = start();
    client.toggle().unwrap();
    client.next().unwrap();
    client.seek(1_000).unwrap();
    client.seek_by(-500).unwrap();
    client.set_volume(30).unwrap();
    client.set_muted(true).unwrap();
    client.command(&Command::SetShuffle { enabled: true }).unwrap();
    client.overlay(OverlayAction::Toggle).unwrap();
    client.rate(&VideoId::new("aaaaaaaaaaa"), gengfi_model::LikeStatus::Like).unwrap();
    assert_eq!(
        host.take_commands(),
        vec![
            Command::TogglePlay,
            Command::Next,
            Command::Seek { position_ms: 1_000 },
            Command::SeekBy { delta_ms: -500 },
            Command::SetVolume { volume: 30 },
            Command::SetMuted { muted: true },
            Command::SetShuffle { enabled: true },
            Command::Overlay(OverlayAction::Toggle),
            Command::Rate { video_id: Some(VideoId::new("aaaaaaaaaaa")), rating: gengfi_model::LikeStatus::Like },
        ]
    );
    assert_eq!(client.state().unwrap().volume, 30);
    // Invalid bodies are rejected with 400.
    let (status, _, body) =
        raw(server.port(), "POST", "/api/v1/command", &local(server.port()), &auth(), b"{\"type\":\"nope\"}");
    assert_eq!(status, 400);
    let err: gengfi_model::api::ApiErrorBody = serde_json::from_slice(&body).unwrap();
    assert_eq!(err.error.kind, ErrorKind::InvalidInput);
    server.shutdown();
}

#[test]
fn catalog_state_and_queue_json() {
    let (host, server, client) = start();
    host.set_playing(sample_track("aaaaaaaaaaa", "One More Time", "Daft Punk"));
    let events = host.subscribe();
    let results = client.search("daft punk", SearchFilter::Songs, None).unwrap();
    assert_eq!(results.query, "daft punk");
    assert_eq!(results.filter, SearchFilter::Songs);
    assert_eq!(results.item_count(), 2);
    let performed = events
        .try_iter()
        .any(|e| matches!(e, Event::SearchPerformed { ref query, result_count: 2, .. } if query == "daft punk"));
    assert!(performed);
    assert_eq!(client.suggestions("daft").unwrap()[0].text, "daft live");
    assert_eq!(client.home().unwrap().len(), 1);
    assert_eq!(client.track(&VideoId::new("x/y z")).unwrap().video_id.as_str(), "x/y z", "path segments are decoded");
    assert_eq!(client.playlist(&"PL1".into(), Some("tok")).unwrap().tracks.len(), 2);
    assert_eq!(client.album(&"MPREb_1".into()).unwrap().summary.title, "Discovery");
    assert_eq!(client.artist(&"UC1".into()).unwrap().summary.name, "Daft Punk");
    assert_eq!(client.radio(&VideoId::new("aaaaaaaaaaa")).unwrap().len(), 2);
    assert!(client.lyrics(&VideoId::new("aaaaaaaaaaa")).unwrap().is_some());
    let state = client.state().unwrap();
    assert_eq!(state.current.unwrap().track.title, "One More Time");
    assert!(client.queue().unwrap().items.is_empty());
    // Library calls surface the catalog's auth error.
    assert_eq!(client.library_playlists(None).unwrap_err().kind, ErrorKind::Auth);
    *host.catalog.signed_in.lock() = true;
    assert_eq!(client.library_playlists(None).unwrap().items.len(), 1);
    assert_eq!(client.history().unwrap().len(), 1);
    assert_eq!(client.liked_songs(None).unwrap().tracks.len(), 2);
    let created = client
        .create_playlist(&gengfi_model::service::CreatePlaylist { title: "New".into(), ..Default::default() })
        .unwrap();
    assert_eq!(created.as_str(), "PLnew");
    client.add_to_playlist(&created, &[VideoId::new("aaaaaaaaaaa")]).unwrap();
    client.rename_playlist(&created, "Renamed").unwrap();
    client.delete_playlist(&created).unwrap();
    assert!(client.diagnostics().is_ok());
    assert!(client.spectrum(32).unwrap().is_empty(), "the mock host has no audio");
    assert_eq!(client.room().unwrap().role, None);
    assert!(client.room_host(&Default::default()).is_ok());
    assert_eq!(host.room_requests.lock().len(), 1);
    assert_eq!(client.room_leave().unwrap().role, None);
    assert!(client.listen("gengfi://listen?v=dQw4w9WgXcQ").is_ok());
    assert!(client.listen("gengfi://listen?v=local:1").is_err(), "not a song's id");
    assert!(client.listen("https://evil.example/#v=dQw4w9WgXcQ").is_err());
    assert!(client.extensions().unwrap().is_empty());
    // Search without a query is a client error.
    let (status, _, _) = raw(server.port(), "GET", "/api/v1/search", &local(server.port()), &auth(), b"");
    assert_eq!(status, 400);
    server.shutdown();
}

#[test]
fn lyrics_versions_and_choice() {
    use gengfi_model::{LyricsChoice, LyricsPick};
    let (host, server, client) = start();
    let id = VideoId::new("aaaaaaaaaaa");
    let list = client.lyrics_versions(&id).unwrap();
    assert_eq!(list.versions.len(), 2);
    assert!(list.versions[0].auto);
    assert!(list.choice.is_default());
    let choice = LyricsChoice { version: LyricsPick::Ytm, offset_ms: -500 };
    client.set_lyrics_choice(&id, choice).unwrap();
    assert_eq!(host.lyrics_choices.lock().as_slice(), &[(id.clone(), choice)]);
    assert_eq!(client.lyrics_versions(&id).unwrap().choice, choice);
    // Out of range offsets and unknown versions are client errors.
    let too_far = LyricsChoice { offset_ms: 60_000, ..choice };
    assert_eq!(client.set_lyrics_choice(&id, too_far).unwrap_err().kind, ErrorKind::InvalidInput);
    let path = "/api/v1/lyrics/aaaaaaaaaaa/choice";
    let body = br#"{"version":"spotify"}"#;
    let (status, _, _) = raw(server.port(), "PUT", path, &local(server.port()), &auth(), body);
    assert_eq!(status, 400);
    let (status, _, _) = raw(server.port(), "GET", path, &local(server.port()), &auth(), b"");
    assert_eq!(status, 405);
    server.shutdown();
}

#[test]
fn auth_routes() {
    let (_host, server, client) = start();
    assert!(!client.auth_status().unwrap().signed_in);
    let st = client.login_headers("cookie: SAPISID=x").unwrap();
    assert!(st.signed_in);
    assert_eq!(client.auth_status().unwrap().account.unwrap().name, "Test User");
    assert_eq!(client.oauth_start("id", "secret").unwrap().user_code, "ABCD-EFGH");
    assert_eq!(client.oauth_poll().unwrap(), gengfi_model::service::OAuthPoll::Pending);
    client.logout().unwrap();
    assert!(!client.auth_status().unwrap().signed_in);
    assert_eq!(client.login_headers("  ").unwrap_err().kind, ErrorKind::InvalidInput);
    server.shutdown();
}

#[test]
fn browser_login_routes() {
    use gengfi_model::service::{AuthStatus, BrowserLoginPhase, BrowserLoginState, BrowserLoginStep};
    let (host, server, client) = start();
    let events = host.subscribe();
    assert_eq!(client.browser_login_status().unwrap().state, BrowserLoginPhase::Idle);
    let st = client.browser_login_start().unwrap();
    assert_eq!(st.state, BrowserLoginPhase::WaitingForUser);
    assert_eq!(st.browser.as_deref(), Some("Mock Browser"));
    assert_eq!(st.step, Some(BrowserLoginStep::SignIn));
    client.browser_login_finish().unwrap();
    let st = client.browser_login_status().unwrap();
    assert_eq!((st.state, st.step), (BrowserLoginPhase::WaitingForUser, Some(BrowserLoginStep::Harvest)));
    client.browser_login_cancel().unwrap();
    assert_eq!(client.browser_login_status().unwrap().state, BrowserLoginPhase::Cancelled);

    // A finished flow emits AuthChanged exactly once.
    client.browser_login_start().unwrap();
    *host.account.browser_login.lock() = BrowserLoginState {
        state: BrowserLoginPhase::Done,
        status: Some(AuthStatus { signed_in: true, ..Default::default() }),
        ..Default::default()
    };
    assert_eq!(client.browser_login_status().unwrap().state, BrowserLoginPhase::Done);
    client.browser_login_status().unwrap();
    let auth_events = std::iter::from_fn(|| events.recv_timeout(std::time::Duration::from_millis(200)).ok())
        .filter(|e| matches!(e, Event::AuthChanged { .. }))
        .count();
    assert_eq!(auth_events, 1);

    // open_url: allow-list enforced before the host is asked (the mock host cannot open URLs).
    assert_eq!(client.open_url("https://example.com/").unwrap_err().kind, ErrorKind::InvalidInput);
    assert_eq!(client.open_url("https://music.youtube.com.evil.example/").unwrap_err().kind, ErrorKind::InvalidInput);
    assert_eq!(client.open_url("https://music.youtube.com").unwrap_err().kind, ErrorKind::Unsupported);
    server.shutdown();
}

#[test]
fn event_stream_delivers_events() {
    let (host, server, client) = start();
    let stream = client.events().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        for ev in stream {
            let Ok(ev) = ev else { break };
            let end = matches!(ev, Event::Shutdown);
            if tx.send(ev).is_err() || end {
                break;
            }
        }
    });
    let first = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(matches!(first, Event::Snapshot { .. }));
    wait_for("one SSE client", || server.sse_clients() == 1);
    host.push_event(Event::Notice { message: "hello".into() });
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), Event::Notice { message: "hello".into() });
    host.push_event(Event::Shutdown);
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), Event::Shutdown);
    reader.join().unwrap();
    wait_for("client gone", || server.sse_clients() == 0);
    // Raw check of the SSE framing headers.
    let mut s = TcpStream::connect(("127.0.0.1", server.port())).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(s, "GET /api/v1/events?token={TOKEN} HTTP/1.1\r\nHost: {}\r\n\r\n", local(server.port())).unwrap();
    let mut buf = vec![0u8; 2048];
    let mut got = Vec::new();
    while !String::from_utf8_lossy(&got).contains("event: snapshot") {
        let n = s.read(&mut buf).unwrap();
        assert!(n > 0, "stream closed early");
        got.extend_from_slice(&buf[..n]);
    }
    let text = String::from_utf8_lossy(&got).to_lowercase();
    assert!(text.contains("content-type: text/event-stream"));
    assert!(text.contains("cache-control: no-cache"));
    assert!(!text.contains("access-control-allow-origin"));
    drop(s);
    server.shutdown();
}

#[test]
fn extension_requests_are_forwarded() {
    let (host, server, _client) = start();
    *host.ext_http_response.lock() = Some(ExtHttpResponse::json(&serde_json::json!({ "hello": "world" })));
    let path = format!("/api/v1/ext/now-playing/status/a%20b?x=1&token={TOKEN}");
    let (status, head, body) =
        raw(server.port(), "POST", &path, &local(server.port()), "X-Custom: yes\r\n", b"payload");
    assert_eq!(status, 200, "{head}");
    assert!(head.to_lowercase().contains("content-type: application/json"));
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["hello"], "world");
    let (id, req) = host.ext_http_requests.lock()[0].clone();
    assert_eq!(id, "now-playing");
    assert_eq!(req.method, "POST");
    assert_eq!(req.path, "/status/a b");
    assert_eq!(req.query, vec![("x".to_string(), "1".to_string())], "token stripped");
    assert_eq!(req.body, b"payload");
    assert_eq!(req.header("x-custom"), Some("yes"));
    assert!(req.header("authorization").is_none());
    // Unknown extension -> 404 from the host.
    *host.ext_http_response.lock() = None;
    let (status, _, _) = raw(server.port(), "GET", "/api/v1/ext/missing/", &local(server.port()), &auth(), b"");
    assert_eq!(status, 404);
    server.shutdown();
}

#[test]
fn slow_requests_do_not_hold_up_the_others() {
    let (host, server, client) = start();
    // Requests to an extension wait here, like a search on a slow network.
    let busy = host.ext_http_response.lock();
    let port = server.port();
    let slow: Vec<_> = (0..8)
        .map(|_| std::thread::spawn(move || raw(port, "GET", "/api/v1/ext/slow/", &local(port), &auth(), b"").0))
        .collect();
    wait_for("the slow requests", || host.ext_http_requests.lock().len() == 8);
    let t0 = Instant::now();
    client.next().unwrap();
    assert!(t0.elapsed() < Duration::from_secs(1), "took {:?}", t0.elapsed());
    drop(busy);
    for s in slow {
        assert_eq!(s.join().unwrap(), 404);
    }
    server.shutdown();
}

#[test]
fn artwork_bytes_and_content_type() {
    let (_host, server, client) = start();
    let url = "https://lh3.googleusercontent.com/abc=w60-h60";
    let bytes = client.artwork(url, Some(120)).unwrap();
    assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
    let path = format!("/api/v1/artwork?url={}&size=120", gengfi_model::api::encode_component(url));
    let (status, head, _) = raw(server.port(), "GET", &path, &local(server.port()), &auth(), b"");
    assert_eq!(status, 200);
    let head = head.to_lowercase();
    assert!(head.contains("content-type: image/png"));
    assert!(head.contains("max-age="));
    assert_eq!(head.matches("cache-control").count(), 1);
    let (status, _, _) =
        raw(server.port(), "GET", "/api/v1/artwork?size=abc&url=x", &local(server.port()), &auth(), b"");
    assert_eq!(status, 400);
    server.shutdown();
}

#[test]
fn pages_and_misc_routes() {
    let (host, server, client) = start();
    let port = server.port();
    let (status, head, body) = raw(port, "GET", &format!("/overlay?token={TOKEN}&theme=dark"), &local(port), "", b"");
    assert_eq!(status, 200);
    assert!(head.to_lowercase().contains("text/html"));
    assert!(String::from_utf8_lossy(&body).contains("<title>Geng-fi overlay</title>"));
    let (status, _, body) = raw(port, "GET", &format!("/remote?token={TOKEN}"), &local(port), "", b"");
    assert_eq!(status, 200);
    assert!(String::from_utf8_lossy(&body).contains("<title>Geng-fi remote</title>"));
    let (status, _, _) = raw(port, "GET", "/overlay", &local(port), "", b"");
    assert_eq!(status, 401);
    let (status, _, _) = raw(port, "GET", "/favicon.ico", &local(port), "", b"");
    assert_eq!(status, 204);
    let (status, _, _) = raw(port, "DELETE", "/api/v1/state", &local(port), &auth(), b"");
    assert_eq!(status, 405);
    let (status, _, _) = raw(port, "GET", "/api/v1/player/play", &local(port), &auth(), b"");
    assert_eq!(status, 405);
    let (status, _, _) = raw(port, "GET", "/api/v1/nope", &local(port), &auth(), b"");
    assert_eq!(status, 404);
    let (status, head, _) = raw(port, "OPTIONS", "/api/v1/state", &local(port), &auth(), b"");
    assert_eq!(status, 405);
    assert!(!head.to_lowercase().contains("access-control"));
    client.shutdown().unwrap();
    wait_for("shutdown dispatched", || host.commands.lock().contains(&Command::Shutdown));
    server.shutdown();
}

#[test]
fn body_limit() {
    let host = MockHost::new();
    let config = ApiConfig { port: 0, max_body_kib: 1, ..Default::default() };
    let server = ApiServer::start(config, host as Arc<dyn Host>, TOKEN.into()).unwrap();
    let big = vec![b' '; 4096];
    let (status, _, _) = raw(server.port(), "POST", "/api/v1/command", &local(server.port()), &auth(), &big);
    assert_eq!(status, 413);
    server.shutdown();
}

#[test]
fn busy_port_falls_back_to_a_random_one() {
    let (_h1, first, _c) = start();
    let host = MockHost::new();
    let config = ApiConfig { port: first.port(), ..Default::default() };
    let second = ApiServer::start(config, host as Arc<dyn Host>, TOKEN.into()).unwrap();
    assert_ne!(second.port(), first.port());
    assert!(Client::new(second.base_url(), TOKEN).health().is_ok());
    second.shutdown();
    first.shutdown();
    // Weak tokens and a disabled API are refused.
    let disabled = ApiConfig { enabled: false, ..Default::default() };
    assert!(ApiServer::start(disabled, MockHost::new() as Arc<dyn Host>, TOKEN.into()).is_err());
    let cfg = ApiConfig { port: 0, ..Default::default() };
    assert!(ApiServer::start(cfg, MockHost::new() as Arc<dyn Host>, "short".into()).is_err());
}

#[test]
fn game_state_posts_need_no_api_token() {
    let host = MockHost::new();
    let config = ApiConfig { port: 0, max_body_kib: 1, ..Default::default() };
    let server = ApiServer::start(config, host.clone() as Arc<dyn Host>, TOKEN.into()).unwrap();
    let port = server.port();
    *host.ext_http_response.lock() = Some(ExtHttpResponse::no_content());
    let gsi = "/api/v1/ext/game-companion/gsi";
    let body = br#"{"provider":{"appid":730},"auth":{"token":"gsi-secret"}}"#;
    // The game posts without the API token; the companion checks auth.token.
    let (status, head, _) = raw(port, "POST", gsi, &local(port), "Content-Type: application/json\r\n", body);
    assert_eq!(status, 204, "{head}");
    let (id, req) = host.ext_http_requests.lock()[0].clone();
    assert_eq!((id.as_str(), req.method.as_str(), req.path.as_str()), ("game-companion", "POST", "/gsi"));
    assert_eq!(req.body, body);
    // The other checks still apply to that route.
    let (status, _, _) = raw(port, "POST", gsi, &format!("evil.example:{port}"), "", body);
    assert_eq!(status, 403, "Host check");
    let origin = "Origin: https://evil.example\r\n";
    let (status, _, _) = raw(port, "POST", gsi, &local(port), origin, body);
    assert_eq!(status, 403, "web pages can't post game states");
    let (status, _, _) = raw(port, "POST", gsi, &local(port), "", &[b' '; 4096]);
    assert_eq!(status, 413, "body limit");
    // Only that exact route and method go without the API token.
    for (method, path) in [
        ("GET", gsi),
        ("PUT", gsi),
        ("POST", "/api/v1/ext/game-companion/gsi/install"),
        ("POST", "/api/v1/ext/game-companion/config"),
        ("POST", "/api/v1/ext/deadlock/gsi"),
        ("POST", "/api/v1/ext/now-playing/gsi"),
        ("POST", "/api/v1/ext/now-playing/status"),
        ("POST", "/api/v1/command"),
    ] {
        let (status, _, _) = raw(port, method, path, &local(port), "", br#"{"type":"next"}"#);
        assert_eq!(status, 401, "{method} {path}");
    }
    assert_eq!(host.ext_http_requests.lock().len(), 1);
    assert!(host.commands.lock().is_empty());
    server.shutdown();
}
