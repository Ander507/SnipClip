use base64::{engine::general_purpose::STANDARD as B64, Engine};
use chrono::{DateTime, Utc};
use crate::vault::VaultKey;
use rusqlite::types::{ToSqlOutput, Value, ValueRef};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

pub const DEFAULT_HOTKEY_CLIPBOARD: &str = "Control+Shift+V";
pub const DEFAULT_HOTKEY_SNIP: &str = "Control+Shift+S";
pub const DEFAULT_HOTKEY_RECORD: &str = "Control+Shift+R";
pub const DEFAULT_HOTKEY_DOCK: &str = "Control+Shift+D";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardItem {
    pub id: i64,
    pub content_type: String,
    pub content: String,
    pub preview: String,
    pub is_pinned: bool,
    pub created_at: String,
    /// Process that owned the clipboard (e.g. "Code.exe"). None for snips and older rows.
    #[serde(default)]
    pub source_app: Option<String>,
    /// Pixel size for image / screenshot items.
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    /// True when `content` is only the first `LIST_CONTENT_MAX_CHARS` characters of a longer
    /// text (list / event payloads). Fetch the full item with `get_item` before using it.
    #[serde(default)]
    pub content_truncated: bool,
    /// Full length of the text in characters; only set when `content_truncated`.
    #[serde(default)]
    pub content_length: Option<usize>,
}

/// Longest text (in characters) sent to the frontend in list / search / event payloads.
pub const LIST_CONTENT_MAX_CHARS: usize = 8192;

/// Types whose `content` is never shortened in list payloads: images are already blanked,
/// video / gif content is a file path, and translated / math rows are small and the
/// frontend parses structure out of them (translation + original split).
const LIST_FULL_CONTENT_TYPES: &str = "'image', 'screenshot', 'video', 'gif', 'translated', 'math'";

fn keeps_full_content(content_type: &str) -> bool {
    matches!(
        content_type,
        "image" | "screenshot" | "video" | "gif" | "translated" | "math"
    )
}

/// SELECT column list for list-style queries (`prefix` is a table alias like `"i."`, or `""`).
/// Same first nine columns as `item_from_row`, plus the full character count as a tenth.
fn list_columns(prefix: &str) -> String {
    let p = prefix;
    format!(
        "{p}id, {p}content_type,
         CASE WHEN {p}content_type IN ('image', 'screenshot') THEN ''
              WHEN {p}content_type IN ({LIST_FULL_CONTENT_TYPES}) THEN {p}content
              ELSE substr({p}content, 1, {LIST_CONTENT_MAX_CHARS}) END,
         {p}preview, {p}is_pinned, {p}created_at, {p}source_app, {p}width, {p}height,
         CASE WHEN {p}content_type IN ({LIST_FULL_CONTENT_TYPES}) THEN 0
              ELSE length({p}content) END"
    )
}

/// Where a clip is in the list.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    pub is_pinned: bool,
    pub created_at: String,
    pub id: i64,
}

/// Pictures travel as text (a data URL) but are stored as they are, which takes a quarter less
/// space. Versions before 2 stored the text, and such clips stay that way.
fn to_store<'a>(content_type: &str, content: &'a str) -> ToSqlOutput<'a> {
    if matches!(content_type, "image" | "screenshot") {
        let bytes = content
            .split_once(";base64,")
            .and_then(|(_, b64)| B64.decode(b64).ok())
            .filter(|bytes| picture_url(bytes).is_some_and(|url| url == content));
        if let Some(bytes) = bytes {
            return ToSqlOutput::Owned(Value::Blob(bytes));
        }
    }
    ToSqlOutput::Borrowed(ValueRef::Text(content.as_bytes()))
}

fn picture_url(bytes: &[u8]) -> Option<String> {
    let kind = match image::guess_format(bytes).ok()? {
        image::ImageFormat::Png => "png",
        image::ImageFormat::Jpeg => "jpeg",
        image::ImageFormat::WebP => "webp",
        _ => return None,
    };
    Some(format!("data:image/{kind};base64,{}", B64.encode(bytes)))
}

fn from_store(value: ValueRef<'_>) -> rusqlite::Result<String> {
    match value {
        ValueRef::Blob(bytes) => Ok(picture_url(bytes).unwrap_or_default()),
        other => Ok(other.as_str()?.to_string()),
    }
}

/// Optional capture metadata stored alongside a new item.
#[derive(Debug, Clone, Default)]
pub struct ItemMeta {
    pub source_app: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Shared row mapper — every ClipboardItem SELECT returns these columns in this order:
/// `id, content_type, content, preview, is_pinned, created_at, source_app, width, height`.
fn item_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ClipboardItem> {
    Ok(ClipboardItem {
        id: row.get(0)?,
        content_type: row.get(1)?,
        content: from_store(row.get_ref(2)?)?,
        preview: row.get(3)?,
        is_pinned: row.get::<_, i64>(4)? != 0,
        created_at: row.get(5)?,
        source_app: row.get(6)?,
        width: row.get::<_, Option<i64>>(7)?.and_then(|v| u32::try_from(v).ok()),
        height: row.get::<_, Option<i64>>(8)?.and_then(|v| u32::try_from(v).ok()),
        content_truncated: false,
        content_length: None,
    })
}

/// Mapper for `list_columns`: like `item_from_row`, with truncation info from column 9.
fn list_item_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ClipboardItem> {
    let mut item = item_from_row(row)?;
    let full_len = row.get::<_, i64>(9)?.max(0) as usize;
    if full_len > LIST_CONTENT_MAX_CHARS {
        item.content_truncated = true;
        item.content_length = Some(full_len);
    }
    Ok(item)
}

impl ClipboardItem {
    /// Strip heavy payloads before sending to the frontend: image data is dropped and long
    /// text is cut to `LIST_CONTENT_MAX_CHARS` (flagged via `content_truncated`).
    pub fn for_event(&self) -> Self {
        let mut clone = self.clone();
        if clone.content_type == "image" || clone.content_type == "screenshot" {
            clone.content = String::new();
        } else if !keeps_full_content(&clone.content_type) {
            if let Some((cut, total)) = truncate_chars(&clone.content, LIST_CONTENT_MAX_CHARS) {
                clone.content = cut;
                clone.content_truncated = true;
                clone.content_length = Some(total);
            }
        }
        clone
    }
}

/// `Some((first max_chars characters, total character count))` when `text` is longer than
/// `max_chars`, else `None`.
fn truncate_chars(text: &str, max_chars: usize) -> Option<(String, usize)> {
    // Fast reject: byte length bounds the character count from above.
    if text.len() <= max_chars {
        return None;
    }
    let mut chars = text.char_indices();
    let cut = chars.nth(max_chars).map(|(i, _)| i)?;
    Some((text[..cut].to_string(), text.chars().count()))
}

pub const CLEAR_INTERVAL_NEVER: &str = "never";
pub const CLEAR_INTERVAL_REBOOT: &str = "reboot";
pub const CLEAR_INTERVAL_DAILY: &str = "daily";
pub const CLEAR_INTERVAL_WEEKLY: &str = "weekly";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub hotkey_clipboard: String,
    pub hotkey_snip: String,
    #[serde(default = "default_hotkey_record")]
    pub hotkey_record: String,
    /// Floating Win+V-style clipboard popup. Default Control+Shift+D.
    #[serde(default = "default_hotkey_dock")]
    pub hotkey_dock: String,
    /// Wipe unpinned items when a new OS boot is detected.
    pub clear_on_boot: bool,
    /// "never" | "reboot" | "daily" | "weekly"
    pub clear_interval: String,
    /// Unix timestamp of last auto-clear run (internal bookkeeping).
    pub last_cleanup: i64,
    /// Launch SnipClip at login (tray / --minimized).
    pub launch_at_startup: bool,
    /// "dark" | "light" | "system"
    pub theme_mode: String,
    /// Preset id ("mint", "blue", … see ACCENT_PRESETS) or a lowercase "#rrggbb" hex.
    pub accent_color: String,
    #[serde(default)]
    pub theme_use_custom: bool,
    #[serde(default)]
    pub theme_custom: Option<serde_json::Value>,
    #[serde(default)]
    pub theme_glassmorphic: bool,
    /// 0–100 surface translucency
    #[serde(default)]
    pub theme_translucency: u8,
    /// data URL or theme-bg relative filename
    #[serde(default)]
    pub theme_background_image: Option<String>,
    /// Process names whose clipboard writes are not stored (e.g. "WhisperFlow.exe").
    #[serde(default)]
    pub ignore_list: Vec<String>,
    /// When true, the snip button waits before opening the overlay (stealth capture).
    #[serde(default)]
    pub snip_delay_enabled: bool,
    /// Show the mouse pointer in screen recordings.
    #[serde(default = "default_true")]
    pub record_cursor: bool,
    /// Never store copies made in a password manager, even when it does not mark them.
    #[serde(default = "default_true")]
    pub ignore_password_managers: bool,
    /// Opens the clipboard popup, next to `hotkey_dock`.
    #[serde(default = "default_hotkey_palette")]
    pub hotkey_palette: String,
    /// Milliseconds to wait before snip overlay (e.g. 3000).
    #[serde(default = "default_snip_delay_ms")]
    pub snip_delay_ms: u32,
    /// Ordered library tab ids that are visible in the sidebar.
    #[serde(default = "default_sidebar_tabs")]
    pub sidebar_tabs: Vec<String>,
    /// When true, plain text copies are auto-translated into `auto_translate_target_lang`.
    #[serde(default)]
    pub auto_translate_enabled: bool,
    /// ISO 639-1 target language (e.g. "en", "da"). Default English.
    #[serde(default = "default_auto_translate_target_lang")]
    pub auto_translate_target_lang: String,
    /// When true, solvable arithmetic is stored as math with a result badge (clipboard stays raw).
    #[serde(default)]
    pub auto_eval_math: bool,
    /// When true, Enter in the popup/dock pastes into the previous app (SendInput). Off by default.
    #[serde(default)]
    pub direct_paste_enabled: bool,
    /// Slim Win+V-style vault layout (narrow floating card).
    #[serde(default)]
    pub compact_dock: bool,
    /// Keep the main vault window above other apps.
    #[serde(default)]
    pub main_always_on_top: bool,
    /// Max unpinned items retained (50–100,000). Pinned items are never trimmed by this.
    #[serde(default = "default_max_history")]
    pub max_history: u32,
    /// UI scale percent (90–125).
    #[serde(default = "default_ui_scale")]
    pub ui_scale: u32,
    /// Native window material behind the main window: "none" | "mica" | "acrylic".
    #[serde(default = "default_theme_backdrop")]
    pub theme_backdrop: String,
    /// Frontend-owned UI preferences blob — stored verbatim, schema lives in the UI.
    #[serde(default)]
    pub ui_prefs: Option<serde_json::Value>,
    /// User's own KLIPY GIF API key. Empty = fall back to the key baked in at build time.
    #[serde(default)]
    pub klipy_api_key: String,
    /// Instant replay: keep the last N seconds of the screen in a rolling buffer.
    #[serde(default)]
    pub replay_enabled: bool,
    #[serde(default = "default_replay_seconds")]
    pub replay_seconds: u32,
    #[serde(default = "default_replay_hotkey")]
    pub replay_hotkey: String,
    #[serde(default = "default_replay_fps")]
    pub replay_fps: u32,
    /// "low" | "medium" | "high"
    #[serde(default = "default_replay_quality")]
    pub replay_quality: String,
    /// "native" | "1080p" | "720p"
    #[serde(default = "default_replay_resolution")]
    pub replay_resolution: String,
    #[serde(default = "default_true")]
    pub replay_audio: bool,
    /// DXGI output index (0 = primary on most setups).
    #[serde(default)]
    pub replay_monitor: u32,
    /// Corner "Clip saved" toast (never takes focus).
    #[serde(default = "default_true")]
    pub replay_notify_popup: bool,
    /// Save chime. Note: desktop audio capture records it into later clips.
    #[serde(default = "default_true")]
    pub replay_notify_sound: bool,
}

pub const DEFAULT_HOTKEY_REPLAY: &str = "Control+Shift+F10";

fn default_replay_seconds() -> u32 {
    30
}

fn default_replay_hotkey() -> String {
    DEFAULT_HOTKEY_REPLAY.to_string()
}

fn default_replay_fps() -> u32 {
    60
}

fn default_replay_quality() -> String {
    "medium".to_string()
}

fn default_replay_resolution() -> String {
    "native".to_string()
}

fn default_true() -> bool {
    true
}

fn normalize_replay_quality(v: &str) -> String {
    match v {
        "low" | "medium" | "high" => v.to_string(),
        _ => default_replay_quality(),
    }
}

fn normalize_replay_resolution(v: &str) -> String {
    match v {
        "native" | "1080p" | "720p" => v.to_string(),
        _ => default_replay_resolution(),
    }
}

fn default_snip_delay_ms() -> u32 {
    3000
}

fn default_auto_translate_target_lang() -> String {
    "en".into()
}

fn default_max_history() -> u32 {
    1000
}

fn default_ui_scale() -> u32 {
    100
}

fn clamp_max_history(n: u32) -> u32 {
    n.clamp(50, 100_000)
}

fn clamp_ui_scale(n: u32) -> u32 {
    n.clamp(90, 125)
}

fn default_theme_backdrop() -> String {
    "none".into()
}

const ACCENT_PRESETS: &[&str] = &[
    "mint", "cyan", "blue", "indigo", "purple", "pink", "red", "orange", "yellow", "green",
];

fn normalize_theme_mode(raw: &str) -> String {
    match raw {
        "light" | "system" => raw.to_string(),
        _ => "dark".to_string(),
    }
}

/// Preset accent id, or a custom `#rrggbb` (stored lowercase). Anything else → mint.
fn normalize_accent_color(raw: &str) -> String {
    if ACCENT_PRESETS.contains(&raw) {
        return raw.to_string();
    }
    let is_hex = raw.len() == 7
        && raw.starts_with('#')
        && raw[1..].chars().all(|c| c.is_ascii_hexdigit());
    if is_hex {
        raw.to_ascii_lowercase()
    } else {
        "mint".to_string()
    }
}

fn normalize_theme_backdrop(raw: &str) -> String {
    match raw {
        "mica" | "acrylic" => raw.to_string(),
        _ => default_theme_backdrop(),
    }
}

fn default_hotkey_record() -> String {
    DEFAULT_HOTKEY_RECORD.to_string()
}

fn default_hotkey_dock() -> String {
    DEFAULT_HOTKEY_DOCK.to_string()
}

fn default_hotkey_palette() -> String {
    "Alt+C".into()
}

pub fn default_sidebar_tabs() -> Vec<String> {
    vec![
        "all".into(),
        "text".into(),
        "images".into(),
        "screenshots".into(),
        "videos".into(),
        "math".into(),
        "links".into(),
        "pinned".into(),
    ]
}

/// The sidebar category that lists an item of this content type. Must match the
/// filters in `Database::list`; `category_counts_match_list` enforces that.
fn category_of_content_type(content_type: &str) -> Option<&'static str> {
    match content_type {
        "text" | "translated" => Some("text"),
        "image" => Some("images"),
        "screenshot" => Some("screenshots"),
        "video" | "gif" => Some("videos"),
        "link" => Some("links"),
        "math" => Some("math"),
        _ => None,
    }
}

const SIDEBAR_TAB_IDS: &[&str] = &[
    "all",
    "text",
    "images",
    "screenshots",
    "videos",
    "math",
    "links",
    "pinned",
];

pub fn normalize_sidebar_tabs(tabs: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in tabs {
        let id = raw.trim().to_ascii_lowercase();
        if !SIDEBAR_TAB_IDS.contains(&id.as_str()) {
            continue;
        }
        if out.iter().any(|e| e == &id) {
            continue;
        }
        out.push(id);
    }
    if out.is_empty() {
        return default_sidebar_tabs();
    }
    // Always keep "all" available — prepend if user hid everything else oddly
    if !out.iter().any(|t| t == "all") {
        out.insert(0, "all".into());
    }
    out
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            hotkey_clipboard: DEFAULT_HOTKEY_CLIPBOARD.to_string(),
            hotkey_snip: DEFAULT_HOTKEY_SNIP.to_string(),
            hotkey_record: DEFAULT_HOTKEY_RECORD.to_string(),
            hotkey_dock: DEFAULT_HOTKEY_DOCK.to_string(),
            clear_on_boot: false,
            clear_interval: CLEAR_INTERVAL_NEVER.to_string(),
            last_cleanup: 0,
            launch_at_startup: false,
            theme_mode: "dark".to_string(),
            accent_color: "mint".to_string(),
            theme_use_custom: false,
            theme_custom: None,
            theme_glassmorphic: false,
            theme_translucency: 0,
            theme_background_image: None,
            ignore_list: Vec::new(),
            snip_delay_enabled: false,
            record_cursor: true,
            ignore_password_managers: true,
            hotkey_palette: default_hotkey_palette(),
            snip_delay_ms: default_snip_delay_ms(),
            sidebar_tabs: default_sidebar_tabs(),
            auto_translate_enabled: false,
            auto_translate_target_lang: default_auto_translate_target_lang(),
            auto_eval_math: false,
            direct_paste_enabled: false,
            compact_dock: false,
            main_always_on_top: false,
            max_history: default_max_history(),
            ui_scale: default_ui_scale(),
            theme_backdrop: default_theme_backdrop(),
            ui_prefs: None,
            klipy_api_key: String::new(),
            replay_enabled: false,
            replay_seconds: default_replay_seconds(),
            replay_hotkey: default_replay_hotkey(),
            replay_fps: default_replay_fps(),
            replay_quality: default_replay_quality(),
            replay_resolution: default_replay_resolution(),
            replay_audio: true,
            replay_monitor: 0,
            replay_notify_popup: true,
            replay_notify_sound: true,
        }
    }
}

pub fn normalize_ignore_list(names: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in names {
        let name = raw.trim();
        if name.is_empty() || name.len() > 64 {
            continue;
        }
        if out
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(name))
        {
            continue;
        }
        out.push(name.to_string());
        if out.len() >= 32 {
            break;
        }
    }
    out
}

fn parse_ignore_list(raw: String) -> Vec<String> {
    if let Ok(list) = serde_json::from_str::<Vec<String>>(&raw) {
        return normalize_ignore_list(list);
    }
    normalize_ignore_list(raw.split(',').map(|s| s.trim().to_string()).collect())
}

/// SQL function `has(needle, text)`: is `needle` anywhere in `text`, ignoring case? LIKE knows
/// only the case of A to Z, so it does not find "ÆBLE" for "æble". This is not slower.
fn add_text_search(conn: &Connection) -> rusqlite::Result<()> {
    use rusqlite::functions::FunctionFlags;

    enum Needle {
        Pattern(regex::Regex),
        /// too long for a pattern
        Long(String),
    }

    conn.create_scalar_function(
        "has",
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            // made once per search, not per clip
            let needle = ctx.get_or_create_aux(0, |value| -> Result<_, rusqlite::types::FromSqlError> {
                let text = value.as_str()?;
                Ok(match regex::RegexBuilder::new(&regex::escape(text)).case_insensitive(true).build() {
                    Ok(pattern) => Needle::Pattern(pattern),
                    Err(_) => Needle::Long(text.to_lowercase()),
                })
            })?;
            let Ok(text) = ctx.get_raw(1).as_str() else {
                return Ok(false);
            };
            Ok(match &*needle {
                Needle::Pattern(pattern) => pattern.is_match(text),
                Needle::Long(needle) => text.len() >= needle.len() / 2 && text.to_lowercase().contains(needle),
            })
        },
    )
}

/// Bump when the table layout changes, and add the step to `apply_schema`.
/// 2: pictures are stored as they are, see `to_store`. Nothing to upgrade.
pub const SCHEMA_VERSION: i64 = 2;

pub const NEWER_VERSION: &str =
    "This library was made by a newer version of SnipClip. Update SnipClip to open it.";

pub fn schema_version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
}

/// The key v1.8.1 stored next to the clips it was meant to protect.
pub fn legacy_vault_key(conn: &Connection) -> Option<VaultKey> {
    let bytes = |name: &str| -> Option<Vec<u8>> {
        let json: String = conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [name], |r| r.get(0))
            .ok()?;
        serde_json::from_str(&json).ok()
    };
    Some(VaultKey {
        key: bytes("vault_password_hash")?.try_into().ok()?,
        salt: bytes("vault_password_salt")?.try_into().ok()?,
    })
}

pub fn forget_legacy_password(conn: &Connection) -> Result<(), String> {
    conn.execute(
        "DELETE FROM settings WHERE key IN ('vault_password_hash', 'vault_password_salt')",
        [],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

pub struct Database {
    conn: Mutex<Connection>,
    /// Set while the library is encrypted.
    key: Mutex<Option<VaultKey>>,
    /// The connection is an empty in-memory stand-in until the password is entered.
    locked: AtomicBool,
    /// The clip deleted last, while it can still be brought back. Only ever in memory.
    deleted: Mutex<Option<Deleted>>,
}

struct Deleted {
    /// Tells two deletions of the same clip apart.
    serial: u64,
    id: i64,
    item: Option<Vec<Value>>,
    files: Vec<Vec<Value>>,
}

const DELETED_COLUMNS: &str = "id, content_type, preview, is_pinned, created_at, use_count, \
    last_used_at, source_app, width, height, content";

/// It overwrites what is deleted, like the library itself.
const SEARCH_INDEX: &str = "
    CREATE VIRTUAL TABLE IF NOT EXISTS items_fts USING fts5(
        body,
        content_type UNINDEXED,
        tokenize = 'porter unicode61'
    );
    INSERT INTO items_fts(items_fts, rank) VALUES ('secure-delete', 1);
";

/// Created after `move_content_last`, because rebuilding the table drops its indexes.
/// `idx_items_pinned` is gone on purpose: the composite index covers it and also serves the
/// list ordering without a sort.
const ITEM_INDEXES: &str = "
    DROP INDEX IF EXISTS idx_items_pinned;
    CREATE INDEX IF NOT EXISTS idx_items_created ON items(created_at DESC);
    CREATE INDEX IF NOT EXISTS idx_items_type ON items(content_type);
    CREATE INDEX IF NOT EXISTS idx_items_pinned_created ON items(is_pinned DESC, created_at DESC);
    CREATE INDEX IF NOT EXISTS idx_items_best ON items(
        is_pinned DESC, min(use_count, 5) DESC, COALESCE(last_used_at, created_at) DESC);
    CREATE TABLE IF NOT EXISTS screenshot_files (
        path TEXT PRIMARY KEY NOT NULL,
        item_id INTEGER NOT NULL,
        fingerprint TEXT NOT NULL
    );
    CREATE TRIGGER IF NOT EXISTS forget_screenshot_files AFTER DELETE ON items
    BEGIN
        DELETE FROM screenshot_files WHERE item_id = OLD.id;
    END;
";

impl Database {
    pub fn open(path: PathBuf) -> Result<Self, String> {
        Self::from_connection(Self::connect(&path, None)?, None, false)
    }

    #[cfg(test)]
    pub fn open_with_key(path: &Path, key: VaultKey) -> Result<Self, String> {
        Self::from_connection(Self::connect(path, Some(&key))?, Some(key), false)
    }

    /// Stand-in for a library whose password has not been entered. It touches no files and
    /// refuses clips and settings, which would be lost.
    pub fn locked_placeholder() -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|e| e.to_string())?;
        Self::apply_schema(&conn)?;
        Self::from_connection(conn, None, true)
    }

    fn from_connection(
        conn: Connection,
        key: Option<VaultKey>,
        locked: bool,
    ) -> Result<Self, String> {
        let db = Self {
            conn: Mutex::new(conn),
            key: Mutex::new(key),
            locked: AtomicBool::new(locked),
            deleted: Mutex::new(None),
        };
        db.ensure_default_settings()?;
        db.ensure_fts_populated()?;
        Ok(db)
    }

    /// Open a library file and bring its layout up to date.
    pub fn connect(path: &Path, key: Option<&VaultKey>) -> Result<Connection, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let conn = Connection::open(path).map_err(|e| e.to_string())?;
        if let Some(key) = key {
            crate::vault::apply_key(&conn, key).map_err(|e| e.to_string())?;
            // Temporary files would not be encrypted
            conn.execute_batch("PRAGMA temp_store = MEMORY;").map_err(|e| e.to_string())?;
        }
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        if let Err(e) = schema_version(&conn) {
            let unreadable = e.sqlite_error_code() == Some(rusqlite::ErrorCode::NotADatabase);
            return Err(if key.is_some() && unreadable {
                crate::password::WRONG_PASSWORD.into()
            } else {
                e.to_string()
            });
        }
        Self::apply_schema(&conn)?;
        Ok(conn)
    }

    /// Replace the stand-in with the real library.
    pub fn unlock_with(&self, conn: Connection, key: VaultKey) -> Result<(), String> {
        self.exclusive(|slot, slot_key| {
            *slot = conn;
            *slot_key = Some(key);
            Ok(())
        })?;
        self.locked.store(false, Ordering::SeqCst);
        self.ensure_default_settings()?;
        self.ensure_fts_populated()
    }

    /// Run `work` with nothing else able to use the library.
    pub fn exclusive<T>(
        &self,
        work: impl FnOnce(&mut Connection, &mut Option<VaultKey>) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut key = self.key.lock().map_err(|e| e.to_string())?;
        work(&mut conn, &mut key)
    }

    pub fn key(&self) -> Option<VaultKey> {
        self.key.lock().ok().and_then(|k| *k)
    }

    pub fn is_locked(&self) -> bool {
        self.locked.load(Ordering::SeqCst)
    }

    fn refuse_if_locked(&self) -> Result<(), String> {
        if self.is_locked() {
            return Err(crate::password::LOCKED.into());
        }
        Ok(())
    }

    /// True while the password v1.8.1 stored is still in the settings.
    pub fn has_legacy_password(&self) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        Ok(legacy_vault_key(&conn).is_some())
    }

    /// Keep a copy of the library as it was before a layout change rewrites its table.
    fn backup_before_upgrade(conn: &Connection, version: i64) -> Result<(), String> {
        const ADDED: [&str; 5] = ["use_count", "last_used_at", "source_app", "width", "height"];
        let columns = Self::item_columns(conn)?;
        let current = columns.last().map(String::as_str) == Some("content")
            && ADDED.iter().all(|c| columns.iter().any(|have| have == c));
        let Some(path) = conn.path().filter(|p| !p.is_empty()) else {
            return Ok(());
        };
        if columns.is_empty() || current {
            return Ok(());
        }
        let failed = |e: String| format!("Could not back up the library before upgrading it: {e}");
        let dir = Path::new(path).with_file_name("backups");
        std::fs::create_dir_all(&dir).map_err(|e| failed(e.to_string()))?;
        let name = format!("before-upgrade-v{version}-{}.db", chrono::Local::now().format("%Y%m%d-%H%M%S"));
        let (dest, tmp) = (dir.join(&name), dir.join(format!("{name}.tmp")));
        let _ = std::fs::remove_file(&tmp);
        let copied = crate::vault::copy_into(conn, &tmp, legacy_vault_key(conn).as_ref())
            .and_then(|()| std::fs::rename(&tmp, &dest).map_err(|e| e.to_string()));
        let _ = std::fs::remove_file(&tmp);
        copied.map_err(failed)
    }

    fn item_columns(conn: &Connection) -> Result<Vec<String>, String> {
        let mut stmt = conn
            .prepare("SELECT name FROM pragma_table_info('items')")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    fn apply_schema(conn: &Connection) -> Result<(), String> {
        add_text_search(conn).map_err(|e| e.to_string())?;
        let version = schema_version(conn).map_err(|e| e.to_string())?;
        if version > SCHEMA_VERSION {
            return Err(NEWER_VERSION.into());
        }
        Self::backup_before_upgrade(conn, version)?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            -- With WAL, NORMAL stays crash-safe and skips an fsync on every single copy.
            PRAGMA synchronous = NORMAL;
            -- Overwrite what is deleted instead of only marking its space as free.
            PRAGMA secure_delete = ON;
            -- `content` is declared last on purpose, see `move_content_last`.
            CREATE TABLE IF NOT EXISTS items (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                content_type TEXT NOT NULL,
                preview TEXT NOT NULL,
                is_pinned INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                use_count INTEGER NOT NULL DEFAULT 0,
                last_used_at TEXT,
                source_app TEXT,
                width INTEGER,
                height INTEGER,
                content TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY NOT NULL,
                value TEXT NOT NULL
            );
            ",
        )
        .map_err(|e| e.to_string())?;
        conn.execute_batch(SEARCH_INDEX).map_err(|e| e.to_string())?;

        // Frecency columns — older vaults predate them, so ignore duplicates.
        let _ = conn.execute(
            "ALTER TABLE items ADD COLUMN use_count INTEGER NOT NULL DEFAULT 0",
            [],
        );
        let _ = conn.execute("ALTER TABLE items ADD COLUMN last_used_at TEXT", []);
        // Item metadata — source process and image pixel size (nullable for older rows).
        let _ = conn.execute("ALTER TABLE items ADD COLUMN source_app TEXT", []);
        let _ = conn.execute("ALTER TABLE items ADD COLUMN width INTEGER", []);
        let _ = conn.execute("ALTER TABLE items ADD COLUMN height INTEGER", []);
        Self::move_content_last(conn)?;
        conn.execute_batch(ITEM_INDEXES).map_err(|e| e.to_string())?;
        if version < 1 {
            // V1 used Alt+F10, which NVIDIA's overlay also takes. Whoever had replay on keeps it.
            conn.execute(
                "DELETE FROM settings WHERE key = 'replay_hotkey' AND value = 'Alt+F10'
                 AND NOT EXISTS (SELECT 1 FROM settings WHERE key = 'replay_enabled' AND value = '1')",
                [],
            )
            .map_err(|e| e.to_string())?;
        }
        Self::wipe_deleted_once(conn);
        if version < SCHEMA_VERSION {
            conn.pragma_update(None, "user_version", SCHEMA_VERSION)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// One-time rebuild for vaults created before `content` was the last column.
    ///
    /// SQLite stores a row's columns in declaration order, and a large value spills into a
    /// chain of overflow pages that has to be walked to reach anything stored behind it. With
    /// `content` (often a multi-MB base64 image) sitting third, every list, search, sort and
    /// history trim read every image in the vault just to get at `preview`, `is_pinned` and
    /// `created_at`: 60 ms instead of 0.2 ms on a 280 MB vault, and far worse on a cold cache.
    fn move_content_last(conn: &Connection) -> Result<(), String> {
        if Self::item_columns(conn)?.last().map(String::as_str) == Some("content") {
            return Ok(());
        }

        let rebuilt = conn.execute_batch(
            "
            BEGIN IMMEDIATE;
            DROP TABLE IF EXISTS items_reordered;
            CREATE TABLE items_reordered (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                content_type TEXT NOT NULL,
                preview TEXT NOT NULL,
                is_pinned INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                use_count INTEGER NOT NULL DEFAULT 0,
                last_used_at TEXT,
                source_app TEXT,
                width INTEGER,
                height INTEGER,
                content TEXT NOT NULL
            );
            INSERT INTO items_reordered
                (id, content_type, preview, is_pinned, created_at, use_count, last_used_at,
                 source_app, width, height, content)
            SELECT id, content_type, preview, is_pinned, created_at, use_count, last_used_at,
                   source_app, width, height, content
            FROM items;
            -- Carry the id counter over, so ids of deleted rows are never handed out again.
            DELETE FROM sqlite_sequence WHERE name = 'items_reordered';
            INSERT INTO sqlite_sequence (name, seq)
                SELECT 'items_reordered', seq FROM sqlite_sequence WHERE name = 'items';
            DROP TABLE items;
            ALTER TABLE items_reordered RENAME TO items;
            COMMIT;
            ",
        );
        if let Err(e) = rebuilt {
            let _ = conn.execute_batch("ROLLBACK;");
            return Err(format!("vault upgrade failed: {e}"));
        }
        // Hand the old table's pages back to the disk; otherwise the file stays twice as big.
        if let Err(e) = conn.execute_batch("VACUUM;") {
            eprintln!("vacuum after vault upgrade skipped: {e}");
        }
        Ok(())
    }

    /// Bump a clip's frecency after it is pasted so it climbs search results.
    pub fn record_use(&self, id: i64) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE items SET use_count = use_count + 1, last_used_at = ?2 WHERE id = ?1",
            params![id, Utc::now().to_rfc3339()],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Indexable body for FTS — skip huge image data-URLs; keep text/link/previews searchable.
    fn fts_body(content_type: &str, content: &str, preview: &str) -> Option<String> {
        match content_type {
            "image" | "screenshot" => None,
            "video" | "gif" => {
                let p = preview.trim();
                if p.is_empty() {
                    None
                } else {
                    Some(p.to_string())
                }
            }
            _ => {
                let mut body = String::new();
                let p = preview.trim();
                if !p.is_empty() && !p.starts_with("data:") {
                    body.push_str(p);
                }
                let c = content.trim();
                if !c.is_empty() && !c.starts_with("data:") {
                    if !body.is_empty() {
                        body.push(' ');
                    }
                    // Cap so a giant paste cannot balloon the FTS index
                    let take = c.chars().take(12_000).collect::<String>();
                    body.push_str(&take);
                }
                if body.trim().is_empty() {
                    None
                } else {
                    Some(body)
                }
            }
        }
    }

    fn fts_upsert_conn(
        conn: &Connection,
        id: i64,
        content_type: &str,
        content: &str,
        preview: &str,
    ) -> Result<(), String> {
        let _ = conn.execute("DELETE FROM items_fts WHERE rowid = ?1", params![id]);
        if let Some(body) = Self::fts_body(content_type, content, preview) {
            conn.execute(
                "INSERT INTO items_fts(rowid, body, content_type) VALUES (?1, ?2, ?3)",
                params![id, body, content_type],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn fts_delete_conn(conn: &Connection, id: i64) -> Result<(), String> {
        conn.execute("DELETE FROM items_fts WHERE rowid = ?1", params![id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn ensure_fts_populated(&self) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let empty: bool = conn
            .query_row("SELECT NOT EXISTS (SELECT 1 FROM items_fts)", [], |row| row.get(0))
            .unwrap_or(true);
        if empty {
            Self::fill_index(&conn)?;
        }
        Ok(())
    }

    /// Put every clip in the (empty) search index.
    fn fill_index(conn: &Connection) -> Result<(), String> {
        // One transaction instead of one fsync per row.
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        {
            let mut stmt = tx
                .prepare(
                    "SELECT id, content_type, content, preview FROM items
                     WHERE content_type NOT IN ('image', 'screenshot')",
                )
                .map_err(|e| e.to_string())?;
            let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
            while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                let clip = (|| -> rusqlite::Result<(i64, String, String, String)> {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })();
                // one unreadable clip must not keep the rest out of the search
                if let Ok((id, kind, content, preview)) = clip {
                    let _ = Self::fts_upsert_conn(&tx, id, &kind, &content, &preview);
                }
            }
        }
        tx.commit().map_err(|e| e.to_string())
    }

    /// Turn free text into a safe FTS5 prefix query (`foo* bar*`).
    fn fts_match_query(raw: &str) -> Option<String> {
        let terms: Vec<String> = raw
            .split_whitespace()
            .filter_map(|w| {
                let cleaned: String = w
                    .chars()
                    .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-' || *c == '.')
                    .collect();
                if cleaned.is_empty() {
                    None
                } else {
                    Some(format!("\"{cleaned}\"*"))
                }
            })
            .collect();
        if terms.is_empty() {
            None
        } else {
            Some(terms.join(" "))
        }
    }

    fn ensure_default_settings(&self) -> Result<(), String> {
        let defaults = AppSettings::default();
        if self.get_setting("hotkey_clipboard")?.is_none() {
            self.set_setting("hotkey_clipboard", &defaults.hotkey_clipboard)?;
        }
        if self.get_setting("hotkey_snip")?.is_none() {
            self.set_setting("hotkey_snip", &defaults.hotkey_snip)?;
        }
        if self.get_setting("hotkey_record")?.is_none() {
            self.set_setting("hotkey_record", &defaults.hotkey_record)?;
        }
        if self.get_setting("hotkey_dock")?.is_none() {
            self.set_setting("hotkey_dock", &defaults.hotkey_dock)?;
        }
        if self.get_setting("clear_on_boot")?.is_none() {
            self.set_setting("clear_on_boot", "0")?;
        }
        if self.get_setting("clear_interval")?.is_none() {
            self.set_setting("clear_interval", CLEAR_INTERVAL_NEVER)?;
        }
        if self.get_setting("last_cleanup")?.is_none() {
            self.set_setting("last_cleanup", "0")?;
        }
        if self.get_setting("launch_at_startup")?.is_none() {
            self.set_setting("launch_at_startup", "0")?;
        }
        if self.get_setting("theme_mode")?.is_none() {
            self.set_setting("theme_mode", "dark")?;
        }
        if self.get_setting("accent_color")?.is_none() {
            self.set_setting("accent_color", "mint")?;
        }
        if self.get_setting("ignore_list")?.is_none() {
            self.set_setting("ignore_list", "[]")?;
        }
        if self.get_setting("sidebar_tabs")?.is_none() {
            let tabs_json =
                serde_json::to_string(&default_sidebar_tabs()).unwrap_or_else(|_| "[]".into());
            self.set_setting("sidebar_tabs", &tabs_json)?;
        }
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT value FROM settings WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn get_settings(&self) -> Result<AppSettings, String> {
        let clear_on_boot = self
            .get_setting("clear_on_boot")?
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let clear_interval = self
            .get_setting("clear_interval")?
            .unwrap_or_else(|| CLEAR_INTERVAL_NEVER.to_string());
        let last_cleanup = self
            .get_setting("last_cleanup")?
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(0);
        let launch_at_startup = self
            .get_setting("launch_at_startup")?
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let theme_mode = normalize_theme_mode(
            self.get_setting("theme_mode")?
                .as_deref()
                .unwrap_or("dark"),
        );
        let accent_color = normalize_accent_color(
            self.get_setting("accent_color")?
                .as_deref()
                .unwrap_or("mint"),
        );
        let theme_backdrop = normalize_theme_backdrop(
            self.get_setting("theme_backdrop")?
                .as_deref()
                .unwrap_or("none"),
        );
        let ui_prefs = self
            .get_setting("ui_prefs")?
            .and_then(|raw| serde_json::from_str(&raw).ok());
        let theme_use_custom = self
            .get_setting("theme_use_custom")?
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let theme_custom = self
            .get_setting("theme_custom")?
            .and_then(|raw| serde_json::from_str(&raw).ok());
        let theme_glassmorphic = self
            .get_setting("theme_glassmorphic")?
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let theme_translucency = self
            .get_setting("theme_translucency")?
            .and_then(|v| v.parse::<u8>().ok())
            .unwrap_or(0)
            .min(100);
        let theme_background_image = self
            .get_setting("theme_background_image")?
            .filter(|s| !s.is_empty());
        let ignore_list = self
            .get_setting("ignore_list")?
            .map(parse_ignore_list)
            .unwrap_or_default();
        let snip_delay_enabled = self
            .get_setting("snip_delay_enabled")?
            .map(|v| v == "1")
            .unwrap_or(false);
        let ignore_password_managers = self
            .get_setting("ignore_password_managers")?
            .map(|v| v != "0")
            .unwrap_or(true);
        let hotkey_palette = self
            .get_setting("hotkey_palette")?
            .unwrap_or_else(default_hotkey_palette);
        let record_cursor = self
            .get_setting("record_cursor")?
            .map(|v| v == "1")
            .unwrap_or(true);
        let snip_delay_ms = self
            .get_setting("snip_delay_ms")?
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or_else(default_snip_delay_ms)
            .clamp(500, 30_000);
        let sidebar_tabs = self
            .get_setting("sidebar_tabs")?
            .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
            .map(normalize_sidebar_tabs)
            .unwrap_or_else(default_sidebar_tabs);
        let auto_translate_enabled = self
            .get_setting("auto_translate_enabled")?
            .map(|v| v == "1")
            .unwrap_or(false);
        let auto_translate_target_lang = self
            .get_setting("auto_translate_target_lang")?
            .map(|s| {
                let t = s.trim().to_ascii_lowercase();
                if t.len() == 2 && t.chars().all(|c| c.is_ascii_alphabetic()) {
                    t
                } else {
                    default_auto_translate_target_lang()
                }
            })
            .unwrap_or_else(default_auto_translate_target_lang);
        let auto_eval_math = self
            .get_setting("auto_eval_math")?
            .map(|v| v == "1")
            .unwrap_or(false);
        let direct_paste_enabled = self
            .get_setting("direct_paste_enabled")?
            .map(|v| v == "1")
            .unwrap_or(false);
        let compact_dock = self
            .get_setting("compact_dock")?
            .map(|v| v == "1")
            .unwrap_or(false);
        let main_always_on_top = self
            .get_setting("main_always_on_top")?
            .map(|v| v == "1")
            .unwrap_or(false);
        let max_history = self
            .get_setting("max_history")?
            .and_then(|v| v.parse::<u32>().ok())
            .map(clamp_max_history)
            .unwrap_or_else(default_max_history);
        let ui_scale = self
            .get_setting("ui_scale")?
            .and_then(|v| v.parse::<u32>().ok())
            .map(clamp_ui_scale)
            .unwrap_or_else(default_ui_scale);
        let klipy_api_key = self
            .get_setting("klipy_api_key")?
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        Ok(AppSettings {
            hotkey_clipboard: self
                .get_setting("hotkey_clipboard")?
                .unwrap_or_else(|| DEFAULT_HOTKEY_CLIPBOARD.to_string()),
            hotkey_snip: self
                .get_setting("hotkey_snip")?
                .unwrap_or_else(|| DEFAULT_HOTKEY_SNIP.to_string()),
            hotkey_record: self
                .get_setting("hotkey_record")?
                .unwrap_or_else(|| DEFAULT_HOTKEY_RECORD.to_string()),
            hotkey_dock: self
                .get_setting("hotkey_dock")?
                .unwrap_or_else(|| DEFAULT_HOTKEY_DOCK.to_string()),
            clear_on_boot,
            clear_interval,
            last_cleanup,
            launch_at_startup,
            theme_mode,
            accent_color,
            theme_use_custom,
            theme_custom,
            theme_glassmorphic,
            theme_translucency,
            theme_background_image,
            ignore_list,
            snip_delay_enabled,
            record_cursor,
            ignore_password_managers,
            hotkey_palette,
            snip_delay_ms,
            sidebar_tabs,
            auto_translate_enabled,
            auto_translate_target_lang,
            auto_eval_math,
            direct_paste_enabled,
            compact_dock,
            main_always_on_top,
            max_history,
            ui_scale,
            theme_backdrop,
            ui_prefs,
            klipy_api_key,
            replay_enabled: self.get_setting("replay_enabled")?.as_deref() == Some("1"),
            replay_seconds: self
                .get_setting("replay_seconds")?
                .and_then(|v| v.parse::<u32>().ok())
                .map(|n| n.clamp(crate::replay::MIN_SECONDS, crate::replay::MAX_SECONDS))
                .unwrap_or_else(default_replay_seconds),
            replay_hotkey: self
                .get_setting("replay_hotkey")?
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(default_replay_hotkey),
            replay_fps: match self.get_setting("replay_fps")?.as_deref() {
                Some("30") => 30,
                _ => 60,
            },
            replay_quality: normalize_replay_quality(
                self.get_setting("replay_quality")?.as_deref().unwrap_or(""),
            ),
            replay_resolution: normalize_replay_resolution(
                self.get_setting("replay_resolution")?.as_deref().unwrap_or(""),
            ),
            replay_audio: self.get_setting("replay_audio")?.as_deref() != Some("0"),
            replay_monitor: self
                .get_setting("replay_monitor")?
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(0)
                .min(15),
            replay_notify_popup: self.get_setting("replay_notify_popup")?.as_deref() != Some("0"),
            replay_notify_sound: self.get_setting("replay_notify_sound")?.as_deref() != Some("0"),
        })
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<(), String> {
        self.refuse_if_locked()?;
        self.set_setting("hotkey_clipboard", &settings.hotkey_clipboard)?;
        self.set_setting("hotkey_snip", &settings.hotkey_snip)?;
        self.set_setting("hotkey_record", &settings.hotkey_record)?;
        self.set_setting("hotkey_dock", &settings.hotkey_dock)?;
        self.set_setting(
            "clear_on_boot",
            if settings.clear_on_boot { "1" } else { "0" },
        )?;
        let interval = match settings.clear_interval.as_str() {
            CLEAR_INTERVAL_REBOOT | CLEAR_INTERVAL_DAILY | CLEAR_INTERVAL_WEEKLY => {
                settings.clear_interval.as_str()
            }
            _ => CLEAR_INTERVAL_NEVER,
        };
        self.set_setting("clear_interval", interval)?;
        self.set_setting(
            "launch_at_startup",
            if settings.launch_at_startup { "1" } else { "0" },
        )?;
        self.set_setting("theme_mode", &normalize_theme_mode(&settings.theme_mode))?;
        self.set_setting(
            "accent_color",
            &normalize_accent_color(&settings.accent_color),
        )?;
        self.set_setting(
            "theme_backdrop",
            &normalize_theme_backdrop(&settings.theme_backdrop),
        )?;
        self.set_setting(
            "theme_use_custom",
            if settings.theme_use_custom { "1" } else { "0" },
        )?;
        if let Some(custom) = &settings.theme_custom {
            let json = serde_json::to_string(custom).unwrap_or_else(|_| "{}".to_string());
            self.set_setting("theme_custom", &json)?;
        } else {
            self.set_setting("theme_custom", "")?;
        }
        self.set_setting(
            "theme_glassmorphic",
            if settings.theme_glassmorphic {
                "1"
            } else {
                "0"
            },
        )?;
        self.set_setting(
            "theme_translucency",
            &settings.theme_translucency.min(100).to_string(),
        )?;
        self.set_setting(
            "theme_background_image",
            settings.theme_background_image.as_deref().unwrap_or(""),
        )?;
        let ignore = normalize_ignore_list(settings.ignore_list.clone());
        let ignore_json = serde_json::to_string(&ignore).unwrap_or_else(|_| "[]".to_string());
        self.set_setting("ignore_list", &ignore_json)?;
        self.set_setting("record_cursor", if settings.record_cursor { "1" } else { "0" })?;
        self.set_setting(
            "ignore_password_managers",
            if settings.ignore_password_managers { "1" } else { "0" },
        )?;
        self.set_setting("hotkey_palette", &settings.hotkey_palette)?;
        self.set_setting(
            "snip_delay_enabled",
            if settings.snip_delay_enabled {
                "1"
            } else {
                "0"
            },
        )?;
        self.set_setting(
            "snip_delay_ms",
            &settings.snip_delay_ms.clamp(500, 30_000).to_string(),
        )?;
        let tabs = normalize_sidebar_tabs(settings.sidebar_tabs.clone());
        let tabs_json = serde_json::to_string(&tabs).unwrap_or_else(|_| "[]".to_string());
        self.set_setting("sidebar_tabs", &tabs_json)?;
        self.set_setting(
            "auto_translate_enabled",
            if settings.auto_translate_enabled {
                "1"
            } else {
                "0"
            },
        )?;
        let lang = {
            let t = settings.auto_translate_target_lang.trim().to_ascii_lowercase();
            if t.len() == 2 && t.chars().all(|c| c.is_ascii_alphabetic()) {
                t
            } else {
                default_auto_translate_target_lang()
            }
        };
        self.set_setting("auto_translate_target_lang", &lang)?;
        self.set_setting(
            "auto_eval_math",
            if settings.auto_eval_math { "1" } else { "0" },
        )?;
        self.set_setting(
            "direct_paste_enabled",
            if settings.direct_paste_enabled {
                "1"
            } else {
                "0"
            },
        )?;
        self.set_setting(
            "compact_dock",
            if settings.compact_dock { "1" } else { "0" },
        )?;
        self.set_setting(
            "main_always_on_top",
            if settings.main_always_on_top { "1" } else { "0" },
        )?;
        self.set_setting(
            "max_history",
            &clamp_max_history(settings.max_history).to_string(),
        )?;
        self.set_setting(
            "ui_scale",
            &clamp_ui_scale(settings.ui_scale).to_string(),
        )?;
        if let Some(prefs) = &settings.ui_prefs {
            let json = serde_json::to_string(prefs).unwrap_or_else(|_| "{}".to_string());
            self.set_setting("ui_prefs", &json)?;
        } else {
            self.set_setting("ui_prefs", "")?;
        }
        self.set_setting("klipy_api_key", settings.klipy_api_key.trim())?;
        self.set_setting("replay_enabled", if settings.replay_enabled { "1" } else { "0" })?;
        self.set_setting(
            "replay_seconds",
            &settings
                .replay_seconds
                .clamp(crate::replay::MIN_SECONDS, crate::replay::MAX_SECONDS)
                .to_string(),
        )?;
        self.set_setting("replay_hotkey", settings.replay_hotkey.trim())?;
        self.set_setting("replay_fps", if settings.replay_fps >= 60 { "60" } else { "30" })?;
        self.set_setting("replay_quality", &normalize_replay_quality(&settings.replay_quality))?;
        self.set_setting(
            "replay_resolution",
            &normalize_replay_resolution(&settings.replay_resolution),
        )?;
        self.set_setting("replay_audio", if settings.replay_audio { "1" } else { "0" })?;
        self.set_setting("replay_monitor", &settings.replay_monitor.min(15).to_string())?;
        self.set_setting("replay_notify_popup", if settings.replay_notify_popup { "1" } else { "0" })?;
        self.set_setting("replay_notify_sound", if settings.replay_notify_sound { "1" } else { "0" })?;
        // last_cleanup is owned by check_and_run_auto_clear — do not overwrite from UI
        Ok(())
    }

    /// Estimate OS boot time (unix seconds) from uptime.
    pub fn current_boot_id() -> i64 {
        let now = Utc::now().timestamp();
        let uptime_secs = system_uptime_secs().unwrap_or(0) as i64;
        now.saturating_sub(uptime_secs)
    }

    /// Run vault auto-clear rules on app startup. Keeps pinned items.
    pub fn check_and_run_auto_clear(&self) -> Result<bool, String> {
        let settings = self.get_settings()?;
        let now = Utc::now().timestamp();
        let boot_id = Self::current_boot_id();
        let stored_boot = self
            .get_setting("last_boot_id")?
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(0);

        // First launch after install: seed markers, never wipe history yet
        if stored_boot == 0 {
            self.set_setting("last_boot_id", &boot_id.to_string())?;
            if settings.last_cleanup == 0 {
                self.set_setting("last_cleanup", &now.to_string())?;
            }
            return Ok(false);
        }

        // New boot if boot id drifted by more than ~2 minutes (clock / rounding)
        let new_boot = (boot_id - stored_boot).abs() > 120;

        let interval_due = match settings.clear_interval.as_str() {
            CLEAR_INTERVAL_REBOOT => new_boot,
            CLEAR_INTERVAL_DAILY => {
                settings.last_cleanup > 0 && now - settings.last_cleanup >= 86_400
            }
            CLEAR_INTERVAL_WEEKLY => {
                settings.last_cleanup > 0 && now - settings.last_cleanup >= 604_800
            }
            _ => false,
        };

        let boot_due = settings.clear_on_boot && new_boot;
        let should_clear = interval_due || boot_due;

        if should_clear {
            self.clear_unpinned()?;
            self.set_setting("last_cleanup", &now.to_string())?;
            crate::clipboard::resync_seen_clipboard();
        } else if settings.last_cleanup == 0 {
            self.set_setting("last_cleanup", &now.to_string())?;
        }

        self.set_setting("last_boot_id", &boot_id.to_string())?;
        Ok(should_clear)
    }

    /// Drop oldest unpinned items until count fits `max_history`. Pins are never removed.
    pub fn prune_unpinned_to_limit(&self, max_history: u32) -> Result<u32, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let removed = Self::remove_oldest(&conn, clamp_max_history(max_history) as i64)?;
        Self::give_space_back(&conn);
        Ok(removed as u32)
    }

    /// Remove the oldest unpinned clips, so that `keep` of them are left.
    fn remove_oldest(conn: &Connection, keep: i64) -> Result<i64, String> {
        let failed = |e: rusqlite::Error| e.to_string();
        let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).map_err(failed);
        let over = count("SELECT COUNT(*) FROM items WHERE is_pinned = 0")? - keep;
        if over <= 0 {
            return Ok(0);
        }
        // Taking many clips out of the search index one by one is far slower than making it anew.
        // Should that be cut short, the next start does it.
        let anew = over > 1000 && over > count("SELECT COUNT(*) FROM items")? - over;
        if anew {
            conn.execute_batch("DROP TABLE items_fts;").map_err(failed)?;
            conn.execute_batch(SEARCH_INDEX).map_err(failed)?;
        }
        // In parts: what is deleted is overwritten, and for thousands of pictures at once that
        // would first fill the log with as much again.
        let mut left = over;
        while left > 0 {
            let tx = conn.unchecked_transaction().map_err(failed)?;
            let ids: Vec<i64> = tx
                .prepare_cached(
                    "DELETE FROM items WHERE id IN (
                        SELECT id FROM items WHERE is_pinned = 0 ORDER BY created_at LIMIT ?1
                     ) RETURNING id",
                )
                .and_then(|mut stmt| stmt.query_map([left.min(100)], |r| r.get(0))?.collect())
                .map_err(failed)?;
            if !anew {
                for id in &ids {
                    Self::fts_delete_conn(&tx, *id)?;
                }
            }
            tx.commit().map_err(failed)?;
            if ids.is_empty() {
                break;
            }
            left -= ids.len() as i64;
        }
        if anew {
            Self::fill_index(conn)?;
        }
        Ok(over - left)
    }

    /// The file never shrinks by itself. Worth writing it anew when it is mostly empty.
    fn give_space_back(conn: &Connection) {
        const WORTH_IT: i64 = 32 * 1024 * 1024;
        let mostly_empty: bool = conn
            .query_row(
                "SELECT freelist_count * 2 > page_count AND freelist_count * page_size > ?1
                 FROM pragma_freelist_count(), pragma_page_count(), pragma_page_size()",
                [WORTH_IT],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if mostly_empty {
            if let Err(e) = conn.execute_batch("VACUUM;") {
                eprintln!("the library keeps its size for now: {e}");
            }
            Self::wipe_log_conn(conn);
        }
    }

    pub fn insert(
        &self,
        content_type: &str,
        content: &str,
        preview: &str,
    ) -> Result<ClipboardItem, String> {
        self.insert_with_meta(content_type, content, preview, &ItemMeta::default())
    }

    /// Insert with capture metadata (source process, image pixel size).
    /// Like `insert_with_meta`, but gives back the entry when the same content was just saved.
    pub fn insert_or_reuse(
        &self,
        content_type: &str,
        content: &str,
        preview: &str,
        meta: &ItemMeta,
    ) -> Result<ClipboardItem, String> {
        match self.insert_with_meta(content_type, content, preview, meta) {
            Err(e) if e == "duplicate" => {}
            other => return other,
        }
        let id = {
            let conn = self.conn.lock().map_err(|e| e.to_string())?;
            conn.query_row(
                "SELECT id FROM (SELECT id, content_type, content FROM items ORDER BY id DESC LIMIT 8)
                 WHERE content_type = ?1 AND content = ?2",
                params![content_type, to_store(content_type, content)],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?
        };
        self.get(id)?.ok_or_else(|| "item not found".to_string())
    }

    /// Remembers which saved picture belongs to a screenshot, and what SnipClip wrote in it.
    pub fn link_screenshot_file(&self, id: i64, path: &str, fingerprint: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT OR REPLACE INTO screenshot_files (path, item_id, fingerprint) VALUES (?1, ?2, ?3)",
            params![path, id, fingerprint],
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    }

    /// The saved pictures of a screenshot: path and fingerprint.
    pub fn screenshot_files(&self, id: i64) -> Result<Vec<(String, String)>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare("SELECT path, fingerprint FROM screenshot_files WHERE item_id = ?1")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![id], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    pub fn insert_with_meta(
        &self,
        content_type: &str,
        content: &str,
        preview: &str,
        meta: &ItemMeta,
    ) -> Result<ClipboardItem, String> {
        self.refuse_if_locked()?;
        // Read cap before taking the items lock (get_setting uses the same mutex)
        let max_history = self
            .get_setting("max_history")?
            .and_then(|v| v.parse::<u32>().ok())
            .map(clamp_max_history)
            .unwrap_or_else(default_max_history) as i64;

        let stored = to_store(content_type, content);
        let conn = self.conn.lock().map_err(|e| e.to_string())?;

        // Compare inside SQLite so the recent rows (often multi-MB base64 images)
        // are never copied into Rust just to check for a duplicate.
        let is_dup: bool = conn
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM (SELECT content_type, content FROM items ORDER BY id DESC LIMIT 8)
                    WHERE content_type = ?1 AND octet_length(content) = octet_length(?2) AND content = ?2
                )",
                params![content_type, stored],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        if is_dup {
            return Err("duplicate".into());
        }

        let created_at: DateTime<Utc> = Utc::now();
        let created_at_str = created_at.to_rfc3339();

        conn.execute(
            "INSERT INTO items (content_type, content, preview, is_pinned, created_at, source_app, width, height)
             VALUES (?1, ?2, ?3, 0, ?4, ?5, ?6, ?7)",
            params![
                content_type,
                stored,
                preview,
                created_at_str,
                meta.source_app,
                meta.width,
                meta.height
            ],
        )
        .map_err(|e| e.to_string())?;

        let id = conn.last_insert_rowid();
        let _ = Self::fts_upsert_conn(&conn, id, content_type, content, preview);

        // Row is already inserted — don't fail the whole write or the UI never sees it.
        if let Err(e) = Self::remove_oldest(&conn, max_history) {
            eprintln!("history trim skipped: {e}");
        }

        Ok(ClipboardItem {
            id,
            content_type: content_type.to_string(),
            content: content.to_string(),
            preview: preview.to_string(),
            is_pinned: false,
            created_at: created_at_str,
            source_app: meta.source_app.clone(),
            width: meta.width,
            height: meta.height,
            content_truncated: false,
            content_length: None,
        })
    }

    pub fn update_media_content(
        &self,
        id: i64,
        content_type: &str,
        content: &str,
        preview: &str,
    ) -> Result<ClipboardItem, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let updated = conn
            .execute(
                "UPDATE items SET content_type = ?1, content = ?2, preview = ?3 WHERE id = ?4 AND content_type IN ('video', 'gif')",
                params![content_type, content, preview, id],
            )
            .map_err(|e| e.to_string())?;
        if updated == 0 {
            return Err("item not found".into());
        }
        let _ = Self::fts_upsert_conn(&conn, id, content_type, content, preview);
        drop(conn);
        self.get(id)?.ok_or_else(|| "item not found".to_string())
    }

    pub fn update_image_content(
        &self,
        id: i64,
        content: &str,
        preview: &str,
        width: Option<u32>,
        height: Option<u32>,
    ) -> Result<ClipboardItem, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        // Crops change the pixel size — keep the stored dimensions in step (None keeps the old value)
        let updated = conn
            .execute(
                "UPDATE items SET content = ?1, preview = ?2,
                    width = COALESCE(?4, width), height = COALESCE(?5, height)
                 WHERE id = ?3 AND content_type IN ('image', 'screenshot')",
                params![to_store("image", content), preview, id, width, height],
            )
            .map_err(|e| e.to_string());
        // The old picture may show what the edit hides
        Self::wipe_log_conn(&conn);
        let updated = updated?;
        if updated == 0 {
            return Err("item not found".into());
        }
        drop(conn);
        self.get(id)?.ok_or_else(|| "item not found".to_string())
    }

    pub fn list(
        &self,
        category: Option<&str>,
        query: Option<&str>,
        limit: i64,
    ) -> Result<Vec<ClipboardItem>, String> {
        self.list_after(category, query, limit, None)
    }

    /// The part of the list that comes after a clip, which need not exist any more.
    pub fn list_after(
        &self,
        category: Option<&str>,
        query: Option<&str>,
        limit: i64,
        after: Option<&Place>,
    ) -> Result<Vec<ClipboardItem>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        // Omit full image blobs from list payloads — preview holds a tiny thumbnail.
        // Same column set as search: images omit their blob (preview holds a thumbnail) and
        // long text is capped, with its real length in the last column.
        let mut sql = format!("SELECT {} FROM items WHERE 1=1", list_columns(""));
        let mut binds: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();

        if let Some(cat) = category {
            match cat {
                "text" => {
                    sql.push_str(" AND content_type IN ('text', 'translated')");
                }
                "images" => {
                    sql.push_str(" AND content_type = ?");
                    binds.push(Box::new("image".to_string()));
                }
                "screenshots" => {
                    sql.push_str(" AND content_type = ?");
                    binds.push(Box::new("screenshot".to_string()));
                }
                "videos" => {
                    sql.push_str(" AND content_type IN ('video', 'gif')");
                }
                "links" => {
                    sql.push_str(" AND content_type = ?");
                    binds.push(Box::new("link".to_string()));
                }
                "math" => {
                    sql.push_str(" AND content_type = ?");
                    binds.push(Box::new("math".to_string()));
                }
                "pinned" => {
                    sql.push_str(" AND is_pinned = 1");
                }
                _ => {}
            }
        }

        if let Some(q) = query {
            if !q.trim().is_empty() {
                // a picture's preview is the picture itself, not text
                sql.push_str(
                    " AND ((substr(preview, 1, 5) <> 'data:' AND has(?, preview))
                           OR (content_type NOT IN ('image', 'screenshot') AND has(?, content)))",
                );
                binds.push(Box::new(q.trim().to_string()));
                binds.push(Box::new(q.trim().to_string()));
            }
        }

        if let Some(Place { is_pinned, created_at, id }) = after {
            sql.push_str(
                " AND (is_pinned, created_at) <= (?, ?)
                  AND NOT (is_pinned = ? AND created_at = ? AND id <= ?)",
            );
            for _ in 0..2 {
                binds.push(Box::new(*is_pinned));
                binds.push(Box::new(created_at.clone()));
            }
            binds.push(Box::new(*id));
        }

        sql.push_str(" ORDER BY is_pinned DESC, created_at DESC, id LIMIT ?");
        binds.push(Box::new(limit));

        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let params_refs: Vec<&dyn rusqlite::types::ToSql> =
            binds.iter().map(|b| b.as_ref()).collect();

        let rows = stmt
            .query_map(params_refs.as_slice(), list_item_from_row)
            .map_err(|e| e.to_string())?;

        let mut items = Vec::new();
        for row in rows {
            items.push(row.map_err(|e| e.to_string())?);
        }
        Ok(items)
    }

    /// How much disk space the library takes, in bytes.
    pub fn size(&self) -> Result<u64, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()",
            [],
            |r| r.get::<_, i64>(0),
        )
        .map(|bytes| bytes.max(0) as u64)
        .map_err(|e| e.to_string())
    }

    // wiring up the sqlite search command to filter history in real-time as the user types
    pub fn search_clipboard(&self, query: &str, limit: i64) -> Result<Vec<ClipboardItem>, String> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            // Win+V-style panel shows a short recent stack (pins float first via list ORDER BY)
            return self.list(None, None, limit);
        }

        if let Some(match_q) = Self::fts_match_query(trimmed) {
            // A broken index or an odd query must degrade to the LIKE search below,
            // never fail the whole search.
            match self.search_fts(&match_q, limit) {
                Ok(items) if !items.is_empty() => return Ok(items),
                Ok(_) => {}
                Err(e) => eprintln!("fts search failed, falling back: {e}"),
            }
        }

        // Fallback for punctuation-only queries or empty FTS hits
        self.list(None, Some(trimmed), limit)
    }

    fn search_fts(&self, match_q: &str, limit: i64) -> Result<Vec<ClipboardItem>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn.prepare(&Self::popup_search_sql()).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![match_q, limit], list_item_from_row)
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    /// Goes through the clips best first and stops when it has enough. Sorting every match took
    /// 110 ms for one letter in 100,000 clips. The order must be that of `idx_items_best`.
    fn popup_search_sql() -> String {
        format!(
            "SELECT {}
             FROM items i INDEXED BY idx_items_best
             WHERE i.id IN (SELECT rowid FROM items_fts WHERE items_fts MATCH ?1)
             ORDER BY i.is_pinned DESC,
                      min(i.use_count, 5) DESC,
                      COALESCE(i.last_used_at, i.created_at) DESC
             LIMIT ?2",
            list_columns("i.")
        )
    }

    /// Per-category counts for the sidebar — one row per visible tab.
    /// Badge counts keyed by sidebar category id ("images", "videos", …), the same ids
    /// `list(Some(category), …)` filters on, plus "pinned" and "all".
    pub fn category_counts(&self) -> Result<Vec<(String, i64)>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare("SELECT content_type, COUNT(*) FROM items GROUP BY content_type")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))
            .map_err(|e| e.to_string())?;
        let mut out: Vec<(String, i64)> = Vec::new();
        for row in rows {
            let (ctype, count) = row.map_err(|e| e.to_string())?;
            // Content types with no tab of their own (e.g. code) only show under All.
            let Some(cat) = category_of_content_type(&ctype) else {
                continue;
            };
            match out.iter_mut().find(|(k, _)| k == cat) {
                Some((_, n)) => *n += count,
                None => out.push((cat.to_string(), count)),
            }
        }
        let pinned = conn
            .query_row("SELECT COUNT(*) FROM items WHERE is_pinned = 1", [], |row| {
                row.get::<_, i64>(0)
            })
            .map_err(|e| e.to_string())?;
        out.push(("pinned".into(), pinned));
        let total = conn
            .query_row("SELECT COUNT(*) FROM items", [], |row| row.get::<_, i64>(0))
            .map_err(|e| e.to_string())?;
        out.push(("all".into(), total));
        Ok(out)
    }

    /// Full item including the complete `content` (list/search return a capped version).
    /// Whether a recording in the library is this file.
    pub fn has_recording(&self, path: &str) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM items WHERE content_type IN ('video', 'gif') AND content = ?1)",
            [path],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())
    }

    pub fn get(&self, id: i64) -> Result<Option<ClipboardItem>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT id, content_type, content, preview, is_pinned, created_at, source_app, width, height
             FROM items WHERE id = ?1",
            params![id],
            item_from_row,
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    /// Content type and byte length of an item, without loading the content itself.
    pub fn content_info(&self, id: i64) -> Result<Option<(String, usize)>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT content_type, octet_length(content) FROM items WHERE id = ?1",
            params![id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as usize)),
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub fn toggle_pin(&self, id: i64) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE items SET is_pinned = CASE WHEN is_pinned = 1 THEN 0 ELSE 1 END WHERE id = ?1",
            params![id],
        )
        .map_err(|e| e.to_string())?;
        let pinned: i64 = conn
            .query_row(
                "SELECT is_pinned FROM items WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        Ok(pinned != 0)
    }

    /// Deletes for good, but keeps the clip in memory until `forget_deleted` or the next delete.
    /// Quitting in between leaves it deleted.
    ///
    /// Returns what to give `forget_deleted`.
    pub fn delete_with_undo(&self, id: i64) -> Result<u64, String> {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let deleted = {
            let conn = self.conn.lock().map_err(|e| e.to_string())?;
            let rows = |sql: &str| -> rusqlite::Result<Vec<Vec<Value>>> {
                let mut stmt = conn.prepare(sql)?;
                let columns = stmt.column_count();
                let rows = stmt.query_map([id], |r| (0..columns).map(|i| r.get(i)).collect())?;
                rows.collect()
            };
            Deleted {
                serial,
                id,
                item: rows(&format!("SELECT {DELETED_COLUMNS} FROM items WHERE id = ?1"))
                    .map_err(|e| e.to_string())?
                    .pop(),
                files: rows("SELECT path, item_id, fingerprint FROM screenshot_files WHERE item_id = ?1")
                    .map_err(|e| e.to_string())?,
            }
        };
        self.delete(id)?;
        *self.deleted.lock().map_err(|e| e.to_string())? = Some(deleted);
        Ok(serial)
    }

    /// Whether the clip is back: only the last one deleted can be, and only for a moment.
    pub fn undo_delete(&self, id: i64) -> Result<bool, String> {
        let mut deleted = self.deleted.lock().map_err(|e| e.to_string())?;
        let Some(Deleted { item: Some(item), files, .. }) = deleted.as_ref().filter(|d| d.id == id) else {
            return Ok(false);
        };
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            &format!("INSERT INTO items ({DELETED_COLUMNS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)"),
            rusqlite::params_from_iter(item),
        )
        .map_err(|e| e.to_string())?;
        for file in files {
            tx.execute(
                "INSERT OR IGNORE INTO screenshot_files (path, item_id, fingerprint) VALUES (?1, ?2, ?3)",
                rusqlite::params_from_iter(file),
            )
            .map_err(|e| e.to_string())?;
        }
        let (kind, preview, content): (String, String, String) = tx
            .query_row("SELECT content_type, preview, iif(typeof(content) = 'blob', '', content) FROM items WHERE id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .map_err(|e| e.to_string())?;
        Self::fts_upsert_conn(&tx, id, &kind, &content, &preview)?;
        tx.commit().map_err(|e| e.to_string())?;
        *deleted = None;
        Ok(true)
    }

    pub fn forget_deleted(&self, serial: u64) {
        if let Ok(mut deleted) = self.deleted.lock() {
            if deleted.as_ref().is_some_and(|d| d.serial == serial) {
                *deleted = None;
            }
        }
    }

    /// The write-ahead log keeps what was deleted until it is emptied.
    pub fn wipe_log(&self) {
        if let Ok(conn) = self.conn.lock() {
            Self::wipe_log_conn(&conn);
        }
    }

    fn wipe_log_conn(conn: &Connection) {
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }

    /// Deleting only marks space as free, so clips deleted before `secure_delete` was on can
    /// still be in the file. Once per library: write it anew without them.
    fn wipe_deleted_once(conn: &Connection) {
        let done: bool = conn
            .query_row("SELECT EXISTS (SELECT 1 FROM settings WHERE key = 'deleted_wiped')", [], |r| r.get(0))
            .unwrap_or(false);
        if done {
            return;
        }
        let wiped = conn.execute_batch(
            "INSERT INTO items_fts(items_fts) VALUES ('rebuild');
             VACUUM;
             INSERT INTO settings (key, value) VALUES ('deleted_wiped', '1');",
        );
        match wiped {
            Ok(()) => Self::wipe_log_conn(conn),
            Err(e) => eprintln!("deleted clips not wiped, trying again next time: {e}"),
        }
    }

    pub fn delete(&self, id: i64) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let _ = Self::fts_delete_conn(&conn, id);
        conn.execute("DELETE FROM items WHERE id = ?1", params![id])
            .map_err(|e| e.to_string())?;
        Self::wipe_log_conn(&conn);
        Ok(())
    }

    /// wiring up inline text editing so users can tweak their copied snippets before pasting
    pub fn update_text_content(&self, id: i64, content: &str) -> Result<ClipboardItem, String> {
        let trimmed = content.trim();
        if trimmed.is_empty() {
            return Err("content cannot be empty".into());
        }
        if trimmed.len() > 500_000 {
            return Err("content is too long".into());
        }

        let preview: String = trimmed.chars().take(120).collect();
        let content_type = if trimmed.starts_with("http://")
            || trimmed.starts_with("https://")
            || trimmed.starts_with("www.")
        {
            "link"
        } else {
            "text"
        };

        const MAX_ATTEMPTS: u32 = 6;
        for attempt in 0..MAX_ATTEMPTS {
            match self.try_update_text_content(id, trimmed, &preview, content_type) {
                Ok(item) => return Ok(item),
                Err(e) if is_db_busy(&e) && attempt + 1 < MAX_ATTEMPTS => {
                    std::thread::sleep(std::time::Duration::from_millis(25 * (attempt + 1) as u64));
                }
                Err(e) => return Err(e),
            }
        }
        Err("database is busy — try saving again".into())
    }

    /// Put a translation in place of the plain text it was made from. None when that item was
    /// deleted or edited in the meantime, or when the same translation is already stored.
    pub fn replace_with_translation(
        &self,
        id: i64,
        original: &str,
        content: &str,
        preview: &str,
    ) -> Result<Option<ClipboardItem>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let stored: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM items WHERE content_type = 'translated' AND content = ?1)",
                [content],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        if stored {
            conn.execute(
                "DELETE FROM items WHERE id = ?1 AND content_type = 'text' AND content = ?2 AND is_pinned = 0",
                params![id, original],
            )
            .map_err(|e| e.to_string())?;
            let _ = conn.execute(
                "DELETE FROM items_fts WHERE rowid = ?1 AND NOT EXISTS (SELECT 1 FROM items WHERE id = ?1)",
                [id],
            );
            return Ok(None);
        }
        let updated = conn
            .execute(
                "UPDATE items SET content = ?1, preview = ?2, content_type = 'translated'
                 WHERE id = ?3 AND content_type = 'text' AND content = ?4",
                params![content, preview, id, original],
            )
            .map_err(|e| e.to_string())?;
        if updated == 0 {
            return Ok(None);
        }
        let _ = Self::fts_upsert_conn(&conn, id, "translated", content, preview);
        drop(conn);
        self.get(id)
    }

    fn try_update_text_content(
        &self,
        id: i64,
        content: &str,
        preview: &str,
        content_type: &str,
    ) -> Result<ClipboardItem, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let updated = conn
            .execute(
                "UPDATE items SET content = ?1, preview = ?2, content_type = ?3
                 WHERE id = ?4 AND content_type NOT IN ('image', 'screenshot')",
                params![content, preview, content_type, id],
            )
            .map_err(|e| e.to_string())?;
        if updated == 0 {
            return Err("item not found or not editable".into());
        }
        let _ = Self::fts_upsert_conn(&conn, id, content_type, content, preview);
        Self::wipe_log_conn(&conn);
        drop(conn);
        self.get(id)?.ok_or_else(|| "item not found".to_string())
    }

    pub fn clear_unpinned(&self) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        Self::remove_oldest(&conn, 0)?;
        Self::give_space_back(&conn);
        Self::wipe_log_conn(&conn);
        drop(conn);
        *self.deleted.lock().map_err(|e| e.to_string())? = None;
        Ok(())
    }
}

fn is_db_busy(err: &str) -> bool {
    let lower = err.to_lowercase();
    lower.contains("database is locked")
        || lower.contains("database busy")
        || lower.contains("busy")
}

fn system_uptime_secs() -> Option<u64> {
    #[cfg(windows)]
    {
        // SAFETY: GetTickCount64 is a simple kernel call returning ms since boot.
        unsafe {
            #[link(name = "kernel32")]
            extern "system" {
                fn GetTickCount64() -> u64;
            }
            Some(GetTickCount64() / 1000)
        }
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
            .map(|secs| secs as u64)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(db: &Database, sql: &str, binds: impl rusqlite::Params) -> String {
        let conn = db.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let rows = stmt.query_map(binds, |r| r.get::<_, String>(3)).unwrap();
        rows.map(|r| r.unwrap()).collect::<Vec<_>>().join("; ")
    }

    fn data_url(kind: &str, bytes: &[u8]) -> String {
        format!("data:image/{kind};base64,{}", B64.encode(bytes))
    }

    /// Starts like a real PNG, which is all the library looks at.
    fn png(seed: u8) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.extend((0..3000u32).map(|i| (i * 7 + u32::from(seed)) as u8));
        bytes
    }

    fn stored_as(db: &Database, id: i64) -> (String, i64) {
        let conn = db.conn.lock().unwrap();
        conn.query_row("SELECT typeof(content), octet_length(content) FROM items WHERE id = ?1", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap()
    }

    #[test]
    fn a_picture_is_stored_as_it_is_and_comes_back_unchanged() {
        let db = Database::open(temp_db("raw-picture")).unwrap();
        let jpeg = [&[0xff, 0xd8, 0xff][..], &png(1)].concat();
        for (kind, bytes) in [("png", png(1)), ("jpeg", jpeg)] {
            let url = data_url(kind, &bytes);
            let id = db.insert("screenshot", &url, "small").unwrap().id;
            assert_eq!(stored_as(&db, id), ("blob".into(), bytes.len() as i64));
            assert_eq!(db.get(id).unwrap().unwrap().content, url);
        }
        let edited = data_url("png", &png(2));
        let id = db.list(None, None, 1).unwrap()[0].id;
        assert_eq!(db.update_image_content(id, &edited, "small", None, None).unwrap().content, edited);
        assert_eq!(stored_as(&db, id).0, "blob");
    }

    #[test]
    fn a_picture_that_is_not_what_it_says_is_kept_word_for_word() {
        let db = Database::open(temp_db("odd-picture")).unwrap();
        for odd in [data_url("jpeg", &png(1)), "data:image/png;base64,%%%".into(), "AAAA".into()] {
            let id = db.insert("image", &odd, "small").unwrap().id;
            assert_eq!(db.get(id).unwrap().unwrap().content, odd);
        }
        // text that happens to be a picture stays text
        let text = data_url("png", &png(1));
        let id = db.insert("text", &text, "small").unwrap().id;
        assert_eq!(stored_as(&db, id).0, "text");
    }

    #[test]
    fn a_picture_from_an_older_version_still_opens() {
        let db = Database::open(temp_db("old-picture")).unwrap();
        let url = data_url("png", &png(1));
        db.conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO items (id, content_type, preview, created_at, content) VALUES (7, 'image', 'p', '2026', ?1)",
                [&url],
            )
            .unwrap();
        assert_eq!(db.get(7).unwrap().unwrap().content, url);
    }

    #[test]
    fn the_same_picture_twice_is_one_clip_and_a_deleted_one_can_come_back() {
        let db = Database::open(temp_db("same-picture")).unwrap();
        let url = data_url("png", &png(1));
        let id = db.insert("image", &url, "small").unwrap().id;
        assert_eq!(db.insert("image", &url, "small").unwrap_err(), "duplicate");
        assert_eq!(db.insert_or_reuse("image", &url, "small", &ItemMeta::default()).unwrap().id, id);
        db.delete_with_undo(id).unwrap();
        assert!(db.undo_delete(id).unwrap());
        assert_eq!(db.get(id).unwrap().unwrap().content, url);
    }

    /// `count` small unpinned clips, oldest first, made without going through `insert`.
    fn fill(db: &Database, count: i64) {
        let conn = db.conn.lock().unwrap();
        conn.execute_batch("BEGIN").unwrap();
        for i in 1..=count {
            let text = format!("made up clip number{i} about apples and pears");
            let made = format!("2026-{:02}-{:02}T{:02}:{:02}:{:02}", 1 + i / 2_419_200, 1 + i / 86_400 % 28, i / 3600 % 24, i / 60 % 60, i % 60);
            conn.prepare_cached(
                "INSERT INTO items (id, content_type, preview, created_at, content) VALUES (?1, 'text', ?2, ?3, ?2)",
            )
            .unwrap()
            .execute(params![i, text, made])
            .unwrap();
            Database::fts_upsert_conn(&conn, i, "text", &text, &text).unwrap();
        }
        conn.execute_batch("COMMIT").unwrap();
    }

    fn keep(db: &Database, max_history: u32) {
        let mut settings = db.get_settings().unwrap();
        settings.max_history = max_history;
        db.save_settings(&settings).unwrap();
    }

    #[test]
    fn far_more_than_a_thousand_clips_can_be_kept() {
        let db = Database::open(temp_db("many")).unwrap();
        keep(&db, 100_000);
        assert_eq!(db.get_settings().unwrap().max_history, 100_000);
        fill(&db, 3000);
        db.insert("text", "one more", "one more").unwrap();
        assert_eq!(db.list(None, None, 10_000).unwrap().len(), 3001);
    }

    #[test]
    fn a_clip_over_the_limit_leaves_the_search_too() {
        let db = Database::open(temp_db("trim")).unwrap();
        keep(&db, 50);
        fill(&db, 50);
        db.toggle_pin(1).unwrap();
        for text in ["newest", "newer still"] {
            db.insert("text", text, text).unwrap();
        }
        let indexed = |db: &Database| -> Vec<i64> {
            let conn = db.conn.lock().unwrap();
            let mut stmt = conn.prepare("SELECT rowid FROM items_fts ORDER BY rowid").unwrap();
            let ids = stmt.query_map([], |r| r.get(0)).unwrap();
            ids.map(Result::unwrap).collect()
        };
        // 1 is pinned, 2 was the oldest that is not
        assert_eq!(indexed(&db), [1].into_iter().chain(3..=52).collect::<Vec<_>>());
        fill_again(&db);
        assert_eq!(db.prune_unpinned_to_limit(50).unwrap(), 30);
        assert_eq!(indexed(&db).len(), 51);
    }

    #[test]
    fn search_still_works_after_most_clips_were_removed() {
        let db = Database::open(temp_db("trim-most")).unwrap();
        fill(&db, 3000);
        db.toggle_pin(7).unwrap();
        assert_eq!(db.prune_unpinned_to_limit(50).unwrap(), 2949);
        let found = |word: &str| db.search_clipboard(word, 5).unwrap().len();
        assert_eq!((found("number7"), found("number3000"), found("number2000")), (1, 1, 0));
        let conn = db.conn.lock().unwrap();
        let wipes: i64 = conn.query_row("SELECT v FROM items_fts_config WHERE k = 'secure-delete'", [], |r| r.get(0)).unwrap();
        assert_eq!(wipes, 1, "what is deleted later must be overwritten in the new index too");
    }

    fn fill_again(db: &Database) {
        keep(db, 100);
        for i in 0..30 {
            let text = format!("again {i}");
            db.insert("text", &text, &text).unwrap();
        }
    }

    fn place(db: &Database, id: i64) -> Place {
        let clip = db.get(id).unwrap().unwrap();
        Place { is_pinned: clip.is_pinned, created_at: clip.created_at, id }
    }

    #[test]
    fn a_long_list_can_be_read_page_by_page() {
        let db = Database::open(temp_db("pages")).unwrap();
        fill(&db, 25);
        for id in [3, 9] {
            db.toggle_pin(id).unwrap();
        }
        // three clips from the same moment, across the end of a page
        db.conn.lock().unwrap().execute("UPDATE items SET created_at = '2026-01-01T00:00:17' WHERE id IN (16, 18)", []).unwrap();
        let all: Vec<i64> = db.list(None, None, 100).unwrap().iter().map(|i| i.id).collect();
        let mut paged: Vec<i64> = Vec::new();
        loop {
            let page = db.list_after(None, None, 5, paged.last().map(|id| place(&db, *id)).as_ref()).unwrap();
            if page.is_empty() {
                break;
            }
            paged.extend(page.iter().map(|i| i.id));
            assert!(paged.len() <= 25);
        }
        assert_eq!(paged, all);
        let last = place(&db, all[20]);
        db.delete(all[20]).unwrap(); // its place in the list stays
        let apples = db.list_after(None, Some("apples"), 100, Some(&last)).unwrap();
        assert!(!plan(&db, "SELECT id FROM items WHERE (is_pinned, created_at) <= (0, '2026') ORDER BY is_pinned DESC, created_at DESC, id", []).contains("TEMP"));
        assert_eq!(apples.iter().map(|i| i.id).collect::<Vec<_>>(), all[21..]);
    }

    #[test]
    fn clearing_a_big_library_gives_the_space_back() {
        let path = temp_db("shrink");
        let db = Database::open(path.clone()).unwrap();
        let big = "x".repeat(1_000_000);
        for i in 0..100 {
            db.insert("text", &format!("{i}{big}"), "big").unwrap();
        }
        assert!(db.size().unwrap() > 90_000_000);
        db.clear_unpinned().unwrap();
        assert!(db.size().unwrap() < 5_000_000, "{}", db.size().unwrap());
        assert!(std::fs::metadata(&path).unwrap().len() < 5_000_000);
    }

    /// Not a check: prints how long a copy takes when the history is full. Run with
    /// `cargo test --lib full_history_speed -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn full_history_speed() {
        let db = Database::open(temp_db("full-speed")).unwrap();
        let time = |what: &str, f: &mut dyn FnMut()| {
            let mut ms: Vec<f64> = (0..20)
                .map(|_| {
                    let start = std::time::Instant::now();
                    f();
                    start.elapsed().as_secs_f64() * 1000.0
                })
                .collect();
            ms.sort_by(f64::total_cmp);
            println!("ms] {what:28} median {:7.1} worst {:7.1}", ms[10], ms[19]);
        };
        fill(&db, 100_000);
        keep(&db, 100_000);
        let mut n = 0;
        time("copy at 100,000", &mut || {
            n += 1;
            let text = format!("copied {n}");
            db.insert("text", &text, &text).unwrap();
        });
        time("first page", &mut || assert_eq!(db.list(None, None, 200).unwrap().len(), 200));
        time("first 20,000", &mut || assert_eq!(db.list(None, None, 20_000).unwrap().len(), 20_000));
        time("page after 20,000", &mut || {
            assert_eq!(db.list_after(None, None, 200, Some(&place(&db, 80_000))).unwrap().len(), 200)
        });
        time("counts", &mut || assert!(!db.category_counts().unwrap().is_empty()));
        let start = std::time::Instant::now();
        let removed = db.prune_unpinned_to_limit(50).unwrap();
        println!("ms] limit to 50: {removed} removed in {:.0}", start.elapsed().as_secs_f64() * 1000.0);
    }

    /// Not a check: prints how long searches take with 100,000 clips. Run with
    /// `cargo test --lib search_speed -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn search_speed() {
        for (name, key) in [("plain", None), ("with password", Some(VaultKey::new("test")))] {
            let path = temp_db("speed");
            let db = match key {
                None => Database::open(path.clone()).unwrap(),
                Some(key) => Database::open_with_key(&path, key).unwrap(),
            };
            let mut seed = 12345u64;
            let mut next = |below: u64| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed % below
            };
            let words: Vec<String> = (0..6000)
                .map(|_| (0..2 + next(9)).map(|_| (b'a' + next(23) as u8) as char).collect())
                .collect();
            {
                let conn = db.conn.lock().unwrap();
                conn.execute_batch("BEGIN").unwrap();
                for i in 0..100_000i64 {
                    let count = [4, 8, 12, 20, 40, 40, 200][next(7) as usize];
                    let text: Vec<&str> = (0..count).map(|_| words[next(6000) as usize].as_str()).collect();
                    let text = text.join(" ");
                    let preview: String = text.chars().take(120).collect();
                    let made = format!("2026-{:02}-{:02}T{:02}:{:02}", 1 + i / 9000, 1 + i / 300 % 28, i % 24, i % 60);
                    conn.prepare_cached(
                        "INSERT INTO items (id, content_type, preview, is_pinned, created_at, content)
                         VALUES (?1, 'text', ?2, ?3, ?4, ?5)",
                    )
                    .unwrap()
                    .execute(params![i + 1, preview, i % 200 == 0, made, text])
                    .unwrap();
                    Database::fts_upsert_conn(&conn, i + 1, "text", &text, &preview).unwrap();
                }
                conn.execute_batch("COMMIT").unwrap();
            }
            let time = |what: &str, search: &dyn Fn() -> usize| {
                let mut found = 0;
                let mut ms: Vec<f64> = (0..40)
                    .map(|_| {
                        let start = std::time::Instant::now();
                        found = search();
                        start.elapsed().as_secs_f64() * 1000.0
                    })
                    .collect();
                ms.sort_by(f64::total_cmp);
                println!("{name}: {what:22} median {:6.1} p95 {:6.1} ms, {found} found", ms[20], ms[37]);
            };
            for query in ["a", "ab", words[5].as_str(), "xyzxyz"] {
                time(&format!("popup {query}"), &|| db.search_clipboard(query, 25).unwrap().len());
                time(&format!("library {query}"), &|| db.list(None, Some(query), 200).unwrap().len());
            }
            let like = "SELECT id FROM items WHERE preview LIKE '%xyzxyz%' OR content LIKE '%xyzxyz%'
                        ORDER BY is_pinned DESC, created_at DESC LIMIT 200";
            time("no match, old way", &|| {
                let conn = db.conn.lock().unwrap();
                let mut stmt = conn.prepare(like).unwrap();
                let rows = stmt.query_map([], |r| r.get::<_, i64>(0)).unwrap();
                rows.count()
            });
            let next_id = std::cell::Cell::new(1000);
            time("delete one", &|| {
                next_id.set(next_id.get() + 7);
                db.delete_with_undo(next_id.get()).map(|_| 1).unwrap()
            });
            db.conn.lock().unwrap().execute("DELETE FROM settings WHERE key = 'deleted_wiped'", []).unwrap();
            let start = std::time::Instant::now();
            Database::wipe_deleted_once(&db.conn.lock().unwrap());
            println!("{name}: wiping an old library once: {:.0} ms", start.elapsed().as_secs_f64() * 1000.0);
            // as many as the history can hold
            db.conn.lock().unwrap().execute("UPDATE items SET is_pinned = id > 1000", []).unwrap();
            let start = std::time::Instant::now();
            db.clear_unpinned().unwrap();
            println!("{name}: clear 1,000 clips: {:.0} ms", start.elapsed().as_secs_f64() * 1000.0);
            drop(db);
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }
    }

    const SECRET: &str = "qxjkvwsecret77";

    /// Whether any part of the library's files still holds the secret, search index included.
    fn on_disk(path: &Path) -> Vec<String> {
        let has = |p: &PathBuf| {
            let bytes = std::fs::read(p).unwrap_or_default().to_ascii_lowercase();
            bytes.windows(SECRET.len()).any(|w| w == SECRET.as_bytes())
        };
        let files = std::fs::read_dir(path.parent().unwrap()).unwrap().map(|e| e.unwrap().path());
        files.filter(has).map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect()
    }

    fn library_with_secret(name: &str) -> (PathBuf, Database, i64) {
        let path = temp_db(name);
        let db = Database::open(path.clone()).unwrap();
        (0..30).for_each(|i| drop(db.insert("text", &format!("clip {i}"), "clip").unwrap()));
        // long enough to need pages of its own
        let long = format!("{SECRET} {}", "filler words ".repeat(1000));
        let id = db.insert("text", &long, SECRET).unwrap().id;
        (0..30).for_each(|i| drop(db.insert("text", &format!("later {i}"), "later").unwrap()));
        assert!(!on_disk(&path).is_empty(), "the test looks in the wrong place");
        (path, db, id)
    }

    #[test]
    fn nothing_of_a_deleted_clip_stays_in_the_file() {
        let nothing: [String; 0] = [];
        let (path, db, id) = library_with_secret("wipe-delete");
        db.delete(id).unwrap();
        assert_eq!(on_disk(&path), nothing, "delete");

        let (path, db, id) = library_with_secret("wipe-undo");
        db.delete_with_undo(id).unwrap();
        assert_eq!(on_disk(&path), nothing, "delete with undo");

        let (path, db, _) = library_with_secret("wipe-clear");
        db.clear_unpinned().unwrap();
        assert_eq!(on_disk(&path), nothing, "clear");

        let (path, db, id) = library_with_secret("wipe-edit");
        db.update_text_content(id, "harmless").unwrap();
        assert_eq!(on_disk(&path), nothing, "edit");

        let (path, db, _) = library_with_secret("wipe-trim");
        (0..50).for_each(|i| drop(db.insert("text", &format!("even later {i}"), "later").unwrap()));
        db.prune_unpinned_to_limit(1).unwrap(); // raised to the smallest limit there is
        assert!(db.search_clipboard(SECRET, 1).unwrap().is_empty());
        db.wipe_log();
        assert_eq!(on_disk(&path), nothing, "history limit");
    }

    #[test]
    fn clips_deleted_by_an_older_version_are_wiped_when_the_library_is_opened() {
        let (path, db, id) = library_with_secret("wipe-old");
        {
            // the way v1.8.1 deletes
            let conn = db.conn.lock().unwrap();
            conn.execute_batch(
                "PRAGMA secure_delete = OFF;
                 INSERT INTO items_fts(items_fts, rank) VALUES ('secure-delete', 0);
                 DELETE FROM settings WHERE key = 'deleted_wiped';",
            )
            .unwrap();
            conn.execute("DELETE FROM items_fts WHERE rowid = ?1", [id]).unwrap();
            conn.execute("DELETE FROM items WHERE id = ?1", [id]).unwrap();
        }
        drop(db);
        assert!(!on_disk(&path).is_empty());
        let db = Database::open(path.clone()).unwrap();
        assert!(on_disk(&path).is_empty(), "{:?}", on_disk(&path));
        assert_eq!(db.list(None, None, 100).unwrap().len(), 60);
        assert_eq!(db.search_clipboard("later", 100).unwrap().len(), 30);
    }

    #[test]
    fn a_deleted_clip_can_be_brought_back_whole_for_a_moment() {
        let (_, db, id) = library_with_secret("undo");
        db.toggle_pin(id).unwrap();
        db.record_use(id).unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute("INSERT INTO screenshot_files VALUES ('a.png', ?1, 'print')", [id])
            .unwrap();
        let row = |db: &Database| {
            let conn = db.conn.lock().unwrap();
            conn.query_row(
                "SELECT preview || is_pinned || created_at || use_count || last_used_at || content
                    || (SELECT path || fingerprint FROM screenshot_files WHERE item_id = items.id)
                 FROM items WHERE id = ?1",
                [id],
                |r| r.get::<_, String>(0),
            )
        };
        let before = row(&db).unwrap();
        db.delete_with_undo(id).unwrap();
        assert!(db.get(id).unwrap().is_none());
        assert!(db.search_clipboard(SECRET, 10).unwrap().is_empty());
        assert!(!db.undo_delete(id + 1).unwrap(), "only the clip that was deleted");
        assert!(db.undo_delete(id).unwrap());
        assert_eq!(row(&db).unwrap(), before);
        assert_eq!(db.search_clipboard(SECRET, 10).unwrap().len(), 1);
        assert!(!db.undo_delete(id).unwrap(), "only once");

        let first = db.delete_with_undo(id).unwrap();
        assert!(db.undo_delete(id).unwrap());
        let second = db.delete_with_undo(id).unwrap();
        db.forget_deleted(first);
        assert!(db.undo_delete(id).unwrap(), "the time of an earlier delete ran out, not of this one");
        let third = db.delete_with_undo(id).unwrap();
        assert!(third > second);
        db.forget_deleted(third);
        assert!(!db.undo_delete(id).unwrap(), "too late");
    }

    #[test]
    fn library_search_does_not_match_picture_data() {
        let db = Database::open(temp_db("search")).unwrap();
        db.insert("screenshot", "data:image/png;base64,AAAA", "data:image/png;base64,xxABCxx").unwrap();
        let text = db.insert("text", "the abc book", "the abc book").unwrap();
        let found = db.list(None, Some("abc"), 50).unwrap();
        assert_eq!(found.iter().map(|i| i.id).collect::<Vec<_>>(), vec![text.id]);
        assert!(db.list(None, Some("base64"), 50).unwrap().is_empty());
    }

    #[test]
    fn library_search_ignores_case_in_any_language_and_takes_text_literally() {
        let db = Database::open(temp_db("search")).unwrap();
        db.insert("text", "Rødgrød på ÆBLEØEN 100% (a.b)", "Rødgrød").unwrap();
        for hit in ["æbleøen", "RØDGRØD", "100% (a.b)"] {
            assert_eq!(db.list(None, Some(hit), 50).unwrap().len(), 1, "{hit}");
        }
        for miss in ["100_", "a.*b", "aXb", "ble%en"] {
            assert!(db.list(None, Some(miss), 50).unwrap().is_empty(), "{miss}");
        }
        // too long for a pattern, but still a search
        assert!(db.list(None, Some(&"æ1".repeat(200_000)), 50).unwrap().is_empty());
    }

    #[test]
    fn popup_search_lists_best_first_without_sorting_every_match() {
        let db = Database::open(temp_db("search")).unwrap();
        let ids: Vec<i64> =
            (0..6).map(|i| db.insert("text", &format!("apple {i}"), "apple").unwrap().id).collect();
        db.insert("text", "pear", "pear").unwrap();
        {
            let conn = db.conn.lock().unwrap();
            for (id, pinned, uses, created, used) in [
                (ids[0], 1, 0, "2026-01-01", None),
                (ids[1], 0, 9, "2026-01-01", Some("2026-02-01")),
                (ids[2], 0, 5, "2026-01-01", Some("2026-03-01")),
                (ids[3], 0, 1, "2026-01-01", Some("2026-09-01")),
                (ids[4], 0, 0, "2026-05-01", None),
                (ids[5], 0, 0, "2026-04-01", None),
            ] {
                conn.execute(
                    "UPDATE items SET is_pinned = ?2, use_count = ?3, created_at = ?4, last_used_at = ?5 WHERE id = ?1",
                    params![id, pinned, uses, created, used],
                )
                .unwrap();
            }
        }
        let found = db.search_clipboard("a", 10).unwrap();
        let expected = [ids[0], ids[2], ids[1], ids[3], ids[4], ids[5]];
        assert_eq!(found.iter().map(|i| i.id).collect::<Vec<_>>(), expected);
        assert_eq!(db.search_clipboard("apple", 2).unwrap().len(), 2);

        let plan = plan(&db, &Database::popup_search_sql(), params!["\"a\"*", 10]);
        assert!(plan.contains("idx_items_best"), "{plan}");
        assert!(!plan.contains("ORDER BY"), "{plan}");
    }

    #[test]
    fn a_translation_replaces_only_the_text_it_was_made_from() {
        let db = Database::open(temp_db("translate")).unwrap();
        let item = db.insert("text", "hej verden", "hej verden").unwrap();
        let done = db
            .replace_with_translation(item.id, "hej verden", "hello world\n\nhej verden", "hello")
            .unwrap()
            .expect("replaced");
        assert_eq!((done.id, done.content_type.as_str()), (item.id, "translated"));
        assert_eq!(db.search_clipboard("hello", 5).unwrap().len(), 1);

        // edited while the translator was working
        let edited = db.insert("text", "en", "en").unwrap();
        db.update_text_content(edited.id, "to").unwrap();
        assert!(db.replace_with_translation(edited.id, "en", "one", "one").unwrap().is_none());
        assert_eq!(db.get(edited.id).unwrap().unwrap().content, "to");

        // the same text copied again must not leave two equal translations
        let again = db.insert("text", "hej verden", "hej verden").unwrap();
        assert!(db
            .replace_with_translation(again.id, "hej verden", "hello world\n\nhej verden", "hello")
            .unwrap()
            .is_none());
        assert!(db.get(again.id).unwrap().is_none());
    }

    #[test]
    fn password_manager_and_popup_key_settings_are_saved() {
        let db = Database::open(temp_db("newsettings")).unwrap();
        let mut s = db.get_settings().unwrap();
        assert!(s.ignore_password_managers);
        assert_eq!(s.hotkey_palette, "Alt+C");
        s.ignore_password_managers = false;
        s.hotkey_palette = "Alt+X".into();
        db.save_settings(&s).unwrap();
        let s = db.get_settings().unwrap();
        assert!(!s.ignore_password_managers);
        assert_eq!(s.hotkey_palette, "Alt+X");
    }

    /// Large-library timing check (not a pass/fail perf gate; prints timings).
    /// Run: `cargo test --lib large_library -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn large_library_list_and_search_stay_fast() {
        let db = Database::open(temp_db("large")).unwrap();
        // Unpinned history is capped (max 1000); raise it to the ceiling for this check.
        let mut settings = db.get_settings().unwrap();
        settings.max_history = 1000;
        db.save_settings(&settings).unwrap();
        let big = "lorem ipsum dolor sit amet ".repeat(40_000); // ~1 MB
        let t0 = std::time::Instant::now();
        for i in 0..5_000 {
            let body = if i % 250 == 0 { format!("{big} #{i}") } else { format!("clip number {i} with some text") };
            db.insert("text", &body, &body.chars().take(80).collect::<String>()).unwrap();
        }
        let insert = t0.elapsed();
        let t1 = std::time::Instant::now();
        let listed = db.list(None, None, 200).unwrap();
        let list_time = t1.elapsed();
        let bytes: usize = listed.iter().map(|i| i.content.len()).sum();
        let t2 = std::time::Instant::now();
        let found = db.list(None, Some("number 4999"), 200).unwrap();
        let kept = db.list(None, None, 100_000).unwrap().len();
        let search_time = t2.elapsed();
        println!(
            "5000 inserts ({} kept by the history cap): insert {:?}, list(200) {:?} ({} KB payload), search {:?} ({} hits)",
            kept, insert, list_time, bytes / 1024, search_time, found.len()
        );
        assert!(bytes < 200 * 9 * 1024, "list payload must stay capped");
        assert!(list_time < std::time::Duration::from_millis(500));
        assert!(search_time < std::time::Duration::from_millis(500));
        assert_eq!(found.len(), 1, "the newest item must be searchable");
    }

    /// Regression: badges used raw content types ("image") while the sidebar looks up tab
    /// ids ("images"), so Images / Screenshots / Clips / Links never showed a count.
    #[test]
    fn category_counts_match_list() {
        let db = Database::open(temp_db("counts")).unwrap();
        let samples = [
            ("text", "hello"),
            ("translated", "hola

——— original ———
hello"),
            ("image", "data:image/png;base64,AAAA"),
            ("image", "data:image/png;base64,BBBB"),
            ("screenshot", "data:image/png;base64,CCCC"),
            ("video", "C:/clips/a.mp4"),
            ("gif", "C:/clips/b.gif"),
            ("link", "https://example.com"),
            ("math", "2+2"),
            ("code", "fn main() {}"),
        ];
        for (ctype, content) in samples {
            db.insert(ctype, content, content).unwrap();
        }
        let first = db.list(Some("images"), None, 1000).unwrap()[0].id;
        db.toggle_pin(first).unwrap();

        let counts: std::collections::HashMap<String, i64> =
            db.category_counts().unwrap().into_iter().collect();
        for tab in SIDEBAR_TAB_IDS {
            let listed = if *tab == "all" {
                db.list(None, None, 1000).unwrap().len()
            } else {
                db.list(Some(tab), None, 1000).unwrap().len()
            } as i64;
            assert_eq!(
                counts.get(*tab).copied().unwrap_or(0),
                listed,
                "badge for tab {tab:?} must equal what the tab lists"
            );
        }
        assert_eq!(counts["images"], 2);
        assert_eq!(counts["videos"], 2);
        assert_eq!(counts["text"], 2);
        assert_eq!(counts["all"], 10);
    }

    #[test]
    fn list_caps_long_text_but_get_returns_it_all() {
        let db = Database::open(temp_db("listcap")).unwrap();
        let big = "x".repeat(1_000_000);
        let id = db.insert("text", &big, "xxxx").unwrap().id;
        let small_id = db.insert("text", "short note", "short note").unwrap().id;
        let multibyte = "\u{e9}".repeat(20_000);
        let mb_id = db.insert("text", &multibyte, "eee").unwrap().id;
        let link = format!("https://example.com/{}", "a".repeat(50_000));
        let link_id = db.insert("link", &link, "https://example.com").unwrap().id;
        let tr = format!("hola\n\n\u{2014}\u{2014}\u{2014} original \u{2014}\u{2014}\u{2014}\n{}", "o".repeat(20_000));
        let tr_id = db.insert("translated", &tr, "ES").unwrap().id;

        let items = db.list(None, None, 100).unwrap();
        let find = |id: i64| items.iter().find(|i| i.id == id).unwrap();

        let it = find(id);
        assert!(it.content_truncated);
        assert!(it.content.len() <= 8 * 1024, "got {} bytes", it.content.len());
        assert_eq!(it.content_length, Some(1_000_000));
        assert!(!find(small_id).content_truncated);
        assert_eq!(find(small_id).content, "short note");
        assert_eq!(find(small_id).content_length, None);
        // the cut counts characters, so it never splits a multibyte char
        assert!(find(mb_id).content_truncated);
        assert_eq!(find(mb_id).content.chars().count(), LIST_CONTENT_MAX_CHARS);
        assert!(find(link_id).content_truncated);
        // translated rows keep their original section intact
        assert!(!find(tr_id).content_truncated);
        assert_eq!(find(tr_id).content, tr);

        // search paths cap too
        let found = db.search_clipboard("short", 10).unwrap();
        assert_eq!(found[0].content, "short note");
        let like = db.list(None, Some("xxxx"), 10).unwrap();
        assert!(like.iter().any(|i| i.id == id && i.content_truncated));

        // by-id fetch is complete
        let full = db.get(id).unwrap().unwrap();
        assert_eq!(full.content, big);
        assert!(!full.content_truncated);
        assert_eq!(db.get(mb_id).unwrap().unwrap().content, multibyte);

        // events are capped the same way
        let ev = full.for_event();
        assert!(ev.content_truncated);
        assert!(ev.content.len() <= 8 * 1024);
        assert_eq!(ev.content_length, Some(1_000_000));
        assert_eq!(db.get(small_id).unwrap().unwrap().for_event().content, "short note");
    }

    fn temp_db(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "snipclip-test-{name}-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("snipclip.db")
    }

    fn columns(db: &Database) -> Vec<String> {
        let conn = db.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT name FROM pragma_table_info('items')")
            .unwrap();
        let cols = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        cols
    }

    #[test]
    fn new_vault_records_its_schema_version() {
        let path = temp_db("version");
        drop(Database::open(path.clone()).unwrap());
        let conn = Connection::open(&path).unwrap();
        let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        drop(conn);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn upgrade_moves_the_old_replay_shortcut_only_when_replay_was_never_on() {
        for (enabled, stored, expect) in [
            ("0", "Alt+F10", "Control+Shift+F10"),
            ("1", "Alt+F10", "Alt+F10"),
            ("0", "Alt+F7", "Alt+F7"),
        ] {
            let path = temp_db("replay-key");
            {
                let db = Database::open(path.clone()).unwrap();
                db.set_setting("replay_enabled", enabled).unwrap();
                db.set_setting("replay_hotkey", stored).unwrap();
            }
            // As version 1.8.1 left it
            Connection::open(&path).unwrap().pragma_update(None, "user_version", 0).unwrap();
            let db = Database::open(path.clone()).unwrap();
            assert_eq!(db.get_settings().unwrap().replay_hotkey, expect, "{enabled} {stored}");
            // Choosing the old one later is respected
            db.set_setting("replay_hotkey", "Alt+F10").unwrap();
            drop(db);
            let db = Database::open(path.clone()).unwrap();
            assert_eq!(db.get_settings().unwrap().replay_hotkey, "Alt+F10");
            drop(db);
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }
    }

    #[test]
    fn old_vault_is_backed_up_before_it_is_rebuilt() {
        let path = temp_db("prebackup");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, content_type TEXT NOT NULL,
                    content TEXT NOT NULL, preview TEXT NOT NULL,
                    is_pinned INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL);
                 INSERT INTO items (content_type, content, preview, created_at)
                    VALUES ('text', 'first clip', 'first', '2026-01-01T00:00:00+00:00');",
            )
            .unwrap();
        drop(Database::open(path.clone()).unwrap());
        drop(Database::open(path.clone()).unwrap());
        let dir = path.parent().unwrap().join("backups");
        let files: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
        assert_eq!(files.len(), 1, "one backup, made once: {files:?}");
        let conn = Connection::open(&files[0]).unwrap();
        let (sql, content): (String, String) = conn
            .query_row(
                "SELECT (SELECT sql FROM sqlite_master WHERE name = 'items'), content FROM items",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(content, "first clip");
        assert!(sql.find("content TEXT") < sql.find("preview TEXT"), "backup keeps the old layout");
        drop(conn);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn new_vault_keeps_content_last() {
        let path = temp_db("new");
        let db = Database::open(path.clone()).unwrap();
        assert_eq!(columns(&db).last().map(String::as_str), Some("content"));
        let item = db.insert("text", "hello world", "hello world").unwrap();
        assert_eq!(db.get(item.id).unwrap().unwrap().content, "hello world");
        assert!(db.insert("text", "hello world", "hello world").is_err());
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn old_vault_is_reordered_without_losing_anything() {
        let path = temp_db("old");
        {
            // the schema as shipped up to v1.7.0, with `content` third
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE items (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    content_type TEXT NOT NULL,
                    content TEXT NOT NULL,
                    preview TEXT NOT NULL,
                    is_pinned INTEGER NOT NULL DEFAULT 0,
                    created_at TEXT NOT NULL
                );
                CREATE INDEX idx_items_pinned ON items(is_pinned);
                ALTER TABLE items ADD COLUMN use_count INTEGER NOT NULL DEFAULT 0;
                ALTER TABLE items ADD COLUMN last_used_at TEXT;
                ALTER TABLE items ADD COLUMN source_app TEXT;
                INSERT INTO items (content_type, content, preview, is_pinned, created_at, use_count, source_app)
                    VALUES ('text', 'first clip', 'first', 1, '2026-01-01T00:00:00+00:00', 3, 'notepad.exe');
                INSERT INTO items (content_type, content, preview, is_pinned, created_at)
                    VALUES ('link', 'https://example.com', 'example', 0, '2026-01-02T00:00:00+00:00');
                INSERT INTO items (content_type, content, preview, is_pinned, created_at)
                    VALUES ('text', 'deleted later', 'deleted', 0, '2026-01-03T00:00:00+00:00');
                DELETE FROM items WHERE id = 3;",
            )
            .unwrap();
        }

        let db = Database::open(path.clone()).unwrap();
        assert_eq!(columns(&db).last().map(String::as_str), Some("content"));

        let first = db.get(1).unwrap().unwrap();
        assert_eq!(first.content, "first clip");
        assert_eq!(first.preview, "first");
        assert!(first.is_pinned);
        assert_eq!(first.source_app.as_deref(), Some("notepad.exe"));
        assert_eq!(first.width, None);
        let use_count: i64 = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT use_count FROM items WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(use_count, 3);

        let listed = db.list(None, None, 50).unwrap();
        assert_eq!(listed.iter().map(|i| i.id).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(db.search_clipboard("example", 10).unwrap().len(), 1);
        assert_eq!(db.search_fts("\"exam\"*", 10).unwrap().len(), 1);
        // dots and hyphens used to be FTS5 syntax errors
        assert_eq!(db.search_clipboard("example.com", 10).unwrap().len(), 1);
        assert!(db.search_clipboard("no-such-thing", 10).unwrap().is_empty());

        // id 3 was used and deleted before the upgrade; it must not be handed out again
        let next = db.insert("text", "after upgrade", "after").unwrap();
        assert_eq!(next.id, 4);

        // the ordering index exists and the redundant one is gone
        let indexes: Vec<String> = {
            let conn = db.conn.lock().unwrap();
            let mut stmt = conn
                .prepare("SELECT name FROM pragma_index_list('items')")
                .unwrap();
            let v = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            v
        };
        assert!(indexes.iter().any(|n| n == "idx_items_pinned_created"));
        assert!(!indexes.iter().any(|n| n == "idx_items_pinned"));

        // reopening is a no-op
        drop(db);
        let db = Database::open(path.clone()).unwrap();
        assert_eq!(db.list(None, None, 50).unwrap().len(), 3);
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
