use diesel::prelude::*;
use sha2::{Digest, Sha256};
use shared_errors::Result;
use shared_types::{AdvisoryFreshness, AdvisorySourceKind, DEPENDENCY_ECOSYSTEMS, Ecosystem};

use super::{
    ADVISORY_DATABASE_FILE_NAME, AdvisoryStore, INVALID_STATE, OPERATION, StateConnection,
    database_error, invalid, queries,
};
use crate::sql::error::transaction;
use crate::sql::schema::advisory_corpus_pointer as pointer;

const POINTER_SINGLETON: i32 = 1;
const FRESH: &str = "fresh";
const STALE: &str = "stale";
const ABSENT: &str = "absent";
const INVALID: &str = "invalid";

impl AdvisoryStore {
    pub fn update_pointer(&mut self, state: &mut StateConnection, now_millis: i64) -> Result<()> {
        let budget = self.budget_bytes;
        let path = self.path.to_str().ok_or_else(|| invalid(INVALID_STATE))?;
        transaction(&mut self.connection, OPERATION, ADVISORY_DATABASE_FILE_NAME, |connection| {
            let snapshot = super::status::read_status(connection, budget, now_millis)?;
            let freshness = match snapshot.provenance.freshness {
                AdvisoryFreshness::Fresh => FRESH,
                AdvisoryFreshness::Stale => STALE,
                AdvisoryFreshness::Absent => ABSENT,
                AdvisoryFreshness::Invalid => INVALID,
            };
            let values = (
                pointer::corpus_path.eq(path),
                pointer::advisory_source.eq(AdvisorySourceKind::OsvBulkExport.name()),
                pointer::bundle_revision_sha256.eq(snapshot.provenance.bundle_revision_sha256),
                pointer::fetched_at.eq(snapshot.provenance.fetched_at_millis),
                pointer::freshness.eq(freshness),
                pointer::occupied_bytes
                    .eq(i64::try_from(snapshot.occupied_bytes).map_err(database_error)?),
                pointer::budget_bytes.eq(i64::try_from(budget).map_err(database_error)?),
                pointer::record_count
                    .eq(i64::try_from(snapshot.record_count).map_err(database_error)?),
            );
            diesel::insert_into(pointer::table)
                .values((pointer::singleton.eq(POINTER_SINGLETON), values.clone()))
                .on_conflict(pointer::singleton)
                .do_update()
                .set(values)
                .execute(&mut state.0)
                .map_err(database_error)?;
            Ok(())
        })
    }
}

const POINTER_MISMATCH: &str = "published pointer does not match committed corpus provenance";
const POINTER_IDENTITY_DOMAIN: &[u8] = b"gitvane-advisory-pointer-v1";

pub(super) fn corpus_identity(
    connection: &mut SqliteConnection,
) -> Result<(Option<String>, Option<i64>)> {
    corpus_identity_for_ecosystems(connection, &DEPENDENCY_ECOSYSTEMS)
}

pub(super) fn corpus_identity_for_ecosystems(
    connection: &mut SqliteConnection,
    ecosystems: &[Ecosystem],
) -> Result<(Option<String>, Option<i64>)> {
    let mut hasher = Sha256::new();
    hasher.update(POINTER_IDENTITY_DOMAIN);
    let mut revisions = Vec::new();
    for ecosystem in ecosystems {
        hasher.update(ecosystem.name().as_bytes());
        match queries::provenance(connection, *ecosystem)? {
            Some(row) => {
                super::records::revision(&row.revision)?;
                hasher.update(row.revision.as_bytes());
                revisions.push(row);
            }
            None => hasher.update(ABSENT.as_bytes()),
        }
    }
    let fetched = revisions.iter().map(|row| row.fetched_at).min();
    let revision = match revisions.as_slice() {
        [] => None,
        [only] => Some(only.revision.clone()),
        _ => Some(format!("{:x}", hasher.finalize())),
    };
    Ok((revision, fetched))
}

pub(super) fn validate_pointer(
    connection: &mut SqliteConnection,
    state: &mut SqliteConnection,
    path: &str,
) -> Result<()> {
    let row = pointer::table
        .filter(pointer::singleton.eq(POINTER_SINGLETON))
        .select((
            pointer::bundle_revision_sha256,
            pointer::fetched_at,
            pointer::corpus_path,
            pointer::advisory_source,
        ))
        .first::<(Option<String>, Option<i64>, String, String)>(state)
        .optional()
        .map_err(database_error)?
        .ok_or_else(|| invalid(POINTER_MISMATCH))?;
    let expected = corpus_identity(connection)?;
    if (row.0, row.1) != expected
        || row.2 != path
        || row.3 != AdvisorySourceKind::OsvBulkExport.name()
    {
        return Err(invalid(POINTER_MISMATCH));
    }
    Ok(())
}
