use super::*;
use rusqlite::Connection;

const OLD_COUNTS: &str = "SELECT status,COUNT(*) FROM job WHERE type='download_direct_url' AND batch_id=?1 GROUP BY status";
const OLD_CURRENT: &str = "SELECT target_title,progress FROM job WHERE type='download_direct_url' AND batch_id=?1 AND status='running' ORDER BY started_at_ms DESC LIMIT 1";
type BatchRead = (Vec<(String, i64)>, Option<(Option<String>, Option<f32>)>);

fn batch_read(conn: &Connection, batch: &str, new: bool) -> BatchRead {
    let mut stmt = conn.prepare(if new { REFRESH_ACTIVITY_COUNTS_SQL } else { OLD_COUNTS }).unwrap();
    let counts = stmt.query_map([batch], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
        .collect::<rusqlite::Result<Vec<_>>>().unwrap();
    let current = conn.query_row(if new { REFRESH_ACTIVITY_CURRENT_SQL } else { OLD_CURRENT }, [batch],
        |r| Ok((r.get(0)?, r.get(1)?))).optional().unwrap();
    (counts, current)
}

fn seed(conn: &Connection, id: &str, kind: &str, status: &str, batch: Option<&str>, started: i64, payload: &str) {
    conn.execute("INSERT INTO job(id,type,status,progress,params_json,created_at_ms,started_at_ms,logs_path,batch_id,target_title) VALUES(?1,?2,?3,0.25,?4,?5,?5,'fixture',?6,?1)",
        params![id,kind,status,payload,started,batch]).unwrap();
}

#[test]
fn wp0338_activity_preserves_complete_batches_and_refresh_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(dir.path().join("app"));
    db::ensure_schema(&paths).unwrap();
    {
        let conn = db::open(&paths).unwrap();
        seed(&conn,"refresh","youtube_subscription_refresh_v1","running",None,1,r#"{"subscription_id":"sub"}"#);
        seed(&conn,"empty","youtube_subscription_refresh_v1","running",None,1,r#"{"subscription_id":"empty"}"#);
        seed(&conn,"queued-refresh","youtube_subscription_refresh_v1","queued",None,1,r#"{"subscription_id":"queued"}"#);
        seed(&conn,"invalid","youtube_subscription_refresh_v1","running",None,1,r#"{"subscription_id":3}"#);
        seed(&conn,"malformed","youtube_subscription_refresh_v1","running",None,1,"invalid JSON");
        for (id,status,started) in [("queued","queued",1),("old","running",10),("new","running",20),
            ("success","succeeded",1),("failed","failed",1),("cancel","canceled",1),("future","future",1)] {
            seed(&conn,id,"download_direct_url",status,Some("refresh"),started,"{}");
        }
        seed(&conn,"other-kind","import","running",Some("refresh"),30,"{}");
        seed(&conn,"other-batch","download_direct_url","running",Some("unrelated"),40,"{}");
        for batch in ["refresh","empty","absent"] { assert_eq!(batch_read(&conn,batch,false),batch_read(&conn,batch,true)); }
    }
    let rows = youtube_subscriptions_activity(&paths).unwrap();
    assert_eq!(rows.len(),2);
    let sub = rows.iter().find(|r|r.subscription_id=="sub").unwrap();
    assert_eq!((sub.queued,sub.running,sub.succeeded,sub.failed),(1,2,1,2));
    assert_eq!(sub.phase,"downloading");
    assert_eq!(sub.current_title.as_deref(),Some("new"));
    assert_eq!(sub.current_progress,Some(0.25));
    let empty = rows.iter().find(|r|r.subscription_id=="empty").unwrap();
    assert_eq!(empty.phase,"checking");
    assert!(empty.current_title.is_none());
    // Equal timestamps remain an unordered tie, but title/progress must describe one real row.
    {
        let conn = db::open(&paths).unwrap();
        seed(&conn,"tie","download_direct_url","running",Some("refresh"),20,"{}");
        let current = batch_read(&conn,"refresh",true).1.unwrap();
        assert!([Some("new".to_string()),Some("tie".to_string())].contains(&current.0));
        assert_eq!(current.1,Some(0.25));
    }
}

#[test]
fn wp0338_batch_first_reads_avoid_unrelated_payloads_bundled_vfs() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(dir.path().join("app"));
    db::ensure_schema(&paths).unwrap();
    {
        let mut conn = db::open(&paths).unwrap();
        let tx = conn.transaction().unwrap();
        let payload = "x".repeat(16*1024);
        for i in 0..1500 { seed(&tx,&format!("unrelated-{i}"),"download_direct_url","succeeded",Some("unrelated"),i,&payload); }
        seed(&tx,"child","download_direct_url","running",Some("chosen"),1,"{}");
        tx.commit().unwrap();
    }
    let database = db::AppDatabase::for_paths(&paths).unwrap();
    for new_first in [false,true] {
        let mut bytes = [0u64;2];
        for new in [new_first,!new_first] {
            let operation = if new { "wp0338-new" } else { "wp0338-old" };
            let rows = database.read(db::DatabaseOperationContext::new("wp0338",operation),|c| {
                c.execute_batch("PRAGMA cache_size=8; PRAGMA shrink_memory;")?;
                assert_eq!(c.query_row("SELECT sqlite_version()",[],|r|r.get::<_,String>(0))?,"3.53.2");
                Ok(batch_read(c,"chosen",new))
            }).unwrap();
            assert_eq!(rows,(vec![("running".into(),1)],Some((Some("child".into()),Some(0.25)))));
            bytes[new as usize]=database.snapshot().recent_receipts.iter().rev().find(|r|r.operation==operation).unwrap().file_bytes_read.unwrap();
        }
        assert!(bytes[0]>bytes[1].saturating_mul(8),"old/new counted bytes={bytes:?}");
        println!("WP0338 new_first={new_first} old_new_counted_bytes={bytes:?}");
    }
    database.read(db::DatabaseOperationContext::new("wp0338","plan"),|c| {
        for sql in [REFRESH_ACTIVITY_COUNTS_SQL,REFRESH_ACTIVITY_CURRENT_SQL] {
            let mut stmt=c.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
            let plan=stmt.query_map(["chosen"],|r|r.get::<_,String>(3))?.collect::<rusqlite::Result<Vec<_>>>()?;
            assert!(plan.iter().any(|p|p.contains("idx_job_batch_created")),"{plan:?}");
            assert!(!plan.iter().any(|p|p.contains("idx_job_direct_success_item")),"{plan:?}");
        }
        Ok(())
    }).unwrap();
}

#[test]
#[ignore = "requires a disposable frozen operator-data clone"]
fn wp0338_frozen_operator_activity_equivalence_and_counted_reads() {
    let root = std::env::var_os("VOXVULGI_WP0338_CLONE_ROOT").expect("disposable clone root");
    let paths = AppPaths::new(std::path::PathBuf::from(root));
    let database = db::AppDatabase::for_paths(&paths).unwrap();
    let refreshers = database.read(db::DatabaseOperationContext::new("wp0338","refreshers"),|c| {
        let mut stmt=c.prepare("SELECT id,params_json FROM job WHERE type='youtube_subscription_refresh_v1' AND status='running'")?;
        let rows=stmt.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }).unwrap();
    assert!(!refreshers.is_empty(),"frozen data must contain the original running refresh case");
    let actual=youtube_subscriptions_activity(&paths).unwrap();
    let mut report=Vec::new();
    let mut expected=Vec::new();
    for (id,payload) in refreshers {
        let Some(subscription_id)=subscription_id_from_refresh_params(&payload) else { continue };
        let mut old=None;
        let mut old_bytes=0;
        for new in [false,true] {
            let operation=format!("wp0338-real-{id}-{new}");
            let started=std::time::Instant::now();
            let result=database.read(db::DatabaseOperationContext::new("wp0338",&operation),|c| {
                c.execute_batch("PRAGMA cache_size=8; PRAGMA shrink_memory;")?;
                Ok(batch_read(c,&id,new))
            }).unwrap();
            let receipt=database.snapshot().recent_receipts.into_iter().rev().find(|r|r.operation==operation).unwrap();
            report.push(serde_json::json!({"refresh_job_id":id,"new":new,"ms":started.elapsed().as_millis(),"file_bytes_read":receipt.file_bytes_read}));
            if new {
                assert_eq!(old.as_ref().unwrap(),&result);
                if old_bytes>1024*1024 { assert!(receipt.file_bytes_read.unwrap()*8<old_bytes); }
            } else { old_bytes=receipt.file_bytes_read.unwrap();old=Some(result); }
        }
        let (counts,current)=old.unwrap();
        let value=|status:&str|counts.iter().filter(|r|r.0==status).map(|r|r.1).sum::<i64>();
        let (queued,running,succeeded,failed)=(value("queued"),value("running"),value("succeeded"),value("failed")+value("canceled"));
        let phase=if running>0 || queued>0 {"downloading"} else if queued+running+succeeded+failed==0 {"checking"} else {"idle"};
        let (title,progress)=current.unwrap_or((None,None));
        expected.push(serde_json::json!({"subscription_id":subscription_id,"phase":phase,"queued":queued,"running":running,"succeeded":succeeded,"failed":failed,"current_title":title,"current_progress":progress}));
    }
    assert_eq!(serde_json::to_value(actual).unwrap(),serde_json::to_value(expected).unwrap());
    println!("WP0338_REAL_REPORT={}",serde_json::to_string(&report).unwrap());
}
