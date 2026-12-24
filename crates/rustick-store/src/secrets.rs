use std::fs;
use std::path::{Path, PathBuf};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use rand::RngCore;
use rustick_core::StoreError;
use sha2::{Digest, Sha256};

const KEYRING_SERVICE: &str = "rustick";
const SECRET_FILE: &str = "secret.key";
const PASSWORD_FILE: &str = "password.bin";

fn io_err(err: impl ToString) -> StoreError {
    StoreError::Io(err.to_string())
}

fn keyring_account(data_dir: &Path) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data_dir.to_string_lossy().as_bytes());
    format!("sync-password-{}", hex::encode(hasher.finalize()))
}

fn use_keyring(data_dir: &Path) -> bool {
    if std::env::var_os("RUSTICK_KEYRING").is_some_and(|v| v == "0") {
        return false;
    }
    let data = data_dir
        .canonicalize()
        .unwrap_or_else(|_| data_dir.to_path_buf());
    let temp = std::env::temp_dir()
        .canonicalize()
        .unwrap_or_else(|_| std::env::temp_dir());
    if data.starts_with(&temp) {
        return false;
    }
    // macOS 上 /tmp 是 /private/tmp 的符号链接，和 std::env::temp_dir() 不是同一路径。
    if data.starts_with("/tmp") || data.starts_with("/private/tmp") {
        return false;
    }
    true
}

fn secret_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SECRET_FILE)
}

fn password_path(data_dir: &Path) -> PathBuf {
    data_dir.join(PASSWORD_FILE)
}

fn load_or_create_key(data_dir: &Path) -> Result<[u8; 32], StoreError> {
    let path = secret_path(data_dir);
    if path.exists() {
        let bytes = fs::read(&path).map_err(io_err)?;
        if bytes.len() == 32 {
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            return Ok(key);
        }
    }
    let mut key = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut key);
    fs::write(&path, key).map_err(io_err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(key)
}

fn encrypt_to_file(data_dir: &Path, password: &str) -> Result<(), StoreError> {
    let key = load_or_create_key(data_dir)?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| StoreError::Invalid(e.to_string()))?;
    let mut nonce_bytes = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);
    let mut packed = nonce_bytes.to_vec();
    let cipher_text = cipher
        .encrypt(nonce, password.as_bytes())
        .map_err(|e| StoreError::Invalid(e.to_string()))?;
    packed.extend(cipher_text);
    fs::write(password_path(data_dir), packed).map_err(io_err)?;
    Ok(())
}

fn decrypt_from_file(data_dir: &Path) -> Result<Option<String>, StoreError> {
    let path = password_path(data_dir);
    if !path.exists() {
        return Ok(None);
    }
    let packed = fs::read(&path).map_err(io_err)?;
    if packed.len() < 13 {
        return Ok(None);
    }
    let key = load_or_create_key(data_dir)?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| StoreError::Invalid(e.to_string()))?;
    let nonce = Nonce::from_slice(&packed[..12]);
    let plain = cipher
        .decrypt(nonce, &packed[12..])
        .map_err(|e| StoreError::Invalid(e.to_string()))?;
    String::from_utf8(plain)
        .map(Some)
        .map_err(|e| StoreError::Invalid(e.to_string()))
}

fn keyring_entry(data_dir: &Path) -> Result<keyring::Entry, StoreError> {
    keyring::Entry::new(KEYRING_SERVICE, &keyring_account(data_dir))
        .map_err(|e| StoreError::Io(e.to_string()))
}

pub fn load_password(data_dir: &Path, sqlite_fallback: &str) -> Result<String, StoreError> {
    if use_keyring(data_dir) {
        if let Ok(entry) = keyring_entry(data_dir) {
            if let Ok(password) = entry.get_password() {
                if !password.is_empty() {
                    return Ok(password);
                }
            }
        }
    }
    if let Some(password) = decrypt_from_file(data_dir)? {
        return Ok(password);
    }
    Ok(sqlite_fallback.to_string())
}

pub fn store_password(data_dir: &Path, password: &str) -> Result<(), StoreError> {
    if password.is_empty() {
        clear_password(data_dir)?;
        return Ok(());
    }
    let mut stored_in_keyring = false;
    if use_keyring(data_dir) {
        if let Ok(entry) = keyring_entry(data_dir) {
            if entry.set_password(password).is_ok() {
                stored_in_keyring = true;
            }
        }
    }
    if stored_in_keyring {
        let _ = fs::remove_file(password_path(data_dir));
        return Ok(());
    }
    encrypt_to_file(data_dir, password)
}

pub fn clear_password(data_dir: &Path) -> Result<(), StoreError> {
    if use_keyring(data_dir) {
        if let Ok(entry) = keyring_entry(data_dir) {
            let _ = entry.delete_credential();
        }
    }
    let _ = fs::remove_file(password_path(data_dir));
    Ok(())
}
