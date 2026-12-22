//! Light on small phones: the economy mode (no spectrum, no animations,
//! smaller covers) and the fonts of other scripts, loaded only when a text
//! needs them (the Japanese/Chinese/Korean one alone is 20 MB).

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

/// A system font file, and the characters it is for.
type Script = (&'static str, fn(char) -> bool);

/// The system fonts for scripts egui's own font lacks.
const SCRIPTS: [Script; 5] = [
    (
        "/system/fonts/NotoSansCJK-Regular.ttc",
        |c| matches!(c, '\u{3000}'..='\u{30FF}' | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}' | '\u{1100}'..='\u{11FF}' | '\u{FF00}'..='\u{FFEF}'),
    ),
    ("/system/fonts/NotoSansArabic-Regular.ttf", |c| matches!(c, '\u{0600}'..='\u{06FF}' | '\u{0750}'..='\u{077F}')),
    ("/system/fonts/NotoSansDevanagari-Regular.ttf", |c| matches!(c, '\u{0900}'..='\u{097F}')),
    ("/system/fonts/NotoSansThai-Regular.ttf", |c| matches!(c, '\u{0E00}'..='\u{0E7F}')),
    ("/system/fonts/NotoSansHebrew-Regular.ttf", |c| matches!(c, '\u{0590}'..='\u{05FF}')),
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
    for (i, (path, _)) in SCRIPTS.iter().enumerate() {
        if !want[i] {
            continue;
        }
        // Not on this phone: nothing to load, and no second try (it stays wanted).
        if let Ok(bytes) = std::fs::read(path) {
            if !loaded[i] {
                tracing::info!("loading the font {path}");
            }
            let name = path.rsplit('/').next().unwrap_or(path).to_owned();
            fonts.font_data.insert(name.clone(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.entry(family).or_default().push(name.clone());
            }
        }
    }
    *loaded = want;
    ctx.set_fonts(fonts);
}

/// egui's own fonts, plus the two icon fonts (see [`crate::icons`]).
pub fn base_fonts() -> egui::FontDefinitions {
    use crate::icons::{FILLED, FILLED_TTF, REGULAR, REGULAR_TTF};
    let mut fonts = egui::FontDefinitions::default();
    for (name, bytes) in [(REGULAR, REGULAR_TTF), (FILLED, FILLED_TTF)] {
        fonts.font_data.insert(name.to_owned(), std::sync::Arc::new(egui::FontData::from_static(bytes)));
        fonts.families.insert(egui::FontFamily::Name(name.into()), vec![name.to_owned()]);
    }
    // For the signs the text font lacks, like the note of instrumental songs.
    fonts.families.entry(egui::FontFamily::Proportional).or_default().push("Hack".to_owned());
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
