use shared_errors::{Error, Result};
use shared_types::flow::{FlowRecord, FlowSummary};
use store::SqlStore;

use crate::flows;

const FLOW_ID_PREFIX: &str = "flow-";
const FLOW_ID_RANDOM_BYTES: usize = 16;
const FLOW_ID_UNAVAILABLE: &str = "flow id randomness is unavailable";

fn new_flow_id() -> Result<String> {
    let mut bytes = [0u8; FLOW_ID_RANDOM_BYTES];
    getrandom::fill(&mut bytes)
        .map_err(|_| Error::Validation { reason: FLOW_ID_UNAVAILABLE.to_string() })?;
    let mut id = String::from(FLOW_ID_PREFIX);
    for byte in bytes {
        id.push_str(&format!("{byte:02x}"));
    }
    Ok(id)
}

pub async fn list(store: &SqlStore) -> Result<Vec<FlowSummary>> {
    flows::ensure_builtin(store).await?;
    store.list_flows().await
}

pub async fn duplicate(
    store: &SqlStore,
    id: String,
    new_id: String,
    name: String,
) -> Result<FlowRecord> {
    flows::ensure_builtin(store).await?;
    let source = store.get_flow(id).await?;
    let mut definition = source.draft;
    definition.id = new_id;
    definition.name = name;
    flows::validate(&definition)?;
    store.create_flow(definition).await
}

pub async fn duplicate_as_new(store: &SqlStore, id: String, name: String) -> Result<FlowRecord> {
    duplicate(store, id, new_flow_id()?, name).await
}

pub async fn create_from_builtin(store: &SqlStore, name: String) -> Result<FlowRecord> {
    duplicate_as_new(store, flows::BUILTIN_FLOW_ID.to_string(), name).await
}

pub async fn import_yaml(store: &SqlStore, yaml: &str) -> Result<FlowRecord> {
    let definition = flows::import_yaml(yaml)?;
    flows::ensure_builtin(store).await?;
    store.create_flow(definition).await
}

pub async fn set_archived(store: &SqlStore, id: String, archived: bool) -> Result<FlowSummary> {
    flows::ensure_builtin(store).await?;
    store.set_flow_archived(id, archived).await
}
