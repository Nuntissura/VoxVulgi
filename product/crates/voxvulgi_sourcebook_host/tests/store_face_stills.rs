//! WP-0391 durable still commits and their production store fences.

mod store_harness;

use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{json, Value};
use store_harness::{op, Rig};
use voxvulgi_kernel::{CancelFlag, ErrorCode, StoreError, StorePort};
use voxvulgi_sourcebook_host::{face_review, face_stills::*};

struct LostAck<'a> {
    port: &'a dyn StorePort,
    replied: AtomicBool,
    refuse_write: bool,
}

impl<'a> LostAck<'a> {
    fn new(port: &'a dyn StorePort) -> Self {
        Self { port, replied: AtomicBool::new(false), refuse_write: false }
    }
}

impl StorePort for LostAck<'_> {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        self.port.read(sql, params)
    }

    fn commit(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        if self.refuse_write {
            return Err(StoreError::Refused(std::io::Error::from_raw_os_error(112).to_string()));
        }
        let response = self.port.commit(sql, params)?;
        if self.replied.swap(true, Ordering::SeqCst) {
            Ok(response)
        } else {
            Err(StoreError::Slow("test dropped one acknowledged transaction".into()))
        }
    }

    fn define(&self, statements: &[&str]) -> Result<(), StoreError> {
        self.port.define(statements)
    }

    fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
        self.port.with_engine_write_lock(work)
    }
}

fn request(workspace: &str, actor_verified: bool) -> RunRequest {
    let run_id = op();
    RunRequest {
        workspace: workspace.into(), job_id: format!("sourcebook-still-{run_id}"), run_id,
        actor: "operator".into(), actor_verified,
        profile: Profile {
            model_generation: "a".repeat(64), gallery_revision: 0,
            policy_revision: "test_policy".into(), index_watermark: "0".into(),
        },
        selection_stamp: json!({"scope": "all", "fixture": true}).to_string(),
    }
}

fn claim(rig: &Rig, request: &RunRequest, nonce: char, attempt: i64) -> JobFence {
    let claim_nonce = nonce.to_string().repeat(32);
    rig.write("
        UPSERT type::record('job', $job) SET vv_id = $job, status = 'running', type = $kind,
            params_json = $binding, attempt_no = $attempt, trial_claim_nonce = $nonce;
        UPSERT type::record('trial_worker_ticket', $job) SET job_id = $job, attempt_no = $attempt;
        UPSERT meta:surreal_desktop_dispatch_allowed SET value = '1';
        UPSERT meta:trial_worker_paused SET value = '0';
        UPSERT meta:jobs_queue_paused SET value = '0';
    ", json!({
        "job": request.job_id, "kind": JOB_KIND, "binding": json!({"run_id": request.run_id}).to_string(),
        "nonce": claim_nonce, "attempt": attempt,
    }));
    JobFence { attempt_no: attempt, claim_nonce }
}

fn fixture(rig: &Rig, id: &str, stamp: &SourceStamp) {
    // The test uses an actual Sourcebook registration, and the engine's two accepted key forms.
    rig.write("
        UPSERT type::record('sb_item', <string>$item) SET item_id = <string>$item,
            hash = $hash, rev = $revision, removed = false;
        UPSERT type::record('library_item', $item) SET vv_id = <string>$item, file_status = 'available';
        UPSERT type::record('sb_fetched', $fetch) SET fetch_id = $fetch, scrape_id = $hash,
            item_id = $item, state = 'registered', how = 'stored';
    ", json!({"item": id, "fetch": format!("fetch-{id}"), "hash": stamp.content, "revision": stamp.revision}));
}

fn projection(run: &RunRequest, item: &str, stamp: &SourceStamp) -> face_review::Analysis {
    face_review::Analysis {
        source: face_review::Source { workspace: run.workspace.clone(), asset: item.into(), content: stamp.content.clone() },
        scope_revision: stamp.revision, model_generation: run.profile.model_generation.clone(),
        gallery_revision: run.profile.gallery_revision, policy_revision: run.profile.policy_revision.clone(),
        index_watermark: run.profile.index_watermark.clone(), coverage_complete: true,
        held_face_ids: Vec::new(), faces: Vec::new(),
    }
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0391_stills_atomically_resume_settle_and_reconcile_lost_acknowledgements() {
    let rig = Rig::memory("wp0391_still_store");
    let (host, _) = rig.host();
    let port = rig.port();
    let workspace = face_review::workspace(port).unwrap();
    let run = request(&workspace, true);
    let unverified_actor = request(&workspace, false);
    let initial = create(port, &run).unwrap();
    assert_eq!(create(port, &run).unwrap(), initial);
    create(port, &unverified_actor).unwrap();
    assert_eq!(latest_run(port, &workspace, "operator", true).unwrap().unwrap().request, run);
    assert_eq!(latest_run(port, &workspace, "operator", false).unwrap().unwrap().request, unverified_actor);

    let first = op();
    let changed = "changed";
    let reuse = "reused";
    let unavailable = "unavailable";
    let stamp = SourceStamp { content: "b".repeat(64), revision: 1 };
    let old_stamp = SourceStamp { content: "d".repeat(64), revision: 1 };
    let reused_stamp = SourceStamp { content: "e".repeat(64), revision: 1 };
    fixture(&rig, &first, &stamp);
    fixture(&rig, changed, &old_stamp);
    fixture(&rig, reuse, &reused_stamp);
    let analysis = projection(&run, &first, &stamp);
    assert_eq!(face_review::source_row(port, &first).unwrap().source, analysis.source);
    let mut existing = projection(&run, reuse, &reused_stamp);
    let region = face_review::FaceRegion::new([0.1, 0.1, 0.3, 0.3]).unwrap();
    let face = face_review::Fact::Face { face: face_review::Face {
        face_id: "manual-face".into(), source: existing.source.clone(), region, manual: true,
    } };
    host.save_face_review(&face_review::ReviewRequest::Apply {
        workspace: workspace.clone(),
        changes: vec![face_review::Change { expected_rev: 0, active: true, fact: face.clone() }],
    }, &op(), "operator", true, &CancelFlag::new()).unwrap();
    existing.faces.push(face_review::Observation {
        observation_id: "observation-a".into(), face_id: Some("manual-face".into()), region,
        quality: None, proposal: None, trust_evidence: None,
    });
    let prior = face_review::save_analysis(port, &existing, 0).unwrap();
    let old_source = projection(&run, changed, &old_stamp);
    face_review::save_analysis(port, &old_source, 0).unwrap();
    let first_claim = claim(&rig, &run, '1', 1);
    let a = ManifestEntry { item_id: first.clone(), source: Some(stamp.clone()), initial: InitialDisposition::Ready };
    let initial_page = PageRequest {
        workspace: workspace.clone(), run_id: run.run_id.clone(), expected_revision: 0,
        after: None, next: Some("first-page".into()), entries: vec![a.clone()], complete: false,
        fence: first_claim.clone(),
    };
    let open_page = append_page(&LostAck::new(port), &initial_page).unwrap();
    assert_eq!(append_page(port, &initial_page).unwrap(), open_page);
    let final_page = PageRequest {
        expected_revision: open_page.revision, after: open_page.manifest_cursor,
        next: None, entries: vec![a], complete: true, ..initial_page
    };
    assert!(append_page(port, &final_page).is_err());
    assert_eq!(read_run(port, &workspace, &run.run_id).unwrap().unwrap().manifest_len, 1);
    let manifest = append_page(port, &PageRequest {
        entries: vec![
            ManifestEntry { item_id: changed.into(), source: Some(old_stamp.clone()), initial: InitialDisposition::Ready },
            ManifestEntry { item_id: reuse.into(), source: Some(reused_stamp.clone()), initial: InitialDisposition::Ready },
            ManifestEntry { item_id: unavailable.into(), source: None, initial: InitialDisposition::Unavailable },
        ], ..final_page
    }).unwrap();
    assert!(manifest.manifest_complete);

    let pause = ControlRequest { workspace: workspace.clone(), run_id: run.run_id.clone(),
        expected_revision: manifest.revision, actor: run.actor.clone(), actor_verified: true,
        operation_id: op(), action: Control::Pause };
    let paused = control(&LostAck::new(port), &pause).unwrap();
    assert_eq!(paused.phase, Phase::Paused);
    let resume = ControlRequest { action: Control::Resume, expected_revision: paused.revision,
        operation_id: op(), ..pause.clone() };
    let resumed = control(port, &resume).unwrap();
    assert_eq!(control(port, &pause).unwrap(), resumed);
    assert_eq!(control(port, &ControlRequest { action: Control::Cancel, ..pause }).unwrap_err().code, ErrorCode::OperationReused);

    let mut settle_request = SettleRequest {
        workspace: workspace.clone(), run_id: run.run_id.clone(), expected_revision: resumed.revision,
        position: 0, item_id: first.clone(), observed_source: Some(stamp.clone()),
        outcome: Outcome::Analyzed { analysis: analysis.clone(), expected_rev: 0 }, fence: first_claim,
    };
    let second_claim = claim(&rig, &run, '2', 2);
    assert_eq!(settle(port, &settle_request).unwrap_err().code, ErrorCode::RevConflict);
    assert!(face_review::read_analysis(port, &analysis.source).unwrap().is_none());
    settle_request.fence = second_claim;
    rig.write("UPSERT meta:jobs_queue_paused SET value = '1';", json!({}));
    assert_eq!(settle(port, &settle_request).unwrap_err().code, ErrorCode::RevConflict);
    rig.write("UPSERT meta:jobs_queue_paused SET value = '0';", json!({}));
    let first_receipt = settle(&LostAck::new(port), &settle_request).unwrap();
    assert_eq!(settle(port, &settle_request).unwrap(), first_receipt);
    assert_eq!(first_receipt.disposition, Disposition::Analyzed { analysis_revision: 1, coverage_complete: true });
    assert_eq!(face_review::read_analysis(port, &analysis.source).unwrap().unwrap().rev, 1);

    let replacement = SourceStamp { content: "c".repeat(64), revision: 2 };
    fixture(&rig, changed, &replacement);
    let changed_request = SettleRequest {
        expected_revision: first_receipt.run_revision, position: 1, item_id: changed.into(),
        outcome: Outcome::Analyzed { analysis: old_source.clone(), expected_rev: 1 },
        observed_source: Some(old_stamp), ..settle_request
    };
    assert!(settle(port, &changed_request).is_err());
    assert_eq!(face_review::read_analysis(port, &old_source.source).unwrap().unwrap().rev, 1);
    let changed_request = SettleRequest {
        outcome: Outcome::Changed { observed_content: Some(replacement.content.clone()) },
        observed_source: Some(replacement), ..changed_request
    };
    let change_receipt = settle(port, &changed_request).unwrap();
    let reuse_request = SettleRequest {
        expected_revision: change_receipt.run_revision, position: 2, item_id: reuse.into(),
        outcome: Outcome::Reused { analysis_revision: prior.rev }, observed_source: Some(reused_stamp), ..changed_request
    };
    let reuse_receipt = settle(port, &reuse_request).unwrap();
    assert_eq!(face_review::read_analysis(port, &prior.analysis.source).unwrap().unwrap().rev, 1);
    let preserved = face_review::face_facts(port, &existing.source, "manual-face").unwrap();
    assert!(preserved.iter().any(|row| row.fact == face && row.rev == 1 && row.active));
    let unavailable_receipt = settle(port, &SettleRequest {
        expected_revision: reuse_receipt.run_revision, position: 3, item_id: unavailable.into(),
        outcome: Outcome::Unavailable, observed_source: None, ..reuse_request
    }).unwrap();
    let completed = read_run(port, &workspace, &run.run_id).unwrap().unwrap();
    assert_eq!(completed.phase, Phase::Complete);
    assert_eq!(completed.revision, unavailable_receipt.run_revision);
    assert_eq!(completed.counts, Counts { analyzed: 1, reused: 1, changed: 1, unavailable: 1, ..Default::default() });
    let rows = list_items(port, &workspace, &run.run_id, 0, MAX_PAGE_ROWS).unwrap();
    assert_eq!(rows.into_iter().map(|row| row.receipt.unwrap()).collect::<Vec<_>>(),
        [first_receipt, change_receipt, reuse_receipt, unavailable_receipt]);

    claim(&rig, &unverified_actor, '3', 1);
    let revision = read_run(port, &workspace, &unverified_actor.run_id).unwrap().unwrap().revision;
    let retry = ControlRequest { workspace, run_id: unverified_actor.run_id.clone(),
        expected_revision: revision, actor: unverified_actor.actor.clone(), actor_verified: false,
        operation_id: op(), action: Control::Resume };
    assert_eq!(control(port, &retry).unwrap_err().code, ErrorCode::RevConflict);
    rig.write("UPDATE type::record('job', $job) SET status = 'failed';", json!({"job": unverified_actor.job_id}));
    let accepted_retry = control(port, &retry).unwrap();
    assert_eq!(accepted_retry.phase, Phase::Running);
    assert_eq!(control(port, &retry).unwrap(), accepted_retry);
    let cancel = ControlRequest { action: Control::Cancel, expected_revision: accepted_retry.revision,
        operation_id: op(), ..retry };
    assert_eq!(control(port, &cancel).unwrap().phase, Phase::Cancelled);
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0391_cancel_after_first_receipt_fences_remaining_items() {
    let rig = Rig::memory("wp0391_partial_cancel");
    let _host = rig.host();
    let port = rig.port();
    let workspace = face_review::workspace(port).unwrap();
    let run = request(&workspace, true);
    create(port, &run).unwrap();
    let fence = claim(&rig, &run, '1', 1);
    let manifest = append_page(port, &PageRequest {
        workspace: workspace.clone(), run_id: run.run_id.clone(), expected_revision: 0,
        after: None, next: None, complete: true, fence: fence.clone(),
        entries: ["a", "b"].into_iter().map(|item| ManifestEntry {
            item_id: item.into(), source: None, initial: InitialDisposition::Unavailable,
        }).collect(),
    }).unwrap();
    let first = SettleRequest {
        workspace: workspace.clone(), run_id: run.run_id.clone(), expected_revision: manifest.revision,
        position: 0, item_id: "a".into(), observed_source: None, outcome: Outcome::Unavailable, fence,
    };
    let receipt = settle(port, &first).unwrap();
    let cancel = ControlRequest {
        workspace: workspace.clone(), run_id: run.run_id.clone(), expected_revision: receipt.run_revision,
        actor: run.actor.clone(), actor_verified: true, operation_id: op(), action: Control::Cancel,
    };
    let stopped = control(&LostAck::new(port), &cancel).unwrap();
    assert_eq!(control(port, &cancel).unwrap(), stopped);
    assert_eq!((stopped.phase, stopped.next_position, stopped.counts.unavailable), (Phase::Cancelled, 1, 1));
    assert_eq!(settle(port, &first).unwrap(), receipt);
    for revision in [receipt.run_revision, stopped.revision] {
        let late = SettleRequest {
            position: 1, item_id: "b".into(), expected_revision: revision, ..first.clone()
        };
        assert!(settle(port, &late).is_err());
    }
    let rows = list_items(port, &workspace, &run.run_id, 0, 2).unwrap();
    assert_eq!(rows[0].receipt.as_ref(), Some(&receipt));
    assert!(rows[1].receipt.is_none());
    assert_eq!(read_run(port, &workspace, &run.run_id).unwrap().unwrap(), stopped);
}

#[test]
#[ignore = "restarts the pinned server on a disposable disk store"]
fn wp0391_reopen_after_manifest_and_item_commits() {
    let root = store_harness::test_dir("wp0391_disk_recovery");
    let reopen = || {
        let server = store_harness::start_server(&root, "surrealkv:still_store");
        let rig = Rig::connect(server, root.clone());
        let _host = rig.host();
        rig
    };
    let rig = reopen();
    let port = rig.port();
    let workspace = face_review::workspace(port).unwrap();
    let run = request(&workspace, true);
    create(port, &run).unwrap();
    let member = |id: &str| ManifestEntry {
        item_id: id.into(), source: None, initial: InitialDisposition::Unavailable,
    };
    let page = PageRequest {
        workspace: workspace.clone(), run_id: run.run_id.clone(), expected_revision: 0,
        after: None, next: Some("cursor-a".into()), entries: vec![member("a")],
        complete: false, fence: claim(&rig, &run, '1', 1),
    };
    let first = append_page(port, &page).unwrap();
    drop(rig);

    let rig = reopen();
    let port = rig.port();
    assert_eq!(read_run(port, &workspace, &run.run_id).unwrap().unwrap(), first);
    assert_eq!(append_page(port, &page).unwrap(), first);
    let sealed = append_page(port, &PageRequest {
        expected_revision: first.revision, after: first.manifest_cursor, next: None,
        entries: vec![member("b")], complete: true, fence: claim(&rig, &run, '2', 2), ..page
    }).unwrap();
    let mut settle_a = SettleRequest {
        workspace: workspace.clone(), run_id: run.run_id.clone(), expected_revision: sealed.revision,
        position: 0, item_id: "a".into(), observed_source: None, outcome: Outcome::Unavailable,
        fence: claim(&rig, &run, '3', 3),
    };
    let refused = LostAck { refuse_write: true, ..LostAck::new(port) };
    assert_eq!(settle(&refused, &settle_a).unwrap_err().code, ErrorCode::StoreRefused);
    assert_eq!(read_run(port, &workspace, &run.run_id).unwrap().unwrap(), sealed);
    assert!(next_item(port, &workspace, &run.run_id).unwrap().unwrap().receipt.is_none());
    let receipt_a = settle(&LostAck::new(port), &settle_a).unwrap();
    drop(rig);

    let rig = reopen();
    let port = rig.port();
    assert_eq!(settle(port, &settle_a).unwrap(), receipt_a);
    let next = next_item(port, &workspace, &run.run_id).unwrap().unwrap();
    assert_eq!((next.position, next.entry), (1, member("b")));
    settle_a.fence = claim(&rig, &run, '4', 4);
    let receipt_b = settle(port, &SettleRequest {
        position: 1, item_id: "b".into(), expected_revision: receipt_a.run_revision, ..settle_a
    }).unwrap();
    let done = read_run(port, &workspace, &run.run_id).unwrap().unwrap();
    assert_eq!((done.phase, done.next_position, done.counts.unavailable), (Phase::Complete, 2, 2));
    let actual = list_items(port, &workspace, &run.run_id, 0, 2).unwrap();
    assert_eq!(actual[0].receipt.as_ref(), Some(&receipt_a));
    assert_eq!(actual[1].receipt.as_ref(), Some(&receipt_b));
}
