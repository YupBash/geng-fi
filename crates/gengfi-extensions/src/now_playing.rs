//! `now-playing`: keeps `now_playing.txt`, `now_playing.json` and `cover.jpg`
//! up to date in a folder, for OBS text/image sources and stream overlays.
//!
//! Files are written atomically (temp file + rename) and only when their
//! content changes, so OBS never reads a half-written file and the disk is not
//! touched on every position update.
//!
//! ```toml
//! [extensions.now-playing]
//! folder = 'D:\Stream\gengfi'      # default: <data>/extensions/now-playing
//! template = "{artist} - {title}"
//! paused_template = "Paused: {title}"   # default: same as template
//! idle_text = ""                         # written when nothing plays
//! json = true
//! cover = true
//! cover_size = 512
//! ```
//!
//! HTTP (under `/api/v1/ext/now-playing`): `GET /status` returns the output
//! folder, the file paths and the text settings ([`NowPlayingStatus`]);
//! `PUT /config` with `{ "template", "paused_template", "idle_text" }` saves
//! them to `<data>/extensions/now-playing/settings.json` (which overrides the
//! `config.toml` table) and rewrites the files right away.

use crate::info::NowInfo;
use gengfi_model::paths::write_atomic;
use gengfi_model::{Event, Result};
use gengfi_plugin::{ExtHttpRequest, ExtHttpResponse, Extension, ExtensionContext, ExtensionManifest};
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use std::path::{Path, PathBuf};

/// Extension id.
pub const ID: &str = "now-playing";
const TEXT_FILE: &str = "now_playing.txt";
const JSON_FILE: &str = "now_playing.json";
const COVER_FILE: &str = "cover.jpg";
/// Text settings saved from the GUI (in the extension's data directory).
pub const SETTINGS_FILE: &str = "settings.json";
/// Longest accepted template.
const MAX_TEMPLATE_CHARS: usize = 500;
/// Artwork larger than this is rejected (bounded memory).
const MAX_ARTWORK_BYTES: usize = 8 * 1024 * 1024;
const MAX_ARTWORK_SIDE: u32 = 4096;

/// `[extensions.now-playing]` table.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct NowPlayingConfig {
    /// Output folder; defaults to the extension's data directory.
    pub folder: Option<PathBuf>,
    /// Text template (`{title}`, `{artist}`, `{album}`, `{status}`, `{duration}`, `{url}`, ...).
    pub template: String,
    /// Template used while paused (defaults to `template`).
    pub paused_template: Option<String>,
    /// Text written when nothing is playing.
    pub idle_text: String,
    /// Write `now_playing.json`.
    pub json: bool,
    /// Write `cover.jpg`.
    pub cover: bool,
    /// Requested artwork size in pixels.
    pub cover_size: u32,
}

impl Default for NowPlayingConfig {
    fn default() -> Self {
        Self {
            folder: None,
            template: "{artist} - {title}".into(),
            paused_template: None,
            idle_text: String::new(),
            json: true,
            cover: true,
            cover_size: 512,
        }
    }
}

/// Body of `PUT /config`: the text settings editable from the GUI.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextSettings {
    pub template: String,
    /// Empty = same as `template`.
    pub paused_template: String,
    pub idle_text: String,
}

/// Body of `GET /status`.
#[derive(Clone, Debug, Serialize)]
pub struct NowPlayingStatus {
    /// Folder holding the files.
    pub folder: String,
    pub text_file: String,
    /// `None` when JSON output is off.
    pub json_file: Option<String>,
    /// `None` when cover output is off.
    pub cover_file: Option<String>,
    pub template: String,
    pub paused_template: String,
    pub idle_text: String,
    /// What `now_playing.txt` contains right now.
    pub current_text: String,
    /// The folder comes from `config.toml` (`folder = ...`).
    pub custom_folder: bool,
}

/// The `now-playing` extension.
#[derive(Default)]
pub struct NowPlaying {
    config: NowPlayingConfig,
    folder: PathBuf,
    last_text: Option<String>,
    last_json: Option<String>,
    /// Video id whose cover is on disk (`Some("")` = no cover file).
    last_cover: Option<String>,
}

impl NowPlaying {
    /// Creates the extension with default settings (configured in `start`).
    pub fn new() -> Self {
        Self::default()
    }

    /// [`gengfi_plugin::ExtensionFactory`] for the built-in registry.
    pub fn factory() -> Box<dyn Extension> {
        Box::new(Self::new())
    }

    /// Output folder in use.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Current status (for `GET /status`).
    pub fn status(&self) -> NowPlayingStatus {
        let path = |name: &str| self.folder.join(name).display().to_string();
        NowPlayingStatus {
            folder: self.folder.display().to_string(),
            text_file: path(TEXT_FILE),
            json_file: self.config.json.then(|| path(JSON_FILE)),
            cover_file: self.config.cover.then(|| path(COVER_FILE)),
            template: self.config.template.clone(),
            paused_template: self.config.paused_template.clone().unwrap_or_default(),
            idle_text: self.config.idle_text.clone(),
            current_text: self.last_text.clone().unwrap_or_default(),
            custom_folder: self.config.folder.is_some(),
        }
    }

    fn put_config(&mut self, ctx: &ExtensionContext, body: &[u8]) -> std::result::Result<(), String> {
        let mut s: TextSettings = serde_json::from_slice(body).map_err(|e| format!("Invalid settings: {e}"))?;
        for field in [&mut s.template, &mut s.paused_template, &mut s.idle_text] {
            *field = field.replace(['\r', '\n'], " ").trim_end().to_owned();
            if field.chars().count() > MAX_TEMPLATE_CHARS {
                return Err(format!("Keep each text under {MAX_TEMPLATE_CHARS} characters."));
            }
        }
        if s.template.trim().is_empty() {
            return Err("The template can't be empty. Try {artist} - {title}.".into());
        }
        let json = serde_json::to_vec_pretty(&s).map_err(|e| e.to_string())?;
        write_atomic(&ctx.data_dir().join(SETTINGS_FILE), &json)
            .map_err(|e| format!("Couldn't save the settings ({e}). Check that the data folder is writable."))?;
        apply_text_settings(&mut self.config, s);
        self.last_text = None;
        let info = NowInfo::from_snapshot(&ctx.snapshot());
        self.refresh(ctx, &info);
        Ok(())
    }

    fn refresh(&mut self, ctx: &ExtensionContext, info: &NowInfo) {
        let text = self.text_for(info);
        if self.last_text.as_deref() != Some(text.as_str()) {
            match write_atomic(&self.folder.join(TEXT_FILE), text.as_bytes()) {
                Ok(()) => self.last_text = Some(text),
                Err(e) => tracing::warn!("now-playing: cannot write {TEXT_FILE}: {e}"),
            }
        }
        if self.config.json {
            match serde_json::to_string_pretty(info) {
                Ok(json) if self.last_json.as_deref() != Some(json.as_str()) => {
                    match write_atomic(&self.folder.join(JSON_FILE), json.as_bytes()) {
                        Ok(()) => self.last_json = Some(json),
                        Err(e) => tracing::warn!("now-playing: cannot write {JSON_FILE}: {e}"),
                    }
                }
                Ok(_) => {}
                Err(e) => tracing::warn!("now-playing: cannot serialize state: {e}"),
            }
        }
        if self.config.cover && self.last_cover.as_deref() != Some(info.video_id.as_str()) {
            self.update_cover(ctx, info);
        }
    }

    fn text_for(&self, info: &NowInfo) -> String {
        if !info.has_track() || info.status == "stopped" {
            return self.config.idle_text.clone();
        }
        let template = match (&self.config.paused_template, info.status) {
            (Some(paused), "paused") => paused,
            _ => &self.config.template,
        };
        info.render(template)
    }

    fn update_cover(&mut self, ctx: &ExtensionContext, info: &NowInfo) {
        let path = self.folder.join(COVER_FILE);
        let bytes = if info.thumbnail.is_empty() {
            None
        } else {
            match ctx.host().artwork(&info.thumbnail, Some(self.config.cover_size)) {
                Ok(art) => match to_jpeg(&art.bytes) {
                    Ok(jpeg) => Some(jpeg),
                    Err(e) => {
                        tracing::warn!("now-playing: artwork for {} unusable: {e}", info.video_id);
                        None
                    }
                },
                Err(e) => {
                    tracing::warn!("now-playing: artwork for {} unavailable: {e}", info.video_id);
                    None
                }
            }
        };
        let result = match bytes {
            Some(jpeg) => write_atomic(&path, &jpeg),
            // Never leave the previous track's cover behind.
            None => match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            },
        };
        match result {
            Ok(()) => self.last_cover = Some(info.video_id.clone()),
            Err(e) => tracing::warn!("now-playing: cannot update {COVER_FILE}: {e}"),
        }
    }
}

/// Returns JPEG bytes: JPEG input is passed through, other formats (PNG, WebP)
/// are decoded with size limits and re-encoded.
fn to_jpeg(bytes: &[u8]) -> std::result::Result<Vec<u8>, String> {
    if bytes.len() > MAX_ARTWORK_BYTES {
        return Err(format!("{} bytes is too large", bytes.len()));
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Ok(bytes.to_vec());
    }
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_ARTWORK_SIDE);
    limits.max_image_height = Some(MAX_ARTWORK_SIDE);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let rgb = reader.decode().map_err(|e| e.to_string())?.to_rgb8();
    let mut out = Vec::with_capacity(64 * 1024);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90).encode_image(&rgb).map_err(|e| e.to_string())?;
    Ok(out)
}

fn apply_text_settings(config: &mut NowPlayingConfig, s: TextSettings) {
    config.template = s.template;
    config.paused_template = (!s.paused_template.trim().is_empty()).then_some(s.paused_template);
    config.idle_text = s.idle_text;
}

/// Reads the GUI-saved text settings, if any.
fn saved_settings(data_dir: &Path) -> Option<TextSettings> {
    let bytes = std::fs::read(data_dir.join(SETTINGS_FILE)).ok()?;
    serde_json::from_slice(&bytes)
        .map_err(|e| tracing::warn!("now-playing: ignoring unreadable {SETTINGS_FILE}: {e}"))
        .ok()
}

impl Extension for NowPlaying {
    fn manifest(&self) -> ExtensionManifest {
        ExtensionManifest::new(ID, "Now playing files", env!("CARGO_PKG_VERSION"))
            .description("Writes now_playing.txt / .json and cover.jpg for OBS and stream overlays")
            .author("Geng-fi")
    }

    fn start(&mut self, ctx: &ExtensionContext) -> Result<()> {
        self.config = ctx.config_as()?;
        if let Some(saved) = saved_settings(ctx.data_dir()).filter(|s| !s.template.trim().is_empty()) {
            apply_text_settings(&mut self.config, saved);
        }
        self.folder = match &self.config.folder {
            Some(folder) => folder.clone(),
            None => ctx.data_dir().to_path_buf(),
        };
        std::fs::create_dir_all(&self.folder)?;
        let info = NowInfo::from_snapshot(&ctx.snapshot());
        self.refresh(ctx, &info);
        Ok(())
    }

    fn on_event(&mut self, ctx: &ExtensionContext, event: &Event) {
        if matches!(
            event,
            Event::Snapshot { .. }
                | Event::TrackChanged { .. }
                | Event::StatusChanged { .. }
                | Event::LikeChanged { .. }
        ) {
            let info = NowInfo::from_event(&ctx.snapshot(), event);
            self.refresh(ctx, &info);
        }
    }

    fn on_http(&mut self, ctx: &ExtensionContext, req: &ExtHttpRequest) -> Option<ExtHttpResponse> {
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/status" | "/") => Some(ExtHttpResponse::json(&self.status())),
            ("PUT" | "POST", "/config") => Some(match self.put_config(ctx, &req.body) {
                Ok(()) => ExtHttpResponse::json(&self.status()),
                Err(e) => {
                    let mut resp = ExtHttpResponse::json(&gengfi_model::api::ApiErrorBody {
                        error: gengfi_model::GengfiError::invalid(e),
                    });
                    resp.status = 400;
                    resp
                }
            }),
            _ => None,
        }
    }

    fn stop(&mut self, ctx: &ExtensionContext) {
        // Leave an idle state behind so overlays don't show a stale track.
        let idle = NowInfo { status: "stopped", ..NowInfo::default() };
        self.refresh(ctx, &idle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::PlaybackStatus;
    use gengfi_plugin::Host;
    use gengfi_plugin::testing::{MockHost, sample_track};
    use std::sync::Arc;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gengfi-np-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn mtime(path: &Path) -> std::time::SystemTime {
        std::fs::metadata(path).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH)
    }

    #[test]
    fn writes_files_on_changes_only() {
        let dir = temp_dir("write");
        let host = MockHost::new();
        let config = serde_json::json!({ "folder": dir, "paused_template": "Paused: {title}" });
        let ctx = ExtensionContext::new(host.clone(), ID, config, dir.join("data"));
        let mut ext = NowPlaying::new();
        ext.start(&ctx).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join(TEXT_FILE)).unwrap(), "");
        assert!(!dir.join(COVER_FILE).exists());

        let track = sample_track("abc", "Song", "Artist");
        host.set_playing(track.clone());
        let item = host.snapshot().current;
        ext.on_event(&ctx, &Event::TrackChanged { item, index: Some(0) });
        assert_eq!(std::fs::read_to_string(dir.join(TEXT_FILE)).unwrap(), "Artist - Song");
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join(JSON_FILE)).unwrap()).unwrap();
        assert_eq!(json["video_id"], "abc");
        assert_eq!(json["status"], "playing");
        // MockHost serves a PNG (currently with a corrupt CRC, in which case no
        // cover is written); whatever is on disk must be a JPEG.
        if let Ok(cover) = std::fs::read(dir.join(COVER_FILE)) {
            assert!(cover.starts_with(&[0xFF, 0xD8, 0xFF]), "cover is re-encoded as JPEG");
        }

        // Same state again: nothing rewritten.
        let before = mtime(&dir.join(TEXT_FILE));
        std::thread::sleep(std::time::Duration::from_millis(30));
        ext.on_event(&ctx, &Event::Snapshot { snapshot: Box::new(host.snapshot()) });
        assert_eq!(mtime(&dir.join(TEXT_FILE)), before);

        ext.on_event(&ctx, &Event::StatusChanged { status: PlaybackStatus::Paused });
        assert_eq!(std::fs::read_to_string(dir.join(TEXT_FILE)).unwrap(), "Paused: Song");

        ext.stop(&ctx);
        assert_eq!(std::fs::read_to_string(dir.join(TEXT_FILE)).unwrap(), "");
        assert!(!dir.join(COVER_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_folder_is_data_dir_and_bad_config_fails() {
        let dir = temp_dir("default");
        let host: Arc<MockHost> = MockHost::new();
        let ctx = ExtensionContext::new(host.clone(), ID, serde_json::Value::Null, dir.clone());
        let mut ext = NowPlaying::new();
        ext.start(&ctx).unwrap();
        assert_eq!(ext.folder(), dir.as_path());
        assert!(dir.join(TEXT_FILE).exists());

        let bad = ExtensionContext::new(host, ID, serde_json::json!({ "cover_size": "big" }), dir.clone());
        assert!(NowPlaying::new().start(&bad).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_and_template_editing() {
        let dir = temp_dir("http");
        let host = MockHost::new();
        let ctx = ExtensionContext::new(host.clone(), ID, serde_json::Value::Null, dir.clone());
        let mut ext = NowPlaying::new();
        ext.start(&ctx).unwrap();
        host.set_playing(sample_track("abc", "Song", "Artist"));
        let item = host.snapshot().current;
        ext.on_event(&ctx, &Event::TrackChanged { item, index: Some(0) });

        let get = ExtHttpRequest { method: "GET".into(), path: "/status".into(), ..Default::default() };
        let resp = ext.on_http(&ctx, &get).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&resp.body).unwrap();
        assert_eq!(v["folder"], dir.display().to_string());
        assert!(v["text_file"].as_str().unwrap().ends_with(TEXT_FILE));
        assert_eq!(v["template"], "{artist} - {title}");
        assert_eq!(v["current_text"], "Artist - Song");
        assert_eq!(v["custom_folder"], false);

        let body =
            serde_json::to_vec(&serde_json::json!({"template": "{title} by {artist}\n", "idle_text": "Nothing"}))
                .unwrap();
        let put = ExtHttpRequest { method: "PUT".into(), path: "/config".into(), body, ..Default::default() };
        let resp = ext.on_http(&ctx, &put).unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(std::fs::read_to_string(dir.join(TEXT_FILE)).unwrap(), "Song by Artist");
        assert!(dir.join(SETTINGS_FILE).is_file());

        // Saved settings survive a restart and win over the (absent) toml table.
        let mut again = NowPlaying::new();
        again.start(&ctx).unwrap();
        assert_eq!(again.status().template, "Song by Artist".replace("Song", "{title}").replace("Artist", "{artist}"));
        assert_eq!(again.status().idle_text, "Nothing");

        let empty = serde_json::to_vec(&serde_json::json!({"template": "  "})).unwrap();
        let bad = ExtHttpRequest { method: "PUT".into(), path: "/config".into(), body: empty, ..Default::default() };
        assert_eq!(ext.on_http(&ctx, &bad).unwrap().status, 400);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn jpeg_conversion_rejects_garbage() {
        assert!(to_jpeg(b"not an image").is_err());
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(4, 3, image::Rgba([200, 30, 30, 255]))
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let jpeg = to_jpeg(&png).unwrap();
        assert!(jpeg.starts_with(&[0xFF, 0xD8, 0xFF]));
        assert_eq!(image::load_from_memory(&jpeg).unwrap().width(), 4);
        assert_eq!(to_jpeg(&[0xFF, 0xD8, 0xFF, 0x00]).unwrap(), vec![0xFF, 0xD8, 0xFF, 0x00]);
    }
}
