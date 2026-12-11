use providers::device_key_vault::KeychainKeyVault;
use serde::Serialize;
use shared_errors::{Error, Result, TeamDocumentRejection};
use store::SqlStore;
use team_docs::{
    AttributedGraph, ChangeId, DeviceId, DeviceKey, GraphDocument, GraphOp, SignedChange,
};

const LOCAL_DEVICE_ACCOUNT: &str = "local-device";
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
    pub skipped: bool,
}

fn rejected(reason: TeamDocumentRejection) -> Error {
    Error::TeamDocument { reason }
}

fn local_vault() -> KeychainKeyVault {
    KeychainKeyVault::new(LOCAL_DEVICE_ACCOUNT)
}

fn summarize(graph: &AttributedGraph, change: &SignedChange) -> ChangeSummary {
    let id = change.id();
    ChangeSummary {
        id: id.to_hex(),
        device: change.attribution.device.to_hex(),
        agent: change.attribution.agent.clone(),
        operations: change.ops.len(),
        reverts: change.reverts.map(|target| target.to_hex()),
        reverted: graph.is_reverted(id),
        skipped: graph.is_skipped(id),
    }
}

fn read_local_key(store: &SqlStore) -> Result<DeviceKey> {
    let (key, created) = DeviceKey::load_or_create_marked(&local_vault())?;
    if created {
        store::trust_device(store, &key.device_id().to_hex())?;
    }
    Ok(key)
}

pub fn local_device_key(store: &SqlStore) -> Result<DeviceKey> {
    let key = read_local_key(store)?;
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

pub fn device_identity(store: &SqlStore) -> Result<DeviceIdentity> {
    Ok(DeviceIdentity { device_id: read_local_key(store)?.device_id().to_hex() })
}

pub fn trusted_devices(store: &SqlStore) -> Result<TrustedDevices> {
    let local = device_identity(store)?.device_id;
    Ok(TrustedDevices { local, trusted: store::list_trusted_devices(store)? })
}

pub fn trust(store: &SqlStore, device_hex: &str) -> Result<()> {
    store::trust_device(store, &DeviceId::from_hex(device_hex)?.to_hex())
}

pub fn untrust(store: &SqlStore, device_hex: &str) -> Result<bool> {
    let device = DeviceId::from_hex(device_hex)?.to_hex();
    if let Some(key) = DeviceKey::load_existing(&local_vault())?
        && key.device_id().to_hex() == device
    {
        return Err(Error::TeamDocumentDevice {
            device,
            reason: TeamDocumentRejection::LocalDeviceUntrust,
        });
    }
    store::untrust_device(store, &device)
}

pub fn load_graph(store: &SqlStore, document: &str) -> Result<AttributedGraph> {
    Ok(load_counted_graph(store, document)?.0)
}

fn load_counted_graph(store: &SqlStore, document: &str) -> Result<(AttributedGraph, usize)> {
    let trusted = store::list_trusted_devices(store)?
        .iter()
        .map(|hex| DeviceId::from_hex(hex))
        .collect::<Result<Vec<_>>>()?;
    let mut graph = AttributedGraph::new(document, LOCAL_PEER, trusted)?;
    let records = store::list_team_changes(store, document)?;
    let known_records = records.len();
    for bytes in records {
        if bytes.len() > MAX_CHANGE_BYTES {
            return Err(rejected(TeamDocumentRejection::TooLarge));
        }
        let change: SignedChange =
            serde_json::from_slice(&bytes).map_err(|_| rejected(TeamDocumentRejection::Decode))?;
        graph.replay(change)?;
    }
    Ok((graph, known_records))
}

fn persist_change(store: &SqlStore, change: &SignedChange, known_records: usize) -> Result<()> {
    let bytes = serde_json::to_vec(change).map_err(|_| rejected(TeamDocumentRejection::Encode))?;
    if bytes.len() > MAX_CHANGE_BYTES {
        return Err(rejected(TeamDocumentRejection::TooLarge));
    }
    store::append_team_change_after(
        store,
        &change.document,
        &change.id().to_hex(),
        &bytes,
        known_records,
    )
}

pub fn list_changes(store: &SqlStore, document: &str) -> Result<Vec<ChangeSummary>> {
    let graph = load_graph(store, document)?;
    Ok(graph.changes().map(|change| summarize(&graph, change)).collect())
}

pub fn revert_change(
    store: &SqlStore,
    document: &str,
    change_hex: &str,
    agent: Option<String>,
) -> Result<ChangeSummary> {
    let target = ChangeId::from_hex(change_hex)?;
    let (mut graph, known_records) = load_counted_graph(store, document)?;
    let key = local_device_key(store)?;
    let change = graph.revert(&key, agent, target)?;
    persist_change(store, &change, known_records)?;
    Ok(summarize(&graph, &change))
}

fn record_edit(
    store: &SqlStore,
    document: &str,
    agent: Option<String>,
    plan: impl FnOnce(&GraphDocument) -> Result<Vec<GraphOp>>,
) -> Result<ChangeSummary> {
    let (mut graph, known_records) = load_counted_graph(store, document)?;
    let key = local_device_key(store)?;
    let ops = plan(graph.document())?;
    let change = SignedChange::sign(&key, document, agent, ops, None)?;
    graph.apply(change.clone())?;
    persist_change(store, &change, known_records)?;
    Ok(summarize(&graph, &change))
}

pub fn link_nodes(
    store: &SqlStore,
    document: &str,
    from: &str,
    to: &str,
    agent: Option<String>,
) -> Result<ChangeSummary> {
    record_edit(store, document, agent, |graph| {
        let present = graph.nodes();
        let mut ops: Vec<GraphOp> = [from, to]
            .into_iter()
            .filter(|node| !present.iter().any(|existing| existing == node))
            .map(|node| GraphOp::AddNode(node.to_owned()))
            .collect();
        ops.push(GraphOp::AddEdge(from.to_owned(), to.to_owned()));
        Ok(ops)
    })
}

pub fn unlink_nodes(
    store: &SqlStore,
    document: &str,
    from: &str,
    to: &str,
    agent: Option<String>,
) -> Result<ChangeSummary> {
    record_edit(store, document, agent, |graph| {
        if !graph.edges()?.iter().any(|(source, target)| source == from && target == to) {
            return Err(rejected(TeamDocumentRejection::UnknownEdge));
        }
        Ok(vec![GraphOp::RemoveEdge(from.to_owned(), to.to_owned())])
    })
}
