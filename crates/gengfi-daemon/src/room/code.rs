//! Room codes: the host's addresses and the room's secret key, packed into
//! one line friends can paste (`GF1.` + base64url of a small JSON object).

use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

const PREFIX: &str = "GF1.";
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomCode {
    /// Tried in order by guests.
    #[serde(rename = "a")]
    pub addresses: Vec<SocketAddr>,
    #[serde(rename = "k")]
    pub key: String,
}

pub fn encode(code: &RoomCode) -> String {
    let json = serde_json::to_vec(code).unwrap_or_default();
    let mut out = String::from(PREFIX);
    for chunk in json.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..=chunk.len() {
            out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// Reads a code; spaces, line breaks and quotes around it are ignored.
pub fn decode(text: &str) -> Option<RoomCode> {
    let text: String = text.chars().filter(|c| !c.is_whitespace() && *c != '"' && *c != '\'').collect();
    let body = text.strip_prefix(PREFIX)?;
    if body.len() > 4096 {
        return None;
    }
    let mut bytes = Vec::with_capacity(body.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in body.bytes() {
        let v = ALPHABET.iter().position(|&a| a == c)? as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    let code: RoomCode = serde_json::from_slice(&bytes).ok()?;
    (!code.addresses.is_empty() && code.key.len() >= 16 && code.addresses.len() <= 8).then_some(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip() {
        let code = RoomCode {
            addresses: vec!["203.0.113.7:47820".parse().unwrap(), "[2001:db8::1]:47820".parse().unwrap()],
            key: "00112233445566778899aabbccddeeff".into(),
        };
        let text = encode(&code);
        assert!(text.starts_with("GF1.") && text.is_ascii());
        assert_eq!(decode(&text), Some(code.clone()));
        assert_eq!(decode(&format!("  \"{text}\"\n")), Some(code), "pasted with quotes and spaces");
        assert_eq!(decode("GF1.!!!"), None);
        assert_eq!(decode("hello"), None);
        assert_eq!(decode(&encode(&RoomCode { addresses: vec![], key: "x".repeat(32) })), None);
    }
}
