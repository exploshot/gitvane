use std::path::Path;

use providers::device_key_vault::KeychainKeyVault;
use serde::Serialize;
use shared_errors::{Error, Result, TeamDocumentRejection};
use store::SqlStore;
use team_docs::{AttributedGraph, DeviceId, DeviceKey, SignedChange};

const LOCAL_DEVICE_ACCOUNT: &str = "local-device";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeviceIdentity {
    pub device_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TrustedDevices {
    pub local: String,
    pub trusted: Vec<String>,
}

fn rejected(reason: TeamDocumentRejection) -> Error {
    Error::TeamDocument { reason }
}

pub fn local_device_key() -> Result<DeviceKey> {
    DeviceKey::load_or_create(&KeychainKeyVault::new(LOCAL_DEVICE_ACCOUNT))
}

pub fn ensure_device_identity(data_dir: &Path) -> Result<DeviceIdentity> {
    let store = store::open_peer_sql_store(data_dir)?;
    device_identity(&store)
}

pub fn device_identity(store: &SqlStore) -> Result<DeviceIdentity> {
    let device_id = local_device_key()?.device_id().to_hex();
    store::trust_device(store, &device_id)?;
    Ok(DeviceIdentity { device_id })
}

pub fn trusted_devices(store: &SqlStore) -> Result<TrustedDevices> {
    let local = device_identity(store)?.device_id;
    Ok(TrustedDevices { local, trusted: store::list_trusted_devices(store)? })
}

pub fn trust(store: &SqlStore, device_hex: &str) -> Result<()> {
    store::trust_device(store, &DeviceId::from_hex(device_hex)?.to_hex())
}

pub fn untrust(store: &SqlStore, device_hex: &str) -> Result<bool> {
    store::untrust_device(store, &DeviceId::from_hex(device_hex)?.to_hex())
}

pub fn load_graph(store: &SqlStore, document: &str, peer: u64) -> Result<AttributedGraph> {
    let trusted = store::list_trusted_devices(store)?
        .iter()
        .map(|hex| DeviceId::from_hex(hex))
        .collect::<Result<Vec<_>>>()?;
    let mut graph = AttributedGraph::new(peer, trusted)?;
    for bytes in store::list_team_changes(store, document)? {
        let change: SignedChange =
            serde_json::from_slice(&bytes).map_err(|_| rejected(TeamDocumentRejection::Decode))?;
        graph.apply(change)?;
    }
    Ok(graph)
}

pub fn persist_change(store: &SqlStore, document: &str, change: &SignedChange) -> Result<()> {
    let bytes = serde_json::to_vec(change).map_err(|_| rejected(TeamDocumentRejection::Encode))?;
    store::append_team_change(store, document, &bytes)
}
