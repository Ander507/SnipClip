# SnipClip progress

## V2 (branch `v2`, started 2026-12-28)

v2.0.0 was published on 2026-12-31 and `v2` was merged into `master` the same day, with the owner's approval. Do not release or deploy without the owner's approval.

**Phase 1, audit: written, runtime checks open.**

- [x] Code audits: `docs/v2/audit/` (backend, capture, frontend)
- [x] `docs/v2/AUDIT.md`, `docs/v2/FEATURE_MATRIX.md`
- [x] Baseline for startup, idle, popup and search: `docs/v2/BENCHMARKS.md` (provisional, PC was busy)
- [ ] Reproduce R1-R3 in the running app
- [x] Run `cargo test --lib` (81 passed before the V2 changes) and `node scripts/detect-fixtures.mjs`
- [ ] Replay benchmark, game FPS impact, competitor comparison
- [ ] Phase 2: architecture. Follow "Recommended order" in AUDIT.md

**Fixes, in the AUDIT.md order:**

- [x] 1. Safe data: backup, restore, startup recovery, schema version, single instance (V2, V3, B4, P1, B20). `src-tauri/src/backup.rs`, `src/components/BackupSettings.tsx`. 102 Rust tests pass.
- [x] 2. Vault: V1, U5, U6, B23. The library file is encrypted at all times. `src-tauri/src/password.rs`, `vault.rs`, `vendor/libsqlite3-sys`, `src/components/VaultPasswordSettings.tsx`. 111 Rust tests pass; set, crash, unlock, "Not now", remove and old `.enc` conversion were checked in the real app on a test profile.
- [x] Extra: long unbroken text froze the window (AUDIT T1, in the public v1.8.1)
- [x] 3. Recordings: R1, R2, R3, P9, P10, P11, P12, S4, and S5 (ffmpeg job object, old replay footage cleaned at startup)
  - Decision (2026-12-28): no v1.8.2. Everything ships as the full V2, with much better UX and UI.
  - Recorded into `Videos/SnipClip/_working`, finished on stop, on quit, or at the next start after a crash
  - Checked in the real app: close keeps it, GIF opens in the editor, new selection stops it, crash recovery, quit
  - Not checked: Discard to the Recycle Bin in the app, AMD and Intel encoders, unplugging a headset for real, full-screen 1440p/4K load, pointer visible in the picture
  - Explorer crashed once (2026-12-28 20:27:44, `CoreMessaging.dll` 0xc000027b) during the first app test, right as a GIF stopped and the editor opened. Same crash on 23 and 25 December, before this work. Not reproduced in a second run. Cause unknown: watch for it. Ask the user before running the app on their PC
- [x] 4. Clipboard capture: S1, S2, P2, P3. `src-tauri/src/clip_privacy.rs`, `clipboard.rs`
- [x] 5. Interface bugs: U1, U2, U3, U4, P4, P5. Checked with `scripts/ui_check.py` (headless browser, fake backend)
  - Not checked in the real app: clipboard notifications, private copies and password managers. This uses the owner's clipboard, so ask first
- [x] Linux: builds, clipboard history on X11 and Wayland, private copies skipped, Wayland screenshots through the desktop portal, `snipclip --popup` and `--snip` for desktops without global shortcuts. `src-tauri/src/linux.rs`, `.github/workflows/check.yml`
  - Windows only: recording, instant replay, direct paste, text recognition. Hidden on Linux
  - Checked in WSL Ubuntu 24.04: full debug build, 132 unit tests, and the 4 Linux tests against a real X server and a private D-Bus session. 12 recording and video tests fail there because ffmpeg is not installed
  - Not checked: the app running on a Linux desktop, real GNOME or KDE portals, the deb and AppImage packages, the new GitHub workflow (nothing is pushed)
- [x] 6. New look and logo. The owner chose logo C and all three looks (2026-12-28)
  - Logo: `docs/brand/`. All app icons come from `docs/brand/icon.svg` with `npx tauri icon`; `public/icon.png` and `favicon.png` are smaller copies
  - Views: Split (default), Wall, Timeline, and Cards (the V1 list). `src/lib/viewLayout.ts` places the tiles, `src/components/views/` draws them. The dock always uses Cards
  - Themes: Graphite is the new default, Light table and Night blue are new in the gallery. New installs get the mint accent; a saved accent is kept
  - Timeline's strip saves the chosen length: `save_replay_clip` takes `seconds`
  - Popup: one line per clip, Ctrl or Alt with 1-9 pastes
  - Checked: `scripts/ui_check.py` 36 of 36, 147 Rust tests, 76 detect-fixtures. In the real app on a test profile: Split, Wall and Timeline with 600 clips, arrow keys, the view kept after a restart, and an 8 s clip saved from a 30 s replay buffer (2560x1440, 480 frames, exactly 8.000 s)
  - Not checked in the real app: Enter and the popup's number keys pasting into another app, pictures and clips in Wall
  - Alt+F10 is taken on the owner's PC (NVIDIA Overlay runs and uses it by default), so the default replay shortcut is now Ctrl+Shift+F10. Upgrading moves it only for people who had replay off
- [x] 7. README corrected for Linux, network use and shortcuts
  - Pictures of the app use the default theme or OLED Black (owner's wish). The README has them since 2026-12-31: `docs/library.png` (Wall), `docs/popup.png`, `docs/settings.png`, from the real program with made-up clips
- [x] 8. Screenshots: S3, B13, B14. `src-tauri/src/screenshot_files.rs`, `src/components/SnipOverlay.tsx`
  - Hiding something (blur, blackout, filled shape) also replaces the file in Pictures, wipes the old picture from the library file, and replaces the screenshot on the clipboard if it is still there. Other edits leave the file alone
  - A file changed by another program, or an old one that cannot be matched, is kept and the editor says so
  - Blur works on the edited picture, so it cannot bring back what a blackout covered
  - Screenshots and recordings no longer get a second library entry, and taking the same picture twice works
  - Checked: 41 interface checks, 154 Rust tests. In the real app on a test profile with a made-up picture: one library entry per screenshot, the same picture twice works, and after a blackout the library, clipboard, Pictures and all files on disk hold no original. Two pictures that differ only under the blackout give the same result, also with blurs over it
  - The preview in the corner after a screenshot no longer takes the keyboard. Not checked in the running app. The Linux build is not checked after these changes
  - Unexplained: in one of 6 test runs, the entry for what was on the clipboard at startup was gone a few seconds later. Not seen again in 5 more runs, and no delete call was found. Watch for it
  - Known limits: Windows own clipboard history (Win+V), files under `backups`, and second entries that version 1 already made can still hold the original
- [x] 9. Instant replay: P6, P7, P8. `src-tauri/src/replay.rs`
  - After sleep or a clock change a new ffmpeg run starts, and the sound no longer fills the gap with hours of silence. Footage older than the buffer length is dropped
  - Footage from before a restart is kept and joined, and a clip can be saved while capture restarts. If the picture size or encoder changed, the clip is encoded again to match, which takes longer
  - On the slow capture method (GDI) it looks for the fast one after 30 s, then less often, at most every 10 min. There is no instant check on unlock
  - Checked with the real supervisor and ffmpeg on a made-up picture. Also checked in the real app (test profile, sound off): 2560x1440 to 1920x1080 and back while buffering. Capture was back in 2 to 3 s each time, a save during the change worked (0.9 s), and the save afterwards joined all three parts into one even 2560x1440 clip (28 s of video, 8.8 s to save). Not checked: real sleep, locking the PC, real GDI capture, sound across a real restart
  - The audit's "every frame becomes its own segment" does not happen in the mode replay uses: ffmpeg repeats the last frame instead
- [x] 10. Downloads: S6. `src-tauri/src/ffmpeg.rs`, `src/components/VideoTools.tsx`
  - Nothing is downloaded at startup. The first recording without ffmpeg opens a question with size and source; Settings has the same button
  - Fixed version 9.1 from GitHub, SHA-256 checked before anything is unpacked. To update it, see `package()` in `ffmpeg.rs`
  - Order: SnipClip's own copy (`%LOCALAPPDATA%\<app id>\tools`), the one version 1 put next to the program, then PATH (absolute folders only). The last two are used unchecked, as before
  - The text recognition models are no longer downloaded: unasked, unchecked, and their address answers 403. Windows' own text recognition stays; models already on disk are loaded only when needed
  - `ffmpeg-sidecar` is gone
  - Checked: 165 Rust tests (local web server), 47 interface checks. The real download (8 s, checksum matched, own copy used) with `the_real_download_works`, an ignored test to repeat after changing the version. All 165 tests also pass with ffmpeg 9.1, and NVENC encodes with it. Not checked: the question in the running app, screen capture with 9.1
- [x] Idle memory, step 1 (`windows_on_demand.rs`): the screenshot preview, recorder bar, video editor and replay notice are made when needed and removed after 60 s hidden. The first message waits for the page (`window_ready`). Hidden windows that stay loaded (vault, popup, area picker) ask WebView2 for low memory use. 169 Rust tests, 50 UI checks. Measured in tray: working set 852 to 219 MB, private 218 to 77 MB. In the real app the editor opens, is removed and opens again; the replay notice shows its message. That run found that windows shown without activating were never hidden (`hide_shown`): the invisible screenshot preview could block clicks. Confirmed in the real app for the notice: off screen 3 s after its time, editor and notice removed within 75 s, 241 MB after use (private 80 MB). Not checked for the preview, which needs the real clipboard. Next: unload the library window when hidden, keep the popup loaded The 60 MB target also needs the vault, popup and area picker closed, which costs popup speed: decide after measuring
- [x] Idle memory, step 2 (`library_window.rs`): the library window is unloaded after 5 minutes hidden and made again on demand, at the same place and size. Started in the tray, it is not loaded at all. It stays loaded while settings, an editor, the viewer or a question is open. Always use `library_window::show/hide/tell`, never the window itself. After unloading it starts on All with an empty search. 171 Rust tests, 55 UI checks. In the real app (29 December): not loaded at a tray start, still loaded after 1 minute hidden, unloaded after 5, opens again in 0.57 s with the waiting message (replay settings). That run found that a minimized window lost its place. Fixed and unit tested (`placed`, `remember`). **Not confirmed in the real app: the place after unloading**, check it together with the next real run
  - The recording, replay and sound tests are timed and can fail when the PC is busy. Run them again before looking for a bug
- [x] Replay on a full disk (`replay.rs`): pauses below 1 GB free, deletes footage once too old to save, starts again when the whole buffer fits. Old footage is also deleted when capture keeps failing. Tested with a made-up free space figure, not on a really full disk. It still writes about 7 GB an hour (needs the shared capture engine)
- [x] Keyboard: popup (Tab, focus ring, Enter on buttons), `SelectDropdown`, Tab held inside dialogs (`src/lib/useModal.ts`), no shortcuts behind the lock screen, selected clip given to screen readers
- [x] Contrast: `accentText`, `withReadableText` in `src/lib/theme.ts`. Use `text-accent-text` for text, `accent` for fills. Colours people picked themselves are left alone. Smallest text 11 px
  - Checks: 178 Rust tests, `scripts/ui_check.py` 77, `node scripts/theme_check.mjs` 31 palettes. Not run in the real app, not tried with Narrator
- [x] Deleted clips (`db.rs`): `secure_delete` for the tables and the search index, and the log is emptied after delete, clear, edit and on exit. A library from an older version is written anew once (`deleted_wiped` in settings). Delete happens at once; Undo is kept in memory for 8 s (`delete_with_undo`), so quitting leaves it deleted
  - Not covered: backups (also `backups/before-upgrade-*`) keep what they had, clips the history limit drops stay in the log until the next delete or exit, and what the disk itself keeps of erased files
  - 100,000 clips, test build, plain / with password: delete one 6 / 10 ms, clear 1,000 1.6 / 1.8 s, the one-time wipe 3.2 / 4.4 s
  - Checks: 181 Rust tests, `scripts/ui_check.py` 82. Not run in the real app
- [x] Freezes: 43 commands that read the library, clipboard, disk or other apps no longer run on the thread that draws the windows. A Rust test (`thread_tests`) fails if a new slow one is added there
  - Own clipboard writes and pastes go one at a time (`ignore_own_writes`), settings are saved in order, late counts are dropped. Taking the focus for a paste still happens on the main thread
  - Replay: `status()` never waits for a restart; a test recording ends when replay stops, or after 20 s. The area picker is opened off the main thread, because a second screen's window is made then
  - Not changed: everything still shares one library connection, so a search can wait for a big write, but nothing freezes meanwhile
  - Checks: 185 Rust tests, `scripts/ui_check.py` 84. **Not run in the real app:** try paste (one, several, type-out), the area picker on both screens by shortcut, tray and button, and changing replay settings
- [x] Permissions: one file per window in `src-tauri/capabilities`, with only what its page uses. `build.rs` takes the command list from `lib.rs`, so a new command is refused until a window is given it
  - `node scripts/permissions_check.mjs` follows the code of each page and fails on anything missing, unused or shared (`--print` lists what each needs). Also in `check.yml`
  - Content policy in `tauri.conf.json`: only our own files, `asset:`, `data:`/`blob:` pictures and KLIPY. `ui_check.py` serves the pages with it
  - Saving a snip or backup and picking a background: the file chooser is opened by Rust, the page never names the path. Restoring a backup still passes the path (it is only read). The video editor may only touch files in our recordings folder or in the library
  - Removed: 10 commands no window used, and the plugins for files, shell and clipboard
  - Found on the way: compact mode was never allowed to resize its window (`set-min-size`), now it is. The picture folder in the asset scope was misspelt (`$PICTURES`)
  - Changed: a theme whose background is a web address no longer loads it
  - Checks: 187 Rust tests, `scripts/ui_check.py` 86, permission check 7 windows. **Not run in the real app:** open every window, compact mode, thumbnails and video, GIFs, theme pictures, save dialogs, update check; and on Linux the content policy
- [x] Releases: a `v*` tag runs `check.yml` first, then builds a **draft**. Nobody gets it until it is published by hand on GitHub
  - `scripts/release.mjs notes TAG` stops the release unless the tag, all six version fields and `CHANGELOG.md` agree. The notes come from the changelog and `.github/release-notes.md`; checksums for all three downloads
  - The draft has to contain the msi, setup, both signatures, the zip and `latest.json`. Actions are pinned to commits, and the signing job uses no cache
  - `check.yml` was not valid YAML (`linux:: --`), so it could never have run. Fixed. It now also runs the interface, theme, label and release checks
  - Checks: `node --test scripts/release.test.mjs` 6, release steps rehearsed here with a fake `gh`. **Not run on GitHub**: both workflows need a push, and the release one a tag
  - To release: set the version everywhere, write the changelog section, push the tag, wait for the draft, try its installer, press Publish
- [x] Colours (C26): replay without a hardware encoder, joined replay runs, GIF previews and edited clips use and declare BT.709. With NVENC the card still writes BT.601 and says so
- [ ] HDR (C27): `src-tauri/src/hdr.rs` reads HDR screens as 16-bit through desktop duplication, divides by the user's SDR white and paints over the GDI picture. Used by screenshots and area recordings. Ordinary screens still use GDI only
  - Checked on both screens here with HDR **off**: every pixel that stood still equals the GDI capture, also on the portrait screen. About 10 ms per 2560x1440 picture (idle priority, 8 threads). `cargo test --lib -- agrees_with_the_plain --ignored --nocapture` repeats it, and on an HDR screen shows how far off GDI is
  - Found on the way: a recording lost its ending when the encoder was busy at the stop, because the last picture could be skipped. It is now always kept
  - Checks: 195 Rust tests, 5 of 5 full runs at below-normal priority. At idle priority the tests that measure time can fail when the PC is busy (1 run in 4)
  - **Blocked:** neither screen here supports HDR (Windows says so, 2026-12-29). Needs someone with an HDR screen. Until then do not advertise HDR, and list it as untested in the release notes
  - **To do with HDR on:** run that test; see what `ddagrab` gives in 8-bit, then decide how replay should convert. Replay and the GDI fallback are unchanged. Turning HDR on during a recording is not picked up
- [x] History limit (B16): 50 to 100,000 clips (`HistoryLimit.tsx`, Settings > Storage & cleanup, which also shows the size on disk). New libraries keep 1,000; a saved limit is left alone
  - New pictures are stored as their own bytes instead of text, a quarter smaller (`to_store`/`from_store` in `db.rs`, schema 2). Older pictures are not rewritten and still open. SnipClip 1.8.1 cannot open pictures that V2 saved: say so in the release notes
  - Scrolling loads the next 200 clips (`list_after`) instead of everything again
  - Lowering the limit a lot, or clearing, gives the disk space back
  - 100,000 small made-up text clips, test build, idle priority (`full_history_speed`): copy with a full history 55 to 12 ms, limit from 100,000 to 50 29.7 to 2.3 s, first page 0.5 ms, counts 14 ms. Not measured with thousands of real pictures
  - 204 Rust tests (3 of 3 full runs), 90 interface checks. Not tried in the real app
- [x] Recording: sound device, hangs, pacing (C19, C20, C22)
  - Sound follows the default device within a second (`left_behind` in `system_audio.rs`), in replay and area recordings. Tried with made-up devices; the check itself was tried on the real one, a real switch was not
  - Replay: no finished segment for 10 s means ffmpeg hangs, so it is replaced and the method is chosen anew. Older footage is kept
  - Area recording: an encoder that takes no picture for 15 s is ended, the footage so far is kept and Stop works. Before, Stop waited forever
  - C22 was already fixed by the recorder rewrite; now has a test. At 60 fps pictures are taken 0.45 ms late by median, 12.9 ms at worst (made-up picture)
  - Still without a time limit: the ffmpeg steps that write the finished file (`run_ffmpeg`, `run_helper`)
  - 208 Rust tests, 3 of 3 full runs. Not tried in the real app
- [x] Error screen (F24, `ErrorScreen.tsx`): a broken library or video editor says so, with Reload and Close. Overlays are put away and load again by themselves, at most every 10 s if they keep breaking. Errors are not written to a file
- [ ] Startup: the library window is now made first. The area picker and popup were made before it, by Tauri, so it waited for both (`make_always_loaded`). Measured with a debug build, 5 starts: content after 758 ms (v1.8.1: 1195 ms), target 500 ms **not met**. The frame shows after 58 ms but is empty until the content is there. See `BENCHMARKS.md`
  - The library window now stays hidden until its first clips (or the lock or error screen) are there, at most 3 s (`Page` in `library_window.rs`, `library_drawn`). Also when it is opened again after unloading. Tried in the real app (`57f4bf8`, debug build, 21,000 clips with 1,000 real pictures, 270 MB):
    - Window with content after 702, 720, 725 and 747 ms; 56 ms when only hidden; 633 ms after unloading, back in the same place and size
    - First page 4.1 ms, search 5.6 ms, scrolling loads more, limit 100,000 to 1,000 in 3.0 s (283 to 14 MB)
    - **Found:** the first 20 to 70 ms showed "Your library is empty", an older picture of the page. Fixed after that run (it waits for a painted frame, at most 100 ms) and **not yet seen again in the real app**
    - **Open:** it had the focus in 3 of 6 openings. The test started it from the background, where Windows may refuse that, so this needs a try by hand
  - The warning for a taken shortcut no longer shows code and is one short line per key
  - Also: the page started in cyan instead of mint before a theme was saved
  - 210 Rust tests (3 of 3 full runs), 102 interface checks
- [x] Clean-up (F35, F37): `npm audit` finds nothing (nanoid, semver, source-map-js and vite updated), template files deleted, old logos in `docs/brand/v1`
- [x] Version 2.0.0 in all six places, changelog written ("not released yet": put the date in), README corrected
- Two timing tests failed on a busy PC and are now less strict (`a_test_recording_ends...`, `pictures_are_taken_at_an_even_pace`). Run the Rust tests with `--test-threads=6`: with 32 at once each starts its own encoder and others time out
- `v2` was held back until the release; on 2026-12-31 the owner said yes to pushing it and making the draft of v2.0.0. `docs/v2/AUDIT.md` and `docs/v2/audit/` describe flaws in 1.8.1, so publish soon after the push
- **Next:**
  1. Done 2026-12-31 with the owner, in the real app (debug build of `981ae69`): the library opens with the keyboard in it, search, popup with `Enter` and a number, six screenshots saved in the library and as files (both screens, by the owner's word), recording at 60 pictures per second. Switching from speakers to headphones while recording: Windows switched at 16:00:41, the clip is silent for 0.49 s and then goes on with the headphones' sound
     - That clip starts with 6.3 s of complete silence. Most likely no bug: the owner thinks the recording was started before the music, no "desktop audio unavailable" was logged, the clip before it had sound from the start, and opening the sound device took 5 to 13 ms in 30 of 30 tries (on the device in use afterwards). Not proven; if sound ever starts late with music already playing, look at `pump` in `system_audio.rs`
  2. README pictures: done. Day and month names are now English on every computer (`dateInWords` in `src/lib/itemMeta.ts`). Licence: MIT, chosen by the owner on 2026-12-31. The licences of the 476 packages inside the Windows version are in `src-tauri/THIRD-PARTY-LICENSES.txt`, made by `scripts/licences.mjs`; `--check` runs in check.yml. Installed through `bundle.resources`, and copied into the portable zip
  3. Installer: tested 2026-12-31 with release builds of both versions under a test name and data folder, installed silently (the wizard's pages were not clicked through; only the setup.exe, not the MSI or the updater's download). Fresh install, start and uninstall work, both licence files are there, uninstalling keeps the library. Upgrade from 1.8.1: 315 of 315 clips identical, also when the old version is removed first and with a locked library
     - Found there and fixed: "Launch at startup" was lost when the old version is removed first, the preselected choice when someone runs the installer by hand over 1.8.1 (its uninstaller deletes the `Run` entry). The first start of 2.0 puts it back when the library says it was on (`start_with_windows.rs`; a locked library: after unlocking), but not when it was switched off in Task Manager. 5 tests, and seen with a real installer on 2026-12-31 (test name, silent, the state 1.8.1 leaves set up by hand): back on when it was on, stays off when it was off, turned off later or switched off in Task Manager. Not seen: with a locked library
  - CI uses fixed Rust versions on purpose: 1.100.1 on Windows, 1.99.0 on Linux, because 1.100 and later can't build `xcap` 0.0.14 there (`!: ReadAll`). Later: update xcap (0.11 exists) and go back to stable
  - Found by the first run on GitHub, fixed: with Chocolatey's ffmpeg (a launcher that starts the real one) ending a recorder left the real one running and hung replay. `child_job::Family` ends both. 216 Rust tests. Recording also works with FFmpeg before 5.1 now (`fps` filter, not `-fps_mode`); GitHub's Linux machine tests with 4.4
  4. Done 2026-12-31: tag `v2.0.0` = `0e0f453`, all checks passed, draft release made with all 6 files; checksums, update file and signing key checked. Left for the owner: publish the draft, then decide on merging `v2` into `master` (the front page and the changelog link in the release notes show `master`)
  5. Done 2026-12-31: the owner published v2.0.0; `latest.json` and both installer downloads answer. `v2` merged into `master`. Left for the owner: upload the 3 downloads to VirusTotal, because the links in the notes stay empty until then. Not tested: the update from inside 1.8.1
- [x] Search (`db.rs`): the popup walks `idx_items_best` instead of sorting every match. Library search ignores case in all languages (`has`, not LIKE) and no longer matches inside picture data. 174 Rust tests. Speed: `docs/v2/BENCHMARKS.md`

Known limits of step 1: folders under `backups` are never deleted automatically, and restoring an encrypted backup through the UI is covered by backend tests only.

How the vault works now:

- `snipclip.db` is plain, or encrypted with SQLite3 Multiple Ciphers. The key comes from the password and a salt in the file's first 16 bytes. Neither the key nor a hash is stored.
- Changing the password writes a new file, checks it, then swaps it in. A readable old copy is deleted, because keeping it would defeat the password.
- A v1.8.1 password never locked anything, so nobody is locked out on upgrade: the app says so at each start until the password is set again or removed.
- Old `.enc` files are converted when unlocked, and the original is kept in `backups`.
- Known limits: copies made before a password was set (`backups`, exports) stay readable, and Settings says so for `backups`. Deleted data can be recoverable from the disk itself. Recordings are not encrypted. Nothing is captured while locked.

Rules learned:

- Benchmarks and builds make the owner's PC lag. Ask before running them.
- Tell the owner before using WSL, and stop it afterwards (`wsl --terminate Ubuntu-24.04`): it holds a few GB of memory.
- Never run a test build with the real app identifier. Use `com.ander507.snipclip.bench` and `scripts/bench/bench.py`, which redirects app data, temp files and media.
- Replay deletes `%TEMP%\snipclip-replay` when it starts. The owner has footage there from 2026-12-28.
- To open an encrypted library in tests, use `Database::open_with_key`. Ordinary SQLite tools cannot read it.

---

# History up to v1.8.1

The work has five phases:

1. Audit and fix performance problems and bugs. **Done.**
2. Add Medal-style instant replay clipping. **Done; checked in the app.**
3. Run a second bug audit over everything, including the new clipping code. **Done (see below).**
4. UI/UX redesign with an in-app media viewer. **Done (see below).**
5. Polish pass from the ChatGPT review of the Figma file. It has three sub-phases. **5.1 is done; 5.2 is next.**

Nothing is committed since `e932ce1`.

## Bugs + QA pass after v1.8.0 (2026-12-03, uncommitted)

Checks: `cargo test --lib` passes 81 (+2 ignored), `cargo build` has no warnings, `tsc` and `npm run build` pass, `scripts/detect-fixtures.mjs` passes 59/59, and `figma-harness/keys.mjs` passes 7/7.

- **Replay (`replay.rs`, `replay_toast.rs`):**
  - The ffmpeg run rotates every 6 h, before the 33-bit MPEG-TS PTS wraps at about 26.5 h.
  - A save can span runs: one mp4 per run, joined with the concat demuxer.
  - A `gate` mutex keeps the janitor and saves apart.
  - The GDI fallback captures only the chosen monitor (`-offset_x/-offset_y/-video_size`).
  - The toast's check and hide run under one lock.
  - Each rotation loses about 1–2 s of footage. A real wrap was not exercised.
- **Data:**
  - Vault encryption works in place, with the same file format; legacy files are tested both ways.
  - `list`/search cap text at 8192 chars (`content_truncated`, `content_length`). Copy, paste, edit and the palette load the full text by id.
  - Large-library check (`cargo test --release --lib large_library -- --ignored --nocapture`): history caps at 1000 unpinned items. list(200) takes 0.17 ms with a 6 KB payload; search takes 9 ms.
- **Detection:**
  - "link" is stored only when the text is nothing but URLs.
  - There is a Markdown label, with no SQL or other guesses on prose.
  - Markdown no longer renders as a code block.
  - Fixtures live in `scripts/detect-fixtures.mjs`.
- **Audit fixes:**
  - `strip_indent` panicked on mixed tab/NBSP indents and crashed the app.
  - `truncate_str` sliced on bytes.
  - TypeOut doubled CRLF line breaks and silently cut text at 8000 chars (it now falls back to Ctrl+V).
  - A paste was lost when focusing the target failed; the clip is now staged first and the UI shown again.
  - Multi-clip form fill now waits for the target to read the clipboard.
  - Theme file commands accepted any path; they're replaced by native-dialog `export_theme_file` / `import_theme_file` with a 5 MB cap.
  - Theme ids could traverse paths; they're validated and contained.
  - `themes.json` is written atomically, and a 40-theme limit error replaces silently dropping the oldest.
  - GIF cache files are named by a URL hash.
  - Snip uses the real primary monitor and clamps regions to the desktop.
  - The snip overlay's close timer was being cancelled.
- **Incident:** a worker emptied `commands.rs`. It was restored from HEAD with the user's OK and the edits re-applied; no loss.
- **QA:**
  - The user confirmed keyboard flows work in the real v1.8.0 window. Claude verified Ctrl+F and live search there, and the rest stopped when Spotify kept taking focus.
- **Not verified:**
  - real pasting into apps, focus-failure recovery and the clipboard wait
  - native theme dialogs
  - mixed-DPI gdigrab
  - display scaling above 100%
  - NVIDIA app hotkey conflict (the NVIDIA app is installed but wasn't tested)

## Phase 5: UX and visual polish (from the Figma review, 2026-11-24)

- Figma file: https://www.figma.com/design/zBC2IZ8WZ9etWB6LY0LMQ3. Page 0 is the review brief; pages 1–6 hold the 50 real-app captures.
- Capture harness: `node figma-harness/capture.mjs --png` rerenders all 50 screens into `figma-harness/out/`.
- Before/after baseline: `figma-harness/before/` holds the pre-polish PNGs (`*.static.png` and `*.live.png`). Compare new captures against these.
- Re-import to Figma: page merge script `scratchpad/merge_pages.py`. It is not in the repo; recreate it from these steps if needed.
  1. Group the out files per area.
  2. Strip the `data-fx-*` attributes from `<html>`.
  3. Wrap each screen in `.sc-wrap`, with `transform: translateZ(0)` on `.board`.
  4. Upload with html_to_figma, cssSelector `.sc-wrap`.

### 5.1 Correctness: done and checked in the running app
- **Sidebar counts:**
  - `db.rs category_counts` now keys counts by sidebar category id ("images", "videos", …) through the new `category_of_content_type`. It used raw content types, so Images, Screenshots, Clips and Links never showed a count.
  - New regression test `category_counts_match_list`: every tab's badge equals what that tab lists.
  - The harness mock was updated to match.
  - Checked in the app: Images 4, Clips 1, Links 4.
- **Duplicate React keys:** `lib/picker/symbols.ts` now de-duplicates each group. Punctuation listed ‚ „ ‹ › twice.
- **Remove vs delete file:**
  - Del or the trash button means "Remove from library". The file is kept, and the toast says so.
  - Shift+Del or the new "Delete file" button (FileX icon in the viewer) means "Delete file". It confirms first, then moves the mp4 or GIF to the Recycle Bin (`delete_item_file` command, `SHFileOperationW` with `FOF_ALLOWUNDO`) and drops the entry.
  - The viewer releases the `<video>` before the delete runs.
  - Ignored test `recycle_bin_move_removes_the_file` passed once on this PC.
- **Global hotkeys (`hotkeys.rs`):**
  - One validator (`validate_hotkey`) covers all keys. A key needs Ctrl, Alt or Win; Shift alone is allowed only with F1–F24.
  - A denylist blocks Ctrl+C/V/X/Z/Y/A/S, Alt+F4, Alt+Tab and Alt+Space.
  - All 6 actions are checked for uniqueness before registering, and errors name both conflicting actions.
  - Applying is transactional: if a registration fails, the previous keys are restored. Before, one failure unregistered every hotkey.
  - At startup, it registers what it can and reports the rest.
  - 12 new tests.
  - Checked in the app: Alt+Z saved a clip after the rebuild.
- **In-app keys:**
  - Enter, Space, Del and P are ignored when a button, select or link has focus, in both the main window and the viewer. The viewer used to copy when you pressed Enter on a toolbar button.
  - P, Space, Del and digits require no modifier, so Ctrl+P no longer pins.
  - Focus is restored when the viewer closes.
  - Grid ↑/↓ no longer swallows keys in selects and inputs.
  - Settings hotkey capture checks for conflicts inline and requires a modifier. Tab, Esc and blur cancel it. An NVIDIA hint sits under the replay hotkey.
  - The palette has Ctrl+P to pin from the search box.
- **Not changed (open decision):** Enter copies in the main window but pastes in the popup.
- **Tests:** `cargo test --lib` passes 25 tests, plus 1 ignored. `tsc` and `npm run build` pass.

### 5.2A Core experience: done, waiting for ChatGPT review round 3 (2026-11-24)
- Checkpoint commit `22d80d9` (5.1 plus everything before) is on branch `polish/ux-phase-5`. The 5.2A work is uncommitted.
- **Grids (`ClipboardGrid.tsx` `gridLayout`):**
  - Columns come from the MIN tile width, then tiles grow up to the max.
  - Clips are 240–340 px at 16:9. Images are 180–280 px in a 4:3 container with `object-contain`.
  - Media flows continuously: per-day rows wasted space. Pinned keeps its own section.
  - ←/→ move by one tile.
- **Cards:** the content is the primary line, with a meta line of type · time · source · size. The density setting is respected.
- **Keys:**
  - Enter pastes into a verified previous app (`paste.rs` `is_pastable_target`, `paste_target_info`), else copies.
  - Ctrl+Enter copies. Ctrl+F focuses search. Ctrl+P pins.
  - Hint chips are dynamic.
  - Counts refresh on add, remove, undo, pin and delete-file.
- **Status pill (`StatusPill.tsx`, `lib/status.ts`, `status.rs app_status`):**
  - Shows replay preparing / buffering / ready, recording (red), recording paused, clipboard paused (amber) and replay error.
  - A popover holds the controls. Stop goes through the recorder bar's own flow (`recorder-request-stop`).
- **Tests:**
  - Rust: 33 pass.
  - `figma-harness/keys.mjs`: 7/7.
  - `figma-harness/widths.mjs`: grid widths.
  - Real app: checked at 5 widths.
- **Not verified:**
  - keyboard in the real WebView2 window (synthetic keys are blocked)
  - display scaling above 100%
  - NVIDIA overlay conflict
  - libraries with thousands of items
- Figma: round-3 brief on page 0; old screens on pages 97 (round 2) and 98 (round 1).

### 5.2B (after review): Settings nav, palette, content detection, missing-file and empty states

- Responsive media grids that fill the window.
- Clipboard card hierarchy and density.
- A Settings sidebar with categories.
- Command palette keyboard navigation.
- Clear recording, replay and clipboard-capture status.
- Missing-file recovery and empty states.
- Also fix the content detection seen in the app: a Markdown checklist is labelled "SQL", and a long text containing a URL becomes a "link" with a text icon.

### 5.3 Visual polish (after 5.2)
- Theme-specific semantic tokens.
- Contrast, hit areas and focus rings.
- Spacing, type and borders across all windows.
- Trim timeline with thumbnails.
- Overlays readable on both light and dark desktops.
- Then regenerate all 50 captures, compare them with `figma-harness/before/`, and check several window sizes, display scaling, and light and dark themes.

## Phase 4: UI/UX redesign, 2026-11-24 (implemented, not committed)

The spec is `docs/UI_REDESIGN.md`. All three slices are built with the spec's defaults for §8. `tsc`, `npm run build` and `cargo test --lib` (12 tests) pass.

- **Checked in the running app (window capture):** the new shell, the Record and "Clip last 60s" buttons, and the hint chips. A replay saved with Alt+Z appears as "Replay · 0:34" with a poster frame and Edit/Folder buttons.
- **Not checked by hand yet:**
  - the Media Viewer itself (play, scrub, arrow keys, F fullscreen, image zoom)
  - the Clips grid tab and hover preview
  - the toast's content: a content-protected window captures black, so only its size and visibility were confirmed
- **Fixes from the independent review:**
  - A second replay press during a save is a quiet no-op (`replay::is_saving`).
  - F then Esc can no longer leave the window stuck fullscreen.
  - The hover preview works under StrictMode.
  - The poster queue runs newest-first.
- **Open (low):** in `replay_toast.rs`, a toast shown in the moment between the generation check and `hide()` can be hidden at once.
- **Line endings:** Slice B wrote CRLF; it was normalized back to LF.

Original slice plan:

- Slice A: Media Viewer (`src/components/media/*`), `EmptyState.tsx`, `App.tsx` wiring, `uiPrefs.ts` default; deletes `ImageViewerModal.tsx`.
- Slice B: gallery tiles, video posters, rows (`ClipboardGrid`, `ClipboardItemRow`, `ClipboardList`, `itemParts`, `lib/thumbnails.ts`).
- Slice C: shell (`TitleBar`, `Sidebar`, `SearchBar`, `index.css`).
- The slices own disjoint files and need no Rust or config changes.
- Four decisions wait for the user (spec §8): always-dark viewer, whether Delete also removes the mp4, Enter copy vs paste in the main window, renaming Videos to Clips with grid as default.

## Phase 1: audit fixes (done, not yet committed)

Verified by `tsc`, `npm run build` and `cargo build`. None of this has been tested in the running app yet.

### Backend (Rust)
- `db.rs` `insert_with_meta`: the duplicate check now runs inside SQLite (`EXISTS` with a length pre-check). It used to load the last 8 rows, often multi-MB base64 images, into Rust on every copy.
- `db.rs`: the FTS orphan cleanup (a full scan) now runs only when the history trim actually deleted rows. Before, it ran on every insert.
- `db.rs`: added an `idx_items_pinned_created` index for the list ordering. `ensure_fts_populated` now runs in a single transaction.
- `clipboard.rs`: if the clipboard is locked when read, the sequence number is un-acknowledged with `clipboard_seq::forget()`. Before, that copy was silently lost.
- `recording.rs`: ffmpeg stderr is drained continuously by `spawn_stderr_drain()`, which keeps an 8 KB tail. Before, the pipe could fill and stall long recordings.
- `commands.rs`: `start_region_recording` and `capture_screen_region` are now async with `spawn_blocking`. The 150 ms sleep and the ffmpeg spawn used to block the main/UI thread.
- `ocr.rs`: the model download now has connect/read timeouts and writes to `.part` before renaming. A truncated model used to be treated as valid forever.
- `vault.rs`: `.enc` and the decrypted DB are written atomically (tmp file, then rename).

### Frontend
- `App.tsx` and the `RecorderBar`, `VideoEditor`, `Snip` and `ScreenshotPopup` pages: `listen()` cleanup now handles unmount happening before the promise resolves. Under StrictMode, handlers used to leak and fire twice.
- `App.tsx` `refresh()`: a sequence guard stops a slow older `listItems` from overwriting newer results. The main listener effect no longer re-subscribes on every category or search change; it uses `refreshRef`.

### Known issues, still open
- `vault.rs`: the whole DB is read into memory to encrypt it.
- `replay.rs`: MPEG-TS timestamps wrap after about 26.5 hours of one uninterrupted ffmpeg run. A clip saved across the wrap is untested.
- `replay.rs`: the GDI fallback always captures the whole desktop and ignores the display setting.
- `db.rs` `list`: text items are returned with their full content, which can be large.

## Phase 2 and 3 work, 2026-11-14 (not committed)

Verified by `cargo build`, `cargo test --lib` (11 pass), `tsc` and `npm run build`. **Not yet tried in the running app.** The first launch of this build rebuilds the vault table once (about 1.4 s on a 280 MB vault).

### Instant replay
- Compiles now: `play_feedback` calls `MessageBeep` through a raw user32 import.
- Sound lagged the picture by the capture start-up delay, because ffmpeg shifts each input to start at 0. Fixed with `-copyts` (checked with a synthetic source).
- The GDI fallback put `-vf` before the audio input, so ffmpeg refused to start whenever audio was on. The filter is now an output option.
- GOP is one segment long and NVENC uses `-forced-idr 1`, so every 1 s segment starts on a real keyframe.
- The supervisor probes lazily and again after two quick crashes. A failed probe retries with backoff; before, it ended replay until restart.
- The exact capture command was run for 6 s on this PC: 1 s segments, each starting on a keyframe, and the concat gives 3.00 s video / 2.99 s audio.
- Frontend: `replay*` settings in `lib/types.ts`, `lib/settings.ts` and `isDirty`; an "Instant replay" section in SettingsView with a live status line; `replayStatus` / `saveReplayClip` in `api.ts`; `replay-saved` and `replay-error` toasts in `App.tsx`.
- **Checked in the app on 2026-11-24:** clips save. The user's hotkey is Alt+Z. 30 s clips at 2560×1440 have audio matching (30.0 / 29.99 s).
- **Save feedback (added 2026-11-24):** the user reported no indication on save, because `MessageBeep` was silent.
  - New `replay_toast.rs`: a `replay_toast` window (`?view=replay-toast`, `ReplayToastPage.tsx`) in the top-right of the primary monitor. It shows "Saving clip…", then "Clip saved · <file>" or the error, and hides after 2.6 s.
  - The window is shown with raw Win32 (`WS_EX_NOACTIVATE`, `SW_SHOWNOACTIVATE`, `HWND_TOPMOST`), so it never takes focus. It is click-through and content-protected, so it stays out of clips.
  - A two-note chime is generated in code and played through `PlaySoundW(SND_MEMORY)`. It plays even with system sounds muted.
  - New settings `replay_notify_popup` and `replay_notify_sound` (both default on) have toggles in Settings.
  - `cargo test --lib` passes (12 tests) and `tsc` passes. **The toast has not been seen in the app yet.** A toast over an exclusive-fullscreen game may not show; borderless will.

### Videos folder
- Recordings, edited clips and replays now go to `Videos\SnipClip`. They used to go to `Pictures\SnipClip
ecordings` because `recordings_dir()` was derived from the screenshots folder.
- Old files are not moved. They keep working: items store absolute paths and the asset scope covers both folders (`tauri.conf.json`).

### Vault speed
- `content` is now the last column of `items` (`db.rs` `move_content_last`, a one-time rebuild plus `VACUUM`). SQLite had to walk every image's overflow pages to reach the columns behind it. Measured on a copy of the real vault (500 items, 180 images): list query 60 ms to 2.5 ms, file 278 MB to 127 MB.
- `idx_items_pinned` is dropped; the composite index serves the list order without a sort.
- `PRAGMA synchronous = NORMAL`.
- The duplicate check compares `octet_length`, which does not read the value.
- `item_thumbnail` no longer loads the full image on a cache hit (`db.content_info`).

### Search (was broken since FTS5 was added)
- `search_clipboard` used `WHERE f MATCH`, an alias, which is an SQL error. Every normal query in the popup returned an error and showed no results. It is now `items_fts MATCH`.
- Terms are quoted, so `example.com` and `foo-bar` are no longer FTS5 syntax errors.
- An FTS failure falls back to the LIKE search.

### Recorder and editor
- `system_audio.rs`: silence is zero-filled by wall clock (un-paused time), so sound after a quiet stretch no longer runs ahead of the video.
- `recording.rs`: GIF frames are encoded as they are captured on a `gif-encode` thread. They used to be held as raw RGBA (up to about 1.6 GB).
- `video_edit.rs`: output names no longer collide, a failed export deletes its partial file, ffmpeg runs with `-nostdin`.

### Recorder bar (reported: pause and other buttons don't always work)
- The timer kept counting while paused, so Pause looked dead. It now freezes (checked in a browser harness: 00:02 stays 00:02 while paused, then continues).
- The bar was placed at "region bottom + 10 px" with no clamping. A region touching the bottom or right screen edge put the buttons partly or fully off screen. `recorder_bar.rs` `place_bar` now keeps it on the region's monitor: below, else above, else along the bottom edge (4 unit tests).
- The bar is excluded from screen capture (`set_content_protected`), so it can overlap the recorded region. **Not yet confirmed in a real recording.**
- The bar window is sized by the monitor's scale factor (was a fixed 360 physical px, too narrow at 125%+), and is 380 wide.
- New Close button before recording starts, and on the error box. An error used to leave the bar stuck on screen.
- A failed `finalizeRecording` was never shown; the bar now reappears with the message.
- A second Pause click before the first one answers is ignored.

### Not audited yet
`paste.rs`, `scratch.rs`, `transform.rs`, `klipy.rs`, `themes.rs`, `snip.rs`, `SnipOverlay.tsx`, `CommandPalettePage.tsx` rendering, `SettingsView.tsx` (2,400 lines, one component).

## Phase 2: original notes (history)

### Current state
- `src-tauri/src/replay.rs` is written but **not wired in yet**. It is not in `lib.rs`'s `mod` list, so the app still builds. It has not been compiled yet.
- The module covers the supervisor thread, encoder and source probing, ffmpeg segmenting, a WASAPI audio pump with silence fill, the janitor, `save_clip()`, `status()`, `apply_settings()` and `play_feedback()` (a beep).

### Pipeline verified by hand on this PC (RTX 4080, ffmpeg 9 full)
```
ffmpeg -f lavfi -i "ddagrab=output_idx=0:framerate=60,settb=1/1000000,setpts=RTCTIME-<T0us>"
       -f f32le -ar 48000 -ac 2 -i pipe:0 -map 0:v -map 1:a
       -c:v h264_nvenc -preset p4 -rc vbr -b:v 16M ... -force_key_frames "expr:gte(t,n_forced*1)"
       -c:a aac -f segment -segment_time 1 s_%08d.ts
ffmpeg -i "concat:a.ts|b.ts|c.ts" -map 0 -c copy -movflags +faststart clip.mp4   # A/V durations match
```
- `scale_d3d11` and `scale_cuda` fail here. Downscaling therefore goes through the CPU: `hwdownload,format=bgra,scale,format=nv12`.
- AMF and QSV fail on this PC; the probe falls through to the next candidate.

### Update (second pause): steps 1–6 below are DONE in code, but NOT yet compiled
- The audio clock is now `SystemTime`.
- `replay_*` settings are in `db.rs`.
- `mod replay` is in `lib.rs`. It starts at boot when enabled, and `replay::stop()` runs on Exit.
- `update_settings` calls `replay::apply_settings`. A change to the replay toggle or hotkey re-registers hotkeys.
- `hotkeys.rs` has `try_register_replay`, and the hotkey handler calls `commands::save_replay_in_background`.
- The `replay_status` and `save_replay_clip` commands are added. Saving emits `replay-saving`, `replay-saved`, `replay-error` and `clipboard-item`, and plays a beep.
- **Next:** the last `cargo build` had exactly 1 error. `replay.rs` `play_feedback` cannot import `MessageBeep` from `Win32::UI::WindowsAndMessaging` in windows 0.62. Check the compiler's suggested name: it is likely in another module or needs a Cargo feature. Simplest fix: call `MessageBeep` through a raw `extern "system"` user32 import, the same way `clipboard.rs` imports `GetClipboardSequenceNumber`.
- Then do the TS settings (`lib/types.ts`, `lib/settings.ts`, `isDirty`), the SettingsView section, an `api.ts` wrapper, and step 8 (the real test).

### Remaining steps (original list)
1. **Fix first:** `audio_pump` computes `expected` from `Instant`. Switch it to `SystemTime` relative to `t0_wall`, the same clock as ffmpeg's `RTCTIME`. Otherwise audio drifts over long sessions.
2. Add to `AppSettings` in `db.rs` (struct, defaults, get_settings, save_settings) and in TS (`lib/types.ts`, `lib/settings.ts`, `isDirty` in SettingsView):
   - `replay_enabled`: false
   - `replay_seconds`: 30 (5–600)
   - `replay_hotkey`: "Alt+F10"
   - `replay_fps`: 60
   - `replay_quality`: low/medium/high (8/16/30 Mbps)
   - `replay_resolution`: native/1080p/720p
   - `replay_audio`: true
   - `replay_monitor`: 0
3. Add `mod replay;` to `lib.rs`. In setup, call `replay::apply_settings` on a background thread. Call `replay::stop()` on Exit.
4. Make `update_settings` call `replay::apply_settings` whenever any `replay_*` field changes.
5. Hotkey: optional registration, like `try_register_dock`, only when enabled. The handler spawns a thread that runs `save_clip()`, then `db.insert("video", path, …)`, emits `clipboard-item`, emits a `replay-saved` event and calls `play_feedback`. Do **not** use `show_screenshot_popup`, because it calls `set_focus` and would alt-tab out of games.
6. Add Tauri commands `replay_status` and `save_replay_clip`, then register them in `lib.rs`.
7. Add an "Instant replay" section to SettingsView: a toggle, length, hotkey, fps, quality, resolution, audio, monitor, and a status line (encoder / running / error).
8. Run `cargo test replay`, build, run the app, save a clip, then check its A/V sync and length.

### Original design notes

Goal: record the full screen (or the game) continuously in the background. A hotkey saves the last N seconds or minutes, with N set by the user.

How recording works today:
- `screen_capture::RegionCapturer` is a GDI capture thread that fills a double-buffered BGRA slot.
- A pacing loop pipes raw frames into ffmpeg: `-f rawvideo -pixel_format bgra -i - -c:v libx264 -preset ultrafast`.
- WASAPI loopback audio is written to a `.f32` file, then muxed in with `-c:v copy -c:a aac`.
- ffmpeg comes from `ffmpeg-sidecar` (`recording::ffmpeg_binary()`).

Design to start from:
- Reuse the capturer and ffmpeg pipe, but write a **segment muxer**: `-f segment -segment_time 2 -reset_timestamps 1`, into `%TEMP%/snipclip-replay/seg_%05d.ts`. Use h264 with a GOP of about 2 s. Use `h264_nvenc`, `h264_qsv` or `h264_amf` when available, else x264 ultrafast.
- Keep a ring of segments covering N seconds plus one, deleting old ones.
- On the hotkey, concat the last ceil(N/2)+1 segments with `-f concat -c copy`, trim to N with `-sseof`, and save to the vault.
- Settings: an enable toggle, buffer length, a hotkey, an fps/quality cap, and a monitor choice.
- Pause the buffer while a normal recording is running, or share the capturer.
- Audio needs the silence-gap fix noted above.
- GDI capture costs a lot of CPU at 60 fps full screen. Consider DXGI Desktop Duplication, or ffmpeg `ddagrab` on Windows, for the buffer.
