//! WP-0390 per-face review persistence on the governed Sourcebook store boundary.

mod store_harness;

use std::time::Duration;

use serde_json::json;
use store_harness::{insert, op, picture, sha256_hex, Rig};
use voxvulgi_kernel::{EntryKind, ErrorCode};
use voxvulgi_sourcebook_host::{face_review::*, CancelFlag};

fn upsert(fact: Fact, expected_rev: u64) -> Change {
    Change { expected_rev, active: true, fact }
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0390_facial_review_survives_reanalysis_replay_and_selective_undo() {
    let rig = Rig::memory("wp0390_face_review");
    let (host, _) = rig.host();
    let media = b"disposable host persistence fixture";
    let hash = sha256_hex(media);
    let (path, media_row) = picture(&rig, "fixture_image", 1, media);
    insert(&rig, "library_item", &[media_row]);
    rig.write(
        "UPSERT sb_item:fixture_image SET item_id='fixture_image', hash=$hash, rev=1, removed=false;
         UPSERT sb_fetched:fixture SET fetch_id='fixture', scrape_id=$hash, item_id='fixture_image',
            state='registered', how='stored', rev=1, store_path='fixture/original.jpg';",
        json!({"hash":hash}),
    );
    let snapshot = || {
        rig.sql(
            "SELECT * FROM library_item; SELECT * FROM sb_fetched; SELECT * FROM sb_item;
         SELECT * FROM sb_book_item; SELECT * FROM sb_picture_review; SELECT * FROM sb_home;",
            json!({}),
        )
    };
    let original = snapshot();
    let source_row = source_row(rig.port(), "fixture_image").unwrap();
    let source = source_row.source.clone();
    let workspace = &source.workspace;
    let face = Fact::Face {
        face: Face {
            face_id: "fixture_face".into(),
            source: source.clone(),
            region: FaceRegion::new([0.1, 0.1, 0.3, 0.3]).unwrap(),
            manual: true,
        },
    };
    let person = Fact::Person { person_id: "person_a".into(), name: "2026-12-28".into(), subject_id: None };
    let look = Fact::Look { look_id: "look_a".into(), person_id: "person_a".into(), name: "Look A".into() };
    let placement = Fact::Placement {
        face_id: "fixture_face".into(),
        person_id: "person_a".into(),
        look_id: Some("look_a".into()),
        origin: AssignmentOrigin::Individual,
    };
    let disposition = Fact::Disposition { face_id: "fixture_face".into(), disposition: Disposition::NotSure };
    let define = ReviewRequest::Apply {
        workspace: workspace.clone(),
        changes: vec![upsert(face.clone(), 0), upsert(person, 0), upsert(look, 0)],
    };
    let cancel = CancelFlag::new();
    let apply = |req: &ReviewRequest, id: &str| host.save_face_review(req, id, "operator", true, &cancel);
    apply(&define, &op()).unwrap();
    assert_eq!(gallery_revision(rig.port(), workspace).unwrap(), 1);
    let analysis = Analysis {
        source: source.clone(),
        scope_revision: source_row.item_revision,
        gallery_revision: 1,
        policy_revision: "proof_policy".into(),
        index_watermark: "complete".into(),
        model_generation: "d".repeat(64),
        coverage_complete: true,
        held_face_ids: Vec::new(),
        faces: vec![Observation {
            observation_id: "observation_a".into(),
            face_id: Some("fixture_face".into()),
            region: FaceRegion::new([0.11, 0.11, 0.3, 0.3]).unwrap(),
            quality: Some(0.9),
            proposal: None,
            trust_evidence: None,
        }],
    };
    let projection = save_analysis(rig.port(), &analysis, 0).unwrap();
    let id = op();
    let assignment = ReviewRequest::ApplyChecked {
        workspace: workspace.clone(),
        changes: vec![upsert(placement.clone(), 0), upsert(disposition.clone(), 0)],
        fence: ReviewFence {
            source_row: Some(source_row.clone()),
            analysis_revision: Some(projection.rev),
            gallery_revision: Some(1),
            preview_id: "a".repeat(64),
        },
    };
    let receipt = apply(&assignment, &id).unwrap();
    assert_eq!(receipt.preview_id.as_deref(), Some("a".repeat(64).as_str()));
    assert_eq!(apply(&assignment, &id).unwrap(), receipt);
    assert_eq!(apply(&define, &id).unwrap_err().code, ErrorCode::OperationReused);
    let amended_disposition = ReviewRequest::Apply {
        workspace: workspace.clone(),
        changes: vec![Change { expected_rev: 1, active: false, fact: disposition.clone() }],
    };
    apply(&amended_disposition, &op()).unwrap();

    let mut held = analysis.clone();
    held.coverage_complete = false;
    held.faces.clear();
    held.held_face_ids.push("fixture_face".into());
    assert_eq!(save_analysis(rig.port(), &held, projection.rev).unwrap().rev, 2);
    let stale = ReviewRequest::ApplyChecked {
        workspace: workspace.clone(),
        changes: vec![upsert(face.clone(), 1)],
        fence: ReviewFence {
            source_row: Some(source_row.clone()),
            analysis_revision: Some(projection.rev),
            gallery_revision: Some(1),
            preview_id: "b".repeat(64),
        },
    };
    assert_eq!(apply(&stale, &op()).unwrap_err().code, ErrorCode::RevConflict);
    let facts = face_facts(rig.port(), &source, "fixture_face").unwrap();
    assert!(facts.iter().any(|r| r.fact == placement && r.rev == 1 && r.active));
    assert!(facts.iter().any(|r| r.fact == face && r.rev == 1 && r.active));
    assert_eq!(
        undo_preview(rig.port(), workspace, &id, &[disposition.key()]).unwrap_err().code,
        ErrorCode::RevConflict
    );
    assert_eq!(undo_preview(rig.port(), workspace, &id, &[placement.key()]).unwrap().len(), 1);
    let undo = ReviewRequest::Undo {
        workspace: workspace.clone(),
        prior_operation_id: id.clone(),
        facts: vec![placement.key()],
    };
    let undo_receipt = apply(&undo, &op()).unwrap();
    assert_eq!(undo_receipt.undo_of.as_deref(), Some(id.as_str()));
    assert_eq!(undo_preview(rig.port(), workspace, &id, &[placement.key()]).unwrap_err().code, ErrorCode::RevConflict);

    let journal = host.journal().unwrap();
    assert!(journal.lines_after(0, u64::MAX).unwrap().iter().any(|line| line.kind == EntryKind::FaceReview));
    host.shutdown(Duration::from_secs(2));
    let (reopened, report) = rig.host();
    assert!(report.saves_enabled, "{report:?}");
    assert_eq!(reopened.save_face_review(&assignment, &id, "operator", true, &cancel).unwrap(), receipt);
    assert_eq!(read_analysis(rig.port(), &source).unwrap().unwrap().analysis, held);
    assert_eq!(asset_receipts(rig.port(), workspace, &source.asset, "operator", 10).unwrap().len(), 4);
    assert_eq!(snapshot(), original);
    assert_eq!(std::fs::read(path).unwrap(), media);
    reopened.shutdown(Duration::from_secs(2));
}
