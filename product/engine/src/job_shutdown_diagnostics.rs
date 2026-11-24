//! Non-secret ownership snapshots for shutdown waits; never changes cancellation or joins.
use super::*;
use std::sync::atomic::{AtomicU32, AtomicU64};

#[derive(Default)]
struct Pipe {
    done: AtomicBool,
    bytes: AtomicU64,
    thread: AtomicU32,
}

pub(super) struct Child {
    pid: u32,
    phase: Mutex<&'static str>,
    stdout: Pipe,
    stderr: Pipe,
}

#[derive(Clone)]
struct Worker {
    token: u64,
    job_id: String,
    job_type: String,
    attempt: u32,
    thread: u32,
    child: Option<Arc<Child>>,
}

static WORKERS: OnceLock<Mutex<HashMap<String, Worker>>> = OnceLock::new();
fn workers() -> &'static Mutex<HashMap<String, Worker>> {
    WORKERS.get_or_init(Default::default)
}
fn identity(paths: &AppPaths, id: &str) -> String {
    format!("{}:{id}", paths.base_dir.display())
}
fn native_thread() -> u32 {
    #[cfg(windows)]
    {
        unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
    }
    #[cfg(not(windows))]
    {
        0
    }
}

static GENERATION: AtomicU64 = AtomicU64::new(1);
thread_local! { static OWNER: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) }; }
pub(super) struct WorkerGuard(String, u64);
impl WorkerGuard {
    pub(super) fn enter(paths: &AppPaths, id: &str, job_type: &str, attempt: u32) -> Self {
        let key = identity(paths, id);
        let token = GENERATION.fetch_add(1, Ordering::Relaxed);
        OWNER.with(|owner| owner.set(Some(token)));
        workers().lock().unwrap_or_else(|e| e.into_inner()).insert(
            key.clone(),
            Worker {
                token,
                job_id: id.into(),
                job_type: job_type.into(),
                attempt,
                thread: native_thread(),
                child: None,
            },
        );
        Self(key, token)
    }
}
impl Drop for WorkerGuard {
    fn drop(&mut self) {
        let mut registry = workers().lock().unwrap_or_else(|e| e.into_inner());
        if registry
            .get(&self.0)
            .is_some_and(|worker| worker.token == self.1)
        {
            registry.remove(&self.0);
        }
        OWNER.with(|owner| {
            if owner.get() == Some(self.1) {
                owner.set(None);
            }
        });
    }
}

impl Child {
    pub(super) fn enter(paths: &AppPaths, id: Option<&str>, pid: u32) -> Arc<Self> {
        let child = Arc::new(Self {
            pid,
            phase: Mutex::new("polling"),
            stdout: Pipe::default(),
            stderr: Pipe::default(),
        });
        if let Some(id) = id {
            if let Some(worker) = workers()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_mut(&identity(paths, id))
            {
                if OWNER.with(|owner| owner.get()) == Some(worker.token) {
                    worker.child = Some(child.clone());
                }
            }
        }
        child
    }
    pub(super) fn phase(&self, phase: &'static str) {
        *self.phase.lock().unwrap_or_else(|e| e.into_inner()) = phase;
    }
    pub(super) fn reader_started(&self, stdout: bool) {
        let pipe = if stdout { &self.stdout } else { &self.stderr };
        pipe.thread.store(native_thread(), Ordering::Relaxed);
    }
    pub(super) fn reader_done(&self, stdout: bool, bytes: usize) {
        let pipe = if stdout { &self.stdout } else { &self.stderr };
        pipe.bytes.store(bytes as u64, Ordering::Relaxed);
        pipe.done.store(true, Ordering::Release);
    }
    fn snapshot(&self) -> serde_json::Value {
        let pipe = |p: &Pipe| serde_json::json!({"native_thread_id":p.thread.load(Ordering::Relaxed),"completed":p.done.load(Ordering::Acquire),"completed_output_bytes":p.bytes.load(Ordering::Relaxed)});
        serde_json::json!({"pid":self.pid,"phase":*self.phase.lock().unwrap_or_else(|e|e.into_inner()),"stdout":pipe(&self.stdout),"stderr":pipe(&self.stderr)})
    }
}

pub(super) fn snapshot() -> serde_json::Value {
    let registry = workers().lock().unwrap_or_else(|e| e.into_inner());
    let total = registry.len();
    let mut rows=registry.values().take(32).map(|w|serde_json::json!({"worker_generation":w.token,"job_id":w.job_id,"job_type":w.job_type,"attempt_no":w.attempt,"native_thread_id":w.thread,"child":w.child.as_ref().map(|v|v.snapshot())})).collect::<Vec<_>>();
    rows.sort_by(|a, b| a["job_id"].as_str().cmp(&b["job_id"].as_str()));
    serde_json::json!({"active_workers":rows,"active_worker_count":total,"truncated":total>32,"scope":"Owned worker/child control phases only; no source output or parameters"})
}

pub(super) fn unfinished_threads(handles: &[thread::JoinHandle<()>]) -> serde_json::Value {
    let total = handles.iter().filter(|h| !h.is_finished()).count();
    let rows = handles.iter().filter(|h| !h.is_finished()).take(32)
        .map(|h|serde_json::json!({"rust_thread_id":format!("{:?}",h.thread().id()),"name":h.thread().name()})).collect::<Vec<_>>();
    serde_json::json!({"total":total,"truncated":total>32,"threads":rows})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wp0340_shutdown_phase_retains_reader_and_child_identity_without_output() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().to_path_buf());
        let guard = WorkerGuard::enter(
            &paths,
            "owned-phase-worker",
            "youtube_subscription_refresh_v1",
            4,
        );
        let child = Child::enter(&paths, Some("owned-phase-worker"), 123);
        child.phase("stdout_join");
        child.reader_started(true);
        child.reader_done(false, 37);
        let view = snapshot();
        let row = view["active_workers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["job_id"] == "owned-phase-worker")
            .unwrap();
        assert_eq!(row["attempt_no"], 4);
        assert_eq!(row["child"]["pid"], 123);
        assert_eq!(row["child"]["phase"], "stdout_join");
        assert_eq!(row["child"]["stdout"]["completed"], false);
        assert_eq!(row["child"]["stderr"]["completed"], true);
        assert_eq!(row["child"]["stderr"]["completed_output_bytes"], 37);
        drop(guard);
        assert!(!snapshot().to_string().contains("owned-phase-worker"));
    }

    #[test]
    fn wp0340_shutdown_named_unfinished_thread_is_attributed_until_joined() {
        let (release, wait) = std::sync::mpsc::channel();
        let handle = thread::Builder::new()
            .name("owned-shutdown-test".into())
            .spawn(move || {
                wait.recv().unwrap();
            })
            .unwrap();
        let handles = vec![handle];
        let before = unfinished_threads(&handles);
        assert_eq!(before["total"], 1);
        assert_eq!(before["threads"][0]["name"], "owned-shutdown-test");
        release.send(()).unwrap();
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(unfinished_threads(&[])["total"], 0);
    }
    #[test]
    fn wp0340_shutdown_reader_phase_changes_only_after_actual_reader_completion() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().to_path_buf());
        let child = Child::enter(&paths, None, 987);
        let reader = child.clone();
        let (started, ready) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let handle = thread::spawn(move || {
            reader.reader_started(true);
            started.send(()).unwrap();
            wait.recv().unwrap();
            reader.reader_done(true, 91);
        });
        ready.recv().unwrap();
        child.phase("stdout_join");
        assert_eq!(child.snapshot()["stdout"]["completed"], false);
        release.send(()).unwrap();
        handle.join().unwrap();
        assert_eq!(child.snapshot()["stdout"]["completed"], true);
        assert_eq!(child.snapshot()["stdout"]["completed_output_bytes"], 91);
    }

    #[test]
    fn wp0340_shutdown_old_attempt_guard_cannot_remove_new_attempt_identity() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().to_path_buf());
        let first = WorkerGuard::enter(
            &paths,
            "overlapping-attempt",
            "youtube_subscription_refresh_v1",
            1,
        );
        let second = WorkerGuard::enter(
            &paths,
            "overlapping-attempt",
            "youtube_subscription_refresh_v1",
            2,
        );
        let third = WorkerGuard::enter(
            &paths,
            "overlapping-attempt",
            "youtube_subscription_refresh_v1",
            3,
        );
        drop(first);
        drop(second);
        let child = Child::enter(&paths, Some("overlapping-attempt"), 321);
        let key = identity(&paths, "overlapping-attempt");
        {
            let registry = workers().lock().unwrap();
            let worker = registry.get(&key).unwrap();
            assert_eq!(worker.attempt, 3);
            assert_eq!(worker.token, third.1);
            assert!(Arc::ptr_eq(worker.child.as_ref().unwrap(), &child));
        }
        drop(third);
        assert!(!workers().lock().unwrap().contains_key(&key));
    }
}
