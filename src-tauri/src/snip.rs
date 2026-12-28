use base64::{engine::general_purpose::STANDARD as B64, Engine};
use image::{imageops, ImageBuffer, ImageEncoder, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use xcap::Monitor;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureResult {
    pub data_url: String,
    pub width: u32,
    pub height: u32,
    pub monitor_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VirtualDesktop {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

fn encode_rgba(img: &image::RgbaImage) -> Result<String, String> {
    let mut buf = Cursor::new(Vec::new());
    let encoder = image::codecs::png::PngEncoder::new(&mut buf);
    encoder
        .write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "data:image/png;base64,{}",
        B64.encode(buf.into_inner())
    ))
}

/// Union of all monitor bounds in physical desktop coordinates (xcap fallback).
pub fn virtual_desktop_bounds() -> Result<VirtualDesktop, String> {
    let monitors = Monitor::all().map_err(|e| e.to_string())?;
    if monitors.is_empty() {
        return Err("no monitors found".into());
    }

    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;

    for m in &monitors {
        let mx = m.x();
        let my = m.y();
        let mw = m.width() as i32;
        let mh = m.height() as i32;
        min_x = min_x.min(mx);
        min_y = min_y.min(my);
        max_x = max_x.max(mx + mw);
        max_y = max_y.max(my + mh);
    }

    Ok(VirtualDesktop {
        x: min_x,
        y: min_y,
        width: (max_x - min_x).max(1) as u32,
        height: (max_y - min_y).max(1) as u32,
    })
}

/// Virtual desktop from Tauri's display list (matches window positioning).
pub fn virtual_desktop_from_tauri(app: &tauri::AppHandle) -> Result<VirtualDesktop, String> {
    let monitors = app.available_monitors().map_err(|e| e.to_string())?;
    if monitors.is_empty() {
        return virtual_desktop_bounds();
    }

    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;

    for m in &monitors {
        let pos = m.position();
        let size = m.size();
        min_x = min_x.min(pos.x);
        min_y = min_y.min(pos.y);
        max_x = max_x.max(pos.x.saturating_add(size.width as i32));
        max_y = max_y.max(pos.y.saturating_add(size.height as i32));
    }

    Ok(VirtualDesktop {
        x: min_x,
        y: min_y,
        width: (max_x - min_x).max(1) as u32,
        height: (max_y - min_y).max(1) as u32,
    })
}

/// Map overlay-local physical coords onto absolute desktop space.
pub fn absolutize_region(
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    origin_x: i32,
    origin_y: i32,
    relative: bool,
) -> (i32, i32, u32, u32) {
    if relative {
        // offsetting relative coords with virtual desktop origin to handle negative display positions
        (
            x.saturating_add(origin_x),
            y.saturating_add(origin_y),
            width,
            height,
        )
    } else {
        (x, y, width, height)
    }
}

pub fn capture_primary_monitor() -> Result<CaptureResult, String> {
    let monitors = Monitor::all().map_err(|e| e.to_string())?;
    let monitor = {
        let primary_idx = monitors.iter().position(|m| m.is_primary());
        let mut it = monitors.into_iter();
        match primary_idx {
            Some(i) => it.nth(i),
            None => it.next(),
        }
        .ok_or_else(|| "no monitors found".to_string())?
    };

    let name = monitor.name().to_string();
    let img = monitor.capture_image().map_err(|e| e.to_string())?;
    let width = img.width();
    let height = img.height();
    let data_url = encode_rgba(&img)?;

    Ok(CaptureResult {
        data_url,
        width,
        height,
        monitor_name: name,
    })
}

/// Largest accepted width/height for a requested region (physical pixels).
const MAX_REGION_DIM: u32 = 32_768;

/// Clamp a requested region to the virtual desktop `(x, y, w, h)`. Rejects zero or absurd
/// sizes and regions that do not intersect the desktop. Handles negative origins.
pub fn clamp_region_to_desktop(
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    desktop: (i32, i32, u32, u32),
) -> Result<(i32, i32, u32, u32), String> {
    if width == 0 || height == 0 {
        return Err("selection is empty".into());
    }
    if width > MAX_REGION_DIM || height > MAX_REGION_DIM {
        return Err("selection too large".into());
    }
    let (dx, dy, dw, dh) = desktop;
    let x1 = (x as i64).max(dx as i64);
    let y1 = (y as i64).max(dy as i64);
    let x2 = (x as i64 + width as i64).min(dx as i64 + dw as i64);
    let y2 = (y as i64 + height as i64).min(dy as i64 + dh as i64);
    if x2 <= x1 || y2 <= y1 {
        return Err("selection is outside the desktop".into());
    }
    Ok((x1 as i32, y1 as i32, (x2 - x1) as u32, (y2 - y1) as u32))
}

/// Capture a screen region as raw RGBA pixels (physical desktop coordinates).
pub fn capture_region_rgba(x: i32, y: i32, width: u32, height: u32) -> Result<RgbaImage, String> {
    let vd = virtual_desktop_bounds()?;
    let (x, y, width, height) = clamp_region_to_desktop(x, y, width, height, (vd.x, vd.y, vd.width, vd.height))?;
    if width < 2 || height < 2 {
        return Err("selection too small".into());
    }

    #[cfg(windows)]
    {
        if let Ok(mut capturer) = crate::screen_capture::RegionCapturer::new(x, y, width, height, false) {
            let mut scratch = vec![0u8; capturer.frame_bytes()];
            if let Ok(img) = capturer.capture_rgba(&mut scratch) {
                return Ok(img);
            }
        }
    }

    capture_region_rgba_xcap(x, y, width, height)
}

fn capture_region_rgba_xcap(x: i32, y: i32, width: u32, height: u32) -> Result<RgbaImage, String> {
    let monitors = Monitor::all().map_err(|e| e.to_string())?;
    if monitors.is_empty() {
        return Err("no monitors found".into());
    }

    let sel_r = x.saturating_add(width as i32);
    let sel_b = y.saturating_add(height as i32);

    let mut canvas: RgbaImage = ImageBuffer::from_pixel(width, height, Rgba([0, 0, 0, 255]));
    let mut pasted = false;

    for monitor in &monitors {
        let mx = monitor.x();
        let my = monitor.y();
        let mw = monitor.width() as i32;
        let mh = monitor.height() as i32;
        let mr = mx + mw;
        let mb = my + mh;

        let ix1 = x.max(mx);
        let iy1 = y.max(my);
        let ix2 = sel_r.min(mr);
        let iy2 = sel_b.min(mb);
        if ix2 <= ix1 || iy2 <= iy1 {
            continue;
        }

        let img = monitor.capture_image().map_err(|e| e.to_string())?;
        let local_x = (ix1 - mx).max(0) as u32;
        let local_y = (iy1 - my).max(0) as u32;
        let crop_w = ((ix2 - ix1) as u32)
            .min(img.width().saturating_sub(local_x))
            .max(1);
        let crop_h = ((iy2 - iy1) as u32)
            .min(img.height().saturating_sub(local_y))
            .max(1);

        let cropped = imageops::crop_imm(&img, local_x, local_y, crop_w, crop_h).to_image();
        let dest_x = (ix1 - x).max(0) as i64;
        let dest_y = (iy1 - y).max(0) as i64;
        imageops::overlay(&mut canvas, &cropped, dest_x, dest_y);
        pasted = true;
    }

    if !pasted {
        let monitor = &monitors[0];
        let mx = monitor.x();
        let my = monitor.y();
        let img = monitor.capture_image().map_err(|e| e.to_string())?;
        let local_x = (x - mx).max(0) as u32;
        let local_y = (y - my).max(0) as u32;
        let max_w = img.width().saturating_sub(local_x);
        let max_h = img.height().saturating_sub(local_y);
        let w = width.min(max_w).max(1);
        let h = height.min(max_h).max(1);
        return Ok(imageops::crop_imm(&img, local_x, local_y, w, h).to_image());
    }

    Ok(canvas)
}

/// Capture a screen region using physical pixel coordinates (absolute desktop space), or
/// overlay-local ones when `origin` is given. Selections spanning monitors are stitched.
pub fn capture_screen_region_ex(
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    origin: Option<(i32, i32)>,
    relative: bool,
) -> Result<CaptureResult, String> {
    let (origin_x, origin_y) = origin.unwrap_or_else(|| {
        virtual_desktop_bounds()
            .map(|d| (d.x, d.y))
            .unwrap_or((0, 0))
    });
    let (x, y, width, height) =
        absolutize_region(x, y, width, height, origin_x, origin_y, relative);

    let canvas = capture_region_rgba(x, y, width, height)?;
    let monitors = Monitor::all().map_err(|e| e.to_string())?;
    let monitor_name = monitor_name_for_selection(x, y, width, height, &monitors);
    let data_url = encode_rgba(&canvas)?;
    Ok(CaptureResult {
        data_url,
        width: canvas.width(),
        height: canvas.height(),
        monitor_name,
    })
}

fn monitor_name_for_selection(
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    monitors: &[Monitor],
) -> String {
    if monitors.len() <= 1 {
        return monitors
            .first()
            .map(|m| m.name().to_string())
            .unwrap_or_else(|| "display".into());
    }

    let cx = x + (width as i32) / 2;
    let cy = y + (height as i32) / 2;
    for monitor in monitors {
        let mx = monitor.x();
        let my = monitor.y();
        let mr = mx + monitor.width() as i32;
        let mb = my + monitor.height() as i32;
        if cx >= mx && cx < mr && cy >= my && cy < mb {
            return monitor.name().to_string();
        }
    }
    "multi".into()
}

pub fn save_png_data_url(data_url: &str, path: &str) -> Result<(), String> {
    let b64 = data_url
        .strip_prefix("data:image/png;base64,")
        .or_else(|| data_url.strip_prefix("data:image/jpeg;base64,"))
        .ok_or_else(|| "invalid data url".to_string())?;
    let bytes = B64.decode(b64).map_err(|e| e.to_string())?;
    std::fs::write(path, bytes).map_err(|e| e.to_string())
}

/// Build a `CaptureResult` from raw PNG bytes (from the Linux desktop portal).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn capture_result_from_png_bytes(
    png_bytes: &[u8],
    monitor_name: &str,
) -> Result<CaptureResult, String> {
    let img = image::load_from_memory(png_bytes).map_err(|e| e.to_string())?;
    let rgba = img.to_rgba8();
    let width = rgba.width();
    let height = rgba.height();
    let data_url = encode_rgba(&rgba)?;
    Ok(CaptureResult {
        data_url,
        width,
        height,
        monitor_name: monitor_name.to_string(),
    })
}

#[cfg(test)]
mod clamp_tests {
    use super::clamp_region_to_desktop;

    const DESK: (i32, i32, u32, u32) = (-1920, -200, 3840, 1280);

    #[test]
    fn inside_unchanged() {
        assert_eq!(clamp_region_to_desktop(10, 10, 100, 50, DESK), Ok((10, 10, 100, 50)));
    }

    #[test]
    fn negative_origin_inside() {
        assert_eq!(
            clamp_region_to_desktop(-1900, -150, 200, 100, DESK),
            Ok((-1900, -150, 200, 100))
        );
    }

    #[test]
    fn partially_outside_is_clamped() {
        assert_eq!(
            clamp_region_to_desktop(-2000, -300, 200, 200, DESK),
            Ok((-1920, -200, 120, 100))
        );
        assert_eq!(
            clamp_region_to_desktop(1900, 1000, 500, 500, DESK),
            Ok((1900, 1000, 20, 80))
        );
    }

    #[test]
    fn oversize_rejected_or_clamped() {
        assert!(clamp_region_to_desktop(0, 0, 100_000, 100, DESK).is_err());
        assert!(clamp_region_to_desktop(0, 0, u32::MAX, u32::MAX, DESK).is_err());
        assert_eq!(
            clamp_region_to_desktop(-5000, -5000, 20_000, 20_000, DESK),
            Ok(DESK)
        );
    }

    #[test]
    fn zero_and_disjoint_rejected() {
        assert!(clamp_region_to_desktop(0, 0, 0, 10, DESK).is_err());
        assert!(clamp_region_to_desktop(0, 0, 10, 0, DESK).is_err());
        assert!(clamp_region_to_desktop(5000, 0, 10, 10, DESK).is_err());
        assert!(clamp_region_to_desktop(i32::MAX, i32::MAX, 10, 10, DESK).is_err());
    }
}
