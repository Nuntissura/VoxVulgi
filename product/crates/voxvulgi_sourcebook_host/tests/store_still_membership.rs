//! WP-0391 canonical membership through the Sourcebook host's pinned store port.

mod store_harness;

use serde_json::json;
use store_harness::{insert, item, Rig};
use voxvulgi_kernel::{ErrorCode, ItemId};
use voxvulgi_sourcebook_host::still_membership::{
    freeze, page, StillCursor, StillDisposition, StillKeyKind, StillManifest, StillMember,
    StillScope,
};

const UUID_ITEM: &str = "00000000-0000-4000-8000-000000000039";

fn members(
    rig: &Rig,
    manifest: &StillManifest,
    mut after: Option<StillCursor>,
) -> Vec<StillMember> {
    let mut result = Vec::new();
    for _ in 0..15 {
        let current = page(rig.port(), manifest, after.as_ref(), 2).unwrap();
        result.extend(current.members);
        if current.next.is_none() {
            return result;
        }
        assert_ne!(after, current.next);
        after = current.next;
    }
    panic!("the still manifest did not terminate");
}

fn dispositions(rows: &[StillMember]) -> Vec<(&str, StillDisposition)> {
    let mut result: Vec<_> = rows
        .iter()
        .map(|member| (member.item_id.as_str(), member.disposition))
        .collect();
    result.sort_unstable_by_key(|(id, _)| *id);
    result
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0391_reads_fenced_canonical_stills_and_exact_acquisition_cohorts() {
    let rig = Rig::memory("wp0391_still_membership");
    let (_host, _) = rig.host();
    let original = "a".repeat(64);
    let superseded = "b".repeat(64);
    let future = "c".repeat(64);
    rig.write(
        "UPSERT sb_meta:store SET store_id = 'proof_workspace';",
        json!({}),
    );
    let empty = page(
        rig.port(),
        &freeze(rig.port(), StillScope::All).unwrap(),
        None,
        1,
    )
    .unwrap();
    assert!(empty.members.is_empty() && empty.next.is_none());
    insert(
        &rig,
        "library_item",
        &[
            item("b_ready", 1, "fixture/b.png", false),
            item("d_stale_cohort", 1, "fixture/d.png", false),
            item("f_video", 1, "fixture/f.mkv", true),
            item("r_legacy", 1, "fixture/r.png", false),
            item("x_shifted", 1, "fixture/x.png", false),
        ],
    );
    rig.write(r#"
        CREATE sb_item:a_overlay SET item_id='a_overlay', hidden_everywhere=true, rev=1, created_at_ms=1, updated_at_ms=1;
        CREATE sb_item:b_ready SET item_id='b_ready', hash=$original, rev=2, created_at_ms=1, updated_at_ms=2;
        CREATE sb_item:c_unavailable SET item_id='c_unavailable', hash=$original, rev=3, created_at_ms=1, updated_at_ms=2;
        CREATE sb_item:d_stale_cohort SET item_id='d_stale_cohort', hash=$original, rev=4, created_at_ms=1, updated_at_ms=2;
        CREATE sb_item:f_video SET item_id='f_video', hash=$superseded, rev=5, created_at_ms=1, updated_at_ms=2;
        CREATE sb_item:r_legacy SET item_id='r_legacy', rev=6;
        CREATE sb_item:x_shifted SET item_id='x_shifted', hash=$original, rev=7, created_at_ms=1, updated_at_ms=2;
        CREATE type::record('library_item', <uuid>$uid) SET vv_id=<uuid>$uid, file_status='available', media_path='fixture/native.png';
        CREATE type::record('sb_item', <uuid>$uid) SET item_id=<uuid>$uid, hash=$original, rev=8, created_at_ms=1, updated_at_ms=2;
        CREATE sb_fetched:a_ready SET item_id='b_ready', scrape_id=$original, job_id='ordinary_job', state='registered', how='stored', `type`='png', created_at_ms=1, updated_at_ms=2;
        CREATE sb_fetched:b_duplicate SET item_id='b_ready', scrape_id=$original, job_id='brand_job', state='second_find', how='second_find', `type`='png', created_at_ms=1, updated_at_ms=2;
        CREATE sb_fetched:c_duplicate SET item_id='b_ready', scrape_id=$original, job_id='brand_job', state='second_find', how='second_find', `type`='png', created_at_ms=1, updated_at_ms=2;
        CREATE sb_fetched:d_unavailable SET item_id='c_unavailable', scrape_id=$original, job_id='brand_job', state='registered', how='stored', `type`='png', created_at_ms=1, updated_at_ms=2;
        CREATE sb_fetched:e_current SET item_id='d_stale_cohort', scrape_id=$original, job_id='ordinary_job', state='registered', how='stored', `type`='png', created_at_ms=1, updated_at_ms=2;
        CREATE sb_fetched:f_superseded SET item_id='d_stale_cohort', scrape_id=$superseded, job_id='brand_job', state='second_find', how='second_find', `type`='png', created_at_ms=1, updated_at_ms=2;
        CREATE sb_fetched:r_legacy SET item_id='r_legacy', scrape_id=$superseded, job_id='ordinary_job', state='registered', how='stored', `type`='png';
        CREATE sb_fetched:x_shifted SET item_id='x_shifted', scrape_id=$original, job_id='ordinary_job', state='registered', how='stored', `type`='png', created_at_ms=1, updated_at_ms=2;
        CREATE sb_fetched:z_uuid SET item_id=<string>(<uuid>$uid), scrape_id=$original, job_id='brand_job', state='registered', how='stored', `type`='png', created_at_ms=1, updated_at_ms=2;
        CREATE sb_fetched:job_uuid SET item_id='b_ready', scrape_id=$original, job_id=<uuid>$uid, state='second_find', how='second_find', `type`='png', created_at_ms=1, updated_at_ms=2;
        CREATE sb_fetched:job_string SET item_id=<uuid>$uid, scrape_id=$original, job_id=<string>(<uuid>$uid), state='second_find', how='second_find', `type`='png', created_at_ms=1, updated_at_ms=2;
    "#, json!({"uid": UUID_ITEM, "original": original, "superseded": superseded}));

    let all = freeze(rig.port(), StillScope::All).unwrap();
    let mixed = freeze(
        rig.port(),
        StillScope::AcquisitionJobs {
            job_ids: vec![ItemId::try_from(UUID_ITEM).unwrap()],
        },
    )
    .unwrap();
    assert_eq!(
        dispositions(&members(&rig, &mixed, None)),
        [
            (UUID_ITEM, StillDisposition::Ready),
            ("b_ready", StillDisposition::Ready),
        ]
    );
    let cohort = freeze(
        rig.port(),
        StillScope::AcquisitionJobs {
            job_ids: vec![
                ItemId::try_from("brand_job").unwrap(),
                ItemId::try_from("brand_job").unwrap(),
            ],
        },
    )
    .unwrap();
    assert_eq!(all.workspace(), "proof_workspace");
    assert_eq!(
        cohort.scope(),
        &StillScope::AcquisitionJobs {
            job_ids: vec![ItemId::try_from("brand_job").unwrap()]
        }
    );
    let all: StillManifest = serde_json::from_value(serde_json::to_value(all).unwrap()).unwrap();

    rig.write(r#"
        LET $future_ms = time::millis(time::now()) + 5000;
        CREATE sb_item:e_late SET item_id='e_late', hash=$hash, rev=1, created_at_ms=$future_ms, updated_at_ms=$future_ms;
        CREATE sb_fetched:e_late SET item_id='e_late', scrape_id=$hash, job_id='brand_job', state='registered', how='stored', `type`='png', created_at_ms=$future_ms, updated_at_ms=$future_ms;
        UPDATE sb_item:x_shifted SET updated_at_ms=$future_ms, rev=8;
    "#, json!({"hash": future}));
    let before_video = StillCursor {
        item_id: ItemId::try_from("e_late").unwrap(),
        key_kind: StillKeyKind::String,
    };
    let skipped = page(rig.port(), &all, Some(&before_video), 1).unwrap();
    assert!(skipped.members.is_empty());
    let after: StillCursor =
        serde_json::from_value(serde_json::to_value(skipped.next.unwrap()).unwrap()).unwrap();
    assert_eq!(after.item_id.as_str(), "f_video");
    assert_eq!(after.key_kind, StillKeyKind::String);

    let resumed = page(rig.port(), &all, Some(&after), 1).unwrap();
    assert_eq!(
        dispositions(&resumed.members),
        [("r_legacy", StillDisposition::Unverified)]
    );
    let all_rows = members(&rig, &all, None);
    assert_eq!(
        dispositions(&all_rows),
        [
            (UUID_ITEM, StillDisposition::Ready),
            ("b_ready", StillDisposition::Ready),
            ("c_unavailable", StillDisposition::Unavailable),
            ("d_stale_cohort", StillDisposition::Ready),
            ("r_legacy", StillDisposition::Unverified),
            ("x_shifted", StillDisposition::Changed),
        ]
    );
    let brand_rows = members(&rig, &cohort, None);
    assert_eq!(
        dispositions(&brand_rows),
        [
            (UUID_ITEM, StillDisposition::Ready),
            ("b_ready", StillDisposition::Ready),
            ("c_unavailable", StillDisposition::Unavailable),
            ("d_stale_cohort", StillDisposition::Changed),
        ]
    );
    assert!(all_rows
        .iter()
        .find(|row| row.item_id.as_str() == "r_legacy")
        .unwrap()
        .source
        .is_none());
    let stamp = all_rows
        .iter()
        .find(|row| row.item_id.as_str() == "b_ready")
        .unwrap()
        .source
        .as_ref()
        .unwrap();
    assert_eq!(stamp.content_sha256, original);
    assert_eq!(stamp.source_revision, 2);

    rig.write(
        "UPDATE sb_meta:store SET store_id = 'other_workspace';",
        json!({}),
    );
    assert_eq!(
        page(rig.port(), &all, None, 2).unwrap_err().code,
        ErrorCode::RevConflict
    );
}
