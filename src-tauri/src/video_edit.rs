use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use crate::recording::{
    ffmpeg_binary, ffmpeg_command, free_path, h264_args, pick_encoder, recordings_dir, run_helper,
    sanitize_even_dimensions, working_dir, COLOR_TAGS, TO_VIDEO_COLORS,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CropParams {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoEditorPayload {
    pub file_path: String,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub vault_id: Option<i64>,
    /// Just recorded: saving an edit replaces the original instead of adding to it.
    #[serde(default)]
    pub is_draft: bool,
    /// Something the user should know about this recording.
    #[serde(default)]
    pub note: Option<String>,
}

fn even(n: u32) -> u32 {
    n - (n % 2)
}

fn sanitize_crop(crop: &CropParams) -> Result<(u32, u32, u32, u32), String> {
    let (w, h) = sanitize_even_dimensions(crop.width.max(2), crop.height.max(2))?;
    let x = even(crop.x);
    let y = even(crop.y);
    Ok((x, y, w, h))
}

fn is_gif(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gif"))
}

fn run_ffmpeg(ffmpeg: &Path, args: &[String]) -> Result<(), String> {
    let output = run_helper(ffmpeg_command(ffmpeg).arg("-nostdin").args(args))
        .map_err(|e| format!("failed to run ffmpeg: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<&str> = stderr.lines().collect();
    Err(format!("ffmpeg failed:\n{}", lines[lines.len().saturating_sub(12)..].join("\n")))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MediaInfo {
    pub seconds: f64,
    pub width: u32,
    pub height: u32,
    pub has_audio: bool,
}

/// Length and size of a clip, read from what `ffmpeg -i` prints.
pub fn media_info(ffmpeg: &Path, file: &Path) -> Result<MediaInfo, String> {
    let out = run_helper(ffmpeg_command(ffmpeg).args(["-hide_banner", "-nostdin", "-i"]).arg(file))
        .map_err(|e| format!("failed to run ffmpeg: {e}"))?;
    parse_media_info(&String::from_utf8_lossy(&out.stderr))
        .ok_or_else(|| "this file is not a readable video".into())
}

fn parse_media_info(text: &str) -> Option<MediaInfo> {
    let video = text.lines().find(|l| l.contains("Video:"))?;
    let (width, height) = video
        .split([',', ' '])
        .filter_map(|tok| {
            let (w, h) = tok.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .find(|(w, h): &(u32, u32)| *w > 0 && *h > 0)?;
    let seconds = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("Duration: "))
        .and_then(|l| l.split(',').next())
        .and_then(|t| {
            t.split(':')
                .try_fold(0.0, |sum, part| Some(sum * 60.0 + part.parse::<f64>().ok()?))
        })
        .unwrap_or(0.0);
    Some(MediaInfo {
        seconds,
        width,
        height,
        has_audio: text.contains("Audio:"),
    })
}

/// A video copy of a GIF for the editor. A GIF cannot be paused, searched or measured by the
/// browser, which left its length at zero and the Save button disabled for good.
pub fn gif_preview(ffmpeg: &Path, gif: &Path, recordings: &Path) -> Result<PathBuf, String> {
    let dir = working_dir(recordings);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let out = dir.join(format!("{PREVIEW_PREFIX}{}.mp4", uuid::Uuid::new_v4().simple()));
    let mut args: Vec<String> = [
        "-y", "-hide_banner", "-loglevel", "error", "-i", &gif.to_string_lossy(),
        "-vf", &format!("pad=ceil(iw/2)*2:ceil(ih/2)*2,{TO_VIDEO_COLORS}"),
        // a picture every few frames keeps seeking instant
        "-c:v", "libx264", "-preset", "ultrafast", "-crf", "18", "-g", "5", "-an",
        "-movflags", "+faststart",
    ]
    .map(String::from)
    .to_vec();
    args.extend(COLOR_TAGS.map(String::from));
    args.push(out.to_string_lossy().into_owned());
    run_ffmpeg(ffmpeg, &args).inspect_err(|_| {
        let _ = fs::remove_file(&out);
    })?;
    Ok(out)
}

const PREVIEW_PREFIX: &str = "preview-";

/// Previews are only needed while the editor shows them.
pub fn clear_previews(recordings: &Path) {
    let Ok(entries) = fs::read_dir(working_dir(recordings)) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with(PREVIEW_PREFIX) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Process a recorded clip: trim, optional crop/mute, and mp4/gif export.
pub fn process_video_clip(
    input_path: &str,
    output_format: &str,
    start_sec: f32,
    end_sec: f32,
    crop: Option<&CropParams>,
    mute_audio: bool,
) -> Result<String, String> {
    let dir = recordings_dir()?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    export_clip(
        &ffmpeg_binary()?, &dir, Path::new(input_path), output_format, start_sec, end_sec, crop, mute_audio,
    )
    .map(|p| p.to_string_lossy().into_owned())
}

#[allow(clippy::too_many_arguments)]
fn export_clip(
    ffmpeg: &Path,
    out_dir: &Path,
    input: &Path,
    output_format: &str,
    start_sec: f32,
    end_sec: f32,
    crop: Option<&CropParams>,
    mute_audio: bool,
) -> Result<PathBuf, String> {
    if !input.is_file() {
        return Err("recording file not found".into());
    }
    let start = start_sec.max(0.0);
    let duration = (end_sec - start).max(0.05);
    let wants_gif = output_format.eq_ignore_ascii_case("gif");
    let input_is_gif = is_gif(input);
    let crop = crop.map(sanitize_crop).transpose()?;

    // Copying can only begin at a keyframe, so a trimmed start would leave the seconds before it
    // in the file: hidden by players, but there for anyone who receives it. Only a clip that
    // keeps its beginning is copied.
    let copy = !wants_gif && !input_is_gif && crop.is_none() && start < 0.01;

    let name = format!("SnipClip_{}", chrono::Local::now().format("%Y%m%d_%H%M%S"));
    let out = free_path(out_dir, &name, if wants_gif { "gif" } else { "mp4" });
    let strings = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();

    let mut args = strings(&["-y", "-hide_banner", "-loglevel", "error"]);
    let seek = ["-ss".to_string(), format!("{start:.3}")];
    // ffmpeg cannot jump inside a GIF, only read through it
    if !input_is_gif {
        args.extend(seek.clone());
    }
    args.extend(["-i".into(), input.to_string_lossy().into_owned()]);
    if input_is_gif {
        args.extend(seek);
    }
    args.extend(["-t".into(), format!("{duration:.3}")]);

    let crop_filter = crop.map(|(x, y, w, h)| format!("crop={w}:{h}:{x}:{y},"));
    let crop_filter = crop_filter.as_deref().unwrap_or("");
    if wants_gif {
        // two passes, so the colours are picked for this clip
        args.extend([
            "-filter_complex".into(),
            format!("[0:v]{crop_filter}fps=15,split[a][b];[a]palettegen[p];[b][p]paletteuse"),
            "-an".into(),
        ]);
    } else {
        args.extend(strings(&["-map", "0:v:0"]));
        if !mute_audio {
            args.extend(strings(&["-map", "0:a:0?"]));
        }
        if copy {
            args.extend(strings(&["-c", "copy"]));
        } else {
            let (w, h) = match crop {
                Some((_, _, w, h)) => (w, h),
                None => media_info(ffmpeg, input).map(|i| (i.width, i.height))?,
            };
            args.extend([
                "-vf".into(),
                format!("{crop_filter}pad=ceil(iw/2)*2:ceil(ih/2)*2,{TO_VIDEO_COLORS}"),
            ]);
            args.extend(strings(&COLOR_TAGS));
            args.extend(strings(&h264_args(pick_encoder(ffmpeg, w, h))));
            args.extend(strings(&["-c:a", "aac", "-b:a", "192k"]));
        }
        args.extend(strings(&["-movflags", "+faststart"]));
    }
    args.push(out.to_string_lossy().into_owned());

    let result = run_ffmpeg(ffmpeg, &args).and_then(|()| {
        if fs::metadata(&out).map(|m| m.len()).unwrap_or(0) == 0 {
            return Err("ffmpeg produced an empty output file".into());
        }
        Ok(())
    });
    if let Err(e) = result {
        let _ = fs::remove_file(&out);
        return Err(e);
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// How green pure green is in the first and the last picture, and whether players are told
    /// how to read it. 173 is right for the colours HD players expect; the old ones give 145.
    pub(crate) fn greens(video: &Path) -> (u8, u8, bool) {
        let run = |args: &[&str]| std::process::Command::new(ffmpeg()).arg("-i").arg(video).args(args).output().unwrap();
        let raw = run(&["-map", "0:v", "-pix_fmt", "yuv420p", "-f", "rawvideo", "-"]);
        let info = String::from_utf8_lossy(&raw.stderr).into_owned();
        let (w, h) = media_info(&ffmpeg(), video).map(|i| (i.width as usize, i.height as usize)).unwrap();
        let last = raw.stdout.len() - w * h * 3 / 2;
        let line = info.lines().find(|l| l.contains("Video:")).unwrap();
        (raw.stdout[w * h / 2 + w / 2], raw.stdout[last + w * h / 2 + w / 2], line.contains("tv, bt709"))
    }

    pub(crate) fn is_green(video: &Path) -> bool {
        let (first, last, told) = greens(video);
        println!("{first} {last} {told}");
        first.abs_diff(173) <= 2 && last.abs_diff(173) <= 2 && told
    }

    #[test]
    fn a_gif_keeps_its_colours() {
        let dir = Dir::new("colours");
        let gif = dir.0.join("green.gif");
        dir.make(&gif, &["-f", "lavfi", "-i", "color=lime:size=320x180:rate=10", "-t", "1"]);
        assert!(is_green(&gif_preview(&ffmpeg(), &gif, &dir.0).unwrap()));
        assert!(is_green(&export_clip(&ffmpeg(), &dir.0, &gif, "mp4", 0.0, 1.0, None, true).unwrap()));
    }

    fn ffmpeg() -> PathBuf {
        crate::ffmpeg::find().expect("the tests need ffmpeg on PATH")
    }

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("snipclip-edit-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        /// 6 s of moving picture and sound with one keyframe, the worst case for copying.
        fn clip(&self) -> PathBuf {
            let out = self.0.join("in.mp4");
            self.make(&out, &["-f", "lavfi", "-i", "testsrc=size=320x180:rate=30", "-f", "lavfi", "-i", "sine",
                "-t", "6", "-g", "600", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"]);
            out
        }
        fn gif(&self) -> PathBuf {
            let out = self.0.join("in.gif");
            self.make(&out, &["-f", "lavfi", "-i", "testsrc=size=321x181:rate=10", "-t", "3"]);
            out
        }
        fn make(&self, out: &Path, args: &[&str]) {
            let made = run_helper(ffmpeg_command(ffmpeg()).args(["-loglevel", "error"]).args(args).arg(out)).unwrap();
            assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Length including pictures that players are told to skip.
    fn stored_pictures(file: &Path) -> usize {
        let out = run_helper(
            ffmpeg_command(ffmpeg())
                .args(["-hide_banner", "-nostdin", "-ignore_editlist", "1", "-i"])
                .arg(file)
                .args(["-map", "0:v", "-c", "copy", "-f", "framecrc", "-"]),
        )
        .unwrap();
        String::from_utf8_lossy(&out.stdout).lines().filter(|l| !l.starts_with('#')).count()
    }

    #[test]
    fn trimmed_footage_is_not_in_the_exported_file() {
        let dir = Dir::new("trim");
        let out = export_clip(&ffmpeg(), &dir.0, &dir.clip(), "mp4", 4.0, 5.0, None, false).unwrap();
        let info = media_info(&ffmpeg(), &out).unwrap();
        assert!((0.9..1.2).contains(&info.seconds) && info.has_audio, "{info:?}");
        assert!(stored_pictures(&out) <= 32, "{}", stored_pictures(&out));
    }

    #[test]
    fn cutting_only_the_end_drops_the_rest() {
        let dir = Dir::new("end");
        let out = export_clip(&ffmpeg(), &dir.0, &dir.clip(), "mp4", 0.0, 2.0, None, true).unwrap();
        let info = media_info(&ffmpeg(), &out).unwrap();
        assert!((1.9..2.2).contains(&info.seconds) && !info.has_audio, "{info:?}");
        assert!(stored_pictures(&out) <= 64, "{}", stored_pictures(&out));
    }

    #[test]
    fn a_gif_can_be_previewed_trimmed_and_converted() {
        let dir = Dir::new("gif");
        let gif = dir.gif();
        let preview = gif_preview(&ffmpeg(), &gif, &dir.0).unwrap();
        let seconds = |p: &Path| media_info(&ffmpeg(), p).unwrap().seconds;
        assert!((2.8..3.2).contains(&seconds(&preview)), "{}", seconds(&preview));
        for format in ["gif", "mp4"] {
            let out = export_clip(&ffmpeg(), &dir.0, &gif, format, 1.0, 2.0, None, false).unwrap();
            assert!((0.8..1.3).contains(&seconds(&out)), "{format} {}", seconds(&out));
        }
        clear_previews(&dir.0);
        assert!(!preview.exists() && gif.exists());
    }

    #[test]
    fn crop_sets_the_size() {
        let dir = Dir::new("crop");
        let crop = CropParams { x: 11, y: 10, width: 101, height: 80 };
        let out = export_clip(&ffmpeg(), &dir.0, &dir.clip(), "mp4", 0.0, 1.0, Some(&crop), false).unwrap();
        let info = media_info(&ffmpeg(), &out).unwrap();
        assert_eq!((info.width, info.height), (100, 80));
    }

    #[test]
    fn reads_length_and_size() {
        let text = "  Duration: 01:02:03.50, start: 0.0, bitrate: 1\n  Stream #0:0: Video: h264 (High) (avc1 / 0x31637661), yuv420p(tv), 1920x1080 [SAR 1:1], 60 fps\n";
        let info = parse_media_info(text).unwrap();
        assert_eq!((info.seconds, info.width, info.height, info.has_audio), (3723.5, 1920, 1080, false));
        assert_eq!(parse_media_info("Invalid data found"), None);
    }
}
