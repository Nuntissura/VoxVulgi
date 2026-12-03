//! Reads a JPEG's width from its frame header, without decoding, to choose ffmpeg `-lowres`
//! for large still pictures (VV-0357-TD-019).

use std::io::{self, Read};

/// Width from the first SOF segment, or `None` when the stream is not a JPEG, is truncated, or
/// reaches the scan before a frame header.
pub fn jpeg_width<R: Read>(mut reader: R) -> Option<u32> {
    let mut two = [0u8; 2];
    reader.read_exact(&mut two).ok()?;
    if two != [0xFF, 0xD8] {
        return None;
    }
    loop {
        let marker = next_marker(&mut reader)?;
        match marker {
            // Standalone markers carry no length.
            0x01 | 0xD0..=0xD8 => continue,
            // End of image or start of scan before any frame header.
            0xD9 | 0xDA => return None,
            _ => {}
        }
        reader.read_exact(&mut two).ok()?;
        let length = u16::from_be_bytes(two);
        if length < 2 {
            return None;
        }
        if is_frame_header(marker) {
            let mut frame = [0u8; 5];
            reader.read_exact(&mut frame).ok()?;
            let width = u16::from_be_bytes([frame[3], frame[4]]);
            return (width > 0).then_some(u32::from(width));
        }
        let skip = u64::from(length - 2);
        if io::copy(&mut (&mut reader).take(skip), &mut io::sink()).ok()? != skip {
            return None;
        }
    }
}

/// SOF0 to SOF15 except DHT (C4), JPG (C8) and DAC (CC).
fn is_frame_header(marker: u8) -> bool {
    (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC)
}

fn next_marker<R: Read>(reader: &mut R) -> Option<u8> {
    let mut byte = [0u8; 1];
    reader.read_exact(&mut byte).ok()?;
    if byte[0] != 0xFF {
        return None;
    }
    // Fill bytes: any number of 0xFF before the marker code.
    loop {
        reader.read_exact(&mut byte).ok()?;
        if byte[0] != 0xFF {
            return Some(byte[0]);
        }
    }
}

/// The largest `k` in 1..=3 whose decode, `ceil(width / 2^k)` as ffmpeg computes it, keeps at
/// least `target` pixels; 0 (no `-lowres`) below twice the target width.
pub fn lowres_factor(width: u32, target: u32) -> u8 {
    if target == 0 || width < target.saturating_mul(2) {
        return 0;
    }
    (1..=3u8).rev().find(|k| width.div_ceil(1 << k) >= target).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(frame_marker: u8, width: u16, with_exif: bool) -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xD8];
        // APP0 (JFIF) segment.
        bytes.extend([0xFF, 0xE0, 0x00, 0x10]);
        bytes.extend([b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0]);
        if with_exif {
            // The largest segment a JPEG allows, as a big EXIF block.
            bytes.extend([0xFF, 0xE1, 0xFF, 0xFF]);
            bytes.extend(vec![0xABu8; 0xFFFF - 2]);
        }
        // DQT segment, then a fill byte before the frame header.
        bytes.extend([0xFF, 0xDB, 0x00, 0x04, 0x00, 0x01]);
        bytes.extend([0xFF, 0xFF, frame_marker, 0x00, 0x11, 0x08]);
        bytes.extend(1080u16.to_be_bytes());
        bytes.extend(width.to_be_bytes());
        bytes.extend([0x03; 12]);
        bytes.extend([0xFF, 0xDA, 0x00, 0x02, 0xFF, 0xD9]);
        bytes
    }

    #[test]
    fn reads_baseline_and_progressive_width() {
        assert_eq!(jpeg_width(&jpeg(0xC0, 4000, false)[..]), Some(4000));
        assert_eq!(jpeg_width(&jpeg(0xC2, 1920, true)[..]), Some(1920));
        assert_eq!(jpeg_width(&jpeg(0xC1, 640, false)[..]), Some(640));
    }

    #[test]
    fn refuses_truncated_or_foreign_input() {
        let full = jpeg(0xC0, 4000, true);
        let frame_at = full.windows(2).position(|pair| pair == [0xFF, 0xC0]).unwrap();
        for cut in [0, 1, 2, 5, 100, frame_at, frame_at + 4] {
            assert_eq!(jpeg_width(&full[..cut]), None, "cut at {cut}");
        }
        assert_eq!(jpeg_width(&b"\x89PNG\r\n\x1a\n"[..]), None);
        // A scan before any frame header.
        assert_eq!(jpeg_width(&[0xFF, 0xD8, 0xFF, 0xDA, 0x00, 0x02][..]), None);
    }

    #[test]
    fn lowres_keeps_at_least_480_pixels() {
        for (width, expected) in [
            (0, 0), (479, 0), (959, 0), (960, 1), (1915, 1), (1920, 2), (3000, 2), (3833, 3),
            (3840, 3), (4000, 3), (12_000, 3),
        ] {
            assert_eq!(lowres_factor(width, 480), expected, "width {width}");
        }
        for width in 960..13_000u32 {
            let k = lowres_factor(width, 480);
            assert!((1..=3).contains(&k));
            assert!(width.div_ceil(1 << k) >= 480);
        }
    }
}
