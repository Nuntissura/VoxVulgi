//! Bounded NAS media path probe pool and its in-memory observation cache (WP-0354 MT-03).
//! Moved verbatim from `library.rs`; `library` re-exports every item so existing paths keep
//! resolving. Nothing here touches a database.
use crate::paths::AppPaths;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MediaPathObservation {
    Present,
    Missing,
    Unreachable,
    Slow,
}

#[derive(Debug, Clone, Default)]
pub struct MediaProbeCausalEnvelope {
    pub request_id: Option<String>,
    pub span_id: Option<String>,
    pub incident_id: Option<String>,
}

pub(crate) const MEDIA_PATH_OBSERVATION_TTL: Duration = Duration::from_secs(30);
pub(crate) const MEDIA_PATH_OBSERVATION_TIMEOUT: Duration = Duration::from_millis(1_500);
const MEDIA_PATH_PROBE_QUEUE_CAPACITY: usize = 64;
const MEDIA_PATH_PROBE_WORKERS: usize = 4;
const MEDIA_PATH_OBSERVATION_CACHE_CAPACITY: usize = 4_096;

static MEDIA_PATH_OBSERVATIONS: OnceLock<Mutex<HashMap<String, (Instant, MediaPathObservation)>>> =
    OnceLock::new();

static MEDIA_PATH_OBSERVATION_GENERATIONS: OnceLock<Mutex<HashMap<String, (u64, Instant)>>> =
    OnceLock::new();

/// One bounded storage call: the probe itself, or a read-only inspection that follows it.
type MediaPathProbeJob = Box<dyn FnOnce() + Send + 'static>;

static MEDIA_PATH_PROBE_POOL: OnceLock<mpsc::SyncSender<MediaPathProbeJob>> = OnceLock::new();

fn media_path_probe_pool() -> &'static mpsc::SyncSender<MediaPathProbeJob> {
    MEDIA_PATH_PROBE_POOL.get_or_init(|| {
        let (sender, receiver) =
            mpsc::sync_channel::<MediaPathProbeJob>(MEDIA_PATH_PROBE_QUEUE_CAPACITY);
        let receiver = std::sync::Arc::new(Mutex::new(receiver));
        for index in 0..MEDIA_PATH_PROBE_WORKERS {
            let receiver = receiver.clone();
            std::thread::Builder::new()
                .name(format!("voxvulgi-media-probe-{index}"))
                .spawn(move || loop {
                    let request = receiver.lock().unwrap_or_else(|p| p.into_inner()).recv();
                    let Ok(job) = request else {
                        break;
                    };
                    job();
                })
                .expect("media probe worker must start");
        }
        sender
    })
}

pub(crate) fn media_path_observations() -> &'static Mutex<HashMap<String, (Instant, MediaPathObservation)>> {
    MEDIA_PATH_OBSERVATIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn media_path_observation_generations() -> &'static Mutex<HashMap<String, (u64, Instant)>> {
    MEDIA_PATH_OBSERVATION_GENERATIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn media_path_observation_generation(path: &str) -> u64 {
    let mut generations = media_path_observation_generations()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some((generation, touched_at)) = generations.get_mut(path) else {
        return 0;
    };
    *touched_at = Instant::now();
    *generation
}

fn bound_media_path_observation_generations(
    generations: &mut HashMap<String, (u64, Instant)>,
    incoming_path: &str,
) {
    if !generations.contains_key(incoming_path)
        && generations.len() >= MEDIA_PATH_OBSERVATION_CACHE_CAPACITY
    {
        if let Some(oldest) = generations
            .iter()
            .min_by_key(|(_, (_, touched_at))| *touched_at)
            .map(|(path, _)| path.clone())
        {
            generations.remove(&oldest);
        }
    }
}

pub(crate) fn cache_media_path_observation(path: &str, observation: MediaPathObservation) {
    let mut cache = media_path_observations()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !cache.contains_key(path) && cache.len() >= MEDIA_PATH_OBSERVATION_CACHE_CAPACITY {
        if let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, (observed_at, _))| *observed_at)
            .map(|(key, _)| key.clone())
        {
            cache.remove(&oldest);
            media_path_observation_generations()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&oldest);
        }
    }
    cache.insert(path.to_string(), (Instant::now(), observation));
}

// WP-0320: the fresh probe is never cached (see `observe_media_path_fresh`); NAS probe load is
// bounded by the persisted observation refresh interval in `commit_media_path_observation_if_current`.
// Thread-local (not a shared global) so parallel `cargo test` threads cannot inflate each
// other's dispatch counts; each `#[test]` runs on its own thread.
#[cfg(test)]
thread_local! {
    static MEDIA_PATH_FRESH_PROBE_DISPATCH_COUNT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Windows answers for a share or network that is not there; Rust reports several of them as
/// `NotFound`, but none of them says that a file is absent.
const NETWORK_UNAVAILABLE: [i32; 12] = [
    51,   // ERROR_REM_NOT_LIST
    53,   // ERROR_BAD_NETPATH
    59,   // ERROR_UNEXP_NET_ERR
    64,   // ERROR_NETNAME_DELETED
    67,   // ERROR_BAD_NET_NAME
    121,  // ERROR_SEM_TIMEOUT
    1203, // ERROR_NO_NET_OR_BAD_PATH
    1222, // ERROR_NO_NETWORK
    1231, // ERROR_NETWORK_UNREACHABLE
    1232, // ERROR_HOST_UNREACHABLE
    1311, // ERROR_NO_LOGON_SERVERS
    2250, // ERROR_NOT_CONNECTED
];

/// Whether an error says that the storage, not the file, is not there.
pub(crate) fn storage_not_answering(error: &std::io::Error) -> bool {
    error.raw_os_error().is_some_and(|code| NETWORK_UNAVAILABLE.contains(&code))
}

/// The root that must answer before an absent file counts as missing: the share of a UNC path
/// (`\\host\share\`, also `\\?\UNC\host\share\`) or the drive of a drive path (`Z:\`, `\\?\Z:\`).
pub(crate) fn storage_root(path: &Path) -> Option<PathBuf> {
    let text = path.to_string_lossy().replace('/', "\\");
    let starts = |prefix: &str| text.get(..prefix.len()).is_some_and(|start| start.eq_ignore_ascii_case(prefix));
    let (prefix, rest) = if starts(r"\\?\UNC\") || starts(r"\\.\UNC\") {
        (&text[..8], &text[8..])
    } else if starts(r"\\?\") || starts(r"\\.\") {
        (&text[..4], &text[4..])
    } else if starts(r"\\") {
        (&text[..2], &text[2..])
    } else {
        ("", text.as_str())
    };
    let bytes = rest.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && !prefix.ends_with("UNC\\") && prefix != r"\\" {
        return Some(PathBuf::from(format!("{prefix}{}\\", &rest[..2])));
    }
    if prefix == r"\\" || prefix.ends_with("UNC\\") {
        let mut parts = rest.split('\\').filter(|part| !part.is_empty());
        let (host, share) = (parts.next()?, parts.next()?);
        return Some(PathBuf::from(format!("{prefix}{host}\\{share}\\")));
    }
    None
}

/// How long the answer of a root is reused: shorter than the refresh of an unreachable file, so
/// a root that answers again clears those within one refresh.
const STORAGE_ROOT_ANSWER_TTL: Duration = Duration::from_secs(15);
const STORAGE_ROOT_CHECK_TIMEOUT: Duration = Duration::from_millis(700);

type RootAnswer = Arc<Mutex<Option<(Instant, bool)>>>;
static STORAGE_ROOT_ANSWERS: OnceLock<Mutex<HashMap<String, RootAnswer>>> = OnceLock::new();

#[cfg(test)]
static STORAGE_ROOT_CHECKS: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
#[cfg(test)]
static STORAGE_ROOTS_FOR_TEST: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();

/// How often each root was asked, for tests.
#[cfg(test)]
pub(crate) fn storage_root_checks(root: &Path) -> u64 {
    STORAGE_ROOT_CHECKS.get_or_init(Default::default).lock().unwrap().get(&root_key(root)).copied().unwrap_or(0)
}

/// A root a test declares to answer or not; its answers are still cached and counted.
#[cfg(test)]
pub(crate) fn storage_root_for_test(root: &Path, answers: bool) {
    STORAGE_ROOTS_FOR_TEST.get_or_init(Default::default).lock().unwrap().insert(root_key(root), answers);
}

fn root_key(root: &Path) -> String {
    root.to_string_lossy().to_lowercase()
}

/// Whether a root answers as a folder within 700 ms. One check per root and 15 s however many
/// files are probed: the others wait for it and reuse its answer.
pub(crate) fn storage_root_answers(root: &Path) -> bool {
    storage_root_answers_within(root, STORAGE_ROOT_ANSWER_TTL)
}

/// The same with an answer no older than `max_age`; an absent file is judged on a fresh one.
fn storage_root_answers_within(root: &Path, max_age: Duration) -> bool {
    let key = root_key(root);
    let entry = STORAGE_ROOT_ANSWERS.get_or_init(Default::default).lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()).entry(key.clone()).or_default().clone();
    let mut answer = entry.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((at, answers)) = *answer {
        if at.elapsed() < max_age { return answers; }
    }
    #[cfg(test)]
    { *STORAGE_ROOT_CHECKS.get_or_init(Default::default).lock().unwrap().entry(key.clone()).or_default() += 1; }
    #[cfg(test)]
    let declared = STORAGE_ROOTS_FOR_TEST.get_or_init(Default::default).lock().unwrap().get(&key).copied();
    #[cfg(not(test))]
    let declared: Option<bool> = None;
    let answers = declared.unwrap_or_else(|| crate::paths::path_is_dir_bounded(root, STORAGE_ROOT_CHECK_TIMEOUT));
    *answer = Some((Instant::now(), answers));
    answers
}

/// A file's state from what its storage said: absent counts as missing only when every root it
/// lives under answered; otherwise the storage is unreachable, never the file gone.
pub(crate) fn observation_from_answer(
    file: std::io::Result<std::fs::Metadata>, roots_answer: impl FnOnce() -> bool,
) -> MediaPathObservation {
    match file {
        Ok(metadata) if metadata.is_file() => MediaPathObservation::Present,
        Ok(_) => MediaPathObservation::Missing,
        Err(error) => absence_from_error(&error, roots_answer),
    }
}

fn absence_from_error(error: &std::io::Error, roots_answer: impl FnOnce() -> bool) -> MediaPathObservation {
    if storage_not_answering(error) || error.kind() != std::io::ErrorKind::NotFound {
        MediaPathObservation::Unreachable
    } else if roots_answer() {
        MediaPathObservation::Missing
    } else {
        MediaPathObservation::Unreachable
    }
}

/// Whether `path` is provably absent: its error says not found and its root answers now. Any
/// other answer leaves its state unknown, so nothing may be recorded as deleted or gone.
pub(crate) fn absence_confirmed(path: &Path, error: &std::io::Error, extra_root: Option<&Path>) -> bool {
    absence_from_error(error, || roots_answer(path, extra_root, ABSENCE_ROOT_ANSWER_AGE)) == MediaPathObservation::Missing
}

/// An absent file is judged on a root answer at most this old, so a share that went away a
/// moment ago does not make its files missing.
const ABSENCE_ROOT_ANSWER_AGE: Duration = Duration::from_secs(2);

fn roots_answer(candidate: &Path, extra_root: Option<&Path>, max_age: Duration) -> bool {
    storage_root(candidate).is_none_or(|root| storage_root_answers_within(&root, max_age))
        && extra_root.is_none_or(|root| storage_root_answers_within(root, max_age))
}

pub(crate) fn probe_media_path_read_only(candidate: PathBuf) -> MediaPathObservation {
    probe_media_path_under(candidate, None)
}

/// The probe of a file reached through an active root alias: `alias_root` (the alias target)
/// must answer too before the file counts as missing.
pub(crate) fn probe_media_path_under(candidate: PathBuf, alias_root: Option<PathBuf>) -> MediaPathObservation {
    #[cfg(test)]
    MEDIA_PATH_FRESH_PROBE_DISPATCH_COUNT.with(|count| count.set(count.get() + 1));
    let (sender, receiver) = mpsc::sync_channel(1);
    let job: MediaPathProbeJob = Box::new(move || {
        // A root that does not answer makes every file under it unreachable without asking for
        // the file; an absent file is missing only when its roots answer now.
        let observation = if !roots_answer(&candidate, alias_root.as_deref(), STORAGE_ROOT_ANSWER_TTL) {
            MediaPathObservation::Unreachable
        } else {
            observation_from_answer(std::fs::metadata(&candidate), || roots_answer(&candidate, alias_root.as_deref(), ABSENCE_ROOT_ANSWER_AGE))
        };
        let _ = sender.try_send(observation);
    });
    match media_path_probe_pool().try_send(job) {
        Ok(()) => media_path_observation_from_probe_receive(
            receiver.recv_timeout(MEDIA_PATH_OBSERVATION_TIMEOUT),
        ),
        Err(mpsc::TrySendError::Full(_)) => MediaPathObservation::Slow,
        Err(mpsc::TrySendError::Disconnected(_)) => MediaPathObservation::Unreachable,
    }
}

/// Runs a read-only storage inspection on the probe pool under the probe's own limits (same
/// workers, same queue, same timeout), so a NAS that stops answering after a successful probe
/// cannot pin the caller. `Err(Slow)` when the pool is full or the call did not answer in time,
/// `Err(Unreachable)` when the pool is gone. The call must not change anything on storage: a
/// timed-out call keeps running on its worker and its result is discarded.
pub(crate) fn bounded_storage_inspection<T: Send + 'static>(
    inspect: impl FnOnce() -> T + Send + 'static,
) -> std::result::Result<T, MediaPathObservation> {
    let (sender, receiver) = mpsc::sync_channel(1);
    let job: MediaPathProbeJob = Box::new(move || {
        let _ = sender.try_send(inspect());
    });
    match media_path_probe_pool().try_send(job) {
        Ok(()) => match receiver.recv_timeout(MEDIA_PATH_OBSERVATION_TIMEOUT) {
            Ok(value) => Ok(value),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(MediaPathObservation::Slow),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(MediaPathObservation::Unreachable),
        },
        Err(mpsc::TrySendError::Full(_)) => Err(MediaPathObservation::Slow),
        Err(mpsc::TrySendError::Disconnected(_)) => Err(MediaPathObservation::Unreachable),
    }
}

/// How long a stored observation stays current before the next trigger probes again, as the
/// SQLite library stored it (WP-0320: a present file is re-verified hourly; deletions and
/// relocations inside the app invalidate explicitly).
pub(crate) fn media_path_observation_refresh_after_ms(observation: MediaPathObservation) -> i64 {
    match observation {
        MediaPathObservation::Present => 60 * 60 * 1000,
        MediaPathObservation::Missing => 2 * 60 * 1000,
        MediaPathObservation::Unreachable => 30 * 1000,
        MediaPathObservation::Slow => 15 * 1000,
    }
}

pub(crate) fn media_path_observation_state(observation: MediaPathObservation) -> &'static str {
    match observation {
        MediaPathObservation::Present => "present",
        MediaPathObservation::Missing => "missing",
        MediaPathObservation::Unreachable => "unreachable",
        MediaPathObservation::Slow => "slow",
    }
}

pub(crate) fn media_path_observation_from_probe_receive(
    result: std::result::Result<MediaPathObservation, mpsc::RecvTimeoutError>,
) -> MediaPathObservation {
    match result {
        Ok(observation) => observation,
        Err(mpsc::RecvTimeoutError::Timeout) => MediaPathObservation::Slow,
        Err(mpsc::RecvTimeoutError::Disconnected) => MediaPathObservation::Unreachable,
    }
}

pub(crate) fn emit_media_path_probe_completed(
    paths: &AppPaths,
    causal: Option<&MediaProbeCausalEnvelope>,
    generation: u64,
    observation: MediaPathObservation,
    source: &str,
    duration: Duration,
) {
    let result = match observation {
        MediaPathObservation::Present => "present",
        MediaPathObservation::Missing => "missing",
        MediaPathObservation::Unreachable => "unreachable",
        MediaPathObservation::Slow => "slow",
    };
    crate::diagnostics::emit_trace_event(
        paths,
        "media_path_probe_completed",
        if matches!(
            observation,
            MediaPathObservation::Unreachable | MediaPathObservation::Slow
        ) {
            "warn"
        } else {
            "info"
        },
        media_path_probe_details(causal, generation, source, Some(duration), Some(result)),
    );
}

pub(crate) fn media_path_probe_details(
    causal: Option<&MediaProbeCausalEnvelope>,
    generation: u64,
    source: &str,
    duration: Option<Duration>,
    result: Option<&str>,
) -> serde_json::Value {
    serde_json::json!({
        "request_id": causal.and_then(|value| value.request_id.clone()),
        "span_id": causal.and_then(|value| value.span_id.clone()),
        "incident_id": causal.and_then(|value| value.incident_id.clone()),
        "duration_ms": duration.map(|value| value.as_millis() as u64),
        "source": source,
        "generation": generation,
        "result": result,
    })
}

pub(crate) fn invalidate_media_path_observation_memory(path: &str) {
    media_path_observations()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(path);
    // WP-0320 MT-2: every correctness-boundary invalidation path funnels through here, so the
    // narrower fresh-probe `present` cache must be cleared alongside the general one or a caller
    // that invalidated "the" observation for `path` would still read a stale cached `Present`.
    let mut generations = media_path_observation_generations()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    bound_media_path_observation_generations(&mut generations, path);
    let generation = generations
        .entry(path.to_string())
        .or_insert_with(|| (0, Instant::now()));
    generation.0 = generation.0.saturating_add(1);
    generation.1 = Instant::now();
}

pub(crate) fn invalidate_media_path_observation_rewrite_memory(old_path: &str, new_path: &str) {
    invalidate_media_path_observation_memory(old_path);
    if !old_path.eq_ignore_ascii_case(new_path) {
        invalidate_media_path_observation_memory(new_path);
    }
}

pub(crate) fn media_path_observation_from_str(value: &str) -> MediaPathObservation {
    match value {
        "present" => MediaPathObservation::Present,
        "missing" => MediaPathObservation::Missing,
        "slow" => MediaPathObservation::Slow,
        _ => MediaPathObservation::Unreachable,
    }
}

// Explicitly `#[cfg(test)]`-gated (not relying on enclosing `mod tests`, which closes above this
// point in the file) so a plain, non-test `cargo check`/build does not try to resolve the
// `#[cfg(test)]`-gated `MEDIA_PATH_FRESH_PROBE_DISPATCH_COUNT` thread-local.
#[cfg(test)]
pub(crate) fn media_path_fresh_probe_dispatch_count() -> u64 {
    MEDIA_PATH_FRESH_PROBE_DISPATCH_COUNT.with(|count| count.get())
}

#[test]
fn wp0354_bounded_storage_inspection_returns_the_result_or_gives_up_at_the_probe_timeout() {
    assert_eq!(bounded_storage_inspection(|| 7), Ok(7));
    let started = Instant::now();
    let stalled = bounded_storage_inspection(|| std::thread::sleep(Duration::from_millis(2_200)));
    assert_eq!(stalled, Err(MediaPathObservation::Slow));
    let waited = started.elapsed();
    assert!(waited >= MEDIA_PATH_OBSERVATION_TIMEOUT && waited < Duration::from_millis(2_100), "{waited:?}");
    assert_eq!((MEDIA_PATH_PROBE_WORKERS, MEDIA_PATH_PROBE_QUEUE_CAPACITY, MEDIA_PATH_OBSERVATION_TIMEOUT, MEDIA_PATH_OBSERVATION_TTL),
        (4, 64, Duration::from_millis(1_500), Duration::from_secs(30)));
}

#[test]
fn media_observation_cache_is_bounded_and_evicts_oldest_entry() {
    let mut cache = media_path_observations()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache.clear();
    drop(cache);
    for index in 0..=MEDIA_PATH_OBSERVATION_CACHE_CAPACITY {
        cache_media_path_observation(
            &format!("bounded-observation-{index}"),
            MediaPathObservation::Missing,
        );
    }
    let cache = media_path_observations()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    assert_eq!(cache.len(), MEDIA_PATH_OBSERVATION_CACHE_CAPACITY);
    assert!(!cache.contains_key("bounded-observation-0"));
    assert!(cache.contains_key(&format!(
        "bounded-observation-{MEDIA_PATH_OBSERVATION_CACHE_CAPACITY}"
    )));
}

#[test]
fn media_observation_generation_map_is_bounded_beyond_4096_paths() {
    let mut generations = media_path_observation_generations()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    generations.clear();
    for index in 0..=(MEDIA_PATH_OBSERVATION_CACHE_CAPACITY + 64) {
        let path = format!("bounded-generation-{index}");
        bound_media_path_observation_generations(&mut generations, &path);
        generations.insert(path, (index as u64, Instant::now()));
    }
    assert_eq!(generations.len(), MEDIA_PATH_OBSERVATION_CACHE_CAPACITY);
    assert!(!generations.contains_key("bounded-generation-0"));
    assert!(generations.contains_key(&format!(
        "bounded-generation-{}",
        MEDIA_PATH_OBSERVATION_CACHE_CAPACITY + 64
    )));
}

#[test]
fn nas_probe_receipt_preserves_causal_envelope_generation_source_duration_and_result() {
    let causal = MediaProbeCausalEnvelope {
        request_id: Some("request-fixture".into()),
        span_id: Some("span-fixture".into()),
        incident_id: Some("incident-fixture".into()),
    };
    let details = media_path_probe_details(
        Some(&causal),
        17,
        "nas_bounded_worker_pool",
        Some(Duration::from_millis(23)),
        Some("unreachable"),
    );
    assert_eq!(details["request_id"], "request-fixture");
    assert_eq!(details["span_id"], "span-fixture");
    assert_eq!(details["incident_id"], "incident-fixture");
    assert_eq!(details["generation"], 17);
    assert_eq!(details["duration_ms"], 23);
    assert_eq!(details["source"], "nas_bounded_worker_pool");
    assert_eq!(details["result"], "unreachable");
}

// WP-0354 MT-03 N0: pins the NAS media probe pool limits so they cannot change silently when
// the pool is extracted from this module.
#[cfg(test)]
#[test]
fn media_observation_probe_pool_constants_are_pinned() {
    assert_eq!(MEDIA_PATH_OBSERVATION_TTL, Duration::from_secs(30));
    assert_eq!(MEDIA_PATH_OBSERVATION_TIMEOUT, Duration::from_millis(1_500));
    assert_eq!(MEDIA_PATH_PROBE_QUEUE_CAPACITY, 64);
    assert_eq!(MEDIA_PATH_PROBE_WORKERS, 4);
    assert_eq!(MEDIA_PATH_OBSERVATION_CACHE_CAPACITY, 4_096);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_probe_receive_timeout_is_slow_and_disconnect_is_unreachable() {
        assert_eq!(
            media_path_observation_from_probe_receive(Ok(MediaPathObservation::Present)),
            MediaPathObservation::Present
        );
        assert_eq!(
            media_path_observation_from_probe_receive(Err(mpsc::RecvTimeoutError::Timeout)),
            MediaPathObservation::Slow
        );
        assert_eq!(
            media_path_observation_from_probe_receive(Err(mpsc::RecvTimeoutError::Disconnected)),
            MediaPathObservation::Unreachable
        );
    }

    #[test]
    fn k16_an_absent_file_is_missing_only_when_its_root_answers_for_every_path_form() {
        use std::io::Error;
        // Each form: the path, its root, and whether a test declares that root answering.
        let forms = [
            (r"\\k16-unit-a.invalid\share\root\job\x.mkv", r"\\k16-unit-a.invalid\share\", false),
            (r"\\?\UNC\k16-unit-b.invalid\share\root\x.mkv", r"\\?\UNC\k16-unit-b.invalid\share\", false),
            (r"Z:\voxvulgi\x.mkv", r"Z:\", false),
            (r"\\?\Z:\voxvulgi\x.mkv", r"\\?\Z:\", false),
            (r"\\k16-unit-c.invalid\share\x.mkv", r"\\k16-unit-c.invalid\share\", true),
            (r"\\?\UNC\k16-unit-d.invalid\share\x.mkv", r"\\?\UNC\k16-unit-d.invalid\share\", true),
            (r"Q:\voxvulgi\x.mkv", r"Q:\", true),
            (r"\\?\Q:\voxvulgi\x.mkv", r"\\?\Q:\", true),
        ];
        for (path, root, answers) in forms {
            let path = Path::new(path);
            assert_eq!(storage_root(path).as_deref(), Some(Path::new(root)), "{}", path.display());
            storage_root_for_test(Path::new(root), answers);
            for code in [2, 3, 53, 67, 1231, 64] {
                let error = Error::from_raw_os_error(code);
                // Only "file or path not found" on a root that answers is an absent file.
                let absent = answers && matches!(code, 2 | 3);
                assert_eq!(absence_confirmed(path, &error, None), absent, "{} code {code}", path.display());
                let expected = if absent { MediaPathObservation::Missing } else { MediaPathObservation::Unreachable };
                assert_eq!(observation_from_answer(Err(Error::from_raw_os_error(code)), || answers), expected, "code {code}");
            }
        }
        // An alias target that does not answer keeps an absent file unknown on an answering root.
        storage_root_for_test(Path::new(r"\\k16-unit-e.invalid\target\"), false);
        assert!(!absence_confirmed(Path::new(r"Q:\voxvulgi\x.mkv"), &Error::from_raw_os_error(3), Some(Path::new(r"\\k16-unit-e.invalid\target\"))));
        assert_eq!(storage_root(Path::new("relative\\x.mkv")), None);
        assert_eq!(storage_root(Path::new(r"C:/videos/x.mkv")).as_deref(), Some(Path::new(r"C:\")));
    }

    #[test]
    fn k16_a_share_whose_host_does_not_resolve_is_unreachable_not_missing() {
        // The real answer of Windows for a host that does not resolve (C10): not found, code 3.
        let path = PathBuf::from(r"\\k16-real.invalid\share\root\job\first.mkv");
        assert_eq!(probe_media_path_read_only(path.clone()), MediaPathObservation::Unreachable);
        let error = std::fs::metadata(&path).unwrap_err();
        assert!(!absence_confirmed(&path, &error, None), "{error:?}");
    }

    #[test]
    fn media_probe_read_only_reports_present_for_a_file_and_missing_for_an_absent_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        let present = dir.path().join("probe_present.mkv");
        std::fs::write(&present, b"fixture").expect("write fixture");
        assert_eq!(
            probe_media_path_read_only(present),
            MediaPathObservation::Present
        );
        assert_eq!(
            probe_media_path_read_only(dir.path().join("probe_absent.mkv")),
            MediaPathObservation::Missing
        );
    }

    // WP-0354: the SQLite library tests (invalidation forces refresh, late probe commit, relocate
    // invalidation) reached these two functions through the database. Their in-memory contract:
    #[test]
    fn media_probe_invalidation_drops_the_cached_observation_and_advances_the_generation() {
        let path = format!("wp0354-invalidate-{}", std::process::id());
        cache_media_path_observation(&path, MediaPathObservation::Present);
        assert!(media_path_observations().lock().unwrap().contains_key(&path));
        let before = media_path_observation_generation(&path);
        invalidate_media_path_observation_memory(&path);
        assert!(!media_path_observations().lock().unwrap().contains_key(&path));
        assert_eq!(media_path_observation_generation(&path), before + 1);
    }

    #[test]
    fn media_probe_rewrite_invalidation_covers_the_old_and_the_new_path_once_each() {
        let old = format!("wp0354-rewrite-old-{}", std::process::id());
        let new = format!("wp0354-rewrite-new-{}", std::process::id());
        for path in [&old, &new] {
            cache_media_path_observation(path, MediaPathObservation::Present);
        }
        let (old_before, new_before) = (media_path_observation_generation(&old), media_path_observation_generation(&new));
        invalidate_media_path_observation_rewrite_memory(&old, &new);
        assert_eq!(media_path_observation_generation(&old), old_before + 1);
        assert_eq!(media_path_observation_generation(&new), new_before + 1);
        let cache = media_path_observations().lock().unwrap();
        assert!(!cache.contains_key(&old) && !cache.contains_key(&new));
        drop(cache);
        // A rewrite that only changes letter case is one path and is invalidated once.
        let same = old.to_uppercase();
        let before = media_path_observation_generation(&old);
        invalidate_media_path_observation_rewrite_memory(&old, &same);
        assert_eq!(media_path_observation_generation(&old), before + 1);
        assert_eq!(media_path_observation_generation(&same), 0);
    }
}
