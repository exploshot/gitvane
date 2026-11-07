use diesel::dsl::{case_when, count_star, exists};
use diesel::expression::IntoSql;
use diesel::prelude::*;
use diesel::sql_types::Bool;
use diesel::upsert::excluded;
use shared_errors::{Error, Result};
use shared_types::preview::{
    GuestLiveness, PREVIEW_SCHEMA_VERSION, PREVIEW_SHA256_HEX_BYTES, PreviewAdapterSnapshot,
    PreviewConnection, PreviewFailure, PreviewIdentity, PreviewLocalAuthorization, PreviewPhase,
    PreviewProposal, PreviewProposalLayer, PreviewSession, PreviewSettings, PreviewStartOutcome,
    PreviewStopReason, PreviewUnavailable, resolve_preview_proposal,
};
use shared_types::repository_configuration::{MAX_CONFIGURATION_LAYERS, ResolutionContext};

use crate::sql::error::{map_backend_error as sql_error, write_transaction};
use crate::sql::schema::{
    preview_mapping, preview_sessions, preview_settings, preview_vm_ownership, pull_request,
};
use crate::sql::worker::{SqlStore, payload_bytes_of};

diesel::define_sql_function! {
    fn length(value: diesel::sql_types::Binary) -> diesel::sql_types::BigInt;
}

const SETTINGS_TABLE: &str = "preview_settings";
const SESSIONS_TABLE: &str = "preview_sessions";
const MAPPING_TABLE: &str = "preview_mapping";
const VM_OWNERSHIP_TABLE: &str = "preview_vm_ownership";
const SETTINGS_OPERATION: &str = "preview_settings";
const SESSION_OPERATION: &str = "preview_session";
const INVALID_RECORD: &str = "invalid preview record";
const INVALID_INPUT: &str = "invalid preview input";
const SESSION_MISSING: &str = "preview session is unavailable";
const EXPECTED_ROWS: usize = 1;
const MAX_SESSION_ID_MATCHES: usize = EXPECTED_ROWS + 1;
const MAX_PREVIEW_JSON_BYTES: usize = 64 * 1024;
const MAX_PREVIEW_LAYERS_JSON_BYTES: usize =
    MAX_PREVIEW_JSON_BYTES * (MAX_CONFIGURATION_LAYERS + 1);
const INITIAL_GENERATION: u64 = 1;
const BOOLEAN_FALSE: i32 = 0;
const BOOLEAN_TRUE: i32 = 1;
const PREVIEW_ENDPOINT_HOST: &str = "127.0.0.1";
pub const PREVIEW_LOG_CAPACITY_BYTES: usize = 1024 * 1024;
const MAX_MAPPING_SESSIONS: i64 = 64;
const MAPPING_QUERY_LIMIT: i64 = MAX_MAPPING_SESSIONS + 1;
const RUNNING_PHASE: &str = "running";
const READY_PHASE: &str = "ready";

macro_rules! scoped {
    ($table:ident, $identity:expr) => {
        $table::table
            .filter($table::repository_identity.eq(&$identity.repository_identity))
            .filter($table::provider_repository_id.eq(&$identity.provider_repository_id))
            .filter($table::pull_request_id.eq(&$identity.pull_request_id))
            .filter($table::revision.eq(&$identity.revision))
    };
}

macro_rules! vm_for_session {
    () => {
        preview_vm_ownership::table
            .filter(
                preview_vm_ownership::repository_identity.eq(preview_sessions::repository_identity),
            )
            .filter(
                preview_vm_ownership::provider_repository_id
                    .eq(preview_sessions::provider_repository_id),
            )
            .filter(preview_vm_ownership::pull_request_id.eq(preview_sessions::pull_request_id))
            .filter(preview_vm_ownership::revision.eq(preview_sessions::revision))
    };
}

pub struct StoredPreviewMapping {
    pub identity: PreviewIdentity,
    pub generation: u64,
    pub phase: PreviewPhase,
    pub worktree_path: Option<String>,
    pub source_prefix: Option<String>,
    pub adapter: Option<PreviewAdapterSnapshot>,
    pub changed_paths: Option<Vec<String>>,
}

#[derive(Queryable)]
struct MappingRow {
    repository_identity: String,
    provider_repository_id: String,
    pull_request_id: String,
    revision: String,
    generation: i64,
    phase: String,
    worktree_path: Option<String>,
    source_prefix: Option<String>,
    adapter_json: Option<String>,
    changed_paths_json: Option<String>,
    mapping_generation: Option<i64>,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = preview_settings)]
struct SettingsRow {
    schema_version: i32,
    proposal_json: String,
    local_authorization_json: Option<String>,
    proposal_layers_json: String,
}

#[derive(Queryable)]
struct RecoveryRow {
    repository_identity: String,
    provider_repository_id: String,
    pull_request_id: String,
    revision: String,
    generation: i64,
    worktree_common_path: String,
    worktree_name: String,
    worktree_path: String,
}

#[derive(Queryable)]
struct SnapshotRecoveryRow {
    repository_identity: String,
    provider_repository_id: String,
    pull_request_id: String,
    revision: String,
    generation: i64,
    snapshot_path: String,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = preview_vm_ownership)]
struct VmRecoveryRow {
    repository_identity: String,
    provider_repository_id: String,
    pull_request_id: String,
    revision: String,
    generation: i64,
    session_id: String,
    share_path: String,
    scratch_path: String,
    guest_liveness_json: String,
    owner_process_identity: Option<String>,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = preview_sessions)]
struct SessionIdentityRow {
    repository_identity: String,
    provider_repository_id: String,
    pull_request_id: String,
    revision: String,
}

pub struct PreviewRecoveryWorkspace {
    pub identity: PreviewIdentity,
    pub generation: u64,
    pub common_path: String,
    pub name: String,
    pub path: String,
}

pub struct PreviewRecoverySnapshot {
    pub identity: PreviewIdentity,
    pub generation: u64,
    pub path: String,
}

pub struct PreviewRecoveryVm {
    pub identity: PreviewIdentity,
    pub generation: u64,
    pub session_id: String,
    pub share_path: String,
    pub scratch_path: String,
    pub liveness: GuestLiveness,
    pub owner_process_identity: Option<String>,
}

pub struct DurablePreviewSession {
    pub session: PreviewSession,
    pub repository_path: Option<String>,
    pub session_id: Option<String>,
    pub owner_process_identity: Option<String>,
    pub stop_requested: bool,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = preview_sessions)]
struct SessionRow {
    generation: i64,
    phase: String,
    connection: String,
    failure: Option<String>,
    stop_reason: Option<String>,
    cleanup_error: i32,
    owner_process_identity: Option<String>,
    session_id: Option<String>,
    logs: Vec<u8>,
    dropped_log_bytes: i64,
    stop_requested: i32,
    endpoint: Option<String>,
    repository_path: Option<String>,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = pull_request)]
struct PreviewRevisionsRow {
    head_oid: String,
    base_oid: Option<String>,
}

#[derive(Insertable)]
#[diesel(table_name = preview_settings)]
struct NewSettings<'a> {
    repository_identity: &'a str,
    provider_repository_id: &'a str,
    pull_request_id: &'a str,
    revision: &'a str,
    schema_version: i32,
    proposal_json: &'a str,
    local_authorization_json: Option<&'a str>,
    proposal_layers_json: &'a str,
}

#[derive(Insertable)]
#[diesel(table_name = preview_sessions)]
struct NewSession<'a> {
    repository_identity: &'a str,
    provider_repository_id: &'a str,
    pull_request_id: &'a str,
    revision: &'a str,
    generation: i64,
    phase: &'a str,
    connection: &'a str,
    failure: Option<&'a str>,
    stop_reason: Option<&'a str>,
    cleanup_error: i32,
    logs: &'a [u8],
    dropped_log_bytes: i64,
    endpoint: Option<&'a str>,
}

#[derive(Insertable)]
#[diesel(table_name = preview_mapping)]
struct NewMapping<'a> {
    repository_identity: &'a str,
    provider_repository_id: &'a str,
    pull_request_id: &'a str,
    revision: &'a str,
    generation: i64,
    source_prefix: &'a str,
    adapter_json: &'a str,
    changed_paths_json: &'a str,
}

#[derive(Insertable)]
#[diesel(table_name = preview_vm_ownership)]
struct NewVm<'a> {
    repository_identity: &'a str,
    provider_repository_id: &'a str,
    pull_request_id: &'a str,
    revision: &'a str,
    generation: i64,
    session_id: &'a str,
    share_path: &'a str,
    scratch_path: &'a str,
    owner_process_identity: Option<&'a str>,
}

fn invalid_input() -> Error {
    Error::Validation { reason: INVALID_INPUT.to_owned() }
}

fn corrupt(table: &str) -> Error {
    Error::Store {
        operation: SESSION_OPERATION,
        table: table.to_owned(),
        detail: INVALID_RECORD.to_owned(),
    }
}

fn valid_identity(identity: &PreviewIdentity) -> Result<()> {
    identity.validate().map_err(|_| invalid_input())
}

fn valid_endpoint(endpoint: &str) -> bool {
    let Ok(url) = url::Url::parse(endpoint) else {
        return false;
    };
    url.scheme() == "http"
        && url.host_str() == Some(PREVIEW_ENDPOINT_HOST)
        && url.port().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
}

fn encode<T: serde::Serialize>(value: &T) -> Result<String> {
    let encoded = serde_json::to_string(value).map_err(|_| invalid_input())?;
    if encoded.len() > MAX_PREVIEW_JSON_BYTES {
        return Err(invalid_input());
    }
    Ok(encoded)
}

fn encode_layers(layers: &[PreviewProposalLayer]) -> Result<String> {
    let encoded = serde_json::to_string(layers).map_err(|_| invalid_input())?;
    if encoded.len() > MAX_PREVIEW_LAYERS_JSON_BYTES {
        return Err(invalid_input());
    }
    Ok(encoded)
}

fn decode_layers(value: &str) -> Result<Vec<PreviewProposalLayer>> {
    if value.len() > MAX_PREVIEW_LAYERS_JSON_BYTES {
        return Err(corrupt(SETTINGS_TABLE));
    }
    serde_json::from_str(value).map_err(|_| corrupt(SETTINGS_TABLE))
}

fn decode<T: serde::de::DeserializeOwned>(value: &str, table: &str) -> Result<T> {
    if value.len() > MAX_PREVIEW_JSON_BYTES {
        return Err(corrupt(table));
    }
    serde_json::from_str(value).map_err(|_| corrupt(table))
}

fn enum_text<T: serde::Serialize>(value: &T) -> Result<String> {
    let serde_json::Value::String(text) =
        serde_json::to_value(value).map_err(|_| invalid_input())?
    else {
        return Err(invalid_input());
    };
    Ok(text)
}

fn parse_enum<T: serde::de::DeserializeOwned>(value: String) -> Result<T> {
    serde_json::from_value(serde_json::Value::String(value)).map_err(|_| corrupt(SESSIONS_TABLE))
}

fn load_settings(
    connection: &mut SqliteConnection,
    identity: &PreviewIdentity,
) -> Result<Option<PreviewSettings>> {
    valid_identity(identity)?;
    let row: Option<SettingsRow> = scoped!(preview_settings, identity)
        .select(SettingsRow::as_select())
        .first(connection)
        .optional()
        .map_err(|error| sql_error(SETTINGS_OPERATION, SETTINGS_TABLE, error))?;
    row.map(|row| {
        if row.schema_version != i32::from(PREVIEW_SCHEMA_VERSION) {
            return Err(corrupt(SETTINGS_TABLE));
        }
        let proposal = decode::<PreviewProposal>(&row.proposal_json, SETTINGS_TABLE)?;
        let proposal_sha256 = proposal.digest().map_err(|_| corrupt(SETTINGS_TABLE))?;
        let settings = PreviewSettings {
            identity: identity.clone(),
            proposal,
            proposal_sha256,
            local_authorization: row
                .local_authorization_json
                .as_deref()
                .map(|json| decode::<PreviewLocalAuthorization>(json, SETTINGS_TABLE))
                .transpose()?,
        };
        settings.validate().map_err(|_| corrupt(SETTINGS_TABLE))?;
        Ok(settings)
    })
    .transpose()
}

fn load_session(
    connection: &mut SqliteConnection,
    identity: &PreviewIdentity,
) -> Result<Option<PreviewSession>> {
    Ok(load_durable_session(connection, identity)?.map(|record| record.session))
}

fn load_durable_session(
    connection: &mut SqliteConnection,
    identity: &PreviewIdentity,
) -> Result<Option<DurablePreviewSession>> {
    valid_identity(identity)?;
    let row: Option<SessionRow> = scoped!(preview_sessions, identity)
        .select(SessionRow::as_select())
        .first(connection)
        .optional()
        .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
    row.map(|row| {
        if row.generation <= 0
            || row.dropped_log_bytes < 0
            || row.logs.len() > PREVIEW_LOG_CAPACITY_BYTES
            || !matches!(row.cleanup_error, BOOLEAN_FALSE | BOOLEAN_TRUE)
            || !matches!(row.stop_requested, BOOLEAN_FALSE | BOOLEAN_TRUE)
            || row.endpoint.as_deref().is_some_and(|endpoint| !valid_endpoint(endpoint))
        {
            return Err(corrupt(SESSIONS_TABLE));
        }
        let session = PreviewSession {
            identity: identity.clone(),
            generation: u64::try_from(row.generation).map_err(|_| corrupt(SESSIONS_TABLE))?,
            phase: parse_enum(row.phase)?,
            connection: parse_enum(row.connection)?,
            failure: row.failure.map(parse_enum::<PreviewFailure>).transpose()?,
            stop_reason: row.stop_reason.map(parse_enum::<PreviewStopReason>).transpose()?,
            cleanup_error: row.cleanup_error == BOOLEAN_TRUE,
            endpoint: row.endpoint,
            logs: row.logs,
            dropped_log_bytes: u64::try_from(row.dropped_log_bytes)
                .map_err(|_| corrupt(SESSIONS_TABLE))?,
            guest_running: None,
            snapshot_residue: None,
        };
        if session.phase == PreviewPhase::Failed && session.failure.is_none()
            || !matches!(session.phase, PreviewPhase::Ready | PreviewPhase::Running)
                && session.connection != PreviewConnection::Disconnected
        {
            return Err(corrupt(SESSIONS_TABLE));
        }
        Ok(DurablePreviewSession {
            session,
            repository_path: row.repository_path,
            session_id: row.session_id,
            owner_process_identity: row.owner_process_identity,
            stop_requested: row.stop_requested == BOOLEAN_TRUE,
        })
    })
    .transpose()
}

fn write_session(connection: &mut SqliteConnection, session: &PreviewSession) -> Result<()> {
    let generation = i64::try_from(session.generation).map_err(|_| invalid_input())?;
    let phase = enum_text(&session.phase)?;
    let connection_value = enum_text(&session.connection)?;
    let failure = session.failure.map(|value| enum_text(&value)).transpose()?;
    let stop_reason = session.stop_reason.map(|value| enum_text(&value)).transpose()?;
    let dropped_log_bytes =
        i64::try_from(session.dropped_log_bytes).map_err(|_| invalid_input())?;
    let changed = diesel::insert_into(preview_sessions::table)
        .values(NewSession {
            repository_identity: &session.identity.repository_identity,
            provider_repository_id: &session.identity.provider_repository_id,
            pull_request_id: &session.identity.pull_request_id,
            revision: &session.identity.revision,
            generation,
            phase: &phase,
            connection: &connection_value,
            failure: failure.as_deref(),
            stop_reason: stop_reason.as_deref(),
            cleanup_error: if session.cleanup_error { BOOLEAN_TRUE } else { BOOLEAN_FALSE },
            logs: &session.logs,
            dropped_log_bytes,
            endpoint: session.endpoint.as_deref(),
        })
        .on_conflict((
            preview_sessions::repository_identity,
            preview_sessions::provider_repository_id,
            preview_sessions::pull_request_id,
            preview_sessions::revision,
        ))
        .do_update()
        .set((
            preview_sessions::generation.eq(excluded(preview_sessions::generation)),
            preview_sessions::phase.eq(excluded(preview_sessions::phase)),
            preview_sessions::connection.eq(excluded(preview_sessions::connection)),
            preview_sessions::failure.eq(excluded(preview_sessions::failure)),
            preview_sessions::stop_reason.eq(excluded(preview_sessions::stop_reason)),
            preview_sessions::cleanup_error.eq(excluded(preview_sessions::cleanup_error)),
            preview_sessions::logs.eq(excluded(preview_sessions::logs)),
            preview_sessions::dropped_log_bytes.eq(excluded(preview_sessions::dropped_log_bytes)),
            preview_sessions::endpoint.eq(excluded(preview_sessions::endpoint)),
        ))
        .execute(connection)
        .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
    if changed != EXPECTED_ROWS {
        return Err(corrupt(SESSIONS_TABLE));
    }
    Ok(())
}

fn write_settings(
    connection: &mut SqliteConnection,
    settings: &PreviewSettings,
    layers: &[PreviewProposalLayer],
) -> Result<()> {
    settings.validate().map_err(|_| invalid_input())?;
    let proposal_json = encode(&settings.proposal)?;
    let authorization_json = settings.local_authorization.as_ref().map(encode).transpose()?;
    let layers_json = encode_layers(layers)?;
    let changed = diesel::insert_into(preview_settings::table)
        .values(NewSettings {
            repository_identity: &settings.identity.repository_identity,
            provider_repository_id: &settings.identity.provider_repository_id,
            pull_request_id: &settings.identity.pull_request_id,
            revision: &settings.identity.revision,
            schema_version: i32::from(PREVIEW_SCHEMA_VERSION),
            proposal_json: &proposal_json,
            local_authorization_json: authorization_json.as_deref(),
            proposal_layers_json: &layers_json,
        })
        .on_conflict((
            preview_settings::repository_identity,
            preview_settings::provider_repository_id,
            preview_settings::pull_request_id,
            preview_settings::revision,
        ))
        .do_update()
        .set((
            preview_settings::schema_version.eq(excluded(preview_settings::schema_version)),
            preview_settings::proposal_json.eq(excluded(preview_settings::proposal_json)),
            preview_settings::local_authorization_json
                .eq(excluded(preview_settings::local_authorization_json)),
            preview_settings::proposal_layers_json
                .eq(excluded(preview_settings::proposal_layers_json)),
        ))
        .execute(connection)
        .map_err(|error| sql_error(SETTINGS_OPERATION, SETTINGS_TABLE, error))?;
    if changed != EXPECTED_ROWS {
        return Err(corrupt(SETTINGS_TABLE));
    }
    Ok(())
}

impl SqlStore {
    pub fn put_preview_layers(
        &self,
        identity: PreviewIdentity,
        layers: Vec<PreviewProposalLayer>,
        proposal: PreviewProposal,
        expected_prior_digest: Option<String>,
    ) -> Result<()> {
        identity.validate().map_err(|_| invalid_input())?;
        proposal.validate().map_err(|_| invalid_input())?;
        if expected_prior_digest.as_ref().is_some_and(|digest| {
            digest.len() != PREVIEW_SHA256_HEX_BYTES
                || !digest
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        }) {
            return Err(invalid_input());
        }
        resolve_preview_proposal(&layers, &ResolutionContext::default())
            .map_err(|_| invalid_input())?;
        if !layers.iter().any(|layer| layer.proposal == proposal) {
            return Err(invalid_input());
        }
        self.write_blocking(
            payload_bytes_of(&(&expected_prior_digest, &identity, &layers, &proposal))?,
            move |connection| {
                write_transaction(connection, SETTINGS_OPERATION, SETTINGS_TABLE, |connection| {
                    let current = load_settings(connection, &identity)?;
                    if current.as_ref().map(|settings| settings.proposal_sha256.as_str())
                        != expected_prior_digest.as_deref()
                    {
                        return Err(Error::PreviewDraftStale);
                    }
                    let local_authorization = match current {
                        Some(current) => {
                            if current.proposal.digest().map_err(|_| invalid_input())?
                                == proposal.digest().map_err(|_| invalid_input())?
                            {
                                current.local_authorization
                            } else {
                                None
                            }
                        }
                        None => None,
                    };
                    write_settings(
                        connection,
                        &PreviewSettings {
                            identity,
                            proposal_sha256: proposal.digest().map_err(|_| invalid_input())?,
                            proposal,
                            local_authorization,
                        },
                        &layers,
                    )
                })
            },
        )
    }

    pub fn set_preview_authorization(
        &self,
        identity: PreviewIdentity,
        authorization: PreviewLocalAuthorization,
    ) -> Result<()> {
        valid_identity(&identity)?;
        self.write_blocking(payload_bytes_of(&(&authorization, &identity))?, move |connection| {
            write_transaction(connection, SETTINGS_OPERATION, SETTINGS_TABLE, |connection| {
                let settings = load_settings(connection, &identity)?.ok_or_else(invalid_input)?;
                authorization.validate(&settings.proposal).map_err(|_| invalid_input())?;
                let current_proposal = encode(&settings.proposal)?;
                let changed = diesel::update(
                    scoped!(preview_settings, identity)
                        .filter(preview_settings::proposal_json.eq(current_proposal)),
                )
                .set(preview_settings::local_authorization_json.eq(Some(encode(&authorization)?)))
                .execute(connection)
                .map_err(|error| sql_error(SETTINGS_OPERATION, SETTINGS_TABLE, error))?;
                if changed != EXPECTED_ROWS {
                    return Err(invalid_input());
                }
                Ok(())
            })
        })
    }

    pub fn revoke_preview_authorization(&self, identity: PreviewIdentity) -> Result<()> {
        valid_identity(&identity)?;
        self.write_blocking(payload_bytes_of(&identity)?, move |connection| {
            write_transaction(connection, SETTINGS_OPERATION, SETTINGS_TABLE, |connection| {
                let settings = load_settings(connection, &identity)?.ok_or_else(invalid_input)?;
                let changed = diesel::update(
                    scoped!(preview_settings, identity)
                        .filter(preview_settings::proposal_json.eq(encode(&settings.proposal)?)),
                )
                .set(preview_settings::local_authorization_json.eq(None::<String>))
                .execute(connection)
                .map_err(|error| sql_error(SETTINGS_OPERATION, SETTINGS_TABLE, error))?;
                if changed != EXPECTED_ROWS {
                    return Err(invalid_input());
                }
                Ok(())
            })
        })
    }

    pub fn approve_preview_proposal(
        &self,
        identity: PreviewIdentity,
        expected_proposal_digest: String,
    ) -> Result<()> {
        valid_identity(&identity)?;
        if expected_proposal_digest.len() != PREVIEW_SHA256_HEX_BYTES
            || !expected_proposal_digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err(invalid_input());
        }
        self.write_blocking(
            payload_bytes_of(&(&expected_proposal_digest, &identity))?,
            move |connection| {
                write_transaction(connection, SETTINGS_OPERATION, SETTINGS_TABLE, |connection| {
                    let settings =
                        load_settings(connection, &identity)?.ok_or(Error::PreviewProposalStale)?;
                    if settings.proposal_sha256 != expected_proposal_digest {
                        return Err(Error::PreviewProposalStale);
                    }
                    let authorization = PreviewLocalAuthorization {
                        proposal_sha256: expected_proposal_digest,
                        secret_refs: Vec::new(),
                        allowed_requirements: Vec::new(),
                    };
                    let changed = diesel::update(scoped!(preview_settings, identity))
                        .set(
                            preview_settings::local_authorization_json
                                .eq(Some(encode(&authorization)?)),
                        )
                        .execute(connection)
                        .map_err(|error| sql_error(SETTINGS_OPERATION, SETTINGS_TABLE, error))?;
                    if changed != EXPECTED_ROWS {
                        return Err(corrupt(SETTINGS_TABLE));
                    }
                    Ok(())
                })
            },
        )
    }

    pub fn get_preview_settings(
        &self,
        identity: PreviewIdentity,
    ) -> Result<Option<PreviewSettings>> {
        self.read_blocking(move |connection| load_settings(connection, &identity))
    }

    pub fn get_preview_layers(
        &self,
        identity: PreviewIdentity,
    ) -> Result<Option<Vec<PreviewProposalLayer>>> {
        self.read_blocking(move |connection| {
            valid_identity(&identity)?;
            let row: Option<SettingsRow> = scoped!(preview_settings, identity)
                .select(SettingsRow::as_select())
                .first(connection)
                .optional()
                .map_err(|error| sql_error(SETTINGS_OPERATION, SETTINGS_TABLE, error))?;
            row.map(|row| decode_layers(&row.proposal_layers_json)).transpose()
        })
    }

    pub fn get_preview_session(&self, identity: PreviewIdentity) -> Result<Option<PreviewSession>> {
        self.read_blocking(move |connection| load_session(connection, &identity))
    }

    pub fn get_durable_preview_session(
        &self,
        identity: PreviewIdentity,
    ) -> Result<Option<DurablePreviewSession>> {
        self.read_blocking(move |connection| load_durable_session(connection, &identity))
    }

    pub fn request_preview_stop(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        owner_process_identity: String,
    ) -> Result<bool> {
        valid_identity(&identity)?;
        self.write_blocking(
            payload_bytes_of(&(&generation, &identity, &owner_process_identity))?,
            move |connection| {
                let changed = diesel::update(
                    scoped!(preview_sessions, identity)
                        .filter(
                            preview_sessions::generation
                                .eq(i64::try_from(generation).map_err(|_| invalid_input())?),
                        )
                        .filter(preview_sessions::owner_process_identity.eq(owner_process_identity))
                        .filter(preview_sessions::phase.ne(enum_text(&PreviewPhase::Stopped)?))
                        .filter(
                            preview_sessions::phase
                                .ne(enum_text(&PreviewPhase::Failed)?)
                                .or(preview_sessions::cleanup_error.eq(BOOLEAN_TRUE)),
                        ),
                )
                .set(preview_sessions::stop_requested.eq(BOOLEAN_TRUE))
                .execute(connection)
                .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
                Ok(changed == EXPECTED_ROWS)
            },
        )
    }

    pub fn set_preview_session_repository_path(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        repository_path: String,
    ) -> Result<()> {
        if !std::path::Path::new(&repository_path).is_absolute() {
            return Err(invalid_input());
        }
        self.write_blocking(
            payload_bytes_of(&(&generation, &identity, &repository_path))?,
            move |connection| {
                let changed = diesel::update(
                    scoped!(preview_sessions, identity).filter(
                        preview_sessions::generation
                            .eq(i64::try_from(generation).map_err(|_| invalid_input())?),
                    ),
                )
                .set(preview_sessions::repository_path.eq(Some(repository_path)))
                .execute(connection)
                .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
                if changed != EXPECTED_ROWS {
                    return Err(invalid_input());
                }
                Ok(())
            },
        )
    }

    pub fn get_durable_preview_session_by_id(
        &self,
        session_id: String,
    ) -> Result<Option<DurablePreviewSession>> {
        self.read_blocking(move |connection| {
            let rows: Vec<SessionIdentityRow> = preview_sessions::table
                .filter(preview_sessions::session_id.eq(session_id))
                .limit(i64::try_from(MAX_SESSION_ID_MATCHES).map_err(|_| invalid_input())?)
                .select(SessionIdentityRow::as_select())
                .load(connection)
                .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
            if rows.len() > EXPECTED_ROWS {
                return Err(corrupt(SESSIONS_TABLE));
            }
            rows.into_iter()
                .next()
                .map(|row| {
                    load_durable_session(
                        connection,
                        &PreviewIdentity {
                            repository_identity: row.repository_identity,
                            provider_repository_id: row.provider_repository_id,
                            pull_request_id: row.pull_request_id,
                            revision: row.revision,
                        },
                    )?
                    .ok_or_else(|| corrupt(SESSIONS_TABLE))
                })
                .transpose()
        })
    }

    pub fn list_preview_sessions_for_recovery(&self) -> Result<Vec<DurablePreviewSession>> {
        self.read_blocking(|connection| {
            let rows: Vec<SessionIdentityRow> = preview_sessions::table
                .filter(
                    preview_sessions::phase
                        .ne(enum_text(&PreviewPhase::Stopped)?)
                        .or(preview_sessions::cleanup_error.eq(BOOLEAN_TRUE))
                        .or(preview_sessions::worktree_name.is_not_null())
                        .or(preview_sessions::snapshot_path.is_not_null())
                        .or(exists(vm_for_session!())),
                )
                .select(SessionIdentityRow::as_select())
                .load(connection)
                .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
            rows.into_iter()
                .map(|row| {
                    load_durable_session(
                        connection,
                        &PreviewIdentity {
                            repository_identity: row.repository_identity,
                            provider_repository_id: row.provider_repository_id,
                            pull_request_id: row.pull_request_id,
                            revision: row.revision,
                        },
                    )?
                    .ok_or_else(|| corrupt(SESSIONS_TABLE))
                })
                .collect()
        })
    }

    pub fn write_preview_mapping(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        source_prefix: String,
        adapter: PreviewAdapterSnapshot,
        changed_paths: Option<Vec<String>>,
    ) -> Result<bool> {
        valid_identity(&identity)?;
        let generation = i64::try_from(generation).map_err(|_| invalid_input())?;
        let adapter_json = encode(&adapter)?;
        let changed_paths_json = encode(&changed_paths)?;
        self.write_blocking(
            payload_bytes_of(&(&identity, &source_prefix, &adapter_json, &changed_paths_json))?,
            move |connection| {
                write_transaction(connection, SESSION_OPERATION, MAPPING_TABLE, |connection| {
                    let Some(session) = load_session(connection, &identity)? else {
                        return Ok(false);
                    };
                    if i64::try_from(session.generation).map_err(|_| corrupt(SESSIONS_TABLE))?
                        != generation
                        || !matches!(session.phase, PreviewPhase::Running | PreviewPhase::Ready)
                    {
                        return Ok(false);
                    }
                    diesel::insert_into(preview_mapping::table)
                        .values(NewMapping {
                            repository_identity: &identity.repository_identity,
                            provider_repository_id: &identity.provider_repository_id,
                            pull_request_id: &identity.pull_request_id,
                            revision: &identity.revision,
                            generation,
                            source_prefix: &source_prefix,
                            adapter_json: &adapter_json,
                            changed_paths_json: &changed_paths_json,
                        })
                        .on_conflict((
                            preview_mapping::repository_identity,
                            preview_mapping::provider_repository_id,
                            preview_mapping::pull_request_id,
                            preview_mapping::revision,
                        ))
                        .do_update()
                        .set((
                            preview_mapping::generation.eq(excluded(preview_mapping::generation)),
                            preview_mapping::source_prefix
                                .eq(excluded(preview_mapping::source_prefix)),
                            preview_mapping::adapter_json
                                .eq(excluded(preview_mapping::adapter_json)),
                            preview_mapping::changed_paths_json
                                .eq(excluded(preview_mapping::changed_paths_json)),
                        ))
                        .execute(connection)
                        .map_err(|error| sql_error(SESSION_OPERATION, MAPPING_TABLE, error))?;
                    Ok(true)
                })
            },
        )
    }

    pub fn clear_preview_mapping(&self, identity: PreviewIdentity, generation: u64) -> Result<()> {
        valid_identity(&identity)?;
        let generation = i64::try_from(generation).map_err(|_| invalid_input())?;
        self.write_blocking(payload_bytes_of(&(&generation, &identity))?, move |connection| {
            diesel::delete(
                scoped!(preview_mapping, identity)
                    .filter(preview_mapping::generation.eq(generation)),
            )
            .execute(connection)
            .map_err(|error| sql_error(SESSION_OPERATION, MAPPING_TABLE, error))?;
            Ok(())
        })
    }

    pub fn read_preview_mapping(
        &self,
        repository_identity: String,
    ) -> Result<Vec<StoredPreviewMapping>> {
        self.read_blocking(move |connection| {
            let rows: Vec<MappingRow> = preview_sessions::table
                .left_join(
                    preview_mapping::table.on(preview_mapping::repository_identity
                        .eq(preview_sessions::repository_identity)
                        .and(
                            preview_mapping::provider_repository_id
                                .eq(preview_sessions::provider_repository_id),
                        )
                        .and(preview_mapping::pull_request_id.eq(preview_sessions::pull_request_id))
                        .and(preview_mapping::revision.eq(preview_sessions::revision))),
                )
                .filter(preview_sessions::repository_identity.eq(repository_identity))
                .order((
                    case_when::<_, _, diesel::sql_types::Integer>(
                        preview_sessions::phase.eq_any([RUNNING_PHASE, READY_PHASE]),
                        BOOLEAN_FALSE,
                    )
                    .otherwise(BOOLEAN_TRUE),
                    preview_sessions::pull_request_id,
                    preview_sessions::revision,
                ))
                .limit(MAPPING_QUERY_LIMIT)
                .select((
                    preview_sessions::repository_identity,
                    preview_sessions::provider_repository_id,
                    preview_sessions::pull_request_id,
                    preview_sessions::revision,
                    preview_sessions::generation,
                    preview_sessions::phase,
                    preview_sessions::worktree_path,
                    preview_mapping::source_prefix.nullable(),
                    preview_mapping::adapter_json.nullable(),
                    preview_mapping::changed_paths_json.nullable(),
                    preview_mapping::generation.nullable(),
                ))
                .load(connection)
                .map_err(|error| sql_error(SESSION_OPERATION, MAPPING_TABLE, error))?;
            if rows
                .iter()
                .filter(|row| row.phase == RUNNING_PHASE || row.phase == READY_PHASE)
                .count()
                > MAX_MAPPING_SESSIONS as usize
            {
                return Err(corrupt(MAPPING_TABLE));
            }
            rows.into_iter()
                .map(|row| {
                    if row.generation <= 0 {
                        return Err(corrupt(MAPPING_TABLE));
                    }
                    let current = row.mapping_generation == Some(row.generation);
                    let (adapter, changed_paths) = if current {
                        (
                            row.adapter_json
                                .as_deref()
                                .map(|json| decode(json, MAPPING_TABLE))
                                .transpose()?,
                            row.changed_paths_json
                                .as_deref()
                                .map(|json| decode::<Option<Vec<String>>>(json, MAPPING_TABLE))
                                .transpose()?
                                .flatten(),
                        )
                    } else {
                        (None, None)
                    };
                    Ok(StoredPreviewMapping {
                        identity: PreviewIdentity {
                            repository_identity: row.repository_identity,
                            provider_repository_id: row.provider_repository_id,
                            pull_request_id: row.pull_request_id,
                            revision: row.revision,
                        },
                        generation: u64::try_from(row.generation)
                            .map_err(|_| corrupt(MAPPING_TABLE))?,
                        phase: parse_enum(row.phase)?,
                        worktree_path: row.worktree_path,
                        source_prefix: current.then_some(row.source_prefix).flatten(),
                        adapter,
                        changed_paths,
                    })
                })
                .collect()
        })
    }

    #[cfg(feature = "test-support")]
    pub fn begin_preview_session(&self, identity: PreviewIdentity) -> Result<PreviewSession> {
        valid_identity(&identity)?;
        self.write_blocking(payload_bytes_of(&identity)?, move |connection| {
            write_transaction(connection, SESSION_OPERATION, SESSIONS_TABLE, |connection| {
                begin_on_connection(connection, identity, None)
            })
        })
    }

    pub fn begin_preview_session_for_pull_request(
        &self,
        identity: PreviewIdentity,
    ) -> Result<Option<PreviewSession>> {
        self.begin_preview_session_for_pull_request_with_owner(identity, None)
    }

    pub fn begin_preview_session_for_pull_request_with_owner(
        &self,
        identity: PreviewIdentity,
        owner_process_identity: Option<String>,
    ) -> Result<Option<PreviewSession>> {
        valid_identity(&identity)?;
        self.write_blocking(
            payload_bytes_of(&(&identity, &owner_process_identity))?,
            move |connection| {
                write_transaction(connection, SESSION_OPERATION, SESSIONS_TABLE, |connection| {
                    let revisions: Option<PreviewRevisionsRow> = pull_request::table
                        .filter(pull_request::id.eq(&identity.pull_request_id))
                        .filter(
                            pull_request::provider_repository_id
                                .eq(&identity.provider_repository_id),
                        )
                        .select(PreviewRevisionsRow::as_select())
                        .first(connection)
                        .optional()
                        .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
                    if !revisions.is_some_and(|revisions| {
                        shared_types::preview::preview_revision_is_current(
                            &identity.revision,
                            &revisions.head_oid,
                            revisions.base_oid.as_deref(),
                        )
                    }) {
                        return Ok(None);
                    }
                    begin_on_connection(connection, identity, owner_process_identity).map(Some)
                })
            },
        )
    }

    pub fn begin_preview_session_with_capacity(
        &self,
        identity: PreviewIdentity,
        owner_process_identity: String,
        capacity: usize,
    ) -> Result<PreviewStartOutcome> {
        valid_identity(&identity)?;
        self.write_blocking(
            payload_bytes_of(&(&capacity, &identity, &owner_process_identity))?,
            move |connection| {
                write_transaction(connection, SESSION_OPERATION, SESSIONS_TABLE, |connection| {
                    let revisions: Option<PreviewRevisionsRow> = pull_request::table
                        .filter(pull_request::id.eq(&identity.pull_request_id))
                        .filter(
                            pull_request::provider_repository_id
                                .eq(&identity.provider_repository_id),
                        )
                        .select(PreviewRevisionsRow::as_select())
                        .first(connection)
                        .optional()
                        .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
                    if !revisions.is_some_and(|revisions| {
                        shared_types::preview::preview_revision_is_current(
                            &identity.revision,
                            &revisions.head_oid,
                            revisions.base_oid.as_deref(),
                        )
                    }) {
                        return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Revision));
                    }
                    let count: i64 = preview_sessions::table
                        .filter(
                            preview_sessions::phase
                                .ne_all([
                                    enum_text(&PreviewPhase::Failed)?,
                                    enum_text(&PreviewPhase::Stopped)?,
                                ])
                                .or(exists(vm_for_session!())),
                        )
                        .select(count_star())
                        .get_result(connection)
                        .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
                    let occupied = usize::try_from(count).map_err(|_| corrupt(SESSIONS_TABLE))?;
                    if occupied >= capacity {
                        return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Capacity));
                    }
                    begin_on_connection(connection, identity, Some(owner_process_identity))
                        .map(PreviewStartOutcome::Session)
                })
            },
        )
    }

    pub fn advance_preview_session(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        phase: PreviewPhase,
        failure: Option<PreviewFailure>,
        stop_reason: Option<PreviewStopReason>,
        cleanup_error: bool,
    ) -> Result<PreviewSession> {
        self.write_blocking(
            payload_bytes_of(&(
                &cleanup_error,
                &failure,
                &generation,
                &identity,
                &phase,
                &stop_reason,
            ))?,
            move |connection| {
                write_transaction(connection, SESSION_OPERATION, SESSIONS_TABLE, |connection| {
                    let mut session = load_session(connection, &identity)?
                        .ok_or_else(|| Error::Validation { reason: SESSION_MISSING.to_owned() })?;
                    if session.generation != generation {
                        return Err(invalid_input());
                    }
                    session.transition(phase).map_err(|_| invalid_input())?;
                    if phase == PreviewPhase::Failed {
                        session.failure = Some(failure.ok_or_else(invalid_input)?);
                    } else if failure.is_some() {
                        return Err(invalid_input());
                    } else {
                        session.failure = None;
                    }
                    session.stop_reason = stop_reason;
                    session.cleanup_error = cleanup_error;
                    write_session(connection, &session)?;
                    if phase == PreviewPhase::Stopping {
                        diesel::update(
                            scoped!(preview_sessions, identity).filter(
                                preview_sessions::generation
                                    .eq(i64::try_from(generation).map_err(|_| invalid_input())?),
                            ),
                        )
                        .set(preview_sessions::stop_requested.eq(BOOLEAN_FALSE))
                        .execute(connection)
                        .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
                    }
                    Ok(session)
                })
            },
        )
    }

    pub fn set_preview_endpoint(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        endpoint: String,
    ) -> Result<()> {
        valid_identity(&identity)?;
        if !valid_endpoint(&endpoint) {
            return Err(invalid_input());
        }
        self.write_blocking(
            payload_bytes_of(&(&endpoint, &generation, &identity))?,
            move |connection| {
                let changed = diesel::update(
                    scoped!(preview_sessions, identity)
                        .filter(
                            preview_sessions::generation
                                .eq(i64::try_from(generation).map_err(|_| invalid_input())?),
                        )
                        .filter(preview_sessions::phase.eq_any([
                            enum_text(&PreviewPhase::Running)?,
                            enum_text(&PreviewPhase::Ready)?,
                        ])),
                )
                .set(preview_sessions::endpoint.eq(Some(endpoint)))
                .execute(connection)
                .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
                if changed != EXPECTED_ROWS {
                    return Err(invalid_input());
                }
                Ok(())
            },
        )
    }

    pub fn set_preview_connection(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        next: PreviewConnection,
    ) -> Result<PreviewSession> {
        self.write_blocking(
            payload_bytes_of(&(&generation, &identity, &next))?,
            move |connection| {
                write_transaction(connection, SESSION_OPERATION, SESSIONS_TABLE, |connection| {
                    let mut session = load_session(connection, &identity)?
                        .ok_or_else(|| Error::Validation { reason: SESSION_MISSING.to_owned() })?;
                    if session.generation != generation {
                        return Err(invalid_input());
                    }
                    session.reconnect(next).map_err(|_| invalid_input())?;
                    write_session(connection, &session)?;
                    Ok(session)
                })
            },
        )
    }

    pub fn record_preview_workspace(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        common_path: String,
        name: String,
        path: String,
    ) -> Result<()> {
        valid_identity(&identity)?;
        self.write_blocking(
            payload_bytes_of(&(&common_path, &generation, &identity, &name, &path))?,
            move |connection| {
                let changed = diesel::update(
                    scoped!(preview_sessions, identity)
                        .filter(
                            preview_sessions::generation
                                .eq(i64::try_from(generation).map_err(|_| invalid_input())?),
                        )
                        .filter(preview_sessions::phase.eq_any([
                            enum_text(&PreviewPhase::Preparing)?,
                            enum_text(&PreviewPhase::Stopping)?,
                        ])),
                )
                .set((
                    preview_sessions::worktree_common_path.eq(Some(common_path)),
                    preview_sessions::worktree_name.eq(Some(name)),
                    preview_sessions::worktree_path.eq(Some(path)),
                ))
                .execute(connection)
                .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
                if changed != EXPECTED_ROWS {
                    return Err(invalid_input());
                }
                Ok(())
            },
        )
    }

    pub fn record_preview_snapshot(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        path: String,
    ) -> Result<()> {
        valid_identity(&identity)?;
        self.write_blocking(
            payload_bytes_of(&(&generation, &identity, &path))?,
            move |connection| {
                let changed = diesel::update(
                    scoped!(preview_sessions, identity)
                        .filter(
                            preview_sessions::generation
                                .eq(i64::try_from(generation).map_err(|_| invalid_input())?),
                        )
                        .filter(preview_sessions::phase.eq_any([
                            enum_text(&PreviewPhase::Preparing)?,
                            enum_text(&PreviewPhase::Stopping)?,
                        ])),
                )
                .set(preview_sessions::snapshot_path.eq(Some(path)))
                .execute(connection)
                .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
                if changed != EXPECTED_ROWS {
                    return Err(invalid_input());
                }
                Ok(())
            },
        )
    }

    pub fn record_preview_vm(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        session_id: String,
        share_path: String,
        scratch_path: String,
    ) -> Result<()> {
        valid_identity(&identity)?;
        self.write_blocking(
            payload_bytes_of(&(&identity, &scratch_path, &session_id, &share_path))?,
            move |connection| {
                write_transaction(connection, SESSION_OPERATION, VM_OWNERSHIP_TABLE, |connection| {
                    let generation = i64::try_from(generation).map_err(|_| invalid_input())?;
                    let owner: Option<Option<String>> = scoped!(preview_sessions, identity)
                        .filter(preview_sessions::generation.eq(generation))
                        .filter(preview_sessions::phase.eq(enum_text(&PreviewPhase::Starting)?))
                        .select(preview_sessions::owner_process_identity)
                        .first(connection)
                        .optional()
                        .map_err(|error| sql_error(SESSION_OPERATION, VM_OWNERSHIP_TABLE, error))?;
                    let Some(owner) = owner else {
                        return Err(invalid_input());
                    };
                    let changed = diesel::insert_into(preview_vm_ownership::table)
                        .values(NewVm {
                            repository_identity: &identity.repository_identity,
                            provider_repository_id: &identity.provider_repository_id,
                            pull_request_id: &identity.pull_request_id,
                            revision: &identity.revision,
                            generation,
                            session_id: &session_id,
                            share_path: &share_path,
                            scratch_path: &scratch_path,
                            owner_process_identity: owner.as_deref(),
                        })
                        .execute(connection)
                        .map_err(|error| sql_error(SESSION_OPERATION, VM_OWNERSHIP_TABLE, error))?;
                    if changed != EXPECTED_ROWS {
                        return Err(invalid_input());
                    }
                    let changed = diesel::update(
                        scoped!(preview_sessions, identity)
                            .filter(preview_sessions::generation.eq(generation))
                            .filter(
                                preview_sessions::phase.eq(enum_text(&PreviewPhase::Starting)?),
                            ),
                    )
                    .set(preview_sessions::session_id.eq(Some(session_id)))
                    .execute(connection)
                    .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
                    if changed != EXPECTED_ROWS {
                        return Err(invalid_input());
                    }
                    Ok(())
                })
            },
        )
    }

    pub fn record_preview_vm_liveness(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        session_id: String,
        liveness: GuestLiveness,
    ) -> Result<()> {
        valid_identity(&identity)?;
        let liveness_json = serde_json::to_string(&liveness).map_err(|_| invalid_input())?;
        self.write_blocking(
            payload_bytes_of(&(&generation, &identity, &liveness_json, &session_id))?,
            move |connection| {
                let changed = diesel::update(
                    scoped!(preview_vm_ownership, identity)
                        .filter(
                            preview_vm_ownership::generation
                                .eq(i64::try_from(generation).map_err(|_| invalid_input())?),
                        )
                        .filter(preview_vm_ownership::session_id.eq(&session_id)),
                )
                .set(preview_vm_ownership::guest_liveness_json.eq(liveness_json))
                .execute(connection)
                .map_err(|error| sql_error(SESSION_OPERATION, VM_OWNERSHIP_TABLE, error))?;
                if changed != EXPECTED_ROWS {
                    return Err(invalid_input());
                }
                Ok(())
            },
        )
    }

    pub fn confirm_preview_vm_stopped(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        at: u64,
    ) -> Result<()> {
        valid_identity(&identity)?;
        let liveness_json = serde_json::to_string(&GuestLiveness::ConfirmedStopped(at))
            .map_err(|_| invalid_input())?;
        self.write_blocking(
            payload_bytes_of(&(&generation, &identity, &liveness_json))?,
            move |connection| {
                diesel::update(
                    scoped!(preview_vm_ownership, identity).filter(
                        preview_vm_ownership::generation
                            .eq(i64::try_from(generation).map_err(|_| invalid_input())?),
                    ),
                )
                .set(preview_vm_ownership::guest_liveness_json.eq(liveness_json))
                .execute(connection)
                .map_err(|error| sql_error(SESSION_OPERATION, VM_OWNERSHIP_TABLE, error))?;
                Ok(())
            },
        )
    }

    pub fn list_preview_recovery_vms(&self) -> Result<Vec<PreviewRecoveryVm>> {
        self.read_blocking(|connection| {
            let rows: Vec<VmRecoveryRow> = preview_vm_ownership::table
                .select(VmRecoveryRow::as_select())
                .load(connection)
                .map_err(|error| sql_error(SESSION_OPERATION, VM_OWNERSHIP_TABLE, error))?;
            rows.into_iter()
                .map(|row| {
                    let identity = PreviewIdentity {
                        repository_identity: row.repository_identity,
                        provider_repository_id: row.provider_repository_id,
                        pull_request_id: row.pull_request_id,
                        revision: row.revision,
                    };
                    valid_identity(&identity)?;
                    Ok(PreviewRecoveryVm {
                        identity,
                        generation: u64::try_from(row.generation)
                            .map_err(|_| corrupt(VM_OWNERSHIP_TABLE))?,
                        session_id: row.session_id,
                        share_path: row.share_path,
                        scratch_path: row.scratch_path,
                        liveness: serde_json::from_str(&row.guest_liveness_json)
                            .map_err(|_| corrupt(VM_OWNERSHIP_TABLE))?,
                        owner_process_identity: row.owner_process_identity,
                    })
                })
                .collect()
        })
    }

    pub fn clear_preview_vm(&self, identity: PreviewIdentity, generation: u64) -> Result<()> {
        valid_identity(&identity)?;
        self.write_blocking(payload_bytes_of(&(&generation, &identity))?, move |connection| {
            diesel::delete(
                scoped!(preview_vm_ownership, identity).filter(
                    preview_vm_ownership::generation
                        .eq(i64::try_from(generation).map_err(|_| invalid_input())?),
                ),
            )
            .execute(connection)
            .map_err(|error| sql_error(SESSION_OPERATION, VM_OWNERSHIP_TABLE, error))?;
            Ok(())
        })
    }

    pub fn claim_preview_session_owner(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        previous_owner: Option<String>,
        next_owner: String,
    ) -> Result<bool> {
        valid_identity(&identity)?;
        self.write_blocking(
            payload_bytes_of(&(&identity, &next_owner, &previous_owner))?,
            move |connection| {
                write_transaction(connection, SESSION_OPERATION, SESSIONS_TABLE, |connection| {
                    let generation = i64::try_from(generation).map_err(|_| invalid_input())?;
                    let changed = diesel::update(
                        scoped!(preview_sessions, identity)
                            .filter(preview_sessions::generation.eq(generation))
                            .filter(
                                preview_sessions::owner_process_identity
                                    .eq(previous_owner.as_deref())
                                    .or(preview_sessions::owner_process_identity
                                        .is_null()
                                        .and(previous_owner.is_none().into_sql::<Bool>())),
                            ),
                    )
                    .set(preview_sessions::owner_process_identity.eq(Some(&next_owner)))
                    .execute(connection)
                    .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
                    if changed != EXPECTED_ROWS {
                        return Ok(false);
                    }
                    let vm_changed = diesel::update(
                        scoped!(preview_vm_ownership, identity)
                            .filter(preview_vm_ownership::generation.eq(generation))
                            .filter(
                                preview_vm_ownership::owner_process_identity
                                    .eq(previous_owner.as_deref())
                                    .or(preview_vm_ownership::owner_process_identity
                                        .is_null()
                                        .and(previous_owner.is_none().into_sql::<Bool>())),
                            ),
                    )
                    .set(preview_vm_ownership::owner_process_identity.eq(Some(&next_owner)))
                    .execute(connection)
                    .map_err(|error| sql_error(SESSION_OPERATION, VM_OWNERSHIP_TABLE, error))?;
                    if vm_changed == 0 {
                        let vm: Option<Option<String>> = scoped!(preview_vm_ownership, identity)
                            .filter(preview_vm_ownership::generation.eq(generation))
                            .select(preview_vm_ownership::owner_process_identity)
                            .first(connection)
                            .optional()
                            .map_err(|error| {
                                sql_error(SESSION_OPERATION, VM_OWNERSHIP_TABLE, error)
                            })?;
                        if vm.is_some() {
                            return Err(invalid_input());
                        }
                    }
                    Ok(true)
                })
            },
        )
    }

    pub fn put_preview_logs(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        logs: Vec<u8>,
        dropped_log_bytes: u64,
    ) -> Result<()> {
        valid_identity(&identity)?;
        if logs.len() > PREVIEW_LOG_CAPACITY_BYTES {
            return Err(invalid_input());
        }
        let next_total = dropped_log_bytes
            .checked_add(u64::try_from(logs.len()).map_err(|_| invalid_input())?)
            .ok_or_else(invalid_input)?;
        let next_total = i64::try_from(next_total).map_err(|_| invalid_input())?;
        self.write_blocking(
            payload_bytes_of(&(&dropped_log_bytes, &generation, &identity, &logs, &next_total))?,
            move |connection| {
                let dropped = i64::try_from(dropped_log_bytes).map_err(|_| invalid_input())?;
                let prior_total =
                    preview_sessions::dropped_log_bytes + length(preview_sessions::logs);
                let changed = diesel::update(
                    scoped!(preview_sessions, identity)
                        .filter(
                            preview_sessions::generation
                                .eq(i64::try_from(generation).map_err(|_| invalid_input())?),
                        )
                        .filter(
                            prior_total.lt(next_total).or(prior_total
                                .eq(next_total)
                                .and(preview_sessions::dropped_log_bytes.le(dropped))),
                        ),
                )
                .set((
                    preview_sessions::logs.eq(logs),
                    preview_sessions::dropped_log_bytes.eq(dropped),
                ))
                .execute(connection)
                .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
                if changed != EXPECTED_ROWS {
                    let current = load_session(connection, &identity)?;
                    if !current.is_some_and(|session| session.generation == generation) {
                        return Err(invalid_input());
                    }
                }
                Ok(())
            },
        )
    }

    pub fn finish_preview_session_recovery(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        owner_process_identity: String,
    ) -> Result<bool> {
        valid_identity(&identity)?;
        self.write_blocking(
            payload_bytes_of(&(&generation, &identity, &owner_process_identity))?,
            move |connection| {
                let failed = enum_text(&PreviewPhase::Failed)?;
                let changed = diesel::update(
                    scoped!(preview_sessions, identity)
                        .filter(
                            preview_sessions::generation
                                .eq(i64::try_from(generation).map_err(|_| invalid_input())?),
                        )
                        .filter(preview_sessions::owner_process_identity.eq(owner_process_identity))
                        .filter(preview_sessions::worktree_name.is_null())
                        .filter(preview_sessions::snapshot_path.is_null())
                        .filter(diesel::dsl::not(exists(vm_for_session!().filter(
                            preview_vm_ownership::generation.eq(preview_sessions::generation),
                        )))),
                )
                .set((
                    preview_sessions::phase.eq(case_when(
                        preview_sessions::phase.eq(&failed),
                        preview_sessions::phase,
                    )
                    .otherwise(enum_text(&PreviewPhase::Stopped)?)),
                    preview_sessions::connection.eq(enum_text(&PreviewConnection::Disconnected)?),
                    preview_sessions::stop_reason.eq(case_when(
                        preview_sessions::phase.eq(&failed),
                        preview_sessions::stop_reason,
                    )
                    .otherwise(Some(enum_text(&PreviewStopReason::Restarted)?))),
                    preview_sessions::cleanup_error.eq(BOOLEAN_FALSE),
                    preview_sessions::owner_process_identity.eq(None::<String>),
                ))
                .execute(connection)
                .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
                Ok(changed == EXPECTED_ROWS)
            },
        )
    }

    pub fn list_preview_recovery_snapshots(&self) -> Result<Vec<PreviewRecoverySnapshot>> {
        self.read_blocking(|connection| {
            let rows: Vec<SnapshotRecoveryRow> = preview_sessions::table
                .filter(preview_sessions::snapshot_path.is_not_null())
                .select((
                    preview_sessions::repository_identity,
                    preview_sessions::provider_repository_id,
                    preview_sessions::pull_request_id,
                    preview_sessions::revision,
                    preview_sessions::generation,
                    preview_sessions::snapshot_path.assume_not_null(),
                ))
                .load(connection)
                .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
            rows.into_iter()
                .map(|row| {
                    let identity = PreviewIdentity {
                        repository_identity: row.repository_identity,
                        provider_repository_id: row.provider_repository_id,
                        pull_request_id: row.pull_request_id,
                        revision: row.revision,
                    };
                    valid_identity(&identity)?;
                    Ok(PreviewRecoverySnapshot {
                        identity,
                        generation: u64::try_from(row.generation)
                            .map_err(|_| corrupt(SESSIONS_TABLE))?,
                        path: row.snapshot_path,
                    })
                })
                .collect()
        })
    }

    pub fn clear_preview_snapshot(&self, identity: PreviewIdentity, generation: u64) -> Result<()> {
        valid_identity(&identity)?;
        self.write_blocking(payload_bytes_of(&(&generation, &identity))?, move |connection| {
            let changed = diesel::update(
                scoped!(preview_sessions, identity).filter(
                    preview_sessions::generation
                        .eq(i64::try_from(generation).map_err(|_| invalid_input())?),
                ),
            )
            .set(preview_sessions::snapshot_path.eq(None::<String>))
            .execute(connection)
            .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
            if changed != EXPECTED_ROWS {
                return Err(invalid_input());
            }
            Ok(())
        })
    }

    pub fn list_preview_recovery_workspaces(&self) -> Result<Vec<PreviewRecoveryWorkspace>> {
        self.read_blocking(|connection| {
            let rows: Vec<RecoveryRow> = preview_sessions::table
                .filter(preview_sessions::worktree_name.is_not_null())
                .select((
                    preview_sessions::repository_identity,
                    preview_sessions::provider_repository_id,
                    preview_sessions::pull_request_id,
                    preview_sessions::revision,
                    preview_sessions::generation,
                    preview_sessions::worktree_common_path.assume_not_null(),
                    preview_sessions::worktree_name.assume_not_null(),
                    preview_sessions::worktree_path.assume_not_null(),
                ))
                .load(connection)
                .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
            rows.into_iter()
                .map(|row| {
                    let identity = PreviewIdentity {
                        repository_identity: row.repository_identity,
                        provider_repository_id: row.provider_repository_id,
                        pull_request_id: row.pull_request_id,
                        revision: row.revision,
                    };
                    valid_identity(&identity)?;
                    Ok(PreviewRecoveryWorkspace {
                        identity,
                        generation: u64::try_from(row.generation)
                            .map_err(|_| corrupt(SESSIONS_TABLE))?,
                        common_path: row.worktree_common_path,
                        name: row.worktree_name,
                        path: row.worktree_path,
                    })
                })
                .collect()
        })
    }

    pub fn clear_preview_workspace(
        &self,
        identity: PreviewIdentity,
        generation: u64,
    ) -> Result<()> {
        valid_identity(&identity)?;
        self.write_blocking(payload_bytes_of(&(&generation, &identity))?, move |connection| {
            let changed = diesel::update(
                scoped!(preview_sessions, identity).filter(
                    preview_sessions::generation
                        .eq(i64::try_from(generation).map_err(|_| invalid_input())?),
                ),
            )
            .set((
                preview_sessions::worktree_common_path.eq(None::<String>),
                preview_sessions::worktree_name.eq(None::<String>),
                preview_sessions::worktree_path.eq(None::<String>),
            ))
            .execute(connection)
            .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
            if changed != EXPECTED_ROWS {
                return Err(invalid_input());
            }
            Ok(())
        })
    }

    pub fn recover_preview_sessions(&self) -> Result<usize> {
        self.write_blocking(payload_bytes_of(&())?, |connection| {
            diesel::update(
                preview_sessions::table
                    .filter(preview_sessions::phase.ne_all([
                        enum_text(&PreviewPhase::Stopped)?,
                        enum_text(&PreviewPhase::Failed)?,
                    ]))
                    .filter(preview_sessions::worktree_name.is_null())
                    .filter(preview_sessions::snapshot_path.is_null())
                    .filter(preview_sessions::owner_process_identity.is_null())
                    .filter(diesel::dsl::not(exists(vm_for_session!().filter(
                        preview_vm_ownership::generation.eq(preview_sessions::generation),
                    )))),
            )
            .set((
                preview_sessions::phase.eq(enum_text(&PreviewPhase::Stopped)?),
                preview_sessions::connection.eq(enum_text(&PreviewConnection::Disconnected)?),
                preview_sessions::stop_reason.eq(Some(enum_text(&PreviewStopReason::Restarted)?)),
                preview_sessions::cleanup_error.eq(BOOLEAN_TRUE),
            ))
            .execute(connection)
            .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))
        })
    }
}

fn begin_on_connection(
    connection: &mut SqliteConnection,
    identity: PreviewIdentity,
    owner_process_identity: Option<String>,
) -> Result<PreviewSession> {
    let settings = load_settings(connection, &identity)?.ok_or_else(invalid_input)?;
    if settings.local_authorization.is_none() {
        return Err(invalid_input());
    }
    let next = match load_durable_session(connection, &identity)? {
        Some(prior) if prior.session.phase == PreviewPhase::Stopped => {
            prior.session.generation.checked_add(1).ok_or_else(invalid_input)?
        }
        Some(prior)
            if prior.session.phase == PreviewPhase::Failed
                && !prior.session.cleanup_error
                && prior
                    .owner_process_identity
                    .as_deref()
                    .is_none_or(|owner| Some(owner) == owner_process_identity.as_deref()) =>
        {
            let residue: Option<i64> = scoped!(preview_sessions, identity)
                .filter(
                    preview_sessions::worktree_name
                        .is_not_null()
                        .or(preview_sessions::snapshot_path.is_not_null())
                        .or(exists(vm_for_session!().filter(
                            preview_vm_ownership::generation.eq(preview_sessions::generation),
                        ))),
                )
                .select(preview_sessions::generation)
                .first(connection)
                .optional()
                .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
            if residue.is_some() {
                return Err(invalid_input());
            }
            prior.session.generation.checked_add(1).ok_or_else(invalid_input)?
        }
        Some(_) => return Err(invalid_input()),
        None => INITIAL_GENERATION,
    };
    let session = PreviewSession {
        identity,
        generation: next,
        phase: PreviewPhase::Preparing,
        connection: PreviewConnection::Disconnected,
        failure: None,
        stop_reason: None,
        cleanup_error: false,
        endpoint: None,
        logs: Vec::new(),
        dropped_log_bytes: 0,
        guest_running: None,
        snapshot_residue: None,
    };
    write_session(connection, &session)?;
    let changed = diesel::update(
        scoped!(preview_sessions, session.identity).filter(
            preview_sessions::generation
                .eq(i64::try_from(session.generation).map_err(|_| invalid_input())?),
        ),
    )
    .set((
        preview_sessions::owner_process_identity.eq(owner_process_identity),
        preview_sessions::session_id.eq(None::<String>),
        preview_sessions::stop_requested.eq(BOOLEAN_FALSE),
    ))
    .execute(connection)
    .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
    if changed != EXPECTED_ROWS {
        return Err(invalid_input());
    }
    Ok(session)
}
