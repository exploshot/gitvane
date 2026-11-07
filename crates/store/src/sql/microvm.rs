use std::time::{SystemTime, UNIX_EPOCH};

use diesel::prelude::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::microvm::ResidueKind;
use shared_errors::{
    Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result, TeardownResidue,
};
use shared_types::agent_runtime::{AgentRunId, IsolationClass};
use shared_types::microvm::{GuestArchitecture, MicroVmState, SessionDescription};
use shared_types::user_guest_layer::UserLayerAttachment;

use crate::sql::error::{sql_err, transaction, write_transaction};
use crate::sql::schema::{agent_run_user_layers, microvm_residue, microvm_sessions};
use crate::sql::tables::{AGENT_RUN_USER_LAYERS_TABLE, MICROVM_SESSIONS_TABLE};
use crate::sql::worker::{SqlStore, payload_bytes_of};

const INSERT_OPERATION: &str = "microvm_insert";
const TRANSITION_OPERATION: &str = "microvm_transition";
const RESIDUE_OPERATION: &str = "microvm_residue";
const IDENTITY_OPERATION: &str = "microvm_identity";
const OAUTH_REVOKE_OPERATION: &str = "microvm_oauth_revoke";
const LIST_OPERATION: &str = "microvm_list_unsettled";
const GET_SESSION_OPERATION: &str = "microvm_get_session";
const GET_RUN_SESSION_OPERATION: &str = "microvm_get_run_session";
const MAX_IDENTITY_BYTES: usize = 4096;
const MAX_RESIDUE_ITEMS: usize = 256;
const DIGEST_HEX_BYTES: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMicroVmRecord {
    pub session: SessionDescription,
    pub run_fence: u64,
    pub sidecar_digest: Option<String>,
    pub process_identity: String,
    pub scratch_path: String,
    pub worktree_identity: String,
    pub user_layer: Option<UserLayerAttachment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicroVmRecord {
    pub session: SessionDescription,
    pub run_fence: u64,
    pub sidecar_digest: Option<String>,
    pub process_identity: String,
    pub scratch_path: String,
    pub worktree_identity: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub oauth_revoked_at_ms: Option<i64>,
    pub residue: Vec<TeardownResidue>,
}

#[derive(Queryable, Insertable)]
#[diesel(table_name = microvm_sessions)]
struct DbMicroVmSession {
    session_id: String,
    run_id: String,
    run_fence: i64,
    architecture: String,
    isolation_class: String,
    state: String,
    guest_digest: String,
    sidecar_digest: Option<String>,
    process_identity: String,
    scratch_path: String,
    worktree_identity: String,
    created_at_ms: i64,
    updated_at_ms: i64,
    oauth_revoked_at_ms: Option<i64>,
}

#[derive(Queryable, Insertable)]
#[diesel(table_name = microvm_residue)]
struct DbMicroVmResidue {
    session_id: String,
    kind: String,
    identifier: String,
    observed_at_ms: i64,
}

#[derive(Insertable)]
#[diesel(table_name = agent_run_user_layers)]
struct DbUserLayerAttachment {
    session_id: String,
    name: String,
    sha256: String,
}

fn invalid_input() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Reconcile,
        reason: MicroVmRefusal::InvalidGuestProtocol,
    }
}

fn stale_state() -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Reconcile, reason: MicroVmRefusal::StaleFence }
}

fn missing(id: &MicroVmSessionId) -> Error {
    Error::RecordNotFound { table: MICROVM_SESSIONS_TABLE, detail: id.as_str().to_owned() }
}

fn persistence() -> Error {
    Error::Store {
        operation: LIST_OPERATION,
        table: MICROVM_SESSIONS_TABLE.to_owned(),
        detail: "invalid persisted microVM session".to_owned(),
    }
}

fn current_time_ms() -> Result<i64> {
    let duration = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| persistence())?;
    i64::try_from(duration.as_millis()).map_err(|_| persistence())
}

fn encode<T: Serialize>(value: &T) -> Result<String> {
    let serde_json::Value::String(value) =
        serde_json::to_value(value).map_err(|_| invalid_input())?
    else {
        return Err(invalid_input());
    };
    Ok(value)
}

fn decode<T: DeserializeOwned>(value: String) -> Result<T> {
    serde_json::from_value(serde_json::Value::String(value)).map_err(|_| persistence())
}

fn valid_digest(value: &str) -> bool {
    value.len() == DIGEST_HEX_BYTES
        && value.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn valid_identity(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_IDENTITY_BYTES && !value.chars().any(char::is_control)
}

fn valid_transition(expected: MicroVmState, next: MicroVmState) -> bool {
    use MicroVmState::*;
    matches!(
        (expected, next),
        (Preparing, Booting)
            | (Booting, Ready)
            | (Ready, Stopping)
            | (Preparing | Booting | Ready | Stopping, Failed)
            | (Failed, Stopping)
            | (Stopping, Stopped)
    )
}

impl DbMicroVmSession {
    fn from_new(record: &NewMicroVmRecord) -> Result<Self> {
        if record.session.state != MicroVmState::Preparing
            || record.session.isolation() != IsolationClass::MicroVm
            || !valid_digest(record.session.guest_manifest_sha256())
            || record.sidecar_digest.as_deref().is_some_and(|digest| !valid_digest(digest))
            || !valid_identity(&record.process_identity)
            || !valid_identity(&record.scratch_path)
            || !valid_identity(&record.worktree_identity)
        {
            return Err(invalid_input());
        }
        let now = current_time_ms()?;
        Ok(Self {
            session_id: record.session.session_id.as_str().to_owned(),
            run_id: record.session.run_id.to_hex(),
            run_fence: i64::try_from(record.run_fence).map_err(|_| invalid_input())?,
            architecture: encode(&record.session.architecture)?,
            isolation_class: encode(&record.session.isolation())?,
            state: encode(&record.session.state)?,
            guest_digest: record.session.guest_manifest_sha256().to_owned(),
            sidecar_digest: record.sidecar_digest.clone(),
            process_identity: record.process_identity.clone(),
            scratch_path: record.scratch_path.clone(),
            worktree_identity: record.worktree_identity.clone(),
            created_at_ms: now,
            updated_at_ms: now,
            oauth_revoked_at_ms: None,
        })
    }

    fn into_record(self, residue: Vec<TeardownResidue>) -> Result<MicroVmRecord> {
        let session = serde_json::from_value::<SessionDescription>(serde_json::json!({
            "sessionId": self.session_id,
            "runId": self.run_id,
            "isolation": decode::<IsolationClass>(self.isolation_class)?,
            "architecture": decode::<GuestArchitecture>(self.architecture)?,
            "state": decode::<MicroVmState>(self.state)?,
            "scratchUsedBytes": null,
            "guestManifestSha256": self.guest_digest,
        }))
        .map_err(|_| persistence())?;
        let record = MicroVmRecord {
            session,
            run_fence: u64::try_from(self.run_fence).map_err(|_| persistence())?,
            sidecar_digest: self.sidecar_digest,
            process_identity: self.process_identity,
            scratch_path: self.scratch_path,
            worktree_identity: self.worktree_identity,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
            oauth_revoked_at_ms: self.oauth_revoked_at_ms,
            residue,
        };
        if record.sidecar_digest.as_deref().is_some_and(|digest| !valid_digest(digest))
            || !valid_identity(&record.process_identity)
            || !valid_identity(&record.scratch_path)
            || !valid_identity(&record.worktree_identity)
            || record.updated_at_ms < record.created_at_ms
            || record.oauth_revoked_at_ms.is_some_and(|when| when < record.created_at_ms)
        {
            return Err(persistence());
        }
        Ok(record)
    }
}

fn residue_for(connection: &mut SqliteConnection, id: &str) -> Result<Vec<TeardownResidue>> {
    let rows: Vec<DbMicroVmResidue> = microvm_residue::table
        .filter(microvm_residue::session_id.eq(id))
        .order((microvm_residue::kind.asc(), microvm_residue::identifier.asc()))
        .load(connection)
        .map_err(sql_err(LIST_OPERATION, MICROVM_SESSIONS_TABLE))?;
    rows.into_iter()
        .map(|row| {
            Ok(TeardownResidue {
                kind: decode::<ResidueKind>(row.kind)?,
                identifier: row.identifier,
            })
        })
        .collect()
}

pub struct MicroVmRepository;

impl MicroVmRepository {
    pub fn get_microvm_record(
        connection: &mut SqliteConnection,
        id: &MicroVmSessionId,
    ) -> Result<Option<MicroVmRecord>> {
        transaction(connection, GET_SESSION_OPERATION, MICROVM_SESSIONS_TABLE, |connection| {
            let row: Option<DbMicroVmSession> = microvm_sessions::table
                .find(id.as_str())
                .first(connection)
                .optional()
                .map_err(sql_err(GET_SESSION_OPERATION, MICROVM_SESSIONS_TABLE))?;
            row.map(|row| {
                let residue = residue_for(connection, &row.session_id)?;
                row.into_record(residue)
            })
            .transpose()
        })
    }

    pub fn get_record_for_run(
        connection: &mut SqliteConnection,
        run_id: AgentRunId,
    ) -> Result<Option<MicroVmRecord>> {
        let row: Option<DbMicroVmSession> = microvm_sessions::table
            .filter(microvm_sessions::run_id.eq(run_id.to_hex()))
            .order((microvm_sessions::updated_at_ms.desc(), microvm_sessions::session_id.desc()))
            .first(connection)
            .optional()
            .map_err(sql_err(GET_RUN_SESSION_OPERATION, MICROVM_SESSIONS_TABLE))?;
        row.map(|record| record.into_record(Vec::new())).transpose()
    }

    pub fn record_microvm_preparing(
        connection: &mut SqliteConnection,
        record: &NewMicroVmRecord,
    ) -> Result<()> {
        let row = DbMicroVmSession::from_new(record)?;
        if let Some(attachment) = &record.user_layer {
            attachment.validate().map_err(|_| invalid_input())?;
        }
        transaction(connection, INSERT_OPERATION, MICROVM_SESSIONS_TABLE, |connection| {
            diesel::insert_into(microvm_sessions::table)
                .values(row)
                .execute(connection)
                .map_err(sql_err(INSERT_OPERATION, MICROVM_SESSIONS_TABLE))?;
            if let Some(attachment) = &record.user_layer {
                diesel::insert_into(agent_run_user_layers::table)
                    .values(DbUserLayerAttachment {
                        session_id: record.session.session_id.as_str().to_owned(),
                        name: attachment.name.clone(),
                        sha256: attachment.sha256.clone(),
                    })
                    .execute(connection)
                    .map_err(sql_err(INSERT_OPERATION, AGENT_RUN_USER_LAYERS_TABLE))?;
            }
            Ok(())
        })
    }

    pub fn transition_microvm_state(
        connection: &mut SqliteConnection,
        id: &MicroVmSessionId,
        expected: MicroVmState,
        next: MicroVmState,
    ) -> Result<()> {
        if !valid_transition(expected, next) {
            return Err(invalid_input());
        }
        write_transaction(connection, TRANSITION_OPERATION, MICROVM_SESSIONS_TABLE, |connection| {
            let current: Option<(String, i64)> = microvm_sessions::table
                .find(id.as_str())
                .select((microvm_sessions::state, microvm_sessions::updated_at_ms))
                .first(connection)
                .optional()
                .map_err(sql_err(TRANSITION_OPERATION, MICROVM_SESSIONS_TABLE))?;
            let current = current.ok_or_else(|| missing(id))?;
            if decode::<MicroVmState>(current.0)? != expected {
                return Err(stale_state());
            }
            if next == MicroVmState::Stopped {
                let count: i64 = microvm_residue::table
                    .filter(microvm_residue::session_id.eq(id.as_str()))
                    .count()
                    .get_result(connection)
                    .map_err(sql_err(TRANSITION_OPERATION, MICROVM_SESSIONS_TABLE))?;
                if count != 0 {
                    return Err(Error::MicroVmTeardown {
                        session_id: id.clone(),
                        residue: residue_for(connection, id.as_str())?,
                    });
                }
            }
            let changed = diesel::update(
                microvm_sessions::table
                    .filter(microvm_sessions::session_id.eq(id.as_str()))
                    .filter(microvm_sessions::state.eq(encode(&expected)?)),
            )
            .set((
                microvm_sessions::state.eq(encode(&next)?),
                microvm_sessions::updated_at_ms.eq(current_time_ms()?.max(current.1)),
            ))
            .execute(connection)
            .map_err(sql_err(TRANSITION_OPERATION, MICROVM_SESSIONS_TABLE))?;
            if changed == 1 {
                return Ok(());
            }
            let exists: bool = diesel::select(diesel::dsl::exists(
                microvm_sessions::table.filter(microvm_sessions::session_id.eq(id.as_str())),
            ))
            .get_result(connection)
            .map_err(sql_err(TRANSITION_OPERATION, MICROVM_SESSIONS_TABLE))?;
            if exists { Err(stale_state()) } else { Err(missing(id)) }
        })
    }

    pub fn record_microvm_process_identity(
        connection: &mut SqliteConnection,
        id: &MicroVmSessionId,
        identity: &str,
    ) -> Result<()> {
        if !valid_identity(identity) {
            return Err(invalid_input());
        }
        write_transaction(connection, IDENTITY_OPERATION, MICROVM_SESSIONS_TABLE, |connection| {
            let current: Option<(String, i64)> = microvm_sessions::table
                .find(id.as_str())
                .select((microvm_sessions::state, microvm_sessions::updated_at_ms))
                .first(connection)
                .optional()
                .map_err(sql_err(IDENTITY_OPERATION, MICROVM_SESSIONS_TABLE))?;
            let (state, updated) = current.ok_or_else(|| missing(id))?;
            if !matches!(
                decode::<MicroVmState>(state)?,
                MicroVmState::Preparing | MicroVmState::Booting
            ) {
                return Err(stale_state());
            }
            diesel::update(microvm_sessions::table.find(id.as_str()))
                .set((
                    microvm_sessions::process_identity.eq(identity),
                    microvm_sessions::updated_at_ms.eq(current_time_ms()?.max(updated)),
                ))
                .execute(connection)
                .map_err(sql_err(IDENTITY_OPERATION, MICROVM_SESSIONS_TABLE))?;
            Ok(())
        })
    }

    pub fn record_microvm_process_exited(
        connection: &mut SqliteConnection,
        id: &MicroVmSessionId,
        expected_identity: &str,
        stopped_identity: &str,
    ) -> Result<()> {
        if !valid_identity(expected_identity) || !valid_identity(stopped_identity) {
            return Err(invalid_input());
        }
        write_transaction(connection, IDENTITY_OPERATION, MICROVM_SESSIONS_TABLE, |connection| {
            let current: Option<(String, String, i64)> = microvm_sessions::table
                .find(id.as_str())
                .select((
                    microvm_sessions::state,
                    microvm_sessions::process_identity,
                    microvm_sessions::updated_at_ms,
                ))
                .first(connection)
                .optional()
                .map_err(sql_err(IDENTITY_OPERATION, MICROVM_SESSIONS_TABLE))?;
            let (state, identity, updated) = current.ok_or_else(|| missing(id))?;
            if !matches!(
                decode::<MicroVmState>(state)?,
                MicroVmState::Stopping | MicroVmState::Failed
            ) || identity != expected_identity
            {
                return Err(stale_state());
            }
            let changed = diesel::update(
                microvm_sessions::table
                    .find(id.as_str())
                    .filter(microvm_sessions::process_identity.eq(expected_identity)),
            )
            .set((
                microvm_sessions::process_identity.eq(stopped_identity),
                microvm_sessions::updated_at_ms.eq(current_time_ms()?.max(updated)),
            ))
            .execute(connection)
            .map_err(sql_err(IDENTITY_OPERATION, MICROVM_SESSIONS_TABLE))?;
            if changed != 1 {
                return Err(stale_state());
            }
            Ok(())
        })
    }

    pub fn record_microvm_profile_revoked(
        connection: &mut SqliteConnection,
        id: &MicroVmSessionId,
    ) -> Result<()> {
        write_transaction(
            connection,
            OAUTH_REVOKE_OPERATION,
            MICROVM_SESSIONS_TABLE,
            |connection| {
                let current: Option<(String, i64)> = microvm_sessions::table
                    .find(id.as_str())
                    .select((microvm_sessions::state, microvm_sessions::updated_at_ms))
                    .first(connection)
                    .optional()
                    .map_err(sql_err(OAUTH_REVOKE_OPERATION, MICROVM_SESSIONS_TABLE))?;
                let (state, updated) = current.ok_or_else(|| missing(id))?;
                if decode::<MicroVmState>(state)? == MicroVmState::Stopped {
                    return Err(stale_state());
                }
                let now = current_time_ms()?.max(updated);
                diesel::update(microvm_sessions::table.find(id.as_str()))
                    .set((
                        microvm_sessions::oauth_revoked_at_ms.eq(Some(now)),
                        microvm_sessions::updated_at_ms.eq(now),
                    ))
                    .execute(connection)
                    .map_err(sql_err(OAUTH_REVOKE_OPERATION, MICROVM_SESSIONS_TABLE))?;
                Ok(())
            },
        )
    }

    pub fn record_microvm_residue(
        connection: &mut SqliteConnection,
        id: &MicroVmSessionId,
        items: &[TeardownResidue],
    ) -> Result<()> {
        if items.len() > MAX_RESIDUE_ITEMS
            || items.iter().any(|item| !valid_identity(&item.identifier))
        {
            return Err(invalid_input());
        }
        write_transaction(connection, RESIDUE_OPERATION, MICROVM_SESSIONS_TABLE, |connection| {
            let state: Option<(String, i64)> = microvm_sessions::table
                .find(id.as_str())
                .select((microvm_sessions::state, microvm_sessions::updated_at_ms))
                .first(connection)
                .optional()
                .map_err(sql_err(RESIDUE_OPERATION, MICROVM_SESSIONS_TABLE))?;
            let state = state.ok_or_else(|| missing(id))?;
            if decode::<MicroVmState>(state.0)? == MicroVmState::Stopped {
                return Err(stale_state());
            }
            let now = current_time_ms()?.max(state.1);
            diesel::delete(
                microvm_residue::table.filter(microvm_residue::session_id.eq(id.as_str())),
            )
            .execute(connection)
            .map_err(sql_err(RESIDUE_OPERATION, MICROVM_SESSIONS_TABLE))?;
            for item in items {
                let row = DbMicroVmResidue {
                    session_id: id.as_str().to_owned(),
                    kind: encode(&item.kind)?,
                    identifier: item.identifier.clone(),
                    observed_at_ms: now,
                };
                diesel::insert_into(microvm_residue::table)
                    .values(row)
                    .on_conflict_do_nothing()
                    .execute(connection)
                    .map_err(sql_err(RESIDUE_OPERATION, MICROVM_SESSIONS_TABLE))?;
            }
            diesel::update(microvm_sessions::table.find(id.as_str()))
                .set(microvm_sessions::updated_at_ms.eq(now))
                .execute(connection)
                .map_err(sql_err(RESIDUE_OPERATION, MICROVM_SESSIONS_TABLE))?;
            Ok(())
        })
    }

    pub fn list_unsettled_microvms(
        connection: &mut SqliteConnection,
    ) -> Result<Vec<MicroVmRecord>> {
        transaction(connection, LIST_OPERATION, MICROVM_SESSIONS_TABLE, |connection| {
            let rows: Vec<DbMicroVmSession> = microvm_sessions::table
                .filter(microvm_sessions::state.ne(encode(&MicroVmState::Stopped)?))
                .order((microvm_sessions::updated_at_ms.asc(), microvm_sessions::session_id.asc()))
                .load(connection)
                .map_err(sql_err(LIST_OPERATION, MICROVM_SESSIONS_TABLE))?;
            rows.into_iter()
                .map(|row| {
                    let residue = residue_for(connection, &row.session_id)?;
                    row.into_record(residue)
                })
                .collect()
        })
    }
}

impl SqlStore {
    pub async fn get_microvm_record(&self, id: MicroVmSessionId) -> Result<Option<MicroVmRecord>> {
        self.read(move |connection| MicroVmRepository::get_microvm_record(connection, &id)).await
    }

    pub async fn get_microvm_record_for_run(
        &self,
        run_id: AgentRunId,
    ) -> Result<Option<MicroVmRecord>> {
        self.read(move |connection| MicroVmRepository::get_record_for_run(connection, run_id)).await
    }

    pub async fn record_microvm_preparing(&self, record: NewMicroVmRecord) -> Result<()> {
        self.write(payload_bytes_of(&record)?, move |connection| {
            MicroVmRepository::record_microvm_preparing(connection, &record)
        })
        .await
    }

    pub async fn transition_microvm_state(
        &self,
        id: MicroVmSessionId,
        expected: MicroVmState,
        next: MicroVmState,
    ) -> Result<()> {
        self.write(payload_bytes_of(&(&expected, &id, &next))?, move |connection| {
            MicroVmRepository::transition_microvm_state(connection, &id, expected, next)
        })
        .await
    }

    pub async fn record_microvm_process_identity(
        &self,
        id: MicroVmSessionId,
        identity: String,
    ) -> Result<()> {
        self.write(payload_bytes_of(&(&id, &identity))?, move |connection| {
            MicroVmRepository::record_microvm_process_identity(connection, &id, &identity)
        })
        .await
    }

    pub async fn record_microvm_process_exited(
        &self,
        id: MicroVmSessionId,
        expected_identity: String,
        stopped_identity: String,
    ) -> Result<()> {
        self.write(
            payload_bytes_of(&(&expected_identity, &id, &stopped_identity))?,
            move |connection| {
                MicroVmRepository::record_microvm_process_exited(
                    connection,
                    &id,
                    &expected_identity,
                    &stopped_identity,
                )
            },
        )
        .await
    }

    pub async fn record_microvm_profile_revoked(&self, id: MicroVmSessionId) -> Result<()> {
        self.write(payload_bytes_of(&id)?, move |connection| {
            MicroVmRepository::record_microvm_profile_revoked(connection, &id)
        })
        .await
    }

    pub async fn record_microvm_residue(
        &self,
        id: MicroVmSessionId,
        items: Vec<TeardownResidue>,
    ) -> Result<()> {
        self.write(payload_bytes_of(&(&id, &items))?, move |connection| {
            MicroVmRepository::record_microvm_residue(connection, &id, &items)
        })
        .await
    }

    pub async fn list_unsettled_microvms(&self) -> Result<Vec<MicroVmRecord>> {
        self.read(MicroVmRepository::list_unsettled_microvms).await
    }
}
