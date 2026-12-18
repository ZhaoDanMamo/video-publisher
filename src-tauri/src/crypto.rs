use crate::error::{AppError, AppResult};
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use rand::RngCore;
use std::path::Path;

const KEYCHAIN_SERVICE: &str = "com.videopublisher.app";
const KEYCHAIN_USER: &str = "cookie-master-key";

/// AES-256-GCM 加密；输出格式：12 字节随机 nonce || 密文+tag。
pub fn encrypt(key: &[u8; 32], plaintext: &[u8]) -> AppResult<Vec<u8>> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| AppError::Crypto(e.to_string()))?;
    let mut nonce_bytes = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ciphertext = cipher
        .encrypt(nonce, plaintext)
        .map_err(|e| AppError::Crypto(format!("AES-GCM 加密失败：{e}")))?;
    let mut out = Vec::with_capacity(12 + ciphertext.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

pub fn decrypt(key: &[u8; 32], blob: &[u8]) -> AppResult<Vec<u8>> {
    if blob.len() < 13 {
        return Err(AppError::Crypto("密文长度无效".into()));
    }
    let (nonce_bytes, ciphertext) = blob.split_at(12);
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| AppError::Crypto(e.to_string()))?;
    let nonce = Nonce::from_slice(nonce_bytes);
    cipher
        .decrypt(nonce, ciphertext)
        .map_err(|e| AppError::Crypto(format!("AES-GCM 解密失败：{e}")))
}

/// 获取或创建 Cookie 主密钥：优先 macOS Keychain；不可用时退回到数据目录下的 0600 文件。
/// 设置 `VIDEO_PUBLISHER_KEY_FILE=1` 可强制使用文件方式（测试/无签名 CLI 环境）。
pub fn load_or_create_master_key(data_dir: &Path) -> AppResult<[u8; 32]> {
    let force_file = std::env::var("VIDEO_PUBLISHER_KEY_FILE")
        .map(|v| v == "1")
        .unwrap_or(false);

    if !force_file {
        if let Ok(entry) = keyring::Entry::new(KEYCHAIN_SERVICE, KEYCHAIN_USER) {
            match entry.get_password() {
                Ok(password) => {
                    if let Some(key) = decode_key(&password) {
                        return Ok(key);
                    }
                }
                Err(_) => {
                    let key = random_key();
                    if entry.set_password(&B64.encode(key)).is_ok() {
                        return Ok(key);
                    }
                }
            }
        }
    }

    let key_path = data_dir.join("master.key");
    if key_path.is_file() {
        let text = std::fs::read_to_string(&key_path)?;
        if let Some(key) = decode_key(text.trim()) {
            return Ok(key);
        }
    }
    let key = random_key();
    std::fs::create_dir_all(data_dir)?;
    std::fs::write(&key_path, B64.encode(key))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(key)
}

fn random_key() -> [u8; 32] {
    let mut key = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut key);
    key
}

fn decode_key(text: &str) -> Option<[u8; 32]> {
    let bytes = B64.decode(text.trim()).ok()?;
    if bytes.len() != 32 {
        return None;
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&bytes);
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypt_decrypt_roundtrip() {
        let key = [7u8; 32];
        let plain = br#"{"cookies":[{"name":"sessionid","value":"secret"}]}"#;
        let blob = encrypt(&key, plain).unwrap();
        assert_ne!(blob.as_slice(), plain.as_slice());
        let back = decrypt(&key, &blob).unwrap();
        assert_eq!(back, plain);
    }

    #[test]
    fn decrypt_rejects_tampered_ciphertext() {
        let key = [9u8; 32];
        let mut blob = encrypt(&key, b"hello").unwrap();
        let last = blob.len() - 1;
        blob[last] ^= 0xFF;
        assert!(decrypt(&key, &blob).is_err());
    }

    #[test]
    fn decrypt_rejects_wrong_key() {
        let blob = encrypt(&[1u8; 32], b"hello").unwrap();
        assert!(decrypt(&[2u8; 32], &blob).is_err());
    }

    #[test]
    fn file_key_fallback_is_stable() {
        let dir = std::env::temp_dir().join(format!("vp-crypto-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("VIDEO_PUBLISHER_KEY_FILE", "1");
        let k1 = load_or_create_master_key(&dir).unwrap();
        let k2 = load_or_create_master_key(&dir).unwrap();
        assert_eq!(k1, k2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("master.key")).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
