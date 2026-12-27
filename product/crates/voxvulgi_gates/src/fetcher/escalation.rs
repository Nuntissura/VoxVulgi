use super::{utc_text, Fetcher, PAGE, PICTURE};
use crate::pace::host_record_key;
use host_pacing_gate::{Bounds, PaceChange, PaceChangeKind, PaceConfig, PaceError, PaceRequest, PaceState, Refusal, Refused, WaitClass};
use serde_json::{json, Value};
use std::time::Duration;
use voxvulgi_kernel::{fetch::FetchFailure, text::text, ErrorCode, SbError};

const SLOW: &str = "slow_down";
const BLOCKED: &str = "blocked";
const BLOCKED_MS: u64 = 3_600_000;

pub(super) fn config() -> PaceConfig {
    let gap = |ms| Bounds { min: Duration::from_millis(ms), max: Duration::from_secs(120) };
    PaceConfig {
        gap_bounds: vec![(PAGE.into(), gap(500)), (PICTURE.into(), gap(250))],
        first_wait_bounds: Bounds { min: Duration::from_secs(60), max: Duration::from_secs(86_400) },
        wait_classes: vec![
            WaitClass { name: SLOW.into(), statuses: vec![429, 503], first_wait: Duration::from_secs(600) },
            WaitClass { name: BLOCKED.into(), statuses: vec![403], first_wait: Duration::from_millis(BLOCKED_MS) },
        ],
        step_back_after: 100,
        step_back_every: Some(Duration::from_secs(86_400)),
    }
}

fn settings_error(error: PaceError) -> SbError {
    match error {
        PaceError::Store(_) | PaceError::NotConfigured => SbError::new(ErrorCode::StoreRefused, "Sourcebook could not save the site's pace."),
        PaceError::FasterThanEscalated { class, asked, current } | PaceError::ShorterWaitWhileEscalated { wait_class: class, asked, current } =>
            SbError::invalid_input(format!("While this site is slowed, {class} cannot fall from {} ms to {} ms.", current.as_millis(), asked.as_millis())),
        PaceError::GapOutOfBounds { class, min, max, .. } | PaceError::FirstWaitOutOfBounds { wait_class: class, min, max, .. } =>
            SbError::invalid_input(format!("Set {class} between {} and {} ms.", min.as_millis(), max.as_millis())),
        _ => SbError::invalid_input("Unknown pace setting."),
    }
}

fn gaps(state: &PaceState) -> [u64; 2] {
    [PAGE, PICTURE].map(|key| state.classes.iter().find(|c| c.class == key).expect("configured class").gap.as_millis() as u64)
}

struct Notice<'a> {
    site: &'a str, kind: &'static str, seq: u64, at: i64, level: u8, until: Option<i64>, gaps: [u64; 2],
}

impl Notice<'_> {
    fn key(&self) -> String { format!("{}_{}", host_record_key(self.site), self.seq) }

    fn save(&self, fetcher: &Fetcher) -> Result<(), String> {
        let [page, picture] = self.gaps;
        let what = match self.kind {
            "escalated" => "refused a request. Sourcebook slowed down",
            "stepped_back" => "moved one step back towards normal pace",
            "returned_to_normal" => "returned to normal pace",
            _ => "had a pace change while its notice was unavailable",
        };
        let wait = self.until.map(|ms| format!(" Wait until {}.", utc_text(ms))).unwrap_or_default();
        let sentence = format!("{} {what}. Pages every {page} ms, pictures every {picture} ms.{wait}", self.site);
        let row = json!({"module":"sourcebook", "kind":self.kind, "at_ms":self.at, "level":self.level, "until_ms":self.until,
            "seen":false, "pace_seq":self.seq, "effective_page_gap_ms":page, "effective_picture_gap_ms":picture});
        let fields = json!({"site_key":text(self.site), "subject":text(self.site), "sentence":text(&sentence)});
        const SAVE: &str = concat!("IF (SELECT VALUE pace_seq FROM ONLY type::record('sb_notice', $key)) = NONE { ",
            "CREATE type::record('sb_notice', $key) CONTENT ", voxvulgi_kernel::text_merge!("$row", "$text"), " RETURN NONE; };");
        let result = fetcher.store.commit(SAVE, json!({"key":self.key(), "row":row, "text":fields}));
        (fetcher.trace)("sourcebook_pace_change", json!({"site_key":self.site, "kind":self.kind, "pace_seq":self.seq,
            "level":self.level, "until_ms":self.until, "notice_saved":result.is_ok()}));
        result.map(|_| ()).map_err(|_| "Could not save the site's pace notice.".into())
    }
}

impl Fetcher {
    pub(super) fn configure_site(&self, site: &str, page: u64, picture: u64, slow: u64, blocked: u64, actor: &str) -> Result<Value, SbError> {
        if blocked != BLOCKED_MS { return Err(SbError::invalid_input("The first wait for a 403 or challenge page is one hour.")); }
        self.catch_up(site).map_err(|_| SbError::new(ErrorCode::StoreRefused, "Sourcebook could not check the site's pace."))?;
        let state = self.gate.set_pace(site, &PaceRequest {
            gaps: vec![(PAGE.into(), Some(Duration::from_millis(page))), (PICTURE.into(), Some(Duration::from_millis(picture)))],
            first_waits: vec![(SLOW.into(), Some(Duration::from_millis(slow))), (BLOCKED.into(), Some(Duration::from_millis(blocked)))],
            set_by: Some(actor.into()),
        }).map_err(settings_error)?;
        let [effective_page, effective_picture] = gaps(&state);
        Ok(json!({"site_key":site, "page_gap_ms":page, "picture_gap_ms":picture, "slow_down_ms":slow, "blocked_ms":blocked,
            "effective_page_gap_ms":effective_page, "effective_picture_gap_ms":effective_picture, "slow_level":state.slow_level,
            "wait_until_ms":state.wait_until_ms, "set_by":state.set_by, "set_at_ms":state.set_at_ms, "pace_seq":state.pace_seq}))
    }

    // The host record survives a crash between a gate save and the notice commit.
    pub(super) fn catch_up(&self, site: &str) -> Result<(), String> {
        let state = self.gate.pace(site)?;
        if state.pace_seq == 0 { return Ok(()); }
        let notice = Notice { site, seq:state.pace_seq, at:self.clock.wall_ms(), kind:"catch_up",
            level:state.slow_level, until:state.wait_until_ms, gaps:gaps(&state) };
        let rows = self.store.read("SELECT pace_seq FROM type::record('sb_notice', $key);", json!({"key":notice.key()}))
            .map_err(|_| "Could not check the site's pace notice.")?;
        if rows.last().and_then(|r| r[0]["pace_seq"].as_u64()) != Some(state.pace_seq) { notice.save(self)?; }
        Ok(())
    }

    fn changed(&self, change: PaceChange) {
        let kind = match change.kind {
            PaceChangeKind::Escalated => "escalated",
            PaceChangeKind::SteppedBack => "stepped_back",
            PaceChangeKind::ReturnedToNormal => "returned_to_normal",
        };
        let gaps = [PAGE, PICTURE].map(|key| change.gaps.iter().find(|c| c.class == key).expect("configured class").now.as_millis() as u64);
        // Keep the gate's refusal and until-time even if its notice needs to catch up on the next read.
        let _ = Notice { site:&change.host, kind, seq:change.seq, at:change.at_ms, level:change.slow_level, until:change.wait_until_ms, gaps }.save(self);
    }

    pub(super) fn flush_changes(&self) {
        for change in self.gate.take_changes() { self.changed(change); }
    }

    pub(super) fn refused(&self, site: &str, status: u16, retry_after: Option<&str>, blocked: bool) -> Result<i64, FetchFailure> {
        let change = self.gate.refused(site, &Refusal { status, retry_after, wait_class:blocked.then_some(BLOCKED) })
            .map_err(|e| self.gate_refused(site, Refused::Store(e)))?;
        let until = change.wait_until_ms.expect("a refusal always starts a wait");
        self.changed(change);
        Ok(until)
    }

    pub(super) fn succeeded(&self, site: &str) -> Result<(), FetchFailure> {
        let result = self.gate.succeeded(site);
        self.flush_changes();
        if let Some(change) = result.map_err(|e| self.gate_refused(site, Refused::Store(e)))? { self.changed(change); }
        Ok(())
    }
}
