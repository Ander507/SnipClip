//! Backup, restore and startup recovery for the clipboard library.

use crate::db::{self, Database};
use crate::password::{self, NEW, OLD};
use crate::vault::{self, FileKind, VaultKey};
use rusqlite::{Connection, ErrorCode, OpenFlags};
use serde::Serialize;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupSummary {
    pub items: i64,
    pub pinned: i64,
    pub encrypted: bool,
    /// The file is not a plain library, so a password is needed before it can be checked.
    pub needs_password: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupNotice {
    /// `restored`, `restore-failed`, `recovered` or `password-inactive`
    pub kind: String,
    pub message: String,
}

pub struct OpenedLibrary {
    pub db: Database,
    pub locked: bool,
    pub notice: Option<StartupNotice>,
}

/// Held for as long as the process owns the library; the OS releases it on a crash too.
pub struct LibraryLock(#[allow(dead_code)] File);

pub const PLAIN: &str = "snipclip.db";
/// Where v1.8.1 kept an encrypted library.
pub const ENCRYPTED: &str = "snipclip.db.enc";
/// Every file that makes up the current library.
const LIBRARY_FILES: [&str; 4] = [PLAIN, "snipclip.db-wal", "snipclip.db-shm", ENCRYPTED];
/// Same name as v1.8.1 used, so a restore staged there is still picked up (and now checked).
const STAGED: &str = "snipclip.db.import";
const PENDING: &str = "snipclip.db.import.pending";
const EXPORT_TMP: &str = "snipclip.db.export.tmp";
pub const BACKUPS: &str = "backups";
const IN_PROGRESS: &str = "restore-in-progress";

const DAMAGED: &str = "This backup is damaged and can't be restored. Your current library is unchanged.";
const PASSWORD_INACTIVE: &str = "Your vault password was not protecting your library: earlier \
    versions left a readable copy on your disk. Open Settings > Vault password to set it again, or \
    to remove it.";
const NOT_A_BACKUP: &str = "This file is not a SnipClip backup.";

pub enum Problem {
    Damaged,
    NotALibrary,
    Newer,
    /// Locked, no permission, disk error: says nothing about the file's contents.
    Unavailable(String),
}

impl Problem {
    pub fn message(self) -> String {
        match self {
            Problem::Damaged => DAMAGED.into(),
            Problem::NotALibrary => NOT_A_BACKUP.into(),
            Problem::Newer => db::NEWER_VERSION.into(),
            Problem::Unavailable(e) => format!("The file could not be read: {e}"),
        }
    }
}

impl From<rusqlite::Error> for Problem {
    fn from(e: rusqlite::Error) -> Self {
        match e.sqlite_error_code() {
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => Problem::Damaged,
            _ => Problem::Unavailable(e.to_string()),
        }
    }
}

fn open_existing(path: &Path, key: Option<&VaultKey>) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    if let Some(key) = key {
        vault::apply_key(&conn, key)?;
    }
    conn.busy_timeout(Duration::from_secs(5))?;
    Ok(conn)
}

/// Checks that `conn` is an undamaged library this version can read, and counts its clips.
pub fn check(conn: &Connection) -> Result<BackupSummary, Problem> {
    let result: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    if result != "ok" {
        return Err(Problem::Damaged);
    }
    if db::schema_version(conn)? > db::SCHEMA_VERSION {
        return Err(Problem::Newer);
    }
    let expected: i64 = conn.query_row(
        "SELECT (SELECT COUNT(*) FROM pragma_table_info('items') WHERE name IN
                    ('id', 'content_type', 'content', 'preview', 'is_pinned', 'created_at'))
              + (SELECT COUNT(*) FROM pragma_table_info('settings') WHERE name IN ('key', 'value'))",
        [],
        |r| r.get(0),
    )?;
    if expected != 8 {
        return Err(Problem::NotALibrary);
    }
    let (items, pinned) = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(is_pinned != 0), 0) FROM items",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(BackupSummary { items, pinned, ..Default::default() })
}

fn check_file(path: &Path, key: Option<&VaultKey>) -> Result<BackupSummary, Problem> {
    let conn = open_existing(path, key)?;
    let mut summary = check(&conn)?;
    summary.encrypted = key.is_some();
    // Fold a WAL copied along with the file back in, so the result is one self-contained file.
    conn.query_row("PRAGMA journal_mode = DELETE", [], |_| Ok(()))?;
    Ok(summary)
}

fn kind_of(path: &Path) -> Result<FileKind, String> {
    vault::file_kind(path).map_err(|e| format!("The file could not be read: {e}"))
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn remove_if_present(path: &Path) {
    let _ = fs::remove_file(path);
}

pub fn remove_with_sidecars(path: &Path) {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        remove_if_present(&vault::sidecar(path, suffix));
    }
}

/// Write the whole library to `dest` as one file, encrypted if the library has a password. `dest`
/// is only replaced once the new backup is complete and has been checked.
pub fn export_library(app_data: &Path, db: &Database, dest: &Path) -> Result<BackupSummary, String> {
    if db.is_locked() {
        return Err(password::LOCKED.into());
    }
    if dest.parent().is_some_and(|p| same_file(p, app_data)) {
        return Err("Choose a different folder: this one holds SnipClip's own data.".into());
    }
    let tmp = app_data.join(EXPORT_TMP);
    remove_with_sidecars(&tmp);
    let result = (|| {
        let key = {
            // A second connection reads a consistent snapshot without holding up the app.
            let own = db.key();
            let live = open_existing(&app_data.join(PLAIN), own.as_ref()).map_err(|e| e.to_string())?;
            // A v1.8.1 password didn't protect the library, but it can protect the backup.
            let legacy = db::legacy_vault_key(&live);
            vault::copy_into(&live, &tmp, legacy.as_ref())?;
            legacy.or(own)
        };
        let summary = check_file(&tmp, key.as_ref()).map_err(Problem::message)?;
        vault::write_atomic(dest, &fs::read(&tmp).map_err(|e| e.to_string())?)?;
        Ok(summary)
    })();
    remove_with_sidecars(&tmp);
    result
}

/// Copy a backup next to the library and check it. Nothing changes until `confirm_import`.
pub fn prepare_import(
    app_data: &Path,
    src: &Path,
    password: Option<&str>,
) -> Result<BackupSummary, String> {
    cancel_import(app_data);
    if LIBRARY_FILES.iter().any(|f| same_file(src, &app_data.join(f))) {
        return Err("This is the library you are using now. Choose a backup instead.".into());
    }
    let pending = app_data.join(PENDING);
    let result = (|| {
        let key = match (kind_of(src)?, password) {
            (FileKind::Missing, _) => return Err(NOT_A_BACKUP.into()),
            (FileKind::Plain, _) => {
                copy_with_wal(src, &pending)?;
                None
            }
            (_, None) => {
                return Ok(BackupSummary { needs_password: true, encrypted: true, ..Default::default() })
            }
            (FileKind::Encrypted, Some(password)) => {
                copy_with_wal(src, &pending)?;
                let key = VaultKey::for_file(src, password)?;
                let conn = open_existing(&pending, Some(&key)).map_err(|e| e.to_string())?;
                if let Err(e) = db::schema_version(&conn) {
                    return Err(match e.sqlite_error_code() {
                        Some(ErrorCode::NotADatabase) => password::WRONG_PASSWORD.into(),
                        _ => Problem::from(e).message(),
                    });
                }
                Some(key)
            }
            (FileKind::Other, Some(password)) => {
                let old = vault::open_legacy(src, password)?;
                let key = VaultKey::new(password);
                vault::copy_into(&old, &pending, Some(&key))?;
                let copy = open_existing(&pending, Some(&key)).map_err(|e| e.to_string())?;
                check(&copy).map_err(Problem::message)?;
                db::forget_legacy_password(&copy)?;
                Some(key)
            }
        };
        check_file(&pending, key.as_ref()).map_err(Problem::message)
    })();
    if result.is_err() {
        cancel_import(app_data);
    }
    result
}

/// A library copied by hand can have recent clips in a `-wal` file beside it.
fn copy_with_wal(src: &Path, dest: &Path) -> Result<(), String> {
    fs::copy(src, dest).map_err(|e| format!("Could not copy the backup: {e}"))?;
    let wal = vault::sidecar(src, "-wal");
    if wal.exists() {
        fs::copy(&wal, vault::sidecar(dest, "-wal"))
            .map_err(|e| format!("Could not copy the backup: {e}"))?;
    }
    Ok(())
}

/// Let the prepared restore replace the library on the next start.
pub fn confirm_import(app_data: &Path) -> Result<(), String> {
    let pending = app_data.join(PENDING);
    if !pending.exists() {
        return Err("There is no restore to confirm. Choose the backup again.".into());
    }
    fs::rename(pending, app_data.join(STAGED)).map_err(|e| e.to_string())
}

pub fn cancel_import(app_data: &Path) {
    remove_with_sidecars(&app_data.join(PENDING));
}

/// A new dated folder under `backups`; never one that already exists.
pub fn dated_dir(app_data: &Path, prefix: &str) -> PathBuf {
    let base = format!("{prefix}-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"));
    let backups = app_data.join(BACKUPS);
    let mut dir = backups.join(&base);
    let mut n = 2;
    while dir.exists() {
        dir = backups.join(format!("{base}-{n}"));
        n += 1;
    }
    dir
}

/// Move whichever of `files` exist. Never overwrites, and undoes itself on failure.
pub fn move_files(files: &[&str], from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| e.to_string())?;
    let mut moved: Vec<&str> = Vec::new();
    for f in files.iter().filter(|f| from.join(f).exists()) {
        let step = if to.join(f).exists() {
            Err(format!("{} already exists", to.join(f).display()))
        } else {
            fs::rename(from.join(f), to.join(f)).map_err(|e| e.to_string())
        };
        if let Err(e) = step {
            for m in moved {
                let _ = fs::rename(to.join(m), from.join(m));
            }
            return Err(e);
        }
        moved.push(f);
    }
    Ok(())
}

fn notice(kind: &str, message: String) -> Option<StartupNotice> {
    Some(StartupNotice { kind: kind.into(), message })
}

fn restore_failed(why: &str) -> Option<StartupNotice> {
    notice("restore-failed", format!("The backup was not restored. Your library is unchanged. {why}"))
}

/// Encrypt a library whose v1.8.1 password never protected it. Others are left alone.
fn seal(library: &Path) -> Result<(), String> {
    if kind_of(library)? != FileKind::Plain {
        return Ok(());
    }
    let sealed = vault::sidecar(library, ".sealed");
    remove_with_sidecars(&sealed);
    {
        let conn = open_existing(library, None).map_err(|e| e.to_string())?;
        let Some(key) = db::legacy_vault_key(&conn) else {
            return Ok(());
        };
        let before = check(&conn).map_err(Problem::message)?;
        vault::copy_into(&conn, &sealed, Some(&key))?;
        let after = check_file(&sealed, Some(&key)).map_err(Problem::message)?;
        if (before.items, before.pinned) != (after.items, after.pinned) {
            return Err("the encrypted copy is incomplete".into());
        }
    }
    remove_with_sidecars(library);
    fs::rename(&sealed, library).map_err(|e| e.to_string())
}

/// Name the replaced library's folder and, if it had a password, leave only an encrypted copy.
fn finish_restore(app_data: &Path) -> Option<StartupNotice> {
    let progress = app_data.join(BACKUPS).join(IN_PROGRESS);
    if let Err(e) = seal(&progress.join(PLAIN)) {
        eprintln!("replaced library kept unencrypted: {e}");
    }
    let kept = dated_dir(app_data, "before-restore");
    let kept = if fs::rename(&progress, &kept).is_ok() { kept } else { progress };
    notice(
        "restored",
        format!("Backup restored. Your previous library is kept in {}", kept.display()),
    )
}

/// Swap in a confirmed restore. The current library is moved aside first and moved back if the
/// restored one does not open.
fn apply_restore(app_data: &Path) -> Option<StartupNotice> {
    let progress = app_data.join(BACKUPS).join(IN_PROGRESS);
    let (staged, target) = (app_data.join(STAGED), app_data.join(PLAIN));
    if !staged.exists() {
        if !progress.exists() {
            return None;
        }
        // Interrupted after the new library moved in, or before the old one was moved back.
        if target.exists() {
            return finish_restore(app_data);
        }
        let _ = move_files(&LIBRARY_FILES, &progress, app_data);
        let _ = fs::remove_dir(&progress);
        return None;
    }

    let reject = |why: String| {
        let dir = dated_dir(app_data, "rejected-restore");
        let name = staged.file_name().unwrap_or_default();
        let moved = fs::create_dir_all(&dir).and_then(|()| fs::rename(&staged, dir.join(name)));
        if let Err(e) = moved {
            eprintln!("could not set the rejected backup aside: {e}");
        }
        restore_failed(&why)
    };
    // An encrypted backup was checked with its password when it was chosen.
    let encrypted = matches!(kind_of(&staged), Ok(FileKind::Encrypted));
    if !encrypted {
        match check_file(&staged, None) {
            Ok(_) => {}
            Err(Problem::Unavailable(e)) => return restore_failed(&e),
            Err(p) => return reject(p.message()),
        }
    }

    // Closing the last connection folds the WAL in, so the old library moves as one file.
    if let Ok(live) = open_existing(&target, None) {
        let _ = live.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    }
    if let Err(e) = move_files(&LIBRARY_FILES, app_data, &progress) {
        let _ = fs::remove_dir(&progress);
        return restore_failed(&e);
    }
    let undo = || {
        if let Err(e) = move_files(&LIBRARY_FILES, &progress, app_data) {
            eprintln!("could not move the library back: {e}");
        }
        let _ = fs::remove_dir(&progress);
    };
    if let Err(e) = fs::rename(&staged, &target) {
        undo();
        return restore_failed(&e.to_string());
    }
    if !encrypted {
        if let Err(e) = Database::open(target.clone()) {
            let dir = dated_dir(app_data, "rejected-restore");
            if let Err(e) = move_files(&LIBRARY_FILES, app_data, &dir) {
                eprintln!("could not set the rejected backup aside: {e}");
            }
            undo();
            return restore_failed(&e);
        }
    }
    finish_restore(app_data)
}

/// Open the library at startup: apply a confirmed restore, then recover if the file is damaged.
/// An error means nothing was changed and the app must not continue.
pub fn open_library(app_data: &Path) -> Result<OpenedLibrary, String> {
    fs::create_dir_all(app_data).map_err(|e| e.to_string())?;
    cancel_import(app_data);
    remove_with_sidecars(&app_data.join(EXPORT_TMP));
    let mut startup_notice = apply_restore(app_data);

    let live = app_data.join(PLAIN);
    let io = |e: std::io::Error| e.to_string();
    if vault::file_kind(&live).map_err(io)? == FileKind::Missing && app_data.join(OLD).exists() {
        // A password change was cut off halfway: the library is still under its temporary name.
        remove_with_sidecars(&app_data.join(NEW));
        fs::rename(app_data.join(OLD), &live).map_err(io)?;
    }
    if !is_locked(app_data)? {
        match Database::open(live.clone()) {
            Ok(db) => {
                password::remove_replaced(app_data);
                if startup_notice.is_none() && db.has_legacy_password()? {
                    startup_notice = notice("password-inactive", PASSWORD_INACTIVE.into());
                }
                return Ok(OpenedLibrary { db, locked: false, notice: startup_notice });
            }
            Err(e) => {
                let damaged = open_existing(&live, None)
                    .map_err(Problem::from)
                    .and_then(|c| check(&c))
                    .is_err_and(|p| matches!(p, Problem::Damaged));
                if !damaged {
                    return Err(e);
                }
            }
        }
        let kept = dated_dir(app_data, "unreadable");
        move_files(&LIBRARY_FILES[..3], app_data, &kept)?;
        let locked = is_locked(app_data)?;
        let next = if locked {
            "SnipClip will open your last encrypted copy instead; newer clips may be missing."
        } else {
            "SnipClip started with an empty library. You can restore a backup in Settings."
        };
        startup_notice = notice(
            "recovered",
            format!("Your library was damaged and could not be opened. {next} The damaged file is kept in {}", kept.display()),
        );
        if !locked {
            let db = Database::open(live)?;
            return Ok(OpenedLibrary { db, locked: false, notice: startup_notice });
        }
    }
    Ok(OpenedLibrary { db: Database::locked_placeholder()?, locked: true, notice: startup_notice })
}

/// The library is encrypted, or only a v1.8.1 encrypted copy is left.
fn is_locked(app_data: &Path) -> Result<bool, String> {
    Ok(match kind_of(&app_data.join(PLAIN))? {
        FileKind::Encrypted => true,
        FileKind::Missing => app_data.join(ENCRYPTED).exists(),
        FileKind::Plain | FileKind::Other => false,
    })
}

/// Claim the library for this process. `None` means another copy of SnipClip has it.
pub fn lock_library(app_data: &Path) -> Result<Option<LibraryLock>, String> {
    fs::create_dir_all(app_data).map_err(|e| e.to_string())?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(app_data.join("snipclip.lock"))
        .map_err(|e| e.to_string())?;
    match file.try_lock() {
        Ok(()) => Ok(Some(LibraryLock(file))),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e.to_string()),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::password::tests::store_legacy_hash;

    /// A throwaway app-data folder, removed when the test ends.
    pub(crate) struct TestDir(pub(crate) PathBuf);
    impl TestDir {
        pub(crate) fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("snipclip-backup-{name}-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&d).unwrap();
            Self(d)
        }
        pub(crate) fn live(&self) -> PathBuf {
            self.0.join("snipclip.db")
        }
        pub(crate) fn library(&self, clips: &[&str]) -> Database {
            let db = Database::open(self.live()).unwrap();
            for c in clips {
                db.insert("text", c, c).unwrap();
            }
            db
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) fn clips(db: &Database) -> Vec<String> {
        let mut v: Vec<String> = db.list(None, None, 100).unwrap().into_iter().map(|i| i.content).collect();
        v.sort();
        v
    }
    fn clips_at(path: &Path) -> Vec<String> {
        clips(&Database::open(path.to_path_buf()).unwrap())
    }
    fn clips_with(path: &Path, password: &str) -> Vec<String> {
        let key = VaultKey::for_file(path, password).unwrap();
        clips(&Database::open_with_key(path, key).unwrap())
    }
    /// The one folder under `backups` whose name starts with `prefix`.
    pub(crate) fn backup_dir(app: &TestDir, prefix: &str) -> PathBuf {
        let found: Vec<PathBuf> = fs::read_dir(app.0.join("backups"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(prefix))
            .collect();
        assert_eq!(found.len(), 1, "expected one {prefix} folder, got {found:?}");
        found[0].clone()
    }
    /// A backup file holding `clips`, made outside the app folder under test.
    fn backup_of(dir: &TestDir, clips: &[&str], password: Option<&str>) -> PathBuf {
        let db = dir.library(clips);
        if password.is_some() {
            password::set_password(&dir.0, &db, password).unwrap();
        }
        let out = dir.0.join("out");
        fs::create_dir_all(&out).unwrap();
        let file = out.join("backup.db");
        export_library(&dir.0, &db, &file).unwrap();
        file
    }

    #[test]
    fn export_writes_one_file_including_clips_still_in_the_wal() {
        let app = TestDir::new("export");
        let out = TestDir::new("export-out");
        let db = app.library(&["one", "two"]);
        let dest = out.0.join("my backup.db");
        let summary = export_library(&app.0, &db, &dest).unwrap();
        assert_eq!((summary.items, summary.encrypted), (2, false));
        assert_eq!(fs::read_dir(&out.0).unwrap().count(), 1, "only the backup itself");
        assert_eq!(clips_at(&dest), ["one", "two"]);
    }

    #[test]
    fn export_refuses_to_write_over_the_live_library() {
        let app = TestDir::new("export-self");
        let db = app.library(&["one"]);
        assert!(export_library(&app.0, &db, &app.live()).unwrap_err().contains("different folder"));
        assert_eq!(clips_at(&app.live()), ["one"]);
    }

    #[test]
    fn export_replaces_an_existing_backup_only_when_it_succeeds() {
        let app = TestDir::new("export-missing");
        let out = TestDir::new("export-missing-out");
        let dest = out.0.join("backup.db");
        fs::write(&dest, b"previous backup").unwrap();
        let elsewhere = TestDir::new("export-missing-db");
        let db = elsewhere.library(&["one"]);
        assert!(export_library(&app.0, &db, &dest).is_err(), "there is no library to back up");
        assert_eq!(fs::read(&dest).unwrap(), b"previous backup");
    }

    #[test]
    fn restore_swaps_the_library_and_keeps_the_old_one() {
        let other = TestDir::new("restore-src");
        let file = backup_of(&other, &["from backup"], None);
        let app = TestDir::new("restore");
        // Copy the library while it is open, so a WAL with unsaved pages is left beside it.
        let live = app.library(&["current a", "current b"]);
        let crashed = TestDir::new("restore-crashed");
        for f in ["snipclip.db", "snipclip.db-wal", "snipclip.db-shm"] {
            fs::copy(app.0.join(f), crashed.0.join(f)).unwrap();
        }
        drop(live);

        assert_eq!(prepare_import(&crashed.0, &file, None).unwrap().items, 1);
        confirm_import(&crashed.0).unwrap();
        let opened = open_library(&crashed.0).unwrap();
        assert_eq!(clips(&opened.db), ["from backup"]);
        assert_eq!(opened.notice.unwrap().kind, "restored");
        let old = backup_dir(&crashed, "before-restore-");
        assert_eq!(clips_at(&old.join("snipclip.db")), ["current a", "current b"]);

        drop(opened.db);
        let again = open_library(&crashed.0).unwrap();
        assert!(again.notice.is_none(), "a restore is applied once");
        assert_eq!(clips(&again.db), ["from backup"]);
    }

    #[test]
    fn restore_waits_for_confirmation() {
        let other = TestDir::new("confirm-src");
        let file = backup_of(&other, &["from backup"], None);
        let app = TestDir::new("confirm");
        drop(app.library(&["current"]));
        prepare_import(&app.0, &file, None).unwrap();
        assert_eq!(clips(&open_library(&app.0).unwrap().db), ["current"]);
        prepare_import(&app.0, &file, None).unwrap();
        cancel_import(&app.0);
        assert!(confirm_import(&app.0).is_err(), "nothing left to confirm");
    }

    #[test]
    fn restore_rejects_files_that_are_not_a_library() {
        let app = TestDir::new("reject");
        drop(app.library(&["current"]));
        let src = TestDir::new("reject-src");

        let unrelated = src.0.join("unrelated.db");
        Connection::open(&unrelated).unwrap().execute_batch("CREATE TABLE cookies (id INTEGER);").unwrap();
        assert!(prepare_import(&app.0, &unrelated, None).unwrap_err().contains("not a SnipClip backup"));

        let good = backup_of(&src, &["a", "b"], None);
        let mut bytes = fs::read(&good).unwrap();
        bytes.truncate(bytes.len() / 2);
        let cut = src.0.join("cut.db");
        fs::write(&cut, bytes).unwrap();
        assert!(prepare_import(&app.0, &cut, None).unwrap_err().contains("damaged"));

        assert!(confirm_import(&app.0).is_err());
        assert_eq!(clips(&open_library(&app.0).unwrap().db), ["current"]);
    }

    #[test]
    fn restore_rejects_a_backup_from_a_newer_version() {
        let src = TestDir::new("newer-src");
        let file = backup_of(&src, &["future"], None);
        Connection::open(&file).unwrap().execute_batch("PRAGMA user_version = 9999;").unwrap();
        let app = TestDir::new("newer");
        drop(app.library(&["current"]));
        assert!(prepare_import(&app.0, &file, None).unwrap_err().contains("newer version"));
    }

    #[test]
    fn encrypted_backup_restores_with_its_password_and_stays_locked() {
        let other = TestDir::new("enc-src");
        let file = backup_of(&other, &["private"], Some("correct"));
        let app = TestDir::new("enc");
        drop(app.library(&["current"]));

        assert!(prepare_import(&app.0, &file, None).unwrap().needs_password);
        assert!(prepare_import(&app.0, &file, Some("wrong")).unwrap_err().contains("password"));
        assert!(confirm_import(&app.0).is_err());

        let ok = prepare_import(&app.0, &file, Some("correct")).unwrap();
        assert_eq!((ok.items, ok.encrypted, ok.needs_password), (1, true, false));
        confirm_import(&app.0).unwrap();
        let opened = open_library(&app.0).unwrap();
        assert!(opened.locked, "the restored library still asks for its password");
        let old = backup_dir(&app, "before-restore-");
        assert_eq!(clips_at(&old.join("snipclip.db")), ["current"]);
        assert_eq!(clips_with(&app.live(), "correct"), ["private"]);
    }

    #[test]
    fn a_damaged_staged_restore_is_rejected_at_startup() {
        let app = TestDir::new("staged-bad");
        drop(app.library(&["current"]));
        // What v1.8.1 leaves behind: any file, never checked.
        fs::write(app.0.join("snipclip.db.import"), b"holiday photo").unwrap();
        let opened = open_library(&app.0).unwrap();
        assert_eq!(clips(&opened.db), ["current"]);
        assert_eq!(opened.notice.unwrap().kind, "restore-failed");
        drop(opened.db);
        assert!(open_library(&app.0).unwrap().notice.is_none(), "it is not retried forever");
    }

    #[test]
    fn a_restore_that_will_not_open_is_rolled_back() {
        let src = TestDir::new("rollback-src");
        let file = backup_of(&src, &["broken"], None);
        // Passes the file checks but fails to open: a table has the name of one of our indexes.
        Connection::open(&file)
            .unwrap()
            .execute_batch("DROP INDEX idx_items_created; CREATE TABLE idx_items_created (nope TEXT);")
            .unwrap();
        let app = TestDir::new("rollback");
        drop(app.library(&["current"]));
        prepare_import(&app.0, &file, None).unwrap();
        confirm_import(&app.0).unwrap();
        let opened = open_library(&app.0).unwrap();
        assert_eq!(clips(&opened.db), ["current"]);
        assert_eq!(opened.notice.unwrap().kind, "restore-failed");
    }

    #[test]
    fn a_restore_interrupted_halfway_is_finished_on_the_next_start() {
        let src = TestDir::new("halfway-src");
        let file = backup_of(&src, &["from backup"], None);
        let app = TestDir::new("halfway");
        drop(app.library(&["current"]));
        prepare_import(&app.0, &file, None).unwrap();
        confirm_import(&app.0).unwrap();
        // Power loss after the old library moved out and before the new one moved in.
        let moved = app.0.join("backups").join("restore-in-progress");
        fs::create_dir_all(&moved).unwrap();
        fs::rename(app.live(), moved.join("snipclip.db")).unwrap();

        let opened = open_library(&app.0).unwrap();
        assert_eq!(clips(&opened.db), ["from backup"]);
        let old = backup_dir(&app, "before-restore-");
        assert_eq!(clips_at(&old.join("snipclip.db")), ["current"]);
    }

    #[test]
    fn a_corrupt_library_is_set_aside_instead_of_crashing() {
        let app = TestDir::new("corrupt");
        fs::write(app.live(), vec![7u8; 8192]).unwrap();
        let opened = open_library(&app.0).unwrap();
        assert!(clips(&opened.db).is_empty());
        assert_eq!(opened.notice.unwrap().kind, "recovered");
        let kept = backup_dir(&app, "unreadable-");
        assert_eq!(fs::read(kept.join("snipclip.db")).unwrap(), vec![7u8; 8192]);
    }

    #[test]
    fn a_corrupt_library_falls_back_to_its_encrypted_copy() {
        let app = TestDir::new("corrupt-enc");
        fs::write(app.live(), vec![7u8; 8192]).unwrap();
        fs::write(app.0.join("snipclip.db.enc"), vec![1u8; 64]).unwrap();
        let opened = open_library(&app.0).unwrap();
        assert!(opened.locked);
        assert!(app.0.join("snipclip.db.enc").exists());
    }

    #[test]
    fn a_library_from_a_newer_version_is_left_alone() {
        let app = TestDir::new("live-newer");
        drop(app.library(&["future"]));
        Connection::open(app.live()).unwrap().execute_batch("PRAGMA user_version = 9999;").unwrap();
        let err = open_library(&app.0).err().expect("must not open");
        assert!(err.contains("newer version"), "{err}");
        assert!(app.live().exists());
        assert!(!app.0.join("backups").exists());
    }

    #[test]
    fn only_one_process_can_hold_the_library() {
        let app = TestDir::new("lock");
        let first = lock_library(&app.0).unwrap();
        assert!(first.is_some());
        assert!(lock_library(&app.0).unwrap().is_none());
        drop(first);
        assert!(lock_library(&app.0).unwrap().is_some());
    }

    #[test]
    fn a_backup_uses_a_password_that_never_locked_the_library() {
        let app = TestDir::new("own-pw");
        let out = TestDir::new("own-pw-out");
        let db = app.library(&["private"]);
        assert!(!export_library(&app.0, &db, &out.0.join("a.db")).unwrap().encrypted);
        store_legacy_hash(&app.live(), "pw");
        assert!(export_library(&app.0, &db, &out.0.join("b.db")).unwrap().encrypted);
        assert_eq!(clips_with(&out.0.join("b.db"), "pw"), ["private"]);
    }

    #[test]
    fn the_replaced_library_is_encrypted_if_it_had_a_password() {
        let src = TestDir::new("seal-src");
        let file = backup_of(&src, &["from backup"], None);
        let app = TestDir::new("seal");
        drop(app.library(&["private"]));
        store_legacy_hash(&app.live(), "pw");
        prepare_import(&app.0, &file, None).unwrap();
        confirm_import(&app.0).unwrap();
        drop(open_library(&app.0).unwrap());
        let old = backup_dir(&app, "before-restore-");
        let names: Vec<_> = fs::read_dir(&old).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["snipclip.db"]);
        assert_eq!(clips_with(&old.join("snipclip.db"), "pw"), ["private"]);
    }

    #[test]
    fn a_hand_copied_library_restores_with_its_wal() {
        let src = TestDir::new("wal-src");
        let open = src.library(&["only in the wal"]);
        let copy = TestDir::new("wal-copy");
        for f in ["snipclip.db", "snipclip.db-wal"] {
            fs::copy(src.0.join(f), copy.0.join(f)).unwrap();
        }
        drop(open);
        let app = TestDir::new("wal-app");
        drop(app.library(&["current"]));
        assert_eq!(prepare_import(&app.0, &copy.live(), None).unwrap().items, 1);
        confirm_import(&app.0).unwrap();
        assert_eq!(clips(&open_library(&app.0).unwrap().db), ["only in the wal"]);
    }
}
