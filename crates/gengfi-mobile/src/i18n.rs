//! The interface's language: English keys, translations in `i18n.json`.

use std::collections::HashMap;
use std::sync::OnceLock;

static TABLE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
static LANG: OnceLock<String> = OnceLock::new();

/// The phone's language (`fr`, `en`…): what lyrics are translated into.
pub fn code() -> &'static str {
    LANG.get().map_or("en", String::as_str)
}

/// Picks the phone's language (English when it isn't translated).
pub fn init(language: Option<&str>) {
    let lang = language.unwrap_or("en").to_ascii_lowercase();
    let lang: String = lang.chars().take(2).collect();
    let _ = LANG.set(lang.clone());
    let all: HashMap<String, HashMap<String, String>> =
        serde_json::from_str(include_str!("i18n.json")).expect("i18n.json is valid");
    let mut table = HashMap::new();
    for (key, langs) in all {
        if let Some(text) = langs.get(&lang) {
            table.insert(&*Box::leak(key.into_boxed_str()), &*Box::leak(text.clone().into_boxed_str()));
        }
    }
    let _ = TABLE.set(table);
}

/// `key` in the interface's language.
pub fn tr(key: &'static str) -> &'static str {
    TABLE.get().and_then(|t| t.get(key).copied()).unwrap_or(key)
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;

    const LANGS: [&str; 6] = ["fr", "es", "de", "pt", "it", "ru"];

    fn texts() -> BTreeMap<String, BTreeMap<String, String>> {
        serde_json::from_str(include_str!("i18n.json")).unwrap()
    }

    fn sources(dir: &Path, found: &mut String) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("i18n.rs") {
                found.push_str(&std::fs::read_to_string(&path).unwrap());
            }
        }
    }

    /// Every text given to `tr`, on its line or on the next one.
    fn used() -> BTreeSet<String> {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut code = std::fs::read_to_string(here.join("../gengfi-gui/src/widgets/buddy.rs")).unwrap();
        sources(&here.join("src"), &mut code);
        let calls = code.split("tr(").skip(1).filter_map(|call| call.trim_start().strip_prefix('"'));
        calls.map(|text| text[..text.find('"').unwrap()].to_owned()).collect()
    }

    #[test]
    fn every_text_is_translated() {
        let (all, used) = (texts(), used());
        assert!(used.len() > 150, "only {} texts found", used.len());
        let mut missing = Vec::new();
        for key in &used {
            for lang in LANGS {
                if all.get(key).and_then(|l| l.get(lang)).is_none_or(String::is_empty) {
                    missing.push(format!("{lang}: {key}"));
                }
            }
        }
        assert!(missing.is_empty(), "{missing:#?}");
    }

    #[test]
    fn the_placeholders_are_kept() {
        let names = |text: &str| {
            let parts = text.split('{').skip(1).filter_map(|p| p.split_once('}'));
            parts.map(|(name, _)| name.to_owned()).collect::<BTreeSet<_>>()
        };
        for (key, langs) in texts() {
            for (lang, text) in langs {
                assert_eq!(names(&key), names(&text), "{lang}: {text}");
            }
        }
    }

    /// Like on the computer: "du" and "tú", never "Sie" nor "usted".
    #[test]
    fn german_and_spanish_stay_friendly() {
        let formal = |text: &str, words: &[&str]| {
            text.split(|c: char| !c.is_alphabetic()).any(|word| words.contains(&word)).then(|| text.to_owned())
        };
        let mut found = Vec::new();
        for langs in texts().values() {
            found.extend(formal(&langs["de"], &["Sie", "Ihr", "Ihre", "Ihren", "Ihrem", "Ihrer", "Ihnen"]));
            found.extend(formal(&langs["es"], &["usted", "Inicie", "Pulse", "Abra", "Elija", "Vuelva", "Compruebe"]));
        }
        assert!(found.is_empty(), "{found:#?}");
    }
}
