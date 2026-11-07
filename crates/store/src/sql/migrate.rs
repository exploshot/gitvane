use std::path::Path;
use std::time::Instant;

use diesel::migration::MigrationSource;
use diesel::prelude::*;
use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};
use shared_errors::{Error, Result};

use crate::sql::database_identity::DatabaseWitness;
use crate::sql::error::{sql_boxed_err, sql_err, sql_failure};
use crate::sql::repositories::provider_account::ProviderAccountRepository;
use crate::sql::repositories::review_analysis::{
    backfill_review_analysis_file_index, backfill_review_analysis_sections,
    review_analysis_file_index_backfill_pending, review_analysis_sections_backfill_pending,
};
use crate::sql::sqlite_catalog::sqlite_master;
use crate::sql::tables::SQL_DATABASE_SUBJECT;
use crate::sql::writer_lock::{acquire_verified_writer_lock_until, writer_lock_deadline};

pub const DIESEL_MIGRATION_TABLE: &str = "__diesel_schema_migrations";
pub const SQLITE_INTERNAL_TABLE_PATTERN: &str = "sqlite_%";

const TABLE_OBJECT_TYPE: &str = "table";
const INSPECT_OPERATION: &str = "sql_schema_inspect";
const MIGRATE_OPERATION: &str = "sql_schema_migrate";
const VERSION_OPERATION: &str = "sql_schema_version";
const RESTORE_SOURCE_OPERATION: &str = "sql_schema_restore_source";
const UNVERSIONED_POPULATED_DATABASE: &str =
    "database holds tables but records no schema version; recovery requires review";
const UNVERSIONED_RESTORE_SOURCE: &str =
    "restore source records no schema version and is not a database this build wrote";
const EMPTY_RESTORE_SOURCE: &str = "restore source holds no application tables";
const MIGRATION_VERSIONS_MISMATCH: &str = "database migration versions do not match this build";

pub const MIGRATIONS: EmbeddedMigrations = embed_migrations!("migrations");

diesel::table! {
    #[sql_name = "__diesel_schema_migrations"]
    migration_journal (version) {
        version -> Text,
    }
}

pub(crate) fn apply_migrations_under_writer_lock(
    connection: &mut SqliteConnection,
    database_path: &Path,
    witness: &DatabaseWitness,
) -> Result<()> {
    let writer = if open_work_pending(connection)? {
        Some(acquire_verified_writer_lock_until(
            database_path,
            writer_lock_deadline(Instant::now()),
            witness,
        )?)
    } else {
        None
    };
    let applied = apply_migrations(connection);
    drop(writer);
    applied
}

fn open_work_pending(connection: &mut SqliteConnection) -> Result<bool> {
    if !migration_table_present(connection)? {
        return Ok(true);
    }
    if applied_migration_count(connection)? > embedded_migration_count()? {
        return Ok(false);
    }
    if connection
        .has_pending_migration(MIGRATIONS)
        .map_err(sql_boxed_err(MIGRATE_OPERATION, SQL_DATABASE_SUBJECT))?
    {
        return Ok(true);
    }
    Ok(review_analysis_file_index_backfill_pending(connection)?
        || review_analysis_sections_backfill_pending(connection)?)
}

pub(crate) fn apply_migrations(connection: &mut SqliteConnection) -> Result<()> {
    if !migration_table_present(connection)? && user_table_count(connection)? > 0 {
        return Err(sql_failure(
            MIGRATE_OPERATION,
            SQL_DATABASE_SUBJECT,
            UNVERSIONED_POPULATED_DATABASE.to_string(),
        ));
    }

    let applied = applied_migration_count(connection)?;
    let embedded = embedded_migration_count()?;
    if applied > embedded {
        return Err(Error::Migration { version_found: applied, version_expected: embedded });
    }

    connection
        .run_pending_migrations(MIGRATIONS)
        .map_err(sql_boxed_err(MIGRATE_OPERATION, SQL_DATABASE_SUBJECT))?;

    let applied = applied_migration_count(connection)?;
    if applied > embedded {
        return Err(Error::Migration { version_found: applied, version_expected: embedded });
    }
    backfill_review_analysis_file_index(connection)?;
    backfill_review_analysis_sections(connection)?;
    ProviderAccountRepository::verify_host_conformance(connection)
}

pub(crate) fn ensure_peer_schema_compatible(connection: &mut SqliteConnection) -> Result<()> {
    let (applied, embedded) = peer_schema_counts(connection)?;
    if applied != embedded {
        return Err(Error::Migration { version_found: applied, version_expected: embedded });
    }
    Ok(())
}

fn peer_schema_counts(connection: &mut SqliteConnection) -> Result<(u32, u32)> {
    let applied = migration_journal::table
        .select(migration_journal::version)
        .load::<String>(connection)
        .map_err(sql_err(VERSION_OPERATION, SQL_DATABASE_SUBJECT))?;
    let embedded = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .map_err(sql_boxed_err(VERSION_OPERATION, SQL_DATABASE_SUBJECT))?;
    if applied.iter().any(|version| {
        !embedded.iter().any(|migration| migration.name().version().to_string() == *version)
    }) {
        return Err(Error::PeerDatabaseNewer {
            version_found: u32::try_from(applied.len())
                .map_err(sql_err(VERSION_OPERATION, SQL_DATABASE_SUBJECT))?,
            version_expected: u32::try_from(embedded.len())
                .map_err(sql_err(VERSION_OPERATION, SQL_DATABASE_SUBJECT))?,
        });
    }
    Ok((
        u32::try_from(applied.len()).map_err(sql_err(VERSION_OPERATION, SQL_DATABASE_SUBJECT))?,
        u32::try_from(embedded.len()).map_err(sql_err(VERSION_OPERATION, SQL_DATABASE_SUBJECT))?,
    ))
}

pub(crate) fn apply_peer_migrations(
    connection: &mut SqliteConnection,
    database_path: &Path,
    witness: &DatabaseWitness,
) -> Result<()> {
    if migration_table_present(connection)? {
        let (applied, embedded) = peer_schema_counts(connection)?;
        if applied == embedded {
            return ProviderAccountRepository::verify_host_conformance(connection);
        }
    }
    apply_migrations_under_writer_lock(connection, database_path, witness)
}

pub(crate) fn ensure_restorable(connection: &mut SqliteConnection) -> Result<()> {
    if !migration_table_present(connection)? {
        return Err(sql_failure(
            RESTORE_SOURCE_OPERATION,
            SQL_DATABASE_SUBJECT,
            UNVERSIONED_RESTORE_SOURCE.to_string(),
        ));
    }

    let applied = connection
        .applied_migrations()
        .map_err(sql_boxed_err(RESTORE_SOURCE_OPERATION, SQL_DATABASE_SUBJECT))?;
    let mut embedded = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .map_err(sql_boxed_err(RESTORE_SOURCE_OPERATION, SQL_DATABASE_SUBJECT))?;
    let applied_count = u32::try_from(applied.len())
        .map_err(sql_err(RESTORE_SOURCE_OPERATION, SQL_DATABASE_SUBJECT))?;
    let embedded_count = u32::try_from(embedded.len())
        .map_err(sql_err(RESTORE_SOURCE_OPERATION, SQL_DATABASE_SUBJECT))?;
    if applied_count == 0 || applied_count > embedded_count {
        return Err(Error::Migration {
            version_found: applied_count,
            version_expected: embedded_count,
        });
    }

    embedded.sort_unstable_by(|left, right| left.name().version().cmp(&right.name().version()));
    if embedded
        .iter()
        .take(applied.len())
        .any(|migration| !applied.contains(&migration.name().version()))
    {
        return Err(sql_failure(
            RESTORE_SOURCE_OPERATION,
            SQL_DATABASE_SUBJECT,
            MIGRATION_VERSIONS_MISMATCH.to_string(),
        ));
    }

    if user_table_count(connection)? == 0 {
        return Err(sql_failure(
            RESTORE_SOURCE_OPERATION,
            SQL_DATABASE_SUBJECT,
            EMPTY_RESTORE_SOURCE.to_string(),
        ));
    }
    Ok(())
}

pub(crate) fn applied_migration_count(connection: &mut SqliteConnection) -> Result<u32> {
    let applied = connection
        .applied_migrations()
        .map_err(sql_boxed_err(VERSION_OPERATION, SQL_DATABASE_SUBJECT))?;
    u32::try_from(applied.len()).map_err(sql_err(VERSION_OPERATION, SQL_DATABASE_SUBJECT))
}

pub(crate) fn embedded_migration_count() -> Result<u32> {
    let embedded = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .map_err(sql_boxed_err(VERSION_OPERATION, SQL_DATABASE_SUBJECT))?;
    u32::try_from(embedded.len()).map_err(sql_err(VERSION_OPERATION, SQL_DATABASE_SUBJECT))
}

pub(crate) fn user_table_count(connection: &mut SqliteConnection) -> Result<i64> {
    sqlite_master::table
        .filter(sqlite_master::object_type.eq(TABLE_OBJECT_TYPE))
        .filter(sqlite_master::name.not_like(SQLITE_INTERNAL_TABLE_PATTERN))
        .filter(sqlite_master::name.ne(DIESEL_MIGRATION_TABLE))
        .count()
        .get_result(connection)
        .map_err(sql_err(INSPECT_OPERATION, SQL_DATABASE_SUBJECT))
}

pub(crate) fn migration_table_present(connection: &mut SqliteConnection) -> Result<bool> {
    let present: i64 = sqlite_master::table
        .filter(sqlite_master::object_type.eq(TABLE_OBJECT_TYPE))
        .filter(sqlite_master::name.eq(DIESEL_MIGRATION_TABLE))
        .count()
        .get_result(connection)
        .map_err(sql_err(INSPECT_OPERATION, SQL_DATABASE_SUBJECT))?;
    Ok(present > 0)
}
