use crate::{EngineError, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(not(feature = "surreal_only"))]
#[path = "provider_metadata_sqlite.rs"]
mod sqlite;
#[cfg(not(feature = "surreal_only"))]
pub use sqlite::*;
// WP-0354 MT-04: a SurrealDB desktop gets the retired outcome of the shared upsert instead.
#[cfg(feature = "surreal_only")]
#[path = "provider_metadata_retired.rs"]
mod retired;
#[cfg(feature = "surreal_only")]
pub use retired::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderMetadataQuality {
    Unknown,
    Filename,
    Imported,
    RemotePartial,
    RemoteCanonical,
}

impl ProviderMetadataQuality {
    pub fn rank(self) -> i64 {
        match self {
            Self::Unknown => 0,
            Self::Filename => 10,
            Self::Imported => 20,
            Self::RemotePartial => 30,
            Self::RemoteCanonical => 40,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Filename => "filename",
            Self::Imported => "imported",
            Self::RemotePartial => "remote_partial",
            Self::RemoteCanonical => "remote_canonical",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderMetadataObservation {
    pub service: String,
    pub media_id: String,
    pub raw_title: Option<String>,
    pub uploader_id: Option<String>,
    pub uploader_name: Option<String>,
    pub canonical_url: Option<String>,
    pub source_url: Option<String>,
    pub published_at_ms: Option<i64>,
    pub thumbnail_url: Option<String>,
    pub provider_name: String,
    pub provider_version: Option<String>,
    #[serde(default)]
    pub capability_epoch: i64,
    pub quality: ProviderMetadataQuality,
    pub source_operation: String,
    pub source_job_id: Option<String>,
    pub source_subscription_id: Option<String>,
    pub observed_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderMetadataUpsertReceipt {
    pub service: String,
    pub media_id: String,
    pub observation_id: String,
    pub accepted: bool,
    pub decision_reason: String,
    pub quality_class: String,
    pub quality_rank: i64,
    pub observed_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayTitleProvenance {
    OperatorOverride,
    CanonicalRemote,
    ImportedOrFile,
    StableProviderId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedDisplayTitle {
    pub value: String,
    pub provenance: DisplayTitleProvenance,
    pub damaged: bool,
    pub placeholder: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderTitleRepairClass {
    AlreadyCanonical,
    Missing,
    Placeholder,
    Damaged,
    FilenameOnly,
    ValidSnapshot,
    Conflict,
    IdentityMissing,
    Unavailable,
}

impl ProviderTitleRepairClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AlreadyCanonical => "already_canonical",
            Self::Missing => "missing",
            Self::Placeholder => "placeholder",
            Self::Damaged => "damaged",
            Self::FilenameOnly => "filename_only",
            Self::ValidSnapshot => "valid_snapshot",
            Self::Conflict => "conflict",
            Self::IdentityMissing => "identity_missing",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderTitleRepairPageReceipt {
    pub state: String,
    pub page_scanned: usize,
    pub page_repaired: usize,
    pub cumulative_scanned: i64,
    pub cumulative_repaired: i64,
    pub cumulative_conflicts: i64,
    pub cumulative_unavailable: i64,
    pub classifications: BTreeMap<String, usize>,
    pub after_job_created_at_ms: Option<i64>,
    pub after_job_id: Option<String>,
    pub completed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderTitleRepairStatus {
    pub state: String,
    pub scanned: i64,
    pub repaired: i64,
    pub conflicts: i64,
    pub unavailable: i64,
    pub total_candidates: i64,
    pub remaining_candidates: i64,
    pub canonical_identities: i64,
    pub canonical_titles: i64,
    pub observation_receipts: i64,
    pub repair_change_receipts: i64,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct RepairCandidate {
    pub(crate) override_title: Option<String>,
    pub(crate) remote_title: Option<String>,
    pub(crate) imported_title: Option<String>,
}

#[derive(Debug, Clone)]
struct RepairRequest {
    job_id: String,
    service: String,
    media_id: String,
    source_url: String,
    current_title: Option<String>,
}

pub(crate) fn valid_candidate_title(value: Option<String>, service: &str, media_id: &str) -> Option<String> {
    normalized_optional(value).filter(|title| {
        !title_contains_encoding_damage(title)
            && !title_is_provider_placeholder(service, media_id, title)
    })
}

pub(crate) fn classify_repair_title(
    service: &str,
    media_id: &str,
    current: Option<&str>,
    candidate: &RepairCandidate,
) -> ProviderTitleRepairClass {
    let current = current.map(str::trim).filter(|value| !value.is_empty());
    let Some(current) = current else {
        return ProviderTitleRepairClass::Missing;
    };
    if title_contains_encoding_damage(current) {
        return ProviderTitleRepairClass::Damaged;
    }
    if title_is_provider_placeholder(service, media_id, current) {
        return ProviderTitleRepairClass::Placeholder;
    }
    if candidate.override_title.as_deref() == Some(current)
        || candidate.remote_title.as_deref() == Some(current)
    {
        return ProviderTitleRepairClass::AlreadyCanonical;
    }
    if candidate.imported_title.as_deref() == Some(current) {
        return ProviderTitleRepairClass::FilenameOnly;
    }
    if candidate.override_title.is_some() || candidate.remote_title.is_some() {
        return ProviderTitleRepairClass::Conflict;
    }
    ProviderTitleRepairClass::ValidSnapshot
}

fn required_trimmed(value: &str, label: &str) -> Result<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(EngineError::InstallFailed(format!(
            "provider metadata {label} is required"
        )));
    }
    Ok(trimmed.to_string())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}

fn normalized_optional(value: Option<String>) -> Option<String> {
    value.and_then(|value| {
        let trimmed = value.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    })
}

pub fn normalize_title_for_search(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub fn title_contains_encoding_damage(value: &str) -> bool {
    value.contains('\u{fffd}')
}

pub fn title_is_provider_placeholder(service: &str, media_id: &str, value: &str) -> bool {
    let normalized = normalize_title_for_search(value);
    let media_id = normalize_title_for_search(media_id);
    let expected = match service.trim().to_ascii_lowercase().as_str() {
        "youtube" => format!("youtube video {media_id}"),
        "instagram" => format!("instagram media {media_id}"),
        "tiktok" => format!("tiktok video {media_id}"),
        _ => return false,
    };
    normalized == expected
}

pub fn parse_provider_json_line(bytes: &[u8]) -> Result<ProviderMetadataObservation> {
    // serde_json rejects malformed UTF-8. Never use from_utf8_lossy at this provider boundary:
    // replacement characters would become durable title corruption with no recoverable bytes.
    Ok(serde_json::from_slice(bytes)?)
}

fn normalize_provider_metadata_observation(
    mut observation: ProviderMetadataObservation,
) -> Result<ProviderMetadataObservation> {
    observation.service = required_trimmed(&observation.service, "service")?.to_ascii_lowercase();
    observation.media_id = required_trimmed(&observation.media_id, "media_id")?;
    observation.provider_name = required_trimmed(&observation.provider_name, "provider_name")?;
    observation.source_operation =
        required_trimmed(&observation.source_operation, "source_operation")?;
    if observation.observed_at_ms < 0 || observation.capability_epoch < 0 {
        return Err(EngineError::InstallFailed(
            "provider metadata timestamps and capability epoch must be non-negative".to_string(),
        ));
    }
    observation.raw_title = normalized_optional(observation.raw_title);
    observation.uploader_id = normalized_optional(observation.uploader_id);
    observation.uploader_name = normalized_optional(observation.uploader_name);
    observation.canonical_url = normalized_optional(observation.canonical_url);
    observation.source_url = normalized_optional(observation.source_url);
    observation.thumbnail_url = normalized_optional(observation.thumbnail_url);
    observation.provider_version = normalized_optional(observation.provider_version);
    observation.source_job_id = normalized_optional(observation.source_job_id);
    observation.source_subscription_id = normalized_optional(observation.source_subscription_id);
    Ok(observation)
}

#[derive(Default)]
struct ProviderMetadataBatchTiming {
    batch_count: usize,
    processed_count: usize,
    started_at_ms: i64,
    phase: &'static str,
    normalize_ms: Option<u64>,
    admission_ms: Option<u64>,
    begin_ms: Option<u64>,
    row_loop_ms: Option<u64>,
    commit_ms: Option<u64>,
    writer_release_ms: Option<u64>,
    writer_held_ms: Option<u64>,
    total_ms: u64,
}

fn provider_metadata_batch_phase_details(
    timing: &ProviderMetadataBatchTiming,
    error: Option<&EngineError>,
) -> serde_json::Value {
    let error_kind = error.map(|error| match error {
        EngineError::Database(_) => "database",
        EngineError::DatabaseRuntime(_) => "database_runtime",
        EngineError::Json(_) => "json",
        EngineError::InstallFailed(_) => "install_failed",
        _ => "other",
    });
    serde_json::json!({
        "batch_count": timing.batch_count,
        "processed_count": timing.processed_count,
        "committed_count": if error.is_none() { timing.processed_count } else { 0 },
        "started_at_ms": timing.started_at_ms,
        "phase": timing.phase,
        "normalize_ms": timing.normalize_ms,
        "admission_ms": timing.admission_ms,
        "begin_ms": timing.begin_ms,
        "row_loop_ms": timing.row_loop_ms,
        "commit_ms": timing.commit_ms,
        "writer_release_ms": timing.writer_release_ms,
        "writer_held_ms": timing.writer_held_ms,
        "total_ms": timing.total_ms,
        "outcome": if error.is_some() { "failed" } else { "completed" },
        "error_kind": error_kind,
        "atomic_batch": true,
        "processed_count_scope": "Successful loop receipts; failed transaction commits none",
    })
}

const ENUMERATION_METADATA_CHUNK_SIZE: usize = 16;

pub(crate) fn resolve_display_title_values(
    service: &str,
    media_id: &str,
    override_title: Option<String>,
    remote_title: Option<String>,
    imported_or_file_title: Option<String>,
) -> ResolvedDisplayTitle {
    if let Some(title) = normalized_optional(override_title) {
        return resolved_title(
            title,
            DisplayTitleProvenance::OperatorOverride,
            service,
            media_id,
        );
    }
    if let Some(title) = valid_candidate_title(remote_title, service, media_id) {
        return resolved_title(
            title,
            DisplayTitleProvenance::CanonicalRemote,
            service,
            media_id,
        );
    }
    if let Some(title) = normalized_optional(imported_or_file_title) {
        return resolved_title(
            title,
            DisplayTitleProvenance::ImportedOrFile,
            service,
            media_id,
        );
    }
    resolved_title(
        format!("{} {}", service_display_name(service), media_id),
        DisplayTitleProvenance::StableProviderId,
        service,
        media_id,
    )
}

fn service_display_name(service: &str) -> String {
    let mut chars = service.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "Provider".to_string(),
    }
}

fn resolved_title(
    value: String,
    provenance: DisplayTitleProvenance,
    service: &str,
    media_id: &str,
) -> ResolvedDisplayTitle {
    ResolvedDisplayTitle {
        damaged: title_contains_encoding_damage(&value),
        placeholder: title_is_provider_placeholder(service, media_id, &value),
        value,
        provenance,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0340_metadata_batch_phase_event_preserves_success_timings() {
        let timing = ProviderMetadataBatchTiming {
            batch_count: 2, processed_count: 2, started_at_ms: 100,
            phase: "commit", normalize_ms: Some(1), admission_ms: Some(2),
            begin_ms: Some(3), row_loop_ms: Some(40), commit_ms: Some(5),
            writer_release_ms: Some(6), writer_held_ms: Some(54), total_ms: 57,
        };
        let event = provider_metadata_batch_phase_details(&timing, None);
        assert_eq!(event["outcome"], "completed");
        assert_eq!(event["committed_count"], 2);
        assert_eq!(event["normalize_ms"], 1);
        assert_eq!(event["admission_ms"], 2);
        assert_eq!(event["begin_ms"], 3);
        assert_eq!(event["row_loop_ms"], 40);
        assert_eq!(event["commit_ms"], 5);
        assert_eq!(event["writer_release_ms"], 6);
        assert_eq!(event["writer_held_ms"], 54);
        assert_eq!(event["total_ms"], 57);
        assert_eq!(event["atomic_batch"], true);
        assert!(event["error_kind"].is_null());
    }

    #[test]
    fn wp0340_metadata_batch_phase_event_redacts_failed_atomic_work() {
        let timing = ProviderMetadataBatchTiming {
            batch_count: 2, processed_count: 1, phase: "row_loop",
            row_loop_ms: Some(99), ..Default::default()
        };
        let error = EngineError::InstallFailed("private-title-url-cookie-secret".into());
        let event = provider_metadata_batch_phase_details(&timing, Some(&error));
        assert_eq!(event["outcome"], "failed");
        assert_eq!(event["phase"], "row_loop");
        assert_eq!(event["processed_count"], 1);
        assert_eq!(event["committed_count"], 0);
        assert_eq!(event["atomic_batch"], true);
        assert_eq!(event["error_kind"], "install_failed");
        assert!(event["commit_ms"].is_null());
        assert!(!event.to_string().contains("private-title-url-cookie-secret"));
        assert!(matches!(error, EngineError::InstallFailed(ref text) if text == "private-title-url-cookie-secret"));
    }

    #[test]
    fn wp0340_metadata_batch_phase_event_retains_admission_failure_class() {
        let error = EngineError::DatabaseRuntime("private-runtime-reason".into());
        let timing = ProviderMetadataBatchTiming {
            batch_count: 2, phase: "admission", normalize_ms: Some(3),
            admission_ms: Some(10000), ..Default::default()
        };
        let event = provider_metadata_batch_phase_details(&timing, Some(&error));
        assert_eq!(event["error_kind"], "database_runtime");
        assert_eq!(event["phase"], "admission");
        assert_eq!(event["committed_count"], 0);
        assert!(event["begin_ms"].is_null());
        assert!(event["writer_release_ms"].is_null());
        assert!(!event.to_string().contains("private-runtime-reason"));
        assert!(matches!(error, EngineError::DatabaseRuntime(ref text) if text == "private-runtime-reason"));
    }

    #[test]
    fn placeholder_and_damage_classification_is_provider_and_identity_specific() {
        assert!(title_is_provider_placeholder(
            "youtube",
            "abc123",
            "YouTube video abc123"
        ));
        assert!(!title_is_provider_placeholder(
            "youtube",
            "different",
            "YouTube video abc123"
        ));
        assert!(title_contains_encoding_damage("COMPL�XITY"));
        assert!(!title_contains_encoding_damage("COMPLEXITY"));
        assert!(
            valid_candidate_title(Some("COMPL�XITY".to_string()), "youtube", "abc123").is_none()
        );
        assert!(valid_candidate_title(
            Some("YouTube video abc123".to_string()),
            "youtube",
            "abc123"
        )
        .is_none());
    }

}
