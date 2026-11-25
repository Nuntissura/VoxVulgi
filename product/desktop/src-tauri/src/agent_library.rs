use super::*;

#[cfg(not(feature = "surreal_desktop_build"))]
fn bounded_usize(request: &serde_json::Value, key: &str, default: usize, maximum: usize) -> Result<usize, String> {
    match request.get(key) {
        None => Ok(default),
        Some(value) => value.as_u64().and_then(|value| usize::try_from(value).ok())
            .filter(|value| *value <= maximum && (key != "limit" || *value > 0))
            .ok_or_else(|| format!("{key} is outside its documented bounds")),
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
pub(super) fn execute(paths: &AppPaths, command: &str, request: &serde_json::Value) -> Result<serde_json::Value, String> {
    match command {
        "library.query" | "library.selection" => {
            let options: library::LibraryQueryOptions = serde_json::from_value(
                request.get("options").cloned().unwrap_or_else(|| serde_json::json!({})),
            ).map_err(|error| format!("invalid canonical library predicates: {error}"))?;
            if command == "library.selection" {
                serde_json::to_value(library::query_item_ids_snapshot(paths, &options).map_err(|error| error.to_string())?)
            } else {
                let limit = bounded_usize(request, "limit", 200, 1000)?;
                let offset = bounded_usize(request, "offset", 0, usize::MAX)?;
                serde_json::to_value(library::query_items_page_with_options(paths, limit, offset, &options).map_err(|error| error.to_string())?)
            }.map_err(|error| error.to_string())
        }
        "jobs.search" => {
            let query = request.get("query").map(|value| value.as_str().ok_or("query must be text")).transpose()?.unwrap_or("");
            let limit = bounded_usize(request, "limit", 200, 500)?;
            let offset = bounded_usize(request, "offset", 0, usize::MAX)?;
            let page = jobs::search_jobs_page_with_status(
                paths, query, limit, offset, request["track"].as_str(), request["subscription_id"].as_str(), request["status"].as_str(),
            ).map_err(|error| error.to_string())?;
            Ok(serde_json::json!({
                "jobs": page.jobs.into_iter().map(super::agent_control::safe_job).collect::<Vec<_>>(),
                "filtered_total": page.filtered_total, "limit": page.limit, "offset": page.offset,
            }))
        }
        "subscriptions.images.list" => serde_json::to_value(voxvulgi_engine::image_subscriptions::list_image_subscriptions(paths).map_err(|error| error.to_string())?).map_err(|error| error.to_string()),
        "subscriptions.index" => {
            let id = request["job_id"].as_str().ok_or("job_id is required")?;
            serde_json::to_value(jobs::subscription_index_status(paths, id).map_err(|error| error.to_string())?).map_err(|error| error.to_string())
        }
        _ => Err("unknown canonical library command".into()),
    }
}
