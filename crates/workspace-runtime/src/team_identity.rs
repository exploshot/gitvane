use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::time::UNIX_EPOCH;

use crate::repository_scope::{RepositoryAdmission, repository_identity_from_directory};

use serde::Serialize;
use shared_errors::{Error, Result, TeamDocumentRejection};
use store::{DurableGrantee, ReboundTeamDocuments, SqlStore, TeamLogHead};
use team_docs::{AttributedGraph, ChangeId, DeviceId, DeviceKey, KeyVault, SignedChange, rejected};

pub const LOCAL_DEVICE_ACCOUNT: &str = "local-device";
const LOCAL_PEER: u64 = 1;
const MAX_CHANGE_BYTES: usize = 1 << 20;
const CREATION_TIME_OPERATION: &str = "repository_creation_time";
const CREATION_TIME_REQUIRED: &str =
    "team trust needs the creation time of the repository folder to tell it from a deleted one";
const CHECKOUT_UNREACHABLE: &str = "a granted checkout could not be opened";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeviceIdentity {
    pub device_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TrustedDevices {
    pub local: String,
    pub trusted: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChangeSummary {
    pub id: String,
    pub device: String,
    pub agent: Option<String>,
    pub operations: usize,
    pub reverts: Option<String>,
    pub reverted: bool,
}

impl ChangeSummary {
    fn of(change: &SignedChange, reverted: bool) -> Self {
        Self {
            id: change.id().to_hex(),
            device: change.attribution.device.to_hex(),
            agent: change.attribution.agent.clone(),
            operations: change.ops.len(),
            reverts: change.reverts.map(|id| id.to_hex()),
            reverted,
        }
    }
}

pub fn trust_scope(store: &SqlStore, common: &Path) -> Result<String> {
    recognise(store, RepositoryMark::of(common)?)
}

pub(crate) struct RepositoryMark {
    repository: String,
    created_ns: Option<u64>,
}

impl RepositoryMark {
    pub(crate) fn of(common: &Path) -> Result<Self> {
        let repository = repository_identity_from_directory(common)?.as_str().to_owned();
        Ok(Self { repository, created_ns: reusable_inode_creation(common)? })
    }
}

pub(crate) fn recognise(store: &SqlStore, mark: RepositoryMark) -> Result<String> {
    let RepositoryMark { repository, created_ns } = mark;
    if let Some(created_ns) = created_ns {
        store::recognise_team_repository(store, &repository, created_ns)?;
    }
    Ok(repository)
}

pub fn trust_scope_at(store: &SqlStore, path: &str) -> Result<String> {
    trust_scope(store, git_engine::repository_metadata(path)?.common())
}

fn reusable_inode_creation(common: &Path) -> Result<Option<u64>> {
    if cfg!(target_os = "macos") {
        return Ok(None);
    }
    let unknown = |detail: String| Error::Repo {
        operation: CREATION_TIME_OPERATION,
        path: Some(common.to_path_buf()),
        detail: format!("{CREATION_TIME_REQUIRED}: {detail}"),
    };
    let created = std::fs::metadata(common)
        .and_then(|metadata| metadata.created())
        .map_err(|error| unknown(error.to_string()))?;
    let age = created.duration_since(UNIX_EPOCH).map_err(|error| unknown(error.to_string()))?;
    u64::try_from(age.as_nanos()).map(Some).map_err(|error| unknown(error.to_string()))
}

fn document_trust_scope(store: &SqlStore, document: &str) -> Result<String> {
    store::team_document_repository(store, document)?
        .ok_or_else(|| rejected(TeamDocumentRejection::UnknownDocument))
}

pub fn local_device_key(
    store: &SqlStore,
    vault: &dyn KeyVault,
    repository: &str,
) -> Result<DeviceKey> {
    let key = local_device(vault)?;
    store::trust_device(store, repository, &key.device_id().to_hex())?;
    Ok(key)
}

pub fn local_device(vault: &dyn KeyVault) -> Result<DeviceKey> {
    Ok(DeviceKey::load_or_create_marked(vault)?.0)
}

pub fn device_identity(vault: &dyn KeyVault) -> Result<DeviceIdentity> {
    Ok(DeviceIdentity { device_id: local_device(vault)?.device_id().to_hex() })
}

pub fn trusted_devices(
    store: &SqlStore,
    vault: &dyn KeyVault,
    admission: &RepositoryAdmission,
) -> Result<TrustedDevices> {
    let local = device_identity(vault)?.device_id;
    Ok(TrustedDevices {
        local,
        trusted: store::list_trusted_devices(store, &trust_scope(store, admission.common())?)?,
    })
}

pub fn trust(store: &SqlStore, admission: &RepositoryAdmission, device_hex: &str) -> Result<()> {
    store::trust_device(
        store,
        &trust_scope(store, admission.common())?,
        &DeviceId::from_hex(device_hex)?.to_hex(),
    )
}

pub fn untrust(
    store: &SqlStore,
    vault: &dyn KeyVault,
    admission: &RepositoryAdmission,
    device_hex: &str,
) -> Result<bool> {
    let device = DeviceId::from_hex(device_hex)?.to_hex();
    if let Some(key) = DeviceKey::load_existing(vault)?
        && key.device_id().to_hex() == device
    {
        return Err(Error::TeamDocumentDevice {
            device,
            reason: TeamDocumentRejection::LocalDeviceUntrust,
        });
    }
    store::untrust_device(store, &trust_scope(store, admission.common())?, &device)
}

pub fn trusted_device_set(store: &SqlStore, repository: &str) -> Result<HashSet<DeviceId>> {
    store::list_trusted_devices(store, repository)?
        .iter()
        .map(|hex| DeviceId::from_hex(hex))
        .collect()
}

fn load_log(store: &SqlStore, document: &str) -> Result<(AttributedGraph, TeamLogHead)> {
    let repository = document_trust_scope(store, document)?;
    let mut graph =
        AttributedGraph::new(document, LOCAL_PEER, trusted_device_set(store, &repository)?)?;
    let log = store::read_team_log(store, document)?;
    for bytes in log.changes {
        if bytes.len() > MAX_CHANGE_BYTES {
            return Err(rejected(TeamDocumentRejection::TooLarge));
        }
        let change: SignedChange =
            serde_json::from_slice(&bytes).map_err(|_| rejected(TeamDocumentRejection::Decode))?;
        graph.replay(change)?;
    }
    Ok((graph, log.head))
}

fn encode_change(change: &SignedChange) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(change).map_err(|_| rejected(TeamDocumentRejection::Encode))?;
    if bytes.len() > MAX_CHANGE_BYTES {
        return Err(rejected(TeamDocumentRejection::TooLarge));
    }
    Ok(bytes)
}

pub fn create_graph_document(
    store: &SqlStore,
    vault: &dyn KeyVault,
    admission: &RepositoryAdmission,
    document: &str,
) -> Result<ChangeSummary> {
    git_engine::validated_team_document_identifier(document)?;
    let repository = trust_scope(store, admission.common())?;
    let key = local_device_key(store, vault, &repository)?;
    let change = SignedChange::sign(&key, document, None, Vec::new(), None)?;
    AttributedGraph::new(document, LOCAL_PEER, trusted_device_set(store, &repository)?)?
        .apply(change.clone())?;
    store::create_team_document(
        store,
        document,
        &repository,
        &change.id().to_hex(),
        &encode_change(&change)?,
    )?;
    Ok(ChangeSummary::of(&change, false))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebindPlan {
    holder: String,
    pub repository: String,
    pub unreachable: Vec<String>,
    pub documents: usize,
    pub trusted_devices: usize,
}

pub fn rebind_plan(
    store: &SqlStore,
    admission: &RepositoryAdmission,
    document: &str,
) -> Result<Option<RebindPlan>> {
    let scope = trust_scope(store, admission.common())?;
    let holder = document_trust_scope(store, document)?;
    if holder == scope {
        return Ok(None);
    }
    Ok(Some(RebindPlan {
        repository: admission.canonical().display().to_string(),
        unreachable: unreachable_checkouts(store, &holder)?,
        documents: store::list_team_documents_of(store, &holder)?.len(),
        trusted_devices: store::list_trusted_devices(store, &holder)?.len(),
        holder,
    }))
}

pub fn rebind_documents(
    store: &SqlStore,
    admission: &RepositoryAdmission,
    confirmed: &RebindPlan,
) -> Result<ReboundTeamDocuments> {
    unreachable_checkouts(store, &confirmed.holder)?;
    store::rebind_team_documents(store, &confirmed.holder, &trust_scope(store, admission.common())?)
}

fn unreachable_checkouts(store: &SqlStore, holder: &str) -> Result<Vec<String>> {
    let mut unreachable = BTreeSet::new();
    for grantee in [DurableGrantee::Gui, DurableGrantee::Cli] {
        let load = store::load_authorized_repositories(store, grantee)?;
        unreachable.extend(load.recoveries.iter().map(ToString::to_string));
        for grant in load.grants {
            match trust_scope_at(store, &grant.canonical_path) {
                Ok(scope) if scope == holder => {
                    return Err(rejected(TeamDocumentRejection::OwnedElsewhere));
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::debug!(%error, path = grant.canonical_path, "{CHECKOUT_UNREACHABLE}");
                    unreachable.insert(grant.canonical_path);
                }
            }
        }
    }
    Ok(unreachable.into_iter().collect())
}

fn persist_change(store: &SqlStore, change: &SignedChange, head: TeamLogHead) -> Result<()> {
    let bytes = encode_change(change)?;
    store::append_team_change_after(store, &change.document, &change.id().to_hex(), &bytes, head)
}

pub fn list_changes(store: &SqlStore, document: &str) -> Result<Vec<ChangeSummary>> {
    let (graph, _) = load_log(store, document)?;
    Ok(graph
        .changes()
        .map(|change| ChangeSummary::of(change, graph.is_reverted(change.id())))
        .collect())
}

pub fn revert_change(
    store: &SqlStore,
    vault: &dyn KeyVault,
    document: &str,
    change_hex: &str,
    agent: Option<String>,
) -> Result<ChangeSummary> {
    let target = ChangeId::from_hex(change_hex)?;
    let (mut graph, head) = load_log(store, document)?;
    let key = local_device_key(store, vault, &document_trust_scope(store, document)?)?;
    let change = graph.revert(&key, agent, target)?;
    persist_change(store, &change, head)?;
    Ok(ChangeSummary::of(&change, graph.is_reverted(change.id())))
}
