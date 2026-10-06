use std::collections::HashMap;

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};
use diesel_migrations::MigrationHarness;
use shared_errors::Result;
use shared_types::{
    AdvisoryFinding, AdvisoryIdentifier, AdvisoryVersionRange, Ecosystem, MAX_ADVISORY_ALIASES,
    MAX_ADVISORY_FINDINGS,
};

use super::records::{self, AdvisoryPackage, MAX_METADATA_BYTES, MAX_PACKAGE_RANGES};
use super::schema::rejected_packages::dsl as rejected;
use super::{ADVISORY_MIGRATIONS, INVALID_STATE, database_error, invalid};

const COUNT_ECOSYSTEM_SQL: &str = "SELECT count(*) AS value FROM advisories WHERE ecosystem = ?";
const REVALIDATED_ECOSYSTEM_ROWS: usize = 1;
const REVALIDATE_SQL: &str = "UPDATE sync_provenance SET fetched_at = ? WHERE ecosystem = ? AND revision = ? AND fetched_at <= ?";
const DELETE_ECOSYSTEM_SQL: &str = "DELETE FROM sync_provenance WHERE ecosystem = ?";
const INSERT_PROVENANCE_SQL: &str =
    "INSERT INTO sync_provenance (ecosystem, revision, fetched_at) VALUES (?, ?, ?)";
const PROVENANCE_SQL: &str = "SELECT revision, fetched_at FROM sync_provenance WHERE ecosystem = ?";
const INSERT_ADVISORY_SQL: &str = "INSERT INTO advisories (ecosystem, identifier, summary, severity_json, links_json, source_licence, withdrawn) VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT (ecosystem, identifier) DO NOTHING";
const MATCH_METADATA_SQL: &str = "SELECT count(*) AS value FROM advisories WHERE ecosystem = ? AND identifier = ? AND summary = ? AND severity_json = ? AND links_json = ? AND source_licence = ? AND withdrawn = ?";
const INSERT_PACKAGE_SQL: &str = "INSERT INTO affected_packages (ecosystem, identifier, name, normalized_name, fixed_versions_json, affected_versions_json) VALUES (?, ?, ?, ?, ?, ?)";
const INSERT_RANGE_SQL: &str = "INSERT INTO affected_ranges (ecosystem, identifier, name, normalized_name, ordinal, introduced, fixed, kind, last_affected, range_limit) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";
const INSERT_ALIAS_SQL: &str =
    "INSERT INTO aliases (ecosystem, identifier, alias) VALUES (?, ?, ?) ON CONFLICT DO NOTHING";
const FINDINGS_SQL: &str = "SELECT a.identifier, a.summary, a.severity_json, a.links_json, a.source_licence, a.withdrawn, p.fixed_versions_json, p.affected_versions_json FROM advisories a JOIN affected_packages p USING (ecosystem, identifier) WHERE p.ecosystem = ? AND p.normalized_name = ? ORDER BY a.identifier LIMIT ?";
const RANGES_SQL: &str = "SELECT identifier, introduced, fixed, kind, last_affected, range_limit FROM (SELECT identifier, introduced, fixed, kind, last_affected, range_limit, row_number() OVER (PARTITION BY identifier ORDER BY ordinal) AS position FROM affected_ranges WHERE ecosystem = ? AND normalized_name = ?) WHERE position <= ? ORDER BY identifier, position";
const ALIASES_SQL: &str = "SELECT identifier, alias FROM (SELECT a.identifier, a.alias, row_number() OVER (PARTITION BY a.identifier ORDER BY a.alias) AS position FROM aliases a JOIN affected_packages p USING (ecosystem, identifier) WHERE p.ecosystem = ? AND p.normalized_name = ?) WHERE position <= ? ORDER BY identifier, alias";
const BYTES_SQL: &str =
    "SELECT page_count * page_size AS value FROM pragma_page_count(), pragma_page_size()";
const TABLES_SQL: &str =
    "SELECT count(*) AS value FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'";
const MIGRATION_TABLE_SQL: &str = "SELECT count(*) AS value FROM sqlite_master WHERE type = 'table' AND name = '__diesel_schema_migrations'";
const SCHEMA_INVALID: &str = "advisory migration history is unknown or inconsistent";
const METADATA_MISMATCH: &str = "advisory metadata differs between affected packages";
const JSON_OVERSIZED: &str = "stored advisory metadata exceeds its bound";

#[derive(QueryableByName)]
struct Scalar {
    #[diesel(sql_type = BigInt)]
    value: i64,
}

#[derive(QueryableByName)]
pub(super) struct ProvenanceRow {
    #[diesel(sql_type = Text)]
    pub revision: String,
    #[diesel(sql_type = BigInt)]
    pub fetched_at: i64,
}

#[derive(QueryableByName)]
struct FindingRow {
    #[diesel(sql_type = Text)]
    identifier: String,
    #[diesel(sql_type = Text)]
    summary: String,
    #[diesel(sql_type = Text)]
    severity_json: String,
    #[diesel(sql_type = Text)]
    links_json: String,
    #[diesel(sql_type = Text)]
    source_licence: String,
    #[diesel(sql_type = Bool)]
    withdrawn: bool,
    #[diesel(sql_type = Text)]
    fixed_versions_json: String,
    #[diesel(sql_type = Text)]
    affected_versions_json: String,
}

#[derive(QueryableByName)]
struct RangeRow {
    #[diesel(sql_type = Text)]
    identifier: String,
    #[diesel(sql_type = Text)]
    introduced: String,
    #[diesel(sql_type = Nullable<Text>)]
    fixed: Option<String>,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Nullable<Text>)]
    last_affected: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    range_limit: Option<String>,
}

#[derive(QueryableByName)]
struct AliasRow {
    #[diesel(sql_type = Text)]
    identifier: String,
    #[diesel(sql_type = Text)]
    alias: String,
}

struct FindingDetails {
    ranges: Vec<AdvisoryVersionRange>,
    aliases: Vec<String>,
}

pub(super) fn validate_migration_history(connection: &mut SqliteConnection) -> Result<()> {
    let tables = diesel::sql_query(TABLES_SQL)
        .get_result::<Scalar>(connection)
        .map_err(database_error)?
        .value;
    let history = diesel::sql_query(MIGRATION_TABLE_SQL)
        .get_result::<Scalar>(connection)
        .map_err(database_error)?
        .value;
    if tables > 0 && history == 0 {
        return Err(invalid(SCHEMA_INVALID));
    }
    if history > 0 {
        let applied = connection.applied_migrations().map_err(database_error)?;
        let embedded = diesel::migration::MigrationSource::<diesel::sqlite::Sqlite>::migrations(
            &ADVISORY_MIGRATIONS,
        )
        .map_err(database_error)?;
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
    let row =
        diesel::sql_query(BYTES_SQL).get_result::<Scalar>(connection).map_err(database_error)?;
    u64::try_from(row.value).map_err(database_error)
}

pub(super) fn delete_ecosystem(
    connection: &mut SqliteConnection,
    ecosystem: Ecosystem,
) -> Result<()> {
    diesel::sql_query(DELETE_ECOSYSTEM_SQL)
        .bind::<Text, _>(ecosystem.name())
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
    diesel::sql_query(INSERT_PROVENANCE_SQL)
        .bind::<Text, _>(ecosystem.name())
        .bind::<Text, _>(revision)
        .bind::<BigInt, _>(fetched_at)
        .execute(connection)
        .map_err(database_error)?;
    Ok(())
}

pub(super) fn provenance(
    connection: &mut SqliteConnection,
    ecosystem: Ecosystem,
) -> Result<Option<ProvenanceRow>> {
    diesel::sql_query(PROVENANCE_SQL)
        .bind::<Text, _>(ecosystem.name())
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
    diesel::sql_query(INSERT_ADVISORY_SQL)
        .bind::<Text, _>(eco)
        .bind::<Text, _>(id)
        .bind::<Text, _>(&finding.summary)
        .bind::<Text, _>(&severity)
        .bind::<Text, _>(&links)
        .bind::<Text, _>(&finding.source_licence)
        .bind::<Bool, _>(finding.withdrawn)
        .execute(connection)
        .map_err(database_error)?;
    let matching = diesel::sql_query(MATCH_METADATA_SQL)
        .bind::<Text, _>(eco)
        .bind::<Text, _>(id)
        .bind::<Text, _>(&finding.summary)
        .bind::<Text, _>(&severity)
        .bind::<Text, _>(&links)
        .bind::<Text, _>(&finding.source_licence)
        .bind::<Bool, _>(finding.withdrawn)
        .get_result::<Scalar>(connection)
        .map_err(database_error)?;
    if matching.value != 1 {
        return Err(invalid(METADATA_MISMATCH));
    }
    diesel::sql_query(INSERT_PACKAGE_SQL)
        .bind::<Text, _>(eco)
        .bind::<Text, _>(id)
        .bind::<Text, _>(&package.name)
        .bind::<Text, _>(&normalized_name)
        .bind::<Text, _>(fixed)
        .bind::<Text, _>(versions)
        .execute(connection)
        .map_err(database_error)?;
    for (ordinal, range) in finding.affected_ranges.iter().enumerate() {
        diesel::sql_query(INSERT_RANGE_SQL)
            .bind::<Text, _>(eco)
            .bind::<Text, _>(id)
            .bind::<Text, _>(&package.name)
            .bind::<Text, _>(&normalized_name)
            .bind::<BigInt, _>(i64::try_from(ordinal).map_err(database_error)?)
            .bind::<Text, _>(&range.introduced)
            .bind::<Nullable<Text>, _>(range.fixed.as_deref())
            .bind::<Text, _>(serde_json::to_string(&range.kind).map_err(database_error)?)
            .bind::<Nullable<Text>, _>(range.last_affected.as_deref())
            .bind::<Nullable<Text>, _>(range.limit.as_deref())
            .execute(connection)
            .map_err(database_error)?;
    }
    for alias in &finding.identifier.aliases {
        diesel::sql_query(INSERT_ALIAS_SQL)
            .bind::<Text, _>(eco)
            .bind::<Text, _>(id)
            .bind::<Text, _>(alias)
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
    let rows = diesel::sql_query(FINDINGS_SQL)
        .bind::<Text, _>(ecosystem.name())
        .bind::<Text, _>(&normalized_name)
        .bind::<BigInt, _>(limit)
        .load::<FindingRow>(connection)
        .map_err(database_error)?;
    if rows.len() > MAX_ADVISORY_FINDINGS {
        return Err(invalid(records::COUNT_EXCEEDED));
    }
    if rows.is_empty() {
        return Ok(Vec::new());
    }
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
    let ranges = diesel::sql_query(RANGES_SQL)
        .bind::<Text, _>(ecosystem.name())
        .bind::<Text, _>(&normalized_name)
        .bind::<BigInt, _>(i64::try_from(MAX_PACKAGE_RANGES + 1).map_err(database_error)?)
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
    let aliases = diesel::sql_query(ALIASES_SQL)
        .bind::<Text, _>(ecosystem.name())
        .bind::<Text, _>(&normalized_name)
        .bind::<BigInt, _>(i64::try_from(MAX_ADVISORY_ALIASES + 1).map_err(database_error)?)
        .load::<AliasRow>(connection)
        .map_err(database_error)?;
    for row in aliases {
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
    let row = diesel::sql_query(COUNT_ECOSYSTEM_SQL)
        .bind::<Text, _>(ecosystem.name())
        .get_result::<Scalar>(connection)
        .map_err(database_error)?;
    u64::try_from(row.value).map_err(database_error)
}

pub(super) fn revalidate(
    connection: &mut SqliteConnection,
    ecosystem: Ecosystem,
    revision: &str,
    fetched_at: i64,
) -> Result<()> {
    let changed = diesel::sql_query(REVALIDATE_SQL)
        .bind::<BigInt, _>(fetched_at)
        .bind::<Text, _>(ecosystem.name())
        .bind::<Text, _>(revision)
        .bind::<BigInt, _>(fetched_at)
        .execute(connection)
        .map_err(database_error)?;
    if changed != REVALIDATED_ECOSYSTEM_ROWS {
        return Err(invalid(INVALID_STATE));
    }
    Ok(())
}
