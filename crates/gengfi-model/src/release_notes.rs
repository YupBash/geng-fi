//! Release notes, as the "What's new" windows show them: the GitHub release
//! body read as the little Markdown it uses, without what the user already
//! has (download links, the changelog link) and without the sections meant
//! for the other platform.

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
