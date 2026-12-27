//! Distinct sources for an event. Page and picture visits already store the key
//! of the normalized page URL. Never count a site or a search query on its own.
use crate::rows::{normal_id, EventRow, PlacementRow};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use voxvulgi_subjects::profile::{added_link, source_key};

pub(crate) const SQL: &str = "SELECT event_id, branch, site_key, account, page FROM sb_branch WHERE event_id IN $ids;
SELECT event_id, branch, page_key FROM sb_visit WHERE event_id IN $ids AND kind IN ['page','picture'] AND outcome IN ['ok','new','known'];
LET $placed_items = SELECT VALUE item_id FROM sb_placement WHERE event_id IN $ids AND state = 'confirmed';
SELECT item_id, page_link, source_url FROM sb_book_item WHERE item_id IN $placed_items AND in_book = true;";

fn page_key(url: &str) -> Option<String> {
    added_link("page", url.trim()).map(|p| source_key(&p.link))
}

#[derive(Default)]
struct Sources {
    accounts: HashSet<(String, String)>,
    branches: HashSet<String>,
    attributed: HashSet<String>,
    pages: HashSet<String>,
}

impl Sources {
    fn page(&mut self, key: String, attributed: bool) {
        if attributed {
            self.attributed.insert(key);
        } else {
            self.pages.insert(key);
        }
    }
}

pub(crate) fn counts(
    events: &[EventRow],
    placements: &HashMap<String, Vec<PlacementRow>>,
    branches: Vec<Value>,
    visits: Vec<Value>,
    books: Vec<Value>,
) -> HashMap<String, usize> {
    let mut by_event = HashMap::<String, Sources>::new();
    for row in branches {
        let Some(id) = row["event_id"].as_str() else { continue };
        let sources = by_event.entry(id.to_owned()).or_default();
        let account = row["account"].as_str().map(|s| s.trim().trim_start_matches('@')).filter(|s| !s.is_empty());
        if let Some(name) = account {
            sources.accounts.insert((row["site_key"].as_str().unwrap_or_default().to_owned(), name.to_lowercase()));
            if let Some(branch) = row["branch"].as_str() {
                sources.branches.insert(branch.to_owned());
            }
        }
        if let Some(key) = row["page"].as_str().and_then(page_key) {
            sources.page(key, account.is_some());
        }
    }
    for row in visits {
        let (Some(id), Some(key)) = (row["event_id"].as_str(), row["page_key"].as_str()) else { continue };
        let sources = by_event.entry(id.to_owned()).or_default();
        let attributed = row["branch"].as_str().is_some_and(|b| sources.branches.contains(b));
        sources.page(key.to_owned(), attributed);
    }
    let mut links = HashMap::<String, HashSet<String>>::new();
    for book in books {
        let Some(item) = book["item_id"].as_str() else { continue };
        if let Some(key) = ["page_link", "source_url"].iter().find_map(|k| book[*k].as_str().and_then(page_key)) {
            links.entry(normal_id(item)).or_default().insert(key);
        }
    }
    events.iter().map(|event| {
        let sources = by_event.entry(event.event_id.clone()).or_default();
        sources.pages.extend(event.evidence_url.as_deref().and_then(page_key));
        for placed in placements.get(&event.event_id).into_iter().flatten().filter(|p| p.state == "confirmed") {
            if let Some(keys) = links.get(&placed.item_id) {
                sources.pages.extend(keys.iter().cloned());
            }
        }
        (event.event_id.clone(), sources.accounts.len() + sources.pages.difference(&sources.attributed).count())
    }).collect()
}
