use diesel::prelude::*;
use diesel::sql_types::{BigInt, Integer, Nullable, Text};
use shared_errors::{Error, Result};
use shared_types::preview::{
    PREVIEW_SCHEMA_VERSION, PreviewConnection, PreviewFailure, PreviewIdentity,
    PreviewLocalAuthorization, PreviewPhase, PreviewProposal, PreviewSession, PreviewSettings,
    PreviewStopReason,
};

use crate::sql::error::write_transaction;
use crate::sql::worker::SqlStore;

const SETTINGS_TABLE: &str = "preview_settings";
const SESSIONS_TABLE: &str = "preview_sessions";
const SETTINGS_OPERATION: &str = "preview_settings";
const SESSION_OPERATION: &str = "preview_session";
const INVALID_RECORD: &str = "invalid preview record";
const INVALID_INPUT: &str = "invalid preview input";
const SESSION_MISSING: &str = "preview session is unavailable";
const EXPECTED_ROWS: usize = 1;
const MAX_PREVIEW_JSON_BYTES: usize = 64 * 1024;
const INITIAL_GENERATION: u64 = 1;
const BOOLEAN_FALSE: i32 = 0;
const BOOLEAN_TRUE: i32 = 1;

#[derive(QueryableByName)]
struct SettingsRow {
    #[diesel(sql_type = Integer)]
    schema_version: i32,
    #[diesel(sql_type = Text)]
    proposal_json: String,
    #[diesel(sql_type = Nullable<Text>)]
    local_authorization_json: Option<String>,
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
        "SELECT schema_version, proposal_json, local_authorization_json FROM preview_settings WHERE repository_identity = ? AND provider_repository_id = ? AND pull_request_id = ? AND revision = ?",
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
        };
        if session.phase == PreviewPhase::Failed && session.failure.is_none()
            || session.phase != PreviewPhase::Ready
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

fn write_settings(connection: &mut SqliteConnection, settings: &PreviewSettings) -> Result<()> {
    settings.validate().map_err(|_| invalid_input())?;
    let changed = diesel::sql_query(
        "INSERT INTO preview_settings (repository_identity, provider_repository_id, pull_request_id, revision, schema_version, proposal_json, local_authorization_json) VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT(repository_identity, provider_repository_id, pull_request_id, revision) DO UPDATE SET schema_version = excluded.schema_version, proposal_json = excluded.proposal_json, local_authorization_json = excluded.local_authorization_json",
    )
    .bind::<Text, _>(&settings.identity.repository_identity)
    .bind::<Text, _>(&settings.identity.provider_repository_id)
    .bind::<Text, _>(&settings.identity.pull_request_id)
    .bind::<Text, _>(&settings.identity.revision)
    .bind::<Integer, _>(i32::from(PREVIEW_SCHEMA_VERSION))
    .bind::<Text, _>(encode(&settings.proposal)?)
    .bind::<Nullable<Text>, _>(settings.local_authorization.as_ref().map(encode).transpose()?)
    .execute(connection)
    .map_err(|error| sql_error(SETTINGS_OPERATION, SETTINGS_TABLE, error))?;
    if changed != EXPECTED_ROWS {
        return Err(corrupt(SETTINGS_TABLE));
    }
    Ok(())
}

impl SqlStore {
    pub fn put_preview_proposal(
        &self,
        identity: PreviewIdentity,
        proposal: PreviewProposal,
    ) -> Result<()> {
        identity.validate().map_err(|_| invalid_input())?;
        proposal.validate().map_err(|_| invalid_input())?;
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

    pub fn get_preview_session(&self, identity: PreviewIdentity) -> Result<Option<PreviewSession>> {
        self.call_blocking(move |connection| load_session(connection, &identity))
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

    pub fn recover_preview_sessions(&self) -> Result<usize> {
        self.call_blocking(|connection| {
            diesel::sql_query(
                "UPDATE preview_sessions SET phase = ?, connection = ?, stop_reason = ?, cleanup_error = 1 WHERE phase <> ?",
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
    };
    write_session(connection, &session)?;
    Ok(session)
}
