use serde::{Deserialize, Serialize};
use shared_errors::Result;
use shared_types::{
    DEPENDENCY_INSIGHTS_SCHEMA_VERSION, DEPENDENCY_RESOLVER_VERSION, DependencyInventoryRead,
    Ecosystem,
};

use crate::engine::{DEPENDENCY_INVENTORY, Engine, RecordKey, WriteSet};
use crate::error::store_err;

const INVENTORY_SUBJECT: &str = DEPENDENCY_INVENTORY.name();
const ECOSYSTEM_SEPARATOR: &str = ",";
const DOCUMENTS_IDENTITY_PREFIX: &str = "documents:";
pub const MAX_INVENTORIES_PER_REPOSITORY: usize = 4;

#[derive(Debug, Serialize, Deserialize)]
pub struct CachedDependencyInventory(Vec<u8>);

fn inventory_key(repository_id: &str, documents: &str, ecosystems: &[Ecosystem]) -> RecordKey {
    let mut names = ecosystems.iter().map(|ecosystem| ecosystem.name()).collect::<Vec<_>>();
    names.sort_unstable();
    RecordKey::new()
        .text(repository_id)
        .text(&format!("{DOCUMENTS_IDENTITY_PREFIX}{documents}"))
        .u32(DEPENDENCY_INSIGHTS_SCHEMA_VERSION)
        .u32(DEPENDENCY_RESOLVER_VERSION)
        .text(&names.join(ECOSYSTEM_SEPARATOR))
}

fn decode(record: &CachedDependencyInventory) -> Result<DependencyInventoryRead> {
    serde_json::from_slice(&record.0).map_err(store_err("decode", INVENTORY_SUBJECT))
}

pub fn get_dependency_inventory(
    engine: &Engine,
    repository_id: &str,
    documents: &str,
    commit_oid: &str,
    ecosystems: &[Ecosystem],
) -> Result<Option<DependencyInventoryRead>> {
    let key = inventory_key(repository_id, documents, ecosystems);
    let snapshot = engine.snapshot()?;
    let cached = snapshot.get(&DEPENDENCY_INVENTORY, &key)?;
    let Some(record) = cached else { return Ok(None) };
    let mut read = decode(&record.value)?;
    read.inventory.revision_oid = commit_oid.to_owned();
    Ok(Some(read))
}

pub fn latest_dependency_inventory(
    engine: &Engine,
    repository_id: &str,
    commit_oid: &str,
    ecosystems: &[Ecosystem],
) -> Result<Option<DependencyInventoryRead>> {
    let wanted = inventory_key(repository_id, "", ecosystems);
    let repository = RecordKey::new().text(repository_id);
    let prefix = repository.clone().text(DOCUMENTS_IDENTITY_PREFIX);
    let shape = &wanted.as_bytes()[prefix.as_bytes().len()..];
    let reads = engine
        .snapshot()?
        .scan_prefix(&DEPENDENCY_INVENTORY, &repository)?
        .into_iter()
        .filter(|(key, _)| key.as_bytes().ends_with(shape))
        .map(|(_, record)| Ok((record.version, decode(&record.value)?)))
        .collect::<Result<Vec<_>>>()?;
    Ok(reads
        .into_iter()
        .filter(|(_, read)| read.inventory.revision_oid == commit_oid)
        .max_by_key(|(version, _)| *version)
        .map(|(_, read)| read))
}

pub fn put_dependency_inventory(
    engine: &Engine,
    repository_id: &str,
    documents: &str,
    ecosystems: &[Ecosystem],
    read: &DependencyInventoryRead,
) -> Result<()> {
    let key = inventory_key(repository_id, documents, ecosystems);
    let encoded = serde_json::to_vec(read).map_err(store_err("encode", INVENTORY_SUBJECT))?;
    let cached = CachedDependencyInventory(encoded);
    engine.commit_optimistic(|snapshot| {
        let mut existing =
            snapshot.scan_prefix(&DEPENDENCY_INVENTORY, &RecordKey::new().text(repository_id))?;
        existing.retain(|(existing_key, _)| *existing_key != key);
        existing.sort_by_key(|(_, record)| std::cmp::Reverse(record.version));
        let mut set = WriteSet::new();
        for (stale_key, _) in existing.iter().skip(MAX_INVENTORIES_PER_REPOSITORY - 1) {
            set.delete(&DEPENDENCY_INVENTORY, stale_key)?;
        }
        set.put(&DEPENDENCY_INVENTORY, &key, &cached)?;
        Ok((set, ()))
    })
}
