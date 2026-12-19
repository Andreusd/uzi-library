use aes::Aes128;
use base64::{Engine as _, engine::general_purpose::URL_SAFE};
use cbc::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

type Aes128CbcEnc = cbc::Encryptor<Aes128>;
type Aes128CbcDec = cbc::Decryptor<Aes128>;
type HmacSha256 = Hmac<Sha256>;

static MASTER_DERIVED_KEY: OnceLock<[u8; 32]> = OnceLock::new();

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn read_machine_id() -> Vec<u8> {
    for path in ["/etc/machine-id", "/var/lib/dbus/machine-id"] {
        if let Ok(bytes) = fs::read(path) {
            let s = String::from_utf8_lossy(&bytes).trim().to_string();
            if !s.is_empty() {
                return s.into_bytes();
            }
        }
    }
    if let Ok(host) = std::env::var("HOSTNAME")
        && !host.trim().is_empty()
    {
        return host.trim().as_bytes().to_vec();
    }
    if let Ok(bytes) = fs::read("/etc/hostname") {
        let s = String::from_utf8_lossy(&bytes).trim().to_string();
        if !s.is_empty() {
            return s.into_bytes();
        }
    }
    b"uzilibrary-host".to_vec()
}

fn load_or_create_secret_bytes() -> Vec<u8> {
    let key_dir = home_dir().join(".config").join("uzilibrary");
    let key_file = key_dir.join(".master_key");

    let _ = fs::create_dir_all(&key_dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&key_dir, fs::Permissions::from_mode(0o700));
    }

    if let Ok(bytes) = fs::read(&key_file)
        && bytes.len() >= 32
    {
        return bytes;
    }

    let mut secret = [0u8; 32];
    let _ = getrandom::getrandom(&mut secret);

    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        if let Ok(mut f) = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&key_file)
        {
            let _ = f.write_all(&secret);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = fs::write(&key_file, &secret);
    }

    secret.to_vec()
}

fn get_derived_key() -> &'static [u8; 32] {
    MASTER_DERIVED_KEY.get_or_init(|| {
        let machine_id = read_machine_id();
        let secret_bytes = load_or_create_secret_bytes();
        let mut hasher = Sha256::new();
        hasher.update(&machine_id);
        hasher.update(b"::uzilibrary::");
        hasher.update(&secret_bytes);
        let result = hasher.finalize();
        let mut out = [0u8; 32];
        out.copy_from_slice(&result);
        out
    })
}

pub fn fernet_encrypt_with_key(key: &[u8; 32], plaintext: &[u8]) -> String {
    let signing_key = &key[0..16];
    let encryption_key = &key[16..32];

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let mut iv = [0u8; 16];
    let _ = getrandom::getrandom(&mut iv);

    let ciphertext = Aes128CbcEnc::new(encryption_key.into(), (&iv).into())
        .encrypt_padded_vec_mut::<Pkcs7>(plaintext);

    let mut body = Vec::with_capacity(1 + 8 + 16 + ciphertext.len() + 32);
    body.push(0x80u8);
    body.extend_from_slice(&ts.to_be_bytes());
    body.extend_from_slice(&iv);
    body.extend_from_slice(&ciphertext);

    let mut mac = <HmacSha256 as Mac>::new_from_slice(signing_key).expect("HMAC key size");
    mac.update(&body);
    let tag = mac.finalize().into_bytes();
    body.extend_from_slice(&tag);

    URL_SAFE.encode(&body)
}

pub fn fernet_decrypt_with_key(key: &[u8; 32], token: &str) -> Option<Vec<u8>> {
    let signing_key = &key[0..16];
    let encryption_key = &key[16..32];

    let raw = URL_SAFE.decode(token.as_bytes()).ok()?;
    // Min size: 1 (ver) + 8 (ts) + 16 (iv) + 16 (min padded block) + 32 (hmac) = 73
    if raw.len() < 73 || raw[0] != 0x80 {
        return None;
    }

    let payload_end = raw.len() - 32;
    let payload = &raw[..payload_end];
    let tag = &raw[payload_end..];

    let mut mac = <HmacSha256 as Mac>::new_from_slice(signing_key).ok()?;
    mac.update(payload);
    mac.verify_slice(tag).ok()?;

    let iv = &payload[9..25];
    let ciphertext = &payload[25..];
    if ciphertext.is_empty() || ciphertext.len() % 16 != 0 {
        return None;
    }

    let decrypted = Aes128CbcDec::new(encryption_key.into(), iv.into())
        .decrypt_padded_vec_mut::<Pkcs7>(ciphertext)
        .ok()?;
    Some(decrypted)
}

/// Encrypts plaintext secret returning an armored `enc:v1:<fernet_token>` string.
pub fn encrypt_secret(val: &str) -> String {
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let key = get_derived_key();
    let token = fernet_encrypt_with_key(key, trimmed.as_bytes());
    format!("enc:v1:{token}")
}

/// Decrypts an `enc:v1:<token>` string. Falls back gracefully to plaintext for legacy values.
pub fn decrypt_secret(val: &str) -> String {
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(token) = trimmed.strip_prefix("enc:v1:") {
        let key = get_derived_key();
        match fernet_decrypt_with_key(key, token) {
            Some(bytes) => String::from_utf8(bytes).unwrap_or_default(),
            None => String::new(),
        }
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_fernet() {
        let key = [0x42u8; 32];
        let token = fernet_encrypt_with_key(&key, b"AIzaSy-secret-test-key");
        let dec = fernet_decrypt_with_key(&key, &token).expect("decrypt");
        assert_eq!(dec, b"AIzaSy-secret-test-key");
    }
}
