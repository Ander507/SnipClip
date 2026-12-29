# Benchmarks

## v1.8.1 baseline (provisional)

Measured 2026-12-28 on the target machine: i9-14900K, RTX 4080 SUPER, Windows 11, 2560×1440. The build is the unmodified v1.8.1 source (`2fc1955`) with a separate app identifier, so it never opened the real library.

**These numbers are provisional.** Another workload was using the PC (total CPU 9–29% between runs). Memory and database sizes are reliable. Latency should be measured again on a quiet machine.

| Metric | Result | V2 target | Met? |
|---|---|---|---|
| Start to window visible | median 724 ms, p95 791 ms (n=10) | < 500 ms | No |
| Start to first content drawn | median 1195 ms, p95 1416 ms (n=10) | < 500 ms | No |
| Idle in tray, working set | **817 MB** over 13 processes | < 60 MB | No |
| – Rust process only | 57 MB | | |
| – 12 WebView2 processes | 761 MB | | |
| Idle in tray, private working set | 210 MB | | |
| Idle CPU, 60 s | 0.11% of the machine, 3.6% of one core | < 0.1% | Just missed |
| Popup window visible after the command | median 21 ms, p95 26 ms, p99 48 ms (n=40) | < 50 ms | See note |

Notes:

- Summed working set counts memory shared between processes more than once. Private working set does not, so both are shown.
- Popup time covers the command to the window becoming visible. It leaves out the hotkey itself and does not prove the content was on screen. Two attempts to time the content were not valid and are not reported.

### Search (60 calls each, full round trip from the UI)

| Query | 1,000 items, median / p95 | 100,000 items, median / p95 |
|---|---|---|
| Popup, common word | 1.1 / 1.3 ms | 14 / 20 ms |
| Popup, single letter | 1.8 / 6.9 ms | 44 / **547 ms** |
| Popup, no match | 1.3 / 1.6 ms | **148 / 170 ms** |
| Main window search | 1.8 / 2.7 ms | 9.8 / **163 ms** |
| List newest 200 | 2.2 / 2.8 ms | 3.3 / 3.9 ms |

The target is under 100 ms at 100,000 items. Common words pass; single letters and searches with no match do not. The 100,000 items are synthetic text and were pinned, because v1.8.1 deletes unpinned items beyond 1,000. Real libraries with images will behave differently.

### What the numbers say

The 60 MB idle target cannot be met while any webview stays loaded: they use 761 of the 817 MB. V2 has to close hidden windows when idle and create them on demand, without losing the fast popup.

## Idle memory after loading rarely used windows only when needed (28 December 2026)

Debug builds of `v2` just before and after the change, started with `--minimized`, a small test library, one run each. "After" is the state 100 seconds after starting.

| | Before | After |
|---|---|---|
| Processes | 13 | 9 |
| Working set | 852 MB | 219 MB (148 to 365 MB during the run) |
| Private working set | 218 MB | 77 MB (48 to 96 MB) |
| Committed memory | 420 MB | 292 MB |
| CPU over 20 s, whole machine | 0.044% | 0.039% |

- Still over the 60 MB target. The library, popup and area picker stay loaded.
- Part of the working set drop is WebView2 letting Windows take memory back from hidden windows. It comes back when they are used, which is why the figure moves. Committed memory shows the lasting part.
- Not measured: memory after the popup or library has been used and hidden again.
- Video editor in a new window: 0.55 s and 0.54 s from the command to the clip being ready (two runs).

## Idle memory with the library unloaded (29 December 2026)

Debug build, `--minimized`, test library, one run, with the debugging port open for the measurement.

| State | Working set | Private working set | Processes |
|---|---|---|---|
| 90 s after a tray start, library never opened | 170 MB | 47 MB | 8 |
| Library opened, then hidden for 1 minute | 173 MB | 55 MB | 9 |
| Hidden for over 5 minutes, library unloaded | 211 MB | 58 MB | 8 |

- Working set moves by itself, see above: it is higher here after unloading than before. Committed memory went from 300 to 251 MB.
- Opening the unloaded library: window after 0.17 s, settings page drawn after 0.57 s.
- The 60 MB target is not met by working set. What is left is the browser engine for the popup and the area picker.

## Search after walking clips best first (29 December 2026)

`cargo test --lib search_speed -- --ignored --nocapture`, optimised build without link-time optimisation, 100,000 made-up text clips (about 28 MB), 40 runs each. Database time only, without the trip to the interface, so it is not directly comparable with the table above.

| Search | Normal library, median / p95 | With a password, median / p95 |
|---|---|---|
| Popup, one letter | 30 / 35 ms | 31 / 39 ms |
| Popup, two letters | 1.6 / 2.3 ms | 1.9 / 2.5 ms |
| Popup, a word | 0.6 / 0.9 ms | 0.3 / 0.7 ms |
| Popup, no match | 81 / 92 ms | **138 / 156 ms** |
| Library, a word | 33 / 47 ms | 38 / 43 ms |
| Library, no match | 72 / 76 ms | **127 / 158 ms** |

- The one-letter popup search took 110 ms the old way, in a separate test program with similar data.
- A search with no match still reads every clip. The new matcher is as fast as LIKE on a normal library (72 ms for both) and faster with a password (127 instead of 184 ms). With a password it misses the 100 ms target: every page is decrypted again. A larger cache would help but costs idle memory; a second index would store another copy of the text.

## Not measured yet

- Instant replay: CPU, memory, disk writes, GPU encoder load and save time. The run was stopped before it gave results.
- Game FPS impact, frame times and 1% lows. This needs a game and a frame-timing tool.
- Audio sync, dropped frames, long-running stability.
- Medal, the NVIDIA App and OBS under the same conditions.

## Running it again

Quit SnipClip first. The benchmark opens windows and uses noticeable CPU and GPU.

```powershell
npx tauri build --no-bundle --config '{\"identifier\":\"com.ander507.snipclip.bench\"}'
python scripts/bench/bench.py src-tauri/target/release/snipclip.exe startup 10
```

Other modes: `idle <settle s> <sample s> --minimized`, `search <items>`, `palette <runs>`, `replay <fps> <native|1080p|720p> <sample s>`. App data, temp files and clips go to `scripts/bench/box`. The app still reads the live clipboard while it runs, so delete that folder afterwards. Needs Python with `psutil` and `websocket-client`.

## V2 startup (provisional)

Measured 2026-12-29 on the same machine at `d7144c1`, a **debug** build with a separate app identifier. Other work was using the PC (one CPU reading before the run: 40%). Five starts per row, after one that is not counted.

| Metric | v1.8.1 (release build) | V2 (debug build) | Target | Met? |
|---|---|---|---|---|
| Start to first content drawn | median 1195 ms, p95 1416 ms | median 758 ms, p95 790 ms | < 500 ms | No |
| Start to window visible | median 724 ms, p95 791 ms | median 58 ms, p95 123 ms | < 500 ms | Yes, but see below |

- **The 58 ms is an empty window.** Windows shows the frame before WebView2 is created in it, and the content follows about 0.7 s later. First content is the number to judge by. In v1.8.1 the window was made after the hidden ones, so its frame came late.
- The builds differ (debug against release) and there are few runs, so the difference is an indication, not a final result. It covers all V2 changes, not only the order of the windows. Repeat with a release build on a quiet PC.
- In this run the empty frame was visible for longer than before (about 0.7 s against 0.5 s). Since then the window stays hidden until its content is there. It does not make the content come sooner. With 21,000 clips (270 MB, debug build at `57f4bf8`) the window then appeared after 702, 720, 725 and 747 ms (4 starts), and after 633 ms when opened again after unloading (once).
