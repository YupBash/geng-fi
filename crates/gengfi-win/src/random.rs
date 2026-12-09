//! Random bytes from the operating system's secure generator, for secrets: the
//! API token, the Game State Integration key, the usage-ping install id.
//!
//! Windows: `BCryptGenRandom` with the system-preferred generator. Elsewhere:
//! `/dev/urandom`. Never a seeded generator like `fastrand`, whose next outputs
//! can be computed from earlier ones.

use std::io;

/// Fills `buf` with bytes from the system's secure random generator.
pub fn fill(buf: &mut [u8]) -> io::Result<()> {
    if buf.is_empty() {
        return Ok(());
    }
    imp::fill(buf)
}

/// `bytes` secure random bytes as lowercase hex (twice as many characters).
pub fn hex(bytes: usize) -> io::Result<String> {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut buf = vec![0u8; bytes];
    fill(&mut buf)?;
    Ok(buf.iter().flat_map(|b| [DIGITS[usize::from(b >> 4)], DIGITS[usize::from(b & 0x0f)]]).map(char::from).collect())
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};

    pub fn fill(buf: &mut [u8]) -> std::io::Result<()> {
        let len = u32::try_from(buf.len()).map_err(|_| std::io::Error::other("too many random bytes at once"))?;
        // SAFETY: `buf` is valid for `len` bytes of writes; the system-preferred
        // generator needs no algorithm handle.
        let status =
            unsafe { BCryptGenRandom(std::ptr::null_mut(), buf.as_mut_ptr(), len, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
        if status < 0 {
            return Err(std::io::Error::other(format!("BCryptGenRandom failed (NTSTATUS {status:#010x})")));
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io::Read;

    pub fn fill(buf: &mut [u8]) -> std::io::Result<()> {
        std::fs::File::open("/dev/urandom")?.read_exact(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_secrets_differ_every_time() {
        let (a, b) = (hex(32).unwrap(), hex(32).unwrap());
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')), "{a}");
        assert_ne!(a, b);
        assert_eq!(hex(0).unwrap(), "");
    }

    #[test]
    fn the_whole_buffer_is_filled() {
        let mut buf = vec![0u8; 64 * 1024];
        fill(&mut buf).unwrap();
        // 64 KiB of real random bytes hold every byte value (one is missing
        // with a probability below 1e-100) and never end with 64 zeros.
        let mut seen = [false; 256];
        buf.iter().for_each(|&b| seen[usize::from(b)] = true);
        assert!(seen.iter().all(|&s| s));
        assert!(buf[buf.len() - 64..].iter().any(|&b| b != 0));
        fill(&mut []).unwrap();
    }
}
