use diesel::deserialize::QueryableByName;
use diesel::prelude::*;
use diesel::sql_types::{Binary, Text};
use shared_errors::Result;

use crate::sql::error::{sql_err, sql_failure};

#[derive(QueryableByName)]
pub(crate) struct DurableRecordRow {
    #[diesel(sql_type = Text)]
    pub record_key: String,
    #[diesel(sql_type = Binary)]
    pub payload: Vec<u8>,
}

#[derive(QueryableByName)]
struct DurablePayloadRow {
    #[diesel(sql_type = Binary)]
    payload: Vec<u8>,
}

pub(crate) fn get(
    connection: &mut SqliteConnection,
    table: &'static str,
    key: &str,
) -> Result<Option<Vec<u8>>> {
    diesel::sql_query(format!("SELECT payload FROM {table} WHERE record_key = ?1"))
        .bind::<Text, _>(key)
        .get_result::<DurablePayloadRow>(connection)
        .optional()
        .map(|row| row.map(|value| value.payload))
        .map_err(sql_err("durable_get", table))
}

pub(crate) fn list(
    connection: &mut SqliteConnection,
    table: &'static str,
) -> Result<Vec<DurableRecordRow>> {
    diesel::sql_query(format!("SELECT record_key, payload FROM {table} ORDER BY record_key"))
        .load(connection)
        .map_err(sql_err("durable_list", table))
}

pub(crate) fn list_prefix(
    connection: &mut SqliteConnection,
    table: &'static str,
    prefix: &str,
) -> Result<Vec<DurableRecordRow>> {
    diesel::sql_query(format!(
        "SELECT record_key, payload FROM {table} WHERE record_key >= ?1 \
         AND record_key < ?2 ORDER BY record_key"
    ))
    .bind::<Text, _>(prefix)
    .bind::<Text, _>(&prefix_upper_bound(prefix)?)
    .load(connection)
    .map_err(sql_err("durable_list_prefix", table))
}

pub(crate) fn count(connection: &mut SqliteConnection, table: &'static str) -> Result<u64> {
    #[derive(QueryableByName)]
    struct CountRow {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        population: i64,
    }

    let row = diesel::sql_query(format!("SELECT COUNT(*) AS population FROM {table}"))
        .get_result::<CountRow>(connection)
        .map_err(sql_err("durable_count", table))?;
    u64::try_from(row.population).map_err(sql_err("durable_count", table))
}

pub(crate) fn put(
    connection: &mut SqliteConnection,
    table: &'static str,
    key: &str,
    payload: &[u8],
) -> Result<()> {
    diesel::sql_query(format!(
        "INSERT INTO {table} (record_key, payload) VALUES (?1, ?2) \
         ON CONFLICT(record_key) DO UPDATE SET payload = excluded.payload"
    ))
    .bind::<Text, _>(key)
    .bind::<Binary, _>(payload)
    .execute(connection)
    .map(drop)
    .map_err(sql_err("durable_put", table))
}

pub(crate) fn put_if_absent_or_same(
    connection: &mut SqliteConnection,
    table: &'static str,
    key: &str,
    payload: &[u8],
) -> Result<()> {
    diesel::sql_query(format!(
        "INSERT INTO {table} (record_key, payload) VALUES (?1, ?2) \
         ON CONFLICT(record_key) DO NOTHING"
    ))
    .bind::<Text, _>(key)
    .bind::<Binary, _>(payload)
    .execute(connection)
    .map(drop)
    .map_err(sql_err("durable_put_if_absent_or_same", table))?;
    let existing = get(connection, table, key)?.ok_or_else(|| {
        sql_failure(
            "durable_put_if_absent_or_same",
            table,
            "durable record disappeared during migration".to_owned(),
        )
    })?;
    if existing != payload {
        return Err(sql_failure(
            "durable_put_if_absent_or_same",
            table,
            "existing durable record conflicts with legacy migration".to_owned(),
        ));
    }
    Ok(())
}

pub(crate) fn remove(
    connection: &mut SqliteConnection,
    table: &'static str,
    key: &str,
) -> Result<bool> {
    diesel::sql_query(format!("DELETE FROM {table} WHERE record_key = ?1"))
        .bind::<Text, _>(key)
        .execute(connection)
        .map(|removed| removed > 0)
        .map_err(sql_err("durable_remove", table))
}

pub(crate) fn security_get(
    connection: &mut SqliteConnection,
    table: &'static str,
    grantee: &'static str,
    key: &str,
) -> Result<Option<Vec<u8>>> {
    diesel::sql_query(format!("SELECT payload FROM {table} WHERE grantee = ?1 AND record_key = ?2"))
        .bind::<Text, _>(grantee)
        .bind::<Text, _>(key)
        .get_result::<DurablePayloadRow>(connection)
        .optional()
        .map(|row| row.map(|value| value.payload))
        .map_err(sql_err("durable_security_get", table))
}

pub(crate) fn security_list(
    connection: &mut SqliteConnection,
    table: &'static str,
    grantee: &'static str,
) -> Result<Vec<DurableRecordRow>> {
    diesel::sql_query(format!(
        "SELECT record_key, payload FROM {table} WHERE grantee = ?1 \
         ORDER BY record_key"
    ))
    .bind::<Text, _>(grantee)
    .load(connection)
    .map_err(sql_err("durable_security_list", table))
}

pub(crate) fn security_put(
    connection: &mut SqliteConnection,
    table: &'static str,
    grantee: &'static str,
    key: &str,
    payload: &[u8],
) -> Result<()> {
    diesel::sql_query(format!(
        "INSERT INTO {table} (grantee, record_key, payload) VALUES (?1, ?2, ?3) \
         ON CONFLICT(grantee, record_key) DO UPDATE SET payload = excluded.payload"
    ))
    .bind::<Text, _>(grantee)
    .bind::<Text, _>(key)
    .bind::<Binary, _>(payload)
    .execute(connection)
    .map(drop)
    .map_err(sql_err("durable_security_put", table))
}

pub(crate) fn security_put_if_absent_or_same(
    connection: &mut SqliteConnection,
    table: &'static str,
    grantee: &'static str,
    key: &str,
    payload: &[u8],
) -> Result<()> {
    diesel::sql_query(format!(
        "INSERT INTO {table} (grantee, record_key, payload) VALUES (?1, ?2, ?3) \
         ON CONFLICT(grantee, record_key) DO NOTHING"
    ))
    .bind::<Text, _>(grantee)
    .bind::<Text, _>(key)
    .bind::<Binary, _>(payload)
    .execute(connection)
    .map(drop)
    .map_err(sql_err("durable_security_put_if_absent_or_same", table))?;
    let existing = security_get(connection, table, grantee, key)?.ok_or_else(|| {
        sql_failure(
            "durable_security_put_if_absent_or_same",
            table,
            "durable security record disappeared during migration".to_owned(),
        )
    })?;
    if existing != payload {
        return Err(sql_failure(
            "durable_security_put_if_absent_or_same",
            table,
            "existing durable security record conflicts with legacy migration".to_owned(),
        ));
    }
    Ok(())
}

pub(crate) fn security_remove(
    connection: &mut SqliteConnection,
    table: &'static str,
    grantee: &'static str,
    key: &str,
) -> Result<bool> {
    diesel::sql_query(format!("DELETE FROM {table} WHERE grantee = ?1 AND record_key = ?2"))
        .bind::<Text, _>(grantee)
        .bind::<Text, _>(key)
        .execute(connection)
        .map(|removed| removed > 0)
        .map_err(sql_err("durable_security_remove", table))
}

fn prefix_upper_bound(prefix: &str) -> Result<String> {
    let mut bytes = prefix.as_bytes().to_vec();
    let last = bytes.last_mut().ok_or_else(|| shared_errors::Error::Store {
        operation: "durable_list_prefix",
        table: "durable_record".to_owned(),
        detail: "durable record prefix must not be empty".to_owned(),
    })?;
    if *last == u8::MAX {
        return Err(shared_errors::Error::Store {
            operation: "durable_list_prefix",
            table: "durable_record".to_owned(),
            detail: "durable record prefix has no upper bound".to_owned(),
        });
    }
    *last += 1;
    String::from_utf8(bytes).map_err(|error| shared_errors::Error::Store {
        operation: "durable_list_prefix",
        table: "durable_record".to_owned(),
        detail: error.to_string(),
    })
}
