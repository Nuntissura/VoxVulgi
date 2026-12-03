//! FNV-1a 32-bit, the `v` parameter of a tile URL (VV-0357-TD-005) and the layout fan-out.

const OFFSET_BASIS: u32 = 0x811c_9dc5;
const PRIME: u32 = 0x0100_0193;

pub fn fnv1a32(bytes: &[u8]) -> u32 {
    bytes.iter().fold(OFFSET_BASIS, |hash, byte| (hash ^ u32::from(*byte)).wrapping_mul(PRIME))
}

/// 8 lowercase hex digits of fnv1a32 over the UTF-8 bytes of `text`, untrimmed.
pub fn fnv1a32_hex(text: &str) -> String {
    format!("{:08x}", fnv1a32(text.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::fnv1a32_hex;

    /// `interface.tile_scheme.fnv1a32_test_vectors` of the WP-0357 contract.
    #[test]
    fn contract_vectors() {
        for (input, expected) in [
            ("", "811c9dc5"),
            ("a", "e40c292c"),
            ("foobar", "bf9cf968"),
            ("D:\\Media\\clip.mkv", "8c719b3b"),
            ("\\\\nas\\영상\\도리 01.mkv", "07e29dee"),
        ] {
            assert_eq!(fnv1a32_hex(input), expected, "fnv1a32 of {input:?}");
        }
    }

    #[test]
    fn hashes_untrimmed_text() {
        assert_ne!(fnv1a32_hex(" a"), fnv1a32_hex("a"));
    }
}
