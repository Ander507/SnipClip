//! Pictures of screens that are in HDR mode.
//!
//! There, Windows counts brightness on an open scale where 1.0 is 80 nits, and shows ordinary
//! white at a brightness the user picks, often 200 nits or more. A plain 8-bit capture has no
//! room above 1.0. So the picture is read as it is, divided by that white, and only then made
//! 8-bit: everything that is not HDR gets exactly the colours it has on a normal screen.

use std::time::{Duration, Instant};
use windows::core::Interface;
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

fn half_to_f32(half: u16) -> f32 {
    let (exponent, fraction) = ((half >> 10) & 31, (half & 1023) as f32 / 1024.0);
    let size = match exponent {
        0 => fraction * 2f32.powi(-14),
        31 => 65504.0,
        e => (1.0 + fraction) * 2f32.powi(e as i32 - 15),
    };
    if half & 0x8000 != 0 { -size } else { size }
}

fn to_srgb(linear: f32) -> u8 {
    let v = linear.clamp(0.0, 1.0);
    let v = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (v * 255.0).round() as u8
}

/// Turns the numbers of an HDR screen into ordinary colours.
struct Converter {
    white: f32,
    /// The highest number that is not brighter than white. Negative ones start at 0x8000.
    limit: u16,
    /// The answer for each of the 65,536 possible numbers.
    table: Vec<u8>,
}

impl Converter {
    fn new(white: f32) -> Self {
        let table = (0..=u16::MAX).map(|half| to_srgb(half_to_f32(half) / white)).collect();
        let limit = (0..0x7c00).rev().find(|half| half_to_f32(*half) <= white).unwrap_or(0);
        Self { white, limit, table }
    }

    fn bgr(&self, pixel: [u16; 3]) -> [u8; 3] {
        if pixel.iter().all(|half| *half <= self.limit || *half >= 0x8000) {
            let [r, g, b] = pixel.map(|half| self.table[half as usize]);
            return [b, g, r];
        }
        let [r, g, b] = pixel.map(|half| half_to_f32(half) / self.white);
        let brightest = r.max(g).max(b);
        // Brighter than white can't be shown. Cutting off each colour by itself would turn
        // orange fire yellow, so keep the hue and let it fade towards white instead.
        let fade = 0.5 * (1.0 - 1.0 / brightest);
        [b, g, r].map(|c| {
            let c = c.max(0.0) / brightest;
            to_srgb(c + (1.0 - c) * fade)
        })
    }
}

/// Where a desktop pixel is in the picture Windows hands over, which is never rotated.
/// `size` is that of the screen as it is seen.
fn unrotated(rotation: DXGI_MODE_ROTATION, (x, y): (usize, usize), size: (usize, usize)) -> (usize, usize) {
    match rotation {
        DXGI_MODE_ROTATION_ROTATE90 => (y, size.0 - 1 - x),
        DXGI_MODE_ROTATION_ROTATE180 => (size.0 - 1 - x, size.1 - 1 - y),
        DXGI_MODE_ROTATION_ROTATE270 => (size.1 - 1 - y, x),
        _ => (x, y),
    }
}

/// The part of an area that lies on one screen.
pub struct ScreenPart {
    output: IDXGIOutput5,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: Option<IDXGIOutputDuplication>,
    staging: ID3D11Texture2D,
    converter: Converter,
    screen: RECT,
    rotation: DXGI_MODE_ROTATION,
    /// In the area: left, top, width, height.
    place: (usize, usize, usize, usize),
    /// On the screen: left, top.
    from: (usize, usize),
    /// The part as last seen. Windows only sends a picture when something changed.
    last: Vec<u8>,
    seen: bool,
    last_try: Instant,
}

/// The parts of an area that are on HDR screens. Empty on an ordinary PC, or when Windows
/// refuses, and then the plain capture is used as it is. `any` takes every screen, for tests.
pub fn parts(x: i32, y: i32, width: u32, height: u32, any: bool) -> Vec<ScreenPart> {
    let area = RECT { left: x, top: y, right: x + width as i32, bottom: y + height as i32 };
    let mut found = Vec::new();
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return found;
        };
        for adapter in (0..).map_while(|i| factory.EnumAdapters1(i).ok()) {
            for output in (0..).map_while(|i| adapter.EnumOutputs(i).ok()) {
                match ScreenPart::open(&adapter, &output, area, any) {
                    Ok(Some(part)) => found.push(part),
                    Ok(None) => {}
                    Err(e) => eprintln!("HDR capture not available: {e}"),
                }
            }
        }
    }
    found
}

impl ScreenPart {
    unsafe fn open(
        adapter: &IDXGIAdapter1,
        output: &IDXGIOutput,
        area: RECT,
        any: bool,
    ) -> windows::core::Result<Option<Self>> {
        let desc = output.cast::<IDXGIOutput6>()?.GetDesc1()?;
        let hdr = desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
        let screen = desc.DesktopCoordinates;
        let (left, top) = (area.left.max(screen.left), area.top.max(screen.top));
        let (right, bottom) = (area.right.min(screen.right), area.bottom.min(screen.bottom));
        if !(hdr || any) || right <= left || bottom <= top {
            return Ok(None);
        }
        let (width, height) = ((right - left) as usize, (bottom - top) as usize);

        let (mut device, mut context) = (None, None);
        D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let (Some(device), Some(context)) = (device, context) else {
            return Ok(None);
        };
        let sideways = matches!(desc.Rotation, DXGI_MODE_ROTATION_ROTATE90 | DXGI_MODE_ROTATION_ROTATE270);
        let mut staging = None;
        device.CreateTexture2D(
            &D3D11_TEXTURE2D_DESC {
                Width: if sideways { height } else { width } as u32,
                Height: if sideways { width } else { height } as u32,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..Default::default()
            },
            None,
            Some(&mut staging),
        )?;
        let Some(staging) = staging else {
            return Ok(None);
        };
        let white = if hdr { white_level(&desc.DeviceName).unwrap_or(1.0) } else { 1.0 };
        let mut part = Self {
            output: output.cast()?,
            device,
            context,
            duplication: None,
            staging,
            converter: Converter::new(white),
            screen,
            rotation: desc.Rotation,
            place: ((left - area.left) as usize, (top - area.top) as usize, width, height),
            from: ((left - screen.left) as usize, (top - screen.top) as usize),
            last: vec![0; width * height * 4],
            seen: false,
            last_try: Instant::now(),
        };
        part.connect()?;
        // The first picture can take a moment
        let started = Instant::now();
        while !part.seen && started.elapsed() < Duration::from_millis(500) {
            part.update(50);
        }
        Ok(part.seen.then_some(part))
    }

    unsafe fn connect(&mut self) -> windows::core::Result<()> {
        self.duplication = None;
        self.last_try = Instant::now();
        // Windows only gives HDR to programs that handle different screens properly
        let before = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let result = self.output.DuplicateOutput1(&self.device, 0, &[DXGI_FORMAT_R16G16B16A16_FLOAT]);
        if !before.is_invalid() {
            SetThreadDpiAwarenessContext(before);
        }
        self.duplication = Some(result?);
        Ok(())
    }

    /// Takes over what changed on the screen, waiting for it at most `wait` milliseconds.
    unsafe fn update(&mut self, wait: u32) {
        let Some(duplication) = self.duplication.clone() else {
            // Lost for a moment, by the lock screen or a game going full screen
            if self.last_try.elapsed() > Duration::from_millis(500) {
                let _ = self.connect();
            }
            return;
        };
        let (mut info, mut resource) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
        match duplication.AcquireNextFrame(wait, &mut info, &mut resource) {
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return,
            Err(_) => {
                self.duplication = None;
                return;
            }
            Ok(()) => {}
        }
        // Zero: only the pointer moved
        if info.LastPresentTime != 0 {
            if let Some(Ok(texture)) = resource.map(|r| r.cast::<ID3D11Texture2D>()) {
                self.seen |= self.convert(&texture).is_ok();
            }
        }
        let _ = duplication.ReleaseFrame();
    }

    unsafe fn convert(&mut self, texture: &ID3D11Texture2D) -> windows::core::Result<()> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        if desc.Format != DXGI_FORMAT_R16G16B16A16_FLOAT {
            return Err(DXGI_ERROR_UNSUPPORTED.into());
        }
        let (_, _, width, height) = self.place;
        let size = (
            (self.screen.right - self.screen.left) as usize,
            (self.screen.bottom - self.screen.top) as usize,
        );
        let (rotation, from) = (self.rotation, self.from);
        let find = |x: usize, y: usize| unrotated(rotation, (from.0 + x, from.1 + y), size);
        let (a, b) = (find(0, 0), find(width - 1, height - 1));
        let (left, top) = (a.0.min(b.0), a.1.min(b.1));
        let area = D3D11_BOX {
            left: left as u32,
            top: top as u32,
            front: 0,
            right: a.0.max(b.0) as u32 + 1,
            bottom: a.1.max(b.1) as u32 + 1,
            back: 1,
        };
        self.context.CopySubresourceRegion(&self.staging, 0, 0, 0, 0, texture, 0, Some(&area));
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        self.context.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        let row_length = mapped.RowPitch as usize / 2;
        let rows = (area.bottom - area.top) as usize;
        let source = std::slice::from_raw_parts(mapped.pData.cast::<u16>(), row_length * rows);

        let converter = &self.converter;
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 8);
        let chunk = height.div_ceil(threads);
        std::thread::scope(|scope| {
            for (i, target) in self.last.chunks_mut(chunk * width * 4).enumerate() {
                scope.spawn(move || {
                    for (row, line) in target.chunks_exact_mut(width * 4).enumerate() {
                        let at = |x: usize| {
                            let (sx, sy) = find(x, i * chunk + row);
                            ((sy - top) * row_length + (sx - left) * 4) as isize
                        };
                        // The next pixel is always equally far away, in whatever direction
                        let (mut from, step) = (at(0), if width > 1 { at(1) - at(0) } else { 0 });
                        for pixel in line.chunks_exact_mut(4) {
                            let [r, g, b, _] = source[from as usize..][..4] else { unreachable!() };
                            let bgr = converter.bgr([r, g, b]);
                            pixel.copy_from_slice(&[bgr[0], bgr[1], bgr[2], 255]);
                            from += step;
                        }
                    }
                });
            }
        });
        self.context.Unmap(&self.staging, 0);
        Ok(())
    }

    /// Puts this part into a BGRA picture of the whole area.
    pub fn paint(&mut self, picture: &mut [u8], picture_width: usize) {
        unsafe { self.update(0) };
        let (left, top, width, _) = self.place;
        for (row, line) in self.last.chunks_exact(width * 4).enumerate() {
            let at = ((top + row) * picture_width + left) * 4;
            picture[at..at + width * 4].copy_from_slice(line);
        }
    }
}

/// How bright the user set ordinary white on this screen, on the scale where 1.0 is 80 nits.
unsafe fn white_level(device_name: &[u16; 32]) -> Option<f32> {
    let (mut paths, mut modes) = (0, 0);
    GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes).ok().ok()?;
    let mut path_list = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
    let mut mode_list = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
    QueryDisplayConfig(
        QDC_ONLY_ACTIVE_PATHS, &mut paths, path_list.as_mut_ptr(), &mut modes, mode_list.as_mut_ptr(), None,
    )
    .ok()
    .ok()?;
    path_list.truncate(paths as usize);
    path_list.iter().find_map(|path| {
        let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
        name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
        name.header.size = std::mem::size_of_val(&name) as u32;
        name.header.adapterId = path.sourceInfo.adapterId;
        name.header.id = path.sourceInfo.id;
        if DisplayConfigGetDeviceInfo(&mut name.header) != 0 || name.viewGdiDeviceName != *device_name {
            return None;
        }
        let mut level = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
        level.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
        level.header.size = std::mem::size_of_val(&level) as u32;
        level.header.adapterId = path.targetInfo.adapterId;
        level.header.id = path.targetInfo.id;
        let ok = DisplayConfigGetDeviceInfo(&mut level.header) == 0 && level.SDRWhiteLevel > 0;
        ok.then_some(level.SDRWhiteLevel as f32 / 1000.0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_half(value: f32) -> u16 {
        let halves: Vec<u16> = (0..0x7c00).collect();
        let above = halves.partition_point(|half| half_to_f32(*half) < value) as u16;
        let below = above.saturating_sub(1);
        if half_to_f32(above) - value < value - half_to_f32(below) { above } else { below }
    }

    fn linear(c: u8) -> f32 {
        let v = c as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    }

    #[test]
    fn ordinary_colours_come_back_exactly_at_any_brightness() {
        for white in [1.0, 2.5, 6.0] {
            let converter = Converter::new(white);
            for c in (0..=255u8).step_by(15) {
                let pixel = [c, 255 - c, 128].map(|c| to_half(linear(c) * white));
                assert_eq!(converter.bgr(pixel), [128, 255 - c, c], "white {white}");
            }
        }
    }

    #[test]
    fn brighter_than_white_keeps_its_hue() {
        let converter = Converter::new(2.5);
        let show = |rgb: [f32; 3]| converter.bgr(rgb.map(|c| to_half(c * 2.5)));
        assert_eq!(show([8.0, 8.0, 8.0]), [255; 3]);
        // Orange four times brighter than white. Cut off per colour it would be plain yellow
        let [b, g, r] = show([4.0, 1.2, 0.0]);
        assert!(r == 255 && g < 220 && b < g, "{r} {g} {b}");
        // No jump where the scale ends
        let (below, above) = (show([1.0, 0.5, 0.2]), show([1.01, 0.505, 0.202]));
        assert!(below.iter().zip(above).all(|(a, b)| a.abs_diff(b) <= 2), "{below:?} {above:?}");
    }

    #[test]
    fn colours_an_ordinary_screen_lacks_do_not_wrap_around() {
        let half = to_half(0.2) | 0x8000;
        assert_eq!(Converter::new(1.0).bgr([half, to_half(1.0), half]), [0, 255, 0]);
    }

    #[test]
    fn a_turned_screen_is_read_the_right_way_up() {
        // A screen seen as 2 wide and 3 high
        let corners = |r| [(0, 0), (1, 0), (0, 2)].map(|p| unrotated(r, p, (2, 3)));
        assert_eq!(corners(DXGI_MODE_ROTATION_IDENTITY), [(0, 0), (1, 0), (0, 2)]);
        assert_eq!(corners(DXGI_MODE_ROTATION_ROTATE90), [(0, 1), (0, 0), (2, 1)]);
        assert_eq!(corners(DXGI_MODE_ROTATION_ROTATE180), [(1, 2), (0, 2), (1, 0)]);
        assert_eq!(corners(DXGI_MODE_ROTATION_ROTATE270), [(2, 0), (2, 1), (0, 0)]);
    }

    /// Reads the real screens and keeps nothing. On an ordinary screen both ways of reading must
    /// agree; on an HDR one this shows how far off the plain one is.
    #[test]
    #[ignore = "reads the screen"]
    fn agrees_with_the_plain_capture() {
        for monitor in xcap::Monitor::all().unwrap() {
            let (x, y, w, h) = (monitor.x(), monitor.y(), monitor.width(), monitor.height());
            let hdr = !parts(x, y, w, h, false).is_empty();
            let started = Instant::now();
            let mut part = parts(x, y, w, h, true).remove(0);
            let opened = started.elapsed();
            let mut ours = vec![0; (w * h * 4) as usize];
            part.paint(&mut ours, w as usize);
            let mut capturer = crate::screen_capture::RegionCapturer::plain(x, y, w, h).unwrap();
            let (mut plain, mut later) = (Vec::new(), Vec::new());
            capturer.capture_into(&mut plain).unwrap();
            std::thread::sleep(opened);
            capturer.capture_into(&mut later).unwrap();
            // Something may be playing, so only what stands still counts
            let still: Vec<usize> = (0..plain.len()).step_by(4).filter(|i| plain[*i..i + 4] == later[*i..i + 4]).collect();
            let same = still.iter().filter(|i| (0..3).all(|c| ours[**i + c].abs_diff(plain[**i + c]) <= 2)).count();
            let same = same as f64 / still.len().max(1) as f64;
            let average = |p: &[u8]| p.chunks(4).map(|c| c[1] as u64).sum::<u64>() / (w * h) as u64;
            let started = Instant::now();
            for _ in 0..10 {
                part.seen = false;
                unsafe { part.update(100) };
            }
            println!(
                "{w}x{h} hdr {hdr} white {} rotation {} same {:.1}% of {} green ours {} plain {} opened in {opened:?}, 10 updates {:?}",
                part.converter.white, part.rotation.0, same * 100.0, still.len(),
                average(&ours), average(&plain), started.elapsed()
            );
            assert!(hdr || same > 0.98);
        }
    }
}
