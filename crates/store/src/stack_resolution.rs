// see NGG-2355
use shared_errors::{Error, Result};

use crate::SqlStore;
use crate::engine::{RecordKey, STACK_RECORDED_RESOLUTIONS};

const TREE_OID_LENGTH: usize = 40;
const INVALID_TREE_OID: &str = "recorded stack resolution has invalid tree oid";
const EMPTY_REPOSITORY_IDENTITY: &str =
    "recorded stack resolution has an empty repository identity";

fn validate_tree_oid(value: &str) -> Result<()> {
    if value.len() != TREE_OID_LENGTH || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::Validation { reason: INVALID_TREE_OID.to_owned() });
    }
    Ok(())
}

fn resolution_key(
    repository_identity: &str,
    ancestor_tree_oid: &str,
    ours_tree_oid: &str,
    theirs_tree_oid: &str,
) -> Result<RecordKey> {
    if repository_identity.is_empty() {
        return Err(Error::Validation { reason: EMPTY_REPOSITORY_IDENTITY.to_owned() });
    }
    for oid in [ancestor_tree_oid, ours_tree_oid, theirs_tree_oid] {
        validate_tree_oid(oid)?;
    }
    Ok(RecordKey::new()
        .text(repository_identity)
        .text(ancestor_tree_oid)
        .text(ours_tree_oid)
        .text(theirs_tree_oid))
}

pub fn load_stack_resolution(
    store: &SqlStore,
    repository_identity: &str,
    ancestor_tree_oid: &str,
    ours_tree_oid: &str,
    theirs_tree_oid: &str,
) -> Result<Option<String>> {
    let key =
        resolution_key(repository_identity, ancestor_tree_oid, ours_tree_oid, theirs_tree_oid)?;
    match store.durable().get(&STACK_RECORDED_RESOLUTIONS, &key)? {
        Some(record) => {
            validate_tree_oid(&record.value)?;
            Ok(Some(record.value))
        }
        None => Ok(None),
    }
}

pub fn record_stack_resolution(
    store: &SqlStore,
    repository_identity: &str,
    ancestor_tree_oid: &str,
    ours_tree_oid: &str,
    theirs_tree_oid: &str,
    resolved_tree_oid: &str,
) -> Result<()> {
    validate_tree_oid(resolved_tree_oid)?;
    let key =
        resolution_key(repository_identity, ancestor_tree_oid, ours_tree_oid, theirs_tree_oid)?;
    store.durable().put(&STACK_RECORDED_RESOLUTIONS, &key, &resolved_tree_oid.to_owned())
}
