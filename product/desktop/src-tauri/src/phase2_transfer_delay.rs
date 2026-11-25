//! One-shot diagnostic delay of an authentic IPC response in an owned installer proof only.
use super::*;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
struct Identity { root: PathBuf, job: String, attempt: u32, step: String, command: String }
struct Arm { identity: Identity, generation: String, actor: String, operation: String, until: Instant, hold: Duration, state: &'static str, claimed: u32, released: u32, claimed_at_ms: Option<i64>, finished_at_ms: Option<i64> }
static ARM: Mutex<Option<Arm>> = Mutex::new(None);

pub(super) fn close(paths: &AppPaths) {if let Ok(mut slot)=ARM.lock() {if let Some(arm)=slot.as_mut() {if arm.identity.root==paths.base_dir && matches!(arm.state,"armed"|"claimed") {arm.state="invalidated";arm.finished_at_ms=Some(now_epoch_ms_i64());}}}}
