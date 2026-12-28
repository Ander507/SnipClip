# SnipClip v1.8.1 - capture / replay / recording / OCR / editor audit

Method: read-only trace of the source at `v2` = 2fc1955, plus the vendored crates (`ffmpeg-sidecar 2.5.2`, `tauri-plugin-updater 2.10.1`, `xcap 0.0.14`). The app was not run. Where "bench" is noted, the exact ffmpeg behaviour was checked with synthetic sources on ffmpeg 9.0 in a scratch folder; no screen content was captured.

Status words: **CONFIRMED** = traced by reading (bench = also reproduced with ffmpeg alone). **SUSPECTED** = needs the runtime test named. Some findings have a confirmed defect with a suspected trigger; that is stated. Rust paths are relative to `src-tauri/src/`.

---

## 1. Current pipelines

### 1.1 Obtaining ffmpeg
`recording.rs:188 ffmpeg_binary()` -> `ffmpeg_sidecar::download::auto_download()`, result cached for the process in a `OnceLock` (errors too). Order: `ffmpeg.exe` beside `snipclip.exe`, else `ffmpeg` through PATH; "installed" means `-version` exits 0. If neither exists it downloads `https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip` into the exe directory and unpacks it. Triggered at every app start (`lib.rs:146 prewarm_encoder`), even for clipboard-only users.

### 1.2 Instant replay (`replay.rs`)
Settings (`db.rs:225-300`, `replay.rs:36-83`):

| Setting | Range | Default |
|---|---|---|
| enabled | on/off | off |
| seconds | clamp 5-600 (UI 15/30/60/120/180/300/600) | 30 |
| fps | 30 or 60 only | 60 |
| quality | low 8 / medium 16 / high 30 Mbit/s; maxrate 1.5x, bufsize 2x | medium |
| resolution | native / 1080p / 720p | native |
| audio | default render device loopback | on |
| monitor | 0-15 (UI offers a fixed 0-3) | 0 |
| hotkey | | Alt+F10 |
| toast / chime | | on / on |

A supervisor thread owns one long-lived ffmpeg child. Probe (`:591`) tries, in order, DdaGrab x {h264_nvenc, h264_amf, h264_qsv, libx264}, then GdiGrab x the same four. Each candidate really encodes 3 frames to `-f null -`; first exit code 0 wins.

Capture command, cwd `%TEMP%\snipclip-replay` (native res, NVENC/AMF, audio on):

```
ffmpeg -hide_banner -loglevel error
 -f lavfi -i "ddagrab=output_idx=<M>:framerate=<30|60>:draw_mouse=1,settb=1/1000000,setpts=RTCTIME-<T0us>"
 -thread_queue_size 1024 -f f32le -ar 48000 -ac 2 -i pipe:0 -map 0:v -map 1:a
 -copyts
 -c:v h264_nvenc -preset p4 -rc vbr -forced-idr 1
 -b:v 16M -maxrate 24M -bufsize 32M -g <fps> -force_key_frames expr:gte(t,n_forced*1)
 -c:a aac -b:a 160k
 -f segment -segment_time 1 -segment_format mpegts -segment_start_number <N> s_%08d.ts
```

Variants:
- **amf** `-quality speed -rc vbr_peak`; **qsv** `-preset veryfast`; **libx264** `-preset ultrafast`.
- QSV, x264, or *any* scaling: `,hwdownload,format=bgra[,scale=-2:<H>:flags=fast_bilinear],format=nv12` is appended to the graph (GPU -> RAM -> CPU colour conversion, then re-upload for hardware encoders).
- **GDI fallback**: `-f gdigrab -framerate F -draw_mouse 1 [-offset_x X -offset_y Y -video_size WxH] -i desktop` and `-vf settb=..,setpts=..[,scale=..],format=nv12`.
- **Audio off**: `-nostdin` first, no pipe input or maps, null stdin.

Zero-copy (D3D11 frames straight to the encoder) therefore applies only to ddagrab + NVENC/AMF + native resolution. Audio: WASAPI shared polling loopback (autoconvert to 48 kHz f32 stereo), 5 ms loop, padded/truncated to the wall clock from T0.

Buffer: 1 s MPEG-TS files on disk; a janitor every 2 s keeps `seconds + 4` indices; ffmpeg is restarted every 6 h with a fresh T0. Save: wait up to 2.5 s for the open segment to close, then `ffmpeg -hide_banner -loglevel error -nostdin -i "concat:s_..|s_.." -map 0 -c copy -movflags +faststart -y "Videos\SnipClip\SnipClip Replay <stamp>.mp4"`. Across a rotation: one mp4 per run, then the concat demuxer. A second `ffmpeg -i` reads the dimensions.

Disk writes at defaults: 16.16 Mbit/s = about 2.0 MB/s = 7.3 GB/h (high: 13.6 GB/h average, 20 GB/h at maxrate), all to `%TEMP%`.

### 1.3 Region recording (`recording.rs`, `screen_capture.rs`)
Always a dragged region; starts as MP4, fps 0 = monitor refresh clamped 30-60 (explicit max 60), desktop audio on. The UI has no fps, quality or encoder control.

MP4: GDI `BitBlt(SRCCOPY|CAPTUREBLT)` into a DIB section -> memcpy -> single-slot buffer swap -> paced writer -> stdin of:

```
ffmpeg -y -f rawvideo -pixel_format bgra -video_size WxH -framerate F -i -
       -c:v libx264 -preset ultrafast -pix_fmt yuv420p -movflags +faststart <out>
```
No CRF/bitrate (x264 default CRF 23), no GOP (default 250), no colour tags. **No hardware encoder is ever tried here.** Audio goes to `SnipClip_<stamp>.audio.f32` (384 kB/s = 1.38 GB/h, uncompressed, in Videos), and after Stop: `ffmpeg -y -i <video> -f f32le -ar 48000 -ac 2 -i <audio> -c:v copy -c:a aac -b:a 192k -af apad -shortest -movflags +faststart <out>`.

GIF: same capture, 15 fps (max 30), BGRA->RGBA per pixel, CPU triangle downscale to 1280 px longest edge, `gif` crate quantiser speed 10, hard cap 450 frames.

### 1.4 Stills
Live translucent overlay per monitor -> hide -> sleep 150 ms -> GDI BitBlt of the region (xcap fallback) -> PNG -> base64 over IPC -> `finalize_screenshot` (base64 back, decode, thumbnail, DB, clipboard, `Pictures\SnipClip\screenshots`).

### 1.5 API per path
| Path | API | CPU readback | Colour conversion | Encoder |
|---|---|---|---|---|
| Replay native, NVENC/AMF | DXGI Desktop Duplication (ddagrab) | no | GPU | hardware H.264 |
| Replay scaled, QSV or x264 | DXGI + hwdownload | yes, full-size BGRA | CPU swscale | HW or x264 |
| Replay fallback | GDI (gdigrab) | yes | CPU | HW or x264 |
| MP4 / GIF recording | GDI BitBlt | yes + pipe | CPU | x264 / gif crate |
| Screenshot, OCR | GDI BitBlt | yes | CPU | PNG |

Windows.Graphics.Capture is not used anywhere.

---

## 2. Findings, ranked

### CRITICAL

**C1 - Closing the editor permanently deletes a new recording, with no confirmation** - CONFIRMED
`src/VideoEditorPage.tsx:88-109`, `src/components/VideoEditorModal.tsx` (Esc handler), `commands.rs:1515`, `video_edit.rs:230`
Every finished recording opens as `is_draft: true`. For a draft, Esc and the X button call `handleDiscard` -> `discard_recording` -> `fs::remove_file`. No prompt, no Recycle Bin, though a Recycle Bin helper already exists (`commands.rs:370`). Discard on an *existing* vault clip does the same: deletes the file permanently and the DB row.
Repro: record anything, stop, press Esc when the editor appears. The file is gone.
Fix: finalise and add recordings to the library on Stop; the editor works on a copy. X/Esc only close. Discard confirms and uses the Recycle Bin.

**C2 - A GIF recording can never be saved** - CONFIRMED
`src/components/VideoEditorModal.tsx` (`<video src>`, `onLoaded`, Save `disabled={busy || duration <= 0}`), `commands.rs:1393`
GIF recordings go to the same editor, which loads them in `<video>`. Chromium does not decode GIF there, so `loadedmetadata` never fires, `duration` stays 0 and Save is disabled for good. The only ways out are Discard, Esc and X, and all delete the file (C1). GIF vault items cannot be edited either.
Repro: record -> GIF -> Start -> Stop. Preview is blank, Save & Copy is greyed out.
Fix: show GIFs in `<img>` and get the duration from Rust, or save GIFs straight to the library. Add an end-to-end test for this path.

**C3 - Replay ffmpeg outlives the app and keeps recording the screen without limit** - CONFIRMED (bench)
`replay.rs:632-706`, `recording.rs:20`, `lib.rs:354-356`; updater `updater.rs:865` (2.10.1)
Children are not in a job object. Clean-up happens only in `RunEvent::Exit`. The Windows updater ends the app with `std::process::exit(0)` after its own hook, so `replay::stop()` never runs; a crash or Task Manager kill is the same. The installer hook's `taskkill /IM snipclip.exe /T` cannot find the child once the parent is gone. The video source is lavfi, so losing the audio pipe does not end the run: on the bench, with an equivalent command, closing stdin stalled output about 10 s and then segments were written indefinitely. With no janitor that is about 7 GB/h of screen footage in `%TEMP%` until logoff or a full disk. After an update the new instance also writes the same `s_%08d.ts` names in the same folder, corrupting the buffer.
Repro: enable replay, end `snipclip.exe` (not the tree) in Task Manager or install an update; `ffmpeg.exe` stays and the segment folder grows.
Fix: assign every child to a job object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`; stop capture in the updater's `on_before_exit`; use a per-session folder and reap stale ones at start.

**C4 - Any error during an MP4 recording discards the whole recording, including the good part** - CONFIRMED defect; triggers partly SUSPECTED
`recording.rs:645-653, 678-693, 709-713`, `system_audio.rs:113-122`
- Audio: when the endpoint is invalidated (USB/Bluetooth headset unplugged) the audio thread returns `Err`. Nobody notices until Stop, when `capture.finish()` fails and `encoder.abort()` deletes the video. An hour can be lost.
- Video: one failed `BitBlt` ends capture and also aborts/deletes. SUSPECTED trigger: UAC secure desktop or lock screen.
- Mux: if the post-pass fails (it needs free space for a second copy), both the video and audio intermediates are deleted.
- The UI is never told that capture stopped early; the timer keeps running until Stop.
Repro: record with audio on, unplug the default USB headset, wait, Stop -> "desktop audio capture failed", no file.
Fix: treat errors as "stop and finalise what exists"; pad silence and reopen audio (the replay pump already does); keep intermediates if muxing fails; write fragmented MP4/MKV; emit an event when capture ends on its own.

### HIGH

**C5 - Sleep/resume or a clock step breaks replay and may abort the app** - defects CONFIRMED (segment part on bench); survival of ffmpeg across sleep SUSPECTED
`replay.rs:721-756, 460, 586`
Both timelines use the settable system clock. On resume `expected` jumps by the sleep time and `vec![0u8; pad * 8]` allocates it in one go: 1.4 GB per hour asleep, 11 GB for 8 h. If Windows refuses the commit, Rust aborts the process (vault not re-encrypted, see also C3). If ffmpeg survives, `n_forced` lags by the jump, so *every* frame becomes a keyframe and its own segment until it catches up: on the bench a 60 s jump turned 6 s of video into 66 files. The janitor keeps 34 files, i.e. about 0.6 s of footage, while the UI reports a full 30 s buffer. After an 8 h jump at 60 fps that lasts 8 minutes. A backward step drops audio until the clock catches up.
Test: enable replay, sleep 1 h, resume; watch commit charge and the segment count.
Fix: use a monotonic clock (QPC) for both streams; handle `PBT_APMSUSPEND/RESUME` by stopping and starting a new run; cap padding per loop; count buffer in media time, not files.

**C6 - The buffered footage is thrown away on every capture restart** - CONFIRMED; how often is SUSPECTED
`replay.rs:319-321, 361-390, 403-410, 995`
Any unexpected ffmpeg exit calls `push_run(.., false)`, which clears `runs`. Segments from before are still on disk but can no longer be selected. While restarting (1 s backoff, then a re-probe after the second failure) saving is refused with "isn't running yet". Triggers per the code's own comments: display mode change, exclusive fullscreen switch, UAC, lock, GPU reset. So alt-tabbing out of a game right after the moment loses it.
Repro: buffer 30 s, change display resolution, save -> a clip of only the last second or two.
Fix: keep all runs in the window and join them across the gap (the multi-run join exists), and allow saving while not running.

**C7 - Replay can get stuck on the slow GDI fallback** - CONFIRMED logic; trigger SUSPECTED
`replay.rs:283-318, 361-379`
A probe during lock/UAC/exclusive fullscreen can fail all four ddagrab candidates and accept a GdiGrab one. `chosen` is reset only after two consecutive deaths, so a healthy GDI run is kept, and the 6 h rotation keeps it too. The comment at :283 says this case is handled; it is not. Result: CPU capture, and black video for exclusive fullscreen.
Test: start the app from autostart while the session is locked, unlock, check the source shown in Settings.
Fix: while on a fallback, re-probe the preferred source periodically and on session-unlock/display-change events.

**C8 - Starting a second selection makes a running recording impossible to stop** - CONFIRMED
`hotkeys.rs:459`, `commands.rs:765, 1559`, `src/RecorderBarPage.tsx showBar`, `src/components/RecordControls.tsx:115-117`
Nothing checks for an active recording. Pressing the record hotkey (which users expect to stop it) opens the overlay; dragging a region re-emits `recorder-bar-show`, which remounts `RecordControls` with `recording = false`. The bar now shows Start, which fails with "already in progress"; the status-pill Stop is ignored because `handleStop` returns when `!recording`. Only quitting ends it, and that loses the recording (C9).
Repro: start recording, press the record hotkey, drag a region.
Fix: make the hotkey toggle stop; reject `show_recorder_bar` while active; have the bar restore from `recording_status()`.

**C9 - Quitting or updating while recording leaves unmuxed files and no library entry** - CONFIRMED
`lib.rs:354-370`, `recording.rs:568-573, 700-717`
`RunEvent::Exit` stops replay but not recording. ffmpeg sees EOF and finishes `*.video.mp4` (silent), and `*.audio.f32` stays beside it at up to 1.4 GB/h. No startup recovery looks for them. Quit gives no warning.
Fix: finalise on exit, prompt on Quit/Update, recover intermediates at next start.

**C10 - Recording falls out of real time under load; sound drifts permanently** - CONFIRMED
`recording.rs:603-663`; contradicts the comment at :613 and `README.md:170`
Encoding is CPU x264 fed by raw BGRA through a pipe (885 MB/s at 1440p60, 2.0 GB/s at 4K60). When a write lags more than 4 frame intervals, `next_tick = now` skips that time without writing frames. Video becomes shorter than real time (plays fast), while audio stays on the wall clock. Each resync adds to the offset, and `-shortest` cuts the tail.
Test: `SNIPCLIP_RECORD_STATS=1`, 4K60 region under CPU load; resyncs > 0, compare duration with wall time.
Fix: timestamp frames or write duplicates to catch up; use DXGI/WGC with a hardware encoder and the same probing as replay.

**C11 - ffmpeg is downloaded silently and run without any integrity check** - CONFIRMED
`recording.rs:188-205`, `lib.rs:146`; `ffmpeg-sidecar` `download.rs`
- Unpinned "latest release" from a third-party host, HTTPS only, no hash or signature, then executed. No consent and no progress, on first start, in an app sold as privacy-first.
- Destination is the install directory. `bundle.targets = all` also builds an MSI; in Program Files the write fails, so recording and replay never work unless ffmpeg is on PATH.
- The result, including an error, is cached for the process: one offline start disables recording, replay and video export until restart. The replay supervisor also returns for good (`replay.rs:277-280`).
- Any PATH ffmpeg is accepted. No version or feature check, so a build without ddagrab silently means GDI. Anyone able to write to a PATH directory gets code execution in the app. (Rust does not search the current directory, so plain CWD hijack is not possible.)
Fix: bundle a pinned LGPL/GPL-reviewed build, or download on first use with consent to app-data, verify SHA-256, run by absolute path, retry on failure.

**C12 - Trimming keeps the removed footage in the file, and cuts are not frame accurate** - CONFIRMED (bench)
`video_edit.rs:114, 130-149`
Trim without crop uses `-ss X -i .. -t D -c copy`. Copy must start at the previous keyframe, and SnipClip recordings use GOP 250 (4.2 s at 60 fps, 8.3 s at 30). On the bench, cutting 4.0-6.0 s from a 60 fps file gave 360 packets (6 s) behind an edit list. Players that honour the edit list show 2 s; others, and anyone who inspects the file, get the 4 s the user cut away. Risky for footage trimmed to hide something. The UI says nothing.
Fix: re-encode the partial GOP (smart cut) or re-encode fully with a hardware encoder; never leave pre-roll hidden.

**C13 - Redaction leaves unredacted copies, and blur can undo a blackout** - CONFIRMED
`commands.rs:1322-1327`, `src/components/SnipOverlay.tsx:113-180, 722-752, 1072-1099`
- Every snip is written to `Pictures\SnipClip\screenshots` before editing. Redacting updates only the vault row; the original PNG stays, and the user is not told.
- Blur always samples the *original* image. A blur drawn over or overlapping a blackout repaints the blurred original on top of it, making it readable-ish again. It also erases other annotations below it.
- "Blur secrets" is a plain Gaussian blur, 4-35 px, default 16. Light blur over text is known to be recoverable; do not present it as safe for secrets.
Repro: blackout a line, then drag a blur across half of it.
Fix: draw blackouts last, sample blur from the composited canvas, use coarse mosaic plus noise or solid fill for secrets, and offer to replace the saved original.
Fine here: the blackout itself is an opaque fill in a flattened PNG and cannot be reversed.

**C14 - Mouse cursor is missing from all recordings** - CONFIRMED
`screen_capture.rs:142-164`
BitBlt does not include the cursor and nothing draws it (no `GetCursorInfo`/`DrawIconEx` anywhere). Replay does draw it, so the two features differ.
Fix: WGC or DXGI pointer data, or composite the cursor, with a toggle.

### MEDIUM

**C15 - Changing replay settings during a save destroys the save** - CONFIRMED. `replay.rs:163-168, 204-208, 235-243`. `shutdown` skips clean-up while saving, but `start` then calls `clear_segments` and deletes `save_tmp` unconditionally. The concat fails and the output is removed. Repro: 600 s buffer, press save, immediately change quality. Fix: per-session folders, or wait for the save.

**C16 - No single-instance guard; two instances delete each other's buffer** - CONFIRMED. `lib.rs:38-46`, `replay.rs:148, 207`. The folder is shared and `start` clears it. Launching the exe while the tray copy runs is enough. Fix: `tauri-plugin-single-instance` plus session folders.

**C17 - Screen footage left in %TEMP% after a crash if replay is then off** - CONFIRMED. `lib.rs:227-230`, `replay.rs:204-208`. Only `start` cleans. Up to 600 s of screen video stays. Fix: always sweep at startup.

**C18 - Replay writes about 7.3 GB/h to the system drive, with no disk checks** - CONFIRMED. `replay.rs:148, 667-677, 354-357`. 58 GB for an 8 h day at defaults. The budget is by time only; no free-space check. When the disk is full ffmpeg exits and restarts, and since the janitor needs 2 s of a live run it may never prune, so the disk stays full while the loop retries. Fix: keep encoded packets in RAM (30 s at 16 Mbit/s = 60 MB) and spill long buffers to disk with a free-space floor.

**C19 - Desktop audio does not follow the default device** - CONFIRMED by reading, quick test advised. `replay.rs:711-735`, `system_audio.rs:65-90`. The endpoint is chosen once. Switching speakers to headphones leaves the old endpoint valid, so no error occurs and the stream is silent. The comment claims "default changed" is handled; only invalidation is. Fix: `IMMNotificationClient::OnDefaultDeviceChanged`, or process loopback.

**C20 - No watchdog or timeout on ffmpeg** - CONFIRMED. `replay.rs:343-359, 617-624`. The supervisor checks only for process exit, so a stalled encoder reports "Recording" forever. Probes use `.status()` with no timeout; a hung probe blocks the supervisor, and then settings changes and Quit, which join it. Fix: require segment progress every ~3 s; time-limit probes; pass `-progress`.

**C21 - UI thread can freeze on the replay lock** - CONFIRMED. `commands.rs:1628`, `replay.rs:155-169, 171, 184`. `replay_status` is a sync command (main thread), polled every 2 s by Settings. The lock is held while `apply_settings` joins the supervisor, which can be mid-probe or inside the untimed ffmpeg download. `status.rs:50` documents this hazard and avoids it for `app_status` only. `replay::stop()` on exit has the same wait. Fix: make it async and join outside the lock.

**C22 - Capture thread spins with no pacing** - CONFIRMED. `recording.rs:522-552`. It blits as fast as GDI allows, regardless of target fps, competing with x264 and the recorded app. Measure CPU with a small region at 30 fps. Fix: wait for the frame interval or for DXGI frame events.

**C23 - Replay NVENC path fails on hybrid GPUs and multi-adapter setups** - CONFIRMED logic, needs a hybrid laptop to measure. `replay.rs:594-604, 476-479`. ddagrab runs on the default adapter. NVENC/AMF at native resolution are tried only with GPU frames; if the display hangs off the iGPU they fail and no CPU-readback variant is tried, although the dGPU encoder would work. Displays on a second adapter are unreachable by `output_idx` and fall to GDI. Fix: enumerate adapters/outputs, bind the right device, add readback/cross-adapter candidates.

**C24 - Monitor choice is a guess** - CONFIRMED. `SettingsView.tsx:1957-1967`, `replay.rs:517-524, 591-607`. The UI always lists Display 1-4. A missing index fails ddagrab and then GDI silently clamps to the *last* monitor, so the wrong screen may be recorded, more slowly. ddagrab uses DXGI order, GDI uses primary-first; they can differ (SUSPECTED per setup). Fix: list real displays with names and store a stable device path.

**C25 - Downscaling goes through the CPU** - CONFIRMED. `replay.rs:463-472`. Choosing 1080p or 720p to be lighter switches to full-size BGRA readback plus swscale (885 MB/s from 1440p60), usually heavier than native. Fix: scale on the GPU (D3D11 video processor / `scale_d3d11`).

**C26 - Untagged colour: recordings shift in HD players** - CONFIRMED (bench). `recording.rs:237-258`, `replay.rs:463-472`. RGB->YUV uses BT.601 limited and writes no matrix/range/primaries (pure green gave Y=145, the 601 value; 709 is 173; tags "unknown"). Players assume BT.709 for HD, so greens and reds shift. Replay via CPU paths has the same conversion. Replay via NVENC is fine: ffmpeg tags it `bt470bg`/`tv`. Fix: convert to and tag BT.709.

**C27 - HDR displays are not handled** - SUSPECTED. `replay.rs:476`, `screen_capture.rs`. ddagrab keeps its default 8-bit output, GDI is SDR; no tone mapping, no HDR metadata. Test on an HDR display for washed-out or clipped highlights, for both stills and replay. Fix: detect the output colour space, capture scRGB/HDR10 and tone-map or encode Main10.

**C28 - GIF recording stops silently at 450 frames** - CONFIRMED. `recording.rs:44, 431`. That is 30 s at 15 fps; the timer keeps counting until Stop. Fix: raise/remove the cap or stop visibly.

**C29 - GIF frame queue is unbounded** - CONFIRMED. `recording.rs:421-440`. The comment says long GIFs no longer sit in RAM, but `mpsc::channel` has no limit; if quantising is slower than capture, up to 450 raw frames queue (about 1.6 GB at 1280x720). Fix: `sync_channel` with a small bound and frame timestamps.

**C30 - Video to GIF export can exhaust memory** - CONFIRMED by ffmpeg design, measure to size it. `video_edit.rs:160-166`. Single-pass `split -> palettegen -> paletteuse` buffers every raw frame until the palette is ready, at full source size (`scale` has no dimensions). 30 s of 1440p = 450 x 14.7 MB = 6.6 GB. Fix: two real passes and a default width cap.

**C31 - No progress or cancel for exports; a newer recording can be dismissed by an older export** - CONFIRMED. `video_edit.rs:61-83`, `VideoEditorPage.tsx:36-40, 58-83`. ffmpeg runs to completion with no handle. A new `video-editor-open` during export resets `busy` and swaps the session; when the old export ends it sets `session = null` and hides the editor. The new draft remains on disk but not in the library. Fix: job queue with ids, `-progress`, cancel.

**C32 - Selections cannot span monitors, and leaving the window commits the drag** - CONFIRMED. `SnipSelector.tsx onMouseLeave`, `commands.rs:856-902`. One overlay window per monitor, and `onMouseLeave` finishes the selection. The backend stitching (`snip.rs:201-261`) is never reachable. Fix: one session with shared pointer capture across overlays.

**C33 - The screen is not frozen before selecting** - CONFIRMED. `commands.rs:505-528`, `SnipSelector.tsx`. Capture happens after selection, focus change and a fixed 150 ms sleep, so menus, tooltips and hover states are gone and moving content shifts. Fix: grab at hotkey time and select on the frozen frame. This also removes the 150 ms.

**C34 - Popup and editor windows ignore DPI, and the popup may be on the wrong monitor** - CONFIRMED. `screenshot_popup.rs:68-81, 140-147`, `video_editor_window.rs:10-11, 62`. Fixed 220x140 and 980x720 *physical* px: at 150% the popup is 147x93 CSS px and the editor 653x480. The popup also uses xcap's first monitor, not the primary, ignores the taskbar and takes focus. `recorder_bar.rs` and `replay_toast.rs` already do this correctly; reuse that.

**C35 - OCR from the snipper gives no feedback** - CONFIRMED. `SnipSelector.tsx` (shift branch and catch), `commands.rs:566-583`. Results and errors are written into an overlay that has already been hidden, or emitted to the hidden main window. "No text found" looks the same as success. Fix: use the toast window.

**C36 - A finalise failure loses the screenshot silently** - CONFIRMED. `commands.rs:1291-1335`, `SnipPage.tsx finish`. If the DB insert fails nothing is saved. If the clipboard is locked by another app, `?` returns before the PNG is written to Pictures (the vault row exists). The page only logs to the console. Fix: file first, then best-effort vault/clipboard, with a visible error.

**C37 - OCR models are downloaded and loaded at every start, though rarely needed** - CONFIRMED. `lib.rs:147`, `ocr.rs:9-11, 94-102`. Windows OCR is always tried first, yet both ocrs models are fetched on first run (no hash, no consent) and kept in memory permanently. Fix: load lazily; make it opt-in.

### LOW

- **C38** CONFIRMED - `commands.rs:641, 1515, 1429`: IPC accepts arbitrary paths for write, delete and ffmpeg input, with `csp: null`. Any script injection in a webview becomes file write/delete. Limit to the app's own media folders.
- **C39** CONFIRMED - `ocr.rs:157-160`: no check of `OcrEngine::MaxImageDimension`, no upscaling of small text. Language follows the Windows profile, with no choice in the UI; the ocrs fallback only suits Latin script.
- **C40** CONFIRMED - `ocr.rs:201-210`: the region is written to `%TEMP%\snipclip-ocr-*.png`; it stays if the app dies mid-OCR. Use an in-memory WinRT stream.
- **C41** CONFIRMED - `recording.rs:378, 417`: GIF delay is truncated to centiseconds (15 fps -> 60 ms vs 66 ms captured), so GIFs play about 10% fast.
- **C42** CONFIRMED - `screenshot_popup.rs:58`: one-second file names; two snips in the same second overwrite each other in Pictures.
- **C43** CONFIRMED - `recording.rs:135`, `screenshot_popup.rs:30`: `%USERPROFILE%\Videos|Pictures` instead of known-folder lookup; wrong place when OneDrive or the user has moved them.
- **C44** CONFIRMED - `video_edit.rs`, `commands.rs:1473-1488`: editing an existing clip points the row at the new file and leaves the old file on disk with no entry.
- **C45** CONFIRMED - `screen_capture.rs:114-116`: DCs leak if `CreateDIBSection` fails.
- **C46** CONFIRMED - `recording.rs:764`: the recording region is not clamped to the desktop (stills are), and a display change mid-recording is ignored: fixed coordinates keep recording whatever is there now.
- **C47** CONFIRMED - `commands.rs:1291`: `finalize_screenshot` is a sync command, so base64 + PNG decode + thumbnail + DB + clipboard run on the UI thread. Slow for 4K; measure.
- **C48** SUSPECTED - `replay.rs:460`: jittery `RTCTIME` pts mapped to a constant frame rate may drop/duplicate frames. Test with a 60 fps counter and `-stats`.
- **C49** CONFIRMED - save latency: the wait for the segment to close is up to 1 s (0.5 s average, 2.5 s limit) before two ffmpeg launches, so a finished clip in under 500 ms is not reachable with this design. The "Saving" toast is immediate.
- **C50** CONFIRMED, dead or misleading code - `SNIP_OVERLAY_OPEN` (written, never read); commands `capture_screen` and `extract_text_from_image` (API wrappers without callers); `relative`/`origin` parameters of `capture_screen_region_ex` (always false); xcap multi-monitor stitching (C32); `finalize_recording` ignores `db` and `format`; `delay == 0` branch in `delayed_snip` after a clamp to >= 500; `VideoEditorModal.handleSave` computes unused `vw`/`vh`.

---

## 3. Checked and fine
- Region maths with negative origins: per-monitor overlay origin + CSS px x that window's scale; `clamp_region_to_desktop` is i64-safe and tested; GDI replay offsets handle negative values. Window size after a cross-DPI move still deserves one mixed-DPI runtime check.
- xcap 0.0.14 monitor rects come from `DEVMODE` (physical px), consistent with BitBlt.
- 33-bit MPEG-TS wrap is avoided by 6 h rotation; half-written last segments are excluded; run selection is well tested.
- Janitor/save race is closed by `gate`; replay stderr is drained (no pipe deadlock); kill order (child, then pump, then stderr) cannot hang.
- GDI objects are created and used on one thread and freed on drop.
- Pause/resume keeps audio and video in step (skew about 10-20 ms per pause); the clock is separate from the encoder lock.
- A double save press is a no-op; replay file names never collide.
- Replay toast and recorder bar are excluded from capture; the toast does not steal focus.
- OCR model download uses temp + rename. OCR and region capture run off the UI thread.
- Annotation undo/redo is correct and unlimited within a session (not kept after saving).
- Crop (always re-encoded) is frame accurate; crop values are bounded and even.
- Region recordings do end cleanly if the app dies, because ffmpeg gets EOF (unlike replay, C3).

---

## 4. Inventory: what exists today

| Capability | Today |
|---|---|
| Window capture | No (region only; no window snapping) |
| Full-screen capture | No UI (`capture_screen` has no caller) |
| Scrolling capture | No |
| Magnifier in selector | No (size label only) |
| Annotation tools | Yes: pen, arrow, rectangle, circle, highlight, numbered callout, colour picker, zoom/pan, undo/redo. No text tool, no moving of placed items, no image crop |
| Redaction | Yes: blackout (sound), Gaussian blur (weak). See C13 |
| Pin to screen | No |
| Stitching | No (backend monitor stitching exists but is unreachable) |
| Backgrounds / padding / frames | No |
| Export formats | Images: PNG only. Video: MP4 (H.264/AAC), GIF |
| Delayed snip | Yes, 0.5-30 s |
| OCR | Yes, Windows OCR then ocrs; no language choice |
| Game detection | No |
| Per-game profiles | No |
| HEVC / AV1 | No, H.264 only |
| Hardware encoding | Replay only (NVENC, AMF, QSV). Recording is x264 only |
| 4K120 | No, 60 fps is the limit everywhere |
| Microphone | No |
| Separate audio tracks | No |
| Per-app audio | No (the `wasapi` crate in use supports process loopback) |
| HDR | No |
| Bookmarks / markers | No |
| Trim | Yes, but see C12 |
| Crop (video) | Yes, free-form, no aspect presets |
| Mute | Yes |
| Split / merge / speed | No |
| GIF | Recording is broken (C2); export from MP4 works |
| Size presets (e.g. Discord 10 MB) | No |
| 9:16 | No |
| Captions | No |
| Pause/resume recording | Yes |
| Crash recovery of recordings | No |
| Editor undo (video) | No |

## 5. Suggested order for V2
1. Data loss first: C1, C2, C4, C8, C9.
2. Process ownership: job object, session folders, single instance (C3, C15-C17).
3. One shared capture core (DXGI/WGC + hardware encoder + monotonic clock + in-memory packet ring). It resolves C5-C7, C10, C14, C18, C20, C22-C27 and C49 together, better than patching each.
4. Editor on real jobs with accurate cuts (C12, C30, C31).
