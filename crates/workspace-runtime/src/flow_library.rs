use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use shared_errors::{Error, FlowRejection, Result};
use shared_types::flow::{FlowDefinition, FlowRecord, FlowSummary, FlowVersion};
use store::SqlStore;

use crate::flows::{self, MAX_FLOW_YAML_BYTES};
use crate::random_hex::random_hex;

const FLOW_ID_PREFIX: &str = "flow-";
const FLOW_ID_RANDOM_BYTES: usize = 16;

fn flow_error(reason: FlowRejection) -> Error {
    Error::Flow { reason }
}

fn new_flow_id() -> Result<String> {
    let random = random_hex::<FLOW_ID_RANDOM_BYTES>()
        .map_err(|_| flow_error(FlowRejection::IdUnavailable))?;
    Ok(format!("{FLOW_ID_PREFIX}{random}"))
}

pub fn read_flow_file(path: &Path) -> Result<String> {
    let regular = std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file());
    if !regular {
        return Err(flow_error(FlowRejection::FileUnreadable));
    }
    let file = File::open(path).map_err(|_| flow_error(FlowRejection::FileUnreadable))?;
    let mut bytes = Vec::new();
    file.take(MAX_FLOW_YAML_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| flow_error(FlowRejection::FileUnreadable))?;
    if bytes.len() > MAX_FLOW_YAML_BYTES {
        return Err(flow_error(FlowRejection::Yaml));
    }
    String::from_utf8(bytes).map_err(|_| flow_error(FlowRejection::Yaml))
}

pub async fn list(store: &SqlStore) -> Result<Vec<FlowSummary>> {
    flows::ensure_builtin(store).await?;
    store.list_flows().await
}

async fn create_copy(
    store: &SqlStore,
    source: FlowRecord,
    new_id: String,
    name: String,
) -> Result<FlowRecord> {
    let mut definition = source.draft;
    definition.id = new_id;
    definition.name = name;
    flows::validate(&definition)?;
    store.create_flow(definition).await
}

pub async fn duplicate(
    store: &SqlStore,
    id: String,
    new_id: String,
    name: String,
) -> Result<FlowRecord> {
    flows::ensure_builtin(store).await?;
    let source = store.get_flow(id).await?;
    create_copy(store, source, new_id, name).await
}

pub async fn duplicate_keeping_name(store: &SqlStore, id: String) -> Result<FlowRecord> {
    flows::ensure_builtin(store).await?;
    let source = store.get_flow(id).await?;
    let name = source.summary.name.clone();
    create_copy(store, source, new_flow_id()?, name).await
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

pub async fn get(store: &SqlStore, id: String) -> Result<FlowRecord> {
    flows::ensure_builtin(store).await?;
    store.get_flow(id).await
}

pub async fn save_draft(store: &SqlStore, definition: FlowDefinition) -> Result<FlowRecord> {
    flows::validate_draft(&definition)?;
    flows::ensure_builtin(store).await?;
    store.save_flow_draft(definition).await
}

pub async fn save_version(store: &SqlStore, id: String) -> Result<FlowVersion> {
    flows::ensure_builtin(store).await?;
    store.save_flow_version(id, flows::validate).await
}

pub async fn save_version_from(
    store: &SqlStore,
    definition: FlowDefinition,
    seen_draft: FlowDefinition,
    seen_version: u32,
) -> Result<FlowVersion> {
    flows::ensure_builtin(store).await?;
    let unchanged = move |record: &FlowRecord| {
        record.summary.latest_version == seen_version && record.draft == seen_draft
    };
    store
        .publish_flow_version(definition, unchanged, flows::validate)
        .await?
        .ok_or_else(|| flow_error(FlowRejection::DraftChanged))
}

pub async fn set_archived(store: &SqlStore, id: String, archived: bool) -> Result<FlowSummary> {
    flows::ensure_builtin(store).await?;
    store.set_flow_archived(id, archived).await
}

pub async fn read_flow_file_async(path: PathBuf) -> Result<String> {
    tokio::task::spawn_blocking(move || read_flow_file(&path))
        .await
        .map_err(|_| flow_error(FlowRejection::FileUnreadable))?
}
