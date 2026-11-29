//! Per-user secret encryption with DPAPI (`CryptProtectData`), used for stored
//! credentials. The ciphertext can only be decrypted by the same Windows user.

pub use imp::{protect, unprotect};

/// `true` when [`protect`]/[`unprotect`] work on this platform.
pub fn is_supported() -> bool {
    cfg!(windows)
}

#[cfg(windows)]
mod imp {
    use crate::util::last_error;
    use legato_model::{LegatoError, Result};
    use crate::ffi::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    fn blob(data: &[u8]) -> Result<CRYPT_INTEGER_BLOB> {
        let len = u32::try_from(data.len()).map_err(|_| LegatoError::invalid("data too large for DPAPI"))?;
        Ok(CRYPT_INTEGER_BLOB { cbData: len, pbData: data.as_ptr().cast_mut() })
    }

    /// Copies an output blob and frees it with `LocalFree`.
    ///
    /// # Safety
    /// `out` must have been filled by a successful DPAPI call.
    unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        if out.pbData.is_null() {
            return Vec::new();
        }
        // SAFETY: DPAPI returned `cbData` valid bytes at `pbData`, allocated with LocalAlloc.
        unsafe {
            let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData.cast());
            v
        }
    }

    /// Encrypts `data` for the current user.
    pub fn protect(data: &[u8]) -> Result<Vec<u8>> {
        let input = blob(data)?;
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: `input` points to live memory that DPAPI only reads; `out` is
        // written by DPAPI and freed by `take`.
        unsafe {
            let ok = CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            );
            if ok == 0 {
                return Err(last_error("CryptProtectData"));
            }
            Ok(take(out))
        }
    }

    /// Decrypts data produced by [`protect`] (same user).
    pub fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
        let input = blob(data)?;
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: as in `protect`.
        unsafe {
            let ok = CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            );
            if ok == 0 {
                return Err(LegatoError::auth(format!(
                    "cannot decrypt protected data (other user or corrupted): {}",
                    last_error("CryptUnprotectData").message
                )));
            }
            Ok(take(out))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use legato_model::{LegatoError, Result};

    /// Unsupported on this platform.
    pub fn protect(_data: &[u8]) -> Result<Vec<u8>> {
        Err(LegatoError::unsupported("DPAPI is only available on Windows"))
    }

    /// Unsupported on this platform.
    pub fn unprotect(_data: &[u8]) -> Result<Vec<u8>> {
        Err(LegatoError::unsupported("DPAPI is only available on Windows"))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let secret = b"SAPISID=abc; __Secure-3PAPISID=def".to_vec();
        let enc = protect(&secret).unwrap();
        assert_ne!(enc, secret);
        assert!(enc.len() > secret.len());
        assert_eq!(unprotect(&enc).unwrap(), secret);
        assert_eq!(unprotect(&protect(b"").unwrap()).unwrap(), b"");
    }

    #[test]
    fn garbage_is_rejected() {
        assert!(unprotect(b"definitely not a dpapi blob").is_err());
    }
}
