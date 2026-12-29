use crate::db::{Database, ItemMeta};
use arboard::{Clipboard, ImageData};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use image::{imageops, ImageBuffer, Rgba};
use parking_lot::{Condvar, Mutex};
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

static MONITORING: AtomicBool = AtomicBool::new(false);
static PAUSED: AtomicBool = AtomicBool::new(false);
static MAIN_UI_VISIBLE: AtomicBool = AtomicBool::new(true);
static SUPPRESS_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
/// Set after history clear — monitor should resync seen clipboard without re-inserting.
static RESYNC_SEEN: AtomicBool = AtomicBool::new(false);
/// The system tells us about changes, so there is no need to keep looking.
static LISTENING: AtomicBool = AtomicBool::new(false);
static IGNORE_PASSWORD_MANAGERS: AtomicBool = AtomicBool::new(true);
static CLIPBOARD_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static IGNORE_LIST: OnceLock<Mutex<Vec<String>>> = OnceLock::new();

const RETRIES: u32 = 5;
const RETRY_DELAY_MS: u64 = 20;

fn clipboard_lock() -> &'static Mutex<()> {
    CLIPBOARD_LOCK.get_or_init(|| Mutex::new(()))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn suppress_monitor(ms: u64) {
    SUPPRESS_UNTIL_MS.store(now_ms().saturating_add(ms), Ordering::SeqCst);
}

fn is_suppressed() -> bool {
    now_ms() < SUPPRESS_UNTIL_MS.load(Ordering::SeqCst)
}

fn ignore_list() -> &'static Mutex<Vec<String>> {
    IGNORE_LIST.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn set_paused(paused: bool) -> bool {
    PAUSED.store(paused, Ordering::SeqCst);
    paused
}

pub fn toggle_paused() -> bool {
    let next = !PAUSED.load(Ordering::SeqCst);
    PAUSED.store(next, Ordering::SeqCst);
    next
}

pub fn is_paused() -> bool {
    PAUSED.load(Ordering::SeqCst)
}

/// After clearing the vault, forget “already seen” clipboard so future copies are stored again.
/// The monitor then only resyncs seen hashes (no re-insert of whatever is currently on the clipboard).
pub fn resync_seen_clipboard() {
    RESYNC_SEEN.store(true, Ordering::SeqCst);
    wake_monitor();
}

pub fn set_main_ui_visible(visible: bool) {
    MAIN_UI_VISIBLE.store(visible, Ordering::SeqCst);
}

/// Only a safety net while the system reports changes itself.
fn poll_interval() -> Duration {
    Duration::from_millis(if LISTENING.load(Ordering::SeqCst) {
        5000
    } else if is_paused() || !MAIN_UI_VISIBLE.load(Ordering::SeqCst) {
        1500
    } else {
        400
    })
}

/// Apply the settings the clipboard monitor uses.
pub fn apply_settings(settings: &crate::db::AppSettings) {
    set_ignore_list(settings.ignore_list.clone());
    IGNORE_PASSWORD_MANAGERS.store(settings.ignore_password_managers, Ordering::SeqCst);
    configure_auto_translate(
        settings.auto_translate_enabled,
        &settings.auto_translate_target_lang,
    );
    configure_auto_eval_math(settings.auto_eval_math);
}

pub fn set_ignore_list(names: Vec<String>) {
    *ignore_list().lock() = crate::db::normalize_ignore_list(names);
}

pub fn configure_auto_translate(enabled: bool, target_lang: &str) {
    crate::translate::configure(enabled, target_lang);
}

pub fn configure_auto_eval_math(enabled: bool) {
    crate::math::configure(enabled);
}

pub fn process_is_ignored(process: &str, list: &[String]) -> bool {
    let proc = process.to_lowercase();
    let stem = std::path::Path::new(&proc)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(proc.as_str());
    list.iter().any(|entry| {
        let e = entry.trim().to_lowercase();
        if e.is_empty() {
            return false;
        }
        let e_stem = std::path::Path::new(&e)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(e.as_str());
        proc == e || stem == e || stem == e_stem || proc == e_stem
    })
}

/// Skip vault insert when paused, or when the clipboard owner is on the ignore list.
fn should_skip_insert(source_app: Option<&str>) -> bool {
    if is_paused() {
        return true;
    }
    if IGNORE_PASSWORD_MANAGERS.load(Ordering::SeqCst)
        && source_app.is_some_and(crate::clip_privacy::is_password_manager)
    {
        return true;
    }
    let list = ignore_list().lock();
    if list.is_empty() {
        return false;
    }
    match source_app {
        Some(name) if process_is_ignored(name, &list) => true,
        _ => false,
    }
}

fn image_content_hash(img: &ImageData<'_>) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    img.width.hash(&mut h);
    img.height.hash(&mut h);
    img.bytes.len().hash(&mut h);
    for chunk in img.bytes.chunks(4096) {
        chunk.hash(&mut h);
    }
    h.finish()
}

fn with_clipboard_retry<T, F>(mut op: F) -> Result<T, String>
where
    F: FnMut(&mut Clipboard) -> Result<T, arboard::Error>,
{
    let _guard = clipboard_lock().lock();
    let mut last_err = String::new();

    // Prefer one Clipboard context across retries (Win32 open/close is expensive / racy).
    let mut clipboard = match Clipboard::new() {
        Ok(c) => c,
        Err(e) => {
            // Cold-open can also hit 1418 — retry acquiring the context itself.
            last_err = e.to_string();
            let mut acquired = None;
            for attempt in 1..RETRIES {
                thread::sleep(Duration::from_millis(RETRY_DELAY_MS * attempt as u64));
                match Clipboard::new() {
                    Ok(c) => {
                        acquired = Some(c);
                        break;
                    }
                    Err(e2) => last_err = e2.to_string(),
                }
            }
            match acquired {
                Some(c) => c,
                None => {
                    return Err(format!(
                        "Failed to acquire clipboard after retries: {last_err}"
                    ));
                }
            }
        }
    };

    for attempt in 0..RETRIES {
        match op(&mut clipboard) {
            Ok(v) => return Ok(v),
            Err(e) => {
                last_err = e.to_string();
                thread::sleep(Duration::from_millis(15 + RETRY_DELAY_MS * attempt as u64));
                // Re-open between failed writes — another process may have stolen the lock.
                if let Ok(c) = Clipboard::new() {
                    clipboard = c;
                }
            }
        }
    }
    Err(format!(
        "Failed to acquire clipboard after retries: {last_err}"
    ))
}

/// "A few short lines" of URLs still counts as a link item.
const MAX_URL_LINES: usize = 5;
const MAX_URL_LINE_CHARS: usize = 2048;

/// One line that is nothing but a URL: http(s):// or www. prefix, a host, no whitespace and
/// none of the characters that delimit a URL inside prose.
fn is_url_line(line: &str) -> bool {
    if line.chars().count() > MAX_URL_LINE_CHARS {
        return false;
    }
    let lower = line.to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &line[8..]
    } else if lower.starts_with("http://") {
        &line[7..]
    } else if lower.starts_with("www.") {
        &line[4..]
    } else {
        return false;
    };
    if !rest.chars().next().is_some_and(|c| c.is_alphanumeric() || c == '[') {
        return false;
    }
    !line
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '"' | '\'' | '`'))
}

/// True only when the whole text is one URL, or at most a few lines that are all URLs.
/// A paragraph, checklist or snippet that merely contains a URL is plain text.
fn is_url_only(trimmed: &str) -> bool {
    let mut lines = 0usize;
    for line in trimmed.lines().map(str::trim).filter(|l| !l.is_empty()) {
        lines += 1;
        if lines > MAX_URL_LINES || !is_url_line(line) {
            return false;
        }
    }
    lines > 0
}

/// Stored content type for clipboard text: "link" or "text". Language / Markdown labels are
/// derived on the frontend from the text, never stored.
fn classify_text(text: &str) -> (&'static str, String) {
    let trimmed = text.trim();
    let preview: String = trimmed.chars().take(120).collect();
    if is_url_only(trimmed) {
        ("link", preview)
    } else {
        ("text", preview)
    }
}

/// What the monitor handled last, to skip a second report of the same copy.
#[derive(Default)]
struct Seen {
    text: Option<(String, Instant)>,
    image: Option<(u64, Instant)>,
}

impl Seen {
    fn is_repeat_text(&mut self, text: &str, now: Instant) -> bool {
        let repeat = self
            .text
            .as_ref()
            .is_some_and(|(last, at)| last == text && Self::same_copy(*at, now));
        self.text = Some((text.to_string(), now));
        repeat
    }

    fn is_repeat_image(&mut self, hash: u64, now: Instant) -> bool {
        let repeat = self
            .image
            .is_some_and(|(last, at)| last == hash && Self::same_copy(at, now));
        self.image = Some((hash, now));
        repeat
    }

    /// Windows reports every change, so equal content later is a new copy. Elsewhere the same
    /// clipboard is simply read again and again.
    fn same_copy(last: Instant, now: Instant) -> bool {
        !clipboard_seq::reports_changes() || now.duration_since(last) < Duration::from_secs(1)
    }
}

/// Wait before reading a clipboard again that another app kept locked.
fn retry_delay(failures: u32) -> Duration {
    Duration::from_millis((50u64 << failures.saturating_sub(1).min(5)).min(1000))
}

#[cfg(test)]
mod monitor_tests {
    use super::*;

    #[test]
    fn two_pastes_never_mix() {
        use std::sync::atomic::AtomicU32;
        let (inside, most) = (AtomicU32::new(0), AtomicU32::new(0));
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    // a paste writes each of its clips from within
                    ignore_own_writes(|| {
                        ignore_own_writes(|| {
                            most.fetch_max(inside.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                            std::thread::sleep(Duration::from_millis(20));
                            inside.fetch_sub(1, Ordering::SeqCst);
                        })
                    })
                });
            }
        });
        assert_eq!(most.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn one_copy_reported_twice_is_stored_once() {
        let mut seen = Seen::default();
        let t = Instant::now();
        assert!(!seen.is_repeat_text("a", t));
        assert!(seen.is_repeat_text("a", t + Duration::from_millis(200)));
        assert!(!seen.is_repeat_text("b", t + Duration::from_millis(300)));
        assert!(!seen.is_repeat_image(7, t));
        assert!(seen.is_repeat_image(7, t + Duration::from_millis(200)));
    }

    // The clip may have been deleted, or skipped while paused, since the first copy.
    #[cfg(windows)]
    #[test]
    fn copying_the_same_text_again_later_counts() {
        let mut seen = Seen::default();
        let t = Instant::now();
        assert!(!seen.is_repeat_text("a", t));
        assert!(!seen.is_repeat_text("a", t + Duration::from_secs(3)));
    }

    #[test]
    fn locked_clipboard_is_retried_soon_and_then_slower() {
        assert_eq!(retry_delay(1), Duration::from_millis(50));
        assert_eq!(retry_delay(2), Duration::from_millis(100));
        assert_eq!(retry_delay(60), Duration::from_millis(1000));
    }

    #[test]
    fn empty_clipboard_is_not_an_error_but_a_locked_one_is() {
        assert!(matches!(optional(Err::<(), _>(arboard::Error::ContentNotAvailable)), Ok(None)));
        assert!(matches!(optional(Err::<(), _>(arboard::Error::ConversionFailure)), Ok(None)));
        assert!(optional(Err::<(), _>(arboard::Error::ClipboardOccupied)).is_err());
        assert!(matches!(optional(Ok(1)), Ok(Some(1))));
    }
}

/// Missing or unreadable content is None; a clipboard we could not open stays an error.
fn optional<T>(read: Result<T, arboard::Error>) -> Result<Option<T>, arboard::Error> {
    use arboard::Error::{ContentNotAvailable, ConversionFailure};
    match read {
        Ok(v) => Ok(Some(v)),
        Err(ContentNotAvailable | ConversionFailure) => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod classify_tests {
    use super::*;

    #[test]
    fn single_url_is_link() {
        assert_eq!(classify_text("https://example.com/a?b=1").0, "link");
        assert_eq!(classify_text("  http://example.com/  \r\n").0, "link");
        assert_eq!(classify_text("www.example.com").0, "link");
        assert_eq!(classify_text("HTTPS://EXAMPLE.COM/Path").0, "link");
    }

    #[test]
    fn few_url_lines_are_link() {
        assert_eq!(
            classify_text("https://a.com\nhttps://b.com/x\r\nwww.c.com").0,
            "link"
        );
    }

    #[test]
    fn prose_with_url_is_text() {
        assert_eq!(
            classify_text("See https://example.com for the details of this change.").0,
            "text"
        );
        assert_eq!(classify_text("https://example.com is the docs site").0, "text");
        assert_eq!(
            classify_text("https://example.com\nand then some explanation").0,
            "text"
        );
    }

    #[test]
    fn long_text_starting_with_url_is_text() {
        let body = format!("https://example.com/issue {}", "word ".repeat(900));
        assert!(body.len() > 4_000);
        assert_eq!(classify_text(&body).0, "text");
    }

    #[test]
    fn too_many_url_lines_is_text() {
        let many: Vec<String> = (0..9).map(|i| format!("https://a.com/{i}")).collect();
        assert_eq!(classify_text(&many.join("\n")).0, "text");
    }

    #[test]
    fn markdown_checklist_is_not_link() {
        let list = "- [ ] P0: Fix missing sidebar counts (1 · #01–08)\n- [x] P1: read https://example.com\n";
        assert_eq!(classify_text(list).0, "text");
        assert_eq!(classify_text("[docs](https://example.com)").0, "text");
    }

    #[test]
    fn non_urls_are_text() {
        assert_eq!(classify_text("http://").0, "text");
        assert_eq!(classify_text("hello world").0, "text");
        assert_eq!(classify_text("SELECT * FROM users;").0, "text");
    }

    #[test]
    fn math_is_still_solved_before_classification() {
        // process_clipboard_snapshot tries math first; classify_text only sees the rest.
        assert!(crate::math::try_solve("2+3*4").is_some());
        assert_eq!(classify_text("2+3*4").0, "text");
    }
}

fn image_to_png_b64(img: &ImageData<'_>) -> Result<(String, String), String> {
    let width = img.width as u32;
    let height = img.height as u32;
    let rgba: ImageBuffer<Rgba<u8>, Vec<u8>> =
        ImageBuffer::from_raw(width, height, img.bytes.to_vec())
            .ok_or_else(|| "invalid clipboard image buffer".to_string())?;

    let mut full_buf = Cursor::new(Vec::new());
    rgba.write_to(&mut full_buf, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    let full_b64 = B64.encode(full_buf.into_inner());

    let thumb = imageops::thumbnail(&rgba, 64, 64);
    let mut thumb_buf = Cursor::new(Vec::new());
    thumb
        .write_to(&mut thumb_buf, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    let thumb_preview = format!(
        "data:image/png;base64,{}",
        B64.encode(thumb_buf.into_inner())
    );

    Ok((full_b64, thumb_preview))
}

/// One clipboard open/read for both text and image payloads.
fn read_clipboard_snapshot() -> Result<(Option<String>, Option<ImageData<'static>>), String> {
    with_clipboard_retry(|c| {
        let text = optional(c.get_text())?.filter(|t| !t.is_empty());
        let image = optional(c.get_image())?.map(|img| ImageData {
            width: img.width,
            height: img.height,
            bytes: std::borrow::Cow::Owned(img.bytes.into_owned()),
        });
        Ok((text, image))
    })
}

fn insert_classified_text(app: &AppHandle, db: &Arc<Database>, text: &str, meta: &ItemMeta) {
    let (ctype, preview) = classify_text(text);
    let Ok(item) = db.insert_with_meta(ctype, text, &preview, meta) else {
        return;
    };
    let _ = app.emit("clipboard-item", &item.for_event());
    if ctype == "text" && crate::translate::wants(text) {
        let (app, db, text) = (app.clone(), db.clone(), text.to_string());
        thread::spawn(move || translate_stored(&app, &db, item.id, &text));
    }
}

/// The copy is already stored; a slow or missing translator only means it stays as it was.
fn translate_stored(app: &AppHandle, db: &Database, id: i64, text: &str) {
    let Some(tr) = crate::translate::try_translate(text) else {
        return;
    };
    let preview = format!(
        "→{} · {}",
        tr.target_lang.to_ascii_uppercase(),
        tr.translated.chars().take(100).collect::<String>()
    );
    // Keep the original under the translation so search still finds either.
    let content = format!(
        "{}\n\n——— original ———\n{}",
        tr.translated.trim(),
        text.trim()
    );
    match db.replace_with_translation(id, text, &content, &preview) {
        Ok(Some(item)) => {
            let _ = app.emit("clipboard-item", &item.for_event());
            let _ = app.emit(
                "auto-translated",
                serde_json::json!({
                    "targetLang": tr.target_lang,
                    "preview": tr.translated.chars().take(80).collect::<String>(),
                }),
            );
        }
        Ok(None) => {
            let _ = app.emit("library-changed", ());
        }
        Err(e) => eprintln!("translation not stored: {e}"),
    }
}

fn process_clipboard_snapshot(
    app: &AppHandle,
    db: &Arc<Database>,
    text: Option<String>,
    image: Option<ImageData<'static>>,
    source_app: Option<String>,
    seen: &mut Seen,
    skip_insert: bool,
) {
    // Shared by every insert below; images add their pixel size on top
    let meta = ItemMeta {
        source_app,
        ..Default::default()
    };

    if let Some(text) = text {
        if !seen.is_repeat_text(&text, Instant::now()) {
            if !skip_insert {
                // keeping raw clipboard contents untouched while showing calculated math as an auxiliary badge
                if crate::math::is_enabled() {
                    if let Some((expr, result)) = crate::math::try_solve(&text) {
                        let content = text.trim().to_string();
                        let preview = format!("= {result}");
                        if let Ok(item) = db.insert_with_meta("math", &content, &preview, &meta) {
                            let _ = app.emit("clipboard-item", &item.for_event());
                            let _ = app.emit(
                                "math-solved",
                                serde_json::json!({ "expression": expr, "result": result }),
                            );
                        }
                        // Fall through? No — math handled; skip normal insert
                    } else {
                        insert_classified_text(app, db, &text, &meta);
                    }
                } else {
                    insert_classified_text(app, db, &text, &meta);
                }
            }
        }
    }

    if let Some(img) = image {
        let hash = image_content_hash(&img);
        if !seen.is_repeat_image(hash, Instant::now()) {
            if !skip_insert {
                if let Ok((b64, thumb)) = image_to_png_b64(&img) {
                    let content = format!("data:image/png;base64,{b64}");
                    let image_meta = ItemMeta {
                        width: u32::try_from(img.width).ok(),
                        height: u32::try_from(img.height).ok(),
                        ..meta.clone()
                    };
                    if let Ok(item) = db.insert_with_meta("image", &content, &thumb, &image_meta) {
                        let _ = app.emit("clipboard-item", &item.for_event());
                    }
                }
            }
        }
    }
}

#[cfg(windows)]
mod clipboard_seq {
    use std::sync::atomic::{AtomicU32, Ordering};

    pub fn reports_changes() -> bool {
        true
    }

    static LAST_SEQ: AtomicU32 = AtomicU32::new(0);

    #[link(name = "user32")]
    extern "system" {
        fn GetClipboardSequenceNumber() -> u32;
    }

    pub fn current() -> u32 {
        unsafe { GetClipboardSequenceNumber() }
    }

    /// Returns true when the OS clipboard changed since the last acknowledged read.
    pub fn changed() -> bool {
        let now = current();
        let prev = LAST_SEQ.load(Ordering::Relaxed);
        if now == prev {
            return false;
        }
        LAST_SEQ.store(now, Ordering::Relaxed);
        true
    }

    pub fn acknowledge_current() {
        LAST_SEQ.store(current(), Ordering::Relaxed);
    }

    /// Un-acknowledge so the next poll re-reads (e.g. the clipboard was locked by another app).
    pub fn forget() {
        LAST_SEQ.store(0, Ordering::Relaxed);
    }
}

/// Counts the changes the system reports. Without reports every look counts as a change.
#[cfg(not(windows))]
mod clipboard_seq {
    use std::sync::atomic::{AtomicU32, Ordering};

    static CHANGES: AtomicU32 = AtomicU32::new(1);
    static SEEN: AtomicU32 = AtomicU32::new(0);

    pub fn reports_changes() -> bool {
        super::LISTENING.load(Ordering::SeqCst)
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn count_change() {
        CHANGES.fetch_add(1, Ordering::SeqCst);
    }

    pub fn current() -> u32 {
        CHANGES.load(Ordering::SeqCst)
    }

    pub fn changed() -> bool {
        let now = current();
        SEEN.swap(now, Ordering::SeqCst) != now || !reports_changes()
    }

    pub fn acknowledge_current() {
        SEEN.store(current(), Ordering::SeqCst);
    }

    pub fn forget() {
        SEEN.store(0, Ordering::SeqCst);
    }
}

/// Run a SnipClip-originated clipboard write and mark its result as already seen.
/// The time-based suppression alone only delays it: once it ends the monitor would vault our
/// own write (e.g. a pasted GIF's path).
///
/// One at a time, or two pastes in a row would mix. Never call it on the main thread: a paste
/// waits for that thread.
pub fn ignore_own_writes<T>(write: impl FnOnce() -> T) -> T {
    static WRITING: parking_lot::ReentrantMutex<()> = parking_lot::ReentrantMutex::new(());
    let _writing = WRITING.lock();
    let before = clipboard_seq::current();
    let out = write();
    if clipboard_seq::current() != before {
        clipboard_seq::acknowledge_current();
    }
    out
}

/// Changes with every write to the clipboard, so equal numbers mean the same content.
pub fn change_number() -> u32 {
    clipboard_seq::current()
}

/// Wakes the monitor: the clipboard changed, or it has something else to do.
static WAKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

fn wake_monitor() {
    *WAKE.0.lock() = true;
    WAKE.1.notify_one();
}

fn wait_for_wake(timeout: Duration) {
    let mut woken = WAKE.0.lock();
    if !*woken {
        WAKE.1.wait_for(&mut woken, timeout);
    }
    *woken = false;
}

/// What is on the clipboard now, and which app put it there.
enum Reading {
    Private,
    Content {
        text: Option<String>,
        image: Option<ImageData<'static>>,
        source_app: Option<String>,
    },
}

/// Read content, privacy marks and owner as one: if another copy arrives in between, the marks
/// would belong to a different copy than the content, so start over.
fn read_clipboard() -> Result<Reading, String> {
    let mut attempt = 0;
    loop {
        let seq = clipboard_seq::current();
        if clipboard_is_private()? {
            return Ok(Reading::Private);
        }
        let (text, image) = read_clipboard_snapshot()?;
        let source_app = clipboard_source_process();
        if clipboard_is_private()? {
            return Ok(Reading::Private);
        }
        attempt += 1;
        // Office apps only fill the clipboard when it is read, which counts as a change too
        if clipboard_seq::current() == seq || attempt == 3 {
            return Ok(Reading::Content { text, image, source_app });
        }
    }
}

#[cfg(target_os = "linux")]
fn clipboard_is_private() -> Result<bool, String> {
    Ok(crate::linux::clipboard_is_private())
}

#[cfg(not(any(windows, target_os = "linux")))]
fn clipboard_is_private() -> Result<bool, String> {
    Ok(false)
}

#[cfg(windows)]
fn clipboard_is_private() -> Result<bool, String> {
    use windows::core::HSTRING;
    use windows::Win32::System::DataExchange::{
        IsClipboardFormatAvailable, RegisterClipboardFormatW,
    };
    let id = |name: &str| unsafe { RegisterClipboardFormatW(&HSTRING::from(name)) };
    let mut locked = None;
    let private = crate::clip_privacy::marked_private(
        |name| unsafe { IsClipboardFormatAvailable(id(name)) }.is_ok(),
        || match read_clipboard_dword(id(crate::clip_privacy::HISTORY_FORMAT)) {
            Ok(value) => value,
            Err(e) => {
                locked = Some(e);
                None
            }
        },
    );
    locked.map_or(Ok(private), Err)
}

/// Err when the clipboard could not be opened, None when the value is missing or too short.
#[cfg(windows)]
fn read_clipboard_dword(format: u32) -> Result<Option<u32>, String> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    let _guard = clipboard_lock().lock();
    unsafe {
        OpenClipboard(None).map_err(|e| e.to_string())?;
        let value = GetClipboardData(format).ok().and_then(|handle| {
            let memory = HGLOBAL(handle.0);
            if GlobalSize(memory) < 4 {
                return None;
            }
            let ptr = GlobalLock(memory) as *const u32;
            if ptr.is_null() {
                return None;
            }
            let value = ptr.read_unaligned();
            let _ = GlobalUnlock(memory);
            Some(value)
        });
        let _ = CloseClipboard();
        Ok(value)
    }
}

/// Have Windows report every clipboard change, so two quick copies are both seen.
#[cfg(windows)]
fn listen_for_changes() {
    use windows::core::w;
    use windows::Win32::System::DataExchange::AddClipboardFormatListener;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, GetMessageW, HWND_MESSAGE, MSG, WINDOW_EX_STYLE, WINDOW_STYLE,
        WM_CLIPBOARDUPDATE,
    };
    thread::spawn(|| unsafe {
        // Never shown: it only receives the notifications
        let window = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("SnipClip clipboard"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        ) {
            Ok(window) => window,
            Err(e) => return eprintln!("clipboard notifications unavailable: {e}"),
        };
        if let Err(e) = AddClipboardFormatListener(window) {
            return eprintln!("clipboard notifications unavailable: {e}");
        }
        LISTENING.store(true, Ordering::SeqCst);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if msg.message == WM_CLIPBOARDUPDATE {
                wake_monitor();
            }
        }
        LISTENING.store(false, Ordering::SeqCst);
    });
}

#[cfg(target_os = "linux")]
fn listen_for_changes() {
    thread::spawn(|| {
        let ended = crate::linux::watch_clipboard(
            || LISTENING.store(true, Ordering::SeqCst),
            || {
                clipboard_seq::count_change();
                wake_monitor();
            },
        );
        LISTENING.store(false, Ordering::SeqCst);
        if let Err(e) = ended {
            eprintln!("checking the clipboard regularly instead: {e}");
        }
    });
}

#[cfg(not(any(windows, target_os = "linux")))]
fn listen_for_changes() {}

pub fn start_monitor(app: AppHandle) {
    if MONITORING.swap(true, Ordering::SeqCst) {
        return;
    }

    if let Some(db) = app.try_state::<Arc<Database>>() {
        if let Ok(settings) = db.get_settings() {
            apply_settings(&settings);
        }
    }

    listen_for_changes();
    thread::spawn(move || {
        let mut seen = Seen::default();
        let mut failures = 0;

        while MONITORING.load(Ordering::SeqCst) {
            if RESYNC_SEEN.swap(false, Ordering::SeqCst) {
                // Align with OS clipboard without writing into the vault again.
                if let Ok((text, image)) = read_clipboard_snapshot() {
                    let now = Instant::now();
                    if let Some(text) = text {
                        seen.is_repeat_text(&text, now);
                    }
                    if let Some(img) = image {
                        seen.is_repeat_image(image_content_hash(&img), now);
                    }
                }
                clipboard_seq::acknowledge_current();
            }

            if is_suppressed() {
                thread::sleep(Duration::from_millis(100));
                continue;
            }

            let db = match app.try_state::<Arc<Database>>() {
                Some(d) => d.clone(),
                None => {
                    wait_for_wake(poll_interval());
                    continue;
                }
            };

            if !clipboard_seq::changed() {
                wait_for_wake(poll_interval());
                continue;
            }

            match read_clipboard() {
                Ok(Reading::Private) => {}
                Ok(Reading::Content {
                    text,
                    image,
                    source_app,
                }) => {
                    let skip_insert = should_skip_insert(source_app.as_deref());
                    process_clipboard_snapshot(
                        &app, &db, text, image, source_app, &mut seen, skip_insert,
                    );
                }
                Err(e) => {
                    // Another app holds the clipboard: try again instead of losing this copy
                    failures += 1;
                    if failures == 10 {
                        eprintln!("clipboard still locked by another app: {e}");
                    }
                    clipboard_seq::forget();
                    thread::sleep(retry_delay(failures));
                    continue;
                }
            }
            failures = 0;

            if !clipboard_seq::reports_changes() {
                wait_for_wake(poll_interval());
            }
        }
    });
}

pub fn stop_monitor() {
    MONITORING.store(false, Ordering::SeqCst);
}

pub fn write_text_to_clipboard(text: &str) -> Result<(), String> {
    suppress_monitor(800);
    let owned = text.to_string();
    with_clipboard_retry(move |c| c.set_text(owned.clone()))
}

/// Put real file objects on the clipboard (CF_HDROP on Windows) so Discord/Explorer paste the file.
pub fn write_files_to_clipboard(paths: &[std::path::PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Err("no files to copy".into());
    }
    for path in paths {
        if !path.is_file() {
            return Err(format!("file not found: {}", path.display()));
        }
    }

    suppress_monitor(1200);

    #[cfg(windows)]
    {
        return write_hdrop_files(paths);
    }

    #[cfg(not(windows))]
    {
        let joined = paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("\n");
        write_text_to_clipboard(&joined)
    }
}

#[cfg(windows)]
fn write_hdrop_files(paths: &[std::path::PathBuf]) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{HANDLE, HWND};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT};
    use windows::Win32::UI::Shell::DROPFILES;

    let mut file_blob: Vec<u16> = Vec::new();
    for path in paths {
        let absolute = path
            .canonicalize()
            .unwrap_or_else(|_| path.to_path_buf());
        // canonicalize on Windows prefixes \\?\ — strip for apps that dislike it
        let display = absolute.to_string_lossy();
        let cleaned = display
            .strip_prefix(r"\\?\")
            .unwrap_or(display.as_ref())
            .to_string();
        file_blob.extend(std::ffi::OsString::from(cleaned).encode_wide());
        file_blob.push(0);
    }
    file_blob.push(0); // double-null terminator

    let dropfiles_size = std::mem::size_of::<DROPFILES>();
    let total = dropfiles_size + file_blob.len() * 2;

    // building a DROPFILES + wide path list so CF_HDROP paste attaches the real media file
    unsafe {
        let hdrop = GlobalAlloc(GMEM_MOVEABLE, total)
            .map_err(|e| format!("GlobalAlloc CF_HDROP failed: {e}"))?;
        if hdrop.0.is_null() {
            return Err("GlobalAlloc returned null for CF_HDROP".into());
        }
        let ptr = GlobalLock(hdrop) as *mut u8;
        if ptr.is_null() {
            return Err("GlobalLock failed for CF_HDROP".into());
        }

        let header = DROPFILES {
            pFiles: dropfiles_size as u32,
            pt: windows::Win32::Foundation::POINT { x: 0, y: 0 },
            fNC: windows::Win32::Foundation::FALSE,
            fWide: windows::Win32::Foundation::TRUE,
        };
        std::ptr::write(ptr as *mut DROPFILES, header);
        std::ptr::copy_nonoverlapping(
            file_blob.as_ptr() as *const u8,
            ptr.add(dropfiles_size),
            file_blob.len() * 2,
        );
        let _ = GlobalUnlock(hdrop);

        // Also offer Unicode text path for editors that only accept text
        let text = paths[0]
            .canonicalize()
            .unwrap_or_else(|_| paths[0].to_path_buf());
        let text_s = text.to_string_lossy();
        let text_clean = text_s
            .strip_prefix(r"\\?\")
            .unwrap_or(text_s.as_ref());
        let text_wide: Vec<u16> = std::ffi::OsString::from(text_clean)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let text_bytes = text_wide.len() * 2;
        let htext = GlobalAlloc(GMEM_MOVEABLE, text_bytes)
            .map_err(|e| format!("GlobalAlloc CF_UNICODETEXT failed: {e}"))?;
        let tptr = GlobalLock(htext) as *mut u16;
        if tptr.is_null() {
            return Err("GlobalLock failed for CF_UNICODETEXT".into());
        }
        std::ptr::copy_nonoverlapping(text_wide.as_ptr(), tptr, text_wide.len());
        let _ = GlobalUnlock(htext);

        let _guard = clipboard_lock().lock();
        let mut last_err = String::new();
        for _ in 0..RETRIES {
            match OpenClipboard(Some(HWND::default())) {
                Ok(()) => {
                    let _ = EmptyClipboard();
                    if SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(hdrop.0))).is_err() {
                        let _ = CloseClipboard();
                        last_err = "SetClipboardData(CF_HDROP) failed".into();
                        thread::sleep(Duration::from_millis(RETRY_DELAY_MS));
                        continue;
                    }
                    // Ownership of hdrop transferred to the clipboard on success
                    let _ = SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(htext.0)));
                    let _ = CloseClipboard();
                    return Ok(());
                }
                Err(e) => {
                    last_err = e.to_string();
                    thread::sleep(Duration::from_millis(RETRY_DELAY_MS));
                }
            }
        }
        Err(format!("OpenClipboard failed after retries: {last_err}"))
    }
}

pub fn write_image_to_clipboard(data_url: &str) -> Result<(), String> {
    let b64 = data_url
        .strip_prefix("data:image/png;base64,")
        .or_else(|| data_url.strip_prefix("data:image/jpeg;base64,"))
        .unwrap_or(data_url);
    let bytes = B64.decode(b64).map_err(|e| e.to_string())?;

    suppress_monitor(800);
    let img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let raw = rgba.into_raw();

    suppress_monitor(800);
    with_clipboard_retry(move |c| {
        c.set_image(ImageData {
            width: w as usize,
            height: h as usize,
            bytes: std::borrow::Cow::Owned(raw.clone()),
        })
    })
}

#[allow(dead_code)]
pub fn encode_rgba_png_b64(width: u32, height: u32, pixels: &[u8]) -> Result<String, String> {
    let img: ImageBuffer<image::Rgba<u8>, _> =
        ImageBuffer::from_raw(width, height, pixels.to_vec())
            .ok_or_else(|| "invalid image buffer".to_string())?;
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(B64.encode(buf.into_inner()))
}

/// Executable name of the process that currently owns the clipboard (Windows).
/// Wayland/X11 do not expose a reliable clipboard owner, so this is `None` elsewhere.
fn clipboard_source_process() -> Option<String> {
    #[cfg(windows)]
    {
        win_clip_owner::process_name()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(windows)]
mod win_clip_owner {
    use std::os::windows::ffi::OsStringExt;

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    #[link(name = "user32")]
    extern "system" {
        fn GetClipboardOwner() -> isize;
        fn GetForegroundWindow() -> isize;
        fn GetWindowThreadProcessId(hwnd: isize, lpdw_process_id: *mut u32) -> u32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        fn CloseHandle(handle: isize) -> i32;
        fn QueryFullProcessImageNameW(
            handle: isize,
            flags: u32,
            exe_name: *mut u16,
            size: *mut u32,
        ) -> i32;
    }

    pub fn process_name() -> Option<String> {
        unsafe {
            let mut hwnd = GetClipboardOwner();
            if hwnd == 0 {
                hwnd = GetForegroundWindow();
            }
            if hwnd == 0 {
                return None;
            }
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == 0 {
                return None;
            }
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle == 0 {
                return None;
            }
            let mut buf = [0u16; 260];
            let mut size = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size);
            CloseHandle(handle);
            if ok == 0 || size == 0 {
                return None;
            }
            let path = std::ffi::OsString::from_wide(&buf[..size as usize]);
            std::path::Path::new(&path)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
        }
    }
}
