use std::path::Path;

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};

use crate::SqlStore;
use crate::engine::{CONFIRMED_LFS_ADDRESSES, RecordKey};
use crate::error::{current_unix_seconds, store_failure};
use crate::schema::remote_endpoint_key;
use crate::sql::payload_bytes_of;

const SUBJECT: &str = CONFIRMED_LFS_ADDRESSES.name();
const MAX_ADDRESS_BYTES: usize = 8 * 1024;
const MAX_WORKSPACES: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmedLfsAddress {
    pub workspace: String,
    pub address: String,
    pub is_inside: bool,
    pub confirmed_at: i64,
}

fn invalid(detail: &str) -> Error {
    store_failure("validate", SUBJECT, detail)
}

fn workspace_key(workspace: &str) -> Result<String> {
    remote_endpoint_key(Path::new(workspace))?
        .ok_or_else(|| invalid("only a remote workspace has a confirmed address"))
}

pub fn confirmed_lfs_address(
    store: &SqlStore,
    workspace: &str,
) -> Result<Option<ConfirmedLfsAddress>> {
    let key = RecordKey::new().text(&workspace_key(workspace)?);
    let record = store.durable_handle().snapshot()?.get(&CONFIRMED_LFS_ADDRESSES, &key)?;
    Ok(record.map(|record| record.value))
}

pub fn confirm_lfs_address(
    store: &SqlStore,
    workspace: &str,
    address: &str,
    is_inside: bool,
) -> Result<()> {
    if address.is_empty() || address.len() > MAX_ADDRESS_BYTES {
        return Err(invalid("the confirmed address has an invalid length"));
    }
    let confirmed = ConfirmedLfsAddress {
        workspace: workspace_key(workspace)?,
        address: address.to_owned(),
        is_inside,
        confirmed_at: current_unix_seconds(SUBJECT)?,
    };
    let durable = store.durable_handle();
    store.write_blocking(payload_bytes_of(&confirmed)?, move || {
        let key = RecordKey::new().text(&confirmed.workspace);
        durable.update(|snapshot, writes| {
            match snapshot.get(&CONFIRMED_LFS_ADDRESSES, &key)? {
                Some(known) if known.value.address != confirmed.address => {
                    return Err(invalid("another address is remembered for this workspace"));
                }
                Some(_) => {}
                None => {
                    let known =
                        snapshot.scan_prefix(&CONFIRMED_LFS_ADDRESSES, &RecordKey::new())?;
                    if known.len() >= MAX_WORKSPACES {
                        return Err(invalid("too many workspaces have a confirmed address"));
                    }
                }
            }
            writes.put(&CONFIRMED_LFS_ADDRESSES, &key, &confirmed)
        })
    })
}

pub fn forget_lfs_address(store: &SqlStore, workspace: &str) -> Result<bool> {
    let workspace = workspace_key(workspace)?;
    let durable = store.durable_handle();
    store.write_blocking(payload_bytes_of(&workspace)?, move || {
        durable.delete_if_present(&CONFIRMED_LFS_ADDRESSES, &RecordKey::new().text(&workspace))
    })
}
