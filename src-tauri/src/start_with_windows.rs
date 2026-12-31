//! Puts the "start with Windows" entry back when an upgrade removed it.
//!
//! The installer offers to remove the old version first, and that uninstaller deletes the entry.
//! The library still knows it was on, so the first start of this version turns it on again.

use crate::db::Database;

const CHECKED: &str = "startup_entry_checked";
#[cfg(windows)]
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Entry {
    Present,
    Missing,
    /// Switched off in Task Manager or Windows' settings: the user's choice, never undone here
    SwitchedOff,
}

/// Once per library. One that is locked is looked at after it is unlocked.
pub fn restore_once(
    db: &Database,
    entry: impl FnOnce() -> Entry,
    enable: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if db.is_locked() || db.get_setting(CHECKED)?.is_some() {
        return Ok(());
    }
    if db.get_setting("launch_at_startup")?.as_deref() == Some("1") && entry() == Entry::Missing {
        enable()?;
    }
    db.set_setting(CHECKED, "1")
}

#[cfg(windows)]
pub fn check(app: &tauri::AppHandle, db: &Database) {
    use tauri_plugin_autostart::ManagerExt;
    let entry = || entry_in(RUN, APPROVED, &app.package_info().name);
    if let Err(e) = restore_once(db, entry, || app.autolaunch().enable().map_err(|e| e.to_string())) {
        eprintln!("start with Windows not checked: {e}");
    }
}

#[cfg(windows)]
fn entry_in(run: &str, approved: &str, name: &str) -> Entry {
    // Task Manager's record: a flag, then the time it was switched off, or zeros while it is on
    if value(approved, name).is_some_and(|v| v.len() >= 8 && v[v.len() - 8..].iter().any(|b| *b != 0)) {
        return Entry::SwitchedOff;
    }
    if value(run, name).is_some() {
        Entry::Present
    } else {
        Entry::Missing
    }
}

/// None only when there is no such value; one that can't be read counts as there.
#[cfg(windows)]
fn value(key: &str, name: &str) -> Option<Vec<u8>> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_ANY};
    let mut data = vec![0u8; 4096];
    let mut size = data.len() as u32;
    let found = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            &HSTRING::from(name),
            RRF_RT_ANY,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if found == ERROR_FILE_NOT_FOUND || found == ERROR_PATH_NOT_FOUND {
        return None;
    }
    data.truncate(if found == ERROR_SUCCESS { size as usize } else { 0 });
    Some(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::path::PathBuf;

    struct Folder(PathBuf);
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn library(name: &str, on: bool) -> (Folder, Database) {
        let dir = std::env::temp_dir().join(format!("snipclip-startup-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::open(dir.join("snipclip.db")).unwrap();
        db.set_setting("launch_at_startup", if on { "1" } else { "0" }).unwrap();
        (Folder(dir), db)
    }

    /// How often it was turned on over these starts
    fn starts(db: &Database, entries: &[Entry]) -> u32 {
        let turned_on = Cell::new(0);
        for entry in entries {
            restore_once(db, || *entry, || Ok(turned_on.set(turned_on.get() + 1))).unwrap();
        }
        turned_on.get()
    }

    #[test]
    fn an_entry_the_old_uninstaller_deleted_is_put_back() {
        let (_dir, db) = library("deleted", true);
        assert_eq!(starts(&db, &[Entry::Missing]), 1);
    }

    #[test]
    fn it_happens_at_the_first_start_only() {
        let (_dir, db) = library("once", true);
        assert_eq!(starts(&db, &[Entry::Present, Entry::Missing, Entry::Missing]), 0);
        let (_dir, db) = library("twice", true);
        assert_eq!(starts(&db, &[Entry::Missing, Entry::Missing]), 1);
    }

    #[test]
    fn nothing_is_turned_on_that_was_off() {
        let (_dir, db) = library("off", false);
        assert_eq!(starts(&db, &[Entry::Missing]), 0);
        let (_dir, db) = library("task-manager", true);
        assert_eq!(starts(&db, &[Entry::SwitchedOff, Entry::Missing]), 0);
    }

    #[test]
    fn a_failure_is_tried_again_at_the_next_start() {
        let (_dir, db) = library("failure", true);
        assert!(restore_once(&db, || Entry::Missing, || Err("no".into())).is_err());
        assert_eq!(starts(&db, &[Entry::Missing]), 1);
    }

    #[cfg(windows)]
    #[test]
    fn windows_entries_are_read_as_they_are() {
        use windows::core::HSTRING;
        use windows::Win32::System::Registry::*;
        // A key of its own, not the real start list
        let key = format!(r"Software\SnipClipTest-{}", std::process::id());
        let (run, approved) = (format!(r"{key}\Run"), format!(r"{key}\Approved"));
        let set = |sub: &str, kind: REG_VALUE_TYPE, data: &[u8]| unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(sub), &HSTRING::from("SnipClip"), kind.0, Some(data.as_ptr().cast()), data.len() as u32)
                .ok()
                .unwrap()
        };
        let read = || entry_in(&run, &approved, "SnipClip");
        let nothing = read();
        set(&run, REG_SZ, &[b'x', 0, 0, 0]);
        let present = read();
        set(&approved, REG_BINARY, &[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let approved_on = read();
        set(&approved, REG_BINARY, &[3, 0, 0, 0, 9, 9, 9, 9, 9, 9, 9, 1]);
        let approved_off = read();
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(run.as_str()), &HSTRING::from("SnipClip")).ok().unwrap() };
        let off_and_deleted = read();
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key.as_str())).ok().unwrap() };
        assert_eq!(
            [nothing, present, approved_on, approved_off, off_and_deleted],
            [Entry::Missing, Entry::Present, Entry::Present, Entry::SwitchedOff, Entry::SwitchedOff]
        );
    }
}
