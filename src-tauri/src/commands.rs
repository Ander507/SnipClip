use crate::apps;
use crate::backup::{self, BackupSummary, StartupNotice};
use crate::clipboard;
use crate::db::{AppSettings, ClipboardItem, Database, ItemMeta};
use crate::hotkeys::{self, HotkeyState};
use crate::screenshot_files::SavedOriginal;
use crate::screenshot_popup::{self, ScreenshotPopupPayload};
use crate::library_window;
use crate::snip::{self, CaptureResult};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};

pub(crate) fn decode_image_data_url(data_url: &str) -> Result<Vec<u8>, String> {
    let b64 = data_url
        .strip_prefix("data:image/png;base64,")
        .or_else(|| data_url.strip_prefix("data:image/jpeg;base64,"))
        .or_else(|| data_url.strip_prefix("data:image/webp;base64,"))
        .unwrap_or(data_url);
    B64.decode(b64).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn list_items(
    db: State<'_, Arc<Database>>,
    category: Option<String>,
    query: Option<String>,
    limit: Option<i64>,
    after: Option<crate::db::Place>,
) -> Result<Vec<ClipboardItem>, String> {
    db.list_after(category.as_deref(), query.as_deref(), limit.unwrap_or(200), after.as_ref())
}

#[tauri::command(async)]
pub fn search_clipboard(
    db: State<'_, Arc<Database>>,
    query: String,
    limit: Option<u32>,
) -> Result<Vec<ClipboardItem>, String> {
    let limit = limit.unwrap_or(25).clamp(5, 100);
    db.search_clipboard(&query, limit as i64)
}

/// Thumbnails already encoded this session, keyed by (id, max edge, content length) so an
/// edited image (different payload length) misses the cache instead of serving the old pixels.
static THUMB_CACHE: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<(i64, u32, usize), String>>,
> = std::sync::OnceLock::new();

const THUMB_CACHE_MAX: usize = 400;

/// Downscaled data URL for an image / screenshot item (longest edge ≤ `max_size`).
/// The stored `preview` is only 64 px — too small for grid tiles and popup cards.
#[tauri::command]
pub async fn item_thumbnail(
    db: State<'_, Arc<Database>>,
    id: i64,
    max_size: u32,
) -> Result<Option<String>, String> {
    let db = db.inner().clone();
    let max_size = max_size.clamp(32, 1024);
    tauri::async_runtime::spawn_blocking(move || -> Result<Option<String>, String> {
        // Type and size only: a cache hit must not pull the multi-MB image out of SQLite.
        let Some((content_type, content_len)) = db.content_info(id)? else {
            return Ok(None);
        };
        if content_type != "image" && content_type != "screenshot" {
            return Ok(None);
        }
        let key = (id, max_size, content_len);
        let cache = THUMB_CACHE.get_or_init(Default::default);
        if let Some(hit) = cache.lock().map_err(|e| e.to_string())?.get(&key) {
            return Ok(Some(hit.clone()));
        }
        let Some(item) = db.get(id)? else {
            return Ok(None);
        };

        let url = encode_thumbnail(&item.content, max_size)?;
        let mut map = cache.lock().map_err(|e| e.to_string())?;
        if map.len() >= THUMB_CACHE_MAX {
            map.clear();
        }
        map.insert(key, url.clone());
        Ok(Some(url))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Decode a full image data URL, shrink it to fit `max_size`, and re-encode —
/// JPEG when fully opaque (much smaller), PNG when any pixel is translucent.
fn encode_thumbnail(data_url: &str, max_size: u32) -> Result<String, String> {
    use image::codecs::jpeg::JpegEncoder;
    use image::imageops::FilterType;
    use std::io::Cursor;

    let bytes = decode_image_data_url(data_url)?;
    let img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
    let (w, h) = (img.width(), img.height());
    let small = if w.max(h) > max_size {
        // Fit the longest edge; never upscale
        let scale = max_size as f64 / w.max(h) as f64;
        let tw = ((w as f64 * scale).round() as u32).max(1);
        let th = ((h as f64 * scale).round() as u32).max(1);
        img.resize_exact(tw, th, FilterType::Triangle)
    } else {
        img
    };

    let rgba = small.to_rgba8();
    let opaque = rgba.pixels().all(|p| p.0[3] == 255);
    let mut buf = Cursor::new(Vec::new());
    if opaque {
        // JPEG has no alpha channel
        JpegEncoder::new_with_quality(&mut buf, 82)
            .encode_image(&small.to_rgb8())
            .map_err(|e| e.to_string())?;
        Ok(format!(
            "data:image/jpeg;base64,{}",
            B64.encode(buf.into_inner())
        ))
    } else {
        rgba.write_to(&mut buf, image::ImageFormat::Png)
            .map_err(|e| e.to_string())?;
        Ok(format!("data:image/png;base64,{}", B64.encode(buf.into_inner())))
    }
}

#[tauri::command]
pub fn hide_command_palette(app: AppHandle) -> Result<(), String> {
    crate::command_palette::hide_command_palette(&app)
}

#[tauri::command(async)]
pub fn paste_item(
    app: AppHandle,
    db: State<'_, Arc<Database>>,
    id: i64,
    mode: Option<crate::paste::PasteMode>,
    transform: Option<crate::transform::TransformKind>,
) -> Result<crate::paste::PasteResult, String> {
    paste_items(app, db, vec![id], mode, transform, None)
}

/// The app Enter would paste into (title, exe, short name), or None when nothing safe is
/// tracked: the window is gone, hidden, one of ours, or the desktop / taskbar.
#[tauri::command(async)]
pub fn paste_target_info(app: AppHandle) -> Option<crate::paste::PasteTargetInfo> {
    crate::paste::paste_target_info(&app)
}

/// Paste several clips at once — merged into one paste, or walked through
/// form fields with Tab / Enter between them.
#[tauri::command(async)]
pub fn paste_items(
    app: AppHandle,
    db: State<'_, Arc<Database>>,
    ids: Vec<i64>,
    mode: Option<crate::paste::PasteMode>,
    transform: Option<crate::transform::TransformKind>,
    field_key: Option<crate::paste::FieldKey>,
) -> Result<crate::paste::PasteResult, String> {
    let mut items = Vec::with_capacity(ids.len());
    for id in &ids {
        items.push(db.get(*id)?.ok_or_else(|| "item not found".to_string())?);
    }
    let settings = db.get_settings().unwrap_or_default();
    let mut mode = mode.unwrap_or_default();
    // Opt-in: without this, never synthesize Ctrl+V / type-out into another app
    if !settings.direct_paste_enabled && mode != crate::paste::PasteMode::CopyOnly {
        mode = crate::paste::PasteMode::CopyOnly;
    }
    // Our own clipboard write must not come back as a duplicate vault row
    let result = clipboard::ignore_own_writes(|| {
        crate::paste::paste_into_previous(
            &app,
            &items,
            mode,
            transform,
            field_key.unwrap_or_default(),
        )
    })?;
    for id in &ids {
        let _ = db.record_use(*id);
    }
    Ok(result)
}

/// One page of KLIPY GIFs — trending when `query` is empty, search otherwise.
#[tauri::command]
pub async fn klipy_gifs(
    db: State<'_, Arc<Database>>,
    query: Option<String>,
    page: Option<u32>,
) -> Result<crate::klipy::GifPage, String> {
    let db = db.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let settings = db.get_settings().unwrap_or_default();
        let key = crate::klipy::api_key(&settings)
            .ok_or_else(|| crate::klipy::ERR_KEY_MISSING.to_string())?;
        let customer_id = crate::klipy::customer_id(&db);
        crate::klipy::fetch_gifs(&key, &customer_id, query.as_deref(), page.unwrap_or(1), 30)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Download a KLIPY GIF into the local cache and return its file path (for `paste_file`).
#[tauri::command]
pub async fn prepare_gif(app: AppHandle, url: String, slug: String) -> Result<String, String> {
    let path = tauri::async_runtime::spawn_blocking(move || {
        crate::klipy::download_gif(&app, &url, &slug)
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(path.to_string_lossy().into_owned())
}

/// Paste a cached GIF as a real file (CF_HDROP) into the previous app. Never touches the vault.
#[tauri::command(async)]
pub fn paste_file(
    app: AppHandle,
    db: State<'_, Arc<Database>>,
    path: String,
    mode: Option<crate::paste::PasteMode>,
) -> Result<crate::paste::PasteResult, String> {
    let file = crate::klipy::resolve_cached_gif(&app, &path)?;
    let item = ClipboardItem {
        content_type: "gif".into(),
        content: file.to_string_lossy().into_owned(),
        ..Default::default()
    };
    paste_unsaved(&app, &db, item, mode)
}

/// Paste ad-hoc text (emoji / kaomoji / symbols) into the previous app. Never touches the vault.
#[tauri::command(async)]
pub fn paste_text(
    app: AppHandle,
    db: State<'_, Arc<Database>>,
    text: String,
    mode: Option<crate::paste::PasteMode>,
) -> Result<crate::paste::PasteResult, String> {
    // whitespace-only is allowed — the symbol picker has em spaces and the like
    if text.is_empty() {
        return Err("Nothing to paste".into());
    }
    if text.chars().count() > 10_000 {
        return Err("Text is too long to paste (10,000 characters max)".into());
    }
    let item = ClipboardItem {
        content_type: "text".into(),
        content: text,
        ..Default::default()
    };
    paste_unsaved(&app, &db, item, mode)
}

/// Shared tail of paste_file / paste_text: same opt-in gate as paste_items, and the
/// staged clipboard write is marked as seen so the monitor never vaults it.
fn paste_unsaved(
    app: &AppHandle,
    db: &Database,
    item: ClipboardItem,
    mode: Option<crate::paste::PasteMode>,
) -> Result<crate::paste::PasteResult, String> {
    let settings = db.get_settings().unwrap_or_default();
    let mut mode = mode.unwrap_or_default();
    // Opt-in: without this, never synthesize Ctrl+V / type-out into another app
    if !settings.direct_paste_enabled && mode != crate::paste::PasteMode::CopyOnly {
        mode = crate::paste::PasteMode::CopyOnly;
    }
    clipboard::ignore_own_writes(|| {
        crate::paste::paste_into_previous(
            app,
            &[item],
            mode,
            None,
            crate::paste::FieldKey::None,
        )
    })
}

/// Transform bar contents for a clip — content-aware hits first.
#[tauri::command(async)]
pub fn transform_options(
    db: State<'_, Arc<Database>>,
    id: i64,
) -> Result<Vec<crate::transform::TransformOption>, String> {
    let item = db.get(id)?.ok_or_else(|| "item not found".to_string())?;
    Ok(crate::transform::options_for(&item.content))
}

/// Live preview of a transform without touching the clipboard.
#[tauri::command(async)]
pub fn transform_preview(
    db: State<'_, Arc<Database>>,
    id: i64,
    transform: crate::transform::TransformKind,
) -> Result<String, String> {
    let item = db.get(id)?.ok_or_else(|| "item not found".to_string())?;
    crate::transform::apply(transform, &item.content)
}

#[tauri::command(async)]
pub fn get_item(db: State<'_, Arc<Database>>, id: i64) -> Result<Option<ClipboardItem>, String> {
    // Full content - list / search / event payloads are capped, this is the by-id fetch.
    db.get(id)
}

#[tauri::command(async)]
pub fn toggle_pin(db: State<'_, Arc<Database>>, id: i64) -> Result<bool, String> {
    db.toggle_pin(id)
}

/// It is gone from the library file at once. `undo_delete_item` can bring it back for as long
/// as the window offers Undo.
#[tauri::command]
pub async fn delete_item(db: State<'_, Arc<Database>>, id: i64) -> Result<(), String> {
    let db = db.inner().clone();
    blocking(move || {
        let serial = db.delete_with_undo(id)?;
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(8));
            db.forget_deleted(serial);
        });
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn undo_delete_item(db: State<'_, Arc<Database>>, id: i64) -> Result<bool, String> {
    let db = db.inner().clone();
    blocking(move || db.undo_delete(id)).await
}

/// "Delete file": moves a clip's file to the Recycle Bin (recoverable), then drops the
/// library entry. Plain `delete_item` only removes the entry and keeps the file.
#[tauri::command]
pub async fn delete_item_file(
    db: State<'_, Arc<Database>>,
    id: i64,
) -> Result<String, String> {
    let item = db.get(id)?.ok_or_else(|| "item not found".to_string())?;
    if !matches!(item.content_type.as_str(), "video" | "gif") {
        return Err("only clips and GIFs have a file to delete".into());
    }
    let path = std::path::PathBuf::from(&item.content);
    if path.is_file() {
        let p = path.clone();
        tauri::async_runtime::spawn_blocking(move || move_to_recycle_bin(&p))
            .await
            .map_err(|e| e.to_string())??;
    }
    db.delete(id)?;
    Ok(path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file")
        .to_string())
}

#[cfg(windows)]
fn move_to_recycle_bin(path: &std::path::Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    #[repr(C)]
    struct ShFileOpStructW {
        hwnd: isize,
        w_func: u32,
        p_from: *const u16,
        p_to: *const u16,
        f_flags: u16,
        f_any_operations_aborted: i32,
        h_name_mappings: *mut std::ffi::c_void,
        lpsz_progress_title: *const u16,
    }
    #[link(name = "shell32")]
    extern "system" {
        fn SHFileOperationW(op: *mut ShFileOpStructW) -> i32;
    }
    const FO_DELETE: u32 = 3;
    const FOF_SILENT: u16 = 0x0004;
    const FOF_NOCONFIRMATION: u16 = 0x0010;
    const FOF_ALLOWUNDO: u16 = 0x0040;
    const FOF_NOERRORUI: u16 = 0x0400;

    // pFrom is a list of paths, each NUL-terminated, ended by an extra NUL.
    let mut from: Vec<u16> = path.as_os_str().encode_wide().collect();
    from.extend([0, 0]);
    let mut op = ShFileOpStructW {
        hwnd: 0,
        w_func: FO_DELETE,
        p_from: from.as_ptr(),
        p_to: std::ptr::null(),
        f_flags: FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI,
        f_any_operations_aborted: 0,
        h_name_mappings: std::ptr::null_mut(),
        lpsz_progress_title: std::ptr::null(),
    };
    let code = unsafe { SHFileOperationW(&mut op) };
    if code != 0 || op.f_any_operations_aborted != 0 {
        return Err(format!(
            "couldn't move the file to the Recycle Bin (error {code:#x}) — is it open in another app?"
        ));
    }
    Ok(())
}

#[cfg(not(windows))]
fn move_to_recycle_bin(path: &std::path::Path) -> Result<(), String> {
    std::fs::remove_file(path).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn clear_history(db: State<'_, Arc<Database>>) -> Result<(), String> {
    db.clear_unpinned()?;
    // So the next distinct copy is stored (monitor no longer treats OS clipboard as "already saved").
    clipboard::resync_seen_clipboard();
    Ok(())
}

fn copy_item_to_clipboard(item: &ClipboardItem) -> Result<(), String> {
    match item.content_type.as_str() {
        "image" | "screenshot" => {
            if item.content.is_empty() {
                return Err("image data not available — try again from the vault".into());
            }
            clipboard::write_image_to_clipboard(&item.content)
        }
        "video" | "gif" => {
            let path = std::path::PathBuf::from(&item.content);
            clipboard::write_files_to_clipboard(&[path])
        }
        _ => clipboard::write_text_to_clipboard(clipboard_text_for_item(item)),
    }
}

fn clipboard_text_for_item(item: &ClipboardItem) -> &str {
    if item.content_type == "translated" {
        if let Some((translated, _)) = item.content.split_once("\n\n——— original ———\n") {
            return translated.trim();
        }
    }
    item.content.as_str()
}

/// Full item by id (never the capped list payload) - what copy / paste / transforms use.
/// The recording at `path`. The editor names files by their path, and must not be able to read,
/// copy or delete any other file: it has to be in our folder or in the library.
fn own_recording(db: &Database, recordings: &Path, path: &str) -> Result<PathBuf, String> {
    let file = Path::new(path);
    if !file.is_file() {
        return Err("The file is no longer there. It may have been moved or deleted.".into());
    }
    // Resolves `..` and links
    let real = |p: &Path| p.canonicalize().map_err(|e| e.to_string());
    let ours = real(recordings).is_ok_and(|dir| real(file).is_ok_and(|f| f.starts_with(dir)));
    if ours || db.has_recording(path)? {
        return Ok(file.to_path_buf());
    }
    Err("This is not a recording made by SnipClip".into())
}

fn check_own_recording(db: &Database, path: &str) -> Result<PathBuf, String> {
    own_recording(db, &crate::recording::recordings_dir()?, path)
}

fn load_full_item(db: &Database, id: i64) -> Result<ClipboardItem, String> {
    db.get(id)?.ok_or_else(|| "item not found".to_string())
}

#[tauri::command(async)]
pub fn copy_item(db: State<'_, Arc<Database>>, id: i64) -> Result<(), String> {
    let item = load_full_item(&db, id)?;
    clipboard::ignore_own_writes(|| copy_item_to_clipboard(&item))
}

// adding the open crate to rust so users can click links directly from their clipboard history
fn normalize_open_url(raw: &str) -> Result<String, String> {
    let mut s = raw.trim();
    if s.is_empty() {
        return Err("url is empty".into());
    }
    const TRAILING: &[char] = &['.', ',', ';', ':', '!', '?', ')', '}', ']', '\'', '"'];
    while s.ends_with(TRAILING) {
        s = &s[..s.len() - s.chars().last().unwrap().len_utf8()];
    }
    if s.starts_with("www.") {
        return Ok(format!("https://{s}"));
    }
    if s.starts_with("http://") || s.starts_with("https://") {
        return Ok(s.to_string());
    }
    Err("invalid url".into())
}

#[tauri::command(async)]
pub fn open_url(url: String) -> Result<(), String> {
    let href = normalize_open_url(&url)?;
    open::that(&href).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn update_clipboard_item(
    db: State<'_, Arc<Database>>,
    id: i64,
    content: String,
) -> Result<ClipboardItem, String> {
    // Lists stay light: the frontend refreshes the row, it never needs the full text back.
    db.update_text_content(id, &content).map(|item| item.for_event())
}

/// Hide overlay windows and wait for DWM to drop them from the desktop buffer.
fn prepare_desktop_capture(app: &AppHandle) {
    screenshot_popup::park_all_snipper_windows(app);
    // hiding the tauri overlay and sleeping 150ms so windows DWM clears it from the gpu buffer before we capture
    std::thread::sleep(std::time::Duration::from_millis(150));
}

#[tauri::command]
pub async fn capture_screen_region(
    app: AppHandle,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
) -> Result<CaptureResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        prepare_desktop_capture(&app);
        let desktop = snip::virtual_desktop_from_tauri(&app).ok();
        let origin = desktop.as_ref().map(|d| (d.x, d.y));
        // Frontend sends absolute physical coords; keep relative=false. Origin retained for future overlay-local callers.
        snip::capture_screen_region_ex(x, y, width, height, origin, false)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegionOcrResult {
    pub text: String,
    pub line_count: usize,
}

/// Capture a region, run Windows Media OCR, copy text, close overlays.
#[tauri::command]
pub async fn capture_region_ocr(
    app: AppHandle,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
) -> Result<RegionOcrResult, String> {
    let capture = {
        let app2 = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            prepare_desktop_capture(&app2);
            let desktop = snip::virtual_desktop_from_tauri(&app2).ok();
            let origin = desktop.as_ref().map(|d| (d.x, d.y));
            snip::capture_screen_region_ex(x, y, width, height, origin, false)
        })
        .await
        .map_err(|e| e.to_string())??
    };

    let data_url = capture.data_url.clone();
    let text = tauri::async_runtime::spawn_blocking(move || {
        let bytes = decode_image_data_url(&data_url)?;
        crate::ocr::ocr_png_bytes(&bytes)
    })
    .await
    .map_err(|e| e.to_string())??;

    let trimmed = text.trim().to_string();
    if trimmed.is_empty() {
        let _ = end_snip_session(&app, false);
        return Err("No text found in selection".into());
    }

    clipboard::write_text_to_clipboard(&trimmed)?;
    let line_count = trimmed.lines().filter(|l| !l.trim().is_empty()).count();
    let char_count = trimmed.chars().count();
    let _ = app.emit(
        "ocr-extracted",
        serde_json::json!({
            "lineCount": line_count,
            "charCount": char_count,
            "preview": trimmed.chars().take(80).collect::<String>(),
        }),
    );
    let _ = end_snip_session(&app, false);

    Ok(RegionOcrResult {
        text: trimmed,
        line_count,
    })
}

/// Asks where to save the picture. False if cancelled. As with every file chooser here, the
/// path never comes from the page, so a page can't write to a place of its own choice.
#[tauri::command]
pub async fn save_snip(
    window: tauri::WebviewWindow,
    data_url: String,
    default_name: String,
) -> Result<bool, String> {
    use tauri_plugin_dialog::DialogExt;
    blocking(move || {
        let chooser = window.dialog().file().set_parent(&window);
        let Some(picked) =
            chooser.add_filter("PNG", &["png"]).set_file_name(default_name).blocking_save_file()
        else {
            return Ok(false);
        };
        let path = picked.into_path().map_err(|e| e.to_string())?;
        snip::save_png_data_url(&data_url, &path).map(|()| true)
    })
    .await
}

#[tauri::command(async)]
pub fn copy_image(data_url: String) -> Result<(), String> {
    clipboard::ignore_own_writes(|| clipboard::write_image_to_clipboard(&data_url))
}

#[tauri::command(async)]
pub fn save_snip_to_vault(
    db: State<'_, Arc<Database>>,
    data_url: String,
    width: u32,
    height: u32,
) -> Result<ClipboardItem, String> {
    // Build a tiny preview thumbnail so list stays light
    let preview =
        build_thumb_preview(&data_url).unwrap_or_else(|_| format!("{width}×{height} snip"));
    db.insert_with_meta("screenshot", &data_url, &preview, &screenshot_meta(width, height))
        .map(|item| item.for_event())
}

/// Pixel size for a snip (0 = unknown → None). Snips have no clipboard source app.
fn screenshot_meta(width: u32, height: u32) -> ItemMeta {
    ItemMeta {
        source_app: None,
        width: Some(width).filter(|w| *w > 0),
        height: Some(height).filter(|h| *h > 0),
    }
}

/// The latest screenshot SnipClip put on the clipboard: its entry and the clipboard's number.
static SNIP_ON_CLIPBOARD: parking_lot::Mutex<Option<(i64, u32)>> = parking_lot::Mutex::new(None);

/// Stores an edited picture. With `hides` something was covered, so the original has to go from
/// the saved file and the clipboard too.
#[tauri::command]
pub async fn update_vault_image(
    db: State<'_, Arc<Database>>,
    id: i64,
    data_url: String,
    width: u32,
    height: u32,
    hides: bool,
) -> Result<SavedOriginal, String> {
    let db = db.inner().clone();
    blocking(move || {
        let preview =
            build_thumb_preview(&data_url).unwrap_or_else(|_| format!("{width}×{height} snip"));
        let update = || {
            db.update_image_content(
                id,
                &data_url,
                &preview,
                Some(width).filter(|w| *w > 0),
                Some(height).filter(|h| *h > 0),
            )
            .map(|_| ())
        };
        if !hides {
            update()?;
            return Ok(SavedOriginal::None);
        }
        let png = decode_image_data_url(&data_url)?;
        let dir = screenshot_popup::pictures_screenshots_dir()?;
        let saved = crate::screenshot_files::hide_in_screenshot(&db, id, &dir, &png, update);
        let copied = *SNIP_ON_CLIPBOARD.lock();
        if copied == Some((id, clipboard::change_number())) {
            clipboard::ignore_own_writes(|| clipboard::write_image_to_clipboard(&data_url))?;
            *SNIP_ON_CLIPBOARD.lock() = Some((id, clipboard::change_number()));
        }
        saved
    })
    .await
}

fn build_thumb_preview(data_url: &str) -> Result<String, String> {
    use base64::{engine::general_purpose::STANDARD as B64, Engine};
    use image::imageops;
    use std::io::Cursor;

    let b64 = data_url
        .strip_prefix("data:image/png;base64,")
        .or_else(|| data_url.strip_prefix("data:image/jpeg;base64,"))
        .ok_or_else(|| "invalid data url".to_string())?;
    let bytes = B64.decode(b64).map_err(|e| e.to_string())?;
    let img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
    let thumb = imageops::thumbnail(&img.to_rgba8(), 64, 64);
    let mut buf = Cursor::new(Vec::new());
    thumb
        .write_to(&mut buf, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "data:image/png;base64,{}",
        B64.encode(buf.into_inner())
    ))
}

pub fn toggle_main_window(app: AppHandle) -> Result<(), String> {
    if library_window::is_on_screen(&app) {
        library_window::hide(&app);
    } else {
        crate::paste::capture_target_now(&app);
        library_window::show(&app);
    }
    Ok(())
}

#[tauri::command]
pub fn show_main_window(app: AppHandle) -> Result<(), String> {
    crate::paste::capture_target_now(&app);
    library_window::show(&app);
    Ok(())
}

pub fn hide_main_window(app: AppHandle) -> Result<(), String> {
    library_window::hide(&app);
    Ok(())
}

/// Tear down the fullscreen snipper so it cannot block the desktop.
pub fn end_snip_session(app: &AppHandle, restore_main: bool) -> Result<(), String> {
    screenshot_popup::park_all_snipper_windows(app);
    if restore_main {
        show_main_window(app.clone())?;
    } else {
        hide_main_window(app.clone())?;
    }
    Ok(())
}

/// [`begin_snip`] for shortcuts and the tray, which run on the main thread.
pub fn begin_snip_in_background(app: &AppHandle, mode: Option<String>) {
    let app = app.clone();
    std::thread::spawn(move || {
        if let Err(e) = begin_snip(app, mode) {
            eprintln!("area picker failed: {e}");
        }
    });
}

/// Instant show/focus of the preloaded translucent snipper — covers all monitors.
///
/// Not for the main thread: a screen without a picker window yet gets one made here.
#[tauri::command(async)]
pub fn begin_snip(app: AppHandle, mode: Option<String>) -> Result<(), String> {
    // the record hotkey starts and stops
    if overlay_mode(mode.clone()) == "record" && crate::recording::is_active() {
        request_recorder_stop(&app);
        return Ok(());
    }
    if overlay_mode(mode.clone()) == "record" && asked_for_ffmpeg(&app) {
        return Ok(());
    }
    // Recover from a stuck overlay before starting again
    let _ = end_snip_session(&app, false);
    open_snipper(&app, overlay_mode(mode))
}

/// Without ffmpeg nothing can be recorded. Better to offer it now than after an area was chosen.
fn asked_for_ffmpeg(app: &AppHandle) -> bool {
    if cfg!(not(windows)) || crate::ffmpeg::find().is_some() {
        return false;
    }
    let _ = show_main_window(app.clone());
    library_window::tell(app, "ffmpeg-needed", serde_json::Value::Null);
    true
}

#[tauri::command(async)]
pub fn ffmpeg_status() -> crate::ffmpeg::Status {
    crate::ffmpeg::status()
}

/// Runs until ffmpeg is ready. Progress comes from `ffmpeg_status`.
#[tauri::command]
pub async fn install_ffmpeg(app: AppHandle) -> Result<(), String> {
    blocking(crate::ffmpeg::install).await?;
    // recordings cut off by a crash could not be finished without it
    if !crate::recording::is_active() {
        std::thread::spawn(move || recover_recordings(&app));
    }
    Ok(())
}

#[tauri::command]
pub fn cancel_ffmpeg_download() {
    crate::ffmpeg::cancel();
}

fn open_snipper(app: &AppHandle, mode: &str) -> Result<(), String> {
    #[cfg(not(windows))]
    if mode == "record" {
        return Err("Screen recording only works on Windows so far".into());
    }
    #[cfg(target_os = "linux")]
    if crate::linux::is_wayland() {
        let app = app.clone();
        std::thread::spawn(move || {
            if let Err(e) = snip_through_portal(&app) {
                library_window::tell(&app, "screenshot-failed", serde_json::json!({ "message": e }));
            }
        });
        return Ok(());
    }
    show_snipper_overlay(app, mode)
}

/// Wayland lets no app see the screen, so the desktop's own area picker takes the picture.
#[cfg(target_os = "linux")]
fn snip_through_portal(app: &AppHandle) -> Result<(), String> {
    let Some(path) = crate::linux::portal_screenshot()? else {
        return Ok(());
    };
    let png = std::fs::read(&path).map_err(|e| format!("could not read the screenshot: {e}"))?;
    let shot = snip::capture_result_from_png_bytes(&png, "desktop")?;
    // the desktop already saved the picture: its file stays, unless part of it gets hidden
    let done = finalize_screenshot(app.clone(), app.state(), shot.data_url, shot.width, shot.height)?;
    let db: State<'_, Arc<Database>> = app.state();
    crate::screenshot_files::link_existing(&db, done.vault_id, &path, &png)
}

/// What a second start of SnipClip asks the running one to do. Desktops without global
/// shortcuts for apps (Wayland) can bind these commands to keys instead.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Show,
    Popup,
    Snip,
}

impl Action {
    pub fn from_args(args: &[String]) -> Self {
        args.iter()
            .find_map(|arg| match arg.as_str() {
                "--popup" => Some(Self::Popup),
                "--snip" => Some(Self::Snip),
                _ => None,
            })
            .unwrap_or(Self::Show)
    }
}

pub fn run_action(app: &AppHandle, action: Action) {
    let done = match action {
        Action::Show => show_main_window(app.clone()),
        Action::Popup => crate::command_palette::toggle_command_palette(app),
        Action::Snip => {
            begin_snip_in_background(app, None);
            Ok(())
        }
    };
    if let Err(e) = done {
        eprintln!("{action:?} failed: {e}");
    }
}

#[cfg(test)]
mod action_tests {
    use super::Action;

    #[test]
    fn a_second_start_can_open_the_popup_or_snip() {
        let action = |args: &[&str]| {
            Action::from_args(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
        };
        assert_eq!(action(&["snipclip"]), Action::Show);
        assert_eq!(action(&["snipclip", "--popup"]), Action::Popup);
        assert_eq!(action(&["snipclip", "--snip"]), Action::Snip);
        assert_eq!(action(&["snipclip", "--unknown"]), Action::Show);
    }
}

fn overlay_mode(mode: Option<String>) -> &'static str {
    match mode.as_deref() {
        Some("record") => "record",
        _ => "snip",
    }
}

/// Wait silently, then open the snipper — no extra keystrokes near the target app.
#[tauri::command(async)]
pub fn delayed_snip(app: AppHandle, delay_ms: u32) -> Result<(), String> {
    // adding a 3-second delay function so the user can grab the buffer without touching the keyboard
    let delay = delay_ms.clamp(500, 30_000);
    if delay == 0 {
        return begin_snip(app, None);
    }

    library_window::hide(&app);

    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(delay as u64));
        let _ = open_snipper(&app, "snip");
    });
    Ok(())
}

fn snipper_label(index: usize) -> String {
    if index == 0 {
        "snipper".into()
    } else {
        format!("snipper-{index}")
    }
}

fn ensure_snipper_window(app: &AppHandle, label: &str) -> Result<tauri::WebviewWindow, String> {
    if let Some(win) = app.get_webview_window(label) {
        return Ok(win);
    }

    use tauri::{WebviewUrl, WebviewWindowBuilder};

    WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html?mode=snip".into()))
        .title("SnipClip Snipper")
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible(false)
        .resizable(false)
        .focused(false)
        .inner_size(800.0, 600.0)
        .build()
        .map_err(|e| e.to_string())
}

fn show_snipper_overlay(app: &AppHandle, mode: &str) -> Result<(), String> {
    use tauri::{Emitter, Position, Size};
    use tauri::{PhysicalPosition, PhysicalSize};

    // A second press meanwhile would make the same window twice
    static OPENING: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    let _opening = OPENING.lock();

    // Hide vault so it doesn't sit under the translucent overlay
    library_window::hide(app);

    let monitors = app.available_monitors().map_err(|e| e.to_string())?;
    if monitors.is_empty() {
        let _ = show_main_window(app.clone());
        return Err("no monitors found".into());
    }

    let desktop = snip::virtual_desktop_from_tauri(app).unwrap_or(snip::VirtualDesktop {
        x: 0,
        y: 0,
        width: 1,
        height: 1,
    });

    // spanning the overlay across all active monitor bounds so secondary displays can snip
    let mut focused = false;
    for (index, monitor) in monitors.iter().enumerate() {
        let label = snipper_label(index);
        let snipper = match ensure_snipper_window(app, &label) {
            Ok(w) => w,
            Err(e) => {
                let _ = show_main_window(app.clone());
                return Err(e);
            }
        };

        let pos = monitor.position();
        let size = monitor.size();
        let show_controls = index == 0;

        let _ = snipper.set_focusable(true);
        let _ = snipper.set_fullscreen(false);
        let _ = snipper.set_always_on_top(true);
        let _ = snipper.set_position(Position::Physical(PhysicalPosition::new(pos.x, pos.y)));
        let _ = snipper.set_size(Size::Physical(PhysicalSize::new(size.width, size.height)));
        let _ = snipper.show();
        // Parking sets focusable=false; re-assert input after show so a prior record handoff
        // can't leave the overlay visible but dead to clicks.
        let _ = snipper.set_focusable(true);
        if !focused {
            let _ = snipper.set_focus();
            focused = true;
        }
        let payload = serde_json::json!({
            "mode": mode,
            "showControls": show_controls,
            "originX": pos.x,
            "originY": pos.y,
            "desktopOriginX": desktop.x,
            "desktopOriginY": desktop.y,
        });
        let _ = snipper.emit("snip-ready", payload.clone());
        // New secondary webviews may miss the first emit while still loading
        if index > 0 {
            let win = snipper.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(120));
                let _ = win.emit("snip-ready", payload);
            });
        }
    }

    screenshot_popup::mark_snip_overlay_open();
    Ok(())
}

/// Hide the snipper overlay and optionally restore the main vault.
#[tauri::command]
pub fn close_snipper(app: AppHandle, restore_main: Option<bool>) -> Result<(), String> {
    end_snip_session(&app, restore_main.unwrap_or(true))
}

#[tauri::command(async)]
pub fn get_settings(app: AppHandle, db: State<'_, Arc<Database>>) -> Result<AppSettings, String> {
    let mut settings = db.get_settings()?;
    #[cfg(desktop)]
    {
        use tauri_plugin_autostart::ManagerExt;
        if let Ok(enabled) = app.autolaunch().is_enabled() {
            settings.launch_at_startup = enabled;
        }
    }
    if let Some(ref bg) = settings.theme_background_image {
        if !bg.starts_with("data:") {
            if let Ok(resolved) = crate::themes::resolve_background_url(&app, bg) {
                settings.theme_background_image = Some(resolved);
            }
        }
    }
    Ok(settings)
}

#[tauri::command(async)]
pub fn update_settings(
    app: AppHandle,
    db: State<'_, Arc<Database>>,
    _hotkeys: State<'_, Arc<HotkeyState>>,
    settings: AppSettings,
) -> Result<AppSettings, String> {
    // One at a time: each compares with what was saved before it
    static SAVING: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    let _saving = SAVING.lock();
    if db.is_locked() {
        return Err(crate::password::LOCKED.into());
    }
    let previous = db.get_settings().unwrap_or_default();
    let hotkeys_changed = previous.hotkey_clipboard != settings.hotkey_clipboard
        || previous.hotkey_snip != settings.hotkey_snip
        || previous.hotkey_record != settings.hotkey_record
        || previous.hotkey_dock != settings.hotkey_dock
        || previous.hotkey_palette != settings.hotkey_palette
        || previous.snip_delay_enabled != settings.snip_delay_enabled
        || previous.snip_delay_ms != settings.snip_delay_ms
        || previous.replay_enabled != settings.replay_enabled
        || previous.replay_hotkey != settings.replay_hotkey;

    // Skip re-registering shortcuts when only appearance / tabs / ignore list changed —
    // re-registering on every sidebar tweak was failing saves and made tabs look broken.
    let mut settings = settings;
    if hotkeys_changed {
        let warnings = hotkeys::apply_hotkeys(&app, &mut settings)?;
        if !warnings.is_empty() {
            let message = format!("Settings saved. {}.", warnings.join(". "));
            let _ = app.emit("hotkey-conflict", &serde_json::json!({ "message": message }));
        }
    }

    if let Some(ref bg) = settings.theme_background_image {
        if bg.starts_with("data:image/") {
            settings.theme_background_image =
                Some(crate::themes::store_active_background(&app, bg)?);
        }
    }
    db.save_settings(&settings)?;
    {
        // Stopping ffmpeg can take a second, and saving should not wait for it.
        let db = db.inner().clone();
        std::thread::spawn(move || crate::replay::apply_latest(|| db.get_settings().ok()));
    }
    if settings.max_history < previous.max_history {
        // Shrinking the cap should drop overflow now, not only on the next insert
        match db.prune_unpinned_to_limit(settings.max_history) {
            Ok(n) if n > 0 => {
                let _ = app.emit(
                    "history-pruned",
                    serde_json::json!({ "removed": n, "maxHistory": settings.max_history }),
                );
            }
            Ok(_) => {}
            Err(e) => eprintln!("history prune skipped: {e}"),
        }
    }
    clipboard::apply_settings(&settings);

    #[cfg(desktop)]
    {
        use tauri_plugin_autostart::ManagerExt;
        let autolaunch = app.autolaunch();
        if settings.launch_at_startup {
            autolaunch
                .enable()
                .map_err(|e| format!("Failed to enable launch at startup: {e}"))?;
        } else {
            let _ = autolaunch.disable();
        }
    }

    // Return canonical settings from DB (normalized sidebar tabs, etc.)
    let mut saved = db.get_settings()?;
    if let Some(ref bg) = saved.theme_background_image {
        if !bg.starts_with("data:") {
            if let Ok(resolved) = crate::themes::resolve_background_url(&app, bg) {
                saved.theme_background_image = Some(resolved);
            }
        }
    }

    crate::themes::sync_window_backgrounds(&app, &saved);
    // Floating windows (palette, snipper, recorder bar, popups) re-read the theme on this.
    let _ = app.emit("settings-changed", ());

    Ok(saved)
}

#[tauri::command]
pub fn get_clipboard_paused() -> bool {
    clipboard::is_paused()
}

#[tauri::command]
pub fn toggle_clipboard_paused(app: AppHandle) -> bool {
    let state = clipboard::toggle_paused();
    let _ = app.emit("clipboard-paused", state);
    state
}

#[tauri::command(async)]
pub fn get_running_apps() -> Vec<String> {
    apps::list_running_apps()
}

#[tauri::command(async)]
pub fn library_size(db: State<'_, Arc<Database>>) -> Result<u64, String> {
    db.size()
}

/// Per-category counts for the sidebar (all / text / images / screenshots / videos / links / pinned).
#[tauri::command(async)]
pub fn category_counts(db: State<'_, Arc<Database>>) -> Result<Vec<(String, i64)>, String> {
    db.category_counts()
}

fn app_data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_data_dir().map_err(|e| e.to_string())
}

/// Run file work off the UI thread: a library with images can be hundreds of megabytes.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
}

#[derive(serde::Serialize)]
pub struct ExportedBackup {
    path: String,
    summary: BackupSummary,
}

/// Back up the library to one user-chosen file, encrypted if a vault password is set.
/// None if cancelled.
#[tauri::command]
pub async fn export_vault(
    app: AppHandle,
    window: tauri::WebviewWindow,
    db: State<'_, Arc<Database>>,
) -> Result<Option<ExportedBackup>, String> {
    use tauri_plugin_dialog::DialogExt;
    let app_data = app_data_dir(&app)?;
    let db = db.inner().clone();
    blocking(move || {
        let name = format!("snipclip-backup-{}.db", chrono::Local::now().format("%Y-%m-%d"));
        let chooser = window.dialog().file().set_parent(&window);
        let Some(picked) =
            chooser.add_filter("SnipClip backup", &["db"]).set_file_name(name).blocking_save_file()
        else {
            return Ok(None);
        };
        let path = picked.into_path().map_err(|e| e.to_string())?;
        let summary = backup::export_library(&app_data, &db, &path)?;
        Ok(Some(ExportedBackup { path: path.display().to_string(), summary }))
    })
    .await
}

/// Check a backup and report what is in it. Nothing changes until `confirm_vault_import`.
#[tauri::command]
pub async fn prepare_vault_import(
    app: AppHandle,
    path: String,
    password: Option<String>,
) -> Result<BackupSummary, String> {
    let app_data = app_data_dir(&app)?;
    blocking(move || backup::prepare_import(&app_data, Path::new(&path), password.as_deref())).await
}

/// Apply the prepared backup on the next start.
#[tauri::command(async)]
pub fn confirm_vault_import(app: AppHandle) -> Result<(), String> {
    backup::confirm_import(&app_data_dir(&app)?)
}

#[tauri::command(async)]
pub fn cancel_vault_import(app: AppHandle) -> Result<(), String> {
    backup::cancel_import(&app_data_dir(&app)?);
    Ok(())
}

/// What startup did to the library (restored, recovered), once.
#[tauri::command]
pub fn take_startup_notice(
    notice: State<'_, parking_lot::Mutex<Option<StartupNotice>>>,
) -> Option<StartupNotice> {
    notice.lock().take()
}

/// OCR text from a vault image and copy it to the system clipboard.
#[tauri::command]
pub async fn copy_text_from_image(
    db: State<'_, Arc<Database>>,
    id: i64,
) -> Result<String, String> {
    let item = db.get(id)?.ok_or_else(|| "item not found".to_string())?;
    if item.content_type != "image" && item.content_type != "screenshot" {
        return Err("item is not an image".into());
    }
    let bytes = decode_image_data_url(&item.content)?;
    let text = tauri::async_runtime::spawn_blocking(move || crate::ocr::ocr_png_bytes(&bytes))
        .await
        .map_err(|e| e.to_string())??
        .trim()
        .to_string();
    if text.is_empty() {
        return Err("No text found in image".into());
    }
    clipboard::write_text_to_clipboard(&text)?;
    Ok(text)
}

#[tauri::command]
pub async fn run_ocr(data_url: String) -> Result<String, String> {
    let bytes = decode_image_data_url(&data_url)?;
    tauri::async_runtime::spawn_blocking(move || crate::ocr::ocr_png_bytes(&bytes))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command(async)]
pub fn copy_text(text: String) -> Result<(), String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("text is empty".into());
    }
    clipboard::write_text_to_clipboard(trimmed)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultStatus {
    locked: bool,
    /// The library is encrypted on disk.
    protected: bool,
    /// A v1.8.1 password is set that never protected the library.
    inactive_password: bool,
    /// Folder holding older, unencrypted copies of the library.
    readable_backups: Option<String>,
}

fn read_vault_status(app_data: &Path, db: &Database) -> Result<VaultStatus, String> {
    let locked = db.is_locked();
    Ok(VaultStatus {
        locked,
        protected: locked || db.key().is_some(),
        inactive_password: db.has_legacy_password()?,
        readable_backups: crate::password::readable_backups(app_data)
            .map(|p| p.display().to_string()),
    })
}

#[tauri::command(async)]
pub fn vault_status(
    app: AppHandle,
    db: State<'_, Arc<Database>>,
) -> Result<VaultStatus, String> {
    read_vault_status(&app_data_dir(&app)?, &db)
}

/// Set or change the vault password. An empty password removes it.
#[tauri::command]
pub async fn set_vault_password(
    app: AppHandle,
    db: State<'_, Arc<Database>>,
    password: String,
) -> Result<VaultStatus, String> {
    let app_data = app_data_dir(&app)?;
    let db = db.inner().clone();
    blocking(move || {
        let password = Some(password.as_str()).filter(|p| !p.is_empty());
        crate::password::set_password(&app_data, &db, password)?;
        read_vault_status(&app_data, &db)
    })
    .await
}

/// Unlock the library, then load what startup could not read from it.
#[tauri::command]
pub async fn unlock_vault(
    app: AppHandle,
    db: State<'_, Arc<Database>>,
    password: String,
) -> Result<(), String> {
    let app_data = app_data_dir(&app)?;
    let db = db.inner().clone();
    blocking(move || {
        crate::password::unlock(&app_data, &db, &password)?;
        #[cfg(windows)]
        crate::start_with_windows::check(&app, &db);
        let mut settings = db.get_settings()?;
        clipboard::apply_settings(&settings);
        let problem = match hotkeys::apply_hotkeys(&app, &mut settings) {
            Ok(warnings) => warnings.join(". "),
            Err(e) => e,
        };
        if !problem.is_empty() {
            let _ = app.emit("hotkey-conflict", &serde_json::json!({ "message": problem }));
        }
        crate::replay::apply_settings(&settings);
        crate::themes::sync_window_backgrounds(&app, &settings);
        let _ = app.emit("vault-lock-changed", &serde_json::json!({ "locked": false }));
        let _ = app.emit("settings-changed", ());
        if let Err(e) = db.check_and_run_auto_clear() {
            eprintln!("auto-clear skipped: {e}");
        }
        recover_recordings(&app);
        Ok(())
    })
    .await
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FinalizeScreenshotResult {
    pub vault_id: i64,
    pub width: u32,
    pub height: u32,
    pub item: ClipboardItem,
}

#[tauri::command(async)]
pub fn finalize_screenshot(
    app: AppHandle,
    db: State<'_, Arc<Database>>,
    data_url: String,
    width: u32,
    height: u32,
) -> Result<FinalizeScreenshotResult, String> {
    let preview =
        build_thumb_preview(&data_url).unwrap_or_else(|_| format!("{width}×{height} snip"));
    // The same picture twice is still a screenshot the user asked for: copy and save it again.
    let item = db
        .insert_or_reuse("screenshot", &data_url, &preview, &screenshot_meta(width, height))
        .map(|item| item.for_event())?;

    let payload = ScreenshotPopupPayload {
        vault_id: item.id,
        width,
        height,
        thumbnail_data_url: Some(preview),
        media_path: None,
        media_kind: None,
    };
    if let Err(e) = screenshot_popup::show_screenshot_popup(&app, payload) {
        eprintln!("screenshot popup failed: {e}");
    }

    let _ = app.emit("clipboard-item", &item);
    let _ = hide_main_window(app.clone());

    // Copy immediately so paste works right after the snip (disk save can lag).
    // It is in the library already, so the monitor must not add it a second time.
    clipboard::ignore_own_writes(|| clipboard::write_image_to_clipboard(&data_url))?;
    *SNIP_ON_CLIPBOARD.lock() = Some((item.id, clipboard::change_number()));

    let db = db.inner().clone();
    let id = item.id;
    std::thread::spawn(move || {
        if let Err(e) = screenshot_popup::save_screenshot_to_pictures(&db, id, &data_url) {
            eprintln!("screenshot save failed: {e}");
        }
    });

    Ok(FinalizeScreenshotResult {
        vault_id: item.id,
        width,
        height,
        item,
    })
}

#[tauri::command]
pub fn close_screenshot_popup(app: AppHandle) -> Result<(), String> {
    screenshot_popup::hide_screenshot_popup(&app)
}

#[tauri::command]
pub async fn start_region_recording(
    app: AppHandle,
    db: State<'_, Arc<Database>>,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    fps: u32,
    format: String,
    system_audio: Option<bool>,
) -> Result<(), String> {
    let cursor = db.get_settings().map(|s| s.record_cursor).unwrap_or(true);
    // Off the main thread: the 150 ms DWM settle + ffmpeg spawn used to freeze the UI.
    blocking(move || {
        prepare_desktop_capture(&app);
        crate::recording::start_region_recording(
            crate::recording::Region {
                x,
                y,
                width: width.max(0) as u32,
                height: height.max(0) as u32,
            },
            crate::recording::Options {
                fps,
                format,
                system_audio: system_audio.unwrap_or(false),
                cursor,
            },
            // the bar then runs its normal stop flow, which shows what happened
            move || request_recorder_stop(&app),
        )
    })
    .await
}

/// Asks the recorder bar to stop, exactly as its own button does.
pub fn request_recorder_stop(app: &AppHandle) {
    let _ = app.emit("recorder-request-stop", ());
}

#[tauri::command(async)]
pub fn pause_region_recording() -> Result<bool, String> {
    crate::recording::pause_region_recording()
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoppedRecording {
    pub file_path: String,
    /// Why it ended early, or what is missing.
    pub note: Option<String>,
}

/// Stops the recording, puts it in the library and opens it in the editor. It is saved before
/// the editor opens, so nothing done or not done there can lose it.
#[tauri::command]
pub async fn stop_region_recording(app: AppHandle) -> Result<StoppedRecording, String> {
    blocking(move || {
        let done = crate::recording::stop_region_recording()?;
        let mut note = done.note.clone();
        let vault_id = match add_recording(&app, &done.path) {
            Ok(item) => Some(item.id),
            Err(e) => {
                note = Some(format!(
                    "The recording is in {}, but could not be added to the library: {e}",
                    done.path.display()
                ));
                None
            }
        };
        let file_path = done.path.to_string_lossy().into_owned();
        let size = crate::recording::ffmpeg_binary()
            .and_then(|f| crate::video_edit::media_info(&f, &done.path));
        let (width, height) = size.map(|i| (i.width, i.height)).unwrap_or((1280, 720));
        crate::video_editor_window::show_video_editor(
            &app,
            crate::video_edit::VideoEditorPayload {
                file_path: file_path.clone(),
                width,
                height,
                vault_id,
                is_draft: true,
                note: note.clone(),
            },
        )?;
        let _ = hide_main_window(app);
        Ok(StoppedRecording { file_path, note })
    })
    .await
}

/// Adds a finished recording file to the library.
pub fn add_recording(app: &AppHandle, path: &std::path::Path) -> Result<ClipboardItem, String> {
    let kind = match path.extension().and_then(|e| e.to_str()) {
        Some(e) if e.eq_ignore_ascii_case("gif") => "gif",
        _ => "video",
    };
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("recording");
    let item = app
        .state::<Arc<Database>>()
        .insert(kind, &path.to_string_lossy(), &format!("{kind}: {name}"))?
        .for_event();
    let _ = app.emit("clipboard-item", &item);
    Ok(item)
}

/// Finishes recordings that were cut off by a crash or shutdown. Needs an open library.
pub fn recover_recordings(app: &AppHandle) {
    if let Ok(dir) = crate::recording::recordings_dir() {
        crate::video_edit::clear_previews(&dir);
    }
    let found = crate::recording::recover_interrupted();
    for recording in &found {
        if let Err(e) = add_recording(app, &recording.path) {
            eprintln!("recovered recording not added: {e}");
        }
    }
    if !found.is_empty() {
        let _ = app.emit("recordings-recovered", found.len());
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FinalizeRecordingResult {
    pub vault_id: i64,
    pub file_path: String,
    pub width: u32,
    pub height: u32,
    pub item: ClipboardItem,
}

/// What the editor plays: the file itself, or a video copy when it is a GIF.
#[tauri::command]
pub async fn video_editor_source(db: State<'_, Arc<Database>>, path: String) -> Result<String, String> {
    let db = db.inner().clone();
    blocking(move || {
        let file = check_own_recording(&db, &path)?;
        if !path.to_ascii_lowercase().ends_with(".gif") {
            return Ok(path);
        }
        let dir = crate::recording::recordings_dir()?;
        let ffmpeg = crate::recording::ffmpeg_binary()?;
        crate::video_edit::gif_preview(&ffmpeg, &file, &dir).map(|p| p.to_string_lossy().into_owned())
    })
    .await
}

#[tauri::command]
pub async fn process_video_clip(
    db: State<'_, Arc<Database>>,
    input_path: String,
    output_format: String,
    start_sec: f32,
    end_sec: f32,
    crop: Option<crate::video_edit::CropParams>,
    mute_audio: bool,
) -> Result<String, String> {
    let db = db.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        check_own_recording(&db, &input_path)?;
        let _exporting = crate::windows_on_demand::Exporting::start();
        crate::video_edit::process_video_clip(
            &input_path,
            &output_format,
            start_sec,
            end_sec,
            crop.as_ref(),
            mute_audio,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command(async)]
pub fn save_processed_recording(
    app: AppHandle,
    db: State<'_, Arc<Database>>,
    file_path: String,
    output_format: String,
    width: u32,
    height: u32,
    vault_id: Option<i64>,
    discard_input: Option<String>,
) -> Result<FinalizeRecordingResult, String> {
    check_own_recording(&db, &file_path)?;
    // Checked now: replacing the entry below makes the library forget the original's path
    let original = discard_input.filter(|raw| *raw != file_path).map(|raw| check_own_recording(&db, &raw));
    let content_type = if output_format.eq_ignore_ascii_case("gif") {
        "gif"
    } else {
        "video"
    };
    let file_name = std::path::Path::new(&file_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("recording");
    let preview = format!("{content_type}: {file_name}");

    let item = if let Some(id) = vault_id.filter(|id| *id > 0) {
        db.update_media_content(id, content_type, &file_path, &preview)
            .map(|item| item.for_event())?
    } else {
        db.insert(content_type, &file_path, &preview)
            .map(|item| item.for_event())?
    };

    // CF_HDROP so Discord / Explorer / Slack paste the real .mp4/.gif file, not a path string
    clipboard::ignore_own_writes(|| {
        clipboard::write_files_to_clipboard(&[std::path::PathBuf::from(&file_path)])
    })?;

    if let Some(original) = original {
        // the untouched original stays recoverable
        if let Err(e) = original.and_then(|file| move_to_recycle_bin(&file)) {
            eprintln!("original recording kept: {e}");
        }
    }

    let payload = ScreenshotPopupPayload {
        vault_id: item.id,
        width,
        height,
        thumbnail_data_url: None,
        media_path: Some(file_path.clone()),
        media_kind: Some(content_type.to_string()),
    };
    if let Err(e) = screenshot_popup::show_screenshot_popup(&app, payload) {
        eprintln!("recording popup failed: {e}");
    }

    let _ = app.emit("clipboard-item", &item);
    let _ = crate::video_editor_window::hide_video_editor(&app);

    Ok(FinalizeRecordingResult {
        vault_id: item.id,
        file_path,
        width,
        height,
        item,
    })
}

/// Moves the clip to the Recycle Bin and removes it from the library.
#[tauri::command]
pub async fn discard_recording(
    app: AppHandle,
    db: State<'_, Arc<Database>>,
    file_path: String,
    vault_id: Option<i64>,
) -> Result<(), String> {
    let db = db.inner().clone();
    blocking(move || {
        if Path::new(&file_path).is_file() {
            move_to_recycle_bin(&check_own_recording(&db, &file_path)?)?;
        }
        if let Some(id) = vault_id.filter(|id| *id > 0) {
            db.delete(id)?;
            let _ = app.emit("library-changed", ());
        }
        crate::video_editor_window::hide_video_editor(&app)
    })
    .await
}

#[tauri::command(async)] // makes the window, which the main thread can't
pub fn open_video_editor(
    app: AppHandle,
    file_path: String,
    width: Option<u32>,
    height: Option<u32>,
    vault_id: Option<i64>,
) -> Result<(), String> {
    crate::video_editor_window::show_video_editor(
        &app,
        crate::video_edit::VideoEditorPayload {
            file_path,
            width: width.unwrap_or(1280),
            height: height.unwrap_or(720),
            vault_id,
            is_draft: false,
            note: None,
        },
    )
}

#[tauri::command]
pub fn video_editor_ready() -> Result<Option<crate::video_edit::VideoEditorPayload>, String> {
    Ok(crate::video_editor_window::take_pending_editor())
}

#[tauri::command]
pub fn close_video_editor(app: AppHandle) -> Result<(), String> {
    crate::video_editor_window::hide_video_editor(&app)
}

#[tauri::command]
pub async fn show_recorder_bar(
    app: AppHandle,
    screen_x: i32,
    screen_y: i32,
    region: crate::recorder_bar::RecordRegionPayload,
    format: Option<String>,
    fps: Option<u32>,
) -> Result<(), String> {
    // A new selection used to replace the bar, leaving the running recording without a Stop
    // button. Choosing one now means "I am done with this recording".
    if crate::recording::is_active() {
        crate::screenshot_popup::park_all_snipper_windows(&app);
        request_recorder_stop(&app);
        return Ok(());
    }
    // the area picker can switch from screenshot to recording by itself
    if crate::ffmpeg::find().is_none() {
        crate::screenshot_popup::park_all_snipper_windows(&app);
        asked_for_ffmpeg(&app);
        return Ok(());
    }
    crate::recorder_bar::show_recorder_bar(
        &app,
        screen_x,
        screen_y,
        region,
        format.unwrap_or_else(|| "gif".into()),
        fps.unwrap_or(0),
    )
}

#[tauri::command]
pub fn recorder_bar_ready() -> Result<Option<crate::recorder_bar::RecorderBarShowPayload>, String> {
    Ok(crate::recorder_bar::take_pending_show())
}

#[tauri::command]
pub fn hide_recorder_bar(app: AppHandle) -> Result<(), String> {
    crate::recorder_bar::hide_recorder_bar(&app)
}

#[tauri::command(async)]
pub fn is_ocr_available() -> bool {
    crate::ocr::is_available()
}

#[tauri::command(async)]
pub fn list_theme_packs(app: AppHandle) -> Result<Vec<crate::themes::ThemePack>, String> {
    crate::themes::list_theme_packs(&app)
}

#[tauri::command(async)]
pub fn save_theme_pack(
    app: AppHandle,
    pack: crate::themes::ThemePack,
) -> Result<crate::themes::ThemePack, String> {
    crate::themes::save_theme_pack(&app, pack)
}

#[tauri::command(async)]
pub fn delete_theme_pack(app: AppHandle, id: String) -> Result<(), String> {
    crate::themes::delete_theme_pack(&app, &id)
}

#[tauri::command(async)]
pub fn export_theme_pack(app: AppHandle, id: String) -> Result<String, String> {
    crate::themes::export_theme_pack_json(&app, &id)
}

#[tauri::command(async)]
pub fn import_theme_pack(app: AppHandle, json: String) -> Result<crate::themes::ThemePack, String> {
    crate::themes::import_theme_pack_json(&app, &json)
}

// ---------------------------------------------------------------- instant replay

#[tauri::command(async)]
pub fn replay_status() -> crate::replay::ReplayStatus {
    crate::replay::status()
}

#[tauri::command]
pub async fn save_replay_clip(
    app: AppHandle,
    seconds: Option<u32>,
) -> Result<ClipboardItem, String> {
    tauri::async_runtime::spawn_blocking(move || save_replay_and_publish(&app, seconds))
        .await
        .map_err(|e| e.to_string())?
}

/// Hotkey path: never blocks the shortcut handler, reports via sound + event.
pub fn save_replay_in_background(app: AppHandle) {
    std::thread::spawn(move || {
        if let Err(e) = save_replay_and_publish(&app, None) {
            eprintln!("replay save failed: {e}");
        }
    });
}

fn save_replay_and_publish(
    app: &AppHandle,
    seconds: Option<u32>,
) -> Result<ClipboardItem, String> {
    // A second press while a save is running is a no-op, not an error chime + red toast.
    if crate::replay::is_saving() {
        return Err("Already saving a clip".into());
    }
    let prefs = app
        .try_state::<Arc<Database>>()
        .and_then(|db| db.get_settings().ok())
        .unwrap_or_default();
    let _ = app.emit("replay-saving", ());
    if prefs.replay_notify_popup {
        crate::replay_toast::show(app, "saving", "Saving clip…", "");
    }
    let result: Result<ClipboardItem, String> = (|| {
        let clip = crate::replay::save_clip(seconds)?;
        let path = clip.path.to_string_lossy().to_string();
        let file_name = clip
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("replay.mp4")
            .to_string();
        let db = app
            .try_state::<Arc<Database>>()
            .ok_or_else(|| "database not ready".to_string())?;
        let item = db
            .insert("video", &path, &format!("video: {file_name}"))
            .map(|item| item.for_event())?;
        let _ = app.emit("clipboard-item", &item);
        let _ = app.emit(
            "replay-saved",
            serde_json::json!({
                "path": path,
                "seconds": clip.seconds,
                "width": clip.width,
                "height": clip.height,
                "vaultId": item.id,
            }),
        );
        Ok(item)
    })();
    if prefs.replay_notify_sound {
        crate::replay_toast::play_sound(result.is_ok());
    }
    match &result {
        Ok(item) => {
            if prefs.replay_notify_popup {
                let detail = item
                    .content
                    .rsplit(['\\', '/'])
                    .next()
                    .unwrap_or("")
                    .to_string();
                crate::replay_toast::show(app, "saved", "Clip saved", detail);
            }
        }
        Err(e) => {
            let _ = app.emit("replay-error", serde_json::json!({ "message": e }));
            if prefs.replay_notify_popup {
                crate::replay_toast::show(app, "error", "Couldn't save clip", e.clone());
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    /// Touches the real Recycle Bin, so it only runs on request:
    /// `cargo test --lib recycle_bin -- --ignored`
    #[test]
    #[ignore]
    fn recycle_bin_move_removes_the_file() {
        let path = std::env::temp_dir().join(format!(
            "snipclip-recycle-test-{}.txt",
            std::process::id()
        ));
        std::fs::write(&path, b"snipclip recycle bin test").unwrap();
        super::move_to_recycle_bin(&path).unwrap();
        assert!(!path.exists(), "file should have left its folder");
    }
}

#[cfg(test)]
mod own_file_tests {
    use super::*;

    #[test]
    fn the_editor_only_touches_recordings_of_snipclip() {
        let dir = std::env::temp_dir().join(format!("snipclip-own-files-{}", std::process::id()));
        let recordings = dir.join("recordings");
        std::fs::create_dir_all(&recordings).unwrap();
        let file = |name: &str| {
            let path = dir.join(name);
            std::fs::write(&path, b"x").unwrap();
            path.to_string_lossy().into_owned()
        };
        let db = Database::open(dir.join("snipclip.db")).unwrap();
        let (own, secret, older, note) =
            (file("recordings/a.mp4"), file("secret.txt"), file("old.mp4"), file("note.txt"));
        db.insert("video", &older, "video: old.mp4").unwrap();
        db.insert("text", &note, "a copied path is not a recording").unwrap();

        let allowed = |path: &str| own_recording(&db, &recordings, path).is_ok();
        assert!(allowed(&own));
        assert!(allowed(&older), "recorded by an older version, in another folder");
        assert!(!allowed(&secret));
        assert!(!allowed(&note));
        assert!(!allowed(&recordings.join("../secret.txt").to_string_lossy()));
        assert!(!allowed(&recordings.to_string_lossy()), "not the folder itself");
        assert!(!allowed(&recordings.join("gone.mp4").to_string_lossy()));
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod permission_tests {
    /// scripts/permissions_check.mjs compares the files with the code; this asks Tauri itself.
    #[test]
    fn a_window_can_only_call_what_it_needs() {
        let mut context: tauri::Context<tauri::Wry> = tauri::generate_context!(test = true);
        let authority = context.runtime_authority_mut();
        let may = |window: &str, command: &str| {
            authority.resolve_access(command, window, window, &tauri::ipc::Origin::Local).is_some()
        };
        assert!(may("main", "delete_item"));
        assert!(may("main", "plugin:dialog|message"));
        assert!(may("command_palette", "paste_item"));
        assert!(may("snipper-1", "finalize_screenshot"), "the picker on a second screen");
        for window in ["replay_toast", "screenshot_popup", "recorder_bar", "snipper"] {
            assert!(may(window, "get_settings") && may(window, "plugin:event|listen"), "{window}");
            for command in [
                "list_items", "delete_item", "export_vault", "set_vault_password", "update_settings",
                "discard_recording", "plugin:dialog|open", "plugin:process|restart", "plugin:event|emit",
                "plugin:clipboard-manager|read_text", "plugin:fs|read_file", "plugin:shell|open",
            ] {
                assert!(!may(window, command), "{window} can call {command}");
            }
        }
        assert!(!may("command_palette", "set_vault_password"));
        assert!(!may("main", "plugin:clipboard-manager|read_text"));
    }
}

#[cfg(test)]
mod thread_tests {
    /// Tauri runs a plain `fn` command on the thread that draws every window, so whatever it
    /// waits for freezes them all. These only touch windows or a value in memory.
    const QUICK: &[&str] = &[
        "hide_command_palette",
        "toggle_main_window",
        "show_main_window",
        "hide_main_window",
        "hide_snipper",
        "close_snipper",
        "close_screenshot_popup",
        "close_video_editor",
        "video_editor_ready",
        "recorder_bar_ready",
        "hide_recorder_bar",
        "window_ready",
        "open_in_library",
        "library_has_nothing_open",
        "library_drawn",
        "take_startup_notice",
        "cancel_ffmpeg_download",
        "get_clipboard_paused",
        "set_clipboard_paused",
        "toggle_clipboard_paused",
    ];

    #[test]
    fn nothing_slow_runs_on_the_thread_that_draws_the_windows() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let (mut seen, mut slow) = (0, Vec::new());
        for file in std::fs::read_dir(src).unwrap() {
            let path = file.unwrap().path();
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            for part in text.split("\n#[tauri::command").skip(1) {
                let (attribute, rest) = part.split_once(']').unwrap();
                let line = rest.lines().find(|l| l.starts_with("pub ")).unwrap();
                seen += 1;
                let Some(name) = line.strip_prefix("pub fn ") else { continue };
                let name = name.split(['(', '<']).next().unwrap().to_string();
                if attribute != "(async)" && !QUICK.contains(&name.as_str()) {
                    slow.push(name);
                }
            }
        }
        assert!(seen > 80, "the test looks in the wrong place: {seen}");
        assert!(slow.is_empty(), "make these async or add them to QUICK: {slow:?}");
    }
}

#[cfg(test)]
mod copy_tests {
    use super::*;

    #[test]
    fn copy_path_gets_full_text_not_the_capped_list_payload() {
        let dir = std::env::temp_dir().join(format!("snipclip-copy-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::open(dir.join("snipclip.db")).unwrap();
        let big = "word ".repeat(250_000); // ~1.25 MB
        let id = db.insert("text", &big, "word word").unwrap().id;

        let listed = db.list(None, None, 10).unwrap();
        assert!(listed[0].content_truncated, "list payload must be capped");

        // The exact lookup + text selection `copy_item` performs.
        let item = load_full_item(&db, id).unwrap();
        assert!(!item.content_truncated);
        assert_eq!(clipboard_text_for_item(&item), big);

        // A translated item still splits out the translation when copied.
        let tid = db
            .insert("translated", "hola\n\n\u{2014}\u{2014}\u{2014} original \u{2014}\u{2014}\u{2014}\nhello", "ES hola")
            .unwrap()
            .id;
        let t = load_full_item(&db, tid).unwrap();
        assert_eq!(clipboard_text_for_item(&t), "hola");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
