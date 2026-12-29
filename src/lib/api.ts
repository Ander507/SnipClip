import { invoke } from "@tauri-apps/api/core";
import type { AppSettings, CaptureResult, ClipboardItem, ReplayStatus } from "./types";

/**
 * List / search / event payloads cap long text server-side (`contentTruncated`). Mark the cut
 * with a trailing "…" so every preview shows it; `getItem` returns the untouched full text.
 */
export function markTruncated(item: ClipboardItem): ClipboardItem {
  return item.contentTruncated ? { ...item, content: `${item.content}…` } : item;
}

export function listItems(
  category?: string,
  query?: string,
  limit = 200
): Promise<ClipboardItem[]> {
  return invoke<ClipboardItem[]>("list_items", {
    category: category === "all" ? null : category,
    query: query || null,
    limit,
  }).then((items) => (Array.isArray(items) ? items.map(markTruncated) : items));
}

/** Popup search — pins first, frecency within a query. `limit` is clamped to 5–100 server-side. */
export function searchClipboard(query: string, limit?: number): Promise<ClipboardItem[]> {
  return invoke<ClipboardItem[]>("search_clipboard", { query, limit: limit ?? null }).then(
    (items) => (Array.isArray(items) ? items.map(markTruncated) : items)
  );
}

/**
 * Downscaled preview of an image / screenshot item (longest edge ≤ `maxSize` px), decoded from
 * the full image and cached server-side. The stored `preview` is only 64 px — too small for
 * grid tiles or the popup's image cards. Resolves to null for non-image items.
 */
export function itemThumbnail(id: number, maxSize: number): Promise<string | null> {
  return invoke("item_thumbnail", { id, maxSize });
}

/** Payload of the `palette-show` event. Cursor is in CSS px relative to the palette window. */
export interface PaletteShowPayload {
  cursorX?: number | null;
  cursorY?: number | null;
}

export function paletteCopyItem(id: number): Promise<void> {
  return invoke("palette_copy_item", { id });
}

export type PasteMode = "paste" | "typeOut" | "copyOnly";

/** Key tapped between clips when pasting a batch into form fields. */
export type FieldKey = "none" | "tab" | "enter";

export type TransformKind =
  | "plainText"
  | "trim"
  | "singleLine"
  | "stripIndent"
  | "dedupeLines"
  | "sortLines"
  | "lower"
  | "upper"
  | "title"
  | "sentence"
  | "snake"
  | "kebab"
  | "camel"
  | "slugify"
  | "jsonPretty"
  | "jsonMinify"
  | "base64Encode"
  | "base64Decode"
  | "urlEncode"
  | "urlDecode"
  | "stripHtml";

export type TransformOption = {
  kind: TransformKind;
  label: string;
  suggested: boolean;
};

export type PasteResult = {
  mode: PasteMode;
  targetTitle: string;
  typed: boolean;
  count: number;
  transform: string | null;
  /** A paste was asked for but no safe app was tracked: copied only, nothing was hidden. */
  fallbackCopy?: boolean;
};

/** The app Enter would paste into. Null when nothing safe is tracked (gone, hidden, desktop, us). */
export type PasteTarget = {
  title: string;
  exe: string | null;
  /** Short display name, e.g. "Visual Studio Code". */
  name: string;
};

/** Status line for a paste that fell back to a plain copy. */
export const NO_PASTE_TARGET_MESSAGE = "Copied — no app to paste into";

/** Which app a paste would land in right now (re-validated on every call, never cached). */
export function pasteTargetInfo(): Promise<PasteTarget | null> {
  return invoke("paste_target_info");
}

/** Hide SnipClip, restore previous app, Ctrl+V (or Unicode type-out). */
export function pasteItem(
  id: number,
  mode: PasteMode = "paste",
  transform: TransformKind | null = null
): Promise<PasteResult> {
  return invoke("paste_item", { id, mode, transform });
}

/** Paste several clips — merged, or tabbed through form fields. */
export function pasteItems(
  ids: number[],
  mode: PasteMode = "paste",
  transform: TransformKind | null = null,
  fieldKey: FieldKey = "none"
): Promise<PasteResult> {
  return invoke("paste_items", { ids, mode, transform, fieldKey });
}

export function transformOptions(id: number): Promise<TransformOption[]> {
  return invoke("transform_options", { id });
}

export function transformPreview(id: number, transform: TransformKind): Promise<string> {
  return invoke("transform_preview", { id, transform });
}

export function hideCommandPalette(): Promise<void> {
  return invoke("hide_command_palette");
}

export function showCommandPalette(): Promise<void> {
  return invoke("show_command_palette");
}

export function togglePin(id: number): Promise<boolean> {
  return invoke("toggle_pin", { id });
}

/** Removes the library entry only; a clip's file stays on disk. Gone at once, see `undoDeleteItem`. */
export function deleteItem(id: number): Promise<void> {
  return invoke("delete_item", { id });
}

/** Brings back the item deleted last. False when that is too long ago. */
export function undoDeleteItem(id: number): Promise<boolean> {
  return invoke("undo_delete_item", { id });
}

/** Moves a clip/GIF file to the Recycle Bin and removes its entry. Resolves to the file name. */
export function deleteItemFile(id: number): Promise<string> {
  return invoke("delete_item_file", { id });
}

export function clearHistory(): Promise<void> {
  return invoke("clear_history");
}

export function copyItem(id: number): Promise<void> {
  return invoke("copy_item", { id });
}

/** Type / paste arbitrary text (emoji, kaomoji, symbols) into the previous app. */
export function pasteText(text: string, mode: PasteMode = "typeOut"): Promise<PasteResult> {
  return invoke("paste_text", { text, mode });
}

export interface GifItem {
  id: string;
  slug: string;
  title: string;
  previewUrl: string;
  previewWidth: number;
  previewHeight: number;
  gifUrl: string;
}

export interface GifPage {
  items: GifItem[];
  page: number;
  hasNext: boolean;
}

/** KLIPY trending (empty query) or search. Rejects with "KLIPY_KEY_MISSING" / "KLIPY_KEY_INVALID". */
export function klipyGifs(query: string, page = 1): Promise<GifPage> {
  return invoke("klipy_gifs", { query: query.trim() || null, page });
}

/** Download a KLIPY GIF into the local cache; resolves to its file path. */
export function prepareGif(url: string, slug: string): Promise<string> {
  return invoke("prepare_gif", { url, slug });
}

/** Paste a cached GIF file (as a real file, like Explorer copy) into the previous app. */
export function pasteFile(path: string, mode: PasteMode = "paste"): Promise<PasteResult> {
  return invoke("paste_file", { path, mode });
}

export function openUrl(url: string): Promise<void> {
  return invoke("open_url", { url });
}

export function updateClipboardItem(id: number, content: string): Promise<ClipboardItem> {
  return invoke<ClipboardItem>("update_clipboard_item", { id, content }).then(markTruncated);
}

/** Full item by id — `content` is complete even when list payloads are capped. */
export function getItem(id: number): Promise<ClipboardItem | null> {
  return invoke("get_item", { id });
}

export function captureScreen(): Promise<CaptureResult> {
  return invoke("capture_screen");
}

export function captureScreenRegion(
  x: number,
  y: number,
  width: number,
  height: number
): Promise<CaptureResult> {
  return invoke("capture_screen_region", { x, y, width, height });
}

export function captureRegionOcr(
  x: number,
  y: number,
  width: number,
  height: number
): Promise<{ text: string; lineCount: number }> {
  return invoke("capture_region_ocr", { x, y, width, height });
}

export function saveSnip(dataUrl: string, path: string): Promise<void> {
  return invoke("save_snip", { dataUrl, path });
}

export function copyImage(dataUrl: string): Promise<void> {
  return invoke("copy_image", { dataUrl });
}

export function saveSnipToVault(
  dataUrl: string,
  width: number,
  height: number
): Promise<ClipboardItem> {
  return invoke("save_snip_to_vault", { dataUrl, width, height });
}

/** What happened to the picture file in Pictures after part of a screenshot was hidden. */
export type SavedOriginal = "none" | "replaced" | "changedElsewhere" | "unknown";

/** `hides`: something was covered, so the saved original is replaced too. */
export function updateVaultImage(
  id: number,
  dataUrl: string,
  width: number,
  height: number,
  hides: boolean
): Promise<SavedOriginal> {
  return invoke("update_vault_image", { id, dataUrl, width, height, hides });
}

export function listThemePacks(): Promise<import("./theme").ThemePack[]> {
  return invoke("list_theme_packs");
}

export function saveThemePack(
  pack: import("./theme").ThemePack
): Promise<import("./theme").ThemePack> {
  return invoke("save_theme_pack", { pack });
}

export function deleteThemePack(id: string): Promise<void> {
  return invoke("delete_theme_pack", { id });
}

export function exportThemePack(id: string): Promise<string> {
  return invoke("export_theme_pack", { id });
}

export function importThemePack(json: string): Promise<import("./theme").ThemePack> {
  return invoke("import_theme_pack", { json });
}

export function readImageAsDataUrl(path: string): Promise<string> {
  return invoke("read_image_as_data_url", { path });
}

/** Opens a native save dialog; resolves false if cancelled. The path never passes through the webview. */
export function exportThemeFile(contents: string, defaultName: string): Promise<boolean> {
  return invoke("export_theme_file", { contents, defaultName });
}

/** Opens a native open dialog (.json, max 5 MB); resolves null if cancelled. */
export function importThemeFile(): Promise<string | null> {
  return invoke("import_theme_file");
}

export function hideMainWindow(): Promise<void> {
  return invoke("hide_main_window");
}

export function showMainWindow(): Promise<void> {
  return invoke("show_main_window");
}

export function beginSnip(mode?: "snip" | "record"): Promise<void> {
  return invoke("begin_snip", { mode: mode ?? null });
}

export function beginRecord(): Promise<void> {
  return beginSnip("record");
}

export function delayedSnip(delayMs: number): Promise<void> {
  return invoke("delayed_snip", { delayMs });
}

export function hideSnipper(): Promise<void> {
  return invoke("hide_snipper");
}

export function closeSnipper(restoreMain = false): Promise<void> {
  return invoke("close_snipper", { restoreMain });
}

export function getSettings(): Promise<AppSettings> {
  return invoke("get_settings");
}

let lastSave: Promise<unknown> = Promise.resolve();

/** One at a time, so the last change is the one that stays saved. */
export function updateSettings(settings: AppSettings): Promise<AppSettings> {
  const save = lastSave.then(() => invoke<AppSettings>("update_settings", { settings }));
  lastSave = save.catch(() => undefined);
  return save;
}

export function getClipboardPaused(): Promise<boolean> {
  return invoke("get_clipboard_paused");
}

export function toggleClipboardPaused(): Promise<boolean> {
  return invoke("toggle_clipboard_paused");
}

export function getRunningApps(): Promise<string[]> {
  return invoke("get_running_apps");
}

export function getCategoryCounts(): Promise<Record<string, number>> {
  return invoke("category_counts").then((rows) => {
    const out: Record<string, number> = {};
    if (Array.isArray(rows)) {
      for (const [k, v] of rows as [string, number][]) out[k] = v;
    }
    return out;
  });
}

export type BackupSummary = {
  items: number;
  pinned: number;
  encrypted: boolean;
  needsPassword: boolean;
};

export async function exportVault(path: string): Promise<BackupSummary> {
  return invoke("export_vault", { path });
}

/** Checks a backup and reports what is in it. Nothing changes until `confirmVaultImport`. */
export async function prepareVaultImport(
  path: string,
  password?: string
): Promise<BackupSummary> {
  return invoke("prepare_vault_import", { path, password: password || null });
}

export async function confirmVaultImport(): Promise<void> {
  return invoke("confirm_vault_import");
}

export async function cancelVaultImport(): Promise<void> {
  return invoke("cancel_vault_import");
}

export type StartupNotice = {
  kind: "restored" | "restore-failed" | "recovered" | "password-inactive";
  message: string;
};

export async function takeStartupNotice(): Promise<StartupNotice | null> {
  return invoke("take_startup_notice");
}

export type VaultStatus = {
  locked: boolean;
  /** The library is encrypted on disk. */
  protected: boolean;
  /** A password from v1.8.1 or earlier is set that never protected the library. */
  inactivePassword: boolean;
  /** Folder holding older, unencrypted copies of the library, if there are any. */
  readableBackups: string | null;
};

export function vaultStatus(): Promise<VaultStatus> {
  return invoke("vault_status");
}

/** Set or change the vault password. An empty password removes it. */
export function setVaultPassword(password: string): Promise<VaultStatus> {
  return invoke("set_vault_password", { password });
}

export async function unlockVault(password: string): Promise<void> {
  return invoke("unlock_vault", { password });
}


export function copyTextFromImage(id: number): Promise<string> {
  return invoke("copy_text_from_image", { id });
}

export function extractTextFromImage(imagePath: string): Promise<string> {
  return invoke("extract_text_from_image", { imagePath });
}

export function isOcrAvailable(): Promise<boolean> {
  return invoke("is_ocr_available");
}

export function runOcr(dataUrl: string): Promise<string> {
  return invoke("run_ocr", { dataUrl });
}

export function copyText(text: string): Promise<void> {
  return invoke("copy_text", { text });
}

export interface FinalizeScreenshotResult {
  vaultId: number;
  width: number;
  height: number;
  item: ClipboardItem;
}

export function finalizeScreenshot(
  dataUrl: string,
  width: number,
  height: number
): Promise<FinalizeScreenshotResult> {
  return invoke("finalize_screenshot", { dataUrl, width, height });
}

export function closeScreenshotPopup(): Promise<void> {
  return invoke("close_screenshot_popup");
}

export interface RecordRegion {
  physX: number;
  physY: number;
  physW: number;
  physH: number;
}

export function startRegionRecording(
  x: number,
  y: number,
  width: number,
  height: number,
  fps: number,
  format: string,
  systemAudio = false
): Promise<void> {
  return invoke("start_region_recording", {
    x,
    y,
    width,
    height,
    fps,
    format,
    systemAudio,
  });
}

export function pauseRegionRecording(): Promise<boolean> {
  return invoke("pause_region_recording");
}

export interface StoppedRecording {
  filePath: string;
  /** Why it ended early, or what is missing. */
  note: string | null;
}

/** Stops, saves to the library and opens the editor. */
export function stopRegionRecording(): Promise<StoppedRecording> {
  return invoke("stop_region_recording");
}

/** What the editor should play: the file itself, or a video copy of a GIF. */
export function videoEditorSource(path: string): Promise<string> {
  return invoke("video_editor_source", { path });
}

export interface FinalizeRecordingResult {
  vaultId: number;
  filePath: string;
  width: number;
  height: number;
  item: ClipboardItem;
}

export interface CropParams {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface VideoEditorPayload {
  filePath: string;
  width: number;
  height: number;
  vaultId?: number | null;
  /** Just recorded: saving an edit replaces the original. */
  isDraft?: boolean;
  note?: string | null;
}

export function processVideoClip(args: {
  inputPath: string;
  outputFormat: string;
  startSec: number;
  endSec: number;
  crop?: CropParams | null;
  muteAudio: boolean;
}): Promise<string> {
  return invoke("process_video_clip", {
    inputPath: args.inputPath,
    outputFormat: args.outputFormat,
    startSec: args.startSec,
    endSec: args.endSec,
    crop: args.crop ?? null,
    muteAudio: args.muteAudio,
  });
}

export function saveProcessedRecording(args: {
  filePath: string;
  outputFormat: string;
  width: number;
  height: number;
  vaultId?: number | null;
  discardInput?: string | null;
}): Promise<FinalizeRecordingResult> {
  return invoke("save_processed_recording", {
    filePath: args.filePath,
    outputFormat: args.outputFormat,
    width: args.width,
    height: args.height,
    vaultId: args.vaultId ?? null,
    discardInput: args.discardInput ?? null,
  });
}

export function discardRecording(filePath: string, vaultId?: number | null): Promise<void> {
  return invoke("discard_recording", { filePath, vaultId: vaultId ?? null });
}

export function openVideoEditor(args: {
  filePath: string;
  width?: number;
  height?: number;
  vaultId?: number | null;
}): Promise<void> {
  return invoke("open_video_editor", {
    filePath: args.filePath,
    width: args.width ?? null,
    height: args.height ?? null,
    vaultId: args.vaultId ?? null,
  });
}

export function videoEditorReady(): Promise<VideoEditorPayload | null> {
  return invoke("video_editor_ready");
}

export function closeVideoEditor(): Promise<void> {
  return invoke("close_video_editor");
}

export function showRecorderBar(args: {
  screenX: number;
  screenY: number;
  region: RecordRegion;
  format?: string;
  fps?: number;
}): Promise<void> {
  return invoke("show_recorder_bar", {
    screenX: args.screenX,
    screenY: args.screenY,
    region: {
      physX: args.region.physX,
      physY: args.region.physY,
      physW: args.region.physW,
      physH: args.region.physH,
    },
    format: args.format ?? "gif",
    fps: args.fps ?? 0,
  });
}

export function hideRecorderBar(): Promise<void> {
  return invoke("hide_recorder_bar");
}

export interface RecorderBarPayload {
  region: RecordRegion;
  format?: string;
  fps?: number;
}

export function recorderBarReady(): Promise<RecorderBarPayload | null> {
  return invoke("recorder_bar_ready");
}

const IS_MAC = typeof navigator !== "undefined" && /Mac/i.test(navigator.platform || navigator.userAgent);

/** Screen recording, instant replay, direct paste and text recognition only exist on Windows. */
export const IS_WINDOWS = typeof navigator !== "undefined" && /Windows/i.test(navigator.userAgent);

/** Compact hotkey for chips and hints — ⌃⇧S on macOS, Ctrl+Shift+S everywhere else. */
export function formatHotkeyShort(accel: string): string {
  if (!IS_MAC) return formatHotkeyLabel(accel);
  return accel
    .replace(/CommandOrControl/gi, "⌘")
    .replace(/Control/gi, "⌃")
    .replace(/Shift/gi, "⇧")
    .replace(/Alt/gi, "⌥")
    .replace(/\+/g, "");
}

/** Readable accelerator for UI copy (Ctrl+Shift+D). */
export function formatHotkeyLabel(accel: string): string {
  return accel
    .replace(/CommandOrControl/gi, "Ctrl")
    .replace(/Control/gi, "Ctrl")
    .replace(/\s*\+\s*/g, "+");
}

export function replayStatus(): Promise<ReplayStatus> {
  return invoke("replay_status");
}

/** Saves the end of the replay buffer as an mp4 and adds it to the vault: all of it, or the last `seconds`. */
export function saveReplayClip(seconds?: number): Promise<ClipboardItem> {
  return invoke("save_replay_clip", { seconds: seconds ?? null });
}

/** For windows made when needed: call once listening, returns the message sent before that. */
export function windowReady<T>(): Promise<T | null> {
  return invoke("window_ready");
}

/** Opens the library, which may have to load first, and has it act on `event`. */
export function openInLibrary(event: "open-settings" | "open-screenshot-editor", payload: object): Promise<void> {
  return invoke("open_in_library", { event, payload });
}

/** Tells the app if the hidden library can be unloaded without losing anything. */
export function libraryHasNothingOpen(nothing: boolean): Promise<void> {
  return invoke("library_has_nothing_open", { nothing });
}

export interface FfmpegStatus {
  path: string | null;
  /** SnipClip downloaded it itself. */
  own: boolean;
  canInstall: boolean;
  version: string;
  bytes: number;
  /** Bytes so far while it downloads, else null. */
  received: number | null;
}

export function ffmpegStatus(): Promise<FfmpegStatus> {
  return invoke("ffmpeg_status");
}

/** Resolves once ffmpeg is checked and in place. */
export function installFfmpeg(): Promise<void> {
  return invoke("install_ffmpeg");
}

export function cancelFfmpegDownload(): Promise<void> {
  return invoke("cancel_ffmpeg_download");
}
