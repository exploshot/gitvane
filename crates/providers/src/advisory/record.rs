use serde::Deserialize;
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_insights::{
    AdvisoryNotice, AdvisoryRangeKind, AdvisoryVersionRange, Ecosystem,
    MAX_ADVISORY_AFFECTED_VERSIONS, MAX_ADVISORY_ALIASES, MAX_ADVISORY_LINKS,
    MAX_ADVISORY_SUMMARY_BYTES, MAX_DEPENDENCY_NAME_BYTES, MAX_DEPENDENCY_VERSION_BYTES,
};

use super::invalid;
use crate::json_bounds::{Budgets, Violation, check_depth, check_value};

pub const MAX_ADVISORY_JSON_DEPTH: usize = 32;
pub const MAX_ADVISORY_JSON_NODES: usize = 50_000;
const MAX_RECORD_COLLECTION_ITEMS: usize = 4_096;
const MAX_RECORD_STRING_BYTES: usize = 1024 * 1024;
const ADVISORY_JSON_BUDGETS: Budgets = Budgets {
    depth: MAX_ADVISORY_JSON_DEPTH,
    nodes: MAX_ADVISORY_JSON_NODES,
    collection: MAX_RECORD_COLLECTION_ITEMS,
    string: MAX_RECORD_STRING_BYTES,
};
const MAX_IDENTIFIER_BYTES: usize = 256;
const UNKNOWN_ADVISORY_IDENTIFIER: &str = "rejected-advisory-record";
const MAX_TIMESTAMP_BYTES: usize = 64;
const MAX_REFERENCE_BYTES: usize = 8_192;
const MAX_SEVERITY_BYTES: usize = 512;

#[derive(Deserialize)]
struct Record {
    id: String,
    modified: String,
    affected: Vec<Affected>,
    aliases: Option<Vec<String>>,
    summary: Option<String>,
    references: Option<Vec<Reference>>,
    severity: Option<Vec<Severity>>,
    withdrawn: Option<String>,
    database_specific: Option<DatabaseSpecific>,
    license: Option<String>,
}

#[derive(Deserialize)]
struct DatabaseSpecific {
    license: Option<String>,
}

#[derive(Deserialize)]
struct Affected {
    package: Package,
    versions: Option<Vec<String>>,
    ranges: Option<Vec<Range>>,
    severity: Option<Vec<Severity>>,
    database_specific: Option<AffectedSpecific>,
}

#[derive(Deserialize)]
struct AffectedSpecific {
    informational: Option<String>,
}

#[derive(Deserialize)]
struct Package {
    ecosystem: String,
    name: String,
}

#[derive(Deserialize)]
struct Range {
    #[serde(rename = "type")]
    kind: String,
    events: Vec<Event>,
}

#[derive(Deserialize)]
struct Event {
    introduced: Option<String>,
    fixed: Option<String>,
    last_affected: Option<String>,
    limit: Option<String>,
}

#[derive(Deserialize)]
struct Reference {
    url: String,
}

#[derive(Deserialize)]
struct Severity {
    #[serde(rename = "type")]
    kind: String,
    score: String,
}

enum SeverityKind {
    Cvss3,
    Cvss4,
    Unknown,
}

pub(super) fn validate_record(name: &str, bytes: &[u8], ecosystem: Ecosystem) -> Result<()> {
    check_depth(bytes, ADVISORY_JSON_BUDGETS.depth)
        .map_err(|violation| bounds_error(name, violation))?;
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|error| invalid(name, error))?;
    check_value(&value, ADVISORY_JSON_BUDGETS)
        .map_err(|violation| bounds_error(name, violation))?;
    let record: Record = serde_json::from_slice(bytes).map_err(|error| invalid(name, error))?;
    validate_licence(name, &record)?;
    identifier(name, &record.id)?;
    text(name, &record.modified, MAX_TIMESTAMP_BYTES)?;
    if let Some(withdrawn) = record.withdrawn {
        text(name, &withdrawn, MAX_TIMESTAMP_BYTES)?;
    }
    if let Some(summary) = record.summary {
        text(name, &summary, MAX_ADVISORY_SUMMARY_BYTES)?;
    }
    if let Some(aliases) = record.aliases {
        count(name, aliases.len(), MAX_ADVISORY_ALIASES)?;
        for alias in aliases {
            identifier(name, &alias)?;
        }
    }
    if let Some(references) = record.references {
        for reference in references {
            text(name, &reference.url, MAX_REFERENCE_BYTES)?;
            if ecosystem == Ecosystem::Go && !reference.url.contains(SCHEME_MARK) {
                continue;
            }
            let url = reqwest::Url::parse(&reference.url).map_err(|error| invalid(name, error))?;
            if !matches!(url.scheme(), "https" | "http")
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return Err(invalid(name, "invalid advisory reference"));
            }
        }
    }
    severity(name, record.severity)?;
    let expected = ecosystem.osv_name();
    let mut matching = 0;
    for affected in record.affected {
        if affected.package.ecosystem != expected {
            continue;
        }
        matching += 1;
        text(name, &affected.package.name, MAX_DEPENDENCY_NAME_BYTES)?;
        severity(name, affected.severity)?;
        let mut version_evidence = 0;
        let mut commit_evidence = false;
        if let Some(versions) = affected.versions {
            for version in versions {
                text(name, &version, MAX_DEPENDENCY_VERSION_BYTES)?;
                version_evidence += 1;
            }
        }
        if let Some(ranges) = affected.ranges {
            for range in ranges {
                if commit_range(&range, ecosystem) {
                    commit_evidence = true;
                    continue;
                }
                if !matches!(range.kind.as_str(), "SEMVER" | "ECOSYSTEM") || range.events.is_empty()
                {
                    return Err(invalid(name, "unsupported or empty affected range"));
                }
                for event in range.events {
                    let fields = [event.introduced, event.fixed, event.last_affected, event.limit];
                    if fields.iter().filter(|field| field.is_some()).count() != 1 {
                        return Err(invalid(name, "invalid affected event"));
                    }
                    for version in fields.into_iter().flatten() {
                        text(name, &version, MAX_DEPENDENCY_VERSION_BYTES)?;
                    }
                    version_evidence += 1;
                }
            }
        }
        if version_evidence == 0 && !commit_evidence {
            return Err(invalid(name, "missing affected version evidence"));
        }
    }
    if matching == 0 {
        return Err(invalid(name, "advisory has no affected packages in bundle ecosystem"));
    }
    Ok(())
}

fn commit_range(range: &Range, ecosystem: Ecosystem) -> bool {
    ecosystem == Ecosystem::PyPi && range.kind == COMMIT_RANGE
}

fn severity(name: &str, values: Option<Vec<Severity>>) -> Result<()> {
    if let Some(values) = values {
        for value in values {
            text(name, &value.kind, MAX_IDENTIFIER_BYTES)?;
            text(name, &value.score, MAX_SEVERITY_BYTES)?;
            let kind = match value.kind.as_str() {
                "CVSS_V3" => SeverityKind::Cvss3,
                "CVSS_V4" => SeverityKind::Cvss4,
                _ => SeverityKind::Unknown,
            };
            let valid = match kind {
                SeverityKind::Cvss3 => {
                    value.score.starts_with("CVSS:3.0/") || value.score.starts_with("CVSS:3.1/")
                }
                SeverityKind::Cvss4 => value.score.starts_with("CVSS:4.0/"),
                SeverityKind::Unknown => true,
            };
            if !valid {
                return Err(invalid(name, "invalid severity vector"));
            }
        }
    }
    Ok(())
}

pub(super) fn identifier(name: &str, value: &str) -> Result<()> {
    text(name, value, MAX_IDENTIFIER_BYTES)?;
    if !value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(invalid(name, "invalid identifier"));
    }
    Ok(())
}

fn text(name: &str, value: &str, limit: usize) -> Result<()> {
    if value.is_empty() || value.len() > limit || value.contains('\0') {
        return Err(invalid(name, "record string outside bounds"));
    }
    Ok(())
}

fn count(name: &str, value: usize, limit: usize) -> Result<()> {
    if value > limit {
        return Err(invalid(name, "record collection outside bounds"));
    }
    Ok(())
}

fn bounds_error(name: &str, violation: Violation) -> shared_errors::Error {
    let detail = match violation {
        Violation::Nesting => "invalid JSON nesting",
        Violation::Depth
        | Violation::Nodes
        | Violation::Collection
        | Violation::Key
        | Violation::String => "record collection outside bounds",
    };
    invalid(name, detail)
}

const MAX_NORMALIZED_RANGES: usize = 256;
const MAX_NORMALIZED_BATCH_BYTES: usize = 16 * 1024 * 1024;
const MAX_LICENCE_BYTES: usize = 4_096;
const MISSING_LICENCE: &str = "record has no explicit licence attribution";
const GHSA_PREFIX: &str = "GHSA-";
const RUSTSEC_PREFIX: &str = "RUSTSEC-";
const MAL_PREFIX: &str = "MAL-";
const PYSEC_PREFIX: &str = "PYSEC-";
const OSS_FUZZ_PREFIX: &str = "OSV-";
const GO_PREFIX: &str = "GO-";
const SCHEME_MARK: &str = "://";
const UNMAINTAINED_NOTICE: &str = "unmaintained";
const UNSOUND_NOTICE: &str = "unsound";
const OTHER_NOTICE: &str = "notice";
const COMMIT_RANGE: &str = "GIT";
const GHSA_LICENCE: &str = "CC-BY-4.0";
const RUSTSEC_LICENCE: &str = "CC0-1.0";
const MAL_LICENCE: &str = "Apache-2.0";
const PYSEC_LICENCE: &str = "CC-BY-4.0";
const OSS_FUZZ_LICENCE: &str = "CC-BY-4.0";
const GO_LICENCE: &str = "CC-BY-4.0";
const INVALID_RANGE_EVENTS: &str = "invalid or unsupported advisory range events";
const OSV_ALL_VERSIONS: &str = "0";
const OSV_UNBOUNDED_LIMIT: &str = "*";

fn validate_licence(name: &str, record: &Record) -> Result<String> {
    let database_licence =
        record.database_specific.as_ref().and_then(|value| value.license.as_ref());
    let licence = match (record.license.as_ref(), database_licence) {
        (Some(first), Some(second)) if first != second => {
            return Err(invalid(name, "conflicting licence attribution"));
        }
        (Some(value), _) | (None, Some(value)) => value.clone(),
        (None, None) if record.id.starts_with(GHSA_PREFIX) => GHSA_LICENCE.to_owned(),
        (None, None) if record.id.starts_with(RUSTSEC_PREFIX) => RUSTSEC_LICENCE.to_owned(),
        (None, None) if record.id.starts_with(MAL_PREFIX) => MAL_LICENCE.to_owned(),
        (None, None) if record.id.starts_with(PYSEC_PREFIX) => PYSEC_LICENCE.to_owned(),
        (None, None) if record.id.starts_with(OSS_FUZZ_PREFIX) => OSS_FUZZ_LICENCE.to_owned(),
        (None, None) if record.id.starts_with(GO_PREFIX) => GO_LICENCE.to_owned(),
        (None, None) => return Err(invalid(name, MISSING_LICENCE)),
    };
    text(name, &licence, MAX_LICENCE_BYTES)?;
    Ok(licence)
}

fn rejected_packages(
    bytes: &[u8],
    ecosystem: Ecosystem,
) -> Vec<shared_types::dependency_insights::RejectedAdvisoryPackage> {
    use shared_types::dependency_insights::{AdvisoryRejectionCode, RejectedAdvisoryPackage};
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return Vec::new();
    };
    let identifier = match value.get("id").and_then(serde_json::Value::as_str) {
        Some(value)
            if !value.is_empty()
                && value.len() <= MAX_IDENTIFIER_BYTES
                && value.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                }) =>
        {
            value
        }
        _ => UNKNOWN_ADVISORY_IDENTIFIER,
    };
    let Some(affected) = value.get("affected").and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    let expected = ecosystem.osv_name();
    let mut names = std::collections::BTreeSet::new();
    for item in affected {
        let Some(package) = item.get("package") else { continue };
        if package.get("ecosystem").and_then(serde_json::Value::as_str) != Some(expected) {
            continue;
        }
        let Some(name) = package.get("name").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if !name.is_empty()
            && name.len() <= MAX_DEPENDENCY_NAME_BYTES
            && !name.chars().any(char::is_control)
        {
            names.insert(name.to_owned());
        }
    }
    names
        .into_iter()
        .map(|name| RejectedAdvisoryPackage {
            ecosystem,
            name,
            identifier: identifier.to_owned(),
            reason_code: AdvisoryRejectionCode::AdvisoryRecordInvalid,
        })
        .collect()
}

fn normalize_record(
    name: &str,
    bytes: &[u8],
    ecosystem: Ecosystem,
) -> Result<Vec<shared_types::dependency_insights::AdvisoryPackage>> {
    use shared_types::dependency_insights::{AdvisoryFinding, AdvisoryIdentifier, AdvisoryPackage};
    validate_record(name, bytes, ecosystem)?;
    let record: Record = serde_json::from_slice(bytes).map_err(|error| invalid(name, error))?;
    let expected = ecosystem.osv_name();
    let package_count = record
        .affected
        .iter()
        .filter(|affected| affected.package.ecosystem == expected)
        .map(|affected| affected.package.name.as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    let normalized_bound = package_count
        .checked_mul(bytes.len())
        .ok_or_else(|| invalid(name, "normalized record size overflow"))?;
    count(name, normalized_bound, MAX_NORMALIZED_BATCH_BYTES)?;
    let licence = validate_licence(name, &record)?;
    let mut aliases: Vec<_> = record.aliases.into_iter().flatten().collect();
    aliases.sort();
    aliases.dedup();
    let references = record.references.into_iter().flatten().map(|reference| reference.url);
    let absolute = references.filter(|url| url.contains(SCHEME_MARK));
    let mut links: Vec<_> = absolute.take(MAX_ADVISORY_LINKS).collect();
    links.sort();
    links.dedup();
    let summary = record.summary.into_iter().collect::<String>();
    let mut packages = std::collections::BTreeMap::<String, AdvisoryFinding>::new();
    for affected in record.affected {
        if affected.package.ecosystem != expected {
            continue;
        }
        let affected_versions: Vec<_> = affected.versions.into_iter().flatten().collect();
        count(name, affected_versions.len(), MAX_ADVISORY_AFFECTED_VERSIONS)?;
        let mut ranges = Vec::new();
        let mut fixed_versions = Vec::new();
        let (commits, listed): (Vec<_>, Vec<_>) =
            affected.ranges.into_iter().flatten().partition(|range| commit_range(range, ecosystem));
        for range in listed {
            for interval in normalized_ranges(name, range, ecosystem)? {
                if let Some(fixed) = &interval.fixed {
                    fixed_versions.push(fixed.clone());
                }
                ranges.push(interval);
                count(name, ranges.len(), MAX_NORMALIZED_RANGES)?;
            }
        }
        if ranges.is_empty() && affected_versions.is_empty() && commits.is_empty() {
            return Err(invalid(name, INVALID_RANGE_EVENTS));
        }
        fixed_versions.sort();
        fixed_versions.dedup();
        let severity =
            normalized_severity(affected.severity.as_deref().or(record.severity.as_deref()));
        let notice = notice(affected.database_specific);
        if let Some(existing) = packages.get_mut(&affected.package.name) {
            existing.notice = existing.notice.filter(|known| notice == Some(*known));
            existing.affected_ranges.extend(ranges);
            existing.affected_versions.extend(affected_versions);
            existing.fixed_versions.extend(fixed_versions);
            count(name, existing.affected_ranges.len(), MAX_NORMALIZED_RANGES)?;
            count(name, existing.affected_versions.len(), MAX_ADVISORY_AFFECTED_VERSIONS)?;
            select_severity(&mut existing.severity, severity);
        } else {
            packages.insert(
                affected.package.name,
                AdvisoryFinding {
                    identifier: AdvisoryIdentifier {
                        primary: record.id.clone(),
                        aliases: aliases.clone(),
                    },
                    affected_ranges: ranges,
                    affected_versions,
                    fixed_versions,
                    severity,
                    summary: summary.clone(),
                    links: links.clone(),
                    source_licence: licence.clone(),
                    withdrawn: record.withdrawn.is_some(),
                    notice,
                },
            );
        }
    }
    Ok(packages
        .into_iter()
        .map(|(name, mut finding)| {
            finding.affected_versions.sort();
            finding.affected_versions.dedup();
            finding.fixed_versions.sort();
            finding.fixed_versions.dedup();
            AdvisoryPackage { name, finding }
        })
        .collect())
}

fn notice(specific: Option<AffectedSpecific>) -> Option<AdvisoryNotice> {
    match specific?.informational?.as_str() {
        UNMAINTAINED_NOTICE => Some(AdvisoryNotice::Unmaintained),
        UNSOUND_NOTICE => Some(AdvisoryNotice::Unsound),
        OTHER_NOTICE => Some(AdvisoryNotice::Notice),
        _ => None,
    }
}

pub(super) enum ImportedRecord {
    Accepted(Vec<shared_types::dependency_insights::AdvisoryPackage>),
    Rejected {
        reason: DependencyInsightsRejection,
        markers: Vec<shared_types::dependency_insights::RejectedAdvisoryPackage>,
    },
}

pub(super) fn import_record(
    name: &str,
    bytes: &[u8],
    ecosystem: Ecosystem,
) -> Result<ImportedRecord> {
    match normalize_record(name, bytes, ecosystem) {
        Ok(packages) => Ok(ImportedRecord::Accepted(packages)),
        Err(Error::DependencyInsights {
            reason: reason @ DependencyInsightsRejection::AdvisoryRecordInvalid { .. },
        }) => Ok(ImportedRecord::Rejected { reason, markers: rejected_packages(bytes, ecosystem) }),
        Err(error) => Err(error),
    }
}

fn normalized_severity(values: Option<&[Severity]>) -> shared_types::AdvisorySeverity {
    use shared_types::{AdvisorySeverity, AdvisorySeverityScale};
    let mut result = AdvisorySeverity::Unavailable;
    for value in values.into_iter().flatten() {
        let scale = match value.kind.as_str() {
            "CVSS_V3" => AdvisorySeverityScale::Cvss3,
            "CVSS_V4" => AdvisorySeverityScale::Cvss4,
            _ => continue,
        };
        select_severity(
            &mut result,
            AdvisorySeverity::Known { scale, vector: value.score.clone() },
        );
    }
    result
}

fn select_severity(
    current: &mut shared_types::AdvisorySeverity,
    next: shared_types::AdvisorySeverity,
) {
    if shared_types::advisory_severity::outranks(&next, current) {
        *current = next;
    }
}

fn normalized_ranges(
    name: &str,
    range: Range,
    ecosystem: Ecosystem,
) -> Result<Vec<AdvisoryVersionRange>> {
    let kind = match range.kind.as_str() {
        "SEMVER" => AdvisoryRangeKind::Semver,
        "ECOSYSTEM" => AdvisoryRangeKind::Ecosystem,
        _ => return Err(invalid(name, INVALID_RANGE_EVENTS)),
    };
    let mut limits = Vec::new();
    let mut events = Vec::new();
    for mut event in range.events {
        if let Some(limit) = &mut event.limit {
            if limit.as_str() != OSV_UNBOUNDED_LIMIT {
                *limit = parse_range_version(name, limit, kind, ecosystem)?.1;
                text(name, limit, MAX_DEPENDENCY_VERSION_BYTES)?;
            }
            limits.push(event.limit);
            continue;
        }
        let all_versions = event.introduced.as_deref() == Some(OSV_ALL_VERSIONS);
        let raw = event
            .introduced
            .as_mut()
            .or(event.fixed.as_mut())
            .or(event.last_affected.as_mut())
            .ok_or_else(|| invalid(name, INVALID_RANGE_EVENTS))?;
        let version = if all_versions {
            None
        } else {
            let (version, stored) = parse_range_version(name, raw, kind, ecosystem)?;
            *raw = stored;
            text(name, raw, MAX_DEPENDENCY_VERSION_BYTES)?;
            Some(version)
        };
        events.push((version, event));
    }
    if limits.is_empty() {
        limits.push(None);
    }
    events.sort_by(|(left, left_event), (right, right_event)| {
        let ordering = match (left, right) {
            (Some(left), Some(right)) => left.cmp_precedence(right),
            (None, Some(_)) => std::cmp::Ordering::Less,
            (Some(_), None) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        };
        ordering
            .then_with(|| right_event.introduced.is_some().cmp(&left_event.introduced.is_some()))
    });
    let mut introduced = None;
    let mut intervals = Vec::new();
    for (_, event) in events {
        if let Some(start) = event.introduced {
            if introduced.replace(start).is_some() {
                return Err(invalid(name, INVALID_RANGE_EVENTS));
            }
        } else {
            let start = introduced.take().ok_or_else(|| invalid(name, INVALID_RANGE_EVENTS))?;
            intervals.push(AdvisoryVersionRange {
                kind,
                introduced: start,
                fixed: event.fixed,
                last_affected: event.last_affected,
                limit: None,
            });
        }
    }
    if let Some(start) = introduced {
        intervals.push(AdvisoryVersionRange {
            kind,
            introduced: start,
            fixed: None,
            last_affected: None,
            limit: None,
        });
    }
    if intervals.is_empty() {
        return Err(invalid(name, INVALID_RANGE_EVENTS));
    }
    let population = intervals
        .len()
        .checked_mul(limits.len())
        .ok_or_else(|| invalid(name, INVALID_RANGE_EVENTS))?;
    count(name, population, MAX_NORMALIZED_RANGES)?;
    let mut bounded = Vec::with_capacity(population);
    for interval in intervals {
        for limit in &limits {
            let mut interval = interval.clone();
            interval.limit = limit.clone();
            bounded.push(interval);
        }
    }
    Ok(bounded)
}

fn parse_range_version(
    name: &str,
    raw: &str,
    kind: AdvisoryRangeKind,
    ecosystem: Ecosystem,
) -> Result<(shared_types::package_versions::PackageVersion, String)> {
    let version =
        ecosystem.advisory_version(raw, kind).ok_or_else(|| invalid(name, INVALID_RANGE_EVENTS))?;
    let stored = match ecosystem {
        Ecosystem::Npm
        | Ecosystem::CratesIo
        | Ecosystem::Go
        | Ecosystem::Conan
        | Ecosystem::Vcpkg
        | Ecosystem::Other => version.to_string(),
        Ecosystem::NuGet | Ecosystem::PyPi | Ecosystem::Maven => raw.to_owned(),
    };
    Ok((version, stored))
}
