use providers::device_key_vault::KeychainKeyVault;
use serde::Serialize;
use shared_errors::{Error, Result, TeamDocumentRejection};
use store::SqlStore;
use team_docs::{AttributedGraph, ChangeId, DeviceId, DeviceKey, SignedChange};

const LOCAL_DEVICE_ACCOUNT: &str = "local-device";
const DEVICE_NOT_TRUSTED: &str = "The local device is not trusted";
const LOCAL_DEVICE_UNTRUST: &str = "The local device cannot be untrusted";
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

fn rejected(reason: TeamDocumentRejection) -> Error {
    Error::TeamDocument { reason }
}

fn read_local_key(store: &SqlStore) -> Result<DeviceKey> {
    let (key, created) =
        DeviceKey::load_or_create_marked(&KeychainKeyVault::new(LOCAL_DEVICE_ACCOUNT))?;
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
        Err(Error::Validation { reason: format!("{DEVICE_NOT_TRUSTED}: {local}") })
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
    if device == device_identity(store)?.device_id {
        return Err(Error::Validation { reason: format!("{LOCAL_DEVICE_UNTRUST}: {device}") });
    }
    store::untrust_device(store, &device)
}

pub fn load_graph(store: &SqlStore, document: &str) -> Result<AttributedGraph> {
    let trusted = store::list_trusted_devices(store)?
        .iter()
        .map(|hex| DeviceId::from_hex(hex))
        .collect::<Result<Vec<_>>>()?;
    let mut graph = AttributedGraph::new(document, LOCAL_PEER, trusted)?;
    for bytes in store::list_team_changes(store, document)? {
        if bytes.len() > MAX_CHANGE_BYTES {
            return Err(rejected(TeamDocumentRejection::TooLarge));
        }
        let change: SignedChange =
            serde_json::from_slice(&bytes).map_err(|_| rejected(TeamDocumentRejection::Decode))?;
        graph.replay(change)?;
    }
    Ok(graph)
}

pub fn persist_change(store: &SqlStore, change: &SignedChange) -> Result<()> {
    let bytes = serde_json::to_vec(change).map_err(|_| rejected(TeamDocumentRejection::Encode))?;
    if bytes.len() > MAX_CHANGE_BYTES {
        return Err(rejected(TeamDocumentRejection::TooLarge));
    }
    store::append_team_change(store, &change.document, &change.id().to_hex(), &bytes)
}

pub fn list_changes(store: &SqlStore, document: &str) -> Result<Vec<ChangeSummary>> {
    let graph = load_graph(store, document)?;
    Ok(graph
        .changes()
        .map(|change| ChangeSummary {
            id: change.id().to_hex(),
            device: change.attribution.device.to_hex(),
            agent: change.attribution.agent.clone(),
            operations: change.ops.len(),
            reverts: change.reverts.map(|id| id.to_hex()),
            reverted: graph.is_reverted(change.id()),
        })
        .collect())
}

pub fn revert_change(
    store: &SqlStore,
    document: &str,
    change_hex: &str,
    agent: Option<String>,
) -> Result<ChangeSummary> {
    let target = ChangeId::from_hex(change_hex)?;
    let mut graph = load_graph(store, document)?;
    let key = local_device_key(store)?;
    let change = graph.revert(&key, agent, target)?;
    persist_change(store, &change)?;
    Ok(ChangeSummary {
        id: change.id().to_hex(),
        device: change.attribution.device.to_hex(),
        agent: change.attribution.agent.clone(),
        operations: change.ops.len(),
        reverts: change.reverts.map(|id| id.to_hex()),
        reverted: false,
    })
}
