//! Tile keys and the cache layout (VV-0357-TD-004, TD-014):
//! `<root>/<2 hex of fnv1a32(item_id) high byte>/<item_id>.<tier>.<version>.jpg`.

use std::path::PathBuf;

use crate::fnv::fnv1a32;

const TILE_EXTENSION: &str = ".jpg";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tier {
    T480,
}

impl Tier {
    pub fn parse(text: &str) -> Option<Self> {
        (text == "t480").then_some(Self::T480)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::T480 => "t480",
        }
    }

    pub fn max_width(self) -> u32 {
        match self {
            Self::T480 => 480,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyError {
    ItemId,
    Tier,
    Version,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TileKey {
    pub item_id: String,
    pub tier: Tier,
    pub version: String,
}

/// 1 to 128 characters of `[A-Za-z0-9_-]`.
pub fn valid_item_id(text: &str) -> bool {
    (1..=128).contains(&text.len())
        && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// Exactly 8 lowercase hex digits.
pub fn valid_version(text: &str) -> bool {
    text.len() == 8 && text.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

impl TileKey {
    pub fn parse(item_id: &str, tier: &str, version: &str) -> Result<Self, KeyError> {
        let tier = Tier::parse(tier).ok_or(KeyError::Tier)?;
        if !valid_item_id(item_id) {
            return Err(KeyError::ItemId);
        }
        if !valid_version(version) {
            return Err(KeyError::Version);
        }
        Ok(Self { item_id: item_id.to_owned(), tier, version: version.to_owned() })
    }

    /// The same item and tier at another version (the item's media moved or was re-imported).
    pub fn with_version(&self, version: &str) -> Option<Self> {
        valid_version(version).then(|| Self { version: version.to_owned(), ..self.clone() })
    }

    pub fn file_name(&self) -> String {
        format!("{}.{}.{}{TILE_EXTENSION}", self.item_id, self.tier.as_str(), self.version)
    }

    /// The fan-out folder: 2 lowercase hex of the high byte of fnv1a32(item id).
    pub fn folder(&self) -> String {
        folder_of(&self.item_id)
    }

    pub fn relative_path(&self) -> PathBuf {
        PathBuf::from(self.folder()).join(self.file_name())
    }

    /// The key a cache file name stands for, only when the name has exactly the tile pattern.
    pub fn from_file_name(name: &str) -> Option<Self> {
        let stem = name.strip_suffix(TILE_EXTENSION)?;
        let (rest, version) = stem.rsplit_once('.')?;
        let (item_id, tier) = rest.rsplit_once('.')?;
        Self::parse(item_id, tier, version).ok()
    }
}

pub(crate) fn folder_of(item_id: &str) -> String {
    format!("{:02x}", fnv1a32(item_id.as_bytes()) >> 24)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_keys_and_names_them() {
        let key = TileKey::parse("item-01_AB", "t480", "8c719b3b").unwrap();
        assert_eq!(key.file_name(), "item-01_AB.t480.8c719b3b.jpg");
        assert_eq!(key.folder().len(), 2);
        assert_eq!(key.folder(), format!("{:02x}", fnv1a32(b"item-01_AB") >> 24));
        assert_eq!(key.relative_path(), PathBuf::from(key.folder()).join(key.file_name()));
        assert_eq!(TileKey::from_file_name(&key.file_name()), Some(key));
    }

    #[test]
    fn refuses_bad_parts() {
        assert_eq!(TileKey::parse("a", "t240", "00000000"), Err(KeyError::Tier));
        assert_eq!(TileKey::parse("", "t480", "00000000"), Err(KeyError::ItemId));
        assert_eq!(TileKey::parse(&"a".repeat(129), "t480", "00000000"), Err(KeyError::ItemId));
        assert!(TileKey::parse(&"a".repeat(128), "t480", "00000000").is_ok());
        for bad in ["a/b", "a.b", "..", "a b", "a%2F", "ä"] {
            assert_eq!(TileKey::parse(bad, "t480", "00000000"), Err(KeyError::ItemId), "{bad}");
        }
        for bad in ["", "0000000", "000000000", "ABCDEF01", "0000000g"] {
            assert_eq!(TileKey::parse("a", "t480", bad), Err(KeyError::Version), "{bad}");
        }
    }

    #[test]
    fn only_exact_tile_names_are_keys() {
        for name in [
            "holiday.jpg", "a.t480.8c719b3b.jpg.part", "a.t480.8c719b3b.png", "a.t480.8C719B3B.jpg",
            "a.b.t480.8c719b3b.jpg", ".t480.8c719b3b.jpg", "a.t240.8c719b3b.jpg",
        ] {
            assert_eq!(TileKey::from_file_name(name), None, "{name}");
        }
    }
}
