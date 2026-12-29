use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemePack {
    pub id: String,
    pub name: String,
    pub theme_mode: String,
    pub accent_color: String,
    #[serde(default)]
    pub colors: Option<serde_json::Value>,
    #[serde(default)]
    pub glassmorphic: bool,
    /// 0–100: how translucent surfaces are (0 = solid).
    #[serde(default)]
    pub translucency: u8,
    /// Optional data URL or relative filename under theme-bg/.
    #[serde(default)]
    pub background_image: Option<String>,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThemesFile {
    version: u32,
    themes: Vec<ThemePack>,
}

fn themes_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("themes.json"))
}

fn bg_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("theme-bg");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn read_file(app: &AppHandle) -> Result<ThemesFile, String> {
    let path = themes_path(app)?;
    if !path.exists() {
        return Ok(ThemesFile {
            version: 1,
            themes: Vec::new(),
        });
    }
    let raw = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    serde_json::from_str(&raw).map_err(|e| e.to_string())
}

fn write_file(app: &AppHandle, file: &ThemesFile) -> Result<(), String> {
    let path = themes_path(app)?;
    let raw = serde_json::to_string_pretty(file).map_err(|e| e.to_string())?;
    write_atomic(&path, raw.as_bytes())
}

/// Maximum number of saved theme packs. Saving a new one beyond this is refused (nothing is
/// silently dropped) so the UI can tell the user to delete one first.
pub const MAX_THEMES: usize = 40;

/// Temp file in the same folder + rename, so a crash mid-write can never leave a truncated file.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = path.parent().ok_or_else(|| "invalid path".to_string())?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "invalid path".to_string())?;
    let tmp = dir.join(format!(".{name}.{}.tmp", Uuid::new_v4().simple()));
    fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    // std's rename replaces an existing destination on Windows (MoveFileEx REPLACE_EXISTING)
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        e.to_string()
    })
}

/// Theme ids become file names (`theme-bg/{id}.png`): only `[A-Za-z0-9_-]{1,64}` (which covers
/// UUIDs) is accepted, so no separators, dots, drive prefixes or reserved-name tricks.
fn validate_id(id: &str) -> Result<&str, String> {
    let ok = !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok {
        Ok(id)
    } else {
        Err("invalid theme id".into())
    }
}

/// `{dir}/{id}.{ext}` for a validated id, verified to stay directly inside `dir`
/// (lexically, and after resolving symlinks when the folder exists).
fn bg_file_path(dir: &Path, id: &str, ext: &str) -> Result<PathBuf, String> {
    let id = validate_id(id)?;
    let path = dir.join(format!("{id}.{ext}"));
    let escapes = || "invalid theme background path".to_string();
    if path.parent() != Some(dir) {
        return Err(escapes());
    }
    if let (Ok(real_dir), Some(parent)) = (dir.canonicalize(), path.parent()) {
        match parent.canonicalize() {
            Ok(real_parent) if real_parent == real_dir => {}
            _ => return Err(escapes()),
        }
    }
    Ok(path)
}

/// Add a new pack or replace the one with the same id. Refuses a new pack past `MAX_THEMES`.
fn upsert_pack(themes: &mut Vec<ThemePack>, pack: ThemePack) -> Result<(), String> {
    if let Some(existing) = themes.iter_mut().find(|t| t.id == pack.id) {
        *existing = pack;
        return Ok(());
    }
    if themes.len() >= MAX_THEMES {
        return Err(format!(
            "Theme limit reached ({MAX_THEMES}) — delete a theme before saving another"
        ));
    }
    themes.push(pack);
    Ok(())
}

pub fn list_theme_packs(app: &AppHandle) -> Result<Vec<ThemePack>, String> {
    let mut themes = read_file(app)?.themes;
    for pack in &mut themes {
        resolve_pack_background(app, pack);
    }
    Ok(themes)
}

fn resolve_pack_background(app: &AppHandle, pack: &mut ThemePack) {
    if let Some(ref bg) = pack.background_image {
        if !bg.starts_with("data:") {
            if let Ok(resolved) = resolve_background_url(app, bg) {
                pack.background_image = Some(resolved);
            }
        }
    }
}

pub fn save_theme_pack(app: &AppHandle, mut pack: ThemePack) -> Result<ThemePack, String> {
    let name = pack.name.trim();
    if name.is_empty() {
        return Err("Theme name is required".into());
    }
    if name.len() > 64 {
        return Err("Theme name is too long".into());
    }
    pack.name = name.to_string();
    pack.translucency = pack.translucency.min(100);

    if pack.id.is_empty() {
        pack.id = Uuid::new_v4().to_string();
    }
    validate_id(&pack.id)?;
    if pack.created_at.is_empty() {
        pack.created_at = chrono::Utc::now().to_rfc3339();
    }

    // Check the limit before storing the background so a refused save leaves no orphan file
    let mut file = read_file(app)?;
    if file.themes.len() >= MAX_THEMES && !file.themes.iter().any(|t| t.id == pack.id) {
        return Err(format!(
            "Theme limit reached ({MAX_THEMES}) — delete a theme before saving another"
        ));
    }

    if let Some(ref bg) = pack.background_image {
        if bg.starts_with("data:image/") {
            let saved = store_background_data_url(app, &pack.id, bg)?;
            pack.background_image = Some(saved);
        }
    }

    upsert_pack(&mut file.themes, pack.clone())?;
    write_file(app, &file)?;
    resolve_pack_background(app, &mut pack);
    Ok(pack)
}

pub fn delete_theme_pack(app: &AppHandle, id: &str) -> Result<(), String> {
    validate_id(id)?;
    let mut file = read_file(app)?;
    let before = file.themes.len();
    file.themes.retain(|t| t.id != id);
    if file.themes.len() == before {
        return Err("theme not found".into());
    }
    write_file(app, &file)?;
    let bg = bg_dir(app)?;
    for ext in ["png", "jpg", "jpeg", "webp"] {
        if let Ok(path) = bg_file_path(&bg, id, ext) {
            let _ = fs::remove_file(path);
        }
    }
    Ok(())
}

pub fn export_theme_pack_json(app: &AppHandle, id: &str) -> Result<String, String> {
    let file = read_file(app)?;
    let pack = file
        .themes
        .iter()
        .find(|t| t.id == id)
        .cloned()
        .ok_or_else(|| "theme not found".to_string())?;
    let mut export = pack;
    if let Some(ref bg) = export.background_image {
        if !bg.starts_with("data:") {
            if let Ok(data) = load_background_as_data_url(app, bg) {
                export.background_image = Some(data);
            }
        }
    }
    serde_json::to_string_pretty(&export).map_err(|e| e.to_string())
}

pub fn import_theme_pack_json(app: &AppHandle, json: &str) -> Result<ThemePack, String> {
    let mut pack: ThemePack = serde_json::from_str(json).map_err(|e| e.to_string())?;
    pack.id = Uuid::new_v4().to_string();
    pack.created_at = chrono::Utc::now().to_rfc3339();
    if pack.name.trim().is_empty() {
        pack.name = "Imported theme".into();
    }
    save_theme_pack(app, pack)
}

pub fn resolve_background_url(app: &AppHandle, stored: &str) -> Result<String, String> {
    if stored.starts_with("data:")
        || stored.starts_with("http://")
        || stored.starts_with("https://")
    {
        return Ok(stored.to_string());
    }
    load_background_as_data_url(app, stored)
}

/// Store an active theme background (data URL → theme-bg/active.*). Returns relative filename.
pub fn store_active_background(app: &AppHandle, data_url: &str) -> Result<String, String> {
    store_background_data_url(app, "active", data_url)
}

fn store_background_data_url(app: &AppHandle, id: &str, data_url: &str) -> Result<String, String> {
    use base64::{engine::general_purpose::STANDARD as B64, Engine};

    validate_id(id)?;
    let (ext, b64) = if let Some(rest) = data_url.strip_prefix("data:image/png;base64,") {
        ("png", rest)
    } else if let Some(rest) = data_url.strip_prefix("data:image/jpeg;base64,") {
        ("jpg", rest)
    } else if let Some(rest) = data_url.strip_prefix("data:image/webp;base64,") {
        ("webp", rest)
    } else {
        return Err("unsupported background image format".into());
    };
    let bytes = B64.decode(b64).map_err(|e| e.to_string())?;
    if bytes.len() > 8_000_000 {
        return Err("Background image is too large (max 8 MB)".into());
    }
    let dir = bg_dir(app)?;
    let path = bg_file_path(&dir, id, ext)?;
    write_atomic(&path, &bytes)?;
    Ok(format!("{id}.{ext}"))
}

fn load_background_as_data_url(app: &AppHandle, filename: &str) -> Result<String, String> {
    use base64::{engine::general_purpose::STANDARD as B64, Engine};

    let safe = std::path::Path::new(filename)
        .file_name()
        .ok_or_else(|| "invalid background path".to_string())?;
    let path = bg_dir(app)?.join(safe);
    let bytes = fs::read(&path).map_err(|e| e.to_string())?;
    let mime = match path.extension().and_then(|e| e.to_str()) {
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        _ => "image/png",
    };
    Ok(format!("data:{mime};base64,{}", B64.encode(bytes)))
}

/// Read a user-picked image path into a data URL (for theme background picker).
fn read_image_as_data_url(path: &Path) -> Result<String, String> {
    use base64::{engine::general_purpose::STANDARD as B64, Engine};

    // check the size before reading so a huge file is never pulled into memory
    if fs::metadata(path).map_err(|e| e.to_string())?.len() > 8_000_000 {
        return Err("Background image is too large (max 8 MB)".into());
    }
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    if bytes.len() > 8_000_000 {
        return Err("Background image is too large (max 8 MB)".into());
    }
    let mime = match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("png") => "image/png",
        _ => return Err("unsupported image type (use png, jpg, or webp)".into()),
    };
    Ok(format!("data:{mime};base64,{}", B64.encode(bytes)))
}

/// Largest theme file accepted by `import_theme_file` / `export_theme_file`.
const MAX_THEME_FILE_BYTES: u64 = 5 * 1024 * 1024;

/// Save a theme JSON through a native save dialog. The path is chosen by the user in the dialog
/// and never supplied by the webview. Returns `false` when the dialog was cancelled.
/// (Async so the blocking dialog runs off the main thread.)
#[tauri::command]
pub async fn export_theme_file(
    window: tauri::WebviewWindow,
    contents: String,
    default_name: String,
) -> Result<bool, String> {
    use tauri_plugin_dialog::DialogExt;

    if contents.len() as u64 > MAX_THEME_FILE_BYTES {
        return Err("Theme is too large to export (max 5 MB)".into());
    }
    let stem: String = default_name
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(64)
        .collect();
    let stem = if stem.trim_matches('_').is_empty() {
        "snipclip-theme".to_string()
    } else {
        stem
    };
    let Some(picked) = window
        .dialog()
        .file()
        .set_parent(&window)
        .add_filter("Theme", &["json"])
        .set_file_name(format!("{stem}.json"))
        .blocking_save_file()
    else {
        return Ok(false);
    };
    let mut path = picked.into_path().map_err(|e| e.to_string())?;
    if !has_json_extension(&path) {
        let mut name = path.as_os_str().to_owned();
        name.push(".json");
        path = PathBuf::from(name);
    }
    fs::write(&path, contents).map_err(|e| e.to_string())?;
    Ok(true)
}

/// A background image picked in a native open dialog, or `None` when it was cancelled.
#[tauri::command]
pub async fn pick_background_image(window: tauri::WebviewWindow) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;

    let Some(picked) = window
        .dialog()
        .file()
        .set_parent(&window)
        .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
        .blocking_pick_file()
    else {
        return Ok(None);
    };
    read_image_as_data_url(&picked.into_path().map_err(|e| e.to_string())?).map(Some)
}

/// Read a theme JSON picked in a native open dialog (max 5 MB, `.json` only).
/// Returns `None` when the dialog was cancelled.
#[tauri::command]
pub async fn import_theme_file(window: tauri::WebviewWindow) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;

    let Some(picked) = window
        .dialog()
        .file()
        .set_parent(&window)
        .add_filter("Theme", &["json"])
        .blocking_pick_file()
    else {
        return Ok(None);
    };
    let path = picked.into_path().map_err(|e| e.to_string())?;
    read_theme_file(&path).map(Some)
}

fn has_json_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("json"))
}

fn read_theme_file(path: &Path) -> Result<String, String> {
    if !has_json_extension(path) {
        return Err("Theme files must be .json".into());
    }
    let meta = fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("Not a file".into());
    }
    if meta.len() > MAX_THEME_FILE_BYTES {
        return Err("Theme file is too large (max 5 MB)".into());
    }
    fs::read_to_string(path).map_err(|e| e.to_string())
}

/// Paint the opaque windows with the theme's app colour so the native background matches
/// the webview — no grey #1e2021 flash for light / custom themes, and glass panels sit on
/// the right colour instead of the config default. Also applies the main window's
/// Mica / Acrylic backdrop (Windows only); re-run on OS theme changes so "system" follows live.
pub fn sync_window_backgrounds(app: &AppHandle, settings: &crate::db::AppSettings) {
    let main = app.get_webview_window("main");
    let light = match settings.theme_mode.as_str() {
        "light" => true,
        // Follow Windows — the main window reports the OS app theme
        "system" => main
            .clone()
            .or_else(|| app.webview_windows().into_values().next())
            .and_then(|w| w.theme().ok())
            .is_some_and(|t| t == tauri::Theme::Light),
        _ => false,
    };
    let preset = if light { "#f3f3f3" } else { "#1e2021" };
    let custom = if settings.theme_use_custom {
        settings
            .theme_custom
            .as_ref()
            .and_then(|c| c.get("app"))
            .and_then(|v| v.as_str())
    } else {
        None
    };
    let Some((r, g, b)) = custom.and_then(parse_hex_rgb).or_else(|| parse_hex_rgb(preset)) else {
        return;
    };
    let opaque = tauri::window::Color(r, g, b, 255);

    if let Some(win) = main {
        let backdrop = apply_backdrop(&win, &settings.theme_backdrop, light, (r, g, b));
        // Fully transparent background lets the material show through the webview
        let bg = if backdrop {
            tauri::window::Color(0, 0, 0, 0)
        } else {
            opaque
        };
        let _ = win.set_background_color(Some(bg));
    }
    if let Some(win) = app.get_webview_window("video_editor") {
        let _ = win.set_background_color(Some(opaque));
    }
}

/// Set (or clear) the native window material. Returns true when a backdrop is active.
#[cfg(windows)]
fn apply_backdrop(
    win: &tauri::WebviewWindow,
    backdrop: &str,
    light: bool,
    (r, g, b): (u8, u8, u8),
) -> bool {
    use tauri::window::{Color, Effect, EffectsBuilder};

    // Tauri swallows unsupported-OS errors from set_effects, so gate on the build ourselves —
    // otherwise a transparent background with no material leaves the window see-through.
    let build = windows_build();
    let effects = match backdrop {
        "mica" if build >= 22000 => Some(
            EffectsBuilder::new()
                .effect(if light { Effect::MicaLight } else { Effect::MicaDark })
                .build(),
        ),
        // Tint the blur with the app colour so text contrast holds over busy wallpapers
        "acrylic" if build >= 17763 => Some(
            EffectsBuilder::new()
                .effect(Effect::Acrylic)
                .color(Color(r, g, b, 0x99))
                .build(),
        ),
        _ => None,
    };
    let wanted = effects.is_some();
    win.set_effects(effects).is_ok() && wanted
}

/// Windows build number (22000+ = Windows 11), or 0 if it cannot be read.
#[cfg(windows)]
fn windows_build() -> u32 {
    #[repr(C)]
    #[allow(dead_code)] // layout mirrors OSVERSIONINFOW; only `build` is read
    struct OsVersionInfoW {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        csd_version: [u16; 128],
    }
    #[link(name = "ntdll")]
    extern "system" {
        fn RtlGetVersion(info: *mut OsVersionInfoW) -> i32;
    }
    let mut info = OsVersionInfoW {
        size: std::mem::size_of::<OsVersionInfoW>() as u32,
        major: 0,
        minor: 0,
        build: 0,
        platform: 0,
        csd_version: [0; 128],
    };
    // SAFETY: RtlGetVersion fills a caller-owned OSVERSIONINFOW whose size field is set.
    // Unlike GetVersionEx it is not subject to manifest-based version lies.
    if unsafe { RtlGetVersion(&mut info) } == 0 {
        info.build
    } else {
        0
    }
}

#[cfg(not(windows))]
fn apply_backdrop(
    _win: &tauri::WebviewWindow,
    _backdrop: &str,
    _light: bool,
    _rgb: (u8, u8, u8),
) -> bool {
    false
}

fn parse_hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let raw = hex.trim().trim_start_matches('#');
    if !raw.is_ascii() {
        return None;
    }
    let channel = |s: &str| u8::from_str_radix(s, 16).ok();
    match raw.len() {
        3 => Some((
            channel(&raw[0..1].repeat(2))?,
            channel(&raw[1..2].repeat(2))?,
            channel(&raw[2..3].repeat(2))?,
        )),
        6 | 8 => Some((channel(&raw[0..2])?, channel(&raw[2..4])?, channel(&raw[4..6])?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(id: &str) -> ThemePack {
        ThemePack {
            id: id.into(),
            name: "t".into(),
            theme_mode: "dark".into(),
            accent_color: "cyan".into(),
            colors: None,
            glassmorphic: false,
            translucency: 0,
            background_image: None,
            created_at: String::new(),
        }
    }

    fn scratch_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("snipclip-themes-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn traversal_ids_are_rejected() {
        for bad in [
            "",
            "..",
            ".",
            "../x",
            "..\\..\\X",
            "a/b",
            "a\\b",
            "C:evil",
            "x.png",
            "id with space",
            "id\0nul",
            &"a".repeat(65),
        ] {
            assert!(validate_id(bad).is_err(), "should reject {bad:?}");
        }
        for good in ["active", "abc_DEF-123", &Uuid::new_v4().to_string(), &"a".repeat(64)] {
            assert!(validate_id(good).is_ok(), "should accept {good:?}");
        }
    }

    #[test]
    fn bg_path_stays_inside_dir() {
        let dir = scratch_dir();
        assert!(bg_file_path(&dir, "..\\..\\X", "png").is_err());
        assert!(bg_file_path(&dir, "../../X", "png").is_err());
        let ok = bg_file_path(&dir, "abc-1", "png").unwrap();
        assert_eq!(ok.parent(), Some(dir.as_path()));
        assert_eq!(ok.file_name().unwrap(), "abc-1.png");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_write_replaces_and_leaves_no_temp() {
        let dir = scratch_dir();
        let target = dir.join("themes.json");
        write_atomic(&target, b"one").unwrap();
        write_atomic(&target, b"two").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "two");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn theme_limit_is_an_error_not_a_silent_drop() {
        let mut themes: Vec<ThemePack> = (0..MAX_THEMES).map(|i| pack(&format!("id-{i}"))).collect();
        let err = upsert_pack(&mut themes, pack("one-too-many")).unwrap_err();
        assert!(err.contains("Theme limit reached (40)"));
        assert_eq!(themes.len(), MAX_THEMES);
        assert_eq!(themes[0].id, "id-0");
        // updating an existing theme at the limit still works
        let mut updated = pack("id-3");
        updated.name = "renamed".into();
        upsert_pack(&mut themes, updated).unwrap();
        assert_eq!(themes[3].name, "renamed");
    }

    #[test]
    fn theme_file_reads_are_capped_and_json_only() {
        let dir = scratch_dir();
        let txt = dir.join("a.txt");
        fs::write(&txt, "{}").unwrap();
        assert!(read_theme_file(&txt).is_err());
        let ok = dir.join("a.JSON");
        fs::write(&ok, "{}").unwrap();
        assert_eq!(read_theme_file(&ok).unwrap(), "{}");
        let big = dir.join("big.json");
        fs::write(&big, vec![b' '; MAX_THEME_FILE_BYTES as usize + 1]).unwrap();
        assert!(read_theme_file(&big).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
