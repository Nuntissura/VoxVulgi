CREATE TABLE playlist_exclusion (
    id INTEGER PRIMARY KEY,
    service TEXT NOT NULL,
    media_id TEXT NOT NULL,
    source_url TEXT NOT NULL,
    title TEXT,
    removed_from_subscription_id TEXT NOT NULL,
    removed_from_title TEXT NOT NULL,
    removed_at_ms INTEGER NOT NULL,
    restored_at_ms INTEGER,
    restore_job_id TEXT,
    restore_attempt_no INTEGER,
    CHECK ((restore_job_id IS NULL) = (restore_attempt_no IS NULL)),
    CHECK (restore_attempt_no IS NULL OR restore_attempt_no > 0)
);

CREATE UNIQUE INDEX playlist_exclusion_active
    ON playlist_exclusion(service, media_id) WHERE restored_at_ms IS NULL;

CREATE INDEX playlist_exclusion_history
    ON playlist_exclusion(removed_from_subscription_id, id DESC);

CREATE INDEX playlist_exclusion_history_identity
    ON playlist_exclusion(service, media_id, id DESC);

CREATE INDEX playlist_exclusion_candidate_job
    ON provider_subscription_item(service, media_id, job_id) WHERE job_id IS NOT NULL;
