CREATE TABLE IF NOT EXISTS image_member_retry (
  job_id TEXT NOT NULL REFERENCES job(id) ON DELETE CASCADE,
  candidate_key TEXT NOT NULL,
  page_url TEXT NOT NULL,
  urls_json TEXT NOT NULL,
  verified_url TEXT NOT NULL,
  retry_number INTEGER NOT NULL CHECK(retry_number BETWEEN 1 AND 2),
  not_before_ms INTEGER NOT NULL,
  reason TEXT NOT NULL,
  PRIMARY KEY(job_id, candidate_key)
);
