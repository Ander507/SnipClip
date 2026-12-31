# SnipClip

A tray app for clipboard history, screenshots, screen recording, OCR, and in-app video trim. Private, local, and fast.

> **Win+V is shit.** Windows 11 ships a clipboard history called `Win+V`. It caps at ~25 items, syncs to your Microsoft account, and shows only plain text and images. No search, no categories, no OCR, no screenshots, no recording, no editor, no command palette. SnipClip is the answer: a full capture studio that stays local, with none of that.

<p align="center">
  <img src="docs/brand/icon.svg" alt="SnipClip logo" width="160" />
</p>

<p align="center">
  <img src="docs/library.png" alt="The SnipClip library in Wall view: copied text, links, code, images and screenshots as tiles" width="900" />
</p>

<p align="center">
  <a href="https://github.com/Ander507/SnipClip/releases/latest"><img src="https://img.shields.io/github/v/release/Ander507/SnipClip?label=Download%20latest&style=for-the-badge" alt="Download latest release" /></a>
</p>

<p align="center">
  <strong><a href="https://github.com/Ander507/SnipClip/releases/latest">Try the latest release</a></strong> (always <code>/releases/latest</code> — not an old v1 tag)<br/>
  Windows: prefer <strong>MSI</strong> or <strong>portable zip</strong> if SmartScreen nags · NSIS <code>.exe</code> also available<br/>
  Released for Windows. Linux support is new in V2 and has no released build yet
</p>

> **Reviewers:** grab [Releases → Latest](https://github.com/Ander507/SnipClip/releases/latest). Use the **`.msi`** or **portable `.zip`** if Defender/SmartScreen blocks the NSIS setup. Release notes include VirusTotal + SHA-256.

## AI / tooling disclosure

AI coding assistants (Cursor) helped with under **20%** of the work — mostly boilerplate, refactors, and docs. The rest is human-written and reviewed: clipboard monitor, capture pipeline, vault encryption, OCR wiring, and UI decisions. Treat the runnable builds + source as the source of truth, not commit co-author lines.

## Try it in 60 seconds

1. [Download the latest release](https://github.com/Ander507/SnipClip/releases/latest) (MSI, portable zip, or NSIS).
2. SnipClip sits in the system tray - no window until you need it.
3. Copy something (all shortcuts below are the defaults and can be changed in Settings). Press **`Ctrl+Shift+V`** for the full vault, or **`Ctrl+Shift+D`** / **`Alt+C`** for a Win+V-style clipboard popup.
4. Press **`Alt+C`** (or **`Ctrl+Shift+D`**) anywhere to pick a recent clip and paste.
5. Press **`Ctrl+Shift+S`** to snip (hold **Shift** on release for OCR). In the editor: **`B`** = blur, **`R`** = blackout redact.
6. Press **`Ctrl+Shift+R`** to record, then trim in the video editor.

All shortcuts are configurable in Settings. If one is already taken by Windows, SnipClip toasts instead of failing silently.

## Why SnipClip? (vs. Windows 11 Win+V)

Windows 11 ships a clipboard history (`Win+V`). It's a 25-item, cloud-synced, plain-text-and-images-only tray. SnipClip is what Win+V should have been: a full capture studio that stays local.

| Windows 11 `Win+V` | SnipClip |
|---|---|
| ~25 item cap, then it forgets | Local SQLite vault with a **max-history** cap you control; **pins never auto-trim** |
| Cloud sync (Microsoft account) | **Local only** - your data stays on your machine |
| Plain text + images | Text, links, code, math, images, screenshots, recordings |
| No search | **FTS5 search** + `Alt+C` quick-paste palette |
| No categories | All, Text, Images, Screenshots, Videos, Links, Pinned - **reorder/hide** in Settings |
| No pinning beyond the cap | **Pin anything**, forever — compact dock shows pins + last 10 |
| No OCR | **Copy text from any image** (native Windows Media OCR, no bundled models) |
| Full-screen snips only | **Multi-monitor** region capture + draw, blur, **blackout redact**, arrows, callouts |
| No recording | Region **MP4/GIF** + in-app trim/crop/mute + optional WASAPI desktop audio |
| No editor | **In-app video editor** - trim, crop, mute, MP4↔GIF |
| One theme | **Custom theme packs** + glassmorphic surfaces + **UI scale** |
| Slow to open | **Tray-first**, instant hotkeys, signed auto-updates |
| No ignore list | **Skip copies** from WhisperFlow, 1Password, Edge, etc. |
| No auto-clear | **Schedule purge** of unpinned history (never / reboot / daily / weekly) |
| No command palette | **`Alt+C`** / **`Ctrl+Shift+D`** floating Win+V-style clipboard |
| No math | **Opt-in** math badges (clipboard stays raw by default) |
| No encryption | **Password-protected vault** (ChaCha20-Poly1305 at rest, Argon2id key) |

Everything in SnipClip runs locally in Rust: no cloud, no account, no telemetry. Win+V syncs your clipboard to Microsoft. SnipClip keeps yours on your machine.

## Keyboard shortcuts

| Action | Shortcut |
|---|---|
| Clipboard popup (Win+V) | `Ctrl+Shift+D` or `Alt+C` |
| Open vault | `Ctrl+Shift+V` |
| Snip region | `Ctrl+Shift+S` |
| Record region | `Ctrl+Shift+R` |
| Save instant replay (when it is on) | `Ctrl+Shift+F10` |

Inside the vault: `↑↓` navigate, `Enter` copy, `P` pin, `Delete` remove, `1`-`7` switch tab  
In snip editor: `B` blur · `R` blackout redact · `Ctrl+Z` undo. Use blackout for passwords: a blur can sometimes be undone. Hiding something also replaces the original saved in Pictures.

## Features

- **Clipboard vault + Win+V popup**: searchable history for text, links, code, math, images, and recordings in local SQLite. **`Ctrl+Shift+D`** or **`Alt+C`** opens a floating clipboard panel over any app — pin, clear all, click to paste.
- **Instant replay**: keeps the last part of your screen ready, so you can save what just happened. Off by default.
- **Multi-monitor capture + annotation**: one overlay per display; physical coordinates handle negative desktop origins, so a secondary screen with a negative position still crops correctly. Draw, highlight, blur, arrows, callouts. The overlay hides and parks off-screen before capture, then waits ~150 ms so DWM flushes the compositor. No translucent UI baked into the shot.
- **Screen recording + in-app trim**: region MP4/GIF with optional Windows desktop audio, then in-app trim/crop/mute/export. Simple MP4 trims use stream-copy for near-instant cuts.
- **OCR + math auto-solve**: copy text from any image using the built-in Windows Media OCR engine (no bundled model, so the binary stays small). Copy arithmetic and SnipClip evaluates it, and saves the line with its answer (off by default; it never changes your clipboard). `2×3÷4` becomes `6`.
- **Four library views**: Split (a list with a full preview beside it), Wall (everything as tiles), Timeline (grouped by when and where you copied, with a strip for saving any length of instant replay) and Cards (the V1 list). Switch at the top of the library. Arrow keys, `Enter`, `P` and `Delete` work in all of them.
- **Customizable sidebar + keyboard shortcuts**: reorder or hide library tabs (All, Text, Images, Screenshots, Videos, Links, Pinned) in Settings. `1`-`7` switch tabs, `↑↓` move, `Enter` copy, `P` pin, `Delete` remove.
- **Password-protected vault + backup**: set a password and your clips, screenshots and settings stay encrypted on disk, even while SnipClip runs. Recordings are separate video files and are not encrypted. Lose the password and it's gone; there is no recovery. Export the vault to a file, or restore one (applies on next launch).
- **Tray-first**: global shortcuts, launch at login, signed updates, custom themes.

<p align="center">
  <img src="docs/popup.png" alt="The clipboard popup with pinned and recent clips, each with a number to paste it" width="28%" />
  <img src="docs/settings.png" alt="SnipClip settings: eleven themes, accent colours and window material" width="66%" />
</p>

## Technical architecture

SnipClip is not a thin React wrapper. The UI is a small WebView; the heavy lifting (capture, clipboard, encoding, OCR, storage) runs in Rust. The React frontend just paints and invokes commands.

I picked Tauri 2 and Rust over Electron because Electron drags a full Chromium and a Node runtime into every app, and a clipboard manager built on it ends up eating hundreds of MB of RAM. Tauri uses the OS WebView (WebView2 on Windows, WebKit on macOS and Linux) and does the native work in-process Rust, so the tray stays small and the capture threads are short-lived. The tradeoff is platform work: GDI, WASAPI, and the Windows Media OCR API are Windows-only. That's where the users are, and the Rust side already handles the vault and the UI cross-platform.

I went with local SQLite and no cloud. Win+V syncs your clipboard to your Microsoft account. SnipClip keeps yours in a local WAL SQLite database under your OS app-data directory, with FTS5 for search. No cloud, no account, no telemetry. SnipClip only goes online for things you can see: checking for updates, downloading FFmpeg when it is missing, auto-translation (off by default) and searching for GIFs.

### Why Tauri + Rust (not Electron)

| | Electron | SnipClip (Tauri 2) |
|---|---|---|
| Runtime | Full Chromium + Node | OS WebView2 / WebKit |
| Native work | Node addons / child processes | In-process Rust |
| IPC | JSON over bridges | Generated Tauri commands (typed, low overhead) |
| Typical footprint | Hundreds of MB RAM | Small tray resident + short-lived capture threads |

System work (GDI blit, WASAPI, FFmpeg stdin, SQLite) never crosses a Node process boundary.

### Architecture diagram

```mermaid
flowchart LR
  subgraph UI["React UI (WebView)"]
    Vault["Vault / Settings"]
    Palette["Alt+C palette"]
    SnipUI["Snip / Record overlays"]
    Editor["Video editor"]
  end

  subgraph IPC["Tauri IPC"]
    Cmds["invoke / events"]
  end

  subgraph Native["Rust native engine"]
    Clip["Clipboard monitor<br/>GetClipboardSequenceNumber"]
    Cap["Region capturer<br/>GDI BitBlt + DIB"]
    Rec["Recording loop<br/>frame pacing"]
    DB["SQLite + FTS5"]
    OCR["OCR prewarm + spawn_blocking"]
  end

  subgraph OS["OS / tools"]
    Desk["Desktop / DWM"]
    FF["FFmpeg rawvideo pipe"]
    WASAPI["WASAPI loopback"]
  end

  Vault --> Cmds
  Palette --> Cmds
  SnipUI --> Cmds
  Editor --> Cmds
  Cmds --> Clip
  Cmds --> Cap
  Cmds --> Rec
  Cmds --> DB
  Cmds --> OCR
  Cap --> Desk
  Rec --> Cap
  Rec --> FF
  Rec --> WASAPI
  Clip --> DB
  Palette --> DB
```

### Desktop capture (Windows)

SnipClip does not grab the entire monitor and crop. On Windows, `RegionCapturer` allocates a region-sized top-down BGRA DIB and blits only that rectangle with GDI `BitBlt` + `CAPTUREBLT` (layered windows / menus). The same path feeds snips and the recording encoder.

Before a still capture, overlays are hidden and parked off-screen, then the pipeline waits ~150 ms so the Desktop Window Manager flushes the compositor buffer. That stops the translucent snip UI from baking into the shot.

`available_monitors()` drives one overlay window per display, positioned at each monitor's physical origin. Selection math uses `outerPosition` / scale factor (and the emitted desktop origin) so secondary screens with negative coordinates still crop correctly. Capture stitches or GDI-blits in absolute desktop space.

### Recording pipeline

Recording sends uncompressed frames to FFmpeg over stdin, wrapped in Matroska so that each frame carries its own time. The video therefore stays in step with real time when the screen is still or the encoder is busy.

How it avoids losing a recording:

- The queue between capture and encoder holds two frames, so memory can't grow without limit.
- An encoder that takes no frame for 15 seconds is ended, and what was recorded so far is kept.
- Unfinished recordings are recovered at the next start.
- Stop path drops stdin (EOF), waits for FFmpeg to finalize the container, then verifies a non-empty file.
- Optional WASAPI loopback audio is muxed in a second FFmpeg pass (`-c:v copy` + AAC).

Post-record, the in-app editor runs trim/crop/mute/GIF via `process_video_clip`. Simple MP4 trims use `-c copy` (or `-c:v copy -an`) for near-instant cuts.

### SQLite vault + FTS5

History lives in a local WAL SQLite database under the OS app-data directory.

- Row indexes on `created_at`, `is_pinned`, and `content_type` for vault browsing.
- `items_fts` (FTS5) indexes text/link bodies (and recording previews) for the `Alt+C` palette. Prefix queries (`term*`) with a LIKE fallback for punctuation-only input.
- List queries omit heavy image blobs; previews carry small thumbnails.
- Insert path trims unpinned history and keeps the FTS table in sync.

### Responsiveness

- Virtualized vault list for long histories.
- Snipper webviews stay warm and hidden so the first hotkey is instant.
- OCR models prewarm on a background thread; recognition runs in `spawn_blocking`.
- Hotkey registration and auto-clear do not tear down the tray if they fail.

## Downloads & releases

Published by [`.github/workflows/release.yml`](./.github/workflows/release.yml) on version tags (`v*`). Every test has to pass first, and the result is a draft until it is published by hand:

| Platform | Artifacts |
|---|---|
| **Windows** | **`.msi` (WiX)** · **portable `.zip`** · NSIS `.exe` · updater `latest.json` |
| **Linux** | No released build yet. V2 can be built from source |
| **macOS** | Not supported yet |

If Windows Defender / SmartScreen nags on the NSIS `.exe`, use the **`.msi`** or unzip the **portable** build instead. Installers are unsigned community builds (no UPX / packers). See the latest [GitHub Release](https://github.com/Ander507/SnipClip/releases/latest) for VirusTotal + SHA-256.

Windows needs WebView2 (already present on most Windows 10/11 PCs). Auto-updates use `latest.json` from the GitHub release (installer builds).

## Run it locally

Requirements:

- [Node.js 20+](https://nodejs.org/)
- Stable [Rust](https://rustup.rs/)
- [Tauri 2 prerequisites](https://v2.tauri.app/start/prerequisites/) for Windows

```bash
git clone https://github.com/Ander507/SnipClip.git && cd SnipClip
npm install
npm run tauri dev
```

Production build: `npm run tauri build`

No environment variables or external database. Recording uses FFmpeg: SnipClip uses the one on your PC, or offers to download a fixed version and checks its SHA-256 before using it. The vault lives in your OS app-data directory.

**Platform notes:** Everything works on Windows. On Linux, V2 has clipboard history and screenshots; recording, instant replay, OCR and direct paste are Windows only and hidden there. On desktops without global shortcuts, bind `snipclip --popup` and `snipclip --snip` in the system settings.

See [CHANGELOG.md](./CHANGELOG.md) for version history.

## Credits

Built with [Tauri](https://tauri.app/), [React](https://react.dev/), [Tailwind CSS](https://tailwindcss.com/), [rusqlite](https://github.com/rusqlite/rusqlite), [arboard](https://github.com/1Password/arboard), [xcap](https://github.com/nashaofu/xcap), [FFmpeg](https://ffmpeg.org/), and [Lucide](https://lucide.dev/).

If SnipClip saves you time, you can [buy me a white Monster](https://ko-fi.com/ander507).

## Licence

SnipClip is released under the [MIT licence](./LICENSE). The packages it is built with keep their own licences, listed in [THIRD-PARTY-LICENSES.txt](./src-tauri/THIRD-PARTY-LICENSES.txt), which is also installed with the app. After changing a package, run `node scripts/licences.mjs`.
