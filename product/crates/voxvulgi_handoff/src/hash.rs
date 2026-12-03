//! Scrape ids: the full lowercase hex SHA-256 of a file's bytes (decisions hash and scrape-id).

use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

/// The read buffer of [`sha256_file`].
pub const BUFFER_BYTES: usize = 1024 * 1024;

/// 64 lowercase hex characters.
pub fn is_scrape_id(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// SHA-256 and size of a file, streamed with a 1 MiB buffer (read only). `cancel` is asked before
/// every read; when it answers true the hash stops with `ErrorKind::Interrupted`.
pub fn sha256_file(path: &Path, cancel: &dyn Fn() -> bool) -> io::Result<(String, u64)> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; BUFFER_BYTES];
    let mut total = 0u64;
    loop {
        if cancel() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "hashing was cancelled"));
        }
        let n = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        hasher.update(&buffer[..n]);
        total += n as u64;
    }
    Ok((hex::encode(hasher.finalize()), total))
}

/// The Facial folder's scrape id (decision facial-folder-id): SHA-256 of the member scrape ids,
/// sorted and unique, each followed by `\n`. The same set always gives the same folder.
pub fn folder_id(scrape_ids: &[String]) -> String {
    let members: BTreeSet<&str> = scrape_ids.iter().map(String::as_str).collect();
    let mut hasher = Sha256::new();
    for id in members {
        hasher.update(id.as_bytes());
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::test_dir;
    use std::cell::Cell;
    use std::fs;

    #[test]
    fn wp0364_sha256_file_streams() {
        let dir = test_dir("sha");
        // known vectors: empty and "abc"
        fs::write(dir.join("empty"), b"").unwrap();
        fs::write(dir.join("abc"), b"abc").unwrap();
        assert_eq!(sha256_file(&dir.join("empty"), &|| false).unwrap(), ("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(), 0));
        assert_eq!(sha256_file(&dir.join("abc"), &|| false).unwrap(), ("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(), 3));
        // 3.5 MiB: streamed in four reads of at most 1 MiB, equal to the one-shot digest
        let big: Vec<u8> = (0..(3 * BUFFER_BYTES + BUFFER_BYTES / 2)).map(|i| (i % 251) as u8).collect();
        fs::write(dir.join("big"), &big).unwrap();
        let asks = Cell::new(0);
        let (hash, bytes) = sha256_file(&dir.join("big"), &|| {
            asks.set(asks.get() + 1);
            false
        })
        .unwrap();
        assert_eq!(hash, hex::encode(Sha256::digest(&big)));
        assert_eq!(bytes, big.len() as u64);
        assert!((4..=6).contains(&asks.get()), "asked {} times", asks.get());
        assert!(is_scrape_id(&hash));
        // cancel stops between reads
        let calls = Cell::new(0);
        let err = sha256_file(&dir.join("big"), &|| {
            calls.set(calls.get() + 1);
            calls.get() > 2
        })
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
        assert!(sha256_file(&dir.join("absent"), &|| false).is_err());
        // is_scrape_id
        assert!(is_scrape_id(&"0a".repeat(32)));
        for bad in ["", "abc", &"A".repeat(64), &"g".repeat(64), &"a".repeat(63), &"a".repeat(65)] {
            assert!(!is_scrape_id(bad), "{bad}");
        }
    }

    #[test]
    fn wp0364_folder_id_is_set_hash() {
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let c = "c".repeat(64);
        let expected = hex::encode(Sha256::digest(format!("{a}\n{b}\n").as_bytes()));
        assert_eq!(folder_id(&[a.clone(), b.clone()]), expected);
        assert_eq!(folder_id(&[b.clone(), a.clone(), b.clone()]), expected, "order and repeats do not matter");
        assert_ne!(folder_id(&[a.clone(), b.clone(), c.clone()]), expected, "another set, another folder");
        assert_ne!(folder_id(&[a.clone()]), folder_id(&[b]));
        assert!(is_scrape_id(&folder_id(&[])));
        assert_eq!(folder_id(&[]), hex::encode(Sha256::digest(b"")));
    }
}
