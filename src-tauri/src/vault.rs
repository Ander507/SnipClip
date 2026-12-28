//! Encryption for a password-protected library.
//!
//! The library file itself is encrypted page by page (ChaCha20-Poly1305, SQLite3 Multiple
//! Ciphers), and so is its write-ahead log, so no readable copy exists on disk even while SnipClip
//! runs or after a crash. The key is Argon2id(password, salt). The salt is the first 16 bytes of
//! the file; neither the password nor the key is stored anywhere.
//!
//! Up to v1.8.1 the whole file was encrypted to `snipclip.db.enc` on exit instead
//! (`[salt 16][nonce 12][ciphertext][tag 16]`, AES-256-GCM). Those files can still be read.

use crate::password::WRONG_PASSWORD;
use aes_gcm::{
    aead::{AeadInPlace, KeyInit, OsRng},
    Aes256Gcm, Key, Nonce, Tag,
};
use argon2::{Algorithm, Argon2, Params, Version};
use rand::RngCore;
use rusqlite::{serialize::OwnedData, Connection, DatabaseName};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

pub const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const HEADER_LEN: usize = SALT_LEN + NONCE_LEN;
const TAG_LEN: usize = 16;

#[derive(Clone, Copy)]
pub struct VaultKey {
    pub key: [u8; 32],
    pub salt: [u8; SALT_LEN],
}

impl VaultKey {
    /// A key for `password` with a fresh random salt.
    pub fn new(password: &str) -> Self {
        let mut salt = [0u8; SALT_LEN];
        OsRng.fill_bytes(&mut salt);
        Self { key: hash_password(password, &salt), salt }
    }

    /// The key `password` gives for an existing encrypted library.
    pub fn for_file(path: &Path, password: &str) -> Result<Self, String> {
        let mut salt = [0u8; SALT_LEN];
        File::open(path)
            .and_then(|mut f| f.read_exact(&mut salt))
            .map_err(|e| format!("The file could not be read: {e}"))?;
        Ok(Self { key: hash_password(password, &salt), salt })
    }
}

pub fn hash_password(password: &str, salt: &[u8]) -> [u8; 32] {
    let params = Params::new(32_768, 2, 1, None).expect("valid argon2 parameters");
    let mut hash = [0u8; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut hash)
        .expect("argon2 hash failed");
    hash
}

#[derive(Debug, PartialEq)]
pub enum FileKind {
    /// No file, or an empty one.
    Missing,
    Plain,
    Encrypted,
    /// Damaged, a v1.8.1 `.enc` file, or not a library at all.
    Other,
}

pub fn file_kind(path: &Path) -> std::io::Result<FileKind> {
    let mut head = [0u8; 24];
    let mut f = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(FileKind::Missing),
        Err(e) => return Err(e),
    };
    if f.metadata()?.len() == 0 {
        return Ok(FileKind::Missing);
    }
    Ok(if f.read_exact(&mut head).is_err() {
        FileKind::Other
    } else if &head[..16] == b"SQLite format 3\0" {
        FileKind::Plain
    } else if head[21..24] == [64, 32, 32] {
        // The salt replaces the name, but SQLite's fixed payload fractions stay readable.
        FileKind::Encrypted
    } else {
        FileKind::Other
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Must run before anything else on a connection to an encrypted library.
pub fn apply_key(conn: &Connection, key: &VaultKey) -> rusqlite::Result<()> {
    conn.execute_batch(&format!(
        "PRAGMA cipher = 'chacha20'; PRAGMA key = 'raw:hex:{}';",
        hex(&key.key)
    ))
}

/// Write everything in `conn` to a new file. With a key, the file is encrypted from its first
/// byte. Without one it gets the same protection as `conn` itself.
pub fn copy_into(conn: &Connection, dest: &Path, key: Option<&VaultKey>) -> Result<(), String> {
    let path = dest.to_string_lossy();
    let target = match key {
        None => path.into_owned(),
        Some(k) => {
            let escaped: String = path
                .bytes()
                .map(|b| match b {
                    b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'.' | b'_' | b'-' | b':' => {
                        char::from(b).to_string()
                    }
                    _ => format!("%{b:02X}"),
                })
                .collect();
            format!("file:{escaped}?cipher=chacha20&key=raw:hex:{}{}", hex(&k.key), hex(&k.salt))
        }
    };
    conn.execute("VACUUM INTO ?1", [target])
        // The error text can quote the target, which holds the key.
        .map_err(|e| match e.sqlite_error() {
            Some(e) => format!("Could not write the library: {e}"),
            None => "Could not write the library".to_string(),
        })?;
    fs::OpenOptions::new()
        .write(true)
        .open(dest)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())
}

/// Open a v1.8.1 `.enc` file in memory, without writing its contents to disk.
pub fn open_legacy(path: &Path, password: &str) -> Result<Connection, String> {
    let mut bytes = fs::read(path).map_err(|e| format!("The file could not be read: {e}"))?;
    if bytes.len() < HEADER_LEN + TAG_LEN {
        return Err("This file is not a SnipClip backup.".into());
    }
    let key = hash_password(password, &bytes[..SALT_LEN]);
    let tag = Tag::clone_from_slice(&bytes.split_off(bytes.len() - TAG_LEN));
    let (head, body) = bytes.split_at_mut(HEADER_LEN);
    Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key))
        .decrypt_in_place_detached(Nonce::from_slice(&head[SALT_LEN..]), b"", body, &tag)
        .map_err(|_| WRONG_PASSWORD.to_string())?;
    // An in-memory database can't use a WAL, so clear the header's "uses WAL" version bytes.
    if body.len() > 20 {
        body[18..20].copy_from_slice(&[1, 1]);
    }
    // SAFETY: the buffer comes from sqlite3_malloc64, holds exactly `body.len()` initialised
    // bytes, and `OwnedData` takes over freeing it.
    let data = unsafe {
        let ptr = NonNull::new(rusqlite::ffi::sqlite3_malloc64(body.len() as u64).cast::<u8>())
            .ok_or("Not enough memory to open the library")?;
        std::ptr::copy_nonoverlapping(body.as_ptr(), ptr.as_ptr(), body.len());
        OwnedData::from_raw_nonnull(ptr, body.len())
    };
    let mut conn = Connection::open_in_memory().map_err(|e| e.to_string())?;
    conn.deserialize(DatabaseName::Main, data, true)
        .map_err(|e| e.to_string())?;
    Ok(conn)
}

/// `snipclip.db` + `-wal` → `snipclip.db-wal`
pub fn sidecar(db_path: &Path, suffix: &str) -> PathBuf {
    let mut name = db_path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Write via a temp file + rename so a crash mid-write never corrupts the only copy.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let tmp = sidecar(path, ".tmp");
    // Flushed before the rename, so a power loss can't leave an empty file under the final name.
    let written = File::create(&tmp).and_then(|mut f| {
        f.write_all(bytes)?;
        f.sync_all()
    });
    written.and_then(|()| fs::rename(&tmp, path)).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        e.to_string()
    })
}
