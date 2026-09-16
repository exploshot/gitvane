// see NGG-336
use diesel::prelude::*;
use shared_errors::{Error, Result};
use shared_types::{
    ConditionalValidatorRecord, MAX_CONDITIONAL_ACCOUNT_SCOPE_BYTES,
    MAX_CONDITIONAL_REQUEST_KEY_BYTES, MAX_CONDITIONAL_VALIDATORS,
};

use crate::sql::db_models::DbConditionalRequestValidator;
use crate::sql::error::{map_backend_error, unwrap_transaction, SqlTransactionError};
use crate::sql::schema::conditional_request_validator::dsl as validator_dsl;
use crate::sql::tables::CONDITIONAL_REQUEST_VALIDATOR_TABLE;

pub const UPSERT_CONDITIONAL_VALIDATOR_OPERATION: &str = "conditional_validator_upsert";
pub const LOAD_CONDITIONAL_VALIDATORS_OPERATION: &str = "conditional_validator_load";
pub const DELETE_CONDITIONAL_VALIDATOR_OPERATION: &str = "conditional_validator_delete";
pub const DELETE_SCOPE_CONDITIONAL_VALIDATORS_OPERATION: &str =
    "conditional_validator_delete_scope";

const NEGATIVE_STORED_AT: &str = "conditional validator stored_at must not be negative";
const CAPACITY_UNREPRESENTABLE: &str = "conditional validator capacity is unrepresentable as i64";
const COUNT_UNREPRESENTABLE: &str = "conditional validator count is unrepresentable as usize";
const EVICTION_MISMATCH: &str = "conditional validator eviction removed an unexpected row count";
const OVER_CAPACITY: &str = "stored conditional validators exceed their per-scope capacity";
const INVALID_ACCOUNT_SCOPE: &str = "conditional validator account scope is empty or too long";
const INVALID_REQUEST_KEY: &str = "conditional validator request key is empty or too long";

fn capacity() -> Result<i64> {
    i64::try_from(MAX_CONDITIONAL_VALIDATORS)
        .map_err(|_| Error::Validation { reason: CAPACITY_UNREPRESENTABLE.to_string() })
}

fn require_bounded(value: &str, max_bytes: usize, reason: &str) -> Result<()> {
    if value.is_empty() || value.len() > max_bytes {
        return Err(Error::Validation { reason: reason.to_string() });
    }
    Ok(())
}

fn require_account_scope(account_scope: &str) -> Result<()> {
    require_bounded(account_scope, MAX_CONDITIONAL_ACCOUNT_SCOPE_BYTES, INVALID_ACCOUNT_SCOPE)
}

pub fn upsert_conditional_validator(
    connection: &mut SqliteConnection,
    record: &ConditionalValidatorRecord,
) -> Result<usize> {
    if record.stored_at() < 0 {
        return Err(Error::Validation {
            reason: format!("{NEGATIVE_STORED_AT}: {}", record.stored_at()),
        });
    }
    let encoded = DbConditionalRequestValidator {
        account_scope: record.account_scope().to_string(),
        request_key: record.request_key().to_string(),
        etag: record.etag().map(str::to_string),
        last_modified: record.last_modified().map(str::to_string),
        stored_at: record.stored_at(),
    };
    let limit = capacity()?;
    unwrap_transaction(
        UPSERT_CONDITIONAL_VALIDATOR_OPERATION,
        CONDITIONAL_REQUEST_VALIDATOR_TABLE,
        connection.transaction::<usize, SqlTransactionError, _>(|conn| {
            let evicted = upsert_and_evict(conn, &encoded, limit)?;
            Ok(evicted)
        }),
    )
}

pub fn load_conditional_validators(
    connection: &mut SqliteConnection,
    account_scope: &str,
) -> Result<Vec<ConditionalValidatorRecord>> {
    require_account_scope(account_scope)?;
    let limit = capacity()?;
    let rows: Vec<DbConditionalRequestValidator> = validator_dsl::conditional_request_validator
        .filter(validator_dsl::account_scope.eq(account_scope))
        .select(DbConditionalRequestValidator::as_select())
        .order(validator_dsl::stored_at.desc())
        .then_order_by(validator_dsl::request_key.asc())
        .limit(limit + 1)
        .load(connection)
        .map_err(|error| {
            map_backend_error(
                LOAD_CONDITIONAL_VALIDATORS_OPERATION,
                CONDITIONAL_REQUEST_VALIDATOR_TABLE,
                error,
            )
        })?;
    if rows.len() > MAX_CONDITIONAL_VALIDATORS {
        return Err(Error::Validation {
            reason: format!("{OVER_CAPACITY}: more than {MAX_CONDITIONAL_VALIDATORS}"),
        });
    }
    let mut records = Vec::with_capacity(rows.len());
    for row in rows {
        if row.stored_at < 0 {
            return Err(Error::Validation {
                reason: format!("{NEGATIVE_STORED_AT}: {}", row.stored_at),
            });
        }
        records.push(ConditionalValidatorRecord::new(
            row.account_scope,
            row.request_key,
            row.etag,
            row.last_modified,
            row.stored_at,
        )?);
    }
    Ok(records)
}

pub fn delete_conditional_validator(
    connection: &mut SqliteConnection,
    account_scope: &str,
    request_key: &str,
) -> Result<usize> {
    require_account_scope(account_scope)?;
    require_bounded(request_key, MAX_CONDITIONAL_REQUEST_KEY_BYTES, INVALID_REQUEST_KEY)?;
    diesel::delete(
        validator_dsl::conditional_request_validator
            .find((account_scope.to_string(), request_key.to_string())),
    )
    .execute(connection)
    .map_err(|error| {
        map_backend_error(
            DELETE_CONDITIONAL_VALIDATOR_OPERATION,
            CONDITIONAL_REQUEST_VALIDATOR_TABLE,
            error,
        )
    })
}

pub fn delete_conditional_validators_for_scope(
    connection: &mut SqliteConnection,
    account_scope: &str,
) -> Result<usize> {
    require_account_scope(account_scope)?;
    diesel::delete(
        validator_dsl::conditional_request_validator
            .filter(validator_dsl::account_scope.eq(account_scope)),
    )
    .execute(connection)
    .map_err(|error| {
        map_backend_error(
            DELETE_SCOPE_CONDITIONAL_VALIDATORS_OPERATION,
            CONDITIONAL_REQUEST_VALIDATOR_TABLE,
            error,
        )
    })
}

fn upsert_and_evict(
    conn: &mut SqliteConnection,
    encoded: &DbConditionalRequestValidator,
    limit: i64,
) -> Result<usize> {
    let backend = |error: diesel::result::Error| {
        map_backend_error(
            UPSERT_CONDITIONAL_VALIDATOR_OPERATION,
            CONDITIONAL_REQUEST_VALIDATOR_TABLE,
            error,
        )
    };

    let updated = diesel::update(
        validator_dsl::conditional_request_validator
            .find((&encoded.account_scope, &encoded.request_key)),
    )
    .set((
        validator_dsl::etag.eq(&encoded.etag),
        validator_dsl::last_modified.eq(&encoded.last_modified),
        validator_dsl::stored_at.eq(encoded.stored_at),
    ))
    .execute(conn)
    .map_err(backend)?;
    if updated == 0 {
        diesel::insert_into(validator_dsl::conditional_request_validator)
            .values(encoded)
            .execute(conn)
            .map_err(backend)?;
    }

    let stored: i64 = validator_dsl::conditional_request_validator
        .filter(validator_dsl::account_scope.eq(&encoded.account_scope))
        .count()
        .get_result(conn)
        .map_err(backend)?;
    let excess = stored - limit;
    if excess <= 0 {
        return Ok(0);
    }

    let oldest: Vec<String> = validator_dsl::conditional_request_validator
        .filter(validator_dsl::account_scope.eq(&encoded.account_scope))
        .select(validator_dsl::request_key)
        .order(validator_dsl::stored_at.asc())
        .then_order_by(validator_dsl::request_key.asc())
        .limit(excess)
        .load(conn)
        .map_err(backend)?;
    let mut evicted = 0usize;
    for request_key in &oldest {
        evicted += diesel::delete(
            validator_dsl::conditional_request_validator
                .find((&encoded.account_scope, request_key)),
        )
        .execute(conn)
        .map_err(backend)?;
    }
    let expected = usize::try_from(excess)
        .map_err(|_| Error::Validation { reason: COUNT_UNREPRESENTABLE.to_string() })?;
    if evicted != expected {
        return Err(Error::Validation {
            reason: format!("{EVICTION_MISMATCH}: evicted {evicted}, expected {expected}"),
        });
    }
    Ok(evicted)
}
