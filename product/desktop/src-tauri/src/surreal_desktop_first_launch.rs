use std::{fs, path::{Path, PathBuf}, process::Stdio, time::Duration};

use voxvulgi_engine::{
    cmd, paths::AppPaths, surreal_desktop_localization::localization_profile_file,
    surreal_desktop_runtime::{DesktopSurrealRuntime, NativeProfileSeed},
};

const MIGRATION_PROGRAM: &[(&str, &[u8])] = &[
    ("surreal_first_launch.py", include_bytes!("../../../engine/resources/tooling/surreal_first_launch.py")),
    ("voxvulgi_surreal_full_transfer.py", include_bytes!("../../../engine/resources/tooling/voxvulgi_surreal_full_transfer.py")),
    ("voxvulgi_surreal_transfer_schema.py", include_bytes!("../../../engine/resources/tooling/voxvulgi_surreal_transfer_schema.py")),
    ("voxvulgi_surreal_migration_server.py", include_bytes!("../../../engine/resources/tooling/voxvulgi_surreal_migration_server.py")),
];

pub(super) fn start(paths: &AppPaths) -> Result<DesktopSurrealRuntime, String> {
    let cli = paths.tools_dir().join("surrealdb/surreal.exe");
    let cli = localization_profile_file(paths, &cli.to_string_lossy())
        .map_err(|error| format!("Pinned SurrealDB tool unavailable: {error}"))?;
    DesktopSurrealRuntime::start_with_migration(&paths.base_dir, &cli, |profile, cli| {
        let python = localization_profile_file(paths, &paths.python_portable_python_exe().to_string_lossy())
            .map_err(|error| format!("Portable Python unavailable for SQLite migration: {error}"))?;
        run_migration(profile, cli, &python, false, || false)
    })
}

pub(super) fn start_installed(
    paths: &AppPaths,
    cli: &Path,
    canceled: impl Fn() -> bool,
) -> Result<DesktopSurrealRuntime, String> {
    if canceled() {
        return Err("SQLite migration canceled".into());
    }
    DesktopSurrealRuntime::start_installed_with_migration(
        &paths.base_dir,
        cli,
        || clean_profile_seed(paths),
        |profile, cli| {
            let python = installed_python(paths)
                .map_err(|error| format!("Portable Python unavailable for SQLite migration: {error}"))?;
            run_migration(profile, cli, &python, true, &canceled)?;
            if canceled() {
                return Err("SQLite migration canceled".into());
            }
            Ok(())
        },
    )
}

/// Called only for a profile that has never held a database (a clean installation): the engine
/// creates its SurrealDB store natively, with the tables, indexes, settings rows and default
/// video library an empty migrated profile has. No SQLite file is created or read. Any trace of
/// an earlier database, backup, or SurrealDB store sends the profile down the migration instead.
fn clean_profile_seed(paths: &AppPaths) -> Result<NativeProfileSeed, String> {
    let failed = |error: String| format!("Could not initialize a new profile: {error}");
    paths.ensure_dirs().map_err(|error| failed(error.to_string()))?;
    NativeProfileSeed::for_paths(paths).map_err(failed)
}

fn installed_python(paths: &AppPaths) -> Result<PathBuf, String> {
    let generation = AppPaths::new(paths.runtime_generation_root().to_path_buf());
    localization_profile_file(&generation, &paths.python_portable_python_exe().to_string_lossy())
}

fn run_migration(
    profile: &Path,
    cli: &Path,
    python: &Path,
    installed: bool,
    canceled: impl Fn() -> bool,
) -> Result<(), String> {
    let program = profile.join(format!("surreal_migration_program_{}", uuid::Uuid::new_v4().simple()));
    fs::create_dir(&program).map_err(|error| format!("Could not stage the migration program: {error}"))?;
    let result = (|| {
        for (name, contents) in MIGRATION_PROGRAM {
            fs::write(program.join(name), contents)
                .map_err(|error| format!("Could not stage the migration program: {error}"))?;
        }
        let mut command = cmd::command(python);
        command.args(["-I", "-B", "-u"]).arg(program.join("surreal_first_launch.py"))
            .arg("--profile").arg(profile).arg("--surreal-cli").arg(cli)
            .current_dir(profile).stdin(Stdio::null());
        if installed {
            command.arg("--installed-migration");
        }
        let output = cmd::run_owned_output(&mut command, Duration::from_secs(3600), canceled)
            .map_err(|error| format!("Could not complete the SQLite migration: {error}"))?;
        let progress = String::from_utf8_lossy(&output.stdout);
        if let Some(last) = progress.lines().last() {
            eprintln!("SQLite migration: {last}");
        }
        if !output.status.success() {
            let diagnostic = String::from_utf8_lossy(&output.stderr);
            let reason = diagnostic.lines().rev().find(|line| !line.trim().is_empty())
                .unwrap_or("No migration diagnostic was returned");
            return Err(format!("SQLite migration failed: {}", reason.chars().take(400).collect::<String>()));
        }
        Ok(())
    })();
    for (name, _) in MIGRATION_PROGRAM {
        let _ = fs::remove_file(program.join(name));
    }
    let _ = fs::remove_file(program.join("progress.jsonl"));
    let _ = fs::remove_dir(&program);
    result
}
