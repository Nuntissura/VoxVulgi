use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use voxvulgi_engine::{paths::AppPaths, root_rebind};

use super::{ShellPathResult, ShellPathStatus};

const MAX_SHELL_WORKERS: usize = 2;
const SHELL_DEADLINE: Duration = Duration::from_secs(8);
const MAX_STATUS_PATHS: usize = 256;
const PENDING: u8 = 0;
const DISPATCHED: u8 = 1;
const EXPIRED: u8 = 2;

pub(super) enum ShellAction {
    Open,
    Reveal,
    OpenParent,
}

#[cfg(not(feature = "surreal_desktop_build"))]
pub(super) enum SubscriptionKind {
    Youtube,
    Instagram,
}

struct WorkerBudget {
    active: AtomicUsize,
    maximum: usize,
}

impl WorkerBudget {
    fn admit(self: &Arc<Self>) -> Result<WorkerPermit, String> {
        self.active
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |active| {
                (active < self.maximum).then_some(active + 1)
            })
            .map_err(|_| "File opening is still busy with earlier storage or system requests. Try again when those requests finish.".to_string())?;
        Ok(WorkerPermit(Arc::clone(self)))
    }
}

struct WorkerPermit(Arc<WorkerBudget>);

impl Drop for WorkerPermit {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::AcqRel);
    }
}

fn worker_budget() -> Arc<WorkerBudget> {
    static BUDGET: OnceLock<Arc<WorkerBudget>> = OnceLock::new();
    Arc::clone(BUDGET.get_or_init(|| {
        Arc::new(WorkerBudget {
            active: AtomicUsize::new(0),
            maximum: MAX_SHELL_WORKERS,
        })
    }))
}

struct DispatchGate {
    deadline: Instant,
    phase: AtomicU8,
}

impl DispatchGate {
    fn check_pending(&self) -> Result<(), String> {
        if Instant::now() >= self.deadline || self.phase.load(Ordering::Acquire) == EXPIRED {
            return Err("File request expired before system dispatch; nothing was opened.".into());
        }
        Ok(())
    }

    fn begin_dispatch(&self) -> Result<(), String> {
        self.check_pending()?;
        self.phase
            .compare_exchange(PENDING, DISPATCHED, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| {
                "File request expired before system dispatch; nothing was opened.".to_string()
            })?;
        Ok(())
    }

    fn timeout_message(&self) -> String {
        if self
            .phase
            .compare_exchange(PENDING, EXPIRED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            "File or folder lookup timed out; nothing was opened. The app remains available while the storage request finishes.".into()
        } else {
            "The open request was sent to the operating system, but it has not returned. Opening may still complete; its outcome is unknown. The app remains available.".into()
        }
    }
}

async fn shell_work<T: Send + 'static>(
    budget: Arc<WorkerBudget>,
    timeout: Duration,
    work: impl FnOnce(&DispatchGate) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let permit = budget.admit()?;
    let gate = Arc::new(DispatchGate {
        deadline: Instant::now() + timeout,
        phase: AtomicU8::new(PENDING),
    });
    let worker_gate = Arc::clone(&gate);
    let worker = tauri::async_runtime::spawn_blocking(move || {
        // A timed-out filesystem or OS call keeps its slot until the real work returns.
        let _permit = permit;
        worker_gate.check_pending()?;
        work(&worker_gate)
    });
    match tokio::time::timeout(timeout, worker).await {
        Ok(result) => result.map_err(|error| format!("File request worker failed: {error}"))?,
        Err(_) => Err(gate.timeout_message()),
    }
}

fn normalize_shell_path(path: String, label: &str) -> Result<PathBuf, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(format!("{label} is empty"));
    }
    if trimmed.contains('\0') {
        return Err(format!("{label} contains invalid characters"));
    }
    let mut target = PathBuf::from(trimmed);
    if !target.is_absolute() {
        target = std::env::current_dir()
            .map_err(|error| error.to_string())?
            .join(target);
    }
    Ok(target.canonicalize().unwrap_or(target))
}

fn resolve_shell_alias(paths: Option<&AppPaths>, path: PathBuf) -> Result<PathBuf, String> {
    let Some(paths) = paths else {
        return Ok(path);
    };
    root_rebind::resolve_active_alias_path(paths, &path, false).map_err(|error| error.to_string())
}

#[cfg(not(target_os = "windows"))]
fn run_shell_command(command: &mut std::process::Command, action: &str) -> Result<(), String> {
    let status = command
        .status()
        .map_err(|error| format!("{action}: {error}"))?;
    if !status.success() {
        return Err(format!(
            "{action} failed with exit code {:?}",
            status.code()
        ));
    }
    Ok(())
}

fn shell_open_target(path: &Path, gate: &DispatchGate) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        gate.begin_dispatch()?;
        tauri_plugin_opener::open_path(path, None::<&str>)
            .map_err(|error| format!("open path: {error}"))
    }
    #[cfg(any(target_os = "macos", all(unix, not(target_os = "macos"))))]
    {
        let mut command = std::process::Command::new(if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        });
        command.arg(path.as_os_str());
        gate.begin_dispatch()?;
        run_shell_command(&mut command, "open path")
    }
}

#[cfg(any(target_os = "windows", test))]
pub(super) fn windows_reveal_status_is_success(
    is_select: bool,
    status_success: bool,
    exit_code: Option<i32>,
) -> bool {
    status_success || (is_select && exit_code == Some(1))
}

fn shell_reveal_target(path: &Path, is_dir: bool, gate: &DispatchGate) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let mut command = std::process::Command::new("explorer");
        let is_select = !is_dir;
        if is_dir {
            command.arg(path.as_os_str());
        } else {
            command.arg("/select,").arg(path.as_os_str());
        }
        gate.begin_dispatch()?;
        let status = command
            .status()
            .map_err(|error| format!("reveal path: {error}"))?;
        if !windows_reveal_status_is_success(is_select, status.success(), status.code()) {
            return Err(format!(
                "reveal path failed with exit code {:?}",
                status.code()
            ));
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        let mut command = std::process::Command::new("open");
        if !is_dir {
            command.arg("-R");
        }
        command.arg(path.as_os_str());
        gate.begin_dispatch()?;
        run_shell_command(&mut command, "reveal path")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let target = if is_dir {
            path
        } else {
            path.parent()
                .ok_or_else(|| "Path has no parent directory".to_string())?
        };
        let mut command = std::process::Command::new("xdg-open");
        command.arg(target.as_os_str());
        gate.begin_dispatch()?;
        run_shell_command(&mut command, "reveal path")
    }
}

fn dispatch(
    paths: Option<&AppPaths>,
    path: String,
    action: ShellAction,
    gate: &DispatchGate,
) -> Result<ShellPathResult, String> {
    let normalized = normalize_shell_path(path, "Path")?;
    let normalized = resolve_shell_alias(paths, normalized)?;
    let metadata = std::fs::metadata(&normalized).map_err(|error| {
        format!(
            "Cannot access path {}: {error}",
            normalized.to_string_lossy()
        )
    })?;
    gate.check_pending()?;
    let (target, method) = match action {
        ShellAction::Open => {
            shell_open_target(&normalized, gate)?;
            (normalized, "shell_open_path")
        }
        ShellAction::Reveal => {
            shell_reveal_target(&normalized, metadata.is_dir(), gate)?;
            (normalized, "shell_reveal_path")
        }
        ShellAction::OpenParent => {
            let target = if metadata.is_dir() {
                normalized
            } else {
                normalized
                    .parent()
                    .ok_or_else(|| "Path has no parent directory".to_string())?
                    .to_path_buf()
            };
            shell_open_target(&target, gate)?;
            (target, "shell_open_parent_dir")
        }
    };
    Ok(ShellPathResult {
        path: target.to_string_lossy().to_string(),
        method: method.into(),
    })
}

pub(super) async fn open(
    paths: AppPaths,
    path: String,
    action: ShellAction,
) -> Result<ShellPathResult, String> {
    shell_work(worker_budget(), SHELL_DEADLINE, move |gate| {
        dispatch(Some(&paths), path, action, gate)
    })
    .await
}

pub(super) fn shell_paths_status_impl(
    paths: Option<&AppPaths>,
    requested_paths: Vec<String>,
) -> Result<Vec<ShellPathStatus>, String> {
    inspect_paths(paths, requested_paths, None)
}

fn inspect_paths(
    paths: Option<&AppPaths>,
    requested_paths: Vec<String>,
    gate: Option<&DispatchGate>,
) -> Result<Vec<ShellPathStatus>, String> {
    if requested_paths.len() > MAX_STATUS_PATHS {
        return Err(format!(
            "Path inspection accepts at most {MAX_STATUS_PATHS} paths per request."
        ));
    }
    requested_paths
        .into_iter()
        .map(|path| {
            if let Some(gate) = gate {
                gate.check_pending()?;
            }
            let normalized = normalize_shell_path(path, "Path")?;
            let resolved = resolve_shell_alias(paths, normalized)?;
            let metadata = std::fs::metadata(&resolved).ok();
            Ok(ShellPathStatus {
                path: resolved.to_string_lossy().to_string(),
                exists: metadata.is_some(),
                is_dir: metadata.is_some_and(|value| value.is_dir()),
            })
        })
        .collect()
}

pub(super) async fn statuses(
    paths: AppPaths,
    requested_paths: Vec<String>,
) -> Result<Vec<ShellPathStatus>, String> {
    shell_work(worker_budget(), SHELL_DEADLINE, move |gate| {
        inspect_paths(Some(&paths), requested_paths, Some(gate))
    })
    .await
}

#[cfg(not(feature = "surreal_desktop_build"))]
pub(super) async fn subscription_folder(
    paths: AppPaths,
    id: String,
    kind: SubscriptionKind,
) -> Result<String, String> {
    shell_work(worker_budget(), SHELL_DEADLINE, move |gate| {
        let directory = match kind {
            SubscriptionKind::Youtube => {
                let subscription =
                    voxvulgi_engine::subscriptions::get_youtube_subscription_by_id(&paths, &id)
                        .map_err(|error| error.to_string())?
                        .ok_or_else(|| format!("subscription not found: {id}"))?;
                voxvulgi_engine::subscriptions::youtube_subscription_output_dir(
                    &paths,
                    &subscription,
                )
                .map_err(|error| error.to_string())?
            }
            SubscriptionKind::Instagram => {
                let subscription =
                    voxvulgi_engine::instagram_subscriptions::list_instagram_subscriptions(&paths)
                        .map_err(|error| error.to_string())?
                        .into_iter()
                        .find(|subscription| subscription.id == id)
                        .ok_or_else(|| format!("instagram subscription not found: {id}"))?;
                voxvulgi_engine::instagram_subscriptions::instagram_subscription_output_dir(
                    &paths,
                    &subscription,
                )
                .map_err(|error| error.to_string())?
            }
        };
        gate.check_pending()?;
        Ok(directory.to_string_lossy().to_string())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget() -> Arc<WorkerBudget> {
        Arc::new(WorkerBudget {
            active: AtomicUsize::new(0),
            maximum: 1,
        })
    }

    #[test]
    fn shell_admission_is_bounded_until_actual_work_finishes() {
        let budget = budget();
        let permit = budget.admit().unwrap();
        assert!(budget.admit().is_err());
        drop(permit);
        assert!(budget.admit().is_ok());
    }

    #[test]
    fn expired_request_cannot_dispatch_later() {
        let gate = DispatchGate {
            deadline: Instant::now() + Duration::from_secs(1),
            phase: AtomicU8::new(PENDING),
        };
        assert!(gate.timeout_message().contains("nothing was opened"));
        assert!(gate.begin_dispatch().is_err());
        let expired = DispatchGate {
            deadline: Instant::now(),
            phase: AtomicU8::new(PENDING),
        };
        assert!(expired.begin_dispatch().is_err());
    }

    #[test]
    fn timeout_after_dispatch_reports_unknown_outcome() {
        let gate = DispatchGate {
            deadline: Instant::now() + Duration::from_secs(1),
            phase: AtomicU8::new(PENDING),
        };
        gate.begin_dispatch().unwrap();
        assert!(gate.timeout_message().contains("outcome is unknown"));
    }

    #[test]
    fn missing_file_fails_without_system_dispatch() {
        let directory = tempfile::tempdir().unwrap();
        let gate = DispatchGate {
            deadline: Instant::now() + Duration::from_secs(1),
            phase: AtomicU8::new(PENDING),
        };
        let result = dispatch(
            None,
            directory.path().join("absent.mkv").to_string_lossy().into(),
            ShellAction::Open,
            &gate,
        );
        assert!(result.unwrap_err().contains("Cannot access path"));
        assert_eq!(gate.phase.load(Ordering::Acquire), PENDING);
    }

    #[test]
    fn slow_lookup_times_out_without_delayed_dispatch_and_keeps_admission() {
        tauri::async_runtime::block_on(async {
            let budget = budget();
            let (release, wait) = std::sync::mpsc::channel();
            let (done, completed) = std::sync::mpsc::channel();
            let result = shell_work(
                Arc::clone(&budget),
                Duration::from_millis(100),
                move |gate| {
                    wait.recv().unwrap();
                    let dispatched = gate.begin_dispatch();
                    done.send(dispatched.is_ok()).unwrap();
                    dispatched
                },
            )
            .await;
            assert!(result.unwrap_err().contains("nothing was opened"));
            assert!(budget.admit().is_err());
            release.send(()).unwrap();
            assert!(!completed.recv_timeout(Duration::from_secs(1)).unwrap());
        });
    }

    #[test]
    fn slow_dispatched_operation_keeps_its_slot_and_reports_unknown() {
        tauri::async_runtime::block_on(async {
            let budget = budget();
            let (release, wait) = std::sync::mpsc::channel();
            let (done, completed) = std::sync::mpsc::channel();
            let result = shell_work(
                Arc::clone(&budget),
                Duration::from_millis(100),
                move |gate| {
                    gate.begin_dispatch()?;
                    wait.recv().unwrap();
                    done.send(()).unwrap();
                    Ok(())
                },
            )
            .await;
            assert!(result.unwrap_err().contains("outcome is unknown"));
            assert!(budget.admit().is_err());
            release.send(()).unwrap();
            completed.recv_timeout(Duration::from_secs(1)).unwrap();
        });
    }
}
