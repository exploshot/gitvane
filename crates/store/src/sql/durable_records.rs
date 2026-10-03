use diesel::deserialize::QueryableByName;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary, Bool, Text};
use shared_errors::Result;

use crate::durable::DURABLE_RECORD_BUDGET_BYTES;
use crate::sql::error::{list_limit_exceeded, sql_err, sql_failure};
use crate::sql::limits::{DURABLE_RECORD_LIST_LIMIT, LIST_OVERFLOW_PROBE_ROWS};

const OVERSIZED_OPERATION: &str = "durable_oversized";
const PAYLOAD_OVERFLOW_PROBE_BYTES: usize = 1;
pub(crate) const OVER_BUDGET_READ_BYTES: usize =
    DURABLE_RECORD_BUDGET_BYTES + PAYLOAD_OVERFLOW_PROBE_BYTES;

fn validate_payload(table: &'static str, payload: &[u8], budget_bytes: usize) -> Result<()> {
    if payload.len() > budget_bytes {
        return Err(sql_failure(
            OVERSIZED_OPERATION,
            table,
            format!("durable payload exceeds budget {budget_bytes} bytes"),
        ));
    }
    Ok(())
}

fn checked_payload(table: &'static str, payload: Vec<u8>) -> Result<Vec<u8>> {
    validate_payload(table, &payload, DURABLE_RECORD_BUDGET_BYTES)?;
    Ok(payload)
}

fn checked_rows(table: &'static str, rows: Vec<DurableRecordRow>) -> Result<Vec<DurableRecordRow>> {
    for row in &rows {
        validate_key(table, row.record_key_oversized, row.record_key.len())?;
        validate_payload(table, &row.payload, DURABLE_RECORD_BUDGET_BYTES)?;
    }
    Ok(rows)
}

fn validate_key(table: &'static str, oversized: bool, key_bytes: usize) -> Result<()> {
    if oversized || key_bytes > DURABLE_RECORD_BUDGET_BYTES {
        return Err(sql_failure(
            OVERSIZED_OPERATION,
            table,
            format!("durable record key exceeds budget {DURABLE_RECORD_BUDGET_BYTES} bytes"),
        ));
    }
    Ok(())
}

#[derive(QueryableByName)]
pub(crate) struct DurableRecordRow {
    #[diesel(sql_type = Text)]
    pub record_key: String,
    #[diesel(sql_type = Bool)]
    record_key_oversized: bool,
    #[diesel(sql_type = Binary)]
    pub payload: Vec<u8>,
}

#[derive(QueryableByName)]
struct DurablePayloadRow {
    #[diesel(sql_type = Binary)]
    payload: Vec<u8>,
}

#[derive(QueryableByName)]
struct DurableCountRow {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

pub(crate) fn get(
    connection: &mut SqliteConnection,
    table: &'static str,
    key: &str,
) -> Result<Option<Vec<u8>>> {
    diesel::sql_query(format!(
        "SELECT substr(CAST(payload AS BLOB), 1, {OVER_BUDGET_READ_BYTES}) AS payload FROM {table} WHERE record_key = ?1"
    ))
        .bind::<Text, _>(key)
        .get_result::<DurablePayloadRow>(connection)
        .optional()
        .map_err(sql_err("durable_get", table))
        .and_then(|row| row.map(|value| checked_payload(table, value.payload)).transpose())
}

pub(crate) fn list(
    connection: &mut SqliteConnection,
    table: &'static str,
) -> Result<Vec<DurableRecordRow>> {
    diesel::sql_query(format!(
        "SELECT CASE WHEN length(CAST(record_key AS BLOB)) > {DURABLE_RECORD_BUDGET_BYTES} THEN '' ELSE record_key END AS record_key, length(CAST(record_key AS BLOB)) > {DURABLE_RECORD_BUDGET_BYTES} AS record_key_oversized, substr(CAST(payload AS BLOB), 1, {OVER_BUDGET_READ_BYTES}) AS payload FROM {table} ORDER BY {table}.record_key LIMIT {DURABLE_RECORD_LIST_LIMIT}"
    ))
        .load(connection)
        .map_err(sql_err("durable_list", table))
        .and_then(|rows| checked_rows(table, rows))
}

pub(crate) fn list_prefix(
    connection: &mut SqliteConnection,
    table: &'static str,
    prefix: &str,
) -> Result<Vec<DurableRecordRow>> {
    diesel::sql_query(format!(
        "SELECT CASE WHEN length(CAST(record_key AS BLOB)) > {DURABLE_RECORD_BUDGET_BYTES} THEN '' ELSE record_key END AS record_key, length(CAST(record_key AS BLOB)) > {DURABLE_RECORD_BUDGET_BYTES} AS record_key_oversized, substr(CAST(payload AS BLOB), 1, {OVER_BUDGET_READ_BYTES}) AS payload FROM {table} WHERE record_key >= ?1 \
         AND record_key < ?2 ORDER BY {table}.record_key LIMIT {DURABLE_RECORD_LIST_LIMIT}"
    ))
    .bind::<Text, _>(prefix)
    .bind::<Text, _>(&prefix_upper_bound(prefix)?)
    .load(connection)
    .map_err(sql_err("durable_list_prefix", table))
    .and_then(|rows| checked_rows(table, rows))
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
    diesel::sql_query(format!(
        "SELECT substr(CAST(payload AS BLOB), 1, {OVER_BUDGET_READ_BYTES}) AS payload FROM {table} WHERE grantee = ?1 AND record_key = ?2"
    ))
        .bind::<Text, _>(grantee)
        .bind::<Text, _>(key)
        .get_result::<DurablePayloadRow>(connection)
        .optional()
        .map_err(sql_err("durable_security_get", table))
        .and_then(|row| row.map(|value| checked_payload(table, value.payload)).transpose())
}

pub(crate) fn security_exists(
    connection: &mut SqliteConnection,
    table: &'static str,
    grantee: &'static str,
    key: &str,
) -> Result<bool> {
    diesel::sql_query(format!(
        "SELECT COUNT(*) AS count FROM {table} WHERE grantee = ?1 AND record_key = ?2"
    ))
    .bind::<Text, _>(grantee)
    .bind::<Text, _>(key)
    .get_result::<DurableCountRow>(connection)
    .map(|row| row.count != 0)
    .map_err(sql_err("durable_security_exists", table))
}

pub(crate) fn security_list(
    connection: &mut SqliteConnection,
    table: &'static str,
    grantee: &'static str,
    row_limit: i64,
    key_budget_bytes: usize,
    payload_budget_bytes: usize,
) -> Result<Vec<DurableRecordRow>> {
    let row_limit_usize =
        usize::try_from(row_limit).map_err(sql_err("durable_security_list", table))?;
    let query_limit = row_limit.checked_add(LIST_OVERFLOW_PROBE_ROWS).ok_or_else(|| {
        sql_failure("durable_security_list", table, "security row limit overflow".to_owned())
    })?;
    let read_bytes =
        payload_budget_bytes.checked_add(PAYLOAD_OVERFLOW_PROBE_BYTES).ok_or_else(|| {
            sql_failure("durable_security_list", table, "security payload cap overflow".to_owned())
        })?;
    let rows: Vec<DurableRecordRow> = diesel::sql_query(format!(
        "SELECT CASE WHEN length(CAST(record_key AS BLOB)) > {key_budget_bytes} THEN '' ELSE record_key END AS record_key, length(CAST(record_key AS BLOB)) > {key_budget_bytes} AS record_key_oversized, substr(CAST(payload AS BLOB), 1, {read_bytes}) AS payload FROM {table} WHERE grantee = ?1 \
         ORDER BY {table}.record_key LIMIT {query_limit}"
    ))
    .bind::<Text, _>(grantee)
    .load(connection)
    .map_err(sql_err("durable_security_list", table))?;
    if rows.len() > row_limit_usize {
        return Err(list_limit_exceeded("durable_security_list", table, row_limit));
    }
    for row in &rows {
        if row.record_key_oversized || row.record_key.len() > key_budget_bytes {
            return Err(sql_failure(
                "durable_security_list",
                table,
                format!("security key exceeds budget {key_budget_bytes} bytes"),
            ));
        }
        validate_payload(table, &row.payload, payload_budget_bytes)?;
    }
    Ok(rows)
}

pub(crate) fn security_count(
    connection: &mut SqliteConnection,
    table: &'static str,
    grantee: &'static str,
) -> Result<i64> {
    diesel::sql_query(format!("SELECT COUNT(*) AS count FROM {table} WHERE grantee = ?1"))
        .bind::<Text, _>(grantee)
        .get_result::<DurableCountRow>(connection)
        .map(|row| row.count)
        .map_err(sql_err("durable_security_count", table))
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
