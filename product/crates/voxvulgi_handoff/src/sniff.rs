//! A picture's type from its first bytes (decision scrape-id, VV-0364-TD-021).

/// Bytes of the file head [`sniff_type`] needs.
pub const SNIFF_BYTES: usize = 16;

/// Types this crate's own temporary and list names use; a source extension equal to one of them
/// becomes `bin`, so `<scrape id>.<type>` never looks like a `.part` or `.json` file.
const RESERVED: [&str; 2] = ["part", "json"];

/// JPEG (`FF D8 FF`) `jpg`, PNG `png`, GIF `gif`, WebP (`RIFF....WEBP`) `webp`, BMP `bmp`, TIFF
/// `tif`; otherwise the source extension lowercased when it is 2 to 5 ASCII letters or digits;
/// otherwise `bin`.
pub fn sniff_type(head: &[u8], source_extension: Option<&str>) -> String {
    let starts = |magic: &[u8]| head.len() >= magic.len() && &head[..magic.len()] == magic;
    let found = if starts(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if starts(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("png")
    } else if starts(b"GIF87a") || starts(b"GIF89a") {
        Some("gif")
    } else if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        Some("webp")
    } else if starts(b"BM") && head.len() >= 14 {
        Some("bmp")
    } else if starts(b"II*\0") || starts(b"MM\0*") {
        Some("tif")
    } else {
        None
    };
    if let Some(kind) = found {
        return kind.to_owned();
    }
    match source_extension.map(|e| e.trim_start_matches('.').to_ascii_lowercase()) {
        Some(ext) if (2..=5).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric()) && !RESERVED.contains(&ext.as_str()) => ext,
        _ => "bin".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0364_sniff_types() {
        let mut bmp = b"BM".to_vec();
        bmp.extend_from_slice(&[0; 14]);
        let table: Vec<(Vec<u8>, Option<&str>, &str)> = vec![
            (vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10], Some("png"), "jpg"),
            (vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0], Some("jpg"), "png"),
            (b"GIF89a....".to_vec(), None, "gif"),
            (b"GIF87a....".to_vec(), Some("JPEG"), "gif"),
            (b"RIFF\x10\0\0\0WEBPVP8 ".to_vec(), Some("jpg"), "webp"),
            (bmp, Some("jpg"), "bmp"),
            (b"II*\0\x08\0\0\0".to_vec(), None, "tif"),
            (b"MM\0*\0\0\0\x08".to_vec(), Some("tiff"), "tif"),
            // unknown bytes: the extension when it is 2 to 5 letters or digits, lowercased
            (b"\0\0\0\x18ftypheic".to_vec(), Some("HEIC"), "heic"),
            (b"plain".to_vec(), Some(".JXL"), "jxl"),
            (b"plain".to_vec(), Some("mp4"), "mp4"),
            (b"plain".to_vec(), Some("a"), "bin"),
            (b"plain".to_vec(), Some("toolong"), "bin"),
            (b"plain".to_vec(), Some("jp g"), "bin"),
            (b"plain".to_vec(), Some("j\u{e9}g"), "bin"),
            (b"plain".to_vec(), Some("part"), "bin"),
            (b"plain".to_vec(), Some("JSON"), "bin"),
            (b"plain".to_vec(), None, "bin"),
            (Vec::new(), None, "bin"),
            // a short head is not a match
            (vec![0xFF, 0xD8], Some("jpg"), "jpg"),
            (b"RIFF\0\0".to_vec(), None, "bin"),
            (b"BM".to_vec(), None, "bin"),
        ];
        for (head, ext, want) in table {
            assert_eq!(sniff_type(&head, ext), want, "{head:?} {ext:?}");
        }
    }
}
