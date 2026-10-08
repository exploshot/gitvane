use bincode::Options;
use redb::{Database, TableHandle};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use shared_errors::Error;

use crate::error::store_err;
use crate::schema::{FILE_INSPECTION_CACHE_TABLE, commit_graph_cache_key};

const CACHE_KIND: &str = "file-inspection-v1";
const ENCODING_VERSION: u8 = 1;
const MAX_VALUE_BYTES: u64 = 4 * 1024 * 1024;

pub fn file_inspection_cache_key(
    repository: &str,
    revision: &str,
    path: &str,
    kind: &str,
) -> Vec<u8> {
    let digest = Sha256::digest(format!("{kind}\0{revision}\0{path}").as_bytes());
    let key = format!("{digest:x}");
    commit_graph_cache_key(repository, &[(CACHE_KIND, &key)])
}

pub fn get_file_inspection_cache<T: DeserializeOwned>(
    database: &Database,
    key: &[u8],
) -> Result<Option<T>, Error> {
    let read = database
        .begin_read()
        .map_err(store_err("begin_read", FILE_INSPECTION_CACHE_TABLE.name()))?;
    let table = read
        .open_table(FILE_INSPECTION_CACHE_TABLE)
        .map_err(store_err("open_table", FILE_INSPECTION_CACHE_TABLE.name()))?;
    let Some(value) =
        table.get(key).map_err(store_err("get", FILE_INSPECTION_CACHE_TABLE.name()))?
    else {
        return Ok(None);
    };
    let (version, body) =
        value.value().split_first().ok_or_else(|| invalid("empty cache value"))?;
    if *version != ENCODING_VERSION || body.len() as u64 > MAX_VALUE_BYTES {
        return Err(invalid("file inspection cache value has an unsupported version or size"));
    }
    let decoded = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_VALUE_BYTES)
        .reject_trailing_bytes()
        .deserialize(body)
        .map_err(invalid)?;
    Ok(Some(decoded))
}

pub fn put_file_inspection_cache<T: Serialize>(
    database: &Database,
    key: &[u8],
    value: &T,
) -> Result<(), Error> {
    let body = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_VALUE_BYTES)
        .serialize(value)
        .map_err(invalid)?;
    let mut encoded = Vec::with_capacity(body.len() + 1);
    encoded.push(ENCODING_VERSION);
    encoded.extend_from_slice(&body);
    let repository = crate::schema::cache_repository_prefix(key)?;
    let write = database
        .begin_write()
        .map_err(store_err("begin_write", FILE_INSPECTION_CACHE_TABLE.name()))?;
    crate::cache_retention::put(
        &write,
        crate::cache_retention::FILE_INSPECTION_CACHE_KIND,
        &repository[1..],
        key,
        &encoded,
    )?;
    write.commit().map_err(store_err("commit", FILE_INSPECTION_CACHE_TABLE.name()))
}

fn invalid(error: impl std::fmt::Display) -> Error {
    Error::Store {
        operation: "file_inspection_cache",
        table: FILE_INSPECTION_CACHE_TABLE.name().to_owned(),
        detail: error.to_string(),
    }
}
