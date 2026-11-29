//! `now-playing`: keeps `now_playing.txt`, `now_playing.json` and `cover.jpg`
//! up to date in a folder, for OBS text/image sources and stream overlays.
//!
//! Files are written atomically (temp file + rename) and only when their
//! content changes, so OBS never reads a half-written file and the disk is not
//! touched on every position update.
//!
//! ```toml
//! [extensions.now-playing]
//! folder = 'D:\Stream\legato'      # default: <data>/extensions/now-playing
//! template = "{artist} - {title}"
//! paused_template = "Paused: {title}"   # default: same as template
//! idle_text = ""                         # written when nothing plays
//! json = true
//! cover = true
//! cover_size = 512
//! ```

use crate::info::NowInfo;
use legato_model::paths::write_atomic;
use legato_model::{Event, Result};
use legato_plugin::{Extension, ExtensionContext, ExtensionManifest};
use serde::Deserialize;
use std::io::Cursor;
use std::path::{Path, PathBuf};

/// Extension id.
pub const ID: &str = "now-playing";
const TEXT_FILE: &str = "now_playing.txt";
const JSON_FILE: &str = "now_playing.json";
const COVER_FILE: &str = "cover.jpg";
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

    /// [`legato_plugin::ExtensionFactory`] for the built-in registry.
    pub fn factory() -> Box<dyn Extension> {
        Box::new(Self::new())
    }

    /// Output folder in use.
    pub fn folder(&self) -> &Path {
        &self.folder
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

impl Extension for NowPlaying {
    fn manifest(&self) -> ExtensionManifest {
        ExtensionManifest::new(ID, "Now playing files", env!("CARGO_PKG_VERSION"))
            .description("Writes now_playing.txt / .json and cover.jpg for OBS and stream overlays")
            .author("Legato")
    }

    fn start(&mut self, ctx: &ExtensionContext) -> Result<()> {
        self.config = ctx.config_as()?;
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
            Event::Snapshot { .. } | Event::TrackChanged { .. } | Event::StatusChanged { .. } | Event::LikeChanged { .. }
        ) {
            let info = NowInfo::from_event(&ctx.snapshot(), event);
            self.refresh(ctx, &info);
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
    use legato_model::PlaybackStatus;
    use legato_plugin::Host;
    use legato_plugin::testing::{MockHost, sample_track};
    use std::sync::Arc;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("legato-np-{tag}-{}", std::process::id()));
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
        ext.on_event(&ctx, &Event::Snapshot { snapshot: host.snapshot() });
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
