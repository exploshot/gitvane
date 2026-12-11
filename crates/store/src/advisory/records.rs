use serde::{Deserialize, Serialize};
use shared_errors::Result;
use shared_types::{
    ADVISORY_BUNDLE_DIGEST_HEX_LENGTH, AdvisorySeverity, Ecosystem, MAX_ADVISORY_AFFECTED_VERSIONS,
    MAX_ADVISORY_ALIASES, MAX_ADVISORY_LINKS, MAX_ADVISORY_SUMMARY_BYTES,
    MAX_DEPENDENCY_NAME_BYTES, MAX_DEPENDENCY_VERSION_BYTES,
};

use super::invalid;

pub const MAX_CORPUS_PACKAGES: usize = 1_000_000;
pub const MAX_PACKAGE_RANGES: usize = 256;
pub(super) const MAX_METADATA_BYTES: usize = 4_194_304;
const MAX_LINK_BYTES: usize = 2_048;
const MAX_LICENCE_BYTES: usize = 4_096;
const MAX_IDENTIFIER_BYTES: usize = 256;
const MAX_SEVERITY_BYTES: usize = 1_024;
pub(super) const COUNT_EXCEEDED: &str = "advisory collection exceeds its count bound";
pub(super) const EMPTY_CORPUS: &str = "an empty replacement cannot establish corpus coverage";
const TEXT_INVALID: &str = "advisory field is empty, oversized, or contains control characters";
const DIGEST_INVALID: &str = "bundle revision must be a lowercase SHA-256 digest";
pub(super) const METADATA_MISMATCH: &str = "advisory metadata differs between affected packages";

pub use shared_types::dependency_insights::AdvisoryPackage;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdvisoryProvenanceRecord {
    pub revision: String,
    pub fetched_at: i64,
    pub advisory_count: u64,
    pub occupied_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredAdvisoryPackage {
    pub name: String,
    pub finding_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdvisoryPointerRecord {
    pub corpus_path: String,
    pub revision: Option<String>,
    pub fetched_at: Option<i64>,
}

pub(super) fn text(value: &str, maximum: usize) -> Result<()> {
    if value.is_empty() || value.len() > maximum || value.chars().any(char::is_control) {
        return Err(invalid(TEXT_INVALID));
    }
    Ok(())
}

pub(super) fn normalized_package_name(ecosystem: Ecosystem, name: &str) -> String {
    let lowercase = name.to_ascii_lowercase();
    match ecosystem {
        Ecosystem::Npm => lowercase,
        Ecosystem::CratesIo => lowercase.replace('_', "-"),
    }
}

pub(super) fn grouped_package_bytes(package: &AdvisoryPackage) -> Result<u64> {
    let serialized = serde_json::to_vec(&package.finding).map_err(super::database_error)?;
    let bytes = serialized
        .len()
        .checked_add(package.name.len())
        .and_then(|bytes| bytes.checked_add(package.finding.identifier.primary.len()))
        .ok_or_else(|| invalid(COUNT_EXCEEDED))?;
    u64::try_from(bytes).map_err(super::database_error)
}

pub(super) fn revision(value: &str) -> Result<()> {
    if value.len() != ADVISORY_BUNDLE_DIGEST_HEX_LENGTH
        || !value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(invalid(DIGEST_INVALID));
    }
    Ok(())
}

pub(super) fn validate(package: &AdvisoryPackage) -> Result<()> {
    text(&package.name, MAX_DEPENDENCY_NAME_BYTES)?;
    let finding = &package.finding;
    text(&finding.identifier.primary, MAX_IDENTIFIER_BYTES)?;
    text(&finding.source_licence, MAX_LICENCE_BYTES)?;
    if finding.summary.len() > MAX_ADVISORY_SUMMARY_BYTES
        || finding.identifier.aliases.len() > MAX_ADVISORY_ALIASES
        || finding.links.len() > MAX_ADVISORY_LINKS
        || finding.affected_ranges.len() > MAX_PACKAGE_RANGES
        || finding.affected_versions.len() > MAX_ADVISORY_AFFECTED_VERSIONS
        || finding.fixed_versions.len() > MAX_PACKAGE_RANGES
    {
        return Err(invalid(COUNT_EXCEEDED));
    }
    for alias in &finding.identifier.aliases {
        text(alias, MAX_IDENTIFIER_BYTES)?;
    }
    for link in &finding.links {
        text(link, MAX_LINK_BYTES)?;
    }
    for version in finding.fixed_versions.iter().chain(&finding.affected_versions) {
        text(version, MAX_DEPENDENCY_VERSION_BYTES)?;
    }
    for range in &finding.affected_ranges {
        text(&range.introduced, MAX_DEPENDENCY_VERSION_BYTES)?;
        if range.fixed.is_some() && range.last_affected.is_some() {
            return Err(invalid(TEXT_INVALID));
        }
        for endpoint in [&range.fixed, &range.last_affected, &range.limit].into_iter().flatten() {
            text(endpoint, MAX_DEPENDENCY_VERSION_BYTES)?;
        }
    }
    if let AdvisorySeverity::Known { vector, .. } = &finding.severity {
        text(vector, MAX_SEVERITY_BYTES)?;
    }
    Ok(())
}

pub(super) fn same_metadata(
    left: &shared_types::AdvisoryFinding,
    right: &shared_types::AdvisoryFinding,
) -> bool {
    left.summary == right.summary
        && left.severity == right.severity
        && left.links == right.links
        && left.source_licence == right.source_licence
        && left.withdrawn == right.withdrawn
}

pub(super) fn merge(existing: &mut AdvisoryPackage, incoming: AdvisoryPackage) -> Result<()> {
    let target = &mut existing.finding;
    let source = incoming.finding;
    if !same_metadata(target, &source) {
        return Err(invalid(METADATA_MISMATCH));
    }
    for alias in source.identifier.aliases {
        if !target.identifier.aliases.contains(&alias) {
            target.identifier.aliases.push(alias);
        }
    }
    for range in source.affected_ranges {
        if !target.affected_ranges.contains(&range) {
            target.affected_ranges.push(range);
        }
    }
    for version in source.affected_versions {
        if !target.affected_versions.contains(&version) {
            target.affected_versions.push(version);
        }
    }
    for version in source.fixed_versions {
        if !target.fixed_versions.contains(&version) {
            target.fixed_versions.push(version);
        }
    }
    validate(existing)
}

pub(super) fn validate_marker(
    ecosystem: shared_types::Ecosystem,
    marker: &shared_types::RejectedAdvisoryPackage,
) -> Result<()> {
    if marker.ecosystem != ecosystem {
        return Err(invalid(TEXT_INVALID));
    }
    text(&marker.name, MAX_DEPENDENCY_NAME_BYTES)?;
    text(&marker.identifier, MAX_IDENTIFIER_BYTES)
}

pub(super) fn validate_markers(
    ecosystem: shared_types::Ecosystem,
    markers: &[shared_types::RejectedAdvisoryPackage],
) -> Result<()> {
    if markers.len() > shared_types::MAX_ADVISORY_REJECTED_PACKAGES {
        return Err(invalid(COUNT_EXCEEDED));
    }
    let mut counts = std::collections::BTreeMap::new();
    for marker in markers {
        validate_marker(ecosystem, marker)?;
        let name = normalized_package_name(ecosystem, &marker.name);
        let identifiers: &mut std::collections::BTreeSet<&str> = counts.entry(name).or_default();
        identifiers.insert(marker.identifier.as_str());
        if identifiers.len() > shared_types::MAX_ADVISORY_FINDINGS {
            return Err(invalid(COUNT_EXCEEDED));
        }
    }
    Ok(())
}
