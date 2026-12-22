use redb::ReadableDatabase;
use redb::TableHandle;
use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::RepositoryPrInsights;

use crate::StoreHandle;
use crate::error::store_err;
use crate::schema::PR_FLOW_INSIGHTS_CACHE_TABLE;

#[derive(Serialize, Deserialize)]
struct CachedInsights {
    generation: i64,
    revision: i64,
    insights: RepositoryPrInsights,
}

pub fn get_pr_flow_insights_cache(
    database: &StoreHandle,
    repository_id: &str,
    generation: i64,
    revision: i64,
) -> Result<Option<RepositoryPrInsights>> {
    let read = database
        .begin_read()
        .map_err(store_err("begin_read", PR_FLOW_INSIGHTS_CACHE_TABLE.name()))?;
    let table = match read.open_table(PR_FLOW_INSIGHTS_CACHE_TABLE) {
        Ok(table) => table,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
        Err(error) => {
            return Err(store_err("open_table", PR_FLOW_INSIGHTS_CACHE_TABLE.name())(error));
        }
    };
    let value =
        table.get(repository_id).map_err(store_err("get", PR_FLOW_INSIGHTS_CACHE_TABLE.name()))?;
    let Some(value) = value else {
        return Ok(None);
    };
    match serde_json::from_slice::<CachedInsights>(value.value()) {
        Ok(cached)
            if cached.generation == generation
                && cached.revision == revision
                && cached.insights.provider_repository_id == repository_id =>
        {
            Ok(Some(cached.insights))
        }
        Ok(_) | Err(_) => Ok(None),
    }
}

pub fn put_pr_flow_insights_cache(
    database: &StoreHandle,
    repository_id: &str,
    generation: i64,
    revision: i64,
    insights: &RepositoryPrInsights,
) -> Result<()> {
    if insights.provider_repository_id != repository_id {
        return Err(Error::Validation { reason: "PR insights repository mismatch".to_owned() });
    }
    let encoded =
        serde_json::to_vec(&CachedInsights { generation, revision, insights: insights.clone() })
            .map_err(|error| Error::Store {
                operation: "encode",
                table: PR_FLOW_INSIGHTS_CACHE_TABLE.name().to_owned(),
                detail: error.to_string(),
            })?;
    let write = database
        .begin_write()
        .map_err(store_err("begin_write", PR_FLOW_INSIGHTS_CACHE_TABLE.name()))?;
    {
        let mut table = write
            .open_table(PR_FLOW_INSIGHTS_CACHE_TABLE)
            .map_err(store_err("open_table", PR_FLOW_INSIGHTS_CACHE_TABLE.name()))?;
        table
            .insert(repository_id, encoded.as_slice())
            .map_err(store_err("insert", PR_FLOW_INSIGHTS_CACHE_TABLE.name()))?;
    }
    write.commit().map_err(store_err("commit", PR_FLOW_INSIGHTS_CACHE_TABLE.name()))
}
