use serde::Deserialize;
use shared_errors::Error;
use shared_types::{
    DependencyCooldown, DependencyPolicy, DependencyPolicyState, Ecosystem, PolicyKind, PolicyScope,
};

use super::{
    keyspace::{split_record, stored_record},
    registry::DEPENDENCY_POLICIES,
    table::{EngineTable, rewrite_keyspace},
};
use crate::error::{store_err, store_failure};

const LEGACY_VALUE_FORMAT: u8 = 1;
const LEGACY_GROUP_SEPARATOR: char = ':';
const LEGACY_KIND_LABELS: [(&str, PolicyKind); 4] = [
    ("defer", PolicyKind::Defer),
    ("skip", PolicyKind::Skip),
    ("stay", PolicyKind::Stay),
    ("waiver", PolicyKind::Waiver),
];

#[derive(Deserialize)]
struct LegacyPolicy {
    _id: String,
    group: String,
    kind: PolicyKind,
    ecosystem: Ecosystem,
    package: String,
    manifest: Option<String>,
    version: String,
    until_day: Option<i64>,
    reason: String,
    scope: PolicyScope,
    set_by: String,
    set_at_day: i64,
    next_version: Option<String>,
    advisory: Option<String>,
}

#[derive(Deserialize)]
struct LegacyState {
    policies: Vec<LegacyPolicy>,
    cooldown: DependencyCooldown,
}

pub(super) fn migrate_dependency_policies(table: &mut EngineTable<'_>) -> Result<(), Error> {
    rewrite_keyspace(table, &DEPENDENCY_POLICIES, upgraded_record)
}

fn malformed_group() -> Error {
    store_failure("migrate", DEPENDENCY_POLICIES.name(), "legacy policy group key malformed")
}

fn head_kind(legacy: &LegacyPolicy) -> Result<PolicyKind, Error> {
    let (label, tail) =
        legacy.group.split_once(LEGACY_GROUP_SEPARATOR).ok_or_else(malformed_group)?;
    let kind = LEGACY_KIND_LABELS
        .iter()
        .find(|(known, _)| *known == label)
        .map(|(_, kind)| *kind)
        .ok_or_else(|| {
            store_failure("migrate", DEPENDENCY_POLICIES.name(), "legacy policy group kind unknown")
        })?;
    let separator = LEGACY_GROUP_SEPARATOR;
    let ecosystem = legacy.ecosystem.name();
    let package = &legacy.package;
    let expected = match &legacy.manifest {
        Some(manifest) => format!("{ecosystem}{separator}{package}{separator}{manifest}"),
        None => format!("{ecosystem}{separator}{package}"),
    };
    if tail != expected {
        return Err(malformed_group());
    }
    Ok(kind)
}

fn upgraded_policy(legacy: LegacyPolicy) -> Result<DependencyPolicy, Error> {
    Ok(DependencyPolicy {
        head_kind: head_kind(&legacy)?,
        kind: legacy.kind,
        ecosystem: legacy.ecosystem,
        package: legacy.package,
        manifest: legacy.manifest,
        version: legacy.version,
        until_day: legacy.until_day,
        reason: legacy.reason,
        scope: legacy.scope,
        set_by: legacy.set_by,
        set_at_day: legacy.set_at_day,
        next_version: legacy.next_version,
        advisory: legacy.advisory,
    })
}

fn upgraded_record(stored: &[u8]) -> Result<Vec<u8>, Error> {
    let (version, value) = split_record(stored, DEPENDENCY_POLICIES.name())?;
    let (format, payload) = value.split_first().ok_or_else(|| {
        store_failure("migrate", DEPENDENCY_POLICIES.name(), "value format byte missing")
    })?;
    if *format != LEGACY_VALUE_FORMAT {
        return Err(Error::Migration {
            version_found: u32::from(*format),
            version_expected: u32::from(LEGACY_VALUE_FORMAT),
        });
    }
    let legacy: LegacyState =
        postcard::from_bytes(payload).map_err(store_err("decode", DEPENDENCY_POLICIES.name()))?;
    let state = DependencyPolicyState {
        policies: legacy
            .policies
            .into_iter()
            .map(upgraded_policy)
            .collect::<Result<Vec<_>, Error>>()?,
        cooldown: legacy.cooldown,
    };
    Ok(stored_record(version, &DEPENDENCY_POLICIES.encode_value(&state)?))
}
