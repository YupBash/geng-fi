//! In-game mini player ("overlay").
//!
//! The overlay is a **separate top-most layered window owned by the Geng-fi
//! process**: it never injects into, hooks, or reads the game, which is what
//! makes it safe with anti-cheat systems such as Valve's Trusted Mode. It is
//! visible over borderless/windowed games (not over exclusive fullscreen).
//!
//! * click-through by default (`WS_EX_TRANSPARENT`), never activated
//!   (`WS_EX_NOACTIVATE`, `SW_SHOWNOACTIVATE`, `MA_NOACTIVATE`), so it cannot
//!   steal focus or input from the game;
//! * an interactive mode (toggled at runtime) accepts clicks on the
//!   previous / play-pause / next / like buttons and can be dragged;
//! * painted in software into a premultiplied 32-bpp buffer (text rasterised
//!   by GDI into an offscreen DIB) and pushed with `UpdateLayeredWindow`.
//!
//! [`render_overlay`] is the pure painter used by the window and by tests.

mod layout;
mod paint;
mod raster;
mod text;
mod window;

pub use window::OverlayService;

use gengfi_model::{Command, GengfiError, PlaybackStatus, PlayerSnapshot, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Largest artwork side kept in memory (larger images are downscaled once).
pub const MAX_ARTWORK_PX: u32 = 256;

/// Decoded artwork (straight-alpha RGBA, at most [`MAX_ARTWORK_PX`] per side).
#[derive(Clone, PartialEq, Eq)]
pub struct Artwork {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for Artwork {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Artwork({}x{})", self.width, self.height)
    }
}

impl Artwork {
    /// Decodes JPEG / PNG / WebP bytes, downscaling to [`MAX_ARTWORK_PX`].
    pub fn decode(bytes: &[u8]) -> Result<Artwork> {
        let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|e| GengfiError::parse(format!("artwork: {e}")))?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(128 * 1024 * 1024);
        reader.limits(limits);
        let img = reader.decode().map_err(|e| GengfiError::parse(format!("artwork: {e}")))?;
        let img = if img.width() > MAX_ARTWORK_PX || img.height() > MAX_ARTWORK_PX {
            img.resize(MAX_ARTWORK_PX, MAX_ARTWORK_PX, image::imageops::FilterType::Triangle)
        } else {
            img
        };
        let rgba = img.to_rgba8();
        Ok(Artwork { width: rgba.width(), height: rgba.height(), rgba: rgba.into_raw() })
    }

    /// Builds artwork from raw RGBA pixels (validated length).
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Result<Artwork> {
        if width == 0 || height == 0 || rgba.len() != width as usize * height as usize * 4 {
            return Err(GengfiError::invalid("artwork buffer size mismatch"));
        }
        Ok(Artwork { width, height, rgba })
    }
}

/// Everything the overlay displays.
#[derive(Clone, Debug, PartialEq)]
pub struct OverlayModel {
    /// Empty when nothing is playing.
    pub title: String,
    pub artists: String,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub playing: bool,
    pub liked: bool,
    pub artwork: Option<Arc<Artwork>>,
    /// Interactive mode (buttons active, accent border).
    pub interactive: bool,
    /// Accent color (progress bar, like heart), RGB.
    pub accent: [u8; 3],
    /// Button under the mouse (interactive mode only).
    pub hovered: Option<OverlayButton>,
    /// Stable identity of the current track (video id), used for auto-hide.
    pub track_key: String,
    /// Line of the synced lyrics being sung (shown instead of the artists).
    pub lyric: Option<String>,
}

impl Default for OverlayModel {
    fn default() -> Self {
        Self {
            title: String::new(),
            artists: String::new(),
            position_ms: 0,
            duration_ms: None,
            playing: false,
            liked: false,
            artwork: None,
            interactive: false,
            accent: DEFAULT_ACCENT,
            hovered: None,
            track_key: String::new(),
            lyric: None,
        }
    }
}

/// Default accent: the "Ghost" violet (`#a78bfa`).
pub const DEFAULT_ACCENT: [u8; 3] = [0xa7, 0x8b, 0xfa];

impl OverlayModel {
    /// Builds a model from a player snapshot at `now_ms` (unix ms, used to
    /// extrapolate the position).
    pub fn from_snapshot(snapshot: &PlayerSnapshot, now_ms: u64, artwork: Option<Arc<Artwork>>) -> OverlayModel {
        let mut m = OverlayModel {
            position_ms: snapshot.position_at(now_ms),
            duration_ms: snapshot.duration_ms,
            ..Default::default()
        };
        m.playing = snapshot.status == PlaybackStatus::Playing;
        if let Some(item) = &snapshot.current {
            m.title = item.track.title.clone();
            m.artists = item.track.artist_line();
            m.liked = item.track.like_status == Some(gengfi_model::LikeStatus::Like);
            m.duration_ms = snapshot.duration_ms.or(item.track.duration_ms);
            m.track_key = item.track.video_id.as_str().to_owned();
            m.artwork = artwork;
        }
        m
    }

    /// `true` when a track is loaded.
    pub fn has_track(&self) -> bool {
        !self.title.is_empty()
    }
}

/// Clickable areas of the overlay (interactive mode).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverlayButton {
    Previous,
    PlayPause,
    Next,
    Like,
}

impl OverlayButton {
    /// Command sent when the button is clicked.
    pub fn command(self) -> Command {
        match self {
            OverlayButton::Previous => Command::Previous,
            OverlayButton::PlayPause => Command::TogglePlay,
            OverlayButton::Next => Command::Next,
            OverlayButton::Like => Command::ToggleLikeCurrent,
        }
    }
}

/// Where the overlay sits on its monitor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "anchor")]
pub enum OverlayPosition {
    TopLeft,
    #[default]
    TopRight,
    BottomLeft,
    BottomRight,
    /// Logical (96-dpi) pixels from the monitor's top-left corner.
    Custom {
        x: i32,
        y: i32,
    },
}

/// Overlay settings (`[overlay]` in config.toml).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayConfig {
    pub position: OverlayPosition,
    /// Monitor index: 0 = primary, then the others in system order.
    pub monitor: usize,
    /// Distance from the monitor edges, logical pixels (presets only).
    pub margin: i32,
    /// Logical size of the card at scale 1.
    pub width: u32,
    pub height: u32,
    /// Extra user scale on top of the monitor DPI scale (0.5..=3).
    pub scale: f32,
    /// Whole-window opacity, 0.1..=1.
    pub opacity: f32,
    /// Hide automatically this many seconds after the last track change
    /// (`None` = stay visible). Never hides while interactive.
    pub auto_hide_secs: Option<u32>,
    /// Keep clear of the taskbar (work area) instead of the full monitor.
    pub respect_taskbar: bool,
    /// Accent color as `#rrggbb`.
    pub accent: String,
    /// How often `HWND_TOPMOST` is re-asserted, milliseconds.
    pub topmost_interval_ms: u32,
    /// Show the current line of synced lyrics (in place of the artists).
    pub lyrics: bool,
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            position: OverlayPosition::TopRight,
            monitor: 0,
            margin: 24,
            width: 360,
            height: 100,
            scale: 1.0,
            opacity: 0.94,
            auto_hide_secs: None,
            respect_taskbar: false,
            accent: "#a78bfa".into(),
            topmost_interval_ms: 2000,
            lyrics: true,
        }
    }
}

impl OverlayConfig {
    /// Parsed accent color (falls back to the default on invalid input).
    pub fn accent_rgb(&self) -> [u8; 3] {
        parse_hex_color(&self.accent).unwrap_or(DEFAULT_ACCENT)
    }

    /// Clamped user scale.
    pub fn effective_scale(&self) -> f32 {
        if self.scale.is_finite() { self.scale.clamp(0.5, 3.0) } else { 1.0 }
    }

    /// Clamped opacity as a byte for `BLENDFUNCTION::SourceConstantAlpha`.
    pub fn alpha_byte(&self) -> u8 {
        let o = if self.opacity.is_finite() { self.opacity.clamp(0.1, 1.0) } else { 1.0 };
        (o * 255.0).round() as u8
    }

    /// Physical size of the window for a monitor DPI scale.
    pub fn physical_size(&self, dpi_scale: f32) -> (u32, u32) {
        let s = self.effective_scale() * dpi_scale.max(0.5);
        let w = (self.width.clamp(200, 1200) as f32 * s).round() as u32;
        let h = (self.height.clamp(60, 400) as f32 * s).round() as u32;
        (w, h)
    }
}

/// Parses `#rrggbb` / `rrggbb`.
pub fn parse_hex_color(s: &str) -> Option<[u8; 3]> {
    let hex = s.trim().trim_start_matches('#');
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let p = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some([p(0)?, p(2)?, p(4)?])
}

/// Notifications from the overlay window.
#[derive(Clone, Debug, PartialEq)]
pub enum OverlayEvent {
    /// A button was clicked in interactive mode.
    Command(Command),
    /// The user dragged the overlay; persist this as the new position.
    Moved { monitor: usize, position: OverlayPosition },
    /// Visibility or interactivity changed (mirror it as `Event::OverlayChanged`).
    StateChanged { visible: bool, interactive: bool },
}

/// Renders the overlay offscreen and returns straight-alpha RGBA pixels
/// (`width * height * 4` bytes). `dpi_scale` = monitor DPI / 96 (times any user
/// scale). Text is rasterised by GDI into a memory DC (no window involved).
pub fn render_overlay(model: &OverlayModel, width: u32, height: u32, dpi_scale: f32) -> Vec<u8> {
    let (w, h) = (width.clamp(1, 4096) as usize, height.clamp(1, 4096) as usize);
    let mut buf = vec![0u8; w * h * 4];
    {
        let mut pix = raster::Pixmap { w, h, px: &mut buf };
        let mut text = text::TextRenderer::new();
        paint::paint(&mut pix, &mut text, model, dpi_scale);
    }
    raster::bgra_premul_to_rgba(&mut buf);
    buf
}

/// `m:ss` or `h:mm:ss`.
pub fn format_time(ms: u64) -> String {
    let total = ms / 1000;
    let (h, m, s) = (total / 3600, (total / 60) % 60, total % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_and_times() {
        assert_eq!(parse_hex_color("#ff4d6d"), Some([255, 77, 109]));
        assert_eq!(parse_hex_color("00FF00"), Some([0, 255, 0]));
        assert_eq!(parse_hex_color("#fff"), None);
        assert_eq!(parse_hex_color("#gggggg"), None);
        assert_eq!(format_time(0), "0:00");
        assert_eq!(format_time(61_999), "1:01");
        assert_eq!(format_time(3_723_000), "1:02:03");
    }

    #[test]
    fn config_serde_defaults() {
        let c: OverlayConfig =
            serde_json::from_str(r#"{"position":{"anchor":"custom","x":10,"y":20},"opacity":2.0}"#).unwrap();
        assert_eq!(c.position, OverlayPosition::Custom { x: 10, y: 20 });
        assert_eq!(c.width, 360);
        assert_eq!(c.alpha_byte(), 255);
        assert_eq!(c.physical_size(1.5), (540, 150));
        let d: OverlayConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(d, OverlayConfig::default());
    }

    #[test]
    fn model_from_snapshot() {
        let snap = PlayerSnapshot {
            status: PlaybackStatus::Playing,
            current: Some(gengfi_model::QueueItem {
                id: 1,
                track: gengfi_model::Track {
                    video_id: "abc".into(),
                    title: "Song".into(),
                    artists: vec![gengfi_model::ArtistRef { name: "A".into(), id: None }],
                    like_status: Some(gengfi_model::LikeStatus::Like),
                    duration_ms: Some(10_000),
                    ..Default::default()
                },
                origin: None,
            }),
            position_ms: 1_000,
            captured_at_ms: 100,
            ..Default::default()
        };
        let m = OverlayModel::from_snapshot(&snap, 600, None);
        assert_eq!(m.position_ms, 1_500);
        assert!(m.playing && m.liked && m.has_track());
        assert_eq!(m.duration_ms, Some(10_000));
        assert_eq!(m.track_key, "abc");
        assert!(!OverlayModel::default().has_track());
    }

    #[test]
    fn artwork_decode_downscales() {
        let img = image::RgbaImage::from_pixel(600, 300, image::Rgba([10, 20, 30, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let art = Artwork::decode(&png).unwrap();
        assert_eq!((art.width, art.height), (256, 128));
        assert_eq!(&art.rgba[..4], &[10, 20, 30, 255]);
        assert!(Artwork::decode(b"not an image").is_err());
        assert!(Artwork::from_rgba(2, 2, vec![0; 3]).is_err());
    }
}
