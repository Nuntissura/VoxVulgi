import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import test from "node:test";
import assert from "node:assert/strict";
import { readEngineSource } from "./support/desktopBackendSource.ts";

const desktopRoot = fileURLToPath(new URL("..", import.meta.url));
const app = readFileSync(join(desktopRoot, "src", "App.tsx"), "utf8");
const editor = readFileSync(join(desktopRoot, "src", "pages", "SubtitleEditorPage.tsx"), "utf8");
const jobs = readEngineSource();

test("WP-0214 keeps the default Localization home setup-first and output-root linked", () => {
  assert.match(app, /safeLocalStorageGet\(LOCALIZATION_HOME_LEGACY_KEY\) !== "1"/);
  assert.match(app, /<section className="loc-setup-workbench" aria-label="Localization setup">/);
  assert.match(app, /<span>Source language<\/span>/);
  assert.match(app, /<span>Subtitles<\/span>[\s\S]{0,500}<span>Dub<\/span>/);
  assert.match(app, /currentExportDir \|\| localizationRootDir/);
  assert.match(app, /Change in Options/);
  assert.match(app, /Start localization[\s\S]{0,500}>\s*Stop\s*</);
  assert.match(app, /aria-label=\{`Progress \$\{currentProgressPct\}%`\}/);
  // WP-0354: the home's "Successful localization jobs / Latest usable outputs" section was
  // replaced in the WP-0340/0341 rework by the complete workspace list under the same
  // `loc-setup-history` section: every localization file with its real subtitle and dub output
  // state and the output-folder actions.
  assert.match(app, /<section className="loc-setup-history" aria-label="Localization workspace outputs">/);
  assert.match(app, /Localization files and outputs/);
  const outputs = app.slice(
    app.indexOf('aria-label="Localization workspace outputs"'),
    app.indexOf('<details className="loc-setup-recent-drawer"'),
  );
  assert.match(outputs, /<LocalizationWorkspaceList<HomeLibraryItem>[\s\S]{0,200}label="All localization files and outputs"/);
  assert.match(outputs, /const exportDir = localizationExportDirForItem\(localizationRootDir, item\);/);
  assert.match(outputs, /subtitlePath \? "Subtitles available" : "No subtitle output"/);
  assert.match(outputs, /dubPath \? "Dub available" : "No dub output"/);
  assert.match(outputs, /openLocalizationPath\("Localization folder", workFolder, "reveal"\)/);
  assert.match(outputs, /openLocalizationPath\("Subtitle file", subtitlePath, "reveal"\)/);
  assert.match(outputs, /openLocalizationPath\("Dub preview", dubPath\)/);
});

test("WP-0214 persists one source-copy preference and the editor consumes it", () => {
  const storageKey = "voxvulgi.v1.editor.export_include_source_copy";
  assert.match(app, new RegExp(storageKey.replace(/\./g, "\\.")));
  assert.match(app, /safeLocalStorageSet\(LOCALIZATION_INCLUDE_SOURCE_COPY_KEY, includeSourceCopy \? "1" : "0"\)/);
  assert.match(app, /Include source copy in output folder/);
  assert.match(editor, new RegExp(storageKey.replace(/\./g, "\\.")));
  assert.match(editor, /export_source_copy: exportIncludeSourceCopy/);
  assert.match(editor, /if \(exportIncludeSourceCopy\)[\s\S]{0,500}item_export_source_media/);
});

test("WP-0214 preserves language-marked exports and the subtitle-only stop gate", () => {
  assert.match(app, /\.source\.mkv/);
  assert.match(app, /\.sub-en\.srt/);
  assert.match(app, /\.dub-en\.mkv/);
  assert.match(editor, /`\$\{sourceBaseStem\}\.sub-en\.srt`/);
  assert.match(editor, /`\$\{sourceBaseStem\}\.sub-en\.vtt`/);
  assert.match(editor, /`\$\{sourceBaseStem\}\.dub-en\.\$\{dubExt\}`/);
  // WP-0354: the SQLite `enqueue_localization_run_v1` gate is now the stage decision of the
  // SurrealDB run (surreal_desktop_localization_run.rs). Once the newest track is the English
  // translation, a subtitles-only request is done before any speaker, voice or dub stage is chosen.
  const stageStart = jobs.indexOf("fn desktop_next_localization_track(");
  const stageEnd = jobs.indexOf("fn desktop_next_run_stage(", stageStart);
  assert.ok(stageStart >= 0 && stageEnd > stageStart, "the Localization stage decision must exist");
  const stage = jobs.slice(stageStart, stageEnd);
  assert.match(jobs, /fn english_translation\(track: &SubtitleTrackRow\) -> bool \{\s*track\.kind == "translated" && normalize_lang_tag\(Some\(&track\.lang\)\)\.as_deref\(\) == Some\("eng"\)/);
  assert.match(
    stage,
    /if !english_translation\(track\) \{ return Ok\(NextStage::Translate\(track\.id\.clone\(\)\)\); \}\s*if request\.output_mode\.as_deref\(\) == Some\("subtitles"\) \{ return Ok\(NextStage::Done\("subtitles"\)\); \}/,
  );
  const stopGate = stage.indexOf('return Ok(NextStage::Done("subtitles"));');
  for (const dubbingStage of ["NextStage::Diarize(", "NextStage::VoiceReferences {", "NextStage::VoicePlan(", "NextStage::Dub("]) {
    assert.ok(stage.indexOf(dubbingStage) > stopGate, `${dubbingStage} must only be reachable after the subtitles-only stop gate`);
  }
  // WP-0354: the note "English subtitles are ready; no dubbing stages were requested." is now
  // "English subtitles are ready."; a finished decision queues no job and ends the run as succeeded.
  assert.match(jobs, /NextStage::Done\(_\) => \{ notes\.push\("English subtitles are ready\."\.into\(\)\); Vec::new\(\) \}/);
  assert.match(jobs, /Ok\(NextStage::Done\(_\)\) => self\.finish_desktop_localization_run\(&run, "succeeded", None\)\?/);
  assert.match(jobs, /NextStage::Done\(_\) \| NextStage::VoicePlan\(_\) => Err\("Localization stage does not queue work"\.into\(\)\)/);
});
