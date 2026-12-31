# Changelog

All notable changes to SnipClip are documented here.

## [2.0.0] — not released yet

A new look, much safer storage, and far less memory used in the background.

### Before you update

- **There is no way back for new pictures.** SnipClip 1.8.1 can't open pictures saved by 2.0. Export a backup first if you may want to go back.
- **If you use a vault password:** in 1.8.1 it did not really protect the library on disk. SnipClip 2.0 tells you when that is the case. Set the password again to encrypt the library.
- The default instant replay shortcut is now `Ctrl+Shift+F10`, because the NVIDIA overlay uses `Alt+F10`. If you had replay on, you keep your shortcut.

### New

- **Four library views:** Split, Wall, Timeline and Cards (the old list).
- **New logo, themes and clipboard popup.** Graphite is the new default theme; your saved theme and accent stay.
- **Keep up to 100,000 clips.** The limit is in Settings > Storage & cleanup, which also shows how much space the library takes. New libraries keep 1,000.
- **Linux, from source:** clipboard history and screenshots. Recording, replay, OCR and direct paste are Windows only. Not tested on a real Linux desktop yet.
- **An open licence:** SnipClip is now released under the MIT licence. The licences of the packages inside it are installed with it.

### Privacy and safety

- The password now encrypts the whole library file, also while SnipClip runs. Recordings are separate files and are not encrypted.
- Copies that password managers mark as private are not saved.
- Hiding part of a screenshot also replaces the original in Pictures.
- Deleted clips are wiped from the library file.
- SnipClip asks before it downloads FFmpeg and checks the file before using it.
- Each window may only do what it needs, and pages can't load outside content.

### Fixes

- Day and month names in the library are in English like the rest of the app, also when Windows uses another language.
- **Backup and restore work.** Exporting failed every time before. A backup is checked before it replaces anything, and a damaged library is set aside instead of crashing SnipClip.
- **Recordings are not lost** when SnipClip quits, crashes or the encoder hangs.
- **Instant replay** survives sleep and changes of resolution, restarts itself when the recorder hangs, and pauses when the disk is almost full.
- **Recorded sound** follows you when you switch sound device.
- **One shortcut taken by another app** no longer blocks saving the other settings.
- Long text without spaces no longer freezes the window, and slow work no longer freezes the others.
- Search in the library ignores case in every language and no longer matches inside picture data.
- The popup, menus and dialogs work with the keyboard, and small text is easier to read.
- A window that breaks shows an error screen with a Reload button instead of staying blank.

### Speed

- Windows you are not using are unloaded, which frees most of the memory SnipClip held in the tray.
- The library opens with your clips in it instead of an empty window.

### Known limits

- HDR screens are not tested, and instant replay does not correct HDR colours.
- AMD and Intel video encoders are not tested.

## [1.8.1] — 2026-12-03

Bug-fix and hardening release.

### Fixes

- Day and month names in the library are in English like the rest of the app, also when Windows uses another language.
- **Crash fixed:** the "strip indent" transform could close SnipClip when lines were indented with a mix of tabs and non-breaking spaces.
- **Safer themes:** theme import and export now go through the Windows Save / Open dialogs, with a 5 MB limit. Theme ids are validated, so a theme can no longer write files outside SnipClip's theme folder. `themes.json` is saved safely, and going past 40 themes shows a message instead of silently deleting your oldest theme.
- **Pastes are no longer lost:** if SnipClip can't switch back to the app you came from, the clip stays on your clipboard and SnipClip tells you to press Ctrl+V.
- **Typing a clip out** no longer doubles Windows line breaks. Text over 8,000 characters is pasted instead of being cut off.
- **Filling forms with several clips** waits for each app to take the clip, so a slow app no longer gets the wrong one.
- **Long instant-replay sessions:** replay restarts its recorder every 6 hours so clips stay valid when the PC runs for days, and a clip can span a restart.
- **Replay without GPU capture** now records only the display you chose, not the whole desktop.
- **Smarter content labels:** Markdown checklists, headings and lists are labelled Markdown, not SQL or another guessed language. Only a text that is nothing but a link is treated as a link.
- **Lighter library:** very long texts load only their first 8 KB in the list. Copy and paste still use the full text. Locking the vault on exit uses about half the memory, and existing vaults still open.
- **Snipping** uses your real primary monitor and rejects impossible region sizes.
- **GIFs:** two different GIFs can no longer share a cache file and paste the wrong one.
- The snip overlay's auto-close and the "Clip saved" notice no longer cancel or hide each other by mistake.

## [1.8.0] — 2026-11-24

### Instant replay (new)

- **Clip the last moments, Medal-style:** turn on Settings → Instant replay and SnipClip quietly records your screen in the background. Press the replay hotkey to save the last N seconds (5 s – 10 min) as an mp4 in `Videos\SnipClip` and your library.
- Captures with Desktop Duplication and encodes on the GPU when available (NVIDIA NVENC, AMD AMF, Intel Quick Sync), falling back to x264. Desktop audio is recorded in sync.
- Choose the length, 30/60 fps, quality, resolution, display and audio.
- **Save feedback that doesn't interrupt games:** a small "Clip saved" corner notice that never takes focus and never appears in your clips, plus a short chime. Both can be turned off.
- A title-bar status pill shows "Preparing replay…", "Replay buffering · 23s" and "Replay ready · 60s" (only once the full length is buffered). Click it to save a clip now.

### Watch and browse clips

- **Media viewer:** double-click or Space plays clips inside SnipClip with your own controls: scrub bar, speed, loop, frame step (`,` `.`), volume and fullscreen (F). Images get wheel zoom, pan and double-click for 100% / fit. ← / → step through items.
- **Clips tab** (formerly Videos): thumbnails show a real frame of each clip, a length badge and a muted preview on hover.
- **Responsive grids:** Images, Screenshots and Clips use the full window width with as many columns as fit. Screenshots are shown whole, not cropped.
- **Remove vs delete:** Del removes an item from the library and keeps the file. Shift+Del, or "Delete file" in the viewer, moves the clip to the Recycle Bin after a confirmation.

### Easier everyday use

- **One keyboard rule everywhere:** Enter pastes into the app you came from, but only if that app is still there; otherwise it copies and tells you. Ctrl+Enter copies, Ctrl+F searches, Ctrl+P pins, and ← / → move through grids. The hints show what Enter will actually do ("Enter paste into Notepad").
- Typing in search and pressing Enter now uses the top result.
- **Clearer status:** recording (red, with a live timer), recording paused and clipboard paused (amber) show in the title bar, with Resume, Pause and Stop one click away.
- Clipboard cards put the content first, with type · time · source app · size underneath.
- Record and "Clip last N s" buttons sit next to search, and each tab has a helpful empty state.
- Visible focus rings and larger buttons for keyboard and mouse users.

### Fixes

- Day and month names in the library are in English like the rest of the app, also when Windows uses another language.
- The sidebar now shows counts for Images, Screenshots, Clips and Links.
- **Global hotkeys:** one hotkey taken by another app no longer disables all of them, because your previous hotkeys are kept. Conflicts between SnipClip's own shortcuts are caught before saving and name both actions. Combinations Windows relies on (Ctrl+C, Alt+F4, …) are blocked. There's a warning about NVIDIA's Alt+F10 / Alt+Z.
- Search in the popup works again; it returned nothing since full-text search was added. Terms like `example.com` no longer error.
- The recorder bar's Pause works, and the bar stays on screen at monitor edges and at high display scaling.
- Recordings and clips now go to `Videos\SnipClip`. Older files keep working.
- Faster library: the vault is smaller and lists faster (a 280 MB test vault shrank to 127 MB).
- Long recordings can no longer stall, starting a recording no longer freezes the window, a copy made while another app held the clipboard is no longer lost, and the OCR model download recovers from interruptions.
- Desktop audio no longer drifts ahead of the video after quiet stretches, and GIF recording no longer holds every frame in memory.

## [1.7.0] — 2026-10-03

### Paste engine

- **Direct auto-paste:** **Off by default** (Settings → Clipboard extras). When enabled, Enter in the floating clipboard popup (or compact dock) hides SnipClip, restores the previous app, and synthesizes Ctrl+V. **Shift+Enter** types Unicode keystrokes for fields that block paste. **Ctrl+Enter** copies without pasting.
- Tracks the last non-SnipClip foreground window so paste works from the vault too.
- **Transform on paste:** 21 transforms (format/minify JSON, base64, URL encode/decode, case conversions, slug, dedupe/sort lines, strip HTML, unindent) applied on the way out. `Tab` cycles, the bar leads with content-aware hits, and the result previews before you commit.
- **Multi-clip paste:** `Ctrl+Space` picks several clips. Enter merges them into one paste; **Shift+Enter** walks form fields, tapping `Tab` between each.
- **Alt+1…9** fires the Nth clip straight into the app you came from.
- **Frecency ranking:** clips you actually paste climb search results (`use_count` + `last_used_at`, bounded so one clip can't pin itself to the top forever).

### Clipboard popup (Alt+C) — emoji, GIFs, kaomoji, symbols

- **Win+V-style tabs:** Clipboard, Emoji, GIFs, Kaomoji and Symbols, each with search, category shortcuts and a "Recently used" row. `Ctrl+Tab` switches tabs; arrow keys move through the grids.
- **Emoji:** full catalogue (emojibase, up to Emoji 15 so nothing renders as a box on Windows) with keyword search ("lol" finds 😂) and a remembered skin tone.
- **GIFs via KLIPY:** trending, search, quick-search chips and infinite scroll. Enter pastes the GIF as a real `.gif` file (Discord, Slack and Teams upload it), Shift+Enter copies the link, Ctrl+Enter copies only. Needs a free KLIPY key in Settings → Clipboard popup, or one baked in at build time via the `KLIPY_API_KEY` environment variable. "Powered by KLIPY" is shown in the tab.
- **Inserting:** with Direct paste on, Enter pastes emoji / kaomoji / symbols into the previous app and leaves them on your clipboard; Shift+Enter types them out without touching the clipboard; Ctrl+Enter only copies.
- **Draggable:** drag the popup by its header; the spot is remembered per position setting. Double-click the header to snap back.
- **No more duplicate rows** when pasting or copying an older clip — SnipClip ignores its own clipboard writes.
- Category rows scroll sideways with the mouse wheel and no longer show a thick scrollbar.

### Platforms

- **Linux builds paused:** releases are Windows-only for now. The release workflow no longer builds AppImage / `.deb`, and the README says so. Cross-platform code paths stay in the source for later.

### Cleanup

- Removed four unused Rust functions (old hotkey bootstrap, `is_recording`, a region-capture wrapper, an unused password check); the Wayland-only PNG helper is now only compiled where it's used. `cargo build` is warning-free for SnipClip's own code.

### Theme

- **Saved theme loads at launch:** the vault no longer sits on default dark/cyan until Settings is opened. The last theme paints instantly from a local cache, startup settings reads retry until the backend is ready, and the window background matches the theme (no grey flash).
- **Every window follows the theme:** the clipboard popup, snipper, recorder bar, screenshot popup and video editor update live on save (`settings-changed`), and the popup, recorder bar and screenshot popup drop their hard-coded dark colors.
- **Vault unlock** reloads the real theme instead of keeping the locked placeholder's defaults.
- **Accent and Dark/Light work with Custom theme on:** accent swatches update the custom accent; switching mode rebases custom surfaces onto the new mode and keeps the accent.
- **Unsaved previews don't stick:** leaving Settings without saving restores the saved theme, Back asks before discarding changes, and toggling a library tab saves only the tab change.

### Customization

- **Theme gallery:** SnipClip Dark/Light, OLED Black, Nord, Dracula, Catppuccin Mocha, Rosé Pine, Windows Light and Solarized Light, with live mini previews.
- **Any accent color:** nine presets plus a custom color picker; text on the accent picks black or white automatically for contrast.
- **System theme:** follows Windows light/dark live, including the window background.
- **Mica / Acrylic window material** (Windows 11; Acrylic on Windows 10 1809+) behind translucent panels. Falls back to solid on older builds.
- **Layout & text:** UI and code fonts (presets or any installed font), density (compact / comfortable / spacious), corner roundness, border strength, sidebar left/right, icon-only sidebar, and a thumbnail grid for the Images / Screenshots tabs.
- **Clipboard popup options:** open bottom-right, bottom-center, centered or next to the mouse (on the monitor under the cursor), plus width, number of clips and image previews on/off.
- **Per-tab icons and colors** for the library sidebar.

### Vault UI

- **Day groups and relative times:** Pinned / Today / Yesterday / weekday headers, and "5m ago"-style timestamps.
- **Richer rows:** multi-line text previews, the app a clip came from, character counts, image dimensions and sharp thumbnails (new `item_thumbnail` backend command; the stored 64 px preview was being stretched).
- **Flatter cards:** accent bar for the selected row instead of a full fill, and code blocks without the nested header box.
- **Keyboard-friendly:** row actions stay visible on the selected row; single click selects, double-click or **Space** previews images and opens recordings.
- **Settings:** section rail with live highlighting, toggle switches, an "Unsaved changes" indicator, **Ctrl+S** to save, and confirmations for Defaults (vault password is kept).
- **Toasts:** success / error icons, and **Undo** after deleting a clip (the delete waits 5 seconds).
- **Clear history** moved from the sidebar to Settings → Storage with a click-again confirmation; the popup's "Clear all" also asks twice.

### Fixes

- Day and month names in the library are in English like the rest of the app, also when Windows uses another language.
- OCR "Copy text" button never appeared on image rows.
- Uneven gaps between vault rows (double-counted spacing and a measurement reset on every refresh).
- Popup image cards were blurry.
- Hotkeys showed Mac symbols (⌃⇧V) on Windows — now `Ctrl+Shift+V`.
- "Reset colors to preset" no longer wipes glass, translucency and the wallpaper.
- Edited screenshots keep their stored size up to date.

## [1.6.1] — 2026-09-14

### Cleanup

- Tidied hotkey registration (optional clipboard-popup binding, clearer conflict toasts) and a small hotkey label helper.

## [1.6.0] — 2026-09-14

### Clipboard popup

- **Win+V-style floating history:** `Ctrl+Shift+D` and `Alt+C` open a bottom-right panel over any app — search, pin, clear all, click to paste.
- Title-bar compact dock stays a slim vault layout; the hotkey now opens the floating popup instead.

### Fixes

- Day and month names in the library are in English like the rest of the app, also when Windows uses another language.
- **Snip after record:** a late `closeSnipper` no longer parks a brand-new snip overlay.
- **Hotkeys:** a bad/taken dock shortcut no longer wipes snip and clipboard bindings.

## [1.5.5] — 2026-09-13

### Vault

- **Compact dock:** slim Win+V-style vault from the title bar or **`Ctrl+Shift+D`** — pins first, last ten clips, always-on-top.
- **Opt-in math:** off by default; raw equation stays on the clipboard, vault shows a copyable `= result` badge.
- **Max history:** 50–1000 in Settings; shrinking the cap prunes unpinned items right away (pins stay).
- **UI scale:** 90–125% for denser or roomier chrome.
- **Search:** pinned clips float to the top of FTS / palette results.

### Capture

- **Blackout redact** on snips (`R`) beside blur (`B`) — solid cover for secrets before you share.
- **Second recording no longer opens mid-session:** recorder bar remounts clean after Stop so you get Start / `00:00` again.

### Docs / trust

- README points reviewers at `/releases/latest`, MSI/portable first when SmartScreen nags, and an honest AI tooling note.

## [1.5.4] — 2026-09-06

### Capture

- **Snip during/after record no longer sticks on REC:** clear frozen overlay state after handing off to the recorder bar, remount on each snip-ready, and allow Esc while the REC preview is up.

## [1.5.3] — 2026-09-06

### Vault + library

- **Vault password crash fix:** correct AES-GCM nonce size, safer encrypt path, and salt in the `.enc` header so lock/unlock no longer panics.
- **Sidebar tabs apply correctly:** Settings order drives the library; hotkeys no longer re-register on every tab save.
- **Clear history:** refreshes category counts and shows a floating toast (including when pinned items are kept).

### Auto-translate

- **Opt-in MyMemory translate** (off by default) with target language in Settings.
- **Translated items** show the translation plus a way to copy original or translation.
- **Themed dropdowns** via portal so Settings menus are not clipped by scroll containers.

## [1.5.2] — 2026-09-05

### Installer

- **NSIS preinstall/uninstall:** force-close running `snipclip.exe` before overwrite so tray-locked updates no longer fail with “Error opening file for writing”.

## [1.5.1] — 2026-09-05

### Recording

- **Hide ffmpeg console** on Windows during record/edit so the encoder window no longer flashes and can't be closed by accident.
- **Clearer encoder errors:** broken-pipe / os error 109 maps to a short “use Stop in SnipClip” message instead of the raw OS string.

## [1.5.0] — 2026-09-05

### Vault + library polish

- **Native Windows OCR:** `extract_text_from_image` command runs Windows Media OCR on any image path via `BitmapDecoder` + `OcrEngine` (no `win_ocr` crate, no bundled models).
- **Math auto-solve:** Copy arithmetic and `meval` evaluates it, inserts a `math` item, and swaps the clipboard to the answer.
- **Videos tab:** New library tab for `video`/`gif` items; backend `sidebar_tabs` setting + `normalize_sidebar_tabs` for order/visibility.
- **Customizable sidebar:** Reorder or hide library tabs in Settings → Appearance.
- **Per-category counts:** `category_counts` command powers count badges next to each sidebar tab.
- **Keyboard shortcuts:** `1`-`7` switch library tabs inside the vault.
- **Password-protected vault:** AES-256-GCM file-level encryption with Argon2id key derivation; lock/unlock commands; password prompt on launch when `snipclip.db.enc` exists.
- **Vault backup:** `export_vault` / `import_vault` commands; restore applies on next launch.
- **Hotkey conflict toast:** `hotkey-conflict` event surfaces a toast when a shortcut is taken by another app.
- **Code detection:** `detectLanguage` no longer mis-labels compiler output as SQL.

## [1.4.0] — 2026-09-04

### Capture studio

- **CF_HDROP clipboard:** Save & Copy / vault copy of recordings puts a real Windows file-list on the clipboard so Discord, Slack, and Explorer paste the `.mp4`/`.gif`, not a path string.
- **In-app video editor:** Trim, crop, mute, MP4↔GIF after recording (`process_video_clip`); stream-copy for simple cuts.
- **Multi-monitor overlays:** One snip/record overlay per display via `available_monitors()` + virtual-desktop origin normalization.
- **Shift+snip OCR:** Hold Shift while releasing a snip to run Windows Media OCR and copy text (toast with line count).
- **FTS5 search:** `items_fts` powers `Alt+C` palette queries.
- **README:** Technical architecture + Mermaid diagram for reviewers.

## [1.3.0] — 2026-09-02

### Speed

- **Clipboard:** Windows sequence-number polling — skip clipboard reads when nothing changed; single open for text + image instead of two separate reads.
- **Snips:** GDI region capture on Windows (same fast path as recording) with xcap fallback for edge cases.
- **OCR:** Prewarm models at startup; run recognition on a background thread so the UI stays responsive.

### Polish

- README overhaul: try-it guide, shortcut table, and technical deep-dive for reviewers.
- Friendlier empty vault state with shortcut hints.

## [1.2.1] — 2026-08-31

- Fix transparent logo and app icon borders (no square frame in title bar or Explorer).

## [1.2.0] — 2026-08-31

- Region screen recording (MP4/GIF) with optional Windows desktop audio.
- Command palette (`Alt+C`) for fast clipboard search.
- GDI capture for recording; FFmpeg prewarm; recording performance fixes.
- New logo and branding assets.

## [1.1.3] — 2026-08-29

- Open links from vault; inline snippet edits; database and README polish.

## [1.1.2] — 2026-08-22

- Theme packs; multi-monitor snips; capture and editor fixes.

## [1.1.0] — 2026-08-22

- Pause monitoring, app ignore list, auto-updater, OCR, custom themes.

## [1.0.0] — 2026-08-22

- First public release: clipboard vault, snips, annotations, autostart, signed updates.

[1.4.0]: https://github.com/Ander507/SnipClip/compare/v1.3.0...v1.4.0
[1.3.0]: https://github.com/Ander507/SnipClip/compare/v1.2.1...v1.3.0
[1.2.1]: https://github.com/Ander507/SnipClip/compare/v1.2.0...v1.2.1
[1.2.0]: https://github.com/Ander507/SnipClip/compare/v1.1.3...v1.2.0
[1.1.3]: https://github.com/Ander507/SnipClip/compare/v1.1.2...v1.1.3
[1.1.2]: https://github.com/Ander507/SnipClip/compare/v1.1.1...v1.1.2
[1.1.0]: https://github.com/Ander507/SnipClip/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/Ander507/SnipClip/releases/tag/v1.0.0
