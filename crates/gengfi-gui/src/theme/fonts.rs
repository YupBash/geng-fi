//! Fonts: Bricolage Grotesque (embedded, OFL) for titles, Segoe UI Variable /
//! Segoe UI (loaded from Windows at runtime) for text, Segoe Fluent Icons for
//! icons, egui's bundled fonts as fallbacks, and system fonts for other
//! scripts loaded lazily. Where Segoe UI is missing (macOS, Linux), the text
//! is Bricolage Grotesque too, in its cut for small sizes.

use egui::epaint::text::{Blob, FontTweak, VariationCoords};
use egui::{FontData, FontDefinitions, FontFamily, FontId};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Bricolage Grotesque variable font (opsz, wdth, wght axes), SIL OFL 1.1
/// (see `assets/fonts/OFL.txt`). Embedded once; every instance shares it.
static BRICOLAGE: &[u8] = include_bytes!("../../assets/fonts/BricolageGrotesque.ttf");
/// The icons where Segoe Fluent Icons is missing (macOS, Linux): Fluent
/// System Icons (MIT, see `assets/fonts/FluentSystemIcons-LICENSE.txt`) at
/// Segoe's code points, built by `scripts/gui-icons.py`.
static ICONS_TTF: &[u8] = include_bytes!("../../assets/fonts/icons.ttf");

const FONT_DIR: &str = "C:/Windows/Fonts";
const SEMIBOLD: &str = "semibold";
const DISPLAY: &str = "display";
const ICONS: &str = "icons";

static FLUENT_ICONS: AtomicBool = AtomicBool::new(false);

/// What [`definitions`] could load (shown in Diagnostics).
#[derive(Clone, Debug, Default)]
pub struct FontReport {
    pub text_font: Option<String>,
    pub icon_font: Option<String>,
    pub display_font: Option<String>,
}

/// `true` once the icon font is loaded (Segoe's, or the embedded one).
pub fn fluent_icons() -> bool {
    FLUENT_ICONS.load(Ordering::Relaxed)
}

pub(crate) fn read_font(name: &str) -> Option<Vec<u8>> {
    std::fs::read(Path::new(FONT_DIR).join(name)).ok().filter(|b| b.len() > 1024)
}

fn instance(blob: &Blob, coords: &[(&[u8; 4], f32)]) -> Arc<FontData> {
    let tweak = FontTweak { coords: VariationCoords::new(coords.iter().copied()), ..Default::default() };
    Arc::new(FontData::from_blob(blob.clone(), 0).tweak(tweak))
}

/// `true` when `bytes` start like a TrueType / OpenType font.
pub fn is_font(bytes: &[u8]) -> bool {
    matches!(bytes.get(..4), Some([0, 1, 0, 0] | b"OTTO" | b"true" | b"ttcf"))
}

/// Builds the font set and reports what was found.
pub fn definitions() -> (FontDefinitions, FontReport) {
    let mut defs = FontDefinitions::default();
    let mut report = FontReport::default();
    let defaults = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();

    let mut text: Vec<String> = Vec::new();
    let mut semibold: Vec<String> = Vec::new();
    if let Some(bytes) = read_font("SegUIVar.ttf") {
        // One shared blob, two weights through the variable `wght` axis.
        let blob: Blob = Arc::new(bytes);
        defs.font_data.insert("segoe".into(), instance(&blob, &[(b"wght", 400.0)]));
        defs.font_data.insert("segoe-semibold".into(), instance(&blob, &[(b"wght", 600.0)]));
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

    // Titles: one semibold-to-bold instance tuned for display sizes.
    let mut display: Vec<String> = Vec::new();
    if is_font(BRICOLAGE) {
        let blob: Blob = Arc::new(BRICOLAGE);
        defs.font_data
            .insert("bricolage".into(), instance(&blob, &[(b"wght", 660.0), (b"opsz", 28.0), (b"wdth", 100.0)]));
        display.push("bricolage".into());
        // Without Segoe UI, the text comes from the same file, in its cut for
        // small sizes: egui's own font has a single, light weight.
        if text.is_empty() {
            for (name, weight) in [("bricolage-text", 420.0), ("bricolage-semibold", 600.0)] {
                let coords: [(&[u8; 4], f32); 3] = [(b"wght", weight), (b"opsz", 14.0), (b"wdth", 100.0)];
                defs.font_data.insert(name.into(), instance(&blob, &coords));
            }
            text.push("bricolage-text".into());
            semibold.push("bricolage-semibold".into());
            report.text_font = Some("Bricolage Grotesque".into());
        }
        report.display_font = Some("Bricolage Grotesque".into());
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
    if icons.is_empty() {
        defs.font_data.insert("icons".into(), Arc::new(FontData::from_static(ICONS_TTF)));
        icons.push("icons".into());
        report.icon_font = Some("Fluent System Icons".into());
    }
    FLUENT_ICONS.store(true, Ordering::Relaxed);

    let with_defaults = |mut v: Vec<String>| {
        v.extend(defaults.iter().cloned());
        v
    };
    defs.families.insert(FontFamily::Proportional, with_defaults(text.clone()));
    let semibold = if semibold.is_empty() { text } else { semibold };
    // Display text falls back to the semibold text font for missing glyphs.
    let mut display_chain = display;
    display_chain.extend(semibold.iter().cloned());
    defs.families.insert(FontFamily::Name(SEMIBOLD.into()), with_defaults(semibold));
    defs.families.insert(FontFamily::Name(DISPLAY.into()), with_defaults(display_chain));
    defs.families.insert(FontFamily::Name(ICONS.into()), with_defaults(icons));
    (defs, report)
}

/// Semibold text font.
pub fn strong(size: f32) -> FontId {
    let size = snap(size);
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

/// Regular text font.
pub fn regular(size: f32) -> FontId {
    let size = snap(size);
    FontId::proportional(size)
}

/// Bricolage Grotesque, for page and section titles.
pub fn display(size: f32) -> FontId {
    let size = snap(size);
    FontId::new(size, FontFamily::Name(DISPLAY.into()))
}

/// Icon font.
pub fn icon_font(size: f32) -> FontId {
    let size = snap(size);
    FontId::new(size, FontFamily::Name(ICONS.into()))
}

/// Windows font file covering `c` when Segoe UI does not (CJK, Hangul,
/// Indic, Thai, Arabic/Hebrew, symbols and emoji).
pub fn fallback_font_file(c: char) -> Option<&'static str> {
    Some(match u32::from(c) {
        0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7FF => "malgun.ttf",
        0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F => "YuGothM.ttc",
        0x2E80..=0x2FDF
        | 0x3000..=0x303F
        | 0x3100..=0x312F
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF65
        | 0x20000..=0x2FA1F => "msyh.ttc",
        0x0900..=0x0DFF => "Nirmala.ttc",
        0x0E00..=0x0EFF => "LeelawUI.ttf",
        0x0590..=0x05FF | 0xFB1D..=0xFB4F => "segoeui.ttf",
        0x0600..=0x06FF | 0x0750..=0x077F | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF => "tahoma.ttf",
        0x1F000..=0x1FAFF | 0x2600..=0x27BF => "seguiemj.ttf",
        0x2000..=0x2BFF | 0x1D400..=0x1D7FF => "seguisym.ttf",
        _ => return None,
    })
}

/// Opens a system font without reading it into memory: a font of Asian scripts
/// weighs up to 55 MB, of which a list of songs needs a few pages.
fn map_font(path: &Path) -> Option<Blob> {
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: the fonts of the system are replaced as a whole by its updates,
    // never written in place.
    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    is_font(&map).then(|| -> Blob { Arc::new(map) })
}

/// The system font standing for Windows' `file` (see [`fallback_font_file`]).
#[cfg(windows)]
fn system_font(file: &str) -> Option<Blob> {
    map_font(&Path::new(FONT_DIR).join(file))
}

/// The system font standing for Windows' `file` (see [`fallback_font_file`]):
/// macOS's own font for the script.
#[cfg(target_os = "macos")]
fn system_font(file: &str) -> Option<Blob> {
    let candidates: &[&str] = match file {
        "malgun.ttf" => &["AppleSDGothicNeo.ttc"],
        "YuGothM.ttc" => &["ヒラギノ角ゴシック W3.ttc", "Hiragino Sans GB.ttc"],
        "msyh.ttc" => &["Hiragino Sans GB.ttc", "STHeiti Light.ttc"],
        "Nirmala.ttc" => &["Kohinoor.ttc"],
        "LeelawUI.ttf" => &["ThonburiUI.ttc"],
        "segoeui.ttf" => &["SFHebrew.ttf"],
        "tahoma.ttf" => &["SFArabic.ttf"],
        "seguisym.ttf" | "seguiemj.ttf" => &["Apple Symbols.ttf"],
        _ => &[],
    };
    candidates.iter().find_map(|name| map_font(&Path::new("/System/Library/Fonts").join(name)))
}

/// The system font standing for Windows' `file` (see [`fallback_font_file`]):
/// the one fontconfig picks for the script's language.
#[cfg(not(any(windows, target_os = "macos")))]
fn system_font(file: &str) -> Option<Blob> {
    let lang = match file {
        "malgun.ttf" => "ko",
        "YuGothM.ttc" => "ja",
        "msyh.ttc" => "zh-cn",
        "Nirmala.ttc" => "hi",
        "LeelawUI.ttf" => "th",
        "segoeui.ttf" => "he",
        "tahoma.ttf" => "ar",
        "seguisym.ttf" | "seguiemj.ttf" => "und-zsym",
        _ => return None,
    };
    let out = std::process::Command::new("fc-match").args(["-f", "%{file}", &format!(":lang={lang}")]).output().ok()?;
    let path = String::from_utf8(out.stdout).ok()?;
    map_font(Path::new(path.trim()))
}

/// Loads Windows fonts lazily, only when text needs a glyph that the
/// installed fonts lack.
#[derive(Default)]
pub struct SystemFallback {
    loaded: parking_lot::Mutex<std::collections::HashMap<&'static str, Option<Blob>>>,
}

impl egui::FontProvider for SystemFallback {
    fn font_for(&self, request: &egui::FallbackRequest<'_>) -> Option<egui::FontInsert> {
        let file = fallback_font_file(request.cluster.chars().next()?)?;
        let blob = self.loaded.lock().entry(file).or_insert_with(|| system_font(file)).clone()?;
        Some(egui::FontInsert {
            name: format!("system:{file}"),
            data: FontData::from_blob(blob, 0),
            families: vec![egui::InsertFontFamily {
                family: request.family.clone(),
                priority: egui::FontPriority::Lowest,
            }],
        })
    }
}

/// Rounds a font size to the half point. egui keeps every size it ever drew
/// in its glyph atlas, which never shrinks: a size that follows an animation
/// would add new glyphs every frame.
pub fn snap(size: f32) -> f32 {
    (size * 2.0).round() / 2.0
}

/// A coarser [`snap`] for sizes that follow a moving shape (4-point steps).
pub fn snap_coarse(size: f32) -> f32 {
    (size / 4.0).round() * 4.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_display_font_is_a_truetype_file() {
        assert!(BRICOLAGE.len() > 100_000);
        assert!(is_font(BRICOLAGE));
        assert!(!is_font(b"<!DOCTYPE html>"));
        let axes = FontData::from_static(BRICOLAGE).variation_axes();
        assert!(axes.iter().any(|a| &a.tag.to_be_bytes() == b"wght"), "variable weight axis");
    }

    #[test]
    fn display_family_falls_back_to_text() {
        let (defs, report) = definitions();
        assert_eq!(report.display_font.as_deref(), Some("Bricolage Grotesque"));
        let chain = &defs.families[&FontFamily::Name(DISPLAY.into())];
        assert_eq!(chain.first().map(String::as_str), Some("bricolage"));
        assert!(chain.len() > 1);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn every_script_has_its_font() {
        for c in ['한', 'の', '中', 'ह', 'ไ', 'ש', 'ل'] {
            let file = fallback_font_file(c).expect("a font");
            assert!(system_font(file).is_some(), "{c}: {file}");
        }
    }

    #[test]
    fn fallback_fonts_by_script() {
        assert_eq!(fallback_font_file('한'), Some("malgun.ttf"));
        assert_eq!(fallback_font_file('の'), Some("YuGothM.ttc"));
        assert_eq!(fallback_font_file('中'), Some("msyh.ttc"));
        assert_eq!(fallback_font_file('ह'), Some("Nirmala.ttc"));
        assert_eq!(fallback_font_file('ש'), Some("segoeui.ttf"));
        assert_eq!(fallback_font_file('ل'), Some("tahoma.ttf"));
        assert_eq!(fallback_font_file('🎵'), Some("seguiemj.ttf"));
        assert_eq!(fallback_font_file('a'), None);
    }
}
