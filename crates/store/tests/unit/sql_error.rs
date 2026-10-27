#[cfg(test)]
mod tests {
    use std::error::Error as StdError;
    use std::fmt::{Display, Formatter};

    use diesel::connection::SimpleConnection;
    use diesel::prelude::*;
    use diesel_migrations::MigrationHarness;

    use crate::sql::connection::establish;
    use crate::sql::error::{map_backend_error, sql_err, write_transaction};
    use crate::sql::migrate::{MIGRATIONS, apply_migrations};
    use shared_errors::{Error, ErrorClass};

    const OPERATION: &str = "write_transaction_reservation";
    const SUBJECT: &str = "write_transaction_reservation";
    const SQLITE_EXTENDED_CODE_SHIFT: u32 = 8;
    const SQLITE_EXTENDED_VARIANT_COUNT: i32 = 4;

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

    #[test]
    fn migration_harness_busy_error_is_classified() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("migration.sqlite3");
        let mut contender = establish(&database).unwrap();
        apply_migrations(&mut contender).unwrap();
        let applied = contender.applied_migrations().unwrap();
        assert!(!applied.is_empty());
        contender.revert_last_migration(MIGRATIONS).unwrap();
        contender.batch_execute("PRAGMA busy_timeout = 0").unwrap();
        let mut writer = establish(&database).unwrap();
        writer
            .immediate_transaction::<(), diesel::result::Error, _>(|_| {
                let mapped = apply_migrations(&mut contender)
                    .expect_err("pending migration must wait for the second writer");
                assert!(matches!(mapped, Error::StoreBusy { .. }));
                Ok(())
            })
            .unwrap();
        apply_migrations(&mut contender).unwrap();
    }

    #[derive(diesel::QueryableByName)]
    struct Count {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        count: i64,
    }
}
