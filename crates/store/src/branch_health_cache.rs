use std::collections::BTreeMap;

use redb::ReadableDatabase;
use redb::TableHandle;
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::BranchClassification;

use crate::StoreHandle;
use crate::cache_retention::{BRANCH_CLASSIFICATION_CACHE_KIND, digest_key};
use crate::error::store_err;
use crate::schema::BRANCH_CLASSIFICATION_CACHE_TABLE;

const CACHE_SCOPE_PREFIX: &[u8] = b"branch_classification_cache\0";
const CACHE_FORMAT_VERSION: u32 = 1;
const MAX_ROW_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedBranch {
    pub classification: BranchClassification,
    pub divergence: Option<(usize, usize)>,
}

fn cache_key(repository_id: &str, material: &[u8]) -> Vec<u8> {
    digest_key(CACHE_FORMAT_VERSION, &[repository_id.as_bytes(), material])
}

pub fn get_branch_classification_cache(
    database: &StoreHandle,
    repository_id: &str,
    materials: &BTreeMap<String, Vec<u8>>,
) -> Result<BTreeMap<String, CachedBranch>, Error> {
    let table_name = BRANCH_CLASSIFICATION_CACHE_TABLE.name();
    let transaction = database.begin_read().map_err(store_err("begin_read", table_name))?;
    let table = transaction
        .open_table(BRANCH_CLASSIFICATION_CACHE_TABLE)
        .map_err(store_err("open_table", table_name))?;
    let mut rows = BTreeMap::new();
    for (branch_name, material) in materials {
        let value = table
            .get(cache_key(repository_id, material).as_slice())
            .map_err(store_err("get", table_name))?;
        let Some(value) = value else { continue };
        let Ok(row) = serde_json::from_slice::<CachedBranch>(value.value()) else { continue };
        rows.insert(branch_name.clone(), row);
    }
    Ok(rows)
}

pub fn put_branch_classification_cache(
    database: &StoreHandle,
    repository_id: &str,
    rows: &[(&[u8], CachedBranch)],
) -> Result<(), Error> {
    let table_name = BRANCH_CLASSIFICATION_CACHE_TABLE.name();
    let transaction = database.begin_write().map_err(store_err("begin_write", table_name))?;
    let scope = [CACHE_SCOPE_PREFIX, repository_id.as_bytes()].concat();
    for (material, row) in rows {
        let value = serde_json::to_vec(row).map_err(store_err("encode", table_name))?;
        if value.len() > MAX_ROW_BYTES {
            continue;
        }
        crate::cache_retention::put(
            &transaction,
            BRANCH_CLASSIFICATION_CACHE_KIND,
            &scope,
            &cache_key(repository_id, material),
            &value,
        )?;
    }
    transaction.commit().map_err(store_err("commit", table_name))
}
