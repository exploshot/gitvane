use diesel::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::Result;
use shared_types::{AdvisoryFreshness, AdvisorySourceKind, DEPENDENCY_ECOSYSTEMS, Ecosystem};

use super::{
    ADVISORY_DATABASE_FILE_NAME, AdvisoryStore, INVALID_STATE, OPERATION, StateConnection,
    database_error, invalid, queries,
};
use crate::engine::{ADVISORY_CORPUS_POINTER, RecordKey};
use crate::sql::error::transaction;

const FRESH: &str = "fresh";
const STALE: &str = "stale";
const ABSENT: &str = "absent";
const INVALID: &str = "invalid";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdvisoryCorpusPointer {
    pub corpus_path: String,
    pub advisory_source: String,
    pub bundle_revision_sha256: Option<String>,
    pub fetched_at: Option<i64>,
    pub freshness: String,
    pub occupied_bytes: i64,
    pub budget_bytes: i64,
    pub record_count: i64,
}

pub(super) fn pointer_key() -> RecordKey {
    RecordKey::new()
}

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
            state.put_pointer(&AdvisoryCorpusPointer {
                corpus_path: path.to_owned(),
                advisory_source: AdvisorySourceKind::OsvBulkExport.name().to_owned(),
                bundle_revision_sha256: snapshot.provenance.bundle_revision_sha256,
                fetched_at: snapshot.provenance.fetched_at_millis,
                freshness: freshness.to_owned(),
                occupied_bytes: i64::try_from(snapshot.occupied_bytes).map_err(database_error)?,
                budget_bytes: i64::try_from(budget).map_err(database_error)?,
                record_count: i64::try_from(snapshot.record_count).map_err(database_error)?,
            })?;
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
    state: &StateConnection,
    path: &str,
) -> Result<()> {
    let row = state.pointer()?.ok_or_else(|| invalid(POINTER_MISMATCH))?;
    let expected = corpus_identity(connection)?;
    if (row.bundle_revision_sha256, row.fetched_at) != expected
        || row.corpus_path != path
        || row.advisory_source != AdvisorySourceKind::OsvBulkExport.name()
    {
        return Err(invalid(POINTER_MISMATCH));
    }
    Ok(())
}
