use diesel::SqliteConnection;
use shared_errors::Result;
use shared_types::{
    AdvisoryCorpusStatus, AdvisoryFreshness, AdvisoryProvenance, AdvisorySourceKind,
    EcosystemAdvisoryCount, DEPENDENCY_ECOSYSTEMS,
};

use super::{
    check_budget, database_error, invalid, pointer, queries, read_provenance, AdvisoryStore,
    ADVISORY_DATABASE_FILE_NAME, INVALID_STATE, OPERATION,
};
use crate::sql::error::transaction;

impl AdvisoryStore {
    pub fn status(&mut self, now_millis: i64) -> Result<AdvisoryCorpusStatus> {
        let budget = self.budget_bytes;
        transaction(&mut self.connection, OPERATION, ADVISORY_DATABASE_FILE_NAME, |connection| {
            read_status(connection, budget, now_millis)
        })
    }
}

pub(super) fn read_status(
    connection: &mut SqliteConnection,
    budget_bytes: u64,
    now_millis: i64,
) -> Result<AdvisoryCorpusStatus> {
    if now_millis < 0 {
        return Err(invalid(INVALID_STATE));
    }
    let mut freshness = AdvisoryFreshness::Fresh;
    let mut counts_by_ecosystem = Vec::new();
    let mut total = 0u64;
    for ecosystem in DEPENDENCY_ECOSYSTEMS {
        let provenance = read_provenance(connection, ecosystem, now_millis)?;
        freshness = match (freshness, provenance.freshness) {
            (AdvisoryFreshness::Invalid, _) | (_, AdvisoryFreshness::Invalid) => {
                AdvisoryFreshness::Invalid
            }
            (AdvisoryFreshness::Absent, _) | (_, AdvisoryFreshness::Absent) => {
                AdvisoryFreshness::Absent
            }
            (AdvisoryFreshness::Stale, _) | (_, AdvisoryFreshness::Stale) => {
                AdvisoryFreshness::Stale
            }
            (AdvisoryFreshness::Fresh, AdvisoryFreshness::Fresh) => AdvisoryFreshness::Fresh,
        };
        let count = queries::ecosystem_count(connection, ecosystem)?;
        if (count == 0) != (provenance.freshness == AdvisoryFreshness::Absent) {
            return Err(invalid(INVALID_STATE));
        }
        total = total.checked_add(count).ok_or_else(|| invalid(INVALID_STATE))?;
        counts_by_ecosystem.push(EcosystemAdvisoryCount { ecosystem, count });
    }
    let record_count = u64::try_from(queries::record_count(connection)?).map_err(database_error)?;
    if total != record_count {
        return Err(invalid(INVALID_STATE));
    }
    let occupied_bytes = queries::occupied_bytes(connection)?;
    check_budget(occupied_bytes, budget_bytes)?;
    let (bundle_revision_sha256, fetched_at_millis) = pointer::corpus_identity(connection)?;
    Ok(AdvisoryCorpusStatus {
        provenance: AdvisoryProvenance {
            source: AdvisorySourceKind::OsvBulkExport,
            bundle_revision_sha256,
            fetched_at_millis,
            freshness,
        },
        record_count,
        occupied_bytes,
        budget_bytes,
        counts_by_ecosystem,
    })
}
