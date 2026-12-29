//! Keeps hidden windows from holding memory.
//!
//! Every window is a web page with a browser process of its own. All seven used to be loaded
//! from start to finish, which was 761 of the 817 MB SnipClip used while doing nothing.
//!
//! The ones made by [`get`] now exist only while used. [`ALWAYS_LOADED`] have to appear at once, so
//! they stay loaded, but the browser engine is told to give back what it can. All are
//! `"create": false` in tauri.conf.json, else Tauri makes them before the library window.

use parking_lot::Mutex;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow, WebviewWindowBuilder};

/// They have to appear the moment they are asked for.
const ALWAYS_LOADED: [&str; 2] = ["command_palette", "snipper"];

/// Long enough that a few screenshots or clips in a row share one window.
const KEEP_HIDDEN: Duration = Duration::from_secs(60);
const CHECK_EVERY: Duration = Duration::from_secs(5);

/// When each window was last asked for. Held while one is made or removed, so a window can't
/// disappear between being asked for and being shown. Never lock it on the main thread: making
/// a window waits for that thread.
static USED: Mutex<Vec<(&'static str, Instant)>> = Mutex::new(Vec::new());

/// Called at the start, after the library window: that is the one the user waits for.
pub fn make_always_loaded(app: &AppHandle) -> tauri::Result<()> {
    for label in ALWAYS_LOADED {
        make(app, label)?;
    }
    Ok(())
}

fn make(app: &AppHandle, label: &str) -> tauri::Result<WebviewWindow> {
    let windows = &app.config().app.windows;
    let config = windows.iter().find(|w| w.label == label).ok_or(tauri::Error::WindowNotFound)?;
    WebviewWindowBuilder::from_config(app, config)?.build()
}

/// The window, made first if needed. Not for the main thread, see [`USED`].
pub fn get(app: &AppHandle, label: &'static str) -> Result<WebviewWindow, String> {
    let mut used = USED.lock();
    used.retain(|(l, _)| *l != label);
    used.push((label, Instant::now()));
    if let Some(win) = app.get_webview_window(label) {
        return Ok(win);
    }
    make(app, label).map_err(|e| format!("window {label}: {e}"))
}

// ---------------------------------------------------------------- messages to a new window

/// What each new page should show, until it is loaded and asks. Events sent before that are lost.
/// `None` once it has asked: from then on events reach it.
#[derive(Default)]
struct Mailboxes(HashMap<String, Option<Value>>);

impl Mailboxes {
    /// Returns the message if it can be sent as an event now, else keeps it. Only the newest
    /// counts: each says everything the page has to show.
    fn post(&mut self, label: &str, message: Value) -> Option<Value> {
        match self.0.get_mut(label) {
            Some(None) => Some(message),
            Some(waiting) => {
                *waiting = Some(message);
                None
            }
            None => {
                self.0.insert(label.into(), Some(message));
                None
            }
        }
    }

    fn collect(&mut self, label: &str) -> Option<Value> {
        self.0.insert(label.into(), None).flatten()
    }

    fn forget(&mut self, label: &str) {
        self.0.remove(label);
    }
}

static MAIL: std::sync::LazyLock<Mutex<Mailboxes>> = std::sync::LazyLock::new(Default::default);

/// Sends `event` to a window from [`get`], or keeps it until the page is there.
pub fn send(win: &WebviewWindow, event: &str, message: impl serde::Serialize) {
    let Ok(message) = serde_json::to_value(message) else {
        return;
    };
    post(win.label(), message, |message| {
        let _ = win.emit(event, message);
    });
}

/// Calls `deliver` if the page listens, else keeps the message for it. Delivering happens while
/// locked, so an older message can't arrive after a newer one.
pub fn post(label: &str, message: Value, deliver: impl FnOnce(Value)) {
    let mut mail = MAIL.lock();
    if let Some(message) = mail.post(label, message) {
        deliver(message);
    }
}

/// The page is gone: messages wait again.
pub fn forget(label: &str) {
    MAIL.lock().forget(label);
}

/// A page calls this once it listens, and gets what it missed.
#[tauri::command]
pub fn window_ready(window: WebviewWindow) -> Option<Value> {
    MAIL.lock().collect(window.label())
}

// ---------------------------------------------------------------- giving memory back

static EXPORTS: AtomicUsize = AtomicUsize::new(0);

/// Keeps the video editor while it exports: its page still has to save the result, even if the
/// user closed the window meanwhile.
pub struct Exporting(());

impl Exporting {
    pub fn start() -> Self {
        EXPORTS.fetch_add(1, Ordering::SeqCst);
        Exporting(())
    }
}

impl Drop for Exporting {
    fn drop(&mut self) {
        let mut used = USED.lock();
        used.retain(|(l, _)| *l != "video_editor");
        used.push(("video_editor", Instant::now()));
        EXPORTS.fetch_sub(1, Ordering::SeqCst);
    }
}

fn still_working(label: &str, recording: bool, exports: usize) -> bool {
    match label {
        "recorder_bar" => recording,
        "video_editor" => exports > 0,
        _ => false,
    }
}

pub fn start_keeper(app: AppHandle) {
    let _ = std::thread::Builder::new().name("window-keeper".into()).spawn(move || {
        let mut saving: Vec<String> = Vec::new();
        let mut library_hidden = None;
        loop {
            std::thread::sleep(CHECK_EVERY);
            remove_unused(&app);
            crate::library_window::unload_if_unused(&app, &mut library_hidden);
            save_memory(&app, &mut saving);
        }
    });
}

fn remove_unused(app: &AppHandle) {
    let mut used = USED.lock();
    used.retain(|(label, since)| {
        let Some(win) = app.get_webview_window(label) else {
            return false;
        };
        let busy = still_working(label, crate::recording::is_active(), EXPORTS.load(Ordering::SeqCst));
        if busy || since.elapsed() < KEEP_HIDDEN || win.is_visible().unwrap_or(true) {
            return true;
        }
        if win.destroy().is_err() {
            return true;
        }
        MAIL.lock().forget(label);
        false
    });
}

/// `saving` holds the windows already told, so each change is told once.
fn save_memory(app: &AppHandle, saving: &mut Vec<String>) {
    // a window made again starts out normal
    saving.retain(|label| app.get_webview_window(label).is_some());
    for (label, win) in app.webview_windows() {
        let hidden = !win.is_visible().unwrap_or(true);
        if hidden != saving.contains(&label) {
            set_low_memory(&win, hidden);
            if hidden {
                saving.push(label);
            } else {
                saving.retain(|l| *l != label);
            }
        }
    }
}

/// Pages keep running and events still arrive, the engine only drops caches and lets Windows
/// take back memory.
#[cfg(windows)]
fn set_low_memory(win: &WebviewWindow, low: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    };
    use windows_core_061::Interface;
    let _ = win.with_webview(move |view| unsafe {
        let level = if low {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
        } else {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
        };
        // An older WebView2 without this just stays as it was
        if let Ok(view) = view.controller().CoreWebView2().and_then(|v| v.cast::<ICoreWebView2_19>()) {
            let _ = view.SetMemoryUsageTargetLevel(level);
        }
    });
}

#[cfg(not(windows))]
fn set_low_memory(_win: &WebviewWindow, _low: bool) {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_new_page_gets_the_newest_message_exactly_once() {
        let mut mail = Mailboxes::default();
        assert_eq!(mail.post("toast", json!("saving")), None, "nobody listens yet");
        assert_eq!(mail.post("toast", json!("saved")), None);
        assert_eq!(mail.collect("toast"), Some(json!("saved")));
        assert_eq!(mail.collect("toast"), None);
        assert_eq!(mail.post("toast", json!("next")), Some(json!("next")), "now it goes as an event");
        // the window is removed and made again
        mail.forget("toast");
        assert_eq!(mail.post("toast", json!("again")), None);
        assert_eq!(mail.collect("toast"), Some(json!("again")));
    }

    #[test]
    fn a_page_without_a_message_can_still_listen() {
        let mut mail = Mailboxes::default();
        assert_eq!(mail.collect("popup"), None);
        assert_eq!(mail.post("popup", json!(1)), Some(json!(1)));
    }

    #[test]
    fn windows_that_still_work_are_kept() {
        assert!(still_working("recorder_bar", true, 0));
        assert!(!still_working("recorder_bar", false, 1));
        assert!(still_working("video_editor", false, 1));
        assert!(!still_working("video_editor", true, 0));
        assert!(!still_working("replay_toast", true, 1));
    }

    const ON_DEMAND: [&str; 4] = ["screenshot_popup", "recorder_bar", "video_editor", "replay_toast"];

    /// Tauri makes the windows without `"create": false` before SnipClip's own start, so the
    /// library would have to wait for them.
    #[test]
    fn every_window_is_made_by_snipclip_itself() {
        let config: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let windows = config["app"]["windows"].as_array().unwrap();
        assert_eq!(windows.len(), 1 + ALWAYS_LOADED.len() + ON_DEMAND.len());
        for w in windows {
            let label = w["label"].as_str().unwrap();
            assert_eq!(w["create"], json!(false), "{label}");
            assert!(label == "main" || ALWAYS_LOADED.contains(&label) || ON_DEMAND.contains(&label), "{label}");
        }
    }
}
