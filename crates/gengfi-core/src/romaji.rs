//! Japanese kana read in Latin letters (Hepburn romaji), for lyrics lines.
//!
//! Only kana can be read without a dictionary: a line with kanji is left to
//! the lyrics source's own romaji (NetEase has it for many songs).

/// The line in romaji, when it has Japanese kana and every character can be
/// read (kana, Latin letters, digits, spaces and punctuation; no kanji).
pub fn line(text: &str) -> Option<String> {
    if !text.chars().any(is_kana) || text.chars().any(is_kanji) {
        return None;
    }
    let chars: Vec<char> = text.chars().map(to_hiragana).collect();
    let mut out = String::with_capacity(text.len() * 2);
    let mut i = 0;
    // A small っ doubles the next consonant.
    let mut double = false;
    while i < chars.len() {
        let c = chars[i];
        if c == 'っ' {
            double = true;
            i += 1;
            continue;
        }
        if c == 'ー' {
            if let Some(v) = out.chars().rev().find(|c| "aeiou".contains(*c)) {
                out.push(v);
            }
            i += 1;
            continue;
        }
        // Two-kana syllables first (きゃ → kya).
        let pair = chars.get(i + 1).and_then(|&n| digraph(c, n));
        let (syllable, used) = match pair {
            Some(s) => (s.to_owned(), 2),
            None => match mono(c) {
                Some(s) => (s.to_owned(), 1),
                None => (punct(c).to_string(), 1),
            },
        };
        if double {
            if let Some(first) = syllable.chars().next().filter(|c| c.is_ascii_alphabetic() && !"aeiou".contains(*c)) {
                out.push(if syllable.starts_with("ch") { 't' } else { first });
            }
            double = false;
        }
        // ん before a vowel or y: n' (kan'i, not kani).
        if out.ends_with('n')
            && chars.get(i.wrapping_sub(1)) == Some(&'ん')
            && syllable.starts_with(|c: char| "aeiouy".contains(c))
        {
            out.push('\'');
        }
        out.push_str(&syllable);
        i += used;
    }
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    (!out.is_empty()).then_some(out)
}

/// Japanese punctuation turned into Latin punctuation (for romaji from
/// elsewhere, which often keeps 「」 and full-width marks).
pub fn latin_punctuation(text: &str) -> String {
    let out: String = text.chars().map(punct).collect();
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_kana(c: char) -> bool {
    matches!(c, '\u{3041}'..='\u{3096}' | '\u{30A1}'..='\u{30FA}')
}

fn is_kanji(c: char) -> bool {
    matches!(c, '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}' | '\u{F900}'..='\u{FAFF}' | '々')
}

/// Katakana to the matching hiragana (ー kept).
fn to_hiragana(c: char) -> char {
    match c {
        '\u{30A1}'..='\u{30F6}' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
        _ => c,
    }
}

fn punct(c: char) -> char {
    match c {
        '、' | '，' => ',',
        '。' | '．' => '.',
        '！' => '!',
        '？' => '?',
        '「' | '」' | '『' | '』' => '"',
        '（' => '(',
        '）' => ')',
        '　' | '・' => ' ',
        '～' | '〜' => '~',
        c => c,
    }
}

fn digraph(a: char, b: char) -> Option<&'static str> {
    const ROWS: &[(char, [&str; 3])] = &[
        ('き', ["kya", "kyu", "kyo"]),
        ('ぎ', ["gya", "gyu", "gyo"]),
        ('し', ["sha", "shu", "sho"]),
        ('じ', ["ja", "ju", "jo"]),
        ('ち', ["cha", "chu", "cho"]),
        ('ぢ', ["ja", "ju", "jo"]),
        ('に', ["nya", "nyu", "nyo"]),
        ('ひ', ["hya", "hyu", "hyo"]),
        ('び', ["bya", "byu", "byo"]),
        ('ぴ', ["pya", "pyu", "pyo"]),
        ('み', ["mya", "myu", "myo"]),
        ('り', ["rya", "ryu", "ryo"]),
    ];
    let col = match b {
        'ゃ' => 0,
        'ゅ' => 1,
        'ょ' => 2,
        _ => return None,
    };
    ROWS.iter().find(|(k, _)| *k == a).map(|(_, r)| r[col])
}

fn mono(c: char) -> Option<&'static str> {
    Some(match c {
        'あ' => "a",
        'い' => "i",
        'う' => "u",
        'え' => "e",
        'お' => "o",
        'ぁ' => "a",
        'ぃ' => "i",
        'ぅ' => "u",
        'ぇ' => "e",
        'ぉ' => "o",
        'か' => "ka",
        'き' => "ki",
        'く' => "ku",
        'け' => "ke",
        'こ' => "ko",
        'が' => "ga",
        'ぎ' => "gi",
        'ぐ' => "gu",
        'げ' => "ge",
        'ご' => "go",
        'さ' => "sa",
        'し' => "shi",
        'す' => "su",
        'せ' => "se",
        'そ' => "so",
        'ざ' => "za",
        'じ' => "ji",
        'ず' => "zu",
        'ぜ' => "ze",
        'ぞ' => "zo",
        'た' => "ta",
        'ち' => "chi",
        'つ' => "tsu",
        'て' => "te",
        'と' => "to",
        'だ' => "da",
        'ぢ' => "ji",
        'づ' => "zu",
        'で' => "de",
        'ど' => "do",
        'な' => "na",
        'に' => "ni",
        'ぬ' => "nu",
        'ね' => "ne",
        'の' => "no",
        'は' => "ha",
        'ひ' => "hi",
        'ふ' => "fu",
        'へ' => "he",
        'ほ' => "ho",
        'ば' => "ba",
        'び' => "bi",
        'ぶ' => "bu",
        'べ' => "be",
        'ぼ' => "bo",
        'ぱ' => "pa",
        'ぴ' => "pi",
        'ぷ' => "pu",
        'ぺ' => "pe",
        'ぽ' => "po",
        'ま' => "ma",
        'み' => "mi",
        'む' => "mu",
        'め' => "me",
        'も' => "mo",
        'や' => "ya",
        'ゆ' => "yu",
        'よ' => "yo",
        'ゃ' => "ya",
        'ゅ' => "yu",
        'ょ' => "yo",
        'ら' => "ra",
        'り' => "ri",
        'る' => "ru",
        'れ' => "re",
        'ろ' => "ro",
        'わ' => "wa",
        'ゐ' => "i",
        'ゑ' => "e",
        'を' => "o",
        'ん' => "n",
        'ゔ' => "vu",
        'ゎ' => "wa",
        'ゕ' => "ka",
        'ゖ' => "ke",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::line;

    #[test]
    fn kana_read_as_romaji() {
        assert_eq!(line("ありがとう").as_deref(), Some("arigatou"));
        assert_eq!(line("きょう は いい てんき").as_deref(), Some("kyou ha ii tenki"));
        assert_eq!(line("ちょっと まって").as_deref(), Some("chotto matte"));
        assert_eq!(line("いっしょに").as_deref(), Some("isshoni"));
        assert_eq!(line("コーヒー").as_deref(), Some("koohii"));
        assert_eq!(line("きんようび").as_deref(), Some("kin'youbi"));
        assert_eq!(line("ドキドキ！").as_deref(), Some("dokidoki!"));
        assert_eq!(line("Baby、だいすき").as_deref(), Some("Baby,daisuki"));
    }

    #[test]
    fn punctuation_from_other_sources() {
        assert_eq!(super::latin_punctuation("「sa yo na ra」da ke　da tta！"), "\"sa yo na ra\"da ke da tta!");
    }

    #[test]
    fn lines_without_kana_or_with_kanji_are_left_alone() {
        assert_eq!(line("Hello world"), None);
        assert_eq!(line("今日はいい天気"), None, "kanji need a dictionary");
        assert_eq!(line(""), None);
    }
}
