# SnipClip v1.8.1 audit

Audited 2026-12-28 at commit `2fc1955`. Three independent auditors read the backend, the capture code and the frontend. The Critical findings below, and most of the High ones, were then checked against the source a second time.

## Summary

SnipClip has a solid base: fast search at its current history size, careful SQL, signed updates, and no secrets found in Git history. Its main problem is **trust**. Backup, restore, the vault password and the recorder can each lose or expose user data.

Six findings are Critical, and all six should be fixed before any new V2 feature:

| ID | Problem | Effect |
|---|---|---|
| V1 | The password-protected vault is never actually locked | Clips stay readable on disk |
| V2 | Vault export always fails | Users have no backup |
| V3 | Vault import overwrites the library without a backup | Data loss or corruption |
| R1 | Closing the editor deletes a new recording | Data loss |
| R2 | GIF recordings cannot be saved | Broken feature, data loss |
| R3 | Any late error deletes the whole recording | Data loss |

## How far each finding is proven

| Label | Meaning |
|---|---|
| **Observed** | Seen happening on this PC |
| **Reproduced in part** | The underlying SQLite, Windows or ffmpeg behaviour was reproduced outside the app |
| **Traced** | Followed through the source, not run |
| **Suspected** | Needs a runtime test |

**No Critical finding has been reproduced in the running app yet.** The 81 existing Rust tests pass on this commit. Replay has not been benchmarked. See [What is still open](#what-is-still-open).

IDs such as B1, C1 and F1 point to the full reports, which hold the evidence and the smaller findings: [backend](audit/backend.md) (42), [capture](audit/capture.md) (50), [frontend](audit/frontend.md) (39). Some problems appear in more than one report. Rust paths are relative to `src-tauri/src/`.

---

## Critical

### V1. The vault password does not lock the vault
**Fixed on `v2` (2026-12-28)**, together with U5, U6 and B23. The text below describes v1.8.1.

**Reproduced in part** · B1, B6, B11 · `lib.rs:355-368`, `vault.rs`, `commands.rs:1169-1228`

- On exit the app writes an encrypted copy, then tries to delete the readable database. SQLite still has that file open, so Windows refuses. The error is ignored.
- At the next start the readable file exists, so the app opens without asking for a password. Settings still says one is set.
- After a crash, a forced close or an in-app update, encryption never runs at all.
- The saved password "hash" is made with the same function, settings and salt as the encryption key, so it **is** the key. It sits in the database and is sent to every window.

**Reproduce:** set a password, quit from the tray, look in `%APPDATA%\com.ander507.snipclip`. `snipclip.db` is still there. Start the app: no prompt.

**Fix:** encrypt the database page by page so no readable copy ever exists. Store no hash, because AES-GCM already rejects a wrong password. Generate a new salt and key when migrating.

**Do not fix the deletion alone.** The readable copy is currently the safety net for several other bugs:
- two running copies could delete each other's data (P1)
- the encrypted file is not flushed to disk before the original is deleted (B23)
- Cancel on the unlock screen opens a throwaway library (F3)
- the password is typed only once, so a typo would lock the user out (F5)

### V2. Vault export always fails

**Fixed on `v2` (2026-12-28).** Covered by tests in `src-tauri/src/backup.rs` and checked in the running app.

**Traced** · B2, B5, F1 · `commands.rs:1076-1096`, `src/components/SettingsView.tsx:844-857`

The save dialog returns a file path, but the backend treats it as a folder and the copy fails. The error appears at the bottom of the settings page, where it is easy to miss. If only the path were fixed, the backup could still be out of date or inconsistent, because files are copied while in use.

**Reproduce:** Settings > Backup > Export, pick any location. No file appears.

**Fix:** write one snapshot with SQLite's `VACUUM INTO`, check it, encrypt it if a password is set, and show the result next to the button.

### V3. Vault import can destroy the library

**Fixed on `v2` (2026-12-28).** Covered by tests in `src-tauri/src/backup.rs` and checked in the running app.

**Reproduced in part** · B3, B4, F2 · `lib.rs:156-190`, `commands.rs:1100-1114`

- The chosen file replaces the library at the next start, with no confirmation and no backup.
- The old write-ahead log stays beside the new file. In tests on throwaway databases this either corrupted the import or silently brought back the old rows.
- The file is not checked. A wrong or encrypted file makes the app crash at startup with no message.
- Encrypted backups cannot be imported; that code can never run.

**Reproduce:** on a test profile only, copy a few items, import another library, restart.

**Fix:** validate the file first, confirm with item counts, move the current library to a dated backup folder, and roll back if the new one does not open.

### R1. Closing the editor permanently deletes a new recording
**Traced** · C1 · `src/VideoEditorPage.tsx:87-109`, `commands.rs:1515-1526`

Every new recording opens as a draft. Esc and X both run the discard action, which deletes the file. There is no prompt and it does not go to the Recycle Bin.

**Reproduce:** record anything, stop, press Esc.

**Fix:** save to the library when recording stops. Closing only closes. Discard asks first and uses the Recycle Bin.

### R2. GIF recordings cannot be saved
**Traced** · C2 · `src/components/VideoEditorModal.tsx`

The editor loads GIFs in a video player that cannot play them. The length stays at zero, so Save stays disabled. The only way out deletes the file (R1).

**Reproduce:** record as GIF, stop.

**Fix:** show GIFs as images and read their length in Rust, or save them straight to the library.

### R3. Any late error deletes the whole recording
**Traced; some triggers suspected** · C4 · `recording.rs:678-713`

If audio capture, screen capture or the final merge fails, the app deletes everything, including the good part. Unplugging a headset during a long recording is one expected trigger. The user is not told until they press Stop.

**Fix:** keep and finish whatever was recorded, reconnect audio, write a crash-safe file format, and report problems when they happen.

---

## High

### Privacy

| ID | Finding | Status | Fix |
|---|---|---|---|
| S1 (B7) | The Windows "do not record" clipboard flags are ignored, so passwords copied from a password manager can be stored. Windows and Ditto honour them. `clipboard.rs:340-359` | Traced | Check the flags before reading; ship default exclusions for password managers |
| S2 (B10, F8) | With auto-translate on, copied text is sent to MyMemory inside a web address. It is off by default, but the README says nothing leaves the machine. `translate.rs:109` | Traced | Store first, translate later; skip secrets; name the service; correct the README |
| S3 (C13) | Every screenshot is saved before editing, so the unredacted original stays in Pictures. A blur over a blackout redraws the original underneath it | Traced | Fixed on `v2`: the saved file, library data and clipboard copy are replaced too, blur never sees the original, and its label says it can be undone |
| S4 (C12) | Trimmed footage can stay inside the exported file. `video_edit.rs:114-149` | Reproduced in part | Re-encode around the cut |
| S5 (C3, C17) | ffmpeg can keep recording the screen after a crash or update, at about 7 GB per hour. Separately, old footage is not cleaned up | Leftover footage **observed**: 134 MB from an earlier session in `%TEMP%\snipclip-replay`. Continued recording reproduced in part | Tie child processes to the app with a job object; clean up at startup |
| S6 (C11) | **Fixed on `v2`.** ffmpeg is downloaded without asking and run without an integrity check. `recording.rs:188-198` | Traced | Bundle or pin a version, verify its hash, ask first |

### Reliability

| ID | Finding | Status | Fix |
|---|---|---|---|
| P1 (B12, C16) | **Fixed on `v2`.** Nothing stops two copies running at once. They share one database and one replay folder | Traced | Single-instance guard and a lock file |
| P2 (B8) | The clipboard is checked every 1.5 s in the tray, so the first of two quick copies is lost. `clipboard.rs:73-79` | Traced | Use Windows clipboard notifications |
| P3 (B9) | If another app holds the clipboard, the copy is dropped silently. The retry never runs | Traced; timing suspected | Retry with backoff |
| P4 | Instant replay cannot be turned on when `Alt+F10` is taken, and saving the change fails. The NVIDIA App is the likely owner; that was not confirmed | **Observed** | Different default; register each hotkey separately |
| P5 (B25) | One unavailable hotkey blocks saving all settings. `Alt+C` cannot be changed | Traced; same path as P4 | Save everything else and report the conflict |
| P6 (C5) | **Fixed on `v2`.** Sleep or a clock change breaks the replay buffer and may crash the app | Buffer reproduced in part; crash suspected | Use a clock that never jumps; restart capture on wake |
| P7 (C6) | **Fixed on `v2`.** Any capture restart, such as a display change, throws away the replay buffer. `replay.rs:403-410` | Traced | Keep and join the footage from before the restart |
| P8 (C7) | **Fixed on `v2`.** Replay can stay on the slow fallback capture method | Logic traced; trigger suspected | Keep retrying the better method |
| P9 (C8) | Selecting a new region while recording makes the recording impossible to stop | Traced | Make the hotkey stop the recording |
| P10 (C9) | Quitting while recording leaves unfinished files that never reach the library | Traced | Finish on exit; recover at startup |
| P11 (C10) | Under load, recorded video runs short and drifts from its audio | Traced | Timestamp frames; use hardware encoding |
| P12 (C14) | The mouse cursor is missing from recordings | Traced | Draw it, with a setting |

### Interface

| ID | Finding | Status | Fix |
|---|---|---|---|
| U1 (F7) | In the popup, typing and pressing Enter quickly pastes the previous result into the other app | Traced | Wait for the matching search |
| U2 (F4) | Only the newest 200 items in each tab can be browsed | Traced | Load more while scrolling |
| U3 (F9) | Undo after switching tabs shows the wrong list | Traced | Use the current tab |
| U4 (F6) | The GIF tab retries a failed page forever | Traced | Retry only on request |
| U5 (F3) | Cancel on the unlock screen opens a throwaway library, and copies made there are lost. Hidden today by V1 | Traced | Keep the screen locked |
| U6 (F5) | The vault password is entered once, with no recovery. Hidden today by V1 | Traced | Ask twice; keep a verified backup |

---

## Medium and low

The full list is in the linked reports. These matter most for the V2 design:

- **History stops at 1,000 items** and images are stored as text inside the main table (B16). **Fixed:** up to 100,000, new pictures are stored as bytes.
- **Fixed on `v2`** for the library file itself; backups keep the clips they were made with. **Deleted clips can be recovered** from the database file (B19), and a deleted item returns if the app quits within 5 seconds (F10).
- **No database version number and no backup before migrations** (B20). Fixed on `v2`.
- **Screenshots and recordings are stored twice** (B13), and repeating an identical screenshot fails (B14). Fixed on `v2`.
- **Fixed on `v2`**, not yet tried in the real app. **Slow work runs on the interface thread** (B22, C21, C47).
- **Fixed on `v2`**, not yet tried in the real app. **No content security policy, and every window has every permission** (B15, F23). No way to exploit this was found.
- **Partly fixed on `v2`** (popup, dropdowns, dialogs, selected clip and contrast; not checked with a real screen reader, and the emoji, symbol and GIF grids do not announce the selected one yet). **Accessibility:** the popup and dropdowns cannot be fully used from the keyboard (F15–F17), modals do not hold focus (F18), and some text fails WCAG AA contrast (F20).
- **Partly fixed on `v2`:** replay now pauses below 1 GB free, but still writes as much. **Replay writes about 7.3 GB per hour** to the system drive at default settings, with no free-space check (C18, calculated).
- **Partly fixed on `v2`**, never tried on a screen in HDR mode, because none is available here. Shifted colours (C26) are fixed. HDR (C27) is handled for screenshots and area recordings, **not for instant replay**. **HDR screens are not handled** (C27, suspected) and some recordings have shifted colours (C26).
- **Fixed on `v2`**, not yet run on GitHub. **Releases publish without running any tests** (B29, F25).

## Performance

Provisional, measured while other work was running. Details are in [BENCHMARKS.md](BENCHMARKS.md).

| Metric | v1.8.1 | V2 target |
|---|---|---|
| Startup to window visible | 724 ms median | < 500 ms |
| Idle working set, all processes | 817 MB | < 60 MB |
| Idle CPU | 0.11% | < 0.1% |
| Popup window visible | 21 ms median | < 50 ms |
| Search 100,000 items, common word | 14 ms median | < 100 ms |
| Search 100,000 items, no match | 148 ms median | < 100 ms |

The memory figure decides the architecture. SnipClip's own process uses 57 MB; the rest is WebView2, which the app starts for seven windows even when they are hidden. **The 60 MB target is only reachable if no webview is loaded while idle.** Keeping the popup under 50 ms without a loaded webview is the hardest trade-off in V2 and needs a prototype first.

## Dependencies and repository

- `npm audit` reports 4 issues: 1 critical, 2 high, 1 moderate. The ones reviewed are in Vite's development server, not in the shipped app. Rust dependencies have not been scanned.
- Six npm packages can be removed or moved to development dependencies (F35).
- `logo.png` and `logo-source.png` are identical, and several root images and template files are unused (F37).
- `figma-harness` is a development tool that nothing depends on. Its keyboard and layout checks are worth keeping as tests.
- There is no licence. The README also makes claims the code contradicts or that cannot be verified (F8, F26).
- All other local branches are fully merged into `master`.

## What works well

- AES-256-GCM is used correctly, with a fresh nonce for every write and a sound Argon2id setup.
- Updates must be signed. All SQL values are bound. Clipboard content is never rendered as HTML.
- No deadlocks were found. (Correction: the audit also said no text could break the text tools. That was wrong, see T1.)
- Replay at native resolution on NVIDIA and AMD keeps frames on the GPU until they are encoded.
- Pinned items are never deleted automatically.

## Found after the audit

**T1. A long word freezes the window. Fixed on `v2` (`dd72bd1`); v1.8.1 is affected, v1.8.0 is not.** A pattern in `src/lib/codeDetect.ts` that looks for one-line CSS took cubic time on unbroken text. One 2,000-character token took over a second, and detection runs for every clip in the list. Ten such clips froze the main window at every launch, for as long as they were in the list. `scripts/detect-fixtures.mjs` now fails if any of its worst-case texts takes over 200 ms.

## Recommended order

1. **Safe data:** backup, restore, startup recovery, numbered migrations, single instance (V2, V3, P1, B20).
2. **Vault:** replace whole-file encryption and fix the unlock flow together (V1, U5, U6, B23).
3. **Stop losing recordings:** R1, R2, R3, P9, P10 and child-process control (S5).
4. **Clipboard capture:** notifications, privacy flags and retries (S1, P2, P3).
5. **Idle memory:** prototype on-demand windows before the redesign, because it limits what the interface can be.
6. **Capture engine:** one shared engine for recording and replay (P6–P8, P11, P12, C18, C26, C27).

Steps 1 to 4 fix problems that current users have today. Consider releasing them as v1.8.2 rather than waiting for V2.

## What is still open

- Reproduce V1 and R1–R3 in the running app, on a test profile.
- Benchmark replay, and measure the effect on game FPS, on a quiet PC.
- Compare with Medal, the NVIDIA App and OBS under the same conditions.
- Test mixed-DPI screens, HDR, sleep and wake, and elevated windows.
- Test installing, upgrading from v1.8.1 and uninstalling.
- Scan the Rust dependencies.
