//! Every screenshot is also saved as a file in Pictures. This keeps track of which file belongs
//! to which library entry, so hiding part of a screenshot does not leave the original behind.

use crate::db::Database;
use parking_lot::Mutex;
use std::path::{Path, PathBuf};

/// What happened to the saved picture when part of a screenshot was hidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SavedOriginal {
    /// There is no saved picture (any more).
    None,
    Replaced,
    /// Another program changed the file, so it was left alone.
    ChangedElsewhere,
    /// Saved by an older version and already edited there, so the file is unknown.
    Unknown,
}

/// Saving and hiding take turns: a save still running must not bring the original back.
static FILES: Mutex<()> = Mutex::new(());

/// Tells whether a file is still the one SnipClip wrote (FNV-1a, not a security check).
fn fingerprint(bytes: &[u8]) -> String {
    let hash = bytes
        .iter()
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3));
    format!("{}-{hash:016x}", bytes.len())
}

/// Writes a new screenshot to `dir` and remembers that it belongs to entry `id`.
pub fn save_new(db: &Database, id: i64, png: &[u8], dir: &Path, name: &str) -> Result<PathBuf, String> {
    let _turn = FILES.lock();
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    for n in 1..1000 {
        let path = dir.join(if n == 1 { format!("{name}.png") } else { format!("{name}_{n}.png") });
        let mut file = match std::fs::File::create_new(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        };
        std::io::Write::write_all(&mut file, png).map_err(|e| e.to_string())?;
        db.link_screenshot_file(id, &path.to_string_lossy(), &fingerprint(png))?;
        return Ok(path);
    }
    Err("too many screenshots with the same name".into())
}

/// Remembers a file that something else saved, such as the Linux desktop's own screenshot tool.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn link_existing(db: &Database, id: i64, path: &Path, bytes: &[u8]) -> Result<(), String> {
    db.link_screenshot_file(id, &path.to_string_lossy(), &fingerprint(bytes))
}

/// `SnipClip_<date>_<time>.png`, the only names SnipClip gives its files.
fn is_our_name(name: &str) -> bool {
    name.strip_prefix("SnipClip_")
        .and_then(|rest| rest.strip_suffix(".png"))
        .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit() || c == '_'))
}

/// Files from before links were kept: ours by name, and identical to the entry.
fn files_with_content(dir: &Path, content: &[u8]) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(is_our_name))
        .filter(|e| e.metadata().is_ok_and(|m| m.is_file() && m.len() == content.len() as u64))
        .map(|e| e.path())
        .filter(|p| std::fs::read(p).is_ok_and(|bytes| bytes == content))
        .collect()
}

/// Runs `update` (which stores the new picture in the library), then replaces the saved
/// original with `png`. A file that another program changed is left alone.
pub fn hide_in_screenshot(
    db: &Database,
    id: i64,
    dir: &Path,
    png: &[u8],
    update: impl FnOnce() -> Result<(), String>,
) -> Result<SavedOriginal, String> {
    let _turn = FILES.lock();
    let item = db.get(id)?.ok_or_else(|| "item not found".to_string())?;
    let current = crate::commands::decode_image_data_url(&item.content)?;
    let mut files = db.screenshot_files(id)?;
    for path in files_with_content(dir, &current) {
        let path = path.to_string_lossy().into_owned();
        if !files.iter().any(|(known, _)| *known == path) {
            let print = fingerprint(&current);
            // linked before anything changes, so a failed replace can be tried again
            db.link_screenshot_file(id, &path, &print)?;
            files.push((path, print));
        }
    }
    update()?;
    if files.is_empty() {
        let expected = item.content_type == "screenshot";
        return Ok(if expected { SavedOriginal::Unknown } else { SavedOriginal::None });
    }

    let mut result = SavedOriginal::None;
    for (path, print) in files {
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("The original is still saved at {path}: {e}")),
        };
        if fingerprint(&bytes) != print {
            result = SavedOriginal::ChangedElsewhere;
            continue;
        }
        let temp = format!("{path}.tmp");
        std::fs::write(&temp, png)
            .and_then(|()| std::fs::rename(&temp, &path))
            .map_err(|e| {
                let _ = std::fs::remove_file(&temp);
                format!("The original is still saved at {path}: {e}")
            })?;
        db.link_screenshot_file(id, &path, &fingerprint(png))?;
        if result == SavedOriginal::None {
            result = SavedOriginal::Replaced;
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::ItemMeta;
    use base64::{engine::general_purpose::STANDARD as B64, Engine};

    struct Setup {
        root: PathBuf,
        db: Database,
        id: i64,
    }

    impl Setup {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("snipclip-shots-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("shots")).unwrap();
            let db = Database::open(root.join("test.db")).unwrap();
            let id = db
                .insert_with_meta("screenshot", &url(b"original"), "p", &ItemMeta::default())
                .unwrap()
                .id;
            Setup { root, db, id }
        }
        fn dir(&self) -> PathBuf {
            self.root.join("shots")
        }
        fn save(&self) -> PathBuf {
            save_new(&self.db, self.id, b"original", &self.dir(), "SnipClip_20261228_120000").unwrap()
        }
        fn edit(&self, png: &[u8]) {
            self.db.update_image_content(self.id, &url(png), "p", None, None).unwrap();
        }
        fn hide(&self, png: &[u8]) -> Result<SavedOriginal, String> {
            hide_in_screenshot(&self.db, self.id, &self.dir(), png, || {
                self.edit(png);
                Ok(())
            })
        }
    }

    impl Drop for Setup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn url(png: &[u8]) -> String {
        format!("data:image/png;base64,{}", B64.encode(png))
    }

    #[test]
    fn hiding_replaces_the_saved_original_even_after_other_edits() {
        let s = Setup::new("replace");
        let file = s.save();
        s.edit(b"with an arrow"); // leaves the file alone
        assert_eq!(std::fs::read(&file).unwrap(), b"original");
        assert_eq!(s.hide(b"hidden").unwrap(), SavedOriginal::Replaced);
        assert_eq!(std::fs::read(&file).unwrap(), b"hidden");
        assert_eq!(s.hide(b"hidden more").unwrap(), SavedOriginal::Replaced);
        assert_eq!(std::fs::read(&file).unwrap(), b"hidden more");
        assert_eq!(std::fs::read_dir(s.dir()).unwrap().count(), 1, "no temporary file stays");
    }

    #[test]
    fn a_file_changed_by_another_program_is_kept() {
        let s = Setup::new("changed");
        let file = s.save();
        std::fs::write(&file, b"painted on").unwrap();
        assert_eq!(s.hide(b"hidden").unwrap(), SavedOriginal::ChangedElsewhere);
        assert_eq!(std::fs::read(&file).unwrap(), b"painted on");
    }

    #[test]
    fn files_from_older_versions_are_found_by_content() {
        let s = Setup::new("older");
        let file = s.dir().join("SnipClip_20250101_101010.png");
        let own_copy = s.dir().join("my copy.png");
        std::fs::write(&file, b"original").unwrap();
        std::fs::write(&own_copy, b"original").unwrap();
        assert_eq!(s.hide(b"hidden").unwrap(), SavedOriginal::Replaced);
        assert_eq!(std::fs::read(&file).unwrap(), b"hidden");
        assert_eq!(std::fs::read(&own_copy).unwrap(), b"original", "not a file SnipClip made");
    }

    #[test]
    fn a_missing_original_is_reported() {
        let s = Setup::new("missing");
        assert_eq!(s.hide(b"hidden").unwrap(), SavedOriginal::Unknown);
        let s = Setup::new("deleted");
        std::fs::remove_file(s.save()).unwrap();
        assert_eq!(s.hide(b"hidden").unwrap(), SavedOriginal::None);
    }

    #[test]
    fn two_screenshots_in_one_second_get_two_files() {
        let s = Setup::new("same-second");
        assert_ne!(s.save(), s.save());
        assert_eq!(s.hide(b"hidden").unwrap(), SavedOriginal::Replaced);
        for f in std::fs::read_dir(s.dir()).unwrap() {
            assert_eq!(std::fs::read(f.unwrap().path()).unwrap(), b"hidden");
        }
    }

    #[test]
    fn the_original_does_not_stay_in_the_library_file() {
        let s = Setup::new("erased");
        let secret = "TOPSECRET".repeat(4000);
        s.db.update_image_content(s.id, &secret, "p", None, None).unwrap();
        s.edit(b"hidden");
        for name in ["test.db", "test.db-wal"] {
            let bytes = std::fs::read(s.root.join(name)).unwrap_or_default();
            assert!(!bytes.windows(18).any(|w| w == b"TOPSECRETTOPSECRET"), "found in {name}");
        }
    }

    #[test]
    fn an_identical_screenshot_reuses_its_entry() {
        let s = Setup::new("identical");
        let again = s.db.insert_or_reuse("screenshot", &url(b"original"), "p", &ItemMeta::default()).unwrap();
        assert_eq!(again.id, s.id);
    }
}
