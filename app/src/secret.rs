//! Saved passwords and tokens, encrypted with Windows DPAPI for this PC (same format as 2.x, so
//! passwords saved by the old version still work).

use base64::Engine as _;

use crate::util::{Error, Res};

const ENTROPY: &[u8] = b"Vaultline.secret.v1";

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_LOCAL_MACHINE, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 }
    }

    pub fn protect(data: &[u8], entropy: &[u8]) -> Option<Vec<u8>> {
        unsafe {
            let input = blob(data);
            let ent = blob(entropy);
            let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
            let ok = CryptProtectData(
                &input,
                std::ptr::null(),
                &ent,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_LOCAL_MACHINE | CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            );
            if ok == 0 {
                return None;
            }
            let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as _);
            Some(v)
        }
    }

    pub fn unprotect(data: &[u8], entropy: &[u8]) -> Option<Vec<u8>> {
        unsafe {
            let input = blob(data);
            let ent = blob(entropy);
            let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
            let ok = CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                &ent,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            );
            if ok == 0 {
                return None;
            }
            let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as _);
            Some(v)
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn protect(data: &[u8], _: &[u8]) -> Option<Vec<u8>> {
        Some(data.to_vec())
    }
    pub fn unprotect(data: &[u8], _: &[u8]) -> Option<Vec<u8>> {
        Some(data.to_vec())
    }
}

pub fn protect(plain: &str) -> Res<String> {
    let bytes = imp::protect(plain.as_bytes(), ENTROPY).ok_or_else(|| Error::msg("Windows couldn't encrypt the password."))?;
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

pub fn unprotect(protected: Option<&str>) -> Res<String> {
    let Some(p) = protected.filter(|s| !s.is_empty()) else { return Ok(String::new()) };
    let bad = || Error::msg("A saved password couldn't be read (it may have come from another PC). Enter it again.");
    let raw = base64::engine::general_purpose::STANDARD.decode(p).map_err(|_| bad())?;
    let plain = imp::unprotect(&raw, ENTROPY).ok_or_else(bad)?;
    String::from_utf8(plain).map_err(|_| bad())
}
