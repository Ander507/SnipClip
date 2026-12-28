//! Password-protected vault: AES-256-GCM file-level encryption for the SQLite vault.
//!
//! File format for `snipclip.db.enc`:
//! `[salt 16][nonce 12][ciphertext…]`
//!
//! Salt lives in the encrypted file so unlock works when the plain DB is gone.
//! While the app is running, a derived session key is kept in memory so we can
//! encrypt + wipe the plain DB on exit without prompting again.

use aes_gcm::{
    aead::{AeadInPlace, KeyInit, OsRng},
    Aes256Gcm, Key, Nonce, Tag,
};
use argon2::{Algorithm, Argon2, Params, Version};
use parking_lot::Mutex;
use rand::RngCore;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub const SALT_LEN: usize = 16;
pub const NONCE_LEN: usize = 12;
const HEADER_LEN: usize = SALT_LEN + NONCE_LEN;
const TAG_LEN: usize = 16;

struct SessionKey {
    key: [u8; 32],
    salt: [u8; SALT_LEN],
}

static SESSION: Mutex<Option<SessionKey>> = Mutex::new(None);

fn argon2() -> Argon2<'static> {
    Argon2::new(
        Algorithm::Argon2id,
        Version::V0x13,
        Params::new(32_768, 2, 1, None).unwrap(),
    )
}

fn derive_key(password: &str, salt: &[u8]) -> [u8; 32] {
    let argon = argon2();
    let mut key = [0u8; 32];
    argon
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .expect("argon2 key derivation failed");
    key
}

pub fn generate_salt() -> [u8; SALT_LEN] {
    let mut salt = [0u8; SALT_LEN];
    OsRng.fill_bytes(&mut salt);
    salt
}

pub fn hash_password(password: &str, salt: &[u8]) -> [u8; 32] {
    let argon = argon2();
    let mut hash = [0u8; 32];
    argon
        .hash_password_into(password.as_bytes(), salt, &mut hash)
        .expect("argon2 hash failed");
    hash
}

fn random_nonce() -> [u8; NONCE_LEN] {
    let mut nonce = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut nonce);
    nonce
}

/// `snipclip.db.enc` → `snipclip.db` (Path::with_extension would yield `snipclip.db.db`).
pub fn plain_db_path(enc_path: &Path) -> PathBuf {
    if let Some(name) = enc_path.file_name().and_then(|s| s.to_str()) {
        if let Some(stem) = name.strip_suffix(".enc") {
            return enc_path.with_file_name(stem);
        }
    }
    enc_path.with_extension("db")
}

pub fn enc_db_path(db_path: &Path) -> PathBuf {
    db_path.with_file_name(format!(
        "{}.enc",
        db_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("snipclip.db")
    ))
}

pub fn sidecar(db_path: &Path, suffix: &str) -> PathBuf {
    db_path.with_file_name(format!(
        "{}{}",
        db_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("snipclip.db"),
        suffix
    ))
}

pub fn remember_session(password: &str, salt: &[u8]) {
    let mut salt_arr = [0u8; SALT_LEN];
    let copy_len = salt.len().min(SALT_LEN);
    salt_arr[..copy_len].copy_from_slice(&salt[..copy_len]);
    *SESSION.lock() = Some(SessionKey {
        key: derive_key(password, &salt_arr),
        salt: salt_arr,
    });
}

pub fn clear_session() {
    *SESSION.lock() = None;
}

pub fn has_session() -> bool {
    SESSION.lock().is_some()
}

/// Read `path` into a Vec that already holds `HEADER_LEN` reserved bytes up front
/// (and room for the GCM tag at the end), so encryption can happen in place
/// without a second full-size buffer.
fn read_with_header(path: &Path) -> Result<Vec<u8>, String> {
    let mut f = fs::File::open(path).map_err(|e| e.to_string())?;
    let len = f.metadata().map(|m| m.len() as usize).unwrap_or(0);
    let mut buf = Vec::with_capacity(HEADER_LEN + len + TAG_LEN);
    buf.resize(HEADER_LEN, 0);
    f.read_to_end(&mut buf).map_err(|e| e.to_string())?;
    Ok(buf)
}

/// `buf` = `[HEADER_LEN reserved][plaintext]`. Fills in salt + nonce, encrypts the
/// plaintext in place and appends the tag. Result: `[salt][nonce][ciphertext][tag]`.
fn encrypt_in_place(key: &[u8; 32], salt: &[u8; SALT_LEN], buf: &mut Vec<u8>) -> Result<(), String> {
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
    let nonce = random_nonce();
    buf[..SALT_LEN].copy_from_slice(salt);
    buf[SALT_LEN..HEADER_LEN].copy_from_slice(&nonce);
    let tag = cipher
        .encrypt_in_place_detached(Nonce::from_slice(&nonce), b"", &mut buf[HEADER_LEN..])
        .map_err(|e| e.to_string())?;
    buf.extend_from_slice(&tag);
    Ok(())
}

/// Decrypts `enc` (`[salt][nonce][ciphertext][tag]`) in place and returns the range of
/// the plaintext within it. Also returns the salt from the header.
fn decrypt_in_place(
    password: &str,
    enc: &mut [u8],
) -> Result<(std::ops::Range<usize>, [u8; SALT_LEN]), String> {
    if enc.len() < HEADER_LEN + TAG_LEN {
        return Err("vault is corrupt (truncated)".into());
    }
    let mut salt = [0u8; SALT_LEN];
    salt.copy_from_slice(&enc[..SALT_LEN]);
    let range = decrypt_with_key(&derive_key(password, &salt), enc)?;
    Ok((range, salt))
}

fn decrypt_with_key(key: &[u8; 32], enc: &mut [u8]) -> Result<std::ops::Range<usize>, String> {
    if enc.len() < HEADER_LEN + TAG_LEN {
        return Err("vault is corrupt (truncated)".into());
    }
    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(&enc[SALT_LEN..HEADER_LEN]);
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
    let tag_start = enc.len() - TAG_LEN;
    let (body, tag) = enc.split_at_mut(tag_start);
    let tag = Tag::clone_from_slice(tag);
    cipher
        .decrypt_in_place_detached(
            Nonce::from_slice(&nonce),
            b"",
            &mut body[HEADER_LEN..],
            &tag,
        )
        .map_err(|_| "incorrect password or corrupt vault".to_string())?;
    Ok(HEADER_LEN..tag_start)
}

/// Encrypt `snipclip.db` into `snipclip.db.enc`.
/// When `wipe_plain` is false (in-session lock), leave the open DB alone.
pub fn encrypt_vault(
    db_path: &Path,
    password: &str,
    salt: &[u8],
    wipe_plain: bool,
) -> Result<PathBuf, String> {
    if !db_path.exists() {
        return Err("vault database file not found".into());
    }
    let mut salt_arr = [0u8; SALT_LEN];
    let copy_len = salt.len().min(SALT_LEN);
    salt_arr[..copy_len].copy_from_slice(&salt[..copy_len]);
    let key = derive_key(password, &salt_arr);
    let mut buf = read_with_header(db_path)?;
    encrypt_in_place(&key, &salt_arr, &mut buf)?;
    let enc_path = enc_db_path(db_path);
    write_atomic(&enc_path, &buf)?;
    remember_session(password, &salt_arr);

    if wipe_plain {
        wipe_plain_db(db_path);
    }
    Ok(enc_path)
}

/// Encrypt using the in-memory session key (for app exit).
pub fn encrypt_vault_with_session(db_path: &Path, wipe_plain: bool) -> Result<(), String> {
    let session = SESSION
        .lock()
        .as_ref()
        .map(|s| (s.key, s.salt))
        .ok_or_else(|| "no vault session key — password was not set this run".to_string())?;
    if !db_path.exists() {
        return Ok(());
    }
    let mut buf = read_with_header(db_path)?;
    encrypt_in_place(&session.0, &session.1, &mut buf)?;
    let enc_path = enc_db_path(db_path);
    write_atomic(&enc_path, &buf)?;
    if wipe_plain {
        wipe_plain_db(db_path);
    }
    Ok(())
}

/// Write via a temp file + rename so a crash mid-write never corrupts the only copy.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    // Flushed before the rename: callers delete the original next.
    let written = fs::File::create(&tmp).and_then(|mut f| {
        f.write_all(bytes)?;
        f.sync_all()
    });
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        e.to_string()
    })
}

fn wipe_plain_db(db_path: &Path) {
    let _ = fs::remove_file(db_path);
    let _ = fs::remove_file(sidecar(db_path, "-wal"));
    let _ = fs::remove_file(sidecar(db_path, "-shm"));
}

/// Decrypt `snipclip.db.enc` → `snipclip.db`. Salt is read from the file header.
pub fn decrypt_vault(enc_path: &Path, password: &str) -> Result<PathBuf, String> {
    if !enc_path.exists() {
        return Err("encrypted vault file not found".into());
    }
    let mut enc = fs::read(enc_path).map_err(|e| e.to_string())?;
    let (range, salt) = decrypt_in_place(password, &mut enc)?;
    let db_path = plain_db_path(enc_path);
    write_atomic(&db_path, &enc[range])?;
    drop(enc);
    let _ = fs::remove_file(sidecar(&db_path, "-wal"));
    let _ = fs::remove_file(sidecar(&db_path, "-shm"));
    let _ = fs::remove_file(enc_path);
    remember_session(password, &salt);
    Ok(db_path)
}

/// Key material for writing an encrypted backup.
#[derive(Clone, Copy)]
pub struct VaultKey {
    pub key: [u8; 32],
    pub salt: [u8; SALT_LEN],
}

/// Decrypt `enc_path` into `dest`, leaving the source and the session key untouched.
pub fn decrypt_to(enc_path: &Path, password: &str, dest: &Path) -> Result<(), String> {
    let mut enc = fs::read(enc_path).map_err(|e| e.to_string())?;
    let (range, _) = decrypt_in_place(password, &mut enc)?;
    write_atomic(dest, &enc[range])
}

/// Encrypt `src` into `dest`, then read it back and compare before reporting success.
pub fn encrypt_file(src: &Path, key: &VaultKey, dest: &Path) -> Result<(), String> {
    let mut buf = read_with_header(src)?;
    encrypt_in_place(&key.key, &key.salt, &mut buf)?;
    write_atomic(dest, &buf)?;
    drop(buf);
    let mut written = fs::read(dest).map_err(|e| e.to_string())?;
    let range = decrypt_with_key(&key.key, &mut written)?;
    if written[range] != fs::read(src).map_err(|e| e.to_string())?[..] {
        return Err("the encrypted copy does not match the original".into());
    }
    Ok(())
}

/// True when only the encrypted vault exists (plain DB wiped).
pub fn is_vault_locked(app_data: &Path) -> bool {
    let enc = app_data.join("snipclip.db.enc");
    let db = app_data.join("snipclip.db");
    enc.exists() && !db.exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pre-optimisation encrypt path, kept verbatim as a format reference.
    fn legacy_encrypt_bytes(
        key: &[u8; 32],
        salt: &[u8; SALT_LEN],
        plain: &[u8],
    ) -> Result<Vec<u8>, String> {
        use aes_gcm::aead::Aead;
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
        let nonce = random_nonce();
        let ciphertext = cipher
            .encrypt(Nonce::from_slice(&nonce), plain)
            .map_err(|e| e.to_string())?;
        let mut out = Vec::with_capacity(HEADER_LEN + ciphertext.len());
        out.extend_from_slice(salt);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    /// The pre-optimisation decrypt path.
    fn legacy_decrypt_bytes(password: &str, enc: &[u8]) -> Result<Vec<u8>, String> {
        use aes_gcm::aead::Aead;
        if enc.len() < HEADER_LEN {
            return Err("vault is corrupt (truncated)".into());
        }
        let salt = &enc[..SALT_LEN];
        let nonce = &enc[SALT_LEN..HEADER_LEN];
        let key = derive_key(password, salt);
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key));
        cipher
            .decrypt(Nonce::from_slice(nonce), &enc[HEADER_LEN..])
            .map_err(|_| "incorrect password or corrupt vault".to_string())
    }

    fn sample(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i.wrapping_mul(31) % 251) as u8).collect()
    }

    fn test_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("snipclip_vault_{}_{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn new_encrypt_is_readable_by_legacy_decrypt() {
        let salt = generate_salt();
        let key = derive_key("hunter2", &salt);
        let plain = sample(100_003);
        let mut buf = vec![0u8; HEADER_LEN];
        buf.extend_from_slice(&plain);
        encrypt_in_place(&key, &salt, &mut buf).unwrap();
        assert_eq!(buf.len(), HEADER_LEN + plain.len() + TAG_LEN);
        assert_eq!(&buf[..SALT_LEN], &salt);
        assert_eq!(legacy_decrypt_bytes("hunter2", &buf).unwrap(), plain);
        assert!(legacy_decrypt_bytes("wrong", &buf).is_err());
    }

    #[test]
    fn new_decrypt_reads_legacy_encrypted_data() {
        let salt = generate_salt();
        let key = derive_key("pw", &salt);
        for len in [0usize, 1, 16, 4097] {
            let plain = sample(len);
            let mut enc = legacy_encrypt_bytes(&key, &salt, &plain).unwrap();
            let (range, got_salt) = decrypt_in_place("pw", &mut enc).unwrap();
            assert_eq!(got_salt, salt);
            assert_eq!(&enc[range], &plain[..]);
        }
        let mut bad = legacy_encrypt_bytes(&key, &salt, &sample(64)).unwrap();
        assert!(decrypt_in_place("nope", &mut bad).is_err());
        let mut short = vec![0u8; HEADER_LEN + TAG_LEN - 1];
        assert!(decrypt_in_place("pw", &mut short).is_err());
    }

    #[test]
    fn file_round_trip_with_new_code_and_legacy_file_decrypts() {
        let dir = test_dir("roundtrip");
        let db = dir.join("snipclip.db");
        let plain = sample(300_001);
        fs::write(&db, &plain).unwrap();
        let salt = generate_salt();

        // new encrypt -> new decrypt
        let enc_path = encrypt_vault(&db, "secret", &salt, true).unwrap();
        assert!(!db.exists());
        let out = decrypt_vault(&enc_path, "secret").unwrap();
        assert_eq!(fs::read(&out).unwrap(), plain);
        assert!(!enc_path.exists());

        // file written by the legacy function -> new decrypt
        let key = derive_key("secret", &salt);
        let legacy = legacy_encrypt_bytes(&key, &salt, &plain).unwrap();
        fs::write(&enc_path, &legacy).unwrap();
        let _ = fs::remove_file(&db);
        let out = decrypt_vault(&enc_path, "secret").unwrap();
        assert_eq!(fs::read(&out).unwrap(), plain);

        // wrong password leaves the encrypted file in place
        fs::write(&enc_path, &legacy).unwrap();
        let _ = fs::remove_file(&db);
        assert!(decrypt_vault(&enc_path, "bad").is_err());
        assert!(enc_path.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
