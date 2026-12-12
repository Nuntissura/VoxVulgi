//! Whole picture (F6, VV-0367-TD-029): the length equals a declared Content-Length when the answer has no
//! Content-Encoding, and the type's end marker lies in the last 64 KiB (JPEG FF D9; PNG the IEND chunk; GIF 3B; WebP
//! RIFF size + 8 at most the length). AVIF, HEIC, BMP, TIFF and unknown bytes: the length check only (the capture
//! port reads the type and skips "not a picture").

use voxvulgi_kernel::fetch::FetchReply;

/// The window the end marker must lie in.
pub const TAIL: usize = 65_536;
const PNG_IEND: [u8; 8] = [0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82];

/// `Err(sentence)` for a cut picture.
pub fn check(reply: &FetchReply) -> Result<(), String> {
    let body = &reply.body;
    if reply.content_encoding.is_none() {
        if let Some(declared) = reply.declared_len {
            if body.len() as u64 != declared {
                return Err(format!("The picture ended after {} of {declared} bytes; it was not stored.", body.len()));
            }
        }
    }
    let tail = &body[body.len().saturating_sub(TAIL)..];
    let has = |needle: &[u8]| tail.windows(needle.len()).any(|w| w == needle);
    let missing = if body.starts_with(&[0xFF, 0xD8, 0xFF]) {
        (!has(&[0xFF, 0xD9])).then_some("JPEG")
    } else if body.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        (!has(&PNG_IEND)).then_some("PNG")
    } else if body.starts_with(b"GIF87a") || body.starts_with(b"GIF89a") {
        (!tail.contains(&0x3B)).then_some("GIF")
    } else if body.len() >= 12 && body.starts_with(b"RIFF") && &body[8..12] == b"WEBP" {
        let riff = u32::from_le_bytes([body[4], body[5], body[6], body[7]]) as u64;
        (riff + 8 > body.len() as u64).then_some("WebP")
    } else {
        None
    };
    match missing {
        Some(kind) => Err(format!("The {kind} picture has no end; it was not stored.")),
        None => Ok(()),
    }
}
