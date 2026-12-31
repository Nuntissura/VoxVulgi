import { outsideCalendarKeyFocus } from "./wp0379TabFocus.ts";
import assert from "node:assert/strict";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { AGENT_ACTION_ID_PATTERN, GALLERY_KINDS, SB_IDS } from "../src/features/sourcebook/galleryModel.ts";

// WP-0359 MT-03 source contract (A25, A28 to A32).
const desktop = fileURLToPath(new URL("..", import.meta.url));
const read = (...parts: string[]) => readFileSync(join(desktop, ...parts), "utf8");
function sourceFiles(...parts: string[]): Array<{ path: string; text: string }> {
  const root = join(desktop, ...parts);
  return readdirSync(root).flatMap((name) => {
    const path = join(root, name);
    if (statSync(path).isDirectory()) return sourceFiles(...parts, name);
    return /\.(tsx?|css)$/.test(name) ? [{ path, text: readFileSync(path, "utf8") }] : [];
  });
}
const sourcebookFiles = [...sourceFiles("src", "features", "sourcebook"), ...sourceFiles("src", "shared")];
const manual = JSON.parse(read("src", "lib", "agentManual.json"));
const topic = (title: string) => manual.topics.filter((entry: { title: string }) => entry.title === title);

test("the gallery reads only through sourcebook_invoke: no library_collection_snapshot or library_query_rows in Sourcebook or shared files", () => {
  assert.ok(sourcebookFiles.length >= 12);
  for (const { path, text } of sourcebookFiles) {
    assert.doesNotMatch(text, /library_collection_snapshot|library_query_rows|libraryCollection/, path);
  }
  const api = read("src", "features", "sourcebook", "sourcebookApi.ts");
  assert.match(api, /invoke<T>\("sourcebook_invoke", \{\s*command,\s*input,\s*operationId: [^,]+,\s*requestId: [^,]+,\s*spanId: [^}]+\}\)/);
  assert.match(api, /`sb-\$\{command\}-\$\{view\}-\$\{requestSequence\}-\$\{Date\.now\(\)\}`/);
  assert.match(api, /crypto\.randomUUID\(\)/);
  for (const write of ["sourcebook.note.set", "sourcebook.item.hidden.set"]) assert.match(api, new RegExp(`sourcebookWrite<[A-Za-z]+>\\("${write.replace(/\./g, "\\.")}"`), write);
  const gallery = read("src", "features", "sourcebook", "Gallery.tsx");
  assert.match(gallery, /createGalleryCollection\(request\)/);
});

test("Sourcebook files keep the WP-0357 rules: no cards, no innerHTML, no automatic focus or scroll moves, no backend events", () => {
  for (const { path, text } of sourcebookFiles) {
    assert.doesNotMatch(text, /dangerouslySetInnerHTML|innerHTML/, path);
    assert.doesNotMatch(text, /\bcard\b|className="[^"]*card/, `${path} must not use card UI`);
    assert.doesNotMatch(outsideCalendarKeyFocus(path, text), /\.focus\(|scrollIntoView|\.scrollTo\(/, `${path} must not move focus or scroll on its own`);
    assert.doesNotMatch(text, /@tauri-apps\/api\/event/, path);
    assert.doesNotMatch(text, /window\.confirm|confirm\(/, `${path}: Hide everywhere asks no confirmation`);
  }
});

test("the agent ids of interface.frontend exist, follow the action id pattern and sit on their controls", () => {
  const ids = ["sb-gallery-kind-hidden", "sb-viewer-note", "sb-viewer-note-save", "sb-viewer-note-undo", "sb-viewer-note-reload", "sb-viewer-hide", "sb-viewer-unhide", "sb-viewer-hide-undo"];
  const declared = [...Object.values(SB_IDS), ...GALLERY_KINDS.map((entry) => entry.actionId)];
  for (const id of ids) {
    assert.ok(declared.includes(id), id);
    assert.match(id, AGENT_ACTION_ID_PATTERN);
  }
  assert.deepEqual(GALLERY_KINDS.at(-1), { kind: "hidden", label: "Hidden", mediaType: "hidden", actionId: "sb-gallery-kind-hidden" });
  const editor = read("src", "features", "sourcebook", "NoteEditor.tsx");
  assert.match(editor, /aria-label="Note"[\s\S]{0,400}data-agent-action-id=\{SB_IDS\.viewerNote\}\s+data-agent-effect-class="reversible_state_change"\s+data-agent-input-kind="text"/);
  assert.match(editor, /NOTE_SAVE_DELAY_MS = 1_000/);
  const tile = read("src", "features", "sourcebook", "GalleryTile.tsx");
  assert.match(tile, /data-has-note=\{hasNote \? "true" : undefined\}/);
  assert.match(tile, /className="sb-tile-note"[^>]*aria-label="Has a note"/);
  const viewer = read("src", "features", "sourcebook", "Viewer.tsx");
  assert.match(viewer, /Hidden everywhere\. <button[^>]*data-agent-action-id=\{SB_IDS\.viewerHideUndo\}/);
  assert.match(viewer, /<NoteEditor key=\{item\.id\}/);
});

test("the manual has one plain-text 'Notes and hide' topic with the contract's content; the gallery topic says All is pictures and videos", () => {
  assert.equal(topic("Notes and hide").length, 1);
  const body: string = topic("Notes and hide")[0].body;
  for (const needle of ["Saved", "Changed elsewhere", "Undo", "Reload", "Hide everywhere", "Hidden kind", "Show again", "The Media Library page still shows hidden items", "safety copy", "Options > Sourcebook > Storage", "Move folder…", "Use default folder", "same disk", "sourcebook.note.set", "sourcebook.item.hidden.set", "operation_id", "expected_rev", "sb-viewer-note", "sb-viewer-hide-undo", "data-has-note", "Find also searches note words"]) {
    assert.ok(body.includes(needle), needle);
  }
  assert.doesNotMatch(body, /<\/?(?:p|br|div|span|a|b|i|em|strong|ul|ol|li|code|h\d)\b[^>]*>|\*\*|^#|\]\(/m, "plain text, no HTML or Markdown");
  const gallery: string = topic("Sourcebook: gallery")[0].body;
  assert.match(gallery, /All \(pictures and videos; audio, subtitle and other files are left out\)/);
  assert.match(gallery, /N\+ items/);
  assert.match(gallery, /sb-gallery-kind-hidden/);
  assert.doesNotMatch(gallery, /audio and subtitle files included/);
  const help = read("src", "features", "sourcebook", "SourcebookHelp.tsx");
  assert.match(help, /NOTES_HELP_TITLE = "Notes and hide"/);
});

test("Options shows the Sourcebook safety-copy folder in its module, registered and without agent action ids", () => {
  const options = read("src", "pages", "OptionsPage.tsx");
  const start = options.indexOf('data-setting-id="diagnostics.sourcebook-data-root"');
  const tileCache = options.indexOf('data-setting-id="diagnostics.tile-cache-root"');
  const sourcebook = options.indexOf('{activeModule === "sourcebook" ? (');
  const diagnostics = options.indexOf('{activeModule === "diagnostics" ? (');
  assert.ok(sourcebook >= 0 && start > sourcebook && start < diagnostics && tileCache > diagnostics, "safety copy belongs to Sourcebook; tile cache stays in Diagnostics");
  const section = options.slice(start, options.indexOf("</section>", start));
  for (const text of ["Sourcebook storage folder", "Move folder…", "Use default folder", "SAME_VOLUME_TEXT", "dataDirSavesText"]) assert.ok(section.includes(text), text);
  assert.doesNotMatch(section, /data-agent-action-id/);
  for (const command of ["sourcebook_data_dir_set", "sourcebook_data_dir_use_default", "sourcebook_data_dir_status"]) assert.match(options, new RegExp(`"${command}"`));
  assert.match(options, /invoke<SourcebookDataDirStatus>\("sourcebook_data_dir_set", \{ path: selected, createIfMissing: true \}\)/);
  const registry = read("src", "lib", "optionsSettingsRegistry.ts");
  assert.match(registry, /id: "diagnostics\.sourcebook-data-root"[^\n]*persistence: \{ source: "tauri_command", adapter: "sourcebook_data_root", key: "sourcebook_data_dir_status"/);
});
