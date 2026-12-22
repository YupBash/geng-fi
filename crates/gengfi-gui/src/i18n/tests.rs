use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Reads a Rust string literal starting at `s[0] == '"'`; returns its value.
fn read_literal(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = s[1..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                '"' => out.push('"'),
                '\'' => out.push('\''),
                '\\' => out.push('\\'),
                '\n' => {
                    // Line continuation: skip the next line's indentation.
                    let rest: String = chars.clone().collect();
                    let skip = rest.len() - rest.trim_start().len();
                    for _ in 0..rest[..skip].chars().count() {
                        chars.next();
                    }
                }
                other => {
                    out.push('\\');
                    out.push(other);
                }
            },
            c => out.push(c),
        }
    }
    None
}

/// Every text passed to `tr("…")`, `trf("…", …)` or `n_!("…")` in the GUI.
fn source_keys() -> BTreeSet<String> {
    fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    let mut keys = BTreeSet::new();
    for file in files {
        if file.ends_with("i18n/tests.rs") || file.ends_with("i18n\\tests.rs") {
            continue;
        }
        let mut text = std::fs::read_to_string(&file).unwrap();
        // Tests may use English texts freely.
        if let Some(i) = text.find("\n#[cfg(test)]\nmod tests") {
            text.truncate(i);
        }
        for needle in ["tr(", "trf(", "n_!("] {
            for (i, _) in text.match_indices(needle) {
                let before = text[..i].chars().next_back();
                if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let rest = text[i + needle.len()..].trim_start();
                if rest.starts_with('"')
                    && let Some(key) = read_literal(rest)
                {
                    keys.insert(key);
                }
            }
        }
    }
    keys
}

fn placeholders(s: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = s;
    while let Some(i) = rest.find('{') {
        let after = &rest[i + 1..];
        match after.find('}') {
            Some(j) if after[..j].chars().all(|c| c.is_alphanumeric() || c == '_') && j > 0 => {
                out.insert(after[..j].to_owned());
                rest = &after[j + 1..];
            }
            _ => rest = after,
        }
    }
    out
}

fn table(lang: Lang) -> BTreeMap<String, String> {
    serde_json::from_str(lang.source()).unwrap_or_else(|e| panic!("{}.json is not valid JSON: {e}", lang.code()))
}

#[test]
fn every_text_is_translated_and_no_key_is_stale() {
    let keys = source_keys();
    assert!(keys.len() > 400, "found only {} texts", keys.len());
    let mut problems = Vec::new();
    for lang in Lang::ALL.into_iter().filter(|l| *l != Lang::En) {
        let t = table(lang);
        for key in &keys {
            if t.get(key).is_none_or(|v| v.trim().is_empty()) {
                problems.push(format!("{}: missing {key:?}", lang.code()));
            }
        }
        for (key, value) in &t {
            if !keys.contains(key) {
                problems.push(format!("{}: not used anymore {key:?}", lang.code()));
            }
            if placeholders(key) != placeholders(value) {
                problems.push(format!("{}: placeholders differ in {key:?} -> {value:?}", lang.code()));
            }
        }
    }
    assert!(problems.is_empty(), "{} problems:\n{}", problems.len(), problems.join("\n"));
}

#[test]
fn line_breaks_are_kept() {
    for lang in Lang::ALL.into_iter().filter(|l| *l != Lang::En) {
        for (key, value) in table(lang) {
            assert!(!value.contains("\\n"), "{}: a \"\\n\" would show in {key:?}", lang.code());
            assert_eq!(key.matches('\n').count(), value.matches('\n').count(), "{}: {key:?}", lang.code());
        }
    }
}

/// German and Spanish say "du" and "tú" in every text.
#[test]
fn german_and_spanish_stay_friendly() {
    const GERMAN: &str = "Ihr Ihre Ihren Ihrem Ihrer Ihnen";
    const SPANISH: &str = "usted Vuelva vuelva Espere espere Inicie Compruebe compruebe Cierre Copie copie \
                           Elija elija Arrastre Envíe Pegue Instale Conecte Mantenga Reproduzca haga pida";
    let has = |text: &str, formal: &str| {
        text.split(|c: char| !c.is_alphabetic()).any(|w| !w.is_empty() && formal.split_whitespace().any(|f| f == w))
    };
    // "Sie" inside a sentence: "you", not "they".
    let sie = |text: &str| {
        let mut found = text.match_indices(" Sie");
        found.any(|(i, _)| text[..i].ends_with(|c: char| c.is_alphabetic() || c == ','))
    };
    let german = table(Lang::De).into_values().filter(|v| sie(v) || has(v, GERMAN));
    let spanish = table(Lang::Es).into_values().filter(|v| has(v, SPANISH));
    let formal: Vec<String> = german.chain(spanish).collect();
    assert!(formal.is_empty(), "{} formal texts: {formal:#?}", formal.len());
}

/// `GENGFI_I18N_DUMP=keys.json cargo test -p gengfi-gui dump_keys -- --ignored`
/// writes every text to translate.
#[test]
#[ignore = "tool"]
fn dump_keys() {
    let path = std::env::var("GENGFI_I18N_DUMP").expect("GENGFI_I18N_DUMP");
    let keys: Vec<String> = source_keys().into_iter().collect();
    std::fs::write(path, serde_json::to_string_pretty(&keys).unwrap()).unwrap();
}

#[test]
fn tags_and_fallbacks() {
    assert_eq!(Lang::from_tag("fr-BE"), Some(Lang::Fr));
    assert_eq!(Lang::from_tag("pt_BR"), Some(Lang::Pt));
    assert_eq!(Lang::from_tag("DE"), Some(Lang::De));
    assert_eq!(Lang::from_tag("ja-JP"), None);
    assert_eq!(tr_in(Lang::Fr, "Settings"), "Paramètres");
    assert_eq!(tr_in(Lang::Fr, "not a known text"), "not a known text");
    assert_eq!(tr_in(Lang::En, "Settings"), "Settings");
    assert_eq!(placeholders("Version {old} → {new} {}"), ["new", "old"].map(String::from).into());
}

#[test]
fn literals_are_read_like_rust() {
    assert_eq!(read_literal(r#""a \"b\" c" rest"#).as_deref(), Some("a \"b\" c"));
    assert_eq!(read_literal("\"one \\\n        two\"").as_deref(), Some("one two"));
}
