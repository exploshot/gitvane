use std::collections::HashSet;

use crate::repository_scope::{RepositoryAdmission, repository_identity_from_directory};

use serde::Serialize;
use shared_errors::{Error, Result, TeamDocumentRejection};
use store::{SqlStore, TeamLogHead};
use team_docs::{
    AttributedGraph, ChangeId, DeviceId, DeviceKey, GraphOp, KeyVault, SignedChange, rejected,
};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeEdit {
    Link,
    Unlink,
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

fn document_trust_scope(store: &SqlStore, document: &str) -> Result<String> {
    store::team_document_repository(store, document)?
        .ok_or_else(|| rejected(TeamDocumentRejection::UnknownDocument))
}

fn require_trusted_local(store: &SqlStore, repository: &str, key: DeviceKey) -> Result<DeviceKey> {
    let local = key.device_id().to_hex();
    if store::list_trusted_devices(store, repository)?.contains(&local) {
        Ok(key)
    } else {
        Err(Error::TeamDocumentDevice {
            device: local,
            reason: TeamDocumentRejection::LocalDeviceNotTrusted,
        })
    }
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

pub fn existing_local_device_key(
    store: &SqlStore,
    vault: &dyn KeyVault,
    repository: &str,
) -> Result<DeviceKey> {
    let key = DeviceKey::load_existing(vault)?
        .ok_or_else(|| rejected(TeamDocumentRejection::KeyUnavailable))?;
    require_trusted_local(store, repository, key)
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

pub struct EdgeEditRequest<'a> {
    pub repository: &'a str,
    pub document: &'a str,
    pub from: &'a str,
    pub to: &'a str,
    pub agent: Option<String>,
    pub edit: EdgeEdit,
}

pub fn edit_existing_document_edge(
    store: &SqlStore,
    vault: &dyn KeyVault,
    request: EdgeEditRequest<'_>,
) -> Result<ChangeSummary> {
    let EdgeEditRequest { repository, document, from, to, agent, edit } = request;
    if store::team_document_repository(store, document)?.as_deref() != Some(repository) {
        return Err(rejected(TeamDocumentRejection::OutsideRunScope));
    }
    let (graph, head) = load_log(store, document)?;
    if graph.changes().next().is_none() {
        return Err(rejected(TeamDocumentRejection::UnknownDocument));
    }
    let key = existing_local_device_key(store, vault, repository)?;
    let ops = edge_ops(&graph, from, to, edit)?;
    sign_and_persist(store, &key, graph, head, document, agent, ops)
}

fn edge_ops(graph: &AttributedGraph, from: &str, to: &str, edit: EdgeEdit) -> Result<Vec<GraphOp>> {
    match edit {
        EdgeEdit::Link => {
            let present = graph.document().nodes();
            let mut ops: Vec<GraphOp> = [from, to]
                .into_iter()
                .filter(|node| !present.iter().any(|existing| existing == node))
                .map(|node| GraphOp::AddNode(node.to_owned()))
                .collect();
            ops.push(GraphOp::AddEdge(from.to_owned(), to.to_owned()));
            Ok(ops)
        }
        EdgeEdit::Unlink => {
            if !graph
                .document()
                .edges()?
                .iter()
                .any(|(source, target)| source == from && target == to)
            {
                return Err(rejected(TeamDocumentRejection::UnknownEdge));
            }
            Ok(vec![GraphOp::RemoveEdge(from.to_owned(), to.to_owned())])
        }
    }
}

fn sign_and_persist(
    store: &SqlStore,
    key: &DeviceKey,
    mut graph: AttributedGraph,
    head: TeamLogHead,
    document: &str,
    agent: Option<String>,
    ops: Vec<GraphOp>,
) -> Result<ChangeSummary> {
    let change = SignedChange::sign(key, document, agent, ops, None)?;
    graph.apply(change.clone())?;
    persist_change(store, &change, head)?;
    Ok(ChangeSummary::of(&change, graph.is_reverted(change.id())))
}
