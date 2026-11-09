use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use shared_types::NewDroppedEntityChange;

const INVALID_RECORD: &str = "dropped entity change has invalid fields";
const MAX_DROPPED_TEXT_BYTES: usize = 1024 * 1024;
const GIT_OID_HEX_LENGTH: usize = 40;
const SHA256_HEX_LENGTH: usize = 64;

fn valid_hex(value: &str, length: usize) -> bool {
    value.len() == length && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn validate(record: &NewDroppedEntityChange) -> Result<()> {
    let fields = [
        &record.repository_identity,
        &record.stack_id,
        &record.operation_id,
        &record.branch_name,
        &record.entity_kind,
        &record.qualified_name,
        &record.file_path,
    ];
    if fields.iter().any(|field| field.is_empty())
        || record.dropped_text.len() > MAX_DROPPED_TEXT_BYTES
        || !valid_hex(&record.trunk_commit_oid, GIT_OID_HEX_LENGTH)
        || !valid_hex(&record.resolved_commit_oid, GIT_OID_HEX_LENGTH)
        || !valid_hex(&record.content_sha256, SHA256_HEX_LENGTH)
        || record.content_sha256 != format!("{:x}", Sha256::digest(record.dropped_text.as_bytes()))
    {
        return Err(Error::Validation { reason: INVALID_RECORD.to_string() });
    }
    Ok(())
}
