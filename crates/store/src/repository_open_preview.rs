use redb::ReadableDatabase;
use redb::TableHandle;
use shared_errors::Error;
use shared_types::repository_open_preview::RepositoryOpenPreview;

use crate::REPOSITORY_CACHE_BUDGET_BYTES;
use crate::StoreHandle;
use crate::error::store_err;
use crate::schema::REPOSITORY_OPEN_PREVIEW_CACHE_TABLE;

const ENCODING_VERSION: u8 = 1;

pub fn get_repository_open_preview(
    database: &StoreHandle,
    key: &[u8],
) -> Result<Option<RepositoryOpenPreview>, Error> {
    let transaction = database
        .begin_read()
        .map_err(store_err("begin_read", REPOSITORY_OPEN_PREVIEW_CACHE_TABLE.name()))?;
    let table = transaction
        .open_table(REPOSITORY_OPEN_PREVIEW_CACHE_TABLE)
        .map_err(store_err("open_table", REPOSITORY_OPEN_PREVIEW_CACHE_TABLE.name()))?;
    let Some(value) =
        table.get(key).map_err(store_err("get", REPOSITORY_OPEN_PREVIEW_CACHE_TABLE.name()))?
    else {
        return Ok(None);
    };
    Ok(decode_repository_open_preview(value.value()))
}

pub fn put_repository_open_preview(
    database: &StoreHandle,
    repository_id: &str,
    key: &[u8],
    preview: &RepositoryOpenPreview,
) -> Result<(), Error> {
    let mut encoded = vec![ENCODING_VERSION];
    encoded.extend(
        serde_json::to_vec(preview)
            .map_err(store_err("encode", REPOSITORY_OPEN_PREVIEW_CACHE_TABLE.name()))?,
    );
    let transaction = database
        .begin_write()
        .map_err(store_err("begin_write", REPOSITORY_OPEN_PREVIEW_CACHE_TABLE.name()))?;
    crate::cache_retention::put(
        &transaction,
        crate::cache_retention::REPOSITORY_OPEN_PREVIEW_CACHE_KIND,
        repository_id.as_bytes(),
        key,
        &encoded,
    )?;
    transaction
        .commit()
        .map_err(store_err("commit", REPOSITORY_OPEN_PREVIEW_CACHE_TABLE.name()))?;
    Ok(())
}

fn decode_repository_open_preview(bytes: &[u8]) -> Option<RepositoryOpenPreview> {
    let (version, body) = bytes.split_first()?;
    if *version != ENCODING_VERSION || body.len() > REPOSITORY_CACHE_BUDGET_BYTES {
        return None;
    }
    serde_json::from_slice(body).ok()
}
