import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import test from "node:test";
import assert from "node:assert/strict";
import { readDesktopBackendSource, readEngineSource } from "./support/desktopBackendSource.ts";
const desktopBackend = readDesktopBackendSource();

const desktopRoot = fileURLToPath(new URL("..", import.meta.url));
const repoRoot = join(desktopRoot, "..", "..");
const paths = readFileSync(join(repoRoot, "product", "engine", "src", "paths.rs"), "utf8");
const tools = readFileSync(join(repoRoot, "product", "engine", "src", "tools.rs"), "utf8");
const downloadEngines = readFileSync(
  join(repoRoot, "product", "engine", "src", "download_engines.rs"),
  "utf8",
);
const jobs = readEngineSource();
const desktop = readDesktopBackendSource();
const diagnostics = readFileSync(join(desktopRoot, "src", "pages", "DiagnosticsPage.tsx"), "utf8");
const buildTarget = readFileSync(join(repoRoot, "governance", "scripts", "build_desktop_target.ps1"), "utf8");
const packageJson = readFileSync(join(desktopRoot, "package.json"), "utf8");
const buildTargetPaths = readFileSync(join(repoRoot, "governance", "scripts", "desktop_build_target_paths.ps1"), "utf8");

test("installed app separates roaming user data from LocalAppData managed runtime", () => {
  assert.match(desktopBackend, /let installed_local_data = app\.path\(\)\.app_local_data_dir\(\)\?;/);
  assert.match(desktopBackend, /let runtime = local_data\.join\("runtime"\);/);
  assert.match(desktopBackend, /AppPaths::installed\(/);
  assert.match(paths, /runtime_root\.join\("current\.json"\)/);
  assert.match(paths, /join\("generations"\)/);
  assert.match(paths, /selected managed runtime manifest hash mismatch/);
  assert.match(paths, /previous\.json/);
  assert.match(paths, /persistence::atomic_write_bytes\(&current/);
  assert.match(paths, /python_portable_dir[\s\S]{0,180}managed_offline\(\)[\s\S]{0,80}"runtime_main"/);
});

test("managed runtime fails closed instead of using PATH or in-app repair", () => {
  assert.match(paths, /if path\.exists\(\) \|\| self\.managed_offline\(\)/);
  assert.match(
    downloadEngines,
    /fn packaged_executable\(paths: &AppPaths\)[\s\S]{0,160}paths\.tools_dir\(\)\.join\("yt-dlp"\)\.join\("yt-dlp"\)/,
  );
  assert.doesNotMatch(downloadEngines, /PathBuf::from\("yt-dlp(?:\.exe)?"\)/);
  assert.match(tools, /installer-managed offline runtime; install a qualified runtime generation instead/);
  assert.match(tools, /if paths\.managed_offline\(\) \{\s*return None;\s*\}/);
  assert.match(
    jobs,
    /let selected_result = if protected_youtube \{[\s\S]{0,260}download_engines::resolve_selected_engine\(paths\)/,
  );
  assert.match(jobs, /unverified PATH\/Python fallbacks are disabled/);
  // WP-0354 R4: startup offline-bundle hydration is back (startup_background.rs); a managed
  // offline runtime is never repaired or rehydrated by it.
  assert.match(desktopBackend, /fn apply_offline_bundle_if_present/);
  assert.match(desktopBackend, /if paths\.managed_offline\(\) \{\s*return Ok\(\(\)\);\s*\}/);
});

test("headless verification refuses production app data and runtime provenance is visible", () => {
  assert.match(desktop, /is required for --agent-headless; refusing the production app-data root/);
  assert.match(desktop, /must not resolve to the production app-data root/);
  // WP-0354: the SQLite desktop's hidden launch redirected user data only and read the managed
  // runtime from the installed LocalAppData generation ("immutable installed input"). The
  // SurrealDB desktop's hidden launches never touch installed data at all: the isolated profile
  // may not overlap the installed roaming or local app data, the installed-profile proof takes
  // its runtime from inside the copy and refuses one that resolves outside it, and
  // `--agent-headless` uses plain profile paths. The installed runtime stays untouched either way.
  assert.match(
    desktop,
    /for protected in \[installed_data, installed_local_data\] \{[\s\S]{0,600}if overlaps\(&profile, &protected\) \{\s*return Err\("Migration profile overlaps installed application data"\.into\(\)\);/,
  );
  assert.match(desktop, /let local_data = profile\.join\("installed_local_app_data"\);\s*Ok\(\(profile, local_data\)\)/);
  assert.match(
    desktop,
    /let paths = if startup\.installed\(\) \{\s*let runtime = local_data\.join\("runtime"\);\s*if startup == Startup::InstalledProof && runtime\.exists\(\)\s*&& runtime\.canonicalize\(\)\.is_ok_and\(\|path\| !path\.starts_with\(&profile\)\)\s*\{\s*fail_app_dirs\("Installed-profile proof runtime resolves outside the copy"\.into\(\)\);\s*return;\s*\}[\s\S]{0,400}match AppPaths::installed\(profile\.clone\(\), runtime\.clone\(\), &version\) \{[\s\S]{0,600}\}\s*\} else \{ Ok\(AppPaths::new\(profile\.clone\(\)\)\) \};/,
  );
  assert.match(
    desktop,
    /fn validate_proof_paths\([\s\S]{0,400}"Installed-profile proof path resolves outside the copy"[\s\S]{0,200}for dir in \[paths\.runtime_root\(\), paths\.runtime_generation_root\(\), paths\.config_dir\(\)\.as_path\(\)\]/,
  );
  assert.doesNotMatch(desktop, /let runtime_root = if cli_agent_headless/);
  assert.match(desktop, /"runtime": state\.runtime/);
  assert.match(paths, /ManagedOfflineInvalid/);
  assert.match(diagnostics, /<h2>Data and runtime<\/h2>/);
  assert.match(diagnostics, /Selected generation/);
  assert.match(diagnostics, /Dependency fallback/);
  // WP-0354: an installed launch whose managed runtime fails verification still starts, on
  // `AppPaths::invalid_managed` (mode ManagedOfflineInvalid, status "invalid: <reason>"), so
  // Diagnostics > Data and runtime shows why and nothing falls back to PATH tools. Only the
  // visible installed launch does this; a hidden proof launch is refused with the same reason.
  assert.match(
    desktop,
    /Err\(error\) if startup == Startup::Installed => \{[\s\S]{0,160}Ok\(AppPaths::invalid_managed\(profile\.clone\(\), runtime, error\)\)\s*\}\s*result => result,/,
    "an installed launch with an invalid managed runtime must stay managed, fail closed and show its provenance",
  );
});

test("invalid stale release entrypoint remains absent", () => {
  assert.equal(
    existsSync(
      join(
        repoRoot,
        "offline-installer-runtime",
        "scripts",
        "build_offline_release_fast.ps1",
      ),
    ),
    false,
  );
});

test("desktop and installer builds cannot mutate release identity", () => {
  assert.match(buildTarget, /\[string\]\$ExpectedVersion/);
  assert.match(buildTarget, /Actual desktop builds require -ExpectedVersion <already-assigned-version>/);
  assert.match(buildTarget, /Version retained: \$nextVersion/);
  assert.match(buildTarget, /Verifying release identity remained unchanged/);
  assert.match(buildTarget, /Desktop build mutated protected release identity input/);
  assert.match(buildTarget, /governance\\release\\BUILD_CHANGELOG\.md/);
  assert.doesNotMatch(buildTarget, /function Bump-PatchVersion/);
  assert.doesNotMatch(buildTarget, /function Set-JsonVersion/);
  assert.doesNotMatch(buildTarget, /function Set-CargoPackageVersion/);
  assert.doesNotMatch(buildTarget, /Append-BuildChangelogEntry/);
});

test("core-only desktop builds are independent of offline payload construction", () => {
  assert.match(buildTarget, /\[switch\]\$CoreOnly/);
  assert.match(buildTarget, /if \(\$CoreOnly\) \{[\s\S]{0,300}external managed runtime/);
  assert.match(buildTarget, /No dependency pack is built, bundled, refreshed, installed, or certified/);
  assert.match(buildTarget, /-CoreOnly builds the desktop app against an external managed runtime and cannot be combined with offline-payload or pack-warmup flags/);
  assert.match(packageJson, /"build:desktop:target:core-only"/);
  assert.match(buildTargetPaths, /CargoCacheDir = Join-Path \$buildRoot 'cargo_cache'/);
  assert.match(buildTarget, /\$env:CARGO_TARGET_DIR = \$cargoCacheDir/);
  assert.doesNotMatch(buildTarget, /\$env:CARGO_TARGET_DIR = \$currentDir/);
  assert.match(buildTarget, /Rebasing copied compiler cache build-script outputs to the stable cache path/);
  assert.match(buildTarget, /\.voxvulgi_cache_root\.txt/);
  assert.match(buildTarget, /Publishing app deliverables from the reusable compiler cache/);
  assert.ok(
    buildTarget.indexOf('Step "Publishing app deliverables from the reusable compiler cache"') <
      buildTarget.indexOf('Step "Verifying release identity remained unchanged"'),
  );
  assert.ok(
    buildTarget.indexOf('Step "Publishing app deliverables from the reusable compiler cache"') <
      buildTarget.indexOf('Step "Binding published Current generation to release ownership marker"'),
  );
});
