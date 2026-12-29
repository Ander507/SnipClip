# SnipClip v1.8.1 audit: React/TypeScript frontend and repo hygiene

Method: reading code only. Nothing was built, launched or edited. CONFIRMED means traced by reading. SUSPECTED means a runtime test is still needed (named per item). Paths are relative to `C:\Users\ander\Documents\HackTheClub\SnipClip`.
Excluded: SnipOverlay, SnipSelector, SnipPage, VideoEditorModal, VideoEditorPage.

Totals: 2 Critical, 7 High, 18 Medium, 12 Low.

---

## Critical

### F1. Vault export (backup) always fails
- Status: CONFIRMED
- Where: `src/components/SettingsView.tsx:844-857`, `src-tauri/src/commands.rs:1076-1096`
- What: The UI passes a FILE path from `save()` (`snipclip-vault-YYYY-MM-DD.db`). `export_vault` treats it as a DIRECTORY (`Path::new(&path).join("snipclip.db")`). The directory does not exist, so `fs::copy` fails every time. The error is rendered at the bottom of the settings page (F11), so the user likely never sees it.
- Also wrong once the path is fixed: (a) right after a password is set, `snipclip.db.enc` exists as a snapshot from that moment, and export copies that stale snapshot instead of the live data; (b) after an unlock, `.enc` is removed (`vault.rs:252`), so export writes a PLAINTEXT copy of a password-protected vault without saying so; (c) it copies a live db/-wal/-shm set with no checkpoint.
- Repro: Settings > Backup > Export, pick any folder, Save. No file appears. Scroll to the bottom to see "failed to copy snipclip.db".
- Fix: Treat `path` as the destination file. Write a consistent snapshot (`VACUUM INTO` or the SQLite backup API), encrypt it if a password is set, verify it opens. Show success or failure next to the button. Add a round-trip test.

### F2. Restore overwrites the library with no confirmation, validation or backup
- Status: CONFIRMED (startup failure on a junk file: runtime test with a non-SQLite `.db`)
- Where: `src/components/SettingsView.tsx:859-872`, `src-tauri/src/commands.rs:1099-1114`, `src-tauri/src/lib.rs:150-197`
- What:
  - One file pick stages the file. No "this replaces your whole library" confirm; only a "Saved" flash and a toast.
  - `import_vault` copies any file without checking it. On the next launch it is renamed over `snipclip.db`. The old library is gone.
  - A non-SQLite file makes `Database::open` fail, `setup` returns `Err`, and the app cannot start.
  - The old `-wal`/`-shm` files are left beside the new database (corruption risk).
  - Encrypted backups cannot be restored: the dialog filters to `db`, and `is_enc` is never true because the staged name is always `snipclip.db.import`.
  - With a password set: after exit only `.enc` exists, so the import creates `snipclip.db` next to it. `at_rest_locked` is then false, the imported file opens with no password, and the old encrypted library is orphaned.
- Repro: Settings > Backup > Restore, pick any `.db`, restart.
- Fix: Validate (header, `integrity_check`, expected schema) before staging; confirm with item counts; move the current db (plus wal/shm/enc) to a timestamped backup; fall back to it if open fails; handle encrypted imports explicitly.

## High

### F3. "Cancel" on the unlock dialog drops the user into a throwaway database
- Status: CONFIRMED
- Where: `src/App.tsx:1519-1567` (Cancel at 1546-1556), `src-tauri/src/lib.rs:165-183`
- What: Cancel only does `setVaultLocked(false)`. The open database is the placeholder `snipclip.unlocking.db`. The library looks empty, clipboard captures go into the placeholder (the monitor has no lock check), and the placeholder is deleted at exit/next launch. There is no way to reopen the unlock dialog. The captures also sit unencrypted on disk meanwhile.
- Repro: Set a password, quit, relaunch, press Cancel, copy something, restart, unlock. The copy is gone.
- Fix: Cancel should hide/quit, not unlock the UI. Keep a locked screen with "Unlock" and pause capture while locked.

### F4. Only the newest 200 items per tab can be browsed
- Status: CONFIRMED
- Where: `src/lib/api.ts:12-22` (`limit = 200`), `src/App.tsx:189` (only caller, no paging)
- What: `maxHistory` defaults to 500 and allows 1000. Sidebar counts show the full totals, but the list stops at 200. Older unpinned items are reachable only by search.
- Repro: Store more than 200 items, scroll to the end of "All".
- Fix: Cursor paging driven by the virtualizer (`before created_at/id`), or pass `maxHistory` as the limit as a stopgap.

### F5. Vault password is typed once, with "there is no recovery"
- Status: CONFIRMED
- Where: `src/components/SettingsView.tsx:2175-2193`, handler `774-798`
- What: One masked field, no confirmation, no minimum length. One typo permanently locks the library at the next quit.
- Repro: Set vault password with a typo, quit, relaunch.
- Fix: Confirm field, minimum length, show-password toggle, re-verify before first encryption, keep one backup. The input also needs a label.

### F6. GIF tab retries a failed next page forever
- Status: CONFIRMED by reading (runtime: open the GIF tab, search, go offline, scroll to the end, watch the request count)
- Where: `src/components/palette/GifPanel.tsx:55-95`, error block `222-233`
- What: On a page N+1 failure `hasNext` stays true. The error block replaces the grid, which leaves the sentinel visible. `loading` changing to false re-creates the IntersectionObserver, which fires at once and calls `load(term, page + 1)` again, which clears the error. This loops as long as the sentinel is visible (offline, 429). A failed new search can also request the old page number for the new term.
- Fix: Do not observe while `error` is set; retry only from the button (with the failed page); reset `hasNext` and `page` when the term changes. Show paste errors separately so they do not replace the grid.

### F7. Palette: fast "type, Enter" pastes the wrong item into another app
- Status: CONFIRMED
- Where: `src/CommandPalettePage.tsx:241-245` (100 ms debounce), `501-511` (Enter)
- What: Enter uses `results` of the previous query while the new search is pending. The stale top item is pasted into the target app. The main window already guards this case; the palette does not. This can paste sensitive content somewhere unintended.
- Repro: Open with Alt+C, type a term and press Enter immediately.
- Fix: Track which query `results` belong to; on Enter, if stale, await the search and then act.

### F8. README privacy and encryption claims are contradicted by the code
- Status: CONFIRMED
- `README.md:66` "no cloud, no account, no telemetry" and `:101` "Nothing leaves the machine". The optional translator sends copied text to `api.mymemory.translated.net` in a GET query string (`src-tauri/src/translate.rs:109-111`, off by default). The GIF tab sends search terms plus a persistent `customer_id` to KLIPY (`klipy.rs:16,104`). The updater contacts GitHub. Recording downloads FFmpeg at runtime (`recording.rs:192`). "No telemetry" looks true; "nothing leaves the machine" is not.
- `README.md:63,87` "encrypted at rest (AES-256-GCM)". Encryption happens only at a clean exit (`lib.rs:355-368`). While running, after a crash, power loss or forced kill, the database is plaintext. Screenshot and recording files in Pictures/Videos are never encrypted.
- Fix: State exactly what is sent and when; say "encrypted when you quit" (the Settings copy at `SettingsView.tsx:2158-2162` already does); exclude media files explicitly.

### F9. Undo after switching tab shows the wrong list
- Status: CONFIRMED (ranked High because it shows wrong data under a heading)
- Where: `src/App.tsx:787-821` (line 815 `void refresh().then(...)`)
- What: The toast's Undo holds the `refresh` from delete time, bound to that tab and query. It also bumps the sequence number, so its old-tab result wins.
- Repro: In "All", press Delete, switch to "Links" within 5 s, press Undo. Links shows All's items.
- Fix: Call through a `refreshRef`.

## Medium

### F10. A deleted item comes back if the app quits within 5 s
- Status: CONFIRMED
- Where: `src/App.tsx:770-785`
- What: The delete is a JS timer. The commit-on-unmount effect does not run on process exit or tray Quit. Until commit, the palette still shows and pastes the item. A later toast also replaces the Undo button. Matters for someone deleting a copied secret.
- Fix: Soft-delete in the database immediately (tombstone plus undo), or flush on exit from Rust.

### F11. Settings errors are rendered off screen; some failures hide completely
- Status: CONFIRMED
- Where: `src/components/SettingsView.tsx:2355-2359` (errors from save 715-731, tabs 823-842, export, import), `512-520` (`getSettings` with no `.catch`, stuck on "Loading settings..." forever), `src/App.tsx:199-205` (failed list load shows an empty library), palette pin/clear/search only `console.error`.
- Repro: Choose a hotkey the OS rejects, or export (F1), and press the button near the top of Settings.
- Fix: Sticky error bar or inline errors with `role="alert"`; error state with Retry for load failures.

### F12. Every settings save resizes and re-centers the window
- Status: CONFIRMED
- Where: `src/App.tsx:1294-1301`, `src/lib/compactDock.ts:29-34`
- What: `onSaved` calls `applyStudioLayout()` (960x660, centered) when compact dock is off. It also runs for tab show/hide, and setting or removing a password.
- Repro: Resize the window, open Settings, toggle a sidebar tab.
- Fix: Apply a layout only when `compactDock` actually changed.

### F13. New items appear in the Math tab
- Status: CONFIRMED
- Where: `src/lib/search.ts:22-36` (no `math` case, falls to `return true`), used at `src/App.tsx:331-346`
- Fix: Add the case (match the backend rule), make the switch exhaustive.

### F14. A new capture breaks the "Pinned" section
- Status: CONFIRMED
- Where: `src/App.tsx:331-346`, `src/components/itemParts.tsx:115-138`
- What: The new unpinned item is prepended above the pins. Only a leading pinned run counts as "Pinned", so the section disappears until the next refresh.
- Fix: Insert after the pinned run.

### F15. Palette is not usable by keyboard beyond the list, and is silent for screen readers
- Status: CONFIRMED
- Where: `src/CommandPalettePage.tsx:466-470`, `src/components/palette/PaletteItem.tsx:104-182`
- What: Tab is always `preventDefault`ed for transform cycling, so focus never reaches tabs, Clear all, pin or Close. Items are `role="button" tabIndex={-1}` with a nested button, with no listbox, `aria-selected` or `aria-activedescendant`. Selection changes are not announced. The pin button shows on mouse hover only. `index.css:359` excludes popup mode from the focus ring, which the palette uses.
- Fix: Combobox + listbox pattern; move transform cycling to another key (or Tab only when a transform bar is open); visible focus.

### F16. Emoji and symbol panels: Enter on a focused button inserts a different cell; no virtualization
- Status: CONFIRMED (jank: SUSPECTED, React profiler)
- Where: `EmojiPanel.tsx:116`, `TextPickerPanel.tsx:73`, `PickerGrid.tsx:41-45`
- What: The root Enter handler preempts the focused category, skin-tone or emoji button and inserts `selected`. About 1900 buttons render at once; hover sets state and re-renders them all; arrow up/down measures every node.
- Fix: Ignore Enter when the target is another control; virtualize rows; memoize cells; compute neighbours from column count.

### F17. SelectDropdown cannot be operated by keyboard
- Status: CONFIRMED
- Where: `src/components/SelectDropdown.tsx:105-125`
- What: Portal listbox with no arrow keys and no focus move. It is appended to `body`, so Tab from the trigger does not reach the options. Escape is not stopped from propagating.
- Fix: Native `select`, or focus the active option, arrows/Home/End/type-ahead, restore focus on close.

### F18. No focus trap in modal surfaces
- Status: CONFIRMED
- Where: `src/components/media/MediaViewer.tsx:437-440`, `src/App.tsx:1519-1567`
- What: Tab leaves the viewer and the lock overlay into the app behind. The lock overlay has no `role="dialog"`/`aria-modal`, its password field has no label, and the global keydown handler (`App.tsx:1070-1233`) does not check `vaultLocked`.
- Fix: Shared dialog component with `inert` on the background; disable global shortcuts while locked.

### F19. Library list and grid semantics
- Status: CONFIRMED (screen reader behaviour: SUSPECTED, test with Narrator)
- Where: `ClipboardList.tsx:248`, `ClipboardItemRow.tsx:185`, `ClipboardGrid.tsx:252,387`
- What: `role="listbox"` with options that contain buttons (invalid nesting), options are not focusable and there is no `aria-activedescendant`. Grid tiles for text items have an `aria-label` that hides the content.
- Fix: Use `role="grid"` or a plain list with real focusable rows and roving tabindex.

### F20. Text contrast fails WCAG AA
- Status: CONFIRMED (computed from theme values)
- Where: `src/index.css:50-51,69-70`, `src/lib/theme.ts:111-147`
- Dark: muted `#777` 3.6:1 on `#202020` (3.1 on hover); faint `#666` 2.8:1. Light: faint `#8a8a8a` 3.1:1 on `#f3f3f3`. Accent used as text in light mode (about 50 `text-accent` uses): cyan 1.6:1, yellow 1.5:1, default light blue 2.5:1. Much of this text is 9-11 px (35 `text-[9px]`/`text-[10px]` uses).
- Fix: Dark muted at least `#9a9a9a`, faint `#8a8a8a`; a separate darkened `--sc-accent-text` for light mode; minimum 11-12 px.

### F21. No Settings guard: vault password can be removed with one click
- Status: CONFIRMED
- Where: `src/components/SettingsView.tsx:800-821`, `2166-2172`, `src-tauri/src/commands.rs:1170-1228`
- What: No current-password prompt and no confirmation while the app is unlocked.
- Fix: Require the current password, verified in Rust.

### F22. Seven webviews at startup; some hidden ones do real work
- Status: CONFIRMED for what loads; memory/CPU cost SUSPECTED (measure per-process private bytes, with and without a wallpaper)
- Each webview loads the React chunk (~220 kB), CSS, and calls `get_settings`. All windows except main start hidden; close only hides (`lib.rs` CloseRequested).

| Window | While hidden |
|---|---|
| main (after close/minimized) | Full App mounted, handles every clipboard event, 30 s clock; Settings replay poll every 2 s if Settings is open (`SettingsView.tsx:491-509`); status pill polls `app_status` every 1 s unless `document.hidden` is set |
| snipper | `SnipPage` starts `active=true`, so SnipSelector is mounted; `useThemeSync()` with effects (wallpaper data URL) |
| video_editor | Lazy chunk loaded; renders an empty div; theme effects including wallpaper |
| command_palette | Listeners only (palette-show, focus, settings) - fine |
| screenshot_popup, replay_toast | Listeners only, theme without effects - fine |
| recorder_bar | Listeners only; timer only while recording - fine |

- Fix: Create video_editor, recorder_bar, replay_toast, popup on demand (keep snipper/palette warm if measurements justify); apply wallpaper only when shown; check whether WebView2 sets `document.hidden` on `window.hide()`.

### F23. No CSP and broad capabilities for every window
- Status: CONFIRMED (no exploit found)
- Where: `src-tauri/tauri.conf.json:131` (`"csp": null`), `src-tauri/capabilities/default.json`
- What: All windows get clipboard read/write, `fs:default`, `shell:allow-open`, global-shortcut registration, updater and process. The frontend imports none of fs, shell, clipboard-manager, global-shortcut or autostart JS APIs. `get_settings` also returns the password hash, salt and KLIPY key to every window.
- Fix: Add a strict CSP; split capabilities per window; remove unused permissions; strip hash/salt from the settings DTO.

### F24. No error boundary
- Status: CONFIRMED, fixed on `v2`
- Where: `src/main.tsx` (no `componentDidCatch` anywhere in `src/`)
- What: One render exception (bad item payload, failed lazy chunk) blanks a window until restart; `Suspense fallback={null}`.
- Fix: Boundary per window with Reload; log to a file.

### F25. Release pipeline publishes untested builds with stale notes
- Status: CONFIRMED
- Where: `.github/workflows/release.yml:49-84`
- What: The only workflow. No PR CI, no `cargo test`, no lint, no fixtures. `releaseDraft: false` publishes immediately (and feeds the updater). The release body hard-codes the 1.8.1 highlights, so every later tag repeats them. There are no `test`/`lint` scripts in `package.json`.
- Fix: PR CI (tsc, build, cargo fmt/clippy/test, fixtures); generate notes from CHANGELOG; publish as draft.

### F26. Other README claims that are unsupported or wrong
- Status: CONFIRMED unless noted
- `:29` "under 20%" AI assistance - unverifiable percentage.
- `:34` "no window until you need it" - main is `visible: true` and only hidden with `--minimized`/`--autostart`.
- `:44,101` Win+V "cloud-synced"/"syncs your clipboard to your Microsoft account" - Windows sync is an opt-in setting (verify against Microsoft docs).
- `:52,86` tabs listed without Math; "Videos" is now "Clips".
- `:77,86` "`1`-`7` switch tab" - there are 8 tabs and keys 1-9 work (`App.tsx:1205`).
- `:85` math result goes to the clipboard - omits that it is off by default.
- `:109` "Generated Tauri commands (typed, low overhead)" - IPC is JSON and the TS wrappers in `api.ts` are hand-written.
- `:110-112` "Hundreds of MB" vs "Small tray resident" - no measurement; the app starts 7 webviews.
- `:25` "Release notes include VirusTotal + SHA-256" - only for the NSIS exe, and the VirusTotal link may be an empty page until someone uploads (`release.yml`).
- `:228` "FFmpeg is resolved/bundled" - it is downloaded at runtime, not bundled.
- Screenshots `docs/*.png` date from 2026-08-09, before the 1.8 redesign.

### F27. Inline row edit is lost on scroll
- Status: CONFIRMED by reading
- Where: `ClipboardItemRow.tsx:96-97` with virtualization in `ClipboardList.tsx`
- What: Draft state lives in the row; scrolling far unmounts it. Edit start failures only reach the console.
- Fix: Lift edit state to the list, or pin the editing index in the range extractor.

## Low

- F28 CONFIRMED. Forced-colors is not handled (no `forced-colors` query); switches and selection rely on background colour (SUSPECTED, test Windows contrast themes). `prefers-reduced-motion` (`index.css:346`) covers only the two entry animations, not transitions, spinners or `behavior: "smooth"` (`PickerGrid.tsx:188`, `SettingsView.tsx:584`). Sidebar active tab has no `aria-current`; `Segmented` radiogroup has no arrow keys; SearchBar input has no label. UI-scale 125% at minimum width: test at runtime.
- F29 CONFIRMED. `main.tsx:71` disables the context menu everywhere, including right-click paste in inputs.
- F30 CONFIRMED. Screenshot popup auto-dismisses after 5 s without pausing on hover, and is not focusable by keyboard.
- F31 CONFIRMED. `lib/updates.ts:16-20,40-41` shows developer text to users ("Publish a signed release") and maps any message containing "dev" (for example "device") to "packaged install".
- F32 CONFIRMED. GIF `pageCache` (`GifPanel.tsx:15`) never evicts.
- F33 CONFIRMED. Delete-file confirm uses `/[\/]/` (`App.tsx:831`), which does not split on backslash, so the full path is shown. Use `/[\\/]/`.
- F34 CONFIRMED. Setting a password replaces the settings draft and discards unsaved edits (`SettingsView.tsx:786-790`). Success/error colour of the message is decided by substring match.
- F35 CONFIRMED (grep for `from "pkg"`/`import("pkg")` in src, scripts, figma-harness: 0 hits). Unused npm deps: `@tauri-apps/plugin-autostart`, `plugin-clipboard-manager`, `plugin-fs`, `plugin-global-shortcut`, `plugin-shell` (the Rust plugins are used; the JS packages are not). `@types/react-syntax-highlighter` belongs in devDependencies.
- F36 CONFIRMED (word grep over src, no use outside the defining file). Unused exports: `api.ts` `paletteCopyItem`, `showCommandPalette`, `captureScreen`, `hideMainWindow`, `hideSnipper`, `extractTextFromImage`; `codeDetect.isCodeSnippet`; `theme.applyThemeFromSettings`; `uiPrefs.THUMB_PX`; the `ScreenshotPopup` alias. Dead code: the empty state at `ClipboardList.tsx:71-88` (App renders its own when the list is empty).
- F37 CONFIRMED (sha256 + grep). `logo.png` and `logo-source.png` are byte-identical (214,828 B). No references to `logo.png`, `logo-mark.png`, `app-icon.png`, `public/tauri.svg`, `public/vite.svg`, `src/assets/react.svg`; the two public SVGs ship in `dist`. `icon-2.png` is named only in an error string (`lib.rs:281`) as the icon source. In use: `logo-source.png` (README), `public/icon.png` (TitleBar), `public/favicon.png`. Move brand sources to `branding/`, delete the template files.
- F38 CONFIRMED. `docs/PROGRESS.md` is stale ("Nothing is committed since e932ce1", "5.2 is next"). `scripts/detect-fixtures.mjs` is the only JS test and is wired into nothing.
- F39 CONFIRMED. The status toast (`App.tsx:1457-1485`) mounts its `role="status"` region together with the text, which screen readers may not announce. Keep the region mounted.

---

## figma-harness

Dev-only tool: renders the real `src/` UI in Chromium with a mocked Tauri backend and writes static HTML for Figma import; also `keys.mjs` (keyboard smoke test) and `widths.mjs` (grid widths). Nothing in `src/`, `package.json`, Vite config or CI depends on it (only `docs/PROGRESS.md` mentions it). 11 files tracked; about 70 MB on disk is ignored output/media. It needs Playwright, which is not a project dependency, and needs locally recreated media on a fresh clone. Its `mock.ts` must be kept in step with IPC by hand. Recommendation: keep the two checks as a real test folder with Playwright in devDependencies, or move the capture part out of the repo. Note: `index.css` uses `@import "tailwindcss"` with automatic source detection, so harness and docs files may be scanned for classes (SUSPECTED, compare CSS size with `@source not`).

## Startup and bundle (from the existing `dist/`)

| Chunk | Size | Note |
|---|---|---|
| `data-*.js` (emojibase) | 775 kB | Lazy, loaded on first emoji use. Not a startup cost. Ship a trimmed build-time subset (hexcode, label, tags, group, skins). |
| `App-*.js` | 374 kB | Includes PrismLight + 12 languages and SnipOverlay (static imports). Lazy-load `CodePreview`, Settings, MediaViewer and the overlay. |
| `index-*.js` | 221 kB | React and shared code, parsed by all 7 webviews. |
| CSS | 56 kB | |

`react-syntax-highlighter` is already PrismLight, which is reasonable. List rows are not memoized (`ClipboardList.tsx` passes new callbacks each render), but `detectLanguage` is cached; JSON parsing in `SmartTextPreview` is repeated. Low priority until profiled. `CodePreview` adds one MutationObserver per visible code row.

## Split seams

`App.tsx` (1575 lines):
- `useLibrary` (items, refresh, counts, paging, pending delete) - fixes F4, F9, F10, F14 in one place.
- `useAppEvents` (listeners, 325-497).
- `useLibraryKeyboard` (1070-1233).
- `useItemActions` (copy, pin, delete, transforms).
- `VaultLockOverlay` (1519-1567) and `StatusToast` (1457-1485).

`SettingsView.tsx` (2541 lines):
- `useSettingsDraft` (load, dirty, save, error).
- `useHotkeyCapture` (94-181, 630-713).
- One file per `SettingsSection` under `components/settings/` (appearance, layout, tabs, ignore list, hotkeys, popup, replay, extras, backup, vault password, storage, updates).

## Checked and fine

- No `dangerouslySetInnerHTML`, `innerHTML`, `eval` or `new Function` in `src/`; clipboard content is rendered as text.
- Opening links is limited to http/https/www on both sides (`lib/urls.ts`, `normalize_open_url`).
- No `createObjectURL` use, so no object URL leaks.
- Event listeners and timers reviewed in the palette, popup, recorder, toast, drag/placement hooks and `useAppStatus` are cleaned up, including the late-`listen()` case.
- `refresh`, palette search and GIF load use sequence guards against out-of-order results.
- Video elements are released on unmount; rAF runs only while playing; thumbnails are an LRU of 300 with capture concurrency 2.
- Switch uses `role="switch"`; sidebar buttons keep names when collapsed; StatusPill popover handles focus and Escape; viewer chrome only suppresses mouse focus.
- Math auto-eval and translation are off by default, and the Settings copy discloses MyMemory and KLIPY.
- Clearing history is two-step in both main window and palette.
