use serde::Deserialize;
use shared_errors::Result;
use shared_types::dependency_insights::{
    Ecosystem, MAX_ADVISORY_ALIASES, MAX_ADVISORY_LINKS, MAX_ADVISORY_SUMMARY_BYTES,
    MAX_DEPENDENCY_NAME_BYTES, MAX_DEPENDENCY_VERSION_BYTES,
};

use super::invalid;

pub const MAX_ADVISORY_JSON_DEPTH: usize = 32;
pub const MAX_ADVISORY_JSON_NODES: usize = 50_000;
const MAX_RECORD_COLLECTION_ITEMS: usize = 4_096;
const MAX_RECORD_STRING_BYTES: usize = 1024 * 1024;
const MAX_IDENTIFIER_BYTES: usize = 256;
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
    check_depth(name, bytes)?;
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|error| invalid(name, error))?;
    let mut nodes = 0;
    check_value(name, &value, &mut nodes)?;
    let record: Record = serde_json::from_slice(bytes).map_err(|error| invalid(name, error))?;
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
        count(name, references.len(), MAX_ADVISORY_LINKS)?;
        for reference in references {
            text(name, &reference.url, MAX_REFERENCE_BYTES)?;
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
    if record.affected.is_empty() {
        return Err(invalid(name, "advisory has no affected packages"));
    }
    for affected in record.affected {
        let expected = match ecosystem {
            Ecosystem::Npm => "npm",
            Ecosystem::CratesIo => "crates.io",
        };
        if affected.package.ecosystem != expected {
            return Err(invalid(name, "unexpected ecosystem"));
        }
        text(name, &affected.package.name, MAX_DEPENDENCY_NAME_BYTES)?;
        severity(name, affected.severity)?;
        let mut version_evidence = 0;
        if let Some(versions) = affected.versions {
            for version in versions {
                text(name, &version, MAX_DEPENDENCY_VERSION_BYTES)?;
                version_evidence += 1;
            }
        }
        if let Some(ranges) = affected.ranges {
            for range in ranges {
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
        if version_evidence == 0 {
            return Err(invalid(name, "missing affected version evidence"));
        }
    }
    Ok(())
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

fn identifier(name: &str, value: &str) -> Result<()> {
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

fn check_value(name: &str, value: &serde_json::Value, nodes: &mut usize) -> Result<()> {
    *nodes += 1;
    count(name, *nodes, MAX_ADVISORY_JSON_NODES)?;
    match value {
        serde_json::Value::Array(values) => {
            count(name, values.len(), MAX_RECORD_COLLECTION_ITEMS)?;
            for value in values {
                check_value(name, value, nodes)?;
            }
        }
        serde_json::Value::Object(values) => {
            count(name, values.len(), MAX_RECORD_COLLECTION_ITEMS)?;
            for (key, value) in values {
                count(name, key.len(), MAX_RECORD_STRING_BYTES)?;
                check_value(name, value, nodes)?;
            }
        }
        serde_json::Value::String(value) => count(name, value.len(), MAX_RECORD_STRING_BYTES)?,
        _ => {}
    }
    Ok(())
}

fn check_depth(name: &str, bytes: &[u8]) -> Result<()> {
    let mut depth = 0_usize;
    let mut string = false;
    let mut escaped = false;
    for byte in bytes {
        if string {
            if escaped {
                escaped = false;
            } else if *byte == b'\\' {
                escaped = true;
            } else if *byte == b'"' {
                string = false;
            }
        } else {
            match byte {
                b'"' => string = true,
                b'[' | b'{' => {
                    depth += 1;
                    count(name, depth, MAX_ADVISORY_JSON_DEPTH)?;
                }
                b']' | b'}' => {
                    depth = depth
                        .checked_sub(1)
                        .ok_or_else(|| invalid(name, "invalid JSON nesting"))?;
                }
                _ => {}
            }
        }
    }
    Ok(())
}

const MAX_NORMALIZED_RANGES: usize = 256;
const MAX_NORMALIZED_BATCH_BYTES: usize = 16 * 1024 * 1024;
const MAX_LICENCE_BYTES: usize = 4_096;
const MISSING_LICENCE: &str = "record has no explicit licence attribution";
const UNREPRESENTABLE_RANGE: &str = "shared range contract cannot represent exact versions, last_affected, limit, or non-SEMVER ranges";

pub(super) fn normalize_record(
    name: &str,
    bytes: &[u8],
    ecosystem: Ecosystem,
) -> Result<Vec<shared_types::dependency_insights::AdvisoryPackage>> {
    use shared_types::dependency_insights::{
        AdvisoryFinding, AdvisoryIdentifier, AdvisoryPackage, AdvisoryVersionRange,
    };
    validate_record(name, bytes, ecosystem)?;
    let record: Record = serde_json::from_slice(bytes).map_err(|error| invalid(name, error))?;
    let normalized_bound = record
        .affected
        .len()
        .checked_mul(bytes.len())
        .ok_or_else(|| invalid(name, "normalized record size overflow"))?;
    count(name, normalized_bound, MAX_NORMALIZED_BATCH_BYTES)?;
    let database_licence = record.database_specific.and_then(|value| value.license);
    let licence = match (record.license, database_licence) {
        (Some(first), Some(second)) if first != second => {
            return Err(invalid(name, "conflicting licence attribution"))
        }
        (Some(value), _) | (None, Some(value)) => value,
        (None, None) => return Err(invalid(name, MISSING_LICENCE)),
    };
    text(name, &licence, MAX_LICENCE_BYTES)?;
    let mut aliases: Vec<_> = record.aliases.into_iter().flatten().collect();
    aliases.sort();
    aliases.dedup();
    let mut links: Vec<_> =
        record.references.into_iter().flatten().map(|reference| reference.url).collect();
    links.sort();
    links.dedup();
    let summary = record.summary.into_iter().collect::<String>();
    let mut packages = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for affected in record.affected {
        if !seen.insert(affected.package.name.clone()) {
            return Err(invalid(name, "duplicate affected package"));
        }
        if affected.versions.as_ref().is_some_and(|versions| !versions.is_empty()) {
            return Err(invalid(name, UNREPRESENTABLE_RANGE));
        }
        let mut ranges = Vec::new();
        let mut fixed_versions = Vec::new();
        for range in affected.ranges.into_iter().flatten() {
            if range.kind != "SEMVER" {
                return Err(invalid(name, UNREPRESENTABLE_RANGE));
            }
            let mut introduced = None;
            for event in range.events {
                if event.last_affected.is_some() || event.limit.is_some() {
                    return Err(invalid(name, UNREPRESENTABLE_RANGE));
                }
                if let Some(version) = event.introduced {
                    if introduced.replace(version).is_some() {
                        return Err(invalid(name, "overlapping introduced events"));
                    }
                }
                if let Some(fixed) = event.fixed {
                    let start = introduced
                        .take()
                        .ok_or_else(|| invalid(name, "fixed event without introduced event"))?;
                    fixed_versions.push(fixed.clone());
                    ranges.push(AdvisoryVersionRange { introduced: start, fixed: Some(fixed) });
                }
                count(name, ranges.len(), MAX_NORMALIZED_RANGES)?;
            }
            if let Some(start) = introduced {
                ranges.push(AdvisoryVersionRange { introduced: start, fixed: None });
            }
            count(name, ranges.len(), MAX_NORMALIZED_RANGES)?;
        }
        if ranges.is_empty() {
            return Err(invalid(name, "missing representable affected ranges"));
        }
        fixed_versions.sort();
        fixed_versions.dedup();
        let severity =
            normalized_severity(name, affected.severity.as_ref().or(record.severity.as_ref()))?;
        packages.push(AdvisoryPackage {
            name: affected.package.name,
            finding: AdvisoryFinding {
                identifier: AdvisoryIdentifier {
                    primary: record.id.clone(),
                    aliases: aliases.clone(),
                },
                affected_ranges: ranges,
                fixed_versions,
                severity,
                summary: summary.clone(),
                links: links.clone(),
                source_licence: licence.clone(),
                withdrawn: record.withdrawn.is_some(),
            },
        });
    }
    Ok(packages)
}

fn normalized_severity(
    name: &str,
    values: Option<&Vec<Severity>>,
) -> Result<shared_types::AdvisorySeverity> {
    use shared_types::{AdvisorySeverity, AdvisorySeverityScale};
    let mut result = AdvisorySeverity::Unavailable;
    for value in values.into_iter().flatten() {
        let scale = match value.kind.as_str() {
            "CVSS_V3" => AdvisorySeverityScale::Cvss3,
            "CVSS_V4" => AdvisorySeverityScale::Cvss4,
            _ => return Ok(AdvisorySeverity::Unavailable),
        };
        let next = AdvisorySeverity::Known { scale, vector: value.score.clone() };
        if result != AdvisorySeverity::Unavailable && result != next {
            return Err(invalid(name, "multiple severity vectors cannot fit the shared contract"));
        }
        result = next;
    }
    Ok(result)
}
