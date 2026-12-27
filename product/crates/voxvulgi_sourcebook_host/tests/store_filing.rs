mod fetch_fixture;
use fetch_fixture::store_harness::{call, count, op, Rig};
use fetch_fixture::*;
use serde_json::{json, Value};
use voxvulgi_adopt::filing::{move_item, owned, recover};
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
