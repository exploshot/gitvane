use diesel::prelude::*;
use sha2::{Digest, Sha256};
use shared_errors::Result;
use shared_types::{AdvisoryFreshness, AdvisorySourceKind, DEPENDENCY_ECOSYSTEMS};

use super::{
    check_budget, database_error, invalid, queries, read_provenance, AdvisoryStore,
    ADVISORY_DATABASE_FILE_NAME, INVALID_STATE, OPERATION,
};
use crate::sql::error::transaction;
use crate::sql::schema::advisory_corpus_pointer as pointer;

const POINTER_SINGLETON: i32 = 1;
const FRESH: &str = "fresh";
const STALE: &str = "stale";
const ABSENT: &str = "absent";
const INVALID: &str = "invalid";

impl AdvisoryStore {
    pub fn update_pointer(&mut self, state: &mut SqliteConnection, now_millis: i64) -> Result<()> {
        let budget = self.budget_bytes;
        let path = self.path.to_str().ok_or_else(|| invalid(INVALID_STATE))?;
        transaction(&mut self.connection, OPERATION, ADVISORY_DATABASE_FILE_NAME, |connection| {
            let bytes = queries::occupied_bytes(connection)?;
            check_budget(bytes, budget)?;
            let mut freshness = AdvisoryFreshness::Fresh;
            let mut fetched_at = None;

            for ecosystem in DEPENDENCY_ECOSYSTEMS {
                let provenance = read_provenance(connection, ecosystem, now_millis)?;
                match provenance.freshness {
                    AdvisoryFreshness::Invalid => freshness = AdvisoryFreshness::Invalid,
                    AdvisoryFreshness::Absent => freshness = AdvisoryFreshness::Absent,
                    AdvisoryFreshness::Stale if freshness == AdvisoryFreshness::Fresh => {
                        freshness = AdvisoryFreshness::Stale;
                    }
                    AdvisoryFreshness::Fresh | AdvisoryFreshness::Stale => {}
                }
                if let Some(timestamp) = provenance.fetched_at_millis {
                    fetched_at = Some(match fetched_at {
                        Some(previous) => std::cmp::min(previous, timestamp),
                        None => timestamp,
                    });
                }
            }
            let (revision, expected_fetched) = corpus_identity(connection)?;
            if fetched_at != expected_fetched {
                return Err(invalid(INVALID_STATE));
            }
            let freshness = match freshness {
                AdvisoryFreshness::Fresh => FRESH,
                AdvisoryFreshness::Stale => STALE,
                AdvisoryFreshness::Absent => ABSENT,
                AdvisoryFreshness::Invalid => INVALID,
            };
            let count = queries::record_count(connection)?;
            let values = (
                pointer::corpus_path.eq(path),
                pointer::advisory_source.eq(AdvisorySourceKind::OsvBulkExport.name()),
                pointer::bundle_revision_sha256.eq(revision),
                pointer::fetched_at.eq(fetched_at),
                pointer::freshness.eq(freshness),
                pointer::occupied_bytes.eq(i64::try_from(bytes).map_err(database_error)?),
                pointer::budget_bytes.eq(i64::try_from(budget).map_err(database_error)?),
                pointer::record_count.eq(count),
            );
            diesel::insert_into(pointer::table)
                .values((pointer::singleton.eq(POINTER_SINGLETON), values.clone()))
                .on_conflict(pointer::singleton)
                .do_update()
                .set(values)
                .execute(state)
                .map_err(database_error)?;
            Ok(())
        })
    }
}

const POINTER_MISMATCH: &str = "published pointer does not match committed corpus provenance";
const POINTER_IDENTITY_DOMAIN: &[u8] = b"gitvane-advisory-pointer-v1";

fn corpus_identity(connection: &mut SqliteConnection) -> Result<(Option<String>, Option<i64>)> {
    let mut hasher = Sha256::new();
    hasher.update(POINTER_IDENTITY_DOMAIN);
    let mut revisions = Vec::new();
    for ecosystem in DEPENDENCY_ECOSYSTEMS {
        hasher.update(ecosystem.name().as_bytes());
        match queries::provenance(connection, ecosystem)? {
            Some(row) => {
                super::records::revision(&row.revision)?;
                hasher.update(row.revision.as_bytes());
                hasher.update(row.fetched_at.to_be_bytes());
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
