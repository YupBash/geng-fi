//! Release notes, as the "What's new" windows show them: the GitHub release
//! body read as the little Markdown it uses, without what the user already
//! has (download links, the changelog link) and without the sections meant
//! for the other platform.

/// Notes bundled at build time from `release-notes/vX.Y.Z.md`: (version, body).
const BUNDLED: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/release_notes.rs"));

/// The bundled notes of `version` (without a leading `v`), if any.
pub fn bundled(version: &str) -> Option<&'static str> {
    let version = version.trim_start_matches(['v', 'V']);
    BUNDLED.iter().find(|(v, _)| *v == version).map(|(_, body)| *body)
}

/// `x.y.z` as numbers (a leading `v` and any `-pre`/`+build` suffix ignored).
pub fn parse_version(tag: &str) -> Option<(u64, u64, u64)> {
    let core = tag.trim().trim_start_matches(['v', 'V']).split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
    Some((parts.next()??, parts.next().unwrap_or(Some(0))?, parts.next().unwrap_or(Some(0))?))
}

/// The versions whose notes a user coming from `seen` to `current` has not read,
/// newest first: every release with notes in between, and `current` itself.
/// `known` lists other versions known to exist (e.g. from GitHub).
pub fn unread(seen: Option<&str>, current: &str, known: &[String]) -> Vec<String> {
    let (Some(cur), seen) = (parse_version(current), seen.and_then(parse_version)) else {
        return vec![current.to_owned()];
    };
    let mut out: Vec<((u64, u64, u64), String)> = BUNDLED
        .iter()
        .map(|(v, _)| (*v).to_owned())
        .chain(known.iter().map(|v| v.trim_start_matches(['v', 'V']).to_owned()))
        .filter_map(|v| parse_version(&v).map(|p| (p, v)))
        // Without a last version seen, only this one: the rest is too old to list.
        .filter(|(p, _)| *p <= cur && seen.is_some_and(|s| *p > s))
        .collect();
    out.push((cur, current.trim_start_matches(['v', 'V']).to_owned()));
    out.sort_by_key(|(p, _)| std::cmp::Reverse(*p));
    out.dedup_by(|a, b| a.0 == b.0);
    out.into_iter().map(|(_, v)| v).collect()
}

/// (version, notes) of each release in a GitHub `releases` list document.
pub fn from_github(doc: &serde_json::Value) -> Vec<(String, String)> {
    doc.as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let tag = r["tag_name"].as_str()?;
            Some((tag.trim_start_matches(['v', 'V']).to_owned(), r["body"].as_str().unwrap_or_default().to_owned()))
        })
        .collect()
}

/// One line of the notes, as drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteLine {
    Heading(String),
    Bullet(String),
    Text(String),
}

/// The notes of a release `body`, for the app named `here`: sections whose
/// heading ends in `(Windows)` or `(Android)` are kept only on that one.
/// `###` headings, `-` bullets, `**bold**`, `` `code` `` and `[text](url)`
/// links are read (links kept as text).
pub fn parse(body: &str, here: Platform) -> Vec<NoteLine> {
    let mut out = Vec::new();
    let mut skipping = false;
    for l in body.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if l.contains("releases/download/") || l.contains("geng-fi-cli.exe") || l.starts_with("**Full Changelog**") {
            continue;
        }
        if let Some(h) = l.strip_prefix('#') {
            let h = plain(h.trim_start_matches('#').trim());
            skipping = h.ends_with(&format!("({})", here.other()));
            if !skipping {
                out.push(NoteLine::Heading(h));
            }
        } else if skipping {
            continue;
        } else if let Some(b) = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")) {
            out.push(NoteLine::Bullet(plain(b)));
        } else {
            out.push(NoteLine::Text(plain(l)));
        }
    }
    out
}

/// Which app reads the notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Android,
}

impl Platform {
    fn other(self) -> &'static str {
        match self {
            Platform::Windows => "Android",
            Platform::Android => "Windows",
        }
    }
}

fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find("](").and_then(|close| after[close..].find(')').map(|end| (close, close + end))) {
            Some((close, end)) => {
                out.push_str(&after[..close]);
                rest = &after[end + 1..];
            }
            None => {
                out.push('[');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.replace("**", "").replace('`', "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_drop_the_download_lines_and_read_the_markdown() {
        let body = "**Download [geng-fi.exe](https://x/releases/download/v1/geng-fi.exe)** and run it.\r\n\r\n### New\r\n- **Visualizer**: bars\r\n- Shortcuts (`?`), see [the site](https://y)\r\n\r\n`geng-fi-cli.exe` is optional.\r\n\r\n**Full Changelog**: https://x/compare/v0...v1";
        assert_eq!(
            parse(body, Platform::Windows),
            vec![
                NoteLine::Heading("New".into()),
                NoteLine::Bullet("Visualizer: bars".into()),
                NoteLine::Bullet("Shortcuts (?), see the site".into()),
            ]
        );
        assert_eq!(plain("a [b] c"), "a [b] c");
    }

    #[test]
    fn unread_versions_are_listed_newest_first() {
        let known = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(unread(None, "0.2.23", &[]), vec!["0.2.23"]);
        assert_eq!(unread(Some("0.2.23"), "0.2.23", &[]), vec!["0.2.23"]);
        let got = unread(Some("0.2.20"), "0.2.23", &known(&["v0.2.22", "v0.2.21", "v0.2.20", "v0.2.24", "v0.1.0"]));
        assert_eq!(got, vec!["0.2.23", "0.2.22", "0.2.21"]);
        assert_eq!(unread(Some("x"), "0.2.23", &known(&["v0.2.22"])), vec!["0.2.23"]);
    }

    #[test]
    fn this_version_has_its_notes_bundled() {
        // release.sh refuses to release without them.
        let v = env!("CARGO_PKG_VERSION");
        assert!(bundled(v).is_some_and(|b| !b.trim().is_empty()), "release-notes/v{v}.md");
        assert_eq!(bundled(&format!("v{v}")), bundled(v));
    }

    #[test]
    fn each_app_sees_its_own_sections() {
        let body =
            "### Both\n- one\n### Tray (Windows)\n- two\n### Car mode (Android)\n- three\nmore\n### Again\n- four";
        let titles = |p| {
            parse(body, p)
                .into_iter()
                .map(|l| match l {
                    NoteLine::Heading(t) | NoteLine::Bullet(t) | NoteLine::Text(t) => t,
                })
                .collect::<Vec<_>>()
                .join("|")
        };
        assert_eq!(titles(Platform::Windows), "Both|one|Tray (Windows)|two|Again|four");
        assert_eq!(titles(Platform::Android), "Both|one|Car mode (Android)|three|more|Again|four");
    }
}
