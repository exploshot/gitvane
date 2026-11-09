mod pointer;
mod queries;
mod records;
mod schema;
mod status;

pub use records::{AdvisoryPackage, MAX_CORPUS_PACKAGES, MAX_PACKAGE_RANGES};
pub use shared_types::MAX_ADVISORY_REJECTED_PACKAGES as MAX_CORPUS_REJECTED_PACKAGES;

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::path::{Path, PathBuf};

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::{
    ADVISORY_FRESHNESS_HORIZON_HOURS, AdvisoryFreshness, AdvisoryProvenance, AdvisorySourceKind,
    DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES, Ecosystem, MAX_ADVISORY_CORPUS_BYTES,
    MIN_ADVISORY_CORPUS_BYTES,
};

use crate::durable_engine::DurableEngine;
use crate::engine::ADVISORY_CORPUS_POINTER;
use crate::secure_fs::create_private_file;
use crate::sql::error::{sql_boxed_err, sql_err, transaction, write_transaction};
use crate::sql::{BUSY_TIMEOUT_MILLISECONDS, WAL_AUTOCHECKPOINT_PAGES};

pub const ADVISORY_DATABASE_FILE_NAME: &str = "advisories.sqlite3";
pub const ADVISORY_MIGRATIONS: EmbeddedMigrations = embed_migrations!("migrations_advisory");
pub const MILLIS_PER_HOUR: i64 = 3_600_000;
const OPERATION: &str = "advisory_corpus";
const INVALID_STATE: &str = "invalid advisory corpus state";
const INVALID_PATH: &str = "corpus path must be bounded UTF-8";
const FUTURE_TIMESTAMP: &str = "corpus timestamp is in the future";
// see NGG-1951
const VACUUM: &str = "PRAGMA incremental_vacuum;";
// see NGG-1951
const INITIALIZE: &str = "PRAGMA auto_vacuum = INCREMENTAL; PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA foreign_keys = ON;";

pub struct AdvisoryStore {
    connection: SqliteConnection,
    path: PathBuf,
    budget_bytes: u64,
}

pub use pointer::AdvisoryCorpusPointer;

pub struct StateConnection(DurableEngine);

impl StateConnection {
    pub fn open(path: &Path) -> Result<Self> {
        DurableEngine::open(path).map(Self)
    }

    pub fn pointer(&self) -> Result<Option<AdvisoryCorpusPointer>> {
        Ok(self
            .0
            .get(&ADVISORY_CORPUS_POINTER, &pointer::pointer_key())?
            .map(|record| record.value))
    }

    pub fn put_pointer(&self, value: &AdvisoryCorpusPointer) -> Result<()> {
        self.0.put(&ADVISORY_CORPUS_POINTER, &pointer::pointer_key(), value)
    }
}

impl AdvisoryStore {
    pub fn open(app_data_dir: &Path) -> Result<Self> {
        Self::open_with_budget(app_data_dir, DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES)
    }

    pub fn open_with_budget(app_data_dir: &Path, budget_bytes: u64) -> Result<Self> {
        validate_budget(budget_bytes)?;
        let path = app_data_dir.join(ADVISORY_DATABASE_FILE_NAME);
        let rendered = path.to_str().ok_or_else(|| invalid(INVALID_PATH))?;
        records::text(rendered, shared_types::MAX_DEPENDENCY_PATH_BYTES)?;
        create_private_file(&path)?;
        let mut connection = SqliteConnection::establish(rendered).map_err(database_error)?;
        // see NGG-1951
        connection
            .batch_execute(&format!(
                "PRAGMA busy_timeout = {BUSY_TIMEOUT_MILLISECONDS}; {INITIALIZE} PRAGMA wal_autocheckpoint = {WAL_AUTOCHECKPOINT_PAGES};"
            ))
            .map_err(database_error)?;
        queries::validate_migration_history(&mut connection)?;
        connection
            .run_pending_migrations(ADVISORY_MIGRATIONS)
            .map_err(sql_boxed_err(OPERATION, ADVISORY_DATABASE_FILE_NAME))?;
        let bytes = queries::occupied_bytes(&mut connection)?;
        check_budget(bytes, budget_bytes)?;
        Ok(Self { connection, path, budget_bytes })
    }

    pub fn occupied_bytes(&mut self) -> Result<u64> {
        queries::occupied_bytes(&mut self.connection)
    }

    pub fn replace_ecosystem<I>(
        &mut self,
        ecosystem: Ecosystem,
        revision: &str,
        fetched_at_millis: i64,
        packages: I,
        markers: &[shared_types::RejectedAdvisoryPackage],
    ) -> Result<()>
    where
        I: IntoIterator<Item = Result<AdvisoryPackage>>,
    {
        records::revision(revision)?;
        if fetched_at_millis < 0 {
            return Err(invalid(INVALID_STATE));
        }
        records::validate_markers(ecosystem, markers)?;
        let budget = self.budget_bytes;
        write_transaction(
            &mut self.connection,
            OPERATION,
            ADVISORY_DATABASE_FILE_NAME,
            |connection| {
                queries::delete_ecosystem(connection, ecosystem)?;
                queries::insert_provenance(connection, ecosystem, revision, fetched_at_millis)?;
                let mut population = 0;
                let mut grouped = BTreeMap::new();
                let mut grouped_bytes = 0u64;
                for package in packages {
                    population += 1;
                    if population > MAX_CORPUS_PACKAGES {
                        return Err(invalid(records::COUNT_EXCEEDED));
                    }
                    let package = package?;
                    records::validate(&package)?;
                    let key = (
                        package.finding.identifier.primary.clone(),
                        records::normalized_package_name(ecosystem, &package.name),
                    );
                    match grouped.entry(key) {
                        Entry::Vacant(entry) => {
                            grouped_bytes = grouped_bytes
                                .checked_add(records::grouped_package_bytes(&package)?)
                                .ok_or_else(|| invalid(records::COUNT_EXCEEDED))?;
                            check_budget(grouped_bytes, budget)?;
                            entry.insert(package);
                        }
                        Entry::Occupied(mut entry) => {
                            let before = records::grouped_package_bytes(entry.get())?;
                            records::merge(entry.get_mut(), package)?;
                            let after = records::grouped_package_bytes(entry.get())?;
                            grouped_bytes = grouped_bytes
                                .checked_sub(before)
                                .and_then(|bytes| bytes.checked_add(after))
                                .ok_or_else(|| invalid(records::COUNT_EXCEEDED))?;
                            check_budget(grouped_bytes, budget)?;
                        }
                    }
                }
                if population == 0 {
                    return Err(invalid(records::EMPTY_CORPUS));
                }
                for package in grouped.values() {
                    queries::insert_package(connection, ecosystem, package)?;
                    check_budget(queries::occupied_bytes(connection)?, budget)?;
                }
                let mut inserted_markers = std::collections::BTreeSet::new();
                for marker in markers {
                    let key = (
                        marker.ecosystem.name(),
                        records::normalized_package_name(marker.ecosystem, &marker.name),
                        marker.identifier.as_str(),
                    );
                    if !inserted_markers.insert(key) {
                        continue;
                    }
                    queries::insert_marker(connection, marker)?;
                    check_budget(queries::occupied_bytes(connection)?, budget)?;
                }
                connection.batch_execute(VACUUM).map_err(database_error)?;
                check_budget(queries::occupied_bytes(connection)?, budget)
            },
        )
    }

    pub fn rejected_identifiers(
        &mut self,
        state: &mut StateConnection,
        ecosystem: Ecosystem,
        name: &str,
        now_millis: i64,
    ) -> Result<Vec<String>> {
        records::text(name, shared_types::MAX_DEPENDENCY_NAME_BYTES)?;
        let path = self.path.to_str().ok_or_else(|| invalid(INVALID_PATH))?;
        transaction(&mut self.connection, OPERATION, ADVISORY_DATABASE_FILE_NAME, |connection| {
            pointer::validate_pointer(connection, state, path)?;
            let provenance = read_provenance(connection, ecosystem, now_millis)?;
            if provenance.freshness != AdvisoryFreshness::Fresh {
                return Err(invalid(INVALID_STATE));
            }
            queries::rejected_identifiers(connection, ecosystem, name)
        })
    }

    pub fn revalidate_ecosystem(
        &mut self,
        ecosystem: Ecosystem,
        revision: &str,
        fetched_at_millis: i64,
    ) -> Result<()> {
        records::revision(revision)?;
        if fetched_at_millis < 0 {
            return Err(invalid(INVALID_STATE));
        }
        write_transaction(
            &mut self.connection,
            OPERATION,
            ADVISORY_DATABASE_FILE_NAME,
            |connection| queries::revalidate(connection, ecosystem, revision, fetched_at_millis),
        )
    }

    pub fn provenance(
        &mut self,
        ecosystem: Ecosystem,
        now_millis: i64,
    ) -> Result<AdvisoryProvenance> {
        read_provenance(&mut self.connection, ecosystem, now_millis)
    }

    pub fn lookup(
        &mut self,
        state: &mut StateConnection,
        ecosystem: Ecosystem,
        name: &str,
        now_millis: i64,
    ) -> Result<Vec<shared_types::AdvisoryFinding>> {
        records::text(name, shared_types::MAX_DEPENDENCY_NAME_BYTES)?;
        let path = self.path.to_str().ok_or_else(|| invalid(INVALID_PATH))?;
        transaction(&mut self.connection, OPERATION, ADVISORY_DATABASE_FILE_NAME, |connection| {
            pointer::validate_pointer(connection, state, path)?;
            let provenance = read_provenance(connection, ecosystem, now_millis)?;
            match provenance.freshness {
                AdvisoryFreshness::Fresh => queries::lookup(connection, ecosystem, name),
                AdvisoryFreshness::Stale => {
                    let fetched =
                        provenance.fetched_at_millis.ok_or_else(|| invalid(INVALID_STATE))?;
                    let age =
                        now_millis.checked_sub(fetched).ok_or_else(|| invalid(INVALID_STATE))?
                            / MILLIS_PER_HOUR;
                    Err(Error::DependencyInsights {
                        reason: DependencyInsightsRejection::CorpusStaleBeyondHorizon {
                            age_hours: u64::try_from(age).map_err(database_error)?,
                            horizon_hours: u64::from(ADVISORY_FRESHNESS_HORIZON_HOURS),
                        },
                    })
                }
                AdvisoryFreshness::Absent => Err(Error::DependencyInsights {
                    reason: DependencyInsightsRejection::CorpusAbsent,
                }),
                AdvisoryFreshness::Invalid => Err(invalid(INVALID_STATE)),
            }
        })
    }
}

fn validate_budget(bytes: u64) -> Result<()> {
    if !(MIN_ADVISORY_CORPUS_BYTES..=MAX_ADVISORY_CORPUS_BYTES).contains(&bytes) {
        return Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::CorpusBudgetOutOfRange {
                bytes,
                minimum: MIN_ADVISORY_CORPUS_BYTES,
                maximum: MAX_ADVISORY_CORPUS_BYTES,
            },
        });
    }
    Ok(())
}

fn check_budget(bytes: u64, limit: u64) -> Result<()> {
    if bytes > limit {
        return Err(over_budget(bytes, limit));
    }
    Ok(())
}

fn over_budget(bytes: u64, limit: u64) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::BundleOverBudget { bytes, limit },
    }
}

fn invalid(detail: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::AdvisoryRecordInvalid {
            identifier: ADVISORY_DATABASE_FILE_NAME.to_string(),
            detail: detail.to_string(),
        },
    }
}

fn database_error<E: std::error::Error + 'static>(error: E) -> Error {
    sql_err(OPERATION, ADVISORY_DATABASE_FILE_NAME)(error)
}

fn read_provenance(
    connection: &mut SqliteConnection,
    ecosystem: Ecosystem,
    now_millis: i64,
) -> Result<AdvisoryProvenance> {
    let row = queries::provenance(connection, ecosystem)?;
    match row {
        None => Ok(AdvisoryProvenance::default()),
        Some(row) => {
            records::revision(&row.revision)?;
            if row.fetched_at < 0 {
                return Err(invalid(INVALID_STATE));
            }
            let age =
                now_millis.checked_sub(row.fetched_at).ok_or_else(|| invalid(INVALID_STATE))?;
            if age < 0 {
                return Err(invalid(FUTURE_TIMESTAMP));
            }
            let freshness = if age > i64::from(ADVISORY_FRESHNESS_HORIZON_HOURS) * MILLIS_PER_HOUR {
                AdvisoryFreshness::Stale
            } else {
                AdvisoryFreshness::Fresh
            };
            Ok(AdvisoryProvenance {
                source: AdvisorySourceKind::OsvBulkExport,
                bundle_revision_sha256: Some(row.revision),
                fetched_at_millis: Some(row.fetched_at),
                freshness,
            })
        }
    }
}
