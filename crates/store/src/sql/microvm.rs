use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::microvm::ResidueKind;
use shared_errors::{
    Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result, TeardownResidue,
};
use shared_types::agent_runtime::{AgentRunId, IsolationClass};
use shared_types::microvm::{GuestArchitecture, MicroVmState, SessionDescription};
use shared_types::user_guest_layer::UserLayerAttachment;

use crate::agent_records::{StoredAgentRunUserLayer, StoredMicroVmResidue, StoredMicroVmSession};
use crate::engine::{
    AGENT_RUN_USER_LAYERS, AGENT_RUNS, MICROVM_RESIDUE, MICROVM_SESSIONS, MICROVM_SESSIONS_BY_RUN,
    Record, RecordKey, RecordVersion, Snapshot, WriteSet,
};
use crate::error::store_failure;
use crate::sql::tables::MICROVM_SESSIONS_TABLE;
use crate::sql::worker::{SqlStore, payload_bytes_of};

const INSERT_OPERATION: &str = "microvm_insert";
const LIST_OPERATION: &str = "microvm_list_unsettled";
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

impl StoredMicroVmSession {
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

fn session_key(id: &str) -> RecordKey {
    RecordKey::new().text(id)
}

pub(crate) fn stage_session_insert(
    writes: &mut WriteSet,
    row: &StoredMicroVmSession,
) -> Result<()> {
    writes.put_if(&MICROVM_SESSIONS, &session_key(&row.session_id), RecordVersion::ABSENT, row)?;
    writes.put(
        &MICROVM_SESSIONS_BY_RUN,
        &RecordKey::new().text(&row.run_id).text(&row.session_id),
        &row.session_id,
    )
}

fn residue_prefix(id: &str) -> RecordKey {
    RecordKey::new().text(id)
}

fn load_session(
    snapshot: &Snapshot,
    id: &MicroVmSessionId,
) -> Result<Record<StoredMicroVmSession>> {
    snapshot.get(&MICROVM_SESSIONS, &session_key(id.as_str()))?.ok_or_else(|| missing(id))
}

fn residue_for(snapshot: &Snapshot, id: &str) -> Result<Vec<TeardownResidue>> {
    snapshot
        .scan_prefix(&MICROVM_RESIDUE, &residue_prefix(id))?
        .into_iter()
        .map(|(_, record)| {
            Ok(TeardownResidue {
                kind: decode::<ResidueKind>(record.value.kind)?,
                identifier: record.value.identifier,
            })
        })
        .collect()
}

fn touch(
    record: &Record<StoredMicroVmSession>,
    update: impl FnOnce(&mut StoredMicroVmSession, i64),
) -> Result<WriteSet> {
    let mut next = record.value.clone();
    let now = current_time_ms()?.max(record.value.updated_at_ms);
    update(&mut next, now);
    let mut writes = WriteSet::new();
    writes.put_if(&MICROVM_SESSIONS, &session_key(&next.session_id), record.version, &next)?;
    Ok(writes)
}

impl SqlStore {
    pub async fn get_microvm_record(&self, id: MicroVmSessionId) -> Result<Option<MicroVmRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            let snapshot = durable.snapshot()?;
            snapshot
                .get(&MICROVM_SESSIONS, &session_key(id.as_str()))?
                .map(|record| {
                    let residue = residue_for(&snapshot, &record.value.session_id)?;
                    record.value.into_record(residue)
                })
                .transpose()
        })
        .await
    }

    pub async fn get_microvm_record_for_run(
        &self,
        run_id: AgentRunId,
    ) -> Result<Option<MicroVmRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            let snapshot = durable.snapshot()?;
            let mut latest: Option<StoredMicroVmSession> = None;
            for (_, entry) in snapshot
                .scan_prefix(&MICROVM_SESSIONS_BY_RUN, &RecordKey::new().text(&run_id.to_hex()))?
            {
                let session = snapshot
                    .get(&MICROVM_SESSIONS, &session_key(&entry.value))?
                    .ok_or_else(persistence)?
                    .value;
                let newer = latest.as_ref().is_none_or(|current| {
                    (session.updated_at_ms, &session.session_id)
                        > (current.updated_at_ms, &current.session_id)
                });
                if newer {
                    latest = Some(session);
                }
            }
            latest.map(|session| session.into_record(Vec::new())).transpose()
        })
        .await
    }

    pub async fn record_microvm_preparing(&self, record: NewMicroVmRecord) -> Result<()> {
        let row = StoredMicroVmSession::from_new(&record)?;
        if let Some(attachment) = &record.user_layer {
            attachment.validate().map_err(|_| invalid_input())?;
        }
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&record)?, move |_| {
            durable.commit_optimistic(|snapshot| {
                if snapshot.get(&AGENT_RUNS, &RecordKey::new().text(&row.run_id))?.is_none() {
                    return Err(store_failure(
                        INSERT_OPERATION,
                        MICROVM_SESSIONS_TABLE,
                        "microvm session run is not recorded",
                    ));
                }
                let key = session_key(&row.session_id);
                if snapshot.version(&MICROVM_SESSIONS, &key)? != RecordVersion::ABSENT {
                    return Err(store_failure(
                        INSERT_OPERATION,
                        MICROVM_SESSIONS_TABLE,
                        "microvm session already recorded",
                    ));
                }
                let mut writes = WriteSet::new();
                stage_session_insert(&mut writes, &row)?;
                if let Some(attachment) = &record.user_layer {
                    writes.put(
                        &AGENT_RUN_USER_LAYERS,
                        &session_key(&row.session_id),
                        &StoredAgentRunUserLayer {
                            session_id: row.session_id.clone(),
                            name: attachment.name.clone(),
                            sha256: attachment.sha256.clone(),
                        },
                    )?;
                }
                Ok((writes, ()))
            })
        })
        .await
    }

    pub async fn transition_microvm_state(
        &self,
        id: MicroVmSessionId,
        expected: MicroVmState,
        next: MicroVmState,
    ) -> Result<()> {
        if !valid_transition(expected, next) {
            return Err(invalid_input());
        }
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&expected, &id, &next))?, move |_| {
            durable.commit_optimistic(|snapshot| {
                let record = load_session(snapshot, &id)?;
                if decode::<MicroVmState>(record.value.state.clone())? != expected {
                    return Err(stale_state());
                }
                if next == MicroVmState::Stopped {
                    let residue = residue_for(snapshot, id.as_str())?;
                    if !residue.is_empty() {
                        return Err(Error::MicroVmTeardown { session_id: id.clone(), residue });
                    }
                }
                let state = encode(&next)?;
                let writes = touch(&record, |session, now| {
                    session.state = state;
                    session.updated_at_ms = now;
                })?;
                Ok((writes, ()))
            })
        })
        .await
    }

    pub async fn record_microvm_process_identity(
        &self,
        id: MicroVmSessionId,
        identity: String,
    ) -> Result<()> {
        if !valid_identity(&identity) {
            return Err(invalid_input());
        }
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&id, &identity))?, move |_| {
            durable.commit_optimistic(|snapshot| {
                let record = load_session(snapshot, &id)?;
                if !matches!(
                    decode::<MicroVmState>(record.value.state.clone())?,
                    MicroVmState::Preparing | MicroVmState::Booting
                ) {
                    return Err(stale_state());
                }
                let writes = touch(&record, |session, now| {
                    session.process_identity = identity.clone();
                    session.updated_at_ms = now;
                })?;
                Ok((writes, ()))
            })
        })
        .await
    }

    pub async fn record_microvm_process_exited(
        &self,
        id: MicroVmSessionId,
        expected_identity: String,
        stopped_identity: String,
    ) -> Result<()> {
        if !valid_identity(&expected_identity) || !valid_identity(&stopped_identity) {
            return Err(invalid_input());
        }
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&expected_identity, &id, &stopped_identity))?, move |_| {
            durable.commit_optimistic(|snapshot| {
                let record = load_session(snapshot, &id)?;
                if !matches!(
                    decode::<MicroVmState>(record.value.state.clone())?,
                    MicroVmState::Stopping | MicroVmState::Failed
                ) || record.value.process_identity != expected_identity
                {
                    return Err(stale_state());
                }
                let writes = touch(&record, |session, now| {
                    session.process_identity = stopped_identity.clone();
                    session.updated_at_ms = now;
                })?;
                Ok((writes, ()))
            })
        })
        .await
    }

    pub async fn record_microvm_profile_revoked(&self, id: MicroVmSessionId) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&id)?, move |_| {
            durable.commit_optimistic(|snapshot| {
                let record = load_session(snapshot, &id)?;
                if decode::<MicroVmState>(record.value.state.clone())? == MicroVmState::Stopped {
                    return Err(stale_state());
                }
                let writes = touch(&record, |session, now| {
                    session.oauth_revoked_at_ms = Some(now);
                    session.updated_at_ms = now;
                })?;
                Ok((writes, ()))
            })
        })
        .await
    }

    pub async fn record_microvm_residue(
        &self,
        id: MicroVmSessionId,
        items: Vec<TeardownResidue>,
    ) -> Result<()> {
        if items.len() > MAX_RESIDUE_ITEMS
            || items.iter().any(|item| !valid_identity(&item.identifier))
        {
            return Err(invalid_input());
        }
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&id, &items))?, move |_| {
            durable.commit_optimistic(|snapshot| {
                let record = load_session(snapshot, &id)?;
                if decode::<MicroVmState>(record.value.state.clone())? == MicroVmState::Stopped {
                    return Err(stale_state());
                }
                let mut writes = touch(&record, |session, now| session.updated_at_ms = now)?;
                let now = current_time_ms()?.max(record.value.updated_at_ms);
                for (key, _) in
                    snapshot.scan_prefix(&MICROVM_RESIDUE, &residue_prefix(id.as_str()))?
                {
                    writes.delete(&MICROVM_RESIDUE, &key)?;
                }
                for item in &items {
                    let kind = encode(&item.kind)?;
                    writes.put(
                        &MICROVM_RESIDUE,
                        &RecordKey::new().text(id.as_str()).text(&kind).text(&item.identifier),
                        &StoredMicroVmResidue {
                            session_id: id.as_str().to_owned(),
                            kind,
                            identifier: item.identifier.clone(),
                            observed_at_ms: now,
                        },
                    )?;
                }
                Ok((writes, ()))
            })
        })
        .await
    }

    pub async fn list_unsettled_microvms(&self) -> Result<Vec<MicroVmRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            let snapshot = durable.snapshot()?;
            let stopped = encode(&MicroVmState::Stopped)?;
            let mut sessions: Vec<StoredMicroVmSession> = snapshot
                .scan_prefix(&MICROVM_SESSIONS, &RecordKey::new())?
                .into_iter()
                .map(|(_, record)| record.value)
                .filter(|session| session.state != stopped)
                .collect();
            sessions.sort_by(|a, b| {
                (a.updated_at_ms, &a.session_id).cmp(&(b.updated_at_ms, &b.session_id))
            });
            sessions
                .into_iter()
                .map(|session| {
                    let residue = residue_for(&snapshot, &session.session_id)?;
                    session.into_record(residue)
                })
                .collect()
        })
        .await
    }
}
