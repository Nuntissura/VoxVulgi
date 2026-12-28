mod fetch_fixture;
use fetch_fixture::store_harness::{call, count, op, Rig};
use fetch_fixture::*;
use serde_json::{json, Value};
use voxvulgi_adopt::filing::{move_item, move_readback, owned, preview_move, preview_undo, recover, FilingPreview, MoveReadback, MoveState};
use voxvulgi_kernel::{StoreError, StorePort};
use voxvulgi_sourcebook_host::{CancelFlag, CommandRequest, ProfileKind, Surface};

struct AfterRename<'a>(&'a dyn StorePort);
impl StorePort for AfterRename<'_> {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        self.0.read(sql, params)
    }
    fn commit(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        if sql.contains("SET media_path") {
            return Err(StoreError::Conflict);
        }
        self.0.commit(sql, params)
    }
    fn define(&self, statements: &[&str]) -> Result<(), StoreError> {
        self.0.define(statements)
    }
    fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
        self.0.with_engine_write_lock(work)
    }
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0378_move_recover_correct_and_recapture() {
    let rig = Rig::memory("wp0378_filing");
    queue_open(&rig);
    let fixture = Fixture::start();
    let bytes = jpeg(17, 6500);
    for path in ["/photo.jpg", "/same.jpg"] {
        fixture.route(path, 200, "image/jpeg", bytes.clone());
    }
    let (host, _, _) = fetch_host(&rig, ProfileKind::Headless, vec![fixture.addr()], None, true);
    let subject = |name| call(&host, "sourcebook.subject.define", json!({"subject_id":null,"kind":"person",
        "names":[{"name":name,"match":true}],"begin_date":null,"expected_rev":0,"confirm_duplicate":true}), Some(&op())).unwrap()["subject_id"].clone();
    let first = subject("First");
    let other = subject("Other");
    let corrected = subject("Correct");
    let get = |path: &str, person: &Value| {
        let run = host.dispatch(CommandRequest {
            command: "sourcebook.pictures.get".into(),
            input: json!({"subject_id": person, "items":[{"picture_link":fixture.url(path),"page_link":fixture.url("/album")}]}),
            operation_id: Some(op()), actor: "codex:agent1".into(), actor_verified: true, surface: Surface::Bridge, cancel: CancelFlag::new(),
        }).unwrap();
        let job = rig.sql("SELECT VALUE job_id FROM type::record('sb_picture_run', $run_id);", run)[0][0].clone();
        let done = run_job(&rig, &fixture, job.as_str().unwrap(), false);
        assert_eq!(done["status"], "succeeded", "{done}");
    };
    get("/photo.jpg", &first);
    let root = data_root(&rig);
    let hash = sha(&bytes);
    let original = store_file(&rig, &hash, "jpg");
    let port = rig.port();
    let item = owned(port).unwrap().pop().unwrap();
    let id = item["item_id"].as_str().unwrap();
    let book = |s: &Value| row(&rig, "sb_book_item", &format!("{}.{id}", s.as_str().unwrap()));
    let bucket = "b".repeat(32);
    let target = root.join(&bucket).join(format!("{hash}.jpg"));
    let mut request = json!({"operation_id":op(),"actor":"operator","item_id":id,"revision":0,"bucket_id":null,"subject_id":other});
    assert_eq!(move_item(port, &root, &request).unwrap()["revision"], 1);
    assert!(original.is_file());
    let saved = book(&first);
    let unchanged = json!({"operation_id":op(),"actor":"operator","item_id":id,"revision":1,"bucket_id":null,"subject_id":first});
    assert_eq!(move_item(port, &root, &unchanged).unwrap()["revision"], 2);
    assert_eq!(book(&first), saved);
    request = json!({"operation_id":op(),"actor":"operator","item_id":id,"revision":2,"bucket_id":bucket,
        "subject_id":corrected,"old_subject_id":first});
    let interrupted = move_item(&AfterRename(port), &root, &request).unwrap_err();
    assert_eq!(interrupted.code, voxvulgi_kernel::ErrorCode::StoreConflict, "{interrupted:?}");
    assert!(!original.exists());
    assert_eq!(std::fs::read(&target).unwrap(), bytes);
    assert_eq!(owned(port).unwrap()[0]["revision"], 2);
    recover(port, &root).unwrap();
    let answer = move_item(port, &root, &request).unwrap();
    assert_eq!(answer["revision"], 3);
    assert_eq!(owned(port).unwrap(), vec![answer]);
    assert_eq!(book(&first)["hidden_in_book"], true);
    assert_eq!(book(&other)["in_book"], true);
    assert_eq!(book(&corrected)["in_book"], true);
    assert_eq!(book(&corrected)["hidden_in_book"], false);
    request["bucket_id"] = Value::Null;
    assert!(move_item(port, &root, &request).is_err());
    request["operation_id"] = json!(op());
    assert!(move_item(port, &root, &request).is_err());
    get("/same.jpg", &corrected);
    assert_eq!(count(&rig, "library_item"), 1);
    assert_eq!(row(&rig, "library_item", id)["media_path"], json!(target.canonicalize().unwrap()));
    let finds = fetched_rows(&rig);
    assert_eq!(finds.len(), 2);
    for find in finds {
        assert_eq!(find["store_path"], format!("{bucket}/{hash}.jpg"));
    }
    assert!(!original.exists());
    assert_eq!(std::fs::read(&target).unwrap(), bytes);
    request["revision"] = json!(3);
    assert_eq!(move_item(port, &root, &request).unwrap()["revision"], 4);
    assert_eq!(std::fs::read(original).unwrap(), bytes);
    assert!(!target.exists());
    assert!(fetched_rows(&rig).iter().all(|f| f["store_path"] == format!("{}/{hash}.jpg", &hash[..3])));

    // Both members and their group already have this picture. Only the home changes on undo.
    let group = call(&host, "sourcebook.subject.define", json!({"subject_id":null,"kind":"group",
        "names":[{"name":"Ensemble","match":true}],"begin_date":null,"expected_rev":0,"confirm_duplicate":true}), Some(&op())).unwrap()["subject_id"].clone();
    call(&host, "sourcebook.book.set", json!({"subject_id":group,"item_ids":[id],"action":"add"}), Some(&op())).unwrap();
    let group_before = book(&group);
    let other_before = book(&other);
    assert_eq!(other_before["hidden_in_book"], false);
    assert_eq!(group_before["in_book"], true);
    let home = "a".repeat(32);
    let assign = json!({"operation_id":op(),"actor":"operator","item_id":id,"revision":4,
        "bucket_id":home,"subject_id":corrected});
    move_item(port, &root, &assign).unwrap();
    let correction = json!({"operation_id":op(),"actor":"operator","item_id":id,"revision":5,
        "bucket_id":bucket,"subject_id":other,"old_subject_id":corrected});
    assert!(move_item(&AfterRename(port), &root, &correction).is_err());
    recover(port, &root).unwrap();
    assert_eq!(move_item(port, &root, &correction).unwrap()["revision"], 6);
    assert_eq!(book(&corrected)["hidden_in_book"], true);
    assert_eq!(book(&other), other_before);
    let undo = json!({"operation_id":op(),"actor":"operator","item_id":id,"revision":6,"undo":true,
        "bucket_id":home,"subject_id":corrected,"old_subject_id":other});
    assert!(move_item(&AfterRename(port), &root, &undo).is_err());
    recover(port, &root).unwrap();
    assert_eq!(move_item(port, &root, &undo).unwrap()["revision"], 7);
    assert_eq!(owned(port).unwrap()[0]["bucket_id"], home);
    assert_eq!(book(&corrected)["hidden_in_book"], false);
    assert_eq!(book(&other), other_before);
    assert_eq!(book(&group), group_before);
    assert!(!target.exists());
    assert_eq!(std::fs::read(root.join(&home).join(format!("{hash}.jpg"))).unwrap(), bytes);

    let change = json!({"operation_id":op(),"actor":"operator","item_id":id,"revision":7,
        "bucket_id":bucket,"subject_id":first,"old_subject_id":corrected});
    move_item(port, &root, &change).unwrap();
    assert_eq!(book(&first)["hidden_in_book"], false);
    let restore = json!({"operation_id":op(),"actor":"operator","item_id":id,"revision":8,"undo":true,
        "bucket_id":home,"subject_id":corrected,"old_subject_id":first});
    move_item(port, &root, &restore).unwrap();
    assert_eq!(book(&first)["hidden_in_book"], true);
    assert_eq!(book(&other), other_before);
    assert_eq!(book(&group), group_before);
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0390_checked_filing_isolates_failed_rows_and_selectively_undoes() {
    let rig = Rig::memory("wp0390_checked_filing");
    queue_open(&rig);
    let fixture = Fixture::start();
    let bytes = [jpeg(11, 6500), jpeg(22, 6500), jpeg(33, 6500)];
    for (index, bytes) in bytes.iter().enumerate() {
        fixture.route(&format!("/image{index}.jpg"), 200, "image/jpeg", bytes.clone());
    }
    let (host, _, _) = fetch_host(&rig, ProfileKind::Headless, vec![fixture.addr()], None, true);
    let subject = |name, kind| call(&host, "sourcebook.subject.define", json!({
        "subject_id": null, "kind": kind, "names": [{"name": name, "match": true}],
        "begin_date": null, "expected_rev": 0, "confirm_duplicate": true
    }), Some(&op())).unwrap()["subject_id"].as_str().unwrap().to_owned();
    let first = subject("First", "person");
    let target = subject("Correct", "person");
    let group = subject("Ensemble", "group");
    for index in 0..bytes.len() {
        let run = host.dispatch(CommandRequest {
            command: "sourcebook.pictures.get".into(),
            input: json!({"subject_id": first, "items":[{
                "picture_link": fixture.url(&format!("/image{index}.jpg")), "page_link": fixture.url("/album")
            }]}),
            operation_id: Some(op()), actor: "codex:agent1".into(), actor_verified: true,
            surface: Surface::Bridge, cancel: CancelFlag::new(),
        }).unwrap();
        let job = rig.sql("SELECT VALUE job_id FROM type::record('sb_picture_run', $run_id);", run.clone())[0][0].clone();
        let done = run_job(&rig, &fixture, job.as_str().unwrap(), false);
        assert_eq!(done["status"], "succeeded", "{done}");
        if index == 0 {
            host.dispatch(CommandRequest {
                command: "sourcebook.pictures.review".into(),
                input: json!({"run_id": run["run_id"], "scrape_id": sha(&bytes[index]),
                    "decision": "uncertain", "expected_rev": 0, "evidence": "fixture:manual-original"}),
                operation_id: Some(op()), actor: "codex:agent1".into(), actor_verified: true,
                surface: Surface::Bridge, cancel: CancelFlag::new(),
            }).unwrap();
        }
    }

    let port = rig.port();
    let root = data_root(&rig);
    let hashes = bytes.each_ref().map(|bytes| sha(bytes));
    let images = owned(port).unwrap();
    let ids = hashes.each_ref().map(|hash| images.iter().find(|image| image["scrape_id"] == *hash)
        .unwrap()["item_id"].as_str().unwrap().to_owned());
    for id in &ids {
        call(&host, "sourcebook.book.set", json!({"subject_id": group, "item_ids": [id], "action": "add"}), Some(&op())).unwrap();
    }
    let group_before = ids.each_ref().map(|id| row(&rig, "sb_book_item", &format!("{group}.{id}")));
    let review_before = rig.sql("SELECT * FROM sb_picture_review ORDER BY id;", json!({}));
    let bucket = "b".repeat(32);
    let plans = ids.each_ref().map(|id| preview_move(port, id, Some(&bucket), Some(&target), Some(&first)).unwrap());
    let request = |plan: &FilingPreview, operation: &str, undo_of: Option<&str>| json!({
        "item_id": plan.item_id, "bucket_id": plan.to_bucket, "revision": plan.revision, "operation_id": operation,
        "actor": "operator", "actor_verified": true, "subject_id": plan.subject_id, "old_subject_id": plan.old_subject_id,
        "undo": undo_of.is_some(), "undo_of": undo_of, "checked": plan
    });
    let operations = [op(), op(), op()];
    let status = |who: usize| move_readback(port, &root, &operations[who], "operator").unwrap();
    let old = |who: usize| store_file(&rig, &hashes[who], "jpg");
    let new = |who: usize| root.join(&bucket).join(format!("{}.jpg", hashes[who]));
    assert_eq!(count(&rig, "sb_home_move"), 0);
    assert!(plans.iter().all(|plan| plan.links.len() == 2 && plan.revision == 0));
    assert!((0..3).all(|who| old(who).is_file() && !new(who).exists()));

    move_item(port, &root, &request(&plans[0], &operations[0], None)).unwrap();
    let first_receipt = status(0).unwrap();
    assert_eq!(first_receipt.state, MoveState::Committed);
    assert_eq!(first_receipt.readback, Some(MoveReadback::VerifiedAfter));
    assert_eq!(first_receipt.links.len(), 2);
    assert_eq!(std::fs::read(new(0)).unwrap(), bytes[0]);
    move_item(&AfterRename(port), &root, &request(&plans[1], &operations[1], None)).unwrap_err();
    assert_eq!(status(1).unwrap().state, MoveState::Pending);
    assert_eq!(status(1).unwrap().readback, Some(MoveReadback::VerifiedAfter));
    assert!(status(2).is_none());
    assert!(old(2).is_file());

    std::fs::write(old(1), &bytes[1]).unwrap();
    assert_eq!(status(1).unwrap().readback, Some(MoveReadback::Conflict));
    recover(port, &root).unwrap();
    assert!(old(1).is_file() && new(1).is_file());
    std::fs::rename(old(1), rig.root.join("checked_fixture_duplicate.jpg")).unwrap();
    call(&host, "sourcebook.book.set", json!({"subject_id": first, "item_ids": [&ids[1]], "action": "hide"}), Some(&op())).unwrap();
    let edited = row(&rig, "sb_book_item", &format!("{first}.{}", ids[1]));
    recover(port, &root).unwrap();
    let conflict = status(1).unwrap();
    assert_eq!(conflict.state, MoveState::Conflict);
    assert_eq!(conflict.readback, Some(MoveReadback::VerifiedBefore));
    assert_eq!(row(&rig, "sb_book_item", &format!("{first}.{}", ids[1])), edited);
    assert!(old(1).is_file() && !new(1).exists());

    move_item(port, &root, &request(&plans[2], &operations[2], None)).unwrap();
    assert_eq!(status(2).unwrap().state, MoveState::Committed);
    let preview = preview_undo(port, &operations[0], "operator").unwrap();
    let undo = request(&preview.move_preview, &op(), Some(&operations[0]));
    move_item(port, &root, &undo).unwrap();
    assert!(preview_undo(port, &operations[0], "operator").is_err());
    assert_eq!(row(&rig, "sb_book_item", &format!("{first}.{}", ids[0]))["hidden_in_book"], false);
    assert_eq!(row(&rig, "sb_book_item", &format!("{target}.{}", ids[0]))["in_book"], false);
    assert_eq!(std::fs::read(old(0)).unwrap(), bytes[0]);
    assert_eq!(std::fs::read(old(1)).unwrap(), bytes[1]);
    assert_eq!(std::fs::read(new(2)).unwrap(), bytes[2]);
    assert!(!new(0).exists() && !new(1).exists() && !old(2).exists());
    let fetched_revisions = || fetched_rows(&rig).into_iter().map(|row| row["rev"].clone()).collect::<Vec<_>>();
    let previous_finds = fetched_revisions();
    call(&host, "sourcebook.book.set", json!({"subject_id": target, "item_ids": [&ids[2]], "action": "hide"}), Some(&op())).unwrap();
    let reopen = preview_move(port, &ids[2], Some(&bucket), Some(&target), Some(&target)).unwrap();
    assert_eq!(reopen.from_bucket, reopen.to_bucket);
    let reopened = op();
    move_item(port, &root, &request(&reopen, &reopened, None)).unwrap();
    let receipt = move_readback(port, &root, &reopened, "operator").unwrap().unwrap();
    assert_eq!(receipt.state, MoveState::Committed);
    assert_eq!(receipt.links.len(), 1);
    assert_eq!(receipt.readback, Some(MoveReadback::VerifiedAfter));
    let unchanged = preview_move(port, &ids[2], Some(&bucket), Some(&target), Some(&target)).unwrap();
    let noop = op();
    move_item(port, &root, &request(&unchanged, &noop, None)).unwrap();
    let no_change = move_readback(port, &root, &noop, "operator").unwrap().unwrap();
    assert_eq!(no_change.state, MoveState::Unchanged);
    assert_eq!(Some(no_change.before_revision), no_change.after_revision);
    assert!(no_change.links.is_empty());
    assert_eq!(fetched_revisions(), previous_finds);
    assert_eq!(std::fs::read(new(2)).unwrap(), bytes[2]);
    assert_eq!(group_before, ids.each_ref().map(|id| row(&rig, "sb_book_item", &format!("{group}.{id}"))));
    assert_eq!(review_before, rig.sql("SELECT * FROM sb_picture_review ORDER BY id;", json!({})));
    assert!(host.accepted_originals().unwrap().is_empty());
}
