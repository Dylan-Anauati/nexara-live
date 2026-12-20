//! Secrets encrypted by Windows (DPAPI) for the current user: another account,
//! or a copy of the file on another PC, can't read them.

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr().cast_mut() }
}

/// Copies what Windows returned and frees it, wiped first: it may be the secret.
///
/// # Safety
/// `out` must come from a successful `CryptProtectData` or `CryptUnprotectData`.
unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    if out.pbData.is_null() {
        return Vec::new();
    }
    // SAFETY: `pbData` points to `cbData` bytes that are ours to free.
    unsafe {
        let data = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        std::ptr::write_bytes(out.pbData, 0, out.cbData as usize);
        LocalFree(Some(HLOCAL(out.pbData.cast())));
        data
    }
}

pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: the input outlives the call, which only reads it.
    unsafe {
        CryptProtectData(&blob(data), None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
        Some(take(out))
    }
}

pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: the input outlives the call, which only reads it.
    unsafe {
        CryptUnprotectData(&blob(data), None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
        Some(take(out))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn comes_back_the_same_and_rejects_tampering() {
        let mut sealed = super::protect(b"live_123").unwrap();
        assert!(!sealed.windows(8).any(|w| w == b"live_123"));
        assert_eq!(super::unprotect(&sealed).unwrap(), b"live_123");
        *sealed.last_mut().unwrap() ^= 1;
        assert!(super::unprotect(&sealed).is_none());
    }
}

/// The root certificates this PC trusts (DER), as browsers see them. Antivirus
/// programs that inspect HTTPS add their own here.
pub fn trusted_roots() -> Vec<Vec<u8>> {
    use windows::Win32::Security::Cryptography::{CertCloseStore, CertEnumCertificatesInStore, CertOpenSystemStoreW};
    let mut roots = Vec::new();
    unsafe {
        let Ok(store) = CertOpenSystemStoreW(None, windows::core::w!("ROOT")) else { return roots };
        // Each call frees the previous certificate; the last one returns null.
        let mut cert = CertEnumCertificatesInStore(store, None);
        while let Some(c) = cert.as_ref() {
            roots.push(std::slice::from_raw_parts(c.pbCertEncoded, c.cbCertEncoded as usize).to_vec());
            cert = CertEnumCertificatesInStore(store, Some(cert));
        }
        let _ = CertCloseStore(Some(store), 0);
    }
    roots
}
