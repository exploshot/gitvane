use std::collections::HashMap;

use diesel::prelude::*;
use diesel::sql_types::BigInt;
use diesel_migrations::MigrationHarness;
use shared_errors::Result;
use shared_types::{
    AdvisoryFinding, AdvisoryIdentifier, AdvisoryVersionRange, Ecosystem, MAX_ADVISORY_ALIASES,
    MAX_ADVISORY_FINDINGS,
};

use super::records::{self, AdvisoryPackage, MAX_METADATA_BYTES, MAX_PACKAGE_RANGES};
use super::schema::{
    advisories, affected_packages, affected_ranges, aliases, rejected_packages::dsl as rejected,
    sync_provenance,
};
use super::{
    ADVISORY_DATABASE_FILE_NAME, ADVISORY_MIGRATIONS, INVALID_STATE, OPERATION, database_error,
    invalid,
};
use crate::sql::error::sql_boxed_err;

const REVALIDATED_ECOSYSTEM_ROWS: usize = 1;
// see NGG-1951
const BYTES_SQL: &str =
    "SELECT page_count * page_size AS value FROM pragma_page_count(), pragma_page_size()";
// see NGG-1951
const TABLES_SQL: &str =
    "SELECT count(*) AS value FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'";
// see NGG-1951
const MIGRATION_TABLE_SQL: &str = "SELECT count(*) AS value FROM sqlite_master WHERE type = 'table' AND name = '__diesel_schema_migrations'";
const SCHEMA_INVALID: &str = "advisory migration history is unknown or inconsistent";
const METADATA_MISMATCH: &str = "advisory metadata differs between affected packages";
const JSON_OVERSIZED: &str = "stored advisory metadata exceeds its bound";

#[derive(QueryableByName)]
struct Scalar {
    #[diesel(sql_type = BigInt)]
    value: i64,
}

#[derive(Queryable)]
pub(super) struct ProvenanceRow {
    pub revision: String,
    pub fetched_at: i64,
}

#[derive(Queryable)]
struct FindingRow {
    identifier: String,
    summary: String,
    severity_json: String,
    links_json: String,
    source_licence: String,
    withdrawn: bool,
    fixed_versions_json: String,
    affected_versions_json: String,
}

#[derive(Queryable)]
struct RangeRow {
    identifier: String,
    introduced: String,
    fixed: Option<String>,
    kind: String,
    last_affected: Option<String>,
    range_limit: Option<String>,
}

#[derive(Queryable)]
struct AliasRow {
    identifier: String,
    alias: String,
}

struct FindingDetails {
    ranges: Vec<AdvisoryVersionRange>,
    aliases: Vec<String>,
}

pub(super) fn validate_migration_history(connection: &mut SqliteConnection) -> Result<()> {
    // see NGG-1951
    let tables = diesel::sql_query(TABLES_SQL)
        .get_result::<Scalar>(connection)
        .map_err(database_error)?
        .value;
    // see NGG-1951
    let history = diesel::sql_query(MIGRATION_TABLE_SQL)
        .get_result::<Scalar>(connection)
        .map_err(database_error)?
        .value;
    if tables > 0 && history == 0 {
        return Err(invalid(SCHEMA_INVALID));
    }
    if history > 0 {
        let applied = connection
            .applied_migrations()
            .map_err(sql_boxed_err(OPERATION, ADVISORY_DATABASE_FILE_NAME))?;
        let embedded = diesel::migration::MigrationSource::<diesel::sqlite::Sqlite>::migrations(
            &ADVISORY_MIGRATIONS,
        )
        .map_err(sql_boxed_err(OPERATION, ADVISORY_DATABASE_FILE_NAME))?;
        if applied.len() > embedded.len()
            || applied.iter().any(|version| {
                !embedded.iter().any(|migration| migration.name().version() == *version)
            })
        {
            return Err(invalid(SCHEMA_INVALID));
        }
    }
    Ok(())
}

pub(super) fn occupied_bytes(connection: &mut SqliteConnection) -> Result<u64> {
    // see NGG-1951
    let row =
        diesel::sql_query(BYTES_SQL).get_result::<Scalar>(connection).map_err(database_error)?;
    u64::try_from(row.value).map_err(database_error)
}

pub(super) fn delete_ecosystem(
    connection: &mut SqliteConnection,
    ecosystem: Ecosystem,
) -> Result<()> {
    diesel::delete(sync_provenance::table.filter(sync_provenance::ecosystem.eq(ecosystem.name())))
        .execute(connection)
        .map_err(database_error)?;
    Ok(())
}

pub(super) fn insert_provenance(
    connection: &mut SqliteConnection,
    ecosystem: Ecosystem,
    revision: &str,
    fetched_at: i64,
) -> Result<()> {
    diesel::insert_into(sync_provenance::table)
        .values((
            sync_provenance::ecosystem.eq(ecosystem.name()),
            sync_provenance::revision.eq(revision),
            sync_provenance::fetched_at.eq(fetched_at),
        ))
        .execute(connection)
        .map_err(database_error)?;
    Ok(())
}

pub(super) fn provenance(
    connection: &mut SqliteConnection,
    ecosystem: Ecosystem,
) -> Result<Option<ProvenanceRow>> {
    sync_provenance::table
        .filter(sync_provenance::ecosystem.eq(ecosystem.name()))
        .select((sync_provenance::revision, sync_provenance::fetched_at))
        .get_result(connection)
        .optional()
        .map_err(database_error)
}

pub(super) fn insert_package(
    connection: &mut SqliteConnection,
    ecosystem: Ecosystem,
    package: &AdvisoryPackage,
) -> Result<()> {
    let finding = &package.finding;
    let eco = ecosystem.name();
    let id = &finding.identifier.primary;
    let severity = serde_json::to_string(&finding.severity).map_err(database_error)?;
    let links = serde_json::to_string(&finding.links).map_err(database_error)?;
    let versions = serde_json::to_string(&finding.affected_versions).map_err(database_error)?;
    let fixed = serde_json::to_string(&finding.fixed_versions).map_err(database_error)?;
    let normalized_name = records::normalized_package_name(ecosystem, &package.name);
    diesel::insert_into(advisories::table)
        .values((
            advisories::ecosystem.eq(eco),
            advisories::identifier.eq(id),
            advisories::summary.eq(&finding.summary),
            advisories::severity_json.eq(&severity),
            advisories::links_json.eq(&links),
            advisories::source_licence.eq(&finding.source_licence),
            advisories::withdrawn.eq(finding.withdrawn),
        ))
        .on_conflict((advisories::ecosystem, advisories::identifier))
        .do_nothing()
        .execute(connection)
        .map_err(database_error)?;
    let matching = advisories::table
        .filter(advisories::ecosystem.eq(eco))
        .filter(advisories::identifier.eq(id))
        .filter(advisories::summary.eq(&finding.summary))
        .filter(advisories::severity_json.eq(&severity))
        .filter(advisories::links_json.eq(&links))
        .filter(advisories::source_licence.eq(&finding.source_licence))
        .filter(advisories::withdrawn.eq(finding.withdrawn))
        .count()
        .get_result::<i64>(connection)
        .map_err(database_error)?;
    if matching != 1 {
        return Err(invalid(METADATA_MISMATCH));
    }
    diesel::insert_into(affected_packages::table)
        .values((
            affected_packages::ecosystem.eq(eco),
            affected_packages::identifier.eq(id),
            affected_packages::name.eq(&package.name),
            affected_packages::normalized_name.eq(&normalized_name),
            affected_packages::fixed_versions_json.eq(fixed),
            affected_packages::affected_versions_json.eq(versions),
        ))
        .execute(connection)
        .map_err(database_error)?;
    for (ordinal, range) in finding.affected_ranges.iter().enumerate() {
        diesel::insert_into(affected_ranges::table)
            .values((
                affected_ranges::ecosystem.eq(eco),
                affected_ranges::identifier.eq(id),
                affected_ranges::name.eq(&package.name),
                affected_ranges::normalized_name.eq(&normalized_name),
                affected_ranges::ordinal.eq(i64::try_from(ordinal).map_err(database_error)?),
                affected_ranges::introduced.eq(&range.introduced),
                affected_ranges::fixed.eq(range.fixed.as_deref()),
                affected_ranges::kind
                    .eq(serde_json::to_string(&range.kind).map_err(database_error)?),
                affected_ranges::last_affected.eq(range.last_affected.as_deref()),
                affected_ranges::range_limit.eq(range.limit.as_deref()),
            ))
            .execute(connection)
            .map_err(database_error)?;
    }
    for alias in &finding.identifier.aliases {
        diesel::insert_into(aliases::table)
            .values((
                aliases::ecosystem.eq(eco),
                aliases::identifier.eq(id),
                aliases::alias.eq(alias),
            ))
            .on_conflict_do_nothing()
            .execute(connection)
            .map_err(database_error)?;
    }
    Ok(())
}

pub(super) fn insert_marker(
    connection: &mut SqliteConnection,
    marker: &shared_types::RejectedAdvisoryPackage,
) -> Result<()> {
    let normalized_name = records::normalized_package_name(marker.ecosystem, &marker.name);
    diesel::insert_into(rejected::rejected_packages)
        .values((
            rejected::ecosystem.eq(marker.ecosystem.name()),
            rejected::name.eq(marker.name.as_str()),
            rejected::normalized_name.eq(normalized_name.as_str()),
            rejected::identifier.eq(marker.identifier.as_str()),
            rejected::reason_code.eq(marker.reason_code.name()),
        ))
        .on_conflict_do_nothing()
        .execute(connection)
        .map_err(database_error)?;
    Ok(())
}

pub(super) fn rejected_identifiers(
    connection: &mut SqliteConnection,
    ecosystem: Ecosystem,
    name: &str,
) -> Result<Vec<String>> {
    let normalized_name = records::normalized_package_name(ecosystem, name);
    let rows = rejected::rejected_packages
        .filter(rejected::ecosystem.eq(ecosystem.name()))
        .filter(rejected::normalized_name.eq(normalized_name.as_str()))
        .order(rejected::identifier.asc())
        .select((rejected::identifier, rejected::reason_code))
        .limit(i64::try_from(MAX_ADVISORY_FINDINGS + 1).map_err(database_error)?)
        .load::<(String, String)>(connection)
        .map_err(database_error)?;
    if rows.len() > MAX_ADVISORY_FINDINGS {
        return Err(invalid(records::COUNT_EXCEEDED));
    }
    let mut identifiers = Vec::with_capacity(rows.len());
    for (identifier, code) in rows {
        records::text(&identifier, shared_types::MAX_DEPENDENCY_NAME_BYTES)?;
        if code != shared_types::AdvisoryRejectionCode::AdvisoryRecordInvalid.name() {
            return Err(invalid(INVALID_STATE));
        }
        identifiers.push(identifier);
    }
    Ok(identifiers)
}

pub(super) fn lookup(
    connection: &mut SqliteConnection,
    ecosystem: Ecosystem,
    name: &str,
) -> Result<Vec<AdvisoryFinding>> {
    let limit = i64::try_from(MAX_ADVISORY_FINDINGS + 1).map_err(database_error)?;
    let normalized_name = records::normalized_package_name(ecosystem, name);
    let rows = affected_packages::table
        .inner_join(
            advisories::table.on(affected_packages::ecosystem
                .eq(advisories::ecosystem)
                .and(affected_packages::identifier.eq(advisories::identifier))),
        )
        .filter(affected_packages::ecosystem.eq(ecosystem.name()))
        .filter(affected_packages::normalized_name.eq(&normalized_name))
        .order(advisories::identifier.asc())
        .limit(limit)
        .select((
            advisories::identifier,
            advisories::summary,
            advisories::severity_json,
            advisories::links_json,
            advisories::source_licence,
            advisories::withdrawn,
            affected_packages::fixed_versions_json,
            affected_packages::affected_versions_json,
        ))
        .load::<FindingRow>(connection)
        .map_err(database_error)?;
    if rows.len() > MAX_ADVISORY_FINDINGS {
        return Err(invalid(records::COUNT_EXCEEDED));
    }
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let range_limit = i64::try_from(
        MAX_ADVISORY_FINDINGS
            .checked_mul(MAX_PACKAGE_RANGES + 1)
            .ok_or_else(|| invalid(INVALID_STATE))?,
    )
    .map_err(|_| invalid(INVALID_STATE))?;
    let alias_limit = i64::try_from(
        MAX_ADVISORY_FINDINGS
            .checked_mul(MAX_ADVISORY_ALIASES + 1)
            .ok_or_else(|| invalid(INVALID_STATE))?,
    )
    .map_err(|_| invalid(INVALID_STATE))?;
    let mut details = HashMap::with_capacity(rows.len());
    for row in &rows {
        if details
            .insert(
                row.identifier.clone(),
                FindingDetails { ranges: Vec::new(), aliases: Vec::new() },
            )
            .is_some()
        {
            return Err(invalid(INVALID_STATE));
        }
    }
    let ranges = affected_ranges::table
        .filter(affected_ranges::ecosystem.eq(ecosystem.name()))
        .filter(affected_ranges::normalized_name.eq(&normalized_name))
        .order((affected_ranges::identifier.asc(), affected_ranges::ordinal.asc()))
        .limit(range_limit)
        .select((
            affected_ranges::identifier,
            affected_ranges::introduced,
            affected_ranges::fixed,
            affected_ranges::kind,
            affected_ranges::last_affected,
            affected_ranges::range_limit,
        ))
        .load::<RangeRow>(connection)
        .map_err(database_error)?;
    for row in ranges {
        let finding = details.get_mut(&row.identifier).ok_or_else(|| invalid(INVALID_STATE))?;
        if finding.ranges.len() >= MAX_PACKAGE_RANGES {
            return Err(invalid(records::COUNT_EXCEEDED));
        }
        finding.ranges.push(AdvisoryVersionRange {
            kind: decode(&row.kind)?,
            introduced: row.introduced,
            fixed: row.fixed,
            last_affected: row.last_affected,
            limit: row.range_limit,
        });
    }
    let alias_rows = aliases::table
        .inner_join(
            affected_packages::table.on(aliases::ecosystem
                .eq(affected_packages::ecosystem)
                .and(aliases::identifier.eq(affected_packages::identifier))),
        )
        .filter(affected_packages::ecosystem.eq(ecosystem.name()))
        .filter(affected_packages::normalized_name.eq(&normalized_name))
        .order((aliases::identifier.asc(), aliases::alias.asc()))
        .limit(alias_limit)
        .select((aliases::identifier, aliases::alias))
        .load::<AliasRow>(connection)
        .map_err(database_error)?;
    for row in alias_rows {
        let finding = details.get_mut(&row.identifier).ok_or_else(|| invalid(INVALID_STATE))?;
        if finding.aliases.len() >= MAX_ADVISORY_ALIASES {
            return Err(invalid(records::COUNT_EXCEEDED));
        }
        finding.aliases.push(row.alias);
    }
    rows.into_iter()
        .map(|row| {
            let finding_details =
                details.remove(&row.identifier).ok_or_else(|| invalid(INVALID_STATE))?;
            let finding = AdvisoryFinding {
                identifier: AdvisoryIdentifier {
                    primary: row.identifier,
                    aliases: finding_details.aliases,
                },
                affected_ranges: finding_details.ranges,
                affected_versions: decode(&row.affected_versions_json)?,
                fixed_versions: decode(&row.fixed_versions_json)?,
                severity: decode(&row.severity_json)?,
                summary: row.summary,
                links: decode(&row.links_json)?,
                source_licence: row.source_licence,
                withdrawn: row.withdrawn,
            };
            let package = AdvisoryPackage { name: name.to_string(), finding };
            records::validate(&package)?;
            Ok(package.finding)
        })
        .collect()
}

fn decode<T: serde::de::DeserializeOwned>(value: &str) -> Result<T> {
    if value.len() > MAX_METADATA_BYTES {
        return Err(invalid(JSON_OVERSIZED));
    }
    serde_json::from_str(value).map_err(database_error)
}

pub(super) fn ecosystem_count(
    connection: &mut SqliteConnection,
    ecosystem: Ecosystem,
) -> Result<u64> {
    let count = advisories::table
        .filter(advisories::ecosystem.eq(ecosystem.name()))
        .count()
        .get_result::<i64>(connection)
        .map_err(database_error)?;
    u64::try_from(count).map_err(database_error)
}

pub(super) fn revalidate(
    connection: &mut SqliteConnection,
    ecosystem: Ecosystem,
    revision: &str,
    fetched_at: i64,
) -> Result<()> {
    let changed = diesel::update(
        sync_provenance::table
            .filter(sync_provenance::ecosystem.eq(ecosystem.name()))
            .filter(sync_provenance::revision.eq(revision))
            .filter(sync_provenance::fetched_at.le(fetched_at)),
    )
    .set(sync_provenance::fetched_at.eq(fetched_at))
    .execute(connection)
    .map_err(database_error)?;
    if changed != REVALIDATED_ECOSYSTEM_ROWS {
        return Err(invalid(INVALID_STATE));
    }
    Ok(())
}
