use crate::{EngineError, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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

pub(crate) fn normalize_provider_metadata_observation(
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
