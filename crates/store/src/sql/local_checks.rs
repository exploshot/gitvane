use shared_errors::{Error, Result};
use shared_types::{
    LocalCheckDefinition, LocalCheckRun, LocalCheckVerdict, LocalCommitOid, LocalPullRequestId,
    LocalRepositoryIdentity, MAX_LOCAL_CHECK_ARGUMENT_BYTES, MAX_LOCAL_CHECK_ARGUMENTS,
    MAX_LOCAL_CHECK_DEFINITIONS, MAX_LOCAL_CHECK_FAILURE_REASON_BYTES, MAX_LOCAL_CHECK_NAME_BYTES,
    MAX_LOCAL_CHECK_OUTPUT_BYTES, MAX_LOCAL_CHECK_PROGRAM_BYTES, MAX_LOCAL_CHECK_RUN_RESULTS,
    MAX_LOCAL_CHECK_TIMEOUT_SECS,
};

use crate::engine::{
    Engine, LOCAL_CHECK_DEFINITIONS, LOCAL_CHECK_RUNS, RecordKey, RecordVersion, Snapshot, WriteSet,
};

const INVALID_DEFINITION: &str = "local check definition is invalid";
const INVALID_RUN: &str = "local check run is invalid";
const COMMIT_OID_BYTES: usize = 40;
pub const MAX_LOCAL_CHECK_RUNS_PER_HEAD: i64 = 20;
const JSON_ESCAPE_FACTOR: usize = 6;
const JSON_ARGUMENT_OVERHEAD_BYTES: usize = 3;
const JSON_ARRAY_OVERHEAD_BYTES: usize = 1;
const MAX_ARGUMENTS_JSON_STORAGE_BYTES: usize = 1_573_057;
const MAX_RUN_JSON_STORAGE_BYTES: usize = 12_824_576;
const MAX_ARGUMENTS_JSON_BYTES: usize = MAX_LOCAL_CHECK_ARGUMENTS
    * (MAX_LOCAL_CHECK_ARGUMENT_BYTES * JSON_ESCAPE_FACTOR + JSON_ARGUMENT_OVERHEAD_BYTES)
    + JSON_ARRAY_OVERHEAD_BYTES;
const _: () = assert!(MAX_ARGUMENTS_JSON_BYTES <= MAX_ARGUMENTS_JSON_STORAGE_BYTES);

fn invalid_definition() -> Error {
    Error::Validation { reason: INVALID_DEFINITION.to_owned() }
}

fn invalid_run() -> Error {
    Error::Validation { reason: INVALID_RUN.to_owned() }
}

fn repository_key(repository_identity: &LocalRepositoryIdentity) -> RecordKey {
    RecordKey::new().text(repository_identity.as_str())
}

fn definition_key(repository_identity: &LocalRepositoryIdentity, name: &str) -> RecordKey {
    repository_key(repository_identity).text(name)
}

fn head_key(
    repository_identity: &LocalRepositoryIdentity,
    pull_request_id: &LocalPullRequestId,
    head_oid: &str,
) -> RecordKey {
    repository_key(repository_identity).text(pull_request_id.as_str()).text(head_oid)
}

fn run_key(
    repository_identity: &LocalRepositoryIdentity,
    pull_request_id: &LocalPullRequestId,
    head_oid: &str,
    started_at: i64,
) -> RecordKey {
    head_key(repository_identity, pull_request_id, head_oid).i64(started_at)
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
    engine: &Engine,
    repository_identity: &LocalRepositoryIdentity,
) -> Result<Vec<LocalCheckDefinition>> {
    let snapshot = engine.snapshot()?;
    let records =
        snapshot.scan_prefix(&LOCAL_CHECK_DEFINITIONS, &repository_key(repository_identity))?;
    if records.len() > MAX_LOCAL_CHECK_DEFINITIONS {
        return Err(invalid_definition());
    }
    records
        .into_iter()
        .map(|(_, record)| {
            validate_local_check_definition(&record.value)?;
            Ok(record.value)
        })
        .collect()
}

pub fn put_local_check_definition(
    engine: &Engine,
    repository_identity: &LocalRepositoryIdentity,
    definition: &LocalCheckDefinition,
) -> Result<()> {
    validate_local_check_definition(definition)?;
    let args_json = serde_json::to_string(&definition.args).map_err(|_| invalid_definition())?;
    if args_json.len() > MAX_ARGUMENTS_JSON_BYTES {
        return Err(invalid_definition());
    }
    let key = definition_key(repository_identity, &definition.name);
    engine.commit_optimistic(|snapshot| {
        let existing = snapshot.version(&LOCAL_CHECK_DEFINITIONS, &key)?;
        let count = snapshot
            .scan_prefix(&LOCAL_CHECK_DEFINITIONS, &repository_key(repository_identity))?
            .len();
        if existing == RecordVersion::ABSENT && count >= MAX_LOCAL_CHECK_DEFINITIONS {
            return Err(invalid_definition());
        }
        let mut writes = WriteSet::new();
        writes.put_if(&LOCAL_CHECK_DEFINITIONS, &key, existing, definition)?;
        Ok((writes, ()))
    })
}

pub fn remove_local_check_definition(
    engine: &Engine,
    repository_identity: &LocalRepositoryIdentity,
    name: &str,
) -> Result<bool> {
    if !valid_text(name, MAX_LOCAL_CHECK_NAME_BYTES) {
        return Err(invalid_definition());
    }
    let key = definition_key(repository_identity, name);
    engine.commit_optimistic(|snapshot| {
        let existing = snapshot.version(&LOCAL_CHECK_DEFINITIONS, &key)?;
        let mut writes = WriteSet::new();
        if existing != RecordVersion::ABSENT {
            writes.delete_if(&LOCAL_CHECK_DEFINITIONS, &key, existing)?;
        }
        Ok((writes, existing != RecordVersion::ABSENT))
    })
}

pub fn record_local_check_run(
    engine: &Engine,
    repository_identity: &LocalRepositoryIdentity,
    pull_request_id: &LocalPullRequestId,
    run: &LocalCheckRun,
) -> Result<()> {
    validate_run(run)?;
    let run_json = serde_json::to_string(run).map_err(|_| invalid_run())?;
    if run_json.len() > MAX_RUN_JSON_STORAGE_BYTES {
        return Err(invalid_run());
    }
    let retained = usize::try_from(MAX_LOCAL_CHECK_RUNS_PER_HEAD).map_err(|_| invalid_run())?;
    let head = head_key(repository_identity, pull_request_id, run.head_oid.as_str());
    let key = run_key(repository_identity, pull_request_id, run.head_oid.as_str(), run.started_at);
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        writes.put(&LOCAL_CHECK_RUNS, &key, &run_json)?;
        let existing = snapshot.scan_prefix(&LOCAL_CHECK_RUNS, &head)?;
        let mut keys: Vec<RecordKey> =
            existing.into_iter().map(|(existing_key, _)| existing_key).collect();
        if !keys.contains(&key) {
            keys.push(key.clone());
            keys.sort();
        }
        let superseded = keys.len().saturating_sub(retained);
        for stale in keys.iter().take(superseded) {
            if *stale != key {
                writes.delete(&LOCAL_CHECK_RUNS, stale)?;
            }
        }
        Ok((writes, ()))
    })
}

pub fn latest_local_check_run(
    engine: &Engine,
    repository_identity: &LocalRepositoryIdentity,
    pull_request_id: &LocalPullRequestId,
    head_oid: &LocalCommitOid,
) -> Result<Option<LocalCheckRun>> {
    let snapshot = engine.snapshot()?;
    latest_in(&snapshot, repository_identity, pull_request_id, head_oid)
}

fn latest_in(
    snapshot: &Snapshot,
    repository_identity: &LocalRepositoryIdentity,
    pull_request_id: &LocalPullRequestId,
    head_oid: &LocalCommitOid,
) -> Result<Option<LocalCheckRun>> {
    let head = head_key(repository_identity, pull_request_id, head_oid.as_str());
    snapshot
        .scan_prefix(&LOCAL_CHECK_RUNS, &head)?
        .pop()
        .map(|(_, record)| decode_run(&record.value, head_oid))
        .transpose()
}

pub fn latest_local_check_verdict(
    engine: &Engine,
    repository_identity: &LocalRepositoryIdentity,
    pull_request_id: &LocalPullRequestId,
    head_oid: &LocalCommitOid,
) -> Result<LocalCheckVerdict> {
    Ok(match latest_local_check_run(engine, repository_identity, pull_request_id, head_oid)? {
        Some(run) => run.verdict,
        None => LocalCheckVerdict::NotRun,
    })
}

fn decode_run(run_json: &str, head_oid: &LocalCommitOid) -> Result<LocalCheckRun> {
    if run_json.len() > MAX_RUN_JSON_STORAGE_BYTES {
        return Err(invalid_run());
    }
    let run: LocalCheckRun = serde_json::from_str(run_json).map_err(|_| invalid_run())?;
    if run.head_oid != *head_oid {
        return Err(invalid_run());
    }
    validate_run(&run)?;
    Ok(run)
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
        && run.checks.len() <= MAX_LOCAL_CHECK_RUN_RESULTS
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
