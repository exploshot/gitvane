#[cfg(test)]
mod tests {
    use std::error::Error as StdError;
    use std::fmt::{Display, Formatter};

    use diesel::connection::SimpleConnection;
    use diesel::prelude::*;
    use diesel_migrations::MigrationHarness;

    use crate::sql::connection::establish;
    use crate::sql::error::{
        is_migration_harness_lock_message, is_sqlite_lock_message, map_backend_error, sql_err,
        write_transaction,
    };
    use crate::sql::migrate::{MIGRATIONS, apply_migrations};
    use shared_errors::{Error, ErrorClass};

    const OPERATION: &str = "write_transaction_reservation";
    const SUBJECT: &str = "write_transaction_reservation";
    const SQLITE_EXTENDED_CODE_SHIFT: u32 = 8;
    const SQLITE_EXTENDED_VARIANT_COUNT: i32 = 4;
    const EXPECTED_MAPPER_FAMILIES: usize = 4;
    const EXPECTED_SQLITE_BUSY_FORMS: usize = 5;
    const EXPECTED_SQLITE_NON_BUSY_FORMS: usize = 9;
    const EXPECTED_HARNESS_BUSY_FORMS: usize = 3;
    const EXPECTED_HARNESS_NON_BUSY_FORMS: usize = 4;
    const BUSY_PROBE_STATEMENT: &str = "CREATE TABLE busy_probe (id INTEGER PRIMARY KEY)";

    #[derive(Clone, Copy, Debug)]
    enum MapperFamily {
        SqlErr,
        MapBackendError,
        WriteTransaction,
        MigrationHarness,
    }

    const MAPPER_FAMILIES: &[MapperFamily] = &[
        MapperFamily::SqlErr,
        MapperFamily::MapBackendError,
        MapperFamily::WriteTransaction,
        MapperFamily::MigrationHarness,
    ];

    fn map_family_failure(family: MapperFamily, contender: &mut SqliteConnection) -> Error {
        match family {
            MapperFamily::SqlErr => diesel::sql_query(BUSY_PROBE_STATEMENT)
                .execute(contender)
                .map_err(sql_err(OPERATION, SUBJECT))
                .expect_err("sql_err probe must be refused by the held writer"),
            MapperFamily::MapBackendError => {
                let backend = diesel::sql_query(BUSY_PROBE_STATEMENT)
                    .execute(contender)
                    .expect_err("backend probe must be refused by the held writer");
                map_backend_error(OPERATION, SUBJECT, backend)
            }
            MapperFamily::WriteTransaction => {
                write_transaction(contender, OPERATION, SUBJECT, |_| Ok(()))
                    .expect_err("write transaction must not reserve a held writer")
            }
            MapperFamily::MigrationHarness => apply_migrations(contender)
                .expect_err("pending migration must wait for the held writer"),
        }
    }

    fn mapped_under_held_writer(family: MapperFamily) -> Error {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("held-writer.sqlite3");
        let mut contender = establish(&database).unwrap();
        apply_migrations(&mut contender).unwrap();
        assert!(!contender.applied_migrations().unwrap().is_empty());
        contender.revert_last_migration(MIGRATIONS).unwrap();
        contender.batch_execute("PRAGMA busy_timeout = 0").unwrap();
        let mut writer = establish(&database).unwrap();
        let mapped = writer
            .immediate_transaction::<Error, diesel::result::Error, _>(|_| {
                Ok(map_family_failure(family, &mut contender))
            })
            .unwrap();
        apply_migrations(&mut contender).unwrap();
        mapped
    }

    #[test]
    fn sql_err_maps_a_held_writer_to_store_busy() {
        let mapped = mapped_under_held_writer(MapperFamily::SqlErr);
        assert!(matches!(mapped, Error::StoreBusy { .. }), "{mapped:?}");
    }

    #[test]
    fn map_backend_error_maps_a_held_writer_to_store_busy() {
        let mapped = mapped_under_held_writer(MapperFamily::MapBackendError);
        assert!(matches!(mapped, Error::StoreBusy { .. }), "{mapped:?}");
    }

    #[test]
    fn write_transaction_maps_a_held_writer_to_store_busy() {
        let mapped = mapped_under_held_writer(MapperFamily::WriteTransaction);
        assert!(matches!(mapped, Error::StoreBusy { .. }), "{mapped:?}");
    }

    #[test]
    fn migration_harness_maps_a_held_writer_to_store_busy() {
        let mapped = mapped_under_held_writer(MapperFamily::MigrationHarness);
        assert!(matches!(mapped, Error::StoreBusy { .. }), "{mapped:?}");
    }

    #[test]
    fn every_mapper_family_maps_a_held_writer_to_store_busy() {
        let outcomes: Vec<_> = MAPPER_FAMILIES
            .iter()
            .copied()
            .map(|family| (family, mapped_under_held_writer(family)))
            .collect();
        assert!(outcomes.len() >= EXPECTED_MAPPER_FAMILIES);
        let busy =
            outcomes.iter().filter(|(_, mapped)| matches!(mapped, Error::StoreBusy { .. })).count();
        let offenders: Vec<_> = outcomes
            .iter()
            .filter(|(_, mapped)| !matches!(mapped, Error::StoreBusy { .. }))
            .collect();
        assert!(offenders.is_empty(), "families not mapped to StoreBusy: {offenders:?}");
        assert_eq!(busy, outcomes.len(), "busy families {busy}");
    }

    #[test]
    fn lock_classifier_accepts_every_sqlite_lock_form() {
        let busy = [
            "database is locked",
            "database table is locked",
            "database table is locked: durable_app_settings",
            "database schema is locked",
            "database schema is locked: main",
        ];
        let not_busy = [
            "",
            "database is locked: main",
            "database table is locked: ",
            "database table is lockedx",
            "database schema is locked:main",
            "initialization failed: database is locked",
            "Database is locked",
            "database is locked ",
            "Failed to run 2026-01-01-000000_probe with: database is locked",
        ];
        assert!(busy.len() >= EXPECTED_SQLITE_BUSY_FORMS);
        assert!(not_busy.len() >= EXPECTED_SQLITE_NON_BUSY_FORMS);
        let accepted = busy.iter().filter(|message| is_sqlite_lock_message(message)).count();
        assert_eq!(accepted, busy.len(), "accepted {accepted} of {}", busy.len());
        let offenders: Vec<_> =
            not_busy.iter().filter(|message| is_sqlite_lock_message(message)).collect();
        assert!(offenders.is_empty(), "misclassified: {offenders:?}");

        let harness = [
            "Failed to run 2026-01-01-000000_probe with: database is locked",
            "Failed to run 2026-01-01-000000_probe with: database table is locked: t",
            "Failed to run 2026-01-01-000000_probe with: database schema is locked",
        ];
        let not_harness = [
            "database is locked",
            "Failed to run 2026-01-01-000000_probe with: UNIQUE constraint failed",
            "Failed to run 2026-01-01-000000_probe: database is locked",
            "migration Failed to run x with: database is locked",
        ];
        assert!(harness.len() >= EXPECTED_HARNESS_BUSY_FORMS);
        assert!(not_harness.len() >= EXPECTED_HARNESS_NON_BUSY_FORMS);
        let harness_accepted =
            harness.iter().filter(|message| is_migration_harness_lock_message(message)).count();
        assert_eq!(harness_accepted, harness.len(), "accepted {harness_accepted}");
        let harness_offenders: Vec<_> = not_harness
            .iter()
            .filter(|message| is_migration_harness_lock_message(message))
            .collect();
        assert!(harness_offenders.is_empty(), "misclassified: {harness_offenders:?}");
    }

    #[test]
    fn nested_diesel_busy_variants_are_classified() {
        let busy = || {
            diesel::result::Error::DatabaseError(
                diesel::result::DatabaseErrorKind::Unknown,
                Box::new("database schema is locked: main".to_owned()),
            )
        };
        let on_commit = diesel::result::Error::RollbackErrorOnCommit {
            rollback_error: Box::new(diesel::result::Error::RollbackTransaction),
            commit_error: Box::new(busy()),
        };
        assert!(matches!(
            map_backend_error(OPERATION, SUBJECT, on_commit),
            Error::StoreBusy { .. }
        ));
        let configuration = diesel::ConnectionError::CouldntSetupConfiguration(busy());
        assert!(matches!(sql_err(OPERATION, SUBJECT)(configuration), Error::StoreBusy { .. }));
        let connection =
            diesel::ConnectionError::BadConnection("database table is locked: t".to_owned());
        assert!(matches!(sql_err(OPERATION, SUBJECT)(connection), Error::StoreBusy { .. }));
    }

    #[derive(Debug)]
    struct WrappedBackend(diesel::result::Error);

    impl Display for WrappedBackend {
        fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("wrapped backend")
        }
    }

    impl StdError for WrappedBackend {
        fn source(&self) -> Option<&(dyn StdError + 'static)> {
            Some(&self.0)
        }
    }

    #[test]
    fn write_transaction_reserves_the_writer_before_read_then_write_work() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("contention.sqlite3");
        let mut first = establish(&database).unwrap();
        first.batch_execute("CREATE TABLE contention (id INTEGER PRIMARY KEY)").unwrap();
        let mut competitor = establish(&database).unwrap();
        competitor.batch_execute("PRAGMA busy_timeout = 0").unwrap();

        write_transaction(&mut first, OPERATION, SUBJECT, |connection| {
            diesel::sql_query("SELECT id FROM contention")
                .execute(connection)
                .map_err(sql_err(OPERATION, SUBJECT))?;

            let competing_begin =
                write_transaction(&mut competitor, OPERATION, SUBJECT, |_| Ok(()));
            assert!(matches!(competing_begin, Err(Error::StoreBusy { .. })));

            diesel::sql_query("INSERT INTO contention (id) VALUES (1)")
                .execute(connection)
                .map_err(sql_err(OPERATION, SUBJECT))?;
            Ok(())
        })
        .unwrap();

        competitor
            .immediate_transaction::<(), diesel::result::Error, _>(|connection| {
                diesel::sql_query("INSERT INTO contention (id) VALUES (2)").execute(connection)?;
                Ok(())
            })
            .unwrap();

        let rows: i64 = diesel::sql_query("SELECT COUNT(*) AS count FROM contention")
            .get_result::<Count>(&mut competitor)
            .unwrap()
            .count;
        assert_eq!(rows, 2);
    }

    #[test]
    fn locked_sqlite_message_is_busy_instead_of_a_constraint_violation() {
        let error = map_backend_error(
            OPERATION,
            SUBJECT,
            diesel::result::Error::DatabaseError(
                diesel::result::DatabaseErrorKind::Unknown,
                Box::new("database table is locked".to_owned()),
            ),
        );
        assert!(matches!(error, Error::StoreBusy { .. }));
        assert_eq!(error.code(), "store_busy");
        assert_eq!(error.class(), ErrorClass::Busy);
        assert!(!error.to_string().contains("constraint"));
    }

    #[test]
    fn unrelated_lock_text_is_not_classified_as_sqlite_busy() {
        let unrelated = std::io::Error::other("database is locked");
        assert!(matches!(sql_err(OPERATION, SUBJECT)(unrelated), Error::Store { .. }));

        let prefixed = diesel::result::Error::DatabaseError(
            diesel::result::DatabaseErrorKind::Unknown,
            Box::new("initialization failed: database is locked".to_owned()),
        );
        assert!(matches!(map_backend_error(OPERATION, SUBJECT, prefixed), Error::Store { .. }));

        let constraint = diesel::result::Error::DatabaseError(
            diesel::result::DatabaseErrorKind::UniqueViolation,
            Box::new("database is locked".to_owned()),
        );
        assert!(matches!(map_backend_error(OPERATION, SUBJECT, constraint), Error::Store { .. }));
    }

    #[test]
    fn sql_error_mapper_follows_a_wrapped_busy_source() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("wrapped.sqlite3");
        let mut writer = establish(&database).unwrap();
        writer.batch_execute("CREATE TABLE contention (id INTEGER PRIMARY KEY)").unwrap();
        let mut contender = establish(&database).unwrap();
        contender.batch_execute("PRAGMA busy_timeout = 0").unwrap();
        writer
            .immediate_transaction::<(), diesel::result::Error, _>(|_| {
                let backend = diesel::sql_query("INSERT INTO contention (id) VALUES (1)")
                    .execute(&mut contender)
                    .expect_err("second writer must be busy");
                let wrapped = WrappedBackend(backend);
                let mapped = sql_err(OPERATION, SUBJECT)(wrapped);
                assert!(matches!(mapped, Error::StoreBusy { .. }));
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn sqlite_extended_busy_and_locked_codes_are_classified() {
        let known_codes =
            [rusqlite::ffi::SQLITE_BUSY_RECOVERY, rusqlite::ffi::SQLITE_LOCKED_SHAREDCACHE];
        let codes: Vec<_> = [rusqlite::ffi::SQLITE_BUSY, rusqlite::ffi::SQLITE_LOCKED]
            .into_iter()
            .flat_map(|primary| {
                (1..=SQLITE_EXTENDED_VARIANT_COUNT)
                    .map(move |variant| primary | (variant << SQLITE_EXTENDED_CODE_SHIFT))
            })
            .collect();
        assert!(codes.len() > known_codes.len());
        for code in known_codes {
            assert!(codes.contains(&code));
        }
        let offenders: Vec<_> = codes
            .into_iter()
            .filter(|code| {
                let sqlite = rusqlite::ffi::Error::new(*code);
                let backend = rusqlite::Error::SqliteFailure(sqlite, None);
                !matches!(sql_err(OPERATION, SUBJECT)(backend), Error::StoreBusy { .. })
            })
            .collect();
        assert!(offenders.is_empty(), "unclassified SQLite codes: {offenders:?}");
    }

    #[derive(diesel::QueryableByName)]
    struct Count {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        count: i64,
    }
}
