//! 敏感数据加密：使用 Windows 自带的 DPAPI。
//!
//! 加密后的数据只有“这台电脑上的这个 Windows 账号”才能解开，
//! 文件被拷走到别的电脑或别的账号下都无法解密。

use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum SecureError {
    #[error("加密失败")]
    Encrypt,
    #[error("解密失败（数据可能来自别的电脑或别的 Windows 账号）")]
    Decrypt,
    #[error("读写文件失败：{0}")]
    Io(#[from] std::io::Error),
}

/// 给加密数据加一点“盐”，防止别的程序用同样的方式解出来。
const ENTROPY: &[u8] = b"tg-digest/v1";

#[cfg(windows)]
mod imp {
    use super::{SecureError, ENTROPY};
    use std::ptr;
    use windows_sys::Win32::Foundation::{LocalFree, HLOCAL};
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 }
    }

    fn take_output(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        // SAFETY: Windows 返回的输出缓冲区由我们负责复制后释放。
        unsafe {
            let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as HLOCAL);
            bytes
        }
    }

    pub fn encrypt(plain: &[u8]) -> Result<Vec<u8>, SecureError> {
        let input = blob(plain);
        let entropy = blob(ENTROPY);
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: ptr::null_mut() };
        // SAFETY: 所有指针在调用期间都有效。
        let ok = unsafe {
            CryptProtectData(&input, ptr::null(), &entropy, ptr::null(), ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        if ok == 0 { return Err(SecureError::Encrypt); }
        Ok(take_output(out))
    }

    pub fn decrypt(cipher: &[u8]) -> Result<Vec<u8>, SecureError> {
        let input = blob(cipher);
        let entropy = blob(ENTROPY);
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: ptr::null_mut() };
        // SAFETY: 同上。
        let ok = unsafe {
            CryptUnprotectData(&input, ptr::null_mut(), &entropy, ptr::null(), ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        if ok == 0 { return Err(SecureError::Decrypt); }
        Ok(take_output(out))
    }
}

pub use imp::{decrypt, encrypt};

/// 加密后写入文件。先写临时文件再改名，避免写到一半断电导致文件损坏。
pub fn write_encrypted(path: &Path, plain: &[u8]) -> Result<(), SecureError> {
    let cipher = encrypt(plain)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, cipher)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// 读取并解密文件。文件不存在时返回 `Ok(None)`。
pub fn read_encrypted(path: &Path) -> Result<Option<Vec<u8>>, SecureError> {
    match std::fs::read(path) {
        Ok(cipher) => Ok(Some(decrypt(&cipher)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let secret = "测试 secret 123".as_bytes();
        let enc = encrypt(secret).unwrap();
        assert_ne!(enc, secret);
        assert_eq!(decrypt(&enc).unwrap(), secret);
    }
}
