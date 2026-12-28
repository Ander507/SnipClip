//! Setting, changing and removing the vault password, and unlocking with it.

use crate::backup::{check, dated_dir, move_files, remove_with_sidecars, Problem, BACKUPS, ENCRYPTED, PLAIN};
use crate::db::{self, Database};
use crate::vault::{self, FileKind, VaultKey};
use rusqlite::Connection;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const WRONG_PASSWORD: &str = "Wrong password. Try again.";
pub const LOCKED: &str = "Unlock your library first.";

/// The rewritten library, before it takes over the real name.
pub const NEW: &str = "snipclip.db.new";
/// The library it replaces, deleted once the new one is open.
pub const OLD: &str = "snipclip.db.old";

/// Set or change the password, or remove it with `None`. The library is rewritten to a new file
/// that is checked against the old one before it takes its place.
pub fn set_password(app_data: &Path, db: &Database, password: Option<&str>) -> Result<(), String> {
    if db.is_locked() {
        return Err(LOCKED.into());
    }
    let (live, new, old) = (app_data.join(PLAIN), app_data.join(NEW), app_data.join(OLD));
    let new_key = password.map(VaultKey::new);
    db.exclusive(|conn, key| {
        if new_key.is_none() && key.is_none() {
            // Nothing is encrypted; only forget the password v1.8.1 stored.
            return db::forget_legacy_password(conn);
        }
        remove_with_sidecars(&new);
        let written = write_copy(conn, key.as_ref(), &new, new_key.as_ref());
        if let Err(e) = written {
            remove_with_sidecars(&new);
            return Err(e);
        }

        remove_with_sidecars(&old);
        *conn = Connection::open_in_memory().map_err(|e| e.to_string())?;
        let swapped = swap(&live, &new, &old, new_key.as_ref());
        match swapped {
            Ok(opened) => {
                *conn = opened;
                *key = new_key;
                Ok(())
            }
            Err(e) => {
                *conn = Database::connect(&live, key.as_ref())?;
                remove_with_sidecars(&new);
                Err(format!("The password was not changed. {e}"))
            }
        }
    })?;
    clean_up(app_data);
    if old.exists() {
        return Err("Your password is set, but another program is holding the old copy of your \
                    library open. Restart SnipClip to delete it."
            .into());
    }
    Ok(())
}

/// Unlock with `password`, converting a v1.8.1 `.enc` library on the way.
pub fn unlock(app_data: &Path, db: &Database, password: &str) -> Result<(), String> {
    if !db.is_locked() {
        return Err("The library is not locked.".into());
    }
    let (live, new) = (app_data.join(PLAIN), app_data.join(NEW));
    let key = if vault::file_kind(&live).map_err(|e| e.to_string())? == FileKind::Encrypted {
        VaultKey::for_file(&live, password)?
    } else {
        let source = vault::open_legacy(&app_data.join(ENCRYPTED), password)?;
        let key = VaultKey::new(password);
        remove_with_sidecars(&new);
        write_copy(&source, None, &new, Some(&key))?;
        fs::rename(&new, &live).map_err(|e| e.to_string())?;
        key
    };
    let conn = Database::connect(&live, Some(&key))?;
    db.unlock_with(conn, key)?;
    clean_up(app_data);
    Ok(())
}

/// The backups folder, if it holds copies of the library that anyone can read.
pub fn readable_backups(app_data: &Path) -> Option<PathBuf> {
    fn any_plain(dir: &Path) -> bool {
        fs::read_dir(dir).into_iter().flatten().flatten().any(|e| {
            let path = e.path();
            if path.is_dir() {
                any_plain(&path)
            } else {
                matches!(vault::file_kind(&path), Ok(FileKind::Plain))
            }
        })
    }
    let backups = app_data.join(BACKUPS);
    any_plain(&backups).then_some(backups)
}

/// Copy `source` to `dest` under `new_key`, and make sure nothing went missing.
fn write_copy(
    source: &Connection,
    source_key: Option<&VaultKey>,
    dest: &Path,
    new_key: Option<&VaultKey>,
) -> Result<(), String> {
    vault::copy_into(source, dest, new_key)?;
    let copy = Connection::open(dest).map_err(|e| e.to_string())?;
    match (new_key, source_key) {
        (Some(key), _) => vault::apply_key(&copy, key).map_err(|e| e.to_string())?,
        (None, Some(key)) => {
            vault::apply_key(&copy, key)
                .and_then(|()| copy.execute_batch("PRAGMA rekey = '';"))
                .map_err(|e| e.to_string())?;
        }
        (None, None) => {}
    }
    db::forget_legacy_password(&copy)?;
    check(&copy).map_err(Problem::message)?;
    if contents(source)? != contents(&copy)? {
        return Err("The new copy of the library is incomplete. Nothing was changed.".into());
    }
    copy.close().map_err(|(_, e)| e.to_string())
}

/// Clip count, ids and total size: enough to notice anything missing from a copy.
fn contents(conn: &Connection) -> Result<(i64, i64, i64), String> {
    conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(id), 0), COALESCE(SUM(LENGTH(CAST(content AS BLOB))), 0) FROM items",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .map_err(|e| e.to_string())
}

/// Put `new` in the place of `live`. On failure `live` is back where it was.
fn swap(live: &Path, new: &Path, old: &Path, key: Option<&VaultKey>) -> Result<Connection, String> {
    if vault::sidecar(live, "-wal").exists() {
        return Err("The library is in use, for example by a backup. Try again in a moment.".into());
    }
    fs::rename(live, old).map_err(|e| e.to_string())?;
    let opened = fs::rename(new, live)
        .map_err(|e| e.to_string())
        .and_then(|()| Database::connect(live, key));
    if opened.is_err() {
        if live.exists() {
            remove_with_sidecars(new);
            let _ = fs::rename(live, new);
        }
        fs::rename(old, live).map_err(|e| e.to_string())?;
    }
    opened
}

/// Set a leftover v1.8.1 `.enc` file aside: it still opens with the previous password.
fn clean_up(app_data: &Path) {
    remove_replaced(app_data);
    if app_data.join(ENCRYPTED).exists() {
        let dir = dated_dir(app_data, "old-encrypted-copy");
        if let Err(e) = move_files(&[ENCRYPTED], app_data, &dir) {
            eprintln!("old encrypted copy left in place: {e}");
        }
    }
}

/// Drop the copy a password change replaced. Only call once the library itself has opened.
pub fn remove_replaced(app_data: &Path) {
    remove_with_sidecars(&app_data.join(NEW));
    let old = app_data.join(OLD);
    for _ in 0..10 {
        remove_with_sidecars(&old);
        if !old.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100)); // a virus scanner may have it open
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::backup::tests::{backup_dir, clips, TestDir};
    use crate::backup::{export_library, open_library, OpenedLibrary};

    const SECRET: &str = "findme-secret-clip";

    /// Every file under `dir` that contains `SECRET` in readable form.
    fn leaks(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        for e in fs::read_dir(dir).unwrap().map(Result::unwrap) {
            if e.path().is_dir() {
                out.extend(leaks(&e.path()));
            } else if let Ok(bytes) = fs::read(e.path()) {
                if bytes.windows(SECRET.len()).any(|w| w == SECRET.as_bytes()) {
                    out.push(e.path().display().to_string());
                }
            }
        }
        out
    }

    fn open_locked(app: &TestDir) -> OpenedLibrary {
        let opened = open_library(&app.0).unwrap();
        assert!(opened.locked, "library should ask for its password");
        opened
    }

    /// The v1.8.1 `snipclip.db.enc` layout: `[salt][nonce][AES-256-GCM of the whole file]`.
    fn legacy_encrypt(plain: &[u8], password: &str) -> Vec<u8> {
        use aes_gcm::{aead::{Aead, KeyInit}, Aes256Gcm, Key, Nonce};
        let (salt, nonce) = ([5u8; 16], [9u8; 12]);
        let key = crate::vault::hash_password(password, &salt);
        let body = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key))
            .encrypt(Nonce::from_slice(&nonce), plain)
            .unwrap();
        [&salt[..], &nonce[..], &body[..]].concat()
    }

    pub(crate) fn store_legacy_hash(path: &Path, password: &str) {
        let salt = [3u8; 16];
        let conn = Connection::open(path).unwrap();
        for (name, bytes) in [
            ("vault_password_hash", crate::vault::hash_password(password, &salt).to_vec()),
            ("vault_password_salt", salt.to_vec()),
        ] {
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
                [name, &serde_json::to_string(&bytes).unwrap()],
            )
            .unwrap();
        }
    }

    fn legacy_rows(db: &Database) -> bool {
        db.has_legacy_password().unwrap()
    }

    #[test]
    fn a_password_leaves_nothing_readable_even_while_running() {
        let app = TestDir::new("pw-leak");
        let db = app.library(&[SECRET]);
        assert!(!leaks(&app.0).is_empty(), "the check itself must be able to find a leak");
        set_password(&app.0, &db, Some("pw")).unwrap();
        db.insert("text", &format!("{SECRET} two"), "two").unwrap();
        assert_eq!(clips(&db).len(), 2);
        assert_eq!(leaks(&app.0), Vec::<String>::new());
        drop(db);
        assert_eq!(leaks(&app.0), Vec::<String>::new());
    }

    #[test]
    fn a_protected_library_needs_the_right_password() {
        let app = TestDir::new("pw-unlock");
        let db = app.library(&["one", "two"]);
        set_password(&app.0, &db, Some("correct")).unwrap();
        drop(db);
        let opened = open_locked(&app);
        assert!(opened.notice.is_none());
        assert_eq!(unlock(&app.0, &opened.db, "wrong").unwrap_err(), WRONG_PASSWORD);
        assert!(opened.db.is_locked());
        unlock(&app.0, &opened.db, "correct").unwrap();
        assert!(!opened.db.is_locked());
        assert_eq!(clips(&opened.db), ["one", "two"]);
    }

    #[test]
    fn a_crash_leaves_the_library_locked_and_complete() {
        let app = TestDir::new("pw-crash");
        let db = app.library(&[SECRET]);
        set_password(&app.0, &db, Some("pw")).unwrap();
        db.insert("text", "just before the crash", "x").unwrap();
        let after = TestDir::new("pw-crash-after");
        for f in ["snipclip.db", "snipclip.db-wal"] {
            fs::copy(app.0.join(f), after.0.join(f)).unwrap();
        }
        assert_eq!(leaks(&after.0), Vec::<String>::new());
        let opened = open_locked(&after);
        unlock(&after.0, &opened.db, "pw").unwrap();
        assert_eq!(clips(&opened.db), [SECRET, "just before the crash"]);
    }

    #[test]
    fn changing_the_password_replaces_the_old_one() {
        let app = TestDir::new("pw-change");
        let db = app.library(&["one"]);
        set_password(&app.0, &db, Some("old")).unwrap();
        set_password(&app.0, &db, Some("new")).unwrap();
        drop(db);
        let opened = open_locked(&app);
        assert!(unlock(&app.0, &opened.db, "old").is_err());
        unlock(&app.0, &opened.db, "new").unwrap();
        assert_eq!(clips(&opened.db), ["one"]);
    }

    #[test]
    fn removing_the_password_opens_without_asking() {
        let app = TestDir::new("pw-remove");
        let db = app.library(&["one"]);
        set_password(&app.0, &db, Some("pw")).unwrap();
        set_password(&app.0, &db, None).unwrap();
        db.insert("text", "two", "two").unwrap();
        drop(db);
        let opened = open_library(&app.0).unwrap();
        assert!(!opened.locked);
        assert_eq!(clips(&opened.db), ["one", "two"]);
    }

    #[test]
    fn a_locked_library_accepts_no_clips_or_settings() {
        let app = TestDir::new("pw-locked");
        let db = app.library(&["one"]);
        set_password(&app.0, &db, Some("pw")).unwrap();
        drop(db);
        let opened = open_locked(&app);
        assert_eq!(opened.db.insert("text", SECRET, "x").unwrap_err(), LOCKED);
        let settings = opened.db.get_settings().unwrap();
        assert_eq!(opened.db.save_settings(&settings).unwrap_err(), LOCKED);
        assert!(set_password(&app.0, &opened.db, Some("other")).is_err());
        assert!(!app.0.join("snipclip.unlocking.db").exists());
    }

    #[test]
    fn an_old_encrypted_library_is_converted_when_unlocked() {
        let app = TestDir::new("pw-legacy-enc");
        drop(app.library(&[SECRET]));
        store_legacy_hash(&app.live(), "pw");
        let plain = fs::read(app.live()).unwrap();
        fs::write(app.0.join("snipclip.db.enc"), legacy_encrypt(&plain, "pw")).unwrap();
        fs::remove_file(app.live()).unwrap();

        let opened = open_locked(&app);
        assert_eq!(unlock(&app.0, &opened.db, "wrong").unwrap_err(), WRONG_PASSWORD);
        assert!(app.0.join("snipclip.db.enc").exists());
        unlock(&app.0, &opened.db, "pw").unwrap();
        assert_eq!(clips(&opened.db), [SECRET]);
        assert!(!legacy_rows(&opened.db));
        assert_eq!(leaks(&app.0), Vec::<String>::new());
        assert!(backup_dir(&app, "old-encrypted-copy-").join("snipclip.db.enc").exists());

        drop(opened.db);
        let again = open_locked(&app);
        unlock(&app.0, &again.db, "pw").unwrap();
        assert_eq!(clips(&again.db), [SECRET]);
    }

    #[test]
    fn an_old_password_that_never_locked_is_reported_until_it_is_set_again() {
        let app = TestDir::new("pw-legacy-plain");
        drop(app.library(&[SECRET]));
        store_legacy_hash(&app.live(), "pw");
        fs::write(app.0.join("snipclip.db.enc"), b"stale copy from an earlier exit").unwrap();

        let opened = open_library(&app.0).unwrap();
        assert!(!opened.locked, "nobody is locked out by a password they typed once");
        assert_eq!(opened.notice.unwrap().kind, "password-inactive");
        assert!(legacy_rows(&opened.db));
        set_password(&app.0, &opened.db, Some("pw2")).unwrap();
        assert!(!legacy_rows(&opened.db));
        assert_eq!(leaks(&app.0), Vec::<String>::new());
        drop(opened.db);
        let again = open_locked(&app);
        assert!(again.notice.is_none());
        unlock(&app.0, &again.db, "pw2").unwrap();
        assert_eq!(clips(&again.db), [SECRET]);
    }

    #[test]
    fn older_readable_copies_are_reported() {
        let app = TestDir::new("pw-old-copies");
        let db = app.library(&["one"]);
        let dir = app.0.join("backups").join("before-restore-1");
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(readable_backups(&app.0), None);
        db.exclusive(|c, _| crate::vault::copy_into(c, &dir.join("a.db"), Some(&VaultKey::new("x"))))
            .unwrap();
        assert_eq!(readable_backups(&app.0), None, "encrypted copies are fine");
        fs::copy(app.live(), dir.join("snipclip.db")).unwrap();
        assert_eq!(readable_backups(&app.0), Some(app.0.join("backups")));
    }

    #[test]
    fn an_old_password_can_be_dismissed() {
        let app = TestDir::new("pw-legacy-dismiss");
        drop(app.library(&["one"]));
        store_legacy_hash(&app.live(), "pw");
        let opened = open_library(&app.0).unwrap();
        set_password(&app.0, &opened.db, None).unwrap();
        drop(opened.db);
        let again = open_library(&app.0).unwrap();
        assert!(!again.locked && again.notice.is_none());
        assert_eq!(clips(&again.db), ["one"]);
    }

    #[test]
    fn power_loss_while_setting_a_password_loses_nothing() {
        // After the old library moved aside, before the new one took its place.
        let app = TestDir::new("pw-swap");
        drop(app.library(&["one"]));
        fs::rename(app.live(), app.0.join("snipclip.db.old")).unwrap();
        fs::write(app.0.join("snipclip.db.new"), b"half written").unwrap();
        let opened = open_library(&app.0).unwrap();
        assert_eq!(clips(&opened.db), ["one"]);
        drop(opened.db);

        // After the new one took its place, before the readable one was deleted.
        let app = TestDir::new("pw-swap-late");
        let db = app.library(&[SECRET]);
        fs::copy(app.live(), app.0.join("snipclip.db.old")).unwrap();
        fs::write(app.0.join("snipclip.db.old"), SECRET).unwrap();
        set_password(&app.0, &db, Some("pw")).unwrap();
        fs::write(app.0.join("snipclip.db.old"), SECRET).unwrap();
        drop(db);
        let opened = open_locked(&app);
        unlock(&app.0, &opened.db, "pw").unwrap();
        assert_eq!(leaks(&app.0), Vec::<String>::new());
    }

    #[test]
    fn a_backup_of_a_protected_library_restores_with_its_password() {
        let src = TestDir::new("pw-export");
        let out = TestDir::new("pw-export-out");
        let db = src.library(&[SECRET]);
        set_password(&src.0, &db, Some("pw")).unwrap();
        let file = out.0.join("backup.db");
        assert!(export_library(&src.0, &db, &file).unwrap().encrypted);
        assert_eq!(leaks(&out.0), Vec::<String>::new());

        let app = TestDir::new("pw-import");
        drop(app.library(&["current"]));
        use crate::backup::{confirm_import, prepare_import};
        assert!(prepare_import(&app.0, &file, None).unwrap().needs_password);
        assert_eq!(prepare_import(&app.0, &file, Some("no")).unwrap_err(), WRONG_PASSWORD);
        assert_eq!(prepare_import(&app.0, &file, Some("pw")).unwrap().items, 1);
        confirm_import(&app.0).unwrap();
        let opened = open_locked(&app);
        assert_eq!(opened.notice.as_ref().unwrap().kind, "restored");
        unlock(&app.0, &opened.db, "pw").unwrap();
        assert_eq!(clips(&opened.db), [SECRET]);
    }

    #[test]
    fn an_old_encrypted_backup_restores_without_a_readable_copy() {
        let src = TestDir::new("pw-old-backup");
        drop(src.library(&[SECRET]));
        let file = src.0.join("old.db.enc");
        fs::write(&file, legacy_encrypt(&fs::read(src.live()).unwrap(), "pw")).unwrap();
        let app = TestDir::new("pw-old-backup-app");
        drop(app.library(&["current"]));
        use crate::backup::{confirm_import, prepare_import};
        assert_eq!(prepare_import(&app.0, &file, Some("no")).unwrap_err(), WRONG_PASSWORD);
        assert_eq!(prepare_import(&app.0, &file, Some("pw")).unwrap().items, 1);
        assert_eq!(leaks(&app.0), Vec::<String>::new());
        confirm_import(&app.0).unwrap();
        let opened = open_locked(&app);
        unlock(&app.0, &opened.db, "pw").unwrap();
        assert_eq!(clips(&opened.db), [SECRET]);
    }
}
