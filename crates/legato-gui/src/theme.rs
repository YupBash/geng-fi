//! Visual identity: a dark palette with one warm accent, Segoe UI typography
//! (loaded at runtime when present) and Segoe Fluent icons with emoji fallbacks.

use egui::epaint::text::{FontTweak, VariationCoords};
use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle, Visuals,
};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Palette (sRGB).
pub mod palette {
    use egui::Color32;

    pub const BG: Color32 = Color32::from_rgb(0x0F, 0x10, 0x13);
    pub const SIDEBAR: Color32 = Color32::from_rgb(0x13, 0x14, 0x18);
    pub const BAR: Color32 = Color32::from_rgb(0x16, 0x17, 0x1B);
    pub const SURFACE: Color32 = Color32::from_rgb(0x1B, 0x1D, 0x22);
    pub const SURFACE_HOVER: Color32 = Color32::from_rgb(0x25, 0x27, 0x2D);
    pub const SURFACE_ACTIVE: Color32 = Color32::from_rgb(0x2E, 0x31, 0x38);
    pub const FIELD: Color32 = Color32::from_rgb(0x0B, 0x0C, 0x0E);
    pub const BORDER: Color32 = Color32::from_rgb(0x2A, 0x2D, 0x34);
    pub const TEXT: Color32 = Color32::from_rgb(0xEE, 0xEF, 0xF1);
    pub const TEXT_DIM: Color32 = Color32::from_rgb(0xA4, 0xA8, 0xB0);
    pub const TEXT_FAINT: Color32 = Color32::from_rgb(0x6E, 0x72, 0x7B);
    /// The warm accent (amber-orange).
    pub const ACCENT: Color32 = Color32::from_rgb(0xFF, 0x9F, 0x43);
    pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0xFF, 0xB8, 0x6E);
    /// Text drawn on top of the accent.
    pub const ON_ACCENT: Color32 = Color32::from_rgb(0x1A, 0x10, 0x05);
    pub const ACCENT_SOFT: Color32 = Color32::from_rgba_premultiplied(0x40, 0x28, 0x11, 0x40);
    pub const DANGER: Color32 = Color32::from_rgb(0xEF, 0x5B, 0x5B);
    pub const SUCCESS: Color32 = Color32::from_rgb(0x5B, 0xC2, 0x7A);
}

/// Corner radii.
pub const RADIUS_CARD: u8 = 10;
pub const RADIUS_SMALL: u8 = 6;
pub const RADIUS_PILL: u8 = 255;

/// Spacing unit used across views.
pub const GAP: f32 = 16.0;
pub const PAGE_MARGIN: i8 = 28;

const FONT_DIR: &str = "C:/Windows/Fonts";
const SEMIBOLD: &str = "semibold";
const ICONS: &str = "icons";

static FLUENT_ICONS: AtomicBool = AtomicBool::new(false);

/// What [`install`] could load (shown in Diagnostics).
#[derive(Clone, Debug, Default)]
pub struct FontReport {
    pub text_font: Option<String>,
    pub icon_font: Option<String>,
}

fn read_font(name: &str) -> Option<Vec<u8>> {
    std::fs::read(Path::new(FONT_DIR).join(name)).ok().filter(|b| b.len() > 1024)
}

fn weighted(blob: &egui::epaint::text::Blob, weight: f32) -> Arc<FontData> {
    let tweak = FontTweak { coords: VariationCoords::new([(b"wght", weight)]), ..Default::default() };
    Arc::new(FontData::from_blob(blob.clone(), 0).tweak(tweak))
}

/// Builds the font set: Segoe UI Variable (or Segoe UI) for text, Segoe Fluent
/// Icons (or MDL2 Assets) for icons, egui's bundled fonts as fallbacks.
fn fonts() -> (FontDefinitions, FontReport) {
    let mut defs = FontDefinitions::default();
    let mut report = FontReport::default();
    let defaults = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();

    let mut text: Vec<String> = Vec::new();
    let mut semibold: Vec<String> = Vec::new();
    if let Some(bytes) = read_font("SegUIVar.ttf") {
        // One shared blob, two weights through the variable `wght` axis.
        let blob: egui::epaint::text::Blob = Arc::new(bytes);
        defs.font_data.insert("segoe".into(), weighted(&blob, 400.0));
        defs.font_data.insert("segoe-semibold".into(), weighted(&blob, 600.0));
        text.push("segoe".into());
        semibold.push("segoe-semibold".into());
        report.text_font = Some("Segoe UI Variable".into());
    } else if let Some(regular) = read_font("segoeui.ttf") {
        defs.font_data.insert("segoe".into(), Arc::new(FontData::from_owned(regular)));
        text.push("segoe".into());
        if let Some(bold) = read_font("seguisb.ttf") {
            defs.font_data.insert("segoe-semibold".into(), Arc::new(FontData::from_owned(bold)));
            semibold.push("segoe-semibold".into());
        } else {
            semibold.push("segoe".into());
        }
        report.text_font = Some("Segoe UI".into());
    }

    let mut icons: Vec<String> = Vec::new();
    for (file, label) in [("SegoeIcons.ttf", "Segoe Fluent Icons"), ("segmdl2.ttf", "Segoe MDL2 Assets")] {
        if let Some(bytes) = read_font(file) {
            defs.font_data.insert("icons".into(), Arc::new(FontData::from_owned(bytes)));
            icons.push("icons".into());
            report.icon_font = Some(label.into());
            break;
        }
    }
    FLUENT_ICONS.store(!icons.is_empty(), Ordering::Relaxed);

    let with_defaults = |mut v: Vec<String>| {
        v.extend(defaults.iter().cloned());
        v
    };
    defs.families.insert(FontFamily::Proportional, with_defaults(text.clone()));
    let semibold = if semibold.is_empty() { text } else { semibold };
    defs.families.insert(FontFamily::Name(SEMIBOLD.into()), with_defaults(semibold));
    defs.families.insert(FontFamily::Name(ICONS.into()), with_defaults(icons));
    (defs, report)
}

/// Windows font file covering `c` when Segoe UI does not (CJK, Hangul,
/// Indic, Thai, Arabic/Hebrew, symbols and emoji).
pub fn fallback_font_file(c: char) -> Option<&'static str> {
    Some(match u32::from(c) {
        0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7FF => "malgun.ttf",
        0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F => "YuGothM.ttc",
        0x2E80..=0x2FDF | 0x3000..=0x303F | 0x3100..=0x312F | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F | 0xFF00..=0xFF65 | 0x20000..=0x2FA1F => "msyh.ttc",
        0x0900..=0x0DFF => "Nirmala.ttc",
        0x0E00..=0x0EFF => "LeelawUI.ttf",
        0x0590..=0x06FF | 0x0750..=0x077F | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF => "segoeui.ttf",
        0x1F000..=0x1FAFF | 0x2600..=0x27BF => "seguiemj.ttf",
        0x2000..=0x2BFF | 0x1D400..=0x1D7FF => "seguisym.ttf",
        _ => return None,
    })
}

/// Loads Windows fonts lazily, only when text needs a glyph that the
/// installed fonts lack (a CJK font alone weighs 10-20 MB).
#[derive(Default)]
struct SystemFallback {
    loaded: parking_lot::Mutex<std::collections::HashMap<&'static str, Option<egui::epaint::text::Blob>>>,
}

impl egui::FontProvider for SystemFallback {
    fn font_for(&self, request: &egui::FallbackRequest<'_>) -> Option<egui::FontInsert> {
        let file = fallback_font_file(request.cluster.chars().next()?)?;
        let blob = self
            .loaded
            .lock()
            .entry(file)
            .or_insert_with(|| {
                read_font(file)
                    .filter(|b| b.len() <= 32 * 1024 * 1024)
                    .map(|b| -> egui::epaint::text::Blob { Arc::new(b) })
            })
            .clone()?;
        Some(egui::FontInsert {
            name: format!("system:{file}"),
            data: FontData::from_blob(blob, 0),
            families: vec![egui::InsertFontFamily { family: request.family.clone(), priority: egui::FontPriority::Lowest }],
        })
    }
}

/// Semibold text font.
pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

/// Regular text font.
pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}

/// Icon font.
pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(ICONS.into()))
}

/// Applies fonts, text styles and visuals. Call once at startup.
pub fn install(ctx: &egui::Context) -> FontReport {
    let (defs, report) = fonts();
    ctx.set_fonts(defs);
    ctx.add_font_provider(Arc::new(SystemFallback::default()));
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        use palette::*;
        style.text_styles = [
            (TextStyle::Small, regular(12.0)),
            (TextStyle::Body, regular(14.5)),
            (TextStyle::Button, regular(14.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
            (TextStyle::Heading, strong(26.0)),
        ]
        .into();
        style.interaction.selectable_labels = false;
        style.interaction.tooltip_delay = 0.35;
        style.animation_time = 0.12;

        let s = &mut style.spacing;
        s.item_spacing = egui::vec2(8.0, 6.0);
        s.button_padding = egui::vec2(12.0, 6.0);
        s.interact_size = egui::vec2(32.0, 30.0);
        s.slider_rail_height = 4.0;
        s.window_margin = Margin::same(18);
        s.menu_margin = Margin::same(8);
        s.scroll = egui::style::ScrollStyle::floating();
        s.scroll.bar_width = 8.0;

        let v: &mut Visuals = &mut style.visuals;
        v.dark_mode = true;
        v.override_text_color = None;
        v.panel_fill = BG;
        v.window_fill = SURFACE;
        v.window_stroke = Stroke::new(1.0, BORDER);
        v.window_corner_radius = CornerRadius::same(14);
        v.menu_corner_radius = CornerRadius::same(10);
        v.window_shadow = Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(140) };
        v.popup_shadow = Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(120) };
        v.extreme_bg_color = FIELD;
        v.text_edit_bg_color = Some(FIELD);
        v.faint_bg_color = SURFACE;
        v.code_bg_color = SURFACE;
        v.hyperlink_color = ACCENT;
        v.warn_fg_color = ACCENT;
        v.error_fg_color = DANGER;
        v.selection.bg_fill = Color32::from_rgb(0x6B, 0x40, 0x16);
        v.selection.stroke = Stroke::new(1.0, ACCENT);
        v.text_cursor.stroke = Stroke::new(2.0, ACCENT);
        // A blinking cursor forces a repaint every half second: keep it still.
        v.text_cursor.blink = false;
        v.slider_trailing_fill = true;
        v.striped = false;
        v.indent_has_left_vline = false;

        let radius = CornerRadius::same(RADIUS_SMALL + 2);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = BG;
        w.noninteractive.weak_bg_fill = SURFACE;
        w.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
        w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_DIM);
        w.noninteractive.corner_radius = radius;
        for (state, fill, fg) in [
            (&mut w.inactive, SURFACE, TEXT),
            (&mut w.hovered, SURFACE_HOVER, TEXT),
            (&mut w.active, SURFACE_ACTIVE, TEXT),
            (&mut w.open, SURFACE_HOVER, TEXT),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::NONE;
            state.fg_stroke = Stroke::new(1.5, fg);
            state.corner_radius = radius;
            state.expansion = 0.0;
        }
        w.inactive.bg_fill = SURFACE_ACTIVE; // slider rails, checkboxes
        w.hovered.bg_stroke = Stroke::new(1.0, BORDER);
    });
    report
}

/// Icons, drawn with Segoe Fluent Icons when available, else emoji glyphs
/// from egui's bundled fonts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    Next,
    Previous,
    Shuffle,
    Repeat,
    RepeatOne,
    Volume,
    Mute,
    Heart,
    HeartFilled,
    Home,
    Search,
    Playlist,
    Album,
    Artist,
    History,
    Queue,
    Settings,
    Diagnostics,
    Extensions,
    Back,
    Forward,
    Close,
    Add,
    Up,
    Down,
    Radio,
    Refresh,
    Copy,
    Mini,
    Expand,
    Pin,
    More,
    Music,
    Keyboard,
    Info,
    Warning,
    Check,
}

impl Icon {
    /// The glyph to draw with [`icon_font`].
    pub fn glyph(self) -> &'static str {
        if FLUENT_ICONS.load(Ordering::Relaxed) { self.fluent() } else { self.fallback() }
    }

    fn fluent(self) -> &'static str {
        match self {
            Icon::Play => "\u{E768}",
            Icon::Pause => "\u{E769}",
            Icon::Next => "\u{E893}",
            Icon::Previous => "\u{E892}",
            Icon::Shuffle => "\u{E8B1}",
            Icon::Repeat => "\u{E8EE}",
            Icon::RepeatOne => "\u{E8ED}",
            Icon::Volume => "\u{E767}",
            Icon::Mute => "\u{E74F}",
            Icon::Heart => "\u{EB51}",
            Icon::HeartFilled => "\u{EB52}",
            Icon::Home => "\u{E80F}",
            Icon::Search => "\u{E721}",
            Icon::Playlist => "\u{E90B}",
            Icon::Album => "\u{E93C}",
            Icon::Artist => "\u{E77B}",
            Icon::History => "\u{E81C}",
            Icon::Queue => "\u{E8FD}",
            Icon::Settings => "\u{E713}",
            Icon::Diagnostics => "\u{E9D9}",
            Icon::Extensions => "\u{EA86}",
            Icon::Back => "\u{E72B}",
            Icon::Forward => "\u{E72A}",
            Icon::Close => "\u{E711}",
            Icon::Add => "\u{E710}",
            Icon::Up => "\u{E70E}",
            Icon::Down => "\u{E70D}",
            Icon::Radio => "\u{EC05}",
            Icon::Refresh => "\u{E72C}",
            Icon::Copy => "\u{E8C8}",
            Icon::Mini => "\u{E73F}",
            Icon::Expand => "\u{E740}",
            Icon::Pin => "\u{E718}",
            Icon::More => "\u{E712}",
            Icon::Music => "\u{E8D6}",
            Icon::Keyboard => "\u{E765}",
            Icon::Info => "\u{E946}",
            Icon::Warning => "\u{E783}",
            Icon::Check => "\u{E73E}",
        }
    }

    fn fallback(self) -> &'static str {
        match self {
            Icon::Play => "▶",
            Icon::Pause => "⏸",
            Icon::Next => "⏭",
            Icon::Previous => "⏮",
            Icon::Shuffle => "🔀",
            Icon::Repeat => "🔁",
            Icon::RepeatOne => "🔂",
            Icon::Volume => "🔊",
            Icon::Mute => "🔇",
            Icon::Heart => "♡",
            Icon::HeartFilled => "♥",
            Icon::Home => "🏠",
            Icon::Search => "🔍",
            Icon::Playlist => "🎶",
            Icon::Album => "💿",
            Icon::Artist => "👤",
            Icon::History => "🕒",
            Icon::Queue => "☰",
            Icon::Settings => "⚙",
            Icon::Diagnostics => "🔧",
            Icon::Extensions => "🔌",
            Icon::Back => "⏴",
            Icon::Forward => "⏵",
            Icon::Close => "✖",
            Icon::Add => "➕",
            Icon::Up => "⬆",
            Icon::Down => "⬇",
            Icon::Radio => "📻",
            Icon::Refresh => "⟲",
            Icon::Copy => "🗐",
            Icon::Mini => "🗗",
            Icon::Expand => "🗖",
            Icon::Pin => "📌",
            Icon::More => "…",
            Icon::Music => "🎵",
            Icon::Keyboard => "⌨",
            Icon::Info => "ℹ",
            Icon::Warning => "⚠",
            Icon::Check => "✔",
        }
    }
}

/// A deterministic muted color derived from a string (artwork placeholders).
pub fn placeholder_color(seed: &str) -> Color32 {
    let mut h: u32 = 2_166_136_261;
    for b in seed.bytes() {
        h = (h ^ u32::from(b)).wrapping_mul(16_777_619);
    }
    let hue = (h % 360) as f32 / 360.0;
    let hsva = egui::ecolor::Hsva::new(hue, 0.35, 0.32, 1.0);
    Color32::from(hsva)
}

/// The 32×32 RGBA window icon: an accent disc with a dark note-like glyph.
pub fn window_icon() -> egui::IconData {
    const N: usize = 32;
    let mut rgba = vec![0u8; N * N * 4];
    let c = palette::ACCENT;
    for y in 0..N {
        for x in 0..N {
            let (fx, fy) = (x as f32 + 0.5 - 16.0, y as f32 + 0.5 - 16.0);
            let d = (fx * fx + fy * fy).sqrt();
            let coverage = (15.5 - d).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            // A stylised eighth note: stem + head.
            let head = ((fx + 2.5).powi(2) / 20.0 + (fy - 5.0).powi(2) / 12.0) <= 1.0;
            let stem = (1.5..=3.5).contains(&fx) && (-9.0..=5.0).contains(&fy);
            let flag = (3.5..=8.0).contains(&fx) && (-9.0..=-6.0).contains(&(fy - (fx - 3.5) * 0.6));
            let px = if head || stem || flag { palette::ON_ACCENT } else { c };
            let i = (y * N + x) * 4;
            rgba[i] = px.r();
            rgba[i + 1] = px.g();
            rgba[i + 2] = px.b();
            rgba[i + 3] = (coverage * 255.0) as u8;
        }
    }
    egui::IconData { rgba, width: N as u32, height: N as u32 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_have_both_glyph_sets() {
        for icon in [Icon::Play, Icon::Pause, Icon::HeartFilled, Icon::Queue, Icon::More, Icon::Check] {
            assert!(!icon.fluent().is_empty() && !icon.fallback().is_empty());
            assert!(icon.fluent().chars().all(|c| ('\u{E000}'..='\u{F8FF}').contains(&c)), "fluent glyphs are PUA");
        }
    }

    #[test]
    fn fallback_fonts_by_script() {
        assert_eq!(fallback_font_file('한'), Some("malgun.ttf"));
        assert_eq!(fallback_font_file('の'), Some("YuGothM.ttc"));
        assert_eq!(fallback_font_file('中'), Some("msyh.ttc"));
        assert_eq!(fallback_font_file('ह'), Some("Nirmala.ttc"));
        assert_eq!(fallback_font_file('ש'), Some("segoeui.ttf"));
        assert_eq!(fallback_font_file('🎵'), Some("seguiemj.ttf"));
        assert_eq!(fallback_font_file('a'), None);
    }

    #[test]
    fn placeholder_is_deterministic() {
        assert_eq!(placeholder_color("Daft Punk"), placeholder_color("Daft Punk"));
        assert_eq!(placeholder_color("x").a(), 255);
    }

    #[test]
    fn icon_shape() {
        let icon = window_icon();
        assert_eq!(icon.rgba.len(), 32 * 32 * 4);
        assert_eq!(icon.rgba[3], 0, "corner is transparent");
        let center = (16 * 32 + 16) * 4;
        assert_eq!(icon.rgba[center + 3], 255);
    }
}
