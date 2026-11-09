// see NGG-2353
use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::preview::{
    GuestLiveness, PREVIEW_SCHEMA_VERSION, PREVIEW_SHA256_HEX_BYTES, PreviewAdapterSnapshot,
    PreviewConnection, PreviewFailure, PreviewIdentity, PreviewLocalAuthorization, PreviewPhase,
    PreviewProposal, PreviewProposalLayer, PreviewSession, PreviewSettings, PreviewStartOutcome,
    PreviewStopReason, PreviewUnavailable, preview_revision_is_current, resolve_preview_proposal,
};
use shared_types::repository_configuration::{MAX_CONFIGURATION_LAYERS, ResolutionContext};

use crate::SqlStore;
use crate::engine::{
    PREVIEW_CAPACITY_GUARD, PREVIEW_MAPPINGS, PREVIEW_SESSIONS, PREVIEW_SETTINGS,
    PREVIEW_VM_OWNERSHIP, RecordKey, RecordVersion, Snapshot, WriteSet,
};
use crate::sql::repositories::pull_request::find_stored;
use crate::{CommitOid, RecordId};

pub const PREVIEW_LOG_CAPACITY_BYTES: usize = 1024 * 1024;

const SESSION_OPERATION: &str = "preview_session";
const INVALID_RECORD: &str = "invalid preview record";
const INVALID_INPUT: &str = "invalid preview input";
const SESSION_MISSING: &str = "preview session is unavailable";
const REVISION_STALE: &str = "preview revision is no longer current";
const MAX_PREVIEW_JSON_BYTES: usize = 64 * 1024;
const MAX_PREVIEW_LAYERS_JSON_BYTES: usize =
    MAX_PREVIEW_JSON_BYTES * (MAX_CONFIGURATION_LAYERS + 1);
const INITIAL_GENERATION: u64 = 1;
const PREVIEW_ENDPOINT_HOST: &str = "127.0.0.1";
const MAX_MAPPING_SESSIONS: usize = 64;
const MAPPING_QUERY_LIMIT: usize = MAX_MAPPING_SESSIONS + 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPreviewSettings {
    pub schema_version: u16,
    pub proposal_json: String,
    pub local_authorization_json: Option<String>,
    pub layers_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPreviewWorkspace {
    pub common_path: String,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPreviewSession {
    pub identity: PreviewIdentity,
    pub generation: u64,
    pub phase: PreviewPhase,
    pub connection: PreviewConnection,
    pub failure: Option<PreviewFailure>,
    pub stop_reason: Option<PreviewStopReason>,
    pub cleanup_error: bool,
    pub owner_process_identity: Option<String>,
    pub session_id: Option<String>,
    pub logs: Vec<u8>,
    pub dropped_log_bytes: u64,
    pub stop_requested: bool,
    pub endpoint: Option<String>,
    pub repository_path: Option<String>,
    pub workspace: Option<StoredPreviewWorkspace>,
    pub snapshot_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPreviewMappingEntry {
    pub generation: u64,
    pub source_prefix: String,
    pub adapter_json: String,
    pub changed_paths_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPreviewVm {
    pub identity: PreviewIdentity,
    pub generation: u64,
    pub session_id: String,
    pub share_path: String,
    pub scratch_path: String,
    pub liveness: GuestLiveness,
    pub owner_process_identity: Option<String>,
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

struct LoadedSettings {
    version: RecordVersion,
    settings: PreviewSettings,
    stored: StoredPreviewSettings,
}

fn invalid_input() -> Error {
    Error::Validation { reason: INVALID_INPUT.to_owned() }
}

fn session_missing() -> Error {
    Error::Validation { reason: SESSION_MISSING.to_owned() }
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

fn valid_digest(digest: &str) -> bool {
    digest.len() == PREVIEW_SHA256_HEX_BYTES
        && digest.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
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

fn encode<T: Serialize>(value: &T) -> Result<String> {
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

fn decode<T: serde::de::DeserializeOwned>(value: &str, table: &str) -> Result<T> {
    if value.len() > MAX_PREVIEW_JSON_BYTES {
        return Err(corrupt(table));
    }
    serde_json::from_str(value).map_err(|_| corrupt(table))
}

fn decode_layers(value: &str) -> Result<Vec<PreviewProposalLayer>> {
    if value.len() > MAX_PREVIEW_LAYERS_JSON_BYTES {
        return Err(corrupt(PREVIEW_SETTINGS.name()));
    }
    serde_json::from_str(value).map_err(|_| corrupt(PREVIEW_SETTINGS.name()))
}

fn repository_key(repository_identity: &str) -> RecordKey {
    RecordKey::new().text(repository_identity)
}

fn identity_key(identity: &PreviewIdentity) -> RecordKey {
    repository_key(&identity.repository_identity)
        .text(&identity.provider_repository_id)
        .text(&identity.pull_request_id)
        .text(&identity.revision)
}

fn all_sessions(
    snapshot: &Snapshot,
) -> Result<Vec<(RecordKey, crate::engine::Record<StoredPreviewSession>)>> {
    snapshot.scan_prefix(&PREVIEW_SESSIONS, &RecordKey::new())
}

fn vm_generations(snapshot: &Snapshot) -> Result<BTreeMap<RecordKey, u64>> {
    Ok(snapshot
        .scan_prefix(&PREVIEW_VM_OWNERSHIP, &RecordKey::new())?
        .into_iter()
        .map(|(key, record)| (key, record.value.generation))
        .collect())
}

fn is_active(phase: PreviewPhase) -> bool {
    matches!(phase, PreviewPhase::Running | PreviewPhase::Ready)
}

fn is_terminal(phase: PreviewPhase) -> bool {
    matches!(phase, PreviewPhase::Failed | PreviewPhase::Stopped)
}

fn settings_record(
    settings: &PreviewSettings,
    layers: &[PreviewProposalLayer],
) -> Result<StoredPreviewSettings> {
    settings.validate().map_err(|_| invalid_input())?;
    Ok(StoredPreviewSettings {
        schema_version: PREVIEW_SCHEMA_VERSION,
        proposal_json: encode(&settings.proposal)?,
        local_authorization_json: settings.local_authorization.as_ref().map(encode).transpose()?,
        layers_json: encode_layers(layers)?,
    })
}

fn load_settings(
    snapshot: &Snapshot,
    identity: &PreviewIdentity,
) -> Result<Option<LoadedSettings>> {
    valid_identity(identity)?;
    let table = PREVIEW_SETTINGS.name();
    snapshot
        .get(&PREVIEW_SETTINGS, &identity_key(identity))?
        .map(|record| {
            let stored = record.value;
            if stored.schema_version != PREVIEW_SCHEMA_VERSION {
                return Err(corrupt(table));
            }
            let proposal = decode::<PreviewProposal>(&stored.proposal_json, table)?;
            let proposal_sha256 = proposal.digest().map_err(|_| corrupt(table))?;
            let settings = PreviewSettings {
                identity: identity.clone(),
                proposal,
                proposal_sha256,
                local_authorization: stored
                    .local_authorization_json
                    .as_deref()
                    .map(|json| decode::<PreviewLocalAuthorization>(json, table))
                    .transpose()?,
            };
            settings.validate().map_err(|_| corrupt(table))?;
            Ok(LoadedSettings { version: record.version, settings, stored })
        })
        .transpose()
}

impl StoredPreviewSession {
    fn empty(identity: PreviewIdentity) -> Self {
        Self {
            identity,
            generation: INITIAL_GENERATION,
            phase: PreviewPhase::Preparing,
            connection: PreviewConnection::Disconnected,
            failure: None,
            stop_reason: None,
            cleanup_error: false,
            owner_process_identity: None,
            session_id: None,
            logs: Vec::new(),
            dropped_log_bytes: 0,
            stop_requested: false,
            endpoint: None,
            repository_path: None,
            workspace: None,
            snapshot_path: None,
        }
    }

    fn to_session(&self) -> PreviewSession {
        PreviewSession {
            identity: self.identity.clone(),
            generation: self.generation,
            phase: self.phase,
            connection: self.connection,
            failure: self.failure,
            stop_reason: self.stop_reason,
            cleanup_error: self.cleanup_error,
            endpoint: self.endpoint.clone(),
            logs: self.logs.clone(),
            dropped_log_bytes: self.dropped_log_bytes,
            guest_running: None,
            snapshot_residue: None,
        }
    }

    fn apply(&mut self, session: PreviewSession) {
        self.generation = session.generation;
        self.phase = session.phase;
        self.connection = session.connection;
        self.failure = session.failure;
        self.stop_reason = session.stop_reason;
        self.cleanup_error = session.cleanup_error;
        self.endpoint = session.endpoint;
        self.logs = session.logs;
        self.dropped_log_bytes = session.dropped_log_bytes;
    }

    fn durable(&self) -> Result<DurablePreviewSession> {
        let table = PREVIEW_SESSIONS.name();
        if self.generation == 0
            || self.logs.len() > PREVIEW_LOG_CAPACITY_BYTES
            || self.endpoint.as_deref().is_some_and(|endpoint| !valid_endpoint(endpoint))
            || self.phase == PreviewPhase::Failed && self.failure.is_none()
            || !is_active(self.phase) && self.connection != PreviewConnection::Disconnected
        {
            return Err(corrupt(table));
        }
        Ok(DurablePreviewSession {
            session: self.to_session(),
            repository_path: self.repository_path.clone(),
            session_id: self.session_id.clone(),
            owner_process_identity: self.owner_process_identity.clone(),
            stop_requested: self.stop_requested,
        })
    }
}

impl SqlStore {
    fn pull_request_is_current(&self, identity: &PreviewIdentity) -> Result<Option<bool>> {
        let (pull_request_id, provider_repository_id) = match (
            RecordId::parse(&identity.pull_request_id),
            RecordId::parse(&identity.provider_repository_id),
        ) {
            (Ok(pull_request_id), Ok(provider_repository_id)) => {
                (pull_request_id, provider_repository_id)
            }
            (Err(Error::Validation { .. }), _) | (_, Err(Error::Validation { .. })) => {
                return Ok(None);
            }
            (Err(error), _) | (_, Err(error)) => return Err(error),
        };
        let snapshot = self.durable().snapshot()?;
        Ok(find_stored(&snapshot, &pull_request_id)?
            .filter(|stored| stored.provider_repository_id == provider_repository_id)
            .map(|stored| {
                preview_revision_is_current(
                    &identity.revision,
                    stored.head_oid.as_str(),
                    stored.base_oid.as_ref().map(CommitOid::as_str),
                )
            }))
    }

    fn mutate_session<T>(
        &self,
        identity: &PreviewIdentity,
        mut change: impl FnMut(&Snapshot, &mut StoredPreviewSession) -> Result<Option<T>>,
    ) -> Result<Option<T>> {
        valid_identity(identity)?;
        let key = identity_key(identity);
        self.durable().commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            let Some(record) = snapshot.get(&PREVIEW_SESSIONS, &key)? else {
                return Ok((writes, None));
            };
            let mut session = record.value.clone();
            let outcome = change(snapshot, &mut session)?;
            if outcome.is_some() && session != record.value {
                writes.put_if(&PREVIEW_SESSIONS, &key, record.version, &session)?;
            }
            Ok((writes, outcome))
        })
    }

    fn mutate_matching_session(
        &self,
        identity: &PreviewIdentity,
        generation: u64,
        phases: Option<&[PreviewPhase]>,
        change: impl Fn(&mut StoredPreviewSession),
    ) -> Result<()> {
        self.mutate_session(identity, |_, session| {
            let matches = session.generation == generation
                && phases.is_none_or(|phases| phases.contains(&session.phase));
            if matches {
                change(session);
            }
            Ok(matches.then_some(()))
        })?
        .ok_or_else(invalid_input)
    }

    fn replace_authorization(
        &self,
        identity: &PreviewIdentity,
        missing: fn() -> Error,
        authorize: impl Fn(&PreviewSettings) -> Result<Option<PreviewLocalAuthorization>>,
    ) -> Result<()> {
        valid_identity(identity)?;
        let key = identity_key(identity);
        self.durable().commit_optimistic(|snapshot| {
            let loaded = load_settings(snapshot, identity)?.ok_or_else(missing)?;
            let authorization = authorize(&loaded.settings)?;
            let mut stored = loaded.stored;
            stored.local_authorization_json = authorization.as_ref().map(encode).transpose()?;
            let mut writes = WriteSet::new();
            writes.put_if(&PREVIEW_SETTINGS, &key, loaded.version, &stored)?;
            Ok((writes, ()))
        })
    }

    pub fn put_preview_layers(
        &self,
        identity: PreviewIdentity,
        layers: Vec<PreviewProposalLayer>,
        proposal: PreviewProposal,
        expected_prior_digest: Option<String>,
    ) -> Result<()> {
        identity.validate().map_err(|_| invalid_input())?;
        proposal.validate().map_err(|_| invalid_input())?;
        if expected_prior_digest.as_deref().is_some_and(|digest| !valid_digest(digest)) {
            return Err(invalid_input());
        }
        resolve_preview_proposal(&layers, &ResolutionContext::default())
            .map_err(|_| invalid_input())?;
        if !layers.iter().any(|layer| layer.proposal == proposal) {
            return Err(invalid_input());
        }
        let proposal_sha256 = proposal.digest().map_err(|_| invalid_input())?;
        let key = identity_key(&identity);
        self.durable().commit_optimistic(|snapshot| {
            let current = load_settings(snapshot, &identity)?;
            if current.as_ref().map(|loaded| loaded.settings.proposal_sha256.as_str())
                != expected_prior_digest.as_deref()
            {
                return Err(Error::PreviewDraftStale);
            }
            let local_authorization = current
                .as_ref()
                .filter(|loaded| loaded.settings.proposal_sha256 == proposal_sha256)
                .and_then(|loaded| loaded.settings.local_authorization.clone());
            let stored = settings_record(
                &PreviewSettings {
                    identity: identity.clone(),
                    proposal: proposal.clone(),
                    proposal_sha256: proposal_sha256.clone(),
                    local_authorization,
                },
                &layers,
            )?;
            let version = current.map_or(RecordVersion::ABSENT, |loaded| loaded.version);
            let mut writes = WriteSet::new();
            writes.put_if(&PREVIEW_SETTINGS, &key, version, &stored)?;
            Ok((writes, ()))
        })
    }

    pub fn set_preview_authorization(
        &self,
        identity: PreviewIdentity,
        authorization: PreviewLocalAuthorization,
    ) -> Result<()> {
        self.replace_authorization(&identity, invalid_input, |settings| {
            authorization.validate(&settings.proposal).map_err(|_| invalid_input())?;
            Ok(Some(authorization.clone()))
        })
    }

    pub fn revoke_preview_authorization(&self, identity: PreviewIdentity) -> Result<()> {
        self.replace_authorization(&identity, invalid_input, |_| Ok(None))
    }

    pub fn approve_preview_proposal(
        &self,
        identity: PreviewIdentity,
        expected_proposal_digest: String,
    ) -> Result<()> {
        valid_identity(&identity)?;
        if !valid_digest(&expected_proposal_digest) {
            return Err(invalid_input());
        }
        self.replace_authorization(
            &identity,
            || Error::PreviewProposalStale,
            |settings| {
                if settings.proposal_sha256 != expected_proposal_digest {
                    return Err(Error::PreviewProposalStale);
                }
                Ok(Some(PreviewLocalAuthorization {
                    proposal_sha256: expected_proposal_digest.clone(),
                    secret_refs: Vec::new(),
                    allowed_requirements: Vec::new(),
                }))
            },
        )
    }

    pub fn get_preview_settings(
        &self,
        identity: PreviewIdentity,
    ) -> Result<Option<PreviewSettings>> {
        Ok(load_settings(&self.durable().snapshot()?, &identity)?.map(|loaded| loaded.settings))
    }

    pub fn get_preview_layers(
        &self,
        identity: PreviewIdentity,
    ) -> Result<Option<Vec<PreviewProposalLayer>>> {
        valid_identity(&identity)?;
        self.durable()
            .get(&PREVIEW_SETTINGS, &identity_key(&identity))?
            .map(|record| decode_layers(&record.value.layers_json))
            .transpose()
    }

    pub fn get_preview_session(&self, identity: PreviewIdentity) -> Result<Option<PreviewSession>> {
        Ok(self.get_durable_preview_session(identity)?.map(|record| record.session))
    }

    pub fn get_durable_preview_session(
        &self,
        identity: PreviewIdentity,
    ) -> Result<Option<DurablePreviewSession>> {
        valid_identity(&identity)?;
        self.durable()
            .get(&PREVIEW_SESSIONS, &identity_key(&identity))?
            .map(|record| record.value.durable())
            .transpose()
    }

    pub fn get_durable_preview_session_by_id(
        &self,
        session_id: String,
    ) -> Result<Option<DurablePreviewSession>> {
        let mut matches = all_sessions(&self.durable().snapshot()?)?
            .into_iter()
            .filter(|(_, record)| record.value.session_id.as_deref() == Some(session_id.as_str()));
        let first = matches.next();
        if matches.next().is_some() {
            return Err(corrupt(PREVIEW_SESSIONS.name()));
        }
        first.map(|(_, record)| record.value.durable()).transpose()
    }

    pub fn list_preview_sessions_for_recovery(&self) -> Result<Vec<DurablePreviewSession>> {
        let snapshot = self.durable().snapshot()?;
        let vms = vm_generations(&snapshot)?;
        all_sessions(&snapshot)?
            .into_iter()
            .filter(|(key, record)| {
                let session = &record.value;
                session.phase != PreviewPhase::Stopped
                    || session.cleanup_error
                    || session.workspace.is_some()
                    || session.snapshot_path.is_some()
                    || vms.contains_key(key)
            })
            .map(|(_, record)| record.value.durable())
            .collect()
    }

    pub fn request_preview_stop(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        owner_process_identity: String,
    ) -> Result<bool> {
        Ok(self
            .mutate_session(&identity, |_, session| {
                let stoppable = session.generation == generation
                    && session.owner_process_identity.as_deref()
                        == Some(owner_process_identity.as_str())
                    && session.phase != PreviewPhase::Stopped
                    && (session.phase != PreviewPhase::Failed || session.cleanup_error);
                if stoppable {
                    session.stop_requested = true;
                }
                Ok(stoppable.then_some(()))
            })?
            .is_some())
    }

    pub fn set_preview_session_repository_path(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        repository_path: String,
    ) -> Result<()> {
        if !Path::new(&repository_path).is_absolute() {
            return Err(invalid_input());
        }
        self.mutate_matching_session(&identity, generation, None, |session| {
            session.repository_path = Some(repository_path.clone());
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
        let entry = StoredPreviewMappingEntry {
            generation,
            source_prefix,
            adapter_json: encode(&adapter)?,
            changed_paths_json: encode(&changed_paths)?,
        };
        let key = identity_key(&identity);
        self.durable().commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            let Some(session) = snapshot.get(&PREVIEW_SESSIONS, &key)? else {
                return Ok((writes, false));
            };
            if session.value.generation != generation || !is_active(session.value.phase) {
                return Ok((writes, false));
            }
            writes.put_if(&PREVIEW_SESSIONS, &key, session.version, &session.value)?;
            writes.put(&PREVIEW_MAPPINGS, &key, &entry)?;
            Ok((writes, true))
        })
    }

    pub fn clear_preview_mapping(&self, identity: PreviewIdentity, generation: u64) -> Result<()> {
        valid_identity(&identity)?;
        let key = identity_key(&identity);
        self.durable().commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            if let Some(record) = snapshot.get(&PREVIEW_MAPPINGS, &key)?
                && record.value.generation == generation
            {
                writes.delete_if(&PREVIEW_MAPPINGS, &key, record.version)?;
            }
            Ok((writes, ()))
        })
    }

    pub fn read_preview_mapping(
        &self,
        repository_identity: String,
    ) -> Result<Vec<StoredPreviewMapping>> {
        let snapshot = self.durable().snapshot()?;
        let table = PREVIEW_MAPPINGS.name();
        let mut sessions =
            snapshot.scan_prefix(&PREVIEW_SESSIONS, &repository_key(&repository_identity))?;
        sessions.sort_by_key(|(_, record)| {
            let identity = &record.value.identity;
            (
                !is_active(record.value.phase),
                identity.pull_request_id.clone(),
                identity.revision.clone(),
            )
        });
        sessions.truncate(MAPPING_QUERY_LIMIT);
        let active = sessions.iter().filter(|(_, record)| is_active(record.value.phase)).count();
        if active > MAX_MAPPING_SESSIONS {
            return Err(corrupt(table));
        }
        sessions
            .into_iter()
            .map(|(key, record)| {
                let session = record.value;
                if session.generation == 0 {
                    return Err(corrupt(table));
                }
                let mapping = snapshot
                    .get(&PREVIEW_MAPPINGS, &key)?
                    .map(|mapping| mapping.value)
                    .filter(|mapping| mapping.generation == session.generation);
                let (adapter, changed_paths) = match &mapping {
                    Some(mapping) => (
                        Some(decode(&mapping.adapter_json, table)?),
                        decode::<Option<Vec<String>>>(&mapping.changed_paths_json, table)?,
                    ),
                    None => (None, None),
                };
                Ok(StoredPreviewMapping {
                    identity: session.identity,
                    generation: session.generation,
                    phase: session.phase,
                    worktree_path: session.workspace.map(|workspace| workspace.path),
                    source_prefix: mapping.map(|mapping| mapping.source_prefix),
                    adapter,
                    changed_paths,
                })
            })
            .collect()
    }

    fn begin_session(
        &self,
        identity: PreviewIdentity,
        owner_process_identity: Option<String>,
        capacity: Option<usize>,
    ) -> Result<Option<PreviewSession>> {
        valid_identity(&identity)?;
        let key = identity_key(&identity);
        self.durable().commit_optimistic(|snapshot| {
            let vms = vm_generations(snapshot)?;
            if let Some(capacity) = capacity {
                let occupied = all_sessions(snapshot)?
                    .iter()
                    .filter(|(key, record)| {
                        !is_terminal(record.value.phase) || vms.contains_key(key)
                    })
                    .count();
                if occupied >= capacity {
                    return Ok((WriteSet::new(), None));
                }
            }
            let settings = load_settings(snapshot, &identity)?.ok_or_else(invalid_input)?;
            if settings.settings.local_authorization.is_none() {
                return Err(invalid_input());
            }
            let prior = snapshot.get(&PREVIEW_SESSIONS, &key)?;
            let (version, generation, preserved) = match prior {
                Some(prior) => {
                    let session = &prior.value;
                    let restartable = session.phase == PreviewPhase::Stopped
                        || session.phase == PreviewPhase::Failed
                            && !session.cleanup_error
                            && session.owner_process_identity.as_deref().is_none_or(|owner| {
                                Some(owner) == owner_process_identity.as_deref()
                            })
                            && session.workspace.is_none()
                            && session.snapshot_path.is_none()
                            && vms.get(&key) != Some(&session.generation);
                    if !restartable {
                        return Err(invalid_input());
                    }
                    let generation = session.generation.checked_add(1).ok_or_else(invalid_input)?;
                    (prior.version, generation, Some(prior.value))
                }
                None => (RecordVersion::ABSENT, INITIAL_GENERATION, None),
            };
            let stored = StoredPreviewSession {
                generation,
                phase: PreviewPhase::Preparing,
                owner_process_identity: owner_process_identity.clone(),
                repository_path: preserved.as_ref().and_then(|prior| prior.repository_path.clone()),
                workspace: preserved.as_ref().and_then(|prior| prior.workspace.clone()),
                snapshot_path: preserved.and_then(|prior| prior.snapshot_path),
                ..StoredPreviewSession::empty(identity.clone())
            };
            let guard = RecordKey::new();
            let mut writes = WriteSet::new();
            writes.put_if(&PREVIEW_SESSIONS, &key, version, &stored)?;
            writes.put_if(
                &PREVIEW_CAPACITY_GUARD,
                &guard,
                snapshot.version(&PREVIEW_CAPACITY_GUARD, &guard)?,
                &(),
            )?;
            Ok((writes, Some(stored.to_session())))
        })
    }

    #[cfg(feature = "test-support")]
    pub fn begin_preview_session(&self, identity: PreviewIdentity) -> Result<PreviewSession> {
        self.begin_session(identity, None, None)?.ok_or_else(invalid_input)
    }

    #[cfg(feature = "test-support")]
    pub fn seed_preview_session(
        &self,
        identity: PreviewIdentity,
        phase: PreviewPhase,
        workspace_path: Option<String>,
    ) -> Result<()> {
        valid_identity(&identity)?;
        let connection = if is_active(phase) {
            PreviewConnection::Connected
        } else {
            PreviewConnection::Disconnected
        };
        let stored = StoredPreviewSession {
            generation: INITIAL_GENERATION,
            phase,
            connection,
            workspace: workspace_path.map(|path| StoredPreviewWorkspace {
                common_path: path.clone(),
                name: path.clone(),
                path,
            }),
            ..StoredPreviewSession::empty(identity.clone())
        };
        self.durable().put(&PREVIEW_SESSIONS, &identity_key(&identity), &stored)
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
        if self.pull_request_is_current(&identity)? != Some(true) {
            return Ok(None);
        }
        self.begin_session(identity, owner_process_identity, None)
    }

    pub fn begin_preview_session_with_capacity(
        &self,
        identity: PreviewIdentity,
        owner_process_identity: String,
        capacity: usize,
    ) -> Result<PreviewStartOutcome> {
        valid_identity(&identity)?;
        if self.pull_request_is_current(&identity)? != Some(true) {
            return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Revision));
        }
        Ok(match self.begin_session(identity, Some(owner_process_identity), Some(capacity))? {
            Some(session) => PreviewStartOutcome::Session(session),
            None => PreviewStartOutcome::Unavailable(PreviewUnavailable::Capacity),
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
        valid_identity(&identity)?;
        if phase == PreviewPhase::Starting
            && self.pull_request_is_current(&identity)? == Some(false)
        {
            return Err(Error::Validation { reason: REVISION_STALE.to_owned() });
        }
        self.mutate_session(&identity, |_, stored| {
            if stored.generation != generation {
                return Err(invalid_input());
            }
            let mut session = stored.to_session();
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
            stored.apply(session.clone());
            if phase == PreviewPhase::Stopping {
                stored.stop_requested = false;
            }
            Ok(Some(session))
        })?
        .ok_or_else(session_missing)
    }

    pub fn set_preview_endpoint(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        endpoint: String,
    ) -> Result<()> {
        if !valid_endpoint(&endpoint) {
            return Err(invalid_input());
        }
        self.mutate_matching_session(
            &identity,
            generation,
            Some(&[PreviewPhase::Running, PreviewPhase::Ready]),
            |session| session.endpoint = Some(endpoint.clone()),
        )
    }

    pub fn set_preview_connection(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        next: PreviewConnection,
    ) -> Result<PreviewSession> {
        self.mutate_session(&identity, |_, stored| {
            if stored.generation != generation {
                return Err(invalid_input());
            }
            let mut session = stored.to_session();
            session.reconnect(next).map_err(|_| invalid_input())?;
            stored.apply(session.clone());
            Ok(Some(session))
        })?
        .ok_or_else(session_missing)
    }

    pub fn record_preview_workspace(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        common_path: String,
        name: String,
        path: String,
    ) -> Result<()> {
        self.mutate_matching_session(
            &identity,
            generation,
            Some(&[PreviewPhase::Preparing, PreviewPhase::Stopping]),
            |session| {
                session.workspace = Some(StoredPreviewWorkspace {
                    common_path: common_path.clone(),
                    name: name.clone(),
                    path: path.clone(),
                });
            },
        )
    }

    pub fn record_preview_snapshot(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        path: String,
    ) -> Result<()> {
        self.mutate_matching_session(
            &identity,
            generation,
            Some(&[PreviewPhase::Preparing, PreviewPhase::Stopping]),
            |session| session.snapshot_path = Some(path.clone()),
        )
    }

    pub fn clear_preview_snapshot(&self, identity: PreviewIdentity, generation: u64) -> Result<()> {
        self.mutate_matching_session(&identity, generation, None, |session| {
            session.snapshot_path = None;
        })
    }

    pub fn clear_preview_workspace(
        &self,
        identity: PreviewIdentity,
        generation: u64,
    ) -> Result<()> {
        self.mutate_matching_session(&identity, generation, None, |session| {
            session.workspace = None;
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
        let key = identity_key(&identity);
        self.durable().commit_optimistic(|snapshot| {
            let record = snapshot.get(&PREVIEW_SESSIONS, &key)?.ok_or_else(invalid_input)?;
            if record.value.generation != generation
                || record.value.phase != PreviewPhase::Starting
                || snapshot.get(&PREVIEW_VM_OWNERSHIP, &key)?.is_some()
            {
                return Err(invalid_input());
            }
            let vm = StoredPreviewVm {
                identity: identity.clone(),
                generation,
                session_id: session_id.clone(),
                share_path: share_path.clone(),
                scratch_path: scratch_path.clone(),
                liveness: GuestLiveness::Unknown,
                owner_process_identity: record.value.owner_process_identity.clone(),
            };
            let mut session = record.value;
            session.session_id = Some(session_id.clone());
            let mut writes = WriteSet::new();
            writes.put_if(&PREVIEW_VM_OWNERSHIP, &key, RecordVersion::ABSENT, &vm)?;
            writes.put_if(&PREVIEW_SESSIONS, &key, record.version, &session)?;
            Ok((writes, ()))
        })
    }

    fn update_vm(
        &self,
        identity: &PreviewIdentity,
        generation: u64,
        change: impl Fn(&mut StoredPreviewVm) -> bool,
    ) -> Result<bool> {
        valid_identity(identity)?;
        let key = identity_key(identity);
        self.durable().commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            let Some(record) = snapshot.get(&PREVIEW_VM_OWNERSHIP, &key)? else {
                return Ok((writes, false));
            };
            let mut vm = record.value;
            let changed = vm.generation == generation && change(&mut vm);
            if changed {
                writes.put_if(&PREVIEW_VM_OWNERSHIP, &key, record.version, &vm)?;
            }
            Ok((writes, changed))
        })
    }

    pub fn record_preview_vm_liveness(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        session_id: String,
        liveness: GuestLiveness,
    ) -> Result<()> {
        let updated = self.update_vm(&identity, generation, |vm| {
            let owned = vm.session_id == session_id;
            if owned {
                vm.liveness = liveness.clone();
            }
            owned
        })?;
        updated.then_some(()).ok_or_else(invalid_input)
    }

    pub fn confirm_preview_vm_stopped(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        at: u64,
    ) -> Result<()> {
        self.update_vm(&identity, generation, |vm| {
            vm.liveness = GuestLiveness::ConfirmedStopped(at);
            true
        })
        .map(drop)
    }

    pub fn list_preview_recovery_vms(&self) -> Result<Vec<PreviewRecoveryVm>> {
        self.durable()
            .scan(&PREVIEW_VM_OWNERSHIP)?
            .into_iter()
            .map(|(_, record)| {
                let vm = record.value;
                valid_identity(&vm.identity)?;
                Ok(PreviewRecoveryVm {
                    identity: vm.identity,
                    generation: vm.generation,
                    session_id: vm.session_id,
                    share_path: vm.share_path,
                    scratch_path: vm.scratch_path,
                    liveness: vm.liveness,
                    owner_process_identity: vm.owner_process_identity,
                })
            })
            .collect()
    }

    pub fn clear_preview_vm(&self, identity: PreviewIdentity, generation: u64) -> Result<()> {
        valid_identity(&identity)?;
        let key = identity_key(&identity);
        self.durable().commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            if let Some(record) = snapshot.get(&PREVIEW_VM_OWNERSHIP, &key)?
                && record.value.generation == generation
            {
                writes.delete_if(&PREVIEW_VM_OWNERSHIP, &key, record.version)?;
            }
            Ok((writes, ()))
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
        let key = identity_key(&identity);
        self.durable().commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            let Some(record) = snapshot.get(&PREVIEW_SESSIONS, &key)? else {
                return Ok((writes, false));
            };
            if record.value.generation != generation
                || record.value.owner_process_identity != previous_owner
            {
                return Ok((writes, false));
            }
            if let Some(vm) = snapshot.get(&PREVIEW_VM_OWNERSHIP, &key)?
                && vm.value.generation == generation
            {
                if vm.value.owner_process_identity != previous_owner {
                    return Err(invalid_input());
                }
                let mut claimed = vm.value;
                claimed.owner_process_identity = Some(next_owner.clone());
                writes.put_if(&PREVIEW_VM_OWNERSHIP, &key, vm.version, &claimed)?;
            }
            let mut session = record.value;
            session.owner_process_identity = Some(next_owner.clone());
            writes.put_if(&PREVIEW_SESSIONS, &key, record.version, &session)?;
            Ok((writes, true))
        })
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
        i64::try_from(next_total).map_err(|_| invalid_input())?;
        self.mutate_session(&identity, |_, session| {
            if session.generation != generation {
                return Err(invalid_input());
            }
            let prior_total = session.dropped_log_bytes.saturating_add(session.logs.len() as u64);
            let newer = prior_total < next_total
                || prior_total == next_total && session.dropped_log_bytes <= dropped_log_bytes;
            if newer {
                session.logs = logs.clone();
                session.dropped_log_bytes = dropped_log_bytes;
            }
            Ok(Some(()))
        })?
        .ok_or_else(invalid_input)
    }

    pub fn finish_preview_session_recovery(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        owner_process_identity: String,
    ) -> Result<bool> {
        let key = identity_key(&identity);
        Ok(self
            .mutate_session(&identity, |snapshot, session| {
                let vm = snapshot.get(&PREVIEW_VM_OWNERSHIP, &key)?;
                let recoverable = session.generation == generation
                    && session.owner_process_identity.as_deref()
                        == Some(owner_process_identity.as_str())
                    && session.workspace.is_none()
                    && session.snapshot_path.is_none()
                    && vm.is_none_or(|vm| vm.value.generation != generation);
                if recoverable {
                    if session.phase != PreviewPhase::Failed {
                        session.phase = PreviewPhase::Stopped;
                        session.stop_reason = Some(PreviewStopReason::Restarted);
                    }
                    session.connection = PreviewConnection::Disconnected;
                    session.cleanup_error = false;
                    session.owner_process_identity = None;
                }
                Ok(recoverable.then_some(()))
            })?
            .is_some())
    }

    pub fn list_preview_recovery_snapshots(&self) -> Result<Vec<PreviewRecoverySnapshot>> {
        all_sessions(&self.durable().snapshot()?)?
            .into_iter()
            .filter_map(|(_, record)| {
                let session = record.value;
                session.snapshot_path.map(|path| (session.identity, session.generation, path))
            })
            .map(|(identity, generation, path)| {
                valid_identity(&identity)?;
                Ok(PreviewRecoverySnapshot { identity, generation, path })
            })
            .collect()
    }

    pub fn list_preview_recovery_workspaces(&self) -> Result<Vec<PreviewRecoveryWorkspace>> {
        all_sessions(&self.durable().snapshot()?)?
            .into_iter()
            .filter_map(|(_, record)| {
                let session = record.value;
                session.workspace.map(|workspace| (session.identity, session.generation, workspace))
            })
            .map(|(identity, generation, workspace)| {
                valid_identity(&identity)?;
                Ok(PreviewRecoveryWorkspace {
                    identity,
                    generation,
                    common_path: workspace.common_path,
                    name: workspace.name,
                    path: workspace.path,
                })
            })
            .collect()
    }

    pub fn recover_preview_sessions(&self) -> Result<usize> {
        self.durable().commit_optimistic(|snapshot| {
            let vms = vm_generations(snapshot)?;
            let mut writes = WriteSet::new();
            let mut recovered = 0;
            for (key, record) in all_sessions(snapshot)? {
                let session = &record.value;
                if is_terminal(session.phase)
                    || session.workspace.is_some()
                    || session.snapshot_path.is_some()
                    || session.owner_process_identity.is_some()
                    || vms.get(&key) == Some(&session.generation)
                {
                    continue;
                }
                let mut stopped = record.value.clone();
                stopped.phase = PreviewPhase::Stopped;
                stopped.connection = PreviewConnection::Disconnected;
                stopped.stop_reason = Some(PreviewStopReason::Restarted);
                stopped.cleanup_error = true;
                writes.put_if(&PREVIEW_SESSIONS, &key, record.version, &stopped)?;
                recovered += 1;
            }
            Ok((writes, recovered))
        })
    }
}
