use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use shared_errors::{Error, Result};
use shared_types::{
    LocalCheckDefinition, LocalCheckRun, LocalCheckVerdict, LocalCommitOid, LocalPullRequestId,
    LocalRepositoryIdentity, MAX_LOCAL_CHECK_ARGUMENT_BYTES, MAX_LOCAL_CHECK_ARGUMENTS,
    MAX_LOCAL_CHECK_DEFINITIONS, MAX_LOCAL_CHECK_FAILURE_REASON_BYTES, MAX_LOCAL_CHECK_NAME_BYTES,
    MAX_LOCAL_CHECK_OUTPUT_BYTES, MAX_LOCAL_CHECK_PROGRAM_BYTES, MAX_LOCAL_CHECK_TIMEOUT_SECS,
};

use crate::sql::error::{map_backend_error, write_transaction};
use crate::sql::tables::{LOCAL_CHECK_DEFINITIONS_TABLE, LOCAL_CHECK_RUNS_TABLE};

const LIST_OPERATION: &str = "local_check_definitions_list";
const PUT_OPERATION: &str = "local_check_definition_put";
const REMOVE_OPERATION: &str = "local_check_definition_remove";
const RECORD_OPERATION: &str = "local_check_run_record";
const PRUNE_OPERATION: &str = "local_check_run_prune";
const LATEST_OPERATION: &str = "local_check_run_latest";
const INVALID_DEFINITION: &str = "local check definition is invalid";
const INVALID_RUN: &str = "local check run is invalid";
const COMMIT_OID_BYTES: usize = 40;
pub const MAX_LOCAL_CHECK_RUNS_PER_HEAD: i64 = 20;
const PRUNE_SUPERSEDED_RUNS: &str = "DELETE FROM local_check_runs WHERE repository_identity = ? AND local_pull_request_id = ? AND head_oid = ? AND started_at NOT IN (SELECT started_at FROM local_check_runs WHERE repository_identity = ? AND local_pull_request_id = ? AND head_oid = ? ORDER BY started_at DESC LIMIT ?)";
const JSON_ESCAPE_FACTOR: usize = 6;
const JSON_ARGUMENT_OVERHEAD_BYTES: usize = 3;
const JSON_ARRAY_OVERHEAD_BYTES: usize = 1;
const JSON_RUN_RESULT_OVERHEAD_BYTES: usize = 512;
const JSON_RUN_OVERHEAD_BYTES: usize = 4096;
const MAX_ARGUMENTS_JSON_STORAGE_BYTES: usize = 1_573_057;
const MAX_RUN_JSON_STORAGE_BYTES: usize = 12_824_576;
const MAX_ARGUMENTS_JSON_BYTES: usize = MAX_LOCAL_CHECK_ARGUMENTS
    * (MAX_LOCAL_CHECK_ARGUMENT_BYTES * JSON_ESCAPE_FACTOR + JSON_ARGUMENT_OVERHEAD_BYTES)
    + JSON_ARRAY_OVERHEAD_BYTES;
const MAX_RUN_JSON_BYTES: usize = MAX_LOCAL_CHECK_DEFINITIONS
    * ((MAX_LOCAL_CHECK_NAME_BYTES
        + MAX_LOCAL_CHECK_OUTPUT_BYTES
        + MAX_LOCAL_CHECK_FAILURE_REASON_BYTES)
        * JSON_ESCAPE_FACTOR
        + JSON_RUN_RESULT_OVERHEAD_BYTES)
    + JSON_RUN_OVERHEAD_BYTES;
const _: () = assert!(MAX_ARGUMENTS_JSON_BYTES <= MAX_ARGUMENTS_JSON_STORAGE_BYTES);
const _: () = assert!(MAX_RUN_JSON_BYTES <= MAX_RUN_JSON_STORAGE_BYTES);

#[derive(Queryable, Selectable)]
#[diesel(table_name = crate::sql::schema::local_check_definitions)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct DbLocalCheckDefinition {
    repository_identity: String,
    name: String,
    program: String,
    args_json: String,
    timeout_secs: i64,
}

#[derive(Insertable)]
#[diesel(table_name = crate::sql::schema::local_check_definitions)]
struct DbNewLocalCheckDefinition<'a> {
    repository_identity: &'a str,
    name: &'a str,
    program: &'a str,
    args_json: &'a str,
    timeout_secs: i64,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = crate::sql::schema::local_check_runs)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct DbLocalCheckRun {
    repository_identity: String,
    local_pull_request_id: String,
    head_oid: String,
    started_at: i64,
    finished_at: i64,
    run_json: String,
}

#[derive(Insertable)]
#[diesel(table_name = crate::sql::schema::local_check_runs)]
struct DbNewLocalCheckRun<'a> {
    repository_identity: &'a str,
    local_pull_request_id: &'a str,
    head_oid: &'a str,
    started_at: i64,
    finished_at: i64,
    run_json: &'a str,
}

pub fn validate_local_check_definition(definition: &LocalCheckDefinition) -> Result<()> {
    let plain_program = !definition.program.contains('/') && !definition.program.contains('\\');
    let fields_valid = valid_text(&definition.name, MAX_LOCAL_CHECK_NAME_BYTES)
        && valid_text(&definition.program, MAX_LOCAL_CHECK_PROGRAM_BYTES)
        && plain_program
        && definition.args.len() <= MAX_LOCAL_CHECK_ARGUMENTS
        && definition.args.iter().all(|argument| {
            argument.len() <= MAX_LOCAL_CHECK_ARGUMENT_BYTES && !argument.as_bytes().contains(&0)
        })
        && (1..=MAX_LOCAL_CHECK_TIMEOUT_SECS).contains(&definition.timeout_secs);
    if !fields_valid {
        return Err(Error::Validation { reason: INVALID_DEFINITION.to_owned() });
    }
    Ok(())
}

pub fn list_local_check_definitions(
    connection: &mut SqliteConnection,
    repository_identity: &LocalRepositoryIdentity,
) -> Result<Vec<LocalCheckDefinition>> {
    use crate::sql::schema::local_check_definitions::dsl;

    let limit = i64::try_from(MAX_LOCAL_CHECK_DEFINITIONS)
        .map_err(|_| Error::Validation { reason: INVALID_DEFINITION.to_owned() })?;
    let rows: Vec<DbLocalCheckDefinition> = dsl::local_check_definitions
        .filter(dsl::repository_identity.eq(repository_identity.as_str()))
        .order(dsl::name.asc())
        .limit(limit + 1)
        .select(DbLocalCheckDefinition::as_select())
        .load(connection)
        .map_err(|error| map_backend_error(LIST_OPERATION, LOCAL_CHECK_DEFINITIONS_TABLE, error))?;
    if rows.len() > MAX_LOCAL_CHECK_DEFINITIONS {
        return Err(Error::Validation { reason: INVALID_DEFINITION.to_owned() });
    }
    rows.into_iter().map(DbLocalCheckDefinition::into_definition).collect()
}

pub fn put_local_check_definition(
    connection: &mut SqliteConnection,
    repository_identity: &LocalRepositoryIdentity,
    definition: &LocalCheckDefinition,
) -> Result<()> {
    write_transaction(connection, PUT_OPERATION, LOCAL_CHECK_DEFINITIONS_TABLE, |connection| {
        put_local_check_definition_inner(connection, repository_identity, definition)
    })
}

fn put_local_check_definition_inner(
    connection: &mut SqliteConnection,
    repository_identity: &LocalRepositoryIdentity,
    definition: &LocalCheckDefinition,
) -> Result<()> {
    use crate::sql::schema::local_check_definitions::dsl;

    validate_local_check_definition(definition)?;
    let existing: Option<String> = dsl::local_check_definitions
        .filter(dsl::repository_identity.eq(repository_identity.as_str()))
        .filter(dsl::name.eq(&definition.name))
        .select(dsl::name)
        .first(connection)
        .optional()
        .map_err(|error| map_backend_error(PUT_OPERATION, LOCAL_CHECK_DEFINITIONS_TABLE, error))?;
    let count: i64 = dsl::local_check_definitions
        .filter(dsl::repository_identity.eq(repository_identity.as_str()))
        .count()
        .get_result(connection)
        .map_err(|error| map_backend_error(PUT_OPERATION, LOCAL_CHECK_DEFINITIONS_TABLE, error))?;
    let limit = i64::try_from(MAX_LOCAL_CHECK_DEFINITIONS)
        .map_err(|_| Error::Validation { reason: INVALID_DEFINITION.to_owned() })?;
    if existing.is_none() && count >= limit {
        return Err(Error::Validation { reason: INVALID_DEFINITION.to_owned() });
    }
    let args_json = serde_json::to_string(&definition.args)
        .map_err(|_| Error::Validation { reason: INVALID_DEFINITION.to_owned() })?;
    if args_json.len() > MAX_ARGUMENTS_JSON_BYTES {
        return Err(Error::Validation { reason: INVALID_DEFINITION.to_owned() });
    }
    let timeout_secs = i64::try_from(definition.timeout_secs)
        .map_err(|_| Error::Validation { reason: INVALID_DEFINITION.to_owned() })?;
    let row = DbNewLocalCheckDefinition {
        repository_identity: repository_identity.as_str(),
        name: &definition.name,
        program: &definition.program,
        args_json: &args_json,
        timeout_secs,
    };
    diesel::insert_into(dsl::local_check_definitions)
        .values(&row)
        .on_conflict((dsl::repository_identity, dsl::name))
        .do_update()
        .set((
            dsl::program.eq(row.program),
            dsl::args_json.eq(row.args_json),
            dsl::timeout_secs.eq(row.timeout_secs),
        ))
        .execute(connection)
        .map_err(|error| map_backend_error(PUT_OPERATION, LOCAL_CHECK_DEFINITIONS_TABLE, error))?;
    Ok(())
}

pub fn remove_local_check_definition(
    connection: &mut SqliteConnection,
    repository_identity: &LocalRepositoryIdentity,
    name: &str,
) -> Result<bool> {
    write_transaction(connection, REMOVE_OPERATION, LOCAL_CHECK_DEFINITIONS_TABLE, |connection| {
        remove_local_check_definition_inner(connection, repository_identity, name)
    })
}

fn remove_local_check_definition_inner(
    connection: &mut SqliteConnection,
    repository_identity: &LocalRepositoryIdentity,
    name: &str,
) -> Result<bool> {
    use crate::sql::schema::local_check_definitions::dsl;

    if !valid_text(name, MAX_LOCAL_CHECK_NAME_BYTES) {
        return Err(Error::Validation { reason: INVALID_DEFINITION.to_owned() });
    }
    let deleted = diesel::delete(
        dsl::local_check_definitions
            .filter(dsl::repository_identity.eq(repository_identity.as_str()))
            .filter(dsl::name.eq(name)),
    )
    .execute(connection)
    .map_err(|error| map_backend_error(REMOVE_OPERATION, LOCAL_CHECK_DEFINITIONS_TABLE, error))?;
    Ok(deleted > 0)
}

pub fn record_local_check_run(
    connection: &mut SqliteConnection,
    repository_identity: &LocalRepositoryIdentity,
    pull_request_id: &LocalPullRequestId,
    run: &LocalCheckRun,
) -> Result<()> {
    write_transaction(connection, RECORD_OPERATION, LOCAL_CHECK_RUNS_TABLE, |connection| {
        record_local_check_run_inner(connection, repository_identity, pull_request_id, run)
    })
}

fn record_local_check_run_inner(
    connection: &mut SqliteConnection,
    repository_identity: &LocalRepositoryIdentity,
    pull_request_id: &LocalPullRequestId,
    run: &LocalCheckRun,
) -> Result<()> {
    use crate::sql::schema::local_check_runs::dsl;

    validate_run(run)?;
    let run_json = serde_json::to_string(run)
        .map_err(|_| Error::Validation { reason: INVALID_RUN.to_owned() })?;
    if run_json.len() > MAX_RUN_JSON_BYTES {
        return Err(Error::Validation { reason: INVALID_RUN.to_owned() });
    }
    let row = DbNewLocalCheckRun {
        repository_identity: repository_identity.as_str(),
        local_pull_request_id: pull_request_id.as_str(),
        head_oid: run.head_oid.as_str(),
        started_at: run.started_at,
        finished_at: run.finished_at,
        run_json: &run_json,
    };
    diesel::insert_into(dsl::local_check_runs)
        .values(&row)
        .on_conflict((
            dsl::repository_identity,
            dsl::local_pull_request_id,
            dsl::head_oid,
            dsl::started_at,
        ))
        .do_update()
        .set((dsl::finished_at.eq(row.finished_at), dsl::run_json.eq(row.run_json)))
        .execute(connection)
        .map_err(|error| map_backend_error(RECORD_OPERATION, LOCAL_CHECK_RUNS_TABLE, error))?;
    diesel::sql_query(PRUNE_SUPERSEDED_RUNS)
        .bind::<Text, _>(repository_identity.as_str())
        .bind::<Text, _>(pull_request_id.as_str())
        .bind::<Text, _>(run.head_oid.as_str())
        .bind::<Text, _>(repository_identity.as_str())
        .bind::<Text, _>(pull_request_id.as_str())
        .bind::<Text, _>(run.head_oid.as_str())
        .bind::<BigInt, _>(MAX_LOCAL_CHECK_RUNS_PER_HEAD)
        .execute(connection)
        .map_err(|error| map_backend_error(PRUNE_OPERATION, LOCAL_CHECK_RUNS_TABLE, error))?;
    Ok(())
}

pub fn latest_local_check_run(
    connection: &mut SqliteConnection,
    repository_identity: &LocalRepositoryIdentity,
    pull_request_id: &LocalPullRequestId,
    head_oid: &LocalCommitOid,
) -> Result<Option<LocalCheckRun>> {
    use crate::sql::schema::local_check_runs::dsl;

    let row: Option<DbLocalCheckRun> = dsl::local_check_runs
        .filter(dsl::repository_identity.eq(repository_identity.as_str()))
        .filter(dsl::local_pull_request_id.eq(pull_request_id.as_str()))
        .filter(dsl::head_oid.eq(head_oid.as_str()))
        .order(dsl::started_at.desc())
        .select(DbLocalCheckRun::as_select())
        .first(connection)
        .optional()
        .map_err(|error| map_backend_error(LATEST_OPERATION, LOCAL_CHECK_RUNS_TABLE, error))?;
    row.map(DbLocalCheckRun::into_run).transpose()
}

pub fn latest_local_check_verdict(
    connection: &mut SqliteConnection,
    repository_identity: &LocalRepositoryIdentity,
    pull_request_id: &LocalPullRequestId,
    head_oid: &LocalCommitOid,
) -> Result<LocalCheckVerdict> {
    Ok(match latest_local_check_run(connection, repository_identity, pull_request_id, head_oid)? {
        Some(run) => run.verdict,
        None => LocalCheckVerdict::NotRun,
    })
}

fn valid_text(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && !value.chars().any(char::is_control)
        && !value.as_bytes().contains(&0)
}

fn validate_run(run: &LocalCheckRun) -> Result<()> {
    let failed = run
        .checks
        .iter()
        .filter(|check| !matches!(check.status, shared_types::LocalCheckStatus::Passed))
        .map(|check| check.name.clone())
        .collect::<Vec<_>>();
    let expected_verdict = if run.checks.is_empty() {
        LocalCheckVerdict::NotRun
    } else if failed.is_empty() {
        LocalCheckVerdict::Green
    } else {
        LocalCheckVerdict::Red { failed }
    };
    let valid = run.started_at >= 0
        && run.finished_at >= run.started_at
        && run.head_oid.as_str().len() == COMMIT_OID_BYTES
        && run.head_oid.as_str().bytes().all(|byte| byte.is_ascii_hexdigit())
        && run.checks.len() <= MAX_LOCAL_CHECK_DEFINITIONS
        && run.verdict == expected_verdict
        && run.checks.iter().all(|check| {
            valid_text(&check.name, MAX_LOCAL_CHECK_NAME_BYTES)
                && check.output_excerpt.len() <= MAX_LOCAL_CHECK_OUTPUT_BYTES
                && match &check.status {
                    shared_types::LocalCheckStatus::LaunchFailed { reason }
                    | shared_types::LocalCheckStatus::Unavailable { reason } => {
                        !reason.is_empty() && reason.len() <= MAX_LOCAL_CHECK_FAILURE_REASON_BYTES
                    }
                    _ => true,
                }
        });
    if !valid {
        return Err(Error::Validation { reason: INVALID_RUN.to_owned() });
    }
    Ok(())
}

impl DbLocalCheckDefinition {
    fn into_definition(self) -> Result<LocalCheckDefinition> {
        let _repository_identity = self.repository_identity;
        if self.args_json.len() > MAX_ARGUMENTS_JSON_BYTES {
            return Err(Error::Validation { reason: INVALID_DEFINITION.to_owned() });
        }
        let args = serde_json::from_str(&self.args_json)
            .map_err(|_| Error::Validation { reason: INVALID_DEFINITION.to_owned() })?;
        let timeout_secs = u64::try_from(self.timeout_secs)
            .map_err(|_| Error::Validation { reason: INVALID_DEFINITION.to_owned() })?;
        let definition =
            LocalCheckDefinition { name: self.name, program: self.program, args, timeout_secs };
        validate_local_check_definition(&definition)?;
        Ok(definition)
    }
}

impl DbLocalCheckRun {
    fn into_run(self) -> Result<LocalCheckRun> {
        if self.run_json.len() > MAX_RUN_JSON_BYTES {
            return Err(Error::Validation { reason: INVALID_RUN.to_owned() });
        }
        let run: LocalCheckRun = serde_json::from_str(&self.run_json)
            .map_err(|_| Error::Validation { reason: INVALID_RUN.to_owned() })?;
        if self.repository_identity.is_empty()
            || self.local_pull_request_id.is_empty()
            || self.head_oid != run.head_oid.as_str()
            || self.started_at != run.started_at
            || self.finished_at != run.finished_at
        {
            return Err(Error::Validation { reason: INVALID_RUN.to_owned() });
        }
        validate_run(&run)?;
        Ok(run)
    }
}
