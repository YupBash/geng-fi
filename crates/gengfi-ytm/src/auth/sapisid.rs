//! `SAPISIDHASH` authorization header used by the YouTube web clients with cookies.

/// Origin hashed into the authorization header for YouTube Music requests.
pub const MUSIC_ORIGIN: &str = "https://music.youtube.com";

fn hash(ts: u64, secret: &str, origin: &str) -> String {
    let mut h = sha1_smol::Sha1::new();
    h.update(format!("{ts} {secret} {origin}").as_bytes());
    format!("{ts}_{}", h.digest())
}

/// Builds the `Authorization` header value:
/// `SAPISIDHASH <ts>_<sha1hex(ts + ' ' + SAPISID + ' ' + origin)>`, followed by
/// ` SAPISID1PHASH …` / ` SAPISID3PHASH …` when `__Secure-1PAPISID` /
/// `__Secure-3PAPISID` are known (same formula with those values).
pub fn authorization(
    sapisid: &str,
    papisid_1p: Option<&str>,
    papisid_3p: Option<&str>,
    origin: &str,
    ts: u64,
) -> String {
    let mut out = format!("SAPISIDHASH {}", hash(ts, sapisid, origin));
    if let Some(v) = papisid_1p {
        out.push_str(" SAPISID1PHASH ");
        out.push_str(&hash(ts, v, origin));
    }
    if let Some(v) = papisid_3p {
        out.push_str(" SAPISID3PHASH ");
        out.push_str(&hash(ts, v, origin));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Expected digests computed independently with Node's `crypto.createHash('sha1')`.
    #[test]
    fn known_answer() {
        assert_eq!(
            authorization("SAPISIDVALUE", None, None, MUSIC_ORIGIN, 1_700_000_000),
            "SAPISIDHASH 1700000000_7ef7126262ab644136fc1ceef792ef2dac969ed5"
        );
        assert_eq!(
            authorization("SAPISIDVALUE", Some("P1VALUE"), Some("P3VALUE"), MUSIC_ORIGIN, 1_700_000_000),
            "SAPISIDHASH 1700000000_7ef7126262ab644136fc1ceef792ef2dac969ed5 \
             SAPISID1PHASH 1700000000_daae9fa8c61568ce95f7b73899934b346572004f \
             SAPISID3PHASH 1700000000_af8f394de379e582818793b4e8a0649f3559ab9b"
        );
    }
}
