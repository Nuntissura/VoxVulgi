//! Shared helpers of the integration tests: a fake generator, recorded trace events and
//! temporary cache roots.

#![allow(dead_code)]

use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc, Condvar, Mutex,
    },
    time::{Duration, Instant},
};

use voxvulgi_tiles::{
    Generated, Priority, Resolution, TileCache, TileConfig, TileEvent, TileGenerator, TileKey, TileMethod,
    TileOutcome, TileSource,
};

pub const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xD9];

#[derive(Default)]
pub struct FakeGenerator {
    pub calls: AtomicUsize,
    pub delay: Duration,
    pub fail: bool,
    /// While true, `generate` waits (released by `open`).
    gate: Mutex<bool>,
    gate_changed: Condvar,
    canceled: AtomicBool,
    pub starts: Mutex<Vec<Instant>>,
}

impl FakeGenerator {
    pub fn new(delay: Duration) -> Arc<Self> {
        Arc::new(Self { delay, ..Self::default() })
    }

    pub fn failing() -> Arc<Self> {
        Arc::new(Self { fail: true, ..Self::default() })
    }

    pub fn closed() -> Arc<Self> {
        let generator = Self::default();
        *generator.gate.lock().unwrap() = true;
        Arc::new(generator)
    }

    pub fn open(&self) {
        *self.gate.lock().unwrap() = false;
        self.gate_changed.notify_all();
    }
}

impl TileGenerator for FakeGenerator {
    fn generate(&self, source: &TileSource, _timeout: Duration) -> Result<Generated, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.starts.lock().unwrap().push(Instant::now());
        let mut closed = self.gate.lock().unwrap();
        while *closed && !self.canceled.load(Ordering::SeqCst) {
            closed = self.gate_changed.wait_timeout(closed, Duration::from_millis(10)).unwrap().0;
        }
        drop(closed);
        let deadline = Instant::now() + self.delay;
        while Instant::now() < deadline {
            if self.canceled.load(Ordering::SeqCst) {
                return Err("canceled".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        if self.fail {
            return Err("fake failure".into());
        }
        let method = match source {
            TileSource::Copy(_) => TileMethod::Copied,
            TileSource::Media { .. } => TileMethod::Ffmpeg,
        };
        Ok(Generated { bytes: JPEG.to_vec(), method })
    }

    fn cancel_all(&self) {
        self.canceled.store(true, Ordering::SeqCst);
        self.gate_changed.notify_all();
    }
}

pub struct Harness {
    pub cache: TileCache,
    pub root: PathBuf,
    pub events: Arc<Mutex<Vec<TileEvent>>>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.cache.shutdown(Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("vv_tiles_it_{label}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

pub fn harness(label: &str, generator: Arc<FakeGenerator>, free: Option<u64>, tune: impl FnOnce(&mut TileConfig)) -> Harness {
    let root = temp_root(label);
    let mut config = TileConfig::new(root.join("tiles"), PathBuf::from("ffmpeg-not-used"));
    tune(&mut config);
    let events = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&events);
    let cache = TileCache::new(
        config,
        generator,
        Arc::new(move |_: &Path| free),
        Arc::new(move |event| recorded.lock().unwrap().push(event)),
    );
    Harness { cache, root, events }
}

pub const PLENTY: Option<u64> = Some(100_000_000_000);

pub fn key(id: &str) -> TileKey {
    TileKey::parse(id, "t480", "0000abcd").unwrap()
}

pub fn media() -> Resolution {
    Resolution::Source(TileSource::Media { path: "x.jpg".into(), seek_seconds: 0.0, still_jpeg: true }, "0000abcd".into())
}

/// Sends a request and returns the receiver of its outcome.
pub fn send(cache: &TileCache, key: TileKey, priority: Priority, resolution: Resolution) -> mpsc::Receiver<TileOutcome> {
    let (sender, receiver) = mpsc::channel();
    cache.request(key, priority, Box::new(move || resolution), Box::new(move |outcome| {
        let _ = sender.send(outcome);
    }));
    receiver
}

pub fn wait(receiver: &mpsc::Receiver<TileOutcome>) -> TileOutcome {
    receiver.recv_timeout(Duration::from_secs(10)).expect("tile outcome within 10 s")
}

pub fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() { stack.push(path) } else { found.push(path) }
        }
    }
    found.sort();
    found
}
