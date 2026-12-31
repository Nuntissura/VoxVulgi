use crate::{
    journal_service::{data_root, plain, sha256_file, PRIMARY_FOLDER},
    Host,
};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use voxvulgi_kernel::{store_ext::read_last, SbError};

fn io(error: std::io::Error) -> SbError {
    plain(format!("Sourcebook storage: {error}"))
}

fn check_path(path: &Path) -> Result<fs::Metadata, SbError> {
    let m = fs::symlink_metadata(path).map_err(io)?;
    #[cfg(windows)]
    let linked = std::os::windows::fs::MetadataExt::file_attributes(&m) & 0x400 != 0;
    #[cfg(not(windows))]
    let linked = m.is_symlink();
    if linked || !(m.is_dir() || m.is_file()) {
        return Err(plain(format!(
            "Cannot move a linked or special file: {}",
            path.display()
        )));
    }
    Ok(m)
}

fn files(
    root: &Path,
    dir: &Path,
    usage: bool,
    out: &mut Vec<(PathBuf, u64)>,
) -> Result<(), SbError> {
    for entry in fs::read_dir(dir).map_err(io)? {
        let path = entry.map_err(io)?.path();
        if dir == root {
            let name = path.file_name().unwrap().to_string_lossy();
            if name == PRIMARY_FOLDER && !usage {
                continue;
            }
            if !matches!(
                name.as_ref(),
                PRIMARY_FOLDER | "attachments" | "handoff" | ".staging"
            ) && !(matches!(name.len(), 3 | 32) && name.bytes().all(|c| c.is_ascii_hexdigit()))
            {
                continue;
            }
        }
        let m = check_path(&path)?;
        if m.is_dir() {
            files(root, &path, usage, out)?;
        } else {
            let rel = path.strip_prefix(root).unwrap();
            if !usage && rel.starts_with(".staging") {
                return Err(plain(
                    "Finish pending Sourcebook uploads before moving storage.",
                ));
            }
            out.push((rel.to_owned(), m.len()));
        }
    }
    Ok(())
}

pub(crate) fn usage(host: &Host) -> Result<Value, SbError> {
    let root = data_root(&host.paths);
    let mut entries = Vec::new();
    files(&root, &root, true, &mut entries)?;
    let free =
        voxvulgi_engine::paths::free_space_available_bounded(&[root], Duration::from_secs(3));
    Ok(
        json!({"files":entries.len(),"bytes":entries.iter().map(|x|x.1).sum::<u64>(),"free_bytes":free.first().copied().flatten()}),
    )
}

fn copy_checked(src: &Path, dst: &Path, expected: &str) -> Result<(), SbError> {
    if dst.try_exists().map_err(io)? {
        check_path(dst)?;
    } else {
        let mut input = fs::File::open(src).map_err(io)?;
        let mut output = fs::File::create_new(dst).map_err(io)?;
        if let Err(e) = std::io::copy(&mut input, &mut output).and_then(|_| output.sync_all()) {
            drop(output);
            let _ = fs::remove_file(dst);
            return Err(io(e));
        }
    }
    if sha256_file(dst).map_err(io)? != expected {
        return Err(plain(format!(
            "Different bytes at {}. The original folder remains in use.",
            dst.display()
        )));
    }
    Ok(())
}

// Sourcebook publishes captures with a no-replace hard link, including on network shares.
fn check_publication(dest: &Path) -> Result<(), SbError> {
    let path = dest.join(format!(".check_{}", crate::new_uuid()));
    let link = path.with_extension("link");
    let file = fs::File::create_new(&path).map_err(io)?;
    drop(file);
    let linked = fs::hard_link(&path, &link);
    fs::remove_file(&path).map_err(io)?;
    linked.map_err(|e| {
        plain(format!(
            "This folder cannot publish Sourcebook pictures using hard links: {e}"
        ))
    })?;
    fs::remove_file(link).map_err(io)
}

pub(crate) fn prepare(host: &Host, dest: &Path) -> Result<Vec<Value>, SbError> {
    let root = data_root(&host.paths).canonicalize().map_err(io)?;
    if dest.starts_with(&root) || root.starts_with(dest) || dest.parent().is_none() {
        return Err(plain(
            "Choose a separate Sourcebook folder outside the current folder.",
        ));
    }
    let mut entries = Vec::new();
    files(&root, &root, false, &mut entries)?;
    check_publication(dest)?;
    let mut existing = Vec::new();
    files(dest, dest, false, &mut existing)?;
    let homes = entries
        .iter()
        .map(|(p, _)| p)
        .collect::<std::collections::BTreeSet<_>>();
    if existing.iter().any(|(p, _)| !homes.contains(p)) {
        return Err(plain("This destination has other Sourcebook files. Choose an empty folder to avoid duplicate homes."));
    }
    let primary = dest.join(PRIMARY_FOLDER);
    if primary.try_exists().map_err(io)? {
        check_path(&primary)?;
        for entry in fs::read_dir(primary).map_err(io)? {
            check_path(&entry.map_err(io)?.path())?;
        }
    }
    let mut copies = BTreeMap::new();
    for (rel, _) in entries {
        let src = root.join(&rel);
        let dst = dest.join(&rel);
        let mut parent = dest.to_path_buf();
        for part in rel.parent().unwrap().components() {
            parent.push(part);
            if !parent.try_exists().map_err(io)? {
                fs::create_dir(&parent).map_err(io)?;
            }
            check_path(&parent)?;
        }
        let hash = sha256_file(&src).map_err(io)?;
        let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        if stem.len() == 64
            && stem.bytes().all(|c| c.is_ascii_hexdigit())
            && !hash.eq_ignore_ascii_case(stem)
        {
            return Err(plain(format!(
                "Sourcebook original failed its hash check: {}",
                src.display()
            )));
        }
        copy_checked(&src, &dst, &hash)?;
        copies.insert(rel, (hash, dst));
    }
    let rows: Vec<Value> = read_last(
        host.port(),
        r"
        LET $items = SELECT VALUE item_id FROM sb_item WHERE hash != NONE;
        LET $other = $items.filter(|$i| type::is_uuid($i) OR string::is_uuid($i)).map(|$i| IF type::is_uuid($i) { <string>$i } ELSE { <uuid>$i });
        SELECT <string>vv_id AS item, type::is_uuid(record::id(id)) AS uuid_key, media_path
        FROM array::concat($items, $other).map(|$i| type::record('library_item', $i)) WHERE media_path != NONE;",
        json!({}),
    )?;
    let owners: Vec<(String, String)> = read_last(
        host.port(),
        "SELECT VALUE [<string>item_id,hash] FROM sb_item WHERE hash != NONE AND hash != NULL;",
        json!({}),
    )?;
    let owners: BTreeMap<_, _> = owners.into_iter().collect();
    let mut moves = Vec::new();
    for row in rows {
        let Some(old) = row["media_path"].as_str() else {
            continue;
        };
        let Ok(rel) = Path::new(old).strip_prefix(&root) else {
            continue;
        };
        let Some((hash, dst)) = copies.get(rel) else {
            return Err(plain(format!("Missing managed image: {old}")));
        };
        if owners.get(row["item"].as_str().unwrap_or_default()) != Some(hash) {
            return Err(plain(format!("The library hash differs for {old}")));
        }
        moves.push(
            json!({"item":format!("~{}",row["item"].as_str().unwrap()),"typed":row["uuid_key"],"old":format!("~{old}"),"new":format!("~{}",dst.display())}),
        );
    }
    Ok(moves)
}

fn rebind(host: &Host, moves: &[Value], reverse: bool, token: &str) -> Result<(), SbError> {
    if moves.is_empty() {
        return Ok(());
    }
    host.port().with_engine_write_lock(&mut || {
        host.port().commit(
            r"
            FOR $m IN $moves {
                LET $key = string::slice($m.item,1);
                LET $row = type::record('library_item',IF $m.typed { <uuid>$key } ELSE { $key });
                LET $from = string::slice(IF $reverse { $m.new } ELSE { $m.old },1);
                LET $to = string::slice(IF $reverse { $m.old } ELSE { $m.new },1);
                IF $row.media_path != $from { THROW 'Sourcebook path changed during transfer' };
                UPDATE $row SET media_path = $to RETURN NONE;
                IF $row.media_path != $to { THROW 'Sourcebook path verification failed' };
            };
            UPDATE sb_meta:store SET storage_switch = $move_key RETURN NONE;",
            json!({"moves":moves,"reverse":reverse,"move_key":token}),
        )?;
        Ok(())
    })?;
    Ok(())
}

pub(crate) struct Moving<'a>(&'a AtomicBool);
impl Drop for Moving<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}
pub(crate) fn exclusive(host: &Host) -> Result<Moving<'_>, SbError> {
    if host.moving.swap(true, Ordering::SeqCst) {
        return Err(plain("Another move is in progress."));
    }
    let moving = Moving(&host.moving);
    if host.in_flight.load(Ordering::SeqCst) != 1
        || !host
            .fetch
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    {
        return Err(plain(
            "Wait for active Sourcebook work to finish before moving storage. If face analysis is running, pause it first.",
        ));
    }
    crate::fetch::capture_ready(host)?;
    Ok(moving)
}

pub(crate) fn filing_lock(host: &Host) -> Result<fs::File, SbError> {
    let (_, dir, _) = host.sorter_paths();
    fs::create_dir_all(&dir).map_err(io)?;
    let file = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("filing.lock"))
        .map_err(io)?;
    file.try_lock()
        .map_err(|_| plain("Wait for picture filing to finish."))?;
    Ok(file)
}

const PENDING: &str = "sourcebook_move.pending";
pub(crate) fn switch(host: &Host, moves: &[Value], target: Option<String>) -> Result<(), SbError> {
    use crate::journal_service::write_override;
    use std::io::Write;
    if moves.is_empty() {
        return write_override(&host.paths, target);
    }
    let pending = host.paths.config_dir().join(PENDING);
    let token = format!("move_{}", crate::new_uuid());
    let mut file = fs::File::create_new(&pending).map_err(io)?;
    file.write_all(json!([token, target]).to_string().as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(io)?;
    drop(file);
    if let Err(error) = rebind(host, moves, false, &token) {
        if !recover(host.port(), &host.paths)? {
            return Err(error);
        }
    } else if let Err(error) = write_override(&host.paths, target) {
        rebind(host, moves, true, "rolled_back")?;
        fs::remove_file(pending).map_err(io)?;
        return Err(error);
    } else {
        let _ = fs::remove_file(pending);
    }
    host.emit(
        "sourcebook_storage_moved",
        json!({"rebound":moves.len()}),
        "info",
    );
    Ok(())
}

// The transaction marker distinguishes interrupted committed moves from uncommitted copies.
pub(crate) fn recover(
    port: &dyn voxvulgi_kernel::StorePort,
    paths: &voxvulgi_engine::paths::AppPaths,
) -> Result<bool, SbError> {
    let pending = paths.config_dir().join(PENDING);
    if !pending.try_exists().map_err(io)? {
        return Ok(false);
    }
    let (token, target): (String, Option<String>) =
        serde_json::from_slice(&fs::read(&pending).map_err(io)?)
            .map_err(|e| plain(e.to_string()))?;
    let committed: bool = read_last(
        port,
        "RETURN sb_meta:store.storage_switch = $move_key;",
        json!({"move_key":token}),
    )?;
    if committed {
        crate::journal_service::write_override(paths, target)?;
    }
    fs::remove_file(pending).map_err(io)?;
    Ok(committed)
}
