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
    #[test]
    fn every_text_is_translated() {
        let all: std::collections::HashMap<String, std::collections::HashMap<String, String>> =
            serde_json::from_str(include_str!("i18n.json")).unwrap();
        let src = [
            "app.rs",
            "look.rs",
            "offline.rs",
            "update.rs",
            "views/mod.rs",
            "views/library.rs",
            "views/more.rs",
            "views/stats.rs",
            "views/pages.rs",
            "views/player.rs",
            "whats_new.rs",
            "../../gengfi-gui/src/widgets/buddy.rs",
        ]
        .map(|f| std::fs::read_to_string(format!("{}/src/{f}", env!("CARGO_MANIFEST_DIR"))).unwrap())
        .join("\n");
        let mut missing = Vec::new();
        for part in src.split("tr(\"").skip(1) {
            let key = &part[..part.find("\")").unwrap()];
            for lang in ["fr", "es", "de", "pt", "it", "ru"] {
                if all.get(key).and_then(|l| l.get(lang)).is_none() {
                    missing.push(format!("{lang}: {key}"));
                }
            }
        }
        assert!(missing.is_empty(), "{missing:#?}");
    }
}
