use diesel::prelude::*;
use shared_errors::{Error, Result};

use crate::sql::error::map_backend_error;
use crate::sql::tables::STACK_RECORDED_RESOLUTION_TABLE;

const LOAD_OPERATION: &str = "stack_recorded_resolution_load";
const RECORD_OPERATION: &str = "stack_recorded_resolution_record";
const TREE_OID_LENGTH: usize = 40;
const INVALID_TREE_OID: &str = "recorded stack resolution has invalid tree oid";

fn validate_tree_oid(value: &str) -> Result<()> {
    if value.len() != TREE_OID_LENGTH || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::Validation { reason: INVALID_TREE_OID.to_string() });
    }
    Ok(())
}

pub fn load(
    connection: &mut SqliteConnection,
    repository_identity: &str,
    ancestor_tree_oid: &str,
    ours_tree_oid: &str,
    theirs_tree_oid: &str,
) -> Result<Option<String>> {
    use crate::sql::schema::stack_recorded_resolution::dsl as resolution;

    for oid in [ancestor_tree_oid, ours_tree_oid, theirs_tree_oid] {
        validate_tree_oid(oid)?;
    }

    let recorded: Option<String> = resolution::stack_recorded_resolution
        .find((repository_identity, ancestor_tree_oid, ours_tree_oid, theirs_tree_oid))
        .select(resolution::resolved_tree_oid)
        .first(connection)
        .optional()
        .map_err(|error| {
            map_backend_error(LOAD_OPERATION, STACK_RECORDED_RESOLUTION_TABLE, error)
        })?;
    recorded
        .map(|oid| {
            validate_tree_oid(&oid)?;
            Ok(oid)
        })
        .transpose()
}

pub fn record(
    connection: &mut SqliteConnection,
    repository_identity: &str,
    ancestor_tree_oid: &str,
    ours_tree_oid: &str,
    theirs_tree_oid: &str,
    resolved_tree_oid: &str,
) -> Result<()> {
    use crate::sql::schema::stack_recorded_resolution::dsl as resolution;

    for oid in [ancestor_tree_oid, ours_tree_oid, theirs_tree_oid, resolved_tree_oid] {
        validate_tree_oid(oid)?;
    }

    diesel::insert_into(resolution::stack_recorded_resolution)
        .values((
            resolution::repository_identity.eq(repository_identity),
            resolution::ancestor_tree_oid.eq(ancestor_tree_oid),
            resolution::ours_tree_oid.eq(ours_tree_oid),
            resolution::theirs_tree_oid.eq(theirs_tree_oid),
            resolution::resolved_tree_oid.eq(resolved_tree_oid),
        ))
        .on_conflict((
            resolution::repository_identity,
            resolution::ancestor_tree_oid,
            resolution::ours_tree_oid,
            resolution::theirs_tree_oid,
        ))
        .do_update()
        .set(resolution::resolved_tree_oid.eq(resolved_tree_oid))
        .execute(connection)
        .map_err(|error| {
            map_backend_error(RECORD_OPERATION, STACK_RECORDED_RESOLUTION_TABLE, error)
        })?;
    Ok(())
}
