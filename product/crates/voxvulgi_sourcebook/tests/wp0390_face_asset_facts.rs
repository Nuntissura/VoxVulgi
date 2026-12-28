//! Face records and operation receipts share an asset index and have different payload types.

mod support;

use serde_json::json;
use support::Store;
use voxvulgi_kernel::StorePort;
use voxvulgi_sourcebook::face_review::{
    asset_receipts, list, receipt_key, Face, FaceRegion, Fact, ListScope, Record, Source, SCHEMA,
};

#[test]
fn wp0390_asset_lists_keep_face_lineage_and_read_receipts_separately() {
    let store = Store::start();
    let workspace = "2445ae34-819b-44c0-b375-0a6ab13df19d";
    let asset = "c1be9931-1b73-4498-95b0-e67eceaa0260";
    let operation = "7770cf6d-3707-424d-91cd-f46b96caa606";
    let actor = "codex.wp0390-a03";
    let current = Source { workspace: workspace.into(), asset: asset.into(), content: "a".repeat(64) };
    let previous = Source { content: "b".repeat(64), ..current.clone() };
    store.define(SCHEMA).unwrap();
    store.sql(
        "DEFINE TABLE IF NOT EXISTS sb_meta SCHEMALESS; UPSERT sb_meta:store SET store_id=$workspace;",
        json!({"workspace":workspace}),
    );
    let face_record = |face_id: &str, source: Source, rev, active| Record {
        workspace: workspace.into(),
        rev,
        active,
        fact: Fact::Face {
            face: Face {
                face_id: face_id.into(),
                source,
                region: FaceRegion::new([0.1, 0.1, 0.3, 0.3]).unwrap(),
                manual: false,
            },
        },
    };
    let face = face_record("current_face", current.clone(), 1, true);
    let tombstone = face_record("previous_face", previous.clone(), 3, false);
    let current_tombstone = face_record("withdrawn_face", current.clone(), 4, false);
    for (record, source) in [(&face, &current), (&tombstone, &previous), (&current_tombstone, &current)] {
        let key = record.fact.key();
        store.sql(
            "CREATE type::record('sb_face_review', $key) CONTENT $row;",
            json!({
                "key":key, "row": {"row_key":key,"region_key":key,"workspace":workspace,"asset":asset,
                    "content":source.content,"fact_kind":"face","value_json":serde_json::to_string(record).unwrap()},
            }),
        );
    }
    let acknowledgement = json!({
        "workspace":workspace,"input_hash":"c".repeat(64),
        "receipt":{"operation_id":operation,"actor":actor,"actor_verified":false,"applied_at_ms":1,
            "undo_of":null,"preview_id":null,"facts":[{"key":face.fact.key(),"rev":1}]},
        "effects":[{"key":face.fact.key(),"before":null,"after":face}],
    });
    let key = receipt_key(operation);
    store.sql(
        "CREATE type::record('sb_face_review', $key) CONTENT $row;",
        json!({
            "key":key,"row":{"row_key":key,"region_key":key,"workspace":workspace,"asset":asset,
                "fact_kind":"receipt","actor_key":format!("~{actor}"),"applied_at_ms":1,
                "value_json":acknowledgement.to_string()},
        }),
    );

    let (all, next) = list(&store, workspace, ListScope::Asset(asset), "", 10).unwrap();
    assert_eq!(all, vec![face.clone(), tombstone, current_tombstone.clone()]);
    assert!(next.is_none());
    store.sql(
        "UPDATE type::record('sb_face_review', $key) SET content=$content;",
        json!({"key":key,"content":current.content}),
    );
    let (latest, next) = list(&store, workspace, ListScope::Source(&current), "", 10).unwrap();
    assert_eq!(latest, vec![face, current_tombstone]);
    assert!(next.is_none());
    let receipts = asset_receipts(&store, workspace, asset, actor, 10).unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].operation_id, operation);
    assert!(asset_receipts(&store, workspace, asset, "other-actor", 10).unwrap().is_empty());
}
