use super::*;

pub(super) fn require_running_parent(conn: &rusqlite::Connection, parent_id: &str) -> Result<()> {
    let running: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM job WHERE id=?1 AND type IN ('youtube_subscription_refresh_v1','instagram_subscription_refresh_v1','tiktok_subscription_refresh_v1') AND status='running')",[parent_id],|row|row.get(0))?;
    if running { Ok(()) } else { Err(EngineError::InstallFailed("Subscription indexing stopped before publication; no further downloads queued".into())) }
}

pub(super) fn cancel_unpublished_children(conn: &rusqlite::Connection, parent_id: &str) -> Result<()> {
    let stopped: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM job WHERE id=?1 AND type IN ('youtube_subscription_refresh_v1','instagram_subscription_refresh_v1','tiktok_subscription_refresh_v1') AND status IN ('failed','canceled'))",[parent_id],|row|row.get(0))?;
    if !stopped { return Ok(()); }
    cancel_pending_children(conn,parent_id,"[index-parent-stopped] Source indexing stopped before publication completed")
}

pub(super) fn begin_index(paths: &AppPaths, parent_id: &str) -> Result<(i64,Option<i64>)> {
    let mut conn=db::write_context(paths)?;
    let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    require_running_parent(&tx,parent_id)?;
    let epoch=tx.query_row("SELECT attempt_no,started_at_ms FROM job WHERE id=?1",[parent_id],|row|Ok((row.get(0)?,row.get(1)?)))?;
    cancel_pending_children(&tx,parent_id,"[index-parent-restarted] Publication will be rebuilt from the complete fresh index")?;
    tx.commit()?;
    Ok(epoch)
}

fn cancel_pending_children(conn: &rusqlite::Connection,parent_id: &str,reason: &str) -> Result<()> {
    conn.execute("UPDATE job SET status='canceled',finished_at_ms=?2,error=?3 WHERE batch_id=?1 AND type='download_direct_url' AND status='queued'",params![parent_id,now_ms(),reason])?;
    conn.execute("UPDATE media_source_identity SET active_job_id=NULL,repair_state=CASE WHEN library_item_id IS NULL THEN 'ready' ELSE 'source_failed' END,updated_at_ms=?2
        WHERE active_job_id IN (SELECT id FROM job WHERE batch_id=?1 AND type='download_direct_url' AND status='canceled' AND error=?3)",params![parent_id,now_ms(),reason])?;
    conn.execute("UPDATE library_item SET file_redownload_authorized_job_id=NULL WHERE file_status IN ('operator_deleted','delete_pending') AND file_redownload_authorized_job_id IN (SELECT id FROM job WHERE batch_id=?1 AND type='download_direct_url' AND status='canceled' AND error=?2)",params![parent_id,reason])?;
    Ok(())
}
