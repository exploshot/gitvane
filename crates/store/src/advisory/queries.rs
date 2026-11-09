use std::collections::{BTreeMap, BTreeSet};

use shared_errors::Result;
use shared_types::{AdvisoryFinding, DEPENDENCY_ECOSYSTEMS, Ecosystem, MAX_ADVISORY_FINDINGS};

use super::records::{self, AdvisoryPackage, AdvisoryProvenanceRecord, MAX_METADATA_BYTES};
use super::{INVALID_STATE, database_error, invalid};
use crate::engine::{
    ADVISORY_PACKAGES, ADVISORY_PROVENANCE, ADVISORY_REJECTED, RecordKey, Snapshot, WriteSet,
};

const JSON_OVERSIZED: &str = "stored advisory metadata exceeds its bound";

pub(super) fn ecosystem_prefix(ecosystem: Ecosystem) -> RecordKey {
    RecordKey::new().text(ecosystem.name())
}

fn name_prefix(ecosystem: Ecosystem, normalized_name: &str) -> RecordKey {
    ecosystem_prefix(ecosystem).text(normalized_name)
}

pub(super) fn package_key(
    ecosystem: Ecosystem,
    normalized_name: &str,
    identifier: &str,
) -> RecordKey {
    name_prefix(ecosystem, normalized_name).text(identifier)
}

pub(super) fn rejected_key(
    ecosystem: Ecosystem,
    normalized_name: &str,
    identifier: &str,
) -> RecordKey {
    package_key(ecosystem, normalized_name, identifier)
}

pub(super) fn provenance(
    snapshot: &Snapshot,
    ecosystem: Ecosystem,
) -> Result<Option<AdvisoryProvenanceRecord>> {
    Ok(snapshot.get(&ADVISORY_PROVENANCE, &ecosystem_prefix(ecosystem))?.map(|record| record.value))
}

pub(super) fn occupied_bytes(snapshot: &Snapshot) -> Result<u64> {
    occupied_bytes_of(snapshot, &DEPENDENCY_ECOSYSTEMS)
}

pub(super) fn occupied_bytes_excluding(snapshot: &Snapshot, excluded: Ecosystem) -> Result<u64> {
    let retained: Vec<Ecosystem> =
        DEPENDENCY_ECOSYSTEMS.iter().copied().filter(|ecosystem| *ecosystem != excluded).collect();
    occupied_bytes_of(snapshot, &retained)
}

fn occupied_bytes_of(snapshot: &Snapshot, ecosystems: &[Ecosystem]) -> Result<u64> {
    let mut total = 0u64;
    for ecosystem in ecosystems {
        if let Some(record) = provenance(snapshot, *ecosystem)? {
            total =
                total.checked_add(record.occupied_bytes).ok_or_else(|| invalid(INVALID_STATE))?;
        }
    }
    Ok(total)
}

pub(super) fn aliases_by_identifier(
    grouped: &BTreeMap<(String, String), AdvisoryPackage>,
) -> BTreeMap<String, BTreeSet<String>> {
    let mut aliases: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for package in grouped.values() {
        aliases
            .entry(package.finding.identifier.primary.clone())
            .or_default()
            .extend(package.finding.identifier.aliases.iter().cloned());
    }
    aliases
}

pub(super) fn rejected_identifiers(
    snapshot: &Snapshot,
    ecosystem: Ecosystem,
    name: &str,
) -> Result<Vec<String>> {
    let normalized_name = records::normalized_package_name(ecosystem, name);
    let rows =
        snapshot.scan_prefix(&ADVISORY_REJECTED, &name_prefix(ecosystem, &normalized_name))?;
    if rows.len() > MAX_ADVISORY_FINDINGS {
        return Err(invalid(records::COUNT_EXCEEDED));
    }
    let mut identifiers = Vec::with_capacity(rows.len());
    for (_, record) in rows {
        let (identifier, code) = record.value;
        records::text(&identifier, shared_types::MAX_DEPENDENCY_NAME_BYTES)?;
        if code != shared_types::AdvisoryRejectionCode::AdvisoryRecordInvalid.name() {
            return Err(invalid(INVALID_STATE));
        }
        identifiers.push(identifier);
    }
    Ok(identifiers)
}

pub(super) fn lookup(
    snapshot: &Snapshot,
    ecosystem: Ecosystem,
    name: &str,
) -> Result<Vec<AdvisoryFinding>> {
    let normalized_name = records::normalized_package_name(ecosystem, name);
    let rows =
        snapshot.scan_prefix(&ADVISORY_PACKAGES, &name_prefix(ecosystem, &normalized_name))?;
    if rows.len() > MAX_ADVISORY_FINDINGS {
        return Err(invalid(records::COUNT_EXCEEDED));
    }
    rows.into_iter()
        .map(|(_, record)| {
            let stored = record.value;
            if records::normalized_package_name(ecosystem, &stored.name) != normalized_name
                || stored.finding_json.len() > MAX_METADATA_BYTES
            {
                return Err(invalid(JSON_OVERSIZED));
            }
            let finding: AdvisoryFinding =
                serde_json::from_str(&stored.finding_json).map_err(database_error)?;
            let package = AdvisoryPackage { name: name.to_string(), finding };
            records::validate(&package)?;
            Ok(package.finding)
        })
        .collect()
}

pub(super) fn revalidate(
    snapshot: &Snapshot,
    ecosystem: Ecosystem,
    revision: &str,
    fetched_at: i64,
) -> Result<WriteSet> {
    let key = ecosystem_prefix(ecosystem);
    let current = snapshot
        .get(&ADVISORY_PROVENANCE, &key)?
        .filter(|record| record.value.revision == revision && record.value.fetched_at <= fetched_at)
        .ok_or_else(|| invalid(INVALID_STATE))?;
    let mut writes = WriteSet::new();
    writes.put_if(
        &ADVISORY_PROVENANCE,
        &key,
        current.version,
        &AdvisoryProvenanceRecord { fetched_at, ..current.value },
    )?;
    Ok(writes)
}
