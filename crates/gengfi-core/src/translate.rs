//! Lyrics translated into the user's language, only when the user asks:
//! only the lyrics' text is sent.
//!
//! Two services, tried in turn:
//! * DeepL, when the user gave a key (DeepL API Free: 500,000 characters a
//!   month for free), the better translations;
//! * MyMemory's free public API, without a key: a few songs a day per
//!   connection, ten times more with an e-mail address the user gave.
//!
//! Each translation is kept on disk, so a song is never translated twice.

use gengfi_model::{GengfiError, Lyrics, LyricsTranslation, LyricsTranslationSettings, Result};
use parking_lot::{Mutex, RwLock};
use std::path::PathBuf;

pub const API: &str = "https://api.mymemory.translated.net/get";
/// Most bytes of text per request (MyMemory's limit is 500).
const CHUNK_BYTES: usize = 480;

/// The lines a translation follows: the synced lines, else the text's lines.
pub fn source_lines(lyrics: &Lyrics) -> Vec<String> {
    if lyrics.synced.is_empty() {
        lyrics.text.lines().map(str::to_owned).collect()
    } else {
        lyrics.synced.iter().map(|l| l.text.clone()).collect()
    }
}

/// The requests translating `lines` into `target`: each URL with the indexes
/// of the lines it carries, joined by line breaks (blank lines are not sent).
pub fn requests(api: &str, lines: &[String], target: &str) -> Vec<(String, Vec<usize>)> {
    requests_as(api, lines, target, "")
}

/// [`requests`] with MyMemory's `de` address (a larger daily allowance).
fn requests_as(api: &str, lines: &[String], target: &str, email: &str) -> Vec<(String, Vec<usize>)> {
    let email = email.trim();
    let url = |text: &str| {
        let mut url = format!(
            "{api}?q={}&langpair={}",
            crate::lyrics::encode(text),
            crate::lyrics::encode(&format!("Autodetect|{target}"))
        );
        if !email.is_empty() {
            url.push_str("&de=");
            url.push_str(&crate::lyrics::encode(email));
        }
        url
    };
    non_blank_chunks(lines, |text, len| !text.is_empty() && text.len() + 1 + len > CHUNK_BYTES)
        .into_iter()
        .map(|(text, idx)| (url(&text), idx))
        .collect()
}

/// The non-blank lines, trimmed, joined by line breaks in chunks; `full`
/// says when a chunk (its text, the next line's length) is complete.
fn non_blank_chunks(lines: &[String], full: impl Fn(&str, usize) -> bool) -> Vec<(String, Vec<usize>)> {
    let mut out = Vec::new();
    let (mut text, mut idx) = (String::new(), Vec::new());
    for (i, line) in lines.iter().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if !idx.is_empty() && full(&text, line.len()) {
            out.push((std::mem::take(&mut text), std::mem::take(&mut idx)));
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(line);
        idx.push(i);
    }
    if !idx.is_empty() {
        out.push((text, idx));
    }
    out
}

/// What one request gave back.
#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    /// The translated text and the language it was read as, when given.
    Text(String, Option<String>),
    /// The text already is in the language asked for.
    Same,
    /// The day's free allowance is used up.
    Quota,
}

/// Reads a MyMemory answer.
pub fn parse(body: &str) -> Option<Answer> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let status = v.get("responseStatus").and_then(|s| s.as_u64().or_else(|| s.as_str()?.parse().ok()));
    if v.get("quotaFinished").and_then(|q| q.as_bool()) == Some(true) || status == Some(429) {
        return Some(Answer::Quota);
    }
    if status != Some(200) {
        // "PLEASE SELECT TWO DISTINCT LANGUAGES"
        let details = v.get("responseDetails").and_then(|d| d.as_str()).unwrap_or_default();
        return details.contains("DISTINCT LANGUAGES").then_some(Answer::Same);
    }
    let data = v.get("responseData")?;
    let text = unescape(data.get("translatedText")?.as_str()?);
    let lang = data.get("detectedLanguage").and_then(|l| l.as_str()).map(str::to_owned);
    Some(Answer::Text(text, lang))
}

/// The few HTML escapes MyMemory leaves in its text.
fn unescape(s: &str) -> String {
    s.replace("&#39;", "'").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

/// `true` when `lang` (`fr`, `fr-BE`, `zh-CN`) is `target`'s language.
pub fn same_language(lang: &str, target: &str) -> bool {
    let base = |s: &str| s.split(['-', '_']).next().unwrap_or(s).to_ascii_lowercase();
    base(lang) == base(target)
}

/// Puts the translated text of one request back on its lines; `None` when
/// the line count came back different (the lines could not be matched).
pub fn spread(text: &str, idx: &[usize], out: &mut [Option<String>]) -> Option<()> {
    let lines: Vec<&str> = text.trim_end_matches('\n').split('\n').collect();
    if lines.len() != idx.len() {
        return None;
    }
    for (&i, line) in idx.iter().zip(lines) {
        if let Some(slot) = out.get_mut(i) {
            *slot = Some(line.replace('\u{a0}', " ").trim().to_owned()).filter(|l| !l.is_empty());
        }
    }
    Some(())
}

// ---------------------------------------------------------------------------
// DeepL
// ---------------------------------------------------------------------------

/// DeepL's servers: free keys end in `:fx`.
const DEEPL_FREE: &str = "https://api-free.deepl.com";
const DEEPL_PRO: &str = "https://api.deepl.com";
/// Most lines in one DeepL request (its limit is 50 texts).
const DEEPL_LINES: usize = 50;

fn deepl_server(key: &str) -> &'static str {
    if key.trim().ends_with(":fx") { DEEPL_FREE } else { DEEPL_PRO }
}

/// DeepL's name for a target language (`en` → `EN-US`, `pt` → `PT-BR`).
pub fn deepl_target(lang: &str) -> String {
    let base = lang.split(['-', '_']).next().unwrap_or(lang).to_ascii_lowercase();
    match base.as_str() {
        "en" => "EN-US".to_owned(),
        "pt" => "PT-BR".to_owned(),
        "zh" => "ZH-HANS".to_owned(),
        other => other.to_ascii_uppercase(),
    }
}

/// The JSON bodies translating `lines`, each with the indexes of its lines.
pub fn deepl_requests(lines: &[String], target: &str) -> Vec<(String, Vec<usize>)> {
    let target = deepl_target(target);
    let mut out = Vec::new();
    let mut texts: Vec<&str> = Vec::new();
    let mut idx = Vec::new();
    let mut flush = |texts: &mut Vec<&str>, idx: &mut Vec<usize>| {
        if !idx.is_empty() {
            let body = serde_json::json!({ "text": texts, "target_lang": target });
            out.push((body.to_string(), std::mem::take(idx)));
            texts.clear();
        }
    };
    for (i, line) in lines.iter().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        texts.push(line);
        idx.push(i);
        if idx.len() == DEEPL_LINES {
            flush(&mut texts, &mut idx);
        }
    }
    flush(&mut texts, &mut idx);
    out
}

/// Reads a DeepL answer: each text with the language it was read as.
pub fn parse_deepl(body: &str) -> Option<Vec<(String, Option<String>)>> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    v.get("translations")?
        .as_array()?
        .iter()
        .map(|t| {
            let text = t.get("text")?.as_str()?.to_owned();
            let lang = t.get("detected_source_language").and_then(|l| l.as_str()).map(str::to_ascii_lowercase);
            Some((text, lang))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// The translator
// ---------------------------------------------------------------------------

/// One HTTP request: a GET, or a POST when it has a JSON body.
pub struct HttpRequest<'a> {
    pub url: &'a str,
    /// `Authorization` header.
    pub auth: Option<&'a str>,
    pub json: Option<&'a str>,
}

/// Sends a request: the status and the body.
pub type Http = Box<dyn Fn(&HttpRequest<'_>) -> Result<(u16, String)> + Send + Sync>;

/// Most translations kept on disk.
const CACHE_ENTRIES: usize = 400;
pub const CACHE_FILE: &str = "lyrics_translations.json";
pub const SETTINGS_FILE: &str = "translation.json";

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct Cached {
    /// Hash of the lyrics' lines.
    key: String,
    lang: String,
    translation: LyricsTranslation,
}

/// Why a service gave nothing.
#[derive(Debug)]
enum Failure {
    /// Its free allowance is used up.
    Quota,
    Other(GengfiError),
}

impl From<GengfiError> for Failure {
    fn from(e: GengfiError) -> Self {
        Failure::Other(e)
    }
}

/// Error text when every free allowance is used up (the interface
/// recognizes "allowance").
pub const QUOTA_ERROR: &str = "translation: the free allowance is used up";

pub struct Translator {
    http: Http,
    mymemory: String,
    /// DeepL's server, `None`: chosen from the key.
    deepl: Option<String>,
    settings: RwLock<LyricsTranslationSettings>,
    settings_path: Option<PathBuf>,
    cache: Mutex<Vec<Cached>>,
    cache_path: Option<PathBuf>,
}

fn lines_key(lines: &[String]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for l in lines {
        h.update(l.as_bytes());
        h.update([0]);
    }
    h.finalize().iter().take(12).map(|b| format!("{b:02x}")).collect()
}

fn read_json<T: serde::de::DeserializeOwned + Default>(path: Option<&PathBuf>) -> T {
    path.and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn write_json<T: serde::Serialize>(path: Option<&PathBuf>, value: &T) {
    let Some(path) = path else { return };
    match serde_json::to_vec(value) {
        Ok(bytes) => {
            if let Err(e) = gengfi_model::paths::write_atomic(path, &bytes) {
                tracing::warn!("translation: cannot save {}: {e}", path.display());
            }
        }
        Err(e) => tracing::warn!("translation: {e}"),
    }
}

impl Translator {
    /// The real services, through `agent`.
    pub fn new(agent: ureq::Agent) -> Self {
        Self::with_http(API, None, Box::new(move |req| send(&agent, req)))
    }

    /// Other servers and transport (tests).
    pub fn with_http(mymemory: &str, deepl: Option<&str>, http: Http) -> Self {
        Self {
            http,
            mymemory: mymemory.to_owned(),
            deepl: deepl.map(str::to_owned),
            settings: RwLock::new(LyricsTranslationSettings::default()),
            settings_path: None,
            cache: Mutex::new(Vec::new()),
            cache_path: None,
        }
    }

    /// Keeps the settings and the translations in `dir`.
    pub fn with_dir(mut self, dir: PathBuf) -> Self {
        self.settings_path = Some(dir.join(SETTINGS_FILE));
        self.cache_path = Some(dir.join(CACHE_FILE));
        *self.settings.get_mut() = read_json(self.settings_path.as_ref());
        *self.cache.get_mut() = read_json(self.cache_path.as_ref());
        self
    }

    /// The settings, with the DeepL key hidden but for its end.
    pub fn settings(&self) -> LyricsTranslationSettings {
        let mut s = self.settings.read().clone();
        s.deepl_key = mask(&s.deepl_key);
        s
    }

    /// Changes the settings: `None` keeps a value, an empty text clears it.
    pub fn set_settings(&self, deepl_key: Option<String>, email: Option<String>) -> Result<LyricsTranslationSettings> {
        {
            let mut s = self.settings.write();
            if let Some(key) = deepl_key {
                let key = key.trim().to_owned();
                if key.len() > 200 || key.chars().any(|c| c.is_whitespace() || c.is_control()) {
                    return Err(GengfiError::invalid("this DeepL key is not valid"));
                }
                s.deepl_key = key;
            }
            if let Some(email) = email {
                let email = email.trim().to_owned();
                if !email.is_empty()
                    && (email.len() > 200 || !email.contains('@') || email.contains(char::is_whitespace))
                {
                    return Err(GengfiError::invalid("this e-mail address is not valid"));
                }
                s.email = email;
            }
            write_json(self.settings_path.as_ref(), &*s);
        }
        Ok(self.settings())
    }

    /// `lyrics` translated into `target` (`fr`, `en`…), line by line. All
    /// lines `None` when the lyrics already are in that language.
    pub fn translate(&self, lyrics: &Lyrics, target: &str) -> Result<LyricsTranslation> {
        let lines = source_lines(lyrics);
        let key = lines_key(&lines);
        if let Some(c) = self.cache.lock().iter().find(|c| c.key == key && c.lang == target) {
            return Ok(c.translation.clone());
        }
        let settings = self.settings.read().clone();
        let mut quota = false;
        let mut error = None;
        let deepl = !settings.deepl_key.is_empty();
        for use_deepl in [true, false] {
            if use_deepl && !deepl {
                continue;
            }
            let result = if use_deepl {
                self.by_deepl(&lines, target, &settings.deepl_key)
            } else {
                self.by_mymemory(&lines, target, &settings.email)
            };
            match result {
                Ok(mut out) => {
                    // A line translated into itself is not shown twice.
                    for (line, t) in lines.iter().zip(out.lines.iter_mut()) {
                        if t.as_deref().is_some_and(|t| t.eq_ignore_ascii_case(line.trim())) {
                            *t = None;
                        }
                    }
                    self.keep(key, target, &out);
                    return Ok(out);
                }
                Err(Failure::Quota) => quota = true,
                Err(Failure::Other(e)) => {
                    tracing::info!(deepl = use_deepl, "translation failed: {e}");
                    error = Some(e);
                }
            }
        }
        if quota {
            return Err(GengfiError::network(QUOTA_ERROR));
        }
        Err(error.unwrap_or_else(|| GengfiError::network("translation unavailable")))
    }

    fn keep(&self, key: String, lang: &str, translation: &LyricsTranslation) {
        let mut cache = self.cache.lock();
        cache.retain(|c| !(c.key == key && c.lang == lang));
        cache.push(Cached { key, lang: lang.to_owned(), translation: translation.clone() });
        let excess = cache.len().saturating_sub(CACHE_ENTRIES);
        cache.drain(..excess);
        write_json(self.cache_path.as_ref(), &*cache);
    }

    fn empty(lines: &[String], target: &str) -> LyricsTranslation {
        LyricsTranslation { lang: target.to_owned(), source_lang: None, lines: vec![None; lines.len()] }
    }

    fn by_mymemory(
        &self,
        lines: &[String],
        target: &str,
        email: &str,
    ) -> std::result::Result<LyricsTranslation, Failure> {
        let mut out = Self::empty(lines, target);
        for (url, idx) in requests_as(&self.mymemory, lines, target, email) {
            let (status, body) = (self.http)(&HttpRequest { url: &url, auth: None, json: None })?;
            if status == 429 {
                return Err(Failure::Quota);
            }
            match parse(&body) {
                Some(Answer::Text(text, lang)) => {
                    if out.source_lang.is_none() {
                        out.source_lang = lang.clone();
                    }
                    let own = lang.as_deref().is_some_and(|l| same_language(l, target));
                    // Lines that could not be matched stay untranslated.
                    if !own && spread(&text, &idx, &mut out.lines).is_none() {
                        tracing::debug!("translation: line count changed");
                    }
                }
                Some(Answer::Same) => {}
                Some(Answer::Quota) => return Err(Failure::Quota),
                None => {
                    return Err(GengfiError::network(format!("MyMemory: unreadable answer (HTTP {status})")).into());
                }
            }
        }
        Ok(out)
    }

    fn by_deepl(&self, lines: &[String], target: &str, key: &str) -> std::result::Result<LyricsTranslation, Failure> {
        let server = self.deepl.as_deref().unwrap_or_else(|| deepl_server(key));
        let url = format!("{server}/v2/translate");
        let auth = format!("DeepL-Auth-Key {key}");
        let mut out = Self::empty(lines, target);
        for (body, idx) in deepl_requests(lines, target) {
            let (status, answer) = (self.http)(&HttpRequest { url: &url, auth: Some(&auth), json: Some(&body) })?;
            match status {
                200 => {}
                456 => return Err(Failure::Quota),
                401 | 403 => return Err(GengfiError::auth("DeepL refused the key").into()),
                s => return Err(GengfiError::network(format!("DeepL: HTTP {s}")).into()),
            }
            let texts = parse_deepl(&answer).ok_or_else(|| GengfiError::network("DeepL: unreadable answer"))?;
            for (&i, (text, lang)) in idx.iter().zip(texts) {
                if out.source_lang.is_none() {
                    out.source_lang = lang.clone();
                }
                if lang.as_deref().is_some_and(|l| same_language(l, target)) {
                    continue;
                }
                if let Some(slot) = out.lines.get_mut(i) {
                    *slot = Some(text.trim().to_owned()).filter(|t| !t.is_empty());
                }
            }
        }
        Ok(out)
    }
}

/// `…abcd` for a key ending in `abcd`.
fn mask(key: &str) -> String {
    if key.is_empty() {
        return String::new();
    }
    let tail: String = key.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
    format!("…{tail}")
}

fn send(agent: &ureq::Agent, req: &HttpRequest<'_>) -> Result<(u16, String)> {
    let fail = |e: ureq::Error| GengfiError::network(format!("translation: {e}"));
    let mut resp = match req.json {
        Some(body) => {
            let mut r = agent.post(req.url).header("Content-Type", "application/json");
            if let Some(auth) = req.auth {
                r = r.header("Authorization", auth);
            }
            r.send(body.as_bytes()).map_err(fail)?
        }
        None => {
            let mut r = agent.get(req.url);
            if let Some(auth) = req.auth {
                r = r.header("Authorization", auth);
            }
            r.call().map_err(fail)?
        }
    };
    let status = resp.status().as_u16();
    let body = resp.body_mut().with_config().limit(1 << 20).read_to_string().map_err(fail)?;
    Ok((status, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Invented lines only: real song lyrics are never used as fixtures.
    #[test]
    fn lines_are_sent_in_chunks_without_blanks() {
        let lines: Vec<String> = ["Hello there", "", "Second line"].iter().map(|s| (*s).to_owned()).collect();
        let reqs = requests("http://t.test/get", &lines, "fr");
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].1, vec![0, 2]);
        assert_eq!(reqs[0].0, "http://t.test/get?q=Hello%20there%0ASecond%20line&langpair=Autodetect%7Cfr");
        let long: Vec<String> = (0..100).map(|i| format!("line number {i} with some words in it")).collect();
        let reqs = requests("http://t.test/get", &long, "fr");
        assert!(reqs.len() > 1);
        assert_eq!(reqs.iter().map(|r| r.1.len()).sum::<usize>(), 100);
    }

    #[test]
    fn answers_go_back_on_their_lines() {
        let body = r#"{"responseData":{"translatedText":"Bonjour\u00a0!\nC&#39;est tout","detectedLanguage":"en"},"quotaFinished":false,"responseStatus":200}"#;
        let Some(Answer::Text(text, lang)) = parse(body) else { panic!("text expected") };
        assert_eq!(lang.as_deref(), Some("en"));
        let mut out = vec![None; 3];
        spread(&text, &[0, 2], &mut out).unwrap();
        assert_eq!(out, vec![Some("Bonjour !".to_owned()), None, Some("C'est tout".to_owned())]);
        assert!(spread("only one", &[0, 2], &mut out).is_none());
        assert_eq!(
            parse(
                r#"{"responseData":{"translatedText":"MYMEMORY WARNING"},"quotaFinished":true,"responseStatus":429}"#
            ),
            Some(Answer::Quota)
        );
        assert!(parse("<html>").is_none());
        assert!(same_language("fr-BE", "fr") && !same_language("en", "fr"));
    }

    fn lyrics(lines: &[&str]) -> Lyrics {
        Lyrics {
            text: lines.join("\n"),
            synced: lines
                .iter()
                .enumerate()
                .map(|(i, t)| gengfi_model::LyricLine {
                    start_ms: i as u64 * 1000,
                    text: (*t).into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    type Log = std::sync::Arc<Mutex<Vec<String>>>;

    /// MyMemory answers `mymemory`, DeepL `deepl` (status, body).
    fn translator(mymemory: (u16, &'static str), deepl: (u16, &'static str)) -> (Translator, Log) {
        let log: Log = Default::default();
        let seen = log.clone();
        let http: Http = Box::new(move |req| {
            seen.lock().push(format!("{} {}", req.url, req.json.unwrap_or("")));
            let (status, body) = if req.url.starts_with("http://deepl.test") { deepl } else { mymemory };
            if req.url.starts_with("http://deepl.test") {
                assert_eq!(req.auth, Some("DeepL-Auth-Key k:fx"));
            }
            Ok((status, body.to_owned()))
        });
        (Translator::with_http("http://mm.test/get", Some("http://deepl.test"), http), log)
    }

    const MM_OK: &str =
        r#"{"responseData":{"translatedText":"Un\nDeux","detectedLanguage":"en"},"responseStatus":200}"#;
    const MM_QUOTA: &str =
        r#"{"responseData":{"translatedText":"MYMEMORY WARNING"},"quotaFinished":true,"responseStatus":429}"#;
    const DEEPL_OK: &str = r#"{"translations":[{"detected_source_language":"EN","text":"Uno"},{"detected_source_language":"EN","text":"Dos"}]}"#;

    #[test]
    fn translations_follow_the_lines_and_are_kept() {
        let (t, log) = translator((200, MM_OK), (200, DEEPL_OK));
        let song = lyrics(&["One", "", "Two"]);
        let fr = t.translate(&song, "fr").unwrap();
        assert_eq!(fr.lines, vec![Some("Un".to_owned()), None, Some("Deux".to_owned())]);
        assert_eq!(fr.source_lang.as_deref(), Some("en"));
        // Asked again: from the cache.
        t.translate(&song, "fr").unwrap();
        assert_eq!(log.lock().len(), 1);
        assert!(t.translate(&song, "en-US").unwrap().same_language());
    }

    #[test]
    fn deepl_comes_first_with_a_key_and_mymemory_takes_over() {
        let dir = std::env::temp_dir().join(format!("gengfi-translate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (t, log) = translator((200, MM_OK), (200, DEEPL_OK));
        let t = t.with_dir(dir.clone());
        let s = t.set_settings(Some(" k:fx ".into()), Some("me@example.com".into())).unwrap();
        assert_eq!(s.deepl_key, "…k:fx");
        let es = t.translate(&lyrics(&["One", "Two"]), "es").unwrap();
        assert_eq!(es.lines, vec![Some("Uno".to_owned()), Some("Dos".to_owned())]);
        assert!(log.lock()[0].contains(r#""target_lang":"ES""#));
        // Kept on disk with the settings.
        let (again, log2) = translator((500, ""), (500, ""));
        let again = again.with_dir(dir.clone());
        assert_eq!(again.translate(&lyrics(&["One", "Two"]), "es").unwrap(), es);
        assert!(log2.lock().is_empty());
        assert_eq!(again.settings().email, "me@example.com");

        // DeepL's month used up: MyMemory, with the e-mail address.
        let (t, log) = translator((200, MM_OK), (456, ""));
        let t = t.with_dir(dir.clone());
        let fr = t.translate(&lyrics(&["One", "Two"]), "fr").unwrap();
        assert_eq!(fr.lines[0].as_deref(), Some("Un"));
        assert!(log.lock()[1].contains("&de=me%40example.com"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// MyMemory's answer to a text already in the language asked for.
    const MM_SAME: &str = r#"{"responseData":{"translatedText":"PLEASE SELECT TWO DISTINCT LANGUAGES"},"quotaFinished":null,"responseDetails":"PLEASE SELECT TWO DISTINCT LANGUAGES","responseStatus":"403"}"#;

    #[test]
    fn lyrics_already_in_the_language_are_no_failure() {
        let (t, log) = translator((200, MM_SAME), (200, DEEPL_OK));
        let song = lyrics(&["Un", "Deux"]);
        assert!(t.translate(&song, "fr").unwrap().same_language());
        // Kept like a translation: not asked again.
        t.translate(&song, "fr").unwrap();
        assert_eq!(log.lock().len(), 1);
    }

    /// A song in two languages: the part to translate still is.
    #[test]
    fn a_part_already_in_the_language_leaves_the_rest_translated() {
        let http: Http = Box::new(|req| {
            let own = req.url.contains("Quelques");
            Ok((200, if own { MM_SAME } else { MM_OK }.to_owned()))
        });
        let t = Translator::with_http("http://mm.test/get", None, http);
        let own = "Quelques mots ".repeat(35);
        for order in [["One", "Two", &own], [&own, "One", "Two"]] {
            let fr = t.translate(&lyrics(&order), "fr").unwrap();
            let expected = order.map(|l| match l {
                "One" => Some("Un".to_owned()),
                "Two" => Some("Deux".to_owned()),
                _ => None,
            });
            assert_eq!(fr.lines, expected);
        }
    }

    #[test]
    fn every_allowance_used_up_says_so() {
        let (t, _) = translator((200, MM_QUOTA), (456, ""));
        let err = t.translate(&lyrics(&["One"]), "fr").unwrap_err();
        assert!(err.message.contains("allowance"));
        let (t, _) = translator((429, "Too many"), (200, DEEPL_OK));
        assert!(t.translate(&lyrics(&["One"]), "fr").unwrap_err().message.contains("allowance"));
        assert!(t.set_settings(Some("bad key".into()), None).is_err());
        assert!(t.set_settings(None, Some("nope".into())).is_err());
        assert_eq!(t.set_settings(Some(String::new()), Some(String::new())).unwrap().deepl_key, "");
    }

    #[test]
    fn deepl_requests_carry_fifty_lines_at_most() {
        assert_eq!(deepl_target("en"), "EN-US");
        assert_eq!(deepl_target("pt"), "PT-BR");
        assert_eq!(deepl_target("fr"), "FR");
        let lines: Vec<String> = (0..120).map(|i| if i % 10 == 0 { String::new() } else { format!("l{i}") }).collect();
        let reqs = deepl_requests(&lines, "de");
        assert_eq!(reqs.iter().map(|r| r.1.len()).collect::<Vec<_>>(), vec![50, 50, 8]);
        assert!(parse_deepl("{}").is_none());
    }
}
