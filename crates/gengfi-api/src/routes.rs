//! The `/api/v1` route table (see `gengfi_model::api`), mapped onto [`Host`].

use crate::http::{ApiError, ApiRequest, Method, Reply};
use gengfi_model::api::{
    Ack, CreatedPlaylist, LoginCookiesRequest, LoginHeadersRequest, OAuthStartRequest, OpenUrlRequest,
    PlaylistAddRequest, PlaylistRemoveRequest, PlaylistRenameRequest, RateRequest, SeekRequest, TOKEN_QUERY_PARAM,
    VolumeRequest, is_allowed_open_url,
};
use gengfi_model::service::{BrowserLoginPhase, BrowserLoginState, CreatePlaylist, OAuthPoll};
use gengfi_model::{AlbumId, ArtistId, Command, Event, OverlayAction, PlaylistId, SearchFilter, VideoId};
use gengfi_plugin::{ExtHttpRequest, Host};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// State shared by every request of one server.
#[derive(Debug, Default)]
pub(crate) struct RouteState {
    /// `AuthChanged` was already emitted for the current browser sign-in.
    browser_login_reported: AtomicBool,
}

impl RouteState {
    /// Emits `AuthChanged` the first time a finished browser sign-in is observed.
    fn report_browser_login(&self, host: &Arc<dyn Host>, state: &BrowserLoginState) {
        if state.state == BrowserLoginPhase::Done
            && let Some(status) = &state.status
            && !self.browser_login_reported.swap(true, Ordering::SeqCst)
        {
            host.emit(Event::AuthChanged { status: status.clone() });
        }
    }
}

/// Outcome of routing a request.
pub(crate) enum Routed {
    Reply(Reply),
    /// Send the reply, then ask the host to shut down (from another thread, so
    /// the daemon can stop this server without deadlocking on the worker).
    ReplyThenShutdown(Reply),
}

/// Cache lifetime announced for artwork responses.
const ARTWORK_MAX_AGE_SECS: u32 = 86_400;

type RouteResult = Result<Routed, ApiError>;

/// Body of `PUT /translation/settings` (a missing field is kept).
#[derive(serde::Deserialize)]
struct TranslationSettingsBody {
    #[serde(default)]
    deepl_key: Option<String>,
    #[serde(default)]
    email: Option<String>,
}

/// Body of `PUT /local/folders`.
#[derive(serde::Deserialize)]
struct LocalFolders {
    folders: Vec<std::path::PathBuf>,
}

fn ok<T: serde::Serialize>(value: &T) -> RouteResult {
    Reply::json(value).map(Routed::Reply)
}

fn ack() -> RouteResult {
    ok(&Ack::OK)
}

fn need(req: &ApiRequest, method: Method) -> Result<(), ApiError> {
    if req.method() == method { Ok(()) } else { Err(ApiError::method_not_allowed(req.method())) }
}

fn continuation(req: &ApiRequest) -> Option<&str> {
    req.query_nonempty("continuation")
}

/// Routes a request whose path starts with `/api/v1` (`segs` excludes the prefix).
pub(crate) fn route(
    host: &Arc<dyn Host>,
    state: &RouteState,
    req: &ApiRequest,
    segs: &[&str],
    sse_clients: usize,
) -> RouteResult {
    use Method::{Delete, Get, Post, Put};
    let catalog = || host.catalog();
    let account = || host.account();
    match segs {
        ["state"] => need(req, Get).and_then(|_| ok(&host.snapshot())),
        ["queue"] => need(req, Get).and_then(|_| ok(&host.queue())),
        ["command"] => {
            need(req, Post)?;
            let command: Command = req.json()?;
            if command == Command::Shutdown {
                return Reply::json(&Ack::OK).map(Routed::ReplyThenShutdown);
            }
            host.dispatch(command)?;
            ack()
        }
        ["player", action] => {
            need(req, Post)?;
            let command = match *action {
                "play" => Command::Play,
                "pause" => Command::Pause,
                "toggle" => Command::TogglePlay,
                "next" => Command::Next,
                "previous" => Command::Previous,
                "stop" => Command::Stop,
                "seek" => {
                    let body: SeekRequest = req.json()?;
                    match (body.position_ms, body.delta_ms) {
                        (Some(position_ms), _) => Command::Seek { position_ms },
                        (None, Some(delta_ms)) => Command::SeekBy { delta_ms },
                        (None, None) => {
                            return Err(ApiError::bad_request("position_ms or delta_ms required"));
                        }
                    }
                }
                "volume" => return volume(host, req.json()?),
                _ => return Err(ApiError::not_found(&req.path)),
            };
            host.dispatch(command)?;
            ack()
        }
        ["search"] => {
            need(req, Get)?;
            let q = req.query_nonempty("q").ok_or_else(|| ApiError::bad_request("q is required"))?;
            let filter = match req.query_nonempty("filter") {
                Some(f) => SearchFilter::parse(f).ok_or_else(|| ApiError::bad_request("unknown filter"))?,
                None => SearchFilter::default(),
            };
            let results = catalog().search(q, filter, continuation(req))?;
            host.emit(Event::SearchPerformed { query: q.to_owned(), filter, result_count: results.item_count() });
            ok(&results)
        }
        ["search", "suggestions"] => {
            need(req, Get)?;
            let q = req.query_param("q").unwrap_or_default();
            ok(&catalog().suggestions(q)?)
        }
        ["home"] => need(req, Get).and_then(|_| ok(&catalog().home()?)),
        ["track", id] => need(req, Get).and_then(|_| ok(&catalog().track(&VideoId::new(*id))?)),
        ["playlist", id] => match req.method() {
            Get => ok(&catalog().playlist(&PlaylistId::new(*id), continuation(req))?),
            Delete => {
                catalog().delete_playlist(&PlaylistId::new(*id))?;
                ack()
            }
            m => Err(ApiError::method_not_allowed(m)),
        },
        ["playlist", id, "add"] => {
            need(req, Post)?;
            let body: PlaylistAddRequest = req.json()?;
            catalog().add_to_playlist(&PlaylistId::new(*id), &body.video_ids)?;
            ack()
        }
        ["playlist", id, "rename"] => {
            need(req, Post)?;
            let body: PlaylistRenameRequest = req.json()?;
            catalog().rename_playlist(&PlaylistId::new(*id), &body.title)?;
            ack()
        }
        ["playlist", id, "remove"] => {
            need(req, Post)?;
            let body: PlaylistRemoveRequest = req.json()?;
            catalog().remove_from_playlist(&PlaylistId::new(*id), &body.items)?;
            ack()
        }
        ["playlists"] => {
            need(req, Post)?;
            let body: CreatePlaylist = req.json()?;
            ok(&CreatedPlaylist { playlist_id: catalog().create_playlist(&body)? })
        }
        ["album", id] => need(req, Get).and_then(|_| ok(&catalog().album(&AlbumId::new(*id))?)),
        ["artist", id] => need(req, Get).and_then(|_| ok(&catalog().artist(&ArtistId::new(*id))?)),
        ["radio", id] => need(req, Get).and_then(|_| ok(&catalog().radio(&VideoId::new(*id), None)?)),
        ["lyrics", id] => need(req, Get).and_then(|_| ok(&host.lyrics(&VideoId::new(*id))?)),
        ["lyrics", id, "versions"] => need(req, Get).and_then(|_| ok(&host.lyrics_versions(&VideoId::new(*id))?)),
        ["translation", "settings"] => match req.method() {
            Get => ok(&host.translation_settings()?),
            Put => {
                let body: TranslationSettingsBody = req.json()?;
                ok(&host.set_translation_settings(body.deepl_key, body.email)?)
            }
            m => Err(ApiError::method_not_allowed(m)),
        },
        ["local"] => need(req, Get).and_then(|_| ok(&host.local_library()?)),
        ["local", "tracks"] => need(req, Get).and_then(|_| ok(&host.local_tracks()?)),
        ["local", "folders"] => {
            need(req, Put)?;
            let body: LocalFolders = req.json()?;
            ok(&host.set_local_folders(body.folders)?)
        }
        ["local", "rescan"] => need(req, Post).and_then(|_| ok(&host.rescan_local()?)),
        ["lyrics", id, "translation"] => {
            need(req, Get)?;
            let lang = req.query_nonempty("lang").ok_or_else(|| ApiError::bad_request("lang is required"))?;
            if lang.len() > 12 || !lang.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                return Err(ApiError::bad_request("bad lang"));
            }
            ok(&host.lyrics_translation(&VideoId::new(*id), lang)?)
        }
        ["lyrics", id, "choice"] => {
            need(req, Put)?;
            let choice: gengfi_model::LyricsChoice = req.json()?;
            host.set_lyrics_choice(&VideoId::new(*id), choice)?;
            ack()
        }
        ["library", "playlists"] => need(req, Get).and_then(|_| ok(&catalog().library_playlists(continuation(req))?)),
        ["library", "liked"] => need(req, Get).and_then(|_| ok(&catalog().liked_songs(continuation(req))?)),
        ["library", "albums"] => need(req, Get).and_then(|_| ok(&catalog().library_albums(continuation(req))?)),
        ["library", "artists"] => need(req, Get).and_then(|_| ok(&catalog().library_artists(continuation(req))?)),
        ["library", "history"] => need(req, Get).and_then(|_| ok(&catalog().history()?)),
        ["rate"] => {
            need(req, Post)?;
            let body: RateRequest = req.json()?;
            host.dispatch(Command::Rate { video_id: Some(body.video_id), rating: body.rating })?;
            ack()
        }
        ["artwork"] => {
            need(req, Get)?;
            let url = req.query_nonempty("url").ok_or_else(|| ApiError::bad_request("url is required"))?;
            let size = match req.query_nonempty("size") {
                Some(s) => Some(s.parse::<u32>().map_err(|_| ApiError::bad_request("size must be a number"))?),
                None => None,
            };
            let art = host.artwork(url, size)?;
            let reply = Reply::bytes(200, &art.content_type, art.bytes)
                .with_header("Cache-Control", &format!("private, max-age={ARTWORK_MAX_AGE_SECS}"));
            Ok(Routed::Reply(reply))
        }
        ["auth"] => need(req, Get).and_then(|_| ok(&account().status())),
        ["auth", "headers"] => {
            need(req, Post)?;
            let body: LoginHeadersRequest = req.json()?;
            let status = account().login_with_headers(&body.headers)?;
            host.emit(Event::AuthChanged { status: status.clone() });
            ok(&status)
        }
        ["auth", "cookies"] => {
            need(req, Post)?;
            let body: LoginCookiesRequest = req.json()?;
            let status = account().login_with_cookies(&body.cookies)?;
            host.emit(Event::AuthChanged { status: status.clone() });
            ok(&status)
        }
        ["auth", "oauth", "start"] => {
            need(req, Post)?;
            let body: OAuthStartRequest = req.json()?;
            ok(&account().oauth_start(&body.client_id, &body.client_secret)?)
        }
        ["auth", "oauth", "poll"] => {
            need(req, Post)?;
            let poll = account().oauth_poll()?;
            if let OAuthPoll::Done { status } = &poll {
                host.emit(Event::AuthChanged { status: status.clone() });
            }
            ok(&poll)
        }
        ["auth", "browser", "start"] => {
            need(req, Post)?;
            let st = account().browser_login_start()?;
            if st.is_active() {
                state.browser_login_reported.store(false, Ordering::SeqCst);
            }
            ok(&st)
        }
        ["auth", "browser", "status"] => {
            need(req, Get)?;
            let st = account().browser_login_status()?;
            state.report_browser_login(host, &st);
            ok(&st)
        }
        ["auth", "browser", "cancel"] => {
            need(req, Post)?;
            let st = account().browser_login_cancel()?;
            state.report_browser_login(host, &st);
            ack()
        }
        ["auth", "browser", "finish"] => {
            need(req, Post)?;
            let st = account().browser_login_finish()?;
            state.report_browser_login(host, &st);
            ack()
        }
        ["open_url"] => {
            need(req, Post)?;
            let body: OpenUrlRequest = req.json()?;
            let url = body.url.trim();
            if !is_allowed_open_url(url) {
                return Err(ApiError::bad_request(
                    "only https://music.youtube.com and https://accounts.google.com URLs can be opened",
                ));
            }
            host.open_url(url)?;
            ack()
        }
        ["auth", "refresh"] => need(req, Post).and_then(|_| ok(&account().refresh()?)),
        ["auth", "logout"] => {
            need(req, Post)?;
            account().logout()?;
            host.emit(Event::AuthChanged { status: account().status() });
            ack()
        }
        ["room"] => need(req, Get).and_then(|_| ok(&host.room_status())),
        ["room", "host"] => {
            need(req, Post)?;
            let body: gengfi_model::api::RoomHostRequest = req.json()?;
            ok(&host.room_host(&body)?)
        }
        ["room", "join"] => {
            need(req, Post)?;
            let body: gengfi_model::api::RoomJoinRequest = req.json()?;
            ok(&host.room_join(&body.code, &body.name)?)
        }
        ["room", "say"] => {
            need(req, Post)?;
            let body: gengfi_model::api::RoomSayRequest = req.json()?;
            ok(&host.room_say(&body)?)
        }
        ["room", "lead"] => {
            need(req, Post)?;
            let body: gengfi_model::api::RoomMemberRequest = req.json()?;
            ok(&host.room_lead(body.member)?)
        }
        ["room", "remove"] => {
            need(req, Post)?;
            let body: gengfi_model::api::RoomMemberRequest = req.json()?;
            let member = body.member.ok_or_else(|| gengfi_model::GengfiError::invalid("which guest?"))?;
            ok(&host.room_remove(member)?)
        }
        ["room", "leave"] => {
            need(req, Post)?;
            host.room_leave();
            ok(&host.room_status())
        }
        ["listen"] => {
            need(req, Post)?;
            let body: gengfi_model::api::ListenRequest = req.json()?;
            let link = gengfi_model::listen::ListenLink::parse(&body.link)
                .ok_or_else(|| ApiError::bad_request("this isn't a Geng-fi link"))?;
            // Only announced: the app asks the user before anything plays.
            host.emit(Event::ListenLink { link });
            ack()
        }
        ["spectrum"] => {
            need(req, Get)?;
            // 8..=128 bands, 48 by default.
            let bands = req.query_param("bands").and_then(|b| b.parse::<usize>().ok()).unwrap_or(48).clamp(8, 128);
            ok(&serde_json::json!({ "bands": host.spectrum(bands) }))
        }
        ["diagnostics"] => {
            need(req, Get)?;
            let mut d = host.diagnostics();
            d.api_clients = u32::try_from(sse_clients).unwrap_or(u32::MAX);
            ok(&d)
        }
        ["extensions"] => need(req, Get).and_then(|_| ok(&host.extensions())),
        ["stats"] => {
            need(req, Get)?;
            let range = match req.query_param("range") {
                Some(r) => gengfi_model::StatsRange::parse(r).ok_or_else(|| ApiError::bad_request("unknown range"))?,
                None => gengfi_model::StatsRange::default(),
            };
            ok(&host.stats(range)?)
        }
        ["blocklist"] => need(req, Get).and_then(|_| ok(&host.blocklist()?)),
        ["ext", id, rest @ ..] => extension(host, req, id, rest),
        ["overlay"] => {
            need(req, Post)?;
            let action: OverlayAction = req.json()?;
            host.dispatch(Command::Overlay(action))?;
            ack()
        }
        ["shutdown"] => {
            need(req, Post)?;
            Reply::json(&Ack::OK).map(Routed::ReplyThenShutdown)
        }
        _ => Err(ApiError::not_found(&req.path)),
    }
}

fn volume(host: &Arc<dyn Host>, body: VolumeRequest) -> RouteResult {
    let mut commands = Vec::new();
    if let Some(volume) = body.volume {
        commands.push(Command::SetVolume { volume: volume.min(100) });
    }
    if let Some(delta) = body.delta {
        commands.push(Command::ChangeVolume { delta });
    }
    if let Some(muted) = body.muted {
        commands.push(Command::SetMuted { muted });
    }
    if commands.is_empty() {
        return Err(ApiError::bad_request("volume, delta or muted required"));
    }
    for c in commands {
        host.dispatch(c)?;
    }
    ack()
}

/// Headers never forwarded to extensions (credentials, hop-by-hop).
const HIDDEN_REQUEST_HEADERS: &[&str] = &["authorization", "cookie", "connection", "transfer-encoding"];
/// Headers an extension may not set (framing is ours; no CORS).
const BLOCKED_RESPONSE_HEADERS: &[&str] =
    &["content-length", "transfer-encoding", "connection", "content-type", "set-cookie"];

fn extension(host: &Arc<dyn Host>, req: &ApiRequest, id: &str, rest: &[&str]) -> RouteResult {
    let path = format!("/{}", rest.join("/"));
    let request = ExtHttpRequest {
        method: req.method().as_str().to_owned(),
        path,
        query: req.query.iter().filter(|(k, _)| k != TOKEN_QUERY_PARAM).cloned().collect(),
        headers: req
            .headers
            .iter()
            .filter(|(k, _)| !HIDDEN_REQUEST_HEADERS.iter().any(|h| k.eq_ignore_ascii_case(h)))
            .cloned()
            .collect(),
        body: req.body.clone(),
    };
    let resp = host.extension_http(id, request)?;
    let status = if (100..=599).contains(&resp.status) { resp.status } else { 500 };
    let mut reply = Reply::bytes(status, &resp.content_type, resp.body);
    for (k, v) in resp.headers {
        let lower = k.to_ascii_lowercase();
        if BLOCKED_RESPONSE_HEADERS.contains(&lower.as_str()) || lower.starts_with("access-control-") {
            continue;
        }
        reply.headers.push((k, v));
    }
    Ok(Routed::Reply(reply))
}
