#[cfg(test)]
mod tests {
    use diesel::connection::SimpleConnection;
    use diesel::prelude::*;

    use crate::sql::connection::establish;
    use crate::sql::error::{map_backend_error, sql_err, write_transaction};
    use shared_errors::{Error, ErrorClass};

    const OPERATION: &str = "write_transaction_reservation";
    const SUBJECT: &str = "write_transaction_reservation";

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

    #[derive(diesel::QueryableByName)]
    struct Count {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        count: i64,
    }
}
