use std::collections::HashSet;

use crate::repository_scope::{RepositoryAdmission, repository_identity_from_directory};

use serde::Serialize;
use shared_errors::{Error, Result, TeamDocumentRejection, is_repository_unavailable_code};
use store::{DurableGrantee, SqlStore, TeamLogHead};
use team_docs::{AttributedGraph, ChangeId, DeviceId, DeviceKey, KeyVault, SignedChange, rejected};

pub const LOCAL_DEVICE_ACCOUNT: &str = "local-device";
const LOCAL_PEER: u64 = 1;
const MAX_CHANGE_BYTES: usize = 1 << 20;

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

pub fn trust_scope(admission: &RepositoryAdmission) -> Result<String> {
    Ok(repository_identity_from_directory(admission.common())?.as_str().to_owned())
}

pub fn trust_scope_at(path: &str) -> Result<String> {
    let metadata = git_engine::repository_metadata(path)?;
    Ok(repository_identity_from_directory(metadata.common())?.as_str().to_owned())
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
        trusted: store::list_trusted_devices(store, &trust_scope(admission)?)?,
    })
}

pub fn trust(store: &SqlStore, admission: &RepositoryAdmission, device_hex: &str) -> Result<()> {
    store::trust_device(store, &trust_scope(admission)?, &DeviceId::from_hex(device_hex)?.to_hex())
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
    store::untrust_device(store, &trust_scope(admission)?, &device)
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
    let repository = repository_identity_from_directory(admission.common())?;
    let key = local_device_key(store, vault, repository.as_str())?;
    let change = SignedChange::sign(&key, document, None, Vec::new(), None)?;
    AttributedGraph::new(document, LOCAL_PEER, trusted_device_set(store, repository.as_str())?)?
        .apply(change.clone())?;
    store::create_team_document(
        store,
        document,
        repository.as_str(),
        &change.id().to_hex(),
        &encode_change(&change)?,
    )?;
    Ok(ChangeSummary::of(&change, false))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReboundDocuments {
    pub documents: Vec<String>,
}

pub fn rebind_documents(
    store: &SqlStore,
    admission: &RepositoryAdmission,
    document: &str,
) -> Result<ReboundDocuments> {
    let holder = document_trust_scope(store, document)?;
    let repository = trust_scope(admission)?;
    if holder == repository {
        return Ok(ReboundDocuments { documents: Vec::new() });
    }
    if granted_repository_is_present(store, &holder)? {
        return Err(rejected(TeamDocumentRejection::OwnedElsewhere));
    }
    Ok(ReboundDocuments { documents: store::rebind_team_documents(store, &holder, &repository)? })
}

fn granted_repository_is_present(store: &SqlStore, holder: &str) -> Result<bool> {
    for grantee in [DurableGrantee::Gui, DurableGrantee::Cli] {
        for grant in store::load_authorized_repositories(store, grantee)?.grants {
            match trust_scope_at(&grant.canonical_path) {
                Ok(scope) if scope == holder => return Ok(true),
                Ok(_) => {}
                Err(error) if is_repository_unavailable_code(error.code()) => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(false)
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
