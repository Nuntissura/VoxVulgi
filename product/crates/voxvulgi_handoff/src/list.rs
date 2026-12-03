//! The placement list (VV-0364-TD-025): `<handoff root>/<folder id>.json`, next to the folder so
//! Facial sees only pictures. Canonical JSON with scrape ids only (no item ids, names or paths),
//! written once at the end of the first complete run through `<folder id>.json.part` and
//! `hard_link`, never rewritten.

use crate::hash::is_scrape_id;
use crate::place::How;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListedPicture {
    pub scrape_id: String,
    #[serde(rename = "type")]
    pub file_type: String,
    pub bytes: u64,
    pub how: How,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacementList {
    pub v: u32,
    pub folder_id: String,
    pub made_at_ms: i64,
    pub pictures: Vec<ListedPicture>,
}

/// The written form: fields in code-point order so the compact serde_json bytes are the RFC 8785
/// form (keys sorted; only ASCII strings and whole numbers occur).
#[derive(Serialize)]
struct CanonicalPicture<'a> {
    bytes: u64,
    how: How,
    scrape_id: &'a str,
    #[serde(rename = "type")]
    file_type: &'a str,
}

#[derive(Serialize)]
struct CanonicalList<'a> {
    folder_id: &'a str,
    made_at_ms: i64,
    pictures: Vec<CanonicalPicture<'a>>,
    v: u32,
}

fn invalid(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_owned())
}

fn list_path(root: &Path, folder_id: &str) -> io::Result<PathBuf> {
    if !is_scrape_id(folder_id) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "a placement list is named by a 64-character folder id"));
    }
    Ok(root.join(format!("{folder_id}.json")))
}

impl PlacementList {
    /// The list of `<root>/<folder_id>.json`, or `None` when it does not exist.
    pub fn read(root: &Path, folder_id: &str) -> io::Result<Option<PlacementList>> {
        let path = list_path(root, folder_id)?;
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let list: PlacementList = serde_json::from_slice(&bytes).map_err(|e| invalid(&format!("the placement list cannot be read: {e}")))?;
        if list.folder_id != folder_id || list.v != 1 {
            return Err(invalid("the placement list names another folder or version"));
        }
        Ok(Some(list))
    }

    /// The canonical bytes of the list.
    pub fn to_canonical(&self) -> io::Result<Vec<u8>> {
        if !is_scrape_id(&self.folder_id) || self.pictures.iter().any(|p| !is_scrape_id(&p.scrape_id)) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "a placement list holds scrape ids only"));
        }
        let mut pictures: Vec<&ListedPicture> = self.pictures.iter().collect();
        pictures.sort_by(|a, b| a.scrape_id.cmp(&b.scrape_id));
        let list = CanonicalList {
            folder_id: &self.folder_id,
            made_at_ms: self.made_at_ms,
            pictures: pictures
                .into_iter()
                .map(|p| CanonicalPicture { bytes: p.bytes, how: p.how, scrape_id: &p.scrape_id, file_type: &p.file_type })
                .collect(),
            v: self.v,
        };
        serde_json::to_vec(&list).map_err(|e| invalid(&e.to_string()))
    }

    /// Write `<root>/<folder_id>.json` once: `Ok(false)` when it already exists (never
    /// rewritten). The bytes go to `<folder_id>.json.part` (create_new), are synced and get their
    /// final name by `hard_link`; the `.part` this call created is then removed.
    pub fn write_once(&self, root: &Path) -> io::Result<bool> {
        let path = list_path(root, &self.folder_id)?;
        if fs::symlink_metadata(&path).is_ok() {
            return Ok(false);
        }
        let bytes = self.to_canonical()?;
        let part = root.join(format!("{}.json.part", self.folder_id));
        let mut out = OpenOptions::new().write(true).create_new(true).open(&part)?;
        // From here the .part is this call's own file.
        let written = out.write_all(&bytes).and_then(|_| out.sync_all());
        drop(out);
        let result = written.and_then(|_| match fs::hard_link(&part, &path) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(e),
        });
        let _ = fs::remove_file(&part);
        result
    }

    /// Scrape ids the list names whose `<scrape id>.<type>` is no longer in `folder` (Facial or the
    /// operator removed them); they are not put back.
    pub fn missing_from(&self, folder: &Path) -> BTreeSet<String> {
        self.pictures
            .iter()
            .filter(|p| fs::symlink_metadata(folder.join(format!("{}.{}", p.scrape_id, p.file_type))).is_err())
            .map(|p| p.scrape_id.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::folder_id;
    use crate::place::{create_folder, Placed, Placer};
    use crate::test_support::test_dir;

    fn list(id: &str, pictures: Vec<ListedPicture>) -> PlacementList {
        PlacementList { v: 1, folder_id: id.into(), made_at_ms: 1_796_000_000_000, pictures }
    }

    fn pic(id: &str, how: How) -> ListedPicture {
        ListedPicture { scrape_id: id.into(), file_type: "jpg".into(), bytes: 10, how }
    }

    #[test]
    fn wp0364_list_written_once() {
        let root = test_dir("list_once");
        let (a, b) = ("b".repeat(64), "a".repeat(64));
        let id = folder_id(&[a.clone(), b.clone()]);
        let first = list(&id, vec![pic(&a, How::Copy), pic(&b, How::Link)]);
        assert_eq!(PlacementList::read(&root, &id).unwrap(), None);
        assert!(first.write_once(&root).unwrap());
        let path = root.join(format!("{id}.json"));
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(
            text,
            format!(r#"{{"folder_id":"{id}","made_at_ms":1796000000000,"pictures":[{{"bytes":10,"how":"link","scrape_id":"{b}","type":"jpg"}},{{"bytes":10,"how":"copy","scrape_id":"{a}","type":"jpg"}}],"v":1}}"#),
            "canonical: keys sorted, pictures by scrape id, no names or paths"
        );
        let mut sorted = first.clone();
        sorted.pictures.sort_by(|x, y| x.scrape_id.cmp(&y.scrape_id));
        assert_eq!(PlacementList::read(&root, &id).unwrap(), Some(sorted));
        // never rewritten
        let other = list(&id, vec![pic(&a, How::Link)]);
        assert!(!other.write_once(&root).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        let mut names: Vec<String> = fs::read_dir(&root).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, vec![format!("{id}.json")], "the .json.part is gone");
        // only scrape ids
        assert!(list(&id, vec![pic("IMG_0001", How::Link)]).write_once(&test_dir("list_bad")).is_err());
        assert!(list("event-2026", vec![]).write_once(&root).is_err());
        // another folder id in the file is refused on read
        let wrong = test_dir("list_wrong");
        fs::write(wrong.join(format!("{id}.json")), list(&"c".repeat(64), vec![]).to_canonical().unwrap()).unwrap();
        assert!(PlacementList::read(&wrong, &id).is_err());
    }

    #[test]
    fn wp0364_removed_since_not_put_back() {
        // The list names a picture that was never placed (as if Facial removed it); nothing is
        // deleted to set this up.
        let dir = test_dir("removed_since");
        let lib = dir.join("library");
        fs::create_dir_all(&lib).unwrap();
        let kept = vec![0xFF, 0xD8, 0xFF, 1, 2, 3];
        let gone = vec![0xFF, 0xD8, 0xFF, 4, 5, 6];
        fs::write(lib.join("kept.jpg"), &kept).unwrap();
        fs::write(lib.join("gone.jpg"), &gone).unwrap();
        let (kept_id, _) = crate::sha256_file(&lib.join("kept.jpg"), &|| false).unwrap();
        let (gone_id, _) = crate::sha256_file(&lib.join("gone.jpg"), &|| false).unwrap();
        let id = folder_id(&[kept_id.clone(), gone_id.clone()]);
        let root = dir.join("handoff");
        let folder = create_folder(&root, &id).unwrap();
        let placer = Placer::new();
        assert!(matches!(placer.place(&lib.join("kept.jpg"), &folder, None, false), Placed::Placed { .. }));
        let written = list(&id, vec![
            ListedPicture { scrape_id: kept_id.clone(), file_type: "jpg".into(), bytes: 6, how: How::Link },
            ListedPicture { scrape_id: gone_id.clone(), file_type: "jpg".into(), bytes: 6, how: How::Link },
        ]);
        assert!(written.write_once(&root).unwrap());
        let read = PlacementList::read(&root, &id).unwrap().unwrap();
        assert_eq!(read.missing_from(&folder), BTreeSet::from([gone_id.clone()]));
        // a later run: the missing picture is not put back, the present one is already there
        assert_eq!(placer.place_listed(&lib.join("gone.jpg"), &folder, None, false, Some(&read)), Placed::RemovedSince { scrape_id: gone_id.clone() });
        assert_eq!(placer.place_listed(&lib.join("kept.jpg"), &folder, Some(&kept_id), false, Some(&read)), Placed::AlreadyThere { scrape_id: kept_id.clone() });
        assert!(!folder.join(format!("{gone_id}.jpg")).exists());
        // without a list (the first run) it would be placed
        let fresh = create_folder(&dir.join("handoff_fresh"), &id).unwrap();
        assert!(matches!(placer.place_listed(&lib.join("gone.jpg"), &fresh, None, false, None), Placed::Placed { .. }));
    }
}
