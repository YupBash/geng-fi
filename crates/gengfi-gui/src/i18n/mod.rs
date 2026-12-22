//! Interface languages. The English text in the code is the key: `tr("Play")`
//! gives the current language's text, or the English one when there is no
//! translation. `trf` does the same for texts with `{name}` placeholders.
//!
//! Translations are JSON files next to this module (`fr.json`...), one
//! `"English": "translation"` pair per text, embedded in the executable. The
//! language follows the Windows display language unless one is picked in
//! Settings.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

/// A supported interface language.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    En,
    Fr,
    Es,
    De,
    Pt,
    It,
    Ru,
}

impl Lang {
    /// Every language, in the order shown in Settings.
    pub const ALL: [Lang; 7] = [Lang::En, Lang::Fr, Lang::Es, Lang::De, Lang::Pt, Lang::It, Lang::Ru];

    /// The language's own name (shown in the picker).
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Fr => "Français",
            Lang::Es => "Español",
            Lang::De => "Deutsch",
            Lang::Pt => "Português",
            Lang::It => "Italiano",
            Lang::Ru => "Русский",
        }
    }

    /// ISO 639-1 code.
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Fr => "fr",
            Lang::Es => "es",
            Lang::De => "de",
            Lang::Pt => "pt",
            Lang::It => "it",
            Lang::Ru => "ru",
        }
    }

    /// From a language tag such as `fr-BE`, `pt_BR` or `de`.
    pub fn from_tag(tag: &str) -> Option<Lang> {
        let primary = tag.trim().split(['-', '_']).next()?.to_ascii_lowercase();
        Lang::ALL.into_iter().find(|l| l.code() == primary)
    }

    fn index(self) -> usize {
        Lang::ALL.iter().position(|l| *l == self).unwrap_or(0)
    }

    fn source(self) -> &'static str {
        match self {
            Lang::En => "{}",
            Lang::Fr => include_str!("fr.json"),
            Lang::Es => include_str!("es.json"),
            Lang::De => include_str!("de.json"),
            Lang::Pt => include_str!("pt.json"),
            Lang::It => include_str!("it.json"),
            Lang::Ru => include_str!("ru.json"),
        }
    }
}

/// The Windows display language when supported, else English.
pub fn system_language() -> Lang {
    gengfi_win::user_ui_language().and_then(|t| Lang::from_tag(&t)).unwrap_or_default()
}

/// `GENGFI_LANG=fr` forces a language (screenshots, tests).
fn forced() -> Option<Lang> {
    std::env::var("GENGFI_LANG").ok().and_then(|t| Lang::from_tag(&t))
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

/// Applies the user's choice (`None` = the system language).
pub fn apply(choice: Option<Lang>) {
    let lang = forced().or(choice).unwrap_or_else(system_language);
    CURRENT.store(lang.index() as u8, Ordering::Relaxed);
}

/// The language in use.
pub fn current() -> Lang {
    Lang::ALL.get(CURRENT.load(Ordering::Relaxed) as usize).copied().unwrap_or_default()
}

type Table = HashMap<&'static str, &'static str>;

fn tables() -> &'static Vec<Table> {
    static TABLES: OnceLock<Vec<Table>> = OnceLock::new();
    TABLES.get_or_init(|| {
        Lang::ALL
            .iter()
            .map(|l| {
                // The files are embedded and checked by the tests: a broken
                // one just means English.
                let map: HashMap<String, String> = serde_json::from_str(l.source()).unwrap_or_default();
                map.into_iter()
                    .filter(|(_, v)| !v.is_empty())
                    .map(|(k, v)| (&*Box::leak(k.into_boxed_str()), &*Box::leak(v.into_boxed_str())))
                    .collect()
            })
            .collect()
    })
}

/// `text` in `lang`, or `text` itself when it has no translation.
pub fn tr_in(lang: Lang, text: &str) -> &str {
    if lang == Lang::En {
        return text;
    }
    tables().get(lang.index()).and_then(|t| t.get(text).copied()).unwrap_or(text)
}

/// `text` in the current language.
pub fn tr(text: &str) -> &str {
    tr_in(current(), text)
}

/// Translates `template`, then replaces each `{name}` with its value.
pub fn trf(template: &str, args: &[(&str, &str)]) -> String {
    trf_in(current(), template, args)
}

/// The same in `lang`.
pub fn trf_in(lang: Lang, template: &str, args: &[(&str, &str)]) -> String {
    let mut out = tr_in(lang, template).to_owned();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

/// Marks a text for translation where `tr` can't run (constants): the text
/// stays English there and is translated with `tr` where it is shown.
#[macro_export]
macro_rules! n_ {
    ($text:literal) => {
        $text
    };
}

#[cfg(test)]
mod external;
#[cfg(test)]
mod tests;
