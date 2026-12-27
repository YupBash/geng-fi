//! Light on small phones: the economy mode (no spectrum, no animations,
//! smaller covers) and the fonts of other scripts, loaded only when a text
//! needs them (the Japanese/Chinese/Korean one alone is 20 MB).

use std::path::Path;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

static ECONOMY: AtomicBool = AtomicBool::new(false);

/// Little memory or few cores: the phone gets the economy mode by default.
pub fn small_phone() -> bool {
    static SMALL: OnceLock<bool> = OnceLock::new();
    *SMALL.get_or_init(|| {
        let ram_kb = std::fs::read_to_string("/proc/meminfo").ok().and_then(|m| {
            m.lines().find(|l| l.starts_with("MemTotal:"))?.split_whitespace().nth(1)?.parse::<u64>().ok()
        });
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        ram_kb.is_some_and(|kb| kb < 3_500_000) || cores <= 4
    })
}

pub fn economy() -> bool {
    ECONOMY.load(Ordering::Relaxed)
}

pub fn set_economy(on: bool) {
    ECONOMY.store(on, Ordering::Relaxed);
}

/// The files a system font may have (Android renames them now and then), and
/// the characters it is for.
type Script = (&'static [&'static str], fn(char) -> bool);

/// Where Android keeps its fonts.
const SYSTEM: &str = "/system/fonts";

/// The system fonts for scripts egui's own font lacks.
const SCRIPTS: [Script; 5] = [
    (
        &["NotoSansCJK-Regular.ttc"],
        |c| matches!(c, '\u{3000}'..='\u{30FF}' | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}' | '\u{1100}'..='\u{11FF}' | '\u{FF00}'..='\u{FFEF}'),
    ),
    (
        &["NotoNaskhArabicUI-Regular.ttf", "NotoNaskhArabic-Regular.ttf", "NotoSansArabic-Regular.ttf"],
        |c| matches!(c, '\u{0600}'..='\u{06FF}' | '\u{0750}'..='\u{077F}'),
    ),
    (&["NotoSansDevanagari-VF.ttf", "NotoSansDevanagari-Regular.ttf", "NotoSansDevanagariUI-Regular.ttf"], |c| {
        matches!(c, '\u{0900}'..='\u{097F}')
    }),
    (&["NotoSansThai-Regular.ttf", "NotoSansThaiUI-Regular.ttf"], |c| matches!(c, '\u{0E00}'..='\u{0E7F}')),
    (&["NotoSansHebrew-Regular.ttf"], |c| matches!(c, '\u{0590}'..='\u{05FF}')),
];

/// Which of [`SCRIPTS`] are loaded.
static LOADED: Mutex<[bool; 5]> = Mutex::new([false; 5]);

/// Loads the fonts `text` needs and the app doesn't have yet (once each).
pub fn fonts_for(ctx: &egui::Context, text: &str) {
    if text.is_ascii() {
        return;
    }
    let mut loaded = LOADED.lock().unwrap_or_else(|e| e.into_inner());
    let mut want = *loaded;
    for c in text.chars().filter(|c| !c.is_ascii()) {
        for (i, (_, has)) in SCRIPTS.iter().enumerate() {
            if !want[i] && has(c) {
                want[i] = true;
            }
        }
    }
    if want == *loaded {
        return;
    }
    let mut fonts = base_fonts();
    for (i, (names, _)) in SCRIPTS.iter().enumerate() {
        if !want[i] {
            continue;
        }
        // Not on this phone: nothing to load, and no second try (it stays wanted).
        let found = names.iter().find_map(|name| Some((name, std::fs::read(Path::new(SYSTEM).join(name)).ok()?)));
        if let Some((name, bytes)) = found {
            if !loaded[i] {
                tracing::info!("loading the font {name}");
            }
            fonts.font_data.insert((*name).to_owned(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.entry(family).or_default().push((*name).to_owned());
            }
        }
    }
    *loaded = want;
    ctx.set_fonts(fonts);
}

/// The family of titles.
pub const STRONG: &str = "strong";

/// Bricolage Grotesque, the title font of the computer's window (SIL OFL).
const TITLE_TTF: &[u8] = include_bytes!("../../gengfi-gui/assets/fonts/BricolageGrotesque.ttf");

fn weight(weight: f32, size: f32) -> egui::epaint::text::VariationCoords {
    egui::epaint::text::VariationCoords::new([(b"wght", weight), (b"opsz", size)])
}

/// Roboto as the phone has it, regular and bold. Read once, and never given
/// back: on recent phones both weights share the same 2 MB.
fn phone_fonts() -> Option<&'static [std::sync::Arc<egui::FontData>; 2]> {
    static FONTS: OnceLock<Option<[std::sync::Arc<egui::FontData>; 2]>> = OnceLock::new();
    let load = || {
        let folder = std::env::var_os("GENGFI_FONTS").map_or_else(|| SYSTEM.into(), std::path::PathBuf::from);
        let read = |name: &str| std::fs::read(folder.join(name)).ok().map(|b| &*Box::leak(b.into_boxed_slice()));
        let regular = read("Roboto-Regular.ttf")?;
        // Older phones have a file per weight.
        let bold = read("Roboto-Bold.ttf").unwrap_or(regular);
        Some([(regular, 400.0), (bold, 600.0)].map(|(bytes, w)| {
            let mut data = egui::FontData::from_static(bytes);
            data.tweak.coords = weight(w, 14.0);
            std::sync::Arc::new(data)
        }))
    };
    FONTS.get_or_init(load).as_ref()
}

/// egui's own fonts, plus the two icon fonts (see [`crate::icons`]).
pub fn base_fonts() -> egui::FontDefinitions {
    use crate::icons::{FILLED, FILLED_TTF, REGULAR, REGULAR_TTF};
    let mut fonts = egui::FontDefinitions::default();
    for (name, bytes) in [(REGULAR, REGULAR_TTF), (FILLED, FILLED_TTF)] {
        fonts.font_data.insert(name.to_owned(), std::sync::Arc::new(egui::FontData::from_static(bytes)));
        fonts.families.insert(egui::FontFamily::Name(name.into()), vec![name.to_owned()]);
    }
    // The phone's own font for the text; without it (an unusual phone, the
    // desktop preview), egui's. Titles are in the computer's title font.
    let mut strong = vec!["title".to_owned()];
    let mut title = egui::FontData::from_static(TITLE_TTF);
    title.tweak.coords = weight(660.0, 28.0);
    fonts.font_data.insert("title".to_owned(), std::sync::Arc::new(title));
    if let Some([text, bold]) = phone_fonts() {
        fonts.font_data.insert("text".to_owned(), text.clone());
        fonts.font_data.insert("text-bold".to_owned(), bold.clone());
        fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "text".to_owned());
        // For the letters the title font lacks (Russian).
        strong.push("text-bold".to_owned());
    }
    // For the signs the text font lacks, like the note of instrumental songs.
    fonts.families.entry(egui::FontFamily::Proportional).or_default().push("Hack".to_owned());
    strong.extend_from_slice(&fonts.families[&egui::FontFamily::Proportional]);
    fonts.families.insert(egui::FontFamily::Name(STRONG.into()), strong);
    fonts
}

/// [`fonts_for`] every text in something the engine sent.
pub fn fonts_for_value(ctx: &egui::Context, value: &impl serde::Serialize) {
    if let Ok(text) = serde_json::to_string(value) {
        fonts_for(ctx, &text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_note_of_instrumental_songs_can_be_drawn() {
        let ctx = egui::Context::default();
        ctx.set_fonts(base_fonts());
        let mut drawn = false;
        let mut out = ctx.run_ui(Default::default(), |ui| {
            drawn = ui.fonts_mut(|f| f.has_glyph(&egui::FontId::proportional(16.0), '♪'));
        });
        out.textures_delta.clear();
        assert!(drawn);
    }
}
