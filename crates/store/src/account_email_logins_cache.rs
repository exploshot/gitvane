use std::collections::HashMap;

use redb::ReadableDatabase;
use redb::TableHandle;
use serde::{Deserialize, Serialize};
use shared_errors::Error;

use crate::StoreHandle;
use crate::cache_retention::{ACCOUNT_EMAIL_LOGINS_CACHE_KIND, digest_key};
use crate::error::store_err;
use crate::schema::ACCOUNT_EMAIL_LOGINS_CACHE_TABLE;

const CACHE_SCOPE: &[u8] = b"account_email_logins_cache";
const CACHE_FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedEmailLogins {
    pub fetched_at_unix: u64,
    pub logins: HashMap<String, String>,
}

impl CachedEmailLogins {
    pub fn is_fresh(&self, now_unix: u64, max_age_seconds: u64) -> bool {
        now_unix.saturating_sub(self.fetched_at_unix) <= max_age_seconds
    }
}

fn cache_key(connection_id: &str, repository_id: &str) -> Vec<u8> {
    digest_key(CACHE_FORMAT_VERSION, &[connection_id, repository_id])
}

pub fn get_account_email_logins(
    database: &StoreHandle,
    connection_id: &str,
    repository_id: &str,
) -> Result<Option<CachedEmailLogins>, Error> {
    let table_name = ACCOUNT_EMAIL_LOGINS_CACHE_TABLE.name();
    let transaction = database.begin_read().map_err(store_err("begin_read", table_name))?;
    let table = transaction
        .open_table(ACCOUNT_EMAIL_LOGINS_CACHE_TABLE)
        .map_err(store_err("open_table", table_name))?;
    let key = cache_key(connection_id, repository_id);
    let Some(value) = table.get(key.as_slice()).map_err(store_err("get", table_name))? else {
        return Ok(None);
    };
    serde_json::from_slice(value.value()).map(Some).map_err(store_err("decode", table_name))
}

pub fn put_account_email_logins(
    database: &StoreHandle,
    connection_id: &str,
    repository_id: &str,
    cached: &CachedEmailLogins,
) -> Result<(), Error> {
    let table_name = ACCOUNT_EMAIL_LOGINS_CACHE_TABLE.name();
    let value = serde_json::to_vec(cached).map_err(store_err("encode", table_name))?;
    let transaction = database.begin_write().map_err(store_err("begin_write", table_name))?;
    crate::cache_retention::put(
        &transaction,
        ACCOUNT_EMAIL_LOGINS_CACHE_KIND,
        CACHE_SCOPE,
        &cache_key(connection_id, repository_id),
        &value,
    )?;
    transaction.commit().map_err(store_err("commit", table_name))
}
