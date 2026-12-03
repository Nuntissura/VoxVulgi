//! The tile cache: hits on the calling thread, misses through a bounded queue with single
//! flight per key, 2 view workers, 1 rate-limited ahead worker, and a maintenance thread for the
//! index and eviction (VV-0357-TD-012 to TD-015, TD-024, TD-025).

use std::{
    collections::{HashMap, VecDeque},
    fs,
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use crate::{
    disk::{delete_tile, read_tile, write_atomic},
    index::{scan, Index},
    now_ms, CounterSnapshot, DoneFn, FreeSpaceFn, NotFoundReason, Priority, Resolution, ResolveFn, TileCacheStatus,
    TileConfig, TileEvent, TileGenerator, TileKey, TileKind, TileMethod, TileOutcome, TraceFn,
};

const SUMMARY_EVERY: Duration = Duration::from_secs(10);
const GUARD_RECHECK: Duration = Duration::from_secs(1);
const PART_MAX_AGE: Duration = Duration::from_secs(60 * 60);
/// Remembered generation failures; the memory is cleared when it would grow past this.
const FAILED_KEYS_MAX: usize = 65_536;

pub struct TileCache {
    inner: Arc<Inner>,
}

struct Inner {
    config: TileConfig,
    root: Mutex<PathBuf>,
    generator: Arc<dyn TileGenerator>,
    free_space: FreeSpaceFn,
    trace: TraceFn,
    queue: Mutex<Queue>,
    work: Condvar,
    maintenance: Mutex<Maintenance>,
    maintenance_wake: Condvar,
    index: Mutex<Index>,
    counters: Counters,
    started: AtomicBool,
    stopping: AtomicBool,
    threads: Mutex<Vec<JoinHandle<()>>>,
    guard: Mutex<Guard>,
    last_summary: Mutex<Option<Instant>>,
    /// Tile file name (item, tier and version) to the generation failure, for this session.
    failed_keys: Mutex<HashMap<String, String>>,
}

#[derive(Default)]
struct Queue {
    view: VecDeque<String>,
    ahead: VecDeque<String>,
    jobs: HashMap<String, Job>,
    in_progress: usize,
    next_ahead_start: Option<Instant>,
}

struct Job {
    key: TileKey,
    priority: Priority,
    queued: bool,
    resolve: Option<ResolveFn>,
    waiters: Vec<DoneFn>,
    requested_at_ms: u64,
}

struct Started {
    name: String,
    key: TileKey,
    priority: Priority,
    resolve: ResolveFn,
    requested_at_ms: u64,
}

#[derive(Clone, Copy, Default)]
struct Maintenance {
    scan: bool,
    evict: bool,
}

#[derive(Default)]
struct Guard {
    checked: Option<(Instant, PathBuf)>,
    allowed: bool,
    paused_reported: Option<bool>,
}

#[derive(Default)]
struct Counters {
    hit: AtomicU64,
    generated: AtomicU64,
    copied: AtomicU64,
    uncached: AtomicU64,
    no_media: AtomicU64,
    failed: AtomicU64,
    busy: AtomicU64,
}

impl Counters {
    fn add(counter: &AtomicU64) {
        counter.fetch_add(1, Ordering::Relaxed);
    }

    fn snapshot(&self) -> CounterSnapshot {
        let read = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        CounterSnapshot {
            hit: read(&self.hit),
            generated: read(&self.generated),
            copied: read(&self.copied),
            uncached: read(&self.uncached),
            no_media: read(&self.no_media),
            failed: read(&self.failed),
            busy: read(&self.busy),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl TileCache {
    /// Spawns nothing; workers and the maintenance thread start on first use.
    pub fn new(config: TileConfig, generator: Arc<dyn TileGenerator>, free_space: FreeSpaceFn, trace: TraceFn) -> Self {
        let root = Mutex::new(config.root.clone());
        Self {
            inner: Arc::new(Inner {
                config,
                root,
                generator,
                free_space,
                trace,
                queue: Mutex::default(),
                work: Condvar::new(),
                maintenance: Mutex::default(),
                maintenance_wake: Condvar::new(),
                index: Mutex::default(),
                counters: Counters::default(),
                started: AtomicBool::new(false),
                stopping: AtomicBool::new(false),
                threads: Mutex::default(),
                guard: Mutex::default(),
                last_summary: Mutex::default(),
                failed_keys: Mutex::default(),
            }),
        }
    }

    pub fn config(&self) -> &TileConfig {
        &self.inner.config
    }

    pub fn root(&self) -> PathBuf {
        self.inner.root()
    }

    /// New tiles go to `root`; tiles in the old folder are neither moved nor deleted.
    pub fn set_root(&self, root: PathBuf) {
        *lock(&self.inner.root) = root;
        lock(&self.inner.index).reset();
        *lock(&self.inner.guard) = Guard::default();
        self.inner.request_maintenance(true, false);
    }

    /// A hit is answered on the calling thread; a miss joins the in-flight job of the same key
    /// or is queued, and `resolve` then runs on a worker thread. `done` is called exactly once.
    pub fn request(&self, key: TileKey, priority: Priority, resolve: ResolveFn, done: DoneFn) {
        let inner = &self.inner;
        if inner.stopping.load(Ordering::Acquire) {
            return done(TileOutcome::ShuttingDown);
        }
        self.ensure_started();
        inner.maybe_summary();
        let name = key.file_name();
        let root = inner.root();
        if let Some(bytes) = read_tile(&root.join(key.relative_path())) {
            inner.touch(&root, &name, bytes.len() as u64);
            Counters::add(&inner.counters.hit);
            return done(TileOutcome::Ready { bytes, kind: TileKind::Hit });
        }
        // A key whose generation failed is answered from memory, with no new attempt and no
        // new trace row; a request with another version is a new key and is tried again.
        let remembered = lock(&inner.failed_keys).get(&name).cloned();
        if let Some(reason) = remembered {
            return done(TileOutcome::Failed(reason));
        }
        let mut queue = lock(&inner.queue);
        if inner.stopping.load(Ordering::Acquire) {
            drop(queue);
            return done(TileOutcome::ShuttingDown);
        }
        if let Some(job) = queue.jobs.get_mut(&name) {
            job.waiters.push(done);
            // A view request for a tile still waiting as ahead work moves it to the view queue.
            if priority == Priority::View && job.priority == Priority::Ahead && job.queued {
                job.priority = Priority::View;
                queue.ahead.retain(|queued| queued != &name);
                queue.view.push_back(name);
                inner.work.notify_all();
            }
            return;
        }
        if queue.view.len() + queue.ahead.len() >= inner.config.queue_capacity {
            drop(queue);
            Counters::add(&inner.counters.busy);
            return done(TileOutcome::Busy);
        }
        let job = Job { key, priority, queued: true, resolve: Some(resolve), waiters: vec![done], requested_at_ms: now_ms() };
        queue.jobs.insert(name.clone(), job);
        match priority {
            Priority::View => queue.view.push_back(name),
            Priority::Ahead => queue.ahead.push_back(name),
        }
        inner.work.notify_all();
    }

    pub fn status(&self) -> TileCacheStatus {
        self.ensure_started();
        let inner = &self.inner;
        let root = inner.root();
        let free_bytes = (inner.free_space)(&root);
        let folder_usable = root.is_dir() || !root.exists();
        let (used_bytes, tile_count, index_ready) = {
            let index = lock(&inner.index);
            if index.ready { (index.used_bytes(), index.len(), true) } else { (0, 0, false) }
        };
        let (queue_depth, in_progress) = inner.queue_numbers();
        TileCacheStatus {
            exists: root.is_dir(),
            current_dir: root,
            cap_bytes: inner.config.cap_bytes,
            used_bytes,
            tile_count,
            index_ready,
            free_bytes,
            min_free_bytes: inner.config.min_free_bytes,
            writing_paused: !folder_usable || free_bytes.is_none_or(|free| free < inner.config.min_free_bytes),
            counters: inner.counters.snapshot(),
            queue_depth,
            in_progress,
        }
    }

    /// Stops accepting requests, answers queued ones `ShuttingDown`, kills running ffmpeg
    /// children and joins the workers and the maintenance thread. Returns whether every thread
    /// ended within `timeout`; threads still running after it are left detached.
    pub fn shutdown(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let inner = &self.inner;
        inner.stopping.store(true, Ordering::Release);
        inner.generator.cancel_all();
        let waiters: Vec<DoneFn> = {
            let mut guard = lock(&inner.queue);
            let queue = &mut *guard;
            let queued: Vec<String> = queue.view.drain(..).chain(queue.ahead.drain(..)).collect();
            queued.iter().filter_map(|name| queue.jobs.remove(name)).flat_map(|job| job.waiters).collect()
        };
        inner.work.notify_all();
        {
            let _maintenance = lock(&inner.maintenance);
            inner.maintenance_wake.notify_all();
        }
        for waiter in waiters {
            waiter(TileOutcome::ShuttingDown);
        }
        let mut threads = std::mem::take(&mut *lock(&inner.threads));
        loop {
            let (finished, running): (Vec<_>, Vec<_>) = threads.into_iter().partition(JoinHandle::is_finished);
            for handle in finished {
                let _ = handle.join();
            }
            if running.is_empty() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            threads = running;
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn ensure_started(&self) {
        let inner = &self.inner;
        if inner.stopping.load(Ordering::Acquire) || inner.started.swap(true, Ordering::AcqRel) {
            return;
        }
        let mut threads = lock(&inner.threads);
        let workers = [(Priority::View, inner.config.view_workers), (Priority::Ahead, inner.config.ahead_workers)];
        for (priority, count) in workers {
            for number in 0..count {
                let worker = Arc::clone(inner);
                let name = format!("vv-tiles-{}-{number}", priority.as_str());
                if let Ok(handle) = thread::Builder::new().name(name).spawn(move || worker.work_loop(priority)) {
                    threads.push(handle);
                }
            }
        }
        let maintenance = Arc::clone(inner);
        if let Ok(handle) = thread::Builder::new().name("vv-tiles-maintenance".into()).spawn(move || maintenance.maintenance_loop()) {
            threads.push(handle);
        }
        drop(threads);
        inner.request_maintenance(true, false);
    }
}

impl Inner {
    fn root(&self) -> PathBuf {
        lock(&self.root).clone()
    }

    fn emit(&self, event: TileEvent) {
        (self.trace)(event);
    }

    fn queue_numbers(&self) -> (usize, usize) {
        let queue = lock(&self.queue);
        (queue.view.len() + queue.ahead.len(), queue.in_progress)
    }

    fn touch(&self, root: &Path, name: &str, size: u64) {
        if *root != self.root() {
            return;
        }
        let over_cap = {
            let mut index = lock(&self.index);
            index.touch(name, size, now_ms());
            index.ready && index.used_bytes() > self.config.cap_bytes
        };
        if over_cap {
            self.request_maintenance(false, true);
        }
    }

    fn request_maintenance(&self, scan: bool, evict: bool) {
        let mut maintenance = lock(&self.maintenance);
        maintenance.scan |= scan;
        maintenance.evict |= evict;
        self.maintenance_wake.notify_all();
    }

    fn maybe_summary(&self) {
        {
            let mut last = lock(&self.last_summary);
            if last.is_some_and(|at| at.elapsed() < SUMMARY_EVERY) {
                return;
            }
            *last = Some(Instant::now());
        }
        let (queue_depth, in_progress) = self.queue_numbers();
        let (used_bytes, tile_count) = {
            let index = lock(&self.index);
            (index.used_bytes(), index.len())
        };
        let writing_paused = lock(&self.guard).paused_reported == Some(true);
        self.emit(TileEvent::Summary {
            counters: self.counters.snapshot(), queue_depth, in_progress, used_bytes, tile_count, writing_paused,
        });
    }

    fn next_job(&self, priority: Priority) -> Option<Started> {
        let mut queue = lock(&self.queue);
        loop {
            if self.stopping.load(Ordering::Acquire) {
                return None;
            }
            let waiting = match priority {
                Priority::View => !queue.view.is_empty(),
                Priority::Ahead => !queue.ahead.is_empty(),
            };
            if !waiting {
                queue = self.work.wait(queue).unwrap_or_else(PoisonError::into_inner);
                continue;
            }
            // The ahead worker starts at most `ahead_per_second` jobs a second.
            if priority == Priority::Ahead {
                if let Some(wait) = queue.next_ahead_start.and_then(|at| at.checked_duration_since(Instant::now())) {
                    queue = self.work.wait_timeout(queue, wait).unwrap_or_else(PoisonError::into_inner).0;
                    continue;
                }
            }
            let name = match priority {
                Priority::View => queue.view.pop_front(),
                Priority::Ahead => queue.ahead.pop_front(),
            };
            let Some(job) = name.as_ref().and_then(|name| queue.jobs.get_mut(name)) else { continue };
            let Some(resolve) = job.resolve.take() else { continue };
            job.queued = false;
            let (key, requested_at_ms) = (job.key.clone(), job.requested_at_ms);
            if priority == Priority::Ahead && self.config.ahead_per_second > 0 {
                queue.next_ahead_start = Some(Instant::now() + Duration::from_secs(1) / self.config.ahead_per_second);
            }
            queue.in_progress += 1;
            return Some(Started { name: name.unwrap_or_default(), key, priority, resolve, requested_at_ms });
        }
    }

    fn work_loop(self: Arc<Self>, priority: Priority) {
        while let Some(started) = self.next_job(priority) {
            let name = started.name.clone();
            let outcome = self.process(started);
            let waiters = {
                let mut queue = lock(&self.queue);
                queue.in_progress = queue.in_progress.saturating_sub(1);
                queue.jobs.remove(&name).map(|job| job.waiters).unwrap_or_default()
            };
            for waiter in waiters {
                waiter(outcome.clone());
            }
        }
    }

    fn process(&self, started: Started) -> TileOutcome {
        let Started { name, key, priority, resolve, requested_at_ms } = started;
        let started_at_ms = now_ms();
        let root = self.root();
        // A tile written since the request was queued.
        if let Some(bytes) = read_tile(&root.join(key.relative_path())) {
            self.touch(&root, &name, bytes.len() as u64);
            Counters::add(&self.counters.hit);
            return TileOutcome::Ready { bytes, kind: TileKind::Hit };
        }
        let resolution = catch_unwind(AssertUnwindSafe(resolve)).unwrap_or_else(|_| Resolution::Failed("item lookup panicked".into()));
        let (source, version) = match resolution {
            Resolution::Source(source, version) => (source, version),
            Resolution::UnknownItem => return self.not_found(NotFoundReason::UnknownItem),
            Resolution::NoMedia => return self.not_found(NotFoundReason::NoMedia),
            Resolution::OutsideProfile => return self.not_found(NotFoundReason::OutsideProfile),
            Resolution::Failed(reason) => return self.failed(&key, reason),
        };
        let generated = match self.generator.generate(&source, self.config.ffmpeg_timeout) {
            Ok(generated) => generated,
            Err(reason) => {
                // Work stopped by shutdown is not a failure of the source.
                if !self.stopping.load(Ordering::Acquire) {
                    let mut failed_keys = lock(&self.failed_keys);
                    if failed_keys.len() >= FAILED_KEYS_MAX {
                        failed_keys.clear();
                    }
                    failed_keys.insert(name, reason.clone());
                }
                return self.failed(&key, reason);
            }
        };
        // A moved or re-imported file is cached under the version of its current path.
        let write_key = key.with_version(&version).unwrap_or_else(|| key.clone());
        let written = self.store(&root, &write_key, &generated.bytes);
        let kind = match (written, generated.method) {
            (false, _) => TileKind::Uncached,
            (true, TileMethod::Copied) => TileKind::Copied,
            (true, _) => TileKind::Generated,
        };
        Counters::add(match kind {
            TileKind::Copied => &self.counters.copied,
            TileKind::Uncached => &self.counters.uncached,
            _ => &self.counters.generated,
        });
        self.emit(TileEvent::Ready {
            item_id: key.item_id.clone(),
            tier: key.tier,
            priority,
            requested_at_ms,
            started_at_ms,
            ready_at_ms: now_ms(),
            source: generated.method,
            bytes: generated.bytes.len() as u64,
            written,
        });
        TileOutcome::Ready { bytes: generated.bytes, kind }
    }

    fn not_found(&self, reason: NotFoundReason) -> TileOutcome {
        Counters::add(&self.counters.no_media);
        TileOutcome::NotFound(reason)
    }

    fn failed(&self, key: &TileKey, reason: String) -> TileOutcome {
        Counters::add(&self.counters.failed);
        self.emit(TileEvent::Failed { item_id: key.item_id.clone(), tier: key.tier, reason: reason.clone() });
        TileOutcome::Failed(reason)
    }

    /// Writes the tile when the guard allows it; true when the tile is now in the cache.
    fn store(&self, root: &Path, key: &TileKey, bytes: &[u8]) -> bool {
        if !self.write_allowed(root) {
            return false;
        }
        let name = key.file_name();
        match write_atomic(&root.join(key.folder()), &name, bytes) {
            Ok(()) => {
                self.touch(root, &name, bytes.len() as u64);
                true
            }
            Err(_) => {
                lock(&self.guard).checked = None;
                false
            }
        }
    }

    /// No write while the folder is unavailable or its volume has less than `min_free_bytes`
    /// free; checked at most once a second, with a trace row on every change.
    fn write_allowed(&self, root: &Path) -> bool {
        let mut guard = lock(&self.guard);
        if let Some((at, checked_root)) = &guard.checked {
            if at.elapsed() < GUARD_RECHECK && checked_root == root {
                return guard.allowed;
            }
        }
        let dir_available = fs::create_dir_all(root).is_ok() && root.is_dir();
        let free_bytes = if dir_available { (self.free_space)(root) } else { None };
        let allowed = dir_available && free_bytes.is_some_and(|free| free >= self.config.min_free_bytes);
        guard.checked = Some((Instant::now(), root.to_path_buf()));
        guard.allowed = allowed;
        let previous = guard.paused_reported.replace(!allowed);
        drop(guard);
        let min_free_bytes = self.config.min_free_bytes;
        let was_paused = previous == Some(true);
        if !allowed && !was_paused {
            self.emit(TileEvent::WritesPaused { free_bytes, min_free_bytes, dir_available });
        } else if allowed && was_paused {
            self.emit(TileEvent::WritesResumed { free_bytes, min_free_bytes, dir_available });
        }
        allowed
    }

    fn maintenance_loop(self: Arc<Self>) {
        loop {
            let task = {
                let mut maintenance = lock(&self.maintenance);
                loop {
                    if self.stopping.load(Ordering::Acquire) {
                        return;
                    }
                    if maintenance.scan || maintenance.evict {
                        break std::mem::take(&mut *maintenance);
                    }
                    maintenance = self.maintenance_wake.wait(maintenance).unwrap_or_else(PoisonError::into_inner);
                }
            };
            if task.scan {
                self.rescan();
            }
            self.evict_if_needed();
        }
    }

    fn rescan(&self) {
        let root = self.root();
        let generation = lock(&self.index).generation;
        let result = scan(&root, PART_MAX_AGE, &self.stopping);
        let mut index = lock(&self.index);
        if index.generation == generation && !self.stopping.load(Ordering::Acquire) {
            index.merge_scan(result.entries);
        }
    }

    fn evict_if_needed(&self) {
        let (plan, root, generation) = {
            let index = lock(&self.index);
            if !index.ready || index.used_bytes() <= self.config.cap_bytes {
                return;
            }
            (index.eviction_plan(self.config.evict_to_bytes), self.root(), index.generation)
        };
        let (mut removed_files, mut removed_bytes, mut settled) = (0u64, 0u64, Vec::new());
        for name in plan {
            if self.stopping.load(Ordering::Acquire) {
                break;
            }
            // A file that cannot be deleted leaves the index too, so eviction never loops on it.
            if let Ok(size) = delete_tile(&root, &name) {
                removed_files += 1;
                removed_bytes += size;
            }
            settled.push(name);
        }
        let used_bytes_after = {
            let mut index = lock(&self.index);
            if index.generation == generation {
                for name in &settled {
                    index.remove(name);
                }
            }
            index.used_bytes()
        };
        self.emit(TileEvent::Evicted { removed_files, removed_bytes, used_bytes_after });
    }
}
