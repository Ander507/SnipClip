//! Desktop sound (WASAPI loopback) as one continuous 48 kHz stereo f32 stream.

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub const SAMPLE_RATE: u64 = 48_000;
pub const FRAME_BYTES: usize = 8; // f32 stereo

/// Where samples come from. A trait only so the pacing below can be tested without a sound card.
pub trait Samples {
    fn read(&mut self, out: &mut Vec<u8>) -> Result<(), String>;

    /// Whether the computer now plays its sound somewhere else.
    fn left_behind(&self) -> bool {
        false
    }
}

impl Samples for AudioSource {
    fn read(&mut self, out: &mut Vec<u8>) -> Result<(), String> {
        self.read_into(out)
    }

    #[cfg(windows)]
    fn left_behind(&self) -> bool {
        // no device at all is not a new one
        Self::default_device().and_then(|d| d.get_id().ok()).is_some_and(|id| id != self.device)
    }
}

/// Writes exactly one sample per 1/48000 s of `elapsed` until `stop`. `elapsed` returns `None`
/// while recording is paused; sound played then is thrown away.
///
/// Loopback delivers nothing while the system is silent, so gaps are filled with silence. If the
/// device fails (unplugged) silence continues and the next one is picked up within two seconds.
/// When the computer moves its sound to another device, this follows within a second.
///
/// Only fails when `sink` does.
pub fn pump<S: Samples>(
    sink: &mut impl Write,
    elapsed: impl Fn() -> Option<Duration>,
    stop: &AtomicBool,
    open: impl Fn() -> Option<S>,
) -> io::Result<()> {
    let mut written: u64 = 0; // frames
    let mut source = open();
    let mut last_retry = Instant::now();
    let mut last_look = Instant::now();
    let mut buf: Vec<u8> = Vec::new();

    while !stop.load(Ordering::SeqCst) {
        buf.clear();
        if let Some(src) = source.as_mut() {
            if src.read(&mut buf).is_err() {
                source = None;
                last_retry = Instant::now();
            } else if last_look.elapsed() >= Duration::from_secs(1) {
                last_look = Instant::now();
                if src.left_behind() {
                    // keeps the old one while the new one is not ready
                    source = open().or(source);
                }
            }
        } else if last_retry.elapsed() >= Duration::from_secs(2) {
            last_retry = Instant::now();
            source = open();
        }
        let Some(now) = elapsed() else {
            thread::sleep(Duration::from_millis(5));
            continue;
        };
        let expected = now.as_micros() as u64 * SAMPLE_RATE / 1_000_000;

        let mut got = (buf.len() / FRAME_BYTES) as u64;
        // Far ahead of the clock (device clock drift) → drop the excess.
        let ceiling = expected + SAMPLE_RATE / 10;
        if written + got > ceiling {
            got = ceiling.saturating_sub(written);
            buf.truncate(got as usize * FRAME_BYTES);
        }
        // Behind the clock with nothing (or too little) arriving → pad silence, leaving
        // ~20 ms of slack for packets that are merely late.
        if written + got + SAMPLE_RATE * 3 / 100 < expected {
            let pad = (expected - SAMPLE_RATE / 50).saturating_sub(written + got);
            write_silence(sink, pad)?;
            written += pad;
        }
        if got > 0 {
            sink.write_all(&buf)?;
            written += got;
        }
        thread::sleep(Duration::from_millis(5));
    }
    sink.flush()
}

fn write_silence(sink: &mut impl Write, frames: u64) -> io::Result<()> {
    let zeros = [0u8; 8192];
    let mut left = frames as usize * FRAME_BYTES;
    while left > 0 {
        let n = left.min(zeros.len());
        sink.write_all(&zeros[..n])?;
        left -= n;
    }
    Ok(())
}

#[cfg(windows)]
pub struct AudioSource {
    device: String,
    client: wasapi::AudioClient,
    capture: wasapi::AudioCaptureClient,
}

#[cfg(windows)]
impl AudioSource {
    fn default_device() -> Option<wasapi::Device> {
        wasapi::DeviceEnumerator::new().ok()?.get_default_device(&wasapi::Direction::Render).ok()
    }

    pub fn open() -> Option<Self> {
        use wasapi::{initialize_mta, Direction, SampleType, StreamMode, WaveFormat};
        let r = (|| -> Result<Self, String> {
            let _ = initialize_mta();
            let device = Self::default_device().ok_or("no sound device")?;
            let id = device.get_id().map_err(|e| e.to_string())?;
            let mut client = device.get_iaudioclient().map_err(|e| e.to_string())?;
            let format = WaveFormat::new(32, 32, &SampleType::Float, 48_000, 2, None);
            let (_, min_period) = client.get_device_period().map_err(|e| e.to_string())?;
            client
                .initialize_client(
                    &format,
                    &Direction::Capture,
                    &StreamMode::PollingShared {
                        autoconvert: true,
                        buffer_duration_hns: min_period.max(200_000),
                    },
                )
                .map_err(|e| e.to_string())?;
            let capture = client.get_audiocaptureclient().map_err(|e| e.to_string())?;
            client.start_stream().map_err(|e| e.to_string())?;
            Ok(Self { device: id, client, capture })
        })();
        match r {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!("desktop audio unavailable: {e}");
                None
            }
        }
    }

    fn read_into(&mut self, out: &mut Vec<u8>) -> Result<(), String> {
        let mut deque = std::collections::VecDeque::new();
        while self
            .capture
            .get_next_packet_size()
            .map_err(|e| e.to_string())?
            .unwrap_or(0)
            > 0
        {
            self.capture
                .read_from_device_to_deque(&mut deque)
                .map_err(|e| e.to_string())?;
        }
        out.extend(deque);
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for AudioSource {
    fn drop(&mut self) {
        let _ = self.client.stop_stream();
    }
}

#[cfg(not(windows))]
pub struct AudioSource;

#[cfg(not(windows))]
impl AudioSource {
    pub fn open() -> Option<Self> {
        None
    }
    fn read_into(&mut self, _out: &mut Vec<u8>) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// Works for a few reads, then behaves like an unplugged headset.
    struct Unplugged(u32);
    impl Samples for Unplugged {
        fn read(&mut self, out: &mut Vec<u8>) -> Result<(), String> {
            self.0 += 1;
            if self.0 > 3 {
                return Err("device invalidated".into());
            }
            out.extend_from_slice(&[1u8; FRAME_BYTES * 48]);
            Ok(())
        }
    }

    fn run(ms: u64, elapsed: impl Fn(Duration) -> Option<Duration>) -> (Vec<u8>, usize) {
        let stop = AtomicBool::new(false);
        let opened = AtomicUsize::new(0);
        let started = Instant::now();
        let mut out = Vec::new();
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(ms));
                stop.store(true, Ordering::SeqCst);
            });
            pump(
                &mut out,
                || elapsed(started.elapsed()),
                &stop,
                || {
                    opened.fetch_add(1, Ordering::SeqCst);
                    Some(Unplugged(0))
                },
            )
            .unwrap();
        });
        (out, opened.load(Ordering::SeqCst))
    }

    #[test]
    fn a_lost_sound_device_becomes_silence_and_is_reopened() {
        let (out, opened) = run(2300, Some);
        assert_eq!(opened, 2);
        let seconds = out.len() as f64 / FRAME_BYTES as f64 / SAMPLE_RATE as f64;
        assert!((2.1..2.5).contains(&seconds), "{seconds}");
    }

    /// Speakers that go quiet, without an error, when the sound moves to a headset.
    struct Device {
        number: u8,
        opened: Instant,
        last: Instant,
    }
    impl Samples for Device {
        fn read(&mut self, out: &mut Vec<u8>) -> Result<(), String> {
            let frames = self.last.elapsed().as_micros() as u64 * SAMPLE_RATE / 1_000_000;
            self.last = Instant::now();
            if !self.left_behind() {
                out.resize(frames as usize * FRAME_BYTES, self.number);
            }
            Ok(())
        }
        fn left_behind(&self) -> bool {
            self.number == 1 && self.opened.elapsed() > Duration::from_millis(500)
        }
    }

    #[test]
    fn sound_follows_the_computer_to_another_device() {
        for headset_ready in [true, false] {
            let stop = AtomicBool::new(false);
            let opened = AtomicUsize::new(0);
            let started = Instant::now();
            let mut out = Vec::new();
            thread::scope(|scope| {
                scope.spawn(|| {
                    thread::sleep(Duration::from_millis(3000));
                    stop.store(true, Ordering::SeqCst);
                });
                pump(&mut out, || Some(started.elapsed()), &stop, || {
                    let number = opened.fetch_add(1, Ordering::SeqCst) as u8 + 1;
                    // the first try at the headset can come too early
                    let works = headset_ready || number != 2;
                    works.then(|| Device { number, opened: Instant::now(), last: Instant::now() })
                })
                .unwrap();
            });
            let seconds = |bytes: usize| bytes as f64 / FRAME_BYTES as f64 / SAMPLE_RATE as f64;
            let headset = seconds(out.iter().filter(|b| **b > 1).count());
            assert!(headset > 0.7, "headset ready: {headset_ready}, heard for {headset} s");
            assert!((2.7..3.3).contains(&seconds(out.len())));
        }
    }

    /// Reads the real sound device for a moment. Run with `-- --ignored --nocapture`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn the_real_device_is_not_left_behind() {
        let mut source = AudioSource::open().expect("a sound device");
        let started = Instant::now();
        assert!(!source.left_behind());
        println!("ms] looking takes {:.2}", started.elapsed().as_secs_f64() * 1000.0);
        source.read(&mut Vec::new()).unwrap();
        source.device = "another".into();
        assert!(source.left_behind());
    }

    #[test]
    fn nothing_is_written_while_paused() {
        let (out, _) = run(200, |_| None);
        assert!(out.is_empty());
    }
}
