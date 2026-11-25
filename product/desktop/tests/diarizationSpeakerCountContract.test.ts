import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { readEngineSource } from "./support/desktopBackendSource.ts";

const appSource = readFileSync(new URL("../src/App.tsx", import.meta.url), "utf8");
const editorSource = readFileSync(
  new URL("../src/pages/SubtitleEditorPage.tsx", import.meta.url),
  "utf8",
);
const helperSource = readFileSync(
  new URL("../src/lib/diarizationSpeakerCount.ts", import.meta.url),
  "utf8",
);
const jobsSource = readEngineSource();

test("WP-0215 serializes speaker-count intent from both Localization entry surfaces", () => {
  assert.match(helperSource, /exact_speakers: mode === "exact"/);
  assert.match(helperSource, /min_speakers: mode === "range"[\s\S]*max_speakers: mode === "range"/);
  assert.match(appSource, /speaker_count: speakerCountRequest/);
  assert.match(editorSource, /speaker_count: speakerCountRequest/g);
  assert.match(editorSource, /jobs_enqueue_diarize_local_v1[\s\S]{0,900}speakerCount: speakerCountRequest/);
});

test("WP-0215 applies exact and ranged requests to both diarization backends", () => {
  assert.match(jobsSource, /kwargs\["num_speakers"\] = int\(args\.exact_speakers\)/);
  assert.match(jobsSource, /kwargs\["min_speakers"\] = int\(args\.min_speakers\)/);
  assert.match(jobsSource, /kwargs\["max_speakers"\] = int\(args\.max_speakers\)/);
  // WP-0354: the bundled backend's script is the engine resource the SurrealDB job embeds; the
  // optional pyannote script is a constant of that job.
  const baselineScript = readFileSync(new URL("../../engine/resources/diarize_local_v1.py", import.meta.url), "utf8");
  assert.match(jobsSource, /const SCRIPT: &str = include_str!\("\.\.\/resources\/diarize_local_v1\.py"\);/);
  assert.match(baselineScript, /def choose_k\(X, mode="auto", exact_speakers=0, min_speakers=0, max_speakers=0\)/);
  assert.match(baselineScript, /normalize_count_bounds\(n, mode, exact_speakers, min_speakers, max_speakers\)/);
  // Both runners pass the same three options to their script.
  const options = /\("--exact-speakers", count\.exact_speakers\),\s*\("--min-speakers", count\.min_speakers\),\s*\("--max-speakers", count\.max_speakers\),/g;
  assert.equal((jobsSource.match(options) ?? []).length, 2);
  assert.match(jobsSource, /Backend::Pyannote => Runner::Pyannote\(PyannoteSetup::load\(paths\)\?\)/);
});

test("WP-0215 records requested and observed diarization truth", () => {
  // WP-0354: each SurrealDB diarization job writes into its own new folder, so the report has
  // one name (`diarization_report.json`) and needs no speaker-count suffix to stay apart from
  // another request's report, which the SQLite runner's shared folder did.
  assert.match(jobsSource, /let directory = parent\.join\(&track_id\);\s*fs::create_dir\(&directory\)\?;/);
  assert.match(jobsSource, /&directory\.join\("diarization_report\.json"\),/);
  assert.match(jobsSource, /"speaker_count": speaker_count,/);
  assert.match(jobsSource, /"script_speaker_count": &diarization\.speaker_count,/);
  assert.match(jobsSource, /"assignment_source": assignment_source/);
  assert.match(jobsSource, /"observed_speaker_count": observed_speakers\.len\(\)/);
  assert.match(jobsSource, /"unlabeled_segment_count": unlabeled_segment_count,/);
});
