//! Minimal Matroska writer for raw BGRA frames.
//!
//! A plain `rawvideo` pipe has no timestamps, so ffmpeg assumes every frame arrived on time.
//! Whenever the computer could not keep up, the video came out shorter than what was recorded
//! and the sound drifted. Here every frame carries the moment it was captured.

use std::io::{self, Write};

/// Timestamps are stored in units of 0.1 ms.
const SCALE_NS: u64 = 100_000;

fn size(n: u64) -> [u8; 8] {
    // always the 8-byte form: simpler, and the overhead is nothing next to a raw frame
    (n | 0x0100_0000_0000_0000).to_be_bytes()
}

fn element(out: &mut Vec<u8>, id: &[u8], data: &[u8]) {
    out.extend_from_slice(id);
    out.extend_from_slice(&size(data.len() as u64));
    out.extend_from_slice(data);
}

fn uint(out: &mut Vec<u8>, id: &[u8], value: u64) {
    element(out, id, &value.to_be_bytes());
}

pub struct RawMkv<W: Write> {
    out: W,
}

impl<W: Write> RawMkv<W> {
    pub fn new(mut out: W, width: u32, height: u32, fps: u32) -> io::Result<Self> {
        let mut ebml = Vec::new();
        uint(&mut ebml, &[0x42, 0x86], 1);
        uint(&mut ebml, &[0x42, 0xF7], 1);
        uint(&mut ebml, &[0x42, 0xF2], 4);
        uint(&mut ebml, &[0x42, 0xF3], 8);
        element(&mut ebml, &[0x42, 0x82], b"matroska");
        uint(&mut ebml, &[0x42, 0x87], 4);
        uint(&mut ebml, &[0x42, 0x85], 2);

        let mut info = Vec::new();
        uint(&mut info, &[0x2A, 0xD7, 0xB1], SCALE_NS);
        element(&mut info, &[0x4D, 0x80], b"SnipClip");
        element(&mut info, &[0x57, 0x41], b"SnipClip");

        let mut video = Vec::new();
        uint(&mut video, &[0xB0], width as u64);
        uint(&mut video, &[0xBA], height as u64);
        element(&mut video, &[0x2E, 0xB5, 0x24], b"BGRA");

        let mut entry = Vec::new();
        uint(&mut entry, &[0xD7], 1);
        uint(&mut entry, &[0x73, 0xC5], 1);
        uint(&mut entry, &[0x83], 1);
        uint(&mut entry, &[0x9C], 0);
        uint(&mut entry, &[0x23, 0xE3, 0x83], 1_000_000_000 / fps.max(1) as u64);
        element(&mut entry, &[0x86], b"V_UNCOMPRESSED");
        element(&mut entry, &[0xE0], &video);
        let mut tracks = Vec::new();
        element(&mut tracks, &[0xAE], &entry);

        let mut head = Vec::new();
        element(&mut head, &[0x1A, 0x45, 0xDF, 0xA3], &ebml);
        head.extend_from_slice(&[0x18, 0x53, 0x80, 0x67]);
        head.extend_from_slice(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]); // length unknown
        element(&mut head, &[0x15, 0x49, 0xA9, 0x66], &info);
        element(&mut head, &[0x16, 0x54, 0xAE, 0x6B], &tracks);
        out.write_all(&head)?;
        Ok(Self { out })
    }

    /// `at_us` is the frame's position in the video, in microseconds.
    pub fn write_frame(&mut self, at_us: u64, bgra: &[u8]) -> io::Result<()> {
        let mut time = Vec::new();
        uint(&mut time, &[0xE7], at_us * 1000 / SCALE_NS);
        // block header: track 1, offset 0 from the cluster time, keyframe
        let block_head = [0x81, 0, 0, 0x80];
        let block_len = (block_head.len() + bgra.len()) as u64;

        let mut head = Vec::new();
        head.extend_from_slice(&[0x1F, 0x43, 0xB6, 0x75]);
        head.extend_from_slice(&size(time.len() as u64 + 1 + 8 + block_len));
        head.extend_from_slice(&time);
        head.push(0xA3);
        head.extend_from_slice(&size(block_len));
        head.extend_from_slice(&block_head);
        self.out.write_all(&head)?;
        self.out.write_all(bgra)
    }

    pub fn into_inner(self) -> W {
        self.out
    }
}
