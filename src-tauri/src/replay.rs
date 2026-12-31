//! Instant replay ("clip the last N seconds"), Medal / ShadowPlay style.
//!
//! One long-running ffmpeg process captures the desktop (DXGI Desktop Duplication via
//! `ddagrab`, falling back to `gdigrab`), encodes on the GPU when possible, and writes
//! 1-second MPEG-TS segments into a temp folder. A supervisor thread restarts ffmpeg if
//! it dies (e.g. a display mode change) and deletes segments older than the buffer.
//!
//! Desktop audio comes from WASAPI loopback and is piped into the same ffmpeg process.
//! Video and audio share one wall clock: video pts = `RTCTIME - T0`, and the audio pump
//! writes exactly one sample per 1/48000 s since T0 (zero-filling silence and dropping
//! overrun), so segments stay in sync without per-segment timestamp resets.
//!
//! Saving a clip waits for the in-progress segment to close, then losslessly concatenates
//! the last N segments (`concat:` protocol + `-c copy`) into an mp4.
//!
//! MPEG-TS timestamps are 33-bit at 90 kHz and wrap after ~26.5 h of one ffmpeg run, which
//! would corrupt a clip that spans the wrap. The supervisor therefore rotates ffmpeg every
//! [`ROTATE_AFTER`] with a fresh T0, while segment numbering keeps counting up. Run start
//! indices are tracked in `Shared::runs`; a save that reaches back across a rotation builds one
//! intermediate mp4 per run (concat protocol) and joins them with the concat *demuxer*, which
//! re-bases timestamps per file. A save inside a single run stays on the one-pass fast path.
//!
//! The same join bridges restarts nobody planned (display change, sleep, better capture method),
//! so the footage from before them is kept. If the picture size or encoder changed in between,
//! the parts are re-encoded to match, because one mp4 can't switch halfway.

use crate::child_job::{adopt, Family};
use crate::db::AppSettings;
use crate::recording::{ffmpeg_binary, ffmpeg_command, recordings_dir, spawn_stderr_drain};
use parking_lot::Mutex;
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const MIN_SECONDS: u32 = 5;
pub const MAX_SECONDS: u32 = 600;
const SEGMENT_SECONDS: u32 = 1;
/// Extra segments kept beyond the buffer so a save in progress never races the janitor.
const KEEP_MARGIN: u64 = 4;
/// Restart ffmpeg this often (fresh T0). Must stay far below the ~26.5 h 33-bit PTS wrap.
const ROTATE_AFTER: Duration = Duration::from_secs(6 * 60 * 60);
/// A segment is finished every second. When none is for this long, ffmpeg has stopped working.
const STUCK_AFTER: Duration = Duration::from_secs(10);
/// A run counts as working once it lasted this long; broken ones exit sooner.
const PROVEN_AFTER: Duration = Duration::from_secs(2);
/// With less free disk space than this, replay pauses.
const LOW_DISK: u64 = 1 << 30;
/// How soon, and at most how rarely, the slow capture method looks for the fast one.
const RETRY_FAST_FIRST: Duration = Duration::from_secs(30);
const RETRY_FAST_MAX: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Debug, PartialEq)]
pub struct ReplayConfig {
    pub seconds: u32,
    pub fps: u32,
    pub quality: String,
    pub resolution: String,
    pub monitor: u32,
    pub audio: bool,
}

impl ReplayConfig {
    pub fn from_settings(s: &AppSettings) -> Self {
        Self {
            seconds: s.replay_seconds.clamp(MIN_SECONDS, MAX_SECONDS),
            fps: if s.replay_fps >= 60 { 60 } else { 30 },
            quality: s.replay_quality.clone(),
            resolution: s.replay_resolution.clone(),
            monitor: s.replay_monitor.min(15),
            audio: s.replay_audio,
        }
    }

    fn bitrate_mbps(&self) -> u32 {
        match self.quality.as_str() {
            "low" => 8,
            "high" => 30,
            _ => 16,
        }
    }

    /// Free space to wait for after a pause: the whole buffer has to fit above `LOW_DISK`,
    /// or replay would fill the disk and pause again.
    fn enough_disk(&self) -> u64 {
        let buffer = u64::from(self.bitrate_mbps()) * 125_000 * u64::from(self.seconds);
        LOW_DISK + buffer * 5 / 4 + (256 << 20)
    }

    fn target_height(&self) -> Option<u32> {
        match self.resolution.as_str() {
            "1080p" => Some(1080),
            "720p" => Some(720),
            _ => None,
        }
    }
}

#[derive(Serialize, Clone, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ReplayStatus {
    pub enabled: bool,
    pub running: bool,
    pub saving: bool,
    pub seconds: u32,
    /// Seconds of footage currently buffered (≤ `seconds`).
    pub buffered: u32,
    pub encoder: Option<String>,
    pub source: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
enum Source {
    DdaGrab,
    GdiGrab,
    /// A made-up picture instead of the screen: size, and seconds until ffmpeg exits.
    #[cfg(test)]
    Fake(&'static str, u32),
    /// Two seconds of picture, and then ffmpeg stays but nothing comes any more.
    #[cfg(test)]
    Hangs,
}

#[derive(Clone, Debug)]
struct Pipeline {
    source: Source,
    encoder: &'static str,
    /// Encoder takes the D3D11 frames from ddagrab directly (no download to RAM).
    gpu_frames: bool,
}

impl Pipeline {
    fn label(&self) -> String {
        let enc = match self.encoder {
            "h264_nvenc" => "NVIDIA NVENC",
            "h264_amf" => "AMD AMF",
            "h264_qsv" => "Intel Quick Sync",
            _ => "CPU (x264)",
        };
        enc.to_string()
    }

    fn source_label(&self) -> String {
        match self.source {
            Source::DdaGrab => "Desktop Duplication".into(),
            Source::GdiGrab => "GDI (fallback)".into(),
            #[cfg(test)]
            Source::Fake(size, _) => size.into(),
            #[cfg(test)]
            Source::Hangs => "hangs".into(),
        }
    }
}

struct Shared {
    stop: AtomicBool,
    saving: AtomicBool,
    /// First segment index of each ffmpeg run whose footage may still be used, ascending.
    /// Segment indices keep counting up across runs, but every run uses its own timestamp clock.
    runs: Mutex<Vec<u64>>,
    /// What each run records with, by its first segment. Runs that differ can't be joined as is.
    formats: Mutex<Vec<(u64, String)>>,
    /// When a working run was last seen.
    alive: Mutex<Option<Instant>>,
    /// Held while the janitor checks `saving` and prunes, and while a save sets `saving`, so a
    /// prune can never start after a save has begun picking its segments.
    gate: Mutex<()>,
    status: Mutex<ReplayStatus>,
}

impl Shared {
    fn new(config: &ReplayConfig) -> Self {
        Self {
            stop: AtomicBool::new(false),
            saving: AtomicBool::new(false),
            runs: Mutex::new(Vec::new()),
            formats: Mutex::new(Vec::new()),
            alive: Mutex::new(None),
            gate: Mutex::new(()),
            status: Mutex::new(ReplayStatus {
                enabled: true,
                seconds: config.seconds,
                ..Default::default()
            }),
        }
    }

    /// Whether the buffered footage is still recent. It outlives a restart, but not a night's
    /// sleep: nobody means yesterday by "the last 30 seconds".
    fn footage_is_recent(&self) -> bool {
        let limit = Duration::from_secs(self.status.lock().seconds.into());
        self.alive.lock().is_some_and(|t| t.elapsed() <= limit)
    }
}

struct Replay {
    config: ReplayConfig,
    dir: PathBuf,
    shared: Arc<Shared>,
    supervisor: Option<JoinHandle<()>>,
}

/// Only ever locked for a moment, so [`status`] can be asked for at any time.
static REPLAY: Mutex<Option<Replay>> = Mutex::new(None);
/// Held while replay is started, stopped or restarted, which can take seconds.
static CHANGING: Mutex<()> = Mutex::new(());

pub fn replay_dir() -> PathBuf {
    std::env::temp_dir().join("snipclip-replay")
}

// ---------------------------------------------------------------- lifecycle

/// Start, restart or stop the buffer to match settings. Cheap when nothing changed.
pub fn apply_settings(settings: &AppSettings) {
    apply_latest(|| Some(settings.clone()));
}

/// Reads the settings when it is their turn, so of two quick changes the last one counts.
pub fn apply_latest(settings: impl FnOnce() -> Option<AppSettings>) {
    let _changing = CHANGING.lock();
    let Some(settings) = settings() else {
        return;
    };
    let want = settings.replay_enabled.then(|| ReplayConfig::from_settings(&settings));
    if want.is_some() && REPLAY.lock().as_ref().map(|r| &r.config) == want.as_ref() {
        return;
    }
    shutdown();
    let next = want.map(start);
    *REPLAY.lock() = next;
}

pub fn stop() {
    // Told before waiting for a change that may be going on
    if let Some(r) = REPLAY.lock().as_ref() {
        r.shared.stop.store(true, Ordering::SeqCst);
    }
    let _changing = CHANGING.lock();
    shutdown();
    *REPLAY.lock() = None;
}

pub fn is_saving() -> bool {
    REPLAY
        .lock()
        .as_ref()
        .is_some_and(|r| r.shared.saving.load(Ordering::SeqCst))
}

pub fn status() -> ReplayStatus {
    match REPLAY.lock().as_ref() {
        Some(r) => {
            let mut s = r.shared.status.lock().clone();
            s.saving = r.shared.saving.load(Ordering::SeqCst);
            // A restart takes a second or two; what was recorded before it can still be saved
            s.running |= r.shared.footage_is_recent();
            if s.running {
                let first = r.shared.runs.lock().first().copied().unwrap_or(0);
                let have = list_segments(&r.dir)
                    .into_iter()
                    .filter(|i| *i >= first)
                    .count()
                    .saturating_sub(1) as u32;
                s.buffered = (have * SEGMENT_SECONDS).min(s.seconds);
            }
            s
        }
        None => ReplayStatus::default(),
    }
}

/// Removes footage a crash left behind. Minutes of screen contents stayed on disk until replay
/// was next switched on. Only for when replay is off; [`start`] does the same itself.
pub fn clear_leftovers() {
    let _changing = CHANGING.lock();
    if REPLAY.lock().is_none() {
        clear_segments(&replay_dir());
        let _ = fs::remove_dir_all(replay_dir().join(SAVE_TMP_DIR));
    }
}

fn start(config: ReplayConfig) -> Replay {
    let dir = replay_dir();
    let _ = fs::create_dir_all(&dir);
    clear_segments(&dir);
    let _ = fs::remove_dir_all(dir.join(SAVE_TMP_DIR)); // left behind by a crashed save
    let shared = Arc::new(Shared::new(&config));
    let supervisor = {
        let (config, dir, shared) = (config.clone(), dir.clone(), shared.clone());
        thread::Builder::new()
            .name("replay-supervisor".into())
            .spawn(move || {
                // Starts by itself once ffmpeg is there
                let ffmpeg = loop {
                    match ffmpeg_binary() {
                        Ok(p) => break p,
                        Err(e) => set_status(&shared, |s| s.error = Some(e)),
                    }
                    if sleep_unless_stopped(&shared.stop, Duration::from_secs(1)) {
                        return;
                    }
                };
                let probe = |sources: &[Source]| probe_pipeline(&ffmpeg, &config, sources, &shared.stop);
                let free = || free_bytes(&dir);
                supervise(&ffmpeg, &config, &dir, &shared, probe, clocks, free, RETRY_FAST_FIRST)
            })
            .ok()
    };
    Replay {
        config,
        dir,
        shared,
        supervisor,
    }
}

fn shutdown() {
    let (shared, dir, supervisor) = match REPLAY.lock().as_mut() {
        Some(r) => (r.shared.clone(), r.dir.clone(), r.supervisor.take()),
        None => return,
    };
    shared.stop.store(true, Ordering::SeqCst);
    if let Some(join) = supervisor {
        let _ = join.join();
    }
    // A save may still be reading segments, or start now; it removes nothing, so only skip if busy.
    let _gate = shared.gate.lock();
    if !shared.saving.load(Ordering::SeqCst) {
        clear_segments(&dir);
    }
}

fn set_status(shared: &Shared, f: impl FnOnce(&mut ReplayStatus)) {
    f(&mut shared.status.lock());
}

// ---------------------------------------------------------------- supervisor

struct Run {
    child: Child,
    family: Family,
    stderr: Option<JoinHandle<String>>,
    audio_stop: Arc<AtomicBool>,
    audio: Option<JoinHandle<()>>,
}

impl Run {
    fn kill(mut self) -> String {
        self.audio_stop.store(true, Ordering::SeqCst);
        self.family.end(&mut self.child);
        let _ = self.child.wait();
        // Ends when the pipe breaks, unless a sound driver holds it up. Quitting must not wait
        // for that.
        if let Some(a) = self.audio.take() {
            let started = Instant::now();
            while !a.is_finished() && started.elapsed() < Duration::from_secs(2) {
                thread::sleep(Duration::from_millis(5));
            }
        }
        self.stderr
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default()
    }
}

/// The settable system clock, and time spent awake, both in µs.
type Clocks = (u128, u64);

fn clocks() -> Clocks {
    let wall = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros())
        .unwrap_or_default();
    (wall, awake_us())
}

/// Time since boot without the time spent asleep. `Instant` includes sleep on Windows.
#[cfg(windows)]
fn awake_us() -> u64 {
    #[link(name = "kernel32")]
    extern "system" {
        fn QueryUnbiasedInterruptTime(time: *mut u64) -> i32;
    }
    let mut time = 0u64; // 100 ns units
    unsafe { QueryUnbiasedInterruptTime(&mut time) };
    time / 10
}

#[cfg(not(windows))]
fn awake_us() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros() as u64
}

/// Free space on the disk `dir` is on, or `None` if that can't be told.
#[cfg(windows)]
fn free_bytes(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(dir: *const u16, free: *mut u64, total: *mut u64, all_free: *mut u64) -> i32;
    }
    let dir: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(dir.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut())
    };
    (ok != 0).then_some(free)
}

#[cfg(not(windows))]
fn free_bytes(dir: &Path) -> Option<u64> {
    let dir = dir.canonicalize().ok()?;
    let disks = sysinfo::Disks::new_with_refreshed_list();
    disks
        .iter()
        .filter(|d| dir.starts_with(d.mount_point()))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| d.available_space())
}

/// Notices when the PC slept or its clock was set. Both timelines of a run follow the system
/// clock, so a jump would land in the footage as one very long frame. Slow corrections by the
/// time service are fine: sound and picture follow them together.
#[derive(Clone, Copy)]
struct ClockWatch(Clocks);

impl ClockWatch {
    fn jumped(&mut self, now: Clocks) -> bool {
        let wall = now.0 as i128 - self.0 .0 as i128;
        let awake = now.1 as i128 - self.0 .1 as i128;
        self.0 = now;
        (wall - awake).abs() > 250_000
    }
}

/// Keeps one ffmpeg run going until told to stop. `probe` finds a working way to record with
/// one of the given sources, `clocks` tells the time.
fn supervise(
    ffmpeg: &Path,
    config: &ReplayConfig,
    dir: &Path,
    shared: &Shared,
    probe: impl Fn(&[Source]) -> Option<Pipeline>,
    clocks: impl Fn() -> Clocks,
    free: impl Fn() -> Option<u64>,
    retry_fast_first: Duration,
) {
    // Probed lazily and again after repeated crashes: a probe that ran while the desktop was
    // unavailable (lock screen, UAC prompt, exclusive fullscreen) must not pin the whole
    // session to the slow fallback, or leave replay dead until the app restarts.
    let mut chosen: Option<Pipeline> = None;
    let mut failures = 0u32;
    // On the slow capture method: when to look for the fast one again.
    let mut retry_fast = retry_fast_first;
    let mut last_fast_try = Instant::now();
    let is_low = |limit: u64| free().is_some_and(|bytes| bytes < limit);
    let mut paused = false;
    while !shared.stop.load(Ordering::SeqCst) {
        // Also here, because runs that end quickly never get to it
        janitor(dir, config.seconds as u64 + KEEP_MARGIN, shared);
        if is_low(if paused { config.enough_disk() } else { LOW_DISK }) {
            if !paused {
                paused = true;
                set_status(shared, |s| {
                    s.running = false;
                    s.error = Some("The disk is almost full. Replay starts again when there is room".into());
                });
            }
            if !shared.footage_is_recent() {
                let _gate = shared.gate.lock();
                if !shared.saving.load(Ordering::SeqCst) {
                    clear_segments(dir);
                }
            }
            if sleep_unless_stopped(&shared.stop, Duration::from_secs(1)) {
                break;
            }
            continue;
        }
        paused = false;
        let pipeline = match chosen.clone() {
            Some(p) => p,
            None => match probe(&[Source::DdaGrab, Source::GdiGrab]) {
                Some(p) => {
                    chosen = Some(p.clone());
                    last_fast_try = Instant::now();
                    p
                }
                None => {
                    set_status(shared, |s| {
                        s.running = false;
                        s.error =
                            Some("No working screen capture + encoder found — retrying".into())
                    });
                    failures += 1;
                    if sleep_unless_stopped(&shared.stop, backoff(failures)) {
                        break;
                    }
                    continue;
                }
            },
        };
        let start_index = list_segments(dir).last().map(|i| i + 1).unwrap_or(0);
        // Too long ago (the PC slept, capture kept failing) and the old footage is not wanted
        push_run(&mut shared.runs.lock(), start_index, shared.footage_is_recent());
        {
            let mut formats = shared.formats.lock();
            formats.retain(|(start, _)| *start < start_index && shared.runs.lock().contains(start));
            formats.push((start_index, format!("{} {} {}", pipeline.source_label(), pipeline.encoder, pipeline.gpu_frames)));
        }
        let mut watch = ClockWatch(clocks());
        let mut run = match spawn_run(ffmpeg, config, &pipeline, dir, start_index) {
            Ok(r) => r,
            Err(e) => {
                set_status(shared, |s| {
                    s.running = false;
                    s.error = Some(e);
                });
                failures += 1;
                if sleep_unless_stopped(&shared.stop, backoff(failures)) {
                    break;
                }
                continue;
            }
        };
        set_status(shared, |s| {
            s.encoder = Some(pipeline.label());
            s.source = Some(pipeline.source_label());
            s.running = true;
            s.error = None;
        });
        let started = Instant::now();

        let mut last_janitor = Instant::now();
        let mut last_tick = Instant::now();
        let mut last_segment = Instant::now();
        // First segment number not seen yet while the clock was still right.
        let mut unseen = start_index;
        let exit = loop {
            if shared.stop.load(Ordering::SeqCst) {
                break RunExit::Stopped;
            }
            if let Ok(Some(_)) = run.child.try_wait() {
                break RunExit::Died;
            }
            let mut next = unseen;
            while dir.join(segment_name(next)).exists() {
                next += 1;
            }
            // The long tick is for PCs that sleep without stopping the "awake" clock
            if watch.jumped(clocks()) || last_tick.elapsed() > Duration::from_secs(10) {
                break RunExit::ClockJumped;
            }
            if next > unseen {
                last_segment = Instant::now();
            } else if last_segment.elapsed() >= STUCK_AFTER {
                break RunExit::Stuck;
            }
            unseen = next;
            last_tick = Instant::now();
            if started.elapsed() >= PROVEN_AFTER {
                *shared.alive.lock() = Some(last_tick);
            }
            // Deferred while a save runs; the wrap is ~20 h away so a short delay is harmless.
            if started.elapsed() >= ROTATE_AFTER && !shared.saving.load(Ordering::SeqCst) {
                break RunExit::Rotate;
            }
            if last_janitor.elapsed() >= Duration::from_secs(2) {
                last_janitor = Instant::now();
                janitor(dir, config.seconds as u64 + KEEP_MARGIN, shared);
                if is_low(LOW_DISK) {
                    break RunExit::DiskFull;
                }
            }
            // The fast method can be missing for a moment only (lock screen, UAC prompt,
            // exclusive fullscreen), so a healthy run on the slow one keeps looking for it.
            if pipeline.source != Source::DdaGrab
                && last_fast_try.elapsed() >= retry_fast
                && !shared.saving.load(Ordering::SeqCst)
            {
                let found = probe(&[Source::DdaGrab]);
                last_fast_try = Instant::now();
                last_tick = last_fast_try;
                last_segment = last_fast_try;
                if let Some(better) = found {
                    retry_fast = retry_fast_first;
                    break RunExit::Better(better);
                }
                retry_fast = (retry_fast * 2).min(RETRY_FAST_MAX);
            }
            thread::sleep(Duration::from_millis(200));
        };

        let stuck = matches!(exit, RunExit::Stuck);
        let log = run.kill();
        match exit {
            RunExit::Stopped => break,
            // Healthy restarts: no backoff, no failure counted. `running` stays true so a save
            // in the ~1 s gap still serves the previous run.
            RunExit::Rotate => {
                failures = 0;
                continue;
            }
            RunExit::Better(better) => {
                chosen = Some(better);
                failures = 0;
                continue;
            }
            RunExit::ClockJumped => {
                // Since the jump ffmpeg may have filled segment after segment with one frozen picture
                for i in list_segments(dir).into_iter().filter(|i| *i >= unseen) {
                    let _ = fs::remove_file(dir.join(segment_name(i)));
                }
                failures = 0;
                continue;
            }
            // Handled at the top of the loop
            RunExit::DiskFull => continue,
            RunExit::Died | RunExit::Stuck => {}
        }
        // ffmpeg died on its own (lost the duplication output on a mode switch, GPU reset…)
        let tail: String = log.lines().rev().take(3).collect::<Vec<_>>().join(" | ");
        eprintln!("replay ffmpeg {}: {tail}", if stuck { "stopped responding" } else { "exited" });
        failures = if started.elapsed() > Duration::from_secs(30) { 1 } else { failures + 1 };
        if failures >= 2 || stuck {
            chosen = None;
        }
        set_status(shared, |s| {
            s.running = false;
            s.error = Some(if tail.is_empty() {
                "capture stopped unexpectedly — restarting".into()
            } else {
                format!("capture restarting: {tail}")
            });
        });
        if sleep_unless_stopped(&shared.stop, backoff(failures)) {
            break;
        }
    }
    set_status(shared, |s| s.running = false);
}

enum RunExit {
    Stopped,
    Died,
    /// ffmpeg is still there but records nothing.
    Stuck,
    DiskFull,
    Rotate,
    /// The PC slept or its clock was set.
    ClockJumped,
    /// The fast capture method works again.
    Better(Pipeline),
}

/// Record the start of a run. `continues` = the footage before it may still be used.
fn push_run(runs: &mut Vec<u64>, start: u64, continues: bool) {
    if !continues {
        runs.clear();
    }
    if runs.last() != Some(&start) {
        runs.push(start);
    }
}

/// Drop run entries whose segments are all pruned, keeping the one that still owns the oldest.
fn trim_runs(runs: &mut Vec<u64>, oldest_existing: u64) {
    while runs.len() >= 2 && runs[1] <= oldest_existing {
        runs.remove(0);
    }
}

/// Deletes old segments unless a save is in progress. The gate makes the `saving` check and the
/// prune atomic with respect to a save starting, so a save never loses a segment it selected.
fn janitor(dir: &Path, keep: u64, shared: &Shared) {
    let _gate = shared.gate.lock();
    if shared.saving.load(Ordering::SeqCst) {
        return;
    }
    prune(dir, keep);
    if let Some(&oldest) = list_segments(dir).first() {
        trim_runs(&mut shared.runs.lock(), oldest);
    }
}

fn backoff(failures: u32) -> Duration {
    Duration::from_millis((500u64 << failures.min(5)).min(15_000))
}

/// Returns true if stop was requested while waiting.
fn sleep_unless_stopped(stop: &AtomicBool, total: Duration) -> bool {
    let end = Instant::now() + total;
    while Instant::now() < end {
        if stop.load(Ordering::SeqCst) {
            return true;
        }
        thread::sleep(Duration::from_millis(100));
    }
    stop.load(Ordering::SeqCst)
}

// ---------------------------------------------------------------- ffmpeg args

/// Returns (input args, output-side video filter args). `-vf` is an output option, so it must
/// come after every `-i`; placed right after the gdigrab input it would be applied to the
/// audio pipe and ffmpeg would refuse to start.
fn video_input_args(
    config: &ReplayConfig,
    pipeline: &Pipeline,
    t0_us: Option<u128>,
) -> (Vec<String>, Vec<String>) {
    // Wall-clock timestamps so the separately piped audio lines up (see module docs).
    let clock = match t0_us {
        Some(t0) => format!("settb=1/1000000,setpts=RTCTIME-{t0}"),
        None => "null".to_string(),
    };
    let mut cpu_chain = Vec::new();
    if !pipeline.gpu_frames {
        if pipeline.source == Source::DdaGrab {
            cpu_chain.push("hwdownload,format=bgra".to_string());
        }
        if let Some(h) = config.target_height() {
            cpu_chain.push(format!("scale=-2:{h}:flags=fast_bilinear"));
        }
        cpu_chain.push(crate::recording::TO_VIDEO_COLORS.to_string());
    }
    let fps = config.fps;
    match pipeline.source {
        Source::DdaGrab => {
            let mut graph = format!(
                "ddagrab=output_idx={}:framerate={fps}:draw_mouse=1,{clock}",
                config.monitor
            );
            for f in &cpu_chain {
                graph.push(',');
                graph.push_str(f);
            }
            (vec!["-f".into(), "lavfi".into(), "-i".into(), graph], Vec::new())
        }
        #[cfg(test)]
        Source::Fake(size, seconds) => {
            let graph = format!("testsrc=size={size}:rate={fps}:duration={seconds},realtime,{clock},format=yuv420p");
            (vec!["-f".into(), "lavfi".into(), "-i".into(), graph], Vec::new())
        }
        #[cfg(test)]
        Source::Hangs => {
            let graph = format!(
                "testsrc=size=320x180:rate={fps},setpts='PTS+gte(N,{fps}*2)*900/TB',realtime=limit=1000,{clock},format=yuv420p"
            );
            (vec!["-f".into(), "lavfi".into(), "-i".into(), graph], Vec::new())
        }
        Source::GdiGrab => {
            let mut vf = vec![clock];
            vf.extend(cpu_chain);
            let mut input: Vec<String> = vec![
                "-f".into(),
                "gdigrab".into(),
                "-framerate".into(),
                fps.to_string(),
                "-draw_mouse".into(),
                "1".into(),
            ];
            // Without a region gdigrab grabs the whole virtual desktop, ignoring the monitor
            // setting. If the monitor can't be resolved, falling back to that beats failing.
            input.extend(gdi_region_args(config.monitor));
            input.extend(["-i".into(), "desktop".into()]);
            (input, vec!["-vf".into(), vf.join(",")])
        }
    }
}

/// A monitor's rectangle on the virtual desktop, in physical pixels (may have negative x/y for
/// monitors left of / above the primary).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MonitorRect {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    primary: bool,
}

/// Monitor `index` with the primary first (index 0 = primary, matching DXGI output 0 on typical
/// setups) and the rest in enumeration order. An out-of-range index clamps to the last monitor.
fn pick_monitor_rect(rects: &[MonitorRect], index: u32) -> Option<MonitorRect> {
    let mut ordered: Vec<MonitorRect> = rects.to_vec();
    ordered.sort_by_key(|r| !r.primary); // stable: primary first, others keep their order
    let i = (index as usize).min(ordered.len().checked_sub(1)?);
    ordered.get(i).copied()
}

/// gdigrab region options for a monitor. Width/height are rounded down to even for the
/// 4:2:0 encoders. `None` if the rect is too small to capture.
fn gdi_rect_args(r: &MonitorRect) -> Option<Vec<String>> {
    let (w, h) = (r.w & !1, r.h & !1);
    if w < 2 || h < 2 {
        return None;
    }
    Some(vec![
        "-offset_x".into(),
        r.x.to_string(),
        "-offset_y".into(),
        r.y.to_string(),
        "-video_size".into(),
        format!("{w}x{h}"),
    ])
}

fn gdi_region_args(monitor: u32) -> Vec<String> {
    let rects: Vec<MonitorRect> = xcap::Monitor::all()
        .map(|all| {
            all.iter()
                .map(|m| MonitorRect {
                    x: m.x(),
                    y: m.y(),
                    w: m.width(),
                    h: m.height(),
                    primary: m.is_primary(),
                })
                .collect()
        })
        .unwrap_or_default();
    pick_monitor_rect(&rects, monitor)
        .and_then(|r| gdi_rect_args(&r))
        .unwrap_or_default()
}

fn video_output_args(config: &ReplayConfig, pipeline: &Pipeline) -> Vec<String> {
    let mut args = encoder_args(config, pipeline.encoder);
    // With the picture still on the graphics card the encoder converts the colours, and
    // describes them itself
    if !pipeline.gpu_frames {
        args.extend(crate::recording::COLOR_TAGS.map(String::from));
    }
    args
}

fn encoder_args(config: &ReplayConfig, encoder: &str) -> Vec<String> {
    let b = config.bitrate_mbps();
    let rate = [
        "-b:v".to_string(),
        format!("{b}M"),
        "-maxrate".into(),
        format!("{}M", b * 3 / 2),
        "-bufsize".into(),
        format!("{}M", b * 2),
    ];
    let mut args: Vec<String> = vec!["-c:v".into(), encoder.into()];
    let extra: &[&str] = match encoder {
        "h264_nvenc" => &["-preset", "p4", "-rc", "vbr", "-forced-idr", "1"],
        "h264_amf" => &["-quality", "speed", "-rc", "vbr_peak"],
        "h264_qsv" => &["-preset", "veryfast"],
        _ => &["-preset", "ultrafast"],
    };
    args.extend(extra.iter().map(|s| s.to_string()));
    args.extend(rate);
    // A keyframe every second so every segment starts cleanly and clips cut on the second.
    args.extend([
        "-g".into(),
        (config.fps * SEGMENT_SECONDS).to_string(),
        "-force_key_frames".into(),
        format!("expr:gte(t,n_forced*{SEGMENT_SECONDS})"),
    ]);
    args
}

/// A test recording takes a second or two. One that hangs counts as failed, and stopping replay
/// doesn't wait for it.
const PROBE_LIMIT: Duration = Duration::from_secs(20);

fn succeeds(cmd: &mut Command, stop: &AtomicBool, limit: Duration) -> bool {
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    let family = adopt(&child);
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if !stop.load(Ordering::SeqCst) && started.elapsed() < limit => {
                thread::sleep(Duration::from_millis(20));
            }
            _ => {
                family.end(&mut child);
                let _ = child.wait();
                return false;
            }
        }
    }
}

fn probe_pipeline(
    ffmpeg: &Path,
    config: &ReplayConfig,
    sources: &[Source],
    stop: &AtomicBool,
) -> Option<Pipeline> {
    let native = config.target_height().is_none();
    let mut candidates = Vec::new();
    for source in sources {
        for encoder in ["h264_nvenc", "h264_amf", "h264_qsv", "libx264"] {
            let gpu_frames = *source == Source::DdaGrab
                && native
                && matches!(encoder, "h264_nvenc" | "h264_amf");
            candidates.push(Pipeline {
                source: source.clone(),
                encoder,
                gpu_frames,
            });
        }
    }
    for p in candidates {
        if stop.load(Ordering::SeqCst) {
            return None;
        }
        let mut args: Vec<String> = vec!["-hide_banner".into(), "-loglevel".into(), "error".into(), "-nostdin".into()];
        let (input, filter) = video_input_args(config, &p, None);
        args.extend(input);
        args.extend(filter);
        args.extend(["-frames:v".into(), "3".into()]);
        args.extend(video_output_args(config, &p));
        args.extend(["-f".into(), "null".into(), "-".into()]);
        let mut cmd = ffmpeg_command(ffmpeg);
        cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        if succeeds(&mut cmd, stop, PROBE_LIMIT) {
            return Some(p);
        }
    }
    None
}

fn spawn_run(
    ffmpeg: &Path,
    config: &ReplayConfig,
    pipeline: &Pipeline,
    dir: &Path,
    start_index: u64,
) -> Result<Run, String> {
    let t0_wall = clocks().0;
    let mut args: Vec<String> = vec!["-hide_banner".into(), "-loglevel".into(), "error".into()];
    let (input, filter) = video_input_args(config, pipeline, Some(t0_wall));
    args.extend(input);
    if config.audio {
        args.extend(
            [
                "-thread_queue_size", "1024", "-f", "f32le", "-ar", "48000", "-ac", "2", "-i",
                "pipe:0", "-map", "0:v", "-map", "1:a",
            ]
            .iter()
            .map(|s| s.to_string()),
        );
    } else {
        args.insert(0, "-nostdin".into());
    }
    // Without -copyts ffmpeg shifts each input to start at 0 on its own. The first video
    // frame arrives a capture start-up delay after T0 while audio starts at T0, so that
    // shift would make the sound lag the picture by exactly that delay.
    args.push("-copyts".into());
    args.extend(filter);
    args.extend(video_output_args(config, pipeline));
    if config.audio {
        args.extend(["-c:a", "aac", "-b:a", "160k"].iter().map(|s| s.to_string()));
    }
    args.extend([
        "-f".into(),
        "segment".into(),
        "-segment_time".into(),
        SEGMENT_SECONDS.to_string(),
        "-segment_format".into(),
        "mpegts".into(),
        "-segment_start_number".into(),
        start_index.to_string(),
        "s_%08d.ts".into(),
    ]);

    let mut child = ffmpeg_command(ffmpeg)
        .args(&args)
        .current_dir(dir)
        .stdin(if config.audio { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("ffmpeg failed to start: {e}"))?;
    let family = adopt(&child);
    let stderr = child.stderr.take().map(spawn_stderr_drain);

    let audio_stop = Arc::new(AtomicBool::new(false));
    let audio = match child.stdin.take() {
        Some(stdin) => {
            let stop = audio_stop.clone();
            thread::Builder::new()
                .name("replay-audio".into())
                .spawn(move || audio_pump(stdin, t0_wall, stop))
                .ok()
        }
        None => None,
    };
    Ok(Run {
        child,
        family,
        stderr,
        audio_stop,
        audio,
    })
}

// ---------------------------------------------------------------- audio

/// Feeds ffmpeg sound locked to the wall clock since `t0_us` (unix µs, the same clock ffmpeg's
/// `RTCTIME` uses for the video, so they can't drift).
fn audio_pump(mut stdin: ChildStdin, t0_us: u128, stop: Arc<AtomicBool>) {
    let watch = std::cell::Cell::new((ClockWatch(clocks()), false));
    let elapsed = || {
        let now = clocks();
        let (mut clock, mut jumped) = watch.get();
        jumped |= clock.jumped(now);
        watch.set((clock, jumped));
        // After a jump: write nothing (it would be hours of silence), the run is about to end
        (!jumped).then(|| Duration::from_micros(now.0.saturating_sub(t0_us) as u64))
    };
    // an error only means ffmpeg went away, which the supervisor handles
    let _ = crate::system_audio::pump(&mut stdin, elapsed, &stop, crate::system_audio::AudioSource::open);
}

// ---------------------------------------------------------------- segments

fn segment_index(name: &str) -> Option<u64> {
    name.strip_prefix("s_")?.strip_suffix(".ts")?.parse().ok()
}

fn segment_name(i: u64) -> String {
    format!("s_{i:08}.ts")
}

/// Sorted ascending.
fn list_segments(dir: &Path) -> Vec<u64> {
    let mut v: Vec<u64> = fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| segment_index(e.file_name().to_str()?))
                .collect()
        })
        .unwrap_or_default();
    v.sort_unstable();
    v
}

fn prune(dir: &Path, keep: u64) {
    let segs = list_segments(dir);
    if let Some(&newest) = segs.last() {
        for i in segs.into_iter().filter(|i| *i + keep < newest) {
            let _ = fs::remove_file(dir.join(segment_name(i)));
        }
    }
}

fn clear_segments(dir: &Path) {
    for i in list_segments(dir) {
        let _ = fs::remove_file(dir.join(segment_name(i)));
    }
}

// ---------------------------------------------------------------- save

pub struct SavedClip {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub seconds: u32,
}

struct SavingGuard(Arc<Shared>);
impl Drop for SavingGuard {
    fn drop(&mut self) {
        self.0.saving.store(false, Ordering::SeqCst);
    }
}

/// Which segments a clip of `want` segments should contain, grouped by ffmpeg run (oldest run
/// first, each ascending, empty groups omitted).
///
/// `runs` holds each run's first segment index (ascending); `last_complete` is the newest
/// segment known to be fully written; `existing` is the sorted list of segments on disk.
/// Segment indices keep counting across runs, but a run that was stopped by a rotation left its
/// final segment (index `next_start - 1`) half-written, so that one is never used. The window is
/// counted in index slots, newest first, so a missing file costs time like it did in reality.
fn select_segments(
    runs: &[u64],
    last_complete: u64,
    existing: &[u64],
    want: usize,
) -> Vec<Vec<u64>> {
    let mut remaining = want as u64;
    let mut groups: Vec<Vec<u64>> = Vec::new();
    for (i, &start) in runs.iter().enumerate().rev() {
        if remaining == 0 {
            break;
        }
        let end = match runs.get(i + 1) {
            Some(&next) => match next.checked_sub(2) {
                Some(e) => e.min(last_complete),
                None => continue,
            },
            None => last_complete,
        };
        if end < start {
            continue;
        }
        let lo = start.max((end + 1).saturating_sub(remaining));
        remaining -= end - lo + 1;
        let group: Vec<u64> = (lo..=end)
            .filter(|n| existing.binary_search(n).is_ok())
            .collect();
        if !group.is_empty() {
            groups.push(group);
        }
    }
    groups.reverse();
    groups
}

/// Scratch folder (inside the replay dir) for the intermediate per-run mp4s of a multi-run save.
const SAVE_TMP_DIR: &str = "save_tmp";

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_ffmpeg(ffmpeg: &Path, cwd: &Path, args: &[std::ffi::OsString]) -> Result<(), String> {
    let result = ffmpeg_command(ffmpeg)
        .current_dir(cwd)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if result.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&result.stderr);
    Err(format!(
        "Saving clip failed: {}",
        err.lines().last().unwrap_or("ffmpeg error")
    ))
}

/// `concat:s_1.ts|s_2.ts|…` input for the segments of one run (relative to the replay dir).
fn concat_input(group: &[u64]) -> String {
    let names: Vec<String> = group.iter().map(|i| segment_name(*i)).collect();
    format!("concat:{}", names.join("|"))
}

/// How much to save: what was asked for, or everything the buffer is meant to hold.
fn clip_seconds(asked: Option<u32>, buffer: u32) -> u32 {
    asked.map_or(buffer, |s| s.max(MIN_SECONDS).min(buffer))
}

/// Blocking: waits up to ~2.5 s for the current segment to close, then writes the mp4.
/// `asked` keeps only the last so many seconds; `None` saves the whole buffer.
pub fn save_clip(asked: Option<u32>) -> Result<SavedClip, String> {
    let (dir, shared, config) = {
        let guard = REPLAY.lock();
        let r = guard
            .as_ref()
            .ok_or_else(|| "Instant replay is off — enable it in Settings".to_string())?;
        (
            r.dir.clone(),
            r.shared.clone(),
            r.config.clone(),
        )
    };
    save_from(&ffmpeg_binary()?, &dir, &shared, &config, asked, &recordings_dir()?)
}

fn save_from(
    ffmpeg: &Path,
    dir: &Path,
    shared: &Arc<Shared>,
    config: &ReplayConfig,
    asked: Option<u32>,
    out_dir: &Path,
) -> Result<SavedClip, String> {
    let seconds = clip_seconds(asked, config.seconds);
    if !shared.status.lock().running && !shared.footage_is_recent() {
        return Err("Instant replay isn't running yet".into());
    }
    {
        // Under the gate so a janitor pass is either finished or will see `saving`.
        let _gate = shared.gate.lock();
        if shared.saving.swap(true, Ordering::SeqCst) {
            return Err("Already saving a clip".into());
        }
    }
    let _saving = SavingGuard(shared.clone());

    let newest = *list_segments(dir)
        .last()
        .ok_or_else(|| "Nothing buffered yet".to_string())?;

    // Include the moment the hotkey was pressed: wait for the open segment to finish.
    let deadline = Instant::now() + Duration::from_millis(2500);
    let mut last_complete = newest.checked_sub(1);
    // While capture restarts, that segment never will.
    while Instant::now() < deadline && shared.status.lock().running {
        if list_segments(dir).last().is_some_and(|n| *n > newest) {
            last_complete = Some(newest);
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let last_complete = last_complete.ok_or_else(|| "Nothing buffered yet".to_string())?;

    let runs = shared.runs.lock().clone();
    let existing = list_segments(dir);
    let groups = select_segments(
        &runs,
        last_complete,
        &existing,
        (seconds / SEGMENT_SECONDS) as usize,
    );
    let total: usize = groups.iter().map(Vec::len).sum();
    if total == 0 {
        return Err("Nothing buffered yet".into());
    }

    fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let stamp = chrono::Local::now().format("%Y-%m-%d %H-%M-%S");
    let mut output = out_dir.join(format!("SnipClip Replay {stamp}.mp4"));
    let mut n = 2;
    while output.exists() {
        output = out_dir.join(format!("SnipClip Replay {stamp} ({n}).mp4"));
        n += 1;
    }

    let formats = shared.formats.lock().clone();
    let format_of = |group: &Vec<u64>| {
        let run = formats.iter().rev().find(|(start, _)| *start <= group[0]);
        run.map(|(_, format)| format.clone())
    };
    let alike = groups.windows(2).all(|g| format_of(&g[0]) == format_of(&g[1]));
    if let Err(e) = write_clip(ffmpeg, dir, &groups, alike, config, &output) {
        let _ = fs::remove_file(&output);
        return Err(e);
    }
    let (width, height, seconds) = crate::video_edit::media_info(ffmpeg, &output)
        .map(|i| (i.width, i.height, i.seconds.round() as u32))
        .unwrap_or((0, 0, total as u32 * SEGMENT_SECONDS));
    Ok(SavedClip {
        path: output,
        width,
        height,
        seconds,
    })
}

/// Joins the segments of one or more runs into `output`. `alike`: all runs were recorded the
/// same way, so their footage can be copied as is if the picture size matches too.
fn write_clip(
    ffmpeg: &Path,
    dir: &Path,
    groups: &[Vec<u64>],
    alike: bool,
    config: &ReplayConfig,
    output: &Path,
) -> Result<(), String> {
    use std::ffi::OsString;
    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }
    let copy_to = |mut a: Vec<OsString>| {
        a.extend(args(&["-map", "0", "-c", "copy", "-movflags", "+faststart", "-y"]));
        a.push(output.into());
        a
    };
    // Relative names + current_dir keeps the command line short even for 600 segments.
    if let [group] = groups {
        // Fast path: the whole clip is inside one run (one clock), one lossless pass.
        return run_ffmpeg(ffmpeg, dir, &copy_to(args(&["-i", &concat_input(group)])));
    }

    // Each run has its own timestamp clock, so first remux each run to its own mp4, then join
    // them with the concat demuxer, which re-bases timestamps per file.
    let tmp = dir.join(SAVE_TMP_DIR);
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let _tmp_guard = TempDir(tmp.clone());
    let mut list = String::new();
    let mut sizes = Vec::new();
    for (i, group) in groups.iter().enumerate() {
        let part = format!("part_{i}.mp4");
        let to = format!("{SAVE_TMP_DIR}/{part}");
        run_ffmpeg(ffmpeg, dir, &args(&["-i", &concat_input(group), "-map", "0", "-c", "copy", "-y", &to]))?;
        let info = crate::video_edit::media_info(ffmpeg, &tmp.join(&part))?;
        sizes.push((info.width, info.height));
        list.push_str(&format!("file '{part}'\n"));
    }
    if alike && sizes.windows(2).all(|s| s[0] == s[1]) {
        fs::write(tmp.join("list.txt"), list).map_err(|e| e.to_string())?;
        return run_ffmpeg(ffmpeg, &tmp, &copy_to(args(&["-f", "concat", "-safe", "0", "-i", "list.txt"])));
    }

    // The runs differ: fit all of them into the size most of the clip has, and encode once more.
    let longest = (0..groups.len()).max_by_key(|&i| groups[i].len()).unwrap_or(0);
    let (w, h) = (sizes[longest].0 & !1, sizes[longest].1 & !1);
    let mut a = Vec::new();
    let (mut graph, mut inputs) = (String::new(), String::new());
    for i in 0..groups.len() {
        a.extend(args(&["-i", &format!("part_{i}.mp4")]));
        graph.push_str(&format!(
            "[{i}:v]scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,\
             setsar=1,fps={},{}[v{i}];",
            config.fps,
            crate::recording::TO_VIDEO_COLORS
        ));
        inputs.push_str(&format!("[v{i}]"));
        if config.audio {
            inputs.push_str(&format!("[{i}:a]"));
        }
    }
    let (n, sound) = (groups.len(), u8::from(config.audio));
    graph.push_str(&format!("{inputs}concat=n={n}:v=1:a={sound}[v]"));
    if config.audio {
        graph.push_str("[a]");
    }
    a.extend(args(&["-filter_complex", &graph, "-map", "[v]"]));
    if config.audio {
        a.extend(args(&["-map", "[a]", "-c:a", "aac", "-b:a", "160k"]));
    }
    let mut last = Err("Saving clip failed".to_string());
    for encoder in ["h264_nvenc", "h264_amf", "h264_qsv", "libx264"] {
        let mut a = a.clone();
        a.extend(encoder_args(config, encoder).into_iter().map(OsString::from));
        a.extend(args(&crate::recording::COLOR_TAGS));
        a.extend(args(&["-movflags", "+faststart", "-y"]));
        a.push(output.into());
        last = run_ffmpeg(ffmpeg, &tmp, &a);
        if last.is_ok() {
            break;
        }
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    #[test]
    fn asking_for_the_status_never_waits_for_a_restart() {
        let config = ReplayConfig::from_settings(&AppSettings::default());
        let shared = Arc::new(Shared::new(&config));
        let dir = std::env::temp_dir().join(format!("snipclip-replay-wait-{}", std::process::id()));
        // like a supervisor that is in the middle of something
        let supervisor = Some(thread::spawn(|| thread::sleep(Duration::from_millis(800))));
        *REPLAY.lock() = Some(Replay { config, dir, shared, supervisor });
        let stopping = thread::spawn(stop);
        thread::sleep(Duration::from_millis(100));
        let start = Instant::now();
        let during = status();
        let saving = is_saving();
        assert!(start.elapsed() < Duration::from_millis(100), "waited {:?}", start.elapsed());
        assert!(during.enabled && !saving);
        stopping.join().unwrap();
        assert!(!status().enabled);
    }

    #[test]
    fn a_test_recording_ends_when_replay_is_stopped_or_it_hangs() {
        let hangs = || {
            #[cfg(windows)]
            let (exe, args) = ("ping", ["-n", "20", "127.0.0.1"]);
            #[cfg(not(windows))]
            let (exe, args) = ("sleep", ["20"]);
            let mut cmd = ffmpeg_command(exe);
            cmd.args(args).stdout(Stdio::null());
            cmd
        };
        let start = Instant::now();
        let stop = AtomicBool::new(false);
        assert!(!succeeds(&mut hangs(), &stop, Duration::from_millis(300)));
        thread::scope(|s| {
            s.spawn(|| {
                thread::sleep(Duration::from_millis(300));
                stop.store(true, Ordering::SeqCst);
            });
            assert!(!succeeds(&mut hangs(), &stop, Duration::from_secs(60)));
        });
        // left alone they take 19 s; starting and ending a program can take seconds on a busy computer
        assert!(start.elapsed() < Duration::from_secs(15), "{:?}", start.elapsed());
    }

    #[test]
    fn segment_names_roundtrip() {
        assert_eq!(segment_index(&segment_name(42)), Some(42));
        assert_eq!(segment_index("list.csv"), None);
        assert_eq!(segment_index("s_abc.ts"), None);
    }

    #[test]
    fn a_clip_can_be_shorter_than_the_buffer_but_never_longer() {
        assert_eq!(clip_seconds(None, 60), 60);
        assert_eq!(clip_seconds(Some(15), 60), 15);
        assert_eq!(clip_seconds(Some(600), 60), 60);
        assert_eq!(clip_seconds(Some(0), 60), MIN_SECONDS);
    }

    #[test]
    fn config_clamps() {
        let mut s = AppSettings::default();
        s.replay_seconds = 1;
        s.replay_fps = 144;
        assert_eq!(ReplayConfig::from_settings(&s).seconds, MIN_SECONDS);
        assert_eq!(ReplayConfig::from_settings(&s).fps, 60);
        s.replay_seconds = 10_000;
        assert_eq!(ReplayConfig::from_settings(&s).seconds, MAX_SECONDS);
    }

    fn all(a: u64, b: u64) -> Vec<u64> {
        (a..=b).collect()
    }

    #[test]
    fn select_single_run_window() {
        // Run starts at 100; segments 100..=130 exist; 130 is the last complete one.
        let existing = all(100, 131);
        let g = select_segments(&[100], 130, &existing, 10);
        assert_eq!(g, vec![all(121, 130)]);
    }

    #[test]
    fn select_single_run_shorter_than_window() {
        let existing = all(100, 104);
        let g = select_segments(&[100], 103, &existing, 30);
        assert_eq!(g, vec![all(100, 103)]);
    }

    #[test]
    fn select_spans_rotation_boundary() {
        // Run A = 100..=119 (119 was killed mid-write), run B starts at 120 and has 120..=124.
        let existing = all(100, 125);
        let g = select_segments(&[100, 120], 124, &existing, 10);
        // B contributes 5 segments (120..=124); A fills the other 5 slots (114..=118); its
        // partial 119 is never used.
        assert_eq!(g, vec![all(114, 118), all(120, 124)]);
    }

    #[test]
    fn select_stays_in_new_run_when_it_is_long_enough() {
        let existing = all(100, 140);
        let g = select_segments(&[100, 120], 139, &existing, 10);
        assert_eq!(g, vec![all(130, 139)]);
    }

    #[test]
    fn select_before_new_run_has_a_complete_segment() {
        // Just rotated: run B (start 120) has nothing complete yet, so only run A is used.
        let existing = all(100, 120);
        let g = select_segments(&[100, 120], 119, &existing, 5);
        assert_eq!(g, vec![all(114, 118)]);
        let g = select_segments(&[100, 120], 120, &existing, 5);
        assert_eq!(g, vec![all(115, 118), vec![120]]);
    }

    #[test]
    fn select_skips_pruned_and_missing_segments() {
        // Previous run mostly pruned: only 117 and 118 remain of it.
        let mut existing = vec![117, 118];
        existing.extend(all(120, 123));
        let g = select_segments(&[100, 120], 123, &existing, 10);
        assert_eq!(g, vec![vec![117, 118], all(120, 123)]);
        // Nothing buffered at all.
        assert!(select_segments(&[100], 99, &[], 10).is_empty());
        assert!(select_segments(&[], 10, &all(0, 10), 10).is_empty());
    }

    #[test]
    fn select_three_runs() {
        let existing = all(0, 30);
        // Runs start at 0, 10, 20; want 12 ending at 24: run 3 gives 20..=24 (5),
        // run 2 gives 10..=18 minus partial 19 -> top 7 of 10..=18 = 12..=18.
        let g = select_segments(&[0, 10, 20], 24, &existing, 12);
        assert_eq!(g, vec![all(12, 18), all(20, 24)]);
        // A huge window takes everything usable: 0..=8, 10..=18, 20..=24.
        let g = select_segments(&[0, 10, 20], 24, &existing, 600);
        assert_eq!(g, vec![all(0, 8), all(10, 18), all(20, 24)]);
    }

    #[test]
    fn run_bookkeeping() {
        let mut runs = Vec::new();
        push_run(&mut runs, 0, false);
        push_run(&mut runs, 21_600, true);
        push_run(&mut runs, 21_600, true); // retried spawn: no duplicate
        assert_eq!(runs, vec![0, 21_600]);
        push_run(&mut runs, 21_900, false); // crash: new chain
        assert_eq!(runs, vec![21_900]);

        let mut runs = vec![0, 100, 200];
        trim_runs(&mut runs, 50); // run 0 still owns segment 50
        assert_eq!(runs, vec![0, 100, 200]);
        trim_runs(&mut runs, 100); // run 0 fully pruned
        assert_eq!(runs, vec![100, 200]);
        trim_runs(&mut runs, 500); // the newest run is always kept
        assert_eq!(runs, vec![200]);
    }

    fn rect(x: i32, y: i32, w: u32, h: u32, primary: bool) -> MonitorRect {
        MonitorRect { x, y, w, h, primary }
    }

    #[test]
    fn monitor_pick_puts_primary_first_and_clamps() {
        // Enumeration order: left monitor first, primary second, right third.
        let rects = [
            rect(-1920, 0, 1920, 1080, false),
            rect(0, 0, 2560, 1440, true),
            rect(2560, 0, 1920, 1080, false),
        ];
        assert_eq!(pick_monitor_rect(&rects, 0).unwrap().x, 0);
        assert_eq!(pick_monitor_rect(&rects, 1).unwrap().x, -1920);
        assert_eq!(pick_monitor_rect(&rects, 2).unwrap().x, 2560);
        assert_eq!(pick_monitor_rect(&rects, 15).unwrap().x, 2560);
        assert!(pick_monitor_rect(&[], 0).is_none());
    }

    #[test]
    fn gdi_args_use_physical_rect_with_negative_offsets() {
        let args = gdi_rect_args(&rect(-1920, -200, 1920, 1080, false)).unwrap();
        assert_eq!(
            args,
            ["-offset_x", "-1920", "-offset_y", "-200", "-video_size", "1920x1080"]
        );
        // Odd sizes round down to even.
        let args = gdi_rect_args(&rect(0, 0, 1367, 769, true)).unwrap();
        assert_eq!(args[5], "1366x768");
        assert!(gdi_rect_args(&rect(0, 0, 1, 1080, true)).is_none());
    }

    #[test]
    fn sleep_and_clock_changes_are_noticed_but_slow_corrections_are_not() {
        const S: u64 = 1_000_000;
        let mut w = ClockWatch((1_000 * S as u128, 10 * S));
        assert!(!w.jumped((1_000 * S as u128 + 200_000, 10 * S + 215_000)));
        assert!(!w.jumped((1_060 * S as u128, 70 * S))); // a slow tick
        assert!(w.jumped((4_660 * S as u128, 70 * S + 200_000)), "slept an hour");
        assert!(!w.jumped((4_660 * S as u128 + 200_000, 70 * S + 400_000)));
        assert!(w.jumped((1_060 * S as u128, 70 * S + 600_000)), "clock set back");
    }

    struct Rig {
        dir: PathBuf,
        config: ReplayConfig,
        shared: Arc<Shared>,
        /// Free disk space it is told about.
        free: Arc<AtomicU64>,
        thread: Option<JoinHandle<()>>,
        /// One at a time: they run in real time, and so do the recording tests beside them.
        _turn: parking_lot::MutexGuard<'static, ()>,
    }

    static TURN: Mutex<()> = Mutex::new(());

    impl Rig {
        /// Runs the real supervisor and the real ffmpeg on a made-up picture.
        fn start(
            name: &str,
            seconds: u32,
            probe: impl Fn(&[Source]) -> Option<Pipeline> + Send + 'static,
            clocks: impl Fn() -> Clocks + Send + 'static,
        ) -> Self {
            let turn = TURN.lock();
            let dir = std::env::temp_dir().join(format!("snipclip-replay-test-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let config = ReplayConfig {
                seconds,
                fps: 30,
                quality: "low".into(),
                resolution: "native".into(),
                monitor: 0,
                audio: false,
            };
            let shared = Arc::new(Shared::new(&config));
            let free = Arc::new(AtomicU64::new(u64::MAX));
            let thread = {
                let (dir, config, shared, free) = (dir.clone(), config.clone(), shared.clone(), free.clone());
                thread::spawn(move || {
                    let ffmpeg = Path::new("ffmpeg");
                    let free = || Some(free.load(Ordering::SeqCst));
                    supervise(ffmpeg, &config, &dir, &shared, probe, clocks, free, Duration::from_secs(7))
                })
            };
            Rig { dir, config, shared, free, thread: Some(thread), _turn: turn }
        }

        fn wait(&self, what: &str, done: impl Fn(&Self) -> bool) {
            let end = Instant::now() + Duration::from_secs(25);
            while !done(self) {
                assert!(Instant::now() < end, "timed out waiting for {what}");
                thread::sleep(Duration::from_millis(50));
            }
        }

        /// Whether run number `n` (from 0) has `segments` segments.
        fn run_has(&self, n: usize, segments: u64) -> bool {
            let start = self.shared.runs.lock().get(n).copied();
            start.is_some_and(|s| list_segments(&self.dir).last().is_some_and(|l| *l >= s + segments))
        }

        fn save(&self) -> (SavedClip, f64) {
            let ffmpeg = Path::new("ffmpeg");
            let clip = save_from(ffmpeg, &self.dir, &self.shared, &self.config, None, &self.dir).unwrap();
            let info = crate::video_edit::media_info(ffmpeg, &clip.path).unwrap();
            (clip, info.seconds)
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.shared.stop.store(true, Ordering::SeqCst);
            let _ = self.thread.take().map(JoinHandle::join);
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn fake(size: &'static str, seconds: u32) -> Pipeline {
        Pipeline { source: Source::Fake(size, seconds), encoder: "libx264", gpu_frames: false }
    }

    #[test]
    fn footage_from_before_a_restart_is_saved_too() {
        // ffmpeg exits after 5 s, like on a display change, and is started again
        let rig = Rig::start("restart", 30, |_| Some(fake("320x180", 5)), clocks);
        rig.wait("the second run", |r| r.run_has(1, 2));
        let restart = rig.shared.runs.lock()[1];
        let (_, seconds) = rig.save();
        // All of the first run but its last, cut off piece, and at least two of the second
        assert!(seconds > restart as f64 + 0.5, "{seconds}, restarted after {restart}");
    }

    #[test]
    fn a_recorder_that_hangs_is_replaced() {
        let probes = AtomicU64::new(0);
        let probe = move |sources: &[Source]| {
            if sources == [Source::DdaGrab] {
                return None; // a faster method would replace it too
            }
            let first = probes.fetch_add(1, Ordering::SeqCst) == 0;
            Some(if first { Pipeline { source: Source::Hangs, ..fake("", 0) } } else { fake("320x180", 60) })
        };
        let rig = Rig::start("hang", 30, probe, clocks);
        rig.wait("the second run", |r| r.run_has(1, 2));
        assert!(rig.shared.status.lock().running);
        assert!(rig.save().1 > 2.5, "what came before the hang is kept");
    }

    #[test]
    fn a_nearly_full_disk_pauses_it_until_there_is_room_again() {
        let rig = Rig::start("disk", 6, |_| Some(fake("320x180", 60)), clocks);
        rig.wait("footage", |r| r.run_has(0, 3));
        rig.free.store(LOW_DISK - 1, Ordering::SeqCst);
        rig.wait("the pause", |r| !r.shared.status.lock().running);
        let why = rig.shared.status.lock().error.clone().unwrap_or_default();
        assert!(why.contains("disk"), "{why}");
        // What it already has can be saved, and goes away once it is too old to be
        assert!(rig.save().0.seconds >= 2);
        rig.wait("the space back", |r| list_segments(&r.dir).is_empty());
        // Just over the limit is not enough, it would stop again right away
        rig.free.store(LOW_DISK + 1, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(1500));
        assert!(!rig.shared.status.lock().running);
        rig.free.store(u64::MAX, Ordering::SeqCst);
        rig.wait("the new start", |r| r.shared.status.lock().running);
        assert_eq!(rig.shared.status.lock().error, None);
    }

    #[test]
    fn old_footage_is_deleted_also_when_capture_keeps_failing() {
        let filled = AtomicBool::new(false);
        let probe = move |_: &[Source]| {
            let dir = std::env::temp_dir().join(format!("snipclip-replay-test-failing-{}", std::process::id()));
            if !filled.swap(true, Ordering::SeqCst) {
                (0..60).for_each(|i| fs::write(dir.join(segment_name(i)), "x").unwrap());
            }
            None
        };
        let rig = Rig::start("failing", 6, probe, clocks);
        rig.wait("60 seconds of footage", |r| list_segments(&r.dir).len() == 60);
        rig.wait("only the newest", |r| list_segments(&r.dir).len() as u64 <= 6 + KEEP_MARGIN + 1);
    }

    #[test]
    fn free_space_is_read_from_the_disk() {
        let free = free_bytes(&std::env::temp_dir()).unwrap();
        assert!(free > 1 << 20, "{free}");
        assert_eq!(free_bytes(Path::new("Z:/no/such/place")), None);
    }

    #[test]
    fn a_clip_can_be_saved_while_capture_restarts() {
        let calls = std::sync::atomic::AtomicU32::new(0);
        let probe = move |_: &[Source]| {
            (calls.fetch_add(1, Ordering::SeqCst) == 0).then(|| fake("320x180", 5))
        };
        let rig = Rig::start("gap", 30, probe, clocks);
        rig.wait("footage", |r| r.run_has(0, 3));
        rig.wait("the restart", |r| !r.shared.status.lock().running);
        assert!(rig.save().0.seconds >= 3);
    }

    #[test]
    fn a_new_screen_size_keeps_the_old_footage() {
        let calls = std::sync::atomic::AtomicU32::new(0);
        let probe = move |_: &[Source]| {
            let first = calls.fetch_add(1, Ordering::SeqCst) == 0;
            Some(if first { Pipeline { source: Source::Fake("320x180", 60), ..fake("", 0) } } else { fake("640x480", 60) })
        };
        // the search for a faster method finds the second one, which restarts
        let rig = Rig::start("size", 30, probe, clocks);
        rig.wait("the second run", |r| r.run_has(1, 1));
        let (clip, seconds) = rig.save();
        assert_eq!((clip.width, clip.height), (320, 180), "the size most of the clip has");
        assert!(seconds > rig.shared.runs.lock()[1] as f64, "{seconds}");
    }

    fn make_segments(dir: &Path, first: u64, size: &str) {
        let config = ReplayConfig::from_settings(&AppSettings::default());
        let video = format!("testsrc=size={size}:rate=60:duration=4,format=yuv420p");
        let ok = std::process::Command::new("ffmpeg")
            .current_dir(dir)
            .args(["-loglevel", "error", "-f", "lavfi", "-i", &video])
            .args(["-f", "lavfi", "-i", "sine=duration=4", "-copyts"])
            .args(encoder_args(&config, "libx264"))
            .args(["-c:a", "aac", "-f", "segment", "-segment_time", "1", "-segment_format", "mpegts"])
            .args(["-segment_start_number", &first.to_string(), "s_%08d.ts"])
            .status()
            .unwrap();
        assert!(ok.success());
    }

    fn scratch(name: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("snipclip-replay-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    #[test]
    fn replay_keeps_the_colours_of_the_screen() {
        let dir = scratch("green");
        for resolution in ["native", "720p"] {
            let config = ReplayConfig::from_settings(&AppSettings {
                replay_resolution: resolution.into(),
                ..Default::default()
            });
            let pipeline = Pipeline { source: Source::GdiGrab, encoder: "libx264", gpu_frames: false };
            let (_, filter) = video_input_args(&config, &pipeline, None);
            let clip = dir.0.join("green.mp4");
            let ok = std::process::Command::new("ffmpeg")
                .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "color=lime:size=640x360:rate=30,format=bgra"])
                .args(filter)
                .args(video_output_args(&config, &pipeline))
                .args(["-frames:v", "3"])
                .arg(&clip)
                .status()
                .unwrap();
            assert!(ok.success());
            assert!(crate::video_edit::tests::is_green(&clip), "{resolution}");
        }
    }

    #[test]
    fn joining_runs_keeps_their_colours() {
        let dir = scratch("green-join");
        let config = ReplayConfig { audio: false, ..ReplayConfig::from_settings(&AppSettings::default()) };
        // The graphics card writes the older kind of colours, and says so
        for (first, matrix, size) in [(0, "bt470bg", "320x180"), (10, "bt709", "640x360")] {
            let ok = std::process::Command::new("ffmpeg")
                .current_dir(&dir.0)
                .args(["-loglevel", "error", "-f", "lavfi", "-i"])
                .arg(format!("color=lime:size={size}:rate=60:duration=2,format=bgra,scale=out_color_matrix={matrix}:out_range=tv,format=yuv420p"))
                .args(encoder_args(&config, "libx264"))
                .args(["-colorspace", matrix, "-color_range", "tv"])
                .args(["-f", "segment", "-segment_time", "1", "-segment_format", "mpegts"])
                .args(["-segment_start_number", &first.to_string(), "s_%08d.ts"])
                .status()
                .unwrap();
            assert!(ok.success());
        }
        let out = dir.0.join("out.mp4");
        write_clip(Path::new("ffmpeg"), &dir.0, &[vec![0, 1], vec![10, 11]], false, &config, &out).unwrap();
        assert!(crate::video_edit::tests::is_green(&out));
    }

    #[test]
    fn runs_with_different_sizes_become_one_even_clip_with_sound() {
        let dir = scratch("join");
        make_segments(&dir.0, 0, "320x180");
        make_segments(&dir.0, 10, "640x480");
        let config = ReplayConfig::from_settings(&AppSettings::default());
        assert!(config.audio);
        let out = dir.0.join("out.mp4");
        let ffmpeg = Path::new("ffmpeg");
        write_clip(ffmpeg, &dir.0, &[all(0, 3), all(10, 12)], true, &config, &out).unwrap();
        let info = crate::video_edit::media_info(ffmpeg, &out).unwrap();
        assert!(info.has_audio && (info.seconds - 7.0).abs() < 0.3, "{}", info.seconds);
        let frames = std::process::Command::new("ffprobe")
            .args(["-v", "error", "-select_streams", "v", "-show_entries", "frame=width,height", "-of", "csv=p=0"])
            .arg(&out)
            .output()
            .unwrap();
        let frames = String::from_utf8_lossy(&frames.stdout).to_string();
        // FFmpeg 4 mixes lines about other things in between
        let sizes: Vec<(u32, u32)> = frames
            .lines()
            .filter_map(|l| {
                let mut parts = l.split(',').map(|n| n.trim().parse().ok());
                Some((parts.next()??, parts.next()??))
            })
            .collect();
        let kinds: std::collections::BTreeSet<_> = frames.lines().collect();
        assert!(sizes.len() > 400, "{} {kinds:?}", sizes.len());
        assert!(sizes.iter().all(|s| *s == (320, 180)), "the size changes halfway: {kinds:?}");
    }

    #[test]
    fn the_fast_capture_method_is_picked_up_when_it_returns() {
        // The first search finds only the slow one; asked for just the fast one later, it works
        let probe = |sources: &[Source]| {
            Some(if sources.contains(&Source::GdiGrab) { fake("320x180", 60) } else { fake("322x180", 60) })
        };
        let rig = Rig::start("better", 30, probe, clocks);
        rig.wait("the fast method", |r| r.shared.status.lock().source.as_deref() == Some("322x180"));
        assert_eq!(rig.shared.runs.lock().len(), 2, "the footage so far is kept");
    }

    #[test]
    fn sleep_starts_a_new_run_and_long_sleep_drops_the_old_footage() {
        for (name, buffer, nap, kept) in [("nap", 30, 0, true), ("night", 5, 6, false)] {
            let slept = Arc::new(AtomicBool::new(false));
            let clock = {
                let slept = slept.clone();
                move || {
                    let (wall, awake) = clocks();
                    if slept.load(Ordering::SeqCst) { (wall + 3_600_000_000, awake) } else { (wall, awake) }
                }
            };
            let rig = Rig::start(name, buffer, |_| Some(fake("320x180", 60)), clock);
            rig.wait("footage", |r| r.run_has(0, 4));
            if nap > 0 {
                // as if the last sign of life was before the sleep
                let long_ago = Instant::now().checked_sub(Duration::from_secs(nap));
                let end = Instant::now() + Duration::from_millis(500);
                slept.store(true, Ordering::SeqCst);
                while Instant::now() < end {
                    *rig.shared.alive.lock() = long_ago;
                    thread::sleep(Duration::from_millis(1));
                }
            } else {
                slept.store(true, Ordering::SeqCst);
            }
            let first = 0;
            rig.wait("a new run", |r| r.shared.runs.lock().last().is_some_and(|s| *s > first));
            assert_eq!(rig.shared.runs.lock().contains(&first), kept, "{name}");
        }
    }
}
