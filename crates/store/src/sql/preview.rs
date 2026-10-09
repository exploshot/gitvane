use diesel::prelude::*;
use diesel::sql_types::{BigInt, Integer, Nullable, Text};
use shared_errors::{Error, Result};
use shared_types::preview::{
    PREVIEW_SCHEMA_VERSION, PreviewAdapterSnapshot, PreviewConnection, PreviewFailure,
    PreviewIdentity, PreviewLocalAuthorization, PreviewPhase, PreviewProposal,
    PreviewProposalLayer, PreviewSession, PreviewSettings, PreviewStopReason,
    resolve_preview_proposal,
};
use shared_types::repository_configuration::{MAX_CONFIGURATION_LAYERS, ResolutionContext};

use crate::sql::error::write_transaction;
use crate::sql::worker::SqlStore;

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
const MAX_PREVIEW_JSON_BYTES: usize = 64 * 1024;
const MAX_PREVIEW_LAYERS_JSON_BYTES: usize =
    MAX_PREVIEW_JSON_BYTES * (MAX_CONFIGURATION_LAYERS + 1);
const INITIAL_GENERATION: u64 = 1;
const BOOLEAN_FALSE: i32 = 0;
const BOOLEAN_TRUE: i32 = 1;
const MAX_MAPPING_SESSIONS: i64 = 64;
const MAPPING_QUERY_LIMIT: i64 = MAX_MAPPING_SESSIONS + 1;
const RUNNING_PHASE: &str = "running";
const READY_PHASE: &str = "ready";

pub struct StoredPreviewMapping {
    pub identity: PreviewIdentity,
    pub generation: u64,
    pub phase: PreviewPhase,
    pub worktree_path: Option<String>,
    pub source_prefix: Option<String>,
    pub adapter: Option<PreviewAdapterSnapshot>,
    pub changed_paths: Option<Vec<String>>,
}

#[derive(QueryableByName)]
struct MappingRow {
    #[diesel(sql_type = Text)]
    repository_identity: String,
    #[diesel(sql_type = Text)]
    provider_repository_id: String,
    #[diesel(sql_type = Text)]
    pull_request_id: String,
    #[diesel(sql_type = Text)]
    revision: String,
    #[diesel(sql_type = BigInt)]
    generation: i64,
    #[diesel(sql_type = Text)]
    phase: String,
    #[diesel(sql_type = Nullable<Text>)]
    worktree_path: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    source_prefix: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    adapter_json: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    changed_paths_json: Option<String>,
    #[diesel(sql_type = Nullable<BigInt>)]
    mapping_generation: Option<i64>,
}

#[derive(QueryableByName)]
struct SettingsRow {
    #[diesel(sql_type = Integer)]
    schema_version: i32,
    #[diesel(sql_type = Text)]
    proposal_json: String,
    #[diesel(sql_type = Nullable<Text>)]
    local_authorization_json: Option<String>,
    #[diesel(sql_type = Text)]
    proposal_layers_json: String,
}

#[derive(QueryableByName)]
struct RecoveryRow {
    #[diesel(sql_type = Text)]
    repository_identity: String,
    #[diesel(sql_type = Text)]
    provider_repository_id: String,
    #[diesel(sql_type = Text)]
    pull_request_id: String,
    #[diesel(sql_type = Text)]
    revision: String,
    #[diesel(sql_type = BigInt)]
    generation: i64,
    #[diesel(sql_type = Text)]
    worktree_common_path: String,
    #[diesel(sql_type = Text)]
    worktree_name: String,
    #[diesel(sql_type = Text)]
    worktree_path: String,
}

#[derive(QueryableByName)]
struct SnapshotRecoveryRow {
    #[diesel(sql_type = Text)]
    repository_identity: String,
    #[diesel(sql_type = Text)]
    provider_repository_id: String,
    #[diesel(sql_type = Text)]
    pull_request_id: String,
    #[diesel(sql_type = Text)]
    revision: String,
    #[diesel(sql_type = BigInt)]
    generation: i64,
    #[diesel(sql_type = Text)]
    snapshot_path: String,
}

#[derive(QueryableByName)]
struct VmRecoveryRow {
    #[diesel(sql_type = Text)]
    repository_identity: String,
    #[diesel(sql_type = Text)]
    provider_repository_id: String,
    #[diesel(sql_type = Text)]
    pull_request_id: String,
    #[diesel(sql_type = Text)]
    revision: String,
    #[diesel(sql_type = BigInt)]
    generation: i64,
    #[diesel(sql_type = Text)]
    session_id: String,
    #[diesel(sql_type = Text)]
    share_path: String,
    #[diesel(sql_type = Text)]
    scratch_path: String,
    #[diesel(sql_type = Nullable<Text>)]
    process_identity: Option<String>,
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
    pub process_identity: Option<String>,
}

#[derive(QueryableByName)]
struct SessionRow {
    #[diesel(sql_type = BigInt)]
    generation: i64,
    #[diesel(sql_type = Text)]
    phase: String,
    #[diesel(sql_type = Text)]
    connection: String,
    #[diesel(sql_type = Nullable<Text>)]
    failure: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    stop_reason: Option<String>,
    #[diesel(sql_type = Integer)]
    cleanup_error: i32,
}

#[derive(QueryableByName)]
struct HeadRow {
    #[diesel(sql_type = Text)]
    head_oid: String,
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

fn sql_error(operation: &'static str, table: &str, error: diesel::result::Error) -> Error {
    Error::Store { operation, table: table.to_owned(), detail: error.to_string() }
}

fn valid_identity(identity: &PreviewIdentity) -> Result<()> {
    identity.validate().map_err(|_| invalid_input())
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
    let row: Option<SettingsRow> = diesel::sql_query(
        "SELECT schema_version, proposal_json, local_authorization_json, proposal_layers_json FROM preview_settings WHERE repository_identity = ? AND provider_repository_id = ? AND pull_request_id = ? AND revision = ?",
    )
    .bind::<Text, _>(&identity.repository_identity)
    .bind::<Text, _>(&identity.provider_repository_id)
    .bind::<Text, _>(&identity.pull_request_id)
    .bind::<Text, _>(&identity.revision)
    .get_result(connection)
    .optional()
    .map_err(|error| sql_error(SETTINGS_OPERATION, SETTINGS_TABLE, error))?;
    row.map(|row| {
        if row.schema_version != i32::from(PREVIEW_SCHEMA_VERSION) {
            return Err(corrupt(SETTINGS_TABLE));
        }
        let settings = PreviewSettings {
            identity: identity.clone(),
            proposal: decode::<PreviewProposal>(&row.proposal_json, SETTINGS_TABLE)?,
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
    valid_identity(identity)?;
    let row: Option<SessionRow> = diesel::sql_query(
        "SELECT generation, phase, connection, failure, stop_reason, cleanup_error FROM preview_sessions WHERE repository_identity = ? AND provider_repository_id = ? AND pull_request_id = ? AND revision = ?",
    )
    .bind::<Text, _>(&identity.repository_identity)
    .bind::<Text, _>(&identity.provider_repository_id)
    .bind::<Text, _>(&identity.pull_request_id)
    .bind::<Text, _>(&identity.revision)
    .get_result(connection)
    .optional()
    .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
    row.map(|row| {
        if row.generation <= 0 || !matches!(row.cleanup_error, BOOLEAN_FALSE | BOOLEAN_TRUE) {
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
            endpoint: None,
            logs: Vec::new(),
            dropped_log_bytes: 0,
            guest_running: None,
            snapshot_residue: None,
        };
        if session.phase == PreviewPhase::Failed && session.failure.is_none()
            || !matches!(session.phase, PreviewPhase::Ready | PreviewPhase::Running)
                && session.connection != PreviewConnection::Disconnected
        {
            return Err(corrupt(SESSIONS_TABLE));
        }
        Ok(session)
    })
    .transpose()
}

fn write_session(connection: &mut SqliteConnection, session: &PreviewSession) -> Result<()> {
    let changed = diesel::sql_query(
        "INSERT INTO preview_sessions (repository_identity, provider_repository_id, pull_request_id, revision, generation, phase, connection, failure, stop_reason, cleanup_error) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(repository_identity, provider_repository_id, pull_request_id, revision) DO UPDATE SET generation = excluded.generation, phase = excluded.phase, connection = excluded.connection, failure = excluded.failure, stop_reason = excluded.stop_reason, cleanup_error = excluded.cleanup_error",
    )
    .bind::<Text, _>(&session.identity.repository_identity)
    .bind::<Text, _>(&session.identity.provider_repository_id)
    .bind::<Text, _>(&session.identity.pull_request_id)
    .bind::<Text, _>(&session.identity.revision)
    .bind::<BigInt, _>(i64::try_from(session.generation).map_err(|_| invalid_input())?)
    .bind::<Text, _>(enum_text(&session.phase)?)
    .bind::<Text, _>(enum_text(&session.connection)?)
    .bind::<Nullable<Text>, _>(session.failure.map(|failure| enum_text(&failure)).transpose()?)
    .bind::<Nullable<Text>, _>(session.stop_reason.map(|reason| enum_text(&reason)).transpose()?)
    .bind::<Integer, _>(if session.cleanup_error { BOOLEAN_TRUE } else { BOOLEAN_FALSE })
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
    let changed = diesel::sql_query(
        "INSERT INTO preview_settings (repository_identity, provider_repository_id, pull_request_id, revision, schema_version, proposal_json, local_authorization_json, proposal_layers_json) VALUES (?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(repository_identity, provider_repository_id, pull_request_id, revision) DO UPDATE SET schema_version = excluded.schema_version, proposal_json = excluded.proposal_json, local_authorization_json = excluded.local_authorization_json, proposal_layers_json = excluded.proposal_layers_json",
    )
    .bind::<Text, _>(&settings.identity.repository_identity)
    .bind::<Text, _>(&settings.identity.provider_repository_id)
    .bind::<Text, _>(&settings.identity.pull_request_id)
    .bind::<Text, _>(&settings.identity.revision)
    .bind::<Integer, _>(i32::from(PREVIEW_SCHEMA_VERSION))
    .bind::<Text, _>(encode(&settings.proposal)?)
    .bind::<Nullable<Text>, _>(settings.local_authorization.as_ref().map(encode).transpose()?)
    .bind::<Text, _>(encode_layers(layers)?)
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
    ) -> Result<()> {
        identity.validate().map_err(|_| invalid_input())?;
        proposal.validate().map_err(|_| invalid_input())?;
        resolve_preview_proposal(&layers, &ResolutionContext::default())
            .map_err(|_| invalid_input())?;
        if !layers.iter().any(|layer| layer.proposal == proposal) {
            return Err(invalid_input());
        }
        self.call_blocking(move |connection| {
            write_transaction(connection, SETTINGS_OPERATION, SETTINGS_TABLE, |connection| {
                let current = load_settings(connection, &identity)?;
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
                    &PreviewSettings { identity, proposal, local_authorization },
                    &layers,
                )
            })
        })
    }

    pub fn set_preview_authorization(
        &self,
        identity: PreviewIdentity,
        authorization: PreviewLocalAuthorization,
    ) -> Result<()> {
        valid_identity(&identity)?;
        self.call_blocking(move |connection| {
            write_transaction(connection, SETTINGS_OPERATION, SETTINGS_TABLE, |connection| {
                let settings = load_settings(connection, &identity)?.ok_or_else(invalid_input)?;
                authorization.validate(&settings.proposal).map_err(|_| invalid_input())?;
                let current_proposal = encode(&settings.proposal)?;
                let changed = diesel::sql_query(
                    "UPDATE preview_settings SET local_authorization_json = ? WHERE repository_identity = ? AND provider_repository_id = ? AND pull_request_id = ? AND revision = ? AND proposal_json = ?",
                )
                .bind::<Text, _>(encode(&authorization)?)
                .bind::<Text, _>(&identity.repository_identity)
                .bind::<Text, _>(&identity.provider_repository_id)
                .bind::<Text, _>(&identity.pull_request_id)
                .bind::<Text, _>(&identity.revision)
                .bind::<Text, _>(current_proposal)
                .execute(connection)
                .map_err(|error| sql_error(SETTINGS_OPERATION, SETTINGS_TABLE, error))?;
                if changed != EXPECTED_ROWS {
                    return Err(invalid_input());
                }
                Ok(())
            })
        })
    }

    pub fn get_preview_settings(
        &self,
        identity: PreviewIdentity,
    ) -> Result<Option<PreviewSettings>> {
        self.call_blocking(move |connection| load_settings(connection, &identity))
    }

    pub fn get_preview_layers(
        &self,
        identity: PreviewIdentity,
    ) -> Result<Option<Vec<PreviewProposalLayer>>> {
        self.call_blocking(move |connection| {
            valid_identity(&identity)?;
            let row: Option<SettingsRow> = diesel::sql_query(
                "SELECT schema_version, proposal_json, local_authorization_json, proposal_layers_json FROM preview_settings WHERE repository_identity = ? AND provider_repository_id = ? AND pull_request_id = ? AND revision = ?",
            )
            .bind::<Text, _>(&identity.repository_identity)
            .bind::<Text, _>(&identity.provider_repository_id)
            .bind::<Text, _>(&identity.pull_request_id)
            .bind::<Text, _>(&identity.revision)
            .get_result(connection)
            .optional()
            .map_err(|error| sql_error(SETTINGS_OPERATION, SETTINGS_TABLE, error))?;
            row.map(|row| decode_layers(&row.proposal_layers_json))
                .transpose()
        })
    }

    pub fn get_preview_session(&self, identity: PreviewIdentity) -> Result<Option<PreviewSession>> {
        self.call_blocking(move |connection| load_session(connection, &identity))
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
        self.call_blocking(move |connection| {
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
                diesel::sql_query(
                    "INSERT INTO preview_mapping (repository_identity, provider_repository_id, pull_request_id, revision, generation, source_prefix, adapter_json, changed_paths_json) VALUES (?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(repository_identity, provider_repository_id, pull_request_id, revision) DO UPDATE SET generation = excluded.generation, source_prefix = excluded.source_prefix, adapter_json = excluded.adapter_json, changed_paths_json = excluded.changed_paths_json",
                )
                .bind::<Text, _>(&identity.repository_identity)
                .bind::<Text, _>(&identity.provider_repository_id)
                .bind::<Text, _>(&identity.pull_request_id)
                .bind::<Text, _>(&identity.revision)
                .bind::<BigInt, _>(generation)
                .bind::<Text, _>(source_prefix)
                .bind::<Text, _>(adapter_json)
                .bind::<Text, _>(changed_paths_json)
                .execute(connection)
                .map_err(|error| sql_error(SESSION_OPERATION, MAPPING_TABLE, error))?;
                Ok(true)
            })
        })
    }

    pub fn clear_preview_mapping(&self, identity: PreviewIdentity, generation: u64) -> Result<()> {
        valid_identity(&identity)?;
        let generation = i64::try_from(generation).map_err(|_| invalid_input())?;
        self.call_blocking(move |connection| {
            diesel::sql_query(
                "DELETE FROM preview_mapping WHERE repository_identity = ? AND provider_repository_id = ? AND pull_request_id = ? AND revision = ? AND generation = ?",
            )
            .bind::<Text, _>(&identity.repository_identity)
            .bind::<Text, _>(&identity.provider_repository_id)
            .bind::<Text, _>(&identity.pull_request_id)
            .bind::<Text, _>(&identity.revision)
            .bind::<BigInt, _>(generation)
            .execute(connection)
            .map_err(|error| sql_error(SESSION_OPERATION, MAPPING_TABLE, error))?;
            Ok(())
        })
    }

    pub fn read_preview_mapping(
        &self,
        repository_identity: String,
    ) -> Result<Vec<StoredPreviewMapping>> {
        self.call_blocking(move |connection| {
            let rows: Vec<MappingRow> = diesel::sql_query(
                "SELECT s.repository_identity, s.provider_repository_id, s.pull_request_id, s.revision, s.generation, s.phase, s.worktree_path, m.source_prefix, m.adapter_json, m.changed_paths_json, m.generation AS mapping_generation FROM preview_sessions s LEFT JOIN preview_mapping m ON m.repository_identity = s.repository_identity AND m.provider_repository_id = s.provider_repository_id AND m.pull_request_id = s.pull_request_id AND m.revision = s.revision WHERE s.repository_identity = ? ORDER BY CASE WHEN s.phase IN ('running', 'ready') THEN 0 ELSE 1 END, s.pull_request_id, s.revision LIMIT ?",
            )
            .bind::<Text, _>(repository_identity)
            .bind::<BigInt, _>(MAPPING_QUERY_LIMIT)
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
            rows.into_iter().map(|row| {
                if row.generation <= 0 {
                    return Err(corrupt(MAPPING_TABLE));
                }
                let current = row.mapping_generation == Some(row.generation);
                let (adapter, changed_paths) = if current {
                    (
                        row.adapter_json.as_deref().map(|json| decode(json, MAPPING_TABLE)).transpose()?,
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
                    generation: u64::try_from(row.generation).map_err(|_| corrupt(MAPPING_TABLE))?,
                    phase: parse_enum(row.phase)?,
                    worktree_path: row.worktree_path,
                    source_prefix: current.then_some(row.source_prefix).flatten(),
                    adapter,
                    changed_paths,
                })
            }).collect()
        })
    }

    #[cfg(feature = "test-support")]
    pub fn begin_preview_session(&self, identity: PreviewIdentity) -> Result<PreviewSession> {
        valid_identity(&identity)?;
        self.call_blocking(move |connection| {
            write_transaction(connection, SESSION_OPERATION, SESSIONS_TABLE, |connection| {
                begin_on_connection(connection, identity)
            })
        })
    }

    pub fn begin_preview_session_for_pull_request(
        &self,
        identity: PreviewIdentity,
    ) -> Result<Option<PreviewSession>> {
        valid_identity(&identity)?;
        self.call_blocking(move |connection| {
            write_transaction(connection, SESSION_OPERATION, SESSIONS_TABLE, |connection| {
                let head: Option<HeadRow> = diesel::sql_query(
                    "SELECT head_oid FROM pull_request WHERE id = ? AND provider_repository_id = ?",
                )
                .bind::<Text, _>(&identity.pull_request_id)
                .bind::<Text, _>(&identity.provider_repository_id)
                .get_result(connection)
                .optional()
                .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
                if !head.is_some_and(|head| head.head_oid == identity.revision) {
                    return Ok(None);
                }
                begin_on_connection(connection, identity).map(Some)
            })
        })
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
        self.call_blocking(move |connection| {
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
                }
                session.stop_reason = stop_reason;
                session.cleanup_error = cleanup_error;
                write_session(connection, &session)?;
                Ok(session)
            })
        })
    }

    pub fn set_preview_connection(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        next: PreviewConnection,
    ) -> Result<PreviewSession> {
        self.call_blocking(move |connection| {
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
        })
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
        self.call_blocking(move |connection| {
            let changed = diesel::sql_query(
                "UPDATE preview_sessions SET worktree_common_path = ?, worktree_name = ?, worktree_path = ? WHERE repository_identity = ? AND provider_repository_id = ? AND pull_request_id = ? AND revision = ? AND generation = ? AND phase IN (?, ?)",
            )
            .bind::<Text, _>(&common_path)
            .bind::<Text, _>(&name)
            .bind::<Text, _>(&path)
            .bind::<Text, _>(&identity.repository_identity)
            .bind::<Text, _>(&identity.provider_repository_id)
            .bind::<Text, _>(&identity.pull_request_id)
            .bind::<Text, _>(&identity.revision)
            .bind::<BigInt, _>(i64::try_from(generation).map_err(|_| invalid_input())?)
            .bind::<Text, _>(enum_text(&PreviewPhase::Preparing)?)
            .bind::<Text, _>(enum_text(&PreviewPhase::Stopping)?)
            .execute(connection)
            .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
            if changed != EXPECTED_ROWS {
                return Err(invalid_input());
            }
            Ok(())
        })
    }

    pub fn record_preview_snapshot(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        path: String,
    ) -> Result<()> {
        valid_identity(&identity)?;
        self.call_blocking(move |connection| {
            let changed = diesel::sql_query(
                "UPDATE preview_sessions SET snapshot_path = ? WHERE repository_identity = ? AND provider_repository_id = ? AND pull_request_id = ? AND revision = ? AND generation = ? AND phase IN (?, ?)",
            )
            .bind::<Text, _>(&path)
            .bind::<Text, _>(&identity.repository_identity)
            .bind::<Text, _>(&identity.provider_repository_id)
            .bind::<Text, _>(&identity.pull_request_id)
            .bind::<Text, _>(&identity.revision)
            .bind::<BigInt, _>(i64::try_from(generation).map_err(|_| invalid_input())?)
            .bind::<Text, _>(enum_text(&PreviewPhase::Preparing)?)
            .bind::<Text, _>(enum_text(&PreviewPhase::Stopping)?)
            .execute(connection)
            .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
            if changed != EXPECTED_ROWS {
                return Err(invalid_input());
            }
            Ok(())
        })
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
        self.call_blocking(move |connection| {
            let changed = diesel::sql_query(
                "INSERT INTO preview_vm_ownership (repository_identity, provider_repository_id, pull_request_id, revision, generation, session_id, share_path, scratch_path) SELECT repository_identity, provider_repository_id, pull_request_id, revision, generation, ?, ?, ? FROM preview_sessions WHERE repository_identity = ? AND provider_repository_id = ? AND pull_request_id = ? AND revision = ? AND generation = ? AND phase = ?",
            )
            .bind::<Text, _>(&session_id)
            .bind::<Text, _>(&share_path)
            .bind::<Text, _>(&scratch_path)
            .bind::<Text, _>(&identity.repository_identity)
            .bind::<Text, _>(&identity.provider_repository_id)
            .bind::<Text, _>(&identity.pull_request_id)
            .bind::<Text, _>(&identity.revision)
            .bind::<BigInt, _>(i64::try_from(generation).map_err(|_| invalid_input())?)
            .bind::<Text, _>(enum_text(&PreviewPhase::Starting)?)
            .execute(connection)
            .map_err(|error| sql_error(SESSION_OPERATION, VM_OWNERSHIP_TABLE, error))?;
            if changed != EXPECTED_ROWS {
                return Err(invalid_input());
            }
            Ok(())
        })
    }

    pub fn record_preview_vm_process(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        session_id: String,
        process_identity: Option<String>,
    ) -> Result<()> {
        valid_identity(&identity)?;
        self.call_blocking(move |connection| {
            let changed = diesel::sql_query(
                "UPDATE preview_vm_ownership SET process_identity = ? WHERE repository_identity = ? AND provider_repository_id = ? AND pull_request_id = ? AND revision = ? AND generation = ? AND session_id = ? AND process_identity IS NULL",
            )
            .bind::<Nullable<Text>, _>(process_identity)
            .bind::<Text, _>(&identity.repository_identity)
            .bind::<Text, _>(&identity.provider_repository_id)
            .bind::<Text, _>(&identity.pull_request_id)
            .bind::<Text, _>(&identity.revision)
            .bind::<BigInt, _>(i64::try_from(generation).map_err(|_| invalid_input())?)
            .bind::<Text, _>(&session_id)
            .execute(connection)
            .map_err(|error| sql_error(SESSION_OPERATION, VM_OWNERSHIP_TABLE, error))?;
            if changed != EXPECTED_ROWS {
                return Err(invalid_input());
            }
            Ok(())
        })
    }

    pub fn list_preview_recovery_vms(&self) -> Result<Vec<PreviewRecoveryVm>> {
        self.call_blocking(|connection| {
            let rows: Vec<VmRecoveryRow> = diesel::sql_query(
                "SELECT repository_identity, provider_repository_id, pull_request_id, revision, generation, session_id, share_path, scratch_path, process_identity FROM preview_vm_ownership",
            )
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
                        process_identity: row.process_identity,
                    })
                })
                .collect()
        })
    }

    pub fn clear_preview_vm(&self, identity: PreviewIdentity, generation: u64) -> Result<()> {
        valid_identity(&identity)?;
        self.call_blocking(move |connection| {
            diesel::sql_query(
                "DELETE FROM preview_vm_ownership WHERE repository_identity = ? AND provider_repository_id = ? AND pull_request_id = ? AND revision = ? AND generation = ?",
            )
            .bind::<Text, _>(&identity.repository_identity)
            .bind::<Text, _>(&identity.provider_repository_id)
            .bind::<Text, _>(&identity.pull_request_id)
            .bind::<Text, _>(&identity.revision)
            .bind::<BigInt, _>(i64::try_from(generation).map_err(|_| invalid_input())?)
            .execute(connection)
            .map_err(|error| sql_error(SESSION_OPERATION, VM_OWNERSHIP_TABLE, error))?;
            Ok(())
        })
    }

    pub fn list_preview_recovery_snapshots(&self) -> Result<Vec<PreviewRecoverySnapshot>> {
        self.call_blocking(|connection| {
            let rows: Vec<SnapshotRecoveryRow> = diesel::sql_query(
                "SELECT repository_identity, provider_repository_id, pull_request_id, revision, generation, snapshot_path FROM preview_sessions WHERE snapshot_path IS NOT NULL",
            )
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
        self.call_blocking(move |connection| {
            let changed = diesel::sql_query(
                "UPDATE preview_sessions SET snapshot_path = NULL WHERE repository_identity = ? AND provider_repository_id = ? AND pull_request_id = ? AND revision = ? AND generation = ?",
            )
            .bind::<Text, _>(&identity.repository_identity)
            .bind::<Text, _>(&identity.provider_repository_id)
            .bind::<Text, _>(&identity.pull_request_id)
            .bind::<Text, _>(&identity.revision)
            .bind::<BigInt, _>(i64::try_from(generation).map_err(|_| invalid_input())?)
            .execute(connection)
            .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
            if changed != EXPECTED_ROWS {
                return Err(invalid_input());
            }
            Ok(())
        })
    }

    pub fn complete_preview_snapshot_recovery(
        &self,
        identity: PreviewIdentity,
        generation: u64,
    ) -> Result<()> {
        valid_identity(&identity)?;
        self.call_blocking(move |connection| {
            let changed = diesel::sql_query(
                "UPDATE preview_sessions SET phase = ?, connection = ?, stop_reason = ?, cleanup_error = 0, snapshot_path = NULL WHERE repository_identity = ? AND provider_repository_id = ? AND pull_request_id = ? AND revision = ? AND generation = ? AND snapshot_path IS NOT NULL",
            )
            .bind::<Text, _>(enum_text(&PreviewPhase::Stopped)?)
            .bind::<Text, _>(enum_text(&PreviewConnection::Disconnected)?)
            .bind::<Text, _>(enum_text(&PreviewStopReason::Restarted)?)
            .bind::<Text, _>(&identity.repository_identity)
            .bind::<Text, _>(&identity.provider_repository_id)
            .bind::<Text, _>(&identity.pull_request_id)
            .bind::<Text, _>(&identity.revision)
            .bind::<BigInt, _>(i64::try_from(generation).map_err(|_| invalid_input())?)
            .execute(connection)
            .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
            if changed != EXPECTED_ROWS {
                return Err(invalid_input());
            }
            Ok(())
        })
    }

    pub fn list_preview_recovery_workspaces(&self) -> Result<Vec<PreviewRecoveryWorkspace>> {
        self.call_blocking(|connection| {
            let rows: Vec<RecoveryRow> = diesel::sql_query(
                "SELECT repository_identity, provider_repository_id, pull_request_id, revision, generation, worktree_common_path, worktree_name, worktree_path FROM preview_sessions WHERE worktree_name IS NOT NULL",
            )
            .load(connection)
            .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
            rows.into_iter().map(|row| {
                let identity = PreviewIdentity {
                    repository_identity: row.repository_identity,
                    provider_repository_id: row.provider_repository_id,
                    pull_request_id: row.pull_request_id,
                    revision: row.revision,
                };
                valid_identity(&identity)?;
                Ok(PreviewRecoveryWorkspace {
                    identity,
                    generation: u64::try_from(row.generation).map_err(|_| corrupt(SESSIONS_TABLE))?,
                    common_path: row.worktree_common_path,
                    name: row.worktree_name,
                    path: row.worktree_path,
                })
            }).collect()
        })
    }

    pub fn clear_preview_workspace(
        &self,
        identity: PreviewIdentity,
        generation: u64,
    ) -> Result<()> {
        valid_identity(&identity)?;
        self.call_blocking(move |connection| {
            let changed = diesel::sql_query(
                "UPDATE preview_sessions SET worktree_common_path = NULL, worktree_name = NULL, worktree_path = NULL WHERE repository_identity = ? AND provider_repository_id = ? AND pull_request_id = ? AND revision = ? AND generation = ?",
            )
            .bind::<Text, _>(&identity.repository_identity)
            .bind::<Text, _>(&identity.provider_repository_id)
            .bind::<Text, _>(&identity.pull_request_id)
            .bind::<Text, _>(&identity.revision)
            .bind::<BigInt, _>(i64::try_from(generation).map_err(|_| invalid_input())?)
            .execute(connection)
            .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
            if changed != EXPECTED_ROWS {
                return Err(invalid_input());
            }
            Ok(())
        })
    }

    pub fn complete_preview_recovery(
        &self,
        identity: PreviewIdentity,
        generation: u64,
    ) -> Result<()> {
        valid_identity(&identity)?;
        self.call_blocking(move |connection| {
            let changed = diesel::sql_query(
                "UPDATE preview_sessions SET phase = ?, connection = ?, stop_reason = ?, cleanup_error = 0, worktree_common_path = NULL, worktree_name = NULL, worktree_path = NULL WHERE repository_identity = ? AND provider_repository_id = ? AND pull_request_id = ? AND revision = ? AND generation = ? AND worktree_name IS NOT NULL",
            )
            .bind::<Text, _>(enum_text(&PreviewPhase::Stopped)?)
            .bind::<Text, _>(enum_text(&PreviewConnection::Disconnected)?)
            .bind::<Text, _>(enum_text(&PreviewStopReason::Restarted)?)
            .bind::<Text, _>(&identity.repository_identity)
            .bind::<Text, _>(&identity.provider_repository_id)
            .bind::<Text, _>(&identity.pull_request_id)
            .bind::<Text, _>(&identity.revision)
            .bind::<BigInt, _>(i64::try_from(generation).map_err(|_| invalid_input())?)
            .execute(connection)
            .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))?;
            if changed != EXPECTED_ROWS {
                return Err(invalid_input());
            }
            Ok(())
        })
    }

    pub fn recover_preview_sessions(&self) -> Result<usize> {
        self.call_blocking(|connection| {
            diesel::sql_query(
                "UPDATE preview_sessions SET phase = ?, connection = ?, stop_reason = ?, cleanup_error = 1 WHERE phase <> ? AND worktree_name IS NULL AND snapshot_path IS NULL",
            )
            .bind::<Text, _>(enum_text(&PreviewPhase::Stopped)?)
            .bind::<Text, _>(enum_text(&PreviewConnection::Disconnected)?)
            .bind::<Text, _>(enum_text(&PreviewStopReason::Restarted)?)
            .bind::<Text, _>(enum_text(&PreviewPhase::Stopped)?)
            .execute(connection)
            .map_err(|error| sql_error(SESSION_OPERATION, SESSIONS_TABLE, error))
        })
    }
}

fn begin_on_connection(
    connection: &mut SqliteConnection,
    identity: PreviewIdentity,
) -> Result<PreviewSession> {
    let settings = load_settings(connection, &identity)?.ok_or_else(invalid_input)?;
    if settings.local_authorization.is_none() {
        return Err(invalid_input());
    }
    let next = match load_session(connection, &identity)? {
        Some(prior) if prior.phase != PreviewPhase::Stopped => return Err(invalid_input()),
        Some(prior) => prior.generation.checked_add(1).ok_or_else(invalid_input)?,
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
    Ok(session)
}
