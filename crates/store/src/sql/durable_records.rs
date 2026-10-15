use diesel::dsl::case_when;
use diesel::expression::IntoSql;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary, Integer, Text};
use diesel::upsert::excluded;
use shared_errors::Result;

use crate::durable::DURABLE_RECORD_BUDGET_BYTES;
use crate::sql::error::{list_limit_exceeded, sql_err, sql_failure};
use crate::sql::limits::{DURABLE_RECORD_LIST_LIMIT, LIST_OVERFLOW_PROBE_ROWS};
use crate::sql::tables::{
    DURABLE_ACCOUNT_REGISTRY_TABLE, DURABLE_APP_SETTINGS_TABLE,
    DURABLE_AUTHORIZED_REPOSITORIES_TABLE, DURABLE_PROVIDER_PROFILES_TABLE,
    DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE, DURABLE_REPOSITORY_CONFIGURATION_TABLE,
    DURABLE_TRACKER_BINDINGS_TABLE, DURABLE_TRACKER_CONNECTIONS_TABLE,
    DURABLE_WORKSPACE_SESSION_TABLE, DURABLE_WORKTREE_VIEW_STATE_TABLE,
};

diesel::define_sql_function! {
    fn length(value: Text) -> BigInt;
}

diesel::define_sql_function! {
    fn hex(value: Text) -> Text;
}

diesel::define_sql_function! {
    fn substr(value: Binary, start: Integer, length: BigInt) -> Binary;
}

diesel::define_sql_function! {
    #[sql_name = "hex"]
    fn hex_binary(value: Binary) -> Text;
}

diesel::define_sql_function! {
    #[sql_name = "substr"]
    fn substr_text(value: Text, start: Integer, length: BigInt) -> Text;
}

diesel::define_sql_function! {
    fn unhex(value: Text) -> Binary;
}

const SUBSTR_START: i32 = 1;
const HEX_DIGITS_PER_BYTE: i64 = 2;
const OVERSIZED_KEY_PLACEHOLDER: &str = "";

macro_rules! record_table {
    ($table:expr, $operation:expr, |$row:ident| $body:expr) => {{
        match $table {
            value if value == DURABLE_ACCOUNT_REGISTRY_TABLE => {
                use crate::sql::schema::durable_account_registry as $row;
                $body
            }
            value if value == DURABLE_APP_SETTINGS_TABLE => {
                use crate::sql::schema::durable_app_settings as $row;
                $body
            }
            value if value == DURABLE_PROVIDER_PROFILES_TABLE => {
                use crate::sql::schema::durable_provider_profiles as $row;
                $body
            }
            value if value == DURABLE_REPOSITORY_CONFIGURATION_TABLE => {
                use crate::sql::schema::durable_repository_configuration as $row;
                $body
            }
            value if value == DURABLE_TRACKER_BINDINGS_TABLE => {
                use crate::sql::schema::durable_tracker_bindings as $row;
                $body
            }
            value if value == DURABLE_TRACKER_CONNECTIONS_TABLE => {
                use crate::sql::schema::durable_tracker_connections as $row;
                $body
            }
            value if value == DURABLE_WORKSPACE_SESSION_TABLE => {
                use crate::sql::schema::durable_workspace_session as $row;
                $body
            }
            value if value == DURABLE_WORKTREE_VIEW_STATE_TABLE => {
                use crate::sql::schema::durable_worktree_view_state as $row;
                $body
            }
            _ => Err(sql_failure($operation, $table, "unsupported durable table".to_owned())),
        }
    }};
}

macro_rules! security_table {
    ($table:expr, $operation:expr, |$row:ident| $body:expr) => {{
        match $table {
            value if value == DURABLE_AUTHORIZED_REPOSITORIES_TABLE => {
                use crate::sql::schema::durable_authorized_repositories as $row;
                $body
            }
            value if value == DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE => {
                use crate::sql::schema::durable_remote_deployment_consent as $row;
                $body
            }
            _ => Err(sql_failure($operation, $table, "unsupported durable table".to_owned())),
        }
    }};
}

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

#[derive(Queryable)]
pub(crate) struct DurableRecordRow {
    pub record_key: String,
    record_key_oversized: bool,
    pub payload: Vec<u8>,
}

pub(crate) fn get(
    connection: &mut SqliteConnection,
    table: &'static str,
    key: &str,
) -> Result<Option<Vec<u8>>> {
    let read_bytes =
        i64::try_from(OVER_BUDGET_READ_BYTES).map_err(sql_err("durable_get", table))?;
    let read_hex_digits = read_bytes * HEX_DIGITS_PER_BYTE;
    record_table!(table, "durable_get", |row| {
        row::table
            .filter(row::record_key.eq(key))
            // see NGG-1951
            .select(unhex(substr_text(
                hex_binary(substr(row::payload, SUBSTR_START, read_bytes)),
                SUBSTR_START,
                read_hex_digits,
            )))
            .first::<Vec<u8>>(connection)
            .optional()
            .map_err(sql_err("durable_get", table))
            .and_then(|value| value.map(|payload| checked_payload(table, payload)).transpose())
    })
}

pub(crate) fn list(
    connection: &mut SqliteConnection,
    table: &'static str,
) -> Result<Vec<DurableRecordRow>> {
    let key_bytes =
        i64::try_from(DURABLE_RECORD_BUDGET_BYTES).map_err(sql_err("durable_list", table))?;
    let key_hex_digits = key_bytes * HEX_DIGITS_PER_BYTE;
    let read_bytes =
        i64::try_from(OVER_BUDGET_READ_BYTES).map_err(sql_err("durable_list", table))?;
    let read_hex_digits = read_bytes * HEX_DIGITS_PER_BYTE;
    record_table!(table, "durable_list", |row| {
        row::table
            .order(row::record_key.asc())
            .limit(DURABLE_RECORD_LIST_LIMIT)
            .select((
                case_when(
                    length(hex(row::record_key)).gt(key_hex_digits),
                    OVERSIZED_KEY_PLACEHOLDER.into_sql::<Text>(),
                )
                .otherwise(row::record_key),
                length(hex(row::record_key)).gt(key_hex_digits),
                // see NGG-1951
                unhex(substr_text(
                    hex_binary(substr(row::payload, SUBSTR_START, read_bytes)),
                    SUBSTR_START,
                    read_hex_digits,
                )),
            ))
            .load::<DurableRecordRow>(connection)
            .map_err(sql_err("durable_list", table))
            .and_then(|rows| checked_rows(table, rows))
    })
}

pub(crate) fn list_prefix(
    connection: &mut SqliteConnection,
    table: &'static str,
    prefix: &str,
) -> Result<Vec<DurableRecordRow>> {
    let upper = prefix_upper_bound(prefix)?;
    let key_bytes = i64::try_from(DURABLE_RECORD_BUDGET_BYTES)
        .map_err(sql_err("durable_list_prefix", table))?;
    let key_hex_digits = key_bytes * HEX_DIGITS_PER_BYTE;
    let read_bytes =
        i64::try_from(OVER_BUDGET_READ_BYTES).map_err(sql_err("durable_list_prefix", table))?;
    let read_hex_digits = read_bytes * HEX_DIGITS_PER_BYTE;
    record_table!(table, "durable_list_prefix", |row| {
        row::table
            .filter(row::record_key.ge(prefix))
            .filter(row::record_key.lt(&upper))
            .order(row::record_key.asc())
            .limit(DURABLE_RECORD_LIST_LIMIT)
            .select((
                case_when(
                    length(hex(row::record_key)).gt(key_hex_digits),
                    OVERSIZED_KEY_PLACEHOLDER.into_sql::<Text>(),
                )
                .otherwise(row::record_key),
                length(hex(row::record_key)).gt(key_hex_digits),
                // see NGG-1951
                unhex(substr_text(
                    hex_binary(substr(row::payload, SUBSTR_START, read_bytes)),
                    SUBSTR_START,
                    read_hex_digits,
                )),
            ))
            .load::<DurableRecordRow>(connection)
            .map_err(sql_err("durable_list_prefix", table))
            .and_then(|rows| checked_rows(table, rows))
    })
}

pub(crate) fn count(connection: &mut SqliteConnection, table: &'static str) -> Result<u64> {
    record_table!(table, "durable_count", |row| {
        row::table
            .count()
            .get_result::<i64>(connection)
            .map_err(sql_err("durable_count", table))
            .and_then(|population| {
                u64::try_from(population).map_err(sql_err("durable_count", table))
            })
    })
}

pub(crate) fn put(
    connection: &mut SqliteConnection,
    table: &'static str,
    key: &str,
    payload: &[u8],
) -> Result<()> {
    record_table!(table, "durable_put", |row| {
        diesel::insert_into(row::table)
            .values((row::record_key.eq(key), row::payload.eq(payload)))
            .on_conflict(row::record_key)
            .do_update()
            .set(row::payload.eq(excluded(row::payload)))
            .execute(connection)
            .map(drop)
            .map_err(sql_err("durable_put", table))
    })
}

pub(crate) fn put_if_absent_or_same(
    connection: &mut SqliteConnection,
    table: &'static str,
    key: &str,
    payload: &[u8],
) -> Result<()> {
    record_table!(table, "durable_put_if_absent_or_same", |row| {
        diesel::insert_into(row::table)
            .values((row::record_key.eq(key), row::payload.eq(payload)))
            .on_conflict(row::record_key)
            .do_nothing()
            .execute(connection)
            .map(drop)
            .map_err(sql_err("durable_put_if_absent_or_same", table))
    })?;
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
    record_table!(table, "durable_remove", |row| {
        diesel::delete(row::table.filter(row::record_key.eq(key)))
            .execute(connection)
            .map(|removed| removed > 0)
            .map_err(sql_err("durable_remove", table))
    })
}

pub(crate) fn security_get(
    connection: &mut SqliteConnection,
    table: &'static str,
    grantee: &'static str,
    key: &str,
) -> Result<Option<Vec<u8>>> {
    let read_bytes =
        i64::try_from(OVER_BUDGET_READ_BYTES).map_err(sql_err("durable_security_get", table))?;
    let read_hex_digits = read_bytes * HEX_DIGITS_PER_BYTE;
    security_table!(table, "durable_security_get", |row| {
        row::table
            .filter(row::grantee.eq(grantee))
            .filter(row::record_key.eq(key))
            // see NGG-1951
            .select(unhex(substr_text(
                hex_binary(substr(row::payload, SUBSTR_START, read_bytes)),
                SUBSTR_START,
                read_hex_digits,
            )))
            .first::<Vec<u8>>(connection)
            .optional()
            .map_err(sql_err("durable_security_get", table))
            .and_then(|value| value.map(|payload| checked_payload(table, payload)).transpose())
    })
}

pub(crate) fn security_exists(
    connection: &mut SqliteConnection,
    table: &'static str,
    grantee: &'static str,
    key: &str,
) -> Result<bool> {
    security_table!(table, "durable_security_exists", |row| {
        row::table
            .filter(row::grantee.eq(grantee))
            .filter(row::record_key.eq(key))
            .count()
            .get_result::<i64>(connection)
            .map(|count| count != 0)
            .map_err(sql_err("durable_security_exists", table))
    })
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
    let key_bytes =
        i64::try_from(key_budget_bytes).map_err(sql_err("durable_security_list", table))?;
    let key_hex_digits = key_bytes.checked_mul(HEX_DIGITS_PER_BYTE).ok_or_else(|| {
        sql_failure("durable_security_list", table, "security key cap overflow".to_owned())
    })?;
    let read_bytes = i64::try_from(read_bytes).map_err(sql_err("durable_security_list", table))?;
    let read_hex_digits = read_bytes.checked_mul(HEX_DIGITS_PER_BYTE).ok_or_else(|| {
        sql_failure("durable_security_list", table, "security payload cap overflow".to_owned())
    })?;
    let rows: Vec<DurableRecordRow> = security_table!(table, "durable_security_list", |row| {
        row::table
            .filter(row::grantee.eq(grantee))
            .order(row::record_key.asc())
            .limit(query_limit)
            .select((
                case_when(
                    length(hex(row::record_key)).gt(key_hex_digits),
                    OVERSIZED_KEY_PLACEHOLDER.into_sql::<Text>(),
                )
                .otherwise(row::record_key),
                length(hex(row::record_key)).gt(key_hex_digits),
                // see NGG-1951
                unhex(substr_text(
                    hex_binary(substr(row::payload, SUBSTR_START, read_bytes)),
                    SUBSTR_START,
                    read_hex_digits,
                )),
            ))
            .load::<DurableRecordRow>(connection)
            .map_err(sql_err("durable_security_list", table))
    })?;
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
    security_table!(table, "durable_security_count", |row| {
        row::table
            .filter(row::grantee.eq(grantee))
            .count()
            .get_result::<i64>(connection)
            .map_err(sql_err("durable_security_count", table))
    })
}

pub(crate) fn security_put(
    connection: &mut SqliteConnection,
    table: &'static str,
    grantee: &'static str,
    key: &str,
    payload: &[u8],
) -> Result<()> {
    security_table!(table, "durable_security_put", |row| {
        diesel::insert_into(row::table)
            .values((row::grantee.eq(grantee), row::record_key.eq(key), row::payload.eq(payload)))
            .on_conflict((row::grantee, row::record_key))
            .do_update()
            .set(row::payload.eq(excluded(row::payload)))
            .execute(connection)
            .map(drop)
            .map_err(sql_err("durable_security_put", table))
    })
}

pub(crate) fn security_put_if_absent_or_same(
    connection: &mut SqliteConnection,
    table: &'static str,
    grantee: &'static str,
    key: &str,
    payload: &[u8],
) -> Result<()> {
    security_table!(table, "durable_security_put_if_absent_or_same", |row| {
        diesel::insert_into(row::table)
            .values((row::grantee.eq(grantee), row::record_key.eq(key), row::payload.eq(payload)))
            .on_conflict((row::grantee, row::record_key))
            .do_nothing()
            .execute(connection)
            .map(drop)
            .map_err(sql_err("durable_security_put_if_absent_or_same", table))
    })?;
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
    security_table!(table, "durable_security_remove", |row| {
        diesel::delete(row::table.filter(row::grantee.eq(grantee)).filter(row::record_key.eq(key)))
            .execute(connection)
            .map(|removed| removed > 0)
            .map_err(sql_err("durable_security_remove", table))
    })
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
