//! Screen region recording (MP4 with sound, or GIF).
//!
//! One clock, which stops while paused, decides when each picture is taken and how much sound
//! has been written. Pictures travel to ffmpeg with their capture time attached, so a computer
//! that cannot keep up skips pictures instead of making the video shorter.
//!
//! Everything is written into a working folder (`_working` next to the finished recordings) in
//! formats that stay readable when cut off at any point. Stopping turns that folder into the
//! final file; after a crash, [`recover`] does the same at the next start. An error during a
//! recording therefore ends it early but never throws away what was already recorded.

use gif::{DisposalMethod, Encoder, Frame, Repeat};
use image::RgbaImage;
use parking_lot::Mutex;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::raw_mkv::RawMkv;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

/// Hide the console window ffmpeg would otherwise flash on Windows.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub(crate) fn ffmpeg_command(ffmpeg: impl AsRef<Path>) -> Command {
    // Only Windows adds creation flags
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut cmd = Command::new(ffmpeg.as_ref());
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// `Command::output` for a helper that must not outlive SnipClip.
pub(crate) fn run_helper(cmd: &mut Command) -> std::io::Result<Output> {
    let child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let _family = crate::child_job::adopt(&child);
    child.wait_with_output()
}

fn map_encoder_io_error(error: std::io::Error) -> String {
    // Windows ERROR_BROKEN_PIPE (109) — usually the user closed the ffmpeg window.
    let raw = error.raw_os_error();
    let text = error.to_string();
    if raw == Some(109)
        || text.contains("os error 109")
        || text.to_ascii_lowercase().contains("broken pipe")
    {
        return "the video encoder closed".into();
    }
    text
}

/// A GIF grows by megabytes per second and has no sound, so long ones are a mistake.
const MAX_GIF_SECONDS: u32 = 30;
const MAX_EDGE: u32 = 1280;
/// The screen cannot be read while it is locked or a Windows permission prompt is up. The last
/// picture is held that long before the recording ends by itself.
const MAX_CAPTURE_OUTAGE: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RecordFormat {
    Gif,
    Mp4,
}

impl RecordFormat {
    fn parse(s: &str) -> Self {
        if s.eq_ignore_ascii_case("mp4") {
            Self::Mp4
        } else {
            Self::Gif
        }
    }

    fn ext(self) -> &'static str {
        match self {
            Self::Gif => "gif",
            Self::Mp4 => "mp4",
        }
    }
}

// ---------------------------------------------------------------- clock and status

/// Recorded time. Shared by picture, sound and the timer on screen.
struct RecordingClock {
    started: Instant,
    /// Total time spent paused in earlier, already-resumed pauses.
    paused_total: Duration,
    /// When the current pause began, as an offset from `started`. `None` while running.
    paused_at: Option<Duration>,
    format: &'static str,
}

impl RecordingClock {
    fn start(format: RecordFormat) -> Self {
        Self {
            started: Instant::now(),
            paused_total: Duration::ZERO,
            paused_at: None,
            format: format.ext(),
        }
    }

    fn elapsed(&self) -> Duration {
        elapsed_excluding_pauses(self.started.elapsed(), self.paused_total, self.paused_at)
    }

    /// Returns whether the clock is paused now.
    fn toggle_pause(&mut self) -> bool {
        let since_start = self.started.elapsed();
        match self.paused_at.take() {
            Some(at) => {
                self.paused_total += since_start.saturating_sub(at);
                false
            }
            None => {
                self.paused_at = Some(since_start);
                true
            }
        }
    }
}

/// `None` until recording really runs, i.e. during the encoder's start-up.
type SharedClock = Arc<Mutex<Option<RecordingClock>>>;

/// Recorded time, or `None` while paused or not started.
fn running_time(clock: &SharedClock) -> Option<Duration> {
    let guard = clock.lock();
    let c = guard.as_ref()?;
    c.paused_at.is_none().then(|| c.elapsed())
}

struct ActiveRecording {
    stop: Arc<AtomicBool>,
    /// Set when the user stopped it, as opposed to it ending by itself.
    user_stop: Arc<AtomicBool>,
    join: JoinHandle<Result<Finished, String>>,
}

/// Held for the whole start-up (about a second), so nothing polls it.
static RECORDING: Mutex<Option<ActiveRecording>> = Mutex::new(None);
/// The active recording's clock. Only ever held for a few instructions.
static CLOCK: Mutex<Option<SharedClock>> = Mutex::new(None);
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// True from the moment a recording starts until its file is finished.
pub fn is_active() -> bool {
    ACTIVE.load(Ordering::SeqCst)
}

#[derive(serde::Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecordingStatus {
    /// "idle" | "recording" | "paused"
    pub state: &'static str,
    /// Recorded time, excluding time spent paused.
    pub elapsed_ms: u64,
    pub format: Option<String>,
}

/// Pure pause accounting. `since_start` is the time since recording began; `paused_total` the
/// sum of finished pauses; `paused_at` the offset at which the current pause began (if any).
/// While paused the clock is frozen at the moment the pause began.
pub fn elapsed_excluding_pauses(
    since_start: Duration,
    paused_total: Duration,
    paused_at: Option<Duration>,
) -> Duration {
    let end = paused_at.map_or(since_start, |at| at.min(since_start));
    end.saturating_sub(paused_total)
}

/// Snapshot for the title-bar pill. Never blocks on the encoder or the capture thread.
pub fn recording_status() -> RecordingStatus {
    let clock = CLOCK.lock().clone();
    let guard = clock.as_ref().map(|c| c.lock());
    match guard.as_ref().and_then(|g| g.as_ref()) {
        None => RecordingStatus {
            state: "idle",
            elapsed_ms: 0,
            format: None,
        },
        Some(c) => RecordingStatus {
            state: if c.paused_at.is_some() { "paused" } else { "recording" },
            elapsed_ms: c.elapsed().as_millis() as u64,
            format: Some(c.format.to_string()),
        },
    }
}

// ---------------------------------------------------------------- files

pub fn recordings_dir() -> Result<PathBuf, String> {
    // Videos, not Pictures. Older recordings stay in Pictures/SnipClip/recordings and keep
    // working: items store absolute paths and the asset scope still covers Pictures.
    #[cfg(windows)]
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return Ok(PathBuf::from(profile).join("Videos").join("SnipClip"));
    }
    if let Ok(videos) = std::env::var("XDG_VIDEOS_DIR") {
        return Ok(PathBuf::from(videos).join("SnipClip"));
    }
    if let Ok(home) = std::env::var("HOME") {
        return Ok(PathBuf::from(home).join("Videos").join("SnipClip"));
    }
    Err("could not resolve the Videos/SnipClip directory".into())
}

/// forcing even width and height so libx264 doesn't panic on odd pixel dimensions
pub fn sanitize_even_dimensions(width: u32, height: u32) -> Result<(u32, u32), String> {
    let safe_width = width - (width % 2);
    let safe_height = height - (height % 2);
    if safe_width < 2 || safe_height < 2 {
        return Err("recording region too small (need at least 2×2 even pixels)".into());
    }
    Ok((safe_width, safe_height))
}

fn even_extent(n: u32) -> u32 {
    n - (n % 2)
}

fn scale_down(img: RgbaImage) -> RgbaImage {
    let (w, h) = (img.width(), img.height());
    let edge = w.max(h);
    if edge <= MAX_EDGE {
        return img;
    }
    let scale = MAX_EDGE as f32 / edge as f32;
    let nw = even_extent(((w as f32) * scale).round().max(2.0) as u32);
    let nh = even_extent(((h as f32) * scale).round().max(2.0) as u32);
    image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle)
}

/// Unfinished recordings and editor previews. Inside the recordings folder because only that
/// folder may be shown in the app, and so that finishing is a rename, not a copy.
pub fn working_dir(recordings: &Path) -> PathBuf {
    recordings.join("_working")
}

const WORK_VIDEO: &str = "video.mkv";
const WORK_AUDIO: &str = "audio.f32";
const WORK_GIF: &str = "clip.gif";

/// `<name>.<ext>`, or `<name>_2.<ext>` and so on when that is taken.
pub(crate) fn free_path(dir: &Path, name: &str, ext: &str) -> PathBuf {
    let mut path = dir.join(format!("{name}.{ext}"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{name}_{n}.{ext}"));
        n += 1;
    }
    path
}

/// Folder name while recording: the final name plus the owner's process id.
fn work_name(name: &str, pid: u32) -> String {
    format!("{name}.{pid}")
}

#[derive(Debug, PartialEq)]
pub struct Finished {
    pub path: PathBuf,
    /// Something the user should know, e.g. why the recording ended early.
    pub note: Option<String>,
}

fn file_len(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// Turns a working folder into a finished recording and removes the folder.
/// `Ok(None)` when nothing had been recorded.
fn assemble(ffmpeg: &Path, work: &Path, out_dir: &Path, name: &str) -> Result<Option<Finished>, String> {
    let done = |from: &Path, ext: &str, note: Option<&str>| {
        let path = free_path(out_dir, name, ext);
        fs::rename(from, &path)
            .map_err(|e| format!("could not finish the recording, it is kept in {}: {e}", work.display()))?;
        let _ = fs::remove_dir_all(work);
        Ok(Some(Finished {
            path,
            note: note.map(str::to_string),
        }))
    };

    let gif = work.join(WORK_GIF);
    if file_len(&gif) > 0 {
        return done(&gif, "gif", None);
    }
    let video = work.join(WORK_VIDEO);
    if file_len(&video) == 0 {
        let _ = fs::remove_dir_all(work);
        return Ok(None);
    }
    let audio = work.join(WORK_AUDIO);
    let mp4 = work.join("final.mp4");
    let has_audio = file_len(&audio) > 0;
    if has_audio && remux(ffmpeg, &video, Some(&audio), &mp4).is_ok() {
        return done(&mp4, "mp4", None);
    }
    if let Err(e) = remux(ffmpeg, &video, None, &mp4) {
        // still playable in most players, and nothing is lost
        eprintln!("recording could not be converted to mp4: {e}");
        return done(&video, "mkv", Some("It was saved as an MKV file because converting it to MP4 failed."));
    }
    done(&mp4, "mp4", has_audio.then_some("The sound could not be added."))
}

fn remux(ffmpeg: &Path, video: &Path, audio: Option<&Path>, output: &Path) -> Result<(), String> {
    let mut cmd = ffmpeg_command(ffmpeg);
    cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
        .arg(video);
    if let Some(audio) = audio {
        cmd.args(["-f", "f32le", "-ar", "48000", "-ac", "2", "-i"])
            .arg(audio)
            .args(["-map", "0:v", "-map", "1:a", "-c:a", "aac", "-b:a", "192k"])
            .args(["-af", "apad", "-shortest"]);
    }
    cmd.args(["-c:v", "copy", "-movflags", "+faststart"]).arg(output);
    let result = run_helper(&mut cmd).map_err(|e| format!("ffmpeg failed to start: {e}"))?;
    if !result.status.success() || file_len(output) == 0 {
        let _ = fs::remove_file(output);
        return Err(String::from_utf8_lossy(&result.stderr).trim().to_string());
    }
    Ok(())
}

/// Finishes recordings that a crash, a power cut or a forced close interrupted.
pub fn recover(ffmpeg: &Path, recordings: &Path) -> Vec<Finished> {
    let own_pid = std::process::id().to_string();
    let Ok(entries) = fs::read_dir(working_dir(recordings)) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let folder = entry.file_name().to_string_lossy().into_owned();
        let Some((name, pid)) = folder.rsplit_once('.') else {
            continue;
        };
        if pid == own_pid || !entry.path().is_dir() {
            continue;
        }
        match assemble(ffmpeg, &entry.path(), recordings, name) {
            Ok(Some(finished)) => found.push(finished),
            Ok(None) => {}
            Err(e) => eprintln!("recording {folder} could not be recovered: {e}"),
        }
    }
    found
}

/// [`recover`] for the real recordings folder. Cheap when there is nothing to do.
pub fn recover_interrupted() -> Vec<Finished> {
    let Ok(dir) = recordings_dir() else {
        return Vec::new();
    };
    if !working_dir(&dir).is_dir() {
        return Vec::new();
    }
    match ffmpeg_binary() {
        Ok(ffmpeg) => recover(&ffmpeg, &dir),
        Err(_) => Vec::new(),
    }
}

// ---------------------------------------------------------------- ffmpeg

pub(crate) use crate::ffmpeg::binary as ffmpeg_binary;

/// Reads a child's stderr to EOF on its own thread, keeping only the last ~8 KB
/// for error reporting, so ffmpeg can never block on a full pipe.
pub(crate) fn spawn_stderr_drain(mut stderr: std::process::ChildStderr) -> JoinHandle<String> {
    thread::spawn(move || {
        const KEEP: usize = 8 * 1024;
        let mut tail: Vec<u8> = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            match stderr.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    tail.extend_from_slice(&buf[..n]);
                    if tail.len() > KEEP * 2 {
                        tail.drain(..tail.len() - KEEP);
                    }
                }
            }
        }
        String::from_utf8_lossy(&tail).into_owned()
    })
}

/// H.264 settings that look alike across encoders.
pub(crate) fn h264_args(encoder: &str) -> Vec<&'static str> {
    match encoder {
        "h264_nvenc" => vec!["-c:v", "h264_nvenc", "-preset", "p4", "-rc", "vbr", "-cq", "21", "-b:v", "0"],
        "h264_amf" => vec!["-c:v", "h264_amf", "-quality", "balanced", "-rc", "cqp", "-qp_i", "21", "-qp_p", "23"],
        "h264_qsv" => vec!["-c:v", "h264_qsv", "-preset", "faster", "-global_quality", "21"],
        _ => vec!["-c:v", "libx264", "-preset", "ultrafast", "-crf", "21"],
    }
}

/// Correct colours: without the tags players guess, and guess differently per resolution.
pub(crate) const TO_VIDEO_COLORS: &str = "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p";
pub(crate) const COLOR_TAGS: [&str; 8] = [
    "-color_range", "tv", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709",
];

/// The graphics card's encoder when it has one that works, so recording a game or a large area
/// does not compete with it for the processor.
pub(crate) fn pick_encoder(ffmpeg: &Path, width: u32, height: u32) -> &'static str {
    // hardware encoders refuse very small and very wide pictures
    if width < 256 || height < 256 || width > 4096 || height > 4096 {
        return "libx264";
    }
    static WORKING: OnceLock<&'static str> = OnceLock::new();
    WORKING.get_or_init(|| {
        ["h264_nvenc", "h264_amf", "h264_qsv"]
            .into_iter()
            .find(|encoder| {
                run_helper(
                    ffmpeg_command(ffmpeg)
                        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-f", "lavfi"])
                        .args(["-i", "color=size=640x360:rate=30", "-frames:v", "3"])
                        .args(["-vf", TO_VIDEO_COLORS])
                        .args(h264_args(encoder))
                        .args(["-f", "null", "-"]),
                )
                .is_ok_and(|o| o.status.success())
            })
            .unwrap_or("libx264")
    })
}

/// An encoder that takes no picture for this long has stopped working. Far longer than a busy
/// computer needs for one.
const STUCK_AFTER: Duration = Duration::from_secs(15);

struct PipeEncoder {
    child: Arc<Mutex<Child>>,
    frames: RawMkv<ChildStdin>,
    stderr: Option<JoinHandle<String>>,
    /// Since when it is working on something; `None` between pictures.
    busy: Arc<Mutex<Option<Instant>>>,
}

impl PipeEncoder {
    fn spawn(ffmpeg: &Path, encoder: &str, output: &Path, w: u32, h: u32, fps: u32) -> Result<Self, String> {
        let mut command = ffmpeg_command(ffmpeg);
        command
            .args(["-y", "-hide_banner", "-loglevel", "error"])
            // the stream describes itself completely, so there is nothing to analyse first
            .args(["-probesize", "32", "-analyzeduration", "0", "-f", "matroska", "-i", "-"])
            // a steady frame rate, repeating the last picture where one was skipped. Not with
            // `-fps_mode`, which FFmpeg before 5.1 doesn't know
            .args(["-vf", &format!("{TO_VIDEO_COLORS},fps={fps}:start_time=0")])
            .args(h264_args(encoder))
            .args(COLOR_TAGS)
            .args(["-g", &(fps * 2).to_string()])
            // written out at least once a second, so a crash costs at most that
            .args(["-flush_packets", "1", "-f", "matroska", "-cluster_time_limit", "1000"])
            .arg(output);
        Self::start(command, w, h, fps, STUCK_AFTER)
    }

    fn start(mut command: Command, w: u32, h: u32, fps: u32, stuck_after: Duration) -> Result<Self, String> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("ffmpeg failed to start: {e}"))?;
        let family = crate::child_job::adopt(&child);
        // Drain stderr continuously: if the pipe fills on a long recording, ffmpeg blocks.
        let stderr = child.stderr.take().map(spawn_stderr_drain);
        let stdin = child.stdin.take().ok_or("ffmpeg stdin unavailable")?;
        let child = Arc::new(Mutex::new(child));
        let busy = Arc::new(Mutex::new(Some(Instant::now())));
        // Writing to a hung ffmpeg never returns, so another thread has to end it. That breaks
        // the pipe. Goes away with the encoder.
        let (ffmpeg, since) = (Arc::downgrade(&child), Arc::downgrade(&busy));
        thread::spawn(move || {
            const LOOK: Duration = Duration::from_millis(200);
            let (mut task, mut waited) = (None, Duration::ZERO);
            while let (Some(child), Some(busy)) = (ffmpeg.upgrade(), since.upgrade()) {
                let now = *busy.lock();
                // Counted here and not taken from the clock, which goes on while the PC sleeps
                waited = if now.is_some() && now == task { waited + LOOK } else { Duration::ZERO };
                task = now;
                if waited >= stuck_after {
                    eprintln!("the video encoder stopped responding");
                    family.end(&mut child.lock());
                    return;
                }
                drop((child, busy));
                thread::sleep(LOOK);
            }
        });
        let frames = RawMkv::new(stdin, w, h, fps).map_err(map_encoder_io_error)?;
        *busy.lock() = None;
        Ok(Self { child, frames, stderr, busy })
    }

    fn write(&mut self, at: Duration, bgra: &[u8]) -> Result<(), String> {
        *self.busy.lock() = Some(Instant::now());
        let written = self.frames.write_frame(at.as_micros() as u64, bgra).map_err(map_encoder_io_error);
        *self.busy.lock() = None;
        written
    }

    fn finish(self) -> Result<(), String> {
        let Self { child, frames, stderr, busy } = self;
        *busy.lock() = Some(Instant::now());
        drop(frames.into_inner()); // end of input, so ffmpeg completes the file
        let status = loop {
            // not `wait`, which would keep the child from being ended when it hangs
            if let Some(status) = child.lock().try_wait().map_err(|e| e.to_string())? {
                break status;
            }
            thread::sleep(Duration::from_millis(5));
        };
        let log = stderr.and_then(|h| h.join().ok()).unwrap_or_default();
        if status.success() {
            Ok(())
        } else {
            Err(format!("the video encoder failed: {}", log.trim()))
        }
    }
}

// ---------------------------------------------------------------- pictures

struct RawFrame {
    at: Duration,
    bgra: Vec<u8>,
}

/// Takes `fps` pictures per second of recorded time and hands them on until `stop`.
///
/// When the receiver is behind, the picture is skipped rather than queued: queued pictures are
/// tens of megabytes each. Only the last one always arrives, because the video ends with it.
/// Returns why it ended early, if it did.
fn pump_frames(
    mut capture: impl FnMut(&mut Vec<u8>) -> Result<(), String>,
    clock: &SharedClock,
    fps: u32,
    stop: &AtomicBool,
    out: mpsc::SyncSender<RawFrame>,
    recycled: mpsc::Receiver<Vec<u8>>,
    limit: Option<Duration>,
    max_outage: Duration,
) -> Option<String> {
    let mut skipped = None;
    let ended = pump_until_the_end(
        &mut capture, clock, fps, stop, &out, &recycled, limit, max_outage, &mut skipped,
    );
    if let Some(last) = skipped {
        let _ = out.send(last);
    }
    ended
}

#[allow(clippy::too_many_arguments)]
fn pump_until_the_end(
    capture: &mut impl FnMut(&mut Vec<u8>) -> Result<(), String>,
    clock: &SharedClock,
    fps: u32,
    stop: &AtomicBool,
    out: &mpsc::SyncSender<RawFrame>,
    recycled: &mpsc::Receiver<Vec<u8>>,
    limit: Option<Duration>,
    max_outage: Duration,
    skipped: &mut Option<RawFrame>,
) -> Option<String> {
    let at = |slot: u64| Duration::from_secs_f64(slot as f64 / fps as f64);
    let mut next = 0u64;
    let mut failing_since: Option<Instant> = None;
    while !stop.load(Ordering::SeqCst) {
        let Some(now) = running_time(clock) else {
            thread::sleep(Duration::from_millis(5));
            continue;
        };
        if let Some(limit) = limit.filter(|l| now >= *l) {
            return Some(format!(
                "GIFs stop after {} seconds. Record as MP4 for longer clips.",
                limit.as_secs()
            ));
        }
        if now < at(next) {
            thread::sleep((at(next) - now).min(Duration::from_millis(20)));
            continue;
        }
        let slot = next.max((now.as_secs_f64() * fps as f64) as u64);
        next = slot + 1;

        let mut bgra = recycled.try_recv().unwrap_or_default();
        if let Err(error) = capture(&mut bgra) {
            let since = *failing_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= max_outage {
                return Some(format!("The recording ended because the screen could not be read: {error}"));
            }
            thread::sleep(Duration::from_millis(50));
            continue;
        }
        failing_since = None;
        *skipped = match out.try_send(RawFrame { at: at(slot), bgra }) {
            Ok(()) => None,
            Err(mpsc::TrySendError::Full(frame)) => Some(frame),
            Err(mpsc::TrySendError::Disconnected(_)) => return None, // the writer has the reason
        };
    }
    None
}

/// Reports whether the recording actually reached the point of writing frames.
type ReadySignal = Result<(), String>;

struct Job {
    width: u32,
    height: u32,
    fps: u32,
    format: RecordFormat,
    system_audio: bool,
    stop: Arc<AtomicBool>,
    clock: SharedClock,
    ffmpeg: PathBuf,
    out_dir: PathBuf,
    max_outage: Duration,
}

/// Runs a whole recording. `open` creates the picture source on the capture thread, because the
/// Windows one owns device contexts that must stay on the thread that made them.
fn record<C, O>(job: Job, open: O, ready: &mpsc::Sender<ReadySignal>) -> Result<Finished, String>
where
    C: FnMut(&mut Vec<u8>) -> Result<(), String>,
    O: FnOnce() -> Result<C, String> + Send,
{
    let name = format!("SnipClip_{}", chrono::Local::now().format("%Y%m%d_%H%M%S"));
    let work = working_dir(&job.out_dir).join(work_name(&name, std::process::id()));
    fs::create_dir_all(&work).map_err(|e| format!("could not create {}: {e}", work.display()))?;

    // two waiting pictures absorb a hiccup; more would only cost memory
    let (frame_tx, frame_rx) = mpsc::sync_channel::<RawFrame>(2);
    let (recycle_tx, recycle_rx) = mpsc::channel::<Vec<u8>>();
    let (opened_tx, opened_rx) = mpsc::sync_channel::<Result<(), String>>(1);
    let limit = (job.format == RecordFormat::Gif)
        .then(|| Duration::from_secs(MAX_GIF_SECONDS as u64));

    let outcome = thread::scope(|scope| {
        let job = &job;
        let pictures = scope.spawn(move || {
            let mut capture = match open() {
                Ok(c) => c,
                Err(e) => {
                    let _ = opened_tx.send(Err(e));
                    return None;
                }
            };
            // one trial picture, so a source that cannot work fails the start
            let first = capture(&mut Vec::new());
            let ok = first.is_ok();
            let _ = opened_tx.send(first);
            if !ok {
                return None;
            }
            pump_frames(
                capture, &job.clock, job.fps, &job.stop, frame_tx, recycle_rx, limit, job.max_outage,
            )
        });

        let start = opened_rx
            .recv()
            .unwrap_or_else(|_| Err("screen capture stopped unexpectedly".into()));
        let written = start.and_then(|()| match job.format {
            RecordFormat::Mp4 => write_mp4(job, &work, frame_rx, recycle_tx, ready),
            RecordFormat::Gif => write_gif(job, &work, frame_rx, recycle_tx, ready),
        });
        // also ends the capture thread when it was the writer that failed
        job.stop.store(true, Ordering::SeqCst);
        let ended = pictures
            .join()
            .unwrap_or_else(|_| Some("Screen capture stopped unexpectedly.".into()));
        written.map(|note| ended.or(note))
    });

    let note = match outcome {
        Ok(note) => note,
        Err(e) => {
            // failed before anything was recorded
            let _ = fs::remove_dir_all(&work);
            return Err(e);
        }
    };
    match assemble(&job.ffmpeg, &work, &job.out_dir, &name)? {
        Some(done) => Ok(Finished {
            path: done.path,
            note: note.or(done.note),
        }),
        None => Err(note.unwrap_or_else(|| "nothing was recorded".into())),
    }
}

fn write_mp4(
    job: &Job,
    work: &Path,
    frames: mpsc::Receiver<RawFrame>,
    recycle: mpsc::Sender<Vec<u8>>,
    ready: &mpsc::Sender<ReadySignal>,
) -> Result<Option<String>, String> {
    let video = work.join(WORK_VIDEO);
    let picked = pick_encoder(&job.ffmpeg, job.width, job.height);
    let spawn = |encoder| PipeEncoder::spawn(&job.ffmpeg, encoder, &video, job.width, job.height, job.fps);
    let mut encoder = spawn(picked)?;

    let audio_file = if job.system_audio {
        Some(fs::File::create(work.join(WORK_AUDIO)).map_err(|e| e.to_string())?)
    } else {
        None
    };
    // everything is running, so recorded time starts now
    *job.clock.lock() = Some(RecordingClock::start(job.format));
    let _ = ready.send(Ok(()));

    thread::scope(|scope| {
        let sound = audio_file.map(|file| {
            scope.spawn(move || {
                let mut out = std::io::BufWriter::new(file);
                crate::system_audio::pump(
                    &mut out,
                    || running_time(&job.clock),
                    &job.stop,
                    crate::system_audio::AudioSource::open,
                )
            })
        });

        let mut note = None;
        let mut may_fall_back = picked != "libx264";
        for frame in frames {
            let mut result = encoder.write(frame.at, &frame.bgra);
            // a graphics card can still refuse this exact size or run out of encoder sessions,
            // which shows right away; the processor always works
            if result.is_err() && may_fall_back && file_len(&video) < 64 * 1024 {
                may_fall_back = false;
                encoder = match spawn("libx264") {
                    Ok(e) => e,
                    Err(e) => {
                        note = Some(e);
                        break;
                    }
                };
                result = encoder.write(frame.at, &frame.bgra);
            }
            let _ = recycle.send(frame.bgra);
            if let Err(e) = result {
                note = Some(format!("The recording ended early because {e}."));
                break;
            }
        }
        job.stop.store(true, Ordering::SeqCst);
        if let Err(e) = encoder.finish() {
            eprintln!("{e}");
            note.get_or_insert_with(|| "The recording ended early because the video encoder failed.".into());
        }
        if let Some(sound) = sound {
            if !matches!(sound.join(), Ok(Ok(()))) {
                note.get_or_insert_with(|| "The sound ends early because it could not be saved.".into());
            }
        }
        Ok(note)
    })
}

fn write_gif(
    job: &Job,
    work: &Path,
    frames: mpsc::Receiver<RawFrame>,
    recycle: mpsc::Sender<Vec<u8>>,
    ready: &mpsc::Sender<ReadySignal>,
) -> Result<Option<String>, String> {
    let file = fs::File::create(work.join(WORK_GIF)).map_err(|e| e.to_string())?;
    *job.clock.lock() = Some(RecordingClock::start(job.format));
    let _ = ready.send(Ok(()));

    let mut out: Option<Encoder<std::io::BufWriter<fs::File>>> = None;
    let mut file = Some(file);
    // a GIF picture stores how long it stays up, which is only known once the next one arrives
    let mut pending: Option<(Duration, Frame<'static>)> = None;
    let mut encode = |frame: RawFrame| -> Result<(), String> {
        let image = scale_down(crate::screen_capture::bgra_to_rgba(job.width, job.height, &frame.bgra)?);
        let _ = recycle.send(frame.bgra);
        let (w, h) = (image.width() as u16, image.height() as u16);
        if let Some(file) = file.take() {
            let mut encoder = Encoder::new(std::io::BufWriter::new(file), w, h, &[]).map_err(|e| e.to_string())?;
            encoder.set_repeat(Repeat::Infinite).map_err(|e| e.to_string())?;
            out = Some(encoder);
        }
        // speed 1 is the slowest quantiser setting and cost ~275 ms per frame; 10 is the
        // crate's balanced setting
        let mut next = Frame::from_rgba_speed(w, h, &mut image.into_raw(), 10);
        next.dispose = DisposalMethod::Background;
        if let (Some((at, mut shown)), Some(encoder)) = (pending.take(), out.as_mut()) {
            shown.delay = centiseconds(at, frame.at);
            encoder.write_frame(&shown).map_err(|e| e.to_string())?;
        }
        pending = Some((frame.at, next));
        Ok(())
    };
    let mut note = None;
    for frame in frames {
        if let Err(e) = encode(frame) {
            note = Some(format!("The recording ended early because it could not be saved: {e}"));
            break;
        }
    }
    let end = job.clock.lock().as_ref().map(|c| c.elapsed()).unwrap_or_default();
    if let (Some((at, mut shown)), Some(encoder)) = (pending.take(), out.as_mut()) {
        shown.delay = centiseconds(at, end).clamp(2, 100);
        if let Err(e) = encoder.write_frame(&shown) {
            note.get_or_insert_with(|| format!("The last picture could not be saved: {e}"));
        }
    }
    Ok(note)
}

/// Rounded from absolute times, so the rounding of single pictures never adds up.
fn centiseconds(from: Duration, to: Duration) -> u16 {
    let cs = |d: Duration| (d.as_millis() as u64 + 5) / 10;
    cs(to).saturating_sub(cs(from)).clamp(2, u16::MAX as u64) as u16
}

// ---------------------------------------------------------------- start, pause, stop

pub struct Region {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

pub struct Options {
    pub fps: u32,
    pub format: String,
    pub system_audio: bool,
    pub cursor: bool,
}

/// `on_end` runs when the recording ends without [`stop_region_recording`] being called; the
/// caller still has to call that to get the file.
pub fn start_region_recording(
    region: Region,
    options: Options,
    on_end: impl FnOnce() + Send + 'static,
) -> Result<(), String> {
    let mut guard = RECORDING.lock();
    if guard.is_some() {
        return Err("a recording is already running".into());
    }
    let Region { x, y, width, height } = region;
    let format = RecordFormat::parse(&options.format);
    let (width, height) = sanitize_even_dimensions(width, height)?;
    let fps = match format {
        RecordFormat::Mp4 => resolve_mp4_fps(x, y, options.fps),
        // GIF pays for every frame in palette quantisation and file size, so it does not
        // want the display refresh rate that MP4 targets
        RecordFormat::Gif if options.fps == 0 => 15,
        RecordFormat::Gif => options.fps.clamp(1, 30),
    };
    let stop = Arc::new(AtomicBool::new(false));
    let clock: SharedClock = Arc::default();
    let job = Job {
        width,
        height,
        fps,
        format,
        system_audio: options.system_audio && format == RecordFormat::Mp4,
        stop: stop.clone(),
        clock: clock.clone(),
        ffmpeg: ffmpeg_binary()?,
        out_dir: recordings_dir()?,
        max_outage: MAX_CAPTURE_OUTAGE,
    };

    ACTIVE.store(true, Ordering::SeqCst);
    let user_stop = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready_rx) = mpsc::channel::<ReadySignal>();
    let asked = user_stop.clone();
    let join = thread::spawn(move || {
        let open = move || {
            let mut capturer = crate::screen_capture::RegionCapturer::new(x, y, width, height, options.cursor)?;
            Ok(move |frame: &mut Vec<u8>| capturer.capture_into(frame))
        };
        let result = record(job, open, &ready_tx);
        // only reaches the caller when the failure happened before readiness was announced
        if let Err(error) = &result {
            let _ = ready_tx.send(Err(error.clone()));
        }
        if !asked.load(Ordering::SeqCst) {
            on_end();
        }
        result
    });

    // starting ffmpeg takes a moment, so wait until pictures flow before reporting success;
    // otherwise the timer on screen runs ahead of the video
    let started = ready_rx
        .recv()
        .unwrap_or_else(|_| Err("recording failed to start".into()));
    if let Err(error) = started {
        user_stop.store(true, Ordering::SeqCst);
        let _ = join.join();
        ACTIVE.store(false, Ordering::SeqCst);
        return Err(error);
    }
    *CLOCK.lock() = Some(clock);
    *guard = Some(ActiveRecording { stop, user_stop, join });
    Ok(())
}

fn resolve_mp4_fps(x: i32, y: i32, requested: u32) -> u32 {
    if requested > 0 {
        return requested.clamp(1, 60);
    }

    xcap::Monitor::from_point(x, y)
        .ok()
        .map(|monitor| monitor.frequency().round() as u32)
        .filter(|frequency| *frequency > 0)
        .unwrap_or(60)
        .clamp(30, 60)
}

pub fn pause_region_recording() -> Result<bool, String> {
    let clock = CLOCK.lock().clone().ok_or("no active recording")?;
    let mut guard = clock.lock();
    let clock = guard.as_mut().ok_or("no active recording")?;
    Ok(clock.toggle_pause())
}

/// Stops and finishes the active recording.
pub fn stop_region_recording() -> Result<Finished, String> {
    let active = RECORDING
        .lock()
        .take()
        .ok_or_else(|| "no active recording".to_string())?;
    *CLOCK.lock() = None;
    active.user_stop.store(true, Ordering::SeqCst);
    active.stop.store(true, Ordering::SeqCst);
    let result = active
        .join
        .join()
        .unwrap_or_else(|_| Err("the recorder stopped unexpectedly; the clip is recovered the next time SnipClip starts".into()));
    ACTIVE.store(false, Ordering::SeqCst);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    const fn s(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn running_without_pauses_is_wall_time() {
        assert_eq!(elapsed_excluding_pauses(s(134), s(0), None), s(134));
    }

    #[test]
    fn finished_pauses_are_subtracted() {
        assert_eq!(elapsed_excluding_pauses(s(100), s(30), None), s(70));
    }

    #[test]
    fn active_pause_freezes_the_clock() {
        // paused at t=40 with 10s of earlier pauses: shows 30s no matter how long we wait
        assert_eq!(elapsed_excluding_pauses(s(60), s(10), Some(s(40))), s(30));
        assert_eq!(elapsed_excluding_pauses(s(600), s(10), Some(s(40))), s(30));
    }

    #[test]
    fn never_underflows() {
        assert_eq!(elapsed_excluding_pauses(s(5), s(9), None), s(0));
        assert_eq!(elapsed_excluding_pauses(s(5), s(0), Some(s(9))), s(5));
    }

    // The tests below record synthetic pictures through the real encoder.

    fn ffmpeg() -> PathBuf {
        crate::ffmpeg::find().expect("the tests need ffmpeg on PATH")
    }

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("snipclip-rec-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const W: u32 = 320;
    const H: u32 = 180;

    fn picture(frame: &mut Vec<u8>) -> Result<(), String> {
        frame.clear();
        frame.resize((W * H * 4) as usize, 200);
        Ok(())
    }

    fn job(dir: &Dir, format: RecordFormat) -> Job {
        Job {
            width: W,
            height: H,
            fps: 30,
            format,
            system_audio: false,
            stop: Arc::default(),
            clock: Arc::default(),
            ffmpeg: ffmpeg(),
            out_dir: dir.0.clone(),
            max_outage: Duration::from_millis(300),
        }
    }

    /// Records until `ms` of real time after the start, or until it ends by itself.
    fn run<C>(job: Job, ms: u64, capture: C) -> Result<Finished, String>
    where
        C: FnMut(&mut Vec<u8>) -> Result<(), String> + Send,
    {
        let stop = job.stop.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            if let Ok(Ok(())) = rx.recv() {
                thread::sleep(Duration::from_millis(ms));
                stop.store(true, Ordering::SeqCst);
            }
        });
        record(job, move || Ok(capture), &tx)
    }

    fn seconds(path: &Path) -> f64 {
        crate::video_edit::media_info(&ffmpeg(), path).unwrap().seconds
    }

    fn leftovers(dir: &Dir) -> usize {
        fs::read_dir(working_dir(&dir.0)).map(|d| d.count()).unwrap_or(0)
    }

    #[test]
    fn a_busy_encoder_does_not_cost_the_end() {
        let clock: SharedClock = Arc::new(Mutex::new(Some(RecordingClock::start(RecordFormat::Mp4))));
        let stop = AtomicBool::new(false);
        let (tx, rx) = mpsc::sync_channel(2);
        let (_keep, recycled) = mpsc::channel();
        let times: Vec<Duration> = thread::scope(|scope| {
            scope.spawn(|| pump_frames(picture, &clock, 30, &stop, tx, recycled, None, Duration::from_secs(1)));
            // nobody takes a picture until the recording is over
            thread::sleep(Duration::from_millis(600));
            stop.store(true, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(100));
            rx.iter().map(|frame| frame.at).collect()
        });
        assert!(times.is_sorted() && *times.last().unwrap() > Duration::from_millis(400), "{times:?}");
        assert!(times.len() <= 4, "skipped pictures must not pile up: {times:?}");
    }

    #[test]
    fn an_encoder_that_hangs_ends_the_recording_instead_of_blocking_it() {
        // runs for a minute and never takes a picture
        let hung = || {
            let mut command = ffmpeg_command(ffmpeg());
            command.args(["-nostdin", "-loglevel", "error", "-f", "lavfi", "-i", "nullsrc=duration=60,realtime"]);
            command.args(["-f", "null", "-"]);
            PipeEncoder::start(command, 320, 180, 30, Duration::from_secs(1)).unwrap()
        };
        let started = Instant::now();
        let mut encoder = hung();
        let mut refused = false;
        for i in 0..100 {
            refused |= encoder.write(Duration::from_millis(i * 33), &[0; 320 * 180 * 4]).is_err();
        }
        assert!(refused);
        assert!(encoder.finish().is_err());
        assert!(hung().finish().is_err());
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    }

    #[test]
    fn pictures_are_taken_at_an_even_pace() {
        let clock: SharedClock = Arc::new(Mutex::new(Some(RecordingClock::start(RecordFormat::Mp4))));
        let stop = AtomicBool::new(false);
        let taken = AtomicUsize::new(0);
        let (tx, rx) = mpsc::sync_channel(2);
        let (_keep, recycled) = mpsc::channel();
        let capture = |_: &mut Vec<u8>| {
            taken.fetch_add(1, Ordering::SeqCst);
            Ok(())
        };
        thread::scope(|scope| {
            scope.spawn(|| pump_frames(&capture, &clock, 60, &stop, tx, recycled, None, Duration::from_secs(1)));
            scope.spawn(|| {
                thread::sleep(Duration::from_secs(1));
                stop.store(true, Ordering::SeqCst);
            });
            // each arrives in its own turn, not in bursts
            let late: Vec<f64> = rx
                .iter()
                .map(|frame| (running_time(&clock).unwrap().as_secs_f64() - frame.at.as_secs_f64()) * 1000.0)
                .collect();
            let mut sorted = late.clone();
            sorted.sort_by(f64::total_cmp);
            println!("ms] late by median {:.2}, worst {:.2}", sorted[sorted.len() / 2], sorted[sorted.len() - 1]);
            // in bursts most would be several pictures late; a busy computer alone stays under one
            assert!(sorted[sorted.len() / 2] < 1000.0 / 60.0, "{late:?}");
        });
        // the second above can last longer on a busy computer
        let due = running_time(&clock).unwrap().as_secs_f64() * 60.0;
        let taken = taken.load(Ordering::SeqCst) as f64;
        assert!(taken >= due / 2.0 && taken <= due + 2.0, "{taken} of {due}");
    }

    #[test]
    fn the_video_is_as_long_as_the_recording() {
        let dir = Dir::new("length");
        let done = run(job(&dir, RecordFormat::Mp4), 1500, picture).unwrap();
        assert_eq!(done.note, None);
        assert!((1.35..1.65).contains(&seconds(&done.path)), "{}", seconds(&done.path));
        assert_eq!(leftovers(&dir), 0);
    }

    #[test]
    fn a_slow_computer_skips_pictures_but_keeps_the_length() {
        let dir = Dir::new("slow");
        let done = run(job(&dir, RecordFormat::Mp4), 1500, |f: &mut Vec<u8>| {
            thread::sleep(Duration::from_millis(120));
            picture(f)
        })
        .unwrap();
        assert!((1.25..1.65).contains(&seconds(&done.path)), "{}", seconds(&done.path));
    }

    #[test]
    fn a_capture_error_keeps_what_was_recorded_and_says_why_it_ended() {
        let dir = Dir::new("error");
        let mut n = 0;
        let done = run(job(&dir, RecordFormat::Mp4), 10_000, move |f: &mut Vec<u8>| {
            n += 1;
            if n > 30 { Err("screen is locked".into()) } else { picture(f) }
        })
        .unwrap();
        assert!(done.note.unwrap().contains("screen is locked"));
        assert!(seconds(&done.path) > 0.7);
    }

    #[test]
    fn a_short_outage_does_not_end_the_recording() {
        let dir = Dir::new("outage");
        let mut n = 0;
        let done = run(job(&dir, RecordFormat::Mp4), 1200, move |f: &mut Vec<u8>| {
            n += 1;
            if (10..13).contains(&n) { Err("busy".into()) } else { picture(f) }
        })
        .unwrap();
        assert_eq!(done.note, None);
        assert!(seconds(&done.path) > 1.0);
    }

    #[test]
    fn a_source_that_never_works_fails_the_start_and_leaves_nothing() {
        let dir = Dir::new("nostart");
        let err = run(job(&dir, RecordFormat::Mp4), 500, |_: &mut Vec<u8>| Err("no screen".into()));
        assert_eq!(err, Err("no screen".into()));
        assert_eq!(leftovers(&dir), 0);
    }

    #[test]
    fn a_paused_stretch_is_left_out() {
        let dir = Dir::new("pause");
        let job = job(&dir, RecordFormat::Mp4);
        let clock = job.clock.clone();
        thread::spawn(move || {
            while clock.lock().is_none() {
                thread::sleep(Duration::from_millis(5));
            }
            thread::sleep(Duration::from_millis(500));
            clock.lock().as_mut().unwrap().toggle_pause();
            thread::sleep(Duration::from_millis(1000));
            clock.lock().as_mut().unwrap().toggle_pause();
        });
        let done = run(job, 2000, picture).unwrap();
        // 2 s with the pause in it. The rest is room for a busy computer.
        assert!((0.8..1.5).contains(&seconds(&done.path)), "{}", seconds(&done.path));
    }

    #[test]
    fn a_gif_plays_at_the_recorded_speed() {
        let dir = Dir::new("gif");
        let done = run(job(&dir, RecordFormat::Gif), 1500, picture).unwrap();
        assert_eq!(done.path.extension().unwrap(), "gif");
        assert!((1.3..1.7).contains(&seconds(&done.path)), "{}", seconds(&done.path));
    }

    /// A folder as a crash leaves it: cut off mid-file, owned by a process that is gone.
    fn crashed(dir: &Dir, name: &str) -> PathBuf {
        let work = working_dir(&dir.0).join(work_name(name, 0));
        fs::create_dir_all(&work).unwrap();
        let video = work.join(WORK_VIDEO);
        let made = run_helper(
            ffmpeg_command(ffmpeg())
                .args(["-loglevel", "error", "-f", "lavfi", "-i", "testsrc=size=320x180:rate=30"])
                .args(["-t", "3", "-c:v", "libx264", "-f", "matroska", "-cluster_time_limit", "500"])
                .arg(&video),
        )
        .unwrap();
        assert!(made.status.success());
        let bytes = fs::read(&video).unwrap();
        fs::write(&video, &bytes[..bytes.len() * 2 / 3]).unwrap();
        work
    }

    #[test]
    fn an_interrupted_recording_is_recovered_with_its_sound() {
        let dir = Dir::new("recover");
        let work = crashed(&dir, "SnipClip_20261228_120000");
        fs::write(work.join(WORK_AUDIO), vec![0u8; 48_000 * 8]).unwrap();
        let found = recover(&ffmpeg(), &dir.0);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, dir.0.join("SnipClip_20261228_120000.mp4"));
        let info = crate::video_edit::media_info(&ffmpeg(), &found[0].path).unwrap();
        assert!(info.seconds > 1.0 && info.has_audio, "{info:?}");
        assert_eq!(leftovers(&dir), 0);
    }

    #[test]
    fn recovery_never_overwrites_and_ignores_the_recording_in_progress() {
        let dir = Dir::new("recover2");
        fs::write(dir.0.join("clip.mp4"), b"mine").unwrap();
        crashed(&dir, "clip");
        let live = working_dir(&dir.0).join(work_name("live", std::process::id()));
        fs::create_dir_all(&live).unwrap();
        fs::write(live.join(WORK_VIDEO), b"data").unwrap();
        let found = recover(&ffmpeg(), &dir.0);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, dir.0.join("clip_2.mp4"));
        assert_eq!(fs::read(dir.0.join("clip.mp4")).unwrap(), b"mine");
        assert!(live.join(WORK_VIDEO).is_file());
    }

    #[test]
    fn an_unconvertible_recording_is_kept_as_it_is() {
        let dir = Dir::new("junk");
        let work = working_dir(&dir.0).join(work_name("odd", 0));
        fs::create_dir_all(&work).unwrap();
        fs::write(work.join(WORK_VIDEO), b"not a video at all").unwrap();
        let found = recover(&ffmpeg(), &dir.0);
        assert_eq!(found[0].path, dir.0.join("odd.mkv"));
        assert_eq!(fs::read(&found[0].path).unwrap(), b"not a video at all");
    }
}
