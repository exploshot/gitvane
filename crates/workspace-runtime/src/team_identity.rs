use std::collections::HashSet;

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

fn read_local_key(store: &SqlStore, vault: &dyn KeyVault) -> Result<DeviceKey> {
    let (key, created) = DeviceKey::load_or_create_marked(vault)?;
    if created {
        store::trust_device(store, &key.device_id().to_hex())?;
    }
    Ok(key)
}

pub fn local_device_key(store: &SqlStore, vault: &dyn KeyVault) -> Result<DeviceKey> {
    let key = read_local_key(store, vault)?;
    let local = key.device_id().to_hex();
    if store::list_trusted_devices(store)?.contains(&local) {
        Ok(key)
    } else {
        Err(Error::TeamDocumentDevice {
            device: local,
            reason: TeamDocumentRejection::LocalDeviceNotTrusted,
        })
    }
}

pub fn device_identity(store: &SqlStore, vault: &dyn KeyVault) -> Result<DeviceIdentity> {
    Ok(DeviceIdentity { device_id: read_local_key(store, vault)?.device_id().to_hex() })
}

pub fn trusted_devices(store: &SqlStore, vault: &dyn KeyVault) -> Result<TrustedDevices> {
    let local = device_identity(store, vault)?.device_id;
    Ok(TrustedDevices { local, trusted: store::list_trusted_devices(store)? })
}

pub fn trust(store: &SqlStore, device_hex: &str) -> Result<()> {
    store::trust_device(store, &DeviceId::from_hex(device_hex)?.to_hex())
}

pub fn untrust(store: &SqlStore, vault: &dyn KeyVault, device_hex: &str) -> Result<bool> {
    let device = DeviceId::from_hex(device_hex)?.to_hex();
    if let Some(key) = DeviceKey::load_existing(vault)?
        && key.device_id().to_hex() == device
    {
        return Err(Error::TeamDocumentDevice {
            device,
            reason: TeamDocumentRejection::LocalDeviceUntrust,
        });
    }
    store::untrust_device(store, &device)
}

pub fn trusted_device_set(store: &SqlStore) -> Result<HashSet<DeviceId>> {
    store::list_trusted_devices(store)?.iter().map(|hex| DeviceId::from_hex(hex)).collect()
}

fn load_log(store: &SqlStore, document: &str) -> Result<(AttributedGraph, TeamLogHead)> {
    let mut graph = AttributedGraph::new(document, LOCAL_PEER, trusted_device_set(store)?)?;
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

fn persist_change(store: &SqlStore, change: &SignedChange, head: TeamLogHead) -> Result<()> {
    let bytes = serde_json::to_vec(change).map_err(|_| rejected(TeamDocumentRejection::Encode))?;
    if bytes.len() > MAX_CHANGE_BYTES {
        return Err(rejected(TeamDocumentRejection::TooLarge));
    }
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
    let key = local_device_key(store, vault)?;
    let change = graph.revert(&key, agent, target)?;
    persist_change(store, &change, head)?;
    Ok(ChangeSummary::of(&change, graph.is_reverted(change.id())))
}

pub fn edit_edge(
    store: &SqlStore,
    vault: &dyn KeyVault,
    document: &str,
    from: &str,
    to: &str,
    agent: Option<String>,
    edit: EdgeEdit,
) -> Result<ChangeSummary> {
    let (mut graph, head) = load_log(store, document)?;
    let key = local_device_key(store, vault)?;
    let ops = match edit {
        EdgeEdit::Link => {
            let present = graph.document().nodes();
            let mut ops: Vec<GraphOp> = [from, to]
                .into_iter()
                .filter(|node| !present.iter().any(|existing| existing == node))
                .map(|node| GraphOp::AddNode(node.to_owned()))
                .collect();
            ops.push(GraphOp::AddEdge(from.to_owned(), to.to_owned()));
            ops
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
            vec![GraphOp::RemoveEdge(from.to_owned(), to.to_owned())]
        }
    };
    let change = SignedChange::sign(&key, document, agent, ops, None)?;
    graph.apply(change.clone())?;
    persist_change(store, &change, head)?;
    Ok(ChangeSummary::of(&change, graph.is_reverted(change.id())))
}
