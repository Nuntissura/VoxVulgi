import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { AGENT_ACTION_ID_PATTERN, SB_IDS, groupDigits, viewerFacts, type GalleryItem } from "../src/features/sourcebook/galleryModel.ts";
import { facialInput } from "../src/features/sourcebook/FacialFolderBar.tsx";

// WP-0364 MT-03 source contract (A19, A31 to A33, A43; VV-0364-TD-034, TD-038; interface.frontend).
const desktop = fileURLToPath(new URL("..", import.meta.url));
const read = (...parts: string[]) => readFileSync(join(desktop, ...parts), "utf8");
const sourcebook = (name: string) => read("src", "features", "sourcebook", name);
const newFiles = ["SafetyCopyPanel.tsx", "FacialFolderBar.tsx"].map((name) => ({ name, text: sourcebook(name) }));
const touched = [...newFiles, ...["sourcebookApi.ts", "Gallery.tsx", "SourcebookHelp.tsx", "galleryModel.ts", "sourcebook.css"].map((name) => ({ name, text: sourcebook(name) }))];
const manual = JSON.parse(read("src", "lib", "agentManual.json"));
const PANEL_IDS = ["sb-safety-check", "sb-safety-restore-open", "sb-safety-restore-preview", "sb-safety-restore-run", "sb-safety-restore-partial", "sb-safety-restore-cancel", "sb-safety-restore-more", "sb-safety-upkeep-run"];
const GALLERY_IDS = ["sb-gallery-facial", "sb-gallery-facial-make", "sb-gallery-facial-cancel", "sb-gallery-facial-copy-path"];

test("new and touched Sourcebook files: no card class, no innerHTML, no Media Library collection reads, no focus moves", () => {
  for (const { name, text } of touched) {
    assert.doesNotMatch(text, /\bcard\b|className="[^"]*card|className=\{`[^`]*card/, `${name} must not use card UI`);
    assert.doesNotMatch(text, /dangerouslySetInnerHTML|innerHTML/, name);
    assert.doesNotMatch(text, /library_collection_snapshot|library_query_rows/, name);
    assert.doesNotMatch(text, /\.focus\(|scrollIntoView|window\.confirm|confirm\(/, name);
  }
  for (const { name, text } of newFiles) assert.doesNotMatch(text, /LibraryPage|@tauri-apps\/api\/event/, name);
  // The panel renders inside Options: no locale formatter (WP-0340 Options rule); the Facial line keeps the same numbers.
  for (const { name, text } of newFiles) assert.doesNotMatch(text, /\.toLocale(?:String|TimeString|DateString)\s*\(|Intl\./, name);
});

test("groupDigits groups by commas without Intl", () => {
  assert.deepEqual([0, 7, 999, 1000, 1284, 31840, 1234567, -20000, Number.NaN].map((value) => groupDigits(value)), ["0", "7", "999", "1,000", "1,284", "31,840", "1,234,567", "-20,000", "0"]);
});

test("every interface.frontend id is declared, follows the action id pattern and sits on its control with the contract's effect class", () => {
  const declared = Object.values(SB_IDS) as string[];
  const effects: Record<string, string> = {
    "sb-safety-check": "read_only", "sb-safety-restore-open": "read_only", "sb-safety-restore-preview": "read_only", "sb-safety-restore-more": "read_only",
    "sb-safety-restore-cancel": "read_only", "sb-safety-restore-run": "reversible_state_change", "sb-safety-restore-partial": "reversible_state_change",
    "sb-safety-upkeep-run": "reversible_state_change", "sb-gallery-facial": "read_only", "sb-gallery-facial-make": "reversible_state_change",
    "sb-gallery-facial-cancel": "read_only", "sb-gallery-facial-copy-path": "read_only",
  };
  const key = (id: string) => Object.entries(SB_IDS).find(([, value]) => value === id)![0];
  for (const id of [...PANEL_IDS, ...GALLERY_IDS]) {
    assert.ok(declared.includes(id), id);
    assert.match(id, AGENT_ACTION_ID_PATTERN);
    const file = id.startsWith("sb-safety") ? newFiles[0].text : newFiles[1].text;
    assert.match(file, new RegExp(`data-agent-action-id=\\{SB_IDS\\.${key(id)}\\}\\s+data-agent-effect-class="${effects[id]}"`), id);
  }
  const panel = newFiles[0].text;
  assert.match(panel, /data-testid=\{`sb-safety-report-\$\{kind\}`\}/);
  assert.match(panel, /\["note\.text", "Note"\],\s*\["item\.hidden_everywhere", "Hidden"\],\s*\["item\.hash", "Scrape id"\],\s*\["item\.removed", "Removed"\]/);
  assert.match(panel, /\{damage && savesOn \? <button[^>]*data-agent-action-id=\{SB_IDS\.safetyRestorePartial\}/, "the partial button shows only after damage");
  assert.match(panel, /begin\("partial"\)/);
  assert.match(panel, /allow_partial: mode === "partial"/);
  assert.match(panel, /data-agent-action-id=\{SB_IDS\.safetyUpkeepRun\}[^>]*disabled=\{upkeep\.busy \|\| !savesOn \|\| running\}/, "Run now is off while saves are off and while a restore runs");
});

test("folder pickers, Start new safety copy… and Open folder carry no agent action id", () => {
  const [panel, facial] = newFiles.map((file) => file.text);
  for (const label of ["Choose folder…", "Pictures folder…", "Start new safety copy…"]) {
    const tag = panel.slice(panel.lastIndexOf("<button", panel.indexOf(`>${label}</button>`)), panel.indexOf(`>${label}</button>`));
    assert.ok(tag.length > 0, label);
    assert.doesNotMatch(tag, /data-agent-action-id/, label);
  }
  const open = facial.slice(facial.lastIndexOf("<button", facial.indexOf(">Open folder</button>")), facial.indexOf(">Open folder</button>"));
  assert.doesNotMatch(open, /data-agent-action-id/);
  assert.match(facial, /openPathBestEffort\(state\.report\.folder_path\)/);
  assert.match(panel, /from "@tauri-apps\/plugin-dialog"/);
  assert.match(sourcebook("sourcebookApi.ts"), /invoke<SourcebookDataDirStatus>\("sourcebook_data_dir_start_new", \{ path, createIfMissing: true \}\)/);
});

test("sourcebookApi wraps every interface command; run-starting writes carry a fresh operation id; pollRun polls every 500 ms", () => {
  const api = sourcebook("sourcebookApi.ts");
  for (const command of ["sourcebook.restore.preview", "sourcebook.restore.run", "sourcebook.facial.preview", "sourcebook.facial.make", "sourcebook.removed.check", "sourcebook.pictures.hash", "sourcebook.run.status", "sourcebook.run.cancel", "sourcebook.journal.status", "sourcebook.journal.verify"]) {
    assert.ok(api.includes(`"${command}"`), command);
  }
  for (const write of ["sourcebook.restore.run", "sourcebook.facial.make", "sourcebook.removed.check", "sourcebook.pictures.hash"]) {
    assert.match(api, new RegExp(`start\\("${write.replace(/\./g, "\\.")}"`), write);
  }
  assert.match(api, /sourcebookInvoke<RunStarted>\(command, input, \{ operationId: newOperationId\(\)/);
  for (const readCommand of ["sourcebook.restore.preview", "sourcebook.facial.preview", "sourcebook.run.cancel"]) {
    assert.match(api, new RegExp(`read<[A-Za-z]+>\\("${readCommand.replace(/\./g, "\\.")}"`), readCommand);
  }
  assert.match(api, /export const RUN_POLL_MS = 500;/);
  assert.match(api, /export const FACIAL_MAX_PICTURES = 20_000;/);
  assert.match(sourcebook("FacialFolderBar.tsx"), /pollMs = RUN_POLL_MS/);
  assert.match(sourcebook("SafetyCopyPanel.tsx"), /pollMs = RUN_POLL_MS/);
});

test("Options renders the panel inside the existing Sourcebook safety copy section, with one import and one element", () => {
  const options = read("src", "pages", "OptionsPage.tsx");
  assert.equal(options.match(/import \{ SafetyCopyPanel \} from "\.\.\/features\/sourcebook\/SafetyCopyPanel";/g)?.length, 1);
  assert.equal(options.match(/<SafetyCopyPanel\b/g)?.length, 1);
  const start = options.indexOf('data-setting-id="diagnostics.sourcebook-data-root"');
  const section = options.slice(start, options.indexOf("</section>", start));
  assert.match(section, /<SafetyCopyPanel onDataDirChanged=\{setSourcebookData\} \/>\s*$/);
  assert.doesNotMatch(section, /data-agent-action-id/, "the section text itself still declares no action id (WP-0359 rule)");
});

test("the gallery puts Send to Facial… in the toolbar and its line under it; the help names Send to Facial…", () => {
  const gallery = sourcebook("Gallery.tsx");
  const strip = gallery.slice(gallery.indexOf('<div className="sb-strip">'), gallery.indexOf("</div>\n    <FacialFolderBar"));
  assert.match(strip, /<SendToFacialButton facial=\{facial\} \/>/);
  assert.match(gallery, /const facial = useFacialFolder\(gallery\.request\);/);
  assert.match(gallery, /<\/div>\n    <FacialFolderBar facial=\{facial\} \/>/);
  const facial = sourcebook("FacialFolderBar.tsx");
  assert.match(facial, /disabled=\{facial\.hidden \|\| busy\}/);
  assert.match(facial, /Make a Facial folder with the <strong>\{n\(state\.preview\.pictures\)\}<\/strong> pictures of this view\? Videos are left out\./);
  assert.match(facial, /Narrow the view with Find or Favourites\./);
  const help = sourcebook("SourcebookHelp.tsx");
  assert.match(help, /FACIAL_HELP_SENTENCE = "Send to Facial…/);
  assert.match(help, /<p className="sb-help-body">\{FACIAL_HELP_SENTENCE\}<\/p>/);
});

test("Facial input: All, Pictures and Favourites go to the backend with their Find text; Hidden and Videos never do", () => {
  assert.deepEqual(facialInput({ view: "all", query: null, favourite_ids: [] }), { view: "all", query: null, favourite_ids: [], tag_ids: [], album_id: null, subject_id: null, source_key: null });
  assert.deepEqual(facialInput({ view: "pictures", query: "stage", favourite_ids: [] }), { view: "pictures", query: "stage", favourite_ids: [], tag_ids: [], album_id: null, subject_id: null, source_key: null });
  assert.deepEqual(facialInput({ view: "favourites", query: null, favourite_ids: ["a", "b"] }), { view: "favourites", query: null, favourite_ids: ["a", "b"], tag_ids: [], album_id: null, subject_id: null, source_key: null });
  assert.equal(facialInput({ view: "hidden", query: null, favourite_ids: [] }), null);
  assert.equal(facialInput({ view: "videos", query: null, favourite_ids: [] }), null);
});

test("the viewer shows the 64-character Scrape id row for a hashed picture and none for a video (A19)", () => {
  const base = { id: "i", title: "t", media_path: "D:\\m\\a.jpg", width: 10, height: 10, duration_ms: null, canonical_service: null, source_uri: "", created_at_ms: 1, source_type: "local", container: null, video_codec: null, audio_codec: null, thumbnail_path: null, file_status: "available" } as unknown as GalleryItem;
  const id = "0f".repeat(32);
  assert.deepEqual(viewerFacts({ ...base, scrape_id: id }).at(-1), { label: "Scrape id", value: id });
  assert.equal(viewerFacts({ ...base, media_path: "D:\\m\\b.mkv", scrape_id: null }).some((fact) => fact.label === "Scrape id"), false);
});

test("the manual has one plain-text 'Safety copy and Facial folder' topic with interface.frontend.manual_topic's content", () => {
  const topics = manual.topics.filter((entry: { title: string }) => entry.title === "Safety copy and Facial folder");
  assert.equal(topics.length, 1);
  const body: string = topics[0].body;
  for (const needle of [
    "library rows", "subscriptions", "jobs", "Check now", "Safety copy matches the records", "Preview first", "never overwritten", "Already there", "Kept", "Not found",
    "run again", "changes nothing", "damaged", "Restore the part before the damage", "unfinished last line",
    "This safety copy belongs to another library. Start a new safety copy; then you can restore from the old folder.", "Start new safety copy…",
    "Removed items", "marked deleted", "Safe Mode", "Scrape ids", "64-character", "Send to Facial…", "current view", "not only the ones on screen", "20,000",
    "handoff/<folder scrape id>/", "hard link", "editing a linked file in place edits the library picture", "not put back",
    "vv verify <folder>", "vv rebuild <folder> --out <folder>", "vv show", "cargo run --offline -p vv -- verify <folder>",
    "operation_id", "sourcebook.restore.preview", "sourcebook.restore.run", "sourcebook.facial.preview", "sourcebook.facial.make", "sourcebook.removed.check",
    "sourcebook.pictures.hash", "sourcebook.run.status", "sourcebook.run.cancel", "sourcebook.journal.status", "allow_partial",
    ...PANEL_IDS, ...GALLERY_IDS, "sb-safety-report-<kind>",
  ]) assert.ok(body.includes(needle), needle);
  assert.doesNotMatch(body, /<\/?(?:p|br|div|span|a|b|i|em|strong|ul|ol|li|code|h\d)\b[^>]*>|\*\*|^#|\]\(/m, "plain text, no HTML or Markdown");
  assert.equal(manual.topics.at(-1).title, "Safety copy and Facial folder", "added after Notes and hide; nothing else moved");
  assert.equal(manual.topics.filter((entry: { title: string }) => entry.title === "Notes and hide").length, 1);
});

test("decision d1-d2-f3: run errors are {code, message}, shown by message with the code for agents; the panel defers its mount reads", () => {
  const api = sourcebook("sourcebookApi.ts");
  assert.match(api, /export type RunError = \{ code: SourcebookErrorCode \| string; message: string \};/);
  assert.match(api, /error: RunError \| null;/);
  const [panel, facial] = newFiles.map((file) => file.text);
  for (const text of [panel, facial]) {
    assert.doesNotMatch(text, /\.error \?\?/, "no run error is put into text as it is");
    assert.match(text, /runErrorText\(/);
    assert.match(text, /data-error-code=/);
  }
  assert.match(panel, /const ReportTable = memo\(function ReportTable/);
  assert.match(panel, /afterPaint\(\(\) => \{ if \(live\) void refreshJournal\(\); \}\)/);
  assert.match(panel, /whenIdle\(\(\) => \{\s*if \(!live\) return;\s*readRuns\("options"\)/);
  assert.match(panel, /!sameOnScreen\(current\.status, status\)/);
});
