//! The library window. It is unloaded after a while hidden, and made again when asked for.
//!
//! Everything that shows, hides or messages it goes through here. Showing, hiding and unloading
//! all happen on the main thread, so it can't be unloaded just as it is being opened.

use parking_lot::Mutex;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewWindow, WebviewWindowBuilder};

pub const LABEL: &str = "main";

/// Coming back within this time is instant.
const KEEP_HIDDEN: Duration = Duration::from_secs(5 * 60);

/// The last thing asked for, which decides if a window that took a moment to make is shown.
static WANTED: AtomicBool = AtomicBool::new(false);
/// Set from the decision to unload until a new window exists.
static UNLOADED: AtomicBool = AtomicBool::new(false);
static MAKING: AtomicBool = AtomicBool::new(false);
/// The page has nothing open that would be lost. Said by the page itself.
static NOTHING_OPEN: AtomicBool = AtomicBool::new(false);
static PLACE: Mutex<Option<Place>> = Mutex::new(None);

#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    maximized: bool,
}

impl Place {
    /// Enough of the title bar is on one of the screens (x, y, width, height) to grab it.
    fn reachable(&self, screens: &[(i32, i32, u32, u32)]) -> bool {
        let middle = self.x + self.width as i32 / 2;
        screens.iter().any(|&(x, y, w, h)| {
            middle >= x && middle < x + w as i32 && self.y >= y - 8 && self.y < y + h as i32 - 40
        })
    }
}

/// Minimized it has no place of its own, and maximized it keeps the size to go back to.
fn remember(place: &mut Option<Place>, now: Place, minimized: bool) {
    if minimized {
        return;
    }
    *place = Some(match *place {
        Some(before) if now.maximized => Place { width: before.width, height: before.height, ..now },
        _ => now,
    });
}

/// A new window is empty until its page has the first clips, so it stays hidden till then.
struct Page {
    made: Instant,
    drawn: bool,
}

/// A page that never says it is ready is shown anyway.
const PATIENCE: Duration = Duration::from_secs(3);

impl Page {
    fn can_be_shown(&self, now: Instant) -> bool {
        self.drawn || now.duration_since(self.made) >= PATIENCE
    }
}

static PAGE: Mutex<Option<Page>> = Mutex::new(None);

/// The page calls this when it has something to show.
#[tauri::command]
pub fn library_drawn(app: AppHandle) {
    if let Some(page) = PAGE.lock().as_mut() {
        page.drawn = true;
    }
    show_new(&app);
}

/// Shows a window that waited for its page. One already on screen is left alone, so this never
/// takes the focus from another app.
fn show_new(app: &AppHandle) {
    let on_main = app.clone();
    let _ = app.run_on_main_thread(move || {
        if !is_on_screen(&on_main) {
            show_now(&on_main);
        }
    });
}

fn window(app: &AppHandle) -> Option<WebviewWindow> {
    if UNLOADED.load(Ordering::SeqCst) {
        return None;
    }
    app.get_webview_window(LABEL)
}

pub fn is_on_screen(app: &AppHandle) -> bool {
    window(app).is_some_and(|w| w.is_visible().unwrap_or(false))
}

fn sync_visible(app: &AppHandle) {
    let visible = window(app)
        .is_some_and(|w| w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(false));
    crate::clipboard::set_main_ui_visible(visible);
}

pub fn show(app: &AppHandle) {
    WANTED.store(true, Ordering::SeqCst);
    let on_main = app.clone();
    let _ = app.run_on_main_thread(move || show_now(&on_main));
}

fn show_now(app: &AppHandle) {
    if !WANTED.load(Ordering::SeqCst) {
        return;
    }
    if let Some(win) = window(app) {
        if PAGE.lock().as_ref().is_some_and(|page| !page.can_be_shown(Instant::now())) {
            return; // `show_new` will
        }
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
        sync_visible(app);
    } else if !MAKING.swap(true, Ordering::SeqCst) {
        // a window can't be made on the main thread
        let app = app.clone();
        std::thread::spawn(move || {
            let made = make_again(&app);
            MAKING.store(false, Ordering::SeqCst);
            match made {
                Ok(()) => {
                    let on_main = app.clone();
                    let _ = app.run_on_main_thread(move || show_now(&on_main));
                }
                Err(e) => eprintln!("library window: {e}"),
            }
        });
    }
}

/// Call when it was moved or resized.
pub fn placed(app: &AppHandle) {
    let Some(win) = window(app).filter(|w| w.is_visible().unwrap_or(false)) else {
        return;
    };
    if let (Ok(at), Ok(size)) = (win.outer_position(), win.inner_size()) {
        let now = Place {
            x: at.x,
            y: at.y,
            width: size.width,
            height: size.height,
            maximized: win.is_maximized().unwrap_or(false),
        };
        let minimized = win.is_minimized().unwrap_or(false);
        remember(&mut PLACE.lock(), now, minimized);
    }
}

pub fn hide(app: &AppHandle) {
    WANTED.store(false, Ordering::SeqCst);
    let on_main = app.clone();
    let _ = app.run_on_main_thread(move || {
        if WANTED.load(Ordering::SeqCst) {
            return;
        }
        if let Some(win) = window(&on_main) {
            let _ = win.hide();
        }
        sync_visible(&on_main);
    });
}

fn make_again(app: &AppHandle) -> Result<(), String> {
    // the old one may still be closing
    for _ in 0..100 {
        if app.get_webview_window(LABEL).is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let win = build(app).map_err(|e| e.to_string())?;
    // copied out first: moving the window below calls `placed`, which needs the lock
    let place = *PLACE.lock();
    if let Some(place) = place {
        let screens: Vec<_> = win
            .available_monitors()
            .unwrap_or_default()
            .iter()
            .map(|m| (m.position().x, m.position().y, m.size().width, m.size().height))
            .collect();
        if place.reachable(&screens) {
            let _ = win.set_position(PhysicalPosition::new(place.x, place.y));
            let _ = win.set_size(PhysicalSize::new(place.width, place.height));
            if place.maximized {
                let _ = win.maximize();
            }
        }
    }
    UNLOADED.store(false, Ordering::SeqCst);
    if let Some(db) = app.try_state::<Arc<crate::db::Database>>() {
        crate::themes::sync_window_backgrounds(app, &db.get_settings().unwrap_or_default());
    }
    Ok(())
}

/// Transparency is needed for Mica / Acrylic and stays Windows-only: WebKitGTK can draw a blank
/// transparent window. Made hidden, see [`Page`].
pub fn build(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let mut config = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == LABEL)
        .cloned()
        .ok_or(tauri::Error::WindowNotFound)?;
    config.transparent = cfg!(windows);
    config.visible = false;
    NOTHING_OPEN.store(false, Ordering::SeqCst);
    *PAGE.lock() = Some(Page { made: Instant::now(), drawn: false });
    let waiting = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(PATIENCE);
        show_new(&waiting);
    });
    WebviewWindowBuilder::from_config(app, &config)?.build()
}

/// Sends an event to the library, or keeps it until its page is there.
pub fn tell(app: &AppHandle, event: &str, payload: Value) {
    crate::windows_on_demand::post(LABEL, json!({ "event": event, "payload": payload }), |_| {
        let _ = app.emit_to(LABEL, event, payload.clone());
    });
}

/// For other windows: opens the library and has it act.
#[tauri::command]
pub fn open_in_library(app: AppHandle, event: String, payload: Value) -> Result<(), String> {
    if !["open-settings", "open-screenshot-editor"].contains(&event.as_str()) {
        return Err(format!("the library has no {event}"));
    }
    crate::paste::capture_target_now(&app);
    tell(&app, &event, payload);
    show(&app);
    Ok(())
}

#[tauri::command]
pub fn library_has_nothing_open(nothing: bool) {
    NOTHING_OPEN.store(nothing, Ordering::SeqCst);
}

fn can_unload(hidden_for: Duration, nothing_open: bool) -> bool {
    nothing_open && hidden_for >= KEEP_HIDDEN
}

/// Called every few seconds. `hidden_since` is the caller's to keep between calls.
pub fn unload_if_unused(app: &AppHandle, hidden_since: &mut Option<Instant>) {
    // minimized counts as open: it is in the taskbar
    let hidden = window(app).is_some_and(|w| !w.is_visible().unwrap_or(true));
    if !hidden {
        *hidden_since = None;
        return;
    }
    let since = *hidden_since.get_or_insert_with(Instant::now);
    if !can_unload(since.elapsed(), NOTHING_OPEN.load(Ordering::SeqCst)) {
        return;
    }
    *hidden_since = None;
    let on_main = app.clone();
    let _ = app.run_on_main_thread(move || unload(&on_main));
}

fn unload(app: &AppHandle) {
    let Some(win) = window(app) else { return };
    // it may have been opened since the check
    if WANTED.load(Ordering::SeqCst)
        || win.is_visible().unwrap_or(true)
        || !NOTHING_OPEN.load(Ordering::SeqCst)
    {
        return;
    }
    UNLOADED.store(true, Ordering::SeqCst);
    crate::windows_on_demand::forget(LABEL);
    if win.destroy().is_err() {
        UNLOADED.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_only_unloaded_after_a_while_and_with_nothing_open() {
        assert!(can_unload(KEEP_HIDDEN, true));
        assert!(!can_unload(KEEP_HIDDEN - Duration::from_secs(1), true));
        assert!(!can_unload(KEEP_HIDDEN * 100, false), "an open edit is never thrown away");
    }

    #[test]
    fn it_is_shown_once_drawn_or_after_a_while_without_an_answer() {
        let made = Instant::now();
        let mut page = Page { made, drawn: false };
        assert!(!page.can_be_shown(made + PATIENCE / 2), "it would be empty");
        assert!(page.can_be_shown(made + PATIENCE), "it must never stay hidden");
        page.drawn = true;
        assert!(page.can_be_shown(made));
    }

    #[test]
    fn its_place_survives_minimizing_and_maximizing() {
        let normal = Place { x: 300, y: 200, width: 1200, height: 800, maximized: false };
        let mut place = None;
        remember(&mut place, normal, false);
        // Windows puts a minimized window at -32000 with the size of its title bar
        remember(&mut place, Place { x: -32000, y: -32000, width: 144, height: 19, maximized: false }, true);
        assert_eq!(place, Some(normal));
        // on another screen: it comes back there, and at its own size once restored
        remember(&mut place, Place { x: 2552, y: -8, width: 1936, height: 1056, maximized: true }, false);
        assert_eq!(place, Some(Place { x: 2552, y: -8, width: 1200, height: 800, maximized: true }));
        remember(&mut place, normal, false);
        assert_eq!(place, Some(normal));
    }

    #[test]
    fn it_comes_back_where_it_was_unless_that_screen_is_gone() {
        let main = (0, 0, 2560, 1440);
        let left = (-1050, -200, 1050, 1680);
        let place = Place { x: -1000, y: 100, width: 960, height: 660, maximized: false };
        assert!(place.reachable(&[main, left]));
        assert!(!place.reachable(&[main]));
        // a maximized window sits a few pixels outside its screen
        assert!(Place { x: -8, y: -8, width: 2576, height: 1400, maximized: true }.reachable(&[main]));
        assert!(!Place { x: 100, y: 1430, width: 960, height: 660, maximized: false }.reachable(&[main]));
    }
}
