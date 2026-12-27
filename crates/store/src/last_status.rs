use std::path::Path;

use redb::TableHandle;
use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::RepositoryStatus;

use crate::cache_retention::{LAST_STATUS_CACHE_KIND, commit_entry, read_entry, remove_prefix};
use crate::error::{store_err, store_failure};
use crate::schema::LAST_STATUS_CACHE_TABLE;
use crate::{SqlStore, StoreHandle};

const ENCODING_VERSION: u8 = 1;
const LAST_STATUS_MAX_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LastStatus {
    pub read_at_millis: i64,
    pub status: RepositoryStatus,
}

fn decode(bytes: &[u8]) -> Result<LastStatus> {
    let invalid = |detail| store_failure("decode", LAST_STATUS_CACHE_TABLE.name(), detail);
    let (version, body) =
        bytes.split_first().ok_or_else(|| invalid("empty last status cache value"))?;
    if *version != ENCODING_VERSION {
        return Err(invalid("unsupported last status cache encoding"));
    }
    serde_json::from_slice(body).map_err(store_err("decode", LAST_STATUS_CACHE_TABLE.name()))
}

fn remove(cache: &StoreHandle, key: &[u8]) -> Result<()> {
    let table = LAST_STATUS_CACHE_TABLE.name();
    let transaction = cache.begin_write().map_err(store_err("begin_write", table))?;
    remove_prefix(&transaction, LAST_STATUS_CACHE_KIND, key, key)?;
    transaction.commit().map_err(store_err("commit", table))
}

impl SqlStore {
    fn last_status_cache(&self) -> Result<Option<std::sync::Arc<StoreHandle>>> {
        match self.issue_cache() {
            Ok(cache) => Ok(Some(cache)),
            Err(Error::IssueCacheUnavailable) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn last_status(&self, worktree: &Path) -> Result<Option<LastStatus>> {
        let Some(cache) = self.last_status_cache()? else {
            return Ok(None);
        };
        let key = worktree.as_os_str().as_encoded_bytes();
        read_entry(&cache, LAST_STATUS_CACHE_TABLE, key, decode)
    }

    pub fn remember_status(&self, worktree: &Path, last: &LastStatus) -> Result<()> {
        let Some(cache) = self.last_status_cache()? else {
            return Ok(());
        };
        let key = worktree.as_os_str().as_encoded_bytes();
        let mut encoded = vec![ENCODING_VERSION];
        encoded.extend(
            serde_json::to_vec(last)
                .map_err(store_err("encode", LAST_STATUS_CACHE_TABLE.name()))?,
        );
        if encoded.len() > LAST_STATUS_MAX_BYTES {
            return remove(&cache, key);
        }
        commit_entry(&cache, LAST_STATUS_CACHE_TABLE, LAST_STATUS_CACHE_KIND, key, key, &encoded)
    }

    pub fn forget_status(&self, worktree: &Path) -> Result<()> {
        match self.last_status_cache()? {
            Some(cache) => remove(&cache, worktree.as_os_str().as_encoded_bytes()),
            None => Ok(()),
        }
    }
}
