import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";

const desktopRoot = path.resolve(import.meta.dirname, "..");
const repoRoot = path.resolve(desktopRoot, "..", "..");
const read = (...parts: string[]) => fs.readFileSync(path.join(repoRoot, ...parts), "utf8");
const exists = (...parts: string[]) => fs.existsSync(path.join(repoRoot, ...parts));

function rustSources(dir: string): string[] {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) return rustSources(full);
    return entry.name.endsWith(".rs") ? [full] : [];
  });
}

test("WP-0354: SurrealDB is the only build and no SQLite runtime module remains", () => {
  const engineToml = read("product", "engine", "Cargo.toml");
  const desktopToml = read("product", "desktop", "src-tauri", "Cargo.toml");
  const libraryQueryToml = read("product", "library-query", "Cargo.toml");
  for (const manifest of [engineToml, desktopToml, libraryQueryToml]) {
    assert.doesNotMatch(manifest, /surreal_only|surreal_desktop_build|surreal_trial_build/);
  }
  assert.doesNotMatch(libraryQueryToml, /rusqlite|sqlite/);
  assert.equal(exists("product", "desktop", "src-tauri", "tauri.surreal.conf.json"), false);
  assert.match(read("product", "desktop", "src-tauri", "tauri.conf.json"), /"runtime\/surrealdb\/surreal\.exe"/);

  const engineSrc = path.join(repoRoot, "product", "engine", "src");
  for (const gone of ["db.rs", "database_runtime.rs", "jobs_sqlite.rs", "library_sqlite.rs", "subscriptions_sqlite.rs", "library_query.rs"]) {
    assert.equal(fs.existsSync(path.join(engineSrc, gone)), false, `${gone} must stay deleted`);
  }
  const sqliteChildren = rustSources(engineSrc).filter((file) => file.endsWith("_sqlite.rs"));
  assert.deepEqual(sqliteChildren, []);
  for (const file of [...rustSources(engineSrc), ...rustSources(path.join(desktopRoot, "src-tauri", "src"))]) {
    assert.doesNotMatch(fs.readFileSync(file, "utf8"), /feature\s*=\s*"surreal_(only|desktop_build|trial_build)"/, file);
  }
});

test("WP-0354: no crate depends on rusqlite and the 4K Video Downloader importer is gone", () => {
  for (const crate of [["product", "engine"], ["product", "desktop", "src-tauri"], ["product", "library-query"]]) {
    assert.doesNotMatch(read(...crate, "Cargo.toml"), /rusqlite|sqlite/i, `${crate.join("/")}/Cargo.toml`);
    assert.doesNotMatch(read(...crate, "Cargo.lock"), /name = "(rusqlite|libsqlite3-sys)"/, `${crate.join("/")}/Cargo.lock`);
  }
  assert.equal(exists("product", "engine", "src", "fourkvdp_reader.rs"), false);
  const handlers = read("product", "desktop", "src-tauri", "src", "surreal_desktop_mode.rs");
  assert.doesNotMatch(handlers, /import_4kvdp|identity_enrich_4kvdp|legacy_archive_analyze/);
  const options = read("product", "desktop", "src", "pages", "OptionsPage.tsx");
  assert.doesNotMatch(options, /4K Video Downloader|import_4kvdp|legacy_archive_analyze|sqlitePath/);
  assert.match(options, /invoke<any>\("youtube_subscriptions_import_existing_downloads"/, "adding existing downloads stays");
});

test("WP-0354: the governed build needs no flavour flag and checks the staged SurrealDB server", () => {
  const build = read("governance", "scripts", "build_desktop_target.ps1");
  assert.match(build, /stage_surrealdb_runtime\.ps1/);
  assert.doesNotMatch(build, /surreal_desktop_build|tauri\.surreal\.conf/);
  assert.match(build, /Actual desktop builds require -ExpectedVersion/);
  // The published folder is launchable: the pinned server is copied beside desktop.exe and its
  // hash is read back against the pin compiled into the engine.
  const publish = build.slice(build.indexOf("Publishing app deliverables from the reusable compiler cache"));
  assert.match(publish, /Join-Path \$publishedReleaseDir 'runtime\\surrealdb'/);
  assert.match(publish, /\$publishedSurrealHash -ne \$surrealPin/);
  assert.match(publish, /const PIN_SHA256/);
});

test("WP-0354: Diagnostics shows the SurrealDB store folder and no SQLite runtime panel", () => {
  const diagnostics = read("product", "desktop", "src", "pages", "DiagnosticsPage.tsx");
  const coordinator = read("product", "desktop", "src", "lib", "diagnosticsDemandCoordinator.ts");
  const manual = JSON.parse(read("product", "desktop", "src", "lib", "agentManual.json"));
  const commands = read("product", "desktop", "src-tauri", "src", "surreal_desktop_commands_diagnostics.rs");
  const handlers = read("product", "desktop", "src-tauri", "src", "surreal_desktop_mode.rs");

  for (const source of [diagnostics, coordinator, commands, handlers]) {
    assert.doesNotMatch(source, /database_runtime_status|database_checkpoint_passive/);
  }
  assert.doesNotMatch(diagnostics, /WAL checkpoint|passive checkpoint|SQLite access service/i);
  assert.match(diagnostics, /Database folder \(SurrealDB store\)/);
  assert.match(diagnostics, /\{info\?\.db_path \?\? "-"\}/);
  assert.match(commands, /db_path: diagnostics_store_dir\(paths\)/);
  assert.equal(
    manual.commands.some((command: { name: string }) => command.name === "database.runtime_status"),
    false,
    "the agent manual must not offer a command the SurrealDB bridge does not have",
  );
});

test("WP-0354: the external watcher measures the SurrealDB store and opens no database", () => {
  const governance = read("governance", "scripts", "vv_watch.ps1");
  const shipped = read("product", "desktop", "src-tauri", "watcher", "vv_watch.ps1");
  assert.equal(shipped, governance, "the shipped watcher must be the governance watcher");
  assert.doesNotMatch(governance, /sqlite/i);
  assert.match(governance, /return \(Join-Path \$AppDir "surrealkv"\)/);
  assert.match(governance, /function Get-ConfiguredStorageRoots/);
  assert.match(governance, /ElapsedMilliseconds -ge 1500/);
});

test("WP-0354: an older data folder is refused with the 0.1.207 instruction before migration", () => {
  const runtime = read("product", "engine", "src", "surreal_desktop_runtime.rs");
  assert.match(runtime, /const MIGRATABLE_SQLITE_SCHEMA: u32 = 68;/);
  assert.match(runtime, /const LAST_SQLITE_VOXVULGI_VERSION: &str = "0\.1\.207";/);
  const migrating = runtime.slice(runtime.indexOf("fn start_migrating("), runtime.indexOf("fn start_verified("));
  assert.ok(
    migrating.indexOf("sqlite_precursor_for_migration(&profile, installed)?") >= 0 &&
      migrating.indexOf("sqlite_precursor_for_migration(&profile, installed)?") < migrating.indexOf("migrate(&profile, &cli)?"),
    "the schema check must run before the migrator",
  );
  const migrator = read("product", "engine", "resources", "tooling", "voxvulgi_surreal_full_transfer.py");
  assert.match(migrator, /^SQLITE_SCHEMA_VERSION = 68$/m, "the Rust check and the migrator must agree on the schema");
});
