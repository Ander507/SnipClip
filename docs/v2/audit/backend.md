# SnipClip v1.8.1 backend audit (commit 2fc1955)

Method: source read end to end for lib, db, clipboard, vault, commands, paste, hotkeys, themes, translate, klipy, apps, math, status, scratch, transform, plus the capability file, tauri.conf.json, hooks.nsh and release.yml. Callers in `src/` and the locked dependency sources (tauri 2.11.5, tao 0.35.3, arboard 3.6.1, libsqlite3-sys 0.30.1, tauri-plugin-updater 2.10.1) were checked where a finding depends on them. The app was not run.

- **CONFIRMED** = traced by reading. "+ reproduced" = the SQLite/Windows behaviour was also reproduced on this PC with throwaway databases (Python sqlite3 3.43.1; scripts `sq/t.py`, `sq/t2.py` beside this report). That is not a test of SnipClip itself.
- **SUSPECTED** = needs the runtime test named in the finding.
- Paths are relative to `src-tauri/src/` unless stated.

## Critical

### B1. The password-protected library is never locked: the plaintext DB survives every quit
- **Status:** CONFIRMED + reproduced
- **Where:** `lib.rs:355-368`, `vault.rs:203-220`, `vault.rs:234-238`, `lib.rs:170`
- **What goes wrong:** On exit the app checkpoints, writes `snipclip.db.enc`, then calls `wipe_plain_db`. The SQLite connection is still open (it lives in managed state). SQLite opens files on Windows without `FILE_SHARE_DELETE` (`sqlite3.c:51817`), so all three deletes fail with error 32. The errors are discarded with `let _ =`.
- On the next launch the plain DB exists, so `at_rest_locked` is false and no password is asked. That run has no session key, so it does not re-encrypt either. `.enc` goes stale while Settings still shows a password as set.
- The unit test passes only because it uses a plain file with no open connection.
- **Reproduce:** set a password, quit from the tray, look in the app data folder: `snipclip.db` is still there. Relaunch: no prompt.
- **Fix:** close the connection first (hold `Option<Connection>`, take and close it), stop the monitor and join it, then encrypt, verify, and delete. Treat a failed delete as an error and record it for the next launch. Longer term use page-level encryption (SQLCipher or equivalent) so plaintext never reaches disk. Add an integration test with a live `Database`.

### B2. "Export vault" always fails, so there is no working backup
- **Status:** CONFIRMED
- **Where:** `commands.rs:1076-1096`; caller `src/components/SettingsView.tsx:844-851`
- **What goes wrong:** The UI uses a *save* dialog and passes a file path (`...\snipclip-vault-2026-12-28.db`). The command treats it as a folder and copies to `<that file>\snipclip.db`. The parent does not exist, so `fs::copy` returns "failed to copy snipclip.db: the system cannot find the path".
- **Reproduce:** Settings > Export vault > Save.
- **Fix:** write one self-contained file at the chosen path with `VACUUM INTO` or the SQLite backup API, under the DB lock, to a temp name, then `integrity_check` and rename. See B5 for the second fault in the same function.

### B3. "Import vault" can destroy the current library
- **Status:** CONFIRMED + reproduced
- **Where:** `lib.rs:156-168`, `commands.rs:1100-1114`
- **What goes wrong:** On launch the staged file is renamed over `snipclip.db`. Three faults combine:
  1. The old `snipclip.db-wal` and `-shm` are left in place. The app exits without closing SQLite, so a WAL normally remains (only a run with a session key truncates it). SQLite then replays the old WAL over the imported file. Test results: one case gave `database disk image is malformed`; another silently restored the old rows and lost every imported row.
  2. The current library is overwritten with no backup, and the UI gives no "this replaces everything" warning.
  3. The file is never validated. An encrypted or unrelated file with a `.db` name becomes `snipclip.db`; `Database::open` fails ("file is not a database") and the app stops starting (B4).
- The encrypted branch is dead code: the staged name is always `snipclip.db.import`, so `ends_with(".db.enc")` is never true. The file picker also only offers `*.db`, so an encrypted backup cannot be restored.
- **Reproduce:** copy a few items, import another vault, restart.
- **Fix:** validate when staging (header, `integrity_check`, schema version); detect the encrypted format by a magic header and ask for its password; on launch move the current db/wal/shm into a timestamped backup folder first; roll back if the open fails.

## High

### B4. A damaged or unreadable DB stops the app from starting, with no message and no recovery
- **Status:** CONFIRMED
- **Where:** `lib.rs:184-190`, `db.rs:521-535`; tauri `app.rs:1425` panics on a setup error
- **What goes wrong:** Any open or migration error is returned from `setup`, which panics. Release builds have no console, so the user sees nothing.
- **Reproduce:** on a test profile, replace `snipclip.db` with random bytes and launch.
- **Fix:** catch the error, keep the bad file aside, offer "restore backup / start fresh / open folder". Keep rotating automatic backups.

### B5. Backup content would be stale or torn once B2 is fixed
- **Status:** CONFIRMED (logic)
- **Where:** `commands.rs:1082-1093`
- **What goes wrong:** If `.enc` exists it is exported instead of the live DB. `.enc` exists from the moment a password is set, and because of B1 it stays behind, so the backup is a snapshot from the last encrypt and misses everything since. Without `.enc`, db, wal and shm are copied one after another with no lock, so a concurrent insert or checkpoint gives an inconsistent set.
- **Fix:** as B2; always export the live DB and encrypt that snapshot if a password is set.

### B6. The AES key is stored in the settings table and sent to every window
- **Status:** CONFIRMED
- **Where:** `vault.rs:41-63`, `commands.rs:1201-1217`, `db.rs:1121-1127`, `commands.rs:922-938`
- **What goes wrong:** `hash_password` and `derive_key` are the same Argon2id call with the same parameters. `set_vault_password` uses the same salt for both. So `vault_password_hash` *is* the encryption key, stored as JSON in the DB. The plaintext DB stays on disk (B1), so anyone who can read it can decrypt `.enc` without the password. `get_settings` also returns it to all webviews, and `update_settings` accepts it back from them.
- The value is never used to check a password; it only drives the UI state.
- **Fix:** delete the stored hash (GCM already authenticates the password) and keep a boolean. Migrate by erasing the setting and re-keying with a new salt. Never put key material in `AppSettings`.

### B7. Clips marked private by other apps are recorded
- **Status:** CONFIRMED
- **Where:** `clipboard.rs:340-359`, `579-598`; no reference to the formats anywhere in the source
- **What goes wrong:** The monitor never checks `ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory` or `Clipboard Viewer Ignore`. Password managers that set these flags still have their secrets stored in plaintext, indexed in FTS, and sent to a third party if auto-translate is on (B10). The ignore list is empty by default.
- SnipClip also does not set these formats when it writes to the clipboard itself.
- **Reproduce:** put text plus the exclude format on the clipboard from a small test program, or copy a password from KeePass.
- **Fix:** check the three formats before reading any data (`CanIncludeInClipboardHistory` = DWORD 0 means skip). Ship default ignore entries for common password managers.

### B8. Copies are lost because the clipboard is polled
- **Status:** CONFIRMED
- **Where:** `clipboard.rs:73-79`, `543-601`
- **What goes wrong:** The sequence number is polled every 400 ms with the window visible and every 1500 ms when hidden or minimised, which is the normal state. Only the latest content is read, so of two copies inside one interval the first is lost.
- **Reproduce:** with SnipClip in the tray, copy A then B within a second. Usually only B is stored.
- **Fix:** message-only window with `AddClipboardFormatListener`, a capture thread that reads immediately, and a queue for encoding and storage. This also removes the idle wake-ups.

### B9. A busy clipboard silently drops the copy; the retry path cannot run on Windows
- **Status:** CONFIRMED by reading; timing needs a runtime test (hold the clipboard open for 100 ms from another process right after a copy)
- **Where:** `clipboard.rs:350-358`, `574-584`
- **What goes wrong:** The read closure uses `.ok()` on both reads and always returns `Ok`. On Windows `Clipboard::new()` cannot fail; opening happens inside each get and returns `ClipboardOccupied` after about 30 ms of retries. The result is `Ok((None, None))`. `changed()` has already acknowledged the sequence number, so `forget()` never runs and the clip is gone.
- **Fix:** separate `ContentNotAvailable` from `ClipboardOccupied`, retry with backoff, and acknowledge the sequence only after a successful read.

### B10. Auto-translate sends clipboard text to a third party and blocks capture
- **Status:** CONFIRMED (feature is off by default)
- **Where:** `translate.rs:94-143`, `clipboard.rs:361-394`
- **What goes wrong:** When enabled, every plain-text copy that passes the filter is sent to `api.mymemory.translated.net` in a GET query string. Passwords, tokens and personal text are not filtered. The README says "Nothing leaves the machine".
- The call is synchronous on the monitor thread (2 s connect, 4 s per read, DNS not covered). The clip is stored only after it returns, and copies made meanwhile are lost (B8).
- Only the first 450 characters are translated, with no truncation notice.
- **Fix:** store first, translate afterwards in a worker. Skip secret-looking and private-marked content, use POST if the provider allows it, name the provider next to the toggle, and correct the README.

### B11. Several exits leave a password-protected library unencrypted by design
- **Status:** CONFIRMED (independent of B1)
- **Where:** `vault.rs:241-255`, `windows/hooks.nsh:4,9`, updater `updater.rs:865`
- **What goes wrong:** Unlocking deletes `.enc` and leaves only the plaintext DB. Encryption happens only in `RunEvent::Exit`. That event does not run after a crash, a `taskkill /F` (which the installer itself uses), or an in-app update (the plugin calls `std::process::exit(0)`; its hook only does tray/window cleanup). After any of these the library opens with no password. There is also no lock-now or idle lock.
- Windows sign-out does reach the exit handler (tao handles `WM_ENDSESSION`), but whether a large encrypt finishes in time is SUSPECTED; test with a vault of several hundred MB.
- **Fix:** encrypted storage at page level. Until then: keep `.enc`, add an updater `on_before_exit` hook, a graceful quit request before taskkill, and a dirty marker that forces the password prompt on the next launch.

### B12. Nothing prevents two copies running at once
- **Status:** CONFIRMED (no single-instance plugin or mutex in `Cargo.toml` or `lib.rs`); effects SUSPECTED until run
- **Where:** `lib.rs:39-46`
- **What goes wrong:** The app hides to the tray, so starting it again from the Start menu opens a second process: two monitors, two trays, failed hotkeys, two replay encoders, and both writing the same DB. For the vault it is a data-loss path once B1 is fixed: one instance encrypts and deletes while the other is still writing.
- **Reproduce:** launch with autostart, then launch from the Start menu.
- **Fix:** `tauri-plugin-single-instance` registered first; show the existing window. Add a lock file for the data folder.

## Medium

### B13. Every screenshot and saved recording is stored twice
- **Status:** CONFIRMED by reading; confirm at runtime by taking one screenshot and waiting 3 s
- **Where:** `commands.rs:1320` (screenshot), `1482` (recording), also `572`, `647`, `1135`, `1163`; `clipboard.rs:561-577`
- **What goes wrong:** These writes are not wrapped in `ignore_own_writes`. The 800 to 1200 ms suppression only delays the monitor; it does not acknowledge the sequence number. When it expires the monitor stores our own write. Dedupe compares `content_type`, so a "screenshot" gets a second "image" row, and a recording gets a "text" row holding its file path. Each duplicate also uses up a history slot.
- **Fix:** do the acknowledgement inside the write functions, and tag our writes with a private clipboard format that the monitor ignores.

### B14. A repeated identical screenshot fails and is not copied
- **Status:** CONFIRMED
- **Where:** `commands.rs:1300-1302`, `db.rs:1326-1328`
- **What goes wrong:** Insert returns `Err("duplicate")` if one of the last 8 rows matches. `finalize_screenshot` uses `?` before the clipboard write and file save, so the second identical snip gives an error and nothing on the clipboard. `save_processed_recording` has the same shape (new entries).
- **Fix:** return the existing row (and move it to the top) instead of an error.

### B15. Any script in any window can write, read and delete arbitrary files
- **Status:** CONFIRMED (needs a script injection first; none found, and no `dangerouslySetInnerHTML` is used)
- **Where:** `commands.rs:641` + `snip.rs:321` (write any decoded bytes to any path, e.g. the Startup folder), `1515` + `video_edit.rs:230` (delete any file), `1452` `discard_input` (delete), `1100` (read any file into app data), `1621`, `1141`, `1429`; `tauri.conf.json` `csp: null`; `capabilities/default.json`
- **What goes wrong:** No path checks, no CSP, and one capability shared by eight windows. The app displays untrusted clipboard content and remote GIF images, so one rendering bug would become code execution.
- `fs:default` also grants read access to the app data folder, including the DB. The frontend does not use the fs, shell or clipboard-manager JS plugins at all.
- **Fix:** set a strict CSP; choose paths in Rust-side dialogs (as `themes.rs:330` already does); limit deletes to the recordings folder; one capability per window; drop the unused plugins.

### B16. History is capped at 1000 items and the storage design will not reach 100k
- **Status:** CONFIRMED (code); timings at 100k SUSPECTED, need a benchmark
- **Where:** `db.rs:309-311`, `1351-1370`, `1478-1488`, `398-458` in `clipboard.rs`
- **What goes wrong:**
  - `max_history` is clamped to 50-1000 (default 500), so old unpinned clips are deleted.
  - Images are stored as base64 text inside the main table: 33% larger, and passed whole through SQLite, Rust and IPC.
  - Main library search is `LIKE '%q%'` over all content, not FTS. FTS is only used by the popup.
  - Once at the cap, each insert runs an `OFFSET` trim and a `NOT IN` scan of the whole FTS table.
  - Listing has a limit but no paging cursor.
- **Fix:** store image blobs as files or in a separate table keyed by hash, FTS for both searches (trigram for substrings), keyset paging, delete FTS rows by id or trigger, cap by size and age rather than only count.

### B17. Search returns unrelated images
- **Status:** CONFIRMED
- **Where:** `db.rs:1480`
- **What goes wrong:** `preview LIKE` also covers images, whose preview is a base64 thumbnail. Searching "png", "image" or "data" matches every image, and short queries match by chance.
- **Fix:** exclude `data:` previews from text search.

### B18. Popup search hides substring matches
- **Status:** CONFIRMED
- **Where:** `db.rs:1513-1524`
- **What goes wrong:** The LIKE fallback runs only when FTS returns nothing. Searching "clip" returns "clip ..." rows but not "SnipClip" if any prefix match exists.
- **Fix:** trigram FTS, or merge both result sets.

### B19. Deleted and cleared clips stay recoverable on disk
- **Status:** CONFIRMED + reproduced (deleted text still in the file after a checkpoint)
- **Where:** `db.rs:1631-1716`
- **What goes wrong:** `secure_delete` is off and nothing runs `VACUUM` after a clear, so "Clear history" leaves readable secrets in free pages and never shrinks the file. WAL size is not capped either.
- **Fix:** `PRAGMA secure_delete=ON`, `auto_vacuum=INCREMENTAL` with a small idle step, `journal_size_limit`, checkpoint after a clear. FTS5 needs its own `secure-delete` option.

### B20. No schema version and no backup before migration
- **Status:** CONFIRMED
- **Where:** `db.rs:555-665`
- **What goes wrong:** Migrations are "try ALTER, ignore every error", with no `user_version`. An older build opening a newer DB is not detected. The table rebuild is transactional (good) but takes no backup and briefly needs about twice the disk space.
- **Fix:** numbered migrations on `user_version`, a pre-migration copy, and refusal to open newer schemas.

### B21. Auto-clear only runs at startup
- **Status:** CONFIRMED
- **Where:** `lib.rs:216-221`, `db.rs:1218-1263`
- **What goes wrong:** Daily and weekly clearing never fires while the app stays in the tray. "On reboot" relies on `GetTickCount64`, which is expected to keep counting through a Fast Startup shutdown, so a normal shut down and power on may not count as a reboot (SUSPECTED; test on a PC with Fast Startup on).
- **Fix:** hourly check, and use the boot event or session id.

### B22. Slow work runs on the UI thread
- **Status:** CONFIRMED
- **Where:** sync commands in `commands.rs`: `30`, `40`, `157-209`, `260`, `942`, `1076`, `1169`, `1232`, `1291`
- **What goes wrong:** Tauri runs non-async commands on the main thread. Search, Argon2, whole-file encrypt/decrypt, PNG decode and multi-clip paste (up to about 0.5 s per clip of sleeps) all freeze every window. They also wait on the single DB mutex, which the monitor holds while writing multi-MB images.
- **Fix:** make them async with `spawn_blocking`; use a separate read connection (WAL allows it).

### B23. Whole-file vault writes are not flushed before the other copy is deleted
- **Status:** SUSPECTED (needs a power-cut test in a VM)
- **Where:** `vault.rs:223-232`, `196-198`, `248-252`
- **What goes wrong:** `write_atomic` has no `sync_all`, then the only other copy is deleted. A power cut can leave a renamed file with missing contents. `decrypt_vault` deletes `.enc` before the DB has been opened successfully. On exit a failed checkpoint is ignored, and an insert between checkpoint and read would be lost. The last two are masked today by B1 and become live when it is fixed.
- **Fix:** `sync_all`, write-through rename, re-read and verify before deleting, keep one previous `.enc`.

### B24. While locked, the app uses a throwaway DB and default settings
- **Status:** CONFIRMED by reading; currently hard to reach because of B1
- **Where:** `lib.rs:171-182`, `231`, `244`, `368`; `commands.rs:1232-1268`; `App.tsx:1547`
- **What goes wrong:** The monitor stores new clips in plaintext `snipclip.unlocking.db`; they are discarded on unlock. The ignore list, auto-translate, hotkeys and replay are read from this empty DB and `unlock_vault` never reloads them, so **after unlocking, ignored apps are recorded** until settings are saved. The placeholder's `-wal` is not deleted, so the next placeholder can replay old data. "Cancel" on the prompt opens the app on the placeholder.
- **Fix:** no capture while locked (or an encrypted queue), and one `apply_settings` function used by startup, save and unlock.

### B25. One taken hotkey blocks saving all settings
- **Status:** CONFIRMED
- **Where:** `commands.rs:960-968`, `hotkeys.rs:350-390`
- **What goes wrong:** If any of the hotkeys changed and any key in the set cannot be registered, the whole save returns an error. This includes the fixed `Alt+C`, which the user cannot change or turn off. If another app owns Alt+C, no hotkey can ever be changed.
- Startup conflicts are only sent as an event, possibly before the UI is listening (SUSPECTED).
- **Fix:** register per key, save everything else, keep failures in state, make the popup key configurable.

### B26. The foreground tracker wakes the UI thread about 34 times a second, forever
- **Status:** CONFIRMED (code path); CPU cost needs measuring
- **Where:** `paste.rs:80-93`, `113-141`, `290-308`
- **What goes wrong:** Every 175 ms it checks the foreground window, and for another app's window it asks for the `hwnd` of six SnipClip windows. Each call is a round trip to the main thread. It runs even though direct paste is off by default. The process id check on the same line already covers all of them.
- **Fix:** `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)`, or just capture when our window opens; drop the six lookups.

### B27. Paste can land in the wrong window or report false success
- **Status:** SUSPECTED (test: paste into an elevated Notepad; switch windows during a multi-clip paste)
- **Where:** `paste.rs:741-790`, `616-657`, `905`
- **What goes wrong:** After `SetForegroundWindow` the code never checks that the target really is in front, and does not re-check between clips. Windows blocks input to elevated apps without a clear error, so "pasted" may be shown when nothing happened. The user's previous clipboard is not restored after a paste.
- **Fix:** verify `GetForegroundWindow` before each send, stop if it changed, detect elevated targets, offer clipboard restore.

### B28. Rich formats and files are not captured
- **Status:** CONFIRMED
- **Where:** `clipboard.rs:340-359`
- **What goes wrong:** Only Unicode text and bitmaps are read. HTML, RTF and copied files are lost, so pasting from history always loses formatting. Copies that carry both text and an image (such as spreadsheet cells) make two rows. There is no size limit on captured text or images.
- **Fix:** store a set of formats per clip, treat it as one item, add a size cap.

### B29. No CI apart from releases, and releases publish untested
- **Status:** CONFIRMED
- **Where:** `.github/workflows/release.yml`
- **What goes wrong:** No workflow runs on push or PR. The tag build runs no tests or lint and publishes immediately (`releaseDraft: false`), making it live for the updater. Actions use moving tags (`@v1`, `@v4`, `@stable`) in the job that holds the signing key. The tag is not compared with the app version, and the release notes for 1.8.1 are hard-coded.
- **Fix:** a CI workflow with tests, clippy and tsc; draft release plus smoke test; pin actions to commit SHAs; check tag = version.

## Low

| ID | Status | Where | Problem | Fix |
|---|---|---|---|---|
| B30 | CONFIRMED | `paste.rs:666-673` vs `commands.rs:444-451` | Pasting a translated clip pastes translation + separator + original; copying it gives only the translation | Share one helper |
| B31 | CONFIRMED | `clipboard.rs:870-882` | If the clipboard has no owner window, the foreground app is used, up to 1.5 s later: wrong source app, and an ignored app's copy can be stored. Data is also read before the owner is looked up | Capture owner on the event; treat unknown as unknown; re-check sequence |
| B32 | CONFIRMED | `db.rs:1316-1328`, `clipboard.rs:413` | Dedupe checks only the last 8 rows; re-copying an old clip is dropped or duplicated, never moved to the top | Content hash + bump |
| B33 | CONFIRMED | `commands.rs:1194-1199` | Removing the password does not ask for the current one | Ask for it |
| B34 | CONFIRMED | `vault.rs:26-31`, `204-208` | Session key is copied and never zeroised; the file format has no magic, version or KDF parameters, so parameters cannot be raised later | `zeroize`; versioned header, authenticated as AAD |
| B35 | CONFIRMED | `db.rs:1048-1208`, `850-1046` | Settings save is about 45 separate commits (a crash leaves a mix); load is about 45 queries | One transaction, one query |
| B36 | CONFIRMED | `themes.rs:242-248` | An imported theme may have an `http(s)` background, which loads from a remote server and reveals the user's IP | Allow only data URLs or local names |
| B37 | CONFIRMED | `SettingsView.tsx:159`, `hotkeys.rs:51` | The Windows key is recorded as Control, so Win+J registers Ctrl+J | Reject or support Win properly |
| B38 | CONFIRMED | `db.rs:1650-1657` | Editing text that starts with a URL turns it into a "link", unlike capture rules | Reuse `classify_text` |
| B39 | CONFIRMED | `klipy.rs:57-68`, `99-107` | GIF tab sends search terms, IP and a permanent per-install id to KLIPY; not disclosed in the README | Disclose; allow id reset |
| B40 | CONFIRMED | `scratch.rs` (574 lines), `clipboard.rs:821`, plugins in B15 | Dead code: `scratch` is only declared, never used | Remove |
| B41 | SUSPECTED | `release.yml:371`, `hooks.nsh` | Both MSI and NSIS ship; an update might install the other type beside the first. MSI has no close-app hook and may leave the autostart entry. Test: install each, update, uninstall | Ship one installer type or verify `latest.json` per type |
| B42 | CONFIRMED | `hooks.nsh:4` | `taskkill /F /T` also kills ffmpeg, so an active recording may be cut off during an update | Ask the app to quit first |

## Checked and fine
- **Encryption basics:** AES-256-GCM, a new random 96-bit nonce per write, 16-byte random salt, Argon2id 32 MiB / t=2 / p=1 (above the usual 19 MiB minimum). GCM rejects wrong passwords, so there is no password-compare timing issue. A wrong password leaves `.enc` intact.
- **Updater:** updates need a valid minisign signature, the endpoint is HTTPS, and no private key is in the repo's tracked files as far as `.gitignore` and the workflow show. Git history was not scanned for secrets.
- **SQL:** all values are bound; LIKE input is escaped; FTS terms are quoted.
- **Locks:** no deadlock found. The DB mutex is not taken twice on one thread, and `reopen` swaps the connection under the lock.
- **Threads:** the monitor and tracker start once each; no leak found in this area.
- **Panics:** no input-reachable panic found in transform, math, hotkey parsing or URL handling; string slicing respects character boundaries.
- **Table rebuild migration:** transactional with rollback, and tested.
- **`open_url`:** http(s) only. **GIF download:** host allow-list, re-checked after redirect, 25 MB cap, path containment. **Theme ids:** validated.
- **Logging:** only error text goes to stderr; no clip content is logged.
- **Uninstall:** Tauri's NSIS template removes the autostart entry and offers to delete app data. App data is otherwise kept, which is right for upgrades.
- **Pinned items:** never trimmed or auto-cleared.

## Feature inventory (v1.8.1)

| Feature | Today | How |
|---|---|---|
| Folders | No | - |
| Tags | No | - |
| Favourites | Partly | A single pin flag (`is_pinned`); pins sort first and survive trimming |
| Collections | No | Fixed tabs by content type only |
| Expiring clips | No | - |
| Plain-text paste | Yes, effectively always | Only plain text is stored. The "Plain text" transform also strips zero-width and control characters |
| Transforms | Yes | 21, with suggestions and preview (`transform.rs`) |
| Sequential paste / queue | Partly | Multi-select, merged or separated by Tab/Enter (`paste_items`). No copy queue or paste-next key. Needs direct paste on (off by default) |
| Snippets / text expansion | No | Pinned clips are the nearest thing |
| Dedupe | Partly | Last 8 rows, same type and content; no move-to-top |
| QR | No | - |
| Encrypted backup | No | Export fails (B2) and `.enc` cannot be imported (B3) |
| Retention controls | Partly | Item count 50-1000; clear never / on reboot / daily / weekly, checked only at startup (B21) |
| App ignore list | Yes | By process name, 32 entries max |
| Source app, usage count | Yes | `source_app`, `use_count`, `last_used_at` |

## Suggested order
1. B2, B3, B4, B20: a safe backup, restore and recovery path before anything else touches user data.
2. B1, B6, B11, B23, B24 together. Fixing B1 alone exposes B12 and B23.
3. B12, B7, B8, B9, B13: rebuild the capture pipeline around a listener.
4. B15 and B29, then storage and search (B16-B19).
