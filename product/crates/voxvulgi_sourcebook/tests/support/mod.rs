//! WP-0361 MT-03 test support: the pinned-server store (`store.rs`) and a `BulkHost` whose save
//! sequence plans, commits and checks the outcome (a stale plan is planned again at most 3 times).
#![allow(dead_code)]

#[path = "store.rs"]
mod store;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use serde_json::{json, Value};
use voxvulgi_annotations::{commit_outcome, CommitOutcome, ItemIdentity, PlanOutcome};
use voxvulgi_kernel::{CancelFlag, ErrorCode, SbError, StorePort};
use voxvulgi_sourcebook::bulk::{BulkHost, SavedChunk, ViewIds};

pub use store::Store;

/// The host side of a run: plan, commit, check (a stale plan is planned again at most 3 times).
pub struct Host<'a> {
    pub store: &'a Store,
    pub view: Mutex<Vec<String>>,
    pub saves: Mutex<Vec<Vec<&'static str>>>,
    pub cancel_after: Mutex<Option<(usize, CancelFlag)>>,
    counter: AtomicUsize,
}

impl<'a> Host<'a> {
    pub fn new(store: &'a Store) -> Host<'a> {
        Host { store, view: Mutex::default(), saves: Mutex::default(), cancel_after: Mutex::default(), counter: AtomicUsize::new(1) }
    }
    pub fn lines(&self) -> usize {
        self.saves.lock().unwrap().iter().map(Vec::len).sum()
    }
}

impl BulkHost for Host<'_> {
    fn save(&self, _command: &'static str, _items: usize, _cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SavedChunk, SbError> {
        for _ in 0..4 {
            let PlanOutcome::Planned(plan) = plan()? else { return Ok(SavedChunk::default()) };
            let results = self.store.commit(plan.commit_sql, plan.params.clone()).map_err(SbError::from)?;
            if commit_outcome(&plan, &results)? == CommitOutcome::Applied {
                let mut saves = self.saves.lock().unwrap();
                saves.push(plan.entries.iter().map(|e| e.kind.as_str()).collect());
                if let Some((after, flag)) = self.cancel_after.lock().unwrap().as_ref() {
                    if saves.len() >= *after {
                        flag.cancel();
                    }
                }
                return Ok(SavedChunk { applied: true, seqs: (1..=plan.entries.len() as u64).collect() });
            }
        }
        Err(SbError::new(ErrorCode::StoreConflict, "Other changes kept reaching these items; try again."))
    }

    fn identities(&self, ids: &[String]) -> Result<Vec<ItemIdentity>, SbError> {
        let sql = concat!("SELECT VALUE [vv_id, created_at_ms, media_path] FROM ", voxvulgi_sourcebook::lib_records!("$ids", "$i"), " WHERE vv_id != NONE;");
        let rows: Vec<(String, i64, Option<String>)> = serde_json::from_value(self.store.sql(sql, json!({"ids": ids})).remove(0)).unwrap();
        Ok(rows.into_iter().map(|(item_id, created_at_ms, media_path)| ItemIdentity { item_id, media_path, service: None, media_id: None, hash: None, created_at_ms }).collect())
    }

    fn view_ids(&self, _view: &Value, _cap: usize, _cancel: &CancelFlag) -> Result<ViewIds, SbError> {
        let ids = self.view.lock().unwrap().clone();
        Ok(ViewIds { over_cap: ids.len() > voxvulgi_sourcebook::bulk::MAX_VIEW_ITEMS, ids })
    }

    fn new_ids(&self, n: usize) -> Vec<String> {
        (0..n).map(|_| format!("{:08x}-0000-4000-8000-000000000000", self.counter.fetch_add(1, Ordering::SeqCst))).collect()
    }
}

/// A UUID-v4-shaped id: `id(7)` = `00000000-0000-4000-8000-000000000007`.
pub fn id(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}
