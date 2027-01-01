use std::collections::{BTreeMap, BTreeSet};

use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::advisory_severity::outranks;
use shared_types::dependency_insights::*;
use shared_types::package_versions::PackageVersion;
use store::advisory::AdvisoryStore;
use text_sources::copy;

pub const MAX_MATCH_RANGES: usize = 256;
pub const MAX_MATCH_TEXT_BYTES: usize = 4_096;
const NPM_VERSION_PREFIX: char = 'v';
const OSV_ALL_VERSIONS: &str = "0";
const OSV_UNBOUNDED_LIMIT: &str = "*";
const MATCH_OPERATION: &str = "dependency matcher";
const LICENCE_CONJUNCTION: &str = " AND ";
const LICENCE_GROUP_OPEN: char = '(';
const LICENCE_GROUP_CLOSE: char = ')';

pub fn bundle_provenance(rows: &[DependencyInsight]) -> Result<Vec<AdvisoryBundleProvenance>> {
    validate_population(rows)?;
    let bundles: BTreeSet<_> =
        rows.iter().map(|row| (row.identity.ecosystem, &row.provenance)).collect();
    Ok(bundles
        .into_iter()
        .map(|(ecosystem, provenance)| AdvisoryBundleProvenance {
            ecosystem,
            provenance: provenance.clone(),
        })
        .collect())
}

pub fn match_pair(
    store: &AdvisoryStore,
    base: &[DependencyInsight],
    head: &[DependencyInsight],
    now_millis: i64,
) -> Result<(Vec<DependencyInsight>, Vec<DependencyInsight>)> {
    validate_population(base)?;
    validate_population(head)?;
    let ecosystems: BTreeSet<_> =
        base.iter().chain(head).map(|row| row.identity.ecosystem).collect();
    let mut reader = store.reader(now_millis)?;
    let mut provenance = BTreeMap::new();
    for ecosystem in ecosystems {
        provenance.insert(ecosystem, reader.provenance(ecosystem)?);
    }
    let mut matched = Vec::new();
    for side in [base, head] {
        let mut rows = Vec::with_capacity(side.len());
        for row in side {
            let evidence = provenance
                .get(&row.identity.ecosystem)
                .ok_or_else(|| invalid(copy::INVALID_INPUT))?;
            let findings = if names_public_package(row)
                && version_known(row)
                && evidence.freshness == AdvisoryFreshness::Fresh
            {
                reader.lookup(row.identity.ecosystem, &row.identity.name)?
            } else {
                Vec::new()
            };
            let mut matched_row = match_insight(row, &findings, evidence)?;
            if names_public_package(row) && evidence.freshness == AdvisoryFreshness::Fresh {
                let identifiers =
                    reader.rejected_identifiers(row.identity.ecosystem, &row.identity.name)?;
                if !identifiers.is_empty() {
                    let mut merged: BTreeSet<String> = identifiers.into_iter().collect();
                    if let Some(DependencyInsightFailureReason::RejectedAdvisoryRecords {
                        identifiers: matched,
                    }) = matched_row.failure_reason.take()
                    {
                        merged.extend(matched);
                    }
                    matched_row.status = DependencyInsightStatus::Failed;
                    matched_row.failure_reason =
                        Some(DependencyInsightFailureReason::RejectedAdvisoryRecords {
                            identifiers: merged.into_iter().take(MAX_ADVISORY_FINDINGS).collect(),
                        });
                }
            }
            rows.push(matched_row);
        }
        matched.push(rows);
    }
    let mut sides = matched.into_iter();
    let base = sides.next().ok_or_else(|| invalid(copy::INVALID_INPUT))?;
    let head = sides.next().ok_or_else(|| invalid(copy::INVALID_INPUT))?;
    Ok((base, head))
}

fn registry_assumed(row: &DependencyInsight) -> bool {
    row.unsupported_reason == Some(DependencyUnsupportedReason::RegistryNotDeclared)
}

pub(crate) fn names_public_package(row: &DependencyInsight) -> bool {
    row.identity.source == PackageSource::Registry || registry_assumed(row)
}

pub(crate) fn version_known(row: &DependencyInsight) -> bool {
    row.resolution_state == ResolutionState::Resolved
        || registry_assumed(row) && row.resolved.is_some()
}

pub fn match_insight(
    input: &DependencyInsight,
    records: &[AdvisoryFinding],
    provenance: &AdvisoryProvenance,
) -> Result<DependencyInsight> {
    validate_input(input)?;
    validate_provenance_bounds(provenance)?;
    if records.len() > MAX_ADVISORY_FINDINGS {
        return Err(invalid(copy::INVALID_INPUT));
    }
    let mut output = input.clone();
    output.findings.clear();
    output.failure_reason = None;
    output.provenance = provenance.clone();
    if !names_public_package(input) {
        output.status = DependencyInsightStatus::Unsupported;
        return Ok(output);
    }
    if !input.identity.ecosystem.has_public_data() {
        output.status = DependencyInsightStatus::Unknown;
        return Ok(output);
    }
    if !registry_assumed(input)
        && matches!(
            input.status,
            DependencyInsightStatus::Failed
                | DependencyInsightStatus::Offline
                | DependencyInsightStatus::Stale
                | DependencyInsightStatus::Unsupported
        )
    {
        return Ok(output);
    }
    output.status = match provenance.freshness {
        AdvisoryFreshness::Absent => DependencyInsightStatus::Offline,
        AdvisoryFreshness::Stale => DependencyInsightStatus::Stale,
        AdvisoryFreshness::Invalid => DependencyInsightStatus::Failed,
        AdvisoryFreshness::Fresh => DependencyInsightStatus::Unknown,
    };
    if provenance.freshness != AdvisoryFreshness::Fresh || !version_known(input) {
        return Ok(output);
    }
    validate_provenance(provenance)?;
    let resolved = input.resolved.as_ref().ok_or_else(|| invalid(copy::INVALID_INPUT))?;
    let version =
        parse_version(input.identity.ecosystem, &resolved.version, AdvisoryRangeKind::Semver)?;
    let mut rejected = BTreeSet::new();
    let mut unclear = false;
    for record in records {
        validate_finding(record)?;
        if record.withdrawn {
            continue;
        }
        if input.identity.ecosystem == Ecosystem::PyPi
            && record.affected_ranges.is_empty()
            && record.affected_versions.is_empty()
        {
            unclear = true;
            continue;
        }
        match record_affects(input.identity.ecosystem, record, &version) {
            Ok(true) => output.findings.push(record.clone()),
            Ok(false) => {}
            Err(Error::DependencyInsights { .. }) => {
                rejected.insert(record.identifier.primary.clone());
            }
            Err(error) => return Err(error),
        }
    }
    output.findings = match deduplicate_findings(&output.findings) {
        Ok(findings) => findings,
        Err(Error::DependencyInsights { .. }) => {
            rejected
                .extend(output.findings.iter().map(|finding| finding.identifier.primary.clone()));
            Vec::new()
        }
        Err(error) => return Err(error),
    };
    output.status = match (output.findings.is_empty(), unclear) {
        (false, _) => DependencyInsightStatus::Vulnerable,
        (true, true) => DependencyInsightStatus::Unknown,
        (true, false) => DependencyInsightStatus::Clear,
    };
    if !rejected.is_empty() {
        output.status = DependencyInsightStatus::Failed;
        output.failure_reason = Some(DependencyInsightFailureReason::RejectedAdvisoryRecords {
            identifiers: rejected.into_iter().collect(),
        });
    }
    Ok(output)
}

pub fn clears_advisory(
    ecosystem: Ecosystem,
    record: &AdvisoryFinding,
    version: &str,
) -> Result<bool> {
    let version = parse_version(ecosystem, version, AdvisoryRangeKind::Semver)?;
    Ok(!record_affects(ecosystem, record, &version)?)
}

pub fn first_clear_version<'a>(
    ecosystem: Ecosystem,
    records: impl Iterator<Item = &'a AdvisoryFinding> + Clone,
    installed: &str,
) -> Option<&'a str> {
    let parsed = |raw: &str| ecosystem.advisory_version(raw, AdvisoryRangeKind::Semver);
    let installed = parsed(installed)?;
    records
        .clone()
        .flat_map(|record| &record.fixed_versions)
        .filter_map(|fixed| Some((parsed(fixed)?, fixed.as_str())))
        .filter(|(version, fixed)| {
            version.cmp_precedence(&installed).is_gt()
                && records.clone().all(|record| {
                    clears_advisory(ecosystem, record, fixed).is_ok_and(|clears| clears)
                })
        })
        .min_by(|(left, _), (right, _)| left.cmp_precedence(right))
        .map(|(_, fixed)| fixed)
}

fn record_affects(
    ecosystem: Ecosystem,
    record: &AdvisoryFinding,
    version: &PackageVersion,
) -> Result<bool> {
    if record.affected_ranges.is_empty() && record.affected_versions.is_empty() {
        return Err(invalid(copy::INVALID_RANGE_DEPENDENCY_INSIGHTS));
    }
    for fixed in &record.fixed_versions {
        parse_version(ecosystem, fixed, AdvisoryRangeKind::Semver)?;
    }
    let mut affected = false;
    for exact in &record.affected_versions {
        let canonical = match ecosystem {
            Ecosystem::Npm => match exact.strip_prefix(NPM_VERSION_PREFIX) {
                Some(canonical) => canonical,
                None => exact.as_str(),
            },
            Ecosystem::CratesIo
            | Ecosystem::NuGet
            | Ecosystem::PyPi
            | Ecosystem::Go
            | Ecosystem::Maven
            | Ecosystem::Conan
            | Ecosystem::Vcpkg
            | Ecosystem::Other => exact.as_str(),
        };
        if matches!(ecosystem, Ecosystem::PyPi | Ecosystem::Maven)
            && ecosystem.version(canonical).is_none()
        {
            continue;
        }
        affected |= parse_version(ecosystem, canonical, AdvisoryRangeKind::Ecosystem)?
            .cmp_precedence(version)
            .is_eq();
    }
    for range in &record.affected_ranges {
        affected |= range_contains(ecosystem, range, version)?;
    }
    Ok(affected)
}

fn range_contains(
    ecosystem: Ecosystem,
    range: &AdvisoryVersionRange,
    version: &PackageVersion,
) -> Result<bool> {
    let parse = |raw: &str| parse_version(ecosystem, raw, range.kind);
    if range.fixed.is_some() && range.last_affected.is_some() {
        return Err(invalid(copy::INVALID_RANGE_DEPENDENCY_INSIGHTS));
    }
    let introduced =
        if range.introduced == OSV_ALL_VERSIONS { None } else { Some(parse(&range.introduced)?) };
    let fixed = range.fixed.as_deref().map(parse).transpose()?;
    let last = range.last_affected.as_deref().map(parse).transpose()?;
    let limit = match range.limit.as_deref() {
        None | Some(OSV_UNBOUNDED_LIMIT) => None,
        Some(value) => Some(parse(value)?),
    };
    if let Some(start) = &introduced {
        if fixed.as_ref().is_some_and(|end| start.cmp_precedence(end).is_gt())
            || last.as_ref().is_some_and(|end| start.cmp_precedence(end).is_gt())
        {
            return Err(invalid(copy::INVALID_RANGE_DEPENDENCY_INSIGHTS));
        }
        if fixed.as_ref().is_some_and(|end| start.cmp_precedence(end).is_eq())
            || limit.as_ref().is_some_and(|end| start.cmp_precedence(end).is_ge())
        {
            return Ok(false);
        }
    }
    Ok(introduced.as_ref().is_none_or(|start| version.cmp_precedence(start).is_ge())
        && fixed.as_ref().is_none_or(|end| version.cmp_precedence(end).is_lt())
        && last.as_ref().is_none_or(|end| version.cmp_precedence(end).is_le())
        && limit.as_ref().is_none_or(|end| version.cmp_precedence(end).is_lt()))
}

pub(crate) fn invalid(detail: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::AdvisoryRecordInvalid {
            identifier: MATCH_OPERATION.to_owned(),
            detail: detail.to_owned(),
        },
    }
}

pub(crate) fn validate_population(rows: &[DependencyInsight]) -> Result<()> {
    if rows.len() > MAX_DEPENDENCY_INSIGHTS {
        return Err(invalid(copy::INVALID_INPUT));
    }
    for row in rows {
        validate_input(row)?;
    }
    Ok(())
}

fn validate_provenance_bounds(provenance: &AdvisoryProvenance) -> Result<()> {
    if let Some(digest) = &provenance.bundle_revision_sha256 {
        text(digest, ADVISORY_BUNDLE_DIGEST_HEX_LENGTH)?;
    }
    Ok(())
}

pub fn is_matchable(input: &DependencyInsight) -> bool {
    validate_input(input).is_ok()
}

fn validate_input(input: &DependencyInsight) -> Result<()> {
    validate_identity(&input.identity)?;
    validate_provenance_bounds(&input.provenance)?;
    if input.declared.raw.len() > MAX_MATCH_TEXT_BYTES
        || input.findings.len() > MAX_ADVISORY_FINDINGS
    {
        return Err(invalid(copy::INVALID_INPUT));
    }
    if let Some(resolved) = &input.resolved {
        text(&resolved.version, MAX_DEPENDENCY_VERSION_BYTES)?;
        text(&resolved.lockfile_path, MAX_DEPENDENCY_PATH_BYTES)?;
    }
    for version in [&input.releases.latest_within_constraint, &input.releases.latest_stable_overall]
        .into_iter()
        .flatten()
    {
        text(version, MAX_DEPENDENCY_VERSION_BYTES)?;
    }
    for finding in &input.findings {
        validate_finding(finding)?;
    }
    if let Some(DependencyInsightFailureReason::RejectedAdvisoryRecords { identifiers }) =
        &input.failure_reason
    {
        if input.status != DependencyInsightStatus::Failed
            || identifiers.is_empty()
            || identifiers.len() > MAX_ADVISORY_FINDINGS
        {
            return Err(invalid(copy::INVALID_INPUT));
        }
        for identifier in identifiers {
            text(identifier, MAX_DEPENDENCY_NAME_BYTES)?;
        }
    }
    Ok(())
}

fn validate_identity(identity: &DependencyIdentity) -> Result<()> {
    text(&identity.name, MAX_DEPENDENCY_NAME_BYTES)?;
    if let Some(alias) = &identity.alias_of {
        text(alias, MAX_DEPENDENCY_NAME_BYTES)?;
    }
    if let Some(version) = &identity.version {
        text(version, MAX_DEPENDENCY_VERSION_BYTES)?;
    }
    text(&identity.manifest_path, MAX_DEPENDENCY_PATH_BYTES)?;
    if identity.workspace_root.len() > MAX_DEPENDENCY_PATH_BYTES {
        return Err(invalid(copy::INVALID_INPUT));
    }
    Ok(())
}

pub(crate) fn validate_provenance(provenance: &AdvisoryProvenance) -> Result<()> {
    let digest =
        provenance.bundle_revision_sha256.as_deref().ok_or_else(|| invalid(copy::INVALID_INPUT))?;
    if digest.len() != ADVISORY_BUNDLE_DIGEST_HEX_LENGTH
        || !digest.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        || !provenance.fetched_at_millis.is_some_and(|timestamp| timestamp >= 0)
    {
        return Err(invalid(copy::INVALID_INPUT));
    }
    Ok(())
}

fn text(value: &str, maximum: usize) -> Result<()> {
    if value.is_empty() || value.len() > maximum || value.chars().any(char::is_control) {
        return Err(invalid(copy::INVALID_INPUT));
    }
    Ok(())
}

fn parse_version(
    ecosystem: Ecosystem,
    raw: &str,
    kind: AdvisoryRangeKind,
) -> Result<PackageVersion> {
    text(raw, MAX_DEPENDENCY_VERSION_BYTES)?;
    ecosystem
        .advisory_version(raw, kind)
        .ok_or_else(|| invalid(copy::INVALID_RANGE_DEPENDENCY_INSIGHTS))
}

pub(crate) fn validate_finding(finding: &AdvisoryFinding) -> Result<()> {
    text(&finding.identifier.primary, MAX_DEPENDENCY_VERSION_BYTES)?;
    if finding.identifier.aliases.len() > MAX_ADVISORY_ALIASES
        || finding.affected_ranges.len() > MAX_MATCH_RANGES
        || finding.affected_versions.len() > MAX_ADVISORY_AFFECTED_VERSIONS
        || finding.fixed_versions.len() > MAX_MATCH_RANGES
        || finding.links.len() > MAX_ADVISORY_LINKS
        || finding.summary.len() > MAX_ADVISORY_SUMMARY_BYTES
        || finding.source_licence.len() > MAX_MATCH_TEXT_BYTES
    {
        return Err(invalid(copy::INVALID_INPUT));
    }
    for alias in &finding.identifier.aliases {
        text(alias, MAX_DEPENDENCY_VERSION_BYTES)?;
    }
    for link in &finding.links {
        text(link, MAX_MATCH_TEXT_BYTES)?;
    }
    for range in &finding.affected_ranges {
        text(&range.introduced, MAX_DEPENDENCY_VERSION_BYTES)?;
        for endpoint in [&range.fixed, &range.last_affected, &range.limit].into_iter().flatten() {
            text(endpoint, MAX_DEPENDENCY_VERSION_BYTES)?;
        }
    }
    for version in &finding.affected_versions {
        text(version, MAX_DEPENDENCY_VERSION_BYTES)?;
    }
    if let AdvisorySeverity::Known { vector, .. } = &finding.severity {
        text(vector, MAX_MATCH_TEXT_BYTES)?;
    }
    Ok(())
}

pub(crate) fn identifier_groups(findings: &[AdvisoryFinding]) -> Result<Vec<AdvisoryIdentifier>> {
    if findings.len() > MAX_ADVISORY_FINDINGS {
        return Err(invalid(copy::INVALID_INPUT));
    }
    let mut groups: Vec<BTreeSet<String>> = Vec::new();
    for finding in findings {
        validate_finding(finding)?;
        let mut names: BTreeSet<_> = finding.identifier.aliases.iter().cloned().collect();
        names.insert(finding.identifier.primary.clone());
        let mut index = 0;
        while index < groups.len() {
            if !groups[index].is_disjoint(&names) {
                names.extend(groups.remove(index));
                index = 0;
            } else {
                index += 1;
            }
        }
        if names.len() > MAX_ADVISORY_ALIASES + 1 {
            return Err(invalid(copy::INVALID_INPUT));
        }
        groups.push(names);
    }
    let mut identifiers = Vec::new();
    for names in groups {
        let mut names = names.into_iter();
        let primary = names.next().ok_or_else(|| invalid(copy::INVALID_INPUT))?;
        identifiers.push(AdvisoryIdentifier::canonical(&primary, names));
    }
    identifiers.sort();
    Ok(identifiers)
}

fn conjoin_licences(licences: BTreeSet<String>) -> String {
    let compound = licences.len() > 1;
    licences
        .into_iter()
        .map(|licence| {
            if compound && licence.contains(char::is_whitespace) {
                format!("{LICENCE_GROUP_OPEN}{licence}{LICENCE_GROUP_CLOSE}")
            } else {
                licence
            }
        })
        .collect::<Vec<_>>()
        .join(LICENCE_CONJUNCTION)
}

fn deduplicate_findings(findings: &[AdvisoryFinding]) -> Result<Vec<AdvisoryFinding>> {
    let mut result = Vec::new();
    for identifier in identifier_groups(findings)? {
        let mut members: Vec<_> = findings
            .iter()
            .filter(|finding| identifier.matches(&finding.identifier.primary))
            .collect();
        members.sort_by(|left, right| left.identifier.cmp(&right.identifier));
        let first = members.first().ok_or_else(|| invalid(copy::INVALID_INPUT))?;
        let mut merged = (**first).clone();
        merged.identifier = identifier;
        let mut licences = BTreeSet::from([first.source_licence.clone()]);
        for member in members.into_iter().skip(1) {
            merged.notice = merged.notice.filter(|known| member.notice == Some(*known));
            for range in &member.affected_ranges {
                if !merged.affected_ranges.contains(range) {
                    merged.affected_ranges.push(range.clone());
                }
            }
            for version in &member.affected_versions {
                if !merged.affected_versions.contains(version) {
                    merged.affected_versions.push(version.clone());
                }
            }
            for fixed in &member.fixed_versions {
                if !merged.fixed_versions.contains(fixed) {
                    merged.fixed_versions.push(fixed.clone());
                }
            }
            for link in &member.links {
                if !merged.links.contains(link) {
                    merged.links.push(link.clone());
                }
            }
            if outranks(&member.severity, &merged.severity) {
                merged.severity = member.severity.clone();
            }
            licences.insert(member.source_licence.clone());
        }
        merged.source_licence = conjoin_licences(licences);
        merged.affected_versions.sort();
        merged.fixed_versions.sort();
        merged.links.sort();
        validate_finding(&merged)?;
        result.push(merged);
    }
    Ok(result)
}
