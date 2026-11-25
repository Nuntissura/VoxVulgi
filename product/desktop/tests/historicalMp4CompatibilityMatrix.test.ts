import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { readDesktopBackendSource, readEngineSource } from "./support/desktopBackendSource.ts";
const desktopBackend = readDesktopBackendSource();

const desktopRoot = fileURLToPath(new URL("..", import.meta.url));
const repoRoot = join(desktopRoot, "..", "..");
const library = readEngineSource();
const subscriptions = readFileSync(
  join(repoRoot, "product", "engine", "src", "subscriptions.rs"),
  "utf8",
);
const rebind = readEngineSource();
const bridge = readDesktopBackendSource();
const shellPaths = readFileSync(join(desktopRoot, "src-tauri", "src", "shell_paths.rs"), "utf8");

test("historical MP4 compatibility matrix stays exhaustive while new outputs are MKV", async (t) => {
  await t.test("import and scan", () => {
    // WP-0354: the SQLite scan predicate (lower(media_path) LIKE '%.mp4') is gone with the SQLite
    // library; the existing-download scan still accepts .mp4 files.
    assert.match(subscriptions, /"mp4"/);
    assert.match(subscriptions, /fn collect_media_files/);
  });

  await t.test("open and reveal", () => {
    assert.match(desktopBackend, /async fn shell_open_path[\s\S]{0,250}shell_paths::ShellAction::Open/);
    assert.match(desktopBackend, /async fn shell_reveal_path[\s\S]{0,250}shell_paths::ShellAction::Reveal/);
    assert.match(shellPaths, /fn dispatch[\s\S]{0,500}resolve_shell_alias/);
    assert.doesNotMatch(shellPaths, /extension\(\)[\s\S]{0,120}mkv/);
  });

  await t.test("availability and item status", () => {
    assert.match(library, /pub fn resolve_media_path/);
    assert.match(library, /observe_media_path_fresh/);
    // WP-0354: `build_item_outputs` (lib.rs) resolved the stored source path with
    // `library::resolve_media_path`. The item status command now builds its answer in
    // `copied_localization_outputs`, which resolves the stored source path through
    // `localization_media_input`: the active drive aliases, a regular-file check, and no test on
    // the container extension, so a historical .mp4 source stays available.
    assert.match(
      desktopBackend,
      /async fn item_outputs\([\s\S]{0,500}copied_localization_outputs\(store, &paths, &\[id\.trim\(\)\.to_owned\(\)\]\)/,
    );
    assert.match(
      desktopBackend,
      /fn copied_localization_outputs\([\s\S]{0,1500}if !outputs\.source_media_exists \{\s*if let Some\(media\) = stored_media\.and_then\(\|stored\| localization_media_input\(paths, &stored\)\.ok\(\)\) \{[\s\S]{0,160}outputs\.source_media_exists = true;/,
    );
    const mediaInputStart = library.indexOf("pub fn localization_media_input(");
    const mediaInputEnd = library.indexOf("pub fn localization_preview_profile_path(", mediaInputStart);
    assert.ok(mediaInputStart >= 0 && mediaInputEnd > mediaInputStart, "localization_media_input must exist");
    const mediaInput = library.slice(mediaInputStart, mediaInputEnd);
    assert.match(mediaInput, /crate::root_rebind::resolve_active_alias_path\(paths, stored, false\)/);
    assert.match(mediaInput, /Ok\(metadata\) if metadata\.is_file\(\) => Ok\(resolved\)/);
    assert.doesNotMatch(mediaInput, /extension\(\)|mkv|mp4/);
  });

  await t.test("dedupe and repair", () => {
    assert.match(library, /media_source_identity/);
    // WP-0354: the three fixture names asserted here belonged to SQLite library tests that were
    // deleted with library_sqlite.rs; the repair path itself is asserted on the SurrealDB store.
    assert.match(library, /UPDATE \$repair_item SET source_type=\$item\.source_type/);
    assert.match(library, /fn repair_decision/);
  });

  await t.test("migration and root aliasing preserve historical database identity", () => {
    assert.match(rebind, /historical_library_path_matches/);
    assert.match(rebind, /without_rewriting_historical_library_paths/);
    assert.doesNotMatch(rebind, /UPDATE library_item SET media_path/);
  });

  await t.test("subscription import and matching", () => {
    assert.match(subscriptions, /normalize_import_match_path\(r"\\\\\?\\UNC\\MediaNas\\Videos\\Clip\.mp4"\)/);
    assert.match(subscriptions, /ChannelName - dQw4w9WgXcQ\.mp4/);
  });

  await t.test("historical source export is probed then remuxed to a managed MKV", () => {
    assert.match(desktopBackend, /async fn item_export_source_media[\s\S]{0,500}store\.desktop_export_source_mkv\(&paths, &item_id, &out_path\)/);
    const exporter = readFileSync(join(repoRoot, "product", "engine", "src", "surreal_desktop_export.rs"), "utf8");
    assert.match(exporter, /pub fn desktop_export_source_mkv\([\s\S]{0,300}localization_media_input\(paths, &source\)\?;\s*export_mkv\(paths, &source, output\)/);
    assert.match(exporter, /fn export_mkv\([\s\S]{0,400}export_destination\(paths, output, "mkv"\)/);
    assert.match(exporter, /jobs::export_isolated_managed_video_as_mkv\(paths, source, &destination\)/);
    assert.doesNotMatch(desktopBackend + exporter, /copy\(&source_path,\s*&destination/);
  });
});
