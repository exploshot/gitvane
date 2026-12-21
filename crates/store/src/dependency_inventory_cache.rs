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
const TREE_IDENTITY_PREFIX: &str = "tree:";
pub const MAX_INVENTORIES_PER_REPOSITORY: usize = 4;

#[derive(Debug, Serialize, Deserialize)]
pub struct CachedDependencyInventory(Vec<u8>);

fn inventory_key(repository_id: &str, identity: &str, ecosystems: &[Ecosystem]) -> RecordKey {
    let mut names = ecosystems.iter().map(|ecosystem| ecosystem.name()).collect::<Vec<_>>();
    names.sort_unstable();
    RecordKey::new()
        .text(repository_id)
        .text(identity)
        .u32(DEPENDENCY_INSIGHTS_SCHEMA_VERSION)
        .u32(DEPENDENCY_RESOLVER_VERSION)
        .text(&names.join(ECOSYSTEM_SEPARATOR))
}

pub fn get_dependency_inventory(
    engine: &Engine,
    repository_id: &str,
    tree_oid: &str,
    commit_oid: &str,
    ecosystems: &[Ecosystem],
) -> Result<Option<DependencyInventoryRead>> {
    let key =
        inventory_key(repository_id, &format!("{TREE_IDENTITY_PREFIX}{tree_oid}"), ecosystems);
    let snapshot = engine.snapshot()?;
    let cached = snapshot.get(&DEPENDENCY_INVENTORY, &key)?;
    let (cached, legacy) = match cached {
        Some(record) => (Some(record), false),
        None => (
            snapshot.get(
                &DEPENDENCY_INVENTORY,
                &inventory_key(repository_id, commit_oid, ecosystems),
            )?,
            true,
        ),
    };
    drop(snapshot);
    let Some(record) = cached else { return Ok(None) };
    let mut read: DependencyInventoryRead =
        serde_json::from_slice(&record.value.0).map_err(store_err("decode", INVENTORY_SUBJECT))?;
    read.inventory.revision_oid = commit_oid.to_owned();
    if legacy {
        put_dependency_inventory(engine, repository_id, tree_oid, ecosystems, &read)?;
    }
    Ok(Some(read))
}

pub fn put_dependency_inventory(
    engine: &Engine,
    repository_id: &str,
    tree_oid: &str,
    ecosystems: &[Ecosystem],
    read: &DependencyInventoryRead,
) -> Result<()> {
    let key =
        inventory_key(repository_id, &format!("{TREE_IDENTITY_PREFIX}{tree_oid}"), ecosystems);
    let mut existing = engine
        .snapshot()?
        .scan_prefix(&DEPENDENCY_INVENTORY, &RecordKey::new().text(repository_id))?;
    existing.retain(|(existing_key, _)| *existing_key != key);
    existing.sort_by_key(|(_, record)| std::cmp::Reverse(record.version));
    let mut set = WriteSet::new();
    for (stale_key, _) in existing.iter().skip(MAX_INVENTORIES_PER_REPOSITORY - 1) {
        set.delete(&DEPENDENCY_INVENTORY, stale_key)?;
    }
    let encoded = serde_json::to_vec(read).map_err(store_err("encode", INVENTORY_SUBJECT))?;
    set.put(&DEPENDENCY_INVENTORY, &key, &CachedDependencyInventory(encoded))?;
    engine.submit(set)?.wait()?;
    Ok(())
}
